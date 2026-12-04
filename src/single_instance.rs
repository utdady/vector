//! Keeps one Vector running per login session, so two copies never share a database.

/// Returns `false` when another copy is already running, after bringing its window forward.
#[cfg(windows)]
pub fn acquire() -> bool {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(attrs: *const c_void, initial_owner: i32, name: *const u16) -> *mut c_void;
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
        let name = wide("Local\\VectorSingleInstance");
        // The handle is deliberately never closed: the mutex lives as long as this process.
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if handle.is_null() || GetLastError() != ERROR_ALREADY_EXISTS {
            return true; // first copy (or the mutex is unavailable: don't block startup)
        }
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
        false
    }
}

/// Elsewhere an exclusive lock on a file in the data folder does the same job (the OS drops it
/// when the process exits). The running window isn't brought forward.
#[cfg(not(windows))]
pub fn acquire() -> bool {
    use std::fs::{File, OpenOptions, TryLockError};
    use std::sync::OnceLock;

    // Kept for the life of the process so the lock stays held.
    static LOCK: OnceLock<File> = OnceLock::new();

    let Ok(dir) = crate::db::data_dir() else { return true };
    let Ok(file) = OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("vector.lock")) else {
        return true; // can't take a lock: don't block startup
    };
    match file.try_lock() {
        Ok(()) => {
            let _ = LOCK.set(file);
            true
        }
        Err(TryLockError::WouldBlock) => false,
        Err(TryLockError::Error(_)) => true,
    }
}
