//! Today / My Day: tasks due today and upcoming. Effort and habits live on the Dashboard.

use eframe::egui::{self, Align, Layout, Margin, RichText, ScrollArea, Ui};

use crate::app::{App, Cache, UpcomingGroup};
use crate::models::Task;
use crate::recur::{Frequency, Rule};
use crate::theme;
use crate::ui::tasklist;

/// Clears the 38px footer so the last row can scroll fully into view.
const SCROLL_END_PAD: f32 = 48.0;

pub fn show(app: &mut App, ui: &mut Ui) {
    let mut acts: Vec<tasklist::Act> = Vec::new();
    {
        let focus = app.focus_mode;
        let overlay_open = !matches!(app.overlay, crate::ui::overlay::Overlay::None);
        let margin_x = if focus { 20 } else { 56 };
        let cache = &app.cache;
        let selected = app.selected;
        let scroll = app.scroll_to_selected;
        let groups = cache.upcoming_groups();
        let row_count = groups.len();
        // Always show one row per group (next occurrence only) — no expand/collapse.
        ScrollArea::vertical()
            .auto_shrink([false, false])
            // Keep width stable when content crosses the viewport (avoids scrollbar flicker).
            .scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .show(ui, |ui| {
                egui::Frame::new().inner_margin(Margin::symmetric(margin_x, 28)).show(ui, |ui| {
                    let tasks = cache.today_tasks();
                    header(ui, cache);
                    if cache.goals.is_empty() && tasks.is_empty() && groups.is_empty() {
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
                    if !groups.is_empty() {
                        let offset = tasks.len();
                        section(ui, "UPCOMING", &row_count.to_string());
                        for (gi, g) in groups.iter().enumerate() {
                            let Some(next) = g.tasks.first().copied() else { continue };
                            let mut up_acts = Vec::new();
                            let sel = selected.and_then(|s| s.checked_sub(offset + gi));
                            tasklist::rows(ui, cache, &[next], opts(sel), &mut up_acts);
                            acts.extend(up_acts.into_iter().map(|a| match a {
                                tasklist::Act::Select(_) => tasklist::Act::Select(offset + gi),
                                a => a,
                            }));
                            if let Some(caption) = series_caption(cache, g) {
                                ui.add_space(1.0);
                                ui.label(RichText::new(caption).size(11.0).color(theme::MUTED));
                                ui.add_space(4.0);
                            }
                        }
                    }
                    ui.add_space(SCROLL_END_PAD);
                });
            });
    }
    app.scroll_to_selected = false;
    tasklist::apply(app, acts);
}

fn series_caption(cache: &Cache, g: &UpcomingGroup<'_>) -> Option<String> {
    g.recurrence_id?;
    let more = g.tasks.len().saturating_sub(1);
    if more == 0 {
        return None;
    }
    let freq = series_freq_label(cache, g.tasks.first()?);
    Some(format!("{freq} · +{more} more in series"))
}

fn series_freq_label(cache: &Cache, t: &Task) -> String {
    let Some(rid) = t.recurrence_id else { return "repeating".into() };
    let Some(r) = cache.recurrences.iter().find(|r| r.id == rid) else {
        return "repeating".into();
    };
    let Ok(rule) = serde_json::from_str::<Rule>(&r.rule_json) else {
        return "repeating".into();
    };
    match rule.frequency {
        Frequency::Daily => "daily".into(),
        Frequency::Weekly if rule.weekdays.as_slice() == [0, 1, 2, 3, 4] => "weekdays".into(),
        Frequency::Weekly => "weekly".into(),
        Frequency::Monthly => "monthly".into(),
        Frequency::Yearly => "yearly".into(),
    }
}

fn header(ui: &mut Ui, cache: &Cache) {
    let (done, total) = cache.today_progress();
    ui.horizontal(|ui| {
        ui.heading("Today");
        ui.add_space(6.0);
        ui.label(RichText::new(cache.today.format("%a %-d %b").to_string()).monospace().size(12.0).color(theme::MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(format!("{done} of {total} done")).monospace().size(13.0).color(theme::TEXT_2));
            if cache.focus_secs >= 60 {
                ui.add_space(10.0);
                let focus = format!("{} focused", crate::timer::duration_label(cache.focus_secs));
                ui.label(RichText::new(focus).monospace().size(12.0).color(theme::MUTED));
            }
        });
    });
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
