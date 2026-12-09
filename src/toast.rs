//! OS toast delivery and one-shot wake scheduling (Windows-first).

use chrono::NaiveDateTime;

use crate::notify::Notification;

/// Show a desktop toast. No-op on non-Windows builds.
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

/// Register a one-shot Task Scheduler wake that runs `vector.exe --notify` at `when`.
/// Uses an XML task so the start boundary is ISO-8601 (avoids locale `/SD` traps).
pub fn schedule_wake(when: NaiveDateTime) -> Result<(), String> {
    #[cfg(windows)]
    {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let exe = exe.to_string_lossy().replace('\'', "''");
        let start = when.format("%Y-%m-%dT%H:%M:%S").to_string();
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers>
    <TimeTrigger>
      <StartBoundary>{start}</StartBoundary>
      <Enabled>true</Enabled>
    </TimeTrigger>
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
        );
        let path = std::env::temp_dir().join("vector-notify-wake.xml");
        // Task Scheduler XML wants UTF-16 LE with BOM.
        let mut bytes = vec![0xFFu8, 0xFE];
        for u in xml.encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
        let status = std::process::Command::new("schtasks")
            .args(["/Create", "/TN", "VectorNotifyWake", "/XML", &path.to_string_lossy(), "/F"])
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err(format!("schtasks failed with {status}"));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = when;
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
