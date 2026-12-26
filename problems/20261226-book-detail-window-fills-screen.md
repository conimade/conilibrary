# 图书详情窗被拉满整屏：上方大片黑色空白，书籍内容被挤到底部

## 现象
- **环境**：Windows 桌面端 ConiLibrary（`vplib-desktop`，winit + egui + wgpu）。
- **操作步骤**：在 L2 书架点击书脊抽出书本，弹出“图书详情”窗。
- **预期结果**：居中显示紧凑的图书详情卡片，顶部一行为右上角“关闭  Esc”按钮，下方依次是分类色条、书名、元数据与操作按钮。
- **实际结果**：详情窗变成约 450 px 宽、几乎占满整个窗口高度的黑色矩形；“关闭  Esc”按钮悬在中部，书名与所有内容被挤到窗口最底部，上方大面积为空黑区域。

## 根因
- **核心原因**：在详情窗纵向布局顶层直接调用 `ui.with_layout(egui::Layout::right_to_left(Align::Center), …)` 放关闭按钮。egui 的 `Window` 是自适应尺寸，纵向 Ui 的 `available_rect_before_wrap()` 高度等于剩余屏幕高度；顶层 `with_layout` 生成的子 Ui 按该高度撑开，导致整窗高度被拉到整屏，按钮按 `Align::Center` 垂直居中，后续内容排在它下方。
- **代码定位**：`rust-core/crates/vplib-desktop/src/ui/book_detail.rs` 中 `egui::Window::new(\"图书详情\")` 内首次加入的关闭按钮行。
- **对照**：仓库内其它位置的右对齐按钮（`sync_dialog.rs`、`service_desk.rs`、`category_panel.rs`）都先包一层 `ui.horizontal(|ui| { … })` 再调用 `with_layout`，因此高度只占一行按钮。

## 修复
- **修改方案**：用 `ui.horizontal(|ui| { … })` 包裹关闭按钮的 `right_to_left` 布局，使该行高度只由按钮决定。
- **代码变更**：
  - `rust-core/crates/vplib-desktop/src/ui/book_detail.rs`：关闭按钮行改为 `ui.horizontal` + `ui.with_layout(right_to_left)`。
  - `rust-core/crates/vplib-desktop/src/ui/mod.rs`：新增 `ui::tests::book_detail_window_stays_compact_instead_of_filling_the_screen`，用 `egui::Context` 无头运行 4 帧并检查详情窗区域高度 < 620 px、宽度约 450 px、中心仍靠近屏幕中央。
- **边界处理**：仅调整详情窗顶部行布局，不改关闭动作、背景点击区域、Esc 返回、分类列表与数据逻辑。

## 本机验证
- **自动化测试**：`cargo test -p vplib-desktop book_detail_window_stays_compact` 通过；此前 `cargo test -p vplib-desktop` 101 项全部通过。
- **构建**：`scripts/build-windows.ps1` 重新生成 `ConiLibrary.exe` 与 `dist/ConiLibrary-Setup-0.1.0.exe`（退出码 0）。
- **手动验证场景**：
  1. 在 L2 书架抽出书本，确认详情窗恢复紧凑居中，右上角有“关闭  Esc”按钮，内容完整可见。
  2. 点击“关闭  Esc”或书架空白处，确认详情窗关闭、书本回到书架。
