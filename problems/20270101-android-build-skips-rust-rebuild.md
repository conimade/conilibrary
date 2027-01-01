# 问题记录：Android 构建脚本仅在 .so 缺失时才编译 Rust，UDL 更新后仍打包旧原生库导致“Rust 排版引擎未初始化”复发

## 作者
- DeepSeek（V4.1 Flash）

## 现象
- **环境**：Windows 开发机；Android ConiReader / ConiLibrary V2.2.0（arm64-v8a，GM1910 / Android 13）；使用 `build.cmd` 选项 3（Android 双 APK）构建并安装到真机。
- **操作步骤**：执行 `build.cmd` 选项 3 构建并安装双 APK，启动 ConiReader 点击最近阅读中的书籍。
- **预期结果**：正常进入阅读页并显示正文。
- **实际结果**：提示“无法打开正文 / Rust 排版引擎未初始化”，当天在 UDL 更新后再次复发。

## 根因
- **核心原因**：`scripts/build-v2.ps1` 的 `Build-Android` 仅在 `libvplib_library.so` / `libvplib_reader.so` 文件不存在时才调用 `scripts/build-rust.ps1`。当 `vplib.udl` / Rust FFI 源码变化时，Gradle 会重新生成 Kotlin 绑定（`core-common/src/main/java/uniffi/vplib/vplib.kt`），但构建脚本不会重建 `jniLibs` 中的 `.so`，导致 APK 打包了缺少新 UniFFI 符号与校验和函数的旧原生库。`UniffiLib` 初始化触发 `UniFFI API checksum mismatch` / `UnsatisfiedLinkError`，`ReaderActivity.sharedRuntime` 捕获后返回 `null`，最终 `LibraryViewModel.loadReaderDocument` 抛出“Rust 排版引擎未初始化”。
- **代码定位**：
  - `scripts/build-v2.ps1`：`Build-Android` 使用 `Test-Path ... -or -not Test-Path` 判断，仅缺失时才执行 `build-rust.ps1`。
  - `core-common/build.gradle.kts`：`generateUniffiBindings` 会在 UDL 更新后自动重新生成 Kotlin 绑定。
  - `app-reader/src/main/java/com/conimade/conireader/ReaderActivity.kt`：`sharedRuntime` 初始化失败返回 `null`。
  - `core-common/src/main/java/com/vplib/ui/library3d/LibraryViewModel.kt`：`runtime == null` 时抛出“Rust 排版引擎未初始化”。
- **诊断佐证**：
  - 修复前 `app-reader/src/main/jniLibs/arm64-v8a/libvplib_reader.so`（10:08）与 `libvplib_library.so`（10:17）早于 `vplib.udl` / `lib.rs`（16:02）和 `vplib.kt`（16:08）。
  - 修复前用 NDK `llvm-nm -D` 检查旧 `.so`，缺少 `attach_database`、`export_appearance_sync_payload`、`apply_appearance_sync_payload` 等新增 UniFFI 符号。
  - 重新执行选项 3 构建后，两个 `.so` 均导出上述 6 个新增符号；真机安装后 logcat 输出 `VplibRuntime: ConiReader initialized api_version=1.1.0 callback=1 appearance_db=true`，点击《A Tale of Two Cats》正常显示 Chapter 2 正文。

## 修复
- **修改方案**：`Build-Android` 不再以 `.so` 是否存在作为跳过条件，每次 Android 构建都先执行 `scripts/build-rust.ps1 -Component all` 重建 `library` 与 `reader` 两个原生库（Cargo 增量编译，无变更时仅重链接/复制），确保 `.so` 与当前 UDL、Rust 源码及生成的 Kotlin 绑定始终一致，再进行 Gradle 双 APK 打包。
- **代码变更**：
  - `scripts/build-v2.ps1`：移除 `Build-Android` 中对 `.so` 存在性的条件判断，无条件调用 `scripts/build-rust.ps1 -Component all`。
  - 重新生成 `app-library/src/main/jniLibs/arm64-v8a/libvplib_library.so` 与 `app-reader/src/main/jniLibs/arm64-v8a/libvplib_reader.so`。
- **边界处理**：不修改数据库 Schema、UniFFI 契约、用户数据与既有双 App 拆分架构；仅调整构建流程并刷新原生二进制，避免后续任何 UDL/FFI 改动再次带入旧 `.so`。

## 本机验证
- **自动化测试**：
  - `pwsh.exe -NoProfile -ExecutionPolicy Bypass -File scripts/build-v2.ps1 -Choice 3` 完整执行 `build-rust.ps1` 与 Gradle `assembleDebug`，BUILD SUCCESSFUL。
  - 使用 NDK `llvm-nm -D` 确认两个新 `.so` 均导出 `attach_database`、`export_appearance_sync_payload`、`apply_appearance_sync_payload` 的函数与校验和符号。
- **构建与部署**：
  - 生成并安装 `app-library/build/outputs/apk/debug/app-library-debug.apk`（175.47 MB）与 `app-reader/build/outputs/apk/debug/app-reader-debug.apk`（162.18 MB）到 GM1910 真机。
- **手动验证场景**：
  1. 启动 `com.conimade.conireader/.ReaderActivity`，logcat 输出 `ConiReader initialized api_version=1.1.0 callback=1 appearance_db=true`。
  2. 点击最近阅读《A Tale of Two Cats》，界面正常显示 `Chapter 2: The Curious Tabby Explorer` 正文与页码控件，无“Rust 排版引擎未初始化”提示。
  3. 启动 `com.conimade.conilibrary/com.vplib.MainActivity`，logcat 输出 `initialized api_version=1.1.0 callback=1 appearance_db=true`。
