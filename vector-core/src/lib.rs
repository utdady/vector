//! Shared Vector core used by the desktop app, Apple FFI, and Android JNI.

use std::sync::OnceLock;

pub mod agent;
pub mod db;
pub mod models;
pub mod notify;
pub mod quickadd;
pub mod recur;
pub mod timer;

static SESSION_LOGGER: OnceLock<fn(&str, &str)> = OnceLock::new();

/// Desktop registers its sessions.log writer. Mobile builds leave this unset.
pub fn set_session_logger(logger: fn(&str, &str)) {
    let _ = SESSION_LOGGER.set(logger);
}

/// Session log hook used by the storage layer. No-op until [`set_session_logger`].
pub fn log_session(event: &str, detail: &str) {
    if let Some(logger) = SESSION_LOGGER.get() {
        logger(event, detail);
    }
}
