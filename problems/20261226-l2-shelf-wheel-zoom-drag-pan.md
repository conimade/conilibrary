# 问题记录：Windows 桌面端 L2 书架页面不支持滚轮缩放与拖动平移，难以查找书架深处的书

## 现象
- **环境**：Windows 桌面端 `vplib-desktop`（1360 × 910 默认窗口，egui 2D L2 书架页）。
- **操作步骤**：进入任一分类的 L2 书架页面，滚动鼠标滚轮，或在书架木框 / 空白区域按住鼠标左键拖动。
- **预期结果**：滚轮可以放大 / 缩小整个书架；按住木框或空白处拖动可以把整个书架上下左右自由移动，方便查看和点到任意书脊。
- **实际结果**：L2 书架始终按窗口自适应大小固定显示；纵向滚轮没有任何反应，左键拖动木框或空白也没有任何移动，书脊过小时无法放大查看。

## 根因
- **核心原因**：L2 书架页只有固定的自适应适配变换（`shelf_screen_rect`），没有可变的视图变换状态；`InputMapper::on_mouse_wheel` 在 L2 仅处理横向滚轮切换书架，纵向滚轮被忽略；`InputMapper::on_mouse_button` 在 L2 只在命中书脊时抽书，未命中木框/空白时直接返回 `None`，主循环也没有拖拽平移状态。
- **代码定位**：
  - `rust-core/crates/vplib-desktop/src/ui/l2_shelf.rs`：`shelf_screen_rect`、`viewport_to_frame`、`draw`。
  - `rust-core/crates/vplib-desktop/src/main.rs`：`on_cursor_moved`、`MouseWheel` / `MouseInput` 分支。
  - `rust-core/crates/vplib-desktop/src/input_mapper.rs`：`on_mouse_wheel`、`on_mouse_button`（L2 分支）。
- **诊断佐证**：原有测试仅覆盖 L2 横向滚轮切换书架，没有 L2 缩放或平移用例。

## 修复
- **修改方案**：为 L2 书架引入 `L2ShelfView`（`zoom` + `pan_x`/`pan_y` 逻辑像素偏移），绘制与拾取共用同一套视图变换；纵向滚轮围绕鼠标位置缩放，按住木框或空白拖动则平移整个书架；平移不做边界限制；切换书架或回到 L1 时恢复自适应视图。
- **代码变更**：
  - `ui/l2_shelf.rs`：新增 `L2ShelfView`（`reset`、`sync_shelf`、`pan_by`、`zoom_at`）、`shelf_screen_rect_with_view`、`viewport_to_frame_with_view`；`draw` 使用变换后的书架外框，状态栏提示补充缩放/拖动说明。
  - `ui/mod.rs`：`WorkspaceController` 持有 `l2_view`，`advance` 在进入 L2 时按书架 ID 同步（换架重置），回到 L1 时重置。
  - `main.rs`：L2 状态纵向/触控板滚轮调用 `l2_view.zoom_at` 并以指针为锚点刷新悬停；左键按下命中书脊沿用抽书逻辑，未命中则进入书架拖拽平移，移动时累加 `pan_by`，释放或离开窗口结束拖拽；指针拾取改用 `viewport_to_frame_with_view`。
- **边界处理**：缩放限定在 `0.5 ..= 8.0`，非有限数值输入被忽略；横向滚轮切换书架、点击书脊抽书、L1/L3 行为保持不变；仅改变内存中的视图状态，不触碰数据库与用户文件。

## 本机验证
- **自动化测试**：`cd rust-core && cargo check --workspace && cargo test --workspace`，新增 `l2_shelf` 单元测试覆盖缩放锚点固定、缩放上下限、无限平移、平移后拾取映射一致、换架与重置恢复自适应视图。
- **构建与部署**：见上述 `cargo check`。
- **手动验证场景**：
  1. 进入 L2 书架，向上/向下滚动滚轮，书架围绕鼠标放大 / 缩小。
  2. 在木框或空白处按住左键拖动，书架跟随鼠标任意方向移动；点击书脊仍能抽书。
  3. 切换到相邻书架或返回 L1 再进入，书架恢复自适应大小。
