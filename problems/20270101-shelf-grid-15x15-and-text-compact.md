# 问题记录：安卓书架歪斜 + 书架改为 15×15（每格 20 本）+ 侧封文字更紧凑

## 现象
1. 安卓 L2 书架绘制不规范，整排书架歪七竖八。
2. 侧封文字不够紧凑，字号偏大。
3. 需求：Windows 与安卓书架统一为 15 列 × 15 层，每个格子可放 20 本书。

## 原因
- 安卓 `L2ShelfScreen.kt` 给每个书架单元加了 `rotationY = (unit - 2) * -6f` 的 3D 偏转，给整个书架加了 `rotationX = 6f / 1.5f` 的倾斜，书脊还额外带 `rotationY`，导致格子不再端正。
- 侧封字号与行距偏大（Windows `spine_font_size = width * 0.58`、行高 0.86em、英文 tracking -0.025；安卓固定 8sp / 7.4sp 行高）。
- 书架网格仍为 5 列 × 6 层（30 格），每格未限制书数。

## 修复
- Android `L2ShelfScreen.kt`：移除书架平面 `rotationX`、每单元 `rotationY` 与书脊 `rotationY`，改为笔直水平网格；`SHELF_UNITS = 15`、`SHELF_TIERS = 15`、`BOOKS_PER_CELL = 20`；书脊宽度按格子宽度的比例计算（20 本可排满一格），字号随书脊宽度取 0.50 倍，行高 0.78em，英文标题字距 -0.045em；标题栏显示“15列 × 15层”。
- Windows `vplib-scene/src/l2_shelf.rs`：`L2_SHELF_COLUMNS = 15`、`L2_SHELF_TIERS = 15`、`BOOKS_PER_CELL = 20`；单元格按数量容纳最多 20 本，超出格宽时按比例缩放书脊宽度，保持点选命中。
- Windows `vplib-desktop/src/ui/l2_shelf.rs`：字号系数 0.58 → 0.50，行高 0.86 → 0.78，英文 tracking -0.025 → -0.045。
- `vplib-renderer/src/mesh.rs`：`SHELF_COLUMNS = 15`、`SHELF_ROWS = 15`。
- 槽位容量两端同步：`shelf_slot` 范围 0..224（225 格）；导入槽位分配器（Android `BookImporter.kt` / Windows `importer/mod.rs`）按每格 20 本计算格位；Android `LibraryShelfLayout.SHELF_SLOT_CAPACITY = 225` 且单格最多 20 本。
- 同步更新相关单元测试期望值。

## 补充（2027-01-02）：竖排书脊文字紧凑化 + 允许缩小到 1/4
- 竖排文字：Windows `l2_shelf.rs` 行高系数 0.72，按 `(spine.height() - font_size * 0.45) / row_height` 计算最多字符数，截断加 `…`，标题在书脊内垂直居中；Android `L2ShelfScreen.kt` 行高 0.74em，按可用高度计算最多字符数并加 `…`，外层 `contentAlignment = Center` 垂直居中，书脊上下 padding 1dp。
- 缩小范围：Android `MIN_ZOOM = 0.25f`（1/4 大小），Windows `L2_MIN_ZOOM = 0.25`（1/4 大小，最大仍为 8x）。Android 缩放轴心改为书架左上角 `TransformOrigin(0f, 0f)`，`contentCenter = Offset.Zero`，缩小时书架仍停在视图左上角，不会跑出屏幕；缩小状态提示“已缩小 x.xx x”，复位按钮在放大或缩小时都可用。
- 验证：`cargo test -p vplib-desktop-lib --bin ConiLibrary l2_shelf`、`./gradlew.bat :core-common:testDebugUnitTest :app-library:compileDebugKotlin`。

## 验证
- `cargo test -p vplib-scene --lib l2_shelf`：6 passed。
- `cargo test -p vplib-renderer --lib mesh`：3 passed。
- `cargo test -p vplib-desktop-lib --bin ConiLibrary l2_shelf`：9 passed；`move_book_to_slot`：1 passed。
- `./gradlew.bat :core-common:testDebugUnitTest :app-library:compileDebugKotlin`：通过。
- 未在真机/桌面窗口目视验证书架显示效果。
