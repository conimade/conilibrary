# 问题记录：书架上英文书名书脊竖排方向不符合真实书脊习惯

## 现象
- **环境**：Android 端 L2 书架视图（Jetpack Compose）
- **操作步骤**：导入英文书名的图书，进入对应分类的 L2 书架查看书脊。
- **预期结果**：英文书名沿书脊从上到下竖排，整行英文顺时针旋转 90°，像真实英文书脊一样可以顺着书名阅读。
- **实际结果**：`L2ShelfScreen.kt` 的 `ShelfSpine` 对中英文统一逐字符竖排（`H`、`a`、`r`、`r`、`y` 每个字母单独占一行），英文单词被拆散，不便于识别。

## 根因
- **核心原因**：书脊标题区域无差别地使用逐字符 `Text` 垂直堆叠来模拟中文竖排，没有区分英文（拉丁字母）书名。
- **代码定位**：`app/src/main/java/com/vplib/ui/library3d/L2ShelfScreen.kt` 中的 `ShelfSpine` 标题渲染逻辑。
- **诊断佐证**：代码中 `val titleChars = book.title.take(12)` 后对每个字符循环渲染单字 `Text`。

## 修复
- **修改方案**：新增 `isEnglishSpineTitle(title)` 判定：标题包含拉丁字母且不含 CJK 汉字/假名/谚文时视为英文书名。英文书名用单行 `Text` 顺时针旋转 90°（`Modifier.rotate(90f)`）在标题槽内从上到下显示；中文及中英混排书名保持逐字堆叠竖排。
- **代码变更**：
  - `L2ShelfScreen.kt`：新增 `isEnglishSpineTitle`；`ShelfSpine` 中英文标题使用 `BoxWithConstraints` 绑定可用高度后用 `width(maxHeight).rotate(90f)` 渲染，并添加 `l2_book_title_rotated_<bookId>` 测试标签；英文标题时进度条仍固定底部。
  - 新增单元测试 `app/src/test/java/com/vplib/ui/library3d/SpineTitleOrientationTest.kt`。
- **边界处理**：中文、中英混排（如 “Python编程：从入门到实践”、“Kotlin 实战”）、纯数字/符号标题均走原有逐字竖排；英文标题最多取前 24 个字符并省略超出部分，且裁剪在书脊标题槽内不会溢出。

## 本机验证
- **自动化测试**：`.\gradlew.bat testDebugUnitTest --tests "com.vplib.ui.library3d.SpineTitleOrientationTest" --tests "com.vplib.ui.library3d.LibraryScreenTest"` — BUILD SUCCESSFUL，全部通过。
- **构建与部署**：Android 单元测试编译通过即可。
- **手动验证场景**：
  1. 英文书名（如 “Harry Potter”）在 L2 书脊中顺时针旋转 90° 从上到下显示。
  2. 中文书名（如 “活着”）保持逐字竖排不变。
  3. 中英混排书名（如 “Python编程：从入门到实践”）保持逐字竖排不变。
