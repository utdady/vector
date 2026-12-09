//! OS toast delivery and Task Scheduler wake scheduling (Windows-first).

use chrono::NaiveDateTime;

use crate::notify::Notification;

/// Show a desktop toast. No-op on non-Windows builds.
///
/// Done/Snooze buttons are not wired: `notify-rust` action waiting needs a live process, but
/// `--notify` exits after show. Protocol activation (`vector://` + registry) is the next step.
pub fn show(n: &Notification) -> Result<(), String> {
    #[cfg(windows)]
    {
        use notify_rust::Notification as Toast;
        Toast::new()
            .summary(&n.title)
            .body(&n.body)
            .appname("Vector")
            .timeout(notify_rust::Timeout::Milliseconds(8000))
            .show()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = n;
        Ok(())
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

/// Register a Task Scheduler wake that runs `vector.exe --notify` at `when`, plus a daily fallback.
/// Uses XML so the start boundary is ISO-8601 (avoids locale `/SD` traps). `/F` replaces the task,
/// so both triggers are always written together.
pub fn schedule_wake(when: NaiveDateTime) -> Result<(), String> {
    #[cfg(windows)]
    {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let xml = build_task_xml(&exe.to_string_lossy(), when);
        let path = std::env::temp_dir().join("vector-notify-wake.xml");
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
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err(format!("schtasks failed with {status}"));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        // Keep the pure XML builder linked on Linux CI (schtasks itself is Windows-only).
        let _ = build_task_xml("vector", when);
        Ok(())
    }
}

/// Handle `vector://done/<task_id>` style actions from toast buttons (best-effort).
pub fn parse_uri(uri: &str) -> Option<UriAction> {
    let rest = uri.strip_prefix("vector://")?;
    let (kind, id) = rest.split_once('/')?;
    let id: i64 = id.parse().ok()?;
    match kind {
        "done" => Some(UriAction::Done(id)),
        "snooze" => Some(UriAction::Snooze(id)),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UriAction {
    Done(i64),
    Snooze(i64),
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
    fn parse_uri_done_and_snooze() {
        assert_eq!(parse_uri("vector://done/42"), Some(UriAction::Done(42)));
        assert_eq!(parse_uri("vector://snooze/7"), Some(UriAction::Snooze(7)));
        assert_eq!(parse_uri("vector://nope/1"), None);
        assert_eq!(parse_uri("https://done/1"), None);
    }
}
