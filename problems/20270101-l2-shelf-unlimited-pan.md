# 问题记录：书架视图（L2）拖到顶部/底部后无法继续拖动，未支持无限制拖放

## 现象
- **环境**：Windows 桌面端 `vplib-desktop`（egui L2 书架视图）与 Android 端 `core-common`（Jetpack Compose `L2ShelfScreen`）。
- **操作步骤**：进入任一分类的 L2 书架视图，放大后按住书架上下拖动；桌面端将鼠标拖到窗口顶部或底部边缘继续拖动。
- **预期结果**：书架可以沿任意方向无限制拖动，不会在顶部/底部被边界卡住。
- **实际结果**：
  - Android 端 `pan` 被 `(zoom - 1) * 700` 限制，拖到顶部或底部即被夹紧，无法继续移动；双指缩放回默认比例时 `pan` 还会被强制归零。
  - Windows 端 `L2ShelfView::pan_by` 本身无边界，但拖动依赖窗口内的 `CursorMoved` 事件；鼠标到达窗口顶部/底部边缘后触发 `CursorLeft`，拖动被取消，书架随即停在边界处无法继续。

## 根因
- **Android**：`core-common/src/main/java/com/vplib/ui/library3d/L2ShelfScreen.kt` 的单指拖动和双指变换分支都用 `coerceIn(-limit, limit)` 限制 `pan`（`limit = (zoom - 1) * 700`），并在 `newZoom <= 1.02` 时把 `pan` 重置为 `Offset.Zero`。
- **Windows**：`rust-core/crates/vplib-desktop/src/main.rs` 的 `WindowEvent::CursorLeft` 直接清除 `l2_dragging` 与 `l2_drag_last`；`on_cursor_moved` 没有在指针靠近窗口边缘时回收指针位置，导致拖出窗口后无法继续累积位移。

## 修复
- **修改方案**：
  - Android 端移除所有 `pan` 夹紧逻辑，单指（放大状态）与双指平移均直接累加位移，实现无边界拖动；缩放回小比例时不再强制清零已拖动的位置。
  - Windows 端在 L2 拖动过程中当逻辑指针进入窗口边缘 24px 区域时，自动把系统指针回收到窗口中心并同步重置拖拽基准点；`CursorLeft` 发生在 L2 拖动期间时同样回收到中心并保持拖动状态，从而支持无限连续拖动。
- **代码变更**：
  - `core-common/src/main/java/com/vplib/ui/library3d/L2ShelfScreen.kt`：双指变换与单指平移均改为无钳制的 `Offset(pan.x + dx, pan.y + dy)`，移除 `(zoom - 1) * 700` 边界与清零分支。
  - `rust-core/crates/vplib-desktop/src/main.rs`：新增 `DesktopApp::l2_drag_recenter_target` 边缘检测；`on_cursor_moved` 拖动时接近边缘自动 `set_cursor_position` 回收指针并重置 `l2_drag_last`；`CursorLeft` 在 L2 拖动中改为回收指针并保持拖动。
- **边界处理**：仅修改内存中的视图平移状态与指针回收，不涉及数据库、用户文件或持久化配置；缩放上下限、书脊拾取映射、书架切换与点击抽书逻辑保持不变。

## 本机验证
- **自动化测试**：
  - `cargo check --workspace` 通过。
  - `cargo test -p vplib-desktop-lib --bin ConiLibrary ui::l2_shelf` 8 项通过（含无限平移与平移后拾取映射一致用例）。
  - `./gradlew.bat :core-common:testDebugUnitTest` 构建并测试通过。
- **手动验证场景**：
  1. Android 端双指放大后向上/向下持续拖动书架，可一直拖过原有边界，不再卡在顶部或底部。
  2. Windows 端在 L2 书架中拖动到窗口顶部/底部边缘，指针自动回到窗口中心，书架继续跟随拖动。
  3. 点击书脊抽书、滚轮缩放、切换书架后复位等行为保持正常。
