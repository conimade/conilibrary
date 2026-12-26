//! Golden regression tests for technical EPUB/TXT books.
//!
//! Fixtures live in `tests/fixtures/`:
//! - `tech_code.epub`: indented Go code with tabs, inline code, lists, table,
//!   packaged `OEBPS/styles.css` with a light `#f5f5f5` code background.
//! - `tech_long_line.epub`: one very long code line without spaces.
//! - `tech_sample.txt`: mixed Chinese/English prose for pagination smoke tests.

use vplib_reader::{
    build_page_plan, load_epub, load_txt, paginate_chapter, FontKind, LayoutConfig,
    LayoutLineKind, PageContent, ReaderTheme, RgbaColor, SemanticBlock, TextMeasurer,
};

const TECH_CODE_EPUB: &[u8] = include_bytes!("fixtures/tech_code.epub");
const TECH_LONG_LINE_EPUB: &[u8] = include_bytes!("fixtures/tech_long_line.epub");
const TECH_SAMPLE_TXT: &[u8] = include_bytes!("fixtures/tech_sample.txt");

fn text_of(spans: &[vplib_reader::TextSpan]) -> String {
    spans.iter().map(|span| span.text.as_str()).collect()
}

#[test]
fn tech_code_epub_keeps_code_style_inline_capsule_and_lists() {
    let book = load_epub(TECH_CODE_EPUB).expect("fixture EPUB must load");
    assert_eq!(book.chapters.len(), 1);
    let blocks = &book.chapters[0].blocks;

    // 1. Uncolored fenced Go code gets lightweight syntax colours and keeps
    //    tab indentation expanded to 4 spaces.
    let (code_text, code_spans, language) = blocks
        .iter()
        .find_map(|block| match block {
            SemanticBlock::CodeBlock {
                text,
                spans,
                language,
                ..
            } => Some((text.as_str(), spans, language.clone())),
            _ => None,
        })
        .expect("code block must exist");
    assert_eq!(language.as_deref(), Some("go"));
    assert!(
        code_text.contains("    fmt.Println(\"hello\") // print greeting"),
        "tab must be expanded: {code_text:?}"
    );
    let joined = text_of(code_spans);
    assert_eq!(joined, code_text);
    let mut colors: Vec<[u8; 4]> = code_spans
        .iter()
        .filter_map(|span| span.style.text_color.map(|color| color.0))
        .collect();
    colors.sort_unstable();
    colors.dedup();
    assert!(colors.len() >= 3, "expected keyword/string/comment colors: {colors:?}");

    // 2. Inline code span, list items and table rows all survive sanitizing.
    assert!(blocks.iter().any(|block| match block {
        SemanticBlock::Paragraph { spans, .. } => spans
            .iter()
            .any(|span| span.style.inline_code && span.text == "fmt.Println()"),
        _ => false,
    }));
    let list_items = blocks
        .iter()
        .filter(|block| matches!(block, SemanticBlock::ListItem { .. }))
        .count();
    assert_eq!(list_items, 4);
    let table_rows = blocks
        .iter()
        .filter(|block| matches!(block, SemanticBlock::TableRow { .. }))
        .count();
    assert_eq!(table_rows, 2, "table must keep one block per row");
    let all_table_rows = blocks.iter().filter_map(|block| block.table_cells());
    for cells in all_table_rows {
        assert_eq!(cells.len(), 2, "two-column table keeps columns");
    }

    let measurer = TextMeasurer::shared();
    let config = LayoutConfig::new(360.0, 640.0, 18.0).with_padding(24.0, 32.0);
    let pages = paginate_chapter(0, blocks, &config, &measurer, None);
    assert!(!pages.is_empty());

    // 3. Code lines use the bundled monospace family.
    let code_line = pages
        .iter()
        .flat_map(|page| page.lines.iter())
        .find(|line| line.text().contains("package main"))
        .expect("rendered code line");
    assert!(
        code_line
            .glyphs
            .iter()
            .all(|glyph| glyph.style.font_kind == FontKind::Monospace),
        "code glyphs must be monospace"
    );

    // 4. Lists draw markers and keep hanging indents.
    let all_lines: Vec<&vplib_reader::LayoutLine> =
        pages.iter().flat_map(|page| page.lines.iter()).collect();
    assert!(all_lines
        .iter()
        .any(|line| line.text().starts_with("\u{2022} ")));
    assert!(all_lines.iter().any(|line| line.text().starts_with("1. ")));
    let wrapped = all_lines
        .iter()
        .find(|line| line.text().starts_with("\u{2022} "))
        .expect("bullet line");
    assert!(wrapped.glyphs[2].x > 0.0, "text starts after bullet");

    // 5. Render plans hold a code box plus inline-code capsules, and night
    //    mode remaps the light #f5f5f5 code background to #1e1e1e.
    let mut saw_code_box_quad = false;
    let mut saw_capsule_quad = false;
    let mut saw_dark_mapping = false;
    for page in &pages {
        let content = PageContent::new(page.clone());
        let night_plan = build_page_plan(&content, &ReaderTheme::night(), [360.0, 640.0]);
        for quad in &night_plan.decoration_quads {
            if quad.corner_radius > 0.0 && quad.corner_radius_bottom > 0.0 && quad.bg_color.a == 255 {
                saw_code_box_quad = true;
                if quad.bg_color == RgbaColor::new(0x1E, 0x1E, 0x1E, 255) {
                    saw_dark_mapping = true;
                }
            }
            if (quad.corner_radius - 3.0).abs() < 0.01
                && (quad.corner_radius_bottom - 3.0).abs() < 0.01
                && quad.bg_color.a < 255
            {
                saw_capsule_quad = true;
            }
        }
    }
    assert!(saw_code_box_quad, "code block box decoration must exist");
    assert!(saw_capsule_quad, "inline code capsule must exist");
    assert!(saw_dark_mapping, "#f5f5f5 code background must map to #1e1e1e at night");

    // 6. Language-tagged code blocks render an uppercase GO corner badge and
    //    `code_block_at` returns the exact language and whole cleaned code.
    let code_offset = blocks
        .iter()
        .find_map(|block| match block {
            SemanticBlock::CodeBlock {
                text,
                language,
                char_offset,
                ..
            } if text.as_str() == code_text && language.as_deref() == Some("go") => {
                Some(*char_offset)
            }
            _ => None,
        })
        .expect("code block offset");
    let mut saw_badge = false;
    for page in &pages {
        let Some(box_) = page
            .block_boxes
            .iter()
            .find(|block| block.language.as_deref() == Some("go"))
        else {
            continue;
        };
        assert_eq!(box_.code_text.as_deref(), Some(code_text));
        assert_eq!(box_.code_char_offset, Some(code_offset));
        let hit = vplib_reader::code_block_at(
            page,
            box_.x + box_.width * 0.5,
            box_.y + box_.height * 0.5,
        )
        .expect("code block hit inside box");
        assert_eq!(hit.language.as_deref(), Some("go"));
        assert_eq!(hit.text, code_text);
        assert_eq!(hit.char_offset, code_offset);

        let plan = build_page_plan(&PageContent::new(page.clone()), &ReaderTheme::parchment(), [360.0, 640.0]);
        for badge in &plan.code_badges {
            assert_eq!(badge.label, "GO");
            assert_eq!(badge.language, "go");
            assert!(badge.background.a > 0 && badge.background.a < 255);
            assert!(badge.rect.x >= 0.0 && badge.rect.right() <= 360.0);
            saw_badge = true;
        }
    }
    assert!(saw_badge, "language-tagged code block must produce a badge rect");
}

#[test]
fn long_single_line_code_wraps_at_char_boundary_and_splits_pages() {
    let book = load_epub(TECH_LONG_LINE_EPUB).expect("fixture EPUB must load");
    let blocks = &book.chapters[0].blocks;
    let measurer = TextMeasurer::shared();

    // Narrow column, as in one side of a dual-page spread.
    let config = LayoutConfig::new(300.0, 420.0, 18.0).with_padding(20.0, 24.0);
    let pages = paginate_chapter(0, blocks, &config, &measurer, None);
    let mut code_line_count = 0usize;
    for page in &pages {
        for line in &page.lines {
            if matches!(line.kind, LayoutLineKind::Text) {
                assert!(
                    line.width <= config.content_width() + 0.5,
                    "line overflows content width: {} > {}",
                    line.width,
                    config.content_width()
                );
                if line.text().contains("very_long") || line.text().contains("let url") {
                    code_line_count += 1;
                }
            }
        }
    }
    assert!(
        code_line_count >= 2,
        "long line without spaces must wrap across lines"
    );

    // Very short page: the code block must split line-by-line with open
    // corners on the split edges.
    let tiny = LayoutConfig::new(300.0, 120.0, 18.0).with_padding(16.0, 16.0);
    let pages = paginate_chapter(0, blocks, &tiny, &measurer, None);
    let boxed_pages: Vec<&vplib_reader::PageLayout> = pages
        .iter()
        .filter(|page| !page.block_boxes.is_empty())
        .collect();
    assert!(boxed_pages.len() >= 2, "code block must continue across pages");
    assert!(boxed_pages.first().unwrap().block_boxes[0].rounded_top);
    let last = boxed_pages.last().unwrap();
    assert!(last.block_boxes.last().unwrap().rounded_bottom);
    for page in &boxed_pages[1..] {
        assert!(!page.block_boxes[0].rounded_top, "continuation keeps top open");
    }
}

#[test]
fn txt_sample_paginates_with_monotonic_offsets() {
    let book = load_txt(TECH_SAMPLE_TXT);
    assert!(!book.chapters.is_empty());
    let measurer = TextMeasurer::shared();
    let config = LayoutConfig::new(340.0, 480.0, 18.0).with_padding(20.0, 24.0);
    let mut total_pages = 0usize;
    for (chapter_index, chapter) in book.chapters.iter().enumerate() {
        let pages = paginate_chapter(chapter_index, &chapter.blocks, &config, &measurer, None);
        assert!(!pages.is_empty());
        total_pages += pages.len();
        for pair in pages.windows(2) {
            assert!(
                pair[1].char_offset_start >= pair[0].char_offset_start,
                "page offsets must be monotonic"
            );
        }
        let mut joined = String::new();
        for page in &pages {
            for line in &page.lines {
                if matches!(line.kind, LayoutLineKind::Text) {
                    joined.push_str(&line.text());
                }
            }
        }
        assert!(joined.contains("layout engine") || joined.contains("排版") || !joined.is_empty());
    }
    assert!(total_pages >= 1);
}
