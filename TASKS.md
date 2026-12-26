# 虚拟3D个人图书馆 App（V1.1）— AI Agent 超细粒度开发任务清单

> **Agent 全局执行协议（必读）**
> 1. **最高宪章**：开始任何操作前必须遵守根目录 `AGENTS.md` 中的《用户数据绝对安全规范》与《变更前强制确认机制》。
> 2. **原子化节奏**：每次仅领取并完成 **1 个 `[ ]` 任务**。单次变更严格限制在该任务指定的目标路径内，严禁顺手重构无关文件。
> 3. **验证门禁**：编码完成后必须执行对应的检验命令（Rust 侧 `cargo check/test` 或 Android 侧 `./gradlew testDebugUnitTest`），全部通过后再将该任务勾选为 `[x]`。
> 4. **已完成任务**：已勾选（`[x]`）的任务已移至 [`archives/complete_tasks.md`](archives/complete_tasks.md) 归档。

---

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
