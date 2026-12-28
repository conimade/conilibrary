# 导入去重补强与设置页展示用户数据存储位置

## 现象
- **问题描述**：导入书籍时担心同一本书被重复导入；设置中看不到用户数据（导入的电子书、数据库、封面等）实际存放在哪里。
- **预期结果**：重复内容按内容哈希自动跳过（含已软删除的旧记录），并在设置中清楚展示各类用户数据的存储路径。
- **实际结果**：既有实现仅对未删除书籍做 BLAKE3 去重，软删除书籍重新导入会生成重复行；Android / Windows 均缺少通用的设置入口来查看存储位置。

## 原因
- **根因**：导入器加载去重哈希集合时只读取 `is_deleted = 0` 的书籍；设置界面此前只有阅读器设置，没有应用级“用户数据位置”面板。
- **代码定位**：
  - `app/src/main/java/com/vplib/data/parser/BookImporter.kt`（`importSourcesLocked` 使用 `getActiveBooks()`）
  - `rust-core/crates/vplib-desktop/src/importer/mod.rs`（`run_import_batch` 使用 `load_books()`）
  - `app/src/main/java/com/vplib/ui/library3d/LibraryScreen.kt` 与 `rust-core/crates/vplib-desktop/src/ui_overlay.rs`（顶部操作栏缺少设置入口）

## 修复
- **修复方案**：
  1. 去重集合改为读取全部书籍（包括软删除 tombstone），但书架分类计数仍只统计活跃书籍，确保不会重复插入同一内容。
  2. Android 新增 `StorageSettingsDialog`，从主书架右上角“设置”打开，展示数据根目录、数据库、电子书、封面、字体、离线模型路径。
  3. Windows 新增 `ui/settings_dialog.rs`，在顶部控制栏增加“设置”按钮，展示数据库、`books/`、`covers/`、`certs/`、阅读器设置与窗口状态路径。
- **边界处理**：全部为只读展示与内存去重逻辑变更，不修改数据库 Schema、不新增迁移、不删除或覆盖任何用户数据。

## 验证
- **自动化测试**：
  - `./gradlew testDebugUnitTest --tests "com.vplib.data.parser.BookImporterTest" --tests "com.vplib.ui.library3d.LibraryScreenTest"` 通过（含软删除后重导跳过、设置弹窗展示路径用例）。
  - `cargo check -p vplib-desktop`、`cargo test -p vplib-desktop duplicate_content_is_skipped`、`cargo test -p vplib-desktop overlay_state_defaults` 通过。
- **手动验证建议**：
  1. 导入同一本电子书两次，确认第二次提示“重复跳过”且书架数量不变。
  2. 打开右上角“设置”，确认显示的数据库与 `books` 目录真实存在且包含导入文件。
