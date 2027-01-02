//! Modal overlays drawn above the screens. Only one is open at a time; Esc or a click on the
//! dimmed backdrop closes it. While open, global shortcuts are disabled (see `App::handle_keys`).

use eframe::egui::{
    self, text::LayoutJob, vec2, Align2, Color32, CornerRadius, FontId, Frame, Key, Margin, Modifiers, Order, RichText,
    Sense, TextEdit, TextFormat,
};

use chrono::NaiveDate;

use crate::app::{App, Screen};
use crate::models::{NewTask, SearchHit, Task};
use crate::quickadd::{self, Kind};
use crate::recur::{self, Anchor, Ends, Frequency, MonthlyMode, Rule};
use crate::theme;
use crate::ui::dialogs::{self, AreaState, NewGoalState, ScheduleState, StopTimerState};
use crate::ui::handoff::{self, HandoffState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RepeatPick {
    None,
    Daily,
    Weekdays,
    Weekly,
    Monthly,
    Custom,
}

/// When editing a generated task: this row, whole series, or this date onward (split).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditScope {
    Instance,
    Series,
    Following,
}

pub enum Overlay {
    None,
    LogMetric(LogMetricState),
    QuickAdd(QuickAddState),
    Search(SearchState),
    Schedule(ScheduleState),
    NewGoal(NewGoalState),
    Area(AreaState),
    StopTimer(StopTimerState),
    Details(crate::ui::details::DetailsState),
    Handoff(HandoffState),
}

pub struct QuickAddState {
    text: String,
    /// The text the dialog opened with (empty for a new task); anything else is unsaved input.
    original: String,
    focus: bool,
    /// `(task id, its current goal)` when editing an existing task.
    edit: Option<(i64, Option<i64>)>,
    /// Series id when editing a generated (or series-linked) task.
    recurrence_id: Option<i64>,
    /// The tags the task had when editing started, to tell whether its goal came from a `#tag`.
    original_tags: Vec<String>,
    /// The user dropped the stored goal link with the chip's ×.
    unlinked: bool,
    msg: Option<String>,
    /// Highlighted row of the action list (0 = add or save).
    action: usize,
    repeat: RepeatPick,
    custom_interval: u32,
    custom_freq: Frequency,
    /// Mon…Sun selected for custom weekly.
    custom_weekdays: [bool; 7],
    /// `None` = never; `Some(n)` = after n occurrences.
    custom_after_n: Option<u32>,
    custom_monthly: MonthlyMode,
    custom_anchor: Anchor,
    /// Set after seeding Repeat from an existing series (edit path).
    repeat_seeded: bool,
    /// Instance (default) vs series when `recurrence_id` is set.
    edit_scope: EditScope,
    /// Series start date (YYYY-MM-DD), loaded for series edits so instance due cannot hijack it.
    series_start: Option<String>,
    /// Notes / time / remind are edited in Details, not Quick Add — keep them across Save.
    kept_notes: String,
    kept_due_date: Option<String>,
    kept_due_time: Option<String>,
    kept_remind_at: Option<String>,
    kept_remind_offset_min: Option<i64>,
}

impl QuickAddState {
    pub fn new() -> Self {
        QuickAddState {
            text: String::new(),
            original: String::new(),
            focus: true,
            edit: None,
            recurrence_id: None,
            original_tags: Vec::new(),
            unlinked: false,
            msg: None,
            action: 0,
            repeat: RepeatPick::None,
            custom_interval: 1,
            custom_freq: Frequency::Weekly,
            custom_weekdays: [false; 7],
            custom_after_n: None,
            custom_monthly: MonthlyMode::DayOfMonth,
            custom_anchor: Anchor::Calendar,
            repeat_seeded: true,
            edit_scope: EditScope::Instance,
            series_start: None,
            kept_notes: String::new(),
            kept_due_date: None,
            kept_due_time: None,
            kept_remind_at: None,
            kept_remind_offset_min: None,
        }
    }

    /// Prefills the input with the task written back in quick-add syntax.
    pub fn editing(t: &Task) -> Self {
        let mut text = t.title.clone();
        if t.priority != "medium" {
            text.push_str(&format!(" !{}", t.priority));
        }
        for tag in t.tags.split_whitespace() {
            text.push_str(&format!(" #{tag}"));
        }
        if let Some(d) = &t.due_date {
            text.push_str(&format!(" @{d}"));
        }
        QuickAddState {
            original: text.clone(),
            text,
            focus: true,
            edit: Some((t.id, t.goal_id)),
            recurrence_id: t.recurrence_id,
            original_tags: t.tags.split_whitespace().map(str::to_lowercase).collect(),
            unlinked: false,
            msg: None,
            action: 0,
            repeat: RepeatPick::None,
            custom_interval: 1,
            custom_freq: Frequency::Weekly,
            custom_weekdays: [false; 7],
            custom_after_n: None,
            custom_monthly: MonthlyMode::DayOfMonth,
            custom_anchor: Anchor::Calendar,
            repeat_seeded: t.recurrence_id.is_none(),
            edit_scope: EditScope::Instance,
            series_start: None,
            kept_notes: t.notes.clone(),
            kept_due_date: t.due_date.clone(),
            kept_due_time: t.due_time.clone(),
            kept_remind_at: t.remind_at.clone(),
            kept_remind_offset_min: t.remind_offset_min,
        }
    }

    /// Open the Quick Add editor for a series from Data → Recurring (series mode).
    pub fn editing_series(r: &crate::models::Recurrence) -> Self {
        let mut text = r.title.clone();
        if r.priority != "medium" {
            text.push_str(&format!(" !{}", r.priority));
        }
        for tag in r.tags.split_whitespace() {
            text.push_str(&format!(" #{tag}"));
        }
        QuickAddState {
            original: text.clone(),
            text,
            focus: true,
            edit: None,
            recurrence_id: Some(r.id),
            original_tags: r.tags.split_whitespace().map(str::to_lowercase).collect(),
            unlinked: false,
            msg: None,
            action: 0,
            repeat: RepeatPick::None,
            custom_interval: 1,
            custom_freq: Frequency::Weekly,
            custom_weekdays: [false; 7],
            custom_after_n: None,
            custom_monthly: MonthlyMode::DayOfMonth,
            custom_anchor: Anchor::Calendar,
            repeat_seeded: false,
            edit_scope: EditScope::Series,
            series_start: Some(r.start_date.clone()),
            kept_notes: r.notes.clone(),
            kept_due_date: None,
            kept_due_time: r.due_time.clone(),
            kept_remind_at: None,
            kept_remind_offset_min: r.remind_offset_min,
        }
    }

    fn seed_repeat_from_rule(&mut self, rule: &Rule) {
        self.custom_interval = rule.interval.max(1);
        self.custom_freq = rule.frequency;
        self.custom_weekdays = [false; 7];
        for &d in &rule.weekdays {
            if (d as usize) < 7 {
                self.custom_weekdays[d as usize] = true;
            }
        }
        self.custom_after_n = match &rule.ends {
            Ends::AfterN { n } => Some(*n),
            _ => None,
        };
        self.custom_monthly = rule.monthly.clone();
        self.custom_anchor = rule.anchor;
        self.repeat = match (&rule.frequency, rule.interval, &rule.weekdays, &rule.monthly, rule.anchor) {
            (Frequency::Daily, 1, w, MonthlyMode::DayOfMonth, Anchor::Calendar) if w.is_empty() => RepeatPick::Daily,
            (Frequency::Weekly, 1, w, MonthlyMode::DayOfMonth, Anchor::Calendar) if w.as_slice() == [0, 1, 2, 3, 4] => {
                RepeatPick::Weekdays
            }
            (Frequency::Weekly, 1, w, MonthlyMode::DayOfMonth, Anchor::Calendar) if w.is_empty() => RepeatPick::Weekly,
            (Frequency::Monthly, 1, _, MonthlyMode::DayOfMonth, Anchor::Calendar) => RepeatPick::Monthly,
            _ => RepeatPick::Custom,
        };
        self.repeat_seeded = true;
    }

    fn rule(&self) -> Option<Rule> {
        let ends = match self.custom_after_n {
            Some(n) if self.repeat == RepeatPick::Custom => Ends::AfterN { n },
            _ => Ends::Never,
        };
        match self.repeat {
            RepeatPick::None => None,
            RepeatPick::Daily => Some(Rule::daily()),
            RepeatPick::Weekdays => Some(Rule::weekdays_mon_fri()),
            RepeatPick::Weekly => Some(Rule::weekly()),
            RepeatPick::Monthly => Some(Rule::monthly()),
            RepeatPick::Custom => {
                let weekdays: Vec<u8> =
                    self.custom_weekdays.iter().enumerate().filter_map(|(i, on)| on.then_some(i as u8)).collect();
                Some(Rule {
                    frequency: self.custom_freq,
                    interval: self.custom_interval.max(1),
                    weekdays,
                    ends,
                    monthly: self.custom_monthly.clone(),
                    anchor: self.custom_anchor,
                })
            }
        }
    }
}

pub struct SearchState {
    query: String,
    focus: bool,
    hits: Vec<SearchHit>,
    selected: usize,
}

impl SearchState {
    pub fn new() -> Self {
        SearchState { query: String::new(), focus: true, hits: Vec::new(), selected: 0 }
    }
}

pub struct LogMetricState {
    metric_idx: usize,
    value: String,
    note: String,
    focus: bool,
    msg: Option<String>,
}

impl LogMetricState {
    pub fn new() -> Self {
        LogMetricState { metric_idx: 0, value: String::new(), note: String::new(), focus: true, msg: None }
    }
}

impl Overlay {
    /// True when closing now would throw away something the user typed.
    fn has_unsaved_input(&self) -> bool {
        match self {
            Overlay::QuickAdd(st) => st.text != st.original,
            Overlay::LogMetric(st) => !st.value.trim().is_empty() || !st.note.trim().is_empty(),
            Overlay::NewGoal(st) => st.has_input(),
            _ => false,
        }
    }

    /// Resets the typed input (to what the dialog opened with) and keeps the dialog open.
    fn discard_input(&mut self) {
        match self {
            Overlay::QuickAdd(st) => {
                st.text = st.original.clone();
                st.msg = None;
                st.focus = true;
            }
            Overlay::LogMetric(st) => {
                st.value.clear();
                st.note.clear();
                st.msg = None;
                st.focus = true;
            }
            Overlay::NewGoal(st) => st.clear_input(),
            _ => {}
        }
    }
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    if matches!(app.overlay, Overlay::None) {
        return;
    }
    // With unsaved input, Esc clears it first (a second Esc closes) and a backdrop click is ignored.
    let esc = ctx.input(|i| i.key_pressed(Key::Escape));
    let outside = backdrop(ctx);
    if app.overlay.has_unsaved_input() {
        if esc {
            app.overlay.discard_input();
        }
    } else if esc || outside {
        match std::mem::replace(&mut app.overlay, Overlay::None) {
            Overlay::Handoff(st) => handoff::on_close(app, &st),
            Overlay::Details(mut st) => crate::ui::details::on_close(app, &mut st),
            _ => {}
        }
        return;
    }
    // Take the state out so the overlay can borrow `app` freely; put it back if it stays open.
    match std::mem::replace(&mut app.overlay, Overlay::None) {
        Overlay::LogMetric(st) => {
            if let Some(st) = log_metric(app, ctx, st) {
                app.overlay = Overlay::LogMetric(st);
            }
        }
        Overlay::QuickAdd(st) => {
            if let Some(st) = quick_add(app, ctx, st) {
                app.overlay = Overlay::QuickAdd(st);
            }
        }
        Overlay::Search(st) => app.overlay = search(app, ctx, st),
        Overlay::Schedule(st) => {
            if let Some(st) = dialogs::schedule(app, ctx, st) {
                app.overlay = Overlay::Schedule(st);
            }
        }
        Overlay::NewGoal(st) => {
            if let Some(st) = dialogs::new_goal(app, ctx, st) {
                app.overlay = Overlay::NewGoal(st);
            }
        }
        Overlay::Area(st) => {
            if let Some(st) = dialogs::area(app, ctx, st) {
                app.overlay = Overlay::Area(st);
            }
        }
        Overlay::StopTimer(st) => {
            if let Some(st) = dialogs::stop_timer(app, ctx, st) {
                app.overlay = Overlay::StopTimer(st);
            }
        }
        Overlay::Details(st) => {
            app.overlay = crate::ui::details::show(app, ctx, st);
        }
        Overlay::Handoff(st) => {
            if let Some(st) = handoff::show(app, ctx, st) {
                app.overlay = Overlay::Handoff(st);
            } else {
                // show() returned None — options already persisted inside if needed.
            }
        }
        Overlay::None => {}
    }
}

/// "Priority: high" style chip: muted label, coloured value.
fn labelled_chip(ui: &mut egui::Ui, label: &str, value: &str, color: Color32) {
    Frame::new()
        .fill(color.gamma_multiply(0.14))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{label}:")).size(12.0).color(theme::MUTED));
                ui.label(RichText::new(value).size(12.0).color(color));
            });
        });
}

/// "today", "tomorrow" or "Fri Dec 4".
fn due_words(d: chrono::NaiveDate, today: chrono::NaiveDate) -> String {
    if d == today {
        "today".into()
    } else if d == today + chrono::Duration::days(1) {
        "tomorrow".into()
    } else {
        d.format("%a %b %-d").to_string()
    }
}

/// Dialog heading in the small muted label used across the app.
pub fn modal_label(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(11.0).color(theme::MUTED));
    ui.add_space(8.0);
}

/// Keycap hints along the bottom of a dialog, e.g. `[("Enter", "save"), ("Esc", "cancel")]`.
pub fn footer_hints(ui: &mut egui::Ui, hints: &[(&str, &str)]) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (key, label) in hints {
            theme::keycap(ui, key);
            ui.label(RichText::new(*label).size(12.0).color(theme::MUTED));
            ui.add_space(10.0);
        }
    });
}

/// One row of the quick-add action list: selected rows get an accent bar.
fn action_row(ui: &mut egui::Ui, text: &str, key: &str, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    if selected || resp.hovered() {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(6),
            theme::ACCENT.gamma_multiply(if selected { 0.16 } else { 0.08 }),
        );
    }
    ui.painter().text(
        rect.left_center() + vec2(12.0, 0.0),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(14.0),
        if selected { theme::TEXT } else { theme::TEXT_2 },
    );
    if !key.is_empty() {
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt(("action_key", text))
                .max_rect(rect.shrink2(vec2(8.0, 0.0)))
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
            |ui| theme::keycap(ui, key),
        );
    }
    resp
}

/// The goal a task ends up with. A `#tag` that names a goal decides it. With no such tag, an
/// edited task keeps its `current` goal, unless that link came from a tag the user has removed
/// (`original_tags` resolved to it) -- then the task is unlinked.
fn task_goal(
    tags: &[String],
    current: Option<i64>,
    original_tags: &[String],
    goals: &[(i64, &str, &str)],
) -> Option<i64> {
    quickadd::resolve_goal(tags, goals).or_else(|| {
        let linked_by_tag = current.is_some() && quickadd::resolve_goal(original_tags, goals) == current;
        if linked_by_tag {
            None
        } else {
            current
        }
    })
}

fn quick_add(app: &mut App, ctx: &egui::Context, mut st: QuickAddState) -> Option<QuickAddState> {
    let today = app.cache.today;
    if !st.repeat_seeded {
        if let Some(rid) = st.recurrence_id {
            if let Ok(Some(r)) = app.db.get_recurrence(rid) {
                st.series_start = Some(r.start_date.clone());
                if let Ok(rule) = serde_json::from_str::<Rule>(&r.rule_json) {
                    st.seed_repeat_from_rule(&rule);
                } else {
                    st.repeat_seeded = true;
                }
            } else {
                st.repeat_seeded = true;
            }
        } else {
            st.repeat_seeded = true;
        }
    }
    let goals: Vec<(i64, &str, &str)> =
        app.cache.goals.iter().map(|g| (g.goal.id, g.goal.title.as_str(), g.goal.category.as_str())).collect();
    let mut save: Option<(Option<i64>, NewTask)> = None;
    // (edit_task_id, recurrence_id, task, rule, series_start, split_following)
    type SeriesSave = (Option<i64>, Option<i64>, NewTask, Rule, Option<NaiveDate>, bool);
    let mut save_series: Option<SeriesSave> = None;
    let mut delete_series: Option<i64> = None;
    let mut goto: Option<Overlay> = None;
    let mut go_goals = false;
    let editing = st.edit.is_some();
    let rows = if editing { 1 } else { 3 };

    modal("quick_add", modal_offset(app)).show(ctx, |ui| {
        ui.set_min_width(if app.focus_mode { 340.0 } else { 584.0 });

        // Consumed before the text field sees them: Tab/arrows move through the action list.
        let (tab, down, up, ctrl_l, ctrl_g) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::Tab),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::COMMAND, Key::L),
                i.consume_key(Modifiers::COMMAND, Key::G),
            )
        });
        if tab || down {
            st.action = (st.action + 1) % rows;
        }
        if up {
            st.action = (st.action + rows - 1) % rows;
        }

        let font = FontId::proportional(17.0);
        let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
            let text = buf.as_str();
            let mut job = LayoutJob::default();
            job.wrap.max_width = wrap;
            let plain = TextFormat { font_id: font.clone(), color: theme::TEXT, ..Default::default() };
            let mut at = 0;
            for t in &quickadd::parse(text, today).tokens {
                job.append(&text[at..t.range.start], 0.0, plain.clone());
                let color = match t.kind {
                    Kind::Priority => theme::AMBER,
                    Kind::Tag => theme::ACCENT_TEXT,
                    Kind::Date | Kind::Time => theme::TEAL,
                    Kind::Remind => theme::ACCENT_TEXT,
                };
                job.append(&text[t.range.clone()], 0.0, TextFormat { color, ..plain.clone() });
                at = t.range.end;
            }
            job.append(&text[at..], 0.0, plain);
            ui.fonts(|f| f.layout_job(job))
        };
        ui.add_space(4.0);
        let input = ui.add(
            TextEdit::singleline(&mut st.text)
                .frame(false)
                .layouter(&mut layouter)
                .hint_text(RichText::new("What needs doing?  !high  #goal  @friday").size(17.0))
                .desired_width(f32::INFINITY),
        );
        if st.focus {
            input.request_focus();
            st.focus = false;
        }
        if input.changed() {
            st.msg = None;
            st.action = 0; // typing means "add this task", wherever Tab left the highlight
        }
        ui.add_space(4.0);
        ui.separator();

        let current = if st.unlinked { None } else { st.edit.and_then(|e| e.1) };
        ui.add_space(4.0);
        // Date chips mirror the Schedule dialog so N can set due without memorising @tokens.
        // Pointer-only: keyboard Enter/Space on a focused chip must not set due or steal the
        // Enter that saves the task (Tab cycles action rows; egui can still focus these buttons).
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            let has_due = quickadd::parse(&st.text, today).due.is_some();
            let mut due_chip: Option<Option<&str>> = None;
            if ui.button("Today").clicked_by(egui::PointerButton::Primary) {
                due_chip = Some(Some("today"));
            }
            if ui.button("Tomorrow").clicked_by(egui::PointerButton::Primary) {
                due_chip = Some(Some("tomorrow"));
            }
            if ui.button("Next week").clicked_by(egui::PointerButton::Primary) {
                due_chip = Some(Some("nextweek"));
            }
            if has_due && ui.button("No date").clicked_by(egui::PointerButton::Primary) {
                due_chip = Some(None);
            }
            if let Some(token) = due_chip {
                quickadd::set_due_token(&mut st.text, today, token);
                st.msg = None;
                st.focus = true;
            }
        });
        if st.recurrence_id.is_some() {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Edit").size(12.0).color(theme::MUTED));
                // Series-manager opens with no instance row — only whole-series edits apply.
                if st.edit.is_some() {
                    if ui.selectable_label(st.edit_scope == EditScope::Instance, "This instance").clicked() {
                        st.edit_scope = EditScope::Instance;
                    }
                    if ui.selectable_label(st.edit_scope == EditScope::Following, "This and following").clicked() {
                        st.edit_scope = EditScope::Following;
                    }
                }
                if ui.selectable_label(st.edit_scope == EditScope::Series, "Whole series").clicked() {
                    st.edit_scope = EditScope::Series;
                }
            });
        }
        let show_repeat = st.recurrence_id.is_none()
            || st.edit_scope == EditScope::Series
            || st.edit_scope == EditScope::Following
            || st.edit.is_none();
        if show_repeat {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                ui.label(RichText::new("Repeat").size(12.0).color(theme::MUTED));
                for (label, pick) in [
                    ("None", RepeatPick::None),
                    ("Daily", RepeatPick::Daily),
                    ("Weekdays", RepeatPick::Weekdays),
                    ("Weekly", RepeatPick::Weekly),
                    ("Monthly", RepeatPick::Monthly),
                    ("Custom", RepeatPick::Custom),
                ] {
                    let selected = st.repeat == pick;
                    if ui.selectable_label(selected, label).clicked() {
                        st.repeat = pick;
                        st.msg = None;
                    }
                }
            });
        }
        if show_repeat && st.repeat == RepeatPick::Custom {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Every").size(12.0).color(theme::TEXT_2));
                ui.add(egui::DragValue::new(&mut st.custom_interval).range(1..=99));
                for (label, freq) in [
                    ("days", Frequency::Daily),
                    ("weeks", Frequency::Weekly),
                    ("months", Frequency::Monthly),
                    ("years", Frequency::Yearly),
                ] {
                    if ui.selectable_label(st.custom_freq == freq, label).clicked() {
                        st.custom_freq = freq;
                    }
                }
            });
            if st.custom_freq == Frequency::Weekly {
                ui.horizontal(|ui| {
                    for (i, name) in ["M", "T", "W", "T", "F", "S", "S"].iter().enumerate() {
                        if ui.selectable_label(st.custom_weekdays[i], *name).clicked() {
                            st.custom_weekdays[i] = !st.custom_weekdays[i];
                        }
                    }
                });
            }
            if st.custom_freq == Frequency::Monthly {
                ui.horizontal_wrapped(|ui| {
                    let day = matches!(st.custom_monthly, MonthlyMode::DayOfMonth);
                    if ui.selectable_label(day, "Day of month").clicked() {
                        st.custom_monthly = MonthlyMode::DayOfMonth;
                    }
                    let last = matches!(st.custom_monthly, MonthlyMode::LastDay);
                    if ui.selectable_label(last, "Last day").clicked() {
                        st.custom_monthly = MonthlyMode::LastDay;
                    }
                    let nth = matches!(st.custom_monthly, MonthlyMode::NthWeekday { .. });
                    if ui.selectable_label(nth, "Nth weekday").clicked() {
                        st.custom_monthly = MonthlyMode::NthWeekday { n: 2, weekday: 1 };
                    }
                });
                if let MonthlyMode::NthWeekday { n, weekday } = &mut st.custom_monthly {
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(n).range(-1..=4).prefix("Week "));
                        for (i, name) in ["M", "T", "W", "T", "F", "S", "S"].iter().enumerate() {
                            if ui.selectable_label(*weekday == i as u8, *name).clicked() {
                                *weekday = i as u8;
                            }
                        }
                    });
                }
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("Repeat from").size(12.0).color(theme::TEXT_2));
                if ui.selectable_label(st.custom_anchor == Anchor::Calendar, "Due date").clicked() {
                    st.custom_anchor = Anchor::Calendar;
                }
                if ui.selectable_label(st.custom_anchor == Anchor::AfterCompletion, "After done").clicked() {
                    st.custom_anchor = Anchor::AfterCompletion;
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Ends").size(12.0).color(theme::TEXT_2));
                let never = st.custom_after_n.is_none();
                if ui.selectable_label(never, "Never").clicked() {
                    st.custom_after_n = None;
                }
                let after = st.custom_after_n.is_some();
                if ui.selectable_label(after, "After").clicked() {
                    st.custom_after_n = Some(st.custom_after_n.unwrap_or(10));
                }
                if let Some(n) = &mut st.custom_after_n {
                    ui.add(egui::DragValue::new(n).range(1..=999).suffix(" times"));
                }
            });
        }
        if show_repeat {
            if let Some(rule) = st.rule() {
                let anchor = st
                    .series_start
                    .as_deref()
                    .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
                    .or_else(|| quickadd::parse(&st.text, today).due)
                    .unwrap_or(today);
                let next = recur::occurrences(&rule, anchor, today, today + chrono::Duration::days(400));
                let preview: Vec<String> = next.iter().take(5).map(|d| d.format("%a %-d %b").to_string()).collect();
                if !preview.is_empty() {
                    ui.label(RichText::new(format!("Next: {}", preview.join(", "))).size(12.0).color(theme::TEAL));
                }
            }
        }
        let parsed = quickadd::parse(&st.text, today);
        let goal = task_goal(&parsed.tags, current, &st.original_tags, &goals);
        let goal_title = goal.and_then(|id| goals.iter().find(|g| g.0 == id)).map(|g| g.1);
        let edit_hint = editing
            && parsed.priority.is_none()
            && parsed.due.is_none()
            && parsed.tags.is_empty()
            && goal_title.is_none();
        let show_meta = edit_hint
            || parsed.priority.is_some()
            || parsed.due.is_some()
            || !parsed.tags.is_empty()
            || goal_title.is_some()
            || editing; // edit always shows a Goal / No goal chip
        if show_meta {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                // New-task syntax lives in the placeholder; edit gets a short save hint instead.
                if edit_hint {
                    ui.label(RichText::new("Edit title, or add !high / #goal / @date").size(12.0).color(theme::MUTED));
                }
                if let Some(p) = parsed.priority {
                    labelled_chip(ui, "Priority", p, theme::AMBER);
                }
                for t in &parsed.tags {
                    labelled_chip(ui, "Tag", t, theme::ACCENT_TEXT);
                }
                if let Some(d) = parsed.due {
                    labelled_chip(ui, "Due", &due_words(d, today), theme::TEAL);
                }
                if let Some(title) = goal_title {
                    labelled_chip(ui, "Goal", title, theme::TEXT_2);
                    // A goal set by a #tag goes away with the tag; this drops a stored link (e.g. from an import).
                    if editing
                        && quickadd::resolve_goal(&parsed.tags, &goals).is_none()
                        && ui.small_button("×").on_hover_text("Unlink from goal").clicked()
                    {
                        st.unlinked = true;
                        st.focus = true; // the × stole focus; put it back so Enter still saves
                    }
                } else if editing {
                    labelled_chip(ui, "Goal", "No goal", theme::MUTED);
                }
            });
        }
        if let Some(msg) = &st.msg {
            ui.label(RichText::new(msg).size(12.0).color(theme::DANGER));
        }
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);

        let first = match (editing, parsed.title.is_empty()) {
            (true, _) => "Save changes".to_string(),
            (false, true) => "Add task".to_string(),
            (false, false) => format!("Add task \"{}\"", parsed.title),
        };
        ui.spacing_mut().item_spacing.y = 2.0;
        let mut run: Option<usize> = None;
        // The Enter keycap sits on the highlighted row; the others show their own shortcut.
        let key = |row: usize, shortcut: &'static str| if st.action == row { "Enter" } else { shortcut };
        if action_row(ui, &first, key(0, ""), st.action == 0).clicked() {
            run = Some(0);
        }
        if !editing {
            if action_row(ui, "Log metric", key(1, theme::CTRL_L), st.action == 1).clicked() {
                run = Some(1);
            }
            if action_row(ui, "Go to Goals", key(2, theme::CTRL_G), st.action == 2).clicked() {
                run = Some(2);
            }
        }
        if ctrl_l && !editing {
            run = Some(1);
        }
        if ctrl_g && !editing {
            run = Some(2);
        }
        // Consumed so egui doesn't activate its own focused action row (Tab moves that focus
        // one behind st.action). handle_keys already ate the Enter that opened this dialog, so
        // any Enter that reaches here is a real in-dialog press. The goal × restores focus, so
        // Enter after an unlink still runs st.action (save). Skip save when a chip/button stole
        // focus and action is still "add" — otherwise Enter both toggles a date and adds.
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) && (input.has_focus() || st.action != 0) {
            run = Some(st.action);
        }
        footer_hints(ui, &[("Tab", "Next action"), ("Esc", "Close")]);

        match run {
            Some(0) if parsed.title.is_empty() => {
                st.msg = Some("Add a title".into());
                input.request_focus();
            }
            Some(0) => {
                let task = new_task_from_quickadd(&parsed, goal, &st);
                let instance_only = st.recurrence_id.is_some() && st.edit_scope == EditScope::Instance;
                let following = st.recurrence_id.is_some() && st.edit_scope == EditScope::Following;
                let series_start =
                    st.series_start.as_deref().and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
                if instance_only {
                    // Detach this row only; never rewrite the series from an instance due date.
                    save = Some((st.edit.map(|e| e.0), task));
                } else if following {
                    if let Some(rule) = st.rule() {
                        save_series = Some((st.edit.map(|e| e.0), st.recurrence_id, task, rule, series_start, true));
                    } else {
                        st.msg = Some("Pick a repeat for this and following".into());
                        input.request_focus();
                    }
                } else if let Some(rule) = st.rule() {
                    save_series = Some((st.edit.map(|e| e.0), st.recurrence_id, task, rule, series_start, false));
                } else if let Some(rid) = st.recurrence_id {
                    // Whole series + Repeat None → delete the series.
                    delete_series = Some(rid);
                    if let Some(id) = st.edit.map(|e| e.0) {
                        save = Some((Some(id), task));
                    }
                } else {
                    save = Some((st.edit.map(|e| e.0), task));
                }
            }
            Some(1) => goto = Some(Overlay::LogMetric(LogMetricState::new())),
            Some(_) => go_goals = true,
            None => {}
        }
    });

    if let Some(rid) = delete_series {
        let today = app.cache.today;
        app.run(|db| {
            db.delete_recurrence(rid)?;
            if let Some((Some(id), task)) = save.take() {
                // Keep the edited row as a one-off after the series is gone.
                db.update_task(id, &task)?;
            }
            db.generate_recurrences(today)
        });
        return None;
    }
    if let Some((edit, task)) = save {
        app.run(|db| match edit {
            Some(id) => db.update_task(id, &task),
            None => db.add_task(&task).map(|_| ()),
        });
        return None;
    }
    if let Some((edit, recurrence_id, task, rule, series_start, split_following)) = save_series {
        let today = app.cache.today;
        // New series: anchor from due/today. Existing series: keep stored start (never instance due).
        let start = series_start
            .or_else(|| task.due_date.as_deref().and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()))
            .unwrap_or(today);
        let rule_json = match serde_json::to_string(&rule) {
            Ok(j) => j,
            Err(e) => {
                app.error = Some(e.to_string());
                return Some(st);
            }
        };
        app.run(|db| {
            if split_following {
                let Some(rid) = recurrence_id else { return Ok(()) };
                // Split at this instance's due (or today): end the old series the day before.
                let from = task
                    .due_date
                    .as_deref()
                    .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
                    .unwrap_or(today);
                if let Some(end_old) = from.pred_opt() {
                    db.set_recurrence_end_date(rid, Some(end_old))?;
                    db.regenerate_recurrence(rid, today)?;
                }
                let lead = recur::default_lead_days(&rule);
                let new_rid =
                    db.add_recurrence(&task.title, task.goal_id, &task.priority, &task.tags, &rule_json, from, lead)?;
                if let Some(id) = edit {
                    // Drop the edited occurrence; the new series regenerates it.
                    db.delete_task(id)?;
                }
                db.regenerate_recurrence(new_rid, today)?;
                return Ok(());
            }
            match (edit, recurrence_id) {
                (_, Some(rid)) => {
                    // Preserve series start_date — instance due must not hijack the anchor.
                    db.update_recurrence_meta(rid, &task.title, task.goal_id, &task.priority, &task.tags, &rule_json)?;
                    db.regenerate_recurrence(rid, today)?;
                }
                (Some(id), None) => {
                    let lead = recur::default_lead_days(&rule);
                    db.add_recurrence(&task.title, task.goal_id, &task.priority, &task.tags, &rule_json, start, lead)?;
                    db.delete_task(id)?;
                    db.generate_recurrences(today)?;
                }
                (None, None) => {
                    let lead = recur::default_lead_days(&rule);
                    let rid = db.add_recurrence(
                        &task.title,
                        task.goal_id,
                        &task.priority,
                        &task.tags,
                        &rule_json,
                        start,
                        lead,
                    )?;
                    db.regenerate_recurrence(rid, today)?;
                }
            }
            Ok(())
        });
        return None;
    }
    if let Some(next) = goto {
        app.overlay = next;
        return None;
    }
    if go_goals {
        app.goto(Screen::Goals);
        return None;
    }
    Some(st)
}

fn search(app: &mut App, ctx: &egui::Context, mut st: SearchState) -> Overlay {
    let mut open: Option<SearchHit> = None;
    modal("search", modal_offset(app)).show(ctx, |ui| {
        ui.set_min_width(584.0);
        modal_label(ui, "Search");
        let (down, up) = ui.input_mut(|i| {
            (i.consume_key(Modifiers::NONE, Key::ArrowDown), i.consume_key(Modifiers::NONE, Key::ArrowUp))
        });
        let input =
            ui.add(TextEdit::singleline(&mut st.query).hint_text("Goals and tasks").desired_width(f32::INFINITY));
        if st.focus {
            input.request_focus();
            st.focus = false;
        }
        if input.changed() {
            st.hits = match app.db.search(&st.query, 8) {
                Ok(h) => h,
                Err(e) => {
                    app.error = Some(crate::db::format_db_error(e));
                    Vec::new()
                }
            };
            st.selected = 0;
        }
        if down {
            st.selected = (st.selected + 1).min(st.hits.len().saturating_sub(1));
        }
        if up {
            st.selected = st.selected.saturating_sub(1);
        }
        ui.add_space(6.0);
        for (i, hit) in st.hits.iter().enumerate() {
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
            let on = i == st.selected || resp.hovered();
            if on {
                ui.painter().rect_filled(rect, CornerRadius::same(6), theme::ACCENT.gamma_multiply(0.18));
            }
            let kind = if hit.is_task { "Task" } else { "Goal" };
            ui.painter().text(
                rect.left_center() + vec2(10.0, 0.0),
                egui::Align2::LEFT_CENTER,
                &hit.title,
                FontId::proportional(14.0),
                theme::TEXT,
            );
            let detail = if hit.detail.is_empty() { kind.to_string() } else { format!("{kind}, {}", hit.detail) };
            ui.painter().text(
                rect.right_center() - vec2(10.0, 0.0),
                egui::Align2::RIGHT_CENTER,
                detail,
                FontId::proportional(12.0),
                theme::MUTED,
            );
            if resp.clicked() {
                open = Some(hit.clone());
            }
        }
        if st.hits.is_empty() && !st.query.trim().is_empty() {
            ui.label(RichText::new("No matches").size(12.0).color(theme::MUTED));
        }
        footer_hints(ui, &[("Up Down", "Move"), ("Enter", "Open"), ("Esc", "Close")]);
        if input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            match st.hits.get(st.selected) {
                Some(h) => open = Some(h.clone()),
                None => input.request_focus(),
            }
        }
    });

    let Some(hit) = open else { return Overlay::Search(st) };
    if hit.is_task {
        match app.db.list_tasks(true).map(|ts| ts.into_iter().find(|t| t.id == hit.id)) {
            Ok(Some(t)) => return Overlay::QuickAdd(QuickAddState::editing(&t)),
            Ok(None) => {}
            Err(e) => app.error = Some(crate::db::format_db_error(e)),
        }
    } else if let Some(i) = app.cache.goals.iter().position(|g| g.goal.id == hit.id) {
        app.goto(Screen::Goals);
        app.selected = Some(i);
        app.scroll_to_selected = true;
    }
    Overlay::None
}

/// Dims everything behind the overlay; returns true when the dimmed area is clicked.
fn backdrop(ctx: &egui::Context) -> bool {
    let screen = ctx.screen_rect();
    egui::Area::new(egui::Id::new("overlay_backdrop"))
        .order(Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(rect, CornerRadius::ZERO, Color32::from_black_alpha(180));
            resp.clicked()
        })
        .inner
}

/// Horizontal shift so the sheet centres on the content pane, not the whole window.
pub fn modal_offset(app: &App) -> f32 {
    if app.focus_mode {
        0.0
    } else if app.screen == Screen::Goals {
        250.0 // sidebar 200 + goal list 300, halved
    } else {
        100.0 // sidebar 200 / 2
    }
}

/// Clamp a center-anchored `desired` offset so a window of `win_w` stays inside `screen_w`.
pub fn clamp_center_offset(desired: f32, screen_w: f32, win_w: f32) -> f32 {
    const EDGE: f32 = 8.0;
    let half = win_w / 2.0;
    let min_center = EDGE + half;
    let max_center = (screen_w - EDGE - half).max(min_center);
    let center = (screen_w / 2.0 + desired).clamp(min_center, max_center);
    center - screen_w / 2.0
}

/// Like [`modal_offset`], but clamped so a window of `win_w` stays inside `screen_w` (8px edge).
pub fn modal_offset_clamped(app: &App, screen_w: f32, win_w: f32) -> f32 {
    clamp_center_offset(modal_offset(app), screen_w, win_w)
}

pub fn modal(id: &str, offset_x: f32) -> egui::Window<'static> {
    modal_anchored(id, offset_x, 120.0)
}

/// Like [`modal`], but with a custom top offset (e.g. handoff in a short focus-mode window).
pub fn modal_anchored(id: &str, offset_x: f32, top: f32) -> egui::Window<'static> {
    egui::Window::new(id.to_owned())
        .title_bar(false)
        .order(Order::Foreground)
        .anchor(Align2::CENTER_TOP, vec2(offset_x, top))
        .resizable(false)
        .collapsible(false)
        .frame(
            Frame::new()
                .fill(theme::ELEVATED)
                .stroke(egui::Stroke::new(1.0_f32, theme::BORDER_STRONG))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::symmetric(18, 14))
                .shadow(egui::Shadow { offset: [0, 16], blur: 40, spread: 0, color: Color32::from_black_alpha(180) }),
        )
}

struct MetricOption {
    id: i64,
    label: String,
    unit: String,
    latest: Option<f64>,
    target: f64,
}

/// Returns the state if the overlay should stay open.
fn log_metric(app: &mut App, ctx: &egui::Context, mut st: LogMetricState) -> Option<LogMetricState> {
    let options: Vec<MetricOption> = app
        .cache
        .goals
        .iter()
        .flat_map(|g| {
            g.metrics.iter().map(move |m| MetricOption {
                id: m.metric.id,
                label: format!("{} ({})", m.metric.name, g.goal.title),
                unit: m.metric.unit.clone(),
                latest: m.latest,
                target: m.metric.target,
            })
        })
        .collect();

    let mut save: Option<(i64, f64, Option<String>)> = None;
    modal("log_metric", modal_offset(app)).show(ctx, |ui| {
        ui.set_min_width(468.0);
        modal_label(ui, "Log metric");
        if options.is_empty() {
            ui.label(RichText::new("No metrics yet. Add a metric on a goal first.").color(theme::TEXT_2));
            return;
        }
        st.metric_idx = st.metric_idx.min(options.len() - 1);
        egui::ComboBox::from_id_salt("metric_pick")
            .selected_text(options[st.metric_idx].label.as_str())
            .width(468.0)
            .show_ui(ui, |ui| {
                for (i, o) in options.iter().enumerate() {
                    ui.selectable_value(&mut st.metric_idx, i, o.label.as_str());
                }
            });
        let opt = &options[st.metric_idx];
        let latest = opt.latest.map_or("none yet".to_string(), |v| format!("{v}"));
        ui.label(
            RichText::new(format!(
                "Latest {latest}. Target {}",
                crate::ui::goals::with_unit(&opt.target.to_string(), &opt.unit)
            ))
            .size(12.0)
            .color(theme::MUTED),
        );
        ui.add_space(4.0);
        let value = ui.add(
            TextEdit::singleline(&mut st.value).hint_text(format!("Value ({})", opt.unit)).desired_width(f32::INFINITY),
        );
        if st.focus {
            value.request_focus();
            st.focus = false;
        }
        let note = ui.add(TextEdit::singleline(&mut st.note).hint_text("Note (optional)").desired_width(f32::INFINITY));
        let enter = (value.lost_focus() || note.lost_focus()) && ui.input(|i| i.key_pressed(Key::Enter));
        if let Some(msg) = &st.msg {
            ui.label(RichText::new(msg).size(12.0).color(theme::DANGER));
        }
        footer_hints(ui, &[("Enter", "save"), ("Esc", "cancel")]);
        if enter {
            match st.value.trim().parse::<f64>() {
                Ok(v) if v.is_finite() => {
                    let note = st.note.trim();
                    save = Some((opt.id, v, (!note.is_empty()).then(|| note.to_string())));
                }
                _ => {
                    st.msg = Some("Enter a number, e.g. 7 or 7.5".into());
                    value.request_focus();
                }
            }
        }
    });

    if let Some((id, v, note)) = save {
        let today = app.cache.today;
        app.run(|db| db.add_entry(id, today, v, note.as_deref(), crate::models::WriteSource::User));
        return None;
    }
    Some(st)
}

/// Build a `NewTask` from Quick Add parse output, preserving Details-only fields on edit.
fn new_task_from_quickadd(parsed: &quickadd::Parsed, goal: Option<i64>, st: &QuickAddState) -> NewTask {
    let editing = st.edit.is_some();
    let due_date = parsed.due.map(|d| d.to_string());
    let due_time = match (parsed.time, editing, due_date.is_some()) {
        (Some(t), _, _) => Some(t.format("%H:%M").to_string()),
        (None, true, true) => st.kept_due_time.clone(),
        _ => None,
    };
    let (remind_at, remind_offset_min) = match (&parsed.remind, parsed.due, parsed.time) {
        (Some(crate::quickadd::RemindSpec::Off), _, _) => (None, None),
        (Some(crate::quickadd::RemindSpec::BeforeDue { minutes }), Some(due), time) => {
            let t = time.unwrap_or_else(|| chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap());
            let at = (due.and_time(t) - chrono::Duration::minutes(*minutes)).format("%Y-%m-%dT%H:%M:%S").to_string();
            (Some(at), Some(*minutes))
        }
        // Edit with a time token: keep offset and recompute; if there was no remind, at-due default.
        (None, Some(due), Some(time)) if editing => match remind_after_due_edit(st, Some(due), due_time.as_deref()) {
            (None, None) => {
                let at = due.and_time(time).format("%Y-%m-%dT%H:%M:%S").to_string();
                (Some(at), Some(0))
            }
            other => other,
        },
        (None, Some(due), Some(time)) => {
            // New task: default remind at due time when a time token is present.
            let at = due.and_time(time).format("%Y-%m-%dT%H:%M:%S").to_string();
            (Some(at), Some(0))
        }
        _ if editing => remind_after_due_edit(st, parsed.due, due_time.as_deref()),
        _ => (None, None),
    };
    NewTask {
        goal_id: goal,
        milestone_id: None,
        title: parsed.title.clone(),
        due_date,
        priority: parsed.priority.unwrap_or("medium").to_string(),
        tags: parsed.tags.join(" "),
        notes: if editing { st.kept_notes.clone() } else { String::new() },
        due_time,
        remind_at,
        remind_offset_min,
        source: crate::models::WriteSource::User,
        source_agent_id: None,
    }
}

/// When Quick Add changes/clears due without a `~` token: move offset/absolute remind, or clear.
fn remind_after_due_edit(
    st: &QuickAddState,
    new_due: Option<NaiveDate>,
    due_time: Option<&str>,
) -> (Option<String>, Option<i64>) {
    let Some(new_due) = new_due else {
        return (None, None);
    };
    let new_due_key = new_due.to_string();
    let due_same = st.kept_due_date.as_deref() == Some(new_due_key.as_str());
    let time_same = due_time == st.kept_due_time.as_deref();
    if due_same && time_same {
        return (st.kept_remind_at.clone(), st.kept_remind_offset_min);
    }
    let time = due_time
        .and_then(|t| chrono::NaiveTime::parse_from_str(t, "%H:%M").ok())
        .unwrap_or_else(|| chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap());
    if let Some(offset) = st.kept_remind_offset_min {
        let at = (new_due.and_time(time) - chrono::Duration::minutes(offset)).format("%Y-%m-%dT%H:%M:%S").to_string();
        return (Some(at), Some(offset));
    }
    // Absolute remind: shift by day delta when the date moves; leave alone for same-day time edits.
    if due_same {
        return (st.kept_remind_at.clone(), None);
    }
    let Some(old_at) = st.kept_remind_at.as_deref() else {
        return (None, None);
    };
    let Some(old_due) = st.kept_due_date.as_deref().and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()) else {
        return (st.kept_remind_at.clone(), None);
    };
    let Ok(old_remind) = chrono::NaiveDateTime::parse_from_str(old_at, "%Y-%m-%dT%H:%M:%S") else {
        return (st.kept_remind_at.clone(), None);
    };
    let shifted = old_remind + chrono::Duration::days((new_due - old_due).num_days());
    (Some(shifted.format("%Y-%m-%dT%H:%M:%S").to_string()), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(t: &[&str]) -> Vec<String> {
        t.iter().map(|s| s.to_string()).collect()
    }

    const GOALS: [(i64, &str, &str); 2] = [(1, "Run a marathon", "Fitness"), (2, "Learn Rust", "Career")];

    #[test]
    fn editing_keeps_a_goal_that_was_not_linked_by_tag() {
        // e.g. a task from an imported plan: goal 2, no tags at all.
        assert_eq!(task_goal(&[], Some(2), &[], &GOALS), Some(2));
    }

    #[test]
    fn removing_the_goal_tag_unlinks_the_task() {
        assert_eq!(task_goal(&[], Some(1), &tags(&["fitness"]), &GOALS), None);
    }

    #[test]
    fn a_tag_decides_the_goal() {
        assert_eq!(task_goal(&tags(&["career"]), Some(1), &tags(&["fitness"]), &GOALS), Some(2));
        assert_eq!(task_goal(&tags(&["fitness"]), None, &[], &GOALS), Some(1));
    }

    #[test]
    fn esc_clears_typed_input_before_closing() {
        let mut quick = Overlay::QuickAdd(QuickAddState::new());
        assert!(!quick.has_unsaved_input());
        if let Overlay::QuickAdd(st) = &mut quick {
            st.text = "Buy milk".into();
        }
        assert!(quick.has_unsaved_input());
        quick.discard_input();
        assert!(!quick.has_unsaved_input());

        let mut metric = Overlay::LogMetric(LogMetricState::new());
        if let Overlay::LogMetric(st) = &mut metric {
            st.value = "7".into();
        }
        assert!(metric.has_unsaved_input());
        metric.discard_input();
        assert!(!metric.has_unsaved_input());

        assert!(!Overlay::Search(SearchState::new()).has_unsaved_input());
    }

    fn sample_task() -> Task {
        Task {
            id: 7,
            goal_id: None,
            milestone_id: None,
            title: "Call dentist".into(),
            due_date: Some("2026-12-20".into()),
            priority: "medium".into(),
            tags: String::new(),
            done_at: None,
            recurrence_id: None,
            occurrence_date: None,
            detached: false,
            snooze_until: None,
            notes: "Bring insurance card".into(),
            due_time: Some("15:30".into()),
            remind_at: Some("2026-12-20T15:00:00".into()),
            remind_offset_min: Some(30),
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
    fn quickadd_edit_preserves_notes_due_time_and_remind() {
        let st = QuickAddState::editing(&sample_task());
        // Title-only re-save (no @time / ~remind tokens) must not blank Details fields.
        let parsed =
            quickadd::parse("Call dentist @2026-12-20", chrono::NaiveDate::from_ymd_opt(2026, 12, 14).unwrap());
        let out = new_task_from_quickadd(&parsed, None, &st);
        assert_eq!(out.notes, "Bring insurance card");
        assert_eq!(out.due_time.as_deref(), Some("15:30"));
        assert_eq!(out.remind_at.as_deref(), Some("2026-12-20T15:00:00"));
        assert_eq!(out.remind_offset_min, Some(30));
    }

    #[test]
    fn quickadd_edit_moves_offset_remind_when_due_changes() {
        let st = QuickAddState::editing(&sample_task());
        let parsed =
            quickadd::parse("Call dentist @2026-12-22", chrono::NaiveDate::from_ymd_opt(2026, 12, 14).unwrap());
        let out = new_task_from_quickadd(&parsed, None, &st);
        assert_eq!(out.due_time.as_deref(), Some("15:30"));
        assert_eq!(out.remind_offset_min, Some(30));
        assert_eq!(out.remind_at.as_deref(), Some("2026-12-22T15:00:00"));
    }

    #[test]
    fn quickadd_edit_shifts_absolute_remind_when_due_changes() {
        let mut task = sample_task();
        task.remind_offset_min = None;
        task.remind_at = Some("2026-12-20T08:00:00".into());
        let st = QuickAddState::editing(&task);
        let parsed =
            quickadd::parse("Call dentist @2026-12-23", chrono::NaiveDate::from_ymd_opt(2026, 12, 14).unwrap());
        let out = new_task_from_quickadd(&parsed, None, &st);
        assert_eq!(out.remind_offset_min, None);
        assert_eq!(out.remind_at.as_deref(), Some("2026-12-23T08:00:00"));
    }

    #[test]
    fn quickadd_edit_clears_remind_when_due_removed() {
        let st = QuickAddState::editing(&sample_task());
        let parsed = quickadd::parse("Call dentist", chrono::NaiveDate::from_ymd_opt(2026, 12, 14).unwrap());
        let out = new_task_from_quickadd(&parsed, None, &st);
        assert!(out.due_date.is_none());
        assert!(out.due_time.is_none());
        assert!(out.remind_at.is_none());
        assert!(out.remind_offset_min.is_none());
    }

    #[test]
    fn quickadd_edit_recomputes_offset_remind_when_only_time_changes() {
        let st = QuickAddState::editing(&sample_task()); // due 15:30, offset 30 → remind 15:00
        let parsed =
            quickadd::parse("Call dentist @2026-12-20 @6pm", chrono::NaiveDate::from_ymd_opt(2026, 12, 14).unwrap());
        let out = new_task_from_quickadd(&parsed, None, &st);
        assert_eq!(out.due_time.as_deref(), Some("18:00"));
        assert_eq!(out.remind_offset_min, Some(30));
        assert_eq!(out.remind_at.as_deref(), Some("2026-12-20T17:30:00"));
    }

    #[test]
    fn quickadd_edit_adds_at_due_remind_when_time_added_without_prior_remind() {
        let mut task = sample_task();
        task.remind_at = None;
        task.remind_offset_min = None;
        task.due_time = None;
        let st = QuickAddState::editing(&task);
        let parsed =
            quickadd::parse("Call dentist @2026-12-20 @6pm", chrono::NaiveDate::from_ymd_opt(2026, 12, 14).unwrap());
        let out = new_task_from_quickadd(&parsed, None, &st);
        assert_eq!(out.due_time.as_deref(), Some("18:00"));
        assert_eq!(out.remind_offset_min, Some(0));
        assert_eq!(out.remind_at.as_deref(), Some("2026-12-20T18:00:00"));
    }
}
