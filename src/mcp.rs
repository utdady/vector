//! MCP stdio server (`vector mcp`): newline-delimited JSON-RPC over stdin/stdout.
//! Tools wrap the same handlers as the agent CLI, plus read-only handoff.

use std::io::{BufRead, Read, Write};

use chrono::Local;
use serde_json::{json, Value};

use crate::cli;
use crate::db::Db;
use crate::handoff;

/// Spec revision we advertise. Clients may send an older/newer value; we still answer.
const PROTOCOL_VERSION: &str = "2025-03-26";

const SERVER_NAME: &str = "vector";

pub fn is_mcp(args: &[String]) -> bool {
    args.first().map(String::as_str) == Some("mcp")
}

/// `vector mcp [--read-only]`: returns whether write tools are disabled.
pub fn parse_serve_args(args: &[String]) -> Result<bool, String> {
    match args {
        [m] if m == "mcp" => Ok(false),
        [m, f] if m == "mcp" && f == "--read-only" => Ok(true),
        _ => Err("usage: vector mcp [--read-only]".into()),
    }
}

/// Longest JSON-RPC line accepted from an MCP client.
const MAX_MCP_LINE: usize = 1024 * 1024;

/// Run until stdin EOF. Unknown argv after `mcp` is rejected.
pub fn serve(args: &[String]) -> Result<(), String> {
    let mut args = args.to_vec();
    let taken = crate::agent::take_as(&mut args)?;
    if taken.is_some() {
        crate::agent::set_cli_as(taken);
    }
    let read_only = parse_serve_args(&args)?;
    let stdin = std::io::stdin();
    let mut reader = stdin.lock();
    loop {
        let mut buf = Vec::new();
        let n = reader
            .by_ref()
            .take((MAX_MCP_LINE + 1) as u64)
            .read_until(b'\n', &mut buf)
            .map_err(|e| format!("stdin read: {e}"))?;
        if n == 0 {
            break;
        }
        if buf.len() > MAX_MCP_LINE {
            return Err(format!("MCP line exceeds {MAX_MCP_LINE} bytes"));
        }
        let line = String::from_utf8(buf).map_err(|e| format!("stdin utf-8: {e}"))?;
        if line.trim().is_empty() {
            continue;
        }
        match handle_line(&line, read_only) {
            Handle::Reply(v) => write_msg(&v)?,
            Handle::Silent => {}
        }
    }
    Ok(())
}

enum Handle {
    Reply(Value),
    Silent,
}

fn handle_line(line: &str, read_only: bool) -> Handle {
    let msg: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return Handle::Reply(rpc_error(Value::Null, -32700, format!("parse error: {e}")));
        }
    };
    if !msg.is_object() {
        return Handle::Reply(rpc_error(Value::Null, -32600, "invalid request"));
    }
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    // JSON-RPC notification: no id → no response.
    let is_notification = id.is_none();
    let id = id.unwrap_or(Value::Null);

    match method {
        "initialize" => {
            note_client(msg.get("params"));
            Handle::Reply(rpc_ok(id, initialize_result()))
        }
        "notifications/initialized" | "initialized" => Handle::Silent,
        "ping" => {
            if is_notification {
                Handle::Silent
            } else {
                Handle::Reply(rpc_ok(id, json!({})))
            }
        }
        "tools/list" => {
            if is_notification {
                Handle::Silent
            } else {
                Handle::Reply(rpc_ok(id, json!({ "tools": tool_defs(read_only) })))
            }
        }
        "tools/call" => {
            if is_notification {
                Handle::Silent
            } else {
                let params = msg.get("params").cloned().unwrap_or(json!({}));
                Handle::Reply(rpc_ok(id, call_tool(&params, read_only)))
            }
        }
        "" => Handle::Reply(rpc_error(id, -32600, "missing method")),
        other => {
            if is_notification {
                Handle::Silent
            } else {
                Handle::Reply(rpc_error(id, -32601, format!("method not found: {other}")))
            }
        }
    }
}

fn note_client(params: Option<&Value>) {
    let info = params.and_then(|p| p.get("clientInfo"));
    let name = info.and_then(|c| c.get("name")).and_then(|v| v.as_str()).map(str::to_string);
    let title = info.and_then(|c| c.get("title")).and_then(|v| v.as_str()).map(str::to_string);
    crate::agent::set_mcp_client(name, title);
}

fn initialize_result() -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": {
            "tools": {}
        },
        "serverInfo": {
            "name": SERVER_NAME,
            "version": env!("CARGO_PKG_VERSION")
        }
    })
}

fn tool_defs(read_only: bool) -> Vec<Value> {
    let mut defs = vec![
        tool(
            "handoff",
            "Export the current plan as Markdown (same as vector --handoff). Read-only.",
            json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        ),
        tool(
            "tasks_today",
            "List overdue and due-today open tasks as compact Markdown (vector tasks today). Read-only.",
            json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        ),
        tool(
            "habits_week",
            "List this week's habits as compact Markdown (vector habits week). Read-only.",
            json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        ),
        tool(
            "task_done",
            "Mark an open task done (vector task done). Id may be t:123 or 123. Optional status note.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": ["string", "integer"], "description": "Task id (t:123 or 123)" },
                    "note": { "type": "string", "description": "Agent status note stored on the task" }
                },
                "required": ["id"],
                "additionalProperties": false
            }),
        ),
        tool(
            "task_add",
            "Add a goal-linked task (vector task add).",
            json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string" },
                    "goal": { "type": ["string", "integer"], "description": "Goal id (g:1 or 1)" },
                    "due": { "type": "string", "description": "YYYY-MM-DD" },
                    "priority": { "type": "string", "enum": ["high", "medium", "low"] }
                },
                "required": ["title", "goal"],
                "additionalProperties": false
            }),
        ),
        tool(
            "inbox_add",
            "Add an inbox task with no goal (vector inbox add).",
            json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string" }
                },
                "required": ["title"],
                "additionalProperties": false
            }),
        ),
        tool(
            "tasks_done",
            "Mark open tasks done (vector tasks done). ids may be t:123 or 123. One batch write; at most 30 ids per call; all or nothing. Optional status note applied to every id.",
            json!({
                "type": "object",
                "properties": {
                    "ids": {
                        "type": "array",
                        "items": { "type": ["string", "integer"] },
                        "description": "Task ids (t:123 or 123)"
                    },
                    "note": { "type": "string", "description": "Agent status note stored on each completed task" }
                },
                "required": ["ids"],
                "additionalProperties": false
            }),
        ),
        tool(
            "habit_log",
            "Log a habit for a date, default today (vector habit log). Idempotent. Optional status note; a note on an already-logged day updates that check-in.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": ["string", "integer"], "description": "Habit id (h:1 or 1)" },
                    "date": { "type": "string", "description": "YYYY-MM-DD" },
                    "note": { "type": "string", "description": "Status note for this check-in" }
                },
                "required": ["id"],
                "additionalProperties": false
            }),
        ),
        tool(
            "habits_log",
            "Log habits for a date, default today (vector habits log). Idempotent; at most 30 ids per call; all or nothing. Optional status note applied to every id.",
            json!({
                "type": "object",
                "properties": {
                    "ids": {
                        "type": "array",
                        "items": { "type": ["string", "integer"] },
                        "description": "Habit ids (h:1 or 1)"
                    },
                    "date": { "type": "string", "description": "YYYY-MM-DD" },
                    "note": { "type": "string", "description": "Status note for these check-ins" }
                },
                "required": ["ids"],
                "additionalProperties": false
            }),
        ),
        tool(
            "reschedule_overdue",
            "Move overdue one-off tasks to a date (vector tasks reschedule-overdue). Skips recurring instances and inactive goals. Moves at most 100 tasks per call, oldest first, and reports each task's previous due date and how many remain.",
            json!({
                "type": "object",
                "properties": {
                    "to_date": { "type": "string", "description": "YYYY-MM-DD, today or later" }
                },
                "required": ["to_date"],
                "additionalProperties": false
            }),
        ),
        tool(
            "metric_log",
            "Append a metric entry (vector metric log).",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": ["string", "integer"], "description": "Metric id (m:1 or 1)" },
                    "value": { "type": "number" },
                    "note": { "type": "string" },
                    "date": { "type": "string", "description": "YYYY-MM-DD" }
                },
                "required": ["id", "value"],
                "additionalProperties": false
            }),
        ),
        tool(
            "daily_get",
            "Read the daily log for a date, default today (vector daily get). Missing rows return empty fields. Read-only.",
            json!({
                "type": "object",
                "properties": {
                    "date": { "type": "string", "description": "YYYY-MM-DD" }
                },
                "additionalProperties": false
            }),
        ),
        tool(
            "daily_set",
            "Merge fields into the daily log for a date, default today (vector daily set). Omitted fields stay unchanged. Empty strings clear text fields. Effort is an integer 0–100.",
            json!({
                "type": "object",
                "properties": {
                    "date": { "type": "string", "description": "YYYY-MM-DD" },
                    "effort": { "type": "integer", "description": "0–100" },
                    "high": { "type": "string" },
                    "low": { "type": "string" },
                    "stress": { "type": "string" },
                    "action": { "type": "string" }
                },
                "additionalProperties": false
            }),
        ),
    ];
    if read_only {
        defs.retain(|t| matches!(t["name"].as_str(), Some("handoff" | "tasks_today" | "habits_week" | "daily_get")));
    }
    defs
}

/// MCP tool annotations: lets clients auto-approve reads and confirm writes.
fn tool_annotations(name: &str) -> Value {
    // task_done is not idempotent at the tool layer (already-done is an error); habit_log is.
    let (read_only, idempotent) = match name {
        "handoff" | "tasks_today" | "habits_week" | "daily_get" => (true, true),
        "habit_log" | "habits_log" => (false, true),
        _ => (false, false),
    };
    // Per the MCP definition, destructive = overwrites existing data rather than only adding.
    let destructive = name == "reschedule_overdue";
    json!({
        "readOnlyHint": read_only,
        "destructiveHint": destructive,
        "idempotentHint": idempotent,
        "openWorldHint": false
    })
}

fn tool(name: &str, description: &str, input_schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
        "annotations": tool_annotations(name)
    })
}

fn known_tool(name: &str) -> bool {
    matches!(
        name,
        "handoff"
            | "tasks_today"
            | "habits_week"
            | "daily_get"
            | "task_done"
            | "tasks_done"
            | "task_add"
            | "inbox_add"
            | "habit_log"
            | "habits_log"
            | "reschedule_overdue"
            | "metric_log"
            | "daily_set"
    )
}

fn is_read_tool(name: &str) -> bool {
    matches!(name, "handoff" | "tasks_today" | "habits_week" | "daily_get")
}

fn call_tool(params: &Value, read_only: bool) -> Value {
    let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
    if name.is_empty() {
        return tool_result("missing tool name".into(), true);
    }
    if !known_tool(name) {
        return tool_result(format!("unknown tool: {name}"), true);
    }
    // Enforced here too, so a client that calls a tool it was never shown cannot write.
    if read_only && !is_read_tool(name) {
        return tool_result("vector mcp is running with --read-only; write tools are disabled".into(), true);
    }
    let args = params.get("arguments").cloned().unwrap_or(json!({}));
    let result = match name {
        "handoff" => reject_unknown_keys(&args, &[]).and_then(|_| handoff_text()),
        "tasks_today" => tool_tasks_today(&args),
        "habits_week" => tool_habits_week(&args),
        "task_done" => tool_task_done(&args),
        "tasks_done" => tool_tasks_done(&args),
        "task_add" => tool_task_add(&args),
        "inbox_add" => tool_inbox_add(&args),
        "habit_log" => tool_habit_log(&args),
        "habits_log" => tool_habits_log(&args),
        "reschedule_overdue" => tool_reschedule_overdue(&args),
        "metric_log" => tool_metric_log(&args),
        "daily_get" => tool_daily_get(&args),
        "daily_set" => tool_daily_set(&args),
        _ => Err(format!("unknown tool: {name}")),
    };
    match result {
        Ok(text) => tool_result(text, false),
        Err(e) => tool_result(e, true),
    }
}

fn tool_result(text: String, is_error: bool) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": is_error
    })
}

fn handoff_text() -> Result<String, String> {
    let db = Db::open_default_readonly()?;
    let today = Local::now().date_naive();
    let opts = handoff::load_options(&db);
    let input = handoff::assemble(&db, today)?;
    Ok(handoff::build(&input, &opts, Local::now().fixed_offset()))
}

/// Accept string or integer JSON (models often pass bare numbers for ids).
fn req_str(args: &Value, key: &str) -> Result<String, String> {
    match args.get(key) {
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(s.clone()),
        Some(Value::String(_)) => Err(format!("empty {key}")),
        Some(Value::Number(n)) if n.is_i64() || n.is_u64() => Ok(n.to_string()),
        Some(_) => Err(format!("invalid {key}")),
        None => Err(format!("missing {key}")),
    }
}

fn opt_str(args: &Value, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("invalid {key}")),
    }
}

fn reject_unknown_keys(args: &Value, allowed: &[&str]) -> Result<(), String> {
    let Some(obj) = args.as_object() else {
        return Err("arguments must be an object".into());
    };
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unknown argument {key:?}"));
        }
    }
    Ok(())
}

fn parse_ids(raw: &[String], kind: cli::IdKind) -> Result<Vec<i64>, String> {
    raw.iter().map(|id| cli::parse_id(id, kind)).collect()
}

fn opt_date(args: &Value, key: &str) -> Result<Option<chrono::NaiveDate>, String> {
    match opt_str(args, key)? {
        None => Ok(None),
        Some(s) => s.parse().map(Some).map_err(|_| format!("{key} {s:?} is not YYYY-MM-DD")),
    }
}

fn finish_write(out: cli::WriteResult) -> Result<String, String> {
    cli::record_write(&out);
    Ok(out.text)
}

fn req_ids(args: &Value, key: &str) -> Result<Vec<String>, String> {
    let Some(Value::Array(items)) = args.get(key) else {
        return Err(format!("missing {key} array"));
    };
    if items.is_empty() {
        return Err(format!("empty {key}"));
    }
    let mut out = Vec::new();
    for item in items {
        match item {
            Value::String(s) if !s.trim().is_empty() => out.push(s.clone()),
            Value::Number(n) if n.is_i64() || n.is_u64() => out.push(n.to_string()),
            _ => return Err(format!("invalid {key}")),
        }
    }
    Ok(out)
}

fn tool_tasks_today(args: &Value) -> Result<String, String> {
    reject_unknown_keys(args, &[])?;
    cli::run(&["tasks".into(), "today".into()])
}

fn tool_habits_week(args: &Value) -> Result<String, String> {
    reject_unknown_keys(args, &[])?;
    cli::run(&["habits".into(), "week".into()])
}

fn tool_task_done(args: &Value) -> Result<String, String> {
    reject_unknown_keys(args, &["id", "note"])?;
    let id = cli::parse_id(&req_str(args, "id")?, cli::IdKind::Task)?;
    let note = opt_str(args, "note")?;
    let db = cli::open_cli_write()?;
    finish_write(cli::task_done(&db, id, note.as_deref(), true)?)
}

fn tool_tasks_done(args: &Value) -> Result<String, String> {
    reject_unknown_keys(args, &["ids", "note"])?;
    let ids = parse_ids(&req_ids(args, "ids")?, cli::IdKind::Task)?;
    let note = opt_str(args, "note")?;
    let db = cli::open_cli_write()?;
    finish_write(cli::tasks_done(&db, &ids, note.as_deref(), true)?)
}

fn tool_habits_log(args: &Value) -> Result<String, String> {
    reject_unknown_keys(args, &["ids", "date", "note"])?;
    let ids = parse_ids(&req_ids(args, "ids")?, cli::IdKind::Habit)?;
    let date = opt_date(args, "date")?.unwrap_or_else(|| Local::now().date_naive());
    let note = opt_str(args, "note")?;
    let db = cli::open_cli_write()?;
    finish_write(cli::habits_log(&db, &ids, date, note.as_deref(), true)?)
}

fn tool_reschedule_overdue(args: &Value) -> Result<String, String> {
    reject_unknown_keys(args, &["to_date"])?;
    let to = req_str(args, "to_date")?;
    let to = to.parse().map_err(|_| format!("to_date {to:?} is not YYYY-MM-DD"))?;
    let db = cli::open_cli_write()?;
    finish_write(cli::reschedule_overdue(&db, to, true)?)
}

fn tool_task_add(args: &Value) -> Result<String, String> {
    reject_unknown_keys(args, &["title", "goal", "due", "priority"])?;
    let title = req_str(args, "title")?;
    let goal = cli::parse_id(&req_str(args, "goal")?, cli::IdKind::Goal)?;
    let due = opt_str(args, "due")?;
    let priority = opt_str(args, "priority")?.unwrap_or_else(|| "medium".into());
    let db = cli::open_cli_write()?;
    finish_write(cli::task_add_fields(&db, &title, Some(goal), due, &priority, false, true)?)
}

fn tool_inbox_add(args: &Value) -> Result<String, String> {
    reject_unknown_keys(args, &["title"])?;
    let title = req_str(args, "title")?;
    let db = cli::open_cli_write()?;
    finish_write(cli::task_add_fields(&db, &title, None, None, "medium", true, true)?)
}

fn tool_habit_log(args: &Value) -> Result<String, String> {
    reject_unknown_keys(args, &["id", "date", "note"])?;
    let id = cli::parse_id(&req_str(args, "id")?, cli::IdKind::Habit)?;
    let date = opt_date(args, "date")?.unwrap_or_else(|| Local::now().date_naive());
    let note = opt_str(args, "note")?;
    let db = cli::open_cli_write()?;
    finish_write(cli::habit_log(&db, id, date, note.as_deref(), true)?)
}

fn tool_daily_get(args: &Value) -> Result<String, String> {
    reject_unknown_keys(args, &["date"])?;
    let date = opt_date(args, "date")?.unwrap_or_else(|| Local::now().date_naive());
    let db = cli::open_cli_read()?;
    cli::daily_get(&db, date, false)
}

/// Present string, including empty — empty clears the stored daily-log field.
fn opt_present_str(args: &Value, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("invalid {key}")),
    }
}

fn daily_text(args: &Value, key: &str) -> Result<Option<Option<String>>, String> {
    match opt_present_str(args, key)? {
        None => Ok(None),
        Some(s) => Ok(Some(crate::db::cap_status_note(Some(&s)))),
    }
}

fn tool_daily_set(args: &Value) -> Result<String, String> {
    reject_unknown_keys(args, &["date", "effort", "high", "low", "stress", "action"])?;
    let date = opt_date(args, "date")?.unwrap_or_else(|| Local::now().date_naive());
    let effort = match args.get("effort") {
        None => None,
        Some(Value::Number(n)) if n.is_i64() || n.is_u64() => n.as_i64(),
        Some(Value::String(s)) if !s.trim().is_empty() => {
            Some(s.trim().parse().map_err(|_| "invalid effort".to_string())?)
        }
        Some(_) => return Err("invalid effort".into()),
    };
    let db = cli::open_cli_write()?;
    finish_write(cli::daily_set_fields(
        &db,
        cli::DailySet {
            date,
            effort,
            high: daily_text(args, "high")?,
            low: daily_text(args, "low")?,
            stress: daily_text(args, "stress")?,
            action: daily_text(args, "action")?,
        },
        true,
    )?)
}

fn tool_metric_log(args: &Value) -> Result<String, String> {
    reject_unknown_keys(args, &["id", "value", "note", "date"])?;
    let id = cli::parse_id(&req_str(args, "id")?, cli::IdKind::Metric)?;
    let value = args
        .get("value")
        .and_then(|v| {
            v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).or_else(|| v.as_i64().map(|i| i as f64))
        })
        .ok_or_else(|| "missing or invalid value".to_string())?;
    if !value.is_finite() {
        return Err("metric value must be finite".into());
    }
    let note = opt_str(args, "note")?;
    let date = opt_date(args, "date")?.unwrap_or_else(|| Local::now().date_naive());
    let db = cli::open_cli_write()?;
    finish_write(cli::metric_log(&db, id, date, value, note.as_deref(), true)?)
}

fn rpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn rpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into()
        }
    })
}

fn write_msg(v: &Value) -> Result<(), String> {
    // Compact JSON on one line — MCP forbids embedded newlines in messages.
    let mut line = serde_json::to_string(v).map_err(|e| format!("encode: {e}"))?;
    line.push('\n');
    let mut out = std::io::stdout().lock();
    out.write_all(line.as_bytes()).map_err(|e| format!("stdout write: {e}"))?;
    out.flush().map_err(|e| format!("stdout flush: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply_of(line: &str) -> Value {
        match handle_line(line, false) {
            Handle::Reply(v) => v,
            Handle::Silent => panic!("expected reply"),
        }
    }

    fn reply_ro(line: &str) -> Value {
        match handle_line(line, true) {
            Handle::Reply(v) => v,
            Handle::Silent => panic!("expected reply"),
        }
    }

    #[test]
    fn initialize_lists_server_info() {
        let v = reply_of(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
        assert_eq!(v["result"]["protocolVersion"], PROTOCOL_VERSION);
        assert_eq!(v["result"]["serverInfo"]["name"], SERVER_NAME);
        assert!(v["result"]["capabilities"]["tools"].is_object());
    }

    #[test]
    fn initialized_notification_is_silent() {
        let line = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        assert!(matches!(handle_line(line, false), Handle::Silent));
    }

    #[test]
    fn tools_list_includes_core_tools() {
        let v = reply_of(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
        let tools = v["result"]["tools"].as_array().expect("tools array");
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        assert!(names.contains(&"handoff"));
        assert!(names.contains(&"tasks_today"));
        assert!(names.contains(&"habits_week"));
        assert!(names.contains(&"task_done"));
        assert!(names.contains(&"tasks_done"));
        assert!(names.contains(&"task_add"));
        assert!(names.contains(&"inbox_add"));
        assert!(names.contains(&"habit_log"));
        assert!(names.contains(&"habits_log"));
        assert!(names.contains(&"reschedule_overdue"));
        assert!(names.contains(&"metric_log"));
        assert!(names.contains(&"daily_get"));
        assert!(names.contains(&"daily_set"));
    }

    #[test]
    fn unknown_tool_is_tool_error_not_rpc_error() {
        let v = reply_of(r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"nope","arguments":{}}}"#);
        assert_eq!(v["result"]["isError"], true);
        let text = v["result"]["content"][0]["text"].as_str().unwrap_or("");
        assert!(text.contains("unknown tool"), "{text}");
        let v = reply_ro(
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"nonexistent_tool","arguments":{}}}"#,
        );
        assert_eq!(v["result"]["isError"], true);
        let text = v["result"]["content"][0]["text"].as_str().unwrap_or("");
        assert!(text.contains("unknown tool"), "{text}");
        assert!(!text.contains("read-only"), "{text}");
    }

    #[test]
    fn read_only_lists_only_reads() {
        let v = reply_ro(r#"{"jsonrpc":"2.0","id":9,"method":"tools/list"}"#);
        let tools = v["result"]["tools"].as_array().expect("tools array");
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        assert_eq!(names, vec!["handoff", "tasks_today", "habits_week", "daily_get"]);
    }

    #[test]
    fn read_only_rejects_write_calls_even_when_unlisted() {
        // Must return before any CLI handler runs (no database access).
        let v = reply_ro(
            r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"task_done","arguments":{"id":"t:1"}}}"#,
        );
        assert_eq!(v["result"]["isError"], true);
        let text = v["result"]["content"][0]["text"].as_str().unwrap_or("");
        assert!(text.contains("read-only"), "{text}");
        let v = reply_ro(
            r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"tasks_done","arguments":{"ids":["t:1"]}}}"#,
        );
        assert_eq!(v["result"]["isError"], true);
        let text = v["result"]["content"][0]["text"].as_str().unwrap_or("");
        assert!(text.contains("read-only"), "{text}");
        let v = reply_ro(
            r#"{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"daily_set","arguments":{"effort":70}}}"#,
        );
        assert_eq!(v["result"]["isError"], true);
        let text = v["result"]["content"][0]["text"].as_str().unwrap_or("");
        assert!(text.contains("read-only"), "{text}");
    }

    #[test]
    fn tools_carry_annotations() {
        let v = reply_of(r#"{"jsonrpc":"2.0","id":11,"method":"tools/list"}"#);
        let tools = v["result"]["tools"].as_array().expect("tools array");
        let by = |n: &str| tools.iter().find(|t| t["name"] == n).unwrap_or_else(|| panic!("tool {n}"));
        assert_eq!(by("handoff")["annotations"]["readOnlyHint"], true);
        assert_eq!(by("tasks_today")["annotations"]["readOnlyHint"], true);
        assert_eq!(by("habits_week")["annotations"]["readOnlyHint"], true);
        assert_eq!(by("daily_get")["annotations"]["readOnlyHint"], true);
        assert_eq!(by("daily_get")["annotations"]["idempotentHint"], true);
        for n in
            ["task_done", "tasks_done", "task_add", "inbox_add", "habit_log", "habits_log", "metric_log", "daily_set"]
        {
            assert_eq!(by(n)["annotations"]["readOnlyHint"], false, "{n}");
            assert_eq!(by(n)["annotations"]["destructiveHint"], false, "{n}");
        }
        assert_eq!(by("reschedule_overdue")["annotations"]["readOnlyHint"], false);
        assert_eq!(by("reschedule_overdue")["annotations"]["destructiveHint"], true);
        assert_eq!(by("habit_log")["annotations"]["idempotentHint"], true);
        assert_eq!(by("habits_log")["annotations"]["idempotentHint"], true);
        assert_eq!(by("task_done")["annotations"]["idempotentHint"], false);
        assert_eq!(by("metric_log")["annotations"]["idempotentHint"], false);
        assert_eq!(by("daily_set")["annotations"]["idempotentHint"], false);
    }

    #[test]
    fn serve_args_parse() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(parse_serve_args(&s(&["mcp"])), Ok(false));
        assert_eq!(parse_serve_args(&s(&["mcp", "--read-only"])), Ok(true));
        assert!(parse_serve_args(&s(&["mcp", "--readonly"])).is_err());
        assert!(parse_serve_args(&s(&["mcp", "--read-only", "x"])).is_err());
        assert!(parse_serve_args(&s(&[])).is_err());
    }

    #[test]
    fn ping_returns_empty_object() {
        let v = reply_of(r#"{"jsonrpc":"2.0","id":4,"method":"ping"}"#);
        assert_eq!(v["result"], json!({}));
    }

    #[test]
    fn parse_error_has_null_id() {
        let v = reply_of("not-json");
        assert_eq!(v["id"], Value::Null);
        assert_eq!(v["error"]["code"], -32700);
    }

    #[test]
    fn method_not_found() {
        let v = reply_of(r#"{"jsonrpc":"2.0","id":5,"method":"no/such"}"#);
        assert_eq!(v["error"]["code"], -32601);
    }

    #[test]
    fn tool_result_escapes_newlines_in_wire_json() {
        let v = tool_result("line1\nline2".into(), false);
        let wire = serde_json::to_string(&rpc_ok(json!(1), v)).unwrap();
        assert!(!wire.contains('\n'), "wire must be single-line: {wire}");
        assert!(wire.contains(r"line1\nline2"));
    }

    #[test]
    fn req_str_and_opt_str() {
        let args = json!({"title": "hi", "due": "2026-01-01", "empty": "", "id": 102, "goal": 1});
        assert_eq!(req_str(&args, "title").unwrap(), "hi");
        assert_eq!(req_str(&args, "id").unwrap(), "102");
        assert_eq!(req_str(&args, "goal").unwrap(), "1");
        assert!(req_str(&args, "missing").is_err());
        assert_eq!(opt_str(&args, "due").unwrap().as_deref(), Some("2026-01-01"));
        assert_eq!(opt_str(&args, "empty").unwrap(), None);
        assert!(opt_str(&json!({"note": 123}), "note").is_err());
        assert_eq!(opt_present_str(&args, "empty").unwrap().as_deref(), Some(""));
        assert_eq!(opt_present_str(&args, "missing").unwrap(), None);
        assert!(opt_present_str(&json!({"high": 1}), "high").is_err());
        let ids = req_ids(&json!({"ids": ["t:2", 3]}), "ids").unwrap();
        assert_eq!(ids, vec!["t:2".to_string(), "3".to_string()]);
        assert!(req_ids(&json!({}), "ids").is_err());
        assert!(req_ids(&json!({"ids": []}), "ids").is_err());
        assert!(reject_unknown_keys(&json!({"title": "x", "notes": "typo"}), &["title"]).is_err());
    }

    #[test]
    fn inbox_add_accepts_dash_prefixed_title_and_rejects_unknown_keys() {
        let _guard = crate::db::DATA_DIR_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("vector_mcp_dash_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let prev = std::env::var_os("VECTOR_DATA_DIR");
        std::env::set_var("VECTOR_DATA_DIR", &dir);
        let restore = || match &prev {
            Some(v) => std::env::set_var("VECTOR_DATA_DIR", v),
            None => std::env::remove_var("VECTOR_DATA_DIR"),
        };
        let result = std::panic::catch_unwind(|| {
            let extra = reply_of(
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"inbox_add","arguments":{"title":"MCP task","extra_typo_field":"ignored?"}}}"#,
            );
            assert_eq!(extra["result"]["isError"], true);
            let text = extra["result"]["content"][0]["text"].as_str().unwrap_or("");
            assert!(text.contains("unknown argument"), "{text}");
            let bad_note = reply_of(
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"inbox_add","arguments":{"title":"ok","note":123}}}"#,
            );
            assert_eq!(bad_note["result"]["isError"], true);
            let v = reply_of(
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"inbox_add","arguments":{"title":"- bullet mcp task"}}}"#,
            );
            assert_eq!(v["result"]["isError"], false, "{}", v["result"]["content"][0]["text"]);
            let text = v["result"]["content"][0]["text"].as_str().unwrap_or("");
            assert!(text.contains("- bullet mcp task"), "{text}");
            let json_title = reply_of(
                r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"inbox_add","arguments":{"title":"--json"}}}"#,
            );
            assert_eq!(json_title["result"]["isError"], false, "{}", json_title["result"]["content"][0]["text"]);
        });
        restore();
        let _ = std::fs::remove_dir_all(&dir);
        if let Err(p) = result {
            std::panic::resume_unwind(p);
        }
    }

    #[test]
    fn initialize_client_info_names_the_created_task() {
        let _guard = crate::db::DATA_DIR_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::agent::reset_for_test();
        let dir = std::env::temp_dir().join(format!("vector_mcp_client_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let prev = std::env::var_os("VECTOR_DATA_DIR");
        let prev_agent = std::env::var_os("VECTOR_AGENT");
        std::env::set_var("VECTOR_DATA_DIR", &dir);
        std::env::remove_var("VECTOR_AGENT");
        let restore = || {
            match &prev {
                Some(v) => std::env::set_var("VECTOR_DATA_DIR", v),
                None => std::env::remove_var("VECTOR_DATA_DIR"),
            }
            match &prev_agent {
                Some(v) => std::env::set_var("VECTOR_AGENT", v),
                None => std::env::remove_var("VECTOR_AGENT"),
            }
        };
        let result = std::panic::catch_unwind(|| {
            let init = reply_of(
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"codex-mcp-client","title":"Codex"}}}"#,
            );
            assert!(init["result"]["serverInfo"].is_object());
            let added = reply_of(
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"inbox_add","arguments":{"title":"From codex"}}}"#,
            );
            assert_eq!(added["result"]["isError"], false, "{}", added);
            let db = crate::db::Db::open(&dir.join("vector.db")).unwrap();
            let task = db.list_tasks(true).unwrap().into_iter().find(|t| t.title == "From codex").unwrap();
            let agent = db.list_agents().unwrap().into_iter().find(|a| Some(a.id) == task.source_agent_id).unwrap();
            assert_eq!(agent.display_name, "Codex");
            assert_eq!(agent.match_key, "codex");
        });
        restore();
        crate::agent::reset_for_test();
        let _ = std::fs::remove_dir_all(&dir);
        if let Err(p) = result {
            std::panic::resume_unwind(p);
        }
    }
}
