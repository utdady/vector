//! Task rows shared by Today and Inbox: checkbox, title, pills, and hover actions.
//! Drawing only records intended changes as `Act`s; `apply` runs them after the frame's UI.

use chrono::{Duration, NaiveDate};
use eframe::egui::{vec2, Align, Color32, Layout, RichText, Ui};

use crate::app::{App, Cache};
use crate::models::Task;
use crate::theme;
use crate::ui::dialogs::ScheduleState;
use crate::ui::overlay::Overlay;

/// Reserved width for Timer / Schedule / Delete so due labels and pills don't jump on hover.
const ACTIONS_SLOT: f32 = 148.0;
/// Matches `theme::task_row` height; used to skip off-screen rows without laying them out.
pub const ROW_HEIGHT: f32 = 44.0;

pub enum Act {
    Toggle(i64, bool),
    Delete(i64),
    Schedule(i64),
    Select(usize),
    StartTimer(i64),
    StopTimer,
}

/// Shared options for Today / Inbox task lists.
pub struct RowsOpts {
    pub selected: Option<usize>,
    pub scroll: bool,
    pub focus_mode: bool,
    /// While a modal is open, skip the accent ring and hover actions so they don't poke through.
    pub overlay_open: bool,
}

pub fn rows(ui: &mut Ui, cache: &Cache, tasks: &[&Task], opts: RowsOpts, acts: &mut Vec<Act>) {
    ui.spacing_mut().item_spacing.y = 2.0;
    let clip = ui.clip_rect();
    let n = tasks.len();
    let w = ui.available_width();
    for (i, t) in tasks.iter().enumerate() {
        let y = ui.cursor().min.y;
        let is_sel = opts.selected == Some(i) && !opts.overlay_open;
        // Off-screen below: reserve remaining height (incl. spacing) and stop.
        if y > clip.max.y {
            let rem = n - i;
            if rem > 0 {
                let h = rem as f32 * ROW_HEIGHT + (rem.saturating_sub(1)) as f32 * 2.0;
                ui.allocate_exact_size(vec2(w, h), eframe::egui::Sense::hover());
            }
            break;
        }
        // Off-screen above: keep scroll height without building text layouts (still paint
        // the selected row when scrolling to it so `scroll_to_me` has a widget).
        if y + ROW_HEIGHT < clip.min.y && !(is_sel && opts.scroll) {
            ui.allocate_exact_size(vec2(w, ROW_HEIGHT), eframe::egui::Sense::hover());
            continue;
        }

        let id = ui.id().with(("task", t.id));
        let hov_id = id.with("hover");
        // Hover state from the previous frame decides whether row actions are shown.
        let hovered_before = ui.data(|d| d.get_temp::<bool>(hov_id)).unwrap_or(false);
        let show_actions = !opts.overlay_open && (hovered_before || is_sel);
        let was_done = t.done_at.is_some();
        let mut done = was_done;
        let timing = cache.timer.as_ref().is_some_and(|a| a.task_id == Some(t.id));
        let area =
            t.goal_id.and_then(|gid| cache.goals.iter().find(|g| g.goal.id == gid)).map(|g| g.goal.category.as_str());
        // Full view always reserves the slot; My Day only while actions are visible.
        let reserve_actions = show_actions || !opts.focus_mode;

        let resp = theme::task_row(ui, id, &t.title, &mut done, is_sel, |ui| {
            // Right to left: area at the edge, then priority / due, then the actions slot.
            if let Some(a) = area {
                theme::pill(ui, a, theme::TEXT_2);
            }
            match t.priority.as_str() {
                "high" => theme::pill(ui, "high", theme::AMBER),
                "low" => theme::pill(ui, "low", theme::TEXT_2),
                _ => {}
            }
            if timing {
                theme::pill(ui, "timing", theme::TEAL);
            }
            if let Some(due) = &t.due_date {
                let (text, color) = due_label(due, cache.today);
                ui.label(RichText::new(text).size(12.0).color(color));
            }
            if reserve_actions {
                ui.allocate_ui_with_layout(vec2(ACTIONS_SLOT, 28.0), Layout::right_to_left(Align::Center), |ui| {
                    if !show_actions {
                        return;
                    }
                    if small_button(ui, "Delete", theme::DANGER) {
                        acts.push(Act::Delete(t.id));
                    }
                    if small_button(ui, "Schedule", theme::TEXT_2) {
                        acts.push(Act::Schedule(t.id));
                    }
                    // One timer at a time: other rows offer nothing while one is running.
                    if timing {
                        if small_button(ui, "Stop timer", theme::TEAL) {
                            acts.push(Act::StopTimer);
                        }
                    } else if cache.timer.is_none() && !was_done && small_button(ui, "Timer", theme::TEXT_2) {
                        acts.push(Act::StartTimer(t.id));
                    }
                });
            }
        });
        ui.data_mut(|d| d.insert_temp(hov_id, resp.contains_pointer()));
        if is_sel && opts.scroll {
            resp.scroll_to_me(None);
        }
        if done != was_done {
            acts.push(Act::Toggle(t.id, done));
        } else if resp.clicked() && !opts.overlay_open {
            acts.push(Act::Select(i));
        }
    }
}

pub fn apply(app: &mut App, acts: Vec<Act>) {
    for act in acts {
        match act {
            Act::Toggle(id, done_now) => app.complete_task(id, done_now),
            Act::Delete(id) => {
                // Deleting the timed task leaves the session running (task_id SET NULL). Prompt
                // to save or discard so focus time isn't left ticking with no task.
                let timing = app.cache.timer.as_ref().is_some_and(|t| t.task_id == Some(id));
                app.run(|db| db.delete_task(id));
                if timing {
                    app.open_stop_timer();
                }
            }
            Act::Schedule(id) => {
                if let Some(t) = app.cache.tasks.iter().find(|t| t.id == id) {
                    app.overlay = Overlay::Schedule(ScheduleState::new(t));
                }
            }
            Act::Select(i) => app.selected = Some(i),
            Act::StartTimer(id) => app.start_timer(id),
            Act::StopTimer => app.open_stop_timer(),
        }
    }
}

fn small_button(ui: &mut Ui, text: &str, color: Color32) -> bool {
    ui.add(eframe::egui::Button::new(RichText::new(text).size(12.0).color(color)).small()).clicked()
}

/// Due text and colour shared by Today / Inbox rows and the Goals task list.
pub fn due_label(due: &str, today: NaiveDate) -> (String, Color32) {
    let Ok(d) = due.parse::<NaiveDate>() else { return (due.to_string(), theme::MUTED) };
    if d < today {
        (format!("overdue · {}", d.format("%b %-d")), theme::DANGER)
    } else if d == today {
        ("today".into(), theme::TEAL)
    } else if d == today + Duration::days(1) {
        ("tomorrow".into(), theme::MUTED)
    } else {
        (d.format("%b %-d").to_string(), theme::MUTED)
    }
}
