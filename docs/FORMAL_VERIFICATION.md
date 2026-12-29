# ConiLibrary 形式化验证规范（Formal Verification）

本文件记录阶段 N（T-FV-01 ~ T-FV-16）引入的 Verus 证明、Quint 模型与
Proptest 边界测试。形式化代码全部隔离在 `verification/` 与 `tests/` 目录中，
不会影响常规 `cargo check` / `build.cmd` 编译链路。

## 1. 工具链与运行方式

| 工具 | 用途 | 安装 |
| --- | --- | --- |
| [Verus](https://github.com/verus-lang/verus/releases) | Rust 核心纯逻辑不变量证明 | 下载 release，把含 `verus.exe` 的目录加入 `PATH`（或设置 `VERUS_BIN`） |
| [Quint](https://quint-lang.org) | 跨端状态机与同步协议模型检测 | 安装 Node.js 18+ 后 `npm install -g @informalsystems/quint` |
| Proptest | 解析器 / 同步合并模糊测试 | 已在 Cargo dev-dependencies 中声明 |

一键执行：

```bat
scripts\verify.cmd            :: Verus + Quint 全部检查
scripts\verify.cmd verus      :: 仅运行 Verus 证明
scripts\verify.cmd quint      :: 仅运行 Quint 模型检查
```

默认 `scripts\verify.cmd quint` 运行 `quint run` 有界状态空间检查（快速、
无需 Apalache）。需要 Apalache 符号验证时设置环境变量：

```bat
set QUINT_FULL_VERIFY=1
scripts\verify.cmd quint
```

常规 Rust 验证门禁不变：

```bat
cd rust-core && cargo check --workspace && cargo test --workspace
```

## 2. Verus 证明文件（`verification/verus/`）

所有证明文件独立于 crates，使用与生产代码同构的纯整数/序列模型，并在文件头
标注对应的生产源码位置。

| 任务 | 文件 | 对应生产代码 | 证明的不变量 |
| --- | --- | --- | --- |
| T-FV-02 | `scene_state.rs` | `vplib-scene/src/transition.rs` (`SceneTransition`) | 状态转移合法性；`ReadingL3` 必有 book/shelf；禁止 `OverviewL1` 直接跳到 `ReadingL3`；无死锁状态 |
| T-FV-03 | `paginator.rs` | `vplib-reader/src/cjk_rules.rs::adjust_break_index`、`layout.rs` 分页循环 | 避头尾回退后 `line_start < break <= len`；分页步长严格递增；`decreases total - cursor` 终止性；页区间无重叠、全覆盖 |
| T-FV-04 | `selection.rs` | `vplib-reader/src/selection.rs::SelectionRange` | 选区规范化 `start <= end` 无下溢；`end <= chapter_len`；饱和长度；进度百分比 `0..=100` 单调 |
| T-FV-05 | `renderer_atlas.rs`、`instancing.rs` | `vplib-renderer/src/atlas.rs::allocate_rect`、`instancing.rs::next_instance_capacity` | 图集分配矩形在 `0..size` 内且与旧行/同行前序矩形不相交；GPU 实例缓冲容量覆盖可见实例数 |
| T-FV-06 | `sync_protocol_props.rs` | `vplib-sync/src/file_transfer.rs`、`merge_engine.rs` | 分块偏移乘法无溢出；末块精确覆盖剩余字节；LWW 合并满足交换律/结合律/幂等律；Tombstone 在时间戳不早于存活记录时不会复活 |
| T-FV-07 | `desktop_storage.rs` | `vplib-desktop/src/importer/mod.rs`、`vplib-sync/src/atomic_fs.rs` | 路径规范化结果全部为普通文件名分量（防 `..`/绝对路径穿越）；`.tmp -> 校验 -> rename` 失败时目标内容不变、无半成品发布 |

修改 `vplib-scene`、`vplib-reader`（分页/选区）、`vplib-renderer`（图集/实例）、
`vplib-sync`（分块/合并）、`vplib-desktop` 存储路径或 `atomic_fs` 逻辑时，必须
同步更新对应 Verus 文件并重新运行 `scripts\verify.cmd verus`。

## 3. Quint 模型（`verification/quint/`）

| 任务 | 文件 | 不变量 | 运行命令 |
| --- | --- | --- | --- |
| T-FV-08 | `sync_protocol.qnt` | `Inv_NoDataLoss`、`Inv_EventualConsistency` | `quint run verification/quint/sync_protocol.qnt --max-steps=60 --max-samples=2000 --invariant="Inv_NoDataLoss and Inv_EventualConsistency"` |
| T-FV-09 | `android_lifecycle.qnt` | `Inv_NoUseAfterFreeSurface`、`Inv_NoStalePageCommit` | `quint run verification/quint/android_lifecycle.qnt --max-steps=60 --max-samples=2000 --invariant="Inv_NoUseAfterFreeSurface and Inv_NoStalePageCommit"` |

- `sync_protocol.qnt` 建模 Android/Windows 双端发现、连接、分块传输、
  断网、重连、幂等合并与 Tombstone。
- `android_lifecycle.qnt` 建模 Surface 销毁/重建、渲染帧提交门控、
  字体/切书触发的分页代次与过期结果丢弃。
- Android 端 `app/src/main/java/com/vplib/ui/state/ReaderLifecycleState.kt`
  是与 `android_lifecycle.qnt` 一一对应的纯函数 reducer，并由
  `ReaderLifecycleStateTest.kt` 验证两个不变量；`LibraryViewModel` 的分页
  代次门控已切换到该 reducer。

## 4. Proptest 与契约测试

| 任务 | 文件 | 覆盖 |
| --- | --- | --- |
| T-FV-11 | `rust-core/crates/vplib-ffi/src/reader_bridge.rs` | UniFFI 边界参数契约校验、`catch_unwind` 隔离、恶意输入返回结构化错误（无 panic） |
| T-FV-12 | `rust-core/crates/vplib-reader/tests/fuzz_parser.rs` | 随机字节 EPUB/TXT、深层嵌套 HTML、对抗 CSS、极端窄屏分页，1024 用例无 panic/死循环 |
| T-FV-13 | `rust-core/crates/vplib-sync/tests/prop_sync.rs` | 乱序/重复同步合并收敛、Tombstone 不复活、分块算术连续性 |
| T-FV-14 | `vplib-desktop/src/db/mod.rs` 测试、`app/src/test/.../MigrationsTest.kt` | 历史 user_version=0 库含 books/notes/bookmarks 迁移后行数、偏移、软删除标记零丢失；Android schema 列契约 |

## 5. CI / 构建隔离

- `rust-core/Cargo.toml` 声明了 `verus_keep_ghost` cfg，普通 `cargo check`
  无 `unexpected_cfgs` 告警。
- `.gitignore` 忽略 `*.z3`、`.quint/`、`verification/.cache/`。
- 证明与模型文件不参与 `cargo build`、`build.cmd` 与 Android Gradle 构建。
