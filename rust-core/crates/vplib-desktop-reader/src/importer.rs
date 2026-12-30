//! Minimal ebook-format helpers shared with the library's managed-copy layout.

use std::path::{Path, PathBuf};

/// Supported ebook formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EbookFormat {
    Epub,
    Pdf,
    Txt,
}

impl EbookFormat {
    pub fn detect_path(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_string_lossy().to_ascii_lowercase();
        match extension.as_str() {
            "epub" => Some(Self::Epub),
            "pdf" => Some(Self::Pdf),
            "txt" | "text" => Some(Self::Txt),
            _ => None,
        }
    }

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Epub => "epub",
            Self::Pdf => "pdf",
            Self::Txt => "txt",
        }
    }
}

/// Deterministic non-negative book id derived from the BLAKE3 content hash.
pub fn book_id_from_hash(content_hash: &str, salt: u64) -> i64 {
    let mut prefix: String = content_hash.chars().take(16).collect();
    while prefix.len() < 16 {
        prefix.push('0');
    }
    let value = u64::from_str_radix(&prefix, 16).unwrap_or(0);
    let mut id = value.wrapping_add(salt) & (i64::MAX as u64);
    if id == 0 {
        id = (1_u64.wrapping_add(salt)) & (i64::MAX as u64);
        if id == 0 {
            id = 1;
        }
    }
    id as i64
}

/// Finds the managed copy of a book by content hash across supported formats.
pub fn managed_book_path_for_hash(books_dir: &Path, content_hash: &str) -> Option<PathBuf> {
    if content_hash.trim().is_empty() {
        return None;
    }
    for format in [EbookFormat::Epub, EbookFormat::Txt, EbookFormat::Pdf] {
        let path = managed_book_path(books_dir, content_hash, format);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

/// Path of the managed desktop copy for a content hash (`books/<hash>.<ext>`).
pub fn managed_book_path(books_dir: &Path, content_hash: &str, format: EbookFormat) -> PathBuf {
    let safe_hash: String = content_hash
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .take(64)
        .collect();
    let stem = if safe_hash.is_empty() {
        "unknown"
    } else {
        &safe_hash
    };
    books_dir.join(format!("{stem}.{}", format.extension()))
}
