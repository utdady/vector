//! Small modal dialogs: schedule a task, create a goal, add/rename/delete an area.
//! Each returns `Some(state)` while it should stay open and `None` once it has finished.

use chrono::NaiveDate;
use eframe::egui::{self, Key, RichText, TextEdit};

use crate::app::{App, Screen};
use crate::models::{ActiveTimer, Task};
use crate::quickadd;
use crate::template::MAX_PLAN_DAYS;
use crate::ui::overlay::{footer_hints, modal, modal_label, modal_offset};
use crate::{theme, timer};

// ---------- Schedule ----------

pub struct ScheduleState {
    task_id: i64,
    title: String,
    current: Option<String>,
    text: String,
    focus: bool,
    msg: Option<String>,
}

impl ScheduleState {
    pub fn new(t: &Task) -> Self {
        ScheduleState {
            task_id: t.id,
            title: t.title.clone(),
            current: t.due_date.clone(),
            text: String::new(),
            focus: true,
            msg: None,
        }
    }
}

pub fn schedule(app: &mut App, ctx: &egui::Context, mut st: ScheduleState) -> Option<ScheduleState> {
    let today = app.cache.today;
    let mut save: Option<Option<NaiveDate>> = None;
    modal("schedule", modal_offset(app)).show(ctx, |ui| {
        ui.set_min_width(468.0);
        modal_label(ui, "Schedule");
        ui.label(RichText::new(&st.title).size(15.0).color(theme::TEXT));
        let now = st.current.as_deref().map_or("No date yet".to_string(), |d| format!("Currently {d}"));
        ui.label(RichText::new(now).size(12.0).color(theme::MUTED));
        ui.add_space(8.0);
        let input = ui.add(
            TextEdit::singleline(&mut st.text)
                .hint_text("today, tomorrow, fri, 12-25 or 2026-12-25")
                .desired_width(f32::INFINITY),
        );
        if st.focus {
            input.request_focus();
            st.focus = false;
        }
        if input.changed() {
            st.msg = None;
        }
        let typed = st.text.trim();
        let parsed = if typed.is_empty() { None } else { quickadd::parse_date(typed, today) };
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if ui.button("Today").clicked() {
                save = Some(Some(today));
            }
            if ui.button("Tomorrow").clicked() {
                save = Some(quickadd::parse_date("tomorrow", today));
            }
            if ui.button("Next week").clicked() {
                save = Some(quickadd::parse_date("nextweek", today));
            }
            if ui.button("No date").clicked() {
                save = Some(None);
            }
            if let Some(d) = parsed {
                ui.add_space(6.0);
                theme::pill(ui, &d.format("%a %b %-d").to_string(), theme::TEAL);
            }
        });
        if let Some(msg) = &st.msg {
            ui.label(RichText::new(msg).size(12.0).color(theme::DANGER));
        }
        footer_hints(ui, &[("Enter", "schedule"), ("Esc", "cancel")]);
        if input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            match parsed {
                Some(d) => save = Some(Some(d)),
                None => {
                    st.msg = Some("Try today, tomorrow, fri, 12-25 or 2026-12-25".into());
                    input.request_focus();
                }
            }
        }
    });
    if let Some(due) = save {
        let id = st.task_id;
        app.run(|db| db.set_task_due(id, due));
        return None;
    }
    Some(st)
}

// ---------- New goal ----------

pub struct NewGoalState {
    title: String,
    area: String,
    /// True while typing a custom area name (chips hide the free-text field otherwise).
    custom_area: bool,
    days: String,
    focus: bool,
    msg: Option<String>,
}

impl NewGoalState {
    pub fn new(default_area: &str) -> Self {
        NewGoalState {
            title: String::new(),
            area: default_area.to_string(),
            custom_area: default_area.is_empty(),
            days: "90".into(),
            focus: true,
            msg: None,
        }
    }

    /// True once a title has been typed (the other fields have defaults).
    pub fn has_input(&self) -> bool {
        !self.title.trim().is_empty()
    }

    pub fn clear_input(&mut self) {
        self.title.clear();
        self.msg = None;
        self.focus = true;
    }
}

/// Trimmed `(title, area, plan_days)` or the message to show.
fn validate_goal(title: &str, area: &str, days: &str, existing: &[&str]) -> Result<(String, String, i64), String> {
    let (title, area) = (title.trim(), area.trim());
    if title.is_empty() {
        return Err("Give the goal a title".into());
    }
    if existing.iter().any(|t| t.eq_ignore_ascii_case(title)) {
        return Err("A goal with that title already exists".into());
    }
    if area.is_empty() {
        return Err("Pick or type an area".into());
    }
    match days.trim().parse::<i64>() {
        Ok(d) if (1..=MAX_PLAN_DAYS).contains(&d) => Ok((title.to_string(), area.to_string(), d)),
        _ => Err(format!("Plan length must be a whole number of days (1 to {MAX_PLAN_DAYS})")),
    }
}

pub fn new_goal(app: &mut App, ctx: &egui::Context, mut st: NewGoalState) -> Option<NewGoalState> {
    let titles: Vec<&str> = app.cache.goals.iter().map(|g| g.goal.title.as_str()).collect();
    let areas = app.cache.areas.clone();
    let mut create: Option<(String, String, i64)> = None;
    modal("new_goal", modal_offset(app)).show(ctx, |ui| {
        ui.set_min_width(468.0);
        modal_label(ui, "New goal");
        let title = ui.add(
            TextEdit::singleline(&mut st.title).hint_text("What do you want to achieve?").desired_width(f32::INFINITY),
        );
        if st.focus {
            title.request_focus();
            st.focus = false;
        }
        ui.add_space(6.0);
        let mut enter = title.lost_focus();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Plan").size(12.0).color(theme::TEXT_2));
            let r = ui.add(TextEdit::singleline(&mut st.days).desired_width(50.0));
            enter |= r.lost_focus();
            ui.label(RichText::new("days").size(12.0).color(theme::TEXT_2));
        });
        ui.add_space(4.0);
        ui.label(RichText::new("Area").size(12.0).color(theme::TEXT_2));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
            for a in &areas {
                let on = !st.custom_area && st.area.eq_ignore_ascii_case(a);
                if ui.selectable_label(on, a).clicked() {
                    st.area = a.clone();
                    st.custom_area = false;
                }
            }
            if ui.selectable_label(st.custom_area || areas.is_empty(), "New area…").clicked() {
                st.custom_area = true;
                if areas.iter().any(|a| a.eq_ignore_ascii_case(&st.area)) {
                    st.area.clear();
                }
            }
        });
        if st.custom_area || areas.is_empty() {
            let r = ui.add(TextEdit::singleline(&mut st.area).hint_text("e.g. Career").desired_width(f32::INFINITY));
            enter |= r.lost_focus();
        }
        if let Some(msg) = &st.msg {
            ui.label(RichText::new(msg).size(12.0).color(theme::DANGER));
        }
        footer_hints(ui, &[("Enter", "create"), ("Esc", "cancel")]);
        if enter && ui.input(|i| i.key_pressed(Key::Enter)) {
            match validate_goal(&st.title, &st.area, &st.days, &titles) {
                Ok(v) => create = Some(v),
                Err(m) => {
                    st.msg = Some(m);
                    st.focus = true; // same as quick-add: keep typing without a click
                }
            }
        }
    });
    let Some((title, area, days)) = create else { return Some(st) };
    app.run(|db| db.add_goal(&title, &area, days).map(|_| ()));
    // Open the new goal; it is the last one by id.
    if let Some(i) = app.cache.goals.iter().position(|g| g.goal.title == title) {
        app.goto(Screen::Goals);
        app.selected = Some(i);
        app.scroll_to_selected = true;
    }
    None
}

// ---------- Areas ----------

pub struct AreaState {
    /// The area being renamed or deleted; `None` when adding.
    old: Option<String>,
    name: String,
    in_use: usize,
    focus: bool,
    msg: Option<String>,
}

impl AreaState {
    pub fn add() -> Self {
        AreaState { old: None, name: String::new(), in_use: 0, focus: true, msg: None }
    }

    pub fn edit(name: &str, in_use: usize) -> Self {
        AreaState { old: Some(name.to_string()), name: name.to_string(), in_use, focus: true, msg: None }
    }
}

fn validate_area(name: &str, others: &[&str]) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the area a name".into());
    }
    if name.chars().count() > 24 {
        return Err("Keep it to 24 characters".into());
    }
    if others.iter().any(|o| o.eq_ignore_ascii_case(name)) {
        return Err("That area already exists".into());
    }
    Ok(name.to_string())
}

enum AreaAct {
    Save(String),
    Delete,
}

pub fn area(app: &mut App, ctx: &egui::Context, mut st: AreaState) -> Option<AreaState> {
    let others: Vec<&str> =
        app.cache.areas.iter().map(String::as_str).filter(|a| Some(*a) != st.old.as_deref()).collect();
    let mut act: Option<AreaAct> = None;
    modal("area", modal_offset(app)).show(ctx, |ui| {
        ui.set_min_width(368.0);
        modal_label(ui, if st.old.is_some() { "Edit area" } else { "New area" });
        let input = ui.add(TextEdit::singleline(&mut st.name).hint_text("e.g. Fitness").desired_width(f32::INFINITY));
        if st.focus {
            input.request_focus();
            st.focus = false;
        }
        if input.changed() {
            st.msg = None;
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if theme::primary_button(ui, if st.old.is_some() { "Save" } else { "Add area" }).clicked() {
                act = Some(AreaAct::Save(st.name.clone()));
            }
            if st.old.is_some() {
                let delete = egui::Button::new(RichText::new("Delete").color(theme::DANGER));
                if ui.add_enabled(st.in_use == 0, delete).clicked() {
                    act = Some(AreaAct::Delete);
                }
                if st.in_use > 0 {
                    let goals = if st.in_use == 1 { "goal uses" } else { "goals use" };
                    ui.label(
                        RichText::new(format!("{} {goals} this area. Move them first.", st.in_use))
                            .size(12.0)
                            .color(theme::MUTED),
                    );
                }
            }
        });
        if let Some(msg) = &st.msg {
            ui.label(RichText::new(msg).size(12.0).color(theme::DANGER));
        }
        footer_hints(ui, &[("Enter", "save"), ("Esc", "cancel")]);
        if input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            act = Some(AreaAct::Save(st.name.clone()));
        }
    });
    let Some(act) = act else { return Some(st) };
    match act {
        AreaAct::Save(name) => match validate_area(&name, &others) {
            Ok(name) => {
                let old = st.old.clone();
                match &old {
                    Some(o) => app.run(|db| db.rename_area(o, &name)),
                    None => app.run(|db| db.add_area(&name)),
                }
                if old.is_some() && app.area_filter == old {
                    app.area_filter = Some(name);
                }
                None
            }
            Err(m) => {
                st.msg = Some(m);
                st.focus = true;
                Some(st)
            }
        },
        AreaAct::Delete => {
            let Some(old) = st.old.clone() else { return Some(st) };
            app.run(|db| db.delete_area(&old).map(|_| ()));
            if app.area_filter.as_deref() == Some(old.as_str()) {
                app.area_filter = None;
            }
            None
        }
    }
}

// ---------- Stop timer ----------

pub struct StopTimerState {
    id: i64,
    title: String,
    elapsed: i64,
    minutes: String,
    focus: bool,
    msg: Option<String>,
}

impl StopTimerState {
    pub fn new(t: &ActiveTimer, elapsed_secs: i64) -> Self {
        StopTimerState {
            id: t.id,
            title: t.title.clone(),
            elapsed: elapsed_secs,
            minutes: timer::default_minutes(elapsed_secs).to_string(),
            focus: true,
            msg: None,
        }
    }
}

enum TimerAct {
    Save,
    Discard,
}

/// Esc or a click outside closes this dialog and leaves the timer running.
pub fn stop_timer(app: &mut App, ctx: &egui::Context, mut st: StopTimerState) -> Option<StopTimerState> {
    let mut act: Option<TimerAct> = None;
    modal("stop_timer", modal_offset(app)).show(ctx, |ui| {
        ui.set_min_width(408.0);
        modal_label(ui, "Stop timer");
        ui.label(RichText::new(&st.title).size(15.0).color(theme::TEXT));
        ui.label(RichText::new(format!("Timed {}", timer::clock(st.elapsed))).size(12.0).color(theme::MUTED));
        ui.add_space(8.0);
        let mut enter = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Log").size(12.0).color(theme::TEXT_2));
            let input = ui.add(TextEdit::singleline(&mut st.minutes).desired_width(60.0));
            if st.focus {
                input.request_focus();
                st.focus = false;
            }
            if input.changed() {
                st.msg = None;
            }
            enter = input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            ui.label(RichText::new("minutes").size(12.0).color(theme::TEXT_2));
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if theme::primary_button(ui, "Save").clicked() || enter {
                act = Some(TimerAct::Save);
            }
            if ui.add(egui::Button::new(RichText::new("Discard").color(theme::DANGER))).clicked() {
                act = Some(TimerAct::Discard);
            }
        });
        if let Some(msg) = &st.msg {
            ui.label(RichText::new(msg).size(12.0).color(theme::DANGER));
        }
        footer_hints(ui, &[("Enter", "save"), ("Esc", "keep timing")]);
    });
    let Some(act) = act else { return Some(st) };
    let id = st.id;
    match act {
        TimerAct::Save => match timer::parse_minutes(&st.minutes) {
            Ok(m) => {
                app.run(|db| db.finish_timer(id, m * 60));
                None
            }
            Err(msg) => {
                st.msg = Some(msg);
                st.focus = true;
                Some(st)
            }
        },
        TimerAct::Discard => {
            app.run(|db| db.discard_timer(id));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goal_validation_messages() {
        let existing = ["Learn Rust"];
        assert!(validate_goal(" ", "Career", "90", &existing).is_err());
        assert!(validate_goal("learn rust", "Career", "90", &existing).is_err());
        assert!(validate_goal("New", " ", "90", &existing).is_err());
        assert!(validate_goal("New", "Career", "0", &existing).is_err());
        assert!(validate_goal("New", "Career", "abc", &existing).is_err());
        assert_eq!(
            validate_goal(" New ", " Career ", " 45 ", &existing),
            Ok(("New".to_string(), "Career".to_string(), 45))
        );
    }

    #[test]
    fn area_validation() {
        assert_eq!(validate_area(" Fitness ", &["Career"]), Ok("Fitness".to_string()));
        assert!(validate_area("", &[]).is_err());
        assert!(validate_area("career", &["Career"]).is_err());
        assert!(validate_area(&"x".repeat(25), &[]).is_err());
    }
}
