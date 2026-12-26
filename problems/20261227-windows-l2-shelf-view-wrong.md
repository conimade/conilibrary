# 问题记录：Windows 桌面端进入书架（L2）视图异常，出现巨大木质遮挡并伴随“操作失败：cannot fly to shelf while in FlyingToShelf”

## 现象
- **环境**：Windows 10/11，ConiLibrary 桌面端（winit + egui + wgpu），已完成 3D L1 接入。
- **操作步骤**：在 L1 图书馆俯视图点击分类书架 / 分类索引进入 L2 书架视图，或在镜头飞行途中再次点击其他书架。
- **预期结果**：显示与 Android 端 `L2ShelfScreen` 一致的 5×6 正面木质书架，书脊可点击抽书，飞行中可重新选择目标书架。
- **实际结果**：画面被巨大的棕色几何面占满，只露出顶部少量背景；底部出现错误提示 `操作失败：scene transition error: cannot fly to shelf while in FlyingToShelf`。

## 根因
- **核心原因一（视图错误）**：桌面端在 L2 仍使用 `vplib_renderer::L1Pass` 的俯视总览模型，并按 `SceneTransition` 的 L2 平视相机位姿渲染。L1 模型是为了俯视展示而做的低模弧形书柜（书脊平铺在柜顶），用第一人称平视相机贴近后只看到柜体侧壁的大块纯色几何面。
- **核心原因二（状态错误）**：`SceneTransition::fly_to_shelf` 仅允许 `OverviewL1 | ShelfViewL2`，镜头飞行中（`FlyingToShelf`）再次选择分类会返回 `InvalidState`，被桌面端显示为操作失败提示。
- **代码定位**：
  - `rust-core/crates/vplib-desktop/src/ui_overlay.rs`：此前所有非 L3 状态都调用 `self.scene.render(...)` 绘制 L1 场景；
  - `rust-core/crates/vplib-scene/src/transition.rs` 中 `SceneTransition::fly_to_shelf` 的状态校验；
  - Android 端参考实现：`app/src/main/java/com/vplib/ui/library3d/L2ShelfScreen.kt`（L2 为正面 2D 书架，而非 L1 3D 模型）。

## 修复
- **修改方案**：
  1. 桌面端 L2（`ShelfViewL2` / `BookPulledOut` / `OpeningBook`）改为由 egui 绘制正面木质书架，数据来自共享的 `L2ShelfDeck` 布局；L1 3D 模型只在 `OverviewL1` 与 `FlyingToShelf` 镜头飞行阶段渲染。
  2. 书脊点击/悬停坐标复用同一“窗口 → 书架帧像素”映射，保证点击命中绘制出的书脊。
  3. `fly_to_shelf` 允许在 `FlyingToShelf` 状态下重新指定目标书架（从当前相机位置平滑飞向新目标）。
- **代码变更**：
  - 新增 `rust-core/crates/vplib-desktop/src/ui/l2_shelf.rs`：`shelf_screen_rect`、`viewport_to_frame`、`draw`，负责木质书架外框、6 层隔板、书脊配色、竖排书名与金色选中描边。
  - `rust-core/crates/vplib-desktop/src/ui_overlay.rs`：L2 状态调用 `ui::l2_shelf::draw`；仅 `draw_l1` 状态下渲染 `L1Pass`。
  - `rust-core/crates/vplib-desktop/src/main.rs`：L2 状态将鼠标逻辑坐标经 `viewport_to_frame` 映射后交给 `InputMapper` 做书脊拾取。
  - `rust-core/crates/vplib-scene/src/transition.rs`：`fly_to_shelf` 状态集合加入 `FlyingToShelf`。
- **边界处理**：不涉及数据库、持久化格式或用户文件；L1 相机与 L2 布局中的 `L1Camera`/`L2ShelfDeck` 既有单测路径保持不变，输入映射器单测仍直接使用帧像素坐标。

## 本机验证
- **自动化测试**：`cargo check -p vplib-desktop -p vplib-scene` 通过；`cargo test -p vplib-scene -p vplib-desktop`：95 + 29 passed，0 failed。
- **手动验证场景**：
  1. L1 点击分类进入 L2，应看到 5×6 正面木质书架与彩色书脊，不再出现巨大遮挡平面。
  2. 鼠标悬停/点击书脊可高亮并抽出，弹上书目详情卡片。
  3. 镜头飞行途中再次点击其他分类不再报错，而是飞向新书架。
  4. 按 Esc 能回到 L1，3D 图书馆俯视图正常恢复。
