# 书架页面书脊不再显示阅读进度（Windows 端核查）

## 提出
- **提问人**：用户
- **任务**：`TASKS.md`：Windows Library app 书架页面，书的侧封，不用显示阅读进度。

## 现象
- **环境**：ConiLibrary V2.2 Windows 桌面端（egui `ui/l2_shelf.rs` L2 书架视图 + wgpu 3D L1 场景）
- **复现步骤**：
  1. 打开 ConiLibrary Windows 版，进入任意分类的 L2 书架页面。
  2. 观察书架上每本书的书脊（侧封）。
- **预期结果**：书脊只展示标题（及书签丝带/已读完微光），不展示阅读进度百分比。
- **实际结果**：Windows 书脊已只展示标题与高亮描边，无任何进度百分比文字或进度条；3D L1 场景书脊标签仅渲染书名与作者，进度仅通过红/金书签丝带与已读完微光圆点间接表达。

## 原因
- **核心原因**：Windows 端 L2 书架绘制逻辑（`draw_with_budget`）仅将 `SpineDraw`（标题）压入 `spine_draws` 并调用 `draw_spine_titles` 渲染标题；未绘制任何进度文本块。3D L1 场景的 `SpineLabelSpec` 仅含书名与作者，无进度字段，进度状态通过 `SPINE_FLAG_READING_RIBBON` / `SPINE_FLAG_READ_GLOW` 位掩码表达。
- **代码定位**：`rust-core/crates/vplib-desktop/src/ui/l2_shelf.rs` 的 `draw_with_budget` 与 `draw_spine_titles`；`rust-core/crates/vplib-renderer/src/atlas.rs` 的 `SpineLabelSpec`；`rust-core/crates/vplib-renderer/src/instancing.rs` 的 `SPINE_FLAG_READING_RIBBON`。
- **诊断佐证**：全文检索 `l2_shelf.rs` / `ui_overlay.rs` 未发现 `progress` 或百分比绘制；`cargo test -p vplib-desktop-lib l2_shelf` 8 项全部通过。

## 修复
- **修改方案**：Windows 端本就不显示阅读进度，无需代码改动；本次仅完成核查与验证，确保与 Android 端行为一致。
- **代码变更**：无代码改动。
- **边界处理**：不修改数据库、进度字段及同步逻辑；`BookDetailBottomSheet`/`book_detail.rs` 详情页仍保留阅读进度展示；书签丝带与拖拽换位行为不受影响。

## 本机验证
- **自动化测试**：`cd rust-core && cargo check -p vplib-desktop-lib` 通过；`cargo test -p vplib-desktop-lib l2_shelf` 8 项全部通过。
- **手动验证场景**：未在真机运行；建议构建后进入 L2 书架确认书脊无百分比文字且书签丝带正常。
