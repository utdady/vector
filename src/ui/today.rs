//! Today: tasks, habit check-ins and the daily effort entry.
//! Drawing only records intended changes as `Act`s; they are applied after the frame's UI.

use eframe::egui::{
    self, vec2, Align, Align2, CornerRadius, FontId, Layout, Margin, RichText, ScrollArea, Sense, Ui, UiBuilder,
};

use crate::app::{App, Cache, Draft, HabitView};
use crate::theme;
use crate::ui::tasklist;

enum Act {
    Task(tasklist::Act),
    Habit(i64),
    SaveDaily,
}

// Habit row columns, measured from the row's right edge (shared with the "THIS WEEK" label).
const STREAK_W: f32 = 36.0;
const COL_GAP: f32 = 10.0;
/// Clears the 38px footer so Habits / Effort can scroll fully into view.
const SCROLL_END_PAD: f32 = 48.0;

pub fn show(app: &mut App, ui: &mut Ui) {
    let mut acts: Vec<Act> = Vec::new();
    {
        let focus = app.focus_mode;
        let overlay_open = !matches!(app.overlay, crate::ui::overlay::Overlay::None);
        let margin_x = if focus { 20 } else { 56 };
        let cache = &app.cache;
        let draft = &mut app.draft;
        let selected = app.selected;
        let scroll = app.scroll_to_selected;
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(Margin::symmetric(margin_x, 28)).show(ui, |ui| {
                let tasks = cache.today_tasks();
                let upcoming = cache.upcoming_tasks();
                header(ui, cache);
                if cache.goals.is_empty() && tasks.is_empty() && upcoming.is_empty() {
                    ui.add_space(24.0);
                    ui.label(
                        RichText::new("Nothing here yet. Import your plan on the Data screen (press 4).")
                            .color(theme::TEXT_2),
                    );
                    ui.add_space(SCROLL_END_PAD);
                    return;
                }
                let opts = |sel| tasklist::RowsOpts { selected: sel, scroll, focus_mode: focus, overlay_open };
                section(ui, "TASKS", "");
                if tasks.is_empty() {
                    ui.label(RichText::new("No tasks for today.").color(theme::TEXT_2));
                } else {
                    let mut task_acts = Vec::new();
                    tasklist::rows(ui, cache, &tasks, opts(selected), &mut task_acts);
                    acts.extend(task_acts.into_iter().map(Act::Task));
                }
                if !upcoming.is_empty() {
                    // Selection indexes continue after today's tasks.
                    let offset = tasks.len();
                    section(ui, "UPCOMING", &upcoming.len().to_string());
                    let mut up_acts = Vec::new();
                    let sel = selected.and_then(|s| s.checked_sub(offset));
                    tasklist::rows(ui, cache, &upcoming, opts(sel), &mut up_acts);
                    acts.extend(up_acts.into_iter().map(|a| match a {
                        tasklist::Act::Select(i) => Act::Task(tasklist::Act::Select(i + offset)),
                        a => Act::Task(a),
                    }));
                }
                habits_section(ui, &cache.habits, &mut acts);
                effort_section(ui, cache, draft, &mut acts);
                ui.add_space(SCROLL_END_PAD);
            });
        });
    }
    app.scroll_to_selected = false;
    apply(app, acts);
}

fn apply(app: &mut App, acts: Vec<Act>) {
    let mut task_acts = Vec::new();
    for act in acts {
        match act {
            Act::Task(a) => task_acts.push(a),
            Act::Habit(id) => {
                let today = app.cache.today;
                app.run(|db| db.toggle_habit(id, today).map(|_| ()));
            }
            Act::SaveDaily => save_daily(app),
        }
    }
    tasklist::apply(app, task_acts);
}

fn save_daily(app: &mut App) {
    // Reload afterwards so the 7-day average reflects the new effort.
    if app.flush_draft() {
        app.reload();
    }
}

// ---------- Sections ----------

fn header(ui: &mut Ui, cache: &Cache) {
    let (done, total) = cache.today_progress();
    ui.horizontal(|ui| {
        ui.heading("Today");
        ui.add_space(6.0);
        ui.label(RichText::new(cache.today.format("%a %-d %b").to_string()).monospace().size(12.0).color(theme::MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(format!("{done} of {total} done")).monospace().size(13.0).color(theme::TEXT_2));
            if cache.focus_secs >= 60 {
                ui.add_space(10.0);
                let focus = format!("{} focused", crate::timer::duration_label(cache.focus_secs));
                ui.label(RichText::new(focus).monospace().size(12.0).color(theme::MUTED));
            }
        });
    });
}

/// Section label with an optional right-aligned note.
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

fn habits_section(ui: &mut Ui, habits: &[HabitView], acts: &mut Vec<Act>) {
    if habits.is_empty() {
        return;
    }
    ui.add_space(16.0);
    let (label_rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
    let p = ui.painter();
    p.text(label_rect.left_center(), Align2::LEFT_CENTER, "HABITS", FontId::proportional(11.0), theme::TEXT_2);
    // Right-aligned over the pips column (row margin 12 + streak column + gap).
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
    for h in habits {
        let id = ui.id().with(("habit", h.habit.id));
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
        let hov = ui.ctx().animate_bool_with_time(id.with("bg"), resp.contains_pointer(), 0.10);
        ui.painter().rect_filled(rect, CornerRadius::same(8), theme::ELEVATED.gamma_multiply(hov));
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
            // Day-wise streak in a fixed column so the pips line up between rows.
            ui.allocate_ui_with_layout(vec2(STREAK_W, 20.0), Layout::right_to_left(Align::Center), |ui| {
                let color = if h.streak > 0 { theme::ACCENT_TEXT } else { theme::MUTED };
                let unit = if target >= 7 { "d" } else { "w" };
                ui.label(RichText::new(format!("{}{unit}", h.streak)).monospace().size(12.0).color(color));
            });
            theme::pips(ui, h.week_count.min(target) as usize, target as usize);
            ui.label(RichText::new(format!("{}/{}", h.week_count, target)).monospace().size(12.0).color(theme::TEXT_2));
        });
        if logged != h.logged_today {
            acts.push(Act::Habit(h.habit.id));
        }
    }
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
        // Write once when the drag ends (or for a keyboard/click change), not on every pixel.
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
