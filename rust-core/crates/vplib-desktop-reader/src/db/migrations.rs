//! Incremental lossless SQLite migrations keyed by `PRAGMA user_version`.
//!
//! Safety policy (AGENTS.md §1.1, T38 approved plan):
//! * never issue `DROP TABLE` / `TRUNCATE` or overwrite the database file;
//! * upgrades only apply additive statements (`CREATE ... IF NOT EXISTS`,
//!   future `ALTER TABLE ... ADD COLUMN ... DEFAULT ...`) with safe defaults;
//! * the schema version is advanced inside the same transaction as the DDL,
//!   so a partial or failed migration rolls back completely;
//! * databases created by a newer build are refused instead of downgraded.

use rusqlite::Connection;

use super::schema;
use super::DbError;

/// Latest schema version this build can open and migrate to.
pub const CURRENT_VERSION: i64 = 1;

pub(super) fn read_user_version(conn: &Connection) -> Result<i64, DbError> {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(Into::into)
}

/// Applies every pending migration in order and returns the resulting version.
pub(super) fn apply_pending_migrations(conn: &mut Connection) -> Result<i64, DbError> {
    let mut version = read_user_version(conn)?;
    if version < 0 {
        return Err(DbError::UnsupportedSchema(version));
    }
    while version < CURRENT_VERSION {
        match version {
            0 => run_migration(conn, 0, 1, schema::V1_SCHEMA_STATEMENTS)?,
            other => return Err(DbError::UnsupportedSchema(other)),
        }
        version += 1;
    }
    Ok(version)
}

fn run_migration(
    conn: &mut Connection,
    from: i64,
    to: i64,
    statements: &[&str],
) -> Result<(), DbError> {
    let tx = conn.transaction()?;
    for statement in statements {
        tx.execute_batch(statement)
            .map_err(|source| DbError::Migration { from, to, source })?;
    }
    // `user_version` is validated against a fixed integer compiled into the
    // binary, never interpolated from a database-supplied string.
    tx.pragma_update(None, "user_version", to)
        .map_err(|source| DbError::Migration { from, to, source })?;
    tx.commit()
        .map_err(|source| DbError::Migration { from, to, source })?;
    Ok(())
}
