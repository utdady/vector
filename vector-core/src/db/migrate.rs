//! Schema upgrades.

use std::path::Path;

use rusqlite::Connection;

use super::schema::*;
use super::{restrict_db_sidecars, restrict_private_file};

/// Copies an on-disk database to `<file>.bak-v<version>` before a schema upgrade touches it.
/// An existing backup for that version is kept, and in-memory databases are skipped.
fn backup_before_migrating(conn: &Connection, version: i64) -> rusqlite::Result<()> {
    let Some(path) = conn.path().filter(|p| !p.is_empty()) else { return Ok(()) };
    let backup = format!("{path}.bak-v{version}");
    if Path::new(&backup).exists() {
        return Ok(());
    }
    conn.execute("VACUUM INTO ?1", [backup.as_str()])?;
    restrict_private_file(Path::new(&backup));
    Ok(())
}

/// One-time named backup before the v8 tasks rebuild (`vector.db.pre-v8`).
fn backup_pre_v8(conn: &Connection) -> rusqlite::Result<()> {
    let Some(path) = conn.path().filter(|p| !p.is_empty()) else { return Ok(()) };
    let backup = format!("{path}.pre-v8");
    if Path::new(&backup).exists() {
        return Ok(());
    }
    conn.execute("VACUUM INTO ?1", [backup.as_str()])?;
    restrict_private_file(Path::new(&backup));
    Ok(())
}

/// Bring `conn` from its current `user_version` up to [`LATEST_VERSION`].
pub(super) fn migrate(conn: &Connection, version: i64) -> rusqlite::Result<()> {
    if (1..LATEST_VERSION).contains(&version) {
        backup_before_migrating(conn, version)?;
    }
    if version < 1 {
        conn.execute_batch(&format!("BEGIN; {SCHEMA_V1} PRAGMA user_version=1; COMMIT;"))?;
    }
    if version < 2 {
        conn.execute_batch(&format!("BEGIN; {SCHEMA_V2} PRAGMA user_version=2; COMMIT;"))?;
    }
    if version < 3 {
        conn.execute_batch(&format!("BEGIN; {SCHEMA_V3} PRAGMA user_version=3; COMMIT;"))?;
    }
    if version < 4 {
        conn.execute_batch(&format!("BEGIN; {SCHEMA_V4} PRAGMA user_version=4; COMMIT;"))?;
    }
    if version < 5 {
        conn.execute_batch(&format!("BEGIN; {SCHEMA_V5} PRAGMA user_version=5; COMMIT;"))?;
    }
    if version < 6 {
        conn.execute_batch(&format!("BEGIN; {SCHEMA_V6} PRAGMA user_version=6; COMMIT;"))?;
    }
    if version < 7 {
        conn.execute_batch(&format!("BEGIN; {SCHEMA_V7} PRAGMA user_version=7; COMMIT;"))?;
    }
    if version < 8 {
        // Rebuild needs foreign_keys OFF before BEGIN (no-op inside a transaction).
        // BEGIN IMMEDIATE so two Vector processes cannot both rebuild on first launch.
        backup_pre_v8(conn)?;
        conn.execute_batch("PRAGMA foreign_keys=OFF;")?;
        conn.execute_batch("BEGIN IMMEDIATE;")?;
        if let Err(e) = conn.execute_batch(&format!("{SCHEMA_V8} PRAGMA user_version=8;")) {
            let _ = conn.execute_batch("ROLLBACK;");
            let _ = conn.execute_batch("PRAGMA foreign_keys=ON;");
            return Err(e);
        }
        let bad: i64 = match conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)) {
            Ok(n) => n,
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK;");
                let _ = conn.execute_batch("PRAGMA foreign_keys=ON;");
                return Err(e);
            }
        };
        if bad > 0 {
            let _ = conn.execute_batch("ROLLBACK;");
            let _ = conn.execute_batch("PRAGMA foreign_keys=ON;");
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT),
                Some(format!("v8 migration left {bad} foreign key violation(s)")),
            ));
        }
        conn.execute_batch("COMMIT;")?;
        conn.execute_batch("PRAGMA foreign_keys=ON;")?;
    }
    if version < 9 {
        conn.execute_batch(&format!("BEGIN; {SCHEMA_V9} PRAGMA user_version=9; COMMIT;"))?;
    }
    if version < 10 {
        conn.execute_batch(&format!("BEGIN; {SCHEMA_V10} PRAGMA user_version=10; COMMIT;"))?;
    }
    if version < 11 {
        conn.execute_batch(&format!("BEGIN; {SCHEMA_V11} PRAGMA user_version=11; COMMIT;"))?;
    }
    if version < 12 {
        conn.execute_batch(&format!("BEGIN; {SCHEMA_V12} PRAGMA user_version=12; COMMIT;"))?;
    }
    if version < 13 {
        conn.execute_batch(&format!("BEGIN; {SCHEMA_V13} PRAGMA user_version=13; COMMIT;"))?;
    }
    if version < 14 {
        conn.execute_batch(&format!("BEGIN; {SCHEMA_V14} PRAGMA user_version=14; COMMIT;"))?;
    }
    if version < 15 {
        conn.execute_batch(&format!("BEGIN; {SCHEMA_V15} PRAGMA user_version=15; COMMIT;"))?;
    }
    if version < 16 {
        conn.execute_batch(&format!("BEGIN; {SCHEMA_V16} PRAGMA user_version=16; COMMIT;"))?;
    }
    if version < 17 {
        let has_token: i64 =
            conn.query_row("SELECT COUNT(*) FROM pragma_table_info('notification_log') WHERE name='token'", [], |r| {
                r.get(0)
            })?;
        if has_token == 0 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V17} PRAGMA user_version=17; COMMIT;"))?;
        } else {
            conn.execute_batch("PRAGMA user_version=17;")?;
        }
    }
    if version < 18 {
        let has_snooze: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('notification_log') WHERE name='snooze_token'",
            [],
            |r| r.get(0),
        )?;
        if has_snooze == 0 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V18} PRAGMA user_version=18; COMMIT;"))?;
        } else {
            conn.execute_batch("PRAGMA user_version=18;")?;
        }
    }
    if let Some(path) = conn.path().filter(|p| !p.is_empty()) {
        restrict_db_sidecars(Path::new(path));
    }
    Ok(())
}
