# 问题记录：L1 首页书架顶部未显示分类名（Android 构建链路核查 + Windows 流式重绘修复）

## 作者
- DeepSeek (V4.1 Flash)

## 现象
- **环境**：ConiLibrary（Android 通过 `build.cmd` 选项 3 构建并安装；Windows 桌面端）。
- **操作步骤**：进入 L1 图书馆首页查看书架顶部文字。
- **预期结果**：书架顶部显示 21 个分类中文名标牌。
- **实际结果**：反馈为未显示分类名。同时需要核查 `build.cmd` 选项 3 是否存在构建脚本问题。

## 根因
- **Android 构建链路核查**：
  - `build.cmd` 无参进入 `tools/build_gui.ps1`，选择 3 时生成任务执行 `scripts/build-v2.ps1 -Choice 3`。
  - `scripts/build-v2.ps1` 的 `Build-Android` 会先调用 `scripts/build-rust.ps1 -Component all`（始终用 `cargo ndk` 重建 `libvplib_library.so` / `libvplib_reader.so`），再执行 `gradlew :app-library:assembleDebug :app-reader:assembleDebug`。
  - 实测 `build.cmd 3` 与 `tools/build_gui.ps1 -Choice 3` 均成功，APK 内 `lib/arm64-v8a/libvplib_library.so` 的 SHA-256 与 `app-library/src/main/jniLibs/arm64-v8a/libvplib_library.so` 一致，说明构建脚本并未打包旧原生库。
  - 将产物安装到已连接 Android 设备后，L1 首页 21 个分类名标牌完整显示。构建脚本本身正常。
- **Windows 桌面端潜在原因**：`rust-core/crates/vplib-desktop/src/main.rs` 的事件循环在流式构建阶段（L1 书架/标签由后台线程分阶段就绪）只在 `repaint_after` 或动画时唤醒，流式阶段虽设置 `WaitUntil(30ms)` 但未安排下一次 `request_redraw()`，可能导致后台阶段就绪后画面不刷新，标签不出现。
- **代码定位**：`rust-core/crates/vplib-desktop/src/main.rs` 的 `about_to_wait` / 流式阶段控制流；Android 端 `vplib-renderer/src/l1_pass.rs` 流式阶段 3 已就绪（`label_vertices=198 atlas=1024x1024`）。

## 修复
- **修改方案**：
  - Android 端：确认当前源码与构建产物已包含 L1 标签流式就绪与异步启动修复；无需改动 `l1_pass.rs`。
  - Windows 端：流式未完成期间每个唤醒周期主动安排下一次重绘（`self.repaint_scheduled = true`）并以 30ms 间隔唤醒；在 `ControlFlow` 分支中为流式状态保留独立分支，避免被 `Wait` 覆盖。
- **代码变更**：`rust-core/crates/vplib-desktop/src/main.rs`：
  - 流式状态时设置 `repaint_scheduled = true` 并 `WaitUntil(now + 30ms)`；
  - `match repaint_after` 中增加 `_ if streaming => {}` 分支。
- **边界处理**：流式完成后不再定时唤醒，恢复原有 `Wait` / 预热定时逻辑；不影响 Android 渲染循环。

## 本机验证
- **自动化测试**：`./gradlew :core-common:testDebugUnitTest --tests "com.vplib.ui.library3d.LibraryScreenTest" --tests "com.vplib.ui.reader.ReaderContentScreenTest"` 通过；`cargo check -p vplib-desktop-lib` 通过。
- **构建与部署**：
  1. `build.cmd 3` 与 `tools/build_gui.ps1 -Choice 3` 均 BUILD SUCCESSFUL，产出 `app-library-debug.apk`。
  2. `adb install -r app-library-debug.apk` 成功，启动后截图确认 21 个分类名标牌正常显示。
- **手动验证场景**：
  1. Android L1 首页冷启动约 8 秒后所有分类牌显示（经济与管理、军事与国防、计算机与互联网等）。
  2. 分类索引直接跳转、设置子页撑满高度已由单元测试覆盖。
