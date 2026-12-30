# 虚拟3D个人图书馆 App（Virtual Personal Library · ConiLibrary）

一款跨平台融合 **3D 空间沉浸式逛书体验**、**微信读书/多看级 Rust + wgpu 自研阅读内核** 与 **多设备局域网无缝同步** 的个人立体书房应用（支持 **Android 移动端** 与 **Windows 原生桌面端**）。

 

## 🛠️ 一键构建（Windows）

在仓库根目录双击 `build.cmd` 或执行：

```bat
build.cmd
```

- 构建目标：`1` = 全部（Windows + Android）、`2` = Windows（含 NSIS 安装包）、`3` = Android、`4` = 仅 Windows 图书馆、`5` = 仅 Windows 阅读器。
- Windows 的 `1`/`2` 目标会执行 Release 构建，并调用 NSIS 生成安装包 `dist\ConiLibrary-Setup-<version>.exe`；`4` 目标只执行 Release 构建生成 `ConiLibrary.exe`。
- 图形界面会自动检查构建环境（Rust、MSVC、NSIS、JDK 17+、Android SDK 等），缺失时逐步确认并自动安装。
- 也支持命令行/CI 非交互模式，例如 `build.cmd 2 -CheckOnly` 仅检查 Windows 构建环境，`build.cmd 3` 执行 Android 构建，`build.cmd 4` 仅构建 Windows 桌面端（不打包 NSIS 安装包）；非交互模式不会自动安装缺失依赖。

---

## 🏗️ 核心技术架构概览

- **共享 Rust 核心引擎（100% 跨平台复用）**：
  - `vplib-renderer` & `vplib-scene`：`wgpu`（Vulkan / DX12 / GLES）+ `GPU Instancing` + `fontdue` 动态中文书脊图集 + `L1↔L2↔L3` 统一空间状态机
  - `vplib-reader`：EPUB/TXT 语义清洗（`zip` + `roxmltree` + `html5ever` + `lightningcss`）+ `cosmic-text` 中文避头尾异步双队列分页（支持窄屏单页与宽屏左右双页对开）+ `glyphon` 字形图集渲染 + 长按/拖拽划词状态机 + `page_curl.wgsl` 物理级 3D 仿真翻页
  - `vplib-sync`：`mdns-sd` + UDP 兜底发现 + `quinn`（QUIC 多路复用）+ `blake3` 分块校验与断点续传
- **Android 宿主端（Kotlin + Compose）**：`Kotlin` + `Jetpack Compose` + `Room (SQLite)` + `UniFFI` / 薄 `JNI` + `PdfRenderer` 纹理桥接
- **Windows 原生桌面端（纯 Rust）**：`vplib-desktop`（`winit` 1360×910 3:2默认窗口 / `F11`全屏 + `egui` 悬浮交互层 + `rusqlite` + WinRT `Windows.Data.Pdf`）

---

## 📂 仓库目录结构

```text
conilibrary/
├── docs/                         # 需求与技术规范目录
│   ├── PRD_V1.1.md               # V1.1 核心产品需求与技术开发方案（历史总纲）
│   ├── WINDOWS_DESKTOP_SPEC.md   # V1.1 Windows 桌面端技术开发规范（历史）
│   └── V2.0/                     # V2.0 双 App 架构重构文档
│       ├── PRD.md                # V2.0 产品需求文档
│       └── TECH_SPEC.md          # V2.0 技术规范
├── AGENTS.md                     # AI Agent 数据安全与架构开发宪章（最高优先级）
├── TASKS.md                      # 当前未完成的原子任务清单（已完成任务见 archives/complete_tasks.md）
├── README.md                     # 项目总览与 AI Agent 导航入口
├── core-common/                  # Android Library：共享 data/Room/parser/ui/state/uniFFI 绑定与 IPC 契约
├── app-library/                  # ConiLibrary 3D 图书馆 App（com.conimade.conilibrary v2.0.0）
├── app-reader/                   # ConiReader 纯阅读 App（com.conimade.conireader v2.0.0）
├── rust-core/                    # Rust Workspace
│   └── crates/
│       ├── vplib-common/         # V2.0 跨端共享模型、URI 编解码、SQLite(WAL) 与命名管道协议
│       ├── vplib-renderer/       # wgpu 渲染管线、GPU Instancing、动态文字图集
│       ├── vplib-scene/          # L1/L2 3D 书房状态机与拾取（通过 SceneAction 解耦阅读）
│       ├── vplib-reader/         # 自研阅读内核（语义清洗、单/双页排版、划词与翻页Shader）
│       ├── vplib-sync/           # mDNS发现、QUIC传输、分块校验、冲突合并
│       ├── vplib-ffi/            # Android UniFFI/JNI（Cargo features: library / reader）
│       ├── vplib-desktop/        # ConiLibrary.exe Windows 3D 图书馆宿主（winit + egui + rusqlite）
│       └── vplib-desktop-reader/ # ConiReader.exe Windows 纯阅读器宿主
├── installer/                    # NSIS 三组件安装脚本（common/assets、library、reader）
└── scripts/                      # build-v2.ps1、build-rust.ps1/.sh（cargo-ndk）等构建脚本
