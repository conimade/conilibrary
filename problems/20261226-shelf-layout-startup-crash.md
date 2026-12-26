# 构建后应用启动即退出：书架布局溢出导致工作区初始化失败

## 现象
- **环境**：Windows 桌面端 ConiLibrary（`vplib-desktop`，winit + egui + wgpu）。
- **操作步骤**：完成构建（Release `ConiLibrary.exe` / 安装包）后运行应用。
- **预期结果**：主窗口正常打开并显示 3D 图书馆。
- **实际结果**：点开后立即关闭，无界面。命令行运行立即以退出码 1 结束，并输出：
  `[ConiLibrary] fatal error: shelf layout error: shelf 100 has no slot for book 3667975622384436964 (47.00 px > 27.81 px)`

## 根因
- **核心原因**：`WorkspaceController::new` 按 `ceil(单类最大书数 / 6)` 动态选书架列数，并截断到 32 列。单类藏书 386 本（知识库实际数据）时列数取 32，每个书格宽度只有 `(3200 - 140 - 70×31) / 32 = 27.81 mm`；而书脊宽度最大 55 mm（该本书 47 mm），`ShelfBayLayout::new` 把书放进空格时判定放不下，返回 `ShelfOverflow`。`DesktopApp::new` 将错误向上传播，`main` 打印错误后退出，因此应用启动即关闭。
- **代码定位**：
  - `rust-core/crates/vplib-desktop/src/ui/mod.rs`：`WorkspaceController::new` 中 `columns = max_books.div_ceil(L2_SHELF_TIERS).clamp(5, 32)`；`reload_shelf` 按 `capacity = columns * tiers` 截断书脊。
  - `rust-core/crates/vplib-scene/src/l2_shelf.rs`：`ShelfBayLayout::new` 在空书格宽度小于书脊宽度时返回 `L2ShelfError::ShelfOverflow`。
- **诊断佐证**：
  - 以只读副本检查本机 `library.db`：分类 1 有 386 本书（书脊 21–54 mm），分类 6 有 232 本；两者都会触发 32 列配置。
  - 修复前 Debug 与 Release 可执行文件均报同一错误并退出码 1。

## 修复
- **修改方案**：
  1. 新增 `choose_shelf_config`：按所有分类的实际书脊宽度尝试布局，从期望列数（上限取“书格宽度仍 ≥ 55 mm 最大书脊”的最大列数，即 25 列）向下递减到标准 5 列，选出能完整装下全部分类书籍的最大列数；本机数据结果为 9 列（书格宽 277.78 mm），386 本书全部容纳。若 5 列仍放不下，则退回 5 列。
  2. `reload_shelf` 不再按 `columns * tiers` 截断书籍，而是先尝试装入全部书脊；若物理空间不足，二分查找能容纳的最长前缀，超出部分保留在目录中（仍可通过检索/常用书架访问），不再让刷新或启动失败。
  3. `reload_deck` 在目录变化后重新计算列数配置，并在重建 deck 时保留当前书架。
- **代码变更**：
  - `rust-core/crates/vplib-desktop/src/ui/mod.rs`：新增 `max_shelf_columns`、`shelf_spines`、`choose_shelf_config`；改写 `WorkspaceController::new` 的布局配置来源、`reload_deck` 与 `reload_shelf`；新增回归测试 `ui::tests::startup_layout_fits_hundreds_of_books_in_one_category`（386 本混合宽度书籍全部上架；600 本 55 mm 书籍时安全降级不报错）。
- **边界处理**：未改动 `vplib-scene` 的错误契约与布局算法，未改动数据库结构、序列化与持久化逻辑；书格宽度始终不小于最大书脊宽度（55 mm），避免任何单本书无法入格；极端超量时仅隐藏超出物理容量的书脊，不删除任何数据。

## 本机验证
- **自动化测试**：`cd rust-core && cargo test -p vplib-desktop` 全部通过（101 passed, 0 failed）。
- **构建**：`cargo check -p vplib-desktop` 通过（仅既有 warning）；`scripts/build-windows.ps1` 重新生成 `ConiLibrary.exe` 与 `dist/ConiLibrary-Setup-0.1.0.exe`（退出码 0）。
- **启动验证**：复制本机 `%LOCALAPPDATA%\ConiLibrary\library.db` 到临时目录并将 `LOCALAPPDATA` 指向该临时目录，分别运行 Debug 与 Release `ConiLibrary.exe`，均正常进入 wgpu 初始化（`[ConiLibrary] wgpu ready: backend=Dx12 adapter=Intel(R) UHD Graphics`）并持续运行到超时退出（退出码 124），不再启动即崩溃；未触碰真实数据目录。
- **手动验证场景**：
  1. 运行新构建的 `ConiLibrary.exe` 或安装包，确认主界面正常打开、不再闪退。
  2. 进入分类 1（386 本）与分类 6（232 本）书架，确认书籍全部显示、书脊可点击。
  3. 再次导入大量书籍后确认刷新书架正常。
