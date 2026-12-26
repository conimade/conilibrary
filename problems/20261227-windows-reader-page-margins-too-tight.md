# 问题记录：Windows 阅读页上下左右边距过窄，正文与页脚逼近窗口边缘

## 现象
- **环境**：Windows 桌面端 ConiLibrary（`vplib-desktop`，winit + egui + `vplib-reader`），默认 `1360×910` 双页模式。
- **操作步骤**：导入任意 EPUB/TXT，进入 L3 阅读视图，观察正文内容框与窗口四边的距离。
- **预期结果**：页面上、下、左、右均保留宽裕的留白，正文与底部页码不贴近窗口边缘。
- **实际结果**：`1360×910` 双页模式下顶部/底部仅 32px、外侧仅约 37px、中缝每侧仅约 19px；底部页码文字下沿距离窗口底边仅约 9px，视觉上四边都逼近极限。窗口高度变化重排时上下边距也不会随之更新。

## 根因
- **核心原因**：`dual_page_layout_config` 将上下安全区写死为 32px，横向留白比例偏小；`AdaptiveSpreadLayout::apply_with_toggles` 重排时只更新左右边距、未刷新上下边距；页脚纵坐标按旧的页脚背景条布局计算（`page_h - FOOTER_BAR_HEIGHT + 7.0`），紧贴底部。
- **代码定位**：
  - `rust-core/crates/vplib-reader/src/dual_page.rs` 中的 `horizontal_page_insets`、`dual_page_layout_config`、`AdaptiveSpreadLayout::apply_with_toggles`。
  - `rust-core/crates/vplib-reader/src/render_pass.rs` 中的 `build_page_plan` 页脚定位。

## 修复
- **修改方案**：提高横向与纵向留白比例并设置合理上下限；纵向边距按视口高度自适应并在每次重排时同步刷新；页脚上移到页脚安全区内。
- **代码变更**：
  - 双页横向：外侧 `page_width * 0.09`（钳制 40–84px），中缝半宽 `page_width * 0.055`（钳制 28–56px）；单页横向 `viewport_width * 0.09`（钳制 24–72px）。
  - 新增 `vertical_page_insets`：`viewport_height * 0.065`（钳制 36–72px），同时用于初始配置与重排。
  - 页脚 `y = (page_h - FOOTER_BAR_HEIGHT).max(0.0)`，距底边保留 16px 文字底部余量。
- **边界处理**：仅调整排版安全区几何与页脚位置，不涉及数据库、同步载荷或阅读锚点偏移逻辑；`1360×910` 实测顶部/底部约 59px、外侧约 61px、中缝每侧约 37px。

## 本机验证
- **自动化测试**：`cd rust-core && cargo test --workspace -j 1` 全部通过（vplib-reader 106 + 集成 7、vplib-desktop 98、其余各包全部通过）；新增 `reading_margins_are_generous_on_all_four_sides` 覆盖四边留白与高度变化重排。
- **手动验证场景**：
  1. `1360×910` 双页模式：正文与左右/上下边缘留白明显，页脚页码位于底部安全区内。
  2. 拉高/缩放窗口触发重排：上下边距随高度更新且阅读锚点保持。
