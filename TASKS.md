# 虚拟3D个人图书馆 App（V1.1）— AI Agent 超细粒度开发任务清单

> **Agent 全局执行协议（必读）**
> 1. **最高宪章**：开始任何操作前必须遵守根目录 `AGENTS.md` 中的《用户数据绝对安全规范》与《变更前强制确认机制》。
> 2. **原子化节奏**：每次仅领取并完成 **1 个 `[ ]` 任务**。单次变更严格限制在该任务指定的目标路径内，严禁顺手重构无关文件。
> 3. **验证门禁**：编码完成后必须执行对应的检验命令（Rust 侧 `cargo check/test` 或 Android 侧 `./gradlew testDebugUnitTest`），全部通过后再将该任务勾选为 `[x]`。
> 4. **已完成任务**：已勾选（`[x]`）的任务已移至 [`archives/complete_tasks.md`](archives/complete_tasks.md) 归档。

---

#  ConiLibrary 阅读器重排与页码定位修复任务清单（`tasks.md`）

 
## [ ] T-REFLOW-01：移除 `layout.rs` 中的“锚点强制断页”逻辑，恢复全章自然流式重排

* **目标文件**：`rust-core/crates/vplib-reader/src/layout.rs`
* **问题描述**：当前在调整字号/行距传入 `anchor_offset` 时，`build_flow_lines`、`append_inline_block` 和 `append_code_block` 会在 `anchor_offset` 处将段落/代码块硬劈成两半并强行插入 `force_page_break = true`。这在调小字号时会制造半空残页，调大字号时会制造单行鬼页，并破坏段落首行缩进与中文避头尾规则。
* **具体修改要求**：
  1. 在 `append_inline_block` 中，移除 `anchor_offset` 切分 `first_part` / `second_part` 的分支，始终将完整 `chars` 传入 `append_inline_run`。
  2. 在 `append_code_block` 中，移除 `anchor_offset` 切分 `first_part` / `second_part` 的分支，始终将完整 `chars` 传入 `append_code_run`。
  3. 在 `build_flow_lines` 中，将各 `SemanticBlock` 分支里的 `force_break_first` 统一设为 `false`（不再因 `anchor_offset == Some(*char_offset)` 强制插入分页符）。
  4. 保留 `paginate_chapter` 与 `paginate_chapter_cancellable` 的函数签名（保留 `anchor_offset: Option<u64>` 参数并标记为 `_anchor_offset` 以保持内部接口兼容）。
* **验收标准**：
  * 执行 `cargo test -p vplib-reader` 编译通过。
  * 任何字号下的整章分页均按自然视口高度填满换页，不再出现半空残页。

---

## [ ] T-REFLOW-02：修复 `find_page_for_offset` 跨页间隙空洞导致的“跳到章末” Bug

* **目标文件**：`rust-core/crates/vplib-reader/src/layout.rs`
* **问题描述**：当 `char_offset` 恰好落在相邻两页之间的换行符、段落分隔间隙或被跳过的前导空格上时，`PageLayout::contains_offset` 会对所有页面返回 `false`，导致 `find_page_for_offset` 跌落到兜底分支 `Some(pages.len() - 1)`，直接跳到本章最后一页并吞掉中间所有内容。
* **具体修改要求**：
  1. 重写 `pub fn find_page_for_offset(pages: &[PageLayout], offset: u64) -> Option<usize>`：
     * 若 `pages.is_empty()`，返回 `None`。
     * 使用二分查找 `let idx = pages.partition_point(|page| page.char_offset_start <= offset);` 找到第一个起始偏移严格大于 `offset` 的页面索引。
     * 返回 `Some(idx.saturating_sub(1))`（当 `offset` 落在某页内部、或落在某页与下一页之间的换行/段落间隙时，均稳定归属到前驱页面；当 `offset` 小于第 0 页起始偏移时安全返回 `0`）。
* **验收标准**：
  * 构造跨段落间隙（`page.char_offset_end == 149`、`page.char_offset_start == 151`）的测试用例，传入 `offset = 150` 时 `find_page_for_offset` 必须返回 `Some(0)` 而非最后一页。

---

## [ ] T-REFLOW-03：修复 `paginator.rs` 重排后锚点漂移并补充连续页码完整性测试

* **目标文件**：`rust-core/crates/vplib-reader/src/paginator.rs`（及 `layout.rs` 中受影响的旧测试）
* **问题描述**：
  1. `Paginator::change_layout` 在重排完成后将 `state.anchor.char_offset` 覆写为了新页面的 `page.char_offset_start`，导致用户连续多次调整字号（如 `18 -> 24 -> 28 -> 18`）时阅读锚点不断向上漂移。
  2. 原有单元测试仅断言新页首偏移等于旧锚点，未验证相邻页面之间内容连续无丢失。
* **具体修改要求**：
  1. 在 `Paginator::change_layout` 中：
     * 重排并计算出目标 `page_index` 后，保持 `state.anchor` 为原始 `anchor`（不覆写为新页的 `char_offset_start`），仅返回定位到的 `page_index`、`page` 和 `chapter_page_count`。
     * 在 `schedule_generation` 中将传给 `Job` 的 `anchor_offset` 设为 `None`（全章自然重排）。
  2. 更新 `layout.rs` 和 `paginator.rs` 中依赖“强制断页”的旧单元测试，并新增以下 3 个核心测试用例：
     * `reflow_preserves_all_characters_without_gaps`：验证任意字号重排后，所有页面拼接的字符数与原章节完全一致，不存在内容丢失或重复。
     * `find_page_handles_inter_paragraph_gap_offsets`：验证锚点落在段落间换行间隙时不会跳到章末。
     * `repeated_font_size_changes_keep_original_anchor_without_drift`：验证连续调整字号（`18.0 -> 24.0 -> 28.0 -> 14.0 -> 18.0`）后，始终准确落在包含原始 `anchor.char_offset` 的页面，且恢复原字号后能回到原页。
* **验收标准**：
  * 运行 `cargo test -p vplib-reader` 所有测试 100% 通过。

---

## [ ] T-REFLOW-04：统一修复宿主层（`vplib-desktop` 与 `vplib-ffi` / Android）重排后 UI 页码与双页对开对齐

* **目标文件**：
  * `rust-core/crates/vplib-desktop/src/`（阅读器状态与渲染模块）
  * `rust-core/crates/vplib-ffi/src/`（暴露给 Android 的 UniFFI 接口及回调状态）
  * `app/src/main/`（Android 阅读器 ViewModel / Compose 页面状态同步）
* **问题描述**：宿主层在收到 `change_layout` 返回的 `AnchorRelocation` 后，若未同步刷新当前页索引、未在双页模式下将左页对齐到偶数页索引（`page_index & !1`）、或在拖动字号滑块时逐帧覆盖初始锚点，会导致 UI 显示页码错乱、左右页内容错位或进度条闪烁。
* **具体修改要求**：
  1. **双页对齐**：在 `vplib-desktop` 与 `vplib-ffi`（或 Android 阅读器状态机）处理 `AnchorRelocation` 时，若当前处于双页对开模式（Spread Mode），强制计算 `left_page = relocation.page_index & !1`，右页为 `left_page + 1`（若未超出 `chapter_page_count`），并将宿主状态的 `current_page_index` 同步更新为 `left_page`。
  2. **视口宽度校验**：确认切换单页/双页或调整窗口尺寸触发 `change_layout` 时，双页模式下传入 `LayoutConfig.viewport_width` 的是单栏宽度（扣除中缝间距后除以 2），而非整屏宽度。
  3. **滑块拖动锚点锁定（Windows `vplib-desktop`）**：在 `egui` 字体大小滑块交互中，按下开始拖动时锁定初始 `ReadingAnchor`（或确保 `Paginator::change_layout` 不覆写 `state.anchor`），拖动结束后同步刷新总页数。
  4. **异步总页数兜底**：当 `paginator.total_pages()` 返回 `None`（后台低优先级章节尚未算完）时，UI 优先显示章内页码（`page_index + 1 / chapter_page_count`），待后台分页完成后再刷新全书总页数，禁止使用重排前的旧全书总页数。
* **验收标准**：
  * 运行 `cargo test --workspace` 全部通过。
  * 在桌面端（单页/双页模式）与 Android 端连续调大、调小字体时，当前阅读行始终留在当前屏幕内，页码与章节总页数实时同步且无内容截断丢失。

---

## [ ] T-REFLOW-05：全量回归验证与清理

* **目标文件**：整个 `rust-core` 工作区
* **具体修改要求**：
  1. 运行 `cargo clippy --workspace --all-targets` 消除新增警告。
  2. 运行 `cargo test --workspace` 确保 `vplib-reader`、`vplib-desktop`、`vplib-ffi` 等所有 crate 测试全部通过。
* **验收标准**：
  * 零编译错误、零测试失败，修改完成并输出变更摘要。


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

