//! SQLite storage: schema, migrations, queries and derived values (streaks, progress).
//! Nothing here runs on a timer; callers query after a mutation and cache the result.

use std::path::{Path, PathBuf};

use chrono::{Datelike, Duration, NaiveDate};
use rusqlite::{params, Connection, OptionalExtension};

use crate::models::*;

const SCHEMA_V1: &str = "
CREATE TABLE goals (
    id         INTEGER PRIMARY KEY,
    title      TEXT NOT NULL UNIQUE,
    category   TEXT NOT NULL,
    why        TEXT,
    start_date TEXT,
    plan_days  INTEGER NOT NULL CHECK (plan_days > 0),
    problem    TEXT,
    root_cause TEXT,
    design     TEXT,
    status     TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','paused','done'))
);
CREATE TABLE milestones (
    id      INTEGER PRIMARY KEY,
    goal_id INTEGER NOT NULL REFERENCES goals(id) ON DELETE CASCADE,
    day     INTEGER NOT NULL CHECK (day >= 0),
    title   TEXT NOT NULL,
    done    INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE metrics (
    id        INTEGER PRIMARY KEY,
    goal_id   INTEGER NOT NULL REFERENCES goals(id) ON DELETE CASCADE,
    name      TEXT NOT NULL,
    unit      TEXT NOT NULL DEFAULT '',
    baseline  REAL,
    target    REAL NOT NULL,
    direction TEXT NOT NULL CHECK (direction IN ('up','down'))
);
CREATE TABLE metric_entries (
    id        INTEGER PRIMARY KEY,
    metric_id INTEGER NOT NULL REFERENCES metrics(id) ON DELETE CASCADE,
    date      TEXT NOT NULL,
    value     REAL NOT NULL,
    note      TEXT
);
CREATE INDEX idx_metric_entries ON metric_entries(metric_id, date);
CREATE TABLE habits (
    id              INTEGER PRIMARY KEY,
    goal_id         INTEGER NOT NULL REFERENCES goals(id) ON DELETE CASCADE,
    name            TEXT NOT NULL,
    target_per_week INTEGER NOT NULL CHECK (target_per_week BETWEEN 1 AND 7)
);
CREATE TABLE habit_logs (
    habit_id INTEGER NOT NULL REFERENCES habits(id) ON DELETE CASCADE,
    date     TEXT NOT NULL,
    PRIMARY KEY (habit_id, date)
) WITHOUT ROWID;
CREATE TABLE tasks (
    id           INTEGER PRIMARY KEY,
    goal_id      INTEGER REFERENCES goals(id) ON DELETE SET NULL,
    milestone_id INTEGER REFERENCES milestones(id) ON DELETE SET NULL,
    title        TEXT NOT NULL,
    due_date     TEXT,
    priority     TEXT NOT NULL DEFAULT 'medium' CHECK (priority IN ('high','medium','low')),
    tags         TEXT NOT NULL DEFAULT '',
    done_at      TEXT
);
CREATE INDEX idx_tasks_open ON tasks(done_at, due_date);
CREATE TABLE daily_logs (
    date       TEXT PRIMARY KEY,
    effort_pct INTEGER CHECK (effort_pct BETWEEN 0 AND 100),
    high_point TEXT,
    low_point  TEXT,
    stress     TEXT,
    action     TEXT
);
";

/// Areas are the user's own categories for goals; `goals.category` holds the area name.
const SCHEMA_V2: &str = "
CREATE TABLE areas (
    id   INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE
);
INSERT OR IGNORE INTO areas (name) SELECT category FROM goals GROUP BY category ORDER BY MIN(id);
";

/// Task timer sessions. A row with no `seconds` is the running timer; the partial unique
/// index allows at most one of those.
const SCHEMA_V3: &str = "
CREATE TABLE focus_sessions (
    id         INTEGER PRIMARY KEY,
    task_id    INTEGER REFERENCES tasks(id) ON DELETE SET NULL,
    title      TEXT NOT NULL,
    started_at TEXT NOT NULL,
    seconds    INTEGER CHECK (seconds >= 0)
);
CREATE INDEX idx_focus_started ON focus_sessions(started_at);
CREATE UNIQUE INDEX one_running_timer ON focus_sessions((1)) WHERE seconds IS NULL;
";

/// Recurring task series, occurrence links on tasks, and skip exceptions.
const SCHEMA_V4: &str = "
CREATE TABLE recurrences (
    id                     INTEGER PRIMARY KEY,
    title                  TEXT NOT NULL,
    goal_id                INTEGER REFERENCES goals(id) ON DELETE SET NULL,
    priority               TEXT NOT NULL DEFAULT 'medium' CHECK (priority IN ('high','medium','low')),
    tags                   TEXT NOT NULL DEFAULT '',
    rule_json              TEXT NOT NULL,
    start_date             TEXT NOT NULL,
    end_date               TEXT,
    lead_days              INTEGER NOT NULL DEFAULT 14 CHECK (lead_days >= 0),
    missed_policy          TEXT NOT NULL DEFAULT 'keep_latest',
    paused                 INTEGER NOT NULL DEFAULT 0,
    last_generated_through TEXT
);
CREATE TABLE recurrence_exceptions (
    recurrence_id INTEGER NOT NULL REFERENCES recurrences(id) ON DELETE CASCADE,
    date          TEXT NOT NULL,
    kind          TEXT NOT NULL CHECK (kind IN ('skip')),
    PRIMARY KEY (recurrence_id, date)
) WITHOUT ROWID;
ALTER TABLE tasks ADD COLUMN recurrence_id INTEGER REFERENCES recurrences(id) ON DELETE SET NULL;
ALTER TABLE tasks ADD COLUMN occurrence_date TEXT;
ALTER TABLE tasks ADD COLUMN detached INTEGER NOT NULL DEFAULT 0;
CREATE UNIQUE INDEX idx_tasks_occurrence ON tasks(recurrence_id, occurrence_date)
    WHERE recurrence_id IS NOT NULL AND occurrence_date IS NOT NULL;
";

/// The newest schema version this build can open.
const LATEST_VERSION: i64 = 4;

pub struct Db {
    pub conn: Connection,
}

/// Copies an on-disk database to `<file>.bak-v<version>` before a schema upgrade touches it.
/// An existing backup for that version is kept, and in-memory databases are skipped.
fn backup_before_migrating(conn: &Connection, version: i64) -> rusqlite::Result<()> {
    let Some(path) = conn.path().filter(|p| !p.is_empty()) else { return Ok(()) };
    let backup = format!("{path}.bak-v{version}");
    if Path::new(&backup).exists() {
        return Ok(());
    }
    conn.execute("VACUUM INTO ?1", [backup]).map(|_| ())
}

/// Copies an on-disk database to `<file>.bak-import-<timestamp>` before an import.
/// In-memory databases are skipped. Fails if the backup cannot be written.
pub fn backup_before_import(conn: &Connection) -> Result<(), String> {
    let Some(path) = conn.path().filter(|p| !p.is_empty()) else { return Ok(()) };
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let backup = format!("{path}.bak-import-{stamp}");
    conn.execute("VACUUM INTO ?1", [&backup]).map_err(|e| format!("Could not back up database before import: {e}"))?;
    Ok(())
}

/// Makes sure an area exists and returns its stored spelling (names compare case-insensitively).
pub fn ensure_area(conn: &Connection, name: &str) -> rusqlite::Result<String> {
    let name = name.trim();
    conn.execute("INSERT OR IGNORE INTO areas (name) VALUES (?1)", [name])?;
    conn.query_row("SELECT name FROM areas WHERE name=?1", [name], |r| r.get(0))
}

/// The per-user data folder, created if needed:
/// `%APPDATA%\Vector` (Windows), `~/Library/Application Support/Vector` (macOS) or
/// `$XDG_DATA_HOME/vector` (`~/.local/share/vector`, Linux).
pub fn data_dir() -> Result<PathBuf, String> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let dir = if cfg!(windows) {
        env("APPDATA").ok_or("APPDATA is not set")?.join("Vector")
    } else {
        let home = env("HOME").ok_or("HOME is not set")?;
        if cfg!(target_os = "macos") {
            home.join("Library/Application Support/Vector")
        } else {
            env("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share")).join("vector")
        }
    };
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

impl Db {
    /// `vector.db` inside [`data_dir`].
    pub fn default_path() -> Result<PathBuf, String> {
        Ok(data_dir()?.join("vector.db"))
    }

    /// Opens the database in the per-user data folder.
    pub fn open_default() -> Result<Db, String> {
        Self::open(&Self::default_path()?).map_err(|e| e.to_string())
    }

    pub fn open(path: &Path) -> rusqlite::Result<Db> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> rusqlite::Result<Db> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> rusqlite::Result<Db> {
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;")?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > LATEST_VERSION {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_SCHEMA),
                Some(format!(
                    "this database was made by a newer Vector (schema v{version}; this build understands up to v{LATEST_VERSION})"
                )),
            ));
        }
        if (1..LATEST_VERSION).contains(&version) {
            backup_before_migrating(&conn, version)?;
        }
        if version < 1 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V1} PRAGMA user_version=1; COMMIT;"))?;
        }
        if version < 2 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V2} PRAGMA user_version=2; COMMIT;"))?;
        }
        if version < 3 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V3} PRAGMA user_version=3; COMMIT;"))?;
        }
        if version < 4 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V4} PRAGMA user_version=4; COMMIT;"))?;
        }
        Ok(Db { conn })
    }

    // ---------- Areas ----------

    /// Area names in the order they were created.
    pub fn list_areas(&self) -> rusqlite::Result<Vec<String>> {
        let mut st = self.conn.prepare("SELECT name FROM areas ORDER BY id")?;
        let rows = st.query_map([], |r| r.get(0))?;
        rows.collect()
    }

    pub fn add_area(&self, name: &str) -> rusqlite::Result<()> {
        ensure_area(&self.conn, name).map(|_| ())
    }

    /// Renames an area and every goal that uses it.
    pub fn rename_area(&self, old: &str, new: &str) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("UPDATE areas SET name=?1 WHERE name=?2", [new.trim(), old])?;
        tx.execute("UPDATE goals SET category=?1 WHERE category=?2", [new.trim(), old])?;
        tx.commit()
    }

    /// Deletes an area only when no goal uses it; returns whether it was deleted.
    pub fn delete_area(&self, name: &str) -> rusqlite::Result<bool> {
        let n = self.conn.execute(
            "DELETE FROM areas WHERE name=?1 AND NOT EXISTS (SELECT 1 FROM goals WHERE category=?1)",
            [name],
        )?;
        Ok(n > 0)
    }

    pub fn set_goal_area(&self, goal_id: i64, area: &str) -> rusqlite::Result<()> {
        let area = ensure_area(&self.conn, area)?;
        self.conn.execute("UPDATE goals SET category=?1 WHERE id=?2", params![area, goal_id])?;
        Ok(())
    }

    pub fn add_goal(&self, title: &str, area: &str, plan_days: i64) -> rusqlite::Result<i64> {
        let area = ensure_area(&self.conn, area)?;
        self.conn.execute(
            "INSERT INTO goals (title,category,plan_days) VALUES (?1,?2,?3)",
            params![title.trim(), area, plan_days],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    // ---------- Goals ----------

    pub fn list_goals(&self) -> rusqlite::Result<Vec<Goal>> {
        let mut st = self.conn.prepare(
            "SELECT id,title,category,why,start_date,plan_days,problem,root_cause,design,status
             FROM goals ORDER BY id",
        )?;
        let rows = st.query_map([], |r| {
            Ok(Goal {
                id: r.get(0)?,
                title: r.get(1)?,
                category: r.get(2)?,
                why: r.get(3)?,
                start_date: r.get(4)?,
                plan_days: r.get(5)?,
                problem: r.get(6)?,
                root_cause: r.get(7)?,
                design: r.get(8)?,
                status: r.get(9)?,
            })
        })?;
        rows.collect()
    }

    pub fn set_goal_start(&self, goal_id: i64, start: Option<NaiveDate>) -> rusqlite::Result<()> {
        self.conn
            .execute("UPDATE goals SET start_date=?1 WHERE id=?2", params![start.map(|d| d.to_string()), goal_id])?;
        Ok(())
    }

    /// Updates the Peak Performance Framework text fields; `None` clears a field.
    pub fn update_goal_text(
        &self,
        goal_id: i64,
        problem: Option<&str>,
        root_cause: Option<&str>,
        design: Option<&str>,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE goals SET problem=?1, root_cause=?2, design=?3 WHERE id=?4",
            params![problem, root_cause, design, goal_id],
        )?;
        Ok(())
    }

    /// 0.0..=1.0 from metrics (mean of each metric's progress); falls back to the share of
    /// milestones done when no metric is usable. `None` when there is nothing to measure.
    pub fn goal_progress(&self, goal_id: i64) -> rusqlite::Result<Option<f64>> {
        let mut st = self.conn.prepare(
            "SELECT m.baseline, m.target,
                    (SELECT value FROM metric_entries WHERE metric_id=m.id ORDER BY date, id LIMIT 1),
                    (SELECT value FROM metric_entries WHERE metric_id=m.id ORDER BY date DESC, id DESC LIMIT 1)
             FROM metrics m WHERE m.goal_id=?1",
        )?;
        let fractions: Vec<f64> = st
            .query_map([goal_id], |r| Ok(metric_fraction(r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .flatten()
            .collect();
        if !fractions.is_empty() {
            return Ok(Some(fractions.iter().sum::<f64>() / fractions.len() as f64));
        }
        let (total, done): (i64, Option<i64>) =
            self.conn.query_row("SELECT COUNT(*), SUM(done) FROM milestones WHERE goal_id=?1", [goal_id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        Ok(if total == 0 { None } else { Some(done.unwrap_or(0) as f64 / total as f64) })
    }

    // ---------- Milestones ----------

    pub fn list_milestones(&self, goal_id: i64) -> rusqlite::Result<Vec<Milestone>> {
        let mut st =
            self.conn.prepare("SELECT id,goal_id,day,title,done FROM milestones WHERE goal_id=?1 ORDER BY day, id")?;
        let rows = st.query_map([goal_id], |r| {
            Ok(Milestone {
                id: r.get(0)?,
                goal_id: r.get(1)?,
                day: r.get(2)?,
                title: r.get(3)?,
                done: r.get::<_, i64>(4)? != 0,
            })
        })?;
        rows.collect()
    }

    pub fn set_milestone_done(&self, id: i64, done: bool) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE milestones SET done=?1 WHERE id=?2", params![done as i64, id])?;
        Ok(())
    }

    // ---------- Metrics ----------

    pub fn list_metrics(&self, goal_id: i64) -> rusqlite::Result<Vec<Metric>> {
        let mut st = self.conn.prepare(
            "SELECT id,goal_id,name,unit,baseline,target,direction FROM metrics
             WHERE goal_id=?1 ORDER BY id",
        )?;
        let rows = st.query_map([goal_id], |r| {
            Ok(Metric {
                id: r.get(0)?,
                goal_id: r.get(1)?,
                name: r.get(2)?,
                unit: r.get(3)?,
                baseline: r.get(4)?,
                target: r.get(5)?,
                direction: r.get(6)?,
            })
        })?;
        rows.collect()
    }

    pub fn list_entries(&self, metric_id: i64) -> rusqlite::Result<Vec<MetricEntry>> {
        let mut st = self.conn.prepare(
            "SELECT id,metric_id,date,value,note FROM metric_entries
             WHERE metric_id=?1 ORDER BY date, id",
        )?;
        let rows = st.query_map([metric_id], |r| {
            Ok(MetricEntry { id: r.get(0)?, metric_id: r.get(1)?, date: r.get(2)?, value: r.get(3)?, note: r.get(4)? })
        })?;
        rows.collect()
    }

    pub fn add_entry(&self, metric_id: i64, date: NaiveDate, value: f64, note: Option<&str>) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO metric_entries (metric_id,date,value,note) VALUES (?1,?2,?3,?4)",
            params![metric_id, date.to_string(), value, note],
        )?;
        Ok(())
    }

    pub fn latest_value(&self, metric_id: i64) -> rusqlite::Result<Option<f64>> {
        self.conn
            .query_row(
                "SELECT value FROM metric_entries WHERE metric_id=?1 ORDER BY date DESC, id DESC LIMIT 1",
                [metric_id],
                |r| r.get(0),
            )
            .optional()
    }

    // ---------- Habits ----------

    pub fn list_habits(&self) -> rusqlite::Result<Vec<Habit>> {
        let mut st = self.conn.prepare("SELECT id,goal_id,name,target_per_week FROM habits ORDER BY id")?;
        let rows = st.query_map([], |r| {
            Ok(Habit { id: r.get(0)?, goal_id: r.get(1)?, name: r.get(2)?, target_per_week: r.get(3)? })
        })?;
        rows.collect()
    }

    pub fn habit_logged(&self, habit_id: i64, date: NaiveDate) -> rusqlite::Result<bool> {
        self.conn
            .query_row(
                "SELECT 1 FROM habit_logs WHERE habit_id=?1 AND date=?2",
                params![habit_id, date.to_string()],
                |_| Ok(()),
            )
            .optional()
            .map(|o| o.is_some())
    }

    /// Flips the check-in for `date`; returns the new state (true = logged).
    pub fn toggle_habit(&self, habit_id: i64, date: NaiveDate) -> rusqlite::Result<bool> {
        let d = date.to_string();
        if self.habit_logged(habit_id, date)? {
            self.conn.execute("DELETE FROM habit_logs WHERE habit_id=?1 AND date=?2", params![habit_id, d])?;
            Ok(false)
        } else {
            self.conn.execute("INSERT INTO habit_logs (habit_id,date) VALUES (?1,?2)", params![habit_id, d])?;
            Ok(true)
        }
    }

    /// Check-ins in the Monday-to-today window of `today`'s week.
    pub fn habit_week_count(&self, habit_id: i64, today: NaiveDate) -> rusqlite::Result<i64> {
        let monday = today - Duration::days(today.weekday().num_days_from_monday() as i64);
        self.conn.query_row(
            "SELECT COUNT(*) FROM habit_logs WHERE habit_id=?1 AND date>=?2 AND date<=?3",
            params![habit_id, monday.to_string(), today.to_string()],
            |r| r.get(0),
        )
    }

    /// Streak for a habit. Daily habits (`target` 7) use consecutive days; otherwise consecutive
    /// weeks that met the weekly target (so a 5/week habit does not break over a weekend).
    pub fn habit_streak(&self, habit_id: i64, today: NaiveDate, target: i64) -> rusqlite::Result<u32> {
        let mut st =
            self.conn.prepare("SELECT date FROM habit_logs WHERE habit_id=?1 AND date<=?2 ORDER BY date DESC")?;
        let dates: Vec<NaiveDate> = st
            .query_map(params![habit_id, today.to_string()], |r| r.get::<_, String>(0))?
            .filter_map(|s| s.ok()?.parse().ok())
            .collect();
        Ok(if target >= 7 { streak_from(&dates, today) } else { week_streak_from(&dates, today, target) })
    }

    // ---------- Tasks ----------

    fn map_task(r: &rusqlite::Row) -> rusqlite::Result<Task> {
        Ok(Task {
            id: r.get(0)?,
            goal_id: r.get(1)?,
            milestone_id: r.get(2)?,
            title: r.get(3)?,
            due_date: r.get(4)?,
            priority: r.get(5)?,
            tags: r.get(6)?,
            done_at: r.get(7)?,
            recurrence_id: r.get(8)?,
            occurrence_date: r.get(9)?,
            detached: r.get::<_, i64>(10)? != 0,
        })
    }

    /// Open tasks first (soonest due, then high priority), then done tasks if requested.
    pub fn list_tasks(&self, include_done: bool) -> rusqlite::Result<Vec<Task>> {
        let sql = format!(
            "SELECT id,goal_id,milestone_id,title,due_date,priority,tags,done_at,
                    recurrence_id,occurrence_date,detached FROM tasks
             {} ORDER BY done_at IS NOT NULL, due_date IS NULL, due_date,
             CASE priority WHEN 'high' THEN 0 WHEN 'medium' THEN 1 ELSE 2 END, id",
            if include_done { "" } else { "WHERE done_at IS NULL" }
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([], Self::map_task)?;
        rows.collect()
    }

    pub fn add_task(&self, t: &NewTask) -> rusqlite::Result<i64> {
        let priority = if t.priority.is_empty() { "medium" } else { t.priority.as_str() };
        self.conn.execute(
            "INSERT INTO tasks (goal_id,milestone_id,title,due_date,priority,tags)
             VALUES (?1,?2,?3,?4,?5,?6)",
            params![t.goal_id, t.milestone_id, t.title, t.due_date, priority, t.tags],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// `now` is stored as `done_at` (e.g. an ISO timestamp); pass `None` to reopen.
    pub fn set_task_done(&self, id: i64, now: Option<&str>) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE tasks SET done_at=?1 WHERE id=?2", params![now, id])?;
        Ok(())
    }

    pub fn set_task_due(&self, id: i64, due: Option<NaiveDate>) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE tasks SET due_date=?1 WHERE id=?2", params![due.map(|d| d.to_string()), id])?;
        Ok(())
    }

    pub fn delete_task(&self, id: i64) -> rusqlite::Result<()> {
        // Deleting a generated occurrence records a skip so it is not recreated.
        let link: Option<(i64, String)> = self
            .conn
            .query_row(
                "SELECT recurrence_id, occurrence_date FROM tasks
                 WHERE id=?1 AND recurrence_id IS NOT NULL AND occurrence_date IS NOT NULL AND detached=0",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((rid, date)) = link {
            self.conn.execute(
                "INSERT OR IGNORE INTO recurrence_exceptions (recurrence_id, date, kind) VALUES (?1,?2,'skip')",
                params![rid, date],
            )?;
        }
        self.conn.execute("DELETE FROM tasks WHERE id=?1", [id])?;
        Ok(())
    }

    /// Replaces the editable fields of a task (done state is untouched).
    /// Editing a generated occurrence marks it detached so the series no longer owns it.
    pub fn update_task(&self, id: i64, t: &NewTask) -> rusqlite::Result<()> {
        let priority = if t.priority.is_empty() { "medium" } else { t.priority.as_str() };
        self.conn.execute(
            "UPDATE tasks SET goal_id=?1, title=?2, due_date=?3, priority=?4, tags=?5,
                 detached=CASE WHEN recurrence_id IS NOT NULL THEN 1 ELSE detached END
             WHERE id=?6",
            params![t.goal_id, t.title, t.due_date, priority, t.tags, id],
        )?;
        Ok(())
    }

    // ---------- Recurrences ----------

    #[allow(clippy::too_many_arguments)]
    pub fn add_recurrence(
        &self,
        title: &str,
        goal_id: Option<i64>,
        priority: &str,
        tags: &str,
        rule_json: &str,
        start_date: NaiveDate,
        lead_days: i64,
    ) -> rusqlite::Result<i64> {
        let priority = if priority.is_empty() { "medium" } else { priority };
        self.conn.execute(
            "INSERT INTO recurrences (title,goal_id,priority,tags,rule_json,start_date,lead_days)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![title, goal_id, priority, tags, rule_json, start_date.to_string(), lead_days],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn get_recurrence(&self, id: i64) -> rusqlite::Result<Option<Recurrence>> {
        self.conn
            .query_row(
                "SELECT id,title,goal_id,priority,tags,rule_json,start_date,end_date,lead_days,
                        missed_policy,paused,last_generated_through
                 FROM recurrences WHERE id=?1",
                [id],
                |r| {
                    Ok(Recurrence {
                        id: r.get(0)?,
                        title: r.get(1)?,
                        goal_id: r.get(2)?,
                        priority: r.get(3)?,
                        tags: r.get(4)?,
                        rule_json: r.get(5)?,
                        start_date: r.get(6)?,
                        end_date: r.get(7)?,
                        lead_days: r.get(8)?,
                        missed_policy: r.get(9)?,
                        paused: r.get::<_, i64>(10)? != 0,
                        last_generated_through: r.get(11)?,
                    })
                },
            )
            .optional()
    }

    pub fn update_recurrence_rule(&self, id: i64, rule_json: &str, start_date: NaiveDate) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE recurrences SET rule_json=?1, start_date=?2 WHERE id=?3",
            params![rule_json, start_date.to_string(), id],
        )?;
        Ok(())
    }

    /// Materializes open occurrence tasks through `today + lead_days` for each active series.
    /// Uses KeepLatest for past backlog; skips exception dates; INSERT OR IGNORE on unique key.
    pub fn generate_recurrences(&self, today: NaiveDate) -> rusqlite::Result<()> {
        let mut st = self.conn.prepare(
            "SELECT id,title,goal_id,priority,tags,rule_json,start_date,end_date,lead_days,missed_policy,paused
             FROM recurrences WHERE paused=0",
        )?;
        let rows: Vec<_> = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, i64>(8)?,
                    r.get::<_, String>(9)?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        drop(st);

        for (id, title, goal_id, priority, tags, rule_json, start_s, end_s, lead_days, missed) in rows {
            let Ok(rule) = serde_json::from_str::<crate::recur::Rule>(&rule_json) else { continue };
            let Ok(start) = NaiveDate::parse_from_str(&start_s, "%Y-%m-%d") else { continue };
            let to = today + Duration::days(lead_days.max(0));
            let to = end_s
                .as_deref()
                .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
                .map(|e| e.min(to))
                .unwrap_or(to);
            // Generate from start so KeepLatest can pick the latest past instance.
            let mut dates = crate::recur::occurrences(&rule, start, start, to);
            match crate::recur::MissedPolicy::parse(&missed) {
                crate::recur::MissedPolicy::KeepLatest => {
                    dates = crate::recur::apply_keep_latest(&dates, today);
                }
            }

            let skips: std::collections::HashSet<String> = self
                .conn
                .prepare("SELECT date FROM recurrence_exceptions WHERE recurrence_id=?1 AND kind='skip'")?
                .query_map([id], |r| r.get(0))?
                .filter_map(|r| r.ok())
                .collect();

            for date in dates {
                let key = date.to_string();
                if skips.contains(&key) {
                    continue;
                }
                self.conn.execute(
                    "INSERT OR IGNORE INTO tasks
                     (goal_id,title,due_date,priority,tags,recurrence_id,occurrence_date,detached)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,0)",
                    params![goal_id, title, key, priority, tags, id, key],
                )?;
            }
            self.conn
                .execute("UPDATE recurrences SET last_generated_through=?1 WHERE id=?2", params![to.to_string(), id])?;
        }
        Ok(())
    }

    /// Case-insensitive substring match over goal and task titles, goals first.
    pub fn search(&self, query: &str, limit: usize) -> rusqlite::Result<Vec<SearchHit>> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let pattern = format!("%{}%", q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        let mut st = self.conn.prepare(
            "SELECT 0, id, title, category FROM goals WHERE title LIKE ?1 ESCAPE '\\'
             UNION ALL
             SELECT 1, id, title, COALESCE(due_date, '') FROM tasks WHERE title LIKE ?1 ESCAPE '\\'
             ORDER BY 1, 2 LIMIT ?2",
        )?;
        let rows = st.query_map(params![pattern, limit as i64], |r| {
            Ok(SearchHit { is_task: r.get::<_, i64>(0)? == 1, id: r.get(1)?, title: r.get(2)?, detail: r.get(3)? })
        })?;
        rows.collect()
    }

    // ---------- Task timer ----------

    /// Starts the timer; fails if one is already running.
    pub fn start_timer(&self, task_id: Option<i64>, title: &str, started_at: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO focus_sessions (task_id,title,started_at) VALUES (?1,?2,?3)",
            params![task_id, title, started_at],
        )?;
        Ok(())
    }

    pub fn active_timer(&self) -> rusqlite::Result<Option<ActiveTimer>> {
        self.conn
            .query_row("SELECT id,task_id,title,started_at FROM focus_sessions WHERE seconds IS NULL", [], |r| {
                let started: String = r.get(3)?;
                Ok(ActiveTimer {
                    id: r.get(0)?,
                    task_id: r.get(1)?,
                    title: r.get(2)?,
                    started: chrono::NaiveDateTime::parse_from_str(&started, "%Y-%m-%dT%H:%M:%S")
                        .unwrap_or_else(|_| chrono::Local::now().naive_local()),
                })
            })
            .optional()
    }

    /// Ends the running timer, recording `seconds` of focus.
    pub fn finish_timer(&self, id: i64, seconds: i64) -> rusqlite::Result<()> {
        self.conn
            .execute("UPDATE focus_sessions SET seconds=?1 WHERE id=?2 AND seconds IS NULL", params![seconds, id])?;
        Ok(())
    }

    /// Drops the running timer without recording anything.
    pub fn discard_timer(&self, id: i64) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM focus_sessions WHERE id=?1 AND seconds IS NULL", [id])?;
        Ok(())
    }

    /// Total recorded focus time for sessions that started on `date`.
    pub fn focus_seconds(&self, date: NaiveDate) -> rusqlite::Result<i64> {
        self.conn.query_row(
            "SELECT COALESCE(SUM(seconds),0) FROM focus_sessions WHERE substr(started_at,1,10)=?1",
            [date.to_string()],
            |r| r.get(0),
        )
    }

    // ---------- Daily log ----------

    pub fn get_daily_log(&self, date: NaiveDate) -> rusqlite::Result<Option<DailyLog>> {
        self.conn
            .query_row(
                "SELECT date,effort_pct,high_point,low_point,stress,action FROM daily_logs WHERE date=?1",
                [date.to_string()],
                |r| {
                    Ok(DailyLog {
                        date: r.get(0)?,
                        effort_pct: r.get(1)?,
                        high_point: r.get(2)?,
                        low_point: r.get(3)?,
                        stress: r.get(4)?,
                        action: r.get(5)?,
                    })
                },
            )
            .optional()
    }

    pub fn save_daily_log(&self, l: &DailyLog) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO daily_logs (date,effort_pct,high_point,low_point,stress,action)
             VALUES (?1,?2,?3,?4,?5,?6)
             ON CONFLICT(date) DO UPDATE SET effort_pct=excluded.effort_pct,
               high_point=excluded.high_point, low_point=excluded.low_point,
               stress=excluded.stress, action=excluded.action",
            params![l.date, l.effort_pct, l.high_point, l.low_point, l.stress, l.action],
        )?;
        Ok(())
    }

    /// Average effort % over the 7 days ending `today`.
    pub fn weekly_effort(&self, today: NaiveDate) -> rusqlite::Result<Option<f64>> {
        self.conn.query_row(
            "SELECT AVG(effort_pct) FROM daily_logs WHERE date>=?1 AND date<=?2",
            params![(today - Duration::days(6)).to_string(), today.to_string()],
            |r| r.get(0),
        )
    }
}

// ---------- Pure helpers ----------

/// Progress 0..=1 for one metric. A missing baseline falls back to the first logged value.
/// The sign of (target - baseline) handles "down" metrics, so no direction argument is needed.
pub fn metric_fraction(baseline: Option<f64>, target: f64, first: Option<f64>, latest: Option<f64>) -> Option<f64> {
    let base = baseline.or(first)?;
    let span = target - base;
    if span.abs() < f64::EPSILON {
        return None;
    }
    let current = latest.unwrap_or(base);
    Some(((current - base) / span).clamp(0.0, 1.0))
}

/// `dates_desc` must be sorted newest first.
pub fn streak_from(dates_desc: &[NaiveDate], today: NaiveDate) -> u32 {
    let mut expected = if dates_desc.first() == Some(&today) { today } else { today - Duration::days(1) };
    let mut n = 0;
    for d in dates_desc {
        if *d == expected {
            n += 1;
            expected -= Duration::days(1);
        } else {
            break;
        }
    }
    n
}

fn monday_of(d: NaiveDate) -> NaiveDate {
    d - Duration::days(d.weekday().num_days_from_monday() as i64)
}

/// Consecutive weeks that hit `target` check-ins. The current week counts only once it has
/// already met the target; otherwise the streak is built from earlier completed weeks.
pub fn week_streak_from(dates: &[NaiveDate], today: NaiveDate, target: i64) -> u32 {
    if target <= 0 {
        return 0;
    }
    let mut week_start = monday_of(today);
    let mut n = 0u32;
    let mut skip_partial = true;
    for _ in 0..520 {
        let week_end = week_start + Duration::days(6);
        let end = today.min(week_end);
        let count = dates.iter().filter(|d| **d >= week_start && **d <= end).count() as i64;
        if count >= target {
            n += 1;
            skip_partial = false;
            week_start -= Duration::days(7);
        } else if skip_partial {
            skip_partial = false;
            week_start -= Duration::days(7);
        } else {
            break;
        }
    }
    n
}

/// Calendar date of a milestone: `start_date + day`. `None` until a start date is set.
pub fn milestone_date(start: Option<&str>, day: i64) -> Option<NaiveDate> {
    add_days(start?.parse().ok()?, day)
}

/// `start + days`, or `None` when the result falls outside the calendar range (a hand-edited
/// or imported date near the limit must not panic the UI).
pub fn add_days(start: NaiveDate, days: i64) -> Option<NaiveDate> {
    start.checked_add_signed(Duration::try_days(days)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn seed_goal(db: &Db) -> i64 {
        db.conn.execute("INSERT INTO goals (title,category,plan_days) VALUES ('G','Career',90)", []).unwrap();
        db.conn.last_insert_rowid()
    }

    #[test]
    fn migration_sets_version_and_tables() {
        let db = Db::open_in_memory().unwrap();
        let v: i64 = db.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, 4);
        for t in [
            "areas",
            "goals",
            "milestones",
            "metrics",
            "metric_entries",
            "habits",
            "habit_logs",
            "tasks",
            "daily_logs",
            "focus_sessions",
            "recurrences",
            "recurrence_exceptions",
        ] {
            let n: i64 =
                db.conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name=?1", [t], |r| r.get(0)).unwrap();
            assert_eq!(n, 1, "missing table {t}");
        }
    }

    #[test]
    fn reopening_a_migrated_file_keeps_data() {
        let path = std::env::temp_dir().join(format!("vector_test_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let db = Db::open(&path).unwrap();
            seed_goal(&db);
        }
        let db = Db::open(&path).unwrap();
        assert_eq!(db.list_goals().unwrap().len(), 1);
        drop(db);
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
        }
    }

    #[test]
    fn newer_schema_is_refused() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA user_version=99;").unwrap();
        let err = Db::init(conn).err().expect("a newer schema must not open").to_string();
        assert!(err.contains("newer Vector"), "{err}");
    }

    #[test]
    fn upgrading_a_file_keeps_a_backup_of_the_old_version() {
        let path = std::env::temp_dir().join(format!("vector_backup_test_{}.db", std::process::id()));
        let backup = format!("{}.bak-v3", path.display());
        let cleanup = || {
            for ext in ["", "-wal", "-shm", ".bak-v3"] {
                let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
            }
        };
        cleanup();
        {
            // Build a real v3 file (no v4 tables/columns) so the upgrade path is clean.
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;").unwrap();
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V1} PRAGMA user_version=1; COMMIT;")).unwrap();
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V2} PRAGMA user_version=2; COMMIT;")).unwrap();
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V3} PRAGMA user_version=3; COMMIT;")).unwrap();
            conn.execute("INSERT INTO goals (title,category,plan_days) VALUES ('G','Career',90)", []).unwrap();
        }
        let db = Db::open(&path).unwrap();
        let v: i64 = db.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, LATEST_VERSION);
        let old = Connection::open(&backup).unwrap();
        let (v, goals): (i64, i64) = old
            .query_row("SELECT (SELECT user_version FROM pragma_user_version), (SELECT COUNT(*) FROM goals)", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((v, goals), (3, 1));
        drop((old, db));
        cleanup();
    }

    #[test]
    fn dates_near_the_calendar_limit_do_not_panic() {
        assert_eq!(add_days(NaiveDate::MAX, 1), None);
        assert_eq!(add_days(date("2026-12-02"), i64::MAX), None);
        assert_eq!(milestone_date(Some(&NaiveDate::MAX.to_string()), 30), None);
        assert_eq!(milestone_date(Some("2026-12-02"), 3), Some(date("2026-12-05")));
    }

    #[test]
    fn metric_fraction_up_down_and_edges() {
        assert_eq!(metric_fraction(Some(5.0), 8.0, None, Some(6.5)), Some(0.5));
        assert_eq!(metric_fraction(Some(85.0), 72.0, None, Some(78.5)), Some(0.5)); // down
        assert_eq!(metric_fraction(Some(0.0), 10.0, None, Some(15.0)), Some(1.0)); // clamped
        assert_eq!(metric_fraction(Some(5.0), 8.0, None, Some(4.0)), Some(0.0)); // wrong way
        assert_eq!(metric_fraction(None, 320.0, Some(300.0), Some(310.0)), Some(0.5)); // first entry as baseline
        assert_eq!(metric_fraction(None, 320.0, None, None), None);
        assert_eq!(metric_fraction(Some(5.0), 5.0, None, Some(5.0)), None);
    }

    #[test]
    fn goal_progress_uses_metrics_then_milestones() {
        let db = Db::open_in_memory().unwrap();
        let g = seed_goal(&db);
        assert_eq!(db.goal_progress(g).unwrap(), None);

        db.conn
            .execute("INSERT INTO milestones (goal_id,day,title,done) VALUES (?1,15,'a',1),(?1,30,'b',0)", [g])
            .unwrap();
        assert_eq!(db.goal_progress(g).unwrap(), Some(0.5));

        db.conn
            .execute("INSERT INTO metrics (goal_id,name,baseline,target,direction) VALUES (?1,'m',0,10,'up')", [g])
            .unwrap();
        let m = db.conn.last_insert_rowid();
        assert_eq!(db.goal_progress(g).unwrap(), Some(0.0)); // metric takes over; no entries yet
        db.add_entry(m, date("2026-12-01"), 2.0, None).unwrap();
        db.add_entry(m, date("2026-12-02"), 4.0, None).unwrap();
        assert_eq!(db.latest_value(m).unwrap(), Some(4.0));
        assert_eq!(db.goal_progress(g).unwrap(), Some(0.4));
    }

    #[test]
    fn streak_rules() {
        let today = date("2026-12-10");
        let d = |s| date(s);
        assert_eq!(streak_from(&[], today), 0);
        assert_eq!(streak_from(&[d("2026-12-10"), d("2026-12-09"), d("2026-12-08")], today), 3);
        assert_eq!(streak_from(&[d("2026-12-09"), d("2026-12-08")], today), 2); // today not yet logged
        assert_eq!(streak_from(&[d("2026-12-10"), d("2026-12-08")], today), 1); // gap
        assert_eq!(streak_from(&[d("2026-12-07")], today), 0);
    }

    #[test]
    fn week_streak_survives_weekends() {
        let d = |s| date(s);
        // Target 5: Mon–Fri logged, Friday today → current week met → 1w.
        let fri = d("2026-12-04");
        let this_week: Vec<_> =
            ["2026-11-30", "2026-12-01", "2026-12-02", "2026-12-03", "2026-12-04"].iter().map(|s| d(s)).collect();
        assert_eq!(week_streak_from(&this_week, fri, 5), 1);
        // Wed with only 3 check-ins, but last week hit 5 → still 1w (partial current week skipped).
        let wed = d("2026-12-02");
        let mut dates = vec![d("2026-11-30"), d("2026-12-01"), d("2026-12-02")];
        for day in ["2026-11-24", "2026-11-25", "2026-11-26", "2026-11-27", "2026-11-28"] {
            dates.push(d(day));
        }
        assert_eq!(week_streak_from(&dates, wed, 5), 1);
        // Older met week with a gap since then → 0.
        assert_eq!(
            week_streak_from(
                &[d("2026-11-17"), d("2026-11-18"), d("2026-11-19"), d("2026-11-20"), d("2026-11-21")],
                wed,
                5
            ),
            0
        );
    }

    #[test]
    fn habit_toggle_streak_and_week_count() {
        let db = Db::open_in_memory().unwrap();
        let g = seed_goal(&db);
        db.conn.execute("INSERT INTO habits (goal_id,name,target_per_week) VALUES (?1,'h',5)", [g]).unwrap();
        let h = db.conn.last_insert_rowid();
        let wed = date("2026-12-02"); // a Wednesday; week starts Mon 2026-11-30
        for day in ["2026-11-29", "2026-11-30", "2026-12-01", "2026-12-02"] {
            assert!(db.toggle_habit(h, date(day)).unwrap());
        }
        assert_eq!(db.habit_week_count(h, wed).unwrap(), 3); // Sunday 29th is last week
                                                             // 3/5 this week → week streak 0 until the target is met (or a prior week was).
        assert_eq!(db.habit_streak(h, wed, 5).unwrap(), 0);
        // Daily target still uses day streaks.
        assert_eq!(db.habit_streak(h, wed, 7).unwrap(), 4);
        assert!(!db.toggle_habit(h, wed).unwrap()); // untoggle today
        assert_eq!(db.habit_streak(h, wed, 7).unwrap(), 3); // yesterday still counts
    }

    #[test]
    fn tasks_order_and_done() {
        let db = Db::open_in_memory().unwrap();
        let mk = |title: &str, due: Option<&str>, p: &str| NewTask {
            title: title.into(),
            due_date: due.map(Into::into),
            priority: p.into(),
            ..Default::default()
        };
        db.add_task(&mk("later", Some("2026-12-05"), "high")).unwrap();
        db.add_task(&mk("soon low", Some("2026-12-03"), "low")).unwrap();
        db.add_task(&mk("soon high", Some("2026-12-03"), "high")).unwrap();
        let undated = db.add_task(&mk("undated", None, "")).unwrap();
        let titles: Vec<_> = db.list_tasks(false).unwrap().into_iter().map(|t| t.title).collect();
        assert_eq!(titles, ["soon high", "soon low", "later", "undated"]);

        db.set_task_done(undated, Some("2026-12-02T10:00:00")).unwrap();
        assert_eq!(db.list_tasks(false).unwrap().len(), 3);
        assert_eq!(db.list_tasks(true).unwrap().last().unwrap().title, "undated");
        db.delete_task(undated).unwrap();
        assert_eq!(db.list_tasks(true).unwrap().len(), 3);
    }

    #[test]
    fn generate_recurrences_keep_latest_and_skip() {
        let db = Db::open_in_memory().unwrap();
        let rule = crate::recur::Rule::daily();
        let json = serde_json::to_string(&rule).unwrap();
        let start = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap();
        let rid = db.add_recurrence("Water plants", None, "medium", "", &json, start, 2).unwrap();
        db.generate_recurrences(today).unwrap();
        let tasks = db.list_tasks(false).unwrap();
        // KeepLatest: one past (Jan 4) + today + lead (Jan 6, Jan 7)
        let dates: Vec<_> = tasks.iter().filter_map(|t| t.occurrence_date.as_deref()).collect();
        assert_eq!(dates, ["2026-01-04", "2026-01-05", "2026-01-06", "2026-01-07"]);
        // Skip one and regenerate — should not recreate it.
        let skip_id = tasks.iter().find(|t| t.occurrence_date.as_deref() == Some("2026-01-06")).unwrap().id;
        db.delete_task(skip_id).unwrap();
        db.generate_recurrences(today).unwrap();
        let dates: Vec<_> = db.list_tasks(false).unwrap().into_iter().filter_map(|t| t.occurrence_date).collect();
        assert!(!dates.iter().any(|d| d == "2026-01-06"));
        assert_eq!(rid, tasks[0].recurrence_id.unwrap());
    }

    #[test]
    fn daily_log_upsert_and_weekly_effort() {
        let db = Db::open_in_memory().unwrap();
        let log = |d: &str, e| DailyLog { date: d.into(), effort_pct: Some(e), ..Default::default() };
        db.save_daily_log(&log("2026-12-01", 80)).unwrap();
        db.save_daily_log(&log("2026-12-02", 100)).unwrap();
        db.save_daily_log(&log("2026-12-02", 90)).unwrap(); // overwrite
        db.save_daily_log(&log("2026-11-01", 10)).unwrap(); // outside window
        assert_eq!(db.get_daily_log(date("2026-12-02")).unwrap().unwrap().effort_pct, Some(90));
        assert_eq!(db.weekly_effort(date("2026-12-02")).unwrap(), Some(85.0));
        assert_eq!(db.weekly_effort(date("2027-03-01")).unwrap(), None);
    }

    #[test]
    fn milestone_dates_follow_start_date() {
        assert_eq!(milestone_date(None, 15), None);
        assert_eq!(milestone_date(Some("2026-12-01"), 15), Some(date("2026-12-16")));
        // shifting the start moves every milestone
        assert_eq!(milestone_date(Some("2027-01-01"), 15), Some(date("2027-01-16")));
    }

    #[test]
    fn update_goal_text_sets_and_clears() {
        let db = Db::open_in_memory().unwrap();
        let g = seed_goal(&db);
        db.update_goal_text(g, Some("p"), Some("r"), None).unwrap();
        let goal = &db.list_goals().unwrap()[0];
        assert_eq!(
            (goal.problem.as_deref(), goal.root_cause.as_deref(), goal.design.as_deref()),
            (Some("p"), Some("r"), None)
        );
        db.update_goal_text(g, None, None, Some("d")).unwrap();
        let goal = &db.list_goals().unwrap()[0];
        assert_eq!((goal.problem.as_deref(), goal.design.as_deref()), (None, Some("d")));
    }

    #[test]
    fn search_and_update_task() {
        let db = Db::open_in_memory().unwrap();
        let g = seed_goal(&db);
        let t = db.add_task(&NewTask { title: "Apply to 50% of roles".into(), ..Default::default() }).unwrap();
        db.add_task(&NewTask { title: "Other".into(), ..Default::default() }).unwrap();
        let hits = db.search("g", 10).unwrap();
        assert_eq!((hits[0].is_task, hits[0].id), (false, g)); // goal 'G' first, case-insensitive
        let hits = db.search("50%", 10).unwrap();
        assert_eq!(hits.len(), 1); // '%' is literal, not a wildcard
        assert_eq!((hits[0].is_task, hits[0].id), (true, t));
        assert!(db.search("  ", 10).unwrap().is_empty());

        db.update_task(
            t,
            &NewTask { title: "Renamed".into(), priority: "high".into(), goal_id: Some(g), ..Default::default() },
        )
        .unwrap();
        let task = db.list_tasks(false).unwrap().into_iter().find(|x| x.id == t).unwrap();
        assert_eq!((task.title.as_str(), task.priority.as_str(), task.goal_id), ("Renamed", "high", Some(g)));
    }

    #[test]
    fn set_goal_start_persists() {
        let db = Db::open_in_memory().unwrap();
        let g = seed_goal(&db);
        db.set_goal_start(g, Some(date("2026-12-07"))).unwrap();
        assert_eq!(db.list_goals().unwrap()[0].start_date.as_deref(), Some("2026-12-07"));
        db.set_goal_start(g, None).unwrap();
        assert_eq!(db.list_goals().unwrap()[0].start_date, None);
    }

    #[test]
    fn areas_follow_goals_and_can_be_managed() {
        let db = Db::open_in_memory().unwrap();
        assert!(db.list_areas().unwrap().is_empty());
        let g = db.add_goal("Run a 10k", "Fitness", 60).unwrap();
        db.add_area("Career").unwrap();
        db.add_area("career").unwrap(); // same area, different case
        assert_eq!(db.list_areas().unwrap(), ["Fitness", "Career"]);

        // An area that goals use cannot be deleted; an empty one can.
        assert!(!db.delete_area("Fitness").unwrap());
        assert!(db.delete_area("Career").unwrap());

        db.rename_area("Fitness", "Health").unwrap();
        assert_eq!(db.list_areas().unwrap(), ["Health"]);
        assert_eq!(db.list_goals().unwrap()[0].category, "Health");

        db.set_goal_area(g, "learning").unwrap();
        assert_eq!(db.list_goals().unwrap()[0].category, "learning");
        assert_eq!(db.list_areas().unwrap(), ["Health", "learning"]);
    }

    #[test]
    fn timer_runs_once_and_records_focus_time() {
        let db = Db::open_in_memory().unwrap();
        let t = db.add_task(&NewTask { title: "Write".into(), ..Default::default() }).unwrap();
        assert!(db.active_timer().unwrap().is_none());

        db.start_timer(Some(t), "Write", "2026-12-03T10:00:00").unwrap();
        assert!(db.start_timer(Some(t), "Write", "2026-12-03T10:05:00").is_err()); // only one at a time
        let a = db.active_timer().unwrap().unwrap();
        assert_eq!((a.task_id, a.title.as_str()), (Some(t), "Write"));
        assert_eq!(db.focus_seconds(date("2026-12-03")).unwrap(), 0); // running time isn't counted yet

        db.finish_timer(a.id, 25 * 60).unwrap();
        assert!(db.active_timer().unwrap().is_none());
        db.start_timer(None, "Again", "2026-12-03T11:00:00").unwrap();
        let b = db.active_timer().unwrap().unwrap();
        db.finish_timer(b.id, 600).unwrap();
        assert_eq!(db.focus_seconds(date("2026-12-03")).unwrap(), 35 * 60);
        assert_eq!(db.focus_seconds(date("2026-12-04")).unwrap(), 0);

        db.start_timer(Some(t), "Write", "2026-12-04T09:00:00").unwrap();
        let c = db.active_timer().unwrap().unwrap();
        db.discard_timer(c.id).unwrap();
        assert!(db.active_timer().unwrap().is_none());

        // Deleting the task keeps its recorded time.
        db.delete_task(t).unwrap();
        assert_eq!(db.focus_seconds(date("2026-12-03")).unwrap(), 35 * 60);

        // A running timer survives delete (task_id SET NULL) so the UI can prompt to save it.
        let t2 = db.add_task(&NewTask { title: "Live".into(), ..Default::default() }).unwrap();
        db.start_timer(Some(t2), "Live", "2026-12-05T09:00:00").unwrap();
        db.delete_task(t2).unwrap();
        let orphan = db.active_timer().unwrap().unwrap();
        assert_eq!((orphan.task_id, orphan.title.as_str()), (None, "Live"));
        db.discard_timer(orphan.id).unwrap();
    }

    #[test]
    fn migration_seeds_areas_from_existing_goal_categories() {
        let db = Db::open_in_memory().unwrap();
        db.conn.execute("DROP TABLE areas", []).unwrap();
        db.conn.execute_batch("PRAGMA user_version=1;").unwrap();
        db.conn
            .execute_batch("INSERT INTO goals (title,category,plan_days) VALUES ('A','Career',90),('B','Education',90),('C','Career',90);")
            .unwrap();
        db.conn.execute_batch(SCHEMA_V2).unwrap();
        assert_eq!(db.list_areas().unwrap(), ["Career", "Education"]);
    }
}
