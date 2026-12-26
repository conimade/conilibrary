# 问题记录：Windows 阅读器目录索面板高度不受控且目录文字居中

## 现象
- **环境**：Windows 桌面端 ConiLibrary（`vplib-desktop`，egui 0.31）
- **操作步骤**：打开任意 EPUB 进入阅读器，点击工具栏“目录 / 设置”打开目录索引面板
- **预期结果**：目录索引面板高度为整个视窗可见区域的 62%；目录条目文字左对齐
- **实际结果**：面板高度仅由内容与旧公式 `viewport[1] - 230` 决定，整体偏矮且未按比例约束；目录按钮文字居中显示

## 根因
- **核心原因**：滚动区最大高度使用了固定扣减公式，未按视窗比例设定；目录条目使用 `egui::Button`，egui 默认将按钮文字在矩形内居中绘制。
- **代码定位**：`rust-core/crates/vplib-desktop/src/ui/reader_hud.rs` 中 `conilibrary_reader_toc` 面板的 `ScrollArea` 与目录条目渲染逻辑。

## 修复
- **修改方案**：按 `viewport[1] * 0.62` 计算面板高度并约束 TOC 内容区最小/最大高度，滚动区高度随之计算；目录条目改为自绘可点击行，背景填充与悬停高亮保留，文字以 `Align2::LEFT_CENTER` 左对齐绘制。
- **代码变更**：`reader_hud.rs` 中新增 `panel_height`，调整 `ui.set_min_height` / `ui.set_max_height` 与 `ScrollArea::max_height`；用 `allocate_exact_size` + `painter` 替代 `egui::Button` 绘制目录行。
- **边界处理**：面板高度设置下限 240 防止极小窗口下塌陷；点击/选中/悬停行为与原实现一致，未改动设置子面板逻辑。

## 本机验证
- **自动化测试**：`cargo check -p vplib-desktop` 通过（仅既有 warning）
- **手动验证场景**：
  1. 打开含多章节 EPUB 的目录面板，高度约为视窗高度的 62%，列表可滚动
  2. 目录条目文字左对齐，选中项与悬停态高亮正常
