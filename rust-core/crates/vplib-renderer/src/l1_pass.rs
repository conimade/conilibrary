//! L1 library overview low-poly render pass.
//!
//! Geometry is generated deterministically from `LibraryTopology` so the
//! rendered shelves, zones, ring, entrance, service desk and reading area are
//! always spatially identical to the AABB picking topology used for taps.

use std::mem::size_of;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use vplib_scene::{
    Aabb, HitTarget, L1Camera, LandmarkKind, LibraryTopology, PinnedRing, Ray, Zone,
    LANDMARK_PINNED_RING,
};

use crate::l1_labels::{L1LabelVertex, ShelfLabelAtlas};
use crate::material_cache::LibraryMaterials;
use crate::pbr::GpuPbrMaterials;

/// Bright gold used for the selected shelf/landmark outline.
pub const HIGHLIGHT_GOLD_SRGB: [u8; 3] = [255, 222, 89];
/// Maximum vertices reserved in the dynamic highlight buffer.
pub const HIGHLIGHT_MAX_VERTICES: usize = 2048;

const FLOOR_BASE_SRGB: [u8; 3] = [158, 106, 67];
const FLOOR_GRID_SRGB: [u8; 3] = [124, 79, 47];
const WALL_TOP_SRGB: [u8; 3] = [184, 135, 85];
const WALL_SIDE_SRGB: [u8; 3] = [103, 66, 40];

const RING_TOP_SRGB: [u8; 3] = [183, 132, 78];
const RING_OUTER_SIDE_SRGB: [u8; 3] = [112, 72, 44];
const RING_INNER_SIDE_SRGB: [u8; 3] = [96, 60, 38];
const RING_TRIM_SRGB: [u8; 3] = [235, 198, 127];
const RING_MEDALLION_SRGB: [u8; 3] = [211, 168, 105];
const RING_MEDALLION_CENTER_SRGB: [u8; 3] = [196, 150, 91];

const DESK_TOP_SRGB: [u8; 3] = [219, 174, 108];
const DESK_INSET_SRGB: [u8; 3] = [241, 209, 145];
const DESK_SIDE_SRGB: [u8; 3] = [113, 73, 45];

const ENTRANCE_MAT_SRGB: [u8; 3] = [170, 124, 77];
const ENTRANCE_PILLAR_TOP_SRGB: [u8; 3] = [176, 128, 79];
const ENTRANCE_PILLAR_SIDE_SRGB: [u8; 3] = [91, 58, 35];

const READING_RUG_SRGB: [u8; 3] = [84, 116, 103];
const READING_RUG_INNER_SRGB: [u8; 3] = [100, 132, 116];
const TABLE_TOP_SRGB: [u8; 3] = [201, 158, 102];
const TABLE_SIDE_SRGB: [u8; 3] = [122, 81, 50];

const FLOOR_GRID_SPACING: f32 = 4.0;
const FLOOR_GRID_THICKNESS: f32 = 0.07;
const WALL_THICKNESS: f32 = 0.32;
const WALL_HEIGHT: f32 = 0.55;

/// Flat-coloured vertex rendered by the L1 overview pipeline.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct L1Vertex {
    pub position: [f32; 3],
    pub color: [f32; 4],
}

impl L1Vertex {
    fn new(position: Vec3, color: [f32; 4]) -> Self {
        Self {
            position: position.to_array(),
            color,
        }
    }

    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: [wgpu::VertexAttribute; 2] =
            wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4];
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &ATTRIBUTES,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct L1Uniforms {
    view_proj: [[f32; 4]; 4],
    /// Near-plane point on the camera ray (`[x, y, z, 1]`) used to orient
    /// two-sided flat faces for lighting.
    view_origin: [f32; 4],
    /// `[target_is_srgb, 0, 0, 0]` so the PBR shader can encode for linear
    /// swapchains without changing the CPU-side colour contract.
    params: [f32; 4],
}

fn srgb_to_linear_channel(channel: u8) -> f32 {
    let value = f32::from(channel) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn encode_srgb(rgb: [u8; 3], target_is_srgb: bool) -> [f32; 4] {
    if target_is_srgb {
        [
            srgb_to_linear_channel(rgb[0]),
            srgb_to_linear_channel(rgb[1]),
            srgb_to_linear_channel(rgb[2]),
            1.0,
        ]
    } else {
        [
            f32::from(rgb[0]) / 255.0,
            f32::from(rgb[1]) / 255.0,
            f32::from(rgb[2]) / 255.0,
            1.0,
        ]
    }
}

fn shade_rgb(rgb: [u8; 3], factor: f32) -> [u8; 3] {
    let convert = |channel: u8| {
        (f32::from(channel) * factor)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [convert(rgb[0]), convert(rgb[1]), convert(rgb[2])]
}

fn hex_to_rgb(hex: &str) -> [u8; 3] {
    let hex = hex.trim_start_matches('#');
    let parse = |range: std::ops::Range<usize>| {
        u8::from_str_radix(&hex[range], 16).expect("zone colour must be valid hex")
    };
    [parse(0..2), parse(2..4), parse(4..6)]
}

pub fn zone_top_srgb(zone: Zone) -> [u8; 3] {
    hex_to_rgb(zone.color_hex())
}

fn push_triangle(vertices: &mut Vec<L1Vertex>, a: Vec3, b: Vec3, c: Vec3, color: [f32; 4]) {
    vertices.push(L1Vertex::new(a, color));
    vertices.push(L1Vertex::new(b, color));
    vertices.push(L1Vertex::new(c, color));
}

fn push_quad(
    vertices: &mut Vec<L1Vertex>,
    a: Vec3,
    b: Vec3,
    c: Vec3,
    d: Vec3,
    color: [f32; 4],
) {
    push_triangle(vertices, a, b, c, color);
    push_triangle(vertices, a, c, d, color);
}

fn push_flat_rect(
    vertices: &mut Vec<L1Vertex>,
    min_x: f32,
    max_x: f32,
    min_z: f32,
    max_z: f32,
    y: f32,
    color: [f32; 4],
) {
    push_quad(
        vertices,
        Vec3::new(min_x, y, min_z),
        Vec3::new(max_x, y, min_z),
        Vec3::new(max_x, y, max_z),
        Vec3::new(min_x, y, max_z),
        color,
    );
}

fn push_box(
    vertices: &mut Vec<L1Vertex>,
    aabb: Aabb,
    top_srgb: [u8; 3],
    side_srgb: [u8; 3],
    target_is_srgb: bool,
) {
    let min = aabb.min;
    let max = aabb.max;
    let top = encode_srgb(top_srgb, target_is_srgb);
    let south = encode_srgb(side_srgb, target_is_srgb);
    let north = encode_srgb(shade_rgb(side_srgb, 0.88), target_is_srgb);
    let east = encode_srgb(shade_rgb(side_srgb, 0.76), target_is_srgb);
    let west = encode_srgb(shade_rgb(side_srgb, 0.94), target_is_srgb);

    // Top face.
    push_quad(
        vertices,
        Vec3::new(min.x, max.y, min.z),
        Vec3::new(max.x, max.y, min.z),
        Vec3::new(max.x, max.y, max.z),
        Vec3::new(min.x, max.y, max.z),
        top,
    );
    // South (+Z) face.
    push_quad(
        vertices,
        Vec3::new(min.x, min.y, max.z),
        Vec3::new(max.x, min.y, max.z),
        Vec3::new(max.x, max.y, max.z),
        Vec3::new(min.x, max.y, max.z),
        south,
    );
    // North (-Z) face.
    push_quad(
        vertices,
        Vec3::new(max.x, min.y, min.z),
        Vec3::new(min.x, min.y, min.z),
        Vec3::new(min.x, max.y, min.z),
        Vec3::new(max.x, max.y, min.z),
        north,
    );
    // East (+X) face.
    push_quad(
        vertices,
        Vec3::new(max.x, min.y, max.z),
        Vec3::new(max.x, min.y, min.z),
        Vec3::new(max.x, max.y, min.z),
        Vec3::new(max.x, max.y, max.z),
        east,
    );
    // West (-X) face.
    push_quad(
        vertices,
        Vec3::new(min.x, min.y, min.z),
        Vec3::new(min.x, min.y, max.z),
        Vec3::new(min.x, max.y, max.z),
        Vec3::new(min.x, max.y, min.z),
        west,
    );
}
fn push_cylinder_side(
    vertices: &mut Vec<L1Vertex>,
    center_x: f32,
    center_z: f32,
    radius: f32,
    y0: f32,
    y1: f32,
    segments: u32,
    color: [f32; 4],
) {
    let segments = segments.max(3);
    for i in 0..segments {
        let a0 = std::f32::consts::TAU * i as f32 / segments as f32;
        let a1 = std::f32::consts::TAU * (i + 1) as f32 / segments as f32;
        let p0 = Vec3::new(center_x + radius * a0.cos(), y0, center_z + radius * a0.sin());
        let p1 = Vec3::new(center_x + radius * a1.cos(), y0, center_z + radius * a1.sin());
        let q0 = Vec3::new(p0.x, y1, p0.z);
        let q1 = Vec3::new(p1.x, y1, p1.z);
        push_quad(vertices, p0, p1, q1, q0, color);
    }
}

fn push_annulus_top(
    vertices: &mut Vec<L1Vertex>,
    center_x: f32,
    center_z: f32,
    inner_radius: f32,
    outer_radius: f32,
    y: f32,
    segments: u32,
    color: [f32; 4],
) {
    let segments = segments.max(3);
    for i in 0..segments {
        let a0 = std::f32::consts::TAU * i as f32 / segments as f32;
        let a1 = std::f32::consts::TAU * (i + 1) as f32 / segments as f32;
        let inner0 = Vec3::new(
            center_x + inner_radius * a0.cos(),
            y,
            center_z + inner_radius * a0.sin(),
        );
        let inner1 = Vec3::new(
            center_x + inner_radius * a1.cos(),
            y,
            center_z + inner_radius * a1.sin(),
        );
        let outer0 = Vec3::new(
            center_x + outer_radius * a0.cos(),
            y,
            center_z + outer_radius * a0.sin(),
        );
        let outer1 = Vec3::new(
            center_x + outer_radius * a1.cos(),
            y,
            center_z + outer_radius * a1.sin(),
        );
        push_quad(vertices, inner0, outer0, outer1, inner1, color);
    }
}

fn push_disk_top(
    vertices: &mut Vec<L1Vertex>,
    center_x: f32,
    center_z: f32,
    radius: f32,
    y: f32,
    segments: u32,
    color: [f32; 4],
) {
    let segments = segments.max(3);
    let center = Vec3::new(center_x, y, center_z);
    for i in 0..segments {
        let a0 = std::f32::consts::TAU * i as f32 / segments as f32;
        let a1 = std::f32::consts::TAU * (i + 1) as f32 / segments as f32;
        let p0 = Vec3::new(center_x + radius * a0.cos(), y, center_z + radius * a0.sin());
        let p1 = Vec3::new(center_x + radius * a1.cos(), y, center_z + radius * a1.sin());
        push_triangle(vertices, center, p0, p1, color);
    }
}

fn push_floor(vertices: &mut Vec<L1Vertex>, bounds: Aabb, target_is_srgb: bool) {
    let grid_color = encode_srgb(FLOOR_GRID_SRGB, target_is_srgb);
    let base_color = encode_srgb(FLOOR_BASE_SRGB, target_is_srgb);
    push_flat_rect(
        vertices,
        bounds.min.x,
        bounds.max.x,
        bounds.min.z,
        bounds.max.z,
        0.0,
        base_color,
    );

    let columns = ((bounds.size().x / FLOOR_GRID_SPACING).round() as i32).max(1);
    for i in 0..=columns {
        let t = i as f32 / columns as f32;
        let x = bounds.min.x + bounds.size().x * t;
        push_flat_rect(
            vertices,
            x - FLOOR_GRID_THICKNESS * 0.5,
            x + FLOOR_GRID_THICKNESS * 0.5,
            bounds.min.z,
            bounds.max.z,
            0.02,
            grid_color,
        );
    }
    let rows = ((bounds.size().z / FLOOR_GRID_SPACING).round() as i32).max(1);
    for i in 0..=rows {
        let t = i as f32 / rows as f32;
        let z = bounds.min.z + bounds.size().z * t;
        push_flat_rect(
            vertices,
            bounds.min.x,
            bounds.max.x,
            z - FLOOR_GRID_THICKNESS * 0.5,
            z + FLOOR_GRID_THICKNESS * 0.5,
            0.02,
            grid_color,
        );
    }
}

fn push_hall_walls(vertices: &mut Vec<L1Vertex>, bounds: Aabb, target_is_srgb: bool) {
    let t = WALL_THICKNESS;
    let walls = [
        Aabb::new(
            Vec3::new(bounds.min.x, 0.0, bounds.min.z),
            Vec3::new(bounds.max.x, WALL_HEIGHT, bounds.min.z + t),
        ),
        Aabb::new(
            Vec3::new(bounds.min.x, 0.0, bounds.max.z - t),
            Vec3::new(bounds.max.x, WALL_HEIGHT, bounds.max.z),
        ),
        Aabb::new(
            Vec3::new(bounds.min.x, 0.0, bounds.min.z + t),
            Vec3::new(bounds.min.x + t, WALL_HEIGHT, bounds.max.z - t),
        ),
        Aabb::new(
            Vec3::new(bounds.max.x - t, 0.0, bounds.min.z + t),
            Vec3::new(bounds.max.x, WALL_HEIGHT, bounds.max.z - t),
        ),
    ];
    for wall in walls {
        push_box(vertices, wall, WALL_TOP_SRGB, WALL_SIDE_SRGB, target_is_srgb);
    }
}

fn push_shelves(
    vertices: &mut Vec<L1Vertex>,
    topology: &LibraryTopology,
    target_is_srgb: bool,
) {
    for group in &topology.shelf_groups {
        let top = zone_top_srgb(group.zone);
        let side = shade_rgb(top, 0.56);
        push_box(vertices, group.aabb, top, side, target_is_srgb);
    }
}

fn push_pinned_ring(
    vertices: &mut Vec<L1Vertex>,
    ring: &PinnedRing,
    target_is_srgb: bool,
) {
    let cx = ring.center.x;
    let cz = ring.center.z;
    let outer_side = encode_srgb(RING_OUTER_SIDE_SRGB, target_is_srgb);
    let inner_side = encode_srgb(RING_INNER_SIDE_SRGB, target_is_srgb);
    let top = encode_srgb(RING_TOP_SRGB, target_is_srgb);
    let trim = encode_srgb(RING_TRIM_SRGB, target_is_srgb);
    let medallion = encode_srgb(RING_MEDALLION_SRGB, target_is_srgb);
    let medallion_center = encode_srgb(RING_MEDALLION_CENTER_SRGB, target_is_srgb);

    push_cylinder_side(vertices, cx, cz, ring.outer_radius, 0.0, ring.height, 64, outer_side);
    push_cylinder_side(vertices, cx, cz, ring.inner_radius, 0.0, ring.height, 64, inner_side);
    push_annulus_top(
        vertices,
        cx,
        cz,
        ring.inner_radius,
        ring.outer_radius,
        ring.height,
        64,
        top,
    );
    push_annulus_top(
        vertices,
        cx,
        cz,
        (ring.outer_radius - 0.18).max(ring.inner_radius),
        ring.outer_radius,
        ring.height + 0.02,
        64,
        trim,
    );
    push_annulus_top(
        vertices,
        cx,
        cz,
        ring.inner_radius,
        ring.inner_radius + 0.14,
        ring.height + 0.02,
        64,
        trim,
    );
    push_disk_top(
        vertices,
        cx,
        cz,
        (ring.inner_radius - 0.08).max(0.1),
        0.05,
        64,
        medallion,
    );
    push_disk_top(vertices, cx, cz, 1.35, 0.07, 48, medallion_center);
}

fn push_service_desk(vertices: &mut Vec<L1Vertex>, aabb: Aabb, target_is_srgb: bool) {
    push_box(vertices, aabb, DESK_TOP_SRGB, DESK_SIDE_SRGB, target_is_srgb);
    let size = aabb.size();
    let center = aabb.center();
    let inset_top = encode_srgb(DESK_INSET_SRGB, target_is_srgb);
    push_flat_rect(
        vertices,
        center.x - size.x * 0.30,
        center.x + size.x * 0.30,
        center.z - size.z * 0.26,
        center.z + size.z * 0.26,
        aabb.max.y + 0.025,
        inset_top,
    );
}

fn push_entrance(vertices: &mut Vec<L1Vertex>, aabb: Aabb, target_is_srgb: bool) {
    let mat = encode_srgb(ENTRANCE_MAT_SRGB, target_is_srgb);
    push_flat_rect(
        vertices,
        aabb.min.x + 0.9,
        aabb.max.x - 0.9,
        aabb.min.z + 0.35,
        aabb.max.z - 0.25,
        0.06,
        mat,
    );
    let pillar_width = 0.95;
    let left = Aabb::new(
        Vec3::new(aabb.min.x, 0.0, aabb.min.z),
        Vec3::new(aabb.min.x + pillar_width, aabb.max.y, aabb.max.z),
    );
    let right = Aabb::new(
        Vec3::new(aabb.max.x - pillar_width, 0.0, aabb.min.z),
        Vec3::new(aabb.max.x, aabb.max.y, aabb.max.z),
    );
    push_box(vertices, left, ENTRANCE_PILLAR_TOP_SRGB, ENTRANCE_PILLAR_SIDE_SRGB, target_is_srgb);
    push_box(vertices, right, ENTRANCE_PILLAR_TOP_SRGB, ENTRANCE_PILLAR_SIDE_SRGB, target_is_srgb);
}

fn push_reading_area(vertices: &mut Vec<L1Vertex>, aabb: Aabb, target_is_srgb: bool) {
    let outer_rug = encode_srgb(READING_RUG_SRGB, target_is_srgb);
    let inner_rug = encode_srgb(READING_RUG_INNER_SRGB, target_is_srgb);
    let inset = 0.45;
    push_flat_rect(
        vertices,
        aabb.min.x + inset,
        aabb.max.x - inset,
        aabb.min.z + inset,
        aabb.max.z - inset,
        0.04,
        outer_rug,
    );
    let inner = 0.85;
    push_flat_rect(
        vertices,
        aabb.min.x + inner,
        aabb.max.x - inner,
        aabb.min.z + inner,
        aabb.max.z - inner,
        0.06,
        inner_rug,
    );

    let table_positions = [
        (aabb.min.x + 3.6, aabb.min.z + 4.8),
        (aabb.min.x + 8.8, aabb.min.z + 4.8),
        (aabb.min.x + 3.6, aabb.min.z + 15.2),
        (aabb.min.x + 8.8, aabb.min.z + 15.2),
    ];
    for (cx, cz) in table_positions {
        let table = Aabb::from_floor_center(cx, cz, 3.4, 0.78, 1.35);
        push_box(vertices, table, TABLE_TOP_SRGB, TABLE_SIDE_SRGB, target_is_srgb);
    }
}

/// Builds the complete L1 overview vertex buffer from the canonical topology.
pub fn build_l1_geometry(topology: &LibraryTopology, target_is_srgb: bool) -> Vec<L1Vertex> {
    crate::l1_art::build_l1_art(topology, target_is_srgb)
}

/// Builds only the floor slice of the L1 overview geometry (streaming stage 1).
pub fn build_l1_floor_geometry(topology: &LibraryTopology, target_is_srgb: bool) -> Vec<L1Vertex> {
    crate::l1_art::build_l1_floor_art(topology, target_is_srgb)
}

/// Builds walls, shelves, landmarks and furniture (streaming stage 2).
pub fn build_l1_shelves_geometry(
    topology: &LibraryTopology,
    target_is_srgb: bool,
) -> Vec<L1Vertex> {
    crate::l1_art::build_l1_shelves_art(topology, target_is_srgb)
}

fn push_aabb_outline(
    vertices: &mut Vec<L1Vertex>,
    aabb: Aabb,
    color: [f32; 4],
) {
    let min = aabb.min;
    let max = aabb.max;
    let thickness = 0.32;
    let half = thickness * 0.5;
    let y = max.y + 0.08;
    // North and south bars.
    push_flat_rect(
        vertices,
        min.x - half,
        max.x + half,
        min.z - half,
        min.z + half,
        y,
        color,
    );
    push_flat_rect(
        vertices,
        min.x - half,
        max.x + half,
        max.z - half,
        max.z + half,
        y,
        color,
    );
    // West and east bars.
    push_flat_rect(
        vertices,
        min.x - half,
        min.x + half,
        min.z - half,
        max.z + half,
        y,
        color,
    );
    push_flat_rect(
        vertices,
        max.x - half,
        max.x + half,
        min.z - half,
        max.z + half,
        y,
        color,
    );
}

fn push_ring_outline(
    vertices: &mut Vec<L1Vertex>,
    ring: &PinnedRing,
    color: [f32; 4],
) {
    push_annulus_top(
        vertices,
        ring.center.x,
        ring.center.z,
        (ring.outer_radius - 0.06).max(ring.inner_radius),
        ring.outer_radius + 0.34,
        ring.height + 0.08,
        96,
        color,
    );
}

/// Builds the dynamic gold selection outline for the tapped shelf/landmark.
pub fn build_highlight_geometry(
    topology: &LibraryTopology,
    target: Option<HitTarget>,
    target_is_srgb: bool,
) -> Vec<L1Vertex> {
    let Some(target) = target else {
        return Vec::new();
    };
    let color = encode_srgb(HIGHLIGHT_GOLD_SRGB, target_is_srgb);
    let mut vertices = Vec::new();
    match target {
        HitTarget::Shelf(id) => {
            if let Some(group) = topology.shelf_group(id) {
                push_aabb_outline(&mut vertices, group.aabb, color);
            }
        }
        HitTarget::Landmark(id) => {
            if id == LANDMARK_PINNED_RING {
                push_ring_outline(&mut vertices, &topology.pinned_ring, color);
            } else if let Some(landmark) = topology.landmark(id) {
                push_aabb_outline(&mut vertices, landmark.aabb, color);
            }
        }
    }
    vertices
}

/// Projects a world-space point into the pixel-space L1 viewport.
pub fn world_point_to_screen(
    camera: &L1Camera,
    viewport_width: f32,
    viewport_height: f32,
    world_point: Vec3,
) -> Option<glam::Vec2> {
    if !viewport_width.is_finite()
        || !viewport_height.is_finite()
        || viewport_width <= 0.0
        || viewport_height <= 0.0
    {
        return None;
    }
    let ndc = camera
        .view_projection(viewport_width / viewport_height)
        .project_point3(world_point);
    if !ndc.is_finite() {
        return None;
    }
    Some(glam::Vec2::new(
        (ndc.x * 0.5 + 0.5) * viewport_width,
        (0.5 - ndc.y * 0.5) * viewport_height,
    ))
}

/// Unprojects a viewport pixel coordinate into a normalized world ray for L1
/// picking. Uses the same camera view-projection as the rendered frame.
pub fn screen_point_to_ray(
    camera: &L1Camera,
    viewport_width: f32,
    viewport_height: f32,
    screen_x: f32,
    screen_y: f32,
) -> Option<Ray> {
    if !viewport_width.is_finite()
        || !viewport_height.is_finite()
        || !screen_x.is_finite()
        || !screen_y.is_finite()
        || viewport_width <= 0.0
        || viewport_height <= 0.0
    {
        return None;
    }
    let view_proj = camera.view_projection(viewport_width / viewport_height);
    let inverse = view_proj.inverse();
    if !inverse
        .to_cols_array()
        .iter()
        .all(|value| value.is_finite())
    {
        return None;
    }
    let ndc_x = (screen_x / viewport_width) * 2.0 - 1.0;
    let ndc_y = 1.0 - (screen_y / viewport_height) * 2.0;
    let near = inverse.project_point3(Vec3::new(ndc_x, ndc_y, 0.0));
    let far = inverse.project_point3(Vec3::new(ndc_x, ndc_y, 1.0));
    let direction = far - near;
    if !near.is_finite()
        || !direction.is_finite()
        || direction.length_squared() <= 1.0e-12
    {
        return None;
    }
    Some(Ray::new(near, direction.normalize()))
}

/// CPU-side payload produced by the background label rasterizer.
struct L1LabelsPayload {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    vertices: Vec<L1LabelVertex>,
}

/// Progressive streaming stages produced off the render thread.
enum L1StreamMessage {
    /// Stage 2: walls, shelves, landmarks and furniture.
    Shelves(Vec<L1Vertex>),
    /// Stage 3: baked category-label atlas and its world-space quads.
    Labels(L1LabelsPayload),
}

/// GPU resources for the L1 overview pass (static geometry + gold highlight).
pub struct L1Pass {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniform_buffer: wgpu::Buffer,
    /// Stage 1: wooden floor drawn on the very first frame.
    floor_buffer: wgpu::Buffer,
    floor_vertex_count: u32,
    /// Stage 2: shelves/furniture, uploaded after the first frame presents.
    shelves_buffer: Option<wgpu::Buffer>,
    shelves_vertex_count: u32,
    highlight_buffer: wgpu::Buffer,
    highlight_vertex_count: u32,
    label_pipeline: Option<wgpu::RenderPipeline>,
    label_bind_group: Option<wgpu::BindGroup>,
    label_vertex_buffer: Option<wgpu::Buffer>,
    label_vertex_count: u32,
    /// Background streaming worker delivery channel (shelves, then labels).
    stream_loader: Option<Receiver<L1StreamMessage>>,
    highlighted: Option<HitTarget>,
    target_is_srgb: bool,
    target_format: wgpu::TextureFormat,
    sample_count: u32,
    pbr: GpuPbrMaterials,
}

impl L1Pass {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_format: wgpu::TextureFormat,
        topology: &LibraryTopology,
    ) -> Self {
        Self::new_with_samples(device, queue, target_format, topology, 1)
    }

    /// Builds the L1 overview pipeline against attachments that use
    /// `sample_count` samples. `1` disables MSAA; `2`/`4` match the quality
    /// tiers. Unsupported counts fall back to single-sampling.
    pub fn new_with_samples(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_format: wgpu::TextureFormat,
        topology: &LibraryTopology,
        sample_count: u32,
    ) -> Self {
        use wgpu::util::DeviceExt;

        let sample_count = match sample_count {
            2 | 4 => sample_count,
            _ => 1,
        };
        let target_is_srgb = target_format.is_srgb();
        // Stage 1 only: the floor geometry is tiny and lets the first frame
        // present immediately. Shelves and labels stream in on later frames.
        let floor_vertices = build_l1_floor_geometry(topology, target_is_srgb);
        assert!(
            !floor_vertices.is_empty() && floor_vertices.len() % 3 == 0,
            "L1 geometry must contain complete triangles"
        );
        let floor_vertex_count = floor_vertices.len() as u32;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("l1-overview-shader"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../shaders/l1_overview.wgsl").into(),
            ),
        });

        let bind_group_layout = device.create_bind_group_layout(
            &wgpu::BindGroupLayoutDescriptor {
                label: Some("l1-overview-bind-group-layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            },
        );
        let pbr = GpuPbrMaterials::default_fallback(device, queue);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("l1-overview-pipeline-layout"),
            bind_group_layouts: &[&bind_group_layout, pbr.layout()],
            push_constant_ranges: &[],
        });

        let vertex_layouts = [L1Vertex::layout()];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("l1-overview-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &vertex_layouts,
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: sample_count,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview: None,
            cache: None,
        });

        let floor_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("l1-floor-vertices"),
            contents: bytemuck::cast_slice(&floor_vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let uniform_buffer = device.create_buffer(
            &wgpu::BufferDescriptor {
                label: Some("l1-overview-uniforms"),
                size: size_of::<L1Uniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            },
        );
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("l1-overview-bind-group"),
            layout: &bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });
        let highlight_buffer = device.create_buffer(
            &wgpu::BufferDescriptor {
                label: Some("l1-highlight-vertices"),
                size: (HIGHLIGHT_MAX_VERTICES * size_of::<L1Vertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            },
        );

        // Progressive loading: the floor is ready synchronously, while
        // shelves and category labels are generated on a background worker
        // and uploaded as they become available on later frames.
        let (tx, rx) = mpsc::channel();
        let worker_topology = topology.clone();
        let spawn_result = std::thread::Builder::new()
            .name("l1-stream-loader".to_string())
            .spawn(move || {
                let shelves =
                    build_l1_shelves_geometry(&worker_topology, target_is_srgb);
                if tx.send(L1StreamMessage::Shelves(shelves)).is_err() {
                    return;
                }
                if let Some(atlas) = ShelfLabelAtlas::build(&worker_topology) {
                    let vertices = atlas.build_quad_vertices(&worker_topology);
                    let payload = L1LabelsPayload {
                        width: atlas.width,
                        height: atlas.height,
                        pixels: atlas.pixels,
                        vertices,
                    };
                    let _ = tx.send(L1StreamMessage::Labels(payload));
                }
            });
        let stream_loader = match spawn_result {
            Ok(_) => Some(rx),
            Err(err) => {
                log::warn!("L1 streaming worker failed to start: {err}");
                None
            }
        };

        log::info!(
            "L1 overview pass ready: floor_vertices={} highlight_capacity={} format={:?}",
            floor_vertex_count,
            HIGHLIGHT_MAX_VERTICES,
            target_format
        );

        Self {
            pipeline,
            bind_group,
            uniform_buffer,
            floor_buffer,
            floor_vertex_count,
            shelves_buffer: None,
            shelves_vertex_count: 0,
            highlight_buffer,
            highlight_vertex_count: 0,
            label_pipeline: None,
            label_bind_group: None,
            label_vertex_buffer: None,
            label_vertex_count: 0,
            stream_loader,
            highlighted: None,
            target_is_srgb,
            target_format,
            sample_count,
            pbr,
        }
    }

    /// Picks up any shelf geometry or label atlas delivered by the background
    /// streaming worker and uploads it to the GPU. Call once per frame before
    /// [`Self::render`]; this is non-blocking.
    pub fn poll_streaming(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let Some(rx) = self.stream_loader.take() else {
            return;
        };
        let mut disconnected = false;
        loop {
            match rx.try_recv() {
                Ok(L1StreamMessage::Shelves(vertices)) => {
                    if !vertices.is_empty() && vertices.len() % 3 == 0 {
                        use wgpu::util::DeviceExt;
                        let buffer =
                            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                label: Some("l1-shelves-vertices"),
                                contents: bytemuck::cast_slice(&vertices),
                                usage: wgpu::BufferUsages::VERTEX,
                            });
                        self.shelves_vertex_count = vertices.len() as u32;
                        self.shelves_buffer = Some(buffer);
                        log::info!(
                            "L1 streaming stage 2 ready: shelf_vertices={}",
                            self.shelves_vertex_count
                        );
                    }
                }
                Ok(L1StreamMessage::Labels(payload)) => {
                    self.apply_labels(device, queue, payload);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if !disconnected {
            self.stream_loader = Some(rx);
        }
    }

    fn apply_labels(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        payload: L1LabelsPayload,
    ) {
        use wgpu::util::DeviceExt;

        if payload.vertices.is_empty() {
            return;
        }
        let label_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("l1-label-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/l1_label.wgsl").into()),
        });
        let label_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("l1-label-bind-group-layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });
        let label_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("l1-label-pipeline-layout"),
                bind_group_layouts: &[&label_bind_group_layout],
                push_constant_ranges: &[],
            });
        let label_vertex_layouts = [L1LabelVertex::layout()];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("l1-label-pipeline"),
            layout: Some(&label_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &label_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &label_vertex_layouts,
            },
            fragment: Some(wgpu::FragmentState {
                module: &label_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: self.target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: self.sample_count,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview: None,
            cache: None,
        });
        let label_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("l1-label-atlas"),
            size: wgpu::Extent3d {
                width: payload.width,
                height: payload.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &label_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &payload.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(payload.width * 4),
                rows_per_image: Some(payload.height),
            },
            wgpu::Extent3d {
                width: payload.width,
                height: payload.height,
                depth_or_array_layers: 1,
            },
        );
        let label_view = label_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let label_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("l1-label-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("l1-label-bind-group"),
            layout: &label_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&label_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&label_sampler),
                },
            ],
        });
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("l1-label-vertices"),
            contents: bytemuck::cast_slice(&payload.vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        log::info!(
            "L1 streaming stage 3 ready: label_vertices={} atlas={}x{}",
            payload.vertices.len(),
            payload.width,
            payload.height
        );
        self.label_vertex_count = payload.vertices.len() as u32;
        self.label_pipeline = Some(pipeline);
        self.label_bind_group = Some(bind_group);
        self.label_vertex_buffer = Some(buffer);
    }

    /// Replaces the 1x1 fallback textures with the procedurally baked PBR
    /// shelf-wood and book-cover maps (T48/T49 hot swap).
    pub fn set_library_materials(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        materials: &LibraryMaterials,
    ) -> Result<(), crate::pbr::PbrMaterialError> {
        self.pbr.replace_with_library(device, queue, materials)
    }

    pub fn update_view_projection(&self, queue: &wgpu::Queue, view_proj: Mat4) {
        let inverse = view_proj.inverse();
        let origin = if inverse.is_finite() {
            inverse.project_point3(Vec3::ZERO)
        } else {
            Vec3::ZERO
        };
        let uniforms = L1Uniforms {
            view_proj: view_proj.to_cols_array_2d(),
            view_origin: [origin.x, origin.y, origin.z, 1.0],
            params: [if self.target_is_srgb { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
        };
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));
    }

    pub fn set_highlight(
        &mut self,
        queue: &wgpu::Queue,
        topology: &LibraryTopology,
        target: Option<HitTarget>,
    ) {
        if self.highlighted == target {
            return;
        }
        let vertices = build_highlight_geometry(topology, target, self.target_is_srgb);
        let max_vertices = HIGHLIGHT_MAX_VERTICES - (HIGHLIGHT_MAX_VERTICES % 3);
        let count = vertices.len().min(max_vertices);
        if vertices.len() > max_vertices {
            log::error!(
                "L1 highlight geometry truncated: {} > {}",
                vertices.len(),
                max_vertices
            );
        }
        if count > 0 {
            queue.write_buffer(
                &self.highlight_buffer,
                0,
                bytemuck::cast_slice(&vertices[..count]),
            );
        }
        self.highlight_vertex_count = count as u32;
        self.highlighted = target;
    }

    pub fn highlighted(&self) -> Option<HitTarget> {
        self.highlighted
    }

    pub fn static_vertex_count(&self) -> u32 {
        self.floor_vertex_count + self.shelves_vertex_count
    }

    pub fn highlight_vertex_count(&self) -> u32 {
        self.highlight_vertex_count
    }

    pub fn render(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_bind_group(1, self.pbr.bind_group(), &[]);
        pass.set_vertex_buffer(0, self.floor_buffer.slice(..));
        pass.draw(0..self.floor_vertex_count, 0..1);
        if let Some(shelves) = self.shelves_buffer.as_ref() {
            if self.shelves_vertex_count > 0 {
                pass.set_vertex_buffer(0, shelves.slice(..));
                pass.draw(0..self.shelves_vertex_count, 0..1);
            }
        }
        if let (Some(pipeline), Some(bind_group), Some(buffer)) = (
            self.label_pipeline.as_ref(),
            self.label_bind_group.as_ref(),
            self.label_vertex_buffer.as_ref(),
        ) {
            if self.label_vertex_count > 0 {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, bind_group, &[]);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..self.label_vertex_count, 0..1);
            }
        }
        if self.highlight_vertex_count > 0 {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_bind_group(1, self.pbr.bind_group(), &[]);
            pass.set_vertex_buffer(0, self.highlight_buffer.slice(..));
            pass.draw(0..self.highlight_vertex_count, 0..1);
        }
    }

    /// Number of shelf category label vertices (0 when labels are unavailable).
    pub fn label_vertex_count(&self) -> u32 {
        self.label_vertex_count
    }

    /// True once the background streaming worker has delivered all stages
    /// (shelves and, if available, category labels).
    pub fn streaming_complete(&self) -> bool {
        self.stream_loader.is_none()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use vplib_scene::{
        LANDMARK_ENTRANCE, LANDMARK_PINNED_RING, LANDMARK_READING_AREA,
        LANDMARK_SERVICE_DESK, SHELF_HEIGHT,
    };

    #[test]
    fn l1_geometry_is_dense_finite_and_complete_triangles() {
        let topology = LibraryTopology::generate_l1();
        let vertices = build_l1_geometry(&topology, true);
        assert!(vertices.len() > 3_000, "vertices = {}", vertices.len());
        assert_eq!(vertices.len() % 3, 0);
        let bounds = topology.bounds;
        for vertex in &vertices {
            for component in vertex.position {
                assert!(component.is_finite(), "non-finite position: {vertex:?}");
            }
            for component in vertex.color {
                assert!(component.is_finite(), "non-finite color: {vertex:?}");
            }
            assert_eq!(vertex.color[3], 1.0);
            assert!(vertex.position[0] >= bounds.min.x - 1.0);
            assert!(vertex.position[0] <= bounds.max.x + 1.0);
            assert!(vertex.position[2] >= bounds.min.z - 1.0);
            assert!(vertex.position[2] <= bounds.max.z + 1.0);
            assert!(vertex.position[1] >= -0.01);
            assert!(vertex.position[1] <= bounds.max.y + 0.5);
        }
        assert_ne!(build_l1_geometry(&topology, false), vertices);
    }

    #[test]
    fn streaming_floor_and_shelves_reassemble_full_geometry() {
        let topology = LibraryTopology::generate_l1();
        for srgb in [false, true] {
            let full = build_l1_geometry(&topology, srgb);
            let mut streamed = build_l1_floor_geometry(&topology, srgb);
            assert!(!streamed.is_empty());
            let shelves = build_l1_shelves_geometry(&topology, srgb);
            assert!(!shelves.is_empty());
            streamed.extend(shelves);
            assert_eq!(streamed, full);
        }
    }

    #[test]
    fn each_shelf_top_and_service_desk_uses_expected_palette() {
        let topology = LibraryTopology::generate_l1();
        let vertices = build_l1_geometry(&topology, false);

        for group in &topology.shelf_groups {
            let expected = encode_srgb(zone_top_srgb(group.zone), false);
            let min = group.aabb.min;
            let max = group.aabb.max;
            let found = vertices.iter().any(|vertex| {
                vertex.color == expected
                    && (vertex.position[1] - SHELF_HEIGHT).abs() < 1e-4
                    && vertex.position[0] >= min.x - 1e-4
                    && vertex.position[0] <= max.x + 1e-4
                    && vertex.position[2] >= min.z - 1e-4
                    && vertex.position[2] <= max.z + 1e-4
            });
            assert!(found, "shelf {} top is missing zone colour", group.id);
        }

        let desk = topology
            .landmark(LANDMARK_SERVICE_DESK)
            .expect("service desk landmark");
        let desk_top = encode_srgb(DESK_TOP_SRGB, false);
        let found_desk = vertices.iter().any(|vertex| {
            vertex.color == desk_top
                && (vertex.position[1] - desk.aabb.max.y).abs() < 1e-4
                && desk.aabb.contains_point(Vec3::from_array(vertex.position))
        });
        assert!(found_desk, "service desk top is missing");
    }

    #[test]
    fn highlight_geometry_outlines_shelves_landmarks_and_ring() {
        let topology = LibraryTopology::generate_l1();
        let gold = encode_srgb(HIGHLIGHT_GOLD_SRGB, false);
        assert!(build_highlight_geometry(&topology, None, false).is_empty());

        for group in &topology.shelf_groups {
            let highlight = build_highlight_geometry(
                &topology,
                Some(HitTarget::Shelf(group.id)),
                false,
            );
            assert_eq!(highlight.len(), 24);
            assert!(highlight.len() <= HIGHLIGHT_MAX_VERTICES);
            for vertex in &highlight {
                assert_eq!(vertex.color, gold);
                assert!(vertex.position[1] > group.aabb.max.y);
                assert!(vertex.position[0] >= group.aabb.min.x - 0.2);
                assert!(vertex.position[0] <= group.aabb.max.x + 0.2);
                assert!(vertex.position[2] >= group.aabb.min.z - 0.2);
                assert!(vertex.position[2] <= group.aabb.max.z + 0.2);
            }
        }

        for landmark_id in [
            LANDMARK_SERVICE_DESK,
            LANDMARK_ENTRANCE,
            LANDMARK_READING_AREA,
        ] {
            let landmark = topology.landmark(landmark_id).unwrap();
            let highlight = build_highlight_geometry(
                &topology,
                Some(HitTarget::Landmark(landmark_id)),
                false,
            );
            assert_eq!(highlight.len(), 24, "landmark {landmark_id}");
            assert!(highlight.iter().all(|vertex| vertex.color == gold));
            assert!(highlight
                .iter()
                .all(|vertex| vertex.position[1] > landmark.aabb.max.y));
        }

        let ring = &topology.pinned_ring;
        let ring_highlight = build_highlight_geometry(
            &topology,
            Some(HitTarget::Landmark(LANDMARK_PINNED_RING)),
            false,
        );
        assert_eq!(ring_highlight.len(), 96 * 6);
        assert!(ring_highlight.len() <= HIGHLIGHT_MAX_VERTICES);
        for vertex in &ring_highlight {
            assert_eq!(vertex.color, gold);
            assert!((vertex.position[1] - (ring.height + 0.08)).abs() < 1e-4);
            let dx = vertex.position[0] - ring.center.x;
            let dz = vertex.position[2] - ring.center.z;
            let radius = (dx * dx + dz * dz).sqrt();
            assert!(radius >= ring.outer_radius - 0.1);
            assert!(radius <= ring.outer_radius + 0.4);
        }
    }

    #[test]
    fn screen_tap_rays_pick_every_shelf_and_service_desk() {
        let topology = LibraryTopology::generate_l1();
        let viewports = [(1080.0_f32, 2203.0_f32), (2203.0_f32, 1080.0_f32)];

        for (width, height) in viewports {
            let mut camera = L1Camera::for_library();
            camera.fit_overview(&topology.bounds, width / height);

            let mut targets: Vec<(HitTarget, Vec3)> = topology
                .shelf_groups
                .iter()
                .map(|group| {
                    let mut point = group.aabb.center();
                    point.y = group.aabb.max.y;
                    (HitTarget::Shelf(group.id), point)
                })
                .collect();
            let desk = topology.landmark(LANDMARK_SERVICE_DESK).unwrap();
            let mut desk_point = desk.aabb.center();
            desk_point.y = desk.aabb.max.y;
            targets.push((HitTarget::Landmark(LANDMARK_SERVICE_DESK), desk_point));

            for (expected, point) in targets {
                let screen = world_point_to_screen(&camera, width, height, point)
                    .expect("world point must project");
                assert!(
                    screen.x >= 0.0
                        && screen.x <= width
                        && screen.y >= 0.0
                        && screen.y <= height,
                    "target {expected:?} projected off-screen: {screen:?}"
                );
                let ray = screen_point_to_ray(&camera, width, height, screen.x, screen.y)
                    .expect("screen point must unproject");
                let hit = topology
                    .raycast(&ray)
                    .unwrap_or_else(|| panic!("tap at {screen:?} missed {expected:?}"));
                assert_eq!(hit.target, expected);
                let hit_point = ray.at(hit.distance);
                assert!(
                    (hit_point - point).length() < 2.0e-2,
                    "hit point drift for {expected:?}: {hit_point:?} vs {point:?}"
                );
            }
        }
    }

    #[test]
    fn invalid_screen_ray_inputs_are_rejected() {
        let camera = L1Camera::for_library();
        assert!(screen_point_to_ray(&camera, 0.0, 100.0, 10.0, 10.0).is_none());
        assert!(screen_point_to_ray(&camera, 100.0, f32::NAN, 10.0, 10.0).is_none());
        assert!(world_point_to_screen(&camera, 0.0, 100.0, Vec3::ZERO).is_none());
    }
}



