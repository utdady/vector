//! Today / My Day: tasks due today and upcoming. Effort and habits live on the Dashboard.

use eframe::egui::{self, Align, Layout, Margin, RichText, ScrollArea, Sense, Ui};

use crate::app::{App, Cache, UpcomingGroup};
use crate::models::Task;
use crate::recur::{Frequency, Rule};
use crate::theme;
use crate::ui::tasklist;

/// Clears the 38px footer so the last row can scroll fully into view.
const SCROLL_END_PAD: f32 = 48.0;

pub fn show(app: &mut App, ui: &mut Ui) {
    let mut acts: Vec<tasklist::Act> = Vec::new();
    let mut toggle_expand: Option<i64> = None;
    {
        let focus = app.focus_mode;
        let overlay_open = !matches!(app.overlay, crate::ui::overlay::Overlay::None);
        let margin_x = if focus { 20 } else { 56 };
        let cache = &app.cache;
        let selected = app.selected;
        let scroll = app.scroll_to_selected;
        let expanded = &app.expanded_upcoming;
        let groups = cache.upcoming_groups();
        let row_count = groups.len();
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(Margin::symmetric(margin_x, 28)).show(ui, |ui| {
                let tasks = cache.today_tasks();
                header(ui, cache);
                if cache.goals.is_empty() && tasks.is_empty() && groups.is_empty() {
                    ui.add_space(24.0);
                    ui.label(
                        RichText::new("Nothing here yet. Import your plan on the Data screen (press 5).")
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
                    tasklist::rows(ui, cache, &tasks, opts(selected), &mut acts);
                }
                if !groups.is_empty() {
                    let offset = tasks.len();
                    section(ui, "UPCOMING", &row_count.to_string());
                    let mut up_idx = 0usize;
                    for g in &groups {
                        match g.recurrence_id {
                            Some(rid) if g.tasks.len() > 1 && !expanded.contains(&rid) => {
                                let sel = selected == Some(offset + up_idx);
                                if series_summary_row(ui, cache, g, sel) {
                                    toggle_expand = Some(rid);
                                }
                                up_idx += 1;
                            }
                            Some(rid) if g.tasks.len() > 1 => {
                                if collapse_row(ui) {
                                    toggle_expand = Some(rid);
                                }
                                let mut up_acts = Vec::new();
                                let sel = selected.and_then(|s| s.checked_sub(offset + up_idx));
                                tasklist::rows(ui, cache, &g.tasks, opts(sel), &mut up_acts);
                                let base = offset + up_idx;
                                acts.extend(up_acts.into_iter().map(|a| match a {
                                    tasklist::Act::Select(i) => tasklist::Act::Select(base + i),
                                    a => a,
                                }));
                                up_idx += g.tasks.len();
                            }
                            _ => {
                                let mut up_acts = Vec::new();
                                let sel = selected.and_then(|s| s.checked_sub(offset + up_idx));
                                tasklist::rows(ui, cache, &g.tasks, opts(sel), &mut up_acts);
                                let base = offset + up_idx;
                                acts.extend(up_acts.into_iter().map(|a| match a {
                                    tasklist::Act::Select(i) => tasklist::Act::Select(base + i),
                                    a => a,
                                }));
                                up_idx += g.tasks.len();
                            }
                        }
                    }
                }
                ui.add_space(SCROLL_END_PAD);
            });
        });
    }
    app.scroll_to_selected = false;
    if let Some(rid) = toggle_expand {
        if !app.expanded_upcoming.remove(&rid) {
            app.expanded_upcoming.insert(rid);
        }
    }
    tasklist::apply(app, acts);
}

fn series_summary_row(ui: &mut Ui, cache: &Cache, g: &UpcomingGroup<'_>, selected: bool) -> bool {
    let t = g.tasks.first().expect("series group non-empty");
    let more = g.tasks.len().saturating_sub(1);
    let freq = series_freq_label(cache, t);
    let next = t.due_date.as_deref().map(|d| {
        let (label, _) = tasklist::due_label(d, cache.today);
        label
    });
    let next = next.unwrap_or_else(|| "soon".into());
    let line = format!("{} · {} · {} (+{} more)", t.title, freq, next, more);

    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 44.0), Sense::click());
    let h = ui.ctx().animate_bool_with_time(ui.id().with(t.id).with("up"), resp.contains_pointer() || selected, 0.10);
    ui.painter().rect_filled(rect, egui::CornerRadius::same(8), theme::ELEVATED.gamma_multiply(h));
    if selected {
        ui.painter().rect_stroke(
            rect.shrink(0.75),
            egui::CornerRadius::same(8),
            egui::Stroke::new(1.5_f32, theme::ACCENT),
            egui::StrokeKind::Inside,
        );
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("up_series", t.id))
            .max_rect(rect.shrink2(egui::vec2(12.0, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.label(RichText::new(line).color(theme::TEXT));
    child.label(RichText::new("  expand").size(12.0).color(theme::MUTED));
    resp.clicked()
}

fn collapse_row(ui: &mut Ui) -> bool {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Series expanded").size(11.0).color(theme::MUTED));
        ui.small_button("Collapse").clicked()
    })
    .inner
}

fn series_freq_label(cache: &Cache, t: &Task) -> String {
    let Some(rid) = t.recurrence_id else { return "repeating".into() };
    let Some(r) = cache.recurrences.iter().find(|r| r.id == rid) else {
        return "repeating".into();
    };
    let Ok(rule) = serde_json::from_str::<Rule>(&r.rule_json) else {
        return "repeating".into();
    };
    match rule.frequency {
        Frequency::Daily => "daily".into(),
        Frequency::Weekly if rule.weekdays.as_slice() == [0, 1, 2, 3, 4] => "weekdays".into(),
        Frequency::Weekly => "weekly".into(),
        Frequency::Monthly => "monthly".into(),
        Frequency::Yearly => "yearly".into(),
    }
}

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
