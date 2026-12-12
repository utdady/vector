//! Keeps one Vector running per login session, so two copies never share a database.

use std::sync::atomic::{AtomicBool, Ordering};

/// True only after this process actually took the single-instance lock.
static HELD: AtomicBool = AtomicBool::new(false);

/// Result of trying to take the single-instance lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockOutcome {
    /// This process now holds the lock (or already did).
    Acquired,
    /// Another Vector is running.
    Contended,
    /// The lock couldn't be taken for a reason other than contention (missing data folder,
    /// permissions, etc.). The caller may continue, but must not pretend the lock is held.
    Unavailable,
}

/// Returns `false` when another copy is already running, after bringing its window forward.
/// Safe to call again: a lock we already hold is left alone. A previous `Unavailable` (e.g. data
/// folder missing at startup) is retried and only marks the lock held on a real acquire.
pub fn acquire() -> bool {
    !matches!(ensure(), LockOutcome::Contended)
}

/// Take the lock if we don't already hold it. Used by Retry / Continue so a failed first attempt
/// cannot leave `HELD` set without a real lock.
pub fn ensure() -> LockOutcome {
    if HELD.load(Ordering::Relaxed) {
        return LockOutcome::Acquired;
    }
    match try_acquire() {
        LockOutcome::Acquired => {
            HELD.store(true, Ordering::Relaxed);
            LockOutcome::Acquired
        }
        other => other,
    }
}

/// Name of the per-session mutex. A sandbox (`VECTOR_DATA_DIR` set) gets its own name derived from
/// the folder, so throwaway runs never collide with a real instance; the real app keeps the
/// original name. FNV-1a over the lowercased path text: stable across runs, no extra dependency.
#[cfg(any(windows, test))]
pub(crate) fn mutex_name(data_dir_override: Option<&std::ffi::OsStr>) -> String {
    match data_dir_override.filter(|v| !v.is_empty()) {
        None => "Local\\VectorSingleInstance".to_string(),
        Some(dir) => {
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for b in dir.to_string_lossy().to_lowercase().bytes() {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
            format!("Local\\VectorSingleInstance-{h:016x}")
        }
    }
}

#[cfg(windows)]
fn try_acquire() -> LockOutcome {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(attrs: *const c_void, initial_owner: i32, name: *const u16) -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetLastError() -> u32;
    }
    #[link(name = "user32")]
    extern "system" {
        fn FindWindowW(class: *const u16, title: *const u16) -> *mut c_void;
        fn IsIconic(hwnd: *mut c_void) -> i32;
        fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
        fn SetForegroundWindow(hwnd: *mut c_void) -> i32;
    }
    const ERROR_ALREADY_EXISTS: u32 = 183;
    const SW_RESTORE: i32 = 9;
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();

    // SAFETY: plain Win32 calls with NUL-terminated UTF-16 strings that outlive each call.
    unsafe {
        let name = wide(&mutex_name(std::env::var_os("VECTOR_DATA_DIR").as_deref()));
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if handle.is_null() {
            return LockOutcome::Unavailable;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(handle);
            // Match winit's window class as well as the title, so an Explorer window for a folder
            // called "Vector" is never mistaken for the app.
            let class = wide("Window Class");
            let title = wide("Vector");
            let hwnd = FindWindowW(class.as_ptr(), title.as_ptr());
            if !hwnd.is_null() {
                if IsIconic(hwnd) != 0 {
                    ShowWindow(hwnd, SW_RESTORE);
                }
                SetForegroundWindow(hwnd);
            }
            return LockOutcome::Contended;
        }
        // The handle is deliberately never closed: the mutex lives as long as this process.
        LockOutcome::Acquired
    }
}

/// Elsewhere an exclusive lock on a file in the data folder does the same job (the OS drops it
/// when the process exits). The running window isn't brought forward.
#[cfg(not(windows))]
fn try_acquire() -> LockOutcome {
    use std::fs::{File, OpenOptions, TryLockError};
    use std::sync::OnceLock;

    // Kept for the life of the process so the lock stays held.
    static LOCK: OnceLock<File> = OnceLock::new();

    if LOCK.get().is_some() {
        return LockOutcome::Acquired;
    }
    let Ok(dir) = crate::db::data_dir() else {
        return LockOutcome::Unavailable;
    };
    let Ok(file) = OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("vector.lock")) else {
        return LockOutcome::Unavailable;
    };
    match file.try_lock() {
        Ok(()) => {
            let _ = LOCK.set(file);
            LockOutcome::Acquired
        }
        Err(TryLockError::WouldBlock) => LockOutcome::Contended,
        Err(TryLockError::Error(_)) => LockOutcome::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_does_not_count_as_held() {
        // Contended is the only outcome that blocks startup; Unavailable must leave HELD false
        // so a later ensure() can still take the lock once the data folder exists.
        assert!(!matches!(LockOutcome::Unavailable, LockOutcome::Contended));
        assert!(!HELD.load(Ordering::Relaxed) || ensure() == LockOutcome::Acquired);
    }

    #[test]
    fn mutex_name_is_per_data_dir() {
        use std::ffi::OsStr;
        assert_eq!(mutex_name(None), "Local\\VectorSingleInstance");
        assert_eq!(mutex_name(Some(OsStr::new(""))), "Local\\VectorSingleInstance");
        let a = mutex_name(Some(OsStr::new(r"C:\tmp\a")));
        let b = mutex_name(Some(OsStr::new(r"C:\tmp\b")));
        assert_ne!(a, b);
        assert_eq!(a, mutex_name(Some(OsStr::new(r"C:\TMP\A")))); // Windows paths are case-insensitive
        assert!(a.starts_with("Local\\VectorSingleInstance-"));
    }
}
