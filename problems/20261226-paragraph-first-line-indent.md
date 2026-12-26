# 阅读器段落首行缩进未精确对齐 2em，且全角空格/源码软回车导致缩进异常

## 现象
- **环境**：Windows 11 / Rust `vplib-reader` 布局引擎（`cargo test -p vplib-reader`）。
- **复现步骤**：打开带 `first_line_indent` 的中文段落；或打开正文自带 `　　` 且 CSS 开启首行缩进的 EPUB；或段落源码中因 HTML 格式化包含单个 `\n` / `\r` 换行。
- **预期结果**：首行缩进严格等于两个实际 CJK 字形宽度；自带全角空格的段落不重复叠加缩进；段内源码换行按空白规范化处理，不拆成多个段落。
- **实际结果**：缩进按 `base_size * 2.0` 硬编码，与实际字体 `cjk_width` 存在偏差；全角空格与 CSS 缩进叠加成约 4 字符宽；`append_inline_run` 遇 `\n`/`\r` 即拆段，后续片段丢失首行缩进。

## 原因
- **根本原因**：缩进宽度未使用字体实测字形宽度；未检测文本自带的全角空格前缀；prose 段落换行被当成硬分段落处理。
- **代码定位**：`rust-core/crates/vplib-reader/src/layout.rs` 中 `build_flow_lines` 的 `SemanticBlock::Paragraph` 分支与 `append_inline_run`。
- **问题验证**：通过新增单元测试复现三种场景，并确认修复后坐标与文本规范化结果符合预期。

## 修复
- **修改方案**：
  1. `Paragraph` 分支使用 `measurer.width('中', base_style, base_size) * 2.0` 计算 2em 首行缩进。
  2. 检查段落首个非空字符是否为 `\u{3000}`，若是则首行缩进设为 `0.0`。
  3. `append_inline_run` 对 prose 段内 `\n` / `\r`（含 CRLF、连续换行）做规范化：CJK 字符间直接连接，拉丁/非 CJK 边界保留单空格，首尾换行丢弃。
- **改动点**：`layout.rs` 新增 `is_cjk_prose_char` 辅助函数并调整上述布局逻辑。
- **边界处理**：仅影响 prose 内联流，代码块仍由 `append_code_run` 按物理行处理；文本偏移、选择锚点与换行处空格 `char_offset` 均保留。

## 验证结果
- **自动化测试**：`cargo test -p vplib-reader` 全部通过（96 个单元测试 + 7 个集成测试），新增 `first_line_indent_aligns_with_glyph_width`、`fullwidth_space_prefix_disables_extra_first_line_indent`、`prose_source_newlines_are_normalized_not_split_into_blocks`。
- **手工/边界验证**：确认 CRLF 与中英混排换行规范化输出 `"中文继续hello world"` 为单行。
