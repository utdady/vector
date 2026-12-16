//! Data hub: import/export, recurring series, settings, help, and about.

use chrono::NaiveDate;
use eframe::egui::{self, CornerRadius, Frame, Margin, RichText, ScrollArea, Ui};

use crate::app::App;
use crate::models::{Recurrence, Template};
use crate::notify::Kind as NotifKind;
use crate::recur::{self, Rule};
use crate::template::{self, Preview};
use crate::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum HubTab {
    #[default]
    Data,
    Settings,
    Help,
    About,
}

#[derive(Default)]
pub struct DataState {
    pending: Option<(String, Template, Preview)>,
    /// `(is_error, text)` result of the last import or export.
    status: Option<(bool, String)>,
    pub tab: HubTab,
}

enum Act {
    Pick,
    Import,
    Cancel,
    Export,
    PickTodo,
    Pause(i64, bool),
    DeleteSeries(i64),
    EditSeries(i64),
    Lead(i64, i64),
    End(i64, Option<NaiveDate>),
    ApplyLeadDefaults,
    SaveNotify,
    ToggleUpdateCheck(bool),
    CheckUpdate,
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let mut act = None;
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        Frame::new().inner_margin(Margin::symmetric(56, 32)).show(ui, |ui| {
            ui.set_max_width(640.0);
            ui.heading("Data");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                for (label, tab) in [
                    ("Data", HubTab::Data),
                    ("Settings", HubTab::Settings),
                    ("Help", HubTab::Help),
                    ("About", HubTab::About),
                ] {
                    if ui.selectable_label(app.data.tab == tab, label).clicked() {
                        app.data.tab = tab;
                    }
                }
            });
            ui.add_space(4.0);

            match app.data.tab {
                HubTab::Data => show_data_tab(app, ui, &mut act),
                HubTab::Settings => show_settings_tab(app, ui, &mut act),
                HubTab::Help => show_help_tab(ui),
                HubTab::About => show_about_tab(app, ui),
            }

            if let Some((is_err, text)) = &app.data.status {
                ui.add_space(14.0);
                ui.label(RichText::new(text).color(if *is_err { theme::DANGER } else { theme::TEAL }));
            }
        });
    });

    match act {
        Some(Act::Pick) => pick(app),
        Some(Act::Import) => import(app),
        Some(Act::Cancel) => app.data.pending = None,
        Some(Act::Export) => export(app),
        Some(Act::PickTodo) => pick_todo(app),
        Some(Act::Pause(id, paused)) => app.run(|db| db.set_recurrence_paused(id, paused)),
        Some(Act::DeleteSeries(id)) => app.run(|db| db.delete_recurrence(id)),
        Some(Act::EditSeries(id)) => {
            if let Some(r) = app.cache.recurrences.iter().find(|r| r.id == id).cloned() {
                app.overlay =
                    crate::ui::overlay::Overlay::QuickAdd(crate::ui::overlay::QuickAddState::editing_series(&r));
            }
        }
        Some(Act::Lead(id, days)) => {
            let today = app.cache.today;
            app.run(|db| {
                db.set_recurrence_lead_days(id, days)?;
                db.regenerate_recurrence(id, today)
            });
        }
        Some(Act::End(id, end)) => {
            let today = app.cache.today;
            app.run(|db| {
                db.set_recurrence_end_date(id, end)?;
                db.regenerate_recurrence(id, today)
            });
        }
        Some(Act::ApplyLeadDefaults) => {
            let today = app.cache.today;
            let series = app.cache.recurrences.clone();
            app.run(|db| {
                for r in &series {
                    let Ok(rule) = serde_json::from_str::<Rule>(&r.rule_json) else { continue };
                    let lead = recur::default_lead_days(&rule);
                    if r.lead_days == lead {
                        continue;
                    }
                    db.set_recurrence_lead_days(r.id, lead)?;
                    db.regenerate_recurrence(r.id, today)?;
                }
                Ok(())
            });
            app.data.status = Some((false, "Reset lead days to 0 and regenerated series.".into()));
        }
        Some(Act::SaveNotify) => {
            let s = app.notify_settings.clone();
            app.run(|db| db.save_notification_settings(&s));
            app.schedule_wake_async();
        }
        Some(Act::ToggleUpdateCheck(on)) => app.set_update_check_enabled(on),
        Some(Act::CheckUpdate) => app.request_update_check(&ctx),
        None => {}
    }
}

fn show_data_tab(app: &mut App, ui: &mut Ui, act: &mut Option<Act>) {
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
                    *act = Some(Act::Pick);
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
                        RichText::new(format!("Duplicate titles in file (kept first): {}", p.skipped.join(", ")))
                            .size(12.0)
                            .color(theme::AMBER),
                    );
                }
                if !p.warnings.is_empty() {
                    ui.label(
                        RichText::new(format!("Warnings: {}", format_warnings(&p.warnings)))
                            .size(12.0)
                            .color(theme::AMBER),
                    );
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Import").clicked() {
                        *act = Some(Act::Import);
                    }
                    if ui.button("Cancel").clicked() {
                        *act = Some(Act::Cancel);
                    }
                });
            }
        }
    });

    card(ui, "MICROSOFT TO DO", |ui| {
        ui.label(
            RichText::new(
                "One list per file (Graph JSON with a value array of tasks). displayName becomes the \
                 tag, or todo if omitted. Re-import keeps your edits — only new tasks are added. A \
                 timestamped database backup is made first. Multi-list import waits on Microsoft's export.",
            )
            .size(12.0)
            .color(theme::MUTED),
        );
        ui.add_space(8.0);
        if ui.button("Import To Do list…").clicked() {
            *act = Some(Act::PickTodo);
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
            *act = Some(Act::Export);
        }
    });

    card(ui, "RECURRING", |ui| {
        ui.label(
            RichText::new(
                "Pause stops new instances. Delete removes the series and its open generated tasks; \
                 edited (detached) and completed ones stay as ordinary tasks. New series default to \
                 lead 0 (create when due). Raise lead days to show instances early for planning.",
            )
            .size(12.0)
            .color(theme::MUTED),
        );
        ui.add_space(8.0);
        if !app.cache.recurrences.is_empty() {
            if ui.button("Reset lead days to 0 (create when due)").clicked() {
                *act = Some(Act::ApplyLeadDefaults);
            }
            ui.add_space(8.0);
        }
        if app.cache.recurrences.is_empty() {
            ui.label(RichText::new("No recurring series yet. Set Repeat when adding a task.").color(theme::TEXT_2));
        } else {
            let series = app.cache.recurrences.clone();
            let today = app.cache.today;
            for r in &series {
                series_row(ui, r, today, act);
                ui.add_space(10.0);
            }
        }
    });
}

fn show_settings_tab(app: &mut App, ui: &mut Ui, act: &mut Option<Act>) {
    ui.label(RichText::new("Notification preferences for in-app banners and Windows toasts.").color(theme::TEXT_2));

    card(ui, "NOTIFICATIONS", |ui| {
        ui.label(
            RichText::new(
                "In-app banners on open and after changes. On Windows, Task Scheduler wakes \
                 `vector --notify` while the app is closed; toasts use Vector’s AUMID with \
                 Done / Snooze via `vector://` (body click opens the app). Quiet hours and a \
                 daily cap keep noise down. Dev: `vector --notify-test` shows one throwaway toast.",
            )
            .size(12.0)
            .color(theme::MUTED),
        );
        ui.add_space(8.0);
        let s = &mut app.notify_settings;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Daily cap").size(12.0).color(theme::TEXT_2));
            if ui.add(egui::DragValue::new(&mut s.daily_cap).range(0..=20)).changed() {
                *act = Some(Act::SaveNotify);
            }
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Quiet").size(12.0).color(theme::TEXT_2));
            let mut qs = s.quiet_start.map(|t| t.format("%H:%M").to_string()).unwrap_or_default();
            let mut qe = s.quiet_end.map(|t| t.format("%H:%M").to_string()).unwrap_or_default();
            let a = ui.add(egui::TextEdit::singleline(&mut qs).desired_width(48.0).hint_text("22:00"));
            ui.label("–");
            let b = ui.add(egui::TextEdit::singleline(&mut qe).desired_width(48.0).hint_text("07:00"));
            if a.lost_focus() || b.lost_focus() {
                s.quiet_start = parse_hm_opt(&qs);
                s.quiet_end = parse_hm_opt(&qe);
                *act = Some(Act::SaveNotify);
            }
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Timer length").size(12.0).color(theme::TEXT_2));
            if ui.add(egui::DragValue::new(&mut s.default_timer_mins).range(1..=240).suffix(" min")).changed() {
                *act = Some(Act::SaveNotify);
            }
        });
        if ui.checkbox(&mut s.sound_enabled, "Play sound when timer target ends").changed() {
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
            if ui.checkbox(&mut on, label).changed() {
                s.set_enabled(*kind, on);
                *act = Some(Act::SaveNotify);
            }
        }
    });

    ui.add_space(16.0);
    card(ui, "UPDATES", |ui| {
        ui.label(
            RichText::new(
                "Optional check against GitHub Releases. Off by default — Vector stays offline \
                 until you turn this on. Checks run in the background and never download or \
                 install anything.",
            )
            .size(12.0)
            .color(theme::MUTED),
        );
        ui.add_space(8.0);
        let mut on = app.update_check_enabled;
        if ui.checkbox(&mut on, "Check for updates (at most once a day when the app opens)").changed() {
            *act = Some(Act::ToggleUpdateCheck(on));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let checking = matches!(app.update_check, crate::update::CheckState::Checking);
            if ui.add_enabled(!checking, egui::Button::new("Check now")).clicked() {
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
}

fn show_help_tab(ui: &mut Ui) {
    ui.label(RichText::new("Shortcuts, quick-add syntax, and how the screens fit together.").color(theme::TEXT_2));

    card(ui, "SHORTCUTS", |ui| {
        let search = if cfg!(target_os = "macos") { "⌘K" } else { "Ctrl+K" };
        for (keys, desc) in [
            ("1–5", "Switch screen (Dashboard, Inbox, Today, Goals, Data)"),
            ("J / K or ↑ / ↓", "Move selection"),
            ("Space", "Toggle selected task or habit"),
            ("Enter", "Edit selected task / open goal framework"),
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

    card(ui, "QUICK ADD EXAMPLES", |ui| {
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

    card(ui, "GUIDES", |ui| {
        ui.label(
            RichText::new(
                "Inbox: To triage (no goal, no date) plus Due today / overdue. Upcoming stays on Today.\n\n\
                 Recurring: edit a generated task as This instance (detach), This and following \
                 (split series), or Whole series. Data → Recurring manages pause, lead days, and end date.\n\n\
                 Completing a timed task opens Save/Discard so focus time isn't lost.",
            )
            .size(12.0)
            .color(theme::TEXT_2),
        );
    });
}

fn show_about_tab(app: &App, ui: &mut Ui) {
    ui.label(RichText::new("Version, license, and where your data lives.").color(theme::TEXT_2));

    card(ui, "VERSION", |ui| {
        ui.label(RichText::new(format!("Vector {}", env!("CARGO_PKG_VERSION"))).size(15.0).color(theme::TEXT));
        let blurb = if app.update_check_enabled {
            "A small native app for goals, tasks and daily effort. Local SQLite; optional GitHub update checks when enabled in Settings."
        } else {
            "A small native app for goals, tasks and daily effort. Local SQLite, no network."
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
        ui.label(RichText::new(env!("CARGO_PKG_REPOSITORY")).monospace().size(12.0).color(theme::TEAL));
    });

    card(ui, "LICENSE", |ui| {
        ui.label(
            RichText::new(
                "MIT License. UI embeds Inter and JetBrains Mono under the SIL Open Font License 1.1 \
                 (see assets/fonts/).",
            )
            .size(12.0)
            .color(theme::TEXT_2),
        );
    });

    card(ui, "DATA FOLDER", |ui| {
        let path = crate::db::Db::default_path().map_or_else(|e| e, |p| p.display().to_string());
        ui.label(RichText::new(path).monospace().size(12.0).color(theme::TEXT_2));
        ui.label(
            RichText::new("vector.db holds everything. Window layout is saved separately under data/app.ron.")
                .size(12.0)
                .color(theme::MUTED),
        );
    });
}

fn parse_hm_opt(s: &str) -> Option<chrono::NaiveTime> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    chrono::NaiveTime::parse_from_str(s, "%H:%M").ok().or_else(|| chrono::NaiveTime::parse_from_str(s, "%H:%M:%S").ok())
}

fn series_row(ui: &mut Ui, r: &Recurrence, today: NaiveDate, act: &mut Option<Act>) {
    let rule = serde_json::from_str::<Rule>(&r.rule_json).ok();
    let summary = rule.as_ref().map(rule_summary).unwrap_or_else(|| "invalid rule".into());
    ui.horizontal(|ui| {
        ui.label(RichText::new(&r.title).color(theme::TEXT));
        if r.paused {
            ui.label(RichText::new("paused").size(12.0).color(theme::AMBER));
        }
    });
    ui.label(
        RichText::new(format!("{summary} · from {} · lead {}d", r.start_date, r.lead_days))
            .size(12.0)
            .color(theme::TEXT_2),
    );
    if let Some(rule) = &rule {
        if let Ok(start) = NaiveDate::parse_from_str(&r.start_date, "%Y-%m-%d") {
            let next = recur::occurrences(rule, start, today, today + chrono::Duration::days(400));
            let preview: Vec<_> = next.iter().take(5).map(|d| d.format("%a %-d %b").to_string()).collect();
            if !preview.is_empty() {
                ui.label(RichText::new(format!("Next: {}", preview.join(" · "))).size(12.0).color(theme::TEAL));
            }
        }
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if ui.button("Edit").clicked() {
            *act = Some(Act::EditSeries(r.id));
        }
        let pause_label = if r.paused { "Resume" } else { "Pause" };
        if ui.button(pause_label).clicked() {
            *act = Some(Act::Pause(r.id, !r.paused));
        }
        if ui.button("Delete series").clicked() {
            *act = Some(Act::DeleteSeries(r.id));
        }
        ui.label(RichText::new("Lead").size(12.0).color(theme::MUTED));
        let mut lead = r.lead_days;
        if ui.add(egui::DragValue::new(&mut lead).range(0..=90).suffix(" days")).changed() {
            *act = Some(Act::Lead(r.id, lead));
        }
        ui.label(RichText::new("Ends").size(12.0).color(theme::MUTED));
        let mut end_s = r.end_date.clone().unwrap_or_default();
        let end_edit = ui.add(egui::TextEdit::singleline(&mut end_s).hint_text("YYYY-MM-DD").desired_width(100.0));
        if end_edit.lost_focus() {
            let end =
                if end_s.trim().is_empty() { None } else { NaiveDate::parse_from_str(end_s.trim(), "%Y-%m-%d").ok() };
            if end.is_some() || end_s.trim().is_empty() {
                *act = Some(Act::End(r.id, end));
            }
        }
        if r.end_date.is_some() && ui.small_button("Clear end").clicked() {
            *act = Some(Act::End(r.id, None));
        }
    });
}

fn rule_summary(rule: &Rule) -> String {
    use crate::recur::{Anchor, Frequency, MonthlyMode};
    let every = if rule.interval == 1 { String::new() } else { format!(" every {}", rule.interval) };
    let mut s = match rule.frequency {
        Frequency::Daily => format!("Daily{every}"),
        Frequency::Weekly if rule.weekdays == [0, 1, 2, 3, 4] => "Weekdays".into(),
        Frequency::Weekly if rule.weekdays.is_empty() => format!("Weekly{every}"),
        Frequency::Weekly => format!("Weekly{every} ({})", weekday_labels(&rule.weekdays)),
        Frequency::Monthly => {
            let mode = match &rule.monthly {
                MonthlyMode::DayOfMonth => "day-of-month",
                MonthlyMode::LastDay => "last day",
                MonthlyMode::NthWeekday { n, weekday } => {
                    return format!(
                        "Monthly{every} ({} {}){}",
                        match *n {
                            -1 => "last".into(),
                            n => format!("{n}th"),
                        },
                        weekday_labels(&[*weekday]),
                        if rule.anchor == Anchor::AfterCompletion { " · after done" } else { "" }
                    );
                }
            };
            format!("Monthly{every} ({mode})")
        }
        Frequency::Yearly => format!("Yearly{every}"),
    };
    if rule.anchor == Anchor::AfterCompletion {
        s.push_str(" · after done");
    }
    s
}

fn weekday_labels(days: &[u8]) -> String {
    const NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    days.iter().filter_map(|&d| NAMES.get(d as usize).copied()).collect::<Vec<_>>().join(",")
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
        Ok(p) => {
            let mut msg = format!(
                "Added {} goals, updated {}, touching {} milestones, {} metrics, {} habits, {} tasks.",
                p.goals, p.updated, p.milestones, p.metrics, p.habits, p.tasks
            );
            if !p.warnings.is_empty() {
                msg.push_str(&format!(" Warnings: {}.", format_warnings(&p.warnings)));
            }
            (false, msg)
        }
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

fn pick_todo(app: &mut App) {
    let Some(path) = rfd::FileDialog::new().add_filter("To Do list", &["json"]).pick_file() else {
        return;
    };
    let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
    let result = std::fs::read_to_string(&path)
        .map_err(|e| format!("Could not read {name}: {e}"))
        .and_then(|json| crate::mstodo::import_list_json(&mut app.db, &json));
    app.data.status = Some(match result {
        Ok(r) => {
            let mut msg = format!(
                "To Do import from {name}: created {}, kept {} existing (local edits preserved).",
                r.created, r.preserved
            );
            if !r.skipped.is_empty() {
                msg.push_str(&format!(" Skipped {}.", r.skipped.len()));
            }
            if !r.warnings.is_empty() {
                msg.push_str(&format!(" Warnings: {}.", format_warnings(&r.warnings)));
            }
            (false, msg)
        }
        Err(e) => (true, e),
    });
    app.reload();
}

/// First few warnings joined with "; ", then "and N more" when the list is long.
fn format_warnings(warnings: &[String]) -> String {
    const SHOW: usize = 3;
    if warnings.len() <= SHOW {
        return warnings.join("; ");
    }
    let head = warnings[..SHOW].join("; ");
    format!("{head}; and {} more", warnings.len() - SHOW)
}

#[cfg(test)]
mod tests {
    use super::format_warnings;

    #[test]
    fn format_warnings_truncates_after_three() {
        assert_eq!(format_warnings(&[]), "");
        assert_eq!(format_warnings(&["a".into()]), "a");
        assert_eq!(format_warnings(&["a".into(), "b".into(), "c".into()]), "a; b; c");
        assert_eq!(
            format_warnings(&["a".into(), "b".into(), "c".into(), "d".into(), "e".into()]),
            "a; b; c; and 2 more"
        );
    }
}
