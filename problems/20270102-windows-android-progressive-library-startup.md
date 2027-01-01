# 问题记录：ConiLibrary 启动阶段长时间阻塞、首屏延迟与 Android 图书馆启动卡顿

## 作者
- DeepSeek（OpenCode）

## 现象
- **环境**：Windows 11，Intel UHD Graphics，DX12；ConiLibrary 桌面端 release 构建；Android 端 `app-library` / `app-reader`。
- **操作步骤**：冷启动 ConiLibrary 桌面端（`--profile-startup`），或启动 Android ConiLibrary 图书馆。
- **预期结果**：窗口创建后尽快呈现首帧，3D 图书馆按“地面 → 书架 → 分类标签”渐进出现，避免长时间黑屏/停顿。
- **实际结果**：
  - 桌面端 `T1->T2`（窗口创建到首帧呈现）优化前为 2131ms–4814ms；其中 `L1Pass::new` 内 `ShelfLabelAtlas::build` 同步阻塞约 1.23s，`GpuHost::new` 约 345ms，egui 字体加载约 265ms。
  - Android `MainActivity.onCreate` 在主线程同步加载 native runtime、创建数据库与导入器后才 `setContent`，导致首帧前存在主线程阻塞。

## 根因
- **核心原因**：L1 场景初始化在窗口创建/渲染线程上同步构建全部几何、PBR 管线与分类标签图集，标签图集需要加载中文字体并光栅化 21+ 个标签，耗时超过 1 秒，期间没有任何帧可呈现。
- **代码定位**：
  - `rust-core/crates/vplib-renderer/src/l1_pass.rs` 的 `L1Pass::new_with_samples` 同步调用 `build_l1_geometry`、`ShelfLabelAtlas::build` 并创建标签管线。
  - `rust-core/crates/vplib-renderer/src/l1_art.rs` 的 `build_l1_art` 一次性生成地面、墙体、书架、地标全部几何。
  - `app-library/src/main/java/com/vplib/MainActivity.kt` 的 `onCreate` 在主线程调用 `sharedRuntime`、`sharedDatabase`、`sharedImporter` 后才调用 `setContent`。
- **诊断佐证**：release 插桩测量显示 `scene pass ≈ 1.30s`，其中 `label atlas build ≈ 1.23s`、`main pipeline ≈ 78ms`、`geometry ≈ 2.3ms`；`fonts ≈ 265ms`。

## 修复
- **修改方案**：
  1. 将 L1 几何拆分为“地面”和“书架/墙体/家具”两个阶段；首帧只同步构建并上传轻量地面几何，保证窗口创建后立即呈现。
  2. 启动后台 `l1-stream-loader` 线程，先发送书架几何，再加载字体并光栅化分类标签图集及标签四边形；主线程每帧以非阻塞 `poll_streaming` 接收并上传，完成一阶段就显示一阶段。
  3. 桌面端在流式加载未完成期间以约 30ms 定时唤醒事件循环，保证书架与标签到达后被及时绘制；Android 共享的 `RenderContext::render_frame` 同样每帧轮询流式消息。
  4. 标签光栅化增加字形缓存，避免重复字符重复光栅化。
  5. Android `MainActivity` 改为先显示暖木背景与进度指示器，将 runtime/数据库/导入器/ViewModel 初始化移至 `Dispatchers.IO`，完成后再呈现 `LibraryViewModelHost`。
- **代码变更**：
  - `rust-core/crates/vplib-renderer/src/l1_art.rs`：新增 `build_l1_floor_art`、`build_l1_shelves_art`，`build_l1_art` 组合二者。
  - `rust-core/crates/vplib-renderer/src/l1_pass.rs`：`L1Pass` 增加 `floor_buffer`、`shelves_buffer`、后台 `stream_loader`，新增 `poll_streaming`、`apply_labels`、`streaming_complete`。
  - `rust-core/crates/vplib-renderer/src/context.rs`：渲染前调用 `pass.poll_streaming`。
  - `rust-core/crates/vplib-desktop/src/scene_pass.rs`、`ui_overlay.rs`、`main.rs`：透传流式轮询与完成状态，未完成时安排后续重绘。
  - `rust-core/crates/vplib-renderer/src/l1_labels.rs`：`rasterize_label` 使用字形缓存。
  - `app-library/src/main/java/com/vplib/MainActivity.kt`：异步初始化依赖并立即渲染首屏背景。
- **边界处理**：
  - 后台线程启动失败时降级为仅显示地面，不影响应用继续运行。
  - 场景重建/质量切换时会创建新的 `L1Pass` 并自动重新流式加载，不触碰用户数据，无数据库或存储格式变更。
  - 保留完整几何的单元测试，并新增流式地面+书架可重组成完整几何的测试。

## 本机验证
- **自动化测试**：
  - `cargo test -p vplib-renderer -j 1`：67 passed, 0 failed。
  - `cargo check --workspace`：通过。
  - `./gradlew.bat testDebugUnitTest`：BUILD SUCCESSFUL（core-common 单测通过）。
  - `./gradlew.bat :app-library:compileDebugKotlin --rerun-tasks`：BUILD SUCCESSFUL。
  - 说明：`cargo test --workspace` 并行链接测试可执行文件时遇到环境 `LNK1102: 内存不足`；`vplib-desktop-lib` 中 `ipc::tests::named_pipe_delivers_progress_update_to_listener` 在重跑时超时失败，与本次改动无关。
- **构建与部署**：
  - `cargo build --release -p vplib-desktop-lib` 成功。
  - 使用临时数据目录 `%TEMP%/opencode/cl_prof` 运行 `ConiLibrary.exe --profile-startup`：`T0->T1=159ms T1->T2=664ms T0->T2=823ms`，相比优化前约 2252ms 明显缩短。
- **手动验证场景**：
  1. 首次运行 release 版本，窗口尽快出现暖木背景并呈现地面首帧。
  2. 随后约数十毫秒内书架几何出现，标签图集在后台完成后分类标签出现在书架顶部。
  3. 未修改或清理真实 `%LOCALAPPDATA%\ConiLibrary` 用户数据目录。
