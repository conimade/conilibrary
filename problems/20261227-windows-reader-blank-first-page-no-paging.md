# 问题记录：Windows 桌面端点击书架图书进入阅读后首屏空白、点击页面无法翻页

## 现象
- **环境**：Windows 10/11，ConiLibrary 桌面端（`vplib-desktop`，winit + egui + wgpu，release 构建）。
- **操作步骤**：在书架（L2）点击书脊抽出图书，点击“开始阅读”进入 L3 阅读视图；随后尝试点击页面边缘或翻页。
- **预期结果**：进入阅读后立即显示可读正文；点击页面左侧/右侧或使用工具栏、方向键、滚轮均可翻页。
- **实际结果**：进入 L3 后显示空白书页（仅顶部标题/底部“第 1/1 页 · 1%”），看起来像无法阅读；阅读界面只支持工具栏按钮/键盘/滚轮翻页，鼠标点击页面本身没有任何翻页响应，用户点击页面无法翻页；退出后保存的阅读进度仍停在 `chapter 0, page 0`。

## 根因
- **核心原因一（空白首屏）**：多本 EPUB 的 spine 第一项是没有正文块的封面/扉页（`cover.xhtml` / `titlepage`，`blocks = 0`）。`ReaderHud::open_book_inner` 直接把数据库保存的 `(chapter_index, char_offset)`（新书为 `0, 0`）交给 `Paginator::open`，分页结果是一个 0 行的空白页，导致打开即“无字可读”。若首章只有空块/分隔线也同样如此。
- **核心原因二（点击翻页缺失）**：桌面端 L3 的左键按下/抬起只用于 `SelectionController` 文本选择，`pointer_up` 在无选区时直接返回；没有实现阅读器常见的“点击页面左/右区域翻上一页/下一页”。另外顶部阅读工具栏未限制最大宽度，长书名会把它撑出窗口两侧（截图可见“返回 L2 Esc”被裁切），进一步影响可操作性。
- **代码定位**：
  - `rust-core/crates/vplib-desktop/src/ui/reader_hud.rs`：`open_book_inner`、`pointer_down`/`pointer_move`/`pointer_up`、`ReaderHud::draw` 顶部工具栏。
- **诊断佐证**：用 `vplib-reader` 探针读取本机书库两本 EPUB，chapter 0 分别为 `blocks=0` 的空白页；桌面端 `ReaderHud` 在 `1360×910` 下实机截图显示进入 L3 即为空白页，点击“下一页”后才显示第 1/2 页正文与封面图；临时端到端测试确认 `next_page()` 本身可正常跨章翻页。

## 修复
- **修改方案**：
  1. 打开图书时，若保存的锚点章节没有任何可读内容（空块/仅 Divider/空白文本），自动向后（其次向前）寻找第一个含文本、代码、表格或图片块的章节，并在 `Paginator::open` 之前用目标章节起始偏移作为新锚点，使优先队列同步分页目标章节，首屏直接显示正文。
  2. 在 L3 记录指针按下位置与拖动标志；无拖动的单击落在窗口左侧 25% 区域翻上一页，右侧 25% 区域翻下一页（中间区域保留点选/拖选文本，拖动超过阈值仍走划词选择，不影响浮动批注工具栏）。
  3. 限制阅读工具栏最大宽度并改用 `horizontal_wrapped`，同时截断过长的书名/页码标签，保证“上一页/下一页/返回 L2”在 1360 宽度窗口内始终可见。
- **代码变更**：
  - `rust-core/crates/vplib-desktop/src/ui/reader_hud.rs`：
    - 新增 `chapter_has_readable_content`，并在 `open_book_inner` 中跳过空白前导章节；
    - `ReaderHud` 新增 `press_origin` / `press_moved`，在 `pointer_down` / `pointer_move` / `pointer_up` 中区分点击翻页与划词拖动；
    - 顶部工具栏宽度自适应与标题截断；
    - 新增单测 `opening_skips_blank_leading_cover_and_edge_click_turns_pages`。
- **边界处理**：不涉及数据库 Schema、同步载荷或用户文件格式；仅改变会话内初始锚点与输入行为，退出 L3 时会把跳过后的真实阅读锚点正常持久化。划词拖动、代码块横向平移、工具栏按钮与键盘/滚轮翻页逻辑保持不变。

## 本机验证
- **自动化测试**：`cd rust-core && cargo check --workspace` 通过；`cargo test -p vplib-desktop` 96 passed / 0 failed；`cargo test -p vplib-reader -p vplib-scene` 全绿。
- **构建与部署**：本次完成源码修复与单元测试验证，未重新打包安装程序。
- **手动验证场景**：
  1. 使用真实 EPUB（首章为空封面）验证打开即定位到第一个可读章节，页面直接显示正文，不再停在空白封面页。
  2. 单测验证点击右侧 25% 区域翻到下一页/下一跨页，点击左侧 25% 区域返回上一页/上一跨页。
  3. 原有划词拖动测试仍通过，选区工具条与批注/书签流程不受影响。
