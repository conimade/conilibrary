# 问题记录：Windows 阅读设置菜单与 Android 外观设置深色低对比，看不清

## 作者
- Freebuff

## 现象
- **环境**：Windows 11 ConiReader 桌面端；Android ConiReader 外观设置。
- **操作步骤**：阅读页打开“阅读设置”（Windows）或“外观设置（Aa）”（Android）。
- **预期结果**：设置面板文字清晰可读，与浅色阅读纸张协调。
- **实际结果**：面板为深棕色半透明背景配浅米色文字，按钮、标签与背景对比低，文字难以辨认。

## 根因
- **核心原因**：Windows `vplib-desktop-reader` 阅读工具栏、目录/设置面板、外观面板、划词工具条、提示条与批注窗口硬编码深棕半透明底色；Android ConiReader `AppearanceBottomSheet` 同样使用深棕配色。
- **代码定位**：`rust-core/crates/vplib-desktop-reader/src/ui/reader_hud.rs`、`.../ui/appearance_panel.rs`、`app-reader/src/main/java/com/conimade/conireader/ui/settings/AppearanceBottomSheet.kt`。Android ConiLibrary 阅读设置 `ReaderContentScreen.kt` 已是浅羊皮纸配色。
- **诊断佐证**：截图显示深色半透明面板叠加正文，文字与按钮难以分辨。

## 修复
- **修改方案**：统一改为浅羊皮纸亮色系：面板底 `#FBF3E4`、按钮 `#EFE2CC`、选中 `#EAD9BC`、正文 `#2B2118`、强调 `#7A5230`。
- **代码变更**：上述三个文件替换面板、按钮、文字、边框与对比度提示条颜色。
- **边界处理**：仅改 UI 颜色，不改动任何设置持久化、数据库或同步逻辑；测试标记与文本保持不变。

## 本机验证
- **自动化测试**：`cargo check -p vplib-desktop-reader` 与 `cargo test -p vplib-desktop-reader appearance_panel` 通过（4 passed）；`./gradlew :app-reader:compileDebugKotlin` 编译通过。
- **构建与部署**：未打包安装包。
- **手动验证场景**：
  1. Windows 阅读设置面板亮色观感（未启动 GUI 目视验证）。
  2. Android ConiReader 外观设置页亮色观感（未在真机目视验证）。
