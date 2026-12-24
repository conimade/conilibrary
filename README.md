# 虚拟3D个人图书馆 App（Virtual Personal Library · ConiLibrary）

一款跨平台融合 **3D 空间沉浸式逛书体验**、**微信读书/多看级 Rust + wgpu 自研阅读内核** 与 **多设备局域网无缝同步** 的个人立体书房应用（支持 **Android 移动端** 与 **Windows 原生桌面端**）。

---

## 🤖 AI Agent 工作区导航与必读指引（AI Agent Instructions）

如果你是接手本项目的 AI Coding Agent（OpenCode / Claude Code / Cursor Agent 等），在编写或修改任何代码前，**必须按顺序读取以下核心文件**：

1. **产品需求与全端技术方案（唯一真实来源 / Source of Truth）**：
   - **核心总纲**：前往 **`D:\workspace\private\conilibrary\docs`**（相对路径 `./docs/`）完整阅读 **`PRD_V1.1.md`**（《虚拟3D个人图书馆 App 产品需求文档与技术开发方案 V1.1》）。
   - **Windows 桌面端专项规范**：执行阶段九（T35–T44）前，必须先完整阅读 **`D:\workspace\private\conilibrary\docs\WINDOWS_DESKTOP_SPEC.md`**（相对路径 `./docs/WINDOWS_DESKTOP_SPEC.md`），掌握 `1360 × 910`（3:2 双页比例）默认窗口、`F11` 沉浸全屏、双页对开阅读排版及 `rusqlite` 跨端同构表结构规范。
2. **数据安全与架构宪章**：
   - 阅读根目录下的 **[`AGENTS.md`](./AGENTS.md)**，严格遵守《用户数据绝对安全规范》与《技术栈铁律》（严禁引入 WebView/Electron/外部游戏引擎，严格执行原子写入、Tombstone 软删除与变更前强制确认机制）。
3. **原子化开发任务清单**：
   - 阅读根目录下的 **[`TASKS.md`](./TASKS.md)**，每次仅领取 **1 个未完成的 `[ ]` 任务**（Android 端 T01–T34 / Windows 桌面端 T35–T44），完成编码与自动化验证后将其更新为 `[x]`。

---

## 🛠️ 一键构建（Windows）

在仓库根目录双击 `build.cmd` 或执行：

```bat
build.cmd
```

- 构建目标：`1` = 全部（Windows + Android）、`2` = Windows、`3` = Android。
- Windows 目标会执行 Release 构建，并调用 NSIS 生成安装包 `dist\ConiLibrary-Setup-<version>.exe`。
- 图形界面会自动检查构建环境（Rust、MSVC、NSIS、JDK 17+、Android SDK 等），缺失时逐步确认并自动安装。
- 也支持命令行/CI 非交互模式，例如 `build.cmd 2 -CheckOnly` 仅检查 Windows 构建环境，`build.cmd 3` 执行 Android 构建（不自动安装缺失依赖）。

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
│   ├── PRD_V1.1.md               # 核心产品需求与技术开发方案（总纲）
│   └── WINDOWS_DESKTOP_SPEC.md   # Windows 桌面端技术开发规范（1360×910 3:2双页/全屏）
├── AGENTS.md                     # AI Agent 数据安全与架构开发宪章（最高优先级）
├── TASKS.md                      # 44 个超细粒度原子开发任务清单（T01–T34 安卓 / T35–T44 Windows）
├── README.md                     # 项目总览与 AI Agent 导航入口
├── app/                          # Android 宿主工程（Kotlin + Compose + Room + 悬浮UI）
├── rust-core/                    # Rust Workspace
│   └── crates/
│       ├── vplib-renderer/       # wgpu 渲染管线、GPU Instancing、动态文字图集
│       ├── vplib-scene/          # L1俯视 ↔ L2书架 ↔ L3阅读 统一状态机与拾取
│       ├── vplib-reader/         # 自研阅读内核（语义清洗、单/双页排版、划词与翻页Shader）
│       ├── vplib-sync/           # mDNS发现、QUIC传输、分块校验、冲突合并
│       ├── vplib-ffi/            # Android UniFFI 接口暴露与 JNI 入口
│       └── vplib-desktop/        # Windows 原生桌面端宿主（winit + egui + rusqlite + WinRT PDF）
└── scripts/                      # cargo-ndk（Android）与 Windows 交叉/本地构建脚本
