// Release builds are GUI apps (no console window); debug builds keep the console for logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod db;
mod models;
mod notify;
mod quickadd;
mod recur;
mod single_instance;
mod template;
mod theme;
mod timer;
mod toast;
mod ui;

use std::io::Write;
use std::path::Path;

use chrono::Local;
use eframe::egui;

use crate::db::Db;
use crate::notify::{HabitSnap, PlanInput, TaskSnap};

/// Soft cap for `crash.log` / `sessions.log` — over this size the file is cleared before the next append.
const CRASH_LOG_MAX_BYTES: u64 = 256 * 1024;

/// Append a line-oriented report. Never panics: all I/O errors are ignored. `path` is injectable for tests.
fn append_crash_report(path: &Path, body: &str) {
    let _ = (|| -> std::io::Result<()> {
        if let Ok(meta) = std::fs::metadata(path) {
            if meta.len() >= CRASH_LOG_MAX_BYTES {
                std::fs::write(path, b"")?;
            }
        }
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
        f.write_all(body.as_bytes())?;
        Ok(())
    })();
}

fn session_log_path() -> Option<std::path::PathBuf> {
    db::data_dir().ok().map(|d| d.join("sessions.log"))
}

pub(crate) fn log_session(kind: &str, extra: &str) {
    let stamp = Local::now().format("%Y-%m-%d %H:%M:%S");
    let body = format!("{stamp}\tversion={}\tkind={kind}\t{extra}\n", env!("CARGO_PKG_VERSION"));
    if let Some(path) = session_log_path() {
        append_crash_report(&path, &body);
    }
}

/// Write panics to `crash.log` in the data folder (and stderr). Runs even with `panic = "abort"`.
/// No backtrace: release builds use `strip = true`. Access violations never reach this hook.
/// Chains to the previous hook so debug runs keep the default message/backtrace.
fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let loc =
            info.location().map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column())).unwrap_or_else(|| "?".into());
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "unknown panic".into()
        };
        let thread = std::thread::current().name().unwrap_or("<unnamed>").to_string();
        let stamp = Local::now().format("%Y-%m-%d %H:%M:%S");
        let body = format!(
            "--- {stamp}\nversion={}\nthread={thread}\nlocation={loc}\nmessage={payload}\n",
            env!("CARGO_PKG_VERSION")
        );
        let _ = write!(std::io::stderr(), "{body}");
        if let Ok(dir) = db::data_dir() {
            append_crash_report(&dir.join("crash.log"), &body);
        }
        prev(info);
    }));
}

/// Log a clean `eframe::run_native` failure (e.g. display/GL lost across sleep) — no panic hook fires.
fn log_run_native_error(err: &eframe::Error) {
    let stamp = Local::now().format("%Y-%m-%d %H:%M:%S");
    let body = format!("--- {stamp}\nversion={}\nkind=run_native\nmessage={err}\n", env!("CARGO_PKG_VERSION"));
    let _ = write!(std::io::stderr(), "{body}");
    if let Ok(dir) = db::data_dir() {
        append_crash_report(&dir.join("crash.log"), &body);
    }
}

/// Opens the database. If that fails the app starts on a scratch in-memory database behind a
/// blocking screen (see `App::blocked`): nothing entered on it survives closing the app.
fn open_db() -> (Db, Option<String>) {
    match Db::open_default() {
        Ok(db) => (db, None),
        Err(e) => (
            Db::open_in_memory().expect("in-memory SQLite should always open"),
            Some(format!("Vector could not open its database: {e}.")),
        ),
    }
}

/// The Rising V mark, rendered by assets/make_icon.py (128x128 RGBA).
fn window_icon() -> egui::IconData {
    egui::IconData { rgba: include_bytes!("../assets/icon_128.rgba").to_vec(), width: 128, height: 128 }
}

/// Headless template import (`vector --import file.json`), used by bench/scale.ps1.
/// Honors `VECTOR_DATA_DIR` so it can seed a throwaway database.
fn import_file(db: &mut Db, path: &std::path::Path) -> Result<String, String> {
    let json = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let t = template::parse(&json)?;
    let p = template::import(db, &t)?;
    Ok(format!("imported: {} goals, {} tasks", p.goals, p.tasks))
}

fn main() -> eframe::Result {
    install_panic_hook();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--import") {
        let result = match args.get(i + 1) {
            None => Err("usage: vector --import <template.json>".to_string()),
            Some(path) => Db::open_default().and_then(|mut db| import_file(&mut db, std::path::Path::new(path))),
        };
        return match result {
            Ok(msg) => {
                println!("{msg}");
                Ok(())
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1)
            }
        };
    }
    if args.iter().any(|a| a == "--notify") {
        let _ = toast::ensure_identity();
        run_notify_once();
        return Ok(());
    }
    if args.iter().any(|a| a == "--notify-test") {
        let _ = toast::ensure_identity();
        run_notify_test();
        return Ok(());
    }
    if let Some(uri) = args.iter().find(|a| a.starts_with("vector://")) {
        // Body click is vector://open — fall through and start/focus the GUI.
        if toast::parse_uri(uri) != Some(toast::UriAction::Open) {
            run_uri(uri);
            return Ok(());
        }
    }
    let _ = toast::ensure_identity();
    if !single_instance::acquire() {
        log_session("skip", "reason=single_instance_contended");
        return Ok(());
    }
    // Instant may pause across Modern Standby; prefer wall-clock stamps in sessions.log for elapsed time.
    let started = std::time::Instant::now();
    log_session("start", "mode=gui");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Vector")
            .with_icon(window_icon())
            .with_inner_size([1180.0, 700.0])
            .with_min_inner_size(app::FULL_MIN)
            .with_decorations(!app::CUSTOM_CHROME), // Windows: custom 36px titlebar (see app.rs)
        ..Default::default()
    };
    match eframe::run_native(
        "Vector",
        options,
        Box::new(|cc| {
            theme::apply_theme(&cc.egui_ctx);
            let (db, warning) = open_db();
            let mut app = app::App::new(db, warning);
            app.pinned = cc.storage.is_some_and(|s| s.get_string(app::PINNED_KEY).as_deref() == Some("true"));
            // Focus mode is restored after the window exists so AlwaysOnTop and size apply.
            let want_focus = cc.storage.is_some_and(|s| s.get_string(app::FOCUS_KEY).as_deref() == Some("true"));
            if want_focus {
                app.set_focus_mode(&cc.egui_ctx, true);
            }
            Ok(Box::new(app))
        }),
    ) {
        Ok(()) => {
            log_session("exit", &format!("result=ok\tuptime_s={}", started.elapsed().as_secs()));
            Ok(())
        }
        Err(e) => {
            log_run_native_error(&e);
            log_session("exit", &format!("result=err\tuptime_s={}", started.elapsed().as_secs()));
            Err(e)
        }
    }
}

fn run_notify_once() {
    let now = Local::now().naive_local();
    // Schedule the next wake before any work so a later failure cannot kill the chain.
    // Daily fallback inside schedule_wake still covers a missed one-shot.
    let db = match Db::open_default() {
        Ok(db) => db,
        Err(_) => {
            let wake = notify::next_wake(now, &notify::Settings::default());
            let _ = toast::schedule_wake(wake);
            return;
        }
    };
    let settings = db.notification_settings().unwrap_or_default();
    let wake = notify::next_wake(now, &settings);
    let _ = toast::schedule_wake(wake);

    let today = now.date();
    let _ = db.generate_recurrences(today);
    let shown = db.notification_shown_today(today).unwrap_or_default();
    let input = plan_input_from_db(&db, today, shown, false, false);
    let notes = notify::plan(&input, now, &settings);
    let fire = now.format("%Y-%m-%dT%H:%M:%S").to_string();
    for n in &notes {
        let _ = toast::show(n);
        let _ = db.log_notification(n.kind, n.subject_id, &fire, "shown");
    }
}

/// Dev helper: one throwaway due-task toast in the real DB, skipping planner/cap/quiet hours.
/// Done deletes the row + its log + Action Center toast. Snooze applies a real 1h snooze (so
/// you can confirm it holds) and only removes the Action Center entry; the next `--notify-test`
/// clears leftover test rows/logs. Use Desktop/release exe so `vector://` hits the same database.
fn run_notify_test() {
    let Ok(db) = Db::open_default() else {
        eprintln!("--notify-test: could not open database");
        return;
    };
    cleanup_notify_test(&db);
    let today = Local::now().naive_local().date().to_string();
    let id = match db.add_task(&models::NewTask {
        title: toast::TOAST_TEST_TITLE.into(),
        due_date: Some(today),
        priority: "medium".into(),
        ..Default::default()
    }) {
        Ok(id) => id,
        Err(e) => {
            eprintln!("--notify-test: insert failed: {e}");
            return;
        }
    };
    let n = notify::Notification {
        kind: notify::Kind::DueTask,
        subject_id: Some(id),
        title: "Due today".into(),
        body: format!("Toast test (id {id}) — Done cleans up; Snooze keeps a real 1h snooze"),
        score: 0,
    };
    match toast::show_with_tag(&n, Some(toast::TOAST_TEST_TAG)) {
        Ok(()) => {
            println!("--notify-test: showed toast for task id={id} title={}", toast::TOAST_TEST_TITLE);
            println!("Done → delete task+log+toast. Snooze → real snooze_until + dismiss toast (re-run cleans).");
            println!("Body click opens Vector only.");
        }
        Err(e) => {
            cleanup_notify_test_subject(&db, id);
            eprintln!("--notify-test: toast failed: {e}");
        }
    }
}

fn cleanup_notify_test(db: &Db) {
    toast::dismiss_tagged(toast::TOAST_TEST_TAG);
    if let Ok(ids) = db.task_ids_with_title(toast::TOAST_TEST_TITLE) {
        for id in ids {
            let _ = db.delete_notification_log_for_subject(id);
            let _ = db.delete_task(id);
        }
    }
}

fn cleanup_notify_test_subject(db: &Db, id: i64) {
    toast::dismiss_tagged(toast::TOAST_TEST_TAG);
    let _ = db.delete_notification_log_for_subject(id);
    let _ = db.delete_task(id);
}

fn run_uri(uri: &str) {
    let Some(action) = toast::parse_uri(uri) else { return };
    if matches!(action, toast::UriAction::Open) {
        return;
    }
    let Ok(db) = Db::open_default() else { return };
    let wall = Local::now().naive_local();
    let now = wall.format("%Y-%m-%dT%H:%M:%S").to_string();
    match action {
        // Open is handled in main by falling through to the GUI.
        toast::UriAction::Open => {}
        toast::UriAction::Done(id) => {
            // Separate process: no dialog — stop and save the matching timer if any.
            if let Ok(Some(t)) = db.active_timer() {
                if t.task_id == Some(id) {
                    let secs = timer::elapsed_secs(t.started, wall);
                    let _ = db.finish_timer(t.id, timer::default_minutes(secs) * 60);
                }
            }
            let test = db.task_title(id).ok().flatten().as_deref() == Some(toast::TOAST_TEST_TITLE);
            let _ = db.set_task_done(id, Some(&now));
            let _ = db.log_notification(notify::Kind::DueTask, Some(id), &now, "done");
            if test {
                cleanup_notify_test_subject(&db, id);
            }
        }
        toast::UriAction::Snooze(id) => {
            let test = db.task_title(id).ok().flatten().as_deref() == Some(toast::TOAST_TEST_TITLE);
            let until = (wall + chrono::Duration::hours(1)).format("%Y-%m-%dT%H:%M:%S").to_string();
            let _ = db.set_task_snooze_until(id, &until);
            let _ = db.log_notification(notify::Kind::DueTask, Some(id), &now, "snooze");
            if test {
                // Real snooze_until stays on the row for inspection; drop Action Center + log
                // so a reused id cannot inherit stale Done/Snooze history. Next --notify-test
                // deletes the leftover task.
                toast::dismiss_tagged(toast::TOAST_TEST_TAG);
                let _ = db.delete_notification_log_for_subject(id);
            }
        }
    }
}

fn plan_input_from_db(
    db: &Db,
    today: chrono::NaiveDate,
    shown: Vec<(notify::Kind, Option<i64>)>,
    focus_session_active: bool,
    window_focused: bool,
) -> PlanInput {
    let tasks = db
        .list_cache_tasks(today)
        .unwrap_or_default()
        .into_iter()
        .map(|t| TaskSnap {
            id: t.id,
            title: t.title,
            due_date: t.due_date.as_deref().and_then(|s| s.parse().ok()),
            done: t.done_at.is_some(),
            priority: t.priority,
            snooze_until: t
                .snooze_until
                .as_deref()
                .and_then(|s| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok()),
        })
        .collect();
    let mut habits = Vec::new();
    if let Ok(list) = db.list_habits() {
        for h in list {
            habits.push(HabitSnap {
                id: h.id,
                name: h.name.clone(),
                target_per_week: h.target_per_week,
                week_count: db.habit_week_count(h.id, today).unwrap_or(0),
                logged_today: db.habit_logged(h.id, today).unwrap_or(false),
            });
        }
    }
    let effort_logged = db.get_daily_log(today).ok().flatten().and_then(|l| l.effort_pct).is_some();
    let timer_running_since = db.active_timer().ok().flatten().map(|t| t.started);
    PlanInput {
        tasks,
        habits,
        effort_logged,
        timer_running_since,
        shown_today: shown,
        focus_session_active,
        window_focused,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_crash_report_writes_and_respects_size_cap() {
        let path = std::env::temp_dir().join(format!("vector-crash-test-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&path);
        append_crash_report(&path, "first\n");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first\n");
        append_crash_report(&path, "second\n");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first\nsecond\n");
        std::fs::write(&path, vec![b'x'; CRASH_LOG_MAX_BYTES as usize]).unwrap();
        append_crash_report(&path, "after-cap\n");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "after-cap\n");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn headless_import_loads_a_template_file() {
        let path = std::env::temp_dir().join(format!("vector-import-test-{}.json", std::process::id()));
        let json = concat!(
            r#"{"version":2,"goals":[{"title":"G","category":"Career","plan_days":90,"#,
            r#""tasks":[{"title":"t","priority":"medium"}]}]}"#,
        );
        std::fs::write(&path, json).unwrap();
        let mut db = Db::open_in_memory().unwrap();
        let msg = import_file(&mut db, &path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(msg, "imported: 1 goals, 1 tasks");
    }

    #[test]
    fn headless_import_reports_a_missing_file() {
        let mut db = Db::open_in_memory().unwrap();
        let err = import_file(&mut db, std::path::Path::new("definitely-not-here.json")).unwrap_err();
        assert!(err.contains("cannot read"), "{err}");
    }
}
