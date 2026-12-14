//! Microsoft To Do (Graph) JSON import. List names become tags; re-import upserts by ext ids.

use chrono::{DateTime, Local, NaiveDateTime, NaiveTime};
use serde::Deserialize;

use crate::db::Db;
use crate::models::NewTask;
use crate::quickadd;

#[derive(Debug, Default)]
pub struct ImportReport {
    pub created: usize,
    pub updated: usize,
    pub skipped: Vec<String>,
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

/// Import a Graph-style list JSON (`displayName` + `value` tasks).
pub fn import_list_json(db: &Db, json: &str) -> Result<ImportReport, String> {
    let list: GraphListExport = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let list_tag = list
        .display_name
        .as_deref()
        .map(|s| s.replace(' ', "-"))
        .as_deref()
        .and_then(quickadd::normalize_tag)
        .unwrap_or_else(|| "todo".into());
    let mut report = ImportReport::default();
    for task in &list.value {
        match upsert_task(db, task, &list_tag) {
            Ok(true) => report.created += 1,
            Ok(false) => report.updated += 1,
            Err(e) => report.skipped.push(e),
        }
    }
    Ok(report)
}

fn upsert_task(db: &Db, task: &GraphTask, list_tag: &str) -> Result<bool, String> {
    let title = task.title.as_deref().unwrap_or("").trim();
    if title.is_empty() {
        return Err("empty title".into());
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

    let existing: Option<i64> = db
        .conn
        .query_row(
            "SELECT id FROM tasks WHERE ext_source=?1 AND ext_id=?2",
            rusqlite::params![EXT_SOURCE, task.id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    if let Some(id) = existing {
        db.conn
            .execute(
                "UPDATE tasks SET title=?1, due_date=?2, due_time=?3, priority=?4, tags=?5, notes=?6,
                     remind_at=?7, remind_offset_min=NULL, done_at=?8 WHERE id=?9",
                rusqlite::params![title, due_date, due_time, priority, tags.join(" "), notes, remind_at, done_at, id],
            )
            .map_err(|e| e.to_string())?;
        if !task.checklist.is_empty() {
            let _ = db.conn.execute("DELETE FROM task_steps WHERE task_id=?1", [id]);
            for (i, step) in task.checklist.iter().enumerate() {
                let st = step.display_name.as_deref().unwrap_or("").trim();
                if st.is_empty() {
                    continue;
                }
                let done = if step.is_checked { Some("1970-01-01T00:00:00") } else { None };
                db.conn
                    .execute(
                        "INSERT INTO task_steps (task_id, title, position, done_at) VALUES (?1,?2,?3,?4)",
                        rusqlite::params![id, st, i as i64, done],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(false)
    } else {
        let id = db
            .add_task(&NewTask {
                title: title.into(),
                due_date,
                priority: priority.into(),
                tags: tags.join(" "),
                notes,
                due_time,
                remind_at,
                ..Default::default()
            })
            .map_err(|e| e.to_string())?;
        db.conn
            .execute(
                "UPDATE tasks SET ext_source=?1, ext_id=?2, done_at=?3 WHERE id=?4",
                rusqlite::params![EXT_SOURCE, task.id, done_at, id],
            )
            .map_err(|e| e.to_string())?;
        for (i, step) in task.checklist.iter().enumerate() {
            let st = step.display_name.as_deref().unwrap_or("").trim();
            if st.is_empty() {
                continue;
            }
            let done = if step.is_checked { Some("1970-01-01T00:00:00") } else { None };
            db.conn
                .execute(
                    "INSERT INTO task_steps (task_id, title, position, done_at) VALUES (?1,?2,?3,?4)",
                    rusqlite::params![id, st, i as i64, done],
                )
                .map_err(|e| e.to_string())?;
        }
        Ok(true)
    }
}

fn parse_due(dt: Option<&GraphDateTime>) -> (Option<String>, Option<String>) {
    let Some(local) = parse_remind_at(dt) else {
        return (None, None);
    };
    let date = local.date().to_string();
    let time = if local.time() == NaiveTime::from_hms_opt(0, 0, 0).unwrap() {
        None
    } else {
        Some(local.format("%H:%M").to_string())
    };
    (Some(date), time)
}

fn parse_remind_at(dt: Option<&GraphDateTime>) -> Option<NaiveDateTime> {
    let dt = dt?;
    let tz = dt.time_zone.as_deref().unwrap_or("");
    let utc = tz.eq_ignore_ascii_case("UTC")
        || tz.eq_ignore_ascii_case("Etc/UTC")
        || dt.date_time.ends_with('Z')
        || dt.date_time.ends_with('z');
    if utc {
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

use rusqlite::OptionalExtension;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_list_as_tags_and_steps() {
        let db = Db::open_in_memory().unwrap();
        let json = r#"{
          "displayName": "Work Stuff",
          "id": "list1",
          "value": [{
            "id": "t1",
            "title": "Ship Vector",
            "importance": "high",
            "categories": ["Focus Area"],
            "checklistItems": [{"displayName": "Write tests", "isChecked": false}],
            "dueDateTime": {"dateTime": "2026-12-20T17:30:00", "timeZone": "UTC"},
            "isReminderOn": true,
            "reminderDateTime": {"dateTime": "2026-12-20T17:00:00", "timeZone": "UTC"}
          }]
        }"#;
        let report = import_list_json(&db, json).unwrap();
        assert_eq!(report.created, 1);
        let t = db.list_tasks(true).unwrap().into_iter().find(|t| t.title == "Ship Vector").unwrap();
        assert!(t.tags.contains("work-stuff") || t.tags.contains("work"));
        assert_eq!(t.priority, "high");
        assert_eq!(t.step_total, 1);
        assert_eq!(t.ext_source.as_deref(), Some("microsoft_todo"));
        // UTC Graph times convert to local (not treated as naive local).
        let expected_due =
            DateTime::parse_from_rfc3339("2026-12-20T17:30:00Z").unwrap().with_timezone(&Local).naive_local();
        let expected_remind =
            DateTime::parse_from_rfc3339("2026-12-20T17:00:00Z").unwrap().with_timezone(&Local).naive_local();
        assert_eq!(t.due_date, Some(expected_due.date().to_string()));
        if expected_due.time() != NaiveTime::from_hms_opt(0, 0, 0).unwrap() {
            assert_eq!(t.due_time, Some(expected_due.format("%H:%M").to_string()));
        }
        assert_eq!(t.remind_at, Some(expected_remind.format("%Y-%m-%dT%H:%M:%S").to_string()));
        // Re-import updates.
        let report2 = import_list_json(&db, json).unwrap();
        assert_eq!(report2.updated, 1);
        assert_eq!(report2.created, 0);
    }

    #[test]
    fn parse_utc_graph_datetime_converts_to_local() {
        let dt = GraphDateTime { date_time: "2026-12-20T17:00:00".into(), time_zone: Some("UTC".into()) };
        let got = parse_remind_at(Some(&dt)).unwrap();
        let expect = DateTime::parse_from_rfc3339("2026-12-20T17:00:00Z").unwrap().with_timezone(&Local).naive_local();
        assert_eq!(got, expect);
    }
}
