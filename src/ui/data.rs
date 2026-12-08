//! Data: import a plan template, export the current plan, and show where the database lives.

use eframe::egui::{CornerRadius, Frame, Margin, RichText, ScrollArea, Ui};

use crate::app::App;
use crate::models::Template;
use crate::template::{self, Preview};
use crate::theme;

#[derive(Default)]
pub struct DataState {
    pending: Option<(String, Template, Preview)>,
    /// `(is_error, text)` result of the last import or export.
    status: Option<(bool, String)>,
}

enum Act {
    Pick,
    Import,
    Cancel,
    Export,
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let mut act = None;
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        Frame::new().inner_margin(Margin::symmetric(56, 32)).show(ui, |ui| {
            ui.set_max_width(640.0);
            ui.heading("Data");
            ui.add_space(4.0);
            ui.label(RichText::new("Plans move in and out as JSON templates.").color(theme::TEXT_2));

            card(ui, "IMPORT", |ui| {
                ui.label(
                    RichText::new(
                        "Import never deletes. Matching titles/names update existing rows; new ones are added. \
                         Rows removed from the JSON stay in the database. \
                         Renaming a goal in the JSON creates a new one (no stable ids). \
                         A timestamped backup of the database is made before each import.",
                    )
                    .size(12.0)
                    .color(theme::MUTED),
                );
                ui.add_space(8.0);
                match &app.data.pending {
                    None => {
                        if ui.button("Choose template file…").clicked() {
                            act = Some(Act::Pick);
                        }
                    }
                    Some((name, _, p)) => {
                        ui.label(RichText::new(name).color(theme::TEXT));
                        ui.label(
                            RichText::new(format!(
                                "Will add {} goals, update {}, touching {} milestones, {} metrics, {} habits, {} tasks",
                                p.goals, p.updated, p.milestones, p.metrics, p.habits, p.tasks
                            ))
                            .color(theme::TEXT_2),
                        );
                        if !p.skipped.is_empty() {
                            ui.label(
                                RichText::new(format!(
                                    "Duplicate titles in file (kept first): {}",
                                    p.skipped.join(", ")
                                ))
                                .size(12.0)
                                .color(theme::AMBER),
                            );
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button("Import").clicked() {
                                act = Some(Act::Import);
                            }
                            if ui.button("Cancel").clicked() {
                                act = Some(Act::Cancel);
                            }
                        });
                    }
                }
            });

            card(ui, "EXPORT", |ui| {
                ui.label(
                    RichText::new(
                        "Saves goals, milestones, metrics, habits and open goal tasks. \
                         History (metric entries, habit and daily logs, completed tasks) is not included.",
                    )
                    .size(12.0)
                    .color(theme::MUTED),
                );
                ui.add_space(8.0);
                if ui.button("Export plan…").clicked() {
                    act = Some(Act::Export);
                }
            });

            if let Some((is_err, text)) = &app.data.status {
                ui.add_space(14.0);
                ui.label(RichText::new(text).color(if *is_err { theme::DANGER } else { theme::TEAL }));
            }

            card(ui, "STORAGE", |ui| {
                let path = crate::db::Db::default_path().map_or_else(|e| e, |p| p.display().to_string());
                ui.label(RichText::new(path).monospace().size(12.0).color(theme::TEXT_2));
            });
        });
    });

    match act {
        Some(Act::Pick) => pick(app),
        Some(Act::Import) => import(app),
        Some(Act::Cancel) => app.data.pending = None,
        Some(Act::Export) => export(app),
        None => {}
    }
}

fn card(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    ui.add_space(20.0);
    ui.label(RichText::new(title).size(11.0).color(theme::MUTED));
    ui.add_space(6.0);
    Frame::new().fill(theme::ELEVATED).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(14)).show(
        ui,
        |ui| {
            ui.set_min_width(ui.available_width());
            body(ui);
        },
    );
}

fn pick(app: &mut App) {
    let Some(path) = rfd::FileDialog::new().add_filter("Template", &["json"]).pick_file() else { return };
    let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
    let result = std::fs::read_to_string(&path)
        .map_err(|e| format!("Could not read {name}: {e}"))
        .and_then(|json| template::parse(&json))
        .and_then(|t| template::validate(&t).map(|_| t))
        .and_then(|t| template::preview(&app.db, &t).map(|p| (t, p)));
    match result {
        Ok((t, p)) => {
            app.data.pending = Some((name, t, p));
            app.data.status = None;
        }
        Err(e) => {
            app.data.pending = None;
            app.data.status = Some((true, e));
        }
    }
}

fn import(app: &mut App) {
    let Some((_, t, _)) = app.data.pending.take() else { return };
    app.data.status = Some(match template::import(&mut app.db, &t) {
        Ok(p) => (
            false,
            format!(
                "Added {} goals, updated {}, touching {} milestones, {} metrics, {} habits, {} tasks.",
                p.goals, p.updated, p.milestones, p.metrics, p.habits, p.tasks
            ),
        ),
        Err(e) => (true, e),
    });
    app.reload();
}

fn export(app: &mut App) {
    let Some(path) =
        rfd::FileDialog::new().add_filter("Template", &["json"]).set_file_name("vector_template.json").save_file()
    else {
        return;
    };
    let result = template::export(&app.db)
        .and_then(|t| template::to_json(&t))
        .and_then(|json| std::fs::write(&path, json).map_err(|e| format!("Could not write file: {e}")));
    app.data.status = Some(match result {
        Ok(()) => (false, format!("Exported to {}", path.display())),
        Err(e) => (true, e),
    });
}
