//! Task rows shared by Today and Inbox: checkbox, title, pills, and hover actions.
//! Drawing only records intended changes as `Act`s; `apply` runs them after the frame's UI.

use chrono::{Duration, NaiveDate};
use eframe::egui::{vec2, Color32, RichText, Ui};

use crate::app::{App, Cache};
use crate::models::Task;
use crate::theme;
use crate::ui::dialogs::ScheduleState;
use crate::ui::overlay::Overlay;

/// Matches `theme::task_row` height; used to skip off-screen rows without laying them out.
pub const ROW_HEIGHT: f32 = 44.0;

/// What to do with a row whose top edge is at `y` inside a scroll area showing `clip`.
#[derive(Debug, PartialEq, Eq)]
pub enum Cull {
    /// Build the row.
    Draw,
    /// Reserve one row of height without building it.
    SkipOne,
    /// Everything from here down is below the fold: reserve the remaining height and stop.
    SkipRest,
}

/// Decide how to treat one row. `keep` forces a build (the selected row that needs
/// `scroll_to_me`); `keep_ahead` says such a row exists further down, so we must not stop early.
pub fn cull(y: f32, clip: eframe::egui::Rect, keep: bool, keep_ahead: bool) -> Cull {
    if keep {
        return Cull::Draw;
    }
    if y > clip.max.y {
        return if keep_ahead { Cull::SkipOne } else { Cull::SkipRest };
    }
    if y + ROW_HEIGHT < clip.min.y {
        return Cull::SkipOne;
    }
    Cull::Draw
}

pub enum Act {
    Toggle(i64, bool),
    Delete(i64),
    Schedule(i64),
    Details(i64),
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
        // A selected row that must scroll into view is always built (so `scroll_to_me` runs),
        // even when it is below the fold; rows between the viewport and it stay cheap.
        let keep = is_sel && opts.scroll;
        let keep_ahead = opts.scroll && !opts.overlay_open && opts.selected.is_some_and(|s| s > i);
        match cull(y, clip, keep, keep_ahead) {
            Cull::SkipRest => {
                let rem = n - i;
                let h = rem as f32 * ROW_HEIGHT + rem.saturating_sub(1) as f32 * 2.0;
                ui.allocate_exact_size(vec2(w, h), eframe::egui::Sense::hover());
                break;
            }
            Cull::SkipOne => {
                ui.allocate_exact_size(vec2(w, ROW_HEIGHT), eframe::egui::Sense::hover());
                continue;
            }
            Cull::Draw => {}
        }

        let id = ui.id().with(("task", t.id));
        let hov_id = id.with("hover");
        // Hover state from the previous frame decides whether row actions are shown.
        // Compact My Day is ~380px: action buttons stay hidden there; Space / D / T / S / Enter still work.
        let hovered_before = ui.data(|d| d.get_temp::<bool>(hov_id)).unwrap_or(false);
        let show_actions = !opts.focus_mode && !opts.overlay_open && (hovered_before || is_sel);
        let was_done = t.done_at.is_some();
        let mut done = was_done;
        let timing = cache.timer.as_ref().is_some_and(|a| a.task_id == Some(t.id));
        let area =
            t.goal_id.and_then(|gid| cache.goals.iter().find(|g| g.goal.id == gid)).map(|g| g.goal.category.as_str());

        let resp = theme::task_row(ui, id, &t.title, &mut done, is_sel, |ui| {
            // Right to left: area at the edge, then priority / due, then hover/selection actions.
            if let Some(a) = area {
                ui.label(RichText::new(a).size(12.0).color(theme::MUTED));
            }
            if t.priority == "high" {
                theme::pill(ui, "high", theme::AMBER);
            }
            if timing {
                theme::pill(ui, "timing", theme::TEAL);
            }
            if t.via_agent() {
                let agent = t.source_agent_id.and_then(|id| cache.agents.iter().find(|a| a.id == id));
                let (label, truncated) = match agent {
                    Some(a) => crate::agent_pill(&a.display_name),
                    None => ("via agent".to_string(), false),
                };
                let color = agent.map(|a| theme::color_from_hex(&a.color)).unwrap_or(theme::TEXT_2);
                let pill = theme::pill(ui, &label, color);
                if truncated {
                    if let Some(a) = agent {
                        pill.on_hover_text(format!("via {}", a.display_name));
                    }
                }
            }
            if t.has_notes() {
                ui.label(RichText::new("notes").size(12.0).color(theme::MUTED));
            }
            if t.step_total > 0 {
                ui.label(RichText::new(format!("{}/{}", t.step_done, t.step_total)).size(12.0).color(theme::MUTED));
            }
            if t.remind_at.is_some() && t.done_at.is_none() {
                theme::pill(ui, "reminder", theme::TEAL);
            }
            if !opts.focus_mode {
                for tag in t.tags.split_whitespace().take(2) {
                    ui.label(RichText::new(tag).size(12.0).color(theme::MUTED));
                }
                let extra = t.tags.split_whitespace().count().saturating_sub(2);
                if extra > 0 {
                    ui.label(RichText::new(format!("+{extra}")).size(12.0).color(theme::MUTED));
                }
            }
            if let Some(due) = &t.due_date {
                let (text, color) = due_label(due, t.due_time.as_deref(), cache.today);
                ui.label(RichText::new(text).size(12.0).color(color));
            }
            if show_actions {
                ui.add_space(4.0);
                ui.spacing_mut().item_spacing.x = 4.0;
                if small_button(ui, "Delete", theme::DANGER) {
                    acts.push(Act::Delete(t.id));
                }
                if small_button(ui, "Details", theme::TEXT_2) {
                    acts.push(Act::Details(t.id));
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
            }
        });
        // Compute outside data_mut: rect_contains_pointer reads egui::Memory, which would deadlock under the write lock.
        let hovered = ui.rect_contains_pointer(resp.rect);
        ui.data_mut(|d| d.insert_temp(hov_id, hovered));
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
            Act::Delete(id) => app.delete_task_with_undo(id),
            Act::Schedule(id) => {
                if let Some(t) = app.cache.tasks.iter().find(|t| t.id == id) {
                    app.overlay = Overlay::Schedule(ScheduleState::new(t));
                }
            }
            Act::Details(id) => {
                if let Some(st) = crate::ui::details::DetailsState::open(app, id) {
                    app.overlay = Overlay::Details(st);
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
pub fn due_label(due: &str, due_time: Option<&str>, today: NaiveDate) -> (String, Color32) {
    let Ok(d) = due.parse::<NaiveDate>() else { return (due.to_string(), theme::MUTED) };
    let time = due_time.map(|t| format!(" {t}")).unwrap_or_default();
    if d < today {
        (format!("overdue {}{time}", d.format("%b %-d")), theme::DANGER)
    } else if d == today {
        (format!("today{time}"), theme::TEAL)
    } else if d == today + Duration::days(1) {
        (format!("tomorrow{time}"), theme::MUTED)
    } else {
        (format!("{}{time}", d.format("%b %-d")), theme::MUTED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, Rect};

    fn clip() -> Rect {
        Rect::from_min_max(pos2(0.0, 100.0), pos2(400.0, 600.0))
    }

    #[test]
    fn rows_inside_the_viewport_are_drawn() {
        assert_eq!(cull(300.0, clip(), false, false), Cull::Draw);
        assert_eq!(cull(600.0, clip(), false, false), Cull::Draw); // top edge exactly at the bottom
    }

    #[test]
    fn rows_below_the_fold_stop_the_loop_unless_a_selected_row_is_ahead() {
        assert_eq!(cull(700.0, clip(), false, false), Cull::SkipRest);
        assert_eq!(cull(700.0, clip(), false, true), Cull::SkipOne);
    }

    #[test]
    fn selected_row_below_the_fold_is_still_built_to_scroll_to_it() {
        assert_eq!(cull(5000.0, clip(), true, false), Cull::Draw);
    }

    #[test]
    fn rows_above_the_viewport_are_skipped_one_at_a_time_unless_kept() {
        assert_eq!(cull(0.0, clip(), false, false), Cull::SkipOne);
        assert_eq!(cull(0.0, clip(), true, false), Cull::Draw);
        assert_eq!(cull(0.0, clip(), false, true), Cull::SkipOne);
    }

    #[test]
    fn rows_render_without_memory_lock_deadlock() {
        let db = crate::db::Db::open_in_memory().unwrap();
        db.add_task(&crate::models::NewTask {
            title: "Ship clean rows".into(),
            due_date: Some("2026-12-27".into()),
            priority: "high".into(),
            ..Default::default()
        })
        .unwrap();
        let app = App::new(db, None);
        let tasks: Vec<&Task> = app.cache.tasks.iter().collect();
        let ctx = eframe::egui::Context::default();
        let mut acts = Vec::new();
        let _ = ctx.run(eframe::egui::RawInput::default(), |ctx| {
            eframe::egui::CentralPanel::default().show(ctx, |ui| {
                rows(
                    ui,
                    &app.cache,
                    &tasks,
                    RowsOpts { selected: None, scroll: false, focus_mode: false, overlay_open: false },
                    &mut acts,
                );
            });
        });
    }
}
