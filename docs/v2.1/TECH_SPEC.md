# ConiLibrary V2.1 技术架构设计规范（TECH_SPEC）

- 文档版本：v2.1.0
- 关联文档：`./docs/v2.1/PRD.md`、`./docs/V2.0/TECH_SPEC.md`、`./AGENTS.md`
- 核心目标：实现 ConiReader 30ms 内首帧秒开（CPU 软渲染 -> wgpu 无缝热切换）、ConiLibrary 100ms 内 3D 骨架首帧就绪，以及双进程跨应用 `--prewarm` 零延迟唤醒。

## 1. 总体架构与模块职责变更

V2.1 在不破坏 V2.0 双应用进程隔离与 Rust Core 跨平台分层的前提下，对渲染与进程生命周期层进行以下增强：

> （图表占位：显示安全码 / 下载 SVG 格式图表）

## 2. ConiReader 渐进式渲染管线设计（Progressive Renderer Swap）

### 2.1 渲染后端状态机定义（vplib-reader）

在 `vplib-reader/src/render/driver.rs` 中定义统一的状态机与绘图抽象，确保上层排版与翻页状态与底层图形后端彻底解耦：

```rust
use std::sync::Arc;
use wgpu::{Device, Instance, Queue, Surface, SurfaceConfiguration};

/// 渲染后端状态机（主线程持有）
pub enum ReaderRenderBackend {
    /// 阶段一：启动 0ms 瞬时可用，基于 cosmic-text SwashCache 软光栅化
    CpuFallback {
        cpu_renderer: CpuSoftwareRenderer,
        /// 标记后台 GPU 初始化任务已派发，避免重复创建
        gpu_init_in_flight: bool,
    },
    /// 阶段二：后台 wgpu 就绪并完成首帧离屏验证后切换至此状态
    GpuActive {
        gpu_renderer: WgpuReaderRenderer,
    },
}

/// 后台线程异步构建完成后的移交载荷（满足 Send）
pub struct ReadyGpuContext {
    pub instance: Instance,
    pub adapter: wgpu::Adapter,
    pub device: Arc<Device>,
    pub queue: Arc<Queue>,
    pub surface: Surface<'static>,
    pub surface_config: SurfaceConfiguration,
    /// 已预编译完成的 glyphon 与 page_curl.wgsl 管线集合
    pub pipelines: ReaderGpuPipelines,
}

/// 统一的渲染驱动器
pub struct ProgressiveRenderDriver {
    backend: ReaderRenderBackend,
    /// 共享的排版与页面缓存状态（切换渲染器时无需重新排版）
    page_state: Arc<ReaderPageState>,
}
```

> 请谨慎使用此类代码。

### 2.2 跨线程 Surface 创建与安全传递机制

为规避部分窗口系统（尤其是旧版显卡驱动或特定窗口句柄实现）要求 Surface 必须在拥有窗口主线程创建的限制，同时把最耗时的 `request_adapter`、`request_device` 和 `create_render_pipeline` 剥离到后台线程，采用“主线程轻量化建 Surface + 后台线程重型建管线”策略：

```text
主线程 (UI / EventLoop)                      后台工作线程 (tokio / std::thread)
  │                                               │
  ├─ 1. 创建 OS 窗口 (HWND / ANativeWindow)        │
  ├─ 2. 初始化 CpuFallbackRenderer (< 3ms)        │
  ├─ 3. 绘制首帧文本并上屏 (< 15ms)                │
  ├─ 4. 创建 wgpu::Instance (锁定单一后端)         │
  ├─ 5. instance.create_surface(window) (< 1ms)   │
  ├─ 6. 将 (Instance, Surface, Size) 发送至后台 ──>│
  │                                               ├─ 7. adapter = request_adapter(&surface).await
  │     [用户此时已可正常阅读、点击翻页]             ├─ 8. (device, queue) = request_device().await
  │                                               ├─ 9. 加载磁盘 PipelineCache
  │                                               ├─ 10. 编译 glyphon & page_curl.wgsl 管线
  │                                               ├─ 11. surface.configure(&device, &config)
  │<── 12. 通过 EventLoopProxy 传回 ReadyGpuContext─┤
  ├─ 13. 使用 GpuActive 渲染当前页首帧并 present()  │
  ├─ 14. 销毁 CpuFallbackRenderer 释放内存         │
```

> 请谨慎使用此类代码。

关键实现细节（防闪烁与平台适配）：

1. **Windows 端（vplib-desktop-reader）**：
   - 阶段一使用 `softbuffer` 绑定 `winit::window::Window`，直接将 `CpuSoftwareRenderer` 输出的 `[u32]` 像素缓冲区拷贝上屏。
   - 切换瞬间：主线程收到 `UserEvent::GpuContextReady(ctx)` 后，不立即销毁 `softbuffer`，而是先调用 `gpu_renderer.render_frame(&page_state)` 完成一次完整的 GPU 渲染并执行 `surface.present()`，随后在下一轮事件循环中 Drop 掉 `softbuffer` 上下文，确保 DXGI SwapChain 接管窗口时屏幕零闪烁。

2. **Android 端（app-reader）**：
   - `SurfaceView` / `TextureView` 就绪后，阶段一通过 JNI 锁定 `ANativeWindow_Buffer`（`WINDOW_FORMAT_RGBA_8888`）直接写入 `CpuSoftwareRenderer` 像素并 `unlockAndPost`。
   - 切换瞬间：先执行 `ANativeWindow_release` 释放 CPU 缓冲锁定，再由 wgpu 的 `VK_KHR_android_surface` 接管同一个 `ANativeWindow` 并提交首帧。

## 3. ConiLibrary 3D 书房硬启动加速设计（vplib-renderer）

### 3.1 单后端精准锁定策略

在 `vplib-renderer/src/context.rs` 中重构 `Instance` 创建逻辑，彻底禁用全后端扫描：

```rust
pub fn select_optimal_backends() -> wgpu::Backends {
    #[cfg(target_os = "windows")]
    {
        // 跳过 Vulkan 枚举与 OpenGL 兼容层探测，消除 150ms~250ms 驱动加载延迟
        wgpu::Backends::DX12
    }
    #[cfg(target_os = "android")]
    {
        // Android 平台强制使用原生 Vulkan 管线
        wgpu::Backends::VULKAN
    }
    #[cfg(not(any(target_os = "windows", target_os = "android")))]
    {
        wgpu::Backends::PRIMARY
    }
}
```

> 请谨慎使用此类代码。

降级兜底规则：若在极少数老旧 Windows 虚拟机或无 DX12 驱动环境下 `request_adapter` 返回 `None`，自动回退至 `wgpu::Backends::PRIMARY` 重试一次并记录告警日志。

### 3.2 磁盘持久化 PipelineCache 规范

1. **存储路径**：
   - Windows：`%LOCALAPPDATA%\ConiLibrary\cache\pipelines\`
   - Android：`context.cacheDir/pipelines/`

2. **文件命名与指纹校验**：

   为防止显卡驱动更新或 wgpu / 着色器代码变更导致缓存反序列化失败，缓存文件名采用环境指纹哈希生成：

```text
pipeline_cache_{backend}_{vendor_id}_{device_id}_{driver_hash}_{shader_version}.bin
```

   > 请谨慎使用此类代码。

   - `shader_version`：由 `build.rs` 对所有 `.wgsl` 源码（含 `page_curl.wgsl`、书架 PBR 着色器、书脊 Instancing 着色器）计算 BLAKE3 哈希值生成编译期常量。

3. **原子落盘机制（遵循 AGENTS.md 安全宪章）**：
   - 在首次编译完所有 `RenderPipeline` 后，调用 `cache.get_data()` 获取二进制字节流。
   - 写入临时文件 `*.bin.tmp` -> 调用 `sync_all()` 刷盘 -> 原子重命名（`std::fs::rename`）覆盖目标文件。
   - 后台清理同目录下超过 3 个历史版本的旧指纹缓存文件，防止磁盘空间膨胀。

### 3.3 3D 书架与 fontdue 书脊图集流式上传

1. **首帧骨架优先（< 100ms）**：
   - L1/L2 书房初始化时，优先创建程序化基础网格（书架隔板、默认尺寸书本包围盒）与内置轻量纯色/基础木纹 `BindGroup`，立即渲染出完整的 3D 空间透视画面，响应用户的手势旋转与缩放。

2. **书脊图集后台分帧队列**：
   - 新增 `SpineAtlasStreamer` 组件，维护按相机视锥体距离排序的待光栅化书籍队列。
   - 后台线程每次批量取出最多 8 本书，调用 `fontdue` 光栅化书脊文字并打包进图集页（Atlas Page）。
   - 每帧主渲染循环开始前，从无锁队列中提取已就绪的图集脏矩形（Dirty Rect），调用 `queue.write_texture` 上传（严格控制单帧上传带宽 ≤ 2MB，确保帧时间稳定在 16.6ms 以内）。

## 4. 双进程跨应用 --prewarm 预热机制

### 4.1 IPC 协议扩展（vplib-common）

在 V2.0 命名管道（Windows `\\.\pipe\conilibrary_ipc`）与 Android Intent/Binder 协议中新增预热与激活原语：

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum IpcControlMessage {
    /// V2.1 新增：查询预热进程状态
    PingPrewarm,
    /// V2.1 新增：唤醒已预热的阅读器窗口并加载指定书籍
    ActivateBook {
        book_uri: String,
        chapter_index: Option<u32>,
        progress_offset: Option<u64>,
        /// 触发时间戳（用于端到端切换耗时统计）
        dispatch_timestamp_ms: u64,
    },
    /// V2.1 新增：通知预热进程优雅退出
    ShutdownPrewarm,
}
```

> 请谨慎使用此类代码。

### 4.2 跨进程预热与秒切时序图

> （图表占位：显示安全码 / 下载 SVG 格式图表）

### 4.3 资源回收与防僵尸进程保护

- **父进程心跳绑定**：`--prewarm` 启动时传入 `--parent-pid <PID>`，后台看门狗每 5 秒检测父进程是否存活；若 ConiLibrary 退出或崩溃，ConiReader 预热实例在 5 秒内自动退出。
- **空闲超时自毁**：若预热进程启动后连续 60 秒未收到 `ActivateBook` 指令，自动释放 wgpu 上下文并正常退出进程，避免长期占用显存（VRAM）与内存。

## 5. 性能埋点与验收标准（StartupProfiler）

在 `vplib-common/src/profiler.rs` 中实现零开销统计探针（Release 默认关闭，可通过环境变量 `VPLIB_PROFILE_STARTUP=1` 或 `--profile-startup` 启用）：

| 埋点代号 | 触发位置 | 验收阈值（Windows / Android 中端设备） |
| --- | --- | --- |
| T0 -> T1 | `main()` 入口 -> OS 窗口句柄创建完成 | ≤ 15ms |
| T1 -> T2 (Reader) | 窗口创建 -> `CpuFallbackRenderer` 首帧文字上屏 | ≤ 15ms（累计 ≤ 30ms） |
| T1 -> T2 (Library) | 窗口创建 -> 3D 书架骨架几何体首帧上屏（二次启动） | ≤ 85ms（累计 ≤ 100ms） |
| T2 -> T3 (Reader) | 后台 wgpu 管线就绪并完成 `GpuActive` 无缝热切换 | ≤ 350ms（后台异步，不阻塞交互） |
| T_IPC_ACTIVATE | ConiLibrary 发送 `ActivateBook` -> ConiReader 窗口可见且首帧上屏 | ≤ 50ms |