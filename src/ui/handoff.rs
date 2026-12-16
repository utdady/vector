//! “Copy plan for AI” dialog (M2 PR2). Assembles once on open; preview rebuilds from options.

use chrono::Local;
use eframe::egui::{self, Key, RichText, ScrollArea, TextEdit};

use crate::app::App;
use crate::handoff::{self, Ask, HandoffInput, Options, Scope, CONTEXT_MAX};
use crate::theme;
use crate::ui::overlay::{footer_hints, modal, modal_label, modal_offset};

/// Feedback / Discussions — opened from the dialog footer (README link is M2 PR3).
const DISCUSSIONS_URL: &str = "https://github.com/utdady/vector/discussions";

pub struct HandoffState {
    opts: Options,
    /// Snapshot at open; rebuild uses this so toggles stay cheap.
    input: Result<HandoffInput, String>,
    focus_context: bool,
    /// Short status under the buttons (“Copied”, save path, errors).
    status: Option<(bool, String)>,
}

impl HandoffState {
    pub fn open(app: &App) -> Self {
        let opts = handoff::load_options(&app.db);
        let input = handoff::assemble(&app.db, app.cache.today);
        Self { opts, input, focus_context: true, status: None }
    }
}

/// Returns `Some` while the dialog should stay open.
pub fn show(app: &mut App, ctx: &egui::Context, mut st: HandoffState) -> Option<HandoffState> {
    let mut do_copy = false;
    let mut do_save = false;
    let now = Local::now().fixed_offset();

    let preview = match &st.input {
        Ok(input) => handoff::build(input, &st.opts, now),
        Err(e) => format!("Could not load plan: {e}"),
    };
    let about_tokens = preview.chars().count() / 4;
    let size_warn = about_tokens >= 3_000;

    modal("handoff", modal_offset(app)).show(ctx, |ui| {
        ui.set_min_width(560.0);
        ui.set_max_width(640.0);
        modal_label(ui, "COPY PLAN FOR AI");
        ui.label(
            RichText::new("Read-only Markdown for any LLM. Nothing leaves this machine until you paste or save.")
                .size(12.0)
                .color(theme::MUTED),
        );
        ui.add_space(10.0);

        ui.horizontal(|ui| {
            ui.label(RichText::new("Scope").size(12.0).color(theme::TEXT_2));
            egui::ComboBox::from_id_salt("handoff_scope").selected_text(st.opts.scope.label()).width(140.0).show_ui(
                ui,
                |ui| {
                    for s in [Scope::Today, Scope::Week, Scope::Month, Scope::AllOpen] {
                        ui.selectable_value(&mut st.opts.scope, s, s.label());
                    }
                },
            );
            ui.add_space(12.0);
            ui.label(RichText::new("Ask").size(12.0).color(theme::TEXT_2));
            egui::ComboBox::from_id_salt("handoff_ask").selected_text(st.opts.ask.label()).width(180.0).show_ui(
                ui,
                |ui| {
                    for a in [Ask::PlanWeek, Ask::ReviewProgress, Ask::PrioritizeBacklog, Ask::FreeForm] {
                        ui.selectable_value(&mut st.opts.ask, a, a.label());
                    }
                },
            );
        });

        ui.add_space(8.0);
        ui.label(RichText::new("Context for the AI").size(12.0).color(theme::TEXT_2));
        let ctx_edit = ui.add(
            TextEdit::multiline(&mut st.opts.context)
                .desired_width(f32::INFINITY)
                .desired_rows(3)
                .hint_text("Constraints, energy, what matters this week…")
                .char_limit(CONTEXT_MAX),
        );
        if st.focus_context {
            ctx_edit.request_focus();
            st.focus_context = false;
        }
        ui.label(
            RichText::new(format!("{} / {CONTEXT_MAX}", st.opts.context.chars().count()))
                .size(11.0)
                .color(theme::MUTED),
        );

        ui.add_space(6.0);
        // Thin v1: four include toggles (completed / recurring / inbox stay at loaded defaults).
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut st.opts.include_why, "Goal why");
            ui.checkbox(&mut st.opts.include_reflection, "Reflection");
            ui.checkbox(&mut st.opts.include_notes, "Task notes");
            ui.checkbox(&mut st.opts.include_signals, "Signals");
        });

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Preview").size(12.0).color(theme::TEXT_2));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let size = format!("about {about_tokens} tokens");
                ui.label(RichText::new(size).monospace().size(12.0).color(if size_warn {
                    theme::AMBER
                } else {
                    theme::MUTED
                }));
            });
        });
        ui.add_space(4.0);
        let mut preview_buf = preview.clone();
        ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
            ui.add(
                TextEdit::multiline(&mut preview_buf)
                    .desired_width(f32::INFINITY)
                    .desired_rows(12)
                    .font(egui::TextStyle::Monospace)
                    .interactive(false),
            );
        });

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(st.input.is_ok(), egui::Button::new("Copy")).clicked() {
                do_copy = true;
            }
            if ui.add_enabled(st.input.is_ok(), egui::Button::new("Save as .md")).clicked() {
                do_save = true;
            }
            if let Some((err, msg)) = &st.status {
                ui.label(RichText::new(msg).size(12.0).color(if *err { theme::DANGER } else { theme::TEAL }));
            }
        });

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Feedback:").size(12.0).color(theme::MUTED));
            ui.hyperlink_to(RichText::new("GitHub Discussions").size(12.0), DISCUSSIONS_URL);
        });
        footer_hints(ui, &[("Esc", "close")]);

        if st.input.is_ok() && ui.input(|i| i.modifiers.command && i.key_pressed(Key::Enter)) {
            do_copy = true;
        }
    });

    if do_copy {
        persist(app, &st.opts);
        ctx.copy_text(preview);
        st.status = Some((false, "Copied to clipboard".into()));
        return Some(st);
    }
    if do_save {
        persist(app, &st.opts);
        let stamp = Local::now().format("%Y-%m-%d");
        let default_name = format!("vector-handoff-{stamp}.md");
        if let Some(path) =
            rfd::FileDialog::new().add_filter("Markdown", &["md"]).set_file_name(&default_name).save_file()
        {
            match std::fs::write(&path, &preview) {
                Ok(()) => st.status = Some((false, format!("Saved {}", path.display()))),
                Err(e) => st.status = Some((true, format!("Could not save: {e}"))),
            }
        }
        return Some(st);
    }

    Some(st)
}

/// Persist Scope / Ask / Context / toggles when the dialog closes.
pub fn on_close(app: &mut App, st: &HandoffState) {
    persist(app, &st.opts);
}

fn persist(app: &mut App, opts: &Options) {
    if let Err(e) = handoff::save_options(&app.db, opts) {
        app.error = Some(format!("Could not save handoff settings: {e}"));
    }
}
