//! Append-only NDJSON hooks for successful CLI/MCP writes (`vector.events` in the data dir).

use std::fs::{self, OpenOptions};
use std::io::Write;

use chrono::Local;
use serde_json::{json, Map, Value};

use crate::cli::{self, IdKind};
use crate::db;

const KEEP_LINES: usize = 1000;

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
    {
        let mut f = OpenOptions::new().create(true).append(true).open(&path).map_err(|e| e.to_string())?;
        f.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
        f.write_all(b"\n").map_err(|e| e.to_string())?;
    }
    db::restrict_private_file(&path);
    trim_events(&path)?;
    db::restrict_private_file(&path);
    Ok(())
}

fn event_line(args: &[String], result: &str) -> Result<String, String> {
    let mut obj = Map::new();
    obj.insert("ts".into(), json!(Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()));
    obj.insert("source".into(), json!("agent"));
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
    Ok(())
}

fn trim_events(path: &std::path::Path) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    if lines.len() <= KEEP_LINES {
        return Ok(());
    }
    let kept = lines[lines.len() - KEEP_LINES..].join("\n");
    fs::write(path, format!("{kept}\n")).map_err(|e| e.to_string())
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
}
