//! Layout engine for the self-developed reader: measures glyphs with
//! `cosmic-text` system fonts, applies Chinese typography rules (kinsoku,
//! punctuation squeezing and CJK/Latin quarter-em spacing) and flows semantic
//! blocks into pages.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use cosmic_text::{
    Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style as CosmicStyle, Weight, Wrap,
};

use crate::cjk_rules;
use crate::sanitizer::{SemanticBlock, TextSpan, TextStyle};

/// System font directories checked before generic fallback fonts.
pub const SYSTEM_FONT_DIRS: &[&str] = &["/system/fonts"];

/// Page viewport and typography settings.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutConfig {
    pub viewport_width: f32,
    pub viewport_height: f32,
    pub padding_x: f32,
    pub padding_y: f32,
    pub font_size: f32,
    pub line_height_multiplier: f32,
    pub image_height: f32,
    pub divider_height: f32,
}

impl LayoutConfig {
    pub fn new(viewport_width: f32, viewport_height: f32, font_size: f32) -> Self {
        Self {
            viewport_width: viewport_width.max(1.0),
            viewport_height: viewport_height.max(1.0),
            padding_x: 0.0,
            padding_y: 0.0,
            font_size: font_size.max(1.0),
            line_height_multiplier: 1.6,
            image_height: 160.0,
            divider_height: 24.0,
        }
    }

    pub fn with_padding(mut self, x: f32, y: f32) -> Self {
        self.padding_x = x.max(0.0);
        self.padding_y = y.max(0.0);
        self
    }

    pub fn with_line_height(mut self, multiplier: f32) -> Self {
        self.line_height_multiplier = multiplier.max(1.0);
        self
    }

    pub fn with_font_size(mut self, font_size: f32) -> Self {
        self.font_size = font_size.max(1.0);
        self
    }

    pub fn content_width(&self) -> f32 {
        (self.viewport_width - 2.0 * self.padding_x).max(1.0)
    }

    pub fn content_height(&self) -> f32 {
        (self.viewport_height - 2.0 * self.padding_y).max(1.0)
    }
}

impl Default for LayoutConfig {
    fn default() -> Self {
        Self::new(360.0, 640.0, 18.0).with_padding(24.0, 32.0)
    }
}

/// A single positioned character in a layout line.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutGlyph {
    pub ch: char,
    pub char_offset: u64,
    /// Horizontal offset from the start of the page content box.
    pub x: f32,
    /// Advance width allocated to this glyph (after punctuation squeezing).
    pub width: f32,
    pub style: TextStyle,
    pub font_size: f32,
}

/// What a laid-out line represents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutLineKind {
    Text,
    Image { src: String },
    Divider,
}

/// One line positioned inside a page.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutLine {
    pub kind: LayoutLineKind,
    pub glyphs: Vec<LayoutGlyph>,
    pub x: f32,
    /// Y offset from the top of the page content box.
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub font_size: f32,
    pub char_offset_start: u64,
    pub char_offset_end: u64,
}

impl LayoutLine {
    pub fn text(&self) -> String {
        self.glyphs.iter().map(|glyph| glyph.ch).collect()
    }

    pub fn first_glyph_char(&self) -> Option<char> {
        self.glyphs.first().map(|glyph| glyph.ch)
    }
}

/// One paginated page.
#[derive(Debug, Clone, PartialEq)]
pub struct PageLayout {
    pub chapter_index: usize,
    pub page_index: usize,
    pub char_offset_start: u64,
    pub char_offset_end: u64,
    pub width: f32,
    pub height: f32,
    pub lines: Vec<LayoutLine>,
}

impl PageLayout {
    pub fn contains_offset(&self, offset: u64) -> bool {
        offset >= self.char_offset_start
            && offset < self.char_offset_end.max(self.char_offset_start + 1)
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        for line in &self.lines {
            for glyph in &line.glyphs {
                out.push(glyph.ch);
            }
            out.push('\n');
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct CatalogKey {
    size_bits: u32,
    bold: bool,
    italic: bool,
    code: bool,
}

impl CatalogKey {
    fn new(style: TextStyle, font_size: f32) -> Self {
        Self {
            size_bits: font_size.max(1.0).to_bits(),
            bold: style.bold,
            italic: style.italic,
            code: style.code,
        }
    }
}

struct CharWidthTable {
    widths: HashMap<char, f32>,
    default_width: f32,
    cjk_width: f32,
    font_size: f32,
}

impl CharWidthTable {
    fn width(&self, ch: char) -> f32 {
        if let Some(width) = self.widths.get(&ch) {
            if *width > 0.0 {
                return *width;
            }
        }
        if ch == '\n' || ch == '\r' {
            return 0.0;
        }
        if ch == '\t' {
            return self.width(' ') * 4.0;
        }
        if cjk_rules::is_cjk_ideograph(ch)
            || cjk_rules::is_fullwidth_punctuation(ch)
            || cjk_rules::is_cjk(ch)
        {
            return self.cjk_width;
        }
        if ch.is_ascii() {
            fallback_ascii_width(ch, self.font_size)
        } else if ch.is_whitespace() {
            self.width(' ')
        } else {
            self.default_width
        }
    }
}

struct MeasurerInner {
    font_system: FontSystem,
    catalogs: HashMap<CatalogKey, Arc<CharWidthTable>>,
}

/// Shared text measurer backed by a single cosmic-text `FontSystem`.
///
/// Glyph advances are shaped with cosmic-text and cached per style/font-size
/// catalog, so pagination of a large chapter is a cheap lookup pass.
#[derive(Clone)]
pub struct TextMeasurer {
    inner: Arc<Mutex<MeasurerInner>>,
}

impl TextMeasurer {
    pub fn new() -> Self {
        let mut font_system = FontSystem::new();
        configure_system_fonts(&mut font_system);
        Self {
            inner: Arc::new(Mutex::new(MeasurerInner {
                font_system,
                catalogs: HashMap::new(),
            })),
        }
    }

    /// Process-wide shared measurer (also reuses shaped width catalogs).
    pub fn shared() -> Self {
        static GLOBAL: OnceLock<TextMeasurer> = OnceLock::new();
        GLOBAL.get_or_init(Self::new).clone()
    }

    pub fn width(&self, ch: char, style: TextStyle, font_size: f32) -> f32 {
        self.table(style, font_size).width(ch)
    }

    pub fn measure_chars(&self, text: &str, style: TextStyle, font_size: f32) -> Vec<f32> {
        let table = self.table(style, font_size);
        text.chars().map(|ch| table.width(ch)).collect()
    }

    fn table(&self, style: TextStyle, font_size: f32) -> Arc<CharWidthTable> {
        let font_size = font_size.max(1.0);
        let key = CatalogKey::new(style, font_size);
        if let Ok(inner) = self.inner.lock() {
            if let Some(table) = inner.catalogs.get(&key) {
                return table.clone();
            }
        }
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(table) = inner.catalogs.get(&key) {
            return table.clone();
        }
        let table = Arc::new(build_catalog(&mut inner.font_system, style, font_size));
        inner.catalogs.insert(key, table.clone());
        table
    }
}

impl Default for TextMeasurer {
    fn default() -> Self {
        Self::shared()
    }
}

pub(crate) fn configure_system_fonts(font_system: &mut FontSystem) {
    // Prioritise Android system fonts (especially CJK families) explicitly.
    let mut loaded_any = false;
    for dir in SYSTEM_FONT_DIRS {
        if let Ok(entries) = std::fs::read_dir(dir) {
            let mut paths: Vec<std::path::PathBuf> = entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .filter(|path| {
                    let name = path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    let is_font = name.ends_with(".ttf")
                        || name.ends_with(".otf")
                        || name.ends_with(".ttc");
                    let is_cjk = name.contains("cjk")
                        || name.contains("han")
                        || name.contains("sc")
                        || name.contains("fallback")
                        || name.contains("simsun")
                        || name.contains("yahei")
                        || name.contains("droid");
                    is_font && is_cjk
                })
                .collect();
            paths.sort();
            for path in paths {
                if font_system.db_mut().load_font_file(&path).is_ok() {
                    loaded_any = true;
                }
            }
        }
    }

    let preferred = [
        "noto sans cjk",
        "noto serif cjk",
        "noto sans sc",
        "noto serif sc",
        "source han",
        "droid sans fallback",
        "microsoft yahei",
        "simsun",
        "pingfang",
        "wenquanyi",
        "arial unicode",
    ];
    let mut chosen: Option<String> = None;
    {
        let db = font_system.db();
        for face in db.faces() {
            for (family, _) in &face.families {
                let lower = family.to_ascii_lowercase();
                if preferred.iter().any(|needle| lower.contains(needle)) {
                    let rank = preferred
                        .iter()
                        .position(|needle| lower.contains(needle))
                        .unwrap_or(preferred.len());
                    if chosen.is_none() {
                        chosen = Some(family.clone());
                    }
                    let _ = rank;
                    break;
                }
            }
            if chosen.is_some() {
                break;
            }
        }
    }
    if loaded_any || chosen.is_some() {
        let db = font_system.db_mut();
        if let Some(family) = chosen {
            db.set_serif_family(family.clone());
            db.set_sans_serif_family(family);
        }
    }
}

fn attrs_for_style(style: TextStyle) -> Attrs<'static> {
    let mut attrs = Attrs::new().family(if style.code {
        Family::Monospace
    } else {
        Family::Serif
    });
    if style.bold {
        attrs = attrs.weight(Weight::BOLD);
    }
    if style.italic {
        attrs = attrs.style(CosmicStyle::Italic);
    }
    attrs
}

fn build_catalog(font_system: &mut FontSystem, style: TextStyle, font_size: f32) -> CharWidthTable {
    let font_size = font_size.max(1.0);
    let mut table = CharWidthTable {
        widths: HashMap::new(),
        default_width: font_size * 0.55,
        cjk_width: font_size,
        font_size,
    };

    // ASCII catalog with spaces between characters to avoid ligature clusters.
    let mut ascii_sample = String::new();
    for code in 0x20u32..=0x7E {
        if let Some(ch) = char::from_u32(code) {
            ascii_sample.push(ch);
            ascii_sample.push(' ');
        }
    }
    let ascii_widths = shape_char_widths(font_system, &ascii_sample, style, font_size);
    for (index, ch) in ascii_sample.chars().enumerate() {
        if index % 2 == 0 {
            if let Some(width) = ascii_widths.get(index).copied() {
                if width > 0.0 {
                    table.widths.insert(ch, width);
                }
            }
        }
    }

    // CJK and full-width punctuation catalog.
    let cjk_sample = "中文漢字测试，。、；：？！（）【】《》〈〉「」『』“”‘’…—～·";
    let cjk_widths = shape_char_widths(font_system, cjk_sample, style, font_size);
    for (index, ch) in cjk_sample.chars().enumerate() {
        if let Some(width) = cjk_widths.get(index).copied() {
            if width > 0.0 {
                table.widths.insert(ch, width);
                if ch == '中' {
                    table.cjk_width = width;
                }
            }
        }
    }

    table.default_width = table
        .widths
        .get(&'n')
        .copied()
        .or_else(|| table.widths.get(&'M').copied())
        .unwrap_or(font_size * 0.55);
    table
}

fn shape_char_widths(
    font_system: &mut FontSystem,
    text: &str,
    style: TextStyle,
    font_size: f32,
) -> Vec<f32> {
    let chars: Vec<char> = text.chars().collect();
    let mut widths = vec![0.0f32; chars.len()];
    if chars.is_empty() {
        return widths;
    }
    let metrics = Metrics::new(font_size.max(1.0), font_size.max(1.0) * 1.25);
    let mut buffer = Buffer::new_empty(metrics);
    buffer.set_size(font_system, None, None);
    buffer.set_wrap(font_system, Wrap::None);
    buffer.set_text(font_system, text, attrs_for_style(style), Shaping::Basic);
    buffer.shape_until_scroll(font_system, false);

    // Basic shaping emits one glyph per character in source order. When a
    // run splits by fallback the glyphs still stay in order, so collect the
    // advances sequentially; fall back to single-char shaping if the counts
    // ever disagree (e.g. ligature clusters).
    let mut advances = Vec::with_capacity(chars.len());
    for run in buffer.layout_runs() {
        for glyph in run.glyphs {
            advances.push(glyph.w.max(0.0));
        }
    }
    if advances.len() == chars.len() {
        widths.copy_from_slice(&advances);
        return widths;
    }
    for (index, ch) in chars.iter().enumerate() {
        widths[index] = shape_single_char_width(font_system, *ch, style, font_size);
    }
    widths
}

fn shape_single_char_width(
    font_system: &mut FontSystem,
    ch: char,
    style: TextStyle,
    font_size: f32,
) -> f32 {
    let mut encoded = [0u8; 4];
    let text = ch.encode_utf8(&mut encoded);
    let metrics = Metrics::new(font_size.max(1.0), font_size.max(1.0) * 1.25);
    let mut buffer = Buffer::new_empty(metrics);
    buffer.set_size(font_system, None, None);
    buffer.set_wrap(font_system, Wrap::None);
    buffer.set_text(font_system, text, attrs_for_style(style), Shaping::Basic);
    buffer.shape_until_scroll(font_system, false);
    buffer
        .layout_runs()
        .flat_map(|run| run.glyphs.iter())
        .map(|glyph| glyph.w.max(0.0))
        .sum()
}

fn fallback_ascii_width(ch: char, font_size: f32) -> f32 {
    match ch {
        ' ' => font_size * 0.33,
        '\t' => font_size * 1.32,
        'i' | 'l' | 'I' | '1' | '!' | '.' | ',' | '\'' | ':' | ';' | '|' => font_size * 0.28,
        'm' | 'w' | 'M' | 'W' | '@' => font_size * 0.82,
        c if c.is_ascii_uppercase() => font_size * 0.66,
        c if c.is_ascii_digit() => font_size * 0.56,
        c if c.is_ascii_lowercase() => font_size * 0.52,
        c if c.is_ascii_punctuation() => font_size * 0.36,
        _ => font_size * 0.55,
    }
}

#[derive(Debug, Clone)]
struct TextChar {
    ch: char,
    style: TextStyle,
    char_offset: u64,
    width: f32,
}

#[derive(Debug, Clone)]
struct FlowLine {
    kind: LayoutLineKind,
    glyphs: Vec<LayoutGlyph>,
    x: f32,
    width: f32,
    height: f32,
    font_size: f32,
    space_before: f32,
    force_page_break: bool,
    char_offset_start: u64,
    char_offset_end: u64,
}

/// Paginate one chapter (no cancellation).
pub fn paginate_chapter(
    chapter_index: usize,
    blocks: &[SemanticBlock],
    config: &LayoutConfig,
    measurer: &TextMeasurer,
    anchor_offset: Option<u64>,
) -> Vec<PageLayout> {
    paginate_chapter_cancellable(
        chapter_index,
        blocks,
        config,
        measurer,
        anchor_offset,
        &|| false,
    )
    .unwrap_or_default()
}

/// Paginate one chapter, returning `None` if cancellation was requested.
///
/// When `anchor_offset` is present, a page boundary is forced at the exact
/// character offset so that font-size or line-height changes keep the current
/// page start anchored without drift.
pub fn paginate_chapter_cancellable(
    chapter_index: usize,
    blocks: &[SemanticBlock],
    config: &LayoutConfig,
    measurer: &TextMeasurer,
    anchor_offset: Option<u64>,
    cancel: &dyn Fn() -> bool,
) -> Option<Vec<PageLayout>> {
    let flow = build_flow_lines(blocks, config, measurer, anchor_offset, cancel)?;
    if cancel() {
        return None;
    }
    let mut pages = pack_pages(chapter_index, flow, config);
    if pages.is_empty() {
        let fallback = blocks.first().map(|block| block.char_offset()).unwrap_or(0);
        pages.push(PageLayout {
            chapter_index,
            page_index: 0,
            char_offset_start: fallback,
            char_offset_end: fallback + 1,
            width: config.content_width(),
            height: config.content_height(),
            lines: Vec::new(),
        });
    }
    for (index, page) in pages.iter_mut().enumerate() {
        page.page_index = index;
    }
    Some(pages)
}

fn build_flow_lines(
    blocks: &[SemanticBlock],
    config: &LayoutConfig,
    measurer: &TextMeasurer,
    anchor_offset: Option<u64>,
    cancel: &dyn Fn() -> bool,
) -> Option<Vec<FlowLine>> {
    let base_size = config.font_size.max(1.0);
    let mut flow: Vec<FlowLine> = Vec::new();

    for block in blocks {
        if cancel() {
            return None;
        }
        let first_new_index = flow.len();
        let block_gap = if flow.is_empty() {
            0.0
        } else {
            base_size * match block {
                SemanticBlock::Heading { level, .. } => match level {
                    1 => 0.9,
                    2 => 0.75,
                    _ => 0.6,
                },
                SemanticBlock::Blockquote { .. } => 0.5,
                SemanticBlock::CodeBlock { .. } => 0.55,
                SemanticBlock::Image { .. } => 0.7,
                SemanticBlock::Divider { .. } => 0.5,
                SemanticBlock::Paragraph { .. } => 0.35,
            }
        };

        match block {
            SemanticBlock::Heading {
                level,
                spans,
                char_offset,
                ..
            } => {
                let font_size = base_size * heading_scale(*level);
                let base_style = TextStyle {
                    bold: true,
                    ..TextStyle::default()
                };
                let chars = collect_inline_chars(spans, base_style, font_size, measurer);
                let force = anchor_offset == Some(*char_offset);
                append_inline_block(
                    &mut flow,
                    &chars,
                    config,
                    font_size,
                    0.0,
                    0.0,
                    force,
                    anchor_offset,
                );
            }
            SemanticBlock::Paragraph {
                spans, char_offset, ..
            } => {
                let base_style = TextStyle::default();
                let first_line_indent = spans
                    .first()
                    .map(|span| span.style.first_line_indent)
                    .unwrap_or(false);
                let chars = collect_inline_chars(spans, base_style, base_size, measurer);
                let force = anchor_offset == Some(*char_offset);
                append_inline_block(
                    &mut flow,
                    &chars,
                    config,
                    base_size,
                    0.0,
                    if first_line_indent { base_size * 2.0 } else { 0.0 },
                    force,
                    anchor_offset,
                );
            }
            SemanticBlock::Blockquote {
                spans, char_offset, ..
            } => {
                let base_style = TextStyle::default();
                let first_line_indent = spans
                    .first()
                    .map(|span| span.style.first_line_indent)
                    .unwrap_or(false);
                let chars = collect_inline_chars(spans, base_style, base_size, measurer);
                let force = anchor_offset == Some(*char_offset);
                append_inline_block(
                    &mut flow,
                    &chars,
                    config,
                    base_size,
                    base_size * 1.5,
                    if first_line_indent { base_size * 2.0 } else { 0.0 },
                    force,
                    anchor_offset,
                );
            }
            SemanticBlock::CodeBlock {
                text,
                char_offset,
                ..
            } => {
                let font_size = base_size * 0.9;
                let code_style = TextStyle {
                    code: true,
                    ..TextStyle::default()
                };
                let chars = collect_code_chars(text, *char_offset, code_style, font_size, measurer);
                let force = anchor_offset == Some(*char_offset);
                append_code_block(
                    &mut flow,
                    &chars,
                    config,
                    font_size,
                    force,
                    anchor_offset,
                );
            }
            SemanticBlock::Image { src, char_offset, .. } => {
                let force = anchor_offset == Some(*char_offset);
                flow.push(FlowLine {
                    kind: LayoutLineKind::Image { src: src.clone() },
                    glyphs: Vec::new(),
                    x: 0.0,
                    width: config.content_width(),
                    height: config.image_height.max(1.0),
                    font_size: base_size,
                    space_before: 0.0,
                    force_page_break: force,
                    char_offset_start: *char_offset,
                    char_offset_end: *char_offset + 1,
                });
            }
            SemanticBlock::Divider { char_offset, .. } => {
                let force = anchor_offset == Some(*char_offset);
                flow.push(FlowLine {
                    kind: LayoutLineKind::Divider,
                    glyphs: Vec::new(),
                    x: 0.0,
                    width: config.content_width(),
                    height: config.divider_height.max(1.0),
                    font_size: base_size,
                    space_before: 0.0,
                    force_page_break: force,
                    char_offset_start: *char_offset,
                    char_offset_end: *char_offset + 1,
                });
            }
        }

        if let Some(first) = flow.get_mut(first_new_index) {
            first.space_before = block_gap;
        }
    }

    Some(flow)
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

fn collect_inline_chars(
    spans: &[TextSpan],
    base_style: TextStyle,
    font_size: f32,
    measurer: &TextMeasurer,
) -> Vec<TextChar> {
    let mut out = Vec::new();
    for span in spans {
        let mut style = span.style;
        style.bold |= base_style.bold;
        style.italic |= base_style.italic;
        style.code |= base_style.code;
        let widths = measurer.measure_chars(&span.text, style, font_size);
        for (index, ch) in span.text.chars().enumerate() {
            let width = if ch == '\n' || ch == '\r' {
                0.0
            } else {
                widths.get(index).copied().unwrap_or(font_size)
            };
            out.push(TextChar {
                ch,
                style,
                char_offset: span.char_offset + index as u64,
                width,
            });
        }
    }
    out
}

fn collect_code_chars(
    text: &str,
    base_offset: u64,
    style: TextStyle,
    font_size: f32,
    measurer: &TextMeasurer,
) -> Vec<TextChar> {
    let widths = measurer.measure_chars(text, style, font_size);
    text.chars()
        .enumerate()
        .map(|(index, ch)| TextChar {
            ch,
            style,
            char_offset: base_offset + index as u64,
            width: if ch == '\n' || ch == '\r' {
                0.0
            } else {
                widths.get(index).copied().unwrap_or(font_size * 0.6)
            },
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn append_inline_block(
    flow: &mut Vec<FlowLine>,
    chars: &[TextChar],
    config: &LayoutConfig,
    font_size: f32,
    left_indent: f32,
    first_line_indent: f32,
    mut force_break_first: bool,
    anchor_offset: Option<u64>,
) {
    if chars.is_empty() {
        return;
    }
    let mut first_part: &[TextChar] = chars;
    let mut second_part: Option<&[TextChar]> = None;
    if let Some(anchor) = anchor_offset {
        if let Some(position) = chars.iter().position(|item| item.char_offset == anchor) {
            if position == 0 {
                force_break_first = true;
            } else {
                first_part = &chars[..position];
                second_part = Some(&chars[position..]);
            }
        }
    }
    append_inline_run(
        flow,
        first_part,
        config,
        font_size,
        left_indent,
        first_line_indent,
        force_break_first,
    );
    if let Some(second) = second_part {
        append_inline_run(
            flow,
            second,
            config,
            font_size,
            left_indent,
            0.0,
            true,
        );
    }
}

fn append_inline_run(
    flow: &mut Vec<FlowLine>,
    chars: &[TextChar],
    config: &LayoutConfig,
    font_size: f32,
    left_indent: f32,
    first_line_indent: f32,
    force_break_first: bool,
) {
    // Split on explicit line breaks (e.g. `<br>`) while preserving offsets.
    let mut segment_start = 0usize;
    let mut first_segment = true;
    let mut pending_force = force_break_first;
    let source = chars;
    for index in 0..=source.len() {
        let at_end = index == source.len();
        let is_break = at_end || source[index].ch == '\n' || source[index].ch == '\r';
        if !is_break {
            continue;
        }
        if index > segment_start {
            let segment = &source[segment_start..index];
            let indent = if first_segment {
                first_line_indent
            } else {
                0.0
            };
            let lines = wrap_text_run(
                segment,
                config,
                font_size,
                left_indent,
                indent,
                pending_force,
                false,
            );
            if !lines.is_empty() {
                pending_force = false;
                flow.extend(lines);
            }
        }
        segment_start = index + 1;
        first_segment = false;
    }
}

fn wrap_text_run(
    chars: &[TextChar],
    config: &LayoutConfig,
    font_size: f32,
    left_indent: f32,
    first_line_indent: f32,
    force_break_first: bool,
    code_mode: bool,
) -> Vec<FlowLine> {
    if chars.is_empty() {
        return Vec::new();
    }
    let char_values: Vec<char> = chars.iter().map(|item| item.ch).collect();
    let count = chars.len();
    let content_width = config.content_width();
    let line_height = font_size * config.line_height_multiplier;
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut first_line = true;
    let mut pending_force = force_break_first;

    while start < count {
        let indent = left_indent + if first_line { first_line_indent } else { 0.0 };
        if !code_mode {
            // Normal prose never starts a line with ASCII spaces.
            while start < count && chars[start].ch == ' ' {
                // Advance start; preserve first-line state for force/indent.
                if start + 1 >= count {
                    start = count;
                    break;
                }
                start += 1;
            }
            if start >= count {
                break;
            }
        }
        let avail = (content_width - indent).max(1.0);
        let line_start = start;

        let mut fit_end = line_start;
        let mut width = 0.0f32;
        let mut prev: Option<char> = None;
        while fit_end < count {
            let ch = chars[fit_end].ch;
            let base = chars[fit_end].width;
            let (glyph_width, spacing) = glyph_metrics(prev, ch, base, font_size, code_mode);
            let advance = glyph_width + spacing;
            if width + advance > avail + 0.001 && fit_end > line_start {
                break;
            }
            width += advance;
            prev = Some(ch);
            fit_end += 1;
        }
        if fit_end == line_start {
            fit_end = (line_start + 1).min(count);
        }

        let mut candidate = fit_end;
        if !code_mode
            && candidate < count
            && !cjk_rules::is_break_opportunity_between(chars[candidate - 1].ch, chars[candidate].ch)
        {
            let mut found = None;
            for pos in (line_start + 1..candidate).rev() {
                if cjk_rules::is_break_opportunity_between(chars[pos - 1].ch, chars[pos].ch) {
                    found = Some(pos);
                    break;
                }
            }
            if let Some(pos) = found {
                candidate = pos;
            }
        }

        let break_end = if code_mode {
            candidate.max(line_start + 1).min(count)
        } else {
            cjk_rules::adjust_break_index(&char_values, line_start, candidate)
                .max(line_start + 1)
                .min(count)
        };

        let mut glyph_end = break_end;
        if !code_mode {
            while glyph_end > line_start && chars[glyph_end - 1].ch == ' ' {
                glyph_end -= 1;
            }
        }
        if glyph_end == line_start {
            start = break_end;
            first_line = false;
            continue;
        }

        let mut glyphs = Vec::with_capacity(glyph_end - line_start);
        let mut x = 0.0f32;
        let mut prev: Option<char> = None;
        for item in chars.iter().take(glyph_end).skip(line_start) {
            let (glyph_width, spacing) =
                glyph_metrics(prev, item.ch, item.width, font_size, code_mode);
            glyphs.push(LayoutGlyph {
                ch: item.ch,
                char_offset: item.char_offset,
                x: x + spacing,
                width: glyph_width,
                style: item.style,
                font_size,
            });
            x += spacing + glyph_width;
            prev = Some(item.ch);
        }
        let char_offset_start = glyphs.first().map(|glyph| glyph.char_offset).unwrap_or(0);
        let char_offset_end = glyphs
            .last()
            .map(|glyph| glyph.char_offset + 1)
            .unwrap_or(char_offset_start + 1);
        lines.push(FlowLine {
            kind: LayoutLineKind::Text,
            glyphs,
            x: indent,
            width: x,
            height: line_height,
            font_size,
            space_before: 0.0,
            force_page_break: first_line && pending_force,
            char_offset_start,
            char_offset_end,
        });
        if first_line && pending_force {
            pending_force = false;
        }
        start = break_end;
        first_line = false;
    }
    lines
}

fn glyph_metrics(
    prev: Option<char>,
    current: char,
    base_width: f32,
    font_size: f32,
    code_mode: bool,
) -> (f32, f32) {
    if code_mode {
        return (base_width, 0.0);
    }
    let spacing = match prev {
        Some(previous) if cjk_rules::needs_quarter_space(previous, current) => {
            cjk_rules::QUARTER_SPACE_EM * font_size
        }
        _ => 0.0,
    };
    let width = match prev {
        Some(previous) if cjk_rules::should_compress_punctuation(previous, current) => {
            base_width * cjk_rules::PUNCTUATION_COMPRESSION_RATIO
        }
        _ => base_width,
    };
    (width, spacing)
}

fn append_code_block(
    flow: &mut Vec<FlowLine>,
    chars: &[TextChar],
    config: &LayoutConfig,
    font_size: f32,
    force_break_first: bool,
    anchor_offset: Option<u64>,
) {
    if chars.is_empty() {
        return;
    }
    let mut first_part: &[TextChar] = chars;
    let mut second_part: Option<&[TextChar]> = None;
    let mut first_force = force_break_first;
    if let Some(anchor) = anchor_offset {
        if let Some(position) = chars.iter().position(|item| item.char_offset == anchor) {
            if position == 0 {
                first_force = true;
            } else {
                first_part = &chars[..position];
                second_part = Some(&chars[position..]);
            }
        }
    }
    append_code_run(flow, first_part, config, font_size, first_force);
    if let Some(second) = second_part {
        append_code_run(flow, second, config, font_size, true);
    }
}

fn append_code_run(
    flow: &mut Vec<FlowLine>,
    chars: &[TextChar],
    config: &LayoutConfig,
    font_size: f32,
    force_break_first: bool,
) {
    let mut line_start = 0usize;
    let mut first_line = true;
    let mut pending_force = force_break_first;
    for index in 0..=chars.len() {
        let at_end = index == chars.len();
        let is_newline = at_end || chars[index].ch == '\n' || chars[index].ch == '\r';
        if !is_newline {
            continue;
        }
        if index > line_start {
            let mut lines = wrap_text_run(
                &chars[line_start..index],
                config,
                font_size,
                0.0,
                0.0,
                pending_force,
                true,
            );
            if !lines.is_empty() {
                pending_force = false;
                if first_line {
                    // Preserve explicit leading/trailing spaces in code mode:
                    // wrap_text_run already skips nothing when code_mode=true.
                    first_line = false;
                }
                flow.append(&mut lines);
            }
        }
        line_start = index + 1;
    }
}

fn pack_pages(chapter_index: usize, flow: Vec<FlowLine>, config: &LayoutConfig) -> Vec<PageLayout> {
    let content_width = config.content_width();
    let content_height = config.content_height();
    let mut pages: Vec<PageLayout> = Vec::new();
    let mut lines: Vec<LayoutLine> = Vec::new();
    let mut y = 0.0f32;

    for flow_line in flow {
        let gap_before = if lines.is_empty() {
            0.0
        } else {
            flow_line.space_before
        };
        let required = gap_before + flow_line.height;
        if !lines.is_empty() && (flow_line.force_page_break || y + required > content_height + 0.01)
        {
            let page_index = pages.len();
            let start = lines
                .first()
                .map(|line| line.char_offset_start)
                .unwrap_or(0);
            let end = lines
                .last()
                .map(|line| line.char_offset_end)
                .unwrap_or(start + 1);
            pages.push(PageLayout {
                chapter_index,
                page_index,
                char_offset_start: start,
                char_offset_end: end,
                width: content_width,
                height: content_height,
                lines: std::mem::take(&mut lines),
            });
            y = 0.0;
        }
        let gap = if lines.is_empty() {
            0.0
        } else {
            flow_line.space_before
        };
        let line_y = y + gap;
        lines.push(LayoutLine {
            kind: flow_line.kind,
            glyphs: flow_line.glyphs,
            x: flow_line.x,
            y: line_y,
            width: flow_line.width,
            height: flow_line.height,
            font_size: flow_line.font_size,
            char_offset_start: flow_line.char_offset_start,
            char_offset_end: flow_line.char_offset_end,
        });
        y = line_y + flow_line.height;
    }

    if !lines.is_empty() {
        let page_index = pages.len();
        let start = lines
            .first()
            .map(|line| line.char_offset_start)
            .unwrap_or(0);
        let end = lines
            .last()
            .map(|line| line.char_offset_end)
            .unwrap_or(start + 1);
        pages.push(PageLayout {
            chapter_index,
            page_index,
            char_offset_start: start,
            char_offset_end: end,
            width: content_width,
            height: content_height,
            lines,
        });
    }
    pages
}

/// Convenience helper returning the page containing a given character offset.
pub fn find_page_for_offset(pages: &[PageLayout], offset: u64) -> Option<usize> {
    if pages.is_empty() {
        return None;
    }
    if let Some(index) = pages
        .iter()
        .position(|page| page.char_offset_start == offset)
    {
        return Some(index);
    }
    if let Some(index) = pages.iter().position(|page| page.contains_offset(offset)) {
        return Some(index);
    }
    Some(pages.len() - 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sanitizer::{SemanticBlock, TextSpan, TextStyle};

    fn paragraph_block(text: &str, offset: u64) -> SemanticBlock {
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

    #[test]
    fn system_font_directory_is_prioritised() {
        assert!(SYSTEM_FONT_DIRS.contains(&"/system/fonts"));
    }

    #[test]
    fn text_measurer_shapes_system_fonts_and_caches_widths() {
        let measurer = TextMeasurer::shared();
        let cjk = measurer.width('中', TextStyle::default(), 20.0);
        let latin = measurer.width('A', TextStyle::default(), 20.0);
        assert!(cjk > 0.0);
        assert!(latin > 0.0);
        assert!(cjk >= latin * 0.8);
        // Repeated lookups hit the cached catalog.
        assert_eq!(cjk, measurer.width('中', TextStyle::default(), 20.0));
    }

    #[test]
    fn mixed_cjk_latin_has_quarter_space_breathing() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(400.0, 600.0, 20.0);
        let block = paragraph_block("中文English测试", 0);
        let pages = paginate_chapter(0, &[block], &config, &measurer, None);
        let line = &pages[0].lines[0];
        let glyphs = &line.glyphs;
        let find = |ch: char| glyphs.iter().find(|glyph| glyph.ch == ch).unwrap();
        let zhong = find('中');
        let wen = find('文');
        let e = find('E');
        let n = find('n');
        let h = find('h');
        let c = find('测');
        let gap_before_e = e.x - (wen.x + wen.width);
        assert!(
            (gap_before_e - 0.25 * 20.0).abs() < 0.05,
            "expected quarter-em gap, got {gap_before_e}"
        );
        assert!(
            (n.x - (e.x + e.width)).abs() < 0.05,
            "Latin letters must not get CJK spacing"
        );
        let gap_before_c = c.x - (h.x + h.width);
        assert!(
            (gap_before_c - 0.25 * 20.0).abs() < 0.05,
            "expected quarter-em gap after Latin, got {gap_before_c}"
        );
        assert!((zhong.x - 0.0).abs() < 0.05);
    }

    #[test]
    fn consecutive_fullwidth_punctuation_is_squeezed() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(300.0, 600.0, 20.0);
        let block = paragraph_block("好！！！", 0);
        let pages = paginate_chapter(0, &[block], &config, &measurer, None);
        let glyphs = &pages[0].lines[0].glyphs;
        assert_eq!(glyphs.len(), 4);
        let first = &glyphs[1];
        let second = &glyphs[2];
        let third = &glyphs[3];
        assert!(first.width > second.width);
        assert!(
            (second.width / first.width - 0.5).abs() < 0.05,
            "second punctuation should be half width: {} vs {}",
            second.width,
            first.width
        );
        assert!((third.width - second.width).abs() < 0.05);
        assert!((second.x - (first.x + first.width)).abs() < 0.05);
    }

    #[test]
    fn wraps_long_chinese_text_without_line_start_prohibited_punctuation() {
        let measurer = TextMeasurer::shared();
        let text = "春眠不觉晓，处处闻啼鸟。夜来风雨声，花落知多少！黄河远上白云间，一片孤城万仞山。羌笛何须怨杨柳，春风不度玉门关。白日依山尽，黄河入海流。欲穷千里目，更上一层楼。床前明月光，疑是地上霜。举头望明月，低头思故乡。锄禾日当午，汗滴禾下土。谁知盘中餐，粒粒皆辛苦。（天地玄黄，宇宙洪荒。）「日月盈昃，辰宿列张。」“寒来暑往，秋收冬藏。”闰余成岁，律吕调阳。";
        let mut blocks = Vec::new();
        let mut offset = 0u64;
        // Repeat in multiple paragraphs to trigger many wrap points.
        for _ in 0..12 {
            let block = paragraph_block(text, offset);
            offset += text.chars().count() as u64 + 1;
            blocks.push(block);
        }
        for font_size in [14.0, 18.0, 24.0, 30.0] {
            let config = LayoutConfig::new(220.0, 480.0, font_size);
            let pages = paginate_chapter(0, &blocks, &config, &measurer, None);
            assert!(!pages.is_empty());
            for page in &pages {
                for line in &page.lines {
                    if let Some(first) = line.first_glyph_char() {
                        assert!(
                            !cjk_rules::is_line_start_prohibited(first),
                            "font_size={font_size} line starts with forbidden {first:?}: {:?}",
                            line.text()
                        );
                    }
                    if let Some(last) = line.glyphs.last().map(|glyph| glyph.ch) {
                        assert!(
                            !cjk_rules::is_line_end_prohibited(last),
                            "font_size={font_size} line ends with forbidden {last:?}: {:?}",
                            line.text()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn anchor_force_breaks_page_at_exact_character_offset() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(180.0, 160.0, 18.0);
        let text = "一二三四五六七八九十，一二三四五六七八九十。一二三四五六七八九十，一二三四五六七八九十。一二三四五六七八九十，一二三四五六七八九十。一二三四五六七八九十，一二三四五六七八九十。";
        let block = paragraph_block(text, 100);
        let pages = paginate_chapter(0, &[block], &config, &measurer, None);
        assert!(pages.len() > 1);
        let anchor = pages[1].char_offset_start;
        let anchored = paginate_chapter(0, &[paragraph_block(text, 100)], &config, &measurer, Some(anchor));
        let page = anchored
            .iter()
            .find(|page| page.char_offset_start == anchor)
            .expect("anchor page must start exactly at anchor offset");
        assert!(!page.lines.is_empty());
        assert_eq!(page.lines[0].char_offset_start, anchor);
    }

    #[test]
    fn code_block_preserves_newlines_and_characters() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(260.0, 400.0, 18.0);
        let block = SemanticBlock::CodeBlock {
            text: "fn main() {\n    println!(\"hi\");\n}".to_string(),
            char_offset: 5,
            char_len: 40,
        };
        let pages = paginate_chapter(0, &[block], &config, &measurer, None);
        let text = pages[0].text();
        assert!(text.contains("fn main() {"));
        assert!(text.contains("    println!(\"hi\");"));
        assert!(text.contains("}"));
    }
}
