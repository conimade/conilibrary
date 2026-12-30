//! Release performance benchmark for the 5,000-book L1 library scene.
//!
//! Run with:
//!   cargo bench -p vplib-scene --bench library_bench
//!
//! Checks required by T34 (scene part):
//! - Cold start into the L1 3D scene with 5,000 injected synthetic books
//!   must complete within 2.5 s.
//! Reader pagination benchmarks live in the `vplib-reader` crate (V2.0
//! decoupling: `vplib-scene` must not depend on `vplib-reader`).

use std::time::{Duration, Instant};

use vplib_scene::{
    L1Camera, L2ShelfDeck, LibraryTopology, ShelfLayoutConfig, SpineBook,
};

const BOOK_COUNT: usize = 5_000;
const L1_COLD_START_BUDGET: Duration = Duration::from_millis(2_500);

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
    println!("[bench] [PASS] library_bench thresholds satisfied");
}
