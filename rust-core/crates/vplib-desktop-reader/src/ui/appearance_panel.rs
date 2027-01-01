//! V2.2 desktop reader appearance panel (T-2208).
//!
//! Three-tab egui panel for the decoupled paper color, text color and paper
//! texture dimensions. Every control mutates a [`ReaderAppearanceConfig`] copy
//! in place; callers persist it after `show_appearance_panel` returns `true`.
//! Slider/color edits only touch the config (no text re-layout is triggered by
//! this module), keeping live drags at 60 FPS.

use std::collections::HashMap;

use egui::{
    Color32, Context, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2,
};
use vplib_common::config::appearance::{
    PaperTextureId, ReaderAppearanceConfig, PAPER_COLOR_PRESETS, QUICK_APPEARANCE_PRESETS,
    TEXT_COLOR_PRESETS,
};
use vplib_common::config::color_math::{
    check_contrast, parse_hex_rgb, rgb_to_hex, suggest_readable_text_hex, wcag_contrast_ratio,
    WCAG_LOW_CONTRAST_WARNING_RATIO,
};

const PANEL_TEXT: Color32 = Color32::from_rgb(43, 33, 24);
const PANEL_MUTED: Color32 = Color32::from_rgb(122, 82, 48);
const PANEL_ACCENT: Color32 = Color32::from_rgb(122, 82, 48);
fn button_fill() -> Color32 {
    Color32::from_rgb(239, 226, 204)
}
fn selected_fill() -> Color32 {
    Color32::from_rgb(234, 217, 188)
}

/// Tabs of the appearance panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppearanceTab {
    PaperColor,
    TextColor,
    PaperTexture,
}

impl AppearanceTab {
    pub const ALL: [Self; 3] = [Self::PaperColor, Self::TextColor, Self::PaperTexture];

    pub fn label(self) -> &'static str {
        match self {
            Self::PaperColor => "纸张颜色",
            Self::TextColor => "文字颜色",
            Self::PaperTexture => "纸张纹路",
        }
    }
}

/// Mutable UI state kept across frames by the reader HUD.
#[derive(Clone)]
pub struct AppearancePanelState {
    pub tab: AppearanceTab,
    pub custom_picker: Option<AppearanceTab>,
    /// HSV picker value: hue degrees `[0, 360)`, saturation/value `[0, 1]`.
    pub hsv: [f32; 3],
    pub hex_input: String,
    preview_textures: HashMap<PaperTextureId, egui::TextureHandle>,
}

impl std::fmt::Debug for AppearancePanelState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppearancePanelState")
            .field("tab", &self.tab)
            .field("custom_picker", &self.custom_picker)
            .field("hsv", &self.hsv)
            .field("hex_input", &self.hex_input)
            .finish()
    }
}

impl Default for AppearancePanelState {
    fn default() -> Self {
        Self {
            tab: AppearanceTab::PaperColor,
            custom_picker: None,
            hsv: [40.0, 0.1, 0.98],
            hex_input: String::new(),
            preview_textures: HashMap::new(),
        }
    }
}

impl AppearancePanelState {
    pub fn new() -> Self {
        Self::default()
    }

    fn sync_picker_from_hex(&mut self, hex: &str) {
        if let Some(rgb) = parse_hex_rgb(hex) {
            self.hsv = rgb_to_hsv(rgb);
            self.hex_input = rgb_to_hex(rgb);
        }
    }

    fn ensure_previews(&mut self, ctx: &Context) {
        for id in PaperTextureId::ALL {
            if self.preview_textures.contains_key(&id) {
                continue;
            }
            let (size, rgba) = preview_rgba(id);
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [size as usize, size as usize],
                &rgba,
            );
            let handle = ctx.load_texture(
                format!("conireader_paper_preview_{}", id.as_str()),
                image,
                egui::TextureOptions::LINEAR,
            );
            self.preview_textures.insert(id, handle);
        }
    }
}

/// Draw the appearance panel into a settings drawer.
///
/// Returns `true` when `config` changed this frame.
pub fn show_appearance_panel(
    ui: &mut Ui,
    state: &mut AppearancePanelState,
    config: &mut ReaderAppearanceConfig,
) -> bool {
    let ctx = ui.ctx().clone();
    state.ensure_previews(&ctx);
    let mut changed = false;

    // Quick combination capsule bar.
    ui.horizontal_wrapped(|ui| {
        for preset in QUICK_APPEARANCE_PRESETS.iter() {
            let selected = config.paper_color_preset.as_deref() == Some(preset.paper_color_preset)
                && config.text_color_preset.as_deref() == Some(preset.text_color_preset)
                && config.paper_texture_id == preset.paper_texture_id;
            let fill = if selected { selected_fill() } else { button_fill() };
            if ui
                .add(egui::Button::new(RichText::new(preset.name_zh).color(PANEL_TEXT)).fill(fill))
                .clicked()
            {
                config.apply_quick_preset(preset);
                changed = true;
            }
        }
    });
    ui.add_space(6.0);

    // Segmented tab control.
    ui.horizontal(|ui| {
        for tab in AppearanceTab::ALL {
            let selected = state.tab == tab;
            let fill = if selected { selected_fill() } else { button_fill() };
            if ui
                .add(egui::Button::new(RichText::new(tab.label()).color(PANEL_TEXT)).fill(fill))
                .clicked()
            {
                state.tab = tab;
                state.custom_picker = None;
            }
        }
    });
    ui.separator();

    match state.tab {
        AppearanceTab::PaperColor => {
            changed |= draw_color_tab(
                ui,
                state,
                config,
                ColorDimension::Paper,
            );
        }
        AppearanceTab::TextColor => {
            changed |= draw_color_tab(ui, state, config, ColorDimension::Text);
            ui.add_space(8.0);
            changed |= draw_contrast_bar(ui, config);
        }
        AppearanceTab::PaperTexture => {
            changed |= draw_texture_tab(ui, state, config);
        }
    }
    changed
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColorDimension {
    Paper,
    Text,
}

fn draw_color_tab(
    ui: &mut Ui,
    state: &mut AppearancePanelState,
    config: &mut ReaderAppearanceConfig,
    dimension: ColorDimension,
) -> bool {
    let mut changed = false;
    let selected_hex = match dimension {
        ColorDimension::Paper => config.paper_color_hex.clone(),
        ColorDimension::Text => config.text_color_hex.clone(),
    };
    let confirm_hex = |config: &mut ReaderAppearanceConfig, hex: &str| -> bool {
        match dimension {
            ColorDimension::Paper => {
                if config.paper_color_hex.eq_ignore_ascii_case(hex) {
                    return false;
                }
                config.set_paper_color(hex);
                true
            }
            ColorDimension::Text => {
                if config.text_color_hex.eq_ignore_ascii_case(hex) {
                    return false;
                }
                config.set_text_color(hex);
                true
            }
        }
    };

    ui.label(RichText::new("预设色块").strong().color(PANEL_TEXT));
    ui.horizontal_wrapped(|ui| match dimension {
        ColorDimension::Paper => {
            for preset in PAPER_COLOR_PRESETS.iter() {
                if preset_swatch(ui, preset.hex, preset.hex.eq_ignore_ascii_case(&selected_hex), 30.0)
                    .on_hover_text(preset.name_zh)
                    .clicked()
                {
                    if confirm_hex(config, preset.hex) {
                        changed = true;
                    }
                }
            }
        }
        ColorDimension::Text => {
            let paper = parse_hex_rgb(&config.paper_color_hex)
                .map(|rgb| Color32::from_rgb(rgb[0], rgb[1], rgb[2]))
                .unwrap_or(Color32::WHITE);
            for preset in TEXT_COLOR_PRESETS.iter() {
                if text_preset_swatch(
                    ui,
                    preset.hex,
                    paper,
                    preset.hex.eq_ignore_ascii_case(&selected_hex),
                    preset.name_zh,
                )
                .clicked()
                {
                    if confirm_hex(config, preset.hex) {
                        changed = true;
                    }
                }
            }
        }
    });

    ui.add_space(6.0);
    ui.label(RichText::new("自定义颜色与最近使用").strong().color(PANEL_TEXT));
    ui.horizontal_wrapped(|ui| {
        let open = state.custom_picker == Some(state.tab.clone_tab(dimension));
        if ui
            .add(
                egui::Button::new(RichText::new("🎨 自定义").color(PANEL_TEXT))
                    .fill(if open { selected_fill() } else { button_fill() }),
            )
            .clicked()
        {
            if open {
                state.custom_picker = None;
            } else {
                state.custom_picker = Some(state.tab.clone_tab(dimension));
                state.sync_picker_from_hex(&selected_hex);
            }
        }
        let history = match dimension {
            ColorDimension::Paper => config.custom_paper_history.clone(),
            ColorDimension::Text => config.custom_text_history.clone(),
        };
        for hex in history {
            if preset_swatch(ui, &hex, hex.eq_ignore_ascii_case(&selected_hex), 26.0).clicked() {
                if confirm_hex(config, &hex) {
                    changed = true;
                }
            }
        }
    });

    if state.custom_picker == Some(state.tab.clone_tab(dimension)) {
        ui.add_space(6.0);
        ui.group(|ui| {
            if hsv_picker(ui, &mut state.hsv) {
                let rgb = hsv_to_rgb(state.hsv[0], state.hsv[1], state.hsv[2]);
                let hex = rgb_to_hex(rgb);
                state.hex_input = hex.clone();
                if confirm_hex(config, &hex) {
                    changed = true;
                }
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("HEX").color(PANEL_TEXT));
                let response = ui.add(
                    egui::TextEdit::singleline(&mut state.hex_input)
                        .desired_width(96.0)
                        .hint_text("#RRGGBB"),
                );
                if response.changed() {
                    if let Some(rgb) = parse_hex_rgb(&state.hex_input) {
                        let hex = rgb_to_hex(rgb);
                        state.hsv = rgb_to_hsv(rgb);
                        if confirm_hex(config, &hex) {
                            changed = true;
                        }
                    }
                }
                if ui
                    .add(egui::Button::new(RichText::new("记录色块").color(PANEL_TEXT)).fill(button_fill()))
                    .clicked()
                {
                    let hex = state.hex_input.clone();
                    if confirm_hex(config, &hex) {
                        changed = true;
                    }
                    if let Some(rgb) = parse_hex_rgb(&hex) {
                        let hex = rgb_to_hex(rgb);
                        match dimension {
                            ColorDimension::Paper => {
                                config.record_custom_paper_color(&hex);
                            }
                            ColorDimension::Text => {
                                config.record_custom_text_color(&hex);
                            }
                        }
                        changed = true;
                        state.custom_picker = None;
                    }
                }
            });
        });
    }

    // Live derived palette summary.
    if dimension == ColorDimension::Text {
        ui.add_space(4.0);
        let ratio = wcag_contrast_ratio(&config.paper_color_hex, &config.text_color_hex);
        ui.label(
            RichText::new(format!("当前对比度 {:.2}:1", ratio))
                .small()
                .color(PANEL_MUTED),
        );
    }
    changed
}

impl AppearanceTab {
    fn clone_tab(self, dimension: ColorDimension) -> AppearanceTab {
        match dimension {
            ColorDimension::Paper => AppearanceTab::PaperColor,
            ColorDimension::Text => AppearanceTab::TextColor,
        }
    }
}

fn draw_contrast_bar(ui: &mut Ui, config: &mut ReaderAppearanceConfig) -> bool {
    let report = check_contrast(&config.paper_color_hex, &config.text_color_hex);
    if report.ratio >= WCAG_LOW_CONTRAST_WARNING_RATIO {
        return false;
    }
    let mut changed = false;
    let frame = egui::Frame::group(ui.style())
        .fill(Color32::from_rgb(252, 232, 204))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(200, 120, 50)));
    frame.show(ui, |ui| {
        ui.label(
            RichText::new("当前字色与纸色对比度较低，可能影响阅读清晰度")
                .color(PANEL_TEXT),
        );
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("对比度 {:.2}:1（建议 ≥ 4.5）", report.ratio))
                    .small()
                    .color(PANEL_MUTED),
            );
            if ui
                .add(
                    egui::Button::new(RichText::new("一键优化字色亮度").color(PANEL_TEXT))
                        .fill(selected_fill()),
                )
                .clicked()
            {
                let optimized =
                    suggest_readable_text_hex(&config.paper_color_hex, &config.text_color_hex);
                config.set_text_color(&optimized);
                changed = true;
            }
        });
    });
    changed
}

fn draw_texture_tab(
    ui: &mut Ui,
    state: &mut AppearancePanelState,
    config: &mut ReaderAppearanceConfig,
) -> bool {
    let mut changed = false;
    ui.label(
        RichText::new(format!("纸纹材质（共 {} 款）", PaperTextureId::ALL.len()))
            .strong()
            .color(PANEL_TEXT),
    );
    egui::ScrollArea::vertical()
        .max_height(380.0)
        .show(ui, |ui| {
            egui::Grid::new("conireader_paper_texture_grid")
                .num_columns(4)
                .spacing([8.0, 6.0])
                .show(ui, |ui| {
                    for (index, id) in PaperTextureId::ALL.iter().enumerate() {
                        let selected = config.paper_texture_id == *id;
                        let name = id.name_zh();
                        let frame = egui::Frame::group(ui.style())
                            .fill(if selected { selected_fill() } else { button_fill() })
                            .stroke(Stroke::new(
                                if selected { 2.0_f32 } else { 1.0_f32 },
                                if selected {
                                    PANEL_ACCENT
                                } else {
                                    Color32::from_rgba_unmultiplied(160, 130, 95, 120)
                                },
                            ));
                        frame.show(ui, |ui| {
                            ui.vertical_centered(|ui| {
                                let texture = state.preview_textures.get(id);
                                let clicked = if let Some(texture) = texture {
                                    ui.add(
                                        egui::Image::new((texture.id(), Vec2::splat(40.0)))
                                            .sense(Sense::click()),
                                    )
                                    .clicked()
                                } else {
                                    false
                                };
                                let label_clicked = ui
                                    .selectable_label(
                                        selected,
                                        RichText::new(name).color(PANEL_TEXT),
                                    )
                                    .clicked();
                                if clicked || label_clicked {
                                    if config.paper_texture_id != *id {
                                        config.set_paper_texture(
                                            *id,
                                            config.texture_intensity,
                                            config.texture_scale,
                                        );
                                        changed = true;
                                    }
                                }
                            });
                        });
                        if index % 4 == 3 {
                            ui.end_row();
                        }
                    }
                });
        });

    ui.add_space(8.0);
    let mut intensity_pct = f64::from(config.texture_intensity) * 100.0;
    if ui
        .add(
            egui::Slider::new(&mut intensity_pct, 0.0..=100.0)
                .text(RichText::new("纹路强度 (%)").color(PANEL_TEXT)),
        )
        .changed()
    {
        config.set_paper_texture(
            config.paper_texture_id,
            (intensity_pct / 100.0) as f32,
            config.texture_scale,
        );
        changed = true;
    }
    let mut scale_pct = f64::from(config.texture_scale) * 100.0;
    if ui
        .add(
            egui::Slider::new(&mut scale_pct, 50.0..=200.0)
                .text(RichText::new("纹路大小 (%)").color(PANEL_TEXT)),
        )
        .changed()
    {
        config.set_paper_texture(
            config.paper_texture_id,
            config.texture_intensity,
            (scale_pct / 100.0) as f32,
        );
        changed = true;
    }
    changed
}

fn preset_swatch(ui: &mut Ui, hex: &str, selected: bool, size: f32) -> egui::Response {
    let color = parse_hex_rgb(hex)
        .map(|rgb| Color32::from_rgb(rgb[0], rgb[1], rgb[2]))
        .unwrap_or(Color32::GRAY);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let painter = ui.painter();
    painter.rect_filled(rect, 6.0, color);
    let stroke = if selected {
        Stroke::new(2.5_f32, PANEL_ACCENT)
    } else {
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(180, 160, 135, 200))
    };
    painter.rect_stroke(rect, 6.0, stroke, egui::StrokeKind::Inside);
    if selected {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "✓",
            egui::FontId::proportional(size * 0.45),
            Color32::from_rgb(40, 28, 18),
        );
    }
    response
}

fn text_preset_swatch(
    ui: &mut Ui,
    hex: &str,
    paper: Color32,
    selected: bool,
    tooltip: &str,
) -> egui::Response {
    let text_color = parse_hex_rgb(hex)
        .map(|rgb| Color32::from_rgb(rgb[0], rgb[1], rgb[2]))
        .unwrap_or(Color32::BLACK);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
    let painter = ui.painter();
    painter.rect_filled(rect, 6.0, paper);
    let stroke = if selected {
        Stroke::new(2.5_f32, PANEL_ACCENT)
    } else {
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(180, 160, 135, 200))
    };
    painter.rect_stroke(rect, 6.0, stroke, egui::StrokeKind::Inside);
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "A",
        egui::FontId::proportional(20.0),
        text_color,
    );
    response.on_hover_text(tooltip)
}

fn hsv_picker(ui: &mut Ui, hsv: &mut [f32; 3]) -> bool {
    let mut changed = false;
    // Saturation / value plane drawn with a mesh for the current hue.
    let size = Vec2::new(200.0, 84.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter();
    if response.clicked() || response.dragged() {
        if let Some(pos) = response.interact_pointer_pos() {
            let u = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
            let v = (1.0 - (pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
            hsv[1] = u;
            hsv[2] = v;
            changed = true;
        }
    }
    let h = hsv[0];
    let cols = 16usize;
    let rows = 6usize;
    let mut mesh = egui::Mesh::default();
    for y in 0..=rows {
        let v = 1.0 - y as f32 / rows as f32;
        for x in 0..=cols {
            let s = x as f32 / cols as f32;
            let rgb = hsv_to_rgb(h, s, v);
            let pos = Pos2::new(
                rect.left() + rect.width() * (x as f32 / cols as f32),
                rect.top() + rect.height() * (y as f32 / rows as f32),
            );
            mesh.vertices.push(egui::epaint::Vertex {
                pos,
                uv: Pos2::ZERO,
                color: Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
            });
        }
    }
    let stride = (cols + 1) as u32;
    for y in 0..rows as u32 {
        for x in 0..cols as u32 {
            let i = y * stride + x;
            mesh.indices.extend_from_slice(&[i, i + 1, i + stride, i + 1, i + stride + 1, i + stride]);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(180, 160, 135, 200)),
        egui::StrokeKind::Inside,
    );
    // Mark current S/V point.
    let marker = Rect::from_center_size(
        Pos2::new(
            rect.left() + rect.width() * hsv[1],
            rect.top() + rect.height() * (1.0 - hsv[2]),
        ),
        Vec2::splat(8.0),
    );
    painter.rect_stroke(
        marker,
        4.0,
        Stroke::new(1.5_f32, Color32::WHITE),
        egui::StrokeKind::Inside,
    );

    // Hue strip.
    let (hue_rect, hue_response) =
        ui.allocate_exact_size(Vec2::new(200.0, 14.0), Sense::click_and_drag());
    let hue_painter = ui.painter();
    let steps = 24usize;
    for i in 0..steps {
        let x0 = hue_rect.left() + hue_rect.width() * (i as f32 / steps as f32);
        let x1 = hue_rect.left() + hue_rect.width() * ((i + 1) as f32 / steps as f32);
        let rgb = hsv_to_rgb(i as f32 / steps as f32 * 360.0, 1.0, 1.0);
        hue_painter.rect_filled(
            Rect::from_min_max(Pos2::new(x0, hue_rect.top()), Pos2::new(x1, hue_rect.bottom())),
            0.0,
            Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
        );
    }
    if hue_response.clicked() || hue_response.dragged() {
        if let Some(pos) = hue_response.interact_pointer_pos() {
            let u = ((pos.x - hue_rect.left()) / hue_rect.width()).clamp(0.0, 0.999);
            hsv[0] = u * 360.0;
            changed = true;
        }
    }
    changed
}

fn preview_rgba(id: PaperTextureId) -> (u32, Vec<u8>) {
    let size = 48u32;
    let data = vplib_reader::bake_paper_texture_sized(id, size);
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for px in data.pixels.chunks_exact(4) {
        let signed = (px[0] as f32 - 128.0) / 128.0;
        let gray = (196.0 + signed * 42.0).clamp(0.0, 255.0) as u8;
        rgba.extend_from_slice(&[gray, gray, gray, 255]);
    }
    (size, rgba)
}

/// Convert HSV (`h` degrees, `s`/`v` in `0..=1`) to 8-bit sRGB.
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let h = h.rem_euclid(360.0) / 60.0;
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - ((h % 2.0) - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [
        ((r + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

/// Convert 8-bit sRGB to HSV (`h` degrees, `s`/`v` in `0..=1`).
pub fn rgb_to_hsv(rgb: [u8; 3]) -> [f32; 3] {
    let r = f32::from(rgb[0]) / 255.0;
    let g = f32::from(rgb[1]) / 255.0;
    let b = f32::from(rgb[2]) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let h = if delta <= 1e-6 {
        0.0
    } else if max == r {
        (((g - b) / delta) % 6.0).rem_euclid(6.0) * 60.0
    } else if max == g {
        ((b - r) / delta + 2.0) * 60.0
    } else {
        ((r - g) / delta + 4.0) * 60.0
    };
    let s = if max <= 1e-6 { 0.0 } else { delta / max };
    [h, s, max]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_roundtrip_preserves_primaries_and_gray() {
        for hex in ["#FF0000", "#00FF00", "#0000FF", "#808080", "#F3E9D2"] {
            let rgb = parse_hex_rgb(hex).unwrap();
            let hsv = rgb_to_hsv(rgb);
            let back = hsv_to_rgb(hsv[0], hsv[1], hsv[2]);
            for channel in 0..3 {
                assert!(
                    (i16::from(rgb[channel]) - i16::from(back[channel])).abs() <= 1,
                    "{hex} -> {hsv:?} -> {back:?}"
                );
            }
        }
    }

    #[test]
    fn panel_draws_all_tabs_offscreen_without_panicking() {
        let ctx = Context::default();
        let mut state = AppearancePanelState::new();
        let mut config = ReaderAppearanceConfig::default();
        for tab in AppearanceTab::ALL {
            state.tab = tab;
            state.custom_picker = Some(tab);
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = show_appearance_panel(ui, &mut state, &mut config);
                });
            });
        }
    }

    #[test]
    fn low_contrast_detection_and_optimizer_meet_aa() {
        let mut config = ReaderAppearanceConfig::default();
        config.set_paper_color("#FFFFFF");
        config.set_text_color("#F0F0F0");
        let report = check_contrast(&config.paper_color_hex, &config.text_color_hex);
        assert!(report.ratio < WCAG_LOW_CONTRAST_WARNING_RATIO);
        let optimized = suggest_readable_text_hex(&config.paper_color_hex, &config.text_color_hex);
        config.set_text_color(&optimized);
        assert!(check_contrast(&config.paper_color_hex, &config.text_color_hex).meets_aa);
    }

    #[test]
    fn texture_ids_and_preview_generation_cover_all_materials() {
        for id in PaperTextureId::ALL {
            let (size, rgba) = preview_rgba(id);
            assert_eq!(size, 48);
            assert_eq!(rgba.len(), 48 * 48 * 4);
        }
    }
}
