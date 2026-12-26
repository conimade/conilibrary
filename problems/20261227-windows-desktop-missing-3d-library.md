# 问题记录：Windows 桌面端启动后只显示纯色背景与悬浮按钮，看不到手机端同款 3D 图书馆场景

## 现象
- **环境**：Windows 10/11，ConiLibrary 桌面端（`vplib-desktop`，winit + egui + wgpu）。
- **操作步骤**：启动 `ConiLibrary.exe` 进入默认的 L1 图书馆俯视图。
- **预期结果**：显示与 Android 端一致的 3D 图书馆俯视场景（暖木地板、21 个分类书架区、中央常用书架环、服务台、入口与阅读区、书架分类文字标签及选中高亮）。
- **实际结果**：窗口只有暖木纯色底和右上角 egui 工具条；拖动、滚轮缩放时相机状态在变化，但画面没有任何 3D 内容。

## 根因
- **核心原因**：`vplib-desktop` 虽依赖 `vplib-scene` 并驱动 `WorkspaceController`/`InputMapper`/`L1Camera`，但从未引入 `vplib-renderer`，也从未创建和绘制 `L1Pass`。`UiOverlay::render` 每帧仅清屏为 `WARM_WOOD_BACKGROUND` 后绘制 egui，3D 图书馆渲染管线完全缺失。
- **代码定位**：
  - `rust-core/crates/vplib-desktop/Cargo.toml` 缺少 `vplib-renderer` 依赖；
  - `rust-core/crates/vplib-desktop/src/ui_overlay.rs` 中 `UiOverlay::render` 只执行清除色 + `egui_wgpu::Renderer::render`。
- **诊断佐证**：Android 端 `vplib-ffi/src/android_jni.rs` 通过 `RendererContext`/`L1Pass` 绘制 L1 场景；桌面端全局搜索 `L1Pass`/`vplib_renderer` 无任何引用，`WARM_WOOD_BACKGROUND` 是画面唯一来源。

## 修复
- **修改方案**：在桌面端接入与 Android 共用的 `vplib_renderer::L1Pass`，使用桌面 `GpuHost` 的 device/queue/surface 格式构建 3D 场景通道，并在 egui 覆盖层下方绘制。
- **代码变更**：
  - `rust-core/crates/vplib-desktop/Cargo.toml`：增加 `vplib-renderer.workspace = true`。
  - 新增 `rust-core/crates/vplib-desktop/src/scene_pass.rs`：`ScenePass` 封装 `L1Pass` 与 `Depth32Float` 深度附件，随窗口尺寸重建深度纹理，按帧更新相机 `view_projection` 与高亮目标 `HitTarget::Shelf`。
  - `rust-core/crates/vplib-desktop/src/ui_overlay.rs`：`UiOverlay` 持有 `ScenePass`；`render` 拆为两个 RenderPass——先以深度附件清除并按 `RenderMode`（L1/L2 用 `Library3D` 暖木色，L3 用 `ReaderL3` 羊皮纸色）绘制 3D 场景，再用 `LoadOp::Load` 叠加 egui 覆盖层。
  - `rust-core/crates/vplib-desktop/src/main.rs`：初始化 `UiOverlay` 时传入 `queue`、`topology` 与初始 swapchain 尺寸。
- **边界处理**：不涉及数据库 Schema、持久化格式或用户文件；深度纹理随 `SurfaceConfiguration` 尺寸自动重建；窗口最小化（1×1）安全；L3 阅读态仍由 egui 阅读 HUD 全屏接管，不再叠加 3D 场景。

## 本机验证
- **自动化测试**：`cd rust-core && cargo check --workspace` 通过；`cargo test -p vplib-desktop` 95 passed / 0 failed。
- **构建与部署**：`cargo check` 编译通过，未改动安装包脚本。
- **手动验证场景**：
  1. 启动桌面端进入 L1，应看到暖木 3D 图书馆俯视场景（书架区、中央环、服务台、标签）。
  2. 滚轮缩放/拖拽平移/点击分类时，3D 视角与金色高亮随 `WorkspaceController` 相机更新。
  3. 进入 L3 阅读时 3D 场景隐藏，仅显示阅读 HUD；返回 L1/L2 后 3D 场景恢复。
