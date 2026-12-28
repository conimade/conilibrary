# 问题记录：Windows 端从 L1 图书馆界面点击书架进入 L2 书架视角时卡顿明显

## 现象
- **环境**：Windows 桌面端（`vplib-desktop`，纯 Rust winit + egui + wgpu）
- **操作步骤**：在 L1 3D 图书馆总览界面点击任意分类书架，等待飞入动画结束进入 L2 正面书架界面
- **预期结果**：飞入及进入 L2 书架视角应流畅
- **实际结果**：进入 L2 时出现明显卡顿，鼠标移动/重绘时也持续掉帧

## 根因
- **核心原因**：L2 书架界面 `ui/l2_shelf.rs::draw` 每一帧都对当前书架上的**所有书脊**逐字排版并绘制文字：
  1. 中文书名对每个字单独调用一次 `painter.text`，一本 8~10 字的书每帧产生 8~10 个独立文本形状和 Galley 布局（单个书架最多可容纳 386 本甚至更多书 → 每帧数千次文本布局）。
  2. 书脊字号取自每本书的宽度（`spine_width * 0.58`，连续浮点值），而 egui 的 Galley 缓存按精确的 `f32` 字号作为 key，导致不同宽度书籍几乎每本都是缓存未命中；首次进入 L2 时还会在 UI 线程同步光栅化大量中文字形图集。
  3. 英文/中英混排书名在 `fit_rotated_galley` 中从最长前缀逐个缩短重排，最坏 O(n²) 次文本布局。
  4. 缩放/平移后仍在绘制视口外的书脊，浪费布局与绘制开销。
- **代码定位**：`rust-core/crates/vplib-desktop/src/ui/l2_shelf.rs` 中的 `draw_spine_title`、`fit_rotated_galley` 与 `draw` 书脊循环。
- **诊断佐证**：用 386 本书的合成书架在 egui 无头环境中临时基准测试（debug 构建）：
  - 修复前：首次进入帧 124ms，后续每帧约 39.5ms，产生 2142 个形状；
  - 修复后：首次进入帧 80ms，后续每帧约 23ms（debug，未优化构建），形状减少到 1335 个；release 构建下后续帧开销远低于 1 帧预算。

## 修复
- **修改方案**：
  1. `spine_font_size` 将书脊字号量化到有限的偶数像素档位（8/10/12/14），稳定 Galley 缓存并减少首次中文字形图集光栅化档位。
  2. 中文竖排书名改为单个多行 `LayoutJob`（居中排布）一次性生成一个 Galley/文本形状，而不是逐字生成 N 个形状。
  3. `fit_rotated_galley` 改为二分查找最长可容纳前缀，从 O(n²) 次布局降为 O(log n)。
  4. 在绘制书脊前增加视口裁剪检查，跳过屏幕外书脊的文字布局与矩形绘制。
  5. 新增持久化字号缓存 `L2SpineTextCache`（挂在 `UiOverlay` 生命周期内，按 `shelf_id` + 目录 `revision` 分架缓存，标题或分类变更时自动失效，总条目数设上限 40,000）。
  6. 新增**流式载入**：进入书架/缩放产生未命中标题时，每帧仅用约 3ms 预算布局一部分书脊标题，其余标题在后续帧 `request_repaint_after(16ms)` 渐进补齐；已生成的 Galley 以 `Arc` 复用，预热后重绘不再重新排版。
  7. 补充字号量化、竖排单文本形状、流式载入与缓存复用回归单元测试。
- **代码变更**：`rust-core/crates/vplib-desktop/src/ui/l2_shelf.rs`（`spine_font_size`、`spine_text_key`、`layout_spine_galley`、`paint_spine_text`、`L2SpineTextCache`、`draw_spine_titles` 流式预算、重写 `fit_rotated_galley`、书脊循环裁剪与新增测试）；`rust-core/crates/vplib-desktop/src/ui_overlay.rs`（`UiOverlay` 持有 `L2SpineTextCache` 并传入 L2 绘制）。
- **边界处理**：未修改数据库、数据结构、场景状态机与拾取映射；书脊命中检测仍基于原有布局几何，缩放/平移/切换书架行为不变；缓存仅存于 UI 内存，不写盘。

## 本机验证
- **自动化测试**：`cargo test --manifest-path rust-core/Cargo.toml -p vplib-desktop` → 119 passed, 0 failed；`cargo check --workspace` 通过。
- **构建与部署**：未打包安装程序；随下一次 Windows 构建生效。
- **手动验证场景**：
  1. 点击 3D 图书馆中任意分类书架进入 L2，观察飞入结束后的首帧与持续重绘是否流畅；
  2. 在 L2 滚轮缩放、拖动平移，确认书脊文字正常、无越界渲染；
  3. 中文竖排、英文旋转书名与高亮书脊显示正常。
