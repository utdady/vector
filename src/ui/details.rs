//! Task Details overlay: notes, tags, and checklist steps.

use eframe::egui::{self, RichText, ScrollArea, TextEdit};

use crate::app::App;
use crate::models::TaskStep;
use crate::theme;
use crate::ui::overlay::{footer_hints, modal_anchored, modal_label, modal_offset_clamped, Overlay};

pub struct DetailsState {
    pub task_id: i64,
    pub title: String,
    pub notes: String,
    pub saved_notes: String,
    pub tags: String,
    pub saved_tags: String,
    pub steps: Vec<TaskStep>,
    pub new_step: String,
    pub msg: Option<String>,
    win_w: Option<f32>,
}

impl DetailsState {
    pub fn open(app: &App, task_id: i64) -> Option<Self> {
        let t = app.cache.tasks.iter().find(|t| t.id == task_id)?;
        let notes = app.db.get_task_notes(task_id).ok().flatten().unwrap_or_default();
        let steps = app.db.list_task_steps(task_id).unwrap_or_default();
        Some(Self {
            task_id,
            title: t.title.clone(),
            saved_notes: notes.clone(),
            notes,
            saved_tags: t.tags.clone(),
            tags: t.tags.clone(),
            steps,
            new_step: String::new(),
            msg: None,
            win_w: None,
        })
    }
}

/// Persist any unsaved tag or note edits (called on Done, Esc, backdrop click, or quit).
pub fn on_close(app: &mut App, st: &mut DetailsState) {
    let mut dirty = false;
    let normalized = crate::quickadd::normalize_tags(&st.tags);
    if normalized != st.saved_tags {
        st.tags = normalized.clone();
        st.saved_tags = normalized.clone();
        if let Err(e) = app
            .db
            .conn
            .execute("UPDATE tasks SET tags=?1 WHERE id=?2", rusqlite::params![normalized, st.task_id])
        {
            app.error = Some(crate::db::format_db_error(e));
        } else {
            dirty = true;
        }
    }
    if st.notes != st.saved_notes {
        if let Err(e) = app.db.set_task_notes(st.task_id, &st.notes) {
            app.error = Some(crate::db::format_db_error(e));
        } else {
            st.saved_notes = st.notes.clone();
            dirty = true;
        }
    }
    if dirty {
        app.reload();
    }
}

pub fn show(app: &mut App, ctx: &egui::Context, mut st: DetailsState) -> Overlay {
    let mut close = false;
    let mut save_tags = false;
    let mut save_notes = false;
    let screen = ctx.screen_rect();
    let focus = app.focus_mode;
    let avail_w = (screen.width() - 16.0).max(200.0);
    let max_w = if focus { 300.0_f32 } else { 480.0_f32 }.min(avail_w - 36.0).max(160.0);
    let min_w = if focus { 280.0_f32 } else { 420.0_f32 }.min(max_w);
    let top = if focus { 44.0 } else { 100.0_f32.clamp(44.0, (screen.height() - 220.0).max(44.0)) };
    let max_body_h = (screen.height() - top - 38.0 - 36.0).max(140.0);
    let win_w = st.win_w.unwrap_or(min_w + 36.0);
    let offset = modal_offset_clamped(app, screen.width(), win_w);

    if let Some(inner) = modal_anchored("details", offset, top).show(ctx, |ui| {
        ui.set_min_width(min_w);
        ui.set_max_width(max_w);
        ScrollArea::vertical().max_height(max_body_h).show(ui, |ui| {
            modal_label(ui, "Task details");
            ui.label(RichText::new(&st.title).size(16.0).color(theme::TEXT));
            ui.add_space(10.0);

            ui.label(RichText::new("Tags").size(12.0).color(theme::TEXT_2));
            let tags_resp = ui.add(
                TextEdit::singleline(&mut st.tags)
                    .hint_text("Space-separated tags, e.g. focus backend")
                    .desired_width(f32::INFINITY),
            );
            if tags_resp.lost_focus() {
                save_tags = true;
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Notes").size(12.0).color(theme::TEXT_2));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{}/20000", st.notes.chars().count().min(20_000)))
                            .size(11.0)
                            .color(theme::MUTED),
                    );
                });
            });
            let notes = TextEdit::multiline(&mut st.notes)
                .hint_text("Add context, links, or next thoughts…")
                .desired_rows(6)
                .desired_width(f32::INFINITY);
            if ui.add(notes).lost_focus() {
                save_notes = true;
            }

            ui.add_space(10.0);
            ui.label(RichText::new("Steps").size(12.0).color(theme::TEXT_2));
            let mut toggle: Option<(i64, bool)> = None;
            let mut delete: Option<i64> = None;
            for step in &st.steps {
                ui.horizontal(|ui| {
                    let mut checked = step.done_at.is_some();
                    let mut title = RichText::new(&step.title).color(if checked { theme::MUTED } else { theme::TEXT });
                    if checked {
                        title = title.strikethrough();
                    }
                    if theme::check_box_label(ui, &mut checked, title).changed() {
                        toggle = Some((step.id, checked));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let del = ui
                            .add(egui::Button::new(RichText::new("×").size(13.0).color(theme::MUTED)).small())
                            .on_hover_text("Delete step");
                        del.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                ui.is_enabled(),
                                format!("Delete step {}", step.title),
                            )
                        });
                        if del.clicked() {
                            delete = Some(step.id);
                        }
                    });
                });
            }
            if let Some((id, done)) = toggle {
                let now = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
                let _ = app.db.set_task_step_done(id, if done { Some(now.as_str()) } else { None });
                st.steps = app.db.list_task_steps(st.task_id).unwrap_or_default();
                app.reload();
            }
            if let Some(id) = delete {
                let _ = app.db.delete_task_step(id);
                st.steps = app.db.list_task_steps(st.task_id).unwrap_or_default();
                app.reload();
            }

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let resp = ui.add(
                    TextEdit::singleline(&mut st.new_step)
                        .hint_text("Add a step…")
                        .desired_width((ui.available_width() - 62.0).max(120.0)),
                );
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.button("Add").clicked() || enter) && !st.new_step.trim().is_empty() {
                    match app.db.add_task_step(st.task_id, &st.new_step) {
                        Ok(_) => {
                            st.new_step.clear();
                            st.steps = app.db.list_task_steps(st.task_id).unwrap_or_default();
                            app.reload();
                            st.msg = None;
                        }
                        Err(e) => st.msg = Some(e.to_string()),
                    }
                }
            });
            if let Some(m) = &st.msg {
                ui.colored_label(theme::DANGER, m);
            }

            ui.add_space(10.0);
            if theme::primary_button(ui, "Done").clicked() {
                close = true;
            }
            footer_hints(ui, &[("Esc", "save & close")]);
        });
    }) {
        st.win_w = Some(inner.response.rect.width());
    }

    if close {
        on_close(app, &mut st);
        Overlay::None
    } else {
        if save_tags || save_notes {
            on_close(app, &mut st);
        }
        Overlay::Details(st)
    }
}
