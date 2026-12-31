# 问题记录：Android 端 ConiLibrary 导入图书后点击「开始阅读」立即崩溃

## 作者
- DeepSeek V4.1 Flash

## 现象
- **环境**：Android 12（SDK 31，OnePlus GM1910），包名 `com.conimade.conilibrary` 2.0.0（debug 构建），同时安装 `com.conimade.conireader`。
- **操作步骤**：
  1. 打开 ConiLibrary，进入 3D 图书馆 / 图书分类索引。
  2. 选中任意一本已导入的图书，进入底部详情面板。
  3. 点击「开始阅读」。
- **预期结果**：跳转到 ConiReader 打开该书并显示正文。
- **实际结果**：应用立即崩溃（`FATAL`），日志为 `IllegalStateException: Cannot access database on the main thread`。

## 根因
- **核心原因 1（崩溃直接原因）**：`MainActivity.launchConiReader` 在 Compose 点击回调（主线程）中同步调用 `database.bookDao().getById(...)`。Room 在主线程查询时主动抛出 `IllegalStateException`。
- **核心原因 2（修复后暴露的启动失败）**：`launchConiReader` 构造 `ACTION_OPEN_BOOK` Intent 时调用 `setType(...)` 并设置 `ClipData.newRawUri(...)`，二者都会给 Intent 注入 MIME 类型（`text/uri-list`）。而 ConiReader 的 `ACTION_OPEN_BOOK` intent-filter 仅声明 `content`/`file` scheme、不接受 MIME 类型，导致 `ActivityNotFoundException`，界面错误弹出「未安装 ConiReader」回退对话框。
- **核心原因 3**：仅移除 MIME 类型后，在测试设备上通过 `setPackage + action + FileProvider /books/... Uri` 进行隐式解析仍返回 `ActivityNotFoundException`（同 action 的简单 URI 可解析），属于隐式匹配的兼容性问题。
- **代码定位**：
  - `app-library/src/main/java/com/vplib/MainActivity.kt` 的 `launchConiReader` / `startConiReader`
  - `core-common/src/main/java/com/vplib/ipc/ReadingSyncContract.kt`（新增阅读器包名/Activity 常量）
- **诊断佐证**：崩溃栈 `BookDao_Impl.getById -> MainActivity.launchConiReader(MainActivity.kt:151)`；修复后 `adb logcat` 出现 `ConiReader not found: No Activity found to handle Intent { act=com.conimade.conireader.ACTION_OPEN_BOOK ... pkg=com.conimade.conireader }`。

## 修复
- **修改方案**：
  1. 将 Room 查询移到 `lifecycleScope.launch` + `withContext(Dispatchers.IO)`，查询完成后再回到主线程构造并启动 Intent；若书籍不存在则退回内置阅读器 `viewModel.openBookInReader(bookId)`。
  2. 在 `ReadingSyncContract` 中增加 `READER_PACKAGE` 与 `READER_ACTIVITY` 常量，使用 `setClassName(...)` 显式指定 ConiReader 的 `ReaderActivity`，避免依赖隐式 intent-filter 解析。
  3. 设置 `intent.data` 时不再调用 `setType` 或设置原始 `clipData`，只保留 `FLAG_GRANT_READ_URI_PERMISSION`，避免引入不兼容 MIME 类型并正确授予 URI 读权限。
- **代码变更**：
  - `MainActivity.launchConiReader`：主线程只负责返回“已处理”，实际查询在 IO 协程中执行。
  - `MainActivity.startConiReader`：使用 `Intent(ACTION_OPEN_BOOK).setClassName(READER_PACKAGE, READER_ACTIVITY)`，移除 `intent.type` 与 `intent.clipData`。
  - `ReadingSyncContract`：新增 `READER_PACKAGE`、`READER_ACTIVITY`。
- **边界处理**：
  - 书籍元数据缺失时自动降级到应用内阅读器，不崩溃。
  - 未安装 ConiReader 或启动失败仍保留原有回退对话框与「用其他应用打开」入口，并补充失败日志。
  - 未修改数据库 Schema 或用户数据。

## 本机验证
- **自动化测试**：`./gradlew :app-library:testDebugUnitTest :core-common:testDebugUnitTest` 通过。
- **构建与部署**：`./gradlew :app-library:assembleDebug` 构建成功，`adb install -r app-library-debug.apk` 覆盖安装保留数据。
- **手动验证场景**：
  1. 真机 OnePlus GM1910（Android 12）启动 ConiLibrary，进入分类索引 -> 选择「语言与文字」-> 选择《A Practical Guide to Go》-> 点击「开始阅读」：无崩溃，`mResumedActivity` 变为 `com.conimade.conireader/.ReaderActivity`，页面显示 `Chapter 4: Composite Types` 正文。
  2. `adb logcat -b crash` 无新的 `FATAL` 记录。
