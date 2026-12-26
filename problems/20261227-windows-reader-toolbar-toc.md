# Windows 阅读器顶部工具条常驻遮挡正文且缺少目录/设置入口

## 现象
- **环境**：Windows 桌面端 ConiLibrary（`vplib-desktop`，winit + egui）。
- **问题现象**：进入 L3 阅读视图后，深色顶部工具条始终悬浮在正文上方，遮挡顶部文字；点击目录、字号、代码显示等入口混杂在工具条上，与 Android 端“点击中部 30% 区域弹出目录面板与设置页”的交互不一致。
- **预期结果**：默认隐藏工具条；点击阅读区中部 30% 区域才显示工具条与目录导航；字号、代码折行、行号显示等设置从目录面板的“设置”按钮进入。
- **实际结果**：工具条常驻且直接平铺全部按钮，没有目录导航面板。

## 原因
- **根本原因**：`ReaderHud::draw` 每帧无条件绘制顶部 `conilibrary_reader_toolbar`，`pointer_up` 仅在左/右四分位执行翻页，中部点击没有定义任何交互。
- **代码定位**：`rust-core/crates/vplib-desktop/src/ui/reader_hud.rs` 中 `ReaderHud::pointer_up`、`ReaderHud::draw` 以及 `ReaderFrameSnapshot`。
- **代码验证**：Android 端 `ReaderContentScreen.kt` 中 `fx in 0.35f..0.65f && fy in 0.15f..0.85f` 打开目录面板，面板右上角齿轮进入设置页；桌面端缺少对应状态与分支。

## 修改
- **修改方向**：为 `ReaderHud` 增加 `menu_visible` / `settings_visible` 状态（打开新书或关闭会话时重置为隐藏）；`pointer_up` 在中部 30% 区域（`fx 0.35..=0.65`、`fy 0.15..=0.85`）打开菜单并取消选区，菜单打开时点击画布遮罩只关闭菜单不翻页；工具条与右侧目录/设置面板仅在 `menu_visible` 时绘制，并登记 `ui_regions` 防止穿透点击。
- **代码修改**：
  - `reader_hud.rs`：新增 `TocEntry` 快照、`jump_to_chapter` / `open_reader_settings` / `dismiss_reader_menu` 等接口；目录面板列出章节并高亮当前章节，点击跳转到章节首页并关闭面板；“设置”页包含字号 A-/A+、排版模式提示、代码块折行、代码行号开关；画布在菜单打开时绘制半透明遮罩；顶部工具条精简为标题、页码、上一页/下一页、书签、目录/设置、返回。
  - `main.rs`：Esc 优先关闭阅读器菜单，其次才取消选区。
- **边界处理**：目录跳转复用 `go_to_anchor`，保持进度锚点与批注对齐；阅读设置持久化格式 `ReaderSettings` 未改动；菜单打开时 `pointer_down` 提前返回，避免误触发文本选区或代码横向拖动。

## 验证结果
- **自动化测试**：`cargo test -p vplib-desktop reader_hud` 12 项全部通过，新增 `center_tap_shows_toolbar_and_toc_while_edges_still_turn_pages` 覆盖默认隐藏、中部点击打开、遮罩关闭、设置页开关、目录章节跳转及边缘翻页回归。
- **编译与部分验证**：`cargo check --workspace` 与 `cargo test --workspace` 通过。
- **手动验证步骤**：
  1. 打开任意 EPUB/TXT 进入阅读视图，确认顶部工具条默认不显示。
  2. 点击页面中部 30% 区域，确认顶部工具条与右侧目录面板同时出现。
  3. 点击目录条目，确认跳转到对应章节并关闭面板；点击“设置”，调整字号与代码显示开关，确认正文重排且锚点不漂移。
  4. 点击菜单外区域或按 Esc，确认菜单关闭且不误翻页；点击左右边缘仍正常翻页。
