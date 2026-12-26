# 虚拟3D个人图书馆 App（V1.1）— AI Agent 超细粒度开发任务清单

> **Agent 全局执行协议（必读）**
> 1. **最高宪章**：开始任何操作前必须遵守根目录 `AGENTS.md` 中的《用户数据绝对安全规范》与《变更前强制确认机制》。
> 2. **原子化节奏**：每次仅领取并完成 **1 个 `[ ]` 任务**。单次变更严格限制在该任务指定的目标路径内，严禁顺手重构无关文件。
> 3. **验证门禁**：编码完成后必须执行对应的检验命令（Rust 侧 `cargo check/test` 或 Android 侧 `./gradlew testDebugUnitTest`），全部通过后再将该任务勾选为 `[x]`。
> 4. **已完成任务**：已勾选（`[x]`）的任务已移至 [`archives/complete_tasks.md`](archives/complete_tasks.md) 归档。

---

## 阶段十四：语法高亮增强与交互体验升级（`vplib-reader`）

- [ ] **T75：定义列表与上/下标支持**
  - **前置依赖**：T21, T22
  - **目标路径**：`rust-core/crates/vplib-reader/src/{sanitizer.rs,layout.rs,render_pass.rs,selection.rs}`
  - **实现要求**：
    1. `sanitizer.rs` 中 `<dl>` 不再按普通容器直接展开：每个 `<dt>` 生成加粗独立段落，每个 `<dd>` 生成左缩进（约 2em / 24px，或按 CSS `margin-left`）的独立段落，保持原有顺序与 `char_offset` 连续。
    2. `<sup>` / `<sub>` 生成带 `superscript` / `subscript` 标记的行内 span；`layout.rs` 对这类 span 缩小字号（约 0.7 倍）并做基线上/下偏移（约 0.35em），不改变字符序列与 `char_offset`。
    3. 行高与选区命中框覆盖偏移后的字形。
  - **验收标准（DoD）**：单元测试验证 `<dt>`/`<dd>` 分成独立块且 `<dd>` 左缩进大于 `<dt>`；`x<sup>2</sup>` 文本为 `x2` 且 span 带上标标记、选区坐标与字形一致；`cd rust-core && cargo check --workspace && cargo test --workspace` 通过。

- [ ] **T76：跨行语法高亮状态机与语言标记兼容**
  - **前置依赖**：T65
  - **目标路径**：`rust-core/crates/vplib-reader/src/sanitizer.rs`
  - **实现要求**：
    1. `detect_code_language` 在现有 `language-*`、`lang-*`、`data-lang`/`data-language` 之外，兼容 `class="sourceCode go"`、`class="brush: go"`（或 `brush:go`）、`highlight-source-go`、`<pre class="go">` 等常见标记；仅接受已知语言族，未知语言回退纯文本。
    2. 轻量高亮改为跨行状态机：`/* ... */` 块注释跨行维持注释色直到 `*/`；反引号/三引号多行字符串跨行保持字符串色，其中的关键词与注释符不再误着色；字符串内的 `//`、`#` 不当作注释。
    3. 生成 span 拼接后必须与原文逐字符一致，`char_offset` 顺序不变；已有 HTML 着色不被覆盖。
  - **验收标准（DoD）**：单元测试覆盖多行块注释、多行字符串、字符串内注释符与 `brush: go` / `sourceCode go` 标记；`cargo check/test --workspace` 通过。

- [ ] **T77：代码块语言角标与复制整段代码查询接口**
  - **前置依赖**：T65
  - **目标路径**：`rust-core/crates/vplib-reader/src/{render_pass.rs,layout.rs,selection.rs,lib.rs}`、`rust-core/crates/vplib-desktop/src/ui/reader_hud.rs`、`app/src/main/java/com/vplib/ui/reader/`（如需改 `vplib.udl` 等受保护文件，须先按 `AGENTS.md` 第 2 节获得批准）
  - **实现要求**：
    1. 渲染计划：`CodeBlock` 带 `language` 时在代码块盒右上角绘制半透明语言角标（大写，如 `GO`、`RUST`），不遮挡代码首行文字。
    2. 提供查询 API（如 `code_block_at(page, x, y)`，返回语言与整段代码文本），文本与清洗后的 `CodeBlock.text` 逐字符一致，供宿主实现“复制整段代码”到系统剪贴板。
    3. 桌面端悬停/右键与移动端长按菜单调用该 API 复制代码；不引入 WebView，不改数据库结构。
  - **验收标准（DoD）**：单元测试断言含 `language` 的代码块渲染计划出现角标矩形、查询 API 返回正确语言与文本；`cargo check/test --workspace` 通过（Android 侧另行 `./gradlew testDebugUnitTest` 通过）。

- [ ] **T78：代码块折行/横向滚动与行号显示开关**
  - **前置依赖**：T68
  - **目标路径**：`rust-core/crates/vplib-reader/src/{layout.rs,dual_page.rs,render_pass.rs}`、`rust-core/crates/vplib-desktop/src/ui/{reader_hud.rs,mod.rs}`、`app/src/main/java/com/vplib/ui/reader/`
  - **实现要求**：
    1. 阅读设置新增“代码块折行 / 横向滚动”与“显示代码行号”两个开关（默认折行、默认不显示行号）；设置持久化复用现有无损迁移机制，不改已有字段含义，禁止破坏性迁移。
    2. 关闭折行时代码行按字符级单行排版，超出部分标记为横向溢出并由交互层支持横向平移；开启时保持现有字符级折行。
    3. 开启行号时在代码块左侧绘制右对齐行号（不计入选区、不改变 `char_offset` 与 `CodeBlock.text`），代码正文相应缩进。
  - **验收标准（DoD）**：单元测试验证两种模式的行数与溢出标记、行号字形不参与选区映射、原有 `char_offset` 定位不变；`cargo check/test --workspace` 通过。

- [ ] **T79：真实 EPUB 全链路黄金测试与跨端 `char_offset` 零偏差校验**
  - **前置依赖**：T63, T64, T65, T66, T67, T68
  - **目标路径**：`rust-core/crates/vplib-reader/tests/{golden_tech_book.rs,fixtures/}`（现有 `tech_code.epub`、`tech_long_line.epub` 为真实 ZIP 样本，可在其基础上扩充或新增完整样本）
  - **实现要求**：
    1. 新增或扩充测试样本（如 `tests/fixtures/sample_tech.epub`）：`container.xml → content.opf → 多个 CSS（含 @import）→ 多章 XHTML`，覆盖制表符缩进代码、超长无空格单行、行内代码、无序/有序列表、表格、带真实文件头的图片、`<dl>`、`<sup>`。
    2. 集成测试走 `load_epub → Paginator` 与双页布局，断言 CSS 样式生效、代码字体族为等宽、语法颜色存在、列表/表格/图片排版成功。
    3. 全链路字符校验：各章 span 文本拼接与源文本关键片段一致、`char_offset` 严格递增且连续；对每个字形 `char_offset` 调用 `glyph_at_offset` / `hit_test` 往返一致；单页与双页模式下锚定同一 `char_offset` 可见且偏移值不变。
  - **验收标准（DoD）**：`cd rust-core && cargo test -p vplib-reader --test golden_tech_book` 通过；`cargo check --workspace && cargo test --workspace` 通过。

---

## 阶段十三：真实 EPUB 解析补全与视觉打磨（`vplib-reader`）

- [ ] **T71：表格自适应列宽与按行跨页重复表头**
  - **前置依赖**：T66
  - **目标路径**：`rust-core/crates/vplib-reader/src/{sanitizer.rs,layout.rs,render_pass.rs}`
  - **实现要求**：
    1. 表格行携带列结构（单元格文本、是否表头、列数），不再只用 4 个空格把整行拼成一个段落；`char_offset` 连续且逐字符可映射。
    2. 按各列内容长度权重分配列宽，限制单列在版心宽度的 15%~60%，单元格内独立折行，文字不溢出右边界、列与列不重叠。
    3. 按行分页：一行尽量不拆，超出一页高度时才拆；长表跨页时在新页顶部重绘最近一次表头行（`<thead>` / `<th>` 行），每行底部保留分隔线。
  - **验收标准（DoD）**：单元测试验证 4 列不同长度内容不越界、30 行表格跨页且后续页顶部有表头行、行内文字 `char_offset` 连续；`cargo check/test --workspace` 通过。

- [ ] **T72：跨页代码块/引用块视觉连续性收尾**
  - **前置依赖**：T65
  - **目标路径**：`rust-core/crates/vplib-reader/src/{layout.rs,render_pass.rs}`
  - **实现要求**：
    1. 现状：布局层已有 `starts_block` / `ends_block`、`rounded_top` / `rounded_bottom` 与首末段 padding 逻辑，渲染层已按 `rounded_top` / `rounded_bottom` 决定圆角；本任务补齐断缝。
    2. 跨页上半块背景盒底边延伸到页面版心底边，下半块背景盒顶边延伸到版心顶边，避免两段之间出现空白缝隙；仍只在起始段保留顶部圆角、结尾段保留底部圆角，中间段无上下 padding。
    3. 不改变行坐标、跨页分页点与选区映射。
  - **验收标准（DoD）**：单元测试断言跨页代码块两段盒矩形分别贴合版心底边与顶边、圆角标志正确；`cargo check/test --workspace` 通过。

- [ ] **T73：暗黑模式前景色保色相亮度提亮**
  - **前置依赖**：T22
  - **目标路径**：`rust-core/crates/vplib-reader/src/render_pass.rs`
  - **实现要求**：
    1. 现状：`adapt_ink_color` 已对暗色文字做最低亮度钳制，但把所有暗色统一替换为灰色 `#D8D8D8`，丢失语法高亮色相；改为按 WCAG 相对亮度计算与所在底色的对比度：低于 4.5:1（大号文字 3:1）时在 HSL/OKLab 中只提升明度、保留色相与饱和度，直到达标或接近白色上限。
    2. 浅色主题下过亮（近白）文字做反向压暗，同样保留色相；不做全局反相。
    3. 夜间纯黑背景、`#f5f5f5` 代码块背景映射等既有主题测试保持通过。
  - **验收标准（DoD）**：单元测试断言 `#000080` 在深色底上的结果与背景对比度 ≥ 4.5 且蓝色分量高于红色分量（非灰）；`cargo check/test --workspace` 通过。

- [ ] **T74：标题防孤儿行（keep-with-next）**
  - **前置依赖**：T21
  - **目标路径**：`rust-core/crates/vplib-reader/src/layout.rs`
  - **实现要求**：
    1. 分页放置 `Heading` 块时，若该标题不是锚定/强制分页块，且当前页剩余高度不足以同时容纳标题全部行与其后第一行正文（按后一块首行行高计算），则将标题整体推到下一页顶部。
    2. 标题为章节最后一块或标题自身超出一页时不触发。
    3. 锚定 `char_offset` 落在标题上时仍保证标题可见。
  - **验收标准（DoD）**：单元测试验证页面剩余高度仅够标题时标题移到下一页且下一页首行是标题、不产生空页；`cargo check/test --workspace` 通过。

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

