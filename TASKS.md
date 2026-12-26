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

# 阶段二：段落缩进、段间距、行距与代码块对齐修复（`T-LAYOUT-01` ~ `T-LAYOUT-04`）

## [ ] T-LAYOUT-01：修复段落首行缩进（2em 像素级对齐、防全角空格重复叠加及段内软回车误判）

* **目标文件**：`rust-core/crates/vplib-reader/src/layout.rs`
* **问题描述**：
  1. 当前首行缩进硬编码为 `base_size * 2.0`，但实际 CJK 汉字宽度 `cjk_width` 在部分字体下与 `base_size` 存在微小偏差，导致第 1 行第 1 字与第 2 行第 3 字无法垂直对齐。
  2. 当 EPUB 文本本身已包含全角空格 `　　`（`\u{3000}`）且 CSS 同时开启 `first_line_indent` 时，会产生 4 个汉字宽的双重缩进。
  3. `append_inline_run` 按 `\n` / `\r` 拆分段落并仅对首段应用缩进，部分 EPUB 源码中的软回车会导致首行缩进丢失或截断。
* **具体修改要求**：
  1. 在 `build_flow_lines` 的 `SemanticBlock::Paragraph` 分支中：
     * 使用 `measurer.width('中', base_style, base_size) * 2.0` 计算精确的 2em 缩进宽度。
     * 检测段落首个非空字符是否以全角空格 `\u{3000}` 开头（或前两个字符为 `\u{3000}\u{3000}`），若是则自动禁用额外的 `first_line_indent`（设为 `0.0`），避免重复缩进。
  2. 在 `append_inline_run` 中，将非代码模式（prose）下的段内单个 `\n` / `\r` 视为空白符规范化处理（CJK 字符间直接连接，拉丁字符间保留单空格），不再因 HTML 源码换行把一个 `<p>` 拆成多段。
* **验收标准**：
  * 新增单元测试验证：带 `first_line_indent` 的普通段落第 1 行第 1 字与第 2 行第 3 字的 `x` 坐标误差 `< 0.05px`；自带 `　　` 的段落不会出现 4 字符超宽缩进。

---

## [ ] T-LAYOUT-02：优化段落间距（Block Gap）与行距（Line Height）稳定性

* **目标文件**：`rust-core/crates/vplib-reader/src/layout.rs`（及 `sanitizer.rs` 若需传递段落 `margin_vertical`）
* **问题描述**：
  1. 普通段落（`Paragraph`）的默认段间距写死为 `base_size * 0.35`，在中文阅读场景下过于拥挤，且未优先尊重 EPUB CSS 定义的段落上下外边距。
  2. 默认 `line_height_multiplier = 1.6` 偏松散；且 `wrap_text_run` 直接使用 `max_size * line_height_multiplier` 计算整行高度，一旦行内出现稍大字号或行内元素，整行行距会突然撑高，造成同一段落内行距不均。
* **具体修改要求**：
  1. 将 `LayoutConfig::new` 中的默认 `line_height_multiplier` 调整为 `1.45`（兼顾中文阅读舒适度与单屏信息密度）。
  2. 在 `build_flow_lines` 中，将 `SemanticBlock::Paragraph` 的默认 `block_gap` 从 `base_size * 0.35` 调整为 `base_size * 0.65`（约 0.65 倍字号，形成清晰的段间呼吸感）。
  3. 在 `wrap_text_run` 中：
     * 基准行高固定为 `font_size * config.line_height_multiplier`，避免因行内个别样式微调导致整行高度跳变（仅当 `max_size > font_size * 1.15` 时才按比例扩展行高以防重叠）。
     * 在非代码模式（prose）下，折行后的行首除跳过半角空格 `' '` 外，不再因残余空白产生意外行首缩进。
* **验收标准**：
  * 运行 `cargo test -p vplib-reader` 通过，新增单元测试验证同一段落内包含混合样式时各行垂直步进（`line[i+1].y - line[i].y`）保持一致。

---

## [ ] T-LAYOUT-03：修复代码片段（`CodeBlock`）的 Tab 对齐、自动折行悬挂缩进与强制左对齐

* **目标文件**：`rust-core/crates/vplib-reader/src/layout.rs`
* **问题描述**：
  1. `CodeBlock` 中的 `\t` 制表符未按 4 空格制表位（Tab Stop）展开，导致混合 `\t` 与空格缩进的代码无法垂直对齐。
  2. 开启 `code_block_wrap = true` 时，长代码行折行后的第 2..N 行直接回到行首顶格排列，丢失了该行原有的缩进层级；且 `wrap_text_run` 在 `code_mode` 下优先按空格断行，可能将前导缩进空格单独切分。
  3. `build_flow_lines` 末尾的 `apply_text_alignment` 允许 `CodeBlock` 继承外层容器的 `TextAlign::Center` / `Right`，导致代码块每行各自居中或右对齐，彻底破坏代码缩进结构。
* **具体修改要求**：
  1. **强制左对齐**：在 `build_flow_lines` 计算 `(align, left_bound, right_bound)` 时，对 `SemanticBlock::CodeBlock` 强制固定为 `(TextAlign::Left, style.padding_left(), ...)`，绝不继承居中或右对齐。
  2. **Tab 制表符按 4 列展开**：在 `collect_code_chars` 中按物理行维护当前列计数器 `col`；遇到 `\t` 时，计算 `spaces = 4 - (col % 4)`，展开为 `spaces` 个宽度为空格宽度的 `TextChar`（它们的 `char_offset` 均绑定到原始 `\t` 的偏移以保持划词与锚点映射准确），`col += spaces`。
  3. **自动折行保留前导缩进**：
     * 在 `append_code_run` 处理单条物理代码行 `segment` 时，统计开头连续空格的总宽度 `leading_indent`，并将其上限钳制为 `(content_width - code_indent - right_indent) * 0.4`。
     * 在 `wrap_text_run`（或 `append_code_run`）中，使该物理行折行后的第 2..N 行起始 `x` 坐标自动加上 `leading_indent`（悬挂缩进），且断行搜索 `space_pos` 跳过前导缩进空格区域（仅在 `pos > leading_space_count` 范围内查找空格断点）。
* **验收标准**：
  * 新增单元测试验证：
    1. 包含 `\t` 与 4 空格混合缩进的代码块第 2 列字符 `x` 坐标完全一致；
    2. 带 4 空格缩进的长代码行在窄屏折行后，第 2 行起始 `x` 坐标等于第 1 行第 5 个字符（首个非空字符）的 `x` 坐标；
    3. 即使外层样式传入 `TextAlign::Center`，代码块所有行依然保持左对齐与层级缩进。

---

## [ ] T-LAYOUT-04：排版修复全量回归与现有测试适配

* **目标文件**：`rust-core/crates/vplib-reader/src/layout.rs` 及工作区内引用默认行高的测试
* **具体修改要求**：
  1. 检查并更新因默认行高（`1.6 -> 1.45`）或段间距（`0.35 -> 0.65`）调整而触发页数微变的既有断言。
  2. 运行 `cargo clippy --workspace --all-targets` 和 `cargo test --workspace` 确保全部通过且无新增警告。
* **验收标准**：
  * 全工作区零编译警告、零测试失败，输出完整变更摘要。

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

