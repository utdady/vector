//! Today / My Day: tasks due today and upcoming. Effort and habits live on the Dashboard.

use eframe::egui::{self, Align, Layout, Margin, RichText, ScrollArea, Sense, Ui};

use crate::app::{App, Cache, UpcomingSeriesPreview};
use crate::theme;
use crate::ui::overlay::{Overlay, QuickAddState};
use crate::ui::tasklist;

/// Clears the 38px footer so the last row can scroll fully into view.
const SCROLL_END_PAD: f32 = 48.0;

pub fn show(app: &mut App, ui: &mut Ui) {
    let mut acts: Vec<tasklist::Act> = Vec::new();
    let mut open_series: Option<i64> = None;
    let mut open_handoff = false;
    {
        let focus = app.focus_mode;
        let overlay_open = !matches!(app.overlay, Overlay::None);
        let margin_x = if focus { 20 } else { 56 };
        let cache = &app.cache;
        let selected = app.selected;
        let scroll = app.scroll_to_selected;
        let one_offs = cache.upcoming_one_offs();
        let series = cache.upcoming_series_previews();
        let row_count = one_offs.len() + series.len();
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .show(ui, |ui| {
                egui::Frame::new().inner_margin(Margin::symmetric(margin_x, 28)).show(ui, |ui| {
                    let tasks = cache.today_tasks();
                    if header(ui, cache, focus) {
                        open_handoff = true;
                    }
                    if cache.goals.is_empty() && tasks.is_empty() && row_count == 0 {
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
                    if row_count > 0 {
                        let offset = tasks.len();
                        section(ui, "UPCOMING", &row_count.to_string());
                        if !one_offs.is_empty() {
                            let mut up_acts = Vec::new();
                            let sel = selected.and_then(|s| s.checked_sub(offset));
                            tasklist::rows(ui, cache, &one_offs, opts(sel), &mut up_acts);
                            acts.extend(up_acts.into_iter().map(|a| match a {
                                tasklist::Act::Select(i) => tasklist::Act::Select(offset + i),
                                a => a,
                            }));
                        }
                        {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            let clip = ui.clip_rect();
                            let w = ui.available_width();
                            let n = series.len();
                            for (i, p) in series.iter().enumerate() {
                                let y = ui.cursor().min.y;
                                match tasklist::cull(y, clip, false, false) {
                                    tasklist::Cull::SkipRest => {
                                        let rem = n - i;
                                        let h = rem as f32 * tasklist::ROW_HEIGHT + rem.saturating_sub(1) as f32 * 2.0;
                                        ui.allocate_exact_size(egui::vec2(w, h), Sense::hover());
                                        break;
                                    }
                                    tasklist::Cull::SkipOne => {
                                        ui.allocate_exact_size(egui::vec2(w, tasklist::ROW_HEIGHT), Sense::hover());
                                        continue;
                                    }
                                    tasklist::Cull::Draw => {}
                                }
                                if series_preview_row(ui, cache, p) {
                                    open_series = Some(p.recurrence_id);
                                }
                            }
                        }
                    }
                    ui.add_space(SCROLL_END_PAD);
                });
            });
    }
    app.scroll_to_selected = false;
    if open_handoff {
        app.overlay = Overlay::Handoff(crate::ui::handoff::HandoffState::open(app));
    } else if let Some(rid) = open_series {
        if let Some(r) = app.cache.recurrences.iter().find(|r| r.id == rid).cloned() {
            app.overlay = Overlay::QuickAdd(QuickAddState::editing_series(&r));
        }
    }
    tasklist::apply(app, acts);
}

fn series_preview_row(ui: &mut Ui, cache: &Cache, p: &UpcomingSeriesPreview) -> bool {
    let (due_text, due_color) = tasklist::due_label(&p.next_due.to_string(), None, cache.today);
    let line = format!("{} · {} · {}", p.title, p.freq, due_text);
    let w = ui.available_width();
    let id = egui::Id::new(("up_series", p.recurrence_id));
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 44.0), Sense::click());
    let h = ui.ctx().animate_bool_with_time(id.with("hov"), resp.contains_pointer(), 0.10);
    ui.painter().rect_filled(rect, egui::CornerRadius::same(8), theme::ELEVATED.gamma_multiply(h));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("up_series_ui", p.recurrence_id))
            .max_rect(rect.shrink2(egui::vec2(12.0, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.with_layout(Layout::left_to_right(Align::Center), |ui| {
        ui.add(egui::Label::new(RichText::new(&line).color(theme::TEXT)).truncate());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(due_text).size(12.0).color(due_color));
            theme::pill(ui, &p.freq, theme::TEAL);
        });
    });
    resp.on_hover_text("Open series").clicked()
}

/// Returns true when the user clicked “Copy plan for AI”.
fn header(ui: &mut Ui, cache: &Cache, focus_mode: bool) -> bool {
    let (done, total) = cache.today_progress();
    let mut handoff = false;
    ui.horizontal(|ui| {
        ui.heading("Today");
        ui.add_space(6.0);
        ui.label(RichText::new(cache.today.format("%a %-d %b").to_string()).monospace().size(12.0).color(theme::MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !focus_mode && ui.button("Copy plan for AI").on_hover_text("H").clicked() {
                handoff = true;
            }
            ui.label(RichText::new(format!("{done} of {total} done")).monospace().size(13.0).color(theme::TEXT_2));
            if cache.focus_secs >= 60 {
                ui.add_space(10.0);
                let focus = format!("{} focused", crate::timer::duration_label(cache.focus_secs));
                ui.label(RichText::new(focus).monospace().size(12.0).color(theme::MUTED));
            }
        });
    });
    handoff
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
