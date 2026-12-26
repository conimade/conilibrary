# 问题记录：Windows 桌面端左右分页中间出现明显黑色竖纹

## 现象
- **环境**：Windows 桌面端 ConiLibrary，1360×910 双页对开阅读模式。
- **操作步骤**：打开任意 EPUB，在宽屏双页模式下阅读。
- **预期结果**：左右两页中间仅有轻微、柔和的书籍装订阴影。
- **实际结果**：书脊中缝附近出现多条明显的黑色竖纹/暗带，观感突兀。

## 根因
- **核心原因**：双页对开书脊阴影由 24 条半透明黑色竖条拼成，每条宽度额外加了 `0.5px` 与相邻条重叠；在半透明混合下重叠区域被重复叠加，形成一条条深色接缝。同时峰值不透明度 `0.55` 偏高、阴影半宽 `0.028` 偏宽，使竖纹更加明显。
- **代码定位**：`rust-core/crates/vplib-reader/src/dual_page.rs` 中的 `SPINE_GUTTER_STRENGTH`、`SPINE_GUTTER_HALF_WIDTH_FRACTION` 与 `SpineGutter::shadow_strips`；桌面端 `rust-core/crates/vplib-desktop/src/ui/reader_hud.rs` 的 `paint_page_plan` 将 `gutter_shadow_rects` 直接以半透明矩形绘制。
- **诊断佐证**：截图显示中缝处多条等距暗线，与 24 条 strip 的 `strip_w + 0.5` 重叠位置吻合。

## 修复
- **修改方案**：去掉相邻 strip 的重叠，使其精确对接；将峰值强度由 `0.55` 降到 `0.16`，半宽由 `0.028` 收窄到 `0.022`；同步更新 WGSL 着色器中的同构参数；更新单元测试断言并新增“strip 不重叠”断言。
- **代码变更**：
  - `dual_page.rs`：`SPINE_GUTTER_STRENGTH = 0.16`、`SPINE_GUTTER_HALF_WIDTH_FRACTION = 0.022`，`Rect::new(x, 0.0, strip_w, height)`。
  - `shaders/page_curl.wgsl`：`spine_gutter_shadow` 半宽 `0.022`，着色系数 `0.16`。
- **边界处理**：阴影仍居中对称并随距离平滑衰减；无正文时不绘制阴影；未涉及任何用户数据或数据库结构变更。

## 本机验证
- **自动化测试**：`cargo test -p vplib-reader dual_page` 全部通过（9 + 1 golden）。
- **构建与部署**：待桌面端重新编译运行后人工确认。
- **手动验证场景**：
  1. 双页模式中缝仅保留轻微柔和阴影，无竖纹。
