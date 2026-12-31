# 任务清单（TASKS.md）
 
 - [ ] windows/android 书架视图，应该 让书架支持。无限制拖放，当前拖 到顶部就拖不了。拖到底部也拖不了。
 - [ ] windows/android 书架上的书可以随意拖拽摆放到新的书架,就跟现实当中的书架一样我可以把书从书架的。三格第二列拖到第一个第三列。
 - [ ] windows/android 书的侧封文字要紧凑一点。现在他们的间隔太宽了。
 - [ ] windows/android 字体支持 TTF、OTF、TTC、OTC
 - [ ] windows/android 字体导入支持批量导入，支持导入文件夹。
 - [ ] windows/android 图书导入支持批量导入，支持导入文件夹。
 

# ConiLibrary / ConiReader V2.2 原子任务清单（TASKS.md）

> **目标**：实现阅读器“纸张底色、文字颜色、纸张纹路”三向完全解耦自定义、程序化无缝纸纹烘焙、`page_curl.wgsl` 物理级 3D 翻页贴合渲染，以及双端 UI 与局域网同步。
> **执行规范**：按序号顺序推进；每个任务完成后须通过对应模块的 `cargo test` / 平台编译检查后再进入下一项。
>   **文档路径**：`docs/v2.2/PRD.md`  `docs/v2.2/TECH_SPEC.md`

---

## 阶段一：`vplib-common` 数据模型、派生色与持久化（共享基座）

- [ ] **T-2201：定义 `ReaderAppearanceConfig` 三向解耦数据模型与预设常量**
  - **目标文件**：`rust-core/crates/vplib-common/src/config/appearance.rs`（及 `mod.rs` 导出）
  - **实现细节**：
    - 定义 `PaperTextureId` 枚举（`None`、`Cotton`、`Xuan`、`Laid`、`Linen`、`Kraft`）及序列化字符串映射。
    - 定义 `ReaderAppearanceConfig` 结构体，包含独立字段：`paper_color_preset`、`paper_color_hex`、`custom_paper_history`（最多 4 项 LRU）、`text_color_preset`、`text_color_hex`、`custom_text_history`（最多 4 项 LRU）、`paper_texture_id`、`texture_intensity`（`0.0..=1.0`）、`texture_scale`（`0.5..=2.0`）。
    - 提供 8 款内置纸张预设色板常量、7 款内置文字预设色板常量，以及 4 个快捷组合胶囊预设（默认象牙、古籍羊皮、护眼豆绿、夜间墨黑）。
  - **验收标准**：`cargo test -p vplib-common` 通过；缺失新字段的旧版 JSON 反序列化时自动回退至默认值（`#FBF9F5` + `#181818` + `Cotton` 0.35）。

- [ ] **T-2202：实现线性空间色彩转换、WCAG 对比度计算与语义派生色算法**
  - **目标文件**：`rust-core/crates/vplib-common/src/config/color_math.rs`
  - **实现细节**：
    - 实现 HEX 解析（支持 `#RRGGBB` 校验与容错）、sRGB ↔ 线性空间转换（`[f32; 3]`）及相对亮度（Relative Luminance）计算。
    - 实现 `wcag_contrast_ratio(paper_hex, text_hex) -> f32` 与 `suggest_readable_text_hex(paper_hex, text_hex) -> String`（保持文字色相与饱和度，二分搜索调整明度至对比度 ≥ 4.5）。
    - 实现 `ResolvedAppearancePalette` 派生结构：自动计算主/次文字色（`mix 0.50`）、分割线/引用框线色（`mix 0.22`）、以及适配深浅底色的批注高亮 RGBA。
  - **验收标准**：单元测试覆盖纯白/纯黑边界（对比度 21.0）、低对比度警告阈值（`< 3.0`）及一键亮度修复输出。

- [ ] **T-2203：SQLite 配置表迁移与 `vplib-sync` 跨设备外观同步适配**
  - **目标文件**：`rust-core/crates/vplib-common/src/db/settings.rs`、`rust-core/crates/vplib-sync/src/sync_payload.rs`
  - **实现细节**：
    - 为本地 SQLite（WAL）设置表增加向后兼容的外观字段读写与 LRU 自定义色板更新方法。
    - 将 `ReaderAppearanceConfig`（含最新时间戳 `updated_at_ms`）接入 `vplib-sync` 状态同步载荷，采用 LWW（Last-Write-Wins）冲突合并策略。
  - **验收标准**：双节点模拟同步单元测试验证修改纸色/字色/纸纹后可正确合并并覆盖旧时间戳配置。

---

## 阶段二：`vplib-reader` 程序化纸纹烘焙与 `wgpu` 渲染管线

- [ ] **T-2204：实现周期性（Seamless）程序化纸纹高度场与切线微法线烘焙器**
  - **目标文件**：`rust-core/crates/vplib-reader/src/texture/paper_baker.rs`
  - **实现细节**：
    - 基于周期性梯度噪声（Tileable Perlin/Simplex）与环绕距离场，为 `Cotton`、`Xuan`（随机长短植物纤维弧线 + 云絮）、`Laid`（横向密纹 + 纵向链纹）、`Linen`（正交经纬编织）、`Kraft`（粗颗粒与长纤维）生成 **512×512 无缝平铺贴图**。
    - 输出 `RGBA8Unorm` 纹理数据：`R` 通道为零均值灰度高度偏移（`128` 为中性零点，抑制直流分量避免整体偏暗），`G/B` 通道为切线空间微法线 `(nx, ny)`，`A` 通道为微观粗糙度权重。
    - 实现本地磁盘二进制缓存（带版本号与确定性种子校验，如 `paper_tex_v1_<id>.bin`），冷启动直接读取耗时 `< 15ms`。
  - **验收标准**：单元测试验证四边无缝拼接连续性（边界像素梯度无跳变）、零均值分布（均值在 `127.0..=129.0` 之间）及磁盘缓存读写一致性。

- [ ] **T-2205：构建 `PaperTextureManager` GPU 纹理缓存与 Uniform 绑定组**
  - **目标文件**：`rust-core/crates/vplib-reader/src/texture/gpu_paper.rs`
  - **实现细节**：
    - 管理 `wgpu::Texture`（开启 `AddressMode::Repeat` + 三线性过滤 Mipmap）与最多 2 张活跃纹理的 LRU 显存缓存（单张 ≤ 4MB）。
    - 定义 `#[repr(C)]` `PaperAppearanceUniform`（包含线性 `paper_color`、`text_color`、`secondary_text_color`、`texture_intensity`、`texture_scale`、`page_aspect_ratio`、`is_dark_paper`），支持拖动手柄时 0 重排实时更新 Buffer。
  - **验收标准**：切换纸纹与调节滑块时无内存泄漏，单张纹理显存占用 ≤ 4MB。

- [ ] **T-2206：改造 `page_curl.wgsl` 与正文文本着色器实现物理级纸纹融合**
  - **目标文件**：`rust-core/crates/vplib-reader/src/shaders/page_curl.wgsl`、`rust-core/crates/vplib-reader/src/renderer/page_pass.rs`
  - **实现细节**：
    - 在 `page_curl.wgsl` 中使用**逻辑页面局部 UV**（乘以 `texture_scale` 与页面宽高比校正）采样纸纹，确保 3D 翻页弯曲时纸纹随网格顶点同步形变，不产生屏幕空间滑动穿帮。
    - 采用**零均值线性偏置混合**叠加纸纹高度（在 `#000000` 纯黑底色上依然保留细腻起伏且最高亮度受控），并将贴图微法线扰动叠加到页面卷曲曲面法线上计算高光与环境光。
    - 在宽屏左右双页模式下保持左右页独立局部 UV 平铺，并将中缝装订阴影（Gutter Shadow）叠乘于纸纹之上；同步更新 `glyphon` 文本渲染颜色与批注高亮色。
  - **验收标准**：渲染测试验证纯黑、纯白与羊皮纸底色下翻页网格无接缝、无文字边缘模糊。

---

## 阶段三：跨平台 FFI 桥接与桌面/移动端 UI 交互

- [ ] **T-2207：暴露 `vplib-ffi`（UniFFI）与 `vplib-desktop-reader` 外观状态接口**
  - **目标文件**：`rust-core/crates/vplib-ffi/src/reader_api.rs`、`core-common/src/main/java/.../ReaderAppearanceBridge.kt`
  - **实现细节**：
    - 在 `vplib-ffi` 中暴露读取/更新 `ReaderAppearanceConfig`、获取预设列表、查询 WCAG 对比度及调用“一键优化字色亮度”的 UniFFI 接口。
    - 实现外观变更回调流，确保局域网同步到达时通知宿主 UI 与 `wgpu` 渲染线程热更新。
  - **验收标准**：`cargo build -p vplib-ffi --features reader` 编译通过，Kotlin 生成绑定代码无类型错误。

- [ ] **T-2208：Windows 桌面端（`vplib-desktop-reader` / `egui`）外观设置面板实现**
  - **目标文件**：`rust-core/crates/vplib-desktop-reader/src/ui/appearance_panel.rs`
  - **实现细节**：
    - 在 `egui` 阅读设置抽屉中实现“快捷组合胶囊栏”与“纸张颜色 / 文字颜色 / 纸张纹路”三段式切换页。
    - 集成紧凑型 HSV 色盘 + HEX 输入框 + 4 格自定义历史色块；文字颜色页内置 `A` 字形对比预览与低对比度（`< 3.0`）警告/一键优化按钮；纸张纹路页提供 2×3 材质卡片与强度/大小双滑块。
  - **验收标准**：`cargo build -p vplib-desktop-reader` 编译通过，拖动取色器与滑块时渲染保持 ≥ 60 FPS。

- [ ] **T-2209：Android 移动端（`app-reader` / Jetpack Compose）外观设置面板实现**
  - **目标文件**：`app-reader/src/main/java/com/conimade/conireader/ui/settings/AppearanceBottomSheet.kt`
  - **实现细节**：
    - 实现与桌面端一致的三段式底部半屏抽屉（保留上方 ≥ 55% 实时阅读预览区），包含预设色块、自定义 HSV/HEX 取色弹窗、4 格最近自定义历史、6 种纸纹微距预览网格与双调节滑块。
    - 接入 WCAG 对比度提示条与一键优化交互，并将配置持久化与 `ConiLibrary` 跳转启动参数打通。
  - **验收标准**：`./gradlew :app-reader:assembleDebug` 构建通过，暗黑/浅色模式及横屏双页下布局正常。

- [ ] **T-2210：全链路回归测试与 V2.2 版本文档归档**
  - **目标文件**：`tests/reader_appearance_test.rs`、`docs/v2.2/PRD.md`、`docs/v2.2/TECH_SPEC.md`
  - **实现细节**：
    - 编写端到端集成测试，覆盖三向独立切换互不重置、重启持久化、低对比度修复、离线纸纹缓存生成与双端同步合并。
    - 更新版本号至 `v2.2.0` 并执行 `build.cmd 2 -CheckOnly` 验证整体工程完整性。
  - **验收标准**：所有新增与存量测试全绿通过，无遗留编译器警告。
