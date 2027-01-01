# 问题记录：点击图书分类索引中的分类名仅筛选图书，未直接跳转到对应书架

## 作者
- DeepSeek (V4.1 Flash)

## 现象
- **环境**：Android 端 ConiLibrary 2.2.0（`com.conimade.conilibrary`）。
- **操作步骤**：在 L1 首页点击右下角“图书分类索引”面板，点击任意分类行。
- **预期结果**：关闭索引面板并直接进入该分类对应的 L2 书架（顶部显示该分类名称）。
- **实际结果**：面板内展开该分类的筛选卡片，需要再点击书籍才会跳转；且并未进入对应分类书架。

## 根因
- **核心原因**：`CategoryIndexSheet` 的分类行原本实现为“切换本地筛选状态”，而 `LibraryScreen` 的回调只打印日志，没有调用已有的 `openShelfCategory(categoryId)`。
- **代码定位**：
  - `core-common/src/main/java/com/vplib/ui/library3d/CategoryIndexSheet.kt` 的 `selectedCategoryId` / `filteredBooks` 分支与 `category_row_*` 点击逻辑。
  - `core-common/src/main/java/com/vplib/ui/library3d/LibraryScreen.kt` 中 `CategoryIndexSheet` 的 `onCategorySelected` 回调。

## 修复
- **修改方案**：将分类行点击改为直接跳转分类书架。
- **代码变更**：
  - `CategoryIndexSheet.kt`：移除本地筛选卡片与 `filteredBooks` 状态，分类行点击直接回调 `onCategorySelected?.invoke(category.id)`；`onBookSelected` 参数不再需要，一并移除。
  - `LibraryScreen.kt`：`CategoryIndexSheet` 接线改为 `onCategorySelected = { categoryId -> openShelfCategory(categoryId) }`，关闭面板并切换到 L2 对应分类书架。
  - `LibraryScreenTest.kt`：更新测试为 `categoryIndexShows21StatsAndJumpsToCategoryShelf`，验证点击分类行后索引面板关闭、进入 L2 且标题含“计算机与互联网”、`onShelfCategoryChanged` 收到 13。
- **边界处理**：保留 21 类统计与藏书数量显示；索引面板关闭逻辑不变；不影响点击书架/书脊的既有导航。

## 本机验证
- **自动化测试**：`./gradlew :core-common:testDebugUnitTest --tests "com.vplib.ui.library3d.LibraryScreenTest" --tests "com.vplib.ui.reader.ReaderContentScreenTest"` 通过（LibraryScreenTest 6/6）。
- **构建与部署**：`build.cmd 3`（`tools/build_gui.ps1 -Choice 3` 与 `scripts/build-v2.ps1 -Choice 3`）构建双 APK 成功，并安装到已连接 Android 设备验证启动。
- **手动验证场景**：
  1. L1 首页 21 个分类书脊/分类牌显示正常。
  2. 点击分类索引中的分类名后跳转行为由 Compose 单元测试覆盖验证。
