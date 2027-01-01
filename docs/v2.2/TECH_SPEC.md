# ConiReader v2.2 技术规范文档（TECH_SPEC）

- **文档路径**：`docs/v2.2/TECH_SPEC.md`
- **文档版本**：V2.2.0
- **适用范围**：`vplib-common`、`vplib-reader`、`vplib-sync`、`vplib-ffi`、`app-reader`、`vplib-desktop-reader`

---

## 1. 总体架构与模块职责

v2.2 在保持阅读内核与 3D 书房解耦的前提下，围绕**纸张底色、文字色彩、纸张纹路**三向正交解耦改造数据层、着色器管线与跨端界面：

1. **共享数据层（`vplib-common`）**：新增独立外观结构体、SQLite 迁移脚本、HEX/sRGB 线性色彩转换、WCAG 对比度计算及派生色算法。
2. **渲染内核（`vplib-reader`）**：实现零均值程序化纸纹图集烘焙与磁盘缓存、修改 `page_curl.wgsl` 片段着色器以支持逻辑页面 UV 采样与双极光照凹凸、更新 `glyphon` 文本颜色状态。
3. **局域网同步（`vplib-sync`）**：将新增外观字段纳入基于 `updated_at_ms` 的 Last-Write-Wins 增量合并协议。
4. **跨端宿主（`vplib-ffi` / `app-reader` / `vplib-desktop-reader`）**：暴露统一 FFI/状态接口，分别以 Jetpack Compose 与 `egui` 实现三标签页外观面板与实时取色器。

---

## 2. 共享数据模型与持久化（`vplib-common`）

### 2.1 核心配置结构

```rust
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum PaperTextureId {
    None,
    Cotton,
    Xuan,
    Laid,
    Linen,
    Kraft,
}

impl Default for PaperTextureId {
    fn default() -> Self {
        Self::Cotton
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ReaderAppearanceConfig {
    pub paper_color_preset: Option<String>,
    pub paper_color_hex: String,
    pub custom_paper_history: Vec<String>,

    pub text_color_preset: Option<String>,
    pub text_color_hex: String,
    pub custom_text_history: Vec<String>,

    pub paper_texture_id: PaperTextureId,
    pub texture_intensity: f32,
    pub texture_scale: f32,

    pub updated_at_ms: i64,
}

impl Default for ReaderAppearanceConfig {
    fn default() -> Self {
        Self {
            paper_color_preset: Some("ivory".to_string()),
            paper_color_hex: "#FBF9F5".to_string(),
            custom_paper_history: Vec::new(),
            text_color_preset: Some("ink_black".to_string()),
            text_color_hex: "#181818".to_string(),
            custom_text_history: Vec::new(),
            paper_texture_id: PaperTextureId::Cotton,
            texture_intensity: 0.35,
            texture_scale: 1.0,
            updated_at_ms: 0,
        }
    }
}
```

- **历史色维护约束**：`custom_paper_history` 与 `custom_text_history` 写入时执行大写规范化（`#RRGGBB`）与 LRU 去重截断（最多保留 4 项）。
- **参数钳制约束**：`texture_intensity` 在加载与更新时钳制到 `0.0..=1.0`；`texture_scale` 钳制到 `0.5..=2.0`。

### 2.2 SQLite 迁移与兼容

在阅读器偏好表 `reader_preferences` 中通过幂等检查执行 `ALTER TABLE` 增量迁移：

- `paper_color_preset TEXT`
- `paper_color_hex TEXT NOT NULL DEFAULT '#FBF9F5'`
- `custom_paper_history_json TEXT NOT NULL DEFAULT '[]'`
- `text_color_preset TEXT`
- `text_color_hex TEXT NOT NULL DEFAULT '#181818'`
- `custom_text_history_json TEXT NOT NULL DEFAULT '[]'`
- `paper_texture_id TEXT NOT NULL DEFAULT 'cotton'`
- `texture_intensity REAL NOT NULL DEFAULT 0.35`
- `texture_scale REAL NOT NULL DEFAULT 1.0`
- `appearance_updated_at_ms INTEGER NOT NULL DEFAULT 0`

若检测到旧版 `theme_mode` 字段且 `appearance_updated_at_ms == 0`，启动时执行一次性映射迁移（如旧深色模式映射为 `#1E2022` 纸色与 `#C8CCD0` 字色），随后以新三向解耦字段为准。

---

## 3. 色彩空间转换、派生色与对比度算法

### 3.1 sRGB 与线性空间转换

传入 wgpu Uniform Buffer 前，必须将 8-bit HEX 转换为线性光空间 `[f32; 3]`，避免高光与纹路叠加出现伽马偏色：

```rust
pub fn srgb_channel_to_linear(c: u8) -> f32 {
    let s = (c as f32) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_channel_to_srgb(l: f32) -> u8 {
    let clamped = l.clamp(0.0, 1.0);
    let s = if clamped <= 0.0031308 {
        clamped * 12.92
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round() as u8
}
```

### 3.2 次级元素自动派生色

为避免界面暴露过多微调色值，内核根据当前 `paper_lin` 与 `text_lin` 实时计算 `ResolvedAppearancePalette`：

- **正文主色**：`text_lin`
- **页眉 / 页脚 / 页码**：线性插值 `mix(paper_lin, text_lin, 0.50)`
- **引用块竖线 / 分割线 / 表格框线**：线性插值 `mix(paper_lin, text_lin, 0.22)`
- **批注高亮底色**：根据纸张相对亮度 `L_paper > 0.18` 判定浅/深底色模式：
  - 浅色纸：低透明正片叠底感叠色（Alpha `0.28`）。
  - 深色纸：低饱和度柔光提亮叠色（Alpha `0.22`）。
- **双页中缝装订阴影（Gutter Shadow）**：在纸面基础色上乘以平滑衰减系数 `1.0 - gutter_factor * shadow_strength`，深色纸下将 `shadow_strength` 衰减至 `0.35` 以防止中缝死黑。

### 3.3 WCAG 2.1 对比度校验与一键优化

根据相对亮度公式：

$$
L = 0.2126 \cdot R_{\text{lin}} + 0.7152 \cdot G_{\text{lin}} + 0.0722 \cdot B_{\text{lin}}
$$

计算对比度比值：

$$
\text{Ratio} = \frac{\max(L_{\text{paper}}, L_{\text{text}}) + 0.05}{\min(L_{\text{paper}}, L_{\text{text}}) + 0.05}
$$

- 当 `Ratio < 3.0` 时，返回低对比度告警状态及建议修复色 `suggested_text_hex`。
- **一键亮度修复算法**：将当前 `text_color_hex` 转换至 HSL 空间，锁定色相 `H` 与饱和度 `S`，根据 `L_paper` 决定向暗部（`L -> 0.0`）或亮部（`L -> 1.0`）执行 16 步二分搜索，找到满足 `Ratio >= 4.5` 且离原明度最近的 `L'` 还原输出。

---

## 4. 程序化纸纹生成与 wgpu 渲染管线（`vplib-reader`）

### 4.1 离线程序化纹理烘焙与磁盘缓存

首次选择非空纸纹时，由 Rust 后台工作线程（`tokio::task::spawn_blocking`）生成 512×512 无缝平铺 `RGBA8Unorm` 贴图，并以原子写入（临时文件 + rename）缓存至 `<app_cache_dir>/paper_textures/paper_tex_v1_<id>.bin`：

- **通道编码协议**：
  - `R`：零均值高度偏移（128 为中性零点，抑制全局直流偏移）。
  - `G`：切线空间微法线 `nx`（`128 + nx * 127`）。
  - `B`：切线空间微法线 `ny`（`128 + ny * 127`）。
  - `A`：微观粗糙度调制权重。

- **各材质生成规则**（均基于周期性边界坐标 `(u, v) in [0, 1)^2` 保证四边无缝）：
  1. `none`：跳过纹理采样，常量返回零偏移。
  2. `cotton`（细棉纸）：3 层八度周期性 Simplex 噪声 + 高频微粒随机扰动。
  3. `xuan`（宣纸/桑皮）：低频云絮状周期 Perlin 噪声 + 120 条周期环绕二次贝塞尔植物纤维曲线。
  4. `laid`（复古罗纹）：横向高频正弦条纹（周期 4px）× 纵向低频链纹（周期 48px）+ 微扰噪声。
  5. `linen`（亚麻布纹）：正交经纬方向交织三角波高度场，模拟纺织经纬压纹。
  6. `kraft`（粗牛皮）：多尺度周期 Worley 细胞噪声 + 纤维方向拉伸滤波。

### 4.2 Uniform Buffer 与 BindGroup 布局

在 `page_curl.wgsl` 的页面材质 Uniform 结构体中按 16 字节对齐扩展：

```wgsl
struct PageMaterialUniform {
    paper_color_lin: vec4<f32>,
    text_color_lin: vec4<f32>,
    secondary_text_lin: vec4<f32>,
    // x: texture_intensity (0..1), y: texture_scale (0.5..2.0),
    // z: page_aspect_ratio (width / height), w: has_texture (0.0 or 1.0)
    texture_params: vec4<f32>,
};
```

- **采样器配置**：`AddressMode::Repeat`、`MagFilter::Linear`、`MinFilter::Linear`、`MipmapFilter::Linear`。
- **GPU 缓存策略**：`PaperTextureManager` 最多驻留 2 张活跃 `wgpu::Texture`（单张 512×512 `RGBA8Unorm` 含 Mipmap 约 1.33 MB，严格 `<= 4 MB`），超限按 LRU 销毁旧纹理。

### 4.3 page_curl.wgsl 片段着色器核心合成逻辑

纸纹采样坐标必须绑定在页面几何体局部 UV（`in.page_uv`），严禁使用屏幕空间坐标，确保 3D 翻页卷曲时纸纹随网格顶点同步形变：

```wgsl
@fragment
fn fs_page_curl(in: VertexOutput) -> @location(0) vec4<f32> {
    var base_albedo = mat.paper_color_lin.rgb;
    var micro_normal = vec2<f32>(0.0, 0.0);

    if (mat.texture_params.w > 0.5 && mat.texture_params.x > 0.001) {
        let base_tiling = 4.0 / max(mat.texture_params.y, 0.1);
        let tiled_uv = in.page_uv * vec2<f32>(mat.texture_params.z * base_tiling, base_tiling);
        let texel = textureSample(paper_tex, paper_sampler, tiled_uv);

        // 零均值双极性高度偏移（深色/纯黑纸张下依然保留细腻起伏且最高亮度受控）
        let signed_height = (texel.r - 0.5) * 2.0;
        let grain_offset = signed_height * mat.texture_params.x * 0.08;
        base_albedo = clamp(base_albedo + vec3<f32>(grain_offset), vec3<f32>(0.0), vec3<f32>(1.0));

        micro_normal = (texel.gb * 2.0 - 1.0) * mat.texture_params.x * 0.35;
    }

    // 将切线微法线叠加至页面卷曲曲面法线参与漫反射与高光计算
    let perturbed_normal = normalize(in.world_normal + vec3<f32>(micro_normal.x, micro_normal.y, 0.0));
    let lit_color = compute_page_curl_lighting(base_albedo, perturbed_normal, in.curl_shadow, in.gutter_shadow);

    return vec4<f32>(lit_color, 1.0);
}
```

- **文字抗锯齿保护**：页面底板（含纸纹与装订阴影）渲染完成后，在其上以预乘 Alpha 混合 `glyphon` 字形图集与选区高亮，确保小字号汉字边缘锐利无干扰。

---

## 5. 跨端接口与同步契约

### 5.1 局域网同步（`vplib-sync`）

- 在现有 QUIC 同步状态载荷 `SyncPayload::Preferences` 中附带序列化后的 `ReaderAppearanceConfig`。
- 接收端对比 `remote.updated_at_ms > local.updated_at_ms`：若远端更新，则原子写入本地 SQLite 并向活跃的 `vplib-reader` 实例派发 `ReaderCommand::ReloadAppearance(config)`，在不中断排版的前提下实时更新 GPU Uniform 与纹理绑定。

### 5.2 FFI 与双端 UI 集成

- **`vplib-ffi`**：导出 `get_reader_appearance()`、`update_reader_appearance(config)`、`check_appearance_contrast(paper_hex, text_hex)` 与 `optimize_text_contrast(paper_hex, text_hex)`。
- **Windows（`vplib-desktop-reader` / `egui`）**：外观弹窗顶部提供快捷组合胶囊栏，下方为“纸张颜色 / 文字颜色 / 纸张纹路”三标签页；拖动取色器或滑块时以帧同步节流更新 Uniform（0 重排），松开鼠标后异步落盘。
- **Android（`app-reader` / Jetpack Compose）**：底部半屏外观抽屉固定高度（保留上方 `>= 55%` 正文实时预览区），三标签切换平滑无跳动，对比度 `< 3.0` 时底部内嵌警告横幅与一键优化按钮。

---

## 6. 性能与质量验收基准

1. **烘焙与加载延迟**：单张 512×512 纸纹 CPU 首次烘焙耗时 `<= 25 ms`，磁盘缓存命中加载耗时 `<= 15 ms`；颜色或滑块调节触发重绘延迟 `< 16 ms`。
2. **显存占用**：单张 `RGBA8Unorm` 纹理（含 Mipmap）显存占用 `<= 4 MB`，LRU 缓存上限 2 张，切换无显存泄漏。
3. **跨端色彩一致性**：Android（Vulkan/GLES）与 Windows（DX12/Vulkan）均在线性光空间完成混合输出，无 sRGB 双重伽马发灰问题。

---

## 7. 后续实现顺序（建议）

`docs/v2.2/PRD.md`、`docs/v2.2/TECH_SPEC.md` 和 `TASKS.md` 均已完整输出。准备开始编码实现时，可按任务顺序执行：

- 从**阶段一**（`T-2201 ~ T-2203`：`vplib-common` 配置结构、线性色彩/WCAG 对比度数学与 SQLite 迁移）开始。
- 直接编写**阶段二**（`T-2204 ~ T-2206`：程序化无缝纸纹烘焙器 `paper_baker.rs` 与 `page_curl.wgsl` 融合代码）。

---

## 8. V2.2.0 实现归档（T-2201 ~ T-2210）

| 模块 | 文件 | 说明 |
| --- | --- | --- |
| `vplib-common` | `src/config/appearance.rs`、`src/config/color_math.rs`、`src/db/settings.rs` | 三向解耦配置、线性色彩/WCAG 对比度与一键修复、`reader_preferences` 增量迁移与原子持久化 |
| `vplib-reader` | `src/texture/paper_baker.rs`、`src/texture/gpu_paper.rs`、`shaders/page_curl.wgsl`、`src/render_pass.rs` | 512×512 周期性程序化纸纹烘焙与 BLAKE3 版本化磁盘缓存、GPU LRU 纹理管理器与 64 字节 Uniform、翻页/页面着色器纸纹采样 |
| `vplib-sync` | `src/sync_payload.rs` | `SyncPayload::Preferences` MessagePack 载荷与 `merge_appearance_lww` 确定性 LWW 合并 |
| `vplib-ffi` | `src/{reader_api.rs,dto.rs,vplib.udl}` | UniFFI 外观 DTO/预设/对比度 API、远端合并与回调流 |
| Android | `core-common/.../ReaderAppearanceBridge.kt`、`app-reader/.../ui/settings/AppearanceBottomSheet.kt` | Compose 半屏外观抽屉、HSV/HEX 取色、纸纹网格、对比度横幅、SharedPreferences 持久化与跳转 Intent 参数 |
| Windows | `vplib-desktop-reader/src/ui/{appearance_panel.rs,reader_hud.rs}` | egui 外观设置页（快捷预设、三标签、HSV 色盘、历史色、纸纹卡片与双滑块），接入 HUD 与 SQLite 持久化 |
| 测试 | `rust-core/crates/vplib-ffi/tests/reader_appearance_test.rs` | 端到端回归：独立切换、重启持久化、低对比修复、离线纸纹缓存、同步合并 |

版本号已更新至 `v2.2.0`；未在真机与 Windows 窗口内完成人工帧率/布局验收。
