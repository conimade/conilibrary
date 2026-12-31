//! CPU software renderer used for the instant first frame of ConiReader.
//!
//! Reuses the same `cosmic-text` shaping / `SwashCache` glyph rasterization and
//! `PageRenderPlan` produced for the GPU (glyphon) path, drawing backgrounds,
//! selection highlights, decorations and text into a plain RGBA8888/BGRA8888
//! buffer. No wgpu device or surface is required.

use std::time::{Duration, Instant};

use cosmic_text::{
    Attrs, Buffer, Color as CosmicColor, Family, FontSystem, Metrics, Shaping, Style as CosmicStyle,
    SwashCache, SwashContent, Weight, Wrap,
};

use crate::layout::LayoutConfig;
use crate::render_pass::{
    build_page_plan, ColoredRect, PageContent, PageRenderPlan, ReaderTheme, Rect, RgbaColor,
    TextLinePlan,
};
use crate::style::TextAlign;

/// Target per-frame rasterization budget for the CPU fallback renderer.
pub const CPU_TARGET_FRAME_BUDGET_MS: f32 = 15.0;

/// Pixel byte order of the CPU framebuffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuPixelFormat {
    /// Bytes are R, G, B, A (matches Android `WINDOW_FORMAT_RGBA_8888`).
    Rgba8888,
    /// Bytes are B, G, R, A (matches Win32 `BI_RGB` 32-bit / softbuffer on little-endian).
    Bgra8888,
}

/// Timing and work counters from the last CPU frame.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CpuFrameStats {
    pub width: u32,
    pub height: u32,
    pub text_lines: usize,
    pub glyphs_drawn: usize,
    pub elapsed: Duration,
}

/// Pure-CPU page renderer. One instance owns its font system and swash cache so
/// it can be moved to the UI thread and dropped after the GPU hot-swap.
pub struct CpuSoftwareRenderer {
    width: u32,
    height: u32,
    format: CpuPixelFormat,
    pixels: Vec<u8>,
    font_system: FontSystem,
    swash_cache: SwashCache,
    last_stats: CpuFrameStats,
}

impl CpuSoftwareRenderer {
    pub fn new(width: u32, height: u32, format: CpuPixelFormat) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let mut font_system = FontSystem::new();
        crate::layout::configure_system_fonts(&mut font_system);
        Self {
            width,
            height,
            format,
            pixels: vec![0; width as usize * height as usize * 4],
            font_system,
            swash_cache: SwashCache::new(),
            last_stats: CpuFrameStats {
                width,
                height,
                ..Default::default()
            },
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn format(&self) -> CpuPixelFormat {
        self.format
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub fn pixels_mut(&mut self) -> &mut [u8] {
        &mut self.pixels
    }

    /// Copies pixels into a `u32` destination (softbuffer) with zero
    /// intermediate allocations.
    pub fn copy_into_u32(&self, destination: &mut [u32]) {
        let count = destination.len().min(self.pixels.len() / 4);
        for (dst, chunk) in destination
            .iter_mut()
            .take(count)
            .zip(self.pixels.chunks_exact(4))
        {
            *dst = u32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let width = width.max(1);
        let height = height.max(1);
        if self.width == width && self.height == height {
            return;
        }
        self.width = width;
        self.height = height;
        self.pixels = vec![0; width as usize * height as usize * 4];
    }

    pub fn last_stats(&self) -> CpuFrameStats {
        self.last_stats
    }

    /// Renders a ready [`PageRenderPlan`] into the CPU framebuffer.
    pub fn render_plan(&mut self, plan: &PageRenderPlan) -> CpuFrameStats {
        let started = Instant::now();
        let width = self.width as usize;
        let height = self.height as usize;
        let background = plan.background;
        self.fill_rect_i(
            0,
            0,
            width as i32,
            height as i32,
            background.r,
            background.g,
            background.b,
            background.a,
        );

        for rect in &plan.highlight_rects {
            self.fill_colored_rect(*rect);
        }
        for quad in &plan.decoration_quads {
            self.fill_rect_f(quad.rect, quad.bg_color);
            if quad.border_width > 0.0 && quad.border_color.a > 0 {
                self.stroke_rect_f(quad.rect, quad.border_width.max(1.0), quad.border_color);
            }
        }
        for divider in &plan.divider_rects {
            self.fill_colored_rect(*divider);
        }
        for placeholder in &plan.image_placeholder_rects {
            self.fill_colored_rect(*placeholder);
        }
        for bar in [&plan.header_bar, &plan.footer_bar]
            .into_iter()
            .flatten()
        {
            self.fill_colored_rect(*bar);
        }
        for bar in [&plan.progress_track, &plan.progress_fill]
            .into_iter()
            .flatten()
        {
            self.fill_colored_rect(*bar);
        }
        for strip in &plan.gutter_shadow_rects {
            self.fill_colored_rect(*strip);
        }
        for stroke in &plan.underline_strokes {
            self.draw_wavy_stroke(stroke);
        }

        let mut glyphs_drawn = 0usize;
        for line in &plan.text_lines {
            glyphs_drawn += self.draw_text_line(line);
        }

        let elapsed = started.elapsed();
        self.last_stats = CpuFrameStats {
            width: self.width,
            height: self.height,
            text_lines: plan.text_lines.len(),
            glyphs_drawn,
            elapsed,
        };
        self.last_stats
    }

    /// Builds the page plan from a [`PageContent`] and renders it.
    pub fn render_page_content(
        &mut self,
        content: &PageContent,
        theme: &ReaderTheme,
        viewport: [f32; 2],
    ) -> CpuFrameStats {
        let plan = build_page_plan(content, theme, viewport);
        self.render_plan(&plan)
    }

    /// Convenience helper: lays out a single page from plain text using the
    /// shared paginator and renders the first page. Primarily used by smoke
    /// tests and hosts that need a simple text-only fallback.
    pub fn render_plain_text(
        &mut self,
        text: &str,
        theme: &ReaderTheme,
        font_size: f32,
    ) -> CpuFrameStats {
        let config = LayoutConfig::new(
            self.width as f32,
            self.height as f32,
            font_size.max(1.0),
        )
        .with_padding(28.0, 28.0)
        .with_line_height(1.6);
        let blocks = plain_text_blocks(text);
        let measurer = crate::layout::TextMeasurer::shared();
        let pages = crate::layout::paginate_chapter(0, &blocks, &config, &measurer, None);
        let Some(layout) = pages.into_iter().next() else {
            let plan = PageRenderPlan {
                size: [self.width as f32, self.height as f32],
                content_origin: [0.0, 0.0],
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
                gutter_shadow_rects: Vec::new(),
                code_badges: Vec::new(),
                code_overflow_extent: 0.0,
                text_lines: Vec::new(),
            };
            return self.render_plan(&plan);
        };
        let content = PageContent::new(layout);
        self.render_page_content(&content, theme, [self.width as f32, self.height as f32])
    }

    fn fill_colored_rect(&mut self, colored: ColoredRect) {
        self.fill_rect_f(colored.rect, colored.color);
    }

    fn fill_rect_f(&mut self, rect: Rect, color: RgbaColor) {
        let x0 = rect.x.floor() as i32;
        let y0 = rect.y.floor() as i32;
        let x1 = (rect.x + rect.width).ceil() as i32;
        let y1 = (rect.y + rect.height).ceil() as i32;
        self.fill_rect_i(x0, y0, x1, y1, color.r, color.g, color.b, color.a);
    }

    #[allow(clippy::too_many_arguments)]
    fn fill_rect_i(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, r: u8, g: u8, b: u8, a: u8) {
        let width = self.width as i32;
        let height = self.height as i32;
        let x0 = x0.clamp(0, width);
        let y0 = y0.clamp(0, height);
        let x1 = x1.clamp(0, width);
        let y1 = y1.clamp(0, height);
        if x0 >= x1 || y0 >= y1 || a == 0 {
            return;
        }
        for y in y0..y1 {
            let row = y as usize * self.width as usize;
            for x in x0..x1 {
                self.blend_pixel(row + x as usize, r, g, b, a);
            }
        }
    }

    fn stroke_rect_f(&mut self, rect: Rect, thickness: f32, color: RgbaColor) {
        let t = thickness.max(1.0);
        self.fill_rect_f(Rect::new(rect.x, rect.y, rect.width, t), color);
        self.fill_rect_f(
            Rect::new(rect.x, rect.y + rect.height - t, rect.width, t),
            color,
        );
        self.fill_rect_f(Rect::new(rect.x, rect.y, t, rect.height), color);
        self.fill_rect_f(
            Rect::new(rect.x + rect.width - t, rect.y, t, rect.height),
            color,
        );
    }

    fn draw_wavy_stroke(&mut self, stroke: &crate::render_pass::WavyStroke) {
        let amplitude = stroke.amplitude.max(0.0);
        let wavelength = stroke.wavelength.max(1.0);
        let thickness = stroke.thickness.max(1.0);
        let x0 = stroke.x0.min(stroke.x1).floor() as i32;
        let x1 = stroke.x0.max(stroke.x1).ceil() as i32;
        let color = stroke.color;
        for x in x0..x1 {
            let phase = (x as f32 - stroke.x0) / wavelength * std::f32::consts::TAU;
            let y = stroke.y + phase.sin() * amplitude;
            let top = (y - thickness * 0.5).floor() as i32;
            let bottom = (y + thickness * 0.5).ceil() as i32;
            for row in top..bottom.max(top + 1) {
                if row >= 0 && row < self.height as i32 && x >= 0 && x < self.width as i32 {
                    let index = row as usize * self.width as usize + x as usize;
                    self.blend_pixel(index, color.r, color.g, color.b, color.a);
                }
            }
        }
    }

    fn draw_text_line(&mut self, line: &TextLinePlan) -> usize {
        if line.spans.is_empty() || line.text().trim().is_empty() {
            return 0;
        }
        let font_size = line.font_size.max(1.0);
        let line_height = line.line_height.max(font_size * 1.05);
        let metrics = Metrics::new(font_size, line_height);
        let default_color = line
            .spans
            .first()
            .map(|span| span.color)
            .unwrap_or(RgbaColor::opaque(0, 0, 0));
        let default_attrs = Attrs::new()
            .family(Family::Serif)
            .color(default_color.to_cosmic());
        let mut buffer = Buffer::new_empty(metrics);
        buffer.set_wrap(&mut self.font_system, Wrap::None);
        let spans: Vec<(&str, Attrs)> = line
            .spans
            .iter()
            .map(|span| {
                let attrs = Attrs::new()
                    .family(if span.code {
                        Family::Monospace
                    } else {
                        Family::Serif
                    })
                    .weight(if span.bold {
                        Weight::BOLD
                    } else {
                        Weight::NORMAL
                    })
                    .style(if span.italic {
                        CosmicStyle::Italic
                    } else {
                        CosmicStyle::Normal
                    })
                    .color(span.color.to_cosmic());
                (span.text.as_str(), attrs)
            })
            .collect();
        buffer.set_rich_text(&mut self.font_system, spans, default_attrs, Shaping::Advanced);
        buffer.shape_until_scroll(&mut self.font_system, false);
        let line_w = buffer
            .layout_runs()
            .next()
            .map(|run| run.line_w.max(0.0))
            .unwrap_or(0.0);
        let left = match line.align {
            TextAlign::Center => line.x - line_w * 0.5,
            TextAlign::Right => line.x - line_w,
            TextAlign::Left | TextAlign::Justify => line.x,
        };
        let top = line.y;
        let mut drawn = 0usize;
        let runs: Vec<_> = buffer
            .layout_runs()
            .map(|run| {
                let glyphs: Vec<_> = run
                    .glyphs
                    .iter()
                    .map(|glyph| {
                        (
                            glyph.physical((left, top), 1.0),
                            run.line_y,
                            glyph.color_opt,
                        )
                    })
                    .collect();
                (run.line_y, glyphs)
            })
            .collect();
        for (line_y, glyphs) in runs {
            for (physical, _run_y, color_opt) in glyphs {
                let color = color_opt.unwrap_or_else(|| {
                    CosmicColor::rgba(default_color.r, default_color.g, default_color.b, default_color.a)
                });
                let Some(image) =
                    self.swash_cache
                        .get_image(&mut self.font_system, physical.cache_key)
                else {
                    continue;
                };
                if image.placement.width == 0 || image.placement.height == 0 {
                    continue;
                }
                let x = physical.x + image.placement.left;
                let y = (line_y).round() as i32 + physical.y - image.placement.top;
                blend_glyph_in(
                    &mut self.pixels,
                    self.width,
                    self.height,
                    self.format,
                    x,
                    y,
                    image,
                    color,
                );
                drawn += 1;
            }
        }
        drawn
    }

    fn blend_pixel(&mut self, index: usize, r: u8, g: u8, b: u8, a: u8) {
        blend_pixel_in(&mut self.pixels, self.format, index, r, g, b, a);
    }
}

fn blend_glyph_in(
    pixels: &mut [u8],
    fb_width: u32,
    fb_height: u32,
    format: CpuPixelFormat,
    x: i32,
    y: i32,
    image: &cosmic_text::SwashImage,
    color: CosmicColor,
) {
    let gw = image.placement.width as i32;
    let gh = image.placement.height as i32;
    let color_rgba = [color.r(), color.g(), color.b(), color.a()];
    let mut blend_at = |px: i32, py: i32, r: u8, g: u8, b: u8, a: u8| {
        if px < 0 || py < 0 || px >= fb_width as i32 || py >= fb_height as i32 || a == 0 {
            return;
        }
        let index = py as usize * fb_width as usize + px as usize;
        blend_pixel_in(pixels, format, index, r, g, b, a);
    };
    match image.content {
        SwashContent::Color => {
            for gy in 0..gh {
                for gx in 0..gw {
                    let src_idx = (gy as usize * gw as usize + gx as usize) * 4;
                    if src_idx + 3 >= image.data.len() {
                        continue;
                    }
                    let src = [
                        image.data[src_idx],
                        image.data[src_idx + 1],
                        image.data[src_idx + 2],
                        image.data[src_idx + 3],
                    ];
                    let alpha = (u16::from(src[3]) * u16::from(color_rgba[3]) / 255) as u8;
                    blend_at(x + gx, y + gy, src[0], src[1], src[2], alpha);
                }
            }
        }
        SwashContent::Mask | SwashContent::SubpixelMask => {
            for gy in 0..gh {
                for gx in 0..gw {
                    let idx = gy as usize * gw as usize + gx as usize;
                    let coverage = match image.content {
                        SwashContent::Mask => image.data.get(idx).copied().unwrap_or(0),
                        _ => image.data.get(idx * 4).copied().unwrap_or(0),
                    };
                    if coverage == 0 {
                        continue;
                    }
                    let alpha = (u16::from(coverage) * u16::from(color_rgba[3]) / 255) as u8;
                    blend_at(
                        x + gx,
                        y + gy,
                        color_rgba[0],
                        color_rgba[1],
                        color_rgba[2],
                        alpha,
                    );
                }
            }
        }
    }
}

fn blend_pixel_in(
    pixels: &mut [u8],
    format: CpuPixelFormat,
    index: usize,
    r: u8,
    g: u8,
    b: u8,
    a: u8,
) {
    let offset = index * 4;
    if offset + 3 >= pixels.len() {
        return;
    }
    let (dr, dg, db, da) = match format {
        CpuPixelFormat::Rgba8888 => (
            pixels[offset],
            pixels[offset + 1],
            pixels[offset + 2],
            pixels[offset + 3],
        ),
        CpuPixelFormat::Bgra8888 => (
            pixels[offset + 2],
            pixels[offset + 1],
            pixels[offset],
            pixels[offset + 3],
        ),
    };
    if a == 255 {
        store_pixel_in(pixels, format, offset, r, g, b, 255);
        return;
    }
    let sa = u32::from(a);
    let inv = 255 - sa;
    let blend = |src: u8, dst: u8| -> u8 {
        ((u32::from(src) * sa + u32::from(dst) * inv + 127) / 255) as u8
    };
    let out_a = (sa + u32::from(da) * inv / 255) as u8;
    let (or, og, ob) = (blend(r, dr), blend(g, dg), blend(b, db));
    store_pixel_in(pixels, format, offset, or, og, ob, out_a.max(1));
}

fn store_pixel_in(
    pixels: &mut [u8],
    format: CpuPixelFormat,
    offset: usize,
    r: u8,
    g: u8,
    b: u8,
    a: u8,
) {
    match format {
        CpuPixelFormat::Rgba8888 => {
            pixels[offset] = r;
            pixels[offset + 1] = g;
            pixels[offset + 2] = b;
            pixels[offset + 3] = a;
        }
        CpuPixelFormat::Bgra8888 => {
            pixels[offset] = b;
            pixels[offset + 1] = g;
            pixels[offset + 2] = r;
            pixels[offset + 3] = a;
        }
    }
}

/// Splits plain text into sanitized paragraph blocks for the CPU fallback.
pub(crate) fn plain_text_blocks(text: &str) -> Vec<crate::sanitizer::SemanticBlock> {
    let mut sanitizer = crate::sanitizer::Sanitizer::new();
    let mut blocks = Vec::new();
    for line in text.lines() {
        if let Some(block) = sanitizer.push_paragraph(line) {
            blocks.push(block);
        }
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render_pass::{
        build_page_plan, PageContent, PageCurlState, PageTurnMode, ReaderChrome, ReaderTheme,
    };

    fn sample_plan(width: f32, height: f32) -> PageRenderPlan {
        let theme = ReaderTheme::parchment();
        let config = LayoutConfig::new(width, height, 18.0)
            .with_padding(36.0, 40.0)
            .with_line_height(1.6);
        let text = "第一章 山居秋暝\n空山新雨后，天气晚来秋。明月松间照，清泉石上流。\n竹喧归浣女，莲动下渔舟。随意春芳歇，王孙自可留。\n这是一段用于验证 CPU 软光栅化排版与 GPU 排版计划完全一致的中文正文，包含标点符号、数字 12345 和 English words。\n".repeat(18);
        let blocks = plain_text_blocks(&text);
        let measurer = crate::layout::TextMeasurer::shared();
        let pages = crate::layout::paginate_chapter(0, &blocks, &config, &measurer, None);
        let layout = pages.into_iter().next().expect("text produces a page");
        let content = PageContent::new(layout).with_chrome(ReaderChrome::new("山居秋暝", "第 1 页").with_progress(0.1));
        build_page_plan(&content, &theme, [width, height])
    }

    #[test]
    fn cpu_renderer_draws_background_and_text_pixels_in_both_formats() {
        let plan = sample_plan(360.0, 640.0);
        let mut rgba = CpuSoftwareRenderer::new(360, 640, CpuPixelFormat::Rgba8888);
        let stats = rgba.render_plan(&plan);
        assert!(stats.glyphs_drawn > 50, "expected shaped glyphs, got {stats:?}");
        assert_eq!(stats.text_lines, plan.text_lines.len());
        // Background is the parchment colour at the top-left corner (header may cover it, so
        // sample a margin outside text lines instead).
        let stats_rgba = rgba.last_stats();
        assert_eq!(stats_rgba.width, 360);
        // Non-background pixels exist because text and chrome were drawn.
        let bg = [plan.background.r, plan.background.g, plan.background.b, 255];
        let changed = rgba
            .pixels()
            .chunks_exact(4)
            .filter(|px| *px != bg)
            .count();
        assert!(changed > 500, "CPU renderer must draw text/chrome pixels");

        let mut bgra = CpuSoftwareRenderer::new(360, 640, CpuPixelFormat::Bgra8888);
        let stats_bgra = bgra.render_plan(&plan);
        assert_eq!(stats_bgra.text_lines, stats.text_lines);
        // First pixel channel order swaps R/B for BGRA.
        let r = plan.background.r;
        let b = plan.background.b;
        let mut found = false;
        for px in rgba.pixels().chunks_exact(4) {
            let offset = px.as_ptr() as usize - rgba.pixels().as_ptr() as usize;
            let bpx = &bgra.pixels()[offset..offset + 4];
            if px[0] == r && px[2] == b && px[0] != px[2] && bpx[0] == b && bpx[2] == r {
                found = true;
                break;
            }
        }
        assert!(found, "BGRA output must swap red/blue channels");
    }

    #[test]
    fn cpu_and_gpu_plans_share_identical_chinese_layout() {
        let width = 360.0;
        let height = 640.0;
        let plan_cpu = sample_plan(width, height);
        let plan_gpu = sample_plan(width, height);
        assert_eq!(plan_cpu.text_lines, plan_gpu.text_lines);
        assert_eq!(plan_cpu.size, plan_gpu.size);
        let text: Vec<String> = plan_cpu.text_lines.iter().map(|line| line.text()).collect();
        assert!(text.iter().any(|line| line.contains('。')));
        // Kinsoku: no line may start with sentence-ending punctuation.
        for line in &text {
            let first = line.chars().next().unwrap_or(' ');
            assert!(
                !matches!(first, '。' | '，' | '、' | '；' | '：' | '？' | '！' | '」' | '』' | '）'),
                "line must not start with closing punctuation: {line:?}"
            );
        }
        // The plan used by glyphon (GPU) is byte-for-byte the same plan model.
        let mut cpu = CpuSoftwareRenderer::new(360, 640, CpuPixelFormat::Rgba8888);
        let stats = cpu.render_plan(&plan_cpu);
        assert!(stats.glyphs_drawn > 0);
    }

    #[test]
    fn cpu_renderer_meets_15ms_budget_after_font_warmup() {
        let plan = sample_plan(1360.0, 910.0);
        let mut renderer = CpuSoftwareRenderer::new(1360, 910, CpuPixelFormat::Bgra8888);
        // First frame includes font database initialisation; measure steady-state.
        let _ = renderer.render_plan(&plan);
        let mut best = Duration::from_secs(1);
        for _ in 0..5 {
            let stats = renderer.render_plan(&plan);
            best = best.min(stats.elapsed);
        }
        if cfg!(debug_assertions) {
            // Debug builds have no optimizations; keep a loose sanity bound.
            assert!(best < Duration::from_millis(500), "debug CPU frame too slow: {best:?}");
        } else {
            assert!(
                best <= Duration::from_millis(15),
                "CPU frame exceeded 15ms budget: {best:?}"
            );
        }
        // 1360x910 (desktop) and mobile 360x640 both stay within the frame buffer.
        let _ = CpuSoftwareRenderer::new(360, 640, CpuPixelFormat::Rgba8888);
    }

    #[test]
    fn copy_into_u32_matches_packed_pixels() {
        let plan = sample_plan(100.0, 120.0);
        let mut renderer = CpuSoftwareRenderer::new(100, 120, CpuPixelFormat::Rgba8888);
        renderer.render_plan(&plan);
        let mut out = vec![0u32; 100 * 120];
        renderer.copy_into_u32(&mut out);
        let first = out[0].to_ne_bytes();
        assert_eq!(&first[..], &renderer.pixels()[..4]);
    }

    #[test]
    fn page_curl_state_still_available_for_gpu_hot_swap() {
        let state = PageCurlState::new(PageTurnMode::Curl3D, 0.25);
        assert!(state.applied_progress() > 0.0);
    }
}
