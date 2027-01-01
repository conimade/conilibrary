# 问题记录：常用书架浮层在非图书馆首页持续显示

## 作者
- DeepSeek（OpenCode）

## 现象
- **环境**：Windows 桌面端 ConiLibrary。
- **操作步骤**：从图书馆首页进入分类书架（L2）、拉出图书详情或进入阅读（L3）。
- **预期结果**：「常用书架」快捷列表只在图书馆首页（L1 总览）显示。
- **实际结果**：`draw_overlays` 在任意场景都调用 `category_panel::draw`，左侧「常用书架」浮层在 L2/详情/阅读场景中一直显示。

## 根因
- **核心原因**：分类索引与常用书架浮层没有根据当前场景状态控制显隐。
- **代码定位**：`rust-core/crates/vplib-desktop/src/ui/mod.rs` 的 `draw_overlays` 无条件调用 `category_panel::draw`；`category_panel::draw` 始终同时绘制 `draw_pinned_shelf` 与 `draw_category_legend`。

## 修复
- **修改方案**：`category_panel::draw` 增加 `show_pinned_shelf` 参数，仅在 `SceneState::OverviewL1` 时绘制「常用书架」浮层；21 类分类索引继续保留。
- **代码变更**：
  - `rust-core/crates/vplib-desktop/src/ui/category_panel.rs`：`draw` 根据 `show_pinned_shelf` 决定是否调用 `draw_pinned_shelf`。
  - `rust-core/crates/vplib-desktop/src/ui/mod.rs`：`draw_overlays` 传入 `controller.scene.state() == SceneState::OverviewL1`，并新增回归测试 `pinned_shelf_overlay_only_appears_in_library_overview`。
- **边界处理**：仅改变浮层绘制时机，不修改置顶数据、搜索或阅读逻辑。

## 本机验证
- **自动化测试**：`cargo test -p vplib-desktop-lib -j 1 pinned_shelf_overlay_only_appears_in_library_overview` 通过。
- **手动验证场景**：
  1. 首页 L1 仍显示「常用书架」与分类索引。
  2. 进入 L2 分类书架后「常用书架」浮层消失，分类索引仍在。
  3. 拉出图书/阅读界面不再被常用书架浮层遮挡。
