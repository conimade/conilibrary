# 问题记录：Windows 与 Android 导入字体后名称没有正常显示

## 作者
- DeepSeek（DeepSeek V4.1 Flash 1214 Free）

## 现象
- **环境**：Windows ConiReader（vplib-desktop-reader）与 Android 阅读器（core-common ReaderFontStore）。
- **操作步骤**：在阅读设置中导入一个字体文件（例如中文文件名 `思源宋体_SourceHan.ttf`），查看字体列表与选中后的名称。
- **预期结果**：字体列表显示原始可读名称，重启后仍然保留完整中文名称与下划线。
- **实际结果**：
  - Android：保存文件名时把非 ASCII 字符替换为下划线并截断为 `font_<hash>.ttf`，再次列出时名称变成 `font`；带下划线的原始名称也会被 `substringBeforeLast('_')` 截断。
  - Windows：阅读设置原本只能选择系统已安装字体，导入的字体文件无法保留可读名称并出现在列表中。

## 根因
- **核心原因**：字体原始显示名没有作为独立元数据持久化，而是试图从经过 ASCII 清洗的文件名反推；Windows 端缺少导入字体存储与列表显示链路。
- **代码定位**：
  - `core-common/src/main/java/com/vplib/data/parser/ReaderFontStore.kt` 的 `listFonts` / `importFont`。
  - `rust-core/crates/vplib-desktop-reader/src/ui/reader_hud.rs` 的字体选择器、`resolve_reader_font`、`set_font_family`。
  - 新增 `rust-core/crates/vplib-desktop-reader/src/platform/imported_fonts.rs` 管理 Windows 导入字体。
- **诊断佐证**：Android 单元测试复现了清洗后文件名丢失中文/下划线的问题；Windows 新增的导入往返测试验证原始中文名称能够保留。

## 修复
- **修改方案**：
  - Android：导入字体时保留 Unicode 文件名安全字符（仅替换路径/控制字符），并在 SharedPreferences 中按最终文件名持久化原始显示名称；列出字体时优先读取元数据，旧文件则从文件名剥离 `_<8位hex>` 哈希后缀，不再截断下划线。
  - Windows：应用数据目录 `fonts/` 新增导入字体存储，校验扩展名/SFNT 魔数/大小后原子写入 `<保留Unicode的名称>_<hash>.<ext>`；阅读设置字体列表同时列出系统字体与导入字体并显示原始名称，支持通过文件对话框导入并自动选中，配置仍兼容既有 `font_family` 字符串。
- **代码变更**：
  - `ReaderFontStore.kt`：新增 `KEY_FONT_LABEL_PREFIX`、`sanitizeImportStem`、`displayLabelFromFileName`、`importedFontLabel`。
  - `imported_fonts.rs`：新增 `ImportedFont`、`import_font_file`、`list_imported_fonts`、`resolve_imported_font`、`display_label_for_id` 及单元测试。
  - `reader_hud.rs`：新增 `FontChoice` 与“导入字体”按钮/动作，字体解析与显示标签区分 `file:` 导入字体和系统字体。
- **边界处理**：不修改数据库 Schema 与既有同步字段；旧版已导入字体仍可列出（按文件名回退）；导入文件大小上限 32MB，拒绝无效魔数与不支持的扩展名；Windows 写入沿用现有原子写入器，不覆盖已有同哈希文件。

## 本机验证
- **自动化测试**：
  - `./gradlew.bat :core-common:testDebugUnitTest --tests "com.vplib.data.parser.ReaderFontStoreSettingsTest"` 通过。
  - `cargo test -p vplib-desktop-reader imported_fonts` 4 项通过。
  - `cargo test -p vplib-desktop-reader font_family_selection` 通过。
- **构建与部署**：
  - `cargo check -p vplib-desktop-reader -p vplib-common` 通过。
- **手动验证场景**：
  1. Android 导入中文名称字体后，列表显示原始名称并在重启后保持。
  2. Windows 阅读设置点击“导入字体”，选择 `.ttf/.otf/.ttc` 后列表显示原始文件名并自动选中，重启后仍保留该选择。
