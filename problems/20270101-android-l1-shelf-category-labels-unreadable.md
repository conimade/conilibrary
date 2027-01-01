# 问题记录：Android Library 首页 L1 图书馆书架顶分类名不可读（看似未显示）

## 作者
  - DeepSeek（DeepSeek V4.1 Flash），OpenCode Agent

## 现象
- **环境**：Android 13，OnePlus 7 Pro（GM1910，1080×2340 竖屏），ConiLibrary v2.2.0（`app-library`，arm64-v8a）。
- **操作步骤**：打开 ConiLibrary 进入首页 L1 3D 图书馆概览。
- **预期结果**：21 个分类书架顶部显示清晰可读的分类铭牌（如“文学与小说”“计算机与互联网”）。
- **实际结果**：书架上沿仅出现细小的白色横条，文字被压缩到约 5–7 像素高，肉眼无法辨认分类名，用户反馈为“书架顶没显示分类名”。

## 根因
- **核心原因**：分类铭牌与文字确实已经烘焙并提交 GPU 绘制（日志 `L1 shelf category labels ready: shelves=21 vertices=198`），但尺寸沿用书架 AABB 推算：牌宽约 2.2–3.1m，再由 5 字中文约 5:1 的宽高比反推高度仅约 0.6–0.8m。竖直牌面与 58° 俯视相机视线夹角导致纵向再被 `cos(58°)≈0.53` 透视压缩，最终在 1080px 竖屏概览下文字高度只有约 5–7px，视觉上等同于未显示。
- **代码定位**：`rust-core/crates/vplib-renderer/src/l1_labels.rs` 的 `ShelfLabelAtlas::build_quad_vertices`（原 `quad_w = (size.x.max(size.z) * 0.62).clamp(2.2, 4.6)`、`max_h = 1.05`）与 `ShelfLabelAtlas::push_vertical_plaque`（牌面保持世界竖直、法线朝 +Z）。
- **诊断佐证**：
  - Android logcat：`L1 shelf category labels ready: shelves=21 vertices=198 atlas=1024x1024`，排除字体加载失败或图集为空。
  - 导出图集确认 21 个分类名栅格化完整、清晰；真机截图放大后可见白色牌面与极小的文字笔画，证实是投影尺寸问题而非缺失渲染。

## 修复
- **修改方案**：将书架分类铭牌放大到固定上限（宽 8.0m、高 2.4m，按文字宽高比等比适配），并把牌面沿固定 L1 概览相机的 up 轴后仰（使用 `DEFAULT_PITCH_DEGREES = 58°` 计算上沿方向 `(0, cos pitch, -sin pitch)`），使牌面垂直于默认视线，消除纵向透视压缩；同时保持铭牌底边锚定在书架顶面。
- **代码变更**：
  - `rust-core/crates/vplib-renderer/src/l1_labels.rs`
    - 新增 `PLAQUE_MAX_WIDTH = 8.0`、`PLAQUE_MAX_HEIGHT = 2.4`、`PLAQUE_STANDOFF = 0.05`。
    - `push_vertical_plaque` 改为倾斜面向概览相机，并按 `fit_quad` 保持文字宽高比。
    - 单元测试 `shelf_plaque_stands_upright_above_shelf_top` 更新为断言牌面高度充足且上沿向 -Z 后仰。
  - 重建 `app-library/src/main/jniLibs/arm64-v8a/libvplib_library.so`（`scripts/build-rust.ps1 -Component library -Abi arm64-v8a`）并重新打包 Debug APK。
- **边界处理**：仅调整 L1 标签顶点几何与共享渲染器代码，不涉及数据库、持久化格式、拾取 AABB 或 L2 书架；地面图例、入口等 `push_quad` 标签保持不变。Windows 端共用同一渲染器同步受益。

## 本机验证
- **自动化测试**：
  - `cargo test -p vplib-renderer l1_labels --manifest-path rust-core/Cargo.toml`：1 passed。
  - `cargo check --workspace --manifest-path rust-core/Cargo.toml && cargo test --workspace --manifest-path rust-core/Cargo.toml`：全工作区测试通过（vplib-renderer 66、vplib-scene 30、vplib-sync 33 等，0 failed）。
- **构建与部署**：`./scripts/build-rust.ps1 -Component library -Abi arm64-v8a` 成功；`./gradlew :app-library:assembleDebug` 成功；`adb install -r app-library/build/outputs/apk/debug/app-library-debug.apk` 安装成功。
- **手动验证场景**：
  1. GM1910 真机启动 ConiLibrary 进入 L1 图书馆，截图确认“文学与小说”“计算机与互联网”等 21 个分类名全部清晰可读、无相互遮挡。
  2. logcat 确认 `L1 shelf category labels ready: shelves=21 vertices=198 atlas=1024x1024` 且无异常/崩溃。
  3. 保留原有地面标签（“常用书架”“入口”“服务台”“阅读区”“图书分类索引”“北”）正常显示。
