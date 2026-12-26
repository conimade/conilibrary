# 虚拟3D个人图书馆 App（V1.1）— AI Agent 超细粒度开发任务清单

> **Agent 全局执行协议（必读）**
> 1. **最高宪章**：开始任何操作前必须遵守根目录 `AGENTS.md` 中的《用户数据绝对安全规范》与《变更前强制确认机制》。
> 2. **原子化节奏**：每次仅领取并完成 **1 个 `[ ]` 任务**。单次变更严格限制在该任务指定的目标路径内，严禁顺手重构无关文件。
> 3. **验证门禁**：编码完成后必须执行对应的检验命令（Rust 侧 `cargo check/test` 或 Android 侧 `./gradlew testDebugUnitTest`），全部通过后再将该任务勾选为 `[x]`。
> 4. **已完成任务**：已勾选（`[x]`）的任务已移至 [`archives/complete_tasks.md`](archives/complete_tasks.md) 归档。

---

# 阅读页面四向边距与坐标系统一修复（`T-MARGIN-01` ~ `T-MARGIN-03`）

## [ ] T-MARGIN-01：升级 `LayoutConfig` 支持非对称四向安全边距并防止重建配置时边距丢失

* **目标文件**：`rust-core/crates/vplib-reader/src/layout.rs`（及 `vplib-desktop` / `vplib-ffi` 中构造 `LayoutConfig` 的调用点）
* **问题描述**：
  1. 当前 `LayoutConfig` 仅支持对称的 `padding_x` / `padding_y`，无法分别为顶部页眉（状态栏/章名）与底部页脚（页码/进度条）预留独立安全区，导致顶部页眉压住正文第一行或底部留白失衡。
  2. `LayoutConfig::new` 默认将 `padding_x` 和 `padding_y` 初始化为 `0.0`，宿主层在调整字号或缩放窗口时若重新调用 `LayoutConfig::new` 而未复制原边距，会导致页面边距瞬间清零贴边。
* **具体修改要求**：
  1. 在 `LayoutConfig` 中支持独立的四向边距（`padding_top`、`padding_bottom`、`padding_left`、`padding_right`），同时保留 `with_padding(x, y)` 作为同时设置左右为 `x`、上下为 `y` 的兼容方法，新增 `with_insets(top, right, bottom, left)` 方法。
  2. 更新 `content_width()` 为 `(viewport_width - padding_left - padding_right).max(1.0)`，`content_height()` 为 `(viewport_height - padding_top - padding_bottom).max(1.0)`。
  3. 检查 `vplib-desktop` 与 `vplib-ffi` 中所有修改字号、行距或窗口尺寸的逻辑，确保全部基于当前已生效的 `LayoutConfig` 克隆修改（如 `config.clone().with_font_size(...)`），严禁通过 `LayoutConfig::new` 覆盖用户边距设置。
* **验收标准**：
  * 新增单元测试验证：设置非对称四向边距（如 `top=44.0, bottom=28.0, left=24.0, right=24.0`）后，`content_width()` 与 `content_height()` 计算准确，且调整字号后边距配置完整保留。

---

## [ ] T-MARGIN-02：统一渲染层与手势交互层的“视口坐标 ↔ 内容框坐标”单向转换契约

* **目标文件**：
  * `rust-core/crates/vplib-reader/src/layout.rs`（提供标准坐标转换辅助方法）
  * `rust-core/crates/vplib-reader/src/selection.rs`（或划词命中模块）
  * `rust-core/crates/vplib-renderer/src/` 与 `rust-core/crates/vplib-desktop/src/`（页面渲染与鼠标/触摸拾取入口）
* **问题描述**：
  1. `PageLayout` 输出的所有 `LayoutLine` 和 `LayoutBlockBox` 均以内容框左上角 `(0, 0)` 为原点，若渲染层未平移 `(padding_left, padding_top)` 或在双页模式下错误叠加了整屏边距，会导致文字贴边或边距加倍。
  2. 手势点击和长按划词（如 `GlyphHitBoxIndex::hit_test`、`PageLayout::code_block_at`）要求内容框相对坐标，若输入层直接传入屏幕触摸坐标而未减去 `(padding_left, padding_top)`，会导致点击与划词选字出现固定像素偏移。
* **具体修改要求**：
  1. 在 `LayoutConfig` 或 `PageLayout` 上封装标准转换方法 `viewport_to_content(&self, x: f32, y: f32) -> (f32, f32)` 与 `content_to_viewport(&self, x: f32, y: f32) -> (f32, f32)`。
  2. 检查单页模式与双页对开模式（Spread Mode）下的坐标映射：
     * 单页模式：内容框原点为 `(padding_left, padding_top)`。
     * 双页模式：左页内容框原点为 `(outer_left, padding_top)`，右页内容框原点为 `(page_mid_x + gutter * 0.5, padding_top)`，避免两页各自应用完整左右边距导致中缝留白加倍。
  3. 确保渲染管线绘制文字/装饰框与交互层拾取均统一调用上述转换接口，杜绝分散手动加减。
* **验收标准**：
  * 新增测试验证：在任意非零边距下，将第 1 行第 1 个字形的屏幕视口中心坐标传入拾取接口，能 100% 精确命中该字符 `char_offset`。

---

## [ ] T-MARGIN-03：限制跨页装饰背景框不越界侵入上下页眉/页脚安全区并全量验收

* **目标文件**：`rust-core/crates/vplib-reader/src/layout.rs`
* **问题描述**：当 `CodeBlock` 或 `Blockquote` 跨页切分时，`finish_page` 当前将前半截背景框底部直接延伸至 `content_height`、后半截顶部延伸至 `0.0`，在上下安全边距较小时容易与页眉/页脚视觉冲突。
* **具体修改要求**：
  1. 在 `finish_page` 中，保持跨页背景框严格约束在 `[0.0, content_height]` 内容框边界内（绝不向负方向或超出 `content_height` 溢出），并确保与 `T-MARGIN-01` 的 `padding_top` / `padding_bottom` 安全区配合留出干净的页眉页脚隔离带。
  2. 运行 `cargo clippy --workspace --all-targets` 与 `cargo test --workspace` 完成全量回归验证。
* **验收标准**：
  * 全工作区零编译错误、零警告、所有单元测试 100% 通过。

---

## 阶段十一：真机测试暴露的未实现功能（待开发）

> 说明：以下任务来自 `TESTS_TASKS.md` 全量原子真机测试任务（TET 开头）与真机测试/代码核查。此前部分任务虽已勾选，但 Android 真机链路实际为桩实现或仅完成 UI 占位；必须逐项实现并通过对应真机用例后再勾选。所有开发必须遵守 `AGENTS.md` 数据安全规范，测试书库一律使用隔离目录/独立数据库，禁止读写用户真实书库或清空应用数据。

- [ ] **T47：隔离测试书库/导入通道（支撑 L1/L2/L3 全链路真机测试）**
  - **前置依赖**：T01, T04, T14
  - **目标路径**：`app/src/main/java/com/vplib/data/parser/`、`app/src/main/java/com/vplib/data/db/`、`app/src/main/java/com/vplib/ui/library3d/`、`tests/device/Run-RealDeviceTests.ps1`
  - **实现要求**：提供不触碰用户真实数据的隔离测试书库机制（独立 DB 文件/应用私有测试目录，或在应用内提供显式导入入口并允许测试指定隔离输出路径），包含 EPUB/TXT/PDF 样例书与初始阅读进度；真机测试启动时自动/显式装载该隔离书库，使书架与书脊有真实数据。
  - **验收标准（DoD）**：真机 TET07/TET08/TET09（对应 T20/T24/T25）不再因无书可点而阻塞；测试可看到书籍详情、开始阅读与书脊状态。

- [ ] **T59：将 `VplibRuntime` 与阅读/导航/同步运行链路真正接入 Android 宿主**
  - **前置依赖**：T47, T48, T49, T53
  - **目标路径**：`app/src/main/java/com/vplib/ui/library3d/LibraryViewModelHost.kt`、`app/src/main/java/com/vplib/MainActivity.kt`、`rust-core/crates/vplib-ffi/src/{lib.rs,vplib.udl,android_jni.rs}`
  - **实现要求**：`LibraryViewModelHost` 不再传入 `runtime = null`，通过 UniFFI 实例化并注入 `VplibRuntime`；实现并接线 `navigate_to_shelf`、`open_book_in_reader`、`apply_incremental_sync`、场景事件回调与阅读器状态回调，替换所有空桩；保证 JNI 线程安全与生命周期释放。
  - **验收标准（DoD）**：真机点击书架/开始阅读/退出/搜索等操作日志可看到对应 Rust 运行时调用与回调；Rust/Android 端无未处理异常。

---

