//! Goals: a 300px goal list and a detail pane with the plan status, milestones, metrics (and the
//! selected metric's trend), habits and linked tasks. The framework (problem, root cause, design)
//! sits in a collapsed section that Enter expands.

use chrono::{Datelike, NaiveDate};
use eframe::egui::{
    self, vec2, Align, Align2, CornerRadius, FontId, Frame, Layout, Margin, RichText, ScrollArea, Sense, Stroke,
    StrokeKind, Ui,
};
use egui_plot::{HLine, Line, LineStyle, Plot, PlotPoints, Points};

use crate::app::{now_iso, App, Cache, GoalDraft, GoalView, MetricView};
use crate::db::metric_fraction;
use crate::models::{Goal, Milestone};
use crate::theme;

enum Act {
    Select(usize),
    Milestone(i64, bool),
    Task(i64, bool),
    SetStart(i64),
    StartToday(i64),
    SaveText(i64),
    SetArea(i64, String),
    SelectMetric(i64),
    ClearFilter,
}

pub fn show(app: &mut App, ui: &mut Ui) {
    sync_draft(app);
    let mut acts: Vec<Act> = Vec::new();
    {
        let cache = &app.cache;
        let selected = app.selected;
        let scroll = app.scroll_to_selected;
        let filter = app.area_filter.as_deref();
        let metric_sel = app.metric_sel;
        let draft = &mut app.goal_draft;
        egui::SidePanel::left("goal_list")
            .exact_width(300.0)
            .resizable(false)
            .frame(Frame::new().fill(theme::LIST_BG))
            .show_inside(ui, |ui| list(ui, cache, filter, selected, scroll, &mut acts));
        egui::CentralPanel::default().frame(Frame::new().fill(theme::CANVAS)).show_inside(ui, |ui| {
            match selected.and_then(|i| cache.goals.get(i)) {
                Some(g) => detail(ui, cache, g, draft, metric_sel, &mut acts),
                None => {
                    ui.add_space(28.0);
                    let text = if cache.goals.is_empty() {
                        "No goals yet. Press N to add one, or import your plan on the Data screen (press 4)."
                    } else {
                        "No goals in this area yet. Press N to add one."
                    };
                    ui.horizontal(|ui| {
                        ui.add_space(40.0);
                        ui.label(RichText::new(text).color(theme::TEXT_2));
                    });
                }
            }
        });
    }
    app.scroll_to_selected = false;
    apply(app, acts);
}

/// Rebuilds the text drafts when the selection changes or after any reload.
fn sync_draft(app: &mut App) {
    let Some(g) = app.selected.and_then(|i| app.cache.goals.get(i)) else { return };
    if app.goal_draft.stale || app.goal_draft.goal_id != g.goal.id {
        let open = app.goal_draft.open_framework;
        app.goal_draft = GoalDraft::from_goal(&g.goal);
        app.goal_draft.open_framework = open;
    }
}

fn apply(app: &mut App, acts: Vec<Act>) {
    for act in acts {
        match act {
            Act::Select(i) => app.selected = Some(i),
            Act::Milestone(id, done) => app.run(|db| db.set_milestone_done(id, done)),
            Act::Task(id, done) => {
                let now = now_iso();
                app.run(|db| db.set_task_done(id, done.then_some(now.as_str())));
            }
            Act::SetStart(id) => {
                let text = app.goal_draft.start.trim().to_string();
                let parsed = if text.is_empty() { Ok(None) } else { text.parse::<NaiveDate>().map(Some) };
                match parsed {
                    Ok(date) => app.run(|db| db.set_goal_start(id, date)),
                    Err(_) => app.goal_draft.start_err = Some("Use YYYY-MM-DD".into()),
                }
            }
            Act::StartToday(id) => {
                let today = app.cache.today;
                app.run(|db| db.set_goal_start(id, Some(today)));
            }
            Act::SaveText(id) => {
                let d = &app.goal_draft;
                let text = |s: &str| {
                    let s = s.trim();
                    (!s.is_empty()).then(|| s.to_string())
                };
                let (p, r, ds) = (text(&d.problem), text(&d.root_cause), text(&d.design));
                let unchanged = app
                    .cache
                    .goals
                    .iter()
                    .find(|g| g.goal.id == id)
                    .is_some_and(|g| g.goal.problem == p && g.goal.root_cause == r && g.goal.design == ds);
                if !unchanged {
                    app.run(|db| db.update_goal_text(id, p.as_deref(), r.as_deref(), ds.as_deref()));
                }
            }
            Act::SetArea(id, area) => app.run(|db| db.set_goal_area(id, &area)),
            Act::SelectMetric(id) => app.metric_sel = Some(id),
            Act::ClearFilter => app.goto(crate::app::Screen::Goals),
        }
    }
}

// ---------- Goal list ----------

fn list(ui: &mut Ui, cache: &Cache, filter: Option<&str>, selected: Option<usize>, scroll: bool, acts: &mut Vec<Act>) {
    ui.add_space(10.0);
    if let Some(area) = filter {
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.label(RichText::new(area.to_uppercase()).size(11.0).color(theme::MUTED));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(12.0);
                if ui
                    .add(egui::Button::new(RichText::new("Show all").size(11.5).color(theme::TEXT_2)).small())
                    .clicked()
                {
                    acts.push(Act::ClearFilter);
                }
            });
        });
        ui.add_space(4.0);
    }
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        for i in cache.goal_indices(filter) {
            let g = &cache.goals[i];
            let id = ui.id().with(("goal_row", g.goal.id));
            let width = ui.available_width() - 16.0;
            let (rect, resp) = ui.allocate_exact_size(vec2(width, 56.0), Sense::click());
            let rect = rect.translate(vec2(8.0, 0.0));
            let is_sel = selected == Some(i);
            let h = ui.ctx().animate_bool_with_time(id.with("bg"), resp.contains_pointer() || is_sel, 0.10);
            let r = CornerRadius::same(8);
            ui.painter().rect_filled(rect, r, theme::ELEVATED.gamma_multiply(h));
            if is_sel {
                ui.painter().rect_stroke(rect.shrink(0.75), r, Stroke::new(1.5_f32, theme::ACCENT), StrokeKind::Inside);
            }
            let inner = rect.shrink2(vec2(12.0, 0.0));
            let p = ui.painter();
            p.text(
                inner.left_top() + vec2(0.0, 10.0),
                Align2::LEFT_TOP,
                ellipsize(&g.goal.title, 32),
                FontId::proportional(14.0),
                theme::TEXT,
            );
            p.text(
                inner.left_top() + vec2(0.0, 31.0),
                Align2::LEFT_TOP,
                &g.goal.category,
                FontId::proportional(12.0),
                theme::MUTED,
            );
            let pct = g.progress.map_or("—".to_string(), |v| format!("{:.0}%", v * 100.0));
            p.text(inner.right_top() + vec2(0.0, 28.0), Align2::RIGHT_TOP, pct, FontId::monospace(12.0), theme::TEXT_2);
            if let Some(v) = g.progress {
                let bar_w = 36.0;
                let bar =
                    egui::Rect::from_min_size(egui::pos2(inner.right() - bar_w, inner.top() + 44.0), vec2(bar_w, 3.0));
                let r = CornerRadius::same(2);
                p.rect_filled(bar, r, theme::HAIRLINE);
                let mut fill = bar;
                fill.set_width(bar.width() * (v as f32).clamp(0.0, 1.0));
                p.rect_filled(fill, r, theme::ACCENT);
            }
            if is_sel && scroll {
                resp.scroll_to_me(None);
            }
            if resp.clicked() {
                acts.push(Act::Select(i));
            }
        }
    });
}

fn ellipsize(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max - 1).collect::<String>().trim_end())
    }
}

// ---------- Detail pane ----------

fn detail(ui: &mut Ui, cache: &Cache, g: &GoalView, d: &mut GoalDraft, metric_sel: Option<i64>, acts: &mut Vec<Act>) {
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        Frame::new().inner_margin(Margin::symmetric(40, 28)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let line = format!("{}  ·  {}", g.goal.category.to_uppercase(), plan_phase(&g.goal, cache.today));
                ui.label(RichText::new(line).monospace().size(11.5).color(theme::ACCENT_TEXT));
                if g.goal.start_date.is_none() {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(RichText::new("Start today").size(12.0).color(theme::TEXT_2)).small(),
                            )
                            .clicked()
                        {
                            acts.push(Act::StartToday(g.goal.id));
                        }
                    });
                }
            });
            ui.heading(&g.goal.title);
            if let Some(why) = &g.goal.why {
                ui.label(RichText::new(format!("Why: {why}")).color(theme::TEXT_2));
            }

            framework(ui, cache, g, d, acts);
            milestones(ui, cache, g, acts);
            metrics(ui, g, metric_sel, acts);
            habits(ui, cache, g);
            tasks(ui, cache, g, acts);
            ui.add_space(48.0); // clear the 38px footer
        });
    });
}

fn section(ui: &mut Ui, text: &str) {
    ui.add_space(22.0);
    ui.label(RichText::new(text).size(11.0).color(theme::TEXT_2));
    ui.add_space(6.0);
}

/// Collapsed by default; holds the area, start date and the three framework fields.
fn framework(ui: &mut Ui, cache: &Cache, g: &GoalView, d: &mut GoalDraft, acts: &mut Vec<Act>) {
    let goal_id = g.goal.id;
    let written = [&d.problem, &d.root_cause, &d.design].iter().filter(|s| !s.trim().is_empty()).count();
    let force_open = std::mem::take(&mut d.open_framework);
    ui.add_space(18.0);
    egui::CollapsingHeader::new(
        RichText::new(format!("PLAN & FRAMEWORK  ·  {written}/3 written")).size(11.0).color(theme::MUTED),
    )
    .id_salt(("framework", goal_id))
    .default_open(false)
    .open(force_open.then_some(true))
    .show(ui, |ui| {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Area").size(12.0).color(theme::TEXT_2));
            egui::ComboBox::from_id_salt(("area_pick", goal_id)).selected_text(g.goal.category.as_str()).show_ui(
                ui,
                |ui| {
                    for a in &cache.areas {
                        if ui.selectable_label(*a == g.goal.category, a).clicked() && *a != g.goal.category {
                            acts.push(Act::SetArea(goal_id, a.clone()));
                        }
                    }
                },
            );
            ui.add_space(14.0);
            ui.label(RichText::new("Start date").size(12.0).color(theme::TEXT_2));
            let r = ui.add(egui::TextEdit::singleline(&mut d.start).hint_text("YYYY-MM-DD").desired_width(110.0));
            if r.changed() {
                d.start_err = None;
            }
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button("Set").clicked() || enter {
                acts.push(Act::SetStart(goal_id));
            }
            if ui.button("Today").clicked() {
                acts.push(Act::StartToday(goal_id));
            }
            if let Some(err) = &d.start_err {
                ui.label(RichText::new(err).size(12.0).color(theme::DANGER));
            }
        });
        ui.add_space(8.0);
        for (i, (label, hint, text)) in [
            ("Problem", "What is standing between you and this goal?", &mut d.problem),
            ("Root cause and solution", "Why does that happen, and what fixes it?", &mut d.root_cause),
            ("Design", "The plan: how you will execute.", &mut d.design),
        ]
        .into_iter()
        .enumerate()
        {
            ui.label(RichText::new(label).size(12.0).color(theme::TEXT_2));
            let r =
                ui.add(egui::TextEdit::multiline(text).hint_text(hint).desired_rows(2).desired_width(f32::INFINITY));
            if force_open && i == 0 {
                r.request_focus();
            }
            if r.lost_focus() {
                acts.push(Act::SaveText(goal_id));
            }
            ui.add_space(6.0);
        }
    });
}

/// Two columns of clickable cells: `D15` badge plus a wrapping title. Click toggles done.
fn milestones(ui: &mut Ui, cache: &Cache, g: &GoalView, acts: &mut Vec<Act>) {
    if g.milestones.is_empty() {
        return;
    }
    section(ui, "MILESTONES");
    let next_open = g.milestones.iter().find(|m| !m.done).map(|m| m.id);
    let gap = 12.0;
    let width = (ui.available_width() - gap) / 2.0;
    let style = |m: &Milestone| {
        let date = crate::db::milestone_date(g.goal.start_date.as_deref(), m.day);
        let overdue = !m.done && date.is_some_and(|d| d < cache.today);
        let (badge, text) = if m.done {
            (theme::MUTED, theme::MUTED)
        } else if overdue {
            (theme::DANGER, theme::TEXT_2)
        } else if Some(m.id) == next_open {
            (theme::ACCENT_TEXT, theme::TEXT)
        } else {
            (theme::MUTED, theme::TEXT_2)
        };
        (date, badge, text)
    };
    ui.spacing_mut().item_spacing = vec2(gap, 4.0);
    for pair in g.milestones.chunks(2) {
        // Lay out both titles first so the cells in a row share one height.
        let galleys: Vec<_> = pair
            .iter()
            .map(|m| {
                let (_, _, color) = style(m);
                ui.painter().layout(m.title.clone(), FontId::proportional(13.5), color, width - 56.0)
            })
            .collect();
        let height = galleys.iter().map(|g| g.size().y).fold(16.0_f32, f32::max) + 16.0;
        ui.horizontal(|ui| {
            for (m, galley) in pair.iter().zip(galleys) {
                let (date, badge, _) = style(m);
                let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
                let h = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.10);
                let p = ui.painter();
                p.rect_filled(rect, CornerRadius::same(8), theme::ELEVATED.gamma_multiply(h));
                p.text(
                    rect.min + vec2(10.0, 9.0),
                    Align2::LEFT_TOP,
                    format!("D{}", m.day),
                    FontId::monospace(11.5),
                    badge,
                );
                p.galley(rect.min + vec2(48.0, 8.0), galley, theme::TEXT);
                if m.done {
                    let o = rect.right_top() + vec2(-22.0, 10.0);
                    p.add(egui::Shape::line(
                        vec![o + vec2(0.0, 5.0), o + vec2(3.5, 8.5), o + vec2(10.0, 0.5)],
                        Stroke::new(1.75_f32, theme::ACCENT),
                    ));
                }
                let when =
                    date.map_or("Set a start date to see dates".to_string(), |d| d.format("%a %b %-d").to_string());
                let tip = format!("{when}  ·  click to mark {}", if m.done { "not done" } else { "done" });
                if resp.on_hover_text(tip).clicked() {
                    acts.push(Act::Milestone(m.id, !m.done));
                }
            }
        });
    }
}

fn metrics(ui: &mut Ui, g: &GoalView, metric_sel: Option<i64>, acts: &mut Vec<Act>) {
    if g.metrics.is_empty() {
        return;
    }
    section(ui, "METRICS");
    let shown = g
        .metrics
        .iter()
        .find(|m| Some(m.metric.id) == metric_sel)
        .or_else(|| g.metrics.iter().find(|m| !m.entries.is_empty()))
        .unwrap_or(&g.metrics[0]);
    ui.spacing_mut().item_spacing.y = 2.0;
    for m in &g.metrics {
        if metric_row(ui, m, m.metric.id == shown.metric.id).clicked() {
            acts.push(Act::SelectMetric(m.metric.id));
        }
    }
    chart(ui, shown);
}

/// Name, progress bar and `baseline → latest → target` on one row.
fn metric_row(ui: &mut Ui, m: &MetricView, selected: bool) -> egui::Response {
    let first = m.entries.first().map(|e| e.value);
    let fraction = metric_fraction(m.metric.baseline, m.metric.target, first, m.latest);
    let baseline = m.metric.baseline.or(first);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    let h = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || selected, 0.10);
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(8), theme::ELEVATED.gamma_multiply(h));
    let name = ellipsize(&m.metric.name, 30);
    p.text(rect.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, name, FontId::proportional(14.0), theme::TEXT);

    let values = format!(
        "{} → {} → {}",
        baseline.map_or("—".to_string(), num),
        m.latest.map_or("—".to_string(), num),
        with_unit(&num(m.metric.target), &m.metric.unit)
    );
    let values_w = 190.0;
    p.text(rect.right_center() - vec2(10.0, 0.0), Align2::RIGHT_CENTER, values, FontId::monospace(12.0), theme::TEXT_2);
    let left = rect.left() + 10.0 + 230.0;
    let right = rect.right() - 10.0 - values_w - 10.0;
    if right > left + 30.0 {
        let bar =
            egui::Rect::from_min_max(egui::pos2(left, rect.center().y - 2.0), egui::pos2(right, rect.center().y + 2.0));
        let r = CornerRadius::same(2);
        p.rect_filled(bar, r, theme::HAIRLINE);
        let mut fill = bar;
        fill.set_width(bar.width() * fraction.unwrap_or(0.0).clamp(0.0, 1.0) as f32);
        p.rect_filled(fill, r, theme::ACCENT);
    }
    resp
}

/// Compact trend with a dashed target line, for the selected metric.
fn chart(ui: &mut Ui, m: &MetricView) {
    section(ui, &m.metric.name.to_uppercase());
    if m.entries.is_empty() {
        ui.label(RichText::new("No entries yet. Press L to log one.").size(12.0).color(theme::MUTED));
        return;
    }
    let dated: Vec<(NaiveDate, f64)> =
        m.entries.iter().filter_map(|e| Some((e.date.parse::<NaiveDate>().ok()?, e.value))).collect();
    let (Some(first), Some(last)) = (dated.first().copied(), dated.last().copied()) else { return };
    let pts: Vec<[f64; 2]> = dated.iter().map(|(d, v)| [d.num_days_from_ce() as f64, *v]).collect();
    let (x_first, x_last) = (first.0.num_days_from_ce() as f64, last.0.num_days_from_ce() as f64);

    let mut plot = Plot::new(("metric_plot", m.metric.id))
        .height(96.0)
        .allow_drag(false)
        .allow_zoom(false)
        .allow_scroll(false)
        .allow_boxed_zoom(false)
        .allow_double_click_reset(false)
        .show_axes([false, false])
        .show_grid(false)
        .show_x(false)
        .show_y(false)
        .include_y(m.metric.target)
        .include_x(x_last.max(x_first + 6.0));
    if let Some(b) = m.metric.baseline {
        plot = plot.include_y(b);
    }
    let target = m.metric.target;
    let up = m.metric.direction == "up";
    let low = dated.iter().map(|d| d.1).fold(target, f64::min);
    let high = dated.iter().map(|d| d.1).fold(target, f64::max);
    let room = (high - low).abs().max(1.0) * 0.3;
    plot = plot.include_y(if up { target + room } else { target - room });
    // Chip above the plot — not painted on the dashed target line.
    ui.horizontal(|ui| {
        theme::pill(ui, &format!("target {}", with_unit(&num(target), &m.metric.unit)), theme::ACCENT_TEXT);
    });
    ui.add_space(4.0);
    plot.show(ui, |p| {
        p.hline(HLine::new(target).color(theme::ACCENT).style(LineStyle::dashed_dense()).width(1.0_f32));
        p.line(Line::new(PlotPoints::from(pts.clone())).color(theme::ACCENT_TEXT).width(2.0_f32));
        p.points(Points::new(PlotPoints::from(pts)).color(theme::ACCENT_TEXT).radius(3.0_f32).filled(true));
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new(first.0.format("%b %-d").to_string()).monospace().size(11.0).color(theme::MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(last.0.format("%b %-d").to_string()).monospace().size(11.0).color(theme::MUTED));
        });
    });
}

fn habits(ui: &mut Ui, cache: &Cache, g: &GoalView) {
    let habits: Vec<_> = cache.habits.iter().filter(|h| h.habit.goal_id == g.goal.id).collect();
    if habits.is_empty() {
        return;
    }
    section(ui, "HABITS");
    for h in habits {
        ui.horizontal(|ui| {
            ui.set_min_height(28.0);
            ui.label(RichText::new(&h.habit.name).color(theme::TEXT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let target = h.habit.target_per_week;
                let color = if h.streak > 0 { theme::ACCENT_TEXT } else { theme::MUTED };
                let unit = if target >= 7 { "d" } else { "w" };
                ui.allocate_ui_with_layout(vec2(36.0, 20.0), Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(format!("{}{unit}", h.streak)).monospace().size(12.0).color(color));
                });
                theme::pips(ui, h.week_count.min(target) as usize, target as usize);
                ui.label(
                    RichText::new(format!("{}/{}", h.week_count, target)).monospace().size(12.0).color(theme::TEXT_2),
                );
            });
        });
    }
}

fn tasks(ui: &mut Ui, cache: &Cache, g: &GoalView, acts: &mut Vec<Act>) {
    let tasks: Vec<_> = cache.tasks.iter().filter(|t| t.goal_id == Some(g.goal.id)).collect();
    if tasks.is_empty() {
        return;
    }
    section(ui, "TASKS");
    for t in tasks {
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 28.0), Layout::right_to_left(Align::Center), |ui| {
            match t.priority.as_str() {
                "high" => theme::pill(ui, "high", theme::AMBER),
                "low" => theme::pill(ui, "low", theme::TEXT_2),
                _ => {}
            }
            if let Some(due) = &t.due_date {
                let (text, color) = crate::ui::tasklist::due_label(due, cache.today);
                ui.label(RichText::new(text).size(12.0).color(color));
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let was = t.done_at.is_some();
                let mut done = was;
                theme::check_box(ui, &mut done);
                if done != was {
                    acts.push(Act::Task(t.id, done));
                }
                let mut title = RichText::new(&t.title).color(if done { theme::MUTED } else { theme::TEXT });
                if done {
                    title = title.strikethrough();
                }
                ui.add(egui::Label::new(title).truncate()).on_hover_text(&t.title);
            });
        });
    }
}

// ---------- Helpers ----------

fn num(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

/// "8 /10" reads badly; units that start with '/' attach to the number.
pub fn with_unit(value: &str, unit: &str) -> String {
    if unit.starts_with('/') {
        format!("{value}{unit}")
    } else {
        format!("{value} {unit}").trim_end().to_string()
    }
}

/// Where the goal sits in its plan window, as shown in the detail header.
pub fn plan_phase(g: &Goal, today: NaiveDate) -> String {
    let Some(start) = g.start_date.as_deref().and_then(|s| s.parse::<NaiveDate>().ok()) else {
        return "NOT STARTED".into();
    };
    let day = (today - start).num_days();
    let end = crate::db::add_days(start, g.plan_days)
        .map_or("?".to_string(), |d| d.format("%b %-d").to_string().to_uppercase());
    if day < 0 {
        format!("STARTS {}", start.format("%b %-d").to_string().to_uppercase())
    } else if day <= g.plan_days {
        format!("DAY {day} / {}  ·  D-DAY {end}", g.plan_days)
    } else {
        format!("DAY {day} / {}  ·  ENDED {end}", g.plan_days)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn goal(start: Option<&str>, plan_days: i64) -> Goal {
        Goal {
            id: 1,
            title: "G".into(),
            category: "C".into(),
            why: None,
            start_date: start.map(Into::into),
            plan_days,
            problem: None,
            root_cause: None,
            design: None,
            status: "active".into(),
        }
    }

    #[test]
    fn plan_phase_phases() {
        let today: NaiveDate = "2026-12-02".parse().unwrap();
        assert_eq!(plan_phase(&goal(None, 90), today), "NOT STARTED");
        assert_eq!(plan_phase(&goal(Some("2026-12-12"), 90), today), "STARTS DEC 12");
        assert_eq!(plan_phase(&goal(Some("2026-11-20"), 90), today), "DAY 12 / 90  ·  D-DAY FEB 18");
        assert_eq!(plan_phase(&goal(Some("2026-08-01"), 30), today), "DAY 123 / 30  ·  ENDED AUG 31");
    }

    #[test]
    fn plan_phase_survives_dates_at_the_calendar_limit() {
        let today: NaiveDate = "2026-12-02".parse().unwrap();
        let last = NaiveDate::MAX.to_string();
        assert!(plan_phase(&goal(Some(&last), 90), today).starts_with("STARTS"));
        assert!(plan_phase(&goal(Some("2026-11-20"), i64::MAX), today).contains("D-DAY ?"));
    }

    #[test]
    fn units_attach_sensibly() {
        assert_eq!(with_unit("8", "/10"), "8/10");
        assert_eq!(with_unit("50", "applications"), "50 applications");
        assert_eq!(with_unit("3", ""), "3");
    }

    #[test]
    fn ellipsize_limits_length() {
        assert_eq!(ellipsize("short", 30), "short");
        assert_eq!(ellipsize("abcdefghij", 5), "abcd…");
    }
}
