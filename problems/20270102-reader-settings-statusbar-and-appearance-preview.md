# 问题记录：阅读设置页顶部被状态栏遮挡且外观页预览过高

## 作者
- DeepSeek (V4.1 Flash)

## 现象
- **环境**：Android ConiReader（`com.conimade.conireader`），阅读页设置面板。
- **操作步骤**：阅读页点击中间呼出目录索引 → 点击齿轮进入“阅读设置” → 切换到“外观” → 切换到“纸张纹路”。
- **预期结果**：
  1. 阅读设置页顶部标题“目录 / 阅读设置 / 完成”完整可见，不被系统状态栏遮挡；状态栏在设置页内隐藏。
  2. 外观页上方实时预览区占用空间较小，下方纸张/文字颜色或纸张纹路的全部选项与两个滑块无需滚动即可完整展示。
- **实际结果**：
  1. 设置页为全屏面板，但进入目录/设置时系统状态栏仍显示，顶部标题与状态栏重叠被盖住。
  2. 外观页预览区占 56% 高度，下方设置区仅 44%，纸张纹路第二行与纹路强度/大小滑块被裁切，需要滚动。

## 根因
- **核心原因 1**：状态栏显隐只跟随 `showMenu`，打开设置子页（`showSettingsPage = true`）后仍显示系统栏；设置页容器作为全屏 Bottom Sheet 未处理状态栏/导航栏 inset。
- **核心原因 2**：`AppearanceBottomSheet` 内部布局固定为预览 `weight(0.56f)`、设置面板 `weight(0.44f)`，未按设置页的实际控件高度分配空间。
- **代码定位**：
  - `core-common/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt`：`LaunchedEffect(showMenu, ...)` 与设置面板 `Column` modifier。
  - `core-common/src/main/java/com/vplib/ui/appearance/AppearanceBottomSheet.kt`：预览 `Box` 与 `Surface` 的 `weight`。

## 修复
- **修改方案**：
  1. 阅读设置子页打开时隐藏系统栏，并为设置面板补充 `statusBarsPadding()` + `navigationBarsPadding()` 以在系统栏临时滑出时仍不遮挡标题；返回目录索引页时恢复显示状态栏。
  2. 压缩外观预览区，将空间优先让给下方设置控件。
- **代码变更**：
  - `ReaderContentScreen.kt`：
    - 将 `showSettingsPage` 状态声明移到状态栏 `LaunchedEffect` 之前；状态栏可见条件改为 `showMenu && !showSettingsPage`。
    - 设置页 `Column` 在 `fillMaxHeight()` 后附加 `statusBarsPadding().navigationBarsPadding()`。
  - `AppearanceBottomSheet.kt`：
    - 预览区 `weight(0.56f)` → `weight(0.26f)`，设置区 `weight(0.44f)` → `weight(0.74f)`。
    - 为预览区与设置区添加 `appearance_preview` / `appearance_controls` 测试标签。
  - `ReaderContentScreenTest.kt`：在 `settingsSubPagesFillFullSettingsPanelHeight` 中补充断言，外观页预览高度不超过面板 35%，设置控件区不少于面板 65%。
- **边界处理**：索引面板保持原底部弹出形态与滚动；窗口临时滑出系统栏时通过 inset padding 仍可保证标题可见；外观页各 Tab 内容仍保留 `verticalScroll` 兼容极小屏幕。

## 本机验证
- **自动化测试**：`./gradlew :core-common:testDebugUnitTest --tests "com.vplib.ui.reader.ReaderContentScreenTest"` 通过。
- **构建与部署**：`build.cmd 3` 构建 Android 双 APK 成功，`adb install -r` 安装到设备 `7e04e251`。
- **真机验证结果**：
  1. 阅读设置页顶部“目录 / 阅读设置 / 完成”完整显示，系统状态栏隐藏；返回目录索引页时状态栏恢复。
  2. 外观页预览区高度约 26%，纸张纹路 2×3 全部纹路卡片及“纹路强度 / 纹路大小”两个滑块同屏完整展示，无需滚动。
