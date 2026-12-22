//! Headless write commands for agents (`vector task …`, `habit log`, …).
//! Success JSON goes to stdout only; errors to stderr with a non-zero exit.

use chrono::{Local, NaiveDate};

use crate::db::{self, Db};
use crate::models::{NewTask, WriteSource};

pub const USAGE: &str = "\
usage:
  vector --version | -V
  vector --help | -h
  vector mcp [--read-only]
  vector --handoff [--out|-o <path.md>]
  vector --import <template.json>
  vector --import-todo <list.json>
  vector task done <id> [--json]
  vector task add --title <text> --goal <id> [--due YYYY-MM-DD] [--priority high|medium|low] [--json]
  vector inbox add --title <text> [--json]
  vector habit log <id> [--date YYYY-MM-DD] [--json]
  vector metric log <id> <value> [--note <text>] [--date YYYY-MM-DD] [--json]
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdKind {
    Task,
    Goal,
    Habit,
    Metric,
}

impl IdKind {
    fn prefix(self) -> &'static str {
        match self {
            IdKind::Task => "t",
            IdKind::Goal => "g",
            IdKind::Habit => "h",
            IdKind::Metric => "m",
        }
    }
}

/// Parse `t:123`, `T:123`, or bare `123` into an id. Wrong letter prefix is an error.
pub fn parse_id(raw: &str, expected: IdKind) -> Result<i64, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(format!("missing {} id", expected.prefix()));
    }
    let (kind, num) = if let Some((p, rest)) = s.split_once(':') {
        let letter = p.trim().to_ascii_lowercase();
        let want = expected.prefix();
        if letter != want {
            return Err(format!("expected {want}:… id, got {raw:?}"));
        }
        (expected, rest.trim())
    } else {
        (expected, s)
    };
    let _ = kind;
    num.parse::<i64>()
        .map_err(|_| {
            format!("invalid {} id {raw:?} (need digits, optional {}: prefix)", expected.prefix(), expected.prefix())
        })
        .and_then(|id| {
            if id <= 0 {
                Err(format!("invalid {} id {raw:?} (must be positive)", expected.prefix()))
            } else {
                Ok(id)
            }
        })
}

fn flag_json(args: &[String]) -> bool {
    args.iter().any(|a| a == "--json")
}

/// True for CLI flags (`--due`, `-h`); false for bare values including negatives (`-3`).
fn looks_like_flag(a: &str) -> bool {
    if !a.starts_with('-') || a == "-" {
        return false;
    }
    // Metric values and similar numeric literals are not flags.
    if a.parse::<f64>().is_ok() {
        return false;
    }
    true
}

/// Reject unknown `-` / `--` flags. `allowed` lists full names like `--title` (not `--json` alone —
/// `--json` is always permitted).
fn check_flags(args: &[String], allowed: &[&str]) -> Result<(), String> {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if !looks_like_flag(a) {
            i += 1;
            continue;
        }
        let flag = a.split_once('=').map(|(f, _)| f).unwrap_or(a);
        if flag == "--json" {
            i += 1;
            continue;
        }
        if !allowed.contains(&flag) {
            return Err(format!("unknown flag {flag}"));
        }
        if !a.contains('=') {
            // Value flags consume the next non-flag token when present.
            if args.get(i + 1).is_some_and(|n| !looks_like_flag(n)) {
                i += 2;
                continue;
            }
        }
        i += 1;
    }
    Ok(())
}

fn take_opt<'a>(args: &'a [String], name: &str) -> Result<Option<&'a str>, String> {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == name || a.starts_with(&format!("{name}=")) {
            if let Some(v) = a.strip_prefix(&format!("{name}=")) {
                return Ok(Some(v));
            }
            return match args.get(i + 1) {
                Some(v) if !looks_like_flag(v) => Ok(Some(v.as_str())),
                _ => Err(format!("missing value for {name}")),
            };
        }
        i += 1;
    }
    Ok(None)
}

fn require_title(args: &[String]) -> Result<String, String> {
    let t = take_opt(args, "--title")?.unwrap_or("").trim();
    if t.is_empty() {
        return Err("missing --title".into());
    }
    Ok(t.to_string())
}

fn parse_date_opt(args: &[String]) -> Result<Option<NaiveDate>, String> {
    match take_opt(args, "--date")? {
        None => Ok(None),
        Some(s) => s.parse::<NaiveDate>().map(Some).map_err(|_| format!("--date {s:?} is not YYYY-MM-DD")),
    }
}

/// True when argv is a write subcommand (not `--version` / `--help` — those are handled in `main`).
pub fn is_agent_cli(args: &[String]) -> bool {
    matches!(args.first().map(String::as_str), Some("task" | "inbox" | "habit" | "metric"))
}

fn backup(db: &Db) -> Result<(), String> {
    db::reserve_agent_write(db)?;
    db::backup_before_agent_write(&db.conn)
}

/// Run a write subcommand. On success returns human or JSON text for stdout.
pub fn run(args: &[String]) -> Result<String, String> {
    let json = flag_json(args);
    let mut db = Db::open_default_cli()?;
    match args.first().map(String::as_str) {
        Some("task") => run_task(&mut db, &args[1..], json),
        Some("inbox") => run_inbox(&mut db, &args[1..], json),
        Some("habit") => run_habit(&mut db, &args[1..], json),
        Some("metric") => run_metric(&mut db, &args[1..], json),
        Some(other) => Err(format!("unknown command {other:?}\n{USAGE}")),
        None => Err(USAGE.trim_end().into()),
    }
}

fn run_task(db: &mut Db, args: &[String], json: bool) -> Result<String, String> {
    match args.first().map(String::as_str) {
        Some("done") => {
            check_flags(args, &[])?;
            let id_raw = args.get(1).ok_or("usage: vector task done <id> [--json]")?;
            if id_raw.starts_with('-') {
                return Err("usage: vector task done <id> [--json]".into());
            }
            // Only id + optional --json (already allowed by check_flags).
            for a in args.iter().skip(2) {
                if a.as_str() != "--json" {
                    return Err(format!("unexpected argument {a:?}"));
                }
            }
            let id = parse_id(id_raw, IdKind::Task)?;
            task_done(db, id, json)
        }
        Some("add") => {
            check_flags(args, &["--title", "--goal", "--due", "--priority"])?;
            task_add(db, args, json, false)
        }
        Some(other) => Err(format!("usage: vector task <done|add> … (unknown {other:?})")),
        None => Err("usage: vector task <done|add> …".into()),
    }
}

fn run_inbox(db: &mut Db, args: &[String], json: bool) -> Result<String, String> {
    match args.first().map(String::as_str) {
        Some("add") => {
            check_flags(args, &["--title"])?;
            task_add(db, args, json, true)
        }
        _ => Err("usage: vector inbox add --title <text> [--json]".into()),
    }
}

fn run_habit(db: &mut Db, args: &[String], json: bool) -> Result<String, String> {
    match args.first().map(String::as_str) {
        Some("log") => {
            check_flags(args, &["--date"])?;
            let id_raw = args.get(1).ok_or("usage: vector habit log <id> [--date YYYY-MM-DD] [--json]")?;
            if id_raw.starts_with('-') {
                return Err("usage: vector habit log <id> [--date YYYY-MM-DD] [--json]".into());
            }
            let id = parse_id(id_raw, IdKind::Habit)?;
            let date = parse_date_opt(args)?.unwrap_or_else(|| Local::now().date_naive());
            habit_log(db, id, date, json)
        }
        _ => Err("usage: vector habit log <id> [--date YYYY-MM-DD] [--json]".into()),
    }
}

fn run_metric(db: &mut Db, args: &[String], json: bool) -> Result<String, String> {
    match args.first().map(String::as_str) {
        Some("log") => {
            check_flags(args, &["--note", "--date"])?;
            let id_raw =
                args.get(1).ok_or("usage: vector metric log <id> <value> [--note …] [--date YYYY-MM-DD] [--json]")?;
            if id_raw.starts_with('-') {
                return Err("usage: vector metric log <id> <value> …".into());
            }
            let id = parse_id(id_raw, IdKind::Metric)?;
            let value_raw = args.get(2).ok_or("usage: vector metric log <id> <value> …")?;
            if looks_like_flag(value_raw) {
                return Err("usage: vector metric log <id> <value> …".into());
            }
            let value: f64 = value_raw.parse().map_err(|_| format!("invalid metric value {value_raw:?}"))?;
            if !value.is_finite() {
                return Err("metric value must be finite".into());
            }
            let note = take_opt(args, "--note")?;
            let date = parse_date_opt(args)?.unwrap_or_else(|| Local::now().date_naive());
            metric_log(db, id, date, value, note, json)
        }
        _ => Err("usage: vector metric log <id> <value> [--note …] [--date YYYY-MM-DD] [--json]".into()),
    }
}

/// Completing the task that owns the running timer must not leave that timer ticking. The GUI opens
/// a save dialog; headless paths (toast Done, CLI, MCP) save the elapsed time like the Done button.
/// Returns the minutes saved, or `None` when no timer is running on this task.
fn save_timer_for_task(db: &Db, task_id: i64) -> Result<Option<i64>, String> {
    let Some(t) = db.active_timer().map_err(db::format_db_error)? else {
        return Ok(None);
    };
    if t.task_id != Some(task_id) {
        return Ok(None);
    }
    let secs = crate::timer::elapsed_secs(t.started, Local::now().naive_local());
    let minutes = crate::timer::default_minutes(secs);
    db.finish_timer(t.id, minutes * 60).map_err(db::format_db_error)?;
    Ok(Some(minutes))
}

fn task_done(db: &Db, id: i64, json: bool) -> Result<String, String> {
    let (title, done_at) =
        db.task_row(id).map_err(db::format_db_error)?.ok_or_else(|| format!("task t:{id} not found"))?;
    if done_at.is_some() {
        return Err(format!("task t:{id} is already done"));
    }
    backup(db)?;
    let saved = save_timer_for_task(db, id)?;
    let now = Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    db.set_task_done(id, Some(&now)).map_err(db::format_db_error)?;
    if json {
        let extra = saved.map(|m| format!(",\"timer_saved_minutes\":{m}")).unwrap_or_default();
        Ok(format!(
            "{{\"ok\":true,\"action\":\"task.done\",\"id\":{id},\"title\":{}{extra}}}\n",
            serde_json::to_string(&title).unwrap_or_else(|_| "\"\"".into())
        ))
    } else {
        let extra = saved.map(|m| format!("timer saved: {m} min\n")).unwrap_or_default();
        Ok(format!("done t:{id} {title}\n{extra}"))
    }
}

fn task_add(db: &Db, args: &[String], json: bool, inbox: bool) -> Result<String, String> {
    let title = require_title(args)?;
    let goal_id = if inbox {
        None
    } else if let Some(g) = take_opt(args, "--goal")? {
        let gid = parse_id(g, IdKind::Goal)?;
        if !db.goal_exists(gid).map_err(db::format_db_error)? {
            return Err(format!("goal g:{gid} not found"));
        }
        Some(gid)
    } else {
        return Err("vector task add requires --goal <id> (or use inbox add)".into());
    };
    let due = take_opt(args, "--due")?.map(|s| s.to_string());
    if let Some(ref d) = due {
        if d.parse::<NaiveDate>().is_err() {
            return Err(format!("--due {d:?} is not YYYY-MM-DD"));
        }
    }
    let priority = take_opt(args, "--priority")?.unwrap_or("medium");
    if !["high", "medium", "low"].contains(&priority) {
        return Err("priority must be high, medium or low".into());
    }
    backup(db)?;
    let id = db
        .add_task(&NewTask {
            goal_id,
            title: title.clone(),
            due_date: due.clone(),
            priority: priority.into(),
            source: WriteSource::Agent,
            ..Default::default()
        })
        .map_err(db::format_db_error)?;
    let action = if inbox { "inbox.add" } else { "task.add" };
    if json {
        Ok(format!(
            "{{\"ok\":true,\"action\":\"{action}\",\"id\":{id},\"title\":{},\"goal_id\":{},\"due_date\":{},\"priority\":{}}}\n",
            serde_json::to_string(&title).unwrap_or_else(|_| "\"\"".into()),
            goal_id.map(|g| g.to_string()).unwrap_or_else(|| "null".into()),
            due.as_ref()
                .map(|d| serde_json::to_string(d).unwrap_or_else(|_| "null".into()))
                .unwrap_or_else(|| "null".into()),
            serde_json::to_string(priority).unwrap_or_else(|_| "\"medium\"".into()),
        ))
    } else {
        Ok(format!("created t:{id} {title}\n"))
    }
}

fn habit_log(db: &Db, id: i64, date: NaiveDate, json: bool) -> Result<String, String> {
    if !db.habit_exists(id).map_err(db::format_db_error)? {
        return Err(format!("habit h:{id} not found"));
    }
    // Idempotent already-logged: no mutation → no backup.
    if db.habit_logged(id, date).map_err(db::format_db_error)? {
        return if json {
            Ok(format!("{{\"ok\":true,\"action\":\"habit.log\",\"id\":{id},\"date\":\"{date}\",\"inserted\":false}}\n"))
        } else {
            Ok(format!("already logged h:{id} on {date}\n"))
        };
    }
    backup(db)?;
    let inserted = db.ensure_habit_logged(id, date, WriteSource::Agent).map_err(db::format_db_error)?;
    if json {
        Ok(format!(
            "{{\"ok\":true,\"action\":\"habit.log\",\"id\":{id},\"date\":\"{date}\",\"inserted\":{}}}\n",
            if inserted { "true" } else { "false" }
        ))
    } else {
        Ok(format!("logged h:{id} on {date}\n"))
    }
}

fn metric_log(db: &Db, id: i64, date: NaiveDate, value: f64, note: Option<&str>, json: bool) -> Result<String, String> {
    if !db.metric_exists(id).map_err(db::format_db_error)? {
        return Err(format!("metric m:{id} not found"));
    }
    backup(db)?;
    db.add_entry(id, date, value, note, WriteSource::Agent).map_err(db::format_db_error)?;
    if json {
        let note_json =
            note.map(|n| serde_json::to_string(n).unwrap_or_else(|_| "null".into())).unwrap_or_else(|| "null".into());
        Ok(format!(
            "{{\"ok\":true,\"action\":\"metric.log\",\"id\":{id},\"date\":\"{date}\",\"value\":{value},\"note\":{note_json}}}\n"
        ))
    } else {
        Ok(format!("logged m:{id} {value} on {date}\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task_with_timer_started_minutes_ago(db: &Db, title: &str, minutes: i64) -> i64 {
        db.conn.execute("INSERT INTO tasks (title, priority) VALUES (?1, 'medium')", [title]).unwrap();
        let id = db.conn.last_insert_rowid();
        let started_at = Local::now().naive_local() - chrono::Duration::minutes(minutes);
        let started = started_at.format("%Y-%m-%dT%H:%M:%S").to_string();
        db.start_timer(Some(id), title, &started, None).unwrap();
        id
    }

    #[test]
    fn completing_the_timed_task_saves_and_stops_the_timer() {
        let db = Db::open_in_memory().unwrap();
        let id = task_with_timer_started_minutes_ago(&db, "write report", 25);
        let saved = save_timer_for_task(&db, id).unwrap();
        assert_eq!(saved, Some(25));
        assert!(db.active_timer().unwrap().is_none(), "timer must be stopped");
    }

    #[test]
    fn completing_another_task_leaves_the_timer_running() {
        let db = Db::open_in_memory().unwrap();
        let timed = task_with_timer_started_minutes_ago(&db, "timed", 5);
        db.conn.execute("INSERT INTO tasks (title, priority) VALUES ('other', 'medium')", []).unwrap();
        let other = db.conn.last_insert_rowid();
        assert_eq!(save_timer_for_task(&db, other).unwrap(), None);
        let t = db.active_timer().unwrap().expect("timer still running");
        assert_eq!(t.task_id, Some(timed));
    }

    #[test]
    fn no_timer_means_nothing_to_save() {
        let db = Db::open_in_memory().unwrap();
        db.conn.execute("INSERT INTO tasks (title, priority) VALUES ('t', 'medium')", []).unwrap();
        let id = db.conn.last_insert_rowid();
        assert_eq!(save_timer_for_task(&db, id).unwrap(), None);
    }

    #[test]
    fn parse_id_accepts_prefix_and_bare() {
        assert_eq!(parse_id("t:12", IdKind::Task).unwrap(), 12);
        assert_eq!(parse_id("12", IdKind::Task).unwrap(), 12);
        assert_eq!(parse_id("G:3", IdKind::Goal).unwrap(), 3);
        assert_eq!(parse_id(" h:9 ", IdKind::Habit).unwrap(), 9);
        assert!(parse_id("t:12", IdKind::Goal).is_err());
        assert!(parse_id("0", IdKind::Task).is_err());
        assert!(parse_id("abc", IdKind::Task).is_err());
    }

    #[test]
    fn check_flags_rejects_unknown() {
        let args = ["add".into(), "--title".into(), "x".into(), "--deu".into(), "2026-12-20".into()];
        let err = check_flags(&args, &["--title", "--goal", "--due", "--priority"]).unwrap_err();
        assert!(err.contains("--deu"), "{err}");
    }

    #[test]
    fn check_flags_allows_known() {
        let args = ["add".into(), "--title".into(), "x".into(), "--goal".into(), "1".into(), "--json".into()];
        assert!(check_flags(&args, &["--title", "--goal", "--due", "--priority"]).is_ok());
    }

    #[test]
    fn check_flags_allows_negative_metric_value() {
        let args = ["log".into(), "m:1".into(), "-3".into(), "--json".into()];
        assert!(check_flags(&args, &["--note", "--date"]).is_ok());
        assert!(!looks_like_flag("-3"));
        assert!(!looks_like_flag("-3.5"));
        assert!(looks_like_flag("--note"));
        assert!(looks_like_flag("-h"));
    }
}
