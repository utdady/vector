//! App shell: state, cached view data and the keyboard model.
//! Window chrome lives in chrome; shortcuts in keys.
//! The database is only queried at startup, after a mutation, or when the date rolls over,
//! so an idle frame does no I/O.

mod chrome;
mod keys;

use chrono::{Local, NaiveDate, NaiveDateTime, NaiveTime};
use eframe::egui;

use crate::db::Db;
use crate::models::*;
use crate::notify::{self, HabitSnap, Notification, PlanInput, Settings as NotifySettings, TaskSnap};
use crate::toast;
use crate::ui::overlay::Overlay;
use crate::update::{self, Available, CheckState};
use crate::{theme, timer, ui};
use std::sync::mpsc::{self, Receiver};

type UpdateCheckRx = Receiver<(bool, Result<Option<Available>, String>)>;

pub fn now_iso() -> String {
    Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Dashboard,
    Inbox,
    Today,
    Goals,
    Data,
    Settings,
}

impl Screen {
    fn label(self) -> &'static str {
        match self {
            Screen::Dashboard => "Dashboard",
            Screen::Inbox => "Inbox",
            Screen::Today => "Today",
            Screen::Goals => "Goals",
            Screen::Data => "Data",
            Screen::Settings => "Settings",
        }
    }
}

// ---------- Cached view data ----------

pub struct MetricView {
    pub metric: Metric,
    pub entries: Vec<MetricEntry>,
    pub latest: Option<f64>,
}

pub struct GoalView {
    pub goal: Goal,
    pub progress: Option<f64>,
    pub milestones: Vec<Milestone>,
    pub metrics: Vec<MetricView>,
}

pub struct HabitView {
    pub habit: Habit,
    pub logged_today: bool,
    pub week_count: i64,
}

pub struct Cache {
    pub today: NaiveDate,
    /// The user's areas in creation order.
    pub areas: Vec<String>,
    pub goals: Vec<GoalView>,
    /// All open tasks plus tasks completed today.
    pub tasks: Vec<Task>,
    pub habits: Vec<HabitView>,
    pub recurrences: Vec<Recurrence>,
    pub daily: DailyLog,
    /// The running task timer, if any.
    pub timer: Option<ActiveTimer>,
    /// Focus time recorded today, in seconds (excludes the running timer).
    pub focus_secs: i64,
    /// Agents that have written to this database, for task pills and Settings.
    pub agents: Vec<crate::models::Agent>,
}

impl Cache {
    fn empty(today: NaiveDate) -> Cache {
        Cache {
            today,
            areas: Vec::new(),
            goals: Vec::new(),
            tasks: Vec::new(),
            habits: Vec::new(),
            recurrences: Vec::new(),
            daily: DailyLog { date: today.to_string(), ..Default::default() },
            timer: None,
            focus_secs: 0,
            agents: Vec::new(),
        }
    }

    fn load(db: &Db, today: NaiveDate) -> rusqlite::Result<Cache> {
        let progress = db.goal_progress_all()?;
        let mut goals = Vec::new();
        for goal in db.list_goals()? {
            let mut metrics = Vec::new();
            for metric in db.list_metrics(goal.id)? {
                metrics.push(MetricView {
                    entries: db.list_entries(metric.id)?,
                    latest: db.latest_value(metric.id)?,
                    metric,
                });
            }
            goals.push(GoalView {
                progress: progress.get(&goal.id).copied().flatten(),
                milestones: db.list_milestones(goal.id)?,
                metrics,
                goal,
            });
        }
        let habits = db
            .list_habit_checkins(today)?
            .into_iter()
            .map(|checkin| HabitView {
                logged_today: checkin.logged_today,
                week_count: checkin.week_count,
                habit: checkin.habit,
            })
            .collect();
        let tasks = db.list_cache_tasks(today)?;
        let today_s = today.to_string();
        Ok(Cache {
            today,
            areas: db.list_areas()?,
            goals,
            tasks,
            habits,
            recurrences: db.list_recurrences()?,
            daily: db.get_daily_log(today)?.unwrap_or_else(|| DailyLog { date: today_s, ..Default::default() }),
            timer: db.active_timer()?,
            focus_secs: db.focus_seconds(today)?,
            agents: db.list_agents()?,
        })
    }

    /// Tasks shown on Today: open tasks due today or overdue, undated tasks that belong to a
    /// goal, plus those done today. Undated tasks without a goal wait in the Inbox.
    pub fn today_tasks(&self) -> Vec<&Task> {
        let today = self.today.to_string();
        self.tasks
            .iter()
            .filter(|t| match (&t.done_at, &t.due_date) {
                (Some(_), _) => true,
                (None, Some(d)) => d.as_str() <= today.as_str(),
                (None, None) => t.goal_id.is_some(),
            })
            .collect()
    }

    /// One-off (or detached) open tasks due after today — stored rows only.
    pub fn upcoming_one_offs(&self) -> Vec<&Task> {
        let today = self.today.to_string();
        let mut v: Vec<_> = self
            .tasks
            .iter()
            .filter(|t| {
                t.done_at.is_none()
                    && t.due_date.as_deref().is_some_and(|d| d > today.as_str())
                    && (t.recurrence_id.is_none() || t.detached)
            })
            .collect();
        v.sort_by_key(|t| t.due_date.as_deref().unwrap_or("").to_string());
        v
    }

    /// Next date per active series, computed from the rule (nothing stored until due / lead).
    pub fn upcoming_series_previews(&self) -> Vec<UpcomingSeriesPreview> {
        let mut out = Vec::new();
        for r in &self.recurrences {
            if r.paused {
                continue;
            }
            let Ok(rule) = serde_json::from_str::<crate::recur::Rule>(&r.rule_json) else { continue };
            let Ok(start) = NaiveDate::parse_from_str(&r.start_date, "%Y-%m-%d") else { continue };
            // If lead_days > 0, a stored future instance may already exist — still show computed next.
            let Some(next) = crate::recur::next_after(&rule, start, self.today) else { continue };
            if let Some(end) = r.end_date.as_deref().and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()) {
                if next > end {
                    continue;
                }
            }
            out.push(UpcomingSeriesPreview {
                recurrence_id: r.id,
                title: r.title.clone(),
                next_due: next,
                freq: crate::recur::frequency_label(&rule),
            });
        }
        out.sort_by_key(|p| p.next_due);
        out
    }

    /// Open tasks waiting in Inbox (triage first, then due today / overdue) for keyboard selection.
    pub fn inbox_tasks(&self) -> Vec<&Task> {
        let mut v = self.inbox_triage_tasks();
        v.extend(self.inbox_due_tasks());
        v
    }

    /// Unscheduled open tasks (no goal, no date) — Inbox "To triage".
    pub fn inbox_triage_tasks(&self) -> Vec<&Task> {
        self.tasks.iter().filter(|t| t.done_at.is_none() && t.goal_id.is_none() && t.due_date.is_none()).collect()
    }

    /// Open tasks due today or overdue — Inbox "Due today".
    pub fn inbox_due_tasks(&self) -> Vec<&Task> {
        let today = self.today.to_string();
        self.tasks
            .iter()
            .filter(|t| t.done_at.is_none() && t.due_date.as_deref().is_some_and(|d| d <= today.as_str()))
            .collect()
    }
}

/// Computed Upcoming row for a recurring series (not a stored task yet).
#[derive(Clone, Debug)]
pub struct UpcomingSeriesPreview {
    pub recurrence_id: i64,
    pub title: String,
    pub next_due: NaiveDate,
    pub freq: String,
}

impl Cache {
    /// `(done, total)` over today's tasks only.
    pub fn today_progress(&self) -> (usize, usize) {
        let tasks = self.today_tasks();
        let done = tasks.iter().filter(|t| t.done_at.is_some()).count();
        (done, tasks.len())
    }

    /// `(done, total)` over today's tasks plus habits logged today.
    pub fn day_completeness(&self) -> (usize, usize) {
        let tasks = self.today_tasks();
        let done = tasks.iter().filter(|t| t.done_at.is_some()).count()
            + self.habits.iter().filter(|h| h.logged_today).count();
        (done, tasks.len() + self.habits.len())
    }

    /// Goal indices (into `goals`) matching the area filter.
    pub fn goal_indices(&self, area: Option<&str>) -> Vec<usize> {
        (0..self.goals.len()).filter(|&i| area.is_none_or(|a| self.goals[i].goal.category == a)).collect()
    }
}

// ---------- App ----------

/// Editable copy of today's daily log, so text fields keep their content between frames.
#[derive(Default)]
pub struct Draft {
    pub effort: i64,
    pub effort_touched: bool,
    pub high: String,
    pub low: String,
}

impl Draft {
    fn from_log(log: &DailyLog) -> Draft {
        Draft {
            effort: log.effort_pct.unwrap_or(0),
            effort_touched: false,
            high: log.high_point.clone().unwrap_or_default(),
            low: log.low_point.clone().unwrap_or_default(),
        }
    }

    /// The log this draft would store over `stored`. An effort of 0 isn't recorded just
    /// because a text field was edited.
    pub fn to_log(&self, stored: &DailyLog) -> DailyLog {
        let text = |s: &str| {
            let s = s.trim();
            (!s.is_empty()).then(|| s.to_string())
        };
        DailyLog {
            date: stored.date.clone(),
            effort_pct: (self.effort_touched || stored.effort_pct.is_some()).then_some(self.effort),
            high_point: text(&self.high),
            low_point: text(&self.low),
            stress: stored.stress.clone(),
            action: stored.action.clone(),
        }
    }
}

/// Editable copy of the selected goal's text fields and start date (Goals screen).
#[derive(Default)]
pub struct GoalDraft {
    pub goal_id: i64,
    /// Set after every reload so the draft is rebuilt from the cache before the next draw.
    pub stale: bool,
    pub problem: String,
    pub root_cause: String,
    pub design: String,
    pub start: String,
    pub start_err: Option<String>,
    /// Set by Enter on the Goals screen: expand the framework section and focus its first field.
    pub open_framework: bool,
}

impl GoalDraft {
    pub fn from_goal(g: &Goal) -> GoalDraft {
        GoalDraft {
            goal_id: g.id,
            stale: false,
            problem: g.problem.clone().unwrap_or_default(),
            root_cause: g.root_cause.clone().unwrap_or_default(),
            design: g.design.clone().unwrap_or_default(),
            start: g.start_date.clone().unwrap_or_default(),
            start_err: None,
            open_framework: false,
        }
    }

    /// True when inline Goals-screen fields differ from the cached goal (unsaved edits).
    pub fn differs_from(&self, g: &Goal) -> bool {
        if self.goal_id != g.id {
            return false;
        }
        let text = |s: &str| {
            let s = s.trim();
            (!s.is_empty()).then(|| s.to_string())
        };
        text(&self.problem) != g.problem
            || text(&self.root_cause) != g.root_cause
            || text(&self.design) != g.design
            || self.start.trim() != g.start_date.as_deref().unwrap_or("")
            || self.start_err.is_some()
    }
}

/// Snapshot of a recently deleted task for the bottom-bar Undo toast.
pub struct DeletedTask {
    pub task: Task,
    pub steps: Vec<TaskStep>,
    pub deleted_at: std::time::Instant,
}

/// How long the bottom-bar Undo banner stays available after deleting a task.
pub const UNDO_DURATION: std::time::Duration = std::time::Duration::from_secs(5);

pub struct App {
    pub db: Db,
    pub cache: Cache,
    pub screen: Screen,
    /// Index into the current screen's list (Today tasks, or goals on the Goals screen).
    pub selected: Option<usize>,
    /// Set by keyboard navigation so the selected row scrolls into view once.
    pub scroll_to_selected: bool,
    pub draft: Draft,
    pub goal_draft: GoalDraft,
    /// Goals screen shows only this area's goals when set.
    pub area_filter: Option<String>,
    /// Metric whose chart is shown on the Goals screen (by id; first metric when unset).
    pub metric_sel: Option<i64>,
    pub data: ui::data::DataState,
    pub settings: ui::settings::SettingsState,
    pub overlay: Overlay,
    /// In-app notification queue (highest-ranked pending item).
    pub notice: Option<Notification>,
    /// Unread count for sidebar badge.
    pub notice_unread: usize,
    pub notify_settings: NotifySettings,
    /// True after the running timer's target chime has fired (reset when timer changes).
    pub timer_chime_played: bool,
    /// The last failed operation; cleared by the next successful one.
    pub error: Option<String>,
    /// Recently deleted task offered in the footer Undo bar for 5 seconds.
    pub undo_delete: Option<DeletedTask>,
    /// Problem found at startup (e.g. running on an in-memory database); stays for the session.
    pub warning: Option<String>,
    /// The database couldn't be opened: a blocking screen replaces the app until the user retries,
    /// quits, or chooses to continue on a scratch database.
    blocked: bool,
    /// Pinned windows sink behind other windows whenever they lose focus.
    pub pinned: bool,
    /// Compact "My Day" view: today's tasks only, always on top. Separate from pin-to-background.
    pub focus_mode: bool,
    /// Inner size before entering focus mode, restored on exit.
    full_inner: Option<egui::Vec2>,
    /// Outer position before entering focus mode, restored on exit (compact snaps to the right).
    full_outer: Option<egui::Pos2>,
    /// eframe persistence can restore a compact rect after quit; first frames clamp / re-snap.
    geom_ready: bool,
    was_focused: bool,
    /// Once we have logged a close request to `sessions.log`, stay quiet.
    close_logged: bool,
    /// Opt-in GitHub update checks (Stage 1: notice only).
    pub update_check_enabled: bool,
    pub update_check: CheckState,
    update_rx: Option<UpdateCheckRx>,
    /// Quiet launch check attempted once this session.
    update_quiet_tried: bool,
    /// Last seen `PRAGMA data_version` (bumps when another connection writes).
    last_data_version: i64,
    /// Throttle for external DB change polls while focused.
    last_external_poll: std::time::Instant,
}

/// How often to re-read `PRAGMA data_version` while the window is focused.
const EXTERNAL_DB_POLL: std::time::Duration = std::time::Duration::from_millis(1500);

/// Whether an external `data_version` bump should trigger [`App::reload`].
pub(crate) fn should_reload_for_external(version_changed: bool, overlay_open: bool, goal_draft_dirty: bool) -> bool {
    version_changed && !overlay_open && !goal_draft_dirty
}

/// Storage key for `App::pinned`.
pub const PINNED_KEY: &str = "pinned";

/// Storage key for `App::focus_mode`.
pub const FOCUS_KEY: &str = "focus_mode";
/// Last full-view inner size — eframe's window rect is the compact size if we quit from My Day.
pub const FULL_W_KEY: &str = "full_w";
pub const FULL_H_KEY: &str = "full_h";
pub const FULL_X_KEY: &str = "full_x";
pub const FULL_Y_KEY: &str = "full_y";

/// Default minimum for the full app. Focus mode temporarily lowers this so 380px can stick.
pub const FULL_MIN: [f32; 2] = [900.0, 560.0];
const FOCUS_MIN: [f32; 2] = [320.0, 400.0];
const FOCUS_SIZE: [f32; 2] = [380.0, 560.0];
const COMPACT_MARGIN: f32 = 16.0;

/// Top-right of the monitor (Microsoft To Do compact sits on the right, not the left).
pub fn compact_right_pos(monitor: egui::Vec2, size: egui::Vec2, margin: f32) -> egui::Pos2 {
    egui::pos2((monitor.x - size.x - margin).max(margin), margin)
}

/// Windows draws its own caption buttons and resize edges on a borderless window. macOS and
/// Linux keep the native frame (winit can't start an edge-resize drag everywhere), so the
/// in-app bar there only holds the logo, search and the app's own buttons.
pub const CUSTOM_CHROME: bool = cfg!(windows);

fn screen_from_env() -> Screen {
    match std::env::var("VECTOR_SCREEN").unwrap_or_default().to_ascii_lowercase().as_str() {
        "dashboard" | "1" => Screen::Dashboard,
        "inbox" | "2" => Screen::Inbox,
        "goals" | "4" => Screen::Goals,
        "data" | "5" => Screen::Data,
        "settings" | "6" => Screen::Settings,
        _ => Screen::Today,
    }
}

impl App {
    pub fn new(db: Db, startup_warning: Option<String>) -> App {
        let today = Local::now().date_naive();
        let mut app = App {
            cache: Cache::empty(today),
            db,
            screen: screen_from_env(),
            selected: None,
            scroll_to_selected: false,
            draft: Draft::default(),
            goal_draft: GoalDraft { stale: true, ..Default::default() },
            area_filter: None,
            metric_sel: None,
            data: ui::data::DataState::default(),
            settings: ui::settings::SettingsState::default(),
            overlay: Overlay::None,
            notice: None,
            notice_unread: 0,
            notify_settings: NotifySettings::default(),
            timer_chime_played: false,
            error: None,
            undo_delete: None,
            blocked: startup_warning.is_some(),
            warning: startup_warning,
            pinned: false,
            focus_mode: false,
            full_inner: None,
            full_outer: None,
            geom_ready: false,
            was_focused: true,
            close_logged: false,
            update_check_enabled: false,
            update_check: CheckState::Idle,
            update_rx: None,
            update_quiet_tried: false,
            last_data_version: 0,
            last_external_poll: std::time::Instant::now(),
        };
        app.last_data_version = app.db.data_version().unwrap_or(0);
        app.reload();
        app.update_check_enabled = update::load_enabled(&app.db);
        app
    }

    /// Poll for DB writes from CLI/MCP/other processes. Skips reload while an overlay is open
    /// so mid-edit drafts are not wiped; the bump is picked up on the next poll after close.
    pub(crate) fn poll_external_db_changes(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let focus_regained = focused && !self.was_focused;
        if focused {
            // Wake often enough to notice external writers without spinning every frame.
            ctx.request_repaint_after(EXTERNAL_DB_POLL);
        }
        if !focused {
            return;
        }
        let due = focus_regained || self.last_external_poll.elapsed() >= EXTERNAL_DB_POLL;
        if !due {
            return;
        }
        self.last_external_poll = std::time::Instant::now();
        let Ok(v) = self.db.data_version() else { return };
        let changed = v != self.last_data_version;
        let overlay_open = !matches!(self.overlay, Overlay::None);
        let goal_draft_dirty = self
            .cache
            .goals
            .iter()
            .find(|g| g.goal.id == self.goal_draft.goal_id)
            .is_some_and(|g| self.goal_draft.differs_from(&g.goal));
        if !should_reload_for_external(changed, overlay_open, goal_draft_dirty) {
            return;
        }
        self.last_data_version = v;
        self.reload();
    }

    /// Persist the opt-in toggle and clear a stale error when turning off.
    pub fn set_update_check_enabled(&mut self, on: bool) {
        self.update_check_enabled = on;
        let _ = update::save_enabled(&self.db, on);
        // Keep Available / UpToDate so the last result remains visible until the next check.
        if !on && matches!(self.update_check, CheckState::Error(_)) {
            self.update_check = CheckState::Idle;
        }
        // Allow a quiet check this session once the user opts in (still respects 24h stamp).
        if on {
            self.update_quiet_tried = false;
        }
    }

    /// Manual "Check now" — only when opt-in is on; surfaces errors in Settings.
    pub fn request_update_check(&mut self, ctx: &egui::Context) {
        if !self.update_check_enabled {
            return;
        }
        self.spawn_update_check(ctx, true);
    }

    fn spawn_update_check(&mut self, ctx: &egui::Context, manual: bool) {
        if self.update_rx.is_some() {
            return;
        }
        self.update_check = CheckState::Checking;
        let (tx, rx) = mpsc::channel();
        self.update_rx = Some(rx);
        let current = env!("CARGO_PKG_VERSION").to_string();
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new().name("vector-update".into()).spawn(move || {
            let result = update::check_for_update(&current);
            let _ = tx.send((manual, result));
            ctx.request_repaint();
        });
    }

    /// Poll the background check; start a quiet launch check when due.
    pub fn poll_update_check(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.update_rx {
            match rx.try_recv() {
                Ok((manual, result)) => {
                    self.update_rx = None;
                    match result {
                        Ok(Some(avail)) => {
                            let _ = update::save_last_check_now(&self.db);
                            self.update_check = CheckState::Available(avail);
                        }
                        Ok(None) => {
                            let _ = update::save_last_check_now(&self.db);
                            self.update_check = CheckState::UpToDate;
                        }
                        Err(e) => {
                            // Do not stamp failures — quiet checks can retry next launch, and
                            // "Last checked" only reflects a successful response.
                            self.update_check = if manual { CheckState::Error(e) } else { CheckState::Idle };
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.update_rx = None;
                    if matches!(self.update_check, CheckState::Checking) {
                        self.update_check = CheckState::Idle;
                    }
                }
            }
        }

        if self.blocked || self.update_quiet_tried || self.update_rx.is_some() {
            return;
        }
        if update::quiet_check_due(&self.db) {
            self.update_quiet_tried = true;
            self.spawn_update_check(ctx, false);
        } else {
            self.update_quiet_tried = true;
        }
    }

    /// Load the last full-view size/position from eframe storage (used if persistence restored a compact rect).
    pub fn restore_full_geom(&mut self, size: egui::Vec2, pos: Option<(f32, f32)>) {
        self.full_inner = Some(size);
        self.full_outer = pos.map(|(x, y)| egui::pos2(x, y));
    }

    /// Compact My Day: narrow always-on-top window with today's list. Pin and focus are exclusive.
    pub fn set_focus_mode(&mut self, ctx: &egui::Context, on: bool) {
        if on == self.focus_mode {
            return;
        }
        if on {
            let (size, outer) = ctx.input(|i| {
                let v = i.viewport();
                (v.inner_rect.map(|r| r.size()), v.outer_rect.map(|r| r.min))
            });
            // Startup may restore a compact rect (or no rect yet). Keep the saved full geom then.
            if let Some(sz) = size {
                if sz.x + 0.5 >= FULL_MIN[0] && sz.y + 0.5 >= FULL_MIN[1] {
                    self.full_inner = Some(sz);
                    self.full_outer = outer;
                }
            }
            if self.pinned {
                self.pinned = false;
            }
            self.focus_mode = true;
            self.goto(Screen::Today);
            self.apply_compact_viewport(ctx);
        } else {
            self.focus_mode = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(FULL_MIN[0], FULL_MIN[1])));
            let size = self.full_inner.take().unwrap_or(egui::vec2(1180.0, 700.0));
            let size = egui::vec2(size.x.max(FULL_MIN[0]), size.y.max(FULL_MIN[1]));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            if let Some(pos) = self.full_outer.take() {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Title("Vector".into()));
        }
    }

    fn apply_compact_viewport(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
        // Min must drop before InnerSize, or the 900px full-app floor blocks compact width.
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(FOCUS_MIN[0], FOCUS_MIN[1])));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(FOCUS_SIZE[0], FOCUS_SIZE[1])));
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
        ctx.send_viewport_cmd(egui::ViewportCommand::Title("My Day".into()));
        if let Some(mon) = ctx.input(|i| i.viewport().monitor_size) {
            let pos = compact_right_pos(mon, egui::vec2(FOCUS_SIZE[0], FOCUS_SIZE[1]), COMPACT_MARGIN);
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
        }
    }

    /// Persistence may restore a My Day rect while the UI is full (or the reverse). Clamp on the
    /// first frames once the viewport reports a size.
    fn apply_startup_geometry(&mut self, ctx: &egui::Context) {
        if self.geom_ready {
            return;
        }
        let (size, monitor) = ctx.input(|i| {
            let v = i.viewport();
            (v.inner_rect.map(|r| r.size()), v.monitor_size)
        });
        let Some(size) = size else {
            return;
        };
        if self.focus_mode {
            self.apply_compact_viewport(ctx);
            if monitor.is_some() {
                self.geom_ready = true;
            }
        } else {
            if size.x + 0.5 < FULL_MIN[0] || size.y + 0.5 < FULL_MIN[1] {
                let restore = self.full_inner.unwrap_or(egui::vec2(1180.0, 700.0));
                let restore = egui::vec2(restore.x.max(FULL_MIN[0]), restore.y.max(FULL_MIN[1]));
                ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(FULL_MIN[0], FULL_MIN[1])));
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(restore));
                if let Some(pos) = self.full_outer {
                    ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
                }
            }
            self.geom_ready = true;
        }
    }

    /// Saves today's typed-but-unsaved text and effort before the cache replaces the draft.
    /// Returns whether anything was written.
    pub fn flush_draft(&mut self) -> bool {
        let log = self.draft.to_log(&self.cache.daily);
        if log == self.cache.daily {
            return false;
        }
        match self.db.save_daily_log(&log) {
            Ok(()) => {
                self.cache.daily = log;
                true
            }
            Err(e) => {
                self.error = Some(crate::db::format_db_error(e));
                false
            }
        }
    }

    pub fn reload(&mut self) {
        // Every reload (a mutation, midnight, ...) rebuilds the draft, so keep what was typed.
        self.flush_draft();
        let today = Local::now().date_naive();
        if let Err(e) = self.db.generate_recurrences(today) {
            self.error = Some(format!("Could not generate recurring tasks: {}", crate::db::format_db_error(e)));
        }
        if let Ok(s) = self.db.notification_settings() {
            self.notify_settings = s;
        }
        match Cache::load(&self.db, today) {
            Ok(c) => {
                self.draft = Draft::from_log(&c.daily);
                self.goal_draft.stale = true;
                self.cache = c;
            }
            Err(e) => self.error = Some(format!("Could not load data: {}", crate::db::format_db_error(e))),
        }
        // An area can disappear (deleted or renamed elsewhere); fall back to all goals.
        if self.area_filter.as_ref().is_some_and(|a| !self.cache.areas.contains(a)) {
            self.area_filter = None;
        }
        if self.screen == Screen::Goals {
            let visible = self.cache.goal_indices(self.area_filter.as_deref());
            if !self.selected.is_some_and(|s| visible.contains(&s)) {
                self.selected = visible.first().copied();
            }
        } else {
            let n = self.list_len();
            if self.selected.is_some_and(|s| s >= n) {
                self.selected = n.checked_sub(1);
            }
        }
        self.refresh_notifications(false);
        // Mutations (add/edit remind) go through reload — reschedule so we don't wait up to ~1h.
        self.schedule_wake_async();
    }

    /// Compute next wake and hand it to the coalescing scheduler (does not block on `schtasks`).
    pub fn schedule_wake_async(&self) {
        let now = Local::now().naive_local();
        let fire = now.format("%Y-%m-%dT%H:%M:%S").to_string();
        let pending: Vec<NaiveDateTime> = self
            .db
            .next_pending_remind_at(&fire)
            .ok()
            .flatten()
            .and_then(|s| NaiveDateTime::parse_from_str(&s, "%Y-%m-%dT%H:%M:%S").ok())
            .into_iter()
            .collect();
        let wake = notify::next_wake_with(now, &self.notify_settings, &pending);
        toast::request_wake(wake);
    }

    /// Recompute in-app notices. `window_focused` suppresses when the window has focus.
    pub fn refresh_notifications(&mut self, window_focused: bool) {
        let now = Local::now().naive_local();
        let today = now.date();
        let shown = self.db.notification_shown_today(today).unwrap_or_default();
        let input = PlanInput {
            tasks: self
                .cache
                .tasks
                .iter()
                .map(|t| TaskSnap {
                    id: t.id,
                    title: t.title.clone(),
                    due_date: t.due_date.as_deref().and_then(|s| s.parse().ok()),
                    done: t.done_at.is_some(),
                    priority: t.priority.clone(),
                    snooze_until: t
                        .snooze_until
                        .as_deref()
                        .and_then(|s| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok()),
                    due_time: t.due_time.as_deref().and_then(|s| NaiveTime::parse_from_str(s, "%H:%M").ok()),
                    remind_at: t
                        .remind_at
                        .as_deref()
                        .and_then(|s| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok()),
                    step_done: t.step_done,
                    step_total: t.step_total,
                })
                .collect(),
            habits: self
                .cache
                .habits
                .iter()
                .map(|h| HabitSnap {
                    id: h.habit.id,
                    name: h.habit.name.clone(),
                    target_per_week: h.habit.target_per_week,
                    week_count: h.week_count,
                    logged_today: h.logged_today,
                })
                .collect(),
            effort_logged: self.cache.daily.effort_pct.is_some(),
            timer_running_since: self.cache.timer.as_ref().map(|t| t.started),
            shown_today: shown,
            claimed_reminders: Vec::new(),
            focus_session_active: self.cache.timer.is_some() && self.focus_mode,
            window_focused,
        };
        #[allow(unused_mut)] // mutated on non-Windows for in-app reminders
        let mut notes = notify::plan(&input, now, &self.notify_settings);
        // Non-Windows: surface due reminders in the in-app banner (no OS toast path).
        #[cfg(not(windows))]
        if !(self.cache.timer.is_some() && self.focus_mode) {
            let fire = now.format("%Y-%m-%dT%H:%M:%S").to_string();
            if let Ok(due) = self.db.list_due_reminders(&fire) {
                for (id, ref_key) in notify::expired_reminders(&due, now) {
                    let _ = self.db.claim_reminder(id, ref_key, &fire);
                }
                let reminders = notify::plan_reminders(&due, now, &self.notify_settings, &[]);
                for n in &reminders {
                    if let (Some(id), Some(ref_key)) = (n.subject_id, n.ref_key.as_deref()) {
                        let _ = self.db.claim_reminder(id, ref_key, &fire);
                    }
                }
                notes.splice(0..0, reminders);
            }
        }
        self.notice_unread = notes.len();
        self.notice = notes.into_iter().next();
    }

    /// Ask egui to wake before the next pending reminder (non-Windows banner path).
    pub fn request_reminder_repaint(&self, ctx: &egui::Context) {
        let now = Local::now().naive_local();
        if let Some(next) = self
            .cache
            .tasks
            .iter()
            .filter_map(|t| t.remind_at.as_deref())
            .filter_map(|s| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok())
            .filter(|t| *t > now)
            .min()
        {
            let wait = (next - now).to_std().unwrap_or(std::time::Duration::from_secs(60));
            ctx.request_repaint_after(wait.min(std::time::Duration::from_secs(3600)));
        }
    }

    pub fn dismiss_notice(&mut self, action: &str) {
        if let Some(n) = self.notice.take() {
            let fire = Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
            let _ = self.db.log_notification(n.kind, n.subject_id, &fire, action);
            self.notice_unread = self.notice_unread.saturating_sub(1);
        }
    }

    /// Runs a mutation, surfaces any error, and refreshes the cache.
    pub fn run(&mut self, f: impl FnOnce(&Db) -> rusqlite::Result<()>) {
        self.error = f(&self.db).err().map(crate::db::format_db_error);
        self.reload();
    }

    /// Rows in the current screen's keyboard list (Goals is handled via `goal_indices`).
    fn list_len(&self) -> usize {
        match self.screen {
            // Habits then goals.
            Screen::Dashboard => self.cache.habits.len() + self.cache.goals.len(),
            Screen::Inbox => self.cache.inbox_tasks().len(),
            // Today's keyboard list is its tasks followed by visible upcoming rows (grouped).
            Screen::Today => self.cache.today_tasks().len() + self.upcoming_visible().len(),
            Screen::Goals => self.cache.goal_indices(self.area_filter.as_deref()).len(),
            Screen::Data | Screen::Settings => 0,
        }
    }

    /// Upcoming keyboard/selection rows: stored one-offs only (series previews are display-only).
    pub fn upcoming_visible(&self) -> Vec<&Task> {
        self.cache.upcoming_one_offs()
    }

    /// Switches screen (clearing any area filter) and selects the first row on Goals.
    pub fn goto(&mut self, screen: Screen) {
        self.screen = screen;
        self.area_filter = None;
        self.selected = if screen == Screen::Goals && !self.cache.goals.is_empty() { Some(0) } else { None };
    }

    /// Shows only one area's goals.
    pub fn open_area(&mut self, name: &str) {
        self.goto(Screen::Goals);
        self.area_filter = Some(name.to_string());
        self.selected = self.cache.goal_indices(Some(name)).first().copied();
    }

    fn move_selection(&mut self, delta: isize) {
        // On Goals `selected` indexes all goals, so move within the visible subset.
        let visible = (self.screen == Screen::Goals).then(|| self.cache.goal_indices(self.area_filter.as_deref()));
        let n = visible.as_ref().map_or_else(|| self.list_len(), Vec::len) as isize;
        if n == 0 {
            self.selected = None;
            return;
        }
        let pos = match &visible {
            Some(v) => self.selected.and_then(|s| v.iter().position(|&i| i == s)),
            None => self.selected,
        };
        let start = pos.map_or(if delta > 0 { -1 } else { n }, |s| s as isize);
        let next = (start + delta).clamp(0, n - 1) as usize;
        self.selected = Some(visible.map_or(next, |v| v[next]));
        self.scroll_to_selected = true;
    }

    /// The task under the cursor on Today or Inbox.
    fn selected_task(&self) -> Option<&Task> {
        let sel = self.selected?;
        match self.screen {
            Screen::Today => {
                let today = self.cache.today_tasks();
                match sel.checked_sub(today.len()) {
                    None => today.get(sel).copied(),
                    Some(i) => self.upcoming_visible().get(i).copied(),
                }
            }
            Screen::Inbox => self.cache.inbox_tasks().get(sel).copied(),
            _ => None,
        }
    }

    /// Mark a task done/undone. Completing the timed task opens the save/discard dialog
    /// (same as deleting a timed task).
    pub fn complete_task(&mut self, id: i64, done: bool) {
        let timing = done && self.cache.timer.as_ref().is_some_and(|t| t.task_id == Some(id));
        let now = now_iso();
        self.run(|db| db.set_task_done(id, done.then_some(now.as_str())));
        if timing {
            self.open_stop_timer();
        }
    }

    /// Delete a task and stage an Undo snapshot for [`UNDO_DURATION`].
    pub fn delete_task_with_undo(&mut self, id: i64) {
        let timing = self.cache.timer.as_ref().is_some_and(|t| t.task_id == Some(id));
        let snapshot = self.cache.tasks.iter().find(|t| t.id == id).cloned().map(|task| {
            let steps = self.db.list_task_steps(id).unwrap_or_default();
            DeletedTask { task, steps, deleted_at: std::time::Instant::now() }
        });
        self.run(|db| db.delete_task(id));
        if self.error.is_none() {
            self.undo_delete = snapshot;
        }
        if timing {
            self.open_stop_timer();
        }
    }

    /// Restore the staged deleted task (from the footer Undo button or Ctrl/Cmd+Z).
    pub fn undo_delete_task(&mut self) {
        let Some(deleted) = self.undo_delete.take() else { return };
        self.run(|db| db.restore_task(&deleted.task, &deleted.steps).map(|_| ()));
    }

    fn toggle_selected(&mut self) {
        if self.screen == Screen::Dashboard {
            let Some(sel) = self.selected else { return };
            if let Some(h) = self.cache.habits.get(sel) {
                let id = h.habit.id;
                let today = self.cache.today;
                self.run(|db| db.toggle_habit(id, today).map(|_| ()));
            }
            return;
        }
        let Some((id, done)) = self.selected_task().map(|t| (t.id, t.done_at.is_some())) else { return };
        self.complete_task(id, !done);
    }

    /// Enter: reopen the selected task in quick add, or expand the selected goal's framework.
    fn enter_selected(&mut self) {
        if self.screen == Screen::Dashboard {
            let Some(sel) = self.selected else { return };
            let habit_n = self.cache.habits.len();
            if let Some(gi) = sel.checked_sub(habit_n) {
                if gi < self.cache.goals.len() {
                    self.goto(Screen::Goals);
                    self.selected = Some(gi);
                    self.scroll_to_selected = true;
                }
            }
            return;
        }
        if self.screen == Screen::Goals {
            self.goal_draft.open_framework = self.selected.is_some();
        } else if let Some(t) = self.selected_task() {
            self.overlay = Overlay::QuickAdd(ui::overlay::QuickAddState::editing(t));
        }
    }

    fn schedule_selected(&mut self) {
        if let Some(t) = self.selected_task() {
            self.overlay = Overlay::Schedule(ui::dialogs::ScheduleState::new(t));
        }
    }

    fn details_selected(&mut self) {
        if let Some(t) = self.selected_task() {
            if let Some(st) = ui::details::DetailsState::open(self, t.id) {
                self.overlay = Overlay::Details(st);
            }
        }
    }

    /// Starts timing a task. Does nothing while another timer is running.
    pub fn start_timer(&mut self, task_id: i64) {
        if self.cache.timer.is_some() {
            return;
        }
        let Some(title) = self.cache.tasks.iter().find(|t| t.id == task_id).map(|t| t.title.clone()) else { return };
        let now = now_iso();
        let target = (self.notify_settings.default_timer_mins as i64).saturating_mul(60);
        self.timer_chime_played = false;
        self.run(|db| db.start_timer(Some(task_id), &title, &now, Some(target)));
    }

    /// Opens the dialog that saves or discards the running timer.
    pub fn open_stop_timer(&mut self) {
        if let Some(t) = &self.cache.timer {
            let secs = timer::elapsed_secs(t.started, Local::now().naive_local());
            self.overlay = Overlay::StopTimer(ui::dialogs::StopTimerState::new(t, secs));
        }
    }

    /// T: stop the running timer, or start one on the selected task.
    fn toggle_timer(&mut self) {
        if self.cache.timer.is_some() {
            self.open_stop_timer();
        } else if let Some(id) = self.selected_task().map(|t| t.id) {
            self.start_timer(id);
        }
    }

    /// N: a new goal on the Goals screen, a new task everywhere else.
    fn new_item(&mut self) {
        self.overlay = if self.screen == Screen::Goals {
            let area = self.area_filter.clone().or_else(|| self.cache.areas.first().cloned()).unwrap_or_default();
            Overlay::NewGoal(ui::dialogs::NewGoalState::new(&area))
        } else {
            Overlay::QuickAdd(ui::overlay::QuickAddState::new())
        };
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.close_logged {
            let (closing, minimized) = ctx.input(|i| {
                let v = i.viewport();
                (v.close_requested(), v.minimized.unwrap_or(false))
            });
            if closing {
                self.close_logged = true;
                crate::log_session("close_requested", &format!("minimized={minimized}"));
            }
        }
        // One timed repaint at midnight; refresh when the date has changed.
        theme::repaint_at_midnight(ctx);
        self.poll_update_check(ctx);
        if Local::now().date_naive() != self.cache.today {
            self.reload();
        }
        // A running timer repaints once a second; chime + stop when the target elapses.
        if let Some(t) = self.cache.timer.clone() {
            let now = Local::now().naive_local();
            let wait = timer::ms_to_next_tick(t.started, now);
            ctx.request_repaint_after(std::time::Duration::from_millis(wait));
            if let Some(target) = t.target_secs {
                let elapsed = timer::elapsed_secs(t.started, now);
                if elapsed >= target && !self.timer_chime_played {
                    self.timer_chime_played = true;
                    if self.notify_settings.sound_enabled {
                        crate::toast::play_chime();
                    }
                    if !matches!(self.overlay, Overlay::StopTimer(_)) {
                        self.open_stop_timer();
                    }
                }
            }
        } else {
            self.timer_chime_played = false;
        }
        self.request_reminder_repaint(ctx);
        if let Some(u) = &self.undo_delete {
            let elapsed = u.deleted_at.elapsed();
            if elapsed >= UNDO_DURATION {
                self.undo_delete = None;
            } else {
                ctx.request_repaint_after(UNDO_DURATION - elapsed);
            }
        }
        // Before sync_window_level updates was_focused — detect focus regain for an immediate poll.
        if !self.blocked {
            self.poll_external_db_changes(ctx);
        }
        self.apply_startup_geometry(ctx);
        if !self.focus_mode && self.geom_ready {
            let (size, outer) = ctx.input(|i| {
                let v = i.viewport();
                (v.inner_rect.map(|r| r.size()), v.outer_rect.map(|r| r.min))
            });
            if let Some(sz) = size {
                if sz.x + 0.5 >= FULL_MIN[0] && sz.y + 0.5 >= FULL_MIN[1] {
                    self.full_inner = Some(sz);
                    self.full_outer = outer;
                }
            }
        }
        self.sync_window_level(ctx);
        if !self.blocked {
            self.handle_keys(ctx);
        }
        if CUSTOM_CHROME {
            chrome::resize_edges(ctx);
        }

        self.titlebar(ctx);
        if self.blocked {
            self.overlay = Overlay::None;
            self.blocked_screen(ctx);
            return;
        }
        self.warning_banner(ctx);
        self.notice_banner(ctx);
        self.footer(ctx);
        if !self.focus_mode {
            self.sidebar(ctx);
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::CANVAS)).show(ctx, |ui| {
            if self.focus_mode {
                ui::today::show(self, ui);
            } else {
                match self.screen {
                    Screen::Dashboard => ui::dashboard::show(self, ui),
                    Screen::Inbox => ui::inbox::show(self, ui),
                    Screen::Today => ui::today::show(self, ui),
                    Screen::Goals => ui::goals::show(self, ui),
                    Screen::Data => ui::data::show(self, ui),
                    Screen::Settings => ui::settings::show(self, ui),
                }
            }
        });
        ui::overlay::show(self, ctx);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string(PINNED_KEY, self.pinned.to_string());
        storage.set_string(FOCUS_KEY, self.focus_mode.to_string());
        if let Some(sz) = self.full_inner {
            storage.set_string(FULL_W_KEY, sz.x.to_string());
            storage.set_string(FULL_H_KEY, sz.y.to_string());
        }
        if let Some(pos) = self.full_outer {
            storage.set_string(FULL_X_KEY, pos.x.to_string());
            storage.set_string(FULL_Y_KEY, pos.y.to_string());
        }
        // Esc / backdrop persist via on_close; quitting with the dialog open must too.
        if let Overlay::Handoff(st) = &self.overlay {
            let _ = crate::handoff::save_options(&self.db, st.options());
        } else if let Overlay::Details(st) = &self.overlay {
            let _ = self.db.set_task_notes(st.task_id, &st.notes);
            let normalized = crate::quickadd::normalize_tags(&st.tags);
            let _ =
                self.db.conn.execute("UPDATE tasks SET tags=?1 WHERE id=?2", rusqlite::params![normalized, st.task_id]);
        }
    }

    /// The window rect is restored by eframe; egui's own memory (scroll, open sections) is not.
    fn persist_egui_memory(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_snaps_to_the_right_edge() {
        let pos = compact_right_pos(egui::vec2(1920.0, 1080.0), egui::vec2(380.0, 560.0), 16.0);
        assert_eq!(pos, egui::pos2(1920.0 - 380.0 - 16.0, 16.0));
        let tiny = compact_right_pos(egui::vec2(200.0, 200.0), egui::vec2(380.0, 560.0), 16.0);
        assert_eq!(tiny.x, 16.0);
    }

    fn task(id: i64, goal: Option<i64>, due: Option<&str>, done: Option<&str>) -> Task {
        Task {
            id,
            goal_id: goal,
            milestone_id: None,
            title: format!("t{id}"),
            due_date: due.map(Into::into),
            priority: "medium".into(),
            tags: String::new(),
            done_at: done.map(Into::into),
            recurrence_id: None,
            occurrence_date: None,
            detached: false,
            snooze_until: None,
            notes: String::new(),
            due_time: None,
            remind_at: None,
            remind_offset_min: None,
            step_total: 0,
            step_done: 0,
            ext_source: None,
            ext_id: None,
            source: crate::models::WriteSource::User,
            agent_note: None,
            source_agent_id: None,
        }
    }

    #[test]
    fn external_reload_defers_while_overlay_or_goal_draft_dirty() {
        assert!(should_reload_for_external(true, false, false));
        assert!(!should_reload_for_external(true, true, false));
        assert!(!should_reload_for_external(true, false, true));
        assert!(!should_reload_for_external(false, false, false));
    }

    #[test]
    fn goal_draft_differs_from_detects_unsaved_text() {
        let g = Goal {
            id: 1,
            title: "G".into(),
            category: "A".into(),
            why: None,
            start_date: Some("2026-01-01".into()),
            plan_days: 30,
            problem: Some("p".into()),
            root_cause: None,
            design: None,
            status: "active".into(),
        };
        let mut d = GoalDraft::from_goal(&g);
        assert!(!d.differs_from(&g));
        d.problem = "edited".into();
        assert!(d.differs_from(&g));
        d.problem = "p".into();
        d.start = "2026-02-02".into();
        assert!(d.differs_from(&g));
    }

    #[test]
    fn data_version_bumps_for_other_connection_only() {
        let path = std::env::temp_dir().join(format!("vector_data_ver_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let gui = Db::open(&path).unwrap();
        let v0 = gui.data_version().unwrap();
        gui.add_task(&crate::models::NewTask { title: "self".into(), priority: "medium".into(), ..Default::default() })
            .unwrap();
        assert_eq!(gui.data_version().unwrap(), v0, "own writes must not bump data_version");
        {
            let other = Db::open_cli(&path).unwrap();
            other
                .add_task(&crate::models::NewTask {
                    title: "other".into(),
                    priority: "medium".into(),
                    ..Default::default()
                })
                .unwrap();
        }
        let v1 = gui.data_version().unwrap();
        assert_ne!(v1, v0, "another connection's write must bump data_version");
        drop(gui);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}-wal", path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", path.display()));
    }

    #[test]
    fn completing_timed_task_opens_stop_timer() {
        let mut app = App::new(Db::open_in_memory().unwrap(), None);
        let id = app
            .db
            .add_task(&crate::models::NewTask {
                title: "Write".into(),
                priority: "medium".into(),
                ..Default::default()
            })
            .unwrap();
        app.db.start_timer(Some(id), "Write", "2026-12-09T10:00:00", Some(25 * 60)).unwrap();
        app.reload();
        assert!(app.cache.timer.is_some());
        app.complete_task(id, true);
        assert!(app.cache.tasks.iter().find(|t| t.id == id).unwrap().done_at.is_some());
        assert!(matches!(app.overlay, Overlay::StopTimer(_)), "expected stop-timer dialog");
    }

    #[test]
    fn inbox_and_today_split_tasks() {
        let today: NaiveDate = "2026-12-02".parse().unwrap();
        let mut c = Cache::empty(today);
        c.tasks = vec![
            task(1, None, None, None),                        // triage
            task(2, Some(1), None, None),                     // goal task without a date -> Today only
            task(3, None, Some("2026-12-01"), None),          // overdue -> Today + Inbox due
            task(4, None, Some("2026-12-03"), None),          // future -> Upcoming
            task(5, None, None, Some("2026-12-02T09:00:00")), // done today -> Today
            task(6, None, Some("2026-12-02"), None),          // due today -> Today + Inbox due
        ];
        let ids = |v: Vec<&Task>| v.iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(ids(c.inbox_triage_tasks()), [1]);
        assert_eq!(ids(c.inbox_due_tasks()), [3, 6]);
        assert_eq!(ids(c.inbox_tasks()), [1, 3, 6]);
        assert_eq!(ids(c.today_tasks()), [2, 3, 5, 6]);
        assert_eq!(ids(c.upcoming_one_offs()), [4]);
        assert_eq!(c.today_progress(), (1, 4));
    }

    #[test]
    fn reload_keeps_unsaved_draft_text() {
        let mut app = App::new(Db::open_in_memory().unwrap(), None);
        let rows =
            |app: &App| -> i64 { app.db.conn.query_row("SELECT COUNT(*) FROM daily_logs", [], |r| r.get(0)).unwrap() };
        app.reload(); // an untouched draft writes nothing
        assert_eq!(rows(&app), 0);

        // Typed but never tabbed out of, then something else reloads (a habit toggle, midnight).
        app.draft.high = "  shipped it ".into();
        app.reload();
        assert_eq!(app.cache.daily.high_point.as_deref(), Some("shipped it"));
        assert_eq!(app.draft.high, "shipped it");
        assert_eq!(rows(&app), 1);
    }

    #[test]
    fn error_clears_on_success_but_startup_warning_stays() {
        let mut app = App::new(Db::open_in_memory().unwrap(), Some("in memory".into()));
        app.run(|db| db.conn.execute_batch("SELECT * FROM no_such_table"));
        assert!(app.error.is_some());
        app.run(|_| Ok(()));
        assert!(app.error.is_none());
        assert_eq!(app.warning.as_deref(), Some("in memory"));
    }

    #[test]
    fn a_startup_warning_blocks_the_app_until_dismissed() {
        assert!(App::new(Db::open_in_memory().unwrap(), Some("x".into())).blocked);
        assert!(!App::new(Db::open_in_memory().unwrap(), None).blocked);
    }

    #[test]
    fn ctrl_k_opens_search_and_is_not_left_for_text_fields() {
        let mut app = App::new(Db::open_in_memory().unwrap(), None);
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::Key {
            key: egui::Key::K,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        });
        ctx.begin_pass(raw);
        app.handle_keys(&ctx);
        // A text field handles Ctrl+K as "delete to end of line" unless the chord was consumed.
        let left_over = ctx.input(|i| i.key_pressed(egui::Key::K));
        let _ = ctx.end_pass();
        assert!(matches!(app.overlay, Overlay::Search(_)));
        assert!(!left_over);
    }

    /// Scale microbench: same shape as `bench/gen_template.ps1`, then `generate_recurrences`.
    /// Run: `cargo test --release perf_ -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn perf_cache_load_scales() {
        use std::time::Instant;
        let today = chrono::Local::now().date_naive();
        let cats = ["Career", "Education", "Fitness", "Personal", "Finance", "Social"];
        let prio = ["high", "medium", "low"];
        for (goals, per_goal) in [(10usize, 100usize), (50, 200), (250, 200)] {
            let mut db = Db::open_in_memory().unwrap();
            let t = crate::models::Template {
                version: 2,
                goals: (0..goals)
                    .map(|g| crate::models::TemplateGoal {
                        title: format!("Bench goal {g}"),
                        category: cats[g % cats.len()].into(),
                        why: None,
                        start_date: None,
                        plan_days: 90,
                        problem: None,
                        root_cause: None,
                        design: None,
                        milestones: vec![crate::models::TemplateMilestone { day: 30, title: "Milestone 30".into() }],
                        metrics: vec![crate::models::TemplateMetric {
                            name: format!("Metric {g}"),
                            unit: "u".into(),
                            baseline: Some(0.0),
                            target: 100.0,
                            direction: "up".into(),
                        }],
                        habits: vec![crate::models::TemplateHabit { name: format!("Habit {g}"), target_per_week: 5 }],
                        tasks: (0..per_goal)
                            .map(|i| crate::models::TemplateTask {
                                title: format!("Bench g{g} task {i}"),
                                due_date: Some((today + chrono::Duration::days((i % 90) as i64)).to_string()),
                                priority: Some(prio[i % prio.len()].into()),
                                notes: None,
                                tags: Vec::new(),
                                steps: Vec::new(),
                                due_time: None,
                                remind_at: None,
                            })
                            .collect(),
                    })
                    .collect(),
            };
            crate::template::import(&mut db, &t).unwrap();
            db.generate_recurrences(today).unwrap();
            // Warm up before sampling (first loads pay one-time costs).
            for _ in 0..3 {
                let _ = Cache::load(&db, today).unwrap();
            }
            let mut ms: Vec<f64> = (0..30)
                .map(|_| {
                    let s = Instant::now();
                    let _ = Cache::load(&db, today).unwrap();
                    s.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
            // 30 samples: median is average of indices 14 and 15.
            let median = (ms[14] + ms[15]) / 2.0;
            let p95 = ms[28];
            println!("{} tasks: Cache::load median {:.2} ms, p95 {:.2} ms", goals * per_goal, median, p95);
        }
    }

    /// Same open-task count; large completed history must not inflate `Cache::load`.
    /// Run: `cargo test --release perf_cache_load_ignores_history -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn perf_cache_load_ignores_history() {
        use std::time::Instant;
        let today = chrono::NaiveDate::from_ymd_opt(2026, 6, 15).unwrap();
        let seed = |history: usize| {
            let db = Db::open_in_memory().unwrap();
            for i in 0..80 {
                db.conn
                    .execute(
                        "INSERT INTO tasks (title, priority, due_date) VALUES (?1, 'medium', ?2)",
                        rusqlite::params![format!("open {i}"), today.to_string()],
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
            db
        };
        let light = seed(0);
        let heavy = seed(50_000);
        let median_ms = |db: &Db| {
            let mut ms: Vec<f64> = (0..30)
                .map(|_| {
                    let s = Instant::now();
                    let _ = Cache::load(db, today).unwrap();
                    s.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
            (ms[14] + ms[15]) / 2.0
        };
        let t_light = median_ms(&light);
        let t_heavy = median_ms(&heavy);
        println!("Cache::load light={t_light:.2} ms heavy(50k history)={t_heavy:.2} ms");
        assert!(t_heavy < t_light * 4.0 + 10.0, "history drove Cache::load: light={t_light:.2} heavy={t_heavy:.2}");
    }

    #[test]
    fn delete_task_with_undo_restores_task_and_steps() {
        let db = Db::open_in_memory().unwrap();
        let id = db
            .add_task(&NewTask { title: "Review audit".into(), notes: "Important".into(), ..Default::default() })
            .unwrap();
        db.add_task_step(id, "Check rows").unwrap();
        let mut app = App::new(db, None);
        assert_eq!(app.cache.tasks.len(), 1);

        app.delete_task_with_undo(id);
        assert!(app.cache.tasks.is_empty());
        assert!(app.undo_delete.is_some());

        app.undo_delete_task();
        assert!(app.undo_delete.is_none());
        assert_eq!(app.cache.tasks.len(), 1);
        assert_eq!(app.cache.tasks[0].title, "Review audit");
        assert_eq!(app.cache.tasks[0].notes, "Important");
        assert_eq!(app.cache.tasks[0].step_total, 1);
    }
}
