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
    /// Independent safe-area insets (viewport pixels) reserved for headers,
    /// footers and outer page margins around the content box.
    pub padding_top: f32,
    pub padding_bottom: f32,
    pub padding_left: f32,
    pub padding_right: f32,
    pub font_size: f32,
    pub line_height_multiplier: f32,
    pub image_height: f32,
    pub divider_height: f32,
    /// Intrinsic pixel sizes of chapter images keyed by resource `src`.
    pub image_sizes: HashMap<String, [u32; 2]>,
    /// When true (default) long code lines wrap at character boundaries;
    /// when false each physical code line stays on one row and overflow is
    /// flagged for horizontal panning by the interaction layer.
    pub code_block_wrap: bool,
    /// When true draws non-selectable right-aligned line numbers in the code
    /// block's left gutter and indents the code body accordingly.
    pub show_code_line_numbers: bool,
    /// True when each `PageLayout` represents one leaf of a dual-page spread.
    /// In that mode even (left) pages start at `padding_left` and odd (right)
    /// pages start at `padding_right` (the half-gutter shared at the spine),
    /// so the two leaves never double the inner gutter margin.
    pub dual_page: bool,
}

impl LayoutConfig {
    pub fn new(viewport_width: f32, viewport_height: f32, font_size: f32) -> Self {
        Self {
            viewport_width: viewport_width.max(1.0),
            viewport_height: viewport_height.max(1.0),
            padding_top: 0.0,
            padding_bottom: 0.0,
            padding_left: 0.0,
            padding_right: 0.0,
            font_size: font_size.max(1.0),
            line_height_multiplier: 1.45,
            image_height: 160.0,
            divider_height: 24.0,
            image_sizes: HashMap::new(),
            code_block_wrap: true,
            show_code_line_numbers: false,
            dual_page: false,
        }
    }

    /// Toggles character-level code wrapping vs single-line overflow layout.
    pub fn with_code_block_wrap(mut self, wrap: bool) -> Self {
        self.code_block_wrap = wrap;
        self
    }

    /// Toggles right-aligned code line numbers in the left gutter.
    pub fn with_code_line_numbers(mut self, show: bool) -> Self {
        self.show_code_line_numbers = show;
        self
    }

    /// Registers an image's intrinsic pixel size so its box keeps aspect ratio.
    pub fn with_image_size(mut self, src: impl Into<String>, width: u32, height: u32) -> Self {
        if width > 0 && height > 0 {
            self.image_sizes.insert(src.into(), [width, height]);
        }
        self
    }

    /// Compatibility helper: sets left/right to `x` and top/bottom to `y`.
    pub fn with_padding(mut self, x: f32, y: f32) -> Self {
        let horizontal = x.max(0.0);
        let vertical = y.max(0.0);
        self.padding_left = horizontal;
        self.padding_right = horizontal;
        self.padding_top = vertical;
        self.padding_bottom = vertical;
        self
    }

    /// Sets all four independent safe-area insets.
    pub fn with_insets(mut self, top: f32, right: f32, bottom: f32, left: f32) -> Self {
        self.padding_top = top.max(0.0);
        self.padding_right = right.max(0.0);
        self.padding_bottom = bottom.max(0.0);
        self.padding_left = left.max(0.0);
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
        (self.viewport_width - self.padding_left - self.padding_right).max(1.0)
    }

    pub fn content_height(&self) -> f32 {
        (self.viewport_height - self.padding_top - self.padding_bottom).max(1.0)
    }

    /// Marks the configuration as a dual-page spread column.
    pub fn with_dual_page(mut self, dual_page: bool) -> Self {
        self.dual_page = dual_page;
        self
    }

    /// Standard viewport -> content-box conversion for a single page (or the
    /// local viewport of one dual-page leaf).
    pub fn viewport_to_content(&self, x: f32, y: f32) -> (f32, f32) {
        (x - self.padding_left, y - self.padding_top)
    }

    /// Standard content-box -> viewport conversion for a single page (or the
    /// local viewport of one dual-page leaf).
    pub fn content_to_viewport(&self, x: f32, y: f32) -> (f32, f32) {
        (x + self.padding_left, y + self.padding_top)
    }

    /// Content-box origin inside one paginated page viewport. In dual-page
    /// mode the right leaf sits at the half-gutter (`padding_right`) inside its
    /// own pane viewport.
    fn page_origin(&self, page_index: usize) -> [f32; 2] {
        let origin_x = if self.dual_page && page_index % 2 == 1 {
            self.padding_right
        } else {
            self.padding_left
        };
        [origin_x, self.padding_top]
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
    /// True for list markers rendered as decoration; they share the list
    /// block's first character offset and are excluded from selection mapping.
    pub is_marker: bool,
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
    /// Thin full-width rule under one table row.
    TableDivider,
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
    /// Non-selectable code line number metadata (painted by the render pass,
    /// never present in `glyphs`, so selection offsets stay raw-code only).
    pub code_line_number: Option<CodeLineNumber>,
    /// True when this code row is wider than the available column (only when
    /// code wrapping is disabled); the host can pan overflowing rows.
    pub code_overflow: bool,
}

/// Right-aligned line number painted in the code block's left gutter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CodeLineNumber {
    pub number: u32,
    /// Right edge of the right-aligned number in content-box coordinates.
    pub right_x: f32,
}

impl LayoutLine {
    pub fn text(&self) -> String {
        self.glyphs.iter().map(|glyph| glyph.ch).collect()
    }

    pub fn first_glyph_char(&self) -> Option<char> {
        self.glyphs.first().map(|glyph| glyph.ch)
    }
}

/// Font size used for the semi-transparent code language badge.
pub const CODE_BADGE_FONT_SIZE: f32 = 10.5;
/// Height of the language badge capsule in pixels.
pub const CODE_BADGE_HEIGHT: f32 = 16.0;
/// Margin between the badge and the code block box edges.
pub const CODE_BADGE_MARGIN: f32 = 4.0;
/// Horizontal padding inside the language badge.
pub const CODE_BADGE_HORIZONTAL_PADDING: f32 = 5.0;
/// Vertical space reserved at the top of a language-tagged code block so the
/// badge never covers the first code line.
pub const CODE_BADGE_TOP_RESERVE: f32 = CODE_BADGE_HEIGHT + CODE_BADGE_MARGIN * 2.0;

/// Monospace advance ratio used to size the non-selectable line-number gutter.
pub const CODE_LINE_NUMBER_ADVANCE_RATIO: f32 = 0.6;
/// Gap between the line-number gutter and the code body (em ratio).
pub const CODE_LINE_NUMBER_GAP_RATIO: f32 = 0.6;
/// Left padding before the widest right-aligned line number (em ratio).
pub const CODE_LINE_NUMBER_PADDING_RATIO: f32 = 0.3;

/// Total gutter width reserved left of code text for right-aligned numbers.
pub fn code_line_number_gutter_width(total_lines: u32, font_size: f32) -> f32 {
    let digits = total_lines.max(1).to_string().len() as f32;
    (digits * CODE_LINE_NUMBER_ADVANCE_RATIO
        + CODE_LINE_NUMBER_GAP_RATIO
        + CODE_LINE_NUMBER_PADDING_RATIO)
        * font_size.max(1.0)
}

/// Advance width of a rendered line-number string (monospace digits).
pub fn code_line_number_text_width(number: u32, font_size: f32) -> f32 {
    let digits = number.max(1).to_string().len() as f32;
    digits * CODE_LINE_NUMBER_ADVANCE_RATIO * font_size.max(1.0)
}

/// Horizontal gap between the line-number right edge and the code body.
pub fn code_line_number_gap(font_size: f32) -> f32 {
    CODE_LINE_NUMBER_GAP_RATIO * font_size.max(1.0)
}

/// Formats a language tag for the code block corner badge (uppercase).
pub fn code_block_badge_label(language: &str) -> String {
    language
        .trim()
        .chars()
        .take(12)
        .collect::<String>()
        .to_ascii_uppercase()
}

/// Computes the badge capsule width for a formatted label.
pub fn code_block_badge_width(label: &str) -> f32 {
    let chars = label.chars().count().max(1) as f32;
    (chars * CODE_BADGE_FONT_SIZE * 0.64 + CODE_BADGE_HORIZONTAL_PADDING * 2.0).max(24.0)
}

/// Whole-block query result for a code block under a page point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeBlockHit {
    /// Normalized lowercase language tag when the block declared one.
    pub language: Option<String>,
    /// Full cleaned code text, character-for-character equal to
    /// [`crate::sanitizer::SemanticBlock::CodeBlock::text`].
    pub text: String,
    /// Global character offset where the code block starts.
    pub char_offset: u64,
}

/// Decorative box for one code block / blockquote fragment on a page.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutBlockBox {
    /// Content-box relative geometry (same coordinate space as `LayoutLine`).
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub style: BlockStyle,
    pub rounded_top: bool,
    pub rounded_bottom: bool,
    /// Normalized lowercase language for code blocks (also drives the badge).
    pub language: Option<String>,
    /// Full cleaned text of the owning code block (including parts on other
    /// pages), identical to the sanitizer's `CodeBlock.text`. `None` for
    /// blockquote boxes.
    pub code_text: Option<String>,
    /// Global start offset of the owning code block.
    pub code_char_offset: Option<u64>,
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
    /// Origin of the content box inside this page's viewport pane. In single
    /// page mode the pane is the whole viewport; in dual-page mode it is the
    /// left/right half-pane (right leaves include the shared half-gutter).
    pub content_origin: [f32; 2],
    pub lines: Vec<LayoutLine>,
    /// Background boxes for code blocks, blockquotes and their page splits.
    pub block_boxes: Vec<LayoutBlockBox>,
}

impl PageLayout {
    /// Standard viewport -> content-box conversion. Input coordinates are in
    /// this page's viewport pane (full viewport for single page, half-pane for
    /// a dual-page leaf).
    pub fn viewport_to_content(&self, x: f32, y: f32) -> (f32, f32) {
        (
            x - self.content_origin[0],
            y - self.content_origin[1],
        )
    }

    /// Standard content-box -> viewport conversion (inverse of
    /// [`PageLayout::viewport_to_content`]).
    pub fn content_to_viewport(&self, x: f32, y: f32) -> (f32, f32) {
        (
            x + self.content_origin[0],
            y + self.content_origin[1],
        )
    }

    pub fn contains_offset(&self, offset: u64) -> bool {
        offset >= self.char_offset_start
            && offset < self.char_offset_end.max(self.char_offset_start + 1)
    }

    /// Returns the whole code block under a content-box relative page point.
    ///
    /// The point uses the same coordinate space as `LayoutLine` and
    /// `LayoutBlockBox` (the page content box, without page centering padding).
    /// A code block split across pages returns its full cleaned text from every
    /// fragment, so hosts can copy the entire block from any visible part.
    pub fn code_block_at(&self, x: f32, y: f32) -> Option<CodeBlockHit> {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        for block in &self.block_boxes {
            let Some(text) = block.code_text.as_ref() else {
                continue;
            };
            let right = block.x + block.width;
            let bottom = block.y + block.height;
            if x >= block.x && x <= right && y >= block.y && y <= bottom {
                return Some(CodeBlockHit {
                    language: block.language.clone(),
                    text: text.clone(),
                    char_offset: block.code_char_offset.unwrap_or(0),
                });
            }
        }
        None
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

    /// Maximum horizontal overflow beyond the page content width among code
    /// rows laid out without wrapping. Zero when everything fits.
    pub fn code_overflow_extent(&self) -> f32 {
        self.lines
            .iter()
            .filter(|line| line.code_overflow)
            .map(|line| (line.x + line.width - self.width).max(0.0))
            .fold(0.0f32, f32::max)
    }

    /// Returns a copy with horizontally overflowing code rows panned left by
    /// `pan_x` pixels (clamped to the available overflow). Only code rows
    /// marked `code_overflow` move; block boxes and prose stay anchored.
    pub fn with_code_pan(&self, pan_x: f32) -> Self {
        let max_pan = self.code_overflow_extent();
        let pan = if pan_x.is_finite() {
            pan_x.clamp(0.0, max_pan)
        } else {
            0.0
        };
        let mut panned = self.clone();
        if pan <= 0.0 {
            return panned;
        }
        for line in &mut panned.lines {
            if line.code_overflow {
                line.x -= pan;
            }
        }
        panned
    }
}

/// Free-function form of [`PageLayout::code_block_at`] returning the language
/// and whole cleaned code text under a content-box relative page point.
pub fn code_block_at(page: &PageLayout, x: f32, y: f32) -> Option<CodeBlockHit> {
    page.code_block_at(x, y)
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
        Self::new_with_user_font(None)
    }

    /// Builds a measurer that prefers `family` from the supplied font bytes
    /// while keeping bundled and system fonts as glyph fallbacks. If the font
    /// file does not actually contain `family`, the default bundled CJK font
    /// remains the active family so pagination never panics.
    pub fn with_custom_font(family: impl Into<String>, data: Vec<u8>) -> Self {
        Self::new_with_user_font(Some((family.into(), data)))
    }

    fn new_with_user_font(user_font: Option<(String, Vec<u8>)>) -> Self {
        let mut font_system = FontSystem::new();
        configure_system_fonts_with_user_font(&mut font_system, user_font);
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
    configure_system_fonts_with_user_font(font_system, None);
}

fn configure_system_fonts_with_user_font(
    font_system: &mut FontSystem,
    user_font: Option<(String, Vec<u8>)>,
) {
    // Bundled monospace font first so code blocks are identical on every host.
    font_system
        .db_mut()
        .load_font_data(BUNDLED_MONOSPACE_FONT.to_vec());
    font_system
        .db_mut()
        .set_monospace_family(BUNDLED_MONOSPACE_FAMILY.to_string());

    // Bundle-carried WenJin Mincho is the default CJK family; system fonts stay
    // loaded as a fallback for glyphs outside the bundled planes.
    let bundled_cjk =
        crate::assets::load_bundled_cjk_fonts(crate::assets::default_asset_locator());
    for data in bundled_cjk {
        font_system.db_mut().load_font_data(data);
    }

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
                        || name.ends_with(".ttc")
                        || name.ends_with(".otc");
                    let is_cjk = name.contains("cjk")
                        || name.contains("han")
                        || name.contains("fallback")
                        || name.contains("simsun")
                        || name.contains("yahei")
                        || name.contains("droid")
                        || name.contains("sc-")
                        || name.contains("sc_");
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

    // Direct fallbacks in case directory enumeration is restricted on some
    // Android releases; these cover the common CJK/Latin system font names.
    if !loaded_any {
        let direct = [
            "/system/fonts/NotoSansCJK-Regular.ttc",
            "/system/fonts/NotoSansCJKsc-Regular.otf",
            "/system/fonts/NotoSansSC-Regular.otf",
            "/system/fonts/NotoSerifCJK-Regular.ttc",
            "/system/fonts/DroidSansFallbackFull.ttf",
            "/system/fonts/DroidSansFallback.ttf",
            "/system/fonts/Roboto-Regular.ttf",
        ];
        for path in direct {
            if std::path::Path::new(path).is_file()
                && font_system.db_mut().load_font_file(path).is_ok()
            {
                loaded_any = true;
                break;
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
        // User-selected font gets priority only when the loaded bytes actually
        // register the requested family; otherwise fall back to bundled WenJin.
        if let Some((family, data)) = user_font {
            font_system.db_mut().load_font_data(data);
            let db = font_system.db();
            let matched = db
                .faces()
                .filter(|face| !face.post_script_name.contains("Emoji"))
                .flat_map(|face| face.families.iter().map(|(family, _)| family.clone()))
                .find(|installed| {
                    installed == &family || installed.eq_ignore_ascii_case(&family)
                });
            if let Some(installed) = matched {
                chosen = Some(installed);
            }
        }
        let db = font_system.db();
        // Prefer bundled WenJin Mincho faces when present regardless of where
        // the system font database places them; otherwise preserve the
        // existing system-face selection order as fallback.
        if chosen.is_none() {
            for face in db.faces() {
                if face.post_script_name.contains("Emoji") {
                    continue;
                }
                for (family, _) in &face.families {
                    let lower = family.to_ascii_lowercase();
                    if lower.contains("wenjin mincho") || family.contains("文津") {
                        chosen = Some(family.clone());
                        break;
                    }
                }
                if chosen.is_some() {
                    break;
                }
            }
        }
        if chosen.is_none() {
            for face in db.faces() {
                if face.post_script_name.contains("Emoji") {
                    continue;
                }
                for (family, _) in &face.families {
                    let lower = family.to_ascii_lowercase();
                    if preferred.iter().any(|needle| lower.contains(needle)) {
                        chosen = Some(family.clone());
                        break;
                    }
                }
                if chosen.is_some() {
                    break;
                }
            }
        }
        // Never leave sans/serif pointing at a family that is absent from the
        // database (cosmic-text panics with "no default font found" otherwise).
        if chosen.is_none() {
            chosen = db
                .faces()
                .filter(|face| !face.post_script_name.contains("Emoji"))
                .flat_map(|face| face.families.iter().map(|(family, _)| family.clone()))
                .next();
        }
    }
    let chosen = chosen.unwrap_or_else(|| BUNDLED_MONOSPACE_FAMILY.to_string());
    let db = font_system.db_mut();
    db.set_serif_family(chosen.clone());
    db.set_sans_serif_family(chosen);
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
    // Measure italic text with the upright face: cosmic-text requires an exact
    // `Style::Italic` face and panics ("no default font found") when the device
    // only ships upright CJK fonts (common on Android). Italic is still carried
    // in `TextStyle` and rendered by the host (Compose/egui).
    let _ = CosmicStyle::Normal;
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
    is_marker: bool,
}

/// Whole-block metadata carried by every fragment of a code block.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CodeBlockMeta {
    language: Option<String>,
    text: String,
    char_offset: u64,
}

#[derive(Debug, Clone)]
struct FlowBlock {
    id: u64,
    style: BlockStyle,
    starts_block: bool,
    ends_block: bool,
    code: Option<Arc<CodeBlockMeta>>,
}

fn flow_block_padding_top(block: &FlowBlock) -> f32 {
    if block
        .code
        .as_ref()
        .is_some_and(|meta| meta.language.is_some())
    {
        block.style.padding_top().max(CODE_BADGE_TOP_RESERVE)
    } else {
        block.style.padding_top()
    }
}

#[derive(Debug, Clone)]
struct TableFlowMeta {
    table_id: u64,
    row_id: u64,
    is_header: bool,
    row_first: bool,
    row_last: bool,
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
    table: Option<TableFlowMeta>,
    code_line_number: Option<CodeLineNumber>,
    code_overflow: bool,
    /// Height of the lines that must follow this line on the same page
    /// (heading keep-with-next); `0.0` when unused.
    keep_with_next: f32,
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
/// The optional anchor offset is retained for interface compatibility; pages
/// always flow naturally to fill the viewport without forced page breaks.
pub fn paginate_chapter_cancellable(
    chapter_index: usize,
    blocks: &[SemanticBlock],
    config: &LayoutConfig,
    measurer: &TextMeasurer,
    _anchor_offset: Option<u64>,
    cancel: &dyn Fn() -> bool,
) -> Option<Vec<PageLayout>> {
    let flow = build_flow_lines(blocks, config, measurer, cancel)?;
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
            content_origin: config.page_origin(0),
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
    cancel: &dyn Fn() -> bool,
) -> Option<Vec<FlowLine>> {
    let base_size = config.font_size.max(1.0);
    let mut flow: Vec<FlowLine> = Vec::new();
    let table_runs = build_table_runs(blocks);
    let mut heading_ranges: Vec<(usize, usize)> = Vec::new();

    for (block_index, block) in blocks.iter().enumerate() {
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
                SemanticBlock::Paragraph { .. } => base_size * 0.65,
                SemanticBlock::ListItem { .. } | SemanticBlock::TableRow { .. } => {
                    base_size * 0.35
                }
            }
        };

        match block {
            SemanticBlock::Heading { level, spans, .. } => {
                let font_size = base_size * heading_scale(*level);
                let base_style = TextStyle {
                    bold: true,
                    ..TextStyle::default()
                };
                let chars = collect_inline_chars(spans, base_style, font_size, measurer);
                let force = false;
                append_inline_block(
                    &mut flow,
                    &chars,
                    config,
                    font_size,
                    0.0,
                    0.0,
                    0.0,
                    force,
                );
            }
            SemanticBlock::Paragraph { spans, .. } => {
                let base_style = TextStyle::default();
                let first_line_indent = spans
                    .first()
                    .map(|span| span.style.first_line_indent)
                    .unwrap_or(false);
                let left_indent = spans
                    .first()
                    .map(|span| f32::from(span.style.left_indent_em_x10) / 10.0 * base_size)
                    .unwrap_or(0.0);
                let chars = collect_inline_chars(spans, base_style, base_size, measurer);
                // A paragraph that already starts with an ideographic space
                // (`\u{3000}`) carries its own visual indent; disable the CSS
                // first-line indent so the two never stack into 4em.
                let starts_with_fullwidth_space = chars
                    .iter()
                    .find(|item| item.ch != '\n' && item.ch != '\r')
                    .is_some_and(|item| item.ch == '\u{3000}');
                let first_line_indent = if first_line_indent && !starts_with_fullwidth_space {
                    measurer.width('中', base_style, base_size) * 2.0
                } else {
                    0.0
                };
                let force = false;
                append_inline_block(
                    &mut flow,
                    &chars,
                    config,
                    base_size,
                    left_indent,
                    0.0,
                    first_line_indent,
                    force,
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
                        is_marker: true,
                    });
                }
                chars.extend(collect_inline_chars(spans, base_style, base_size, measurer));
                let body_indent = base_size * 1.5;
                let force = false;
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
                let force = false;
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
                );
                attach_block_decor(
                    &mut temp,
                    *char_offset,
                    *style,
                    style.padding_top(),
                    style.padding_bottom(),
                    None,
                );
                flow.extend(temp);
            }
            SemanticBlock::CodeBlock {
                text,
                spans,
                language,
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
                let force = false;
                let mut temp: Vec<FlowLine> = Vec::new();
                append_code_block(
                    &mut temp,
                    &chars,
                    config,
                    block_size,
                    left_indent,
                    right_indent,
                    force,
                );
                let code_meta = Arc::new(CodeBlockMeta {
                    language: language.clone(),
                    text: text.clone(),
                    char_offset: *char_offset,
                });
                // Language-tagged blocks reserve a strip above the first code
                // line for the corner badge so it never overlaps glyphs.
                let padding_top = if language.is_some() {
                    style.padding_top().max(CODE_BADGE_TOP_RESERVE)
                } else {
                    style.padding_top()
                };
                attach_block_decor(
                    &mut temp,
                    *char_offset,
                    *style,
                    padding_top,
                    style.padding_bottom(),
                    Some(code_meta),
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
                let force = false;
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
                        // Fit large images into the content box, but never
                        // upscale small images beyond their intrinsic pixel
                        // size (a tiny icon must not be blown up to page size).
                        let scale = (max_width / intrinsic_w as f32)
                            .min(max_height / intrinsic_h as f32)
                            .min(1.0)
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
                    keep_with_next: 0.0,
                    code_line_number: None,
                    code_overflow: false,
                    table: None,
                });
            }
            SemanticBlock::TableRow {
                cells,
                header,
                char_offset,
                char_len,
            } => {
                let run = table_runs.get(&block_index).cloned().unwrap_or(TableRunLayout {
                    table_id: *char_offset,
                    column_count: cells.len().max(1),
                    fractions: vec![1.0 / cells.len().max(1) as f32; cells.len().max(1)],
                });
                let column_count = run.column_count.max(cells.len()).max(1);
                let column_gap = base_size * 0.75;
                let usable = (config.content_width()
                    - column_gap * column_count.saturating_sub(1) as f32)
                    .max(1.0);
                let column_widths: Vec<f32> = (0..column_count)
                    .map(|column| {
                        let fraction = run.fractions.get(column).copied().unwrap_or(0.0);
                        (usable * fraction).max(1.0)
                    })
                    .collect();
                let force = false;
                append_table_row(
                    &mut flow,
                    cells,
                    *header,
                    run.table_id,
                    *char_offset,
                    &column_widths,
                    column_gap,
                    config,
                    base_size,
                    measurer,
                    force,
                );
                let row_end = *char_offset + (*char_len).max(1);
                for line in &mut flow[first_new_index..] {
                    line.char_offset_start = *char_offset;
                    line.char_offset_end = row_end;
                }
            }
            SemanticBlock::Divider { char_offset, .. } => {
                let force = false;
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
                    keep_with_next: 0.0,
                    code_line_number: None,
                    code_overflow: false,
                    table: None,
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
            SemanticBlock::CodeBlock { style, .. } => (
                // Code blocks always stay left-aligned: inheriting center or
                // right alignment would destroy the indentation structure.
                TextAlign::Left,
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
        if matches!(block, SemanticBlock::Heading { .. }) {
            heading_ranges.push((first_new_index, flow.len()));
        }
    }

    // Keep each heading on the same page as the first line that follows it.
    for (start, end) in heading_ranges {
        if start >= end || end >= flow.len() {
            continue;
        }
        let mut heading_height = 0.0f32;
        for index in start..end {
            if index > start {
                heading_height += flow[index].space_before;
            }
            heading_height += flow[index].height + flow[index].space_after;
        }
        let next = &flow[end];
        let keep = heading_height + next.space_before + next.height;
        if flow[end].force_page_break {
            // The following block is anchored to a new page: carry the heading
            // to that page instead of leaving it alone at the page bottom.
            flow[end].force_page_break = false;
            flow[start].force_page_break = true;
        } else {
            flow[start].keep_with_next = keep;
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
    code: Option<Arc<CodeBlockMeta>>,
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
            code: code.clone(),
        });
    }
    lines[0].space_before += padding_top;
    lines[last_index].space_after += padding_bottom;
}

/// Extra glyph size factor for `<sup>` / `<sub>` spans.
pub const SCRIPT_FONT_SCALE: f32 = 0.7;

/// Baseline shift in pixels for superscript / subscript glyphs (negative is
/// up). `font_size` is the already-scaled glyph font size.
pub fn script_baseline_shift(style: &TextStyle, font_size: f32) -> f32 {
    let em = font_size.max(1.0) / SCRIPT_FONT_SCALE;
    if style.superscript {
        -em * 0.35
    } else if style.subscript {
        em * 0.35
    } else {
        0.0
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
        let script_scale = if style.superscript || style.subscript {
            SCRIPT_FONT_SCALE
        } else {
            1.0
        };
        let span_size = font_size * style.font_scale() * script_scale;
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
                    is_marker: false,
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
                      col: &mut usize,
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
        let space_width = measurer.width(' ', style, span_size);
        for (index, ch) in text.chars().enumerate() {
            if ch == '\n' || ch == '\r' {
                *col = 0;
                out.push(TextChar {
                    ch,
                    style,
                    char_offset: offset + index as u64,
                    width: 0.0,
                    font_size: span_size,
                    is_marker: false,
                });
                continue;
            }
            if ch == '\t' {
                // Expand tabs to the next 4-column tab stop. Every expanded
                // space maps back to the tab's original char offset so
                // selection and anchor mapping stay accurate.
                let spaces = 4 - (*col % 4);
                for _ in 0..spaces {
                    out.push(TextChar {
                        ch: ' ',
                        style,
                        char_offset: offset + index as u64,
                        width: space_width,
                        font_size: span_size,
                        is_marker: false,
                    });
                }
                *col += spaces;
                continue;
            }
            *col += 1;
            let width = widths
                .get(index)
                .copied()
                .unwrap_or(span_size * 0.6);
            out.push(TextChar {
                ch,
                style,
                char_offset: offset + index as u64,
                width,
                font_size: span_size,
                is_marker: false,
            });
        }
    };

    let mut col = 0usize;
    if spans.is_empty() {
        push_chars(
            &mut out,
            &mut col,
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
            &mut col,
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
    force_break_first: bool,
) {
    if chars.is_empty() {
        return;
    }
    append_inline_run(
        flow,
        chars,
        config,
        font_size,
        left_indent,
        right_indent,
        first_line_indent,
        force_break_first,
    );
}

fn is_cjk_prose_char(ch: char) -> bool {
    cjk_rules::is_cjk(ch)
        || cjk_rules::is_fullwidth_punctuation(ch)
        || ch == '\u{3000}'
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
    if chars.is_empty() {
        return;
    }
    // Normalize source line breaks inside a prose run (HTML pretty-printing
    // wraps one `<p>` across several source lines): between CJK characters
    // the break disappears entirely, between Latin tokens it becomes one
    // space, and leading/trailing breaks are dropped.
    let mut normalized: Vec<TextChar> = Vec::with_capacity(chars.len());
    let mut index = 0usize;
    while index < chars.len() {
        let item = &chars[index];
        if item.ch != '\n' && item.ch != '\r' {
            normalized.push(item.clone());
            index += 1;
            continue;
        }
        let mut next_index = index + 1;
        while next_index < chars.len()
            && (chars[next_index].ch == '\n' || chars[next_index].ch == '\r')
        {
            next_index += 1;
        }
        let prev = chars[..index]
            .iter()
            .rev()
            .find(|candidate| candidate.ch != '\n' && candidate.ch != '\r');
        let next = chars[next_index..]
            .iter()
            .find(|candidate| candidate.ch != '\n' && candidate.ch != '\r');
        if let (Some(prev), Some(next)) = (prev, next) {
            if !is_cjk_prose_char(prev.ch) || !is_cjk_prose_char(next.ch) {
                let already_spaced = prev.ch == ' ' || next.ch == ' ';
                if !already_spaced {
                    let mut space = item.clone();
                    space.ch = ' ';
                    space.width = space.font_size.max(1.0) * 0.33;
                    space.is_marker = false;
                    normalized.push(space);
                }
            }
        }
        index = next_index;
    }
    if normalized.is_empty() {
        return;
    }
    let lines = wrap_text_run(
        &normalized,
        config,
        font_size,
        left_indent,
        right_indent,
        first_line_indent,
        force_break_first,
        false,
        0.0,
    );
    flow.extend(lines);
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
    hanging_indent: f32,
) -> Vec<FlowLine> {
    if chars.is_empty() {
        return Vec::new();
    }
    let char_values: Vec<char> = chars.iter().map(|item| item.ch).collect();
    let count = chars.len();
    let content_width = config.content_width();
    let leading_space_count = if code_mode {
        chars.iter().take_while(|item| item.ch == ' ').count()
    } else {
        0
    };
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut first_line = true;
    let mut pending_force = force_break_first;

    while start < count {
        let indent = left_indent
            + if first_line {
                first_line_indent
            } else {
                hanging_indent
            };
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
                // Never break inside the leading indentation region: the
                // indentation spaces must stay together on the first row.
                let search_start = line_start.max(leading_space_count) + 1;
                if search_start < end {
                    if let Some(space_pos) = (search_start..end)
                        .rev()
                        .find(|&pos| chars[pos].ch == ' ')
                    {
                        if space_pos > line_start + 1 {
                            end = space_pos + 1;
                        }
                    }
                }
            }
            end
        } else {
            // Chinese kinsoku / line-start & line-end prohibition rules apply
            // only to prose. Code blocks use plain character boundary breaks.
            let adjusted = cjk_rules::adjust_break_index(&char_values, line_start, candidate)
                .max(line_start + 1)
                .min(count);
            if adjusted > candidate {
                // Pulling line-start-prohibited punctuation onto this line
                // (e.g. a closing full stop) can push the row past the
                // measure. In that case prefer pushing the preceding glyph
                // down with the punctuation instead of overflowing the page.
                let mut pulled_width = 0.0f32;
                let mut pull_prev: Option<char> = None;
                let mut pull_prev_style: Option<TextStyle> = None;
                for item in chars.iter().take(adjusted).skip(line_start) {
                    let (glyph_width, spacing) =
                        glyph_metrics(pull_prev, item.ch, item.width, item.font_size, code_mode);
                    let spacing = spacing
                        + inline_code_spacing(pull_prev_style, item.style, item.font_size, code_mode);
                    pulled_width += glyph_width + spacing;
                    pull_prev = Some(item.ch);
                    pull_prev_style = Some(item.style);
                }
                if pulled_width > avail + 0.001 {
                    let mut fallback = None;
                    for pos in (line_start + 1..candidate).rev() {
                        if cjk_rules::is_line_end_prohibited(chars[pos - 1].ch)
                            || cjk_rules::is_line_start_prohibited(chars[pos].ch)
                        {
                            continue;
                        }
                        if !cjk_rules::is_break_opportunity_between(
                            chars[pos - 1].ch,
                            chars[pos].ch,
                        ) {
                            continue;
                        }
                        fallback = Some(pos);
                        break;
                    }
                    fallback.unwrap_or(adjusted)
                } else {
                    adjusted
                }
            } else {
                adjusted
            }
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
        // Track the largest glyph size actually placed on this line, not the
        // block base size: hosts paint the whole line with `line.font_size`,
        // so smaller-font runs (e.g. footnotes) must not inherit the base size
        // or the rendered line grows wider than the wrapped width.
        let mut max_size = 0.0f32;
        for item in chars.iter().take(glyph_end).skip(line_start) {
            let (glyph_width, spacing) =
                glyph_metrics(prev, item.ch, item.width, item.font_size, code_mode);
            let spacing = spacing
                + inline_code_spacing(prev_style, item.style, item.font_size, code_mode);
            max_size = max_size.max(item.font_size);
            glyphs.push(LayoutGlyph {
                ch: item.ch,
                char_offset: item.char_offset,
                is_marker: item.is_marker,
                x: x + spacing,
                width: glyph_width,
                style: item.style,
                font_size: item.font_size,
            });
            x += spacing + glyph_width;
            prev = Some(item.ch);
            prev_style = Some(item.style);
        }
        // Baseline line height stays locked to the block font size so mixed
        // inline styles (e.g. sup/sub or slightly scaled spans) never make
        // individual rows jump vertically; only genuinely larger inline glyphs
        // (> 1.15x) expand the row proportionally to avoid overlap.
        let base_line_height = font_size.max(1.0) * config.line_height_multiplier;
        let line_height = if max_size > font_size * 1.15 {
            max_size * config.line_height_multiplier
        } else {
            base_line_height
        };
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
            font_size: max_size.max(1.0),
            space_before: 0.0,
            space_after: 0.0,
            force_page_break: first_line && pending_force,
            char_offset_start,
            char_offset_end,
            block: None,
            keep_with_next: 0.0,
            code_line_number: None,
            code_overflow: false,
            table: None,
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

fn count_code_physical_lines(chars: &[TextChar]) -> u32 {
    if chars.is_empty() {
        return 0;
    }
    let newlines = chars
        .iter()
        .filter(|item| item.ch == '\n' || item.ch == '\r')
        .count() as u32;
    let trailing_newline = chars
        .last()
        .is_some_and(|item| item.ch == '\n' || item.ch == '\r');
    (newlines + u32::from(!trailing_newline)).max(1)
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
) {
    if chars.is_empty() {
        return;
    }
    let gutter_width = if config.show_code_line_numbers {
        code_line_number_gutter_width(count_code_physical_lines(chars), font_size)
    } else {
        0.0
    };
    let _ = append_code_run(
        flow,
        chars,
        config,
        font_size,
        left_indent,
        right_indent,
        gutter_width,
        force_break_first,
        1,
    );
}

/// Lays out one physical code source line as a single non-wrapped row and
/// flags horizontal overflow when it exceeds the available column width.
#[allow(clippy::too_many_arguments)]
fn layout_code_single_line(
    segment: &[TextChar],
    config: &LayoutConfig,
    font_size: f32,
    indent: f32,
    available_width: f32,
    force_break: bool,
    line_number: Option<CodeLineNumber>,
) -> FlowLine {
    let mut glyphs = Vec::with_capacity(segment.len());
    let mut x = 0.0f32;
    let mut prev: Option<char> = None;
    let mut prev_style: Option<TextStyle> = None;
    let mut max_size = font_size;
    for item in segment {
        let (glyph_width, spacing) =
            glyph_metrics(prev, item.ch, item.width, item.font_size, true);
        let spacing = spacing + inline_code_spacing(prev_style, item.style, item.font_size, true);
        max_size = max_size.max(item.font_size);
        glyphs.push(LayoutGlyph {
            ch: item.ch,
            char_offset: item.char_offset,
            is_marker: item.is_marker,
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
    FlowLine {
        kind: LayoutLineKind::Text,
        glyphs,
        x: indent,
        width: x,
        height: line_height,
        font_size: max_size,
        space_before: 0.0,
        space_after: 0.0,
        force_page_break: force_break,
        char_offset_start,
        char_offset_end,
        block: None,
        table: None,
        code_line_number: line_number,
        code_overflow: x > available_width + 0.001,
        keep_with_next: 0.0,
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
    gutter_width: f32,
    force_break_first: bool,
    mut next_line_number: u32,
) -> u32 {
    let mut line_start = 0usize;
    let mut first_line = true;
    let mut pending_force = force_break_first;
    let code_indent = left_indent + gutter_width;
    let number_right_x = code_indent - code_line_number_gap(font_size);
    let make_line_number = |number: u32, show: bool| {
        show.then_some(CodeLineNumber {
            number,
            right_x: number_right_x,
        })
    };
    let content_width = config.content_width();
    for index in 0..=chars.len() {
        let at_end = index == chars.len();
        let is_newline = at_end || chars[index].ch == '\n' || chars[index].ch == '\r';
        if !is_newline {
            continue;
        }
        if index > line_start {
            let segment = &chars[line_start..index];
            let line_number =
                make_line_number(next_line_number, config.show_code_line_numbers);
            if config.code_block_wrap {
                let mut leading_indent = 0.0f32;
                for item in segment {
                    if item.ch == ' ' {
                        leading_indent += item.width;
                    } else {
                        break;
                    }
                }
                let max_hanging =
                    ((content_width - code_indent - right_indent) * 0.4).max(0.0);
                let leading_indent = leading_indent.min(max_hanging);
                let mut lines = wrap_text_run(
                    segment,
                    config,
                    font_size,
                    code_indent,
                    right_indent,
                    0.0,
                    pending_force,
                    true,
                    leading_indent,
                );
                if let Some(first) = lines.first_mut() {
                    first.code_line_number = line_number;
                    first.code_overflow = false;
                }
                if !lines.is_empty() {
                    pending_force = false;
                    flow.append(&mut lines);
                }
            } else {
                let available = (content_width - code_indent - right_indent).max(1.0);
                let mut line = layout_code_single_line(
                    segment,
                    config,
                    font_size,
                    code_indent,
                    available,
                    pending_force,
                    line_number,
                );
                if !line.glyphs.is_empty() {
                    pending_force = false;
                    line.code_overflow = line.width > available + 0.001;
                    flow.push(line);
                }
            }
            next_line_number = next_line_number.saturating_add(1);
        } else if index < chars.len() {
            // Preserve explicit empty physical lines inside a code block.
            let offset = chars[index].char_offset;
            let max_size = chars
                .get(line_start)
                .map(|item| item.font_size)
                .unwrap_or(font_size);
            let line_number =
                make_line_number(next_line_number, config.show_code_line_numbers);
            flow.push(FlowLine {
                kind: LayoutLineKind::Text,
                glyphs: Vec::new(),
                x: code_indent,
                width: 0.0,
                height: max_size * config.line_height_multiplier,
                font_size: max_size,
                space_before: 0.0,
                space_after: 0.0,
                force_page_break: first_line && pending_force,
                char_offset_start: offset,
                char_offset_end: offset + 1,
                block: None,
                table: None,
                code_line_number: line_number,
                code_overflow: false,
                keep_with_next: 0.0,
            });
            pending_force = false;
            next_line_number = next_line_number.saturating_add(1);
        }
        line_start = index + 1;
        first_line = false;
    }
    next_line_number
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
    content_origin: [f32; 2],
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
        let ends_on_this_page = block.ends_block
            || placed[end_index]
                .block
                .as_ref()
                .is_some_and(|last| last.ends_block);
        let rounded_bottom = ends_on_this_page;
        let continues_from_previous = !block.starts_block;
        let continues_to_next_page = !ends_on_this_page;
        let padding_top = if rounded_top {
            flow_block_padding_top(&block)
        } else {
            0.0
        };
        let padding_bottom = if rounded_bottom {
            block.style.padding_bottom()
        } else {
            0.0
        };
        // Split fragments reach the content-box edge so the two halves of one
        // code block or quote read as one continuous box across the page turn.
        // The content box is already inset by the header/footer safe areas
        // (`padding_top` / `padding_bottom`); clamping both edges to
        // `[0.0, content_height]` keeps fragment backgrounds strictly inside it
        // so they never bleed past the content box into the header/footer band.
        let max_box_y = content_height.max(0.0);
        let box_top = if continues_from_previous {
            0.0
        } else {
            first_line.y - padding_top
        };
        let box_bottom = if continues_to_next_page {
            max_box_y
        } else {
            last_line.y + last_line.height + padding_bottom
        };
        let box_top = box_top.clamp(0.0, max_box_y);
        let box_bottom = box_bottom.clamp(box_top, max_box_y);
        if box_bottom > box_top {
            block_boxes.push(LayoutBlockBox {
                x: 0.0,
                y: box_top,
                width: content_width,
                height: box_bottom - box_top,
                style: block.style,
                rounded_top,
                rounded_bottom,
                language: block
                    .code
                    .as_ref()
                    .and_then(|meta| meta.language.clone()),
                code_text: block.code.as_ref().map(|meta| meta.text.clone()),
                code_char_offset: block.code.as_ref().map(|meta| meta.char_offset),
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
        content_origin,
        lines,
        block_boxes,
    });
}

#[derive(Debug, Clone)]
struct TableRunLayout {
    table_id: u64,
    column_count: usize,
    fractions: Vec<f32>,
}

/// Computes column-width fractions for every table row block. Column weights
/// come from the longest cell text in each column across the whole table run,
/// clamped to 15%..60% of the available width.
fn build_table_runs(blocks: &[SemanticBlock]) -> HashMap<usize, TableRunLayout> {
    let mut runs = HashMap::new();
    let mut index = 0usize;
    while index < blocks.len() {
        let SemanticBlock::TableRow { char_offset, .. } = &blocks[index] else {
            index += 1;
            continue;
        };
        let start = index;
        let mut end = index;
        while end < blocks.len() && matches!(blocks[end], SemanticBlock::TableRow { .. }) {
            end += 1;
        }
        let column_count = blocks[start..end]
            .iter()
            .filter_map(|block| match block {
                SemanticBlock::TableRow { cells, .. } => Some(cells.len()),
                _ => None,
            })
            .max()
            .unwrap_or(1)
            .max(1);
        let mut weights = vec![1.0f32; column_count];
        for block in &blocks[start..end] {
            if let SemanticBlock::TableRow { cells, .. } = block {
                for (column, cell) in cells.iter().enumerate() {
                    if column >= column_count {
                        break;
                    }
                    let chars: usize = cell.iter().map(|span| span.text.chars().count()).sum();
                    if chars > 0 && chars as f32 > weights[column] {
                        weights[column] = chars as f32;
                    }
                }
            }
        }
        let fractions = table_column_fractions(&weights);
        for row_index in start..end {
            runs.insert(
                row_index,
                TableRunLayout {
                    table_id: *char_offset,
                    column_count,
                    fractions: fractions.clone(),
                },
            );
        }
        index = end;
    }
    runs
}

fn table_column_fractions(weights: &[f32]) -> Vec<f32> {
    let count = weights.len();
    if count == 0 {
        return Vec::new();
    }
    let min_fraction = 0.15f32.min(1.0 / count as f32);
    let max_fraction = 0.60f32.max(1.0 / count as f32);
    let weights: Vec<f32> = weights.iter().map(|weight| weight.max(0.01)).collect();
    let mut fractions = vec![0.0f32; count];
    let mut fixed = vec![false; count];
    for _ in 0..=count {
        let fixed_sum: f32 = (0..count)
            .filter(|&index| fixed[index])
            .map(|index| fractions[index])
            .sum();
        let budget = (1.0 - fixed_sum).max(0.0);
        let free_total: f32 = (0..count)
            .filter(|&index| !fixed[index])
            .map(|index| weights[index])
            .sum();
        let free_count = (0..count).filter(|&index| !fixed[index]).count();
        if free_count == 0 || budget <= 0.0 {
            break;
        }
        let mut changed = false;
        for index in 0..count {
            if fixed[index] {
                continue;
            }
            let share = if free_total > 0.0 {
                budget * weights[index] / free_total
            } else {
                budget / free_count as f32
            };
            let clamped = share.clamp(min_fraction, max_fraction);
            fractions[index] = clamped;
            if clamped < share - 0.0001 {
                // Hit the maximum width cap.
                fixed[index] = true;
                changed = true;
            } else if clamped > share + 0.0001 {
                if min_fraction * free_count as f32 <= budget + 0.0001 {
                    fixed[index] = true;
                    changed = true;
                } else {
                    // The minimum cannot be paid for everyone; stay proportional.
                    fractions[index] = share;
                }
            }
        }
        if !changed {
            break;
        }
    }
    // When the caps leave less than the full width (e.g. a two-column table
    // with one column capped at 60%), keep the slack instead of exceeding caps.
    let sum: f32 = fractions.iter().sum();
    if sum > 1.0 + 0.0001 {
        for fraction in &mut fractions {
            *fraction /= sum;
        }
    }
    fractions
}

#[allow(clippy::too_many_arguments)]
fn append_table_row(
    flow: &mut Vec<FlowLine>,
    cells: &[Vec<TextSpan>],
    header: bool,
    table_id: u64,
    row_id: u64,
    column_widths: &[f32],
    column_gap: f32,
    config: &LayoutConfig,
    font_size: f32,
    measurer: &TextMeasurer,
    force_break_first: bool,
) {
    let content_width = config.content_width();
    let column_count = column_widths.len();
    let base_style = TextStyle::default();
    let mut cell_lines: Vec<Vec<FlowLine>> = Vec::with_capacity(column_count);
    let mut column_x = 0.0f32;
    for (column, &column_width) in column_widths.iter().enumerate() {
        let spans: &[TextSpan] = cells
            .get(column)
            .map(|spans| spans.as_slice())
            .unwrap_or(&[]);
        let chars = collect_inline_chars(spans, base_style, font_size, measurer);
        let right_indent = (content_width - column_x - column_width).max(0.0);
        let mut lines = wrap_text_run(
            &chars,
            config,
            font_size,
            column_x,
            right_indent,
            0.0,
            false,
            false,
            0.0,
        );
        for line in &mut lines {
            // wrap_text_run keeps glyph x relative to line.x; table lines
            // share one baseline row, so make glyph x absolute.
            for glyph in &mut line.glyphs {
                glyph.x += column_x;
            }
            line.x = column_x;
        }
        cell_lines.push(lines);
        column_x += column_width + column_gap;
    }
    let visual_lines = cell_lines
        .iter()
        .map(|lines| lines.len())
        .max()
        .unwrap_or(0)
        .max(1);
    for visual in 0..visual_lines {
        let mut glyphs: Vec<LayoutGlyph> = Vec::new();
        let mut height = 0.0f32;
        let mut line_font_size = font_size;
        for lines in &cell_lines {
            if let Some(cell_line) = lines.get(visual) {
                glyphs.extend(cell_line.glyphs.iter().cloned());
                height = height.max(cell_line.height);
                line_font_size = line_font_size.max(cell_line.font_size);
            }
        }
        if height <= 0.0 {
            height = font_size * config.line_height_multiplier;
        }
        flow.push(FlowLine {
            kind: LayoutLineKind::Text,
            glyphs,
            x: 0.0,
            width: content_width,
            height,
            font_size: line_font_size,
            space_before: 0.0,
            space_after: 0.0,
            force_page_break: force_break_first && visual == 0,
            char_offset_start: row_id,
            char_offset_end: row_id + 1,
            block: None,
            keep_with_next: 0.0,
            code_line_number: None,
            code_overflow: false,
            table: Some(TableFlowMeta {
                table_id,
                row_id,
                is_header: header,
                row_first: visual == 0,
                row_last: false,
            }),
        });
    }
    flow.push(FlowLine {
        kind: LayoutLineKind::TableDivider,
        glyphs: Vec::new(),
        x: 0.0,
        width: content_width,
        height: (font_size * 0.5).max(6.0),
        font_size,
        space_before: 0.0,
        space_after: 0.0,
        force_page_break: false,
        char_offset_start: row_id,
        char_offset_end: row_id + 1,
        block: None,
        keep_with_next: 0.0,
        code_line_number: None,
        code_overflow: false,
        table: Some(TableFlowMeta {
            table_id,
            row_id,
            is_header: header,
            row_first: false,
            row_last: true,
        }),
    });
}

fn place_flow_line(
    placed: &mut Vec<PlacedLine>,
    flow_line: FlowLine,
    y: f32,
    gap: f32,
) -> f32 {
    // Keep a block's top padding (including the code badge strip) even when
    // the block starts at the top of a fresh page; ordinary spacing at a page
    // top is still dropped.
    let top_inset = if placed.is_empty() {
        flow_line
            .block
            .as_ref()
            .filter(|block| block.starts_block)
            .map(flow_block_padding_top)
            .unwrap_or(0.0)
    } else {
        gap
    };
    let line_y = y + top_inset;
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
            code_line_number: flow_line.code_line_number,
            code_overflow: flow_line.code_overflow,
        },
        block: flow_line.block,
        space_after,
    });
    line_y + flow_line.height + space_after
}

fn pack_pages(chapter_index: usize, flow: Vec<FlowLine>, config: &LayoutConfig) -> Vec<PageLayout> {
    let content_width = config.content_width();
    let content_height = config.content_height();
    let mut pages: Vec<PageLayout> = Vec::new();
    let mut placed: Vec<PlacedLine> = Vec::new();
    let mut y = 0.0f32;

    // Height needed to keep each table row (and a header row together with
    // its first following data row) on one page.
    let mut keep_heights: Vec<Option<f32>> = vec![None; flow.len()];
    {
        let mut index = 0usize;
        while index < flow.len() {
            let Some(meta) = flow[index].table.clone() else {
                index += 1;
                continue;
            };
            if !meta.row_first {
                index += 1;
                continue;
            }
            let key = (meta.table_id, meta.row_id);
            let mut cursor = index;
            let mut height = 0.0f32;
            while cursor < flow.len() {
                let same = flow[cursor]
                    .table
                    .as_ref()
                    .is_some_and(|candidate| (candidate.table_id, candidate.row_id) == key);
                if !same {
                    break;
                }
                if cursor > index {
                    height += flow[cursor].space_before;
                }
                height += flow[cursor].height + flow[cursor].space_after;
                cursor += 1;
            }
            let mut keep = height;
            if meta.is_header && cursor < flow.len() {
                if let Some(next_meta) = flow[cursor].table.as_ref() {
                    if next_meta.table_id == meta.table_id
                        && !next_meta.is_header
                        && next_meta.row_first
                    {
                        let next_key = (next_meta.table_id, next_meta.row_id);
                        let mut next_height = flow[cursor].space_before;
                        let mut next_cursor = cursor;
                        while next_cursor < flow.len() {
                            let same = flow[next_cursor].table.as_ref().is_some_and(|candidate| {
                                (candidate.table_id, candidate.row_id) == next_key
                            });
                            if !same {
                                break;
                            }
                            if next_cursor > cursor {
                                next_height += flow[next_cursor].space_before;
                            }
                            next_height +=
                                flow[next_cursor].height + flow[next_cursor].space_after;
                            next_cursor += 1;
                        }
                        keep += next_height;
                    }
                }
            }
            keep_heights[index] = Some(keep);
            index += 1;
        }
    }

    let mut header_cache: Option<(u64, Vec<FlowLine>)> = None;
    for (index, flow_line) in flow.into_iter().enumerate() {
        let mut gap_before = if placed.is_empty() {
            0.0
        } else {
            flow_line.space_before
        };
        let keep = keep_heights[index];
        let needs_new_page = if flow_line.force_page_break {
            true
        } else {
            match keep {
                Some(keep_height) if keep_height <= content_height + 0.01 => {
                    y + gap_before + keep_height > content_height + 0.01
                }
                _ if flow_line.keep_with_next > 0.0
                    && flow_line.keep_with_next <= content_height + 0.01 =>
                {
                    y + gap_before + flow_line.keep_with_next > content_height + 0.01
                }
                _ => y + gap_before + flow_line.height > content_height + 0.01,
            }
        };
        let mut broke = false;
        if !placed.is_empty() && needs_new_page {
            let origin = config.page_origin(pages.len());
            finish_page(
                chapter_index,
                content_width,
                content_height,
                origin,
                &mut placed,
                &mut pages,
            );
            y = 0.0;
            gap_before = 0.0;
            broke = true;
        }
        // Repeat the current table header at the top of a new page when a
        // data row continues the same table across a page break.
        if broke {
            if let Some(meta) = flow_line.table.as_ref() {
                if !meta.is_header {
                    let cached = header_cache.take();
                    match cached {
                        Some((table_id, cached_lines))
                            if table_id == meta.table_id && !cached_lines.is_empty() =>
                        {
                            for cached_line in cached_lines.clone() {
                                let mut repeated = cached_line;
                                repeated.table = None;
                                repeated.force_page_break = false;
                                y = place_flow_line(&mut placed, repeated, y, 0.0);
                            }
                            header_cache = Some((table_id, cached_lines));
                            gap_before = flow_line.space_before;
                        }
                        Some((table_id, cached_lines)) if table_id == meta.table_id => {
                            header_cache = Some((table_id, cached_lines));
                        }
                        _ => {}
                    }
                }
            }
        }
        // Remember header lines so they can be redrawn on later pages.
        if let Some(meta) = flow_line.table.as_ref() {
            if meta.is_header {
                if meta.row_first || header_cache.is_none() {
                    header_cache = Some((meta.table_id, Vec::new()));
                }
                if let Some((table_id, lines)) = header_cache.as_mut() {
                    if *table_id == meta.table_id {
                        lines.push(flow_line.clone());
                    }
                }
            }
        }
        y = place_flow_line(&mut placed, flow_line, y, gap_before);
    }

    let origin = config.page_origin(pages.len());
    finish_page(
        chapter_index,
        content_width,
        content_height,
        origin,
        &mut placed,
        &mut pages,
    );
    pages
}

/// Convenience helper returning the page containing a given character offset.
///
/// Offsets that fall into the newline/paragraph gap between two pages belong
/// to the preceding page; offsets before the first page safely map to page 0.
pub fn find_page_for_offset(pages: &[PageLayout], offset: u64) -> Option<usize> {
    if pages.is_empty() {
        return None;
    }
    let idx = pages.partition_point(|page| page.char_offset_start <= offset);
    Some(idx.saturating_sub(1))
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
    fn first_line_indent_aligns_with_glyph_width() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(220.0, 600.0, 18.0);
        let text = "一二三四五六七八九十一二三四五六七八九十一二三四五六七八九十";
        let block = SemanticBlock::Paragraph {
            spans: vec![TextSpan {
                text: text.to_string(),
                style: TextStyle {
                    first_line_indent: true,
                    ..TextStyle::default()
                },
                char_offset: 0,
            }],
            char_offset: 0,
            char_len: text.chars().count() as u64,
        };
        let pages = paginate_chapter(0, &[block], &config, &measurer, None);
        let lines = &pages[0].lines;
        assert!(lines.len() >= 2, "text must wrap to at least two lines");
        let first_line_first_x = lines[0].x + lines[0].glyphs[0].x;
        let second_line_third_x = lines[1].x + lines[1].glyphs[2].x;
        assert!(
            (first_line_first_x - second_line_third_x).abs() < 0.05,
            "first-line indent must equal two CJK glyph advances: {} vs {}",
            first_line_first_x,
            second_line_third_x
        );
    }

    #[test]
    fn fullwidth_space_prefix_disables_extra_first_line_indent() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(220.0, 600.0, 18.0);
        let text = "　　自带缩进的段落内容一二三四五六七八九十一二三四五六七八九十";
        let block = SemanticBlock::Paragraph {
            spans: vec![TextSpan {
                text: text.to_string(),
                style: TextStyle {
                    first_line_indent: true,
                    ..TextStyle::default()
                },
                char_offset: 0,
            }],
            char_offset: 0,
            char_len: text.chars().count() as u64,
        };
        let pages = paginate_chapter(0, &[block], &config, &measurer, None);
        let line = &pages[0].lines[0];
        assert_eq!(line.glyphs[0].ch, '\u{3000}');
        assert!(
            line.x.abs() < 0.001,
            "fullwidth prefix must suppress extra first-line indent, got {}",
            line.x
        );
        let cjk_width = measurer.width('中', TextStyle::default(), 18.0);
        assert!(
            line.glyphs[0].width <= cjk_width + 0.05,
            "no extra indent glyph width should be added"
        );
    }

    #[test]
    fn mixed_inline_styles_keep_uniform_line_spacing() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(200.0, 600.0, 18.0);
        assert!((config.line_height_multiplier - 1.45).abs() < 0.001);
        let base_style = TextStyle::default();
        let large_style = TextStyle {
            font_size_percent: 110,
            ..TextStyle::default()
        };
        let block = SemanticBlock::Paragraph {
            spans: vec![
                TextSpan {
                    text: "混合样式行距测试".to_string(),
                    style: base_style,
                    char_offset: 0,
                },
                TextSpan {
                    text: "稍大字号强调内容".to_string(),
                    style: large_style,
                    char_offset: 8,
                },
                TextSpan {
                    text: "后续普通正文一二三四五六七八九十".to_string(),
                    style: base_style,
                    char_offset: 16,
                },
            ],
            char_offset: 0,
            char_len: 34,
        };
        let pages = paginate_chapter(0, &[block], &config, &measurer, None);
        let lines: Vec<&LayoutLine> = pages
            .iter()
            .flat_map(|page| page.lines.iter())
            .filter(|line| matches!(line.kind, LayoutLineKind::Text))
            .collect();
        assert!(lines.len() >= 2, "mixed style paragraph must wrap");
        // Only inspect lines on the same page where vertical steps apply.
        let mut checked_steps = 0usize;
        for page in &pages {
            let text_lines: Vec<&LayoutLine> = page
                .lines
                .iter()
                .filter(|line| matches!(line.kind, LayoutLineKind::Text))
                .collect();
            for pair in text_lines.windows(2) {
                let step = pair[1].y - pair[0].y;
                assert!(
                    (step - 18.0 * 1.45).abs() < 0.05,
                    "line step must stay uniform, got {step}"
                );
                checked_steps += 1;
            }
        }
        assert!(checked_steps >= 1, "expected wrapped lines sharing a page");
        for line in &lines {
            assert!(
                (line.height - 18.0 * 1.45).abs() < 0.05,
                "mixed inline styles must not change row height: {}",
                line.height
            );
        }
    }

    #[test]
    fn paragraph_block_gap_uses_065_em() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(300.0, 600.0, 18.0);
        let blocks = vec![paragraph_block("第一段", 0), paragraph_block("第二段", 4)];
        let pages = paginate_chapter(0, &blocks, &config, &measurer, None);
        let lines = &pages[0].lines;
        assert_eq!(lines.len(), 2);
        let first_bottom = lines[0].y + lines[0].height;
        let gap = lines[1].y - first_bottom;
        assert!(
            (gap - 18.0 * 0.65).abs() < 0.05,
            "paragraph gap should be 0.65em, got {gap}"
        );
    }

    #[test]
    fn prose_source_newlines_are_normalized_not_split_into_blocks() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(400.0, 400.0, 18.0);
        let block = paragraph_block("中文\n继续hello\r\nworld", 0);
        let pages = paginate_chapter(0, &[block], &config, &measurer, None);
        let lines = &pages[0].lines;
        assert_eq!(lines.len(), 1, "source newline must not split one paragraph");
        assert_eq!(lines[0].text(), "中文继续hello world");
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
    fn anchor_option_does_not_force_page_breaks() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(180.0, 160.0, 18.0);
        let text = "一二三四五六七八九十，一二三四五六七八九十。一二三四五六七八九十，一二三四五六七八九十。一二三四五六七八九十，一二三四五六七八九十。一二三四五六七八九十，一二三四五六七八九十。";
        let block = paragraph_block(text, 100);
        let natural = paginate_chapter(0, std::slice::from_ref(&block), &config, &measurer, None);
        assert!(natural.len() > 1);
        let anchor = natural[1].char_offset_start;
        let anchored =
            paginate_chapter(0, &[block], &config, &measurer, Some(anchor));
        assert_eq!(anchored, natural, "anchor must not alter natural pagination");
    }

    #[test]
    fn reflow_preserves_all_characters_without_gaps() {
        let measurer = TextMeasurer::shared();
        let text = "春风又绿江南岸，明月何时照我还。小桥流水人家，古道西风瘦马。\
夕阳西下，断肠人在天涯。读书破万卷，下笔如有神。会当凌绝顶，一览众山小。";
        let mut blocks = Vec::new();
        let mut offset = 0u64;
        for index in 0..12 {
            let paragraph = format!("第{index}段：{text}");
            let len = paragraph.chars().count() as u64;
            blocks.push(paragraph_block(&paragraph, offset));
            offset += len + 1;
        }
        let expected: String = blocks
            .iter()
            .flat_map(|block| block.spans().iter())
            .flat_map(|span| span.text.chars())
            .collect();
        for font_size in [14.0, 18.0, 24.0, 30.0] {
            let config = LayoutConfig::new(220.0, 320.0, font_size);
            let pages = paginate_chapter(0, &blocks, &config, &measurer, Some(offset / 2));
            assert!(!pages.is_empty());
            let actual: String = pages
                .iter()
                .flat_map(|page| page.lines.iter())
                .flat_map(|line| line.glyphs.iter())
                .map(|glyph| glyph.ch)
                .collect();
            assert_eq!(
                actual, expected,
                "font_size={font_size} reflow must preserve every character"
            );
        }
    }

    #[test]
    fn find_page_handles_inter_paragraph_gap_offsets() {
        let page = |page_index: usize, start: u64, end: u64| PageLayout {
            chapter_index: 0,
            page_index,
            char_offset_start: start,
            char_offset_end: end,
            width: 200.0,
            height: 200.0,
            content_origin: [0.0, 0.0],
            lines: Vec::new(),
            block_boxes: Vec::new(),
        };
        let pages = vec![page(0, 10, 149), page(1, 151, 300)];
        assert_eq!(find_page_for_offset(&pages, 150), Some(0));
        assert_eq!(find_page_for_offset(&pages, 149), Some(0));
        assert_eq!(find_page_for_offset(&pages, 151), Some(1));
        assert_eq!(find_page_for_offset(&pages, 999), Some(1));
        assert_eq!(find_page_for_offset(&pages, 0), Some(0));
        assert_eq!(find_page_for_offset(&[], 150), None);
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
        assert!(
            (first_box.y + first_box.height - config.content_height()).abs() < 0.01,
            "split top fragment must reach the page bottom edge"
        );
        let second_box = &pages[1].block_boxes[0];
        assert!(!second_box.rounded_top);
        assert!(
            second_box.y.abs() < 0.01,
            "split bottom fragment must start at the page top edge"
        );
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
    fn code_block_expands_tabs_to_four_column_stops() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(320.0, 600.0, 18.0);
        let text = "\tsecond\n    second\na\tb";
        let block = sample_code_block(text, 0);
        let pages = paginate_chapter(0, &[block], &config, &measurer, None);
        let lines = &pages[0].lines;
        assert_eq!(lines.len(), 3, "each physical line must occupy one row");
        let x_of = |line: &LayoutLine, ch: char| {
            line.x + line.glyphs.iter().find(|g| g.ch == ch).unwrap().x
        };
        let tab_second = x_of(&lines[0], 's');
        let space_second = x_of(&lines[1], 's');
        assert!(
            (tab_second - space_second).abs() < 0.05,
            "tab and 4-space indent must align: {tab_second} vs {space_second}"
        );
        // `a\tb`: after 'a' (col 1) tab expands to 3 spaces => 'b' at col 4.
        let a_x = x_of(&lines[2], 'a');
        let b_x = x_of(&lines[2], 'b');
        let space_width = measurer.width(
            ' ',
            TextStyle {
                code: true,
                font_kind: FontKind::Monospace,
                font_size_percent: 100,
                ..TextStyle::default()
            },
            lines[2].font_size,
        );
        assert!(
            ((b_x - a_x) - space_width * 4.0).abs() < 0.1,
            "tab stop must advance to next multiple of 4 columns"
        );
        // Expanded spaces keep the original tab char offset for mapping.
        let line2 = &lines[2];
        let tab_space = line2.glyphs.iter().find(|g| g.ch == ' ').unwrap();
        assert_eq!(tab_space.char_offset, 20);
        assert_eq!(tab_space.ch, ' ');
    }

    #[test]
    fn wrapped_code_line_preserves_leading_indent() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(180.0, 600.0, 18.0);
        let text = "    let alpha = beta + gamma + delta + epsilon;";
        let block = sample_code_block(text, 0);
        let pages = paginate_chapter(0, &[block], &config, &measurer, None);
        let lines = &pages[0].lines;
        assert!(lines.len() >= 2, "long indented code line must wrap");
        let first = &lines[0];
        let first_nonspace = first
            .glyphs
            .iter()
            .find(|g| g.ch != ' ')
            .expect("indented line has code text");
        let first_text_x = first.x + first_nonspace.x;
        assert_eq!(first.glyphs[0].ch, ' ');
        let second = &lines[1];
        let second_first = second.glyphs.first().expect("continuation has glyphs");
        let second_x = second.x + second_first.x;
        assert!(
            (first_text_x - second_x).abs() < 0.05,
            "continuation line must align with first non-space char: {second_x} vs {first_text_x}"
        );
    }

    #[test]
    fn code_block_stays_left_aligned_when_style_requests_center() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(300.0, 600.0, 18.0);
        let text = "fn main() {\n    let x = 1;\n}";
        let style = BlockStyle {
            preserve_whitespace: true,
            font_size_percent: 90,
            text_align: TextAlign::Center,
            padding: [0, 0, 0, 12],
            ..BlockStyle::default()
        };
        let block = SemanticBlock::CodeBlock {
            text: text.to_string(),
            spans: vec![TextSpan {
                text: text.to_string(),
                style: TextStyle {
                    text_align: TextAlign::Center,
                    ..TextStyle::default()
                },
                char_offset: 0,
            }],
            language: None,
            style,
            char_offset: 0,
            char_len: text.chars().count() as u64,
        };
        let pages = paginate_chapter(0, &[block], &config, &measurer, None);
        let lines = &pages[0].lines;
        assert_eq!(lines.len(), 3);
        for line in lines {
            assert!(
                (line.x - 12.0).abs() < 0.01,
                "code line must remain left-aligned at padding_left, got {}",
                line.x
            );
        }
        let indented = &lines[1];
        assert!(indented.text().starts_with("    let"));
        let first_nonspace_x = indented.x
            + indented
                .glyphs
                .iter()
                .find(|g| g.ch != ' ')
                .unwrap()
                .x;
        assert!(first_nonspace_x > indented.x + 10.0, "indentation preserved");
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
    fn code_block_language_reserves_badge_strip_and_query_returns_whole_block() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(300.0, 600.0, 18.0);
        let text = "fn main() {\n    println!(\"hi\");\n}";
        let pages = paginate_chapter(0, &[sample_code_block(text, 12)], &config, &measurer, None);
        let page = &pages[0];
        let code_box = page
            .block_boxes
            .iter()
            .find(|block| block.code_text.is_some())
            .expect("code block box");
        assert_eq!(code_box.language.as_deref(), Some("rust"));
        assert_eq!(code_box.code_text.as_deref(), Some(text));
        assert_eq!(code_box.code_char_offset, Some(12));
        assert!(code_box.rounded_top);
        // The language badge strip must sit above the first rendered code line.
        let first_line = &page.lines[0];
        assert!(
            first_line.y >= code_box.y + CODE_BADGE_TOP_RESERVE - 0.01,
            "first line y {} must clear badge strip at {}",
            first_line.y,
            code_box.y + CODE_BADGE_TOP_RESERVE
        );
        assert!(code_box.height >= CODE_BADGE_TOP_RESERVE);

        // Free-function and method query APIs return the exact whole block.
        let hit = code_block_at(
            page,
            code_box.x + code_box.width * 0.5,
            code_box.y + code_box.height * 0.5,
        )
        .expect("code block hit");
        assert_eq!(hit, CodeBlockHit {
            language: Some("rust".to_string()),
            text: text.to_string(),
            char_offset: 12,
        });
        assert_eq!(page.code_block_at(5.0, code_box.y + 5.0), Some(hit));
        assert!(code_block_at(page, -1.0, code_box.y + 5.0).is_none());
        assert!(code_block_at(page, f32::NAN, 0.0).is_none());

        // Split code blocks return their full cleaned text from every visible
        // fragment, while only the first fragment reserves the badge strip.
        let long_code = (0..12)
            .map(|index| format!("let value_{index} = compute({index});"))
            .collect::<Vec<_>>()
            .join("\n");
        let tiny = LayoutConfig::new(300.0, 140.0, 18.0);
        let split_pages = paginate_chapter(
            0,
            &[sample_code_block(&long_code, 99)],
            &tiny,
            &measurer,
            None,
        );
        assert!(split_pages.len() >= 2, "code block must split across pages");
        for (index, page) in split_pages.iter().enumerate() {
            let box_ = page
                .block_boxes
                .iter()
                .find(|block| block.code_text.is_some())
                .expect("split code box");
            assert_eq!(box_.code_text.as_deref(), Some(long_code.as_str()));
            assert_eq!(box_.rounded_top, index == 0);
            let hit = code_block_at(page, 4.0, box_.y + 4.0).expect("split code hit");
            assert_eq!(hit.language.as_deref(), Some("rust"));
            assert_eq!(hit.text, long_code);
            assert_eq!(hit.char_offset, 99);
        }
    }

    #[test]
    fn code_block_without_language_has_no_badge_strip() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(300.0, 600.0, 18.0);
        let mut block = sample_code_block("plain();", 3);
        if let SemanticBlock::CodeBlock { language, .. } = &mut block {
            *language = None;
        }
        let pages = paginate_chapter(0, &[block], &config, &measurer, None);
        let box_ = pages[0]
            .block_boxes
            .iter()
            .find(|block| block.code_text.is_some())
            .unwrap();
        assert!(box_.language.is_none());
        assert_eq!(box_.code_text.as_deref(), Some("plain();"));
        assert!(pages[0].lines[0].y < CODE_BADGE_TOP_RESERVE);
        let hit = code_block_at(&pages[0], 4.0, box_.y + 4.0).unwrap();
        assert!(hit.language.is_none());
        assert_eq!(hit.text, "plain();");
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
    fn small_images_keep_intrinsic_size_instead_of_upscaling() {
        let measurer = TextMeasurer::shared();
        let config =
            LayoutConfig::new(360.0, 600.0, 16.0).with_image_size("images/icon.png", 48, 32);
        let icon = SemanticBlock::Image {
            src: "images/icon.png".to_string(),
            width: None,
            height: None,
            char_offset: 0,
            char_len: 0,
        };
        let pages = paginate_chapter(0, &[icon], &config, &measurer, None);
        let image_line = pages[0]
            .lines
            .iter()
            .find(|line| matches!(line.kind, LayoutLineKind::Image { .. }))
            .expect("image line");
        assert!((image_line.width - 48.0).abs() < 0.01, "width={}", image_line.width);
        assert!((image_line.height - 32.0).abs() < 0.01, "height={}", image_line.height);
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

    fn table_row(cells: &[&str], header: bool, offset: u64) -> SemanticBlock {
        let mut cursor = offset;
        let mut spans_cells = Vec::new();
        for cell in cells {
            let len = cell.chars().count() as u64;
            spans_cells.push(vec![TextSpan {
                text: (*cell).to_string(),
                style: TextStyle {
                    bold: header,
                    ..TextStyle::default()
                },
                char_offset: cursor,
            }]);
            cursor += len;
        }
        SemanticBlock::TableRow {
            cells: spans_cells,
            header,
            char_offset: offset,
            char_len: cursor - offset,
        }
    }

    #[test]
    fn table_rows_wrap_cells_inside_adaptive_columns() {
        let blocks = vec![
            table_row(&["ID", "Command line option", "Description"], true, 0),
            table_row(
                &[
                    "1",
                    "--very-long-option-name-without-any-space",
                    "This description is long enough to wrap over several lines inside its own column.",
                ],
                false,
                40,
            ),
            table_row(&["2", "--port", "端口"], false, 160),
        ];
        let config = LayoutConfig::new(320.0, 640.0, 18.0).with_padding(16.0, 20.0);
        let measurer = TextMeasurer::shared();
        let pages = paginate_chapter(0, &blocks, &config, &measurer, None);
        let content_width = config.content_width();
        let text_lines: Vec<&LayoutLine> = pages
            .iter()
            .flat_map(|page| page.lines.iter())
            .filter(|line| matches!(line.kind, LayoutLineKind::Text))
            .collect();
        assert!(text_lines.len() > blocks.len(), "long cells must wrap");
        for line in &text_lines {
            let mut last_x = -1.0f32;
            for glyph in &line.glyphs {
                assert!(glyph.x >= 0.0, "glyph must start inside the page");
                assert!(
                    glyph.x + glyph.width <= content_width + 0.5,
                    "glyph overflows right edge: {:?} at {} width {}",
                    glyph.ch,
                    glyph.x,
                    glyph.width
                );
                assert!(
                    glyph.x + 0.01 >= last_x,
                    "glyph x order must be ascending on one table row"
                );
                last_x = glyph.x;
            }
        }
        let dividers = pages
            .iter()
            .flat_map(|page| page.lines.iter())
            .filter(|line| matches!(line.kind, LayoutLineKind::TableDivider))
            .count();
        assert_eq!(dividers, 3, "one bottom divider per row");

        let runs = build_table_runs(&blocks);
        let fractions = &runs.get(&0).expect("table run must exist").fractions;
        assert_eq!(fractions.len(), 3);
        assert!((fractions.iter().sum::<f32>() - 1.0).abs() < 0.01);
        for &fraction in fractions {
            assert!(
                (0.15 - 1e-3..=0.60 + 1e-3).contains(&fraction),
                "column fraction out of range: {fraction}"
            );
        }
    }

    #[test]
    fn long_tables_repeat_header_and_keep_rows_together() {
        let mut blocks = vec![table_row(&["名称", "说明"], true, 0)];
        let mut offset = 20u64;
        for index in 0..30 {
            let name = format!("item-{index}");
            let description = format!(
                "第{index}行说明文字，包含足够长的内容用于验证单元格内部独立折行与整行不跨页。"
            );
            let len = name.chars().count() as u64 + description.chars().count() as u64;
            blocks.push(table_row(&[&name, &description], false, offset));
            offset += len + 1;
        }
        let config = LayoutConfig::new(260.0, 280.0, 16.0).with_padding(12.0, 12.0);
        let measurer = TextMeasurer::shared();
        let pages = paginate_chapter(0, &blocks, &config, &measurer, None);
        assert!(
            pages.len() >= 3,
            "30 rows must span several pages, got {}",
            pages.len()
        );

        // Every page starts with the table header (repeated on later pages).
        for page in &pages {
            let first_text: String = page
                .lines
                .iter()
                .filter(|line| matches!(line.kind, LayoutLineKind::Text))
                .take(1)
                .flat_map(|line| line.glyphs.iter().map(|glyph| glyph.ch))
                .collect();
            assert!(
                first_text.contains("名称"),
                "page {} must start with the header, got {first_text:?}",
                page.page_index
            );
        }

        // Each data row stays on one page.
        for block in &blocks[1..] {
            let start = block.char_offset();
            let end = start + block.char_len();
            let pages_with_row: Vec<usize> = pages
                .iter()
                .filter(|page| {
                    page.lines.iter().any(|line| {
                        line.glyphs
                            .iter()
                            .any(|glyph| glyph.char_offset >= start && glyph.char_offset < end)
                    })
                })
                .map(|page| page.page_index)
                .collect();
            assert_eq!(
                pages_with_row.len(),
                1,
                "row at offset {start} must stay on one page: {pages_with_row:?}"
            );
        }
    }

    fn heading_block(text: &str, offset: u64) -> SemanticBlock {
        SemanticBlock::Heading {
            level: 2,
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
    fn headings_move_to_next_page_when_following_line_does_not_fit() {
        let measurer = TextMeasurer::shared();
        let config = LayoutConfig::new(300.0, 160.0, 18.0);
        let blocks = vec![
            paragraph_block("P1", 0),
            paragraph_block("P2", 10),
            paragraph_block("P3", 20),
            heading_block("Keep me", 30),
            paragraph_block("Body after heading", 40),
        ];
        let pages = paginate_chapter(0, &blocks, &config, &measurer, None);
        assert_eq!(pages.len(), 2, "heading must move with its body to page 2");
        assert!(
            !pages[0].text().contains("Keep me"),
            "heading must not be left alone at the page bottom"
        );
        assert!(
            pages[1].lines[0].text().contains("Keep me"),
            "page 2 must start with the heading"
        );
        assert!(pages[1].text().contains("Body after heading"));
        assert!(pages.iter().all(|page| !page.lines.is_empty()));

        // A heading at the very end of a chapter has no following line and
        // stays where it fits.
        let tail_blocks = vec![paragraph_block("Only paragraph", 0), heading_block("Final", 20)];
        let tail_config = LayoutConfig::new(300.0, 400.0, 18.0);
        let tail_pages = paginate_chapter(0, &tail_blocks, &tail_config, &measurer, None);
        assert_eq!(tail_pages.len(), 1);
        assert!(tail_pages[0].text().contains("Final"));
    }

    #[test]
    fn definition_body_paragraph_is_indented_from_term() {
        let mut term = TextStyle::default();
        term.bold = true;
        let mut body = TextStyle::default();
        body.left_indent_em_x10 = 20;
        let blocks = vec![
            SemanticBlock::Paragraph {
                spans: vec![TextSpan {
                    text: "术语".to_string(),
                    style: term,
                    char_offset: 0,
                }],
                char_offset: 0,
                char_len: 2,
            },
            SemanticBlock::Paragraph {
                spans: vec![TextSpan {
                    text: "定义内容".to_string(),
                    style: body,
                    char_offset: 3,
                }],
                char_offset: 3,
                char_len: 4,
            },
        ];
        let config = LayoutConfig::new(320.0, 320.0, 18.0).with_padding(10.0, 10.0);
        let measurer = TextMeasurer::shared();
        let pages = paginate_chapter(0, &blocks, &config, &measurer, None);
        let lines: Vec<&LayoutLine> = pages
            .iter()
            .flat_map(|page| page.lines.iter())
            .filter(|line| matches!(line.kind, LayoutLineKind::Text))
            .collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].glyphs.iter().all(|glyph| glyph.style.bold));
        assert!(lines[1].glyphs.iter().all(|glyph| !glyph.style.bold));
        let term_x = lines[0].x + lines[0].glyphs[0].x;
        let body_x = lines[1].x + lines[1].glyphs[0].x;
        assert!(
            body_x - term_x > 20.0,
            "definition body must be indented from its term ({term_x} vs {body_x})"
        );
    }

    #[test]
    fn scripts_shrink_shift_and_keep_selection_boxes_on_glyphs() {
        let mut sup = TextStyle::default();
        sup.superscript = true;
        let mut sub = TextStyle::default();
        sub.subscript = true;
        let plain = TextStyle::default();
        let blocks = vec![SemanticBlock::Paragraph {
            spans: vec![
                TextSpan {
                    text: "E=mc".to_string(),
                    style: plain,
                    char_offset: 0,
                },
                TextSpan {
                    text: "2".to_string(),
                    style: sup,
                    char_offset: 4,
                },
                TextSpan {
                    text: " H".to_string(),
                    style: plain,
                    char_offset: 5,
                },
                TextSpan {
                    text: "2".to_string(),
                    style: sub,
                    char_offset: 7,
                },
                TextSpan {
                    text: "O".to_string(),
                    style: plain,
                    char_offset: 8,
                },
            ],
            char_offset: 0,
            char_len: 9,
        }];
        let config = LayoutConfig::new(320.0, 320.0, 18.0).with_padding(0.0, 0.0);
        let measurer = TextMeasurer::shared();
        let pages = paginate_chapter(0, &blocks, &config, &measurer, None);
        assert_eq!(pages.len(), 1);
        let line = pages[0]
            .lines
            .iter()
            .find(|line| matches!(line.kind, LayoutLineKind::Text))
            .expect("text line");
        let glyph = |offset: u64| {
            line.glyphs
                .iter()
                .find(|glyph| glyph.char_offset == offset)
                .expect("glyph")
        };
        let base = glyph(0);
        let sup_glyph = glyph(4);
        let sub_glyph = glyph(7);
        assert!(sup_glyph.style.superscript && !sup_glyph.style.subscript);
        assert!(sub_glyph.style.subscript && !sub_glyph.style.superscript);
        assert!((base.font_size - 18.0).abs() < 0.01);
        assert!(
            (sup_glyph.font_size - 12.6).abs() < 0.01,
            "superscript glyph is 70% size: {}",
            sup_glyph.font_size
        );
        assert!((sub_glyph.font_size - 12.6).abs() < 0.01);

        let index =
            crate::selection::GlyphHitBoxIndex::from_page_layout(&pages[0], [320.0, 320.0]);
        let line_boxes = &index.lines()[0];
        assert_eq!(line_boxes.glyphs.len(), line.glyphs.len());
        let box_for = |offset: u64| {
            line_boxes
                .glyphs
                .iter()
                .find(|glyph| glyph.char_offset == offset)
                .expect("hit box")
        };
        let base_box = box_for(0);
        let sup_box = box_for(4);
        let sub_box = box_for(7);
        assert_eq!(index.glyph_at_offset(4).map(|glyph| glyph.ch), Some('2'));
        assert!(sup_box.rect.height < base_box.rect.height);
        assert!(sub_box.rect.height < base_box.rect.height);
        assert!(
            sup_box.rect.y + sup_box.rect.height * 0.5
                < sub_box.rect.y + sub_box.rect.height * 0.5,
            "superscript box sits above subscript box"
        );
        for script_box in [sup_box, sub_box] {
            assert!(script_box.rect.y >= line_boxes.bounds.y - 0.01);
            assert!(script_box.rect.bottom() <= line_boxes.bounds.bottom() + 0.01);
            let hit = index
                .hit_test(
                    script_box.rect.x + script_box.rect.width * 0.5,
                    script_box.rect.y + script_box.rect.height * 0.5,
                )
                .expect("hit inside script glyph box");
            assert_eq!(hit.char_offset, script_box.char_offset);
        }
    }

    #[test]
    fn code_wrap_toggle_controls_line_count_and_overflow_markers() {
        let measurer = TextMeasurer::shared();
        let long_line = "let very_long_line = compute_alpha_beta_gamma_delta_epsilon_zeta_eta_theta();";
        let text = format!("{long_line}\nlet y = 2;");
        let first_len = long_line.chars().count() as u64;

        let wrap_config = LayoutConfig::new(180.0, 600.0, 18.0).with_code_block_wrap(true);
        let wrap_pages = paginate_chapter(
            0,
            &[sample_code_block(&text, 7)],
            &wrap_config,
            &measurer,
            None,
        );
        let wrap_lines: Vec<&LayoutLine> = wrap_pages.iter().flat_map(|page| &page.lines).collect();
        assert!(
            wrap_lines.len() > 2,
            "wrapping ON must split the long source line, got {} rows",
            wrap_lines.len()
        );
        assert!(wrap_lines.iter().all(|line| !line.code_overflow));
        assert_eq!(wrap_pages[0].code_overflow_extent(), 0.0);
        // Wrapping preserves raw glyph offsets: the long line still starts at
        // its original block offset and wraps without inserting gutter glyphs.
        assert_eq!(wrap_lines[0].glyphs.first().unwrap().char_offset, 7);
        let wrapped_text: String = wrap_lines.iter().map(|line| line.text()).collect();
        assert_eq!(
            wrapped_text.replace('\n', ""),
            text.replace('\n', ""),
            "wrapping must preserve every source character"
        );

        let scroll_config = LayoutConfig::new(180.0, 600.0, 18.0).with_code_block_wrap(false);
        let scroll_pages = paginate_chapter(
            0,
            &[sample_code_block(&text, 7)],
            &scroll_config,
            &measurer,
            None,
        );
        let scroll_lines: Vec<&LayoutLine> = scroll_pages.iter().flat_map(|page| &page.lines).collect();
        assert_eq!(scroll_lines.len(), 2, "wrap OFF lays one row per physical source line");
        assert_eq!(scroll_lines[0].text(), long_line);
        assert!(scroll_lines[0].code_overflow);
        assert!(!scroll_lines[1].code_overflow);
        assert!(scroll_pages[0].code_overflow_extent() > 0.0);
        assert_eq!(scroll_lines[0].glyphs.first().unwrap().char_offset, 7);
        let first_last = scroll_lines[0].glyphs.last().unwrap().char_offset;
        let second_first = scroll_lines[1].glyphs.first().unwrap().char_offset;
        assert_eq!(second_first, first_last + 2, "newline offset stays raw ({first_len})");
        assert_eq!(scroll_lines[1].text(), "let y = 2;");
    }

    #[test]
    fn code_line_numbers_are_metadata_only_and_keep_offsets_and_panning() {
        let measurer = TextMeasurer::shared();
        let long_line = "let very_long_line = compute_alpha_beta_gamma_delta_epsilon_zeta_eta_theta();";
        let text = format!("{long_line}\nlet y = 2;");
        let base = LayoutConfig::new(180.0, 600.0, 18.0).with_code_block_wrap(false);
        let with_numbers = base.clone().with_code_line_numbers(true);

        let plain_pages = paginate_chapter(0, &[sample_code_block(&text, 11)], &base, &measurer, None);
        let number_pages =
            paginate_chapter(0, &[sample_code_block(&text, 11)], &with_numbers, &measurer, None);
        let plain_lines: Vec<&LayoutLine> = plain_pages.iter().flat_map(|p| &p.lines).collect();
        let number_lines: Vec<&LayoutLine> = number_pages.iter().flat_map(|p| &p.lines).collect();
        assert_eq!(plain_lines.len(), 2);
        assert_eq!(number_lines.len(), 2);

        let expected_gutter = code_line_number_gutter_width(2, plain_lines[0].font_size);
        for (index, (plain, number_line)) in plain_lines.iter().zip(&number_lines).enumerate() {
            let number = number_line.code_line_number.expect("line number metadata");
            assert_eq!(number.number as usize, index + 1);
            assert!(
                (number_line.x - (plain.x + expected_gutter)).abs() < 0.01,
                "code body shifts right by gutter width"
            );
            assert!(
                (number.right_x - (number_line.x - code_line_number_gap(plain.font_size))).abs()
                    < 0.01,
                "line number is right-aligned inside the gutter"
            );
            assert_eq!(number_line.text(), plain.text(), "line numbers never enter glyph text");
            let plain_offsets: Vec<u64> = plain.glyphs.iter().map(|g| g.char_offset).collect();
            let number_offsets: Vec<u64> =
                number_line.glyphs.iter().map(|g| g.char_offset).collect();
            assert_eq!(number_offsets, plain_offsets, "char_offset stays raw-code only");
            assert_eq!(number_line.code_overflow, plain.code_overflow);
        }
        // Page text excludes the metadata line numbers entirely.
        let expected_text = "let very_long_line = compute_alpha_beta_gamma_delta_epsilon_zeta_eta_theta();\nlet y = 2;\n";
        assert_eq!(number_pages[0].text(), expected_text);

        // Horizontal pan only shifts overflowing code rows, preserving glyphs
        // and anchors, and clamps to the layout's overflow extent.
        let page = &number_pages[0];
        let extent = page.code_overflow_extent();
        assert!(extent > 0.0);
        let half = page.with_code_pan(extent * 0.5);
        assert!((half.lines[0].x - (page.lines[0].x - extent * 0.5)).abs() < 0.01);
        assert!((half.lines[1].x - page.lines[1].x).abs() < 0.01);
        assert_eq!(half.lines[0].glyphs[0].char_offset, page.lines[0].glyphs[0].char_offset);
        assert_eq!(half.lines[0].text(), page.lines[0].text());
        assert!(half.lines[0].code_overflow);
        let clamped = page.with_code_pan(extent * 10.0);
        assert!((clamped.lines[0].x - (page.lines[0].x - extent)).abs() < 0.01);
    }

    #[test]
    fn code_block_anchor_offsets_are_identical_across_wrap_and_line_number_modes() {
        let measurer = TextMeasurer::shared();
        let first_line = "let first_value = 1;\n";
        let second_line = "let second = 2;\n";
        let third_line = "let third_value = 3;";
        let text = format!("{first_line}{second_line}{third_line}");
        let block_offset = 30u64;
        let anchor = block_offset + first_line.chars().count() as u64;
        let mut reference_offsets: Option<Vec<u64>> = None;

        for (wrap, show_numbers) in [(true, false), (true, true), (false, false), (false, true)] {
            let config = LayoutConfig::new(360.0, 400.0, 18.0)
                .with_code_block_wrap(wrap)
                .with_code_line_numbers(show_numbers);
            let pages = paginate_chapter(
                0,
                &[sample_code_block(&text, block_offset)],
                &config,
                &measurer,
                Some(anchor),
            );
            let anchor_page_index = find_page_for_offset(&pages, anchor)
                .expect("anchor offset must resolve to a page");
            let anchor_page = &pages[anchor_page_index];
            assert!(
                anchor_page
                    .lines
                    .iter()
                    .flat_map(|line| &line.glyphs)
                    .any(|glyph| glyph.char_offset == anchor),
                "anchor glyph must live on the located page (wrap={wrap}, numbers={show_numbers})"
            );
            let anchor_line = anchor_page
                .lines
                .iter()
                .find(|line| line.glyphs.first().is_some_and(|glyph| glyph.char_offset == anchor))
                .expect("anchor must start the second source line");
            assert_eq!(anchor_line.text(), "let second = 2;");
            if show_numbers {
                let number = anchor_line.code_line_number.expect("line number metadata");
                assert_eq!(number.number, 2);
            } else {
                assert!(anchor_line.code_line_number.is_none());
            }

            let offsets: Vec<u64> = pages
                .iter()
                .flat_map(|page| &page.lines)
                .flat_map(|line| &line.glyphs)
                .map(|glyph| glyph.char_offset)
                .collect();
            // Glyph offsets are raw code offsets (line-number glyphs never
            // enter `glyphs`), identical for both wrap and numbering modes.
            assert_eq!(offsets.len(), first_line.chars().count() + second_line.chars().count() + third_line.chars().count() - 2);
            match &reference_offsets {
                Some(reference) => assert_eq!(&offsets, reference),
                None => reference_offsets = Some(offsets),
            }
        }
    }

    #[test]
    fn split_block_boxes_stay_inside_content_box_and_clear_header_footer_insets() {
        let config = LayoutConfig::new(400.0, 600.0, 18.0)
            .with_insets(44.0, 24.0, 28.0, 24.0);
        let content_height = config.content_height();
        assert!((content_height - 528.0).abs() < 1e-4);
        let mut text = String::new();
        for index in 0..40 {
            if index > 0 {
                text.push('\n');
            }
            text.push_str(&format!("line_{index:02} = {index};"));
        }
        let block = sample_code_block(&text, 0);
        let pages = paginate_chapter(0, &[block], &config, &TextMeasurer::shared(), None);
        assert!(pages.len() >= 2, "code block must split across pages");
        let mut saw_split_tail = false;
        let mut saw_split_head = false;
        for page in &pages {
            assert!(
                (page.height - content_height).abs() < 1e-4,
                "page content height must exclude header/footer insets"
            );
            assert_eq!(page.content_origin[1], 44.0);
            for box_ in &page.block_boxes {
                assert!(box_.y >= -0.001, "box top must not go negative: {}", box_.y);
                assert!(
                    box_.y + box_.height <= content_height + 0.001,
                    "box bottom {} must not exceed content height {content_height}",
                    box_.y + box_.height
                );
                let viewport_top = page.content_origin[1] + box_.y;
                let viewport_bottom = page.content_origin[1] + box_.y + box_.height;
                assert!(
                    viewport_top >= config.padding_top - 0.001,
                    "fragment box must respect top safe area, got {viewport_top}"
                );
                assert!(
                    viewport_bottom <= config.viewport_height - config.padding_bottom + 0.001,
                    "fragment box must respect bottom safe area, got {viewport_bottom}"
                );
                if !box_.rounded_bottom {
                    saw_split_tail = true;
                    assert!(
                        (box_.y + box_.height - content_height).abs() < 0.01,
                        "split tail should reach content-box bottom, not past it"
                    );
                }
                if !box_.rounded_top {
                    saw_split_head = true;
                    assert!(
                        box_.y.abs() < 0.01,
                        "split head should start at content-box top"
                    );
                }
            }
        }
        assert!(saw_split_tail && saw_split_head);
    }

    #[test]
    fn asymmetric_insets_define_content_box_and_survive_font_size_change() {
        let config = LayoutConfig::new(400.0, 600.0, 18.0)
            .with_insets(44.0, 24.0, 28.0, 24.0);
        assert_eq!(config.padding_top, 44.0);
        assert_eq!(config.padding_right, 24.0);
        assert_eq!(config.padding_bottom, 28.0);
        assert_eq!(config.padding_left, 24.0);
        assert!((config.content_width() - 352.0).abs() < 1e-4);
        assert!((config.content_height() - 528.0).abs() < 1e-4);

        let resized = config.clone().with_font_size(26.0);
        assert_eq!(resized.font_size, 26.0);
        assert_eq!(resized.padding_top, 44.0);
        assert_eq!(resized.padding_right, 24.0);
        assert_eq!(resized.padding_bottom, 28.0);
        assert_eq!(resized.padding_left, 24.0);
        assert!((resized.content_width() - 352.0).abs() < 1e-4);
        assert!((resized.content_height() - 528.0).abs() < 1e-4);

        let symmetric = LayoutConfig::new(400.0, 600.0, 18.0).with_padding(20.0, 30.0);
        assert_eq!(symmetric.padding_left, 20.0);
        assert_eq!(symmetric.padding_right, 20.0);
        assert_eq!(symmetric.padding_top, 30.0);
        assert_eq!(symmetric.padding_bottom, 30.0);
        assert!((symmetric.content_width() - 360.0).abs() < 1e-4);
        assert!((symmetric.content_height() - 540.0).abs() < 1e-4);
    }

    #[test]
    fn viewport_and_content_conversions_hit_first_glyph_with_asymmetric_insets() {
        let config = LayoutConfig::new(400.0, 600.0, 18.0)
            .with_insets(44.0, 24.0, 28.0, 24.0);
        let (vx, vy) = config.content_to_viewport(12.0, 34.0);
        assert!((vx - 36.0).abs() < 1e-4);
        assert!((vy - 78.0).abs() < 1e-4);
        assert_eq!(config.viewport_to_content(vx, vy), (12.0, 34.0));

        let text = "第一行文字测试坐标映射。".repeat(12);
        let block = paragraph_block(&text, 0);
        let pages = paginate_chapter(0, &[block], &config, &TextMeasurer::shared(), None);
        let page = &pages[0];
        assert_eq!(page.content_origin, [24.0, 44.0]);
        let line = page
            .lines
            .iter()
            .find(|line| {
                matches!(line.kind, LayoutLineKind::Text) && !line.glyphs.is_empty()
            })
            .expect("first text line");
        let glyph = line
            .glyphs
            .iter()
            .find(|glyph| !glyph.is_marker)
            .expect("first selectable glyph");
        let content_center = (
            line.x + glyph.x + glyph.width * 0.5,
            line.y + line.height * 0.5,
        );
        let viewport_center = page.content_to_viewport(content_center.0, content_center.1);
        assert!((viewport_center.1 - (44.0 + content_center.1)).abs() < 1e-4);
        let index = crate::selection::GlyphHitBoxIndex::from_page_layout(page, [400.0, 600.0]);
        let hit = index
            .hit_test(viewport_center.0, viewport_center.1)
            .expect("viewport glyph center must hit");
        assert_eq!(hit.char_offset, glyph.char_offset);
        let (back_x, back_y) = page.viewport_to_content(viewport_center.0, viewport_center.1);
        assert!((back_x - content_center.0).abs() < 1e-4);
        assert!((back_y - content_center.1).abs() < 1e-4);
    }

    #[test]
    fn dual_page_origins_share_half_gutter_instead_of_doubling_margins() {
        let config = crate::dual_page::dual_page_layout_config(1360.0, 910.0, 18.0);
        assert!(config.dual_page);
        let text = "跨页中缝留白不应加倍，左右页各占半个中缝。".repeat(160);
        let block = paragraph_block(&text, 0);
        let pages = paginate_chapter(0, &[block], &config, &TextMeasurer::shared(), None);
        assert!(pages.len() >= 2, "long text must paginate across leaves");
        let outer_left = config.padding_left;
        let half_gutter = config.padding_right;
        assert!(half_gutter > 0.0 && half_gutter < outer_left);
        assert_eq!(pages[0].content_origin, [outer_left, config.padding_top]);
        assert_eq!(pages[1].content_origin, [half_gutter, config.padding_top]);
        // Absolute origins across the full 1360px spread: left leaf starts at
        // outer_left, right leaf starts at page_mid_x + half_gutter.
        let right_absolute = 680.0 + pages[1].content_origin[0];
        assert!((right_absolute - (680.0 + half_gutter)).abs() < 1e-4);
        let left = &pages[0];
        let right = &pages[1];
        let left_end = left.content_to_viewport(left.width, 0.0).0;
        let right_start = right.content_to_viewport(0.0, 0.0).0;
        assert!(left_end <= 680.0);
        assert!((right_start - half_gutter).abs() < 1e-4);
        // Content width is identical on both leaves, preventing one side from
        // applying a full inner margin while the other applies another one.
        assert!((left.width - right.width).abs() < 1e-4);
    }
}
