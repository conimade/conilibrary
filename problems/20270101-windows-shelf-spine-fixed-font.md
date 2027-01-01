# 问题报告：Windows 书架侧封字体大小固定

## 问题

书架页面（L2）滚轮缩放时，书脊标题字号随书脊宽度变化（`spine_font_size(spine.rect.width())`），导致字体大小不断跳动。

## 解决方案

- `rust-core/crates/vplib-desktop/src/ui/l2_shelf.rs`：`spine_font_size` 改为无参函数，固定返回 `8.0`，不再依赖书脊像素宽度（含缩放）。
- 调用点 `draw_spine_titles` 与拖拽 ghost 处改为 `spine_font_size()`。
- 更新测试 `spine_font_size_is_fixed`。

## 验证

- `cargo check -p vplib-desktop-lib` 通过。
- `cargo test -p vplib-desktop-lib l2_shelf`：8/8 通过。
