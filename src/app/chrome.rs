//! Custom window chrome: titlebar, sidebar, footer, blocked screen and caption widgets.

use eframe::egui::{
    self, vec2, Align, Align2, CornerRadius, FontId, Layout, Margin, RichText, Sense, Stroke, Ui, UiBuilder,
};
use egui::viewport::ResizeDirection as Dir;

use chrono::Local;

use super::{App, Screen, CUSTOM_CHROME};
use crate::db::Db;
use crate::theme;
use crate::timer;
use crate::ui;
use crate::ui::overlay::Overlay;

impl App {
    // ---------- Chrome ----------

    pub(crate) fn titlebar(&mut self, ctx: &egui::Context) {
        let mut search = false;
        let mut toggle_pin = false;
        let mut toggle_focus = false;
        let mut stop_timer = false;
        egui::TopBottomPanel::top("titlebar")
            .exact_height(36.0)
            // No right margin when the caption buttons sit flush with the window edge.
            .frame(egui::Frame::new().fill(theme::SIDEBAR).inner_margin(Margin {
                left: 12,
                right: if CUSTOM_CHROME { 0 } else { 12 },
                top: 0,
                bottom: 0,
            }))
            .show(ctx, |ui| {
                // Created first so the buttons drawn after it win the hit test.
                theme::drag_region(ui, ui.max_rect().expand2(vec2(12.0, 0.0)));
                let bar = ui.max_rect();
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    // Native decorations already name the window; skip the in-app wordmark there.
                    if CUSTOM_CHROME {
                        theme::logo(ui, 20.0);
                        let title = if self.focus_mode { "My Day" } else { "Vector" };
                        ui.label(
                            RichText::new(title).font(egui::FontId::new(13.0, theme::display())).color(theme::TEXT_2),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        if CUSTOM_CHROME {
                            if caption_button(ui, Caption::Close).clicked() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                            let maxed = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                            let kind = if maxed { Caption::Restore } else { Caption::Maximize };
                            if caption_button(ui, kind).clicked() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maxed));
                            }
                            if caption_button(ui, Caption::Minimize).clicked() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                            }
                            // Pin-to-background is only verified on Windows.
                            let pin_tip = if self.pinned { "Unpin from background" } else { "Pin to background" };
                            if caption_button(ui, Caption::Pin(self.pinned)).on_hover_text(pin_tip).clicked() {
                                toggle_pin = true;
                            }
                        }
                        let focus_tip =
                            if self.focus_mode { "Back to full view (F)" } else { "My Day compact view (F)" };
                        if caption_button(ui, Caption::Focus(self.focus_mode)).on_hover_text(focus_tip).clicked() {
                            toggle_focus = true;
                        }
                        if let Some(t) = &self.cache.timer {
                            let secs = timer::elapsed_secs(t.started, Local::now().naive_local());
                            ui.add_space(8.0);
                            let label = match t.target_secs {
                                Some(target) => {
                                    let left = timer::remaining_secs(secs, target);
                                    if left == 0 {
                                        format!("0:00 / {}", timer::clock(target))
                                    } else {
                                        timer::clock(left)
                                    }
                                }
                                None => timer::clock(secs),
                            };
                            let tip = match t.target_secs {
                                Some(target) => format!(
                                    "Timing: {} — {} left of {} (click to stop)",
                                    t.title,
                                    timer::clock(timer::remaining_secs(secs, target)),
                                    timer::clock(target)
                                ),
                                None => format!("Timing: {} (click to stop)", t.title),
                            };
                            if timer_chip(ui, &label).on_hover_text(tip).clicked() {
                                stop_timer = true;
                            }
                        }
                    });
                });
                // Centred search pill. Hidden while blocked, in My Day, or under an open overlay.
                if !self.blocked && !self.focus_mode && matches!(self.overlay, Overlay::None) {
                    let pill = egui::Rect::from_center_size(bar.center(), vec2(320.0, 24.0));
                    search = search_pill(ui, pill).clicked();
                }
            });
        if search {
            self.overlay = Overlay::Search(ui::overlay::SearchState::new());
        }
        if toggle_focus {
            self.set_focus_mode(ctx, !self.focus_mode);
        }
        if toggle_pin {
            if self.focus_mode {
                self.set_focus_mode(ctx, false);
            }
            self.pinned = !self.pinned;
            if !self.pinned {
                ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
            }
        }
        if stop_timer {
            self.open_stop_timer();
        }
    }

    /// A pinned window drops behind other windows once it loses focus. Clicking it raises it
    /// again, so this repeats on every focus loss. winit ignores a level that is already set,
    /// hence the trip through `Normal`. Focus mode uses AlwaysOnTop instead and skips this.
    pub(crate) fn sync_window_level(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if self.pinned && !self.focus_mode && self.was_focused && !focused {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnBottom));
        }
        self.was_focused = focused;
    }

    /// A startup problem (the database couldn't be opened) stays on screen for the whole session,
    /// apart from the footer's one-line error slot that the next error would overwrite.
    pub(crate) fn warning_banner(&self, ctx: &egui::Context) {
        let Some(warning) = &self.warning else { return };
        egui::TopBottomPanel::top("warning_banner")
            .frame(egui::Frame::new().fill(theme::DANGER.gamma_multiply(0.2)).inner_margin(Margin::symmetric(16, 8)))
            .show(ctx, |ui| {
                ui.label(RichText::new(warning).size(13.0).color(theme::TEXT));
            });
    }

    /// Highest-ranked in-app notification (suppressed while typing into overlays).
    pub(crate) fn notice_banner(&mut self, ctx: &egui::Context) {
        if self.blocked || !matches!(self.overlay, Overlay::None) {
            return;
        }
        let Some(n) = self.notice.clone() else { return };
        let mut dismiss = None;
        egui::TopBottomPanel::top("notice_banner")
            .frame(egui::Frame::new().fill(theme::ELEVATED).inner_margin(Margin::symmetric(16, 8)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&n.title).size(13.0).color(theme::TEXT));
                        ui.label(RichText::new(&n.body).size(12.0).color(theme::TEXT_2));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Dismiss").clicked() {
                            dismiss = Some(("dismiss", None));
                        }
                        if matches!(n.kind, crate::notify::Kind::DueTask | crate::notify::Kind::OverdueTask)
                            && ui.button("Done").clicked()
                        {
                            dismiss = Some(("done", n.subject_id));
                        }
                    });
                });
            });
        if let Some((action, task_id)) = dismiss {
            if action == "done" {
                if let Some(id) = task_id {
                    self.complete_task(id, true);
                }
            }
            self.dismiss_notice(action);
        }
    }

    /// Shown instead of the app when the database failed to open, so nobody types into a scratch
    /// database by accident. The real file is untouched.
    pub(crate) fn blocked_screen(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::CANVAS)).show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.25).max(24.0));
                ui.label(RichText::new("Vector can't open its database").size(20.0).color(theme::TEXT));
                ui.add_space(12.0);
                if let Some(w) = &self.warning {
                    ui.add(egui::Label::new(RichText::new(w).size(13.0).color(theme::DANGER)).wrap());
                }
                if let Ok(p) = Db::default_path() {
                    ui.add_space(8.0);
                    ui.label(RichText::new(p.display().to_string()).size(12.0).monospace().color(theme::MUTED));
                }
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Your data file has not been changed. Fix the problem, then retry.")
                        .size(13.0)
                        .color(theme::MUTED),
                );
                ui.add_space(20.0);
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() / 2.0 - 150.0).max(0.0));
                    if ui.button("Retry").clicked() {
                        // Lock first. Contended means another copy is open. Unavailable (e.g. the
                        // data folder still missing) does not set HELD, so a later Retry can try again.
                        if crate::single_instance::ensure() == crate::single_instance::LockOutcome::Contended {
                            self.warning = Some("Another Vector is already running. Close it, then retry.".into());
                        } else {
                            match Db::open_default() {
                                Ok(db) => {
                                    self.db = db;
                                    self.warning = None;
                                    self.blocked = false;
                                    self.reload();
                                }
                                Err(e) => {
                                    self.warning = Some(format!("Vector could not open its database: {e}."));
                                }
                            }
                        }
                    }
                    if ui.button("Quit").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if ui.button("Continue without saving").clicked() {
                        if crate::single_instance::ensure() == crate::single_instance::LockOutcome::Contended {
                            self.warning = Some("Another Vector is already running. Close it, then continue.".into());
                        } else {
                            self.blocked = false;
                            self.warning = self.warning.as_ref().map(|w| {
                                format!("{w} Everything you enter in this session will be lost when you close the app.")
                            });
                        }
                    }
                });
            });
        });
    }

    pub(crate) fn footer(&mut self, ctx: &egui::Context) {
        // Hints follow the screen so every key shown does something here.
        let hints: &[(&str, &str)] = if self.focus_mode {
            // Short set so a ~380px My Day window does not clip the bar.
            &[("N", "New"), ("Space", "Toggle"), ("J K", "Move"), ("F", "Full")]
        } else {
            match self.screen {
                Screen::Dashboard => &[("J K", "Move"), ("Space", "Toggle habit"), ("Enter", "Open goal")],
                Screen::Goals => {
                    &[("J K", "Move"), ("Enter", "Open"), ("N", "New goal"), ("L", "Log metric"), ("H", "Handoff")]
                }
                Screen::Data => &[("1-6", "Switch screen"), (theme::CTRL_K, "Search")],
                Screen::Settings => {
                    &[("1-6", "Switch screen"), (theme::CTRL_COMMA, "Settings"), (theme::CTRL_K, "Search")]
                }
                Screen::Inbox => &[
                    ("N", "New"),
                    ("Space", "Toggle"),
                    ("J K", "Move"),
                    ("Enter", "Edit"),
                    ("D", "Details"),
                    ("S", "Schedule"),
                    ("T", "Timer"),
                    ("L", "Log metric"),
                ],
                Screen::Today => &[
                    ("N", "New"),
                    ("Space", "Toggle"),
                    ("J K", "Move"),
                    ("Enter", "Edit"),
                    ("D", "Details"),
                    ("S", "Schedule"),
                    ("T", "Timer"),
                    ("L", "Log metric"),
                    ("H", "Handoff"),
                ],
            }
        };
        let mut do_undo = false;
        let mut dismiss_undo = false;
        let undo_title = self.undo_delete.as_ref().map(|u| u.task.title.clone());
        egui::TopBottomPanel::bottom("footer")
            .exact_height(38.0)
            .frame(
                egui::Frame::new()
                    .fill(if undo_title.is_some() { theme::ELEVATED } else { theme::SIDEBAR })
                    .inner_margin(Margin::symmetric(if self.focus_mode { 10 } else { 16 }, 0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    if let Some(title) = &undo_title {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Dismiss").clicked() {
                                dismiss_undo = true;
                            }
                            if !self.focus_mode {
                                theme::keycap(ui, theme::CTRL_Z);
                            }
                            if theme::primary_button(ui, "Undo").clicked() {
                                do_undo = true;
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("Deleted \"{title}\"")).size(12.5).color(theme::TEXT),
                                    )
                                    .truncate(),
                                );
                            });
                        });
                        return;
                    }
                    ui.spacing_mut().item_spacing.x = if self.focus_mode { 4.0 } else { 6.0 };
                    for (key, label) in hints {
                        theme::keycap(ui, key);
                        ui.label(RichText::new(*label).size(12.0).color(theme::MUTED));
                        ui.add_space(if self.focus_mode { 6.0 } else { 10.0 });
                    }
                    if !self.focus_mode {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if let Some(err) = &self.error {
                                ui.label(RichText::new(err).size(12.0).color(theme::DANGER));
                            } else {
                                ui.label(RichText::new("Search").size(12.0).color(theme::MUTED));
                                theme::keycap(ui, theme::CTRL_K);
                            }
                        });
                    } else if let Some(err) = &self.error {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(err).size(12.0).color(theme::DANGER));
                        });
                    }
                });
            });
        if do_undo {
            self.undo_delete_task();
        } else if dismiss_undo {
            self.undo_delete = None;
        }
    }

    pub(crate) fn sidebar(&mut self, ctx: &egui::Context) {
        enum Nav {
            Screen(Screen),
            Area(String),
            AddArea,
            EditArea(String),
        }
        let mut nav: Option<Nav> = None;
        let (remaining, inbox) = {
            let (done, total) = self.cache.today_progress();
            (total - done, self.cache.inbox_tasks().len())
        };
        let goals = self.cache.goals.len();
        egui::SidePanel::left("sidebar")
            .exact_width(200.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(theme::SIDEBAR).inner_margin(Margin::same(12)))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add_space(8.0);
                let on_goals = self.screen == Screen::Goals;
                for (screen, count) in [
                    (Screen::Dashboard, self.notice_unread),
                    (Screen::Inbox, inbox),
                    (Screen::Today, remaining),
                    (Screen::Goals, goals),
                ] {
                    let selected = self.screen == screen && !(on_goals && self.area_filter.is_some());
                    let count = (count > 0).then(|| count.to_string());
                    if nav_item(ui, screen.label(), count, None, selected).clicked() {
                        nav = Some(Nav::Screen(screen));
                    }
                }

                ui.add_space(18.0);
                let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
                ui.painter().text(
                    head.left_center() + vec2(10.0, 0.0),
                    Align2::LEFT_CENTER,
                    "Areas",
                    FontId::proportional(11.0),
                    theme::MUTED,
                );
                let add = ui.interact(
                    egui::Rect::from_center_size(head.right_center() - vec2(14.0, 0.0), vec2(22.0, 18.0)),
                    ui.id().with("add_area"),
                    Sense::click(),
                );
                let plus = if add.hovered() { theme::TEXT } else { theme::MUTED };
                ui.painter().text(add.rect.center(), Align2::CENTER_CENTER, "+", FontId::proportional(15.0), plus);
                if add.on_hover_text("New area").clicked() {
                    nav = Some(Nav::AddArea);
                }
                ui.add_space(2.0);

                if self.cache.areas.is_empty() {
                    ui.label(RichText::new("No areas yet").size(12.0).color(theme::MUTED));
                }
                for (i, area) in self.cache.areas.iter().enumerate() {
                    let selected = on_goals && self.area_filter.as_deref() == Some(area.as_str());
                    let (row, edit) = area_item(ui, area, theme::area_color(i), selected);
                    if edit {
                        nav = Some(Nav::EditArea(area.clone()));
                    } else if row {
                        nav = Some(Nav::Area(area.clone()));
                    }
                }

                // Data and Settings sit at the bottom, away from the daily-use items.
                // bottom_up: first child is the visual bottom (Settings under Data).
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.add_space(4.0);
                    if nav_item(ui, Screen::Settings.label(), None, None, self.screen == Screen::Settings).clicked() {
                        nav = Some(Nav::Screen(Screen::Settings));
                    }
                    if nav_item(ui, Screen::Data.label(), None, None, self.screen == Screen::Data).clicked() {
                        nav = Some(Nav::Screen(Screen::Data));
                    }
                });
            });
        match nav {
            Some(Nav::Screen(s)) => self.goto(s),
            Some(Nav::Area(a)) => self.open_area(&a),
            Some(Nav::AddArea) => self.overlay = Overlay::Area(ui::dialogs::AreaState::add()),
            Some(Nav::EditArea(a)) => {
                let in_use = self.cache.goals.iter().filter(|g| g.goal.category == a).count();
                self.overlay = Overlay::Area(ui::dialogs::AreaState::edit(&a, in_use));
            }
            None => {}
        }
    }
}

// ---------- Window resize (undecorated windows get no native resize border) ----------

/// Resize direction for a pointer position: 6px edge bands, 10px corner squares.
fn edge_direction(pos: egui::Pos2, rect: egui::Rect) -> Option<Dir> {
    const EDGE: f32 = 6.0;
    const CORNER: f32 = 10.0;
    if !rect.contains(pos) {
        return None;
    }
    let (l, r) = (pos.x - rect.min.x, rect.max.x - pos.x);
    let (t, b) = (pos.y - rect.min.y, rect.max.y - pos.y);
    match (t < CORNER, b < CORNER, l < CORNER, r < CORNER) {
        (true, _, true, _) => Some(Dir::NorthWest),
        (true, _, _, true) => Some(Dir::NorthEast),
        (_, true, true, _) => Some(Dir::SouthWest),
        (_, true, _, true) => Some(Dir::SouthEast),
        _ if l < EDGE => Some(Dir::West),
        _ if r < EDGE => Some(Dir::East),
        _ if t < EDGE => Some(Dir::North),
        _ if b < EDGE => Some(Dir::South),
        _ => None,
    }
}

pub(crate) fn resize_edges(ctx: &egui::Context) {
    let (pos, pressed, maximized, rect) = ctx.input(|i| {
        (i.pointer.hover_pos(), i.pointer.primary_pressed(), i.viewport().maximized.unwrap_or(false), i.screen_rect())
    });
    if maximized {
        return;
    }
    let Some(dir) = pos.and_then(|p| edge_direction(p, rect)) else { return };
    ctx.set_cursor_icon(match dir {
        Dir::West | Dir::East => egui::CursorIcon::ResizeHorizontal,
        Dir::North | Dir::South => egui::CursorIcon::ResizeVertical,
        Dir::NorthWest | Dir::SouthEast => egui::CursorIcon::ResizeNwSe,
        Dir::NorthEast | Dir::SouthWest => egui::CursorIcon::ResizeNeSw,
    });
    if pressed {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
    }
}

// ---------- Chrome widgets ----------

#[derive(PartialEq)]
enum Caption {
    Minimize,
    Maximize,
    Restore,
    Close,
    /// Pin to background; the flag is whether the window is currently pinned.
    Pin(bool),
    /// Compact My Day; the flag is whether focus mode is on.
    Focus(bool),
}

fn caption_button(ui: &mut Ui, kind: Caption) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(44.0, 36.0), Sense::click());
    let h = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.10);
    let fill = if kind == Caption::Close { theme::DANGER.gamma_multiply(0.85) } else { theme::ELEVATED };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::ZERO, fill.gamma_multiply(h));
    let mut col = theme::TEXT_2.lerp_to_gamma(theme::TEXT, h);
    if matches!(kind, Caption::Pin(true) | Caption::Focus(true)) {
        col = theme::ACCENT_TEXT;
    }
    let stroke = Stroke::new(1.25_f32, col);
    let c = rect.center();
    match kind {
        Caption::Focus(_) => {
            // Outer frame with a smaller inset pane — "compact window".
            p.rect_stroke(
                egui::Rect::from_center_size(c, vec2(12.0, 10.0)),
                CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Inside,
            );
            p.rect_stroke(
                egui::Rect::from_min_max(c + vec2(-2.0, -1.0), c + vec2(5.0, 4.0)),
                CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        Caption::Pin(active) => {
            // A thumbtack: cap, body, flange and needle (body filled while pinned).
            let body = egui::Rect::from_min_max(c + vec2(-2.5, -6.0), c + vec2(2.5, -1.0));
            if active {
                p.rect_filled(body, CornerRadius::ZERO, col);
            } else {
                p.rect_stroke(body, CornerRadius::ZERO, stroke, egui::StrokeKind::Inside);
            }
            p.line_segment([c + vec2(-5.0, -1.0), c + vec2(5.0, -1.0)], stroke);
            p.line_segment([c + vec2(0.0, -1.0), c + vec2(0.0, 6.0)], stroke);
        }
        Caption::Minimize => {
            p.line_segment([c + vec2(-5.0, 0.0), c + vec2(5.0, 0.0)], stroke);
        }
        Caption::Maximize => {
            p.rect_stroke(
                egui::Rect::from_center_size(c, vec2(10.0, 10.0)),
                CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        Caption::Restore => {
            // Two overlapping squares: the front one, and the corner of the one behind it.
            p.rect_stroke(
                egui::Rect::from_center_size(c + vec2(-1.0, 1.0), vec2(8.0, 8.0)),
                CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Inside,
            );
            p.line_segment([c + vec2(-1.0, -4.5), c + vec2(4.5, -4.5)], stroke);
            p.line_segment([c + vec2(4.5, -4.5), c + vec2(4.5, 2.0)], stroke);
        }
        Caption::Close => {
            p.line_segment([c + vec2(-5.0, -5.0), c + vec2(5.0, 5.0)], stroke);
            p.line_segment([c + vec2(-5.0, 5.0), c + vec2(5.0, -5.0)], stroke);
        }
    }
    resp
}

/// Running-timer chip for the titlebar: a teal dot and the elapsed clock.
fn timer_chip(ui: &mut Ui, clock: &str) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(clock.to_string(), FontId::monospace(12.0), theme::TEAL);
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 30.0, 22.0), Sense::click());
    let h = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.10);
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(6), theme::TEAL.gamma_multiply(0.14 + 0.10 * h));
    p.circle_filled(rect.left_center() + vec2(10.0, 0.0), 3.0, theme::TEAL);
    p.galley(rect.left_center() + vec2(20.0, -galley.size().y / 2.0), galley, theme::TEAL);
    resp
}

/// Titlebar search field. Looks like an input but just opens the search overlay.
fn search_pill(ui: &mut Ui, rect: egui::Rect) -> egui::Response {
    let resp = ui.interact(rect, ui.id().with("search_pill"), Sense::click());
    let h = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.10);
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(6), theme::KEY_BG);
    p.rect_stroke(
        rect.shrink(0.5),
        CornerRadius::same(6),
        Stroke::new(1.0_f32, theme::KEY_BORDER.lerp_to_gamma(theme::BORDER_STRONG, h)),
        egui::StrokeKind::Inside,
    );
    p.text(
        rect.left_center() + vec2(10.0, 0.0),
        Align2::LEFT_CENTER,
        "Search or jump to…",
        FontId::proportional(12.5),
        theme::MUTED,
    );
    ui.scope_builder(
        UiBuilder::new()
            .id_salt("search_pill_key")
            .max_rect(rect.shrink2(vec2(4.0, 0.0)))
            .layout(Layout::right_to_left(Align::Center)),
        |ui| theme::keycap(ui, theme::CTRL_K),
    );
    resp
}

/// 32px sidebar row: label on the left, a mono count on the right.
fn nav_item(
    ui: &mut Ui,
    label: &str,
    count: Option<String>,
    dot: Option<egui::Color32>,
    selected: bool,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    let h = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || selected, 0.10);
    ui.painter().rect_filled(rect, CornerRadius::same(6), theme::ELEVATED.gamma_multiply(h));
    let mut x = 10.0;
    if let Some(c) = dot {
        ui.painter().circle_filled(rect.left_center() + vec2(x + 3.0, 0.0), 3.0, c);
        x += 16.0;
    }
    ui.painter().text(
        rect.left_center() + vec2(x, 0.0),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(14.0),
        if selected { theme::ACCENT_TEXT } else { theme::TEXT_2 },
    );
    if let Some(count) = count {
        ui.painter().text(
            rect.right_center() - vec2(10.0, 0.0),
            Align2::RIGHT_CENTER,
            count,
            FontId::monospace(12.0),
            if selected { theme::ACCENT_TEXT } else { theme::MUTED },
        );
    }
    resp
}

/// An area row with its colour dot. Returns `(row clicked, Edit clicked)`.
/// "Edit" stays hidden at rest so the sidebar stays quiet; it appears on hover or when the row is selected.
fn area_item(ui: &mut Ui, name: &str, color: egui::Color32, selected: bool) -> (bool, bool) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    let hovered = ui.rect_contains_pointer(rect);
    let h = ui.ctx().animate_bool_with_time(resp.id, hovered || selected, 0.10);
    ui.painter().rect_filled(rect, CornerRadius::same(6), theme::ELEVATED.gamma_multiply(h));
    ui.painter().circle_filled(rect.left_center() + vec2(13.0, 0.0), 3.0, color);
    ui.painter().text(
        rect.left_center() + vec2(26.0, 0.0),
        Align2::LEFT_CENTER,
        name,
        FontId::proportional(14.0),
        if selected { theme::ACCENT_TEXT } else { theme::TEXT_2 },
    );
    let mut edit = false;
    if hovered || selected {
        let edit_rect = egui::Rect::from_center_size(rect.right_center() - vec2(22.0, 0.0), vec2(36.0, 22.0));
        let r = ui.interact(edit_rect, resp.id.with("edit"), Sense::click());
        let col = if r.hovered() { theme::TEXT } else { theme::TEXT_2 };
        ui.painter().text(edit_rect.center(), Align2::CENTER_CENTER, "Edit", FontId::proportional(11.5), col);
        edit = r.clicked();
    }
    (resp.clicked() && !edit, edit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, Rect};

    #[test]
    fn edge_direction_zones() {
        let r = Rect::from_min_max(pos2(0.0, 0.0), pos2(1000.0, 600.0));
        assert!(matches!(edge_direction(pos2(2.0, 300.0), r), Some(Dir::West)));
        assert!(matches!(edge_direction(pos2(998.0, 300.0), r), Some(Dir::East)));
        assert!(matches!(edge_direction(pos2(500.0, 2.0), r), Some(Dir::North)));
        assert!(matches!(edge_direction(pos2(500.0, 598.0), r), Some(Dir::South)));
        assert!(matches!(edge_direction(pos2(3.0, 3.0), r), Some(Dir::NorthWest)));
        assert!(matches!(edge_direction(pos2(997.0, 3.0), r), Some(Dir::NorthEast)));
        assert!(matches!(edge_direction(pos2(3.0, 597.0), r), Some(Dir::SouthWest)));
        assert!(matches!(edge_direction(pos2(997.0, 597.0), r), Some(Dir::SouthEast)));
        assert!(edge_direction(pos2(500.0, 300.0), r).is_none());
        assert!(edge_direction(pos2(7.0, 300.0), r).is_none());
        assert!(edge_direction(pos2(-1.0, 300.0), r).is_none());
    }
}
