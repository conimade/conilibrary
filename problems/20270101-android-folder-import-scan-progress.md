# 问题记录：Android Library app 导入文件夹卡在「正在扫描文件夹」且无动态进度反馈

## 作者
- DeepSeek / OpenCode AI Agent

## 现象
- **环境**：ConiLibrary V2.2 Android（`core-common` 共享模块，Compose `LibraryScreen` / `L2ShelfScreen`，Kotlin + Room）。
- **操作步骤**：
  1. 在 ConiLibrary 点击「导入文件夹」，通过 SAF 选择一个包含多级子目录或大批量图书的文件夹。
  2. 观察界面上的导入状态提示。
- **预期结果**：扫描目录树期间实时显示已检查文件夹数、已发现可导入图书数；开始导入后持续显示当前进度（第几本/共几本、当前书名）以及已导入/跳过/失败数量；完成后显示最终汇总。
- **实际结果**：点击后状态长期停留在静态的「正在扫描文件夹…」。`BookImporter.importTree` 必须等 `resolveTreeDocumentUris` 完整递归扫描所有目录并排序，再逐本导入全部书籍，期间没有任何进度回调，用户只能看到无变化的提示，体感为卡死。

## 根因
- **核心原因**：Android 端文件夹导入是「全量扫描 → 全量导入 → 一次性返回 `ImportReport`」的同步批处理。`resolveTreeDocumentUris` 递归遍历 SAF 目录树时没有事件出口；`importSourcesLocked` 逐本处理时也没有任何回调；`LibraryViewModel` 仅在调用开始前写一次固定文案，并在全部结束/异常后才更新状态，因此扫描和导入全过程对 UI 不可见。
- **代码定位**：
  - `core-common/src/main/java/com/vplib/data/parser/BookImporter.kt`：`importTree` 直接调用 `collectTreeUris` / `resolveTreeDocumentUris` 与 `importSourcesLocked`，无进度参数；`resolveTreeDocumentUris` 只返回最终 `List<Uri>`。
  - `core-common/src/main/java/com/vplib/ui/library3d/LibraryViewModel.kt`：`importFolder` / `importFolderAndOpenBooks` 只设置 `importStatus = "正在扫描文件夹…"`，未订阅任何中间进度。
- **诊断佐证**：`resolveTreeDocumentUris` 只存在最终返回值测试，没有回调/中间事件测试；ViewModel 也无导入进度格式化逻辑。

## 修复
- **修改方案**：为导入器增加流式进度回调 `ImportProgress`（扫描阶段 `Scanning(scannedDirectories, foundCandidates)` 与导入阶段 `Importing(processed, total, currentName, imported, skipped, failed)`）。SAF 目录遍历在进入每个目录、发现每个候选电子书时立即回调（带初始 `(0,0)` 心跳与最终统计，去重连续相同快照）；逐本导入在首个文件及每个后续文件开始前、以及全部结束时回调。ViewModel 将回调实时映射到 `importStatus`，UI 现有状态栏即可动态刷新。
- **代码变更**：
  - `core-common/src/main/java/com/vplib/data/parser/BookImporter.kt`：
    - 新增 `ImportProgress` sealed interface 及 `Scanning` / `Importing` 数据类。
    - `importTree` / `importUris` / `importFiles` / `importSources` 增加可空 `onProgress` 回调参数（默认 `null`，保持既有调用兼容）。
    - `resolveTreeDocumentUris` 增加可空 `onProgress` 参数（放在 `query` 前，保持原有尾随 lambda 调用方式），内部在遍历目录与发现候选时流式上报。
    - `importSourcesLocked` 在每本书开始处理前与批次结束时发出 `ImportProgress.Importing`。
  - `core-common/src/main/java/com/vplib/ui/library3d/LibraryViewModel.kt`：
    - 新增 `formatImportProgress`，扫描阶段显示「正在扫描文件夹：已检查 N 个文件夹 · 发现 M 项可导入…」，导入阶段显示「正在导入 i/N：书名（已导入 A · 跳过 B · 失败 C）」或最终「正在导入 N/N（…）」。
    - `importFolder`、`importFolderAndOpenBooks`、`importBooks`、`importAndOpenBooks` 将进度回调接入 `importStatus`。
  - 测试：
    - `BookImporterTest` 新增目录树流式扫描进度断言与 `importFiles` 逐文件进度事件断言。
    - `LibraryViewModelTest` 新增 `formatImportProgress` 扫描/逐本/结束文案断言。
    - 补齐 `LibraryViewModelTest` / `SyncUiTest` 中 `FakeRuntime` 对当前 UniFFI `VplibRuntimeInterface`（阅读外观接口）缺失方法的桩实现，使单元测试可编译运行。
- **边界处理**：
  - 未修改数据库表结构、同步日志格式、软删除逻辑及任何用户文件写入方式。
  - 扫描回调只在状态快照变化时发送，避免同一目录大量不支持文件造成无意义 UI 更新。
  - 单文件失败、重复跳过、不支持格式等既有隔离逻辑保持不变；回调异常不影响导入结果。
  - 直接选择多个文件、ConiReader 独立导入路径同样获得逐文件进度，行为兼容。

## 本机验证
- **自动化测试**：
  - `./gradlew.bat :core-common:testDebugUnitTest --tests "com.vplib.data.parser.BookImporterTest" --tests "com.vplib.ui.library3d.LibraryViewModelTest.importProgressFormattingShowsLiveScanAndPerFileCounts" --offline` 通过。
  - `./gradlew.bat :core-common:testDebugUnitTest --offline` 全量单元测试通过。
  - `./gradlew.bat :app-library:compileDebugKotlin :app-reader:compileDebugKotlin --offline` 编译通过。
- **构建与部署**：未执行真机 APK 打包与安装。
- **手动验证场景**：
  1. 在 Android 真机选择包含多层子目录及数百本电子书的文件夹，确认扫描阶段计数持续刷新、随后切换为逐本导入进度与书名，最终显示汇总。
  2. 回归直接多选文件导入，确认仍正常显示进度并生成 `已导入/跳过/不支持/失败` 汇总。
  3. 回归导入包含不支持格式、重复文件、损坏 EPUB 的文件夹，确认最终统计与修复前一致。
