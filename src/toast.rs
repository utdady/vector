//! OS toast delivery, Task Scheduler wake, and Windows identity (AUMID + `vector://`).

use chrono::NaiveDateTime;
#[cfg(not(test))]
use std::sync::mpsc::{self, Sender};
#[cfg(not(test))]
use std::sync::OnceLock;

#[cfg(windows)]
use crate::notify::Kind;
use crate::notify::Notification;

/// Unpackaged App User Model ID — registered under HKCU on first toast / app start.
#[cfg(windows)]
pub const AUMID: &str = "com.utdady.vector";

/// Title used by `vector --notify-test` so Done/Snooze can delete the throwaway row.
pub const TOAST_TEST_TITLE: &str = "__vector_toast_test__";
/// WinRT toast tag so Action Center entries can be removed without leaving a Done button on a reused id.
pub const TOAST_TEST_TAG: &str = "vector-notify-test";

/// Show a desktop toast. No-op on non-Windows builds.
///
/// Due/overdue toasts use protocol action buttons (`vector://done|snooze/<id>`) so they work
/// after `--notify` exits. The toast body launches `vector://open` (opens the app; does not
/// complete the task). Other kinds are plain banners.
pub fn show(n: &Notification) -> Result<(), String> {
    show_with_tokens(n, None, None, None)
}

/// Show a toast whose Done and Snooze buttons carry distinct tokens (`vector://…?t=`).
pub fn show_with_tokens(
    n: &Notification,
    tag: Option<&str>,
    done_token: Option<&str>,
    snooze_token: Option<&str>,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        ensure_identity()?;
        let done = done_token.unwrap_or("").to_string();
        let snooze = snooze_token.unwrap_or("").to_string();
        let buttons = match (n.kind, n.subject_id) {
            (Kind::Reminder, Some(id)) => ToastButtons::Reminder { id, done, snooze },
            (Kind::DueTask | Kind::OverdueTask, Some(id)) => ToastButtons::Due { id, done, snooze },
            _ => ToastButtons::None,
        };
        show_winrt_toast(&n.title, &n.body, buttons, tag)
    }
    #[cfg(not(windows))]
    {
        let _ = (n, tag, done_token, snooze_token);
        Ok(())
    }
}

#[cfg(windows)]
enum ToastButtons {
    None,
    Due { id: i64, done: String, snooze: String },
    Reminder { id: i64, done: String, snooze: String },
}

/// Remove a tagged toast from Action Center (best-effort). Prevents a leftover Done button
/// from hitting a reused task id after the throwaway row is deleted.
pub fn dismiss_tagged(tag: &str) {
    #[cfg(windows)]
    {
        use windows::core::HSTRING;
        use windows::UI::Notifications::ToastNotificationManager;
        if let Ok(history) = ToastNotificationManager::History() {
            let _ = tag; // tag is set on show; clear the whole Vector test group
            let _ = history.RemoveGroupWithId(&HSTRING::from("vector"), &HSTRING::from(AUMID));
        }
    }
    #[cfg(not(windows))]
    {
        let _ = tag;
    }
}

/// Register AUMID display name / icon and the `vector://` protocol handler (idempotent).
/// No-op when [`crate::db::global_integration_enabled`] is false (sandbox / `VECTOR_DATA_DIR`).
pub fn ensure_identity() -> Result<(), String> {
    if !crate::db::global_integration_enabled() {
        return Ok(());
    }
    #[cfg(windows)]
    {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let exe_s = exe.to_string_lossy();
        register_aumid()?;
        register_protocol(&exe_s)?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Ok(())
    }
}

/// Play the system notification chime (timer target reached). No-op off Windows.
pub fn play_chime() {
    #[cfg(windows)]
    {
        use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT};
        // SYSTEMDEFAULT / Notification — fail soft if the alias is missing.
        let _ =
            unsafe { PlaySoundW(windows::core::w!("SystemNotification"), None, SND_ALIAS | SND_ASYNC | SND_NODEFAULT) };
    }
}

/// Escape text for inclusion in Task Scheduler XML element content.
pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

/// Escape text for Toast XML attribute / text nodes.
#[cfg(windows)]
fn toast_xml_escape(s: &str) -> String {
    xml_escape(s)
}

/// Build Task Scheduler XML: one-shot `TimeTrigger` at `when` plus a daily 08:00 fallback.
///
/// Pure and platform-agnostic so Linux CI can regression-test escaping and triggers.
pub fn build_task_xml(exe: &str, when: NaiveDateTime) -> String {
    let exe = xml_escape(exe);
    let start = when.format("%Y-%m-%dT%H:%M:%S").to_string();
    // Daily fallback StartBoundary: same calendar day as `when`, fixed 08:00 so /F recreates
    // never drop the safety net when the one-shot is rewritten.
    let daily = when.date().and_hms_opt(8, 0, 0).unwrap().format("%Y-%m-%dT%H:%M:%S").to_string();
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers>
    <TimeTrigger>
      <StartBoundary>{start}</StartBoundary>
      <Enabled>true</Enabled>
    </TimeTrigger>
    <CalendarTrigger>
      <StartBoundary>{daily}</StartBoundary>
      <Enabled>true</Enabled>
      <ScheduleByDay>
        <DaysInterval>1</DaysInterval>
      </ScheduleByDay>
    </CalendarTrigger>
  </Triggers>
  <Settings>
    <StartWhenAvailable>true</StartWhenAvailable>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
  </Settings>
  <Actions>
    <Exec>
      <Command>{exe}</Command>
      <Arguments>--notify</Arguments>
    </Exec>
  </Actions>
</Task>"#
    )
}

/// Queue a wake for the coalescing scheduler thread (GUI reloads). Keeps only the latest time and
/// skips `schtasks` when unchanged (in-memory **and** on-disk stamp, so `--notify` is visible).
/// `--notify` should still call [`schedule_wake`] synchronously before exit.
pub fn request_wake(when: NaiveDateTime) {
    #[cfg(test)]
    {
        let _ = when;
    }
    #[cfg(not(test))]
    {
        if !crate::db::global_integration_enabled() {
            return;
        }
        let tx = wake_sender();
        let _ = tx.send(when);
    }
}

/// Shared stamp so the GUI wake thread does not skip after another process ran [`schedule_wake`].
fn wake_stamp_path() -> Option<std::path::PathBuf> {
    crate::db::data_dir().ok().map(|d| d.join("wake-scheduled"))
}

#[cfg(not(test))]
fn load_wake_stamp() -> Option<NaiveDateTime> {
    let path = wake_stamp_path()?;
    let s = std::fs::read_to_string(path).ok()?;
    NaiveDateTime::parse_from_str(s.trim(), "%Y-%m-%dT%H:%M:%S").ok()
}

fn store_wake_stamp(when: NaiveDateTime) {
    let Some(path) = wake_stamp_path() else { return };
    // Unique temp so concurrent processes cannot clobber each other; remove on failed rename.
    let tmp = path.with_file_name(format!("wake-scheduled.{}.tmp", std::process::id()));
    let body = when.format("%Y-%m-%dT%H:%M:%S").to_string();
    if std::fs::write(&tmp, &body).is_err() {
        return;
    }
    if std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

#[cfg(not(test))]
fn wake_sender() -> &'static Sender<NaiveDateTime> {
    static TX: OnceLock<Sender<NaiveDateTime>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new().name("vector-wake".into()).spawn(move || {
            let mut last_applied: Option<NaiveDateTime> = load_wake_stamp();
            while let Ok(first) = rx.recv() {
                let mut when = first;
                while let Ok(newer) = rx.try_recv() {
                    when = newer;
                }
                // Skip only when both this process and the on-disk stamp already match.
                if last_applied == Some(when) && load_wake_stamp() == Some(when) {
                    continue;
                }
                if schedule_wake(when).is_ok() {
                    last_applied = Some(when);
                }
            }
        });
        tx
    })
}

/// Register a Task Scheduler wake that runs `vector.exe --notify` at `when`, plus a daily fallback.
/// Uses XML so the start boundary is ISO-8601 (avoids locale `/SD` traps). `/F` replaces the task,
/// so both triggers are always written together.
pub fn schedule_wake(when: NaiveDateTime) -> Result<(), String> {
    if !crate::db::global_integration_enabled() {
        let _ = when;
        return Ok(());
    }
    #[cfg(windows)]
    {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let xml = build_task_xml(&exe.to_string_lossy(), when);
        let path = std::env::temp_dir().join(format!(
            "vector-notify-wake-{}-{}.xml",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
        ));
        // Task Scheduler XML wants UTF-16 LE with BOM.
        let mut bytes = vec![0xFFu8, 0xFE];
        for u in xml.encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW — avoid a black console flash when spawning schtasks.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let status = std::process::Command::new("schtasks")
            .args(["/Create", "/TN", "VectorNotifyWake", "/XML", &path.to_string_lossy(), "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        let _ = std::fs::remove_file(&path);
        let status = status.map_err(|e| e.to_string())?;
        if !status.success() {
            return Err(format!("schtasks failed with {status}"));
        }
        store_wake_stamp(when);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        store_wake_stamp(when);
        // Keep the pure XML builder linked on Linux CI (schtasks itself is Windows-only).
        let _ = build_task_xml("vector", when);
        Ok(())
    }
}

/// Handle `vector://done|snooze/<task_id>?t=<token>` and `vector://open` (best-effort).
/// Reminder snooze may carry `m=10` or `m=60`; bare snooze means 60 minutes.
/// Unknown query keys and missing/short tokens are rejected.
pub fn parse_uri(uri: &str) -> Option<UriAction> {
    let rest = uri.strip_prefix("vector://")?;
    let rest = rest.trim_end_matches('/');
    if rest.is_empty() || rest == "open" {
        return Some(UriAction::Open);
    }
    let (kind, rest) = rest.split_once('/')?;
    match kind {
        "done" => {
            let (id_part, query) = split_query(rest);
            let id: i64 = id_part.parse().ok()?;
            let token = parse_action_query(query, false)?;
            Some(UriAction::Done { id, token })
        }
        "snooze" => {
            let (id_part, query) = split_query(rest);
            let minutes = parse_snooze_minutes(query)?;
            let token = parse_action_query(query, true)?;
            let id: i64 = id_part.parse().ok()?;
            Some(UriAction::Snooze { id, minutes, token })
        }
        "open" => Some(UriAction::Open),
        _ => None,
    }
}

fn split_query(rest: &str) -> (&str, Option<&str>) {
    match rest.split_once('?') {
        None => (rest, None),
        Some((id, query)) => (id, Some(query)),
    }
}

fn parse_snooze_minutes(query: Option<&str>) -> Option<i64> {
    let Some(query) = query else { return Some(60) };
    let mut m: Option<i64> = None;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=')?;
        if k == "m" {
            let mins: i64 = v.parse().ok()?;
            if mins != 10 && mins != 60 {
                return None;
            }
            m = Some(mins);
        } else if k != "t" {
            return None;
        }
    }
    Some(m.unwrap_or(60))
}

fn parse_action_query(query: Option<&str>, snooze: bool) -> Option<String> {
    let query = query?;
    let mut token: Option<String> = None;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=')?;
        if k == "t" {
            if !token_ok(v) {
                return None;
            }
            token = Some(v.to_string());
        } else if !(snooze && k == "m") {
            return None;
        }
    }
    token
}

fn token_ok(token: &str) -> bool {
    token.len() == 32 && token.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UriAction {
    Done {
        id: i64,
        token: String,
    },
    Snooze {
        id: i64,
        minutes: i64,
        token: String,
    },
    /// Open / focus the GUI (toast body click).
    Open,
}

#[cfg(windows)]
fn register_aumid() -> Result<(), String> {
    use windows_registry::CURRENT_USER;
    let key = CURRENT_USER.create(format!(r"SOFTWARE\Classes\AppUserModelId\{AUMID}")).map_err(|e| e.to_string())?;
    key.set_string("DisplayName", "Vector").map_err(|e| e.to_string())?;
    key.set_string("IconBackgroundColor", "0").map_err(|e| e.to_string())?;
    if let Some(icon) = toast_icon_path() {
        let uri = format!("file:///{}", icon.to_string_lossy().replace('\\', "/"));
        let _ = key.set_string("IconUri", &uri);
    }
    Ok(())
}

/// Stable toast icon under `%APPDATA%\Vector`, written from the embedded asset.
#[cfg(windows)]
fn toast_icon_path() -> Option<std::path::PathBuf> {
    let embedded = include_bytes!("../assets/icon_256.png");
    if let Ok(dir) = crate::db::data_dir() {
        let dest = dir.join("toast_icon.png");
        let stale = std::fs::metadata(&dest).map(|m| m.len() != embedded.len() as u64).unwrap_or(true);
        if stale {
            let _ = std::fs::write(&dest, embedded);
        }
        if dest.is_file() {
            return Some(dest);
        }
    }
    None
}

#[cfg(windows)]
fn register_protocol(exe: &str) -> Result<(), String> {
    use windows_registry::CURRENT_USER;
    let root = CURRENT_USER.create(r"SOFTWARE\Classes\vector").map_err(|e| e.to_string())?;
    root.set_string("", "URL:Vector Protocol").map_err(|e| e.to_string())?;
    root.set_string("URL Protocol", "").map_err(|e| e.to_string())?;
    let cmd = CURRENT_USER.create(r"SOFTWARE\Classes\vector\shell\open\command").map_err(|e| e.to_string())?;
    // Quote the exe; "%1" is the activated URI.
    let value = format!("\"{exe}\" \"%1\"");
    cmd.set_string("", &value).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(windows)]
fn show_winrt_toast(title: &str, body: &str, buttons: ToastButtons, tag: Option<&str>) -> Result<(), String> {
    use windows::core::HSTRING;
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

    let title = toast_xml_escape(title);
    let body = toast_xml_escape(body);
    let actions = match buttons {
        ToastButtons::Due { id, done, snooze } if !done.is_empty() && !snooze.is_empty() => format!(
            r#"
  <actions>
    <action content="Done" activationType="protocol" arguments="vector://done/{id}?t={done}"/>
    <action content="Snooze 1h" activationType="protocol" arguments="vector://snooze/{id}?t={snooze}"/>
  </actions>"#
        ),
        ToastButtons::Reminder { id, done, snooze } if !done.is_empty() && !snooze.is_empty() => format!(
            r#"
  <actions>
    <action content="Done" activationType="protocol" arguments="vector://done/{id}?t={done}"/>
    <action content="Snooze 10m" activationType="protocol" arguments="vector://snooze/{id}?m=10&amp;t={snooze}"/>
    <action content="Snooze 1h" activationType="protocol" arguments="vector://snooze/{id}?m=60&amp;t={snooze}"/>
  </actions>"#
        ),
        ToastButtons::Due { .. } | ToastButtons::Reminder { .. } => String::new(),
        ToastButtons::None => String::new(),
    };
    // Body click opens the app; only the Done / Snooze buttons mutate the task.
    let launch = "vector://open";
    let xml = format!(
        r#"<toast activationType="protocol" launch="{launch}" duration="long">
  <visual>
    <binding template="ToastGeneric">
      <text>{title}</text>
      <text>{body}</text>
    </binding>
  </visual>{actions}
</toast>"#
    );

    let doc = XmlDocument::new().map_err(|e| e.to_string())?;
    doc.LoadXml(&HSTRING::from(xml)).map_err(|e| e.to_string())?;
    let toast = ToastNotification::CreateToastNotification(&doc).map_err(|e| e.to_string())?;
    if let Some(tag) = tag {
        toast.SetTag(&HSTRING::from(tag)).map_err(|e| e.to_string())?;
        toast.SetGroup(&HSTRING::from("vector")).map_err(|e| e.to_string())?;
    }
    let notifier =
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID)).map_err(|e| e.to_string())?;
    notifier.Show(&toast).map_err(|e| e.to_string())?;
    // Brief pause so the toast is delivered before a short-lived `--notify` process exits.
    std::thread::sleep(std::time::Duration::from_millis(80));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn xml_escape_entities() {
        assert_eq!(xml_escape(r#"a&b<c>d"e'f"#), "a&amp;b&lt;c&gt;d&quot;e&apos;f");
    }

    #[test]
    fn build_task_xml_escapes_path_and_keeps_both_triggers() {
        let when = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap().and_hms_opt(14, 30, 0).unwrap();
        let xml = build_task_xml(r"C:\Users\O'Brien & Sons\vector.exe", when);

        assert!(xml.contains(r"<Command>C:\Users\O&apos;Brien &amp; Sons\vector.exe</Command>"));
        assert!(!xml.contains("''"));
        assert!(xml.contains("<TimeTrigger>"));
        assert!(xml.contains("<StartBoundary>2026-12-09T14:30:00</StartBoundary>"));
        assert!(xml.contains("<CalendarTrigger>"));
        assert!(xml.contains("<StartBoundary>2026-12-09T08:00:00</StartBoundary>"));
        assert!(xml.contains("<DaysInterval>1</DaysInterval>"));
        assert!(xml.contains("<Arguments>--notify</Arguments>"));
    }

    #[test]
    fn parse_uri_done_snooze_and_open() {
        let tok = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            parse_uri(&format!("vector://done/42?t={tok}")),
            Some(UriAction::Done { id: 42, token: tok.into() })
        );
        assert_eq!(
            parse_uri(&format!("vector://snooze/7?t={tok}")),
            Some(UriAction::Snooze { id: 7, minutes: 60, token: tok.into() })
        );
        assert_eq!(
            parse_uri(&format!("vector://snooze/7?m=10&t={tok}")),
            Some(UriAction::Snooze { id: 7, minutes: 10, token: tok.into() })
        );
        assert_eq!(
            parse_uri(&format!("vector://snooze/7?m=60&t={tok}")),
            Some(UriAction::Snooze { id: 7, minutes: 60, token: tok.into() })
        );
        assert_eq!(parse_uri("vector://done/42"), None);
        assert_eq!(parse_uri("vector://snooze/7"), None);
        assert_eq!(parse_uri(&format!("vector://snooze/7?m=15&t={tok}")), None);
        assert_eq!(parse_uri(&format!("vector://snooze/7?m=abc&t={tok}")), None);
        assert_eq!(parse_uri(&format!("vector://snooze/7?x=1&t={tok}")), None);
        assert_eq!(parse_uri("vector://open"), Some(UriAction::Open));
        assert_eq!(parse_uri("vector://open/"), Some(UriAction::Open));
        assert_eq!(parse_uri("vector://"), Some(UriAction::Open));
        assert_eq!(parse_uri("vector://nope/1"), None);
        assert_eq!(parse_uri("https://done/1"), None);
    }
}
