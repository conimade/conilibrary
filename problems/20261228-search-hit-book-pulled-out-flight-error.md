# 问题记录：图书详情展开时点击服务台检索结果报错 cannot fly to shelf while in BookPulledOut

## 现象
- **环境**：Windows 桌面端 ConiLibrary（`vplib-desktop`，默认 1360×910 窗口）
- **操作步骤**：在 L2 点击书脊拉出图书详情（场景进入 `BookPulledOut`），然后按 `Ctrl+F` 打开「服务台检索」，点击任意搜索结果。
- **预期结果**：关闭详情/检索浮层，取消当前抽书状态，镜头飞往目标图书所在分类的 L2 书架并高亮该书脊。
- **实际结果**：底部弹出错误提示 `操作失败：scene transition error: cannot fly to shelf while in BookPulledOut`，检索窗口保持打开且场景状态未变化。

## 根因
- **核心原因**：`SceneTransition::fly_to_shelf` 仅允许 `OverviewL1`、`ShelfViewL2`、`FlyingToShelf` 三种状态；而服务台检索仍可在图书详情展开的 `BookPulledOut` 状态下打开并点击结果，`WorkspaceController::focus_book` 直接调用 `fly_to_shelf`，返回 `TransitionError::InvalidState { state: BookPulledOut, action: "fly to shelf" }`。
- **代码定位**：
  - `rust-core/crates/vplib-scene/src/transition.rs` 中的 `SceneTransition::fly_to_shelf` 状态判断。
  - `rust-core/crates/vplib-desktop/src/ui/mod.rs` 中的 `WorkspaceController::focus_book`。
- **诊断佐证**：用户截图中的错误文本与 `TransitionError::InvalidState` 的显示格式完全一致；已有 `BookPulledOut` 状态下详情卡片在检索窗口后方可见，证明触发时场景确处于该状态。

## 修复
- **修改方案**：允许 `SceneTransition::fly_to_shelf` 在 `BookPulledOut` 状态下调用，复用既有飞行初始化逻辑，将抽书/展开动画状态清零（`pull_progress = 0`、`pull_active = false`、`open_active = false`、`book_id = None`）并切换到 `FlyingToShelf`。控制器随后关闭检索浮层、清除详情状态并高亮目标图书。
- **代码变更**：
  - `rust-core/crates/vplib-scene/src/transition.rs`：`fly_to_shelf` 合法状态集合加入 `SceneState::BookPulledOut`。
  - 新增 `ui::tests::search_hit_from_open_detail_cancels_pull_and_flies_to_target_shelf` 与 `transition::tests` 中对应断言，覆盖抽书完成后从检索结果跳转另一分类书架的路径。
- **边界处理**：`BookPulledOut` 逆向收回动画同样可被新飞行取代，飞行起始位置为当前相机；不影响 `OverviewL1`/`ShelfViewL2`/`FlyingToShelf` 原有行为与无效状态保护。`ReadingL3`/`OpeningBook` 状态限制保持不变。不涉及数据库、文件或同步数据结构变更。

## 本机验证
- **自动化测试**：`cargo test -p vplib-scene -p vplib-desktop` 全绿（vplib-desktop 116 passed，vplib-scene 29 passed）。
- **构建与部署**：`cargo test` 已重新编译 `vplib-scene` 与 `vplib-desktop`，无新增编译错误。
- **手动验证场景**：
  1. 进入 L2 拉出图书详情后按 `Ctrl+F` 搜索并点击另一本书，不再出现 `cannot fly to shelf while in BookPulledOut`，详情关闭并飞往目标书架且高亮该书脊。
  2. 拉出详情后点击同分类/其他分类结果均可正常飞行。
  3. 原有 Esc 放回书架、分类索引跳转、检索结果飞行流程回归正常。
