# 问题记录：CodeBlock 的 Tab 缩进未对齐、自动折行丢失悬挂缩进且会继承外层居中/右对齐

## 现象
- **环境**：Windows / Android 阅读器排版内核 `vplib-reader`（`layout.rs`）
- **操作步骤**：
  1. 打开包含 Tab 与 4 空格混合缩进代码块的书籍；
  2. 在窄屏或大字号下开启 `code_block_wrap = true`，使带前导缩进的长代码行折行；
  3. 代码块位于声明 `text-align: center/right` 的容器内。
- **预期结果**：Tab 按 4 列制表位对齐；折行后的续行与首行首个非空字符对齐；代码块始终左对齐并保留缩进层级。
- **实际结果**：`\t` 被当作普通单字符导致列错位；续行回到行首顶格；居中/右对齐样式被应用到代码块每一行，破坏缩进结构。

## 根因
- **核心原因**：
  - `collect_code_chars` 直接按原始字符输出 `\t`，没有按物理行维护列号并展开制表位；
  - `wrap_text_run` 在 `code_mode` 下仅支持统一 `left_indent`，续行没有悬挂缩进，且空格断点搜索会扫到前导缩进空格；
  - `build_flow_lines` 的 `(align, left_bound, right_bound)` 计算对 `CodeBlock` 复用了 `style.text_align` 或 span 对齐。
- **代码定位**：
  - `rust-core/crates/vplib-reader/src/layout.rs`：`collect_code_chars`、`append_code_run`、`wrap_text_run`、`build_flow_lines` 中 `SemanticBlock::CodeBlock` 分支。
- **诊断佐证**：新增的 3 项单元测试在修复前分别复现了 Tab 列偏移、续行 `x` 回到 `code_indent`、居中样式下 `line.x` 非 `padding_left`。

## 修复
- **修改方案**：
  1. `build_flow_lines` 对 `SemanticBlock::CodeBlock` 强制 `TextAlign::Left`，左/右边界仍由块内边距决定；
  2. `collect_code_chars` 维护每物理行列计数 `col`（换行归零），遇 `\t` 展开为 `4 - col % 4` 个宽度等于空格宽度的 `TextChar`，`char_offset` 绑定原 `\t` 偏移；
  3. `append_code_run` 统计物理行前导空格总宽度并按 `(content_width - code_indent - right_indent) * 0.4` 钳制，作为 `hanging_indent` 传入 `wrap_text_run`；续行 `x` 加上该悬挂缩进，代码断行的空格搜索起始位置跳过前导缩进空格区。
- **代码变更**：
  - `layout.rs`：`collect_code_chars` 新增 `col` 与 Tab 展开；`wrap_text_run` 新增 `hanging_indent` 参数与 `leading_space_count`；`append_code_run` 计算并传递悬挂缩进；`CodeBlock` 对齐元组强制左对齐。
- **边界处理**：`char_offset` 映射保持原始偏移，不影响划词/搜索锚点；非换行模式与既有代码行号、溢出平移逻辑不变；prose/表格调用 `wrap_text_run` 时传 `hanging_indent = 0.0`，行为不变。

## 本机验证
- **自动化测试**：`cargo test -j 1 --workspace` 全工作区通过（vplib-desktop 95、vplib-ffi 10、vplib-reader 101 + 7 集成、vplib-renderer 38、vplib-scene 29、vplib-sync 30 项测试全部通过）。
- **构建与部署**：`cargo test` 编译通过，无新增编译错误。
- **手动验证场景**：
  1. `code_block_expands_tabs_to_four_column_stops`：Tab 与 4 空格缩进第二列字符 `x` 坐标一致；
  2. `wrapped_code_line_preserves_leading_indent`：4 空格缩进长代码行折行后续行与首行首个非空字符对齐；
  3. `code_block_stays_left_aligned_when_style_requests_center`：外层/span 指定 `Center` 时所有行仍保持左对齐与层级缩进。
