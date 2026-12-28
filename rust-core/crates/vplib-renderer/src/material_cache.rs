//! T47: Disk cache for procedurally baked PBR material maps.
//!
//! Cache files are derived, disposable data and always live under a
//! caller-provided cache directory (never inside the user's library or
//! database). Layout (little-endian):
//!
//! ```text
//! [magic 4][schema u32][version_hash 32]
//! [width u32][height u32][seed u32]
//! [payload_len u64][payload_checksum 32]
//! [albedo_rgba][normal_rgba][roughness_r]
//! ```
//!
//! Writes follow the crash-safe `write .tmp -> fsync -> rename` pattern. Any
//! malformed, truncated, stale-version or checksum-mismatched cache file is
//! treated as a recoverable miss: the maps are re-baked and the cache file is
//! atomically overwritten.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::material_synth::{bake_book_cover_atlas, bake_shelf_wood, BakedPbrMaps};

/// Magic bytes at the start of every baked material cache file.
pub const MATERIAL_CACHE_MAGIC: [u8; 4] = *b"CLPM";
/// Material cache schema version. Bumping invalidates old files.
pub const MATERIAL_CACHE_SCHEMA: u32 = 1;
/// Material generator version tag folded into the material version hash.
pub const MATERIAL_VERSION_TAG: &str = "vplib-pbr-v1:mapsynth-8b407c5f";
/// Deterministic shelf-wood bake seed.
pub const SHELF_WOOD_SEED: u32 = 0x5EED_0001;
/// Deterministic book-cover atlas bake seed.
pub const BOOK_COVER_SEED: u32 = 0x5EED_0002;

const CHECKSUM_LEN: usize = 32;
const HEADER_LEN: usize = 4 + 4 + CHECKSUM_LEN + 4 + 4 + 4 + 8 + CHECKSUM_LEN;

/// User-selectable PBR material tier (T49).
///
/// The three tiers deliberately trade visual detail for startup / GPU cost:
/// - `HighPbr`: full 2048 shelf wood + 1024-per-cell cover atlas (`Desktop`).
/// - `Standard`: 1024 shelf wood + 512-per-cell cover atlas (`Mobile`).
/// - `SolidColor`: no procedural bake or disk cache at all; 1x1 wood and 2x2
///   flat-color cover maps uploaded directly to the GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MaterialPreset {
    /// 高精 PBR (desktop default).
    #[default]
    HighPbr,
    /// 标准省电 (mobile / battery-friendly default).
    Standard,
    /// 纯色极速 (no bake, solid colors only).
    SolidColor,
}

impl MaterialPreset {
    /// Stable machine-readable slug.
    pub const fn slug(self) -> &'static str {
        match self {
            MaterialPreset::HighPbr => "high_pbr",
            MaterialPreset::Standard => "standard",
            MaterialPreset::SolidColor => "solid_color",
        }
    }

    /// Short human-readable Chinese label for settings UIs.
    pub const fn label(self) -> &'static str {
        match self {
            MaterialPreset::HighPbr => "高精 PBR",
            MaterialPreset::Standard => "标准省电",
            MaterialPreset::SolidColor => "纯色极速",
        }
    }

    /// All tiers in descending quality order.
    pub const fn all() -> [Self; 3] {
        [
            MaterialPreset::HighPbr,
            MaterialPreset::Standard,
            MaterialPreset::SolidColor,
        ]
    }

    /// Resolution tier used when this preset bakes procedural maps.
    /// `SolidColor` never bakes and returns `None`.
    pub const fn quality(self) -> Option<MaterialQuality> {
        match self {
            MaterialPreset::HighPbr => Some(MaterialQuality::Desktop),
            MaterialPreset::Standard => Some(MaterialQuality::Mobile),
            MaterialPreset::SolidColor => None,
        }
    }

    /// Parses slugs, legacy selectors and Chinese labels. Unknown values fall
    /// back to `Standard` (conservative mobile default).
    pub fn parse(value: &str) -> Self {
        let normalized = value.trim().to_ascii_lowercase();
        let compact: String = normalized
            .chars()
            .filter(|c| !matches!(c, ' ' | '_' | '-' | '\t'))
            .collect();
        match compact.as_str() {
            "highpbr" | "desktop" | "high" | "高精" | "高精pbr" => MaterialPreset::HighPbr,
            "solidcolor" | "solid" | "extreme" | "纯色" | "纯色极速" | "极速" => {
                MaterialPreset::SolidColor
            }
            "standard" | "standardpowersaver" | "mobile" | "saver" | "标准" | "省电"
            | "标准省电" => MaterialPreset::Standard,
            _ => MaterialPreset::Standard,
        }
    }
}

/// Resolution tier for baked library materials.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MaterialQuality {
    /// Android default: 1024 shelf wood, 512 per cover atlas cell.
    Mobile,
    /// Windows default: 2048 shelf wood, 1024 per cover atlas cell.
    Desktop,
}

impl MaterialQuality {
    /// Shelf-wood texture edge length in pixels.
    pub const fn shelf_wood_size(self) -> u32 {
        match self {
            MaterialQuality::Mobile => 1024,
            MaterialQuality::Desktop => 2048,
        }
    }

    /// One cell edge length of the 2x2 book-cover atlas in pixels.
    pub const fn cover_tile_size(self) -> u32 {
        match self {
            MaterialQuality::Mobile => 512,
            MaterialQuality::Desktop => 1024,
        }
    }

    /// Full edge length of the 2x2 book-cover atlas in pixels.
    pub const fn cover_atlas_size(self) -> u32 {
        self.cover_tile_size() * 2
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            MaterialQuality::Mobile => "mobile",
            MaterialQuality::Desktop => "desktop",
        }
    }

    /// Parses a host-supplied quality selector; unknown values fall back to
    /// `Mobile` (the conservative Android default).
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "desktop" | "high" | "high_pbr" | "高精" | "高精pbr" => MaterialQuality::Desktop,
            _ => MaterialQuality::Mobile,
        }
    }

    /// Default user-facing preset corresponding to this bake resolution.
    pub const fn preset(self) -> MaterialPreset {
        match self {
            MaterialQuality::Mobile => MaterialPreset::Standard,
            MaterialQuality::Desktop => MaterialPreset::HighPbr,
        }
    }
}

/// Complete set of baked materials for one quality tier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryMaterials {
    /// User-selected material preset that produced this set.
    pub preset: MaterialPreset,
    /// Nominal resolution tier (also used for `SolidColor` cache-free maps).
    pub quality: MaterialQuality,
    pub shelf_wood: BakedPbrMaps,
    pub book_cover_atlas: BakedPbrMaps,
}

/// Flat sRGB colours for the four cover-atlas quadrants in `SolidColor` mode:
/// old leather, smooth calf, silk velvet, velour.
const SOLID_COVER_SRGB: [[u8; 4]; 4] = [
    [122, 48, 42, 255],
    [42, 68, 92, 255],
    [148, 68, 74, 255],
    [58, 102, 82, 255],
];

impl LibraryMaterials {
    /// Cache-free `SolidColor` extreme tier: a 1x1 warm-wood map and a 2x2
    /// flat-colour cover atlas with neutral normals and high roughness.
    pub fn solid_color() -> Self {
        let wood = crate::mesh::SHELF_WOOD_SRGB;
        let shelf_wood = BakedPbrMaps {
            width: 1,
            height: 1,
            albedo_rgba: vec![wood[0], wood[1], wood[2], 255],
            normal_rgba: vec![128, 128, 255, 255],
            roughness_r: vec![224],
        };
        let mut albedo_rgba = Vec::with_capacity(16);
        for color in SOLID_COVER_SRGB {
            albedo_rgba.extend_from_slice(&color);
        }
        let book_cover_atlas = BakedPbrMaps {
            width: 2,
            height: 2,
            albedo_rgba,
            normal_rgba: vec![128, 128, 255, 255].repeat(4),
            roughness_r: vec![230; 4],
        };
        Self {
            preset: MaterialPreset::SolidColor,
            quality: MaterialQuality::Mobile,
            shelf_wood,
            book_cover_atlas,
        }
    }
}

/// Error returned when reading/writing a material cache entry fails. Every
/// variant is recoverable by re-baking the procedural material.
#[derive(Debug, Error)]
pub enum MaterialCacheError {
    #[error("material cache I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("material cache file is malformed: {0}")]
    Malformed(String),
    #[error("material cache magic mismatch")]
    BadMagic,
    #[error("material cache schema {found} does not match expected {expected}")]
    SchemaMismatch { expected: u32, found: u32 },
    #[error("material cache version hash mismatch")]
    VersionMismatch,
    #[error("material cache dimensions {found_width}x{found_height} do not match expected {expected_width}x{expected_height}")]
    DimensionMismatch {
        expected_width: u32,
        expected_height: u32,
        found_width: u32,
        found_height: u32,
    },
    #[error("material cache seed {found} does not match expected {expected}")]
    SeedMismatch { expected: u32, found: u32 },
    #[error("material cache length mismatch: expected {expected}, found {actual}")]
    LengthMismatch { expected: u64, actual: u64 },
    #[error("material cache payload checksum mismatch")]
    ChecksumMismatch,
}

/// Parsed cache file header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialCacheHeader {
    pub schema: u32,
    pub version_hash: [u8; CHECKSUM_LEN],
    pub width: u32,
    pub height: u32,
    pub seed: u32,
    pub payload_len: u64,
    pub payload_checksum: [u8; CHECKSUM_LEN],
}

/// Hash identifying the current material generator output version.
pub fn material_version_hash() -> [u8; CHECKSUM_LEN] {
    let input = format!("{MATERIAL_VERSION_TAG}:schema={MATERIAL_CACHE_SCHEMA}");
    *blake3::hash(input.as_bytes()).as_bytes()
}

/// Cache file name for the shelf-wood map of `size x size`.
pub fn shelf_wood_cache_file_name(size: u32) -> String {
    format!("shelf_wood_v1_{size}.bin")
}

/// Cache file name for the 2x2 book-cover atlas of `side x side`.
pub fn book_cover_cache_file_name(side: u32) -> String {
    format!("book_cover_v1_{side}.bin")
}

fn payload_len_for(width: u32, height: u32) -> Option<usize> {
    let pixels = (width as usize).checked_mul(height as usize)?;
    pixels.checked_mul(9)
}

/// Serializes header + payload for `maps`.
fn encode_material_cache(maps: &BakedPbrMaps, seed: u32) -> Result<Vec<u8>, MaterialCacheError> {
    let expected_rgba = maps.rgba_len();
    let expected_rough = maps.roughness_len();
    if maps.albedo_rgba.len() != expected_rgba
        || maps.normal_rgba.len() != expected_rgba
        || maps.roughness_r.len() != expected_rough
    {
        return Err(MaterialCacheError::Malformed(
            "baked map buffer length does not match dimensions".to_string(),
        ));
    }
    let payload_len = expected_rgba
        .checked_mul(2)
        .and_then(|n| n.checked_add(expected_rough))
        .ok_or_else(|| MaterialCacheError::Malformed("payload length overflow".to_string()))?;
    let mut payload = Vec::with_capacity(payload_len);
    payload.extend_from_slice(&maps.albedo_rgba);
    payload.extend_from_slice(&maps.normal_rgba);
    payload.extend_from_slice(&maps.roughness_r);
    let checksum = *blake3::hash(&payload).as_bytes();

    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.extend_from_slice(&MATERIAL_CACHE_MAGIC);
    out.extend_from_slice(&MATERIAL_CACHE_SCHEMA.to_le_bytes());
    out.extend_from_slice(&material_version_hash());
    out.extend_from_slice(&maps.width.to_le_bytes());
    out.extend_from_slice(&maps.height.to_le_bytes());
    out.extend_from_slice(&seed.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    out.extend_from_slice(&checksum);
    debug_assert_eq!(out.len(), HEADER_LEN);
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Decodes and validates a cache file, checking header fields and payload
/// checksum against the expected bake parameters.
pub fn decode_material_cache(
    bytes: &[u8],
    expected_width: u32,
    expected_height: u32,
    expected_seed: u32,
) -> Result<BakedPbrMaps, MaterialCacheError> {
    if bytes.len() < HEADER_LEN {
        return Err(MaterialCacheError::Malformed(format!(
            "file too short: {} bytes",
            bytes.len()
        )));
    }
    if bytes[0..4] != MATERIAL_CACHE_MAGIC {
        return Err(MaterialCacheError::BadMagic);
    }
    let mut cursor = 4usize;
    let schema = read_u32(bytes, &mut cursor)?;
    if schema != MATERIAL_CACHE_SCHEMA {
        return Err(MaterialCacheError::SchemaMismatch {
            expected: MATERIAL_CACHE_SCHEMA,
            found: schema,
        });
    }
    let mut version_hash = [0u8; CHECKSUM_LEN];
    version_hash.copy_from_slice(&bytes[cursor..cursor + CHECKSUM_LEN]);
    cursor += CHECKSUM_LEN;
    if version_hash != material_version_hash() {
        return Err(MaterialCacheError::VersionMismatch);
    }
    let width = read_u32(bytes, &mut cursor)?;
    let height = read_u32(bytes, &mut cursor)?;
    let seed = read_u32(bytes, &mut cursor)?;
    if width != expected_width || height != expected_height {
        return Err(MaterialCacheError::DimensionMismatch {
            expected_width,
            expected_height,
            found_width: width,
            found_height: height,
        });
    }
    if seed != expected_seed {
        return Err(MaterialCacheError::SeedMismatch {
            expected: expected_seed,
            found: seed,
        });
    }
    let payload_len = read_u64(bytes, &mut cursor)?;
    let mut payload_checksum = [0u8; CHECKSUM_LEN];
    payload_checksum.copy_from_slice(&bytes[cursor..cursor + CHECKSUM_LEN]);
    cursor += CHECKSUM_LEN;
    debug_assert_eq!(cursor, HEADER_LEN);

    let expected_payload = payload_len_for(width, height)
        .ok_or_else(|| MaterialCacheError::Malformed("dimension overflow".to_string()))?;
    if payload_len != expected_payload as u64 {
        return Err(MaterialCacheError::LengthMismatch {
            expected: expected_payload as u64,
            actual: payload_len,
        });
    }
    let payload = &bytes[HEADER_LEN..];
    if payload.len() as u64 != payload_len {
        return Err(MaterialCacheError::LengthMismatch {
            expected: payload_len,
            actual: payload.len() as u64,
        });
    }
    if *blake3::hash(payload).as_bytes() != payload_checksum {
        return Err(MaterialCacheError::ChecksumMismatch);
    }

    let pixels = width as usize * height as usize;
    let rgba_len = pixels * 4;
    let albedo_rgba = payload[0..rgba_len].to_vec();
    let normal_rgba = payload[rgba_len..rgba_len * 2].to_vec();
    let roughness_r = payload[rgba_len * 2..rgba_len * 2 + pixels].to_vec();
    Ok(BakedPbrMaps {
        width,
        height,
        albedo_rgba,
        normal_rgba,
        roughness_r,
    })
}

fn read_u32(bytes: &[u8], cursor: &mut usize) -> Result<u32, MaterialCacheError> {
    let slice = bytes
        .get(*cursor..*cursor + 4)
        .ok_or_else(|| MaterialCacheError::Malformed("truncated header".to_string()))?;
    *cursor += 4;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64(bytes: &[u8], cursor: &mut usize) -> Result<u64, MaterialCacheError> {
    let slice = bytes
        .get(*cursor..*cursor + 8)
        .ok_or_else(|| MaterialCacheError::Malformed("truncated header".to_string()))?;
    *cursor += 8;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

/// Reads and validates a material cache file from disk.
pub fn load_material_cache(
    path: &Path,
    expected_width: u32,
    expected_height: u32,
    expected_seed: u32,
) -> Result<BakedPbrMaps, MaterialCacheError> {
    let bytes = fs::read(path)?;
    decode_material_cache(&bytes, expected_width, expected_height, expected_seed)
}

/// Atomically writes a baked material map set to `path` (`tmp -> fsync -> rename`).
pub fn write_material_cache(
    path: &Path,
    maps: &BakedPbrMaps,
    seed: u32,
) -> Result<(), MaterialCacheError> {
    let bytes = encode_material_cache(maps, seed)?;
    write_tmp_and_rename(path, &bytes)
}

/// Crash-safe atomic write: write sibling `.tmp`, fsync, then rename over the
/// destination. Any failure removes the temporary file.
pub fn write_tmp_and_rename(path: &Path, data: &[u8]) -> Result<(), MaterialCacheError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let file_name = path
        .file_name()
        .ok_or_else(|| MaterialCacheError::Malformed("cache path has no file name".to_string()))?;
    let tmp_name = format!("{}.tmp", file_name.to_string_lossy());
    let tmp_path = path.with_file_name(tmp_name);
    let result = (|| -> Result<(), MaterialCacheError> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp_path)?;
        file.write_all(data)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    } else {
        sync_parent_dir(path.parent());
    }
    result
}

fn sync_parent_dir(parent: Option<&Path>) {
    #[cfg(unix)]
    if let Some(parent) = parent {
        if !parent.as_os_str().is_empty() {
            if let Ok(dir) = std::fs::File::open(parent) {
                let _ = dir.sync_all();
            }
        }
    }
    #[cfg(not(unix))]
    let _ = parent;
}

/// Returns the expected cache path for one material map.
pub fn material_cache_path(cache_dir: &Path, file_name: &str) -> PathBuf {
    cache_dir.join(file_name)
}

fn load_or_bake_one<F>(
    path: &Path,
    width: u32,
    height: u32,
    seed: u32,
    bake: F,
) -> Result<BakedPbrMaps, MaterialCacheError>
where
    F: FnOnce() -> BakedPbrMaps,
{
    match load_material_cache(path, width, height, seed) {
        Ok(maps) => Ok(maps),
        Err(load_error) => {
            log::warn!(
                "material cache miss at {} ({load_error}); re-baking",
                path.display()
            );
            let maps = bake();
            if let Err(write_error) = write_material_cache(path, &maps, seed) {
                // Derived cache write failures never break rendering; the
                // freshly baked maps are still returned to the caller.
                log::warn!(
                    "failed to persist material cache at {}: {write_error}",
                    path.display()
                );
            }
            Ok(maps)
        }
    }
}

/// Loads baked PBR materials for `quality` from `cache_dir`, baking and
/// atomically persisting any missing or invalid entries.
pub fn load_or_bake_materials(
    cache_dir: &Path,
    quality: MaterialQuality,
) -> Result<LibraryMaterials, MaterialCacheError> {
    let wood_size = quality.shelf_wood_size();
    let wood_path = material_cache_path(cache_dir, &shelf_wood_cache_file_name(wood_size));
    let shelf_wood = load_or_bake_one(
        &wood_path,
        wood_size,
        wood_size,
        SHELF_WOOD_SEED,
        || bake_shelf_wood(wood_size, SHELF_WOOD_SEED),
    )?;

    let cover_tile = quality.cover_tile_size();
    let cover_side = quality.cover_atlas_size();
    let cover_path = material_cache_path(cache_dir, &book_cover_cache_file_name(cover_side));
    let book_cover_atlas = load_or_bake_one(
        &cover_path,
        cover_side,
        cover_side,
        BOOK_COVER_SEED,
        || bake_book_cover_atlas(cover_tile, BOOK_COVER_SEED),
    )?;

    Ok(LibraryMaterials {
        preset: quality.preset(),
        quality,
        shelf_wood,
        book_cover_atlas,
    })
}

/// Loads or bakes materials for a user-facing [`MaterialPreset`].
///
/// `SolidColor` returns immediately without touching disk or invoking MapSynth;
/// the PBR tiers load/bake their corresponding resolution tier from `cache_dir`.
pub fn load_or_bake_materials_preset(
    cache_dir: &Path,
    preset: MaterialPreset,
) -> Result<LibraryMaterials, MaterialCacheError> {
    match preset.quality() {
        None => Ok(LibraryMaterials::solid_color()),
        Some(quality) => {
            let mut materials = load_or_bake_materials(cache_dir, quality)?;
            materials.preset = preset;
            Ok(materials)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn tiny_map(size: u32, fill: u8) -> BakedPbrMaps {
        let n = size as usize * size as usize;
        BakedPbrMaps {
            width: size,
            height: size,
            albedo_rgba: vec![fill; n * 4],
            normal_rgba: vec![200; n * 4],
            roughness_r: vec![180; n],
        }
    }

    fn assert_no_tmp_files(dir: &Path) {
        let leftovers: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
    }

    #[test]
    fn quality_tiers_match_platform_resolutions() {
        assert_eq!(MaterialQuality::Mobile.shelf_wood_size(), 1024);
        assert_eq!(MaterialQuality::Mobile.cover_tile_size(), 512);
        assert_eq!(MaterialQuality::Mobile.cover_atlas_size(), 1024);
        assert_eq!(MaterialQuality::Desktop.shelf_wood_size(), 2048);
        assert_eq!(MaterialQuality::Desktop.cover_tile_size(), 1024);
        assert_eq!(MaterialQuality::Desktop.cover_atlas_size(), 2048);
        assert_eq!(MaterialQuality::parse("desktop"), MaterialQuality::Desktop);
        assert_eq!(MaterialQuality::parse("unknown"), MaterialQuality::Mobile);
    }

    #[test]
    fn material_presets_cover_three_tiers_and_parse_labels() {
        assert_eq!(
            MaterialPreset::all(),
            [
                MaterialPreset::HighPbr,
                MaterialPreset::Standard,
                MaterialPreset::SolidColor
            ]
        );
        assert_eq!(MaterialPreset::HighPbr.label(), "高精 PBR");
        assert_eq!(MaterialPreset::Standard.label(), "标准省电");
        assert_eq!(MaterialPreset::SolidColor.label(), "纯色极速");
        for preset in MaterialPreset::all() {
            assert_eq!(MaterialPreset::parse(preset.slug()), preset);
            assert_eq!(MaterialPreset::parse(preset.label()), preset);
        }
        assert_eq!(
            MaterialPreset::HighPbr.quality(),
            Some(MaterialQuality::Desktop)
        );
        assert_eq!(
            MaterialPreset::Standard.quality(),
            Some(MaterialQuality::Mobile)
        );
        assert_eq!(MaterialPreset::SolidColor.quality(), None);
        assert_eq!(MaterialPreset::parse("unknown"), MaterialPreset::Standard);
        assert_eq!(MaterialQuality::Desktop.preset(), MaterialPreset::HighPbr);
        assert_eq!(MaterialQuality::Mobile.preset(), MaterialPreset::Standard);
    }

    #[test]
    fn solid_color_materials_are_cache_free_and_valid() {
        let dir = tempfile::TempDir::new().unwrap();
        let materials =
            load_or_bake_materials_preset(dir.path(), MaterialPreset::SolidColor).unwrap();
        assert_eq!(materials.preset, MaterialPreset::SolidColor);
        assert_eq!(materials.shelf_wood.width, 1);
        assert_eq!(materials.shelf_wood.height, 1);
        assert_eq!(materials.book_cover_atlas.width, 2);
        assert_eq!(materials.book_cover_atlas.height, 2);
        assert_eq!(materials.shelf_wood.albedo_rgba.len(), 4);
        assert_eq!(materials.book_cover_atlas.albedo_rgba.len(), 16);
        assert!(crate::pbr::validate_baked_maps(&materials.shelf_wood).is_ok());
        assert!(crate::pbr::validate_baked_maps(&materials.book_cover_atlas).is_ok());
        // No cache files or temp files were created for the solid tier.
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn cache_round_trip_preserves_all_maps_and_header() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join(shelf_wood_cache_file_name(16));
        let maps = tiny_map(16, 77);
        write_material_cache(&path, &maps, 1234).unwrap();
        assert!(path.is_file());
        assert_no_tmp_files(dir.path());

        let loaded = load_material_cache(&path, 16, 16, 1234).unwrap();
        assert_eq!(loaded, maps);

        // Wrong seed / dimensions / version are rejected as stale.
        assert!(matches!(
            load_material_cache(&path, 16, 16, 4321),
            Err(MaterialCacheError::SeedMismatch { .. })
        ));
        assert!(matches!(
            load_material_cache(&path, 32, 32, 1234),
            Err(MaterialCacheError::DimensionMismatch { .. })
        ));
    }

    #[test]
    fn corrupted_cache_is_rebaked_overwritten_without_tmp_leftovers() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join(shelf_wood_cache_file_name(16));
        fs::write(&path, b"not a valid material cache").unwrap();

        let bake_calls = Arc::new(AtomicUsize::new(0));
        let calls = bake_calls.clone();
        let expected = tiny_map(16, 99);
        let result = load_or_bake_one(&path, 16, 16, 7, || {
            calls.fetch_add(1, Ordering::SeqCst);
            expected.clone()
        })
        .unwrap();
        assert_eq!(result, expected);
        assert_eq!(bake_calls.load(Ordering::SeqCst), 1);

        // The corrupted file was atomically overwritten with a valid cache.
        let reloaded = load_material_cache(&path, 16, 16, 7).unwrap();
        assert_eq!(reloaded, expected);
        assert_no_tmp_files(dir.path());

        // A corner payload byte corruption is also detected and repaired.
        let mut bytes = fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        fs::write(&path, &bytes).unwrap();
        let calls = bake_calls.clone();
        let repaired = load_or_bake_one(&path, 16, 16, 7, || {
            calls.fetch_add(1, Ordering::SeqCst);
            expected.clone()
        })
        .unwrap();
        assert_eq!(repaired, expected);
        assert_eq!(bake_calls.load(Ordering::SeqCst), 2);
        assert_eq!(load_material_cache(&path, 16, 16, 7).unwrap(), expected);
        assert_no_tmp_files(dir.path());
    }

    #[test]
    fn valid_cache_hit_skips_rebake() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join(shelf_wood_cache_file_name(16));
        let expected = tiny_map(16, 33);
        write_material_cache(&path, &expected, 55).unwrap();

        let bake_calls = Arc::new(AtomicUsize::new(0));
        let calls = bake_calls.clone();
        let loaded = load_or_bake_one(&path, 16, 16, 55, || {
            calls.fetch_add(1, Ordering::SeqCst);
            tiny_map(16, 1)
        })
        .unwrap();
        assert_eq!(loaded, expected);
        assert_eq!(bake_calls.load(Ordering::SeqCst), 0);
    }
}
