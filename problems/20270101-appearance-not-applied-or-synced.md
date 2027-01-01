# 问题记录：外观设置（纸纹/纸色/文字颜色）仅在 Windows 界面可见，两端不同步且阅读页不生效

## 作者
- DeepSeek（OpenCode AI Agent，模型：DeepSeek V4.1 Flash）

## 现象
- **环境**：Windows 桌面端（Rust + egui/wgpu）与 Android 端（ConiLibrary / ConiReader，Kotlin/Compose + UniFFI `vplib-ffi`）。
- **操作步骤**：
  1. 在 Windows 端打开阅读设置中的外观面板，修改纸色、文字颜色或纸纹并保存。
  2. 返回阅读页查看正文显示。
  3. 在 Android 端打开阅读页 / 阅读设置，查看是否提供外观入口以及是否显示 Windows 端设置的外观。
- **预期结果**：外观修改应立即应用到 Windows 阅读页并持久化；Android 阅读页应同步显示相同纸色、文字颜色与纸纹，并具有可编辑的外观设置入口。
- **实际结果**：Windows 阅读页仍使用硬编码羊皮纸主题；Android 阅读页无外观入口且颜色硬编码；FFI 外观状态仅存在于内存，不读写 SQLite，也未生成/应用同步载荷，两端外观互不同步。

## 根因
- **核心原因**：
  1. Windows 阅读页 `build_reader_session` 硬编码 `ReaderTheme::parchment()`，`ApplyAppearance` 仅更新配置状态而未刷新 `ReaderSession.theme`，也没有绘制纸纹叠加层。
  2. Android 端外观 UI 与 `AppearanceStore` 位于 `app-reader` 且未接入共享的 `ReaderContentScreen`；阅读页所有颜色均硬编码为 `READER_PARCHMENT` / `READER_INK` 等常量，且 `AppearanceStore` 只写 SharedPreferences。
  3. FFI 的 `VplibRuntime` 没有接入 SQLite，外观 API 仅修改内存中的 `ReaderAppearanceConfig`，导致重启后丢失、无法跨端同步。
  4. 桌面 3D 库与 Android 共用 SQLite 时，`vplib_common::db::Database::open` 会执行 `ensure_v2_schema` 并把 `PRAGMA user_version` 置为 1，直接打开 Android Room 数据库会破坏其 `user_version=2` 及迁移状态。
- **代码定位**：
  - `rust-core/crates/vplib-desktop-reader/src/ui/reader_hud.rs`（`build_reader_session`、`ApplyAppearance`、`draw`、`paint_page_plan`）
  - `core-common/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt`（硬编码主题常量、设置面板、`ReaderPageBlocks`/`ReaderCodeBlockView`）
  - `app-reader/src/main/java/com/conimade/conireader/ui/settings/AppearanceBottomSheet.kt`（Android 外观 UI 与 `AppearanceStore`，原本无法被 `core-common` 引用）
  - `rust-core/crates/vplib-ffi/src/lib.rs`、`vplib.udl`（外观 API 仅内存状态）
  - `rust-core/crates/vplib-common/src/db.rs`（缺少只共享连接、不执行 schema 初始化的打开方式）
- **诊断佐证**：FFI 单元测试只能验证内存内 LWW 合并；新增回归测试验证了 `open_shared` 保持 `user_version=2`，以及通过 `VplibRuntime` 写入 SQLite 后重新创建运行时仍能读回，以及 `Preferences` payload 跨端合并。

## 修复
- **修改方案**：
  1. Windows 阅读页加载并应用持久化的 `ReaderAppearanceConfig`，保存外观时热更新主题并请求重绘；使用 `vplib_reader::load_or_bake_paper_texture` 烘焙/缓存纸纹，通过 egui 纹理以 `LINEAR_REPEAT` 平铺叠加在页面背景与正文之间，缓存键包含纹理 ID 与强度量化值。
  2. 新增非破坏性 `vplib_common::db::Database::open_shared`：只打开连接并配置并发 pragma，不执行 `ensure_v2_schema`、不修改 `user_version`，供 FFI 安全共享 Android Room 数据库；外观读写复用现有 `reader_preferences` 表/`load_reader_appearance`/`save_reader_appearance`，不修改表结构。
  3. FFI 新增 `attach_database(db_path)`、`export_appearance_sync_payload(device_id)`、`apply_appearance_sync_payload(device_id, payload)`；读写优先落 SQLite，本地更新与远程合并继续复用 `merge_appearance_lww` 与 `SyncPayload::Preferences`，远程胜出时持久化并触发外观回调。`reader`-only 构建下同步接口安全降级，不依赖 `library` 特性。重新生成 Kotlin UniFFI 绑定。
  4. 将 `AppearanceBottomSheet.kt` 迁移至 `core-common`（`com.vplib.ui.appearance`），`AppearanceStore` 以 FFI/SQLite 为单一真源，仅在原生运行时不可用时回退本地 SharedPreferences。阅读页读取当前外观替换硬编码页面/正文/代码块颜色，叠加程序化纸纹，并在阅读设置中新增“外观”标签页；两个 App 的 `sharedRuntime` 初始化后调用 `attachDatabase` 指向 Room 数据库路径。
- **代码变更**：
  - `rust-core/crates/vplib-desktop-reader/src/ui/reader_hud.rs`：`ReaderOpenContext.appearance`、`ReaderHud.prepare_paper_texture`、`PaperTextureOverlay`、`paint_page_plan` 纸纹叠加、`ApplyAppearance`/`OpenSettings` 主题热更新。
  - `rust-core/crates/vplib-common/src/db.rs`：`Database::open_shared`。
  - `rust-core/crates/vplib-ffi/src/lib.rs`、`src/vplib.udl`、`tests/reader_appearance_test.rs`：SQLite 持久化、同步载荷接口与回归测试。
  - `core-common/src/main/java/uniffi/vplib/vplib.kt`：重新生成的 UniFFI 绑定。
  - `core-common/src/main/java/com/vplib/ui/appearance/AppearanceBottomSheet.kt`：迁移并接入 FFI 真源。
  - `core-common/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt`：应用外观颜色/纸纹、外观设置页、颜色透传。
  - `core-common/src/main/java/com/vplib/ui/library3d/LibraryViewModel.kt`、`app-reader/.../ReaderActivity.kt`、`app-library/.../MainActivity.kt`：runtime 透传与 `attachDatabase` 接入。
  - `core-common/src/test/.../LibraryViewModelTest.kt`、`SyncUiTest.kt`：补齐新 FFI 接口的测试桩。
- **边界处理**：
  - 不删除/重建任何已有表；外观表通过既有增量 `CREATE TABLE IF NOT EXISTS` / `ALTER TABLE ADD COLUMN` 逻辑按需确保。
  - `open_shared` 明确禁止改写 Room `user_version`，并有回归测试保护。
  - 纸纹强度/缩放做范围夹取，纹理缺失或无纹理 ID 时安全回退纯纸色。
  - 当前同步 UI 的 `SyncPanelController` 仍使用 `UnavailableSyncTransport` 占位，本次仅完成外观载荷导出/应用与 FFI/SQLite 持久化接通，未虚构传输实现；待真实同步传输层落地后即可直接调用这两个接口完成外观跨端同步。

## 本机验证
- **自动化测试**：
  - `cd rust-core && cargo check --workspace && cargo test --workspace` 全绿（含新增 `open_shared` 版本保持、FFI SQLite 持久化、同步载荷 LWW 合并测试）。
  - `cd rust-core && cargo check -p vplib-ffi --no-default-features --features reader` 通过（reader-only 构建兼容）。
  - `./gradlew testDebugUnitTest` 构建与单元测试通过（`BUILD SUCCESSFUL`）。
- **构建与部署**：本机完成 Rust workspace 检查与 Kotlin 编译；未在真实 Android 设备/模拟器上安装运行。
- **手动验证场景**：
  1. 未执行真机验证：Android 端打开阅读设置“外观”页修改纸色/字色/纸纹并返回阅读页，应实时变化（待真机确认）。
  2. 未执行真机验证：Windows 端修改外观后重启，阅读页应保持设置外观（待真机确认）。
  3. 未执行真机验证：两端通过真实同步通道交换 `Preferences` 载荷后外观应 LWW 合并（传输层当前为占位，测试中已验证载荷格式与合并逻辑）。
