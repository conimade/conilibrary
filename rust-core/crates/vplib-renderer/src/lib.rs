#![allow(unused_crate_dependencies)]

//! wgpu-based 3D rendering engine for Virtual Personal Library.

pub mod atlas;
pub mod context;
pub mod instancing;
pub mod l1_art;
pub mod l1_labels;
pub mod l1_pass;
pub mod loop_runner;
pub mod material_cache;
pub mod material_loader;
pub mod material_synth;
pub mod mesh;
pub mod pbr;
pub mod pipeline_cache;
pub mod quality;

include!(concat!(env!("OUT_DIR"), "/shader_fingerprint.rs"));

pub use atlas::{
    AtlasError, AtlasRect, FontdueRasterizer, RasterizedLabel, ShelfAtlasJob, SpineAtlas,
    SpineAtlasConfig, SpineAtlasEntry, SpineAtlasService, SpineAtlasStreamer, SpineDirtyRect,
    SpineFont, SpineLabelSpec, SpineRasterizer, SpineStreamRequest, SpineTextStyle,
    TextLinePlacement, UploadStats, DEFAULT_ATLAS_CACHE_SHELVES, DEFAULT_RASTER_WORKERS,
    DEFAULT_STREAM_WORKERS, MAX_UPLOAD_BYTES_PER_FRAME, SPINE_ATLAS_BYTES, SPINE_ATLAS_CHANNELS,
    SPINE_ATLAS_SIZE, STREAM_BATCH_SIZE, SYSTEM_CHINESE_FONT_PATHS,
};
pub use context::{
    backend_attempts, backend_label, choose_present_mode, choose_surface_format,
    select_optimal_backends, BackendAttempt, FrameOutcome, GpuContext, RenderError, RenderMode,
    RendererContext, SurfaceWindow, LIBRARY_WARM_WOOD_SRGB, READER_PARCHMENT_SRGB,
};
pub use pipeline_cache::{
    cache_dir_writable, default_pipeline_cache_dir, decode_cache_payload, driver_hash,
    encode_cache_payload, ensure_pipeline_cache_dir, DiskPipelineCache, PIPELINE_CACHE_KEEP,
    PIPELINE_CACHE_MAGIC,
};
pub use instancing::{
    category_spine_color_linear, srgb_channel_to_linear, srgb_hex_to_linear_rgba,
    srgb_u8_to_linear_rgba, zone_color_linear, Frustum, SpineBatch, SpineInstanceRaw,
    SpineRenderPass, CATEGORY_SPINE_COLORS_SRGB, DEFAULT_INSTANCE_CAPACITY,
    MAX_FRAME_DRAW_CALLS, MIN_TARGET_FPS, SPINE_FLAG_ALL, SPINE_FLAG_READING_RIBBON,
    SPINE_FLAG_READ_GLOW, SPINE_FLAG_SEARCH_HIGHLIGHT,
};
pub use l1_pass::{
    build_highlight_geometry, build_l1_geometry, screen_point_to_ray, world_point_to_screen,
    L1Pass, L1Vertex, HIGHLIGHT_GOLD_SRGB, HIGHLIGHT_MAX_VERTICES,
};
pub use loop_runner::{
    LoopControl, RenderCommand, RenderDelegate, RenderLoopConfig, RenderLoopHandle,
};
pub use material_cache::{
    book_cover_cache_file_name, decode_material_cache, load_material_cache,
    load_or_bake_materials, load_or_bake_materials_preset, material_cache_path,
    material_version_hash, shelf_wood_cache_file_name, write_material_cache,
    write_tmp_and_rename, LibraryMaterials, MaterialCacheError, MaterialCacheHeader,
    MaterialPreset, MaterialQuality, BOOK_COVER_SEED, MATERIAL_CACHE_MAGIC,
    MATERIAL_CACHE_SCHEMA, MATERIAL_VERSION_TAG, SHELF_WOOD_SEED,
};
pub use material_loader::{AsyncMaterialLoader, LoadedMaterials};
pub use material_synth::{
    bake_book_cover_atlas, bake_shelf_wood, BakedPbrMaps,
};
pub use pbr::{
    albedo_texture_format, cover_atlas_cell_origin, create_pbr_bind_group_layout,
    normal_texture_format, roughness_texture_format, validate_baked_maps, GpuPbrMaterials,
    PbrMaterialError, COVER_ATLAS_CELLS, MATERIAL_ID_OLD_LEATHER, MATERIAL_ID_SILK_VELVET,
    MATERIAL_ID_SMOOTH_CALF, MATERIAL_ID_VELOUR, PBR_ANISOTROPY_CLAMP, PBR_BINDING_COVER_ALBEDO,
    PBR_BINDING_COVER_NORMAL, PBR_BINDING_COVER_ROUGHNESS, PBR_BINDING_COVER_SAMPLER,
    PBR_BINDING_WOOD_ALBEDO, PBR_BINDING_WOOD_NORMAL, PBR_BINDING_WOOD_ROUGHNESS,
    PBR_BINDING_WOOD_SAMPLER, PBR_BIND_GROUP_INDEX,
};
pub use mesh::{
    build_book_spine_mesh, build_shelf_frame_mesh, shelf_cell_bounds, Mesh, MeshError,
    MeshVertex, BOOK_SPINE_BEVEL, SHELF_BACK_PANEL_SRGB, SHELF_BACK_THICKNESS,
    SHELF_BOARD_THICKNESS, SHELF_COLUMNS, SHELF_FRAME_DEPTH, SHELF_FRAME_HEIGHT,
    SHELF_FRAME_WIDTH, SHELF_ROWS, SHELF_WOOD_SRGB,
};
pub use quality::{
    effective_sample_count, frame_interval_for_fps, AdaptiveQuality, QualityChange,
    QualityProfile, QualityTier, ACTIVE_FPS, DEFAULT_ATLAS_SIZE, DEFAULT_IDLE_TIMEOUT,
    FULL_RENDER_SCALE, IDLE_FPS, POWER_SAVER_ATLAS_SIZE, POWER_SAVER_RENDER_SCALE,
};

pub fn crate_ready() -> bool {
    true
}

#[cfg(test)]
mod mapsynth_link_smoke {
    use mapsynth::solid::{look, At, Face, Matter};

    /// T45: verify MapSynth's pure-CPU solid generator is fetched, linked and
    /// produces finite, non-black PBR values for a single sample.
    #[test]
    fn mapsynth_solid_look_samples_one_pixel() {
        let at = At {
            p: [0.05, 0.02, 0.0],
            n: [0.0, 0.0, 1.0],
            half: [0.45, 0.04, 0.01],
            seed: 7,
            px: 0.0005,
            face: Face::Finished,
            ..At::default()
        };
        let sample = look(Matter::Pine, &at);
        assert!(sample.albedo.iter().all(|c| c.is_finite() && *c >= 0.0));
        assert!(sample.albedo.iter().any(|c| *c > 0.0));
        assert!(sample.normal.iter().all(|c| c.is_finite()));
        assert!(sample.rough.is_finite() && sample.rough > 0.0);
    }
}
