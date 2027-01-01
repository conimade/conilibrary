# 问题记录：Android 阅读器设置点击“外观”选项卡崩溃

## 作者
- DeepSeek V4.1 Flash（OpenCode AI Agent）

## 现象
- **环境**：Android 真机（Android ConiReader / ConiLibrary 共享 `ReaderContentScreen`）。
- **操作步骤**：进入阅读页 → 点击页面中央打开目录/设置面板 → 点击右上角齿轮进入“阅读设置” → 点击“外观”选项卡。
- **预期结果**：显示“外观设置（Aa）”面板（实时预览、快速预设、纸张颜色/文字颜色/纸张纹路三个子页签）。
- **实际结果**：应用崩溃退出；logcat 报 `java.lang.IllegalStateException: Horizontally scrollable component was measured with an infinity maximum width constraints, which is disallowed.`。

## 根因
- **核心原因**：`AppearanceBottomSheet` 中包裹三个子页签内容的容器 `Column` 使用了 `Modifier.horizontalScroll(...)`（误用为横向滚动），而其内部 `SwatchRow` 又是 `Row(Modifier.fillMaxWidth().horizontalScroll(...))`。横向滚动容器会向子节点传递 `maxWidth = Infinity`，导致嵌套的横向滚动组件在测量时触发 Compose 的无限宽度断言异常。同时外层容器本意是按垂直方向排布子页（`verticalArrangement = Arrangement.spacedBy(4.dp)`），使用横向滚动也不符合设计。
- **代码定位**：`core-common/src/main/java/com/vplib/ui/appearance/AppearanceBottomSheet.kt` 第 218-221 行 `Column(modifier = Modifier.fillMaxSize().horizontalScroll(rememberScrollState()), ...)`。
- **诊断佐证**：`adb logcat -b crash` 堆栈顶层为 `CheckScrollableContainerConstraintsKt.checkScrollableContainerConstraints` → `ScrollingLayoutNode.measure`，与嵌套 `horizontalScroll` 调用链一致。

## 修复
- **修改方案**：将该 `Column` 的 `horizontalScroll(rememberScrollState())` 改为 `verticalScroll(rememberScrollState())`，并补充 `androidx.compose.foundation.verticalScroll` 导入。
- **代码变更**：`core-common/src/main/java/com/vplib/ui/appearance/AppearanceBottomSheet.kt`。
- **边界处理**：仅调整 Compose 布局滚动方向，未改动外观配置持久化、FFI、数据库或同步逻辑；内部 `SwatchRow` 的横向滚动仍处于有界宽度上下文中，可正常左右滑动预设色。

## 本机验证
- **自动化测试**：`.\gradlew.bat :app-reader:assembleDebug :app-library:assembleDebug` 编译打包通过。
- **构建与部署**：已通过 `adb install -r` 安装至真机 `com.conimade.conireader` 与 `com.conimade.conilibrary`。
- **手动验证场景**：
  1. ConiReader 真机打开书籍 → 目录面板 → 齿轮 → 点击“外观”选项卡，正常显示外观设置面板，无崩溃日志。
  2. 继续切换“文字颜色”“纸张纹路”子页签，无崩溃。
