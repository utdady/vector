//! Keyboard shortcuts for the app shell.

use eframe::egui;

use super::{App, Screen};
use crate::ui;
use crate::ui::overlay::Overlay;

pub(crate) enum Action {
    Move(isize),
    Toggle,
    Goto(Screen),
    LogMetric,
    New,
    Enter,
    Schedule,
    Details,
    Search,
    Timer,
    Focus,
    Handoff,
    UndoDelete,
}

impl App {
    /// Single-key shortcuts only fire when no text field has focus, so typing never triggers
    /// them. Ctrl/Cmd+K is a chord, so it works from inside a text field too.
    pub(crate) fn handle_keys(&mut self, ctx: &egui::Context) {
        if !matches!(self.overlay, Overlay::None) {
            return;
        }
        let typing = ctx.wants_keyboard_input();
        // Focus mode is a 320×400 My Day window — handoff UI does not fit; button is hidden too.
        let handoff_ok = matches!(self.screen, Screen::Today | Screen::Goals) && !self.focus_mode;
        let mut actions = Vec::new();
        ctx.input(|i| {
            use egui::Key;
            let plain = !typing && !i.modifiers.command && !i.modifiers.alt;
            if plain {
                if i.key_pressed(Key::J) || i.key_pressed(Key::ArrowDown) {
                    actions.push(Action::Move(1));
                }
                if i.key_pressed(Key::K) || i.key_pressed(Key::ArrowUp) {
                    actions.push(Action::Move(-1));
                }
                if i.key_pressed(Key::Space) {
                    actions.push(Action::Toggle);
                }
                if i.key_pressed(Key::L) {
                    actions.push(Action::LogMetric);
                }
                if i.key_pressed(Key::N) {
                    actions.push(Action::New);
                }
                if i.key_pressed(Key::S) {
                    actions.push(Action::Schedule);
                }
                if i.key_pressed(Key::D) {
                    actions.push(Action::Details);
                }
                if i.key_pressed(Key::T) {
                    actions.push(Action::Timer);
                }
                if i.key_pressed(Key::F) {
                    actions.push(Action::Focus);
                }
                if handoff_ok && i.key_pressed(Key::H) {
                    actions.push(Action::Handoff);
                }
                for (key, screen) in [
                    (Key::Num1, Screen::Dashboard),
                    (Key::Num2, Screen::Inbox),
                    (Key::Num3, Screen::Today),
                    (Key::Num4, Screen::Goals),
                    (Key::Num5, Screen::Data),
                    (Key::Num6, Screen::Settings),
                ] {
                    if i.key_pressed(key) {
                        actions.push(Action::Goto(screen));
                    }
                }
            }
        });
        // Consumed so the overlay opened this frame doesn't also see Enter and close itself.
        if !typing && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
            actions.push(Action::Enter);
        }
        // Consumed, so a focused text field doesn't also handle it (Ctrl+K deletes to end of line).
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::K)) {
            actions.push(Action::Search);
        }
        // Ctrl/Cmd+, opens Settings (works while typing, like search).
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Comma)) {
            actions.push(Action::Goto(Screen::Settings));
        }
        // Ctrl/Cmd+Z restores a recently deleted task while not typing in a text field.
        if !typing
            && self.undo_delete.is_some()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z))
        {
            actions.push(Action::UndoDelete);
        }
        for a in actions {
            match a {
                Action::Move(d) => self.move_selection(d),
                Action::Toggle => self.toggle_selected(),
                Action::Goto(s) => {
                    if self.focus_mode && s != Screen::Today {
                        self.set_focus_mode(ctx, false);
                    }
                    self.goto(s);
                }
                Action::LogMetric => self.overlay = Overlay::LogMetric(ui::overlay::LogMetricState::new()),
                Action::New => self.new_item(),
                Action::Enter => self.enter_selected(),
                Action::Schedule => self.schedule_selected(),
                Action::Details => self.details_selected(),
                Action::Search => self.overlay = Overlay::Search(ui::overlay::SearchState::new()),
                Action::Timer => self.toggle_timer(),
                Action::Focus => self.set_focus_mode(ctx, !self.focus_mode),
                Action::Handoff => {
                    self.overlay = Overlay::Handoff(ui::handoff::HandoffState::open(self));
                }
                Action::UndoDelete => self.undo_delete_task(),
            }
        }
    }
}
