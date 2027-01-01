//! T-2205: GPU paper texture cache and appearance uniform binding group.
//!
//! [`PaperTextureManager`] owns at most [`MAX_ACTIVE_PAPER_TEXTURES`] (2)
//! resident `wgpu::Texture` objects with `AddressMode::Repeat` and trilinear
//! mipmapped filtering. Each 512×512 RGBA8 texture with its full mip chain is
//! about 1.33 MB, well under the 4 MB per-texture budget. Least-recently-used
//! textures are dropped when a new material is activated, releasing GPU memory.
//!
//! [`PaperAppearanceUniform`] mirrors the 64-byte `PageMaterialUniform` block
//! read by `page_curl.wgsl`. Slider/color changes only write this uniform
//! buffer in place (`queue.write_buffer`), with no re-layout or re-allocation.

use std::collections::HashMap;
use std::path::Path;

use bytemuck::{Pod, Zeroable};
use vplib_common::config::color_math::ResolvedAppearancePalette;
use vplib_common::config::ReaderAppearanceConfig;

use super::paper_baker::{
    load_or_bake_paper_texture, PaperTextureData, PAPER_TEXTURE_SIZE,
};

/// Maximum number of GPU textures kept resident.
pub const MAX_ACTIVE_PAPER_TEXTURES: usize = 2;

/// Hard per-texture VRAM budget (4 MB).
pub const PAPER_TEXTURE_VRAM_LIMIT_BYTES: u64 = 4 * 1024 * 1024;

/// Byte size of [`PaperAppearanceUniform`] (16-byte aligned uniform block).
pub const PAPER_APPEARANCE_UNIFORM_SIZE: usize = std::mem::size_of::<PaperAppearanceUniform>();

/// Uniform block shared with `page_curl.wgsl`.
///
/// Colors are stored in linear light space so shader blending and texture
/// modulation happen without gamma artifacts. Field layout (64 bytes):
/// `paper_color` (16), `text_color` (16), `secondary_text_color` (16),
/// then `texture_intensity`, `texture_scale`, `page_aspect_ratio`,
/// `is_dark_paper` (16). This maps to `vec4`-padded WGSL `texture_params`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct PaperAppearanceUniform {
    pub paper_color: [f32; 4],
    pub text_color: [f32; 4],
    pub secondary_text_color: [f32; 4],
    pub texture_intensity: f32,
    pub texture_scale: f32,
    pub page_aspect_ratio: f32,
    pub is_dark_paper: f32,
}

impl Default for PaperAppearanceUniform {
    fn default() -> Self {
        Self::from_config(&ReaderAppearanceConfig::default(), 1.0)
    }
}

impl PaperAppearanceUniform {
    /// Build the uniform from the appearance config and page aspect ratio.
    pub fn from_config(config: &ReaderAppearanceConfig, page_aspect_ratio: f32) -> Self {
        let palette = ResolvedAppearancePalette::from_config(config);
        Self::from_palette(&palette, config, page_aspect_ratio)
    }

    /// Build the uniform from a resolved palette and the texture parameters.
    pub fn from_palette(
        palette: &ResolvedAppearancePalette,
        config: &ReaderAppearanceConfig,
        page_aspect_ratio: f32,
    ) -> Self {
        Self {
            paper_color: linear_rgba(palette.paper_linear),
            text_color: linear_rgba(palette.text_linear),
            secondary_text_color: linear_rgba(palette.secondary_text_linear),
            texture_intensity: config.texture_intensity.clamp(0.0, 1.0),
            texture_scale: config.texture_scale.clamp(0.5, 2.0),
            page_aspect_ratio: sanitize_aspect(page_aspect_ratio),
            is_dark_paper: if palette.is_dark_paper { 1.0 } else { 0.0 },
        }
    }

    /// Update the uniform in place from a new config (no allocation).
    pub fn update_from_config(&mut self, config: &ReaderAppearanceConfig, page_aspect_ratio: f32) {
        *self = Self::from_config(config, page_aspect_ratio);
    }

    /// `vec4` texture parameters as read by the shader: `x` intensity,
    /// `y` scale, `z` page aspect ratio, `w` dark-paper flag.
    pub fn texture_params(&self) -> [f32; 4] {
        [
            self.texture_intensity,
            self.texture_scale,
            self.page_aspect_ratio,
            self.is_dark_paper,
        ]
    }

    /// Whether the paper is dark (shader flag set).
    pub fn is_dark(&self) -> bool {
        self.is_dark_paper > 0.5
    }

    /// Raw uniform bytes for `queue.write_buffer`.
    pub fn as_bytes(&self) -> &[u8] {
        bytemuck::bytes_of(self)
    }
}

fn linear_rgba(rgb: [f32; 3]) -> [f32; 4] {
    [rgb[0], rgb[1], rgb[2], 1.0]
}

fn sanitize_aspect(aspect: f32) -> f32 {
    if aspect.is_finite() && aspect > 0.0 {
        aspect
    } else {
        1.0
    }
}

/// Pure LRU bookkeeping over active texture ids (most recent first).
#[derive(Debug, Clone)]
pub struct PaperTextureLru {
    entries: Vec<vplib_common::config::PaperTextureId>,
    capacity: usize,
}

impl PaperTextureLru {
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: Vec::new(),
            capacity: capacity.max(1),
        }
    }

    /// Mark `id` as most recently used. Returns the evicted id when capacity is exceeded.
    pub fn touch(
        &mut self,
        id: vplib_common::config::PaperTextureId,
    ) -> Option<vplib_common::config::PaperTextureId> {
        self.entries.retain(|existing| *existing != id);
        self.entries.insert(0, id);
        if self.entries.len() > self.capacity {
            Some(self.entries.pop().expect("capacity >= 1"))
        } else {
            None
        }
    }

    pub fn remove(&mut self, id: vplib_common::config::PaperTextureId) {
        self.entries.retain(|existing| *existing != id);
    }

    pub fn contains(&self, id: vplib_common::config::PaperTextureId) -> bool {
        self.entries.iter().any(|existing| *existing == id)
    }

    pub fn ids(&self) -> &[vplib_common::config::PaperTextureId] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }
}

impl Default for PaperTextureLru {
    fn default() -> Self {
        Self::new(MAX_ACTIVE_PAPER_TEXTURES)
    }
}

/// One mip level of RGBA8 data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MipLevel {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Full mip map count for a square texture (`1 + floor(log2(size))`).
pub fn mip_level_count(size: u32) -> u32 {
    let size = size.max(1);
    u32::BITS - size.leading_zeros()
}

/// Total VRAM bytes for a square RGBA8 texture with a full mip chain.
pub fn paper_texture_vram_bytes(size: u32) -> u64 {
    let mut total = 0u64;
    let mut dim = size.max(1) as u64;
    loop {
        total += dim * dim * 4;
        if dim == 1 {
            break;
        }
        dim /= 2;
    }
    total
}

/// Build the full mip chain (level 0 = base) with a 2×2 box filter.
pub fn build_mip_chain(data: &PaperTextureData) -> Vec<MipLevel> {
    let size = data.size.max(1) as usize;
    let mut levels = Vec::new();
    let mut width = size;
    let mut height = size;
    let mut pixels = data.pixels.clone();
    levels.push(MipLevel {
        width: width as u32,
        height: height as u32,
        pixels: pixels.clone(),
    });
    while width > 1 || height > 1 {
        let next_w = (width / 2).max(1);
        let next_h = (height / 2).max(1);
        let mut next = vec![0u8; next_w * next_h * 4];
        for y in 0..next_h {
            for x in 0..next_w {
                let x0 = (x * 2).min(width - 1);
                let x1 = (x * 2 + 1).min(width - 1);
                let y0 = (y * 2).min(height - 1);
                let y1 = (y * 2 + 1).min(height - 1);
                for c in 0..4 {
                    let sum = pixels[(y0 * width + x0) * 4 + c] as u32
                        + pixels[(y0 * width + x1) * 4 + c] as u32
                        + pixels[(y1 * width + x0) * 4 + c] as u32
                        + pixels[(y1 * width + x1) * 4 + c] as u32;
                    next[(y * next_w + x) * 4 + c] = ((sum + 2) / 4) as u8;
                }
            }
        }
        width = next_w;
        height = next_h;
        pixels = next;
        levels.push(MipLevel {
            width: width as u32,
            height: height as u32,
            pixels: pixels.clone(),
        });
    }
    levels
}

struct GpuTextureEntry {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    bytes: u64,
}

/// GPU texture cache + shared appearance uniform binding group.
pub struct PaperTextureManager {
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform_buffer: wgpu::Buffer,
    uniform: PaperAppearanceUniform,
    bind_group: wgpu::BindGroup,
    neutral_texture: wgpu::Texture,
    neutral_view: wgpu::TextureView,
    textures: HashMap<vplib_common::config::PaperTextureId, GpuTextureEntry>,
    lru: PaperTextureLru,
    active: vplib_common::config::PaperTextureId,
    texture_size: u32,
}

impl PaperTextureManager {
    /// Create the bind group layout, sampler, uniform buffer and neutral
    /// fallback texture. Binding indices: 0 = paper texture, 1 = sampler,
    /// 2 = appearance uniform.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vplib-reader-paper-appearance-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("vplib-reader-paper-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vplib-reader-paper-appearance-uniform"),
            size: PAPER_APPEARANCE_UNIFORM_SIZE as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform = PaperAppearanceUniform::default();
        queue.write_buffer(&uniform_buffer, 0, uniform.as_bytes());

        let neutral_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("vplib-reader-paper-neutral-texture"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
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
                texture: &neutral_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[128u8, 128, 128, 0],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let neutral_view = neutral_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vplib-reader-paper-appearance-bg"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&neutral_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: uniform_buffer.as_entire_binding(),
                },
            ],
        });

        Self {
            bind_group_layout,
            sampler,
            uniform_buffer,
            uniform,
            bind_group,
            neutral_texture,
            neutral_view,
            textures: HashMap::new(),
            lru: PaperTextureLru::default(),
            active: vplib_common::config::PaperTextureId::None,
            texture_size: PAPER_TEXTURE_SIZE,
        }
    }

    pub fn bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.bind_group_layout
    }

    /// Bind group for the currently active paper texture + uniform buffer.
    pub fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }

    pub fn uniform_buffer(&self) -> &wgpu::Buffer {
        &self.uniform_buffer
    }

    pub fn uniform(&self) -> &PaperAppearanceUniform {
        &self.uniform
    }

    /// Currently bound texture id (`None` = neutral flat surface).
    pub fn active_texture(&self) -> vplib_common::config::PaperTextureId {
        self.active
    }

    /// Texture ids currently resident on the GPU, most recent first.
    pub fn cached_texture_ids(&self) -> &[vplib_common::config::PaperTextureId] {
        self.lru.ids()
    }

    /// Cached texture resolution (square edge length).
    pub fn texture_size(&self) -> u32 {
        self.texture_size
    }

    /// Total estimated GPU memory held by cached textures (mip chains included).
    pub fn estimated_vram_bytes(&self) -> u64 {
        self.textures.values().map(|entry| entry.bytes).sum()
    }

    /// Update the appearance uniform in place (no buffer re-allocation).
    pub fn update_uniform(&mut self, queue: &wgpu::Queue, uniform: PaperAppearanceUniform) {
        self.uniform = uniform;
        queue.write_buffer(&self.uniform_buffer, 0, self.uniform.as_bytes());
    }

    /// Recompute the uniform from a config; only writes 64 bytes to the GPU.
    pub fn update_appearance(
        &mut self,
        queue: &wgpu::Queue,
        config: &ReaderAppearanceConfig,
        page_aspect_ratio: f32,
    ) {
        self.uniform.update_from_config(config, page_aspect_ratio);
        queue.write_buffer(&self.uniform_buffer, 0, self.uniform.as_bytes());
    }

    /// Upload a baked texture (or reuse the cached one), evicting the least
    /// recently used texture when the cache is full.
    pub fn upload_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: vplib_common::config::PaperTextureId,
        data: &PaperTextureData,
    ) {
        use vplib_common::config::PaperTextureId;
        if id == PaperTextureId::None {
            let _ = queue;
            self.active = PaperTextureId::None;
            self.rebuild_bind_group(device);
            return;
        }
        if self.textures.contains_key(&id) {
            if let Some(evicted) = self.lru.touch(id) {
                self.textures.remove(&evicted);
            }
            self.active = id;
            self.rebuild_bind_group(device);
            return;
        }
        let levels = build_mip_chain(data);
        let size = data.size.max(1);
        let mip_count = levels.len() as u32;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("vplib-reader-paper-texture"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: mip_count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (level_index, level) in levels.iter().enumerate() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level_index as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &level.pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(level.width * 4),
                    rows_per_image: Some(level.height),
                },
                wgpu::Extent3d {
                    width: level.width,
                    height: level.height,
                    depth_or_array_layers: 1,
                },
            );
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let entry = GpuTextureEntry {
            _texture: texture,
            view,
            bytes: paper_texture_vram_bytes(size),
        };
        self.textures.insert(id, entry);
        if let Some(evicted) = self.lru.touch(id) {
            self.textures.remove(&evicted);
        }
        // Guarantee the resident count never exceeds the LRU capacity.
        while self.textures.len() > MAX_ACTIVE_PAPER_TEXTURES {
            let Some(evicted) = self.lru.ids().last().copied() else {
                break;
            };
            self.lru.remove(evicted);
            self.textures.remove(&evicted);
        }
        self.texture_size = size;
        self.active = id;
        self.rebuild_bind_group(device);
    }

    /// Activate a paper texture from the disk cache, baking it on demand.
    pub fn set_paper_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cache_root: &Path,
        id: vplib_common::config::PaperTextureId,
    ) {
        use vplib_common::config::PaperTextureId;
        if id == PaperTextureId::None {
            self.active = PaperTextureId::None;
            self.rebuild_bind_group(device);
            return;
        }
        if self.textures.contains_key(&id) {
            if let Some(evicted) = self.lru.touch(id) {
                self.textures.remove(&evicted);
            }
            self.active = id;
            self.rebuild_bind_group(device);
            return;
        }
        let data = load_or_bake_paper_texture(cache_root, id);
        self.upload_texture(device, queue, id, &data);
    }

    fn rebuild_bind_group(&mut self, device: &wgpu::Device) {
        let view = if self.active == vplib_common::config::PaperTextureId::None {
            &self.neutral_view
        } else {
            match self.textures.get(&self.active) {
                Some(entry) => &entry.view,
                None => &self.neutral_view,
            }
        };
        self.bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vplib-reader-paper-appearance-bg"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.uniform_buffer.as_entire_binding(),
                },
            ],
        });
    }

    /// Drop the neutral texture reference holder (kept alive for `neutral_view`).
    pub fn neutral_texture(&self) -> &wgpu::Texture {
        &self.neutral_texture
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vplib_common::config::color_math::{srgb_to_linear, DARK_PAPER_LUMINANCE_THRESHOLD};
    use vplib_common::config::PaperTextureId;

    #[test]
    fn uniform_layout_is_64_bytes_aligned() {
        assert_eq!(PAPER_APPEARANCE_UNIFORM_SIZE, 64);
        assert_eq!(std::mem::align_of::<PaperAppearanceUniform>(), 4);
        let uniform = PaperAppearanceUniform::default();
        let bytes = bytemuck::bytes_of(&uniform);
        assert_eq!(bytes.len(), 64);
    }

    #[test]
    fn uniform_from_config_uses_linear_colors_and_derived_secondary() {
        let mut config = ReaderAppearanceConfig::default();
        config.set_paper_color("#FFFFFF");
        config.set_text_color("#000000");
        config.set_paper_texture(PaperTextureId::Xuan, 0.8, 1.5);
        let uniform = PaperAppearanceUniform::from_config(&config, 1.5);

        assert_eq!(uniform.paper_color, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(uniform.text_color, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(uniform.secondary_text_color, [0.5, 0.5, 0.5, 1.0]);
        assert!((uniform.texture_intensity - 0.8).abs() < 1e-6);
        assert!((uniform.texture_scale - 1.5).abs() < 1e-6);
        assert!((uniform.page_aspect_ratio - 1.5).abs() < 1e-6);
        assert!(!uniform.is_dark());
        assert_eq!(uniform.is_dark_paper, 0.0);
        assert_eq!(uniform.texture_params(), [0.8, 1.5, 1.5, 0.0]);

        // Linear conversion matches sRGB decode for a mid tone.
        config.set_paper_color("#808080");
        let uniform = PaperAppearanceUniform::from_config(&config, 1.0);
        let expected = srgb_to_linear([0x80, 0x80, 0x80])[0];
        assert!((uniform.paper_color[0] - expected).abs() < 1e-6);
    }

    #[test]
    fn dark_paper_sets_flag_and_invalid_aspect_falls_back() {
        let mut config = ReaderAppearanceConfig::default();
        config.set_paper_color("#000000");
        let uniform = PaperAppearanceUniform::from_config(&config, f32::NAN);
        assert!(uniform.is_dark());
        assert_eq!(uniform.is_dark_paper, 1.0);
        assert_eq!(uniform.page_aspect_ratio, 1.0);

        config.set_paper_color("#FBF9F5");
        let light = PaperAppearanceUniform::from_config(&config, 1.0);
        assert!(!light.is_dark());
        assert!(
            ResolvedAppearancePalette::from_config(&config).paper_luminance
                > DARK_PAPER_LUMINANCE_THRESHOLD
        );
    }

    #[test]
    fn update_from_config_updates_in_place() {
        let mut uniform = PaperAppearanceUniform::default();
        let address_before = &uniform as *const _;
        let mut config = ReaderAppearanceConfig::default();
        config.set_paper_texture(PaperTextureId::Kraft, 0.9, 1.25);
        uniform.update_from_config(&config, 0.75);
        assert_eq!(&uniform as *const _, address_before);
        assert!((uniform.texture_intensity - 0.9).abs() < 1e-6);
        assert!((uniform.page_aspect_ratio - 0.75).abs() < 1e-6);
    }

    #[test]
    fn lru_keeps_two_most_recent_textures() {
        let mut lru = PaperTextureLru::default();
        assert_eq!(lru.capacity(), 2);
        assert!(lru.touch(PaperTextureId::Cotton).is_none());
        assert!(lru.touch(PaperTextureId::Xuan).is_none());
        // Touch existing keeps both and promotes Xuan to front.
        assert!(lru.touch(PaperTextureId::Cotton).is_none());
        assert_eq!(lru.ids(), &[PaperTextureId::Cotton, PaperTextureId::Xuan]);
        // Third texture evicts the least recent (Xuan).
        assert_eq!(lru.touch(PaperTextureId::Kraft), Some(PaperTextureId::Xuan));
        assert_eq!(lru.ids(), &[PaperTextureId::Kraft, PaperTextureId::Cotton]);
        assert_eq!(lru.len(), 2);
        assert!(!lru.contains(PaperTextureId::Xuan));
        lru.remove(PaperTextureId::Kraft);
        assert_eq!(lru.ids(), &[PaperTextureId::Cotton]);
    }

    #[test]
    fn texture_vram_is_under_four_megabytes_with_mips() {
        let bytes = paper_texture_vram_bytes(PAPER_TEXTURE_SIZE);
        // 512x512 RGBA8 full mip chain is ~1.33 MB.
        assert!(bytes <= PAPER_TEXTURE_VRAM_LIMIT_BYTES);
        assert!(bytes > 1_300_000 && bytes < 1_450_000, "bytes={bytes}");
        assert!(paper_texture_vram_bytes(64) <= PAPER_TEXTURE_VRAM_LIMIT_BYTES);
    }

    #[test]
    fn mip_chain_halves_dimensions_and_averages_box() {
        let data = PaperTextureData {
            size: 4,
            pixels: {
                let mut px = vec![0u8; 4 * 4 * 4];
                for (i, p) in px.chunks_exact_mut(4).enumerate() {
                    let v = (i * 10) as u8;
                    p.copy_from_slice(&[v, v, v, 255]);
                }
                px
            },
        };
        let chain = build_mip_chain(&data);
        assert_eq!(chain.len(), 3);
        assert_eq!((chain[0].width, chain[0].height), (4, 4));
        assert_eq!((chain[1].width, chain[1].height), (2, 2));
        assert_eq!((chain[2].width, chain[2].height), (1, 1));
        assert_eq!(chain[1].pixels.len(), 2 * 2 * 4);
        // Top-left 2x2 block has values 0, 10, 40, 50 (row-major) -> average 25.
        assert_eq!(chain[1].pixels[0], 25);
        // Level 2 averages all 16 cells: mean(0,10,...,150) = 75.
        assert_eq!(chain[2].pixels[0], 75);
        assert_eq!(chain[2].pixels[3], 255);
        // Full chain of default texture size matches VRAM estimate.
        let total: u64 = build_mip_chain(&PaperTextureData::neutral(64))
            .iter()
            .map(|level| level.pixels.len() as u64)
            .sum();
        assert_eq!(total, paper_texture_vram_bytes(64));
    }
}
