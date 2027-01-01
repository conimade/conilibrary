//! Desktop 3D L1/L2 library scene pass.
//!
//! Reuses `vplib_renderer::L1Pass` (the same overview geometry, category
//! labels and gold highlight used on Android) and renders it into the desktop
//! [`crate::gpu_host::GpuHost`] swapchain before the egui overlay is drawn.

use vplib_renderer::L1Pass;
use vplib_scene::{HitTarget, LibraryTopology};

/// Depth format shared with [`L1Pass`]'s pipelines.
pub const SCENE_DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Owns the GPU resources needed to draw the 3D library scene.
pub struct ScenePass {
    l1: L1Pass,
    #[allow(dead_code)]
    depth_texture: wgpu::Texture,
    depth_view: wgpu::TextureView,
    width: u32,
    height: u32,
}

impl ScenePass {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_format: wgpu::TextureFormat,
        topology: &LibraryTopology,
        width: u32,
        height: u32,
    ) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let l1 = L1Pass::new(device, queue, target_format, topology);
        let (depth_texture, depth_view) = create_depth(device, width, height);
        Self {
            l1,
            depth_texture,
            depth_view,
            width,
            height,
        }
    }

    /// Recreates the depth attachment when the swapchain extent changes.
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let width = width.max(1);
        let height = height.max(1);
        if self.width == width && self.height == height {
            return;
        }
        let (depth_texture, depth_view) = create_depth(device, width, height);
        self.depth_texture = depth_texture;
        self.depth_view = depth_view;
        self.width = width;
        self.height = height;
    }

    pub fn depth_view(&self) -> &wgpu::TextureView {
        &self.depth_view
    }

    /// Uploads the baked PBR shelf-wood map and swaps it into the L1 pass.
    pub fn set_library_materials(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        materials: &vplib_renderer::LibraryMaterials,
    ) -> Result<(), vplib_renderer::PbrMaterialError> {
        self.l1.set_library_materials(device, queue, materials)
    }

    /// Uploads any streamed shelf geometry / labels delivered since the last
    /// frame. Non-blocking; safe to call every frame.
    pub fn poll_streaming(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.l1.poll_streaming(device, queue);
    }

    /// Updates the camera matrix and selected-shelf highlight for this frame.
    pub fn prepare(
        &mut self,
        queue: &wgpu::Queue,
        topology: &LibraryTopology,
        view_projection: glam::Mat4,
        highlight: Option<HitTarget>,
    ) {
        self.l1.update_view_projection(queue, view_projection);
        self.l1.set_highlight(queue, topology, highlight);
    }

    /// True once all streamed scene stages (shelves + labels) are uploaded.
    pub fn streaming_complete(&self) -> bool {
        self.l1.streaming_complete()
    }

    /// Records the 3D scene draws into an active render pass that has the
    /// depth attachment bound.
    pub fn render(&self, pass: &mut wgpu::RenderPass<'_>) {
        self.l1.render(pass);
    }
}

fn create_depth(device: &wgpu::Device, width: u32, height: u32) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("conilibrary-desktop-scene-depth"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: SCENE_DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}
