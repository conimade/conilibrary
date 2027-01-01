# 问题记录：阅读设置页各子页面高度未撑满全屏设置面板

## 作者
- DeepSeek (V4.1 Flash)

## 现象
- **环境**：Android / Windows 共享 UI（`core-common`）阅读设置页。
- **操作步骤**：阅读页点击中间呼出目录，点击齿轮进入“阅读设置”，切换“排版 / 字体 / 导入字体 / 代码显示 / 外观”标签。
- **预期结果**：各子页面容器高度撑满设置面板剩余的全部高度。
- **实际结果**：外层设置面板虽然已 `fillMaxHeight`，但内部子页面内容按自身高度包裹，下方留出大块空白，未铺满面板。

## 根因
- **核心原因**：上一轮修复只给设置面板外层 `Column` 加了 `fillMaxHeight()`，各子页面分支仍是普通内容高度；`FONT` 子页字体列表还固定 `heightIn(max = 260.dp)`，`APPEARANCE` 子页固定 `height(520.dp)`。同时外层在设置页状态下仍带 `verticalScroll`，与内部 `weight` 布局冲突。
- **代码定位**：`core-common/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt` 设置面板 `Column`（`showSettingsPage` 分支）与 `when (settingsPage)` 各分支。

## 修复
- **修改方案**：设置页打开时外层不再整体滚动，各子页面统一使用 `weight(1f)` 占满面板剩余高度，并各自内部滚动。
- **代码变更**：
  - 外层设置面板 `Column`：仅在非设置页时附加 `verticalScroll`。
  - `TYPOGRAPHY`、`IMPORT_FONT`、`CODE`：内容包入 `Modifier.weight(1f).fillMaxWidth().verticalScroll(...)` 的 `Column`。
  - `FONT`：外层 `weight(1f)`，字体列表改用 `weight(1f).verticalScroll(...)`，移除固定 `heightIn(max = 260.dp)`。
  - `APPEARANCE`：容器由 `height(520.dp)` 改为 `weight(1f).fillMaxWidth()`，`AppearanceBottomSheet` 使用 `fillMaxSize()`。
  - 各子页面增加 `testTag`（`reader_settings_page_*`）便于测试。
  - `ReaderContentScreenTest.kt` 新增 `settingsSubPagesFillFullSettingsPanelHeight`，断言每个标签页容器高度至少占面板一半且底部到达面板底部内边距。
- **边界处理**：目录索引页仍保留原有底部药丸形态和滚动行为；设置页高度适配 Android 与 Windows 共享 Compose UI。

## 本机验证
- **自动化测试**：`./gradlew :core-common:testDebugUnitTest --tests "com.vplib.ui.library3d.LibraryScreenTest" --tests "com.vplib.ui.reader.ReaderContentScreenTest"` 通过（ReaderContentScreenTest 12/12）。
- **构建与部署**：`build.cmd 3` 构建 Android 双 APK 成功并安装到设备。
