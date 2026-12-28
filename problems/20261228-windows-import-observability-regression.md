# 问题记录：Windows 批量导入缺少阶段诊断日志与大批量 UI/分类回归测试

## 现象
- 批量导入约 900 本 EPUB 卡顿/伪卡死期间，仅能看到最终 `ImportReport`，无法从日志判断卡在第几本、具体是哪个文件以及停在哈希、元数据、分类、落盘还是数据库阶段。
- 既有测试覆盖了导入结果与单本/小批量流式事件，但缺少“大批量导入过程中持续刷新 catalog 与 21 类计数、不丢书、最终 DB 完整”的回归测试。

## 根因
- 导入主循环没有结构化的进度/阶段耗时输出，排查只能靠外部计时或复现。
- 流式 UI 更新与批量合并刷新缺少跨层（导入 worker → catalog → 书架重建 → 数据库）回归覆盖。

## 修复
- **结构化诊断输出**：`run_import_batch` 启动/结束输出汇总日志；每 25 本、最后 1 本以及单本耗时 ≥1s 时向 stderr 输出一行结构化进度，包含 `processed/total/imported/skipped/failed`、累计耗时、当前文件与 `hash/meta/classify/store/db` 各阶段耗时（毫秒）。日志仅走 stderr，不写入用户书库目录。
- **回归测试**：
  - `large_batch_progress_chain_keeps_every_book_and_valid_category`：120 个隔离临时 TXT 通过真实 `ImportService` 导入，事件循环中批量合并 `BookImported` 到 `WorkspaceController`，验证 21 类计数逐步增长、120 本全部导入、全部 `category_id ∈ 1..=21`、`sync_log` 完整且 `PRAGMA integrity_check = ok`。
  - `apply_imported_books_batches_catalog_and_all_21_category_stats`：210 本书覆盖 21 类，验证批量流式应用后 catalog 数量、分类统计和每个分类书架布局均正确重建。
  - `lightweight_metadata_reader_matches_full_parse_core_fields`：验证轻量元数据入口与完整解析在标题/作者/语言/目录/章节数/正文样本上的核心字段一致性。
  - 保留并运行 `progress_events_stream_books_into_live_catalog_and_category_stats_before_finish`，确认导入未结束前实时计数已更新。

## 本机验证
- `cd rust-core && cargo check --workspace`：通过。
- `cd rust-core && cargo test --workspace`（`CARGO_BUILD_JOBS=1`）：全部通过，desktop 122 passed / 1 ignored，ffi 19，reader 136 + 7，scene 7，renderer 56，其他 crate 全部通过，无失败。
