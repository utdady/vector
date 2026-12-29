//! SQLite storage: schema, migrations, queries and derived values (streaks, progress).
//! Nothing here runs on a timer; callers query after a mutation and cache the result.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Utc};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};

use crate::models::*;

/// Max checklist steps per task / series template (UI add + import).
pub const MAX_TASK_STEPS: usize = 100;

/// GUI opens wait this long on SQLITE_BUSY (keep the window responsive).
pub const BUSY_MS_GUI: u64 = 500;
/// CLI / `--notify` / `--import` can wait longer without a visible freeze.
pub const BUSY_MS_CLI: u64 = 5000;

fn new_toast_token(conn: &Connection) -> rusqlite::Result<String> {
    conn.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))
}

/// Map rusqlite errors for the footer: busy → clear retry hint.
pub fn format_db_error(e: rusqlite::Error) -> String {
    match &e {
        rusqlite::Error::SqliteFailure(err, _) if err.code == rusqlite::ErrorCode::DatabaseBusy => {
            "database busy, try again".into()
        }
        _ => e.to_string(),
    }
}

/// Log once per process when a legacy over-cap series template is truncated on materialize.
fn warn_legacy_over_cap_series_once(recurrence_id: i64, count: i64) {
    static WARNED: OnceLock<Mutex<HashSet<i64>>> = OnceLock::new();
    let set = WARNED.get_or_init(|| Mutex::new(HashSet::new()));
    let Ok(mut guard) = set.lock() else { return };
    if !guard.insert(recurrence_id) {
        return;
    }
    crate::log_session(
        "series_steps_capped",
        &format!("recurrence_id={recurrence_id}\tcount={count}\tkept={MAX_TASK_STEPS}"),
    );
}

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
    lead_days              INTEGER NOT NULL DEFAULT 0 CHECK (lead_days >= 0),
    missed_policy          TEXT NOT NULL DEFAULT 'roll_forward',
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

/// Notification settings and action log (feedback / de-dupe).
const SCHEMA_V5: &str = "
CREATE TABLE notification_settings (
    id          INTEGER PRIMARY KEY CHECK (id = 1),
    quiet_start TEXT,
    quiet_end   TEXT,
    daily_cap   INTEGER NOT NULL DEFAULT 3 CHECK (daily_cap BETWEEN 0 AND 20),
    enabled_json TEXT NOT NULL DEFAULT '{}'
);
INSERT OR IGNORE INTO notification_settings (id) VALUES (1);
CREATE TABLE notification_log (
    id         INTEGER PRIMARY KEY,
    kind       TEXT NOT NULL,
    subject_id INTEGER,
    fire_at    TEXT NOT NULL,
    shown_at   TEXT,
    action     TEXT
);
CREATE INDEX idx_notification_log_day ON notification_log(fire_at);
";

/// Missed exceptions; timer target; notification sound.
const SCHEMA_V6: &str = "
CREATE TABLE recurrence_exceptions_v6 (
    recurrence_id INTEGER NOT NULL REFERENCES recurrences(id) ON DELETE CASCADE,
    date          TEXT NOT NULL,
    kind          TEXT NOT NULL CHECK (kind IN ('skip','missed')),
    PRIMARY KEY (recurrence_id, date)
) WITHOUT ROWID;
INSERT INTO recurrence_exceptions_v6 SELECT recurrence_id, date, kind FROM recurrence_exceptions;
DROP TABLE recurrence_exceptions;
ALTER TABLE recurrence_exceptions_v6 RENAME TO recurrence_exceptions;
ALTER TABLE focus_sessions ADD COLUMN target_secs INTEGER;
ALTER TABLE notification_settings ADD COLUMN sound_enabled INTEGER NOT NULL DEFAULT 1;
";

/// Toast snooze-until and default timer length (additive after v6).
const SCHEMA_V7: &str = "
ALTER TABLE tasks ADD COLUMN snooze_until TEXT;
ALTER TABLE notification_settings ADD COLUMN default_timer_mins INTEGER NOT NULL DEFAULT 25;
";

/// Rebuild `tasks` with AUTOINCREMENT so deleted ids are never reused, plus a delete trigger
/// that clears stale toast log rows. Applied with `foreign_keys=OFF` outside the transaction.
const SCHEMA_V8: &str = "
CREATE TABLE tasks_v8 (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    goal_id         INTEGER REFERENCES goals(id) ON DELETE SET NULL,
    milestone_id    INTEGER REFERENCES milestones(id) ON DELETE SET NULL,
    title           TEXT NOT NULL,
    due_date        TEXT,
    priority        TEXT NOT NULL DEFAULT 'medium' CHECK (priority IN ('high','medium','low')),
    tags            TEXT NOT NULL DEFAULT '',
    done_at         TEXT,
    recurrence_id   INTEGER REFERENCES recurrences(id) ON DELETE SET NULL,
    occurrence_date TEXT,
    detached        INTEGER NOT NULL DEFAULT 0,
    snooze_until    TEXT
);
INSERT INTO tasks_v8 (id,goal_id,milestone_id,title,due_date,priority,tags,done_at,
                      recurrence_id,occurrence_date,detached,snooze_until)
SELECT id,goal_id,milestone_id,title,due_date,priority,tags,done_at,
       recurrence_id,occurrence_date,detached,snooze_until FROM tasks;
DROP TABLE tasks;
ALTER TABLE tasks_v8 RENAME TO tasks;
-- Pre-existing orphans (FK was off / deletes without CASCADE).
-- SET NULL columns: null dangling ids. CASCADE NOT NULL children: delete orphan rows.
UPDATE tasks SET goal_id = NULL
 WHERE goal_id IS NOT NULL AND goal_id NOT IN (SELECT id FROM goals);
UPDATE tasks SET milestone_id = NULL
 WHERE milestone_id IS NOT NULL AND (
     milestone_id NOT IN (SELECT id FROM milestones)
     OR milestone_id IN (SELECT id FROM milestones WHERE goal_id NOT IN (SELECT id FROM goals))
 );
UPDATE tasks SET recurrence_id = NULL
 WHERE recurrence_id IS NOT NULL AND recurrence_id NOT IN (SELECT id FROM recurrences);
UPDATE focus_sessions SET task_id = NULL
 WHERE task_id IS NOT NULL AND task_id NOT IN (SELECT id FROM tasks);
UPDATE recurrences SET goal_id = NULL
 WHERE goal_id IS NOT NULL AND goal_id NOT IN (SELECT id FROM goals);
DELETE FROM habit_logs
 WHERE habit_id NOT IN (SELECT id FROM habits)
    OR habit_id IN (SELECT id FROM habits WHERE goal_id NOT IN (SELECT id FROM goals));
DELETE FROM metric_entries
 WHERE metric_id NOT IN (SELECT id FROM metrics)
    OR metric_id IN (SELECT id FROM metrics WHERE goal_id NOT IN (SELECT id FROM goals));
DELETE FROM recurrence_exceptions WHERE recurrence_id NOT IN (SELECT id FROM recurrences);
DELETE FROM habits WHERE goal_id NOT IN (SELECT id FROM goals);
DELETE FROM milestones WHERE goal_id NOT IN (SELECT id FROM goals);
DELETE FROM metrics WHERE goal_id NOT IN (SELECT id FROM goals);
CREATE INDEX idx_tasks_open ON tasks(done_at, due_date);
CREATE UNIQUE INDEX idx_tasks_occurrence ON tasks(recurrence_id, occurrence_date)
    WHERE recurrence_id IS NOT NULL AND occurrence_date IS NOT NULL;
UPDATE sqlite_sequence SET seq = seq + 100 WHERE name = 'tasks';
CREATE TRIGGER trg_tasks_delete_log AFTER DELETE ON tasks BEGIN
    DELETE FROM notification_log
     WHERE subject_id = OLD.id AND kind IN ('due_task','overdue_task','reminder');
END;
DELETE FROM notification_log
 WHERE kind IN ('due_task','overdue_task') AND subject_id IS NOT NULL
   AND subject_id NOT IN (SELECT id FROM tasks);
";

/// Notes on tasks and series templates.
const SCHEMA_V9: &str = "
ALTER TABLE tasks       ADD COLUMN notes TEXT NOT NULL DEFAULT '';
ALTER TABLE recurrences ADD COLUMN notes TEXT NOT NULL DEFAULT '';
";

/// Flat one-level checklist steps for tasks and series templates.
const SCHEMA_V10: &str = "
CREATE TABLE task_steps (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id    INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    title      TEXT NOT NULL CHECK (length(trim(title)) > 0),
    position   INTEGER NOT NULL DEFAULT 0,
    done_at    TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%S','now','localtime'))
);
CREATE INDEX idx_task_steps_task ON task_steps(task_id, position);
CREATE TABLE recurrence_steps (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    recurrence_id INTEGER NOT NULL REFERENCES recurrences(id) ON DELETE CASCADE,
    title         TEXT NOT NULL CHECK (length(trim(title)) > 0),
    position      INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_recurrence_steps ON recurrence_steps(recurrence_id, position);
";

/// Optional local due time (HH:MM); display/sort only until reminder PR.
const SCHEMA_V11: &str = "
ALTER TABLE tasks       ADD COLUMN due_time TEXT;
ALTER TABLE recurrences ADD COLUMN due_time TEXT;
";

/// Timed reminders, claim refs, and default offset setting.
const SCHEMA_V12: &str = "
ALTER TABLE tasks ADD COLUMN remind_at         TEXT;
ALTER TABLE tasks ADD COLUMN remind_offset_min INTEGER;
ALTER TABLE recurrences ADD COLUMN remind_offset_min INTEGER;
ALTER TABLE notification_settings ADD COLUMN default_remind_offset_min INTEGER DEFAULT 0;
ALTER TABLE notification_log ADD COLUMN ref TEXT;
CREATE UNIQUE INDEX idx_notification_log_ref ON notification_log(kind, subject_id, ref) WHERE ref IS NOT NULL;
CREATE INDEX idx_tasks_remind ON tasks(remind_at) WHERE remind_at IS NOT NULL AND done_at IS NULL;
";

/// External ids for Microsoft To Do (and similar) re-import.
const SCHEMA_V13: &str = "
ALTER TABLE tasks ADD COLUMN ext_source TEXT;
ALTER TABLE tasks ADD COLUMN ext_id TEXT;
CREATE UNIQUE INDEX idx_tasks_ext ON tasks(ext_source, ext_id)
    WHERE ext_source IS NOT NULL AND ext_id IS NOT NULL;
";

/// Generic key/value app settings (e.g. handoff dialog options under key `handoff`).
const SCHEMA_V14: &str = "
CREATE TABLE app_settings (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);
";

/// Audit marker: who created the row (`user` GUI/import, `agent` CLI/MCP). Distinct from `ext_source`.
const SCHEMA_V15: &str = "
ALTER TABLE tasks ADD COLUMN source TEXT NOT NULL DEFAULT 'user'
    CHECK (source IN ('user','agent'));
ALTER TABLE habit_logs ADD COLUMN source TEXT NOT NULL DEFAULT 'user'
    CHECK (source IN ('user','agent'));
ALTER TABLE metric_entries ADD COLUMN source TEXT NOT NULL DEFAULT 'user'
    CHECK (source IN ('user','agent'));
";

/// Agent check-in status. Distinct from human `tasks.notes`.
const SCHEMA_V16: &str = "
ALTER TABLE habit_logs ADD COLUMN note TEXT;
ALTER TABLE tasks ADD COLUMN agent_note TEXT;
";

/// Single-use token on a shown toast so `vector://done|snooze` cannot fire from a guessed id.
const SCHEMA_V17: &str = "
ALTER TABLE notification_log ADD COLUMN token TEXT;
CREATE INDEX idx_notification_log_token ON notification_log(subject_id, token) WHERE token IS NOT NULL;
";

/// Separate snooze token so a Done click cannot reuse the Snooze secret, and vice versa.
const SCHEMA_V18: &str = "
ALTER TABLE notification_log ADD COLUMN snooze_token TEXT;
CREATE INDEX idx_notification_log_snooze_token ON notification_log(subject_id, snooze_token) WHERE snooze_token IS NOT NULL;
";

/// Shown toast tokens stop working after this many hours.
pub const TOAST_TOKEN_TTL_HOURS: i64 = 24 * 7;

/// The newest schema version this build can open.
const LATEST_VERSION: i64 = 18;

/// Max import / To Do JSON file size accepted by the GUI and CLI.
pub const MAX_IMPORT_BYTES: u64 = 10 * 1024 * 1024;

/// Max stored characters for habit-log / task-done status notes.
pub const STATUS_NOTE_CHARS: usize = 300;

/// Serializes tests that mutate `VECTOR_DATA_DIR`.
#[cfg(test)]
pub(crate) static DATA_DIR_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Trim and cap a status note. Empty / whitespace becomes `None`.
pub fn cap_status_note(note: Option<&str>) -> Option<String> {
    let t = note?.trim();
    if t.is_empty() {
        return None;
    }
    Some(t.chars().take(STATUS_NOTE_CHARS).collect())
}

pub struct Db {
    pub conn: Connection,
}

impl Db {
    /// SQLite `PRAGMA data_version` — increments when *another* connection writes.
    /// This connection's own writes do not change the value (good for GUI self-reloads).
    pub fn data_version(&self) -> rusqlite::Result<i64> {
        self.conn.query_row("PRAGMA data_version", [], |r| r.get(0))
    }
}

/// Copies an on-disk database to `<file>.bak-v<version>` before a schema upgrade touches it.
/// An existing backup for that version is kept, and in-memory databases are skipped.
fn backup_before_migrating(conn: &Connection, version: i64) -> rusqlite::Result<()> {
    let Some(path) = conn.path().filter(|p| !p.is_empty()) else { return Ok(()) };
    let backup = format!("{path}.bak-v{version}");
    if Path::new(&backup).exists() {
        return Ok(());
    }
    conn.execute("VACUUM INTO ?1", [backup.as_str()])?;
    restrict_private_file(Path::new(&backup));
    Ok(())
}

/// One-time named backup before the v8 tasks rebuild (`vector.db.pre-v8`).
fn backup_pre_v8(conn: &Connection) -> rusqlite::Result<()> {
    let Some(path) = conn.path().filter(|p| !p.is_empty()) else { return Ok(()) };
    let backup = format!("{path}.pre-v8");
    if Path::new(&backup).exists() {
        return Ok(());
    }
    conn.execute("VACUUM INTO ?1", [backup.as_str()])?;
    restrict_private_file(Path::new(&backup));
    Ok(())
}

/// Cap `s` at `max_bytes` without splitting a UTF-8 codepoint (byte slicing would panic).
fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Copies an on-disk database to `<file>.bak-import-<timestamp>` before an import.
/// Timestamp includes milliseconds; a numeric suffix is added if that path already exists
/// (e.g. two imports in the same millisecond). In-memory databases are skipped.
pub fn backup_before_import(conn: &Connection) -> Result<(), String> {
    let Some(path) = conn.path().filter(|p| !p.is_empty()) else { return Ok(()) };
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S-%3f");
    for n in 0..100u32 {
        let backup =
            if n == 0 { format!("{path}.bak-import-{stamp}") } else { format!("{path}.bak-import-{stamp}-{n}") };
        if std::path::Path::new(&backup).exists() {
            continue;
        }
        conn.execute("VACUUM INTO ?1", [&backup])
            .map_err(|e| format!("Could not back up database before import: {e}"))?;
        restrict_private_file(std::path::Path::new(&backup));
        return Ok(());
    }
    Err("Could not back up database before import: too many backups in the same instant".into())
}

/// Max rolling agent-write snapshots under `{data_dir}/backups/`.
pub const AGENT_BACKUP_KEEP: usize = 20;
/// Skip a new snapshot if one was written within this window (burst-friendly).
pub const AGENT_BACKUP_COALESCE_SECS: u64 = 60;

/// Max CLI/MCP mutations allowed in [`AGENT_WRITE_WINDOW_SECS`].
pub const AGENT_WRITE_CAP: usize = 30;
/// Rolling window for [`AGENT_WRITE_CAP`].
pub const AGENT_WRITE_WINDOW_SECS: i64 = 60;
const AGENT_WRITE_TIMES_KEY: &str = "agent_write_times";

/// Charge `n` CLI/MCP mutation slots, or refuse when the rolling cap cannot fit them.
/// GUI writes do not call this. In-memory databases still count, so tests can cover the cap.
/// `n == 0` is a no-op.
pub fn reserve_agent_writes(db: &Db, n: usize) -> Result<(), String> {
    reserve_agent_writes_at(db, n, Utc::now().timestamp_millis())
}

#[cfg(test)]
fn reserve_agent_write_at(db: &Db, now_ms: i64) -> Result<(), String> {
    reserve_agent_writes_at(db, 1, now_ms)
}

fn reserve_agent_writes_at(db: &Db, n: usize, now_ms: i64) -> Result<(), String> {
    if n == 0 {
        return Ok(());
    }
    let cutoff = now_ms - AGENT_WRITE_WINDOW_SECS * 1000;
    db.conn.execute_batch("BEGIN IMMEDIATE").map_err(format_db_error)?;
    let result = (|| {
        let raw = db.app_setting(AGENT_WRITE_TIMES_KEY).map_err(format_db_error)?;
        let mut times: Vec<i64> = raw.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
        times.retain(|t| *t > cutoff);
        if times.len() + n > AGENT_WRITE_CAP {
            return Err(format!("agent write rate limit: {AGENT_WRITE_CAP} writes per {AGENT_WRITE_WINDOW_SECS}s"));
        }
        times.extend(std::iter::repeat_n(now_ms, n));
        let json = serde_json::to_string(&times).map_err(|e| e.to_string())?;
        db.set_app_setting(AGENT_WRITE_TIMES_KEY, &json).map_err(format_db_error)?;
        Ok(())
    })();
    match result {
        Ok(()) => db.conn.execute_batch("COMMIT").map_err(format_db_error),
        Err(e) => {
            let _ = db.conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

/// Snapshot before a CLI/MCP mutation into `{data_dir}/backups/`, coalescing bursts and pruning.
/// In-memory databases are skipped.
pub fn backup_before_agent_write(conn: &Connection) -> Result<(), String> {
    let Some(db_path) = conn.path().filter(|p| !p.is_empty()) else { return Ok(()) };
    let _ = db_path; // path existence implies on-disk; destination is under data_dir
    let dir = data_dir()?.join("backups");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create backups folder: {e}"))?;
    restrict_private_dir(&dir);

    if agent_backup_recent(&dir, AGENT_BACKUP_COALESCE_SECS) {
        return Ok(());
    }

    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S-%3f");
    for n in 0..100u32 {
        // Prefix `agent-` so coalesce/prune ignore import or other snapshots in the same folder.
        let name = if n == 0 { format!("agent-{stamp}.db") } else { format!("agent-{stamp}-{n}.db") };
        let backup = dir.join(&name);
        if backup.exists() {
            continue;
        }
        let dest = backup.to_string_lossy();
        conn.execute("VACUUM INTO ?1", [dest.as_ref()])
            .map_err(|e| format!("Could not back up database before write: {e}"))?;
        restrict_private_file(&backup);
        prune_agent_backups(&dir, AGENT_BACKUP_KEEP)?;
        return Ok(());
    }
    Err("Could not back up database before write: too many backups in the same instant".into())
}

fn is_agent_backup_name(path: &Path) -> bool {
    path.file_name().and_then(|s| s.to_str()).is_some_and(|n| n.starts_with("agent-") && n.ends_with(".db"))
}

fn agent_backup_recent(dir: &Path, within_secs: u64) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else { return false };
    let Ok(now) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) else {
        return false;
    };
    let cutoff = now.as_secs().saturating_sub(within_secs);
    for e in rd.flatten() {
        let path = e.path();
        if !is_agent_backup_name(&path) {
            continue;
        }
        let Ok(meta) = e.metadata() else { continue };
        let Ok(modified) = meta.modified() else { continue };
        let Ok(m) = modified.duration_since(std::time::UNIX_EPOCH) else { continue };
        if m.as_secs() >= cutoff {
            return true;
        }
    }
    false
}

fn prune_agent_backups(dir: &Path, keep: usize) -> Result<(), String> {
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if !is_agent_backup_name(&path) {
                return None;
            }
            let modified = e.metadata().ok()?.modified().ok()?;
            Some((modified, path))
        })
        .collect();
    if files.len() <= keep {
        return Ok(());
    }
    files.sort_by_key(|a| a.0); // oldest first
    let drop_n = files.len() - keep;
    for (_, path) in files.into_iter().take(drop_n) {
        let _ = std::fs::remove_file(path);
    }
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
/// `VECTOR_DATA_DIR` overrides all of these (database, backups and, off Windows, the single-instance
/// lock file; on Windows the session mutex name gets a hash of the folder, so a sandbox can run next
/// to a normal Vector). bench/scale.ps1 uses it to run against throwaway data.
/// Resolve the data folder path without creating it (safe for `--handoff` read-only).
pub fn data_dir_path() -> Result<PathBuf, String> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(d) = env("VECTOR_DATA_DIR") {
        return Ok(d);
    }
    if cfg!(windows) {
        Ok(env("APPDATA").ok_or("APPDATA is not set")?.join("Vector"))
    } else {
        let home = env("HOME").ok_or("HOME is not set")?;
        if cfg!(target_os = "macos") {
            Ok(home.join("Library/Application Support/Vector"))
        } else {
            Ok(env("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share")).join("vector"))
        }
    }
}

/// Data folder, creating it if needed (GUI / import / notify).
pub fn data_dir() -> Result<PathBuf, String> {
    let dir = data_dir_path()?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    restrict_private_dir(&dir);
    restrict_existing_private_files(&dir);
    Ok(dir)
}

/// Owner-only directory on Unix (`0700`). No-op on Windows.
pub fn restrict_private_dir(path: &Path) {
    restrict_mode(path, 0o700);
}

/// Owner-only file on Unix (`0600`). No-op on Windows.
pub fn restrict_private_file(path: &Path) {
    restrict_mode(path, 0o600);
}

fn restrict_mode(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
}

fn restrict_db_sidecars(path: &Path) {
    restrict_private_file(path);
    restrict_private_file(&PathBuf::from(format!("{}-wal", path.display())));
    restrict_private_file(&PathBuf::from(format!("{}-shm", path.display())));
}

fn restrict_existing_private_files(dir: &Path) {
    for name in ["vector.db", "vector.db-wal", "vector.db-shm", "vector.events", "crash.log", "sessions.log"] {
        let path = dir.join(name);
        if path.exists() {
            restrict_private_file(&path);
        }
    }
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("vector.db.bak-") || name == "vector.db.pre-v8" {
                restrict_private_file(&e.path());
            }
        }
    }
    let backups = dir.join("backups");
    if backups.is_dir() {
        restrict_private_dir(&backups);
        if let Ok(rd) = std::fs::read_dir(&backups) {
            for e in rd.flatten() {
                restrict_private_file(&e.path());
            }
        }
    }
}

/// Read a UTF-8 file only when it is at most `max` bytes.
pub fn read_text_capped(path: &Path, max: u64) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if meta.len() > max {
        return Err(format!("{} is larger than {max} bytes", path.display()));
    }
    std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// Whether HKCU protocol/AUMID registration and Task Scheduler wakes are allowed.
/// Off when `VECTOR_DATA_DIR` is set (sandbox / bench) so throwaway runs cannot retarget the real exe.
pub fn global_integration_enabled() -> bool {
    global_integration_enabled_from(std::env::var_os("VECTOR_DATA_DIR").as_deref())
}

/// Pure form of [`global_integration_enabled`] for tests.
pub fn global_integration_enabled_from(data_dir: Option<&std::ffi::OsStr>) -> bool {
    data_dir.filter(|v| !v.is_empty()).is_none()
}

/// Columns shared by `list_tasks` / `list_cache_tasks` (includes step counts).
const TASK_SELECT: &str = "SELECT id,goal_id,milestone_id,title,due_date,priority,tags,done_at,
                    recurrence_id,occurrence_date,detached,snooze_until,
                    notes,due_time,remind_at,remind_offset_min,
                    (SELECT COUNT(*) FROM task_steps s WHERE s.task_id=tasks.id),
                    (SELECT COUNT(*) FROM task_steps s WHERE s.task_id=tasks.id AND s.done_at IS NOT NULL),
                    ext_source,ext_id,source FROM tasks";

/// Open tasks plus those completed in [?1, ?2). Shared by `list_cache_tasks` and the query-plan test.
const CACHE_TASKS_SQL: &str = "SELECT id,goal_id,milestone_id,title,due_date,priority,tags,done_at,
                    recurrence_id,occurrence_date,detached,snooze_until,
                    notes,due_time,remind_at,remind_offset_min,
                    (SELECT COUNT(*) FROM task_steps s WHERE s.task_id=tasks.id),
                    (SELECT COUNT(*) FROM task_steps s WHERE s.task_id=tasks.id AND s.done_at IS NOT NULL),
                    ext_source,ext_id,source FROM tasks
             WHERE done_at IS NULL OR (done_at >= ?1 AND done_at < ?2)
             ORDER BY done_at IS NOT NULL, due_date IS NULL, due_date,
             due_time IS NULL, due_time,
             CASE priority WHEN 'high' THEN 0 WHEN 'medium' THEN 1 ELSE 2 END, id";

const RECURRENCE_SELECT: &str = "SELECT id,title,goal_id,priority,tags,rule_json,start_date,end_date,lead_days,
                        missed_policy,paused,last_generated_through,notes,due_time,remind_offset_min
                 FROM recurrences";

impl Db {
    /// `vector.db` inside the data folder (does not create the folder).
    pub fn default_path() -> Result<PathBuf, String> {
        Ok(data_dir_path()?.join("vector.db"))
    }

    /// Opens the database in the per-user data folder (creates the folder; GUI busy timeout).
    pub fn open_default() -> Result<Db, String> {
        let _ = data_dir()?;
        Self::open(&Self::default_path()?).map_err(|e| e.to_string())
    }

    /// Like [`open_default`] but with the longer CLI busy timeout (`--import`, `--notify`, …).
    pub fn open_default_cli() -> Result<Db, String> {
        let _ = data_dir()?;
        Self::open_cli(&Self::default_path()?).map_err(|e| e.to_string())
    }

    /// Read-only open of the default DB for `--handoff` (no create, no migrate).
    pub fn open_default_readonly() -> Result<Db, String> {
        Self::open_readonly(&Self::default_path()?)
    }

    pub fn open(path: &Path) -> rusqlite::Result<Db> {
        Self::init(Connection::open(path)?, BUSY_MS_GUI)
    }

    pub fn open_cli(path: &Path) -> rusqlite::Result<Db> {
        Self::init(Connection::open(path)?, BUSY_MS_CLI)
    }

    pub fn open_in_memory() -> rusqlite::Result<Db> {
        Self::init(Connection::open_in_memory()?, BUSY_MS_GUI)
    }

    /// Open an existing database for reads only. Does not create files or run migrations.
    /// Fails if the path is missing or `user_version` is not exactly [`LATEST_VERSION`].
    pub fn open_readonly(path: &Path) -> Result<Db, String> {
        if !path.exists() {
            return Err(format!(
                "database not found at {} — open Vector once to create it, or check VECTOR_DATA_DIR",
                path.display()
            ));
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY;
        let conn = Connection::open_with_flags(path, flags).map_err(|e| e.to_string())?;
        conn.busy_timeout(std::time::Duration::from_millis(BUSY_MS_CLI)).map_err(|e| e.to_string())?;
        let _ = conn.execute_batch("PRAGMA foreign_keys=ON;");
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        // First read can create -wal/-shm; tighten those and any existing events/backups even if
        // this build then refuses the schema.
        if let Some(parent) = path.parent() {
            restrict_private_dir(parent);
            restrict_existing_private_files(parent);
        }
        restrict_db_sidecars(path);
        if version < LATEST_VERSION {
            return Err(format!(
                "database schema v{version} is too old (need v{LATEST_VERSION}); open the Vector app once to migrate"
            ));
        }
        if version > LATEST_VERSION {
            return Err(format!(
                "database schema v{version} is newer than this build (understands up to v{LATEST_VERSION})"
            ));
        }
        Ok(Db { conn })
    }

    fn init(conn: Connection, busy_ms: u64) -> rusqlite::Result<Db> {
        // Wait briefly on SQLITE_BUSY instead of failing when the GUI and `--notify` overlap.
        conn.busy_timeout(std::time::Duration::from_millis(busy_ms))?;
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
        if version < 5 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V5} PRAGMA user_version=5; COMMIT;"))?;
        }
        if version < 6 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V6} PRAGMA user_version=6; COMMIT;"))?;
        }
        if version < 7 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V7} PRAGMA user_version=7; COMMIT;"))?;
        }
        if version < 8 {
            // Rebuild needs foreign_keys OFF before BEGIN (no-op inside a transaction).
            // BEGIN IMMEDIATE so two Vector processes cannot both rebuild on first launch.
            backup_pre_v8(&conn)?;
            conn.execute_batch("PRAGMA foreign_keys=OFF;")?;
            conn.execute_batch("BEGIN IMMEDIATE;")?;
            if let Err(e) = conn.execute_batch(&format!("{SCHEMA_V8} PRAGMA user_version=8;")) {
                let _ = conn.execute_batch("ROLLBACK;");
                let _ = conn.execute_batch("PRAGMA foreign_keys=ON;");
                return Err(e);
            }
            let bad: i64 = match conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)) {
                Ok(n) => n,
                Err(e) => {
                    let _ = conn.execute_batch("ROLLBACK;");
                    let _ = conn.execute_batch("PRAGMA foreign_keys=ON;");
                    return Err(e);
                }
            };
            if bad > 0 {
                let _ = conn.execute_batch("ROLLBACK;");
                let _ = conn.execute_batch("PRAGMA foreign_keys=ON;");
                return Err(rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT),
                    Some(format!("v8 migration left {bad} foreign key violation(s)")),
                ));
            }
            conn.execute_batch("COMMIT;")?;
            conn.execute_batch("PRAGMA foreign_keys=ON;")?;
        }
        if version < 9 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V9} PRAGMA user_version=9; COMMIT;"))?;
        }
        if version < 10 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V10} PRAGMA user_version=10; COMMIT;"))?;
        }
        if version < 11 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V11} PRAGMA user_version=11; COMMIT;"))?;
        }
        if version < 12 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V12} PRAGMA user_version=12; COMMIT;"))?;
        }
        if version < 13 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V13} PRAGMA user_version=13; COMMIT;"))?;
        }
        if version < 14 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V14} PRAGMA user_version=14; COMMIT;"))?;
        }
        if version < 15 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V15} PRAGMA user_version=15; COMMIT;"))?;
        }
        if version < 16 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V16} PRAGMA user_version=16; COMMIT;"))?;
        }
        if version < 17 {
            let has_token: i64 = conn.query_row(
                "SELECT COUNT(*) FROM pragma_table_info('notification_log') WHERE name='token'",
                [],
                |r| r.get(0),
            )?;
            if has_token == 0 {
                conn.execute_batch(&format!("BEGIN; {SCHEMA_V17} PRAGMA user_version=17; COMMIT;"))?;
            } else {
                conn.execute_batch("PRAGMA user_version=17;")?;
            }
        }
        if version < 18 {
            let has_snooze: i64 = conn.query_row(
                "SELECT COUNT(*) FROM pragma_table_info('notification_log') WHERE name='snooze_token'",
                [],
                |r| r.get(0),
            )?;
            if has_snooze == 0 {
                conn.execute_batch(&format!("BEGIN; {SCHEMA_V18} PRAGMA user_version=18; COMMIT;"))?;
            } else {
                conn.execute_batch("PRAGMA user_version=18;")?;
            }
        }
        if let Some(path) = conn.path().filter(|p| !p.is_empty()) {
            restrict_db_sidecars(Path::new(path));
        }
        Ok(Db { conn })
    }

    // ---------- App settings ----------

    /// Read a generic app setting by key (`None` if missing).
    pub fn app_setting(&self, key: &str) -> rusqlite::Result<Option<String>> {
        self.conn.query_row("SELECT value FROM app_settings WHERE key=?1", [key], |r| r.get(0)).optional()
    }

    /// Insert or replace a generic app setting.
    pub fn set_app_setting(&self, key: &str, value: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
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
            "SELECT id,metric_id,date,value,note,source FROM metric_entries
             WHERE metric_id=?1 ORDER BY date, id",
        )?;
        let rows = st.query_map([metric_id], |r| {
            let source: String = r.get(5)?;
            Ok(MetricEntry {
                id: r.get(0)?,
                metric_id: r.get(1)?,
                date: r.get(2)?,
                value: r.get(3)?,
                note: r.get(4)?,
                source: WriteSource::parse(&source),
            })
        })?;
        rows.collect()
    }

    pub fn add_entry(
        &self,
        metric_id: i64,
        date: NaiveDate,
        value: f64,
        note: Option<&str>,
        source: WriteSource,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO metric_entries (metric_id,date,value,note,source) VALUES (?1,?2,?3,?4,?5)",
            params![metric_id, date.to_string(), value, note, source.as_str()],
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
            self.conn.execute(
                "INSERT INTO habit_logs (habit_id,date,source) VALUES (?1,?2,?3)",
                params![habit_id, d, WriteSource::User.as_str()],
            )?;
            Ok(true)
        }
    }

    /// Ensures a habit is logged for `date` (idempotent). Returns `true` if a new row was inserted.
    /// `note` is stored only on insert; use [`Db::set_habit_log_note`] to update an existing row.
    pub fn ensure_habit_logged(
        &self,
        habit_id: i64,
        date: NaiveDate,
        source: WriteSource,
        note: Option<&str>,
    ) -> rusqlite::Result<bool> {
        if self.habit_logged(habit_id, date)? {
            return Ok(false);
        }
        let note = cap_status_note(note);
        self.conn.execute(
            "INSERT INTO habit_logs (habit_id,date,source,note) VALUES (?1,?2,?3,?4)",
            params![habit_id, date.to_string(), source.as_str(), note],
        )?;
        Ok(true)
    }

    /// Status note on a habit check-in, if the row exists and the note is non-empty.
    pub fn habit_log_note(&self, habit_id: i64, date: NaiveDate) -> rusqlite::Result<Option<String>> {
        let note: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT note FROM habit_logs WHERE habit_id=?1 AND date=?2",
                params![habit_id, date.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(note.flatten().filter(|s| !s.trim().is_empty()))
    }

    /// Overwrite the status note on an existing habit check-in.
    pub fn set_habit_log_note(&self, habit_id: i64, date: NaiveDate, note: &str) -> rusqlite::Result<()> {
        let note = cap_status_note(Some(note));
        self.conn.execute(
            "UPDATE habit_logs SET note=?1 WHERE habit_id=?2 AND date=?3",
            params![note, habit_id, date.to_string()],
        )?;
        Ok(())
    }

    /// Agent check-in note on a task, if present.
    pub fn task_agent_note(&self, id: i64) -> rusqlite::Result<Option<String>> {
        let note: Option<Option<String>> =
            self.conn.query_row("SELECT agent_note FROM tasks WHERE id=?1", [id], |r| r.get(0)).optional()?;
        Ok(note.flatten().filter(|s| !s.trim().is_empty()))
    }

    /// Store the agent status note written when completing a task.
    pub fn set_task_agent_note(&self, id: i64, note: &str) -> rusqlite::Result<()> {
        let note = cap_status_note(Some(note));
        self.conn.execute("UPDATE tasks SET agent_note=?1 WHERE id=?2", params![note, id])?;
        Ok(())
    }

    /// `true` if a goal with this id exists.
    pub fn goal_exists(&self, id: i64) -> rusqlite::Result<bool> {
        self.conn.query_row("SELECT 1 FROM goals WHERE id=?1", [id], |_| Ok(())).optional().map(|o| o.is_some())
    }

    /// `true` if a habit with this id exists.
    pub fn habit_exists(&self, id: i64) -> rusqlite::Result<bool> {
        self.conn.query_row("SELECT 1 FROM habits WHERE id=?1", [id], |_| Ok(())).optional().map(|o| o.is_some())
    }

    /// `true` if a metric with this id exists.
    pub fn metric_exists(&self, id: i64) -> rusqlite::Result<bool> {
        self.conn.query_row("SELECT 1 FROM metrics WHERE id=?1", [id], |_| Ok(())).optional().map(|o| o.is_some())
    }

    /// Title and done_at for a task, if present.
    pub fn task_row(&self, id: i64) -> rusqlite::Result<Option<(String, Option<String>)>> {
        self.conn
            .query_row("SELECT title, done_at FROM tasks WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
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
            snooze_until: r.get(11)?,
            notes: r.get(12)?,
            due_time: r.get(13)?,
            remind_at: r.get(14)?,
            remind_offset_min: r.get(15)?,
            step_total: r.get(16)?,
            step_done: r.get(17)?,
            ext_source: r.get(18)?,
            ext_id: r.get(19)?,
            source: WriteSource::parse(&r.get::<_, String>(20)?),
        })
    }

    fn map_recurrence(r: &rusqlite::Row) -> rusqlite::Result<Recurrence> {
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
            notes: r.get(12)?,
            due_time: r.get(13)?,
            remind_offset_min: r.get(14)?,
        })
    }

    /// Open tasks first (soonest due, then high priority), then done tasks if requested.
    pub fn list_tasks(&self, include_done: bool) -> rusqlite::Result<Vec<Task>> {
        let sql = format!(
            "{TASK_SELECT}
             {} ORDER BY done_at IS NOT NULL, due_date IS NULL, due_date,
             due_time IS NULL, due_time,
             CASE priority WHEN 'high' THEN 0 WHEN 'medium' THEN 1 ELSE 2 END, id",
            if include_done { "" } else { "WHERE done_at IS NULL" }
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([], Self::map_task)?;
        rows.collect()
    }

    /// Open tasks plus those completed on `today`. Filters in SQL so history size does not
    /// dominate `Cache::load` (uses `idx_tasks_open` on `done_at`).
    pub fn list_cache_tasks(&self, today: NaiveDate) -> rusqlite::Result<Vec<Task>> {
        let start = today.to_string();
        let end = (today + Duration::days(1)).to_string();
        let mut st = self.conn.prepare(CACHE_TASKS_SQL)?;
        let rows = st.query_map(params![start, end], Self::map_task)?;
        rows.collect()
    }

    pub fn add_task(&self, t: &NewTask) -> rusqlite::Result<i64> {
        let priority = if t.priority.is_empty() { "medium" } else { t.priority.as_str() };
        self.conn.execute(
            "INSERT INTO tasks (goal_id,milestone_id,title,due_date,priority,tags,notes,due_time,remind_at,remind_offset_min,source)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![
                t.goal_id,
                t.milestone_id,
                t.title,
                t.due_date,
                priority,
                t.tags,
                t.notes,
                t.due_time,
                t.remind_at,
                t.remind_offset_min,
                t.source.as_str(),
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// `now` is stored as `done_at` (e.g. an ISO timestamp); pass `None` to reopen.
    /// Completing an after-completion series instance schedules the next due from the done date.
    /// Completing an already-done task is a no-op (does not re-stamp `done_at`).
    pub fn set_task_done(&self, id: i64, now: Option<&str>) -> rusqlite::Result<()> {
        let link: Option<(i64, Option<String>)> = self
            .conn
            .query_row("SELECT recurrence_id, occurrence_date FROM tasks WHERE id=?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?
            .and_then(|(rid, occ): (Option<i64>, Option<String>)| rid.map(|id| (id, occ)));
        let Some(now) = now else {
            self.conn.execute("UPDATE tasks SET done_at=NULL, snooze_until=NULL, remind_at=NULL WHERE id=?1", [id])?;
            return Ok(());
        };
        // Stale toast Done: leave the original done_at alone.
        let n = self.conn.execute(
            "UPDATE tasks SET done_at=?1, snooze_until=NULL, remind_at=NULL WHERE id=?2 AND done_at IS NULL",
            params![now, id],
        )?;
        if n == 0 {
            return Ok(());
        }
        if let Some((rid, _)) = link {
            if let Some(series) = self.get_recurrence(rid)? {
                if let Ok(rule) = serde_json::from_str::<crate::recur::Rule>(&series.rule_json) {
                    if rule.anchor == crate::recur::Anchor::AfterCompletion {
                        let done_day = now.get(..10).and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
                        if let Some(completed_on) = done_day {
                            if let Some(next) = crate::recur::next_after_completion(&rule, completed_on) {
                                let key = next.to_string();
                                self.insert_occurrence_from_series(&series, rid, &key)?;
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub fn set_task_due(&self, id: i64, due: Option<NaiveDate>) -> rusqlite::Result<()> {
        if due.is_none() {
            // Match Quick Add: clearing due also clears any remind (absolute or offset).
            self.conn.execute(
                "UPDATE tasks SET due_date=NULL, due_time=NULL, remind_at=NULL, remind_offset_min=NULL WHERE id=?1",
                [id],
            )?;
            return Ok(());
        }
        let new_due = due.unwrap();
        let prev: Option<(Option<String>, Option<String>, Option<i64>)> = self
            .conn
            .query_row("SELECT due_date, remind_at, remind_offset_min FROM tasks WHERE id=?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;
        self.conn.execute("UPDATE tasks SET due_date=?1 WHERE id=?2", params![new_due.to_string(), id])?;
        let Some((old_due, old_remind, offset)) = prev else {
            return Ok(());
        };
        if offset.is_some() {
            return self.recompute_reminder(id);
        }
        // Absolute / imported remind: shift by day delta; never wipe.
        let Some(old_at) = old_remind else {
            return Ok(());
        };
        let Some(old_due) = old_due.as_deref().and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()) else {
            return Ok(());
        };
        let Ok(old_dt) = NaiveDateTime::parse_from_str(&old_at, "%Y-%m-%dT%H:%M:%S") else {
            return Ok(());
        };
        let shifted = (old_dt + Duration::days((new_due - old_due).num_days())).format("%Y-%m-%dT%H:%M:%S").to_string();
        self.conn.execute("UPDATE tasks SET remind_at=?1 WHERE id=?2", params![shifted, id])?;
        Ok(())
    }

    pub fn set_task_notes(&self, id: i64, notes: &str) -> rusqlite::Result<()> {
        let notes = truncate_utf8(notes, 20_000);
        self.conn.execute("UPDATE tasks SET notes=?1 WHERE id=?2", params![notes, id])?;
        Ok(())
    }

    pub fn get_task_notes(&self, id: i64) -> rusqlite::Result<Option<String>> {
        self.conn.query_row("SELECT notes FROM tasks WHERE id=?1", [id], |r| r.get(0)).optional()
    }

    pub fn task_title(&self, id: i64) -> rusqlite::Result<Option<String>> {
        self.conn.query_row("SELECT title FROM tasks WHERE id=?1", [id], |r| r.get(0)).optional()
    }

    pub fn task_ids_with_title(&self, title: &str) -> rusqlite::Result<Vec<i64>> {
        let mut stmt = self.conn.prepare("SELECT id FROM tasks WHERE title=?1")?;
        let rows = stmt.query_map([title], |r| r.get(0))?;
        rows.collect()
    }

    pub fn delete_task(&self, id: i64) -> rusqlite::Result<()> {
        // Skip even when detached — otherwise regenerate recreates the freed unique slot.
        let link: Option<(i64, String)> = self
            .conn
            .query_row(
                "SELECT recurrence_id, occurrence_date FROM tasks
                 WHERE id=?1 AND recurrence_id IS NOT NULL AND occurrence_date IS NOT NULL",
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

    /// Re-inserts a previously deleted task and its checklist steps (for Undo).
    pub fn restore_task(&self, task: &Task, steps: &[TaskStep]) -> rusqlite::Result<i64> {
        if let (Some(rid), Some(date)) = (task.recurrence_id, task.occurrence_date.as_deref()) {
            self.conn.execute(
                "DELETE FROM recurrence_exceptions WHERE recurrence_id=?1 AND date=?2 AND kind='skip'",
                params![rid, date],
            )?;
        }
        let priority = if task.priority.is_empty() { "medium" } else { task.priority.as_str() };
        self.conn.execute(
            "INSERT INTO tasks (
                goal_id, milestone_id, title, due_date, priority, tags, done_at,
                recurrence_id, occurrence_date, detached, snooze_until,
                notes, due_time, remind_at, remind_offset_min, ext_source, ext_id, source
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
            params![
                task.goal_id,
                task.milestone_id,
                task.title,
                task.due_date,
                priority,
                task.tags,
                task.done_at,
                task.recurrence_id,
                task.occurrence_date,
                task.detached as i64,
                task.snooze_until,
                task.notes,
                task.due_time,
                task.remind_at,
                task.remind_offset_min,
                task.ext_source,
                task.ext_id,
                task.source.as_str(),
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        for (i, step) in steps.iter().enumerate() {
            self.conn.execute(
                "INSERT INTO task_steps (task_id, title, done_at, position) VALUES (?1,?2,?3,?4)",
                params![id, step.title, step.done_at, i as i64],
            )?;
        }
        Ok(id)
    }

    /// Replaces the editable fields of a task (done state is untouched).
    /// Editing a generated occurrence marks it detached so the series no longer owns it.
    pub fn update_task(&self, id: i64, t: &NewTask) -> rusqlite::Result<()> {
        let priority = if t.priority.is_empty() { "medium" } else { t.priority.as_str() };
        self.conn.execute(
            "UPDATE tasks SET goal_id=?1, title=?2, due_date=?3, priority=?4, tags=?5,
                 notes=?6, due_time=?7, remind_at=?8, remind_offset_min=?9,
                 detached=CASE WHEN recurrence_id IS NOT NULL THEN 1 ELSE detached END
             WHERE id=?10",
            params![
                t.goal_id,
                t.title,
                t.due_date,
                priority,
                t.tags,
                t.notes,
                t.due_time,
                t.remind_at,
                t.remind_offset_min,
                id
            ],
        )?;
        Ok(())
    }

    /// Insert a generated occurrence, copying series notes/time/offset and checklist template.
    fn insert_occurrence_from_series(&self, series: &Recurrence, rid: i64, key: &str) -> rusqlite::Result<()> {
        let remind_at = Self::compute_remind_at(key, series.due_time.as_deref(), series.remind_offset_min);
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO tasks
             (goal_id,title,due_date,priority,tags,notes,due_time,remind_at,remind_offset_min,
              recurrence_id,occurrence_date,detached)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,0)",
            params![
                series.goal_id,
                series.title,
                key,
                series.priority,
                series.tags,
                series.notes,
                series.due_time,
                remind_at,
                series.remind_offset_min,
                rid,
                key
            ],
        )?;
        if n == 1 {
            let task_id = self.conn.last_insert_rowid();
            self.copy_recurrence_steps_to_task(rid, task_id)?;
        }
        Ok(())
    }

    fn compute_remind_at(due_date: &str, due_time: Option<&str>, offset_min: Option<i64>) -> Option<String> {
        let offset = offset_min?;
        let date = NaiveDate::parse_from_str(due_date, "%Y-%m-%d").ok()?;
        let time = match due_time {
            Some(t) => chrono::NaiveTime::parse_from_str(t, "%H:%M").ok()?,
            None => chrono::NaiveTime::from_hms_opt(9, 0, 0)?,
        };
        let due_dt = date.and_time(time);
        let remind = due_dt - Duration::minutes(offset);
        Some(remind.format("%Y-%m-%dT%H:%M:%S").to_string())
    }

    /// Recompute `remind_at` from due date/time when an offset is set.
    pub fn recompute_reminder(&self, id: i64) -> rusqlite::Result<()> {
        let row: Option<(Option<String>, Option<String>, Option<i64>)> = self
            .conn
            .query_row("SELECT due_date, due_time, remind_offset_min FROM tasks WHERE id=?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;
        let Some((due_date, due_time, offset)) = row else { return Ok(()) };
        let remind = due_date.as_deref().and_then(|d| Self::compute_remind_at(d, due_time.as_deref(), offset));
        self.conn.execute("UPDATE tasks SET remind_at=?1 WHERE id=?2", params![remind, id])?;
        Ok(())
    }

    pub fn claim_reminder(&self, task_id: i64, remind_at: &str, now: &str) -> rusqlite::Result<bool> {
        let token = new_toast_token(&self.conn)?;
        let snooze_token = new_toast_token(&self.conn)?;
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO notification_log (kind, subject_id, fire_at, shown_at, action, ref, token, snooze_token)
             VALUES ('reminder', ?1, ?2, ?2, 'shown', ?3, ?4, ?5)",
            params![task_id, now, remind_at, token, snooze_token],
        )?;
        Ok(n == 1)
    }

    /// Done and snooze tokens stored on the latest shown reminder claim for this task.
    pub fn reminder_action_tokens(&self, task_id: i64, remind_at: &str) -> rusqlite::Result<Option<(String, String)>> {
        self.conn
            .query_row(
                "SELECT token, snooze_token FROM notification_log
                 WHERE kind='reminder' AND subject_id=?1 AND ref=?2 AND action='shown'",
                params![task_id, remind_at],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()
            .map(|row| match row {
                Some((Some(done), Some(snooze))) => Some((done, snooze)),
                _ => None,
            })
    }

    pub fn release_reminder_claim(&self, task_id: i64, remind_at: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "DELETE FROM notification_log WHERE kind='reminder' AND subject_id=?1 AND ref=?2 AND action='shown'",
            params![task_id, remind_at],
        )?;
        Ok(())
    }

    pub fn next_pending_remind_at(&self, after: &str) -> rusqlite::Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT remind_at FROM tasks
                 WHERE remind_at IS NOT NULL AND done_at IS NULL AND remind_at > ?1
                 ORDER BY remind_at LIMIT 1",
                [after],
                |r| r.get(0),
            )
            .optional()
    }

    pub fn list_due_reminders(&self, now: &str) -> rusqlite::Result<Vec<crate::notify::DueReminder>> {
        let mut st = self.conn.prepare(
            "SELECT id, remind_at, title, due_time,
                    (SELECT COUNT(*) FROM task_steps s WHERE s.task_id=tasks.id AND s.done_at IS NOT NULL),
                    (SELECT COUNT(*) FROM task_steps s WHERE s.task_id=tasks.id)
             FROM tasks
             WHERE remind_at IS NOT NULL AND done_at IS NULL AND remind_at <= ?1
               AND NOT EXISTS (
                   SELECT 1 FROM notification_log
                    WHERE kind = 'reminder' AND action = 'shown'
                      AND subject_id = tasks.id AND ref = tasks.remind_at
               )
             ORDER BY remind_at",
        )?;
        let rows = st.query_map([now], |r| {
            Ok(crate::notify::DueReminder {
                id: r.get(0)?,
                remind_at: r.get(1)?,
                title: r.get(2)?,
                due_time: r.get(3)?,
                step_done: r.get(4)?,
                step_total: r.get(5)?,
            })
        })?;
        rows.collect()
    }

    pub fn set_task_remind_at(&self, id: i64, remind_at: Option<&str>) -> rusqlite::Result<()> {
        self.conn
            .execute("UPDATE tasks SET remind_at=?1, remind_offset_min=NULL WHERE id=?2", params![remind_at, id])?;
        Ok(())
    }

    // ---------- Steps ----------

    pub fn list_task_steps(&self, task_id: i64) -> rusqlite::Result<Vec<TaskStep>> {
        let mut st = self.conn.prepare(
            "SELECT id, task_id, title, position, done_at FROM task_steps
             WHERE task_id=?1 ORDER BY position, id",
        )?;
        let rows = st.query_map([task_id], |r| {
            Ok(TaskStep {
                id: r.get(0)?,
                task_id: r.get(1)?,
                title: r.get(2)?,
                position: r.get(3)?,
                done_at: r.get(4)?,
            })
        })?;
        rows.collect()
    }

    pub fn add_task_step(&self, task_id: i64, title: &str) -> rusqlite::Result<i64> {
        let title = title.trim();
        if title.is_empty() {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT),
                Some("Add a title".into()),
            ));
        }
        let n: i64 =
            self.conn.query_row("SELECT COUNT(*) FROM task_steps WHERE task_id=?1", [task_id], |r| r.get(0))?;
        if n as usize >= MAX_TASK_STEPS {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT),
                Some(format!("At most {MAX_TASK_STEPS} steps")),
            ));
        }
        let pos: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(position), -1) + 1 FROM task_steps WHERE task_id=?1",
            [task_id],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO task_steps (task_id, title, position) VALUES (?1, ?2, ?3)",
            params![task_id, title, pos],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn set_task_step_done(&self, step_id: i64, now: Option<&str>) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE task_steps SET done_at=?1 WHERE id=?2", params![now, step_id])?;
        Ok(())
    }

    pub fn delete_task_step(&self, step_id: i64) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM task_steps WHERE id=?1", [step_id])?;
        Ok(())
    }

    #[allow(dead_code)] // Details UI reorder lands with Alt+Up/Down later
    pub fn reorder_task_steps(&self, task_id: i64, ordered_ids: &[i64]) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for (i, id) in ordered_ids.iter().enumerate() {
            tx.execute("UPDATE task_steps SET position=?1 WHERE id=?2 AND task_id=?3", params![i as i64, id, task_id])?;
        }
        tx.commit()
    }

    fn copy_recurrence_steps_to_task(&self, recurrence_id: i64, task_id: i64) -> rusqlite::Result<()> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM recurrence_steps WHERE recurrence_id=?1",
            [recurrence_id],
            |r| r.get(0),
        )?;
        if n as usize > MAX_TASK_STEPS {
            warn_legacy_over_cap_series_once(recurrence_id, n);
        }
        self.conn.execute(
            "INSERT INTO task_steps (task_id, title, position)
             SELECT ?1, title, position FROM recurrence_steps
             WHERE recurrence_id=?2 ORDER BY position, id
             LIMIT ?3",
            params![task_id, recurrence_id, MAX_TASK_STEPS as i64],
        )?;
        Ok(())
    }

    /// Replace the series checklist template. Refuses more than [`MAX_TASK_STEPS`] nonempty titles
    /// (same rule as [`Self::add_task_step`]). PR5 series UI should call this and surface the error
    /// via [`format_db_error`] / `App::error` — there is no dialog path yet.
    #[allow(dead_code)] // Series template editor lands with PR5 UI
    pub fn replace_recurrence_steps(&self, recurrence_id: i64, titles: &[&str]) -> rusqlite::Result<()> {
        let nonempty = titles.iter().filter(|t| !t.trim().is_empty()).count();
        if nonempty > MAX_TASK_STEPS {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT),
                Some(format!("At most {MAX_TASK_STEPS} steps")),
            ));
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM recurrence_steps WHERE recurrence_id=?1", [recurrence_id])?;
        let mut pos = 0i64;
        for title in titles {
            let title = title.trim();
            if title.is_empty() {
                continue;
            }
            tx.execute(
                "INSERT INTO recurrence_steps (recurrence_id, title, position) VALUES (?1, ?2, ?3)",
                params![recurrence_id, title, pos],
            )?;
            pos += 1;
        }
        tx.commit()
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
            "INSERT INTO recurrences (title,goal_id,priority,tags,rule_json,start_date,lead_days,missed_policy)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                title,
                goal_id,
                priority,
                tags,
                rule_json,
                start_date.to_string(),
                lead_days,
                crate::recur::MissedPolicy::RollForward.as_str()
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn get_recurrence(&self, id: i64) -> rusqlite::Result<Option<Recurrence>> {
        self.conn.query_row(&format!("{RECURRENCE_SELECT} WHERE id=?1"), [id], Self::map_recurrence).optional()
    }

    /// Updates series metadata without moving `start_date` (instance due must not hijack the anchor).
    pub fn update_recurrence_meta(
        &self,
        id: i64,
        title: &str,
        goal_id: Option<i64>,
        priority: &str,
        tags: &str,
        rule_json: &str,
    ) -> rusqlite::Result<()> {
        let priority = if priority.is_empty() { "medium" } else { priority };
        self.conn.execute(
            "UPDATE recurrences SET title=?1, goal_id=?2, priority=?3, tags=?4, rule_json=?5 WHERE id=?6",
            params![title, goal_id, priority, tags, rule_json, id],
        )?;
        // Keep open generated instances in sync with series fields.
        self.conn.execute(
            "UPDATE tasks SET title=?1, goal_id=?2, priority=?3, tags=?4
             WHERE recurrence_id=?5 AND detached=0 AND done_at IS NULL",
            params![title, goal_id, priority, tags, id],
        )?;
        Ok(())
    }

    pub fn set_recurrence_paused(&self, id: i64, paused: bool) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE recurrences SET paused=?1 WHERE id=?2", params![paused as i64, id])?;
        Ok(())
    }

    pub fn set_recurrence_lead_days(&self, id: i64, lead_days: i64) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE recurrences SET lead_days=?1 WHERE id=?2", params![lead_days.max(0), id])?;
        Ok(())
    }

    pub fn set_recurrence_end_date(&self, id: i64, end: Option<NaiveDate>) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE recurrences SET end_date=?1 WHERE id=?2", params![end.map(|d| d.to_string()), id])?;
        Ok(())
    }

    /// Deletes the series. Open non-detached generated tasks go with it; detached/done stay as one-offs.
    pub fn delete_recurrence(&self, id: i64) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM tasks WHERE recurrence_id=?1 AND detached=0 AND done_at IS NULL", [id])?;
        self.conn.execute("UPDATE tasks SET recurrence_id=NULL, occurrence_date=NULL WHERE recurrence_id=?1", [id])?;
        self.conn.execute("DELETE FROM recurrences WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn list_recurrences(&self) -> rusqlite::Result<Vec<Recurrence>> {
        let mut st = self.conn.prepare(&format!("{RECURRENCE_SELECT} ORDER BY id"))?;
        let rows = st.query_map([], Self::map_recurrence)?;
        rows.collect()
    }

    /// Drops open non-detached instances whose occurrence date is not in `keep`.
    pub fn prune_stale_occurrences(
        &self,
        recurrence_id: i64,
        keep: &std::collections::HashSet<String>,
    ) -> rusqlite::Result<()> {
        let mut st = self.conn.prepare(
            "SELECT id, occurrence_date FROM tasks
             WHERE recurrence_id=?1 AND detached=0 AND done_at IS NULL AND occurrence_date IS NOT NULL",
        )?;
        let stale: Vec<i64> = st
            .query_map([recurrence_id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            .filter_map(|r| r.ok())
            .filter(|(_, date)| !keep.contains(date))
            .map(|(id, _)| id)
            .collect();
        drop(st);
        for id in stale {
            self.conn.execute("DELETE FROM tasks WHERE id=?1", [id])?;
        }
        Ok(())
    }

    /// Marks open overdue non-detached instances as missed and deletes them (no skip exception).
    fn roll_forward_overdue(&self, recurrence_id: i64, today: NaiveDate) -> rusqlite::Result<()> {
        let today_s = today.to_string();
        let mut st = self.conn.prepare(
            "SELECT id, occurrence_date FROM tasks
             WHERE recurrence_id=?1 AND done_at IS NULL AND detached=0
               AND occurrence_date IS NOT NULL AND occurrence_date < ?2",
        )?;
        let rows: Vec<(i64, String)> = st
            .query_map(params![recurrence_id, today_s], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (task_id, date) in rows {
            self.conn.execute(
                "INSERT OR IGNORE INTO recurrence_exceptions (recurrence_id, date, kind) VALUES (?1,?2,'missed')",
                params![recurrence_id, date],
            )?;
            // Direct delete — `delete_task` would also write a skip exception.
            self.conn.execute("DELETE FROM tasks WHERE id=?1", [task_id])?;
        }
        Ok(())
    }

    /// Materializes open occurrence tasks through `today + lead_days` for each active series.
    /// Default policy is RollForward (miss overdue, create today); KeepLatest keeps one past open.
    /// When `prune` is true, open non-detached instances not in the new set are removed (rule edits).
    pub fn generate_recurrences(&self, today: NaiveDate) -> rusqlite::Result<()> {
        self.generate_recurrences_inner(today, false)
    }

    pub fn regenerate_recurrence(&self, recurrence_id: i64, today: NaiveDate) -> rusqlite::Result<()> {
        self.generate_one(recurrence_id, today, true)
    }

    fn generate_recurrences_inner(&self, today: NaiveDate, prune: bool) -> rusqlite::Result<()> {
        let ids: Vec<i64> = self
            .conn
            .prepare("SELECT id FROM recurrences WHERE paused=0")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for id in ids {
            self.generate_one(id, today, prune)?;
        }
        Ok(())
    }

    fn generate_one(&self, id: i64, today: NaiveDate, prune: bool) -> rusqlite::Result<()> {
        let Some(row) = self.get_recurrence(id)? else { return Ok(()) };
        if row.paused {
            return Ok(());
        }
        let Ok(rule) = serde_json::from_str::<crate::recur::Rule>(&row.rule_json) else { return Ok(()) };
        let Ok(start) = NaiveDate::parse_from_str(&row.start_date, "%Y-%m-%d") else { return Ok(()) };
        let to = today + Duration::days(row.lead_days.max(0));
        let to = row
            .end_date
            .as_deref()
            .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
            .map(|e| e.min(to))
            .unwrap_or(to);

        let policy = crate::recur::MissedPolicy::parse(&row.missed_policy);
        if policy == crate::recur::MissedPolicy::RollForward {
            self.roll_forward_overdue(id, today)?;
        }

        let dates = if rule.anchor == crate::recur::Anchor::AfterCompletion {
            // At most one open instance: the next due after the latest completion, or start.
            let open: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM tasks
                 WHERE recurrence_id=?1 AND done_at IS NULL AND detached=0",
                [id],
                |r| r.get(0),
            )?;
            if open > 0 {
                Vec::new()
            } else {
                let last_done: Option<String> = self
                    .conn
                    .query_row(
                        "SELECT substr(done_at,1,10) FROM tasks
                         WHERE recurrence_id=?1 AND done_at IS NOT NULL
                         ORDER BY done_at DESC LIMIT 1",
                        [id],
                        |r| r.get(0),
                    )
                    .optional()?;
                let next = match last_done.and_then(|s| NaiveDate::parse_from_str(&s, "%Y-%m-%d").ok()) {
                    Some(done) => crate::recur::next_after_completion(&rule, done),
                    None => Some(start),
                };
                next.into_iter().filter(|&d| d <= to).collect()
            }
        } else {
            match policy {
                crate::recur::MissedPolicy::RollForward => {
                    // Only today..lead — overdue opens were already rolled above.
                    let from = today.max(start);
                    crate::recur::occurrences(&rule, start, from, to)
                }
                crate::recur::MissedPolicy::KeepLatest => {
                    let from = (today - Duration::days(row.lead_days.max(0) + 7)).max(start);
                    let dates = crate::recur::occurrences(&rule, start, from, to);
                    crate::recur::apply_keep_latest(&dates, today)
                }
            }
        };
        let keep: std::collections::HashSet<String> = dates.iter().map(|d| d.to_string()).collect();
        if prune {
            self.prune_stale_occurrences(id, &keep)?;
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
            self.insert_occurrence_from_series(&row, id, &key)?;
        }
        self.conn
            .execute("UPDATE recurrences SET last_generated_through=?1 WHERE id=?2", params![to.to_string(), id])?;
        Ok(())
    }

    /// Case-insensitive substring match over goal and task titles/notes/tags, goals first.
    pub fn search(&self, query: &str, limit: usize) -> rusqlite::Result<Vec<SearchHit>> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        if q == "#" {
            let mut tags: Vec<String> = Vec::new();
            let mut st = self.conn.prepare("SELECT tags FROM tasks WHERE done_at IS NULL AND tags != ''")?;
            for row in st.query_map([], |r| r.get::<_, String>(0))? {
                for t in row?.split_whitespace() {
                    let t = t.to_lowercase();
                    if !tags.contains(&t) {
                        tags.push(t);
                    }
                }
            }
            tags.sort();
            return Ok(tags
                .into_iter()
                .take(limit)
                .map(|t| SearchHit { is_task: false, id: 0, title: format!("#{t}"), detail: "tag".into() })
                .collect());
        }
        if let Some(tag) = q.strip_prefix('#') {
            let tag = tag.to_lowercase();
            let mut st = self.conn.prepare(
                "SELECT 1, id, title, COALESCE(due_date, '') FROM tasks
                 WHERE (' ' || lower(tags) || ' ') LIKE ?1
                 ORDER BY id LIMIT ?2",
            )?;
            let pat = format!("% {tag} %");
            let rows = st.query_map(params![pat, limit as i64], |r| {
                Ok(SearchHit { is_task: true, id: r.get(1)?, title: r.get(2)?, detail: r.get(3)? })
            })?;
            return rows.collect();
        }
        let pattern = format!("%{}%", q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        let mut st = self.conn.prepare(
            "SELECT 0, id, title, category FROM goals WHERE title LIKE ?1 ESCAPE '\\'
             UNION ALL
             SELECT 1, id, title, COALESCE(due_date, '') FROM tasks
             WHERE title LIKE ?1 ESCAPE '\\' OR notes LIKE ?1 ESCAPE '\\'
             ORDER BY 1, 2 LIMIT ?2",
        )?;
        let rows = st.query_map(params![pattern, limit as i64], |r| {
            Ok(SearchHit { is_task: r.get::<_, i64>(0)? == 1, id: r.get(1)?, title: r.get(2)?, detail: r.get(3)? })
        })?;
        rows.collect()
    }

    // ---------- Notifications ----------

    pub fn notification_settings(&self) -> rusqlite::Result<crate::notify::Settings> {
        self.conn
            .query_row(
                "SELECT quiet_start, quiet_end, daily_cap, enabled_json, sound_enabled, default_timer_mins,
                        default_remind_offset_min
                 FROM notification_settings WHERE id=1",
                [],
                |r| {
                    let mut s = crate::notify::Settings::from_row(
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        &r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)? != 0,
                        r.get(5)?,
                    );
                    s.default_remind_offset_min = r.get::<_, Option<i64>>(6)?;
                    Ok(s)
                },
            )
            .or_else(|_| Ok(crate::notify::Settings::default()))
    }

    pub fn save_notification_settings(&self, s: &crate::notify::Settings) -> rusqlite::Result<()> {
        let qs = s.quiet_start.map(|t| t.format("%H:%M").to_string());
        let qe = s.quiet_end.map(|t| t.format("%H:%M").to_string());
        self.conn.execute(
            "INSERT INTO notification_settings
               (id, quiet_start, quiet_end, daily_cap, enabled_json, sound_enabled, default_timer_mins,
                default_remind_offset_min)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
               quiet_start=excluded.quiet_start,
               quiet_end=excluded.quiet_end,
               daily_cap=excluded.daily_cap,
               enabled_json=excluded.enabled_json,
               sound_enabled=excluded.sound_enabled,
               default_timer_mins=excluded.default_timer_mins,
               default_remind_offset_min=excluded.default_remind_offset_min",
            params![
                qs,
                qe,
                s.daily_cap as i64,
                s.to_enabled_json(),
                if s.sound_enabled { 1 } else { 0 },
                s.default_timer_mins as i64,
                s.default_remind_offset_min
            ],
        )?;
        Ok(())
    }

    /// Suppress due/overdue toasts for this task until `until` (ISO local datetime).
    pub fn set_task_snooze_until(&self, id: i64, until: &str) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE tasks SET snooze_until=?1 WHERE id=?2", params![until, id])?;
        Ok(())
    }

    /// Rows with `action = 'shown'` today — used for both de-dupe and the daily cap.
    /// Done/Snooze/dismiss clicks do not consume cap slots. Reminder claims bypass the ambient cap.
    pub fn notification_shown_today(
        &self,
        today: NaiveDate,
    ) -> rusqlite::Result<Vec<(crate::notify::Kind, Option<i64>)>> {
        let prefix = today.to_string();
        let mut st = self.conn.prepare(
            "SELECT kind, subject_id FROM notification_log
             WHERE fire_at LIKE ?1 AND action = 'shown' AND kind != 'reminder'",
        )?;
        let rows = st.query_map([format!("{prefix}%")], |r| {
            let kind = r.get::<_, String>(0)?;
            let subject: Option<i64> = r.get(1)?;
            Ok((kind, subject))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (kind, subject) = row?;
            if let Some(k) = crate::notify::Kind::parse(&kind) {
                out.push((k, subject));
            }
        }
        Ok(out)
    }

    /// Drop today's `shown` rows for a task so a snooze can re-fire after `snooze_until`.
    pub fn clear_shown_notifications_for_subject(&self, subject_id: i64, today: NaiveDate) -> rusqlite::Result<usize> {
        let prefix = format!("{}%", today);
        self.conn.execute(
            "DELETE FROM notification_log
             WHERE subject_id=?1 AND action='shown' AND fire_at LIKE ?2
               AND kind IN ('due_task','overdue_task')",
            params![subject_id, prefix],
        )
    }

    pub fn log_notification(
        &self,
        kind: crate::notify::Kind,
        subject_id: Option<i64>,
        fire_at: &str,
        action: &str,
    ) -> rusqlite::Result<()> {
        self.log_notification_token(kind, subject_id, fire_at, action, None)
    }

    pub fn log_notification_token(
        &self,
        kind: crate::notify::Kind,
        subject_id: Option<i64>,
        fire_at: &str,
        action: &str,
        token: Option<&str>,
    ) -> rusqlite::Result<()> {
        self.log_notification_tokens(kind, subject_id, fire_at, action, token, None)
    }

    pub fn log_notification_tokens(
        &self,
        kind: crate::notify::Kind,
        subject_id: Option<i64>,
        fire_at: &str,
        action: &str,
        token: Option<&str>,
        snooze_token: Option<&str>,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO notification_log (kind, subject_id, fire_at, shown_at, action, token, snooze_token)
             VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?6)",
            params![kind.as_str(), subject_id, fire_at, action, token, snooze_token],
        )?;
        Ok(())
    }

    pub fn new_toast_token(&self) -> rusqlite::Result<String> {
        new_toast_token(&self.conn)
    }

    /// True when `token` matches an unconsumed, unexpired shown toast action. Clears both tokens.
    pub fn consume_toast_token(&self, subject_id: i64, token: &str, snooze: bool) -> rusqlite::Result<bool> {
        let cutoff = (chrono::Local::now().naive_local() - chrono::Duration::hours(TOAST_TOKEN_TTL_HOURS))
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string();
        let sql = if snooze {
            "UPDATE notification_log SET token=NULL, snooze_token=NULL
             WHERE subject_id=?1 AND snooze_token=?2 AND action='shown' AND shown_at>=?3"
        } else {
            "UPDATE notification_log SET token=NULL, snooze_token=NULL
             WHERE subject_id=?1 AND token=?2 AND action='shown' AND shown_at>=?3"
        };
        let n = self.conn.execute(sql, params![subject_id, token, cutoff])?;
        Ok(n > 0)
    }

    /// Drop log rows for a subject (used when `--notify-test` deletes its throwaway task).
    pub fn delete_notification_log_for_subject(&self, subject_id: i64) -> rusqlite::Result<usize> {
        self.conn.execute("DELETE FROM notification_log WHERE subject_id=?1", [subject_id])
    }

    // ---------- Task timer ----------

    /// Starts the timer; fails if one is already running. `target_secs` is the planned length.
    pub fn start_timer(
        &self,
        task_id: Option<i64>,
        title: &str,
        started_at: &str,
        target_secs: Option<i64>,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO focus_sessions (task_id,title,started_at,target_secs) VALUES (?1,?2,?3,?4)",
            params![task_id, title, started_at, target_secs],
        )?;
        Ok(())
    }

    pub fn active_timer(&self) -> rusqlite::Result<Option<ActiveTimer>> {
        self.conn
            .query_row(
                "SELECT id,task_id,title,started_at,target_secs FROM focus_sessions WHERE seconds IS NULL",
                [],
                |r| {
                    let started: String = r.get(3)?;
                    Ok(ActiveTimer {
                        id: r.get(0)?,
                        task_id: r.get(1)?,
                        title: r.get(2)?,
                        started: chrono::NaiveDateTime::parse_from_str(&started, "%Y-%m-%dT%H:%M:%S")
                            .unwrap_or_else(|_| chrono::Local::now().naive_local()),
                        target_secs: r.get(4)?,
                    })
                },
            )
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
    /// Desktop no longer shows this; the mobile snapshot still does.
    #[allow(dead_code)]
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
    use std::ffi::OsStr;

    fn date(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn global_integration_off_when_data_dir_set() {
        assert!(global_integration_enabled_from(None));
        assert!(global_integration_enabled_from(Some(OsStr::new(""))));
        assert!(!global_integration_enabled_from(Some(OsStr::new(r"C:\tmp\vector-bench"))));
    }

    fn seed_goal(db: &Db) -> i64 {
        db.conn.execute("INSERT INTO goals (title,category,plan_days) VALUES ('G','Career',90)", []).unwrap();
        db.conn.last_insert_rowid()
    }

    #[test]
    fn app_settings_round_trip() {
        let db = Db::open_in_memory().unwrap();
        assert!(db.app_setting("handoff").unwrap().is_none());
        db.set_app_setting("handoff", "{\"version\":1}").unwrap();
        assert_eq!(db.app_setting("handoff").unwrap().as_deref(), Some("{\"version\":1}"));
        db.set_app_setting("handoff", "{\"version\":1,\"scope\":\"today\"}").unwrap();
        assert!(db.app_setting("handoff").unwrap().unwrap().contains("today"));
    }

    #[test]
    fn busy_timeout_gui_is_500_ms() {
        let db = Db::open_in_memory().unwrap();
        let ms: i64 = db.conn.query_row("PRAGMA busy_timeout", [], |r| r.get(0)).unwrap();
        assert_eq!(ms, BUSY_MS_GUI as i64);
    }

    #[test]
    fn busy_timeout_cli_is_five_seconds() {
        let path = std::env::temp_dir().join(format!("vector_busy_cli_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let _ = Db::open(&path).unwrap();
        }
        let db = Db::open_cli(&path).unwrap();
        let ms: i64 = db.conn.query_row("PRAGMA busy_timeout", [], |r| r.get(0)).unwrap();
        assert_eq!(ms, BUSY_MS_CLI as i64);
        drop(db);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}-wal", path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", path.display()));
    }

    #[test]
    fn format_db_error_maps_busy() {
        let e = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
            Some("database is locked".into()),
        );
        assert_eq!(format_db_error(e), "database busy, try again");
    }

    #[test]
    fn replace_recurrence_steps_refuses_over_cap() {
        let db = Db::open_in_memory().unwrap();
        let g = seed_goal(&db);
        db.conn
            .execute(
                "INSERT INTO recurrences (title,goal_id,priority,tags,rule_json,start_date)
                 VALUES ('S',?1,'medium','','{}','2026-03-01')",
                [g],
            )
            .unwrap();
        let rid = db.conn.last_insert_rowid();
        let titles: Vec<String> = (0..(MAX_TASK_STEPS + 5)).map(|i| format!("s{i}")).collect();
        let refs: Vec<&str> = titles.iter().map(|s| s.as_str()).collect();
        let err = db.replace_recurrence_steps(rid, &refs).unwrap_err();
        assert!(format_db_error(err).contains("At most"));
    }

    #[test]
    fn open_readonly_missing_path_fails() {
        let path = std::env::temp_dir().join(format!("vector_ro_missing_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let err = Db::open_readonly(&path).map(|_| ()).unwrap_err();
        assert!(err.contains("database not found"), "{err}");
    }

    #[test]
    fn open_readonly_current_schema_reads_and_rejects_writes() {
        let path = std::env::temp_dir().join(format!("vector_ro_ok_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let db = Db::open(&path).unwrap();
            seed_goal(&db);
        }
        let db = Db::open_readonly(&path).unwrap();
        assert_eq!(db.list_goals().unwrap().len(), 1);
        let write = db.conn.execute("INSERT INTO goals (title,category,plan_days) VALUES ('X','Career',1)", []);
        assert!(write.is_err(), "read-only connection must reject writes");
        drop(db);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}-wal", path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", path.display()));
    }

    #[test]
    fn open_readonly_old_schema_fails_without_migrating() {
        let path = std::env::temp_dir().join(format!("vector_ro_old_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let db = Db::open(&path).unwrap();
            db.conn.execute_batch(&format!("PRAGMA user_version={};", LATEST_VERSION - 1)).unwrap();
        }
        let err = Db::open_readonly(&path).map(|_| ()).unwrap_err();
        assert!(err.contains("too old"), "{err}");
        // File left at old version — open_readonly must not migrate.
        let conn = Connection::open(&path).unwrap();
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, LATEST_VERSION - 1);
        drop(conn);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}-wal", path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", path.display()));
    }

    #[test]
    fn migrates_v13_to_v14_app_settings() {
        let path = std::env::temp_dir().join(format!("vector_v13_to_v14_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        // Build a current DB, then rewind to v13 without app_settings / v15 columns and reopen.
        {
            let db = Db::open(&path).unwrap();
            db.conn
                .execute_batch(
                    "DROP TABLE app_settings;
                     ALTER TABLE tasks DROP COLUMN source;
                     ALTER TABLE habit_logs DROP COLUMN source;
                     ALTER TABLE metric_entries DROP COLUMN source;
                     ALTER TABLE tasks DROP COLUMN agent_note;
                     ALTER TABLE habit_logs DROP COLUMN note;
                     PRAGMA user_version=13;",
                )
                .unwrap();
            drop(db);
        }
        let db = Db::open(&path).unwrap();
        let v: i64 = db.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, LATEST_VERSION);
        let n: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE name='app_settings'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        drop(db);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}-wal", path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", path.display()));
    }

    #[test]
    fn migrates_v14_to_v15_write_source() {
        let path = std::env::temp_dir().join(format!("vector_v14_to_v15_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let db = Db::open(&path).unwrap();
            db.conn
                .execute_batch(
                    "ALTER TABLE tasks DROP COLUMN source;
                     ALTER TABLE habit_logs DROP COLUMN source;
                     ALTER TABLE metric_entries DROP COLUMN source;
                     ALTER TABLE tasks DROP COLUMN agent_note;
                     ALTER TABLE habit_logs DROP COLUMN note;
                     PRAGMA user_version=14;",
                )
                .unwrap();
            drop(db);
        }
        let db = Db::open(&path).unwrap();
        let v: i64 = db.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, LATEST_VERSION);
        let id =
            db.add_task(&NewTask { title: "agent".into(), source: WriteSource::Agent, ..Default::default() }).unwrap();
        let t = db.list_tasks(true).unwrap().into_iter().find(|t| t.id == id).unwrap();
        assert!(t.via_agent());
        drop(db);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}-wal", path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", path.display()));
    }

    #[test]
    fn migration_sets_version_and_tables() {
        let db = Db::open_in_memory().unwrap();
        let v: i64 = db.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, LATEST_VERSION);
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
            "notification_settings",
            "notification_log",
            "task_steps",
            "recurrence_steps",
            "app_settings",
        ] {
            let n: i64 =
                db.conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name=?1", [t], |r| r.get(0)).unwrap();
            assert_eq!(n, 1, "missing table {t}");
        }
        let auto: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='tasks' AND sql LIKE '%AUTOINCREMENT%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(auto, 1, "tasks must use AUTOINCREMENT after v8");
    }

    #[test]
    fn v8_does_not_reuse_deleted_task_ids() {
        let db = Db::open_in_memory().unwrap();
        let a = db.add_task(&NewTask { title: "A".into(), priority: "medium".into(), ..Default::default() }).unwrap();
        let b = db.add_task(&NewTask { title: "B".into(), priority: "medium".into(), ..Default::default() }).unwrap();
        assert!(b > a);
        db.delete_task(b).unwrap();
        let c = db.add_task(&NewTask { title: "C".into(), priority: "medium".into(), ..Default::default() }).unwrap();
        assert!(c > b, "expected id > deleted max, got {c} after deleting {b}");
    }

    #[test]
    fn delete_task_clears_due_log_via_trigger() {
        let db = Db::open_in_memory().unwrap();
        let id = db.add_task(&NewTask { title: "X".into(), priority: "medium".into(), ..Default::default() }).unwrap();
        db.log_notification(crate::notify::Kind::DueTask, Some(id), "2026-03-05T10:00:00", "shown").unwrap();
        db.log_notification(crate::notify::Kind::HabitAtRisk, Some(id), "2026-03-05T10:00:00", "shown").unwrap();
        db.delete_task(id).unwrap();
        let due: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM notification_log WHERE kind='due_task' AND subject_id=?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        let habit: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM notification_log WHERE kind='habit_at_risk' AND subject_id=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(due, 0);
        assert_eq!(habit, 1, "habit_at_risk rows must not be cleared by the tasks delete trigger");
    }

    #[test]
    fn cap_counts_only_shown_actions() {
        let db = Db::open_in_memory().unwrap();
        let id = db.add_task(&NewTask { title: "X".into(), priority: "medium".into(), ..Default::default() }).unwrap();
        let day = NaiveDate::from_ymd_opt(2026, 3, 5).unwrap();
        db.log_notification(crate::notify::Kind::DueTask, Some(id), "2026-03-05T09:00:00", "shown").unwrap();
        db.log_notification(crate::notify::Kind::DueTask, Some(id), "2026-03-05T09:01:00", "snooze").unwrap();
        db.log_notification(crate::notify::Kind::DueTask, Some(id), "2026-03-05T09:02:00", "done").unwrap();
        let shown = db.notification_shown_today(day).unwrap();
        assert_eq!(shown.len(), 1);
    }

    #[test]
    fn clear_shown_allows_resnooze_dedupe() {
        let db = Db::open_in_memory().unwrap();
        let id = db.add_task(&NewTask { title: "X".into(), priority: "medium".into(), ..Default::default() }).unwrap();
        let day = NaiveDate::from_ymd_opt(2026, 3, 5).unwrap();
        db.log_notification(crate::notify::Kind::DueTask, Some(id), "2026-03-05T09:00:00", "shown").unwrap();
        assert_eq!(db.notification_shown_today(day).unwrap().len(), 1);
        db.clear_shown_notifications_for_subject(id, day).unwrap();
        assert!(db.notification_shown_today(day).unwrap().is_empty());
    }

    #[test]
    fn steps_and_series_template_round_trip() {
        let db = Db::open_in_memory().unwrap();
        let id = db.add_task(&NewTask { title: "X".into(), priority: "medium".into(), ..Default::default() }).unwrap();
        let a = db.add_task_step(id, "One").unwrap();
        let b = db.add_task_step(id, "Two").unwrap();
        db.reorder_task_steps(id, &[b, a]).unwrap();
        let steps = db.list_task_steps(id).unwrap();
        assert_eq!(steps[0].title, "Two");
        let rule = serde_json::to_string(&crate::recur::Rule::daily()).unwrap();
        let rid = db
            .add_recurrence("Daily", None, "medium", "", &rule, NaiveDate::from_ymd_opt(2026, 3, 5).unwrap(), 0)
            .unwrap();
        db.replace_recurrence_steps(rid, &["Prep", "Go"]).unwrap();
        db.generate_recurrences(NaiveDate::from_ymd_opt(2026, 3, 5).unwrap()).unwrap();
        let occ = db.list_tasks(false).unwrap().into_iter().find(|t| t.recurrence_id == Some(rid)).unwrap();
        assert_eq!(occ.step_total, 2);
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
        let err = Db::init(conn, BUSY_MS_GUI).err().expect("a newer schema must not open").to_string();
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
    fn import_backup_allows_same_second_retries() {
        let path = std::env::temp_dir().join(format!("vector_import_bak_{}.db", std::process::id()));
        let cleanup = || {
            if let Ok(entries) = std::fs::read_dir(path.parent().unwrap()) {
                let prefix = format!("{}.bak-import-", path.display());
                for e in entries.flatten() {
                    let p = e.path();
                    if p.to_string_lossy().starts_with(&prefix) {
                        let _ = std::fs::remove_file(&p);
                    }
                }
            }
            for ext in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
            }
        };
        cleanup();
        let db = Db::open(&path).unwrap();
        backup_before_import(&db.conn).unwrap();
        for _ in 0..3 {
            backup_before_import(&db.conn).unwrap();
        }
        let prefix = format!("{}.bak-import-", path.display());
        let count = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().to_string_lossy().starts_with(&prefix))
            .count();
        drop(db);
        cleanup();
        assert!(count >= 4, "expected ≥4 backups, got {count}");
    }

    #[test]
    fn ensure_habit_logged_is_idempotent() {
        let db = Db::open_in_memory().unwrap();
        let g = db.add_goal("G", "A", 30).unwrap();
        db.conn.execute("INSERT INTO habits (goal_id,name,target_per_week) VALUES (?1,'Run',3)", [g]).unwrap();
        let h = db.conn.last_insert_rowid();
        let day = NaiveDate::from_ymd_opt(2026, 12, 17).unwrap();
        assert!(db.ensure_habit_logged(h, day, WriteSource::User, None).unwrap());
        assert!(db.habit_logged(h, day).unwrap());
        assert!(!db.ensure_habit_logged(h, day, WriteSource::User, None).unwrap());
        assert!(db.habit_logged(h, day).unwrap());
    }

    #[test]
    fn migrates_v15_to_v16_status_notes() {
        let path = std::env::temp_dir().join(format!("vector_v15_to_v16_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let db = Db::open(&path).unwrap();
            db.conn
                .execute_batch(
                    "ALTER TABLE tasks DROP COLUMN agent_note;
                     ALTER TABLE habit_logs DROP COLUMN note;
                     PRAGMA user_version=15;",
                )
                .unwrap();
            drop(db);
        }
        let db = Db::open(&path).unwrap();
        let v: i64 = db.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, LATEST_VERSION);
        let g = db.add_goal("G", "Health", 30).unwrap();
        db.conn.execute("INSERT INTO habits (goal_id,name,target_per_week) VALUES (?1,'Walk',3)", [g]).unwrap();
        let h = db.conn.last_insert_rowid();
        let day = NaiveDate::from_ymd_opt(2026, 12, 24).unwrap();
        assert!(db.ensure_habit_logged(h, day, WriteSource::Agent, Some("traveled")).unwrap());
        assert_eq!(db.habit_log_note(h, day).unwrap().as_deref(), Some("traveled"));
        let id =
            db.add_task(&NewTask { title: "done".into(), source: WriteSource::Agent, ..Default::default() }).unwrap();
        db.set_task_agent_note(id, "shipped").unwrap();
        assert_eq!(db.task_agent_note(id).unwrap().as_deref(), Some("shipped"));
        drop(db);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}-wal", path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", path.display()));
    }

    #[test]
    fn agent_write_cap_blocks_the_thirty_first_write_in_a_minute() {
        let db = Db::open_in_memory().unwrap();
        let start = 1_000_000_i64;
        for i in 0..AGENT_WRITE_CAP {
            reserve_agent_write_at(&db, start + i as i64).unwrap();
        }
        let err = reserve_agent_write_at(&db, start + AGENT_WRITE_CAP as i64).unwrap_err();
        assert!(err.contains("rate limit"), "{err}");
        reserve_agent_write_at(&db, start + AGENT_WRITE_WINDOW_SECS * 1000 + 1).unwrap();
    }

    #[test]
    fn agent_write_cap_charges_each_requested_slot() {
        let db = Db::open_in_memory().unwrap();
        reserve_agent_writes(&db, 28).unwrap();
        reserve_agent_writes(&db, 2).unwrap();
        let err = reserve_agent_writes(&db, 1).unwrap_err();
        assert!(err.contains("rate limit"), "{err}");
        let db = Db::open_in_memory().unwrap();
        let err = reserve_agent_writes(&db, AGENT_WRITE_CAP + 1).unwrap_err();
        assert!(err.contains("rate limit"), "{err}");
    }

    #[test]
    fn toast_token_is_single_use() {
        let db = Db::open_in_memory().unwrap();
        let id = db.add_task(&NewTask { title: "due".into(), ..Default::default() }).unwrap();
        let token = db.new_toast_token().unwrap();
        let snooze = db.new_toast_token().unwrap();
        let shown = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
        db.log_notification_tokens(
            crate::notify::Kind::DueTask,
            Some(id),
            &shown,
            "shown",
            Some(&token),
            Some(&snooze),
        )
        .unwrap();
        assert!(!db.consume_toast_token(id, "deadbeef", false).unwrap());
        assert!(!db.consume_toast_token(id, &snooze, false).unwrap());
        assert!(db.consume_toast_token(id, &token, false).unwrap());
        assert!(!db.consume_toast_token(id, &token, false).unwrap());
        assert!(!db.consume_toast_token(id, &snooze, true).unwrap());
    }

    #[test]
    fn toast_token_expires_after_ttl() {
        let db = Db::open_in_memory().unwrap();
        let id = db.add_task(&NewTask { title: "due".into(), ..Default::default() }).unwrap();
        let token = db.new_toast_token().unwrap();
        let shown = (chrono::Local::now().naive_local() - chrono::Duration::hours(TOAST_TOKEN_TTL_HOURS + 1))
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string();
        db.log_notification_token(crate::notify::Kind::DueTask, Some(id), &shown, "shown", Some(&token)).unwrap();
        assert!(!db.consume_toast_token(id, &token, false).unwrap());
    }

    #[test]
    fn migrates_v17_to_v18_snooze_token() {
        let path = std::env::temp_dir().join(format!("vector_v17_to_v18_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let db = Db::open(&path).unwrap();
            db.conn
                .execute_batch(
                    "DROP INDEX IF EXISTS idx_notification_log_snooze_token;
                     ALTER TABLE notification_log DROP COLUMN snooze_token;
                     PRAGMA user_version=17;",
                )
                .unwrap();
            drop(db);
        }
        let db = Db::open(&path).unwrap();
        let v: i64 = db.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, LATEST_VERSION);
        let n: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('notification_log') WHERE name='snooze_token'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
        drop(db);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}-wal", path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", path.display()));
    }

    #[test]
    fn agent_backup_coalesces_and_prunes() {
        let _env = DATA_DIR_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("vector_agent_bak_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let prev = std::env::var_os("VECTOR_DATA_DIR");
        std::env::set_var("VECTOR_DATA_DIR", &dir);
        let db_path = dir.join("vector.db");
        let db = Db::open(&db_path).unwrap();
        backup_before_agent_write(&db.conn).unwrap();
        backup_before_agent_write(&db.conn).unwrap(); // coalesced
        let backups = dir.join("backups");
        let n1 = std::fs::read_dir(&backups).unwrap().filter(|e| e.is_ok()).count();
        assert_eq!(n1, 1, "burst within coalesce window must keep one snapshot");
        // A non-agent *.db must not participate in coalesce/prune.
        std::fs::write(backups.join("import-other.db"), b"x").unwrap();
        backup_before_agent_write(&db.conn).unwrap(); // still coalesced on agent-* only
        assert_eq!(
            std::fs::read_dir(&backups)
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| is_agent_backup_name(&e.path()))
                .count(),
            1
        );
        // Force many agent backups by writing files directly then pruning.
        for i in 0..25 {
            let p = backups.join(format!("agent-old-{i:02}.db"));
            std::fs::write(&p, b"x").unwrap();
        }
        prune_agent_backups(&backups, AGENT_BACKUP_KEEP).unwrap();
        let n2 = std::fs::read_dir(&backups)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| is_agent_backup_name(&e.path()))
            .count();
        assert!(n2 <= AGENT_BACKUP_KEEP, "got {n2}");
        assert!(backups.join("import-other.db").exists(), "non-agent backups must not be pruned");
        drop(db);
        match prev {
            Some(v) => std::env::set_var("VECTOR_DATA_DIR", v),
            None => std::env::remove_var("VECTOR_DATA_DIR"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_backup_uses_numeric_suffix_on_same_ms_collision() {
        let path = std::env::temp_dir().join(format!("vector_import_bak_suffix_{}.db", std::process::id()));
        let cleanup = || {
            if let Ok(entries) = std::fs::read_dir(path.parent().unwrap()) {
                let prefix = format!("{}.bak-import-", path.display());
                for e in entries.flatten() {
                    let p = e.path();
                    if p.to_string_lossy().starts_with(&prefix) {
                        let _ = std::fs::remove_file(&p);
                    }
                }
            }
            for ext in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
            }
        };
        cleanup();
        let db = Db::open(&path).unwrap();
        // Occupy the live millisecond stamp so backup must use `-1`. Only call backup while
        // that stamp is still current — otherwise the function picks a fresh stamp and misses.
        let mut saw_suffix = false;
        for _ in 0..200 {
            let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S-%3f").to_string();
            let primary = format!("{}.bak-import-{stamp}", path.display());
            let _ = std::fs::File::create(&primary);
            if chrono::Local::now().format("%Y%m%d-%H%M%S-%3f").to_string() != stamp {
                continue;
            }
            backup_before_import(&db.conn).unwrap();
            let suffix = format!("{}.bak-import-{stamp}-1", path.display());
            if std::path::Path::new(&suffix).exists() {
                saw_suffix = true;
                break;
            }
        }
        drop(db);
        cleanup();
        assert!(saw_suffix, "never forced a same-millisecond collision onto the -1 suffix");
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
        db.add_entry(m, date("2026-12-01"), 2.0, None, WriteSource::User).unwrap();
        db.add_entry(m, date("2026-12-02"), 4.0, None, WriteSource::User).unwrap();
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
    fn list_cache_tasks_keeps_open_and_done_today_only() {
        let db = Db::open_in_memory().unwrap();
        let today = date("2026-06-15");
        let mk = |title: &str| NewTask { title: title.into(), priority: "medium".into(), ..Default::default() };
        let open = db.add_task(&mk("open")).unwrap();
        let done_today = db.add_task(&mk("done today")).unwrap();
        let done_yesterday = db.add_task(&mk("done yesterday")).unwrap();
        db.set_task_done(done_today, Some("2026-06-15T09:30:00")).unwrap();
        db.set_task_done(done_yesterday, Some("2026-06-14T18:00:00")).unwrap();
        // Extra history that must not appear.
        db.conn.execute_batch("BEGIN;").unwrap();
        for i in 0..200 {
            db.conn
                .execute(
                    "INSERT INTO tasks (title, priority, done_at) VALUES (?1, 'medium', '2026-06-01T12:00:00')",
                    [format!("old {i}")],
                )
                .unwrap();
        }
        db.conn.execute_batch("COMMIT;").unwrap();

        let ids: Vec<_> = db.list_cache_tasks(today).unwrap().into_iter().map(|t| t.id).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&open));
        assert!(ids.contains(&done_today));
        assert!(!ids.contains(&done_yesterday));
    }

    #[test]
    fn list_cache_tasks_uses_the_open_index_not_a_full_scan() {
        let db = Db::open_in_memory().unwrap();
        let insert = "INSERT INTO tasks (title, priority, due_date) VALUES (?1, 'medium', '2026-06-15')";
        for i in 0..50 {
            db.conn.execute(insert, [format!("t{i}")]).unwrap();
        }
        let mut st = db.conn.prepare(&format!("EXPLAIN QUERY PLAN {CACHE_TASKS_SQL}")).unwrap();
        let details: Vec<String> = st
            .query_map(params!["2026-06-15", "2026-06-16"], |r| r.get::<_, String>(3))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        // A bare "SCAN tasks" means every row (including all history) is read on each reload.
        // If this fails, rewrite the WHERE as two index searches (UNION ALL) and re-check.
        assert!(
            !details.iter().any(|d| d.starts_with("SCAN") && !d.contains("INDEX")),
            "full table scan in cache query plan: {details:?}"
        );
        assert!(details.iter().any(|d| d.contains("idx_tasks_open")), "index not used: {details:?}");
    }

    /// Wall-clock check; flaky on shared CI runners, so run it by hand:
    /// `cargo test --release list_cache_tasks_time -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn list_cache_tasks_time_independent_of_history() {
        use std::time::Instant;
        let today = date("2026-06-15");
        let seed = |history: usize| {
            let db = Db::open_in_memory().unwrap();
            for i in 0..40 {
                db.conn
                    .execute(
                        "INSERT INTO tasks (title, priority, due_date) VALUES (?1, 'medium', ?2)",
                        params![format!("open {i}"), today.to_string()],
                    )
                    .unwrap();
            }
            db.conn.execute_batch("BEGIN;").unwrap();
            for i in 0..history {
                db.conn
                    .execute(
                        "INSERT INTO tasks (title, priority, done_at) VALUES (?1, 'medium', '2026-05-01T12:00:00')",
                        [format!("hist {i}")],
                    )
                    .unwrap();
            }
            db.conn.execute_batch("COMMIT;").unwrap();
            assert_eq!(db.list_cache_tasks(today).unwrap().len(), 40);
            db
        };
        let light = seed(0);
        let heavy = seed(25_000);
        let median_ms = |db: &Db| {
            let mut ms: Vec<f64> = (0..21)
                .map(|_| {
                    let s = Instant::now();
                    let _ = db.list_cache_tasks(today).unwrap();
                    s.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
            ms[10]
        };
        // Warm up.
        let _ = median_ms(&light);
        let _ = median_ms(&heavy);
        let t_light = median_ms(&light);
        let t_heavy = median_ms(&heavy);
        assert!(
            t_heavy < t_light * 5.0 + 8.0,
            "history should not drive list_cache_tasks: light={t_light:.3}ms heavy={t_heavy:.3}ms"
        );
    }

    #[test]
    fn generate_recurrences_roll_forward_and_skip() {
        let db = Db::open_in_memory().unwrap();
        let rule = crate::recur::Rule::daily();
        let json = serde_json::to_string(&rule).unwrap();
        let start = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap();
        let rid = db.add_recurrence("Water plants", None, "medium", "", &json, start, 2).unwrap();
        db.generate_recurrences(today).unwrap();
        let tasks = db.list_tasks(false).unwrap();
        // RollForward + lead 2: today..+2 only (no overdue past kept).
        let dates: Vec<_> = tasks.iter().filter_map(|t| t.occurrence_date.as_deref()).collect();
        assert_eq!(dates, ["2026-01-05", "2026-01-06", "2026-01-07"]);
        let skip_id = tasks.iter().find(|t| t.occurrence_date.as_deref() == Some("2026-01-06")).unwrap().id;
        db.delete_task(skip_id).unwrap();
        db.generate_recurrences(today).unwrap();
        let dates: Vec<_> = db.list_tasks(false).unwrap().into_iter().filter_map(|t| t.occurrence_date).collect();
        assert!(!dates.iter().any(|d| d == "2026-01-06"));
        assert_eq!(rid, tasks[0].recurrence_id.unwrap());
    }

    #[test]
    fn roll_forward_marks_overdue_as_missed() {
        let db = Db::open_in_memory().unwrap();
        let rule = crate::recur::Rule::daily();
        let json = serde_json::to_string(&rule).unwrap();
        let start = NaiveDate::from_ymd_opt(2026, 2, 1).unwrap();
        let day1 = NaiveDate::from_ymd_opt(2026, 2, 3).unwrap();
        let rid = db.add_recurrence("Meditate", None, "medium", "", &json, start, 0).unwrap();
        db.generate_recurrences(day1).unwrap();
        assert!(db.list_tasks(false).unwrap().iter().any(|t| t.occurrence_date.as_deref() == Some("2026-02-03")));
        let day2 = NaiveDate::from_ymd_opt(2026, 2, 4).unwrap();
        db.generate_recurrences(day2).unwrap();
        let open: Vec<_> = db.list_tasks(false).unwrap().into_iter().filter_map(|t| t.occurrence_date).collect();
        assert_eq!(open, ["2026-02-04"]);
        let missed: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM recurrence_exceptions WHERE recurrence_id=?1 AND kind='missed'",
                [rid],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(missed, 1);
    }

    #[test]
    fn deleting_detached_occurrence_stays_skipped() {
        let db = Db::open_in_memory().unwrap();
        let rule = crate::recur::Rule::daily();
        let json = serde_json::to_string(&rule).unwrap();
        let start = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 3, 3).unwrap();
        db.add_recurrence("Stretch", None, "medium", "", &json, start, 3).unwrap();
        db.generate_recurrences(today).unwrap();
        let id = db
            .list_tasks(false)
            .unwrap()
            .into_iter()
            .find(|t| t.occurrence_date.as_deref() == Some("2026-03-04"))
            .unwrap()
            .id;
        db.update_task(
            id,
            &NewTask { title: "Stretch edited".into(), due_date: Some("2026-03-04".into()), ..Default::default() },
        )
        .unwrap();
        assert!(db.list_tasks(false).unwrap().iter().any(|t| t.id == id && t.detached));
        db.delete_task(id).unwrap();
        db.generate_recurrences(today).unwrap();
        let dates: Vec<_> = db.list_tasks(false).unwrap().into_iter().filter_map(|t| t.occurrence_date).collect();
        assert!(!dates.iter().any(|d| d == "2026-03-04"), "detached delete must skip: {dates:?}");
    }

    #[test]
    fn changing_rule_prunes_stale_open_instances() {
        let db = Db::open_in_memory().unwrap();
        let mut monday = crate::recur::Rule::weekly();
        monday.weekdays = vec![0];
        let json = serde_json::to_string(&monday).unwrap();
        let start = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap();
        let rid = db.add_recurrence("Standup", None, "medium", "", &json, start, 14).unwrap();
        db.generate_recurrences(today).unwrap();
        let before: Vec<_> = db.list_tasks(false).unwrap().into_iter().filter_map(|t| t.occurrence_date).collect();
        assert!(before.iter().any(|d| d == "2026-01-05"));
        assert!(before.iter().any(|d| d == "2026-01-12"));
        let mut tuesday = crate::recur::Rule::weekly();
        tuesday.weekdays = vec![1];
        let json = serde_json::to_string(&tuesday).unwrap();
        db.update_recurrence_meta(rid, "Standup", None, "medium", "", &json).unwrap();
        db.regenerate_recurrence(rid, today).unwrap();
        let after: Vec<_> = db.list_tasks(false).unwrap().into_iter().filter_map(|t| t.occurrence_date).collect();
        assert!(!after.iter().any(|d| d == "2026-01-05"), "Monday must be pruned: {after:?}");
        assert!(!after.iter().any(|d| d == "2026-01-12"), "old Mondays must be pruned: {after:?}");
        assert!(after.iter().any(|d| d == "2026-01-06"), "Tuesday must appear: {after:?}");
        let series = db.get_recurrence(rid).unwrap().unwrap();
        assert_eq!(series.start_date, "2026-01-05");
    }

    #[test]
    fn this_and_following_split_leaves_no_duplicate_dates() {
        let db = Db::open_in_memory().unwrap();
        let json = serde_json::to_string(&crate::recur::Rule::daily()).unwrap();
        let start = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
        let rid = db.add_recurrence("Pullups", None, "medium", "", &json, start, 5).unwrap();
        db.generate_recurrences(today).unwrap();
        let from = NaiveDate::from_ymd_opt(2026, 3, 3).unwrap();
        let end_old = from.pred_opt().unwrap();
        db.set_recurrence_end_date(rid, Some(end_old)).unwrap();
        db.regenerate_recurrence(rid, today).unwrap();
        let mut weekly = crate::recur::Rule::weekly();
        weekly.weekdays = vec![0, 2, 4]; // Mon Wed Fri
        let new_json = serde_json::to_string(&weekly).unwrap();
        // Explicit lead so future weekday instances exist for the dedupe check.
        let new_rid = db.add_recurrence("Pullups", None, "medium", "", &new_json, from, 7).unwrap();
        db.regenerate_recurrence(new_rid, today).unwrap();
        let dates: Vec<_> = db.list_tasks(false).unwrap().into_iter().filter_map(|t| t.occurrence_date).collect();
        let mut seen = std::collections::HashSet::new();
        for d in &dates {
            assert!(seen.insert(d.clone()), "duplicate occurrence date {d}");
        }
        assert!(dates.iter().any(|d| d == "2026-03-01"));
        assert!(dates.iter().any(|d| d == "2026-03-02"));
        assert!(!dates.iter().any(|d| d == "2026-03-03"), "daily on split day ended with old series");
        // New weekly (Mon/Wed/Fri) from Mar 3 — Wed Mar 4 appears once
        assert!(dates.iter().any(|d| d == "2026-03-04"));
        let mar4 = dates.iter().filter(|d| d.as_str() == "2026-03-04").count();
        assert_eq!(mar4, 1);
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

        db.start_timer(Some(t), "Write", "2026-12-03T10:00:00", Some(25 * 60)).unwrap();
        assert!(db.start_timer(Some(t), "Write", "2026-12-03T10:05:00", None).is_err()); // only one at a time
        let a = db.active_timer().unwrap().unwrap();
        assert_eq!(a.target_secs, Some(25 * 60));
        assert_eq!((a.task_id, a.title.as_str()), (Some(t), "Write"));
        assert_eq!(db.focus_seconds(date("2026-12-03")).unwrap(), 0); // running time isn't counted yet

        db.finish_timer(a.id, 25 * 60).unwrap();
        assert!(db.active_timer().unwrap().is_none());
        db.start_timer(None, "Again", "2026-12-03T11:00:00", None).unwrap();
        let b = db.active_timer().unwrap().unwrap();
        db.finish_timer(b.id, 600).unwrap();
        assert_eq!(db.focus_seconds(date("2026-12-03")).unwrap(), 35 * 60);
        assert_eq!(db.focus_seconds(date("2026-12-04")).unwrap(), 0);

        db.start_timer(Some(t), "Write", "2026-12-04T09:00:00", Some(600)).unwrap();
        let c = db.active_timer().unwrap().unwrap();
        db.discard_timer(c.id).unwrap();
        assert!(db.active_timer().unwrap().is_none());

        // Deleting the task keeps its recorded time.
        db.delete_task(t).unwrap();
        assert_eq!(db.focus_seconds(date("2026-12-03")).unwrap(), 35 * 60);

        // A running timer survives delete (task_id SET NULL) so the UI can prompt to save it.
        let t2 = db.add_task(&NewTask { title: "Live".into(), ..Default::default() }).unwrap();
        db.start_timer(Some(t2), "Live", "2026-12-05T09:00:00", None).unwrap();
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

    #[test]
    fn set_task_notes_truncates_on_utf8_boundary() {
        let db = Db::open_in_memory().unwrap();
        let id =
            db.add_task(&NewTask { title: "Note".into(), priority: "medium".into(), ..Default::default() }).unwrap();
        // 3-byte Devanagari chars; a raw byte cut at 20_000 would panic.
        let unit = "हि"; // 6 bytes
        let notes = unit.repeat(20_000 / 6 + 2);
        assert!(notes.len() > 20_000);
        db.set_task_notes(id, &notes).unwrap();
        let stored = db.get_task_notes(id).unwrap().unwrap();
        assert!(stored.len() <= 20_000);
        assert!(stored.is_char_boundary(stored.len()));
        assert!(stored.ends_with('ि') || stored.ends_with('ह'));
    }

    #[test]
    fn reminder_claims_do_not_fill_ambient_cap() {
        let db = Db::open_in_memory().unwrap();
        let day = NaiveDate::from_ymd_opt(2026, 3, 5).unwrap();
        let id = db.add_task(&NewTask { title: "X".into(), priority: "medium".into(), ..Default::default() }).unwrap();
        assert!(db.claim_reminder(id, "2026-03-05T09:00:00", "2026-03-05T09:00:00").unwrap());
        db.log_notification(crate::notify::Kind::DueTask, Some(id), "2026-03-05T10:00:00", "shown").unwrap();
        let shown = db.notification_shown_today(day).unwrap();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].0, crate::notify::Kind::DueTask);
    }

    #[test]
    fn set_task_due_shifts_absolute_remind_instead_of_wiping() {
        let db = Db::open_in_memory().unwrap();
        let id = db
            .add_task(&NewTask {
                title: "Imported".into(),
                priority: "medium".into(),
                due_date: Some("2026-03-05".into()),
                remind_at: Some("2026-03-05T08:00:00".into()),
                remind_offset_min: None,
                ..Default::default()
            })
            .unwrap();
        db.set_task_due(id, Some(NaiveDate::from_ymd_opt(2026, 3, 8).unwrap())).unwrap();
        let t = db.list_tasks(false).unwrap().into_iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.due_date.as_deref(), Some("2026-03-08"));
        assert_eq!(t.remind_at.as_deref(), Some("2026-03-08T08:00:00"));
        assert!(t.remind_offset_min.is_none());
    }

    #[test]
    fn set_task_done_does_not_restamp_already_done() {
        let db = Db::open_in_memory().unwrap();
        let id = db.add_task(&NewTask { title: "X".into(), priority: "medium".into(), ..Default::default() }).unwrap();
        db.set_task_done(id, Some("2026-03-05T09:00:00")).unwrap();
        db.set_task_done(id, Some("2026-03-05T18:00:00")).unwrap();
        let done: String = db.conn.query_row("SELECT done_at FROM tasks WHERE id=?1", [id], |r| r.get(0)).unwrap();
        assert_eq!(done, "2026-03-05T09:00:00");
    }

    #[test]
    fn set_task_due_none_clears_absolute_remind() {
        let db = Db::open_in_memory().unwrap();
        let id = db
            .add_task(&NewTask {
                title: "Imported".into(),
                priority: "medium".into(),
                due_date: Some("2026-03-05".into()),
                remind_at: Some("2026-03-05T08:00:00".into()),
                remind_offset_min: None,
                ..Default::default()
            })
            .unwrap();
        db.set_task_due(id, None).unwrap();
        let t = db.list_tasks(false).unwrap().into_iter().find(|t| t.id == id).unwrap();
        assert!(t.due_date.is_none());
        assert!(t.due_time.is_none());
        assert!(t.remind_at.is_none());
        assert!(t.remind_offset_min.is_none());
    }

    #[test]
    fn claimed_reminders_drop_out_of_list_due() {
        let db = Db::open_in_memory().unwrap();
        let id = db
            .add_task(&NewTask {
                title: "Remind me".into(),
                priority: "medium".into(),
                remind_at: Some("2026-03-05T09:00:00".into()),
                ..Default::default()
            })
            .unwrap();
        let due = db.list_due_reminders("2026-03-05T10:00:00").unwrap();
        assert_eq!(due.len(), 1);
        assert!(db.claim_reminder(id, "2026-03-05T09:00:00", "2026-03-05T10:00:00").unwrap());
        let due_again = db.list_due_reminders("2026-03-05T11:00:00").unwrap();
        assert!(due_again.is_empty(), "claimed reminders must not reappear: {due_again:?}");
    }

    #[test]
    fn truncate_utf8_never_splits_a_char() {
        let s = "aहिb"; // 'ह' and 'ि' are multi-byte
        assert_eq!(truncate_utf8(s, 100), s);
        assert_eq!(truncate_utf8(s, 1), "a");
        assert_eq!(truncate_utf8(s, 2), "a"); // would land inside 'ह'
        assert_eq!(truncate_utf8(s, 4), "aह");
    }

    #[test]
    fn v8_nulls_dangling_task_foreign_keys() {
        let path = std::env::temp_dir().join(format!("vector_orphan_v7_{}.db", std::process::id()));
        let cleanup = || {
            for ext in ["", "-wal", "-shm", ".pre-v8"] {
                let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
            }
        };
        cleanup();
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=OFF;").unwrap();
            for (sql, ver) in [
                (SCHEMA_V1, 1),
                (SCHEMA_V2, 2),
                (SCHEMA_V3, 3),
                (SCHEMA_V4, 4),
                (SCHEMA_V5, 5),
                (SCHEMA_V6, 6),
                (SCHEMA_V7, 7),
            ] {
                conn.execute_batch(&format!("BEGIN; {sql} PRAGMA user_version={ver}; COMMIT;")).unwrap();
            }
            // Orphans that old builds tolerated with FK enforcement off.
            conn.execute(
                "INSERT INTO tasks (id, goal_id, title, priority, recurrence_id)
                 VALUES (1, 999, 'Orphan', 'medium', 888)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO focus_sessions (task_id, title, started_at, seconds)
                 VALUES (404, 'Ghost', '2026-03-05T09:00:00', 60)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO recurrences (title, goal_id, priority, tags, rule_json, start_date)
                 VALUES ('Series', 777, 'medium', '', '{}', '2026-03-01')",
                [],
            )
            .unwrap();
            let bad: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
            assert!(bad > 0, "fixture must have FK violations before migrate");
        }
        let db = Db::open(&path).expect("v8 should null orphans and open");
        let v: i64 = db.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, LATEST_VERSION);
        let (goal, rid): (Option<i64>, Option<i64>) = db
            .conn
            .query_row("SELECT goal_id, recurrence_id FROM tasks WHERE id=1", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!((goal, rid), (None, None));
        let focus_task: Option<i64> =
            db.conn.query_row("SELECT task_id FROM focus_sessions WHERE title='Ghost'", [], |r| r.get(0)).unwrap();
        assert_eq!(focus_task, None);
        let series_goal: Option<i64> =
            db.conn.query_row("SELECT goal_id FROM recurrences WHERE title='Series'", [], |r| r.get(0)).unwrap();
        assert_eq!(series_goal, None);
        let bad: i64 = db.conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
        assert_eq!(bad, 0);
        drop(db);
        cleanup();
    }

    #[test]
    fn restore_task_preserves_fields_and_steps() {
        let db = Db::open_in_memory().unwrap();
        let id = db
            .add_task(&NewTask {
                title: "Ship audit fixes".into(),
                priority: "high".into(),
                tags: "product".into(),
                notes: "Keep it simple".into(),
                due_date: Some("2026-12-27".into()),
                ..Default::default()
            })
            .unwrap();
        let s1 = db.add_task_step(id, "Draft").unwrap();
        db.add_task_step(id, "Verify").unwrap();
        db.set_task_step_done(s1, Some("2026-12-27T10:00:00")).unwrap();

        let task = db.list_tasks(true).unwrap().into_iter().find(|t| t.id == id).unwrap();
        let steps = db.list_task_steps(id).unwrap();
        db.delete_task(id).unwrap();
        assert!(db.list_tasks(true).unwrap().is_empty());

        let restored_id = db.restore_task(&task, &steps).unwrap();
        let restored = db.list_tasks(true).unwrap().into_iter().find(|t| t.id == restored_id).unwrap();
        assert_eq!(restored.title, "Ship audit fixes");
        assert_eq!(restored.priority, "high");
        assert_eq!(restored.tags, "product");
        assert_eq!(restored.notes, "Keep it simple");
        assert_eq!(restored.due_date.as_deref(), Some("2026-12-27"));
        let restored_steps = db.list_task_steps(restored_id).unwrap();
        assert_eq!(restored_steps.len(), 2);
        assert_eq!(restored_steps[0].title, "Draft");
        assert!(restored_steps[0].done_at.is_some());
        assert_eq!(restored_steps[1].title, "Verify");
        assert!(restored_steps[1].done_at.is_none());
    }
}
