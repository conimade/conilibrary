//! Wide-screen dual-page spread layout (`Dual-Page Spread`) for the reader.
//!
//! The module is deliberately GPU independent: viewport adaptation, even/odd
//! page pairing, spine gutter shading, per-pane chrome and composite render
//! plans can all be unit-tested on every host. `ReaderRenderPass` consumes the
//! composite plans and `mode_spread_curl` in `page_curl.wgsl` performs the
//! physical fold around the spine hinge (`x = 0.5`).
//!
//! Page pairing follows the product contract literally with zero-based page
//! indices: the left leaf is the even page `2N`, the right leaf is the odd page
//! `2N + 1` (the final unpaired even page is shown alone).

use crate::layout::{find_page_for_offset, LayoutConfig, PageLayout};
use crate::paginator::{AnchorRelocation, Paginator};
use crate::render_pass::{
    build_page_plan, CodeBlockBadgePlan, ColoredRect, DecorationQuad, ImagePlacement, PageContent,
    PageRenderPlan, ReaderChrome, ReaderTheme, Rect, RgbaColor, TextLinePlan, WavyStroke,
};

/// Aspect ratio (`width / height`) at or above which the reader switches to a
/// left/right dual-page spread. `1360 x 910` is ~1.494, so it is dual-page.
pub const DUAL_PAGE_ASPECT_THRESHOLD: f32 = 1.25;
/// Horizontal position of the spine binding line as a viewport fraction.
pub const SPINE_X_FRACTION: f32 = 0.5;
/// Half width of the soft spine gutter gradient as a viewport fraction.
pub const SPINE_GUTTER_HALF_WIDTH_FRACTION: f32 = 0.022;
/// Peak opacity (0..=1) of the spine binding shadow. Kept deliberately low so
/// the gutter reads as a faint paper crease rather than a dark band.
pub const SPINE_GUTTER_STRENGTH: f32 = 0.16;
/// Shader mode value for the dual-page spread curl in `page_curl.wgsl`.
pub const SPREAD_CURL_SHADER_MODE: u32 = 3;
/// Number of horizontal strips used to rasterize the spine gutter gradient
/// with the solid-quad overlay pipeline.
pub const SPREAD_GUTTER_STRIPS: usize = 24;
/// Upper bound for user-configurable top/bottom blank lines kept clear of text.
pub const MAX_BLANK_LINES: u32 = 8;

/// Page layout mode selected automatically from the viewport aspect ratio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PageSpreadMode {
    /// Narrow / portrait viewport: one page fills the viewport.
    #[default]
    Single,
    /// Wide viewport (`aspect >= 1.25`): facing left/right pages.
    Dual,
}

impl PageSpreadMode {
    pub fn is_dual(self) -> bool {
        matches!(self, Self::Dual)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Single => "Single",
            Self::Dual => "Dual",
        }
    }

    /// Width of one text page in pixels for a given viewport width.
    pub fn page_width(self, viewport_width: f32) -> f32 {
        let width = if viewport_width.is_finite() && viewport_width > 0.0 {
            viewport_width
        } else {
            1.0
        };
        match self {
            Self::Single => width,
            Self::Dual => width * 0.5,
        }
    }
}

/// One side of a dual-page spread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpreadSide {
    Left,
    Right,
}

impl SpreadSide {
    pub fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// Clamped viewport aspect ratio (`width / height`); invalid dimensions yield
/// `0.0` so they safely fall back to single-page mode.
pub fn viewport_aspect_ratio(width: f32, height: f32) -> f32 {
    if width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0 {
        width / height
    } else {
        0.0
    }
}

/// Adaptive page layout mode: dual-page at `aspect >= 1.25`, single otherwise.
pub fn spread_mode_for_viewport(width: f32, height: f32) -> PageSpreadMode {
    if viewport_aspect_ratio(width, height) >= DUAL_PAGE_ASPECT_THRESHOLD {
        PageSpreadMode::Dual
    } else {
        PageSpreadMode::Single
    }
}

/// Horizontal safe-area insets for a viewport mode: `(left, right)`.
/// In dual-page mode `left` is the outer page margin and `right` is the
/// half-gutter shared at the spine, so the right leaf reuses that same
/// half-gutter as its local left origin instead of doubling the centre gap.
fn horizontal_page_insets(
    viewport_width: f32,
    mode: PageSpreadMode,
) -> (f32, f32) {
    let page_width = mode.page_width(viewport_width);
    if mode.is_dual() {
        let outer = (page_width * 0.09).clamp(40.0, 84.0);
        let half_gutter = (page_width * 0.055).clamp(28.0, 56.0);
        (outer, half_gutter)
    } else {
        let padding_x = (viewport_width * 0.09).clamp(24.0, 72.0);
        (padding_x, padding_x)
    }
}

/// Vertical safe-area insets `(top, bottom)` scaled to the viewport height so
/// reading text never crowds the top or bottom window edge.
fn vertical_page_insets(viewport_height: f32) -> (f32, f32) {
    let vertical = if viewport_height.is_finite() && viewport_height > 0.0 {
        (viewport_height * 0.065).clamp(36.0, 72.0)
    } else {
        36.0
    };
    (vertical, vertical)
}

/// Typography/layout configuration adapted to the viewport: in dual-page mode
/// each column is paginated into half the viewport width so text never flows
/// across the spine hinge.
pub fn dual_page_layout_config(width: f32, height: f32, font_size: f32) -> LayoutConfig {
    let viewport_w = if width.is_finite() && width > 0.0 {
        width
    } else {
        1.0
    };
    let viewport_h = if height.is_finite() && height > 0.0 {
        height
    } else {
        1.0
    };
    let mode = spread_mode_for_viewport(viewport_w, viewport_h);
    let page_width = mode.page_width(viewport_w);
    let (left, right) = horizontal_page_insets(viewport_w, mode);
    let (top, bottom) = vertical_page_insets(viewport_h);
    LayoutConfig::new(page_width, viewport_h, font_size)
        .with_insets(top, right, bottom, left)
        .with_dual_page(mode.is_dual())
}

/// Resolved viewport rectangles for the current page spread mode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpreadViewport {
    pub mode: PageSpreadMode,
    pub viewport: [f32; 2],
    pub aspect_ratio: f32,
    pub single_page_rect: Rect,
    pub left_page_rect: Option<Rect>,
    pub right_page_rect: Option<Rect>,
    pub spine_x: f32,
}

impl SpreadViewport {
    pub fn for_viewport(width: f32, height: f32) -> Self {
        let viewport_w = if width.is_finite() && width > 0.0 {
            width
        } else {
            1.0
        };
        let viewport_h = if height.is_finite() && height > 0.0 {
            height
        } else {
            1.0
        };
        let mode = spread_mode_for_viewport(viewport_w, viewport_h);
        let single_page_rect = Rect::new(0.0, 0.0, viewport_w, viewport_h);
        let half_w = viewport_w * 0.5;
        let (left_page_rect, right_page_rect) = if mode.is_dual() {
            (
                Some(Rect::new(0.0, 0.0, half_w, viewport_h)),
                Some(Rect::new(half_w, 0.0, half_w, viewport_h)),
            )
        } else {
            (None, None)
        };
        Self {
            mode,
            viewport: [viewport_w, viewport_h],
            aspect_ratio: viewport_aspect_ratio(viewport_w, viewport_h),
            single_page_rect,
            left_page_rect,
            right_page_rect,
            spine_x: viewport_w * SPINE_X_FRACTION,
        }
    }

    /// Size of one paginated page column.
    pub fn page_size(&self) -> [f32; 2] {
        [self.mode.page_width(self.viewport[0]), self.viewport[1]]
    }

    /// Rectangle of a spread side, or `None` for a single-page viewport.
    pub fn side_rect(&self, side: SpreadSide) -> Option<Rect> {
        match side {
            SpreadSide::Left => self.left_page_rect,
            SpreadSide::Right => self.right_page_rect,
        }
    }

    /// Side that contains the given horizontal pixel coordinate in dual mode.
    pub fn side_at_x(&self, x_px: f32) -> Option<SpreadSide> {
        if !self.mode.is_dual() || !x_px.is_finite() {
            return None;
        }
        if x_px < 0.0 || x_px > self.viewport[0] {
            None
        } else if x_px < self.spine_x {
            Some(SpreadSide::Left)
        } else {
            Some(SpreadSide::Right)
        }
    }
}

/// Returns the `(left, right)` page indices for the spread that contains
/// `page_index` (zero-based). Left is always even `2N`, right is `2N + 1`.
pub fn spread_pair_for_page(page_index: usize) -> (usize, usize) {
    let left = page_index - (page_index % 2);
    (left, left + 1)
}

/// Visible even/odd leaf for the current reading anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpreadSelection {
    pub left_page_index: usize,
    pub right_page_index: Option<usize>,
    pub anchor_page_index: usize,
    pub anchor_side: SpreadSide,
    pub anchor_offset: u64,
    /// Whether the anchor character offset lies inside a visible leaf.
    pub anchor_visible: bool,
}

/// Resolves the facing pages that keep `char_offset` visible inside the
/// chapter's paginated pages.
pub fn spread_selection_for_anchor(
    pages: &[PageLayout],
    char_offset: u64,
) -> Option<SpreadSelection> {
    let Some(page_index) = find_page_for_offset(pages, char_offset) else {
        return None;
    };
    if !pages[page_index].contains_offset(char_offset) {
        return None;
    }
    let (left, right) = spread_pair_for_page(page_index);
    if left >= pages.len() {
        return None;
    }
    let anchor_page_index = page_index;
    let right_page_index = (right < pages.len()).then_some(right);
    let anchor_side = if anchor_page_index == left {
        SpreadSide::Left
    } else {
        SpreadSide::Right
    };
    let anchor_visible = match anchor_side {
        SpreadSide::Left => pages[left].contains_offset(char_offset),
        SpreadSide::Right => right_page_index
            .is_some_and(|index| pages[index].contains_offset(char_offset)),
    };
    Some(SpreadSelection {
        left_page_index: left,
        right_page_index,
        anchor_page_index,
        anchor_side,
        anchor_offset: char_offset,
        anchor_visible,
    })
}

/// Returns true when `char_offset` is inside a visible page (or spread) for
/// the given mode. This is the invariant verified across layout toggles.
pub fn offset_visible_in_mode(
    pages: &[PageLayout],
    char_offset: u64,
    mode: PageSpreadMode,
) -> bool {
    let Some(page_index) = find_page_for_offset(pages, char_offset) else {
        return false;
    };
    match mode {
        PageSpreadMode::Single => pages[page_index].contains_offset(char_offset),
        PageSpreadMode::Dual => spread_selection_for_anchor(pages, char_offset)
            .is_some_and(|selection| selection.anchor_visible),
    }
}

/// Soft paper-spine binding shadow parameters, mirrored by
/// `spine_gutter_shadow` in `page_curl.wgsl`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpineGutter {
    pub center_fraction: f32,
    pub half_width_fraction: f32,
    pub strength: f32,
}

impl Default for SpineGutter {
    fn default() -> Self {
        Self {
            center_fraction: SPINE_X_FRACTION,
            half_width_fraction: SPINE_GUTTER_HALF_WIDTH_FRACTION,
            strength: SPINE_GUTTER_STRENGTH,
        }
    }
}

impl SpineGutter {
    /// Shadow opacity at a normalized viewport x fraction (`0..=1`).
    /// Uses the same gaussian core + quadratic falloff as the WGSL shader.
    pub fn shadow_factor(&self, x_fraction: f32) -> f32 {
        if !x_fraction.is_finite() {
            return 0.0;
        }
        let half = self.half_width_fraction.max(1e-4);
        let d = ((x_fraction - self.center_fraction) / half).abs();
        if d >= 1.0 {
            return 0.0;
        }
        let falloff = 1.0 - d;
        (0.72 * (-6.0 * d * d).exp() + 0.28 * falloff * falloff) * self.strength.max(0.0)
    }

    pub fn shadow_factor_px(&self, x_px: f32, viewport_width: f32) -> f32 {
        if !viewport_width.is_finite() || viewport_width <= 0.0 {
            return 0.0;
        }
        self.shadow_factor(x_px / viewport_width)
    }

    /// Horizontal strips approximating the gutter gradient with solid quads.
    pub fn shadow_strips(&self, viewport: [f32; 2]) -> Vec<ColoredRect> {
        let width = if viewport[0].is_finite() && viewport[0] > 0.0 {
            viewport[0]
        } else {
            1.0
        };
        let height = if viewport[1].is_finite() && viewport[1] > 0.0 {
            viewport[1]
        } else {
            1.0
        };
        let start = (self.center_fraction - self.half_width_fraction).max(0.0);
        let end = (self.center_fraction + self.half_width_fraction).min(1.0);
        if end <= start || self.strength <= 0.0 {
            return Vec::new();
        }
        let span = end - start;
        let strip_w = span / SPREAD_GUTTER_STRIPS as f32 * width;
        let mut strips = Vec::with_capacity(SPREAD_GUTTER_STRIPS);
        for index in 0..SPREAD_GUTTER_STRIPS {
            let mid = start + span * ((index as f32 + 0.5) / SPREAD_GUTTER_STRIPS as f32);
            let alpha = self.shadow_factor(mid).clamp(0.0, 1.0);
            if alpha <= 0.001 {
                continue;
            }
            let x = start * width + index as f32 * strip_w;
            strips.push(ColoredRect {
                // Adjacent strips must butt exactly, not overlap: overlapping
                // translucent quads double-blend into visible dark seams.
                rect: Rect::new(x, 0.0, strip_w, height),
                color: RgbaColor::new(0, 0, 0, (alpha * 255.0).round() as u8),
            });
        }
        strips
    }
}

/// Default gutter strips for a composed dual-page spread plan.
pub fn spine_shadow_strips(viewport: [f32; 2]) -> Vec<ColoredRect> {
    SpineGutter::default().shadow_strips(viewport)
}

/// Page content for both leaves of one spread; either side may be absent at
/// the end of a chapter/book.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SpreadPageContent {
    pub left: Option<PageContent>,
    pub right: Option<PageContent>,
}

impl SpreadPageContent {
    pub fn new(left: Option<PageContent>, right: Option<PageContent>) -> Self {
        Self { left, right }
    }

    pub fn from_pages(left: Option<PageContent>, right: Option<PageContent>) -> Self {
        Self { left, right }
    }

    pub fn is_empty(&self) -> bool {
        self.left.is_none() && self.right.is_none()
    }

    pub fn pane(&self, side: SpreadSide) -> Option<&PageContent> {
        match side {
            SpreadSide::Left => self.left.as_ref(),
            SpreadSide::Right => self.right.as_ref(),
        }
    }
}

fn clip_offset_rect(rect: Rect, dx: f32, side_width: f32, side_height: f32) -> Option<Rect> {
    let x0 = rect.x.max(0.0).min(side_width);
    let x1 = rect.right().max(0.0).min(side_width);
    let y0 = rect.y.max(0.0).min(side_height);
    let y1 = rect.bottom().max(0.0).min(side_height);
    if x1 <= x0 || y1 <= y0 {
        None
    } else {
        Some(Rect::new(dx + x0, y0, x1 - x0, y1 - y0))
    }
}

fn merge_colored_rects(
    target: &mut Vec<ColoredRect>,
    source: &[ColoredRect],
    dx: f32,
    side_width: f32,
    side_height: f32,
) {
    for item in source {
        if let Some(rect) = clip_offset_rect(item.rect, dx, side_width, side_height) {
            target.push(ColoredRect {
                rect,
                color: item.color,
            });
        }
    }
}

fn merge_spread_side(
    target: &mut PageRenderPlan,
    source: &PageRenderPlan,
    dx: f32,
    side_size: [f32; 2],
) {
    let side_width = side_size[0].max(1.0);
    let side_height = side_size[1].max(1.0);
    merge_colored_rects(
        &mut target.highlight_rects,
        &source.highlight_rects,
        dx,
        side_width,
        side_height,
    );
    for quad in &source.decoration_quads {
        if let Some(rect) = clip_offset_rect(quad.rect, dx, side_width, side_height) {
            target.decoration_quads.push(DecorationQuad { rect, ..*quad });
        }
    }
    merge_colored_rects(
        &mut target.image_placeholder_rects,
        &source.image_placeholder_rects,
        dx,
        side_width,
        side_height,
    );
    merge_colored_rects(
        &mut target.divider_rects,
        &source.divider_rects,
        dx,
        side_width,
        side_height,
    );
    for stroke in &source.underline_strokes {
        let x0 = stroke.x0.clamp(0.0, side_width);
        let x1 = stroke.x1.clamp(0.0, side_width);
        if x1 > x0 {
            target.underline_strokes.push(WavyStroke {
                x0: dx + x0,
                x1: dx + x1,
                ..*stroke
            });
        }
    }
    for placement in &source.image_rects {
        if let Some(rect) = clip_offset_rect(placement.rect, dx, side_width, side_height) {
            target.image_rects.push(ImagePlacement {
                src: placement.src.clone(),
                rect,
            });
        }
    }
    for (target_slot, source_slot) in [
        (&mut target.header_bar, &source.header_bar),
        (&mut target.footer_bar, &source.footer_bar),
        (&mut target.progress_track, &source.progress_track),
        (&mut target.progress_fill, &source.progress_fill),
    ] {
        if let Some(item) = source_slot {
            if let Some(rect) = clip_offset_rect(item.rect, dx, side_width, side_height) {
                *target_slot = Some(ColoredRect {
                    rect,
                    color: item.color,
                });
            }
        }
    }
    for badge in &source.code_badges {
        if let Some(rect) = clip_offset_rect(badge.rect, dx, side_width, side_height) {
            target.code_badges.push(CodeBlockBadgePlan {
                rect,
                ..badge.clone()
            });
        }
    }
    target.code_overflow_extent = target
        .code_overflow_extent
        .max(source.code_overflow_extent);
    for line in &source.text_lines {
        let local_x = line.x;
        if local_x >= side_width {
            continue;
        }
        // Preserve negative x for horizontally panned code rows so the pan
        // offset is not clamped back to the page edge when composing a spread.
        let available = (side_width - local_x.max(0.0)).max(1.0);
        let mut merged: TextLinePlan = line.clone();
        merged.x = dx + local_x;
        merged.max_width = Some(
            merged
                .max_width
                .map(|width| width.min(available))
                .unwrap_or(available),
        );
        target.text_lines.push(merged);
    }
}

/// Packs left (even page) and right (odd page) render plans side-by-side into
/// one full-viewport plan, adding the centered spine gutter shadow.
pub fn compose_spread_plan(
    left: Option<&PageContent>,
    right: Option<&PageContent>,
    theme: &ReaderTheme,
    viewport_size: [f32; 2],
) -> PageRenderPlan {
    let width = if viewport_size[0].is_finite() && viewport_size[0] > 0.0 {
        viewport_size[0]
    } else {
        1.0
    };
    let height = if viewport_size[1].is_finite() && viewport_size[1] > 0.0 {
        viewport_size[1]
    } else {
        1.0
    };
    let half = [width * 0.5, height];
    let left_plan = left.map(|content| build_page_plan(content, theme, half));
    let right_plan = right.map(|content| build_page_plan(content, theme, half));
    let has_content = left_plan.is_some() || right_plan.is_some();

    let mut plan = PageRenderPlan {
        size: [width, height],
        content_origin: left_plan
            .as_ref()
            .map(|source| source.content_origin)
            .unwrap_or([0.0, 0.0]),
        background: theme.background,
        highlight_rects: Vec::new(),
        decoration_quads: Vec::new(),
        underline_strokes: Vec::new(),
        divider_rects: Vec::new(),
        image_rects: Vec::new(),
        image_placeholder_rects: Vec::new(),
        header_bar: None,
        footer_bar: None,
        progress_track: None,
        progress_fill: None,
        gutter_shadow_rects: if has_content {
            spine_shadow_strips([width, height])
        } else {
            Vec::new()
        },
        code_badges: Vec::new(),
        code_overflow_extent: 0.0,
        text_lines: Vec::new(),
    };
    if let Some(source) = left_plan.as_ref() {
        merge_spread_side(&mut plan, source, 0.0, half);
    }
    if let Some(source) = right_plan.as_ref() {
        merge_spread_side(&mut plan, source, half[0], half);
    }
    plan
}

/// Header/footer content for one pane of a dual-page spread.
#[derive(Debug, Clone, PartialEq)]
pub struct SpreadPaneChrome {
    pub header: String,
    pub footer: String,
    pub page_number: usize,
    pub reading_progress: f32,
}

impl SpreadPaneChrome {
    pub fn new(
        header: impl Into<String>,
        page_number: usize,
        total_pages: usize,
        reading_progress: f32,
    ) -> Self {
        let progress = if reading_progress.is_finite() {
            reading_progress.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let total = total_pages.max(1);
        let number = page_number.max(1);
        let percent = (progress * 100.0).round() as u32;
        Self {
            header: header.into(),
            footer: format!("{number} / {total} · {percent}%"),
            page_number: number,
            reading_progress: progress,
        }
    }

    pub fn to_reader_chrome(&self) -> ReaderChrome {
        ReaderChrome::new(self.header.clone(), self.footer.clone())
            .with_progress(self.reading_progress)
    }
}

/// Independent left/right pane headers and footers for one spread.
#[derive(Debug, Clone, PartialEq)]
pub struct SpreadChrome {
    pub left: Option<SpreadPaneChrome>,
    pub right: Option<SpreadPaneChrome>,
    pub reading_progress: f32,
}

impl SpreadChrome {
    /// Builds pane chrome from `(chapter_title, page_number)` pairs. Chapter
    /// titles may differ when a spread spans a chapter boundary.
    pub fn build(
        left: Option<(&str, usize)>,
        right: Option<(&str, usize)>,
        total_pages: usize,
        reading_progress: f32,
    ) -> Self {
        let progress = if reading_progress.is_finite() {
            reading_progress.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let left = left.map(|(title, number)| {
            SpreadPaneChrome::new(title, number, total_pages, progress)
        });
        let right = right.map(|(title, number)| {
            SpreadPaneChrome::new(title, number, total_pages, progress)
        });
        Self {
            left,
            right,
            reading_progress: progress,
        }
    }

    pub fn pane(&self, side: SpreadSide) -> Option<&SpreadPaneChrome> {
        match side {
            SpreadSide::Left => self.left.as_ref(),
            SpreadSide::Right => self.right.as_ref(),
        }
    }

    pub fn reader_chrome(&self, side: SpreadSide) -> Option<ReaderChrome> {
        self.pane(side).map(SpreadPaneChrome::to_reader_chrome)
    }
}

/// Result of reflowing a paginator after a viewport or font-size change.
#[derive(Debug, Clone, PartialEq)]
pub struct SpreadReflow {
    pub previous_mode: PageSpreadMode,
    pub mode: PageSpreadMode,
    pub mode_changed: bool,
    pub relocation: AnchorRelocation,
    /// Facing-page selection that keeps the relocated anchor visible.
    pub spread: Option<SpreadSelection>,
}

/// Tracks viewport-driven single/dual mode and reflows a [`Paginator`] while
/// preserving the exact current `char_offset` anchor.
#[derive(Debug, Clone)]
pub struct AdaptiveSpreadLayout {
    viewport: [f32; 2],
    font_size: f32,
    mode: PageSpreadMode,
    config: LayoutConfig,
    /// Extra blank lines reserved at the top/bottom of each content box
    /// (on top of the viewport's safe-area insets).
    top_blank_lines: u32,
    bottom_blank_lines: u32,
}

impl AdaptiveSpreadLayout {
    fn normalize_viewport(width: f32, height: f32) -> [f32; 2] {
        let width = if width.is_finite() && width > 0.0 {
            width
        } else {
            1.0
        };
        let height = if height.is_finite() && height > 0.0 {
            height
        } else {
            1.0
        };
        [width, height]
    }

    pub fn new(width: f32, height: f32, font_size: f32) -> Self {
        let [width, height] = Self::normalize_viewport(width, height);
        let font_size = if font_size.is_finite() && font_size > 0.0 {
            font_size
        } else {
            18.0
        };
        let mode = spread_mode_for_viewport(width, height);
        let config = dual_page_layout_config(width, height, font_size);
        Self {
            viewport: [width, height],
            font_size,
            mode,
            config,
            top_blank_lines: 0,
            bottom_blank_lines: 0,
        }
    }

    /// Sets the user-configurable blank line count reserved at the top and
    /// bottom of every page content box. Call before opening the paginator or
    /// use [`Self::set_blank_lines`] to reflow an active session.
    pub fn with_blank_lines(mut self, top: u32, bottom: u32) -> Self {
        self.top_blank_lines = top.min(MAX_BLANK_LINES);
        self.bottom_blank_lines = bottom.min(MAX_BLANK_LINES);
        self.recompute_padding();
        self
    }

    pub fn blank_lines(&self) -> (u32, u32) {
        (self.top_blank_lines, self.bottom_blank_lines)
    }

    fn recompute_padding(&mut self) {
        let [width, height] = self.viewport;
        let mode = self.mode;
        let (left, right) = horizontal_page_insets(width, mode);
        let (top, bottom) = vertical_page_insets(height);
        let line_px = self.font_size.max(1.0) * self.config.line_height_multiplier.max(1.0);
        self.config.viewport_width = mode.page_width(width).max(1.0);
        self.config.viewport_height = height.max(1.0);
        self.config.padding_left = left;
        self.config.padding_right = right;
        self.config.padding_top = top + self.top_blank_lines as f32 * line_px;
        self.config.padding_bottom = bottom + self.bottom_blank_lines as f32 * line_px;
    }

    /// Updates the top/bottom blank line counts and reflows while preserving
    /// the reading anchor.
    pub fn set_blank_lines(
        &mut self,
        paginator: &Paginator,
        top: u32,
        bottom: u32,
    ) -> Option<SpreadReflow> {
        let top = top.min(MAX_BLANK_LINES);
        let bottom = bottom.min(MAX_BLANK_LINES);
        if self.top_blank_lines == top && self.bottom_blank_lines == bottom {
            return None;
        }
        self.top_blank_lines = top;
        self.bottom_blank_lines = bottom;
        let [width, height] = self.viewport;
        let font_size = self.font_size;
        self.apply(paginator, width, height, font_size)
    }

    pub fn viewport(&self) -> [f32; 2] {
        self.viewport
    }

    pub fn font_size(&self) -> f32 {
        self.font_size
    }

    pub fn mode(&self) -> PageSpreadMode {
        self.mode
    }

    pub fn is_dual(&self) -> bool {
        self.mode.is_dual()
    }

    pub fn layout_config(&self) -> &LayoutConfig {
        &self.config
    }

    /// Reflows with the current tracked configuration, preserving the anchor.
    pub fn reflow(&self, paginator: &Paginator) -> Option<AnchorRelocation> {
        paginator.change_layout(self.config.clone())
    }

    /// Resizes the viewport; automatically toggles single/dual mode at the
    /// `1.25` aspect threshold and reflows the paginator when anything changed.
    pub fn resize(
        &mut self,
        paginator: &Paginator,
        width: f32,
        height: f32,
    ) -> Option<SpreadReflow> {
        let [width, height] = Self::normalize_viewport(width, height);
        let font_size = self.font_size;
        self.apply(paginator, width, height, font_size)
    }

    /// Changes the base font size and reflows while preserving the anchor.
    pub fn set_font_size(
        &mut self,
        paginator: &Paginator,
        font_size: f32,
    ) -> Option<SpreadReflow> {
        let font_size = if font_size.is_finite() && font_size > 0.0 {
            font_size
        } else {
            self.font_size
        };
        let [width, height] = self.viewport;
        self.apply(paginator, width, height, font_size)
    }

    /// Toggles character-level code wrapping (true) vs single-line horizontal
    /// overflow layout (false) and reflows while preserving the anchor.
    pub fn set_code_block_wrap(
        &mut self,
        paginator: &Paginator,
        code_block_wrap: bool,
    ) -> Option<SpreadReflow> {
        let show_numbers = self.config.show_code_line_numbers;
        self.set_code_layout(paginator, code_block_wrap, show_numbers)
    }

    /// Toggles non-selectable right-aligned code line numbers and reflows
    /// while preserving the anchor.
    pub fn set_code_line_numbers(
        &mut self,
        paginator: &Paginator,
        show_code_line_numbers: bool,
    ) -> Option<SpreadReflow> {
        let wrap = self.config.code_block_wrap;
        self.set_code_layout(paginator, wrap, show_code_line_numbers)
    }

    /// Updates both code formatting toggles in a single reflow while
    /// preserving the current reading anchor.
    pub fn set_code_layout(
        &mut self,
        paginator: &Paginator,
        code_block_wrap: bool,
        show_code_line_numbers: bool,
    ) -> Option<SpreadReflow> {
        let [width, height] = self.viewport;
        self.apply_with_toggles(
            paginator,
            width,
            height,
            self.font_size,
            code_block_wrap,
            show_code_line_numbers,
        )
    }

    fn apply(
        &mut self,
        paginator: &Paginator,
        width: f32,
        height: f32,
        font_size: f32,
    ) -> Option<SpreadReflow> {
        let wrap = self.config.code_block_wrap;
        let show_numbers = self.config.show_code_line_numbers;
        self.apply_with_toggles(
            paginator,
            width,
            height,
            font_size,
            wrap,
            show_numbers,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_with_toggles(
        &mut self,
        paginator: &Paginator,
        width: f32,
        height: f32,
        font_size: f32,
        code_block_wrap: bool,
        show_code_line_numbers: bool,
    ) -> Option<SpreadReflow> {
        let previous_mode = self.mode;
        let mode = spread_mode_for_viewport(width, height);
        // Always derive the new layout from the active configuration so user
        // insets survive font-size, toggles and viewport changes.
        let mut config = self.config.clone();
        config.viewport_width = mode.page_width(width).max(1.0);
        config.viewport_height = height.max(1.0);
        let (left, right) = horizontal_page_insets(width, mode);
        let (top, bottom) = vertical_page_insets(height);
        let line_px = font_size.max(1.0) * config.line_height_multiplier.max(1.0);
        config.padding_left = left;
        config.padding_right = right;
        config.padding_top = top + self.top_blank_lines as f32 * line_px;
        config.padding_bottom = bottom + self.bottom_blank_lines as f32 * line_px;
        config.dual_page = mode.is_dual();
        let mut config = config.with_font_size(font_size);
        config.code_block_wrap = code_block_wrap;
        config.show_code_line_numbers = show_code_line_numbers;
        if self.mode == mode
            && self.viewport == [width, height]
            && self.font_size == font_size
            && self.config == config
        {
            return None;
        }

        let previous = (
            self.mode,
            self.viewport,
            self.font_size,
            self.config.clone(),
        );
        self.mode = mode;
        self.viewport = [width, height];
        self.font_size = font_size;
        self.config = config;
        let Some(relocation) = paginator.change_layout(self.config.clone()) else {
            self.mode = previous.0;
            self.viewport = previous.1;
            self.font_size = previous.2;
            self.config = previous.3;
            return None;
        };
        let spread = paginator
            .wait_for_chapter(relocation.anchor.chapter_index)
            .and_then(|pages| spread_selection_for_anchor(&pages, relocation.anchor.char_offset));
        Some(SpreadReflow {
            previous_mode,
            mode,
            mode_changed: previous_mode != mode,
            relocation,
            spread,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{LayoutGlyph, LayoutLine, LayoutLineKind, PageLayout};
    use crate::paginator::{ChapterContent, PaginatorBook, ReadingAnchor};
    use crate::render_pass::{PageCurlState, PageTurnMode, ReaderChrome as RenderChrome, TextRole};
    use crate::sanitizer::{SemanticBlock, TextSpan, TextStyle};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn test_line(text: &str, offset: u64, x: f32, y: f32, width: f32) -> LayoutLine {
        let mut glyphs = Vec::new();
        for (index, ch) in text.chars().enumerate() {
            glyphs.push(LayoutGlyph {
                ch,
                char_offset: offset + index as u64,
                    is_marker: false,
                x: index as f32 * 18.0,
                width: 18.0,
                style: TextStyle::default(),
                font_size: 18.0,
            });
        }
        LayoutLine {
            kind: LayoutLineKind::Text,
            glyphs,
            x,
            y,
            width,
            height: 28.0,
            font_size: 18.0,
            char_offset_start: offset,
            char_offset_end: offset + text.chars().count() as u64,
            code_line_number: None,
            code_overflow: false,
        }
    }

    fn test_page(page_index: usize, start: u64, end: u64, lines: Vec<LayoutLine>) -> PageLayout {
        PageLayout {
            chapter_index: 0,
            page_index,
            char_offset_start: start,
            char_offset_end: end,
            width: 312.0,
            height: 576.0,
            content_origin: [184.0, 167.0],
            lines,
            block_boxes: Vec::new(),
        }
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
    fn viewport_mode_switches_at_1_25_aspect_threshold() {
        assert_eq!(spread_mode_for_viewport(1360.0, 910.0), PageSpreadMode::Dual);
        assert_eq!(spread_mode_for_viewport(1920.0, 1080.0), PageSpreadMode::Dual);
        assert_eq!(spread_mode_for_viewport(1125.0, 900.0), PageSpreadMode::Dual);
        assert_eq!(spread_mode_for_viewport(1124.0, 900.0), PageSpreadMode::Single);
        assert_eq!(spread_mode_for_viewport(720.0, 1280.0), PageSpreadMode::Single);
        assert_eq!(spread_mode_for_viewport(0.0, 900.0), PageSpreadMode::Single);
        assert_eq!(spread_mode_for_viewport(f32::NAN, 900.0), PageSpreadMode::Single);

        let desktop = SpreadViewport::for_viewport(1360.0, 910.0);
        assert_eq!(desktop.mode, PageSpreadMode::Dual);
        assert!((desktop.aspect_ratio - 1360.0 / 910.0).abs() < 1e-6);
        assert_eq!(desktop.page_size(), [680.0, 910.0]);
        assert_eq!(desktop.left_page_rect, Some(Rect::new(0.0, 0.0, 680.0, 910.0)));
        assert_eq!(
            desktop.right_page_rect,
            Some(Rect::new(680.0, 0.0, 680.0, 910.0))
        );
        assert_eq!(desktop.spine_x, 680.0);
        assert_eq!(desktop.side_at_x(100.0), Some(SpreadSide::Left));
        assert_eq!(desktop.side_at_x(900.0), Some(SpreadSide::Right));
        assert_eq!(desktop.side_at_x(1360.0), Some(SpreadSide::Right));
        assert_eq!(desktop.side_at_x(1600.0), None);

        let portrait = SpreadViewport::for_viewport(720.0, 1280.0);
        assert_eq!(portrait.mode, PageSpreadMode::Single);
        assert_eq!(portrait.page_size(), [720.0, 1280.0]);
        assert!(portrait.left_page_rect.is_none());
        assert!(portrait.right_page_rect.is_none());
        assert_eq!(portrait.side_at_x(100.0), None);

        let dual_cfg = dual_page_layout_config(1360.0, 910.0, 18.0);
        assert_eq!(dual_cfg.viewport_width, 680.0);
        let single_cfg = dual_page_layout_config(720.0, 1280.0, 18.0);
        assert_eq!(single_cfg.viewport_width, 720.0);
    }

    #[test]
    fn reading_margins_are_generous_on_all_four_sides() {
        let cfg = dual_page_layout_config(1360.0, 910.0, 18.0);
        assert!(cfg.padding_top >= 50.0, "top margin too tight: {}", cfg.padding_top);
        assert!(cfg.padding_bottom >= 50.0, "bottom margin too tight: {}", cfg.padding_bottom);
        assert!(cfg.padding_left >= 50.0, "outer margin too tight: {}", cfg.padding_left);
        assert!(cfg.padding_right >= 30.0, "spine gutter too tight: {}", cfg.padding_right);
        assert!(cfg.padding_right < cfg.padding_left);
        assert!(cfg.content_width() <= 600.0);
        assert!(cfg.content_height() <= 800.0);

        let single = dual_page_layout_config(720.0, 1280.0, 18.0);
        assert!(single.padding_left >= 50.0);
        assert!(single.padding_top >= 50.0);
        assert!(single.content_height() <= 1140.0);

        // Resizing the viewport reflow must also refresh vertical insets.
        let adaptive = AdaptiveSpreadLayout::new(1360.0, 910.0, 18.0);
        let resized = AdaptiveSpreadLayout::new(1360.0, 1400.0, 18.0);
        assert!(resized.layout_config().padding_top > adaptive.layout_config().padding_top);
        assert!(resized.layout_config().padding_bottom > adaptive.layout_config().padding_bottom);
    }

    #[test]
    fn spread_pairs_left_even_and_right_odd_pages() {
        assert_eq!(spread_pair_for_page(0), (0, 1));
        assert_eq!(spread_pair_for_page(1), (0, 1));
        assert_eq!(spread_pair_for_page(2), (2, 3));
        assert_eq!(spread_pair_for_page(3), (2, 3));
        assert_eq!(spread_pair_for_page(4), (4, 5));

        let pages: Vec<PageLayout> = (0..5)
            .map(|index| {
                test_page(
                    index,
                    index as u64 * 100,
                    (index + 1) as u64 * 100,
                    vec![test_line("正文", index as u64 * 100, 0.0, 0.0, 36.0)],
                )
            })
            .collect();

        let left_anchor = spread_selection_for_anchor(&pages, 140).unwrap();
        assert_eq!(left_anchor.left_page_index, 0);
        assert_eq!(left_anchor.right_page_index, Some(1));
        assert_eq!(left_anchor.anchor_page_index, 1);
        assert_eq!(left_anchor.anchor_side, SpreadSide::Right);
        assert!(left_anchor.anchor_visible);

        let even_anchor = spread_selection_for_anchor(&pages, 50).unwrap();
        assert_eq!(even_anchor.left_page_index, 0);
        assert_eq!(even_anchor.anchor_side, SpreadSide::Left);
        assert_eq!(even_anchor.anchor_page_index, 0);

        // Last page 4 is unpaired (even, shown alone on the left).
        let last = spread_selection_for_anchor(&pages, 450).unwrap();
        assert_eq!(last.left_page_index, 4);
        assert_eq!(last.right_page_index, None);
        assert_eq!(last.anchor_side, SpreadSide::Left);
        assert!(last.anchor_visible);

        assert!(spread_selection_for_anchor(&pages, 999).is_none());
        assert!(offset_visible_in_mode(&pages, 220, PageSpreadMode::Dual));
        assert!(offset_visible_in_mode(&pages, 220, PageSpreadMode::Single));
        assert!(!offset_visible_in_mode(&pages, 999, PageSpreadMode::Dual));
    }

    #[test]
    fn anchor_char_offset_stays_visible_across_single_dual_toggles() {
        let book = Arc::new(sample_book(3, 5));
        let mut adaptive = AdaptiveSpreadLayout::new(240.0, 260.0, 18.0);
        assert_eq!(adaptive.mode(), PageSpreadMode::Single);

        let anchor_chapter = 1;
        let anchor = ReadingAnchor::new(
            anchor_chapter,
            book.chapters[anchor_chapter].start_char_offset,
        );
        let paginator = Paginator::open(
            book.clone(),
            adaptive.layout_config().clone(),
            anchor,
        );
        let pages = paginator.wait_for_chapter(anchor_chapter).unwrap();
        assert!(
            pages.len() >= 3,
            "narrow viewport fixture should produce several pages"
        );
        // Move to the second page and anchor at its exact first char.
        let second = paginator.go_to_page(anchor_chapter, 1).unwrap();
        let stable_offset = second.char_offset_start;
        assert!(offset_visible_in_mode(&pages, stable_offset, PageSpreadMode::Single));

        // Narrow -> wide 1360x910 toggles automatically into dual-page mode.
        let to_dual = adaptive.resize(&paginator, 1360.0, 910.0).unwrap();
        assert_eq!(to_dual.previous_mode, PageSpreadMode::Single);
        assert_eq!(to_dual.mode, PageSpreadMode::Dual);
        assert!(to_dual.mode_changed);
        assert_eq!(adaptive.mode(), PageSpreadMode::Dual);
        assert_eq!(adaptive.layout_config().viewport_width, 680.0);
        assert_eq!(to_dual.relocation.anchor.chapter_index, anchor_chapter);
        assert_eq!(to_dual.relocation.anchor.char_offset, stable_offset);
        assert!(to_dual.relocation.page.contains_offset(stable_offset));
        assert_eq!(paginator.current_anchor().char_offset, stable_offset);
        let dual_pages = paginator.wait_for_chapter(anchor_chapter).unwrap();
        assert!(offset_visible_in_mode(
            &dual_pages,
            stable_offset,
            PageSpreadMode::Dual
        ));
        let spread = to_dual.spread.expect("spread selection");
        assert_eq!(spread.anchor_offset, stable_offset);
        assert!(spread.anchor_visible);
        assert_eq!(
            spread.anchor_page_index,
            to_dual.relocation.page_index,
            "relocated page must be one of the visible spread leaves"
        );
        assert!(spread.anchor_page_index == spread.left_page_index
            || Some(spread.anchor_page_index) == spread.right_page_index);

        // Full-screen wide viewport stays dual and keeps the anchor.
        let fullscreen = adaptive.resize(&paginator, 1920.0, 1080.0).unwrap();
        assert_eq!(fullscreen.mode, PageSpreadMode::Dual);
        assert!(!fullscreen.mode_changed);
        assert_eq!(fullscreen.relocation.anchor.char_offset, stable_offset);
        assert!(fullscreen.relocation.page.contains_offset(stable_offset));

        // Wide -> narrow portrait back to single-page mode, anchor intact.
        let to_single = adaptive.resize(&paginator, 240.0, 260.0).unwrap();
        assert_eq!(to_single.previous_mode, PageSpreadMode::Dual);
        assert_eq!(to_single.mode, PageSpreadMode::Single);
        assert!(to_single.mode_changed);
        assert_eq!(to_single.relocation.anchor.char_offset, stable_offset);
        assert!(to_single.relocation.page.contains_offset(stable_offset));
        let single_pages = paginator.wait_for_chapter(anchor_chapter).unwrap();
        assert!(offset_visible_in_mode(
            &single_pages,
            stable_offset,
            PageSpreadMode::Single
        ));
        let visible_page =
            &single_pages[find_page_for_offset(&single_pages, stable_offset).unwrap()];
        assert!(visible_page.contains_offset(stable_offset));

        // Font-size changes also keep the anchor offset exactly.
        let resized = adaptive.set_font_size(&paginator, 22.0).unwrap();
        assert_eq!(resized.relocation.anchor.char_offset, stable_offset);
        assert!(resized.relocation.page.contains_offset(stable_offset));

        // No-op resize returns None instead of re-paginating.
        assert!(adaptive.resize(&paginator, 240.0, 260.0).is_none());
    }

    #[test]
    fn spine_gutter_shadow_is_centered_soft_and_bounded() {
        let gutter = SpineGutter::default();
        let center = gutter.shadow_factor(0.5);
        assert!(center > 0.1, "center shadow should still be visible: {center}");
        assert!(center < 0.35, "center shadow should stay subtle: {center}");
        assert!((center - SPINE_GUTTER_STRENGTH).abs() < 1e-5);
        assert_eq!(gutter.shadow_factor(0.1), 0.0);
        assert_eq!(gutter.shadow_factor(f32::NAN), 0.0);
        assert_eq!(gutter.shadow_factor(0.45), gutter.shadow_factor(0.55));
        assert_eq!(gutter.shadow_factor(0.45), 0.0);
        assert!(gutter.shadow_factor(0.45) < center);
        assert!(gutter.shadow_factor(0.475) < gutter.shadow_factor(0.485));
        assert!(gutter.shadow_factor(0.485) < center);
        assert!(gutter.shadow_factor(0.5 - SPINE_GUTTER_HALF_WIDTH_FRACTION) <= 0.001);
        assert!(gutter.shadow_factor(0.5 + SPINE_GUTTER_HALF_WIDTH_FRACTION) <= 0.001);
        assert_eq!(gutter.shadow_factor(0.5 - SPINE_GUTTER_HALF_WIDTH_FRACTION - 0.01), 0.0);
        assert_eq!(gutter.shadow_factor(0.5 + SPINE_GUTTER_HALF_WIDTH_FRACTION + 0.01), 0.0);

        let strips = gutter.shadow_strips([1360.0, 910.0]);
        assert!(!strips.is_empty());
        assert!(strips.len() <= SPREAD_GUTTER_STRIPS);
        let peak = strips
            .iter()
            .max_by(|a, b| a.color.a.cmp(&b.color.a))
            .unwrap();
        assert!(peak.rect.contains(680.0, 455.0));
        assert!(peak.color.a > 20 && peak.color.a < 90);
        assert!(strips.iter().all(|strip| strip.rect.height == 910.0));
        assert!(strips
            .iter()
            .all(|strip| strip.rect.x >= 680.0 - 1360.0 * SPINE_GUTTER_HALF_WIDTH_FRACTION - 0.01));
        // Adjacent translucent strips must not overlap (no double-blended seams).
        for pair in strips.windows(2) {
            assert!(
                pair[0].rect.right() <= pair[1].rect.x + 1e-3,
                "gutter strips overlap: {:?} vs {:?}",
                pair[0].rect,
                pair[1].rect
            );
        }
        assert!(gutter.shadow_strips([0.0, 0.0]).len() <= SPREAD_GUTTER_STRIPS);
    }

    #[test]
    fn spread_plan_composes_left_and_right_pages_with_gutter_and_chrome() {
        let theme = ReaderTheme::parchment();
        let left_layout = test_page(
            0,
            0,
            20,
            vec![
                test_line("左页正文", 0, 0.0, 10.0, 72.0),
                test_line("偶数页", 4, 0.0, 38.0, 54.0),
            ],
        );
        let right_layout = test_page(
            1,
            20,
            40,
            vec![
                test_line("右页正文", 20, 0.0, 10.0, 72.0),
                test_line("奇数页", 24, 0.0, 38.0, 54.0),
            ],
        );
        let left_content = PageContent::new(left_layout)
            .with_chrome(RenderChrome::new("第一章 左", "1 / 8").with_progress(0.125))
            .with_highlights(vec![crate::render_pass::HighlightRange::new(0, 4)]);
        let right_content = PageContent::new(right_layout)
            .with_chrome(RenderChrome::new("第二章 右", "2 / 8").with_progress(0.125))
            .with_underlines(vec![crate::render_pass::WavyUnderlineRange::new(20, 24)]);

        let plan = compose_spread_plan(
            Some(&left_content),
            Some(&right_content),
            &theme,
            [1360.0, 910.0],
        );
        assert_eq!(plan.size, [1360.0, 910.0]);
        assert_eq!(plan.background, theme.background);
        assert!(plan.gutter_shadow_rects.len() > 1);
        assert!(plan
            .gutter_shadow_rects
            .iter()
            .any(|strip| strip.rect.contains(680.0, 455.0)));
        assert!(!plan.highlight_rects.is_empty());
        assert!(!plan.underline_strokes.is_empty());
        assert!(plan.highlight_rects.iter().all(|item| item.rect.right() <= 680.0));
        assert!(plan
            .underline_strokes
            .iter()
            .all(|stroke| stroke.x0 >= 680.0 && stroke.x1 <= 1360.0));

        // Both panes keep their own header/footer text and stay on their side.
        let headers: Vec<_> = plan
            .text_lines
            .iter()
            .filter(|line| line.role == TextRole::Header)
            .collect();
        assert_eq!(headers.len(), 2);
        assert!(headers.iter().any(|line| line.text() == "第一章 左"));
        assert!(headers.iter().any(|line| line.text() == "第二章 右"));
        let left_header = headers.iter().find(|line| line.text() == "第一章 左").unwrap();
        let right_header = headers.iter().find(|line| line.text() == "第二章 右").unwrap();
        assert!(left_header.x < 680.0);
        assert!(right_header.x >= 680.0);
        let footers: Vec<_> = plan
            .text_lines
            .iter()
            .filter(|line| line.role == TextRole::Footer)
            .collect();
        assert!(footers.iter().any(|line| line.text() == "1 / 8"));
        assert!(footers.iter().any(|line| line.text() == "2 / 8"));
        let body: Vec<_> = plan
            .text_lines
            .iter()
            .filter(|line| line.role == TextRole::Body)
            .collect();
        assert_eq!(body.len(), 4);
        assert!(body
            .iter()
            .filter(|line| line.text().contains('左') || line.text().contains('偶'))
            .all(|line| line.x < 680.0));
        assert!(body
            .iter()
            .filter(|line| line.text().contains('右') || line.text().contains('奇'))
            .all(|line| line.x >= 680.0));
        assert!(plan.header_bar.is_some());
        assert!(plan.footer_bar.is_none());
        assert!(plan.progress_track.is_some());
        assert!(plan.progress_fill.is_some());
        let left_footer = footers.iter().find(|line| line.text() == "1 / 8").unwrap();
        let right_footer = footers.iter().find(|line| line.text() == "2 / 8").unwrap();
        assert!((left_footer.x - 340.0).abs() < 0.01);
        assert!((right_footer.x - 1020.0).abs() < 0.01);
        assert_eq!(left_footer.align, crate::style::TextAlign::Center);
        assert_eq!(right_footer.align, crate::style::TextAlign::Center);

        // Missing right leaf (last even page) still renders on the left only.
        let lonely = compose_spread_plan(Some(&left_content), None, &theme, [1360.0, 910.0]);
        assert!(lonely.text_lines.iter().all(|line| line.x < 680.0));
        assert!(!lonely.text_lines.is_empty());
        assert!(lonely.gutter_shadow_rects.len() > 1);

        let empty = compose_spread_plan(None, None, &theme, [1360.0, 910.0]);
        assert!(empty.text_lines.is_empty());
        assert!(empty.gutter_shadow_rects.is_empty());
    }

    #[test]
    fn spread_chrome_renders_independent_headers_and_footers() {
        let chrome = SpreadChrome::build(
            Some(("第一章 起", 2)),
            Some(("第二章 承", 3)),
            42,
            0.374,
        );
        let left = chrome.pane(SpreadSide::Left).unwrap();
        let right = chrome.pane(SpreadSide::Right).unwrap();
        assert_eq!(left.header, "第一章 起");
        assert_eq!(left.footer, "2 / 42 · 37%");
        assert_eq!(right.header, "第二章 承");
        assert_eq!(right.footer, "3 / 42 · 37%");
        assert_eq!(left.page_number, 2);
        assert_eq!(right.page_number, 3);
        assert_eq!(chrome.reading_progress, 0.374);
        assert_eq!(
            chrome.reader_chrome(SpreadSide::Left).unwrap(),
            RenderChrome::new("第一章 起", "2 / 42 · 37%").with_progress(0.374)
        );
        assert!(chrome.reader_chrome(SpreadSide::Right).is_some());

        let single = SpreadChrome::build(Some(("序章", 1)), None, 42, f32::NAN);
        assert!(single.pane(SpreadSide::Left).is_some());
        assert!(single.pane(SpreadSide::Right).is_none());
        assert_eq!(single.pane(SpreadSide::Left).unwrap().footer, "1 / 42 · 0%");
        assert!(single.reader_chrome(SpreadSide::Right).is_none());
    }

    #[test]
    fn spread_turn_animation_meets_60fps_frame_budget() {
        // 240 frames of dual-page curl uniform + composite plan generation
        // must stay comfortably under a 60 fps frame budget (16.67 ms/frame).
        let theme = ReaderTheme::parchment();
        let left_layout = test_page(
            0,
            0,
            200,
            (0..14)
                .map(|row| test_line("左页模拟页面内容", 0, 0.0, row as f32 * 28.0, 200.0))
                .collect(),
        );
        let right_layout = test_page(
            1,
            200,
            400,
            (0..14)
                .map(|row| test_line("右页模拟页面内容", 200, 0.0, row as f32 * 28.0, 200.0))
                .collect(),
        );
        let left = PageContent::new(left_layout);
        let right = PageContent::new(right_layout);

        let frames = 240usize;
        let started = Instant::now();
        let mut last_plan = None;
        for frame in 0..frames {
            let progress = frame as f32 / (frames - 1) as f32;
            let state = PageCurlState::new(PageTurnMode::SpreadCurl, progress)
                .with_pointer([1200.0, 400.0], [400.0 + 600.0 * progress, 400.0]);
            let uniform = state.to_uniform(1360.0, 910.0, [0.9, 0.85, 0.75, 1.0], false);
            assert_eq!(uniform.mode, SPREAD_CURL_SHADER_MODE);
            assert_eq!(uniform.screen_size, [1360.0, 910.0]);
            let plan = compose_spread_plan(Some(&left), Some(&right), &theme, [1360.0, 910.0]);
            assert!(!plan.gutter_shadow_rects.is_empty());
            last_plan = Some(plan);
        }
        let elapsed = started.elapsed();
        let per_frame = elapsed / frames as u32;
        assert!(last_plan.is_some());
        assert!(
            per_frame <= Duration::from_millis(16),
            "dual-page turn averaged {per_frame:?}/frame ({elapsed:?} for {frames} frames), budget is 16.67 ms (60 fps)"
        );
        // Sanity: per-frame uniform state is finite across the full turn.
        for progress in [0.0, 0.25, 0.5, 0.75, 1.0] {
            let state = PageCurlState::new(PageTurnMode::SpreadCurl, progress);
            let uniform = state.to_uniform(1360.0, 910.0, [0.0; 4], true);
            assert!(uniform.progress >= 0.0 && uniform.progress <= 1.0);
            assert_eq!(uniform.mode, 3);
        }
    }
}
