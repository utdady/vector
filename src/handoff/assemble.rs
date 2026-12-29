//! Load handoff rows from SQLite. Markdown rendering stays in the parent module.

use chrono::NaiveDate;

use super::*;
use crate::db::Db;

/// Load every goal (all statuses) plus related rows for [`build`].
pub fn assemble(db: &Db, today: NaiveDate) -> Result<HandoffInput, String> {
    let goals = db.list_goals().map_err(|e| e.to_string())?;
    let mut out = HandoffInput::default();
    for g in goals {
        let start = g.start_date.as_deref().and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
        out.goals.push(GoalIn {
            id: g.id,
            title: g.title,
            category: g.category,
            why: g.why,
            start_date: start,
            plan_days: g.plan_days,
            problem: g.problem,
            root_cause: g.root_cause,
            design: g.design,
            status: g.status,
        });
        for m in db.list_milestones(g.id).map_err(|e| e.to_string())? {
            out.milestones.push(MilestoneIn { goal_id: m.goal_id, day: m.day, title: m.title, done: m.done });
        }
        for m in db.list_metrics(g.id).map_err(|e| e.to_string())? {
            let entries = db.list_entries(m.id).map_err(|e| e.to_string())?;
            let first_value = entries.first().map(|e| e.value);
            let latest = entries.last();
            let mut recent: Vec<(NaiveDate, f64)> = entries
                .iter()
                .rev()
                .take(CAP_METRIC_ENTRIES)
                .filter_map(|e| NaiveDate::parse_from_str(&e.date, "%Y-%m-%d").ok().map(|d| (d, e.value)))
                .collect();
            // already newest-first from rev()
            let _ = &mut recent;
            out.metrics.push(MetricIn {
                id: m.id,
                goal_id: m.goal_id,
                name: m.name,
                unit: m.unit,
                baseline: m.baseline,
                target: m.target,
                first_value,
                latest_value: latest.map(|e| e.value),
                latest_date: latest.and_then(|e| NaiveDate::parse_from_str(&e.date, "%Y-%m-%d").ok()),
                recent_entries: recent,
            });
        }
    }
    for h in db.list_habits().map_err(|e| e.to_string())? {
        let week_count = db.habit_week_count(h.id, today).map_err(|e| e.to_string())?;
        let week_streak = db.habit_streak(h.id, today, h.target_per_week).map_err(|e| e.to_string())?;
        let logged_today = db.habit_logged(h.id, today).map_err(|e| e.to_string())?;
        let last_logged: Option<NaiveDate> = db
            .conn
            .query_row("SELECT date FROM habit_logs WHERE habit_id=?1 ORDER BY date DESC LIMIT 1", [h.id], |r| {
                r.get::<_, String>(0)
            })
            .ok()
            .and_then(|s| NaiveDate::parse_from_str(&s, "%Y-%m-%d").ok());
        let yesterday = today - chrono::Duration::days(1);
        let yesterday_note = db.habit_log_note(h.id, yesterday).map_err(|e| e.to_string())?;
        out.habits.push(HabitIn {
            id: h.id,
            goal_id: h.goal_id,
            name: h.name,
            target_per_week: h.target_per_week,
            week_count,
            week_streak,
            logged_today,
            last_logged,
            yesterday_note,
        });
    }
    let completed_start = completed_window_start(today);
    for t in db.list_tasks(true).map_err(|e| e.to_string())? {
        let done_at = t.done_at.as_deref().and_then(|s| {
            // done_at is ISO datetime; take date prefix
            s.get(..10).and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
        });
        if done_at.is_some_and(|d| d < completed_start) {
            continue; // drop ancient completions
        }
        let due_date = t.due_date.as_deref().and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
        let via_agent = t.via_agent();
        let agent_note = db.task_agent_note(t.id).map_err(|e| e.to_string())?;
        out.tasks.push(TaskIn {
            id: t.id,
            goal_id: t.goal_id,
            title: t.title,
            due_date,
            due_time: t.due_time,
            priority: t.priority,
            tags: t.tags,
            done_at,
            snooze_until: t.snooze_until,
            notes: t.notes,
            step_done: t.step_done,
            step_total: t.step_total,
            remind_at: t.remind_at,
            recurrence_id: t.recurrence_id,
            via_agent,
            agent_note,
        });
    }
    for r in db.list_recurrences().map_err(|e| e.to_string())? {
        let start = NaiveDate::parse_from_str(&r.start_date, "%Y-%m-%d").ok();
        let next_date = start.and_then(|s| {
            let rule: Rule = serde_json::from_str(&r.rule_json).ok()?;
            recur::next_after(&rule, s, today)
        });
        out.recurrences.push(RecurrenceIn {
            id: r.id,
            title: r.title,
            rule_json: r.rule_json,
            next_date,
            paused: r.paused,
            goal_id: r.goal_id,
        });
    }
    Ok(out)
}
