# 问题记录：Windows 桌面端 ConiLibrary / ConiReader 缺少应用图标

## 作者
- DeepSeek（AI Coding Agent）

## 现象
- **环境**：Windows 10/11，ConiLibrary 3D 图书馆（`vplib-desktop`）与 ConiReader 纯阅读软件（`vplib-desktop-reader`）V2.0/V2.2。
- **操作步骤**：构建并安装/运行两个桌面端应用，查看桌面快捷方式、任务栏、窗口标题栏及资源管理器中的 exe 图标。
- **预期结果**：ConiLibrary 显示“书架三本书”图标，ConiReader 显示“展开书本”图标，与 Android 端自适应图标视觉一致。
- **实际结果**：两个 exe 均无内嵌图标资源，桌面快捷方式、任务栏、标题栏和 exe 文件显示系统默认空白图标。

## 根因
- **核心原因**：两个桌面 crate 均没有 `build.rs`，也未在链接阶段嵌入 Windows 资源（`.res`）；`main.rs` 创建窗口时未调用 `WindowAttributes::with_window_icon`。NSIS 脚本中的快捷方式、`DisplayIcon`、`conireader://` 协议与 `.epub/.txt` 关联都直接引用 `$INSTDIR\...\*.exe,0`，因此 exe 本身缺图标会导致所有入口一并失效。
- **代码定位**：`rust-core/crates/vplib-desktop/src/main.rs` 的 `build_window_attributes`、`rust-core/crates/vplib-desktop-reader/src/main.rs` 的 `build_window_attributes`、两个 crate 缺失的 `build.rs`。
- **诊断佐证**：`rust-core/assets/icons/` 此前不存在任何图标文件；使用 `ExtractIconEx` 对修改前的 exe 检测无法提取图标资源（修改后已可提取大/小图标句柄）。

## 修复
- **修改方案**：
  1. 按 Android 端 `app-library` / `app-reader` 的矢量前景与背景色 `#5C3D24` 生成 16~256px 多尺寸 `.ico` 和 256px 透明圆角 `.png`，放到共享目录 `rust-core/assets/icons/`（`library.ico/.png`、`reader.ico/.png`）。
  2. 用 Windows SDK `rc.exe` 将图标预编译为 `library.res` / `reader.res`（保留 `.rc` 源文件），避免 Rust 构建时依赖本机 RC 工具链。
  3. 为 `vplib-desktop` 与 `vplib-desktop-reader` 新增 `build.rs`，仅在 `CARGO_CFG_TARGET_OS == "windows"` 时通过 `cargo:rustc-link-arg-bins` 链接对应 `.res`。
  4. 两个 `main.rs` 增加 `window_icon()`，从 `include_bytes!` 的 PNG 解码为 RGBA 并通过 `.with_window_icon(...)` 设置窗口/任务栏图标。
- **代码变更**：
  - `rust-core/assets/icons/{library.ico,library.png,library.rc,library.res,reader.ico,reader.png,reader.rc,reader.res}`
  - `rust-core/crates/vplib-desktop/{build.rs,src/main.rs}`
  - `rust-core/crates/vplib-desktop-reader/{build.rs,src/main.rs}`
- **边界处理**：仅在 Windows 目标链接资源，不影响其他平台与 Android 构建；未修改数据库 Schema、用户数据或打包脚本；NSIS 既有快捷方式与注册表图标引用自动复用 exe 内嵌图标。

## 本机验证
- **自动化测试**：`cargo check --workspace --offline` 通过；`cargo build -p vplib-desktop-lib -p vplib-desktop-reader --offline` 编译与链接通过（仅有仓库既有 warning）。
- **构建与部署**：使用 `ExtractIconEx` 检查 `rust-core/target/debug/ConiLibrary.exe` 与 `ConiReader.exe`，均成功提取大图标与小图标句柄。
- **手动验证场景**：
  1. 运行 `scripts/build-v2.ps1 -Choice 2` 重新生成安装包后，资源管理器中 `ConiLibrary.exe` 与 `ConiReader.exe` 分别显示书架图标与展开书本图标。
  2. 安装后桌面/开始菜单快捷方式、任务栏与窗口标题栏显示对应图标。
  3. `conireader://` 协议与 `.epub/.txt` 文件关联的默认图标随 `ConiReader.exe` 内嵌图标生效。
