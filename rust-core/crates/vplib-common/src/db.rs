//! Multi-process SQLite access layer (WAL) and lossless V1.x -> V2.0 migration.

pub mod settings;

use std::env;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OpenFlags};
use url::Url;

use crate::constants::{
    SHARED_DB_FILE_NAME, V1_BACKUP_FILE_NAME, V1_DB_FILE_NAME,
};
use crate::errors::{CommonError, CommonResult, ErrorCode};

/// App data directory under the user's local data directory.
pub const APP_DATA_DIR: &str = "ConiLibrary";
/// Sub-directory for shared V2 databases.
pub const SHARED_DIR: &str = "shared";
/// Current V2 schema version stored in `PRAGMA user_version`.
pub const SCHEMA_VERSION: i64 = 1;

const V2_SCHEMA_STATEMENTS: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS `books` (`book_id` INTEGER NOT NULL, `title` TEXT NOT NULL, `author` TEXT NOT NULL, `category_id` INTEGER NOT NULL, `zone` TEXT NOT NULL, `category_color_hex` TEXT NOT NULL, `spine_width_mm` INTEGER NOT NULL, `spine_height_mm` INTEGER NOT NULL, `progress` REAL NOT NULL, `chapter_index` INTEGER NOT NULL, `char_offset` INTEGER NOT NULL, `status` TEXT NOT NULL, `is_pinned` INTEGER NOT NULL, `content_hash` TEXT NOT NULL, `source_device` TEXT NOT NULL, `cover_path` TEXT, `imported_at` INTEGER NOT NULL, `updated_at` INTEGER NOT NULL, `is_deleted` INTEGER NOT NULL, `deleted_at` INTEGER, `sync_version` INTEGER NOT NULL, PRIMARY KEY(`book_id`))",
    "CREATE TABLE IF NOT EXISTS `bookmarks` (`bookmark_id` TEXT NOT NULL, `book_id` INTEGER NOT NULL, `chapter_index` INTEGER NOT NULL, `char_offset` INTEGER NOT NULL, `excerpt` TEXT NOT NULL, `created_at` INTEGER NOT NULL, `updated_at` INTEGER NOT NULL, `is_deleted` INTEGER NOT NULL, `deleted_at` INTEGER, `sync_version` INTEGER NOT NULL, PRIMARY KEY(`bookmark_id`), FOREIGN KEY(`book_id`) REFERENCES `books`(`book_id`) ON UPDATE NO ACTION ON DELETE NO ACTION )",
    "CREATE TABLE IF NOT EXISTS `notes` (`note_id` TEXT NOT NULL, `book_id` INTEGER NOT NULL, `chapter_index` INTEGER NOT NULL, `start_char_offset` INTEGER NOT NULL, `end_char_offset` INTEGER NOT NULL, `style_type` TEXT NOT NULL, `selected_text` TEXT NOT NULL, `note_text` TEXT NOT NULL, `created_at` INTEGER NOT NULL, `updated_at` INTEGER NOT NULL, `is_deleted` INTEGER NOT NULL, `deleted_at` INTEGER, `sync_version` INTEGER NOT NULL, PRIMARY KEY(`note_id`), FOREIGN KEY(`book_id`) REFERENCES `books`(`book_id`) ON UPDATE NO ACTION ON DELETE NO ACTION )",
    "CREATE TABLE IF NOT EXISTS `devices` (`device_id` TEXT NOT NULL, `device_name` TEXT NOT NULL, `device_type` TEXT NOT NULL, `ip_address` TEXT NOT NULL, `port` INTEGER NOT NULL, `cert_fp` TEXT NOT NULL, `trusted` INTEGER NOT NULL, `last_seen_at` INTEGER NOT NULL, `updated_at` INTEGER NOT NULL, `is_deleted` INTEGER NOT NULL, `deleted_at` INTEGER, PRIMARY KEY(`device_id`))",
    "CREATE TABLE IF NOT EXISTS `sync_log` (`log_id` INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, `entity_type` TEXT NOT NULL, `entity_id` TEXT NOT NULL, `operation` TEXT NOT NULL, `payload_msgpack` BLOB NOT NULL, `device_id` TEXT NOT NULL, `created_at` INTEGER NOT NULL, `synced` INTEGER NOT NULL)",
    "CREATE INDEX IF NOT EXISTS `index_books_category_id` ON `books` (`category_id`)",
    "CREATE INDEX IF NOT EXISTS `index_books_content_hash` ON `books` (`content_hash`)",
    "CREATE INDEX IF NOT EXISTS `index_books_updated_at` ON `books` (`updated_at`)",
    "CREATE INDEX IF NOT EXISTS `index_books_is_deleted` ON `books` (`is_deleted`)",
    "CREATE INDEX IF NOT EXISTS `index_bookmarks_book_id` ON `bookmarks` (`book_id`)",
    "CREATE INDEX IF NOT EXISTS `index_bookmarks_updated_at` ON `bookmarks` (`updated_at`)",
    "CREATE INDEX IF NOT EXISTS `index_bookmarks_is_deleted` ON `bookmarks` (`is_deleted`)",
    "CREATE INDEX IF NOT EXISTS `index_notes_book_id` ON `notes` (`book_id`)",
    "CREATE INDEX IF NOT EXISTS `index_notes_updated_at` ON `notes` (`updated_at`)",
    "CREATE INDEX IF NOT EXISTS `index_notes_is_deleted` ON `notes` (`is_deleted`)",
    "CREATE INDEX IF NOT EXISTS `index_devices_updated_at` ON `devices` (`updated_at`)",
    "CREATE INDEX IF NOT EXISTS `index_devices_is_deleted` ON `devices` (`is_deleted`)",
    "CREATE INDEX IF NOT EXISTS `index_sync_log_entity_type_entity_id` ON `sync_log` (`entity_type`, `entity_id`)",
    "CREATE INDEX IF NOT EXISTS `index_sync_log_created_at` ON `sync_log` (`created_at`)",
    "CREATE INDEX IF NOT EXISTS `index_sync_log_synced` ON `sync_log` (`synced`)",
];

const TABLES_AND_COLUMNS: &[(&str, &str)] = &[
    (
        "books",
        "book_id, title, author, category_id, zone, category_color_hex, spine_width_mm, spine_height_mm, progress, chapter_index, char_offset, status, is_pinned, content_hash, source_device, cover_path, imported_at, updated_at, is_deleted, deleted_at, sync_version",
    ),
    (
        "bookmarks",
        "bookmark_id, book_id, chapter_index, char_offset, excerpt, created_at, updated_at, is_deleted, deleted_at, sync_version",
    ),
    (
        "notes",
        "note_id, book_id, chapter_index, start_char_offset, end_char_offset, style_type, selected_text, note_text, created_at, updated_at, is_deleted, deleted_at, sync_version",
    ),
    (
        "devices",
        "device_id, device_name, device_type, ip_address, port, cert_fp, trusted, last_seen_at, updated_at, is_deleted, deleted_at",
    ),
    (
        "sync_log",
        "log_id, entity_type, entity_id, operation, payload_msgpack, device_id, created_at, synced",
    ),
];

/// Default V2 shared database path: `%LOCALAPPDATA%\ConiLibrary\shared\library_v2.db`.
pub fn default_shared_db_path() -> PathBuf {
    local_data_root()
        .join(APP_DATA_DIR)
        .join(SHARED_DIR)
        .join(SHARED_DB_FILE_NAME)
}

/// Default legacy V1 database path: `%LOCALAPPDATA%\ConiLibrary\library.db`.
pub fn default_v1_db_path() -> PathBuf {
    local_data_root().join(APP_DATA_DIR).join(V1_DB_FILE_NAME)
}

/// Default pre-migration backup path next to the legacy DB.
pub fn default_v1_backup_path() -> PathBuf {
    local_data_root()
        .join(APP_DATA_DIR)
        .join(V1_BACKUP_FILE_NAME)
}

fn local_data_root() -> PathBuf {
    if let Some(local) = env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local);
    }
    if let Some(data) = env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(data);
    }
    if let Some(home) = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")) {
        return PathBuf::from(home).join(".local").join("share");
    }
    env::temp_dir()
}

/// Configure a fresh connection for safe concurrent WAL access.
pub fn configure_connection(conn: &Connection) -> CommonResult<()> {
    conn.busy_timeout(Duration::from_millis(5000))
        .map_err(db_err)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;\
         PRAGMA synchronous = NORMAL;\
         PRAGMA busy_timeout = 5000;\
         PRAGMA foreign_keys = ON;",
    )
    .map_err(db_err)?;
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .map_err(db_err)?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(CommonError::Database(
            ErrorCode::Database,
            format!("WAL mode unavailable (journal_mode={mode})"),
        ));
    }
    Ok(())
}

fn db_err(err: rusqlite::Error) -> CommonError {
    CommonError::Database(ErrorCode::Database, err.to_string())
}

/// Opened shared database connection with concurrency pragmas applied.
pub struct Database {
    conn: Connection,
    path: PathBuf,
}

impl Database {
    /// Open (creating if needed) a V2 database at `path` and apply WAL pragmas.
    pub fn open(path: impl AsRef<Path>) -> CommonResult<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(io_err)?;
            }
        }
        let conn = Connection::open(&path).map_err(db_err)?;
        configure_connection(&conn)?;
        ensure_v2_schema(&conn)?;
        Ok(Self { conn, path })
    }

    /// Open an existing shared database (for example Android Room's
    /// `vplib_library.db`) without running the desktop V2 schema bootstrap or
    /// touching `PRAGMA user_version`. Only concurrency pragmas are applied so
    /// the host app's own migration chain stays authoritative (AGENTS.md 1.1).
    pub fn open_shared(path: impl AsRef<Path>) -> CommonResult<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(io_err)?;
            }
        }
        let conn = Connection::open(&path).map_err(db_err)?;
        configure_connection(&conn)?;
        Ok(Self { conn, path })
    }

    /// Open the default shared V2 database, first migrating a legacy V1 DB
    /// losslessly when present and the V2 DB does not yet exist.
    pub fn open_default() -> CommonResult<Self> {
        let v1 = default_v1_db_path();
        let backup = default_v1_backup_path();
        let v2 = default_shared_db_path();
        if !is_nonempty_file(&v2) && is_nonempty_file(&v1) {
            migrate_v1_database(&v1, &v2, &backup)?;
        }
        Self::open(v2)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    pub fn connection_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    pub fn schema_version(&self) -> CommonResult<i64> {
        self.conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(db_err)
    }
}

fn io_err(err: std::io::Error) -> CommonError {
    CommonError::Io(ErrorCode::Io, err.to_string())
}

fn is_nonempty_file(path: &Path) -> bool {
    fs::metadata(path).map(|m| m.is_file() && m.len() > 0).unwrap_or(false)
}

fn ensure_v2_schema(conn: &Connection) -> CommonResult<()> {
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(db_err)?;
    let result = (|| -> CommonResult<()> {
        for statement in V2_SCHEMA_STATEMENTS {
            conn.execute_batch(statement).map_err(db_err)?;
        }
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)
            .map_err(db_err)?;
        Ok(())
    })();
    match result {
        Ok(()) => conn.execute_batch("COMMIT").map_err(db_err),
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(err)
        }
    }
}

/// Result of a V1 -> V2 file migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationReport {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub backup: PathBuf,
    pub books: usize,
    pub bookmarks: usize,
    pub notes: usize,
    pub devices: usize,
    pub sync_log: usize,
}

/// Losslessly migrate a V1.x database to `destination`.
///
/// Steps (AGENTS.md §1):
/// 1. copy the V1 file read-only to `backup` (atomic `.tmp` + rename);
/// 2. build the V2 database in a sibling temporary file inside one transaction;
/// 3. atomically rename the complete V2 file into place.
/// The source database and all user book files are never modified or deleted.
pub fn migrate_v1_database(
    source: &Path,
    destination: &Path,
    backup: &Path,
) -> CommonResult<MigrationReport> {
    if !is_nonempty_file(source) {
        return Err(CommonError::Io(
            ErrorCode::NotFound,
            format!("V1 database not found: {}", source.display()),
        ));
    }
    if let Some(parent) = destination.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(io_err)?;
        }
    }
    if let Some(parent) = backup.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(io_err)?;
        }
    }
    if !is_nonempty_file(backup) {
        atomic_copy_file(source, backup)?;
    }

    let tmp = temporary_sibling(destination);
    if tmp.exists() {
        fs::remove_file(&tmp).map_err(io_err)?;
    }

    let report = (|| -> CommonResult<MigrationReport> {
        let conn = Connection::open_with_flags(
            &tmp,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_URI,
        )
        .map_err(db_err)?;
        conn.busy_timeout(Duration::from_millis(5000))
            .map_err(db_err)?;
        let mut source_url = Url::from_file_path(source).map_err(|_| {
            CommonError::InvalidArgument(
                ErrorCode::InvalidPath,
                format!("cannot encode V1 database path: {}", source.display()),
            )
        })?;
        source_url.set_query(Some("mode=ro"));
        let source_uri = source_url.to_string();
        conn.execute("ATTACH DATABASE ?1 AS v1", params![source_uri])
            .map_err(db_err)?;
        conn.execute_batch("BEGIN IMMEDIATE").map_err(db_err)?;
        let copy_result = (|| -> CommonResult<()> {
            for statement in V2_SCHEMA_STATEMENTS {
                conn.execute_batch(statement).map_err(db_err)?;
            }
            for (table, columns) in TABLES_AND_COLUMNS {
                if !attached_table_exists(&conn, table)? {
                    continue;
                }
                let sql = format!(
                    "INSERT OR IGNORE INTO main.`{table}` ({columns}) SELECT {columns} FROM v1.`{table}`"
                );
                conn.execute_batch(&sql).map_err(db_err)?;
            }
            conn.pragma_update(None, "user_version", SCHEMA_VERSION)
                .map_err(db_err)?;
            conn.execute_batch("COMMIT").map_err(db_err)?;
            Ok(())
        })();
        if let Err(err) = copy_result {
            let _ = conn.execute_batch("ROLLBACK");
            let _ = conn.execute_batch("DETACH DATABASE v1");
            return Err(err);
        }
        let _ = conn.execute_batch("DETACH DATABASE v1");
        configure_connection(&conn)?;

        let books = count_rows(&conn, "books")?;
        let bookmarks = count_rows(&conn, "bookmarks")?;
        let notes = count_rows(&conn, "notes")?;
        let devices = count_rows(&conn, "devices")?;
        let sync_log = count_rows(&conn, "sync_log")?;
        drop(conn);

        sync_file(&tmp)?;
        if destination.exists() {
            // Never overwrite an existing V2 database; keep the first migrated copy.
            let _ = fs::remove_file(&tmp);
            return Err(CommonError::Database(
                ErrorCode::MigrationFailed,
                format!("destination already exists: {}", destination.display()),
            ));
        }
        fs::rename(&tmp, destination).map_err(io_err)?;
        fs::create_dir_all(destination.parent().unwrap_or_else(|| Path::new(".")))
            .map_err(io_err)?;

        Ok(MigrationReport {
            source: source.to_path_buf(),
            destination: destination.to_path_buf(),
            backup: backup.to_path_buf(),
            books,
            bookmarks,
            notes,
            devices,
            sync_log,
        })
    })();

    if report.is_err() && tmp.exists() {
        let _ = fs::remove_file(&tmp);
    }
    report
}

fn attached_table_exists(conn: &Connection, table: &str) -> CommonResult<bool> {
    let exists: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM v1.sqlite_master WHERE type = 'table' AND name = ?1",
            params![table],
            |row| row.get(0),
        )
        .map_err(db_err)?;
    Ok(exists > 0)
}

fn count_rows(conn: &Connection, table: &str) -> CommonResult<usize> {
    let count: i64 = conn
        .query_row(&format!("SELECT COUNT(*) FROM main.`{table}`"), [], |row| {
            row.get(0)
        })
        .map_err(db_err)?;
    Ok(count.max(0) as usize)
}

fn temporary_sibling(path: &Path) -> PathBuf {
    let mut raw = path.as_os_str().to_os_string();
    raw.push(".migrating");
    PathBuf::from(raw)
}

fn atomic_copy_file(source: &Path, destination: &Path) -> CommonResult<()> {
    let tmp = temporary_sibling(destination);
    fs::copy(source, &tmp).map_err(io_err)?;
    sync_file(&tmp)?;
    if destination.exists() {
        let _ = fs::remove_file(&tmp);
        return Ok(());
    }
    fs::rename(&tmp, destination).map_err(io_err)?;
    Ok(())
}

fn sync_file(path: &Path) -> CommonResult<()> {
    let file = OpenOptions::new().write(true).open(path).map_err(io_err)?;
    file.sync_all().map_err(io_err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};
    use std::thread;

    fn temp_dir(name: &str) -> PathBuf {
        let base = env::temp_dir().join(format!(
            "conilibrary_common_test_{}_{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        base
    }

    fn create_v1_fixture(path: &Path) {
        let conn = Connection::open(path).unwrap();
        for statement in V2_SCHEMA_STATEMENTS {
            conn.execute_batch(statement).unwrap();
        }
        conn.execute(
            "INSERT INTO books (book_id,title,author,category_id,zone,category_color_hex,spine_width_mm,spine_height_mm,progress,chapter_index,char_offset,status,is_pinned,content_hash,source_device,cover_path,imported_at,updated_at,is_deleted,deleted_at,sync_version) VALUES (7,'旧书','作者',3,'B','#123456',30,200,0.35,2,120,'READING',0,'hash','pc',NULL,1000,2000,0,NULL,1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO bookmarks (bookmark_id,book_id,chapter_index,char_offset,excerpt,created_at,updated_at,is_deleted,deleted_at,sync_version) VALUES ('bm-1',7,2,130,'摘录',1000,2000,0,NULL,1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO notes (note_id,book_id,chapter_index,start_char_offset,end_char_offset,style_type,selected_text,note_text,created_at,updated_at,is_deleted,deleted_at,sync_version) VALUES ('note-1',7,2,100,140,'highlight','选中文字','笔记',1000,2000,0,NULL,1)",
            [],
        )
        .unwrap();
    }

    #[test]
    fn migrates_v1_losslessly_with_backup() {
        let dir = temp_dir("migrate");
        let v1 = dir.join("library.db");
        let v2 = dir.join("shared").join("library_v2.db");
        let backup = dir.join("library_v1_backup.db");
        create_v1_fixture(&v1);
        let original_bytes = fs::read(&v1).unwrap();

        let report = migrate_v1_database(&v1, &v2, &backup).unwrap();
        assert_eq!(report.books, 1);
        assert_eq!(report.bookmarks, 1);
        assert_eq!(report.notes, 1);
        assert_eq!(fs::read(&v1).unwrap(), original_bytes);
        assert_eq!(fs::read(&backup).unwrap(), original_bytes);

        let db = Database::open(&v2).unwrap();
        let (title, progress): (String, f64) = db
            .connection()
            .query_row("SELECT title, progress FROM books WHERE book_id = 7", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(title, "旧书");
        assert!((progress - 0.35).abs() < 1e-9);
        let note: String = db
            .connection()
            .query_row("SELECT note_text FROM notes WHERE note_id='note-1'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(note, "笔记");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn concurrent_writers_do_not_hit_sqlite_busy() {
        let dir = temp_dir("concurrent");
        let path = dir.join("library_v2.db");
        {
            let db = Database::open(&path).unwrap();
            db.connection()
                .execute(
                    "INSERT INTO books (book_id,title,author,category_id,zone,category_color_hex,spine_width_mm,spine_height_mm,progress,chapter_index,char_offset,status,is_pinned,content_hash,source_device,cover_path,imported_at,updated_at,is_deleted,deleted_at,sync_version) VALUES (1,'并发','作者',1,'A','#D97706',28,210,0,0,0,'UNREAD',0,'h','pc',NULL,0,0,0,NULL,1)",
                    [],
                )
                .unwrap();
        }
        let barrier = Arc::new(Barrier::new(4));
        let mut handles = Vec::new();
        for worker in 0..4u32 {
            let barrier = Arc::clone(&barrier);
            let path = path.clone();
            handles.push(thread::spawn(move || -> CommonResult<()> {
                let db = Database::open(&path)?;
                barrier.wait();
                for i in 0..100u32 {
                    let progress = ((worker * 100 + i) as f64 / 400.0).min(1.0);
                    db.connection()
                        .execute(
                            "UPDATE books SET progress = ?1, updated_at = ?2 WHERE book_id = 1",
                            params![progress, 1000 + i as i64],
                        )
                        .map_err(db_err)?;
                    let value: f64 = db
                        .connection()
                        .query_row("SELECT progress FROM books WHERE book_id = 1", [], |row| {
                            row.get(0)
                        })
                        .map_err(db_err)?;
                    assert!((0.0..=1.0).contains(&value));
                }
                Ok(())
            }));
        }
        for handle in handles {
            handle.join().expect("writer thread panicked").unwrap();
        }
        let db = Database::open(&path).unwrap();
        let mode: String = db
            .connection()
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "wal");
        let _ = fs::remove_dir_all(dir);
    }
}
