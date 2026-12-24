markdown
# 虚拟3D个人图书馆 App（ConiLibrary）— Windows 桌面端技术开发规范（V1.2）

| 文档编号 | `docs/WINDOWS_DESKTOP_SPEC.md` |
| :--- | :--- |
| 关联基准文档 | `docs/PRD_V1.1.md`、`AGENTS.md`、`TASKS.md`（阶段九：T35–T44） |
| 目标平台 | Windows 10 (1903+) / Windows 11（x86_64 优先，兼顾 ARM64） |
| 核心定位 | **纯 Rust 原生桌面端**：100% 复用 `vplib-renderer`、`vplib-scene`、`vplib-reader` 与 `vplib-sync` 核心引擎，实现与 Android 端功能对等、局域网无缝同步的桌面立体书房 |
| 窗口与形态 | 默认逻辑尺寸 **`1360 × 910`（3:2 双页黄金比例，对齐 Surface Duo 展开比例）**，支持一键沉浸全屏（`F11`）及宽屏双页对开阅读 |

---

## 1. 设计目标与跨端对等原则

Windows 桌面端严格遵循 **“零 Electron、零 WebView、100% 复用 Rust 核心引擎”** 原则，直接在同一进程内调用四大核心 Crate，消除跨语言桥接开销（冷启动 `< 0.8s`，安装包体积 `< 15MB`）：

1. **功能完全对等**：完整支持 L1 图书馆俯视图（中央「常用书架」、21 分类色区、底部「服务台」、右侧「阅读区」）、L2 书架平视与抽书动画、L3 自研阅读内核（EPUB / TXT / PDF）、21 大分类自动归类，以及与 Android 手机/平板的局域网 mDNS + QUIC 双向同步。
2. **双页拟物形态适配**：默认启动窗口尺寸设为逻辑分辨率 **`1360 × 910`（宽高比 3:2，对齐 Surface Duo 展开后的双屏宽屏比例）**，在阅读模式下自动启用**左右双页对开排版（Dual-Page Spread）**，还原真实摊开纸质书的阅读体验。

---

## 2. 总体技术架构（`vplib-desktop` Crate）

在现有 Cargo Workspace（`rust-core/Cargo.toml`）下新增桌面端二进制宿主 crate **`vplib-desktop`**：

```text
┌──────────────────────────────────────────────────────────────┐
│           Windows 宿主层（vplib-desktop · 纯 Rust）           │
│  · 窗口与输入：winit（1360×910 3:2默认窗口 / F11全屏 / 拖拽）  │
│  · 悬浮交互UI：egui + egui-wgpu（服务台检索/21分类/同步面板）   │
│  · 本地持久化：rusqlite（与 Android Room 表结构 100% 对齐）     │
│  · 原生能力桥接：rfd（文件选择）+ WinRT Windows.Data.Pdf       │
└───────────────────────────────┬──────────────────────────────┘
                                │ 零拷贝进程内直接调用
┌───────────────────────────────▼──────────────────────────────┐
│                 共享 Rust 核心引擎（100% 复用）                 │
│  ├─ vplib-renderer：wgpu（DX12 优先 / Vulkan 降级）渲染管线    │
│  ├─ vplib-scene：L1俯视 ↔ L2书架 ↔ L3双页阅读 统一状态机       │
│  ├─ vplib-reader：EPUB/TXT语义清洗 + 中文避头尾双页排版 + 翻页  │
│  └─ vplib-sync：mDNS发现 + UDP兜底 + QUIC多路复用 + 冲突合并    │
└──────────────────────────────────────────────────────────────┘
请谨慎使用此类代码。

核心新增 Rust 依赖（仅 vplib-desktop 启用）

• 窗口与事件循环：winit（启用 Windows 拖放 DragAndDrop 与高 DPI 缩放感知）
• 悬浮工具层：egui、egui-wgpu、egui-winit（直接挂载为 wgpu 顶层 RenderPass，渲染搜索浮层、分类抽屉、划词悬浮条与同步面板）
• 本地数据库：rusqlite（启用 bundled 特性免外部 DLL 依赖）
• 系统文件弹窗：rfd（调用 Windows 原生 IFileOpenDialog）
• 系统 PDF 与字体：windows crate（调用 Windows.Data.Pdf 光栅化单页位图）、fontdb（自动扫描 C:\Windows\Fonts\ 加载微软雅黑/宋体/思源黑体）

3. 窗口管理与显示状态机


3.1 窗口尺寸与比例规范

• 初始默认尺寸：逻辑尺寸 1360 × 910（严格 3:2 比例，在 100% DPI 下为 1360×910 px，在 150% DPI 下自动缩放为 2040×1365 px 物理像素），启动时自动居中于主显示器工作区。
• 最小尺寸约束：min_inner_size = 960 × 640，防止窗口过小导致 3D 书架文字或 UI 挤压。
• 窗口状态记忆：关闭应用或切换全屏前，通过 atomic_fs 将窗口坐标、尺寸及全屏状态原子写入 %APPDATA%\ConiLibrary\window_state.json。

3.2 全屏切换状态机

• 支持快捷键 F11 或点击右上角「展开全屏」图标在 标准窗口模式（Windowed） 与 无边框沉浸全屏（Fullscreen::Borderless(None)） 之间无缝切换；在全屏模式下按 Esc（当未打开搜索/详情弹窗时）退出全屏。
• 窗口尺寸变化（WindowEvent::Resized）时同步重建 wgpu::SurfaceConfiguration 并触发 vplib-reader 锚定当前段落 char_offset 重新分页。

4. 宽屏双页对开阅读模式（Dual-Page Spread）

针对 1360 × 910 及全屏宽屏视口，vplib-reader 新增双页排版模式：
1. 自适应单/双页切换：
	• 当视口宽高比 aspect_ratio >= 1.25（包括默认 1360 × 910 及常规横屏全屏）时，自动启用左右双页对开模式（左页显示偶数页 2N，右页显示奇数页 2N+1）。
	• 当用户将窗口拉窄至竖屏比例（aspect_ratio < 1.25）时，自动平滑回退为单页模式。
2. 纸质书脊拟物细节：
	• 双页模式下，屏幕正中央（x = 0.5 处）叠加一道柔和的中缝书脊装订线渐变阴影，左右两侧分别绘制页眉（章节名）与页脚（当前页/总页数及阅读百分比）。
3. 双页仿真卷曲翻页（page_curl.wgsl 扩展）：
	• 翻页时将「当前左右双页」渲染至 TexCurrent，将「下两页」渲染至 TexNext，在 page_curl.wgsl 中以中缝为装订轴线实现整页向左侧翻折的物理卷曲动画。

5. 桌面端交互与快捷键映射表

为发挥桌面端键鼠与触控板效率，在保留完整鼠标拖拽仿真翻页与长按/拖拽划词的基础上，映射以下快捷键：

交互场景	操作方式（鼠标 / 键盘 / 触控板）	触发行为
全局窗口
	F11	切换沉浸全屏 / 标准 1360×910 窗口
全局检索
	Ctrl + F 或点击 L1「服务台」	唤起服务台全局搜索浮层（支持首字母与关键词即时筛选）
L1 图书馆俯视
	鼠标滚轮 / 触控板双指捏合	以鼠标指针为中心平滑缩放馆区视角
L1 图书馆俯视
	鼠标左键拖拽 / 方向键	平移俯视视角；左键单击书架组飞入 L2
L2 书架平视
	A / D 或 ← / → 或滚轮横向	切换同分类区相邻书架
L2 书架平视
	鼠标悬停书脊 / 左键点击	悬停微弱高亮；点击触发抽出 40% 动画并弹出详情卡片
L3 阅读模式
	→ / ↓ / Space / PageDown	向后翻一页（双页模式下向后翻两页）
L3 阅读模式
	← / ↑ / PageUp	向前翻一页（双页模式下向前翻两页）
L3 阅读模式
	鼠标左键按住拖选文本	激活文本选区高亮，松开后弹出悬浮工具条（复制/荧光划线/写想法）
L3 阅读模式
	Ctrl + B	为当前阅读页添加/取消书签
通用返回
	Esc 或鼠标侧键（Back）	依次关闭弹窗 -> 退出 L3 回 L2 -> 退出 L2 回 L1 -> 退出全屏
批量导书
	直接从资源管理器拖入窗口（Drag & Drop）	支持拖入单个文件、多选文件或整个文件夹，自动执行 BLAKE3 去重与 21 类归档


6. 本地存储与多端同步兼容性（SQLite 对齐规范）

Windows 桌面端的数据目录默认位于 %LOCALAPPDATA%\ConiLibrary\（包含 library.db、books/ 书库副本、covers/ 封面缓存及 certs/ 自签名设备密钥）：
1. 表结构 100% 同构：rusqlite 建表语句（books、bookmarks、notes、devices、sync_log）的列名、数据类型、时间戳精度（Unix 毫秒时间戳）及 MessagePack 载荷格式必须与 Android Room 数据库完全一致，确保 Windows 与 Android 之间可直接增量同步 sync_log。
2. 数据安全铁律：严格遵守 AGENTS.md，禁止使用 DROP TABLE 或直接覆盖写入文件；所有数据库变更必须通过 user_version 增量 Migration 升级，所有文件写入必须经过 atomic_fs（.tmp -> fsync -> .bak -> rename）。
3. 局域网发现与防火墙：首次启动调用 mdns-sd 监听 _vplib._tcp.local. 及 UDP 47890 广播端口，与局域网内 Android 手机/平板自动互相发现并支持 6 位配对码 / 二维码双向互扫配对。

7. 构建与发布规范

• 编译目标：x86_64-pc-windows-msvc（主力）与 aarch64-pc-windows-msvc。
• 图形后端优先级：默认请求 wgpu::Backends::DX12，在老旧显卡或虚拟机环境下自动无缝降级至 wgpu::Backends::VULKAN 或 GL。
• 打包输出：通过 scripts/build-windows.ps1 编译 Release 单文件可执行程序 ConiLibrary.exe（开启 LTO 与符号剥离，总体积严格控制在 ≤ 15MB）。

如果你想继续完善 Windows 桌面端的开发任务清单，我可以为你提供：
可直接追加到 TASKS.md 末尾的阶段九任务文本（T35–T44），方便你直接复制粘贴进本地 TASKS.md同步更新后的 AGENTS.md 与 README.md 增量补充段落
