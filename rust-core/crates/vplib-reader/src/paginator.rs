//! Background dual-queue paginator.
//!
//! Opening a book schedules the current chapter and its immediate neighbours
//! on a high-priority worker queue (so the first screen is ready immediately),
//! while a small low-priority thread pool quietly paginates the remaining
//! chapters in the background to build the full-book page index.
//!
//! Changing font size or line height keeps the reading anchor's exact
//! `char_offset` and naturally reflows the whole chapter, so the reader
//! position does not drift across reflow.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

use crate::epub_loader::{resolve_chapter_resource, EpubBook};
use crate::layout::{
    find_page_for_offset, paginate_chapter_cancellable, LayoutConfig, PageLayout, TextMeasurer,
};
use crate::sanitizer::SemanticBlock;
use crate::txt_loader::TxtBook;

/// Number of chapters before and after the current chapter that are computed
/// on the high-priority queue.
pub const PRIORITY_RADIUS: usize = 1;

/// One chapter ready for pagination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterContent {
    pub title: String,
    pub blocks: Vec<SemanticBlock>,
    pub start_char_offset: u64,
    pub end_char_offset: u64,
    /// Intrinsic image sizes keyed by the raw `src` used in `SemanticBlock::Image`.
    pub image_sizes: HashMap<String, [u32; 2]>,
}

impl ChapterContent {
    pub fn from_blocks(title: impl Into<String>, blocks: Vec<SemanticBlock>) -> Self {
        let start = blocks.first().map(|block| block.char_offset()).unwrap_or(0);
        let end = blocks
            .last()
            .map(|block| block.char_offset() + block.char_len() + 1)
            .unwrap_or(start + 1);
        Self {
            title: title.into(),
            blocks,
            start_char_offset: start,
            end_char_offset: end,
            image_sizes: HashMap::new(),
        }
    }
}

/// Book content consumable by the paginator.
#[derive(Debug, Clone, Default)]
pub struct PaginatorBook {
    pub chapters: Vec<ChapterContent>,
}

impl PaginatorBook {
    pub fn new(chapters: Vec<ChapterContent>) -> Self {
        Self { chapters }
    }

    pub fn from_epub(book: &EpubBook) -> Self {
        let chapters = book
            .chapters
            .iter()
            .map(|chapter| {
                let mut image_sizes = HashMap::new();
                for block in &chapter.blocks {
                    if let SemanticBlock::Image { src, .. } = block {
                        let archive_path = resolve_chapter_resource(&chapter.href, src);
                        if let Some(dimensions) = book.image_sizes.get(&archive_path) {
                            image_sizes.insert(src.clone(), *dimensions);
                        }
                    }
                }
                ChapterContent {
                    title: chapter.title.clone(),
                    blocks: chapter.blocks.clone(),
                    start_char_offset: chapter.start_char_offset,
                    end_char_offset: chapter.end_char_offset,
                    image_sizes,
                }
            })
            .collect();
        Self { chapters }
    }

    pub fn from_txt(book: &TxtBook) -> Self {
        let chapters = book
            .chapters
            .iter()
            .map(|chapter| ChapterContent {
                title: chapter.title.clone(),
                blocks: chapter.blocks.clone(),
                start_char_offset: chapter.start_char_offset,
                end_char_offset: chapter.end_char_offset,
                image_sizes: HashMap::new(),
            })
            .collect();
        Self { chapters }
    }

    pub fn chapter_count(&self) -> usize {
        self.chapters.len()
    }
}

/// Stable reading position across layout changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadingAnchor {
    pub chapter_index: usize,
    pub char_offset: u64,
}

impl ReadingAnchor {
    pub fn new(chapter_index: usize, char_offset: u64) -> Self {
        Self {
            chapter_index,
            char_offset,
        }
    }
}

/// Result of reflowing around an anchor (e.g. after font-size change).
#[derive(Debug, Clone, PartialEq)]
pub struct AnchorRelocation {
    pub anchor: ReadingAnchor,
    pub page_index: usize,
    pub page: PageLayout,
    pub chapter_page_count: usize,
}

/// Whole-book pagination summary once low-priority workers finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookPaginationSummary {
    pub total_pages: usize,
    pub chapter_pages: Vec<usize>,
    pub current_anchor: ReadingAnchor,
    pub current_page_index: Option<usize>,
}

#[derive(Debug, Clone)]
struct Job {
    generation: u64,
    chapter_index: usize,
    config: LayoutConfig,
    anchor_offset: Option<u64>,
}

struct SchedulerState {
    generation: u64,
    config: LayoutConfig,
    anchor: ReadingAnchor,
    priority_chapters: Vec<usize>,
    ready: BTreeMap<usize, Arc<Vec<PageLayout>>>,
    high_queue: VecDeque<Job>,
    low_queue: VecDeque<Job>,
}

struct Shared {
    book: Arc<PaginatorBook>,
    measurer: TextMeasurer,
    state: Mutex<SchedulerState>,
    condvar: Condvar,
    generation: AtomicU64,
    shutdown: AtomicBool,
}

impl Shared {
    fn is_cancelled(&self, generation: u64) -> bool {
        self.shutdown.load(Ordering::Acquire)
            || self.generation.load(Ordering::Acquire) != generation
    }
}

/// Dual-queue background paginator.
pub struct Paginator {
    shared: Arc<Shared>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}

impl Paginator {
    /// Open a book and synchronously wait until the current chapter plus its
    /// neighbours are paginated; the remaining chapters continue in background.
    pub fn open(book: Arc<PaginatorBook>, config: LayoutConfig, anchor: ReadingAnchor) -> Self {
        Self::open_with_measurer(book, config, anchor, TextMeasurer::shared())
    }

    pub fn open_with_measurer(
        book: Arc<PaginatorBook>,
        config: LayoutConfig,
        anchor: ReadingAnchor,
        measurer: TextMeasurer,
    ) -> Self {
        let anchor = sanitize_anchor(&book, anchor);
        let shared = Arc::new(Shared {
            book,
            measurer,
            state: Mutex::new(SchedulerState {
                generation: 0,
                config: config.clone(),
                anchor,
                priority_chapters: Vec::new(),
                ready: BTreeMap::new(),
                high_queue: VecDeque::new(),
                low_queue: VecDeque::new(),
            }),
            condvar: Condvar::new(),
            generation: AtomicU64::new(0),
            shutdown: AtomicBool::new(false),
        });

        let mut workers = Vec::new();
        let high_shared = shared.clone();
        let high_handle = thread::Builder::new()
            .name("vplib-pager-high".to_string())
            .spawn(move || high_worker(high_shared))
            .expect("failed to spawn high-priority paginator worker");
        workers.push(high_handle);

        let generation = schedule_generation(&shared, config, anchor, false);

        // Spawn the background pool while the high-priority worker paginates
        // the current chapter and its neighbours, so thread startup overlaps
        // with the first-screen work.
        let low_count = low_worker_count();
        for index in 0..low_count {
            let low_shared = shared.clone();
            if let Ok(handle) = thread::Builder::new()
                .name(format!("vplib-pager-low-{index}"))
                .spawn(move || low_worker(low_shared))
            {
                workers.push(handle);
            }
        }
        wait_priority_ready(&shared, generation);
        enqueue_low_jobs(&shared, generation);

        let paginator = Self {
            shared,
            workers: Mutex::new(workers),
        };
        paginator.normalize_current_anchor();
        paginator
    }

    /// Current anchored reading position.
    pub fn current_anchor(&self) -> ReadingAnchor {
        lock_state(&self.shared).anchor
    }

    /// Current page layout (cloned snapshot).
    pub fn current_page(&self) -> Option<PageLayout> {
        let state = lock_state(&self.shared);
        let anchor = state.anchor;
        let pages = state.ready.get(&anchor.chapter_index)?.clone();
        drop(state);
        let index = find_page_for_offset(&pages, anchor.char_offset)?;
        Some(pages[index].clone())
    }

    pub fn current_page_index(&self) -> Option<usize> {
        let state = lock_state(&self.shared);
        let anchor = state.anchor;
        let pages = state.ready.get(&anchor.chapter_index)?;
        find_page_for_offset(pages, anchor.char_offset)
    }

    /// Paginated pages for a chapter if already computed.
    pub fn pages_for_chapter(&self, chapter_index: usize) -> Option<Arc<Vec<PageLayout>>> {
        lock_state(&self.shared)
            .ready
            .get(&chapter_index)
            .cloned()
    }

    pub fn is_chapter_ready(&self, chapter_index: usize) -> bool {
        lock_state(&self.shared).ready.contains_key(&chapter_index)
    }

    pub fn ready_chapter_count(&self) -> usize {
        lock_state(&self.shared).ready.len()
    }

    pub fn is_low_priority_complete(&self) -> bool {
        let state = lock_state(&self.shared);
        state.ready.len() >= self.shared.book.chapters.len()
    }

    /// Wait until a specific chapter has been paginated.
    pub fn wait_for_chapter(&self, chapter_index: usize) -> Option<Arc<Vec<PageLayout>>> {
        if chapter_index >= self.shared.book.chapters.len() {
            return None;
        }
        let mut state = lock_state(&self.shared);
        loop {
            if let Some(pages) = state.ready.get(&chapter_index) {
                return Some(pages.clone());
            }
            if self.shared.shutdown.load(Ordering::Acquire) {
                return None;
            }
            state = wait_unpoisoned(&self.shared.condvar, state);
        }
    }

    /// Wait for the background low-priority pool to finish the whole book.
    pub fn wait_for_all(&self) -> BookPaginationSummary {
        let chapter_count = self.shared.book.chapters.len();
        let mut state = lock_state(&self.shared);
        loop {
            if state.ready.len() >= chapter_count || self.shared.shutdown.load(Ordering::Acquire) {
                break;
            }
            state = wait_unpoisoned(&self.shared.condvar, state);
        }
        let mut chapter_pages = Vec::with_capacity(chapter_count);
        let mut total_pages = 0usize;
        for chapter_index in 0..chapter_count {
            let count = state
                .ready
                .get(&chapter_index)
                .map(|pages| pages.len())
                .unwrap_or(0);
            chapter_pages.push(count);
            total_pages += count;
        }
        let anchor = state.anchor;
        let current_page_index = state
            .ready
            .get(&anchor.chapter_index)
            .and_then(|pages| find_page_for_offset(pages, anchor.char_offset));
        BookPaginationSummary {
            total_pages,
            chapter_pages,
            current_anchor: anchor,
            current_page_index,
        }
    }

    /// Total page count if background pagination has finished every chapter.
    pub fn total_pages(&self) -> Option<usize> {
        let state = lock_state(&self.shared);
        if state.ready.len() < self.shared.book.chapters.len() {
            return None;
        }
        Some(state.ready.values().map(|pages| pages.len()).sum())
    }

    /// Move the reading anchor (snaps to the existing page start if ready).
    pub fn set_reading_anchor(&self, anchor: ReadingAnchor) {
        let anchor = sanitize_anchor(&self.shared.book, anchor);
        let mut state = lock_state(&self.shared);
        state.anchor = anchor;
        if let Some(pages) = state.ready.get(&anchor.chapter_index) {
            if let Some(index) = find_page_for_offset(pages, anchor.char_offset) {
                state.anchor.char_offset = pages[index].char_offset_start;
            }
        }
    }

    /// Jump to an already-computed page and anchor at its first character.
    pub fn go_to_page(&self, chapter_index: usize, page_index: usize) -> Option<PageLayout> {
        let pages = self.wait_for_chapter(chapter_index)?;
        let page = pages.get(page_index)?.clone();
        let mut state = lock_state(&self.shared);
        state.anchor = ReadingAnchor {
            chapter_index,
            char_offset: page.char_offset_start,
        };
        Some(page)
    }

    /// Reflow with new typography settings while preserving the exact current
    /// reading anchor; returns the page that now contains that anchor.
    pub fn change_layout(&self, config: LayoutConfig) -> Option<AnchorRelocation> {
        let anchor = self.current_anchor();
        let generation = schedule_generation(&self.shared, config, anchor, false);
        wait_priority_ready(&self.shared, generation);
        enqueue_low_jobs(&self.shared, generation);

        let (stored_anchor, pages) = {
            let state = lock_state(&self.shared);
            if state.generation != generation {
                return None;
            }
            let anchor = state.anchor;
            let pages = state.ready.get(&anchor.chapter_index)?.clone();
            (anchor, pages)
        };
        let page_index = find_page_for_offset(&pages, stored_anchor.char_offset)?;
        let page = pages[page_index].clone();
        Some(AnchorRelocation {
            anchor: stored_anchor,
            page_index,
            page,
            chapter_page_count: pages.len(),
        })
    }

    fn normalize_current_anchor(&self) {
        let (anchor, pages) = {
            let state = lock_state(&self.shared);
            let anchor = state.anchor;
            let pages = state.ready.get(&anchor.chapter_index).cloned();
            (anchor, pages)
        };
        let Some(pages) = pages else {
            return;
        };
        if let Some(index) = find_page_for_offset(&pages, anchor.char_offset) {
            let page_start = pages[index].char_offset_start;
            if page_start != anchor.char_offset {
                let mut state = lock_state(&self.shared);
                if state.anchor == anchor {
                    state.anchor.char_offset = page_start;
                }
            }
        }
    }
}

impl Drop for Paginator {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Release);
        self.shared.generation.fetch_add(1, Ordering::AcqRel);
        {
            let _state = lock_state(&self.shared);
        }
        self.shared.condvar.notify_all();
        let handles = self
            .workers
            .lock()
            .map(|mut guard| std::mem::take(&mut *guard))
            .unwrap_or_default();
        for handle in handles {
            let _ = handle.join();
        }
    }
}

fn sanitize_anchor(book: &PaginatorBook, anchor: ReadingAnchor) -> ReadingAnchor {
    if book.chapters.is_empty() {
        return ReadingAnchor::new(0, 0);
    }
    let chapter_index = anchor.chapter_index.min(book.chapters.len() - 1);
    ReadingAnchor::new(chapter_index, anchor.char_offset)
}

fn low_worker_count() -> usize {
    thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(2)
        .clamp(1, 2)
}

fn lock_state(shared: &Shared) -> std::sync::MutexGuard<'_, SchedulerState> {
    shared
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn wait_unpoisoned<'a>(
    condvar: &Condvar,
    guard: std::sync::MutexGuard<'a, SchedulerState>,
) -> std::sync::MutexGuard<'a, SchedulerState> {
    condvar
        .wait(guard)
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn schedule_generation(
    shared: &Shared,
    config: LayoutConfig,
    anchor: ReadingAnchor,
    start_low: bool,
) -> u64 {
    let mut state = lock_state(shared);
    let generation = state.generation + 1;
    state.generation = generation;
    shared.generation.store(generation, Ordering::Release);
    state.config = config.clone();
    state.anchor = anchor;
    state.ready.clear();
    state.high_queue.clear();
    state.low_queue.clear();

    let chapter_count = shared.book.chapters.len();
    let current = if chapter_count == 0 {
        0
    } else {
        anchor.chapter_index.min(chapter_count - 1)
    };
    let mut priority = Vec::new();
    if chapter_count > 0 {
        let start = current.saturating_sub(PRIORITY_RADIUS);
        let end = (current + PRIORITY_RADIUS).min(chapter_count - 1);
        for chapter_index in start..=end {
            priority.push(chapter_index);
        }
    }
    state.priority_chapters = priority;

    if chapter_count > 0 {
        // High queue: current chapter first, then prev / next neighbours.
        let mut ordered = vec![current];
        if current > 0 {
            ordered.push(current - 1);
        }
        if current + 1 < chapter_count {
            ordered.push(current + 1);
        }
        for chapter_index in ordered {
            state.high_queue.push_back(Job {
                generation,
                chapter_index,
                config: config.clone(),
                anchor_offset: None,
            });
        }
    }

    if start_low {
        let priority = state.priority_chapters.clone();
        for chapter_index in 0..chapter_count {
            if priority.contains(&chapter_index) {
                continue;
            }
            state.low_queue.push_back(Job {
                generation,
                chapter_index,
                config: config.clone(),
                anchor_offset: None,
            });
        }
    }

    shared.condvar.notify_all();
    generation
}

fn enqueue_low_jobs(shared: &Shared, generation: u64) {
    let mut state = lock_state(shared);
    if state.generation != generation || shared.shutdown.load(Ordering::Acquire) {
        return;
    }
    let chapter_count = shared.book.chapters.len();
    let config = state.config.clone();
    let priority = state.priority_chapters.clone();
    state.low_queue.clear();
    for chapter_index in 0..chapter_count {
        if priority.contains(&chapter_index) {
            continue;
        }
        state.low_queue.push_back(Job {
            generation,
            chapter_index,
            config: config.clone(),
            anchor_offset: None,
        });
    }
    shared.condvar.notify_all();
}

fn wait_priority_ready(shared: &Shared, generation: u64) {
    let mut state = lock_state(shared);
    loop {
        if shared.shutdown.load(Ordering::Acquire) || state.generation != generation {
            return;
        }
        let ready = state
            .priority_chapters
            .iter()
            .all(|chapter_index| state.ready.contains_key(chapter_index));
        if ready {
            return;
        }
        state = wait_unpoisoned(&shared.condvar, state);
    }
}

fn compute_job(shared: &Shared, job: &Job) -> Option<Vec<PageLayout>> {
    let chapter = shared.book.chapters.get(job.chapter_index)?;
    let generation = job.generation;
    let mut config = job.config.clone();
    for (src, dimensions) in &chapter.image_sizes {
        config.image_sizes.insert(src.clone(), *dimensions);
    }
    paginate_chapter_cancellable(
        job.chapter_index,
        &chapter.blocks,
        &config,
        &shared.measurer,
        job.anchor_offset,
        &|| shared.is_cancelled(generation),
    )
}

fn high_worker(shared: Arc<Shared>) {
    loop {
        let job = {
            let mut state = lock_state(&shared);
            loop {
                if shared.shutdown.load(Ordering::Acquire) {
                    return;
                }
                if let Some(job) = state.high_queue.pop_front() {
                    if job.generation == state.generation {
                        break job;
                    }
                    continue;
                }
                state = wait_unpoisoned(&shared.condvar, state);
            }
        };
        if let Some(pages) = compute_job(&shared, &job) {
            let mut state = lock_state(&shared);
            if state.generation == job.generation {
                state
                    .ready
                    .insert(job.chapter_index, Arc::new(pages));
                shared.condvar.notify_all();
            }
        }
    }
}

fn low_worker(shared: Arc<Shared>) {
    loop {
        let job = {
            let mut state = lock_state(&shared);
            loop {
                if shared.shutdown.load(Ordering::Acquire) {
                    return;
                }
                if let Some(job) = state.low_queue.pop_front() {
                    if job.generation == state.generation {
                        break job;
                    }
                    continue;
                }
                state = wait_unpoisoned(&shared.condvar, state);
            }
        };
        if let Some(pages) = compute_job(&shared, &job) {
            let mut state = lock_state(&shared);
            if state.generation == job.generation
                && !state.ready.contains_key(&job.chapter_index)
            {
                state
                    .ready
                    .insert(job.chapter_index, Arc::new(pages));
                shared.condvar.notify_all();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sanitizer::{SemanticBlock, TextSpan, TextStyle};
    use std::time::{Duration, Instant};

    fn sample_paragraph(text: &str, offset: u64) -> SemanticBlock {
        SemanticBlock::Paragraph {
            spans: vec![TextSpan {
                text: text.to_string(),
                style: TextStyle::default(),
                char_offset: offset,
            }],
            char_offset: offset,
            char_len: text.chars().count() as u64,
        }
    }

    fn sample_book(chapter_count: usize, paragraphs_per_chapter: usize) -> PaginatorBook {
        let base = "春风又绿江南岸，明月何时照我还。小桥流水人家，古道西风瘦马。\
夕阳西下，断肠人在天涯。读书破万卷，下笔如有神。\
会当凌绝顶，一览众山小。海内存知己，天涯若比邻。";
        let mut offset = 0u64;
        let mut chapters = Vec::with_capacity(chapter_count);
        for chapter_index in 0..chapter_count {
            let mut blocks = Vec::new();
            for paragraph_index in 0..paragraphs_per_chapter {
                let text = format!("第{chapter_index}章第{paragraph_index}段：{base}");
                let len = text.chars().count() as u64;
                blocks.push(sample_paragraph(&text, offset));
                offset += len + 1;
            }
            chapters.push(ChapterContent::from_blocks(
                format!("第{}章", chapter_index + 1),
                blocks,
            ));
        }
        PaginatorBook::new(chapters)
    }

    #[test]
    fn open_paginates_priority_chapters_before_background_pool() {
        let book = Arc::new(sample_book(24, 3));
        let config = LayoutConfig::new(240.0, 320.0, 18.0);
        let anchor_chapter = 10;
        let anchor = ReadingAnchor::new(
            anchor_chapter,
            book.chapters[anchor_chapter].start_char_offset,
        );
        let paginator = Paginator::open(book.clone(), config, anchor);

        assert!(paginator.is_chapter_ready(anchor_chapter - 1));
        assert!(paginator.is_chapter_ready(anchor_chapter));
        assert!(paginator.is_chapter_ready(anchor_chapter + 1));
        let current = paginator.current_page().expect("current page available");
        assert_eq!(current.chapter_index, anchor_chapter);
        assert_eq!(current.char_offset_start, anchor.char_offset);

        let summary = paginator.wait_for_all();
        assert_eq!(summary.chapter_pages.len(), 24);
        assert!(summary.total_pages >= 24);
        let summed: usize = summary.chapter_pages.iter().sum();
        assert_eq!(summary.total_pages, summed);
        assert_eq!(paginator.total_pages(), Some(summary.total_pages));
        assert!(paginator.is_low_priority_complete());
        assert_eq!(summary.current_anchor, anchor);
    }

    #[test]
    fn repeated_font_size_changes_keep_original_anchor_without_drift() {
        let book = Arc::new(sample_book(8, 5));
        let config = LayoutConfig::new(220.0, 260.0, 18.0);
        let anchor_chapter = 3;
        let anchor = ReadingAnchor::new(
            anchor_chapter,
            book.chapters[anchor_chapter].start_char_offset,
        );
        let paginator = Paginator::open(book.clone(), config, anchor);
        let pages = paginator
            .wait_for_chapter(anchor_chapter)
            .expect("chapter paginated");
        assert!(pages.len() >= 2, "fixture should produce multiple pages");

        // Move to the second page and anchor exactly at its first char.
        let second_page = paginator
            .go_to_page(anchor_chapter, 1)
            .expect("second page exists");
        let stable_offset = second_page.char_offset_start;
        let original_page_index = 1usize;
        assert_ne!(stable_offset, anchor.char_offset);
        assert_eq!(paginator.current_anchor().char_offset, stable_offset);

        for font_size in [24.0, 28.0, 14.0, 18.0] {
            let new_config = LayoutConfig::new(220.0, 260.0, font_size);
            let relocation = paginator
                .change_layout(new_config)
                .expect("layout change keeps anchor");
            assert_eq!(
                relocation.anchor.char_offset, stable_offset,
                "font_size={font_size} must keep the original anchor offset"
            );
            assert_eq!(relocation.anchor.chapter_index, anchor_chapter);
            assert!(
                relocation.page.contains_offset(stable_offset),
                "font_size={font_size} must locate the page containing the anchor"
            );
            let current_pages = paginator
                .wait_for_chapter(anchor_chapter)
                .expect("chapter paginated");
            assert_eq!(
                relocation.page_index,
                find_page_for_offset(&current_pages, stable_offset).unwrap()
            );
            assert_eq!(paginator.current_anchor().char_offset, stable_offset);
            let current = paginator.current_page().expect("current page available");
            assert!(current.contains_offset(stable_offset));
        }

        // Restoring the original font size returns to the original page.
        assert_eq!(
            paginator
                .current_page_index()
                .expect("current page index"),
            original_page_index
        );
    }

    #[test]
    fn ten_megabyte_novel_first_screen_paginates_under_50ms() {
        // Build a >10 MiB UTF-8 Chinese novel fixture.
        let sentence = "春眠不觉晓，处处闻啼鸟。夜来风雨声，花落知多少。\
黄河远上白云间，一片孤城万仞山。羌笛何须怨杨柳，春风不度玉门关。\
白日依山尽，黄河入海流。欲穷千里目，更上一层楼。\
床前明月光，疑是地上霜。举头望明月，低头思故乡。";
        let base = sentence.repeat(12);
        let base_len = base.chars().count() as u64;
        let base_bytes = base.len();
        let target_bytes: usize = 10 * 1024 * 1024;
        let paragraph_count = target_bytes.div_ceil(base_bytes);
        let paragraphs_per_chapter = 2;
        let chapter_count = paragraph_count.div_ceil(paragraphs_per_chapter);

        let mut offset = 0u64;
        let mut chapters = Vec::with_capacity(chapter_count);
        for chapter_index in 0..chapter_count {
            let mut blocks = Vec::with_capacity(paragraphs_per_chapter);
            for _ in 0..paragraphs_per_chapter {
                blocks.push(sample_paragraph(&base, offset));
                offset += base_len + 1;
            }
            chapters.push(ChapterContent::from_blocks(
                format!("第{}章", chapter_index + 1),
                blocks,
            ));
        }
        let book = Arc::new(PaginatorBook::new(chapters));
        let total_bytes: usize = book
            .chapters
            .iter()
            .flat_map(|chapter| chapter.blocks.iter())
            .map(|block| block.spans().iter().map(|span| span.text.len()).sum::<usize>())
            .sum();
        assert!(total_bytes >= target_bytes);

        // Warm the shared font/width catalog once before measuring first screen.
        let measurer = TextMeasurer::shared();
        let anchor_chapter = book.chapter_count() / 2;
        let config = LayoutConfig::new(320.0, 560.0, 18.0);
        let anchor = ReadingAnchor::new(
            anchor_chapter,
            book.chapters[anchor_chapter].start_char_offset,
        );
        let _ = measurer.width('中', TextStyle::default(), config.font_size);
        let _ = measurer.width('A', TextStyle::default(), config.font_size);

        let started = Instant::now();
        let paginator = Paginator::open_with_measurer(
            book.clone(),
            config.clone(),
            anchor,
            measurer,
        );
        let elapsed = started.elapsed();

        assert!(
            paginator.current_page().is_some(),
            "first screen must be ready after open"
        );
        assert!(
            elapsed < Duration::from_millis(50),
            "first-screen pagination of 10MB novel took {elapsed:?} (limit 50ms)"
        );
    }

    #[test]
    fn paginator_book_adapts_loaded_txt() {
        let txt_book = crate::txt_loader::load_txt(
            "第一章 开始\n这是第一章正文，包含 English words 与中文标点！\n\
第二章 继续\n这是第二章正文，用来验证分页。".as_bytes(),
        );
        let book = Arc::new(PaginatorBook::from_txt(&txt_book));
        assert_eq!(book.chapter_count(), 2);
        let anchor = ReadingAnchor::new(0, txt_book.chapters[0].start_char_offset);
        let paginator = Paginator::open(book, LayoutConfig::new(240.0, 360.0, 18.0), anchor);
        let summary = paginator.wait_for_all();
        assert_eq!(summary.chapter_pages.len(), 2);
        assert!(summary.total_pages >= 2);
    }

    #[test]
    fn paginator_injects_chapter_image_sizes_into_layout() {
        let mut chapter = ChapterContent::from_blocks(
            "图",
            vec![SemanticBlock::Image {
                src: "images/cover.png".to_string(),
                // HTML attributes would give a 1:1 box; the header size (2:1)
                // must win after paginator injection.
                width: Some(10),
                height: Some(10),
                char_offset: 0,
                char_len: 0,
            }],
        );
        chapter
            .image_sizes
            .insert("images/cover.png".to_string(), [400, 200]);
        let book = Arc::new(PaginatorBook::new(vec![chapter]));
        let config = LayoutConfig::new(320.0, 560.0, 18.0);
        let paginator = Paginator::open(book, config, ReadingAnchor::new(0, 0));
        let page = paginator
            .current_page()
            .expect("image page must be ready after open");
        let image_line = page
            .lines
            .iter()
            .find(|line| {
                matches!(
                    line.kind,
                    crate::layout::LayoutLineKind::Image { .. }
                )
            })
            .expect("page must contain the image line");
        let ratio = image_line.width / image_line.height;
        assert!(
            (ratio - 2.0).abs() < 0.05,
            "image box must keep the header aspect ratio, got {ratio}"
        );
        let _ = paginator.wait_for_all();
    }
}
