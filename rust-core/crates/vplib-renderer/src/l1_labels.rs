//! Label atlas and world-space quad geometry for the L1 overview.
//!
//! Every category shelf gets an upright parchment plaque standing on its top
//! face so the category name reads like a physical bookshelf sign from the
//! tilted north-up overview camera. The central pinned-book ring, reading
//! area, service desk, entrance, north marker and the floor legend board get
//! additional baked labels. The atlas stores linear-space straight-alpha RGBA
//! pixels so the label shader can blend the plaques directly over the
//! procedural library geometry.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use vplib_scene::{LibraryTopology, ShelfGroup, DEFAULT_PITCH_DEGREES};

use crate::atlas::SpineFont;

pub const LABEL_ATLAS_WIDTH: u32 = 1024;
pub const LABEL_ATLAS_HEIGHT: u32 = 1024;
const LABEL_FONT_PX: f32 = 46.0;
const EXTRA_FONT_PX: f32 = 44.0;
const LEGEND_FONT_PX: f32 = 38.0;
const LABEL_PAD: u32 = 8;
const LABEL_GAP: u32 = 8;
const QUAD_LIFT: f32 = 0.02;
// Shelf-head plaques are scaled for legibility at the default overview fit
// on both a 1080px portrait phone and a 1360x910 desktop window.
const PLAQUE_MAX_WIDTH: f32 = 8.0;
const PLAQUE_MAX_HEIGHT: f32 = 2.4;
const PLAQUE_STANDOFF: f32 = 0.05;

// Straight-alpha plaque colours (sRGB bytes, converted to linear on bake).
const PLATE_SRGB: [u8; 3] = [244, 228, 200];
const PLATE_BORDER_SRGB: [u8; 3] = [138, 92, 54];
const PLATE_INK_SRGB: [u8; 3] = [54, 32, 18];
const PLATE_CORNER_RADIUS: u32 = 10;
const PLATE_ALPHA: f32 = 0.94;

/// Textured vertex used for L1 labels and legend glyphs.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct L1LabelVertex {
    pub position: [f32; 3],
    pub uv: [f32; 2],
}

impl L1LabelVertex {
    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: [wgpu::VertexAttribute; 2] =
            wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &ATTRIBUTES,
        }
    }
}

/// CPU-side label atlas plus per-label UV rectangles.
pub struct ShelfLabelAtlas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    uv_by_shelf: HashMap<u64, [f32; 4]>,
    aspect_by_shelf: HashMap<u64, f32>,
    uv_by_key: HashMap<&'static str, [f32; 4]>,
    aspect_by_key: HashMap<&'static str, f32>,
}

fn srgb_channel_to_linear(channel: u8) -> f32 {
    let value = f32::from(channel) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_bytes(rgb: [u8; 3]) -> [u8; 3] {
    [
        (srgb_channel_to_linear(rgb[0]) * 255.0).round().clamp(0.0, 255.0) as u8,
        (srgb_channel_to_linear(rgb[1]) * 255.0).round().clamp(0.0, 255.0) as u8,
        (srgb_channel_to_linear(rgb[2]) * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

impl ShelfLabelAtlas {
    /// Rasterizes every shelf category name and the landmark / legend labels.
    pub fn build(topology: &LibraryTopology) -> Option<Self> {
        let font = match SpineFont::load_system_chinese_font() {
            Ok(font) => font,
            Err(err) => {
                log::warn!("L1 shelf labels disabled: {err}");
                return None;
            }
        };
        let width = LABEL_ATLAS_WIDTH;
        let height = LABEL_ATLAS_HEIGHT;
        let mut pixels = vec![0_u8; (width as usize) * (height as usize) * 4];
        let mut uv_by_shelf = HashMap::new();
        let mut aspect_by_shelf = HashMap::new();
        let mut uv_by_key = HashMap::new();
        let mut aspect_by_key = HashMap::new();
        let mut cursor_x = LABEL_GAP;
        let mut cursor_y = LABEL_GAP;
        let mut row_height = 0_u32;
        let mut glyph_cache: HashMap<(u32, u32), (fontdue::Metrics, Vec<u8>)> = HashMap::new();

        let mut pack = |key: Option<(&'static str, u64)>,
                        text: &str,
                        px: f32,
                        plated: bool|
         -> bool {
            let Some((label_w, label_h, coverage)) =
                rasterize_label(&font, text, px, &mut glyph_cache)
            else {
                return true;
            };
            if cursor_x + label_w + LABEL_GAP > width {
                cursor_x = LABEL_GAP;
                cursor_y += row_height + LABEL_GAP;
                row_height = 0;
            }
            if cursor_y + label_h + LABEL_GAP > height {
                log::warn!("L1 label atlas full before {text}");
                return false;
            }
            let plate_rgb = linear_bytes(PLATE_SRGB);
            let border_rgb = linear_bytes(PLATE_BORDER_SRGB);
            let ink_rgb = linear_bytes(PLATE_INK_SRGB);
            for gy in 0..label_h {
                for gx in 0..label_w {
                    let idx = (((cursor_y + gy) as usize) * (width as usize)
                        + (cursor_x + gx) as usize)
                        * 4;
                    if plated {
                        // Rounded-rectangle plaque with a thin warm border.
                        let mut inside = true;
                        let radius = PLATE_CORNER_RADIUS.min(label_w.min(label_h) / 2);
                        let corners = [
                            (gx.min(radius), gy.min(radius)),
                            ((label_w - 1 - gx).min(radius), gy.min(radius)),
                            (gx.min(radius), (label_h - 1 - gy).min(radius)),
                            (
                                (label_w - 1 - gx).min(radius),
                                (label_h - 1 - gy).min(radius),
                            ),
                        ];
                        let corner = if gx < radius && gy < radius {
                            Some(corners[0])
                        } else if gx >= label_w.saturating_sub(radius) && gy < radius {
                            Some(corners[1])
                        } else if gx < radius && gy >= label_h.saturating_sub(radius) {
                            Some(corners[2])
                        } else if gx >= label_w.saturating_sub(radius)
                            && gy >= label_h.saturating_sub(radius)
                        {
                            Some(corners[3])
                        } else {
                            None
                        };
                        if let Some((cx, cy)) = corner {
                            let dx = radius.saturating_sub(cx) as f32;
                            let dy = radius.saturating_sub(cy) as f32;
                            if dx * dx + dy * dy > (radius as f32) * (radius as f32) {
                                inside = false;
                            }
                        }
                        if inside {
                            let border = gx < 2
                                || gy < 2
                                || gx + 2 >= label_w
                                || gy + 2 >= label_h;
                            let rgb = if border { border_rgb } else { plate_rgb };
                            pixels[idx] = rgb[0];
                            pixels[idx + 1] = rgb[1];
                            pixels[idx + 2] = rgb[2];
                            pixels[idx + 3] = (PLATE_ALPHA * 255.0).round() as u8;
                        }
                    }
                    let alpha = coverage[(gy as usize) * (label_w as usize) + gx as usize];
                    if alpha > 0 {
                        let cov = f32::from(alpha) / 255.0;
                        if plated {
                            let plate = if pixels[idx + 3] > 0 {
                                [
                                    f32::from(pixels[idx]),
                                    f32::from(pixels[idx + 1]),
                                    f32::from(pixels[idx + 2]),
                                ]
                            } else {
                                [f32::from(plate_rgb[0]), f32::from(plate_rgb[1]), f32::from(plate_rgb[2])]
                            };
                            let out = [
                                (f32::from(ink_rgb[0]) * cov + plate[0] * (1.0 - cov)).round() as u8,
                                (f32::from(ink_rgb[1]) * cov + plate[1] * (1.0 - cov)).round() as u8,
                                (f32::from(ink_rgb[2]) * cov + plate[2] * (1.0 - cov)).round() as u8,
                            ];
                            pixels[idx] = out[0];
                            pixels[idx + 1] = out[1];
                            pixels[idx + 2] = out[2];
                            pixels[idx + 3] = 255;
                        } else {
                            pixels[idx] = ink_rgb[0];
                            pixels[idx + 1] = ink_rgb[1];
                            pixels[idx + 2] = ink_rgb[2];
                            pixels[idx + 3] = alpha;
                        }
                    }
                }
            }
            let uv = [
                cursor_x as f32 / width as f32,
                cursor_y as f32 / height as f32,
                (cursor_x + label_w) as f32 / width as f32,
                (cursor_y + label_h) as f32 / height as f32,
            ];
            let aspect = label_w as f32 / label_h.max(1) as f32;
            match key {
                Some((name, shelf_id)) => {
                    let _ = name;
                    uv_by_shelf.insert(shelf_id, uv);
                    aspect_by_shelf.insert(shelf_id, aspect);
                }
                None => {}
            }
            if let Some((name, _)) = key {
                if !name.is_empty() {
                    uv_by_key.insert(name, uv);
                    aspect_by_key.insert(name, aspect);
                }
            }
            cursor_x += label_w + LABEL_GAP;
            row_height = row_height.max(label_h);
            true
        };

        // Shelf labels are keyed by shelf id (name is left empty so the
        // keyed map is not polluted).
        for group in &topology.shelf_groups {
            if !pack(Some(("", group.id)), group.name, LABEL_FONT_PX, true) {
                break;
            }
        }

        const EXTRA_LABELS: [(&str, &str, f32, bool); 12] = [
            ("ring", "常用书架", EXTRA_FONT_PX, true),
            ("entrance", "入口", EXTRA_FONT_PX, true),
            ("service_desk", "服务台", EXTRA_FONT_PX, true),
            ("reading_area", "阅读区", EXTRA_FONT_PX, true),
            ("legend_title", "图书分类索引", EXTRA_FONT_PX, false),
            ("legend_a", "A 文学历史", LEGEND_FONT_PX, false),
            ("legend_b", "B 社会科学", LEGEND_FONT_PX, false),
            ("legend_c", "C 自然科学", LEGEND_FONT_PX, false),
            ("legend_d", "D 工程技术", LEGEND_FONT_PX, false),
            ("legend_e", "E 生活艺术", LEGEND_FONT_PX, false),
            ("legend_foot", "21 类 · 5 大色区", LEGEND_FONT_PX, false),
            ("north", "北", EXTRA_FONT_PX, true),
        ];
        for (key, text, px, plated) in EXTRA_LABELS {
            if !pack(Some((key, u64::MAX)), text, px, plated) {
                break;
            }
        }

        if uv_by_shelf.is_empty() && uv_by_key.is_empty() {
            return None;
        }
        Some(Self {
            width,
            height,
            pixels,
            uv_by_shelf,
            aspect_by_shelf,
            uv_by_key,
            aspect_by_key,
        })
    }

    fn fit_quad(width: f32, max_height: f32, aspect: f32) -> (f32, f32) {
        let aspect = aspect.max(0.1);
        let mut quad_w = width;
        let mut quad_h = quad_w / aspect;
        if quad_h > max_height {
            quad_h = max_height;
            quad_w = quad_h * aspect;
        }
        (quad_w, quad_h)
    }

    /// Horizontal floor / tabletop plaque lying on the XZ plane.
    fn push_quad(
        vertices: &mut Vec<L1LabelVertex>,
        center_x: f32,
        center_z: f32,
        y: f32,
        width: f32,
        max_height: f32,
        uv: [f32; 4],
        aspect: f32,
    ) {
        let (quad_w, quad_h) = Self::fit_quad(width, max_height, aspect);
        let half_w = quad_w * 0.5;
        let half_h = quad_h * 0.5;
        let x0 = center_x - half_w;
        let x1 = center_x + half_w;
        // North (top of screen) is -Z; text reads left-to-right along +X.
        let z0 = center_z - half_h;
        let z1 = center_z + half_h;
        let tl = L1LabelVertex { position: [x0, y, z0], uv: [uv[0], uv[1]] };
        let tr = L1LabelVertex { position: [x1, y, z0], uv: [uv[2], uv[1]] };
        let br = L1LabelVertex { position: [x1, y, z1], uv: [uv[2], uv[3]] };
        let bl = L1LabelVertex { position: [x0, y, z1], uv: [uv[0], uv[3]] };
        vertices.extend_from_slice(&[tl, tr, br, tl, br, bl]);
    }

    /// Upright shelf-head plaque tilted back so its face is perpendicular to
    /// the fixed L1 overview camera (elevated `DEFAULT_PITCH_DEGREES`), keeping
    /// the glyphs un-foreshortened and readable from the default fit.
    fn push_vertical_plaque(
        vertices: &mut Vec<L1LabelVertex>,
        center_x: f32,
        center_z: f32,
        base_y: f32,
        width: f32,
        max_height: f32,
        uv: [f32; 4],
        aspect: f32,
    ) {
        let (quad_w, quad_h) = Self::fit_quad(width, max_height, aspect);
        let half_w = quad_w * 0.5;
        let x0 = center_x - half_w;
        let x1 = center_x + half_w;
        let pitch = DEFAULT_PITCH_DEGREES.to_radians();
        let up_slope = Vec3::new(0.0, pitch.cos(), -pitch.sin());
        let bottom = Vec3::new(center_x, base_y, center_z);
        let top = bottom + up_slope * quad_h;
        let bl = L1LabelVertex {
            position: [x0, bottom.y, bottom.z],
            uv: [uv[0], uv[3]],
        };
        let br = L1LabelVertex {
            position: [x1, bottom.y, bottom.z],
            uv: [uv[2], uv[3]],
        };
        let tr = L1LabelVertex {
            position: [x1, top.y, top.z],
            uv: [uv[2], uv[1]],
        };
        let tl = L1LabelVertex {
            position: [x0, top.y, top.z],
            uv: [uv[0], uv[1]],
        };
        vertices.extend_from_slice(&[tl, tr, br, tl, br, bl]);
    }

    /// Builds two triangles per shelf plaque plus the landmark, legend and
    /// compass labels placed on the library floor and furniture.
    pub fn build_quad_vertices(&self, topology: &LibraryTopology) -> Vec<L1LabelVertex> {
        let mut vertices = Vec::with_capacity(topology.shelf_groups.len() * 6 + 72);
        for group in &topology.shelf_groups {
            let Some(uv) = self.uv_by_shelf.get(&group.id) else {
                continue;
            };
            let aspect = self
                .aspect_by_shelf
                .get(&group.id)
                .copied()
                .unwrap_or(4.0)
                .max(0.1);
            let aabb = &group.aabb;
            let center = aabb.center();
            let top_y = aabb.max.y + QUAD_LIFT;
            // Place the plaque on the shelf arc midpoint, slightly towards
            // the outer rim so it reads as a shelf label plate.
            let mid_x = group.arc_rx * group.arc_angle.cos();
            let mid_z = group.arc_rz * group.arc_angle.sin();
            let outward = if mid_x.abs() + mid_z.abs() > 0.01 {
                let scale = 0.10;
                (
                    (mid_x / group.arc_rx.max(0.1)) * scale,
                    (mid_z / group.arc_rz.max(0.1)) * scale,
                )
            } else {
                (0.0, 0.0)
            };
            let label_cx = if group.arc_rx.is_finite() && group.arc_half_span.is_finite() {
                mid_x + outward.0
            } else {
                center.x
            };
            let label_cz = if group.arc_rz.is_finite() && group.arc_half_span.is_finite() {
                mid_z + outward.1
            } else {
                center.z
            };
            // Stand the plaque upright on the shelf head, tilted to face the
            // overview camera, and large enough to read at the default fit.
            Self::push_vertical_plaque(
                &mut vertices,
                label_cx,
                label_cz,
                top_y + PLAQUE_STANDOFF,
                PLAQUE_MAX_WIDTH,
                PLAQUE_MAX_HEIGHT,
                *uv,
                aspect,
            );
        }

        let extras: [(&'static str, f32, f32, f32, f32, f32); 12] = [
            ("ring", 0.0, 0.0, 0.17, 4.4, 1.6),
            ("entrance", 0.0, 22.0, 0.15, 2.3, 0.95),
            ("service_desk", 0.0, 18.16, 1.35, 2.8, 0.66),
            ("reading_area", 24.0, -9.15, 0.15, 3.0, 1.0),
            ("legend_title", 25.0, 16.25, 0.37, 6.6, 1.05),
            ("legend_a", 25.75, 17.50, 0.37, 5.2, 0.72),
            ("legend_b", 25.75, 18.55, 0.37, 5.2, 0.72),
            ("legend_c", 25.75, 19.60, 0.37, 5.2, 0.72),
            ("legend_d", 25.75, 20.65, 0.37, 5.2, 0.72),
            ("legend_e", 25.75, 21.70, 0.37, 5.2, 0.72),
            ("legend_foot", 25.0, 22.25, 0.37, 5.0, 0.55),
            ("north", 27.0, -20.5, 0.18, 1.15, 0.95),
        ];
        for (key, cx, cz, y, width, max_h) in extras {
            let Some(uv) = self.uv_by_key.get(key) else {
                continue;
            };
            let aspect = self.aspect_by_key.get(key).copied().unwrap_or(4.0);
            Self::push_quad(&mut vertices, cx, cz, y, width, max_h, *uv, aspect);
        }
        vertices
    }
}

fn cached_glyph<'a>(
    font: &SpineFont,
    cache: &'a mut HashMap<(u32, u32), (fontdue::Metrics, Vec<u8>)>,
    ch: char,
    px: f32,
) -> &'a (fontdue::Metrics, Vec<u8>) {
    let key = (ch as u32, px.to_bits());
    cache
        .entry(key)
        .or_insert_with(|| font.rasterize_char(ch, px))
}

/// Renders one line of text into a tight RGBA coverage mask.
fn rasterize_label(
    font: &SpineFont,
    text: &str,
    px: f32,
    glyph_cache: &mut HashMap<(u32, u32), (fontdue::Metrics, Vec<u8>)>,
) -> Option<(u32, u32, Vec<u8>)> {
    if text.is_empty() {
        return None;
    }
    let mut advance = 0.0_f32;
    let mut ascent = 0_i32;
    let mut descent = 0_i32;
    for ch in text.chars() {
        let metrics = cached_glyph(font, glyph_cache, ch, px).0;
        advance += metrics.advance_width.max(0.0);
        ascent = ascent.max(metrics.height as i32 + metrics.ymin);
        descent = descent.min(metrics.ymin);
    }
    let line_height = (ascent - descent).max(1) as u32;
    let label_w = advance.ceil().max(1.0) as u32 + LABEL_PAD * 2;
    let label_h = line_height + LABEL_PAD * 2;
    let mut coverage = vec![0_u8; (label_w as usize) * (label_h as usize)];
    let baseline = LABEL_PAD as i32 + ascent;
    let mut pen_x = LABEL_PAD as i32;
    for ch in text.chars() {
        let (metrics, bitmap) = cached_glyph(font, glyph_cache, ch, px);
        let metrics = *metrics;
        let dst_x0 = pen_x + metrics.xmin;
        let dst_y0 = baseline - metrics.ymin - metrics.height as i32;
        for gy in 0..metrics.height {
            for gx in 0..metrics.width {
                let dx = dst_x0 + gx as i32;
                let dy = dst_y0 + gy as i32;
                if dx < 0 || dy < 0 || dx >= label_w as i32 || dy >= label_h as i32 {
                    continue;
                }
                let source = bitmap[(gy as usize) * (metrics.width as usize) + gx as usize];
                let index = (dy as usize) * (label_w as usize) + dx as usize;
                coverage[index] = coverage[index].max(source);
            }
        }
        pen_x += metrics.advance_width.round() as i32;
    }
    Some((label_w, label_h, coverage))
}

/// Kept for tests/tools that want the top center of a shelf group.
pub fn shelf_top_center(group: &ShelfGroup) -> Vec3 {
    let center = group.aabb.center();
    Vec3::new(center.x, group.aabb.max.y, center.z)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shelf_plaque_stands_upright_above_shelf_top() {
        let base_y = 2.29;
        let uv = [0.0, 0.0, 0.5, 0.125];
        let mut vertices = Vec::new();
        ShelfLabelAtlas::push_vertical_plaque(
            &mut vertices,
            1.0,
            -2.0,
            base_y,
            PLAQUE_MAX_WIDTH,
            PLAQUE_MAX_HEIGHT,
            uv,
            5.0,
        );
        assert_eq!(vertices.len(), 6);
        assert!(vertices.iter().all(|v| v.position.iter().all(|c| c.is_finite())));
        let min_y = vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::INFINITY, f32::min);
        let max_y = vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!((min_y - base_y).abs() < 1e-5, "plaque base = {min_y}");
        // Tall enough to remain legible at the overview fit (was ~0.7m).
        let bottom_z = vertices
            .iter()
            .filter(|v| (v.position[1] - base_y).abs() < 1e-5)
            .map(|v| v.position[2])
            .fold(f32::NEG_INFINITY, f32::max);
        let top_z = vertices
            .iter()
            .filter(|v| (v.position[1] - max_y).abs() < 1e-5)
            .map(|v| v.position[2])
            .fold(f32::INFINITY, f32::min);
        // Tilted back so its top edge leans north (-Z) towards the camera-up
        // axis of the fixed 58-degree overview camera.
        assert!(
            top_z < bottom_z - 0.5,
            "plaque must tilt back: top_z={top_z} bottom_z={bottom_z}"
        );
        let quad_height = (max_y - min_y).hypot(bottom_z - top_z);
        assert!(quad_height >= 1.5, "plaque height = {quad_height}");
        // Top texture row maps to the upper edge of the plaque.
        let top_uv = vertices
            .iter()
            .filter(|v| (v.position[1] - max_y).abs() < 1e-5)
            .map(|v| v.uv[1]);
        assert!(top_uv.fold(true, |ok, v| ok && v.abs() < 1e-5));
    }
}
