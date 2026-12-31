# 功能实现记录：Windows/Android 书架书脊拖拽换位并同步 `shelf_slot`

## 需求
- **目标**：在 L2 书架视图中像现实书架一样把书脊从任意格拖到任意格（例如“第三格第二列”拖到“第一格第三列”），位置跨重启与多端同步保留。
- **平台**：Windows 桌面端 `vplib-desktop`（egui L2）与 Android 端 `core-common`（Compose `L2ShelfScreen`）。

## 方案
- **数据契约**：`books` 表新增可空整型 `shelf_slot`，取值 `0..29`，采用层优先坐标 `slot = tier * 5 + column`（5 列 × 6 层 = 30 格），`NULL` 表示沿用自动排版。字段与类型在 Android Room、Windows `rusqlite` 两套数据库及 `vplib-sync::BookRecord` 中保持同构。
- **无损迁移**：
  - Android `Migrations.MIGRATION_1_2`：`ALTER TABLE books ADD COLUMN shelf_slot INTEGER`，`CURRENT_VERSION = 2`，Room 导出 `schemas/com.vplib.data.db.AppDatabase/2.json`；不删除/重建任何表。`SyncLogCodec` 新增可空整数字段 `shelf_slot`。
  - Windows `vplib-desktop/src/db/migrations.rs`（及 `vplib-desktop-reader` 同构副本）：v1→v2 `ALTER TABLE books ADD COLUMN shelf_slot INTEGER`，保留原有完整性检查、事务回滚与迁移前 `.bak` 备份。
- **同步合并**：`vplib-sync` 的 `BookRecord.shelf_slot: Option<u32>`；同书合并时 `metadata_source.or(local).or(remote)` 选取槽位，避免普通进度同步抹掉书脊位置。
- **拖拽换位规则**：拖到空槽则写入目标槽；目标槽被同类别书占用时两端交换两本书的槽位；若书架已满则占用者回退自动排版（`NULL`），拖拽书仍落到目标槽。所有变更递增 `sync_version`、更新 `updated_at`，并在同一事务内写 `book` UPSERT 同步日志。
- **Android UI/状态**：
  - `L2ShelfScreen.kt`：`layoutSpines` 优先按 `book.shelfSlot` 映射 `unit = slot % 5`、`tier = slot / 5`；长按书脊触发拖拽（`detectDragGesturesAfterLongPress`），拖拽时高亮目标格并禁止父容器平移/翻页手势，松手回调 `onBookSlotChanged`。
  - `LibraryScreen.kt` / `LibraryViewModel.kt`：槽位覆盖乐观更新并调用 `updateBookShelfSlot` 在 Room 事务内交换占用者、各自 `BookDao.update`（自动追加 MessagePack UPSERT 日志），再刷新状态并通知运行时增量同步。
  - `BookDetailBottomSheet.kt`：`LibraryShelfLayout.build` 优先显式槽位并在占用冲突时回退首个空位；`moveBookToSlot` 实现交换/回退。
- **Windows UI/状态**：
  - `vplib-scene/src/l2_shelf.rs`：`SpineBook.slot: Option<usize>`；`ShelfBayLayout::new` 先放显式槽位（越界或超出格宽时降级到自动排版，避免一张坏元数据导致整架加载失败），再排版自动书；新增 `slot_index_at` / `slot_of_book`。
  - `ui/l2_shelf.rs`：新增 `L2SpineDrag`、目标槽高亮框、跟随光标的半透明书脊 ghost；单击在释放时触发抽书，移动超过 `L2_SPINE_DRAG_THRESHOLD = 6.0` 逻辑像素才进入拖拽，且与整架平移互斥。
  - `main.rs` / `ui/mod.rs`：记录按压书脊、抓取偏移与目标槽；松手调用 `WorkspaceController.move_book_to_slot` 校验 `0..30`、完成交换/回退、写库并刷新书架/状态栏；非法槽位返回 `WorkspaceError::InvalidShelfSlot` 且不触碰数据库。

## 数据安全与边界
- 无破坏性迁移、无物理删除；显式槽位异常（越界/同格溢出）只影响布局降级为自动排版，不修改数据库原始数据。
- 交换操作仅更新 `shelf_slot`、`updated_at`、`sync_version`，其余用户字段（标题、进度、字符偏移、content_hash 等）原样保留，并附有自动化断言。
- 安卓迁移测试在临时数据库文件上验证 v1 真实数据升级后仍完整且 `shelf_slot` 为可空 INTEGER；结束后清理临时库。

## 本机验证
- **自动化测试**：
  - `cd rust-core && cargo check --workspace` 通过。
  - `cd rust-core && cargo test --workspace` 全绿（`vplib-scene` 30 项，含显式槽位/越界回退/`slot_index_at`；`vplib-desktop` 114 项，含 `move_book_to_slot` 交换、持久化、同步版本与非法槽位；`vplib-desktop-reader` 51 项）。
  - `./gradlew.bat testDebugUnitTest` 全绿（含 `MigrationsTest` v1→v2 无损迁移、`LibraryViewModelTest` 槽位交换与同步日志、`BookDetailBottomSheetTest` 显式槽位布局与换位）。
- **手动验证场景**：
  1. Windows L2 书架按住书脊拖动超过阈值，目标格高亮并出现跟随 ghost，松手后书脊移动到目标格；拖到有书格时两书互换。
  2. Android L2 书架长按书脊拖拽到目标格，目标格高亮，松手后落位并写入数据库。
  3. 重启应用或双端同步后，手动摆放位置仍保持；未手动摆放的书继续自动排版。
  4. 单击（未拖动）书脊仍能正常抽书打开详情，整架拖动/缩放不受影响。
