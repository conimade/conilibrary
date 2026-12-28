//! T48: GPU upload and bind-group plumbing for procedural PBR materials.
//!
//! `GpuPbrMaterials` owns the six textures (Albedo/Normal/Roughness for the
//! shelf wood and the 2x2 book-cover atlas), the two samplers and the bind
//! group layout shared by the L1 overview pass and the L2 spine instancing
//! pass. A 1x1 default fallback set is always available so renderers can show
//! a first frame before the background bake completes (T49).

use crate::material_cache::LibraryMaterials;
use crate::material_synth::BakedPbrMaps;

/// Texture bind group slot shared by all PBR-aware shaders (group 1).
pub const PBR_BIND_GROUP_INDEX: u32 = 1;
/// Binding index of the shelf-wood albedo (sRGB RGBA8).
pub const PBR_BINDING_WOOD_ALBEDO: u32 = 0;
/// Binding index of the shelf-wood tangent-space normal map.
pub const PBR_BINDING_WOOD_NORMAL: u32 = 1;
/// Binding index of the shelf-wood roughness map (R8).
pub const PBR_BINDING_WOOD_ROUGHNESS: u32 = 2;
/// Binding index of the 2x2 book-cover atlas albedo.
pub const PBR_BINDING_COVER_ALBEDO: u32 = 3;
/// Binding index of the 2x2 book-cover atlas normal map.
pub const PBR_BINDING_COVER_NORMAL: u32 = 4;
/// Binding index of the 2x2 book-cover atlas roughness map.
pub const PBR_BINDING_COVER_ROUGHNESS: u32 = 5;
/// Binding index of the tiling shelf-wood sampler.
pub const PBR_BINDING_WOOD_SAMPLER: u32 = 6;
/// Binding index of the clamped book-cover atlas sampler.
pub const PBR_BINDING_COVER_SAMPLER: u32 = 7;

/// Requested anisotropic filtering level (core wgpu accepts 1..=16; backends
/// that ignore anisotropy simply behave as trilinear filtering).
pub const PBR_ANISOTROPY_CLAMP: u16 = 4;

/// Material IDs encoded in `SpineInstanceRaw::material_id`.
pub const MATERIAL_ID_OLD_LEATHER: u32 = 0;
pub const MATERIAL_ID_SMOOTH_CALF: u32 = 1;
pub const MATERIAL_ID_SILK_VELVET: u32 = 2;
pub const MATERIAL_ID_VELOUR: u32 = 3;
/// Number of cover atlas cells (2x2 grid).
pub const COVER_ATLAS_CELLS: u32 = 4;

/// Errors detected while validating baked maps before GPU upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PbrMaterialError {
    EmptyMaps,
    LengthMismatch {
        map: &'static str,
        expected: usize,
        actual: usize,
    },
}

impl std::fmt::Display for PbrMaterialError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyMaps => f.write_str("baked PBR maps are empty"),
            Self::LengthMismatch {
                map,
                expected,
                actual,
            } => write!(
                f,
                "baked {map} buffer length mismatch: expected {expected}, got {actual}"
            ),
        }
    }
}

impl std::error::Error for PbrMaterialError {}

/// Validates dimensions and tightly packed lengths of a baked map set.
pub fn validate_baked_maps(maps: &BakedPbrMaps) -> Result<(), PbrMaterialError> {
    if maps.width == 0 || maps.height == 0 {
        return Err(PbrMaterialError::EmptyMaps);
    }
    let expected_rgba = maps.rgba_len();
    let expected_rough = maps.roughness_len();
    if maps.albedo_rgba.len() != expected_rgba {
        return Err(PbrMaterialError::LengthMismatch {
            map: "albedo",
            expected: expected_rgba,
            actual: maps.albedo_rgba.len(),
        });
    }
    if maps.normal_rgba.len() != expected_rgba {
        return Err(PbrMaterialError::LengthMismatch {
            map: "normal",
            expected: expected_rgba,
            actual: maps.normal_rgba.len(),
        });
    }
    if maps.roughness_r.len() != expected_rough {
        return Err(PbrMaterialError::LengthMismatch {
            map: "roughness",
            expected: expected_rough,
            actual: maps.roughness_r.len(),
        });
    }
    Ok(())
}

/// Normalized UV origin `(u, v)` of a cover-atlas cell in the 2x2 grid.
/// `material_id` is clamped into `0..=3`.
pub fn cover_atlas_cell_origin(material_id: u32) -> [f32; 2] {
    let cell = material_id.min(COVER_ATLAS_CELLS - 1);
    let col = (cell % 2) as f32;
    let row = (cell / 2) as f32;
    [col * 0.5, row * 0.5]
}

/// Texture format of the albedo map (`Rgba8UnormSrgb`).
pub const fn albedo_texture_format() -> wgpu::TextureFormat {
    wgpu::TextureFormat::Rgba8UnormSrgb
}

/// Texture format of the tangent-space normal map (`Rgba8Unorm`).
pub const fn normal_texture_format() -> wgpu::TextureFormat {
    wgpu::TextureFormat::Rgba8Unorm
}

/// Texture format of the roughness map (`R8Unorm`).
pub const fn roughness_texture_format() -> wgpu::TextureFormat {
    wgpu::TextureFormat::R8Unorm
}

/// Creates the group-1 bind group layout shared by PBR shaders.
pub fn create_pbr_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
        wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        }
    }
    fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
        wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        }
    }
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("pbr-material-bind-group-layout"),
        entries: &[
            texture_entry(PBR_BINDING_WOOD_ALBEDO),
            texture_entry(PBR_BINDING_WOOD_NORMAL),
            texture_entry(PBR_BINDING_WOOD_ROUGHNESS),
            texture_entry(PBR_BINDING_COVER_ALBEDO),
            texture_entry(PBR_BINDING_COVER_NORMAL),
            texture_entry(PBR_BINDING_COVER_ROUGHNESS),
            sampler_entry(PBR_BINDING_WOOD_SAMPLER),
            sampler_entry(PBR_BINDING_COVER_SAMPLER),
        ],
    })
}

struct UploadedTexture {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl UploadedTexture {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        label: &str,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
        data: &[u8],
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let bytes_per_pixel = match format {
            wgpu::TextureFormat::R8Unorm => 1u32,
            _ => 4u32,
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * bytes_per_pixel),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            _texture: texture,
            view,
        }
    }
}

fn upload_baked_set(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    prefix: &str,
    maps: &BakedPbrMaps,
) -> Result<[UploadedTexture; 3], PbrMaterialError> {
    validate_baked_maps(maps)?;
    let albedo = UploadedTexture::new(
        device,
        queue,
        &format!("{prefix}-albedo"),
        maps.width,
        maps.height,
        albedo_texture_format(),
        &maps.albedo_rgba,
    );
    let normal = UploadedTexture::new(
        device,
        queue,
        &format!("{prefix}-normal"),
        maps.width,
        maps.height,
        normal_texture_format(),
        &maps.normal_rgba,
    );
    let roughness = UploadedTexture::new(
        device,
        queue,
        &format!("{prefix}-roughness"),
        maps.width,
        maps.height,
        roughness_texture_format(),
        &maps.roughness_r,
    );
    Ok([albedo, normal, roughness])
}

fn solid_baked_maps(rgba: [u8; 4], rough: u8) -> BakedPbrMaps {
    BakedPbrMaps {
        width: 1,
        height: 1,
        albedo_rgba: rgba.to_vec(),
        normal_rgba: [128, 128, 255, 255].to_vec(),
        roughness_r: vec![rough],
    }
}

/// GPU-side PBR material set: bind group layout + bound textures + samplers.
pub struct GpuPbrMaterials {
    layout: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
    wood_sampler: wgpu::Sampler,
    cover_sampler: wgpu::Sampler,
    _textures: [UploadedTexture; 6],
}

struct PbrBindingParts {
    bind_group: wgpu::BindGroup,
    wood_sampler: wgpu::Sampler,
    cover_sampler: wgpu::Sampler,
    textures: [UploadedTexture; 6],
}

fn build_binding_parts(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    shelf_wood: &BakedPbrMaps,
    book_cover_atlas: &BakedPbrMaps,
) -> Result<PbrBindingParts, PbrMaterialError> {
    let wood = upload_baked_set(device, queue, "pbr-shelf-wood", shelf_wood)?;
    let cover = upload_baked_set(device, queue, "pbr-book-cover", book_cover_atlas)?;
    let [wood_albedo, wood_normal, wood_roughness] = wood;
    let [cover_albedo, cover_normal, cover_roughness] = cover;

    let wood_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("pbr-shelf-wood-sampler"),
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        address_mode_w: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::FilterMode::Linear,
        anisotropy_clamp: PBR_ANISOTROPY_CLAMP,
        ..Default::default()
    });
    let cover_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("pbr-book-cover-sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::FilterMode::Linear,
        anisotropy_clamp: PBR_ANISOTROPY_CLAMP,
        ..Default::default()
    });

    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("pbr-material-bind-group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: PBR_BINDING_WOOD_ALBEDO,
                resource: wgpu::BindingResource::TextureView(&wood_albedo.view),
            },
            wgpu::BindGroupEntry {
                binding: PBR_BINDING_WOOD_NORMAL,
                resource: wgpu::BindingResource::TextureView(&wood_normal.view),
            },
            wgpu::BindGroupEntry {
                binding: PBR_BINDING_WOOD_ROUGHNESS,
                resource: wgpu::BindingResource::TextureView(&wood_roughness.view),
            },
            wgpu::BindGroupEntry {
                binding: PBR_BINDING_COVER_ALBEDO,
                resource: wgpu::BindingResource::TextureView(&cover_albedo.view),
            },
            wgpu::BindGroupEntry {
                binding: PBR_BINDING_COVER_NORMAL,
                resource: wgpu::BindingResource::TextureView(&cover_normal.view),
            },
            wgpu::BindGroupEntry {
                binding: PBR_BINDING_COVER_ROUGHNESS,
                resource: wgpu::BindingResource::TextureView(&cover_roughness.view),
            },
            wgpu::BindGroupEntry {
                binding: PBR_BINDING_WOOD_SAMPLER,
                resource: wgpu::BindingResource::Sampler(&wood_sampler),
            },
            wgpu::BindGroupEntry {
                binding: PBR_BINDING_COVER_SAMPLER,
                resource: wgpu::BindingResource::Sampler(&cover_sampler),
            },
        ],
    });

    Ok(PbrBindingParts {
        bind_group,
        wood_sampler,
        cover_sampler,
        textures: [
            wood_albedo,
            wood_normal,
            wood_roughness,
            cover_albedo,
            cover_normal,
            cover_roughness,
        ],
    })
}

impl GpuPbrMaterials {
    fn from_maps(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shelf_wood: &BakedPbrMaps,
        book_cover_atlas: &BakedPbrMaps,
    ) -> Result<Self, PbrMaterialError> {
        let layout = create_pbr_bind_group_layout(device);
        let PbrBindingParts {
            bind_group,
            wood_sampler,
            cover_sampler,
            textures,
        } = build_binding_parts(
            device,
            queue,
            &layout,
            shelf_wood,
            book_cover_atlas,
        )?;
        Ok(Self {
            layout,
            bind_group,
            wood_sampler,
            cover_sampler,
            _textures: textures,
        })
    }

    /// 1x1 neutral fallback set used before the procedural bake finishes.
    pub fn default_fallback(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let white = solid_baked_maps([255, 255, 255, 255], 180);
        Self::from_maps(device, queue, &white, &white)
            .expect("1x1 fallback maps are always valid")
    }

    /// Uploads the baked shelf-wood and book-cover atlas maps.
    pub fn from_library(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        materials: &LibraryMaterials,
    ) -> Result<Self, PbrMaterialError> {
        Self::from_maps(
            device,
            queue,
            &materials.shelf_wood,
            &materials.book_cover_atlas,
        )
    }

    /// Hot-swaps the bound textures in place while reusing the existing bind
    /// group layout. New textures/bind group are fully constructed before the
    /// old ones are dropped, so switching presets never flashes or leaks GPU
    /// resources and a failed upload leaves the previous set untouched.
    pub fn replace_with_library(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        materials: &LibraryMaterials,
    ) -> Result<(), PbrMaterialError> {
        let PbrBindingParts {
            bind_group,
            wood_sampler,
            cover_sampler,
            textures,
        } = build_binding_parts(
            device,
            queue,
            &self.layout,
            &materials.shelf_wood,
            &materials.book_cover_atlas,
        )?;
        self.bind_group = bind_group;
        self.wood_sampler = wood_sampler;
        self.cover_sampler = cover_sampler;
        self._textures = textures;
        Ok(())
    }

    pub fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.layout
    }

    pub fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }

    #[allow(dead_code)]
    pub fn wood_sampler(&self) -> &wgpu::Sampler {
        &self.wood_sampler
    }

    #[allow(dead_code)]
    pub fn cover_sampler(&self) -> &wgpu::Sampler {
        &self.cover_sampler
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_atlas_cells_map_to_quadrant_origins() {
        assert_eq!(cover_atlas_cell_origin(0), [0.0, 0.0]);
        assert_eq!(cover_atlas_cell_origin(1), [0.5, 0.0]);
        assert_eq!(cover_atlas_cell_origin(2), [0.0, 0.5]);
        assert_eq!(cover_atlas_cell_origin(3), [0.5, 0.5]);
        assert_eq!(cover_atlas_cell_origin(99), [0.5, 0.5]);
    }

    #[test]
    fn validate_rejects_empty_or_truncated_maps() {
        let empty = solid_baked_maps([255; 4], 128);
        assert!(validate_baked_maps(&empty).is_ok());

        let mut zero = empty.clone();
        zero.width = 0;
        assert_eq!(validate_baked_maps(&zero), Err(PbrMaterialError::EmptyMaps));

        let mut short = empty.clone();
        short.albedo_rgba.pop();
        assert!(matches!(
            validate_baked_maps(&short),
            Err(PbrMaterialError::LengthMismatch { map: "albedo", .. })
        ));
        let mut short = empty.clone();
        short.normal_rgba.truncate(2);
        assert!(matches!(
            validate_baked_maps(&short),
            Err(PbrMaterialError::LengthMismatch { map: "normal", .. })
        ));
        let mut short = empty;
        short.roughness_r.clear();
        assert!(matches!(
            validate_baked_maps(&short),
            Err(PbrMaterialError::LengthMismatch { map: "roughness", .. })
        ));
    }

    #[test]
    fn texture_formats_match_pbr_contract() {
        assert_eq!(albedo_texture_format(), wgpu::TextureFormat::Rgba8UnormSrgb);
        assert_eq!(normal_texture_format(), wgpu::TextureFormat::Rgba8Unorm);
        assert_eq!(roughness_texture_format(), wgpu::TextureFormat::R8Unorm);
        assert!((2..=16).contains(&PBR_ANISOTROPY_CLAMP));
    }
}
