// Book spine GPU-instanced render pipeline (T13) with procedural PBR cover
// materials (T48).
//
// Renders the beveled unit spine mesh from mesh.rs once per frame with all
// visible SpineInstanceRaw records as a single draw_indexed batch. Each
// instance selects one quadrant of the 2x2 cover atlas (old leather, smooth
// calf, silk velvet, velour) via `material_id`, perturbs its normal with the
// tangent-space normal map and shades with a GGX micro-facet lobe using the
// sampled roughness map. State flag bits drive the reading ribbon, read glow
// and search highlight pulse.

struct SpineUniforms {
    view_proj: mat4x4<f32>,
    camera_position: vec4<f32>,
    // x = time seconds, y = 1.0 when the swapchain format is sRGB.
    time_info: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> uniforms: SpineUniforms;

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

struct SpineVertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) model_0: vec4<f32>,
    @location(4) model_1: vec4<f32>,
    @location(5) model_2: vec4<f32>,
    @location(6) model_3: vec4<f32>,
    @location(7) scale: vec4<f32>,
    @location(8) color: vec4<f32>,
    @location(9) atlas_uv_offset: vec2<f32>,
    @location(10) flags: u32,
    @location(11) material_id: u32,
};

struct SpineVertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) atlas_uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) flags: f32,
    @location(5) world_pos: vec3<f32>,
    @location(6) material_id: f32,
};

@vertex
fn vs_main(input: SpineVertexInput) -> SpineVertexOutput {
    let model = mat4x4<f32>(input.model_0, input.model_1, input.model_2, input.model_3);
    let scaled = vec3<f32>(
        input.position.x * input.scale.x,
        input.position.y * input.scale.y,
        input.position.z * input.scale.z,
    );
    let world_position = model * vec4<f32>(scaled, 1.0);
    var output: SpineVertexOutput;
    output.clip_position = uniforms.view_proj * world_position;
    output.world_normal = normalize((model * vec4<f32>(input.normal, 0.0)).xyz);
    output.uv = input.uv;
    output.atlas_uv = input.uv + input.atlas_uv_offset;
    output.color = input.color;
    output.flags = f32(input.flags);
    output.world_pos = world_position.xyz;
    output.material_id = f32(input.material_id);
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
    if (uniforms.time_info.y > 0.5) {
        return clamped;
    }
    return pow(clamped, vec3<f32>(1.0 / 2.2));
}

@fragment
fn fs_main(input: SpineVertexOutput) -> @location(0) vec4<f32> {
    let flags = u32(round(input.flags));
    let geom_normal = normalize(input.world_normal);
    let uv = input.uv;

    // Select one quadrant of the 2x2 book-cover atlas. The tileable leather
    // / cloth pattern repeats inside the cell without bleeding across cells.
    let cell = min(u32(round(input.material_id)), 3u);
    let cell_col = f32(cell % 2u);
    let cell_row = f32(cell / 2u);
    let local_uv = clamp(fract(uv), vec2<f32>(0.004), vec2<f32>(0.996));
    let cover_uv = vec2<f32>((cell_col + local_uv.x) * 0.5, (cell_row + local_uv.y) * 0.5);

    let cover_albedo = textureSample(cover_albedo_tex, cover_sampler, cover_uv).rgb;
    let raw_normal = textureSample(cover_normal_tex, cover_sampler, cover_uv).xyz * 2.0 - vec3<f32>(1.0);
    let roughness = clamp(textureSample(cover_roughness_tex, cover_sampler, cover_uv).r, 0.06, 1.0);
    let normal = cotangent_normal(geom_normal, input.world_pos, cover_uv, raw_normal);

    // Edge softening keeps the beveled spine shape readable.
    let edge = smoothstep(0.0, 0.12, uv.x) * smoothstep(0.0, 0.12, 1.0 - uv.x);
    let edge_factor = mix(0.72, 1.0, edge);

    // Category colour tinted by the atlas leather/cloth detail.
    var base = input.color.rgb * (0.45 + cover_albedo * 4.2) * edge_factor;

    let atlas_luma = 0.97 + 0.03 * fract(input.atlas_uv.x + input.atlas_uv.y);
    base = base * atlas_luma;

    var emissive = vec3<f32>(0.0);

    // Bit 0: red/gold bookmark ribbon peeking from the top of the spine.
    if ((flags & 1u) != 0u) {
        if (uv.y < 0.22) {
            let red = vec3<f32>(0.72, 0.05, 0.08);
            let gold = vec3<f32>(1.0, 0.72, 0.20);
            let is_gold = uv.y < 0.11;
            let ribbon = select(red, gold, is_gold);
            base = mix(base, ribbon, 0.94);
        }
    }

    // Bit 1: subtle golden glow along the bottom edge for finished books.
    if ((flags & 2u) != 0u) {
        let glow = smoothstep(0.76, 1.0, uv.y);
        emissive += vec3<f32>(1.0, 0.68, 0.20) * glow * 0.85;
    }

    // Bit 2: pulsing search highlight so located spines stand out.
    if ((flags & 4u) != 0u) {
        let pulse = 0.55 + 0.45 * sin(uniforms.time_info.x * 5.5);
        let highlight = vec3<f32>(1.0, 0.86, 0.36);
        base = mix(base, highlight, 0.30 + 0.34 * pulse);
        emissive += highlight * (0.20 + 0.36 * pulse);
    }

    let view_dir = normalize(uniforms.camera_position.xyz - input.world_pos);
    let light_dir = normalize(vec3<f32>(0.32, 0.55, 0.77));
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

    let diffuse = 0.46 + 0.54 * ndl;
    let lit = base * diffuse + specular * ndl * ndl * vec3<f32>(1.0, 0.96, 0.90) + emissive;
    return vec4<f32>(encode_for_target(lit), input.color.a);
}
