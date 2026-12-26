# Windows 阅读页顶部页眉标题栏冗余且底部页码带背景条未居中

## 现象
- **环境**：Windows 桌面端 ConiLibrary（`vplib-desktop`，winit + egui + `vplib-reader`）。
- **复现步骤**：导入任意 EPUB/TXT，进入 L3 双页/单页阅读视图。
- **预期结果**：阅读页顶部不再显示书名与章节名标题栏；底部页码去除整条背景色，左页与右页的页码分别水平居中贴近各自页面底部。
- **实际结果**：每页顶部绘制带底色的页眉文字（书名 · 章节名）；底部页码位于整条 `chrome_bar` 背景条内且左对齐，进度条仍位于页脚下方。

## 原因
- **根本原因**：桌面端 `ReaderSession::page_content` 为每页传入 `书名 · 章节名` 作为 `ReaderChrome.header`；共享渲染计划 `build_page_plan` 固定为页脚生成 `footer_bar` 背景矩形，并将页脚文字以 `chrome_px` 左对齐。
- **代码定位**：`rust-core/crates/vplib-desktop/src/ui/reader_hud.rs` 的 `ReaderSession::page_content` 与 `paint_page_plan`；`rust-core/crates/vplib-reader/src/render_pass.rs` 的 `build_page_plan`、`TextLinePlan` 与 `ReaderRenderPass::prepare_text`。
- **代码验证**：`TextLinePlan` 仅有 `x` 左边界锚点，没有对齐方式；`build_page_plan` 无条件构造 `footer_bar`（`theme.chrome_bar`）且页脚文字 `x = chrome_px`。双页合成 `compose_spread_plan` 将左右页各自平移半屏，需要每页在本地坐标系中居中后再偏移。

## 修改
- **修改方向**：桌面端不再传入页眉内容（保留布局安全区，不改变分页契约）；页脚背景条置空，页脚文字以页宽中点为锚点并新增 `TextAlign` 对齐元数据，egui 与 wgpu 文本渲染按对齐方式计算实际绘制起点。保留底部进度条与现有页码文本格式。
- **代码修改**：
  - `reader_hud.rs`：`page_content` 改用 `ReaderChrome::new("", footer)`；`paint_page_plan` 按 `line.align` 选择 `Align2::CENTER_TOP` / `RIGHT_TOP` / `LEFT_TOP`。
  - `render_pass.rs`：`TextLinePlan` 增加 `align: TextAlign` 字段（默认 `Left`）；页脚不再生成 `footer_bar`，文字 `x = page_w * 0.5`、`align = TextAlign::Center`；`prepare_text` 在 GPU 文本上传前按测量行宽换算居中/右对齐的 `left` 坐标。
  - `dual_page.rs` / `render_pass.rs`：更新共享渲染与双页合成测试断言（页脚居中于各自半页 340 / 1020，且 `footer_bar` 为空）。
  - `docs/WINDOWS_DESKTOP_SPEC.md`：同步更新双页阅读页眉页脚视觉规范。
- **边界处理**：仅改变渲染与页眉/页脚展示，不修改任何数据库、同步载荷、分页安全区或阅读锚点逻辑；`TextLinePlan.align` 为内存渲染计划字段，默认 `Left`，不影响正文、代码块、脚注等既有行定位。

## 验证结果
- **自动化测试**：
  - `cd rust-core && cargo test -p vplib-reader`：105 项全部通过。
  - `cd rust-core && cargo test -p vplib-desktop`：98 项全部通过，新增 `reading_pages_omit_header_and_center_footer_without_background_bar` 覆盖桌面端双页无页眉、无页脚背景条、左右页脚分别居中（x=340 / x=1020）。
  - `cd rust-core && cargo check --workspace` 与 `cargo test --workspace -j 1` 通过（全工作区测试共 322 项通过）。
- **编译与部分验证**：`vplib-reader` 与 `vplib-desktop` 均编译通过；未改动 Android 端 Compose 阅读界面。
- **手动验证步骤**：
  1. 启动 Windows 桌面端并打开任意 EPUB，确认阅读页顶部不再出现书名/章节名标题栏与底色条。
  2. 在 `1360×910` 双页模式下，确认左页与右页底部的「第 X / Y 页 · Z%」分别位于各自页面底部中间，且页码后方没有整条背景色。
  3. 缩窄窗口切换为单页模式，确认页码同样位于页面底部中间且无背景色；翻页、划词与进度显示保持正常。
