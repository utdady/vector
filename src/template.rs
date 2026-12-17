//! Template v2: strict validation, preview, transactional import, and export of the plan structure.
//! Export covers goals, milestones, metrics, habits and open tasks; logged history (metric entries,
//! habit check-ins, daily logs) is not part of the template format.

use std::collections::HashSet;

use chrono::NaiveDate;
use rusqlite::{Connection, OptionalExtension};

use crate::db::Db;
use crate::models::*;

const VERSION: u32 = 3;
const MIN_VERSION: u32 = 2;

/// Longest plan a goal may have (about ten years); keeps date arithmetic far from the calendar limit.
pub const MAX_PLAN_DAYS: i64 = 3650;

#[derive(Debug, Default, PartialEq)]
pub struct Preview {
    /// Brand-new goals that will be inserted.
    pub goals: usize,
    /// Existing goals (matched by title) that will be updated.
    pub updated: usize,
    pub milestones: usize,
    pub metrics: usize,
    pub habits: usize,
    pub tasks: usize,
    /// Duplicate titles inside the file (only the first of each is kept).
    pub skipped: Vec<String>,
    /// Non-fatal notes (e.g. over-cap steps left unchanged on re-import).
    pub warnings: Vec<String>,
}

fn db_err(e: rusqlite::Error) -> String {
    e.to_string()
}

pub fn parse(json: &str) -> Result<Template, String> {
    let t: Template = serde_json::from_str(json).map_err(|e| format!("Invalid template JSON: {e}"))?;
    validate(&t)?;
    Ok(t)
}

fn check_date(goal: &str, field: &str, value: &Option<String>) -> Result<(), String> {
    match value {
        Some(s) if s.parse::<NaiveDate>().is_err() => {
            Err(format!("Goal \"{goal}\": {field} \"{s}\" is not a YYYY-MM-DD date"))
        }
        _ => Ok(()),
    }
}

pub fn validate(t: &Template) -> Result<(), String> {
    if !(MIN_VERSION..=VERSION).contains(&t.version) {
        return Err(format!("Unsupported template version {} (expected {MIN_VERSION}..={VERSION})", t.version));
    }
    for g in &t.goals {
        let name = g.title.as_str();
        if g.title.trim().is_empty() {
            return Err("A goal has an empty title".into());
        }
        if g.category.trim().is_empty() {
            return Err(format!("Goal \"{name}\": category is empty"));
        }
        if !(1..=MAX_PLAN_DAYS).contains(&g.plan_days) {
            return Err(format!("Goal \"{name}\": plan_days must be between 1 and {MAX_PLAN_DAYS}"));
        }
        check_date(name, "start_date", &g.start_date)?;
        for m in &g.milestones {
            if m.title.trim().is_empty() {
                return Err(format!("Goal \"{name}\": a milestone has an empty title"));
            }
            if m.day < 0 || m.day > g.plan_days {
                return Err(format!("Goal \"{name}\": milestone day {} is outside 0..={}", m.day, g.plan_days));
            }
        }
        for m in &g.metrics {
            if m.name.trim().is_empty() {
                return Err(format!("Goal \"{name}\": a metric has an empty name"));
            }
            if m.direction != "up" && m.direction != "down" {
                return Err(format!("Goal \"{name}\": metric \"{}\" direction must be \"up\" or \"down\"", m.name));
            }
            if !m.target.is_finite() || m.baseline.is_some_and(|b| !b.is_finite()) {
                return Err(format!("Goal \"{name}\": metric \"{}\" has a non-finite number", m.name));
            }
        }
        for h in &g.habits {
            if h.name.trim().is_empty() {
                return Err(format!("Goal \"{name}\": a habit has an empty name"));
            }
            if !(1..=7).contains(&h.target_per_week) {
                return Err(format!("Goal \"{name}\": habit \"{}\" target_per_week must be 1..=7", h.name));
            }
        }
        for task in &g.tasks {
            if task.title.trim().is_empty() {
                return Err(format!("Goal \"{name}\": a task has an empty title"));
            }
            if let Some(p) = &task.priority {
                if !["high", "medium", "low"].contains(&p.as_str()) {
                    return Err(format!(
                        "Goal \"{name}\": task \"{}\" priority must be high, medium or low",
                        task.title
                    ));
                }
            }
            check_date(name, "task due_date", &task.due_date)?;
        }
    }
    Ok(())
}

type SplitGoals<'a> = (Vec<&'a TemplateGoal>, Vec<(i64, &'a TemplateGoal)>, Vec<String>);

/// Partitions template goals into inserts, updates (existing title), and in-file duplicates.
fn split<'a>(conn: &Connection, t: &'a Template) -> Result<SplitGoals<'a>, String> {
    let mut seen = HashSet::new();
    let (mut new, mut updated, mut skipped) = (Vec::new(), Vec::new(), Vec::new());
    for g in &t.goals {
        let key = g.title.trim().to_lowercase();
        if !seen.insert(key.clone()) {
            skipped.push(g.title.clone());
            continue;
        }
        let existing: Option<i64> = conn
            .query_row("SELECT id FROM goals WHERE lower(title)=?1", [&key], |r| r.get(0))
            .optional()
            .map_err(db_err)?;
        match existing {
            Some(id) => updated.push((id, g)),
            None => new.push(g),
        }
    }
    Ok((new, updated, skipped))
}

fn count(
    new: &[&TemplateGoal],
    updated: &[(i64, &TemplateGoal)],
    skipped: Vec<String>,
    warnings: Vec<String>,
) -> Preview {
    let children = new.iter().copied().chain(updated.iter().map(|(_, g)| *g));
    Preview {
        goals: new.len(),
        updated: updated.len(),
        milestones: children.clone().map(|g| g.milestones.len()).sum(),
        metrics: children.clone().map(|g| g.metrics.len()).sum(),
        habits: children.clone().map(|g| g.habits.len()).sum(),
        tasks: children.map(|g| g.tasks.len()).sum(),
        skipped,
        warnings,
    }
}

fn nonempty_step_count(steps: &[TemplateStep]) -> usize {
    steps.iter().filter(|s| !s.title.trim().is_empty()).count()
}

fn warn_incoming_capped(warnings: &mut Vec<String>, task_title: &str, steps: &[TemplateStep], future: bool) {
    let n = nonempty_step_count(steps);
    if n <= crate::db::MAX_TASK_STEPS {
        return;
    }
    let verb = if future { "will keep" } else { "kept" };
    warnings.push(format!(
        "task \"{}\": brought {n} steps, {verb} first {}",
        task_title.trim(),
        crate::db::MAX_TASK_STEPS
    ));
}

fn warn_keep_over_cap(warnings: &mut Vec<String>, task_title: &str, existing: i64, future: bool) {
    let verb = if future { "will keep" } else { "kept" };
    warnings.push(format!(
        "task \"{}\": {verb} {existing} existing steps (already over the {} cap; not replaced)",
        task_title.trim(),
        crate::db::MAX_TASK_STEPS
    ));
}

fn insert_goal(tx: &Connection, g: &TemplateGoal, warnings: &mut Vec<String>) -> Result<i64, String> {
    let area = crate::db::ensure_area(tx, &g.category).map_err(db_err)?;
    tx.execute(
        "INSERT INTO goals (title,category,why,start_date,plan_days,problem,root_cause,design)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        rusqlite::params![g.title.trim(), area, g.why, g.start_date, g.plan_days, g.problem, g.root_cause, g.design],
    )
    .map_err(db_err)?;
    let gid = tx.last_insert_rowid();
    for m in &g.milestones {
        tx.execute(
            "INSERT INTO milestones (goal_id,day,title) VALUES (?1,?2,?3)",
            rusqlite::params![gid, m.day, m.title],
        )
        .map_err(db_err)?;
    }
    for m in &g.metrics {
        tx.execute(
            "INSERT INTO metrics (goal_id,name,unit,baseline,target,direction) VALUES (?1,?2,?3,?4,?5,?6)",
            rusqlite::params![gid, m.name, m.unit, m.baseline, m.target, m.direction],
        )
        .map_err(db_err)?;
    }
    for h in &g.habits {
        tx.execute(
            "INSERT INTO habits (goal_id,name,target_per_week) VALUES (?1,?2,?3)",
            rusqlite::params![gid, h.name, h.target_per_week],
        )
        .map_err(db_err)?;
    }
    for task in &g.tasks {
        insert_template_task(tx, gid, task, warnings)?;
    }
    Ok(gid)
}

fn insert_template_task(
    tx: &Connection,
    gid: i64,
    task: &TemplateTask,
    warnings: &mut Vec<String>,
) -> Result<(), String> {
    let tags = if task.tags.is_empty() { String::new() } else { task.tags.join(" ") };
    let notes = task.notes.clone().unwrap_or_default();
    let priority = task.priority.as_deref().unwrap_or("medium");
    tx.execute(
        "INSERT INTO tasks (goal_id,title,due_date,priority,tags,notes,due_time,remind_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        rusqlite::params![gid, task.title, task.due_date, priority, tags, notes, task.due_time, task.remind_at],
    )
    .map_err(db_err)?;
    let task_id = tx.last_insert_rowid();
    warn_incoming_capped(warnings, &task.title, &task.steps, false);
    insert_capped_steps(tx, task_id, &task.steps)?;
    Ok(())
}

fn apply_optional_task_fields(
    tx: &Connection,
    id: i64,
    task: &TemplateTask,
    warnings: &mut Vec<String>,
) -> Result<(), String> {
    if let Some(notes) = &task.notes {
        tx.execute("UPDATE tasks SET notes=?1 WHERE id=?2", rusqlite::params![notes, id]).map_err(db_err)?;
    }
    if !task.tags.is_empty() {
        tx.execute("UPDATE tasks SET tags=?1 WHERE id=?2", rusqlite::params![task.tags.join(" "), id])
            .map_err(db_err)?;
    }
    if task.due_time.is_some() {
        tx.execute("UPDATE tasks SET due_time=?1 WHERE id=?2", rusqlite::params![task.due_time, id]).map_err(db_err)?;
    }
    if task.remind_at.is_some() {
        tx.execute("UPDATE tasks SET remind_at=?1 WHERE id=?2", rusqlite::params![task.remind_at, id])
            .map_err(db_err)?;
    }
    if !task.steps.is_empty() {
        let existing: i64 =
            tx.query_row("SELECT COUNT(*) FROM task_steps WHERE task_id=?1", [id], |r| r.get(0)).map_err(db_err)?;
        // Legacy rows can exceed the cap; never silently shrink them on re-import.
        if existing as usize > crate::db::MAX_TASK_STEPS {
            warn_keep_over_cap(warnings, &task.title, existing, false);
        } else {
            warn_incoming_capped(warnings, &task.title, &task.steps, false);
            tx.execute("DELETE FROM task_steps WHERE task_id=?1", [id]).map_err(db_err)?;
            insert_capped_steps(tx, id, &task.steps)?;
        }
    }
    Ok(())
}

/// Insert checklist steps, keeping at most [`crate::db::MAX_TASK_STEPS`] (skip empty titles).
fn insert_capped_steps(tx: &Connection, task_id: i64, steps: &[TemplateStep]) -> Result<(), String> {
    let mut pos = 0i64;
    for step in steps {
        if pos as usize >= crate::db::MAX_TASK_STEPS {
            break;
        }
        let title = step.title.trim();
        if title.is_empty() {
            continue;
        }
        let done_at: Option<&str> = if step.done { Some("1970-01-01T00:00:00") } else { None };
        tx.execute(
            "INSERT INTO task_steps (task_id, title, position, done_at) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![task_id, title, pos, done_at],
        )
        .map_err(db_err)?;
        pos += 1;
    }
    Ok(())
}

/// Updates goal fields and upserts children by day/name/title. Does not delete extras (preserves
/// done milestones, metric history, habit logs, and completed tasks).
///
/// Optional goal/task fields that are **omitted** (`None`) leave the existing DB value alone — they
/// do not blank. Ambiguous open-task title matches are skipped with a warning (never overwrite).
fn update_goal(tx: &Connection, gid: i64, g: &TemplateGoal, warnings: &mut Vec<String>) -> Result<(), String> {
    let area = crate::db::ensure_area(tx, &g.category).map_err(db_err)?;
    // COALESCE so missing JSON optionals do not NULL out why / reflection / start_date.
    tx.execute(
        "UPDATE goals SET title=?1, category=?2,
            why=COALESCE(?3, why),
            start_date=COALESCE(?4, start_date),
            plan_days=?5,
            problem=COALESCE(?6, problem),
            root_cause=COALESCE(?7, root_cause),
            design=COALESCE(?8, design)
         WHERE id=?9",
        rusqlite::params![
            g.title.trim(),
            area,
            g.why,
            g.start_date,
            g.plan_days,
            g.problem,
            g.root_cause,
            g.design,
            gid
        ],
    )
    .map_err(db_err)?;
    for m in &g.milestones {
        let existing: Option<i64> = tx
            .query_row("SELECT id FROM milestones WHERE goal_id=?1 AND day=?2", rusqlite::params![gid, m.day], |r| {
                r.get(0)
            })
            .optional()
            .map_err(db_err)?;
        match existing {
            Some(id) => {
                tx.execute("UPDATE milestones SET title=?1 WHERE id=?2", rusqlite::params![m.title, id])
                    .map_err(db_err)?;
            }
            None => {
                tx.execute(
                    "INSERT INTO milestones (goal_id,day,title) VALUES (?1,?2,?3)",
                    rusqlite::params![gid, m.day, m.title],
                )
                .map_err(db_err)?;
            }
        }
    }
    for m in &g.metrics {
        let existing: Option<i64> = tx
            .query_row(
                "SELECT id FROM metrics WHERE goal_id=?1 AND lower(name)=lower(?2)",
                rusqlite::params![gid, m.name],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        match existing {
            Some(id) => {
                tx.execute(
                    "UPDATE metrics SET name=?1, unit=?2, baseline=COALESCE(?3, baseline), target=?4, direction=?5 WHERE id=?6",
                    rusqlite::params![m.name, m.unit, m.baseline, m.target, m.direction, id],
                )
                .map_err(db_err)?;
            }
            None => {
                tx.execute(
                    "INSERT INTO metrics (goal_id,name,unit,baseline,target,direction) VALUES (?1,?2,?3,?4,?5,?6)",
                    rusqlite::params![gid, m.name, m.unit, m.baseline, m.target, m.direction],
                )
                .map_err(db_err)?;
            }
        }
    }
    for h in &g.habits {
        let existing: Option<i64> = tx
            .query_row(
                "SELECT id FROM habits WHERE goal_id=?1 AND lower(name)=lower(?2)",
                rusqlite::params![gid, h.name],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        match existing {
            Some(id) => {
                tx.execute(
                    "UPDATE habits SET name=?1, target_per_week=?2 WHERE id=?3",
                    rusqlite::params![h.name, h.target_per_week, id],
                )
                .map_err(db_err)?;
            }
            None => {
                tx.execute(
                    "INSERT INTO habits (goal_id,name,target_per_week) VALUES (?1,?2,?3)",
                    rusqlite::params![gid, h.name, h.target_per_week],
                )
                .map_err(db_err)?;
            }
        }
    }
    for task in &g.tasks {
        let mut st = tx
            .prepare("SELECT id FROM tasks WHERE goal_id=?1 AND lower(title)=lower(?2) AND done_at IS NULL ORDER BY id")
            .map_err(db_err)?;
        let ids: Vec<i64> = st
            .query_map(rusqlite::params![gid, task.title], |r| r.get(0))
            .map_err(db_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db_err)?;
        drop(st);
        match ids.as_slice() {
            [] => insert_template_task(tx, gid, task, warnings)?,
            [id] => {
                if let Some(due) = &task.due_date {
                    tx.execute("UPDATE tasks SET due_date=?1 WHERE id=?2", rusqlite::params![due, id])
                        .map_err(db_err)?;
                }
                if let Some(pri) = &task.priority {
                    tx.execute("UPDATE tasks SET priority=?1 WHERE id=?2", rusqlite::params![pri, id])
                        .map_err(db_err)?;
                }
                apply_optional_task_fields(tx, *id, task, warnings)?;
            }
            many => {
                warnings.push(format!(
                    "task \"{}\": skipped update ({} open tasks share that title under this goal)",
                    task.title.trim(),
                    many.len()
                ));
            }
        }
    }
    Ok(())
}

/// Preview warnings for step caps: incoming truncation, or leaving a legacy over-cap list alone.
fn step_cap_warnings(
    conn: &Connection,
    new: &[&TemplateGoal],
    updated: &[(i64, &TemplateGoal)],
) -> Result<Vec<String>, String> {
    let mut warnings = Vec::new();
    for g in new {
        for task in &g.tasks {
            warn_incoming_capped(&mut warnings, &task.title, &task.steps, true);
        }
    }
    for &(gid, g) in updated {
        for task in &g.tasks {
            if task.steps.is_empty() {
                continue;
            }
            let existing: Option<i64> = conn
                .query_row(
                    "SELECT id FROM tasks WHERE goal_id=?1 AND lower(title)=lower(?2) AND done_at IS NULL",
                    rusqlite::params![gid, task.title],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db_err)?;
            let Some(id) = existing else {
                // New task on an existing goal — same as insert.
                warn_incoming_capped(&mut warnings, &task.title, &task.steps, true);
                continue;
            };
            let n: i64 = conn
                .query_row("SELECT COUNT(*) FROM task_steps WHERE task_id=?1", [id], |r| r.get(0))
                .map_err(db_err)?;
            if n as usize > crate::db::MAX_TASK_STEPS {
                warn_keep_over_cap(&mut warnings, &task.title, n, true);
            } else {
                warn_incoming_capped(&mut warnings, &task.title, &task.steps, true);
            }
        }
    }
    Ok(warnings)
}

/// What an import would create or update, without writing anything.
pub fn preview(db: &Db, t: &Template) -> Result<Preview, String> {
    validate(t)?;
    let (new, updated, skipped) = split(&db.conn, t)?;
    let warnings = step_cap_warnings(&db.conn, &new, &updated)?;
    Ok(count(&new, &updated, skipped, warnings))
}

/// Inserts new goals and updates existing ones (matched by title) in one transaction.
/// Backs up an on-disk database first; fails if that backup cannot be written.
pub fn import(db: &mut Db, t: &Template) -> Result<Preview, String> {
    validate(t)?;
    crate::db::backup_before_import(&db.conn)?;
    let (new, updated, skipped) = split(&db.conn, t)?;
    let mut warnings = Vec::new();
    let tx = db.conn.transaction().map_err(db_err)?;
    for g in &new {
        insert_goal(&tx, g, &mut warnings)?;
    }
    for (gid, g) in &updated {
        update_goal(&tx, *gid, g, &mut warnings)?;
    }
    tx.commit().map_err(db_err)?;
    Ok(count(&new, &updated, skipped, warnings))
}

/// Current plan structure in template v2 form (open tasks that belong to a goal only).
pub fn export(db: &Db) -> Result<Template, String> {
    let habits = db.list_habits().map_err(db_err)?;
    let tasks = db.list_tasks(false).map_err(db_err)?;
    let mut goals = Vec::new();
    for g in db.list_goals().map_err(db_err)? {
        goals.push(TemplateGoal {
            milestones: db
                .list_milestones(g.id)
                .map_err(db_err)?
                .into_iter()
                .map(|m| TemplateMilestone { day: m.day, title: m.title })
                .collect(),
            metrics: db
                .list_metrics(g.id)
                .map_err(db_err)?
                .into_iter()
                .map(|m| TemplateMetric {
                    name: m.name,
                    unit: m.unit,
                    baseline: m.baseline,
                    target: m.target,
                    direction: m.direction,
                })
                .collect(),
            habits: habits
                .iter()
                .filter(|h| h.goal_id == g.id)
                .map(|h| TemplateHabit { name: h.name.clone(), target_per_week: h.target_per_week })
                .collect(),
            tasks: {
                let mut out = Vec::new();
                for t in tasks.iter().filter(|t| t.goal_id == Some(g.id)) {
                    let steps = db
                        .list_task_steps(t.id)
                        .map_err(db_err)?
                        .into_iter()
                        .map(|s| TemplateStep { title: s.title, done: s.done_at.is_some() })
                        .collect();
                    out.push(TemplateTask {
                        title: t.title.clone(),
                        due_date: t.due_date.clone(),
                        priority: Some(t.priority.clone()),
                        notes: (!t.notes.is_empty()).then(|| t.notes.clone()),
                        tags: t.tags.split_whitespace().map(str::to_string).collect(),
                        steps,
                        due_time: t.due_time.clone(),
                        remind_at: t.remind_at.clone(),
                    });
                }
                out
            },
            title: g.title,
            category: g.category,
            why: g.why,
            start_date: g.start_date,
            plan_days: g.plan_days,
            problem: g.problem,
            root_cause: g.root_cause,
            design: g.design,
        });
    }
    Ok(Template { version: VERSION, goals })
}

pub fn to_json(t: &Template) -> Result<String, String> {
    serde_json::to_string_pretty(t).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: &str = r#"{
        "version": 2,
        "goals": [{
            "title": "Run", "category": "Fitness", "plan_days": 30,
            "milestones": [{"day": 10, "title": "5k"}, {"day": 30, "title": "10k"}],
            "metrics": [{"name": "km", "unit": "km", "baseline": 3, "target": 10, "direction": "up"}],
            "habits": [{"name": "Run", "target_per_week": 4}],
            "tasks": [{"title": "Buy shoes", "due_date": "2026-12-10", "priority": "high"}]
        }]
    }"#;

    fn with(edit: impl Fn(&mut Template)) -> Result<Template, String> {
        let mut t = parse(SMALL).unwrap();
        edit(&mut t);
        validate(&t).map(|_| t)
    }

    #[test]
    fn import_creates_rows_and_defaults_optionals() {
        let mut db = Db::open_in_memory().unwrap();
        let p = import(&mut db, &parse(SMALL).unwrap()).unwrap();
        assert_eq!((p.goals, p.milestones, p.metrics, p.habits, p.tasks), (1, 2, 1, 1, 1));
        let g = &db.list_goals().unwrap()[0];
        assert_eq!((g.why.clone(), g.start_date.clone()), (None, None));
        assert_eq!(db.list_milestones(g.id).unwrap().len(), 2);
    }

    #[test]
    fn preview_writes_nothing() {
        let db = Db::open_in_memory().unwrap();
        let p = preview(&db, &parse(SMALL).unwrap()).unwrap();
        assert_eq!(p.goals, 1);
        assert!(db.list_goals().unwrap().is_empty());
    }

    #[test]
    fn reimport_updates_existing_goals() {
        let mut db = Db::open_in_memory().unwrap();
        let t = parse(SMALL).unwrap();
        import(&mut db, &t).unwrap();
        let mut edited = t.clone();
        edited.goals[0].why = Some("Because hills".into());
        edited.goals[0].plan_days = 45;
        edited.goals[0].habits[0].target_per_week = 5;
        edited.goals[0].tasks[0].priority = Some("low".into());
        let again = import(&mut db, &edited).unwrap();
        assert_eq!((again.goals, again.updated), (0, 1));
        assert!(again.skipped.is_empty());
        assert_eq!(db.list_goals().unwrap().len(), 1);
        let g = &db.list_goals().unwrap()[0];
        assert_eq!(g.why.as_deref(), Some("Because hills"));
        assert_eq!(g.plan_days, 45);
        assert_eq!(db.list_habits().unwrap()[0].target_per_week, 5);
        assert_eq!(db.list_tasks(false).unwrap()[0].priority, "low");
    }

    #[test]
    fn reimport_omitted_optionals_do_not_blank_existing() {
        let mut db = Db::open_in_memory().unwrap();
        let mut t = parse(SMALL).unwrap();
        t.goals[0].why = Some("Keep me".into());
        t.goals[0].problem = Some("Problem text".into());
        t.goals[0].root_cause = Some("Root".into());
        t.goals[0].design = Some("Design".into());
        t.goals[0].start_date = Some("2026-01-01".into());
        t.goals[0].tasks[0].due_date = Some("2026-12-10".into());
        t.goals[0].tasks[0].priority = Some("high".into());
        t.goals[0].tasks[0].notes = Some("lace tips".into());
        import(&mut db, &t).unwrap();

        // Re-import with optionals omitted (None) — must not wipe the DB values.
        let mut thin = parse(SMALL).unwrap();
        thin.goals[0].why = None;
        thin.goals[0].problem = None;
        thin.goals[0].root_cause = None;
        thin.goals[0].design = None;
        thin.goals[0].start_date = None;
        thin.goals[0].tasks[0].due_date = None;
        thin.goals[0].tasks[0].priority = None;
        thin.goals[0].tasks[0].notes = None;
        import(&mut db, &thin).unwrap();

        let g = &db.list_goals().unwrap()[0];
        assert_eq!(g.why.as_deref(), Some("Keep me"));
        assert_eq!(g.problem.as_deref(), Some("Problem text"));
        assert_eq!(g.root_cause.as_deref(), Some("Root"));
        assert_eq!(g.design.as_deref(), Some("Design"));
        assert_eq!(g.start_date.as_deref(), Some("2026-01-01"));
        let task = &db.list_tasks(false).unwrap()[0];
        assert_eq!(task.due_date.as_deref(), Some("2026-12-10"));
        assert_eq!(task.priority, "high");
        assert_eq!(task.notes, "lace tips");
    }

    #[test]
    fn reimport_skips_ambiguous_task_title() {
        let mut db = Db::open_in_memory().unwrap();
        import(&mut db, &parse(SMALL).unwrap()).unwrap();
        let gid = db.list_goals().unwrap()[0].id;
        db.conn
            .execute(
                "INSERT INTO tasks (goal_id,title,due_date,priority,tags,notes) VALUES (?1,'Buy shoes',NULL,'medium','','')",
                [gid],
            )
            .unwrap();
        assert_eq!(db.list_tasks(false).unwrap().len(), 2);

        let mut edited = parse(SMALL).unwrap();
        edited.goals[0].tasks[0].priority = Some("low".into());
        edited.goals[0].tasks[0].due_date = Some("2026-12-25".into());
        let again = import(&mut db, &edited).unwrap();
        assert!(
            again.warnings.iter().any(|w| w.contains("skipped update") && w.contains("Buy shoes")),
            "{:?}",
            again.warnings
        );
        for t in db.list_tasks(false).unwrap() {
            assert_ne!(t.priority, "low", "ambiguous match must not overwrite either row");
            assert_ne!(t.due_date.as_deref(), Some("2026-12-25"));
        }
    }

    #[test]
    fn reimport_updates_metric_target() {
        let mut db = Db::open_in_memory().unwrap();
        import(&mut db, &parse(SMALL).unwrap()).unwrap();
        let mut edited = parse(SMALL).unwrap();
        edited.goals[0].metrics[0].target = 42.0;
        let again = import(&mut db, &edited).unwrap();
        assert_eq!((again.goals, again.updated), (0, 1));
        let m = &db.list_metrics(db.list_goals().unwrap()[0].id).unwrap()[0];
        assert_eq!(m.target, 42.0);
        assert_eq!(db.list_metrics(db.list_goals().unwrap()[0].id).unwrap().len(), 1);
    }

    #[test]
    fn reimport_adds_new_habit_on_existing_goal() {
        let mut db = Db::open_in_memory().unwrap();
        import(&mut db, &parse(SMALL).unwrap()).unwrap();
        let mut edited = parse(SMALL).unwrap();
        edited.goals[0].habits.push(crate::models::TemplateHabit { name: "Stretch".into(), target_per_week: 3 });
        let again = import(&mut db, &edited).unwrap();
        assert_eq!(again.updated, 1);
        let habits = db.list_habits().unwrap();
        assert_eq!(habits.len(), 2);
        assert!(habits.iter().any(|h| h.name == "Stretch" && h.target_per_week == 3));
        assert!(habits.iter().any(|h| h.name == "Run"));
    }

    #[test]
    fn case_only_title_match_updates_without_duplicate() {
        let mut db = Db::open_in_memory().unwrap();
        import(&mut db, &parse(SMALL).unwrap()).unwrap();
        let mut edited = parse(SMALL).unwrap();
        edited.goals[0].title = "RUN".into();
        edited.goals[0].why = Some("case match".into());
        let again = import(&mut db, &edited).unwrap();
        assert_eq!((again.goals, again.updated), (0, 1));
        assert_eq!(db.list_goals().unwrap().len(), 1);
        let g = &db.list_goals().unwrap()[0];
        assert_eq!(g.title, "RUN");
        assert_eq!(g.why.as_deref(), Some("case match"));
    }

    #[test]
    fn duplicate_titles_inside_one_file_are_skipped() {
        let mut db = Db::open_in_memory().unwrap();
        let mut t = parse(SMALL).unwrap();
        let mut dup = t.goals[0].clone();
        dup.title = " RUN ".into();
        t.goals.push(dup);
        let p = import(&mut db, &t).unwrap();
        assert_eq!((p.goals, p.skipped.len()), (1, 1));
    }

    #[test]
    fn validation_rejects_bad_input() {
        assert!(parse(r#"{"version": 1, "goals": []}"#).unwrap_err().contains("version"));
        assert!(parse(r#"{"version": 2, "goals": [], "extra": 1}"#).unwrap_err().contains("extra"));
        assert!(with(|t| t.goals[0].title = "  ".into()).is_err());
        assert!(with(|t| t.goals[0].plan_days = 0).is_err());
        assert!(with(|t| t.goals[0].plan_days = MAX_PLAN_DAYS + 1).is_err());
        assert!(with(|t| {
            t.goals[0].plan_days = i64::MAX;
            t.goals[0].milestones.clear();
        })
        .is_err());
        assert!(with(|t| t.goals[0].start_date = Some("12/01/2026".into())).is_err());
        assert!(with(|t| t.goals[0].milestones[0].day = 31).is_err());
        assert!(with(|t| t.goals[0].milestones[0].day = -1).is_err());
        assert!(with(|t| t.goals[0].metrics[0].direction = "sideways".into()).is_err());
        assert!(with(|t| t.goals[0].habits[0].target_per_week = 8).is_err());
        assert!(with(|t| t.goals[0].tasks[0].priority = Some("urgent".into())).is_err());
        assert!(with(|t| t.goals[0].tasks[0].due_date = Some("soon".into())).is_err());
        assert!(with(|_| {}).is_ok());
    }

    #[test]
    fn invalid_template_leaves_database_untouched() {
        let mut db = Db::open_in_memory().unwrap();
        let mut t = parse(SMALL).unwrap();
        t.goals[0].habits[0].target_per_week = 9;
        assert!(import(&mut db, &t).is_err());
        assert!(db.list_goals().unwrap().is_empty());
    }

    #[test]
    fn export_round_trips_small_template() {
        let mut db = Db::open_in_memory().unwrap();
        let t = parse(SMALL).unwrap();
        import(&mut db, &t).unwrap();
        let mut expected = t.clone();
        expected.version = VERSION;
        assert_eq!(export(&db).unwrap(), expected);
        // export -> JSON -> parse stays valid
        assert_eq!(parse(&to_json(&export(&db).unwrap()).unwrap()).unwrap(), expected);
    }

    #[test]
    fn export_excludes_done_tasks() {
        let mut db = Db::open_in_memory().unwrap();
        import(&mut db, &parse(SMALL).unwrap()).unwrap();
        let id = db.list_tasks(false).unwrap()[0].id;
        db.set_task_done(id, Some("2026-12-02T09:00:00")).unwrap();
        assert!(export(&db).unwrap().goals[0].tasks.is_empty());
    }

    #[test]
    fn real_template_file_imports_and_round_trips() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/vector_template.json");
        // The file is personal data and gitignored, so skip on a fresh checkout.
        let Ok(json) = std::fs::read_to_string(path) else { return };
        let t = parse(&json).expect("vector_template.json should be valid v2");
        let mut db = Db::open_in_memory().unwrap();
        let p = import(&mut db, &t).unwrap();
        assert_eq!(p.goals, t.goals.len());
        assert!(p.skipped.is_empty());
        let mut expected = t.clone();
        expected.version = VERSION;
        assert_eq!(export(&db).unwrap(), expected);
    }

    #[test]
    fn v3_fields_round_trip_when_present() {
        let mut db = Db::open_in_memory().unwrap();
        let mut t = parse(SMALL).unwrap();
        t.version = VERSION;
        t.goals[0].tasks[0].notes = Some("lace tips".into());
        t.goals[0].tasks[0].tags = vec!["gear".into()];
        t.goals[0].tasks[0].steps = vec![TemplateStep { title: "Measure".into(), done: false }];
        t.goals[0].tasks[0].due_time = Some("17:00".into());
        import(&mut db, &t).unwrap();
        // Notes/tags applied on import when present.
        let task = db.list_tasks(false).unwrap().into_iter().find(|x| x.title == "Buy shoes").unwrap();
        assert_eq!(task.notes, "lace tips");
        assert!(task.tags.contains("gear"));
        let exported = export(&db).unwrap();
        let steps = &exported.goals[0].tasks[0].steps;
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].title, "Measure");
        assert!(!steps[0].done);
    }

    #[test]
    fn import_caps_steps_at_max() {
        let mut db = Db::open_in_memory().unwrap();
        let mut t = parse(SMALL).unwrap();
        t.version = VERSION;
        let brought = crate::db::MAX_TASK_STEPS + 25;
        t.goals[0].tasks[0].steps =
            (0..brought).map(|i| TemplateStep { title: format!("s{i}"), done: false }).collect();
        let prev = preview(&db, &t).unwrap();
        assert!(
            prev.warnings.iter().any(|w| w.contains("brought") && w.contains(&brought.to_string())),
            "{:?}",
            prev.warnings
        );
        let p = import(&mut db, &t).unwrap();
        assert!(p.warnings.iter().any(|w| w.contains("brought") && w.contains("kept first")), "{:?}", p.warnings);
        let task = db.list_tasks(false).unwrap().into_iter().find(|x| x.title == "Buy shoes").unwrap();
        let steps = db.list_task_steps(task.id).unwrap();
        assert_eq!(steps.len(), crate::db::MAX_TASK_STEPS);
        assert_eq!(steps[0].title, "s0");
        assert_eq!(steps.last().unwrap().title, format!("s{}", crate::db::MAX_TASK_STEPS - 1));
    }

    #[test]
    fn reimport_caps_incoming_steps_when_existing_under_cap() {
        let mut db = Db::open_in_memory().unwrap();
        let mut t = parse(SMALL).unwrap();
        t.version = VERSION;
        t.goals[0].tasks[0].steps = vec![TemplateStep { title: "seed".into(), done: false }];
        import(&mut db, &t).unwrap();
        let brought = crate::db::MAX_TASK_STEPS + 30;
        t.goals[0].tasks[0].steps =
            (0..brought).map(|i| TemplateStep { title: format!("n{i}"), done: false }).collect();
        let prev = preview(&db, &t).unwrap();
        assert!(
            prev.warnings.iter().any(|w| w.contains("brought") && w.contains(&brought.to_string())),
            "{:?}",
            prev.warnings
        );
        let again = import(&mut db, &t).unwrap();
        assert!(
            again.warnings.iter().any(|w| w.contains("brought") && w.contains("kept first")),
            "{:?}",
            again.warnings
        );
        let task_id = db.list_tasks(false).unwrap().into_iter().find(|x| x.title == "Buy shoes").unwrap().id;
        let steps = db.list_task_steps(task_id).unwrap();
        assert_eq!(steps.len(), crate::db::MAX_TASK_STEPS);
        assert_eq!(steps[0].title, "n0");
        assert_eq!(steps.last().unwrap().title, format!("n{}", crate::db::MAX_TASK_STEPS - 1));
    }

    #[test]
    fn reimport_keeps_over_cap_steps_and_warns() {
        let mut db = Db::open_in_memory().unwrap();
        let mut t = parse(SMALL).unwrap();
        t.version = VERSION;
        t.goals[0].tasks[0].steps = vec![TemplateStep { title: "seed".into(), done: false }];
        import(&mut db, &t).unwrap();
        let task_id = db.list_tasks(false).unwrap().into_iter().find(|x| x.title == "Buy shoes").unwrap().id;
        // Bypass add_task_step cap to simulate a legacy over-cap checklist.
        let over = crate::db::MAX_TASK_STEPS + 12;
        db.conn.execute("DELETE FROM task_steps WHERE task_id=?1", [task_id]).unwrap();
        for i in 0..over {
            db.conn
                .execute(
                    "INSERT INTO task_steps (task_id, title, position) VALUES (?1, ?2, ?3)",
                    rusqlite::params![task_id, format!("legacy{i}"), i as i64],
                )
                .unwrap();
        }
        assert_eq!(db.list_task_steps(task_id).unwrap().len(), over);

        t.goals[0].tasks[0].steps = vec![
            TemplateStep { title: "new-a".into(), done: false },
            TemplateStep { title: "new-b".into(), done: false },
        ];
        let prev = preview(&db, &t).unwrap();
        assert!(
            prev.warnings
                .iter()
                .any(|w| w.contains("will keep") && w.contains(&over.to_string()) && w.contains("not replaced")),
            "{:?}",
            prev.warnings
        );

        let again = import(&mut db, &t).unwrap();
        assert!(
            again
                .warnings
                .iter()
                .any(|w| w.contains("kept") && w.contains(&over.to_string()) && w.contains("not replaced")),
            "{:?}",
            again.warnings
        );
        let steps = db.list_task_steps(task_id).unwrap();
        assert_eq!(steps.len(), over);
        assert_eq!(steps[0].title, "legacy0");
        assert_eq!(steps.last().unwrap().title, format!("legacy{}", over - 1));
    }
}
