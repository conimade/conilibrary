# 问题记录：阅读页面无法设置非对称四向安全边距且重排时边距丢失

## 现象
- **环境**：Windows / Android 阅读器排版内核 `vplib-reader`
- **操作步骤**：
  1. 为页面顶部页眉与底部页脚分别设置不同的安全边距。
  2. 调整阅读字号或缩放窗口触发重排。
- **预期结果**：页眉、页脚和左右外边距可独立配置并在重排后保留。
- **实际结果**：`LayoutConfig` 仅支持对称的 `padding_x` / `padding_y`，且重排逻辑通过 `dual_page_layout_config` 重新调用 `LayoutConfig::new`，导致自定义边距被重置。

## 根因
- **核心原因**：布局配置模型只有对称内边距，内容框尺寸计算写死为 `2.0 * padding_x/y`；自适应重排直接重新生成整份配置而非基于当前生效配置克隆修改。
- **代码定位**：`rust-core/crates/vplib-reader/src/layout.rs` 中的 `LayoutConfig`、`content_width()`、`content_height()`；`rust-core/crates/vplib-reader/src/dual_page.rs` 中的 `AdaptiveSpreadLayout::apply_with_toggles`。
- **诊断佐证**：`LayoutConfig` 字段仅有 `padding_x` / `padding_y`；`apply_with_toggles` 每次调用 `dual_page_layout_config(width, height, font_size)`。

## 修复
- **修改方案**：将 `LayoutConfig` 扩展为独立四向边距字段，保留 `with_padding` 兼容接口并新增 `with_insets`；内容框尺寸按四向边距计算；自适应重排基于当前 `LayoutConfig` 克隆后更新视口、字号与代码块开关。
- **代码变更**：
  ```rust
  pub padding_top: f32,
  pub padding_bottom: f32,
  pub padding_left: f32,
  pub padding_right: f32,
  ```
  ```rust
  pub fn content_width(&self) -> f32 {
      (self.viewport_width - self.padding_left - self.padding_right).max(1.0)
  }
  ```
  并在 `apply_with_toggles` 中改为 `let mut config = self.config.clone();` 后修改字段。
- **边界处理**：所有边距通过 `max(0.0)` 钳制；内容宽高保持最小 `1.0`；`with_padding(x, y)` 语义兼容原有调用点。

## 本机验证
- **自动化测试**：`cd rust-core && cargo check --workspace` 通过；`cargo test --workspace` 全部测试通过。新增 `asymmetric_insets_define_content_box_and_survive_font_size_change` 单元测试验证非对称边距与字号调整后边距保留。
- **构建与部署**：Rust workspace 编译检查通过。
- **手动验证场景**：
  1. 设置 `top=44.0, bottom=28.0, left=24.0, right=24.0`，`content_width()` 得到 `viewport_width - 48`，`content_height()` 得到 `viewport_height - 72`。
  2. 在配置上调用 `with_font_size(26.0)` 后，四向边距与内容框尺寸保持不变。
