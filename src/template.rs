//! Template v2: strict validation, preview, transactional import, and export of the plan structure.
//! Export covers goals, milestones, metrics, habits and open tasks; logged history (metric entries,
//! habit check-ins, daily logs) is not part of the template format.

use std::collections::HashSet;

use chrono::NaiveDate;
use rusqlite::Connection;

use crate::db::Db;
use crate::models::*;

const VERSION: u32 = 2;

/// Longest plan a goal may have (about ten years); keeps date arithmetic far from the calendar limit.
pub const MAX_PLAN_DAYS: i64 = 3650;

#[derive(Debug, Default, PartialEq)]
pub struct Preview {
    pub goals: usize,
    pub milestones: usize,
    pub metrics: usize,
    pub habits: usize,
    pub tasks: usize,
    /// Goals not imported because a goal with the same title already exists (or repeats in the file).
    pub skipped: Vec<String>,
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
    if t.version != VERSION {
        return Err(format!("Unsupported template version {} (expected {VERSION})", t.version));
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
                return Err(format!(
                    "Goal \"{name}\": milestone day {} is outside 0..={}",
                    m.day, g.plan_days
                ));
            }
        }
        for m in &g.metrics {
            if m.name.trim().is_empty() {
                return Err(format!("Goal \"{name}\": a metric has an empty name"));
            }
            if m.direction != "up" && m.direction != "down" {
                return Err(format!(
                    "Goal \"{name}\": metric \"{}\" direction must be \"up\" or \"down\"",
                    m.name
                ));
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
                return Err(format!(
                    "Goal \"{name}\": habit \"{}\" target_per_week must be 1..=7",
                    h.name
                ));
            }
        }
        for task in &g.tasks {
            if task.title.trim().is_empty() {
                return Err(format!("Goal \"{name}\": a task has an empty title"));
            }
            if !["high", "medium", "low"].contains(&task.priority.as_str()) {
                return Err(format!(
                    "Goal \"{name}\": task \"{}\" priority must be high, medium or low",
                    task.title
                ));
            }
            check_date(name, "task due_date", &task.due_date)?;
        }
    }
    Ok(())
}

/// Splits the template's goals into those that will be created and the titles that are skipped.
fn split<'a>(conn: &Connection, t: &'a Template) -> Result<(Vec<&'a TemplateGoal>, Vec<String>), String> {
    let mut seen = HashSet::new();
    let (mut new, mut skipped) = (Vec::new(), Vec::new());
    for g in &t.goals {
        let key = g.title.trim().to_lowercase();
        let exists: bool = conn
            .query_row("SELECT EXISTS(SELECT 1 FROM goals WHERE lower(title)=?1)", [&key], |r| r.get(0))
            .map_err(db_err)?;
        if exists || !seen.insert(key) {
            skipped.push(g.title.clone());
        } else {
            new.push(g);
        }
    }
    Ok((new, skipped))
}

fn count(new: &[&TemplateGoal], skipped: Vec<String>) -> Preview {
    Preview {
        goals: new.len(),
        milestones: new.iter().map(|g| g.milestones.len()).sum(),
        metrics: new.iter().map(|g| g.metrics.len()).sum(),
        habits: new.iter().map(|g| g.habits.len()).sum(),
        tasks: new.iter().map(|g| g.tasks.len()).sum(),
        skipped,
    }
}

/// What an import would create, without writing anything.
pub fn preview(db: &Db, t: &Template) -> Result<Preview, String> {
    validate(t)?;
    let (new, skipped) = split(&db.conn, t)?;
    Ok(count(&new, skipped))
}

/// Imports all new goals in a single transaction (all or nothing).
pub fn import(db: &mut Db, t: &Template) -> Result<Preview, String> {
    validate(t)?;
    let (new, skipped) = split(&db.conn, t)?;
    let tx = db.conn.transaction().map_err(db_err)?;
    for g in &new {
        let area = crate::db::ensure_area(&tx, &g.category).map_err(db_err)?;
        tx.execute(
            "INSERT INTO goals (title,category,why,start_date,plan_days,problem,root_cause,design)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            rusqlite::params![
                g.title.trim(),
                area,
                g.why,
                g.start_date,
                g.plan_days,
                g.problem,
                g.root_cause,
                g.design
            ],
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
            tx.execute(
                "INSERT INTO tasks (goal_id,title,due_date,priority) VALUES (?1,?2,?3,?4)",
                rusqlite::params![gid, task.title, task.due_date, task.priority],
            )
            .map_err(db_err)?;
        }
    }
    tx.commit().map_err(db_err)?;
    Ok(count(&new, skipped))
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
            tasks: tasks
                .iter()
                .filter(|t| t.goal_id == Some(g.id))
                .map(|t| TemplateTask {
                    title: t.title.clone(),
                    due_date: t.due_date.clone(),
                    priority: t.priority.clone(),
                })
                .collect(),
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
    fn reimport_skips_existing_goals() {
        let mut db = Db::open_in_memory().unwrap();
        let t = parse(SMALL).unwrap();
        import(&mut db, &t).unwrap();
        let again = import(&mut db, &t).unwrap();
        assert_eq!(again.goals, 0);
        assert_eq!(again.skipped, ["Run"]);
        assert_eq!(db.list_goals().unwrap().len(), 1);
        assert_eq!(db.list_habits().unwrap().len(), 1);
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
        assert!(with(|t| t.goals[0].tasks[0].priority = "urgent".into()).is_err());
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
        assert_eq!(export(&db).unwrap(), t);
        // export -> JSON -> parse stays valid
        assert_eq!(parse(&to_json(&export(&db).unwrap()).unwrap()).unwrap(), t);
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
        assert_eq!(export(&db).unwrap(), t);
    }
}
