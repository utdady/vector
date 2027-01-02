// Release builds are GUI apps (no console window); debug builds keep the console for logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent;
mod app;
mod cli;
mod events;
mod handoff;
mod mcp;
mod mstodo;
mod single_instance;
mod template;
mod theme;
mod toast;
mod ui;
mod update;

pub(crate) use vector_core::{db, models, notify, quickadd, recur, timer};

/// Task-row label for a stored agent display name.
pub(crate) fn agent_pill(display: &str) -> (String, bool) {
    vector_core::agent::pill_label(display)
}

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
        db::restrict_private_file(path);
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

/// Attach to the parent console when stdout is not already a real handle (redirect / pipe).
#[cfg(all(windows, not(debug_assertions)))]
fn attach_parent_console() {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Console::{AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE};
    let needs_attach = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }
        .ok()
        .is_none_or(|h: HANDLE| h.is_invalid() || h.0 as isize == 0 || h.0 as isize == -1);
    if needs_attach {
        let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
}

#[cfg(not(all(windows, not(debug_assertions))))]
fn attach_parent_console() {}

/// True when `h` is an interactive console (not a redirected file/pipe).
#[cfg(all(windows, not(debug_assertions)))]
fn is_console_handle(h: windows::Win32::Foundation::HANDLE) -> bool {
    use windows::Win32::System::Console::{GetConsoleMode, CONSOLE_MODE};
    if h.is_invalid() || h.0 as isize == 0 || h.0 as isize == -1 {
        return false;
    }
    let mut mode = CONSOLE_MODE(0);
    unsafe { GetConsoleMode(h, &mut mode) }.is_ok()
}

/// End index for a UTF-16 write chunk: at most `max_units` from `start`, never ending on a
/// high surrogate when more units follow (keeps emoji pairs intact across chunk cuts).
#[cfg(any(test, all(windows, not(debug_assertions))))]
fn utf16_chunk_end(wide: &[u16], start: usize, max_units: usize) -> usize {
    if start >= wide.len() || max_units == 0 {
        return start;
    }
    let mut end = start.saturating_add(max_units).min(wide.len());
    if end > start && end < wide.len() && (0xD800..=0xDBFF).contains(&wide[end - 1]) {
        end -= 1;
    }
    end
}

/// Write UTF-16 via WriteConsoleW so Hindi/emoji survive the console code page.
#[cfg(all(windows, not(debug_assertions)))]
fn write_console_utf16(h: windows::Win32::Foundation::HANDLE, s: &str) -> bool {
    use windows::Win32::System::Console::WriteConsoleW;
    let wide: Vec<u16> = s.encode_utf16().collect();
    // WriteConsoleW rejects huge buffers; chunk conservatively.
    const CHUNK: usize = 8_000;
    let mut i = 0;
    while i < wide.len() {
        let end = utf16_chunk_end(&wide, i, CHUNK);
        if end <= i {
            return false;
        }
        // Resume after partial writes instead of falling back to print! for the whole string.
        while i < end {
            let mut written = 0u32;
            if unsafe { WriteConsoleW(h, &wide[i..end], Some(&mut written), None) }.is_err() {
                return false;
            }
            let n = written as usize;
            if n == 0 {
                return false;
            }
            i += n;
        }
    }
    true
}

/// UTF-8 bytes for redirected stdout/stderr (pipes/files).
#[cfg(all(windows, not(debug_assertions)))]
fn write_handle_utf8(h: windows::Win32::Foundation::HANDLE, bytes: &[u8]) -> bool {
    use std::io::Write;
    use std::os::windows::io::{FromRawHandle, RawHandle};
    let mut f = unsafe { std::fs::File::from_raw_handle(h.0 as RawHandle) };
    let ok = f.write_all(bytes).is_ok() && f.flush().is_ok();
    std::mem::forget(f);
    ok
}

#[cfg(all(windows, not(debug_assertions)))]
fn cli_stdout(s: &str) {
    use windows::Win32::System::Console::{GetStdHandle, STD_OUTPUT_HANDLE};
    if let Ok(h) = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) } {
        if is_console_handle(h) {
            if write_console_utf16(h, s) {
                return;
            }
        } else if !h.is_invalid() && h.0 as isize != 0 && h.0 as isize != -1 && write_handle_utf8(h, s.as_bytes()) {
            return;
        }
    }
    print!("{s}");
}

#[cfg(all(windows, not(debug_assertions)))]
fn cli_stderr_line(s: &str) {
    use windows::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE};
    let mut line = String::with_capacity(s.len() + 1);
    line.push_str(s);
    line.push('\n');
    if let Ok(h) = unsafe { GetStdHandle(STD_ERROR_HANDLE) } {
        if is_console_handle(h) {
            if write_console_utf16(h, &line) {
                return;
            }
        } else if !h.is_invalid() && h.0 as isize != 0 && h.0 as isize != -1 && write_handle_utf8(h, line.as_bytes()) {
            return;
        }
    }
    eprintln!("{s}");
}

#[cfg(not(all(windows, not(debug_assertions))))]
fn cli_stdout(s: &str) {
    print!("{s}");
}

#[cfg(not(all(windows, not(debug_assertions))))]
fn cli_stderr_line(s: &str) {
    eprintln!("{s}");
}

const HANDOFF_USAGE: &str = "usage: vector --handoff [--out|-o <path.md>]";

/// Parse `--out` / `-o` (space or `=` form) for `--handoff`.
fn handoff_out_path(args: &[String]) -> Result<Option<std::path::PathBuf>, String> {
    let mut out = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--handoff" {
            i += 1;
            continue;
        }
        if let Some(path) = a.strip_prefix("--out=").or_else(|| a.strip_prefix("-o=")) {
            if path.is_empty() {
                return Err(HANDOFF_USAGE.into());
            }
            out = Some(std::path::PathBuf::from(path));
            i += 1;
            continue;
        }
        if a == "--out" || a == "-o" {
            match args.get(i + 1) {
                Some(path) if !path.starts_with('-') => {
                    out = Some(std::path::PathBuf::from(path));
                    i += 2;
                    continue;
                }
                _ => return Err(HANDOFF_USAGE.into()),
            }
        }
        return Err(format!("unknown argument for --handoff: {a}\n{HANDOFF_USAGE}"));
    }
    Ok(out)
}

/// Headless “Copy plan for AI” (`vector --handoff` → stdout, or `--out path.md`).
/// Read-only DB open (no create / migrate). Uses saved dialog options. Honors `VECTOR_DATA_DIR`.
fn run_handoff(out: Option<&std::path::Path>) -> Result<(), String> {
    let db = Db::open_default_readonly()?;
    let today = Local::now().date_naive();
    let opts = handoff::load_options(&db);
    let input = handoff::assemble(&db, today)?;
    let md = handoff::build(&input, &opts, Local::now().fixed_offset());
    match out {
        Some(path) => std::fs::write(path, &md).map_err(|e| format!("could not write {}: {e}", path.display())),
        None => {
            cli_stdout(&md);
            Ok(())
        }
    }
}

/// Headless template import (`vector --import file.json`), used by bench/scale.ps1.
/// Honors `VECTOR_DATA_DIR` so it can seed a throwaway database.
fn import_file(db: &mut Db, path: &std::path::Path) -> Result<(String, Vec<String>), String> {
    let json = db::read_text_capped(path, db::MAX_IMPORT_BYTES)?;
    let t = template::parse(&json)?;
    let p = template::import(db, &t)?;
    Ok((format!("imported: {} goals, {} tasks, warnings={}", p.goals, p.tasks, p.warnings.len()), p.warnings))
}

/// eframe 0.32.3 stores this as the RON file path (`create_storage_with_file`), even though the
/// field docs say folder. Default storage ignores `VECTOR_DATA_DIR`, so a sandbox GUI would still
/// write the real `app.ron` unless we point it at `{VECTOR_DATA_DIR}/data/app.ron`.
fn gui_persistence_path() -> Option<std::path::PathBuf> {
    gui_persistence_path_from(std::env::var_os("VECTOR_DATA_DIR").as_deref())
}

fn gui_persistence_path_from(data_dir: Option<&std::ffi::OsStr>) -> Option<std::path::PathBuf> {
    let dir = data_dir.filter(|v| !v.is_empty())?;
    Some(std::path::PathBuf::from(dir).join("data").join("app.ron"))
}

fn main() -> eframe::Result {
    vector_core::set_session_logger(log_session);
    install_panic_hook();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // --version / -V / --help must exit before eframe and before DB open (never fall through to GUI).
    // Embedded `--version` on another command is rejected by that command's flag check.
    if args.first().is_some_and(|a| matches!(a.as_str(), "--version" | "-V")) {
        attach_parent_console();
        if args.len() != 1 {
            cli_stderr_line("usage: vector --version");
            std::process::exit(1);
        }
        cli_stdout(&format!("vector {}\n", env!("CARGO_PKG_VERSION")));
        return Ok(());
    }
    if args.first().is_some_and(|a| matches!(a.as_str(), "--help" | "-h" | "help")) {
        attach_parent_console();
        if args.len() != 1 {
            cli_stderr_line("usage: vector --help");
            std::process::exit(1);
        }
        cli_stdout(cli::USAGE);
        return Ok(());
    }
    if args.first().is_some_and(|a| a == "--as" || a.starts_with("--as=")) {
        attach_parent_console();
        cli_stderr_line("usage: vector --as <name> must follow a command");
        std::process::exit(1);
    }
    if mcp::is_mcp(&args) {
        // MCP owns stdout for JSON-RPC; only attach console when handles are missing.
        attach_parent_console();
        return match mcp::serve(&args) {
            Ok(()) => Ok(()),
            Err(e) => {
                cli_stderr_line(&e);
                std::process::exit(1)
            }
        };
    }
    let is_cli = cli::is_agent_cli(&args)
        || args.iter().any(|a| {
            matches!(a.as_str(), "--import" | "--import-todo" | "--handoff" | "--notify" | "--notify-test")
                || a.starts_with("vector://")
        });
    if is_cli {
        attach_parent_console();
    }
    if cli::is_agent_cli(&args) {
        return match cli::run(&args) {
            Ok(msg) => {
                if !msg.is_empty() {
                    cli_stdout(&msg);
                }
                Ok(())
            }
            Err(e) => {
                cli_stderr_line(&e);
                std::process::exit(1)
            }
        };
    }
    if let Some(i) = args.iter().position(|a| a == "--import") {
        let result = match args.get(i + 1) {
            None => Err("usage: vector --import <template.json>".to_string()),
            Some(path) => Db::open_default_cli().and_then(|mut db| import_file(&mut db, std::path::Path::new(path))),
        };
        return match result {
            Ok((msg, warnings)) => {
                cli_stdout(&format!("{msg}\n"));
                for w in &warnings {
                    cli_stderr_line(&format!("--import warning: {w}"));
                }
                Ok(())
            }
            Err(e) => {
                cli_stderr_line(&e);
                std::process::exit(1)
            }
        };
    }
    if let Some(i) = args.iter().position(|a| a == "--import-todo") {
        let path = args.get(i + 1).map(String::as_str).unwrap_or("");
        if path.is_empty() {
            cli_stderr_line("usage: vector --import-todo <list.json>");
            return Ok(());
        }
        let result =
            match (db::read_text_capped(std::path::Path::new(path), db::MAX_IMPORT_BYTES), Db::open_default_cli()) {
                (Ok(json), Ok(mut db)) => mstodo::import_list_json(&mut db, &json).map(|r| {
                    cli_stdout(&format!(
                        "--import-todo: created={} preserved={} skipped={} warnings={}\n",
                        r.created,
                        r.preserved,
                        r.skipped.len(),
                        r.warnings.len()
                    ));
                    for w in &r.warnings {
                        cli_stderr_line(&format!("--import-todo warning: {w}"));
                    }
                }),
                (Err(e), _) => Err(format!("read failed: {e}")),
                (_, Err(e)) => Err(format!("db open failed: {e}")),
            };
        return match result {
            Ok(()) => Ok(()),
            Err(e) => {
                cli_stderr_line(&format!("--import-todo: {e}"));
                std::process::exit(1)
            }
        };
    }
    if args.iter().any(|a| a == "--handoff") {
        return match handoff_out_path(&args).and_then(|out| run_handoff(out.as_deref())) {
            Ok(()) => Ok(()),
            Err(e) => {
                cli_stderr_line(&format!("--handoff: {e}"));
                std::process::exit(1)
            }
        };
    }
    if args.iter().any(|a| a == "--notify") {
        let _ = toast::ensure_identity();
        run_notify_once();
        return Ok(());
    }
    if let Some(i) = args.iter().position(|a| a == "--notify-test") {
        let _ = toast::ensure_identity();
        let mode = args.get(i + 1).map(String::as_str).unwrap_or("");
        run_notify_test(mode);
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
        persistence_path: gui_persistence_path(),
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
            if let Some(s) = cc.storage {
                let parse = |k: &str| s.get_string(k).and_then(|v| v.parse::<f32>().ok());
                if let (Some(w), Some(h)) = (parse(app::FULL_W_KEY), parse(app::FULL_H_KEY)) {
                    app.restore_full_geom(egui::vec2(w, h), parse(app::FULL_X_KEY).zip(parse(app::FULL_Y_KEY)));
                }
            }
            // Size / AlwaysOnTop / right-edge snap apply on the first frames (viewport cmds
            // from this callback are often dropped; eframe may also restore a compact rect).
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
    let db = match Db::open_default_cli() {
        Ok(db) => db,
        Err(_) => {
            let wake = notify::next_wake(now, &notify::Settings::default());
            let _ = toast::schedule_wake(wake);
            return;
        }
    };
    let settings = db.notification_settings().unwrap_or_default();
    let fire = now.format("%Y-%m-%dT%H:%M:%S").to_string();
    let today = now.date();
    let _ = db.generate_recurrences(today);

    // Reminders: claim, toast, expire old ones. Bypass ambient cap.
    if let Ok(due) = db.list_due_reminders(&fire) {
        for (id, ref_key) in notify::expired_reminders(&due, now) {
            let _ = db.claim_reminder(id, ref_key, &fire);
        }
        let claimed: Vec<(i64, String)> = Vec::new();
        let reminders = notify::plan_reminders(&due, now, &settings, &claimed);
        if reminders.len() == 1 && reminders[0].subject_id.is_none() {
            // Summary toast: claim all underlying, show once.
            for r in &due {
                let _ = db.claim_reminder(r.id, &r.remind_at, &fire);
            }
            let _ = toast::show(&reminders[0]);
        } else {
            for n in &reminders {
                let Some(id) = n.subject_id else { continue };
                let Some(ref_key) = n.ref_key.as_deref() else { continue };
                if db.claim_reminder(id, ref_key, &fire).unwrap_or(false) {
                    let tokens = db.reminder_action_tokens(id, ref_key).ok().flatten();
                    let shown = tokens.as_ref().is_some_and(|(done, snooze)| {
                        toast::show_with_tokens(n, None, Some(done), Some(snooze)).is_ok()
                    });
                    if !shown {
                        let _ = db.release_reminder_claim(id, ref_key);
                    }
                }
            }
        }
    }

    let pending: Vec<chrono::NaiveDateTime> = db
        .next_pending_remind_at(&fire)
        .ok()
        .flatten()
        .and_then(|s| chrono::NaiveDateTime::parse_from_str(&s, "%Y-%m-%dT%H:%M:%S").ok())
        .into_iter()
        .collect();
    let wake = notify::next_wake_with(now, &settings, &pending);
    let _ = toast::schedule_wake(wake);

    let shown = db.notification_shown_today(today).unwrap_or_default();
    let input = plan_input_from_db(&db, today, shown, false, false);
    let notes = notify::plan(&input, now, &settings);
    for n in &notes {
        let done = n.subject_id.and_then(|_| db.new_toast_token().ok());
        let snooze = n.subject_id.and_then(|_| db.new_toast_token().ok());
        let _ = db.log_notification_tokens(n.kind, n.subject_id, &fire, "shown", done.as_deref(), snooze.as_deref());
        let _ = toast::show_with_tokens(n, None, done.as_deref(), snooze.as_deref());
    }
}

/// Dev helper: throwaway toast(s) in the real DB, skipping planner/cap/quiet hours.
/// Done deletes the row + its log + Action Center toast. Snooze applies a real 1h snooze (so
/// you can confirm it holds) and only removes the Action Center entry; the next `--notify-test`
/// clears leftover test rows/logs. Summary mode cleans up its own throwaways after show (no Done
/// target). Quiet mode leaves one reminder row on purpose. Use Desktop/release exe so `vector://`
/// hits the same database.
fn run_notify_test(mode: &str) {
    let Ok(db) = Db::open_default_cli() else {
        eprintln!("--notify-test: could not open database");
        return;
    };
    cleanup_notify_test(&db);
    let wall = Local::now().naive_local();
    let today = wall.date().to_string();
    let (kind, title, body, remind_at, count) = match mode {
        "" | "due" => (
            notify::Kind::DueTask,
            "Due today".into(),
            "Toast test — Done cleans up; Snooze keeps a real 1h snooze".into(),
            None,
            1usize,
        ),
        "reminder" => (
            notify::Kind::Reminder,
            "Reminder".into(),
            format!("{}, due {}", toast::TOAST_TEST_TITLE, wall.format("%H:%M")),
            Some(wall.format("%Y-%m-%dT%H:%M:%S").to_string()),
            1,
        ),
        "missed" => {
            let past = wall - chrono::Duration::minutes(40);
            (
                notify::Kind::Reminder,
                "Missed reminder".into(),
                format!("{}, was {}", toast::TOAST_TEST_TITLE, past.format("%H:%M")),
                Some(past.format("%Y-%m-%dT%H:%M:%S").to_string()),
                1,
            )
        }
        "summary" => (notify::Kind::Reminder, "Reminders".into(), "5 reminders while you were away".into(), None, 5),
        "quiet" => {
            eprintln!(
                "--notify-test quiet: inserts one __vector_toast_test__ reminder (not cleaned up here). \
                 After quiet ends, schtasks /Run VectorNotifyWake to fire it — then Done or delete the row."
            );
            let id = db
                .add_task(&models::NewTask {
                    title: toast::TOAST_TEST_TITLE.into(),
                    due_date: Some(today),
                    priority: "medium".into(),
                    remind_at: Some(wall.format("%Y-%m-%dT%H:%M:%S").to_string()),
                    ..Default::default()
                })
                .unwrap_or(0);
            println!(
                "--notify-test quiet: inserted reminder task id={id} (title=__vector_toast_test__, remind_at=now); \
                 stays until you Done it or delete it — next --notify-test also clears leftovers"
            );
            return;
        }
        other => {
            eprintln!("--notify-test: unknown mode `{other}` (due|reminder|missed|summary|quiet)");
            return;
        }
    };
    let mut ids = Vec::new();
    for i in 0..count {
        let past = wall - chrono::Duration::minutes(10 + i as i64);
        let id = match db.add_task(&models::NewTask {
            title: toast::TOAST_TEST_TITLE.into(),
            due_date: Some(today.clone()),
            priority: "medium".into(),
            remind_at: if kind == notify::Kind::Reminder {
                Some(remind_at.clone().unwrap_or_else(|| past.format("%Y-%m-%dT%H:%M:%S").to_string()))
            } else {
                None
            },
            ..Default::default()
        }) {
            Ok(id) => id,
            Err(e) => {
                eprintln!("--notify-test: insert failed: {e}");
                return;
            }
        };
        ids.push(id);
    }
    let id = ids[0];
    let n = notify::Notification {
        kind,
        subject_id: if count == 1 { Some(id) } else { None },
        title,
        body,
        ref_key: remind_at,
        score: 0,
    };
    let done = if count == 1 { db.new_toast_token().ok() } else { None };
    let snooze = if count == 1 { db.new_toast_token().ok() } else { None };
    if count == 1 {
        let _ = db.log_notification_tokens(
            kind,
            Some(id),
            &wall.format("%Y-%m-%dT%H:%M:%S").to_string(),
            "shown",
            done.as_deref(),
            snooze.as_deref(),
        );
    }
    match toast::show_with_tokens(&n, Some(toast::TOAST_TEST_TAG), done.as_deref(), snooze.as_deref()) {
        Ok(()) => {
            println!("--notify-test {mode}: showed toast for task id(s)={ids:?}");
            if count > 1 {
                // Summary toast has no subject id — Done cannot clean up. Drop DB rows but keep
                // the Action Center toast visible for inspection.
                for id in &ids {
                    let _ = db.delete_notification_log_for_subject(*id);
                    let _ = db.delete_task(*id);
                }
                println!(
                    "--notify-test {mode}: cleaned up {} throwaway task(s); toast left in Action Center",
                    ids.len()
                );
            } else {
                println!("Done / Snooze act on the task; body click opens Vector only.");
            }
        }
        Err(e) => {
            for id in ids {
                cleanup_notify_test_subject(&db, id);
            }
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
    let Ok(db) = Db::open_default_cli() else { return };
    let wall = Local::now().naive_local();
    let now = wall.format("%Y-%m-%dT%H:%M:%S").to_string();
    match action {
        // Open is handled in main by falling through to the GUI.
        toast::UriAction::Open => {}
        toast::UriAction::Done { id, token } => {
            if !db.consume_toast_token(id, &token, false).unwrap_or(false) {
                return;
            }
            // Stale Action Center button after delete: no-op, no log row.
            let Ok(Some(title)) = db.task_title(id) else { return };
            // Already completed: don't re-stamp done_at or append another done log.
            let already_done: bool = db
                .conn
                .query_row("SELECT done_at IS NOT NULL FROM tasks WHERE id=?1", [id], |r| r.get(0))
                .unwrap_or(true);
            if already_done {
                return;
            }
            // Separate process: no dialog — stop and save the matching timer if any.
            if let Ok(Some(t)) = db.active_timer() {
                if t.task_id == Some(id) {
                    let secs = timer::elapsed_secs(t.started, wall);
                    let _ = db.finish_timer(t.id, timer::default_minutes(secs) * 60);
                }
            }
            let test = title.as_str() == toast::TOAST_TEST_TITLE;
            let _ = db.set_task_done(id, Some(&now));
            let _ = db.log_notification(notify::Kind::DueTask, Some(id), &now, "done");
            if test {
                cleanup_notify_test_subject(&db, id);
            }
        }
        toast::UriAction::Snooze { id, minutes, token } => {
            if !db.consume_toast_token(id, &token, true).unwrap_or(false) {
                return;
            }
            let Ok(Some(title)) = db.task_title(id) else { return };
            let test = title.as_str() == toast::TOAST_TEST_TITLE;
            let until = (wall + chrono::Duration::minutes(minutes)).format("%Y-%m-%dT%H:%M:%S").to_string();
            let _ = db.set_task_snooze_until(id, &until);
            // Reminder snooze moves remind_at forward (absolute) and clears offset.
            let _ = db.set_task_remind_at(id, Some(&until));
            // Free the day's shown slot so the planner can re-notify after snooze_until.
            let _ = db.clear_shown_notifications_for_subject(id, wall.date());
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
            due_time: t.due_time.as_deref().and_then(|s| chrono::NaiveTime::parse_from_str(s, "%H:%M").ok()),
            remind_at: t
                .remind_at
                .as_deref()
                .and_then(|s| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok()),
            step_done: t.step_done,
            step_total: t.step_total,
        })
        .collect();
    let mut habits = Vec::new();
    if let Ok(list) = db.list_habit_checkins(today) {
        for checkin in list {
            habits.push(HabitSnap {
                id: checkin.habit.id,
                name: checkin.habit.name,
                target_per_week: checkin.habit.target_per_week,
                week_count: checkin.week_count,
                logged_today: checkin.logged_today,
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
        claimed_reminders: Vec::new(),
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
        let (msg, warnings) = import_file(&mut db, &path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(msg, "imported: 1 goals, 1 tasks, warnings=0");
        assert!(warnings.is_empty());
    }

    #[test]
    fn headless_import_reports_a_missing_file() {
        let mut db = Db::open_in_memory().unwrap();
        let err = import_file(&mut db, std::path::Path::new("definitely-not-here.json")).unwrap_err();
        assert!(err.contains("cannot read"), "{err}");
    }

    #[test]
    fn handoff_out_path_parses_and_rejects_missing_value() {
        assert_eq!(handoff_out_path(&["--handoff".into()]).unwrap(), None);
        assert_eq!(
            handoff_out_path(&["--handoff".into(), "-o".into(), "plan.md".into()]).unwrap(),
            Some(std::path::PathBuf::from("plan.md"))
        );
        assert_eq!(
            handoff_out_path(&["--handoff".into(), "--out".into(), "x.md".into()]).unwrap(),
            Some(std::path::PathBuf::from("x.md"))
        );
        assert_eq!(
            handoff_out_path(&["--handoff".into(), "--out=eq.md".into()]).unwrap(),
            Some(std::path::PathBuf::from("eq.md"))
        );
        assert_eq!(
            handoff_out_path(&["--handoff".into(), "-o=short.md".into()]).unwrap(),
            Some(std::path::PathBuf::from("short.md"))
        );
        let err = handoff_out_path(&["--handoff".into(), "-o".into()]).unwrap_err();
        assert!(err.contains("usage"), "{err}");
        let err = handoff_out_path(&["--handoff".into(), "--out".into(), "--notify".into()]).unwrap_err();
        assert!(err.contains("usage"), "{err}");
        let err = handoff_out_path(&["--handoff".into(), "--extra".into()]).unwrap_err();
        assert!(err.contains("unknown"), "{err}");
    }

    #[test]
    fn sandbox_gui_persists_layout_under_vector_data_dir() {
        assert_eq!(gui_persistence_path_from(None), None);
        assert_eq!(gui_persistence_path_from(Some(std::ffi::OsStr::new(""))), None);
        assert_eq!(
            gui_persistence_path_from(Some(std::ffi::OsStr::new(r"C:\tmp\vector-bench"))),
            Some(std::path::PathBuf::from(r"C:\tmp\vector-bench").join("data").join("app.ron"))
        );
    }

    #[test]
    fn utf16_chunk_end_does_not_split_surrogate_pairs() {
        // U+1F600 😀 encodes as high D83D + low DE00.
        let wide: Vec<u16> = "x😀y".encode_utf16().collect();
        assert_eq!(wide.len(), 4); // 'x', high, low, 'y'
                                   // Cut would land on high surrogate → pull back so the pair stays together.
        assert_eq!(utf16_chunk_end(&wide, 0, 2), 1);
        assert_eq!(&wide[0..1], &[b'x' as u16]);
        // Full remaining after 'x' includes the whole emoji.
        assert_eq!(utf16_chunk_end(&wide, 1, 8_000), 4);
        // Exact pair alone is fine.
        assert_eq!(utf16_chunk_end(&wide, 1, 2), 3);
        // At end of buffer, high surrogate alone is allowed (nothing follows).
        assert_eq!(utf16_chunk_end(&[0xD83D], 0, 8_000), 1);
    }
}
