//! Procedural paper texture pipeline (V2.2).

pub mod paper_baker;

pub use paper_baker::{
    bake_paper_texture, bake_paper_texture_sized, decode_paper_texture_cache,
    encode_paper_texture_cache, load_or_bake_paper_texture, load_paper_texture_cache,
    paper_texture_cache_dir, paper_texture_cache_file, periodic_perlin, periodic_worley,
    save_paper_texture_cache, texture_seed, PaperTextureData, PAPER_TEXTURE_CACHE_DIR,
    PAPER_TEXTURE_CACHE_MAGIC, PAPER_TEXTURE_CACHE_VERSION, PAPER_TEXTURE_SEED,
    PAPER_TEXTURE_SIZE,
};
