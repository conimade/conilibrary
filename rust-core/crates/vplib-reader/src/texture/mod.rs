//! Procedural paper texture pipeline (V2.2).

pub mod gpu_paper;
pub mod paper_baker;
pub mod photo_paper;

pub use gpu_paper::{
    build_mip_chain, mip_level_count, paper_texture_vram_bytes, PaperAppearanceUniform,
    PaperTextureLru, PaperTextureManager, MipLevel, MAX_ACTIVE_PAPER_TEXTURES,
    PAPER_APPEARANCE_UNIFORM_SIZE, PAPER_TEXTURE_VRAM_LIMIT_BYTES,
};
pub use paper_baker::{
    bake_paper_texture, bake_paper_texture_sized, decode_paper_texture_cache,
    encode_paper_texture_cache, load_or_bake_paper_texture, load_paper_texture_cache,
    paper_texture_cache_dir, paper_texture_cache_file, periodic_perlin, periodic_worley,
    save_paper_texture_cache, texture_seed, PaperTextureData, PAPER_TEXTURE_CACHE_DIR,
    PAPER_TEXTURE_CACHE_MAGIC, PAPER_TEXTURE_CACHE_VERSION, PAPER_TEXTURE_SEED,
    PAPER_TEXTURE_SIZE,
};
pub use photo_paper::{bake_photo_paper, sample_bytes as paper_sample_bytes};
