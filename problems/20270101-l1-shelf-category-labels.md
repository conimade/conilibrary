# 问题记录：Windows/Android 图书馆视图书架顶部未清晰显示分类名

## 作者
- DeepSeek V4.1 Flash

## 现象
- **环境**：Windows 桌面端 ConiLibrary（`vplib-desktop`）与 Android `app-library`，共享 `vplib-renderer` 的 L1 图书馆总览渲染。
- **操作步骤**：启动应用进入 L1 图书馆视图，观察每个分类书架。
- **预期结果**：每个书架顶部立有分类名铭牌（如“文学与小说”“计算机与互联网”），在默认俯视相机下清晰可读。
- **实际结果**：分类标签虽已烘焙进图集，但被绘制为平躺在书架顶面（y 恒定）的四边形，且高度仅略高于顶面书本，视觉上难以辨识，不符合“书架头上显示分类名”。

## 根因
- **核心原因**：`ShelfLabelAtlas::build_quad_vertices` 对书架分类铭牌复用了地面/桌面用的水平四边形 `push_quad`，所有顶点 y 相同并沿 XZ 平面铺开；同时标签基准高度仅 `aabb.max.y + QUAD_LIFT + 0.05`，与 `l1_art.rs` 中书脊顶部 `SHELF_BOOK_Y = 2.25` 基本同高，容易被书本与木架顶面遮挡。
- **代码定位**：`rust-core/crates/vplib-renderer/src/l1_labels.rs` 中 `ShelfLabelAtlas::push_quad` 与 `ShelfLabelAtlas::build_quad_vertices` 的书架标签分支。
- **诊断佐证**：旧实现 `push_quad` 输出的 6 个顶点 y 坐标完全相同（平面水平放置）；新增单元测试断言竖立铭牌应同时具有底面 `base_y` 与高于书架顶部的顶边。

## 修复
- **修改方案**：为书架分类名单独新增 `push_vertical_plaque`，将铭牌垂直立于书架顶部并朝向南侧（+Z）总览相机；书脊顶部以上保留 `0.05` 高度偏移作为铭牌底边，高度按文字宽高比自适应并限制在 `1.05` 以内。地面、地标与图例标签继续使用原有水平 `push_quad`。
- **代码变更**：
  - `rust-core/crates/vplib-renderer/src/l1_labels.rs`：抽取 `fit_quad`；新增 `push_vertical_plaque`（顶边使用图集 uv 的顶部行，底边贴合书架顶部）；书架标签改用竖立铭牌；新增单元测试 `shelf_plaque_stands_upright_above_shelf_top`。
- **边界处理**：Windows 与 Android 共用 `vplib-renderer` 渲染管线，同一修复自动覆盖双端；不涉及任何数据模型、数据库或持久化格式变更；地标/图例标签布局与 L1 拾取 AABB 均未改变。

## 本机验证
- **自动化测试**：
  - `cargo test -p vplib-renderer l1_labels --manifest-path rust-core/Cargo.toml`：1 passed。
  - `cargo test -p vplib-renderer --manifest-path rust-core/Cargo.toml`：66 passed，0 failed。
- **构建与部署**：未执行整包安装验证；共享渲染 crate 单元测试全绿。
- **手动验证场景**：
  1. Windows L1 图书馆总览：21 个书架顶部均应出现竖立分类名铭牌（需启动应用目视确认）。
  2. Android `app-library` L1 总览：同上，由共享渲染管线直接生效。
  3. 原有“常用书架/入口/服务台/阅读区/图书分类索引/北”地面与桌面标签保持水平布局。
