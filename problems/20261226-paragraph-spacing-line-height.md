# 问题记录：段落默认段间距过窄且混合内联样式导致行距不均

## 现象
- **环境**：Windows 11 / Rust `vplib-reader` 排版引擎（`cargo test -p vplib-reader`）
- **操作步骤**：打开包含多个普通段落，或同一段落内包含不同字号/上下标等内联样式的 EPUB/TXT 章节。
- **预期结果**：段落之间保持舒适的 0.65em 呼吸间距；同一段落内各行垂直步进（`line[i+1].y - line[i].y`）一致，不因行内样式微调而突然撑高。
- **实际结果**：普通段落段间距写死为 `0.35em`，中文阅读偏拥挤；默认行高倍率 `1.6` 偏松散；`wrap_text_run` 以行内最大字号 `max_size * line_height_multiplier` 计算整行高度，含稍大字号的行会被撑高，导致段内行距不均。

## 根因
- **核心原因**：段间距与行高倍率使用旧默认值；行高计算直接依赖每行实际的 `max_size`，没有以块基准字号锁定行高。
- **代码定位**：`rust-core/crates/vplib-reader/src/layout.rs` 中 `LayoutConfig::new`、`build_flow_lines` 的 `block_gap` 分支，以及 `wrap_text_run` 的 `line_height` 计算。
- **诊断佐证**：构造包含 `font_size_percent = 110` 内联 span 的段落，旧逻辑下含大字号 span 的行高变为 `19.8 * 1.6`，与普通行 `18.0 * 1.6` 不一致，相邻 y 步进出现差值。

## 修复
- **修改方案**：
  1. `LayoutConfig::new` 默认 `line_height_multiplier` 调整为 `1.45`。
  2. `build_flow_lines` 中仅 `SemanticBlock::Paragraph` 默认 `block_gap` 调整为 `base_size * 0.65`，`ListItem` 与 `TableRow` 保持 `0.35`。
  3. `wrap_text_run` 基准行高固定为 `font_size * config.line_height_multiplier`，仅当 `max_size > font_size * 1.15` 时才按 `max_size * multiplier` 扩展行高以防重叠。
  4. prose 折行行首继续跳过半角空格、裁剪行尾空格，避免残余空白造成意外行首缩进。
- **代码变更**：`layout.rs` 中三处核心计算调整，并新增 `mixed_inline_styles_keep_uniform_line_spacing` 与 `paragraph_block_gap_uses_065_em` 单元测试。
- **边界处理**：上下标等缩小字号不改变行高；超过 1.15 倍的显著大字号仍按比例扩展行高避免重叠；列表项/表格行间距不受影响；`char_offset` 映射与选择锚点逻辑未改动。

## 本机验证
- **自动化测试**：`cargo test -p vplib-reader` 全绿（98 项单元测试 + 7 项集成测试），包含新增行距一致性与段间距断言。
- **手动/边界验证**：确认代码块换行、表格排版、上下标定位等原有测试无回归。
