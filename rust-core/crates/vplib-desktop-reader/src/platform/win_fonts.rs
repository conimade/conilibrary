//! Windows native font discovery built on `fontdb`.
//!
//! The desktop host never bundles multi-megabyte CJK fonts. Instead it scans
//! the operating system's font directories (`C:\Windows\Fonts` plus the
//! `%WINDIR%\Fonts` equivalent and optional per-user Windows fonts) on demand
//! and resolves installed Chinese families such as Microsoft YaHei, SimSun,
//! DengXian and Noto Sans SC for both the `egui` overlay and the reader.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use fontdb::{Database, Family, Query, Source};

/// Canonical Windows system font directory required by the desktop spec.
pub const WINDOWS_FONTS_DIR: &str = r"C:\Windows\Fonts";

/// Preferred CJK families in resolution order. English and localized family
/// names are both listed because font name tables vary between Windows
/// editions and installed language packs.
pub const PREFERRED_CJK_FAMILIES: &[&str] = &[
    "Microsoft YaHei",
    "Microsoft YaHei UI",
    "微软雅黑",
    "Noto Sans SC",
    "Noto Sans CJK SC",
    "Source Han Sans SC",
    "思源黑体",
    "DengXian",
    "等线",
    "SimSun",
    "NSimSun",
    "宋体",
    "新宋体",
    "Microsoft JhengHei",
    "微軟正黑體",
    "SimHei",
    "黑体",
    "KaiTi",
    "楷体",
    "FangSong",
    "仿宋",
    "PingFang SC",
    "Hiragino Sans GB",
    "WenQuanYi Micro Hei",
];

/// One resolved system font face ready to be handed to an egui/reader font
/// loader. The font bytes are copied only for the selected face; the full
/// system catalog is dropped immediately afterwards.
#[derive(Debug, Clone)]
pub struct SystemCjkFont {
    /// Actual family name reported by the selected face.
    pub family: String,
    /// Preference entry (English or localized alias) that matched.
    pub preferred_family: String,
    /// Raw font file bytes (TTF/OTF/TTC).
    pub data: Vec<u8>,
    /// Face index inside a TTC collection (0 for single-face fonts).
    pub face_index: u32,
    /// Source file path when the face came from disk.
    pub source_path: Option<PathBuf>,
}

impl SystemCjkFont {
    /// Returns the selected font bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.data
    }

    /// Number of font bytes loaded into memory for this face.
    pub fn byte_len(&self) -> usize {
        self.data.len()
    }

    /// Returns true when the font bytes start with a known SFNT signature
    /// (`ttcf`, TrueType `\0\1\0\0`/`true`, or OpenType `OTTO`).
    pub fn has_valid_sfnt_signature(&self) -> bool {
        let Some(header) = self.data.get(..4) else {
            return false;
        };
        matches!(
            header,
            b"ttcf" | b"OTTO" | b"true" | [0x00, 0x01, 0x00, 0x00]
        )
    }
}

/// Candidate font directories scanned on Windows, in priority order. Existing
/// directories are loaded by [`SystemFontCatalog::load`]; duplicates are
/// removed case-insensitively.
pub fn system_font_scan_dirs() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(windows_dir) = std::env::var_os("WINDIR").or_else(|| std::env::var_os("SystemRoot")) {
        candidates.push(PathBuf::from(windows_dir).join("Fonts"));
    }
    candidates.push(PathBuf::from(WINDOWS_FONTS_DIR));
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(local_app_data)
                .join("Microsoft")
                .join("Windows")
                .join("Fonts"),
        );
    }

    let mut seen = HashSet::new();
    let mut dirs = Vec::new();
    for dir in candidates {
        let key = dir.to_string_lossy().to_ascii_lowercase();
        if seen.insert(key) {
            dirs.push(dir);
        }
    }
    dirs
}

/// A loaded `fontdb` catalog of installed system faces.
pub struct SystemFontCatalog {
    database: Database,
    scanned_dirs: Vec<PathBuf>,
}

impl std::fmt::Debug for SystemFontCatalog {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SystemFontCatalog")
            .field("scanned_dirs", &self.scanned_dirs)
            .field("face_count", &self.database.len())
            .finish()
    }
}

impl Default for SystemFontCatalog {
    fn default() -> Self {
        Self::load()
    }
}

impl SystemFontCatalog {
    /// Scans the Windows font directories. Falls back to `fontdb`'s platform
    /// loader if none of the explicit directories exist (for example in a
    /// stripped-down test environment).
    pub fn load() -> Self {
        let mut database = Database::new();
        let mut scanned_dirs = Vec::new();
        for dir in system_font_scan_dirs() {
            if dir.is_dir() {
                database.load_fonts_dir(&dir);
                scanned_dirs.push(dir);
            }
        }
        if database.is_empty() {
            database.load_system_fonts();
        }
        Self {
            database,
            scanned_dirs,
        }
    }

    /// Directories that were scanned to populate this catalog.
    pub fn scanned_dirs(&self) -> &[PathBuf] {
        &self.scanned_dirs
    }

    /// Number of system font faces discovered.
    pub fn face_count(&self) -> usize {
        self.database.len()
    }

    /// Read-only access to the underlying `fontdb` database.
    pub fn database(&self) -> &Database {
        &self.database
    }

    /// Resolves the first available preferred CJK family.
    pub fn select_cjk_font(&self) -> Option<SystemCjkFont> {
        select_preferred_cjk_font(&self.database, PREFERRED_CJK_FAMILIES)
    }

    /// Resolves a specific installed family (English or localized name).
    pub fn select_family(&self, family: &str) -> Option<SystemCjkFont> {
        select_font_family(&self.database, family)
    }

    /// Lists all installed family names sorted and de-duplicated. Primarily
    /// useful for diagnostics and overlay font pickers.
    pub fn available_families(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .database
            .faces()
            .flat_map(|face| face.families.iter().map(|(family, _)| family.clone()))
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    }
}

/// Picks the first installed family from `preferred` (English or localized
/// alias) and copies its bytes out of `database`. Returns `None` when no
/// preference is installed.
pub fn select_preferred_cjk_font(
    database: &Database,
    preferred: &[&str],
) -> Option<SystemCjkFont> {
    for preferred_family in preferred {
        let families = [Family::Name(preferred_family)];
        let query = Query {
            families: &families,
            weight: fontdb::Weight::NORMAL,
            stretch: fontdb::Stretch::Normal,
            style: fontdb::Style::Normal,
        };
        let Some(face_id) = database.query(&query) else {
            continue;
        };
        let face = database.face(face_id)?;
        let family = face
            .families
            .first()
            .map(|(family, _)| family.clone())
            .unwrap_or_else(|| (*preferred_family).to_owned());
        let source_path = match &face.source {
            Source::File(path) => Some(path.clone()),
            _ => None,
        };
        let Some((data, face_index)) =
            database.with_face_data(face_id, |bytes, index| (bytes.to_vec(), index))
        else {
            continue;
        };
        if data.is_empty() {
            continue;
        }
        return Some(SystemCjkFont {
            family,
            preferred_family: (*preferred_family).to_owned(),
            data,
            face_index,
            source_path,
        });
    }
    None
}

/// Resolves one specific installed family to raw font bytes.
pub fn select_font_family(database: &Database, family: &str) -> Option<SystemCjkFont> {
    let trimmed = family.trim();
    if trimmed.is_empty() {
        return None;
    }
    let families = [Family::Name(trimmed)];
    let query = Query {
        families: &families,
        weight: fontdb::Weight::NORMAL,
        stretch: fontdb::Stretch::Normal,
        style: fontdb::Style::Normal,
    };
    let face_id = database.query(&query)?;
    let face = database.face(face_id)?;
    let resolved_family = face
        .families
        .first()
        .map(|(family, _)| family.clone())
        .unwrap_or_else(|| trimmed.to_owned());
    let source_path = match &face.source {
        Source::File(path) => Some(path.clone()),
        _ => None,
    };
    let (data, face_index) =
        database.with_face_data(face_id, |bytes, index| (bytes.to_vec(), index))?;
    if data.is_empty() {
        return None;
    }
    Some(SystemCjkFont {
        family: resolved_family,
        preferred_family: trimmed.to_owned(),
        data,
        face_index,
        source_path,
    })
}

/// Convenience helper: scans system fonts and returns the best CJK face.
pub fn load_system_cjk_font() -> Option<SystemCjkFont> {
    SystemFontCatalog::load().select_cjk_font()
}

/// Checks whether a path is the canonical Windows system font directory.
pub fn is_windows_system_fonts_dir(path: &Path) -> bool {
    path.to_string_lossy()
        .eq_ignore_ascii_case(WINDOWS_FONTS_DIR)
        || std::env::var_os("WINDIR")
            .map(|windir| {
                Path::new(&windir)
                    .join("Fonts")
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&path.to_string_lossy())
            })
            .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_dirs_prioritise_windows_fonts_and_deduplicate() {
        let dirs = system_font_scan_dirs();
        assert!(!dirs.is_empty());
        assert!(
            dirs.iter().any(|dir| is_windows_system_fonts_dir(dir)),
            "expected C:\\Windows\\Fonts in {dirs:?}"
        );
        let mut keys: Vec<String> = dirs
            .iter()
            .map(|dir| dir.to_string_lossy().to_ascii_lowercase())
            .collect();
        let total = keys.len();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), total, "scan dirs must be unique");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn scans_windows_fonts_and_selects_a_system_cjk_face() {
        let catalog = SystemFontCatalog::load();
        assert!(catalog.face_count() > 0, "no system fonts discovered");
        assert!(
            catalog
                .scanned_dirs()
                .iter()
                .any(|dir| is_windows_system_fonts_dir(dir)),
            "expected C:\\Windows\\Fonts to be scanned, got {:?}",
            catalog.scanned_dirs()
        );
        let font = catalog
            .select_cjk_font()
            .expect("Windows should provide at least one CJK font such as Microsoft YaHei");
        assert!(
            PREFERRED_CJK_FAMILIES.contains(&font.preferred_family.as_str()),
            "unexpected preferred family: {}",
            font.preferred_family
        );
        assert!(font.byte_len() > 100_000, "loaded font is suspiciously tiny");
        assert!(
            font.has_valid_sfnt_signature(),
            "font bytes lack a TTF/OTF/TTC signature"
        );
        if let Some(path) = &font.source_path {
            assert!(path.is_file(), "font path should exist: {}", path.display());
        }

        // Preference order is respected: asking only for a non-installed
        // family yields None instead of silently picking an unrelated font.
        let missing = select_preferred_cjk_font(catalog.database(), &["__ConiLibraryMissingFont__"]);
        assert!(missing.is_none());

        // Asking for a known installed family directly resolves it.
        let families = catalog.available_families();
        if let Some(first_cjk) = PREFERRED_CJK_FAMILIES
            .iter()
            .find(|family| families.iter().any(|installed| installed == *family))
        {
            let direct = select_preferred_cjk_font(catalog.database(), &[first_cjk]).unwrap();
            assert_eq!(direct.preferred_family, *first_cjk);
            assert!(direct.has_valid_sfnt_signature());
        }
    }

    #[test]
    fn convenience_loader_never_bundles_a_font_on_non_windows() {
        // Purely defensive: on Windows the loader is exercised by the test
        // above; other hosts simply must not panic.
        if !cfg!(target_os = "windows") {
            let _ = load_system_cjk_font();
        }
    }
}
