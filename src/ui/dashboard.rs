//! Dashboard: today's effort, habit check-ins, and a compact goals summary.

use eframe::egui::{
    self, vec2, Align, Align2, CornerRadius, FontId, Layout, Margin, RichText, ScrollArea, Sense, Stroke, StrokeKind,
    Ui, UiBuilder,
};

use crate::app::{App, Cache, Draft, GoalView, HabitView};
use crate::theme;

enum Act {
    Habit(i64),
    SaveDaily,
    Select(usize),
    OpenGoal(usize),
}

const STREAK_W: f32 = 36.0;
const COL_GAP: f32 = 10.0;
const SCROLL_END_PAD: f32 = 48.0;

pub fn show(app: &mut App, ui: &mut Ui) {
    let mut acts: Vec<Act> = Vec::new();
    {
        let cache = &app.cache;
        let draft = &mut app.draft;
        let selected = app.selected;
        let scroll = app.scroll_to_selected;
        let habit_n = cache.habits.len();
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(Margin::symmetric(56, 28)).show(ui, |ui| {
                header(ui, cache);
                if cache.goals.is_empty() && cache.habits.is_empty() {
                    ui.add_space(24.0);
                    ui.label(
                        RichText::new("Nothing here yet. Import your plan on the Data screen (press 5).")
                            .color(theme::TEXT_2),
                    );
                    ui.add_space(SCROLL_END_PAD);
                    return;
                }
                effort_section(ui, cache, draft, &mut acts);
                habits_section(ui, &cache.habits, selected, scroll, &mut acts);
                goals_section(ui, &cache.goals, habit_n, selected, scroll, &mut acts);
                ui.add_space(SCROLL_END_PAD);
            });
        });
    }
    app.scroll_to_selected = false;
    apply(app, acts);
}

fn apply(app: &mut App, acts: Vec<Act>) {
    for act in acts {
        match act {
            Act::Habit(id) => {
                let today = app.cache.today;
                app.run(|db| db.toggle_habit(id, today).map(|_| ()));
            }
            Act::SaveDaily => {
                if app.flush_draft() {
                    app.reload();
                }
            }
            Act::Select(i) => {
                app.selected = Some(i);
            }
            Act::OpenGoal(i) => {
                app.goto(crate::app::Screen::Goals);
                app.selected = Some(i);
                app.scroll_to_selected = true;
            }
        }
    }
}

fn header(ui: &mut Ui, cache: &Cache) {
    let (done, total) = cache.day_completeness();
    ui.horizontal(|ui| {
        ui.heading("Dashboard");
        ui.add_space(6.0);
        ui.label(RichText::new(cache.today.format("%a %-d %b").to_string()).monospace().size(12.0).color(theme::MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(format!("{done} of {total} tasks + habits")).monospace().size(13.0).color(theme::TEXT_2),
            );
        });
    });
}

fn section(ui: &mut Ui, left: &str, right: &str) {
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(left).size(11.0).color(theme::TEXT_2));
        if !right.is_empty() {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(right).size(11.0).color(theme::TEXT_2));
            });
        }
    });
    ui.add_space(6.0);
}

fn effort_section(ui: &mut Ui, cache: &Cache, draft: &mut Draft, acts: &mut Vec<Act>) {
    let note = cache.weekly_effort.map_or(String::new(), |avg| format!("7-day average {avg:.0}%"));
    section(ui, "TODAY'S EFFORT", &note);
    ui.horizontal(|ui| {
        ui.spacing_mut().slider_width = 260.0;
        let r = ui.add(egui::Slider::new(&mut draft.effort, 0..=100).suffix("%"));
        if r.changed() {
            draft.effort_touched = true;
        }
        if r.drag_stopped() || (r.changed() && !r.dragged()) {
            acts.push(Act::SaveDaily);
        }
        if cache.daily.effort_pct.is_none() && !draft.effort_touched {
            ui.label(RichText::new("not logged yet").size(12.0).color(theme::MUTED));
        }
    });
    ui.add_space(6.0);
    for (label, hint, text) in [
        ("High point", "What went well today?", &mut draft.high),
        ("Low point", "What got in the way?", &mut draft.low),
    ] {
        ui.horizontal(|ui| {
            ui.add_sized([80.0, 20.0], egui::Label::new(RichText::new(label).size(12.0).color(theme::TEXT_2)));
            let r = ui.add(egui::TextEdit::singleline(text).hint_text(hint).desired_width(f32::INFINITY));
            if r.lost_focus() {
                acts.push(Act::SaveDaily);
            }
        });
    }
}

fn habits_section(ui: &mut Ui, habits: &[HabitView], selected: Option<usize>, scroll: bool, acts: &mut Vec<Act>) {
    if habits.is_empty() {
        return;
    }
    ui.add_space(16.0);
    let (label_rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
    let p = ui.painter();
    p.text(label_rect.left_center(), Align2::LEFT_CENTER, "HABITS", FontId::proportional(11.0), theme::TEXT_2);
    let pips_right = label_rect.right() - 12.0 - STREAK_W - COL_GAP;
    p.text(
        egui::pos2(pips_right, label_rect.center().y),
        Align2::RIGHT_CENTER,
        "THIS WEEK",
        FontId::proportional(11.0),
        theme::TEXT_2,
    );
    ui.add_space(6.0);

    ui.spacing_mut().item_spacing.y = 2.0;
    for (i, h) in habits.iter().enumerate() {
        let id = ui.id().with(("habit", h.habit.id));
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
        let is_sel = selected == Some(i);
        let hov = ui.ctx().animate_bool_with_time(id.with("bg"), resp.contains_pointer() || is_sel, 0.10);
        ui.painter().rect_filled(rect, CornerRadius::same(8), theme::ELEVATED.gamma_multiply(hov));
        if is_sel {
            ui.painter().rect_stroke(
                rect.shrink(0.75),
                CornerRadius::same(8),
                Stroke::new(1.5_f32, theme::ACCENT),
                StrokeKind::Inside,
            );
        }
        let mut row = ui.new_child(
            UiBuilder::new()
                .id_salt(id)
                .max_rect(rect.shrink2(vec2(12.0, 0.0)))
                .layout(Layout::left_to_right(Align::Center)),
        );
        let mut logged = h.logged_today;
        theme::check_box(&mut row, &mut logged);
        row.label(RichText::new(&h.habit.name).color(theme::TEXT));
        let target = h.habit.target_per_week;
        row.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = COL_GAP;
            ui.allocate_ui_with_layout(vec2(STREAK_W, 20.0), Layout::right_to_left(Align::Center), |ui| {
                let color = if h.streak > 0 { theme::ACCENT_TEXT } else { theme::MUTED };
                let unit = if target >= 7 { "d" } else { "w" };
                ui.label(RichText::new(format!("{}{unit}", h.streak)).monospace().size(12.0).color(color));
            });
            theme::pips(ui, h.week_count.min(target) as usize, target as usize);
            ui.label(RichText::new(format!("{}/{}", h.week_count, target)).monospace().size(12.0).color(theme::TEXT_2));
        });
        if is_sel && scroll {
            resp.scroll_to_me(None);
        }
        if resp.clicked() {
            acts.push(Act::Select(i));
        }
        if logged != h.logged_today {
            acts.push(Act::Habit(h.habit.id));
        }
    }
}

fn goals_section(
    ui: &mut Ui,
    goals: &[GoalView],
    habit_n: usize,
    selected: Option<usize>,
    scroll: bool,
    acts: &mut Vec<Act>,
) {
    if goals.is_empty() {
        return;
    }
    section(ui, "GOALS", &goals.len().to_string());
    ui.spacing_mut().item_spacing.y = 2.0;
    for (gi, g) in goals.iter().enumerate() {
        let idx = habit_n + gi;
        let id = ui.id().with(("dash_goal", g.goal.id));
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::click());
        let is_sel = selected == Some(idx);
        let hov = ui.ctx().animate_bool_with_time(id.with("bg"), resp.contains_pointer() || is_sel, 0.10);
        let r = CornerRadius::same(8);
        ui.painter().rect_filled(rect, r, theme::ELEVATED.gamma_multiply(hov));
        if is_sel {
            ui.painter().rect_stroke(rect.shrink(0.75), r, Stroke::new(1.5_f32, theme::ACCENT), StrokeKind::Inside);
        }
        let inner = rect.shrink2(vec2(12.0, 0.0));
        let p = ui.painter();
        p.text(
            inner.left_center() + vec2(0.0, -8.0),
            Align2::LEFT_CENTER,
            &g.goal.title,
            FontId::proportional(14.0),
            theme::TEXT,
        );
        p.text(
            inner.left_center() + vec2(0.0, 10.0),
            Align2::LEFT_CENTER,
            &g.goal.category,
            FontId::proportional(12.0),
            theme::MUTED,
        );
        let pct = g.progress.map_or("—".to_string(), |v| format!("{:.0}%", v * 100.0));
        p.text(
            inner.right_center() + vec2(0.0, -6.0),
            Align2::RIGHT_CENTER,
            pct,
            FontId::monospace(12.0),
            theme::TEXT_2,
        );
        if let Some(v) = g.progress {
            let bar_w = 36.0;
            let bar =
                egui::Rect::from_min_size(egui::pos2(inner.right() - bar_w, inner.center().y + 10.0), vec2(bar_w, 3.0));
            let br = CornerRadius::same(2);
            p.rect_filled(bar, br, theme::HAIRLINE);
            let mut fill = bar;
            fill.set_width(bar.width() * (v as f32).clamp(0.0, 1.0));
            p.rect_filled(fill, br, theme::ACCENT);
        }
        if is_sel && scroll {
            resp.scroll_to_me(None);
        }
        if resp.clicked() {
            acts.push(Act::OpenGoal(gi));
        }
        if resp.double_clicked() {
            acts.push(Act::OpenGoal(gi));
        }
    }
}
