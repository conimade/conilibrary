# 问题记录：Windows 桌面端服务台检索窗口被撑宽且被其他浮层遮盖

## 现象
- **环境**：Windows 桌面端 ConiLibrary（`vplib-desktop`，egui 0.31，默认 1360×910 窗口）
- **操作步骤**：在 L1/L2（含图书详情卡片展开时）按 `Ctrl+F` 打开「服务台检索」，列表中包含较长书名或较多馆藏结果。
- **预期结果**：检索窗口保持固定紧凑宽度（约 640px）居中悬浮，并且位于分类索引、常用书架、图书详情等其他浮层之上。
- **实际结果**：检索窗口被结果行内容撑到几乎占满整个窗口宽度；右侧「21 类分类索引」、左侧「常用书架」以及图书详情卡片显示在检索窗口之上，遮挡了检索内容和结果行。

## 根因
- **核心原因**：
  1. `egui::Window` 仅设置了 `default_width(600.0)` 与 `ui.set_width(600.0)`，没有限制窗口最大宽度；结果行使用不换行的 `ui.horizontal` 且书名/作者/ISBN 未截断，长文本会撑大窗口的最小内容尺寸，导致窗口自动扩宽。
  2. 服务台检索窗口未设置 `Order::Foreground`，使用默认的 `Order::Middle`；而常用书架和分类索引 Area 使用 `Order::Foreground`，因此始终绘制在检索窗口之上。同时 `draw_overlays` 中检索窗口最先绘制，进一步放大了被后续浮层覆盖的问题。
- **代码定位**：
  - `rust-core/crates/vplib-desktop/src/ui/service_desk.rs` 中的 `draw`：窗口尺寸约束与结果行布局。
  - `rust-core/crates/vplib-desktop/src/ui/mod.rs` 中的 `draw_overlays`：浮层绘制顺序。
  - `rust-core/crates/vplib-desktop/src/ui/category_panel.rs`：常用书架与分类索引用 `Order::Foreground`。
- **诊断佐证**：截图显示检索窗口横跨整个 1360px 窗口，且左侧常用书架、右侧 21 类索引覆盖在检索结果上方。

## 修复
- **修改方案**：
  1. 服务台检索窗口显式设置 `.order(egui::Order::Foreground)`，并在 `draw_overlays` 中改为最后绘制；其余浮层仍按原顺序绘制。
  2. 为检索窗口增加固定宽度常量 `SERVICE_DESK_WIDTH = 640.0`，同时设置 `default_width`、`min_width`、`max_width` 与 `ui.set_width`，输入框宽度按窗口宽度自适应。
  3. 结果行改用 `horizontal_wrapped`，书名/作者/ISBN/笔记片段按字符数截断，滚动区域宽度自适应且不撑开窗口；顶部提示行同样允许换行。
- **代码变更**：
  - `ui/service_desk.rs`：新增 `SERVICE_DESK_WIDTH`、`truncate_chars`，窗口固定宽度与顶层顺序，结果行截断与换行。
  - `ui/mod.rs`：调整 `draw_overlays` 绘制顺序为分类/常用书架 → 图书详情 → 服务台检索。
- **边界处理**：不涉及数据库 Schema、持久化格式或用户文件写入；仅调整 egui 布局与绘制层级。新增 `service_desk_window_stays_compact_and_above_other_overlays` 回归测试，使用超长书名验证窗口宽度保持在 640px 附近，并验证检索层位于分类索引、常用书架、图书详情之上。

## 本机验证
- **自动化测试**：`cargo test -p vplib-scene -p vplib-desktop` 全绿（vplib-desktop 116 passed，vplib-scene 29 passed），包含新增的窗口宽度与层级回归测试。
- **构建与部署**：`cargo test` 已重新编译 `vplib-desktop` 与依赖，无新增编译错误（仅保留原有 warning）。
- **手动验证场景**：
  1. 打开含长书名/大量结果的服务台检索，窗口保持居中紧凑宽度，不再撑满屏幕。
  2. 在常用书架、21 类索引、图书详情同时显示时打开检索，检索窗口完整覆盖在这些浮层之上且可点击结果。
  3. 点击「关闭 Esc」可正常关闭检索窗口。
