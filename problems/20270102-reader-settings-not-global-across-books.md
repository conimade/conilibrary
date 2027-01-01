# 问题记录：阅读设置（字号、字体、颜色等）未对所有书籍全局生效，打开新书后恢复默认

## 作者
- DeepSeek（V4.1 Flash）

## 现象
- **环境**：Windows 11 ConiReader 桌面端（`vplib-desktop-reader`）；Android ConiLibrary / ConiReader。
- **操作步骤**：在阅读页调整字号、字体、字体颜色/纸张颜色、代码折行、行号、页边空行等设置；返回书架或直接打开另一本书。
- **预期结果**：阅读设置属于全局偏好，切换任意书籍后应保持用户上次选择的字号、字体、颜色与排版选项。
- **实际结果**：新打开的书恢复默认字号/字体/外观，用户需要重新设置。

## 根因
- **核心原因**：
  1. **Windows 字号未持久化**：`ReaderSettings` / `ReaderSettingsStore` 只保存了代码折行、行号、字体族与上下空行，没有字号字段；`set_font_size` / `adjust_font_size` 只更新当前会话排版，`build_reader_session` 始终使用硬编码的 `DEFAULT_READER_FONT_SIZE`，因此每次打开新书都会回到默认 18sp。
  2. **Android 书籍切换未重新加载全局状态**：`ReaderContentScreen` 中字号、字体、代码开关、空行与外观均使用无 key 的 `remember { ... }` 缓存；在 ConiLibrary 3D 书库内切换书籍时阅读组件在同一组合树中复用，不会重新读取已持久化的全局偏好，界面停留在旧内存值/默认值。同时 `ReaderFontStore` 与 `AppearanceStore` 使用异步 `SharedPreferences.apply()`，进程在落盘前被杀时可能丢失最近一次设置。
- **代码定位**：
  - Windows：`rust-core/crates/vplib-desktop-reader/src/ui/reader_hud.rs` 中 `ReaderSettings`、`build_reader_session`、`apply_reader_settings`、`font_size`、`set_font_size`。
  - Android：`core-common/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt` 的设置状态 `remember` 块；`core-common/src/main/java/com/vplib/data/parser/ReaderFontStore.kt` 的保存方法；`core-common/src/main/java/com/vplib/ui/appearance/AppearanceBottomSheet.kt` 的 `AppearanceStore` 保存方法。
- **诊断佐证**：Windows 现有单元测试仅覆盖折行/行号/字体族/空行的持久化，未覆盖字号；Android 新增测试验证同一组合树内切换 `bookId` 后需重新读取持久化字号。

## 修复
- **修改方案**：
  - Windows：为 `ReaderSettings` 增加向后兼容的 `font_size: f32` 字段（`#[serde(default)]`，旧 JSON 缺失时使用 `DEFAULT_READER_FONT_SIZE`），读取时清洗并夹紧到 `MIN_READER_FONT_SIZE..=MAX_READER_FONT_SIZE`；构造阅读会话与当前字号兜底统一使用该全局配置；`set_font_size` / `adjust_font_size` 修改后立即通过原子写入持久化，并在有活动会话时保持阅读锚点重排；`apply_reader_settings` 同步应用字号变化。
  - Android：`ReaderContentScreen` 的字号/字体/代码选项/空行/外观状态改为按 `bookId` 作 key 的 `remember`，切换书籍时重新从持久化存储加载；`ReaderFontStore` 与 `AppearanceStore` 的写入改为同步 `commit()`，确保设置立即落盘。
- **代码变更**：
  - `rust-core/crates/vplib-desktop-reader/src/ui/reader_hud.rs`：`ReaderSettings.font_size`、`sanitized()`、`build_reader_session()`、`apply_reader_settings()`、`font_size()`、`set_font_size()` 及新增回归测试 `font_size_persists_globally_across_opened_books`。
  - `core-common/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt`：设置与外观状态以 `bookId` 作为 `remember` key。
  - `core-common/src/main/java/com/vplib/data/parser/ReaderFontStore.kt`、`core-common/src/main/java/com/vplib/ui/appearance/AppearanceBottomSheet.kt`：设置写入改为 `commit()`。
  - `core-common/src/test/java/com/vplib/ui/reader/ReaderContentScreenTest.kt`：新增 `globalTypographySettingsReloadWhenSwitchingToNewBook`。
- **边界处理**：旧版 `reader_settings.json` 未包含 `font_size` 时无损读取为默认字号，再次保存时补充字段；未修改数据库 Schema、未清理任何用户数据；字号异常值（NaN/越界）安全回退或夹紧；原子写入机制保持不变。

## 本机验证
- **自动化测试**：
  - `cd rust-core && cargo check --workspace && cargo test --workspace` 通过。
  - `cargo test -p vplib-desktop-reader font_size_persists_globally_across_opened_books` 通过（1 passed）。
  - `./gradlew testDebugUnitTest` 通过；`:core-common:testDebugUnitTest --tests "com.vplib.ui.reader.ReaderContentScreenTest.globalTypographySettingsReloadWhenSwitchingToNewBook"` 通过（BUILD SUCCESSFUL）。
- **构建与部署**：未生成安装包，使用工作区检查与单元测试验证。
- **手动验证场景**：
  1. Windows 调整字号后打开另一本书，字号保持为上次设置。
  2. Windows 旧配置文件（无 `font_size` 字段）加载时使用默认字号且原字段不丢失。
  3. Android 在书库内切换书籍后字号、字体与外观保持全局设置。
