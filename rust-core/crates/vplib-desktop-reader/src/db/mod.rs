//! Desktop SQLite storage (`%LOCALAPPDATA%\ConiLibrary\library.db`).
//!
//! T38: creates a WAL-mode SQLite database whose `books`, `bookmarks`,
//! `notes`, `devices` and `sync_log` tables are column-for-column isomorphic
//! to the Android Room v1 schema, with explicit `PRAGMA user_version`
//! migrations, pre-migration `.bak` backups, transactional upgrades and
//! soft-delete-only mutations that append MessagePack `sync_log` tombstones.
//!
//! Safety guarantees (AGENTS.md §1):
//! * existing databases are integrity-checked before any migration;
//! * the current database is backed up to `<db>.bak` before upgrading;
//! * a newer schema version is refused untouched instead of downgraded;
//! * migrations run in one transaction and roll back completely on failure;
//! * no code path drops tables or physically deletes rows.

pub(crate) mod migrations;
pub(crate) mod schema;
pub(crate) mod sync_dao;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::Connection;

pub use migrations::CURRENT_VERSION;
pub use schema::{BookEntity, BookmarkEntity, NoteEntity};
pub use sync_dao::{book_to_sync_record, decode_book_envelope};

pub const APP_DATA_DIR: &str = "ConiLibrary";
pub const DB_FILE: &str = "library.db";

/// Errors returned by desktop storage operations.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("MessagePack encode error: {0}")]
    Encode(#[from] rmp_serde::encode::Error),
    #[error("MessagePack decode error: {0}")]
    Decode(#[from] rmp_serde::decode::Error),
    #[error("atomic file write error: {0}")]
    Atomic(#[from] vplib_sync::atomic_fs::AtomicFsError),
    #[error(
        "database schema version {found} is newer than supported version {supported}; refusing to modify it"
    )]
    NewerSchema { found: i64, supported: i64 },
    #[error("unsupported database schema version {0}")]
    UnsupportedSchema(i64),
    #[error("invalid or corrupt database: {0}")]
    InvalidDatabase(String),
    #[error("database integrity check failed: {0}")]
    Integrity(String),
    #[error("failed to create pre-migration database backup: {0}")]
    Backup(String),
    #[error("database migration from version {from} to {to} failed: {source}")]
    Migration {
        from: i64,
        to: i64,
        #[source]
        source: rusqlite::Error,
    },
    #[error("invalid sync envelope: {0}")]
    Envelope(String),
    #[error("sync record value out of range: {0}")]
    RecordRange(String),
    #[error("database could not enable WAL mode (journal_mode={0})")]
    WalUnavailable(String),
}

/// Default V2 shared database path:
/// `%LOCALAPPDATA%\ConiLibrary\shared\library_v2.db`.
pub fn default_db_path() -> PathBuf {
    vplib_common::db::default_shared_db_path()
}

/// Path of the pre-migration backup sibling (`library.db` -> `library.db.bak`).
pub fn backup_path_for(path: &Path) -> PathBuf {
    sibling_with_suffix(path, ".bak")
}

fn sibling_with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut raw = path.as_os_str().to_os_string();
    raw.push(suffix);
    PathBuf::from(raw)
}

/// A bookmark mutation queued while 2-second write deferral is active.
#[derive(Debug)]
pub(super) enum DeferredBookmarkWrite {
    Upsert {
        bookmark: BookmarkEntity,
        device_id: String,
        logged_at: i64,
    },
    SoftDelete {
        bookmark_id: String,
        device_id: String,
        now_ms: i64,
    },
}

/// Opened desktop library database.
#[derive(Debug)]
pub struct Database {
    pub(super) conn: Connection,
    path: PathBuf,
    pub(super) defer_bookmark_writes: bool,
    pub(super) pending_bookmark_writes: Vec<DeferredBookmarkWrite>,
}

impl Database {
    /// Opens (creating if needed) the database at `path`, verifies existing
    /// files, backs up before migration and enforces WAL mode.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, DbError> {
        let path = path.as_ref().to_path_buf();
        let existed_nonempty = match fs::metadata(&path) {
            Ok(meta) => meta.len() > 0,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
            Err(err) => return Err(err.into()),
        };

        if existed_nonempty {
            probe_existing_database(&path)?;
        }

        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }

        let mut conn = Connection::open(&path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        // Per-connection foreign-key enforcement and durable WAL commits.
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;

        let version = migrations::read_user_version(&conn)?;
        if version > migrations::CURRENT_VERSION {
            return Err(DbError::NewerSchema {
                found: version,
                supported: migrations::CURRENT_VERSION,
            });
        }
        if version < migrations::CURRENT_VERSION {
            if existed_nonempty {
                create_pre_migration_backup(&conn, &path)?;
            }
            migrations::apply_pending_migrations(&mut conn)?;
        }
        enable_wal_mode(&conn)?;
        Ok(Self {
            conn,
            path,
            defer_bookmark_writes: false,
            pending_bookmark_writes: Vec::new(),
        })
    }

    /// Opens the default shared V2 database, first migrating a legacy V1
    /// database losslessly when present and the shared V2 file does not exist.
    pub fn open_default() -> Result<Self, DbError> {
        let v1 = vplib_common::db::default_v1_db_path();
        let backup = vplib_common::db::default_v1_backup_path();
        let v2 = default_db_path();
        let v2_exists = fs::metadata(&v2)
            .map(|meta| meta.is_file() && meta.len() > 0)
            .unwrap_or(false);
        let v1_exists = fs::metadata(&v1)
            .map(|meta| meta.is_file() && meta.len() > 0)
            .unwrap_or(false);
        if !v2_exists && v1_exists {
            vplib_common::db::migrate_v1_database(&v1, &v2, &backup)
                .map_err(|err| DbError::InvalidDatabase(err.to_string()))?;
        }
        Self::open(v2)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Reads the current `PRAGMA user_version`.
    pub fn schema_version(&self) -> Result<i64, DbError> {
        migrations::read_user_version(&self.conn)
    }

    /// Enables 2-second debounced bookmark writes (used by ConiReader).
    pub fn begin_deferred_bookmark_writes(&mut self) {
        self.defer_bookmark_writes = true;
    }

    /// True when bookmark writes are queued waiting for the debounce flush.
    pub fn has_pending_bookmark_writes(&self) -> bool {
        !self.pending_bookmark_writes.is_empty()
    }

    /// Flushes queued bookmark writes to SQLite in chronological order.
    pub fn flush_deferred_bookmark_writes(&mut self) -> Result<usize, DbError> {
        let pending = std::mem::take(&mut self.pending_bookmark_writes);
        let count = pending.len();
        for write in pending {
            match write {
                DeferredBookmarkWrite::Upsert {
                    bookmark,
                    device_id,
                    logged_at,
                } => {
                    self.apply_upsert_bookmark(&bookmark, &device_id, logged_at)?;
                }
                DeferredBookmarkWrite::SoftDelete {
                    bookmark_id,
                    device_id,
                    now_ms,
                } => {
                    self.apply_soft_delete_bookmark(&bookmark_id, &device_id, now_ms)?;
                }
            }
        }
        Ok(count)
    }
}

fn probe_existing_database(path: &Path) -> Result<(), DbError> {
    let probe = Connection::open(path)
        .map_err(|err| DbError::InvalidDatabase(err.to_string()))?;
    let _ = probe.busy_timeout(Duration::from_secs(5));
    let version: i64 = probe
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|err| DbError::InvalidDatabase(err.to_string()))?;
    if version > migrations::CURRENT_VERSION {
        return Err(DbError::NewerSchema {
            found: version,
            supported: migrations::CURRENT_VERSION,
        });
    }
    if version < 0 {
        return Err(DbError::UnsupportedSchema(version));
    }
    verify_integrity(&probe)
}

fn verify_integrity(conn: &Connection) -> Result<(), DbError> {
    let mut stmt = conn
        .prepare("PRAGMA integrity_check")
        .map_err(|err| DbError::InvalidDatabase(err.to_string()))?;
    let mut rows = stmt
        .query([])
        .map_err(|err| DbError::InvalidDatabase(err.to_string()))?;
    let mut problems = Vec::new();
    while let Some(row) = rows
        .next()
        .map_err(|err| DbError::InvalidDatabase(err.to_string()))?
    {
        let value: String = row
            .get(0)
            .map_err(|err| DbError::InvalidDatabase(err.to_string()))?;
        problems.push(value);
    }
    if problems.len() == 1 && problems[0].eq_ignore_ascii_case("ok") {
        Ok(())
    } else {
        Err(DbError::Integrity(if problems.is_empty() {
            "PRAGMA integrity_check returned no rows".to_owned()
        } else {
            problems.join("; ")
        }))
    }
}

/// Creates a consistent snapshot of the pre-migration database in
/// `<db>.migrate-backup.tmp`, validates it, then stores it durably as
/// `<db>.bak` through the shared crash-safe atomic writer.
fn create_pre_migration_backup(conn: &Connection, path: &Path) -> Result<(), DbError> {
    let temp_backup = sibling_with_suffix(path, ".migrate-backup.tmp");
    if temp_backup.exists() {
        fs::remove_file(&temp_backup).map_err(|err| {
            DbError::Backup(format!(
                "could not clear stale backup temp {}: {err}",
                temp_backup.display()
            ))
        })?;
    }
    let temp_str = temp_backup.to_str().ok_or_else(|| {
        DbError::Backup(format!(
            "backup path is not valid UTF-8: {}",
            temp_backup.display()
        ))
    })?;
    if let Err(err) = conn.execute("VACUUM INTO ?1", [temp_str]) {
        let _ = fs::remove_file(&temp_backup);
        return Err(DbError::Backup(format!("VACUUM INTO failed: {err}")));
    }

    let backup_result = (|| -> Result<(), DbError> {
        let verify = Connection::open(&temp_backup)
            .map_err(|err| DbError::Backup(format!("could not open backup: {err}")))?;
        verify_integrity(&verify)
            .map_err(|err| DbError::Backup(format!("backup integrity check failed: {err}")))?;
        drop(verify);
        let bytes = fs::read(&temp_backup)?;
        let final_backup = backup_path_for(path);
        vplib_sync::atomic_fs::atomic_write(&final_backup, &bytes)
            .map_err(|err| DbError::Backup(format!("atomic backup write failed: {err}")))?;
        Ok(())
    })();
    let _ = fs::remove_file(&temp_backup);
    backup_result
}

fn enable_wal_mode(conn: &Connection) -> Result<(), DbError> {
    let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(DbError::WalUnavailable(mode));
    }
    conn.execute_batch("PRAGMA synchronous = NORMAL;")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    fn temp_db_path() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join(APP_DATA_DIR)
            .join(DB_FILE);
        (dir, path)
    }

    fn table_names(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
            .unwrap();
        let rows = stmt.query_map([], |row| row.get::<_, String>(0)).unwrap();
        rows.map(Result::unwrap).collect()
    }

    fn index_names(conn: &Connection, table: &str) -> Vec<String> {
        let sql = format!("PRAGMA index_list(`{table}`)");
        let mut stmt = conn.prepare(&sql).unwrap();
        let rows = stmt.query_map([], |row| row.get::<_, String>(1)).unwrap();
        let mut names: Vec<String> = rows
            .map(Result::unwrap)
            .filter(|name| !name.starts_with("sqlite_autoindex_"))
            .collect();
        names.sort();
        names
    }

    fn table_info(conn: &Connection, table: &str) -> Vec<(String, String, i64, i64)> {
        let sql = format!("PRAGMA table_info(`{table}`)");
        let mut stmt = conn.prepare(&sql).unwrap();
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(5)?,
                ))
            })
            .unwrap();
        rows.map(Result::unwrap).collect()
    }

    fn assert_columns(
        conn: &Connection,
        table: &str,
        expected: &[(&str, &str, i64, i64)],
    ) {
        let actual = table_info(conn, table);
        let actual: Vec<(&str, &str, i64, i64)> = actual
            .iter()
            .map(|(name, ty, notnull, pk)| (name.as_str(), ty.as_str(), *notnull, *pk))
            .collect();
        assert_eq!(actual, expected, "columns of {table}");
    }

    fn assert_schema_matches_room_v2(conn: &Connection) {
        assert_eq!(
            table_names(conn),
            vec!["bookmarks", "books", "devices", "notes", "sync_log"]
        );

        assert_columns(
            conn,
            "books",
            &[
                ("book_id", "INTEGER", 1, 1),
                ("title", "TEXT", 1, 0),
                ("author", "TEXT", 1, 0),
                ("category_id", "INTEGER", 1, 0),
                ("zone", "TEXT", 1, 0),
                ("category_color_hex", "TEXT", 1, 0),
                ("spine_width_mm", "INTEGER", 1, 0),
                ("spine_height_mm", "INTEGER", 1, 0),
                ("progress", "REAL", 1, 0),
                ("chapter_index", "INTEGER", 1, 0),
                ("char_offset", "INTEGER", 1, 0),
                ("status", "TEXT", 1, 0),
                ("is_pinned", "INTEGER", 1, 0),
                ("content_hash", "TEXT", 1, 0),
                ("source_device", "TEXT", 1, 0),
                ("cover_path", "TEXT", 0, 0),
                ("imported_at", "INTEGER", 1, 0),
                ("updated_at", "INTEGER", 1, 0),
                ("is_deleted", "INTEGER", 1, 0),
                ("deleted_at", "INTEGER", 0, 0),
                ("sync_version", "INTEGER", 1, 0),
                ("shelf_slot", "INTEGER", 0, 0),
            ],
        );
        assert_columns(
            conn,
            "bookmarks",
            &[
                ("bookmark_id", "TEXT", 1, 1),
                ("book_id", "INTEGER", 1, 0),
                ("chapter_index", "INTEGER", 1, 0),
                ("char_offset", "INTEGER", 1, 0),
                ("excerpt", "TEXT", 1, 0),
                ("created_at", "INTEGER", 1, 0),
                ("updated_at", "INTEGER", 1, 0),
                ("is_deleted", "INTEGER", 1, 0),
                ("deleted_at", "INTEGER", 0, 0),
                ("sync_version", "INTEGER", 1, 0),
            ],
        );
        assert_columns(
            conn,
            "notes",
            &[
                ("note_id", "TEXT", 1, 1),
                ("book_id", "INTEGER", 1, 0),
                ("chapter_index", "INTEGER", 1, 0),
                ("start_char_offset", "INTEGER", 1, 0),
                ("end_char_offset", "INTEGER", 1, 0),
                ("style_type", "TEXT", 1, 0),
                ("selected_text", "TEXT", 1, 0),
                ("note_text", "TEXT", 1, 0),
                ("created_at", "INTEGER", 1, 0),
                ("updated_at", "INTEGER", 1, 0),
                ("is_deleted", "INTEGER", 1, 0),
                ("deleted_at", "INTEGER", 0, 0),
                ("sync_version", "INTEGER", 1, 0),
            ],
        );
        assert_columns(
            conn,
            "devices",
            &[
                ("device_id", "TEXT", 1, 1),
                ("device_name", "TEXT", 1, 0),
                ("device_type", "TEXT", 1, 0),
                ("ip_address", "TEXT", 1, 0),
                ("port", "INTEGER", 1, 0),
                ("cert_fp", "TEXT", 1, 0),
                ("trusted", "INTEGER", 1, 0),
                ("last_seen_at", "INTEGER", 1, 0),
                ("updated_at", "INTEGER", 1, 0),
                ("is_deleted", "INTEGER", 1, 0),
                ("deleted_at", "INTEGER", 0, 0),
            ],
        );
        assert_columns(
            conn,
            "sync_log",
            &[
                ("log_id", "INTEGER", 1, 1),
                ("entity_type", "TEXT", 1, 0),
                ("entity_id", "TEXT", 1, 0),
                ("operation", "TEXT", 1, 0),
                ("payload_msgpack", "BLOB", 1, 0),
                ("device_id", "TEXT", 1, 0),
                ("created_at", "INTEGER", 1, 0),
                ("synced", "INTEGER", 1, 0),
            ],
        );

        assert_eq!(
            index_names(conn, "books"),
            vec![
                "index_books_category_id",
                "index_books_content_hash",
                "index_books_is_deleted",
                "index_books_updated_at",
            ]
        );
        assert_eq!(
            index_names(conn, "bookmarks"),
            vec![
                "index_bookmarks_book_id",
                "index_bookmarks_is_deleted",
                "index_bookmarks_updated_at",
            ]
        );
        assert_eq!(
            index_names(conn, "notes"),
            vec![
                "index_notes_book_id",
                "index_notes_is_deleted",
                "index_notes_updated_at",
            ]
        );
        assert_eq!(
            index_names(conn, "devices"),
            vec!["index_devices_is_deleted", "index_devices_updated_at"]
        );
        assert_eq!(
            index_names(conn, "sync_log"),
            vec![
                "index_sync_log_created_at",
                "index_sync_log_entity_type_entity_id",
                "index_sync_log_synced",
            ]
        );

        for table in ["bookmarks", "notes"] {
            let sql = format!("PRAGMA foreign_key_list(`{table}`)");
            let mut stmt = conn.prepare(&sql).unwrap();
            let fks: Vec<(String, String, String, String, String)> = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                    ))
                })
                .unwrap()
                .map(Result::unwrap)
                .collect();
            assert_eq!(
                fks,
                vec![(
                    "books".to_owned(),
                    "book_id".to_owned(),
                    "book_id".to_owned(),
                    "NO ACTION".to_owned(),
                    "NO ACTION".to_owned()
                )],
                "foreign key of {table}"
            );
        }
    }

    #[test]
    fn default_db_path_uses_localappdata_conilibrary_shared_v2_db() {
        let path = default_db_path();
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some(vplib_common::SHARED_DB_FILE_NAME)
        );
        assert_eq!(
            path.parent()
                .and_then(|parent| parent.file_name())
                .and_then(|name| name.to_str()),
            Some(vplib_common::db::SHARED_DIR)
        );
        assert_eq!(
            path.parent()
                .and_then(|parent| parent.parent())
                .and_then(|parent| parent.file_name())
                .and_then(|name| name.to_str()),
            Some(APP_DATA_DIR)
        );
    }

    #[test]
    fn new_database_enables_wal_and_matches_room_v2_schema() {
        let (_dir, path) = temp_db_path();
        let db = Database::open(&path).unwrap();
        assert_eq!(db.path(), path.as_path());
        assert_eq!(db.schema_version().unwrap(), CURRENT_VERSION);
        let journal: String = db
            .connection()
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(journal.to_ascii_lowercase(), "wal");
        assert_eq!(db.schema_version().unwrap(), CURRENT_VERSION);
        assert_schema_matches_room_v2(db.connection());
        // Fresh creation needs no migration backup.
        assert!(!backup_path_for(&path).exists());

        db.connection()
            .execute(
                "INSERT INTO books (book_id, title, author, category_id, zone, category_color_hex, spine_width_mm, spine_height_mm, progress, chapter_index, char_offset, status, is_pinned, content_hash, source_device, cover_path, imported_at, updated_at, is_deleted, deleted_at, sync_version) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
                params![1_i64, "保留下来的书", "作者", 5_i64, "B", "#0EA5E9", 30_i64, 210_i64, 12.5_f64, 1_i64, 42_i64, "READING", 1_i64, "hash-1", "desktop-coni", Option::<String>::None, 100_i64, 200_i64, 0_i64, Option::<i64>::None, 1_i64],
            )
            .unwrap();
        drop(db);

        // Reopening a current-version database must not create a backup or
        // modify the recorded row.
        let reopened = Database::open(&path).unwrap();
        assert_eq!(reopened.schema_version().unwrap(), CURRENT_VERSION);
        assert!(!backup_path_for(&path).exists());
        let book = reopened.load_book(1).unwrap().unwrap();
        assert_eq!(book.title, "保留下来的书");
        assert_eq!(book.progress, 12.5);
        assert_eq!(book.updated_at, 200);
        assert_eq!(book.sync_version, 1);
    }

    #[test]
    fn existing_user_version_zero_database_is_backed_up_then_migrated_losslessly() {
        let (_dir, path) = temp_db_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(super::schema::CREATE_BOOKS_SQL).unwrap();
            conn.execute(
                "INSERT INTO books (book_id, title, author, category_id, zone, category_color_hex, spine_width_mm, spine_height_mm, progress, chapter_index, char_offset, status, is_pinned, content_hash, source_device, cover_path, imported_at, updated_at, is_deleted, deleted_at, sync_version) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
                params![7_i64, "旧版本遗留书籍", "旧作者", 2_i64, "A", "#D97706", 28_i64, 210_i64, 55.0_f64, 3_i64, 99_i64, "READING", 1_i64, "hash-legacy", "android-old", Some("legacy.webp"), 1_600_000_000_000_i64, 1_600_000_000_500_i64, 0_i64, Option::<i64>::None, 4_i64],
            )
            .unwrap();
            assert_eq!(
                conn.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                    .unwrap(),
                0
            );
        }

        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), CURRENT_VERSION);
        assert_schema_matches_room_v2(db.connection());
        let journal: String = db
            .connection()
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(journal.to_ascii_lowercase(), "wal");

        let migrated = db.load_book(7).unwrap().unwrap();
        assert_eq!(migrated.title, "旧版本遗留书籍");
        assert_eq!(migrated.author, "旧作者");
        assert_eq!(migrated.category_id, 2);
        assert_eq!(migrated.progress, 55.0);
        assert_eq!(migrated.chapter_index, 3);
        assert_eq!(migrated.char_offset, 99);
        assert_eq!(migrated.cover_path.as_deref(), Some("legacy.webp"));
        assert_eq!(migrated.imported_at, 1_600_000_000_000);
        assert_eq!(migrated.updated_at, 1_600_000_000_500);
        assert_eq!(migrated.sync_version, 4);

        let backup_path = backup_path_for(&path);
        assert!(backup_path.exists(), "pre-migration backup must exist");
        assert!(!sibling_with_suffix(&path, ".migrate-backup.tmp").exists());
        let backup_bytes_before_reopen = fs::read(&backup_path).unwrap();
        {
            let backup = Connection::open(&backup_path).unwrap();
            assert_eq!(
                backup
                    .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                    .unwrap(),
                0
            );
            assert_eq!(table_names(&backup), vec!["books"]);
            let title: String = backup
                .query_row("SELECT title FROM books WHERE book_id = 7", [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(title, "旧版本遗留书籍");
        }
        drop(db);

        // Reopening the migrated database is a no-op for backup creation.
        let reopened = Database::open(&path).unwrap();
        assert_eq!(reopened.schema_version().unwrap(), CURRENT_VERSION);
        assert_eq!(reopened.load_book(7).unwrap().unwrap().title, "旧版本遗留书籍");
        assert_eq!(fs::read(&backup_path).unwrap(), backup_bytes_before_reopen);
    }

    #[test]
    fn failed_migration_rolls_back_schema_changes_and_preserves_backup_and_rows() {
        let (_dir, path) = temp_db_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        {
            // Legacy table missing the v1 columns: creating the v1 indexes
            // below will fail inside the migration transaction.
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE books (book_id INTEGER PRIMARY KEY, title TEXT NOT NULL);
                 INSERT INTO books (book_id, title) VALUES (7, 'Legacy row');",
            )
            .unwrap();
            assert_eq!(
                conn.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                    .unwrap(),
                0
            );
        }

        let error = Database::open(&path).unwrap_err();
        assert!(
            matches!(error, DbError::Migration { from: 0, to: 1, .. }),
            "unexpected error: {error}"
        );

        // Original database must roll back completely: version 0, only the
        // legacy table and its row remain; no partially created v1 tables.
        let raw = Connection::open(&path).unwrap();
        assert_eq!(
            raw.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(table_names(&raw), vec!["books"]);
        let row: (i64, String) = raw
            .query_row("SELECT book_id, title FROM books", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(row, (7, "Legacy row".to_owned()));
        drop(raw);

        let backup_path = backup_path_for(&path);
        assert!(backup_path.exists(), "backup must survive failed migration");
        assert!(!sibling_with_suffix(&path, ".migrate-backup.tmp").exists());
        let backup = Connection::open(&backup_path).unwrap();
        assert_eq!(table_names(&backup), vec!["books"]);
        let backup_row: (i64, String) = backup
            .query_row("SELECT book_id, title FROM books", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(backup_row, (7, "Legacy row".to_owned()));
    }

    #[test]
    fn newer_schema_version_is_refused_without_touching_the_database() {
        let (_dir, path) = temp_db_path();
        {
            let db = Database::open(&path).unwrap();
            assert_eq!(db.schema_version().unwrap(), CURRENT_VERSION);
        }
        {
            let conn = Connection::open(&path).unwrap();
            conn.pragma_update(None, "user_version", 3_i64).unwrap();
        }
        let before = fs::read(&path).unwrap();
        let error = Database::open(&path).unwrap_err();
        assert!(
            matches!(
                error,
                DbError::NewerSchema {
                    found: 3,
                    supported: 2
                }
            ),
            "unexpected error: {error}"
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(!backup_path_for(&path).exists());
        assert!(!sibling_with_suffix(&path, ".migrate-backup.tmp").exists());
    }

    #[test]
    fn corrupt_database_file_is_rejected_without_creating_backup() {
        let (_dir, path) = temp_db_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let garbage = b"this is not a SQLite database file";
        fs::write(&path, garbage).unwrap();
        let error = Database::open(&path).unwrap_err();
        assert!(
            matches!(error, DbError::InvalidDatabase(_)),
            "unexpected error: {error}"
        );
        assert_eq!(fs::read(&path).unwrap(), garbage);
        assert!(!backup_path_for(&path).exists());
        assert!(!sibling_with_suffix(&path, ".migrate-backup.tmp").exists());
    }

    /// T-FV-14: non-destructive migration contract. A legacy user-version-0
    /// database carrying books, notes (with soft-deleted tombstones and char
    /// offsets) and bookmarks must upgrade to CURRENT_VERSION with every row,
    /// field and tombstone marker intact.
    #[test]
    fn migration_contract_preserves_books_notes_offsets_and_tombstones() {
        let (_dir, path) = temp_db_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(super::schema::CREATE_BOOKS_SQL).unwrap();
            conn.execute_batch(super::schema::CREATE_NOTES_SQL).unwrap();
            conn.execute_batch(super::schema::CREATE_BOOKMARKS_SQL).unwrap();
            conn.execute(
                "INSERT INTO books (book_id, title, author, category_id, zone, category_color_hex, spine_width_mm, spine_height_mm, progress, chapter_index, char_offset, status, is_pinned, content_hash, source_device, cover_path, imported_at, updated_at, is_deleted, deleted_at, sync_version) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
                params![9_i64, "迁移契约书籍", "契约作者", 5_i64, "B", "#0EA5E9", 30_i64, 210_i64, 73.25_f64, 4_i64, 1234_i64, "READING", 1_i64, "hash-contract", "android", Option::<String>::None, 1_700_000_000_000_i64, 1_700_000_000_500_i64, 0_i64, Option::<i64>::None, 6_i64],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO notes (note_id, book_id, chapter_index, start_char_offset, end_char_offset, style_type, selected_text, note_text, created_at, updated_at, is_deleted, deleted_at, sync_version) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params!["note-live", 9_i64, 4_i64, 100_i64, 140_i64, "HIGHLIGHT", "保留的划线", "笔记正文", 1_700_000_000_100_i64, 1_700_000_000_200_i64, 0_i64, Option::<i64>::None, 2_i64],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO notes (note_id, book_id, chapter_index, start_char_offset, end_char_offset, style_type, selected_text, note_text, created_at, updated_at, is_deleted, deleted_at, sync_version) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params!["note-tombstone", 9_i64, 2_i64, 20_i64, 30_i64, "WAVY", "已删除划线", "", 1_700_000_000_300_i64, 1_700_000_000_400_i64, 1_i64, Some(1_700_000_000_400_i64), 3_i64],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO bookmarks (bookmark_id, book_id, chapter_index, char_offset, excerpt, created_at, updated_at, is_deleted, deleted_at, sync_version) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params!["bm-1", 9_i64, 4_i64, 1234_i64, "书签摘录", 1_700_000_000_100_i64, 1_700_000_000_600_i64, 0_i64, Option::<i64>::None, 2_i64],
            )
            .unwrap();
        }

        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), CURRENT_VERSION);
        let conn = db.connection();
        let counts: (i64, i64, i64) = conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM books), (SELECT COUNT(*) FROM notes), (SELECT COUNT(*) FROM bookmarks)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(counts, (1, 2, 1), "row counts must be preserved");
        let book = db.load_book(9).unwrap().unwrap();
        assert_eq!(book.progress, 73.25);
        assert_eq!(book.char_offset, 1234);
        assert_eq!(book.sync_version, 6);
        let (live_deleted, live_start, live_end): (i64, i64, i64) = conn
            .query_row(
                "SELECT is_deleted, start_char_offset, end_char_offset FROM notes WHERE note_id = 'note-live'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!((live_deleted, live_start, live_end), (0, 100, 140));
        let (tomb_deleted, tomb_deleted_at, tomb_updated): (i64, Option<i64>, i64) = conn
            .query_row(
                "SELECT is_deleted, deleted_at, updated_at FROM notes WHERE note_id = 'note-tombstone'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(tomb_deleted, 1, "soft-delete tombstone must survive migration");
        assert_eq!(tomb_deleted_at, Some(1_700_000_000_400));
        assert_eq!(tomb_updated, 1_700_000_000_400);
        let bm_offset: i64 = conn
            .query_row(
                "SELECT char_offset FROM bookmarks WHERE bookmark_id = 'bm-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(bm_offset, 1234);
        drop(db);
        // Reopen is idempotent and does not touch rows.
        let reopened = Database::open(&path).unwrap();
        assert_eq!(reopened.load_book(9).unwrap().unwrap().title, "迁移契约书籍");
    }
}
