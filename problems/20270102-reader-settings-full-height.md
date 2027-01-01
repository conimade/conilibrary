# 问题记录：Windows 与 Android 阅读设置页高度未铺满可见视图区域

## 现象
- 操作步骤：在 Windows（ConiReader）或 Android 阅读页打开“阅读设置”面板。
- 问题：设置面板高度仅由内容撑开（或沿用目录面板约 62% 高度），上下留有大片空白，未铺满可见视口。

## 原因
- Windows：`rust-core/crates/vplib-desktop-reader/src/ui/reader_hud.rs` 中目录与设置共用同一个 `egui::Area`，设置分支未设置面板高度，沿用内容自适应高度，且锚点为 `RIGHT_CENTER`。
- Android：`core-common/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt` 中底部面板 `Column` 仅设置 `fillMaxWidth` 并带底部内边距/系统栏内边距，高度随内容自适应。

## 修复
- Windows：设置页可见时将面板锚点切换为 `RIGHT_TOP`，按视口高度扣除边框内边距设置 `min_height`/`max_height`，使面板从顶部到底部铺满可视区域；字体列表高度同步按满屏高度计算。目录索引页保持原有浮动面板形态。
- Android：`showSettingsPage` 为 true 时给面板 `Column` 增加 `fillMaxHeight()` 并移除底部 `30.dp` 与导航栏内边距，使设置页顶部到底部铺满可见视口；目录索引页保持原有底部弹层形态。

## 影响范围
- 仅调整设置页面板布局尺寸，不涉及持久化、数据库或业务数据。
- 已验证：`cargo check -p vplib-desktop-reader`、`:core-common:compileDebugKotlin` 通过（未执行真实 GUI / 真机目视验证）。
