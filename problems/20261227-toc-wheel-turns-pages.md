# 问题记录：Windows 阅读器在目录索引用鼠标滚轮滚动时会误触发翻页/跳转

## 现象
- **环境**：Windows 桌面端 ConiLibrary（vplib-desktop，winit + egui）
- **操作步骤**：进入 L3 阅读视图，点击页面中部打开顶部工具栏与右侧「目录索引」浮窗；将鼠标移到目录索引列表上，用滚轮上下滚动目录。
- **预期结果**：滚轮只滚动目录索引列表，不改变当前阅读页/章节；只有鼠标左键单击某条目录项才跳转到对应章节。
- **实际结果**：滚轮滚动目录时，底层阅读器同时把滚轮当成翻页手势，阅读页面/章节被切换，产生「滚轮触发跳转」的错觉。

## 根因
- **核心原因**：L3 阅读视图的 `WindowEvent::MouseWheel` 处理只区分是否处于 L3 与是否允许翻页按键，没有判断鼠标是否停留在 egui 浮层（目录索引/工具栏/选区工具条/笔记编辑器）上；滚轮事件既传给 egui 滚动列表，又直接调用 `ReaderHud::handle_wheel_delta` 翻页。
- **代码定位**：`rust-core/crates/vplib-desktop/src/main.rs` 的 `WindowEvent::MouseWheel` 分支；`rust-core/crates/vplib-desktop/src/ui/reader_hud.rs` 中的 `ReaderHud::pointer_over_ui` 与 `handle_wheel_delta`。
- **诊断佐证**：`ui_regions` 已记录浮层矩形用于阻止鼠标按下选区（`pointer_down` 路径已检查 `pointer_over_ui`），唯独滚轮路径未复用该判断；单测 `wheel_over_toc_panel_region_does_not_turn_pages` 复现了该判断缺失导致的行为差异。

## 修复
- **修改方案**：新增 `ReaderHud::wheel_turns_pages_at(x, y)`，仅当允许翻页且光标不在任何浮层 UI 区域内时返回 `true`；`main.rs` 的滚轮处理改用它决定是否调用 `handle_code_wheel` / `handle_wheel_delta`，光标在浮层上时只让 egui 消费滚轮滚动目录，不翻页。
- **代码变更**：
  - `rust-core/crates/vplib-desktop/src/ui/reader_hud.rs`：新增 `pub fn wheel_turns_pages_at(&self, x: f32, y: f32) -> bool`。
  - `rust-core/crates/vplib-desktop/src/main.rs`：`MouseWheel` 分支改用 `self.reader.wheel_turns_pages_at(...)` 门控滚轮翻页。
  - 新增单元测试 `wheel_over_toc_panel_region_does_not_turn_pages`。
- **边界处理**：光标位置未知（`cursor_logical` 为 `None`）时按非 UI 处理，保持原有翻页能力；目录行跳转仍只由 `row_response.clicked()`（鼠标左键点击）触发，滚轮不再经过该路径。不涉及数据结构、持久化或版本变更。

## 本机验证
- **自动化测试**：`cd rust-core && cargo check --workspace` 通过；`cargo test -p vplib-desktop wheel_over_toc_panel_region_does_not_turn_pages` 通过（1 passed）。
- **构建与部署**：仅 `cargo check` / 测试编译验证，未重新打包安装。
- **手动验证场景**：
  1. 待实机确认：打开目录索引后在该浮窗上滚轮上下滚动，只滚动目录、不翻页。
  2. 待实机确认：左键单击目录项仍正常跳转到对应章节。
  3. 待实机确认：鼠标移出目录浮窗后在页面上滚轮仍可正常翻页。
