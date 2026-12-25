// L1 shelf-top category labels: textured ink quads laid on top of every shelf block.

struct L1Uniforms {
    view_proj: mat4x4<f32>,
};

@group(0) @binding(0)
var<uniform> uniforms: L1Uniforms;

@group(0) @binding(1)
var label_texture: texture_2d<f32>;

@group(0) @binding(2)
var label_sampler: sampler;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    var output: VertexOutput;
    output.clip_position = uniforms.view_proj * vec4<f32>(input.position, 1.0);
    output.uv = input.uv;
    return output;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let sample = textureSample(label_texture, label_sampler, input.uv);
    // Ink colour in linear space (dark brown) tinted by glyph coverage.
    let ink = vec4<f32>(0.020, 0.008, 0.004, 1.0);
    return vec4<f32>(ink.rgb, sample.a * 0.92);
}
