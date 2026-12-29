# 任务清单（TASKS.md）


# ConiLibrary & ConiReader V2.0 架构重构原子任务清单 (`TASKS.md`)

> **执行规范（AI Coding Agent 必读）**：
先认真读 `docs/v2.0` 目录下面的文档。
> 1. 严格遵循单任务闭环（每次仅执行 1 个 `T-V2-XX` 任务），完成后运行对应构建/测试命令验证，通过后再将 `[ ]` 标记为 `[x]`。
> 2. **数据安全红线**：任何涉及 SQLite 数据库路径变更或迁移的代码，必须先对旧库执行只读备份（`*.v1.bak`），严禁执行 `DROP TABLE` 或清空用户书籍目录。
> 3. **版本标识**：所有新增 Crate、构建产物及文档统一标注 `V2.0`（或 `2.0.0`）。

---

## 第一阶段：Rust Workspace 核心层解耦与共享契约 (`vplib-common`)

- [ ] **T-V2-01：创建 `vplib-common` 共享基础 Crate**
  - **目标**：在 `rust-core/crates/` 下新建 `vplib-common`（version = `"2.0.0"`），纳入根 `Cargo.toml` workspace members。
  - **细节**：抽离跨端共享的数据结构（`BookMeta`、`ReadProgress`、`HighlightNote`、`ReaderThemeConfig`），定义统一的错误码与常量（`IPC_PIPE_NAME = r"\\.\pipe\conilibrary_v2_ipc"`、`URI_SCHEME = "conireader"`）。
  - **验收**：`cargo check -p vplib-common` 编译零警告通过。

- [ ] **T-V2-02：实现自定义 URI 协议解析与序列化器**
  - **目标**：在 `vplib-common::uri` 模块实现 `conireader://open?...` 的双向编解码与安全校验。
  - **细节**：支持解析 `book_id`、`file`（URL 编码的绝对路径）、`progress`（`f32`）、`page`（`u32`）及 `caller`（`library` / `standalone`），对非法路径穿越字符进行过滤。
  - **验收**：编写单元测试覆盖中文路径、空格路径、缺失参数及非法 URI 场景，`cargo test -p vplib-common` 全部通过。

- [ ] **T-V2-03：实现多进程并发 SQLite (WAL 模式) 访问层与 V1 无损迁移**
  - **目标**：在 `vplib-common::db` 封装统一的数据库连接工厂与 V1.x → V2.0 自动迁移逻辑。
  - **细节**：
    - 强制开启 `PRAGMA journal_mode=WAL;`、`PRAGMA synchronous=NORMAL;` 与 `PRAGMA busy_timeout=5000;`。
    - 首次检测到旧版 V1.x 数据库时，先复制为 `library_v1_backup.db`，再无损迁移至 `%LOCALAPPDATA%\ConiLibrary\shared\library_v2.db`。
  - **验收**：编写多线程并发读写集成测试（模拟图书馆与阅读器同时高频写入），零 `SQLITE_BUSY` 报错。

- [ ] **T-V2-04：剥离 `vplib-scene` 中的阅读器 UI 与排版耦合**
  - **目标**：清理 `vplib-scene` 中直接调用 `vplib-reader` 内部渲染状态的逻辑，改为通过 `vplib-common` 的事件接口解耦。
  - **细节**：L2 书架点击书籍触发“打开阅读”时，仅输出 `SceneAction::RequestOpenBook { book_id, file_path, progress }` 外部事件，不再切换至内部 L3 阅读状态机。
  - **验收**：`vplib-scene/Cargo.toml` 移除对 `vplib-reader` 的直接强依赖，`cargo check -p vplib-scene` 通过。

- [ ] **T-V2-05：独立化 `vplib-reader` 渲染上下文与资产路径解析**
  - **目标**：确保 `vplib-reader` 可在无 `vplib-scene` 的环境下独立初始化 `wgpu` 渲染管线与中文字体图集。
  - **细节**：抽象 `AssetLocator` trait，支持通过环境变量或相对路径 `../common/assets/` 加载公共字体与翻页 Shader（`page_curl.wgsl`）。
  - **验收**：`vplib-reader/Cargo.toml` 不依赖 `vplib-scene` 与 `vplib-sync`，`cargo test -p vplib-reader` 通过。

---

## 第二阶段：Windows 双桌面端宿主拆分与进程间通信 (IPC)

- [ ] **T-V2-06：拆分 `vplib-desktop-lib`（3D 图书馆宿主 `ConiLibrary.exe`）**
  - **目标**：将原 `vplib-desktop` 重构为 `vplib-desktop-lib`，专注于 L1/L2 3D 书房、书籍入库刮削与局域网同步。
  - **细节**：移除所有阅读器工具栏、划词菜单与翻页控制代码；响应 `SceneAction::RequestOpenBook` 时调用跨进程唤起器。
  - **验收**：`cargo build --release -p vplib-desktop-lib` 生成 `ConiLibrary.exe` 并正常启动展示 3D 书架。

- [ ] **T-V2-07：新建 `vplib-desktop-reader`（纯阅读器宿主 `ConiReader.exe`）**
  - **目标**：在 `rust-core/crates/` 新建 `vplib-desktop-reader`（version = `"2.0.0"`），构建极速冷启动阅读器窗口。
  - **细节**：
    - 支持命令行接收 `conireader://open?...` 协议 URL 或直接传入 `.epub` / `.txt` / `.pdf` 文件路径。
    - 无参数直接启动时，渲染极简“最近阅读（最多 20 本）”悬浮选择卡片。
    - 翻页及书签变更采用 2 秒防抖写入共享 SQLite。
  - **验收**：`cargo build --release -p vplib-desktop-reader` 生成 `ConiReader.exe`，冷启动首屏渲染耗时 ≤ 300ms。

- [ ] **T-V2-08：实现 Windows 跨进程唤起与降级引导逻辑**
  - **目标**：在 `vplib-desktop-lib` 中实现调用 `ConiReader.exe` 的完整链路及未安装组件降级弹窗。
  - **细节**：
    - 优先检测同级目录 `..\reader\ConiReader.exe` 或注册表 `HKEY_CLASSES_ROOT\conireader`，通过 `ShellExecuteW` 传递 `conireader://` 协议参数（若已运行则唤醒前台窗口并切换书籍）。
    - 若未检测到阅读器组件，弹出 `egui` 提示对话框，提供“运行安装程序补装阅读器”与“使用系统默认程序打开”按钮。
  - **验收**：单测与实机验证“已安装直接打开”及“未安装降级弹窗”两条分支均正常响应。

- [ ] **T-V2-09：实现 Windows 命名管道 (Named Pipe) 实时进度回传**
  - **目标**：搭建 `ConiReader.exe` → `ConiLibrary.exe` 的轻量双向 IPC 通道，实现 3D 书脊进度丝带实时刷新。
  - **细节**：
    - `ConiLibrary.exe` 启动后台异步线程监听 `\\.\pipe\conilibrary_v2_ipc`。
    - `ConiReader.exe` 持久化进度后向管道发送 JSON 消息 `{"type":"ProgressUpdated","book_id":"...","progress":0.42}`（若图书馆未运行则静默忽略错误）。
    - 图书馆收到消息后向 `winit` 事件循环发送 `UserEvent::RefreshBookRibbon(book_id)`，仅更新对应书脊实例缓冲。
  - **验收**：双开两个窗口并翻页，图书馆 3D 书架上的书籍进度丝带在 500ms 内无闪烁同步更新。

---

## 第三阶段：Windows NSIS 三组件安装包与构建脚本重构

- [ ] **T-V2-10：重构 `installer/` NSIS 脚本支持三组件选择安装**
  - **目标**：修改 `installer/ConiLibrary.nsi`，启用 `MUI_PAGE_COMPONENTS` 实现“公用 / 图书馆 / 阅读器”三组件架构。
  - **细节**：
    - `Section "公用基础组件 (Common Core)" SEC_COMMON`：设置 `SectionIn RO`（必选锁定），部署文件至 `$INSTDIR\common\`（含 `assets/`、运行时 DLL）。
    - `Section "ConiLibrary 3D 图书馆" SEC_LIBRARY`：部署 `ConiLibrary.exe` 至 `$INSTDIR\library\`，创建对应快捷方式。
    - `Section "ConiReader 纯阅读软件" SEC_READER`：部署 `ConiReader.exe` 至 `$INSTDIR\reader\`，写入 `conireader://` URL 协议及 `.epub`/`.txt` 注册表关联。
    - 卸载程序（`Uninstall.exe`）支持按需卸载，且默认保留 `%LOCALAPPDATA%\ConiLibrary\shared\` 用户数据。
  - **验收**：使用 `makensis` 编译生成 `dist\ConiLibrary-V2.0-Setup.exe`，测试“仅装阅读器”、“仅装图书馆”、“全选”及“覆盖补装”四种组合。

- [ ] **T-V2-11：升级根目录 `build.cmd` 构建菜单与 CI 参数**
  - **目标**：更新 `build.cmd` 以适配 V2.0 双可执行文件编译与 NSIS 三组件打包流程。
  - **细节**：
    - 扩展构建目标参数：`1 = 全部 (Windows + Android V2.0)`、`2 = Windows 完整安装包 (含 NSIS 三组件)`、`3 = Android 双 APK`、`4 = 仅 Windows 图书馆`、`5 = 仅 Windows 阅读器`。
    - 自动将 `ConiLibrary.exe`、`ConiReader.exe` 及 `assets/` 归集至 staging 目录供 NSIS 打包。
  - **验收**：执行 `build.cmd 2` 非交互模式可一键输出完整的 V2.0 NSIS 安装包。

---

## 第四阶段：Android 双 APK 工程重构与跨端联动

- [ ] **T-V2-12：拆分 Android Gradle 多模块工程 (`core-common` / `app-library` / `app-reader`)**
  - **目标**：重构 `settings.gradle.kts` 与 `app/` 目录，拆分为公共库模块与两个独立 Application 模块。
  - **细节**：
    - `core-common`（Android Library）：共享数据实体、Room/SQLite 契约常量、IPC Intent 协议定义。
    - `app-library`（Application）：包名 `com.conimade.conilibrary`，版本 `2.0.0`，包含 3D 书房与局域网同步 UI。
    - `app-reader`（Application）：包名 `com.conimade.conireader`，版本 `2.0.0`，包含纯阅读器 UI 与外部文件打开入口。
  - **验收**：`./gradlew :app-library:assembleDebug :app-reader:assembleDebug` 均可独立编译通过。

- [ ] **T-V2-13：拆分 `vplib-ffi` 产物与 `scripts/` `cargo-ndk` 编译脚本**
  - **目标**：使 `app-library` 与 `app-reader` 各自仅打包所需的 Rust 动态库（`libvplib_library.so` 与 `libvplib_reader.so`），大幅减小阅读器 APK 体积。
  - **细节**：通过 Cargo Feature Flags（`--features library` / `--features reader`）条件编译 UniFFI 导出符号，更新 `scripts/build-android.ps1`（或 `.sh`）分别输出至对应模块的 `jniLibs/`。
  - **验收**：检查生成的 `app-reader` APK 内不含 `vplib-scene` 与 `quinn` 符号，包体体积显著下降。

- [ ] **T-V2-14：实现 Android 跨 App `Intent` 唤起与 `FileProvider` 安全授权**
  - **目标**：实现 `ConiLibrary` 携带临时文件读写权限安全拉起 `ConiReader`。
  - **细节**：
    - 在 `app-library` 配置 `FileProvider`（authority: `com.conimade.conilibrary.fileprovider`）。
    - 点击书籍时构造 `Intent("com.conimade.conireader.ACTION_OPEN_BOOK")`，附带 `Uri`（`FLAG_GRANT_READ_URI_PERMISSION`）、`book_id` 与初始进度。
    - 捕获 `ActivityNotFoundException` 时弹窗提示安装 `ConiReader` 或调用系统 `Intent.ACTION_VIEW` 打开。
  - **验收**：真机/模拟器安装双 APK 后，点击图书馆书籍可秒开阅读器；卸载阅读器后点击书籍触发降级弹窗无崩溃。

- [ ] **T-V2-15：实现 Android `ContentProvider` 进度与书签同步**
  - **目标**：在 `app-library` 暴露受自定义签名权限保护的 `ContentProvider`，接收 `app-reader` 回传的阅读状态。
  - **细节**：
    - 定义自定义权限 `com.conimade.permission.SYNC_READING_STATE`（`protectionLevel="signature"`）。
    - `app-reader` 在翻页防抖或 `onStop()` 时通过 `ContentResolver.update()` 回写进度；`app-library` 注册 `ContentObserver` 实时刷新 3D 书脊状态。
  - **验收**：跨 App 阅读翻页后切回 `ConiLibrary`，书架对应书籍进度条与最近阅读顺序实时更新。

---

## 第五阶段：集成测试与 V2.0 文档归档

- [ ] **T-V2-16：全链路端到端验证与文档同步更新**
  - **目标**：完成 Windows 与 Android 双端全场景回归测试，更新仓库导航文档。
  - **细节**：
    - 验证清单：V1.x 旧数据库无损升级、Windows 三组件自由组合安装/卸载、跨进程唤起与实时进度同步、Android 双 APK 独立运行与跨包联动。
    - 更新根目录 `README.md` 与 `AGENTS.md`，将 `docs/V2.0/PRD.md` 与 `docs/V2.0/TECH_SPEC.md` 纳入全局导航索引。
  - **验收**：所有自动化测试通过，根目录文档与 V2.0 实际产物完全一致。
