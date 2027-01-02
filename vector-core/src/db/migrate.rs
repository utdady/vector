//! Schema upgrades. Each step takes `BEGIN IMMEDIATE` and re-reads `user_version`.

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

fn schema_version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
}

/// Apply one schema step under a reserved write lock and skip if another opener already did it.
fn apply_sql_migration(conn: &Connection, target: i64, sql: &str) -> rusqlite::Result<()> {
    conn.execute_batch("BEGIN IMMEDIATE;")?;
    let result = (|| {
        if schema_version(conn)? >= target {
            return Ok(());
        }
        conn.execute_batch(&format!("{sql} PRAGMA user_version={target};"))
    })();
    match result {
        Ok(()) => conn.execute_batch("COMMIT;"),
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK;");
            Err(e)
        }
    }
}

fn apply_v17(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("BEGIN IMMEDIATE;")?;
    let result = (|| {
        if schema_version(conn)? >= 17 {
            return Ok(());
        }
        let has_token: i64 =
            conn.query_row("SELECT COUNT(*) FROM pragma_table_info('notification_log') WHERE name='token'", [], |r| {
                r.get(0)
            })?;
        if has_token == 0 {
            conn.execute_batch(SCHEMA_V17)?;
        }
        conn.execute_batch("PRAGMA user_version=17;")
    })();
    match result {
        Ok(()) => conn.execute_batch("COMMIT;"),
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK;");
            Err(e)
        }
    }
}

fn apply_v18(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("BEGIN IMMEDIATE;")?;
    let result = (|| {
        if schema_version(conn)? >= 18 {
            return Ok(());
        }
        let has_snooze: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('notification_log') WHERE name='snooze_token'",
            [],
            |r| r.get(0),
        )?;
        if has_snooze == 0 {
            conn.execute_batch(SCHEMA_V18)?;
        }
        conn.execute_batch("PRAGMA user_version=18;")
    })();
    match result {
        Ok(()) => conn.execute_batch("COMMIT;"),
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK;");
            Err(e)
        }
    }
}

fn migrate_v8(conn: &Connection) -> rusqlite::Result<()> {
    // Rebuild needs foreign_keys OFF before BEGIN (no-op inside a transaction).
    // BEGIN IMMEDIATE so two Vector processes cannot both rebuild on first launch.
    backup_pre_v8(conn)?;
    conn.execute_batch("PRAGMA foreign_keys=OFF;")?;
    conn.execute_batch("BEGIN IMMEDIATE;")?;
    let version = match schema_version(conn) {
        Ok(v) => v,
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK;");
            let _ = conn.execute_batch("PRAGMA foreign_keys=ON;");
            return Err(e);
        }
    };
    if version >= 8 {
        conn.execute_batch("COMMIT;")?;
        conn.execute_batch("PRAGMA foreign_keys=ON;")?;
        return Ok(());
    }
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
    loop {
        let version = schema_version(conn)?;
        if version >= LATEST_VERSION {
            break;
        }
        match version {
            0 => apply_sql_migration(conn, 1, SCHEMA_V1)?,
            1 => apply_sql_migration(conn, 2, SCHEMA_V2)?,
            2 => apply_sql_migration(conn, 3, SCHEMA_V3)?,
            3 => apply_sql_migration(conn, 4, SCHEMA_V4)?,
            4 => apply_sql_migration(conn, 5, SCHEMA_V5)?,
            5 => apply_sql_migration(conn, 6, SCHEMA_V6)?,
            6 => apply_sql_migration(conn, 7, SCHEMA_V7)?,
            7 => migrate_v8(conn)?,
            8 => apply_sql_migration(conn, 9, SCHEMA_V9)?,
            9 => apply_sql_migration(conn, 10, SCHEMA_V10)?,
            10 => apply_sql_migration(conn, 11, SCHEMA_V11)?,
            11 => apply_sql_migration(conn, 12, SCHEMA_V12)?,
            12 => apply_sql_migration(conn, 13, SCHEMA_V13)?,
            13 => apply_sql_migration(conn, 14, SCHEMA_V14)?,
            14 => apply_sql_migration(conn, 15, SCHEMA_V15)?,
            15 => apply_sql_migration(conn, 16, SCHEMA_V16)?,
            16 => apply_v17(conn)?,
            17 => apply_v18(conn)?,
            18 => apply_sql_migration(conn, 19, SCHEMA_V19)?,
            other => {
                return Err(rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_SCHEMA),
                    Some(format!("unsupported schema version {other}")),
                ));
            }
        }
    }
    if let Some(path) = conn.path().filter(|p| !p.is_empty()) {
        restrict_db_sidecars(Path::new(path));
    }
    Ok(())
}
