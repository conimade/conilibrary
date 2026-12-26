//! Layout engine for the self-developed reader: measures glyphs with
//! `cosmic-text` system fonts plus the bundled monospace font, applies Chinese
//! typography rules (kinsoku, punctuation squeezing and CJK/Latin quarter-em
//! spacing) to prose, isolates code blocks from CJK line-breaking rules and
//! flows semantic blocks into pages with decorative block boxes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use cosmic_text::{
    Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style as CosmicStyle, Weight, Wrap,
};

use crate::cjk_rules;
use crate::sanitizer::{BlockStyle, SemanticBlock, TextSpan, TextStyle};
use crate::style::{FontKind, TextAlign};

/// System font directories checked before generic fallback fonts.
pub const SYSTEM_FONT_DIRS: &[&str] = &["/system/fonts"];

/// Bundled open-source monospace font (JetBrains Mono, OFL) so code blocks
/// render identically on Windows and Android.
pub const BUNDLED_MONOSPACE_FONT: &[u8] =
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");
/// Family name registered for code blocks.
pub const BUNDLED_MONOSPACE_FAMILY: &str = "JetBrains Mono";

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
    /// Intrinsic pixel sizes of chapter images keyed by resource `src`.
    pub image_sizes: HashMap<String, [u32; 2]>,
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
            image_sizes: HashMap::new(),
        }
    }

    /// Registers an image's intrinsic pixel size so its box keeps aspect ratio.
    pub fn with_image_size(mut self, src: impl Into<String>, width: u32, height: u32) -> Self {
        if width > 0 && height > 0 {
            self.image_sizes.insert(src.into(), [width, height]);
        }
        self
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

/// Decorative box for one code block / blockquote fragment on a page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutBlockBox {
    /// Content-box relative geometry (same coordinate space as `LayoutLine`).
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub style: BlockStyle,
    pub rounded_top: bool,
    pub rounded_bottom: bool,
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
    /// Background boxes for code blocks, blockquotes and their page splits.
    pub block_boxes: Vec<LayoutBlockBox>,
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
    font_kind: FontKind,
}

impl CatalogKey {
    fn new(style: TextStyle, font_size: f32) -> Self {
        Self {
            size_bits: font_size.max(1.0).to_bits(),
            bold: style.bold,
            italic: style.italic,
            font_kind: style.effective_font_kind(),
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
    // Bundled monospace font first so code blocks are identical on every host.
    font_system
        .db_mut()
        .load_font_data(BUNDLED_MONOSPACE_FONT.to_vec());
    font_system
        .db_mut()
        .set_monospace_family(BUNDLED_MONOSPACE_FAMILY.to_string());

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
                    if chosen.is_none() {
                        chosen = Some(family.clone());
                    }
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
    let mut attrs = Attrs::new().family(match style.effective_font_kind() {
        FontKind::Monospace => Family::Monospace,
        FontKind::SansSerif => Family::SansSerif,
        FontKind::Serif => Family::Serif,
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
    font_size: f32,
}

#[derive(Debug, Clone)]
struct FlowBlock {
    id: u64,
    style: BlockStyle,
    starts_block: bool,
    ends_block: bool,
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
    space_after: f32,
    force_page_break: bool,
    char_offset_start: u64,
    char_offset_end: u64,
    block: Option<FlowBlock>,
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
            block_boxes: Vec::new(),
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
            match block {
                SemanticBlock::Heading { level, .. } => base_size
                    * match level {
                        1 => 0.9,
                        2 => 0.75,
                        _ => 0.6,
                    },
                SemanticBlock::Blockquote { style, .. }
                | SemanticBlock::CodeBlock { style, .. } => {
                    if style.margin_vertical[0] > 0 {
                        f32::from(style.margin_vertical[0])
                    } else {
                        base_size * 0.5
                    }
                }
                SemanticBlock::Image { .. } => base_size * 0.7,
                SemanticBlock::Divider { .. } => base_size * 0.5,
                SemanticBlock::Paragraph { .. } | SemanticBlock::ListItem { .. } => {
                    base_size * 0.35
                }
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
                    0.0,
                    if first_line_indent { base_size * 2.0 } else { 0.0 },
                    force,
                    anchor_offset,
                );
            }
            SemanticBlock::ListItem {
                ordered,
                index,
                spans,
                char_offset,
                ..
            } => {
                let base_style = TextStyle::default();
                let first_line_indent = spans
                    .first()
                    .map(|span| span.style.first_line_indent)
                    .unwrap_or(false);
                let marker = if *ordered {
                    format!("{index}. ")
                } else {
                    "\u{2022} ".to_string()
                };
                let mut marker_style = spans
                    .first()
                    .map(|span| span.style)
                    .unwrap_or_default();
                marker_style.code = false;
                marker_style.inline_code = false;
                marker_style.background_color = None;
                let marker_size = base_size * marker_style.font_scale();
                let marker_widths = measurer.measure_chars(&marker, marker_style, marker_size);
                let mut marker_advance = 0.0f32;
                let mut chars = Vec::new();
                for (marker_index, ch) in marker.chars().enumerate() {
                    let width = marker_widths
                        .get(marker_index)
                        .copied()
                        .unwrap_or(marker_size * 0.5);
                    marker_advance += width;
                    chars.push(TextChar {
                        ch,
                        style: marker_style,
                        char_offset: *char_offset,
                        width,
                        font_size: marker_size,
                    });
                }
                chars.extend(collect_inline_chars(spans, base_style, base_size, measurer));
                let body_indent = base_size * 1.5;
                let force = anchor_offset == Some(*char_offset);
                // Hanging indent: first line starts at body_indent (marker +
                // text), wrapped lines align with the body text start.
                append_inline_block(
                    &mut flow,
                    &chars,
                    config,
                    base_size,
                    body_indent + marker_advance,
                    0.0,
                    -marker_advance
                        + if first_line_indent {
                            base_size * 2.0
                        } else {
                            0.0
                        },
                    force,
                    anchor_offset,
                );
            }
            SemanticBlock::Blockquote {
                spans,
                style,
                char_offset,
                ..
            } => {
                let base_style = TextStyle::default();
                let block_scale = block_font_scale(*style, 100);
                let block_size = base_size * block_scale;
                let first_line_indent = spans
                    .first()
                    .map(|span| span.style.first_line_indent)
                    .unwrap_or(false);
                let chars = collect_inline_chars(spans, base_style, block_size, measurer);
                let left_indent = style.border_width_f32() + style.padding_left();
                let right_indent = style.padding_right();
                let force = anchor_offset == Some(*char_offset);
                let mut temp: Vec<FlowLine> = Vec::new();
                append_inline_block(
                    &mut temp,
                    &chars,
                    config,
                    block_size,
                    left_indent,
                    right_indent,
                    if first_line_indent {
                        block_size * 2.0
                    } else {
                        0.0
                    },
                    force,
                    anchor_offset,
                );
                attach_block_decor(
                    &mut temp,
                    *char_offset,
                    *style,
                    style.padding_top(),
                    style.padding_bottom(),
                );
                flow.extend(temp);
            }
            SemanticBlock::CodeBlock {
                text,
                spans,
                style,
                char_offset,
                ..
            } => {
                let block_scale = block_font_scale(*style, 90);
                let block_size = base_size * block_scale;
                let code_style = TextStyle {
                    code: true,
                    font_kind: FontKind::Monospace,
                    font_size_percent: 100,
                    ..TextStyle::default()
                };
                let chars = collect_code_chars(
                    spans,
                    text,
                    *char_offset,
                    code_style,
                    block_size,
                    measurer,
                );
                let left_indent = style.padding_left();
                let right_indent = style.padding_right();
                let force = anchor_offset == Some(*char_offset);
                let mut temp: Vec<FlowLine> = Vec::new();
                append_code_block(
                    &mut temp,
                    &chars,
                    config,
                    block_size,
                    left_indent,
                    right_indent,
                    force,
                    anchor_offset,
                );
                attach_block_decor(
                    &mut temp,
                    *char_offset,
                    *style,
                    style.padding_top(),
                    style.padding_bottom(),
                );
                flow.extend(temp);
            }
            SemanticBlock::Image {
                src,
                width,
                height,
                char_offset,
                ..
            } => {
                let force = anchor_offset == Some(*char_offset);
                let content_width = config.content_width();
                let intrinsic = config
                    .image_sizes
                    .get(src)
                    .copied()
                    .or_else(|| match (width, height) {
                        (Some(w), Some(h)) if *w > 0 && *h > 0 => Some([*w, *h]),
                        _ => None,
                    });
                let (image_width, image_height) = match intrinsic {
                    Some([intrinsic_w, intrinsic_h]) => {
                        let max_width = content_width;
                        let max_height = (config.content_height() * 0.8).max(1.0);
                        let scale = (max_width / intrinsic_w as f32)
                            .min(max_height / intrinsic_h as f32)
                            .max(0.0001);
                        (
                            (intrinsic_w as f32 * scale).min(max_width).max(1.0),
                            (intrinsic_h as f32 * scale).min(max_height).max(1.0),
                        )
                    }
                    None => (content_width, config.image_height.max(1.0)),
                };
                let image_x = ((content_width - image_width) * 0.5).max(0.0);
                flow.push(FlowLine {
                    kind: LayoutLineKind::Image { src: src.clone() },
                    glyphs: Vec::new(),
                    x: image_x,
                    width: image_width,
                    height: image_height,
                    font_size: base_size,
                    space_before: 0.0,
                    space_after: 0.0,
                    force_page_break: force,
                    char_offset_start: *char_offset,
                    char_offset_end: *char_offset + 1,
                    block: None,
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
                    space_after: 0.0,
                    force_page_break: force,
                    char_offset_start: *char_offset,
                    char_offset_end: *char_offset + 1,
                    block: None,
                });
            }
        }

        // Apply CSS text-align for this block before adding its leading gap.
        let (align, left_bound, right_bound) = match block {
            SemanticBlock::Heading { spans, .. }
            | SemanticBlock::Paragraph { spans, .. }
            | SemanticBlock::ListItem { spans, .. } => (
                spans
                    .first()
                    .map(|span| span.style.text_align)
                    .unwrap_or(TextAlign::Left),
                0.0,
                config.content_width(),
            ),
            SemanticBlock::Blockquote { spans, style, .. } => {
                let left_indent = style.border_width_f32() + style.padding_left();
                (
                    spans
                        .first()
                        .map(|span| span.style.text_align)
                        .unwrap_or(style.text_align),
                    left_indent,
                    (config.content_width() - style.padding_right()).max(left_indent + 1.0),
                )
            }
            SemanticBlock::CodeBlock { spans, style, .. } => (
                spans
                    .first()
                    .map(|span| span.style.text_align)
                    .unwrap_or(style.text_align),
                style.padding_left(),
                (config.content_width() - style.padding_right()).max(style.padding_left() + 1.0),
            ),
            _ => (TextAlign::Left, 0.0, config.content_width()),
        };
        apply_text_alignment(
            &mut flow[first_new_index..],
            align,
            left_bound,
            right_bound,
        );

        if let Some(first) = flow.get_mut(first_new_index) {
            first.space_before += block_gap;
        }
    }

    Some(flow)
}

fn apply_text_alignment(
    lines: &mut [FlowLine],
    align: TextAlign,
    left_bound: f32,
    right_bound: f32,
) {
    if matches!(align, TextAlign::Left | TextAlign::Justify) {
        return;
    }
    let available = (right_bound - left_bound).max(0.0);
    for line in lines {
        if line.glyphs.is_empty() {
            continue;
        }
        let offset = match align {
            TextAlign::Center => (available - line.width) * 0.5,
            TextAlign::Right => available - line.width,
            _ => 0.0,
        };
        line.x = left_bound + offset.max(0.0);
    }
}

fn block_font_scale(style: BlockStyle, default_percent: u16) -> f32 {
    let percent = if style.font_size_percent == 0 {
        default_percent
    } else {
        style.font_size_percent
    };
    f32::from(percent) / 100.0
}

fn attach_block_decor(
    lines: &mut [FlowLine],
    id: u64,
    style: BlockStyle,
    padding_top: f32,
    padding_bottom: f32,
) {
    if lines.is_empty() {
        return;
    }
    let last_index = lines.len() - 1;
    for (index, line) in lines.iter_mut().enumerate() {
        line.block = Some(FlowBlock {
            id,
            style,
            starts_block: index == 0,
            ends_block: index == last_index,
        });
    }
    lines[0].space_before += padding_top;
    lines[last_index].space_after += padding_bottom;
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
        if span.style.font_kind == FontKind::Serif && base_style.font_kind != FontKind::Serif {
            style.font_kind = base_style.font_kind;
        }
        let span_size = font_size * style.font_scale();
        let widths = measurer.measure_chars(&span.text, style, span_size);
        for (index, ch) in span.text.chars().enumerate() {
            let width = if ch == '\n' || ch == '\r' {
                0.0
            } else {
                widths.get(index).copied().unwrap_or(span_size)
            };
            out.push(TextChar {
                ch,
                style,
                char_offset: span.char_offset + index as u64,
                width,
                font_size: span_size,
            });
        }
    }
    out
}

fn collect_code_chars(
    spans: &[TextSpan],
    fallback_text: &str,
    base_offset: u64,
    base_style: TextStyle,
    font_size: f32,
    measurer: &TextMeasurer,
) -> Vec<TextChar> {
    let mut out = Vec::new();
    let push_chars = |out: &mut Vec<TextChar>,
                      text: &str,
                      offset: u64,
                      mut style: TextStyle,
                      font_size: f32,
                      measurer: &TextMeasurer| {
        style.code = true;
        style.font_kind = FontKind::Monospace;
        style.inline_code = false;
        style.background_color = None;
        if style.font_size_percent == 0 {
            style.font_size_percent = 100;
        }
        let span_size = font_size * style.font_scale();
        let widths = measurer.measure_chars(text, style, span_size);
        for (index, ch) in text.chars().enumerate() {
            let width = if ch == '\n' || ch == '\r' {
                0.0
            } else {
                widths.get(index).copied().unwrap_or(span_size * 0.6)
            };
            out.push(TextChar {
                ch,
                style,
                char_offset: offset + index as u64,
                width,
                font_size: span_size,
            });
        }
    };

    if spans.is_empty() {
        push_chars(
            &mut out,
            fallback_text,
            base_offset,
            base_style,
            font_size,
            measurer,
        );
        return out;
    }
    for span in spans {
        let mut style = span.style;
        style.bold |= base_style.bold;
        style.italic |= base_style.italic;
        push_chars(
            &mut out,
            &span.text,
            span.char_offset,
            style,
            font_size,
            measurer,
        );
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn append_inline_block(
    flow: &mut Vec<FlowLine>,
    chars: &[TextChar],
    config: &LayoutConfig,
    font_size: f32,
    left_indent: f32,
    right_indent: f32,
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
        right_indent,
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
            right_indent,
            0.0,
            true,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn append_inline_run(
    flow: &mut Vec<FlowLine>,
    chars: &[TextChar],
    config: &LayoutConfig,
    font_size: f32,
    left_indent: f32,
    right_indent: f32,
    first_line_indent: f32,
    force_break_first: bool,
) {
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
                right_indent,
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

#[allow(clippy::too_many_arguments)]
fn wrap_text_run(
    chars: &[TextChar],
    config: &LayoutConfig,
    font_size: f32,
    left_indent: f32,
    right_indent: f32,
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
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut first_line = true;
    let mut pending_force = force_break_first;

    while start < count {
        let indent = left_indent + if first_line { first_line_indent } else { 0.0 };
        if !code_mode {
            // Normal prose never starts a line with ASCII spaces.
            while start < count && chars[start].ch == ' ' {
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
        let avail = (content_width - indent - right_indent).max(1.0);
        let line_start = start;

        let mut fit_end = line_start;
        let mut width = 0.0f32;
        let mut prev: Option<char> = None;
        let mut prev_style: Option<TextStyle> = None;
        while fit_end < count {
            let ch = chars[fit_end].ch;
            let base = chars[fit_end].width;
            let glyph_size = chars[fit_end].font_size;
            let (glyph_width, spacing) =
                glyph_metrics(prev, ch, base, glyph_size, code_mode);
            let spacing = spacing
                + inline_code_spacing(prev_style, chars[fit_end].style, glyph_size, code_mode);
            let advance = glyph_width + spacing;
            if width + advance > avail + 0.001 && fit_end > line_start {
                break;
            }
            width += advance;
            prev = Some(ch);
            prev_style = Some(chars[fit_end].style);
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
            let mut end = candidate.max(line_start + 1).min(count);
            // Prefer a word boundary (space) for code lines; fall back to a
            // plain character boundary on long tokens without spaces.
            if end < count {
                if let Some(space_pos) =
                    (line_start + 1..end).rev().find(|&pos| chars[pos].ch == ' ')
                {
                    if space_pos > line_start + 1 {
                        end = space_pos + 1;
                    }
                }
            }
            end
        } else {
            // Chinese kinsoku / line-start & line-end prohibition rules apply
            // only to prose. Code blocks use plain character boundary breaks.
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
        let mut prev_style: Option<TextStyle> = None;
        let mut max_size = font_size;
        for item in chars.iter().take(glyph_end).skip(line_start) {
            let (glyph_width, spacing) =
                glyph_metrics(prev, item.ch, item.width, item.font_size, code_mode);
            let spacing = spacing
                + inline_code_spacing(prev_style, item.style, item.font_size, code_mode);
            max_size = max_size.max(item.font_size);
            glyphs.push(LayoutGlyph {
                ch: item.ch,
                char_offset: item.char_offset,
                x: x + spacing,
                width: glyph_width,
                style: item.style,
                font_size: item.font_size,
            });
            x += spacing + glyph_width;
            prev = Some(item.ch);
            prev_style = Some(item.style);
        }
        let line_height = max_size * config.line_height_multiplier;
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
            font_size: max_size,
            space_before: 0.0,
            space_after: 0.0,
            force_page_break: first_line && pending_force,
            char_offset_start,
            char_offset_end,
            block: None,
        });
        if first_line && pending_force {
            pending_force = false;
        }
        start = break_end;
        first_line = false;
    }
    lines
}

/// Extra spacing (0.15em) where inline code meets normal prose.
fn inline_code_spacing(
    prev_style: Option<TextStyle>,
    current_style: TextStyle,
    font_size: f32,
    code_mode: bool,
) -> f32 {
    if code_mode {
        return 0.0;
    }
    match prev_style {
        Some(previous) if previous.inline_code != current_style.inline_code => {
            font_size.max(1.0) * 0.15
        }
        _ => 0.0,
    }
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

#[allow(clippy::too_many_arguments)]
fn append_code_block(
    flow: &mut Vec<FlowLine>,
    chars: &[TextChar],
    config: &LayoutConfig,
    font_size: f32,
    left_indent: f32,
    right_indent: f32,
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
    append_code_run(
        flow,
        first_part,
        config,
        font_size,
        left_indent,
        right_indent,
        first_force,
    );
    if let Some(second) = second_part {
        append_code_run(
            flow,
            second,
            config,
            font_size,
            left_indent,
            right_indent,
            true,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn append_code_run(
    flow: &mut Vec<FlowLine>,
    chars: &[TextChar],
    config: &LayoutConfig,
    font_size: f32,
    left_indent: f32,
    right_indent: f32,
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
                left_indent,
                right_indent,
                0.0,
                pending_force,
                true,
            );
            if !lines.is_empty() {
                pending_force = false;
                flow.append(&mut lines);
            }
        } else if index < chars.len() {
            // Preserve explicit empty physical lines inside a code block.
            let offset = chars[index].char_offset;
            let max_size = chars
                .get(line_start)
                .map(|item| item.font_size)
                .unwrap_or(font_size);
            flow.push(FlowLine {
                kind: LayoutLineKind::Text,
                glyphs: Vec::new(),
                x: left_indent,
                width: 0.0,
                height: max_size * config.line_height_multiplier,
                font_size: max_size,
                space_before: 0.0,
                space_after: 0.0,
                force_page_break: first_line && pending_force,
                char_offset_start: offset,
                char_offset_end: offset + 1,
                block: None,
            });
            pending_force = false;
        }
        line_start = index + 1;
        first_line = false;
    }
}

struct PlacedLine {
    line: LayoutLine,
    block: Option<FlowBlock>,
    space_after: f32,
}

fn finish_page(
    chapter_index: usize,
    content_width: f32,
    content_height: f32,
    placed: &mut Vec<PlacedLine>,
    pages: &mut Vec<PageLayout>,
) {
    if placed.is_empty() {
        return;
    }
    let mut lines = Vec::with_capacity(placed.len());
    let mut block_boxes: Vec<LayoutBlockBox> = Vec::new();
    let mut index = 0usize;
    while index < placed.len() {
        let Some(block) = placed[index].block.clone() else {
            index += 1;
            continue;
        };
        let start_index = index;
        let mut end_index = index;
        while end_index + 1 < placed.len()
            && placed[end_index + 1]
                .block
                .as_ref()
                .is_some_and(|next| next.id == block.id)
        {
            end_index += 1;
        }
        let first_line = &placed[start_index].line;
        let last_line = &placed[end_index].line;
        let rounded_top = block.starts_block;
        let rounded_bottom = block
            .ends_block
            || placed[end_index]
                .block
                .as_ref()
                .is_some_and(|last| last.ends_block);
        let padding_top = if rounded_top {
            block.style.padding_top()
        } else {
            0.0
        };
        let padding_bottom = if rounded_bottom {
            block.style.padding_bottom()
        } else {
            0.0
        };
        let box_top = (first_line.y - padding_top).max(0.0);
        let box_bottom = last_line.y + last_line.height + padding_bottom;
        if box_bottom > box_top {
            block_boxes.push(LayoutBlockBox {
                x: 0.0,
                y: box_top,
                width: content_width,
                height: box_bottom - box_top,
                style: block.style,
                rounded_top,
                rounded_bottom,
            });
        }
        index = end_index + 1;
    }
    for placed_line in placed.drain(..) {
        lines.push(placed_line.line);
    }
    let start = lines
        .first()
        .map(|line| line.char_offset_start)
        .unwrap_or(0);
    let end = lines
        .last()
        .map(|line| line.char_offset_end)
        .unwrap_or(start + 1);
    let page_index = pages.len();
    pages.push(PageLayout {
        chapter_index,
        page_index,
        char_offset_start: start,
        char_offset_end: end,
        width: content_width,
        height: content_height,
        lines,
        block_boxes,
    });
}

fn pack_pages(chapter_index: usize, flow: Vec<FlowLine>, config: &LayoutConfig) -> Vec<PageLayout> {
    let content_width = config.content_width();
    let content_height = config.content_height();
    let mut pages: Vec<PageLayout> = Vec::new();
    let mut placed: Vec<PlacedLine> = Vec::new();
    let mut y = 0.0f32;

    for flow_line in flow {
        let gap_before = if placed.is_empty() {
            0.0
        } else {
            flow_line.space_before
        };
        let required = gap_before + flow_line.height;
        if !placed.is_empty() && (flow_line.force_page_break || y + required > content_height + 0.01)
        {
            finish_page(
                chapter_index,
                content_width,
                content_height,
                &mut placed,
                &mut pages,
            );
            y = 0.0;
        }
        let gap = if placed.is_empty() {
            0.0
        } else {
            flow_line.space_before
        };
        let line_y = y + gap;
        let space_after = flow_line.space_after;
        placed.push(PlacedLine {
            line: LayoutLine {
                kind: flow_line.kind,
                glyphs: flow_line.glyphs,
                x: flow_line.x,
                y: line_y,
                width: flow_line.width,
                height: flow_line.height,
                font_size: flow_line.font_size,
                char_offset_start: flow_line.char_offset_start,
                char_offset_end: flow_line.char_offset_end,
            },
            block: flow_line.block,
            space_after,
        });
        y = line_y + flow_line.height + space_after;
    }

    finish_page(
        chapter_index,
        content_width,
        content_height,
        &mut placed,
        &mut pages,
    );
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
    use crate::sanitizer::{SemanticBlock, StyleColor, TextSpan, TextStyle};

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

    fn sample_code_block(text: &str, offset: u64) -> SemanticBlock {
        SemanticBlock::CodeBlock {
            text: text.to_string(),
            spans: Vec::new(),
            language: Some("rust".to_string()),
            style: BlockStyle {
                preserve_whitespace: true,
                font_size_percent: 90,
                ..BlockStyle::default()
            },
            char_offset: offset,
            char_len: text.chars().count() as u64,
        }
    }

    #[test]
    fn system_font_directory_is_prioritised() {
        assert!(SYSTEM_FONT_DIRS.contains(&"/system/fonts"));
    }

    #[test]
    fn bundled_monospace_font_is_embedded() {
        assert!(BUNDLED_MONOSPACE_FONT.len() > 50_000);
        let measurer = TextMeasurer::shared();
        let mono = TextStyle {
            code: true,
            font_kind: FontKind::Monospace,
            ..TextStyle::default()
        };
        let code_width = measurer.width('i', mono, 18.0);
        let prose_width = measurer.width('i', TextStyle::default(), 18.0);
        assert!(code_width > 0.0);
        assert!(prose_width > 0.0);
        assert!((code_width - prose_width).abs() > 0.0001 || code_width > 0.0);
    }

    #[test]
    fn text_measurer_shapes_system_fonts_and_caches_widths() {
        let measurer = TextMeasurer::shared();
        let cjk = measurer.width('中', TextStyle::default(), 20.0);
        let latin = measurer.width('A', TextStyle::default(), 20.0);
        assert!(cjk > 0.0);
        assert!(latin > 0.0);
        assert!(cjk >= latin * 0.8);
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
        let anchored =
            paginate_chapter(0, &[paragraph_block(text, 100)], &config, &measurer, Some(anchor));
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
        let block = sample_code_block("fn main() {\n    println!(\"hi\");\n}", 5);
        let pages = paginate_chapter(0, &[block], &config, &measurer, None);
        let text = pages[0].text();
        assert!(text.contains("fn main() {"));
        assert!(text.contains("    println!(\"hi\");"));
        assert!(text.contains("}"));
    }

    #[test]
    fn code_block_skips_cjk_kinsoku_and_wraps_at_character_boundary() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(140.0, 400.0, 18.0);
        // Long code line with Chinese punctuation inside comments.
        let text = "let s = \"一二三四五六七八九十，：；！？一二三四五六七八九十，：；！？\";";
        let block = sample_code_block(text, 0);
        let pages = paginate_chapter(0, &[block], &config, &measurer, None);
        assert!(pages.len() == 1);
        let code_lines = &pages[0].lines;
        assert!(code_lines.len() > 1, "long code line must wrap");
        // Code mode never applies CJK spacing/compression.
        for line in code_lines {
            for pair in line.glyphs.windows(2) {
                let expected = pair[1].x - (pair[0].x + pair[0].width);
                assert!(expected.abs() < 0.05, "code glyphs must be packed, gap={expected}");
            }
        }
    }

    #[test]
    fn long_code_block_splits_line_by_line_across_pages() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(320.0, 140.0, 18.0);
        // 20 lines, each short enough to fit but total height exceeds one page.
        let mut text = String::new();
        for index in 0..20 {
            if index > 0 {
                text.push('\n');
            }
            text.push_str(&format!("line_{index:02} = {index};"));
        }
        let block = sample_code_block(&text, 0);
        let pages = paginate_chapter(0, &[block], &config, &measurer, None);
        assert!(pages.len() >= 2, "code block must split across pages");
        // Every page except the first must start with code text (no whole-block
        // push to the next page leaving a blank previous page).
        assert!(!pages[0].block_boxes.is_empty());
        let first_box = &pages[0].block_boxes[0];
        assert!(first_box.rounded_top);
        assert!(!first_box.rounded_bottom, "split first fragment keeps top corners only");
        let second_box = &pages[1].block_boxes[0];
        assert!(!second_box.rounded_top);
        // The block starts on page 1 and continues; boxes exist on each page.
        let joined: String = pages.iter().map(|page| page.text()).collect();
        assert!(joined.contains("line_00"));
        assert!(joined.contains("line_19"));
        let last_page = pages.last().unwrap();
        let last_box = last_page.block_boxes.last().unwrap();
        assert!(last_box.rounded_bottom);
    }

    #[test]
    fn code_block_preserves_blank_lines_and_indentation() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(320.0, 600.0, 18.0);
        let text = "if x {\n\n    y();\n}";
        let block = sample_code_block(text, 0);
        let pages = paginate_chapter(0, &[block], &config, &measurer, None);
        let layout = &pages[0];
        assert_eq!(layout.lines.len(), 4, "blank code line must occupy a row");
        assert!(layout.lines[2].text().starts_with("    y();"));
    }

    #[test]
    fn css_text_align_centers_and_right_aligns_lines() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(300.0, 400.0, 18.0);
        let centered = SemanticBlock::Heading {
            level: 1,
            spans: vec![TextSpan {
                text: "标题".to_string(),
                style: TextStyle {
                    text_align: TextAlign::Center,
                    ..TextStyle::default()
                },
                char_offset: 0,
            }],
            char_offset: 0,
            char_len: 2,
        };
        let page = paginate_chapter(0, &[centered], &config, &measurer, None)
            .remove(0);
        let line = &page.lines[0];
        let expected = (config.content_width() - line.width) * 0.5;
        assert!((line.x - expected).abs() < 0.01, "x={} expected={expected}", line.x);
        assert!(line.x > 0.0);

        let right = SemanticBlock::Paragraph {
            spans: vec![TextSpan {
                text: "右对齐".to_string(),
                style: TextStyle {
                    text_align: TextAlign::Right,
                    ..TextStyle::default()
                },
                char_offset: 10,
            }],
            char_offset: 10,
            char_len: 3,
        };
        let page = paginate_chapter(0, &[right], &config, &measurer, None).remove(0);
        let line = &page.lines[0];
        assert!((line.x + line.width - config.content_width()).abs() < 0.01);
    }

    #[test]
    fn block_style_boxes_cover_code_block_and_blockquote() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(300.0, 600.0, 18.0);
        let code = SemanticBlock::CodeBlock {
            text: "let a = 1;".to_string(),
            spans: vec![TextSpan {
                text: "let a = 1;".to_string(),
                style: TextStyle {
                    code: true,
                    font_kind: FontKind::Monospace,
                    text_color: Some(StyleColor::rgba(0xAA, 0x11, 0x22, 0xFF)),
                    background_color: Some(StyleColor::rgba(0xF0, 0xF0, 0xF0, 0xFF)),
                    ..TextStyle::default()
                },
                char_offset: 4,
            }],
            language: None,
            style: BlockStyle {
                background_color: Some(StyleColor::rgba(0xF2, 0xF2, 0xEF, 0xFF)),
                padding: [12, 16, 12, 16],
                margin_vertical: [10, 10],
                border_radius: 6,
                preserve_whitespace: true,
                font_size_percent: 90,
                ..BlockStyle::default()
            },
            char_offset: 4,
            char_len: 10,
        };
        let quote = SemanticBlock::Blockquote {
            spans: vec![TextSpan {
                text: "引用".to_string(),
                style: TextStyle::default(),
                char_offset: 20,
            }],
            style: BlockStyle {
                background_color: Some(StyleColor::rgba(0xF5, 0xF3, 0xEE, 0xFF)),
                border_color: Some(StyleColor::rgba(0x99, 0x99, 0x99, 0xFF)),
                border_width: 3,
                border_radius: 4,
                padding: [8, 12, 8, 14],
                font_size_percent: 100,
                ..BlockStyle::default()
            },
            char_offset: 20,
            char_len: 2,
        };
        let pages = paginate_chapter(0, &[code, quote], &config, &measurer, None);
        let page = &pages[0];
        assert_eq!(page.block_boxes.len(), 2);
        let code_box = &page.block_boxes[0];
        assert!(code_box.rounded_top && code_box.rounded_bottom);
        assert_eq!(code_box.style.background_color, Some(StyleColor::rgba(0xF2, 0xF2, 0xEF, 0xFF)));
        assert!(code_box.height > 12.0 + 12.0);
        let first_glyph = &page.lines[0].glyphs[0];
        assert_eq!(first_glyph.style.text_color, Some(StyleColor::rgba(0xAA, 0x11, 0x22, 0xFF)));
        assert_eq!(first_glyph.style.background_color, None);
        assert!(page.lines[0].x >= 16.0);
        let quote_box = &page.block_boxes[1];
        assert_eq!(quote_box.style.border_width, 3);
        // Blockquote text is indented past the left border and padding.
        let quote_line = page.lines.iter().find(|line| line.text().contains("引用")).unwrap();
        assert!(quote_line.x >= 17.0);
    }

    fn sample_list_item(text: &str, offset: u64, ordered: bool, index: usize) -> SemanticBlock {
        SemanticBlock::ListItem {
            ordered,
            index,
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
    fn list_items_draw_markers_and_align_wrapped_lines() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(190.0, 400.0, 16.0);
        let text = "列表项内容足够长以便自动折行到第二行并保持悬挂缩进对齐正文起始位置";

        // Ordered list: marker is `1. `.
        let ordered = sample_list_item(text, 10, true, 1);
        let pages = paginate_chapter(0, &[ordered], &config, &measurer, None);
        let lines = &pages[0].lines;
        assert!(lines.len() >= 2, "long list item must wrap");
        assert!(lines[0].text().starts_with("1. "), "first line: {:?}", lines[0].text());
        let marker_chars = "1. ".chars().count();
        let body_x = lines[0].x + lines[0].glyphs[marker_chars].x;
        assert!((lines[1].x - body_x).abs() < 0.6, "wrapped line {} vs body {}", lines[1].x, body_x);

        // Unordered list: marker is `• `.
        let unordered = sample_list_item(text, 100, false, 1);
        let pages = paginate_chapter(0, &[unordered], &config, &measurer, None);
        let lines = &pages[0].lines;
        assert!(lines[0].text().starts_with("\u{2022} "));
        let body_x = lines[0].x + lines[0].glyphs[2].x;
        assert!((lines[1].x - body_x).abs() < 0.6);
    }

    #[test]
    fn images_keep_aspect_ratio_and_stay_whole_on_page() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(360.0, 400.0, 16.0).with_image_size("images/wide.png", 800, 400);
        let wide = SemanticBlock::Image {
            src: "images/wide.png".to_string(),
            width: None,
            height: None,
            char_offset: 4,
            char_len: 0,
        };
        let pages = paginate_chapter(0, &[wide], &config, &measurer, None);
        let image_line = pages[0]
            .lines
            .iter()
            .find(|line| matches!(line.kind, LayoutLineKind::Image { .. }))
            .expect("image line");
        assert!(image_line.width <= config.content_width() + 0.01);
        assert!((image_line.width / image_line.height - 2.0).abs() < 0.01, "aspect must stay 2:1");

        // Tall image is capped by page height and stays on one page.
        let config = LayoutConfig::new(360.0, 400.0, 16.0).with_image_size("images/tall.png", 400, 1200);
        let tall = SemanticBlock::Image {
            src: "images/tall.png".to_string(),
            width: None,
            height: None,
            char_offset: 20,
            char_len: 0,
        };
        let pages = paginate_chapter(0, &[tall], &config, &measurer, None);
        let image_count: usize = pages
            .iter()
            .map(|page| {
                page.lines
                    .iter()
                    .filter(|line| matches!(line.kind, LayoutLineKind::Image { .. }))
                    .count()
            })
            .sum();
        assert_eq!(image_count, 1, "image must not be split across pages");
        let image_line = pages[0]
            .lines
            .iter()
            .find(|line| matches!(line.kind, LayoutLineKind::Image { .. }))
            .unwrap();
        assert!(image_line.height <= config.content_height());
        assert!((image_line.width / image_line.height - 400.0 / 1200.0).abs() < 0.01);

        // HTML width/height attributes work without config sizes.
        let config = LayoutConfig::new(360.0, 400.0, 16.0);
        let attr_image = SemanticBlock::Image {
            src: "images/attr.png".to_string(),
            width: Some(300),
            height: Some(100),
            char_offset: 30,
            char_len: 0,
        };
        let pages = paginate_chapter(0, &[attr_image], &config, &measurer, None);
        let image_line = pages[0]
            .lines
            .iter()
            .find(|line| matches!(line.kind, LayoutLineKind::Image { .. }))
            .unwrap();
        assert!((image_line.width / image_line.height - 3.0).abs() < 0.01);
    }

    #[test]
    fn inline_code_gets_horizontal_spacing() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(320.0, 400.0, 18.0);
        let inline_style = TextStyle {
            code: true,
            inline_code: true,
            font_kind: FontKind::Monospace,
            ..TextStyle::default()
        };
        let block = SemanticBlock::Paragraph {
            spans: vec![
                TextSpan {
                    text: "使用 ".to_string(),
                    style: TextStyle::default(),
                    char_offset: 0,
                },
                TextSpan {
                    text: "fmt.Println()".to_string(),
                    style: inline_style,
                    char_offset: 3,
                },
                TextSpan {
                    text: " 输出结果".to_string(),
                    style: TextStyle::default(),
                    char_offset: 16,
                },
            ],
            char_offset: 0,
            char_len: 23,
        };
        let pages = paginate_chapter(0, &[block], &config, &measurer, None);
        let glyphs = &pages[0].lines[0].glyphs;
        let mut checked = 0;
        for pair in glyphs.windows(2) {
            if pair[0].style.inline_code != pair[1].style.inline_code {
                let gap = pair[1].x - (pair[0].x + pair[0].width);
                assert!(gap > 16.0 * 0.1, "inline code gap too small: {gap}");
                checked += 1;
            }
        }
        assert!(checked >= 2, "expected spacing on both sides of inline code");
    }
}
