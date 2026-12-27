# 问题记录：书架视图英文及中英混排书名书脊方向不符合真实书脊习惯

## 现象
- **环境**：Windows 桌面端（winit + egui）与 Android 端 L2 书架视图。
- **操作步骤**：导入英文书名（如 “A Practical Guide to Go”、“Learn Rust the Hard Way”）以及中英混排书名（如 “Python编程：从入门到实践”、“Kotlin 实战”）的图书，进入对应分类的书架视图看书脊。
- **预期结果**：纯中文书名沿书脊逐字竖排；英文书名和中英混排书名整行顺时针旋转 90°，沿书脊从上到下可连续阅读。
- **实际结果**：桌面端 `ui/l2_shelf.rs` 对所有书名统一逐字符堆叠，英文单词被拆成单个字母竖排；Android 端此前只旋转纯英文书名，中英混排书名仍是逐字竖排。

## 根因
- **核心原因**：书脊标题绘制没有按语言选择排版方向。桌面端未区分纯中文与含拉丁字母的标题；Android 端 `isEnglishSpineTitle` 遇到任意 CJK 字符即返回 `false`，把中英混排标题排除在旋转逻辑之外。
- **代码定位**：
  - `rust-core/crates/vplib-desktop/src/ui/l2_shelf.rs`：`draw` 中书脊标题循环逐字符调用 `painter.text`。
  - `app/src/main/java/com/vplib/ui/library3d/L2ShelfScreen.kt`：`isEnglishSpineTitle` 与 `ShelfSpine` 标题分支。
- **诊断佐证**：桌面端截图显示书脊上英文字母逐字竖排（如 `A p r a c t i c a l...`）；Android 单测 `SpineTitleOrientationTest` 此前断言中英混排标题不旋转。

## 修复
- **修改方案**：统一判定规则：标题含任意非 CJK 字母（英文或中英混排）时整行顺时针旋转 90° 沿书脊自上而下显示；纯中文、纯数字/符号标题保持逐字竖排。
- **代码变更**：
  - `rust-core/crates/vplib-desktop/src/ui/l2_shelf.rs`：
    - 新增 `spine_title_rotates(title)`：标题含非 CJK 字母（`char::is_alphabetic() && !is_cjk_char()`）即旋转，覆盖英文与中英混排；纯中文及纯数字/符号返回 `false`。
    - 新增 `draw_spine_title`、`fit_rotated_galley`、`rotated_text_shape`：旋转标题用单行 `layout_no_wrap` 排版，按书脊可用长度截断并追加省略号，通过 `TextShape::with_angle(FRAC_PI_2)` 顺时针旋转 90°，按 `galley.mesh_bounds` 居中于书脊并裁剪在书脊矩形内；纯中文分支保留原逐字堆叠逻辑。
    - 新增单测 `spine_title_orientation_follows_language` 与 `rotated_english_spine_title_runs_top_to_bottom_inside_spine`。
  - `app/src/main/java/com/vplib/ui/library3d/L2ShelfScreen.kt`：`isEnglishSpineTitle` 改为 `isRotatedSpineTitle`（`title.any { it.isLetter() && !isCjkChar(it) }`），`ShelfSpine` 中英混排标题也走旋转 90° 分支。
  - `app/src/test/java/com/vplib/ui/library3d/SpineTitleOrientationTest.kt`：更新断言，中英混排标题（`Python编程：从入门到实践`、`Kotlin 实战`）需要旋转；纯中文、纯数字、空字符串不旋转。
- **边界处理**：不涉及数据库、持久化格式或用户文件；纯数字/符号标题保持原竖排行为；旋转标题截断到书脊可用高度并裁剪在书脊内，不会溢出到相邻书脊；缺少 CJK 字体时英文标题仍用默认字体正常显示。

## 本机验证
- **自动化测试**：
  - `cd rust-core && cargo test -p vplib-desktop l2_shelf` — 5 passed，0 failed。
  - `./gradlew.bat testDebugUnitTest --tests "com.vplib.ui.library3d.SpineTitleOrientationTest"` — BUILD SUCCESSFUL。
- **构建与部署**：通过上述测试编译桌面端与 Android 单测源码；未重新打包运行 GUI。
- **手动验证场景**：
  1. 桌面端书架视图中英文书名（如 “A Practical Guide to Go”）沿书脊顺时针旋转 90°，自上而下可连续阅读。
  2. 桌面端书架视图中中英混排书名（如 “Python编程：从入门到实践”）同样旋转 90° 显示。
  3. 桌面端书架视图中纯中文书名（如 “黑暗物质三部曲”）保持逐字竖排不变。
  4. Android 端 L2 书架视图中英文与中英混排书名均旋转 90°，纯中文保持逐字竖排。
