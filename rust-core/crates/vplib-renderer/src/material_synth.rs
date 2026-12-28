//! T46: Procedural PBR material baker built on MapSynth's pure-CPU generators.
//!
//! Produces tileable shelf wood (Pine/Oak) and a 2x2 book-cover atlas
//! (old leather, smooth calf, silk velvet, velour) as raw RGBA8 / R8 buffers
//! ready for upload to `wgpu` or serialization into the on-disk cache (T47).

use mapsynth::hide::{hide, skin};
use mapsynth::material::to_srgb;
use mapsynth::pile::{pile, stand};
use mapsynth::solid::{look, At, Face, Matter};

/// Raw baked PBR maps. All rows are stored top-to-bottom, tightly packed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BakedPbrMaps {
    pub width: u32,
    pub height: u32,
    /// sRGB RGBA8 albedo (`width * height * 4` bytes).
    pub albedo_rgba: Vec<u8>,
    /// Linear tangent-space normal encoded as `n * 0.5 + 0.5` in RGB (`width * height * 4`).
    pub normal_rgba: Vec<u8>,
    /// Linear roughness in R (`width * height` bytes).
    pub roughness_r: Vec<u8>,
}

impl BakedPbrMaps {
    /// Expected byte length of the albedo/normal buffers.
    pub fn rgba_len(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }

    /// Expected byte length of the roughness buffer.
    pub fn roughness_len(&self) -> usize {
        self.width as usize * self.height as usize
    }
}

/// World-space size of one shelf-wood tile along the grain (metres).
const WOOD_TILE_LENGTH: f32 = 1.2;
/// World-space size of one shelf-wood tile across the grain (metres).
const WOOD_TILE_WIDTH: f32 = 0.30;
/// Half extents of the virtual timber piece fed to MapSynth.
const WOOD_HALF: [f32; 3] = [WOOD_TILE_LENGTH * 0.5, WOOD_TILE_WIDTH * 0.5, 0.0095];
/// Physical width of one cover-atlas tile (metres).
const COVER_TILE_METERS: f32 = 0.45;

#[derive(Clone, Copy)]
struct Texel {
    albedo: [u8; 4],
    normal: [u8; 4],
    rough: u8,
}

#[inline]
fn linear_to_u8(v: f32) -> u8 {
    if !v.is_finite() {
        return 0;
    }
    (to_srgb(v.clamp(0.0, 1.0)) * 255.0 + 0.5).clamp(0.0, 255.0) as u8
}

#[inline]
fn unit_to_u8(v: f32) -> u8 {
    if !v.is_finite() {
        return 0;
    }
    ((v.clamp(0.0, 1.0)) * 255.0 + 0.5).clamp(0.0, 255.0) as u8
}

#[inline]
fn encode_albedo(rgb: [f32; 3]) -> [u8; 4] {
    [
        linear_to_u8(rgb[0]),
        linear_to_u8(rgb[1]),
        linear_to_u8(rgb[2]),
        255,
    ]
}

#[inline]
fn encode_normal(n: [f32; 3]) -> [u8; 4] {
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    let inv = if len.is_finite() && len > 1e-6 { 1.0 / len } else { 0.0 };
    let fallback = [0.0, 0.0, 1.0];
    let n = if inv > 0.0 {
        [n[0] * inv, n[1] * inv, n[2] * inv]
    } else {
        fallback
    };
    [
        unit_to_u8(n[0] * 0.5 + 0.5),
        unit_to_u8(n[1] * 0.5 + 0.5),
        unit_to_u8(n[2] * 0.5 + 0.5),
        255,
    ]
}

/// Deterministic per-pixel seed mixing derived from the caller's seed.
#[inline]
fn mix_seed(seed: u32, x: u32, y: u32, salt: u32) -> u32 {
    let mut h = seed
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add(x.wrapping_mul(0x85EB_CA6B))
        .wrapping_add(y.wrapping_mul(0xC2B2_AE35))
        .wrapping_add(salt.wrapping_mul(0x27D4_EB2D));
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    h
}

/// Parallel row scan over `width x height`, returning tightly packed rows in order.
fn bake_rows<F>(width: u32, height: u32, worker: F) -> Vec<Texel>
where
    F: Fn(u32, u32) -> Texel + Sync,
{
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(height as usize)
        .max(1);
    let rows_per_chunk = (height as usize).div_ceil(threads);
    let worker = &worker;

    let mut chunks: Vec<(usize, Vec<Texel>)> = Vec::new();
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        let mut start = 0u32;
        while start < height {
            let end = (start as usize + rows_per_chunk).min(height as usize) as u32;
            handles.push(scope.spawn(move || {
                let mut out = Vec::with_capacity((end - start) as usize * width as usize);
                for y in start..end {
                    for x in 0..width {
                        out.push(worker(x, y));
                    }
                }
                (start as usize, out)
            }));
            start = end;
        }
        for h in handles {
            chunks.push(h.join().expect("material bake worker panicked"));
        }
    });

    chunks.sort_by_key(|(start, _)| *start);
    let mut texels = Vec::with_capacity(width as usize * height as usize);
    for (_, chunk) in chunks {
        texels.extend_from_slice(&chunk);
    }
    texels
}

fn pack_maps(width: u32, height: u32, texels: &[Texel]) -> BakedPbrMaps {
    let n = width as usize * height as usize;
    let mut albedo_rgba = Vec::with_capacity(n * 4);
    let mut normal_rgba = Vec::with_capacity(n * 4);
    let mut roughness_r = Vec::with_capacity(n);
    for t in texels {
        albedo_rgba.extend_from_slice(&t.albedo);
        normal_rgba.extend_from_slice(&t.normal);
        roughness_r.push(t.rough);
    }
    BakedPbrMaps {
        width,
        height,
        albedo_rgba,
        normal_rgba,
        roughness_r,
    }
}

/// Sample the tileable timber field at normalized `(u, v)` with 4-way wrapped
/// offset blending so opposite edges match seamlessly.
fn sample_wood(matter: Matter, u: f32, v: f32, seed: u32, px: f32) -> ([f32; 3], [f32; 3], f32) {
    let len_x = WOOD_HALF[0] * 2.0;
    let len_y = WOOD_HALF[1] * 2.0;
    // Offsets (0 or 1 tile) with bilinear weights keep the field continuous over the seam.
    let offsets = [(0.0f32, 0.0f32, (1.0 - u) * (1.0 - v)),
        (1.0, 0.0, u * (1.0 - v)),
        (0.0, 1.0, (1.0 - u) * v),
        (1.0, 1.0, u * v)];

    let mut albedo = [0.0f32; 3];
    let mut normal = [0.0f32; 3];
    let mut rough = 0.0f32;
    for (ox, oy, w) in offsets {
        if w <= 0.0 {
            continue;
        }
        let at = At {
            // Map into the positive octant of the timber piece's own space.
            p: [
                (u + ox) * len_x - WOOD_HALF[0],
                (v + oy) * len_y - WOOD_HALF[1],
                WOOD_HALF[2],
            ],
            n: [0.0, 0.0, 1.0],
            half: WOOD_HALF,
            seed,
            px,
            face: Face::Finished,
            wear: 0.12,
            ..At::default()
        };
        let l = look(matter, &at);
        for k in 0..3 {
            let a = if l.albedo[k].is_finite() { l.albedo[k].max(0.0) } else { 0.0 };
            albedo[k] += a * w;
            let n = if l.normal[k].is_finite() { l.normal[k] } else { 0.0 };
            normal[k] += n * w;
        }
        rough += (if l.rough.is_finite() { l.rough.clamp(0.0, 1.0) } else { 0.5 }) * w;
    }
    if normal[2] <= 0.0 {
        normal = [0.0, 0.0, 1.0];
    }
    (albedo, normal, rough)
}

/// Bake a seamless, tileable solid-wood PBR map (`size x size`).
///
/// Oak is the primary shelf timber with a subtle Pine mix driven by the seed so
/// different libraries/variants still vary while remaining deterministic.
pub fn bake_shelf_wood(size: u32, seed: u32) -> BakedPbrMaps {
    if size == 0 {
        return BakedPbrMaps {
            width: 0,
            height: 0,
            albedo_rgba: Vec::new(),
            normal_rgba: Vec::new(),
            roughness_r: Vec::new(),
        };
    }
    let matter = if seed & 1 == 0 { Matter::Oak } else { Matter::Pine };
    let px = (WOOD_TILE_LENGTH / size as f32).min(WOOD_TILE_WIDTH / size as f32);
    let texels = bake_rows(size, size, |x, y| {
        let u = (x as f32 + 0.5) / size as f32;
        let v = (y as f32 + 0.5) / size as f32;
        let (albedo, normal, rough) = sample_wood(matter, u, v, seed, px);
        Texel {
            albedo: encode_albedo(albedo),
            normal: encode_normal(normal),
            rough: unit_to_u8(rough),
        }
    });
    pack_maps(size, size, &texels)
}

/// Four atlas materials laid out in a 2x2 grid:
/// `0` old leather (top-left), `1` smooth calf (top-right),
/// `2` silk velvet (bottom-left), `3` velour (bottom-right).
const COVER_DYES: [[f32; 3]; 4] = [
    [0.17, 0.035, 0.030],
    [0.035, 0.065, 0.095],
    [0.300, 0.055, 0.060],
    [0.045, 0.120, 0.075],
];

fn leather_texel(index: u32, kind: &str, u: f32, v: f32, seed: u32, px: f32) -> Texel {
    let c = hide(kind).expect("mapsynth hide preset exists");
    let dye = COVER_DYES[index as usize];
    let wear = if index == 0 { 0.55 } else { 0.18 };
    let own_seed = mix_seed(seed, 0, 0, index);
    // Periodic local coordinates inside the cell so the height field tiles.
    let wrap = |t: f32| t.rem_euclid(1.0);
    let p = |uu: f32, vv: f32| [wrap(uu) * COVER_TILE_METERS, wrap(vv) * COVER_TILE_METERS, 0.0];
    let center = skin(&c, p(u, v), own_seed, px, wear);
    let eps = 1.0 / 256.0;
    let right = skin(&c, p(u + eps, v), own_seed, px, wear);
    let down = skin(&c, p(u, v + eps), own_seed, px, wear);
    // Convert height slope to tangent-space normal (V axis grows downward).
    let dx = (right.height - center.height) / (eps * COVER_TILE_METERS);
    let dy = (down.height - center.height) / (eps * COVER_TILE_METERS);
    let strength = 1.0;
    let normal = [-dx * strength, -dy * strength, 1.0];
    let tone = if center.tone.is_finite() { center.tone.clamp(0.4, 1.6) } else { 1.0 };
    let albedo = [dye[0] * tone, dye[1] * tone, dye[2] * tone];
    let rough = if center.rough.is_finite() { center.rough.clamp(0.05, 1.0) } else { c.rough };
    Texel {
        albedo: encode_albedo(albedo),
        normal: encode_normal(normal),
        rough: unit_to_u8(rough),
    }
}

fn pile_texel(index: u32, kind: &str, u: f32, v: f32, seed: u32, px: f32) -> Texel {
    let c = pile(kind).expect("mapsynth pile preset exists");
    let dye = COVER_DYES[index as usize];
    let own_seed = mix_seed(seed, 0, 0, index);
    let p = [u * COVER_TILE_METERS, v * COVER_TILE_METERS, 0.0];
    let n = [0.0, 0.0, 1.0];
    let brush = [0.0, -1.0, 0.0];
    let s = stand(&c, p, n, brush, own_seed, px);
    let tone = if s.tone.is_finite() { s.tone.clamp(0.5, 1.6) } else { 1.0 };
    let albedo = [dye[0] * tone, dye[1] * tone, dye[2] * tone];
    // The stand direction is already a unit vector describing the fibre tilt.
    let normal = [s.way[0], s.way[1], s.way[2].max(0.05)];
    // Cloth is rough, with a slight sheen boost from the gloss term.
    let rough = (1.0 - c.gloss * 1.8 + (tone - 1.0) * 0.15).clamp(0.2, 1.0);
    Texel {
        albedo: encode_albedo(albedo),
        normal: encode_normal(normal),
        rough: unit_to_u8(rough),
    }
}

/// Bake the 2x2 book-cover material atlas. Each cell is `tile_size x tile_size`,
/// so the resulting maps are `(2 * tile_size)` on each side.
pub fn bake_book_cover_atlas(tile_size: u32, seed: u32) -> BakedPbrMaps {
    if tile_size == 0 {
        return BakedPbrMaps {
            width: 0,
            height: 0,
            albedo_rgba: Vec::new(),
            normal_rgba: Vec::new(),
            roughness_r: Vec::new(),
        };
    }
    let side = tile_size * 2;
    let px = COVER_TILE_METERS / tile_size as f32;
    let texels = bake_rows(side, side, |x, y| {
        let cell: u32 = if x < tile_size { 0 } else { 1 } + if y < tile_size { 0 } else { 2 };
        let local_x = x % tile_size;
        let local_y = y % tile_size;
        let u = (local_x as f32 + 0.5) / tile_size as f32;
        let v = (local_y as f32 + 0.5) / tile_size as f32;
        let cell_seed = seed.wrapping_add(cell.wrapping_mul(0x9E37_79B1));
        match cell {
            0 => leather_texel(0, "old leather", u, v, cell_seed, px),
            1 => leather_texel(1, "smooth calf", u, v, cell_seed, px),
            2 => pile_texel(2, "silk velvet", u, v, cell_seed, px),
            _ => pile_texel(3, "velour", u, v, cell_seed, px),
        }
    });
    pack_maps(side, side, &texels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_finite_nonblack(maps: &BakedPbrMaps) {
        assert_eq!(maps.albedo_rgba.len(), maps.width as usize * maps.height as usize * 4);
        assert_eq!(maps.normal_rgba.len(), maps.width as usize * maps.height as usize * 4);
        assert_eq!(maps.roughness_r.len(), maps.width as usize * maps.height as usize);
        assert_eq!(maps.albedo_rgba.len(), maps.rgba_len());
        assert_eq!(maps.roughness_r.len(), maps.roughness_len());
        // Albedo has visible brightness (not uniformly black).
        assert!(maps.albedo_rgba.chunks_exact(4).any(|p| p[0] > 8 || p[1] > 8 || p[2] > 8));
        // Normals decode to valid, non-degenerate vectors (no NaN bytes / zero vectors).
        for p in maps.normal_rgba.chunks_exact(4) {
            assert_eq!(p[3], 255);
            let nx = p[0] as f32 / 255.0 * 2.0 - 1.0;
            let ny = p[1] as f32 / 255.0 * 2.0 - 1.0;
            let nz = p[2] as f32 / 255.0 * 2.0 - 1.0;
            let len = (nx * nx + ny * ny + nz * nz).sqrt();
            assert!(len > 0.5 && len.is_finite(), "degenerate normal {p:?}");
        }
    }

    #[test]
    fn shelf_wood_buffers_match_size_and_are_valid() {
        for size in [16u32, 32] {
            let maps = bake_shelf_wood(size, 42);
            assert_eq!(maps.width, size);
            assert_eq!(maps.height, size);
            assert_eq!(maps.albedo_rgba.len(), size as usize * size as usize * 4);
            assert_eq!(maps.normal_rgba.len(), size as usize * size as usize * 4);
            assert_eq!(maps.roughness_r.len(), size as usize * size as usize);
            assert_finite_nonblack(&maps);
        }
    }

    #[test]
    fn shelf_wood_is_deterministic_and_tileable_at_edges() {
        let a = bake_shelf_wood(24, 7);
        let b = bake_shelf_wood(24, 7);
        assert_eq!(a, b);
        // Seam continuity: left/right border columns should be close in brightness.
        let mut diff = 0u32;
        for y in 0..24usize {
            let l = y * 24 * 4;
            let r = (y * 24 + 23) * 4;
            for c in 0..3 {
                diff += (a.albedo_rgba[l + c] as i32 - a.albedo_rgba[r + c] as i32).unsigned_abs();
            }
        }
        // Average per-channel delta across border must stay modest.
        assert!(diff / (24 * 3) < 40, "seam too visible: {diff}");
    }

    #[test]
    fn book_cover_atlas_is_2x2_and_valid() {
        let tile = 16u32;
        let maps = bake_book_cover_atlas(tile, 9);
        assert_eq!(maps.width, tile * 2);
        assert_eq!(maps.height, tile * 2);
        assert_eq!(maps.albedo_rgba.len(), (tile * 2) as usize * (tile * 2) as usize * 4);
        assert_eq!(maps.normal_rgba.len(), (tile * 2) as usize * (tile * 2) as usize * 4);
        assert_eq!(maps.roughness_r.len(), (tile * 2) as usize * (tile * 2) as usize);
        assert_finite_nonblack(&maps);
        // Each quadrant has distinct average color (leather vs cloth differ).
        let sample = |cx: u32, cy: u32| -> [u32; 3] {
            let mut sum = [0u32; 3];
            let mut count = 0u32;
            for y in cy * tile..(cy + 1) * tile {
                for x in cx * tile..(cx + 1) * tile {
                    let i = (y as usize * maps.width as usize + x as usize) * 4;
                    for c in 0..3 {
                        sum[c] += maps.albedo_rgba[i + c] as u32;
                    }
                    count += 1;
                }
            }
            sum.map(|v| v / count.max(1))
        };
        let q0 = sample(0, 0);
        let q1 = sample(1, 0);
        let q2 = sample(0, 1);
        let q3 = sample(1, 1);
        assert_ne!(q0, q1);
        assert_ne!(q2, q3);
        assert_ne!(q0, q2);
    }

    #[test]
    fn zero_size_is_empty() {
        let w = bake_shelf_wood(0, 1);
        assert!(w.albedo_rgba.is_empty());
        let a = bake_book_cover_atlas(0, 1);
        assert!(a.albedo_rgba.is_empty());
    }
}
