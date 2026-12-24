//! Release performance benchmark for the 5,000-book library and a 10 MB novel.
//!
//! Run with:
//!   cargo bench -p vplib-scene --bench library_bench
//!
//! Checks required by T34:
//! - Cold start into the L1 3D scene with 5,000 injected synthetic books
//!   must complete within 2.5 s.
//! - Opening a >10 MiB Chinese novel and paginating its first screen must
//!   complete within 150 ms.

use std::sync::Arc;
use std::time::{Duration, Instant};

use vplib_reader::{
    ChapterContent, LayoutConfig, Paginator, PaginatorBook, ReadingAnchor, SemanticBlock,
    TextMeasurer, TextSpan, TextStyle,
};
use vplib_scene::{
    L1Camera, L2ShelfDeck, LibraryTopology, ShelfLayoutConfig, SpineBook,
};

const BOOK_COUNT: usize = 5_000;
const NOVEL_TARGET_BYTES: usize = 10 * 1024 * 1024;
const L1_COLD_START_BUDGET: Duration = Duration::from_millis(2_500);
const READER_FIRST_PAGE_BUDGET: Duration = Duration::from_millis(150);

#[derive(Debug, Clone)]
struct SyntheticBook {
    book_id: u64,
    title: String,
    author: String,
    category_id: u32,
    width_mm: f32,
    height_mm: f32,
}

fn generate_books(count: usize) -> Vec<SyntheticBook> {
    (0..count)
        .map(|index| {
            let width_mm = 18.0 + ((index * 7) % 38) as f32;
            let height_mm = 188.0 + ((index % 5) as f32) * 9.0;
            SyntheticBook {
                book_id: index as u64 + 1,
                title: format!("虚拟图书馆模拟书籍 第{}册", index + 1),
                author: format!("测试作者{}", index % 97),
                category_id: (index % 21) as u32 + 1,
                width_mm,
                height_mm,
            }
        })
        .collect()
}

fn group_books_by_shelf(
    topology: &LibraryTopology,
    books: &[SyntheticBook],
) -> Vec<(u64, Vec<SpineBook>)> {
    let shelf_ids: Vec<u64> = topology
        .shelf_groups
        .iter()
        .map(|group| group.id)
        .collect();
    assert!(!shelf_ids.is_empty(), "L1 topology must expose shelves");
    let mut shelves: Vec<(u64, Vec<SpineBook>)> = shelf_ids
        .iter()
        .map(|&shelf_id| {
            (
                shelf_id,
                Vec::with_capacity(books.len().div_ceil(shelf_ids.len())),
            )
        })
        .collect();
    for (index, book) in books.iter().enumerate() {
        let slot = index % shelves.len();
        shelves[slot].1.push(SpineBook::new(
            book.book_id,
            book.width_mm,
            book.height_mm,
        ));
    }
    shelves
}

fn build_l1_scene(books: &[SyntheticBook]) -> (Duration, usize, usize) {
    let started = Instant::now();
    let topology = LibraryTopology::generate_l1();
    let shelves = group_books_by_shelf(&topology, books);
    let deck = L2ShelfDeck::with_shelves(&topology, shelves, ShelfLayoutConfig::default())
        .expect("5,000 dummy books must fit across the 21 L1 shelves");
    let mut camera = L1Camera::new(topology.bounds);
    camera.fit_overview(&topology.bounds, 1080.0 / 2400.0);
    let view_projection = camera.view_projection(1080.0 / 2400.0);
    // Touch the first-frame projection path for every loaded shelf layout.
    let mut projected_books = 0usize;
    for group in &topology.shelf_groups {
        let Some(layout) = deck.shelf_layout(group.id) else {
            continue;
        };
        let _ = layout.pick_span_at(layout.geometry.frame_width_px * 0.5, 10.0);
        projected_books += layout.total_books();
    }
    assert!(view_projection.is_finite());
    let elapsed = started.elapsed();
    (elapsed, projected_books, deck.config().columns)
}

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

fn build_ten_megabyte_novel() -> PaginatorBook {
    let sentence = "春眠不觉晓，处处闻啼鸟。夜来风雨声，花落知多少。\
黄河远上白云间，一片孤城万仞山。羌笛何须怨杨柳，春风不度玉门关。\
白日依山尽，黄河入海流。欲穷千里目，更上一层楼。\
床前明月光，疑是地上霜。举头望明月，低头思故乡。";
    let base = sentence.repeat(12);
    let base_len = base.chars().count() as u64;
    let base_bytes = base.len();
    let paragraph_count = NOVEL_TARGET_BYTES.div_ceil(base_bytes);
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
    PaginatorBook::new(chapters)
}

fn novel_byte_len(book: &PaginatorBook) -> usize {
    book.chapters
        .iter()
        .flat_map(|chapter| chapter.blocks.iter())
        .map(|block| {
            block
                .spans()
                .iter()
                .map(|span| span.text.len())
                .sum::<usize>()
        })
        .sum()
}

fn measure_reader_first_page(book: PaginatorBook) -> (Duration, usize, usize) {
    let total_bytes = novel_byte_len(&book);
    assert!(
        total_bytes >= NOVEL_TARGET_BYTES,
        "novel fixture must be at least 10 MiB, got {total_bytes} bytes"
    );
    let measurer = TextMeasurer::shared();
    let config = LayoutConfig::new(320.0, 560.0, 18.0);
    let anchor_chapter = book.chapter_count() / 2;
    let anchor = ReadingAnchor::new(
        anchor_chapter,
        book.chapters[anchor_chapter].start_char_offset,
    );
    // Warm the shared CJK/Latin width catalog before timing (mirrors opening
    // the reader after the app's font service is already initialized).
    let _ = measurer.width('中', TextStyle::default(), config.font_size);
    let _ = measurer.width('A', TextStyle::default(), config.font_size);

    let started = Instant::now();
    let paginator = Paginator::open_with_measurer(Arc::new(book), config, anchor, measurer);
    let elapsed = started.elapsed();
    let page = paginator.current_page();
    let lines = page.as_ref().map(|page| page.lines.len()).unwrap_or(0);
    assert!(
        page.is_some(),
        "first reader page must be ready after opening the novel"
    );
    (elapsed, total_bytes, lines)
}

fn main() {
    let fixture_started = Instant::now();
    let books = generate_books(BOOK_COUNT);
    println!(
        "[bench] fixture: books={} first={} author={} category={} generated_ms={:.2}",
        books.len(),
        books[0].title,
        books[0].author,
        books[0].category_id,
        fixture_started.elapsed().as_secs_f64() * 1000.0
    );

    let (cold_start, loaded_books, columns) = build_l1_scene(&books);
    let cold_start_ms = cold_start.as_secs_f64() * 1000.0;
    println!("[bench] metric: l1_cold_start_ms={cold_start_ms:.2}");
    if loaded_books != BOOK_COUNT {
        eprintln!(
            "[bench] [FAIL] expected {BOOK_COUNT} books in L1 shelf layouts, got {loaded_books}"
        );
        std::process::exit(1);
    }
    if cold_start > L1_COLD_START_BUDGET {
        eprintln!(
            "[bench] [FAIL] L1 cold start {cold_start_ms:.2} ms exceeds {} ms",
            L1_COLD_START_BUDGET.as_millis()
        );
        std::process::exit(1);
    }
    println!(
        "[bench] [PASS] L1 cold start with {loaded_books} books: {cold_start_ms:.2} ms <= {} ms (columns={columns})",
        L1_COLD_START_BUDGET.as_millis()
    );

    let novel = build_ten_megabyte_novel();
    let fixture_reader_ms = fixture_started.elapsed().as_secs_f64() * 1000.0;
    println!(
        "[bench] fixture: novel_chapters={} fixture_elapsed_ms={fixture_reader_ms:.2}",
        novel.chapter_count()
    );
    let (reader_first_page, novel_bytes, lines) = measure_reader_first_page(novel);
    let reader_ms = reader_first_page.as_secs_f64() * 1000.0;
    println!("[bench] metric: reader_first_page_ms={reader_ms:.2}");
    println!("[bench] metric: novel_bytes={novel_bytes}");
    if reader_first_page > READER_FIRST_PAGE_BUDGET {
        eprintln!(
            "[bench] [FAIL] 10 MB novel first page {reader_ms:.2} ms exceeds {} ms",
            READER_FIRST_PAGE_BUDGET.as_millis()
        );
        std::process::exit(1);
    }
    println!(
        "[bench] [PASS] 10 MB novel first page ({novel_bytes} bytes, {lines} lines): {reader_ms:.2} ms <= {} ms",
        READER_FIRST_PAGE_BUDGET.as_millis()
    );
    println!("[bench] [PASS] library_bench thresholds satisfied");
}
