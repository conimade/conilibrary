# 问题记录：Windows 桌面端阅读页缺少纸面缩放（滚轮缩放 / 双击复位）

## 现象
- **环境**：Windows 桌面端 `vplib-desktop`（winit + egui + wgpu），阅读视图 L3。
- **操作步骤**：进入阅读页后滚动鼠标滚轮。
- **预期结果**：参照 Android `ReaderContentScreen`，滚轮像推近/推远一张纸一样缩放整页视图（版式文字不变），快速双击恢复正常视图。
- **实际结果**：滚轮被用于翻页（`handle_wheel_delta`），无法缩放视图；也没有双击复位。

## 根因
- **核心原因**：桌面端读者 HUD 只实现了分页、选区与代码横向平移，没有页画布缩放/平移状态与渲染变换。
- **代码定位**：`rust-core/crates/vplib-desktop/src/main.rs` 的 `WindowEvent::MouseWheel`（L3 分支）调用 `handle_wheel_delta` 翻页；`rust-core/crates/vplib-desktop/src/ui/reader_hud.rs` 的 `draw()` 直接把页面计划按 1:1 绘制，`pointer_down/move/up` 只处理选区与点击翻页。
- **诊断佐证**：Android `ReaderContentScreen.kt` 已定义 `MIN_READER_ZOOM = 1f`、`MAX_READER_ZOOM = 4f`、`clampReaderPan`，桌面端无对应逻辑。

## 修复
- **修改方案**：
  1. 在 `ReaderHud` 中增加页画布 `zoom` / `pan` 状态（`screen = content * zoom + pan`），范围限制 `1.0..=4.0`，平移范围限制为 `viewport * (zoom - 1)`（与 Android 一致）。缩放只作用于渲染层，不触发重新分页，因此文字版式不变。
  2. 鼠标滚轮在阅读页改为以光标为中心缩放（`handle_wheel_zoom_lines` / `handle_wheel_zoom_pixels`），HUD 面板区域和横向溢出代码行滚动逻辑保持不变。
  3. 放大状态下左键拖动平移页面；单击不翻页、不弹菜单；快速双击（350ms 内、位移 ≤ 12px）调用 `reset_zoom_view()` 恢复正常视图。
  4. `draw()` 将页面与选区绘制到独立图层，并通过 `Context::set_transform_layer` 应用 `TSTransform::new(pan, zoom)` 整体缩放；暗色背景与菜单遮罩仍在非变换图层绘制。
  5. 翻页、跳转章节、改字号、窗口尺寸变化、打开/关闭会话时复位缩放视图。
  6. 指针坐标通过 `screen_to_content` 反向映射，保证放大后选区/代码块复制命中位置正确（放大状态下禁用选区）。
- **代码变更**：
  - `rust-core/crates/vplib-desktop/src/ui/reader_hud.rs`：新增缩放常量、`zoom`/`pan`/`pan_drag`/`last_zoom_click` 字段、`zoom_view_at`、`handle_wheel_zoom_lines`、`handle_wheel_zoom_pixels`、`reset_zoom_view`、`handle_zoomed_click`、`clamp_pan`、`screen_to_content`；更新 `draw()`、`pointer_down/move/up`、`code_block_at`、翻页/字号/缩放复位逻辑及设置面板提示文案。
  - `rust-core/crates/vplib-desktop/src/main.rs`：L3 滚轮分支改为调用缩放处理（保留代码行横向滚动与 HUD 区域保护）。
- **边界处理**：不修改数据库、文件格式或持久化结构；缩放仅存在于会话内存状态，不写入任何用户文件。

## 本机验证
- **自动化测试**：`cd rust-core && cargo check --workspace` 通过；`cargo test -p vplib-desktop reader_hud::tests` 16 项全部通过，新增 `wheel_zooms_reader_canvas_and_double_click_resets` 与 `zoomed_page_pans_with_clamped_drag_and_keeps_position`。
- **构建与部署**：未执行完整 Release 打包。
- **手动验证场景**：未在真机窗口里目视检查缩放后的显示效果（图层变换渲染需人工确认），需人工确认滚轮缩放、拖动平移与双击复位的手感。
