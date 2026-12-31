//! SQLite schema (v2) and row models isomorphic to the Android Room schema.
//!
//! Column names, SQLite affinities, nullability, primary keys, indexes,
//! foreign-key actions and Unix millisecond timestamps mirror
//! `core-common/schemas/com.vplib.data.db.AppDatabase/2.json` exactly, so the
//! desktop `library.db` and Android Room databases exchange the same sync
//! payloads and reconcile rows losslessly.

use rusqlite::Row;
use serde::{Deserialize, Serialize};

pub const CREATE_BOOKS_SQL: &str = "CREATE TABLE IF NOT EXISTS `books` (`book_id` INTEGER NOT NULL, `title` TEXT NOT NULL, `author` TEXT NOT NULL, `category_id` INTEGER NOT NULL, `zone` TEXT NOT NULL, `category_color_hex` TEXT NOT NULL, `spine_width_mm` INTEGER NOT NULL, `spine_height_mm` INTEGER NOT NULL, `progress` REAL NOT NULL, `chapter_index` INTEGER NOT NULL, `char_offset` INTEGER NOT NULL, `status` TEXT NOT NULL, `is_pinned` INTEGER NOT NULL, `content_hash` TEXT NOT NULL, `source_device` TEXT NOT NULL, `cover_path` TEXT, `imported_at` INTEGER NOT NULL, `updated_at` INTEGER NOT NULL, `is_deleted` INTEGER NOT NULL, `deleted_at` INTEGER, `sync_version` INTEGER NOT NULL, `shelf_slot` INTEGER, PRIMARY KEY(`book_id`))";

/// v1 -> v2 additive upgrade: persisted manual shelf bay slot (0..29, NULL
/// means automatic slot placement). Idempotent at the migration layer.
pub const ALTER_BOOKS_ADD_SHELF_SLOT_SQL: &str =
    "ALTER TABLE `books` ADD COLUMN `shelf_slot` INTEGER";

pub const CREATE_BOOKMARKS_SQL: &str = "CREATE TABLE IF NOT EXISTS `bookmarks` (`bookmark_id` TEXT NOT NULL, `book_id` INTEGER NOT NULL, `chapter_index` INTEGER NOT NULL, `char_offset` INTEGER NOT NULL, `excerpt` TEXT NOT NULL, `created_at` INTEGER NOT NULL, `updated_at` INTEGER NOT NULL, `is_deleted` INTEGER NOT NULL, `deleted_at` INTEGER, `sync_version` INTEGER NOT NULL, PRIMARY KEY(`bookmark_id`), FOREIGN KEY(`book_id`) REFERENCES `books`(`book_id`) ON UPDATE NO ACTION ON DELETE NO ACTION )";

pub const CREATE_NOTES_SQL: &str = "CREATE TABLE IF NOT EXISTS `notes` (`note_id` TEXT NOT NULL, `book_id` INTEGER NOT NULL, `chapter_index` INTEGER NOT NULL, `start_char_offset` INTEGER NOT NULL, `end_char_offset` INTEGER NOT NULL, `style_type` TEXT NOT NULL, `selected_text` TEXT NOT NULL, `note_text` TEXT NOT NULL, `created_at` INTEGER NOT NULL, `updated_at` INTEGER NOT NULL, `is_deleted` INTEGER NOT NULL, `deleted_at` INTEGER, `sync_version` INTEGER NOT NULL, PRIMARY KEY(`note_id`), FOREIGN KEY(`book_id`) REFERENCES `books`(`book_id`) ON UPDATE NO ACTION ON DELETE NO ACTION )";

pub const CREATE_DEVICES_SQL: &str = "CREATE TABLE IF NOT EXISTS `devices` (`device_id` TEXT NOT NULL, `device_name` TEXT NOT NULL, `device_type` TEXT NOT NULL, `ip_address` TEXT NOT NULL, `port` INTEGER NOT NULL, `cert_fp` TEXT NOT NULL, `trusted` INTEGER NOT NULL, `last_seen_at` INTEGER NOT NULL, `updated_at` INTEGER NOT NULL, `is_deleted` INTEGER NOT NULL, `deleted_at` INTEGER, PRIMARY KEY(`device_id`))";

pub const CREATE_SYNC_LOG_SQL: &str = "CREATE TABLE IF NOT EXISTS `sync_log` (`log_id` INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, `entity_type` TEXT NOT NULL, `entity_id` TEXT NOT NULL, `operation` TEXT NOT NULL, `payload_msgpack` BLOB NOT NULL, `device_id` TEXT NOT NULL, `created_at` INTEGER NOT NULL, `synced` INTEGER NOT NULL)";

pub const CREATE_INDEX_BOOKS_CATEGORY_ID_SQL: &str =
    "CREATE INDEX IF NOT EXISTS `index_books_category_id` ON `books` (`category_id`)";
pub const CREATE_INDEX_BOOKS_CONTENT_HASH_SQL: &str =
    "CREATE INDEX IF NOT EXISTS `index_books_content_hash` ON `books` (`content_hash`)";
pub const CREATE_INDEX_BOOKS_UPDATED_AT_SQL: &str =
    "CREATE INDEX IF NOT EXISTS `index_books_updated_at` ON `books` (`updated_at`)";
pub const CREATE_INDEX_BOOKS_IS_DELETED_SQL: &str =
    "CREATE INDEX IF NOT EXISTS `index_books_is_deleted` ON `books` (`is_deleted`)";
pub const CREATE_INDEX_BOOKMARKS_BOOK_ID_SQL: &str =
    "CREATE INDEX IF NOT EXISTS `index_bookmarks_book_id` ON `bookmarks` (`book_id`)";
pub const CREATE_INDEX_BOOKMARKS_UPDATED_AT_SQL: &str =
    "CREATE INDEX IF NOT EXISTS `index_bookmarks_updated_at` ON `bookmarks` (`updated_at`)";
pub const CREATE_INDEX_BOOKMARKS_IS_DELETED_SQL: &str =
    "CREATE INDEX IF NOT EXISTS `index_bookmarks_is_deleted` ON `bookmarks` (`is_deleted`)";
pub const CREATE_INDEX_NOTES_BOOK_ID_SQL: &str =
    "CREATE INDEX IF NOT EXISTS `index_notes_book_id` ON `notes` (`book_id`)";
pub const CREATE_INDEX_NOTES_UPDATED_AT_SQL: &str =
    "CREATE INDEX IF NOT EXISTS `index_notes_updated_at` ON `notes` (`updated_at`)";
pub const CREATE_INDEX_NOTES_IS_DELETED_SQL: &str =
    "CREATE INDEX IF NOT EXISTS `index_notes_is_deleted` ON `notes` (`is_deleted`)";
pub const CREATE_INDEX_DEVICES_UPDATED_AT_SQL: &str =
    "CREATE INDEX IF NOT EXISTS `index_devices_updated_at` ON `devices` (`updated_at`)";
pub const CREATE_INDEX_DEVICES_IS_DELETED_SQL: &str =
    "CREATE INDEX IF NOT EXISTS `index_devices_is_deleted` ON `devices` (`is_deleted`)";
pub const CREATE_INDEX_SYNC_LOG_ENTITY_SQL: &str = "CREATE INDEX IF NOT EXISTS `index_sync_log_entity_type_entity_id` ON `sync_log` (`entity_type`, `entity_id`)";
pub const CREATE_INDEX_SYNC_LOG_CREATED_AT_SQL: &str =
    "CREATE INDEX IF NOT EXISTS `index_sync_log_created_at` ON `sync_log` (`created_at`)";
pub const CREATE_INDEX_SYNC_LOG_SYNCED_SQL: &str =
    "CREATE INDEX IF NOT EXISTS `index_sync_log_synced` ON `sync_log` (`synced`)";

/// Ordered v1 schema statements. All statements are additive/idempotent and
/// are applied inside a single migration transaction.
pub const V1_SCHEMA_STATEMENTS: &[&str] = &[
    CREATE_BOOKS_SQL,
    CREATE_BOOKMARKS_SQL,
    CREATE_NOTES_SQL,
    CREATE_DEVICES_SQL,
    CREATE_SYNC_LOG_SQL,
    CREATE_INDEX_BOOKS_CATEGORY_ID_SQL,
    CREATE_INDEX_BOOKS_CONTENT_HASH_SQL,
    CREATE_INDEX_BOOKS_UPDATED_AT_SQL,
    CREATE_INDEX_BOOKS_IS_DELETED_SQL,
    CREATE_INDEX_BOOKMARKS_BOOK_ID_SQL,
    CREATE_INDEX_BOOKMARKS_UPDATED_AT_SQL,
    CREATE_INDEX_BOOKMARKS_IS_DELETED_SQL,
    CREATE_INDEX_NOTES_BOOK_ID_SQL,
    CREATE_INDEX_NOTES_UPDATED_AT_SQL,
    CREATE_INDEX_NOTES_IS_DELETED_SQL,
    CREATE_INDEX_DEVICES_UPDATED_AT_SQL,
    CREATE_INDEX_DEVICES_IS_DELETED_SQL,
    CREATE_INDEX_SYNC_LOG_ENTITY_SQL,
    CREATE_INDEX_SYNC_LOG_CREATED_AT_SQL,
    CREATE_INDEX_SYNC_LOG_SYNCED_SQL,
];

/// Local book row. Mirrors `BookEntity` / Room table `books` column-for-column.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookEntity {
    #[serde(default)]
    pub book_id: i64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub category_id: i32,
    #[serde(default = "default_zone")]
    pub zone: String,
    #[serde(default = "default_category_color")]
    pub category_color_hex: String,
    #[serde(default = "default_spine_width")]
    pub spine_width_mm: i32,
    #[serde(default = "default_spine_height")]
    pub spine_height_mm: i32,
    #[serde(default)]
    pub progress: f64,
    #[serde(default)]
    pub chapter_index: i32,
    #[serde(default)]
    pub char_offset: i32,
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default)]
    pub is_pinned: bool,
    #[serde(default)]
    pub content_hash: String,
    #[serde(default)]
    pub source_device: String,
    #[serde(default)]
    pub cover_path: Option<String>,
    #[serde(default)]
    pub imported_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub is_deleted: bool,
    #[serde(default)]
    pub deleted_at: Option<i64>,
    #[serde(default = "default_sync_version")]
    pub sync_version: i64,
    /// Persisted manual shelf bay slot (tier-major 0..29) or None for automatic layout.
    #[serde(default)]
    pub shelf_slot: Option<i32>,
}

impl Default for BookEntity {
    fn default() -> Self {
        Self {
            book_id: 0,
            title: String::new(),
            author: String::new(),
            category_id: 1,
            zone: default_zone(),
            category_color_hex: default_category_color(),
            spine_width_mm: default_spine_width(),
            spine_height_mm: default_spine_height(),
            progress: 0.0,
            chapter_index: 0,
            char_offset: 0,
            status: default_status(),
            is_pinned: false,
            content_hash: String::new(),
            source_device: String::new(),
            cover_path: None,
            imported_at: 0,
            updated_at: 0,
            is_deleted: false,
            deleted_at: None,
            sync_version: 1,
            shelf_slot: None,
        }
    }
}

impl BookEntity {
    pub fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            book_id: row.get("book_id")?,
            title: row.get("title")?,
            author: row.get("author")?,
            category_id: row.get("category_id")?,
            zone: row.get("zone")?,
            category_color_hex: row.get("category_color_hex")?,
            spine_width_mm: row.get("spine_width_mm")?,
            spine_height_mm: row.get("spine_height_mm")?,
            progress: row.get("progress")?,
            chapter_index: row.get("chapter_index")?,
            char_offset: row.get("char_offset")?,
            status: row.get("status")?,
            is_pinned: row.get("is_pinned")?,
            content_hash: row.get("content_hash")?,
            source_device: row.get("source_device")?,
            cover_path: row.get("cover_path")?,
            imported_at: row.get("imported_at")?,
            updated_at: row.get("updated_at")?,
            is_deleted: row.get("is_deleted")?,
            deleted_at: row.get("deleted_at")?,
            sync_version: row.get("sync_version")?,
            shelf_slot: row.get("shelf_slot")?,
        })
    }
}

/// Local bookmark row. Mirrors `BookmarkEntity` / Room table `bookmarks`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookmarkEntity {
    #[serde(default)]
    pub bookmark_id: String,
    #[serde(default)]
    pub book_id: i64,
    #[serde(default)]
    pub chapter_index: i32,
    #[serde(default)]
    pub char_offset: i32,
    #[serde(default)]
    pub excerpt: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub is_deleted: bool,
    #[serde(default)]
    pub deleted_at: Option<i64>,
    #[serde(default = "default_sync_version")]
    pub sync_version: i64,
}

impl Default for BookmarkEntity {
    fn default() -> Self {
        Self {
            bookmark_id: String::new(),
            book_id: 0,
            chapter_index: 0,
            char_offset: 0,
            excerpt: String::new(),
            created_at: 0,
            updated_at: 0,
            is_deleted: false,
            deleted_at: None,
            sync_version: 1,
        }
    }
}

impl BookmarkEntity {
    pub fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            bookmark_id: row.get("bookmark_id")?,
            book_id: row.get("book_id")?,
            chapter_index: row.get("chapter_index")?,
            char_offset: row.get("char_offset")?,
            excerpt: row.get("excerpt")?,
            created_at: row.get("created_at")?,
            updated_at: row.get("updated_at")?,
            is_deleted: row.get("is_deleted")?,
            deleted_at: row.get("deleted_at")?,
            sync_version: row.get("sync_version")?,
        })
    }
}

/// Highlight / note row. Mirrors `NoteEntity` / Room table `notes`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteEntity {
    #[serde(default)]
    pub note_id: String,
    #[serde(default)]
    pub book_id: i64,
    #[serde(default)]
    pub chapter_index: i32,
    #[serde(default)]
    pub start_char_offset: i32,
    #[serde(default)]
    pub end_char_offset: i32,
    #[serde(default)]
    pub style_type: String,
    #[serde(default)]
    pub selected_text: String,
    #[serde(default)]
    pub note_text: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub is_deleted: bool,
    #[serde(default)]
    pub deleted_at: Option<i64>,
    #[serde(default = "default_sync_version")]
    pub sync_version: i64,
}

impl Default for NoteEntity {
    fn default() -> Self {
        Self {
            note_id: String::new(),
            book_id: 0,
            chapter_index: 0,
            start_char_offset: 0,
            end_char_offset: 0,
            style_type: String::new(),
            selected_text: String::new(),
            note_text: String::new(),
            created_at: 0,
            updated_at: 0,
            is_deleted: false,
            deleted_at: None,
            sync_version: 1,
        }
    }
}

impl NoteEntity {
    pub fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            note_id: row.get("note_id")?,
            book_id: row.get("book_id")?,
            chapter_index: row.get("chapter_index")?,
            start_char_offset: row.get("start_char_offset")?,
            end_char_offset: row.get("end_char_offset")?,
            style_type: row.get("style_type")?,
            selected_text: row.get("selected_text")?,
            note_text: row.get("note_text")?,
            created_at: row.get("created_at")?,
            updated_at: row.get("updated_at")?,
            is_deleted: row.get("is_deleted")?,
            deleted_at: row.get("deleted_at")?,
            sync_version: row.get("sync_version")?,
        })
    }
}

/// Trusted / paired sync peer. Mirrors `DeviceEntity` / Room table `devices`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceEntity {
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub device_name: String,
    #[serde(default = "default_device_type")]
    pub device_type: String,
    #[serde(default)]
    pub ip_address: String,
    #[serde(default)]
    pub port: i32,
    #[serde(default)]
    pub cert_fp: String,
    #[serde(default)]
    pub trusted: bool,
    #[serde(default)]
    pub last_seen_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub is_deleted: bool,
    #[serde(default)]
    pub deleted_at: Option<i64>,
}

impl Default for DeviceEntity {
    fn default() -> Self {
        Self {
            device_id: String::new(),
            device_name: String::new(),
            device_type: default_device_type(),
            ip_address: String::new(),
            port: 0,
            cert_fp: String::new(),
            trusted: false,
            last_seen_at: 0,
            updated_at: 0,
            is_deleted: false,
            deleted_at: None,
        }
    }
}

impl DeviceEntity {
    pub fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            device_id: row.get("device_id")?,
            device_name: row.get("device_name")?,
            device_type: row.get("device_type")?,
            ip_address: row.get("ip_address")?,
            port: row.get("port")?,
            cert_fp: row.get("cert_fp")?,
            trusted: row.get("trusted")?,
            last_seen_at: row.get("last_seen_at")?,
            updated_at: row.get("updated_at")?,
            is_deleted: row.get("is_deleted")?,
            deleted_at: row.get("deleted_at")?,
        })
    }
}

/// Append-only incremental sync journal row. Mirrors `SyncLogEntity`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncLogEntity {
    #[serde(default)]
    pub log_id: i64,
    #[serde(default)]
    pub entity_type: String,
    #[serde(default)]
    pub entity_id: String,
    #[serde(default)]
    pub operation: String,
    #[serde(default)]
    pub payload_msgpack: Vec<u8>,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub synced: bool,
}

impl SyncLogEntity {
    pub fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            log_id: row.get("log_id")?,
            entity_type: row.get("entity_type")?,
            entity_id: row.get("entity_id")?,
            operation: row.get("operation")?,
            payload_msgpack: row.get("payload_msgpack")?,
            device_id: row.get("device_id")?,
            created_at: row.get("created_at")?,
            synced: row.get("synced")?,
        })
    }
}

fn default_zone() -> String {
    "A".to_owned()
}

fn default_category_color() -> String {
    "#D97706".to_owned()
}

fn default_spine_width() -> i32 {
    28
}

fn default_spine_height() -> i32 {
    210
}

fn default_status() -> String {
    "UNREAD".to_owned()
}

fn default_device_type() -> String {
    "ANDROID".to_owned()
}

fn default_sync_version() -> i64 {
    1
}
