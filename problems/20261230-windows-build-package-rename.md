# 问题记录：Windows 构建 `cargo build -p vplib-desktop` 包名不匹配导致 `./build.cmd` 失败

## 作者
  - DeepSeek V4.1 Flash（模型：deepseek-v4.1-flash-free / opencode）

## 现象
- **环境**：Windows 桌面端 V2.0，`./build.cmd`（WinForms 构建入口 `tools/build_gui.ps1`）。
- **操作步骤**：运行 `./build.cmd`，选择包含 Windows 的构建目标。
- **预期结果**：成功编译 `ConiLibrary.exe`（含 NSIS 时同时编译 `ConiReader.exe` 并打包 V2 安装包）。
- **实际结果**：失败退出码 101，日志报错 `error: package ID specification 'vplib-desktop' did not match any packages`（`scripts/build-windows.ps1:100`）。

## 根因
- **核心原因**：V2.0 重构把 `rust-core/crates/vplib-desktop` 的 Cargo 包名改为 `vplib-desktop-lib`，并把单 App 拆成 `vplib-desktop-lib`（ConiLibrary）与 `vplib-desktop-reader`（ConiReader），但 GUI 构建入口仍调用旧的 `scripts/build-windows.ps1`，其中仍使用旧包名 `vplib-desktop`，且旧脚本/旧校验逻辑仍指向已不存在的 `app/` 模块与旧安装包路径。
- **代码定位**：
  - `tools/build_gui.ps1` 的 `Get-BuildJobs`、`Get-ExpectedArtifacts`、`Get-BuildTargetFolders` 仍调用 `build-windows.ps1` / `build-rust.ps1` 与旧 `app/` 路径。
  - `scripts/build-windows.ps1` 第 95 行 `-p vplib-desktop`，第 140 行仍按旧单文件 NSIS 布局打包。
  - `scripts/build-v2.ps1` 第 129-130 行的 `jniLibs\arm64-v8a` 中 `\a` 被写成控制字符 BEL（U+0007），Android 构建时 `.so` 路径检查失效。
- **诊断佐证**：`rust-core/crates/vplib-desktop/Cargo.toml` 中 `name = "vplib-desktop-lib"`；截图终端日志显示 cargo 在 `/p vplib-desktop --bin ConiLibrary` 处报错；脚本字节检查确认 `build-v2.ps1` 第 129/130 行字符码为 `7`。

## 修复
- **修改方案**：统一由 V2 构建驱动 `scripts/build-v2.ps1` 承担实际构建与 staging；GUI 菜单的 1/2/3/4 选项分别映射到 V2 的 Windows（含 NSIS）、仅 Windows、Android 双 APK、仅 Windows 库目标，并同步更新产物校验与输出目录。
- **代码变更**：
  - `tools/build_gui.ps1`：`Get-BuildJobs` 改为调用 `scripts/build-v2.ps1 -Choice 2/3/4`；`Get-ExpectedArtifacts` 与 `Get-BuildTargetFolders` 更新为 `rust-core/target/release/ConiLibrary.exe`、`dist/staging/{library,reader}`、`dist/ConiLibrary-V2.0-Setup.exe`、`app-library`/`app-reader` 双 APK 与双 `.so`。
  - `scripts/build-windows.ps1`：重写为对 `scripts/build-v2.ps1` 的兼容包装（`-SkipInstaller` 映射 Choice 4，否则 Choice 2），保留原参数签名。
  - `scripts/build-v2.ps1`：修复第 129-130 行路径中的 BEL 控制字符为 `\arm64-v8a`。
- **边界处理**：未改动 Rust 源码、数据库 Schema、安装器 NSIS 脚本或用户数据；保留 `build-windows.ps1` 的 `-Target`/`-SkipInstaller` 调用兼容性；PowerShell AST 语法检查通过。

## 本机验证
- **自动化测试**：`cargo build --release -p vplib-desktop-lib` 成功（仅既有 warning）；PowerShell 解析 `tools/build_gui.ps1`、`scripts/build-v2.ps1` 无语法错误。
- **构建与部署**：`powershell -NoProfile -ExecutionPolicy Bypass -File ./scripts/build-windows.ps1 -SkipInstaller` 全流程通过，输出 `[build-v2] Staged library -> dist\staging\library` 与 `[build-v2] Staged common assets (including fonts) -> dist\staging\common\assets`。
- **手动验证场景**：
  1. `./build.cmd` 选择 Windows 目标：不再出现 `vplib-desktop` 包名错误。
  2. `build-windows.ps1 -SkipInstaller`：走 Choice 4 完成 `ConiLibrary.exe` 构建与 staging。
  3. 运行 `tools/build_gui.ps1 -Choice 4` 时产物校验使用 V2 staging 路径；未在本机执行 NSIS 安装包与 Android 全量构建。
