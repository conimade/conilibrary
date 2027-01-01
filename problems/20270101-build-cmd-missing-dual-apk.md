# 问题记录：`build.cmd` 执行 Android 构建未产出 `app-library` / `app-reader` 的 Debug APK

## 作者
  - DeepSeek V4.1 Flash（模型：deepseek-v4.1-flash-free / opencode）

## 现象
- **环境**：Windows + PowerShell 5.1 + Android SDK / JDK 21 / Gradle 8.10.2，V2.2 双 App 工程。
- **操作步骤**：运行 `build.cmd 3`（或 `build.cmd` 选择 Android 目标）执行 Android 构建。
- **预期结果**：在 `app-library\build\outputs\apk\debug\app-library-debug.apk` 与 `app-reader\build\outputs\apk\debug\app-reader-debug.apk` 生成非空 Debug APK。
- **实际结果**：构建脚本只打印 `[build-v2] Done.`，没有校验 APK 是否真的产出；当 Gradle 任务状态异常、APK 产物名变化或直接调用 `build.cmd 3` 时缺少 SDK/JDK 环境定位，APK 目录可能为空，且 `build.cmd` 括号内 `%ERRORLEVEL%` 提前展开导致失败退出码无法正确返回。

## 根因
- **核心原因**：
  1. `scripts/build-v2.ps1` 的 `Build-Android` 只检查 Gradle 退出码，未验证两个 APK 是否真实存在且非空；缺少产物时不会重试打包，也不会输出明确错误。
  2. 直接走 `build.cmd 3` 时绕过 `tools/build_gui.ps1` 的环境探测，`ANDROID_HOME` / `JAVA_HOME` 缺失时 Gradle 找不到 SDK/JDK。
  3. `build.cmd` 在 `if (...)` 复合语句内读取 `%ERRORLEVEL%`，cmd.exe 在解析阶段就完成变量展开，退出码传递不可靠。
- **代码定位**：
  - `scripts/build-v2.ps1`：`Build-Android`（原仅调用 `gradlew :app-library:assembleDebug :app-reader:assembleDebug`）。
  - `build.cmd`：第 20-24 行直接目标分支。
- **诊断佐证**：删除两个 APK 后执行 `build.cmd 3`，Gradle 返回 0 且仅重新执行 `packageDebug` 即重新生成 APK；旧脚本对该过程没有任何产物校验日志。

## 修复
- **修改方案**：增强 `Build-Android` 的构建前环境解析与构建后产物校验/重试；修复 `build.cmd` 退出码传递。
- **代码变更**：
  - `scripts/build-v2.ps1`：
    - 新增 `Resolve-AndroidSdkDir`（`local.properties` → `ANDROID_HOME` / `ANDROID_SDK_ROOT` → `%LOCALAPPDATA%\Android\Sdk`）与 `Resolve-JdkHome`（`JAVA_HOME` → PATH 中 `java.exe` → 常见 JDK 安装目录）。
    - 新增 `Resolve-DebugApkPath`、`Assert-AndroidApks`：校验预期 APK 存在且非空；若 APK 名称被 Gradle 变更则规范化到预期路径；若首次构建后缺失则追加 `--rerun-tasks` 重新打包，仍缺失则抛出明确错误。
    - 保持脚本 UTF-8 BOM，确保 Windows PowerShell 5.1 正确解析中文字符串。
  - `build.cmd`：改为 `:direct_choice` 标签跳转，在复合语句外以 `exit /b %ERRORLEVEL%` 原样传递 `build-v2.ps1` 退出码。
- **边界处理**：仅改动构建脚本，不触碰 Rust 源码、数据库 Schema、用户数据与 Gradle 业务配置；`.so` 缺失时仍沿用 `scripts/build-rust.ps1 -Component all` 交叉编译路径。

## 本机验证
- **自动化测试**：PowerShell 解析 `scripts/build-v2.ps1` 无语法错误；`build.cmd 3` 退出码 0。
- **构建与部署**：删除两个 Debug APK 后执行 `cmd /c "build.cmd 3"`，Gradle `BUILD SUCCESSFUL`，输出 `app-library-debug.apk`（119.90 MB）与 `app-reader-debug.apk`（113.58 MB），均位于各自 `build\outputs\apk\debug` 目录。
- **手动验证场景**：
  1. 无 APK 场景：清理 APK 后执行 `build.cmd 3`，两 APK 自动重建并通过 `Assert-AndroidApks` 校验。
  2. GUI 路径：`tools/build_gui.ps1 -Choice 3` 环境检查全部 `[OK]`，构建成功并列出双 APK 产物。
