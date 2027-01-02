//! Desktop ebook importer: native picker/drag-drop entry points, BLAKE3
//! deduplication, EPUB/PDF/TXT metadata extraction, 21-category classification
//! and background batch persistence into the shared SQLite/sync-log store.
//!
//! All hashing, metadata parsing, managed-copy writes and database writes run
//! on a dedicated worker thread named `conilibrary-import`, keeping the winit
//! render loop responsive while importing single files, multiple files or
//! recursively scanned folders.

pub mod classifier;

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use thiserror::Error;

pub use classifier::{
    BookClassificationInput, CategoryClassifier, CategoryClassification, ClassifierError,
};

use crate::db::{BookEntity, Database, DbError};
use vplib_reader::{
    model_category_to_app_category, BookClassificationInput as HybridBookInput,
    BookClassifierPipeline, ClassificationSource,
};

pub const DEFAULT_DEVICE_ID: &str = "windows-desktop";
pub const REASON_DUPLICATE: &str = "DUPLICATE";
pub const REASON_UNSUPPORTED: &str = "UNSUPPORTED_FORMAT";
pub const HASH_BUFFER_BYTES: usize = 64 * 1024;
pub const SHELF_COLUMNS: u32 = 15;
pub const SHELF_TIERS: u32 = 15;
pub const BOOKS_PER_CELL: u32 = 20;
pub const SLOTS_PER_SHELF_GROUP: u32 = SHELF_COLUMNS * SHELF_TIERS;

const EPUB_CHARS_PER_PAGE: u64 = 500;
const TXT_CHARS_PER_PAGE: u64 = 500;

/// Supported ebook formats for bulk import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EbookFormat {
    Epub,
    Pdf,
    Txt,
}

impl EbookFormat {
    /// Detects the format from the display name extension first, then MIME
    /// type, mirroring Android `EbookFormat.detect`.
    pub fn detect(display_name: &str, mime_type: Option<&str>) -> Option<Self> {
        if let Some((_, extension)) = display_name.rsplit_once('.') {
            if !extension.is_empty() {
                match extension.to_ascii_lowercase().as_str() {
                    "epub" => return Some(Self::Epub),
                    "pdf" => return Some(Self::Pdf),
                    "txt" | "text" => return Some(Self::Txt),
                    _ => {}
                }
            }
        }
        let mime = mime_type?
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if mime == "application/epub+zip" {
            Some(Self::Epub)
        } else if mime == "application/pdf" {
            Some(Self::Pdf)
        } else if mime.starts_with("text/plain") {
            Some(Self::Txt)
        } else {
            None
        }
    }

    pub fn detect_path(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_string_lossy();
        Self::detect(&name, None)
    }

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Epub => "epub",
            Self::Pdf => "pdf",
            Self::Txt => "txt",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Epub => "EPUB",
            Self::Pdf => "PDF",
            Self::Txt => "TXT",
        }
    }
}

/// Metadata extracted from an ebook without modifying the source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookMetadata {
    pub title: String,
    pub author: String,
    pub publisher: String,
    pub description: String,
    /// `dc:subject` / PDF subject tags for the classifier keyword funnel.
    pub subject: String,
    /// Up to the first 10 chapter/table-of-contents titles.
    pub toc: Vec<String>,
    /// Leading body-text sample used for language detection and ONNX input.
    pub text_sample: String,
    pub language: String,
    pub isbn: String,
    pub page_count: u32,
    pub format: EbookFormat,
}

/// Deterministic spine size mapping, clamped to the 18..55 x 180..240 mm
/// visual contract and matching Android `SpineSizing`.
pub struct SpineSizing;

impl SpineSizing {
    pub const MIN_WIDTH_MM: i32 = 18;
    pub const MAX_WIDTH_MM: i32 = 55;
    pub const MIN_HEIGHT_MM: i32 = 180;
    pub const MAX_HEIGHT_MM: i32 = 240;
    const MAX_PAGE_REFERENCE: f64 = 800.0;
    const SIZE_REFERENCE_MB: f64 = 64.0;

    pub fn width_mm(page_count: u32, file_size_bytes: u64) -> i32 {
        let pages = page_count.clamp(1, Self::MAX_PAGE_REFERENCE as u32) as f64;
        let pages_factor = (pages - 1.0) / (Self::MAX_PAGE_REFERENCE - 1.0);
        let size_factor = if file_size_bytes > 0 {
            let size_mb = file_size_bytes as f64 / (1024.0 * 1024.0);
            ((1.0 + size_mb).ln() / (1.0 + Self::SIZE_REFERENCE_MB).ln()).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let factor = (pages_factor * 0.7 + size_factor * 0.3).clamp(0.0, 1.0);
        let min = Self::MIN_WIDTH_MM as f64;
        let max = Self::MAX_WIDTH_MM as f64;
        (min + (factor * (max - min)).round()).clamp(min, max) as i32
    }

    pub fn height_mm(content_hash: &str, page_count: u32) -> i32 {
        let first_byte = content_hash
            .get(0..2)
            .and_then(|prefix| u8::from_str_radix(prefix, 16).ok())
            .unwrap_or(0);
        let base = 190 + i32::from(first_byte % 5) * 7;
        let page_bonus = if page_count >= 500 { 6 } else { 0 };
        (base + page_bonus).clamp(Self::MIN_HEIGHT_MM, Self::MAX_HEIGHT_MM)
    }
}

/// 0-based slot assignment matching the L2 15-column x 15-tier shelf bay
/// (20 books per cell).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShelfSlot {
    pub category_id: i32,
    pub slot_index: u32,
    pub shelf_group_index: u32,
    pub column: u32,
    pub tier: u32,
}

/// Allocates dense next-free slots per category using the 15 x 15 L2 grid.
#[derive(Debug, Clone, Default)]
pub struct ShelfSlotAllocator {
    counts: HashMap<i32, u32>,
}

impl ShelfSlotAllocator {
    pub fn new(initial_counts: HashMap<i32, u32>) -> Self {
        Self {
            counts: initial_counts,
        }
    }

    pub fn allocate(&mut self, category_id: i32) -> ShelfSlot {
        let ordinal = self.counts.get(&category_id).copied().unwrap_or(0);
        self.counts.insert(category_id, ordinal.saturating_add(1));
        let cell_ordinal = ordinal / BOOKS_PER_CELL;
        let cell = cell_ordinal % SLOTS_PER_SHELF_GROUP;
        ShelfSlot {
            category_id,
            slot_index: cell,
            shelf_group_index: cell_ordinal / SLOTS_PER_SHELF_GROUP,
            column: cell % SHELF_COLUMNS,
            tier: cell / SHELF_COLUMNS,
        }
    }

    pub fn next_ordinal(&self, category_id: i32) -> u32 {
        self.counts.get(&category_id).copied().unwrap_or(0)
    }
}

/// Successful import record including extracted metadata and placement info.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedBook {
    pub book_id: i64,
    pub title: String,
    pub author: String,
    pub publisher: String,
    pub description: String,
    pub isbn: String,
    pub language: String,
    pub format: EbookFormat,
    pub content_hash: String,
    pub page_count: u32,
    pub spine_width_mm: i32,
    pub spine_height_mm: i32,
    pub category_id: i32,
    pub zone: String,
    pub category_color_hex: String,
    pub shelf_slot: ShelfSlot,
    pub managed_path: PathBuf,
    pub source_path: PathBuf,
    pub source_device: String,
    pub imported_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedImport {
    pub source_path: PathBuf,
    pub source_name: String,
    pub content_hash: Option<String>,
    pub reason: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedImport {
    pub source_path: PathBuf,
    pub message: String,
}

/// Result of one batch import. Single-file failures never abort the batch.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportReport {
    pub imported: Vec<ImportedBook>,
    pub skipped: Vec<SkippedImport>,
    pub failed: Vec<FailedImport>,
    pub duration_ms: u64,
}

impl ImportReport {
    pub fn duplicate_count(&self) -> usize {
        self.skipped
            .iter()
            .filter(|item| item.reason == REASON_DUPLICATE)
            .count()
    }

    pub fn unsupported_count(&self) -> usize {
        self.skipped
            .iter()
            .filter(|item| item.reason == REASON_UNSUPPORTED)
            .count()
    }
}

/// Progress snapshot emitted after each processed candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImportProgress {
    pub processed: usize,
    pub total: usize,
    pub imported: usize,
    pub skipped: usize,
    pub failed: usize,
}

/// Live folder-scan heartbeat emitted while directory trees are still being
/// walked, before the final candidate count (and thus `Started { total }`) is
/// known. Lets the UI show continuous feedback on large or slow trees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScanProgress {
    pub scanned_dirs: usize,
    pub found_candidates: usize,
}

/// Events sent from the background import worker to the host UI.
#[derive(Debug, Clone, PartialEq)]
pub enum ImportEvent {
    /// Periodic scan heartbeat for folder imports.
    ScanProgress(ScanProgress),
    Started { total: usize },
    /// A single book was committed; the host streams it into the live UI
    /// immediately without waiting for the rest of the batch.
    BookImported(ImportedBook),
    Progress(ImportProgress),
    Finished(ImportReport),
}

#[derive(Debug, Error)]
pub enum ImportError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("database error: {0}")]
    Database(#[from] DbError),
    #[error("category rules error: {0}")]
    Classifier(#[from] ClassifierError),
    #[error("failed to atomically store managed book copy: {0}")]
    Atomic(#[from] vplib_sync::atomic_fs::AtomicFsError),
    #[error("failed to parse `{path}`: {message}")]
    Metadata { path: PathBuf, message: String },
    #[error("source file changed while importing: {0}")]
    SourceChanged(PathBuf),
    #[error("failed to start import worker: {0}")]
    WorkerStart(std::io::Error),
    #[error("import worker is no longer available")]
    WorkerClosed,
}

/// Paths and identity used by one desktop importer instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportConfig {
    pub db_path: PathBuf,
    pub books_dir: PathBuf,
    pub device_id: String,
    /// Optional directory holding `model_quantized.onnx` and `tokenizer.json`.
    /// Defaults to `models/` next to the executable (T53); when missing the
    /// importer silently falls back to rule-only classification.
    pub model_dir: Option<PathBuf>,
    /// Derived parse-cache directory for post-import warm-up and lifecycle
    /// cleanup. Lives outside `books/` and the database directory.
    pub reader_cache_dir: PathBuf,
}

impl Default for ImportConfig {
    fn default() -> Self {
        let db_path = crate::db::default_db_path();
        let books_dir = db_path
            .parent()
            .map(|parent| parent.join("books"))
            .unwrap_or_else(|| PathBuf::from("books"));
        let model_dir = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|parent| parent.join("models")));
        Self {
            db_path,
            books_dir,
            device_id: DEFAULT_DEVICE_ID.to_owned(),
            model_dir,
            reader_cache_dir: crate::ui::paths::default_reader_cache_dir(),
        }
    }
}

/// Callback used to wake the winit event loop when import events arrive.
pub type ImportWake = Box<dyn Fn() + Send + 'static>;

struct ImportCommand {
    paths: Vec<PathBuf>,
}

struct Candidate {
    path: PathBuf,
    format: Option<EbookFormat>,
}

struct Expansion {
    candidates: Vec<Candidate>,
    failures: Vec<FailedImport>,
}

/// Owns a single background import worker and drains its event channel on the
/// UI thread. Submitting paths never blocks on hashing or database I/O.
pub struct ImportService {
    command_tx: Option<Sender<ImportCommand>>,
    event_rx: Receiver<ImportEvent>,
    worker: Option<JoinHandle<()>>,
}

impl ImportService {
    pub fn new() -> Result<Self, ImportError> {
        Self::with_config(ImportConfig::default())
    }

    pub fn with_config(config: ImportConfig) -> Result<Self, ImportError> {
        Self::with_config_and_wake(config, None)
    }

    pub fn with_config_and_wake(
        config: ImportConfig,
        wake: Option<ImportWake>,
    ) -> Result<Self, ImportError> {
        let (command_tx, command_rx) = mpsc::channel::<ImportCommand>();
        let (event_tx, event_rx) = mpsc::channel::<ImportEvent>();
        let worker = thread::Builder::new()
            .name("conilibrary-import".to_owned())
            .spawn(move || {
                let send_event = |event: ImportEvent| {
                    if event_tx.send(event).is_ok() {
                        if let Some(wake) = wake.as_deref() {
                            wake();
                        }
                    }
                };
                while let Ok(first) = command_rx.recv() {
                    let mut paths = first.paths;
                    // Coalesce rapid submissions (for example one DroppedFile
                    // event per dropped item) into one batch.
                    while let Ok(next) = command_rx.try_recv() {
                        paths.extend(next.paths);
                    }
                    if paths.is_empty() {
                        continue;
                    }
                    let report = run_import_batch(&config, &paths, &send_event);
                    let imported_books = report.imported.clone();
                    send_event(ImportEvent::Finished(report));
                    if !imported_books.is_empty() {
                        spawn_post_import_cache_maintenance(config.clone(), imported_books);
                    }
                }
            })
            .map_err(ImportError::WorkerStart)?;
        Ok(Self {
            command_tx: Some(command_tx),
            event_rx,
            worker: Some(worker),
        })
    }

    /// Queues paths for background import and returns immediately.
    pub fn submit(&self, paths: Vec<PathBuf>) -> Result<(), ImportError> {
        if paths.is_empty() {
            return Ok(());
        }
        let Some(command_tx) = self.command_tx.as_ref() else {
            return Err(ImportError::WorkerClosed);
        };
        command_tx
            .send(ImportCommand { paths })
            .map_err(|_| ImportError::WorkerClosed)
    }

    /// Non-blocking drain of all currently available worker events.
    pub fn poll(&self) -> Vec<ImportEvent> {
        let mut events = Vec::new();
        while let Ok(event) = self.event_rx.try_recv() {
            events.push(event);
        }
        events
    }

    pub fn poll_next(&self) -> Option<ImportEvent> {
        self.event_rx.try_recv().ok()
    }
}

impl Drop for ImportService {
    fn drop(&mut self) {
        self.command_tx.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Low-priority background warm-up + cache lifecycle cleanup triggered after
/// an import batch has been committed and reported to the UI. Any failure is
/// logged only: imports are never rolled back and user data is never touched
/// outside the derived cache directory.
fn spawn_post_import_cache_maintenance(config: ImportConfig, imported: Vec<ImportedBook>) {
    let spawn = thread::Builder::new()
        .name("conilibrary-cache-warm".to_owned())
        .spawn(move || {
            prewarm_imported_books(&config, &imported);
            let cleanup = vplib_reader::cleanup_reader_cache(
                &config.reader_cache_dir,
                &config.books_dir,
                vplib_reader::DEFAULT_CACHE_SIZE_LIMIT_BYTES,
            );
            if cleanup.removed_stale_or_corrupt > 0
                || cleanup.removed_missing_source > 0
                || cleanup.removed_lru > 0
            {
                eprintln!(
                    "[ConiLibrary] reader cache cleanup: stale={}, orphan={}, lru={}, bytes_after={}",
                    cleanup.removed_stale_or_corrupt,
                    cleanup.removed_missing_source,
                    cleanup.removed_lru,
                    cleanup.bytes_after
                );
            }
        });
    if let Err(error) = spawn {
        eprintln!("[ConiLibrary] warning: reader cache warm-up thread failed to start: {error}");
    }
}

/// Synchronous helper used by the warm-up thread and tests. Only EPUB/TXT
/// managed copies are pre-parsed; PDF has no text parse cache.
pub fn prewarm_imported_books(config: &ImportConfig, imported: &[ImportedBook]) {
    for book in imported {
        if !matches!(book.format, EbookFormat::Epub | EbookFormat::Txt) {
            continue;
        }
        if let Err(error) = vplib_reader::warm_cache(
            &book.managed_path,
            &book.content_hash,
            &config.reader_cache_dir,
        ) {
            eprintln!(
                "[ConiLibrary] warning: reader cache warm-up failed for {}: {error}",
                book.title
            );
        }
    }
}

/// Native Windows file dialog (multi-select) for EPUB/PDF/TXT selection.
pub fn pick_ebook_files_with_rfd() -> Vec<PathBuf> {
    rfd::FileDialog::new()
        .set_title("选择要导入的电子书（可多选）")
        .add_filter("电子书 (EPUB / PDF / TXT)", &["epub", "pdf", "txt"])
        .pick_files()
        .unwrap_or_default()
}

/// Native Windows folder dialog for recursive ebook-tree import.
pub fn pick_ebook_folder_with_rfd() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("选择要导入的电子书文件夹")
        .pick_folder()
}

/// Computes the BLAKE3 hex digest of a file with streaming 64 KiB reads.
pub fn hash_file_blake3(path: &Path) -> Result<String, ImportError> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0_u8; HASH_BUFFER_BYTES];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// Deterministic desktop book id derived from the BLAKE3 hash, mirroring
/// Android `BookImporter.bookIdFromHash`.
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

/// Path of the managed desktop copy for a content hash (`books/<hash>.<ext>`).
/// Resolves the managed copy of a book by content hash across supported formats.
pub fn find_managed_book_path(books_dir: &Path, content_hash: &str) -> Option<PathBuf> {
    if content_hash.trim().is_empty() {
        return None;
    }
    for format in [EbookFormat::Txt, EbookFormat::Epub, EbookFormat::Pdf] {
        let path = managed_book_path(books_dir, content_hash, format);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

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

fn run_import_batch<F: Fn(ImportEvent)>(
    config: &ImportConfig,
    requested_paths: &[PathBuf],
    emit: &F,
) -> ImportReport {
    let started = Instant::now();
    let mut expansion = expand_inputs(requested_paths, emit);
    let total = expansion.candidates.len();
    emit(ImportEvent::Started { total });

    let mut imported = Vec::new();
    let mut skipped = Vec::new();
    let mut failed = std::mem::take(&mut expansion.failures);

    let classifier = match CategoryClassifier::from_embedded_rules() {
        Ok(classifier) => classifier,
        Err(error) => {
            for candidate in expansion.candidates {
                failed.push(FailedImport {
                    source_path: candidate.path,
                    message: format!("分类规则加载失败：{error}"),
                });
            }
            emit(ImportEvent::Progress(ImportProgress {
                processed: total,
                total,
                imported: 0,
                skipped: 0,
                failed: failed.len(),
            }));
            return ImportReport {
                imported,
                skipped,
                failed,
                duration_ms: elapsed_ms(started),
            };
        }
    };

    let mut hybrid_classifier = BookClassifierPipeline::new(config.model_dir.clone());

    let mut database = match Database::open(&config.db_path) {
        Ok(database) => database,
        Err(error) => {
            for candidate in expansion.candidates {
                failed.push(FailedImport {
                    source_path: candidate.path,
                    message: format!("无法打开本地数据库：{error}"),
                });
            }
            emit(ImportEvent::Progress(ImportProgress {
                processed: total,
                total,
                imported: 0,
                skipped: 0,
                failed: failed.len(),
            }));
            return ImportReport {
                imported,
                skipped,
                failed,
                duration_ms: elapsed_ms(started),
            };
        }
    };

    // Include soft-deleted rows so re-importing a tombstoned file never
    // creates a duplicate row; only active rows feed category shelf counts.
    let existing_books = match database.load_all_books_including_deleted() {
        Ok(books) => books,
        Err(error) => {
            for candidate in expansion.candidates {
                failed.push(FailedImport {
                    source_path: candidate.path,
                    message: format!("无法读取本地书库：{error}"),
                });
            }
            emit(ImportEvent::Progress(ImportProgress {
                processed: total,
                total,
                imported: 0,
                skipped: 0,
                failed: failed.len(),
            }));
            return ImportReport {
                imported,
                skipped,
                failed,
                duration_ms: elapsed_ms(started),
            };
        }
    };

    let mut known_hashes = HashSet::with_capacity(existing_books.len() + total);
    let mut occupied_ids = HashSet::with_capacity(existing_books.len() + total);
    let mut category_counts: HashMap<i32, u32> = HashMap::new();
    for book in &existing_books {
        if !book.content_hash.is_empty() {
            known_hashes.insert(book.content_hash.clone());
        }
        occupied_ids.insert(book.book_id);
        if !book.is_deleted {
            *category_counts.entry(book.category_id).or_insert(0) += 1;
        }
    }
    let mut slot_allocator = ShelfSlotAllocator::new(category_counts);
    eprintln!(
        "[ConiLibrary][import] started total={} existing={}",
        total,
        existing_books.len()
    );

    for (index, candidate) in expansion.candidates.into_iter().enumerate() {
        let candidate_path = display_name_for_path(&candidate.path);
        let candidate_started = Instant::now();
        let mut timings = StageTimings::default();
        let outcome = import_candidate(
            candidate,
            config,
            &classifier,
            &mut hybrid_classifier,
            &mut database,
            &mut known_hashes,
            &mut occupied_ids,
            &mut slot_allocator,
            &mut timings,
        );
        match outcome {
            ImportOutcome::Imported(book) => {
                emit(ImportEvent::BookImported(book.clone()));
                imported.push(book);
            }
            ImportOutcome::Skipped(item) => skipped.push(item),
            ImportOutcome::Failed(item) => failed.push(item),
        }
        let processed = index + 1;
        let candidate_ms = candidate_started.elapsed().as_secs_f64() * 1000.0;
        // Structured diagnostics stay on stderr (log path) and never touch the
        // user's books directory. Log every 25 books plus any slow book so a
        // stalled batch immediately points at the file and stage.
        if processed % 25 == 0 || processed == total || candidate_ms >= 1000.0 {
            eprintln!(
                "[ConiLibrary][import] progress processed={} total={} imported={} skipped={} failed={} elapsed_ms={} candidate_ms={:.1} file=\"{}\" hash_ms={:.1} meta_ms={:.1} classify_ms={:.1} store_ms={:.1} db_ms={:.1}",
                processed,
                total,
                imported.len(),
                skipped.len(),
                failed.len(),
                elapsed_ms(started),
                candidate_ms,
                candidate_path,
                timings.hash_us as f64 / 1000.0,
                timings.metadata_us as f64 / 1000.0,
                timings.classify_us as f64 / 1000.0,
                timings.store_us as f64 / 1000.0,
                timings.db_us as f64 / 1000.0,
            );
        }
        emit(ImportEvent::Progress(ImportProgress {
            processed,
            total,
            imported: imported.len(),
            skipped: skipped.len(),
            failed: failed.len(),
        }));
    }
    // T52/T53: the ONNX session is lazily created only for unresolved books
    // and released before the import batch returns to the caller.
    hybrid_classifier.release_semantic();

    let duration_ms = elapsed_ms(started);
    eprintln!(
        "[ConiLibrary][import] finished total={} imported={} skipped={} failed={} duration_ms={}",
        total,
        imported.len(),
        skipped.len(),
        failed.len(),
        duration_ms
    );
    ImportReport {
        imported,
        skipped,
        failed,
        duration_ms,
    }
}

enum ImportOutcome {
    Imported(ImportedBook),
    Skipped(SkippedImport),
    Failed(FailedImport),
}

/// Per-stage microsecond diagnostics for one candidate (stderr logs only).
#[derive(Debug, Clone, Copy, Default)]
struct StageTimings {
    hash_us: u64,
    metadata_us: u64,
    classify_us: u64,
    store_us: u64,
    db_us: u64,
}

impl StageTimings {
    fn add_us(target: &mut u64, started: Instant) {
        *target = target.saturating_add(started.elapsed().as_micros() as u64);
    }
}

#[allow(clippy::too_many_arguments)]
fn import_candidate(
    candidate: Candidate,
    config: &ImportConfig,
    classifier: &CategoryClassifier,
    hybrid_classifier: &mut BookClassifierPipeline,
    database: &mut Database,
    known_hashes: &mut HashSet<String>,
    occupied_ids: &mut HashSet<i64>,
    slot_allocator: &mut ShelfSlotAllocator,
    timings: &mut StageTimings,
) -> ImportOutcome {
    let source_path = candidate.path;
    let source_name = display_name_for_path(&source_path);
    let Some(format) = candidate.format else {
        return ImportOutcome::Skipped(SkippedImport {
            source_path,
            source_name,
            content_hash: None,
            reason: REASON_UNSUPPORTED,
        });
    };

    let stage_started = Instant::now();
    let content_hash = match hash_file_blake3(&source_path) {
        Ok(hash) => hash,
        Err(error) => {
            StageTimings::add_us(&mut timings.hash_us, stage_started);
            return ImportOutcome::Failed(FailedImport {
                source_path,
                message: error.to_string(),
            });
        }
    };
    StageTimings::add_us(&mut timings.hash_us, stage_started);
    if known_hashes.contains(&content_hash) {
        return ImportOutcome::Skipped(SkippedImport {
            source_path,
            source_name,
            content_hash: Some(content_hash),
            reason: REASON_DUPLICATE,
        });
    }
    let file_size = match fs::metadata(&source_path) {
        Ok(metadata) => metadata.len(),
        Err(error) => {
            return ImportOutcome::Failed(FailedImport {
                source_path,
                message: format!("无法读取文件信息：{error}"),
            });
        }
    };
    let fallback_title = fallback_title(&source_path);
    let stage_started = Instant::now();
    let mut metadata = match parse_metadata(&source_path, format, &fallback_title) {
        Ok(metadata) => metadata,
        Err(error) => {
            StageTimings::add_us(&mut timings.metadata_us, stage_started);
            return ImportOutcome::Failed(FailedImport {
                source_path,
                message: error.to_string(),
            });
        }
    };
    StageTimings::add_us(&mut timings.metadata_us, stage_started);
    let stage_started = Instant::now();
    let legacy_classification = classifier.classify(&BookClassificationInput {
        title: metadata.title.clone(),
        author: metadata.author.clone(),
        publisher: metadata.publisher.clone(),
        description: metadata.description.clone(),
        clc_code: String::new(),
    });
    let classification = if legacy_classification.is_fallback {
        // Only books that actually need body-text classification fallback are
        // allowed to pay for the full sanitized EPUB parse; if the lightweight
        // sample is already sufficient we keep it to avoid the second parse.
        if format == EbookFormat::Epub
            && metadata.text_sample.trim().chars().count() < 200
            && metadata.description.trim().is_empty()
        {
            if let Ok(full) = parse_epub_metadata_full(&source_path, &fallback_title) {
                metadata = full;
            }
        }
        classify_with_hybrid_funnel(classifier, hybrid_classifier, &metadata)
            .unwrap_or(legacy_classification)
    } else {
        legacy_classification
    };
    StageTimings::add_us(&mut timings.classify_us, stage_started);
    let page_count = metadata.page_count.max(1);
    let spine_width_mm = SpineSizing::width_mm(page_count, file_size);
    let spine_height_mm = SpineSizing::height_mm(&content_hash, page_count);

    let stage_started = Instant::now();
    let managed_path = match store_book_copy(&config.books_dir, &source_path, &content_hash, format)
    {
        Ok(path) => path,
        Err(error) => {
            StageTimings::add_us(&mut timings.store_us, stage_started);
            return ImportOutcome::Failed(FailedImport {
                source_path,
                message: error.to_string(),
            });
        }
    };
    StageTimings::add_us(&mut timings.store_us, stage_started);

    let mut salt = 0_u64;
    let mut book_id = book_id_from_hash(&content_hash, salt);
    while occupied_ids.contains(&book_id) {
        salt = salt.saturating_add(1);
        if salt > 1_000_000 {
            return ImportOutcome::Failed(FailedImport {
                source_path,
                message: "无法为该书籍分配唯一的 book_id".to_owned(),
            });
        }
        let next = book_id_from_hash(&content_hash, salt);
        if next != book_id {
            book_id = next;
        }
    }

    let now_ms = current_time_ms();
    let book = BookEntity {
        book_id,
        title: metadata.title.clone(),
        author: metadata.author.clone(),
        category_id: classification.category_id,
        zone: classification.zone.clone(),
        category_color_hex: classification.color_hex.clone(),
        spine_width_mm,
        spine_height_mm,
        progress: 0.0,
        chapter_index: 0,
        char_offset: 0,
        status: "UNREAD".to_owned(),
        is_pinned: false,
        content_hash: content_hash.clone(),
        source_device: config.device_id.clone(),
        cover_path: None,
        imported_at: now_ms,
        updated_at: now_ms,
        is_deleted: false,
        deleted_at: None,
        sync_version: 1,
        shelf_slot: None,
    };
    let stage_started = Instant::now();
    if let Err(error) = database.upsert_book(&book, &config.device_id, now_ms) {
        StageTimings::add_us(&mut timings.db_us, stage_started);
        return ImportOutcome::Failed(FailedImport {
            source_path,
            message: format!("写入本地书库失败：{error}"),
        });
    }
    StageTimings::add_us(&mut timings.db_us, stage_started);
    known_hashes.insert(content_hash.clone());
    occupied_ids.insert(book_id);
    let shelf_slot = slot_allocator.allocate(classification.category_id);

    ImportOutcome::Imported(ImportedBook {
        book_id,
        title: metadata.title,
        author: metadata.author,
        publisher: metadata.publisher,
        description: metadata.description,
        isbn: metadata.isbn,
        language: metadata.language,
        format,
        content_hash,
        page_count,
        spine_width_mm,
        spine_height_mm,
        category_id: classification.category_id,
        zone: classification.zone,
        category_color_hex: classification.color_hex,
        shelf_slot,
        managed_path,
        source_path,
        source_device: config.device_id.clone(),
        imported_at: now_ms,
        updated_at: now_ms,
    })
}

/// Runs the hybrid rule funnel + lazy ONNX classifier only for metadata that
/// the legacy 1..=21 keyword/CLC classifier could not resolve, then maps the
/// classifier taxonomy id back to the app/desktop category contract.
fn classify_with_hybrid_funnel(
    classifier: &CategoryClassifier,
    pipeline: &mut BookClassifierPipeline,
    metadata: &BookMetadata,
) -> Option<CategoryClassification> {
    let input = HybridBookInput {
        title: metadata.title.clone(),
        author: metadata.author.clone(),
        publisher: metadata.publisher.clone(),
        description: metadata.description.clone(),
        subject: metadata.subject.clone(),
        toc: metadata.toc.clone(),
        text_sample: metadata.text_sample.clone(),
    };
    let result = pipeline.classify_incremental(&input);
    if result.source == ClassificationSource::Fallback {
        return None;
    }
    let app_id = model_category_to_app_category(result.category_id) as i32;
    let mapped = classifier.manual_category(app_id)?;
    Some(CategoryClassification {
        category_id: mapped.category_id,
        category_name: mapped.category_name,
        zone: mapped.zone,
        color_hex: mapped.color_hex,
        score: f64::from(result.confidence),
        matched_signals: vec![format!("classifier:{}", result.source)],
        is_manual_override: false,
        is_fallback: false,
    })
}

/// Minimum interval between mid-scan `ScanProgress` heartbeats.
const SCAN_PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
/// Also emit a heartbeat after this many directories even if the time-based
/// throttle has not elapsed yet, so fast local scans still report progress.
const SCAN_PROGRESS_DIR_STRIDE: usize = 32;

/// Walks directory inputs while emitting throttled `ImportEvent::ScanProgress`
/// heartbeats. The initial heartbeat (0/0) fires as soon as the first directory
/// is seen and a final heartbeat always fires before `Started { total }`.
struct ScanTracker<'a, F: Fn(ImportEvent)> {
    emit: &'a F,
    has_directory: bool,
    started: bool,
    scanned_dirs: usize,
    found_candidates: usize,
    last_emit: Instant,
    dirs_since_emit: usize,
}

impl<'a, F: Fn(ImportEvent)> ScanTracker<'a, F> {
    fn new(emit: &'a F) -> Self {
        Self {
            emit,
            has_directory: false,
            started: false,
            scanned_dirs: 0,
            found_candidates: 0,
            last_emit: Instant::now(),
            dirs_since_emit: 0,
        }
    }

    fn snapshot(&self) -> ScanProgress {
        ScanProgress {
            scanned_dirs: self.scanned_dirs,
            found_candidates: self.found_candidates,
        }
    }

    fn begin_if_needed(&mut self) {
        if !self.started {
            self.started = true;
            self.dirs_since_emit = 0;
            self.last_emit = Instant::now();
            (self.emit)(ImportEvent::ScanProgress(self.snapshot()));
        }
    }

    fn maybe_emit(&mut self, force: bool) {
        let due = force
            || self.dirs_since_emit >= SCAN_PROGRESS_DIR_STRIDE
            || self.last_emit.elapsed() >= SCAN_PROGRESS_INTERVAL;
        if due {
            self.dirs_since_emit = 0;
            self.last_emit = Instant::now();
            (self.emit)(ImportEvent::ScanProgress(self.snapshot()));
        }
    }

    fn scan_directory(
        &mut self,
        directory: &Path,
        candidates: &mut Vec<Candidate>,
        failures: &mut Vec<FailedImport>,
    ) {
        self.has_directory = true;
        self.begin_if_needed();
        self.scanned_dirs += 1;
        self.dirs_since_emit += 1;

        let read_dir = match fs::read_dir(directory) {
            Ok(read_dir) => read_dir,
            Err(error) => {
                failures.push(FailedImport {
                    source_path: directory.to_path_buf(),
                    message: format!("无法读取文件夹：{error}"),
                });
                self.maybe_emit(false);
                return;
            }
        };
        let mut entries = Vec::new();
        for entry in read_dir {
            match entry {
                Ok(entry) => entries.push(entry),
                Err(error) => failures.push(FailedImport {
                    source_path: directory.to_path_buf(),
                    message: format!("读取文件夹条目失败：{error}"),
                }),
            }
        }
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let Ok(file_type) = entry.file_type() else {
                failures.push(FailedImport {
                    source_path: entry.path(),
                    message: "无法识别文件类型".to_owned(),
                });
                continue;
            };
            if file_type.is_symlink() {
                // Do not follow symlinked directories (prevents cycles) or files.
                continue;
            }
            let path = entry.path();
            if file_type.is_dir() {
                self.scan_directory(&path, candidates, failures);
            } else if file_type.is_file() {
                if let Some(format) = EbookFormat::detect_path(&path) {
                    candidates.push(Candidate {
                        path,
                        format: Some(format),
                    });
                    self.found_candidates += 1;
                }
            }
        }
        self.maybe_emit(false);
    }

    /// Reports the completed scan counts right before import processing starts.
    fn finish(&mut self) {
        if self.has_directory {
            self.maybe_emit(true);
        }
    }
}

fn expand_inputs<F: Fn(ImportEvent)>(inputs: &[PathBuf], emit: &F) -> Expansion {
    let mut candidates = Vec::new();
    let mut failures = Vec::new();
    let mut tracker = ScanTracker::new(emit);
    for path in inputs {
        match fs::metadata(path) {
            Ok(metadata) if metadata.is_dir() => {
                tracker.scan_directory(path, &mut candidates, &mut failures);
            }
            Ok(metadata) if metadata.is_file() => {
                candidates.push(Candidate {
                    path: path.clone(),
                    format: EbookFormat::detect_path(path),
                });
            }
            Ok(_) => {
                candidates.push(Candidate {
                    path: path.clone(),
                    format: None,
                });
            }
            Err(error) => failures.push(FailedImport {
                source_path: path.clone(),
                message: format!("无法访问导入路径：{error}"),
            }),
        }
    }
    tracker.finish();
    // Avoid counting the exact same path twice while preserving input order.
    let mut seen = HashSet::new();
    candidates.retain(|candidate| seen.insert(candidate.path.clone()));
    Expansion {
        candidates,
        failures,
    }
}

fn store_book_copy(
    books_dir: &Path,
    source_path: &Path,
    content_hash: &str,
    format: EbookFormat,
) -> Result<PathBuf, ImportError> {
    let target = managed_book_path(books_dir, content_hash, format);
    if target.is_file() {
        return Ok(target);
    }
    let bytes = fs::read(source_path)?;
    let actual_hash = blake3::hash(&bytes).to_hex().to_string();
    if actual_hash != content_hash {
        return Err(ImportError::SourceChanged(source_path.to_path_buf()));
    }
    vplib_sync::atomic_fs::atomic_write(&target, &bytes)?;
    Ok(target)
}

fn parse_metadata(
    path: &Path,
    format: EbookFormat,
    fallback_title: &str,
) -> Result<BookMetadata, ImportError> {
    match format {
        EbookFormat::Epub => parse_epub_metadata(path, fallback_title),
        EbookFormat::Pdf => parse_pdf_metadata(path, fallback_title),
        EbookFormat::Txt => parse_txt_metadata(path, fallback_title),
    }
}

#[derive(Debug, Default)]
struct EpubExtras {
    publisher: String,
    description: String,
    subject: String,
    isbn: String,
}

fn parse_epub_metadata(path: &Path, fallback_title: &str) -> Result<BookMetadata, ImportError> {
    let file = File::open(path)?;
    let meta = vplib_reader::load_epub_metadata_reader(file).map_err(|error| {
        ImportError::Metadata {
            path: path.to_path_buf(),
            message: error.to_string(),
        }
    })?;
    let title = meta
        .title
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(fallback_title)
        .to_owned();
    let author = meta.author.unwrap_or_default().trim().to_owned();
    let language = meta.language.unwrap_or_default().trim().to_owned();
    let estimated_pages = meta
        .estimated_char_count
        .saturating_add(EPUB_CHARS_PER_PAGE - 1)
        .checked_div(EPUB_CHARS_PER_PAGE)
        .unwrap_or(0)
        .max(1);
    let page_count = estimated_pages
        .max(meta.chapter_count as u64)
        .clamp(1, u32::MAX as u64) as u32;
    Ok(BookMetadata {
        title,
        author,
        publisher: meta.publisher,
        description: meta.description,
        subject: meta.subject,
        toc: meta.toc,
        text_sample: meta.text_sample,
        language,
        isbn: meta.isbn,
        page_count,
        format: EbookFormat::Epub,
    })
}

/// Full EPUB parse retained only for the rare unresolved-metadata fallback.
fn parse_epub_metadata_full(
    path: &Path,
    fallback_title: &str,
) -> Result<BookMetadata, ImportError> {
    let file = File::open(path)?;
    let book = vplib_reader::load_epub_reader(file).map_err(|error| ImportError::Metadata {
        path: path.to_path_buf(),
        message: error.to_string(),
    })?;
    let extras = read_epub_opf_metadata(path).unwrap_or_default();
    let title = book
        .title
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(fallback_title)
        .to_owned();
    let author = book.author.unwrap_or_default().trim().to_owned();
    let language = book.language.unwrap_or_default().trim().to_owned();
    let estimated_pages = book
        .next_char_offset
        .saturating_add(EPUB_CHARS_PER_PAGE - 1)
        .checked_div(EPUB_CHARS_PER_PAGE)
        .unwrap_or(0)
        .max(1);
    let page_count = estimated_pages
        .max(book.chapters.len() as u64)
        .clamp(1, u32::MAX as u64) as u32;
    let toc: Vec<String> = book
        .chapters
        .iter()
        .map(|chapter| chapter.title.trim().to_owned())
        .filter(|title| !title.is_empty())
        .take(10)
        .collect();
    let text_sample = sample_epub_blocks(&book.chapters);
    Ok(BookMetadata {
        title,
        author,
        publisher: extras.publisher,
        description: extras.description,
        subject: extras.subject,
        toc,
        text_sample,
        language,
        isbn: extras.isbn,
        page_count,
        format: EbookFormat::Epub,
    })
}

/// Collects at most ~1000 characters from the leading EPUB chapter blocks for
/// the foreign-original language ratio and lazy ONNX semantic fallback.
fn sample_epub_blocks(chapters: &[vplib_reader::EpubChapter]) -> String {
    let mut sample = String::new();
    for chapter in chapters {
        for block in &chapter.blocks {
            if sample.chars().count() >= 1000 {
                break;
            }
            let text = match block {
                vplib_reader::SemanticBlock::Heading { spans, .. }
                | vplib_reader::SemanticBlock::Paragraph { spans, .. }
                | vplib_reader::SemanticBlock::Blockquote { spans, .. }
                | vplib_reader::SemanticBlock::ListItem { spans, .. } => spans_text(spans),
                vplib_reader::SemanticBlock::CodeBlock { text, .. } => text.clone(),
                vplib_reader::SemanticBlock::TableRow { cells, .. } => cells
                    .iter()
                    .map(|spans| spans_text(spans))
                    .collect::<Vec<_>>()
                    .join(" "),
                vplib_reader::SemanticBlock::Image { .. }
                | vplib_reader::SemanticBlock::Divider { .. } => String::new(),
            };
            if !text.trim().is_empty() {
                if !sample.is_empty() {
                    sample.push(' ');
                }
                sample.push_str(text.trim());
            }
        }
        if sample.chars().count() >= 1000 {
            break;
        }
    }
    sample.chars().take(1000).collect()
}

fn spans_text(spans: &[vplib_reader::TextSpan]) -> String {
    spans
        .iter()
        .map(|span| span.text.as_str())
        .collect::<String>()
}

fn read_epub_opf_metadata(path: &Path) -> Option<EpubExtras> {
    let file = File::open(path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let container_bytes = read_zip_entry(&mut archive, "META-INF/container.xml")?;
    let container_text = String::from_utf8_lossy(&container_bytes);
    let container_doc = roxmltree::Document::parse(&container_text).ok()?;
    let opf_path = container_doc
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "rootfile")
        .and_then(|node| node.attribute("full-path"))?
        .trim();
    let opf_bytes = read_zip_entry(&mut archive, opf_path)?;
    let opf_text = String::from_utf8_lossy(&opf_bytes);
    let opf_doc = roxmltree::Document::parse(&opf_text).ok()?;

    let publisher = first_xml_text(&opf_doc, "publisher");
    let description = clean_markup(&first_xml_text(&opf_doc, "description"));
    let subject = opf_doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "subject")
        .map(xml_text_content)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(";");
    let mut isbn = String::new();
    for node in opf_doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "identifier")
    {
        let text = xml_text_content(node);
        if looks_like_isbn(&text) {
            isbn = text;
            break;
        }
    }
    Some(EpubExtras {
        publisher,
        description,
        subject,
        isbn,
    })
}

fn read_zip_entry(archive: &mut zip::ZipArchive<File>, name: &str) -> Option<Vec<u8>> {
    let clean = clean_zip_path(name);
    let mut file = archive.by_name(&clean).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

fn clean_zip_path(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    let mut parts = Vec::new();
    for part in replaced.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn first_xml_text(doc: &roxmltree::Document<'_>, local_name: &str) -> String {
    doc.descendants()
        .find(|node| node.is_element() && node.tag_name().name() == local_name)
        .map(xml_text_content)
        .unwrap_or_default()
}

fn xml_text_content(node: roxmltree::Node<'_, '_>) -> String {
    node.descendants()
        .filter(|child| child.is_text())
        .filter_map(|child| child.text())
        .collect::<String>()
        .trim()
        .to_owned()
}

fn clean_markup(input: &str) -> String {
    let mut without_tags = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                without_tags.push(' ');
            }
            _ if !in_tag => without_tags.push(ch),
            _ => {}
        }
    }
    without_tags.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn looks_like_isbn(value: &str) -> bool {
    let compact: String = value
        .chars()
        .filter(|ch| !matches!(ch, '-' | ' ' | '\t'))
        .collect();
    if compact.to_lowercase().starts_with("isbn") {
        return true;
    }
    (10..=13).contains(&compact.len())
        && compact.chars().filter(char::is_ascii_digit).count() >= 10
}

fn parse_txt_metadata(path: &Path, fallback_title: &str) -> Result<BookMetadata, ImportError> {
    let bytes = fs::read(path)?;
    let (text, encoding) = vplib_reader::decode_text(&bytes);
    let clean_text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
    let header_lines: Vec<&str> = clean_text
        .lines()
        .map(|line| line.trim().trim_start_matches('\u{FEFF}'))
        .filter(|line| !line.is_empty())
        .take(30)
        .collect();

    let mut title = String::new();
    let mut author = String::new();
    for line in &header_lines {
        if title.is_empty() {
            if let Some(value) = extract_labeled_value(line, &["书名", "标题"]) {
                title = value;
            }
        }
        if author.is_empty() {
            if let Some(value) = extract_author_value(line) {
                author = value;
            }
        }
    }
    if title.is_empty() {
        if let Some(first_line) = header_lines.first() {
            if let Some(value) = extract_wrapped_title(first_line) {
                title = value;
            }
        }
    }
    if title.is_empty() {
        title = fallback_title.to_owned();
    }

    let char_count = clean_text
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .count() as u64;
    let page_count = char_count
        .saturating_add(TXT_CHARS_PER_PAGE - 1)
        .checked_div(TXT_CHARS_PER_PAGE)
        .unwrap_or(0)
        .max(1)
        .clamp(1, u32::MAX as u64) as u32;
    let has_cjk = clean_text.chars().any(is_cjk_char);
    let language = if matches!(
        encoding,
        vplib_reader::TextEncoding::Utf16Le
            | vplib_reader::TextEncoding::Utf16Be
            | vplib_reader::TextEncoding::Gbk
    ) || has_cjk
    {
        "zh"
    } else {
        "en"
    };
    let text_sample: String = clean_text.chars().take(2000).collect();
    Ok(BookMetadata {
        title,
        author,
        publisher: String::new(),
        description: String::new(),
        subject: String::new(),
        toc: Vec::new(),
        text_sample,
        language: language.to_owned(),
        isbn: String::new(),
        page_count,
        format: EbookFormat::Txt,
    })
}

fn extract_labeled_value(line: &str, labels: &[&str]) -> Option<String> {
    for label in labels {
        let Some(rest) = line.strip_prefix(label) else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(rest) = rest.strip_prefix(':').or_else(|| rest.strip_prefix('：')) else {
            continue;
        };
        let value = rest.trim();
        if !value.is_empty() {
            return Some(value.to_owned());
        }
    }
    None
}

fn extract_author_value(line: &str) -> Option<String> {
    if let Some(value) = extract_labeled_value(line, &["作者"]) {
        return Some(value);
    }
    let rest = line.strip_prefix('著')?.trim_start().strip_prefix('者')?;
    let rest = rest.trim_start();
    let rest = rest.strip_prefix(':').or_else(|| rest.strip_prefix('：'))?;
    let value = rest.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

fn extract_wrapped_title(line: &str) -> Option<String> {
    let start = line.find('《')?;
    let after_start = &line[start + '《'.len_utf8()..];
    let end = after_start.find('》')?;
    let value = after_start[..end].trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

fn is_cjk_char(ch: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&ch)
}

fn parse_pdf_metadata(path: &Path, fallback_title: &str) -> Result<BookMetadata, ImportError> {
    let bytes = fs::read(path)?;
    let parsed_title = extract_pdf_info_string(&bytes, "Title");
    let title = if parsed_title.trim().is_empty() {
        fallback_title.to_owned()
    } else {
        parsed_title.trim().to_owned()
    };
    let author = extract_pdf_info_string(&bytes, "Author").trim().to_owned();
    let description = extract_pdf_info_string(&bytes, "Subject")
        .trim()
        .to_owned();
    let language = extract_pdf_info_string(&bytes, "Lang").trim().to_owned();
    Ok(BookMetadata {
        title,
        author,
        publisher: String::new(),
        description: description.clone(),
        subject: description,
        toc: Vec::new(),
        text_sample: String::new(),
        language,
        isbn: String::new(),
        page_count: count_pdf_pages(&bytes),
        format: EbookFormat::Pdf,
    })
}

fn extract_pdf_info_string(data: &[u8], key: &str) -> String {
    let token = format!("/{key}");
    let token_bytes = token.as_bytes();
    let mut search_from = 0_usize;
    while let Some(position) = find_subslice(data, token_bytes, search_from) {
        search_from = position + 1;
        let after_key = position + token_bytes.len();
        if data
            .get(after_key)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        {
            continue;
        }
        let mut cursor = after_key;
        while cursor < data.len() && is_pdf_whitespace(data[cursor]) {
            cursor += 1;
        }
        let parsed = match data.get(cursor) {
            Some(b'(') => parse_pdf_literal_string(data, cursor),
            Some(b'<') => parse_pdf_hex_string(data, cursor),
            _ => None,
        };
        if let Some((raw, _)) = parsed {
            let value = decode_pdf_bytes(&raw);
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    String::new()
}

fn is_pdf_whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | 0x0C | 0x00)
}

fn parse_pdf_literal_string(data: &[u8], start: usize) -> Option<(Vec<u8>, usize)> {
    if data.get(start) != Some(&b'(') {
        return None;
    }
    let mut output = Vec::new();
    let mut depth = 1_usize;
    let mut index = start + 1;
    while index < data.len() && depth > 0 {
        let byte = data[index];
        match byte {
            b'\\' => {
                index += 1;
                if index >= data.len() {
                    break;
                }
                let escaped = data[index];
                match escaped {
                    b'n' => output.push(b'\n'),
                    b'r' => output.push(b'\r'),
                    b't' => output.push(b'\t'),
                    b'b' => output.push(8),
                    b'f' => output.push(12),
                    b'(' | b')' | b'\\' => output.push(escaped),
                    b'\r' => {
                        if data.get(index + 1) == Some(&b'\n') {
                            index += 1;
                        }
                    }
                    b'\n' => {}
                    b'0'..=b'7' => {
                        let mut octal = u32::from(escaped - b'0');
                        let mut digits = 1_u32;
                        while digits < 3
                            && index + 1 < data.len()
                            && matches!(data[index + 1], b'0'..=b'7')
                        {
                            index += 1;
                            digits += 1;
                            octal = octal * 8 + u32::from(data[index] - b'0');
                        }
                        output.push((octal & 0xFF) as u8);
                    }
                    other => output.push(other),
                }
            }
            b'(' => {
                depth += 1;
                output.push(b'(');
            }
            b')' => {
                depth -= 1;
                if depth > 0 {
                    output.push(b')');
                }
            }
            other => output.push(other),
        }
        index += 1;
    }
    if depth != 0 {
        return None;
    }
    Some((output, index))
}

fn parse_pdf_hex_string(data: &[u8], start: usize) -> Option<(Vec<u8>, usize)> {
    if data.get(start) != Some(&b'<') || data.get(start + 1) == Some(&b'<') {
        return None;
    }
    let end = data[start + 1..]
        .iter()
        .position(|byte| *byte == b'>')?
        + start
        + 1;
    let hex: Vec<u8> = data[start + 1..end]
        .iter()
        .copied()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    let mut output = Vec::with_capacity(hex.len() / 2 + 1);
    let mut index = 0_usize;
    while index + 1 < hex.len() {
        let high = hex_nibble(hex[index])?;
        let low = hex_nibble(hex[index + 1])?;
        output.push((high << 4) | low);
        index += 2;
    }
    if index < hex.len() {
        let high = hex_nibble(hex[index])?;
        output.push(high << 4);
    }
    Some((output, end + 1))
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn decode_pdf_bytes(bytes: &[u8]) -> String {
    if bytes.len() >= 2 {
        if bytes[0] == 0xFE && bytes[1] == 0xFF {
            return decode_pdf_utf16(&bytes[2..], false);
        }
        if bytes[0] == 0xFF && bytes[1] == 0xFE {
            return decode_pdf_utf16(&bytes[2..], true);
        }
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_owned();
    }
    bytes.iter().map(|byte| *byte as char).collect()
}

fn decode_pdf_utf16(bytes: &[u8], little_endian: bool) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| {
            if little_endian {
                u16::from_le_bytes([pair[0], pair[1]])
            } else {
                u16::from_be_bytes([pair[0], pair[1]])
            }
        })
        .collect();
    char::decode_utf16(units)
        .filter_map(Result::ok)
        .collect()
}

fn count_pdf_pages(data: &[u8]) -> u32 {
    let mut direct_pages = 0_u32;
    let mut search_from = 0_usize;
    while let Some(position) = find_subslice(data, b"/Type", search_from) {
        search_from = position + 5;
        let mut cursor = position + 5;
        while cursor < data.len() && is_pdf_whitespace(data[cursor]) {
            cursor += 1;
        }
        if data[cursor..].starts_with(b"/Page") {
            let after = cursor + 5;
            if !data
                .get(after)
                .is_some_and(|byte| byte.is_ascii_alphabetic())
            {
                direct_pages = direct_pages.saturating_add(1);
            }
        }
    }
    if direct_pages > 0 {
        return direct_pages;
    }

    let mut tree_count = 0_u32;
    search_from = 0;
    while let Some(position) = find_subslice(data, b"/Count", search_from) {
        search_from = position + 6;
        let mut cursor = position + 6;
        while cursor < data.len() && is_pdf_whitespace(data[cursor]) {
            cursor += 1;
        }
        let start = cursor;
        while cursor < data.len() && data[cursor].is_ascii_digit() {
            cursor += 1;
        }
        if cursor > start {
            if let Ok(value) = std::str::from_utf8(&data[start..cursor])
                .ok()
                .and_then(|text| text.parse::<u32>().ok())
                .ok_or(())
            {
                if value > 0 && value < 100_000 {
                    tree_count = tree_count.max(value);
                }
            }
        }
    }
    if tree_count > 0 {
        tree_count
    } else {
        1
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from >= haystack.len() || haystack.len() - from < needle.len() {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|position| from + position)
}

fn display_name_for_path(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn fallback_title(path: &Path) -> String {
    let title = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().trim().to_owned())
        .unwrap_or_default();
    if title.is_empty() {
        "未知书籍".to_owned()
    } else {
        title
    }
}

fn current_time_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn elapsed_ms(started: Instant) -> u64 {
    started.elapsed().as_millis().min(u64::MAX as u128) as u64
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::time::Duration;

    use super::*;
    use crate::db::{decode_book_envelope, Database};
    use vplib_sync::merge_engine::{BookRecord, LibraryData, ProgressPolicy};

    fn temp_config(dir: &tempfile::TempDir) -> ImportConfig {
        let data_dir = dir.path().join("ConiLibrary");
        ImportConfig {
            db_path: data_dir.join("library.db"),
            books_dir: data_dir.join("books"),
            device_id: "desktop-test".to_owned(),
            model_dir: None,
            reader_cache_dir: data_dir.join("cache").join("reader"),
        }
    }

    fn write_txt(path: &Path, content: &str) -> PathBuf {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
        path.to_path_buf()
    }

    fn write_minimal_epub(
        path: &Path,
        title: &str,
        author: &str,
        publisher: &str,
        description: &str,
        body: &str,
    ) -> PathBuf {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let file = File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("mimetype", stored).unwrap();
        zip.write_all(b"application/epub+zip").unwrap();
        zip.start_file("META-INF/container.xml", stored).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#,
        )
        .unwrap();
        zip.start_file("OEBPS/content.opf", stored).unwrap();
        let escaped_description = description
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let opf = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="uid">isbn:978-7-111-12345-6</dc:identifier>
    <dc:title>{title}</dc:title>
    <dc:creator>{author}</dc:creator>
    <dc:publisher>{publisher}</dc:publisher>
    <dc:description>{escaped_description}</dc:description>
    <dc:language>zh-CN</dc:language>
  </metadata>
  <manifest>
    <item id="chap1" href="chap1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
    <itemref idref="chap1"/>
  </spine>
</package>"#
        );
        zip.write_all(opf.as_bytes()).unwrap();
        zip.start_file("OEBPS/chap1.xhtml", stored).unwrap();
        let xhtml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head><title>{title}</title></head>
  <body><h1>第一章</h1><p>{body}</p></body>
</html>"#
        );
        zip.write_all(xhtml.as_bytes()).unwrap();
        zip.finish().unwrap();
        path.to_path_buf()
    }

    fn write_minimal_pdf(
        path: &Path,
        title: &str,
        author: &str,
        subject: &str,
        pages: usize,
    ) -> PathBuf {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let mut pdf = String::from("%PDF-1.4\n");
        pdf.push_str(&format!(
            "1 0 obj\n<< /Title ({title}) /Author ({author}) /Subject ({subject}) /Lang (zh) >>\nendobj\n"
        ));
        for index in 0..pages {
            pdf.push_str(&format!(
                "{} 0 obj\n<< /Type /Page /Parent 2 0 R >>\nendobj\n",
                index + 3
            ));
        }
        pdf.push_str(&format!(
            "2 0 obj\n<< /Type /Pages /Count {pages} >>\nendobj\n%%EOF\n"
        ));
        fs::write(path, pdf).unwrap();
        path.to_path_buf()
    }

    fn wait_for_finish(service: &ImportService, timeout: Duration) -> (ImportReport, Vec<ImportEvent>) {
        let started = Instant::now();
        let mut all_events = Vec::new();
        loop {
            for event in service.poll() {
                all_events.push(event.clone());
                if let ImportEvent::Finished(report) = event {
                    return (report, all_events);
                }
            }
            if started.elapsed() > timeout {
                panic!("timed out waiting for import to finish");
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn classifier_model_assets_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("assets")
            .join("models")
    }

    fn copy_model_assets(dest: &Path) -> bool {
        let source = classifier_model_assets_dir();
        let onnx = source.join("model_quantized.onnx");
        let tokenizer = source.join("tokenizer.json");
        if !onnx.is_file() || !tokenizer.is_file() {
            return false;
        }
        fs::create_dir_all(dest).unwrap();
        fs::copy(&onnx, dest.join("model_quantized.onnx")).unwrap();
        fs::copy(&tokenizer, dest.join("tokenizer.json")).unwrap();
        true
    }

    #[test]
    fn metadata_less_epub_and_txt_use_local_model_and_deleted_model_falls_back() {
        let dir = tempfile::tempdir().unwrap();
        let models_dir = dir.path().join("models");
        if !copy_model_assets(&models_dir) {
            eprintln!("skipping desktop semantic test: model assets are not present");
            return;
        }
        let mut config = temp_config(&dir);
        config.model_dir = Some(models_dir.clone());

        let abstract_text =
            "十万年前，地球上至少有六种不同的人，为何最终只剩下智人一种？";
        let epub_path = write_minimal_epub(
            &dir.path().join("inbox/人类简史.epub"),
            "",
            "",
            "",
            "",
            abstract_text,
        );
        let txt_path = write_txt(
            &dir.path().join("inbox/人类简史.txt"),
            &format!("{abstract_text} 这是正文内容的重复说明。{}", "内容".repeat(80)),
        );

        let report = run_import_batch(&config, &[epub_path, txt_path], &|_| {});
        assert!(report.failed.is_empty(), "unexpected failures: {:?}", report.failed);
        assert_eq!(report.imported.len(), 2);
        for book in &report.imported {
            // Model id 1 (历史与传记) mapped to app category 2.
            assert_eq!(book.category_id, 2, "book `{}`", book.title);
        }

        // T53: deleting the runtime ONNX file must not crash or corrupt data,
        // the batch degrades to the deterministic rule classifier instead.
        fs::remove_file(models_dir.join("model_quantized.onnx")).unwrap();
        let fallback_path = write_txt(
            &dir.path().join("inbox/降级测试.txt"),
            &format!("{abstract_text} 这是另一本没有元数据的书。{}", "正文".repeat(80)),
        );
        let fallback_report = run_import_batch(&config, &[fallback_path], &|_| {});
        assert!(fallback_report.failed.is_empty(), "unexpected failures: {:?}", fallback_report.failed);
        assert_eq!(fallback_report.imported.len(), 1);
        assert_eq!(fallback_report.imported[0].category_id, 1);
        let database = Database::open(&config.db_path).unwrap();
        assert_eq!(database.load_books().unwrap().len(), 3);
    }

    #[test]
    fn ebook_format_detection_matches_android_contract() {
        assert_eq!(
            EbookFormat::detect("novel.epub", None),
            Some(EbookFormat::Epub)
        );
        assert_eq!(
            EbookFormat::detect("PAPER.PDF", None),
            Some(EbookFormat::Pdf)
        );
        assert_eq!(EbookFormat::detect("book.txt", None), Some(EbookFormat::Txt));
        assert_eq!(
            EbookFormat::detect("book.text", None),
            Some(EbookFormat::Txt)
        );
        assert_eq!(
            EbookFormat::detect("book.epub", Some("text/plain")),
            Some(EbookFormat::Epub)
        );
        assert_eq!(
            EbookFormat::detect("noext", Some("application/epub+zip")),
            Some(EbookFormat::Epub)
        );
        assert_eq!(
            EbookFormat::detect("noext", Some("application/pdf")),
            Some(EbookFormat::Pdf)
        );
        assert_eq!(
            EbookFormat::detect("noext", Some("text/plain; charset=utf-8")),
            Some(EbookFormat::Txt)
        );
        assert_eq!(EbookFormat::detect("notes.md", None), None);
        assert_eq!(EbookFormat::detect("archive.zip", Some("application/zip")), None);
    }

    #[test]
    fn streaming_hash_matches_blake3_and_spine_sizing_stays_in_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_txt(&dir.path().join("large.txt"), &"所有权系统".repeat(20_000));
        let bytes = fs::read(&path).unwrap();
        assert_eq!(
            hash_file_blake3(&path).unwrap(),
            blake3::hash(&bytes).to_hex().to_string()
        );

        let empty = dir.path().join("empty.txt");
        fs::write(&empty, b"").unwrap();
        assert_eq!(
            hash_file_blake3(&empty).unwrap(),
            "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
        );

        let mut last_width = SpineSizing::MIN_WIDTH_MM;
        for pages in [1, 50, 400, 800, 5000] {
            let width = SpineSizing::width_mm(pages, 1024 * 1024 * 10);
            assert!((SpineSizing::MIN_WIDTH_MM..=SpineSizing::MAX_WIDTH_MM).contains(&width));
            assert!(width >= last_width);
            last_width = width;
            let height = SpineSizing::height_mm("ab000000000000000000000000000000", pages);
            assert!((SpineSizing::MIN_HEIGHT_MM..=SpineSizing::MAX_HEIGHT_MM).contains(&height));
        }
        assert_eq!(SpineSizing::width_mm(0, 0), SpineSizing::MIN_WIDTH_MM);
        assert_eq!(SpineSizing::width_mm(800, 1024 * 1024 * 64), 55);
    }

    #[test]
    fn book_id_from_hash_is_non_negative_and_deterministic() {
        let hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let id = book_id_from_hash(hash, 0);
        assert_eq!(id, 0x0123_4567_89ab_cdef);
        assert_eq!(id, book_id_from_hash(hash, 0));
        assert_ne!(id, book_id_from_hash(hash, 1));
        assert_eq!(book_id_from_hash(&"0".repeat(64), 0), 1);
        assert!(book_id_from_hash(&"f".repeat(64), 0) > 0);
    }

    #[test]
    fn recursive_folder_imports_epub_pdf_txt_and_persists_managed_copies_and_sync_log() {
        let dir = tempfile::tempdir().unwrap();
        let config = temp_config(&dir);
        let input = dir.path().join("inbox");
        let epub_path = write_minimal_epub(
            &input.join("nested").join("rust.epub"),
            "深入理解计算机系统",
            "Randal E. Bryant",
            "机械工业出版社",
            "<p>计算机 系统 程序员的视角</p>",
            "处理器、存储器与操作系统。",
        );
        let pdf_path = write_minimal_pdf(
            &input.join("papers").join("law.pdf"),
            "中华人民共和国宪法",
            "全国人民代表大会",
            "国家根本法 政治 法律",
            3,
        );
        let txt_name_only = write_txt(
            &input.join("literature").join("《活着》.txt"),
            "《活着》\n作者：余华\n地主少爷福贵的一生，讲述人与命运的故事。\n",
        );
        let txt_header = write_txt(
            &input.join("deep").join("history.txt"),
            "书名：中国通史\n作者：吕思勉\n\n从上古到近代的历史通史。\n",
        );
        write_txt(&input.join("deep").join("ignore.md"), "not an ebook");

        let service = ImportService::with_config(config.clone()).unwrap();
        service.submit(vec![input]).unwrap();
        let (report, events) = wait_for_finish(&service, Duration::from_secs(30));

        assert!(events
            .iter()
            .any(|event| matches!(event, ImportEvent::Started { total: 4 })));
        assert!(events
            .iter()
            .any(|event| matches!(event, ImportEvent::Progress(_))));
        assert!(report.failed.is_empty(), "unexpected failures: {:?}", report.failed);
        assert!(report.skipped.is_empty(), "unexpected skips: {:?}", report.skipped);
        assert_eq!(report.imported.len(), 4);

        let epub = report
            .imported
            .iter()
            .find(|book| book.source_path == epub_path)
            .unwrap();
        assert_eq!(epub.format, EbookFormat::Epub);
        assert_eq!(epub.title, "深入理解计算机系统");
        assert_eq!(epub.author, "Randal E. Bryant");
        assert_eq!(epub.publisher, "机械工业出版社");
        assert_eq!(epub.description, "计算机 系统 程序员的视角");
        assert_eq!(epub.isbn, "isbn:978-7-111-12345-6");
        assert_eq!(epub.language, "zh-CN");
        assert!(epub.page_count >= 1);
        assert!(epub.managed_path.is_file());
        assert_eq!(
            fs::read(&epub.managed_path).unwrap(),
            fs::read(&epub_path).unwrap()
        );
        assert!(epub.managed_path.starts_with(&config.books_dir));

        let pdf = report
            .imported
            .iter()
            .find(|book| book.source_path == pdf_path)
            .unwrap();
        assert_eq!(pdf.format, EbookFormat::Pdf);
        assert_eq!(pdf.title, "中华人民共和国宪法");
        assert_eq!(pdf.author, "全国人民代表大会");
        assert_eq!(pdf.description, "国家根本法 政治 法律");
        assert_eq!(pdf.page_count, 3);
        assert_eq!(pdf.category_id, 5);
        assert_eq!(pdf.zone, "B");
        assert_eq!(pdf.category_color_hex, "#2563EB");

        let name_only = report
            .imported
            .iter()
            .find(|book| book.source_path == txt_name_only)
            .unwrap();
        assert_eq!(name_only.title, "活着");
        assert_eq!(name_only.author, "余华");
        assert_eq!(name_only.category_id, 1);
        assert_eq!(name_only.language, "zh");

        let history = report
            .imported
            .iter()
            .find(|book| book.source_path == txt_header)
            .unwrap();
        assert_eq!(history.title, "中国通史");
        assert_eq!(history.author, "吕思勉");
        assert_eq!(history.category_id, 2);
        assert_eq!(history.zone, "A");
        assert_eq!(history.category_color_hex, "#D97706");

        // Every imported book went through the shared SQLite/sync-log store.
        let db = Database::open(&config.db_path).unwrap();
        let books = db.load_books().unwrap();
        assert_eq!(books.len(), 4);
        let log = db.load_sync_log().unwrap();
        assert_eq!(log.len(), 4);
        for entry in &log {
            assert_eq!(entry.entity_type, "book");
            assert_eq!(entry.operation, "UPSERT");
            assert_eq!(entry.device_id, config.device_id);
            let envelope = decode_book_envelope(&entry.payload_msgpack).unwrap();
            assert_eq!(envelope.record.content_hash.len(), 64);
            assert_eq!(envelope.record.sync_version, 1);
            let record = crate::db::book_to_sync_record(&envelope.record).unwrap();
            let local = LibraryData {
                device_id: config.device_id.clone(),
                books: vec![record],
                notes: Vec::new(),
                bookmarks: Vec::new(),
            };
            let remote = LibraryData {
                device_id: "android-peer".to_owned(),
                books: Vec::new(),
                notes: Vec::new(),
                bookmarks: Vec::new(),
            };
            let merged =
                vplib_sync::merge_engine::merge_libraries(&local, &remote, ProgressPolicy::MaxProgress);
            let synced_book: &BookRecord = &merged.merged.books[0];
            assert_eq!(synced_book.updated_at, envelope.record.updated_at as u64);
        }
        let managed_files = fs::read_dir(&config.books_dir).unwrap().count();
        assert_eq!(managed_files, 4);
        let categories: HashSet<i32> = books.iter().map(|book| book.category_id).collect();
        assert_eq!(categories, HashSet::from([1, 2, 5, 13]));
    }

    #[test]
    fn folder_scan_emits_live_scan_progress_before_import_started() {
        let dir = tempfile::tempdir().unwrap();
        let config = temp_config(&dir);
        let input = dir.path().join("tree");
        for (folder, name) in [("a", "one"), ("b", "two"), ("nested/c", "three")] {
            write_txt(
                &input.join(folder).join(format!("{name}.txt")),
                &format!("书名：扫描测试 {name}\n作者：测试\n正文内容 {name}。\n"),
            );
        }
        // Non-ebook files should not count as discovered candidates.
        fs::create_dir_all(input.join("ignored")).unwrap();
        fs::write(input.join("ignored").join("readme.md"), b"not an ebook").unwrap();

        let service = ImportService::with_config(config).unwrap();
        service.submit(vec![input]).unwrap();
        let (report, events) = wait_for_finish(&service, Duration::from_secs(30));
        assert!(report.failed.is_empty(), "unexpected failures: {:?}", report.failed);
        assert_eq!(report.imported.len(), 3);

        let scan_events: Vec<(usize, ScanProgress)> = events
            .iter()
            .enumerate()
            .filter_map(|(index, event)| match event {
                ImportEvent::ScanProgress(scan) => Some((index, *scan)),
                _ => None,
            })
            .collect();
        assert!(
            !scan_events.is_empty(),
            "folder import must emit live scan progress events"
        );
        assert_eq!(scan_events.first().unwrap().1, ScanProgress::default());
        let (last_scan_index, last_scan) = *scan_events.last().unwrap();
        assert_eq!(last_scan.found_candidates, 3);
        // tree + a + b + nested + nested/c + ignored = 6 directories walked.
        assert_eq!(last_scan.scanned_dirs, 6);

        let started_index = events
            .iter()
            .position(|event| matches!(event, ImportEvent::Started { total: 3 }))
            .expect("Started with final total must be emitted");
        assert!(
            last_scan_index < started_index,
            "final scan progress must precede Started"
        );
        // Scan heartbeats must be non-decreasing and finish before Started.
        for window in scan_events.windows(2) {
            assert!(window[0].1.scanned_dirs <= window[1].1.scanned_dirs);
            assert!(window[0].1.found_candidates <= window[1].1.found_candidates);
        }
    }

    #[test]
    fn duplicate_content_is_skipped_by_blake3_and_adds_no_new_journal_row() {
        let dir = tempfile::tempdir().unwrap();
        let config = temp_config(&dir);
        let first = write_txt(
            &dir.path().join("first.txt"),
            "书名：时间简史\n作者：史蒂芬·霍金\n关于宇宙的科普。\n",
        );
        let second = write_txt(
            &dir.path().join("second.txt"),
            "书名：时间简史\n作者：史蒂芬·霍金\n关于宇宙的科普。\n",
        );
        let expected_hash = blake3::hash(&fs::read(&first).unwrap())
            .to_hex()
            .to_string();

        let service = ImportService::with_config(config.clone()).unwrap();
        service.submit(vec![first.clone(), second.clone()]).unwrap();
        let (report, _) = wait_for_finish(&service, Duration::from_secs(30));
        assert_eq!(report.imported.len(), 1);
        assert_eq!(report.duplicate_count(), 1);
        assert_eq!(report.unsupported_count(), 0);
        assert!(report.failed.is_empty());
        assert_eq!(report.imported[0].content_hash, expected_hash);
        let skipped = &report.skipped[0];
        assert_eq!(skipped.reason, REASON_DUPLICATE);
        assert_eq!(skipped.content_hash.as_deref(), Some(expected_hash.as_str()));
        assert_eq!(skipped.source_path, second);

        // Re-importing the same content later is also a duplicate, and the
        // append-only journal has exactly one row from the first import.
        service.submit(vec![first]).unwrap();
        let (second_report, _) = wait_for_finish(&service, Duration::from_secs(30));
        assert_eq!(second_report.imported.len(), 0);
        assert_eq!(second_report.duplicate_count(), 1);
        let db = Database::open(&config.db_path).unwrap();
        assert_eq!(db.load_books().unwrap().len(), 1);
        assert_eq!(db.load_sync_log().unwrap().len(), 1);
        assert_eq!(fs::read_dir(&config.books_dir).unwrap().count(), 1);
    }

    #[test]
    fn direct_unsupported_files_are_skipped_and_missing_paths_fail_without_aborting() {
        let dir = tempfile::tempdir().unwrap();
        let config = temp_config(&dir);
        let markdown = dir.path().join("notes.md");
        fs::write(&markdown, b"unsupported").unwrap();
        let missing = dir.path().join("missing.epub");
        let good = write_txt(
            &dir.path().join("good.txt"),
            "书名：算法导论\n作者：Thomas H. Cormen\n计算机算法。\n",
        );

        let service = ImportService::with_config(config.clone()).unwrap();
        service
            .submit(vec![markdown.clone(), missing.clone(), good])
            .unwrap();
        let (report, _) = wait_for_finish(&service, Duration::from_secs(30));
        assert_eq!(report.imported.len(), 1);
        assert_eq!(report.unsupported_count(), 1);
        assert_eq!(report.skipped[0].source_path, markdown);
        assert_eq!(report.skipped[0].content_hash, None);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].source_path, missing);
        assert!(report.failed[0].message.contains("无法访问导入路径"));

        let db = Database::open(&config.db_path).unwrap();
        assert_eq!(db.load_books().unwrap().len(), 1);
        assert_eq!(db.load_sync_log().unwrap().len(), 1);
    }

    #[test]
    fn pdf_parser_supports_literal_and_utf16_hex_metadata_as_well_as_tree_page_count() {
        let dir = tempfile::tempdir().unwrap();
        let config = temp_config(&dir);
        let path = dir.path().join("hex.pdf");
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.4\n1 0 obj\n<< /Title <FEFF");
        for unit in "计算机".encode_utf16() {
            pdf.extend_from_slice(&format!("{unit:04X}").as_bytes());
        }
        pdf.extend_from_slice(
            b"> /Author (Ada\\245Lovelace) /Subject (systems \\(engineering\\)) >>\nendobj\n\
              2 0 obj\n<< /Type /Pages /Count 7 >>\nendobj\n%%EOF\n",
        );
        fs::write(&path, pdf).unwrap();

        let service = ImportService::with_config(config.clone()).unwrap();
        service.submit(vec![path]).unwrap();
        let (report, _) = wait_for_finish(&service, Duration::from_secs(30));
        assert!(report.failed.is_empty(), "unexpected failures: {:?}", report.failed);
        assert_eq!(report.imported.len(), 1);
        let book = &report.imported[0];
        assert_eq!(book.title, "计算机");
        assert_eq!(book.author, "Ada¥Lovelace");
        assert_eq!(book.description, "systems (engineering)");
        assert_eq!(book.page_count, 7);
        assert_eq!(book.category_id, 13);
        assert_eq!(book.zone, "D");
    }

    #[test]
    fn malformed_epub_fails_only_its_own_item_and_batch_continues() {
        let dir = tempfile::tempdir().unwrap();
        let config = temp_config(&dir);
        let broken = dir.path().join("broken.epub");
        fs::write(&broken, b"definitely not a zip archive").unwrap();
        let good = write_txt(
            &dir.path().join("good.txt"),
            "书名：红楼梦\n作者：曹雪芹\n古典文学名著。\n",
        );

        let service = ImportService::with_config(config.clone()).unwrap();
        service.submit(vec![broken.clone(), good]).unwrap();
        let (report, _) = wait_for_finish(&service, Duration::from_secs(30));
        assert_eq!(report.imported.len(), 1);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].source_path, broken);
        // The hybrid rule funnel routes 《红楼梦》 through the model taxonomy's
        // 古籍与传统文化 category (17), mapped to app category 2 (历史与传记).
        assert_eq!(report.imported[0].category_id, 2);
        let db = Database::open(&config.db_path).unwrap();
        assert_eq!(db.load_books().unwrap().len(), 1);
        assert_eq!(db.load_sync_log().unwrap().len(), 1);
    }

    #[test]
    fn background_batch_import_of_50_books_does_not_block_main_render_loop() {
        let dir = tempfile::tempdir().unwrap();
        let config = temp_config(&dir);
        let input = dir.path().join("batch50");
        fs::create_dir_all(&input).unwrap();
        let mut paths = Vec::with_capacity(50);
        for index in 0..50 {
            let path = write_txt(
                &input.join(format!("book-{index:02}.txt")),
                &format!(
                    "书名：批量测试电子书 {index:02}\n作者：测试作者 {index}\n这是第 {index} 本唯一的电子书正文内容，用于验证后台批量导入。\n"
                ),
            );
            paths.push(path);
        }

        let service = ImportService::with_config(config.clone()).unwrap();
        let submit_started = Instant::now();
        service.submit(paths).unwrap();
        let submit_elapsed = submit_started.elapsed();
        assert!(
            submit_elapsed < Duration::from_millis(150),
            "submit blocked the UI thread for {submit_elapsed:?}"
        );

        // Simulate the render/event loop polling while the background worker
        // hashes, parses, copies and commits the 50 books.
        let wait_started = Instant::now();
        let mut last_tick = Instant::now();
        let mut max_frame_gap = Duration::ZERO;
        let mut frame_ticks = 0_usize;
        let mut started_total = None;
        let mut last_progress = ImportProgress::default();
        let mut finished = None;
        let mut streamed_book_ids = HashSet::new();
        while wait_started.elapsed() < Duration::from_secs(60) {
            let now = Instant::now();
            max_frame_gap = max_frame_gap.max(now.saturating_duration_since(last_tick));
            last_tick = now;
            frame_ticks += 1;
            for event in service.poll() {
                match event {
                    ImportEvent::ScanProgress(_) => {}
                    ImportEvent::Started { total } => started_total = Some(total),
                    ImportEvent::BookImported(book) => {
                        streamed_book_ids.insert(book.book_id);
                    }
                    ImportEvent::Progress(progress) => last_progress = progress,
                    ImportEvent::Finished(report) => {
                        finished = Some(report);
                        break;
                    }
                }
            }
            if finished.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        let report = finished.expect("50-book import should finish within 60 seconds");
        assert_eq!(started_total, Some(50));
        assert_eq!(last_progress.total, 50);
        assert_eq!(last_progress.processed, 50);
        assert!(frame_ticks >= 1);
        assert!(
            max_frame_gap < Duration::from_millis(250),
            "main loop was blocked for {max_frame_gap:?}"
        );
        assert!(report.failed.is_empty(), "unexpected failures: {:?}", report.failed);
        assert!(report.skipped.is_empty(), "unexpected skips: {:?}", report.skipped);
        assert_eq!(report.imported.len(), 50);
        assert_eq!(
            report
                .imported
                .iter()
                .map(|book| book.book_id)
                .collect::<HashSet<_>>()
                .len(),
            50
        );
        assert_eq!(
            streamed_book_ids.len(),
            50,
            "every imported book must stream to the UI before Finished"
        );

        let db = Database::open(&config.db_path).unwrap();
        assert_eq!(db.load_books().unwrap().len(), 50);
        assert_eq!(db.load_sync_log().unwrap().len(), 50);
        assert_eq!(fs::read_dir(&config.books_dir).unwrap().count(), 50);
    }

    #[test]
    fn empty_submit_is_a_noop_and_worker_restarts_cleanly_after_drop() {
        let dir = tempfile::tempdir().unwrap();
        let config = temp_config(&dir);
        let service = ImportService::with_config(config.clone()).unwrap();
        service.submit(Vec::new()).unwrap();
        thread::sleep(Duration::from_millis(10));
        assert!(service.poll().is_empty());
        drop(service);

        let path = write_txt(&dir.path().join("after-restart.txt"), "书名：重启测试\n正文。");
        let restarted = ImportService::with_config(config).unwrap();
        restarted.submit(vec![path]).unwrap();
        let (report, _) = wait_for_finish(&restarted, Duration::from_secs(30));
        assert_eq!(report.imported.len(), 1);
    }

    #[test]
    fn progress_events_stream_books_into_live_catalog_and_category_stats_before_finish() {
        use crate::ui::{LibraryCatalog, WorkspaceController};

        let dir = tempfile::tempdir().unwrap();
        let config = temp_config(&dir);
        let input = dir.path().join("inbox");
        let paths = vec![
            write_txt(
                &input.join("literature.txt"),
                "书名：《活着》\n作者：余华\n地主少爷福贵的一生，讲述人与命运的故事。\n",
            ),
            write_txt(
                &input.join("history.txt"),
                "书名：中国通史\n作者：吕思勉\n从上古到近代的历史通史。\n",
            ),
            write_txt(
                &input.join("science.txt"),
                "书名：时间简史\n作者：霍金\n宇宙、黑洞与量子物理的科普读物。\n",
            ),
        ];

        let service = ImportService::with_config(config).unwrap();
        service.submit(paths).unwrap();

        let mut controller =
            WorkspaceController::new(1360.0, 910.0, LibraryCatalog::empty()).unwrap();
        let mut streamed_categories: HashMap<i32, usize> = HashMap::new();
        let mut observed_mid_import_catalog = false;
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut finished = None;
        while Instant::now() < deadline {
            let Some(event) = service.poll_next() else {
                thread::sleep(Duration::from_millis(1));
                continue;
            };
            match event {
                ImportEvent::BookImported(book) => {
                    *streamed_categories.entry(book.category_id).or_insert(0) += 1;
                    controller.apply_imported_book(&book).unwrap();
                }
                ImportEvent::Progress(progress) => {
                    if progress.processed < progress.total && progress.imported > 0 {
                        let stats = controller.catalog.category_stats();
                        assert_eq!(stats.len(), 21);
                        let total: usize = stats.iter().map(|stat| stat.total).sum();
                        assert_eq!(total, progress.imported);
                        for (category_id, expected) in &streamed_categories {
                            let stat = stats
                                .iter()
                                .find(|stat| stat.category_id == *category_id)
                                .unwrap();
                            assert_eq!(stat.total, *expected);
                        }
                        observed_mid_import_catalog = true;
                    }
                }
                ImportEvent::Finished(report) => {
                    finished = Some(report);
                    break;
                }
                ImportEvent::ScanProgress(_) | ImportEvent::Started { .. } => {}
            }
        }
        let report = finished.expect("batch import should finish");
        assert!(report.failed.is_empty(), "unexpected failures: {:?}", report.failed);
        assert_eq!(report.imported.len(), 3);
        assert!(
            observed_mid_import_catalog,
            "live catalog must show committed books before the batch finishes"
        );
        let stats = controller.catalog.category_stats();
        let total: usize = stats.iter().map(|stat| stat.total).sum();
        assert_eq!(total, 3);
        for book in &report.imported {
            let stat = stats
                .iter()
                .find(|stat| stat.category_id == book.category_id)
                .unwrap();
            assert!(stat.total >= 1);
        }
    }

    #[test]
    fn large_batch_progress_chain_keeps_every_book_and_valid_category() {
        use crate::ui::{LibraryCatalog, WorkspaceController};

        let dir = tempfile::tempdir().unwrap();
        let config = temp_config(&dir);
        let input = dir.path().join("batch120");
        fs::create_dir_all(&input).unwrap();
        let subjects = [
            "文学", "历史", "哲学", "数学", "物理", "计算机", "医学", "经济", "艺术", "法律",
        ];
        let mut paths = Vec::with_capacity(120);
        for index in 0..120 {
            let subject = subjects[index % subjects.len()];
            let path = write_txt(
                &input.join(format!("book-{index:03}.txt")),
                &format!(
                    "书名：{subject} 批量回归 {index:03}\n作者：测试作者 {index}\n这是第 {index} 本唯一的正文内容。\n"
                ),
            );
            paths.push(path);
        }

        let service = ImportService::with_config(config.clone()).unwrap();
        service.submit(paths).unwrap();
        let mut controller =
            WorkspaceController::new(1360.0, 910.0, LibraryCatalog::empty()).unwrap();
        let mut pending = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut finished = None;
        while Instant::now() < deadline {
            let Some(event) = service.poll_next() else {
                thread::sleep(Duration::from_millis(1));
                continue;
            };
            match event {
                ImportEvent::BookImported(book) => pending.push(book),
                ImportEvent::Progress(progress) => {
                    if !pending.is_empty() {
                        controller.apply_imported_books(&pending).unwrap();
                        pending.clear();
                    }
                    if progress.processed == progress.total {
                        assert_eq!(progress.imported, 120);
                        assert_eq!(progress.failed, 0);
                    }
                }
                ImportEvent::Finished(report) => {
                    if !pending.is_empty() {
                        controller.apply_imported_books(&pending).unwrap();
                        pending.clear();
                    }
                    finished = Some(report);
                    break;
                }
                ImportEvent::ScanProgress(_) | ImportEvent::Started { .. } => {}
            }
        }
        let report = finished.expect("120-book batch should finish");
        assert!(report.failed.is_empty(), "unexpected failures: {:?}", report.failed);
        assert_eq!(report.imported.len(), 120);
        assert!(report
            .imported
            .iter()
            .all(|book| (1..=21).contains(&book.category_id)));
        assert_eq!(controller.catalog.books().len(), 120);
        let stats = controller.catalog.category_stats();
        assert_eq!(stats.len(), 21);
        assert_eq!(stats.iter().map(|stat| stat.total).sum::<usize>(), 120);

        let database = Database::open(&config.db_path).unwrap();
        let rows = database.load_books().unwrap();
        assert_eq!(rows.len(), 120);
        assert!(rows
            .iter()
            .all(|book| (1..=21).contains(&book.category_id)));
        assert_eq!(database.load_sync_log().unwrap().len(), 120);
        let integrity: String = database
            .connection()
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");
    }

    #[test]
    #[ignore = "manual large-batch latency/diagnostic benchmark"]
    fn benchmark_large_epub_batch_and_phase_timing() {
        let count = std::env::var("CONILIBRARY_BENCH_BOOKS")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(900);
        let dir = tempfile::tempdir().unwrap();
        let config = temp_config(&dir);
        let input = dir.path().join("inbox");
        fs::create_dir_all(&input).unwrap();
        let subjects = [
            "文学", "历史", "哲学", "数学", "物理", "计算机", "医学", "经济", "艺术", "法律",
        ];
        let mut paths = Vec::with_capacity(count);
        for index in 0..count {
            let subject = subjects[index % subjects.len()];
            let path = write_minimal_epub(
                &input.join(format!("book-{index:04}.epub")),
                &format!("批量性能测试 {subject} 第 {index:04} 册"),
                &format!("测试作者 {index}"),
                "测试出版社",
                &format!("{subject} 主题说明，用于分类与性能压测。"),
                &format!("这是第 {index} 本书的正文，主题为{subject}。{}", "正文内容。".repeat(40)),
            );
            paths.push(path);
        }

        // Phase breakdown on the first min(count, 30) books using the same
        // private helpers as the real import pipeline.
        let sample_count = count.min(30);
        let classifier = CategoryClassifier::from_embedded_rules().unwrap();
        let mut phase_config = config.clone();
        phase_config.db_path = dir.path().join("phase/library.db");
        phase_config.books_dir = dir.path().join("phase/books");
        let mut phase_db = Database::open(&phase_config.db_path).unwrap();
        let (mut hash_us, mut meta_us, mut class_us, mut store_us, mut db_us) =
            (0_u128, 0_u128, 0_u128, 0_u128, 0_u128);
        for (index, path) in paths.iter().take(sample_count).enumerate() {
            let t = Instant::now();
            let hash = hash_file_blake3(path).unwrap();
            hash_us += t.elapsed().as_micros();
            let t = Instant::now();
            let metadata = parse_metadata(path, EbookFormat::Epub, "fallback").unwrap();
            meta_us += t.elapsed().as_micros();
            let t = Instant::now();
            let classification = classifier.classify(&BookClassificationInput {
                title: metadata.title.clone(),
                author: metadata.author.clone(),
                publisher: metadata.publisher.clone(),
                description: metadata.description.clone(),
                clc_code: String::new(),
            });
            class_us += t.elapsed().as_micros();
            let t = Instant::now();
            let managed = store_book_copy(&phase_config.books_dir, path, &hash, EbookFormat::Epub)
                .unwrap();
            store_us += t.elapsed().as_micros();
            let now_ms = 1_000 + index as i64;
            let book = BookEntity {
                book_id: book_id_from_hash(&hash, 0),
                title: metadata.title.clone(),
                author: metadata.author.clone(),
                category_id: classification.category_id,
                zone: classification.zone.clone(),
                category_color_hex: classification.color_hex.clone(),
                spine_width_mm: 30,
                spine_height_mm: 210,
                progress: 0.0,
                chapter_index: 0,
                char_offset: 0,
                status: "UNREAD".to_owned(),
                is_pinned: false,
                content_hash: hash,
                source_device: phase_config.device_id.clone(),
                cover_path: None,
                imported_at: now_ms,
                updated_at: now_ms,
                is_deleted: false,
                deleted_at: None,
                sync_version: 1,
                shelf_slot: None,
            };
            let t = Instant::now();
            phase_db
                .upsert_book(&book, &phase_config.device_id, now_ms)
                .unwrap();
            db_us += t.elapsed().as_micros();
            assert!(managed.is_file());
        }
        let s = sample_count as u128;
        let sample_total_us = hash_us + meta_us + class_us + store_us + db_us;
        eprintln!(
            "[bench][phase] books={sample_count} total={:.1}ms avg={:.2}ms hash={:.2}ms meta={:.2}ms classify={:.2}ms store={:.2}ms db={:.2}ms",
            sample_total_us as f64 / 1000.0,
            sample_total_us as f64 / 1000.0 / s as f64,
            hash_us as f64 / 1000.0 / s as f64,
            meta_us as f64 / 1000.0 / s as f64,
            class_us as f64 / 1000.0 / s as f64,
            store_us as f64 / 1000.0 / s as f64,
            db_us as f64 / 1000.0 / s as f64,
        );

        let started = Instant::now();
        let report = run_import_batch(&config, &paths, &|_| {});
        let elapsed = started.elapsed();
        eprintln!(
            "[bench][batch] books={count} imported={} failed={} elapsed={:.2}s rate={:.2} books/s",
            report.imported.len(),
            report.failed.len(),
            elapsed.as_secs_f64(),
            count as f64 / elapsed.as_secs_f64().max(0.001),
        );
        assert!(report.failed.is_empty(), "unexpected failures: {:?}", report.failed);
        assert_eq!(report.imported.len(), count);
        assert!(report
            .imported
            .iter()
            .all(|book| (1..=21).contains(&book.category_id)));
        let db = Database::open(&config.db_path).unwrap();
        assert_eq!(db.load_books().unwrap().len(), count);
        assert_eq!(db.load_sync_log().unwrap().len(), count);
        let integrity: String = db
            .connection()
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");
    }

    #[test]
    fn post_import_cache_prewarm_generates_cache_and_failure_never_affects_import() {
        let dir = tempfile::tempdir().unwrap();
        let config = temp_config(&dir);
        let path = write_txt(
            &dir.path().join("inbox/warm.txt"),
            "ͨѶԭ��\n���ߣ�Claude Shannon\n��Ϣ�۵����֮��\n",
        );
        let report = run_import_batch(&config, &[path], &|_| {});
        assert!(report.failed.is_empty(), "unexpected failures: {:?}", report.failed);
        assert_eq!(report.imported.len(), 1);
        let book = &report.imported[0];
        let cache_path = vplib_reader::cache_file_path(&config.reader_cache_dir, &book.content_hash);
        assert!(!cache_path.exists(), "prewarm must run after import, not inside batch");

        prewarm_imported_books(&config, &report.imported);
        assert!(cache_path.is_file(), "post-import prewarm must generate cache");
        let cached = vplib_reader::read_cache(&cache_path, &book.content_hash).unwrap();
        assert!(!cached.payload.chapters.is_empty());

        // Unwritable cache location: warm-up fails silently, managed book copy
        // and database rows stay intact.
        let blocker = dir.path().join("cache-is-a-file");
        fs::write(&blocker, b"not a dir").unwrap();
        let mut broken = config.clone();
        broken.reader_cache_dir = blocker;
        prewarm_imported_books(&broken, &report.imported);
        assert!(book.managed_path.is_file());
        let database = Database::open(&config.db_path).unwrap();
        assert_eq!(database.load_books().unwrap().len(), 1);
        assert_eq!(fs::read_dir(&config.books_dir).unwrap().count(), 1);
    }
}
