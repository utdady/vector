//! Load handoff rows from SQLite. Markdown rendering stays in the parent module.

use std::collections::HashMap;

use chrono::NaiveDate;

use super::*;
use crate::db::Db;

fn agent_names(db: &Db) -> Result<HashMap<i64, String>, String> {
    let mut names = HashMap::new();
    for agent in db.list_agents().map_err(|e| e.to_string())? {
        names.insert(agent.id, agent.display_name);
    }
    Ok(names)
}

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
    for checkin in db.list_habit_checkins(today).map_err(|e| e.to_string())? {
        out.habits.push(habit_in(checkin));
    }
    let completed_start = completed_window_start(today);
    let names = agent_names(db)?;
    for t in db.list_tasks(true).map_err(|e| e.to_string())? {
        let task = task_in(t, &names);
        if task.done_at.is_some_and(|d| d < completed_start) {
            continue; // drop ancient completions
        }
        out.tasks.push(task);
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

fn goal_in(g: crate::models::Goal) -> GoalIn {
    let start = g.start_date.as_deref().and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
    GoalIn {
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
    }
}

fn habit_in(checkin: crate::db::HabitCheckin) -> HabitIn {
    HabitIn {
        id: checkin.habit.id,
        goal_id: checkin.habit.goal_id,
        name: checkin.habit.name,
        target_per_week: checkin.habit.target_per_week,
        week_count: checkin.week_count,
        week_streak: checkin.week_streak,
        logged_today: checkin.logged_today,
        last_logged: checkin.last_logged,
        yesterday_note: checkin.yesterday_note,
    }
}

fn task_in(t: crate::models::Task, names: &HashMap<i64, String>) -> TaskIn {
    let done_at =
        t.done_at.as_deref().and_then(|s| s.get(..10).and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()));
    let due_date = t.due_date.as_deref().and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
    let via_agent = t.via_agent();
    let agent_name = t.source_agent_id.and_then(|id| names.get(&id).cloned());
    TaskIn {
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
        agent_name,
        agent_note: t.agent_note,
    }
}

/// Goals plus overdue, due-today, and yesterday's completions. Skips metrics, milestones, and history.
pub fn assemble_tasks_today(db: &Db, today: NaiveDate) -> Result<HandoffInput, String> {
    let mut out = HandoffInput::default();
    for g in db.list_goals().map_err(|e| e.to_string())? {
        out.goals.push(goal_in(g));
    }
    let names = agent_names(db)?;
    for t in db.list_tasks_for_compact_today(today).map_err(|e| e.to_string())? {
        out.tasks.push(task_in(t, &names));
    }
    Ok(out)
}

/// Active-goal habits with this week's check-in stats.
pub fn assemble_habits_week(db: &Db, today: NaiveDate) -> Result<HandoffInput, String> {
    let mut out = HandoffInput::default();
    for g in db.list_goals().map_err(|e| e.to_string())? {
        out.goals.push(goal_in(g));
    }
    for checkin in db.list_habit_checkins(today).map_err(|e| e.to_string())? {
        out.habits.push(habit_in(checkin));
    }
    Ok(out)
}
