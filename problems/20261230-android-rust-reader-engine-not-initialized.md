# 问题记录：Android 打开 EPUB 提示“Rust 排版引擎未初始化”

## 作者
- DeepSeek（V4.1 Flash）

## 现象
- **环境**：Android 端 ConiLibrary / ConiReader V2.0（arm64-v8a，GM1910 真机，Android 13）。
- **操作步骤**：安装 Android 应用后，在图书馆 L3 中打开一本 EPUB 书籍。
- **预期结果**：加载 Rust `vplib-reader` 排版引擎并进入阅读界面。
- **实际结果**：界面提示“Rust 排版引擎未初始化”，无法打开 EPUB。

## 根因
- **核心原因**：两个 Android App 打包的 Rust 原生库 `libvplib_library.so` / `libvplib_reader.so` 动态依赖 `libc++_shared.so`（`llvm-readelf -d` 的 `NEEDED` 项），但 `jniLibs` 与 APK 中均未携带该共享库。`System.loadLibrary` 在设备上加载失败，`MainActivity.sharedRuntime` / `ReaderActivity.sharedRuntime` 捕获异常后返回 `null`，最终 `LibraryViewModel.loadReaderDocument` 在 `runtime == null` 时抛出“Rust 排版引擎未初始化”。
- **代码定位**：
  - `app-library/src/main/jniLibs/arm64-v8a/libvplib_library.so` 与 `app-reader/src/main/jniLibs/arm64-v8a/libvplib_reader.so` 的 ELF `DT_NEEDED` 包含 `libc++_shared.so`。
  - `scripts/build-rust.ps1` 与 `scripts/build-rust.sh` 仅复制/重命名 Rust 产物 `libvplib_ffi.so`，未复制 NDK 的 `libc++_shared.so`。
  - `app-library/src/main/java/com/vplib/MainActivity.kt` 与 `app-reader/src/main/java/com/conimade/conireader/ReaderActivity.kt` 在 `System.loadLibrary` 失败时仅记录日志并返回 `null`。
  - `core-common/src/main/java/com/vplib/ui/library3d/LibraryViewModel.kt` 在 `loadReaderDocument` 中对 `runtime == null` 抛出“Rust 排版引擎未初始化”。
- **诊断佐证**：
  - 检查构建出的两个 APK，`lib/arm64-v8a/` 下仅有 `libvplib_library.so` 或 `libvplib_reader.so` 与 AndroidX 相关库，缺少 `libc++_shared.so`。
  - 从 NDK `toolchains/llvm/prebuilt/windows-x86_64/sysroot/usr/lib/aarch64-linux-android/libc++_shared.so` 补齐文件并重新打包安装后，两个 App 启动日志均出现 `VplibRuntime: ... initialized api_version=1.1.0 callback=1`，ConiReader 成功打开 EPUB 样本。

## 修复
- **修改方案**：
  1. 将 NDK 的 `arm64-v8a` `libc++_shared.so` 复制到 `app-library/src/main/jniLibs/arm64-v8a/` 与 `app-reader/src/main/jniLibs/arm64-v8a/`，使 Gradle 打包 APK 时自动带入。
  2. 在 `scripts/build-rust.ps1` 新增 `Copy-SharedCppRuntime`，在 `scripts/build-rust.sh` 中增加对应逻辑：每次 `cargo ndk` 构建完成后，根据 ABI 从 NDK sysroot 复制 `libc++_shared.so` 到对应模块的 `jniLibs/<abi>/`，避免后续重新编译 `.so` 时遗漏。
- **代码变更**：
  - `app-library/src/main/jniLibs/arm64-v8a/libc++_shared.so`
  - `app-reader/src/main/jniLibs/arm64-v8a/libc++_shared.so`
  - `scripts/build-rust.ps1`
  - `scripts/build-rust.sh`
- **边界处理**：不修改数据库 Schema、Room 迁移、UniFFI 契约与用户书籍数据；保留既有双 App 拆分原生库架构，仅补齐两个原生库共同依赖的 C++ 运行时共享库。

## 本机验证
- **自动化测试**：
  - `./gradlew testDebugUnitTest` 通过（BUILD SUCCESSFUL）。
  - `./gradlew :app-library:assembleDebug :app-reader:assembleDebug` 均通过。
  - `scripts/build-rust.ps1` PowerShell 语法解析通过。
  - 检查 APK 内容确认 `lib/arm64-v8a/libc++_shared.so`（1,794,776 字节）已打包进两个 APK。
- **真机验证**：
  - GM1910 真机安装后启动 `com.conimade.conilibrary/com.vplib.MainActivity`，logcat 输出 `VplibRuntime: initialized api_version=1.1.0 callback=1`，`libvplib_library.so` 加载成功。
  - 安装并启动 `com.conimade.conireader/.ReaderActivity` 打开 `sample_tech.epub`，logcat 输出 `VplibRuntime: ConiReader initialized api_version=1.1.0 callback=1`。
- **未执行**：未在真机上逐页目视检查 L3 打开 EPUB 后的排版效果；已通过运行时成功初始化与阅读器打开样本验证核心问题已解决。
