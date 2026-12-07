//! Quick-add syntax: `Write report !high #career @friday`.
//! Recognised tokens are removed from the title; anything unrecognised (e.g. `@soon`) stays in it.

use std::ops::Range;

use chrono::{Datelike, Duration, NaiveDate, Weekday};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Priority,
    Tag,
    Date,
}

#[derive(Debug, PartialEq)]
pub struct Token {
    /// Byte range in the input, for syntax coloring.
    pub range: Range<usize>,
    pub kind: Kind,
}

#[derive(Debug, Default, PartialEq)]
pub struct Parsed {
    pub title: String,
    pub priority: Option<&'static str>,
    pub tags: Vec<String>,
    pub due: Option<NaiveDate>,
    pub tokens: Vec<Token>,
}

pub fn parse(input: &str, today: NaiveDate) -> Parsed {
    let mut out = Parsed::default();
    let mut title: Vec<&str> = Vec::new();
    let mut offset = 0;
    for word in input.split_inclusive(char::is_whitespace) {
        let start = offset;
        offset += word.len();
        let w = word.trim_end();
        let range = start..start + w.len();
        match classify(w, today) {
            Some(Item::Priority(p)) => {
                out.priority = Some(p);
                out.tokens.push(Token { range, kind: Kind::Priority });
            }
            Some(Item::Tag(t)) => {
                if !out.tags.contains(&t) {
                    out.tags.push(t);
                }
                out.tokens.push(Token { range, kind: Kind::Tag });
            }
            Some(Item::Date(d)) => {
                out.due = Some(d);
                out.tokens.push(Token { range, kind: Kind::Date });
            }
            None if !w.is_empty() => title.push(w),
            None => {}
        }
    }
    out.title = title.join(" ");
    out
}

enum Item {
    Priority(&'static str),
    Tag(String),
    Date(NaiveDate),
}

fn classify(w: &str, today: NaiveDate) -> Option<Item> {
    if let Some(p) = w.strip_prefix('!') {
        return match p.to_lowercase().as_str() {
            "high" => Some(Item::Priority("high")),
            "medium" => Some(Item::Priority("medium")),
            "low" => Some(Item::Priority("low")),
            _ => None,
        };
    }
    if let Some(t) = w.strip_prefix('#') {
        let ok = !t.is_empty() && t.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_');
        return ok.then(|| Item::Tag(t.to_lowercase()));
    }
    w.strip_prefix('@').and_then(|d| parse_date(d, today)).map(Item::Date)
}

pub fn parse_date(s: &str, today: NaiveDate) -> Option<NaiveDate> {
    let s = s.to_lowercase();
    match s.as_str() {
        "today" => return Some(today),
        "tomorrow" => return Some(today + Duration::days(1)),
        // Same meaning as the Schedule dialog's "Next week" chip: the coming Monday.
        "nextweek" | "next-week" | "next week" => return parse_date("monday", today),
        _ => {}
    }
    if let Ok(d) = s.parse::<NaiveDate>() {
        return Some(d);
    }
    if let Some((m, d)) = s.split_once('-') {
        if let (Ok(m), Ok(d)) = (m.parse::<u32>(), d.parse::<u32>()) {
            // This year, or next year if the date already passed.
            let this = NaiveDate::from_ymd_opt(today.year(), m, d)?;
            return if this < today { NaiveDate::from_ymd_opt(today.year() + 1, m, d) } else { Some(this) };
        }
    }
    let wd = match s.as_str() {
        "mon" | "monday" => Weekday::Mon,
        "tue" | "tues" | "tuesday" => Weekday::Tue,
        "wed" | "wednesday" => Weekday::Wed,
        "thu" | "thur" | "thurs" | "thursday" => Weekday::Thu,
        "fri" | "friday" => Weekday::Fri,
        "sat" | "saturday" => Weekday::Sat,
        "sun" | "sunday" => Weekday::Sun,
        _ => return None,
    };
    // Next such day, never today.
    let ahead = (wd.num_days_from_monday() + 7 - today.weekday().num_days_from_monday() - 1) % 7 + 1;
    Some(today + Duration::days(ahead as i64))
}

/// Replaces any `@date` tokens in `text` with `@token`, or strips them when `token` is `None`.
/// Priority and tag tokens are left alone.
pub fn set_due_token(text: &mut String, today: NaiveDate, token: Option<&str>) {
    let parsed = parse(text, today);
    let mut ranges: Vec<_> = parsed.tokens.iter().filter(|t| t.kind == Kind::Date).map(|t| t.range.clone()).collect();
    ranges.sort_by_key(|r| std::cmp::Reverse(r.start));
    for r in ranges {
        text.replace_range(r, "");
    }
    *text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some(tok) = token {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push('@');
        text.push_str(tok);
    }
}

/// Picks the goal a task belongs to: the first tag that equals a goal's category or starts a goal title.
pub fn resolve_goal(tags: &[String], goals: &[(i64, &str, &str)]) -> Option<i64> {
    tags.iter().find_map(|t| {
        goals
            .iter()
            .find(|(_, title, cat)| cat.to_lowercase() == *t || title.to_lowercase().starts_with(t.as_str()))
            .map(|g| g.0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }
    // 2026-12-02 is a Wednesday.
    const TODAY: &str = "2026-12-02";

    #[test]
    fn parses_all_token_kinds() {
        let p = parse("Write report !high #Career @tomorrow now", d(TODAY));
        assert_eq!(p.title, "Write report now");
        assert_eq!(p.priority, Some("high"));
        assert_eq!(p.tags, ["career"]);
        assert_eq!(p.due, Some(d("2026-12-03")));
        let kinds: Vec<_> = p.tokens.iter().map(|t| t.kind).collect();
        assert_eq!(kinds, [Kind::Priority, Kind::Tag, Kind::Date]);
        assert_eq!(&"Write report !high #Career @tomorrow now"[p.tokens[1].range.clone()], "#Career");
    }

    #[test]
    fn unrecognised_tokens_stay_in_title() {
        let p = parse("Email @soon !urgent # x", d(TODAY));
        assert_eq!(p.title, "Email @soon !urgent # x");
        assert!(p.tokens.is_empty() && p.priority.is_none() && p.due.is_none());
    }

    #[test]
    fn date_forms() {
        let t = d(TODAY);
        assert_eq!(parse_date("today", t), Some(t));
        assert_eq!(parse_date("2027-01-15", t), Some(d("2027-01-15")));
        assert_eq!(parse_date("12-25", t), Some(d("2026-12-25")));
        assert_eq!(parse_date("01-05", t), Some(d("2027-01-05"))); // already passed this year
        assert_eq!(parse_date("02-30", t), None);
        assert_eq!(parse_date("fri", t), Some(d("2026-12-04")));
        assert_eq!(parse_date("Wednesday", t), Some(d("2026-12-09"))); // never today
        assert_eq!(parse_date("monday", t), Some(d("2026-12-07")));
        assert_eq!(parse_date("nextweek", t), Some(d("2026-12-07")));
        assert_eq!(parse_date("next week", t), Some(d("2026-12-07")));
        assert_eq!(parse_date("nope", t), None);
    }

    #[test]
    fn set_due_token_replaces_only_the_date() {
        let t = d(TODAY);
        let mut text = "Write report !high #Career @tomorrow".to_string();
        set_due_token(&mut text, t, Some("nextweek"));
        let p = parse(&text, t);
        assert_eq!(p.title, "Write report");
        assert_eq!(p.priority, Some("high"));
        assert_eq!(p.tags, ["career"]);
        assert_eq!(p.due, Some(d("2026-12-07")));
        set_due_token(&mut text, t, None);
        assert_eq!(parse(&text, t).due, None);
    }

    #[test]
    fn last_priority_wins_and_tags_dedupe() {
        let p = parse("x !low !high #a #A", d(TODAY));
        assert_eq!(p.priority, Some("high"));
        assert_eq!(p.tags, ["a"]);
    }

    #[test]
    fn resolves_goal_by_category_or_title_prefix() {
        let goals = [(1, "Land a Data Science role", "Career"), (2, "Score 320+ on the GRE", "Education")];
        assert_eq!(resolve_goal(&["career".into()], &goals), Some(1));
        assert_eq!(resolve_goal(&["gre".into()], &goals), None); // prefix only, not substring
        assert_eq!(resolve_goal(&["score".into()], &goals), Some(2));
        assert_eq!(resolve_goal(&["misc".into(), "education".into()], &goals), Some(2));
        assert_eq!(resolve_goal(&[], &goals), None);
    }
}
