//! Inbox: unscheduled tasks to triage, plus today's / overdue items.

use eframe::egui::{self, Align, Layout, Margin, RichText, ScrollArea, Ui};

use crate::app::App;
use crate::theme;
use crate::ui::tasklist;

pub fn show(app: &mut App, ui: &mut Ui) {
    let mut acts = Vec::new();
    {
        let overlay_open = !matches!(app.overlay, crate::ui::overlay::Overlay::None);
        let cache = &app.cache;
        let (selected, scroll) = (app.selected, app.scroll_to_selected);
        let triage = cache.inbox_triage_tasks();
        let due = cache.inbox_due_tasks();
        let total = triage.len() + due.len();
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(Margin::symmetric(56, 28)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Inbox");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(format!("{total} open")).monospace().size(13.0).color(theme::TEXT_2));
                    });
                });
                ui.label(
                    RichText::new(
                        "Unscheduled tasks to triage, plus everything due today or overdue. Upcoming stays on Today.",
                    )
                    .size(12.0)
                    .color(theme::MUTED),
                );
                ui.add_space(18.0);
                let opts = |sel| tasklist::RowsOpts { selected: sel, scroll, focus_mode: false, overlay_open };
                section(ui, "TO TRIAGE", triage.len());
                if triage.is_empty() {
                    ui.label(RichText::new("Nothing to triage. Press N to capture something.").color(theme::TEXT_2));
                } else {
                    tasklist::rows(ui, cache, &triage, opts(selected), &mut acts);
                }
                if !due.is_empty() {
                    let offset = triage.len();
                    section(ui, "DUE TODAY", due.len());
                    let mut due_acts = Vec::new();
                    let sel = selected.and_then(|s| s.checked_sub(offset));
                    tasklist::rows(ui, cache, &due, opts(sel), &mut due_acts);
                    acts.extend(due_acts.into_iter().map(|a| match a {
                        tasklist::Act::Select(i) => tasklist::Act::Select(i + offset),
                        a => a,
                    }));
                }
                ui.add_space(48.0); // clear the 38px footer
            });
        });
    }
    app.scroll_to_selected = false;
    tasklist::apply(app, acts);
}

fn section(ui: &mut Ui, left: &str, count: usize) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(left).size(11.0).color(theme::TEXT_2));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(count.to_string()).size(11.0).color(theme::TEXT_2));
        });
    });
    ui.add_space(6.0);
}
