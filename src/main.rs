// Release builds are GUI apps (no console window); debug builds keep the console for logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod db;
mod models;
mod quickadd;
mod single_instance;
mod template;
mod theme;
mod timer;
mod ui;

use eframe::egui;

use crate::db::Db;

/// Opens the database. If that fails the app still starts on a scratch in-memory database, so the
/// returned warning must stay on screen: nothing entered then survives closing the app.
fn open_db() -> (Db, Option<String>) {
    let opened = Db::default_path().and_then(|p| Db::open(&p).map_err(|e| e.to_string()));
    match opened {
        Ok(db) => (db, None),
        Err(e) => (
            Db::open_in_memory().expect("in-memory SQLite should always open"),
            Some(format!(
                "Vector could not open its database: {e}. Everything you enter in this session will be lost when you close the app."
            )),
        ),
    }
}

/// The Rising V mark, rendered by assets/make_icon.py (128x128 RGBA).
fn window_icon() -> egui::IconData {
    egui::IconData { rgba: include_bytes!("../assets/icon_128.rgba").to_vec(), width: 128, height: 128 }
}

fn main() -> eframe::Result {
    if !single_instance::acquire() {
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Vector")
            .with_icon(window_icon())
            .with_inner_size([1180.0, 700.0])
            .with_min_inner_size([900.0, 560.0])
            .with_decorations(!app::CUSTOM_CHROME), // Windows: custom 36px titlebar (see app.rs)
        ..Default::default()
    };
    eframe::run_native(
        "Vector",
        options,
        Box::new(|cc| {
            theme::apply_theme(&cc.egui_ctx);
            let (db, warning) = open_db();
            let mut app = app::App::new(db, warning);
            app.pinned = cc.storage.is_some_and(|s| s.get_string(app::PINNED_KEY).as_deref() == Some("true"));
            Ok(Box::new(app))
        }),
    )
}
