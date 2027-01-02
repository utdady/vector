//! Append-only NDJSON hooks for successful CLI/MCP writes (`vector.events` in the data dir).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use chrono::Local;
use serde_json::{json, Map, Value};

use crate::cli::{self, IdKind};
use crate::db;

const KEEP_LINES: usize = 1000;
const LOCK_STALE: Duration = Duration::from_secs(30);
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// Best-effort: a failed append must not fail the SQLite mutation.
pub fn record_cli_write(args: &[String], result: &str) {
    if let Err(e) = append_cli_write(args, result) {
        eprintln!("vector: could not append vector.events: {e}");
    }
}

fn append_cli_write(args: &[String], result: &str) -> Result<(), String> {
    let dir = db::data_dir()?;
    let path = dir.join("vector.events");
    let line = event_line(args, result)?;
    with_events_lock(&dir, || {
        {
            let mut f = OpenOptions::new().create(true).append(true).open(&path).map_err(|e| e.to_string())?;
            f.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
            f.write_all(b"\n").map_err(|e| e.to_string())?;
        }
        db::restrict_private_file(&path);
        trim_events(&path)?;
        db::restrict_private_file(&path);
        Ok(())
    })
}

fn with_events_lock<T>(dir: &Path, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let lock_path = dir.join("vector.events.lock");
    let start = Instant::now();
    let lock = loop {
        match OpenOptions::new().write(true).create_new(true).open(&lock_path) {
            Ok(file) => break file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if lock_is_stale(&lock_path) {
                    let _ = fs::remove_file(&lock_path);
                    continue;
                }
                if start.elapsed() > LOCK_WAIT {
                    return Err("timed out waiting for vector.events".into());
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let _guard = EventsLock { path: lock_path, _file: lock };
    f()
}

struct EventsLock {
    path: PathBuf,
    _file: fs::File,
}

impl Drop for EventsLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn lock_is_stale(path: &Path) -> bool {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age > LOCK_STALE)
}

fn event_line(args: &[String], result: &str) -> Result<String, String> {
    let mut obj = Map::new();
    obj.insert("ts".into(), json!(Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()));
    obj.insert("source".into(), json!("agent"));
    if let Some(name) = crate::agent::event_name() {
        obj.insert("agent".into(), json!(name));
    }
    if let Ok(v) = serde_json::from_str::<Value>(result.trim()) {
        if let Some(action) = v.get("action").and_then(|a| a.as_str()) {
            obj.insert("event".into(), json!(action));
        }
        if let Some(id) = v.get("id").and_then(|i| i.as_i64()) {
            obj.insert("ids".into(), json!([id]));
        } else if let Some(ids) = v.get("ids") {
            obj.insert("ids".into(), ids.clone());
        } else if let Some(moved) = v.get("moved") {
            obj.insert("ids".into(), moved.clone());
        }
        if let Some(date) = v.get("date").and_then(|d| d.as_str()) {
            obj.insert("date".into(), json!(date));
        }
        if let Some(to) = v.get("to_date").and_then(|d| d.as_str()) {
            obj.insert("to_date".into(), json!(to));
        }
        if let Some(note) = v.get("note").and_then(|n| n.as_str()) {
            obj.insert("note".into(), json!(note));
        }
        if let Some(inserted) = v.get("inserted") {
            obj.insert("inserted".into(), inserted.clone());
        }
    }
    if !obj.contains_key("event") {
        fill_from_args(&mut obj, args)?;
    }
    serde_json::to_string(&Value::Object(obj)).map_err(|e| e.to_string())
}

fn flag_value<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.windows(2).find(|w| w[0] == name).map(|w| w[1].as_str())
}

fn collect_flagged_ids(args: &[String], kind: IdKind) -> Result<Vec<i64>, String> {
    let mut ids = Vec::new();
    for arg in args.iter().skip(2) {
        if arg.starts_with("--") {
            break;
        }
        ids.push(cli::parse_id(arg, kind)?);
    }
    Ok(ids)
}

fn fill_from_args(obj: &mut Map<String, Value>, args: &[String]) -> Result<(), String> {
    match (args.first().map(String::as_str), args.get(1).map(String::as_str)) {
        (Some("task"), Some("done")) => {
            obj.insert("event".into(), json!("task.done"));
            if let Some(id) = args.get(2) {
                obj.insert("ids".into(), json!([cli::parse_id(id, IdKind::Task)?]));
            }
        }
        (Some("tasks"), Some("done")) => {
            obj.insert("event".into(), json!("tasks.done"));
            obj.insert("ids".into(), json!(collect_flagged_ids(args, IdKind::Task)?));
        }
        (Some("task"), Some("add")) => {
            obj.insert("event".into(), json!("task.add"));
        }
        (Some("inbox"), Some("add")) => {
            obj.insert("event".into(), json!("inbox.add"));
        }
        (Some("habit"), Some("log")) => {
            obj.insert("event".into(), json!("habit.log"));
            if let Some(id) = args.get(2) {
                obj.insert("ids".into(), json!([cli::parse_id(id, IdKind::Habit)?]));
            }
        }
        (Some("habits"), Some("log")) => {
            obj.insert("event".into(), json!("habits.log"));
            obj.insert("ids".into(), json!(collect_flagged_ids(args, IdKind::Habit)?));
        }
        (Some("tasks"), Some("reschedule-overdue")) => {
            obj.insert("event".into(), json!("tasks.reschedule_overdue"));
        }
        (Some("metric"), Some("log")) => {
            obj.insert("event".into(), json!("metric.log"));
            if let Some(id) = args.get(2) {
                obj.insert("ids".into(), json!([cli::parse_id(id, IdKind::Metric)?]));
            }
        }
        (Some("daily"), Some("set")) => {
            obj.insert("event".into(), json!("daily.set"));
        }
        _ => return Err(format!("no event mapping for {args:?}")),
    }
    if let Some(date) = flag_value(args, "--date") {
        obj.insert("date".into(), json!(date));
    }
    if let Some(to) = flag_value(args, "--to") {
        obj.insert("to_date".into(), json!(to));
    }
    if let Some(note) = flag_value(args, "--note") {
        obj.insert("note".into(), json!(note));
    }
    Ok(())
}

fn replace_file(tmp: &Path, dest: &Path) -> Result<(), String> {
    match fs::rename(tmp, dest) {
        Ok(()) => Ok(()),
        Err(_) => {
            let bak = dest.with_extension("events.bak");
            let _ = fs::remove_file(&bak);
            if dest.exists() {
                fs::rename(dest, &bak).map_err(|e| e.to_string())?;
            }
            match fs::rename(tmp, dest) {
                Ok(()) => {
                    let _ = fs::remove_file(&bak);
                    Ok(())
                }
                Err(e) => {
                    let _ = fs::rename(&bak, dest);
                    Err(e.to_string())
                }
            }
        }
    }
}

fn trim_events(path: &Path) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    if lines.len() <= KEEP_LINES {
        return Ok(());
    }
    let kept = lines[lines.len() - KEEP_LINES..].join("\n");
    let tmp: PathBuf = path.with_extension("events.tmp");
    fs::write(&tmp, format!("{kept}\n")).map_err(|e| e.to_string())?;
    db::restrict_private_file(&tmp);
    replace_file(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_line_from_json_result() {
        let args = vec!["task".into(), "done".into(), "t:12".into(), "--json".into()];
        let result = "{\"ok\":true,\"action\":\"task.done\",\"id\":12,\"title\":\"x\"}\n";
        let line = event_line(&args, result).unwrap();
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["event"], "task.done");
        assert_eq!(v["ids"], json!([12]));
        assert_eq!(v["source"], "agent");
        assert!(v["ts"].as_str().unwrap().len() >= 19);
    }

    #[test]
    fn fill_from_args_keeps_ids_note_and_dates() {
        let args = vec![
            "habits".into(),
            "log".into(),
            "h:3".into(),
            "h:4".into(),
            "--date".into(),
            "2026-12-29".into(),
            "--note".into(),
            "- fixed bug".into(),
        ];
        let line = event_line(&args, "logged\n").unwrap();
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["event"], "habits.log");
        assert_eq!(v["ids"], json!([3, 4]));
        assert_eq!(v["date"], "2026-12-29");
        assert_eq!(v["note"], "- fixed bug");
    }

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vector-events-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn trim_keeps_the_newest_lines_via_replace() {
        let dir = temp_dir();
        let path = dir.join("vector.events");
        let mut body = String::new();
        for i in 0..(KEEP_LINES + 3) {
            body.push_str(&format!("line-{i}\n"));
        }
        fs::write(&path, body).unwrap();
        trim_events(&path).unwrap();
        let kept = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = kept.lines().collect();
        assert_eq!(lines.len(), KEEP_LINES);
        assert_eq!(lines[0], "line-3");
        assert_eq!(lines[KEEP_LINES - 1], format!("line-{}", KEEP_LINES + 2));
        assert!(!path.with_extension("events.tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_lock_is_replaced_and_removed_after_success() {
        let dir = temp_dir();
        let lock_path = dir.join("vector.events.lock");
        fs::write(&lock_path, b"stale").unwrap();
        let file = fs::OpenOptions::new().write(true).open(&lock_path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(60)).unwrap();
        drop(file);
        with_events_lock(&dir, || Ok(())).unwrap();
        assert!(!lock_path.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn panic_still_removes_the_lockfile() {
        let dir = temp_dir();
        let lock_path = dir.join("vector.events.lock");
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = with_events_lock(&dir, || -> Result<(), String> {
                panic!("boom");
            });
        }));
        assert!(panicked.is_err());
        assert!(!lock_path.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
