//! Protocol and storage constants shared across V2.0 components.

/// Version label for the V2.0 architecture.
pub const VERSION: &str = "2.0.0";

/// Custom URI scheme used to launch / hand off a book to ConiReader.
pub const URI_SCHEME: &str = "conireader";

/// Host part of the open-book deep link: `conireader://open?...`.
pub const URI_OPEN_HOST: &str = "open";

/// Named pipe used by ConiReader to push reading progress back to ConiLibrary.
pub const IPC_PIPE_NAME: &str = r"\\.\pipe\conilibrary_v2_ipc";

/// Shared SQLite database file name under the common V2.0 data directory.
pub const SHARED_DB_FILE_NAME: &str = "library_v2.db";

/// Legacy V1.x database file name used for the read-only backup step.
pub const V1_DB_FILE_NAME: &str = "library.db";

/// Read-only copy of the V1.x database created before migration.
pub const V1_BACKUP_FILE_NAME: &str = "library_v1_backup.db";

/// Common assets directory name resolved by `AssetLocator`.
pub const ASSETS_DIR_NAME: &str = "assets";

/// Environment variable overriding the common assets directory.
pub const COMMON_DIR_ENV: &str = "VPLIB_COMMON_DIR";

/// Number of fixed book categories (A-E spatial zones).
pub const CATEGORY_COUNT: usize = 21;

/// Number of fixed spatial color zones.
pub const ZONE_COUNT: usize = 5;
