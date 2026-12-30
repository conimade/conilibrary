# 问题记录：阅读器小图被放大且页面底部留白无法调整

## 作者
- DeepSeek（OpenCode Agent）

## 现象
- **环境**：ConiLibrary / ConiReader 阅读器（Windows 桌面端 `vplib-reader` + `vplib-desktop-reader`，Android `core-common` Compose 阅读器）。
- **操作步骤**：打开包含小尺寸插图（图标、符号）的 EPUB，翻到图片所在页面。
- **预期结果**：小图保持原始像素尺寸，不超出内容宽度；页面内容按实际可视区域排版，顶部和底部可自定义留白（默认各留一行空白）。
- **实际结果**：
  1. 内容中的小图被等比放大到接近整页高度（80% 内容区高度），例如橙色符号图标显示得过大。
  2. 图片占位过大后被整体推到新页，导致前一页底部出现大段空白；同时用户无法调节页面上下留白。

## 根因
- **核心原因**：
  1. 图片尺寸计算使用 `scale = min(max_width / width, max_height / height)`，未限制最大缩放比例为 `1.0`，导致固有尺寸很小的图片也被放大到填满内容框。
  2. 页面排版未提供可配置的上下留白，Android Compose 页面也没有在渲染侧为留白预留等高空间；桌面端安全区固定，无法由用户按行数调整。
- **代码定位**：
  - `rust-core/crates/vplib-reader/src/layout.rs`：`build_flow_lines` 中 `SemanticBlock::Image` 的尺寸计算。
  - `rust-core/crates/vplib-reader/src/dual_page.rs`：`AdaptiveSpreadLayout` 排版配置与上下内边距。
  - `core-common/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt`：Compose 阅读页排版高度与页面渲染。
  - `core-common/src/main/java/com/vplib/data/parser/ReaderFontStore.kt` 与 `rust-core/crates/vplib-desktop-reader/src/ui/reader_hud.rs`：阅读设置持久化与设置面板。
- **诊断佐证**：小图放大后其 `height` 接近 `content_height * 0.8`，触发分页 keep-whole 规则被推到新页；新增回归测试验证小图输出宽高等于固有尺寸。

## 修复
- **修改方案**：
  1. 图片缩放比例增加 `.min(1.0)` 上限：大图仍按内容框等比缩小，小图保持固有像素尺寸，不被放大。
  2. 新增顶部/底部留白行数设置（默认各 1 行，可在设置中 0~8 行调节）：
     - Rust 排版层 `AdaptiveSpreadLayout` 支持 `with_blank_lines` / `set_blank_lines`，将留白行数换算为行高像素并计入内容区上下 padding，字号或窗口变化时重排保留锚点。
     - Windows 阅读设置持久化 `top_blank_lines` / `bottom_blank_lines`，设置面板提供加减按钮并实时重排。
     - Android `ReaderFontStore` 持久化顶部/底部留白行数，设置面板提供加减按钮；Compose 将 `(top+bottom) * lineHeight` 从排版视口高度中扣除并在页面上下渲染同高留白，保证 Rust 分页高度与 Compose 可视区域一致。
- **代码变更**：
  - `rust-core/crates/vplib-reader/src/layout.rs`
  - `rust-core/crates/vplib-reader/src/dual_page.rs`
  - `rust-core/crates/vplib-reader/src/lib.rs`
  - `rust-core/crates/vplib-desktop-reader/src/ui/reader_hud.rs`
  - `core-common/src/main/java/com/vplib/data/parser/ReaderFontStore.kt`
  - `core-common/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt`
  - `core-common/src/test/java/com/vplib/ui/reader/ReaderContentScreenTest.kt`
- **边界处理**：
  - 旧版设置 JSON 缺少留白字段时按 serde default 回退为 1 行，不破坏旧配置。
  - 留白行数限制在 0~8，避免极端值导致内容区不可用；布局高度至少保留 1px。
  - 阅读进度锚点通过 `AdaptiveSpreadLayout` 既有重排逻辑保持。

## 本机验证
- **自动化测试**：
  - `cd rust-core && cargo check --workspace` 通过。
  - `cargo test -p vplib-reader --lib small_images_keep_intrinsic_size_instead_of_upscaling` 通过（新增小图不放大回归测试）。
  - `cargo test -p vplib-reader --lib dual_page` 通过。
  - `cargo test -p vplib-desktop-reader reader_hud` 通过（含设置持久化/旧 JSON 兼容测试）。
  - `.\gradlew.bat :core-common:testDebugUnitTest --tests "com.vplib.ui.reader.ReaderContentScreenTest" --tests "com.vplib.data.parser.ReaderFontStoreSettingsTest"` 通过。
- **构建与部署**：本机调试构建通过，未执行安装包打包。
- **手动验证场景**：
  1. 打开含小图的 EPUB，小图按原始尺寸显示，不再撑满页面。
  2. 调整顶部/底部留白行数，页面重新分页且文字不被裁切。
