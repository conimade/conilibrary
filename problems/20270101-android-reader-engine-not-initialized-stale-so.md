# 问题记录：Android ConiReader 打开书籍提示“Rust 排版引擎未初始化”（Arm64 原生库未随 V2.2 外观接口重建）

## 作者
- DeepSeek（V4.1 Flash）

## 现象
- **环境**：Android 端 ConiReader V2.2.0（arm64-v8a，OnePlus 7 Pro / GM1910 真机，Android 13）；ConiLibrary 同步打包。
- **操作步骤**：安装应用后启动 ConiReader，点击最近阅读中的书籍（或从外部打开 EPUB）。
- **预期结果**：加载 Rust 排版引擎并进入阅读页面。
- **实际结果**：界面提示“Rust 排版引擎未初始化”，无法进入阅读页。

## 根因
- **核心原因**：V2.2 在 `vplib.udl` / `VplibRuntime` 新增了外观相关 FFI 方法（`get_reader_appearance`、`apply_remote_reader_appearance`、`register_appearance_callback` 等），Kotlin 绑定 `core-common/src/main/java/uniffi/vplib/vplib.kt` 已在编译时重新生成；但仓库中的 Android 原生库 `app-reader/src/main/jniLibs/arm64-v8a/libvplib_reader.so` 与 `app-library/src/main/jniLibs/arm64-v8a/libvplib_library.so` 仍是 V2.2 之前（12-31 12:39）的旧产物，缺少新增的 UniFFI 方法符号与校验和函数。JNA 加载 `UniffiLib` 时在初始化阶段抛出 `UnsatisfiedLinkError`，`ReaderActivity.sharedRuntime` 捕获异常后返回 `null`，最终 `LibraryViewModel.loadReaderDocument` 抛出“Rust 排版引擎未初始化”。
- **代码定位**：
  - `core-common/src/main/java/uniffi/vplib/vplib.kt`：生成的 `UniffiLib` 声明了 V2.2 外观相关 FFI 方法及 `uniffiCheckApiChecksums` 校验。
  - `app-reader/src/main/jniLibs/arm64-v8a/libvplib_reader.so`、`app-library/src/main/jniLibs/arm64-v8a/libvplib_library.so`：旧原生库，`llvm-nm -D` 中 `appearance` 相关符号数为 0。
  - `app-reader/src/main/java/com/conimade/conireader/ReaderActivity.kt` 中 `sharedRuntime` 在加载/初始化失败时返回 `null`。
  - `core-common/src/main/java/com/vplib/ui/library3d/LibraryViewModel.kt` 中 `loadReaderDocument` 对 `runtime == null` 抛出“Rust 排版引擎未初始化”。
- **诊断佐证**：
  - 修复前用 NDK `llvm-nm -D` 检查两个 `.so`，均不存在 `uniffi_vplib_ffi_checksum_method_vplibruntime_get_reader_appearance` / `apply_remote_reader_appearance` 等符号。
  - 重新执行 `scripts/build-rust.ps1 -Component all` 后，两个 `.so` 均导出 16 个外观相关符号；重新打包安装后真机 logcat 输出 `VplibRuntime: ConiReader initialized api_version=1.1.0 callback=1`，点击最近阅读书籍后正常进入正文页并显示章节文本，无“引擎未初始化”提示。

## 修复
- **修改方案**：使用仓库现有构建脚本重新交叉编译 arm64-v8a 的 `library` 与 `reader` 两个 Rust FFI 产物并覆盖 `jniLibs` 中的旧 `.so`，随后重新组装两个 Debug APK；不改动任何业务代码、数据库 Schema 或 UniFFI 契约。
- **代码变更**：
  - 重建 `app-reader/src/main/jniLibs/arm64-v8a/libvplib_reader.so`（46.32 MB）。
  - 重建 `app-library/src/main/jniLibs/arm64-v8a/libvplib_library.so`（52.72 MB）。
  - 构建命令：`pwsh.exe -NoProfile -File scripts/build-rust.ps1 -Component all`。
- **边界处理**：保留原有双 App 拆分原生库架构与 `libc++_shared.so` 打包逻辑；仅更新原生二进制，不触碰用户数据与持久化结构。

## 本机验证
- **自动化测试**：
  - `scripts/build-rust.ps1 -Component all` 成功生成两套 arm64-v8a 原生库。
  - `.\gradlew.bat :app-reader:assembleDebug :app-library:assembleDebug` BUILD SUCCESSFUL。
  - 检查 APK 内容确认两个 APK 均包含更新后的 `libvplib_*.so` 与 `libc++_shared.so`；`llvm-nm -D` 确认外观相关 UniFFI 符号已导出。
- **真机验证（GM1910 / Android 13）**：
  - 安装两个 Debug APK 后启动 `com.conimade.conireader/.ReaderActivity`，logcat 输出 `VplibRuntime: ConiReader initialized api_version=1.1.0 callback=1`。
  - 点击“最近阅读”第一本书，日志输出 `open_book_in_reader book_id=...`，界面显示《A Tale of Two Cats》Chapter 2 正文，未再出现“引擎未初始化”。
  - 启动 `com.conimade.conilibrary/com.vplib.MainActivity`，logcat 输出 `VplibRuntime: initialized api_version=1.1.0 callback=1`。
