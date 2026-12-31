# ConiLibrary V2.1 产品需求文档（PRD）：极速冷启动与渐进式渲染管线优化

- 文档版本：v2.1.0
- 关联架构：V2.0 双 App 分离架构（ConiLibrary + ConiReader）
- 涉及模块：vplib-renderer、vplib-reader、vplib-desktop、vplib-desktop-reader、app-library、app-reader、vplib-common

## 1. 背景与目标

### 1.1 现状痛点

在 V2.0 架构下，系统已成功实现 ConiLibrary（3D 立体书房）与 ConiReader（高性能纯阅读器）的双进程/双端解耦。但在实际冷启动体验中，由于图形渲染管线（wgpu）在主线程同步执行驱动枚举、设备创建、着色器编译（包括 `page_curl.wgsl` 与 3D 书架着色器）及资源上传，导致窗口打开至首帧有效画面呈现存在约 500ms 的白屏/黑屏等待感，影响了工具类阅读器的“秒开”体验与 3D 书房的沉浸感。

### 1.2 核心目标

V2.1 版本聚焦于“零感知冷启动”与“渲染管线异步化”，在不牺牲 wgpu 硬件加速能力（3D 空间光影、物理级仿真翻页）的前提下，达成以下核心指标：

| 核心指标 | V2.0 现状 | V2.1 目标值 | 衡量标准 |
| --- | --- | --- | --- |
| ConiReader 首帧可读延迟 | ~500ms | ≤ 30ms | 窗口出现到首页正文文字清晰渲染完成 |
| ConiLibrary 窗口白屏时间 | ~500ms | 0ms（消除白屏） | 窗口创建瞬间呈现匹配主题的底色/骨架画面 |
| ConiLibrary 3D 空间首帧就绪 | ~500ms | ≤ 100ms（二次启动） | 启用管线缓存与单后端锁定后的 3D 书架可交互耗时 |
| 双端联动切书响应延迟 | ~500ms | ≤ 50ms | 从 3D 书房点击书籍到阅读器窗口全屏渲染出正文 |

## 2. 核心功能需求

### 2.1 ConiReader：CPU 首帧秒开 + wgpu 后台热切换（Progressive Renderer Swap）

针对纯阅读器首帧以静态排版文本为主的特点，引入双阶段渐进式渲染架构：

1. **阶段一：0ms 瞬时软渲染兜底（CPU Fallback）**
   - 当用户启动 ConiReader（Windows `vplib-desktop-reader` 或 Android `app-reader`）时，主线程不等待 GPU 上下文初始化。
   - 直接复用 `vplib-reader` 现有的 `cosmic-text` 排版引擎，通过 `SwashCache` 在 CPU 内存中光栅化当前阅读进度的首屏文字，利用轻量级通道（Windows 端 `softbuffer` / GDI，Android 端原生 Canvas）在 30ms 内完成首帧绘制与上屏。
   - 在 CPU 渲染阶段，用户即可正常进行基础阅读、点击翻页（无 3D 卷曲特效的快速切换）及目录唤起。

2. **阶段二：后台异步初始化 wgpu**
   - 窗口创建的同一时刻，派发后台异步任务初始化 `wgpu::Instance`、`Adapter`、`Device`，并编译 `glyphon` 字形图集管线与 `page_curl.wgsl` 物理仿真翻页着色器。

3. **阶段三：无缝热切换与防闪烁机制**
   - 后台线程完成 wgpu 管线构建后，通过跨线程事件通道（`EventLoopProxy` / Channel）通知主线程。
   - 主线程在同一渲染帧内完成 Surface 绑定并离屏渲染出首帧 GPU 画面后，再执行 `present()` 替换 CPU 缓冲，确保视觉切换零闪烁、零跳变。
   - 切换完成后自动激活 `page_curl.wgsl` 物理级 3D 翻页特效与高帧率动画。

### 2.2 ConiLibrary：3D 立体书房硬件管线深度加速

针对强依赖 3D 渲染的 ConiLibrary，保留全硬件加速并消除初始化冗余开销：

1. **图形后端精准锁定（消除驱动枚举耗时）**
   - 取消 `vplib-renderer` 中的 `Backends::all()` 泛枚举逻辑。
   - Windows 端（`vplib-desktop`）：强制锁定 `wgpu::Backends::DX12`，跳过 Vulkan 与旧版 OpenGL 驱动探测。
   - Android 端（`app-library`）：强制锁定 `wgpu::Backends::VULKAN`。

2. **本地持久化管线缓存（PipelineCache）**
   - 在本地应用数据目录（与 SQLite WAL 数据库同级，如 `cache/wgpu_pipeline.bin`）建立着色器二进制缓存机制。
   - 首次运行编译完 3D 书架、`fontdue` 书脊材质及 `page_curl.wgsl` 管线后，将二进制缓存写入磁盘（遵循原子写入规范）；二次冷启动时直接加载缓存跳过 WGSL 编译。
   - 缓存文件需绑定显卡驱动版本与 `vplib-renderer` 版本号校验，硬件变更或版本升级时自动安全失效并重建。

3. **资产与动态书脊图集流式异步加载**
   - 3D 空间状态机（L1/L2）首帧仅加载轻量基础几何体与纯色/默认木纹材质，确保 3D 书房框架在 100ms 内渲染上屏并响应镜头交互。
   - `fontdue` 中文书脊动态光栅化、高分辨率封面纹理解码移至后台线程池，按视野优先级分批光栅化后通过 `queue.write_texture` 分帧渐进上传，严禁阻塞主渲染循环。

4. **原生窗口防白屏底色与过场平滑呈现**
   - Windows `winit` 创建窗口时即刻注入与当前书房主题一致的原生窗口背景画刷（深色/暖木色），消除系统默认白色背景闪烁；待 wgpu 后台线程完成首帧渲染后再执行画面呈现。

### 2.3 双 App 联动：后台静默预热机制（Pre-warming）

利用 V2.0 双应用进程解耦特性，优化“从 3D 书房打开书籍”的跨应用跳转体验：

1. **静默预热拉起**
   - 当用户在 ConiLibrary（3D 书房）中驻留浏览书架超过 1.5 秒且 ConiReader 尚未运行时，ConiLibrary 可通过命令行参数 `--prewarm`（Windows）或后台轻量 Service/预热 Intent（Android）静默启动 ConiReader 进程。
   - 处于 `--prewarm` 模式的 ConiReader 不显示主窗口，仅在后台完成 wgpu 上下文、管线缓存加载及字体库预热，并监听命名管道/IPC 指令。

2. **零延迟秒切与资源回收**
   - 当用户在 3D 书房点击任意书籍触发 `SceneAction::OpenBook(uri)` 时，直接通过 `vplib-common` 命名管道向已预热的 ConiReader 发送书籍 URI 并激活窗口显示，实现 ≤ 50ms 极速开书。
   - 若用户关闭 ConiLibrary 或系统内存紧张，预热态的 ConiReader 在空闲超时（如 60 秒无激活指令）后自动优雅退出，不占用后台常驻内存。

## 3. 非功能性需求与安全约束

### 3.1 数据安全与兼容性（遵循 AGENTS.md 宪章）

- **缓存隔离与原子写入**：wgpu 管线缓存必须存放于独立的应用缓存子目录，写入时采用“写临时文件 -> 校验 -> 原子重命名”机制，严禁影响用户书库 SQLite 数据库及书籍原文件。
- **显卡兼容性降级**：若目标 Windows 设备不支持 DX12 或不支持 PipelineCache（部分老旧核显驱动返回空缓存），系统必须自动平滑回退到无缓存标准初始化流程或兼容后端，严禁发生 Panic 或启动崩溃。

### 3.2 可观测性与性能埋点

在 `vplib-common` 中新增启动阶段耗时追踪器（仅在 Debug 模式或开启 `--profile-startup` 参数时输出详细日志），精确记录以下关键时间节点：

1. **T0**：进程入口启动
2. **T1**：OS 窗口创建完成
3. **T2**：首帧有效画面上屏（CPU 首帧或 3D 骨架首帧）
4. **T3**：wgpu 异步管线初始化完成并完成无缝热切换

## 4. 版本规划与交付物边界

- **V2.1 包含范围**：
  - `vplib-reader` CPU 软渲染首帧与 wgpu 异步热切换状态机。
  - `vplib-renderer` 单后端锁定、PipelineCache 磁盘持久化及书脊图集分帧流式上传。
  - ConiLibrary 与 ConiReader 之间的 `--prewarm` 静默预热与命名管道秒切协议。

- **V2.1 不包含范围**：
  - 不涉及 EPUB/TXT 排版算法变更（沿用 V2.0 `cosmic-text` 逻辑）。
  - 不涉及局域网同步协议（`vplib-sync`）与 SQLite 数据库 Schema 变更。