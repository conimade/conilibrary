# 虚拟3D个人图书馆 App（Virtual Personal Library · ConiLibrary）

一款融合 **3D 空间沉浸式逛书体验**、**高性能原生电子书阅读器** 与 **多设备局域网无缝同步** 的个人立体书房应用。

---

## 🤖 AI Agent 工作区导航与必读指引（AI Agent Instructions）

如果你是接手本项目的 AI Coding Agent（OpenCode / Claude Code / Cursor Agent 等），在编写或修改任何代码前，**必须按顺序读取以下三个核心文件**：

1. **产品需求与技术方案（唯一真实来源 / Source of Truth）**：
   - 请前往本地文档目录 **`D:\workspace\private\conilibrary\docs`**（相对路径 `./docs/`）查找并完整阅读 **《虚拟3D个人图书馆 App 产品需求文档（PRD）与技术开发方案 V1.1》**（优先读取其中的 `.md` 文件；若仅有 `.pdf` 文件，请使用工具提取文本后再开展工作）。
2. **数据安全与架构宪章**：
   - 阅读根目录下的 **[`AGENTS.md`](./AGENTS.md)**，严格遵守其中的《用户数据绝对安全规范》（禁止破坏性数据库迁移、强制原子写入、Tombstone 软删除、变更前强制确认机制）。
3. **原子化开发任务清单**：
   - 阅读根目录下的 **[`TASKS.md`](./TASKS.md)**，每次仅领取 **1 个未完成的 `[ ]` 任务**，完成编码与自动化验证（`cargo check/test` 或 `./gradlew testDebugUnitTest`）后将其更新为 `[x]`, 记得Git commit。

---

## 🏗️ 核心技术架构概览

- **3D 渲染与同步核心（Rust）**：`Rust` + `wgpu`（Vulkan/GLES）+ `GPU Instancing` + `fontdue` 动态中文书脊图集 + `mdns-sd` + `quinn`（QUIC）+ `blake3`
- **Android 宿主与原生阅读器（Kotlin）**：`Kotlin` + `Jetpack Compose` + `Room (SQLite)` + 原生 EPUB / PDF / TXT 阅读器
- **跨语言桥接**：`UniFFI`（业务数据与状态双向绑定）+ 薄 `JNI`（`ANativeWindow` 生命周期安全管理）

---

## 📂 仓库目录结构

```text
conilibrary/
├── docs/                         # 需求文档目录（PRD V1.1 完整版、概念设计图）
├── AGENTS.md                     # AI Agent 数据安全与架构开发宪章（最高优先级）
├── TASKS.md                      # 34 个超细粒度原子开发任务清单（T01–T34）
├── README.md                     # 项目总览与 AI Agent 导航入口
├── app/                          # Android 宿主工程（Kotlin + Compose + Room + 阅读器）
├── rust-core/                    # Rust Workspace（wgpu 3D渲染 + 场景状态机 + QUIC 同步）
└── scripts/                      # cargo-ndk 交叉编译与发布检查脚本
