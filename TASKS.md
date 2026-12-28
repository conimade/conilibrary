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

## 阶段十一：Windows 桌面端批量导入分类可见性与卡顿修复（T54–T56）

> **问题现场（2026-12-28 记录）**：
> 1. Windows 桌面端在 `%LOCALAPPDATA%\ConiLibrary` 焕新后，批量导入约 900 本 EPUB（`books/` 最终落盘 963 本）。导入进行约 5 分钟期间，界面右下角 21 类分类索引始终显示“馆藏 0 本”且 21 类计数全部为 0；但只读核对 `library.db` 可见 963 条记录均已写入 `category_id`（1..21 正常分布，无 0/未分类），即分类逻辑本身已生效，只是 UI 书库目录直到整批 `ImportEvent::Finished` 才重新加载。
> 2. 批量导入约 900 本期间窗口表现为“卡住/无响应”：实测 `ConiLibrary.exe` 导入工作线程持续占满约 1 个 CPU 核心，约 5 分钟才处理约 963 本（约 3 本/秒），中途任务管理器报告窗口 `Responding=False` / `IsHungAppWindow=True`；且界面分类计数全程不变化，用户无法判断导入是否仍在推进或已经卡死。

---

### [ ] T54：批量导入期间增量刷新书库目录与 21 类分类统计
- **目标文件**：
  - `rust-core/crates/vplib-desktop/src/main.rs`
  - `rust-core/crates/vplib-desktop/src/ui/mod.rs`
  - `rust-core/crates/vplib-desktop/src/importer/mod.rs`
- **具体动作**：
  1. 导入后台线程在每本书原子落盘并写入数据库后，通过 `ImportEvent::Progress` 持续携带已成功入库数量/增量信息；`DesktopApp::drain_import_events` 在整批未结束前按节流间隔（如 250ms～1s）刷新 `LibraryCatalog`（`load_books`）与货架 deck，使右下角“馆藏 N 本”和 21 类计数在导入过程中实时增长，而不是等到 `Finished` 才从 0 跳变。
  2. 保证增量刷新只读取已提交数据、绝不阻塞导入工作线程，也不影响最终 `ImportEvent::Finished` 的全量 reload 与读缓存预热。
  3. 保留现有数据库 Schema 与分类规则/ZIP 元数据解析契约，不引入破坏性迁移。
- **验收标准**：
  - 自动化测试覆盖导入进行中进度事件触发后 catalog/category_stats 可见已入库书籍且分类计数正确。
  - Windows 实机导入数百本时，导入期间分类面板持续从 0 增长并显示“馆藏 N 本”，无需等待整批完成。

---

### [ ] T55：定位并修复约 900 本批量导入卡顿 / 伪卡死与耗时过长
- **目标文件**：
  - `rust-core/crates/vplib-desktop/src/main.rs`
  - `rust-core/crates/vplib-desktop/src/importer/mod.rs`
  - `rust-core/crates/vplib-reader/src/epub_loader.rs`（仅按需新增轻量元数据读取入口，不改阅读解析结果）
  - `rust-core/crates/vplib-desktop/src/db/sync_dao.rs`（如确认为逐本 fsync 瓶颈）
- **具体动作**：
  1. 剖析单本导入 0.3s 级耗时的具体阶段（EPUB 全量解析 `load_epub_reader`、二次解压 OPF、语义模型推理、BLAKE3 哈希、原子文件写入/fsync、逐本 SQLite `synchronous=FULL` 事务），并输出可复现的耗时分布证据。
  2. 修复窗口/事件循环“无响应”根因（确认主线程是否被同步重活/锁等待/事件洪水阻塞，确保批量导入期间窗口持续响应消息与重绘，任务管理器不显示未响应）。
  3. 在不牺牲用户数据原子性与分类准确性的前提下优化批量导入吞吐（例如元数据读取与正文解析解耦，仅对需要正文分类兜底的书做完整解析；批量写入在安全前提下减少重复同步开销）。
  4. 不得通过清空用户数据、跳过分类、丢弃同步日志或降低原子写入安全性来换取速度。
- **验收标准**：
  - 使用隔离的测试库/真实规模样本（≥900 本 EPUB）压测，窗口全程 `Responding=True` 且可交互，分类计数实时更新。
  - 900 本导入耗时显著下降并有前后量化对比记录；数据库完整性检查通过且每本 `category_id` 均落在 1..=21，无丢书/损坏。
  - `cd rust-core && cargo check --workspace && cargo test --workspace` 通过，并按规范在 `problems/` 记录问题分析与修复报告。

---

### [ ] T56：补充 Windows 批量导入可观测性与回归测试
- **目标文件**：
  - `rust-core/crates/vplib-desktop/src/importer/mod.rs`
  - `rust-core/crates/vplib-desktop/src/main.rs`（或 `ui/mod.rs` 可测辅助函数）
- **具体动作**：
  1. 增加导入进度与分批耗时的结构化诊断输出（仅在日志/调试路径，不写入用户书库目录），便于后续定位“卡在第 N 本”的具体文件与阶段。
  2. 为“导入进度 → catalog 刷新 → 分类计数增长”和“大批量导入不阻塞 UI/不丢分类”补充单元/集成回归测试。
- **验收标准**：
  - 新增测试稳定通过，既有 Rust workspace 回归测试全部通过；实机验证窗口响应、分类实时展示和最终结果一致。

---












