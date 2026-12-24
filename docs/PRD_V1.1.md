# 虚拟3D个人图书馆 App（ConiLibrary）
## 产品需求文档（PRD）与技术开发方案 V1.1（含自研阅读内核与多设备同步）

| 项目名称 | 虚拟3D个人图书馆（Virtual Personal Library / ConiLibrary） |
| :--- | :--- |
| 文档版本 | V1.1（完整定稿版） |
| 目标平台 | Android 移动端（优先） + Windows 原生桌面端（同步扩展，详见 `docs/WINDOWS_DESKTOP_SPEC.md`） |
| 核心形态 | 3D 图书馆主场景 + 微信读书/多看级 Rust+wgpu 自研阅读器 + 多设备局域网同步 |
| 底层技术栈 | **Rust + wgpu（3D渲染 & 自研阅读内核） + Kotlin/Compose（Android宿主） + winit/egui（Windows宿主）** |
| 同步技术栈 | **mDNS/DNS-SD 发现 + QUIC/TLS 传输 + 增量日志 + BLAKE3 内容寻址分块同步** |

---

# 第一部分：产品需求文档（PRD）

## 1. 产品定位与核心价值

打造一款**沉浸式个人电子书管理与阅读应用**。用户导入本地电子书后，系统自动解析元数据并按 **21 大分类**整理上架，呈现在可交互的 3D 虚拟图书馆中。用户以“逛图书馆”方式俯视全局、在服务台查书、走近书架、抽书阅读；点击开始阅读后，书脊直接在当前 wgpu 渲染管线内无缝展开为高清书页，提供微信读书/多看级别的中文排版与物理仿真翻页体验。

同时支持 **Android 手机、平板、Windows 电脑** 在同一局域网内自动发现彼此，并双向同步图书文件、书库元数据、阅读进度与字符偏移级划线笔记，形成个人多端立体书房。

**核心原则：Rust + wgpu 引擎负责“3D 逛馆、空间记忆、专业排版与仿真阅读”，宿主层（Android / Windows）负责“本地存储、系统能力桥接与悬浮交互 UI”。**

---

## 2. 核心交互流程

```text
[App启动]
   │
   ▼
L1 图书馆俯视图（3D主场景 · 默认入口）
   ├─ 环形/方阵书架布局 + 中央「常用书架」 + 底部「服务台/入口」 + 右侧「阅读区」
   ├─ 右下角「图书分类索引」图例卡片（支持点击高亮对应区域）
   ├─ 顶部/角落「附近设备」角标（自动发现手机/平板/电脑）
   ├─ 点击「服务台」/ Ctrl+F → 唤起全局检索与导览浮层（查书后镜头自动飞向目标书架）
   ├─ 点击「常用书架」/「阅读区」 → 直达最近在读/置顶书架
   ├─ 点击任意分类书架组 → 贝塞尔曲线镜头平滑飞入
   ▼
L2 书架效果图（3D中观视图）
   ├─ 正面平视暖木色书架（标准 5列 × 6层 书格）
   ├─ 书脊颜色按21类分类编码，动态渲染书名、作者、进度与书签丝带状态
   ├─ 左右滑动/方向键切换同区相邻书架；点击书脊 → 抽书动画 + 书籍详情浮层
   ▼
L3 Rust + wgpu 自研阅读器（同 Surface 无缝展开，无黑屏跳转）
   ├─ 支持 EPUB / TXT（自研语义清洗与中文排版） + PDF（原生光栅化纹理注入）
   ├─ 窄屏单页 / 宽屏（如 Windows 1360×910 3:2 比例）左右双页对开排版
   ├─ 3D 仿真卷曲翻页（page_curl.wgsl）、中文避头尾法则、长按/拖拽划词批注
   └─ 退出阅读回传进度 → 3D书架与中央「常用书架」实时刷新书签与排序
```

---

## 3. 视觉与空间布局

### 3.1 俯视图（L1）空间分区
L1 俯视图采用**“核心环形 + 外围辐射 + 功能地标”**布局：
- **中央核心圈（常用书架）**：动态映射用户最近在读、高频打开与手动置顶的书籍，无需深翻分类即可直达。
- **主藏书区（21大分类书架群）**：按五大色系分区环绕排布，每组书架顶部带有分类铭牌。
- **底部中央（入口 & 服务台）**：点击**「服务台」**触发全局书籍检索、智能导览与批量导入入口。
- **右侧功能区（阅读区）**：展示今日阅读时长统计与“当前在读”快捷桌面卡片。
- **右下角（图书分类索引）**：图例卡片，点击图例项可直接高亮对应区域的书架组。
- **左下角（指北针/视角重置）**：一键恢复默认全局俯视视角。
- **顶部状态角标**：显示局域网在线设备数、同步进度及冲突提醒。

### 3.2 21 大分类空间与颜色映射

| 区域 | 空间位置 | 主色调 | 包含分类（共 21 类） |
| :--- | :--- | :--- | :--- |
| **A区 人文文学** | 左上 / 左中 | 蓝、绿、青 | 1.文学与小说；2.古籍与传统文化；3.语言学习；4.艺术与设计；5.动漫与幽默 |
| **B区 历史社科** | 左下 / 中左 | 橙、棕、砖红 | 6.历史与传记；7.哲学与宗教；8.政治、军事与社会；9.法律；10.教育、考试与教辅 |
| **C区 经管成长** | 中上 / 暖色区 | 暖黄、浅橙、金 | 11.经济、金融与商业；12.成功/励志与个人成长；13.心理学 |
| **D区 科技自然** | 右侧 / 中右 | 紫、黄、青 | 14.计算机与信息技术；15.自然科学与科普；16.工程与技术；17.医学与健康 |
| **E区 生活专刊** | 外围靠墙 / 入口区 | 粉、浅灰、混色 | 18.生活与休闲；19.童书与青少年；20.进口原版书；21.杂志/期刊 |

### 3.3 书架视图（L2）视觉规范
- **材质与结构**：暖木色书架背板与隔板，正面平视，标准单组为 **5列 × 6层**（支持随单类藏书量动态扩展横向列数）。
- **书脊视觉映射**：
  - **颜色**：严格继承所属 21 分类色系（同色系内做微弱明度梯度以区分单册）。
  - **厚度与高度**：厚度映射页数/文件大小（18mm~55mm 视觉比例），高度微调模拟精装/平装错落感。
  - **状态标识**：在读（顶部露出血红/金色书签丝带）、已读完（书脊底部微光圆点）、未读（标准状态）、空位（木纹深色空槽）。

---

## 4. 功能需求

### 4.1 3D 图书馆场景
- **俯视图交互**：双指缩放/滚轮缩放、拖拽平移、点击书架热区与功能地标（服务台、常用书架、阅读区）。
- **空间转场**：点击书架组触发贝塞尔曲线镜头飞入动画，平滑切换至 L2 书架正面视角；返回操作平滑拉远回 L1。
- **书架视图交互**：左右滑动/方向键切换相邻书架；点击书脊触发向 Z 轴抽出 40% 的补间动画，同时弹出书籍详情浮层（封面、简介、进度、开始阅读、调整分类）。
- **画质分级**：高端设备开启 MSAA 抗锯齿与抽书实时投影；低端设备自动降级为 0.75x 分辨率与烘焙阴影。

### 4.2 书库管理与自动分类
- **本地导入**：Android 端支持 SAF 选择单文件/多文件或递归扫描文件夹；Windows 端支持原生文件对话框与窗口拖拽（Drag & Drop）批量导入；统一基于 BLAKE3 哈希自动去重。
- **元数据解析**：自动提取书名、作者、封面、页数、ISBN、语言及内容简介。
- **21 类自动归类**：内置关键词词典 + 出版社/中图法映射规则自动归入 21 类；支持在详情页手动修改分类并触发 3D 书架位置重排。

### 4.3 微信读书/多看级自研阅读器（`vplib-reader`）
- **无缝空间展开**：在 L2 点击「开始阅读」后，书脊在 3D 空间内旋转放大并掀开封面，直接过渡至 wgpu 阅读视图，全程不切换 Activity、零黑屏闪烁。
- **专业中文排版**：支持 EPUB / TXT 语义清洗与主题接管（羊皮纸、护眼绿、纯黑夜间），严格遵循中文避头尾禁则、标点挤压及中英文混排呼吸间距；百万字长篇小说后台双队列异步分页秒开。
- **自适应单/双页模式**：移动端竖屏自动采用单页排版；宽屏设备（如 Windows 默认 `1360 × 910` 3:2 比例窗口或横屏平板）自动切换为**左右双页对开排版**，中央渲染书脊装订线渐变阴影。
- **交互与批注**：支持 3D 仿真卷曲翻页、平滑覆盖与上下滚动三种模式；支持长按/鼠标拖选文本（水滴光标 + 悬浮工具条：复制/荧光划线/波浪线/写想法），批注按 `(chapter_index, start_char_offset, end_char_offset)` 持久化，调整字号或跨端同步后位置 100% 精准对齐。

### 4.4 服务台检索与分类索引
- **服务台查询**：点击 L1「服务台」或使用搜索快捷键，支持按书名、作者、ISBN、笔记内容搜索；点击搜索结果后，3D 镜头自动飞入对应书架并高亮闪烁目标书脊。
- **分类索引抽屉**：展示 21 分类色块、各分类藏书总数与未读数，点击一键直达对应书架。

### 4.5 多设备服务发现与同步

#### 4.5.1 设备发现与配对
- **自动发现**：同一局域网内自动发现运行本应用的 Android 手机、平板与 Windows 桌面端节点。
- **安全配对**：首次配对需输入 6 位动态配对码或扫描二维码，完成 TLS 证书指纹交换与绑定；支持局域网受限环境下 UDP 广播及手动输入 IP 兜底连接。

#### 4.5.2 同步内容与冲突解决
- **同步范围**：图书原文件（BLAKE3 内容寻址去重 + 2MB 分块断点续传）、书库元数据（21分类与书架坐标）及阅读状态（进度、书签、字符偏移划线笔记）。
- **冲突策略**：阅读进度默认取 `max(进度百分比)` 或最新 `lastReadTime`；分类与书架位置按 LWW 合并；笔记与书签按 UUID 取集合并集（删除操作通过 `tombstone` 标记同步）；同书名不同 `contentHash` 保留双版本并追加来源设备名后缀。
- **3D 局部联动**：增量同步完成后，Rust 引擎仅局部刷新受影响的书架分区与书脊实例，不重建整个 3D 场景。

---

## 5. 非功能性需求

| 指标维度 | 目标要求 |
| :--- | :--- |
| **3D 与阅读渲染帧率** | 中端 Android 稳定 ≥ 45~60 fps；Windows 桌面端稳定 ≥ 60 fps |
| **冷启动耗时** | Android 进入 L1 主场景 ≤ 2.5s；Windows 桌面端冷启动 ≤ 0.8s |
| **包体体积控制** | Android Rust 核心模块增量 ≤ 1000MB；Windows 独立安装包 ≤ 1500MB（均按需加载系统字体） |
| **海量书库容量** | 支持 5,000+ 册元数据管理，视锥剔除仅渲染当前可见书架 |
| **纯离线可用性** | 3D 逛馆、阅读、局域网多端同步均无需外网连接 |
| **设备发现延迟** | 同局域网内发现延迟 ≤ 3s |
| **传输安全与隐私** | TLS 证书固定（Pinning）+ 配对鉴权；所有文件写入强制原子化防损坏 |

---

# 第二部分：技术开发方案

## 6. 总体跨平台架构

```text
┌─────────────────────────────────────┐  ┌─────────────────────────────────────┐
│   Android 宿主层 (Kotlin+Compose)   │  │  Windows 桌面宿主 (vplib-desktop)   │
│ · Room(SQLite) / SAF导入 / 悬浮UI   │  │ · winit(1360×910 3:2 / F11全屏)     │
│ · PdfRenderer 硬件光栅化纹理桥接    │  │ · egui悬浮UI / rusqlite / WinRT PDF │
└─────────────────┬───────────────────┘  └──────────────────┬──────────────────┘
                  │ UniFFI + 薄 JNI                         │ 进程内零拷贝直调
┌─────────────────▼─────────────────────────────────────────▼──────────────────┐
│                       共享 Rust 核心引擎（100% 跨平台复用）                   │
│  ├─ vplib-renderer：wgpu 渲染管线（Vulkan / DX12 / GLES）+ GPU Instancing     │
│  ├─ vplib-scene：L1俯视 ↔ L2书架 ↔ L3展开阅读 统一空间状态机与射线拾取       │
│  ├─ vplib-reader：EPUB/TXT语义清洗 + cosmic-text中文分页 + glyphon + 翻页着色 │
│  └─ vplib-sync：mDNS发现 + UDP兜底 + QUIC多路复用 + BLAKE3分块与冲突合并     │
└──────────────────────────────────────────────────────────────────────────────┘
```

---

## 7. 技术选型

| 模块层级 | 核心选型 | 决策依据 |
| :--- | :--- | :--- |
| **3D 与阅读共享渲染** | **`Rust + wgpu`** | 统一承载 3D 书房与 2D/3D 仿真阅读管线，包体极小、内存安全、无外部引擎与 WebView 膨胀 |
| **EPUB/TXT 解析清洗** | `zip` + `roxmltree` + `html5ever` + `lightningcss` | 剔除冗余网页标签与干扰 CSS，提炼轻量语义块树（Semantic Block Tree）供统一主题排版 |
| **中文排版与文字渲染** | `cosmic-text` + `glyphon` + `fontdue` | `cosmic-text` 处理复杂中文避头尾与混排塑形，`glyphon` 基于 wgpu 字形图集高效渲染 |
| **多设备局域网同步** | `mdns-sd` + `quinn` + `rustls` + `rcgen` + `blake3` | QUIC 多路复用分离控制流（Stream 0）与文件分块流（Stream 1..N），支持断点续传与 TLS 固定 |
| **跨平台宿主层** | Android: `Kotlin + Compose + Room + UniFFI`<br>Windows: `winit + egui + rusqlite + WinRT` | 零 Electron/WebView，保持极速启动与系统级原生文件/字体/PDF 能力调用 |

---

## 8. 3D 场景与自研阅读内核实现

### 8.1 L1 俯视图与 L2 GPU Instancing 书脊
- **L1 俯视图**：固定倾角透视/正交混合投影，远景书架采用低多边形代理网格 + 烘焙 AO，21 个分类书架组及地标绑定独立 `AABB` 射线包围盒。
- **L2 书架与动态书脊图集**：所有书脊共享倒角立方体 Mesh，通过 **GPU Instancing** 单次 DrawCall 批量绘制；后台线程池按需光栅化当前可见 2~3 组书架的中文书名写入 `2048×2048` 纹理图集，结合 LRU 淘汰释放显存。

### 8.2 `vplib-reader` 语义清洗与中文分页引擎
- **语义清洗**：将 XHTML 映射为 `Heading`、`Paragraph`、`Blockquote`、`Image`、`ListItem`、`Divider` 等语义块，忽略原书写死的背景与字体颜色，动态应用用户阅读主题。
- **中文避头尾与标点挤压**：严格遵守行首禁则（`，。！？；：、》」』】）`）、行尾禁则（`《「『【（`）及连续全角标点宽度压缩。
- **异步双队列分页**：高优队列优先排版当前章及前后各 1 章（`< 30ms` 出图）；低优后台线程池静默计算全书页码映射；字号或窗口比例变更时以当前段落 `char_offset` 为锚点重排，阅读位置纹丝不动。
- **单/双页自适应与仿真翻页**：当视口 `aspect_ratio >= 1.25`（如 Windows `1360 × 910` 窗口）时启用左右双页对开排版与中缝阴影；`page_curl.wgsl` 在片元着色器中基于双离屏纹理（`TexCurrent` / `TexNext`）实时计算物理圆柱体卷曲与动态投影。

### 8.3 跨字号持久化划线与 PDF 桥接
- **划词状态机**：基于每页行包围盒与字符矩形二分命中字符，支持水滴手柄拖拽选区；笔记与高亮按 `(chapter_index, start_char_offset, end_char_offset)` 存入数据库，跨设备/跨字号精确还原。
- **PDF 纹理桥接**：Android 调用 `PdfRenderer`、Windows 调用 `Windows.Data.Pdf` 在后台线程光栅化单页位图上传 `wgpu::Texture`，复用同一套翻页与书签交互。

---

## 9. 数据模型与存储安全规范

### 9.1 跨端同构数据库表结构（Android Room & Windows SQLite）
```sql
CREATE TABLE books (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  author TEXT,
  category_id TEXT NOT NULL,
  shelf_id TEXT NOT NULL,
  slot_index INTEGER NOT NULL,
  spine_color TEXT NOT NULL,
  thickness REAL NOT NULL,
  height REAL NOT NULL,
  page_count INTEGER DEFAULT 0,
  progress REAL DEFAULT 0.0,
  last_char_offset INTEGER DEFAULT 0,
  status TEXT NOT NULL,           -- UNREAD / READING / FINISHED
  file_path TEXT NOT NULL,
  format TEXT NOT NULL,           -- EPUB / PDF / TXT
  content_hash TEXT NOT NULL,     -- blake3:...
  updated_at INTEGER NOT NULL,    -- Unix 毫秒时间戳
  origin_device TEXT NOT NULL,
  is_deleted INTEGER DEFAULT 0    -- 软删除标记
);

CREATE TABLE notes (
  uuid TEXT PRIMARY KEY,
  book_id TEXT NOT NULL,
  chapter_index INTEGER NOT NULL,
  start_char_offset INTEGER NOT NULL,
  end_char_offset INTEGER NOT NULL,
  quote_text TEXT NOT NULL,
  comment TEXT,
  style_type TEXT NOT NULL,       -- HIGHLIGHT / UNDERLINE / BOOKMARK
  color_hex TEXT,
  updated_at INTEGER NOT NULL,
  is_deleted INTEGER DEFAULT 0
);

CREATE TABLE devices (
  device_id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  device_type TEXT NOT NULL,      -- phone / tablet / desktop
  cert_fp TEXT NOT NULL,          -- TLS 证书 SHA-256 指纹
  last_ip TEXT,
  last_seen INTEGER,
  trusted INTEGER DEFAULT 0
);

CREATE TABLE sync_log (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  entity_type TEXT NOT NULL,      -- book / progress / note / shelf
  entity_id TEXT NOT NULL,
  op TEXT NOT NULL,               -- upsert / tombstone
  payload BLOB,                   -- MessagePack 序列化载荷
  updated_at INTEGER NOT NULL,
  device_id TEXT NOT NULL,
  synced INTEGER DEFAULT 0
);
```

### 9.2 数据安全铁律（对齐 `AGENTS.md`）
- **无损迁移**：严禁使用 `fallbackToDestructiveMigration()` 或 `DROP TABLE`，所有表结构升级必须编写显式增量 `Migration`。
- **原子写入**：所有用户配置、窗口状态（`window_state.json`）、封面缓存与同步文件必须遵循 `.tmp -> fsync -> .bak -> rename` 原子写入流程。

---

## 10. 多设备服务发现与 QUIC 同步协议

1. **发现机制**：主通道注册/监听 `_vplib._tcp.local.`（`mdns-sd`），兜底通道使用 UDP 广播（端口 `47890`）及二维码扫码 / 手动 `IP:Port` 直连。
2. **安全握手**：首次连接生成 ECDSA P-256 自签名证书，通过 6 位动态配对码或扫码交换并固定（Pinning）双方证书指纹。
3. **QUIC 多路复用**：
   - **Stream 0（高优先级控制流）**：交换版本向量并双向同步 `MessagePack` 编码的 `sync_log` 增量变更（进度、分类、字符偏移笔记）。
   - **Stream 1..N（低优先级文件流）**：按 2MB 分块并发传输电子书原文件，每块附带 `BLAKE3` 校验和，支持断网重连断点续传。

---

## 11. 工程目录结构

```text
conilibrary/
├── docs/                         # 产品需求与技术规范目录
│   ├── PRD_V1.1.md               # 核心产品需求与技术开发方案（本文件）
│   └── WINDOWS_DESKTOP_SPEC.md   # Windows 桌面端专项技术规范（1360×910 3:2双页/全屏）
├── AGENTS.md                     # AI Agent 数据安全与架构开发宪章（最高优先级）
├── TASKS.md                      # 44 个超细粒度原子开发任务清单（T01–T34 安卓 / T35–T44 Windows）
├── README.md                     # 项目总览与 AI Agent 导航入口
├── .gitignore                    # 安全隔离与构建产物过滤配置
├── app/                          # Android 宿主工程（Kotlin + Compose + Room + 悬浮UI）
├── rust-core/                    # Rust Cargo Workspace
│   └── crates/
│       ├── vplib-renderer/       # wgpu 渲染管线、GPU Instancing、动态中文书脊图集
│       ├── vplib-scene/          # L1俯视 ↔ L2书架 ↔ L3阅读 统一空间状态机与拾取
│       ├── vplib-reader/         # 自研阅读内核（语义清洗、单/双页排版、划词与翻页Shader）
│       ├── vplib-sync/           # mDNS发现、UDP兜底、QUIC传输、分块校验与冲突合并
│       ├── vplib-ffi/            # Android UniFFI 接口暴露与薄 JNI 入口
│       └── vplib-desktop/        # Windows 原生桌面端宿主（winit + egui + rusqlite + WinRT PDF）
└── scripts/                      # build-rust.sh（Android）与 build-windows.ps1（Windows）构建脚本
```

---

## 12. 阶段里程碑与核心验收标准（DoD）

| 阶段 | 对应任务 | 核心目标与交付产出 |
| :--- | :--- | :--- |
| **M1：基座与安全** | T01–T07 | 完成双端 Workspace、防损坏原子写入工具、UniFFI/JNI 生命周期与 wgpu 清屏渲染底座 |
| **M2：3D 图书馆交互** | T08–T15 | 完成 L1 俯视拓扑、L1↔L2 镜头飞入、GPU Instancing 书脊、动态中文图集与抽书动画 |
| **M3：书库与分类** | T16–T20 | 完成 Room 无损数据库、21 大分类自动映射、BLAKE3 批量导书、服务台检索与常用书架 |
| **M4：自研阅读内核** | T21–T25 | 完成 `vplib-reader` 语义清洗、中文避头尾分页、`page_curl.wgsl` 仿真翻页、跨字号划词批注与书脊丝带联动 |
| **M5：多端局域网同步** | T26–T32 | 完成 mDNS/UDP 发现、6 位码配对与 TLS 固定、QUIC 增量日志与 2MB 分块断点续传 |
| **M6：压测与调优** | T33–T34 | 完成三档画质自适应、静止降频节能与 5,000+ 册大书库性能压测 |
| **M7：Windows 桌面端** | T35–T44 | 完成 `vplib-desktop`（`1360×910` 3:2 默认窗口、`F11` 全屏、宽屏双页对开阅读、WinRT PDF 及与 Android 双向同步） |
