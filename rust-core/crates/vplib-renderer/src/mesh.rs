//! Procedural L2 shelf frame and unit book spine meshes (T12).
//!
//! Both meshes are generated deterministically on the CPU and expose
//! position/normal/UV vertex data ready for wgpu vertex buffers and for the
//! GPU-instanced spine pipeline.

use std::fmt;
use std::mem::size_of;

use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3};
use vplib_scene::{Aabb, SHELF_HEIGHT, SHELF_WIDTH};

/// Number of book columns in the canonical L2 shelf bay.
pub const SHELF_COLUMNS: usize = 15;
/// Number of horizontal book tiers in the canonical L2 shelf bay.
pub const SHELF_ROWS: usize = 15;

/// Canonical shelf bay visual dimensions, aligned with the L1 topology AABB.
pub const SHELF_FRAME_WIDTH: f32 = SHELF_WIDTH;
pub const SHELF_FRAME_HEIGHT: f32 = SHELF_HEIGHT;
pub const SHELF_FRAME_DEPTH: f32 = 0.36;
pub const SHELF_BOARD_THICKNESS: f32 = 0.07;
pub const SHELF_BACK_THICKNESS: f32 = 0.04;

/// Side length of the micro bevel on the unit book spine cube.
pub const BOOK_SPINE_BEVEL: f32 = 0.04;

/// Warm wood palette for the L2 shelf frame (sRGB bytes).
pub const SHELF_WOOD_SRGB: [u8; 3] = [176, 124, 77];
pub const SHELF_BACK_PANEL_SRGB: [u8; 3] = [122, 83, 51];

/// Position + normal + UV vertex shared by L2 meshes.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct MeshVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

impl MeshVertex {
    pub fn new(position: Vec3, normal: Vec3, uv: Vec2) -> Self {
        Self {
            position: position.to_array(),
            normal: normal.to_array(),
            uv: uv.to_array(),
        }
    }

    pub fn position(&self) -> Vec3 {
        Vec3::from_array(self.position)
    }

    pub fn normal(&self) -> Vec3 {
        Vec3::from_array(self.normal)
    }

    pub fn uv(&self) -> Vec2 {
        Vec2::from_array(self.uv)
    }

    /// wgpu vertex layout: location 0 position, 1 normal, 2 UV.
    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: [wgpu::VertexAttribute; 3] =
            wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2];
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &ATTRIBUTES,
        }
    }
}

/// CPU-side indexed triangle mesh.
#[derive(Debug, Clone, PartialEq)]
pub struct Mesh {
    pub vertices: Vec<MeshVertex>,
    pub indices: Vec<u32>,
}

impl Mesh {
    pub fn new(vertices: Vec<MeshVertex>, indices: Vec<u32>) -> Self {
        Self { vertices, indices }
    }

    pub fn vertex_count(&self) -> usize {
        self.vertices.len()
    }

    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    pub fn is_empty(&self) -> bool {
        self.vertices.is_empty() || self.indices.is_empty()
    }

    pub fn bounds(&self) -> Option<Aabb> {
        let mut iter = self.vertices.iter();
        let first = Vec3::from_array(iter.next()?.position);
        let mut min = first;
        let mut max = first;
        for vertex in iter {
            let p = Vec3::from_array(vertex.position);
            min = min.min(p);
            max = max.max(p);
        }
        Some(Aabb::new(min, max))
    }

    /// Validates topology, finite attributes, unit normals and triangle area.
    pub fn validate(&self) -> Result<(), MeshError> {
        if self.vertices.is_empty() || self.indices.is_empty() {
            return Err(MeshError::Empty);
        }
        if self.indices.len() % 3 != 0 {
            return Err(MeshError::IndexCountNotTriangleList);
        }
        for (index, vertex) in self.vertices.iter().enumerate() {
            if !vertex.position.iter().all(|v| v.is_finite())
                || !vertex.normal.iter().all(|v| v.is_finite())
                || !vertex.uv.iter().all(|v| v.is_finite())
            {
                return Err(MeshError::NonFiniteVertex(index));
            }
            let length = Vec3::from_array(vertex.normal).length();
            if (length - 1.0).abs() > 1.0e-4 {
                return Err(MeshError::NonUnitNormal { vertex: index, length });
            }
        }
        for (tri_index, triangle) in self.indices.chunks_exact(3).enumerate() {
            let mut positions = [Vec3::ZERO; 3];
            for (corner, &raw_index) in triangle.iter().enumerate() {
                let Some(vertex) = self.vertices.get(raw_index as usize) else {
                    return Err(MeshError::InvalidIndex {
                        triangle: tri_index,
                        index: raw_index,
                    });
                };
                positions[corner] = Vec3::from_array(vertex.position);
            }
            let area_squared = (positions[1] - positions[0])
                .cross(positions[2] - positions[0])
                .length_squared();
            if !area_squared.is_finite() || area_squared <= 1.0e-12 {
                return Err(MeshError::DegenerateTriangle {
                    triangle: tri_index,
                });
            }
        }
        Ok(())
    }
}

/// Validation failures for generated meshes.
#[derive(Debug, Clone, PartialEq)]
pub enum MeshError {
    Empty,
    IndexCountNotTriangleList,
    InvalidIndex { triangle: usize, index: u32 },
    NonFiniteVertex(usize),
    NonUnitNormal { vertex: usize, length: f32 },
    DegenerateTriangle { triangle: usize },
}

impl fmt::Display for MeshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "mesh has no vertices or triangles"),
            Self::IndexCountNotTriangleList => {
                write!(f, "mesh index count is not a multiple of three")
            }
            Self::InvalidIndex { triangle, index } => {
                write!(f, "triangle {triangle} references out-of-range index {index}")
            }
            Self::NonFiniteVertex(vertex) => write!(f, "vertex {vertex} contains non-finite data"),
            Self::NonUnitNormal { vertex, length } => {
                write!(f, "vertex {vertex} normal length {length} is not 1.0")
            }
            Self::DegenerateTriangle { triangle } => {
                write!(f, "triangle {triangle} has zero area")
            }
        }
    }
}

impl std::error::Error for MeshError {}

fn axis_unit(axis: usize) -> Vec3 {
    match axis {
        0 => Vec3::X,
        1 => Vec3::Y,
        _ => Vec3::Z,
    }
}

fn axis_value(vector: Vec3, axis: usize) -> f32 {
    match axis {
        0 => vector.x,
        1 => vector.y,
        _ => vector.z,
    }
}

fn set_axis(vector: &mut Vec3, axis: usize, value: f32) {
    match axis {
        0 => vector.x = value,
        1 => vector.y = value,
        _ => vector.z = value,
    }
}

fn push_quad_oriented(
    mesh: &mut Mesh,
    positions: [Vec3; 4],
    normal: Vec3,
    uvs: [Vec2; 4],
) {
    let geometric = (positions[1] - positions[0]).cross(positions[2] - positions[0]);
    let flip = geometric.dot(normal) < 0.0;
    let base = mesh.vertices.len() as u32;
    for i in 0..4 {
        mesh.vertices
            .push(MeshVertex::new(positions[i], normal, uvs[i]));
    }
    if flip {
        mesh.indices
            .extend_from_slice(&[base, base + 2, base + 1, base, base + 3, base + 2]);
    } else {
        mesh.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

fn push_triangle_oriented(
    mesh: &mut Mesh,
    positions: [Vec3; 3],
    normal: Vec3,
    uvs: [Vec2; 3],
) {
    let geometric = (positions[1] - positions[0]).cross(positions[2] - positions[0]);
    let flip = geometric.dot(normal) < 0.0;
    let base = mesh.vertices.len() as u32;
    for i in 0..3 {
        mesh.vertices
            .push(MeshVertex::new(positions[i], normal, uvs[i]));
    }
    if flip {
        mesh.indices.extend_from_slice(&[base, base + 2, base + 1]);
    } else {
        mesh.indices.extend_from_slice(&[base, base + 1, base + 2]);
    }
}

/// Adds an axis-aligned hard-edged box using per-face vertices/normals.
fn push_box(mesh: &mut Mesh, min: Vec3, max: Vec3) {
    let center = (min + max) * 0.5;
    let half = (max - min) * 0.5;
    const FACE_UVS: [Vec2; 4] = [
        Vec2::new(0.0, 1.0),
        Vec2::new(1.0, 1.0),
        Vec2::new(1.0, 0.0),
        Vec2::new(0.0, 0.0),
    ];
    for axis in 0..3 {
        for sign in [-1.0_f32, 1.0_f32] {
            let normal = axis_unit(axis) * sign;
            let u_axis = (axis + 1) % 3;
            let v_axis = (axis + 2) % 3;
            let u = axis_unit(u_axis);
            let v = normal.cross(u);
            let face_center = center + normal * axis_value(half, axis);
            let u_extent = axis_value(half, u_axis);
            let v_extent = axis_value(half, v_axis);
            let p0 = face_center - u * u_extent - v * v_extent;
            let p1 = face_center + u * u_extent - v * v_extent;
            let p2 = face_center + u * u_extent + v * v_extent;
            let p3 = face_center - u * u_extent + v * v_extent;
            push_quad_oriented(mesh, [p0, p1, p2, p3], normal, FACE_UVS);
        }
    }
}

fn shelf_inner_metrics() -> (f32, f32, f32, f32, f32) {
    let inner_width = SHELF_FRAME_WIDTH - SHELF_BOARD_THICKNESS * 2.0;
    let inner_height = SHELF_FRAME_HEIGHT - SHELF_BOARD_THICKNESS * 2.0;
    let cell_width = (inner_width - SHELF_BOARD_THICKNESS * (SHELF_COLUMNS as f32 - 1.0))
        / SHELF_COLUMNS as f32;
    let cell_height = (inner_height - SHELF_BOARD_THICKNESS * (SHELF_ROWS as f32 - 1.0))
        / SHELF_ROWS as f32;
    let inner_depth = SHELF_FRAME_DEPTH - SHELF_BACK_THICKNESS;
    (inner_width, inner_height, cell_width, cell_height, inner_depth)
}

/// Builds the warm-wood L2 shelf frame: outer frame, back panel and a
/// 5-column x 6-row grid of dividers/shelves.
pub fn build_shelf_frame_mesh() -> Mesh {
    let width = SHELF_FRAME_WIDTH;
    let height = SHELF_FRAME_HEIGHT;
    let depth = SHELF_FRAME_DEPTH;
    let board = SHELF_BOARD_THICKNESS;
    let back = SHELF_BACK_THICKNESS;
    let half_width = width * 0.5;
    let half_depth = depth * 0.5;
    let (inner_width, inner_height, cell_width, cell_height, inner_depth) =
        shelf_inner_metrics();
    let inner_z_center = back * 0.5;

    let mut mesh = Mesh::new(Vec::new(), Vec::new());
    let mut add_box = |cx: f32, cy: f32, cz: f32, sx: f32, sy: f32, sz: f32| {
        let half = Vec3::new(sx * 0.5, sy * 0.5, sz * 0.5);
        let center = Vec3::new(cx, cy, cz);
        push_box(&mut mesh, center - half, center + half);
    };

    // Outer frame sides.
    let side_x = half_width - board * 0.5;
    add_box(-side_x, height * 0.5, 0.0, board, height, depth);
    add_box(side_x, height * 0.5, 0.0, board, height, depth);
    // Top and bottom boards between the sides.
    add_box(0.0, board * 0.5, 0.0, inner_width, board, depth);
    add_box(0.0, height - board * 0.5, 0.0, inner_width, board, depth);
    // Back panel recessed behind the shelf cavities.
    add_box(
        0.0,
        height * 0.5,
        -half_depth + back * 0.5,
        inner_width,
        inner_height,
        back,
    );

    // Four full-height vertical dividers partition the frame into 5 columns.
    for divider_index in 0..SHELF_COLUMNS.saturating_sub(1) {
        let divider_center_x = -inner_width * 0.5
            + (divider_index + 1) as f32 * cell_width
            + (divider_index as f32 + 0.5) * board;
        add_box(
            divider_center_x,
            height * 0.5,
            inner_z_center,
            board,
            inner_height,
            inner_depth,
        );
    }

    // Five segmented horizontal shelf boards create 6 book tiers per column.
    for row in 0..SHELF_ROWS.saturating_sub(1) {
        let shelf_center_y =
            board + (row + 1) as f32 * cell_height + (row as f32 + 0.5) * board;
        for column in 0..SHELF_COLUMNS {
            let cell_center_x = -inner_width * 0.5
                + column as f32 * (cell_width + board)
                + cell_width * 0.5;
            add_box(
                cell_center_x,
                shelf_center_y,
                inner_z_center,
                cell_width,
                board,
                inner_depth,
            );
        }
    }

    mesh
}

/// Clear interior bounds of one 5x6 shelf cell, useful for spine placement.
pub fn shelf_cell_bounds(column: usize, row: usize) -> Option<Aabb> {
    if column >= SHELF_COLUMNS || row >= SHELF_ROWS {
        return None;
    }
    let board = SHELF_BOARD_THICKNESS;
    let back = SHELF_BACK_THICKNESS;
    let half_depth = SHELF_FRAME_DEPTH * 0.5;
    let (inner_width, _inner_height, cell_width, cell_height, _inner_depth) =
        shelf_inner_metrics();
    let min_x = -inner_width * 0.5 + column as f32 * (cell_width + board);
    let min_y = board + row as f32 * (cell_height + board);
    Some(Aabb::new(
        Vec3::new(min_x, min_y, -half_depth + back),
        Vec3::new(
            min_x + cell_width,
            min_y + cell_height,
            half_depth,
        ),
    ))
}

/// Builds the unit (1x1x1, centered) book spine cube with beveled edges.
/// The +Z face carries the texture-friendly spine UVs (upright, full 0..1).
pub fn build_book_spine_mesh() -> Mesh {
    const FACE_UVS: [Vec2; 4] = [
        Vec2::new(0.0, 1.0),
        Vec2::new(1.0, 1.0),
        Vec2::new(1.0, 0.0),
        Vec2::new(0.0, 0.0),
    ];
    const EDGE_UVS: [Vec2; 4] = [
        Vec2::new(0.0, 1.0),
        Vec2::new(1.0, 1.0),
        Vec2::new(1.0, 0.0),
        Vec2::new(0.0, 0.0),
    ];
    const CORNER_UVS: [Vec2; 3] = [
        Vec2::new(0.5, 0.0),
        Vec2::new(1.0, 1.0),
        Vec2::new(0.0, 1.0),
    ];

    let half = Vec3::splat(0.5);
    let bevel = BOOK_SPINE_BEVEL;
    let inner = half - Vec3::splat(bevel);
    let mut mesh = Mesh::new(Vec::new(), Vec::new());

    // Six inset flat faces.
    for axis in 0..3 {
        for sign in [-1.0_f32, 1.0_f32] {
            let normal = axis_unit(axis) * sign;
            let u_axis = (axis + 1) % 3;
            let v_axis = (axis + 2) % 3;
            let u = axis_unit(u_axis);
            let v = normal.cross(u);
            let face_center = normal * axis_value(half, axis);
            let u_extent = axis_value(inner, u_axis);
            let v_extent = axis_value(inner, v_axis);
            let p0 = face_center - u * u_extent - v * v_extent;
            let p1 = face_center + u * u_extent - v * v_extent;
            let p2 = face_center + u * u_extent + v * v_extent;
            let p3 = face_center - u * u_extent + v * v_extent;
            push_quad_oriented(&mut mesh, [p0, p1, p2, p3], normal, FACE_UVS);
        }
    }

    // Twelve edge bevel strips.
    for axis in 0..3 {
        let b_axis = (axis + 1) % 3;
        let c_axis = (axis + 2) % 3;
        for sb in [-1.0_f32, 1.0_f32] {
            for sc in [-1.0_f32, 1.0_f32] {
                let normal_b = axis_unit(b_axis) * sb;
                let normal_c = axis_unit(c_axis) * sc;
                let normal = (normal_b + normal_c).normalize();
                let on_face_b = |along: f32| {
                    let mut p = Vec3::ZERO;
                    set_axis(&mut p, axis, along);
                    set_axis(&mut p, b_axis, sb * axis_value(half, b_axis));
                    set_axis(&mut p, c_axis, sc * axis_value(inner, c_axis));
                    p
                };
                let on_face_c = |along: f32| {
                    let mut p = Vec3::ZERO;
                    set_axis(&mut p, axis, along);
                    set_axis(&mut p, c_axis, sc * axis_value(half, c_axis));
                    set_axis(&mut p, b_axis, sb * axis_value(inner, b_axis));
                    p
                };
                let start = -axis_value(inner, axis);
                let end = axis_value(inner, axis);
                let p0 = on_face_b(start);
                let p1 = on_face_b(end);
                let p2 = on_face_c(end);
                let p3 = on_face_c(start);
                push_quad_oriented(&mut mesh, [p0, p1, p2, p3], normal, EDGE_UVS);
            }
        }
    }

    // Eight corner triangles.
    for sx in [-1.0_f32, 1.0_f32] {
        for sy in [-1.0_f32, 1.0_f32] {
            for sz in [-1.0_f32, 1.0_f32] {
                let px = Vec3::new(sx * half.x, sy * inner.y, sz * inner.z);
                let py = Vec3::new(sx * inner.x, sy * half.y, sz * inner.z);
                let pz = Vec3::new(sx * inner.x, sy * inner.y, sz * half.z);
                let normal = Vec3::new(sx, sy, sz).normalize();
                push_triangle_oriented(
                    &mut mesh,
                    [px, py, pz],
                    normal,
                    CORNER_UVS,
                );
            }
        }
    }

    mesh
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn shelf_frame_mesh_is_valid_and_matches_canonical_dimensions() {
        let mesh = build_shelf_frame_mesh();
        assert_eq!(mesh.validate(), Ok(()));
        let boxes = 5 + (SHELF_COLUMNS - 1) + (SHELF_ROWS - 1) * SHELF_COLUMNS;
        assert_eq!(mesh.triangle_count(), boxes * 12);
        assert_eq!(mesh.vertex_count(), boxes * 24);
        assert_eq!(mesh.indices.len(), mesh.triangle_count() * 3);

        let bounds = mesh.bounds().expect("shelf bounds");
        assert!((bounds.min.x + SHELF_FRAME_WIDTH * 0.5).abs() < 1.0e-4);
        assert!((bounds.max.x - SHELF_FRAME_WIDTH * 0.5).abs() < 1.0e-4);
        assert!(bounds.min.y.abs() < 1.0e-4);
        assert!((bounds.max.y - SHELF_FRAME_HEIGHT).abs() < 1.0e-4);
        assert!((bounds.min.z + SHELF_FRAME_DEPTH * 0.5).abs() < 1.0e-4);
        assert!((bounds.max.z - SHELF_FRAME_DEPTH * 0.5).abs() < 1.0e-4);

        for vertex in &mesh.vertices {
            let uv = vertex.uv();
            assert!((0.0..=1.0).contains(&uv.x));
            assert!((0.0..=1.0).contains(&uv.y));
        }

        let mut centers = HashSet::new();
        for column in 0..SHELF_COLUMNS {
            for row in 0..SHELF_ROWS {
                let cell = shelf_cell_bounds(column, row).expect("valid shelf cell");
                assert!(bounds.contains_aabb(&cell));
                assert!(cell.size().x > 0.05 && cell.size().y > 0.03);
                let center = cell.center();
                let key = (
                    (center.x * 1000.0).round() as i32,
                    (center.y * 1000.0).round() as i32,
                );
                assert!(centers.insert(key), "duplicate cell at {column},{row}");
            }
        }
        assert_eq!(centers.len(), SHELF_COLUMNS * SHELF_ROWS);
        assert!(shelf_cell_bounds(SHELF_COLUMNS, 0).is_none());
        assert!(shelf_cell_bounds(0, SHELF_ROWS).is_none());
    }

    #[test]
    fn book_spine_mesh_is_unit_sized_beveled_and_outward_facing() {
        let mesh = build_book_spine_mesh();
        assert_eq!(mesh.validate(), Ok(()));
        assert_eq!(mesh.triangle_count(), 44);
        assert_eq!(mesh.vertex_count(), 96);

        let bounds = mesh.bounds().expect("spine bounds");
        for axis in [bounds.min, bounds.max] {
            assert!((axis.x.abs() - 0.5).abs() < 1.0e-5);
            assert!((axis.y.abs() - 0.5).abs() < 1.0e-5);
            assert!((axis.z.abs() - 0.5).abs() < 1.0e-5);
        }

        let inner = 0.5 - BOOK_SPINE_BEVEL;
        let front_vertices: Vec<&MeshVertex> = mesh
            .vertices
            .iter()
            .filter(|vertex| vertex.normal() == Vec3::Z)
            .collect();
        assert_eq!(front_vertices.len(), 4);
        for vertex in &front_vertices {
            let p = vertex.position();
            let uv = vertex.uv();
            assert!((p.z - 0.5).abs() < 1.0e-5);
            assert!(p.x.abs() <= inner + 1.0e-5 && p.y.abs() <= inner + 1.0e-5);
            assert!((0.0..=1.0).contains(&uv.x) && (0.0..=1.0).contains(&uv.y));
            if p.x < 0.0 && p.y < 0.0 {
                assert_eq!(uv, Vec2::new(0.0, 1.0), "bottom-left upright UV");
            } else if p.x > 0.0 && p.y < 0.0 {
                assert_eq!(uv, Vec2::new(1.0, 1.0), "bottom-right upright UV");
            } else if p.x > 0.0 && p.y > 0.0 {
                assert_eq!(uv, Vec2::new(1.0, 0.0), "top-right upright UV");
            } else {
                assert_eq!(uv, Vec2::new(0.0, 0.0), "top-left upright UV");
            }
        }

        let mut bevel_normals = 0usize;
        for vertex in &mesh.vertices {
            let n = vertex.normal();
            let non_zero_axes = [n.x, n.y, n.z]
                .iter()
                .filter(|component| component.abs() > 1.0e-4)
                .count();
            if non_zero_axes >= 2 {
                bevel_normals += 1;
            }
        }
        assert!(bevel_normals > 0, "spine must carry chamfer normals");

        for triangle in mesh.indices.chunks_exact(3) {
            let p0 = mesh.vertices[triangle[0] as usize].position();
            let p1 = mesh.vertices[triangle[1] as usize].position();
            let p2 = mesh.vertices[triangle[2] as usize].position();
            let n0 = mesh.vertices[triangle[0] as usize].normal();
            let geometric = (p1 - p0).cross(p2 - p0);
            assert!(geometric.length_squared() > 1.0e-10);
            assert!(
                geometric.dot(n0) > 0.0,
                "triangle winding disagrees with outward normal"
            );
        }
    }

    #[test]
    fn vertex_layout_is_packed_for_wgpu_buffers() {
        assert_eq!(size_of::<MeshVertex>(), 32);
        let layout = MeshVertex::layout();
        assert_eq!(layout.array_stride, 32);
        assert_eq!(layout.attributes.len(), 3);
        assert_eq!(layout.attributes[0].offset, 0);
        assert_eq!(layout.attributes[1].offset, 12);
        assert_eq!(layout.attributes[2].offset, 24);

        let mut broken = build_book_spine_mesh();
        broken.vertices[0].normal = [0.0, 0.0, 0.0];
        assert!(matches!(
            broken.validate(),
            Err(MeshError::NonUnitNormal { vertex: 0, .. })
        ));
        let mut degenerate = build_book_spine_mesh();
        degenerate.vertices[1].position = degenerate.vertices[0].position;
        degenerate.vertices[2].position = degenerate.vertices[0].position;
        assert!(matches!(
            degenerate.validate(),
            Err(MeshError::DegenerateTriangle { .. })
        ));
    }
}


