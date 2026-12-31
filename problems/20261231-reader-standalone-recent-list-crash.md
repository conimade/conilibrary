# 问题记录：直接打开 ConiReader 阅读器崩溃，需显示最近阅读 20 本并支持空态选择本地文件

## 作者
- DeepSeek V4.1 Flash

## 现象
- **环境**：Android 12（OnePlus GM1910，包名 `com.conimade.conireader` 2.0.0）；Windows 桌面端 ConiReader（`vplib-desktop-reader`）。
- **操作步骤**：
  1. 不经过 ConiLibrary，直接在桌面/启动器打开 ConiReader。
- **预期结果**：不崩溃，显示最近打开的 20 本书；没有最近记录时显示「请直接点开一本书进行阅读」，点击后进入系统文件浏览器选择电子书并打开。
- **实际结果**：
  - Android 直接启动后立即 `FATAL EXCEPTION` 退出；且原先会自动打开最近一本书而不是显示最近列表。
  - Windows 端最近阅读卡片没有可点击的空态文件浏览器入口，且 20 本书列表未提供滚动，窗口较小时会溢出。

## 根因
- **核心原因（Android 崩溃）**：`ReaderActivity.kt` 的最近阅读 `LazyColumn` 使用 `items(state.books, key = { it.id })`，其中 `LibraryBook.id` 为 `ULong`。Compose `SaveableStateHolder` 在 Android 上只支持可写入 `Bundle` 的 key 类型，渲染列表时抛出 `IllegalArgumentException: Type of the key ... is not supported`。
- **行为问题**：`ReaderOnlyHost` 在无 `initialBookId` 时会自动调用 `openBookInReader` 打开第一本最近书籍，与 PRD V2.0 §3.3 的“独立启动展示最近阅读（最多 20 本）悬浮列表”不符；空态也只是静态提示文本。
- **代码定位**：
  - `app-reader/src/main/java/com/conimade/conireader/ReaderActivity.kt`
  - `core-common/src/main/java/com/vplib/ui/library3d/LibraryViewModel.kt`
  - `rust-core/crates/vplib-desktop-reader/src/main.rs`

## 修复
- **修改方案**：
  1. Android 列表 key 改为 `it.id.toString()`，并给 `LibraryBook` 增加内存字段 `updatedAt`（来自 `BookEntity.updatedAt`），最近列表按 `updatedAt` 倒序取 20 本。
  2. Android 移除直接启动时自动打开最近书籍的逻辑；无最近记录时显示「请直接点开一本书进行阅读」，点击启动 SAF 文件选择器，导入后打开所选电子书。
  3. Android 将启动初始化包在 `runCatching` 中，失败时显示启动失败提示而不是抛出未捕获异常退出。
  4. Windows `draw_recent_card_ui` 增加可滚动最近列表（最多 20 本）、空态按钮「请直接点开一本书进行阅读」以及「打开本地电子书…」入口，通过 `rfd` 原生文件浏览器选择 `.epub/.txt/.pdf` 后打开。
- **边界处理**：
  - 未修改数据库 Schema 或已有用户数据；最近列表过滤逻辑与原有“已开始阅读/已读完/进度>0”一致。
  - Android 外部文件仍通过现有导入器登记到 Room 后再打开，失败时仅显示提示不崩溃。
  - Windows 文件选择取消时不做任何操作。

## 本机验证
- **自动化测试**：
  - `./gradlew.bat :core-common:testDebugUnitTest :app-reader:assembleDebug` 通过。
  - `cargo test -p vplib-desktop-reader -j 2` 49 项全部通过。
- **构建与部署**：
  - `adb install -r app-reader/build/outputs/apk/debug/app-reader-debug.apk` 覆盖安装成功并保留数据。
- **手动验证场景**：
  1. Android 真机直接启动 `com.conimade.conireader/.ReaderActivity`：无崩溃，显示最近阅读列表；点击《Learn Rust the Hard Way》正常进入正文页，无 `FATAL` 日志。
  2. Windows 使用隔离 `LOCALAPPDATA`/`APPDATA` 空数据目录启动 `ConiReader.exe`：正常渲染首帧并保持运行，无退出/崩溃日志。

## 补充优化：启动与打开书籍异步、流式、非阻塞（2026-12-31）

- **问题**：Windows 端启动时在主线程同步打开 SQLite、加载全量书库、安装约 57 MB 内置字体，随后才创建首帧；打开书籍时也同步解析与分页，造成启动慢、白屏和界面卡顿。
- **改动**：
  - 启动阶段窗口先显示轻量最近阅读/加载界面；工作线程打开共享数据库，并通过 `EventLoopProxy<UserEvent>` 分批流式推送最近阅读行（每批 4 本，SQL `ORDER BY updated_at DESC LIMIT 20`），UI 收到一批即重绘。
  - 启动界面仅加载系统轻量 CJK 字体；内置读者字体延迟到书籍会话可绘制时，在 egui pass 之前安装，避免在 pass 内 `set_fonts` 导致字体族未绑定崩溃。
  - 书籍解析、缓存与分页抽离为 `ReaderOpenContext` + `build_reader_session`，在后台线程执行，完成后通过 `BookReady` 事件回传；UI 显示“正在打开《…》…”并保持响应。
  - GPU 初始化增加阶段性耗时日志，确认 DX12 初始化/适配器/设备耗时稳定在约 170–240 ms（冷机约 300–500 ms）。
- **验证**：
  - `cargo test -p vplib-desktop-reader -j 2`：49 项全部通过。
  - 真实数据启动：窗口约 414 ms 显示（此前约 718–1124 ms），先显示加载态，后台流式填充最近列表。
  - 隔离空数据目录带 `.txt` 参数启动：约 435 ms 显示窗口，约 838 ms 书籍解析完成并进入阅读界面，进程保持运行无崩溃。
