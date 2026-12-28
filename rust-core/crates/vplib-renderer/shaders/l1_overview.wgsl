// L1 library overview pass (T10) with procedural PBR shelf-wood shading (T48).
//
// Draws the wood floor tile grid, the 21 category shelf blocks grouped in
// A~E zone colours, the central pinned-book ring platform, the entrance,
// the service desk and the right-side reading area. A second draw uses the
// same pipeline for the bright click-selection outline geometry.
//
// Surfaces are flat-shaded geometry without explicit tangents, so the
// fragment stage reconstructs the geometric normal from screen-space
// derivatives and builds a cotangent frame for the tiled wood normal map.
// Lighting uses a single directional key light with a GGX specular lobe
// driven by the baked roughness map.

struct L1Uniforms {
    view_proj: mat4x4<f32>,
    // Near-plane point on the camera ray.
    view_origin: vec4<f32>,
    // x = 1.0 when the swapchain is sRGB, 0.0 for linear UNORM targets.
    params: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> uniforms: L1Uniforms;

@group(1) @binding(0)
var wood_albedo_tex: texture_2d<f32>;
@group(1) @binding(1)
var wood_normal_tex: texture_2d<f32>;
@group(1) @binding(2)
var wood_roughness_tex: texture_2d<f32>;
@group(1) @binding(3)
var cover_albedo_tex: texture_2d<f32>;
@group(1) @binding(4)
var cover_normal_tex: texture_2d<f32>;
@group(1) @binding(5)
var cover_roughness_tex: texture_2d<f32>;
@group(1) @binding(6)
var wood_sampler: sampler;
@group(1) @binding(7)
var cover_sampler: sampler;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) color: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) view_origin: vec3<f32>,
    @location(2) color: vec4<f32>,
};

// World-space tile extents of the shelf-wood map (must match material_synth).
const WOOD_TILE_LENGTH: f32 = 1.2;
const WOOD_TILE_WIDTH: f32 = 0.30;

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    var output: VertexOutput;
    output.clip_position = uniforms.view_proj * vec4<f32>(input.position, 1.0);
    output.world_pos = input.position;
    // Near-plane point on the camera ray; sufficient to orient two-sided
    // flat faces toward the viewer for lighting.
    output.view_origin = uniforms.view_origin.xyz;
    output.color = input.color;
    return output;
}

fn cotangent_normal(
    n: vec3<f32>,
    world_pos: vec3<f32>,
    uv: vec2<f32>,
    map_normal: vec3<f32>,
) -> vec3<f32> {
    let dp1 = dpdx(world_pos);
    let dp2 = dpdy(world_pos);
    let duv1 = dpdx(uv);
    let duv2 = dpdy(uv);
    let dp2perp = cross(dp2, n);
    let dp1perp = cross(n, dp1);
    let t = dp2perp * duv1.x + dp1perp * duv2.x;
    let b = dp2perp * duv1.y + dp1perp * duv2.y;
    let inv_max = inverseSqrt(max(max(dot(t, t), dot(b, b)), 1.0e-8));
    let tangent = t * inv_max;
    let bitangent = b * inv_max;
    return normalize(tangent * map_normal.x + bitangent * map_normal.y + n * map_normal.z);
}

fn ggx_distribution(ndh: f32, roughness: f32) -> f32 {
    let a = roughness * roughness;
    let a2 = a * a;
    let denom = ndh * ndh * (a2 - 1.0) + 1.0;
    return a2 / (3.14159265 * denom * denom + 1.0e-6);
}

fn smith_geometry(ndl: f32, ndv: f32, roughness: f32) -> f32 {
    let k = (roughness + 1.0) * (roughness + 1.0) / 8.0;
    let g1 = ndl / (ndl * (1.0 - k) + k + 1.0e-5);
    let g2 = ndv / (ndv * (1.0 - k) + k + 1.0e-5);
    return g1 * g2;
}

fn encode_for_target(linear_color: vec3<f32>) -> vec3<f32> {
    let clamped = clamp(linear_color, vec3<f32>(0.0), vec3<f32>(1.0));
    if (uniforms.params.x > 0.5) {
        return clamped;
    }
    return pow(clamped, vec3<f32>(1.0 / 2.2));
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let world_pos = input.world_pos;
    let dpx = dpdx(world_pos);
    let dpy = dpdy(world_pos);
    var geo_n = normalize(cross(dpx, dpy));
    let view_dir = normalize(input.view_origin - world_pos);
    if (dot(geo_n, view_dir) < 0.0) {
        geo_n = -geo_n;
    }

    let abs_n = abs(geo_n);
    var uv: vec2<f32>;
    if (abs_n.y >= abs_n.x && abs_n.y >= abs_n.z) {
        uv = vec2<f32>(world_pos.x / WOOD_TILE_LENGTH, world_pos.z / WOOD_TILE_WIDTH);
    } else if (abs_n.x >= abs_n.z) {
        uv = vec2<f32>(world_pos.z / WOOD_TILE_WIDTH, world_pos.y / WOOD_TILE_LENGTH);
    } else {
        uv = vec2<f32>(world_pos.x / WOOD_TILE_LENGTH, world_pos.y / WOOD_TILE_LENGTH);
    }

    let wood_albedo = textureSample(wood_albedo_tex, wood_sampler, uv).rgb;
    let raw_normal = textureSample(wood_normal_tex, wood_sampler, uv).xyz * 2.0 - vec3<f32>(1.0);
    let roughness = clamp(
        textureSample(wood_roughness_tex, wood_sampler, uv).r,
        0.06,
        1.0,
    );
    let normal = cotangent_normal(geo_n, world_pos, uv, raw_normal);

    // Keep the category/zone colour identity while letting wood grain show.
    let base = mix(
        input.color.rgb,
        input.color.rgb * (0.45 + wood_albedo * 1.9),
        0.60,
    );

    let light_dir = normalize(vec3<f32>(0.32, 0.78, 0.54));
    let half_vec = normalize(light_dir + view_dir);
    let ndl = max(dot(normal, light_dir), 0.0);
    let ndv = max(dot(normal, view_dir), 1.0e-4);
    let ndh = max(dot(normal, half_vec), 0.0);
    let vdh = max(dot(view_dir, half_vec), 0.0);

    let f0 = vec3<f32>(0.04);
    let fresnel = f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - vdh, 5.0);
    let distribution = ggx_distribution(ndh, roughness);
    let geometry = smith_geometry(ndl, ndv, roughness);
    let specular = distribution * geometry * fresnel / (4.0 * ndl * ndv + 1.0e-4);

    let diffuse = base * (0.30 + 0.70 * ndl);
    let spec = specular * ndl * vec3<f32>(1.0, 0.96, 0.90);
    let ambient = base * 0.22 * (0.55 + 0.45 * max(normal.y, 0.0));
    let lit = diffuse + spec + ambient;

    return vec4<f32>(encode_for_target(lit), input.color.a);
}
