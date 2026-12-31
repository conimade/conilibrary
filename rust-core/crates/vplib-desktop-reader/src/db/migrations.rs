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
pub const CURRENT_VERSION: i64 = 2;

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
            1 => run_migration_v1_to_v2(conn)?,
            other => return Err(DbError::UnsupportedSchema(other)),
        }
        version += 1;
    }
    Ok(version)
}

/// v1 -> v2: add nullable `books.shelf_slot`. Older databases created before
/// this column existed receive NULL (automatic placement). The column check
/// makes the upgrade idempotent for databases whose `books` table was created
/// from the current CREATE TABLE statement.
fn run_migration_v1_to_v2(conn: &mut Connection) -> Result<(), DbError> {
    let tx = conn.transaction()?;
    let mut stmt = tx
        .prepare("PRAGMA table_info(`books`)")
        .map_err(|source| DbError::Migration { from: 1, to: 2, source })?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|source| DbError::Migration { from: 1, to: 2, source })?;
    let mut has_shelf_slot = false;
    for column in rows {
        if column.map_err(|source| DbError::Migration { from: 1, to: 2, source })? == "shelf_slot" {
            has_shelf_slot = true;
        }
    }
    drop(stmt);
    if !has_shelf_slot {
        tx.execute_batch(schema::ALTER_BOOKS_ADD_SHELF_SLOT_SQL)
            .map_err(|source| DbError::Migration { from: 1, to: 2, source })?;
    }
    tx.pragma_update(None, "user_version", 2_i64)
        .map_err(|source| DbError::Migration { from: 1, to: 2, source })?;
    tx.commit()
        .map_err(|source| DbError::Migration { from: 1, to: 2, source })?;
    Ok(())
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
