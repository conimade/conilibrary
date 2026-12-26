//! Golden regression tests for technical EPUB/TXT books.
//!
//! Fixtures live in `tests/fixtures/`:
//! - `tech_code.epub`: indented Go code with tabs, inline code, lists, table,
//!   packaged `OEBPS/styles.css` with a light `#f5f5f5` code background.
//! - `tech_long_line.epub`: one very long code line without spaces.
//! - `tech_sample.txt`: mixed Chinese/English prose for pagination smoke tests.

use std::sync::Arc;

use vplib_reader::{
    build_page_plan, compose_spread_plan, dual_page_layout_config, load_epub, load_txt,
    offset_visible_in_mode, paginate_chapter, spread_pair_for_page, spread_mode_for_viewport,
    EpubChapter, FontKind, GlyphHitBoxIndex, LayoutConfig, LayoutLineKind, PageContent,
    PageSpreadMode, Paginator, PaginatorBook, ReaderTheme, RgbaColor, ReadingAnchor, SemanticBlock,
    StyleColor, TextMeasurer, TextSpan,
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

const SAMPLE_TECH_EPUB: &[u8] = include_bytes!("fixtures/sample_tech.epub");

fn spans_of(block: &SemanticBlock) -> Vec<&TextSpan> {
    match block {
        SemanticBlock::Heading { spans, .. }
        | SemanticBlock::Paragraph { spans, .. }
        | SemanticBlock::Blockquote { spans, .. }
        | SemanticBlock::ListItem { spans, .. } => spans.iter().collect(),
        SemanticBlock::CodeBlock { spans, .. } => spans.iter().collect(),
        SemanticBlock::TableRow { cells, .. } => cells.iter().flat_map(|cell| cell.iter()).collect(),
        SemanticBlock::Image { .. } | SemanticBlock::Divider { .. } => Vec::new(),
    }
}

/// Content end in the sanitizer's coordinate space: text blocks cover
/// `offset + char_len`, while image/divider placeholders cover one slot.
fn block_content_end(block: &SemanticBlock) -> u64 {
    if block.char_len() == 0 {
        block.char_offset() + 1
    } else {
        block.char_offset() + block.char_len()
    }
}

/// The next block starts one slot after the previous block's content (the
/// sanitizer's mandatory separator slot between blocks).
fn block_next_offset(block: &SemanticBlock) -> u64 {
    if block.char_len() == 0 {
        block.char_offset() + 1
    } else {
        block.char_offset() + block.char_len() + 1
    }
}

fn assert_chapter_offsets(chapter: &EpubChapter) {
    let mut expected = chapter.start_char_offset;
    for (index, block) in chapter.blocks.iter().enumerate() {
        assert_eq!(
            block.char_offset(),
            expected,
            "chapter '{}' block {} must be contiguous",
            chapter.title,
            index
        );
        let spans = spans_of(block);
        if let Some(first) = spans.first() {
            assert_eq!(
                first.char_offset,
                block.char_offset(),
                "chapter '{}' block {} first span must start at the block offset",
                chapter.title,
                index
            );
            for pair in spans.windows(2) {
                assert_eq!(
                    pair[1].char_offset,
                    pair[0].char_offset + pair[0].text.chars().count() as u64,
                    "chapter '{}' block {} spans must be contiguous",
                    chapter.title,
                    index
                );
            }
            let last = spans.last().expect("non-empty spans");
            assert_eq!(
                last.char_offset + last.text.chars().count() as u64,
                block.char_offset() + block.char_len(),
                "chapter '{}' block {} spans must cover the block length",
                chapter.title,
                index
            );
        } else {
            assert_eq!(
                block.char_len(),
                0,
                "chapter '{}' block {} should be a zero-length placeholder",
                chapter.title,
                index
            );
        }
        expected = block_next_offset(block);
    }
    assert_eq!(
        chapter.end_char_offset, expected,
        "chapter '{}' end offset must follow its last block",
        chapter.title
    );
}

fn chapter_fragments(chapter_index: usize) -> &'static [&'static str] {
    match chapter_index {
        0 => &[
            "第一章 布局基础",
            "Vec<T>",
            "let samples",
            "标签缩进必须保留",
            "const TOKEN",
            "ConiLibraryGoldenTechSample",
            "无序列表第一项",
            "有序列表第二项",
            "E = mc",
            "H2O",
            "参数",
            "page-width",
            "字符偏移（char_offset）",
            "从章节起始位置开始的字符索引",
            "双页布局（spread）",
            "图 1 双页分页示意",
        ],
        1 => &[
            "第二章 图像与表格",
            "真实 PNG 资源",
            "图片之后的列表项",
            "spread",
            "dual",
            "golden epub",
        ],
        _ => &["第三章 收尾", "全局字符偏移连续性", "终点", "完整样本"],
    }
}

#[test]
fn sample_tech_epub_exposes_css_features_lists_tables_dl_and_images() {
    let book = load_epub(SAMPLE_TECH_EPUB).expect("sample EPUB must load");
    assert_eq!(book.title.as_deref(), Some("Golden Tech Sample"));
    assert_eq!(book.chapters.len(), 3);
    assert_eq!(
        book.image_sizes.get("OEBPS/images/diagram.png"),
        Some(&[24u32, 12u32]),
        "PNG header dimensions must be collected"
    );

    let ch1 = &book.chapters[0];
    let (code_text, code_spans, code_style) = ch1
        .blocks
        .iter()
        .find_map(|block| match block {
            SemanticBlock::CodeBlock {
                text,
                spans,
                language,
                style,
                ..
            } if language.as_deref() == Some("rust") && text.contains("const TOKEN") =>
            {
                Some((text, spans, style))
            }
            _ => None,
        })
        .expect("long-token Rust code block must exist");
    assert!(code_text.contains("const TOKEN"));
    assert!(code_text.contains("ConiLibraryGoldenTechSample"));
    assert_eq!(
        code_style.background_color,
        Some(StyleColor::rgba(0xF5, 0xF5, 0xF5, 255)),
        "@imported tokens.css pre background must apply"
    );
    let mut colors: std::collections::HashSet<[u8; 4]> = code_spans
        .iter()
        .filter_map(|span| span.style.text_color.map(|color| color.0))
        .collect();
    colors.remove(&[0, 0, 0, 0]);
    assert!(
        colors.len() >= 3,
        "Rust syntax must produce keyword/string/comment colors: {colors:?}"
    );
    assert!(
        code_spans
            .iter()
            .any(|span| span.style.code && span.style.font_kind == FontKind::Monospace),
        "code spans must use the monospace family"
    );

    assert!(
        ch1.blocks.iter().any(|block| matches!(block,
            SemanticBlock::Paragraph { spans, .. } if spans.iter().any(|span| {
                span.style.inline_code
                    && span.style.font_kind == FontKind::Monospace
                    && span.text.contains("Vec<T>")
            }))),
        "inline code must stay monospace"
    );
    assert!(
        ch1.blocks.iter().any(|block| matches!(block,
            SemanticBlock::Paragraph { spans, .. } | SemanticBlock::ListItem { spans, .. } if spans.iter().any(|span| {
                span.style.superscript && span.text == "2"
            }))),
        "superscript must be preserved"
    );
    assert!(
        ch1.blocks.iter().any(|block| matches!(block,
            SemanticBlock::Paragraph { spans, .. } | SemanticBlock::ListItem { spans, .. } if spans.iter().any(|span| {
                span.style.subscript && span.text == "2"
            }))),
        "subscript must be preserved"
    );

    assert_eq!(
        ch1.blocks
            .iter()
            .filter(|block| matches!(block, SemanticBlock::ListItem { .. }))
            .count(),
        4,
        "chapter 1 must contain two unordered and two ordered list items"
    );
    let rows: Vec<&SemanticBlock> = ch1
        .blocks
        .iter()
        .filter(|block| matches!(block, SemanticBlock::TableRow { .. }))
        .collect();
    assert_eq!(rows.len(), 3, "table must keep the header plus two body rows");
    assert!(matches!(rows[0], SemanticBlock::TableRow { header: true, .. }));
    assert!(matches!(rows[1], SemanticBlock::TableRow { header: false, .. }));

    let dd = ch1
        .blocks
        .iter()
        .find(|block| match block {
            SemanticBlock::Paragraph { spans, .. } => spans
                .iter()
                .any(|span| span.text.contains("从章节起始位置开始")),
            _ => false,
        })
        .expect("definition body paragraph");
    match dd {
        SemanticBlock::Paragraph { spans, .. } => assert!(
            spans.iter().any(|span| span.style.left_indent_em_x10 > 0),
            "<dd> must be indented relative to <dt>"
        ),
        _ => unreachable!("definition body must be a paragraph"),
    }
    let dt = ch1.blocks.iter().find(|block| match block {
        SemanticBlock::Paragraph { spans, .. } => {
            spans.iter().any(|span| span.text.contains("字符偏移（char_offset）"))
                && spans.iter().all(|span| span.style.bold)
        }
        _ => false,
    });
    assert!(dt.is_some(), "<dt> must render as a bold paragraph");

    let image = ch1
        .blocks
        .iter()
        .find_map(|block| match block {
            SemanticBlock::Image { src, width, height, .. } => Some((src.as_str(), *width, *height)),
            _ => None,
        })
        .expect("diagram image block");
    assert_eq!(image.0, "../images/diagram.png");
    assert_eq!(image.1, Some(100));
    assert_eq!(image.2, Some(100));

    assert!(book.chapters[1]
        .blocks
        .iter()
        .any(|block| matches!(block, SemanticBlock::Image { src, .. } if src == "../images/diagram.png")));
    assert!(book.chapters[1]
        .blocks
        .iter()
        .any(|block| matches!(block, SemanticBlock::CodeBlock { language: Some(lang), .. } if lang == "go")));
    assert_eq!(
        book.chapters[2]
            .blocks
            .iter()
            .filter(|block| matches!(block, SemanticBlock::ListItem { .. }))
            .count(),
        0
    );
}

#[test]
fn sample_tech_spans_reconstruct_source_fragments_per_chapter() {
    let book = load_epub(SAMPLE_TECH_EPUB).expect("sample EPUB must load");
    assert_eq!(book.chapters.len(), 3);
    for (chapter_index, chapter) in book.chapters.iter().enumerate() {
        let mut text = String::new();
        for block in &chapter.blocks {
            for span in spans_of(block) {
                text.push_str(&span.text);
            }
        }
        for fragment in chapter_fragments(chapter_index) {
            assert!(
                text.contains(fragment),
                "chapter {} must contain source fragment {fragment:?}",
                chapter_index + 1
            );
        }
    }
}

#[test]
fn sample_tech_pagination_preserves_global_offsets_and_glyph_hit_roundtrip() {
    let book = load_epub(SAMPLE_TECH_EPUB).expect("sample EPUB must load");
    let paginator_book = PaginatorBook::from_epub(&book);
    assert_eq!(paginator_book.chapter_count(), book.chapters.len());
    assert_eq!(book.chapters[0].start_char_offset, 0);
    for (index, chapter) in book.chapters.iter().enumerate() {
        assert_chapter_offsets(chapter);
        if index > 0 {
            assert_eq!(
                chapter.start_char_offset,
                book.chapters[index - 1].end_char_offset,
                "chapter {} must start exactly where the previous chapter ended",
                index + 1
            );
        }
    }

    let config = LayoutConfig::new(360.0, 640.0, 18.0).with_padding(24.0, 32.0);
    let paginator = Paginator::open(
        Arc::new(paginator_book),
        config,
        ReadingAnchor::new(0, book.chapters[0].start_char_offset),
    );
    let summary = paginator.wait_for_all();
    assert_eq!(summary.total_pages, summary.chapter_pages.iter().sum::<usize>());
    assert!(summary.total_pages > 0);

    for (chapter_index, chapter) in book.chapters.iter().enumerate() {
        let pages = paginator
            .pages_for_chapter(chapter_index)
            .expect("chapter must be paginated");
        assert_eq!(pages.len(), summary.chapter_pages[chapter_index]);
        assert_eq!(pages.first().unwrap().char_offset_start, chapter.start_char_offset);
        let last_block = chapter.blocks.last().expect("chapter must have blocks");
        assert_eq!(
            pages.last().unwrap().char_offset_end,
            block_content_end(last_block),
            "last page must end at the last block content"
        );
        for pair in pages.windows(2) {
            assert!(
                pair[1].char_offset_start >= pair[0].char_offset_start,
                "pages must move forward within chapter {}",
                chapter_index + 1
            );
        }
        for block in &chapter.blocks {
            assert!(
                pages.iter().any(|page| page.contains_offset(block.char_offset())),
                "block offset must appear on exactly the paginated chapter: {block:?}"
            );
        }
        for page in pages.iter() {
            let index =
                GlyphHitBoxIndex::from_page_layout(page, [page.width.max(1.0), page.height.max(1.0)]);
            let mut previous_end = 0u64;
            let mut previous_text = String::new();
            for (line_index, line) in page.lines.iter().enumerate() {
                // Decorative table rules and other non-text lines carry no
                // glyphs and can repeat the preceding text offsets.
                if !matches!(line.kind, LayoutLineKind::Text) {
                    continue;
                }
                let text: String = line.glyphs.iter().map(|glyph| glyph.ch).collect();
                assert!(
                    line.char_offset_start >= previous_end,
                    "page lines must move forward in chapter {} page {} line {} (start {} < previous end {}); previous {:?} [{}..{}], current {:?} [{}..{}]",
                    chapter_index + 1,
                    page.page_index,
                    line_index,
                    line.char_offset_start,
                    previous_end,
                    previous_text,
                    page.lines
                        .get(line_index.saturating_sub(1))
                        .map(|candidate| candidate.char_offset_start)
                        .unwrap_or(0),
                    page.lines
                        .get(line_index.saturating_sub(1))
                        .map(|candidate| candidate.char_offset_end)
                        .unwrap_or(0),
                    text,
                    line.char_offset_start,
                    line.char_offset_end
                );
                previous_end = line.char_offset_end.max(previous_end);
                previous_text = text;
            }
            for line in index.lines() {
                for glyph in &line.glyphs {
                    let at = index
                        .glyph_at_offset(glyph.char_offset)
                        .expect("glyph offset must resolve in the spatial index");
                    assert_eq!(at.char_offset, glyph.char_offset);
                    assert_eq!(at.ch, glyph.ch);
                    let center_x = glyph.rect.x + glyph.rect.width * 0.5;
                    let center_y = glyph.rect.y + glyph.rect.height * 0.5;
                    let hit = index
                        .hit_test(center_x, center_y)
                        .expect("glyph center must hit-test");
                    assert_eq!(
                        hit.char_offset,
                        glyph.char_offset,
                        "glyph hit mismatch at line {} glyph {}: expected {:?} hit {:?} line text {:?}",
                        line.line_index,
                        glyph.glyph_index,
                        glyph,
                        hit,
                        line.glyphs.iter().map(|glyph| glyph.ch).collect::<String>()
                    );
                    assert_eq!(hit.ch, glyph.ch);
                }
            }
        }
    }
}

#[test]
fn sample_tech_single_and_dual_pages_keep_the_same_anchor_offset() {
    let book = load_epub(SAMPLE_TECH_EPUB).expect("sample EPUB must load");
    let paginator_book = Arc::new(PaginatorBook::from_epub(&book));
    let anchor_chapter = 1usize;
    let anchor_offset = book.chapters[anchor_chapter]
        .blocks
        .iter()
        .find_map(|block| {
            let first = spans_of(block).into_iter().next()?;
            Some(first.char_offset + first.text.chars().count() as u64 / 2)
        })
        .expect("chapter must contain text");
    let anchor = ReadingAnchor::new(anchor_chapter, anchor_offset);

    let single = Paginator::open(
        paginator_book.clone(),
        LayoutConfig::new(360.0, 640.0, 18.0).with_padding(24.0, 32.0),
        anchor,
    );
    let dual = Paginator::open(
        paginator_book.clone(),
        dual_page_layout_config(1360.0, 910.0, 18.0),
        anchor,
    );
    let single_summary = single.wait_for_all();
    let dual_summary = dual.wait_for_all();

    assert_eq!(single_summary.current_anchor.chapter_index, anchor_chapter);
    assert_eq!(dual_summary.current_anchor.chapter_index, anchor_chapter);
    assert!(single_summary.current_anchor.char_offset <= anchor.char_offset);
    assert!(dual_summary.current_anchor.char_offset <= anchor.char_offset);
    assert_eq!(single.current_anchor().chapter_index, anchor_chapter);
    assert_eq!(dual.current_anchor().chapter_index, anchor_chapter);

    let single_pages = single
        .pages_for_chapter(anchor_chapter)
        .expect("single chapter pages");
    let dual_pages = dual
        .pages_for_chapter(anchor_chapter)
        .expect("dual chapter pages");
    assert!(offset_visible_in_mode(
        &single_pages,
        anchor.char_offset,
        PageSpreadMode::Single
    ));
    assert!(offset_visible_in_mode(
        &dual_pages,
        anchor.char_offset,
        PageSpreadMode::Dual
    ));

    let single_page = single.current_page().expect("single current page");
    let dual_page = dual.current_page().expect("dual current page");
    assert!(single_page.contains_offset(anchor.char_offset));
    assert!(dual_page.contains_offset(anchor.char_offset));

    for (page, mode) in [
        (&single_page, PageSpreadMode::Single),
        (&dual_page, PageSpreadMode::Dual),
    ] {
        let index =
            GlyphHitBoxIndex::from_page_layout(page, [page.width.max(1.0), page.height.max(1.0)]);
        let glyph = index
            .glyph_at_offset(anchor.char_offset)
            .expect("anchor glyph must exist in the current page");
        let hit = index
            .hit_test(
                glyph.rect.x + glyph.rect.width * 0.5,
                glyph.rect.y + glyph.rect.height * 0.5,
            )
            .expect("anchor glyph must hit-test");
        assert_eq!(hit.char_offset, anchor.char_offset);
        assert!(offset_visible_in_mode(
            std::slice::from_ref(page),
            anchor.char_offset,
            mode
        ));
    }

    assert_eq!(spread_mode_for_viewport(1360.0, 910.0), PageSpreadMode::Dual);
    assert_eq!(spread_mode_for_viewport(800.0, 900.0), PageSpreadMode::Single);
    let dual_config = dual_page_layout_config(1360.0, 910.0, 18.0);
    assert!(
        dual_config.content_width()
            < LayoutConfig::new(1360.0, 910.0, 18.0).content_width(),
        "dual layout must use half-width pages"
    );

    let anchor_page = dual_pages
        .iter()
        .position(|page| page.contains_offset(anchor.char_offset))
        .expect("anchor must live on a dual page");
    let (left_index, right_index) = spread_pair_for_page(anchor_page);
    let left = PageContent::new(dual_pages[left_index].clone());
    let right = dual_pages.get(right_index).map(|page| PageContent::new(page.clone()));
    let plan = compose_spread_plan(
        Some(&left),
        right.as_ref(),
        &ReaderTheme::parchment(),
        [1360.0, 910.0],
    );
    assert_eq!(plan.size, [1360.0, 910.0]);
    assert!(!plan.text_lines.is_empty(), "spread must contain rendered text");
    assert!(
        plan.gutter_shadow_rects.len() >= 2,
        "dual spread must draw the spine gutter"
    );
}
