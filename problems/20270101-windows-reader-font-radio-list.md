# 问题记录：Windows 阅读设置字体下拉框无法点选，改为可滚动单选列表

## 作者
- DeepSeek (V4.1 Flash)

## 现象
- **环境**：Windows，ConiReader 桌面端（`vplib-desktop-reader`），egui 0.31.1。
- **操作步骤**：打开阅读设置 → 字体页，点击“阅读字体”下拉框尝试选择字体。
- **预期结果**：展开字体列表并可点击选中任意字体。
- **实际结果**：下拉框弹出层无法点击选取，字体无法切换。

## 根因
- **核心原因**：字体选择使用 `egui::ComboBox::show_ui` 弹出层，在阅读面板区域中弹出层交互/层级异常，鼠标点击不能落到选项上。
- **代码定位**：`rust-core/crates/vplib-desktop-reader/src/ui/reader_hud.rs` 的 `ReaderSettingsPage::Font` 分支；同类问题也存在于 `rust-core/crates/vplib-desktop/src/ui/settings_dialog.rs` 的界面字体下拉框。

## 修复
- **修改方案**：移除 `ComboBox`，在设置页内直接展示字体单选列表（`ui.radio`），放入带最大高度的 `ScrollArea`，字体较多时显示滚动条；顶部显示“当前字体”标签。
- **代码变更**：
  - `rust-core/crates/vplib-desktop-reader/src/ui/reader_hud.rs`：字体页改为 `ScrollArea::vertical().max_height(list_height).auto_shrink([false, false])` + `ui.radio`。
  - `rust-core/crates/vplib-desktop/src/ui/settings_dialog.rs`：界面字体同样改为带滚动条的单选列表。
- **边界处理**：保留原有 `ReaderPanelAction::SelectFont` 与 `SettingsDialogOutcome::ui_font_family` 动作契约，字体持久化与回退逻辑不变；面板高度较小时滚动列表仍可用。

## 本机验证
- **自动化测试**：`cargo check -p vplib-desktop-reader` 通过；`cargo test -p vplib-desktop-lib ui::l2_shelf::tests` 通过。
- **手动验证场景**：
  1. 阅读设置 → 字体页直接显示内置字体与系统字体单选列表，点击即可切换。
  2. 字体较多时列表出现滚动条，可滚动浏览并选中。
  3. 当前字体标签随选择更新，重启后仍保持所选字体。
