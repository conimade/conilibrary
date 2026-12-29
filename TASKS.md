# 阶段 N：形式化验证与高可靠核心加固（Verus + Quint + 边界模糊测试）

> 执行说明：本阶段引入 Verus（Rust 核心不变量与状态机证明）、Quint（跨端状态机与局域网同步协议模型检测）与 Proptest / 边界契约测试（FFI / SQLite / 渲染缓冲边界）。所有证明代码均需隔离在 `#[cfg(verus_keep_ghost)]` 或独立 `verification/` 目录中，严禁破坏现有 `cargo build` 与 `build.cmd` 正常编译链路。

## Phase N.1：验证环境与工程隔离基建

- [ ] **T-FV-01：配置 Verus 与 Quint 独立验证工具链及 CI 隔离开关**
  - **目标文件**：`rust-core/Cargo.toml`、`verification/quint/`、`scripts/verify.cmd`、`.gitignore`
  - **实现细节**：
    1. 在 `rust-core/Cargo.toml` 中声明 `verus_keep_ghost` cfg 标记（消除 `unexpected_cfgs` 警告），确保标准 `cargo check` / `build.cmd` 零外部依赖直接通过。
    2. 创建 `verification/quint/` 目录存放 `.qnt` 模型文件，在 `.gitignore` 中忽略 Verus/Quint 临时缓存产物（`*.z3`、`.quint/`）。
    3. 编写 `scripts/verify.cmd` 一键验证脚本（支持独立运行 `verus` 校验与 `quint verify` 模型检测，未安装时输出清晰安装指引而非阻断主构建）。
  - **验收标准**：`build.cmd 4 -CheckOnly` 与 `cargo check --workspace` 正常通过且无 cfg 告警；`scripts/verify.cmd` 可独立探测并运行验证器。

## Phase N.2：Rust 侧全量 Verus 核心模块形式化证明

- [ ] **T-FV-02：vplib-scene 空间状态机（L1 俯视 ↔ L2 书架 ↔ L3 阅读）Verus 转移合法性证明**
  - **目标文件**：`rust-core/crates/vplib-scene/src/state.rs`
  - **实现细节**：
    1. 抽取纯状态转移函数（剥离 wgpu 矩阵浮点渲染细节），使用 Verus `spec fn` 定义状态空间不变量（如：严禁从 `L1_Overview` 直接跳入 `L3_Reading` 而不经过合法书本选中态、`active_book_id` 在 L3 模式下必为 `Some`）。
    2. 使用 `requires` / `ensures` 证明所有 UI 交互事件（点击书架、选书、返回、ESC 退出）均保持状态不变量恒成立且无死锁状态。
  - **验收标准**：`verus` 对 `vplib-scene/src/state.rs` 验证 0 错误；现有单元与集成测试全绿。

- [ ] **T-FV-03：vplib-reader 中文避头尾与单/双页分页器 Verus 边界与无遗漏证明**
  - **目标文件**：`rust-core/crates/vplib-reader/src/paginator.rs`
  - **实现细节**：
    1. 将分页切片索引计算（`start_offset..end_offset`）抽象为纯整数区间逻辑，用 Verus 证明单调性（`start <= end <= total_chars`）、页面覆盖完备性（相邻页首尾严格衔接、零丢字、零重叠）及双页对开模式下左右页索引合法性。
    2. 证明避头尾标点回退（如行首禁止出现 `，。！？》」`）在极端窄屏（单行仅 1~2 字符）下不会导致 `end_offset == start_offset` 死循环，确保分页循环严格终止（`decreases total_chars - cursor`）。
  - **验收标准**：`verus` 证明分页算法终止性与区间完备性通过；单/双页切换回归测试通过。

- [ ] **T-FV-04：vplib-reader 划词选区与阅读进度锚点（CFI / 字符偏移）Verus 规范化证明**
  - **目标文件**：`rust-core/crates/vplib-reader/src/selection.rs`
  - **实现细节**：
    1. 用 Verus `ensures` 证明长按/拖拽划词选区规范化函数始终满足 `0 <= anchor <= focus <= chapter_len`，反向拖拽时自动归一化且不发生无符号整数下溢（`usize underflow`）。
    2. 证明阅读进度百分比与字符偏移双向映射的单调保序性（章节内容不变时重排窗口大小，进度单调不倒退）。
  - **验收标准**：`verus` 验证选区与进度映射无溢出、无越界通过。

- [ ] **T-FV-05：vplib-renderer 动态字形图集（Atlas）矩形装箱与 GPU 实例缓冲越界证明**
  - **目标文件**：`rust-core/crates/vplib-renderer/src/atlas.rs`、`rust-core/crates/vplib-renderer/src/instance.rs`
  - **实现细节**：
    1. 对 `fontdue` / `glyphon` 书脊与正文图集分配器（Shelf / Skyline 装箱）编写 Verus 证明：新分配的字形 UV 矩形 `(x, y, w, h)` 严格落在图集边界 `(0..atlas_w, 0..atlas_h)` 内，且与已分配字形矩形两两不相交。
    2. 证明 GPU Instance 写入切片的容量边界（`active_instances <= max_instance_capacity`），彻底杜绝写入 `wgpu::Buffer` 时的越界 panic。
  - **验收标准**：`verus` 验证图集分配无重叠、不越界，实例计数不超上限通过。

- [ ] **T-FV-06：vplib-sync BLAKE3 分块校验、断点续传位图与 CRDT/LWW 冲突合并 Verus 证明**
  - **目标文件**：`rust-core/crates/vplib-sync/src/chunker.rs`、`rust-core/crates/vplib-sync/src/merge.rs`
  - **实现细节**：
    1. 用 Verus 证明文件分块偏移计算（`chunk_idx * CHUNK_SIZE`）无整数溢出，末块长度精确覆盖剩余字节且总和等于原文件大小。
    2. 对阅读进度、书签、划线笔记的多端合并函数（结合软删除 Tombstone 机制）使用 Verus 证明交换律（Commutativity）、结合律（Associativity）与幂等性（Idempotency），确保 Android 与 Windows 乱序同步后状态严格收敛，且已删除笔记不会“幽灵复活”。
  - **验收标准**：`verus` 验证合并函数满足 CRDT 收敛三定律且分块算术无溢出。

- [ ] **T-FV-07：vplib-desktop 书库索引原子落盘与路径沙盒安全 Verus 证明**
  - **目标文件**：`rust-core/crates/vplib-desktop/src/storage.rs`
  - **实现细节**：
    1. 对本地书库根目录路径拼接逻辑编写 Verus 规范证明：任何外部传入的书籍 ID 或相对路径（含 `..` 或绝对路径注入）经规范化后均严格位于 `library_root` 子树内（防路径穿越删除用户数据）。
    2. 证明临时文件写入（`.tmp -> fsync -> 原子 rename`）状态机在任何中间步骤失败时均不会破坏现有主数据库文件。
  - **验收标准**：`verus` 验证路径安全不变量与原子替换状态机通过。

## Phase N.3：跨端 / Kotlin 侧 Quint 状态机模型检测

- [ ] **T-FV-08：编写 vplib-sync 双端 QUIC 断点续传与重连协议 Quint 模型**
  - **目标文件**：`verification/quint/sync_protocol.qnt`
  - **实现细节**：
    1. 在 Quint 中建模 Android 端与 Windows 端通过 `mdns-sd` 发现并建立 `quinn` QUIC 连接的完整生命周期（发现、握手、分块传输、网络中断、重连、幂等合并）。
    2. 定义关键安全不变量（`Inv_NoDataLoss`：任何时候本地已落盘书籍与笔记集合单调递增或受 Tombstone 保护；`Inv_EventualConsistency`：网络恢复并完成重传后两端状态集合完全相等）。
  - **验收标准**：`quint verify verification/quint/sync_protocol.qnt --invariant=Inv_NoDataLoss,Inv_EventualConsistency` 模型检测无反例。

- [ ] **T-FV-09：编写 Android 宿主端（Kotlin + Compose + UniFFI）生命周期与异步阅读状态 Quint 模型**
  - **目标文件**：`verification/quint/android_lifecycle.qnt`
  - **实现细节**：
    1. 建模 Android Activity/Surface 销毁重建（旋转屏幕、切后台、低内存回收）、`PdfRenderer` 纹理桥接释放、以及 `vplib-reader` 后台分页协程并发抢占的状态机。
    2. 检测并发竞态不变量（`Inv_NoUseAfterFreeSurface`：Surface 销毁后不再向 Rust FFI 提交渲染帧；`Inv_NoStalePageCommit`：切书或改字号后的旧分页任务结果严禁覆盖新状态）。
  - **验收标准**：`quint verify verification/quint/android_lifecycle.qnt` 在所有并发交错调度下不变量全部成立。

- [ ] **T-FV-10：依据 Quint 模型重构 Android Kotlin 端状态机与单向数据流（Reducer）**
  - **目标文件**：`app/src/main/java/com/conimade/conilibrary/ui/state/`（按实际包名路径定位）
  - **实现细节**：
    1. 将 Android Compose UI 层的零散 `MutableState` 迁移/收拢为与 `android_lifecycle.qnt` 严格一一对应的纯函数 `reduce(state, event)` 状态机。
    2. 在 `PdfRenderer` 桥接与 UniFFI 调用前增加显式生命周期门控，确保退出阅读页或 Surface 销毁时取消未决异步任务。
  - **验收标准**：Android 工程 `./gradlew testDebugUnitTest` 与 `build.cmd 3` 编译通过，状态转移与 Quint 模型一致。

## Phase N.4：跨语言边界契约（FFI / SQLite / Parser）与模糊测试

- [ ] **T-FV-11：vplib-ffi（UniFFI / JNI）边界防御性契约与异常隔离加固**
  - **目标文件**：`rust-core/crates/vplib-ffi/src/lib.rs`
  - **实现细节**：
    1. 审查所有暴露给 Kotlin 的 UniFFI / JNI 入口，确保所有 Rust 内部操作均包裹在 `std::panic::catch_unwind` 或显式 `Result<T, VplibError>` 中，严禁任何 `unwrap()` 跨 FFI 边界引发进程崩溃（SIGABRT）。
    2. 对传入的字节切片、页码、坐标参数添加前置契约断言（对齐 Verus 证明的前置条件 `requires`），非法输入直接返回结构化错误码。
  - **验收标准**：`vplib-ffi` 中零裸露 `unwrap()` 跨边界调用；恶意边界入参单元测试全部安全返回 `Err`。

- [ ] **T-FV-12：vplib-reader EPUB/TXT/CSS 畸形输入模糊测试（Proptest）**
  - **目标文件**：`rust-core/crates/vplib-reader/tests/fuzz_parser.rs`
  - **实现细节**：
    1. 使用 `proptest` 生成随机字节流、嵌套超深 HTML 标签、非法 UTF-8 序列、极端 CSS 规则与零字节/超大章节 EPUB 结构，压测 `zip` + `roxmltree` + `html5ever` + `lightningcss` 清洗管线与 `cosmic-text` 分页器。
    2. 验证在任意畸形输入下，阅读内核绝不发生 panic、无限循环或内存溢出（OOM）。
  - **验收标准**：`cargo test -p vplib-reader --test fuzz_parser` 连续运行 1000+ 随机用例零崩溃通过。

- [ ] **T-FV-13：vplib-sync 乱序数据包与断网重连属性测试（Proptest）**
  - **目标文件**：`rust-core/crates/vplib-sync/tests/prop_sync.rs`
  - **实现细节**：
    1. 将 `sync_protocol.qnt` 中的不变量翻译为 Rust `proptest` 状态机模型测试（Stateful Property Testing），模拟随机丢包、重复分块、乱序到达与双端同时修改同一本书进度/划线。
    2. 断言最终双端状态与理论模型参考实现 100% 一致。
  - **验收标准**：`cargo test -p vplib-sync --test prop_sync` 全绿通过。

- [ ] **T-FV-14：Android Room 与 Windows rusqlite 数据库迁移（Migration）非破坏性契约测试**
  - **目标文件**：`rust-core/crates/vplib-desktop/tests/db_migration.rs`、`app/src/androidTest/`（或 JVM 单元测试）
  - **实现细节**：
    1. 构建包含历史版本 Schema 与模拟用户真实书籍、书签、笔记数据的快照夹具，测试升级到最新 Schema 的完整迁移流程。
    2. 断言迁移前后记录总数、书籍元数据、划线偏移量及软删除标记零丢失、零篡改。
  - **验收标准**：双端数据库迁移回归测试全部通过，严格遵守用户数据保护规范。

## Phase N.5：文档沉淀与持续验证门禁

- [ ] **T-FV-15：编写形式化验证架构规范文档 docs/FORMAL_VERIFICATION.md 并更新 AGENTS.md**
  - **目标文件**：`docs/FORMAL_VERIFICATION.md`、`AGENTS.md`
  - **实现细节**：
    1. 在 `docs/FORMAL_VERIFICATION.md` 中记录各 Crate 的 Verus 不变量清单、Quint 模型位置与运行命令。
    2. 在 `AGENTS.md` 中补充 AI Agent 规范：后续修改 `vplib-scene`、`vplib-reader`、`vplib-sync` 核心状态机或合并逻辑时，必须同步更新对应的 Verus 规约与 Quint 模型。
  - **验收标准**：文档清晰完整，`AGENTS.md` 规范条目格式与现有宪章一致。

- [ ] **T-FV-16：全量回归验证（Verus + Quint + Rust 测试 + 双端构建冒烟）**
  - **目标文件**：全仓库验证闭环
  - **实现细节**：
    1. 运行 `scripts/verify.cmd` 执行全量 Verus 证明与 Quint 模型检测。
    2. 运行 `cargo test --workspace` 与 `build.cmd 4 -CheckOnly` / `build.cmd 3`，确保常规构建与测试不受任何影响。
  - **验收标准**：Verus 证明全绿、Quint 0 反例、`cargo test` 全绿、双端编译无误。