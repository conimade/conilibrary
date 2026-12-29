//! Bridge from the shared Rust `vplib-reader` engine to Android Compose.
//!
//! Android must not re-implement EPUB/TXT parsing, CSS cascade or pagination in
//! Kotlin. This module loads the book with the exact same `vplib-reader`
//! pipeline as the Windows desktop host (`load_epub` / `load_txt` →
//! `SemanticBlock` → `paginate_chapter`) and converts each laid-out page into
//! styled blocks for the Compose renderer.

use std::collections::HashMap;
use std::path::Path;

use vplib_reader::epub_loader::{
    load_epub, read_epub_resource, resolve_chapter_resource,
};
use vplib_reader::layout::{
    paginate_chapter, LayoutConfig, LayoutLineKind, TextMeasurer, CODE_BADGE_TOP_RESERVE,
};
use vplib_reader::sanitizer::{SemanticBlock, StyleColor, TextSpan, TextStyle};
use vplib_reader::style::{FontKind, TextAlign};
use vplib_reader::txt_loader::load_txt;

use crate::dto::{
    ReaderBlockDto, ReaderBookDto, ReaderInlineSpanDto, ReaderPageDto,
};

struct ChapterSource {
    title: String,
    blocks: Vec<SemanticBlock>,
    /// Intrinsic image sizes keyed by the raw `<img src>` in blocks.
    image_sizes: HashMap<String, [u32; 2]>,
    /// Raw encoded image bytes keyed by the raw `<img src>` in blocks.
    image_bytes: HashMap<String, Vec<u8>>,
}

struct LoadedBook {
    title: String,
    author: String,
    format: String,
    chapters: Vec<ChapterSource>,
}

/// Loads an EPUB/TXT file and returns the complete Rust-paginated page list.
///
/// Any failure is reported through `ReaderBookDto::error` so the UniFFI
/// signature stays a plain record (and Android can show the exact message).
pub fn load_reader_book(
    file_path: &str,
    viewport_width: f64,
    viewport_height: f64,
    font_size: f64,
    line_height: f64,
    code_block_wrap: bool,
    show_code_line_numbers: bool,
) -> ReaderBookDto {
    run_reader_book(
        file_path,
        None,
        viewport_width,
        viewport_height,
        font_size,
        line_height,
        code_block_wrap,
        show_code_line_numbers,
    )
}

/// Same as [`load_reader_book`] but uses the derived parse cache under
/// `cache_dir` (`context.cacheDir/reader/` on Android). Corrupt/stale caches
/// and unwritable cache directories transparently fall back to parsing the
/// original book file.
#[allow(clippy::too_many_arguments)]
pub fn load_reader_book_cached(
    file_path: &str,
    cache_dir: &str,
    viewport_width: f64,
    viewport_height: f64,
    font_size: f64,
    line_height: f64,
    code_block_wrap: bool,
    show_code_line_numbers: bool,
) -> ReaderBookDto {
    let cache = (!cache_dir.trim().is_empty()).then_some(cache_dir);
    run_reader_book(
        file_path,
        cache,
        viewport_width,
        viewport_height,
        font_size,
        line_height,
        code_block_wrap,
        show_code_line_numbers,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_reader_book(
    file_path: &str,
    cache_dir: Option<&str>,
    viewport_width: f64,
    viewport_height: f64,
    font_size: f64,
    line_height: f64,
    code_block_wrap: bool,
    show_code_line_numbers: bool,
) -> ReaderBookDto {
    // Boundary contract (mirrors T-FV-11 / Verus preconditions): reject
    // malformed FFI inputs before touching the file system or layout engine.
    if file_path.trim().is_empty() {
        return reader_error("无效的书籍文件路径".to_string());
    }
    for (name, value) in [
        ("viewport_width", viewport_width),
        ("viewport_height", viewport_height),
        ("font_size", font_size),
        ("line_height", line_height),
    ] {
        if !value.is_finite() || value <= 0.0 || value > 100_000.0 {
            return reader_error(format!("无效的排版参数 {name}：{value}"));
        }
    }
    // Panic isolation: no Rust panic may cross the UniFFI boundary (SIGABRT).
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        load_book(
            file_path,
            cache_dir,
            viewport_width,
            viewport_height,
            font_size,
            line_height,
            code_block_wrap,
            show_code_line_numbers,
        )
    }));
    match outcome {
        Ok(Ok(book)) => book,
        Ok(Err(message)) => reader_error(message),
        Err(_) => reader_error("阅读器内部错误：已拦截异常".to_string()),
    }
}

fn reader_error(message: String) -> ReaderBookDto {
    ReaderBookDto {
        title: String::new(),
        author: String::new(),
        format: String::new(),
        error: message,
        pages: Vec::new(),
    }
}

fn load_direct_book(
    path: &Path,
    extension: &str,
    fallback_title: &str,
) -> Result<LoadedBook, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("无法读取正文文件：{error}"))?;
    match extension {
        "epub" => {
            let epub = load_epub(&bytes).map_err(|error| format!("EPUB 解析失败：{error}"))?;
            let mut chapters = Vec::with_capacity(epub.chapters.len());
            for chapter in epub.chapters {
                let mut image_sizes = HashMap::new();
                let mut image_bytes = HashMap::new();
                for block in &chapter.blocks {
                    let SemanticBlock::Image { src, .. } = block else {
                        continue;
                    };
                    let archive_path = resolve_chapter_resource(&chapter.href, src);
                    if let Some(dimensions) = epub.image_sizes.get(&archive_path) {
                        image_sizes.insert(src.clone(), *dimensions);
                    }
                    if !image_bytes.contains_key(src) {
                        if let Some(resource) = read_epub_resource(&bytes, &archive_path) {
                            image_bytes.insert(src.clone(), resource);
                        }
                    }
                }
                chapters.push(ChapterSource {
                    title: chapter.title,
                    blocks: chapter.blocks,
                    image_sizes,
                    image_bytes,
                });
            }
            Ok(LoadedBook {
                title: epub.title.unwrap_or_else(|| fallback_title.to_string()),
                author: epub.author.unwrap_or_default(),
                format: "EPUB".to_string(),
                chapters,
            })
        }
        "txt" => {
            let txt = load_txt(&bytes);
            let chapters = txt
                .chapters
                .into_iter()
                .map(|chapter| ChapterSource {
                    title: chapter.title,
                    blocks: chapter.blocks,
                    image_sizes: HashMap::new(),
                    image_bytes: HashMap::new(),
                })
                .collect();
            Ok(LoadedBook {
                title: fallback_title.to_string(),
                author: String::new(),
                format: "TXT".to_string(),
                chapters,
            })
        }
        other => Err(format!("不支持的阅读格式：{other}")),
    }
}

fn load_cached_book(
    path: &Path,
    extension: &str,
    fallback_title: &str,
    cache_dir: &str,
) -> Result<LoadedBook, String> {
    if !matches!(extension, "epub" | "txt") {
        return Err(format!("不支持的阅读格式：{extension}"));
    }
    let content_hash = vplib_reader::content_hash_file(path)
        .map_err(|error| format!("无法读取正文文件：{error}"))?;
    let cached = vplib_reader::load_book_cached(path, &content_hash, Path::new(cache_dir))
        .map_err(|error| format!("正文解析失败：{error}"))?;
    let format = match cached.format {
        vplib_reader::ReaderFormat::Epub => "EPUB",
        vplib_reader::ReaderFormat::Txt => "TXT",
    };
    let title = cached
        .title
        .clone()
        .unwrap_or_else(|| fallback_title.to_string());
    let author = cached.author.clone().unwrap_or_default();
    let chapters = cached
        .chapters
        .iter()
        .map(|chapter| {
            let mut image_sizes = HashMap::new();
            let mut image_bytes = HashMap::new();
            for block in &chapter.blocks {
                let SemanticBlock::Image { src, .. } = block else {
                    continue;
                };
                let archive_path = resolve_chapter_resource(&chapter.href, src);
                if let Some(dimensions) = cached.image_sizes.get(&archive_path) {
                    image_sizes.insert(src.clone(), *dimensions);
                }
                if !image_bytes.contains_key(src) {
                    if let Some(resource) = cached.resources.get(&archive_path) {
                        image_bytes.insert(src.clone(), resource.clone());
                    }
                }
            }
            ChapterSource {
                title: chapter.title.clone(),
                blocks: chapter.blocks.clone(),
                image_sizes,
                image_bytes,
            }
        })
        .collect();
    Ok(LoadedBook {
        title,
        author,
        format: format.to_string(),
        chapters,
    })
}

#[allow(clippy::too_many_arguments)]
fn load_book(
    file_path: &str,
    cache_dir: Option<&str>,
    viewport_width: f64,
    viewport_height: f64,
    font_size: f64,
    line_height: f64,
    code_block_wrap: bool,
    show_code_line_numbers: bool,
) -> Result<ReaderBookDto, String> {
    let path = Path::new(file_path);
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let fallback_title = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("")
        .to_string();
    let loaded = if let Some(cache_dir) = cache_dir {
        match load_cached_book(path, &extension, &fallback_title, cache_dir) {
            Ok(book) => book,
            Err(error) => {
                // Any cache-related failure degrades to direct parsing.
                log::warn!("vplib-ffi: cached reader load failed, falling back: {error}");
                load_direct_book(path, &extension, &fallback_title)?
            }
        }
    } else {
        load_direct_book(path, &extension, &fallback_title)?
    };

    if loaded.chapters.is_empty() {
        return Err("这本书没有可排版的正文内容".to_string());
    }

    let config = LayoutConfig::new(
        viewport_width.max(1.0) as f32,
        viewport_height.max(1.0) as f32,
        font_size.max(1.0) as f32,
    )
    .with_line_height(line_height.max(1.0) as f32)
    .with_code_block_wrap(code_block_wrap)
    .with_code_line_numbers(show_code_line_numbers);
    let measurer = TextMeasurer::shared();

    let mut pages = Vec::new();
    for (chapter_index, chapter) in loaded.chapters.iter().enumerate() {
        // Inject intrinsic image sizes per chapter exactly like
        // `PaginatorBook::from_epub`, so pagination reserves the real image box.
        let mut chapter_config = config.clone();
        for (src, dimensions) in &chapter.image_sizes {
            chapter_config.image_sizes.insert(src.clone(), *dimensions);
        }
        let chapter_pages =
            paginate_chapter(chapter_index, &chapter.blocks, &chapter_config, &measurer, None);
        for layout in chapter_pages {
            let page_start = layout.char_offset_start;
            let page_end = layout.char_offset_end.max(page_start + 1);
            let mut image_boxes: HashMap<u64, [f32; 2]> = HashMap::new();
            for line in &layout.lines {
                if let LayoutLineKind::Image { .. } = line.kind {
                    image_boxes.insert(
                        line.char_offset_start,
                        [line.width.max(1.0), line.height.max(1.0)],
                    );
                }
            }
            let mut blocks = blocks_for_page(
                &chapter.blocks,
                page_start,
                page_end,
                config.font_size,
                &chapter.image_bytes,
                &image_boxes,
            );
            if blocks.is_empty() && !layout.lines.is_empty() {
                let text = layout.text();
                if !text.trim().is_empty() {
                    blocks.push(ReaderBlockDto {
                        kind: "paragraph".to_string(),
                        heading_level: 0,
                        language: String::new(),
                        text: text.clone(),
                        spans: vec![ReaderInlineSpanDto {
                            text,
                            bold: false,
                            italic: false,
                            monospace: false,
                            superscript: false,
                            subscript: false,
                            color_hex: String::new(),
                            font_size_percent: 100.0,
                        }],
                        align: "left".to_string(),
                        font_size_percent: 100.0,
                        first_line_indent_em: 0.0,
                        left_indent_em: 0.0,
                        margin_top_em: 0.0,
                        margin_bottom_em: 0.0,
                        bold: false,
                        italic: false,
                        monospace: false,
                        char_offset: page_start,
                        padding_top_px: 0.0,
                        padding_right_px: 0.0,
                        padding_bottom_px: 0.0,
                        padding_left_px: 0.0,
                        border_left_px: 0.0,
                        image_src: String::new(),
                        image_data: Vec::new(),
                        image_width_px: 0.0,
                        image_height_px: 0.0,
                    });
                }
            }
            let text = blocks
                .iter()
                .map(|block| block.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            pages.push(ReaderPageDto {
                chapter_index: chapter_index as u32,
                page_index: layout.page_index as u32,
                chapter_title: chapter.title.clone(),
                start_char_offset: page_start.min(u32::MAX as u64) as u32,
                end_char_offset: page_end.min(u32::MAX as u64) as u32,
                text,
                blocks,
            });
        }
    }

    Ok(ReaderBookDto {
        title: loaded.title,
        author: loaded.author,
        format: loaded.format,
        error: String::new(),
        pages,
    })
}

fn blocks_for_page(
    blocks: &[SemanticBlock],
    page_start: u64,
    page_end: u64,
    base_font_size: f32,
    image_bytes: &HashMap<String, Vec<u8>>,
    image_boxes: &HashMap<u64, [f32; 2]>,
) -> Vec<ReaderBlockDto> {
    let mut out = Vec::new();
    for block in blocks {
        let block_start = block.char_offset();
        let block_end = block_start + block.char_len().max(1);
        let intersects = block_start < page_end && block_end > page_start
            || (block_start >= page_start && block_start < page_end);
        if !intersects {
            continue;
        }
        let mut dto = convert_block(
            block,
            page_start,
            page_end,
            base_font_size,
            image_bytes,
            image_boxes,
        );
        // A block split across a page boundary only carries box padding on the
        // edge where the block actually starts/ends, matching Rust's
        // LayoutBlockBox rounding flags.
        if block_start < page_start {
            dto.padding_top_px = 0.0;
        }
        if block_end > page_end {
            dto.padding_bottom_px = 0.0;
        }
        // The first block on a page starts at the top; its inter-block gap is
        // already consumed by the page break in the Rust layout.
        if out.is_empty() {
            dto.margin_top_em = 0.0;
        }
        if dto.kind == "divider" || dto.kind == "image" || !dto.text.trim().is_empty() {
            out.push(dto);
        }
    }
    out
}

fn convert_block(
    block: &SemanticBlock,
    page_start: u64,
    page_end: u64,
    base_font_size: f32,
    image_bytes: &HashMap<String, Vec<u8>>,
    image_boxes: &HashMap<u64, [f32; 2]>,
) -> ReaderBlockDto {
    let original_spans = block.spans();
    let first_style = original_spans
        .first()
        .map(|span| span.style)
        .unwrap_or_default();
    let mut align = align_name(first_style.text_align).to_string();
    let block_scale = match block {
        SemanticBlock::Heading { level, .. } => heading_scale(*level),
        SemanticBlock::CodeBlock { style, .. } => block_font_scale(*style, 90),
        SemanticBlock::Blockquote { style, .. } => block_font_scale(*style, 100),
        _ => 1.0,
    };
    let starts_with_fullwidth_space = original_spans
        .iter()
        .flat_map(|span| span.text.chars())
        .find(|ch| *ch != '\n' && *ch != '\r')
        .is_some_and(|ch| ch == '\u{3000}');
    let first_line_indent = first_style.first_line_indent && !starts_with_fullwidth_space;
    let mut left_indent_em = f64::from(first_style.left_indent_em_x10) / 10.0;
    let mut language = String::new();
    let kind;
    let mut heading_level = 0u32;
    let mut bold = false;
    let italic = false;
    let mut monospace = false;
    let mut margin_top_em = default_gap_em(block, base_font_size);
    let mut padding_top_px = 0.0;
    let mut padding_right_px = 0.0;
    let mut padding_bottom_px = 0.0;
    let mut padding_left_px = 0.0;
    let mut border_left_px = 0.0;
    let mut spans: Vec<ReaderInlineSpanDto>;
    let mut image_src = String::new();
    let mut image_data = Vec::new();
    let mut image_width_px = 0.0;
    let mut image_height_px = 0.0;
    let char_offset = block.char_offset();

    match block {
        SemanticBlock::Heading { level, .. } => {
            kind = "heading";
            heading_level = u32::from(*level);
            bold = true;
            spans = clip_spans(original_spans, page_start, page_end);
        }
        SemanticBlock::Paragraph { .. } => {
            kind = "paragraph";
            spans = clip_spans(original_spans, page_start, page_end);
        }
        SemanticBlock::Blockquote { style, .. } => {
            kind = "blockquote";
            align = align_name(style.text_align).to_string();
            // Rust positions quote text via CSS border + padding; the Compose
            // renderer applies these exact box metrics instead of left_indent_em.
            left_indent_em = 0.0;
            border_left_px = f64::from(style.border_width_f32());
            padding_top_px = f64::from(style.padding_top());
            padding_right_px = f64::from(style.padding_right());
            padding_bottom_px = f64::from(style.padding_bottom());
            padding_left_px = f64::from(style.padding_left());
            spans = clip_spans(original_spans, page_start, page_end);
        }
        SemanticBlock::CodeBlock { style, language: lang, spans: raw, .. } => {
            kind = "code";
            language = lang.clone().unwrap_or_default();
            monospace = true;
            align = align_name(style.text_align).to_string();
            left_indent_em = 0.0;
            padding_top_px = if lang.is_some() {
                f64::from(style.padding_top().max(CODE_BADGE_TOP_RESERVE))
            } else {
                f64::from(style.padding_top())
            };
            padding_right_px = f64::from(style.padding_right());
            padding_bottom_px = f64::from(style.padding_bottom());
            padding_left_px = f64::from(style.padding_left());
            spans = clip_spans(raw, page_start, page_end);
        }
        SemanticBlock::ListItem { ordered, index, .. } => {
            kind = "list_item";
            let marker = if *ordered {
                format!("{index}. ")
            } else {
                "\u{2022} ".to_string()
            };
            if left_indent_em <= 0.0 {
                left_indent_em = 1.5;
            }
            spans = clip_spans(original_spans, page_start, page_end);
            if !spans.is_empty() {
                spans.insert(
                    0,
                    ReaderInlineSpanDto {
                        text: marker,
                        bold: first_style.bold,
                        italic: first_style.italic,
                        monospace: false,
                        superscript: false,
                        subscript: false,
                        color_hex: color_hex(first_style.text_color),
                        font_size_percent: 100.0,
                    },
                );
            }
        }
        SemanticBlock::TableRow { cells, header, .. } => {
            kind = "table_row";
            bold = *header;
            spans = Vec::new();
            let mut cell_index = 0usize;
            for cell in cells {
                let clipped = clip_spans(cell, page_start, page_end);
                if clipped.is_empty() {
                    continue;
                }
                if cell_index > 0 {
                    spans.push(ReaderInlineSpanDto {
                        text: "    ".to_string(),
                        bold: false,
                        italic: false,
                        monospace: false,
                        superscript: false,
                        subscript: false,
                        color_hex: String::new(),
                        font_size_percent: 100.0,
                    });
                }
                spans.extend(clipped);
                cell_index += 1;
            }
        }
        SemanticBlock::Image { src, .. } => {
            kind = "image";
            margin_top_em = 0.7;
            image_src = src.clone();
            if let Some(bytes) = image_bytes.get(src) {
                image_data = bytes.clone();
            }
            if let Some([width, height]) = image_boxes.get(&char_offset) {
                image_width_px = f64::from(*width);
                image_height_px = f64::from(*height);
            }
            spans = vec![ReaderInlineSpanDto {
                text: "[图片]".to_string(),
                bold: false,
                italic: false,
                monospace: false,
                superscript: false,
                subscript: false,
                color_hex: String::new(),
                font_size_percent: 100.0,
            }];
        }
        SemanticBlock::Divider { .. } => {
            kind = "divider";
            margin_top_em = 0.5;
            spans = Vec::new();
        }
    }
    let text = spans.iter().map(|span| span.text.as_str()).collect::<String>();
    ReaderBlockDto {
        kind: kind.to_string(),
        heading_level,
        language,
        text,
        spans,
        align,
        font_size_percent: f64::from(block_scale) * 100.0,
        first_line_indent_em: if matches!(
            block,
            SemanticBlock::Paragraph { .. }
                | SemanticBlock::Blockquote { .. }
                | SemanticBlock::ListItem { .. }
        ) && first_line_indent
        {
            2.0
        } else {
            0.0
        },
        left_indent_em,
        margin_top_em,
        margin_bottom_em: 0.0,
        bold,
        italic,
        monospace,
        char_offset,
        padding_top_px,
        padding_right_px,
        padding_bottom_px,
        padding_left_px,
        border_left_px,
        image_src,
        image_data,
        image_width_px,
        image_height_px,
    }
}

fn clip_spans(spans: &[TextSpan], page_start: u64, page_end: u64) -> Vec<ReaderInlineSpanDto> {
    let mut out = Vec::new();
    for span in spans {
        let mut text = String::new();
        let mut offset = span.char_offset;
        for ch in span.text.chars() {
            if offset >= page_start && offset < page_end {
                text.push(ch);
            }
            offset += 1;
        }
        if text.is_empty() {
            continue;
        }
        out.push(span_dto(text, span.style));
    }
    out
}

fn span_dto(text: String, style: TextStyle) -> ReaderInlineSpanDto {
    ReaderInlineSpanDto {
        text,
        bold: style.bold,
        italic: style.italic,
        monospace: style.code
            || style.inline_code
            || matches!(style.effective_font_kind(), FontKind::Monospace),
        superscript: style.superscript,
        subscript: style.subscript,
        color_hex: color_hex(style.text_color),
        font_size_percent: f64::from(style.font_scale()) * 100.0,
    }
}

fn color_hex(color: Option<StyleColor>) -> String {
    match color {
        Some(color) => format!(
            "#{:02X}{:02X}{:02X}",
            color.0[0], color.0[1], color.0[2]
        ),
        None => String::new(),
    }
}

fn align_name(align: TextAlign) -> &'static str {
    match align {
        TextAlign::Left => "left",
        TextAlign::Center => "center",
        TextAlign::Right => "right",
        TextAlign::Justify => "justify",
    }
}

fn heading_scale(level: u8) -> f32 {
    match level {
        1 => 1.55,
        2 => 1.35,
        3 => 1.22,
        4 => 1.12,
        5 => 1.06,
        _ => 1.0,
    }
}

fn block_font_scale(style: vplib_reader::BlockStyle, fallback: u16) -> f32 {
    let percent = if style.font_size_percent == 0 {
        fallback
    } else {
        style.font_size_percent
    };
    f32::from(percent.max(1)) / 100.0
}

fn default_gap_em(block: &SemanticBlock, base_font_size: f32) -> f64 {
    match block {
        SemanticBlock::Heading { level, .. } => match level {
            1 => 0.9,
            2 => 0.75,
            _ => 0.6,
        },
        SemanticBlock::Blockquote { style, .. } | SemanticBlock::CodeBlock { style, .. } => {
            let css_margin = f32::from(style.margin_vertical[0]);
            if css_margin > 0.0 {
                f64::from(css_margin) / f64::from(base_font_size.max(1.0))
            } else {
                0.5
            }
        }
        SemanticBlock::Image { .. } => 0.7,
        SemanticBlock::Divider { .. } => 0.5,
        SemanticBlock::Paragraph { .. } => 0.65,
        SemanticBlock::ListItem { .. } | SemanticBlock::TableRow { .. } => 0.35,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn fixture(name: &str) -> String {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../vplib-reader/tests/fixtures")
            .join(name)
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn loads_epub_with_css_styles_and_paginates() {
        let book = load_reader_book(&fixture("sample_tech.epub"), 360.0, 600.0, 18.0, 1.5, true, false);
        assert!(book.error.is_empty(), "unexpected error: {}", book.error);
        assert_eq!(book.format, "EPUB");
        assert!(!book.pages.is_empty());
        let all_blocks: Vec<&ReaderBlockDto> =
            book.pages.iter().flat_map(|page| page.blocks.iter()).collect();
        assert!(!all_blocks.is_empty());
        assert!(!book.pages[0].text.trim().is_empty());
        // Rust layout resolves headings and inline styles into block/span DTOs.
        assert!(all_blocks
            .iter()
            .any(|block| block.kind == "heading" && block.bold && block.font_size_percent > 100.0));
        assert!(all_blocks
            .iter()
            .flat_map(|block| block.spans.iter())
            .any(|span| !span.text.is_empty()));
    }

    #[test]
    fn exposes_rust_code_and_quote_box_metrics() {
        let book = load_reader_book(
            &fixture("sample_tech.epub"),
            360.0,
            600.0,
            18.0,
            1.55,
            true,
            false,
        );
        assert!(book.error.is_empty(), "unexpected error: {}", book.error);
        let blocks: Vec<&ReaderBlockDto> =
            book.pages.iter().flat_map(|page| page.blocks.iter()).collect();
        let code_blocks: Vec<&&ReaderBlockDto> =
            blocks.iter().filter(|block| block.kind == "code").collect();
        assert!(!code_blocks.is_empty(), "fixture should contain code blocks");
        for block in &code_blocks {
            // UA `pre` uses 90% font size and CSS padding in layout pixels.
            assert!(
                (block.font_size_percent - 90.0).abs() < 0.01,
                "unexpected code font scale: {}",
                block.font_size_percent
            );
            assert!(block.padding_right_px > 0.0);
            assert!(block.padding_left_px > 0.0);
        }
        // Page-split code fragments deliberately drop padding on the cut edge,
        // but the first fragment must carry both vertical paddings.
        assert!(code_blocks
            .iter()
            .any(|block| block.padding_top_px > 0.0 && block.padding_bottom_px > 0.0));
        let quote_blocks: Vec<&&ReaderBlockDto> =
            blocks.iter().filter(|block| block.kind == "blockquote").collect();
        for block in quote_blocks {
            assert!(block.padding_left_px > 0.0);
            assert!(block.border_left_px > 0.0);
        }
    }

    #[test]
    fn embeds_epub_image_bytes_and_fitted_display_box() {
        let book = load_reader_book(
            &fixture("sample_tech.epub"),
            360.0,
            600.0,
            18.0,
            1.55,
            true,
            false,
        );
        assert!(book.error.is_empty(), "unexpected error: {}", book.error);
        let images: Vec<&ReaderBlockDto> = book
            .pages
            .iter()
            .flat_map(|page| page.blocks.iter())
            .filter(|block| block.kind == "image")
            .collect();
        assert!(!images.is_empty(), "fixture should contain an image block");
        let image = images[0];
        assert_eq!(image.image_src, "../images/diagram.png");
        assert!(
            image.image_data.starts_with(&[0x89, b'P', b'N', b'G']),
            "image bytes must be carried from the EPUB archive"
        );
        assert!(image.image_width_px > 0.0 && image.image_height_px > 0.0);
        assert!(
            (image.image_width_px / image.image_height_px - 2.0).abs() < 0.01,
            "image must keep its 2:1 intrinsic aspect ratio: {}x{}",
            image.image_width_px,
            image.image_height_px
        );
    }

    #[test]
    fn reports_unsupported_and_missing_files_as_errors() {
        let unsupported = load_reader_book("missing.pdf", 360.0, 600.0, 18.0, 1.5, true, false);
        assert!(!unsupported.error.is_empty());
        assert!(unsupported.pages.is_empty());

        let missing = load_reader_book("does-not-exist.epub", 360.0, 600.0, 18.0, 1.5, true, false);
        assert!(!missing.error.is_empty());
    }

    #[test]
    fn cached_load_matches_direct_load_recovers_corruption_and_handles_unwritable_dir() {
        let dir = tempfile::tempdir().unwrap();
        let cache_dir = dir.path().join("cache").join("reader");
        let source = fixture("sample_tech.epub");
        let direct = load_reader_book(&source, 360.0, 600.0, 18.0, 1.55, true, false);
        assert!(direct.error.is_empty(), "unexpected error: {}", direct.error);

        let cache_arg = cache_dir.to_string_lossy().into_owned();
        let first = load_reader_book_cached(
            &source, &cache_arg, 360.0, 600.0, 18.0, 1.55, true, false,
        );
        assert!(first.error.is_empty(), "unexpected error: {}", first.error);
        assert_eq!(first.title, direct.title);
        assert_eq!(first.author, direct.author);
        assert_eq!(first.format, direct.format);
        assert_eq!(first.pages.len(), direct.pages.len());
        for (a, b) in first.pages.iter().zip(direct.pages.iter()) {
            assert_eq!(a.text, b.text);
            assert_eq!(a.blocks.len(), b.blocks.len());
        }
        // Image bytes must be preserved through the cache.
        let first_images: Vec<&ReaderBlockDto> = first
            .pages
            .iter()
            .flat_map(|page| page.blocks.iter())
            .filter(|block| block.kind == "image")
            .collect();
        let direct_images: Vec<&ReaderBlockDto> = direct
            .pages
            .iter()
            .flat_map(|page| page.blocks.iter())
            .filter(|block| block.kind == "image")
            .collect();
        assert!(!first_images.is_empty());
        assert_eq!(first_images.len(), direct_images.len());
        for (a, b) in first_images.iter().zip(direct_images.iter()) {
            assert_eq!(a.image_data, b.image_data);
            assert_eq!(a.image_width_px, b.image_width_px);
            assert_eq!(a.image_height_px, b.image_height_px);
        }

        let files: Vec<PathBuf> = fs::read_dir(&cache_dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(files.len(), 1, "first open must write exactly one cache entry");
        assert!(!files.iter().any(|p| p.extension().is_some_and(|e| e == "tmp")));

        // Second load hits cache and matches.
        let second = load_reader_book_cached(
            &source, &cache_arg, 360.0, 600.0, 18.0, 1.55, true, false,
        );
        assert!(second.error.is_empty());
        assert_eq!(second.pages.len(), direct.pages.len());

        // Corrupted cache transparently rebuilds.
        fs::write(&files[0], b"corrupt").unwrap();
        let recovered = load_reader_book_cached(
            &source, &cache_arg, 360.0, 600.0, 18.0, 1.55, true, false,
        );
        assert!(recovered.error.is_empty(), "unexpected error: {}", recovered.error);
        assert_eq!(recovered.pages.len(), direct.pages.len());
        assert!(fs::metadata(&files[0]).unwrap().len() > 16);

        // Unwritable cache directory still opens the book.
        let blocker = dir.path().join("cache-blocker");
        fs::write(&blocker, b"file").unwrap();
        let fallback = load_reader_book_cached(
            &source,
            &blocker.to_string_lossy(),
            360.0,
            600.0,
            18.0,
            1.55,
            true,
            false,
        );
        assert!(fallback.error.is_empty(), "unexpected error: {}", fallback.error);
        assert_eq!(fallback.pages.len(), direct.pages.len());
    }

    #[test]
    fn malicious_boundary_inputs_return_structured_error_not_panic() {
        let bad_nan = load_reader_book("x.epub", f64::NAN, 600.0, 18.0, 1.5, true, false);
        assert!(bad_nan.pages.is_empty());
        assert!(bad_nan.error.contains("viewport_width"), "{}", bad_nan.error);
        let bad_inf = load_reader_book("x.epub", 360.0, f64::INFINITY, 18.0, 1.5, true, false);
        assert!(bad_inf.pages.is_empty());
        assert!(bad_inf.error.contains("viewport_height"), "{}", bad_inf.error);
        let bad_font = load_reader_book("x.epub", 360.0, 600.0, -1.0, 1.5, true, false);
        assert!(bad_font.pages.is_empty());
        assert!(!bad_font.error.is_empty());
        let bad_line = load_reader_book("x.epub", 360.0, 600.0, 18.0, 0.0, true, false);
        assert!(!bad_line.error.is_empty());
        let empty_path = load_reader_book("   ", 360.0, 600.0, 18.0, 1.5, true, false);
        assert!(empty_path.pages.is_empty());
        assert!(!empty_path.error.is_empty());
        let huge = load_reader_book("x.epub", 1.0e12, 600.0, 18.0, 1.5, true, false);
        assert!(!huge.error.is_empty());
    }

    #[test]
    fn returns_at_least_one_page_for_small_viewport() {
        let book = load_reader_book(&fixture("sample_tech.epub"), 180.0, 240.0, 24.0, 1.6, true, true);
        assert!(book.error.is_empty(), "unexpected error: {}", book.error);
        assert!(book.pages.len() > 1);
        for page in &book.pages {
            assert!(!page.text.trim().is_empty());
            assert!(page.start_char_offset <= page.end_char_offset);
        }
    }
}
