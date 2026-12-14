//! Pure notification planner: `plan(state, now) -> Vec<Notification>`.
//! Delivery (in-app banner, OS toast) lives elsewhere.

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    DueTask,
    OverdueTask,
    HabitAtRisk,
    MorningBriefing,
    EveningReview,
    TimerRunning,
    Reminder,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::DueTask => "due_task",
            Kind::OverdueTask => "overdue_task",
            Kind::HabitAtRisk => "habit_at_risk",
            Kind::MorningBriefing => "morning_briefing",
            Kind::EveningReview => "evening_review",
            Kind::TimerRunning => "timer_running",
            Kind::Reminder => "reminder",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "due_task" => Some(Kind::DueTask),
            "overdue_task" => Some(Kind::OverdueTask),
            "habit_at_risk" => Some(Kind::HabitAtRisk),
            "morning_briefing" => Some(Kind::MorningBriefing),
            "evening_review" => Some(Kind::EveningReview),
            "timer_running" => Some(Kind::TimerRunning),
            "reminder" => Some(Kind::Reminder),
            _ => None,
        }
    }

    pub fn all() -> &'static [Kind] {
        &[
            Kind::DueTask,
            Kind::OverdueTask,
            Kind::HabitAtRisk,
            Kind::MorningBriefing,
            Kind::EveningReview,
            Kind::TimerRunning,
            Kind::Reminder,
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub kind: Kind,
    pub subject_id: Option<i64>,
    pub title: String,
    pub body: String,
    pub score: i32,
    /// Occurrence key for reminder claims (`remind_at` string).
    pub ref_key: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub quiet_start: Option<NaiveTime>,
    pub quiet_end: Option<NaiveTime>,
    pub daily_cap: u32,
    pub enabled: EnabledMap,
    pub sound_enabled: bool,
    /// Default focus length when starting a timer (minutes).
    pub default_timer_mins: u32,
    /// Default minutes before due for a new timed task; `None` = never auto-remind.
    pub default_remind_offset_min: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct EnabledMap {
    pub due_task: bool,
    pub overdue_task: bool,
    pub habit_at_risk: bool,
    pub morning_briefing: bool,
    pub evening_review: bool,
    pub timer_running: bool,
    pub reminder: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            quiet_start: NaiveTime::from_hms_opt(22, 0, 0),
            quiet_end: NaiveTime::from_hms_opt(7, 0, 0),
            daily_cap: 3,
            enabled: EnabledMap {
                due_task: true,
                overdue_task: true,
                habit_at_risk: true,
                morning_briefing: true,
                evening_review: true,
                timer_running: true,
                reminder: true,
            },
            sound_enabled: true,
            default_timer_mins: 25,
            default_remind_offset_min: Some(0),
        }
    }
}

impl Settings {
    pub fn enabled(&self, kind: Kind) -> bool {
        match kind {
            Kind::DueTask => self.enabled.due_task,
            Kind::OverdueTask => self.enabled.overdue_task,
            Kind::HabitAtRisk => self.enabled.habit_at_risk,
            Kind::MorningBriefing => self.enabled.morning_briefing,
            Kind::EveningReview => self.enabled.evening_review,
            Kind::TimerRunning => self.enabled.timer_running,
            Kind::Reminder => self.enabled.reminder,
        }
    }

    pub fn set_enabled(&mut self, kind: Kind, on: bool) {
        match kind {
            Kind::DueTask => self.enabled.due_task = on,
            Kind::OverdueTask => self.enabled.overdue_task = on,
            Kind::HabitAtRisk => self.enabled.habit_at_risk = on,
            Kind::MorningBriefing => self.enabled.morning_briefing = on,
            Kind::EveningReview => self.enabled.evening_review = on,
            Kind::TimerRunning => self.enabled.timer_running = on,
            Kind::Reminder => self.enabled.reminder = on,
        }
    }

    pub fn to_enabled_json(&self) -> String {
        serde_json::to_string(&self.enabled).unwrap_or_else(|_| "{}".into())
    }

    pub fn from_row(
        quiet_start: Option<String>,
        quiet_end: Option<String>,
        daily_cap: i64,
        enabled_json: &str,
        sound_enabled: bool,
        default_timer_mins: i64,
    ) -> Settings {
        let enabled = serde_json::from_str::<EnabledMap>(enabled_json).unwrap_or_default();
        Settings {
            quiet_start: quiet_start.as_deref().and_then(parse_hm),
            quiet_end: quiet_end.as_deref().and_then(parse_hm),
            daily_cap: daily_cap.clamp(0, 20) as u32,
            enabled,
            sound_enabled,
            default_timer_mins: default_timer_mins.clamp(1, 240) as u32,
            default_remind_offset_min: Some(0),
        }
    }
}

impl Serialize for EnabledMap {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = serializer.serialize_map(Some(7))?;
        m.serialize_entry("due_task", &self.due_task)?;
        m.serialize_entry("overdue_task", &self.overdue_task)?;
        m.serialize_entry("habit_at_risk", &self.habit_at_risk)?;
        m.serialize_entry("morning_briefing", &self.morning_briefing)?;
        m.serialize_entry("evening_review", &self.evening_review)?;
        m.serialize_entry("timer_running", &self.timer_running)?;
        m.serialize_entry("reminder", &self.reminder)?;
        m.end()
    }
}

impl<'de> Deserialize<'de> for EnabledMap {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default = "true_fn")]
            due_task: bool,
            #[serde(default = "true_fn")]
            overdue_task: bool,
            #[serde(default = "true_fn")]
            habit_at_risk: bool,
            #[serde(default = "true_fn")]
            morning_briefing: bool,
            #[serde(default = "true_fn")]
            evening_review: bool,
            #[serde(default = "true_fn")]
            timer_running: bool,
            #[serde(default = "true_fn")]
            reminder: bool,
        }
        fn true_fn() -> bool {
            true
        }
        let r = Raw::deserialize(deserializer)?;
        Ok(EnabledMap {
            due_task: r.due_task,
            overdue_task: r.overdue_task,
            habit_at_risk: r.habit_at_risk,
            morning_briefing: r.morning_briefing,
            evening_review: r.evening_review,
            timer_running: r.timer_running,
            reminder: r.reminder,
        })
    }
}

fn parse_hm(s: &str) -> Option<NaiveTime> {
    let s = s.trim();
    NaiveTime::parse_from_str(s, "%H:%M").ok().or_else(|| NaiveTime::parse_from_str(s, "%H:%M:%S").ok())
}

#[derive(Clone, Debug)]
pub struct TaskSnap {
    pub id: i64,
    pub title: String,
    pub due_date: Option<NaiveDate>,
    pub done: bool,
    pub priority: String,
    pub snooze_until: Option<NaiveDateTime>,
    pub remind_at: Option<NaiveDateTime>,
    /// Carried for callers that build reminder copy without a second DB round-trip.
    #[allow(dead_code)]
    pub due_time: Option<NaiveTime>,
    #[allow(dead_code)]
    pub step_done: i64,
    #[allow(dead_code)]
    pub step_total: i64,
}

#[derive(Clone, Debug)]
pub struct HabitSnap {
    pub id: i64,
    pub name: String,
    pub target_per_week: i64,
    pub week_count: i64,
    pub logged_today: bool,
}

#[derive(Clone, Debug)]
pub struct PlanInput {
    pub tasks: Vec<TaskSnap>,
    pub habits: Vec<HabitSnap>,
    pub effort_logged: bool,
    pub timer_running_since: Option<NaiveDateTime>,
    /// Kinds already shown/acted on today (for de-dupe / budget).
    pub shown_today: Vec<(Kind, Option<i64>)>,
    /// Claimed reminder refs `(task_id, remind_at)` for a pure planner (see [`plan_reminders`]).
    #[allow(dead_code)]
    pub claimed_reminders: Vec<(i64, String)>,
    pub focus_session_active: bool,
    pub window_focused: bool,
}

/// True when `t` falls inside the quiet window (supports overnight ranges).
pub fn in_quiet_hours(t: NaiveTime, start: Option<NaiveTime>, end: Option<NaiveTime>) -> bool {
    match (start, end) {
        (Some(s), Some(e)) if s <= e => t >= s && t < e,
        (Some(s), Some(e)) => t >= s || t < e, // overnight
        _ => false,
    }
}

/// Rank and budget candidates for `now`.
pub fn plan(input: &PlanInput, now: NaiveDateTime, settings: &Settings) -> Vec<Notification> {
    if input.focus_session_active || input.window_focused {
        return Vec::new();
    }
    if in_quiet_hours(now.time(), settings.quiet_start, settings.quiet_end) {
        return Vec::new();
    }
    let today = now.date();
    let mut out = Vec::new();

    if settings.enabled(Kind::DueTask) || settings.enabled(Kind::OverdueTask) {
        for t in &input.tasks {
            if t.done {
                continue;
            }
            let Some(due) = t.due_date else { continue };
            if t.snooze_until.is_some_and(|u| u > now) {
                continue;
            }
            let has_reminder_today = t.remind_at.is_some_and(|r| r.date() == today);
            if due == today
                && settings.enabled(Kind::DueTask)
                && !has_reminder_today
                && !already(&input.shown_today, Kind::DueTask, Some(t.id))
            {
                let score = priority_score(&t.priority) + 10;
                out.push(Notification {
                    kind: Kind::DueTask,
                    subject_id: Some(t.id),
                    title: "Due today".into(),
                    body: t.title.clone(),
                    ref_key: None,
                    score,
                });
            } else if due < today
                && settings.enabled(Kind::OverdueTask)
                && !already(&input.shown_today, Kind::OverdueTask, Some(t.id))
            {
                let days = (today - due).num_days() as i32;
                out.push(Notification {
                    kind: Kind::OverdueTask,
                    subject_id: Some(t.id),
                    title: format!("Overdue · {days}d"),
                    body: t.title.clone(),
                    ref_key: None,
                    score: priority_score(&t.priority) + 20 + days.min(10),
                });
            }
        }
    }

    if settings.enabled(Kind::HabitAtRisk) {
        let remaining_days = days_left_in_week(today);
        for h in &input.habits {
            if h.logged_today {
                continue;
            }
            let need = (h.target_per_week - h.week_count).max(0);
            if need > 0 && need >= remaining_days && !already(&input.shown_today, Kind::HabitAtRisk, Some(h.id)) {
                out.push(Notification {
                    kind: Kind::HabitAtRisk,
                    subject_id: Some(h.id),
                    title: "Habit at risk".into(),
                    body: format!("{} · need {need} more, {remaining_days} day(s) left", h.name),
                    ref_key: None,
                    score: 25 + need as i32,
                });
            }
        }
    }

    if settings.enabled(Kind::MorningBriefing)
        && now.hour() < 11
        && !already(&input.shown_today, Kind::MorningBriefing, None)
    {
        let due_n = input.tasks.iter().filter(|t| !t.done && t.due_date == Some(today)).count();
        let overdue_n = input.tasks.iter().filter(|t| !t.done && t.due_date.is_some_and(|d| d < today)).count();
        if due_n + overdue_n > 0 {
            out.push(Notification {
                kind: Kind::MorningBriefing,
                subject_id: None,
                title: "Morning briefing".into(),
                body: format!("{due_n} due today, {overdue_n} overdue"),
                ref_key: None,
                score: 15,
            });
        }
    }

    if settings.enabled(Kind::EveningReview)
        && now.hour() >= 18
        && !already(&input.shown_today, Kind::EveningReview, None)
    {
        let open_today = input.tasks.iter().filter(|t| !t.done && t.due_date == Some(today)).count();
        let habits_left = input.habits.iter().filter(|h| !h.logged_today).count();
        if open_today > 0 || habits_left > 0 || !input.effort_logged {
            let mut parts = Vec::new();
            if open_today > 0 {
                parts.push(format!("{open_today} open today"));
            }
            if habits_left > 0 {
                parts.push(format!("{habits_left} habits unlogged"));
            }
            if !input.effort_logged {
                parts.push("effort not logged".into());
            }
            out.push(Notification {
                kind: Kind::EveningReview,
                subject_id: None,
                title: "Evening review".into(),
                body: parts.join(" · "),
                ref_key: None,
                score: 12,
            });
        }
    }

    if settings.enabled(Kind::TimerRunning) {
        if let Some(started) = input.timer_running_since {
            let hours = (now - started).num_hours();
            if hours >= 3 && !already(&input.shown_today, Kind::TimerRunning, None) {
                out.push(Notification {
                    kind: Kind::TimerRunning,
                    subject_id: None,
                    title: "Timer still running".into(),
                    body: format!("{hours}h — save or discard?"),
                    ref_key: None,
                    score: 30,
                });
            }
        }
    }

    out.sort_by_key(|b| std::cmp::Reverse(b.score));
    let cap = settings.daily_cap as usize;
    let already_n = input.shown_today.len();
    let room = cap.saturating_sub(already_n);
    out.truncate(room);
    out
}

fn already(shown: &[(Kind, Option<i64>)], kind: Kind, subject: Option<i64>) -> bool {
    shown.iter().any(|(k, s)| *k == kind && *s == subject)
}

fn priority_score(p: &str) -> i32 {
    match p {
        "high" => 8,
        "low" => 2,
        _ => 5,
    }
}

fn days_left_in_week(today: NaiveDate) -> i64 {
    // Mon=0 … Sun=6; days remaining including today through Sunday.
    let from_mon = today.weekday().num_days_from_monday() as i64;
    7 - from_mon
}

/// Next wall-clock time the planner should wake (quiet-hours end, morning, evening, or +1h).
pub fn next_wake(now: NaiveDateTime, settings: &Settings) -> NaiveDateTime {
    let mut candidates = Vec::new();
    if let (Some(qs), Some(qe)) = (settings.quiet_start, settings.quiet_end) {
        if in_quiet_hours(now.time(), Some(qs), Some(qe)) {
            let mut day = now.date();
            if qs > qe && now.time() >= qs {
                day += Duration::days(1);
            }
            candidates.push(day.and_time(qe));
        }
    }
    let morning = now.date().and_time(NaiveTime::from_hms_opt(8, 0, 0).unwrap());
    let evening = now.date().and_time(NaiveTime::from_hms_opt(18, 30, 0).unwrap());
    if morning > now {
        candidates.push(morning);
    } else {
        candidates.push(morning + Duration::days(1));
    }
    if evening > now {
        candidates.push(evening);
    } else {
        candidates.push(evening + Duration::days(1));
    }
    candidates.push(now + Duration::hours(1));
    candidates.into_iter().min().unwrap_or(now + Duration::hours(1))
}

fn defer_past_quiet(when: NaiveDateTime, settings: &Settings) -> NaiveDateTime {
    let (Some(qs), Some(qe)) = (settings.quiet_start, settings.quiet_end) else {
        return when;
    };
    if !in_quiet_hours(when.time(), Some(qs), Some(qe)) {
        return when;
    }
    let mut day = when.date();
    if qs > qe && when.time() >= qs {
        day += Duration::days(1);
    }
    day.and_time(qe)
}

/// Like [`next_wake`], but also considers upcoming reminder instants (deferred past quiet hours).
pub fn next_wake_with(now: NaiveDateTime, settings: &Settings, reminders: &[NaiveDateTime]) -> NaiveDateTime {
    let mut c = vec![next_wake(now, settings)];
    if let Some(r) = reminders.iter().filter(|r| **r > now).min() {
        c.push(defer_past_quiet(*r, settings));
    }
    c.into_iter().min().unwrap_or(now + Duration::hours(1)).max(now + Duration::minutes(1))
}

#[derive(Clone, Debug)]
pub struct DueReminder {
    pub id: i64,
    pub remind_at: String,
    pub title: String,
    pub due_time: Option<String>,
    pub step_done: i64,
    pub step_total: i64,
}

/// Build reminder toasts for due `remind_at` values. Bypasses the daily cap.
/// Multiple items collapse to one summary when more than 3 (quiet-hours / sleep backlog).
pub fn plan_reminders(
    due: &[DueReminder],
    now: NaiveDateTime,
    settings: &Settings,
    claimed: &[(i64, String)],
) -> Vec<Notification> {
    if !settings.enabled(Kind::Reminder) {
        return Vec::new();
    }
    if in_quiet_hours(now.time(), settings.quiet_start, settings.quiet_end) {
        return Vec::new();
    }
    let mut pending: Vec<(DueReminder, i64)> = Vec::new();
    for r in due {
        if claimed.iter().any(|(cid, ref_key)| *cid == r.id && ref_key == &r.remind_at) {
            continue;
        }
        let Ok(at) = NaiveDateTime::parse_from_str(&r.remind_at, "%Y-%m-%dT%H:%M:%S") else {
            continue;
        };
        let age_min = (now - at).num_minutes();
        if age_min > 24 * 60 {
            continue;
        }
        pending.push((r.clone(), age_min));
    }
    if pending.is_empty() {
        return Vec::new();
    }
    if pending.len() > 3 {
        let n = pending.len();
        return vec![Notification {
            kind: Kind::Reminder,
            subject_id: None,
            title: "Reminders".into(),
            body: format!("{n} reminders while you were away"),
            ref_key: None,
            score: 40,
        }];
    }
    pending
        .into_iter()
        .map(|(r, age_min)| {
            let mut body = r.title;
            if let Some(t) = r.due_time {
                body = format!("{body} · due {t}");
            }
            if r.step_total > 0 {
                body = format!("{body} · {}/{} steps", r.step_done, r.step_total);
            }
            let (title, body) = if age_min >= 5 {
                let was = NaiveDateTime::parse_from_str(&r.remind_at, "%Y-%m-%dT%H:%M:%S")
                    .map(|d| d.format("%H:%M").to_string())
                    .unwrap_or_default();
                ("Missed reminder".into(), format!("{body} · was {was}"))
            } else {
                ("Reminder".into(), body)
            };
            Notification {
                kind: Kind::Reminder,
                subject_id: Some(r.id),
                title,
                body,
                ref_key: Some(r.remind_at),
                score: 50,
            }
        })
        .collect()
}

/// Reminders older than 24h should be claimed silently as expired.
pub fn expired_reminders(due: &[DueReminder], now: NaiveDateTime) -> Vec<(i64, &str)> {
    due.iter()
        .filter_map(|r| {
            let at = NaiveDateTime::parse_from_str(&r.remind_at, "%Y-%m-%dT%H:%M:%S").ok()?;
            ((now - at).num_minutes() > 24 * 60).then_some((r.id, r.remind_at.as_str()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap()
    }

    fn empty_input() -> PlanInput {
        PlanInput {
            tasks: vec![],
            habits: vec![],
            effort_logged: true,
            timer_running_since: None,
            shown_today: vec![],
            claimed_reminders: vec![],
            focus_session_active: false,
            window_focused: false,
        }
    }

    #[test]
    fn due_and_overdue_rank_above_cap() {
        let mut input = empty_input();
        input.tasks = vec![
            TaskSnap {
                id: 1,
                title: "Pay rent".into(),
                due_date: Some(NaiveDate::from_ymd_opt(2026, 3, 1).unwrap()),
                done: false,
                priority: "high".into(),
                snooze_until: None,
                due_time: None,
                remind_at: None,
                step_done: 0,
                step_total: 0,
            },
            TaskSnap {
                id: 2,
                title: "Ship".into(),
                due_date: Some(NaiveDate::from_ymd_opt(2026, 3, 5).unwrap()),
                done: false,
                priority: "medium".into(),
                snooze_until: None,
                due_time: None,
                remind_at: None,
                step_done: 0,
                step_total: 0,
            },
        ];
        let settings = Settings { daily_cap: 1, ..Settings::default() };
        let got = plan(&input, dt("2026-03-05 10:00"), &settings);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].kind, Kind::OverdueTask);
        assert_eq!(got[0].subject_id, Some(1));
    }

    #[test]
    fn habit_at_risk_when_days_tight() {
        // Wednesday: 5 days left including today (Wed–Sun)
        let mut input = empty_input();
        input.habits =
            vec![HabitSnap { id: 9, name: "Run".into(), target_per_week: 5, week_count: 1, logged_today: false }];
        let settings = Settings::default();
        // Friday: 3 days left (Fri–Sun); need 4 more → at risk.
        let got = plan(&input, dt("2026-03-06 12:00"), &settings);
        assert!(got.iter().any(|n| n.kind == Kind::HabitAtRisk && n.subject_id == Some(9)));
    }

    #[test]
    fn quiet_hours_suppress() {
        let mut input = empty_input();
        input.tasks = vec![TaskSnap {
            id: 1,
            title: "X".into(),
            due_date: Some(NaiveDate::from_ymd_opt(2026, 3, 5).unwrap()),
            done: false,
            priority: "high".into(),
            snooze_until: None,
            due_time: None,
            remind_at: None,
            step_done: 0,
            step_total: 0,
        }];
        let settings = Settings::default(); // 22:00–07:00
        assert!(plan(&input, dt("2026-03-05 23:00"), &settings).is_empty());
    }

    #[test]
    fn snooze_suppresses_due() {
        let mut input = empty_input();
        input.tasks = vec![TaskSnap {
            id: 1,
            title: "X".into(),
            due_date: Some(NaiveDate::from_ymd_opt(2026, 3, 5).unwrap()),
            done: false,
            priority: "high".into(),
            due_time: None,
            remind_at: None,
            step_done: 0,
            step_total: 0,
            snooze_until: Some(dt("2026-03-05 12:00")),
        }];
        let mut settings = Settings::default();
        settings.enabled.morning_briefing = false;
        settings.enabled.evening_review = false;
        assert!(plan(&input, dt("2026-03-05 10:00"), &settings).is_empty());
        let after = plan(&input, dt("2026-03-05 12:01"), &settings);
        assert!(after.iter().any(|n| n.kind == Kind::DueTask && n.subject_id == Some(1)));
    }

    #[test]
    fn snoozed_due_renotifies_after_shown_cleared() {
        // Production path: snooze clears today's shown row; after snooze_until the task can fire again.
        let mut input = empty_input();
        input.tasks = vec![TaskSnap {
            id: 1,
            title: "X".into(),
            due_date: Some(NaiveDate::from_ymd_opt(2026, 3, 5).unwrap()),
            done: false,
            priority: "high".into(),
            due_time: None,
            remind_at: None,
            step_done: 0,
            step_total: 0,
            snooze_until: Some(dt("2026-03-05 11:00")),
        }];
        let mut settings = Settings::default();
        settings.enabled.morning_briefing = false;
        settings.enabled.evening_review = false;
        // Still snoozed — blocked even with empty shown.
        assert!(plan(&input, dt("2026-03-05 10:30"), &settings).is_empty());
        // After expiry with no shown row (cleared on snooze) — fires.
        input.tasks[0].snooze_until = Some(dt("2026-03-05 11:00"));
        let after = plan(&input, dt("2026-03-05 11:01"), &settings);
        assert!(after.iter().any(|n| n.kind == Kind::DueTask && n.subject_id == Some(1)));
        // A lingering shown row would still block (cap/de-dupe); clear_shown is required.
        input.shown_today = vec![(Kind::DueTask, Some(1))];
        assert!(plan(&input, dt("2026-03-05 11:01"), &settings).is_empty());
    }

    #[test]
    fn done_and_snooze_actions_do_not_fill_shown_today_for_cap() {
        // Cap uses shown_today.len(); only action=shown rows should be present in that vec.
        let mut input = empty_input();
        input.tasks = vec![
            TaskSnap {
                id: 1,
                title: "A".into(),
                due_date: Some(NaiveDate::from_ymd_opt(2026, 3, 5).unwrap()),
                done: false,
                priority: "high".into(),
                snooze_until: None,
                due_time: None,
                remind_at: None,
                step_done: 0,
                step_total: 0,
            },
            TaskSnap {
                id: 2,
                title: "B".into(),
                due_date: Some(NaiveDate::from_ymd_opt(2026, 3, 5).unwrap()),
                done: false,
                priority: "high".into(),
                snooze_until: None,
                due_time: None,
                remind_at: None,
                step_done: 0,
                step_total: 0,
            },
        ];
        // One real shown; Done/Snooze must not appear in shown_today (db filters them).
        input.shown_today = vec![(Kind::DueTask, Some(99))];
        let settings = Settings { daily_cap: 1, ..Settings::default() };
        let got = plan(&input, dt("2026-03-05 10:00"), &settings);
        assert!(got.is_empty(), "cap 1 with one shown leaves no room");
    }

    #[test]
    fn focus_suppresses() {
        let mut input = empty_input();
        input.focus_session_active = true;
        input.tasks = vec![TaskSnap {
            id: 1,
            title: "X".into(),
            due_date: Some(NaiveDate::from_ymd_opt(2026, 3, 5).unwrap()),
            done: false,
            priority: "high".into(),
            snooze_until: None,
            due_time: None,
            remind_at: None,
            step_done: 0,
            step_total: 0,
        }];
        assert!(plan(&input, dt("2026-03-05 10:00"), &Settings::default()).is_empty());
    }

    #[test]
    fn overnight_quiet_window() {
        let s = NaiveTime::from_hms_opt(22, 0, 0).unwrap();
        let e = NaiveTime::from_hms_opt(7, 0, 0).unwrap();
        assert!(in_quiet_hours(NaiveTime::from_hms_opt(23, 0, 0).unwrap(), Some(s), Some(e)));
        assert!(in_quiet_hours(NaiveTime::from_hms_opt(6, 0, 0).unwrap(), Some(s), Some(e)));
        assert!(!in_quiet_hours(NaiveTime::from_hms_opt(8, 0, 0).unwrap(), Some(s), Some(e)));
    }

    #[test]
    fn reminder_summary_skips_already_claimed() {
        let due: Vec<DueReminder> = (1..=4)
            .map(|i| DueReminder {
                id: i,
                remind_at: format!("2026-03-05T08:0{i}:00"),
                title: format!("T{i}"),
                due_time: None,
                step_done: 0,
                step_total: 0,
            })
            .collect();
        let now = dt("2026-03-05 10:00");
        let settings = Settings::default();
        let first = plan_reminders(&due, now, &settings, &[]);
        assert_eq!(first.len(), 1);
        assert!(first[0].body.contains("4 reminders while you were away"));

        let claimed: Vec<(i64, String)> = due.iter().map(|r| (r.id, r.remind_at.clone())).collect();
        let again = plan_reminders(&due, now, &settings, &claimed);
        assert!(again.is_empty(), "claimed backlog must not re-summary: {again:?}");
    }

    #[test]
    fn next_wake_with_fires_before_hourly_fallback() {
        let now = dt("2026-03-05 10:00");
        let settings = Settings::default();
        let hourly = next_wake(now, &settings);
        let soon = dt("2026-03-05 10:15");
        let wake = next_wake_with(now, &settings, &[soon]);
        assert_eq!(wake, soon);
        assert!(wake < hourly);
    }
}
