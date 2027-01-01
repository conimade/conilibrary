struct PaperUniforms {
    base_color: vec4<f32>,      // 纸张用户自选底色 (线性空间 RGB)
    ink_color: vec4<f32>,       // 文字/墨水颜色 (线性空间 RGB)
    tex_scale_px: vec2<f32>,    // 纹理物理平铺尺寸 (默认 vec2(512.0, 512.0))
    relief_strength: f32,       // 微表面明暗起伏强度 [0.0, 1.0]，阅读推荐 0.15~0.35
    specular_strength: f32,     // 纸纤维微高光强度，默认 0.08
    ink_bleed: f32,             // 油墨边缘纤维渗透强度 [0.0, 1.0]
    _pad: vec3<f32>,
};

// 基于物理屏幕像素坐标的防拉伸纸张光照与底色解耦混合
fn eval_paper_albedo(
    page_pos_px: vec2<f32>,
    light_dir: vec3<f32>,
    view_dir: vec3<f32>,
    paper_tex: texture_2d<f32>,
    paper_sampler: sampler,
    u: PaperUniforms,
) -> vec3<f32> {
    let uv = page_pos_px / u.tex_scale_px;
    // 零均值高度差 [-0.5, 0.5]
    let h = textureSample(paper_tex, paper_sampler, uv).r - 0.5;

    // 利用屏幕空间偏导数实时重构微表面法线（无需额外法线贴图带宽亦可运行）
    let dpdx_h = dpdx(h) * u.relief_strength * 12.0;
    let dpdy_h = dpdy(h) * u.relief_strength * 12.0;
    let n = normalize(vec3<f32>(-dpdx_h, -dpdy_h, 1.0));

    // 漫反射微调与半程向量柔和高光
    let ndotl = clamp(dot(n, normalize(light_dir)), 0.0, 1.0);
    let half_vec = normalize(normalize(light_dir) + normalize(view_dir));
    let spec = pow(clamp(dot(n, half_vec), 0.0, 1.0), 16.0) * u.specular_strength;

    // 高度自遮蔽 (AO) + 微光照扰动，严格围绕 base_color 波动而不改变平均亮度
    let micro_shade = h * u.relief_strength * 0.35 + (ndotl - 0.7) * u.relief_strength * 0.25;
    return clamp(u.base_color.rgb * (1.0 + micro_shade) + vec3<f32>(spec), vec3<f32>(0.0), vec3<f32>(1.0));
}

// 文字字形 Alpha 与纸张纤维油墨渗透调制
fn blend_paper_ink(
    paper_rgb: vec3<f32>,
    glyph_coverage: f32,
    height_zero_mean: f32,
    u: PaperUniforms,
) -> vec3<f32> {
    // 凹陷处吸墨略多，凸起纤维处留白略明显
    let modulated_cov = clamp(
        glyph_coverage - height_zero_mean * u.ink_bleed * smoothstep(0.05, 0.95, glyph_coverage),
        0.0,
        1.0
    );
    return mix(paper_rgb, u.ink_color.rgb, modulated_cov);
}
