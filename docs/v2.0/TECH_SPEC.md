# ConiLibrary & ConiReader V2.0 技术架构与接口规范 (`TECH_SPEC.md`)

## 1. 整体架构拓扑（V2.0 解耦设计）

V2.0 采用“**共享契约底层 + 双独立宿主进程 + 轻量跨进程 IPC**”架构，实现 3D 书房管理端与纯阅读端的物理隔离与按需组合部署。

```text
+-------------------------------------------------------------------+
|                   宿主应用层 (Windows / Android)                   |
|  +-----------------------------+  +----------------------------+  |
|  |   ConiLibrary (3D 图书馆)    |  |   ConiReader (纯阅读器)     |  |
|  | - Windows: ConiLibrary.exe  |  | - Windows: ConiReader.exe  |  |
|  | - Android: app-library.apk  |  | - Android: app-reader.apk  |  |
|  +--------------+--------------+  +-------------+--------------+  |
|                 |   URI / Intent 唤起           |                 |
|                 |------------------------------>|                 |
|                 |   Named Pipe / ContentProvider|                 |
|                 |<------------------------------|                 |
+-----------------|-------------------------------|-----------------+
|                 v      Rust 核心引擎层           v                 |
|  +-----------------------------+  +----------------------------+  |
|  |  vplib-scene + vplib-sync   |  |        vplib-reader        |  |
|  |  (L1/L2 空间状态机/局域网同步)|  |  (排版引擎/划词/3D仿真翻页) |  |
|  +--------------+--------------+  +-------------+--------------+  |
|                 +---------------+---------------+                 |
|                                 v                                 |
|  +-------------------------------------------------------------+  |
|  |           vplib-renderer (wgpu 管线) & vplib-common         |  |
|  |     (共享数据模型 / SQLite WAL 并发层 / URI 编解码契约)       |  |
|  +-------------------------------------------------------------+  |
+-------------------------------------------------------------------+
```

## 2. Rust Workspace 模块依赖规范

### 2.1 Crate 依赖矩阵

- `vplib-common` (2.0.0)：零 UI 依赖，仅依赖 `serde`、`rusqlite`、`url`、`thiserror`。被所有上层 Crate 依赖。
- `vplib-renderer` (2.0.0)：依赖 `wgpu`、`glyphon`、`fontdue`、`vplib-common`。通过 `AssetLocator` trait 动态定位外部资产目录。
- `vplib-scene` (2.0.0)：依赖 `vplib-renderer`、`vplib-common`。严禁依赖 `vplib-reader`，点击打开书籍时仅发出 `SceneAction::RequestOpenBook` 事件。
- `vplib-reader` (2.0.0)：依赖 `vplib-renderer`、`vplib-common`。严禁依赖 `vplib-scene` 与 `vplib-sync`，支持独立窗口上下文初始化。
- `vplib-ffi` (2.0.0)：通过 Cargo Feature Flags 控制导出符号：
  - `--features library` → 编译 `libvplib_library.so`（仅暴露 3D 场景与同步接口）。
  - `--features reader` → 编译 `libvplib_reader.so`（仅暴露阅读器内核接口）。

### 2.2 公共资产路径解析规则 (AssetLocator)

Windows 端采用三组件部署后，可执行文件与公共资产分处不同子目录，统一按以下优先级解析 `assets/` 路径：

1. 环境变量 `VPLIB_COMMON_DIR` 指定的目录（调试与测试优先）。
2. 可执行文件同级父目录下的公共目录：`../common/assets/`（标准安装目录布局）。
3. 进程当前工作目录下的 `./assets/`（兼容单目录开发调试）。

## 3. 共享数据存储与并发规范 (SQLite WAL)

### 3.1 数据库路径与 V1.x 无损升级

- Windows 共享路径：`%LOCALAPPDATA%\ConiLibrary\shared\library_v2.db`
- 升级迁移协议：
  1. 启动时若检测到旧版 `library.db` 存在且 `library_v2.db` 不存在，立即执行文件级只读拷贝生成 `library_v1_backup.db`。
  2. 在独立事务中将书籍元数据、阅读进度、书签及划线笔记迁移至 `library_v2.db`，严禁删除用户本地原始电子书文件。

### 3.2 双进程并发控制配置

两个进程打开 `library_v2.db` 时，必须在连接初始化阶段执行以下 SQLite 并发配置：

```sql
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA busy_timeout = 5000;
PRAGMA foreign_keys = ON;
```

- 写入冲突规避：`ConiReader` 仅更新 `reading_progress`、`bookmarks` 与 `highlights` 表；`ConiLibrary` 仅更新 `books` 元数据与 `shelves` 布局表，实现表级职责隔离。

## 4. 跨进程唤起与实时状态同步协议

### 4.1 自定义 URL Scheme 协议（Windows & 通用）

- 协议格式：`conireader://open?book_id={uuid}&file={url_encoded_path}&progress={0.0..1.0}&caller=library`
- 单实例复用机制：若 `ConiReader.exe` 已在运行，新拉起的进程通过本地互斥锁（Mutex）检测到已有实例后，将命令行 URI 转发给主实例并立即退出，主实例无缝切换书籍并置顶窗口。
- 降级处理：`ConiLibrary` 调用 `ShellExecuteW` 失败（返回 `ERROR_FILE_NOT_FOUND` 或 `SE_ERR_NOASSOC`）时，弹出引导弹窗供用户选择“补装阅读器组件”或“使用系统默认程序打开”。

### 4.2 Windows 命名管道实时回传 (Named Pipe)

- 管道名称：`\\.\pipe\conilibrary_v2_ipc`
- 通信方向：`ConiReader.exe`（Client） → `ConiLibrary.exe`（Server）
- 消息载荷（UTF-8 换行分隔 JSON）：

```json
{"event":"ProgressUpdated","book_id":"b92f-41a0","progress":0.68,"timestamp":1735501200}
```

- 响应机制：`ConiLibrary` 后台线程读取到事件后，向主渲染循环投递刷新信号，仅更新目标书籍的 3D 书脊丝带 UV/材质实例数据，不触发全场景重建。

### 4.3 Android 跨包联动协议（双 APK 模式）

1. 安全唤起（Intent + FileProvider）：
   - `app-library` 通过 `FileProvider.getUriForFile()` 生成临时只读 `content://` URI。
   - 发送显式 Action `com.conimade.conireader.ACTION_OPEN_BOOK`，附加 `FLAG_GRANT_READ_URI_PERMISSION` 及 `EXTRA_BOOK_ID`、`EXTRA_PROGRESS`。
   - 捕获 `ActivityNotFoundException` 时引导安装 `ConiReader` 或降级调用 `Intent.ACTION_VIEW`。

2. 进度回传（受保护的 ContentProvider）：
   - `app-library` 声明签名级权限 `com.conimade.permission.SYNC_READING_STATE`，暴露 `content://com.conimade.conilibrary.provider/progress`。
   - `app-reader` 在翻页防抖（2 秒）或生命周期切换时调用 `ContentResolver.update()` 回写进度，`app-library` 通过 `ContentObserver` 监听并局部刷新 3D 书脊状态。

## 5. 安装包与构建分发规范

### 5.1 Windows NSIS 三组件目录映射

安装根目录 `$INSTDIR`（默认 `C:\Program Files\ConiLibrary`）划分为 3 个正交目录：

- 组件 1：公用基础组件 (`SEC_COMMON`, `SectionIn RO`)
  - 目标路径：`$INSTDIR\common\`
  - 包含内容：`assets/`（公共字体、Shader、PBR 纹理）、共享运行时 DLL，以及初始化 `%LOCALAPPDATA%\ConiLibrary\shared\` 目录。

- 组件 2：3D 个人图书馆 (`SEC_LIBRARY`)
  - 目标路径：`$INSTDIR\library\`
  - 包含内容：`ConiLibrary.exe`、桌面与开始菜单快捷方式。

- 组件 3：纯阅读软件 (`SEC_READER`)
  - 目标路径：`$INSTDIR\reader\`
  - 包含内容：`ConiReader.exe`、桌面快捷方式、注册表 `HKCR\conireader` 协议及 `.epub`/`.txt` 文件关联。

### 5.2 Android 双 APK 构建输出

执行 `build.cmd 3` 或 Gradle 构建后，输出两个独立签名产物：

- `dist/ConiLibrary-V2.0.apk`（`applicationId = "com.conimade.conilibrary"`，仅打包 `libvplib_library.so`）
- `dist/ConiReader-V2.0.apk`（`applicationId = "com.conimade.conireader"`，仅打包 `libvplib_reader.so`）