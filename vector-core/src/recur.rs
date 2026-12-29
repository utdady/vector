//! Pure recurrence engine: rules and date occurrence generation.
//! Habits stay separate; this only drives recurring tasks.

use chrono::{Datelike, Days, NaiveDate, Weekday};
use serde::{Deserialize, Serialize};

/// How often a series fires.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Frequency {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

/// When a series stops producing dates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Ends {
    Never,
    OnDate { date: String },
    AfterN { n: u32 },
}

/// Missed-occurrence policy when generating a backlog.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MissedPolicy {
    /// Keep the latest past open instance plus today/future in the lead window.
    KeepLatest,
    /// Drop open overdue instances (record as missed) and only materialize from today.
    #[default]
    RollForward,
}

impl MissedPolicy {
    pub fn parse(s: &str) -> MissedPolicy {
        match s {
            "keep_latest" => MissedPolicy::KeepLatest,
            "roll_forward" => MissedPolicy::RollForward,
            _ => MissedPolicy::RollForward,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            MissedPolicy::KeepLatest => "keep_latest",
            MissedPolicy::RollForward => "roll_forward",
        }
    }
}

/// How a monthly rule picks its day.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MonthlyMode {
    /// Same day-of-month as the series start (clamped to month length).
    #[default]
    DayOfMonth,
    /// Nth weekday in the month. `n` is 1..=4, or -1 for last.
    NthWeekday { n: i8, weekday: u8 },
    /// Last calendar day of the month.
    LastDay,
}

/// When the next occurrence is scheduled relative to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    #[default]
    Calendar,
    AfterCompletion,
}

/// A recurrence rule stored as JSON on a series row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub frequency: Frequency,
    /// At least 1.
    pub interval: u32,
    /// For weekly: days of week (0 = Monday … 6 = Sunday). Empty means the start date's weekday.
    #[serde(default)]
    pub weekdays: Vec<u8>,
    pub ends: Ends,
    #[serde(default)]
    pub monthly: MonthlyMode,
    #[serde(default)]
    pub anchor: Anchor,
}

impl Rule {
    pub fn daily() -> Rule {
        Rule {
            frequency: Frequency::Daily,
            interval: 1,
            weekdays: Vec::new(),
            ends: Ends::Never,
            monthly: MonthlyMode::DayOfMonth,
            anchor: Anchor::Calendar,
        }
    }

    pub fn weekdays_mon_fri() -> Rule {
        Rule {
            frequency: Frequency::Weekly,
            interval: 1,
            weekdays: vec![0, 1, 2, 3, 4],
            ends: Ends::Never,
            monthly: MonthlyMode::DayOfMonth,
            anchor: Anchor::Calendar,
        }
    }

    pub fn weekly() -> Rule {
        Rule {
            frequency: Frequency::Weekly,
            interval: 1,
            weekdays: Vec::new(),
            ends: Ends::Never,
            monthly: MonthlyMode::DayOfMonth,
            anchor: Anchor::Calendar,
        }
    }

    pub fn monthly() -> Rule {
        Rule {
            frequency: Frequency::Monthly,
            interval: 1,
            weekdays: Vec::new(),
            ends: Ends::Never,
            monthly: MonthlyMode::DayOfMonth,
            anchor: Anchor::Calendar,
        }
    }
}

/// Default materialization horizon for a new series: only today (and overdue handling).
/// Set lead_days > 0 on a series to show instances N days early for planning.
pub fn default_lead_days(_rule: &Rule) -> i64 {
    0
}

/// Short frequency label for Upcoming / captions.
pub fn frequency_label(rule: &Rule) -> String {
    match rule.frequency {
        Frequency::Daily => "daily".into(),
        Frequency::Weekly if rule.weekdays.as_slice() == [0, 1, 2, 3, 4] => "weekdays".into(),
        Frequency::Weekly => "weekly".into(),
        Frequency::Monthly => "monthly".into(),
        Frequency::Yearly => "yearly".into(),
    }
}

/// Next occurrence strictly after `after` (typically today), within a long horizon.
pub fn next_after(rule: &Rule, start: NaiveDate, after: NaiveDate) -> Option<NaiveDate> {
    let from = after.checked_add_days(Days::new(1))?;
    let to = after.checked_add_days(Days::new(400))?;
    occurrences(rule, start, from, to).into_iter().next()
}

/// Dates in `[from, to]` (inclusive) that the rule produces, starting from `start`.
/// `start` is the series anchor (first possible occurrence); it need not lie in the window.
pub fn occurrences(rule: &Rule, start: NaiveDate, from: NaiveDate, to: NaiveDate) -> Vec<NaiveDate> {
    if rule.interval == 0 || from > to {
        return Vec::new();
    }
    let end_cap = match &rule.ends {
        Ends::Never => to,
        Ends::OnDate { date } => match NaiveDate::parse_from_str(date, "%Y-%m-%d") {
            Ok(d) => d.min(to),
            Err(_) => return Vec::new(),
        },
        Ends::AfterN { n } => {
            if *n == 0 {
                return Vec::new();
            }
            // Collect the first n from start, then filter the window.
            let all = generate_n(rule, start, *n);
            return all.into_iter().filter(|&d| d >= from && d <= to).collect();
        }
    };
    if start > end_cap {
        return Vec::new();
    }
    generate_until(rule, start, from, end_cap)
}

fn generate_n(rule: &Rule, start: NaiveDate, n: u32) -> Vec<NaiveDate> {
    let mut out = Vec::new();
    let mut cursor = start;
    // Hard cap so a bad rule cannot loop forever in tests/UI.
    for _ in 0..10_000 {
        if out.len() as u32 >= n {
            break;
        }
        if let Some(next) = next_on_or_after(rule, start, cursor) {
            if next < cursor && !out.is_empty() {
                break;
            }
            out.push(next);
            cursor = next.checked_add_days(Days::new(1)).unwrap_or(next);
        } else {
            break;
        }
    }
    out
}

fn generate_until(rule: &Rule, start: NaiveDate, from: NaiveDate, to: NaiveDate) -> Vec<NaiveDate> {
    let mut out = Vec::new();
    let mut cursor = start;
    for _ in 0..10_000 {
        let Some(next) = next_on_or_after(rule, start, cursor) else { break };
        if next > to {
            break;
        }
        if next >= from {
            out.push(next);
        }
        cursor = next.checked_add_days(Days::new(1)).unwrap_or(next);
        if cursor <= next {
            break;
        }
    }
    out
}

/// Next occurrence on or after `cursor`, anchored at `start`.
fn next_on_or_after(rule: &Rule, start: NaiveDate, cursor: NaiveDate) -> Option<NaiveDate> {
    match rule.frequency {
        Frequency::Daily => next_daily(rule.interval, start, cursor),
        Frequency::Weekly => next_weekly(rule, start, cursor),
        Frequency::Monthly => next_monthly(rule, start, cursor),
        Frequency::Yearly => next_yearly(rule.interval, start, cursor),
    }
}

fn next_daily(interval: u32, start: NaiveDate, cursor: NaiveDate) -> Option<NaiveDate> {
    if cursor <= start {
        return Some(start);
    }
    let days = (cursor - start).num_days();
    let step = interval as i64;
    let k = (days + step - 1) / step;
    start.checked_add_days(Days::new((k * step) as u64))
}

fn weekdays_set(rule: &Rule, start: NaiveDate) -> Vec<Weekday> {
    if rule.weekdays.is_empty() {
        return vec![start.weekday()];
    }
    rule.weekdays
        .iter()
        .filter_map(|&n| match n {
            0 => Some(Weekday::Mon),
            1 => Some(Weekday::Tue),
            2 => Some(Weekday::Wed),
            3 => Some(Weekday::Thu),
            4 => Some(Weekday::Fri),
            5 => Some(Weekday::Sat),
            6 => Some(Weekday::Sun),
            _ => None,
        })
        .collect()
}

fn next_weekly(rule: &Rule, start: NaiveDate, cursor: NaiveDate) -> Option<NaiveDate> {
    let days = weekdays_set(rule, start);
    if days.is_empty() {
        return None;
    }
    let interval = rule.interval.max(1) as i64;
    // Week of start: Monday-based weeks.
    let start_week = start - Days::new(start.weekday().num_days_from_monday() as u64);
    let mut d = cursor.max(start);
    for _ in 0..400 {
        let week_monday = d - Days::new(d.weekday().num_days_from_monday() as u64);
        let weeks = (week_monday - start_week).num_days() / 7;
        if weeks >= 0 && weeks % interval == 0 && days.contains(&d.weekday()) {
            return Some(d);
        }
        d = d.checked_add_days(Days::new(1))?;
    }
    None
}

fn clamp_day(year: i32, month: u32, day: u32) -> Option<NaiveDate> {
    let last = last_day_of_month(year, month)?;
    NaiveDate::from_ymd_opt(year, month, day.min(last))
}

fn last_day_of_month(year: i32, month: u32) -> Option<u32> {
    let first = NaiveDate::from_ymd_opt(year, month, 1)?;
    let next = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)?
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)?
    };
    Some((next - first).num_days() as u32)
}

fn next_monthly(rule: &Rule, start: NaiveDate, cursor: NaiveDate) -> Option<NaiveDate> {
    let interval = rule.interval.max(1);
    let start_idx = start.year() * 12 + start.month() as i32 - 1;
    for k in 0..2400 {
        if k % interval as i32 != 0 {
            continue;
        }
        let idx = start_idx + k;
        let y = idx / 12;
        let m = (idx % 12) as u32 + 1;
        let cand = match &rule.monthly {
            MonthlyMode::DayOfMonth => clamp_day(y, m, start.day())?,
            MonthlyMode::LastDay => {
                let last = last_day_of_month(y, m)?;
                NaiveDate::from_ymd_opt(y, m, last)?
            }
            MonthlyMode::NthWeekday { n, weekday } => nth_weekday_in_month(y, m, *n, *weekday)?,
        };
        if cand >= cursor {
            return Some(cand);
        }
    }
    None
}

fn weekday_from_u8(n: u8) -> Option<Weekday> {
    match n {
        0 => Some(Weekday::Mon),
        1 => Some(Weekday::Tue),
        2 => Some(Weekday::Wed),
        3 => Some(Weekday::Thu),
        4 => Some(Weekday::Fri),
        5 => Some(Weekday::Sat),
        6 => Some(Weekday::Sun),
        _ => None,
    }
}

/// `n` in 1..=4 picks the nth weekday; `n == -1` picks the last.
fn nth_weekday_in_month(year: i32, month: u32, n: i8, weekday: u8) -> Option<NaiveDate> {
    let target = weekday_from_u8(weekday)?;
    let last = last_day_of_month(year, month)?;
    if n == -1 {
        for day in (1..=last).rev() {
            let d = NaiveDate::from_ymd_opt(year, month, day)?;
            if d.weekday() == target {
                return Some(d);
            }
        }
        return None;
    }
    if !(1..=4).contains(&n) {
        return None;
    }
    let mut count = 0i8;
    for day in 1..=last {
        let d = NaiveDate::from_ymd_opt(year, month, day)?;
        if d.weekday() == target {
            count += 1;
            if count == n {
                return Some(d);
            }
        }
    }
    None
}

/// Next due date after completing an after-completion series on `completed_on`.
pub fn next_after_completion(rule: &Rule, completed_on: NaiveDate) -> Option<NaiveDate> {
    if rule.anchor != Anchor::AfterCompletion {
        return None;
    }
    let interval = rule.interval.max(1) as i64;
    match rule.frequency {
        Frequency::Daily => completed_on.checked_add_days(Days::new(interval as u64)),
        Frequency::Weekly => completed_on.checked_add_days(Days::new((interval * 7) as u64)),
        Frequency::Monthly => {
            let idx = completed_on.year() * 12 + completed_on.month() as i32 - 1 + interval as i32;
            let y = idx / 12;
            let m = (idx % 12) as u32 + 1;
            match &rule.monthly {
                MonthlyMode::DayOfMonth => clamp_day(y, m, completed_on.day()),
                MonthlyMode::LastDay => {
                    let last = last_day_of_month(y, m)?;
                    NaiveDate::from_ymd_opt(y, m, last)
                }
                MonthlyMode::NthWeekday { n, weekday } => nth_weekday_in_month(y, m, *n, *weekday),
            }
        }
        Frequency::Yearly => clamp_day(completed_on.year() + interval as i32, completed_on.month(), completed_on.day()),
    }
}

fn next_yearly(interval: u32, start: NaiveDate, cursor: NaiveDate) -> Option<NaiveDate> {
    let interval = interval.max(1) as i32;
    let (month, day) = (start.month(), start.day());
    for k in 0..400 {
        if k % interval != 0 {
            continue;
        }
        let cand = clamp_day(start.year() + k, month, day)?;
        if cand >= cursor {
            return Some(cand);
        }
    }
    None
}

/// Apply KeepLatest: from a sorted list of dates, drop past dates except the latest one before `today`.
/// Future dates (and today) are kept as-is.
pub fn apply_keep_latest(dates: &[NaiveDate], today: NaiveDate) -> Vec<NaiveDate> {
    let mut past: Vec<NaiveDate> = dates.iter().copied().filter(|&d| d < today).collect();
    let future: Vec<NaiveDate> = dates.iter().copied().filter(|&d| d >= today).collect();
    let mut out = Vec::new();
    if let Some(last) = past.pop() {
        out.push(last);
    }
    out.extend(future);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn default_lead_days_is_zero() {
        assert_eq!(default_lead_days(&Rule::daily()), 0);
        assert_eq!(default_lead_days(&Rule::weekly()), 0);
        assert_eq!(default_lead_days(&Rule::monthly()), 0);
    }

    #[test]
    fn next_after_skips_today() {
        let rule = Rule::daily();
        assert_eq!(next_after(&rule, d("2026-01-01"), d("2026-01-05")), Some(d("2026-01-06")));
    }

    #[test]
    fn daily_interval() {
        let rule = Rule {
            frequency: Frequency::Daily,
            interval: 2,
            weekdays: vec![],
            ends: Ends::Never,
            monthly: MonthlyMode::DayOfMonth,
            anchor: Anchor::Calendar,
        };
        let got = occurrences(&rule, d("2026-01-01"), d("2026-01-01"), d("2026-01-10"));
        assert_eq!(got, [d("2026-01-01"), d("2026-01-03"), d("2026-01-05"), d("2026-01-07"), d("2026-01-09")]);
    }

    #[test]
    fn weekdays_mon_fri() {
        let rule = Rule::weekdays_mon_fri();
        let got = occurrences(&rule, d("2026-01-05"), d("2026-01-05"), d("2026-01-11")); // Mon
        assert_eq!(got, [d("2026-01-05"), d("2026-01-06"), d("2026-01-07"), d("2026-01-08"), d("2026-01-09")]);
    }

    #[test]
    fn weekly_interval_same_weekday() {
        let mut rule = Rule::weekly();
        rule.interval = 2;
        // 2026-01-07 is Wednesday
        let got = occurrences(&rule, d("2026-01-07"), d("2026-01-01"), d("2026-02-04"));
        assert_eq!(got, [d("2026-01-07"), d("2026-01-21"), d("2026-02-04")]);
    }

    #[test]
    fn monthly_clamps_month_end() {
        let rule = Rule::monthly();
        // Jan 31 → Feb clamps to 28 in 2026 (non-leap)
        let got = occurrences(&rule, d("2026-01-31"), d("2026-01-31"), d("2026-03-31"));
        assert_eq!(got, [d("2026-01-31"), d("2026-02-28"), d("2026-03-31")]);
    }

    #[test]
    fn monthly_last_day() {
        let mut rule = Rule::monthly();
        rule.monthly = MonthlyMode::LastDay;
        let got = occurrences(&rule, d("2026-01-31"), d("2026-01-01"), d("2026-03-31"));
        assert_eq!(got, [d("2026-01-31"), d("2026-02-28"), d("2026-03-31")]);
    }

    #[test]
    fn monthly_nth_weekday() {
        let mut rule = Rule::monthly();
        // 2nd Tuesday
        rule.monthly = MonthlyMode::NthWeekday { n: 2, weekday: 1 };
        let got = occurrences(&rule, d("2026-01-13"), d("2026-01-01"), d("2026-03-31"));
        assert_eq!(got, [d("2026-01-13"), d("2026-02-10"), d("2026-03-10")]);
    }

    #[test]
    fn leap_year_feb_29() {
        let mut rule = Rule::daily();
        rule.frequency = Frequency::Yearly;
        let got = occurrences(&rule, d("2024-02-29"), d("2024-02-29"), d("2028-03-01"));
        assert_eq!(got, [d("2024-02-29"), d("2025-02-28"), d("2026-02-28"), d("2027-02-28"), d("2028-02-29")]);
    }

    #[test]
    fn ends_after_n() {
        let mut rule = Rule::daily();
        rule.ends = Ends::AfterN { n: 3 };
        let got = occurrences(&rule, d("2026-01-01"), d("2026-01-01"), d("2026-12-31"));
        assert_eq!(got, [d("2026-01-01"), d("2026-01-02"), d("2026-01-03")]);
    }

    #[test]
    fn ends_on_date() {
        let mut rule = Rule::daily();
        rule.ends = Ends::OnDate { date: "2026-01-03".into() };
        let got = occurrences(&rule, d("2026-01-01"), d("2026-01-01"), d("2026-01-10"));
        assert_eq!(got, [d("2026-01-01"), d("2026-01-02"), d("2026-01-03")]);
    }

    #[test]
    fn keep_latest_drops_old_past() {
        let dates = [d("2026-01-01"), d("2026-01-02"), d("2026-01-05"), d("2026-01-06")];
        let got = apply_keep_latest(&dates, d("2026-01-05"));
        assert_eq!(got, [d("2026-01-02"), d("2026-01-05"), d("2026-01-06")]);
    }

    #[test]
    fn after_completion_daily() {
        let mut rule = Rule::daily();
        rule.interval = 3;
        rule.anchor = Anchor::AfterCompletion;
        assert_eq!(next_after_completion(&rule, d("2026-01-10")), Some(d("2026-01-13")));
    }
}
