# 需求实现：Windows 与 Android 字体支持 TTF、OTF、TTC、OTC

## 作者
  - DeepSeek（DeepSeek V4.1 Flash，OpenCode Agent）

## 现象
- **环境**：Windows 11 / Android 阅读器（ConiLibrary / ConiReader）导入字体流程。
- **操作步骤**：在阅读设置中选择 `.otc` 字体文件导入。
- **预期结果**：TTF、OTF、TTC、OTC 四类常见 TrueType/OpenType 字体文件均可导入、列出并选中。
- **实际结果**：两端仅允许 `.ttf / .otf / .ttc`，`.otc` 被扩展名白名单拒绝；系统字体扫描也忽略了 `.otc` 文件。

## 根因
- **核心原因**：字体魔数校验已识别 `ttcf` 集合签名（TTC 与 OTC 共用），但扩展名白名单与界面提示停留在三类格式，导致 `.otc` 在文件过滤与导入校验阶段被拒。
- **代码定位**：
  - `rust-core/crates/vplib-desktop-reader/src/platform/imported_fonts.rs` 的 `SUPPORTED_EXTENSIONS` 与 `UnsupportedExtension` 错误文案。
  - `rust-core/crates/vplib-desktop-reader/src/ui/reader_hud.rs` 的 `import_font_from_dialog` 过滤器与导入页说明。
  - `rust-core/crates/vplib-reader/src/layout.rs` 的系统字体目录扫描扩展名判断。
  - `core-common/src/main/java/com/vplib/data/parser/ReaderFontStore.kt` 的 `SUPPORTED_EXTENSIONS` 与错误文案。
  - `core-common/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt` 的导入页格式说明。
- **诊断佐证**：`has_sfnt_magic` / `validateFontMagic` / Windows `has_valid_sfnt_signature` 均已接受 `ttcf` 魔数，仅扩展名白名单缺少 `otc`。

## 修复
- **修改方案**：在 Windows 与 Android 的扩展名白名单中加入 `otc`，同步更新文件选择器过滤器、错误提示和界面说明，并补充自动化测试覆盖 TTF/OTF/TTC/OTC 及 `.otc` 列表展示。
- **代码变更**：
  - `imported_fonts.rs`：`SUPPORTED_EXTENSIONS = &["ttf", "otf", "ttc", "otc"]`；新增 `import_accepts_ttf_otf_ttc_and_otc_font_files` 测试。
  - `reader_hud.rs`：文件过滤器加入 `otc`，界面提示更新为 `.ttf / .otf / .ttc / .otc`。
  - `vplib-reader/src/layout.rs`：系统字体扫描 `is_font` 增加 `.otc`。
  - `ReaderFontStore.kt`：`SUPPORTED_EXTENSIONS` 加入 `otc`，错误提示更新为四类格式。
  - `ReaderContentScreen.kt`：导入页提示更新为四类格式。
  - `ReaderFontStoreSettingsTest.kt`：增加 `.otc` 导入文件列出与显示名断言。
- **边界处理**：不修改数据库 Schema、同步协议或字体文件格式，旧有导入字体与配置完全兼容；OTC 与 TTC 同样通过既有 `ttcf` 魔数校验、32MB 大小限制与原子写入流程。

## 本机验证
- **自动化测试**：
  - `cargo test -p vplib-desktop-reader imported_fonts` 5 项通过。
  - `./gradlew.bat :core-common:testDebugUnitTest --tests "com.vplib.data.parser.ReaderFontStoreSettingsTest"` 通过。
- **构建与部署**：相关 crate 与 `core-common` 在测试编译阶段完成编译。
- **手动验证场景**：
  1. Windows 阅读设置导入页文件对话框可选 `.otc` 文件并完成导入与列出（由单元测试覆盖魔数与列表逻辑，未执行真实 GUI 目视验证）。
  2. Android 导入 `.otc` 字体后列入字体列表并保留原始名称（由 Robolectric 单元测试覆盖）。
  3. 既有 `.ttf / .otf / .ttc` 导入与中文显示名行为回归通过。
