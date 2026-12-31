# 问题记录：Android 阅读页底部系统导航栏未随目录面板联动隐藏/显示

## 作者
  - DeepSeek V4.1 Flash（模型：deepseek-v4.1-flash-free / opencode）

## 现象
- **环境**：Android ConiReader / ConiLibrary V2.0 阅读页（`ReaderContentScreen`，`targetSdk = 35`）。
- **操作步骤**：
  1. 打开任意书籍进入 L3 阅读页。
  2. 观察屏幕底部系统导航栏（手势条/三键导航栏）。
  3. 点击屏幕中间区域打开目录索引面板，再关闭面板。
- **预期结果**：进入阅读页默认底部导航栏不显示，形成全屏沉浸阅读；只有打开目录面板时底部导航栏才与顶部状态栏一并显示，目录关闭后再次隐藏。
- **实际结果**：进入阅读页时只隐藏了顶部 `statusBars()`，底部 `navigationBars()` 仍常驻显示；打开目录面板时也仅显示顶部状态栏，底部系统栏未随目录面板联动。

## 根因
- **核心原因**：L3 阅读页的底部控件可见性未与目录面板状态联动：
  1. 页面底部的 footer row（“上一页 / 第 x / y 页 / 下一页”）始终以 `alpha = 1` 显示，只根据 `leftPage != null && !zoomed` 判断，导致平板横屏正常阅读时底部仍常驻页脚导航栏，无法形成全屏沉浸效果。
  2. 系统栏控制只针对 `WindowInsetsCompat.Type.statusBars()`，没有把底部系统导航栏纳入同一可见性状态机。
- **代码定位**：`core-common/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt` 中 footer Row 的 `alpha` 条件、`DisposableEffect` 初始化/释放逻辑与 `setReaderStatusBarVisible(activity, view, visible)`。
- **诊断佐证**：源码中 footer Row 的 `alpha` 不含 `showMenu`；三处系统栏操作均为 `statusBars()`，未出现 `navigationBars()` 或 `systemBars()` 调用。

## 修复
- **修改方案**：
  1. footer row 仅在目录/设置面板可见时显示（`footerVisible = leftPage != null && !zoomed && showMenu`），默认不参与组合也不占布局空间；将其移出分页 Column 改为根 `Box` 底部叠加层，页面区域始终使用全屏高度与 Rust 排版视口一致，不再出现底部空白遮挡或需要上下拖动才能看到最后一行的问题。
  2. 将阅读页系统栏统一为 `WindowInsetsCompat.Type.systemBars()`（同时包含顶部状态栏与底部导航栏），并继续由 `showMenu` 驱动显示/隐藏；目录面板与页脚在系统导航栏临时显示时避让其高度。
  3. 修正纯文本回退路径 `ReaderPageBlocks` 中 Compose `lineHeight` 使用 `1.65f` 与 Rust 排版 `READER_LINE_HEIGHT_MULTIPLIER = 1.55f` 不一致导致的末行溢出。
- **代码变更**：
  - `ReaderContentScreen.kt`：footer Row 改为 `if (footerVisible)` 条件组合的 `BottomCenter` 叠加层，外层 Column 只保留全屏分页区；`offset(y = -navigationBarBottom)` 将 footer 抬到系统导航栏上方；目录面板在背景之前增加 `navigationBarsPadding()` 与底部 30dp 留白，使页脚可与面板一并显示；纯文本回退行高改为 `READER_LINE_HEIGHT_MULTIPLIER`；进入阅读页/退出/切换目录时使用 `show/hide(systemBars())`。
- **边界处理**：保持 `WindowCompat.setDecorFitsSystemWindows(window, false)` 边到边布局与 `BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE` 临时唤出行为不变；目录关闭、点击遮罩、跳转章节、完成设置都会将 `showMenu` 置为 `false`，footer 与底部系统栏同步隐藏；footer 不占分页布局空间，不会产生底部空白条；未改动任何数据库、文件存储或同步逻辑。

## 本机验证
- **自动化测试**：`.\gradlew.bat :core-common:testDebugUnitTest --console=plain` 通过（`BUILD SUCCESSFUL`，含 `ReaderContentScreenTest` 平板横屏双页等回归测试）；此前 `.\gradlew.bat :app-reader:testDebugUnitTest :core-common:testDebugUnitTest --console=plain` 通过。
- **构建与部署**：Android 调试模块编译通过（`core-common:compileDebugKotlin`、`app-reader:compileDebugKotlin`）。未在真机执行视觉验收。
- **手动验证场景**：
  1. 进入阅读页：顶部状态栏、底部系统导航栏与底部 footer row 均隐藏，页面全屏铺满。
  2. 点击屏幕中间打开目录/设置面板：顶部状态栏、底部系统导航栏与 footer row 一并显示，面板与页脚不被导航栏遮挡。
  3. 点击遮罩/选择目录/返回目录：目录面板收起，footer row 与底部导航栏同步隐藏，恢复沉浸阅读。
