# 问题记录：Windows 桌面端窗口被恢复/保存到屏幕外导致应用可见于任务栏但无法操作

## 现象
- **环境**：Windows 桌面端 `ConiLibrary.exe`（`x86_64-pc-windows-msvc` Release，2026-12-28）。
- **操作步骤**：导入大量书籍后最小化或关闭应用，再次从开始菜单/快捷方式启动 `ConiLibrary.exe`。
- **预期结果**：主窗口按保存位置居中或恢复到屏幕内，可正常点击、导入、浏览。
- **实际结果**：进程正常运行且 `Responding=True`，但主窗口矩形为 `(-32000,-32000)-(-30624,-31051)`，完全位于屏幕外；任务栏可见应用在运行，主界面无法操作（“用不了”）。

## 根因
- **核心原因**：Windows 对最小化窗口调用 `GetWindowRect` 会返回最小化哨兵坐标约 `(-32000, -32000)`。`DesktopApp::capture_and_save` 在窗口最小化/关闭时将该坐标写入 `%APPDATA%\ConiLibrary\window_state.json`；下次启动 `build_window_attributes` 无条件使用保存的 `x/y`，从而把窗口创建在屏幕外。
- **代码定位**：
  - `rust-core/crates/vplib-desktop/src/window_state.rs` 的 `WindowState::capture_windowed_geometry` 与 `WindowState::sanitized`
  - `rust-core/crates/vplib-desktop/src/main.rs` 的 `build_window_attributes`
- **诊断佐证**：
  - 现场 `%APPDATA%\ConiLibrary\window_state.json` 内容为 `{"x": -32000, "y": -32000, ...}`。
  - EnumWindows 查询该进程窗口矩形为 `120,60` 前为 `-32000,-32000`，窗口 `visible=True` 但位于屏幕外；用 Win32 `MoveWindow` 移回 `(120,60)` 后，主界面正常显示“馆藏 963 本”及 21 类分类统计。

## 修复
- **修改方案**：
  1. 在 `capture_windowed_geometry` 中忽略 `x <= -30000 || y <= -30000` 的最小化哨兵坐标，保留上次真实位置。
  2. 在 `WindowState::sanitized` 中清除保存文件中的哨兵坐标（置 `None`）。
  3. 在 `build_window_attributes` 中校验保存坐标是否落在当前任一显示器范围内；不在则回退为主显示器居中。
- **代码变更**：
  - `rust-core/crates/vplib-desktop/src/window_state.rs`：新增哨兵坐标过滤与回归测试 `sanitize_rejects_minimized_offscreen_position_and_keeps_real_one`。
  - `rust-core/crates/vplib-desktop/src/main.rs`：启动位置增加 `available_monitors()` 可见性校验。
- **边界处理**：保留多显示器负坐标（如 `-1920`）支持；仅过滤最小化哨兵值或完全不在任何显示器上的坐标；窗口尺寸校验逻辑不变。

## 本机验证
- **自动化测试**：`cargo test -p vplib-desktop window_state::tests` 8 项全部通过。
- **构建与部署**：`scripts/build-windows.ps1 -SkipInstaller` 成功重建 `rust-core\target\x86_64-pc-windows-msvc\release\ConiLibrary.exe`。
- **手动验证场景**：
  1. 重启新构建的 `ConiLibrary.exe`，主窗口矩形为 `(120,60,1480,970)`，`Responding=True`。
  2. 窗口内容正常显示 963 本书及 21 类分类计数，可交互。
