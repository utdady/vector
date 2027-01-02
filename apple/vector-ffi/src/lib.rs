//! Coarse JSON bridge. Swift asks for a screen snapshot and sends commands.
//! SQLite stays on the Rust side, behind a mutex.

use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use chrono::{Local, NaiveDate};
use serde::{Deserialize, Serialize};
use vector_core::db::{format_db_error, Db};
use vector_core::models::{NewTask, Task, WriteSource};
use vector_core::quickadd::{self, RemindSpec};

pub struct VectorHandle {
    db: Mutex<Db>,
}

fn last_open_error_slot() -> &'static Mutex<String> {
    static LAST: OnceLock<Mutex<String>> = OnceLock::new();
    LAST.get_or_init(|| Mutex::new(String::new()))
}

fn set_last_open_error(message: impl Into<String>) {
    if let Ok(mut slot) = last_open_error_slot().lock() {
        *slot = message.into();
    }
}

/// Last `vector_open` / [`VectorHandle::open`] failure, or empty when the last open succeeded.
pub fn last_open_error() -> String {
    last_open_error_slot().lock().map(|s| s.clone()).unwrap_or_default()
}

/// Record an open failure that never reached [`VectorHandle::open`], such as a bad JNI string.
pub fn record_open_error(message: impl Into<String>) {
    set_last_open_error(message);
}

impl VectorHandle {
    pub fn open(path: &Path) -> Result<Self, String> {
        match Self::open_inner(path) {
            Ok(handle) => {
                set_last_open_error("");
                Ok(handle)
            }
            Err(e) => {
                set_last_open_error(&e);
                Err(e)
            }
        }
    }

    fn open_inner(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let db = Db::open(path).map_err(format_db_error)?;
        db.generate_recurrences(chrono::Local::now().date_naive()).map_err(format_db_error)?;
        Ok(Self { db: Mutex::new(db) })
    }

    pub fn snapshot_json(&self) -> String {
        match self.db.lock() {
            Ok(db) => match snapshot(&db) {
                Ok(s) => serde_json::to_string(&s)
                    .unwrap_or_else(|e| serde_json::json!({ "error": e.to_string() }).to_string()),
                Err(e) => serde_json::json!({ "error": e }).to_string(),
            },
            Err(_) => serde_json::json!({ "error": "database lock failed" }).to_string(),
        }
    }

    pub fn command_json(&self, command: &str) -> String {
        let parsed: Command = match serde_json::from_str(command) {
            Ok(c) => c,
            Err(e) => return serde_json::json!({ "error": e.to_string() }).to_string(),
        };
        match self.db.lock() {
            Ok(db) => {
                if let Err(e) = db.generate_recurrences(today()).map_err(format_db_error) {
                    return serde_json::json!({ "error": e }).to_string();
                }
                match apply(&db, parsed) {
                    Ok(()) => match snapshot(&db) {
                        Ok(s) => serde_json::to_string(&s)
                            .unwrap_or_else(|e| serde_json::json!({ "error": e.to_string() }).to_string()),
                        Err(e) => serde_json::json!({ "error": e }).to_string(),
                    },
                    Err(e) => serde_json::json!({ "error": e }).to_string(),
                }
            }
            Err(_) => serde_json::json!({ "error": "database lock failed" }).to_string(),
        }
    }
}

#[derive(Serialize)]
struct Snapshot {
    today: String,
    today_tasks: Vec<TaskRow>,
    inbox_triage: Vec<TaskRow>,
    inbox_due: Vec<TaskRow>,
    upcoming: Vec<TaskRow>,
    goals: Vec<GoalRow>,
    habits: Vec<HabitRow>,
    effort_pct: Option<i64>,
    weekly_effort: Option<f64>,
    error: Option<String>,
}

#[derive(Serialize)]
struct TaskRow {
    id: i64,
    title: String,
    due_date: Option<String>,
    due_time: Option<String>,
    priority: String,
    tags: String,
    done: bool,
    goal_id: Option<i64>,
    goal_title: Option<String>,
    overdue: bool,
    notes: String,
    step_done: i64,
    step_total: i64,
}

#[derive(Serialize)]
struct GoalRow {
    id: i64,
    title: String,
    category: String,
    status: String,
    progress: Option<f64>,
    open_tasks: usize,
}

#[derive(Serialize)]
struct HabitRow {
    id: i64,
    name: String,
    goal_title: String,
    target_per_week: i64,
    logged_today: bool,
    week_count: i64,
    streak: u32,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Command {
    Add {
        text: String,
        #[serde(default)]
        default_due_today: bool,
    },
    SetDone {
        id: i64,
        done: bool,
    },
    SetDue {
        id: i64,
        due: Option<String>,
    },
    UpdateTask {
        id: i64,
        title: String,
        #[serde(default)]
        notes: String,
        #[serde(default)]
        priority: String,
        due: Option<String>,
    },
    DeleteTask {
        id: i64,
    },
    ToggleHabit {
        id: i64,
    },
    AddGoal {
        title: String,
        area: String,
    },
}

fn today() -> NaiveDate {
    Local::now().date_naive()
}

fn now_iso() -> String {
    Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

unsafe fn cstr<'a>(ptr: *const c_char) -> Result<&'a str, String> {
    if ptr.is_null() {
        return Err("missing string".into());
    }
    CStr::from_ptr(ptr).to_str().map_err(|_| "string is not utf-8".into())
}

fn into_c(text: String) -> *mut c_char {
    CString::new(text).map(CString::into_raw).unwrap_or(std::ptr::null_mut())
}

fn error_json(message: impl ToString) -> *mut c_char {
    into_c(serde_json::json!({ "error": message.to_string() }).to_string())
}

fn goal_title(goals: &[vector_core::models::Goal], id: Option<i64>) -> Option<String> {
    let id = id?;
    goals.iter().find(|g| g.id == id).map(|g| g.title.clone())
}

fn row(task: &Task, goals: &[vector_core::models::Goal], today: &str) -> TaskRow {
    let overdue = task.done_at.is_none() && task.due_date.as_deref().is_some_and(|d| d < today);
    TaskRow {
        id: task.id,
        title: task.title.clone(),
        due_date: task.due_date.clone(),
        due_time: task.due_time.clone(),
        priority: task.priority.clone(),
        tags: task.tags.clone(),
        done: task.done_at.is_some(),
        goal_id: task.goal_id,
        goal_title: goal_title(goals, task.goal_id),
        overdue,
        notes: task.notes.clone(),
        step_done: task.step_done,
        step_total: task.step_total,
    }
}

fn snapshot(db: &Db) -> Result<Snapshot, String> {
    let today = today();
    let goals = db.list_goals().map_err(format_db_error)?;
    let tasks = db.list_cache_tasks(today).map_err(format_db_error)?;
    let today_s = today.to_string();
    let progress = db.goal_progress_all().map_err(format_db_error)?;
    let checkins = db.list_habit_checkins(today).map_err(format_db_error)?;

    let today_tasks = tasks
        .iter()
        .filter(|t| match (&t.done_at, &t.due_date) {
            (Some(_), _) => true,
            (None, Some(d)) => d.as_str() <= today_s.as_str(),
            (None, None) => t.goal_id.is_some(),
        })
        .map(|t| row(t, &goals, &today_s))
        .collect();

    let inbox_triage = tasks
        .iter()
        .filter(|t| t.done_at.is_none() && t.goal_id.is_none() && t.due_date.is_none())
        .map(|t| row(t, &goals, &today_s))
        .collect();

    let inbox_due = tasks
        .iter()
        .filter(|t| t.done_at.is_none() && t.due_date.as_deref().is_some_and(|d| d <= today_s.as_str()))
        .map(|t| row(t, &goals, &today_s))
        .collect();

    let mut upcoming: Vec<&Task> = tasks
        .iter()
        .filter(|t| {
            t.done_at.is_none()
                && t.due_date.as_deref().is_some_and(|d| d > today_s.as_str())
                && (t.recurrence_id.is_none() || t.detached)
        })
        .collect();
    upcoming.sort_by(|a, b| a.due_date.cmp(&b.due_date).then(a.id.cmp(&b.id)));

    let goal_rows = goals
        .iter()
        .map(|g| {
            let open_tasks = tasks.iter().filter(|t| t.goal_id == Some(g.id) && t.done_at.is_none()).count();
            Ok(GoalRow {
                id: g.id,
                title: g.title.clone(),
                category: g.category.clone(),
                status: g.status.clone(),
                progress: progress.get(&g.id).copied().flatten(),
                open_tasks,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;

    let habits = checkins
        .into_iter()
        .map(|checkin| HabitRow {
            id: checkin.habit.id,
            name: checkin.habit.name,
            goal_title: goal_title(&goals, Some(checkin.habit.goal_id)).unwrap_or_default(),
            target_per_week: checkin.habit.target_per_week,
            logged_today: checkin.logged_today,
            week_count: checkin.week_count,
            streak: checkin.week_streak,
        })
        .collect();

    let daily = db.get_daily_log(today).map_err(format_db_error)?;
    Ok(Snapshot {
        today: today_s,
        today_tasks,
        inbox_triage,
        inbox_due,
        upcoming: upcoming.into_iter().map(|t| row(t, &goals, &today.to_string())).collect(),
        goals: goal_rows,
        habits,
        effort_pct: daily.and_then(|d| d.effort_pct),
        weekly_effort: db.weekly_effort(today).map_err(format_db_error)?,
        error: None,
    })
}

fn apply(db: &Db, command: Command) -> Result<(), String> {
    match command {
        Command::Add { text, default_due_today } => {
            let today = today();
            let parsed = quickadd::parse(text.trim(), today);
            if parsed.title.trim().is_empty() {
                return Err("type a task title".into());
            }
            let goals = db.list_goals().map_err(format_db_error)?;
            let goal_refs: Vec<(i64, &str, &str)> =
                goals.iter().map(|g| (g.id, g.title.as_str(), g.category.as_str())).collect();
            let goal = quickadd::resolve_goal(&parsed.tags, &goal_refs);
            let due = parsed.due.or(if default_due_today { Some(today) } else { None });
            let due_time = parsed.time.map(|t| t.format("%H:%M").to_string());
            let (remind_at, remind_offset_min) = match (&parsed.remind, due, parsed.time) {
                (Some(RemindSpec::Off), _, _) => (None, None),
                (Some(RemindSpec::BeforeDue { minutes }), Some(due), time) => {
                    let t = time.unwrap_or_else(|| chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap());
                    let at =
                        (due.and_time(t) - chrono::Duration::minutes(*minutes)).format("%Y-%m-%dT%H:%M:%S").to_string();
                    (Some(at), Some(*minutes))
                }
                (None, Some(due), Some(time)) => {
                    (Some(due.and_time(time).format("%Y-%m-%dT%H:%M:%S").to_string()), Some(0))
                }
                _ => (None, None),
            };
            db.add_task(&NewTask {
                goal_id: goal,
                title: parsed.title,
                due_date: due.map(|d| d.to_string()),
                priority: parsed.priority.unwrap_or("medium").to_string(),
                tags: parsed.tags.join(" "),
                due_time,
                remind_at,
                remind_offset_min,
                source: WriteSource::User,
                ..Default::default()
            })
            .map_err(format_db_error)?;
            Ok(())
        }
        Command::SetDone { id, done } => {
            let stamp = done.then(now_iso);
            db.set_task_done(id, stamp.as_deref()).map_err(format_db_error)
        }
        Command::SetDue { id, due } => {
            let date = match due.as_deref() {
                None | Some("") => None,
                Some(raw) => Some(NaiveDate::parse_from_str(raw, "%Y-%m-%d").map_err(|_| format!("bad date {raw}"))?),
            };
            db.set_task_due(id, date).map_err(format_db_error)
        }
        Command::UpdateTask { id, title, notes, priority, due } => {
            let title = title.trim();
            if title.is_empty() {
                return Err("type a task title".into());
            }
            let priority = match priority.trim().to_ascii_lowercase().as_str() {
                "" | "medium" => "medium",
                "high" => "high",
                "low" => "low",
                other => return Err(format!("bad priority {other}")),
            };
            let due_date = match due.as_deref().map(str::trim) {
                None | Some("") => None,
                Some(raw) => {
                    Some(NaiveDate::parse_from_str(raw, "%Y-%m-%d").map_err(|_| format!("bad date {raw}"))?.to_string())
                }
            };
            let existing = db
                .list_tasks(true)
                .map_err(format_db_error)?
                .into_iter()
                .find(|t| t.id == id)
                .ok_or_else(|| format!("task {id} not found"))?;
            let (due_time, remind_at, remind_offset_min) = if due_date.is_some() {
                (existing.due_time, existing.remind_at, existing.remind_offset_min)
            } else {
                (None, None, None)
            };
            db.update_task(
                id,
                &NewTask {
                    goal_id: existing.goal_id,
                    milestone_id: existing.milestone_id,
                    title: title.to_string(),
                    due_date,
                    priority: priority.to_string(),
                    tags: existing.tags,
                    notes,
                    due_time,
                    remind_at,
                    remind_offset_min,
                    source: existing.source,
                    source_agent_id: existing.source_agent_id,
                },
            )
            .map_err(format_db_error)
        }
        Command::DeleteTask { id } => db.delete_task(id).map_err(format_db_error),
        Command::ToggleHabit { id } => db.toggle_habit(id, today()).map(|_| ()).map_err(format_db_error),
        Command::AddGoal { title, area } => {
            let title = title.trim();
            let area = area.trim();
            if title.is_empty() || area.is_empty() {
                return Err("goal needs a title and an area".into());
            }
            db.add_goal(title, area, 30).map(|_| ()).map_err(format_db_error)
        }
    }
}

/// Open or create the database at `path`. Returns null on failure.
///
/// # Safety
/// `path` must be a valid C string.
#[no_mangle]
pub unsafe extern "C" fn vector_open(path: *const c_char) -> *mut VectorHandle {
    let Ok(path) = (unsafe { cstr(path) }) else {
        set_last_open_error("database path is missing or not utf-8");
        return std::ptr::null_mut();
    };
    match VectorHandle::open(Path::new(path)) {
        Ok(handle) => Box::into_raw(Box::new(handle)),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Last open failure as a heap C string. Free with `vector_string_free`.
#[no_mangle]
pub extern "C" fn vector_open_error() -> *mut c_char {
    into_c(last_open_error())
}

/// # Safety
/// `handle` must come from `vector_open` and must not be used again.
#[no_mangle]
pub unsafe extern "C" fn vector_close(handle: *mut VectorHandle) {
    if !handle.is_null() {
        drop(Box::from_raw(handle));
    }
}

/// # Safety
/// `handle` must be a live pointer from `vector_open`.
#[no_mangle]
pub unsafe extern "C" fn vector_snapshot(handle: *mut VectorHandle) -> *mut c_char {
    if handle.is_null() {
        return error_json("database is not open");
    }
    into_c((*handle).snapshot_json())
}

/// # Safety
/// `handle` must be live, and `command` must be a valid C string.
#[no_mangle]
pub unsafe extern "C" fn vector_command(handle: *mut VectorHandle, command: *const c_char) -> *mut c_char {
    if handle.is_null() {
        return error_json("database is not open");
    }
    let Ok(raw) = (unsafe { cstr(command) }) else { return error_json("missing command") };
    into_c((*handle).command_json(raw))
}

/// # Safety
/// `text` must come from this library and must not be freed twice.
#[no_mangle]
pub unsafe extern "C" fn vector_string_free(text: *mut c_char) {
    if !text.is_null() {
        drop(CString::from_raw(text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_error_is_recorded_when_the_path_cannot_open() {
        let dir = std::env::temp_dir().join(format!("vector-ffi-open-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let blocker = dir.join("not-a-dir");
        std::fs::write(&blocker, b"x").unwrap();
        let path = blocker.join("vector.db");
        assert!(VectorHandle::open(&path).is_err());
        assert!(!last_open_error().is_empty());
        let ok = dir.join("vector.db");
        VectorHandle::open(&ok).unwrap();
        assert!(last_open_error().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn null_handle_snapshot_reports_closed() {
        let raw = unsafe { vector_snapshot(std::ptr::null_mut()) };
        assert!(!raw.is_null());
        let text = unsafe { CStr::from_ptr(raw) }.to_string_lossy().into_owned();
        unsafe { vector_string_free(raw) };
        assert!(text.contains("database is not open"), "{text}");
    }

    #[test]
    fn add_and_snapshot_today() {
        let db = Db::open_in_memory().unwrap();
        apply(&db, Command::Add { text: "Ship notes @today !high".into(), default_due_today: false }).unwrap();
        let snap = snapshot(&db).unwrap();
        assert_eq!(snap.today_tasks.len(), 1);
        assert_eq!(snap.today_tasks[0].title, "Ship notes");
        assert_eq!(snap.today_tasks[0].priority, "high");
        assert!(snap.inbox_triage.is_empty());
    }

    #[test]
    fn undated_task_waits_in_inbox() {
        let db = Db::open_in_memory().unwrap();
        apply(&db, Command::Add { text: "Someday".into(), default_due_today: false }).unwrap();
        let snap = snapshot(&db).unwrap();
        assert_eq!(snap.inbox_triage.len(), 1);
        assert!(snap.today_tasks.is_empty());
    }

    #[test]
    fn update_and_delete_task_round_trip() {
        let db = Db::open_in_memory().unwrap();
        apply(&db, Command::Add { text: "Draft notes".into(), default_due_today: true }).unwrap();
        let id = snapshot(&db).unwrap().today_tasks[0].id;
        apply(
            &db,
            Command::UpdateTask {
                id,
                title: "Ship notes".into(),
                notes: "Keep it brief".into(),
                priority: "high".into(),
                due: Some(today().to_string()),
            },
        )
        .unwrap();
        let snap = snapshot(&db).unwrap();
        assert_eq!(snap.today_tasks[0].title, "Ship notes");
        assert_eq!(snap.today_tasks[0].notes, "Keep it brief");
        assert_eq!(snap.today_tasks[0].priority, "high");

        apply(&db, Command::DeleteTask { id }).unwrap();
        let snap = snapshot(&db).unwrap();
        assert!(snap.today_tasks.is_empty());
    }
}
