//! Task Details overlay: notes, tags, and checklist steps.

use eframe::egui::{self, RichText};

use crate::app::App;
use crate::models::TaskStep;
use crate::theme;
use crate::ui::overlay::Overlay;

pub struct DetailsState {
    pub task_id: i64,
    pub title: String,
    pub notes: String,
    pub tags: String,
    pub steps: Vec<TaskStep>,
    pub new_step: String,
    pub msg: Option<String>,
}

impl DetailsState {
    pub fn open(app: &App, task_id: i64) -> Option<Self> {
        let t = app.cache.tasks.iter().find(|t| t.id == task_id)?;
        let notes = app.db.get_task_notes(task_id).ok().flatten().unwrap_or_default();
        let steps = app.db.list_task_steps(task_id).unwrap_or_default();
        Some(Self {
            task_id,
            title: t.title.clone(),
            notes,
            tags: t.tags.clone(),
            steps,
            new_step: String::new(),
            msg: None,
        })
    }
}

pub fn show(app: &mut App, ctx: &egui::Context, mut st: DetailsState) -> Overlay {
    let mut close = false;
    let mut save_notes = false;
    egui::Window::new("Details")
        .collapsible(false)
        .resizable(true)
        .default_width(420.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.label(RichText::new(&st.title).size(16.0).color(theme::TEXT));
            ui.label(
                RichText::new("Press Enter on the row to edit the title in Quick Add.").size(11.0).color(theme::TEXT_2),
            );
            ui.add_space(8.0);

            ui.label(RichText::new("Tags").size(12.0).color(theme::TEXT_2));
            if ui.text_edit_singleline(&mut st.tags).lost_focus() {
                let normalized = crate::quickadd::normalize_tags(&st.tags);
                st.tags = normalized.clone();
                let _ = app
                    .db
                    .conn
                    .execute("UPDATE tasks SET tags=?1 WHERE id=?2", rusqlite::params![normalized, st.task_id]);
                app.reload();
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Notes").size(12.0).color(theme::TEXT_2));
                ui.label(
                    RichText::new(format!("{}/20000", st.notes.chars().count().min(20_000)))
                        .size(11.0)
                        .color(theme::TEXT_2),
                );
            });
            let notes = egui::TextEdit::multiline(&mut st.notes).desired_rows(6).desired_width(f32::INFINITY);
            if ui.add(notes).lost_focus() {
                save_notes = true;
            }

            ui.add_space(8.0);
            ui.label(RichText::new("Steps").size(12.0).color(theme::TEXT_2));
            let mut toggle: Option<(i64, bool)> = None;
            let mut delete: Option<i64> = None;
            for step in &st.steps {
                ui.horizontal(|ui| {
                    let mut checked = step.done_at.is_some();
                    if ui.checkbox(&mut checked, &step.title).changed() {
                        toggle = Some((step.id, checked));
                    }
                    if ui.small_button("×").on_hover_text("Delete step").clicked() {
                        delete = Some(step.id);
                    }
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

            ui.horizontal(|ui| {
                let resp = ui.text_edit_singleline(&mut st.new_step);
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
            ui.add_space(8.0);
            if ui.button("Close").clicked() {
                save_notes = true;
                close = true;
            }
        });

    if save_notes {
        let _ = app.db.set_task_notes(st.task_id, &st.notes);
        app.reload();
    }
    if close {
        Overlay::None
    } else {
        Overlay::Details(st)
    }
}
