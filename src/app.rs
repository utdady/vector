//! App shell: state, cached view data, custom window chrome and the keyboard model.
//! The database is only queried at startup, after a mutation, or when the date rolls over,
//! so an idle frame does no I/O.

use chrono::{Local, NaiveDate};
use eframe::egui::{
    self, vec2, Align, Align2, CornerRadius, FontId, Layout, Margin, RichText, Sense, Stroke, Ui, UiBuilder,
};

use crate::db::Db;
use crate::models::*;
use crate::ui::overlay::Overlay;
use crate::{theme, timer, ui};

pub fn now_iso() -> String {
    Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Inbox,
    Today,
    Goals,
    Data,
}

impl Screen {
    fn label(self) -> &'static str {
        match self {
            Screen::Inbox => "Inbox",
            Screen::Today => "Today",
            Screen::Goals => "Goals",
            Screen::Data => "Data",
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
    pub streak: u32,
}

pub struct Cache {
    pub today: NaiveDate,
    /// The user's areas in creation order.
    pub areas: Vec<String>,
    pub goals: Vec<GoalView>,
    /// All open tasks plus tasks completed today.
    pub tasks: Vec<Task>,
    pub habits: Vec<HabitView>,
    pub daily: DailyLog,
    pub weekly_effort: Option<f64>,
    /// The running task timer, if any.
    pub timer: Option<ActiveTimer>,
    /// Focus time recorded today, in seconds (excludes the running timer).
    pub focus_secs: i64,
}

impl Cache {
    fn empty(today: NaiveDate) -> Cache {
        Cache {
            today,
            areas: Vec::new(),
            goals: Vec::new(),
            tasks: Vec::new(),
            habits: Vec::new(),
            daily: DailyLog { date: today.to_string(), ..Default::default() },
            weekly_effort: None,
            timer: None,
            focus_secs: 0,
        }
    }

    fn load(db: &Db, today: NaiveDate) -> rusqlite::Result<Cache> {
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
                progress: db.goal_progress(goal.id)?,
                milestones: db.list_milestones(goal.id)?,
                metrics,
                goal,
            });
        }
        let mut habits = Vec::new();
        for habit in db.list_habits()? {
            habits.push(HabitView {
                logged_today: db.habit_logged(habit.id, today)?,
                week_count: db.habit_week_count(habit.id, today)?,
                streak: db.habit_streak(habit.id, today)?,
                habit,
            });
        }
        let today_s = today.to_string();
        let tasks = db
            .list_tasks(true)?
            .into_iter()
            .filter(|t| t.done_at.as_deref().is_none_or(|d| d.starts_with(&today_s)))
            .collect();
        Ok(Cache {
            today,
            areas: db.list_areas()?,
            goals,
            tasks,
            habits,
            daily: db.get_daily_log(today)?.unwrap_or_else(|| DailyLog { date: today_s, ..Default::default() }),
            weekly_effort: db.weekly_effort(today)?,
            timer: db.active_timer()?,
            focus_secs: db.focus_seconds(today)?,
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

    /// Open tasks due after today, soonest first (goal-linked or not). Shown under Today so
    /// a dated task never drops out of sight until it falls due.
    pub fn upcoming_tasks(&self) -> Vec<&Task> {
        let today = self.today.to_string();
        self.tasks
            .iter()
            .filter(|t| t.done_at.is_none() && t.due_date.as_deref().is_some_and(|d| d > today.as_str()))
            .collect()
    }

    /// Open tasks with no goal and no due date.
    pub fn inbox_tasks(&self) -> Vec<&Task> {
        self.tasks.iter().filter(|t| t.done_at.is_none() && t.goal_id.is_none() && t.due_date.is_none()).collect()
    }

    /// `(done, total)` over today's tasks and habits.
    pub fn today_progress(&self) -> (usize, usize) {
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
}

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
    pub overlay: Overlay,
    /// The last failed operation; cleared by the next successful one.
    pub error: Option<String>,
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
    was_focused: bool,
}

/// Storage key for `App::pinned`.
pub const PINNED_KEY: &str = "pinned";

/// Storage key for `App::focus_mode`.
pub const FOCUS_KEY: &str = "focus_mode";

/// Default minimum for the full app. Focus mode temporarily lowers this so 380px can stick.
pub const FULL_MIN: [f32; 2] = [900.0, 560.0];
const FOCUS_MIN: [f32; 2] = [320.0, 400.0];
const FOCUS_SIZE: [f32; 2] = [380.0, 560.0];

/// Windows draws its own caption buttons and resize edges on a borderless window. macOS and
/// Linux keep the native frame (winit can't start an edge-resize drag everywhere), so the
/// in-app bar there only holds the logo, search and the app's own buttons.
pub const CUSTOM_CHROME: bool = cfg!(windows);

enum Action {
    Move(isize),
    Toggle,
    Goto(Screen),
    LogMetric,
    New,
    Enter,
    Schedule,
    Search,
    Timer,
    Focus,
}

impl App {
    pub fn new(db: Db, startup_warning: Option<String>) -> App {
        let today = Local::now().date_naive();
        let mut app = App {
            cache: Cache::empty(today),
            db,
            screen: Screen::Today,
            selected: None,
            scroll_to_selected: false,
            draft: Draft::default(),
            goal_draft: GoalDraft { stale: true, ..Default::default() },
            area_filter: None,
            metric_sel: None,
            data: ui::data::DataState::default(),
            overlay: Overlay::None,
            error: None,
            blocked: startup_warning.is_some(),
            warning: startup_warning,
            pinned: false,
            focus_mode: false,
            full_inner: None,
            was_focused: true,
        };
        app.reload();
        app
    }

    /// Compact My Day: narrow always-on-top window with today's list. Pin and focus are exclusive.
    pub fn set_focus_mode(&mut self, ctx: &egui::Context, on: bool) {
        if on == self.focus_mode {
            return;
        }
        if on {
            let size = ctx.input(|i| i.viewport().inner_rect.map(|r| r.size()));
            self.full_inner = size;
            if self.pinned {
                self.pinned = false;
            }
            self.focus_mode = true;
            self.goto(Screen::Today);
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
            // Min must drop before InnerSize, or the 900px full-app floor blocks compact width.
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(FOCUS_MIN[0], FOCUS_MIN[1])));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(FOCUS_SIZE[0], FOCUS_SIZE[1])));
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
            ctx.send_viewport_cmd(egui::ViewportCommand::Title("My Day".into()));
        } else {
            self.focus_mode = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(FULL_MIN[0], FULL_MIN[1])));
            let size = self.full_inner.take().unwrap_or(egui::vec2(1180.0, 700.0));
            let size = egui::vec2(size.x.max(FULL_MIN[0]), size.y.max(FULL_MIN[1]));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            ctx.send_viewport_cmd(egui::ViewportCommand::Title("Vector".into()));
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
                self.error = Some(e.to_string());
                false
            }
        }
    }

    pub fn reload(&mut self) {
        // Every reload (a mutation, midnight, ...) rebuilds the draft, so keep what was typed.
        self.flush_draft();
        let today = Local::now().date_naive();
        match Cache::load(&self.db, today) {
            Ok(c) => {
                self.draft = Draft::from_log(&c.daily);
                self.goal_draft.stale = true;
                self.cache = c;
            }
            Err(e) => self.error = Some(format!("Could not load data: {e}")),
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
    }

    /// Runs a mutation, surfaces any error, and refreshes the cache.
    pub fn run(&mut self, f: impl FnOnce(&Db) -> rusqlite::Result<()>) {
        self.error = f(&self.db).err().map(|e| e.to_string());
        self.reload();
    }

    /// Rows in the current screen's keyboard list (Goals is handled via `goal_indices`).
    fn list_len(&self) -> usize {
        match self.screen {
            Screen::Inbox => self.cache.inbox_tasks().len(),
            // Today's keyboard list is its tasks followed by the upcoming ones.
            Screen::Today => self.cache.today_tasks().len() + self.cache.upcoming_tasks().len(),
            Screen::Goals => self.cache.goal_indices(self.area_filter.as_deref()).len(),
            Screen::Data => 0,
        }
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
                    Some(i) => self.cache.upcoming_tasks().get(i).copied(),
                }
            }
            Screen::Inbox => self.cache.inbox_tasks().get(sel).copied(),
            _ => None,
        }
    }

    fn toggle_selected(&mut self) {
        let Some((id, done)) = self.selected_task().map(|t| (t.id, t.done_at.is_some())) else { return };
        let now = now_iso();
        self.run(|db| db.set_task_done(id, if done { None } else { Some(now.as_str()) }));
    }

    /// Enter: reopen the selected task in quick add, or expand the selected goal's framework.
    fn enter_selected(&mut self) {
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

    /// Starts timing a task. Does nothing while another timer is running.
    pub fn start_timer(&mut self, task_id: i64) {
        if self.cache.timer.is_some() {
            return;
        }
        let Some(title) = self.cache.tasks.iter().find(|t| t.id == task_id).map(|t| t.title.clone()) else { return };
        let now = now_iso();
        self.run(|db| db.start_timer(Some(task_id), &title, &now));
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

    /// Single-key shortcuts only fire when no text field has focus, so typing never triggers
    /// them. Ctrl/Cmd+K is a chord, so it works from inside a text field too.
    fn handle_keys(&mut self, ctx: &egui::Context) {
        if !matches!(self.overlay, Overlay::None) {
            return;
        }
        let typing = ctx.wants_keyboard_input();
        let mut actions = Vec::new();
        ctx.input(|i| {
            use egui::Key;
            let plain = !typing && !i.modifiers.command && !i.modifiers.alt;
            if plain {
                if i.key_pressed(Key::J) || i.key_pressed(Key::ArrowDown) {
                    actions.push(Action::Move(1));
                }
                if i.key_pressed(Key::K) || i.key_pressed(Key::ArrowUp) {
                    actions.push(Action::Move(-1));
                }
                if i.key_pressed(Key::Space) {
                    actions.push(Action::Toggle);
                }
                if i.key_pressed(Key::L) {
                    actions.push(Action::LogMetric);
                }
                if i.key_pressed(Key::N) {
                    actions.push(Action::New);
                }
                if i.key_pressed(Key::S) {
                    actions.push(Action::Schedule);
                }
                if i.key_pressed(Key::T) {
                    actions.push(Action::Timer);
                }
                if i.key_pressed(Key::F) {
                    actions.push(Action::Focus);
                }
                for (key, screen) in [
                    (Key::Num1, Screen::Inbox),
                    (Key::Num2, Screen::Today),
                    (Key::Num3, Screen::Goals),
                    (Key::Num4, Screen::Data),
                ] {
                    if i.key_pressed(key) {
                        actions.push(Action::Goto(screen));
                    }
                }
            }
        });
        // Consumed so the overlay opened this frame doesn't also see Enter and close itself.
        if !typing && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
            actions.push(Action::Enter);
        }
        // Consumed, so a focused text field doesn't also handle it (Ctrl+K deletes to end of line).
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::K)) {
            actions.push(Action::Search);
        }
        for a in actions {
            match a {
                Action::Move(d) => self.move_selection(d),
                Action::Toggle => self.toggle_selected(),
                Action::Goto(s) => {
                    if self.focus_mode && s != Screen::Today {
                        self.set_focus_mode(ctx, false);
                    }
                    self.goto(s);
                }
                Action::LogMetric => self.overlay = Overlay::LogMetric(ui::overlay::LogMetricState::new()),
                Action::New => self.new_item(),
                Action::Enter => self.enter_selected(),
                Action::Schedule => self.schedule_selected(),
                Action::Search => self.overlay = Overlay::Search(ui::overlay::SearchState::new()),
                Action::Timer => self.toggle_timer(),
                Action::Focus => self.set_focus_mode(ctx, !self.focus_mode),
            }
        }
    }

    // ---------- Chrome ----------

    fn titlebar(&mut self, ctx: &egui::Context) {
        let mut search = false;
        let mut toggle_pin = false;
        let mut toggle_focus = false;
        let mut stop_timer = false;
        egui::TopBottomPanel::top("titlebar")
            .exact_height(36.0)
            // No right margin when the caption buttons sit flush with the window edge.
            .frame(egui::Frame::new().fill(theme::SIDEBAR).inner_margin(Margin {
                left: 12,
                right: if CUSTOM_CHROME { 0 } else { 12 },
                top: 0,
                bottom: 0,
            }))
            .show(ctx, |ui| {
                // Created first so the buttons drawn after it win the hit test.
                theme::drag_region(ui, ui.max_rect().expand2(vec2(12.0, 0.0)));
                let bar = ui.max_rect();
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    // Native decorations already name the window; skip the in-app wordmark there.
                    if CUSTOM_CHROME {
                        theme::logo(ui, 20.0);
                        let title = if self.focus_mode { "My Day" } else { "Vector" };
                        ui.label(RichText::new(title).size(13.0).color(theme::TEXT_2));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        if CUSTOM_CHROME {
                            if caption_button(ui, Caption::Close).clicked() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                            let maxed = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                            let kind = if maxed { Caption::Restore } else { Caption::Maximize };
                            if caption_button(ui, kind).clicked() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maxed));
                            }
                            if caption_button(ui, Caption::Minimize).clicked() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                            }
                            // Pin-to-background is only verified on Windows.
                            let pin_tip = if self.pinned { "Unpin from background" } else { "Pin to background" };
                            if caption_button(ui, Caption::Pin(self.pinned)).on_hover_text(pin_tip).clicked() {
                                toggle_pin = true;
                            }
                        }
                        let focus_tip =
                            if self.focus_mode { "Back to full view (F)" } else { "My Day compact view (F)" };
                        if caption_button(ui, Caption::Focus(self.focus_mode)).on_hover_text(focus_tip).clicked() {
                            toggle_focus = true;
                        }
                        if let Some(t) = &self.cache.timer {
                            let secs = timer::elapsed_secs(t.started, Local::now().naive_local());
                            ui.add_space(8.0);
                            let tip = format!("Timing: {} (click to stop)", t.title);
                            if timer_chip(ui, &timer::clock(secs)).on_hover_text(tip).clicked() {
                                stop_timer = true;
                            }
                        }
                    });
                });
                // Centred search pill. Hidden while blocked, in My Day, or under an open overlay.
                if !self.blocked && !self.focus_mode && matches!(self.overlay, Overlay::None) {
                    let pill = egui::Rect::from_center_size(bar.center(), vec2(320.0, 24.0));
                    search = search_pill(ui, pill).clicked();
                }
            });
        if search {
            self.overlay = Overlay::Search(ui::overlay::SearchState::new());
        }
        if toggle_focus {
            self.set_focus_mode(ctx, !self.focus_mode);
        }
        if toggle_pin {
            if self.focus_mode {
                self.set_focus_mode(ctx, false);
            }
            self.pinned = !self.pinned;
            if !self.pinned {
                ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
            }
        }
        if stop_timer {
            self.open_stop_timer();
        }
    }

    /// A pinned window drops behind other windows once it loses focus. Clicking it raises it
    /// again, so this repeats on every focus loss. winit ignores a level that is already set,
    /// hence the trip through `Normal`. Focus mode uses AlwaysOnTop instead and skips this.
    fn sync_window_level(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if self.pinned && !self.focus_mode && self.was_focused && !focused {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnBottom));
        }
        self.was_focused = focused;
    }

    /// A startup problem (the database couldn't be opened) stays on screen for the whole session,
    /// apart from the footer's one-line error slot that the next error would overwrite.
    fn warning_banner(&self, ctx: &egui::Context) {
        let Some(warning) = &self.warning else { return };
        egui::TopBottomPanel::top("warning_banner")
            .frame(egui::Frame::new().fill(theme::DANGER.gamma_multiply(0.2)).inner_margin(Margin::symmetric(16, 8)))
            .show(ctx, |ui| {
                ui.label(RichText::new(warning).size(13.0).color(theme::TEXT));
            });
    }

    /// Shown instead of the app when the database failed to open, so nobody types into a scratch
    /// database by accident. The real file is untouched.
    fn blocked_screen(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::CANVAS)).show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.25).max(24.0));
                ui.label(RichText::new("Vector can't open its database").size(20.0).color(theme::TEXT));
                ui.add_space(12.0);
                if let Some(w) = &self.warning {
                    ui.add(egui::Label::new(RichText::new(w).size(13.0).color(theme::DANGER)).wrap());
                }
                if let Ok(p) = Db::default_path() {
                    ui.add_space(8.0);
                    ui.label(RichText::new(p.display().to_string()).size(12.0).monospace().color(theme::MUTED));
                }
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Your data file has not been changed. Fix the problem, then retry.")
                        .size(13.0)
                        .color(theme::MUTED),
                );
                ui.add_space(20.0);
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() / 2.0 - 150.0).max(0.0));
                    if ui.button("Retry").clicked() {
                        // Lock first. Contended means another copy is open. Unavailable (e.g. the
                        // data folder still missing) does not set HELD, so a later Retry can try again.
                        if crate::single_instance::ensure() == crate::single_instance::LockOutcome::Contended {
                            self.warning = Some("Another Vector is already running. Close it, then retry.".into());
                        } else {
                            match Db::open_default() {
                                Ok(db) => {
                                    self.db = db;
                                    self.warning = None;
                                    self.blocked = false;
                                    self.reload();
                                }
                                Err(e) => {
                                    self.warning = Some(format!("Vector could not open its database: {e}."));
                                }
                            }
                        }
                    }
                    if ui.button("Quit").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if ui.button("Continue without saving").clicked() {
                        if crate::single_instance::ensure() == crate::single_instance::LockOutcome::Contended {
                            self.warning = Some("Another Vector is already running. Close it, then continue.".into());
                        } else {
                            self.blocked = false;
                            self.warning = self.warning.as_ref().map(|w| {
                                format!("{w} Everything you enter in this session will be lost when you close the app.")
                            });
                        }
                    }
                });
            });
        });
    }

    fn footer(&mut self, ctx: &egui::Context) {
        // Hints follow the screen so every key shown does something here.
        let hints: &[(&str, &str)] = if self.focus_mode {
            // Short set so a ~380px My Day window does not clip the bar.
            &[("N", "New"), ("Space", "Toggle"), ("J K", "Move"), ("F", "Full")]
        } else {
            match self.screen {
                Screen::Goals => &[("J K", "Move"), ("Enter", "Open"), ("N", "New goal"), ("L", "Log metric")],
                Screen::Data => &[("1-4", "Switch screen"), (theme::CTRL_K, "Search")],
                Screen::Inbox | Screen::Today => &[
                    ("N", "New"),
                    ("Space", "Toggle"),
                    ("J K", "Move"),
                    ("Enter", "Edit"),
                    ("S", "Schedule"),
                    ("T", "Timer"),
                    ("L", "Log metric"),
                ],
            }
        };
        egui::TopBottomPanel::bottom("footer")
            .exact_height(38.0)
            .frame(
                egui::Frame::new()
                    .fill(theme::SIDEBAR)
                    .inner_margin(Margin::symmetric(if self.focus_mode { 10 } else { 16 }, 0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = if self.focus_mode { 4.0 } else { 6.0 };
                    for (key, label) in hints {
                        theme::keycap(ui, key);
                        ui.label(RichText::new(*label).size(12.0).color(theme::MUTED));
                        ui.add_space(if self.focus_mode { 6.0 } else { 10.0 });
                    }
                    if !self.focus_mode {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if let Some(err) = &self.error {
                                ui.label(RichText::new(err).size(12.0).color(theme::DANGER));
                            } else {
                                ui.label(RichText::new("Search").size(12.0).color(theme::MUTED));
                                theme::keycap(ui, theme::CTRL_K);
                            }
                        });
                    } else if let Some(err) = &self.error {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(err).size(12.0).color(theme::DANGER));
                        });
                    }
                });
            });
    }

    fn sidebar(&mut self, ctx: &egui::Context) {
        enum Nav {
            Screen(Screen),
            Area(String),
            AddArea,
            EditArea(String),
        }
        let mut nav: Option<Nav> = None;
        let (remaining, inbox) = {
            let (done, total) = self.cache.today_progress();
            (total - done, self.cache.inbox_tasks().len())
        };
        let goals = self.cache.goals.len();
        egui::SidePanel::left("sidebar")
            .exact_width(200.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(theme::SIDEBAR).inner_margin(Margin::same(12)))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add_space(8.0);
                let on_goals = self.screen == Screen::Goals;
                for (screen, count) in [(Screen::Inbox, inbox), (Screen::Today, remaining), (Screen::Goals, goals)] {
                    let selected = self.screen == screen && !(on_goals && self.area_filter.is_some());
                    let count = (count > 0).then(|| count.to_string());
                    if nav_item(ui, screen.label(), count, None, selected).clicked() {
                        nav = Some(Nav::Screen(screen));
                    }
                }

                ui.add_space(18.0);
                let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
                ui.painter().text(
                    head.left_center() + vec2(10.0, 0.0),
                    Align2::LEFT_CENTER,
                    "AREAS",
                    FontId::proportional(11.0),
                    theme::MUTED,
                );
                let add = ui.interact(
                    egui::Rect::from_center_size(head.right_center() - vec2(14.0, 0.0), vec2(22.0, 18.0)),
                    ui.id().with("add_area"),
                    Sense::click(),
                );
                let plus = if add.hovered() { theme::TEXT } else { theme::MUTED };
                ui.painter().text(add.rect.center(), Align2::CENTER_CENTER, "+", FontId::proportional(15.0), plus);
                if add.on_hover_text("New area").clicked() {
                    nav = Some(Nav::AddArea);
                }
                ui.add_space(2.0);

                if self.cache.areas.is_empty() {
                    ui.label(RichText::new("No areas yet").size(12.0).color(theme::MUTED));
                }
                for (i, area) in self.cache.areas.iter().enumerate() {
                    let selected = on_goals && self.area_filter.as_deref() == Some(area.as_str());
                    let (row, edit) = area_item(ui, area, theme::area_color(i), selected);
                    if edit {
                        nav = Some(Nav::EditArea(area.clone()));
                    } else if row {
                        nav = Some(Nav::Area(area.clone()));
                    }
                }

                // Data sits at the bottom, away from the daily-use items.
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.add_space(4.0);
                    if nav_item(ui, Screen::Data.label(), None, None, self.screen == Screen::Data).clicked() {
                        nav = Some(Nav::Screen(Screen::Data));
                    }
                });
            });
        match nav {
            Some(Nav::Screen(s)) => self.goto(s),
            Some(Nav::Area(a)) => self.open_area(&a),
            Some(Nav::AddArea) => self.overlay = Overlay::Area(ui::dialogs::AreaState::add()),
            Some(Nav::EditArea(a)) => {
                let in_use = self.cache.goals.iter().filter(|g| g.goal.category == a).count();
                self.overlay = Overlay::Area(ui::dialogs::AreaState::edit(&a, in_use));
            }
            None => {}
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // One timed repaint at midnight; refresh when the date has changed.
        theme::repaint_at_midnight(ctx);
        if Local::now().date_naive() != self.cache.today {
            self.reload();
        }
        // A running timer repaints once a second, exactly when its clock changes.
        if let Some(t) = &self.cache.timer {
            let wait = timer::ms_to_next_tick(t.started, Local::now().naive_local());
            ctx.request_repaint_after(std::time::Duration::from_millis(wait));
        }
        self.sync_window_level(ctx);
        if !self.blocked {
            self.handle_keys(ctx);
        }
        if CUSTOM_CHROME {
            resize_edges(ctx);
        }

        self.titlebar(ctx);
        if self.blocked {
            self.overlay = Overlay::None;
            self.blocked_screen(ctx);
            return;
        }
        self.warning_banner(ctx);
        self.footer(ctx);
        if !self.focus_mode {
            self.sidebar(ctx);
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::CANVAS)).show(ctx, |ui| {
            if self.focus_mode {
                ui::today::show(self, ui);
            } else {
                match self.screen {
                    Screen::Inbox => ui::inbox::show(self, ui),
                    Screen::Today => ui::today::show(self, ui),
                    Screen::Goals => ui::goals::show(self, ui),
                    Screen::Data => ui::data::show(self, ui),
                }
            }
        });
        ui::overlay::show(self, ctx);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string(PINNED_KEY, self.pinned.to_string());
        storage.set_string(FOCUS_KEY, self.focus_mode.to_string());
    }

    /// The window rect is restored by eframe; egui's own memory (scroll, open sections) is not.
    fn persist_egui_memory(&self) -> bool {
        false
    }
}

// ---------- Window resize (undecorated windows get no native resize border) ----------

use egui::viewport::ResizeDirection as Dir;

/// Resize direction for a pointer position: 6px edge bands, 10px corner squares.
fn edge_direction(pos: egui::Pos2, rect: egui::Rect) -> Option<Dir> {
    const EDGE: f32 = 6.0;
    const CORNER: f32 = 10.0;
    if !rect.contains(pos) {
        return None;
    }
    let (l, r) = (pos.x - rect.min.x, rect.max.x - pos.x);
    let (t, b) = (pos.y - rect.min.y, rect.max.y - pos.y);
    match (t < CORNER, b < CORNER, l < CORNER, r < CORNER) {
        (true, _, true, _) => Some(Dir::NorthWest),
        (true, _, _, true) => Some(Dir::NorthEast),
        (_, true, true, _) => Some(Dir::SouthWest),
        (_, true, _, true) => Some(Dir::SouthEast),
        _ if l < EDGE => Some(Dir::West),
        _ if r < EDGE => Some(Dir::East),
        _ if t < EDGE => Some(Dir::North),
        _ if b < EDGE => Some(Dir::South),
        _ => None,
    }
}

fn resize_edges(ctx: &egui::Context) {
    let (pos, pressed, maximized, rect) = ctx.input(|i| {
        (i.pointer.hover_pos(), i.pointer.primary_pressed(), i.viewport().maximized.unwrap_or(false), i.screen_rect())
    });
    if maximized {
        return;
    }
    let Some(dir) = pos.and_then(|p| edge_direction(p, rect)) else { return };
    ctx.set_cursor_icon(match dir {
        Dir::West | Dir::East => egui::CursorIcon::ResizeHorizontal,
        Dir::North | Dir::South => egui::CursorIcon::ResizeVertical,
        Dir::NorthWest | Dir::SouthEast => egui::CursorIcon::ResizeNwSe,
        Dir::NorthEast | Dir::SouthWest => egui::CursorIcon::ResizeNeSw,
    });
    if pressed {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
    }
}

// ---------- Chrome widgets ----------

#[derive(PartialEq)]
enum Caption {
    Minimize,
    Maximize,
    Restore,
    Close,
    /// Pin to background; the flag is whether the window is currently pinned.
    Pin(bool),
    /// Compact My Day; the flag is whether focus mode is on.
    Focus(bool),
}

fn caption_button(ui: &mut Ui, kind: Caption) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(44.0, 36.0), Sense::click());
    let h = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.10);
    let fill = if kind == Caption::Close { theme::DANGER.gamma_multiply(0.85) } else { theme::ELEVATED };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::ZERO, fill.gamma_multiply(h));
    let mut col = theme::TEXT_2.lerp_to_gamma(theme::TEXT, h);
    if matches!(kind, Caption::Pin(true) | Caption::Focus(true)) {
        col = theme::ACCENT_TEXT;
    }
    let stroke = Stroke::new(1.25_f32, col);
    let c = rect.center();
    match kind {
        Caption::Focus(_) => {
            // Outer frame with a smaller inset pane — "compact window".
            p.rect_stroke(
                egui::Rect::from_center_size(c, vec2(12.0, 10.0)),
                CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Inside,
            );
            p.rect_stroke(
                egui::Rect::from_min_max(c + vec2(-2.0, -1.0), c + vec2(5.0, 4.0)),
                CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        Caption::Pin(active) => {
            // A thumbtack: cap, body, flange and needle (body filled while pinned).
            let body = egui::Rect::from_min_max(c + vec2(-2.5, -6.0), c + vec2(2.5, -1.0));
            if active {
                p.rect_filled(body, CornerRadius::ZERO, col);
            } else {
                p.rect_stroke(body, CornerRadius::ZERO, stroke, egui::StrokeKind::Inside);
            }
            p.line_segment([c + vec2(-5.0, -1.0), c + vec2(5.0, -1.0)], stroke);
            p.line_segment([c + vec2(0.0, -1.0), c + vec2(0.0, 6.0)], stroke);
        }
        Caption::Minimize => {
            p.line_segment([c + vec2(-5.0, 0.0), c + vec2(5.0, 0.0)], stroke);
        }
        Caption::Maximize => {
            p.rect_stroke(
                egui::Rect::from_center_size(c, vec2(10.0, 10.0)),
                CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        Caption::Restore => {
            // Two overlapping squares: the front one, and the corner of the one behind it.
            p.rect_stroke(
                egui::Rect::from_center_size(c + vec2(-1.0, 1.0), vec2(8.0, 8.0)),
                CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Inside,
            );
            p.line_segment([c + vec2(-1.0, -4.5), c + vec2(4.5, -4.5)], stroke);
            p.line_segment([c + vec2(4.5, -4.5), c + vec2(4.5, 2.0)], stroke);
        }
        Caption::Close => {
            p.line_segment([c + vec2(-5.0, -5.0), c + vec2(5.0, 5.0)], stroke);
            p.line_segment([c + vec2(-5.0, 5.0), c + vec2(5.0, -5.0)], stroke);
        }
    }
    resp
}

/// Running-timer chip for the titlebar: a teal dot and the elapsed clock.
fn timer_chip(ui: &mut Ui, clock: &str) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(clock.to_string(), FontId::monospace(12.0), theme::TEAL);
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 30.0, 22.0), Sense::click());
    let h = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.10);
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(6), theme::TEAL.gamma_multiply(0.14 + 0.10 * h));
    p.circle_filled(rect.left_center() + vec2(10.0, 0.0), 3.0, theme::TEAL);
    p.galley(rect.left_center() + vec2(20.0, -galley.size().y / 2.0), galley, theme::TEAL);
    resp
}

/// Titlebar search field. Looks like an input but just opens the search overlay.
fn search_pill(ui: &mut Ui, rect: egui::Rect) -> egui::Response {
    let resp = ui.interact(rect, ui.id().with("search_pill"), Sense::click());
    let h = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.10);
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(6), theme::KEY_BG);
    p.rect_stroke(
        rect.shrink(0.5),
        CornerRadius::same(6),
        Stroke::new(1.0_f32, theme::KEY_BORDER.lerp_to_gamma(theme::BORDER_STRONG, h)),
        egui::StrokeKind::Inside,
    );
    p.text(
        rect.left_center() + vec2(10.0, 0.0),
        Align2::LEFT_CENTER,
        "Search or jump to…",
        FontId::proportional(12.5),
        theme::MUTED,
    );
    ui.scope_builder(
        UiBuilder::new()
            .id_salt("search_pill_key")
            .max_rect(rect.shrink2(vec2(4.0, 0.0)))
            .layout(Layout::right_to_left(Align::Center)),
        |ui| theme::keycap(ui, theme::CTRL_K),
    );
    resp
}

/// 32px sidebar row: label on the left, a mono count on the right.
fn nav_item(
    ui: &mut Ui,
    label: &str,
    count: Option<String>,
    dot: Option<egui::Color32>,
    selected: bool,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    let h = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || selected, 0.10);
    ui.painter().rect_filled(rect, CornerRadius::same(6), theme::ELEVATED.gamma_multiply(h));
    let mut x = 10.0;
    if let Some(c) = dot {
        ui.painter().circle_filled(rect.left_center() + vec2(x + 3.0, 0.0), 3.0, c);
        x += 16.0;
    }
    ui.painter().text(
        rect.left_center() + vec2(x, 0.0),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(14.0),
        if selected { theme::ACCENT_TEXT } else { theme::TEXT_2 },
    );
    if let Some(count) = count {
        ui.painter().text(
            rect.right_center() - vec2(10.0, 0.0),
            Align2::RIGHT_CENTER,
            count,
            FontId::monospace(12.0),
            if selected { theme::ACCENT_TEXT } else { theme::MUTED },
        );
    }
    resp
}

/// An area row with its colour dot. Returns `(row clicked, Edit clicked)`; "Edit" shows on hover.
fn area_item(ui: &mut Ui, name: &str, color: egui::Color32, selected: bool) -> (bool, bool) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    let hovered = ui.rect_contains_pointer(rect);
    let h = ui.ctx().animate_bool_with_time(resp.id, hovered || selected, 0.10);
    ui.painter().rect_filled(rect, CornerRadius::same(6), theme::ELEVATED.gamma_multiply(h));
    ui.painter().circle_filled(rect.left_center() + vec2(13.0, 0.0), 3.0, color);
    ui.painter().text(
        rect.left_center() + vec2(26.0, 0.0),
        Align2::LEFT_CENTER,
        name,
        FontId::proportional(14.0),
        if selected { theme::ACCENT_TEXT } else { theme::TEXT_2 },
    );
    let mut edit = false;
    if hovered {
        let edit_rect = egui::Rect::from_center_size(rect.right_center() - vec2(22.0, 0.0), vec2(36.0, 22.0));
        let r = ui.interact(edit_rect, resp.id.with("edit"), Sense::click());
        let col = if r.hovered() { theme::TEXT } else { theme::MUTED };
        ui.painter().text(edit_rect.center(), Align2::CENTER_CENTER, "Edit", FontId::proportional(11.5), col);
        edit = r.clicked();
    }
    (resp.clicked() && !edit, edit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, Rect};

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
        }
    }

    #[test]
    fn inbox_and_today_split_tasks() {
        let today: NaiveDate = "2026-12-02".parse().unwrap();
        let mut c = Cache::empty(today);
        c.tasks = vec![
            task(1, None, None, None),                        // inbox
            task(2, Some(1), None, None),                     // goal task without a date -> Today
            task(3, None, Some("2026-12-01"), None),          // overdue -> Today
            task(4, None, Some("2026-12-03"), None),          // future -> neither
            task(5, None, None, Some("2026-12-02T09:00:00")), // done today -> Today
        ];
        let ids = |v: Vec<&Task>| v.iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(ids(c.inbox_tasks()), [1]);
        assert_eq!(ids(c.today_tasks()), [2, 3, 5]);
        assert_eq!(ids(c.upcoming_tasks()), [4]); // dated for later: not lost, shown as upcoming
        assert_eq!(c.today_progress(), (1, 3));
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

    #[test]
    fn edge_direction_zones() {
        let r = Rect::from_min_max(pos2(0.0, 0.0), pos2(1000.0, 600.0));
        assert!(matches!(edge_direction(pos2(2.0, 300.0), r), Some(Dir::West)));
        assert!(matches!(edge_direction(pos2(998.0, 300.0), r), Some(Dir::East)));
        assert!(matches!(edge_direction(pos2(500.0, 2.0), r), Some(Dir::North)));
        assert!(matches!(edge_direction(pos2(500.0, 598.0), r), Some(Dir::South)));
        assert!(matches!(edge_direction(pos2(3.0, 3.0), r), Some(Dir::NorthWest)));
        assert!(matches!(edge_direction(pos2(997.0, 3.0), r), Some(Dir::NorthEast)));
        assert!(matches!(edge_direction(pos2(3.0, 597.0), r), Some(Dir::SouthWest)));
        assert!(matches!(edge_direction(pos2(997.0, 597.0), r), Some(Dir::SouthEast)));
        assert!(edge_direction(pos2(500.0, 300.0), r).is_none());
        assert!(edge_direction(pos2(7.0, 300.0), r).is_none()); // just past the 6px band
        assert!(edge_direction(pos2(-1.0, 300.0), r).is_none()); // outside the window
    }
}
