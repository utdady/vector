//! Settings hub: preferences, help, and about.

use eframe::egui::{self, CornerRadius, Frame, Margin, RichText, ScrollArea, Ui};

use crate::app::App;
use crate::notify::Kind as NotifKind;
use crate::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Preferences,
    Help,
    About,
}

#[derive(Default)]
pub struct SettingsState {
    pub tab: SettingsTab,
    quiet_seeded: bool,
    quiet_start: String,
    quiet_end: String,
    quiet_err: Option<String>,
    /// Name drafts keyed by agent id. Reseeded when the cached agent list changes.
    agent_names: Vec<(i64, String)>,
    agent_colors: Vec<(i64, eframe::egui::Color32)>,
    agent_seed: Vec<i64>,
}

enum Act {
    SaveNotify,
    ToggleUpdateCheck(bool),
    CheckUpdate,
    SaveAgent { id: i64, name: String, color: String },
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let mut act = None;
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        Frame::new().inner_margin(Margin::symmetric(56, 32)).show(ui, |ui| {
            ui.set_max_width(640.0);
            ui.heading("Settings");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                for (label, tab) in [
                    ("Preferences", SettingsTab::Preferences),
                    ("Help", SettingsTab::Help),
                    ("About", SettingsTab::About),
                ] {
                    if ui.selectable_label(app.settings.tab == tab, label).clicked() {
                        app.settings.tab = tab;
                    }
                }
            });
            ui.add_space(4.0);

            match app.settings.tab {
                SettingsTab::Preferences => show_preferences(app, ui, &mut act),
                SettingsTab::Help => show_help(ui),
                SettingsTab::About => show_about(app, ui),
            }
            ui.add_space(48.0);
        });
    });

    match act {
        Some(Act::SaveNotify) => {
            let s = app.notify_settings.clone();
            app.run(|db| db.save_notification_settings(&s));
            app.schedule_wake_async();
        }
        Some(Act::ToggleUpdateCheck(on)) => app.set_update_check_enabled(on),
        Some(Act::CheckUpdate) => app.request_update_check(&ctx),
        Some(Act::SaveAgent { id, name, color }) => {
            app.run(|db| db.update_agent(id, &name, &color));
        }
        None => {}
    }
}

fn show_preferences(app: &mut App, ui: &mut Ui, act: &mut Option<Act>) {
    if !app.settings.quiet_seeded {
        app.settings.quiet_start =
            app.notify_settings.quiet_start.map(|t| t.format("%H:%M").to_string()).unwrap_or_default();
        app.settings.quiet_end =
            app.notify_settings.quiet_end.map(|t| t.format("%H:%M").to_string()).unwrap_or_default();
        app.settings.quiet_seeded = true;
    }
    card(ui, "Notifications", |ui| {
        let s = &mut app.notify_settings;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Daily cap").size(12.0).color(theme::TEXT_2));
            if ui.add(egui::DragValue::new(&mut s.daily_cap).range(0..=20)).changed() {
                *act = Some(Act::SaveNotify);
            }
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Quiet").size(12.0).color(theme::TEXT_2));
            let a = ui
                .add(egui::TextEdit::singleline(&mut app.settings.quiet_start).desired_width(54.0).hint_text("22:00"));
            ui.label("–");
            let b =
                ui.add(egui::TextEdit::singleline(&mut app.settings.quiet_end).desired_width(54.0).hint_text("07:00"));
            if a.changed() || b.changed() {
                app.settings.quiet_err = None;
            }
            if a.lost_focus() || b.lost_focus() {
                match (parse_hm_field(&app.settings.quiet_start), parse_hm_field(&app.settings.quiet_end)) {
                    (Ok(qs), Ok(qe)) => {
                        s.quiet_start = qs;
                        s.quiet_end = qe;
                        app.settings.quiet_err = None;
                        *act = Some(Act::SaveNotify);
                    }
                    _ => {
                        app.settings.quiet_err = Some("Use 24-hour HH:MM (e.g. 22:00 – 07:00) or leave blank.".into());
                    }
                }
            }
        });
        if let Some(err) = &app.settings.quiet_err {
            ui.label(RichText::new(err).size(12.0).color(theme::DANGER));
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Timer length").size(12.0).color(theme::TEXT_2));
            if ui.add(egui::DragValue::new(&mut s.default_timer_mins).range(1..=240).suffix(" min")).changed() {
                *act = Some(Act::SaveNotify);
            }
        });
        if theme::check_box_label(ui, &mut s.sound_enabled, "Play sound when timer target ends").changed() {
            *act = Some(Act::SaveNotify);
        }
        ui.add_space(4.0);
        for kind in NotifKind::all() {
            let mut on = s.enabled(*kind);
            let label = match kind {
                NotifKind::DueTask => "Due today",
                NotifKind::OverdueTask => "Overdue",
                NotifKind::HabitAtRisk => "Habit at risk",
                NotifKind::MorningBriefing => "Morning briefing",
                NotifKind::EveningReview => "Evening review",
                NotifKind::TimerRunning => "Long-running timer",
                NotifKind::Reminder => "Timed reminders",
            };
            if theme::check_box_label(ui, &mut on, label).changed() {
                s.set_enabled(*kind, on);
                *act = Some(Act::SaveNotify);
            }
        }
    });

    ui.add_space(16.0);
    card(ui, "Updates", |ui| {
        let mut on = app.update_check_enabled;
        if theme::check_box_label(ui, &mut on, "Check for updates once a day when the app opens")
            .on_hover_text("Off by default. Vector stays offline until you turn this on. Checks never download or install anything.")
            .changed()
        {
            *act = Some(Act::ToggleUpdateCheck(on));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let checking = matches!(app.update_check, crate::update::CheckState::Checking);
            let can_check = app.update_check_enabled && !checking;
            let check = ui.add_enabled(can_check, egui::Button::new("Check now"));
            let check = if app.update_check_enabled {
                check
            } else {
                check.on_disabled_hover_text("Turn on update checks first")
            };
            if check.clicked() {
                *act = Some(Act::CheckUpdate);
            }
            if let Some(when) = crate::update::format_last_check_local(&app.db) {
                ui.label(RichText::new(format!("Last checked {when}")).size(12.0).color(theme::MUTED));
            }
        });
        ui.add_space(6.0);
        match &app.update_check {
            crate::update::CheckState::Idle => {}
            crate::update::CheckState::Checking => {
                ui.label(RichText::new("Checking…").size(12.0).color(theme::TEXT_2));
            }
            crate::update::CheckState::UpToDate => {
                ui.label(
                    RichText::new(format!("You are on the latest release ({}).", env!("CARGO_PKG_VERSION")))
                        .size(12.0)
                        .color(theme::TEAL),
                );
            }
            crate::update::CheckState::Available(a) => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("{} available", a.version)).size(12.0).color(theme::TEAL));
                    ui.hyperlink_to(RichText::new("Open release page").size(12.0), &a.html_url);
                });
            }
            crate::update::CheckState::Error(e) => {
                ui.label(RichText::new(e).size(12.0).color(theme::DANGER));
            }
        }
    });

    show_agents(app, ui, act);
}

fn show_agents(app: &mut App, ui: &mut Ui, act: &mut Option<Act>) {
    let ids: Vec<i64> = app.cache.agents.iter().map(|a| a.id).collect();
    if app.settings.agent_seed != ids {
        app.settings.agent_names = app.cache.agents.iter().map(|a| (a.id, a.display_name.clone())).collect();
        app.settings.agent_colors = app.cache.agents.iter().map(|a| (a.id, theme::color_from_hex(&a.color))).collect();
        app.settings.agent_seed = ids;
    }
    card(ui, "Agents", |ui| {
        ui.label(
            RichText::new("Names are self-reported by the client. Rename or recolor an agent and every tag updates.")
                .size(12.0)
                .color(theme::TEXT_2),
        );
        if app.cache.agents.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new("No agent has written yet.").size(12.0).color(theme::MUTED));
            return;
        }
        ui.add_space(8.0);
        for agent in &app.cache.agents {
            let Some((_, name)) = app.settings.agent_names.iter_mut().find(|(id, _)| *id == agent.id) else {
                continue;
            };
            let Some((_, color)) = app.settings.agent_colors.iter_mut().find(|(id, _)| *id == agent.id) else {
                continue;
            };
            ui.horizontal(|ui| {
                let edit = ui.add(egui::TextEdit::singleline(name).desired_width(180.0));
                let color_changed = ui.color_edit_button_srgba(color).changed();
                let name_done = edit.lost_focus();
                if color_changed || name_done {
                    // An empty name is not saved. Put the last saved name back instead of a save error.
                    let saved =
                        vector_core::agent::sanitize_agent_name(name).unwrap_or_else(|| agent.display_name.clone());
                    if saved != *name {
                        *name = saved.clone();
                    }
                    let hex = format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b());
                    *act = Some(Act::SaveAgent { id: agent.id, name: saved, color: hex });
                }
            });
            ui.add_space(4.0);
        }
    });
}

fn show_help(ui: &mut Ui) {
    card(ui, "Shortcuts", |ui| {
        let search = if cfg!(target_os = "macos") { "⌘K" } else { "Ctrl+K" };
        let settings = if cfg!(target_os = "macos") { "⌘," } else { "Ctrl+," };
        for (keys, desc) in [
            ("1–6", "Switch screen (Dashboard, Inbox, Today, Goals, Data, Settings)"),
            (settings, "Open Settings"),
            ("J / K or ↑ / ↓", "Move selection"),
            ("Space", "Toggle selected task or habit"),
            ("Enter", "Edit selected task / open goal framework"),
            ("D", "Task details (notes, tags, steps)"),
            ("N", "New task (or new goal on Goals)"),
            ("S", "Schedule selected task"),
            ("T", "Start or stop timer"),
            ("F", "Focus mode (compact My Day)"),
            ("H", "Copy plan for AI (Today / Goals; not in focus mode)"),
            ("L", "Log a metric"),
            (search, "Search"),
            ("Esc", "Close overlay (keeps timer running from Stop Timer)"),
        ] {
            ui.horizontal(|ui| {
                ui.label(RichText::new(keys).monospace().size(12.0).color(theme::TEAL));
                ui.label(RichText::new(desc).size(12.0).color(theme::TEXT_2));
            });
        }
    });

    card(ui, "Quick add examples", |ui| {
        for (ex, desc) in [
            ("Ship docs @tomorrow !high #Product", "Title, due date, priority, goal tag"),
            ("Gym @fri", "Schedule for next Friday"),
            ("Review PR @2026-12-15", "Exact date"),
            ("Repeat → Daily / Weekly / …", "Creates a recurring series from the editor"),
        ] {
            ui.label(RichText::new(ex).monospace().size(12.0).color(theme::TEXT));
            ui.label(RichText::new(desc).size(12.0).color(theme::MUTED));
            ui.add_space(4.0);
        }
    });

    card(ui, "Guides", |ui| {
        ui.label(
            RichText::new(
                "Inbox: To triage (no goal, no date) plus Due today / overdue. Upcoming stays on Today.\n\n\
                 Recurring: edit a generated task as This instance (detach), This and following \
                 (split series), or Whole series. Data → Recurring manages pause, lead days, and end date.\n\n\
                 Completing a timed task opens Save/Discard so focus time isn't lost.\n\n\
                 Agent tags: a task created by a named client shows that agent's name. Settings → Preferences can rename or recolor each agent.",
            )
            .size(12.0)
            .color(theme::TEXT_2),
        );
    });
}

fn show_about(app: &App, ui: &mut Ui) {
    card(ui, "Version", |ui| {
        ui.label(RichText::new(format!("Vector {}", env!("CARGO_PKG_VERSION"))).size(15.0).color(theme::TEXT));
        let blurb = if app.update_check_enabled {
            "A small native app for goals, tasks and daily effort. Data stays on this computer. Update checks are on."
        } else {
            "A small native app for goals, tasks and daily effort. Data stays on this computer."
        };
        ui.label(RichText::new(blurb).size(12.0).color(theme::TEXT_2));
        if let crate::update::CheckState::Available(a) = &app.update_check {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("{} available", a.version)).size(12.0).color(theme::TEAL));
                ui.hyperlink_to(RichText::new("Open release page").size(12.0), &a.html_url);
            });
        }
        ui.add_space(6.0);
        let repo = env!("CARGO_PKG_REPOSITORY");
        ui.hyperlink_to(RichText::new(repo).monospace().size(12.0), repo);
    });

    card(ui, "License", |ui| {
        ui.label(
            RichText::new(
                "MIT License. UI embeds Inter, Space Grotesk and JetBrains Mono under the SIL Open Font License 1.1 \
                 (see assets/fonts/).",
            )
            .size(12.0)
            .color(theme::TEXT_2),
        );
    });

    card(ui, "Data folder", |ui| {
        let path = crate::db::Db::default_path().map_or_else(|e| e, |p| p.display().to_string());
        ui.label(RichText::new(path).monospace().size(12.0).color(theme::TEXT_2));
        ui.label(RichText::new("This folder holds your plan and window layout.").size(12.0).color(theme::MUTED));
    });
}

fn parse_hm_field(s: &str) -> Result<Option<chrono::NaiveTime>, ()> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    chrono::NaiveTime::parse_from_str(s, "%H:%M")
        .or_else(|_| chrono::NaiveTime::parse_from_str(s, "%H:%M:%S"))
        .map(Some)
        .map_err(|_| ())
}

fn card(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    ui.add_space(20.0);
    ui.label(RichText::new(title).size(11.0).color(theme::TEXT_2));
    ui.add_space(6.0);
    Frame::new().fill(theme::ELEVATED).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(14)).show(
        ui,
        |ui| {
            ui.set_min_width(ui.available_width());
            body(ui);
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_hm_field_distinguishes_blank_valid_and_invalid() {
        assert_eq!(parse_hm_field(""), Ok(None));
        assert_eq!(parse_hm_field("   "), Ok(None));
        assert!(parse_hm_field("22:00").unwrap().is_some());
        assert!(parse_hm_field("25:99").is_err());
        assert!(parse_hm_field("abc").is_err());
    }
}
