//! T-2204: Periodic (seamless) procedural paper texture baker.
//!
//! Generates a 512×512 tileable `RGBA8Unorm` texture for each paper material.
//! Channel layout (TECH_SPEC §4.1):
//! * `R`: zero-mean height offset (128 = neutral, no DC bias).
//! * `G`: tangent-space micro normal `nx` (`128 + nx * 127`).
//! * `B`: tangent-space micro normal `ny` (`128 + ny * 127`).
//! * `A`: micro roughness weight.
//!
//! All noise is built on periodic lattice coordinates in `[0, 1)`, so wrap-around
//! distances and gradient hashes repeat exactly at the tile boundary. Baked
//! textures are cached atomically on disk as
//! `<cache_root>/paper_textures/paper_tex_v1_<id>.bin` with a versioned header
//! and a deterministic seed + BLAKE3 integrity check.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use vplib_common::config::PaperTextureId;

/// Edge length of the baked texture in pixels.
pub const PAPER_TEXTURE_SIZE: u32 = 512;

/// Cache format version (bump when the generation algorithm changes).
pub const PAPER_TEXTURE_CACHE_VERSION: u32 = 1;

/// Deterministic base seed shared by all bakes.
pub const PAPER_TEXTURE_SEED: u64 = 0x434F_4E49_5041_5045;

/// Sub-directory under the app cache directory holding baked textures.
pub const PAPER_TEXTURE_CACHE_DIR: &str = "paper_textures";

/// Magic bytes at the start of every cached texture file.
pub const PAPER_TEXTURE_CACHE_MAGIC: &[u8; 8] = b"CPAPER01";

const HEADER_BYTES: usize = 8 + 4 + 8 + 4 + 32;

/// Decoded RGBA8 paper texture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaperTextureData {
    pub size: u32,
    /// `size * size * 4` bytes, RGBA8Unorm.
    pub pixels: Vec<u8>,
}

impl PaperTextureData {
    /// Flat neutral texture used for `PaperTextureId::None`.
    pub fn neutral(size: u32) -> Self {
        let mut pixels = vec![0u8; (size as usize) * (size as usize) * 4];
        for px in pixels.chunks_exact_mut(4) {
            px[0] = 128;
            px[1] = 128;
            px[2] = 128;
            px[3] = 0;
        }
        Self { size, pixels }
    }

    /// Byte size of the GPU texture (RGBA8).
    pub fn byte_len(&self) -> usize {
        self.pixels.len()
    }
}

/// Bake the texture for `id` at the default 512×512 size.
pub fn bake_paper_texture(id: PaperTextureId) -> PaperTextureData {
    bake_paper_texture_sized(id, PAPER_TEXTURE_SIZE)
}

/// Bake the texture for `id` at an arbitrary power-independent square size
/// (tests use smaller sizes for speed).
pub fn bake_paper_texture_sized(id: PaperTextureId, size: u32) -> PaperTextureData {
    if id == PaperTextureId::None || size == 0 {
        return PaperTextureData::neutral(size.max(1));
    }
    let seed = texture_seed(id);
    let n = size as usize;
    let mut height = vec![0.0f32; n * n];

    match id {
        PaperTextureId::None => return PaperTextureData::neutral(size.max(1)),
        PaperTextureId::Cotton => bake_cotton(&mut height, n, seed),
        PaperTextureId::Xuan => bake_xuan(&mut height, n, seed),
        PaperTextureId::Laid => bake_laid(&mut height, n, seed),
        PaperTextureId::Linen => bake_linen(&mut height, n, seed),
        PaperTextureId::Kraft => bake_kraft(&mut height, n, seed),
        other => {
            return super::photo_paper::bake_photo_paper(other, size)
                .unwrap_or_else(|| PaperTextureData::neutral(size.max(1)));
        }
    }

    encode_texture(height, size)
}

/// Deterministic seed for one texture id.
pub fn texture_seed(id: PaperTextureId) -> u64 {
    let salt = match id {
        PaperTextureId::None => 0u64,
        PaperTextureId::Cotton => 1,
        PaperTextureId::Xuan => 2,
        PaperTextureId::Laid => 3,
        PaperTextureId::Linen => 4,
        PaperTextureId::Kraft => 5,
        other => {
            // Photo samples: stable per-variant salt so each cache file has its
            // own seed and id-mismatch protection stays intact.
            let index = PaperTextureId::ALL
                .iter()
                .position(|candidate| *candidate == other)
                .unwrap_or(0) as u64;
            100 + index
        }
    };
    PAPER_TEXTURE_SEED
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(salt.wrapping_mul(0xBF58_476D_1CE4_E5B9))
}

// ---------------------------------------------------------------------------
// Material generators
// ---------------------------------------------------------------------------

/// Fine cotton paper: 3 octaves of periodic gradient noise + high frequency grain.
fn bake_cotton(height: &mut [f32], n: usize, seed: u64) {
    for y in 0..n {
        for x in 0..n {
            let u = x as f32 / n as f32;
            let v = y as f32 / n as f32;
            let mut h = 0.0;
            h += 0.50 * periodic_perlin(u, v, 8, seed.wrapping_add(11));
            h += 0.30 * periodic_perlin(u, v, 16, seed.wrapping_add(23));
            h += 0.20 * periodic_perlin(u, v, 32, seed.wrapping_add(37));
            // Fine grain: per-pixel periodic hash noise.
            let grain = hash_unit(periodic_hash(x, y, n, seed.wrapping_add(53)));
            h += 0.18 * (grain - 0.5);
            height[y * n + x] = h;
        }
    }
}

/// Xuan / mulberry paper: low-frequency cloud noise + 120 wrapping fibers.
fn bake_xuan(height: &mut [f32], n: usize, seed: u64) {
    for y in 0..n {
        for x in 0..n {
            let u = x as f32 / n as f32;
            let v = y as f32 / n as f32;
            let mut h = 0.0;
            h += 0.65 * periodic_perlin(u, v, 4, seed.wrapping_add(101));
            h += 0.35 * periodic_perlin(u, v, 9, seed.wrapping_add(103));
            height[y * n + x] = h;
        }
    }
    // Plant fibers: periodic quadratic Bezier strands splatted with wrap-around.
    let fiber_count = 120usize;
    for fiber in 0..fiber_count {
        let base = seed.wrapping_add(0x1000 + fiber as u64 * 97);
        let p0 = (
            hash_unit(hash_u64(base.wrapping_add(1))) as f32,
            hash_unit(hash_u64(base.wrapping_add(2))) as f32,
        );
        let len = 0.05 + 0.22 * hash_unit(hash_u64(base.wrapping_add(3))) as f32;
        let angle = hash_unit(hash_u64(base.wrapping_add(4))) as f32 * std::f32::consts::TAU;
        let bend = (hash_unit(hash_u64(base.wrapping_add(5))) as f32 - 0.5) * 0.35;
        let p2 = (
            p0.0 + len * angle.cos(),
            p0.1 + len * angle.sin(),
        );
        let mid = (p0.0 + p2.0) * 0.5 + bend * len * angle.sin();
        let midy = (p0.1 + p2.1) * 0.5 - bend * len * angle.cos();
        let p1 = (mid, midy);
        let amplitude = if fiber % 7 == 0 { -0.55 } else { 0.42 };
        let steps = ((len * n as f32 * 2.2) as usize).max(16);
        for step in 0..=steps {
            let t = step as f32 / steps as f32;
            let omt = 1.0 - t;
            let px = omt * omt * p0.0 + 2.0 * omt * t * p1.0 + t * t * p2.0;
            let py = omt * omt * p0.1 + 2.0 * omt * t * p1.1 + t * t * p2.1;
            splat_wrapped(height, n, px * n as f32, py * n as f32, 1.15, amplitude);
        }
    }
}

/// Laid paper: dense horizontal laid lines (4 px period) × sparse chain lines (48 px).
fn bake_laid(height: &mut [f32], n: usize, seed: u64) {
    // Pixel-space periods of 4 px (laid lines) and 48 px (chain lines); the
    // normalized frequency uses `n / period` so the pattern wraps seamlessly.
    // Rounded to whole cycles so every tile size (including 512) wraps cleanly.
    let laid_cycles = (n as f32 / 4.0).round().max(1.0);
    let chain_cycles = (n as f32 / 48.0).round().max(1.0);
    for y in 0..n {
        for x in 0..n {
            let u = x as f32 / n as f32;
            let v = y as f32 / n as f32;
            let laid = (std::f32::consts::TAU * v * laid_cycles).sin() * 0.34;
            let chain = (std::f32::consts::TAU * u * chain_cycles).cos() * 0.22;
            let noise = 0.28 * periodic_perlin(u, v, 12, seed.wrapping_add(211))
                + 0.14 * periodic_perlin(u, v, 24, seed.wrapping_add(223));
            height[y * n + x] = laid + chain + noise;
        }
    }
}

/// Linen: orthogonal warp/weft triangular weave height field.
fn bake_linen(height: &mut [f32], n: usize, seed: u64) {
    let threads = 32.0f32;
    for y in 0..n {
        for x in 0..n {
            let u = x as f32 / n as f32;
            let v = y as f32 / n as f32;
            let warp = triangular_wave(u * threads);
            let weft = triangular_wave(v * threads);
            // Alternating over/under weave plus thread-shaped rounding.
            let checker = if ((u * threads).floor() as i64 + (v * threads).floor() as i64) % 2 == 0 {
                1.0
            } else {
                -1.0
            };
            let weave = warp * 0.5 + weft * 0.5 + checker * (warp - weft) * 0.35;
            let noise = 0.16 * periodic_perlin(u, v, 16, seed.wrapping_add(307));
            height[y * n + x] = weave * 0.75 + noise;
        }
    }
}

/// Kraft: multi-scale periodic Worley cell noise + directional stretched fiber noise.
fn bake_kraft(height: &mut [f32], n: usize, seed: u64) {
    for y in 0..n {
        for x in 0..n {
            let u = x as f32 / n as f32;
            let v = y as f32 / n as f32;
            let f1 = periodic_worley(u, v, 14, seed.wrapping_add(401));
            let f2 = periodic_worley(u, v, 28, seed.wrapping_add(409));
            let coarse = 0.65 * (1.0 - f1.min(1.0))
                + 0.35 * (1.0 - f2.min(1.0));
            // Stretched fibers: high frequency across u, low across v.
            let fiber = periodic_perlin(u, v, 48, seed.wrapping_add(419))
                - periodic_perlin(u, v, 8, seed.wrapping_add(421));
            let grain = (hash_unit(periodic_hash(x, y, n, seed.wrapping_add(431))) - 0.5) * 0.35;
            height[y * n + x] = coarse * 0.6 + fiber * 0.45 + grain;
        }
    }
}

// ---------------------------------------------------------------------------
// Encoding: height -> RGBA8 (zero-mean height, micro normals, roughness)
// ---------------------------------------------------------------------------

pub(crate) fn encode_texture(mut height: Vec<f32>, size: u32) -> PaperTextureData {
    let n = size as usize;
    let count = (n * n).max(1) as f32;

    // Remove DC bias so the height channel stays centered around 128.
    let mean = height.iter().sum::<f32>() / count;
    for h in &mut height {
        *h -= mean;
    }
    // Normalize to roughly [-1, 1] using the 99.5th percentile magnitude.
    let mut magnitudes: Vec<f32> = height.iter().map(|h| h.abs()).collect();
    magnitudes.sort_by(|a, b| a.total_cmp(b));
    let p995 = magnitudes
        .get(((magnitudes.len() as f32 * 0.995) as usize).min(magnitudes.len().saturating_sub(1)))
        .copied()
        .unwrap_or(1.0);
    let scale = if p995 > 1e-6 { 1.0 / p995 } else { 1.0 };
    for h in &mut height {
        *h = (*h * scale).clamp(-1.0, 1.0);
    }

    let mut pixels = vec![0u8; n * n * 4];
    let normal_strength = 1.6f32;
    for y in 0..n {
        for x in 0..n {
            let idx = y * n + x;
            let h = height[idx];
            let hx_left = height[y * n + (x + n - 1) % n];
            let hx_right = height[y * n + (x + 1) % n];
            let hy_up = height[((y + n - 1) % n) * n + x];
            let hy_down = height[((y + 1) % n) * n + x];
            let nx = -((hx_right - hx_left) * 0.5 * normal_strength).clamp(-1.0, 1.0);
            let ny = -((hy_down - hy_up) * 0.5 * normal_strength).clamp(-1.0, 1.0);

            let r = (128.0 + h * 110.0).round().clamp(0.0, 255.0) as u8;
            let g = (128.0 + nx * 127.0).round().clamp(0.0, 255.0) as u8;
            let b = (128.0 + ny * 127.0).round().clamp(0.0, 255.0) as u8;
            // Roughness: smoother on high points, rougher in valleys.
            let roughness = (150.0 + 80.0 * (1.0 - h.abs()) * 0.5 + 25.0 * h.abs())
                .round()
                .clamp(0.0, 255.0) as u8;
            let px = &mut pixels[idx * 4..idx * 4 + 4];
            px[0] = r;
            px[1] = g;
            px[2] = b;
            px[3] = roughness;
        }
    }
    PaperTextureData { size, pixels }
}

// ---------------------------------------------------------------------------
// Disk cache (atomic write, versioned header + seed + BLAKE3 integrity)
// ---------------------------------------------------------------------------

/// Directory holding cached paper textures.
pub fn paper_texture_cache_dir(cache_root: &Path) -> PathBuf {
    cache_root.join(PAPER_TEXTURE_CACHE_DIR)
}

/// Cache file path for one texture: `<cache_root>/paper_textures/paper_tex_v1_<id>.bin`.
pub fn paper_texture_cache_file(cache_root: &Path, id: PaperTextureId) -> PathBuf {
    paper_texture_cache_dir(cache_root).join(format!(
        "paper_tex_v{}_{}.bin",
        PAPER_TEXTURE_CACHE_VERSION,
        id.as_str()
    ))
}

/// Serialize a texture with its versioned header.
pub fn encode_paper_texture_cache(id: PaperTextureId, data: &PaperTextureData) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_BYTES + data.pixels.len());
    out.extend_from_slice(PAPER_TEXTURE_CACHE_MAGIC);
    out.extend_from_slice(&PAPER_TEXTURE_CACHE_VERSION.to_le_bytes());
    out.extend_from_slice(&texture_seed(id).to_le_bytes());
    out.extend_from_slice(&data.size.to_le_bytes());
    out.extend_from_slice(blake3::hash(&data.pixels).as_bytes());
    out.extend_from_slice(&data.pixels);
    out
}

/// Decode and validate a cached texture file for `id`.
pub fn decode_paper_texture_cache(id: PaperTextureId, bytes: &[u8]) -> Option<PaperTextureData> {
    if bytes.len() < HEADER_BYTES || &bytes[..8] != PAPER_TEXTURE_CACHE_MAGIC {
        return None;
    }
    let version = u32::from_le_bytes(bytes[8..12].try_into().ok()?);
    if version != PAPER_TEXTURE_CACHE_VERSION {
        return None;
    }
    let seed = u64::from_le_bytes(bytes[12..20].try_into().ok()?);
    if seed != texture_seed(id) {
        return None;
    }
    let size = u32::from_le_bytes(bytes[20..24].try_into().ok()?);
    if size == 0 {
        return None;
    }
    let expected_len = (size as usize).checked_mul(size as usize)?.checked_mul(4)?;
    if bytes.len() != HEADER_BYTES + expected_len {
        return None;
    }
    let hash = &bytes[24..56];
    let pixels = bytes[HEADER_BYTES..].to_vec();
    if blake3::hash(&pixels).as_bytes() != hash {
        return None;
    }
    Some(PaperTextureData { size, pixels })
}

/// Read a cached texture. Returns `None` when missing, stale or corrupted.
pub fn load_paper_texture_cache(cache_root: &Path, id: PaperTextureId) -> Option<PaperTextureData> {
    if id == PaperTextureId::None {
        return None;
    }
    let path = paper_texture_cache_file(cache_root, id);
    let bytes = fs::read(path).ok()?;
    decode_paper_texture_cache(id, &bytes)
}

/// Atomically write a baked texture to the disk cache (`.tmp -> fsync -> .bak -> rename`).
pub fn save_paper_texture_cache(
    cache_root: &Path,
    id: PaperTextureId,
    data: &PaperTextureData,
) -> std::io::Result<PathBuf> {
    let dir = paper_texture_cache_dir(cache_root);
    fs::create_dir_all(&dir)?;
    let path = paper_texture_cache_file(cache_root, id);
    let tmp = path.with_extension("bin.tmp");
    let bak = path.with_extension("bin.bak");
    let bytes = encode_paper_texture_cache(id, data);
    {
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    if path.exists() {
        let _ = fs::remove_file(&bak);
        fs::rename(&path, &bak)?;
    }
    match fs::rename(&tmp, &path) {
        Ok(()) => {
            if bak.exists() {
                let _ = fs::remove_file(&bak);
            }
            Ok(path)
        }
        Err(err) => {
            // Restore the previous cache file on failure.
            if bak.exists() {
                let _ = fs::rename(&bak, &path);
            }
            Err(err)
        }
    }
}

/// Load the cached texture if valid, otherwise bake it and write the cache.
pub fn load_or_bake_paper_texture(cache_root: &Path, id: PaperTextureId) -> PaperTextureData {
    if id == PaperTextureId::None {
        return PaperTextureData::neutral(PAPER_TEXTURE_SIZE);
    }
    if let Some(cached) = load_paper_texture_cache(cache_root, id) {
        if cached.size == PAPER_TEXTURE_SIZE {
            return cached;
        }
    }
    let baked = bake_paper_texture(id);
    let _ = save_paper_texture_cache(cache_root, id, &baked);
    baked
}

// ---------------------------------------------------------------------------
// Procedural noise primitives (all periodic in [0, 1))
// ---------------------------------------------------------------------------

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smoothstep(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn hash_u64(mut h: u64) -> u64 {
    h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^ (h >> 31)
}

fn hash2(x: i32, y: i32, seed: u64) -> u64 {
    let hx = (x as i64 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let hy = (y as i64 as u64).wrapping_mul(0xD6E8_FEB8_6659_FD93);
    hash_u64(seed ^ hx.wrapping_add(hy.rotate_left(17)))
}

fn hash_unit(h: u64) -> f32 {
    (h >> 40) as f32 / 16_777_215.0
}

fn periodic_hash(x: usize, y: usize, n: usize, seed: u64) -> u64 {
    hash2((x % n) as i32, (y % n) as i32, seed)
}

fn grad_dot(ix: i32, iy: i32, dx: f32, dy: f32, period: i32, seed: u64) -> f32 {
    let wx = ix.rem_euclid(period);
    let wy = iy.rem_euclid(period);
    let h = hash2(wx, wy, seed);
    let angle = (h as f64 / u64::MAX as f64) * std::f64::consts::TAU;
    let gx = angle.cos() as f32;
    let gy = angle.sin() as f32;
    gx * dx + gy * dy
}

/// Periodic 2D gradient (Perlin) noise in `[-1, 1]` with integer lattice period.
pub fn periodic_perlin(u: f32, v: f32, period: i32, seed: u64) -> f32 {
    let period = period.max(1);
    let x = u * period as f32;
    let y = v * period as f32;
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let sx = smoothstep(fx);
    let sy = smoothstep(fy);
    let n00 = grad_dot(x0, y0, fx, fy, period, seed);
    let n10 = grad_dot(x0 + 1, y0, fx - 1.0, fy, period, seed);
    let n01 = grad_dot(x0, y0 + 1, fx, fy - 1.0, period, seed);
    let n11 = grad_dot(x0 + 1, y0 + 1, fx - 1.0, fy - 1.0, period, seed);
    lerp(lerp(n00, n10, sx), lerp(n01, n11, sx), sy) * 1.4142
}

fn torus_delta(a: f32, b: f32) -> f32 {
    let d = a - b;
    d - d.round()
}

/// Periodic Worley / cell noise returning the nearest feature distance.
pub fn periodic_worley(u: f32, v: f32, cells: i32, seed: u64) -> f32 {
    let cells = cells.max(1);
    let x = u * cells as f32;
    let y = v * cells as f32;
    let cx = x.floor() as i32;
    let cy = y.floor() as i32;
    let mut best = f32::MAX;
    for oy in -1..=1 {
        for ox in -1..=1 {
            let gx = cx + ox;
            let gy = cy + oy;
            let wx = gx.rem_euclid(cells);
            let wy = gy.rem_euclid(cells);
            let h = hash2(wx, wy, seed);
            let px = gx as f32 + hash_unit(hash_u64(h.wrapping_add(1)));
            let py = gy as f32 + hash_unit(hash_u64(h.wrapping_add(2)));
            // Torus wrap in cell space.
            let dx = torus_delta(px, x);
            let dy = torus_delta(py, y);
            let dist = (dx * dx + dy * dy).sqrt();
            if dist < best {
                best = dist;
            }
        }
    }
    best
}

fn triangular_wave(phase: f32) -> f32 {
    let t = phase - phase.floor();
    if t < 0.5 {
        4.0 * t - 1.0
    } else {
        3.0 - 4.0 * t
    }
}

fn splat_wrapped(height: &mut [f32], n: usize, px: f32, py: f32, radius: f32, amplitude: f32) {
    let cx = px.floor() as i32;
    let cy = py.floor() as i32;
    let reach = radius.ceil() as i32;
    for oy in -reach..=reach {
        for ox in -reach..=reach {
            let dx = (cx + ox) as f32 + 0.5 - px;
            let dy = (cy + oy) as f32 + 0.5 - py;
            let d2 = dx * dx + dy * dy;
            if d2 > radius * radius {
                continue;
            }
            let weight = (-d2 / (radius * radius * 0.5)).exp() * amplitude;
            let wx = (cx + ox).rem_euclid(n as i32) as usize;
            let wy = (cy + oy).rem_euclid(n as i32) as usize;
            height[wy * n + wx] += weight;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mean_r(data: &PaperTextureData) -> f64 {
        let sum: f64 = data.pixels.chunks_exact(4).map(|p| p[0] as f64).sum();
        sum / (data.pixels.len() / 4) as f64
    }

    /// Mean absolute step between neighbouring pixels along one edge axis.
    fn edge_gradient(data: &PaperTextureData, horizontal: bool) -> (f64, f64) {
        let n = data.size as usize;
        let mut seam = 0.0f64;
        let mut interior = 0.0f64;
        let mut interior_count = 0u32;
        for i in 0..n {
            if horizontal {
                let a = data.pixels[(i * n + (n - 1)) * 4];
                let b = data.pixels[(i * n) * 4];
                seam += (a as i32 - b as i32).abs() as f64;
                for j in 0..n - 1 {
                    let x = data.pixels[(i * n + j) * 4];
                    let y = data.pixels[(i * n + j + 1) * 4];
                    interior += (x as i32 - y as i32).abs() as f64;
                    interior_count += 1;
                }
            } else {
                let a = data.pixels[((n - 1) * n + i) * 4];
                let b = data.pixels[i * 4];
                seam += (a as i32 - b as i32).abs() as f64;
                for j in 0..n - 1 {
                    let x = data.pixels[(j * n + i) * 4];
                    let y = data.pixels[((j + 1) * n + i) * 4];
                    interior += (x as i32 - y as i32).abs() as f64;
                    interior_count += 1;
                }
            }
        }
        (
            seam / n as f64,
            interior / interior_count.max(1) as f64,
        )
    }

    #[test]
    fn all_materials_are_seamless_across_both_boundaries() {
        for id in [
            PaperTextureId::Cotton,
            PaperTextureId::Xuan,
            PaperTextureId::Laid,
            PaperTextureId::Linen,
            PaperTextureId::Kraft,
        ] {
            let data = bake_paper_texture_sized(id, 128);
            for horizontal in [true, false] {
                let (seam, interior) = edge_gradient(&data, horizontal);
                // Seam step must stay comparable to normal interior variation.
                assert!(
                    seam <= interior * 1.6 + 1.0,
                    "{id:?} horizontal={horizontal} seam={seam:.2} interior={interior:.2}"
                );
            }
        }
    }

    #[test]
    fn height_channel_is_zero_mean_and_bounded() {
        for id in [
            PaperTextureId::Cotton,
            PaperTextureId::Xuan,
            PaperTextureId::Laid,
            PaperTextureId::Linen,
            PaperTextureId::Kraft,
        ] {
            let data = bake_paper_texture_sized(id, 256);
            let mean = mean_r(&data);
            assert!(
                (127.0..=129.0).contains(&mean),
                "{id:?} height mean {mean} out of range"
            );
            // Normal channels stay centered and never collapse to extremes.
            let g_min = data.pixels.chunks_exact(4).map(|p| p[1]).min().unwrap();
            let g_max = data.pixels.chunks_exact(4).map(|p| p[1]).max().unwrap();
            assert!(g_min < 128 && g_max > 128, "{id:?} normals collapsed");
        }
    }

    #[test]
    fn neutral_texture_is_flat_zero_offset() {
        let data = bake_paper_texture(PaperTextureId::None);
        assert_eq!(data.size, PAPER_TEXTURE_SIZE);
        assert!(data.pixels.chunks_exact(4).all(|p| p == [128, 128, 128, 0]));
    }

    #[test]
    fn disk_cache_roundtrips_and_rejects_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let id = PaperTextureId::Xuan;
        let data = bake_paper_texture_sized(id, 64);
        assert!(load_paper_texture_cache(dir.path(), id).is_none());
        let path = save_paper_texture_cache(dir.path(), id, &data).unwrap();
        assert_eq!(
            path.file_name().unwrap().to_string_lossy(),
            "paper_tex_v1_xuan.bin"
        );
        assert_eq!(path.parent().unwrap().file_name().unwrap(), "paper_textures");
        assert_eq!(load_paper_texture_cache(dir.path(), id).unwrap(), data);
        // No temporary or backup files left behind.
        let leftovers: Vec<String> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp") || name.ends_with(".bak"))
            .collect();
        assert!(leftovers.is_empty(), "leftover files: {leftovers:?}");

        // Corrupt payload is rejected.
        let mut bytes = fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        fs::write(&path, &bytes).unwrap();
        assert!(load_paper_texture_cache(dir.path(), id).is_none());

        // A cache file for a different id (seed mismatch) is rejected.
        let encoded = encode_paper_texture_cache(id, &data);
        assert!(decode_paper_texture_cache(PaperTextureId::Kraft, &encoded).is_none());

        // Overwrite replaces the old cache atomically and stays readable.
        save_paper_texture_cache(dir.path(), id, &data).unwrap();
        assert_eq!(load_paper_texture_cache(dir.path(), id).unwrap(), data);
    }

    #[test]
    fn load_or_bake_populates_cache_and_returns_same_data() {
        let dir = tempfile::tempdir().unwrap();
        let id = PaperTextureId::Cotton;
        let first = load_or_bake_paper_texture(dir.path(), id);
        assert!(load_paper_texture_cache(dir.path(), id).is_some());
        let second = load_or_bake_paper_texture(dir.path(), id);
        assert_eq!(first, second);
        assert_eq!(first.size, PAPER_TEXTURE_SIZE);
    }
}
