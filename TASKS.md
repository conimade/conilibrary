## 阶段九：MapSynth 程序化 PBR 材质集成（T45–T49 · 跨平台共享渲染增强）

> **全局执行约束（继承 AGENTS.md 最高优先级宪章）**：
> 1. **单任务闭环**：每次仅执行 1 个任务，完成编译校验与测试后更新进度，严禁跨任务修改。
> 2. **零包体膨胀与 NDK 兼容**：严禁将大体积静态贴图提交至 Git；`mapsynth` 必须以纯 Rust 计算模式引入（关闭桌面窗口类默认特性），确保 `cargo-ndk`（Android）与 Windows MSVC 双端编译零错误。
> 3. **缓存安全边界**：烘焙的纹理缓存仅允许写入平台指定的缓存目录（`cache_dir`），严禁写入用户书库目录或污染数据库文件，缓存写入必须采用 `写入 .tmp -> fs::rename` 原子操作。

---

### [ ] T45：引入 `mapsynth` 依赖并完成双端交叉编译基线验证
- **目标文件**：
  - `rust-core/Cargo.toml`
  - `rust-core/crates/vplib-renderer/Cargo.toml`
- **具体动作**：
  1. 在 `rust-core/Cargo.toml` 的 `[workspace.dependencies]` 中添加 `mapsynth = { git = "https://github.com", default-features = false }`（若 `Mapsynth` 无默认特性或需特定纯计算 feature，检查其 `Cargo.toml` 后仅启用纯 CPU 计算与 WGSL 常量导出相关特性）。
  2. 在 `rust-core/crates/vplib-renderer/Cargo.toml` 中引用 `mapsynth.workspace = true`。
  3. 在 `vplib-renderer` 中编写一个最小的冒烟测试函数（如调用 `mapsynth::solid::look` 采样 1 个像素），确保符号正常链接。
- **验收标准**：
  - 执行 `build.cmd 2`（Windows Release 编译）与 `build.cmd 3`（Android `cargo-ndk` 编译）均退出码为 `0`，无缺失系统库或平台不兼容报错。

---

### [ ] T46：实现 `vplib-renderer` 程序化 PBR 材质烘焙器（实木书架与皮革书脊）
- **目标文件**：
  - `rust-core/crates/vplib-renderer/src/material_synth.rs`（新建）
  - `rust-core/crates/vplib-renderer/src/lib.rs`
- **具体动作**：
  1. 定义 `BakedPbrMaps` 结构体，包含 `width: u32`、`height: u32`、`albedo_rgba: Vec<u8>`、`normal_rgba: Vec<u8>`、`roughness_r: Vec<u8>`。
  2. 实现 `bake_shelf_wood(size: u32, seed: u32) -> BakedPbrMaps`：基于 `mapsynth::solid::look(Matter::Pine / Oak, ...)` 生成无缝平铺的 3D 实木漫反射、法线与粗糙度数据（注意将线性色彩空间转换为 sRGB `u8`，法线向量 `[-1, 1]` 映射至 `[0, 255]`）。
  3. 实现 `bake_book_cover_atlas(tile_size: u32, seed: u32) -> BakedPbrMaps`：组合 `mapsynth::hide::skin`（旧皮革/光滑小牛皮）与 `mapsynth::pile`（丝绒/织物），生成 `2×2` 四宫格材质图集，供不同类型书籍按材质索引采样。
  4. 支持多线程并行行扫描计算（利用 `std::thread::scope` 分块计算像素行，避免阻塞主线程）。
- **验收标准**：
  - 单元测试 `cargo test -p vplib-renderer material_synth` 验证生成缓冲区字节长度精确匹配 `size * size * 4`（及 `1`），且无 `NaN` / 全黑异常值。

---

### [ ] T47：实现磁盘原子持久化缓存与分级分辨率策略
- **目标文件**：
  - `rust-core/crates/vplib-renderer/src/material_cache.rs`（新建）
  - `rust-core/crates/vplib-ffi/src/lib.rs`
  - `rust-core/crates/vplib-desktop/src/main.rs`
- **具体动作**：
  1. 设计缓存文件头（包含 Magic Bytes、材质版本哈希、尺寸 `size` 与 `seed`），将 `BakedPbrMaps` 序列化存储为 `.bin` 缓存文件（如 `shelf_wood_v1_1024.bin`）。
  2. 实现 `load_or_bake_materials(cache_dir: &Path, quality: MaterialQuality)`：
     - `MaterialQuality::Mobile`（Android 默认）：书架贴图 `1024×1024`，书封图集单格 `512×512`。
     - `MaterialQuality::Desktop`（Windows 默认）：书架贴图 `2048×2048`，书封图集单格 `1024×1024`。
  3. 首次未命中缓存时执行 CPU 烘焙，并通过 `write_tmp_and_rename` 原子写入 `cache_dir`；二次启动校验文件头匹配后直接内存映射/读取加载。
  4. 打通宿主端路径透传：Android 端通过 `vplib-ffi` 传入 `context.cacheDir`，Windows 端传入 `%LOCALAPPDATA%\ConiLibrary\tex_cache`。
- **验收标准**：
  - 单元测试验证损坏的缓存文件能自动降级重新烘焙并覆盖，且不产生残留 `.tmp` 文件；双端编译通过。

---

### [ ] T48：接入 `vplib-renderer` GPU 渲染管线与 PBR 着色器绑定
- **目标文件**：
  - `rust-core/crates/vplib-renderer/src/pipeline.rs`（或现有 3D 场景渲染管线模块）
  - `rust-core/crates/vplib-renderer/src/shaders/*.wgsl`（书架与书本实例化渲染 Shader）
- **具体动作**：
  1. 在 `wgpu` 初始化阶段将 `BakedPbrMaps` 上传为 `wgpu::Texture`（`Albedo` 使用 `Rgba8UnormSrgb`，`Normal` 与 `Roughness` 使用 `Rgba8Unorm` / `R8Unorm`），并开启各向异性过滤采样器（`anisotropy_clamp: 4` 或按设备能力降级）。
  2. 更新 3D 书架与书本实例化渲染的 `BindGroupLayout`，绑定程序化生成的 Albedo、Normal、Roughness 贴图。
  3. 修改 WGSL 片元着色器：利用切线空间法线贴图（TBN）扰动表面法线，结合粗糙度贴图计算微表面高光（GGX/Blinn-Phong），并根据实例的材质 ID 偏移 UV 采样四宫格书封图集。
- **验收标准**：
  - 运行 `cargo check --workspace` 与 Windows 端 `vplib-desktop` 实机启动，L1/L2 视角下书架呈现清晰木纹与法线凹凸光影，书脊呈现皮革/布艺肌理，无 `wgpu` Validation Error。

---

### [ ] T49：添加异步后台加载与低配设备降级开关
- **目标文件**：
  - `rust-core/crates/vplib-renderer/src/lib.rs`
  - `rust-core/crates/vplib-desktop/src/ui.rs`（及 Android 设置项状态同步，若涉及）
- **具体动作**：
  1. 将首次材质烘焙移至后台异步任务，在贴图未就绪的前几帧使用 `1×1` 默认占位纹理（Default Fallback Texture）立即渲染首屏，贴图就绪后无缝热替换 `BindGroup`，确保冷启动首帧零卡顿。
  2. 增加材质档位配置项（`高精 PBR` / `标准省电` / `纯色极速`），支持运行时切换并同步更新显存纹理。
- **验收标准**：
  - 冷启动时首帧渲染耗时不受 CPU 烘焙影响（< 100ms 出画面）；切换材质档位无显存泄漏或画面闪烁。

---

## 阶段十：阅读打开性能优化（EPUB/TXT 解析缓存与按章懒加载）（R01–R06）

> **全局执行约束（继承 AGENTS.md 最高优先级宪章）**：
> 1. **原文件唯一真实来源**：严禁把 EPUB/TXT 转换为私有电子书格式替代原文件；书库 `books/` 下的托管原文件与 `library.db` 中的记录保持原样，解析缓存只是可随时删除重建的派生数据。
> 2. **缓存隔离**：缓存仅允许写入平台缓存目录（Windows `%LOCALAPPDATA%\ConiLibrary\cache\reader\`，Android `context.cacheDir/reader/`），严禁写入 `books/`、数据库文件或同步目录。
> 3. **数据安全**：缓存写入必须走 `写入 .tmp -> fsync -> 原子 rename`；缓存损坏、版本不匹配、`content_hash` 不匹配时必须静默降级为重新解析原文件并覆盖，绝不能导致打不开书或删除用户数据。
> 4. **强制确认门禁**：R05 涉及 `vplib.udl` / FFI 函数签名变更，实施前必须按 `AGENTS.md` 第 2 节获得人类开发者明确批准。

---

### [ ] R01：实现 `vplib-reader` 解析缓存基础模块与原子读写
- **目标文件**：
  - `rust-core/crates/vplib-reader/src/reader_cache.rs`（新建）
  - `rust-core/crates/vplib-reader/src/lib.rs`
  - `rust-core/crates/vplib-reader/Cargo.toml`
  - `rust-core/crates/vplib-reader/src/sanitizer.rs`、`style.rs`（仅为缓存结构补充 `serde::Serialize` / `Deserialize` 派生）
- **具体动作**：
  1. 在 `vplib-reader/Cargo.toml` 增加 `serde.workspace = true`、`rmp-serde.workspace = true`；为 `SemanticBlock`、`TextSpan`、`TextStyle`、`BlockStyle`、`StyleColor`、`FontKind`、`TextAlign` 等缓存所需类型添加 `Serialize`/`Deserialize` 派生（不改变业务逻辑与语义）。
  2. 定义缓存文件头与版本常量：Magic Bytes（如 `CLRC`）、`cache_schema_version`、`parser_version`、`format`（epub/txt）、源文件 `content_hash`（BLAKE3 hex）、源文件字节长度、正文载荷长度、载荷校验和。
  3. 定义缓存载荷 `ReaderCachePayload`：书名/作者/格式、章节标题与 `href`、`start/end_char_offset`、每章 `SemanticBlock` 列表、`image_sizes`、内嵌图片原始字节（按资源路径索引）；提供 MessagePack 编解码接口。
  4. 实现 `read_cache`（校验头部/版本/哈希/长度/校验和，任一不匹配返回可降级错误）与 `write_cache_atomic`（`write_tmp_and_rename` + fsync，失败清理 `.tmp`），所有缓存目录由调用方显式传入。
  5. 单元测试覆盖：正常写入读取往返一致、截断文件、位翻转损坏、版本不匹配、源 `content_hash` 不匹配、写入后无残留 `.tmp` 文件。
- **验收标准**：
  - `cargo test -p vplib-reader reader_cache` 全部通过；`cargo check --workspace` 通过。

---

### [ ] R02：接入解析缓存读写与损坏自动降级（EPUB/TXT）
- **目标文件**：
  - `rust-core/crates/vplib-reader/src/reader_cache.rs`
  - `rust-core/crates/vplib-reader/src/lib.rs`
  - `rust-core/crates/vplib-reader/src/epub_loader.rs`、`txt_loader.rs`（仅按需暴露可复用的解析入口，保持既有 API 不变）
- **具体动作**：
  1. 提供统一入口 `load_book_cached(file_path, content_hash, cache_dir) -> LoadedReaderBook`（或等价命名），按扩展名支持 EPUB/TXT：
     - 先按 `content_hash` 定位缓存文件并校验解析；
     - 命中则直接返回，不调用 `ZipArchive::new`、`load_epub`、`load_txt`，也不执行 HTML/CSS 清洗；
     - 未命中或缓存损坏则解析原文件，成功后同步原子写入缓存；写入失败（磁盘满/无权限）不得影响本次打开结果。
  2. 缓存键文件名使用 `content_hash`（避免书名冲突），并保留 `ReaderCachePayload` 中的图片资源路径映射，确保插图尺寸与图片字节与现网解析结果一致。
  3. 保留 `load_epub` / `load_txt` 原函数行为不变，避免破坏既有测试与调用方。
  4. 单元测试：首次解析生成缓存、二次读取跳过 ZIP/HTML 解析（用可观测计数器或测试钩子验证）、删除缓存后自动重建、损坏缓存自动重建覆盖、不同 `content_hash` 不串用；对比缓存解析结果与直接解析结果在章节标题、`SemanticBlock`、`image_sizes`、图片字节上完全一致。
- **验收标准**：
  - `cargo test -p vplib-reader` 与 `cargo check --workspace` 通过。

---

### [ ] R03：升级缓存为可随机访问的分段索引格式（支持按章节懒加载）
- **目标文件**：
  - `rust-core/crates/vplib-reader/src/reader_cache.rs`
  - `rust-core/crates/vplib-reader/src/lib.rs`
- **具体动作**：
  1. 将缓存格式升级为“头部 + 书籍元数据与目录索引表 + 每章独立数据段 + 图片资源段”：头部记录各段偏移/长度与各自校验和（schema 版本递增，旧格式视为未命中自动重建）。
  2. 新增 `load_cache_index(file_path, cache_dir) -> ReaderCacheIndex`：只读取头部、书名作者和章节目录（标题、偏移锚点、章节段偏移），不反序列化全部章节正文。
  3. 新增 `load_cached_chapter(index, chapter_index) -> Result<ReaderCacheChapter>` 与 `load_cached_resource(index, archive_path) -> Option<Vec<u8>>`：按偏移只读取并解码单章 `SemanticBlock` 及所需图片资源，跳过其他章节。
  4. 保留 R02 全量加载接口以兼容现有调用方，并让它复用同一分段格式。
  5. 单元测试：索引加载不读取章节段（可通过读取字节统计或注入 Reader 验证）、随机读取任意章节结果与全量解析一致、单个章节段损坏只影响该章并可按原文件重建、越界章节索引返回明确错误。
- **验收标准**：
  - `cargo test -p vplib-reader reader_cache` 与 `cargo check --workspace` 通过。

---

### [ ] R04：Windows 桌面端接入解析缓存与按章懒加载
- **目标文件**：
  - `rust-core/crates/vplib-desktop/src/ui/reader_hud.rs`
  - `rust-core/crates/vplib-desktop/src/main.rs`
  - `rust-core/crates/vplib-desktop/src/ui/settings_dialog.rs`（展示只读缓存目录路径）
- **具体动作**：
  1. 在 `main.rs` / `reader_hud.rs` 中确定缓存目录 `%LOCALAPPDATA%\ConiLibrary\cache\reader\`，由宿主显式传给阅读器加载流程，不写入数据库或 `books/`。
  2. `open_book_inner` 改用 `load_book_cached`：缓存命中时直接获得全书解析结果（或 `ReaderCacheIndex` + 当前章节），避免重复解压与全量 HTML/CSS 清洗；缓存缺失/损坏时自动回退到原文件解析并写缓存。
  3. 若采用 R03 懒加载 API：打开时仅加载当前阅读章节及前后 `PRIORITY_RADIUS` 章，其余章节在后台按需读取并交给现有 `Paginator`，保持阅读锚点 `chapter_index + char_offset` 与现有跳过空章节逻辑不变。
  4. 打开失败提示与原有行为保持一致；图片资源按当前章节加载，缺失图片不得导致整书打开失败。
  5. 单元测试（使用 `TempDir` 隔离缓存目录与测试数据库）：首次打开生成缓存、二次打开命中缓存、损坏缓存恢复、缓存目录不可写时仍能正常打开；补充设置面板中缓存目录只读展示（若新增）。
- **验收标准**：
  - `cd rust-core && cargo check --workspace && cargo test -p vplib-desktop` 通过；Windows 端实机打开同一本大 EPUB，二次打开耗时明显低于首次且正文/插图/阅读进度一致。

---

### [ ] R05：Android 端接入解析缓存与按章懒加载（含 FFI 变更确认）
- **目标文件**：
  - `rust-core/crates/vplib-ffi/src/reader_bridge.rs`
  - `rust-core/crates/vplib-ffi/src/lib.rs`
  - `rust-core/crates/vplib-ffi/src/vplib.udl`（仅当需要暴露新参数/接口时；实施前须获得批准）
  - `app/src/main/java/...`（Kotlin 调用点：传入 `context.cacheDir` 下 `reader` 子目录）
- **具体动作**：
  1. **先确认**：列出 FFI 签名变更影响面与向后兼容方案，经人类开发者批准后再修改 `vplib.udl` / `lib.rs`。
  2. 为 `load_reader_book` 增加可选的缓存目录参数（或新增带缓存的加载接口，保留旧接口转发实现），使用 `context.cacheDir/reader/`；缓存逻辑完全复用 `vplib-reader::reader_cache`，Android 侧不重复实现解析或序列化。
  3. 若采用懒加载：首次只解析/排版当前章节，其余章节按需加载，保持 `ReaderBookDto`/页面 DTO 结构与 Kotlin 渲染层兼容；图片字节按需读取。
  4. 缓存损坏、目录不可写、权限异常时自动回退为无缓存直接解析，禁止崩溃或阻断打开。
  5. 测试：Rust 侧 `reader_bridge` 单元测试覆盖缓存命中/损坏回退；Kotlin 侧现有测试与 `./gradlew testDebugUnitTest` 通过，验证传入缓存目录的调用路径。
- **验收标准**：
  - `cd rust-core && cargo check --workspace && cargo test --workspace` 与 `./gradlew testDebugUnitTest` 通过；Android 端二次打开同一本书明显加速且阅读内容/插图正常。

---

### [ ] R06：导入后后台预热缓存与缓存生命周期管理
- **目标文件**：
  - `rust-core/crates/vplib-desktop/src/importer/mod.rs`
  - `rust-core/crates/vplib-desktop/src/main.rs`（后台预热队列/线程）
  - Android 导入调用点（与 R05 一致的缓存目录）
  - `rust-core/crates/vplib-reader/src/reader_cache.rs`（版本清理辅助）
- **具体动作**：
  1. 导入书籍完成（原文件已原子落盘、数据库事务已提交）后，在后台线程低优先级预热解析缓存；预热失败只记录日志，不得回滚导入、不得影响导入主流程。
  2. 新增缓存清理辅助：按 `cache_schema_version` / `parser_version` 清理过期缓存；按总大小上限（如 512MB，可配置）执行 LRU 清理；仅允许操作缓存目录 `cache/reader/` 内部文件，严禁触碰 `books/`、数据库或用户源文件。
  3. 当 `content_hash` 对应的托管原文件不存在（书籍已软删除/清理）时，可安全清理对应缓存；清理逻辑不得反推删除任何书籍记录。
  4. 单元测试（使用临时目录）：导入后缓存预热生成、预热失败不影响导入结果、过期版本缓存被清理、大小超限按 LRU 清理、清理范围严格限定在缓存目录。
- **验收标准**：
  - `cd rust-core && cargo check --workspace && cargo test --workspace`（及 Android 侧 `./gradlew testDebugUnitTest` 若涉及 Kotlin 改动）通过；缓存清理后重新打开书籍可自动重建且正文与进度无损。
