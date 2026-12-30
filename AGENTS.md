## Execution Rules
- **Action Over Deliberation**: Do NOT spend more than 3 sentences analyzing before calling a tool. Read files, run commands, or apply edits immediately to verify assumptions.
- **No Analysis Paralysis**: If you encounter an ambiguous design choice, pick the simplest working solution, implement it, and verify via compiler/tests rather than debating options in thought.
- **Strict Loop Limit**: Never repeat the same reasoning step or re-read the same file without making a concrete state change.

## Build & Toolchain Rules
- **Cargo Wrapper (`mbx`)**: 本环境已配置 `mr-boxington` (`mbx`) 全局编译缓存垫片。`Get-Command cargo` 解析到 `mbx` 的 shim 路径属于**正常预期行为**，严禁将其视为损坏环境，也不要修改构建脚本去硬编码绕过它（如强行替换为 `~/.cargo/bin/cargo.exe`）。
- 仅当直接执行 `cargo --version` 返回非零退出码时，才允许回退使用 `$HOME\.cargo\bin\cargo.exe`。


## Windows Shell Rules
- Current OS is Windows , You can use ( `pwsh.exe`), if failed, then `powershell.exe`. Never generate Linux/POSIX commands (`grep`, `sed`, `awk`, `cat`, `head`, `tail`, `ls -la`, `rm -rf`, `export`, `which`).
- Prefer OpenCode built-in tools (`read`, `edit`, `write`, `glob`, `grep`) for file reading and searching instead of shell commands.
- When shell commands are needed, use native PowerShell cmdlets (`Get-Content`, `Select-String`, `Get-ChildItem`, `Remove-Item -Recurse -Force`, `$env:VAR=...`).
- all python code/script/file should using `uv` to run, if `uv` not install, install `uv` first

## PowerShell Environment Rules (`pwsh` 7+ vs. `powershell` 5.1)

1. **Check the Host Version First**
   - Always check `$PSVersionTable.PSVersion.Major` if environment behavior is uncertain.
   - `pwsh.exe` = PowerShell 7+ (.NET Core / .NET 8+).
   - `powershell.exe` = Windows PowerShell 5.1 (.NET Framework 4.x).

2. **Syntax & Operators (Do NOT use PS 7+ syntax in PS 5.1)**
   - **Ternary operator (`?:`)**: Supported in `pwsh` 7+, **syntax error** in 5.1. Use `if (...) { ... } else { ... }`.
   - **Pipeline chain operators (`&&` and `||`)**: Supported in `pwsh` 7+, **invalid** in 5.1. Use `; if ($LASTEXITCODE -eq 0) { ... }` or `-ErrorAction Stop` with `try/catch`.
   - **Null-coalescing (`??` and `??=`)**: Supported in `pwsh` 7+, **syntax error** in 5.1. Use `if ($null -eq $var) { ... }`.

3. **File Encoding (Crucial for UTF-8 & Non-ASCII Characters)**
   - **`pwsh` 7+**: Defaults to **UTF-8 without BOM** across `Out-File`, `Set-Content`, and `>`.
   - **`powershell` 5.1**: Defaults to **UTF-16 LE** (`>` / `Out-File`) or **Windows ANSI/GBK** (`Set-Content`), and reads UTF-8 files without BOM as ANSI (causing garbled text).
   - **Rule**: When writing scripts compatible with both, explicitly pass `-Encoding UTF8` (or use `[System.IO.File]::WriteAllText($path, $text, [System.Text.UTF8Encoding]::new($false))` for strict UTF-8 without BOM).

4. **Cmdlet Parameter & Behavior Differences**
   - **`Invoke-RestMethod` / `Invoke-WebRequest`**:
     - In `powershell` 5.1, `Invoke-WebRequest` uses Internet Explorer's DOM parser unless `-UseBasicParsing` is passed (which fails in headless/Server Core environments). Always include `-UseBasicParsing` if 5.1 compatibility is needed.
     - In `pwsh` 7+, HTTP errors throw an exception by default, and `-SkipHttpErrorCheck` is available (not in 5.1).
   - **`ConvertFrom-Json`**:
     - `-AsHashtable` exists in `pwsh` 7+ only; `powershell` 5.1 only outputs `PSCustomObject`.
   - **`Get-ChildItem` / `Remove-Item`**:
     - Symbolic links and junctions behave differently (`-FollowSymlink` and `-Depth` edge cases). In 5.1, `Remove-Item -Recurse` on directory junctions can traverse into target folders if not handled carefully.
   - **`Start-Process`**:
     - `-ArgumentList` in 5.1 struggles with empty strings or nested quotes compared to `pwsh` 7+.

5. **Module & Execution Policy**
   - `pwsh` 7+ and `powershell` 5.1 have **separate module paths** (`Documents\PowerShell\Modules` vs. `Documents\WindowsPowerShell\Modules`) and **separate `$PROFILE` paths**.
   - Windows-only legacy modules (like older WMI `Get-WmiObject`) are removed in `pwsh` 7+; always prefer CIM cmdlets (`Get-CimInstance`), which work in both.


## 🤖 AI Agent 工作区导航与必读指引（AI Agent Instructions）

如果你是接手本项目的 AI Coding Agent（OpenCode / Claude Code / Cursor Agent 等），在编写或修改任何代码前，**必须按顺序读取以下核心文件**：

1. **产品需求与全端技术方案（唯一真实来源 / Source of Truth）**：
   - **V2.0 双 App 架构（当前）**：完整阅读 **`docs/V2.0/PRD.md`**（ConiLibrary 3D 图书馆 + ConiReader 纯阅读器产品需求）与 **`docs/V2.0/TECH_SPEC.md`**（多模块工程、共享 SQLite/命名管道、`conireader://`、NSIS 三组件、Android 双 APK 联动规范）。
   - **V1.1 历史总纲**：`docs/PRD_V1.1.md` 与 `docs/WINDOWS_DESKTOP_SPEC.md` 保留作历史参考（旧的单 App 架构与 44 项 T01–T44 任务已由 V2.0 重构替代）。
2. **数据安全与架构宪章**：
   - 阅读根目录下的 **[`AGENTS.md`](./AGENTS.md)**，严格遵守《用户数据绝对安全规范》与《技术栈铁律》（严禁引入 WebView/Electron/外部游戏引擎，严格执行原子写入、Tombstone 软删除与变更前强制确认机制）。
3. **原子化开发任务清单**：
   - 阅读根目录下的 **[`TASKS.md`](./TASKS.md)**，每次仅领取 **1 个未完成的 `[ ]` 任务**（Android 端 T01–T34 / Windows 桌面端 T35–T44），完成编码与自动化验证后将其更新为 `[x]`，已经完成的任务移动到 archives 里面，然后从 TASKS.md 里面删除。
   - 在修复代码库中的问题后，阅读根目录下的 **[`PROBLEMS_REPORTS_SPEC.md`](./PROBLEMS_REPORTS_SPEC.md)**, 标准化地记录问题分析与修复过程。所有修复的问题都必须在 `problems/` 目录下生成对应的分析报告，以便于知识沉淀、代码审查和后续回溯。


# AGENTS.md — 虚拟3D个人图书馆（ConiLibrary）开发与安全宪章

本文件是所有 AI Coding Agents（OpenCode / Claude Code / Cursor Agent 等）在本仓库工作的**最高优先级行为准则**。在修改任何代码、数据库 Schema、构建脚本或文件目录前，必须先核对并遵守以下条款。

---

## 1. 核心开发铁律：用户数据绝对安全规范（最高优先级）

本项目的最高优先级原则是**保障用户数据（数据库、本地电子书文件、阅读进度/字符偏移划线笔记、工程存档、窗口与阅读器配置项）的完整性与向后兼容性**。任何代码生成、重构或调试均必须严格遵守以下红线：

### 1.1 严禁破坏性数据库与存储操作
- **禁止自动清空/重建**：严禁使用 `fallbackToDestructiveMigration()`、`fallbackToDestructiveMigrationOnDowngrade()`（Android Room）、`DROP TABLE`、`TRUNCATE` 或在 Schema 变更时直接删除旧表/旧文件重建。
- **强制增量迁移（Migration）**：任何数据结构（Android Room 表字段、Windows `rusqlite` 表字段、MessagePack/JSON 同步载荷、版本号）的变更，必须编写显式的**无损迁移脚本（Migration）**，确保旧版本用户数据平滑升级，新增字段必须提供安全的默认值。
- **逻辑删除优先与 Tombstone 机制**：业务层涉及用户数据（书籍元数据、书签、划线笔记、书架配置）删除时，默认采用软删除（置 `is_deleted = 1` 并写入 `sync_log` 的 `tombstone` 标记）。严禁直接物理 `DELETE` 抹除记录，防止多设备同步时数据异常复活或误覆盖；除非用户明确要求物理删除电子书原文件且代码中有二次弹窗确认机制。

### 1.2 严禁直接覆盖写入用户文件（防损坏原则）
- **强制原子写入（Atomic Write）**：保存或修改任何用户文件（如书库备份、阅读器配置、Windows 窗口状态 `window_state.json`、同步缓存、导出文件）时，**绝对禁止直接打开原文件覆盖写入**，防止写入中途崩溃或断电导致原文件损坏清空。
- **标准写入流程**：必须严格遵循 `写入临时文件 (.tmp) -> 校验完整性/刷盘 (fsync / FileDescriptor.sync) -> 备份旧文件 (.bak，可选) -> 原子重命名覆盖原文件 (rename)`。

### 1.3 冲突合并零丢失与密钥安全
- **多端同步零丢失**：笔记与书签合并必须按 `UUID` 取集合并集（同 `UUID` 保留 `updated_at` 较新版本）；阅读进度与划线定位采用 `chapter_index + char_offset` 锚点合并，默认取最大进度或最新 `last_read_time`；同书名但 `content_hash`（BLAKE3）不同的文件必须保留双副本并标注来源设备名。
- **密钥隔离**：设备自签名 ECDSA 私钥必须存储于 Android Keystore / Windows 私有安全目录中，严禁硬编码密钥或将私钥写入日志与 Git 仓库。

---

## 2. 变更前强制确认机制（Stop-and-Ask Gate）

在执行以下任何操作前，**必须先停止编码，向人类开发者列出影响范围与数据备份/迁移方案，获得明确批准后方可修改代码**：

1. **数据结构变更**：修改现有的 Android Room 或 Windows `rusqlite` 数据库表结构、序列化结构体（Rust Struct / Kotlin Data Class / `vplib.udl` 契约）或文件格式定义。
2. **持久化与版本逻辑变更**：修改文件保存、读取、序列化/反序列化、版本升级相关的底层逻辑。
3. **批量数据操作**：编写涉及批量更新（`UPDATE`）或批量删除（`DELETE` / 缓存与文件清理）的逻辑。
4. **受保护目录修改**：修改 `app/src/main/java/.../data/db/migrations/`、`rust-core/crates/vplib-desktop/src/db/migrations.rs`、`rust-core/crates/vplib-ffi/src/vplib.udl`、`rust-core/crates/vplib-sync/src/security.rs` 及 `scripts/` 下的构建发布脚本。

---

## 3. 架构边界与技术栈铁律

严格维护 **“Rust + wgpu 负责 3D 图书馆渲染、自研阅读排版内核与同步引擎；Kotlin/Compose 负责 Android 宿主；纯 Rust（winit + egui + rusqlite）负责 Windows 桌面端宿主”** 的解耦架构：

1. **禁止引入重型或冲突框架**：
   - **禁止**引入 Unity、Unreal、Godot、Bevy、Fyrox 或基于 **WebView / HTML 浏览器内核** 的电子书渲染方案。
   - **Windows 桌面端技术栈铁律**：桌面端必须锁定纯 Rust 原生 crate **`rust-core/crates/vplib-desktop`**（基于 `winit` + `egui` + `wgpu` DX12/Vulkan + `rusqlite` + WinRT `Windows.Data.Pdf`），**严禁引入 Electron、Tauri、CEF 或重型 C++ GUI 框架**。
   - 3D 渲染层锁定 `rust-core/crates/vplib-renderer`（基于 `wgpu`）；EPUB/TXT 阅读排版与翻页引擎锁定 `rust-core/crates/vplib-reader`（基于 `zip` + `roxmltree` + `html5ever` + `lightningcss` + `cosmic-text` + `glyphon`，支持窄屏单页与宽屏双页对开排版）；多设备发现与传输锁定 `rust-core/crates/vplib-sync`（基于 `mdns-sd` + `quinn` + `rustls` + `blake3`）。
2. **跨语言与跨端契约一致性**：
   - **Android 桥接规范**：业务数据、阅读指令与划词回调统一走 `vplib-ffi/src/vplib.udl`（UniFFI）；`android_jni.rs` 仅允许处理 `ANativeWindow` 生命周期、多指触控转发与 PDF 单页位图上传，严禁掺杂业务逻辑。
   - **跨端数据库同构**：Windows 端 `rusqlite` 表结构（`books`、`bookmarks`、`notes`、`devices`、`sync_log`）必须与 Android Room 保持 **100% 字段名、数据类型与 Unix 毫秒时间戳精度同构**，确保双向增量同步无损互通。
   - **Windows 窗口形态铁律**：桌面端默认启动窗口逻辑尺寸必须锁定 **`1360 × 910`（3:2 双页黄金比例，对齐 Surface Duo 展开比例）** 并支持 `F11` 无边框沉浸全屏。
   - **21 大分类契约一致性**：固定的 **21 个图书分类**及 **A~E 五大空间色区**属于核心产品契约，任何重构不得擅自删减分类数量或打乱色区映射。

---

## 4. 渲染与并发安全规范

1. **Surface 生命周期铁律**：
   - Android 端 `LibrarySurfaceView` 触发 `surfaceDestroyed` 时，JNI 必须通过同步原语（`Mutex` / `Condvar`）阻塞等待 Rust 渲染线程安全释放 `wgpu::Surface` 后再返回，防止切后台或锁屏时发生 `VK_ERROR_SURFACE_LOST_KHR` 崩溃。
   - Windows 端监听 `WindowEvent::Resized` 与 `ScaleFactorChanged` 时必须安全重建 `wgpu::SurfaceConfiguration` 并触发 `vplib-reader` 锚定当前段落 `char_offset` 重新分页。
2. **主线程零阻塞原则**：
   - 电子书解压与语义清洗、BLAKE3 哈希计算、动态书脊文字光栅化（`fontdue`）、阅读器异步双队列分页（`cosmic-text`）、PDF 页面光栅化及 QUIC 文件分块传输，全部必须在后台线程池 / Tokio 异步运行时执行，严禁阻塞 UI 主线程或 wgpu 渲染帧循环。
3. **字体与显存资源管控**：
   - 中文字体优先从系统目录按需加载（Android `/system/fonts/`，Windows `C:\Windows\Fonts\`），禁止将几十兆中文字体打包进安装包；L2 动态书脊文字图集（`2048×2048`）与阅读器章节页缓存均必须受 LRU 策略严格限制。

---

## 5. 调试隔离与命令行操作禁令

1. **严禁污染真实数据**：
   - 编写测试代码、Mock 脚本或使用 CLI/ADB 调试时，必须使用独立的临时目录（如 Rust `tempfile::TempDir` / Android 内存数据库 `Room.inMemoryDatabaseBuilder` / SQLite `:memory:`）或独立的测试存储路径，严禁读写用户的真实书库目录。
2. **禁止一键清数据调试**：
   - 在排查 Bug 时，**严禁建议或执行卸载重装、清除应用数据（`adb shell pm clear`）或手动删除 `%LOCALAPPDATA%\ConiLibrary\` 等破坏现场的操作**，必须通过分析日志或编写无损迁移修复来解决问题。
3. **高危 Git 与代码操作禁令**：
   - **严禁执行** `git reset --hard`、`git clean -fd`、`rm -rf` 或 `git push --force`。
   - **严禁**为绕过编译错误而删除已有单元测试、注释断言或将 Rust 生产代码中的 `Result` 改为未经处理的 `.unwrap()`。
4. **单任务原子化验证门禁**：
   - 每次仅完成 `TASKS.md` 中的 1 个任务（T01–T44），修改完成后必须通过对应平台的自动化验证方可标记 `[x]`：
     - Rust / Windows 校验：`cd rust-core && cargo check --workspace && cargo test --workspace`
     - Android 校验：`./gradlew testDebugUnitTest`

---

## 6. 形式化验证同步规范（阶段 N / FORMAL_VERIFICATION）

证明代码隔离在 `verification/verus/` 与 `verification/quint/`，验证入口为
`scripts/verify.cmd`，详见 `docs/FORMAL_VERIFICATION.md`。

1. **同步更新义务**：后续修改以下核心逻辑时，必须同步更新对应的 Verus 规约
   与 Quint 模型，并运行 `scripts/verify.cmd`：
   - `vplib-scene/src/transition.rs`（L1/L2/L3 状态机）↔ `verification/verus/scene_state.rs`
   - `vplib-reader/src/cjk_rules.rs`、`layout.rs`（避头尾与分页）↔ `verification/verus/paginator.rs`
   - `vplib-reader/src/selection.rs`（选区规范化与进度锚点）↔ `verification/verus/selection.rs`
   - `vplib-renderer/src/atlas.rs`、`instancing.rs`（图集装箱与实例缓冲）↔ `verification/verus/renderer_atlas.rs`、`instancing.rs`
   - `vplib-sync/src/file_transfer.rs`、`merge_engine.rs`（分块与 CRDT/LWW 合并）↔ `verification/verus/sync_protocol_props.rs`、`verification/quint/sync_protocol.qnt`
   - `vplib-desktop` 书库路径拼接、`vplib-sync/src/atomic_fs.rs`（路径沙盒与原子落盘）↔ `verification/verus/desktop_storage.rs`
   - Android 阅读页生命周期/分页代次状态 ↔ `verification/quint/android_lifecycle.qnt` 与 `app/src/main/java/com/vplib/ui/state/ReaderLifecycleState.kt`
2. **禁止破坏常规构建**：形式化代码不得引入到常规 `cargo build` / `build.cmd` /
   Android Gradle 编译依赖中；`#[cfg(verus_keep_ghost)]` 与独立 `verification/`
   目录是唯一允许的隔离方式。
3. **边界契约测试**：修改 FFI 入口或解析器/同步合并逻辑后，必须保持
   `vplib-ffi` 单元测试、`vplib-reader --test fuzz_parser`、
   `vplib-sync --test prop_sync` 与数据库迁移契约测试全绿。
