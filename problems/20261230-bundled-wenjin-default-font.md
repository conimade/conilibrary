# 问题记录：Windows/Android 应用未携带 `fonts/` 目录字体且默认字体未统一

## 作者
- DeepSeek（V4.1 Flash）

## 现象
- **环境**：Windows 桌面端 ConiLibrary / ConiReader V2.0，Android 端 ConiLibrary / ConiReader V2.0。
- **操作步骤**：执行 Windows 构建并安装双组件，或安装 Android 双 APK 后打开应用与 EPUB/TXT 阅读页。
- **预期结果**：两端应用随安装包携带仓库根 `fonts/` 下的文津宋体（P0/P2/P3），并将其作为界面、阅读与书脊默认字体。
- **实际结果**：字体仅存在于源码仓库根目录，Windows 安装包只打包 `assets/`，Android 共享 assets 也只有 `assets/`，因此运行时只能扫描系统字体；Android 阅读器默认字体为 `system:default`，Windows 各界面默认回退到系统 CJK 字体。

## 根因
- **核心原因**：根 `fonts/` 未接入 Windows staging 与 Android 共享 assets 打包链路；桌面 egui/cosmic-text/书脊栅格化及 Android Compose 阅读器只实现了系统字体加载或导入字体，缺少“内置字体优先、系统字体兜底”的默认字体解析逻辑。
- **代码定位**：
  - `scripts/build-v2.ps1` 的 `Stage-CommonAssets` 只复制根 `assets/`，未复制根 `fonts/`。
  - `rust-core/crates/vplib-reader/src/assets.rs` 无内置文津宋体资源常量与加载函数；`layout.rs::configure_system_fonts` 只加载内置等宽字体与系统 CJK 字体。
  - `rust-core/crates/vplib-desktop/src/ui_overlay.rs`、`rust-core/crates/vplib-desktop-reader/src/main.rs` 的 `install_system_cjk_font` 仅加载系统 CJK 字体。
  - `rust-core/crates/vplib-renderer/src/atlas.rs` 的 `SpineFont::load_system_chinese_font` 只扫描系统字体路径。
  - `core-common/build.gradle.kts` 未将根 `fonts/` 加入共享 assets；`ReaderFontStore.BUILTIN_FONTS` 首位为 `system:default`；`ReaderContentScreen::resolveReaderFontFamily` 仅支持系统字体与导入文件。
- **诊断佐证**：`fonts/` 下三个字体为仓库已跟踪文件；Android 资源合并测试在加入 `assets.srcDir(rootProject.file("fonts"))` 前无法通过 asset 路径打开字体，加入后可读取；Rust 字体探测确认三文件分别覆盖 Unicode 第 0/2/3 平面。

## 修复
- **修改方案**：
  1. Windows staging 将根 `fonts/*` 复制到 `dist/staging/common/assets/fonts/`，沿用 NSIS 对 `common/assets` 的递归打包。
  2. `vplib-reader` 新增 `BUNDLED_CJK_FONT_ASSET_PATHS` 与 `load_bundled_cjk_fonts`，按 `AssetLocator` 约定定位 `fonts/WenJinMinchoP{0,2,3}-Regular.ttf`；cosmic-text 加载这些字体并将默认 serif/sans 家族设为文津宋体，系统字体继续作为缺字兜底。
  3. `vplib-desktop` 与 `vplib-desktop-reader` 的 egui 字体安装优先加载内置三平面并将 P0 放在比例字体首位；内置资产缺失时回退原系统 CJK 字体逻辑。书脊栅格化优先查找 `common/assets/fonts/WenJinMinchoP0-Regular.ttf`。
  4. Android `core-common` 将根 `fonts/` 加入共享 assets；`ReaderFontStore` 在 `BUILTIN_FONTS` 首位新增默认 `bundled:wenjin`（文津宋体），保留原系统字体与导入字体；新增 `ReaderFonts.kt` 提供 `ConiLibraryTheme` 与基于 `Font(path, assetManager)` 的字体解析；两个 App 入口与阅读页接入默认字体。
- **代码变更**：
  - `scripts/build-v2.ps1`
  - `rust-core/crates/vplib-reader/src/{assets.rs,layout.rs,lib.rs}`
  - `rust-core/crates/vplib-desktop/src/ui_overlay.rs`
  - `rust-core/crates/vplib-desktop-reader/src/main.rs`
  - `rust-core/crates/vplib-renderer/src/atlas.rs`
  - `core-common/build.gradle.kts`
  - `core-common/src/main/java/com/vplib/data/parser/ReaderFontStore.kt`
  - `core-common/src/main/java/com/vplib/ui/reader/{ReaderFonts.kt,ReaderContentScreen.kt}`
  - `app-library/src/main/java/com/vplib/MainActivity.kt`
  - `app-reader/src/main/java/com/conimade/conireader/ReaderActivity.kt`
  - `core-common/src/test/java/com/vplib/data/parser/ReaderFontStoreSettingsTest.kt`
- **边界处理**：不修改数据库 Schema、Room 迁移、同步协议或用户书籍数据；Android 仅新增内置字体选项，已保存的旧字体偏好（如 `system:serif` 或导入字体）继续生效；内置字体文件缺失时桌面端与光标回退系统 CJK 字体，Android 字体解析失败时回退 `FontFamily.Default`。顺带修正两处既有问题：`vplib-desktop/src/importer/classifier.rs` 在 V2.0 目录重构后仍引用已不存在的 `app/src/main/assets/category_rules.json` 导致 Rust 工作区无法编译，改为引用 `core-common/src/main/assets/category_rules.json`；默认字体切换后小字号脚注段落因避头尾将句号拉到行尾导致越界（`smaller_font_paragraphs_keep_their_glyph_size_in_render_plan` 失败），在 `layout.rs::wrap_text_run` 中当拉入标点导致行宽超出内容区时改为回退到合法断点，使前一个字与标点一起换行，保持不越界且仍满足避头尾规则。

## 本机验证
- **自动化测试**：
  - `cargo check --workspace` 通过。
  - `cargo test --workspace -j 2` 全部通过（vplib-common 11、vplib-desktop 112/1 ignored、vplib-desktop-reader 48、vplib-ffi 20、vplib-reader 142 等全部测试项 0 失败）。
  - `./gradlew :core-common:testDebugUnitTest --tests com.vplib.data.parser.ReaderFontStoreSettingsTest` 通过；新增用例断言默认字体 ID 为 `bundled:wenjin` 且三个字体资产可从 APK 共享 assets 打开。
  - `./gradlew testDebugUnitTest` 通过（BUILD SUCCESSFUL，78 actionable tasks）。
- **构建与部署**：验证 `scripts/build-v2.ps1` PowerShell 语法通过；未在本机重新生成/安装 Windows 安装包与 Android 真机 APK。
- **手动验证场景**：
  1. 未执行 Windows 安装后界面/阅读器/书脊实机目视检查（未重新打包部署）。
  2. 未执行 Android 真机或模拟器界面与阅读页字体目视检查。
  3. 已通过自动化测试确认字体资产随共享 assets 可读取及默认字体配置生效。
