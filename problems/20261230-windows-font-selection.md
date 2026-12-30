# 需求实现：Windows ConiReader / ConiLibrary 支持选择字体

## 作者
- DeepSeek（V4.1 Flash）

## 需求
- **环境**：Windows 桌面端 ConiReader（`vplib-desktop-reader`）与 ConiLibrary（`vplib-desktop-lib`）V2.0。
- **目标**：用户可选择阅读正文与 ConiLibrary 界面字体；默认仍为内置文津宋体，旧配置无损兼容，字体缺失时安全回退。

## 现状与根因
- `ReaderHud` 的阅读设置面板只有字号与代码折行/行号开关，`ReaderSettings` 未保存字体；正文 `paint_plan` 固定使用 `FontFamily::Proportional`，`Paginator` 始终共享默认 `TextMeasurer`。
- `vplib-reader` 的 `configure_system_fonts` 固定选择内置文津宋体作为 serif/sans 默认族，不支持调用方指定字体；Windows 系统字体目录此前只用于兜底选择任意 CJK 字体，没有按字体族名解析的接口。
- `vplib-desktop` 设置窗口只包含材质预设与用户数据位置，`OverlayState`/`WindowState` 没有界面字体偏好字段。

## 实现
- **`vplib-reader`**
  - 新增 `TextMeasurer::with_custom_font(family, data)`，加载调用方提供的字体并仅在字体文件中确实存在该族名时将其设为 serif/sans 默认族；否则保持内置文津宋体/系统字体回退顺序。
  - 保留 `TextMeasurer::shared()` 与原有默认行为不变。
- **系统字体解析**
  - `platform/win_fonts.rs`（两个桌面 crate 各一份）新增 `select_font_family` / `SystemFontCatalog::select_family`，按 `fontdb::Family::Name` 解析指定已安装字体族并复制字体字节。
- **ConiReader**
  - `ReaderSettings` 新增 `#[serde(default)] pub font_family: Option<String>`；读旧 JSON 时为 `None`（内置文津宋体），写入沿用原子写入 `ReaderSettingsStore`。
  - `ReaderHud::set_font_family` 解析目标字体后，在保持当前 `Paginator::current_anchor()` 的前提下用新 `TextMeasurer` 重建分页器，清空选区与缩放/代码横向偏移，保存设置；未知/失效字体提示并回退内置字体。
  - 阅读设置面板新增“阅读字体”`ComboBox`（内置文津宋体 + 本机已安装字体族列表，懒加载）。
  - 新增 `install_reader_fonts`：HUD 框架继续使用内置/系统兜底字体，正文使用专用自定义 `FontFamily::Name("conireader-page-font")`，首选用户选择的字体、其余为内置文津三平面兜底；字体变化后通过 `reader_ui_font_installed` 检测并重装。
- **ConiLibrary**
  - `WindowState` 新增 `#[serde(default)] pub ui_font_family: Option<String>`，在 `.sanitized()` 中去除空白并保留其它窗口状态字段；旧 `window_state.json` 无损读取。
  - `OverlayAction::SetUiFontFamily` 在宿主中更新状态、原子保存并请求重绘；`install_system_cjk_font` 将所选字体族放到 `Proportional` 首位、内置/系统字体兜底。
  - 设置窗口新增“界面字体”选择器，显示内置文津宋体及本机已安装字体族；打开设置时懒扫描字体目录。

## 数据安全与兼容性
- 不修改 SQLite/Room Schema、同步协议、迁移脚本或用户书籍文件。
- 仅在既有 JSON 配置中新增可选字段（`serde(default)`）：旧 `reader_settings.json` 缺少 `font_family`、旧 `window_state.json` 缺少 `ui_font_family` 时按默认值加载且不重写原文件；保存继续走原子写入 `.tmp -> 校验/刷盘 -> rename`。
- 不执行任何批量删除/清理或破坏性操作；字体文件解析失败或字体族不存在时回退内置文津宋体，不 panic。

## 代码变更
- `rust-core/crates/vplib-reader/src/layout.rs`
- `rust-core/crates/vplib-desktop-reader/src/platform/win_fonts.rs`
- `rust-core/crates/vplib-desktop-reader/src/ui/reader_hud.rs`
- `rust-core/crates/vplib-desktop-reader/src/main.rs`
- `rust-core/crates/vplib-desktop/src/platform/win_fonts.rs`
- `rust-core/crates/vplib-desktop/src/window_state.rs`
- `rust-core/crates/vplib-desktop/src/ui_overlay.rs`
- `rust-core/crates/vplib-desktop/src/ui/settings_dialog.rs`
- `rust-core/crates/vplib-desktop/src/main.rs`
- `TASKS.md`、`archives/complete_tasks.md`（完成任务归档为 T-V2-19）

## 本机验证
- `cargo check --workspace --jobs 2`：通过。
- `cargo test --workspace --jobs 2`：全部通过。
- 新增/覆盖测试：
  - `vplib-desktop-reader`：`font_family_selection_persists_reflows_and_falls_back_for_missing_font`（缺失字体回退并保持锚点、Windows 已安装字体持久化并保持锚点、恢复默认），以及设置存储旧 JSON/部分字段兼容测试。
  - `vplib-desktop-lib`：`window_state::tests` 8 项通过，包含 `ui_font_family` 原子持久化回环及旧 JSON 无损读取断言。
- 未执行 Windows 真实窗口人工目视验证（未重新打包安装）；字体列表、切换重排与回退逻辑由单元测试覆盖。
