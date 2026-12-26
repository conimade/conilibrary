// Instanced SDF rounded-rectangle shader for the reader decoration layer.
// Draws code block backgrounds, blockquote boxes/borders and inline-code
// capsules before the glyphon text pass inside the same render pass.

struct QuadUniform {
    screen_size: vec2<f32>,
    _padding: vec2<f32>,
};

@group(0) @binding(0) var<uniform> quad: QuadUniform;

struct QuadInstance {
    @location(0) rect: vec4<f32>,
    @location(1) bg_color: vec4<f32>,
    @location(2) border_color: vec4<f32>,
    @location(3) border_width: f32,
    @location(4) corner_radius: f32,
    @location(5) corner_radius_bottom: f32,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) bg_color: vec4<f32>,
    @location(3) border_color: vec4<f32>,
    @location(4) border_width: f32,
    @location(5) corner_radius: f32,
    @location(6) corner_radius_bottom: f32,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32, instance: QuadInstance) -> VertexOutput {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let corner = corners[vertex_index];
    let position_px = instance.rect.xy + corner * instance.rect.zw;
    let screen = max(quad.screen_size, vec2<f32>(1.0));
    let ndc = vec2<f32>(
        position_px.x / screen.x * 2.0 - 1.0,
        1.0 - position_px.y / screen.y * 2.0,
    );

    var out: VertexOutput;
    out.clip_position = vec4<f32>(ndc, 0.0, 1.0);
    out.local = corner * instance.rect.zw;
    out.size = instance.rect.zw;
    out.bg_color = instance.bg_color;
    out.border_color = instance.border_color;
    out.border_width = instance.border_width;
    out.corner_radius = instance.corner_radius;
    out.corner_radius_bottom = instance.corner_radius_bottom;
    return out;
}

fn rounded_box_sdf(p: vec2<f32>, half_size: vec2<f32>, radius_in: f32) -> f32 {
    let radius = min(max(radius_in, 0.0), min(half_size.x, half_size.y));
    let q = abs(p) - half_size + vec2<f32>(radius);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let half_size = in.size * 0.5;
    let centered = in.local - half_size;
    // Top corners use corner_radius, bottom corners use corner_radius_bottom
    // so a code block split across pages keeps the correct half rounding.
    let radius = select(in.corner_radius, in.corner_radius_bottom, in.local.y > half_size.y);
    let dist = rounded_box_sdf(centered, half_size, radius);
    let aa = 0.75;
    let coverage = smoothstep(aa, -aa, dist);

    var color = in.bg_color;
    if (in.border_width > 0.0 && in.border_color.a > 0.0) {
        let border_mask = smoothstep(-in.border_width + aa, -in.border_width - aa, dist);
        color = mix(color, in.border_color, border_mask);
    }
    return vec4<f32>(color.rgb, color.a * coverage);
}
