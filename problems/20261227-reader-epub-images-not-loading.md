# 问题记录：EPUB 阅读页面图片无法加载，只显示占位块/"[图片]"

## 现象
- **环境**：Android 端 `com.vplib`（Compose 阅读页）与 Windows 桌面端 ConiLibrary（egui 阅读页）；测试书籍 `A_Tale_of_Two_Cats.epub`（EPUB 3，`OEBPS/images/cat1.png`、`cat2.png`，章节中使用相对路径 `<img src="images/cat1.png">`）。
- **复现步骤**：
  1. 将含插图的 EPUB 导入书库并打开阅读。
  2. 翻到包含 `<img>` 的封面/章节页面。
- **预期结果**：页面按 Rust 排版引擎计算出的图片框尺寸与比例显示真实插图。
- **实际结果**：
  - Android 端只显示 Rust 桥接层硬编码的 `[图片]` 占位文本。
  - Windows 桌面端只绘制 `PageRenderPlan::image_placeholder_rects` 的纯色占位矩形。

## 原因
- **根本原因**：
  1. `vplib-reader` 在 EPUB 加载阶段只收集了图片固有宽高（`image_sizes`）供分页使用，没有向宿主渲染层提供图片的原始编码字节；`SemanticBlock::Image` 仅携带章节内相对 `src`。
  2. Android 端 `reader_bridge.rs` 将 `SemanticBlock::Image` 转为 `ReaderBlockDto(kind = "image")` 时只输出 `[图片]` 占位 span，`ReaderBlockDto` 没有图片数据或显示框字段；同时桥接层分页时未像 `PaginatorBook::from_epub` 那样把章节图片尺寸注入 `LayoutConfig::image_sizes`，导致分页框尺寸也退化。
  3. Android `ReaderContentScreen.kt` 的 `ReaderBlocksContent` 没有 `image` 分支，只按普通文本渲染。
  4. Windows 桌面端 `reader_hud.rs` 虽然通过 `PageRenderPlan::image_rects` 得到图片位置，但只绘制了占位矩形，没有解码并上传 EPUB 图片纹理。
- **代码定位**：
  - `rust-core/crates/vplib-reader/src/epub_loader.rs`：`resolve_chapter_resource`、新增 `read_epub_resource`
  - `rust-core/crates/vplib-ffi/src/reader_bridge.rs`：`load_book` / `blocks_for_page` / `convert_block`
  - `rust-core/crates/vplib-ffi/src/vplib.udl`、`dto.rs`：`ReaderBlockDto` 图片字段
  - `app/src/main/java/com/vplib/data/parser/ReaderLayoutModels.kt`、`app/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt`
  - `rust-core/crates/vplib-desktop/src/ui/reader_hud.rs`：`paint_page_plan`、`open_book_inner`
- **证据**：修复前 `reader_bridge` 转换出的图片块 `text == "[图片]"` 且无图片字节；`ImagePlacement` 在桌面端仅被占位矩形覆盖。修复后新增单测 `embeds_epub_image_bytes_and_fitted_display_box` 验证图片块携带 PNG 头字节且显示框保持固有宽高比。

## 修复
- **修复方案**：
  1. 在 `vplib-reader` 中公开 `resolve_chapter_resource`，新增带大小上限（16 MB）的 `read_epub_resource(bytes, archive_path)`，从原始 EPUB 字节中无损读取指定打包资源。
  2. 扩展 `ReaderBlockDto`（仅新增运行时 DTO 字段，不涉及数据库/文件格式）：`image_src`、`image_data`（UniFFI `bytes` → Kotlin `ByteArray`）、`image_width_px`、`image_height_px`。`reader_bridge` 加载 EPUB 时按章节解析 `<img src>` 对应的归档路径并预取图片字节，分页前把章节图片固有尺寸注入 `LayoutConfig`，并从 `PageLayout` 的 `LayoutLineKind::Image` 行取得 Rust 计算好的实际显示框尺寸写入 DTO。
  3. Android 端 `ReaderBlock` 增加对应字段；`ReaderContentScreen` 新增 `ReaderImageBlock`，使用 `BitmapFactory.decodeByteArray` 解码后以 `Image` 按 Rust 显示框（layout px → dp）居中绘制，解码/数据缺失时回退 `[图片]` 占位文本。重新生成 UniFFI Kotlin 绑定并重新交叉编译 `librust_core.so`。
  4. Windows 桌面端新增 `image` 依赖（png/jpeg 解码，离线可用），打开 EPUB 时缓存各章节图片原始字节；绘制时按当前章节与 `src` 懒解码为 egui 纹理并缓存，在 `paint_page_plan` 的图片矩形内绘制真实图片，缺失时保留原占位矩形。
- **修改文件**：
  - `rust-core/crates/vplib-reader/src/epub_loader.rs` / `lib.rs`
  - `rust-core/crates/vplib-ffi/src/vplib.udl` / `dto.rs` / `reader_bridge.rs`
  - `rust-core/Cargo.toml` / `Cargo.lock`、`rust-core/crates/vplib-desktop/Cargo.toml` / `src/ui/reader_hud.rs`
  - `app/src/main/java/com/vplib/data/parser/ReaderLayoutModels.kt`、`app/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt`
  - `app/src/test/java/com/vplib/data/parser/ReaderLayoutModelsTest.kt`
  - 重新生成 `app/src/main/java/uniffi/vplib/vplib.kt` 与 `app/src/main/jniLibs/arm64-v8a/librust_core.so`
- **边界处理**：
  - 不修改任何数据库表、迁移、用户文件格式与阅读进度锚点；旧 DTO 使用方通过新增字段/默认值兼容。
  - 单张图片仅读取一次，超过 16 MB 的资源跳过并回退占位符；Android 按 `image_data` `remember` 缓存位图；桌面端仅缓存当前会话图片原始字节，纹理在切换/关闭会话时清空，避免跨书籍内存累积。
  - 分页尺寸与 Rust 排版引擎完全同源（注入固有尺寸并读取布局行宽高），保证插图页分页与双端显示一致。

## 验证
- **自动化验证**：
  - `cargo test -p vplib-reader -p vplib-ffi -p vplib-desktop --offline` 全部通过；新增 `reader_bridge::tests::embeds_epub_image_bytes_and_fitted_display_box` 通过（15 个 ffi 单测、105 个 reader 单测、7 个 golden 测试）。
  - `cargo check --workspace --offline` 通过。
  - `.\gradlew.bat testDebugUnitTest --tests "com.vplib.data.parser.ReaderLayoutModelsTest" --tests "com.vplib.ui.reader.ReaderContentScreenTest"` BUILD SUCCESSFUL。
  - `scripts/build-rust.ps1` 重新生成 `app/src/main/jniLibs/arm64-v8a/librust_core.so`（18.09 MB）成功；UniFFI Kotlin 绑定已重新生成。
- **手动验证建议**：
  1. 在 Android 真机安装最新 debug APK，导入 `A_Tale_of_Two_Cats.epub`，确认封面与两章中的猫咪插图按比例居中显示，翻页后无残留/错位。
  2. 在 Windows 桌面端运行 `build.cmd` 生成的 `ConiLibrary.exe`，打开同一本书，确认封面与章节插图正常显示而非纯色占位块。
  3. 构造缺图 EPUB，确认两端均回退为占位显示且不影响正文阅读。
