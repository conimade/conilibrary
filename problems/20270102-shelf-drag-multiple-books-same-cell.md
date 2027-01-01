# 问题记录：Windows/Android 书架拖拽多本书到同一格后只显示最后一本

## 作者
- DeepSeek（opencode agent）

## 现象
- **环境**：Windows 桌面端 `vplib-desktop`（ConiLibrary L2 egui 书架）；Android 端 `core-common` L2 书架同步复现同构问题。
- **操作步骤**：在 L2 书架中依次把 5 本书拖入同一个目标格（例如“第 2 层第 2 列”）。
- **预期结果**：拖入目标格的书应按书脊并排显示在该格内（已有书保留，新书接在目标格已有书脊之后），提示移动成功并写入同步日志。
- **实际结果**：状态提示每次都说“已将《…》移动到第 2 层第 2 列并写入同步日志”，但目标格最终只剩最后拖入的 1 本，之前拖入的 4 本被挪回各自来源格或其它空槽。

## 根因
- **核心原因**：书架“格”被错误地当成“单本书槽位”。拖拽落库逻辑在目标格已有同类别书时执行“交换/腾挪”：把目标格原有书搬到拖拽书的旧槽位（或首个空槽）。由于每拖入一本都会把上一本挤出目标格，连续拖 5 本就只剩最后 1 本。实际上一个书架格是横向并排容纳多本书脊的容器，`shelf_slot` 只表示“所在格”，并不表示独占格。
- **代码定位**：
  - Windows：`rust-core/crates/vplib-desktop/src/ui/mod.rs` 的 `WorkspaceController::move_book_to_slot`。
  - Android：`core-common/src/main/java/com/vplib/ui/library3d/LibraryViewModel.kt` 的 `updateBookShelfSlot`/`persistShelfSlotSwap`；`BookDetailBottomSheet.kt` 的 `LibraryShelfLayout` 也是每格单本映射（`Map<Int, ShelfBookSlot>`）；`LibraryScreen.kt` 的 `applyShelfSlot` 还会把被交换者的本地槽位覆盖同步改掉。
  - 布局层 `ShelfBayLayout::new`（Windows）和 `L2ShelfScreen.layoutSpines`（Android）本身已支持同一格并排摆放多本显式 `shelf_slot` 的书，问题只在持久化/状态模型层。
- **诊断佐证**：新增回归测试模拟连续把 6 本书拖到同一格，旧实现只保留最后 1 本；修复后 6 本全部 `slot_of_book == Some(7)` 且数据库 `shelf_slot` 均为 `7`。

## 修复
- **修改方案**：拖拽只修改被拖拽书自身的 `shelf_slot`、`updated_at`、`sync_version` 并写入同步日志；不再搬动/交换目标格原有书籍。目标格已有书与拖入书由布局层按确定性顺序并排渲染。
- **代码变更**：
  - `rust-core/crates/vplib-desktop/src/ui/mod.rs`：移除 `move_book_to_slot` 中的 occupant 查找、交换/回退分支，仅更新当前书。
  - `core-common/.../LibraryViewModel.kt`：移除 `persistShelfSlotSwap`，`updateBookShelfSlot` 只更新当前书并追加单条 UPSERT 同步日志。
  - `core-common/.../BookDetailBottomSheet.kt`：`CategoryShelfState.slots` 改为 `Map<Int, List<ShelfBookSlot>>`，`build`/`updateBook`/`moveBookCategory`/`moveBookToSlot` 支持一格多书，`moveBookToSlot` 不再移动原有书。
  - `core-common/.../LibraryScreen.kt`：`applyShelfSlot` 不再为被交换者写本地槽位覆盖。
  - 回归测试：`ui::tests::move_book_to_slot_appends_into_occupied_cell_without_displacing_existing_books`、`updateBookShelfSlotPacksIntoOccupiedCellWithoutMovingExistingBooks`、`shelfLayoutHonorsExplicitShelfSlotAndPacksMovedBookIntoOccupiedCell`。
- **边界处理**：仅修改 `shelf_slot` 等位置字段，不触碰阅读进度、字符偏移、笔记、`content_hash` 等用户数据；每本被拖拽书各自递增 `sync_version` 并写同步日志，保持跨端同步同构；目标格书脊超宽时沿用既有布局降级策略，不修改数据库原始数据。

## 本机验证
- **自动化测试**：
  - `cd rust-core && cargo check --workspace` 通过。
  - `cd rust-core && cargo test -p vplib-desktop-lib --bin ConiLibrary` 全绿（116 passed，1 ignored）。
  - `./gradlew.bat testDebugUnitTest --tests "com.vplib.ui.library3d.BookDetailBottomSheetTest" --tests "com.vplib.ui.library3d.LibraryViewModelTest"` 全绿。
- **构建与部署**：已完成源码修复与自动化验证，未在本机重新打包安装。
- **手动验证场景**：
  1. Windows L2 书架连续把多本书拖入同一格，目标格应并排显示全部书籍且原有书位置不变。
  2. 重启应用后，同一格多本书的并排位置保持。
  3. 其它格未受影响，单击书脊抽书打开详情的交互不变。
