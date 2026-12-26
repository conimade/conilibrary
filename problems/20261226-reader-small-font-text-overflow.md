# 问题记录：Windows 阅读器小字号段落（脚注）文字溢出书页右边界

## 现象
- **环境**：Windows 桌面端 ConiLibrary，1360 × 910 双页对开模式（`vplib-reader` + `vplib-desktop` egui 绘制）。
- **操作步骤**：打开一本含脚注（CSS 设置了较小字号，如 `font-size: 0.85em`）的 EPUB，翻到含脚注的页面。
- **预期结果**：脚注文字与正文一样在内容栏内换行，不越过页面中缝。
- **实际结果**：正文排版正常，脚注整行被画得更宽，越过左页右边界与书脊，伸入右页区域。

## 根因
- **核心原因**：排版阶段按每个字符自身的字号测量宽度并换行；但渲染计划把同一行所有字符合并为一个 `TextLinePlan`，由宿主用单个字号（`line.font_size`）绘制。`wrap_text_run` 中 `max_size` 以块基础字号（`font_size`）为初值，因此整段都是小字号的段落（例如脚注）仍得到 `line.font_size = 基础字号`。宿主按基础字号绘制小字号换行后的行，实际宽度按比例放大（如 1/0.8 = 1.25 倍），从而溢出页面。混排不同字号的同一行也存在相同问题。
- **代码定位**：
  - `rust-core/crates/vplib-reader/src/layout.rs` 的 `wrap_text_run`：`max_size` 初值取块基础字号。
  - `rust-core/crates/vplib-reader/src/render_pass.rs` 的 `build_page_plan`：整行 glyph 合并成一个 `TextSpanPlan` 列表，并统一按 `line.font_size` 生成单个 `TextLinePlan`。
- **诊断佐证**：截图里脚注行按小字号换行（每行 30+ 字），但绘制后每字宽度接近正文，累计超出页面内容宽度约 120+ 像素。

## 修复
- **修改方案**：
  1. 排版行字号改为实际放置字形的最大字号，不再继承块基础字号。
  2. 渲染计划按字形字号把一行拆分为多个 `TextLinePlan` 段，每段使用该段字号并从该段首字符的 x 坐标开始绘制。
- **代码变更**：
  - `layout.rs`：`wrap_text_run` 中 `max_size` 初值改为 `0.0`，`FlowLine.font_size` 使用 `max_size.max(1.0)`（行高仍按基础字号锁定）。
  - `render_pass.rs`：`build_page_plan` 记录 `run_font_size` / `run_start_x`，字号变化时切分文本段，并计算对应的 `max_width`。
  - 新增单元测试：`smaller_font_paragraphs_keep_their_glyph_size_in_render_plan`、`mixed_font_size_line_splits_into_separate_text_plans`。
- **边界处理**：上/下标仍走原有的 `script_lines` 分支，不受影响；正文字号段落拆分后只有一个段，行为不变；等高行距由 `line.height` 保持，不出现行高跳动。

## 本机验证
- **自动化测试**：`cargo test -p vplib-reader` 全部通过（108 个单元测试 + 7 个集成测试）；`cargo check --workspace` 通过（退出码 0）。
- **构建与部署**：未重新打包安装程序。
- **手动验证场景**：
  1. 未在真实界面上复看截图中的脚注页面，请重新构建桌面端后翻到该页确认脚注不再越过书脊。
  2. 含混合字号（正文 + 小字注释）的段落应正常换行。
