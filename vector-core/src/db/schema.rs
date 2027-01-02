//! Schema SQL for each `user_version` step.

pub(crate) const SCHEMA_V1: &str = "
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
pub(crate) const SCHEMA_V2: &str = "
CREATE TABLE areas (
    id   INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE
);
INSERT OR IGNORE INTO areas (name) SELECT category FROM goals GROUP BY category ORDER BY MIN(id);
";

/// Task timer sessions. A row with no `seconds` is the running timer; the partial unique
/// index allows at most one of those.
pub(crate) const SCHEMA_V3: &str = "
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
pub(crate) const SCHEMA_V4: &str = "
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
pub(crate) const SCHEMA_V5: &str = "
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
pub(crate) const SCHEMA_V6: &str = "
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
pub(crate) const SCHEMA_V7: &str = "
ALTER TABLE tasks ADD COLUMN snooze_until TEXT;
ALTER TABLE notification_settings ADD COLUMN default_timer_mins INTEGER NOT NULL DEFAULT 25;
";

/// Rebuild `tasks` with AUTOINCREMENT so deleted ids are never reused, plus a delete trigger
/// that clears stale toast log rows. Applied with `foreign_keys=OFF` outside the transaction.
pub(crate) const SCHEMA_V8: &str = "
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
pub(crate) const SCHEMA_V9: &str = "
ALTER TABLE tasks       ADD COLUMN notes TEXT NOT NULL DEFAULT '';
ALTER TABLE recurrences ADD COLUMN notes TEXT NOT NULL DEFAULT '';
";

/// Flat one-level checklist steps for tasks and series templates.
pub(crate) const SCHEMA_V10: &str = "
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
pub(crate) const SCHEMA_V11: &str = "
ALTER TABLE tasks       ADD COLUMN due_time TEXT;
ALTER TABLE recurrences ADD COLUMN due_time TEXT;
";

/// Timed reminders, claim refs, and default offset setting.
pub(crate) const SCHEMA_V12: &str = "
ALTER TABLE tasks ADD COLUMN remind_at         TEXT;
ALTER TABLE tasks ADD COLUMN remind_offset_min INTEGER;
ALTER TABLE recurrences ADD COLUMN remind_offset_min INTEGER;
ALTER TABLE notification_settings ADD COLUMN default_remind_offset_min INTEGER DEFAULT 0;
ALTER TABLE notification_log ADD COLUMN ref TEXT;
CREATE UNIQUE INDEX idx_notification_log_ref ON notification_log(kind, subject_id, ref) WHERE ref IS NOT NULL;
CREATE INDEX idx_tasks_remind ON tasks(remind_at) WHERE remind_at IS NOT NULL AND done_at IS NULL;
";

/// External ids for Microsoft To Do (and similar) re-import.
pub(crate) const SCHEMA_V13: &str = "
ALTER TABLE tasks ADD COLUMN ext_source TEXT;
ALTER TABLE tasks ADD COLUMN ext_id TEXT;
CREATE UNIQUE INDEX idx_tasks_ext ON tasks(ext_source, ext_id)
    WHERE ext_source IS NOT NULL AND ext_id IS NOT NULL;
";

/// Generic key/value app settings (e.g. handoff dialog options under key `handoff`).
pub(crate) const SCHEMA_V14: &str = "
CREATE TABLE app_settings (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);
";

/// Audit marker: who created the row (`user` GUI/import, `agent` CLI/MCP). Distinct from `ext_source`.
pub(crate) const SCHEMA_V15: &str = "
ALTER TABLE tasks ADD COLUMN source TEXT NOT NULL DEFAULT 'user'
    CHECK (source IN ('user','agent'));
ALTER TABLE habit_logs ADD COLUMN source TEXT NOT NULL DEFAULT 'user'
    CHECK (source IN ('user','agent'));
ALTER TABLE metric_entries ADD COLUMN source TEXT NOT NULL DEFAULT 'user'
    CHECK (source IN ('user','agent'));
";

/// Agent check-in status. Distinct from human `tasks.notes`.
pub(crate) const SCHEMA_V16: &str = "
ALTER TABLE habit_logs ADD COLUMN note TEXT;
ALTER TABLE tasks ADD COLUMN agent_note TEXT;
";

/// Single-use token on a shown toast so `vector://done|snooze` cannot fire from a guessed id.
pub(crate) const SCHEMA_V17: &str = "
ALTER TABLE notification_log ADD COLUMN token TEXT;
CREATE INDEX idx_notification_log_token ON notification_log(subject_id, token) WHERE token IS NOT NULL;
";

/// Separate snooze token so a Done click cannot reuse the Snooze secret, and vice versa.
pub(crate) const SCHEMA_V18: &str = "
ALTER TABLE notification_log ADD COLUMN snooze_token TEXT;
CREATE INDEX idx_notification_log_snooze_token ON notification_log(subject_id, snooze_token) WHERE snooze_token IS NOT NULL;
";

/// Named agents and the id stored on rows they created. Display name and color are editable.
pub(crate) const SCHEMA_V19: &str = "
CREATE TABLE agents (
    id           INTEGER PRIMARY KEY,
    match_key    TEXT NOT NULL UNIQUE,
    display_name TEXT NOT NULL,
    color        TEXT NOT NULL
);
ALTER TABLE tasks ADD COLUMN source_agent_id INTEGER REFERENCES agents(id);
ALTER TABLE habit_logs ADD COLUMN source_agent_id INTEGER REFERENCES agents(id);
ALTER TABLE metric_entries ADD COLUMN source_agent_id INTEGER REFERENCES agents(id);
";

/// Shown toast tokens stop working after this many hours.
pub const TOAST_TOKEN_TTL_HOURS: i64 = 24 * 7;

/// The newest schema version this build can open.
pub(crate) const LATEST_VERSION: i64 = 19;
