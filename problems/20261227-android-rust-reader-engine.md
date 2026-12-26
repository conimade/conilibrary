# 阅读器事件：Android EPUB 阅读页丢失全部排版样式（标题字号/居中、粗体、首行缩进、段距）

## 现象
- **环境**：Android 端 `com.vplib`，Compose 阅读器（`ReaderContentScreen`），EPUB 电子书
- **复现步骤**：
  1. 导入带 CSS 样式表的 EPUB（如章节标题 `h1` 居中、`p { text-indent: 2em; }`、`span.jiacu { font-weight: bold; }`）。
  2. 进入 L3 阅读页打开该书。
- **预期结果**：Android 阅读页应呈现与 Rust `vplib-reader` 排版内核一致的样式（标题放大居中、粗体标签、段首 2em 缩进、段落间距）。
- **实际结果**：所有文字以同一种纯文本样式铺开，标题不放大不居中、粗体丢失、无首行缩进，段落之间无间距。

## 原因
- **发生原因**：
  1. 初始问题：Android 走的是旧的 Kotlin 路径：`LibraryViewModel.loadReaderDocument` 调用 `BookTextLoader.load`（正则剥离 HTML 得到纯文本）再 `paginate`，完全没有调用共享 Rust `vplib-reader` 排版引擎；纯文本分页后样式信息已不可恢复。
  2. 首次修复后真机复测又暴露两个问题：
     - 旧的 `librust_core.so` 未与重新生成的 UniFFI Kotlin 绑定一起打包进 APK，导致 `VplibRuntime` 初始化失败、`runtime` 为 null，报“Rust 排版引擎未初始化”。
     - 原生库更新后，Rust `layout.rs` 在 Android 上抛 `"no default font found"`：`cosmic-text` 按 `Style::Italic` 精确匹配字体面，而 Android 系统往往只有正体 CJK 字体（如 `NotoSansCJK-Regular.ttc`），匹配列表为空触发 panic。
- **代码定位**：
  - `app/src/main/java/com/vplib/ui/library3d/LibraryViewModel.kt` 的 `loadReaderDocument`
  - `app/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt`
  - `rust-core/crates/vplib-ffi/src/vplib.udl` / `lib.rs` / `reader_bridge.rs`
  - `rust-core/crates/vplib-reader/src/layout.rs` 的 `configure_system_fonts` / `attrs_for_style`
- **问题验证**：用真实 EPUB 验证 Rust `vplib-reader::load_epub` 输出 `SemanticBlock` 正确包含样式；真机 logcat 依次复现 `no default font found` panic，修复后真机成功打开正文并渲染标题/代码块样式。

## 修复
- **修复方法**：将 Android 阅读器改为强制消费 Rust `vplib-reader` 排版引擎结果，纯 Kotlin 文本加载降级为不可用时的兜底。
  - 在 UniFFI 契约 `vplib.udl` 中增量新增 `ReaderInlineSpanDto`/`ReaderBlockDto`/`ReaderPageDto`/`ReaderBookDto` 与 `VplibRuntime.load_reader_book(file_path, viewport_width, viewport_height, font_size, line_height, code_block_wrap, show_code_line_numbers)`（仅新增，不修改既有接口与数据库 Schema）。
  - Rust `vplib-ffi` 新增 `reader_bridge.rs`：调用 `vplib_reader::{load_epub, load_txt}` 与 `paginate_chapter`，把 Rust 已解析的块级样式（标题级别/对齐/字号比例/首行缩进/左右缩进/段距/粗斜体/等宽）和行内 span 样式（粗体/斜体/颜色/上下标/代码/字号比例）映射为每页 DTO。
  - Android 新增 `ReaderLayoutModels.kt` 完成 DTO → `ReaderPage`/`ReaderBlock`/`ReaderInlineSpan` 转换；`LibraryViewModel` 在打开/改变字号/视口尺寸时携带真实视口与字体参数请求 Rust 重新分页，并用全局 `char_offset` 锚定阅读位置，同时兼容旧版本章节内局部偏移记录，避免进度漂移。
  - `ReaderContentScreen` 在页面存在 Rust `blocks` 时按块渲染 `AnnotatedString`：标题字号缩放与居中、段落首行 2em 缩进、段前段后间距、左缩进、粗体/斜体/颜色/上下标/等宽代码、引用块、列表标记、分隔线；同时保留旧纯文本渲染分支以兼容既有单测和缓存数据。
  - 重新生成 Kotlin UniFFI 绑定，并用 `scripts/build-rust.ps1` 重编 `app/src/main/jniLibs/arm64-v8a/librust_core.so`，再重新执行 `assembleDebug` 确保 APK 内实际打包新 `.so`。
  - 修复 Rust 字体初始化：`configure_system_fonts` 在目录枚举失败时直接加载常见系统字体路径，并且无论是否命中偏好字体都保证 `serif`/`sans-serif` 指向字体库中真实存在的 family；`attrs_for_style` 不再用 `Style::Italic` 做精确字体匹配（斜体信息仍保留在 `TextStyle` 中由宿主渲染），避免 Android 无斜体 CJK 字体时 panic。
- **边界处理**：未修改任何数据库表结构与既有 UDL 方法；旧 `ReaderPage(chapterIndex, startCharOffset, chapterTitle, text)` 通过默认参数 `blocks = emptyList()` 保持源码兼容；旧进度偏移通过章节起始偏移检测无损换算；Rust 加载/排版错误通过 `ReaderBookDto.error` 透传给 Android 展示，不静默丢失用户数据。

## 验证
- **自动化验证**：
  - `cargo test -p vplib-ffi --lib`：13 passed（含新增 `reader_bridge` 的 EPUB 样式分页、错误文件、小视口分页用例）。
  - `cargo check --workspace` 通过；`cargo test --workspace` 通过（曾出现 10MB 小说首屏分页性能用例 91ms 偶发超时，单独重跑 0.34s 通过）。
  - `.\gradlew.bat testDebugUnitTest`：BUILD SUCCESSFUL（含新增 `ReaderLayoutModelsTest` 与既有阅读器/ViewModel 测试）。
  - `.\gradlew.bat assembleDebug`：BUILD SUCCESSFUL。
- **构建产物**：`scripts/build-rust.ps1` 成功生成 `app/src/main/jniLibs/arm64-v8a/librust_core.so`（18.06 MB，超出 10MB 提示阈值）。
- **真机验证**（OnePlus 7 Pro GM1910，Android 真机）：
  1. `adb install -r app-debug.apk` 覆盖安装，启动日志显示 `VplibRuntime: initialized api_version=1.1.0`。
  2. 打开《A Practical Guide to Go》并点击“开始阅读”，logcat 无 `no default font found` / `无法打开正文` 报错，页面正常显示 `Chapter 3 / 3.2 Defer, Panic, and Recover`、等宽代码块与上一页/下一页页码。
  3. 截图确认 Rust 排版返回的块级样式已在 Compose 中生效（大号加粗标题、代码块背景与等宽字体、正文排版）。

## 追加问题：启用 Rust 排版后正文页底溢出、需要纵向滚动

### 现象
- 阅读页（如《穷查理宝典》旧分页第 65/491 页、代码较多的英文技术书）最后一段/代码块被底部页码栏遮住，或内容高度超过可视区域需要上下滚动。
- 通过 `uiautomator` 实测：正文 `ScrollView` 底部到达 `y=2232`，而底部页码栏从 `y=2208` 开始，末行文字 `bounds=[72,2020][1008,2232]` 与页码栏重叠。

### 原因
1. **行高倍数不一致**：Compose 渲染写死 `lineHeight = fontSize * 1.55`，而请求 Rust 分页传的是 `1.5`，每行多出约 3.3%，多行累计后整页溢出 1 行以上。
2. **视口高度使用魔法数**：请求分页使用 `maxHeight - 48.dp`，与实际 `weight(1f)` 正文区域（扣除页码栏与 2dp 上下内边距）不一致。
3. **块级间距基准错误**：Compose 把 `marginTopEm` 乘以缩放后的标题字号，而 Rust `block_gap` 始终按基础字号 `font_size` 计算。
4. **代码块/引用块盒模型与 Rust 不一致**：
   - Rust 对 `pre` 默认使用 90% 字号、CSS padding（如 12/16px）和 `margin_vertical` px 间距；桥接层此前把代码块字号按 100% 输出、间距固定 0.5em，Compose 又写死 `10dp/8dp` padding。
   - 引用块 Rust 通过 `border_left + padding_left` 定位，桥接层却强制 `left_indent_em=1.5` 且 Compose 再叠加 `10dp` start padding。
   - 被分页截断的代码块/引用块在 Rust 中切边 padding 为 0，Compose 仍绘制完整 padding。

### 修复
- `ReaderContentScreen.kt`：
  - 定义共享常量 `READER_LINE_HEIGHT_MULTIPLIER = 1.55f`，Rust 分页请求与 Compose `lineHeight` 同源。
  - 用实际正文 `BoxWithConstraints` 的 `constraints` 宽度与高度（扣除内部 2dp vertical padding）请求分页，去掉 `48.dp` 魔法数。
  - 块间距统一按基础 `fontSizeSp * marginTopEm` 计算；代码块/引用块按 Rust 下发的像素级 padding/border 转换为 dp 后渲染。
- `vplib.udl` / `dto.rs` / `reader_bridge.rs`（仅增量新增字段，不改数据库与既有接口）：
  - `ReaderBlockDto` 新增 `padding_top_px/padding_right_px/padding_bottom_px/padding_left_px/border_left_px`。
  - 桥接层按 Rust `BlockStyle` 输出 CSS 盒模型像素值；代码块默认字号回退 90%，`pre/blockquote` 的 `margin_vertical` 按 CSS px 换算；跨页截断时按块起止位置清零切边 padding/首块 margin。
- `ReaderLayoutModels.kt` 映射新增字段；`ReaderLayoutModelsTest` 更新构造参数。
- 新增 Rust 单测 `exposes_rust_code_and_quote_box_metrics` 校验代码块 90% 字号与 padding/border 输出。

### 验证
- `cargo check --workspace`、`cargo test --workspace` 全部通过；`vplib-ffi` 新增桥接单测通过。
- `.\gradlew.bat testDebugUnitTest assembleDebug`：BUILD SUCCESSFUL。
- 真机覆盖安装后复测：
  - 《A Practical Guide to Go》24 页逐页检查，所有页面 `ScrollView` 底部最大 `2156 < 2208`（页码栏顶部），无溢出滚动；第 24 页代码块 + 列表排版完整显示。
  - 《穷查理宝典》第 67/505 页末段 `bottom=2158`，完整显示无遮挡，无需纵向滚动。
