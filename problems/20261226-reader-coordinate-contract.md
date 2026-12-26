# 问题记录：阅读页渲染层与手势交互层坐标换算分散导致边距错位与双页中缝加倍

## 现象
- **环境**：Windows 桌面端 / Android 端阅读器排版内核 `vplib-reader` 与 `vplib-desktop`
- **操作步骤**：
  1. 为阅读页面配置非对称四向安全边距（如 `top=44, bottom=28, left=24, right=24`）或使用宽屏双页对开模式。
  2. 观察正文/代码块渲染位置，并在正文首字或代码块上点击、划词、右键复制。
- **预期结果**：正文与装饰框准确位于四向安全边距内；点击、划词与代码块拾取与视觉文字位置完全一致；双页中缝仅保留一份 gutter 留白。
- **实际结果**：渲染层与命中索引各自通过 `(page_size - layout_size) / 2` 推断内容框原点，非对称上下边距被居中近似；双页配置左右各应用完整边距导致中缝留白加倍；`code_block_at` 与溢出代码行判定也在多处手写 padding 减法，形成坐标偏移风险。

## 根因
- **核心原因**：`PageLayout` 只保存内容框尺寸，没有持久化内容框在视口（或双页半屏）中的真实原点；渲染层、划词索引和交互入口分别重复推导 origin，且推导公式仅支持对称边距。
- **代码定位**：
  - `rust-core/crates/vplib-reader/src/layout.rs`：`LayoutConfig`、`PageLayout`、`finish_page`
  - `rust-core/crates/vplib-reader/src/dual_page.rs`：`dual_page_layout_config`、`AdaptiveSpreadLayout::apply_with_toggles`
  - `rust-core/crates/vplib-reader/src/render_pass.rs`：`build_page_plan` 的 `padding_x/padding_y`
  - `rust-core/crates/vplib-reader/src/selection.rs`：`GlyphHitBoxIndex::from_page_layout`
  - `rust-core/crates/vplib-desktop/src/ui/reader_hud.rs`：`code_block_at`、`point_on_overflow_code_row`
- **诊断佐证**：非对称配置 `content_height = viewport_height - top - bottom`，而旧居中公式得到 `(viewport_height - content_height) / 2 = (top + bottom) / 2`，与真实 `padding_top` 不一致；双页旧配置左右均设置完整 `padding_x`，中缝实际为 `2 * padding_x`。

## 修复
- **修改方案**：以 `PageLayout::content_origin` 作为唯一内容框原点，在排版分页时由 `LayoutConfig` 写入；所有渲染与交互层统一调用 `PageLayout::viewport_to_content` / `content_to_viewport`（以及 `LayoutConfig` 同名兼容方法）。
- **代码变更**：
  ```rust
  pub struct PageLayout {
      pub content_origin: [f32; 2],
      // ...
  }
  pub fn viewport_to_content(&self, x: f32, y: f32) -> (f32, f32) {
      (x - self.content_origin[0], y - self.content_origin[1])
  }
  pub fn content_to_viewport(&self, x: f32, y: f32) -> (f32, f32) {
      (x + self.content_origin[0], y + self.content_origin[1])
  }
  ```
  - 单页：`content_origin = (padding_left, padding_top)`。
  - 双页：`dual_page_layout_config` 令 `padding_left` 为外侧边距、`padding_right` 为半个中缝 gutter；偶数左页原点 `padding_left`，奇数右页在右半屏局部原点为 `padding_right`，即整屏绝对原点 `page_mid_x + gutter * 0.5`。
  - `render_pass::build_page_plan` 与 `selection::GlyphHitBoxIndex::from_page_layout` 直接读取 `layout.content_origin`。
  - 桌面端 `code_block_at`、`point_on_overflow_code_row` 调用 `page.viewport_to_content`，测试中坐标构造改用 `content_to_viewport`。
  - `AdaptiveSpreadLayout` 在模式/视口切换时同步重算单双页水平边距并维护 `dual_page` 标记。
- **边界处理**：`content_origin` 保留非对称垂直边距；裁剪与命中仍限定在页面内容框内；双页左右页内容宽度一致，右页不重复叠加整屏边距；旧测试夹具补齐显式 `content_origin` 保持既有渲染断言。

## 本机验证
- **自动化测试**：
  - `cd rust-core && cargo check --workspace` 通过。
  - `cargo test --workspace` 全部通过（`vplib-reader` 104 个单元测试 + 7 个 golden 测试，`vplib-desktop` 95 个单元测试等）。
  - 新增 `layout::tests::viewport_and_content_conversions_hit_first_glyph_with_asymmetric_insets`：非对称边距下，将首行首字形内容中心经 `content_to_viewport` 转为视口中心后传给 `GlyphHitBoxIndex::hit_test`，精确命中同一 `char_offset`。
  - 新增 `layout::tests::dual_page_origins_share_half_gutter_instead_of_doubling_margins`：验证双页左右页原点、半中缝复用及左右页内容宽度一致。
- **构建与部署**：Rust workspace 编译与测试通过。
- **手动验证场景**：
  1. 非对称四向边距单页：首行正文与代码块不再贴边，页眉/页脚隔离带保留自定义上下边距。
  2. 1360×910 双页模式：左右页内容框分别从外侧与半中缝起排，中缝留白不再加倍。
  3. 桌面端右键代码块/点击正文：拾取位置与渲染字形中心一致，无固定像素偏移。
