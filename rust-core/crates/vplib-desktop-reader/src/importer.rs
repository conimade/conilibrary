//! Minimal ebook-format helpers shared with the library's managed-copy layout.

use std::fs;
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

/// Recursively collects supported ebook files under `folder`, sorted by path.
/// Unsupported files and unreadable entries are ignored so one bad item never
/// aborts a folder import. Symlinked directories are not followed.
pub fn collect_ebook_files_in_folder(folder: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_ebook_files_recursive(folder, &mut files);
    files.sort();
    files
}

fn collect_ebook_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            collect_ebook_files_recursive(&path, out);
        } else if file_type.is_file() && EbookFormat::detect_path(&path).is_some() {
            out.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collect_ebook_files_recursively_filters_and_sorts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let nested = root.join("nested");
        fs::create_dir_all(&nested).unwrap();
        fs::write(root.join("b.TXT"), b"b").unwrap();
        fs::write(root.join("a.epub"), b"a").unwrap();
        fs::write(root.join("ignore.pdf.txt.bak"), b"x").unwrap();
        fs::write(root.join("ignore.png"), b"x").unwrap();
        fs::write(nested.join("c.pdf"), b"c").unwrap();
        fs::write(nested.join("d.text"), b"d").unwrap();

        let files = collect_ebook_files_in_folder(root);
        assert_eq!(
            files,
            vec![
                root.join("a.epub"),
                root.join("b.TXT"),
                nested.join("c.pdf"),
                nested.join("d.text"),
            ]
        );
        assert!(collect_ebook_files_in_folder(&root.join("missing")).is_empty());
    }
}
