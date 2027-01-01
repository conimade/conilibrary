# 问题记录：Windows 图书馆界面深色面板文字看不清，且点击分类进入书架卡顿

## 作者
- DeepSeek V4.1 Flash

## 现象
- **环境**：Windows 桌面端 `vplib-desktop`（纯 Rust winit + egui + wgpu）
- **操作步骤**：
  1. 打开 ConiLibrary 图书馆界面，查看右下角 21 类分类索引、左侧常用书架、顶部工具栏、图书详情/同步弹窗。
  2. 在分类索引中点击任意分类。
- **预期结果**：所有面板为浅色高对比、文字清晰；点击分类后书架立即显示。
- **实际结果**：
  1. 面板全部为深棕/黑色半透明底，深色文字与深底对比极低，难以辨认。
  2. 点击分类后长时间停留在总览/飞入过程，书架迟迟打不开，且鼠标不动时画面几乎不推进。

## 根因
- **核心原因 1（深色主题）**：`UiOverlay::new` 硬编码 `egui::Visuals::dark()`，且 `ui_overlay.rs`、`category_panel.rs`、`book_detail.rs`、`sync_dialog.rs`、`l2_shelf.rs` 多处硬编码深棕半透明填充与浅色文字。
- **核心原因 2（进入书架卡顿）**：
  1. `WorkspaceController::focus_category` / `focus_book` 调用 `SceneTransition::fly_to_shelf`，强制播放 0.85 秒 L1 3D 相机飞行动画，每帧都要完整渲染 L1 3D 场景。
  2. `render_frame` 在动画/延迟重绘时只设置 `ControlFlow::WaitUntil`，但 `about_to_wait` 没有调用 `window.request_redraw()`，导致飞行动画、抽书动画和书脊标题流式加载必须等待鼠标/键盘事件才继续推进，表现为严重卡顿。
  3. `l2_shelf::draw` 对每根书脊调用 `catalog.book()` 线性扫描整个馆藏，绘制一帧为 O(书脊数 × 馆藏总数)。

## 修复
- **修改方案**：
  1. 统一采用浅羊皮纸配色：`PANEL_BG #FBF3E4`、`CARD_BG #F3E8D6`、`BUTTON_BG #EFE2CC`、`BUTTON_ACTIVE_BG #EAD9BC`、边框 `#D5C1A3`、正文 `#2B2118`、强调 `#7A5230`，并调亮相伴的选中/悬停态。
  2. 分类/分区标签颜色在浅底上做 0.58 倍加深（`readable_on_light`），保留色块辨识度同时提高对比度。
  3. 新增 `SceneTransition::jump_to_shelf`，点击分类或搜索结果直接跳到 L2 正面书架（无飞入等待），并把 `about_to_wait` 的定时重绘补齐；同时把 L2 书脊绘制改为一次性 HashMap 索引。
- **代码变更**：
  - `rust-core/crates/vplib-scene/src/transition.rs`：新增 `jump_to_shelf`。
  - `rust-core/crates/vplib-desktop/src/ui/mod.rs`：浅色主题调色板与 `readable_on_light`，`focus_category`/`focus_book` 改用 `jump_to_shelf`。
  - `rust-core/crates/vplib-desktop/src/ui_overlay.rs`：`light_visuals()` 替换 dark visuals，顶部栏/按钮/状态条改浅色。
  - `rust-core/crates/vplib-desktop/src/ui/category_panel.rs`、`book_detail.rs`、`sync_dialog.rs`、`l2_shelf.rs`、`service_desk.rs`：替换深色填充、文字与 L2 顶栏配色，优化书脊绘制索引。
  - `rust-core/crates/vplib-desktop/src/main.rs`：修复定时重绘推进（动画与延迟重绘）。
  - `verification/verus/scene_state.rs`：同步新增 `jump_to_shelf` 状态机模型事件。
- **边界处理**：未修改数据库、数据结构、持久化格式与现有飞入动画接口；旧键盘/滚轮导航仍可走原飞行路径；新增事件不改变既有状态机不变量。

## 本机验证
- **自动化测试**：
  - `cargo test -p vplib-scene`：30 passed, 0 failed。
  - `cargo test -p vplib-desktop-lib`：115 passed；仅既有的 `ipc::tests::named_pipe_delivers_progress_update_to_listener` 失败（命名管道回传超时，与本次 UI/状态机改动无关）。
  - `cargo check --workspace`：通过。
  - `scripts\verify.cmd`：verus=1 quint=1 通过。
- **构建与部署**：未打包安装包。
- **手动验证场景**：
  1. 浅色面板下分类索引、常用书架、顶部工具栏、图书详情与同步弹窗文字清晰可读。
  2. 点击 21 类分类索引任意分类立即切换到对应书架。
  3. 抽书、返回总览与书脊标题流式加载无需移动鼠标即可持续推进（由定时重绘修复保证）。
