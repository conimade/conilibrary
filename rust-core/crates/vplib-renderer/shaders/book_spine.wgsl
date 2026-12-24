// Book spine GPU-instanced render pipeline (T13).
//
// Renders the beveled unit spine mesh from mesh.rs once per frame with all
// visible SpineInstanceRaw records as a single draw_indexed batch. State flag
// bits drive the reading ribbon, read glow and search highlight pulse.

struct SpineUniforms {
    view_proj: mat4x4<f32>,
    camera_position: vec4<f32>,
    time_info: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> uniforms: SpineUniforms;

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
};

struct SpineVertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) atlas_uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) flags: f32,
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
    return output;
}

@fragment
fn fs_main(input: SpineVertexOutput) -> @location(0) vec4<f32> {
    let flags = u32(round(input.flags));
    let normal = normalize(input.world_normal);
    let light_dir = normalize(vec3<f32>(0.32, 0.55, 0.77));
    let diffuse = 0.46 + 0.54 * max(dot(normal, light_dir), 0.0);

    var base = input.color.rgb;
    let uv = input.uv;
    let edge = smoothstep(0.0, 0.12, uv.x) * smoothstep(0.0, 0.12, 1.0 - uv.x);
    base = base * mix(0.72, 1.0, edge);

    // The atlas offset is already carried to the fragment stage so T14 can
    // sample the glyph atlas without changing the instance contract.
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

    let final_color = clamp(base * diffuse + emissive, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(final_color, input.color.a);
}
