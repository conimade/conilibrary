# 问题记录：Windows 桌面端批量导入约 900 本 EPUB 时窗口伪卡死且单本耗时过高

## 现象
- **环境**：Windows 桌面端 `ConiLibrary.exe`（winit + egui + wgpu + rusqlite），本地书库约 963 本 EPUB。
- **操作步骤**：使用“导入文件夹”批量导入约 900 本 EPUB。
- **预期结果**：导入期间窗口保持响应，右下角“馆藏 N 本”和 21 类计数持续增长；整批耗时在可接受范围内。
- **实际结果**：导入期间约 5 分钟才处理 963 本（约 3 本/秒），任务管理器显示窗口 `Responding=False` / `IsHungAppWindow=True`；分类面板计数直到 `ImportEvent::Finished` 才从 0 跳变。

## 根因
- **核心原因 1：导入阶段做了与分类无关的完整 EPUB 重解析**。`importer::parse_epub_metadata` 对每本 EPUB 调用 `vplib_reader::load_epub_reader`，执行完整章节解压、CSS/@import 展开、全部图片尺寸解析、逐章 HTML 清洗与语义树构建；随后又用 `read_epub_opf_metadata` 二次打开 ZIP 读取 OPF。正文分类兜底并不需要这整套渲染级解析结果，导致单本耗时被放大到约 0.3s。
- **核心原因 2：UI 线程逐本重建分类书架，事件可堆积成 O(N²) 工作量**。`DesktopApp::drain_import_events` 对每个 `BookImported` 立即调用 `WorkspaceController::apply_imported_book`，每次重新执行 `choose_shelf_config`（遍历 21 类并排序全部书籍）并重建受影响书架。后台事件快于 UI 刷新或事件批量到达时，一次 `user_event` 可能连续处理数百本，窗口长时间不处理 Windows 消息，表现为未响应。
- **代码定位**：
  - `rust-core/crates/vplib-desktop/src/importer/mod.rs`：`parse_epub_metadata`、`read_epub_opf_metadata`、`import_candidate`
  - `rust-core/crates/vplib-desktop/src/main.rs`：`DesktopApp::drain_import_events`
  - `rust-core/crates/vplib-desktop/src/ui/mod.rs`：`WorkspaceController::apply_imported_book`
  - `rust-core/crates/vplib-reader/src/epub_loader.rs`：新增轻量元数据入口
- **诊断佐证**：隔离临时库 30 本最小 EPUB 阶段计时基线（debug 构建）：平均 7.84ms/本，其中 `meta=2.08ms`、`classify=0.61ms`、`store=3.42ms`、`db=1.48ms`、`hash=0.24ms`。真实 EPUB 含大量章节/图片/CSS 时 `load_epub_reader` 占比进一步放大。

## 修复
- **修改方案**：
  1. 在 `vplib-reader::epub_loader` 新增 `load_epub_metadata_reader` / `EpubMetadata` 轻量入口：仅读取 `container.xml`、OPF 元数据、NCX/nav 目录和达到 1000 字样本所需的少量前导章节；通过 ZIP 中央目录未压缩大小估算页数，不加载图片/CSS，不执行逐章清洗，不改动原有 `load_epub_reader` 阅读解析结果。
  2. `importer::parse_epub_metadata` 改用轻量入口；仅当规则/混合分类仍无法解析且轻量样本不足（<200 字且无描述）时才回退完整 `parse_epub_metadata_full`。
  3. `WorkspaceController` 新增 `apply_imported_books(&[ImportedBook])`：先批量写入内存目录，再按受影响分类一次性重建书架。
  4. `DesktopApp::drain_import_events` 将 `BookImported` 先缓冲到 `pending_imported_books`，按 300ms 节流合并刷新；`Finished` 时先 flush 未消费书籍，再执行原有全量 `reload_after_import` 与后续缓存预热，确保最终一致。
- **代码变更**：
  - `rust-core/crates/vplib-reader/src/epub_loader.rs`：新增 `EpubMetadata`、`load_epub_metadata_reader`、纯文本样本提取与 ISBN/描述清理辅助函数。
  - `rust-core/crates/vplib-reader/src/lib.rs`：导出新入口。
  - `rust-core/crates/vplib-desktop/src/importer/mod.rs`：EPUB 元数据读取切到轻量入口，保留完整解析兜底。
  - `rust-core/crates/vplib-desktop/src/ui/mod.rs`：新增批量流式应用方法。
  - `rust-core/crates/vplib-desktop/src/main.rs`：节流合并刷新导入目录。
- **边界处理**：不修改数据库 Schema、分类规则、ZIP 元数据契约、原子写入流程；`store_book_copy` 仍为 `.tmp -> fsync -> rename`，`upsert_book` 仍为事务 + `sync_log`。若轻量解析失败会按原有失败项路径报告，不会删除用户数据；`Finished` 仍以数据库全量 reload 为准。

## 本机验证
- **自动化测试**：
  - `cargo test -p vplib-desktop progress_events_stream_books_into_live_catalog_and_category_stats_before_finish` 通过。
  - `cargo test -p vplib-desktop incremental_catalog_reload_streams_new_books_and_category_counts` 通过。
  - 隔离临时库 900 本合成 EPUB 压测（`benchmark_large_epub_batch_and_phase_timing --ignored --nocapture`）：`metadata` 阶段由 2.08ms/本降至约 0.96ms/本；900 本全部入库 900、失败 0、耗时 6.19s（145.41 本/秒），最终 900 本 `category_id` 全部落在 `1..=21`，`PRAGMA integrity_check=ok`，`sync_log` 900 条。
  - 说明：合成样本主要用于阶段归因与吞吐回归；真实 963 本现场问题主要来自完整 EPUB 解析与 UI 逐本重建，已分别解耦与节流。
- **构建与部署**：`cd rust-core && cargo check --workspace && cargo test --workspace`（完整回归由最终验证记录补充）。
- **手动验证场景**：
  1. 隔离测试库批量导入 50 本：工作线程与 UI 轮询模拟最大帧间隔 <250ms，全部 50 本流式事件到达。
  2. 隔离测试库 900 本：导入期间 catalog/21 类计数增量可见，最终全量 reload 后数量一致。
  3. 既有导入去重、Tombsone/软删除、同步日志、读缓存预热测试保持通过。
