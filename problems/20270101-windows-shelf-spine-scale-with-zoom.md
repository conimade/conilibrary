# 问题记录：Windows 书架放大到 8 倍时书脊标题相对书脊变小


## 作者
  - DeepSeek V4.1 Flash（OpenCode）

## 现象
- **环境**：Windows 桌面端 `vplib-desktop` L2 书架视图，窗口 1360×910。
- **操作步骤**：进入分类书架（L2），用滚轮放大书架至 8 倍。
- **预期结果**：书脊随缩放整体放大，侧封标题也应同步按比例放大，保持贴附在书脊上的视觉比例与可读性。
- **实际结果**：书脊被放大到原来的 8 倍，但侧封字仍固定为 8px，相对书脊显得越来越小，放大后几乎看不清。

## 根因
- **核心原因**：此前的修复（`c3ac1fb`）为避免滚轮缩放时字号跳动，把 `spine_font_size()` 改成固定返回 `8.0`，完全脱离书脊宽度/缩放倍率；书脊矩形由 `L2ShelfView.zoom` 线性放大，而标题字号不变，导致放大后文字与书脊比例严重失调。
- **代码定位**：`rust-core/crates/vplib-desktop/src/ui/l2_shelf.rs` 的 `spine_font_size`、`draw_spine_titles`、`draw_with_budget` 中的 `row_height_for`。
- **诊断佐证**：截图显示放大到 8 倍时书脊宽度约 100px 以上，而字形仅约 8px；原实现中 `row_height_for` 也只识别 `[8, 10, 12, 14]` 四个固定字号，其它字号会回退到 1.2 倍行高。

## 修复
- **修改方案**：让标题字号按书脊实际渲染宽度线性缩放（`round(width * 0.58) clamp(6..=160)`），书脊放大几倍、字号同步放大几倍；字号取整像素以复用 egui galley 缓存，配合既有的分帧流式布局预算避免卡顿。
- **代码变更**：
  - `spine_font_size(spine_width: f32) -> f32`：由书脊像素宽度计算整数像素字号，下限 6px，上限 160px，非法输入回退 8px。
  - `draw_spine_titles` 改为传入 `spine.rect.width()`。
  - `row_height_for` 统一使用 `spine_line_height(size)`，不再局限于 4 个固定字号。
  - 更新单元测试 `spine_font_size_scales_with_zoom_but_stays_bounded`。
- **边界处理**：滚动/平移不变的字号仍命中缓存；连续缩放时字号以 1px 粒度变化，整个书架标题由每帧 3ms 预算流式重排，不会阻塞 UI；拖拽 ghost 与高亮书脊共用同一尺寸计算逻辑。不改动数据库、持久化与 Android 端。

## 本机验证
- **自动化测试**：`cargo test -p vplib-desktop-lib l2_shelf` => 8 passed, 0 failed。
- **构建与部署**：`vplib-desktop-lib` 测试目标编译通过。
- **手动验证场景**：
  1. Windows L2 书架滚轮缩放至 8 倍，书脊标题随书脊同比例放大且仍裁剪在书脊内。
  2. 缩放回 1 倍或 0.5 倍，字号平滑跟随缩小，不越出书脊。
  3. 切换书架、拖拽书脊换位、悬停高亮时标题渲染与拾取正常。
