# 问题记录：Windows 桌面端导入文件夹时扫描阶段无动态进度反馈

## 作者
- DeepSeek（本报告由 AI Agent 编写）

## 现象
- **环境**：Windows 桌面端 ConiLibrary V2.2（`vplib-desktop-lib`，winit + egui）
- **操作步骤**：
  1. 启动 ConiLibrary，通过导入文件夹入口选择一个包含大量电子书或多层子目录的文件夹。
  2. 观察界面顶部/状态栏提示，并等待导入开始。
- **预期结果**：扫描文件夹期间界面持续显示已检查的文件夹数量和已发现的候选电子书数量，扫描结束后立即进入按本导入并逐本刷新书架。
- **实际结果**：递归扫描阶段 `expand_inputs` 完整遍历目录树后才发出 `ImportEvent::Started`，在此之前没有任何事件或进度更新，用户只能看到静态的导入提示，体感为「卡在正在扫描文件夹」。

## 根因
- **核心原因**：`run_import_batch` 先同步执行 `expand_inputs(requested_paths)`，递归读取所有目录并收集全部候选路径，完成之后才调用 `emit(ImportEvent::Started { total })`。扫描期间后台工作线程虽然未阻塞 UI 线程，但没有任何事件被发送到 UI，因此界面无法给出动态反馈。
- **代码定位**：
  - `rust-core/crates/vplib-desktop/src/importer/mod.rs`：`run_import_batch` 中 `let mut expansion = expand_inputs(requested_paths);` 与 `expand_inputs` / `collect_directory` 递归遍历逻辑；`ImportEvent` 枚举只有 `Started` / `BookImported` / `Progress` / `Finished`。
  - `rust-core/crates/vplib-desktop/src/main.rs`：`drain_import_events` 只消费上述四种事件，扫描期间无状态可更新。
- **诊断佐证**：事件链中 `Started` 是首个事件，只能在目录树遍历完成后出现；对于深层目录树或慢速磁盘，遍历耗时可能长达数十秒，期间 UI 不重绘状态文本。

## 修复
- **修改方案**：在扫描阶段新增流式心跳事件 `ImportEvent::ScanProgress(ScanProgress)`，由 `ScanTracker` 在递归遍历过程中实时发送并节流，确保 UI 持续获得反馈；导入候选处理仍沿用既有的流式 `BookImported` / `Progress` 机制。
- **代码变更**：
  - `rust-core/crates/vplib-desktop/src/importer/mod.rs`：
    - 新增 `ScanProgress { scanned_dirs, found_candidates }` 结构体与 `ImportEvent::ScanProgress(ScanProgress)` 变体。
    - `expand_inputs` 改为接收事件回调并接入新的 `ScanTracker`；`scan_directory` 在遇到首个目录时立即发出 `(0, 0)` 初始心跳，遍历中按 100ms 时间间隔或 32 个目录的步长节流上报，扫描完成后在 `Started { total }` 之前强制发出最终统计心跳。
    - 保留原有去重、排序、符号链接跳过、失败项收集与 `Expansion` 结构语义，目录统计与候选发现数量单调递增。
  - `rust-core/crates/vplib-desktop/src/main.rs`：
    - `drain_import_events` 处理 `ScanProgress`，状态栏显示「正在扫描文件夹：已检查 N 个文件夹 · 发现 M 项可导入…」。
    - `submit_import` 的初始状态提示改为「正在后台扫描并导入电子书...」。
  - `rust-core/crates/vplib-desktop/src/importer/mod.rs` 测试：
    - 新增 `folder_scan_emits_live_scan_progress_before_import_started` 验证扫描心跳存在、初始为 `(0, 0)`、最终计数正确（含非电子书过滤）、单调递增且最终心跳先于 `Started { total }`。
    - 既有测试的穷尽 `match ImportEvent` 补充 `ScanProgress` 分支。
- **边界处理**：
  - 未修改数据库表结构、同步日志、进度算法或任何用户文件读写逻辑；仅新增只读扫描阶段事件。
  - 直接选择文件（非文件夹）导入不会产生 `ScanProgress`，行为与原有一致。
  - 扫描期发出的心跳先于 `Started`，`main.rs` 仅在 `Started` 时清空上一批次待刷新缓存，不会误清或丢失已导入书籍。
  - 单文件解析/入库失败、重复跳过、符号链接与不可读目录处理逻辑保持不变。

## 本机验证
- **自动化测试**：
  - `cargo test -p vplib-desktop-lib --offline importer::tests::folder_scan_emits_live_scan_progress_before_import_started` 通过（1 passed）。
  - `cargo test -p vplib-desktop-lib --offline importer::tests` 通过（15 passed, 0 failed, 1 ignored）。
- **构建与部署**：未执行完整打包；测试构建已成功编译 `vplib-desktop-lib` 测试二进制。
- **手动验证场景**：
  1. 未在真实桌面 GUI 中人工点击验证；建议构建 `ConiLibrary.exe` 后选择含多层子目录的文件夹，确认状态栏实时刷新「已检查 N 个文件夹 · 发现 M 项可导入」。
  2. 回归场景：直接多选文件导入应跳过扫描提示直接显示「正在后台导入电子书，共 N 项...」。
  3. 回归场景：混合目录中的非支持格式（如 `.md`）不增加候选计数，最终导入成功/重复/不支持/失败统计不变。
