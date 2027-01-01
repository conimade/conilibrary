//! Reader preference persistence in the shared SQLite database (V2.2).
//!
//! The `reader_preferences` table stores the three-way decoupled appearance
//! configuration (paper color, text color, paper texture). Upgrades from older
//! tables are additive and idempotent: missing columns are added with safe
//! defaults via `ALTER TABLE ... ADD COLUMN`, never by dropping or recreating
//! the table (AGENTS.md §1.1). A legacy `theme_mode` column is mapped once to
//! the new fields when `appearance_updated_at_ms` is still 0.

use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection};

use crate::config::appearance::{
    normalize_hex, PaperTextureId, ReaderAppearanceConfig, DEFAULT_PAPER_COLOR_HEX,
    DEFAULT_TEXT_COLOR_HEX, DEFAULT_TEXTURE_INTENSITY, DEFAULT_TEXTURE_SCALE,
    MAX_TEXTURE_INTENSITY, MAX_TEXTURE_SCALE, MIN_TEXTURE_INTENSITY, MIN_TEXTURE_SCALE,
};
use crate::errors::{CommonError, CommonResult, ErrorCode};

/// Table holding the single reader preference row (`id = 1`).
pub const READER_PREFERENCES_TABLE: &str = "reader_preferences";

const CREATE_TABLE_SQL: &str = "CREATE TABLE IF NOT EXISTS `reader_preferences` (\
`id` INTEGER PRIMARY KEY CHECK (`id` = 1), \
`paper_color_preset` TEXT, \
`paper_color_hex` TEXT NOT NULL DEFAULT '#FBF9F5', \
`custom_paper_history_json` TEXT NOT NULL DEFAULT '[]', \
`text_color_preset` TEXT, \
`text_color_hex` TEXT NOT NULL DEFAULT '#181818', \
`custom_text_history_json` TEXT NOT NULL DEFAULT '[]', \
`paper_texture_id` TEXT NOT NULL DEFAULT 'cotton', \
`texture_intensity` REAL NOT NULL DEFAULT 0.35, \
`texture_scale` REAL NOT NULL DEFAULT 1.0, \
`appearance_updated_at_ms` INTEGER NOT NULL DEFAULT 0)";

/// Additive appearance columns applied to pre-V2.2 `reader_preferences` tables.
const APPEARANCE_COLUMNS: &[(&str, &str)] = &[
    ("paper_color_preset", "TEXT"),
    (
        "paper_color_hex",
        "TEXT NOT NULL DEFAULT '#FBF9F5'",
    ),
    (
        "custom_paper_history_json",
        "TEXT NOT NULL DEFAULT '[]'",
    ),
    ("text_color_preset", "TEXT"),
    (
        "text_color_hex",
        "TEXT NOT NULL DEFAULT '#181818'",
    ),
    (
        "custom_text_history_json",
        "TEXT NOT NULL DEFAULT '[]'",
    ),
    (
        "paper_texture_id",
        "TEXT NOT NULL DEFAULT 'cotton'",
    ),
    (
        "texture_intensity",
        "REAL NOT NULL DEFAULT 0.35",
    ),
    ("texture_scale", "REAL NOT NULL DEFAULT 1.0"),
    (
        "appearance_updated_at_ms",
        "INTEGER NOT NULL DEFAULT 0",
    ),
];

fn db_err(err: rusqlite::Error) -> CommonError {
    CommonError::Database(ErrorCode::Database, err.to_string())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn table_columns(conn: &Connection, table: &str) -> CommonResult<Vec<String>> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info(`{table}`)"))
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(db_err)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(db_err)?);
    }
    Ok(out)
}

/// Create or upgrade the `reader_preferences` table in place.
///
/// Idempotent: safe to call on every startup and on every existing database.
pub fn ensure_reader_preferences_schema(conn: &Connection) -> CommonResult<()> {
    conn.execute_batch(CREATE_TABLE_SQL).map_err(db_err)?;
    let existing = table_columns(conn, READER_PREFERENCES_TABLE)?;
    for (name, definition) in APPEARANCE_COLUMNS {
        if !existing.iter().any(|column| column == name) {
            let sql = format!(
                "ALTER TABLE `{READER_PREFERENCES_TABLE}` ADD COLUMN `{name}` {definition}"
            );
            conn.execute_batch(&sql).map_err(db_err)?;
        }
    }
    migrate_legacy_theme_mode(conn, &existing)
}

/// One-time mapping from the legacy `theme_mode` field to the decoupled
/// paper/text fields. Runs only when the legacy column exists, a row exists and
/// `appearance_updated_at_ms` is still 0.
fn migrate_legacy_theme_mode(conn: &Connection, existing: &[String]) -> CommonResult<()> {
    if !existing.iter().any(|column| column == "theme_mode") {
        return Ok(());
    }
    let row: Option<(Option<String>, i64)> = conn
        .query_row(
            "SELECT `theme_mode`, `appearance_updated_at_ms` FROM `reader_preferences` WHERE `id` = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map(Some)
        .or_else(|err| match err {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(db_err(other)),
        })?;
    let Some((theme_mode, updated_at_ms)) = row else {
        return Ok(());
    };
    if updated_at_ms != 0 {
        return Ok(());
    }
    let mode = theme_mode
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if mode == "migrated" {
        return Ok(());
    }
    let migrated = match mode.as_str() {
        "dark" | "night" => ReaderAppearanceConfig {
            paper_color_preset: Some("charcoal".to_owned()),
            paper_color_hex: "#1E2022".to_owned(),
            text_color_preset: Some("moonlight_silver".to_owned()),
            text_color_hex: "#C8CCD0".to_owned(),
            updated_at_ms: now_ms(),
            ..ReaderAppearanceConfig::default()
        },
        _ => ReaderAppearanceConfig {
            updated_at_ms: now_ms(),
            ..ReaderAppearanceConfig::default()
        },
    };
    write_appearance_row(conn, &migrated)?;
    conn.execute(
        "UPDATE `reader_preferences` SET `theme_mode` = 'migrated' WHERE `id` = 1",
        [],
    )
    .map_err(db_err)?;
    Ok(())
}

/// Load the reader appearance configuration. A missing row or table yields the
/// V2.2 defaults so older databases load without errors.
pub fn load_reader_appearance(conn: &Connection) -> CommonResult<ReaderAppearanceConfig> {
    ensure_reader_preferences_schema(conn)?;
    let row = conn
        .query_row(
            "SELECT `paper_color_preset`, `paper_color_hex`, `custom_paper_history_json`, \
             `text_color_preset`, `text_color_hex`, `custom_text_history_json`, \
             `paper_texture_id`, `texture_intensity`, `texture_scale`, `appearance_updated_at_ms` \
             FROM `reader_preferences` WHERE `id` = 1",
            [],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, f64>(7)?,
                    row.get::<_, f64>(8)?,
                    row.get::<_, i64>(9)?,
                ))
            },
        )
        .map(Some)
        .or_else(|err| match err {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(db_err(other)),
        })?;
    let Some((
        paper_preset,
        paper_hex,
        paper_history,
        text_preset,
        text_hex,
        text_history,
        texture_id,
        intensity,
        scale,
        updated_at_ms,
    )) = row
    else {
        return Ok(ReaderAppearanceConfig::default());
    };
    let defaults = ReaderAppearanceConfig::default();
    let mut config = ReaderAppearanceConfig {
        paper_color_preset: paper_preset,
        paper_color_hex: normalize_hex(&paper_hex)
            .unwrap_or_else(|| DEFAULT_PAPER_COLOR_HEX.to_owned()),
        custom_paper_history: parse_history(&paper_history),
        text_color_preset: text_preset,
        text_color_hex: normalize_hex(&text_hex)
            .unwrap_or_else(|| DEFAULT_TEXT_COLOR_HEX.to_owned()),
        custom_text_history: parse_history(&text_history),
        paper_texture_id: PaperTextureId::parse_id(&texture_id)
            .unwrap_or(defaults.paper_texture_id),
        texture_intensity: clamp_f32(intensity, MIN_TEXTURE_INTENSITY, MAX_TEXTURE_INTENSITY),
        texture_scale: clamp_f32(scale, MIN_TEXTURE_SCALE, MAX_TEXTURE_SCALE),
        updated_at_ms,
    };
    config.normalize();
    Ok(config)
}

/// Persist the reader appearance configuration atomically and return the
/// normalized config that was written.
pub fn save_reader_appearance(
    conn: &Connection,
    config: &ReaderAppearanceConfig,
) -> CommonResult<ReaderAppearanceConfig> {
    ensure_reader_preferences_schema(conn)?;
    let mut normalized = config.clone();
    normalized.normalize();
    write_appearance_row(conn, &normalized)?;
    Ok(normalized)
}

fn write_appearance_row(
    conn: &Connection,
    config: &ReaderAppearanceConfig,
) -> CommonResult<()> {
    let paper_history = serde_json::to_string(&config.custom_paper_history)
        .map_err(|err| CommonError::Database(ErrorCode::Database, err.to_string()))?;
    let text_history = serde_json::to_string(&config.custom_text_history)
        .map_err(|err| CommonError::Database(ErrorCode::Database, err.to_string()))?;
    conn.execute_batch("BEGIN IMMEDIATE").map_err(db_err)?;
    let result = (|| -> CommonResult<()> {
        let updated = conn
            .execute(
                "UPDATE `reader_preferences` SET \
                 `paper_color_preset` = ?1, `paper_color_hex` = ?2, `custom_paper_history_json` = ?3, \
                 `text_color_preset` = ?4, `text_color_hex` = ?5, `custom_text_history_json` = ?6, \
                 `paper_texture_id` = ?7, `texture_intensity` = ?8, `texture_scale` = ?9, \
                 `appearance_updated_at_ms` = ?10 WHERE `id` = 1",
                params![
                    config.paper_color_preset,
                    config.paper_color_hex,
                    paper_history,
                    config.text_color_preset,
                    config.text_color_hex,
                    text_history,
                    config.paper_texture_id.as_str(),
                    config.texture_intensity as f64,
                    config.texture_scale as f64,
                    config.updated_at_ms,
                ],
            )
            .map_err(db_err)?;
        if updated == 0 {
            conn.execute(
                "INSERT INTO `reader_preferences` (\
                 `id`, `paper_color_preset`, `paper_color_hex`, `custom_paper_history_json`, \
                 `text_color_preset`, `text_color_hex`, `custom_text_history_json`, \
                 `paper_texture_id`, `texture_intensity`, `texture_scale`, \
                 `appearance_updated_at_ms`) \
                 VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    config.paper_color_preset,
                    config.paper_color_hex,
                    paper_history,
                    config.text_color_preset,
                    config.text_color_hex,
                    text_history,
                    config.paper_texture_id.as_str(),
                    config.texture_intensity as f64,
                    config.texture_scale as f64,
                    config.updated_at_ms,
                ],
            )
            .map_err(db_err)?;
        }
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

/// Record a custom paper color into the 4-slot LRU history and persist it.
pub fn record_custom_paper_color(conn: &Connection, hex: &str) -> CommonResult<Option<ReaderAppearanceConfig>> {
    if normalize_hex(hex).is_none() {
        return Ok(None);
    }
    let mut config = load_reader_appearance(conn)?;
    if !config.record_custom_paper_color(hex) {
        return Ok(None);
    }
    Ok(Some(save_reader_appearance(conn, &config)?))
}

/// Record a custom text color into the 4-slot LRU history and persist it.
pub fn record_custom_text_color(conn: &Connection, hex: &str) -> CommonResult<Option<ReaderAppearanceConfig>> {
    if normalize_hex(hex).is_none() {
        return Ok(None);
    }
    let mut config = load_reader_appearance(conn)?;
    if !config.record_custom_text_color(hex) {
        return Ok(None);
    }
    Ok(Some(save_reader_appearance(conn, &config)?))
}

fn parse_history(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

fn clamp_f32(value: f64, min: f32, max: f32) -> f32 {
    if value.is_finite() {
        (value as f32).clamp(min, max)
    } else if min == MIN_TEXTURE_INTENSITY && max == MAX_TEXTURE_INTENSITY {
        DEFAULT_TEXTURE_INTENSITY
    } else {
        DEFAULT_TEXTURE_SCALE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{configure_connection, Database};
    use std::env;
    use std::fs;
    use std::path::PathBuf;

    fn temp_db(name: &str) -> (PathBuf, Database) {
        let dir = env::temp_dir().join(format!(
            "conilibrary_settings_test_{}_{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let db = Database::open(dir.join("library_v2.db")).unwrap();
        (dir, db)
    }

    #[test]
    fn fresh_database_returns_defaults_and_persists_roundtrip() {
        let (dir, db) = temp_db("roundtrip");
        let loaded = load_reader_appearance(db.connection()).unwrap();
        assert_eq!(loaded, ReaderAppearanceConfig::default());

        let mut config = loaded;
        config.set_paper_color("#f3e9d2");
        config.set_text_color("#c8ccd0");
        config.set_paper_texture(PaperTextureId::Linen, 0.8, 1.75);
        config.record_custom_paper_color("#aabbcc");
        config.record_custom_text_color("#112233");
        config.updated_at_ms = 1_700_000_000_123;
        let saved = save_reader_appearance(db.connection(), &config).unwrap();
        assert_eq!(saved, config);

        let reloaded = load_reader_appearance(db.connection()).unwrap();
        assert_eq!(reloaded, config);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn legacy_theme_mode_maps_once_to_decoupled_colors() {
        let dir = env::temp_dir().join(format!(
            "conilibrary_settings_test_legacy_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let conn = Connection::open(dir.join("legacy.db")).unwrap();
        configure_connection(&conn).unwrap();
        conn.execute_batch(
            "CREATE TABLE `reader_preferences` (\
             `id` INTEGER PRIMARY KEY, `theme_mode` TEXT NOT NULL DEFAULT 'light');\
             INSERT INTO `reader_preferences` (`id`, `theme_mode`) VALUES (1, 'dark');",
        )
        .unwrap();

        let migrated = load_reader_appearance(&conn).unwrap();
        assert_eq!(migrated.paper_color_hex, "#1E2022");
        assert_eq!(migrated.text_color_hex, "#C8CCD0");
        assert_eq!(migrated.paper_color_preset.as_deref(), Some("charcoal"));
        assert_eq!(migrated.text_color_preset.as_deref(), Some("moonlight_silver"));
        assert!(migrated.updated_at_ms > 0);

        // Idempotent: a later user change survives running the migration again.
        let mut changed = migrated.clone();
        changed.set_paper_color("#FFFFFF");
        changed.updated_at_ms = 42;
        save_reader_appearance(&conn, &changed).unwrap();
        assert_eq!(
            load_reader_appearance(&conn).unwrap().paper_color_hex,
            "#FFFFFF"
        );
        assert_eq!(load_reader_appearance(&conn).unwrap().updated_at_ms, 42);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn lru_history_methods_preserve_uppercase_and_limit_four() {
        let (dir, db) = temp_db("lru");
        for hex in ["#aabbcc", "112233", "#445566", "#778899", "#AABBCC"] {
            assert!(record_custom_paper_color(db.connection(), hex)
                .unwrap()
                .is_some());
        }
        let config = load_reader_appearance(db.connection()).unwrap();
        assert_eq!(
            config.custom_paper_history,
            vec!["#AABBCC", "#778899", "#445566", "#112233"]
        );
        assert!(record_custom_text_color(db.connection(), "not-a-color")
            .unwrap()
            .is_none());
        assert!(record_custom_text_color(db.connection(), "#ddEEff")
            .unwrap()
            .is_some());
        assert_eq!(
            load_reader_appearance(db.connection())
                .unwrap()
                .custom_text_history,
            vec!["#DDEEFF"]
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn writes_clamp_parameters_before_storing() {
        let (dir, db) = temp_db("clamp");
        let mut config = ReaderAppearanceConfig::default();
        config.texture_intensity = 9.0;
        config.texture_scale = 0.01;
        config.custom_paper_history = vec!["bad".into(), "#abcDEF".into()];
        let saved = save_reader_appearance(db.connection(), &config).unwrap();
        assert_eq!(saved.texture_intensity, 1.0);
        assert_eq!(saved.texture_scale, 0.5);
        let loaded = load_reader_appearance(db.connection()).unwrap();
        assert_eq!(loaded.texture_intensity, 1.0);
        assert_eq!(loaded.texture_scale, 0.5);
        assert_eq!(loaded.custom_paper_history, vec!["#ABCDEF"]);
        let _ = fs::remove_dir_all(dir);
    }
}
