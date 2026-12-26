# 图书详情窗缺少关闭按钮且点击书架空白处无法关闭

## 现象
- **环境**：Windows 桌面端 ConiLibrary（`vplib-desktop`，winit + egui）。
- **操作步骤**：在 L2 书架点击书脊抽出书本，弹出“图书详情”窗。
- **预期结果**：详情窗有明确的关闭按钮；在书架任意空白处点击即可关闭详情窗（书本回到书架）。
- **实际结果**：详情窗没有关闭按钮，只能点“放回书架”或按 Esc；点击书架空白处无反应。

## 根因
- **核心原因**：详情窗只在 `BookPulledOut` 状态下由 `book_detail::draw` 绘制，内容区没有关闭按钮；`InputMapper::on_mouse_button` 在 `BookPulledOut` 状态下对左键点击不做任何处理，书架背景由 `l2_shelf::draw` 直接用图层画笔绘制，不响应点击。
- **代码定位**：
  - `rust-core/crates/vplib-desktop/src/ui/book_detail.rs`：`draw` 中 `egui::Window::new("图书详情")`。
  - `rust-core/crates/vplib-desktop/src/ui/mod.rs`：`WorkspaceAction` 与 `apply_workspace_action`。
  - `rust-core/crates/vplib-desktop/src/input_mapper.rs`：`on_mouse_button` 的 `BookPulledOut` 分支为空。

## 修复
- **修改方案**：新增 `WorkspaceAction::CloseBookDetail`，与 `ReshelveSelectedBook` 共用 `reshelve_selected` 路径（`scene.request_back()` 并收起分类列表）；详情窗右上角增加“关闭  Esc”按钮；在详情窗下方增加全屏 `Background` 层点击区域，点击空白书架即发出关闭动作。
- **代码变更**：
  - `book_detail.rs`：窗口内容顶部追加右对齐“关闭  Esc”按钮；窗口绘制前用 `egui::Area`（`Order::Background`）铺满屏幕并监听点击。
  - `ui/mod.rs`：新增 `WorkspaceAction::CloseBookDetail`，在 `apply_workspace_action` 中映射到 `reshelve_selected`。
- **边界处理**：点击区域位于 `Background` 层，详情窗（`Window` 为 `Middle` 层、`interactable` 默认为真）以及顶栏、分类面板（`Foreground` 层）、检索/同步窗口（`Middle` 层）会优先消费自己的点击，因此点击详情窗内部、按钮或其他面板不会误关闭；Esc 原有返回链不变；未改动数据结构与持久化逻辑。

## 本机验证
- **自动化测试**：`cargo test -p vplib-desktop close_book_detail_action` 通过（新增 `ui::tests::close_book_detail_action_reshelves_pulled_book_and_dismisses_card`，覆盖关闭动作收起详情、保留书架状态与退出分类面板）。
- **构建**：`cargo check -p vplib-desktop` 通过（仅有既有 warning）。
- **手动验证场景**：
  1. 在桌面端点击书脊抽出书本，确认详情窗右上角出现“关闭  Esc”按钮，点击后详情窗关闭、书本回到书架。
  2. 再次抽出书本，点击书架空白区域，确认详情窗关闭。
  3. 点击详情窗内部按钮（如“修改分类”）或顶栏按钮，确认不会误关闭详情窗。
