//! “Copy plan for AI” dialog (M2 PR2). Assembles once on open; preview rebuilds when options change.

use chrono::Local;
use eframe::egui::{self, Key, RichText, ScrollArea, TextEdit};

use crate::app::App;
use crate::handoff::{self, Ask, HandoffInput, Options, Scope, CONTEXT_MAX};
use crate::theme;
use crate::ui::overlay::{footer_hints, modal_anchored, modal_label, modal_offset};

/// Feedback — repo Discussions (enabled for M2; README paste examples are PR3).
const DISCUSSIONS_URL: &str = "https://github.com/utdady/vector/discussions";

pub struct HandoffState {
    opts: Options,
    /// Options last used to build [`preview`].
    preview_opts: Options,
    /// Snapshot at open; rebuild uses this so toggles stay cheap.
    input: Result<HandoffInput, String>,
    preview: String,
    about_tokens: usize,
    size_warn: bool,
    focus_context: bool,
    /// Short status under the buttons (“Copied”, save path, errors).
    status: Option<(bool, String)>,
}

impl HandoffState {
    pub fn open(app: &App) -> Self {
        let opts = handoff::load_options(&app.db);
        let input = handoff::assemble(&app.db, app.cache.today);
        let mut st = Self {
            preview_opts: opts.clone(),
            opts,
            input,
            preview: String::new(),
            about_tokens: 0,
            size_warn: false,
            focus_context: true,
            status: None,
        };
        st.rebuild_preview();
        st
    }

    fn rebuild_preview(&mut self) {
        let now = Local::now().fixed_offset();
        self.preview = match &self.input {
            Ok(input) => handoff::build(input, &self.opts, now),
            Err(e) => format!("Could not load plan: {e}"),
        };
        self.about_tokens = handoff::estimate_tokens(&self.preview);
        self.size_warn = handoff::over_size_warn(&self.preview);
        self.preview_opts = self.opts.clone();
    }

    /// Options currently shown (for persist-on-quit).
    pub fn options(&self) -> &Options {
        &self.opts
    }
}

/// Returns `Some` while the dialog should stay open.
pub fn show(app: &mut App, ctx: &egui::Context, mut st: HandoffState) -> Option<HandoffState> {
    let mut do_copy = false;
    let mut do_save = false;
    let focus = app.focus_mode;
    let screen_h = ctx.screen_rect().height();
    let top = if focus { 16.0 } else { 120.0 };
    let max_body_h = (screen_h - top - 24.0).clamp(180.0, if focus { 360.0 } else { 900.0 });
    let min_w = if focus { 280.0 } else { 560.0 };
    let max_w = if focus { 300.0 } else { 640.0 };
    // Shorter preview pane when the whole dialog must scroll (focus / short window).
    let preview_h = if focus || screen_h < 560.0 { 100.0 } else { 220.0 };

    modal_anchored("handoff", modal_offset(app), top).show(ctx, |ui| {
        ui.set_min_width(min_w);
        ui.set_max_width(max_w);
        ScrollArea::vertical().max_height(max_body_h).show(ui, |ui| {
            modal_label(ui, "COPY PLAN FOR AI");
            ui.label(
                RichText::new("Read-only Markdown for any LLM. Nothing leaves this machine until you paste or save.")
                    .size(12.0)
                    .color(theme::MUTED),
            );
            ui.add_space(10.0);

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Scope").size(12.0).color(theme::TEXT_2));
                egui::ComboBox::from_id_salt("handoff_scope")
                    .selected_text(st.opts.scope.label())
                    .width(if focus { 120.0 } else { 140.0 })
                    .show_ui(ui, |ui| {
                        for s in [Scope::Today, Scope::Week, Scope::Month, Scope::AllOpen] {
                            ui.selectable_value(&mut st.opts.scope, s, s.label());
                        }
                    });
                ui.add_space(8.0);
                ui.label(RichText::new("Ask").size(12.0).color(theme::TEXT_2));
                egui::ComboBox::from_id_salt("handoff_ask")
                    .selected_text(st.opts.ask.label())
                    .width(if focus { 140.0 } else { 180.0 })
                    .show_ui(ui, |ui| {
                        for a in [Ask::PlanWeek, Ask::ReviewProgress, Ask::PrioritizeBacklog, Ask::FreeForm] {
                            ui.selectable_value(&mut st.opts.ask, a, a.label());
                        }
                    });
            });

            ui.add_space(8.0);
            ui.label(RichText::new("Context for the AI").size(12.0).color(theme::TEXT_2));
            let ctx_edit = ui.add(
                TextEdit::multiline(&mut st.opts.context)
                    .desired_width(f32::INFINITY)
                    .desired_rows(if focus { 2 } else { 3 })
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

            if st.opts != st.preview_opts {
                st.rebuild_preview();
            }

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Preview").size(12.0).color(theme::TEXT_2));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let size = format!("about {} tokens", st.about_tokens);
                    ui.label(RichText::new(size).monospace().size(12.0).color(if st.size_warn {
                        theme::AMBER
                    } else {
                        theme::MUTED
                    }));
                });
            });
            ui.add_space(4.0);
            let mut preview_buf = st.preview.clone();
            ScrollArea::vertical().max_height(preview_h).id_salt("handoff_preview").show(ui, |ui| {
                ui.add(
                    TextEdit::multiline(&mut preview_buf)
                        .desired_width(f32::INFINITY)
                        .desired_rows(if focus { 6 } else { 12 })
                        .font(egui::TextStyle::Monospace)
                        .interactive(false),
                );
            });

            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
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
    });

    if st.opts != st.preview_opts {
        st.rebuild_preview();
    }

    if do_copy {
        let preview = st.preview.clone();
        match persist(app, &st.opts) {
            Ok(()) => {
                ctx.copy_text(preview);
                st.status = Some((false, "Copied to clipboard".into()));
            }
            Err(e) => {
                ctx.copy_text(preview);
                st.status = Some((true, format!("Copied; settings not saved: {e}")));
            }
        }
        return Some(st);
    }
    if do_save {
        let preview = st.preview.clone();
        let stamp = Local::now().format("%Y-%m-%d");
        let default_name = format!("vector-handoff-{stamp}.md");
        if let Some(path) =
            rfd::FileDialog::new().add_filter("Markdown", &["md"]).set_file_name(&default_name).save_file()
        {
            match std::fs::write(&path, &preview) {
                Ok(()) => match persist(app, &st.opts) {
                    Ok(()) => st.status = Some((false, format!("Saved {}", path.display()))),
                    Err(e) => {
                        st.status = Some((true, format!("Saved {}; settings not saved: {e}", path.display())));
                    }
                },
                Err(e) => st.status = Some((true, format!("Could not save: {e}"))),
            }
        } else {
            // Dialog cancelled — still try to keep current toggles.
            let _ = persist(app, &st.opts);
        }
        return Some(st);
    }

    Some(st)
}

/// Persist Scope / Ask / Context / toggles when the dialog closes.
pub fn on_close(app: &mut App, st: &HandoffState) {
    let _ = persist(app, &st.opts);
}

fn persist(app: &mut App, opts: &Options) -> Result<(), String> {
    handoff::save_options(&app.db, opts).map_err(|e| {
        let msg = format!("Could not save handoff settings: {e}");
        app.error = Some(msg.clone());
        e
    })
}
