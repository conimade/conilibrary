# 功能增强：集成 conipapertexture 纸质引擎与 26 款真实纸纹样本

## 作者
- Freebuff AI Agent

## 需求
- ConiReader 当前纸张材质库只有 5 款程序化纹路（细棉纸/宣纸/复古罗纹/亚麻布纹/粗牛皮）+ 无纹路。
- 将 `conipapertexture`（GitHub `conimade/conipapertexture`）纸质引擎及其 `assets/samples` 下全部 26 张真实纸张照片集成进业务，扩充纸质库。

## 方案
1. **引擎集成（Rust）**：将 `papertex` 引擎源码（`src/`、`shaders/paper_surface.wgsl`）原样 vendor 到 `rust-core/crates/papertex`，作为 workspace 成员，供 `vplib-reader` 以 path 依赖引用（不依赖外部路径，可离线构建）。
2. **样本素材**：
   - 26 张 JPG（帆布纸 4、冷压水彩纸 7、牛皮纸 6、罗纹纸 3、桑皮纸 3、新闻纸 3，共约 812 KB）复制到 `rust-core/crates/vplib-reader/assets/paper_samples/`（Rust 侧 `include_bytes!` 内嵌）与 `core-common/src/main/assets/paper_samples/`（Android 侧 AssetManager 读取）。
3. **材质 ID 扩充**：`vplib-common` 的 `PaperTextureId` 新增 26 个变体（`canvas_01`…`newsprint_03`），补齐 `as_str`/`parse_id`/`name_zh`/`is_photo_sample`/`ALL`（共 32 项），新增 serde 显式 `rename` 保证蛇形 ID 与既有序列化契约一致。
4. **Rust 烘焙管线**：新增 `vplib-reader/src/texture/photo_paper.rs`，样本 ID 通过 `papertex::PaperExtractor`（线性亮度 → 高斯高通去除光照 → 方差补偿菱形无缝拼接）提取高度场，再经共享 `encode_texture` 编码为既有 RGBA8 通道协议，继续走 `load_or_bake_paper_texture` 的版本化原子磁盘缓存与 GPU LRU 纹理管理；既有 5 款程序化算法与缓存格式保持不变，旧缓存完全兼容。
5. **Windows 桌面端**：外观面板纸纹网格改为 4 列滚动网格，全部 32 款可选，名称来自 `PaperTextureId::name_zh()`，实时预览与阅读页叠加自动生效；同步载荷与 SQLite 仅按字符串 ID 存取，无需 schema 变更。
6. **Android 端**：`PaperTexture.kt` 新增样本素材解码与同构的高通/无缝处理（`PaperTextureAssets` 持有 Application Context），`AppearanceBottomSheet` 纸纹列表扩充至 32 项，预览直接绘制烘焙瓦片。

## 本机验证
- `cd rust-core && cargo check --workspace` 通过。
- `cargo test -p vplib-common --lib` 40 项通过（含全部 ID 蛇形序列化往返）。
- `cargo test -p vplib-reader --lib photo_paper` 通过（26 个样本均可烘焙且输出互不相同）。
- `cargo test -p vplib-ffi --test reader_appearance_test` 8 项通过。
- `cargo test -p vplib-desktop-reader` 63 项通过（含全部材质预览生成）。
- `./gradlew.bat :core-common:testDebugUnitTest` 通过（BUILD SUCCESSFUL）。
- 未在真机/桌面窗口中人工目视验收 26 款纸纹的实际阅读效果。
