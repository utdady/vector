//! Microsoft To Do (Graph) JSON import. List names become tags; re-import matches by ext ids.
//! Existing rows are left alone so local edits are never overwritten.

use chrono::{DateTime, Local, NaiveDateTime};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;

use crate::db::Db;
use crate::quickadd;

#[derive(Debug, Default)]
pub struct ImportReport {
    pub created: usize,
    /// Already imported (`ext_id` match); local title/notes/due/remind/steps kept as-is.
    pub preserved: usize,
    pub skipped: Vec<String>,
    /// Non-UTC reminder timeZone values treated as local wall time (no conversion).
    pub warnings: Vec<String>,
}

enum Upsert {
    Created,
    Preserved,
}

#[derive(Debug, Deserialize)]
struct GraphTask {
    id: String,
    title: Option<String>,
    #[serde(default)]
    body: Option<GraphBody>,
    #[serde(default)]
    importance: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default, rename = "completedDateTime")]
    completed: Option<GraphDateTime>,
    #[serde(default, rename = "dueDateTime")]
    due: Option<GraphDateTime>,
    #[serde(default, rename = "reminderDateTime")]
    reminder: Option<GraphDateTime>,
    #[serde(default, rename = "isReminderOn")]
    is_reminder_on: bool,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default, rename = "checklistItems")]
    checklist: Vec<GraphChecklistItem>,
}

#[derive(Debug, Deserialize)]
struct GraphBody {
    content: Option<String>,
    #[serde(default, rename = "contentType")]
    content_type: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GraphDateTime {
    #[serde(rename = "dateTime")]
    date_time: String,
    #[serde(default, rename = "timeZone")]
    time_zone: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GraphChecklistItem {
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    #[serde(default, rename = "isChecked")]
    is_checked: bool,
}

#[derive(Debug, Deserialize)]
struct GraphListExport {
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    #[serde(default)]
    _id: Option<String>,
    #[serde(default)]
    value: Vec<GraphTask>,
}

const EXT_SOURCE: &str = "microsoft_todo";

/// Strip a UTF-8 BOM (common when exporting JSON from Windows editors / PowerShell).
fn strip_bom(json: &str) -> &str {
    json.strip_prefix('\u{FEFF}').unwrap_or(json)
}

/// Reject all-lists / empty / non-list JSON with a clear error (do not quietly import nothing).
/// `displayName` is optional (Graph Explorer task lists omit it); missing name tags as `todo`.
fn validate_single_list_json(json: &str) -> Result<(), String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("Could not parse JSON: {e}"))?;
    let obj = v.as_object().ok_or_else(|| {
        "Expected a single-list JSON object with a value array of tasks — not an array or all-lists dump.".to_string()
    })?;
    let Some(arr) = obj.get("value").and_then(|x| x.as_array()) else {
        return Err("Missing \"value\" task array. Export one Microsoft To Do list (one file per list). \
             Graph Explorer: GET /me/todo/lists/{id}/tasks."
            .into());
    };
    if arr.is_empty() {
        return Err("No tasks in this file. Export a list that contains tasks.".into());
    }
    let list_shaped = arr
        .iter()
        .filter(|item| {
            let Some(o) = item.as_object() else {
                return false;
            };
            o.contains_key("displayName")
                && !o.contains_key("title")
                && !o.contains_key("checklistItems")
                && !o.contains_key("body")
                && !o.contains_key("status")
                && !o.contains_key("importance")
        })
        .count();
    if list_shaped * 2 > arr.len() {
        return Err(
            "This looks like an all-lists export. Import one list per file; multi-list import waits on Microsoft's export."
                .into(),
        );
    }
    Ok(())
}

/// Import a Graph-style list JSON (`value` tasks; optional `displayName` → tag, else `todo`).
pub fn import_list_json(db: &mut Db, json: &str) -> Result<ImportReport, String> {
    let json = strip_bom(json);
    validate_single_list_json(json)?;
    // Parse before backup so bad/all-lists/empty files leave no bak-import behind.
    let list: GraphListExport = serde_json::from_str(json).map_err(|e| format!("Could not parse list JSON: {e}"))?;
    crate::db::backup_before_import(&db.conn)?;
    let list_tag = list
        .display_name
        .as_deref()
        .map(|s| s.replace(' ', "-"))
        .as_deref()
        .and_then(quickadd::normalize_tag)
        .unwrap_or_else(|| "todo".into());
    let mut report = ImportReport::default();
    for task in &list.value {
        if task.is_reminder_on {
            note_unmapped_tz(&mut report, task.reminder.as_ref(), "reminderDateTime", task.title.as_deref());
        }
        match upsert_task(db, task, &list_tag, &mut report) {
            Ok(Upsert::Created) => report.created += 1,
            Ok(Upsert::Preserved) => report.preserved += 1,
            Err(e) => report.skipped.push(e),
        }
    }
    Ok(report)
}

fn is_utc_zone(tz: &str, date_time: &str) -> bool {
    tz.eq_ignore_ascii_case("UTC")
        || tz.eq_ignore_ascii_case("Etc/UTC")
        || date_time.ends_with('Z')
        || date_time.ends_with('z')
}

fn note_unmapped_tz(report: &mut ImportReport, dt: Option<&GraphDateTime>, field: &str, title: Option<&str>) {
    let Some(dt) = dt else { return };
    let tz = dt.time_zone.as_deref().unwrap_or("").trim();
    if tz.is_empty() || is_utc_zone(tz, &dt.date_time) {
        return;
    }
    let label = title.unwrap_or("(untitled)");
    let msg = format!("{label}: {field} timeZone \"{tz}\" treated as local (no conversion)");
    if !report.warnings.iter().any(|w| w == &msg) {
        report.warnings.push(msg);
    }
}

fn upsert_task(db: &mut Db, task: &GraphTask, list_tag: &str, report: &mut ImportReport) -> Result<Upsert, String> {
    let title = task.title.as_deref().unwrap_or("").trim();
    if title.is_empty() {
        return Err("empty title".into());
    }

    let existing: Option<i64> = db
        .conn
        .query_row("SELECT id FROM tasks WHERE ext_source=?1 AND ext_id=?2", params![EXT_SOURCE, task.id], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    if existing.is_some() {
        // Re-import must not clobber local edits (title, notes, due, remind, steps, …).
        return Ok(Upsert::Preserved);
    }

    let mut tags = vec![list_tag.to_string()];
    for c in &task.categories {
        if let Some(t) = quickadd::normalize_tag(&c.replace(' ', "-")) {
            if !tags.contains(&t) {
                tags.push(t);
            }
        }
    }
    let notes = task.body.as_ref().and_then(|b| b.content.clone()).unwrap_or_default();
    let notes = if task.body.as_ref().and_then(|b| b.content_type.as_deref()) == Some("html") {
        strip_simple_html(&notes)
    } else {
        notes
    };
    let priority = match task.importance.as_deref() {
        Some("high") => "high",
        Some("low") => "low",
        _ => "medium",
    };
    let (due_date, due_time) = parse_due(task.due.as_ref());
    let mut remind_at = None;
    let mut due_date = due_date;
    if task.is_reminder_on {
        if let Some(r) = parse_remind_at(task.reminder.as_ref()) {
            if due_date.is_none() {
                due_date = Some(r.date().to_string());
            }
            remind_at = Some(r.format("%Y-%m-%dT%H:%M:%S").to_string());
        }
    }
    let done_at = if task.status.as_deref() == Some("completed") {
        parse_remind_at(task.completed.as_ref()).map(|d| d.format("%Y-%m-%dT%H:%M:%S").to_string())
    } else {
        None
    };

    // One transaction per task so a failure cannot leave a row without its steps.
    let tx = db.conn.transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO tasks (goal_id,milestone_id,title,due_date,priority,tags,notes,due_time,remind_at,remind_offset_min,ext_source,ext_id,done_at)
         VALUES (NULL,NULL,?1,?2,?3,?4,?5,?6,?7,NULL,?8,?9,?10)",
        params![
            title,
            due_date,
            priority,
            tags.join(" "),
            notes,
            due_time,
            remind_at,
            EXT_SOURCE,
            task.id,
            done_at
        ],
    )
    .map_err(|e| e.to_string())?;
    let id = tx.last_insert_rowid();
    let nonempty: usize =
        task.checklist.iter().filter(|s| !s.display_name.as_deref().unwrap_or("").trim().is_empty()).count();
    if nonempty > crate::db::MAX_TASK_STEPS {
        let label = title;
        report
            .warnings
            .push(format!("task \"{label}\": brought {nonempty} steps, kept first {}", crate::db::MAX_TASK_STEPS));
    }
    let mut pos = 0i64;
    for step in &task.checklist {
        if pos as usize >= crate::db::MAX_TASK_STEPS {
            break;
        }
        let st = step.display_name.as_deref().unwrap_or("").trim();
        if st.is_empty() {
            continue;
        }
        let done = if step.is_checked { Some("1970-01-01T00:00:00") } else { None };
        tx.execute(
            "INSERT INTO task_steps (task_id, title, position, done_at) VALUES (?1,?2,?3,?4)",
            params![id, st, pos, done],
        )
        .map_err(|e| e.to_string())?;
        pos += 1;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(Upsert::Created)
}

/// To Do due dates are calendar dates. Graph often sends midnight UTC — take the date prefix only;
/// never convert time zones or invent a local due_time.
fn parse_due(dt: Option<&GraphDateTime>) -> (Option<String>, Option<String>) {
    let Some(dt) = dt else {
        return (None, None);
    };
    let date = dt.date_time.get(..10).and_then(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
    (date.map(|d| d.to_string()), None)
}

fn parse_remind_at(dt: Option<&GraphDateTime>) -> Option<NaiveDateTime> {
    let dt = dt?;
    let tz = dt.time_zone.as_deref().unwrap_or("");
    if is_utc_zone(tz, &dt.date_time) {
        // Graph often sends UTC wall time without a Z suffix — honor timeZone.
        let base = dt.date_time.trim_end_matches('Z').trim_end_matches('z');
        let base = match base.split_once('.') {
            Some((head, _)) => head,
            None => base,
        };
        let with_z = format!("{base}Z");
        return DateTime::parse_from_rfc3339(&with_z).ok().map(|d| d.with_timezone(&Local).naive_local());
    }
    if let Ok(n) = NaiveDateTime::parse_from_str(&dt.date_time, "%Y-%m-%dT%H:%M:%S") {
        return Some(n);
    }
    if let Ok(n) = NaiveDateTime::parse_from_str(&dt.date_time, "%Y-%m-%dT%H:%M:%S%.f") {
        return Some(n);
    }
    None
}

fn strip_simple_html(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_list_as_tags_and_steps() {
        let mut db = Db::open_in_memory().unwrap();
        let json = r#"{
          "displayName": "Work Stuff",
          "id": "list1",
          "value": [{
            "id": "t1",
            "title": "Ship Vector",
            "importance": "high",
            "categories": ["Focus Area"],
            "checklistItems": [{"displayName": "Write tests", "isChecked": false}],
            "dueDateTime": {"dateTime": "2026-12-20T00:00:00.0000000", "timeZone": "UTC"},
            "isReminderOn": true,
            "reminderDateTime": {"dateTime": "2026-12-20T17:00:00", "timeZone": "UTC"}
          }]
        }"#;
        let report = import_list_json(&mut db, json).unwrap();
        assert_eq!(report.created, 1);
        assert!(report.warnings.is_empty());
        let t = db.list_tasks(true).unwrap().into_iter().find(|t| t.title == "Ship Vector").unwrap();
        assert!(t.tags.contains("work-stuff") || t.tags.contains("work"));
        assert_eq!(t.priority, "high");
        assert_eq!(t.step_total, 1);
        assert_eq!(t.ext_source.as_deref(), Some("microsoft_todo"));
        // Due is date-only (no TZ convert / no invented due_time).
        assert_eq!(t.due_date.as_deref(), Some("2026-12-20"));
        assert!(t.due_time.is_none());
        // Reminder UTC converts to local.
        let expected_remind =
            DateTime::parse_from_rfc3339("2026-12-20T17:00:00Z").unwrap().with_timezone(&Local).naive_local();
        assert_eq!(t.remind_at, Some(expected_remind.format("%Y-%m-%dT%H:%M:%S").to_string()));
        // Re-import leaves local row alone.
        db.conn.execute("UPDATE tasks SET title='Local edit', notes='keep me' WHERE id=?1", [t.id]).unwrap();
        let report2 = import_list_json(&mut db, json).unwrap();
        assert_eq!(report2.preserved, 1);
        assert_eq!(report2.created, 0);
        let again = db.list_tasks(true).unwrap().into_iter().find(|x| x.id == t.id).unwrap();
        assert_eq!(again.title, "Local edit");
        assert_eq!(again.notes, "keep me");
        assert_eq!(again.remind_at, t.remind_at);
    }

    #[test]
    fn parse_utc_graph_datetime_converts_to_local() {
        let dt = GraphDateTime { date_time: "2026-12-20T17:00:00".into(), time_zone: Some("UTC".into()) };
        let got = parse_remind_at(Some(&dt)).unwrap();
        let expect = DateTime::parse_from_rfc3339("2026-12-20T17:00:00Z").unwrap().with_timezone(&Local).naive_local();
        assert_eq!(got, expect);
    }

    #[test]
    fn due_date_keeps_calendar_day_even_for_midnight_utc() {
        let dt = GraphDateTime { date_time: "2026-12-20T00:00:00.0000000".into(), time_zone: Some("UTC".into()) };
        assert_eq!(parse_due(Some(&dt)), (Some("2026-12-20".into()), None));
    }

    #[test]
    fn unmapped_reminder_timezone_is_warned() {
        let mut db = Db::open_in_memory().unwrap();
        let json = r#"{
          "displayName": "Work",
          "value": [{
            "id": "t1",
            "title": "Call",
            "isReminderOn": true,
            "reminderDateTime": {"dateTime": "2026-12-20T17:00:00", "timeZone": "India Standard Time"}
          }]
        }"#;
        let report = import_list_json(&mut db, json).unwrap();
        assert_eq!(report.created, 1);
        assert!(report.warnings.iter().any(|w| w.contains("India Standard Time")));
        let t = db.list_tasks(true).unwrap().into_iter().find(|t| t.title == "Call").unwrap();
        // Treated as local wall clock — no UTC shift.
        assert_eq!(t.remind_at.as_deref(), Some("2026-12-20T17:00:00"));
    }

    #[test]
    fn import_caps_checklist_and_warns() {
        let mut db = Db::open_in_memory().unwrap();
        let steps: String = (0..(crate::db::MAX_TASK_STEPS + 20))
            .map(|i| format!(r#"{{"displayName":"s{i}","isChecked":false}}"#))
            .collect::<Vec<_>>()
            .join(",");
        let json =
            format!(r#"{{"displayName":"Work","value":[{{"id":"t1","title":"Big","checklistItems":[{steps}]}}]}}"#);
        let report = import_list_json(&mut db, &json).unwrap();
        assert_eq!(report.created, 1);
        assert!(
            report.warnings.iter().any(|w| w.contains("brought") && w.contains("kept first")),
            "{:?}",
            report.warnings
        );
        let t = db.list_tasks(true).unwrap().into_iter().find(|t| t.title == "Big").unwrap();
        assert_eq!(t.step_total, crate::db::MAX_TASK_STEPS as i64);
    }

    #[test]
    fn bom_prefixed_json_imports() {
        let mut db = Db::open_in_memory().unwrap();
        let json = "\u{FEFF}{\"displayName\":\"Work\",\"value\":[{\"id\":\"t1\",\"title\":\"BOM\"}]}";
        let report = import_list_json(&mut db, json).unwrap();
        assert_eq!(report.created, 1);
        assert!(db.list_tasks(true).unwrap().iter().any(|t| t.title == "BOM"));
    }

    #[test]
    fn all_lists_export_errors_clearly() {
        let mut db = Db::open_in_memory().unwrap();
        let json = r#"{
          "value": [
            {"id": "l1", "displayName": "Tasks", "isOwner": true},
            {"id": "l2", "displayName": "Work", "isOwner": true}
          ]
        }"#;
        let err = import_list_json(&mut db, json).unwrap_err();
        assert!(err.contains("all-lists") || err.contains("one list"), "{err}");
        assert!(db.list_tasks(true).unwrap().is_empty());
    }

    #[test]
    fn empty_value_errors_clearly() {
        let mut db = Db::open_in_memory().unwrap();
        let err = import_list_json(&mut db, r#"{"displayName":"Work","value":[]}"#).unwrap_err();
        assert!(err.to_lowercase().contains("no tasks"), "{err}");
    }

    #[test]
    fn invalid_json_errors_clearly() {
        let mut db = Db::open_in_memory().unwrap();
        let err = import_list_json(&mut db, "{not json").unwrap_err();
        assert!(err.contains("Could not parse JSON"), "{err}");
    }

    #[test]
    fn missing_display_name_falls_back_to_todo_tag() {
        // Graph Explorer: GET /me/todo/lists/{id}/tasks — value only, no displayName.
        let mut db = Db::open_in_memory().unwrap();
        let json = r#"{"value":[{"id":"t1","title":"From Graph Explorer"}]}"#;
        let report = import_list_json(&mut db, json).unwrap();
        assert_eq!(report.created, 1);
        let t = db.list_tasks(true).unwrap().into_iter().find(|t| t.title == "From Graph Explorer").unwrap();
        assert!(t.tags.split_whitespace().any(|tag| tag == "todo"), "tags={}", t.tags);
    }

    fn assert_no_import_backups(path: &std::path::Path) {
        let prefix = format!("{}.bak-import-", path.display());
        let leftovers: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.to_string_lossy().starts_with(&prefix))
            .collect();
        for p in &leftovers {
            let _ = std::fs::remove_file(p);
        }
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(format!("{}-wal", path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", path.display()));
        assert!(leftovers.is_empty(), "unexpected backups: {leftovers:?}");
    }

    #[test]
    fn failed_validate_leaves_no_import_backup() {
        let path = std::env::temp_dir().join(format!("vector_mstodo_nobak_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut db = Db::open(&path).unwrap();
        let err = import_list_json(&mut db, r#"{"displayName":"Work","value":[]}"#).unwrap_err();
        assert!(err.to_lowercase().contains("no tasks"), "{err}");
        drop(db);
        assert_no_import_backups(&path);
    }

    #[test]
    fn failed_full_parse_leaves_no_import_backup() {
        // Passes shape validate (non-empty value of task-like objects) but fails GraphTask serde (no id).
        let path = std::env::temp_dir().join(format!("vector_mstodo_nobak_parse_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut db = Db::open(&path).unwrap();
        let err = import_list_json(&mut db, r#"{"displayName":"Work","value":[{"title":"missing id"}]}"#).unwrap_err();
        assert!(err.contains("Could not parse list JSON"), "{err}");
        drop(db);
        assert_no_import_backups(&path);
    }
}
