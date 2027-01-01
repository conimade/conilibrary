//! Standard WGSL shader source contract and matching uniform struct.

/// Complete reference WGSL source for paper micro-surface lighting and
/// color-decoupled ink blending.
pub const PAPER_SURFACE_WGSL: &str = include_str!("../shaders/paper_surface.wgsl");

/// Uniform buffer layout matching the WGSL `PaperUniforms` struct.
///
/// Layout (80 bytes, 16-byte aligned): the last seven `f32` values cover the
/// WGSL struct's implicit alignment gap before `_pad: vec3<f32>` as well as
/// the trailing round-up padding, so the bytes contain no uninitialized holes
/// and can be uploaded directly with `bytemuck`.
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "bytemuck", derive(bytemuck::Pod, bytemuck::Zeroable))]
pub struct PaperUniforms {
    /// User-selected paper base color in linear RGB (alpha unused).
    pub base_color: [f32; 4],
    /// Ink / text color in linear RGB (alpha unused).
    pub ink_color: [f32; 4],
    /// Physical tiling size of the texture in pixels.
    pub tex_scale_px: [f32; 2],
    /// Micro-surface relief strength in `[0.0, 1.0]` (reading recommends 0.15–0.35).
    pub relief_strength: f32,
    /// Paper fiber specular strength, default 0.08.
    pub specular_strength: f32,
    /// Ink edge fiber bleed strength in `[0.0, 1.0]`.
    pub ink_bleed: f32,
    /// Padding to match the WGSL uniform layout (offset 52..80).
    pub _pad: [f32; 7],
}

impl Default for PaperUniforms {
    fn default() -> Self {
        Self {
            base_color: [0.96, 0.93, 0.86, 1.0],
            ink_color: [0.10, 0.10, 0.12, 1.0],
            tex_scale_px: [512.0, 512.0],
            relief_strength: 0.25,
            specular_strength: 0.08,
            ink_bleed: 0.0,
            _pad: [0.0; 7],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_source_contains_contract_functions() {
        assert!(PAPER_SURFACE_WGSL.contains("struct PaperUniforms"));
        assert!(PAPER_SURFACE_WGSL.contains("fn eval_paper_albedo"));
        assert!(PAPER_SURFACE_WGSL.contains("fn blend_paper_ink"));
    }

    #[test]
    fn uniform_struct_matches_wgsl_layout_size() {
        assert_eq!(std::mem::size_of::<PaperUniforms>(), 80);
        let u = PaperUniforms::default();
        assert_eq!(u.tex_scale_px, [512.0, 512.0]);
        #[cfg(feature = "bytemuck")]
        {
            let bytes = bytemuck::bytes_of(&u);
            assert_eq!(bytes.len(), 80);
        }
    }
}
