//! Inbox: open tasks with no goal and no date, waiting to be scheduled or linked.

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
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(Margin::symmetric(56, 28)).show(ui, |ui| {
                let tasks = cache.inbox_tasks();
                ui.horizontal(|ui| {
                    ui.heading("Inbox");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{} to triage", tasks.len()))
                                .monospace()
                                .size(13.0)
                                .color(theme::TEXT_2),
                        );
                    });
                });
                ui.label(
                    RichText::new(
                        "Tasks with no goal and no date land here. Schedule them, or add a #tag to link a goal.",
                    )
                    .size(12.0)
                    .color(theme::MUTED),
                );
                ui.add_space(18.0);
                if tasks.is_empty() {
                    ui.label(RichText::new("Inbox zero. Press N to capture something.").color(theme::TEXT_2));
                } else {
                    tasklist::rows(
                        ui,
                        cache,
                        &tasks,
                        tasklist::RowsOpts { selected, scroll, focus_mode: false, overlay_open },
                        &mut acts,
                    );
                }
                ui.add_space(48.0); // clear the 38px footer
            });
        });
    }
    app.scroll_to_selected = false;
    tasklist::apply(app, acts);
}
