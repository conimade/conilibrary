//! User-imported reader fonts stored in the app data directory.
//!
//! Imported files are validated (extension, SFNT magic, size limit) and
//! written atomically into `%LOCALAPPDATA%\ConiLibrary\fonts\` with a
//! human-readable `<name>_<hash>.<ext>` filename so the original font name
//! survives restarts and can be shown in the settings picker.

use std::fs;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::platform::win_fonts::SystemCjkFont;

/// Prefix identifying an imported font in persisted reader settings / UI ids.
pub const IMPORT_PREFIX: &str = "file:";
/// Extensions accepted by the reader font importer.
pub const SUPPORTED_EXTENSIONS: &[&str] = &["ttf", "otf", "ttc", "otc"];
const MAX_FONT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_STEM_CHARS: usize = 60;

#[derive(Debug, Error)]
pub enum ImportedFontError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("atomic write failed: {0}")]
    Atomic(#[from] vplib_sync::atomic_fs::AtomicFsError),
    #[error("不支持的字体格式，请选择 .ttf / .otf / .ttc / .otc 文件")]
    UnsupportedExtension,
    #[error("字体文件过大（上限 32MB）")]
    TooLarge,
    #[error("字体文件无效或为空")]
    InvalidFont,
}

/// One imported font file ready to show and resolve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedFont {
    /// Stable settings id (`file:<filename>`).
    pub id: String,
    /// User-visible original font name (without extension).
    pub label: String,
    /// Absolute path of the copied font file.
    pub path: PathBuf,
}

/// One source that could not be imported during a batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedFontFailure {
    pub path: PathBuf,
    pub message: String,
}

/// Result of a multi-file or folder font import.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImportedFontBatch {
    pub imported: Vec<ImportedFont>,
    pub failures: Vec<ImportedFontFailure>,
}

/// Default imported-font directory:
/// `%LOCALAPPDATA%\ConiLibrary\fonts\`.
pub fn default_imported_fonts_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local)
            .join(crate::db::APP_DATA_DIR)
            .join("fonts");
    }
    crate::db::default_db_path()
        .parent()
        .map(|parent| parent.join("fonts"))
        .unwrap_or_else(|| PathBuf::from("fonts"))
}

fn is_supported_extension(extension: &str) -> bool {
    SUPPORTED_EXTENSIONS
        .iter()
        .any(|supported| supported.eq_ignore_ascii_case(extension))
}

fn has_sfnt_magic(bytes: &[u8]) -> bool {
    matches!(
        bytes.get(..4),
        Some(b"ttcf") | Some(b"OTTO") | Some(b"true") | Some([0x00, 0x01, 0x00, 0x00])
    )
}

/// Keeps Unicode characters (CJK, spaces, underscores) while replacing only
/// characters that are illegal in Windows/Android filenames.
pub fn sanitize_import_stem(label: &str) -> String {
    let mut cleaned = String::new();
    for ch in label.chars() {
        if ch.is_control() || matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
            cleaned.push('_');
        } else {
            cleaned.push(ch);
        }
    }
    let cleaned: String = cleaned.trim_matches(|ch: char| ch == '.' || ch.is_whitespace() || ch == '_')
        .chars()
        .take(MAX_STEM_CHARS)
        .collect();
    let cleaned = cleaned.trim_matches(|ch: char| ch == '.' || ch.is_whitespace() || ch == '_');
    if cleaned.is_empty() {
        "font".to_owned()
    } else if is_windows_reserved_name(cleaned) {
        format!("font_{cleaned}")
    } else {
        cleaned.to_owned()
    }
}

fn is_windows_reserved_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    )
}

fn label_from_file_name(file_name: &str) -> String {
    let stem = Path::new(file_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(file_name);
    let label = strip_hash_suffix(stem);
    if label.is_empty() {
        "导入字体".to_owned()
    } else {
        label.to_owned()
    }
}

fn strip_hash_suffix(stem: &str) -> &str {
    if stem.len() > 9 {
        let split = stem.len() - 9;
        if stem.is_char_boundary(split) {
            let (prefix, suffix) = stem.split_at(split);
            if suffix.len() == 9
                && suffix.as_bytes()[0] == b'_'
                && suffix[1..].chars().all(|ch| ch.is_ascii_hexdigit())
                && !prefix.is_empty()
            {
                return prefix;
            }
        }
    }
    stem
}

/// Lists imported fonts under `dir`, sorted by display label.
pub fn list_imported_fonts_in(dir: &Path) -> Vec<ImportedFont> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut fonts = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let extension = Path::new(file_name)
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("");
        if !is_supported_extension(extension) {
            continue;
        }
        fonts.push(ImportedFont {
            id: format!("{IMPORT_PREFIX}{file_name}"),
            label: label_from_file_name(file_name),
            path,
        });
    }
    fonts.sort_by(|left, right| {
        left.label
            .to_lowercase()
            .cmp(&right.label.to_lowercase())
            .then_with(|| left.id.cmp(&right.id))
    });
    fonts
}

/// Lists imported fonts in the default app data directory.
pub fn list_imported_fonts() -> Vec<ImportedFont> {
    list_imported_fonts_in(&default_imported_fonts_dir())
}

/// Copies `source` into `dir` atomically and returns its picker entry.
pub fn import_font_file_to(source: &Path, dir: &Path) -> Result<ImportedFont, ImportedFontError> {
    if source.file_name().and_then(|name| name.to_str()).is_none() {
        return Err(ImportedFontError::InvalidFont);
    }
    let extension = source
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !is_supported_extension(&extension) {
        return Err(ImportedFontError::UnsupportedExtension);
    }
    let metadata = fs::metadata(source)?;
    if metadata.len() > MAX_FONT_BYTES {
        return Err(ImportedFontError::TooLarge);
    }
    let bytes = fs::read(source)?;
    if bytes.len() < 12 || !has_sfnt_magic(&bytes) {
        return Err(ImportedFontError::InvalidFont);
    }
    let original_label = source
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(str::trim)
        .filter(|stem| !stem.is_empty())
        .unwrap_or("导入字体")
        .to_owned();
    let base = sanitize_import_stem(&original_label);
    let digest = blake3::hash(&bytes);
    let hash: String = digest.as_bytes()[..4]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let target_name = format!("{base}_{hash}.{extension}");
    let target = dir.join(&target_name);
    if !target.exists() {
        vplib_sync::atomic_fs::atomic_write(&target, &bytes)?;
    }
    Ok(ImportedFont {
        id: format!("{IMPORT_PREFIX}{target_name}"),
        label: original_label,
        path: target,
    })
}

/// Imports a font file into the default app data fonts directory.
pub fn import_font_file(source: &Path) -> Result<ImportedFont, ImportedFontError> {
    import_font_file_to(source, &default_imported_fonts_dir())
}

/// Recursively collects supported font files under `dir`, sorted by path so
/// batch imports are deterministic across filesystems.
pub fn collect_font_files_in_folder(dir: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if file_type.is_dir() {
                walk(&path, out);
            } else if file_type.is_file() {
                let supported = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(is_supported_extension);
                if supported {
                    out.push(path);
                }
            }
        }
    }

    let mut files = Vec::new();
    if dir.is_dir() {
        walk(dir, &mut files);
    } else if dir
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(is_supported_extension)
    {
        files.push(dir.to_path_buf());
    }
    files.sort_by(|left, right| {
        left.to_string_lossy()
            .to_lowercase()
            .cmp(&right.to_string_lossy().to_lowercase())
            .then_with(|| left.cmp(right))
    });
    files
}

/// Expands selected files/folders and imports every supported font,
/// continuing past individual failures so one bad file never aborts a batch.
pub fn import_font_paths_to(sources: &[PathBuf], dir: &Path) -> ImportedFontBatch {
    let mut batch = ImportedFontBatch::default();
    let mut missing = Vec::new();
    for source in sources {
        if source.is_dir() {
            missing.extend(collect_font_files_in_folder(source));
        } else if source.is_file() {
            missing.push(source.clone());
        } else {
            batch.failures.push(ImportedFontFailure {
                path: source.clone(),
                message: "文件或文件夹不存在".to_owned(),
            });
        }
    }
    for path in missing {
        match import_font_file_to(&path, dir) {
            Ok(font) => {
                if !batch.imported.iter().any(|existing| existing.id == font.id) {
                    batch.imported.push(font);
                }
            }
            Err(error) => batch.failures.push(ImportedFontFailure {
                path,
                message: error.to_string(),
            }),
        }
    }
    batch
}

/// Batch-imports files or folders into the default app data fonts directory.
pub fn import_font_paths(sources: &[PathBuf]) -> ImportedFontBatch {
    import_font_paths_to(sources, &default_imported_fonts_dir())
}

/// Resolves a persisted `file:<filename>` id to raw font bytes.
pub fn resolve_imported_font(id: &str) -> Option<SystemCjkFont> {
    let file_name = id.strip_prefix(IMPORT_PREFIX)?;
    if file_name.is_empty() {
        return None;
    }
    let mut components = Path::new(file_name).components();
    let only_file = matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none();
    if !only_file {
        return None;
    }
    let path = default_imported_fonts_dir().join(file_name);
    let data = fs::read(&path).ok()?;
    if data.len() < 12 || !has_sfnt_magic(&data) {
        return None;
    }
    Some(SystemCjkFont {
        family: id.to_owned(),
        preferred_family: id.to_owned(),
        data,
        face_index: 0,
        source_path: Some(path),
    })
}

/// User-visible label for a persisted font id.
pub fn display_label_for_id(id: &str) -> String {
    match id.strip_prefix(IMPORT_PREFIX) {
        Some(file_name) => label_from_file_name(file_name),
        None => id.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_font_bytes() -> Vec<u8> {
        let mut bytes = vec![0u8; 64];
        bytes[..4].copy_from_slice(&[0x00, 0x01, 0x00, 0x00]);
        bytes
    }

    #[test]
    fn sanitize_preserves_unicode_and_underscores_but_removes_path_chars() {
        assert_eq!(sanitize_import_stem("思源宋体_Regular"), "思源宋体_Regular");
        assert_eq!(sanitize_import_stem("A/B:C*D?E"), "A_B_C_D_E");
        assert_eq!(sanitize_import_stem("..."), "font");
    }

    #[test]
    fn import_list_roundtrip_keeps_original_chinese_label() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("思源宋体_SourceHanSerif.ttf");
        fs::write(&source, fake_font_bytes()).unwrap();
        let dir = temp.path().join("fonts");

        let imported = import_font_file_to(&source, &dir).unwrap();
        assert_eq!(imported.label, "思源宋体_SourceHanSerif");
        assert!(imported.path.is_file());

        let listed = list_imported_fonts_in(&dir);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].label, "思源宋体_SourceHanSerif");
        assert_eq!(listed[0].id, imported.id);
        assert_eq!(display_label_for_id(&imported.id), "思源宋体_SourceHanSerif");

        // Re-importing the same file stays idempotent and keeps the label.
        let again = import_font_file_to(&source, &dir).unwrap();
        assert_eq!(again.id, imported.id);
        assert_eq!(list_imported_fonts_in(&dir).len(), 1);
    }

    #[test]
    fn import_accepts_ttf_otf_ttc_and_otc_font_files() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("fonts");
        let cases: [(&str, &[u8; 4]); 4] = [
            ("sans.ttf", &[0x00, 0x01, 0x00, 0x00]),
            ("serif.otf", b"OTTO"),
            ("collection.ttc", b"ttcf"),
            ("collection.otc", b"ttcf"),
        ];
        for (name, magic) in cases {
            let source = temp.path().join(name);
            let mut bytes = vec![0u8; 64];
            bytes[..4].copy_from_slice(magic);
            fs::write(&source, &bytes).unwrap();
            let imported = import_font_file_to(&source, &dir)
                .unwrap_or_else(|error| panic!("{name} should be accepted: {error}"));
            let extension = source.extension().unwrap().to_str().unwrap();
            assert!(imported.id.ends_with(&format!(".{extension}")));
            assert!(imported.path.is_file());
        }
        let listed = list_imported_fonts_in(&dir);
        assert_eq!(listed.len(), 4);
        assert!(listed.iter().any(|font| font.id.ends_with(".otc")));
    }

    #[test]
    fn import_rejects_unsupported_or_invalid_files() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("fonts");
        let bad_ext = temp.path().join("font.woff");
        fs::write(&bad_ext, fake_font_bytes()).unwrap();
        assert!(matches!(
            import_font_file_to(&bad_ext, &dir),
            Err(ImportedFontError::UnsupportedExtension)
        ));
        let bad_body = temp.path().join("font.ttf");
        fs::write(&bad_body, b"not a font file").unwrap();
        assert!(matches!(
            import_font_file_to(&bad_body, &dir),
            Err(ImportedFontError::InvalidFont)
        ));
    }

    #[test]
    fn legacy_sanitized_filenames_still_have_a_safe_label() {
        assert_eq!(label_from_file_name("font_1a2b3c4d.ttf"), "font");
        assert_eq!(label_from_file_name("My_Font_1a2b3c4d.otf"), "My_Font");
        assert_eq!(label_from_file_name("PlainName.ttf"), "PlainName");
    }

    #[test]
    fn batch_import_supports_multiple_files_and_nested_folders() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("imported");
        let folder = temp.path().join("fonts_collection");
        let nested = folder.join("nested");
        fs::create_dir_all(&nested).unwrap();

        let a = temp.path().join("One.ttf");
        let b = folder.join("Two.otf");
        let c = nested.join("Three.ttc");
        let c_otc = nested.join("Four.otc");
        let ignored = nested.join("readme.txt");
        let bad = nested.join("broken.ttf");
        for path in [&a, &b, &c, &c_otc] {
            fs::write(path, fake_font_bytes()).unwrap();
        }
        fs::write(&ignored, b"not a font").unwrap();
        fs::write(&bad, b"not a font either").unwrap();

        let collected = collect_font_files_in_folder(&folder);
        assert_eq!(collected.len(), 4);
        assert!(collected.iter().all(|path| path != &ignored));

        let batch = import_font_paths_to(&[a.clone(), folder.clone()], &dir);
        assert_eq!(batch.imported.len(), 4);
        assert_eq!(batch.failures.len(), 1);
        assert_eq!(batch.failures[0].path, bad);
        let labels: Vec<_> = batch
            .imported
            .iter()
            .map(|font| font.label.as_str())
            .collect();
        assert!(labels.contains(&"One"));
        assert!(labels.contains(&"Two"));
        assert!(labels.contains(&"Three"));
        assert!(labels.contains(&"Four"));
        assert_eq!(list_imported_fonts_in(&dir).len(), 4);

        // Importing the same folder again stays idempotent.
        let again = import_font_paths_to(&[folder], &dir);
        assert_eq!(again.imported.len(), 3);
        assert_eq!(again.failures.len(), 1);
        assert_eq!(list_imported_fonts_in(&dir).len(), 4);

        let missing = import_font_paths_to(&[temp.path().join("missing.ttf")], &dir);
        assert!(missing.imported.is_empty());
        assert_eq!(missing.failures.len(), 1);
    }
}
