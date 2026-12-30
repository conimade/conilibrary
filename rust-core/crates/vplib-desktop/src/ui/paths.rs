//! Shared desktop user-data path helpers.
//!
//! After the V2.0 split the 3D library host no longer owns the reader UI, but
//! the settings dialog and background importer still need the deterministic
//! derived cache/preference locations that ConiReader also uses.

use std::path::PathBuf;

/// Derived reader parse-cache directory:
/// `%LOCALAPPDATA%\ConiLibrary\cache\reader\`.
pub fn default_reader_cache_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local)
            .join(crate::db::APP_DATA_DIR)
            .join("cache")
            .join("reader");
    }
    crate::db::default_db_path()
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join("cache")
        .join("reader")
}

/// Reader preference JSON path:
/// `%APPDATA%\ConiLibrary\reader_settings.json`.
pub fn default_reader_settings_path() -> PathBuf {
    if let Some(roaming) = std::env::var_os("APPDATA") {
        return PathBuf::from(roaming)
            .join("ConiLibrary")
            .join("reader_settings.json");
    }
    PathBuf::from("reader_settings.json")
}
