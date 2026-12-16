//! Opt-in check for a newer GitHub release (Stage 1: notice only, no self-update).

use chrono::{DateTime, Local, Utc};
use serde::Deserialize;

use crate::db::Db;

/// `app_settings` key: `"1"` when the user allows quiet launch checks.
pub const KEY_ENABLED: &str = "update_check_enabled";
/// `app_settings` key: RFC3339 timestamp of the last quiet (or successful) check.
pub const KEY_LAST_CHECK: &str = "last_update_check";

const CHECK_INTERVAL_SECS: i64 = 24 * 60 * 60;
const RELEASES_URL: &str = "https://api.github.com/repos/utdady/vector/releases?per_page=10";
const USER_AGENT: &str = concat!("vector/", env!("CARGO_PKG_VERSION"));

/// One non-draft release that is newer than the running build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Available {
    pub version: String,
    pub html_url: String,
}

/// Subset of the GitHub Releases API JSON used by [`pick_newer_release`].
#[derive(Debug, Clone, Deserialize)]
pub struct GhRelease {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub html_url: String,
}

/// UI state for Settings / About (filled by a background thread).
#[derive(Debug, Clone, Default)]
pub enum CheckState {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(Available),
    /// Only set for a manual check; quiet failures stay Idle.
    Error(String),
}

/// Parse `1.2.3` / `v1.2.3` (optional pre-release / build suffix ignored for ordering).
pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim();
    let s = s.strip_prefix('v').or_else(|| s.strip_prefix('V')).unwrap_or(s);
    let core = s.split_once('-').map(|(c, _)| c).unwrap_or(s);
    let core = core.split_once('+').map(|(c, _)| c).unwrap_or(core);
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Among non-draft releases, pick the highest semver strictly greater than `current`.
pub fn pick_newer_release(current: &str, releases: &[GhRelease]) -> Option<Available> {
    let cur = parse_version(current)?;
    let mut best: Option<((u64, u64, u64), &GhRelease)> = None;
    for r in releases {
        if r.draft {
            continue;
        }
        let Some(v) = parse_version(&r.tag_name) else { continue };
        if v <= cur {
            continue;
        }
        match best {
            Some((bv, _)) if v <= bv => {}
            _ => best = Some((v, r)),
        }
    }
    best.map(|(v, r)| Available {
        version: format!("{}.{}.{}", v.0, v.1, v.2),
        html_url: if r.html_url.is_empty() {
            format!("https://github.com/utdady/vector/releases/tag/{}", r.tag_name)
        } else {
            r.html_url.clone()
        },
    })
}

/// Fetch recent releases and return a newer one than `current`, if any.
pub fn check_for_update(current: &str) -> Result<Option<Available>, String> {
    let releases = fetch_releases()?;
    Ok(pick_newer_release(current, &releases))
}

fn fetch_releases() -> Result<Vec<GhRelease>, String> {
    let body = ureq::get(RELEASES_URL)
        .set("User-Agent", USER_AGENT)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("update check failed: {e}"))?
        .into_string()
        .map_err(|e| format!("update check failed: {e}"))?;
    serde_json::from_str(&body).map_err(|e| format!("update check failed: bad release list ({e})"))
}

pub fn load_enabled(db: &Db) -> bool {
    matches!(db.app_setting(KEY_ENABLED).ok().flatten().as_deref(), Some("1") | Some("true"))
}

pub fn save_enabled(db: &Db, on: bool) -> rusqlite::Result<()> {
    db.set_app_setting(KEY_ENABLED, if on { "1" } else { "0" })
}

pub fn load_last_check(db: &Db) -> Option<DateTime<Utc>> {
    let raw = db.app_setting(KEY_LAST_CHECK).ok().flatten()?;
    DateTime::parse_from_rfc3339(&raw).ok().map(|dt| dt.with_timezone(&Utc))
}

pub fn save_last_check_now(db: &Db) -> rusqlite::Result<()> {
    let stamp = Utc::now().to_rfc3339();
    db.set_app_setting(KEY_LAST_CHECK, &stamp)
}

/// Whether a quiet launch check is due (enabled and last check older than 24h / missing).
pub fn quiet_check_due(db: &Db) -> bool {
    if !load_enabled(db) {
        return false;
    }
    match load_last_check(db) {
        None => true,
        Some(last) => {
            let age = Utc::now().signed_duration_since(last);
            age.num_seconds() >= CHECK_INTERVAL_SECS
        }
    }
}

/// Human stamp for Settings (local time).
pub fn format_last_check_local(db: &Db) -> Option<String> {
    load_last_check(db).map(|utc| {
        let local: DateTime<Local> = utc.with_timezone(&Local);
        local.format("%Y-%m-%d %H:%M").to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(tag: &str, draft: bool, url: &str) -> GhRelease {
        GhRelease { tag_name: tag.into(), draft, html_url: url.into() }
    }

    #[test]
    fn parse_version_accepts_v_prefix_and_rejects_junk() {
        assert_eq!(parse_version("0.1.18"), Some((0, 1, 18)));
        assert_eq!(parse_version("v0.1.18"), Some((0, 1, 18)));
        assert_eq!(parse_version("V1.2.3-beta.1"), Some((1, 2, 3)));
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("not-a-version"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn pick_skips_drafts_and_malformed_tags() {
        let list = [
            rel("v0.1.20", true, "https://example/draft"),
            rel("nightly", false, "https://example/bad"),
            rel("v0.1.19", false, "https://example/19"),
        ];
        let a = pick_newer_release("0.1.18", &list).unwrap();
        assert_eq!(a.version, "0.1.19");
        assert_eq!(a.html_url, "https://example/19");
    }

    #[test]
    fn pick_takes_highest_above_current_including_prerelease_tags() {
        let list = [
            rel("v0.1.17", false, "https://example/17"),
            rel("v0.1.19", false, "https://example/19"),
            rel("v0.2.0", false, "https://example/2"),
            rel("v0.1.20", false, "https://example/20"),
        ];
        let a = pick_newer_release("0.1.18", &list).unwrap();
        assert_eq!(a.version, "0.2.0");
        assert_eq!(a.html_url, "https://example/2");
    }

    #[test]
    fn pick_same_or_older_returns_none() {
        let list = [rel("v0.1.18", false, "https://example/18"), rel("v0.1.17", false, "https://example/17")];
        assert!(pick_newer_release("0.1.18", &list).is_none());
        assert!(pick_newer_release("0.1.19", &list).is_none());
    }

    #[test]
    fn pick_empty_or_unparseable_current() {
        assert!(pick_newer_release("0.1.18", &[]).is_none());
        assert!(pick_newer_release("nope", &[rel("v0.1.19", false, "u")]).is_none());
    }

    #[test]
    fn enabled_round_trip_defaults_off() {
        let db = Db::open_in_memory().unwrap();
        assert!(!load_enabled(&db));
        assert!(!quiet_check_due(&db));
        save_enabled(&db, true).unwrap();
        assert!(load_enabled(&db));
        assert!(quiet_check_due(&db));
        save_last_check_now(&db).unwrap();
        assert!(!quiet_check_due(&db));
        save_enabled(&db, false).unwrap();
        assert!(!quiet_check_due(&db));
    }
}
