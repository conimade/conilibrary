// Page curl / page turn shader for the L3 reader.
//
// Samples two offscreen page textures (TexCurrent, TexNext) and composites
// them onto the swapchain using one of four modes:
//   0 = simulated 3D cylinder curl (drag/pointer driven)
//   1 = smooth cover slide
//   2 = vertical scroll
//   3 = dual-page spread curl hinged at the center spine (x = 0.5)
//       with a soft paper-spine gutter shadow
//
// Uniform layout (80 bytes, matches PageCurlUniform in render_pass.rs):
//   vec2<f32> screen_size       @ 0
//   vec2<f32> pointer_start     @ 8
//   vec2<f32> pointer_current   @ 16
//   f32       progress          @ 24
//   f32       radius            @ 28
//   f32       shadow_strength   @ 32
//   u32       mode              @ 36
//   f32       vertical_offset   @ 40
//   f32       encode_srgb       @ 44
//   f32       pad               @ 48..64
//   vec4<f32> paper_tint        @ 64

struct PageCurlUniform {
    screen_size: vec2<f32>,
    pointer_start: vec2<f32>,
    pointer_current: vec2<f32>,
    progress: f32,
    radius: f32,
    shadow_strength: f32,
    mode: u32,
    vertical_offset: f32,
    encode_srgb: f32,
    _pad1: f32,
    _pad2: f32,
    _pad3: f32,
    _pad4: f32,
    paper_tint: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: PageCurlUniform;
@group(0) @binding(1) var tex_current: texture_2d<f32>;
@group(0) @binding(2) var tex_next: texture_2d<f32>;
@group(0) @binding(3) var tex_sampler: sampler;

// V2.2 paper appearance (matches PaperAppearanceUniform, 64 bytes).
struct PaperAppearance {
    paper_color: vec4<f32>,
    text_color: vec4<f32>,
    secondary_text_color: vec4<f32>,
    // x: texture_intensity, y: texture_scale, z: page_aspect_ratio, w: is_dark_paper
    texture_params: vec4<f32>,
};

@group(1) @binding(0) var paper_tex: texture_2d<f32>;
@group(1) @binding(1) var paper_sampler: sampler;
@group(1) @binding(2) var<uniform> paper: PaperAppearance;

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let corner = corners[vertex_index];
    var out: VertexOutput;
    out.clip_position = vec4<f32>(corner, 0.0, 1.0);
    out.uv = vec2<f32>((corner.x + 1.0) * 0.5, (1.0 - corner.y) * 0.5);
    return out;
}

fn sample_clamped(tex: texture_2d<f32>, uv: vec2<f32>) -> vec3<f32> {
    let u = clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0));
    return textureSampleLevel(tex, tex_sampler, u, 0.0).rgb;
}

fn encode_srgb(c: vec3<f32>) -> vec3<f32> {
    let x = max(c, vec3<f32>(0.0));
    let lo = x * 12.92;
    let hi = 1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(hi, lo, x <= vec3<f32>(0.0031308));
}

// Logical page-local texture UV. The paper texture is bound to page geometry,
// never to screen pixels, so it deforms with the curling mesh. In dual-page
// spread mode the left and right pages tile independently.
fn paper_uv_for_page(uv: vec2<f32>) -> vec2<f32> {
    let scale = max(paper.texture_params.y, 0.1);
    let base_tiling = 4.0 / scale;
    if (params.mode == 3u) {
        let left = uv.x < 0.5;
        let local_x = select((uv.x - 0.5) * 2.0, uv.x * 2.0, left);
        let page_aspect = max(paper.texture_params.z * 0.5, 0.1);
        return vec2<f32>(local_x * page_aspect * base_tiling, uv.y * base_tiling);
    }
    let page_aspect = max(paper.texture_params.z, 0.1);
    return vec2<f32>(uv.x * page_aspect * base_tiling, uv.y * base_tiling);
}

struct PaperTap {
    grain: f32,
    micro_normal: vec2<f32>,
};

fn sample_paper(uv: vec2<f32>) -> PaperTap {
    let intensity = clamp(paper.texture_params.x, 0.0, 1.0);
    if (intensity <= 0.001) {
        return PaperTap(0.0, vec2<f32>(0.0, 0.0));
    }
    let texel = textureSampleLevel(paper_tex, paper_sampler, paper_uv_for_page(uv), 0.0);
    let signed_height = (texel.r - 0.5) * 2.0;
    let dark = paper.texture_params.w > 0.5;
    let grain_amp = select(0.08, 0.004, dark);
    let grain = signed_height * intensity * grain_amp;
    let micro = (texel.gb * 2.0 - 1.0) * intensity * 0.35;
    return PaperTap(grain, micro);
}

fn mode_curl(uv: vec2<f32>) -> vec3<f32> {
    let size = max(params.screen_size, vec2<f32>(1.0));
    let pixel = uv * size;
    let progress = clamp(params.progress, 0.0, 1.0);
    let drag = params.pointer_current - params.pointer_start;
    let drag_len = length(drag);

    var normal = vec2<f32>(-1.0, 0.0);
    var anchor = vec2<f32>(size.x * (1.0 - progress), size.y * 0.5);
    if (drag_len > 4.0) {
        // Normal points from the turned side into the remaining current page.
        normal = -drag / drag_len;
        anchor = params.pointer_current;
    }

    let radius = max(params.radius, 1.0);
    let s = dot(pixel - anchor, normal);
    let current_color = sample_clamped(tex_current, uv);
    let next_color = sample_clamped(tex_next, uv);

    // Fully flat current page.
    if (s >= radius) {
        return current_color;
    }

    // Fully turned side: next page with a soft shadow cast by the curl.
    if (s <= -radius) {
        let shadow_dist = max(-s - radius, 0.0);
        let shadow = params.shadow_strength * exp(-shadow_dist / (radius * 0.85));
        let factor = 1.0 - 0.72 * clamp(shadow, 0.0, 1.0);
        return next_color * factor;
    }

    // Cylinder surface: alpha 0 at +radius (flat current) to pi at -radius
    // (folded back over the next page).
    let alpha = acos(clamp(s / radius, -1.0, 1.0));
    let sin_alpha = sin(alpha);
    let cos_alpha = cos(alpha);

    // Map the projected cylinder position back onto the uncurled page.
    let source_s = radius - radius * alpha;
    let source_pixel = pixel + normal * (source_s - s);
    let source_uv = source_pixel / size;
    let sheet = sample_clamped(tex_current, source_uv);

    // Backside of the sheet shows through past the half-turn.
    let half_turn = 0.5 * 3.14159265;
    let back = smoothstep(half_turn - 0.16, half_turn + 0.16, alpha);
    let paper_tap = sample_paper(uv);
    let back_paper = clamp(params.paper_tint.rgb + vec3<f32>(paper_tap.grain), vec3<f32>(0.0), vec3<f32>(1.0));
    let backside_color = mix(sheet, back_paper, 0.78);
    var color = mix(sheet, backside_color, back);

    // Simple directional lighting across the bent sheet. The paper micro normal
    // perturbs the curling surface normal for diffuse and specular response.
    let surface_normal = normalize(vec3<f32>(normal.x * cos_alpha, normal.y * cos_alpha, sin_alpha)
        + vec3<f32>(paper_tap.micro_normal.x, paper_tap.micro_normal.y, 0.0));
    let light_dir = normalize(vec3<f32>(-0.35, -0.55, 0.76));
    let diffuse = clamp(dot(surface_normal, light_dir), 0.0, 1.0);
    let curved = smoothstep(0.0, 0.28, sin_alpha);
    let shade = 1.0 - (1.0 - (0.58 + 0.42 * diffuse)) * curved;
    color = color * shade;

    // Specular highlight along the crest, only on the front face.
    let half_vector = normalize(light_dir + vec3<f32>(0.0, 0.0, 1.0));
    let specular = pow(clamp(dot(surface_normal, half_vector), 0.0, 1.0), 28.0);
    color = color + vec3<f32>(specular * 0.22 * sin_alpha * (1.0 - back));

    // Soft contact shadow where the curled edge meets the next page.
    let edge_shadow = smoothstep(0.0, 0.35, back) * (1.0 - smoothstep(0.35, 1.0, back));
    let contact = exp(-(s + radius) / (radius * 0.18));
    color = color * (1.0 - 0.28 * edge_shadow * contact * params.shadow_strength);

    return color;
}

fn mode_smooth_cover(uv: vec2<f32>) -> vec3<f32> {
    let size = max(params.screen_size, vec2<f32>(1.0));
    let progress = clamp(params.progress, 0.0, 1.0);
    let eased = progress * progress * (3.0 - 2.0 * progress);
    let pixel = uv * size;
    let next_color = sample_clamped(tex_next, uv);

    let edge_x = size.x * (1.0 - eased);
    let soft = 2.0;
    let aa = 1.5 / size.x;

    // Rounded, slightly receding current page sliding off to the left.
    let scale = 1.0 - 0.015 * eased;
    let center = size * 0.5;
    let slide = vec2<f32>(eased * size.x, 0.0);
    let cur_pixel = (pixel - slide - center) / scale + center;
    let cur_uv = cur_pixel / size;
    let current_color = sample_clamped(tex_current, cur_uv);

    // Subtle shading on the trailing edge of the current page.
    let edge_band = smoothstep(size.x * 0.12, 0.0, edge_x - pixel.x);
    let shaded_current = current_color * (1.0 - 0.12 * edge_band);

    let inside = 1.0 - smoothstep(edge_x - soft, edge_x + soft, pixel.x);
    var color = mix(next_color, shaded_current, inside);

    // Shadow cast onto the next page just to the right of the cover edge.
    let shadow_dist = max(pixel.x - edge_x, 0.0);
    let shadow = params.shadow_strength
        * exp(-shadow_dist / (size.x * 0.055 + 1.0))
        * (1.0 - 0.65 * eased)
        * (1.0 - inside);
    color = color * (1.0 - 0.55 * clamp(shadow, 0.0, 1.0));

    // Keep the outer edge anti-aliased with the page content.
    let _edge = aa;
    return color;
}

fn mode_vertical_scroll(uv: vec2<f32>) -> vec3<f32> {
    let size = max(params.screen_size, vec2<f32>(1.0));
    let scroll = clamp(params.vertical_offset, 0.0, 1.0);
    let boundary = 1.0 - scroll;
    let aa = 1.5 / size.y;

    // Current page scrolls up by scroll, next page enters from the bottom.
    let cur_uv = vec2<f32>(uv.x, uv.y + scroll);
    let next_uv = vec2<f32>(uv.x, uv.y - boundary);
    let current_color = sample_clamped(tex_current, cur_uv);
    let next_color = sample_clamped(tex_next, next_uv);

    let blend = smoothstep(boundary - aa, boundary + aa, uv.y);
    var color = mix(current_color, next_color, blend);

    // Soft seam shadow along the page divide.
    let seam_dist = abs(uv.y - boundary) * size.y;
    let seam = params.shadow_strength * exp(-seam_dist / (size.y * 0.025 + 1.0));
    color = color * (1.0 - 0.32 * clamp(seam, 0.0, 1.0));

    return color;
}

// Soft spine binding shadow for dual-page spreads. Mirrors SpineGutter in
// dual_page.rs: gaussian core + quadratic falloff within +-0.022 of x = 0.5.
fn spine_gutter_shadow(uv: vec2<f32>) -> f32 {
    let d = abs(uv.x - 0.5) / 0.022;
    if (d >= 1.0) {
        return 0.0;
    }
    let falloff = 1.0 - d;
    return 0.72 * exp(-6.0 * d * d) + 0.28 * falloff * falloff;
}

// Dual-page spread turn: the right-hand leaf folds around the spine binding
// axis (x = 0.5) from right to left. TexCurrent holds the current spread
// (even left + odd right) and TexNext holds the next spread.
fn mode_spread_curl(uv: vec2<f32>) -> vec3<f32> {
    let size = max(params.screen_size, vec2<f32>(1.0));
    let progress = clamp(params.progress, 0.0, 1.0);
    let angle = progress * 3.14159265;
    let c = cos(angle);
    let s = sin(angle);
    let aa = 1.5 / size.x;

    // Base layer beneath the turning leaf: current left page remains visible
    // during the first half; the right side reveals the next right page.
    var color: vec3<f32>;
    if (c > 0.0 && uv.x < 0.5) {
        color = sample_clamped(tex_current, uv);
    } else {
        color = sample_clamped(tex_next, uv);
    }

    // Turning leaf footprint projected from the hinge.
    if (abs(c) > 0.0001) {
        let denom = 0.5 * c;
        let t = (uv.x - 0.5) / denom;
        if (t >= -aa && t <= 1.0 + aa) {
            let tc = clamp(t, 0.0, 1.0);
            // Gentle cylindrical bow compresses the sheet vertically.
            let y_uv = 0.5 + (uv.y - 0.5) * (1.0 + 0.025 * s * tc);
            var sheet: vec3<f32>;
            var shading: f32;
            if (c > 0.0) {
                // Front face of the lifted right page.
                let leaf_uv = vec2<f32>(0.5 + tc * 0.5, y_uv);
                sheet = sample_clamped(tex_current, leaf_uv);
                let fold_shade = 0.86 + 0.14 * smoothstep(0.0, 0.6, abs(c));
                let silhouette = 1.0 - 0.16 * smoothstep(0.82, 1.0, tc);
                shading = fold_shade * silhouette;
            } else {
                // Back face after the vertical: reveals next spread's left page.
                let leaf_uv = vec2<f32>(0.5 - tc * 0.5, y_uv);
                sheet = sample_clamped(tex_next, leaf_uv);
                let fold_shade = 0.78 + 0.16 * smoothstep(0.0, 0.7, abs(c));
                let silhouette = 1.0 - 0.14 * smoothstep(0.82, 1.0, tc);
                shading = fold_shade * silhouette;
            }
            let alpha = smoothstep(-aa, aa, t) * (1.0 - smoothstep(1.0 - aa, 1.0 + aa, t));
            color = mix(color, sheet * shading, alpha);
        }
    }

    // Soft contact shadow cast beneath the lifting leaf near the spine.
    let lift = sin(angle);
    let contact = exp(-abs(uv.x - 0.5) * 26.0) * lift;
    color = color * (1.0 - 0.22 * params.shadow_strength * contact);

    return color;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    var color: vec3<f32>;
    switch params.mode {
        case 1u: {
            color = mode_smooth_cover(in.uv);
        }
        case 2u: {
            color = mode_vertical_scroll(in.uv);
        }
        case 3u: {
            color = mode_spread_curl(in.uv);
        }
        default: {
            color = mode_curl(in.uv);
        }
    }
    if (params.mode == 3u) {
        let gutter = spine_gutter_shadow(in.uv);
        color = color * (1.0 - 0.16 * params.shadow_strength * gutter);
    }
    if (params.encode_srgb > 0.5) {
        color = encode_srgb(color);
    }
    return vec4<f32>(color, 1.0);
}
