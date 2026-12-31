# 问题记录：Android 打开新书时前几页为空白，需手动翻页才能看到封面/正文

## 作者
- DeepSeek（OpenCode Agent）

## 现象
- **环境**：Android 端 ConiReader / ConiLibrary 阅读器（`core-common` Compose + Rust `vplib-reader` 分页）。
- **操作步骤**：全新打开一本 EPUB（未读进度为 0），进入阅读页面。
- **预期结果**：直接定位到第一个有内容的页面（封面图或正文）。
- **实际结果**：前 1~2 页为空白页，第 3 页才是书籍封面；已读到后面章节的书不受影响。

## 根因
- **核心原因**：很多 EPUB 的 spine 开头带有空的封面页/扉页（`cover.xhtml`、`titlepage` 等），Rust 分页器对空块章节会生成一个无任何行的占位页。Android `LibraryViewModel.loadReaderDocument` 只按保存的 `(chapterIndex=0, charOffset=0)` 计算页码并直接展示，没有像 Windows 桌面端 `ReaderHud::open_book_inner` 那样跳过无内容章节，导致全新打开停在空白页。
- **代码定位**：`core-common/src/main/java/com/vplib/ui/library3d/LibraryViewModel.kt` 中 `loadReaderDocument` 的页码解析逻辑。
- **诊断佐证**：桌面端此前已针对同一现象在 `rust-core/crates/vplib-desktop-reader/src/ui/reader_hud.rs` 实现 `chapter_has_readable_content` 跳过空白前导章节（见 `problems/20261227-windows-reader-blank-first-page-no-paging.md`）；Android 侧缺少对应处理。

## 修复
- **修改方案**：在 Android 页码解析后增加可读页判定。若锚点计算出的页面没有可读内容（空块、仅分隔线、空白文本），优先向后查找第一个有文本/代码/表格/图片的页面，找不到再向前查找；若锚点页本身有内容则保持不变，确保已保存的阅读进度不被改写。
- **代码变更**：
  - `core-common/src/main/java/com/vplib/ui/library3d/LibraryViewModel.kt`：新增 `ReaderPage.hasReadableContent()` 与 `findReadableReaderPageIndex()`，并在 `loadReaderDocument` 中调用。
  - `core-common/src/test/java/com/vplib/ui/library3d/LibraryViewModelTest.kt`：新增 3 个回归测试，覆盖全新打开跳过前导空白页、已有阅读位置保持不变、末尾空白页回退到上一可读页。
- **边界处理**：仅调整会话内的初始展示页码，不修改数据库 Schema、不改变分页结果或 `chapterIndex/charOffset` 锚点契约；跳过后会话位置会随正常退出逻辑保存。

## 本机验证
- **自动化测试**：`.\gradlew.bat :core-common:testDebugUnitTest --tests "com.vplib.ui.library3d.LibraryViewModelTest"` 通过。
- **构建与部署**：仅执行 JVM 单元测试，未重新打包 APK。
- **手动验证场景**：
  1. 全新打开前导含空封面页的 EPUB，进入阅读即显示封面或正文，不再停在空白页。
  2. 重新打开已读至中间章节的书，仍停留在上次阅读位置。
