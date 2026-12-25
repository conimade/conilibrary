//! Category name label atlas and shelf-top quad geometry for the L1 overview.
//!
//! Each of the 21 category shelf blocks gets its category name baked into a
//! small RGBA atlas with the system CJK font and drawn as a flat textured quad
//! on the shelf top face (only the shelf side faces remain plain block colour).

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use vplib_scene::{LibraryTopology, ShelfGroup};

use crate::atlas::SpineFont;

pub const LABEL_ATLAS_WIDTH: u32 = 1024;
pub const LABEL_ATLAS_HEIGHT: u32 = 512;
const LABEL_FONT_PX: f32 = 46.0;
const LABEL_PAD: u32 = 8;
const LABEL_GAP: u32 = 6;
const QUAD_LIFT: f32 = 0.02;

/// Textured vertex used for shelf-top category labels.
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

/// CPU-side label atlas plus per-shelf UV rectangles.
pub struct ShelfLabelAtlas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    uv_by_shelf: HashMap<u64, [f32; 4]>,
    aspect_by_shelf: HashMap<u64, f32>,
}

impl ShelfLabelAtlas {
    /// Rasterizes every shelf group category name into the atlas.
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
        let mut cursor_x = LABEL_GAP;
        let mut cursor_y = LABEL_GAP;
        let mut row_height = 0_u32;

        for group in &topology.shelf_groups {
            let Some((label_w, label_h, coverage)) = rasterize_label(&font, group.name, LABEL_FONT_PX) else {
                continue;
            };
            if cursor_x + label_w + LABEL_GAP > width {
                cursor_x = LABEL_GAP;
                cursor_y += row_height + LABEL_GAP;
                row_height = 0;
            }
            if cursor_y + label_h + LABEL_GAP > height {
                log::warn!("L1 shelf label atlas full before shelf {}", group.id);
                break;
            }
            for gy in 0..label_h {
                for gx in 0..label_w {
                    let alpha = coverage[(gy as usize) * (label_w as usize) + gx as usize];
                    if alpha == 0 {
                        continue;
                    }
                    let px = cursor_x + gx;
                    let py = cursor_y + gy;
                    let idx = ((py as usize) * (width as usize) + px as usize) * 4;
                    pixels[idx] = 255;
                    pixels[idx + 1] = 255;
                    pixels[idx + 2] = 255;
                    pixels[idx + 3] = alpha;
                }
            }
            uv_by_shelf.insert(
                group.id,
                [
                    cursor_x as f32 / width as f32,
                    cursor_y as f32 / height as f32,
                    (cursor_x + label_w) as f32 / width as f32,
                    (cursor_y + label_h) as f32 / height as f32,
                ],
            );
            aspect_by_shelf.insert(group.id, label_w as f32 / label_h.max(1) as f32);
            cursor_x += label_w + LABEL_GAP;
            row_height = row_height.max(label_h);
        }

        if uv_by_shelf.is_empty() {
            return None;
        }
        Some(Self {
            width,
            height,
            pixels,
            uv_by_shelf,
            aspect_by_shelf,
        })
    }

    /// Builds two triangles per shelf, lying flat on the shelf top face.
    pub fn build_quad_vertices(&self, topology: &LibraryTopology) -> Vec<L1LabelVertex> {
        let mut vertices = Vec::with_capacity(topology.shelf_groups.len() * 6);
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
            let size = aabb.size();
            let center = aabb.center();
            let top_y = aabb.max.y + QUAD_LIFT;
            let mut quad_w = size.x * 0.90;
            let mut quad_h = quad_w / aspect;
            let max_h = size.z * 0.80;
            if quad_h > max_h {
                quad_h = max_h;
                quad_w = quad_h * aspect;
            }
            let half_w = quad_w * 0.5;
            let half_h = quad_h * 0.5;
            let x0 = center.x - half_w;
            let x1 = center.x + half_w;
            // North (top of screen) is -Z; text reads left-to-right along +X.
            let z0 = center.z - half_h;
            let z1 = center.z + half_h;
            let tl = L1LabelVertex { position: [x0, top_y, z0], uv: [uv[0], uv[1]] };
            let tr = L1LabelVertex { position: [x1, top_y, z0], uv: [uv[2], uv[1]] };
            let br = L1LabelVertex { position: [x1, top_y, z1], uv: [uv[2], uv[3]] };
            let bl = L1LabelVertex { position: [x0, top_y, z1], uv: [uv[0], uv[3]] };
            vertices.extend_from_slice(&[tl, tr, br, tl, br, bl]);
        }
        vertices
    }
}

/// Renders one line of text into a tight RGBA coverage mask.
fn rasterize_label(font: &SpineFont, text: &str, px: f32) -> Option<(u32, u32, Vec<u8>)> {
    if text.is_empty() {
        return None;
    }
    let mut advance = 0.0_f32;
    let mut ascent = 0_i32;
    let mut descent = 0_i32;
    for ch in text.chars() {
        let metrics = font.metrics(ch, px);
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
        let (metrics, bitmap) = font.rasterize_char(ch, px);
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
