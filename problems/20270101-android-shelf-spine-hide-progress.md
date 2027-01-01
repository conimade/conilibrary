# 书架页面书脊不再显示阅读进度（Android / Windows 核查）

## 提出
- **提问人**：用户
- **任务**：`TASKS.md`：Android Library app 书架页面，书的侧封，不用显示阅读进度。

## 现象
- **环境**：ConiLibrary V2.2 Android（Compose `L2ShelfScreen`）与 Windows（egui `ui/l2_shelf.rs`）
- **复现步骤**：
  1. 打开 ConiLibrary，进入任意分类的 L2 书架页面。
  2. 观察书架上每本书的书脊（侧封）底部。
- **预期结果**：书脊只展示标题、装饰条与书签丝带，不展示阅读进度百分比。
- **实际结果**：Android 书脊底部用竖排小字绘制了 `0%~100%` 的阅读进度，并且无障碍描述中也包含「进度 xx%」；Windows 书脊已只展示标题，无进度显示。

## 原因
- **根因**：`ShelfSpine` 为了让书脊看起来信息更丰富，额外计算了 `progressPct`/`progressChars` 并在标题下方以竖排 `Text` 渲染，同时写入 `contentDescription`。
- **代码定位**：`core-common/src/main/java/com/vplib/ui/library3d/L2ShelfScreen.kt` 的 `ShelfSpine` 函数（`progressPct = book.progress.roundToInt()...`、`for (ch in progressChars)`）。Windows 端 `rust-core/crates/vplib-desktop/src/ui/l2_shelf.rs` 仅绘制书脊标题与高亮，无进度渲染。
- **核查验证**：搜索桌面端 `l2_shelf.rs` / `ui_overlay.rs` 未发现任何 `progress` 或百分比绘制，Windows 端已满足要求。

## 修复
- **修复方案**：移除 Android 书脊上的进度百分比文字与无障碍描述中的进度字段；保留书签/已读完丝带与标题排版逻辑不变。
- **改动文件**：
  - `core-common/src/main/java/com/vplib/ui/library3d/L2ShelfScreen.kt`：删除 `progressPct`、`progressChars` 及书脊底部竖排进度文本块；`contentDescription` 仅保留书名、作者与书签信息；同步更新函数注释。
- **边界处理**：不修改数据库、进度字段及同步逻辑；`BookDetailBottomSheet` 等详情页仍保留阅读进度展示；书签丝带与拖拽换位行为不受影响。

## 验证
- **自动化验证**：
  - `./gradlew.bat :core-common:compileDebugKotlin` 通过（主代码编译成功）。
  - `./gradlew.bat :core-common:testDebugUnitTest` 因既有测试桩 `LibraryViewModelTest.FakeRuntime` / `SyncUiTest.FakeRuntime` 缺少 `applyRemoteReaderAppearance` 实现导致编译失败，与本次改动无关。
- **手动验证**：未在真机运行；建议构建 APK 后进入 L2 书架确认书脊无百分比文字且书签丝带正常。
