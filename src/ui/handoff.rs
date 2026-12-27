//! “Copy plan for AI” dialog (M2 PR2). Assembles once on open; preview rebuilds when options change.

use std::path::{Path, PathBuf};

use chrono::Local;
use eframe::egui::{self, Key, RichText, ScrollArea, TextEdit};

use crate::app::App;
use crate::handoff::{self, Ask, HandoffInput, Options, Scope, CONTEXT_MAX};
use crate::theme;
use crate::ui::overlay::{footer_hints, modal_anchored, modal_label, modal_offset_clamped};

/// Matches [`modal_anchored`] inner margin (`symmetric(18, 14)`).
const FRAME_PAD_X: f32 = 36.0;
const FRAME_PAD_Y: f32 = 28.0;
/// Keep the window clear of the screen edge / custom chrome.
const SCREEN_EDGE: f32 = 8.0;
const TITLEBAR_H: f32 = 36.0;
const FOOTER_H: f32 = 38.0;

pub struct HandoffState {
    opts: Options,
    /// Options last used to build [`preview`].
    preview_opts: Options,
    /// Snapshot at open; rebuild uses this so toggles stay cheap.
    input: Result<HandoffInput, String>,
    preview: String,
    size_warn: bool,
    focus_context: bool,
    /// Short status under the buttons (“Copied”, save path, errors).
    status: Option<(bool, String)>,
    /// Last laid-out window width (for Goals offset clamp without assuming max_w).
    win_w: Option<f32>,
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
            size_warn: false,
            focus_context: true,
            status: None,
            win_w: None,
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
        self.size_warn = handoff::over_size_warn(&self.preview);
        self.preview_opts = self.opts.clone();
    }

    /// Options currently shown (for persist-on-quit).
    pub fn options(&self) -> &Options {
        &self.opts
    }
}

/// Layout that keeps the modal chrome inside the content area (below titlebar, above footer).
#[derive(Debug, Clone, Copy, PartialEq)]
struct DialogLayout {
    top: f32,
    min_w: f32,
    max_w: f32,
    max_body_h: f32,
    preview_h: f32,
}

fn dialog_layout(screen_w: f32, screen_h: f32, focus: bool) -> DialogLayout {
    let y_min = TITLEBAR_H + SCREEN_EDGE;
    let y_max = screen_h - FOOTER_H - SCREEN_EDGE;
    let avail_w = (screen_w - 2.0 * SCREEN_EDGE).max(200.0);
    let preferred_max: f32 = if focus { 300.0 } else { 640.0 };
    let preferred_min: f32 = if focus { 280.0 } else { 560.0 };
    let max_w = preferred_max.min(avail_w - FRAME_PAD_X).max(160.0);
    let min_w = preferred_min.min(max_w);
    let top = if focus {
        y_min
    } else {
        // Prefer the usual 120px drop, but never under the titlebar or off a short window.
        120.0_f32.clamp(y_min, (y_max - 160.0).max(y_min))
    };
    let max_body_h = (y_max - top - FRAME_PAD_Y).max(100.0);
    // Prefer 220 when the body can hold it (FULL_MIN 900×560 has ~366px body); shrink only when tight.
    let preview_h = if focus {
        100.0
    } else if max_body_h >= 340.0 {
        220.0
    } else {
        (max_body_h * 0.45).clamp(80.0, 220.0)
    };
    DialogLayout { top, min_w, max_w, max_body_h, preview_h }
}

/// Ensure a save path ends in `.md` (Windows often strips the extension when a filter is active).
fn ensure_md_extension(path: &Path) -> PathBuf {
    if path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("md")) {
        return path.to_path_buf();
    }
    // Rust treats a lone `.md` as a hidden name with no extension — don't make `.md.md`.
    if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(".md")) {
        return path.to_path_buf();
    }
    path.with_extension("md")
}

/// True when we rewrote the picker path and the corrected file already exists (picker never warned).
fn needs_overwrite_confirm(picked: &Path, corrected: &Path) -> bool {
    corrected != picked && corrected.exists()
}

/// Ask before overwriting when `.md` was added after the save picker returned.
fn confirm_overwrite(path: &Path) -> bool {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title("Overwrite file?")
        .set_description(format!("{} already exists. Overwrite it?", path.display()))
        .set_buttons(rfd::MessageButtons::YesNo)
        .show()
        == rfd::MessageDialogResult::Yes
}

/// Trim YAML frontmatter and AI boilerplate for the on-screen preview so the user's plan is
/// immediately visible. Copy and Save always emit the full Markdown document.
fn preview_body(md: &str) -> &str {
    if let Some(pos) = md.find("\n## Snapshot\n") {
        return &md[pos + 1..];
    }
    if let Some(rest) = md.strip_prefix("---\n") {
        if let Some(end) = rest.find("\n---\n") {
            return rest[end + 5..].trim_start_matches('\n');
        }
    }
    md
}

/// Returns `Some` while the dialog should stay open.
pub fn show(app: &mut App, ctx: &egui::Context, mut st: HandoffState) -> Option<HandoffState> {
    let mut do_copy = false;
    let mut do_save = false;
    let focus = app.focus_mode;
    let screen = ctx.screen_rect();
    let layout = dialog_layout(screen.width(), screen.height(), focus);
    // Clamp with the measured width when known; until then prefer min_w so we don't over-shift left.
    let win_w = st.win_w.unwrap_or(layout.min_w + FRAME_PAD_X);
    let offset = modal_offset_clamped(app, screen.width(), win_w);

    // Hold the reserved body height so the window is not clipped to egui's 420px default.
    if let Some(inner) = modal_anchored("handoff", offset, layout.top).min_height(layout.max_body_h).show(ctx, |ui| {
        ui.set_min_width(layout.min_w);
        ui.set_max_width(layout.max_w);
        ScrollArea::vertical().max_height(layout.max_body_h).show(ui, |ui| {
            modal_label(ui, "Copy plan for AI");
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
                ui.spacing_mut().item_spacing.x = 14.0;
                theme::check_box_label(ui, &mut st.opts.include_why, "Goal why");
                theme::check_box_label(ui, &mut st.opts.include_reflection, "Reflection");
                theme::check_box_label(ui, &mut st.opts.include_notes, "Task notes");
                theme::check_box_label(ui, &mut st.opts.include_signals, "Progress notes");
            });

            if st.opts != st.preview_opts {
                st.rebuild_preview();
            }

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Preview").size(12.0).color(theme::TEXT_2));
                ui.label(
                    RichText::new("Plan body (Copy/Save includes frontmatter & AI instructions)")
                        .size(11.0)
                        .color(theme::MUTED),
                );
                if st.size_warn {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new("This plan may be too long to paste.").size(12.0).color(theme::AMBER));
                    });
                }
            });
            ui.add_space(4.0);
            let mut preview_buf = preview_body(&st.preview).to_string();
            ScrollArea::vertical().max_height(layout.preview_h).id_salt("handoff_preview").show(ui, |ui| {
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
                if theme::primary_button_enabled(ui, st.input.is_ok(), "Copy").clicked() {
                    do_copy = true;
                }
                if ui.add_enabled(st.input.is_ok(), egui::Button::new("Save as .md")).clicked() {
                    do_save = true;
                }
                if let Some((err, msg)) = &st.status {
                    ui.label(RichText::new(msg).size(12.0).color(if *err { theme::DANGER } else { theme::TEAL }));
                }
            });

            footer_hints(ui, &[("Esc", "close")]);

            if st.input.is_ok() && ui.input(|i| i.modifiers.command && i.key_pressed(Key::Enter)) {
                do_copy = true;
            }
        });
    }) {
        st.win_w = Some(inner.response.rect.width());
    }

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
        if let Some(picked) =
            rfd::FileDialog::new().add_filter("Markdown", &["md"]).set_file_name(&default_name).save_file()
        {
            let path = ensure_md_extension(&picked);
            if needs_overwrite_confirm(&picked, &path) && !confirm_overwrite(&path) {
                st.status = Some((false, "Save cancelled".into()));
                return Some(st);
            }
            match std::fs::write(&path, &preview) {
                Ok(()) => match persist(app, &st.opts) {
                    Ok(()) => st.status = Some((false, format!("Saved {}", path.display()))),
                    Err(e) => {
                        st.status = Some((true, format!("Saved {}; settings not saved: {e}", path.display())));
                    }
                },
                Err(e) => st.status = Some((true, format!("Could not save: {e}"))),
            }
        } else if let Err(e) = persist(app, &st.opts) {
            // Save picker cancelled — still persist toggles; show failure in-dialog.
            st.status = Some((true, format!("Settings not saved: {e}")));
        }
        return Some(st);
    }

    Some(st)
}

/// Persist Scope / Ask / Context / toggles when the dialog closes.
/// Failures land in [`App::error`] (footer) since the dialog is gone.
pub fn on_close(app: &mut App, st: &HandoffState) {
    if let Err(e) = persist(app, &st.opts) {
        app.error = Some(format!("Could not save handoff settings: {e}"));
    }
}

fn persist(app: &mut App, opts: &Options) -> Result<(), String> {
    handoff::save_options(&app.db, opts).map_err(|e| {
        let msg = format!("Could not save handoff settings: {e}");
        app.error = Some(msg.clone());
        e
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::overlay::{clamp_center_offset, modal_offset, modal_offset_clamped};

    #[test]
    fn dialog_layout_fits_focus_min_window() {
        // FOCUS_MIN is 320×400 — stay between titlebar and footer.
        let layout = dialog_layout(320.0, 400.0, true);
        let win_w = layout.max_w + FRAME_PAD_X;
        let win_h = layout.max_body_h + FRAME_PAD_Y;
        assert!(win_w <= 320.0 - 2.0 * SCREEN_EDGE, "width {win_w} overflows");
        assert!(layout.top >= TITLEBAR_H, "under titlebar");
        assert!(layout.top + win_h <= 400.0 - FOOTER_H, "into footer: bottom {}", layout.top + win_h);
        assert!(layout.min_w <= layout.max_w);
    }

    #[test]
    fn dialog_layout_full_view_keeps_preferred_width() {
        let layout = dialog_layout(1180.0, 700.0, false);
        assert_eq!(layout.min_w, 560.0);
        assert_eq!(layout.max_w, 640.0);
        assert_eq!(layout.top, 120.0);
        assert_eq!(layout.preview_h, 220.0);
    }

    #[test]
    fn dialog_layout_full_min_keeps_preview_at_220() {
        // FULL_MIN 900×560 — usable body is under the old 520 cliff but still fits a 220 preview.
        let layout = dialog_layout(900.0, 560.0, false);
        assert_eq!(layout.preview_h, 220.0);
        assert!(layout.max_body_h >= 340.0, "body {}", layout.max_body_h);
    }

    #[test]
    fn clamp_center_offset_keeps_goals_dialog_on_screen() {
        let screen_w = 900.0;
        let win_w = 640.0 + FRAME_PAD_X;
        let offset = clamp_center_offset(250.0, screen_w, win_w);
        assert!(offset < 250.0, "should pull left from 250");
        let half = win_w / 2.0;
        assert!((screen_w / 2.0 + offset) - half >= SCREEN_EDGE);
        assert!((screen_w / 2.0 + offset) + half <= screen_w - SCREEN_EDGE);
    }

    #[test]
    fn modal_offset_clamped_uses_app_goals_offset() {
        let mut app = App::new(crate::db::Db::open_in_memory().unwrap(), None);
        app.goto(crate::app::Screen::Goals);
        assert_eq!(modal_offset(&app), 250.0);
        let wide = modal_offset_clamped(&app, 900.0, 640.0 + FRAME_PAD_X);
        let narrow = modal_offset_clamped(&app, 900.0, 560.0 + FRAME_PAD_X);
        // Narrower dialog needs less left pull — stays closer to the desired Goals offset.
        assert!(narrow > wide, "narrow {narrow} should be right of wide {wide}");
        assert!(narrow < 250.0);
        assert_eq!(wide, clamp_center_offset(250.0, 900.0, 640.0 + FRAME_PAD_X));
    }

    #[test]
    fn ensure_md_extension_adds_or_keeps() {
        assert_eq!(ensure_md_extension(Path::new("plan")), PathBuf::from("plan.md"));
        assert_eq!(ensure_md_extension(Path::new("plan.txt")), PathBuf::from("plan.md"));
        assert_eq!(ensure_md_extension(Path::new("plan.MD")), PathBuf::from("plan.MD"));
        assert_eq!(ensure_md_extension(Path::new(".md")), PathBuf::from(".md"));
        assert_eq!(
            ensure_md_extension(Path::new(r"C:\tmp\vector-handoff-2026-12-16.md")),
            PathBuf::from(r"C:\tmp\vector-handoff-2026-12-16.md")
        );
    }

    #[test]
    fn needs_overwrite_confirm_only_when_extension_rewrites_to_existing() {
        let dir = std::env::temp_dir().join(format!("vector-handoff-ow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let existing = dir.join("foo.md");
        std::fs::write(&existing, "x").unwrap();

        let picked = dir.join("foo");
        let corrected = ensure_md_extension(&picked);
        assert_eq!(corrected, existing);
        assert!(needs_overwrite_confirm(&picked, &corrected));

        // Picker already chose .md — OS overwrite prompt covered this path.
        assert!(!needs_overwrite_confirm(&existing, &existing));

        // Corrected path does not exist — no prompt.
        let other = dir.join("bar");
        let other_md = ensure_md_extension(&other);
        assert!(!needs_overwrite_confirm(&other, &other_md));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preview_body_starts_at_snapshot_when_present() {
        let md = "---\nvector_handoff: 1\n---\n\n# Vector plan handoff\n\n## Instructions for the AI\nRules\n\n## Snapshot\nToday 2026-12-27.\n";
        assert_eq!(preview_body(md), "## Snapshot\nToday 2026-12-27.\n");
    }

    #[test]
    fn preview_body_falls_back_past_frontmatter() {
        let md = "---\nfoo: bar\n---\n\n# Title\nBody\n";
        assert_eq!(preview_body(md), "# Title\nBody\n");
    }
}
