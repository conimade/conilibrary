# 已完成任务归档：阶段 N 形式化验证与高可靠核心加固（T-FV-01 ~ T-FV-16）

> 归档日期：2026-12-29。任务定义保持原样，便于追溯历史。新任务请写入 `TASKS.md`。

## Phase N.1：验证环境与工程隔离基建

- [x] **T-FV-01：配置 Verus 与 Quint 独立验证工具链及 CI 隔离开关**
  - 目标文件：`rust-core/Cargo.toml`、`verification/quint/`、`scripts/verify.cmd`、`.gitignore`
  - 完成内容：
    1. `rust-core/Cargo.toml` 新增 `[workspace.lints.rust] unexpected_cfgs = { level = "warn", check-cfg = ['cfg(verus_keep_ghost)'] }`，`cargo check --workspace` 无 cfg 告警。
    2. 创建 `verification/quint/` 与 `verification/verus/` 目录；`.gitignore` 忽略 `*.z3`、`.quint/`、`verification/.cache/`。
    3. 新增 `scripts/verify.cmd`（支持 `verus` / `quint` / 全部）与 `scripts/verify_quint_one.cmd`，自动探测 Verus/Quint，未安装时输出安装指引且不阻断主构建；默认运行 `quint run` 有界模型检查，设置 `QUINT_FULL_VERIFY=1` 切换 `quint verify`。

## Phase N.2：Rust 侧全量 Verus 核心模块形式化证明

> 生产代码中对应的实现文件名为 `transition.rs`（非 `state.rs`）、`instancing.rs`（非 `instance.rs`）、`file_transfer.rs` / `merge_engine.rs`（非 `chunker.rs` / `merge.rs`），且桌面端书库路径逻辑位于 `importer/mod.rs`。证明代码按任务要求隔离在独立 `verification/verus/` 目录，使用与生产逻辑同构的纯整数/序列模型，文件头标注对应源码位置。

- [x] **T-FV-02：vplib-scene 空间状态机（L1 俯视 ↔ L2 书架 ↔ L3 阅读）Verus 转移合法性证明**
  - 文件：`verification/verus/scene_state.rs`（对应 `vplib-scene/src/transition.rs`）
  - 内容：`model_ok` 状态不变量、事件合法性 `is_legal`、`next` 转移函数；证明初始态合法、所有合法转移保持不变量、`ReadingL3` 必有 book/shelf（禁止 `OverviewL1` 直接跳到 `ReadingL3`）、所有合法状态均有逃生路径（无死锁）。
  - 验证：`verus verification/verus/scene_state.rs` → 15 verified, 0 errors。

- [x] **T-FV-03：vplib-reader 中文避头尾与单/双页分页器 Verus 边界与无遗漏证明**
  - 文件：`verification/verus/paginator.rs`（对应 `cjk_rules.rs::adjust_break_index`、`layout.rs` 分页循环）
  - 内容：`clamp_break_index_spec` / `clamp_break_index` 证明避头尾回退后 `line_start < break <= len`（窄屏不会零长度死循环）；`step` 严格递增且不超过 `total`；`pages_remaining` 以 `total - cursor` 为递减测度证明终止；相邻页首尾相接、无重叠、全覆盖。
  - 验证：`verus verification/verus/paginator.rs` → 6 verified, 0 errors。

- [x] **T-FV-04：vplib-reader 划词选区与阅读进度锚点（CFI / 字符偏移）Verus 规范化证明**
  - 文件：`verification/verus/selection.rs`（对应 `selection.rs::SelectionRange`）
  - 内容：`normalize_range` 证明 `0 <= start <= end` 且不越界、反向拖拽自动归一化无下溢；`range_len` 饱和减法；`progress_percent` 限制在 `0..=100` 且端点正确；`lemma_larger_window_not_later` 证明窗口变大页码不后退；重排保留锚点偏移。
  - 验证：`verus verification/verus/selection.rs` → 10 verified, 0 errors。

- [x] **T-FV-05：vplib-renderer 动态字形图集（Atlas）矩形装箱与 GPU 实例缓冲越界证明**
  - 文件：`verification/verus/renderer_atlas.rs`、`verification/verus/instancing.rs`（对应 `atlas.rs::allocate_rect`、`instancing.rs::next_instance_capacity`）
  - 内容：`alloc_from_segment` / `alloc_new_row` 证明新矩形严格位于 `0..size` 内；`lemma_new_row_disjoint` / `lemma_same_row_disjoint` 证明与旧行/同行前序矩形无重叠；`ensure_capacity` 证明容量始终覆盖 `needed` 且 ≥ 1；`lemma_upload_in_bounds` / `lemma_visible_subset_bound` 证明上传实例数不超缓冲上限。
  - 验证：Verus 均通过（7 verified）。

- [x] **T-FV-06：vplib-sync BLAKE3 分块校验、断点续传位图与 CRDT/LWW 冲突合并 Verus 证明**
  - 文件：`verification/verus/sync_protocol_props.rs`（对应 `file_transfer.rs`、`merge_engine.rs`）
  - 内容：`chunk_offset` / `chunk_len` / `chunk_count` 证明 `index * CHUNK_SIZE` 无溢出、末块精确覆盖剩余字节、分块连续无重叠且计数 ≥ 1；`loses` 字典序比较证明严格全序；`pick` 合并满足交换律、结合律、幂等律；`lemma_tombstone_not_resurrected` 证明 Tombstone 不复活。
  - 验证：`verus verification/verus/sync_protocol_props.rs` → 18 verified, 0 errors。

- [x] **T-FV-07：vplib-desktop 书库索引原子落盘与路径沙盒安全 Verus 证明**
  - 文件：`verification/verus/desktop_storage.rs`（对应 `importer/mod.rs` 路径拼接、`vplib-sync/src/atomic_fs.rs`）
  - 内容：`normalize` 递归去除 `..` / 根分量并证明结果全部为普通文件名分量（不会越出 `library_root`）；`sanitize_component_name` 只保留 `[A-Za-z0-9_-]` 且输出长度有界；磁盘状态机证明失败保留目标内容不变、成功原子替换、目标永不出现半成品。
  - 验证：`verus verification/verus/desktop_storage.rs` → 19 verified, 0 errors。

## Phase N.3：跨端 / Kotlin 侧 Quint 状态机模型检测

- [x] **T-FV-08：编写 vplib-sync 双端 QUIC 断点续传与重连协议 Quint 模型**
  - 文件：`verification/quint/sync_protocol.qnt`
  - 内容：建模双端本地新建/软删除、断网、重连、幂等合并轮次；定义 `Inv_NoDataLoss`（everSeen 必存在于存活或 Tombstone 集合且存活与 Tombstone 不相交）与 `Inv_EventualConsistency`（`synced` 时双端存活集合与 Tombstone 集合完全相等）。
  - 验证：`quint run` 2000 traces × max-steps 60 无违反；`scripts/verify.cmd quint` 通过。

- [x] **T-FV-09：编写 Android 宿主端（Kotlin + Compose + UniFFI）生命周期与异步阅读状态 Quint 模型**
  - 文件：`verification/quint/android_lifecycle.qnt`
  - 内容：建模 Surface 销毁/重建、渲染帧按代次提交或拒绝、字体切换递增分页代次、过期分页结果拒绝；定义 `Inv_NoUseAfterFreeSurface`、`Inv_NoStalePageCommit`。
  - 验证：`quint run` 2000 traces × max-steps 60 无违反；`scripts/verify.cmd quint` 通过。

- [x] **T-FV-10：依据 Quint 模型重构 Android Kotlin 端状态机与单向数据流（Reducer）**
  - 文件：`app/src/main/java/com/vplib/ui/state/ReaderLifecycleState.kt`、`app/src/main/java/com/vplib/ui/library3d/LibraryViewModel.kt`、`app/src/test/java/com/vplib/ui/state/ReaderLifecycleStateTest.kt`
  - 内容：新增纯函数 `reduce(state, event)` 与 `ReaderLifecycleState`，与 Quint 模型事件一一对应；`LibraryViewModel` 的分页代次门控（打开书籍、排版变更、提交结果）迁移到 reducer 的 `TypographyChanged` / `acceptsPage` / `PageCommitted`；单元测试穷举 3 步事件交错验证两个不变量。
  - 验证：`./gradlew testDebugUnitTest --tests ReaderLifecycleStateTest --tests LibraryViewModelTest` 通过。

## Phase N.4：跨语言边界契约（FFI / SQLite / Parser）与模糊测试

- [x] **T-FV-11：vplib-ffi（UniFFI / JNI）边界防御性契约与异常隔离加固**
  - 文件：`rust-core/crates/vplib-ffi/src/reader_bridge.rs`、`rust-core/crates/vplib-ffi/src/android_jni.rs`
  - 内容：`run_reader_book` 入口校验空路径、非有限/非正/超大排版参数并返回结构化错误；`load_book` 包裹 `catch_unwind` 隔离 panic；`android_jni` 日志标签改为静态字节串消除 `expect`；新增恶意边界入参单元测试。
  - 验证：`cargo test -p vplib-ffi` 20 passed。

- [x] **T-FV-12：vplib-reader EPUB/TXT/CSS 畸形输入模糊测试（Proptest）**
  - 文件：`rust-core/crates/vplib-reader/tests/fuzz_parser.rs`、`vplib-reader/Cargo.toml` 增加 `proptest` dev 依赖
  - 内容：随机字节流送入 EPUB/TXT 加载器、随机文本经 sanitizer + 分页器、深层嵌套/未闭合 HTML、对抗 CSS、随机结构块分页；每组 1024 用例；另含零字节/非法 UTF-8/1 字符窄屏专项测试。
  - 验证：`cargo test -p vplib-reader --test fuzz_parser` 7 passed。

- [x] **T-FV-13：vplib-sync 乱序数据包与断网重连属性测试（Proptest）**
  - 文件：`rust-core/crates/vplib-sync/tests/prop_sync.rs`、`vplib-sync/Cargo.toml` 增加 `proptest` dev 依赖
  - 内容：随机双端笔记集（含同 UUID 新旧版本与 Tombstone）验证合并结果 UUID 并集、逐项 equals 生产 tie-break 参考实现、A/B 与 B/A 交换一致、幂等再合并不变、Tombstone 不复活；分块算术连续性/覆盖测试。
  - 验证：`cargo test -p vplib-sync --test prop_sync` 2 passed。

- [x] **T-FV-14：Android Room 与 Windows rusqlite 数据库迁移（Migration）非破坏性契约测试**
  - 文件：`rust-core/crates/vplib-desktop/src/db/mod.rs`（新增 `migration_contract_preserves_books_notes_offsets_and_tombstones`）、`app/src/test/java/com/vplib/data/db/MigrationsTest.kt`（新增 `exportedSchemaKeepsCrossDeviceContractColumns`）
  - 内容：构造 user_version=0 的旧库含 books / notes（存活 + 软删除 Tombstone 与字符偏移）/ bookmarks，升级到 `CURRENT_VERSION` 后断言行数、元数据、偏移与软删除标记零丢失，重开幂等；Android 侧断言导出 schema 保留跨端同构列名。
  - 验证：`cargo test -p vplib-desktop migration_contract_preserves` passed；`./gradlew testDebugUnitTest --tests MigrationsTest` passed。

## Phase N.5：文档沉淀与持续验证门禁

- [x] **T-FV-15：编写形式化验证架构规范文档 docs/FORMAL_VERIFICATION.md 并更新 AGENTS.md**
  - 文件：`docs/FORMAL_VERIFICATION.md`、`AGENTS.md`（新增第 6 节「形式化验证同步规范」）
  - 内容：记录工具链与运行命令、各 Crate 的 Verus 不变量清单与对应生产源码、Quint 模型位置与命令、Proptest/契约测试清单、CI 隔离规则；AGENTS.md 补充后续修改核心状态机/合并/存储逻辑时必须同步更新 Verus 与 Quint 模型的义务。

- [x] **T-FV-16：全量回归验证（Verus + Quint + Rust 测试 + 双端构建冒烟）**
  - 执行：`scripts/verify.cmd`（Verus 全部文件 + Quint 两个模型）、`cargo check --workspace`、`cargo test --workspace`、`./gradlew testDebugUnitTest`（覆盖新增与既有相关测试）。见最终交接记录。
