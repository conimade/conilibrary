# 问题记录：Windows 与 Android 阅读器设置纸张纹路后阅读页几乎不可见/不生效

## 作者
- DeepSeek（OpenCode AI Agent，模型：DeepSeek V4.1 Flash）

## 现象
- **环境**：Windows 桌面端 ConiReader（Rust + egui/wgpu）与 Android 端 ConiReader / ConiLibrary（Kotlin/Compose）。
- **操作步骤**：
  1. 在阅读设置的外观面板中选择任意纸张纹路（细棉纸/宣纸/复古罗纹/亚麻布纹/粗牛皮），并调节纹路强度与大小。
  2. 返回阅读页查看纸张背景。
- **预期结果**：阅读页与外观实时预览中出现清晰可辨的对应纸纹，强度/大小滑块变化肉眼可见。
- **实际结果**：纸色与文字颜色生效，但纸张纹路几乎看不见，看起来设置没有生效。

## 根因
- **核心原因**：
  1. **Windows**：`prepare_paper_texture` 将烘焙高度差换算为叠加层 alpha 时系数过低（`|delta|/127 * intensity * 0.45`）。默认 35% 强度下多数像素 alpha 仅约 1%～5%，在浅色纸张与正文覆盖下几乎不可辨。
  2. **Android**：`ReaderContentScreen.kt` 的 `drawPaperTexture` 每个 96px 瓦片只绘制一根 1px 细线/一个 1.4px 圆点，覆盖率不足 0.3%，且 alpha 仅 `intensity * 0.10`；默认强度下几乎完全不可见。同时其种子映射使用了与 Rust `PaperTextureId` 不一致的旧 ID（`parchment`/`rice_paper`/`sand`），所有新 ID 都落入同一默认纹路。外观设置页的实时预览也未调用纸纹绘制。
- **代码定位**：
  - `rust-core/crates/vplib-desktop-reader/src/ui/reader_hud.rs`：`prepare_paper_texture`
  - `core-common/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt`：`drawPaperTexture`、外观预览 `previewContent`
- **诊断佐证**：纹路配置读写、FFI 持久化与 `paper_texture_id` 传递均正常；问题集中在两端纹路采样/合成强度过弱以及 Android 纹路材质 ID 未按材质区分。

## 修复
- **修改方案**：
  1. Windows 将高度差归一化后使用 `powf(0.75)` gamma 提升，alpha 系数提升至 `0.62`（上限 0.85），使默认 35% 可见、100% 清晰且不干扰正文锐度。
  2. Android 新增 `PaperTexture.kt`，按 Rust `paper_baker` 的材质算法（细棉纸多倍频噪声、宣纸贝塞尔纤维、罗纹经纬线、亚麻织纹、牛皮纸细胞/拉伸噪声）程序化烘焙 256×256 无缝灰度高度图并缓存为 `ImageBitmap`，通过 `ImageShader(Repeated)` 平铺到页面，`alpha` 直接由 `texture_intensity` 控制、`scale` 控制平铺尺寸；外观设置实时预览同步叠加该纸纹。
- **代码变更**：
  - `rust-core/crates/vplib-desktop-reader/src/ui/reader_hud.rs`：`prepare_paper_texture` 纹路 alpha 映射。
  - `core-common/src/main/java/com/vplib/ui/reader/PaperTexture.kt`：新增 Android 程序化纸纹烘焙与平铺绘制。
  - `core-common/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt`：移除旧稀疏绘制函数，接入新纸纹绘制并应用于外观实时预览区。
- **边界处理**：`none` 或强度为 0 时直接跳过绘制；强度与缩放钳制到 `[0,1]` / `[0.5,2]`；缓存生成失败时安全回退纯纸色；未改动数据库结构、同步载荷或持久化格式。

## 本机验证
- **自动化测试**：
  - `cd rust-core && cargo check -p vplib-desktop-reader` 通过；`cargo test -p vplib-desktop-reader appearance_panel` 4 项测试全绿。
  - `./gradlew.bat :core-common:testDebugUnitTest` 构建与单元测试通过（`BUILD SUCCESSFUL`）。
- **构建与部署**：完成 Rust 检查与 Android core-common 单元测试验证；未连接真机运行。
- **手动验证场景**：
  1. 待真机/桌面确认：选择「亚麻布纹」并将强度拖到 100%，阅读页应出现明显经纬纹理，切回「无纹路」立即消失。
  2. 待确认：调节「纹路大小」滑块，纹路平铺尺寸应实时变化。
  3. 待确认：外观设置上方实时预览区同步显示当前纸纹。
