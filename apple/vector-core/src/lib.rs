//! Shared Vector core. The desktop binary still compiles these same modules itself.
//! Apple apps link this crate so Swift never opens SQLite directly.

#[path = "../../../src/db.rs"]
pub mod db;
#[path = "../../../src/models.rs"]
pub mod models;
#[path = "../../../src/notify.rs"]
pub mod notify;
#[path = "../../../src/quickadd.rs"]
pub mod quickadd;
#[path = "../../../src/recur.rs"]
pub mod recur;

/// Desktop session log. Apple builds keep the core quiet; failures return to Swift.
pub fn log_session(_event: &str, _detail: &str) {}
