//! Derived parse cache for EPUB/TXT books with a segmented, randomly
//! accessible on-disk layout.
//!
//! Layout (schema version 2):
//!
//! ```text
//! [fixed header][content_hash bytes]
//! [meta section (MessagePack)]
//! [chapter segment 0][chapter segment 1]...
//! [resource section: concatenated resource bytes]
//! [index section (MessagePack)]
//! ```
//!
//! * The header records section offsets/lengths and their BLAKE3 checksums.
//! * The index holds chapter metadata + per-chapter segment offset/len/checksum
//!   and resource directory entries (archive path, offset, len, checksum).
//! * `load_cache_index` reads only the header, meta and index sections; chapter
//!   bodies and image bytes are read lazily on demand.
//!
//! The cache lives exclusively under a caller-provided cache directory and is
//! always safe to delete: EPUB/TXT source files remain the single source of
//! truth. Every cache write follows the crash-safe `write .tmp -> fsync ->
//! rename` pattern, and any mismatch (magic, schema/parser version, content
//! hash, length or checksum) is reported as a recoverable error so callers can
//! silently re-parse the original book.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::epub_loader::{
    load_epub, read_epub_resource, resolve_chapter_resource, EpubBook, EpubChapter,
};
use crate::sanitizer::SemanticBlock;
use crate::txt_loader::{load_txt, TextEncoding, TxtBook};

/// Number of times the cache layer had to run the full source parser.
static PARSE_INVOCATIONS: AtomicUsize = AtomicUsize::new(0);

/// Observable parser invocation counter (used by tests to verify cache hits
/// skip EPUB/TXT parsing entirely).
pub fn parse_invocation_count() -> usize {
    PARSE_INVOCATIONS.load(Ordering::SeqCst)
}

/// Resets the observable parser invocation counter.
pub fn reset_parse_invocation_count() {
    PARSE_INVOCATIONS.store(0, Ordering::SeqCst);
}

/// Magic bytes at the start of every reader cache file.
pub const CACHE_MAGIC: [u8; 4] = *b"CLRC";
/// Current cache schema version. Older schema versions are treated as misses.
pub const CACHE_SCHEMA_VERSION: u32 = 2;
/// Version of the parser/sanitizer output. Bumping invalidates older files.
pub const PARSER_VERSION: u32 = 1;
/// File extension used for reader cache entries.
pub const CACHE_FILE_EXTENSION: &str = "clrc";
/// Default soft cap for the derived reader cache directory (512 MiB).
pub const DEFAULT_CACHE_SIZE_LIMIT_BYTES: u64 = 512 * 1024 * 1024;

const HASH_HEX_LEN: usize = 64;
const CHECKSUM_LEN: usize = 32;
// magic(4) + schema(4) + parser(4) + format(1) + reserved(3) + hash_len(2) +
// source_len(8) + chapter_count(4) + resource_count(4) +
// meta(8+8+32) + index(8+8+32) + resources(8+8+32)
const FIXED_HEADER_LEN: usize =
    4 + 4 + 4 + 1 + 3 + 2 + 8 + 4 + 4 + (8 + 8 + CHECKSUM_LEN) * 3;

/// Book format stored inside a cache entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReaderFormat {
    Epub,
    Txt,
}

impl ReaderFormat {
    pub fn tag(self) -> u8 {
        match self {
            ReaderFormat::Epub => 0,
            ReaderFormat::Txt => 1,
        }
    }

    pub fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            0 => Some(ReaderFormat::Epub),
            1 => Some(ReaderFormat::Txt),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ReaderFormat::Epub => "epub",
            ReaderFormat::Txt => "txt",
        }
    }

    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "epub" => Some(ReaderFormat::Epub),
            "txt" => Some(ReaderFormat::Txt),
            _ => None,
        }
    }
}

/// Error returned when reading/writing cache data fails or the cache is stale,
/// corrupted or incompatible. All variants are recoverable by re-parsing the
/// original book file.
#[derive(Debug, Error)]
pub enum ReaderCacheError {
    #[error("cache I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("cache file is truncated or malformed: {0}")]
    Malformed(String),
    #[error("cache magic mismatch")]
    BadMagic,
    #[error("cache schema version {found} does not match expected {expected}")]
    SchemaVersionMismatch { expected: u32, found: u32 },
    #[error("cache parser version {found} does not match expected {expected}")]
    ParserVersionMismatch { expected: u32, found: u32 },
    #[error("cache content hash does not match source file")]
    ContentHashMismatch,
    #[error("cache format mismatch")]
    FormatMismatch,
    #[error("cache section length mismatch: expected {expected}, found {actual}")]
    LengthMismatch { expected: u64, actual: u64 },
    #[error("cache section checksum mismatch")]
    ChecksumMismatch,
    #[error("cache encode/decode error: {0}")]
    Codec(String),
    #[error("cache chapter index {index} out of range (chapter count {count})")]
    ChapterOutOfRange { index: usize, count: usize },
}

/// Cache file header (stored in little-endian binary form).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReaderCacheHeader {
    pub schema_version: u32,
    pub parser_version: u32,
    pub format: ReaderFormat,
    pub content_hash: String,
    pub source_len: u64,
    pub chapter_count: u32,
    pub resource_count: u32,
    pub meta_offset: u64,
    pub meta_len: u64,
    pub meta_checksum: [u8; CHECKSUM_LEN],
    pub index_offset: u64,
    pub index_len: u64,
    pub index_checksum: [u8; CHECKSUM_LEN],
    pub resources_offset: u64,
    pub resources_len: u64,
    pub resources_checksum: [u8; CHECKSUM_LEN],
}

/// Book-level metadata stored at the start of the cache.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReaderCacheMeta {
    pub title: Option<String>,
    pub author: Option<String>,
    pub language: Option<String>,
    pub txt_encoding: Option<TextEncoding>,
    pub next_char_offset: u64,
    pub image_sizes: HashMap<String, [u32; 2]>,
}

/// One cached chapter (metadata + sanitized blocks).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaderCacheChapter {
    pub id: String,
    pub href: String,
    pub title: String,
    pub blocks: Vec<SemanticBlock>,
    pub start_char_offset: u64,
    pub end_char_offset: u64,
}

/// Full cache payload for a parsed book (legacy convenience container).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReaderCachePayload {
    pub title: Option<String>,
    pub author: Option<String>,
    pub language: Option<String>,
    pub txt_encoding: Option<TextEncoding>,
    pub chapters: Vec<ReaderCacheChapter>,
    pub next_char_offset: u64,
    pub image_sizes: HashMap<String, [u32; 2]>,
    /// Embedded resources (images) keyed by canonical archive path.
    pub resources: HashMap<String, Vec<u8>>,
}

/// Index entry for one chapter segment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaderCacheIndexChapter {
    pub id: String,
    pub href: String,
    pub title: String,
    pub start_char_offset: u64,
    pub end_char_offset: u64,
    pub segment_offset: u64,
    pub segment_len: u64,
    pub segment_checksum: [u8; CHECKSUM_LEN],
}

/// Index entry for one resource (image) segment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaderCacheIndexResource {
    pub archive_path: String,
    pub segment_offset: u64,
    pub segment_len: u64,
    pub segment_checksum: [u8; CHECKSUM_LEN],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ReaderCacheIndexData {
    chapters: Vec<ReaderCacheIndexChapter>,
    resources: Vec<ReaderCacheIndexResource>,
}

/// Lightweight random-access cache handle returned by `load_cache_index`.
///
/// Holds only the header, book metadata and chapter/resource directory. Chapter
/// bodies and image bytes are loaded lazily from `cache_path`.
#[derive(Debug, Clone)]
pub struct ReaderCacheIndex {
    cache_path: PathBuf,
    pub header: ReaderCacheHeader,
    pub meta: ReaderCacheMeta,
    pub chapters: Vec<ReaderCacheIndexChapter>,
    pub resources: Vec<ReaderCacheIndexResource>,
}

impl ReaderCacheIndex {
    pub fn cache_path(&self) -> &Path {
        &self.cache_path
    }

    pub fn chapter_count(&self) -> usize {
        self.chapters.len()
    }

    pub fn content_hash(&self) -> &str {
        &self.header.content_hash
    }

    pub fn format(&self) -> ReaderFormat {
        self.header.format
    }

    pub fn title(&self) -> Option<&str> {
        self.meta.title.as_deref()
    }

    pub fn author(&self) -> Option<&str> {
        self.meta.author.as_deref()
    }
}

/// A validated full cache entry read from disk.
#[derive(Debug, Clone)]
pub struct CachedBook {
    pub header: ReaderCacheHeader,
    pub payload: ReaderCachePayload,
}

/// One loaded chapter returned by [`load_book_cached`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedReaderChapter {
    pub id: String,
    pub href: String,
    pub title: String,
    pub blocks: Vec<SemanticBlock>,
    pub start_char_offset: u64,
    pub end_char_offset: u64,
}

/// Unified cached parse result for EPUB and TXT books.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedReaderBook {
    pub format: ReaderFormat,
    pub title: Option<String>,
    pub author: Option<String>,
    pub language: Option<String>,
    pub txt_encoding: Option<TextEncoding>,
    pub chapters: Vec<LoadedReaderChapter>,
    pub next_char_offset: u64,
    pub image_sizes: HashMap<String, [u32; 2]>,
    /// Embedded image bytes keyed by canonical archive path.
    pub resources: HashMap<String, Vec<u8>>,
}

impl LoadedReaderBook {
    pub fn from_epub(book: &EpubBook, resources: HashMap<String, Vec<u8>>) -> Self {
        Self {
            format: ReaderFormat::Epub,
            title: book.title.clone(),
            author: book.author.clone(),
            language: book.language.clone(),
            txt_encoding: None,
            chapters: book
                .chapters
                .iter()
                .map(|chapter| LoadedReaderChapter {
                    id: chapter.id.clone(),
                    href: chapter.href.clone(),
                    title: chapter.title.clone(),
                    blocks: chapter.blocks.clone(),
                    start_char_offset: chapter.start_char_offset,
                    end_char_offset: chapter.end_char_offset,
                })
                .collect(),
            next_char_offset: book.next_char_offset,
            image_sizes: book.image_sizes.clone(),
            resources,
        }
    }

    pub fn from_txt(book: &TxtBook) -> Self {
        Self {
            format: ReaderFormat::Txt,
            title: None,
            author: None,
            language: None,
            txt_encoding: Some(book.encoding),
            chapters: book
                .chapters
                .iter()
                .map(|chapter| LoadedReaderChapter {
                    id: String::new(),
                    href: String::new(),
                    title: chapter.title.clone(),
                    blocks: chapter.blocks.clone(),
                    start_char_offset: chapter.start_char_offset,
                    end_char_offset: chapter.end_char_offset,
                })
                .collect(),
            next_char_offset: book.next_char_offset,
            image_sizes: HashMap::new(),
            resources: HashMap::new(),
        }
    }

    /// Reconstructs an [`EpubBook`] view for existing EPUB-only callers.
    pub fn to_epub_book(&self) -> EpubBook {
        EpubBook {
            title: self.title.clone(),
            author: self.author.clone(),
            language: self.language.clone(),
            chapters: self
                .chapters
                .iter()
                .map(|chapter| EpubChapter {
                    id: chapter.id.clone(),
                    href: chapter.href.clone(),
                    title: chapter.title.clone(),
                    blocks: chapter.blocks.clone(),
                    start_char_offset: chapter.start_char_offset,
                    end_char_offset: chapter.end_char_offset,
                })
                .collect(),
            next_char_offset: self.next_char_offset,
            image_sizes: self.image_sizes.clone(),
        }
    }

    pub fn to_cache_payload(&self) -> ReaderCachePayload {
        ReaderCachePayload {
            title: self.title.clone(),
            author: self.author.clone(),
            language: self.language.clone(),
            txt_encoding: self.txt_encoding,
            chapters: self
                .chapters
                .iter()
                .map(|chapter| ReaderCacheChapter {
                    id: chapter.id.clone(),
                    href: chapter.href.clone(),
                    title: chapter.title.clone(),
                    blocks: chapter.blocks.clone(),
                    start_char_offset: chapter.start_char_offset,
                    end_char_offset: chapter.end_char_offset,
                })
                .collect(),
            next_char_offset: self.next_char_offset,
            image_sizes: self.image_sizes.clone(),
            resources: self.resources.clone(),
        }
    }

    pub fn from_cache_payload(format: ReaderFormat, payload: ReaderCachePayload) -> Self {
        Self {
            format,
            title: payload.title,
            author: payload.author,
            language: payload.language,
            txt_encoding: payload.txt_encoding,
            chapters: payload
                .chapters
                .into_iter()
                .map(|chapter| LoadedReaderChapter {
                    id: chapter.id,
                    href: chapter.href,
                    title: chapter.title,
                    blocks: chapter.blocks,
                    start_char_offset: chapter.start_char_offset,
                    end_char_offset: chapter.end_char_offset,
                })
                .collect(),
            next_char_offset: payload.next_char_offset,
            image_sizes: payload.image_sizes,
            resources: payload.resources,
        }
    }
}

/// Sanitizes a content hash into a safe cache file stem (no path traversal).
pub fn cache_file_path(cache_dir: &Path, content_hash: &str) -> PathBuf {
    let safe: String = content_hash
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let stem = if safe.is_empty() {
        "missing-hash".to_string()
    } else {
        safe
    };
    cache_dir.join(format!("{stem}.{CACHE_FILE_EXTENSION}"))
}

/// Encodes a full payload into MessagePack bytes.
pub fn encode_payload(
    payload: &ReaderCachePayload,
) -> Result<Vec<u8>, ReaderCacheError> {
    rmp_serde::to_vec(payload).map_err(|err| ReaderCacheError::Codec(err.to_string()))
}

/// Decodes a full payload from MessagePack bytes.
pub fn decode_payload(bytes: &[u8]) -> Result<ReaderCachePayload, ReaderCacheError> {
    rmp_serde::from_slice(bytes).map_err(|err| ReaderCacheError::Codec(err.to_string()))
}

/// Computes the BLAKE3 hex content hash of raw source bytes.
pub fn content_hash_bytes(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Computes the BLAKE3 hex content hash of a file by streaming it.
pub fn content_hash_file(path: &Path) -> Result<String, ReaderCacheError> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

fn write_header_bytes(header: &ReaderCacheHeader) -> Result<Vec<u8>, ReaderCacheError> {
    let hash_bytes = header.content_hash.as_bytes();
    if hash_bytes.len() != HASH_HEX_LEN {
        return Err(ReaderCacheError::Malformed(format!(
            "content hash must be {HASH_HEX_LEN} bytes, got {}",
            hash_bytes.len()
        )));
    }
    let mut out = Vec::with_capacity(FIXED_HEADER_LEN + hash_bytes.len());
    out.extend_from_slice(&CACHE_MAGIC);
    out.extend_from_slice(&header.schema_version.to_le_bytes());
    out.extend_from_slice(&header.parser_version.to_le_bytes());
    out.push(header.format.tag());
    out.extend_from_slice(&[0u8; 3]);
    out.extend_from_slice(&(hash_bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(&header.source_len.to_le_bytes());
    out.extend_from_slice(&header.chapter_count.to_le_bytes());
    out.extend_from_slice(&header.resource_count.to_le_bytes());
    out.extend_from_slice(&header.meta_offset.to_le_bytes());
    out.extend_from_slice(&header.meta_len.to_le_bytes());
    out.extend_from_slice(&header.meta_checksum);
    out.extend_from_slice(&header.index_offset.to_le_bytes());
    out.extend_from_slice(&header.index_len.to_le_bytes());
    out.extend_from_slice(&header.index_checksum);
    out.extend_from_slice(&header.resources_offset.to_le_bytes());
    out.extend_from_slice(&header.resources_len.to_le_bytes());
    out.extend_from_slice(&header.resources_checksum);
    out.extend_from_slice(hash_bytes);
    Ok(out)
}

/// Parses the fixed header + content hash from a reader.
fn read_header_from<R: Read>(reader: &mut R) -> Result<ReaderCacheHeader, ReaderCacheError> {
    let mut fixed = [0u8; FIXED_HEADER_LEN];
    reader.read_exact(&mut fixed).map_err(|err| {
        if err.kind() == io::ErrorKind::UnexpectedEof {
            ReaderCacheError::Malformed("file shorter than header".to_string())
        } else {
            ReaderCacheError::Io(err)
        }
    })?;
    if fixed[..4] != CACHE_MAGIC {
        return Err(ReaderCacheError::BadMagic);
    }
    let read_u32 = |offset: usize| -> u32 {
        u32::from_le_bytes([
            fixed[offset],
            fixed[offset + 1],
            fixed[offset + 2],
            fixed[offset + 3],
        ])
    };
    let read_u64 = |offset: usize| -> u64 {
        u64::from_le_bytes(fixed[offset..offset + 8].try_into().unwrap())
    };
    let read_checksum = |offset: usize| -> [u8; CHECKSUM_LEN] {
        let mut out = [0u8; CHECKSUM_LEN];
        out.copy_from_slice(&fixed[offset..offset + CHECKSUM_LEN]);
        out
    };
    let schema_version = read_u32(4);
    let parser_version = read_u32(8);
    let format_tag = fixed[12];
    let format = ReaderFormat::from_tag(format_tag)
        .ok_or_else(|| ReaderCacheError::Malformed(format!("unknown format tag {format_tag}")))?;
    let hash_len = u16::from_le_bytes([fixed[16], fixed[17]]) as usize;
    if hash_len != HASH_HEX_LEN {
        return Err(ReaderCacheError::Malformed(format!(
            "unexpected content hash length {hash_len}"
        )));
    }
    let source_len = read_u64(18);
    let chapter_count = read_u32(26);
    let resource_count = read_u32(30);
    let meta_offset = read_u64(34);
    let meta_len = read_u64(42);
    let meta_checksum = read_checksum(50);
    let index_offset = read_u64(82);
    let index_len = read_u64(90);
    let index_checksum = read_checksum(98);
    let resources_offset = read_u64(130);
    let resources_len = read_u64(138);
    let resources_checksum = read_checksum(146);
    let mut hash_bytes = vec![0u8; hash_len];
    reader.read_exact(&mut hash_bytes).map_err(|err| {
        if err.kind() == io::ErrorKind::UnexpectedEof {
            ReaderCacheError::Malformed("missing content hash".to_string())
        } else {
            ReaderCacheError::Io(err)
        }
    })?;
    Ok(ReaderCacheHeader {
        schema_version,
        parser_version,
        format,
        content_hash: String::from_utf8_lossy(&hash_bytes).into_owned(),
        source_len,
        chapter_count,
        resource_count,
        meta_offset,
        meta_len,
        meta_checksum,
        index_offset,
        index_len,
        index_checksum,
        resources_offset,
        resources_len,
        resources_checksum,
    })
}

fn validate_header_versions(header: &ReaderCacheHeader) -> Result<(), ReaderCacheError> {
    if header.schema_version != CACHE_SCHEMA_VERSION {
        return Err(ReaderCacheError::SchemaVersionMismatch {
            expected: CACHE_SCHEMA_VERSION,
            found: header.schema_version,
        });
    }
    if header.parser_version != PARSER_VERSION {
        return Err(ReaderCacheError::ParserVersionMismatch {
            expected: PARSER_VERSION,
            found: header.parser_version,
        });
    }
    Ok(())
}

fn read_section<R: Read + Seek>(
    reader: &mut R,
    offset: u64,
    len: u64,
    expected_checksum: &[u8; CHECKSUM_LEN],
    file_len: u64,
) -> Result<Vec<u8>, ReaderCacheError> {
    let end = offset
        .checked_add(len)
        .ok_or_else(|| ReaderCacheError::Malformed("section bounds overflow".to_string()))?;
    if end > file_len {
        return Err(ReaderCacheError::LengthMismatch {
            expected: end,
            actual: file_len,
        });
    }
    reader.seek(SeekFrom::Start(offset))?;
    let mut bytes = vec![0u8; len as usize];
    reader.read_exact(&mut bytes)?;
    let checksum = *blake3::hash(&bytes).as_bytes();
    if &checksum != expected_checksum {
        return Err(ReaderCacheError::ChecksumMismatch);
    }
    Ok(bytes)
}

/// Loads only the header, book metadata and chapter/resource directory from the
/// cache file at `path`, validating versions and content hash without touching
/// chapter bodies or resource bytes.
pub fn read_cache_index(
    path: &Path,
    expected_content_hash: &str,
) -> Result<ReaderCacheIndex, ReaderCacheError> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    let header = read_header_from(&mut file)?;
    validate_header_versions(&header)?;
    if header.content_hash != expected_content_hash {
        return Err(ReaderCacheError::ContentHashMismatch);
    }
    let meta_bytes = read_section(
        &mut file,
        header.meta_offset,
        header.meta_len,
        &header.meta_checksum,
        file_len,
    )?;
    let meta: ReaderCacheMeta = rmp_serde::from_slice(&meta_bytes)
        .map_err(|err| ReaderCacheError::Codec(err.to_string()))?;
    let index_bytes = read_section(
        &mut file,
        header.index_offset,
        header.index_len,
        &header.index_checksum,
        file_len,
    )?;
    let index_data: ReaderCacheIndexData = rmp_serde::from_slice(&index_bytes)
        .map_err(|err| ReaderCacheError::Codec(err.to_string()))?;
    if index_data.chapters.len() != header.chapter_count as usize
        || index_data.resources.len() != header.resource_count as usize
    {
        return Err(ReaderCacheError::Malformed(
            "index entry count does not match header".to_string(),
        ));
    }
    // Best-effort LRU touch: bump mtime on every validated cache hit so
    // size-based cleanup evicts least-recently-opened entries first.
    touch_cache_file(path);
    Ok(ReaderCacheIndex {
        cache_path: path.to_path_buf(),
        header,
        meta,
        chapters: index_data.chapters,
        resources: index_data.resources,
    })
}

fn touch_cache_file(path: &Path) {
    if let Ok(file) = OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(std::time::SystemTime::now());
    }
}

/// Reads only the cache header (validates magic/version).
pub fn read_cache_header(path: &Path) -> Result<ReaderCacheHeader, ReaderCacheError> {
    let mut file = File::open(path)?;
    let header = read_header_from(&mut file)?;
    validate_header_versions(&header)?;
    Ok(header)
}

/// Loads a cache index by content hash directly from `cache_dir`.
pub fn load_cache_index_for_hash(
    content_hash: &str,
    cache_dir: &Path,
) -> Result<ReaderCacheIndex, ReaderCacheError> {
    let path = cache_file_path(cache_dir, content_hash);
    read_cache_index(&path, content_hash)
}

/// Loads a cache index for the source book at `file_path` (hashing the source
/// file to locate the content-hash-keyed cache entry). Only header/meta/index
/// sections of the cache are read.
pub fn load_cache_index(
    file_path: &Path,
    cache_dir: &Path,
) -> Result<ReaderCacheIndex, ReaderCacheError> {
    let extension = file_path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("");
    let format = ReaderFormat::from_extension(extension).ok_or_else(|| {
        ReaderCacheError::Malformed(format!("unsupported book format: {extension}"))
    })?;
    let content_hash = content_hash_file(file_path)?;
    let index = load_cache_index_for_hash(&content_hash, cache_dir)?;
    if index.header.format != format {
        return Err(ReaderCacheError::FormatMismatch);
    }
    Ok(index)
}

/// Loads one chapter's sanitized blocks by seeking directly to its segment.
pub fn load_cached_chapter(
    index: &ReaderCacheIndex,
    chapter_index: usize,
) -> Result<ReaderCacheChapter, ReaderCacheError> {
    let count = index.chapters.len();
    let entry = index
        .chapters
        .get(chapter_index)
        .ok_or(ReaderCacheError::ChapterOutOfRange {
            index: chapter_index,
            count,
        })?;
    let mut file = File::open(&index.cache_path)?;
    let file_len = file.metadata()?.len();
    let bytes = read_section(
        &mut file,
        entry.segment_offset,
        entry.segment_len,
        &entry.segment_checksum,
        file_len,
    )?;
    let blocks: Vec<SemanticBlock> = rmp_serde::from_slice(&bytes)
        .map_err(|err| ReaderCacheError::Codec(err.to_string()))?;
    Ok(ReaderCacheChapter {
        id: entry.id.clone(),
        href: entry.href.clone(),
        title: entry.title.clone(),
        blocks,
        start_char_offset: entry.start_char_offset,
        end_char_offset: entry.end_char_offset,
    })
}

fn load_resource_entry(
    index: &ReaderCacheIndex,
    entry: &ReaderCacheIndexResource,
) -> Result<Vec<u8>, ReaderCacheError> {
    let mut file = File::open(&index.cache_path)?;
    let file_len = file.metadata()?.len();
    read_section(
        &mut file,
        entry.segment_offset,
        entry.segment_len,
        &entry.segment_checksum,
        file_len,
    )
}

/// Loads one packaged resource (e.g. an image) by archive path, or `None` when
/// the resource is absent or its segment is corrupted.
pub fn load_cached_resource(index: &ReaderCacheIndex, archive_path: &str) -> Option<Vec<u8>> {
    let entry = index
        .resources
        .iter()
        .find(|entry| entry.archive_path == archive_path)?;
    load_resource_entry(index, entry).ok()
}

fn load_book_from_index(index: &ReaderCacheIndex) -> Result<LoadedReaderBook, ReaderCacheError> {
    let mut chapters = Vec::with_capacity(index.chapters.len());
    for chapter_index in 0..index.chapters.len() {
        chapters.push(load_cached_chapter(index, chapter_index)?);
    }
    let mut resources = HashMap::with_capacity(index.resources.len());
    for entry in &index.resources {
        let bytes = load_resource_entry(index, entry)?;
        resources.insert(entry.archive_path.clone(), bytes);
    }
    Ok(LoadedReaderBook {
        format: index.header.format,
        title: index.meta.title.clone(),
        author: index.meta.author.clone(),
        language: index.meta.language.clone(),
        txt_encoding: index.meta.txt_encoding,
        chapters: chapters
            .into_iter()
            .map(|chapter| LoadedReaderChapter {
                id: chapter.id,
                href: chapter.href,
                title: chapter.title,
                blocks: chapter.blocks,
                start_char_offset: chapter.start_char_offset,
                end_char_offset: chapter.end_char_offset,
            })
            .collect(),
        next_char_offset: index.meta.next_char_offset,
        image_sizes: index.meta.image_sizes.clone(),
        resources,
    })
}

/// Reads and validates a full cache file at `path`.
pub fn read_cache(
    path: &Path,
    expected_content_hash: &str,
) -> Result<CachedBook, ReaderCacheError> {
    let index = read_cache_index(path, expected_content_hash)?;
    let loaded = load_book_from_index(&index)?;
    let header = index.header;
    let payload = ReaderCachePayload {
        title: loaded.title,
        author: loaded.author,
        language: loaded.language,
        txt_encoding: loaded.txt_encoding,
        chapters: loaded
            .chapters
            .into_iter()
            .map(|chapter| ReaderCacheChapter {
                id: chapter.id,
                href: chapter.href,
                title: chapter.title,
                blocks: chapter.blocks,
                start_char_offset: chapter.start_char_offset,
                end_char_offset: chapter.end_char_offset,
            })
            .collect(),
        next_char_offset: loaded.next_char_offset,
        image_sizes: loaded.image_sizes,
        resources: loaded.resources,
    };
    Ok(CachedBook { header, payload })
}

/// Loads an EPUB/TXT book using the derived parse cache in `cache_dir`.
///
/// Cache hit: reads and validates the cache only; the source archive/text
/// parser is never invoked. Cache miss/corruption/version mismatch: parses the
/// original file, atomically writes a fresh cache, and ignores write failures
/// (e.g. read-only cache directory) so opening the book still succeeds.
pub fn load_book_cached(
    file_path: &Path,
    content_hash: &str,
    cache_dir: &Path,
) -> Result<LoadedReaderBook, ReaderCacheError> {
    let extension = file_path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("");
    let format = ReaderFormat::from_extension(extension).ok_or_else(|| {
        ReaderCacheError::Malformed(format!("unsupported book format: {extension}"))
    })?;
    if let Ok(index) = load_cache_index_for_hash(content_hash, cache_dir) {
        if index.header.format == format {
            if let Ok(book) = load_book_from_index(&index) {
                return Ok(book);
            }
        }
    }

    let bytes = fs::read(file_path)?;
    let source_len = bytes.len() as u64;
    PARSE_INVOCATIONS.fetch_add(1, Ordering::SeqCst);
    let loaded = match format {
        ReaderFormat::Epub => {
            let epub = load_epub(&bytes).map_err(|err| ReaderCacheError::Codec(err.to_string()))?;
            let resources = collect_epub_resources(&epub, &bytes);
            LoadedReaderBook::from_epub(&epub, resources)
        }
        ReaderFormat::Txt => {
            let txt = load_txt(&bytes);
            LoadedReaderBook::from_txt(&txt)
        }
    };

    let payload = loaded.to_cache_payload();
    let header = ReaderCacheHeader {
        schema_version: CACHE_SCHEMA_VERSION,
        parser_version: PARSER_VERSION,
        format,
        content_hash: content_hash.to_string(),
        source_len,
        chapter_count: 0,
        resource_count: 0,
        meta_offset: 0,
        meta_len: 0,
        meta_checksum: [0u8; CHECKSUM_LEN],
        index_offset: 0,
        index_len: 0,
        index_checksum: [0u8; CHECKSUM_LEN],
        resources_offset: 0,
        resources_len: 0,
        resources_checksum: [0u8; CHECKSUM_LEN],
    };
    let cache_path = cache_file_path(cache_dir, content_hash);
    if let Err(error) = write_cache_atomic(&cache_path, &header, &payload) {
        log::warn!(
            "vplib-reader: failed to write reader cache {}: {error}",
            cache_path.display()
        );
    }
    Ok(loaded)
}

/// Atomically writes a segmented cache file built from `payload`.
///
/// Only header identity fields (`schema_version`, `parser_version`, `format`,
/// `content_hash`, `source_len`) are taken from `header`; offsets, counts and
/// checksums are computed here.
pub fn write_cache_atomic(
    path: &Path,
    header: &ReaderCacheHeader,
    payload: &ReaderCachePayload,
) -> Result<(), ReaderCacheError> {
    let meta = ReaderCacheMeta {
        title: payload.title.clone(),
        author: payload.author.clone(),
        language: payload.language.clone(),
        txt_encoding: payload.txt_encoding,
        next_char_offset: payload.next_char_offset,
        image_sizes: payload.image_sizes.clone(),
    };
    let meta_bytes = rmp_serde::to_vec(&meta)
        .map_err(|err| ReaderCacheError::Codec(err.to_string()))?;
    let meta_checksum = *blake3::hash(&meta_bytes).as_bytes();

    let mut file_bytes = Vec::new();
    file_bytes.resize(FIXED_HEADER_LEN + HASH_HEX_LEN, 0u8);

    let meta_offset = file_bytes.len() as u64;
    file_bytes.extend_from_slice(&meta_bytes);

    let mut chapter_entries = Vec::with_capacity(payload.chapters.len());
    for chapter in &payload.chapters {
        let blocks_bytes = rmp_serde::to_vec(&chapter.blocks)
            .map_err(|err| ReaderCacheError::Codec(err.to_string()))?;
        let checksum = *blake3::hash(&blocks_bytes).as_bytes();
        let segment_offset = file_bytes.len() as u64;
        let segment_len = blocks_bytes.len() as u64;
        file_bytes.extend_from_slice(&blocks_bytes);
        chapter_entries.push(ReaderCacheIndexChapter {
            id: chapter.id.clone(),
            href: chapter.href.clone(),
            title: chapter.title.clone(),
            start_char_offset: chapter.start_char_offset,
            end_char_offset: chapter.end_char_offset,
            segment_offset,
            segment_len,
            segment_checksum: checksum,
        });
    }

    let resources_offset = file_bytes.len() as u64;
    let mut resource_entries = Vec::new();
    // Deterministic ordering keeps cache files reproducible across runs.
    let mut resource_keys: Vec<&String> = payload.resources.keys().collect();
    resource_keys.sort();
    for archive_path in resource_keys {
        let bytes = &payload.resources[archive_path];
        let checksum = *blake3::hash(bytes).as_bytes();
        let segment_offset = file_bytes.len() as u64;
        let segment_len = bytes.len() as u64;
        file_bytes.extend_from_slice(bytes);
        resource_entries.push(ReaderCacheIndexResource {
            archive_path: archive_path.clone(),
            segment_offset,
            segment_len,
            segment_checksum: checksum,
        });
    }
    let resources_len = file_bytes.len() as u64 - resources_offset;
    let resources_section_hash =
        *blake3::hash(&file_bytes[resources_offset as usize..]).as_bytes();

    let index_offset = file_bytes.len() as u64;
    let index_data = ReaderCacheIndexData {
        chapters: chapter_entries,
        resources: resource_entries,
    };
    let index_bytes = rmp_serde::to_vec(&index_data)
        .map_err(|err| ReaderCacheError::Codec(err.to_string()))?;
    let index_checksum = *blake3::hash(&index_bytes).as_bytes();
    file_bytes.extend_from_slice(&index_bytes);
    let index_len = index_bytes.len() as u64;

    let final_header = ReaderCacheHeader {
        schema_version: header.schema_version,
        parser_version: header.parser_version,
        format: header.format,
        content_hash: header.content_hash.clone(),
        source_len: header.source_len,
        chapter_count: index_data.chapters.len() as u32,
        resource_count: index_data.resources.len() as u32,
        meta_offset,
        meta_len: meta_bytes.len() as u64,
        meta_checksum,
        index_offset,
        index_len,
        index_checksum,
        resources_offset,
        resources_len,
        resources_checksum: resources_section_hash,
    };
    let header_bytes = write_header_bytes(&final_header)?;
    if header_bytes.len() != FIXED_HEADER_LEN + HASH_HEX_LEN {
        return Err(ReaderCacheError::Malformed(
            "internal header length mismatch".to_string(),
        ));
    }
    file_bytes[..header_bytes.len()].copy_from_slice(&header_bytes);
    write_tmp_and_rename(path, &file_bytes)
}

/// Writes raw bytes to `path` atomically via `.tmp -> fsync -> rename`.
pub fn write_tmp_and_rename(path: &Path, data: &[u8]) -> Result<(), ReaderCacheError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let file_name = path
        .file_name()
        .ok_or_else(|| ReaderCacheError::Malformed("cache path has no file name".to_string()))?;
    let tmp_name = format!("{}.tmp", file_name.to_string_lossy());
    let tmp_path = path.with_file_name(tmp_name);
    let result = (|| -> Result<(), ReaderCacheError> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp_path)?;
        file.write_all(data)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    } else {
        sync_parent_dir(path.parent());
    }
    result
}

/// Summary returned by [`cleanup_reader_cache`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CacheCleanupReport {
    pub removed_stale_or_corrupt: usize,
    pub removed_missing_source: usize,
    pub removed_lru: usize,
    pub bytes_after: u64,
}

/// Parses or rebuilds the derived parse cache for one book file.
///
/// Used for low-priority post-import warm-up. Failures are recoverable and
/// callers may simply log them; the source file is never modified.
pub fn warm_cache(
    file_path: &Path,
    content_hash: &str,
    cache_dir: &Path,
) -> Result<(), ReaderCacheError> {
    load_book_cached(file_path, content_hash, cache_dir).map(|_| ())
}

/// Returns true for regular `.clrc` files directly inside `cache_dir`.
/// Symlinks and subdirectories are ignored so cleanup can never escape the
/// cache directory.
fn is_cache_entry(path: &Path) -> bool {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return false;
    }
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(CACHE_FILE_EXTENSION))
}

fn list_cache_entries(cache_dir: &Path) -> Result<Vec<PathBuf>, ReaderCacheError> {
    let mut entries = Vec::new();
    let read_dir = match fs::read_dir(cache_dir) {
        Ok(read_dir) => read_dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(entries),
        Err(error) => return Err(ReaderCacheError::Io(error)),
    };
    for entry in read_dir {
        let entry = entry?;
        let path = entry.path();
        if is_cache_entry(&path) {
            entries.push(path);
        }
    }
    Ok(entries)
}

/// Removes cache files whose header is corrupt or whose schema/parser version
/// does not match the current build. Only `.clrc` files inside `cache_dir` are
/// touched.
pub fn cleanup_stale_versions(cache_dir: &Path) -> Result<usize, ReaderCacheError> {
    let mut removed = 0;
    for path in list_cache_entries(cache_dir)? {
        if read_cache_header(&path).is_ok() {
            continue;
        }
        match fs::remove_file(&path) {
            Ok(()) => removed += 1,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                log::warn!(
                    "vplib-reader: failed to remove stale cache {}: {error}",
                    path.display()
                );
            }
        }
    }
    Ok(removed)
}

/// Removes cache entries whose managed original file (`books/<hash>.<ext>`) no
/// longer exists. Never deletes or alters any file outside `cache_dir`.
pub fn cleanup_cache_for_missing_sources(
    cache_dir: &Path,
    books_dir: &Path,
) -> Result<usize, ReaderCacheError> {
    let stems = list_source_stems(books_dir)?;
    let mut removed = 0;
    for path in list_cache_entries(cache_dir)? {
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if stems.contains(stem) {
            continue;
        }
        match fs::remove_file(&path) {
            Ok(()) => removed += 1,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                log::warn!(
                    "vplib-reader: failed to remove orphan cache {}: {error}",
                    path.display()
                );
            }
        }
    }
    Ok(removed)
}

fn list_source_stems(books_dir: &Path) -> Result<std::collections::HashSet<String>, ReaderCacheError> {
    let mut stems = std::collections::HashSet::new();
    let read_dir = match fs::read_dir(books_dir) {
        Ok(read_dir) => read_dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(stems),
        Err(error) => return Err(ReaderCacheError::Io(error)),
    };
    for entry in read_dir {
        let entry = entry?;
        let path = entry.path();
        if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) {
            stems.insert(stem.to_string());
        }
    }
    Ok(stems)
}

/// Evicts least-recently-modified cache entries until total size is within
/// `max_total_bytes`. Only `.clrc` files inside `cache_dir` are considered.
pub fn enforce_cache_size_limit(
    cache_dir: &Path,
    max_total_bytes: u64,
) -> Result<usize, ReaderCacheError> {
    let mut entries = Vec::new();
    let mut total: u64 = 0;
    for path in list_cache_entries(cache_dir)? {
        let metadata = match fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        let modified = metadata.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        total = total.saturating_add(metadata.len());
        entries.push((modified, path, metadata.len()));
    }
    if total <= max_total_bytes {
        return Ok(0);
    }
    // Oldest first; ties broken deterministically by path.
    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut removed = 0;
    for (_, path, len) in entries {
        if total <= max_total_bytes {
            break;
        }
        match fs::remove_file(&path) {
            Ok(()) => {
                removed += 1;
                total = total.saturating_sub(len);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                total = total.saturating_sub(len);
            }
            Err(error) => {
                log::warn!(
                    "vplib-reader: failed to evict cache {}: {error}",
                    path.display()
                );
            }
        }
    }
    Ok(removed)
}

/// Runs the full cache lifecycle: purge stale/corrupt versions, drop entries
/// whose managed source disappeared, then enforce the size cap via LRU.
/// Only files matching `*.clrc` directly inside `cache_dir` are touched.
pub fn cleanup_reader_cache(
    cache_dir: &Path,
    books_dir: &Path,
    max_total_bytes: u64,
) -> CacheCleanupReport {
    let mut report = CacheCleanupReport::default();
    match cleanup_stale_versions(cache_dir) {
        Ok(count) => report.removed_stale_or_corrupt = count,
        Err(error) => log::warn!("vplib-reader: stale cache cleanup failed: {error}"),
    }
    match cleanup_cache_for_missing_sources(cache_dir, books_dir) {
        Ok(count) => report.removed_missing_source = count,
        Err(error) => log::warn!("vplib-reader: orphan cache cleanup failed: {error}"),
    }
    match enforce_cache_size_limit(cache_dir, max_total_bytes) {
        Ok(count) => report.removed_lru = count,
        Err(error) => log::warn!("vplib-reader: LRU cache cleanup failed: {error}"),
    }
    report.bytes_after = list_cache_entries(cache_dir)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|path| fs::metadata(path).ok())
        .map(|metadata| metadata.len())
        .sum();
    report
}

#[cfg(unix)]
fn sync_parent_dir(parent: Option<&Path>) {
    if let Some(parent) = parent {
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
    }
}

#[cfg(not(unix))]
fn sync_parent_dir(_parent: Option<&Path>) {}

fn collect_epub_resources(book: &EpubBook, source_bytes: &[u8]) -> HashMap<String, Vec<u8>> {
    let mut resources = HashMap::new();
    for chapter in &book.chapters {
        for block in &chapter.blocks {
            let SemanticBlock::Image { src, .. } = block else {
                continue;
            };
            let archive_path = resolve_chapter_resource(&chapter.href, src);
            if resources.contains_key(&archive_path) {
                continue;
            }
            if let Some(resource) = read_epub_resource(source_bytes, &archive_path) {
                resources.insert(archive_path, resource);
            }
        }
    }
    resources
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sanitizer::{StyleColor, TextStyle, TextSpan};
    use crate::style::FontKind;
    use tempfile::TempDir;

    fn sample_payload() -> ReaderCachePayload {
        let span = TextSpan {
            text: "你好，世界".to_string(),
            style: TextStyle {
                bold: true,
                text_color: Some(StyleColor::rgba(1, 2, 3, 255)),
                font_kind: FontKind::Serif,
                ..TextStyle::default()
            },
            char_offset: 0,
        };
        let block = SemanticBlock::Paragraph {
            spans: vec![span],
            char_offset: 0,
            char_len: 5,
        };
        let mut image_sizes = HashMap::new();
        image_sizes.insert("OEBPS/images/cover.png".to_string(), [320, 200]);
        let mut resources = HashMap::new();
        resources.insert(
            "OEBPS/images/cover.png".to_string(),
            vec![0x89, b'P', b'N', b'G', 1, 2, 3],
        );
        ReaderCachePayload {
            title: Some("测试图书".to_string()),
            author: Some("测试作者".to_string()),
            language: Some("zh-CN".to_string()),
            txt_encoding: None,
            chapters: vec![
                ReaderCacheChapter {
                    id: "chap1".to_string(),
                    href: "OEBPS/chapter1.xhtml".to_string(),
                    title: "第一章".to_string(),
                    blocks: vec![block],
                    start_char_offset: 0,
                    end_char_offset: 6,
                },
                ReaderCacheChapter {
                    id: "chap2".to_string(),
                    href: "OEBPS/chapter2.xhtml".to_string(),
                    title: "第二章".to_string(),
                    blocks: vec![SemanticBlock::Paragraph {
                        spans: vec![TextSpan {
                            text: "第二章正文".to_string(),
                            style: TextStyle::default(),
                            char_offset: 6,
                        }],
                        char_offset: 6,
                        char_len: 5,
                    }],
                    start_char_offset: 6,
                    end_char_offset: 12,
                },
            ],
            next_char_offset: 12,
            image_sizes,
            resources,
        }
    }

    fn sample_header(hash: &str) -> ReaderCacheHeader {
        ReaderCacheHeader {
            schema_version: CACHE_SCHEMA_VERSION,
            parser_version: PARSER_VERSION,
            format: ReaderFormat::Epub,
            content_hash: hash.to_string(),
            source_len: 1234,
            chapter_count: 0,
            resource_count: 0,
            meta_offset: 0,
            meta_len: 0,
            meta_checksum: [0u8; CHECKSUM_LEN],
            index_offset: 0,
            index_len: 0,
            index_checksum: [0u8; CHECKSUM_LEN],
            resources_offset: 0,
            resources_len: 0,
            resources_checksum: [0u8; CHECKSUM_LEN],
        }
    }

    fn const_hash() -> String {
        blake3::hash(b"source-epub-bytes").to_hex().to_string()
    }

    /// Rewrites version fields inside an existing cache file (header is fixed).
    fn patch_header_version(path: &Path, schema: Option<u32>, parser: Option<u32>) {
        let mut bytes = fs::read(path).unwrap();
        if let Some(schema) = schema {
            bytes[4..8].copy_from_slice(&schema.to_le_bytes());
        }
        if let Some(parser) = parser {
            bytes[8..12].copy_from_slice(&parser.to_le_bytes());
        }
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn write_read_roundtrip_and_no_tmp_left() {
        let dir = TempDir::new().unwrap();
        let hash = const_hash();
        let path = cache_file_path(dir.path(), &hash);
        let payload = sample_payload();
        write_cache_atomic(&path, &sample_header(&hash), &payload).unwrap();

        let loaded = read_cache(&path, &hash).unwrap();
        assert_eq!(loaded.payload, payload);
        assert_eq!(loaded.header.format, ReaderFormat::Epub);
        assert_eq!(loaded.header.content_hash, hash);
        assert_eq!(loaded.header.chapter_count, 2);
        assert_eq!(loaded.header.resource_count, 1);

        let files: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(files.len(), 1);
        assert!(!files.iter().any(|name| name.ends_with(".tmp")));
    }

    #[test]
    fn truncated_file_is_rejected() {
        let dir = TempDir::new().unwrap();
        let hash = const_hash();
        let path = cache_file_path(dir.path(), &hash);
        write_cache_atomic(&path, &sample_header(&hash), &sample_payload()).unwrap();
        let bytes = fs::read(&path).unwrap();
        let truncated = &bytes[..bytes.len() / 2];
        fs::write(&path, truncated).unwrap();
        assert!(read_cache(&path, &hash).is_err());
    }

    #[test]
    fn bit_flip_corruption_is_rejected() {
        let dir = TempDir::new().unwrap();
        let hash = const_hash();
        let path = cache_file_path(dir.path(), &hash);
        write_cache_atomic(&path, &sample_header(&hash), &sample_payload()).unwrap();
        let mut bytes = fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0x01;
        fs::write(&path, bytes).unwrap();
        assert!(matches!(
            read_cache(&path, &hash),
            Err(ReaderCacheError::ChecksumMismatch) | Err(ReaderCacheError::Codec(_))
        ));
    }

    #[test]
    fn version_mismatch_is_rejected() {
        let dir = TempDir::new().unwrap();
        let hash = const_hash();
        let path = cache_file_path(dir.path(), &hash);
        write_cache_atomic(&path, &sample_header(&hash), &sample_payload()).unwrap();

        patch_header_version(&path, Some(CACHE_SCHEMA_VERSION + 1), None);
        assert!(matches!(
            read_cache(&path, &hash),
            Err(ReaderCacheError::SchemaVersionMismatch { .. })
        ));

        patch_header_version(&path, Some(CACHE_SCHEMA_VERSION), Some(PARSER_VERSION + 1));
        assert!(matches!(
            read_cache(&path, &hash),
            Err(ReaderCacheError::ParserVersionMismatch { .. })
        ));
    }

    #[test]
    fn content_hash_mismatch_is_rejected() {
        let dir = TempDir::new().unwrap();
        let hash = const_hash();
        let path = cache_file_path(dir.path(), &hash);
        write_cache_atomic(&path, &sample_header(&hash), &sample_payload()).unwrap();
        assert!(matches!(
            read_cache(&path, "different-hash"),
            Err(ReaderCacheError::ContentHashMismatch)
        ));
    }

    #[test]
    fn write_failure_leaves_no_tmp_file() {
        let dir = TempDir::new().unwrap();
        let blocker = dir.path().join("not-a-dir");
        fs::write(&blocker, b"x").unwrap();
        let path = blocker.join("cache.clrc");
        assert!(write_tmp_and_rename(&path, b"data").is_err());
        assert!(!dir.path().join("not-a-dir.tmp").exists());
    }

    // ----- R03 segmented index / lazy chapter tests -----

    #[test]
    fn index_load_reads_only_metadata_and_index_not_chapter_segments() {
        let dir = TempDir::new().unwrap();
        let hash = const_hash();
        let path = cache_file_path(dir.path(), &hash);
        let payload = sample_payload();
        write_cache_atomic(&path, &sample_header(&hash), &payload).unwrap();

        // Corrupt chapter segment bytes directly on disk; index load must still
        // succeed (proving it never read chapter bodies).
        let index = read_cache_index(&path, &hash).unwrap();
        assert_eq!(index.chapter_count(), 2);
        assert_eq!(index.title(), Some("测试图书"));
        assert_eq!(index.chapters[0].title, "第一章");
        assert_eq!(index.chapters[1].start_char_offset, 6);
        assert_eq!(index.resources.len(), 1);

        let seg_offset = index.chapters[0].segment_offset as usize;
        let mut bytes = fs::read(&path).unwrap();
        bytes[seg_offset] ^= 0xFF;
        fs::write(&path, &bytes).unwrap();

        let reloaded = read_cache_index(&path, &hash).unwrap();
        assert_eq!(reloaded.chapter_count(), 2);
        // The corrupted chapter (0) errors, the intact chapter (1) still loads.
        assert!(load_cached_chapter(&reloaded, 0).is_err());
        let chapter1 = load_cached_chapter(&reloaded, 1).unwrap();
        assert_eq!(chapter1, payload.chapters[1]);
        // Resource still loads.
        assert_eq!(
            load_cached_resource(&reloaded, "OEBPS/images/cover.png").as_deref(),
            payload.resources.get("OEBPS/images/cover.png").map(Vec::as_slice)
        );
    }

    #[test]
    fn random_chapter_reads_match_full_payload() {
        let dir = TempDir::new().unwrap();
        let hash = const_hash();
        let path = cache_file_path(dir.path(), &hash);
        let payload = sample_payload();
        write_cache_atomic(&path, &sample_header(&hash), &payload).unwrap();
        let index = read_cache_index(&path, &hash).unwrap();
        for (i, expected) in payload.chapters.iter().enumerate() {
            let chapter = load_cached_chapter(&index, i).unwrap();
            assert_eq!(&chapter, expected);
        }
    }

    #[test]
    fn out_of_range_chapter_returns_explicit_error() {
        let dir = TempDir::new().unwrap();
        let hash = const_hash();
        let path = cache_file_path(dir.path(), &hash);
        write_cache_atomic(&path, &sample_header(&hash), &sample_payload()).unwrap();
        let index = read_cache_index(&path, &hash).unwrap();
        match load_cached_chapter(&index, 99) {
            Err(ReaderCacheError::ChapterOutOfRange { index, count }) => {
                assert_eq!(index, 99);
                assert_eq!(count, 2);
            }
            other => panic!("expected ChapterOutOfRange, got {other:?}"),
        }
    }

    #[test]
    fn load_cache_index_by_source_path_resolves_content_hash() {
        let dir = TempDir::new().unwrap();
        let cache_dir = dir.path().join("cache");
        let source = dir.path().join("book.epub");
        fs::write(&source, b"some-epub-bytes").unwrap();
        let hash = content_hash_file(&source).unwrap();
        let path = cache_file_path(&cache_dir, &hash);
        write_cache_atomic(&path, &sample_header(&hash), &sample_payload()).unwrap();
        let index = load_cache_index(&source, &cache_dir).unwrap();
        assert_eq!(index.chapter_count(), 2);
        assert_eq!(index.content_hash(), hash);
    }

    // ----- R02 cache hit / fallback tests -----

    fn sample_png_header(width: u32, height: u32) -> Vec<u8> {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&[0, 0, 0, 13]);
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&width.to_be_bytes());
        png.extend_from_slice(&height.to_be_bytes());
        png
    }

    fn build_mini_epub(image_bytes: &[u8]) -> Vec<u8> {
        use std::io::Cursor;
        let container = r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf"/></rootfiles></container>"#;
        let opf = r#"<package xmlns="http://www.idpf.org/2007/opf">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>缓存测试书</dc:title><dc:creator>作者</dc:creator></metadata>
  <manifest>
    <item id="c1" href="text/c1.xhtml" media-type="application/xhtml+xml"/>
    <item id="c2" href="text/c2.xhtml" media-type="application/xhtml+xml"/>
    <item id="img" href="images/pic.png" media-type="image/png"/>
  </manifest>
  <spine><itemref idref="c1"/><itemref idref="c2"/></spine>
</package>"#;
        let c1 = r#"<html xmlns="http://www.w3.org/1999/xhtml"><body><h1>第一章</h1><p>正文一</p><img src="../images/pic.png"/></body></html>"#;
        let c2 = r#"<html xmlns="http://www.w3.org/1999/xhtml"><body><h1>第二章</h1><p>正文二</p></body></html>"#;
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (name, data) in [
                ("META-INF/container.xml", container.as_bytes()),
                ("OEBPS/content.opf", opf.as_bytes()),
                ("OEBPS/text/c1.xhtml", c1.as_bytes()),
                ("OEBPS/text/c2.xhtml", c2.as_bytes()),
            ] {
                zip.start_file(name, options).unwrap();
                zip.write_all(data).unwrap();
            }
            zip.start_file(
                "OEBPS/images/pic.png",
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
            zip.write_all(image_bytes).unwrap();
            zip.finish().unwrap();
        }
        cursor.into_inner()
    }

    static PARSE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn write_fixture(dir: &TempDir, bytes: &[u8]) -> (PathBuf, String) {
        let book_path = dir.path().join("book.epub");
        fs::write(&book_path, bytes).unwrap();
        (book_path, content_hash_bytes(bytes))
    }

    fn assert_books_equal(a: &LoadedReaderBook, b: &LoadedReaderBook) {
        assert_eq!(a.format, b.format);
        assert_eq!(a.title, b.title);
        assert_eq!(a.author, b.author);
        assert_eq!(a.chapters.len(), b.chapters.len());
        for (ca, cb) in a.chapters.iter().zip(b.chapters.iter()) {
            assert_eq!(ca.title, cb.title);
            assert_eq!(ca.href, cb.href);
            assert_eq!(ca.id, cb.id);
            assert_eq!(ca.start_char_offset, cb.start_char_offset);
            assert_eq!(ca.end_char_offset, cb.end_char_offset);
            assert_eq!(ca.blocks, cb.blocks);
        }
        assert_eq!(a.image_sizes, b.image_sizes);
        assert_eq!(a.resources, b.resources);
        assert_eq!(a.next_char_offset, b.next_char_offset);
    }

    #[test]
    fn cached_epub_first_parse_then_cache_hit_skips_parser() {
        let _guard = PARSE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir::new().unwrap();
        let cache_dir = dir.path().join("cache");
        let image = sample_png_header(320, 200);
        let bytes = build_mini_epub(&image);
        let (book_path, hash) = write_fixture(&dir, &bytes);

        reset_parse_invocation_count();
        let first = load_book_cached(&book_path, &hash, &cache_dir).unwrap();
        assert_eq!(parse_invocation_count(), 1);
        assert!(cache_file_path(&cache_dir, &hash).exists());

        let second = load_book_cached(&book_path, &hash, &cache_dir).unwrap();
        assert_eq!(parse_invocation_count(), 1, "cache hit must not parse source");
        assert_books_equal(&first, &second);

        let direct_epub = load_epub(&bytes).unwrap();
        assert_eq!(second.title.as_deref(), direct_epub.title.as_deref());
        assert_eq!(second.author.as_deref(), direct_epub.author.as_deref());
        assert_eq!(second.chapters.len(), direct_epub.chapters.len());
        for (chapter, direct) in second.chapters.iter().zip(direct_epub.chapters.iter()) {
            assert_eq!(chapter.title, direct.title);
            assert_eq!(chapter.blocks, direct.blocks);
            assert_eq!(chapter.start_char_offset, direct.start_char_offset);
            assert_eq!(chapter.end_char_offset, direct.end_char_offset);
        }
        assert_eq!(second.image_sizes, direct_epub.image_sizes);
        assert_eq!(
            second.resources.get("OEBPS/images/pic.png").map(Vec::as_slice),
            Some(image.as_slice())
        );
    }

    #[test]
    fn cache_delete_and_corruption_auto_rebuild() {
        let _guard = PARSE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir::new().unwrap();
        let cache_dir = dir.path().join("cache");
        let bytes = build_mini_epub(&sample_png_header(10, 20));
        let (book_path, hash) = write_fixture(&dir, &bytes);
        let cache_path = cache_file_path(&cache_dir, &hash);

        reset_parse_invocation_count();
        let original = load_book_cached(&book_path, &hash, &cache_dir).unwrap();
        assert_eq!(parse_invocation_count(), 1);

        fs::remove_file(&cache_path).unwrap();
        let rebuilt = load_book_cached(&book_path, &hash, &cache_dir).unwrap();
        assert_eq!(parse_invocation_count(), 2);
        assert_books_equal(&original, &rebuilt);
        assert!(cache_path.exists());

        let mut corrupted = fs::read(&cache_path).unwrap();
        let last = corrupted.len() - 1;
        corrupted[last] ^= 0xFF;
        fs::write(&cache_path, &corrupted).unwrap();
        let recovered = load_book_cached(&book_path, &hash, &cache_dir).unwrap();
        assert_eq!(parse_invocation_count(), 3);
        assert_books_equal(&original, &recovered);
        assert_eq!(
            read_cache(&cache_path, &hash).unwrap().payload,
            original.to_cache_payload()
        );
        assert!(!cache_path.with_extension("clrc.tmp").exists());
    }

    #[test]
    fn different_content_hashes_do_not_share_cache() {
        let _guard = PARSE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir::new().unwrap();
        let cache_dir = dir.path().join("cache");
        let bytes_a = build_mini_epub(&sample_png_header(10, 20));
        let bytes_b = build_mini_epub(&sample_png_header(30, 40));
        let path_a = dir.path().join("a.epub");
        let path_b = dir.path().join("b.epub");
        fs::write(&path_a, &bytes_a).unwrap();
        fs::write(&path_b, &bytes_b).unwrap();
        let hash_a = content_hash_bytes(&bytes_a);
        let hash_b = content_hash_bytes(&bytes_b);
        assert_ne!(hash_a, hash_b);

        let book_a = load_book_cached(&path_a, &hash_a, &cache_dir).unwrap();
        let book_b = load_book_cached(&path_b, &hash_b, &cache_dir).unwrap();
        assert_ne!(book_a.image_sizes, book_b.image_sizes);
        assert_ne!(
            cache_file_path(&cache_dir, &hash_a),
            cache_file_path(&cache_dir, &hash_b)
        );
        assert!(cache_file_path(&cache_dir, &hash_a).exists());
        assert!(cache_file_path(&cache_dir, &hash_b).exists());
    }

    #[test]
    fn unwritable_cache_dir_still_opens_book() {
        let _guard = PARSE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir::new().unwrap();
        let bytes = build_mini_epub(&sample_png_header(10, 20));
        let (book_path, hash) = write_fixture(&dir, &bytes);
        let blocker = dir.path().join("cache-is-a-file");
        fs::write(&blocker, b"not a directory").unwrap();

        let book = load_book_cached(&book_path, &hash, &blocker).unwrap();
        assert_eq!(book.chapters.len(), 2);
    }

    #[test]
    fn cached_txt_roundtrip_matches_direct_parse() {
        let _guard = PARSE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir::new().unwrap();
        let cache_dir = dir.path().join("cache");
        let text = "第一章 开始\n正文一\n第二章 继续\n正文二\n"
            .as_bytes()
            .to_vec();
        let book_path = dir.path().join("book.txt");
        fs::write(&book_path, &text).unwrap();
        let hash = content_hash_bytes(&text);

        let first = load_book_cached(&book_path, &hash, &cache_dir).unwrap();
        let second = load_book_cached(&book_path, &hash, &cache_dir).unwrap();
        assert_eq!(first, second);
        let direct = load_txt(&text);
        assert_eq!(second.chapters.len(), direct.chapters.len());
        assert_eq!(second.chapters[0].title, direct.chapters[0].title);
        assert_eq!(second.chapters[0].blocks, direct.chapters[0].blocks);
        assert_eq!(second.txt_encoding, Some(direct.encoding));
    }

    fn write_sample_cache(cache_dir: &Path, seed: &str) -> (String, PathBuf) {
        let hash = content_hash_bytes(seed.as_bytes());
        let path = cache_file_path(cache_dir, &hash);
        let header = sample_header(&hash);
        write_cache_atomic(&path, &header, &sample_payload()).unwrap();
        (hash, path)
    }

    #[test]
    fn stale_version_and_corrupt_cache_files_are_removed_but_valid_kept() {
        let dir = TempDir::new().unwrap();
        let cache_dir = dir.path().join("cache");
        let (_, valid_path) = write_sample_cache(&cache_dir, "valid-book");
        let (_, stale_path) = write_sample_cache(&cache_dir, "stale-book");
        let (_, corrupt_path) = write_sample_cache(&cache_dir, "corrupt-book");
        let unrelated = cache_dir.join("notes.txt");
        fs::write(&unrelated, b"keep me").unwrap();

        // Downgrade schema version inside the stale cache header (offset 4..8).
        {
            let mut file = OpenOptions::new().read(true).write(true).open(&stale_path).unwrap();
            file.seek(SeekFrom::Start(4)).unwrap();
            file.write_all(&1u32.to_le_bytes()).unwrap();
            file.flush().unwrap();
        }
        fs::write(&corrupt_path, b"not a cache").unwrap();

        let removed = cleanup_stale_versions(&cache_dir).unwrap();
        assert_eq!(removed, 2);
        assert!(valid_path.is_file());
        assert!(!stale_path.exists());
        assert!(!corrupt_path.exists());
        assert_eq!(fs::read(&unrelated).unwrap(), b"keep me");
    }

    #[test]
    fn missing_source_cleanup_only_deletes_orphan_cache_entries() {
        let dir = TempDir::new().unwrap();
        let cache_dir = dir.path().join("cache");
        let books_dir = dir.path().join("books");
        fs::create_dir_all(&books_dir).unwrap();

        let (hash_kept, cache_kept) = write_sample_cache(&cache_dir, "kept-book");
        let (_, cache_orphan) = write_sample_cache(&cache_dir, "orphan-book");
        fs::write(books_dir.join(format!("{hash_kept}.epub")), b"source").unwrap();
        // Files outside the cache directory and non-cache files inside it must
        // never be touched.
        let outside = dir.path().join("outside.clrc");
        fs::write(&outside, b"outside").unwrap();
        let unrelated = cache_dir.join("keep.tmp");
        fs::write(&unrelated, b"unrelated").unwrap();

        let removed = cleanup_cache_for_missing_sources(&cache_dir, &books_dir).unwrap();
        assert_eq!(removed, 1);
        assert!(cache_kept.is_file());
        assert!(!cache_orphan.exists());
        assert!(outside.is_file());
        assert!(unrelated.is_file());
    }

    #[test]
    fn size_cap_evicts_least_recently_modified_entries_within_cache_dir_only() {
        let dir = TempDir::new().unwrap();
        let cache_dir = dir.path().join("cache");
        let (_, oldest) = write_sample_cache(&cache_dir, "oldest-book");
        let (_, middle) = write_sample_cache(&cache_dir, "middle-book");
        let (_, newest) = write_sample_cache(&cache_dir, "newest-book");
        let outside = dir.path().join("outside.clrc");
        fs::write(&outside, b"outside-file").unwrap();

        let base = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        for (path, offset) in [(&oldest, 0u64), (&middle, 60), (&newest, 120)] {
            let file = OpenOptions::new().write(true).open(path).unwrap();
            file.set_modified(base + std::time::Duration::from_secs(offset))
                .unwrap();
        }
        let newest_len = fs::metadata(&newest).unwrap().len();
        // Cap fits the newest entry exactly, forcing eviction of the older two.
        let removed = enforce_cache_size_limit(&cache_dir, newest_len).unwrap();
        assert_eq!(removed, 2);
        assert!(!oldest.exists());
        assert!(!middle.exists());
        assert!(newest.is_file());
        assert!(outside.is_file());

        // Full lifecycle report also accounts for remaining bytes.
        let report = cleanup_reader_cache(&cache_dir, &dir.path().join("missing-books"), u64::MAX);
        assert_eq!(report.removed_stale_or_corrupt, 0);
        assert_eq!(report.removed_missing_source, 1);
        assert_eq!(report.removed_lru, 0);
        assert_eq!(report.bytes_after, 0);
    }
}
