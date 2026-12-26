# 问题记录：跨页装饰背景框未严格钳制在内容框边界内，可能侵入页眉/页脚安全区

## 现象
- **环境**：Windows / Android 阅读器排版内核 `vplib-reader`
- **操作步骤**：为页面设置非对称上下安全边距；打开包含长代码块（`CodeBlock`）或长引用块（`Blockquote`）的章节触发跨页切分。
- **预期结果**：跨页两半背景框只延伸到内容框上下沿，页眉/页脚隔离带保持干净。
- **实际结果**：`finish_page` 中跨页前半截底部直接取 `content_height`、后半截顶部直接取 `0.0`，普通块底部 `last_line.y + height + padding_bottom` 也未做上界钳制；当行高/内边距或异常布局使框体超出内容框时，背景框可能越过 `content_height` 或出现负值。

## 根因
- **核心原因**：`finish_page` 计算 `box_top` / `box_bottom` 后未统一钳制到内容框 `[0.0, content_height]`，`box_top` 仅普通块做了 `.max(0.0)`，`box_bottom` 完全没有边界约束。
- **代码定位**：`rust-core/crates/vplib-reader/src/layout.rs` 的 `finish_page` 中 `block_boxes` 生成逻辑。
- **诊断佐证**：`box_bottom = content_height`（跨页）与 `last_line.y + last_line.height + padding_bottom`（非跨页）均未使用 `min/clamp`。

## 修复
- **修改方案**：在生成 `LayoutBlockBox` 前引入 `max_box_y = content_height.max(0.0)`，对 `box_top` 使用 `clamp(0.0, max_box_y)`，对 `box_bottom` 使用 `clamp(box_top, max_box_y)`；跨页前半截仍到达内容框下沿、后半截从内容框上沿开始，保持跨页视觉连续，同时绝不越出内容框。渲染层通过 `content_origin[1] = padding_top` 偏移，背景框因此被限制在 `[padding_top, viewport_height - padding_bottom]` 视口区间内，与上下安全区自然形成页眉/页脚隔离带。
- **代码变更**：
  ```rust
  let max_box_y = content_height.max(0.0);
  let box_top = if continues_from_previous { 0.0 } else { first_line.y - padding_top };
  let box_bottom = if continues_to_next_page { max_box_y } else { last_line.y + last_line.height + padding_bottom };
  let box_top = box_top.clamp(0.0, max_box_y);
  let box_bottom = box_bottom.clamp(box_top, max_box_y);
  ```
- **边界处理**：`content_height` 极端为 0 时不会触发 `clamp` panic；`box_top > box_bottom` 时取空框（不生成背景框）。

## 本机验证
- **自动化测试**：`cd rust-core && cargo test --workspace` 全部通过；`cargo clippy --workspace --all-targets` 执行成功。新增 `split_block_boxes_stay_inside_content_box_and_clear_header_footer_insets` 单元测试验证 `top=44, right=24, bottom=28, left=24` 非对称边距下跨页背景框 `y >= 0`、`y + height <= content_height`，视口坐标落在 `[padding_top, viewport_height - padding_bottom]` 内。
- **构建与部署**：Rust workspace 全量测试通过。
- **手动验证场景**：
  1. 设置 `padding_top = 44.0`、`padding_bottom = 28.0`，长代码块跨页时前半截背景框底部等于 `content_height`，对应视口底部为 `viewport_height - padding_bottom`。
  2. 后半截背景框顶部为 `0.0`，对应视口顶部为 `padding_top`，不会侵入页眉区域。
