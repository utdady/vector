//! Headless agent commands (`vector task …`, `habit log`, compact reads, …).
//! Success JSON goes to stdout only; errors to stderr with a non-zero exit.

use chrono::{Local, NaiveDate};

use crate::db::{self, Db};
use crate::handoff;
use crate::models::{NewTask, WriteSource};

/// Max ids accepted by one batch write (`tasks done`, `habits log`).
pub const BATCH_ID_CAP: usize = 30;

pub const USAGE: &str = "\
usage:
  vector --version | -V
  vector --help | -h
  vector mcp [--read-only]
  vector --handoff [--out|-o <path.md>]
  vector --import <template.json>
  vector --import-todo <list.json>
  vector tasks today
  vector habits week
  vector task done <id> [--note <text>] [--json]
  vector tasks done <id> [<id>...] [--note <text>] [--json]
  vector tasks reschedule-overdue --to YYYY-MM-DD [--json]
  vector task add --title <text> --goal <id> [--due YYYY-MM-DD] [--priority high|medium|low] [--json]
  vector inbox add --title <text> [--json]
  vector habit log <id> [--date YYYY-MM-DD] [--note <text>] [--json]
  vector habits log <id> [<id>...] [--date YYYY-MM-DD] [--note <text>] [--json]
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

fn parse_note(args: &[String]) -> Result<Option<String>, String> {
    Ok(db::cap_status_note(take_opt(args, "--note")?))
}

fn json_note_field(note: Option<&str>) -> String {
    match note {
        Some(n) => format!(",\"note\":{}", serde_json::to_string(n).unwrap_or_else(|_| "\"\"".into())),
        None => String::new(),
    }
}

/// Reject unexpected positionals after the command's required args, allowing `--json` and listed flags.
fn reject_extra_args(args: &[String], start: usize, value_flags: &[&str]) -> Result<(), String> {
    let mut i = start;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--json" {
            i += 1;
            continue;
        }
        if let Some(flag) = value_flags.iter().copied().find(|f| a == *f || a.starts_with(&format!("{f}="))) {
            if a.contains('=') || a != flag {
                i += 1;
            } else {
                i += 2;
            }
            continue;
        }
        return Err(format!("unexpected argument {a:?}"));
    }
    Ok(())
}

/// True when argv is an agent CLI subcommand (not `--version` / `--help` — those are handled in `main`).
pub fn is_agent_cli(args: &[String]) -> bool {
    matches!(args.first().map(String::as_str), Some("task" | "tasks" | "inbox" | "habit" | "habits" | "metric"))
}

fn is_read_cli(args: &[String]) -> bool {
    matches!(
        (args.first().map(String::as_str), args.get(1).map(String::as_str)),
        (Some("tasks"), Some("today")) | (Some("habits"), Some("week"))
    )
}

fn backup(db: &Db) -> Result<(), String> {
    db::reserve_agent_write(db)?;
    db::backup_before_agent_write(&db.conn)
}

/// Run an agent subcommand. On success returns human, Markdown, or JSON text for stdout.
pub fn run(args: &[String]) -> Result<String, String> {
    if is_read_cli(args) {
        return run_read(args);
    }
    let json = flag_json(args);
    let mut db = Db::open_default_cli()?;
    let (text, mutated) = match args.first().map(String::as_str) {
        Some("task") => run_task(&mut db, &args[1..], json),
        Some("tasks") => run_tasks(&mut db, &args[1..], json),
        Some("inbox") => run_inbox(&mut db, &args[1..], json),
        Some("habit") => run_habit(&mut db, &args[1..], json),
        Some("habits") => run_habits(&mut db, &args[1..], json),
        Some("metric") => run_metric(&mut db, &args[1..], json),
        Some(other) => Err(format!("unknown command {other:?}\n{USAGE}")),
        None => Err(USAGE.trim_end().into()),
    }?;
    if mutated {
        crate::events::record_cli_write(args, &text);
    }
    Ok(text)
}

fn run_read(args: &[String]) -> Result<String, String> {
    check_flags(args, &[])?;
    for a in args.iter().skip(2) {
        if a.as_str() != "--json" {
            return Err(format!("unexpected argument {a:?}"));
        }
    }
    let db = Db::open_default_readonly()?;
    let today = Local::now().date_naive();
    let input = handoff::assemble(&db, today)?;
    match (args.first().map(String::as_str), args.get(1).map(String::as_str)) {
        (Some("tasks"), Some("today")) => Ok(handoff::compact_tasks_today(&input, today)),
        (Some("habits"), Some("week")) => Ok(handoff::compact_habits_week(&input)),
        _ => Err(USAGE.trim_end().into()),
    }
}

fn run_task(db: &mut Db, args: &[String], json: bool) -> Result<(String, bool), String> {
    match args.first().map(String::as_str) {
        Some("done") => {
            check_flags(args, &["--note"])?;
            let id_raw = args.get(1).ok_or("usage: vector task done <id> [--note <text>] [--json]")?;
            if id_raw.starts_with('-') {
                return Err("usage: vector task done <id> [--note <text>] [--json]".into());
            }
            reject_extra_args(args, 2, &["--note"])?;
            let id = parse_id(id_raw, IdKind::Task)?;
            let note = parse_note(args)?;
            task_done(db, id, note.as_deref(), json)
        }
        Some("add") => {
            check_flags(args, &["--title", "--goal", "--due", "--priority"])?;
            task_add(db, args, json, false).map(|text| (text, true))
        }
        Some(other) => Err(format!("usage: vector task <done|add> … (unknown {other:?})")),
        None => Err("usage: vector task <done|add> …".into()),
    }
}

fn run_tasks(db: &mut Db, args: &[String], json: bool) -> Result<(String, bool), String> {
    match args.first().map(String::as_str) {
        Some("today") => Err("usage: vector tasks today".into()),
        Some("done") => {
            check_flags(args, &["--note"])?;
            let ids = collect_ids(
                &args[1..],
                IdKind::Task,
                "usage: vector tasks done <id> [<id>...] [--note <text>] [--json]",
            )?;
            let note = parse_note(args)?;
            tasks_done(db, &ids, note.as_deref(), json)
        }
        Some("reschedule-overdue") => {
            check_flags(args, &["--to"])?;
            let raw =
                take_opt(args, "--to")?.ok_or("usage: vector tasks reschedule-overdue --to YYYY-MM-DD [--json]")?;
            let to = raw.parse::<NaiveDate>().map_err(|_| format!("--to {raw:?} is not YYYY-MM-DD"))?;
            reschedule_overdue(db, to, json)
        }
        Some(other) => Err(format!("usage: vector tasks <today|done|reschedule-overdue> … (unknown {other:?})")),
        None => Err("usage: vector tasks <today|done|reschedule-overdue> …".into()),
    }
}

fn run_inbox(db: &mut Db, args: &[String], json: bool) -> Result<(String, bool), String> {
    match args.first().map(String::as_str) {
        Some("add") => {
            check_flags(args, &["--title"])?;
            task_add(db, args, json, true).map(|text| (text, true))
        }
        _ => Err("usage: vector inbox add --title <text> [--json]".into()),
    }
}

fn run_habit(db: &mut Db, args: &[String], json: bool) -> Result<(String, bool), String> {
    match args.first().map(String::as_str) {
        Some("log") => {
            check_flags(args, &["--date", "--note"])?;
            let id_raw =
                args.get(1).ok_or("usage: vector habit log <id> [--date YYYY-MM-DD] [--note <text>] [--json]")?;
            if id_raw.starts_with('-') {
                return Err("usage: vector habit log <id> [--date YYYY-MM-DD] [--note <text>] [--json]".into());
            }
            let id = parse_id(id_raw, IdKind::Habit)?;
            let date = parse_date_opt(args)?.unwrap_or_else(|| Local::now().date_naive());
            let note = parse_note(args)?;
            habit_log(db, id, date, note.as_deref(), json)
        }
        _ => Err("usage: vector habit log <id> [--date YYYY-MM-DD] [--note <text>] [--json]".into()),
    }
}

fn run_habits(db: &mut Db, args: &[String], json: bool) -> Result<(String, bool), String> {
    match args.first().map(String::as_str) {
        Some("week") => Err("usage: vector habits week".into()),
        Some("log") => {
            check_flags(args, &["--date", "--note"])?;
            let ids = collect_ids(
                &args[1..],
                IdKind::Habit,
                "usage: vector habits log <id> [<id>...] [--date YYYY-MM-DD] [--note <text>] [--json]",
            )?;
            let date = parse_date_opt(args)?.unwrap_or_else(|| Local::now().date_naive());
            let note = parse_note(args)?;
            habits_log(db, &ids, date, note.as_deref(), json)
        }
        Some(other) => Err(format!("usage: vector habits <week|log> … (unknown {other:?})")),
        None => Err("usage: vector habits <week|log> …".into()),
    }
}

fn run_metric(db: &mut Db, args: &[String], json: bool) -> Result<(String, bool), String> {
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
            metric_log(db, id, date, value, note, json).map(|text| (text, true))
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

fn task_done(db: &Db, id: i64, note: Option<&str>, json: bool) -> Result<(String, bool), String> {
    let note = db::cap_status_note(note);
    let note = note.as_deref();
    let (title, done_at) =
        db.task_row(id).map_err(db::format_db_error)?.ok_or_else(|| format!("task t:{id} not found"))?;
    if done_at.is_some() {
        return Err(format!("task t:{id} is already done"));
    }
    backup(db)?;
    let saved = save_timer_for_task(db, id)?;
    let now = Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    db.set_task_done(id, Some(&now)).map_err(db::format_db_error)?;
    if let Some(n) = note {
        db.set_task_agent_note(id, n).map_err(db::format_db_error)?;
    }
    let text = if json {
        let extra = saved.map(|m| format!(",\"timer_saved_minutes\":{m}")).unwrap_or_default();
        let note_json = json_note_field(note);
        format!(
            "{{\"ok\":true,\"action\":\"task.done\",\"id\":{id},\"title\":{}{extra}{note_json}}}\n",
            serde_json::to_string(&title).unwrap_or_else(|_| "\"\"".into())
        )
    } else {
        let extra = saved.map(|m| format!("timer saved: {m} min\n")).unwrap_or_default();
        format!("done t:{id} {title}\n{extra}")
    };
    Ok((text, true))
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

fn habit_log(db: &Db, id: i64, date: NaiveDate, note: Option<&str>, json: bool) -> Result<(String, bool), String> {
    let note = db::cap_status_note(note);
    let note = note.as_deref();
    if !db.habit_exists(id).map_err(db::format_db_error)? {
        return Err(format!("habit h:{id} not found"));
    }
    // Idempotent already-logged: no mutation → no backup, unless a status note is supplied.
    if db.habit_logged(id, date).map_err(db::format_db_error)? {
        if let Some(n) = note {
            backup(db)?;
            db.set_habit_log_note(id, date, n).map_err(db::format_db_error)?;
            let text = if json {
                format!(
                    "{{\"ok\":true,\"action\":\"habit.log\",\"id\":{id},\"date\":\"{date}\",\"inserted\":false{}}}\n",
                    json_note_field(Some(n))
                )
            } else {
                format!("updated note h:{id} on {date}\n")
            };
            return Ok((text, true));
        }
        let text = if json {
            format!("{{\"ok\":true,\"action\":\"habit.log\",\"id\":{id},\"date\":\"{date}\",\"inserted\":false}}\n")
        } else {
            format!("already logged h:{id} on {date}\n")
        };
        return Ok((text, false));
    }
    backup(db)?;
    let inserted = db.ensure_habit_logged(id, date, WriteSource::Agent, note).map_err(db::format_db_error)?;
    let text = if json {
        format!(
            "{{\"ok\":true,\"action\":\"habit.log\",\"id\":{id},\"date\":\"{date}\",\"inserted\":{}{}}}\n",
            if inserted { "true" } else { "false" },
            json_note_field(note)
        )
    } else {
        format!("logged h:{id} on {date}\n")
    };
    Ok((text, inserted))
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

fn collect_ids(args: &[String], kind: IdKind, usage: &str) -> Result<Vec<i64>, String> {
    let mut raw = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--json" {
            i += 1;
            continue;
        }
        if a == "--date" || a == "--to" || a == "--note" {
            i += 2;
            continue;
        }
        if a.starts_with("--date=") || a.starts_with("--to=") || a.starts_with("--note=") {
            i += 1;
            continue;
        }
        if looks_like_flag(a) {
            return Err(format!("unexpected argument {a:?}"));
        }
        raw.push(parse_id(a, kind)?);
        i += 1;
    }
    normalize_ids(raw, usage)
}

fn normalize_ids(ids: Vec<i64>, usage: &str) -> Result<Vec<i64>, String> {
    if ids.is_empty() {
        return Err(usage.into());
    }
    let mut out = Vec::new();
    for id in ids {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    if out.len() > BATCH_ID_CAP {
        return Err(format!("batch is limited to {BATCH_ID_CAP} ids"));
    }
    Ok(out)
}

fn tasks_done(db: &Db, ids: &[i64], note: Option<&str>, json: bool) -> Result<(String, bool), String> {
    let note = db::cap_status_note(note);
    let note = note.as_deref();
    let ids = normalize_ids(ids.to_vec(), "missing task ids")?;
    let mut rows = Vec::new();
    for &id in &ids {
        let (title, done_at) =
            db.task_row(id).map_err(db::format_db_error)?.ok_or_else(|| format!("task t:{id} not found"))?;
        if done_at.is_some() {
            return Err(format!("task t:{id} is already done"));
        }
        rows.push((id, title));
    }
    backup(db)?;
    let now = Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    let mut timer_saved = None;
    for &(id, _) in &rows {
        if let Some(mins) = save_timer_for_task(db, id)? {
            timer_saved = Some(mins);
        }
        db.set_task_done(id, Some(&now)).map_err(db::format_db_error)?;
        if let Some(n) = note {
            db.set_task_agent_note(id, n).map_err(db::format_db_error)?;
        }
    }
    let text = if json {
        let ids_json = rows.iter().map(|(id, _)| id.to_string()).collect::<Vec<_>>().join(",");
        let extra = timer_saved.map(|m| format!(",\"timer_saved_minutes\":{m}")).unwrap_or_default();
        let note_json = json_note_field(note);
        format!("{{\"ok\":true,\"action\":\"tasks.done\",\"ids\":[{ids_json}]{extra}{note_json}}}\n")
    } else {
        let mut out = String::new();
        for (id, title) in rows {
            out.push_str(&format!("done t:{id} {title}\n"));
        }
        if let Some(m) = timer_saved {
            out.push_str(&format!("timer saved: {m} min\n"));
        }
        out
    };
    Ok((text, true))
}

fn habits_log(db: &Db, ids: &[i64], date: NaiveDate, note: Option<&str>, json: bool) -> Result<(String, bool), String> {
    let note = db::cap_status_note(note);
    let note = note.as_deref();
    let ids = normalize_ids(ids.to_vec(), "missing habit ids")?;
    for &id in &ids {
        if !db.habit_exists(id).map_err(db::format_db_error)? {
            return Err(format!("habit h:{id} not found"));
        }
    }
    let mut pending = Vec::new();
    let mut already = Vec::new();
    for &id in &ids {
        if db.habit_logged(id, date).map_err(db::format_db_error)? {
            already.push(id);
        } else {
            pending.push(id);
        }
    }
    let note_updates = note.is_some() && !already.is_empty();
    let mutated = !pending.is_empty() || note_updates;
    if mutated {
        backup(db)?;
        for id in &pending {
            db.ensure_habit_logged(*id, date, WriteSource::Agent, note).map_err(db::format_db_error)?;
        }
        if let Some(n) = note {
            for id in &already {
                db.set_habit_log_note(*id, date, n).map_err(db::format_db_error)?;
            }
        }
    }
    let text = if json {
        let ids_json = ids.iter().map(|id| id.to_string()).collect::<Vec<_>>().join(",");
        let inserted_json = pending.iter().map(|id| id.to_string()).collect::<Vec<_>>().join(",");
        format!(
            "{{\"ok\":true,\"action\":\"habits.log\",\"ids\":[{ids_json}],\"date\":\"{date}\",\"inserted\":[{inserted_json}]{}}}\n",
            json_note_field(note)
        )
    } else {
        let mut out = String::new();
        for id in ids {
            if pending.contains(&id) {
                out.push_str(&format!("logged h:{id} on {date}\n"));
            } else if note.is_some() {
                out.push_str(&format!("updated note h:{id} on {date}\n"));
            } else {
                out.push_str(&format!("already logged h:{id} on {date}\n"));
            }
        }
        out
    };
    Ok((text, mutated))
}

fn goal_is_active_status(status: &str) -> bool {
    let s = status.trim();
    s.is_empty() || s.eq_ignore_ascii_case("active")
}

fn reschedule_overdue(db: &Db, to: NaiveDate, json: bool) -> Result<(String, bool), String> {
    let today = Local::now().date_naive();
    if to < today {
        return Err(format!("--to {to} is before today {today}"));
    }
    let goals = db.list_goals().map_err(db::format_db_error)?;
    let active: std::collections::HashSet<i64> =
        goals.iter().filter(|g| goal_is_active_status(&g.status)).map(|g| g.id).collect();
    let known: std::collections::HashSet<i64> = goals.iter().map(|g| g.id).collect();
    let mut moved = Vec::new();
    let mut skipped: Vec<(i64, &'static str)> = Vec::new();
    for t in db.list_tasks(false).map_err(db::format_db_error)? {
        let Some(due) = t.due_date.as_deref().and_then(|s| s.parse::<NaiveDate>().ok()) else {
            continue;
        };
        if due >= today {
            continue;
        }
        if let Some(gid) = t.goal_id {
            if !known.contains(&gid) || !active.contains(&gid) {
                skipped.push((t.id, "inactive goal"));
                continue;
            }
        }
        if t.recurrence_id.is_some() && !t.detached {
            skipped.push((t.id, "recurring"));
            continue;
        }
        moved.push(t.id);
    }
    if !moved.is_empty() {
        backup(db)?;
        for id in &moved {
            db.set_task_due(*id, Some(to)).map_err(db::format_db_error)?;
        }
    }
    let mutated = !moved.is_empty();
    let text = if json {
        let moved_json = moved.iter().map(|id| id.to_string()).collect::<Vec<_>>().join(",");
        let skipped_json = skipped
            .iter()
            .map(|(id, reason)| format!("{{\"id\":{id},\"reason\":{}}}", serde_json::to_string(reason).unwrap()))
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "{{\"ok\":true,\"action\":\"tasks.reschedule_overdue\",\"to_date\":\"{to}\",\"moved\":[{moved_json}],\"skipped\":[{skipped_json}]}}\n"
        )
    } else {
        let mut out = format!("rescheduled {} overdue task(s) to {to}\n", moved.len());
        for id in &moved {
            out.push_str(&format!("moved t:{id}\n"));
        }
        for (id, reason) in skipped {
            out.push_str(&format!("skipped t:{id} ({reason})\n"));
        }
        out
    };
    Ok((text, mutated))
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

    fn add_open_task(db: &Db, title: &str, due: Option<&str>) -> i64 {
        db.add_task(&NewTask {
            title: title.into(),
            due_date: due.map(|s| s.to_string()),
            priority: "medium".into(),
            ..Default::default()
        })
        .unwrap()
    }

    fn write_slots(db: &Db) -> usize {
        db.app_setting("agent_write_times")
            .unwrap()
            .as_deref()
            .and_then(|s| serde_json::from_str::<Vec<i64>>(s).ok())
            .map(|v| v.len())
            .unwrap_or(0)
    }

    #[test]
    fn collect_ids_dedupes_and_caps() {
        let ids =
            collect_ids(&["t:2".into(), "2".into(), "t:3".into(), "--json".into()], IdKind::Task, "usage").unwrap();
        assert_eq!(ids, vec![2, 3]);
        let too_many: Vec<String> = (1..=31).map(|n| n.to_string()).collect();
        let err = collect_ids(&too_many, IdKind::Task, "usage").unwrap_err();
        assert!(err.contains("30"), "{err}");
        assert!(collect_ids(&[], IdKind::Task, "usage: need ids").is_err());
    }

    #[test]
    fn tasks_done_completes_a_batch_as_one_write() {
        let db = Db::open_in_memory().unwrap();
        let a = add_open_task(&db, "one", None);
        let b = add_open_task(&db, "two", None);
        let (out, _) = tasks_done(&db, &[a, b], None, true).unwrap();
        assert!(out.contains("\"action\":\"tasks.done\""), "{out}");
        assert!(db.task_row(a).unwrap().unwrap().1.is_some());
        assert!(db.task_row(b).unwrap().unwrap().1.is_some());
        assert_eq!(write_slots(&db), 1);
    }

    #[test]
    fn tasks_done_rejects_missing_or_already_done_before_mutating() {
        let db = Db::open_in_memory().unwrap();
        let a = add_open_task(&db, "keep", None);
        let b = add_open_task(&db, "done", None);
        db.set_task_done(b, Some("2026-12-01T09:00:00")).unwrap();
        let err = tasks_done(&db, &[a, 999], None, false).unwrap_err();
        assert!(err.contains("not found"), "{err}");
        assert!(db.task_row(a).unwrap().unwrap().1.is_none());
        let err = tasks_done(&db, &[a, b], None, false).unwrap_err();
        assert!(err.contains("already done"), "{err}");
        assert!(db.task_row(a).unwrap().unwrap().1.is_none());
        assert_eq!(write_slots(&db), 0);
    }

    #[test]
    fn habits_log_batch_is_idempotent_and_one_write() {
        let db = Db::open_in_memory().unwrap();
        let g = db.add_goal("G", "Health", 30).unwrap();
        db.conn.execute("INSERT INTO habits (goal_id,name,target_per_week) VALUES (?1,'Walk',3)", [g]).unwrap();
        let h1 = db.conn.last_insert_rowid();
        db.conn.execute("INSERT INTO habits (goal_id,name,target_per_week) VALUES (?1,'Read',3)", [g]).unwrap();
        let h2 = db.conn.last_insert_rowid();
        let date = Local::now().date_naive();
        habits_log(&db, &[h1, h2], date, None, true).unwrap();
        assert!(db.habit_logged(h1, date).unwrap());
        assert!(db.habit_logged(h2, date).unwrap());
        assert_eq!(write_slots(&db), 1);
        habits_log(&db, &[h1, h2], date, None, false).unwrap();
        assert_eq!(write_slots(&db), 1, "already-logged batch must not consume another write slot");
        let err = habits_log(&db, &[h1, 999], date, None, false).unwrap_err();
        assert!(err.contains("not found"), "{err}");
    }

    #[test]
    fn reschedule_overdue_moves_one_offs_and_skips_series() {
        let db = Db::open_in_memory().unwrap();
        let today = Local::now().date_naive();
        let yesterday = (today - chrono::Duration::days(1)).to_string();
        let moved = add_open_task(&db, "late one-off", Some(&yesterday));
        let paused_goal = db.add_goal("Paused", "X", 10).unwrap();
        db.conn.execute("UPDATE goals SET status='paused' WHERE id=?1", [paused_goal]).unwrap();
        let paused_task = db
            .add_task(&NewTask {
                goal_id: Some(paused_goal),
                title: "paused overdue".into(),
                due_date: Some(yesterday.clone()),
                priority: "medium".into(),
                ..Default::default()
            })
            .unwrap();
        let rid = db
            .add_recurrence(
                "Water",
                None,
                "medium",
                "",
                &serde_json::to_string(&crate::recur::Rule::daily()).unwrap(),
                today - chrono::Duration::days(3),
                0,
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO tasks (title, priority, due_date, recurrence_id, occurrence_date, detached)
                 VALUES ('series instance', 'medium', ?1, ?2, ?1, 0)",
                rusqlite::params![yesterday, rid],
            )
            .unwrap();
        let series = db.conn.last_insert_rowid();
        let to = today;
        let (out, _) = reschedule_overdue(&db, to, true).unwrap();
        assert!(out.contains(&format!("\"moved\":[{moved}]")) || out.contains(&format!("{moved}")), "{out}");
        let due: String = db.conn.query_row("SELECT due_date FROM tasks WHERE id=?1", [moved], |r| r.get(0)).unwrap();
        assert_eq!(due, to.to_string());
        let paused_due: String =
            db.conn.query_row("SELECT due_date FROM tasks WHERE id=?1", [paused_task], |r| r.get(0)).unwrap();
        assert_eq!(paused_due, yesterday);
        let series_due: String =
            db.conn.query_row("SELECT due_date FROM tasks WHERE id=?1", [series], |r| r.get(0)).unwrap();
        assert_eq!(series_due, yesterday);
        assert!(out.contains("inactive goal"), "{out}");
        assert!(out.contains("recurring"), "{out}");
        assert_eq!(write_slots(&db), 1);
        let err = reschedule_overdue(&db, today - chrono::Duration::days(1), false).unwrap_err();
        assert!(err.contains("before today"), "{err}");
    }

    #[test]
    fn task_done_stores_agent_note() {
        let db = Db::open_in_memory().unwrap();
        let id = add_open_task(&db, "ship", None);
        let (out, mutated) = task_done(&db, id, Some("  shipped the draft  "), true).unwrap();
        assert!(mutated);
        assert!(out.contains("\"note\":\"shipped the draft\""), "{out}");
        assert_eq!(db.task_agent_note(id).unwrap().as_deref(), Some("shipped the draft"));
        let notes = db.get_task_notes(id).unwrap().unwrap_or_default();
        assert!(notes.is_empty(), "human notes must stay untouched: {notes}");
    }

    #[test]
    fn tasks_done_applies_the_same_note() {
        let db = Db::open_in_memory().unwrap();
        let a = add_open_task(&db, "one", None);
        let b = add_open_task(&db, "two", None);
        tasks_done(&db, &[a, b], Some("batch"), true).unwrap();
        assert_eq!(db.task_agent_note(a).unwrap().as_deref(), Some("batch"));
        assert_eq!(db.task_agent_note(b).unwrap().as_deref(), Some("batch"));
    }

    #[test]
    fn habit_log_note_inserts_and_updates_already_logged() {
        let db = Db::open_in_memory().unwrap();
        let g = db.add_goal("G", "Health", 30).unwrap();
        db.conn.execute("INSERT INTO habits (goal_id,name,target_per_week) VALUES (?1,'Walk',3)", [g]).unwrap();
        let h = db.conn.last_insert_rowid();
        let date = Local::now().date_naive();
        let (_, mutated) = habit_log(&db, h, date, Some("morning"), true).unwrap();
        assert!(mutated);
        assert_eq!(db.habit_log_note(h, date).unwrap().as_deref(), Some("morning"));
        assert_eq!(write_slots(&db), 1);
        let (out, mutated) = habit_log(&db, h, date, None, true).unwrap();
        assert!(!mutated, "{out}");
        assert!(out.contains("\"inserted\":false"), "{out}");
        assert_eq!(write_slots(&db), 1, "already-logged without note must stay a no-op");
        let (_, mutated) = habit_log(&db, h, date, Some("evening"), true).unwrap();
        assert!(mutated);
        assert_eq!(db.habit_log_note(h, date).unwrap().as_deref(), Some("evening"));
        assert_eq!(write_slots(&db), 2);
    }

    #[test]
    fn cli_run_appends_events_for_mutations_only() {
        let _guard = db::DATA_DIR_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("vector_cli_events_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let prev = std::env::var_os("VECTOR_DATA_DIR");
        std::env::set_var("VECTOR_DATA_DIR", &dir);
        let restore = || match &prev {
            Some(v) => std::env::set_var("VECTOR_DATA_DIR", v),
            None => std::env::remove_var("VECTOR_DATA_DIR"),
        };
        let result = std::panic::catch_unwind(|| {
            let db_path = dir.join("vector.db");
            let task_id;
            let habit_id;
            {
                let db = Db::open(&db_path).unwrap();
                let g = db.add_goal("G", "Health", 30).unwrap();
                task_id = db
                    .add_task(&NewTask {
                        goal_id: Some(g),
                        title: "ship".into(),
                        priority: "medium".into(),
                        ..Default::default()
                    })
                    .unwrap();
                db.conn.execute("INSERT INTO habits (goal_id,name,target_per_week) VALUES (?1,'Walk',3)", [g]).unwrap();
                habit_id = db.conn.last_insert_rowid();
            }
            run(&["tasks".into(), "today".into()]).unwrap();
            let events = dir.join("vector.events");
            assert!(!events.exists(), "reads must not create vector.events");
            run(&["task".into(), "done".into(), task_id.to_string(), "--json".into()]).unwrap();
            let after_done = std::fs::read_to_string(&events).unwrap();
            assert!(after_done.contains("\"event\":\"task.done\""), "{after_done}");
            run(&["habit".into(), "log".into(), habit_id.to_string(), "--json".into()]).unwrap();
            let after_log = std::fs::read_to_string(&events).unwrap();
            assert_eq!(after_log.lines().count(), 2, "{after_log}");
            run(&["habit".into(), "log".into(), habit_id.to_string(), "--json".into()]).unwrap();
            let after_noop = std::fs::read_to_string(&events).unwrap();
            assert_eq!(after_noop.lines().count(), 2, "no-op habit log must not append: {after_noop}");
        });
        restore();
        let _ = std::fs::remove_dir_all(&dir);
        if let Err(p) = result {
            std::panic::resume_unwind(p);
        }
    }
}
