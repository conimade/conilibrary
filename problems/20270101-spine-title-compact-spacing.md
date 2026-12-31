# 问题记录：Windows 与 Android 书架书脊标题字符间距过宽

## 作者
- DeepSeek（AI Coding Agent / OpenCode）

## 现象
- **环境**：Windows 桌面端 `vplib-desktop`（egui L2 书架）与 Android `core-common`（Compose `L2ShelfScreen`）。
- **操作步骤**：进入 L2 书架视图，查看中文竖排堆叠标题、旋转英文/中英混合标题以及进度百分比文字。
- **预期结果**：书脊上的文字应紧凑排列，充分利用狭窄书脊空间。
- **实际结果**：堆叠中文字符行高沿用了字体默认的宽松行距（Windows 约 1.2em，Android 为 9sp/8sp），旋转英文文字也带有字距，整体显得稀疏。

## 根因
- **核心原因**：两端的竖排书脊标题均按单字换行/逐字 `Text` 排列，未指定紧致的行高；旋转英文标题使用默认字距。
- **代码定位**：
  - Windows：`rust-core/crates/vplib-desktop/src/ui/l2_shelf.rs` 中 `layout_vertical_galley` 使用默认 `TextFormat` 行高，`draw_with_budget` 通过 `fonts.row_height` 取得行高；`fit_rotated_galley` 使用 `layout_no_wrap` 无字距调整。
  - Android：`core-common/src/main/java/com/vplib/ui/library3d/L2ShelfScreen.kt` 中 `ShelfSpine` 竖排字符 `lineHeight = 9.sp`（字号 8sp）、进度 `lineHeight = 6.5.sp`（字号 6sp），旋转标题未设置 `letterSpacing`。
- **诊断佐证**：对照两端渲染参数及 egui 默认字体行高行为确认间距来源。

## 修复
- **修改方案**：为两端书脊文字设置更紧凑的行高与轻微负字距。
- **代码变更**：
  - Windows `l2_shelf.rs`：新增 `SPINE_ROW_HEIGHT_FACTOR = 0.86` 与 `SPINE_ROTATED_TRACKING_FACTOR = -0.025`；`layout_vertical_galley` 设置 `TextFormat.line_height`；`row_height_for` 改用 `spine_line_height`；`fit_rotated_galley` 改用带负 `extra_letter_spacing` 的 `LayoutJob`。
  - Android `L2ShelfScreen.kt`：旋转标题 `lineHeight = 8.sp`、`letterSpacing = (-0.3).sp`；竖排标题 `lineHeight = 7.4.sp`；进度文字 `lineHeight = 5.6.sp`。
- **边界处理**：仅调整视觉排版参数，不改动数据模型与交互逻辑；Windows 缓存键仍按量化后的字号/范围复用，文本截断与居中逻辑保持不变。

## 本机验证
- **自动化测试**：
  - `cd rust-core && cargo test -p vplib-desktop-lib l2_shelf`：8 项全部通过。
  - `./gradlew.bat :core-common:compileDebugKotlin :core-common:testDebugUnitTest --tests "com.vplib.ui.library3d.*"`：构建与测试通过。
- **手动验证场景**：
  1. Windows L2 书架中文竖排标题行距收紧，标题整体更紧凑。
  2. Android L2 书架竖排标题、旋转英文标题与进度文字间距收紧。
  3. 长标题截断、书架切换、缩放拖动等交互不受影响。
