# 安卓阅读器平板横屏缺少双页对开视图且无法从文件管理器直接打开 EPUB


## 提出
- 当前由用户提出：安卓 App 在平板上需要支持横屏与双列视图；从安卓文件管理器打开 `.epub` 文件时希望直接进入阅读。


## 现象
- **环境**：Android 13+ 平板横屏；Android 文件管理器 / 下载应用通过 `ACTION_VIEW` 打开外部 EPUB。
- **复现步骤**：在平板横屏下用 ConiReader 打开一本书；或在文件管理器中点击一个 `.epub` 文件并选择 ConiReader。
- **预期结果**：横屏宽视口自动显示左右双页（双列）对开视图，并支持翻页与中缝阴影；外部 EPUB 被导入后直接打开阅读。
- **实际结果**：阅读页始终为单列单页；文件管理器打开时因 Intent 过滤仅覆盖部分 MIME、且 `ReaderActivity` 仅处理带 `book_id` 的内部共享书籍，未导入外部 URI，最终停留在最近阅读列表而无法直接阅读；旋转时 Activity 重建也会丢失当前阅读会话。


## 原因
- **问题原理**：`ReaderContentScreen` 未按宽高比分支渲染双页，也没有把分页宽度减半；`ReaderActivity.prepareSharedBook` 对无 `book_id` 的 `ACTION_VIEW` 直接返回 `null`，未调用 `BookImporter` 导入外部 URI；Manifest 的 VIEW 过滤缺少 `application/octet-stream`、PDF/通用文件路径等匹配，且两个 Activity 未声明 `configChanges`，旋转会重建并丢失 Compose/ViewModel 状态。
- **代码定位**：`core-common/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt`、`app-reader/src/main/java/com/conimade/conireader/ReaderActivity.kt`、`app-reader/src/main/AndroidManifest.xml`、`app-library/src/main/AndroidManifest.xml`。
- **推理验证**：原有 `ReaderContentScreen` 仅有单页 `Column` 渲染路径；`ReaderActivity` 的 `prepareSharedBook` 在 `extractBookId` 返回 `null` 时提前退出；Manifest 的 `<intent-filter>` 将 scheme 与 mimeType 混合且只声明了 epub/text。

## 修复
- **修改方案**：
  1. `ReaderContentScreen` 读取 `LocalConfiguration` 的宽高比，`width / height >= 1.25` 时自动进入双页模式：分页请求宽度按半屏计算，渲染层左右并排显示偶/奇两页，中间绘制书脊装订线渐变阴影；翻页/滑动/按钮每次跨 2 页，页码指示显示页范围，长按划词按左右半屏分别命中对应页的坐标注册表。竖屏仍保持单页。
  2. `ReaderActivity` 在后台 IO 协程中对 `ACTION_VIEW` / `ACTION_OPEN_BOOK` 传入且不在本地库中的外部 URI 调用 `BookImporter.importUris(..., takePersistablePermission = false)` 导入到私有书库，若命中重复书籍则按 `contentHash` 复用已有 `bookId`，随后直接打开该书；同时保留内部共享书籍复制逻辑。
  3. Manifest 扩展文件打开能力：支持 `content://` 的 `application/epub+zip`、`application/octet-stream`、`application/pdf`、`text/plain` 等 MIME，以及 `file://` 的 `.epub/.txt/.pdf` 路径匹配；两个 Activity 增加 `resizeableActivity` 与 `configChanges="orientation|screenSize|screenLayout|smallestScreenSize|keyboardHidden"`，横竖屏切换不再重建 Activity、保留阅读会话，分页变化通过现有锚点重排保持当前位置。
  4. 新增 Robolectric 测试验证横屏双页渲染、双页指示与一次翻两页。
- **改动文件**：
  - `core-common/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt`
  - `app-reader/src/main/java/com/conimade/conireader/ReaderActivity.kt`
  - `app-reader/src/main/AndroidManifest.xml`、`app-library/src/main/AndroidManifest.xml`
  - `core-common/src/test/java/com/vplib/ui/reader/ReaderContentScreenTest.kt`
- **边界处理**：未修改数据库 Schema 与文件存储格式；外部导入沿用既有原子写入与内容哈希去重；双页最后一页不足两页时仅渲染左页并禁用越界翻页；竖屏原有测试与页码断言保持不变。

## 回归验证
- **自动化测试**：
  - `.\gradlew.bat :app-reader:assembleDebug :app-library:assembleDebug :core-common:testDebugUnitTest --offline -q`：双 APK 构建与 core-common 全量单测通过。
  - `.\gradlew.bat :core-common:testDebugUnitTest --offline -q --tests "com.vplib.ui.reader.ReaderContentScreenTest"`：10 项测试通过（含新增横屏双页用例）。
- **编译与部署**：debug APK 成功产出。
- **手动验证建议**：
  1. 平板横屏打开书籍，确认左右双列显示、中缝阴影与双页翻页，旋转回竖屏恢复单页且位置不跳变。
  2. 在文件管理器点击 `.epub` 并选择 ConiReader，确认自动导入并直接进入正文排版页。
  3. 重复打开同一 EPUB，确认复用已有书籍并直接打开。
