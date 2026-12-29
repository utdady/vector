//! Pure helpers for the task timer: elapsed time, labels, and the minutes saved on stop.

use chrono::NaiveDateTime;

/// Whole seconds from `started` to `now` (never negative, e.g. after a clock change).
pub fn elapsed_secs(started: NaiveDateTime, now: NaiveDateTime) -> i64 {
    (now - started).num_seconds().max(0)
}

/// Milliseconds until the elapsed clock next changes, so a running timer repaints once a second.
pub fn ms_to_next_tick(started: NaiveDateTime, now: NaiveDateTime) -> u64 {
    let ms = (now - started).num_milliseconds().max(0) as u64;
    1000 - ms % 1000
}

/// `m:ss`, or `h:mm:ss` from one hour.
pub fn clock(secs: i64) -> String {
    let secs = secs.max(0);
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `1h 25m`, `25m` or `<1m`.
pub fn duration_label(secs: i64) -> String {
    let secs = secs.max(0);
    let (h, m) = (secs / 3600, secs % 3600 / 60);
    match (h, m) {
        (0, 0) => "<1m".into(),
        (0, m) => format!("{m}m"),
        (h, m) => format!("{h}h {m:02}m"),
    }
}

/// Minutes offered when stopping: elapsed time rounded to the nearest minute, at least 1, at most 24h.
pub fn default_minutes(secs: i64) -> i64 {
    ((secs.max(0) + 30) / 60).clamp(1, 1440)
}

/// Seconds left on a target timer (0 when overdue).
pub fn remaining_secs(elapsed: i64, target: i64) -> i64 {
    (target - elapsed).max(0)
}

/// A whole number of minutes between 1 and 24 hours.
pub fn parse_minutes(text: &str) -> Result<i64, String> {
    match text.trim().parse::<i64>() {
        Ok(m) if (1..=1440).contains(&m) => Ok(m),
        _ => Err("Enter a whole number of minutes (1 to 1440)".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f").unwrap()
    }

    #[test]
    fn elapsed_and_ticks() {
        let start = at("2026-12-03T10:00:00");
        assert_eq!(elapsed_secs(start, at("2026-12-03T10:01:05.400")), 65);
        assert_eq!(elapsed_secs(start, at("2026-12-03T09:59:00")), 0); // clock moved back
        assert_eq!(ms_to_next_tick(start, at("2026-12-03T10:00:03.250")), 750);
        assert_eq!(ms_to_next_tick(start, at("2026-12-03T10:00:03")), 1000);
    }

    #[test]
    fn labels() {
        assert_eq!(clock(5), "0:05");
        assert_eq!(clock(754), "12:34");
        assert_eq!(clock(3723), "1:02:03");
        assert_eq!(duration_label(20), "<1m");
        assert_eq!(duration_label(25 * 60), "25m");
        assert_eq!(duration_label(85 * 60), "1h 25m");
        assert_eq!(duration_label(3600), "1h 00m");
    }

    #[test]
    fn minutes_to_save() {
        assert_eq!(default_minutes(10), 1);
        assert_eq!(default_minutes(89), 1);
        assert_eq!(default_minutes(90), 2);
        assert_eq!(default_minutes(25 * 60), 25);
        assert_eq!(default_minutes(3 * 24 * 3600), 1440);
        assert_eq!(clock(-5), "0:00");
        assert_eq!(duration_label(-5), "<1m");
        assert_eq!(parse_minutes(" 25 "), Ok(25));
        assert!(parse_minutes("0").is_err());
        assert!(parse_minutes("1441").is_err());
        assert!(parse_minutes("abc").is_err());
    }

    #[test]
    fn remaining_clamps() {
        assert_eq!(remaining_secs(0, 1500), 1500);
        assert_eq!(remaining_secs(1500, 1500), 0);
        assert_eq!(remaining_secs(1600, 1500), 0);
    }
}
