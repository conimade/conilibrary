//! GPU-instanced L2 book spine renderer (T13).
//!
//! Every visible book is packed into one contiguous instance buffer and issued
//! as a single `draw_indexed` call using the beveled unit spine mesh from
//! `mesh.rs`. CPU frustum culling happens before upload so only visible spines
//! consume instance storage and vertex shading bandwidth.

use std::mem::size_of;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3, Vec4};
use vplib_scene::{Aabb, Zone};

use crate::material_cache::LibraryMaterials;
use crate::mesh::{build_book_spine_mesh, Mesh, MeshVertex};
use crate::pbr::{GpuPbrMaterials, PbrMaterialError};

/// Bit 0: reading state — draws the red/gold bookmark ribbon at the spine top.
pub const SPINE_FLAG_READING_RIBBON: u32 = 1 << 0;
/// Bit 1: finished state — adds the golden bottom glow.
pub const SPINE_FLAG_READ_GLOW: u32 = 1 << 1;
/// Bit 2: search hit — pulses a bright gold highlight.
pub const SPINE_FLAG_SEARCH_HIGHLIGHT: u32 = 1 << 2;
pub const SPINE_FLAG_ALL: u32 =
    SPINE_FLAG_READING_RIBBON | SPINE_FLAG_READ_GLOW | SPINE_FLAG_SEARCH_HIGHLIGHT;

/// Initial GPU instance capacity before dynamically growing for larger shelves.
pub const DEFAULT_INSTANCE_CAPACITY: u32 = 512;

/// Target frame rate used to validate the instanced spine render path.
pub const MIN_TARGET_FPS: u32 = 50;
/// Maximum draw calls allowed for one complete frame of the L2 library.
pub const MAX_FRAME_DRAW_CALLS: u32 = 15;

/// 21 fixed category spine colours in sRGB, grouped by the five zone hues.
/// Each category keeps its zone identity while remaining visually distinct.
pub const CATEGORY_SPINE_COLORS_SRGB: [[u8; 3]; vplib_scene::CATEGORY_COUNT] = [
    [194, 101, 24],
    [214, 126, 35],
    [178, 88, 31],
    [224, 143, 52],
    [37, 99, 235],
    [46, 122, 232],
    [29, 78, 216],
    [65, 132, 244],
    [22, 163, 74],
    [34, 180, 92],
    [21, 143, 74],
    [56, 190, 112],
    [124, 58, 237],
    [140, 78, 238],
    [108, 48, 214],
    [156, 98, 240],
    [219, 39, 119],
    [228, 64, 138],
    [204, 38, 108],
    [236, 92, 158],
    [217, 58, 130],
];

/// Per-book GPU instance data shared with `book_spine.wgsl`.
///
/// `scale = [width, height, thickness]` scales the unit spine cube's X/Y/Z
/// axes before the world matrix is applied. `color` is linear RGBA.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct SpineInstanceRaw {
    pub model: [[f32; 4]; 4],
    pub scale: [f32; 4],
    pub color: [f32; 4],
    pub atlas_uv_offset: [f32; 2],
    pub flags: u32,
    /// Cover-atlas cell index `0..=3` (old leather, smooth calf, silk velvet,
    /// velour) selecting which quadrant of the 2x2 PBR cover atlas is sampled.
    pub material_id: u32,
}

impl SpineInstanceRaw {
    pub fn new(
        model: Mat4,
        scale: Vec3,
        color_rgba: [f32; 4],
        atlas_uv_offset: [f32; 2],
        flags: u32,
    ) -> Self {
        Self {
            model: model.to_cols_array_2d(),
            scale: [scale.x, scale.y, scale.z, 1.0],
            color: color_rgba,
            atlas_uv_offset,
            flags: flags & SPINE_FLAG_ALL,
            material_id: 0,
        }
    }

    /// Assigns the cover-atlas material cell (`0..=3`) sampled on the spine.
    pub fn with_material_id(mut self, material_id: u32) -> Self {
        self.material_id = material_id & 0b11;
        self
    }

    pub fn model_matrix(&self) -> Mat4 {
        Mat4::from_cols_array_2d(&self.model)
    }

    pub fn scale_vec3(&self) -> Vec3 {
        Vec3::new(self.scale[0], self.scale[1], self.scale[2])
    }

    pub fn has_flag(&self, flag: u32) -> bool {
        self.flags & flag != 0
    }

    /// World-space AABB enclosing the transformed beveled unit cube.
    pub fn world_aabb(&self) -> Aabb {
        let model = self.model_matrix();
        let center = model.transform_point3(Vec3::ZERO);
        let scale = self.scale_vec3().abs();
        let half_extent = model.x_axis.truncate().abs() * (scale.x * 0.5)
            + model.y_axis.truncate().abs() * (scale.y * 0.5)
            + model.z_axis.truncate().abs() * (scale.z * 0.5);
        Aabb::new(center - half_extent, center + half_extent)
    }

    /// Instance step-mode vertex layout; locations continue after the mesh's
    /// position/normal/UV locations 0..=2.
    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: [wgpu::VertexAttribute; 9] = wgpu::vertex_attr_array![
            3 => Float32x4,
            4 => Float32x4,
            5 => Float32x4,
            6 => Float32x4,
            7 => Float32x4,
            8 => Float32x4,
            9 => Float32x2,
            10 => Uint32,
            11 => Uint32
        ];
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &ATTRIBUTES,
        }
    }

    pub fn as_bytes(&self) -> &[u8] {
        bytemuck::bytes_of(self)
    }
}

pub fn srgb_channel_to_linear(channel: u8) -> f32 {
    let value = f32::from(channel) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

pub fn srgb_u8_to_linear_rgba(rgb: [u8; 3]) -> [f32; 4] {
    [
        srgb_channel_to_linear(rgb[0]),
        srgb_channel_to_linear(rgb[1]),
        srgb_channel_to_linear(rgb[2]),
        1.0,
    ]
}

pub fn srgb_hex_to_linear_rgba(hex: &str) -> Option<[f32; 4]> {
    let hex = hex.trim_start_matches('#');
    if hex.len() != 6 {
        return None;
    }
    let parse = |range: std::ops::Range<usize>| u8::from_str_radix(&hex[range], 16).ok();
    Some(srgb_u8_to_linear_rgba([
        parse(0..2)?,
        parse(2..4)?,
        parse(4..6)?,
    ]))
}

/// Converts one of the five fixed zone colours into linear RGBA for instances.
pub fn zone_color_linear(zone: Zone) -> [f32; 4] {
    srgb_hex_to_linear_rgba(zone.color_hex()).expect("zone colours are valid #RRGGBB hex")
}

/// Converts a 1-based category id (1..=21) into its linear RGBA spine colour.
pub fn category_spine_color_linear(category_id: u32) -> Option<[f32; 4]> {
    let index = usize::try_from(category_id.checked_sub(1)?).ok()?;
    CATEGORY_SPINE_COLORS_SRGB
        .get(index)
        .map(|rgb| srgb_u8_to_linear_rgba(*rgb))
}

fn next_instance_capacity(current: u32, needed: u32) -> u32 {
    if needed <= current {
        current
    } else {
        needed
            .next_power_of_two()
            .max(DEFAULT_INSTANCE_CAPACITY)
            .max(1)
    }
}

/// View frustum extracted from the row planes of a view-projection matrix.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frustum {
    planes: [Vec4; 6],
}

impl Frustum {
    pub fn from_view_projection(view_projection: Mat4) -> Self {
        let r0 = Vec4::new(
            view_projection.x_axis.x,
            view_projection.y_axis.x,
            view_projection.z_axis.x,
            view_projection.w_axis.x,
        );
        let r1 = Vec4::new(
            view_projection.x_axis.y,
            view_projection.y_axis.y,
            view_projection.z_axis.y,
            view_projection.w_axis.y,
        );
        let r2 = Vec4::new(
            view_projection.x_axis.z,
            view_projection.y_axis.z,
            view_projection.z_axis.z,
            view_projection.w_axis.z,
        );
        let r3 = Vec4::new(
            view_projection.x_axis.w,
            view_projection.y_axis.w,
            view_projection.z_axis.w,
            view_projection.w_axis.w,
        );
        let raw = [
            r3 + r0, // left
            r3 - r0, // right
            r3 + r1, // bottom
            r3 - r1, // top
            r2,      // near (depth 0..1)
            r3 - r2, // far
        ];
        let mut planes = [Vec4::ZERO; 6];
        for (plane, source) in planes.iter_mut().zip(raw) {
            let length = Vec3::new(source.x, source.y, source.z).length();
            if length > 1.0e-8 && length.is_finite() {
                *plane = source / length;
            } else {
                *plane = Vec4::ZERO;
            }
        }
        Self { planes }
    }

    pub fn intersects_aabb(&self, aabb: &Aabb) -> bool {
        for plane in &self.planes {
            if plane.truncate().length_squared() <= 1.0e-12 {
                continue;
            }
            let x = if plane.x >= 0.0 { aabb.max.x } else { aabb.min.x };
            let y = if plane.y >= 0.0 { aabb.max.y } else { aabb.min.y };
            let z = if plane.z >= 0.0 { aabb.max.z } else { aabb.min.z };
            if plane.x * x + plane.y * y + plane.z * z + plane.w < 0.0 {
                return false;
            }
        }
        true
    }

    pub fn intersects_sphere(&self, center: Vec3, radius: f32) -> bool {
        if !radius.is_finite() || radius < 0.0 {
            return false;
        }
        for plane in &self.planes {
            if plane.truncate().length_squared() <= 1.0e-12 {
                continue;
            }
            let distance =
                plane.x * center.x + plane.y * center.y + plane.z * center.z + plane.w;
            if distance < -radius {
                return false;
            }
        }
        true
    }
}

/// CPU-side collection of book spine instances plus per-frame visible subset.
#[derive(Debug, Clone, Default)]
pub struct SpineBatch {
    instances: Vec<SpineInstanceRaw>,
    visible: Vec<SpineInstanceRaw>,
}

impl SpineBatch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(instance_capacity: usize, visible_capacity: usize) -> Self {
        Self {
            instances: Vec::with_capacity(instance_capacity),
            visible: Vec::with_capacity(visible_capacity),
        }
    }

    pub fn from_instances(instances: Vec<SpineInstanceRaw>) -> Self {
        Self {
            visible: Vec::with_capacity(instances.len()),
            instances,
        }
    }

    pub fn instances(&self) -> &[SpineInstanceRaw] {
        &self.instances
    }

    pub fn visible_instances(&self) -> &[SpineInstanceRaw] {
        &self.visible
    }

    pub fn len(&self) -> usize {
        self.instances.len()
    }

    pub fn visible_count(&self) -> usize {
        self.visible.len()
    }

    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }

    pub fn push(&mut self, instance: SpineInstanceRaw) {
        self.instances.push(instance);
    }

    pub fn extend(&mut self, instances: impl IntoIterator<Item = SpineInstanceRaw>) {
        self.instances.extend(instances);
    }

    pub fn clear(&mut self) {
        self.instances.clear();
        self.visible.clear();
    }

    /// Culls instances against `view_projection`, returning visible count.
    pub fn cull(&mut self, view_projection: Mat4) -> usize {
        let frustum = Frustum::from_view_projection(view_projection);
        self.cull_with_frustum(&frustum)
    }

    pub fn cull_with_frustum(&mut self, frustum: &Frustum) -> usize {
        self.visible.clear();
        for instance in &self.instances {
            if frustum.intersects_aabb(&instance.world_aabb()) {
                self.visible.push(*instance);
            }
        }
        self.visible.len()
    }

    /// One draw call covers the entire visible batch (or zero when empty).
    pub fn draw_call_count(&self) -> u32 {
        u32::from(!self.visible.is_empty())
    }

    pub fn visible_bytes(&self) -> &[u8] {
        bytemuck::cast_slice(&self.visible)
    }

    pub fn raw_bytes(&self) -> &[u8] {
        bytemuck::cast_slice(&self.instances)
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct SpineUniforms {
    view_proj: [[f32; 4]; 4],
    camera_position: [f32; 4],
    time_info: [f32; 4],
}

/// GPU resources for the single-draw-call book spine instancing pass.
pub struct SpineRenderPass {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniform_buffer: wgpu::Buffer,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_count: u32,
    instance_buffer: wgpu::Buffer,
    instance_capacity: u32,
    uploaded_instances: u32,
    draw_calls: u32,
    pbr: GpuPbrMaterials,
    target_is_srgb: bool,
}

impl SpineRenderPass {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_format: wgpu::TextureFormat,
    ) -> Self {
        Self::with_capacity(device, queue, target_format, DEFAULT_INSTANCE_CAPACITY)
    }

    pub fn with_capacity(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_format: wgpu::TextureFormat,
        instance_capacity: u32,
    ) -> Self {
        use wgpu::util::DeviceExt;

        let mesh: Mesh = build_book_spine_mesh();
        assert!(
            !mesh.is_empty() && mesh.indices.len() % 3 == 0,
            "book spine mesh must be a non-empty triangle list"
        );
        let index_count = mesh.indices.len() as u32;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("book-spine-instancing-shader"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../shaders/book_spine.wgsl").into(),
            ),
        });

        let bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("book-spine-bind-group-layout"),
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
            });
        let pbr = GpuPbrMaterials::default_fallback(device, queue);
        let pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("book-spine-pipeline-layout"),
                bind_group_layouts: &[&bind_group_layout, pbr.layout()],
                push_constant_ranges: &[],
            });

        let vertex_layouts = [MeshVertex::layout(), SpineInstanceRaw::layout()];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("book-spine-instancing-pipeline"),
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
                cull_mode: Some(wgpu::Face::Back),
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
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("book-spine-vertices"),
            contents: bytemuck::cast_slice(&mesh.vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("book-spine-indices"),
            contents: bytemuck::cast_slice(&mesh.indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("book-spine-uniforms"),
            size: size_of::<SpineUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("book-spine-bind-group"),
            layout: &bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let instance_capacity = instance_capacity.max(1);
        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("book-spine-instances"),
            size: u64::from(instance_capacity) * size_of::<SpineInstanceRaw>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        log::info!(
            "Book spine instancing pass ready: vertices={} indices={} instance_capacity={} format={:?}",
            mesh.vertex_count(),
            index_count,
            instance_capacity,
            target_format
        );

        Self {
            pipeline,
            bind_group,
            uniform_buffer,
            vertex_buffer,
            index_buffer,
            index_count,
            instance_buffer,
            instance_capacity,
            uploaded_instances: 0,
            draw_calls: 0,
            target_is_srgb: target_format.is_srgb(),
            pbr,
        }
    }

    /// Replaces the 1x1 fallback textures with the baked PBR material set.
    pub fn set_library_materials(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        materials: &LibraryMaterials,
    ) -> Result<(), PbrMaterialError> {
        self.pbr.replace_with_library(device, queue, materials)
    }

    /// Uploads the view-projection/camera/time uniforms for this frame.
    pub fn update_frame_uniforms(
        &self,
        queue: &wgpu::Queue,
        view_projection: Mat4,
        camera_position: Vec3,
        time_seconds: f32,
    ) {
        let uniforms = SpineUniforms {
            view_proj: view_projection.to_cols_array_2d(),
            camera_position: [
                camera_position.x,
                camera_position.y,
                camera_position.z,
                1.0,
            ],
            time_info: [
                time_seconds,
                if self.target_is_srgb { 1.0 } else { 0.0 },
                0.0,
                0.0,
            ],
        };
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));
    }

    /// Uploads the culled visible batch, growing the GPU instance buffer when
    /// needed. Returns the uploaded instance count.
    pub fn upload_visible(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        batch: &SpineBatch,
    ) -> usize {
        self.upload_instances(device, queue, batch.visible_instances())
    }

    pub fn upload_instances(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        instances: &[SpineInstanceRaw],
    ) -> usize {
        let needed = u32::try_from(instances.len()).unwrap_or(u32::MAX);
        let grown = next_instance_capacity(self.instance_capacity, needed);
        if grown != self.instance_capacity {
            self.instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("book-spine-instances"),
                size: u64::from(grown) * size_of::<SpineInstanceRaw>() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.instance_capacity = grown;
        }
        if needed > 0 {
            queue.write_buffer(
                &self.instance_buffer,
                0,
                bytemuck::cast_slice(instances),
            );
        }
        self.uploaded_instances = needed;
        self.draw_calls = u32::from(needed > 0);
        instances.len()
    }

    /// Issues the single indexed instanced draw call for all visible spines.
    pub fn render(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.uploaded_instances == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_bind_group(1, self.pbr.bind_group(), &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..self.index_count, 0, 0..self.uploaded_instances);
    }

    pub fn index_count(&self) -> u32 {
        self.index_count
    }

    pub fn triangle_count(&self) -> u32 {
        self.index_count / 3
    }

    pub fn instance_capacity(&self) -> u32 {
        self.instance_capacity
    }

    pub fn uploaded_instances(&self) -> u32 {
        self.uploaded_instances
    }

    pub fn draw_calls(&self) -> u32 {
        self.draw_calls
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::mem::size_of;

    use glam::{Quat, Vec3};
    use vplib_scene::{shelf_view_pose, LibraryTopology};

    fn mock_instance(index: usize, center: Vec3, basis: Mat4) -> SpineInstanceRaw {
        let category_id = (index % vplib_scene::CATEGORY_COUNT) as u32 + 1;
        let color = category_spine_color_linear(category_id).expect("valid category colour");
        let model = Mat4::from_translation(center) * basis;
        let mut flags = 0;
        if index % 7 == 0 {
            flags |= SPINE_FLAG_READING_RIBBON;
        }
        if index % 11 == 0 {
            flags |= SPINE_FLAG_READ_GLOW;
        }
        if index % 23 == 0 {
            flags |= SPINE_FLAG_SEARCH_HIGHLIGHT;
        }
        SpineInstanceRaw::new(
            model,
            Vec3::new(0.02, 0.026, 0.03),
            color,
            [0.0, 0.0],
            flags,
        )
    }

    fn build_five_thousand_visible_books(aspect: f32) -> (SpineBatch, Mat4, Vec3) {
        let topology = LibraryTopology::generate_l1();
        let group = topology.shelf_for_category(13).expect("category 13 shelf");
        let pose = shelf_view_pose(group, aspect);
        let view_projection = pose.view_projection(aspect);
        let front = (pose.eye - pose.target).normalize();
        let right = Vec3::Y.cross(front).normalize();
        let up = front.cross(right).normalize();
        let basis = Mat4::from_cols(
            right.extend(0.0),
            up.extend(0.0),
            front.extend(0.0),
            Vec3::ZERO.extend(1.0),
        );

        let columns = 100usize;
        let rows = 50usize;
        let mut instances = Vec::with_capacity(columns * rows);
        for row in 0..rows {
            for column in 0..columns {
                let index = row * columns + column;
                let offset_x = (column as f32 - (columns as f32 - 1.0) * 0.5) * 0.024;
                let offset_y = (row as f32 - (rows as f32 - 1.0) * 0.5) * 0.024;
                let center = pose.target + right * offset_x + up * offset_y;
                instances.push(mock_instance(index, center, basis));
            }
        }
        let batch = SpineBatch::from_instances(instances);
        (batch, view_projection, pose.eye)
    }

    #[test]
    fn instance_struct_layout_matches_shader_locations_and_flags() {
        assert_eq!(size_of::<SpineInstanceRaw>(), 112);
        let layout = SpineInstanceRaw::layout();
        assert_eq!(layout.array_stride, 112);
        assert_eq!(layout.step_mode, wgpu::VertexStepMode::Instance);
        let offsets: Vec<u64> = layout.attributes.iter().map(|a| a.offset).collect();
        assert_eq!(offsets, vec![0, 16, 32, 48, 64, 80, 96, 104, 108]);
        let locations: Vec<u32> = layout.attributes.iter().map(|a| a.shader_location).collect();
        assert_eq!(locations, vec![3, 4, 5, 6, 7, 8, 9, 10, 11]);

        let model = Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0));
        let instance = SpineInstanceRaw::new(
            model,
            Vec3::new(0.018, 0.24, 0.05),
            [0.2, 0.4, 0.6, 1.0],
            [0.25, 0.5],
            0xffff_ffff,
        );
        assert_eq!(instance.flags, SPINE_FLAG_ALL);
        assert_eq!(instance.atlas_uv_offset, [0.25, 0.5]);
        assert_eq!(instance.color, [0.2, 0.4, 0.6, 1.0]);
        assert_eq!(instance.scale, [0.018, 0.24, 0.05, 1.0]);
        assert_eq!(instance.model_matrix(), model);
        assert_eq!(instance.scale_vec3(), Vec3::new(0.018, 0.24, 0.05));
        assert!(instance.has_flag(SPINE_FLAG_READING_RIBBON));
        assert!(instance.has_flag(SPINE_FLAG_READ_GLOW));
        assert!(instance.has_flag(SPINE_FLAG_SEARCH_HIGHLIGHT));
        assert_eq!(instance.material_id, 0);
        let velour = instance.with_material_id(3);
        assert_eq!(velour.material_id, 3);
        assert_eq!(velour.with_material_id(7).material_id, 3);
    }

    #[test]
    fn all_21_categories_have_unique_finite_linear_colors() {
        assert_eq!(CATEGORY_SPINE_COLORS_SRGB.len(), 21);
        let mut unique = HashSet::new();
        for category_id in 1..=21u32 {
            let color = category_spine_color_linear(category_id).expect("category colour");
            assert!(color.iter().all(|channel| channel.is_finite()));
            assert!((0.0..=1.0).contains(&color[0]));
            assert!((0.0..=1.0).contains(&color[1]));
            assert!((0.0..=1.0).contains(&color[2]));
            assert_eq!(color[3], 1.0);
            let bits = [
                color[0].to_bits(),
                color[1].to_bits(),
                color[2].to_bits(),
            ];
            assert!(unique.insert(bits), "duplicate category colour {category_id}");
        }
        assert_eq!(unique.len(), 21);
        assert!(category_spine_color_linear(0).is_none());
        assert!(category_spine_color_linear(22).is_none());
        assert!(zone_color_linear(Zone::A).iter().all(|v| v.is_finite()));
    }

    #[test]
    fn world_aabb_tracks_translation_rotation_and_scale() {
        let translation = Vec3::new(2.0, 1.5, -4.0);
        let rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let model = Mat4::from_rotation_translation(rotation, translation);
        let instance = SpineInstanceRaw::new(
            model,
            Vec3::new(0.2, 0.8, 0.4),
            [1.0, 1.0, 1.0, 1.0],
            [0.0, 0.0],
            0,
        );
        let bounds = instance.world_aabb();
        assert!(bounds.center().distance(translation) < 1.0e-5);
        assert!((bounds.size().x - 0.4).abs() < 1.0e-5);
        assert!((bounds.size().y - 0.8).abs() < 1.0e-5);
        assert!((bounds.size().z - 0.2).abs() < 1.0e-5);
    }

    #[test]
    fn frustum_rejects_books_behind_and_far_outside_the_camera() {
        let topology = LibraryTopology::generate_l1();
        let group = topology.shelf_for_category(1).expect("category 1 shelf");
        let pose = shelf_view_pose(group, 0.49);
        let vp = pose.view_projection(0.49);
        let frustum = Frustum::from_view_projection(vp);
        let front = (pose.eye - pose.target).normalize();

        let visible = SpineInstanceRaw::new(
            Mat4::from_translation(pose.target),
            Vec3::new(0.3, 0.4, 0.2),
            [1.0; 4],
            [0.0, 0.0],
            0,
        );
        assert!(frustum.intersects_aabb(&visible.world_aabb()));

        let behind = SpineInstanceRaw::new(
            Mat4::from_translation(pose.eye + front * 5.0),
            Vec3::new(0.3, 0.4, 0.2),
            [1.0; 4],
            [0.0, 0.0],
            0,
        );
        assert!(!frustum.intersects_aabb(&behind.world_aabb()));

        let far_left = SpineInstanceRaw::new(
            Mat4::from_translation(pose.target + Vec3::new(500.0, 0.0, 0.0)),
            Vec3::new(0.3, 0.4, 0.2),
            [1.0; 4],
            [0.0, 0.0],
            0,
        );
        assert!(!frustum.intersects_aabb(&far_left.world_aabb()));
        assert!(!frustum.intersects_sphere(Vec3::new(0.0, 0.0, 500.0), 0.5));
        assert!(frustum.intersects_sphere(pose.target, 0.5));
    }

    #[test]
    fn instance_buffer_growth_plans_for_five_thousand_books() {
        assert_eq!(next_instance_capacity(512, 0), 512);
        assert_eq!(next_instance_capacity(512, 512), 512);
        assert_eq!(next_instance_capacity(512, 513), 1024);
        assert_eq!(next_instance_capacity(512, 5000), 8192);
        assert_eq!(next_instance_capacity(8192, 5000), 8192);
        assert_eq!(next_instance_capacity(512, 10_000), 16_384);
    }

    #[test]
    fn five_thousand_books_cull_to_one_draw_call() {
        let (mut batch, view_projection, eye) = build_five_thousand_visible_books(0.49);
        assert_eq!(batch.len(), 5000);
        assert_eq!(batch.visible_count(), 0);
        assert_eq!(batch.draw_call_count(), 0);

        let visible = batch.cull(view_projection);
        assert_eq!(visible, 5000, "all mock books must sit inside the L2 frustum");
        assert_eq!(batch.visible_count(), 5000);
        assert_eq!(
            batch.draw_call_count(),
            1,
            "one instanced draw call must cover the entire visible shelf set"
        );
        assert!(batch.draw_call_count() < MAX_FRAME_DRAW_CALLS);
        assert_eq!(
            batch.visible_bytes().len(),
            5000 * size_of::<SpineInstanceRaw>()
        );
        assert!(eye.is_finite());
        assert!(MIN_TARGET_FPS >= 50);
    }

    #[test]
    fn culling_only_uploads_visible_subset_of_a_mixed_library() {
        let topology = LibraryTopology::generate_l1();
        let group = topology.shelf_for_category(9).expect("category 9 shelf");
        let pose = shelf_view_pose(group, 1.0);
        let vp = pose.view_projection(1.0);
        let mut instances = Vec::new();
        for row in 0..25 {
            for column in 0..40 {
                let offset_x = (column as f32 - 19.5) * 0.04;
                let offset_y = (row as f32 - 12.0) * 0.04;
                let center = pose.target + Vec3::new(offset_x, offset_y, 0.0);
                instances.push(mock_instance(
                    row * 40 + column,
                    center,
                    Mat4::IDENTITY,
                ));
            }
        }
        // Add 1000 out-of-view instances far behind the L2 camera.
        let behind = (pose.eye - pose.target).normalize() * 80.0;
        for index in 0..1000 {
            let center = pose.eye + behind + Vec3::new(index as f32 * 0.01, 0.0, 0.0);
            instances.push(mock_instance(index, center, Mat4::IDENTITY));
        }
        let mut batch = SpineBatch::from_instances(instances);
        assert_eq!(batch.len(), 2000);
        let visible = batch.cull(vp);
        assert!(visible > 0);
        assert!(visible < batch.len());
        assert_eq!(batch.visible_count(), visible);
        assert_eq!(batch.draw_call_count(), 1);
        assert!(batch.visible_bytes().len() < batch.raw_bytes().len());

        batch.clear();
        assert!(batch.is_empty());
        assert_eq!(batch.visible_count(), 0);
        assert_eq!(batch.draw_call_count(), 0);
    }
}


