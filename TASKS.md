# 虚拟3D个人图书馆 App（V1.1）— AI Agent 超细粒度开发任务清单

> **Agent 全局执行协议（必读）**
> 1. **最高宪章**：开始任何操作前必须遵守根目录 `AGENTS.md` 中的《用户数据绝对安全规范》与《变更前强制确认机制》。
> 2. **原子化节奏**：每次仅领取并完成 **1 个 `[ ]` 任务**。单次变更严格限制在该任务指定的目标路径内，严禁顺手重构无关文件。
> 3. **验证门禁**：编码完成后必须执行对应的检验命令（Rust 侧 `cargo check/test` 或 Android 侧 `./gradlew testDebugUnitTest`），全部通过后再将该任务勾选为 `[x]`。
> 4. **已完成任务**：已勾选（`[x]`）的任务已移至 [`archives/complete_tasks.md`](archives/complete_tasks.md) 归档。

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

## 阶段十二：技术书排版内核补强（`vplib-reader`）

> 说明：以下任务来自 b32c4c9 审查中确认的 4 个缺口与 5 条补充建议。范围只限 `vplib-reader` 内存排版与渲染，不改数据库 Schema、不碰受保护目录。

- [ ] **T63：列表标记与悬挂缩进**
  - **前置依赖**：T21, T22
  - **目标路径**：`rust-core/crates/vplib-reader/src/{layout.rs,render_pass.rs}`
  - **实现要求**：
    1. 为 `ListItem` 在首行缩进处绘制标记：无序列表用 `•`，有序列表用 `{index}.`，标记宽度计入首行偏移。
    2. 后续折行与首行正文起始 X 对齐（悬挂缩进），折行不回到标记下方。
    3. 标记纳入渲染计划（装饰层或文本行），不破坏 `char_offset` 与选区坐标映射。
  - **验收标准（DoD）**：单元测试验证无序/有序列表首行有标记，折行后正文左缘对齐首行正文 X；`cd rust-core && cargo check --workspace && cargo test --workspace` 通过。

- [ ] **T64：图片等比缩放与整页适配**
  - **前置依赖**：T21, T23
  - **目标路径**：`rust-core/crates/vplib-reader/src/{layout.rs,render_pass.rs}`
  - **实现要求**：
    1. 图片占位矩形按原图宽高比等比缩放到版心宽度以内，不再固定为版心宽度 × `image_height`。
    2. 图片高度超过当前页剩余空间时整体移到下一页，不切断。
    3. 由渲染层上传纹理时回传真实像素尺寸，或在排版阶段读取图片头尺寸。
  - **验收标准（DoD）**：单元测试验证不同宽高比图片的矩形保持比例、不超出版心；图片不跨页切分；`cargo check/test --workspace` 通过。

- [ ] **T65：无着色代码块轻量语法高亮**
  - **前置依赖**：T21, T22
  - **目标路径**：`rust-core/crates/vplib-reader/src/{sanitizer.rs,Cargo.toml}`
  - **实现要求**：
    1. 当 `CodeBlock` 没有来自 HTML 的颜色 span 且带有 `language-*` 属性时，按语言用轻量规则（关键字/字符串/注释/数字）生成带颜色的 span。
    2. 不引入 WebView 或浏览器内核。
    3. 生成的 span 拼接后必须与原文逐字符一致，`char_offset` 顺序不变。
  - **验收标准（DoD）**：单元测试用无 span 的 `language-go` 代码块验证产生多种颜色且字符与原文一致；已有 HTML 着色不被覆盖；`cargo check/test --workspace` 通过。

- [ ] **T66：表格降级排版**
  - **前置依赖**：T21, T22
  - **目标路径**：`rust-core/crates/vplib-reader/src/{sanitizer.rs,layout.rs,render_pass.rs}`
  - **实现要求**：
    1. `<table>` 内每个 `<tr>` 作为一行，单元格之间保持固定列间距，不把整张表文字连成一段。
    2. 每个 `<tr>` 底部绘制一条 1px 浅色分隔线，表头可加粗。
    3. 不做复杂 HTML 网格引擎。
  - **验收标准（DoD）**：单元测试验证 2×2 表格生成按行的布局，每行有分隔线，单元格文字不相连；`cargo check/test --workspace` 通过。

- [ ] **T67：技术书黄金测试样本集**
  - **前置依赖**：T21, T22, T23
  - **目标路径**：`rust-core/crates/vplib-reader/tests/` 及测试样本资产
  - **实现要求**：
    1. 在 `tests/` 下加入 2~3 个测试样本（EPUB/TXT），覆盖多行缩进代码、超长单行代码、内联代码段落、夜间样式反转。
    2. 用纯 Rust 单元测试断言 `PageLayout` 坐标、字体族归属、`DecorationQuad` 数量与夜间配色映射。
    3. 测试不依赖模拟器或桌面窗口。
  - **验收标准（DoD）**：`cargo test -p vplib-reader` 秒级通过，覆盖上述 4 类场景。

- [ ] **T68：行内代码胶囊间距与命中范围**
  - **前置依赖**：T22, T23, T24
  - **目标路径**：`rust-core/crates/vplib-reader/src/{layout.rs,render_pass.rs,selection.rs}`
  - **实现要求**：
    1. 为行内代码 span 前后增加小间距（约 0.15em），让胶囊背景不压相邻字形。
    2. 划词与命中测试坐标与胶囊范围一致，左右内边距计入命中，不改变字符偏移。
  - **验收标准（DoD）**：单元测试验证行内代码前后间距大于 0，胶囊与相邻字形不重叠；选区高亮仍与字形坐标重合；`cargo check/test --workspace` 通过。
