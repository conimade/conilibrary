//! Procedural warm-wood radial library art for the L1 overview.
//!
//! All geometry here is purely visual: the tap/pick colliders remain the
//! canonical `LibraryTopology` shelf AABBs and landmark boxes. Shelves are
//! rendered as curved wooden bookcase arcs packed with colourful spines,
//! surrounded by plank flooring, a parquet medallion, furniture and a floor
//! legend board.

use glam::Vec3;
use vplib_scene::{
    Aabb, LandmarkKind, LibraryTopology, PinnedRing, Zone, SHELF_HEIGHT,
};

use crate::l1_pass::L1Vertex;

const FLOOR_SEAM_SRGB: [u8; 3] = [112, 70, 42];
const FLOOR_PLANK_SRGB: [[u8; 3]; 5] = [
    [190, 136, 84],
    [181, 127, 77],
    [199, 145, 92],
    [173, 119, 71],
    [186, 132, 81],
];
const FLOOR_INLAY_SRGB: [u8; 3] = [150, 100, 58];
const FLOOR_INLAY_LIGHT_SRGB: [u8; 3] = [218, 172, 112];
const FLOOR_MEDALLION_A_SRGB: [u8; 3] = [176, 122, 74];
const FLOOR_MEDALLION_B_SRGB: [u8; 3] = [160, 108, 64];
const SHADOW_SRGB: [u8; 3] = [108, 70, 43];

const WALL_TOP_SRGB: [u8; 3] = [196, 148, 96];
const WALL_SIDE_SRGB: [u8; 3] = [96, 60, 36];
const WALL_POST_TOP_SRGB: [u8; 3] = [222, 176, 116];

const SHELF_WOOD_TOP_SRGB: [u8; 3] = [150, 98, 56];
const SHELF_WOOD_SIDE_SRGB: [u8; 3] = [96, 60, 36];
const SHELF_WOOD_TRIM_SRGB: [u8; 3] = [224, 182, 122];
const SHELF_DECOR_TOP_SRGB: [u8; 3] = [138, 90, 52];

const RING_TOP_SRGB: [u8; 3] = [170, 118, 68];
const RING_OUTER_SIDE_SRGB: [u8; 3] = [102, 64, 38];
const RING_INNER_SIDE_SRGB: [u8; 3] = [82, 50, 30];
const RING_TRIM_SRGB: [u8; 3] = [238, 202, 132];
const RING_MEDALLION_SRGB: [u8; 3] = [224, 190, 138];
const RING_MEDALLION_CENTER_SRGB: [u8; 3] = [246, 228, 196];
const RING_MEDALLION_RING_SRGB: [u8; 3] = [190, 142, 86];

const DESK_TOP_SRGB: [u8; 3] = [219, 174, 108];
const DESK_INSET_SRGB: [u8; 3] = [241, 209, 145];
const DESK_SIDE_SRGB: [u8; 3] = [113, 73, 45];
const DESK_PANEL_SRGB: [u8; 3] = [190, 142, 86];
const DESK_GROOVE_SRGB: [u8; 3] = [118, 76, 46];
const SCREEN_SRGB: [u8; 3] = [38, 52, 74];
const SCREEN_GLOW_SRGB: [u8; 3] = [64, 104, 138];

const ENTRANCE_MAT_SRGB: [u8; 3] = [132, 78, 56];
const ENTRANCE_MAT_INNER_SRGB: [u8; 3] = [176, 122, 78];
const ENTRANCE_PILLAR_TOP_SRGB: [u8; 3] = [212, 168, 112];
const ENTRANCE_PILLAR_SIDE_SRGB: [u8; 3] = [98, 64, 40];
const ENTRANCE_DOOR_SRGB: [u8; 3] = [106, 66, 40];
const ENTRANCE_GOLD_SRGB: [u8; 3] = [236, 198, 124];

const READING_RUG_SRGB: [u8; 3] = [46, 78, 70];
const READING_RUG_INNER_SRGB: [u8; 3] = [70, 110, 96];
const READING_RUG_TRIM_SRGB: [u8; 3] = [214, 190, 148];
const READING_RUG_PATTERN_SRGB: [u8; 3] = [88, 130, 114];
const TABLE_TOP_SRGB: [u8; 3] = [201, 158, 102];
const TABLE_SIDE_SRGB: [u8; 3] = [122, 81, 50];
const CHAIR_TOP_SRGB: [u8; 3] = [138, 92, 58];
const CHAIR_SIDE_SRGB: [u8; 3] = [92, 58, 36];
const BOOK_PAGE_SRGB: [u8; 3] = [240, 228, 204];
const LAMP_SHADE_SRGB: [u8; 3] = [244, 208, 132];
const LAMP_BASE_SRGB: [u8; 3] = [92, 62, 42];
const LEAF_SRGB: [u8; 3] = [74, 126, 78];

const LEGEND_BOARD_SRGB: [u8; 3] = [126, 82, 50];
const LEGEND_PANEL_SRGB: [u8; 3] = [246, 232, 204];
const LEGEND_LINE_SRGB: [u8; 3] = [168, 122, 78];

const COMPASS_OUTER_SRGB: [u8; 3] = [92, 58, 36];
const COMPASS_INNER_SRGB: [u8; 3] = [238, 218, 182];
const COMPASS_STAR_SRGB: [u8; 3] = [86, 54, 34];
const COMPASS_NORTH_SRGB: [u8; 3] = [170, 58, 48];

const BOOK_PALETTE_SRGB: [[u8; 3]; 24] = [
    [52, 88, 150],
    [40, 70, 130],
    [92, 138, 182],
    [34, 50, 88],
    [122, 78, 48],
    [166, 118, 74],
    [156, 82, 52],
    [62, 112, 76],
    [116, 130, 70],
    [52, 112, 106],
    [96, 68, 140],
    [126, 72, 120],
    [120, 102, 168],
    [206, 168, 82],
    [184, 138, 60],
    [222, 198, 158],
    [158, 62, 58],
    [132, 48, 66],
    [196, 124, 66],
    [72, 50, 44],
    [44, 104, 96],
    [148, 104, 150],
    [200, 146, 96],
    [112, 140, 188],
];

const SHELF_TOP_Y: f32 = 2.18;
const SHELF_RIM_Y: f32 = 2.20;
const SHELF_BOOK_Y: f32 = 2.25;
const ARC_DEPTH_HALF: f32 = 0.70;

const LEGEND_MIN_X: f32 = 20.0;
const LEGEND_MAX_X: f32 = 30.0;
const LEGEND_MIN_Z: f32 = 15.0;
const LEGEND_MAX_Z: f32 = 22.6;
const COMPASS_CENTER_X: f32 = 27.0;
const COMPASS_CENTER_Z: f32 = -20.5;
const COMPASS_RADIUS: f32 = 2.3;

const WALL_THICKNESS: f32 = 0.42;
const WALL_HEIGHT: f32 = 0.72;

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

fn zone_rgb(zone: Zone) -> [u8; 3] {
    hex_to_rgb(zone.color_hex())
}

fn vertex(position: Vec3, color: [f32; 4]) -> L1Vertex {
    L1Vertex {
        position: position.to_array(),
        color,
    }
}

fn push_triangle(vertices: &mut Vec<L1Vertex>, a: Vec3, b: Vec3, c: Vec3, color: [f32; 4]) {
    vertices.push(vertex(a, color));
    vertices.push(vertex(b, color));
    vertices.push(vertex(c, color));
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

    push_quad(
        vertices,
        Vec3::new(min.x, max.y, min.z),
        Vec3::new(max.x, max.y, min.z),
        Vec3::new(max.x, max.y, max.z),
        Vec3::new(min.x, max.y, max.z),
        top,
    );
    push_quad(
        vertices,
        Vec3::new(min.x, min.y, max.z),
        Vec3::new(max.x, min.y, max.z),
        Vec3::new(max.x, max.y, max.z),
        Vec3::new(min.x, max.y, max.z),
        south,
    );
    push_quad(
        vertices,
        Vec3::new(max.x, min.y, min.z),
        Vec3::new(min.x, min.y, min.z),
        Vec3::new(min.x, max.y, min.z),
        Vec3::new(max.x, max.y, min.z),
        north,
    );
    push_quad(
        vertices,
        Vec3::new(max.x, min.y, max.z),
        Vec3::new(max.x, min.y, min.z),
        Vec3::new(max.x, max.y, min.z),
        Vec3::new(max.x, max.y, max.z),
        east,
    );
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

fn hash_u32(mut value: u32) -> u32 {
    value ^= value >> 16;
    value = value.wrapping_mul(0x7feb_352d);
    value ^= value >> 15;
    value = value.wrapping_mul(0x846c_a68b);
    value ^ (value >> 16)
}

fn mix_seed(a: u32, b: u32, c: u32) -> u32 {
    hash_u32(a.wrapping_mul(0x9e37_79b9) ^ b.wrapping_mul(0x85eb_ca6b) ^ c.wrapping_mul(0xc2b2_ae35))
}

fn aabb_expanded(aabb: &Aabb, margin: f32) -> Aabb {
    Aabb::new(
        Vec3::new(aabb.min.x - margin, aabb.min.y, aabb.min.z - margin),
        Vec3::new(aabb.max.x + margin, aabb.max.y, aabb.max.z + margin),
    )
}

fn push_vertical_quad(
    vertices: &mut Vec<L1Vertex>,
    x0: f32,
    x1: f32,
    y0: f32,
    y1: f32,
    z: f32,
    color: [f32; 4],
) {
    push_quad(
        vertices,
        Vec3::new(x0, y0, z),
        Vec3::new(x1, y0, z),
        Vec3::new(x1, y1, z),
        Vec3::new(x0, y1, z),
        color,
    );
}

fn arc_point(rx: f32, rz: f32, offset: f32, theta: f32, cx: f32, cz: f32) -> (f32, f32) {
    (
        cx + (rx + offset) * theta.cos(),
        cz + (rz + offset) * theta.sin(),
    )
}

fn push_arc_band(
    vertices: &mut Vec<L1Vertex>,
    rx: f32,
    rz: f32,
    angle: f32,
    half_span: f32,
    inner: f32,
    outer: f32,
    y: f32,
    segments: u32,
    color: [f32; 4],
) {
    let segments = segments.max(2);
    for i in 0..segments {
        let t0 = i as f32 / segments as f32;
        let t1 = (i + 1) as f32 / segments as f32;
        let a0 = angle - half_span + 2.0 * half_span * t0;
        let a1 = angle - half_span + 2.0 * half_span * t1;
        let (ix0, iz0) = arc_point(rx, rz, inner, a0, 0.0, 0.0);
        let (ox0, oz0) = arc_point(rx, rz, outer, a0, 0.0, 0.0);
        let (ix1, iz1) = arc_point(rx, rz, inner, a1, 0.0, 0.0);
        let (ox1, oz1) = arc_point(rx, rz, outer, a1, 0.0, 0.0);
        push_quad(
            vertices,
            Vec3::new(ix0, y, iz0),
            Vec3::new(ox0, y, oz0),
            Vec3::new(ox1, y, oz1),
            Vec3::new(ix1, y, iz1),
            color,
        );
    }
}

fn push_arc_wall(
    vertices: &mut Vec<L1Vertex>,
    rx: f32,
    rz: f32,
    angle: f32,
    half_span: f32,
    offset: f32,
    y0: f32,
    y1: f32,
    segments: u32,
    color: [f32; 4],
) {
    let segments = segments.max(2);
    for i in 0..segments {
        let t0 = i as f32 / segments as f32;
        let t1 = (i + 1) as f32 / segments as f32;
        let a0 = angle - half_span + 2.0 * half_span * t0;
        let a1 = angle - half_span + 2.0 * half_span * t1;
        let (x0, z0) = arc_point(rx, rz, offset, a0, 0.0, 0.0);
        let (x1, z1) = arc_point(rx, rz, offset, a1, 0.0, 0.0);
        push_quad(
            vertices,
            Vec3::new(x0, y0, z0),
            Vec3::new(x1, y0, z1),
            Vec3::new(x1, y1, z1),
            Vec3::new(x0, y1, z0),
            color,
        );
    }
}

fn push_arc_end_cap(
    vertices: &mut Vec<L1Vertex>,
    rx: f32,
    rz: f32,
    theta: f32,
    inner: f32,
    outer: f32,
    y0: f32,
    y1: f32,
    color: [f32; 4],
) {
    let (ix, iz) = arc_point(rx, rz, inner, theta, 0.0, 0.0);
    let (ox, oz) = arc_point(rx, rz, outer, theta, 0.0, 0.0);
    push_quad(
        vertices,
        Vec3::new(ix, y0, iz),
        Vec3::new(ox, y0, oz),
        Vec3::new(ox, y1, oz),
        Vec3::new(ix, y1, iz),
        color,
    );
}

fn push_arc_book(
    vertices: &mut Vec<L1Vertex>,
    rx: f32,
    rz: f32,
    theta: f32,
    half_angle: f32,
    inner: f32,
    outer: f32,
    y: f32,
    color: [f32; 4],
) {
    let a0 = theta - half_angle;
    let a1 = theta + half_angle;
    let (ix0, iz0) = arc_point(rx, rz, inner, a0, 0.0, 0.0);
    let (ox0, oz0) = arc_point(rx, rz, outer, a0, 0.0, 0.0);
    let (ix1, iz1) = arc_point(rx, rz, inner, a1, 0.0, 0.0);
    let (ox1, oz1) = arc_point(rx, rz, outer, a1, 0.0, 0.0);
    push_quad(
        vertices,
        Vec3::new(ix0, y, iz0),
        Vec3::new(ox0, y, oz0),
        Vec3::new(ox1, y, oz1),
        Vec3::new(ix1, y, iz1),
        color,
    );
}

fn zone_book_color(zone: Zone, seed: u32) -> [u8; 3] {
    // 68% of books draw from the zone's colour family, the rest from the full
    // library palette so every shelf row stays colourful and varied.
    let palette = BOOK_PALETTE_SRGB;
    let zone_bias: &[usize] = match zone {
        Zone::A => &[4, 5, 6, 13, 14, 15, 18, 22, 0, 8],
        Zone::B => &[0, 1, 2, 3, 4, 5, 20, 23, 13, 19],
        Zone::C => &[7, 8, 9, 20, 5, 13, 15, 14, 0, 4],
        Zone::D => &[10, 11, 12, 21, 3, 2, 15, 19, 23, 6],
        Zone::E => &[16, 17, 18, 13, 15, 22, 6, 11, 21, 5],
    };
    let pick = seed % 100;
    let index = if pick < 68 {
        zone_bias[(seed / 7) as usize % zone_bias.len()]
    } else {
        (seed / 13) as usize % palette.len()
    };
    palette[index]
}

fn push_shelf_arc_visual(
    vertices: &mut Vec<L1Vertex>,
    rx: f32,
    rz: f32,
    angle: f32,
    half_span: f32,
    zone: Option<Zone>,
    seed: u32,
    target_is_srgb: bool,
    is_decor: bool,
) {
    let segments = 22;
    let inner = -ARC_DEPTH_HALF;
    let outer = ARC_DEPTH_HALF;
    let top_wood = if is_decor {
        encode_srgb(SHELF_DECOR_TOP_SRGB, target_is_srgb)
    } else {
        encode_srgb(SHELF_WOOD_TOP_SRGB, target_is_srgb)
    };
    let side = encode_srgb(SHELF_WOOD_SIDE_SRGB, target_is_srgb);
    let side_light = encode_srgb(shade_rgb(SHELF_WOOD_SIDE_SRGB, 1.18), target_is_srgb);
    let trim = encode_srgb(SHELF_WOOD_TRIM_SRGB, target_is_srgb);

    // Floor drop shadow (slightly offset south-east) drawn first.
    let shadow = encode_srgb(SHADOW_SRGB, target_is_srgb);
    let shadow_segments = 12;
    for i in 0..shadow_segments {
        let t0 = i as f32 / shadow_segments as f32;
        let t1 = (i + 1) as f32 / shadow_segments as f32;
        let a0 = angle - half_span + 2.0 * half_span * t0;
        let a1 = angle - half_span + 2.0 * half_span * t1;
        let (ix0, iz0) = arc_point(rx, rz, inner - 0.15, a0, 0.5, 0.62);
        let (ox0, oz0) = arc_point(rx, rz, outer + 0.22, a0, 0.5, 0.62);
        let (ix1, iz1) = arc_point(rx, rz, inner - 0.15, a1, 0.5, 0.62);
        let (ox1, oz1) = arc_point(rx, rz, outer + 0.22, a1, 0.5, 0.62);
        push_quad(
            vertices,
            Vec3::new(ix0, 0.06, iz0),
            Vec3::new(ox0, 0.06, oz0),
            Vec3::new(ox1, 0.06, oz1),
            Vec3::new(ix1, 0.06, iz1),
            shadow,
        );
    }

    // Carcass: outer wall, inner wall and end caps.
    push_arc_wall(vertices, rx, rz, angle, half_span, outer, 0.0, SHELF_TOP_Y, segments, side_light);
    push_arc_wall(vertices, rx, rz, angle, half_span, inner, 0.0, SHELF_TOP_Y, segments, side);
    let theta0 = angle - half_span;
    let theta1 = angle + half_span;
    let end_cap = encode_srgb(shade_rgb(SHELF_WOOD_SIDE_SRGB, 0.82), target_is_srgb);
    push_arc_end_cap(vertices, rx, rz, theta0, inner, outer, 0.0, SHELF_TOP_Y, end_cap);
    push_arc_end_cap(vertices, rx, rz, theta1, inner, outer, 0.0, SHELF_TOP_Y, end_cap);

    // Wooden top surface.
    push_arc_band(vertices, rx, rz, angle, half_span, inner, outer, SHELF_TOP_Y, segments, top_wood);

    // Outer zone-colour rim (also the exact top-face palette anchor) and a
    // light inner trim lip.
    if let Some(zone) = zone {
        let zone_color = encode_srgb(zone_rgb(zone), target_is_srgb);
        push_arc_band(
            vertices,
            rx,
            rz,
            angle,
            half_span,
            outer - 0.17,
            outer,
            SHELF_RIM_Y,
            segments,
            zone_color,
        );
    } else {
        push_arc_band(
            vertices,
            rx,
            rz,
            angle,
            half_span,
            outer - 0.10,
            outer,
            SHELF_RIM_Y,
            segments,
            trim,
        );
    }
    push_arc_band(
        vertices,
        rx,
        rz,
        angle,
        half_span,
        inner,
        inner + 0.08,
        SHELF_RIM_Y,
        segments,
        trim,
    );
    // Thin divider between the two book rows.
    push_arc_band(
        vertices,
        rx,
        rz,
        angle,
        half_span,
        -0.08,
        0.04,
        SHELF_RIM_Y,
        segments,
        top_wood,
    );

    // Two dense rows of colourful book spines sitting on the shelf top.
    let speed = (rx * angle.sin()).hypot(rz * angle.cos()).max(0.1);
    let arc_length = 2.0 * half_span * speed;
    let book_count = ((arc_length / 0.155).floor() as u32).clamp(8, 34);
    let slot = 2.0 * half_span / book_count as f32;
    let rows: [(f32, f32); 2] = [(-0.56, -0.10), (0.08, 0.52)];
    for (row_index, (row_inner, row_outer)) in rows.iter().enumerate() {
        for i in 0..book_count {
            let seed_i = mix_seed(seed, row_index as u32, i);
            if seed_i % 17 == 0 {
                continue;
            }
            let theta = angle - half_span + (i as f32 + 0.5) * slot;
            let width_factor = 0.72 + (seed_i % 20) as f32 / 100.0;
            let half_angle = slot * 0.5 * width_factor.min(0.92);
            let inner_jitter = ((seed_i / 5) % 7) as f32 * 0.006;
            let outer_jitter = ((seed_i / 11) % 9) as f32 * 0.008;
            let book_color = if is_decor {
                let muted = BOOK_PALETTE_SRGB[(seed_i as usize / 3) % BOOK_PALETTE_SRGB.len()];
                shade_rgb(muted, 0.82)
            } else {
                zone_book_color(zone.unwrap_or(Zone::A), seed_i)
            };
            let color = encode_srgb(book_color, target_is_srgb);
            push_arc_book(
                vertices,
                rx,
                rz,
                theta,
                half_angle,
                row_inner + inner_jitter,
                row_outer - outer_jitter,
                SHELF_BOOK_Y,
                color,
            );
            // A narrow lighter top-edge strip gives each spine a little depth.
            let highlight = encode_srgb(shade_rgb(book_color, 1.22), target_is_srgb);
            push_arc_book(
                vertices,
                rx,
                rz,
                theta,
                half_angle * 0.82,
                row_outer - outer_jitter - 0.075,
                row_outer - outer_jitter - 0.015,
                SHELF_BOOK_Y + 0.012,
                highlight,
            );
        }
    }
}

fn arc_collider(rx: f32, rz: f32, angle: f32, half_span: f32, pad: f32) -> Aabb {
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_z = f32::INFINITY;
    let mut max_z = f32::NEG_INFINITY;
    for i in 0..=16 {
        let t = i as f32 / 16.0;
        let theta = angle - half_span + 2.0 * half_span * t;
        let x = rx * theta.cos();
        let z = rz * theta.sin();
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_z = min_z.min(z);
        max_z = max_z.max(z);
    }
    Aabb::new(
        Vec3::new(min_x - pad, 0.0, min_z - pad),
        Vec3::new(max_x + pad, SHELF_HEIGHT, max_z + pad),
    )
}

fn push_floor(vertices: &mut Vec<L1Vertex>, bounds: Aabb, target_is_srgb: bool) {
    let seam = encode_srgb(FLOOR_SEAM_SRGB, target_is_srgb);
    // Dark seam colour shows through the thin gaps between planks.
    push_flat_rect(
        vertices,
        bounds.min.x,
        bounds.max.x,
        bounds.min.z,
        bounds.max.z,
        0.0,
        seam,
    );

    // Long wooden planks running east-west with staggered joints and varied
    // warm tones.
    let rows = 30;
    let row_depth = bounds.size().z / rows as f32;
    for row in 0..rows {
        let z0 = bounds.min.z + row as f32 * row_depth;
        let z1 = z0 + row_depth - 0.055;
        let stagger = ((row * 7) % 5) as f32 * 1.35;
        let mut x = bounds.min.x - stagger;
        let mut segment = 0_u32;
        while x < bounds.max.x {
            let length = 5.2 + (hash_u32(row as u32 * 131 + segment * 17) % 41) as f32 / 10.0;
            let xa = x.max(bounds.min.x);
            let xb = (x + length).min(bounds.max.x);
            if xb - xa > 0.15 {
                let shade_index =
                    (hash_u32(row as u32 * 977 + segment * 53) % FLOOR_PLANK_SRGB.len() as u32)
                        as usize;
                let mut rgb = FLOOR_PLANK_SRGB[shade_index];
                let factor = if row % 2 == 0 { 1.0 } else { 0.975 };
                rgb = shade_rgb(rgb, factor);
                let color = encode_srgb(rgb, target_is_srgb);
                push_flat_rect(vertices, xa + 0.03, xb - 0.03, z0 + 0.03, z1, 0.02, color);
            }
            x += length;
            segment += 1;
        }
    }

    // Central circular parquet medallion around the pinned-book ring.
    let inlay = encode_srgb(FLOOR_INLAY_SRGB, target_is_srgb);
    let inlay_light = encode_srgb(FLOOR_INLAY_LIGHT_SRGB, target_is_srgb);
    let med_a = encode_srgb(FLOOR_MEDALLION_A_SRGB, target_is_srgb);
    let med_b = encode_srgb(FLOOR_MEDALLION_B_SRGB, target_is_srgb);
    push_annulus_top(vertices, 0.0, 0.0, 7.42, 7.62, 0.035, 64, inlay);
    let wedges = 28;
    for i in 0..wedges {
        let a0 = std::f32::consts::TAU * i as f32 / wedges as f32;
        let a1 = std::f32::consts::TAU * (i + 1) as f32 / wedges as f32;
        let color = if i % 2 == 0 { med_a } else { med_b };
        let inner = 5.86;
        let outer = 7.42;
        push_quad(
            vertices,
            Vec3::new(inner * a0.cos(), 0.035, inner * a0.sin()),
            Vec3::new(outer * a0.cos(), 0.035, outer * a0.sin()),
            Vec3::new(outer * a1.cos(), 0.035, outer * a1.sin()),
            Vec3::new(inner * a1.cos(), 0.035, inner * a1.sin()),
            color,
        );
    }
    push_annulus_top(vertices, 0.0, 0.0, 5.72, 5.86, 0.04, 64, inlay_light);

    // Subtle concentric floor inlay rings following the radial shelf layout.
    for (radius, thickness, color) in [
        (9.35, 0.12, inlay),
        (13.55, 0.12, inlay),
        (18.85, 0.12, inlay),
        (23.95, 0.12, inlay),
    ] {
        push_annulus_top(vertices, 0.0, 0.0, radius, radius + thickness, 0.04, 96, color);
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
    // Four chunky corner posts frame the hall.
    let post = 1.15;
    let corners = [
        (bounds.min.x, bounds.min.z),
        (bounds.max.x - post, bounds.min.z),
        (bounds.min.x, bounds.max.z - post),
        (bounds.max.x - post, bounds.max.z - post),
    ];
    for (x, z) in corners {
        let aabb = Aabb::new(
            Vec3::new(x, 0.0, z),
            Vec3::new(x + post, WALL_HEIGHT + 0.25, z + post),
        );
        push_box(vertices, aabb, WALL_POST_TOP_SRGB, WALL_SIDE_SRGB, target_is_srgb);
        let inset = encode_srgb(shade_rgb(WALL_POST_TOP_SRGB, 0.86), target_is_srgb);
        push_flat_rect(
            vertices,
            x + 0.22,
            x + post - 0.22,
            z + 0.22,
            z + post - 0.22,
            WALL_HEIGHT + 0.26,
            inset,
        );
    }
}

fn push_decorative_arcs(
    vertices: &mut Vec<L1Vertex>,
    topology: &LibraryTopology,
    target_is_srgb: bool,
) {
    const R1: (f32, f32) = (10.8, 7.4);
    const R2: (f32, f32) = (17.0, 11.5);
    const R3: (f32, f32) = (22.5, 15.5);
    const R4: (f32, f32) = (27.5, 19.5);
    // (ring radii, angle degrees, half length)
    let candidates: [((f32, f32), f32, f32); 24] = [
        (R1, 0.0, 1.7),
        (R1, 46.0, 1.8),
        (R1, 92.0, 1.8),
        (R2, 12.0, 1.8),
        (R2, 44.0, 1.8),
        (R2, 74.0, 1.6),
        (R2, 132.0, 1.6),
        (R2, 196.0, 1.4),
        (R2, 356.0, 1.5),
        (R3, 6.0, 1.5),
        (R3, 36.0, 1.5),
        (R3, 66.0, 1.6),
        (R3, 96.0, 1.5),
        (R3, 154.0, 1.5),
        (R3, 216.0, 1.5),
        (R3, 280.0, 1.4),
        (R3, 330.0, 1.5),
        (R4, 6.0, 1.6),
        (R4, 36.0, 1.6),
        (R4, 90.0, 1.7),
        (R4, 132.0, 1.7),
        (R4, 190.0, 1.7),
        (R4, 222.0, 1.7),
        (R4, 252.0, 1.7),
    ];
    let mut blocked: Vec<Aabb> = Vec::new();
    for group in &topology.shelf_groups {
        blocked.push(aabb_expanded(&group.aabb, 0.32));
    }
    for landmark in &topology.landmarks {
        blocked.push(aabb_expanded(&landmark.aabb, 0.35));
    }
    // Keep the legend board and compass rose clear.
    blocked.push(Aabb::new(
        Vec3::new(LEGEND_MIN_X - 0.4, 0.0, LEGEND_MIN_Z - 0.4),
        Vec3::new(LEGEND_MAX_X + 0.4, SHELF_HEIGHT, LEGEND_MAX_Z + 0.4),
    ));
    blocked.push(Aabb::from_floor_center(
        COMPASS_CENTER_X,
        COMPASS_CENTER_Z,
        COMPASS_RADIUS * 2.0 + 0.6,
        SHELF_HEIGHT,
        COMPASS_RADIUS * 2.0 + 0.6,
    ));

    for (index, ((rx, rz), degrees, half_length)) in candidates.iter().enumerate() {
        let angle = degrees.to_radians();
        let speed = (rx * angle.sin()).hypot(rz * angle.cos()).max(0.1);
        let half_span = half_length / speed;
        let collider = arc_collider(*rx, *rz, angle, half_span, ARC_DEPTH_HALF);
        if collider.min.x < topology.bounds.min.x + WALL_THICKNESS + 0.3
            || collider.max.x > topology.bounds.max.x - WALL_THICKNESS - 0.3
            || collider.min.z < topology.bounds.min.z + WALL_THICKNESS + 0.3
            || collider.max.z > topology.bounds.max.z - WALL_THICKNESS - 0.3
        {
            continue;
        }
        if blocked.iter().any(|area| area.overlaps(&collider)) {
            continue;
        }
        let seed = mix_seed(0x51a7_0000, index as u32, 19);
        push_shelf_arc_visual(
            vertices,
            *rx,
            *rz,
            angle,
            half_span,
            None,
            seed,
            target_is_srgb,
            true,
        );
    }
}

fn push_shelves(
    vertices: &mut Vec<L1Vertex>,
    topology: &LibraryTopology,
    target_is_srgb: bool,
) {
    for group in &topology.shelf_groups {
        push_shelf_arc_visual(
            vertices,
            group.arc_rx,
            group.arc_rz,
            group.arc_angle,
            group.arc_half_span,
            Some(group.zone),
            mix_seed(0xb00c_0000, group.id as u32, group.category_id),
            target_is_srgb,
            false,
        );
    }
}

fn push_ring_books(vertices: &mut Vec<L1Vertex>, ring: &PinnedRing, target_is_srgb: bool) {
    let cx = ring.center.x;
    let cz = ring.center.z;
    let count = 64_u32;
    let inner = ring.inner_radius + 0.36;
    let outer = ring.outer_radius - 0.30;
    let y = ring.height + 0.07;
    for i in 0..count {
        let seed = mix_seed(0x71a9_0000, i, 7);
        let angle = std::f32::consts::TAU * (i as f32 + 0.5) / count as f32;
        let half_width = std::f32::consts::TAU / count as f32 * 0.42;
        let inner_j = ((seed / 3) % 5) as f32 * 0.012;
        let outer_j = ((seed / 7) % 5) as f32 * 0.012;
        let rgb = BOOK_PALETTE_SRGB[(seed as usize / 5 + i as usize * 3) % BOOK_PALETTE_SRGB.len()];
        let rgb = shade_rgb(rgb, 1.05);
        let color = encode_srgb(rgb, target_is_srgb);
        let a0 = angle - half_width;
        let a1 = angle + half_width;
        let p = |radius: f32, a: f32| Vec3::new(cx + radius * a.cos(), y, cz + radius * a.sin());
        push_quad(
            vertices,
            p(inner + inner_j, a0),
            p(outer - outer_j, a0),
            p(outer - outer_j, a1),
            p(inner + inner_j, a1),
            color,
        );
        let highlight = encode_srgb(shade_rgb(rgb, 1.25), target_is_srgb);
        push_quad(
            vertices,
            p(outer - outer_j - 0.11, a0 + half_width * 0.15),
            p(outer - outer_j - 0.02, a0 + half_width * 0.15),
            p(outer - outer_j - 0.02, a1 - half_width * 0.15),
            p(outer - outer_j - 0.11, a1 - half_width * 0.15),
            highlight,
        );
    }
}

fn push_pinned_ring(vertices: &mut Vec<L1Vertex>, ring: &PinnedRing, target_is_srgb: bool) {
    let cx = ring.center.x;
    let cz = ring.center.z;
    let outer_side = encode_srgb(RING_OUTER_SIDE_SRGB, target_is_srgb);
    let inner_side = encode_srgb(RING_INNER_SIDE_SRGB, target_is_srgb);
    let top = encode_srgb(RING_TOP_SRGB, target_is_srgb);
    let trim = encode_srgb(RING_TRIM_SRGB, target_is_srgb);
    let medallion = encode_srgb(RING_MEDALLION_SRGB, target_is_srgb);
    let medallion_center = encode_srgb(RING_MEDALLION_CENTER_SRGB, target_is_srgb);
    let medallion_ring = encode_srgb(RING_MEDALLION_RING_SRGB, target_is_srgb);
    let shadow = encode_srgb(SHADOW_SRGB, target_is_srgb);

    // Drop shadow on the floor around the ring.
    push_disk_top(vertices, cx + 0.55, cz + 0.65, ring.outer_radius + 0.32, 0.055, 48, shadow);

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
    // Warm wooden top band between the trims.
    let wood_light = encode_srgb(shade_rgb(RING_TOP_SRGB, 1.10), target_is_srgb);
    push_annulus_top(
        vertices,
        cx,
        cz,
        ring.inner_radius + 0.22,
        ring.outer_radius - 0.22,
        ring.height + 0.01,
        64,
        wood_light,
    );
    push_annulus_top(
        vertices,
        cx,
        cz,
        (ring.outer_radius - 0.20).max(ring.inner_radius),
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
        ring.inner_radius + 0.18,
        ring.height + 0.02,
        64,
        trim,
    );
    push_ring_books(vertices, ring, target_is_srgb);

    // Inner floor medallion: concentric carved rings and a parchment centre
    // that carries the "常用书架" plaque.
    push_disk_top(vertices, cx, cz, ring.inner_radius - 0.02, 0.075, 64, medallion_ring);
    push_disk_top(vertices, cx, cz, ring.inner_radius - 0.34, 0.09, 64, medallion);
    push_annulus_top(vertices, cx, cz, 2.55, 2.72, 0.10, 64, medallion_ring);
    push_annulus_top(vertices, cx, cz, 2.12, 2.22, 0.105, 64, trim);
    push_disk_top(vertices, cx, cz, 2.10, 0.11, 56, medallion_center);
}

fn push_service_desk(vertices: &mut Vec<L1Vertex>, aabb: Aabb, target_is_srgb: bool) {
    let shadow = encode_srgb(SHADOW_SRGB, target_is_srgb);
    push_flat_rect(
        vertices,
        aabb.min.x + 0.45,
        aabb.max.x + 0.55,
        aabb.min.z + 0.35,
        aabb.max.z + 0.75,
        0.06,
        shadow,
    );
    push_box(vertices, aabb, DESK_TOP_SRGB, DESK_SIDE_SRGB, target_is_srgb);
    let size = aabb.size();
    let center = aabb.center();
    let inset_top = encode_srgb(DESK_INSET_SRGB, target_is_srgb);
    let panel = encode_srgb(DESK_PANEL_SRGB, target_is_srgb);
    let groove = encode_srgb(DESK_GROOVE_SRGB, target_is_srgb);
    let screen = encode_srgb(SCREEN_SRGB, target_is_srgb);
    let glow = encode_srgb(SCREEN_GLOW_SRGB, target_is_srgb);
    let page = encode_srgb(BOOK_PAGE_SRGB, target_is_srgb);
    let lamp_base = encode_srgb(LAMP_BASE_SRGB, target_is_srgb);
    let leaf = encode_srgb(LEAF_SRGB, target_is_srgb);

    // Front (south) panelled face.
    let front_z = aabb.max.z + 0.012;
    push_vertical_quad(
        vertices,
        center.x - size.x * 0.42,
        center.x + size.x * 0.42,
        0.22,
        0.95,
        front_z,
        panel,
    );
    for groove_x in [-2.6_f32, 0.0, 2.6] {
        push_vertical_quad(
            vertices,
            center.x + groove_x - 0.045,
            center.x + groove_x + 0.045,
            0.28,
            0.90,
            front_z + 0.006,
            groove,
        );
    }

    // Inset desktop writing surface.
    push_flat_rect(
        vertices,
        center.x - size.x * 0.33,
        center.x + size.x * 0.33,
        center.z - size.z * 0.34,
        center.z + size.z * 0.20,
        aabb.max.y + 0.02,
        inset_top,
    );

    // Two small service monitors with glowing screens.
    for monitor_x in [center.x - 2.45, center.x + 2.45] {
        let mx = monitor_x;
        let mz = aabb.min.z + 0.62;
        push_flat_rect(vertices, mx - 0.95, mx + 0.95, mz - 0.30, mz + 0.30, aabb.max.y + 0.05, screen);
        push_flat_rect(vertices, mx - 0.78, mx + 0.78, mz - 0.20, mz + 0.20, aabb.max.y + 0.06, glow);
        push_flat_rect(vertices, mx - 0.18, mx + 0.18, mz + 0.30, mz + 0.48, aabb.max.y + 0.04, lamp_base);
    }

    // Keyboard, open ledger and reading lamp on the desktop.
    push_flat_rect(
        vertices,
        center.x - 2.85,
        center.x - 1.55,
        center.z + 0.18,
        center.z + 0.54,
        aabb.max.y + 0.04,
        page,
    );
    push_flat_rect(
        vertices,
        center.x + 1.50,
        center.x + 2.35,
        center.z + 0.10,
        center.z + 0.62,
        aabb.max.y + 0.04,
        page,
    );
    push_disk_top(vertices, center.x - 4.65, center.z - 0.05, 0.30, aabb.max.y + 0.04, 16, lamp_base);
    push_disk_top(vertices, center.x - 4.65, center.z - 0.05, 0.21, aabb.max.y + 0.05, 16, leaf);
    push_disk_top(vertices, center.x - 4.32, center.z + 0.18, 0.16, aabb.max.y + 0.05, 12, leaf);

    // Stack of returned books at the right end of the counter.
    let stack = [
        ([52, 88, 150], 0.0_f32),
        ([62, 112, 76], 0.03),
        ([158, 62, 58], 0.06),
    ];
    for (index, (rgb, lift)) in stack.iter().enumerate() {
        let offset = index as f32 * 0.05;
        let color = encode_srgb(*rgb, target_is_srgb);
        push_flat_rect(
            vertices,
            center.x + 4.15 + offset,
            center.x + 5.20 + offset,
            center.z - 0.42 + offset * 0.5,
            center.z + 0.18 + offset * 0.5,
            aabb.max.y + 0.03 + lift,
            color,
        );
    }
}

fn push_entrance(vertices: &mut Vec<L1Vertex>, aabb: Aabb, target_is_srgb: bool) {
    let shadow = encode_srgb(SHADOW_SRGB, target_is_srgb);
    let mat = encode_srgb(ENTRANCE_MAT_SRGB, target_is_srgb);
    let mat_inner = encode_srgb(ENTRANCE_MAT_INNER_SRGB, target_is_srgb);
    let gold = encode_srgb(ENTRANCE_GOLD_SRGB, target_is_srgb);
    let center_x = (aabb.min.x + aabb.max.x) * 0.5;

    // Soft shadow and threshold step.
    push_flat_rect(
        vertices,
        aabb.min.x - 0.2,
        aabb.max.x + 0.2,
        aabb.max.z - 1.3,
        aabb.max.z + 0.2,
        0.055,
        shadow,
    );
    push_flat_rect(
        vertices,
        aabb.min.x + 0.55,
        aabb.max.x - 0.55,
        aabb.min.z - 0.35,
        aabb.min.z + 0.08,
        0.08,
        mat_inner,
    );
    // Layered welcome mat.
    push_flat_rect(
        vertices,
        aabb.min.x + 1.25,
        aabb.max.x - 1.25,
        aabb.min.z + 0.35,
        aabb.max.z - 0.55,
        0.09,
        mat,
    );
    push_flat_rect(
        vertices,
        aabb.min.x + 1.55,
        aabb.max.x - 1.55,
        aabb.min.z + 0.62,
        aabb.max.z - 0.82,
        0.10,
        mat_inner,
    );

    // Open double doors set into the south wall.
    let door_z = aabb.max.z - 0.28;
    for (x0, x1) in [
        (aabb.min.x + 0.95, center_x - 0.06),
        (center_x + 0.06, aabb.max.x - 0.95),
    ] {
        let leaf_box = Aabb::new(
            Vec3::new(x0, 0.10, door_z),
            Vec3::new(x1, 2.15, aabb.max.z - 0.06),
        );
        push_box(vertices, leaf_box, ENTRANCE_DOOR_SRGB, ENTRANCE_PILLAR_SIDE_SRGB, target_is_srgb);
        let inset = encode_srgb(shade_rgb(ENTRANCE_DOOR_SRGB, 1.22), target_is_srgb);
        push_flat_rect(
            vertices,
            x0 + 0.28,
            x1 - 0.28,
            door_z + 0.06,
            aabb.max.z - 0.16,
            2.16,
            inset,
        );
        // Golden door handle.
        let handle_x = if x1 < center_x { x1 - 0.28 } else { x0 + 0.28 };
        push_disk_top(vertices, handle_x, door_z + 0.22, 0.12, 2.18, 12, gold);
    }

    // Side pillars with inset caps.
    let pillar_width = 0.95;
    let left = Aabb::new(
        Vec3::new(aabb.min.x, 0.0, aabb.min.z),
        Vec3::new(aabb.min.x + pillar_width, aabb.max.y, aabb.max.z),
    );
    let right = Aabb::new(
        Vec3::new(aabb.max.x - pillar_width, 0.0, aabb.min.z),
        Vec3::new(aabb.max.x, aabb.max.y, aabb.max.z),
    );
    for pillar in [left, right] {
        push_box(
            vertices,
            pillar,
            ENTRANCE_PILLAR_TOP_SRGB,
            ENTRANCE_PILLAR_SIDE_SRGB,
            target_is_srgb,
        );
        let cap = encode_srgb(shade_rgb(ENTRANCE_PILLAR_TOP_SRGB, 0.86), target_is_srgb);
        push_flat_rect(
            vertices,
            pillar.min.x + 0.22,
            pillar.max.x - 0.22,
            pillar.min.z + 0.35,
            pillar.max.z - 0.35,
            pillar.max.y + 0.03,
            cap,
        );
    }
}

fn push_reading_area(vertices: &mut Vec<L1Vertex>, aabb: Aabb, target_is_srgb: bool) {
    let shadow = encode_srgb(SHADOW_SRGB, target_is_srgb);
    let outer_rug = encode_srgb(READING_RUG_SRGB, target_is_srgb);
    let inner_rug = encode_srgb(READING_RUG_INNER_SRGB, target_is_srgb);
    let trim = encode_srgb(READING_RUG_TRIM_SRGB, target_is_srgb);
    let pattern = encode_srgb(READING_RUG_PATTERN_SRGB, target_is_srgb);
    let page = encode_srgb(BOOK_PAGE_SRGB, target_is_srgb);
    let lamp_base = encode_srgb(LAMP_BASE_SRGB, target_is_srgb);
    let lamp_shade = encode_srgb(LAMP_SHADE_SRGB, target_is_srgb);

    // Rug drop shadow.
    push_flat_rect(
        vertices,
        aabb.min.x + 0.20,
        aabb.max.x + 0.15,
        aabb.min.z + 0.55,
        aabb.max.z + 0.45,
        0.06,
        shadow,
    );
    // Layered rug with a pale border and woven inner field.
    let inset = 0.35;
    push_flat_rect(
        vertices,
        aabb.min.x + inset,
        aabb.max.x - inset,
        aabb.min.z + inset,
        aabb.max.z - inset,
        0.08,
        outer_rug,
    );
    let trim_inset = 0.58;
    push_flat_rect(
        vertices,
        aabb.min.x + trim_inset,
        aabb.max.x - trim_inset,
        aabb.min.z + trim_inset,
        aabb.max.z - trim_inset,
        0.095,
        trim,
    );
    let inner = 0.82;
    push_flat_rect(
        vertices,
        aabb.min.x + inner,
        aabb.max.x - inner,
        aabb.min.z + inner,
        aabb.max.z - inner,
        0.11,
        inner_rug,
    );
    // Woven stripes inside the rug field.
    let stripe_inset = 1.35;
    for stripe in [0.0_f32, 1.0] {
        let sx0 = aabb.min.x + stripe_inset + stripe * 3.2;
        push_flat_rect(
            vertices,
            sx0,
            sx0 + 0.12,
            aabb.min.z + stripe_inset,
            aabb.max.z - stripe_inset,
            0.118,
            pattern,
        );
    }
    push_flat_rect(
        vertices,
        aabb.min.x + stripe_inset,
        aabb.max.x - stripe_inset,
        aabb.min.z + stripe_inset,
        aabb.min.z + stripe_inset + 0.12,
        0.118,
        pattern,
    );

    let table_positions = [
        (aabb.min.x + 3.7, aabb.min.z + 4.9),
        (aabb.min.x + 8.7, aabb.min.z + 4.9),
        (aabb.min.x + 3.7, aabb.min.z + 15.3),
        (aabb.min.x + 8.7, aabb.min.z + 15.3),
    ];
    for (cx, cz) in table_positions {
        // Table shadow.
        push_flat_rect(
            vertices,
            cx - 1.55,
            cx + 1.85,
            cz - 0.45,
            cz + 1.05,
            0.12,
            shadow,
        );
        // Chairs: two on the north side and two on the south side.
        for chair_dx in [-0.85_f32, 0.85] {
            for chair_dz in [-1.28_f32, 1.28] {
                let chair = Aabb::from_floor_center(cx + chair_dx, cz + chair_dz, 0.82, 0.52, 0.82);
                push_box(vertices, chair, CHAIR_TOP_SRGB, CHAIR_SIDE_SRGB, target_is_srgb);
                let cushion = encode_srgb(shade_rgb(CHAIR_TOP_SRGB, 1.18), target_is_srgb);
                push_flat_rect(
                    vertices,
                    chair.min.x + 0.14,
                    chair.max.x - 0.14,
                    chair.min.z + 0.14,
                    chair.max.z - 0.14,
                    chair.max.y + 0.02,
                    cushion,
                );
            }
        }
        // Table.
        let table = Aabb::from_floor_center(cx, cz, 3.4, 0.78, 1.35);
        push_box(vertices, table, TABLE_TOP_SRGB, TABLE_SIDE_SRGB, target_is_srgb);
        // Open book and reading lamp on the table top.
        push_flat_rect(
            vertices,
            cx - 0.95,
            cx - 0.05,
            cz - 0.34,
            cz + 0.34,
            table.max.y + 0.02,
            page,
        );
        push_flat_rect(
            vertices,
            cx - 0.02,
            cx + 0.88,
            cz - 0.34,
            cz + 0.34,
            table.max.y + 0.02,
            page,
        );
        let book_seam = encode_srgb(shade_rgb(BOOK_PAGE_SRGB, 0.72), target_is_srgb);
        push_flat_rect(
            vertices,
            cx - 0.05,
            cx + 0.02,
            cz - 0.34,
            cz + 0.34,
            table.max.y + 0.03,
            book_seam,
        );
        push_disk_top(vertices, cx + 1.08, cz - 0.12, 0.26, table.max.y + 0.02, 16, lamp_base);
        push_flat_rect(
            vertices,
            cx + 0.84,
            cx + 1.32,
            cz - 0.36,
            cz + 0.12,
            table.max.y + 0.04,
            lamp_shade,
        );
    }
}

fn push_legend_board(vertices: &mut Vec<L1Vertex>, target_is_srgb: bool) {
    let shadow = encode_srgb(SHADOW_SRGB, target_is_srgb);
    let board = encode_srgb(LEGEND_BOARD_SRGB, target_is_srgb);
    let panel = encode_srgb(LEGEND_PANEL_SRGB, target_is_srgb);
    let line = encode_srgb(LEGEND_LINE_SRGB, target_is_srgb);
    let cx = (LEGEND_MIN_X + LEGEND_MAX_X) * 0.5;
    let cz = (LEGEND_MIN_Z + LEGEND_MAX_Z) * 0.5;
    let hw = (LEGEND_MAX_X - LEGEND_MIN_X) * 0.5;
    let hd = (LEGEND_MAX_Z - LEGEND_MIN_Z) * 0.5;
    push_flat_rect(
        vertices,
        cx - hw + 0.35,
        cx + hw + 0.45,
        cz - hd + 0.45,
        cz + hd + 0.55,
        0.06,
        shadow,
    );
    push_flat_rect(vertices, cx - hw, cx + hw, cz - hd, cz + hd, 0.10, board);
    push_flat_rect(
        vertices,
        cx - hw + 0.26,
        cx + hw - 0.26,
        cz - hd + 0.26,
        cz + hd - 0.26,
        0.12,
        panel,
    );
    // Header rule under the legend title.
    push_flat_rect(vertices, cx - hw + 0.75, cx + hw - 0.75, 16.85, 16.93, 0.135, line);
    // Five zone swatches next to the legend rows.
    let rows_z = [17.50_f32, 18.55, 19.60, 20.65, 21.70];
    for (zone, row_z) in Zone::ALL.iter().zip(rows_z) {
        let color = encode_srgb(zone_rgb(*zone), target_is_srgb);
        push_flat_rect(vertices, 20.85, 22.05, row_z - 0.34, row_z + 0.34, 0.14, color);
        push_flat_rect(
            vertices,
            20.72,
            20.85,
            row_z - 0.44,
            row_z + 0.44,
            0.14,
            line,
        );
        push_flat_rect(
            vertices,
            22.05,
            22.18,
            row_z - 0.44,
            row_z + 0.44,
            0.14,
            line,
        );
    }
}

fn push_compass_rose(vertices: &mut Vec<L1Vertex>, target_is_srgb: bool) {
    let shadow = encode_srgb(SHADOW_SRGB, target_is_srgb);
    let outer = encode_srgb(COMPASS_OUTER_SRGB, target_is_srgb);
    let inner = encode_srgb(COMPASS_INNER_SRGB, target_is_srgb);
    let star = encode_srgb(COMPASS_STAR_SRGB, target_is_srgb);
    let north = encode_srgb(COMPASS_NORTH_SRGB, target_is_srgb);
    let gold = encode_srgb(RING_TRIM_SRGB, target_is_srgb);
    let cx = COMPASS_CENTER_X;
    let cz = COMPASS_CENTER_Z;
    push_disk_top(vertices, cx + 0.24, cz + 0.30, COMPASS_RADIUS + 0.14, 0.06, 40, shadow);
    push_disk_top(vertices, cx, cz, COMPASS_RADIUS, 0.10, 48, outer);
    push_disk_top(vertices, cx, cz, COMPASS_RADIUS - 0.22, 0.12, 48, inner);
    push_annulus_top(vertices, cx, cz, COMPASS_RADIUS - 0.52, COMPASS_RADIUS - 0.40, 0.125, 48, gold);
    // Four-point compass star.
    let directions = [
        (0.0_f32, north, 1.85_f32),
        (std::f32::consts::FRAC_PI_2, star, 1.70),
        (std::f32::consts::PI, star, 1.85),
        (std::f32::consts::PI * 1.5, star, 1.70),
    ];
    let inner_radius = 0.42;
    for (angle, color, length) in directions {
        let tip = Vec3::new(cx + length * angle.cos(), 0.135, cz + length * angle.sin());
        let side_a_angle = angle + std::f32::consts::FRAC_PI_4;
        let side_b_angle = angle - std::f32::consts::FRAC_PI_4;
        let side_a = Vec3::new(
            cx + inner_radius * side_a_angle.cos(),
            0.135,
            cz + inner_radius * side_a_angle.sin(),
        );
        let side_b = Vec3::new(
            cx + inner_radius * side_b_angle.cos(),
            0.135,
            cz + inner_radius * side_b_angle.sin(),
        );
        push_triangle(vertices, tip, side_a, side_b, color);
    }
    push_disk_top(vertices, cx, cz, 0.36, 0.14, 20, gold);
}

/// Builds the first streaming stage: the wooden floor, parquet inlays and
/// central medallion. This is the lightest geometry slice so it can be drawn
/// immediately on the first presented frame.
pub fn build_l1_floor_art(topology: &LibraryTopology, target_is_srgb: bool) -> Vec<L1Vertex> {
    let mut vertices = Vec::with_capacity(8_000);
    push_floor(&mut vertices, topology.bounds, target_is_srgb);
    vertices
}

/// Builds the second streaming stage: walls, shelves, pinned ring, furniture
/// and decorative landmarks (everything except the floor and text labels).
pub fn build_l1_shelves_art(topology: &LibraryTopology, target_is_srgb: bool) -> Vec<L1Vertex> {
    let mut vertices = Vec::with_capacity(40_000);
    push_hall_walls(&mut vertices, topology.bounds, target_is_srgb);
    push_decorative_arcs(&mut vertices, topology, target_is_srgb);
    push_shelves(&mut vertices, topology, target_is_srgb);
    push_pinned_ring(&mut vertices, &topology.pinned_ring, target_is_srgb);
    push_legend_board(&mut vertices, target_is_srgb);
    push_compass_rose(&mut vertices, target_is_srgb);

    for landmark in &topology.landmarks {
        match landmark.kind {
            LandmarkKind::PinnedRing => {}
            LandmarkKind::Entrance => push_entrance(&mut vertices, landmark.aabb, target_is_srgb),
            LandmarkKind::ServiceDesk => {
                push_service_desk(&mut vertices, landmark.aabb, target_is_srgb)
            }
            LandmarkKind::ReadingArea => {
                push_reading_area(&mut vertices, landmark.aabb, target_is_srgb)
            }
        }
    }
    vertices
}

/// Builds the complete detailed visual-only L1 library geometry.
pub fn build_l1_art(topology: &LibraryTopology, target_is_srgb: bool) -> Vec<L1Vertex> {
    let mut vertices = build_l1_floor_art(topology, target_is_srgb);
    vertices.extend(build_l1_shelves_art(topology, target_is_srgb));
    vertices
}
