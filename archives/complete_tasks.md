# 已完成任务归档（Complete Tasks Archive）

> 本文件归档 `TASKS.md` 中已完成（`[x]`）的任务，任务定义保持原样，便于追溯历史。新任务请写入 `TASKS.md`。

---

# 虚拟3D个人图书馆 App（V1.1）— AI Agent 超细粒度开发任务清单（T01–T35）

> **Agent 全局执行协议（必读）**
> 1. **最高宪章**：开始任何操作前必须遵守根目录 `AGENTS.md` 中的《用户数据绝对安全规范》与《变更前强制确认机制》。
> 2. **原子化节奏**：每次仅领取并完成 **1 个 `[ ]` 任务**。单次变更严格限制在该任务指定的目标路径内，严禁顺手重构无关文件。
> 3. **验证门禁**：编码完成后必须执行对应的检验命令（Rust 侧 `cargo check/test` 或 Android 侧 `./gradlew testDebugUnitTest`），全部通过后再将该任务勾选为 `[x]`。

---

## 阶段一：工程脚手架与数据安全基座（M1-Part1）

- [x] **T01：初始化 Android Jetpack Compose 宿主工程结构**
  - **目标路径**：`app/build.gradle.kts`、`app/src/main/AndroidManifest.xml`、`app/src/main/java/com/vplib/MainActivity.kt`
  - **实现要求**：配置 `minSdk = 26`、`targetSdk = 35`、Jetpack Compose BOM、Room 与 Coroutines 依赖；声明网络、局域网组播（`CHANGE_WIFI_MULTICAST_STATE`）与相机扫码权限；搭建空壳 `MainActivity`。
  - **验收标准（DoD）**：执行 `./gradlew assembleDebug` 编译通过（Exit Code 0）。

- [x] **T02：初始化 Rust Cargo Workspace 与 5 个核心子 Crate**
  - **目标路径**：`rust-core/Cargo.toml`、`rust-core/crates/{vplib-renderer,vplib-scene,vplib-reader,vplib-sync,vplib-ffi}/Cargo.toml`
  - **实现要求**：建立 Workspace 统一依赖管理（`wgpu`、`glyphon`、`cosmic-text`、`zip`、`roxmltree`、`html5ever`、`lightningcss`、`glam`、`fontdue`、`mdns-sd`、`quinn`、`rustls`、`rcgen`、`blake3`、`serde`、`rmp-serde`、`uniffi`、`jni`、`ndk`）；配置 Release Profile（`lto = "fat"`、`codegen-units = 1`、`strip = true`、`panic = "abort"`）。
  - **验收标准（DoD）**：在 `rust-core/` 下执行 `cargo check --workspace` 零错误通过。

- [x] **T03：编写跨平台交叉编译脚本（cargo-ndk）**
  - **前置依赖**：T01, T02
  - **目标路径**：`scripts/build-rust.sh`、`scripts/build-rust.ps1`
  - **实现要求**：使用 `cargo-ndk` 编译 `arm64-v8a` 目标（项目现阶段仅支持 ARMv8 / arm64-v8a，不再构建 `armeabi-v7a`），自动将生成的 `librust_core.so` 复制到 `app/src/main/jniLibs/` 对应架构目录，并检查 `.so` 体积是否超出 1000MB 预警阈值。
  - **验收标准（DoD）**：执行脚本后在 `jniLibs/arm64-v8a/` 下成功产出 `librust_core.so`。

- [x] **T04：实现防损坏原子文件写入工具（Rust & Kotlin 双端）**
  - **前置依赖**：T01, T02
  - **目标路径**：`rust-core/crates/vplib-sync/src/atomic_fs.rs`、`app/src/main/java/com/vplib/util/AtomicFileWriter.kt`
  - **实现要求**：严格按照 `AGENTS.md` 实现原子写入：`写入 .tmp 临时文件 -> 校验数据长度/哈希 -> 刷盘 (fsync / FileDescriptor.sync) -> 保留 .bak 备份 -> 原子重命名覆盖原文件 (rename)`。
  - **验收标准（DoD）**：使用 `TempDir` 编写单元测试，模拟写入中途抛出异常，验证原文件与 `.bak` 完好无损且未出现半截文件。

---

## 阶段二：跨语言桥接与 3D 渲染底座（M1-Part2）

- [x] **T05：定义 UniFFI 跨语言接口契约（`.udl`）与 DTO 映射**
  - **前置依赖**：T02
  - **目标路径**：`rust-core/crates/vplib-ffi/src/vplib.udl`、`rust-core/crates/vplib-ffi/src/dto.rs`
  - **实现要求**：定义核心跨语言结构体（`CategoryDto`、`ShelfDto`、`BookSpineDto`、`ReaderThemeDto`、`TextSelectionDto`、`DiscoveredDeviceDto`、`SyncPolicy`、`SyncConflictDto`）、主动调用接口与 `LibraryEventCallback` 异步回调接口（含 `on_text_selected` 划词菜单回调），生成 Kotlin 绑定代码。
  - **验收标准（DoD）**：Kotlin 侧成功导入生成的 `uniffi.vplib.*` 包并调用空实现接口返回测试对象。

- [x] **T06：实现 JNI `ANativeWindow` 生命周期安全管理器**
  - **前置依赖**：T02, T03
  - **目标路径**：`rust-core/crates/vplib-ffi/src/android_jni.rs`、`app/src/main/java/com/vplib/ui/library3d/LibrarySurfaceView.kt`
  - **实现要求**：封装 Compose `AndroidView` 托管 `SurfaceView`；在 `surfaceDestroyed` 时通过 `Mutex` + `Condvar` 同步阻塞等待渲染线程释放 `wgpu::Surface` 后再返回；转发单指拖拽、双指缩放、长按与点击坐标至 Rust。
  - **验收标准（DoD）**：真机/模拟器连续锁屏、切后台、旋转屏幕 15 次无 `VK_ERROR_SURFACE_LOST_KHR` 或死锁。

- [x] **T07：初始化 `wgpu` 设备上下文与主渲染循环（RenderLoop）**
  - **前置依赖**：T06
  - **目标路径**：`rust-core/crates/vplib-renderer/src/context.rs`、`rust-core/crates/vplib-renderer/src/loop_runner.rs`
  - **实现要求**：初始化 `wgpu::Instance`（优先 Vulkan 后端，自动降级 GLES 3.2）、`Device`、`Queue` 与带深度缓冲的 `SwapChain`；实现独立后台渲染线程与优雅退出通道，支持 3D 馆区模式与 L3 阅读模式的管线切换。
  - **验收标准（DoD）**：`LibrarySurfaceView` 成功渲染图书馆暖木底色清屏帧，Logcat 打印实际启用的 GPU 后端名称。

---

## 阶段三：3D 图书馆空间拓扑与相机交互（M2-Part1）

- [x] **T08：构建 L1 图书馆全局俯视空间拓扑与 AABB 碰撞体**
  - **前置依赖**：T05
  - **目标路径**：`rust-core/crates/vplib-scene/src/topology.rs`、`rust-core/crates/vplib-scene/src/aabb.rs`
  - **实现要求**：生成 L1 空间布局坐标：中央「常用书架」环形区、外围 21 分类书架群（按 A~E 五大色区排布）、底部「入口 & 服务台」、右侧「阅读区」；为每个书架组与地标构建三维 `AABB` 包围盒。
  - **验收标准（DoD）**：单元测试验证 21 个分类均分配到合法不重叠的书架组坐标，AABB 射线求交算法精确命中目标。

- [x] **T09：实现 L1 俯视相机控制器（缩放、惯性平移、视角重置）**
  - **前置依赖**：T08
  - **目标路径**：`rust-core/crates/vplib-scene/src/l1_camera.rs`
  - **实现要求**：实现固定倾角俯视投影矩阵计算；支持单指阻尼惯性平移、双指捏合缩放（限制最小/最大视距边界）及一键复位指北视角。
  - **验收标准（DoD）**：单元测试验证连续边界外拖拽与极端缩放操作时，相机视点始终被钳制在合法馆区范围内。

- [x] **T10：实现 L1 俯视图低多边形馆体与书架方阵渲染**
  - **前置依赖**：T07, T08, T09
  - **目标路径**：`rust-core/crates/vplib-renderer/src/l1_pass.rs`、`rust-core/crates/vplib-renderer/shaders/l1_overview.wgsl`
  - **实现要求**：编写 L1 俯视着色器，渲染木地板网格、五大分区色系书架顶面、中央「常用书架」圆形台、底部「服务台」及点击高亮描边效果。
  - **验收标准（DoD）**：在 Android 设备上清晰渲染出完整 L1 俯视图书馆全景，点击任意书架组或服务台有高亮视觉反馈。

- [x] **T11：实现 L1 ↔ L2 ↔ L3 统一空间转场状态机**
  - **前置依赖**：T09, T10
  - **目标路径**：`rust-core/crates/vplib-scene/src/transition.rs`
  - **实现要求**：实现统一场景状态机 `OverviewL1 -> FlyingToShelf -> ShelfViewL2 -> BookPulledOut -> OpeningBook -> ReadingL3`；支持点击书架组飞入 L2，以及选中书脊后旋转展开书页平滑进入 L3 阅读模式，退出时反向收起回 L2。
  - **验收标准（DoD）**：单元测试验证全链路状态流转合法性，插值时间 `t=1.0` 时相机位置与目标对齐误差 `< 0.001`。

---

## 阶段四：L2 书架、GPU Instancing 书脊与动态文字图集（M2-Part2）

- [x] **T12：构建 L2 木质书架网格与书脊几何体生成器**
  - **前置依赖**：T07
  - **目标路径**：`rust-core/crates/vplib-renderer/src/mesh.rs`
  - **实现要求**：程序化生成暖木色书架框架（5列×6层隔板与背板）及带微倒角边缘的单位书脊立方体 Mesh（含法线与 UV 坐标）。
  - **验收标准（DoD）**：单元测试验证生成网格的顶点法线归一化且无退化三角形。

- [x] **T13：实现书脊 GPU Instancing 批量渲染管线**
  - **前置依赖**：T11, T12
  - **目标路径**：`rust-core/crates/vplib-renderer/src/instancing.rs`、`rust-core/crates/vplib-renderer/shaders/book_spine.wgsl`
  - **实现要求**：定义每实例数据结构 `SpineInstanceRaw`（世界矩阵、宽/高/厚缩放、21分类颜色 RGBA、图集 UV 偏移、状态位掩码：在读红金丝带/已读微光/搜索高亮闪烁）；实现视锥剔除与单次 `draw_indexed` 批量绘制。
  - **验收标准（DoD）**：注入 5,000 册模拟书籍数据，渲染帧 DrawCall 数量 `< 15`，中端设备帧率稳定 `≥ 50fps`。

- [x] **T14：实现动态中文书脊纹理图集（Dynamic Spine Atlas）与 LRU 缓存**
  - **前置依赖**：T13
  - **目标路径**：`rust-core/crates/vplib-renderer/src/atlas.rs`
  - **实现要求**：集成 `fontdue` 加载系统/轻量中文字体，在 Rust 后台线程池按需光栅化当前可见 2~3 组书架的书名与作者；使用货架装箱算法写入 `2048×2048` 纹理图集，结合 LRU 队列淘汰不可见书架区块。
  - **验收标准（DoD）**：单元测试模拟连续切换 30 组不同中文书架，图集内存零泄漏且无文字错乱/越界。

- [x] **T15：实现 L2 书架左右滑动、O(1) 书脊拾取与抽书动画**
  - **前置依赖**：T13, T14
  - **目标路径**：`rust-core/crates/vplib-scene/src/l2_shelf.rs`
  - **实现要求**：支持 L2 视图下水平滑动切换同区相邻书架；实现基于书脊累积宽度的 O(1) 二分查找拾取；命中书脊后执行 250ms 抽出 40% 书身 + 微仰角动画，并回调 `on_book_selected(book_id)`。
  - **验收标准（DoD）**：单元测试验证混排不同厚度书脊（18mm~55mm）时的点击拾取准确率 100%。

---

## 阶段五：本地书库管理、21 大分类与服务台检索（M3）

- [x] **T16：构建 Room 数据库 Schema、Dao 与无损迁移基座**
  - **前置依赖**：T01, T04
  - **目标路径**：`app/src/main/java/com/vplib/data/db/{AppDatabase.kt,Entities.kt,Daos.kt,Migrations.kt}`
  - **实现要求**：建表 `books`（含 `progress`, `chapter_index`, `char_offset`）、`bookmarks`、`notes`（含 `chapter_index`, `start_char_offset`, `end_char_offset`, `style_type`）、`devices`、`sync_log`；严格禁用 `fallbackToDestructiveMigration()`；所有删除操作强制走 `is_deleted = 1` 软删除与 `tombstone` 日志。
  - **验收标准（DoD）**：使用内存数据库编写单元测试，验证增删改操作均同步生成正确的 `MessagePack` 增量日志。

- [x] **T17：实现 21 大图书分类自动归类规则引擎**
  - **前置依赖**：T16
  - **目标路径**：`app/src/main/java/com/vplib/data/parser/CategoryClassifier.kt`、`app/src/main/assets/category_rules.json`
  - **实现要求**：内置全部 21 个标准分类及 A~E 分区色值映射；编写基于书名/作者/出版社/简介关键词权重与中图法前缀的自动分类器，未知书籍默认归入「文学与小说」或「生活与休闲」并支持手动调整。
  - **验收标准（DoD）**：单元测试提供 21 组典型书目样例，21 个分类命中准确率 100%。

- [x] **T18：实现电子书批量导入（SAF）、元数据解析与 BLAKE3 去重**
  - **前置依赖**：T16, T17
  - **目标路径**：`app/src/main/java/com/vplib/data/parser/{BookImporter.kt,EpubMetaParser.kt,PdfMetaParser.kt,TxtMetaParser.kt}`
  - **实现要求**：支持 Android SAF 选单文件/多文件/文件夹递归扫描；流式计算 `BLAKE3` 哈希去重；提取书名、作者、封面缩略图（原子写入本地封面目录）、页数，并映射书脊视觉厚度（18~55mm）与空余书架槽位。
  - **验收标准（DoD）**：后台协程导入 50 本混合格式电子书无主线程卡顿，重复导入同一文件自动跳过。

- [x] **T19：开发「服务台」全局检索与「图书分类索引」Compose UI**
  - **前置依赖**：T05, T11, T18
  - **目标路径**：`app/src/main/java/com/vplib/ui/library3d/{LibraryScreen.kt,ServiceDeskDialog.kt,CategoryIndexSheet.kt}`
  - **实现要求**：响应 Rust `on_landmark_clicked` 回调：点击「服务台」弹出搜索浮层（支持按书名/作者/ISBN/笔记检索），点击搜索结果触发 `navigate_to_shelf` 飞入定位；实现右下角「图书分类索引」卡片与 21 类藏书统计抽屉；同步维护中央「常用书架」列表。
  - **验收标准（DoD）**：Compose UI 测试验证搜索框输入防抖、分类筛选及与 Rust 导航回调的完整交互。

- [x] **T20：开发 3D 抽书后的「书籍详情与分类调整」底部浮层**
  - **前置依赖**：T15, T18, T19
  - **目标路径**：`app/src/main/java/com/vplib/ui/library3d/BookDetailBottomSheet.kt`
  - **实现要求**：响应 Rust `on_book_selected(book_id)` 回调弹出详情卡片，展示封面、书名、作者、当前阅读进度、所在 21 分类标签；提供「开始阅读」按钮（触发 `open_book_in_reader` 进入 L3）、开关「置顶到常用书架」及「更改分类」。
  - **验收标准（DoD）**：更改书籍分类后，3D 书架对应旧槽位清空、新分类书架立即出现对应色系书脊。

---

## 阶段六：微信读书/多看级 Rust + wgpu 自研阅读内核（M4 · `vplib-reader`）

- [x] **T21：实现 EPUB 容器解包与语义清洗管线（Semantic Sanitizer）**
  - **前置依赖**：T02, T05
  - **目标路径**：`rust-core/crates/vplib-reader/src/{epub_loader.rs,sanitizer.rs,txt_loader.rs}`
  - **实现要求**：
    1. 使用 `zip` + `roxmltree` 解析 EPUB `container.xml`、`content.opf` 与 `toc.ncx` 目录树；同时支持 TXT 自动编码识别（UTF-8/GBK）与正则章节切分。
    2. 使用 `html5ever` + `lightningcss` 将章节 XHTML 清洗为轻量语义块树 `Vec<SemanticBlock>`（仅保留标题、正文段落、引用、代码块、插图、分割线及粗体/斜体/首行缩进白名单样式），剥离原书硬编码背景与文字颜色以便主题接管。
  - **验收标准（DoD）**：单元测试解析含复杂内联样式的 EPUB3 样书，输出干净的语义块树且全局字符偏移量（`char_offset`）连续单调递增。

- [x] **T22：实现中文专业排版引擎（避头尾法则）与异步双队列分页器**
  - **前置依赖**：T21
  - **目标路径**：`rust-core/crates/vplib-reader/src/{layout.rs,cjk_rules.rs,paginator.rs}`
  - **实现要求**：
    1. 集成 `cosmic-text` 优先加载系统字体（`/system/fonts/`），实现中英文混排自动 1/4 空格呼吸感、行首/行尾中文避头尾法则及连续全角标点挤压对齐。
    2. 实现后台双队列分页器：打开书籍时高优队列优先计算当前章及前后各 1 章（`< 30ms`），低优线程池静默计算全书页数；字号/行距变更时锚定当前段落 `char_offset` 重新定位，确保阅读位置零漂移。
  - **验收标准（DoD）**：加载 10MB 长篇小说首屏分页耗时 `< 50ms`；单元测试验证行首绝不出现禁则标点，连续切换字号后当前页首字偏移量一致。

- [x] **T23：实现 `glyphon` 文本渲染管线与 `page_curl.wgsl` 物理级 3D 仿真翻页**
  - **前置依赖**：T07, T11, T22
  - **目标路径**：`rust-core/crates/vplib-reader/src/{render_pass.rs,pdf_bridge.rs}`、`rust-core/crates/vplib-reader/shaders/page_curl.wgsl`
  - **实现要求**：
    1. 集成 `glyphon` 渲染纸张纹理背景（羊皮纸/护眼绿/纯黑夜间）、荧光笔高亮矩形、划线波浪线、插图及页眉页脚状态栏；同时支持通过 JNI 接收 Android 原生 `PdfRenderer` 光栅化单页纹理。
    2. 编写 `page_curl.wgsl` 离屏双纹理（`TexCurrent` / `TexNext`）圆柱体卷曲映射与动态投影着色器，支持仿真 3D 卷曲翻页、平滑覆盖与上下滚动三种模式。
  - **验收标准（DoD）**：真机拖动仿真翻页帧率稳定 `≥ 60fps`，支持羊皮纸与纯黑夜间主题无缝切换。

- [x] **T24：实现长按划词状态机、水滴光标与跨字号笔记持久化**
  - **前置依赖**：T22, T23
  - **目标路径**：`rust-core/crates/vplib-reader/src/selection.rs`、`app/src/main/java/com/vplib/ui/reader/ReaderOverlayUi.kt`
  - **实现要求**：
    1. 在 Rust 侧构建每页行级 `GlyphHitBox` 空间索引，实现触控状态机：`Idle -> LongPressWordSelected -> DraggingHandle -> MenuActive`，渲染选中高亮底色与左右水滴拖动手柄。
    2. 选中后通过 UniFFI `on_text_selected` 回调 Kotlin Compose 弹出悬浮工具条（复制 / 荧光划线 / 波浪线 / 写想法 / 查词），并将 `(chapter_index, start_char_offset, end_char_offset)` 存入 Room `notes` 表。
  - **验收标准（DoD）**：划线并添加批注后，调整字号重新分页，原划线与波浪线仍 100% 精准覆盖在对应文字下方。

- [x] **T25：打通退出 L3 阅读 -> Room 增量日志 -> 3D 书脊丝带实时刷新闭环**
  - **前置依赖**：T16, T20, T24
  - **目标路径**：`app/src/main/java/com/vplib/ui/library3d/LibraryViewModel.kt`
  - **实现要求**：退出 L3 阅读模式时（收起书页动画返回 L2 书架），事务写入最新 `progress`、`chapter_index`、`char_offset`、`status`（`READING`/`FINISHED`）及 `sync_log`；调用 `apply_incremental_sync` 刷新目标书脊红/金书签丝带，并将该书置顶至中央「常用书架」。
  - **验收标准（DoD）**：端到端验证“L2 抽书 -> 同 Surface 展开进入 L3 翻页划线 -> 收起返回 L2 书架丝带立即出现且常用书架更新”。

---

## 阶段七：多设备服务发现与局域网同步（M5）

- [x] **T26：实现 mDNS/DNS-SD 局域网服务注册与自动发现**
  - **前置依赖**：T02, T05
  - **目标路径**：`rust-core/crates/vplib-sync/src/discovery.rs`、`app/src/main/java/com/vplib/sync/MulticastLockManager.kt`
  - **实现要求**：在 Rust 侧使用 `mdns-sd` 注册并监听 `_vplib._tcp.local.` 服务（TXT 携带 `deviceId`、`deviceName`、`deviceType`、`port`、`certFp`）；Android 宿主侧在进入同步页或开启后台发现时安全申请/释放 `WifiManager.MulticastLock`。
  - **验收标准（DoD）**：同一局域网内两台设备启动后 3 秒内互相发现并返回在线设备列表。

- [x] **T27：实现 UDP 广播兜底发现与扫码/手动 IP 直连解析**
  - **前置依赖**：T26
  - **目标路径**：`rust-core/crates/vplib-sync/src/udp_fallback.rs`
  - **实现要求**：在端口 `47890` 实现轻量 UDP 局域网广播心跳探测（应对部分路由器屏蔽 mDNS 组播的情况），并支持解析包含 `IP:Port + certFp + pairCode` 的二维码配对字符串。
  - **验收标准（DoD）**：模拟禁用了 mDNS 的局域网环境，通过 UDP 广播或二维码载荷在 2 秒内成功建立对端节点信息。

- [x] **T28：实现自签名证书生成、6 位配对码鉴权与 TLS 证书固定（Pinning）**
  - **前置依赖**：T04, T26
  - **目标路径**：`rust-core/crates/vplib-sync/src/security.rs`
  - **实现要求**：首次启动使用 `rcgen` 生成 ECDSA P-256 自签名证书，通过 `atomic_fs` 安全持久化至应用私有密钥目录；实现首次配对 6 位动态验证码握手协议，配对成功后将对端 `cert_fp` 写入 `devices` 表（`trusted = 1`），拒绝所有未信任连接。
  - **验收标准（DoD）**：单元测试验证伪造证书或错误配对码的连接请求被 TLS 握手层直接拒绝。

- [x] **T29：实现 QUIC 多路复用连接与 MessagePack 增量日志传输（Stream 0）**
  - **前置依赖**：T28
  - **目标路径**：`rust-core/crates/vplib-sync/src/quic_control.rs`
  - **实现要求**：基于 `quinn` 建立 QUIC 服务端与客户端；在最高优先级的 **Stream 0** 上实现双向控制协议：握手交换设备版本向量（Version Vector）-> 拉取增量 `sync_log` -> 传输 `MessagePack` 编码的元数据、阅读进度（`char_offset`）与划线笔记变更。
  - **验收标准（DoD）**：集成测试验证双节点连接后 1 秒内完成 500 条增量日志的序列化双向同步。

- [x] **T30：实现电子书文件 2MB 分块传输、BLAKE3 校验与断点续传（Stream 1..N）**
  - **前置依赖**：T04, T29
  - **目标路径**：`rust-core/crates/vplib-sync/src/file_transfer.rs`
  - **实现要求**：在低优先级并发数据流 **Stream 1..N** 上按 2MB 切片传输电子书原文件；每块携带块序号与 `BLAKE3` 校验和，接收端写入 `.part.tmp` 临时文件并记录已确认偏移量，断网重连后从断点续传，全量校验通过后原子重命名入库。
  - **验收标准（DoD）**：模拟传输 60MB PDF 在 50% 处强制断开网络，恢复后从 50% 继续传输且最终文件哈希完全一致。

- [x] **T31：实现增量冲突合并引擎（零丢失策略）**
  - **前置依赖**：T16, T29, T30
  - **目标路径**：`rust-core/crates/vplib-sync/src/merge_engine.rs`
  - **实现要求**：实现确定性冲突合并：`notes` 与 `bookmarks` 按 UUID 取并集（尊重 `tombstone` 删除标记）；阅读进度按配置取 `max(progress)` / 最新 `last_read_time` 或生成 `SyncConflictDto` 交由用户裁决；同书名不同 `content_hash` 自动重命名保留双副本。
  - **验收标准（DoD）**：单元测试覆盖“双端离线修改同一本书进度 + 新增不同划线 + 删除旧书签”复合冲突场景，零数据丢失。

- [x] **T32：开发「附近设备与多端同步」Compose UI 面板及 3D 局部刷新**
  - **前置依赖**：T27, T31
  - **目标路径**：`app/src/main/java/com/vplib/ui/sync/{SyncPanelSheet.kt,PairingDialog.kt,ConflictResolveDialog.kt}`
  - **实现要求**：开发顶部设备角标与同步抽屉，展示附近在线设备、配对码输入/扫码、同步策略切换（全量同步 / 仅元数据与进度 / 手动选书）、实时传输进度条及冲突裁决弹窗；同步完成后调用 `apply_incremental_sync` 局部刷新受影响的 3D 书架。
  - **验收标准（DoD）**：两台设备实测同步一本新书、阅读进度与划线笔记，接收端无需重启即可在 3D 书架看到新增书脊且打开阅读器看到同步划线。

---

## 阶段八：画质分级、节能与发布压测（M6）

- [x] **T33：实现三档画质自适应与静止按需降频节能策略**
  - **前置依赖**：T13, T14, T23
  - **目标路径**：`rust-core/crates/vplib-renderer/src/quality.rs`
  - **实现要求**：实现「极致档（1.0x 分辨率 / 4x MSAA）」、「均衡档（1.0x / 2x MSAA）」、「省电兼容档（0.75x / 关闭 MSAA / 1024 图集）」动态切换；当相机静止或阅读页无翻页拖拽动画时，渲染循环自动降频至 10fps 以降低待机发热与耗电。
  - **验收标准（DoD）**：切换画质档位实时生效无黑屏，静止阅读状态下 GPU 占用率显著下降。

- [x] **T34：编写 5,000 册大书库与百万字长篇阅读性能压测脚本**
  - **前置依赖**：T32, T33
  - **目标路径**：`scripts/release-check.sh`、`rust-core/crates/vplib-scene/benches/library_bench.rs`
  - **实现要求**：编写压测用例注入 5,000 册模拟书籍数据与 10MB 级长篇小说，验证冷启动进入 L1 场景耗时 `≤ 2.5s`、开书首屏分页 `≤ 150ms`、Release `.so` 体积 `≤ 1000MB` 及全套 Room Migration 无损测试通过。
  - **验收标准（DoD）**：运行 `scripts/release-check.sh` 全部检查项输出 `[PASS]`，生成签名可安装的 Release APK。



---

## 阶段九：Windows 桌面端应用（`vplib-desktop` · 3:2 双页比例与全屏扩展）

> **本阶段必读基准文档**：执行 T35–T44 前，Agent 必须先完整阅读 **`docs/WINDOWS_DESKTOP_SPEC.md`** 与 **`docs/PRD_V1.1.md`**，严格遵守 `AGENTS.md` 数据安全规范（严禁引入 Electron / WebView；严格执行原子写入与无损 SQLite 迁移）。

- [x] **T35：初始化 `vplib-desktop` Crate、`1360 × 910` 默认窗口与 `F11` 全屏状态机**
  - **前置依赖**：T02, T04
  - **基准文档**：`docs/WINDOWS_DESKTOP_SPEC.md`（第 2、3 节）
  - **目标路径**：`rust-core/Cargo.toml`、`rust-core/crates/vplib-desktop/{Cargo.toml,src/main.rs,src/window_state.rs}`
  - **实现要求**：
    1. 在 Workspace 中新增二进制 crate `vplib-desktop`，集成 `winit`、`egui`、`egui-wgpu`、`egui-winit`、`rusqlite`、`rfd`、`fontdb` 与 `windows`（WinRT）。
    2. 创建主窗口，默认逻辑尺寸严格设为 **`1360 × 910`（3:2 比例，对齐 Surface Duo 展开比例）**，最小尺寸限制 `960 × 640`，启动自动居中。
    3. 实现 `F11` 与右上角全屏按钮切换无边框沉浸全屏（`Fullscreen::Borderless`），退出前通过 `atomic_fs` 将窗口位置、尺寸及全屏状态原子写入 `%APPDATA%\ConiLibrary\window_state.json`。
  - **验收标准（DoD）**：在 `rust-core/` 下执行 `cargo check -p vplib-desktop` 零错误通过，启动窗口默认逻辑尺寸与比例校验通过。

- [x] **T36：初始化 Windows `wgpu`（DX12/Vulkan）上下文与 `egui` 悬浮交互层**
  - **前置依赖**：T07, T35
  - **基准文档**：`docs/WINDOWS_DESKTOP_SPEC.md`（第 2、7 节）
  - **目标路径**：`rust-core/crates/vplib-desktop/src/{gpu_host.rs,ui_overlay.rs}`
  - **实现要求**：
    1. 基于 `winit` 窗口句柄初始化共享 `wgpu` 上下文（优先请求 `Backends::DX12`，自动降级 `VULKAN` / `GL`），处理高 DPI `ScaleFactorChanged` 与 `Resized` 交换链重建。
    2. 挂载 `egui-wgpu` 作为顶层透明 RenderPass，实现全局快捷键路由（`F11` 全屏、`Ctrl+F` 搜索、`Esc` 逐级返回）与顶部窗口控制栏（全屏切换、附近设备状态角标、导入按钮）。
  - **验收标准（DoD）**：窗口内成功渲染 3D 图书馆暖木底色与清晰无锯齿的高 DPI 悬浮工具条，连续拖拽缩放窗口 20 次无 SwapChain 崩溃。

- [x] **T37：适配桌面端鼠标滚轮缩放、键鼠平移与键盘快捷键导航**
  - **前置依赖**：T09, T15, T36
  - **基准文档**：`docs/WINDOWS_DESKTOP_SPEC.md`（第 5 节）
  - **目标路径**：`rust-core/crates/vplib-desktop/src/input_mapper.rs`
  - **实现要求**：
    1. 将桌面键鼠与触控板事件映射至 `vplib-scene` 状态机：L1 俯视图下支持鼠标滚轮以指针为中心平滑缩放、左键拖拽/方向键平移；L2 书架下支持 `A`/`D` 或左右方向键切换相邻书架、鼠标悬停书脊微高亮、左键点击触发抽书动画。
    2. 实现 `Esc` 键分级返回逻辑：`关闭悬浮弹窗 -> 退出 L3 阅读回 L2 -> 退出 L2 回 L1 -> 退出全屏`。
  - **验收标准（DoD）**：单元测试覆盖全部快捷键与 `Esc` 分级返回状态流转路径，验证行为与规范表 100% 一致。

- [x] **T38：构建桌面端 `rusqlite` 数据库与跨端一致无损迁移基座**
  - **前置依赖**：T04, T16, T35
  - **基准文档**：`docs/WINDOWS_DESKTOP_SPEC.md`（第 6 节）、`AGENTS.md`（第 1 节）
  - **目标路径**：`rust-core/crates/vplib-desktop/src/db/{mod.rs,schema.rs,migrations.rs,sync_dao.rs}`
  - **实现要求**：
    1. 在 `%LOCALAPPDATA%\ConiLibrary\library.db` 初始化 SQLite 数据库（启用 WAL 模式），建表语句（`books`、`bookmarks`、`notes`、`devices`、`sync_log`）的列名、类型、Unix 毫秒时间戳及 `MessagePack` 载荷格式必须与 Android Room 100% 同构。
    2. 严格禁止 `DROP TABLE` 或直接覆盖；实现基于 `PRAGMA user_version` 的增量无损迁移脚本，所有删除操作强制走 `is_deleted = 1` 软删除与 `tombstone` 日志。
  - **验收标准（DoD）**：使用 `TempDir` 编写数据库迁移与 `sync_log` 序列化兼容性测试，验证生成的 `MessagePack` 载荷可被 `vplib-sync` 无损反序列化。

- [x] **T39：实现桌面文件选择对话框（`rfd`）、拖拽导书与 21 大分类归类**
  - **前置依赖**：T17, T18, T38
  - **基准文档**：`docs/WINDOWS_DESKTOP_SPEC.md`（第 2、5 节）、`docs/PRD_V1.1.md`（第 3.2、4.2 节）
  - **目标路径**：`rust-core/crates/vplib-desktop/src/importer/{mod.rs,classifier.rs}`
  - **实现要求**：
    1. 复用 `app/src/main/assets/category_rules.json` 规则词典（嵌入或共享资产），在 Rust 侧实现 21 大图书分类自动映射引擎及 BLAKE3 哈希去重。
    2. 支持通过 `rfd` 唤起 Windows 原生文件/文件夹选择对话框，以及监听 `winit` 的 `WindowEvent::DroppedFile` 实现从资源管理器直接拖入单本、多本或整个文件夹批量上架。
  - **验收标准（DoD）**：单元测试覆盖全部 21 个分类关键词命中率 100%；后台线程批量导入 50 本电子书不阻塞主渲染循环。

- [x] **T40：开发桌面端「服务台检索」、「21 分类索引侧栏」与「书籍详情浮层」**
  - **前置依赖**：T37, T39
  - **基准文档**：`docs/WINDOWS_DESKTOP_SPEC.md`（第 2、5 节）、`docs/PRD_V1.1.md`（第 4.4 节）
  - **目标路径**：`rust-core/crates/vplib-desktop/src/ui/{service_desk.rs,category_panel.rs,book_detail.rs}`
  - **实现要求**：
    1. 使用 `egui` 实现桌面版「服务台」全局搜索浮层（支持点击 L1 服务台地标或按 `Ctrl+F` 唤起，按书名/作者/ISBN/笔记实时过滤，点击结果触发镜头飞入定位并高亮书脊）。
    2. 实现右下角「图书分类索引」图例与可折叠 21 分类统计侧栏、中央「常用书架」快捷列表，以及 L2 抽书后的「书籍详情与修改分类」浮层。
  - **验收标准（DoD）**：完成从“点击服务台 / `Ctrl+F` 搜索 -> 镜头飞入 L2 书架 -> 抽书弹出详情 -> 点击开始阅读进入 L3”的全链路交互验证。

- [x] **T41：实现宽屏双页对开阅读排版（Dual-Page Spread）与中缝书脊渲染**
  - **前置依赖**：T22, T23, T36
  - **基准文档**：`docs/WINDOWS_DESKTOP_SPEC.md`（第 4 节）
  - **目标路径**：`rust-core/crates/vplib-reader/src/dual_page.rs`、`rust-core/crates/vplib-reader/shaders/page_curl.wgsl`
  - **实现要求**：
    1. 在 `vplib-reader` 中新增视口宽高比自适应逻辑：当 `aspect_ratio >= 1.25`（包括默认 `1360 × 910` 窗口及全屏模式）时自动切换为**左右双页对开排版**（左页显示偶数页 `2N`，右页显示奇数页 `2N+1`）；窗口拉窄至竖屏比例时平滑回退为单页模式。
    2. 在屏幕中缝（`x = 0.5`）渲染柔和的纸质书脊装订线渐变阴影，左右两页独立绘制页眉章节名与页脚页码；扩展 `page_curl.wgsl` 支持双页整页向左翻折的物理卷曲动画。
  - **验收标准（DoD）**：单元测试验证单页与双页模式切换时当前阅读段落的 `char_offset` 锚点精确保持在可见视口内；双页翻页动画帧率稳定 `≥ 60fps`。

- [x] **T42：集成 Windows 原生 `Windows.Data.Pdf` 纹理桥接与系统字体加载**
  - **前置依赖**：T23, T35
  - **基准文档**：`docs/WINDOWS_DESKTOP_SPEC.md`（第 2 节）
  - **目标路径**：`rust-core/crates/vplib-desktop/src/platform/{win_pdf.rs,win_fonts.rs}`
  - **实现要求**：
    1. 调用 Windows WinRT API `Windows::Data::Pdf::PdfDocument` 在后台线程硬件加速光栅化 PDF 单页（双页模式下并发渲染左右两页）为 RGBA8 缓冲区，上传至 `wgpu::Texture` 供 `vplib-reader` 统一渲染与仿真翻页。
    2. 集成 `fontdb` 自动扫描 `C:\Windows\Fonts\` 加载系统自带中文字体（微软雅黑、宋体、思源黑体等），无需在安装包内捆绑大体积字体文件。
  - **验收标准（DoD）**：在 Windows 上打开多页图文 PDF 与 EPUB 均能正常加载中文字体与高清页面纹理，无内存泄漏。

- [x] **T43：适配桌面端鼠标拖拽翻页、划词悬浮工具条与阅读状态闭环**
  - **前置依赖**：T24, T38, T41, T42
  - **基准文档**：`docs/WINDOWS_DESKTOP_SPEC.md`（第 5 节）
  - **目标路径**：`rust-core/crates/vplib-desktop/src/ui/reader_hud.rs`
  - **实现要求**：
    1. 支持在 L3 阅读视图下通过键盘方向键/`Space`/滚轮翻页，以及鼠标左键按住拖选文本（触发 `vplib-reader` 选区高亮并弹出 `egui` 悬浮工具条：复制 / 荧光划线 / 波浪线 / 写想法 / `Ctrl+B` 书签），按 `(chapter_index, start_char_offset, end_char_offset)` 持久化至 SQLite `notes` 表。
    2. 退出 L3 阅读返回 L2 书架时，写入 `sync_log` 并实时刷新目标书脊的红/金书签丝带与中央「常用书架」排序。
  - **验收标准（DoD）**：端到端验证桌面端划词批注后切换单/双页模式或调整字号，高亮与波浪线仍 100% 精准对齐原文字。

- [x] **T44：打通 Windows ↔ Android 局域网双向同步 UI 与桌面端发布打包脚本**
  - **前置依赖**：T31, T38, T40, T43
  - **基准文档**：`docs/WINDOWS_DESKTOP_SPEC.md`（第 6、7 节）
  - **目标路径**：`rust-core/crates/vplib-desktop/src/ui/sync_dialog.rs`、`scripts/build-windows.ps1`
  - **实现要求**：
    1. 在 `egui` 中开发桌面端「附近设备与多端同步」面板，展示局域网内发现的 Android 手机/平板与电脑节点，支持显示配对二维码/6位配对码、输入对端配对码、选择同步策略及冲突裁决弹窗；同步完成后局部刷新受影响的 3D 书架。
    2. 编写 `scripts/build-windows.ps1` 编译 `x86_64-pc-windows-msvc` Release 版本（开启 LTO 与符号剥离），验证输出 `ConiLibrary.exe` 体积 `≤ 15MB`。
  - **验收标准（DoD）**：Windows 桌面端与 Android 设备在同一局域网内完成配对，双向互传电子书、阅读进度与划线笔记零丢失，且双方 3D 书架实时更新。


- [x] **T45: build.cmd**
      请使用 build-cmd-gui skill，为当前项目创建根目录的 build.cmd 和 tools\build_gui.ps1。 构建目标：1 = 全部，2 = Windows，3 = Android；依赖 例如:   Rust、MSVC、JDK 17+、Android SDK, 其它依赖也采用这样处理。


- [x] **T46: Windows 打包支持用 NSIS 构建安装包**

---

## 阶段十一：真机测试暴露的未实现功能（待开发）

> 说明：以下任务来自 `TESTS_TASKS.md` 全量原子真机测试任务（TET 开头）与真机测试/代码核查。此前部分任务虽已勾选，但 Android 真机链路实际为桩实现或仅完成 UI 占位；必须逐项实现并通过对应真机用例后再勾选。所有开发必须遵守 `AGENTS.md` 数据安全规范，测试书库一律使用隔离目录/独立数据库，禁止读写用户真实书库或清空应用数据。

- [x] **T48：L1 地标导航真实动作（常用书架/阅读区/入口）**
  - **前置依赖**：T09, T10, T47
  - **目标路径**：`app/src/main/java/com/vplib/ui/library3d/{LibraryScreen.kt,LibraryViewModel.kt}`、`rust-core/crates/vplib-renderer/src/context.rs`
  - **实现要求**：点击中央「常用书架」环直接进入置顶/常用书架视图或高亮定位；点击右侧「阅读区」直达最近在读图书/阅读区；点击底部「入口」给出进入服务台/搜索引导并可继续导航。当前仅打开列表/提示浮层，未完成“直达”导航。
  - **验收标准（DoD）**：真机 `T60 l1_landmark_navigation_flow` 及对应导航断言通过，能观测到视角/选中书架或目标图书变化。

- [x] **T49：L1 分类书架组点击后镜头平滑飞入 L2**
  - **前置依赖**：T09, T47, T48
  - **目标路径**：`rust-core/crates/vplib-scene/src/transition.rs`、`rust-core/crates/vplib-renderer/src/`、`rust-core/crates/vplib-ffi/src/lib.rs`、`app/src/main/java/com/vplib/ui/library3d/`
  - **实现要求**：点击分类书架组命中 `HitTarget::Shelf(id)` 后，调用真实的 `VplibRuntime::navigate_to_shelf`（替换当前空桩），启动 Bezier 相机过渡并进入 L2 视角，同时通过 JNI/事件总线通知宿主当前模式；区分“进入书架”与“选中书籍”事件。
  - **验收标准（DoD）**：真机 `T61 shelf_group_tap_flies_into_l2_flow` 通过：连续截图非黑屏、画面发生明显镜头变化且日志出现进入 L2 标记。

- [x] **T50：修复 `Shelf` 命中回调误当 `book_id` 的契约缺陷**
  - **前置依赖**：T10, T49
  - **目标路径**：`rust-core/crates/vplib-ffi/src/android_jni.rs`、`app/src/main/java/com/vplib/ui/library3d/{LibrarySurfaceView.kt,LibraryViewModelHost.kt}`
  - **实现要求**：`HitTarget::Shelf(shelf_id)` 必须通过独立的 `onNativeShelfSelected(shelfId)`（或等价 UniFFI/JNI 回调）传递，禁止复用 `onNativeBookSelected(shelfId)` 导致 Kotlin 将其当成 `bookId`；补充回归日志与测试断言。
  - **验收标准（DoD）**：点击书架组日志明确记录 `selected Shelf(id)` 且不触发“按 bookId 查找书籍”；原有 T58/T59/T61 全部通过。

- [x] **T51：L2 正面书架 5×6 渲染、分类书脊配色与动态书脊信息**
  - **前置依赖**：T47, T49, T50
  - **目标路径**：`rust-core/crates/vplib-renderer/src/{context.rs,l2_pass.rs}`（新增）、`rust-core/crates/vplib-scene/src/l2_shelf.rs`、`rust-core/crates/vplib-renderer/src/atlas.rs`、`rust-core/crates/vplib-renderer/src/instancing.rs`
  - **实现要求**：在共享 wgpu Surface 上实现 L2 渲染通道：暖木色正面书架 5 列 × 6 层书格；按 21 分类色渲染书籍书脊；通过 `SpineAtlas`/动态纹理图集绘制标题、作者、阅读进度、红/金书签丝带；支持相机拉近后的清晰书脊文字；LRU 缓存限制显存占用。
  - **验收标准（DoD）**：真机 `T62 l2_shelf_front_view_and_spine_details_flow` 通过：截图为非黑屏暖木书架画面，日志出现 L2/5×6/atlas 等渲染标记，UI 可读取书脊信息。

- [x] **T52：L2 手势交互：左右滑动/方向键切换相邻书架与点击书脊抽书详情**
  - **前置依赖**：T51
  - **目标路径**：`rust-core/crates/vplib-scene/src/l2_shelf.rs`、`rust-core/crates/vplib-renderer/src/context.rs`、`rust-core/crates/vplib-ffi/src/android_jni.rs`、`app/src/main/java/com/vplib/ui/library3d/`
  - **实现要求**：L2 中水平滑动（或 `A/D`/方向键）平滑切换到同区相邻书架并刷新书脊；点击书脊触发抽书动画（`SPINE_PULL_OUT_FRACTION`/`SPINE_PULL_TILT_DEGREES`），动画完成后发出 `on_book_selected(book_id)` 打开书籍详情底部面板；补齐 `render_pass`/L2 点击拾取。
  - **验收标准（DoD）**：真机 `T63 l2_neighbor_shelf_swipe_and_spine_tap_flow` 与 `T53/T20 book_detail_sheet_after_scene_selection` 通过：切换后截图变化、抽书后详情面板出现且含「开始阅读」/置顶/改分类操作。

- [x] **T53：L3 同 Surface 阅读器渲染（EPUB/TXT/PDF）**
  - **前置依赖**：T47, T51, T52
  - **目标路径**：`rust-core/crates/vplib-renderer/src/context.rs`、`rust-core/crates/vplib-reader/src/{paginator.rs,render_pass.rs,epub_loader.rs,txt_loader.rs,pdf_bridge.rs,dual_page.rs}`、`rust-core/crates/vplib-ffi/src/lib.rs`
  - **实现要求**：`open_book_in_reader` 替换空桩；进入阅读后同一 Surface 无黑屏切换到 `ReaderL3` 渲染通道：EPUB/TXT 经语义清洗与中文避头尾分页后渲染羊皮纸页面，PDF 经光栅化/纹理桥接渲染；支持单页/宽屏双页对开、页眉章节与页脚页码；提供阅读进度/章节状态并同步到 Compose HUD；`page_curl.wgsl` 卷曲翻页与翻页手势生效。
  - **验收标准（DoD）**：真机 `T64 l3_reader_open_and_page_turn_flow` 通过：阅读区非黑屏（暖纸色比例达标）、左右滑动/点击翻页前后截图明显变化、进度/章节信息更新，无崩溃或 Surface 丢失。

- [x] **T54：L3 阅读器长按/拖拽划词、选区高亮与悬浮批注工具条**
  - **前置依赖**：T53
  - **目标路径**：`rust-core/crates/vplib-reader/src/selection.rs`、`rust-core/crates/vplib-renderer/src/context.rs`、`rust-core/crates/vplib-ffi/src/lib.rs`、`app/src/main/java/com/vplib/ui/reader/ReaderOverlayUi.kt`
  - **实现要求**：阅读器内长按/拖拽命中正文产生字符偏移选区（`(chapter_index, start_char_offset, end_char_offset)`），绘制选区高亮并通过事件总线发出 `TextSelected`，弹出包含复制/荧光划线/波浪线/写想法等操作的悬浮工具条；当前 Android 路径从未发出该事件且 HUD 为空壳。
  - **验收标准（DoD）**：真机 `T54 reader_long_press_selection_toolbar_flow` 通过：长按后选区出现、工具条文案可被 UIAutomator 读取并可点击操作。

- [x] **T55：退出阅读器持久化进度并刷新 3D 书脊丝带与常用书架**
  - **前置依赖**：T47, T53, T54
  - **目标路径**：`app/src/main/java/com/vplib/data/db/`、`app/src/main/java/com/vplib/ui/library3d/{LibraryViewModel.kt,LibraryScreen.kt}`、`rust-core/crates/vplib-renderer/src/`、`rust-core/crates/vplib-scene/src/`
  - **实现要求**：阅读状态/进度变更通过无损增量迁移字段持久化并写入同步日志（遵守 AGENTS.md 软删除与原子写入）；退出 L3 回到 L2/L1 时刷新书脊红/金书签丝带、阅读进度与中央常用书架排序，并发出刷新事件。
  - **验收标准（DoD）**：真机 `T55 reader_exit_updates_ribbon_and_pinned_shelf` 通过：退出后主界面与书脊状态文本/高亮可见更新，重启应用后进度保留。

- [x] **T56：右下角「附近设备」角标与在线设备计数**
  - **前置依赖**：T29, T30, T31
  - **目标路径**：`app/src/main/java/com/vplib/ui/library3d/{LibraryScreen.kt,LibraryViewModel.kt}`、`app/src/main/java/com/vplib/ui/sync/`
  - **实现要求**：在 L1 场景角落提供「附近设备」角标，显示局域网在线设备数量/发现状态，点击进入附近设备列表或同步面板；当前仅有左下「设备同步」入口，缺少独立附近设备角标与自动发现状态绑定。
  - **验收标准（DoD）**：真机 `T69 nearby_devices_badge_flow` 通过：UIAutomator 可读取「附近设备」角标及其计数，点击可进入设备列表/同步面板。

- [x] **T57：服务台搜索结果点击关闭浮层并触发镜头飞向目标书架**
  - **前置依赖**：T19, T47, T49
  - **目标路径**：`app/src/main/java/com/vplib/ui/library3d/ServiceDeskDialog.kt`、`app/src/main/java/com/vplib/ui/library3d/LibraryScreen.kt`、`rust-core/crates/vplib-ffi/src/lib.rs`
  - **实现要求**：在隔离测试书库下服务台搜索命中图书后展示可点击结果（书名/作者/位置）；点击结果关闭搜索浮层，调用 `navigate_to_shelf` 飞向目标书架并高亮书脊，随后可抽书查看详情；当前无书可搜且无结果导航。
  - **验收标准（DoD）**：真机服务台搜索命中与结果飞行用例（`T66` 相关流程）通过：搜索命中、点击后浮层关闭、截图镜头变化并出现目标书架高亮。

- [x] **T58：分类索引点击分类行在 3D 场景中高亮对应分类区域**
  - **前置依赖**：T19, T47, T49
  - **目标路径**：`app/src/main/java/com/vplib/ui/library3d/{CategoryIndexSheet.kt,LibraryScreen.kt,LibraryViewModel.kt}`、`rust-core/crates/vplib-renderer/src/context.rs`
  - **实现要求**：分类索引抽屉中点击/选择某分类行时，除了筛选列表外，还需向 Rust/场景发送高亮命令，高亮 3D 场景中该分类对应的书架/色区；清除筛选或关闭抽屉时恢复；当前仅筛选列表并提示空态。
  - **验收标准（DoD）**：真机 `T68 category_index_region_highlight_flow` 通过：选择分类行后截图出现可测高亮变化且日志包含区域高亮标记。

- [x] **T60：设备同步本机 6 位配对码、自动发现与 QUIC 配对/同步真实接线**
  - **前置依赖**：T26–T32, T59
  - **目标路径**：`app/src/main/java/com/vplib/ui/sync/{SyncPanelSheet.kt,PairingDialog.kt}`、`rust-core/crates/vplib-sync/`、`rust-core/crates/vplib-ffi/src/lib.rs`
  - **实现要求**：同步面板展示本机动态 6 位配对码/二维码，接入 mDNS 自动发现与 QUIC/TLS 配对、设备信任与增量同步；替换当前仅 UI 占位与自动化假数据；同步完成后局部刷新受影响 3D 书架。
  - **验收标准（DoD）**：真机 `T70 sync_pairing_local_code_flow` 与 T32 通过：可读取「本机配对码」及 6 位数字，发现/配对/同步链路日志正常且无崩溃。

- [x] **T61：Android 3D/L3 渲染帧率诊断与 ≥45~60fps 验收**
  - **前置依赖**：T07, T09, T21, T22
  - **目标路径**：`rust-core/crates/vplib-renderer/src/{context.rs,loop_runner.rs}`、`rust-core/crates/vplib-ffi/src/android_jni.rs`、`app/src/main/java/com/vplib/ui/library3d/`、`tests/device/Run-RealDeviceTests.ps1`
  - **实现要求**：为共享 wgpu 渲染线程增加可采样的帧率/帧时间遥测（例如每秒日志 `render fps`/`frame_time_ms` 或调试查询接口），覆盖 L1 交互、L2 滑动与 L3 翻页/卷曲；真机用例 `TET13/TET14/TET15` 通过读取 SurfaceView/渲染线程真实 present 时间戳或等价遥测计算并断言帧率达标，禁止用 Compose `gfxinfo` 帧数代替 3D 渲染帧。
  - **验收标准（DoD）**：真机 `TET13 l1_frame_rate`、`TET14 l2_frame_rate`、`TET15 l3_frame_rate` 均通过：实测帧率 ≥45fps（目标 60fps），日志/证据包含采样帧数与时长，无持续掉帧/ANR。

- [x] **T62：阅读页中央 30% 点击菜单（字号调节、字体选择、从其他目录导入字体）**
  - **前置依赖**：T53
  - **目标路径**：`app/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt`、`app/src/main/java/com/vplib/data/parser/ReaderFontStore.kt`
  - **实现要求**：阅读页中央 30% 区域命中后弹出阅读设置菜单（羊皮纸底部面板）；支持字号加减（13sp–28sp）并立即作用于正文；支持系统默认/宋体/黑体/楷体及导入字体切换；通过 SAF `OpenDocument` 从任意目录选择 `.ttf/.otf/.ttc`，校验字体魔数与大小上限后原子写入应用私有 `files/fonts/`（临时文件+fsync+rename），并持久化字号与字体选择；点击「完成」或遮罩可关闭菜单，翻页/滑动不受影响。
  - **验收标准（DoD）**：真机 `TET207 reader_center_tap_settings_menu_flow` 通过：中央点击打开菜单、A+/A- 改变字号、选择宋体生效、从 DocumentsUI 导入字体成功并自动选中、关闭/遮罩/再次打开均正常且无崩溃。

---

## 阶段十二：技术书排版内核补强（`vplib-reader`）

- [x] **T63：列表标记与悬挂缩进**
  - **前置依赖**：T21, T22
  - **目标路径**：`rust-core/crates/vplib-reader/src/{layout.rs,render_pass.rs}`
  - **实现要求**：
    1. 为 `ListItem` 在首行缩进处绘制标记：无序列表用 `•`，有序列表用 `{index}.`，标记宽度计入首行偏移。
    2. 后续折行与首行正文起始 X 对齐（悬挂缩进），折行不回到标记下方。
    3. 标记纳入渲染计划（装饰层或文本行），不破坏 `char_offset` 与选区坐标映射。
  - **验收标准（DoD）**：单元测试验证无序/有序列表首行有标记，折行后正文左缘对齐首行正文 X；`cd rust-core && cargo check --workspace && cargo test --workspace` 通过。

- [x] **T64：图片等比缩放与整页适配**
  - **前置依赖**：T21, T23
  - **目标路径**：`rust-core/crates/vplib-reader/src/{layout.rs,render_pass.rs}`
  - **实现要求**：
    1. 图片占位矩形按原图宽高比等比缩放到版心宽度以内，不再固定为版心宽度 × `image_height`。
    2. 图片高度超过当前页剩余空间时整体移到下一页，不切断。
    3. 由渲染层上传纹理时回传真实像素尺寸，或在排版阶段读取图片头尺寸。
  - **验收标准（DoD）**：单元测试验证不同宽高比图片的矩形保持比例、不超出版心；图片不跨页切分；`cargo check/test --workspace` 通过。

- [x] **T65：无着色代码块轻量语法高亮**
  - **前置依赖**：T21, T22
  - **目标路径**：`rust-core/crates/vplib-reader/src/{sanitizer.rs,Cargo.toml}`
  - **实现要求**：
    1. 当 `CodeBlock` 没有来自 HTML 的颜色 span 且带有 `language-*` 属性时，按语言用轻量规则（关键字/字符串/注释/数字）生成带颜色的 span。
    2. 不引入 WebView 或浏览器内核。
    3. 生成的 span 拼接后必须与原文逐字符一致，`char_offset` 顺序不变。
  - **验收标准（DoD）**：单元测试用无 span 的 `language-go` 代码块验证产生多种颜色且字符与原文一致；已有 HTML 着色不被覆盖；`cargo check/test --workspace` 通过。

- [x] **T66：表格降级排版**
  - **前置依赖**：T21, T22
  - **目标路径**：`rust-core/crates/vplib-reader/src/{sanitizer.rs,layout.rs,render_pass.rs}`
  - **实现要求**：
    1. `<table>` 内每个 `<tr>` 作为一行，单元格之间保持固定列间距，不把整张表文字连成一段。
    2. 每个 `<tr>` 底部绘制一条 1px 浅色分隔线，表头可加粗。
    3. 不做复杂 HTML 网格引擎。
  - **验收标准（DoD）**：单元测试验证 2×2 表格生成按行的布局，每行有分隔线，单元格文字不相连；`cargo check/test --workspace` 通过。

- [x] **T67：技术书黄金测试样本集**
  - **前置依赖**：T21, T22, T23
  - **目标路径**：`rust-core/crates/vplib-reader/tests/` 及测试样本资产
  - **实现要求**：
    1. 在 `tests/` 下加入 2~3 个测试样本（EPUB/TXT），覆盖多行缩进代码、超长单行代码、内联代码段落、夜间样式反转。
    2. 用纯 Rust 单元测试断言 `PageLayout` 坐标、字体族归属、`DecorationQuad` 数量与夜间配色映射。
    3. 测试不依赖模拟器或桌面窗口。
  - **验收标准（DoD）**：`cargo test -p vplib-reader` 秒级通过，覆盖上述 4 类场景。

- [x] **T68：行内代码胶囊间距与命中范围**
  - **前置依赖**：T22, T23, T24
  - **目标路径**：`rust-core/crates/vplib-reader/src/{layout.rs,render_pass.rs,selection.rs}`
  - **实现要求**：
    1. 为行内代码 span 前后增加小间距（约 0.15em），让胶囊背景不压相邻字形。
    2. 划词与命中测试坐标与胶囊范围一致，左右内边距计入命中，不改变字符偏移。
  - **验收标准（DoD）**：单元测试验证行内代码前后间距大于 0，胶囊与相邻字形不重叠；选区高亮仍与字形坐标重合；`cargo check/test --workspace` 通过。

---

## 阶段十三：真实 EPUB 解析补全与视觉打磨（`vplib-reader`）

- [x] **T69：CSS 级联补全（@import、章节内联样式表与复杂选择器）**
  - **前置依赖**：T21
  - **目标路径**：`rust-core/crates/vplib-reader/src/{epub_loader.rs,style.rs}`
  - **实现要求**：
    1. `epub_loader.rs` 在合并加载 `content.opf` 清单中全部 `text/css`（已有）之外，解析每个章节 XHTML 内的 `<link rel="stylesheet" href="...">`，按章节自身路径相对解析并去重读取；支持 CSS `@import "..."`，按被导入文件相对路径递归解析，并设循环与深度上限。
    2. `style.rs` 在现有 `tag/class/id/后代/子代 + 行内 style` 级联之外，支持属性选择器（`[attr]` / `[attr=value]`）、常见伪类（`:first-child` / `:last-child` / `:not()`）与兄弟组合器（`+` / `~`），并让 `!important` 按 CSS 优先级生效。
    3. 不改变 `ComputedStyle` 既有字段语义，既有级联与主题测试保持通过。
  - **验收标准（DoD）**：单元测试构造 EPUB（`OEBPS/Text/ch01.xhtml` 内 `<link href="../Styles/code.css">`，`code.css` 内 `@import "base.css"`，含 `p + p`、`div.note p`、`pre code` 与 `!important`）并断言样式生效；`cd rust-core && cargo check --workspace && cargo test --workspace` 通过。

- [x] **T70：加载期解析图片原始像素尺寸并接入分页**
  - **前置依赖**：T64
  - **目标路径**：`rust-core/crates/vplib-reader/src/{epub_loader.rs,paginator.rs,dual_page.rs}`、`rust-core/crates/vplib-desktop/src/ui/reader_hud.rs`
  - **实现要求**：
    1. `epub_loader.rs` 对清单中的图片条目（PNG/JPEG/GIF/WebP）直接解析文件头得到原始像素宽高（纯 Rust，不新增依赖），写入 `EpubBook.image_sizes`；键与 `SemanticBlock::Image.src` 经章节路径规范化后的值一致。
    2. `PaginatorBook::from_epub` 保留该尺寸表，`Paginator` / `AdaptiveSpreadLayout` 排版时把尺寸写入 `LayoutConfig.image_sizes`，不再依赖调用方或渲染层回传尺寸。
    3. HTML `width`/`height` 属性保留为回退；缺失图片或文件头解析失败时回退到当前默认占位高度。
  - **验收标准（DoD）**：单元测试用带真实 PNG/JPEG 文件头的 EPUB 断言 `PageLayout` 中图片矩形保持原始宽高比，且每次排版结果一致、无首帧重排跳页；`cargo check/test --workspace` 通过。

- [x] **T71：表格自适应列宽与按行跨页重复表头**
  - **前置依赖**：T66
  - **目标路径**：`rust-core/crates/vplib-reader/src/{sanitizer.rs,layout.rs,render_pass.rs}`
  - **实现要求**：
    1. 表格行携带列结构（单元格文本、是否表头、列数），不再只用 4 个空格把整行拼成一个段落；`char_offset` 连续且逐字符可映射。
    2. 按各列内容长度权重分配列宽，限制单列在版心宽度的 15%~60%，单元格内独立折行，文字不溢出右边界、列与列不重叠。
    3. 按行分页：一行尽量不拆，超出一页高度时才拆；长表跨页时在新页顶部重绘最近一次表头行（`<thead>` / `<th>` 行），每行底部保留分隔线。
  - **验收标准（DoD）**：单元测试验证 4 列不同长度内容不越界、30 行表格跨页且后续页顶部有表头行、行内文字 `char_offset` 连续；`cargo check/test --workspace` 通过。

- [x] **T72：跨页代码块/引用块视觉连续性收尾**
  - **前置依赖**：T65
  - **目标路径**：`rust-core/crates/vplib-reader/src/{layout.rs,render_pass.rs}`
  - **实现要求**：
    1. 现状：布局层已有 `starts_block` / `ends_block`、`rounded_top` / `rounded_bottom` 与首末段 padding 逻辑，渲染层已按 `rounded_top` / `rounded_bottom` 决定圆角；本任务补齐断缝。
    2. 跨页上半块背景盒底边延伸到页面版心底边，下半块背景盒顶边延伸到版心顶边，避免两段之间出现空白缝隙；仍只在起始段保留顶部圆角、结尾段保留底部圆角，中间段无上下 padding。
    3. 不改变行坐标、跨页分页点与选区映射。
  - **验收标准（DoD）**：单元测试断言跨页代码块两段盒矩形分别贴合版心底边与顶边、圆角标志正确；`cargo check/test --workspace` 通过。

- [x] **T73：暗黑模式前景色保色相亮度提亮**
  - **前置依赖**：T22
  - **目标路径**：`rust-core/crates/vplib-reader/src/render_pass.rs`
  - **实现要求**：
    1. 现状：`adapt_ink_color` 已对暗色文字做最低亮度钳制，但把所有暗色统一替换为灰色 `#D8D8D8`，丢失语法高亮色相；改为按 WCAG 相对亮度计算与所在底色的对比度：低于 4.5:1（大号文字 3:1）时在 HSL/OKLab 中只提升明度、保留色相与饱和度，直到达标或接近白色上限。
    2. 浅色主题下过亮（近白）文字做反向压暗，同样保留色相；不做全局反相。
    3. 夜间纯黑背景、`#f5f5f5` 代码块背景映射等既有主题测试保持通过。
  - **验收标准（DoD）**：单元测试断言 `#000080` 在深色底上的结果与背景对比度 ≥ 4.5 且蓝色分量高于红色分量（非灰）；`cargo check/test --workspace` 通过。

- [x] **T74：标题防孤儿行（keep-with-next）**
  - **前置依赖**：T21
  - **目标路径**：`rust-core/crates/vplib-reader/src/layout.rs`
  - **实现要求**：
    1. 分页放置 `Heading` 块时，若该标题不是锚定/强制分页块，且当前页剩余高度不足以同时容纳标题全部行与其后第一行正文（按后一块首行行高计算），则将标题整体推到下一页顶部。
    2. 标题为章节最后一块或标题自身超出一页时不触发。
    3. 锚定 `char_offset` 落在标题上时仍保证标题可见。
  - **验收标准（DoD）**：单元测试验证页面剩余高度仅够标题时标题移到下一页且下一页首行是标题、不产生空页；`cargo check/test --workspace` 通过。

- [x] **T75：定义列表与上/下标支持**
  - **前置依赖**：T21, T22
  - **目标路径**：`rust-core/crates/vplib-reader/src/{sanitizer.rs,layout.rs,render_pass.rs,selection.rs}`
  - **实现要求**：
    1. `sanitizer.rs` 中 `<dl>` 不再按普通容器直接展开：每个 `<dt>` 生成加粗独立段落，每个 `<dd>` 生成左缩进（约 2em / 24px，或按 CSS `margin-left`）的独立段落，保持原有顺序与 `char_offset` 连续。
    2. `<sup>` / `<sub>` 生成带 `superscript` / `subscript` 标记的行内 span；`layout.rs` 对这类 span 缩小字号（约 0.7 倍）并做基线上/下偏移（约 0.35em），不改变字符序列与 `char_offset`。
    3. 行高与选区命中框覆盖偏移后的字形。
  - **验收标准（DoD）**：单元测试验证 `<dt>`/`<dd>` 分成独立块且 `<dd>` 左缩进大于 `<dt>`；`x<sup>2</sup>` 文本为 `x2` 且 span 带上标标记、选区坐标与字形一致；`cd rust-core && cargo check --workspace && cargo test --workspace` 通过。

- [x] **T76：跨行语法高亮状态机与语言标记兼容**
  - **前置依赖**：T65
  - **目标路径**：`rust-core/crates/vplib-reader/src/sanitizer.rs`
  - **实现要求**：
    1. `detect_code_language` 在现有 `language-*`、`lang-*`、`data-lang`/`data-language` 之外，兼容 `class="sourceCode go"`、`class="brush: go"`（或 `brush:go`）、`highlight-source-go`、`<pre class="go">` 等常见标记；仅接受已知语言族，未知语言回退纯文本。
    2. 轻量高亮改为跨行状态机：`/* ... */` 块注释跨行维持注释色直到 `*/`；反引号/三引号多行字符串跨行保持字符串色，其中的关键词与注释符不再误着色；字符串内的 `//`、`#` 不当作注释。
    3. 生成 span 拼接后必须与原文逐字符一致，`char_offset` 顺序不变；已有 HTML 着色不被覆盖。
  - **验收标准（DoD）**：单元测试覆盖多行块注释、多行字符串、字符串内注释符与 `brush: go` / `sourceCode go` 标记；`cargo check/test --workspace` 通过。

- [x] **T77：代码块语言角标与复制整段代码查询接口**
  - **前置依赖**：T65
  - **目标路径**：`rust-core/crates/vplib-reader/src/{render_pass.rs,layout.rs,selection.rs,lib.rs}`、`rust-core/crates/vplib-desktop/src/ui/reader_hud.rs`、`app/src/main/java/com/vplib/ui/reader/`（如需改 `vplib.udl` 等受保护文件，须先按 `AGENTS.md` 第 2 节获得批准）
  - **实现要求**：
    1. 渲染计划：`CodeBlock` 带 `language` 时在代码块盒右上角绘制半透明语言角标（大写，如 `GO`、`RUST`），不遮挡代码首行文字。
    2. 提供查询 API（如 `code_block_at(page, x, y)`，返回语言与整段代码文本），文本与清洗后的 `CodeBlock.text` 逐字符一致，供宿主实现“复制整段代码”到系统剪贴板。
    3. 桌面端悬停/右键与移动端长按菜单调用该 API 复制代码；不引入 WebView，不改数据库结构。
  - **验收标准（DoD）**：单元测试断言含 `language` 的代码块渲染计划出现角标矩形、查询 API 返回正确语言与文本；`cargo check/test --workspace` 通过（Android 侧另行 `./gradlew testDebugUnitTest` 通过）。

---

## T78-T79 收尾与 golden 集成测试

- [x] **T78：代码块折行/横向滚动与行号显示开关**
  - **前置依赖**：T68
  - **目标路径**：`rust-core/crates/vplib-reader/src/{layout.rs,dual_page.rs,render_pass.rs}`、`rust-core/crates/vplib-desktop/src/ui/{reader_hud.rs,mod.rs}`、`app/src/main/java/com/vplib/ui/reader/`
  - **实现要求**：
    1. 阅读设置新增“代码块折行 / 横向滚动”与“显示代码行号”两个开关（默认折行、默认不显示行号）；设置持久化复用现有无损迁移机制，不改已有字段含义，禁止破坏性迁移。
    2. 关闭折行时代码行按字符级单行排版，超出部分标记为横向溢出并由交互层支持横向平移；开启时保持现有字符级折行。
    3. 开启行号时在代码块左侧绘制右对齐行号（不计入选区、不改变 `char_offset` 与 `CodeBlock.text`），代码正文相应缩进。
  - **验收标准（DoD）**：单元测试验证两种模式的行数与溢出标记、行号字形不参与选区映射、原有 `char_offset` 定位不变；`cargo check/test --workspace` 通过。

- [x] **T79：真实 EPUB 全链路黄金测试与跨端 `char_offset` 零偏差校验**
  - **前置依赖**：T63, T64, T65, T66, T67, T68
  - **目标路径**：`rust-core/crates/vplib-reader/tests/{golden_tech_book.rs,fixtures/}`（现有 `tech_code.epub`、`tech_long_line.epub` 为真实 ZIP 样本，可在其基础上扩充或新增完整样本）
  - **实现要求**：
    1. 新增或扩充测试样本（如 `tests/fixtures/sample_tech.epub`）：`container.xml → content.opf → 多个 CSS（含 @import）→ 多章 XHTML`，覆盖制表符缩进代码、超长无空格单行、行内代码、无序/有序列表、表格、带真实文件头的图片、`<dl>`、`<sup>`。
    2. 集成测试走 `load_epub → Paginator` 与双页布局，断言 CSS 样式生效、代码字体族为等宽、语法颜色存在、列表/表格/图片排版成功。
    3. 全链路字符校验：各章 span 文本拼接与源文本关键片段一致、`char_offset` 严格递增且连续；对每个字形 `char_offset` 调用 `glyph_at_offset` / `hit_test` 往返一致；单页与双页模式下锚定同一 `char_offset` 可见且偏移值不变。
  - **验收标准（DoD）**：`cd rust-core && cargo test -p vplib-reader --test golden_tech_book` 通过；`cargo check --workspace && cargo test --workspace` 通过。

---

# ConiLibrary 阅读器重排与页码定位修复任务清单（已完成归档）

- [x] **T-REFLOW-01：移除 `layout.rs` 中的“锚点强制断页”逻辑，恢复全章自然流式重排**
  - **目标文件**：`rust-core/crates/vplib-reader/src/layout.rs`
  - **完成情况**：移除 `append_inline_block` / `append_code_block` 的 `anchor_offset` 切分逻辑；`build_flow_lines` 所有分支 `force_break_first = false`；保留 `paginate_chapter` / `paginate_chapter_cancellable` 的 `anchor_offset: Option<u64>` 兼容签名。
  - **验收标准**：`cargo test -p vplib-reader` 通过；自然分页无半空残页。

- [x] **T-REFLOW-02：修复 `find_page_for_offset` 跨页间隙空洞导致的“跳到章末” Bug**
  - **目标文件**：`rust-core/crates/vplib-reader/src/layout.rs`
  - **完成情况**：使用 `partition_point(|page| page.char_offset_start <= offset)` 二分查找并返回 `Some(idx.saturating_sub(1))`；新增 `find_page_handles_inter_paragraph_gap_offsets` 测试。
  - **验收标准**：跨段落间隙 `offset = 150` 返回 `Some(0)`。

- [x] **T-REFLOW-03：修复 `paginator.rs` 重排后锚点漂移并补充连续页码完整性测试**
  - **目标文件**：`rust-core/crates/vplib-reader/src/paginator.rs`、`layout.rs`、`dual_page.rs`、`tests/golden_tech_book.rs`
  - **完成情况**：`Paginator::change_layout` 不再覆写 `state.anchor`；`schedule_generation` 所有 Job 的 `anchor_offset` 设为 `None`；新增 `reflow_preserves_all_characters_without_gaps`、`find_page_handles_inter_paragraph_gap_offsets`、`repeated_font_size_changes_keep_original_anchor_without_drift` 测试并更新旧锚点断页断言。
  - **验收标准**：`cargo test -p vplib-reader` 全部通过。

- [x] **T-REFLOW-04：统一修复宿主层（`vplib-desktop` 与 `vplib-ffi` / Android）重排后 UI 页码与双页对开对齐**
  - **目标文件**：`rust-core/crates/vplib-desktop/src/ui/reader_hud.rs`、`app/src/main/java/com/vplib/ui/reader/ReaderContentScreen.kt`
  - **完成情况**：双页 `current_page_index` 使用 `raw & !1` 对齐偶数左页并同步渲染/翻页/命中；字体缩放锁定原始锚点并在重排后刷新总页数；`total_pages()` 为 `None` 时显示章内页码，完成后显示全书总页数；Android 阅读页新增本章页码/总页数显示并补充测试。
  - **验收标准**：`cargo test --workspace` 与 Android `ReaderContentScreenTest` 通过。

- [x] **T-REFLOW-05：全量回归验证与清理**
  - **目标文件**：整个 `rust-core` 工作区
  - **完成情况**：运行 `cargo test --workspace` 全部通过；安装 `clippy` 组件后执行 `cargo clippy --workspace --all-targets` 成功完成，修复了本次新增测试中的 `clone` 警告，剩余均为仓库既有告警。
  - **验收标准**：零编译错误、零测试失败。

## 阶段二：段落缩进、段间距、行距与代码块对齐修复（`T-LAYOUT-01` ~ `T-LAYOUT-04`）

- [x] **T-LAYOUT-01：修复段落首行缩进（2em 像素级对齐、防全角空格重复叠加及段内软回车误判）**
  - **目标文件**：`rust-core/crates/vplib-reader/src/layout.rs`
  - **解决方式**：段落首行缩进改用 `measurer.width('中', base_style, base_size) * 2.0` 精确计算；段落以全角空格 `\u{3000}` 开头时自动禁用额外缩进；`append_inline_run` 将 prose 段内 `\n`/`\r` 规范化为空白（CJK 间直接连接、拉丁间保留单空格），不再拆分段落。
  - **验收标准**：`cargo test -p vplib-reader` 全部 103 项测试通过，新增首行缩进对齐、全角空格去重与软回车规范化单元测试。

- [x] **T-LAYOUT-02：优化段落间距（Block Gap）与行距（Line Height）稳定性**
  - **目标文件**：`rust-core/crates/vplib-reader/src/layout.rs`
  - **解决方式**：默认行高倍率 `1.6 -> 1.45`；`Paragraph` 默认段间距 `0.35em -> 0.65em`（列表项与表格行保持 `0.35em`）；`wrap_text_run` 行高锁定为 `font_size * line_height_multiplier`，仅当行内最大字号超过基准字号 `1.15` 倍时才按比例扩展行高，避免混合内联样式导致行距跳变；prose 折行行首继续跳过半角空格、裁剪行尾空格。
  - **验收标准**：`cargo test -p vplib-reader` 全绿（98 单元测试 + 7 集成测试），新增 `mixed_inline_styles_keep_uniform_line_spacing` 与 `paragraph_block_gap_uses_065_em` 测试。

- [x] **T-LAYOUT-03：修复代码片段（`CodeBlock`）的 Tab 对齐、自动折行悬挂缩进与强制左对齐**
  - **目标文件**：`rust-core/crates/vplib-reader/src/layout.rs`
  - **解决方式**：`build_flow_lines` 中 `CodeBlock` 固定为 `(TextAlign::Left, style.padding_left(), ...)`，不再继承外层居中/右对齐；`collect_code_chars` 按物理行维护列计数器并将 `\t` 展开为 `4 - col % 4` 个空格字符（宽度取空格宽度、`char_offset` 绑定原 `\t` 偏移）；`append_code_run` 计算前导缩进并按可用宽度的 40% 钳制后传给 `wrap_text_run`，折行后的第 2..N 行按悬挂缩进对齐，断行空格搜索跳过前导缩进区。
  - **验收标准**：`cargo test --workspace` 全部通过，新增 Tab 展开对齐、折行保留前导缩进、居中样式下强制左对齐 3 项单元测试。

- [x] **T-LAYOUT-04：排版修复全量回归与现有测试适配**
  - **目标文件**：`rust-core/crates/vplib-reader/src/layout.rs` 及工作区内引用默认行高的测试
  - **解决方式**：核查全工作区受默认行高（`1.6 -> 1.45`）与段间距（`0.35 -> 0.65`）影响的既有断言（`mixed_inline_styles_keep_uniform_line_spacing` 等已按 1.45 / 0.65 更新并通过），无需额外改动；执行 `cargo test --workspace` 全量通过，`cargo clippy --workspace --all-targets` 无新增警告（`layout.rs` 零告警）。
  - **验收标准**：全工作区测试 100% 通过，无新增编译 / clippy 警告。

## 阅读页面四向边距与坐标系统一修复（`T-MARGIN-01` ~ `T-MARGIN-03`）

- [x] **T-MARGIN-01：升级 `LayoutConfig` 支持非对称四向安全边距并防止重建配置时边距丢失**
  - **目标文件**：`rust-core/crates/vplib-reader/src/layout.rs`、`rust-core/crates/vplib-reader/src/dual_page.rs`
  - **完成方式**：`LayoutConfig` 新增独立的 `padding_top` / `padding_bottom` / `padding_left` / `padding_right` 字段，保留 `with_padding(x, y)` 兼容方法（左右=`x`、上下=`y`），新增 `with_insets(top, right, bottom, left)`；`content_width()` / `content_height()` 按四向边距计算。`AdaptiveSpreadLayout::apply_with_toggles` 改为克隆当前 `LayoutConfig` 后修改视口尺寸、字号与代码块开关，避免字号/窗口变化时重置边距。新增 `asymmetric_insets_define_content_box_and_survive_font_size_change` 单元测试。
  - **验收标准**：`cargo check --workspace` 与 `cargo test --workspace` 通过。

## [x] T-MARGIN-02：统一渲染层与手势交互层的“视口坐标 ↔ 内容框坐标”单向转换契约

* **目标文件**：
  * `rust-core/crates/vplib-reader/src/layout.rs`（提供标准坐标转换辅助方法）
  * `rust-core/crates/vplib-reader/src/selection.rs`（或划词命中模块）
  * `rust-core/crates/vplib-renderer/src/` 与 `rust-core/crates/vplib-desktop/src/`（页面渲染与鼠标/触摸拾取入口）
* **完成情况**：
  1. 在 `LayoutConfig` 与 `PageLayout` 上新增 `viewport_to_content` / `content_to_viewport` 互逆转换方法，`PageLayout` 记录 `content_origin` 作为唯一内容框原点。
  2. 单页内容框原点为 `(padding_left, padding_top)`；双页左右页分别复用 `padding_left`（外侧边距）与 `padding_right`（半个中缝 gutter），右侧叶绝对原点为 `page_mid_x + gutter * 0.5`，避免中缝边距加倍。
  3. 渲染层 `build_page_plan`、划词命中 `GlyphHitBoxIndex::from_page_layout`、桌面端 `code_block_at` / 溢出代码行判定均统一读取 `content_origin` 或调用转换方法，移除了分散的居中加减边距计算。
  4. 新增 `viewport_and_content_conversions_hit_first_glyph_with_asymmetric_insets` 与 `dual_page_origins_share_half_gutter_instead_of_doubling_margins` 单元测试，验证非对称边距与双页中缝坐标命中。

- [x] **T-MARGIN-03：限制跨页装饰背景框不越界侵入上下页眉/页脚安全区并全量验收**
  - **目标文件**：`rust-core/crates/vplib-reader/src/layout.rs`
  - **完成方式**：`finish_page` 中将跨页/普通背景框的 `box_top` 与 `box_bottom` 统一钳制在 `[0.0, content_height]` 内容框边界内（先钳制 `max_box_y = content_height.max(0.0)`，再保证 `box_top <= box_bottom`），前半截底部停在内容框下沿、后半截顶部从内容框上沿开始；内容框已由 `padding_top` / `padding_bottom` 安全区内缩，背景框不再向负方向或超出 `content_height` 溢出，页眉/页脚隔离带保持干净。新增 `split_block_boxes_stay_inside_content_box_and_clear_header_footer_insets` 单元测试覆盖非对称四向边距下的跨页代码块背景框。
  - **验收标准**：`cargo clippy --workspace --all-targets` 执行成功（无新增告警）；`cargo test --workspace` 全部测试 100% 通过。

- [x] ./build.cmd 构建完成后，打开目标文件夹，应打开所有的目标文件夹
  - **修复**：	ools/build_gui.ps1 的 Open-TargetFolders 改为对每个目标文件夹以 xplorer.exe /n, 强制在新窗口打开，并规范化路径与去重，确保 Windows（release + dist）与 Android（apk + jniLibs）的所有目标文件夹都会被打开。

## 阶段九：混合式端侧图书自动分类引擎（规则漏斗 + ONNX 语义模型，T50–T53）

- [x] **T50：构建期模型拉取脚本与资产隔离配置**
  - **执行目标**：建立构建期自动拉取脚本，从 `conimade/semantic-book-classifier-model` 的 GitHub Releases 下载量化模型 `model_quantized.onnx`、`tokenizer.json` 与 `SHA256SUMS.txt` 并执行完整性校验，同时确保大型 `.onnx` 文件不进入 Git 版本控制。
  - **涉及文件**：
    - `.gitignore`（追加 `assets/models/*.onnx`、`assets/models/tokenizer.json`）
    - `scripts/fetch_classifier_model.ps1`（新建：支持 `-Tag` 与 `-Out` 参数；若目标文件不存在或与 `SHA256SUMS.txt` 哈希不匹配则自动下载并复核，校验失败删除损坏文件并退出非零状态码）
    - `build.cmd`（在非 `-CheckOnly` 构建分支前插入调用 `powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\fetch_classifier_model.ps1"`）
  - **变更确认门**：修改 `.gitignore` 与 `build.cmd` 前需确认不破坏现有构建目标（1–4）及 `-CheckOnly` 离线检查行为。
  - **验收标准**：
    1. 执行 `build.cmd 4` 时，若 `assets/models/` 缺失模型文件可自动拉取并通过 `Get-FileHash` 校验；文件已存在且哈希一致时跳过重复下载。
    2. 执行 `git status` 确认 `assets/models/*.onnx` 与 `tokenizer.json` 已被正确忽略。

- [x] **T51：`vplib-reader` 混合分类器模块搭建与静态原型向量集成**
  - **执行目标**：在 `rust-core/crates/vplib-reader` 中建立 `classifier` 子模块，配置跨平台兼容的 `ort` 与 `tokenizers` 依赖，嵌入 21 个书架分类的静态 512 维 L2 归一化原型向量并实现 ONNX 推理打分。
  - **涉及文件**：
    - `rust-core/crates/vplib-reader/Cargo.toml`（添加 `ort`、`tokenizers`、`ndarray` 依赖，确保同时兼容 Windows MSVC 与 Android `cargo-ndk` 编译）
    - `rust-core/crates/vplib-reader/src/classifier/prototype_embeddings.rs`（新建：对齐 21 个标准书架分类名与 `[[f32; 512]; 21]` 静态 L2 归一化向量数组）
    - `rust-core/crates/vplib-reader/src/classifier/semantic.rs`（新建：`SemanticClassifier` 结构体，封装高信噪比文本拼接与截断、ONNX 前向传播、`[CLS]` 句向量提取、L2 归一化及 21 维点积匹配）
  - **验收标准**：
    1. `cargo check --workspace` 编译无错误与新增警告。
    2. 编写单元测试，模拟输入《三体》《人类简史》《原则》等不含分类关键词的抽象书名与简介，验证返回 Top-1 分类 ID 与余弦相似度分数符合预期。

- [x] **T52：前置确定性规则漏斗与批量导入懒加载生命周期**
  - **执行目标**：实现“前置确定性规则拦截 + 21 类高频词加权打分漏斗 + ONNX 语义向量兜底”的两级分类流水线，并确保批量导入时按需懒加载模型、批次结束立即释放内存。
  - **涉及文件**：
    - `rust-core/crates/vplib-reader/src/classifier/mod.rs`（新建：`BookClassifierPipeline` 及 `ClassificationResult` 结构，输出 `category_id`、`confidence` 与 `source`）
    - `rust-core/crates/vplib-reader/src/lib.rs`（将批量导入书籍元数据解析入口接入 `BookClassifierPipeline`）
  - **核心规则与内存约束**：
    1. **期刊前置拦截（ID 20）**：正则匹配书名或元数据中的 `第X期`、`Vol.`、`No.`、`ISSN`、`月刊/周刊/季刊` 直接归类。
    2. **外文原版拦截（ID 19）**：统计书名与前 1000 字样本非中文字符占比 > 80% 时直接归类（若含词典/教材/雅思托福等关键词则转入 ID 14 语言学习）。
    3. **加权关键词漏斗**：对 `dc:subject`、书名（权重 ×4.0）、简介（权重 ×2.5）、目录前 10 条（权重 ×2.0）进行 21 类特征词打分，最高分达标且领先次高分足够大时直接输出（耗时 < 0.5ms）。
    4. **零常驻内存**：批量导入队列先全量执行规则漏斗；仅当存在规则未命中书籍时才实例化 `SemanticClassifier` 集中推理，循环结束后立即 `drop()` 释放模型内存。
  - **验收标准**：
    1. 单元测试覆盖期刊正则拦截、外文原版拦截、关键词加权命中与低置信度回退至语义模型的完整分支。
    2. 批量导入测试结束后，验证 `SemanticClassifier` 已被销毁，日常阅读与 3D 书架渲染无额外内存驻留。

- [x] **T53：Windows 与 Android 双端模型资产路径桥接与 FFI 降级容错**
  - **执行目标**：打通 Windows 桌面端与 Android 移动端在运行时定位模型目录的差异，确保双端批量导入均能加载本地模型，并在模型文件缺失时平滑降级为纯规则分类。
  - **涉及文件**：
    - `rust-core/crates/vplib-desktop/src/` & `installer/`（Windows 端构建/打包脚本将 `assets/models/` 复制到可执行文件同级 `models/` 目录；桌面端调用批量导入时传入可执行文件同级 `models/` 路径；NSIS 安装包脚本同步包含该目录）
    - `app/build.gradle.kts` & `app/src/main/java/`（Android 端将 `assets/models/` 纳入 APK assets；首次触发批量导入且 `context.filesDir/models/` 下文件缺失或校验不一致时异步拷贝释放至内部私有目录并传入该路径）
    - `rust-core/crates/vplib-ffi/src/`（更新 UniFFI 批量导入接口，接收宿主端传入的可选 `model_dir: Option<String>` 参数；若路径为空或模型加载失败，记录日志并自动降级为纯规则分类，严禁 Panic 或中断导入）
  - **变更确认门**：涉及宿主层与 UniFFI 接口签名变更，修改前需确认不破坏既有导入数据库事务与书籍去重逻辑。
  - **验收标准**：
    1. Windows 桌面端与 Android 端批量导入无元数据 EPUB/TXT 时，均能定位本地 `models/` 目录并成功调用 ONNX 模型完成分类。
    2. 手动删除运行目录下的 `model_quantized.onnx` 后执行批量导入，系统平滑降级为规则分类且无任何崩溃或用户书库数据异常。

 
---

- [x] **数据重置脚本**
  - **目标路径**：`force-refresh-win-app-data.cmd`
  - **实现要求**：新增 Windows 用户数据重置脚本，停止运行中的 `ConiLibrary.exe` 后删除 `%LOCALAPPDATA%\ConiLibrary`（数据库、已导入电子书、封面缩略图、同步证书）与 `%APPDATA%\ConiLibrary`（窗口状态与阅读器设置），使应用恢复为从未安装过的初始状态；执行前提供 Y/N 确认，支持 `--yes` 非交互参数。
  - **验收标准**：在隔离的临时 `LOCALAPPDATA` / `APPDATA` 环境执行脚本后两处 `ConiLibrary` 目录均被完全移除，退出码为 0。

## 阶段十：阅读打开性能优化（EPUB/TXT 解析缓存与按章懒加载）（R01–R06）

- [x] **R01：实现 `vplib-reader` 解析缓存基础模块与原子读写**
  - **目标文件**：`rust-core/crates/vplib-reader/src/reader_cache.rs`（新建）、`lib.rs`、`Cargo.toml`、`sanitizer.rs`、`style.rs`、`txt_loader.rs`
  - **完成情况**：新增 `reader_cache` 模块，定义 `CLRC` 文件头（schema/parser 版本、格式、内容哈希、源长度、载荷长度、BLAKE3 校验和）与消息载荷 `ReaderCachePayload`（元数据、章节块、`image_sizes`、图片资源字节）；实现 `read_cache` / `write_cache_atomic`（`.tmp -> fsync -> rename`，失败清理 `.tmp`）；为缓存相关类型补充 `Serialize`/`Deserialize` 派生；新增 6 项单元测试覆盖往返、截断、位翻转、版本不匹配、哈希不匹配、无残留 `.tmp`。
  - **验收标准**：`cargo test -p vplib-reader reader_cache` 全部通过；`cargo check --workspace` 通过。

- [x] **R02：接入解析缓存读写与损坏自动降级（EPUB/TXT）**
  - **目标文件**：`rust-core/crates/vplib-reader/src/reader_cache.rs`、`lib.rs`
  - **完成情况**：新增统一入口 `load_book_cached(file_path, content_hash, cache_dir) -> LoadedReaderBook`，按扩展名支持 EPUB/TXT；命中缓存时完全跳过 ZIP/HTML/CSS 解析，未命中/损坏/版本不匹配时重新解析原文件并原子写回缓存，缓存目录不可写时静默忽略写入失败；保留原 `load_epub`/`load_txt` API；提供解析调用计数器测试钩子；新增 5 项测试覆盖缓存命中跳过解析、删除/损坏自动重建、不同哈希隔离、缓存目录不可写仍可打开、TXT 往返与直接解析一致。
  - **验收标准**：`cargo test -p vplib-reader` 与 `cargo check --workspace` 通过。

- [x] **R03：升级缓存为可随机访问的分段索引格式（支持按章节懒加载）**
  - **目标文件**：`rust-core/crates/vplib-reader/src/reader_cache.rs`、`lib.rs`
  - **完成情况**：缓存 schema 升级为 2，布局为固定头 + 内容哈希 + 元数据段 + 各章独立数据段 + 图片资源段 + 索引段，头部与索引记录各段偏移/长度/校验和；新增 `read_cache_index`/`load_cache_index`/`load_cache_index_for_hash`、`load_cached_chapter`、`load_cached_resource`，仅按偏移读取目标章节或图片；`read_cache`/`load_book_cached` 复用分段格式并在任一章节/资源损坏时回退重建；新增测试验证索引加载不触碰章节段、单章损坏隔离且可重建、随机章节读取一致、越界章节返回 `ChapterOutOfRange`。
  - **验收标准**：`cargo test -p vplib-reader reader_cache` 与 `cargo check --workspace` 通过。

- [x] **R04：Windows 桌面端接入解析缓存与按章懒加载**
  - **目标文件**：`rust-core/crates/vplib-desktop/src/ui/reader_hud.rs`、`main.rs`、`ui/settings_dialog.rs`
  - **完成情况**：新增 `default_reader_cache_dir()` 解析 `%LOCALAPPDATA%\ConiLibrary\cache\reader\`，`ReaderHud` 增加显式缓存目录配置并在 `main.rs` 透传；`open_book_inner` 改用 `load_book_cached`，缓存命中跳过解压与 HTML/CSS 清洗，缺失/损坏自动回退重建；插图尺寸与图片字节从缓存资源映射重建，保持原锚点与跳过空章节逻辑；设置面板新增只读缓存目录展示；新增 TempDir 隔离测试验证首次生成缓存、二次命中、损坏恢复、缓存目录不可写仍可打开；现有相关测试均改用隔离缓存目录。
  - **验收标准**：`cargo test -p vplib-desktop` 通过；`cargo check --workspace` 通过。

- [x] **R05：Android 端接入解析缓存与按章懒加载（含 FFI 变更确认）**
  - **目标文件**：`rust-core/crates/vplib-ffi/src/reader_bridge.rs`、`lib.rs`、`vplib.udl`、`app/src/main/java/com/vplib/MainActivity.kt`、`ui/library3d/LibraryViewModel.kt` 及相关测试桩
  - **完成情况**：经人工批准后新增 `load_reader_book_cached(file_path, cache_dir, ...)` UDL/FFI 接口，原 `load_reader_book` 保留并转发到无缓存路径（向后兼容）；缓存逻辑完全复用 `vplib-reader::load_book_cached`，图片尺寸/字节从缓存恢复；缓存损坏/不可写透明降级为直接解析；Android 侧 `MainActivity` 传入 `context.cacheDir/reader`，`LibraryViewModel` 优先调用缓存接口；补充 Rust 单元测试覆盖缓存命中与直接加载一致性、损坏重建、不可写目录降级；Kotlin 绑定重新生成，更新测试桩实现。
  - **验收标准**：`cargo check --workspace`、`cargo test -p vplib-ffi`、`./gradlew testDebugUnitTest` 通过。

- [x] **R06：导入后后台预热缓存与缓存生命周期管理**
  - **目标文件**：`rust-core/crates/vplib-reader/src/reader_cache.rs`、`lib.rs`、`rust-core/crates/vplib-desktop/src/importer/mod.rs`、`app/src/main/java/com/vplib/ui/library3d/LibraryViewModel.kt`
  - **完成情况**：新增 `warm_cache`、`cleanup_stale_versions`（按 schema/parser 版本与损坏头清理）、`cleanup_cache_for_missing_sources`（按 `books/` 托管原文件存在性清理孤儿缓存）、`enforce_cache_size_limit`（默认 512MB 可配置上限，按 mtime LRU 淘汰，命中缓存时刷新 mtime）及总入口 `cleanup_reader_cache`，所有清理严格限定在缓存目录的直接 `.clrc` 普通文件（忽略符号链接/子目录）；桌面端 `ImportConfig` 新增 `reader_cache_dir`，导入批次完成并上报事件后启动低优先级 `conilibrary-cache-warm` 后台线程预热 EPUB/TXT 缓存并执行生命周期清理，失败仅记录日志不影响导入；Android `LibraryViewModel` 在导入完成后后台协程调用 `loadReaderBookCached` 预热缓存并记录失败日志；新增 TempDir 测试覆盖版本过期/损坏清理、孤儿缓存清理、大小超限 LRU 淘汰且不越界触碰目录外文件，以及导入后预热生成与预热失败不影响导入结果。
  - **验收标准**：`cargo check --workspace`、`cargo test --workspace -j 1`、`./gradlew testDebugUnitTest` 通过。

## 阶段九：MapSynth 程序化 PBR 材质集成（T45–T49 · 跨平台共享渲染增强）

- [x] **T45：引入 `mapsynth` 依赖并完成双端交叉编译基线验证**
  - **目标文件**：`rust-core/Cargo.toml`、`rust-core/crates/vplib-renderer/Cargo.toml`、`rust-core/crates/vplib-renderer/src/lib.rs`、`rust-core/Cargo.lock`
  - **完成情况**：在 workspace 依赖中加入 `mapsynth`（`git = "https://github.com/xirtus/Mapsynth.git"`，`default-features = false`，锁定提交 `8b407c5f`，仅启用纯 CPU 计算、关闭 `gpu` feature），`vplib-renderer` 引用 `mapsynth.workspace = true`；新增 `mapsynth_link_smoke::mapsynth_solid_look_samples_one_pixel` 冒烟测试，调用 `mapsynth::solid::look(Matter::Pine, ...)` 采样 1 个像素并断言 albedo/normal/roughness 有限且非黑。
  - **验收标准**：`cargo test -p vplib-renderer mapsynth_link_smoke` 通过；`build.cmd 2`（Windows Release + NSIS）与 `build.cmd 3`（Android arm64-v8a `cargo-ndk` + assembleDebug）退出码均为 0。

- [x] **T46：实现 `vplib-renderer` 程序化 PBR 材质烘焙器（实木书架与皮革书脊）**
  - **目标文件**：`rust-core/crates/vplib-renderer/src/material_synth.rs`（新建）、`rust-core/crates/vplib-renderer/src/lib.rs`
  - **完成情况**：新增 `BakedPbrMaps { width, height, albedo_rgba, normal_rgba, roughness_r }`；`bake_shelf_wood` 基于 `mapsynth::solid::look`（Oak/Pine 按 seed 奇偶选择）通过 4 路环绕偏移混合实现无缝平铺实木，线性 albedo 经 `to_srgb` 转为 sRGB u8，法线 `[-1,1]` 编码为 `[0,255]`，粗糙度写入 R8；`bake_book_cover_atlas` 生成 2×2 四宫格（old leather、smooth calf、silk velvet、velour），皮革由 `hide::skin` 高度场差分求切线空间法线，布料由 `pile::stand` 方向与色调生成；行扫描采用 `std::thread::scope` 分块并行并按行序汇总。
  - **验收标准**：`cargo test -p vplib-renderer material_synth` 4 项测试通过（缓冲区长度精确匹配 `width*height*4` / `width*height`、法线有效非退化、非全黑、确定性、边缘平铺连续、四宫格色块可区分、0 尺寸为空）；`cargo check --workspace` 通过。

- [x] **T47：实现磁盘原子持久化缓存与分级分辨率策略**
  - **目标文件**：`rust-core/crates/vplib-renderer/src/material_cache.rs`（新建）、`rust-core/crates/vplib-renderer/src/lib.rs`、`rust-core/crates/vplib-renderer/Cargo.toml`、`rust-core/crates/vplib-ffi/src/lib.rs`、`rust-core/crates/vplib-desktop/src/main.rs`
  - **完成情况**：新增 `material_cache.rs`，定义 `MaterialQuality::{Mobile,Desktop}`（Mobile：书架 1024、书封单格 512；Desktop：书架 2048、书封单格 1024）、`LibraryMaterials` 与固定 92 字节缓存头（Magic `CLPM`、Schema、BLAKE3 材质版本哈希、宽高、Seed、载荷长度与 BLAKE3 校验和），载荷为 albedo RGBA + normal RGBA + roughness R；`load_or_bake_materials` 未命中/损坏/版本或校验不匹配时自动重新烘焙并经 `write_tmp_and_rename`（写 `.tmp` -> flush -> fsync -> rename，失败清理）原子覆盖为 `shelf_wood_v1_<size>.bin` / `book_cover_v1_<size>.bin`，缓存目录不可写时降级为内存烘焙结果；`vplib-ffi` 增加 `android_material_cache_dir`（`context.cacheDir/tex_cache`）与 `load_android_library_materials` 入口；Windows `main.rs` 新增 `default_tex_cache_dir()`（`%LOCALAPPDATA%\ConiLibrary\tex_cache`）与后台烘焙线程轮询，避免阻塞首帧。未修改 UDL/数据库 Schema/用户书库数据。
  - **验收标准**：`cargo test -p vplib-renderer material_cache` 4 项测试通过（损坏/截断缓存自动重烘焙覆盖且无 `.tmp` 残留、有效缓存命中跳过烘焙、头部字段校验、各级分辨率）；`cargo test --workspace -j 1` 全部通过；`cargo check --workspace` 通过。

- [x] **T48：接入 `vplib-renderer` GPU 渲染管线与 PBR 着色器绑定**
  - **目标文件**：`rust-core/crates/vplib-renderer/src/pbr.rs`（新建）、`lib.rs`、`l1_pass.rs`、`instancing.rs`、`shaders/l1_overview.wgsl`、`shaders/book_spine.wgsl`、`rust-core/crates/vplib-desktop/src/scene_pass.rs`、`ui_overlay.rs`、`main.rs`
  - **完成情况**：新增 `pbr.rs` 的 `GpuPbrMaterials`，将 `BakedPbrMaps` 上传为 `Rgba8UnormSrgb`（Albedo）、`Rgba8Unorm`（Normal）、`R8Unorm`（Roughness）贴图，并创建 `anisotropy_clamp: 4` 的平铺/钳制采样器；提供 1x1 默认占位纹理、`from_library` 与 `replace_with_library` 热替换接口。L1 概览与 L2 书脊实例化管线新增 group 1 的 8 项 PBR BindGroupLayout（木纹/书封各 3 张贴图 + 2 个采样器），片元着色器通过屏幕空间微分重建切线框架（TBN）扰动法线，结合粗糙度执行 GGX 微表面高光，并按 `SpineInstanceRaw.material_id` 偏移 UV 采样 2×2 书封图集。桌面端 `ScenePass`/`UiOverlay` 在后台烘焙完成后把 `LibraryMaterials` 上传并热替换到 L1 管线。
  - **验收标准**：`cargo check --workspace` 通过；`cargo test -p vplib-renderer --lib` 50 项通过（含 PBR 图集映射/格式/校验测试）；Windows `vplib-desktop` 使用隔离的 `%LOCALAPPDATA%` 实机启动，DX12 初始化与 L1 管线创建（含 PBR BindGroup 与 WGSL 着色器编译）无 `wgpu` Validation Error。

- [x] **T49：添加异步后台加载与低配设备降级开关**
  - **目标文件**：`rust-core/crates/vplib-renderer/src/lib.rs`、`material_loader.rs`（新建）、`material_cache.rs`、`pbr.rs`、`rust-core/crates/vplib-ffi/src/lib.rs`、`rust-core/crates/vplib-desktop/src/main.rs`、`ui_overlay.rs`、`ui/settings_dialog.rs`
  - **完成情况**：新增 `MaterialPreset` 三档契约（`HighPbr` 高精 PBR / `Standard` 标准省电 / `SolidColor` 纯色极速）与 `load_or_bake_materials_preset`，`SolidColor` 直接生成 1×1 暖木与 2×2 纯色书封贴图且不烘焙、不写磁盘缓存；新增 `AsyncMaterialLoader` 后台线程加载器（带完成唤醒回调、generation 丢弃过期结果、工作线程 panic 转为可恢复错误、`request` 永不阻塞调用线程）。`GpuPbrMaterials::replace_with_library` 复用已有 BindGroupLayout，先完整构造新贴图/BindGroup 再原地替换旧资源（失败保留旧画面、无显存泄漏与闪烁）；桌面端启动即用 1×1 Fallback 纹理出首帧，后台完成后经 user-event 唤醒热替换；设置对话框新增三档材质切换项并异步应用，`user_event` 处理完成通知并重绘；Android FFI 材质入口改用 `MaterialPreset::parse` 支持三档。未修改数据库 Schema、用户书库及 UDL。
  - **验收标准**：`cargo check --workspace` 通过；`cargo test -p vplib-renderer --lib` 56 项通过（新增材质档位解析/纯色贴图缓存零写入、异步加载不阻塞调用/唤醒宿主/过期结果丢弃/panic 恢复测试）；`cargo test --workspace -- --test-threads=1` 全部通过（desktop 119、ffi 19、reader 135、scene 7、renderer 56 等）。

---

### [x] T54：批量导入期间增量刷新书库目录与 21 类分类统计
- 完成：BookImported 逐本流式推送到 UI，LibraryCatalog::apply_imported_book 内存增量更新并仅重建受影响分类书架；新增 progress_events_stream_books_into_live_catalog_and_category_stats_before_finish 回归测试覆盖导入中 catalog/21 类统计增长。
---

### [x] T55：定位并修复约 900 本批量导入卡顿 / 伪卡死与耗时过长
- 完成：新增 plib-reader::load_epub_metadata_reader 轻量元数据入口，导入阶段解耦正文清洗与全量 EPUB 解析；UI 侧 pply_imported_books 批量合并 + 300ms 节流刷新；900 本隔离压测 6.19s、完整性/分类全部通过；报告见 problems/20261228-windows-import-large-batch-stall.md。
---

### [x] T56：补充 Windows 批量导入可观测性与回归测试
- 完成：run_import_batch 增加结构化阶段耗时日志（每 25 本/末本/慢本，仅 stderr）；新增 120 本事件链回归与 21 类批量书架刷新测试；workspace 全量测试通过；报告见 problems/20261228-windows-import-observability-regression.md。
---

# ConiLibrary & ConiReader V2.0 架构重构（V2.0）

- [x] **T-V2-01：创建 `vplib-common` 共享基础 Crate**
  - **目标**：在 `rust-core/crates/` 下新建 `vplib-common`（version = `"2.0.0"`），纳入根 `Cargo.toml` workspace members。
  - **细节**：抽离跨端共享的数据结构（`BookMeta`、`ReadProgress`、`HighlightNote`、`ReaderThemeConfig`），定义统一的错误码与常量（`IPC_PIPE_NAME = r"\\.\pipe\conilibrary_v2_ipc"`、`URI_SCHEME = "conireader"`）。
  - **验收**：`cargo check -p vplib-common` 编译零警告通过。
- [x] **T-V2-02：实现专用协议 URI 编解码器（conireader://）**
  - **目标**：在 `vplib-common::uri` 实现 Windows / Android 通用的协议地址解析与生成。
  - **细节**：支持 `conireader://open?book_id={id}&file={url_encoded_path}&progress={0.0..1.0}&caller=library|standalone`；强制路径安全校验（禁止 `..` 路径穿越、空路径与非 UTF-8 参数）。
  - **验收**：单元测试覆盖中文路径、空格路径、非法协议与越界进度的解析与回退处理。

- [x] **T-V2-03：实现多进程并发 SQLite (WAL 模式) 访问层与 V1 无损迁移**
  - **目标**：在 `vplib-common::db` 封装统一的数据库连接工厂与 V1.x → V2.0 自动迁移逻辑。
  - **细节**：
    - 强制开启 `PRAGMA journal_mode=WAL;`、`PRAGMA synchronous=NORMAL;` 与 `PRAGMA busy_timeout=5000;`。
    - 首次检测到旧版 V1.x 数据库时，先复制为 `library_v1_backup.db`，再无损迁移至 `%LOCALAPPDATA%\ConiLibrary\shared\library_v2.db`。
  - **验收**：编写多线程并发读写集成测试（模拟图书馆与阅读器同时高频写入），零 `SQLITE_BUSY` 报错。

- [x] **T-V2-04：剥离 `vplib-scene` 中的阅读器 UI 与排版耦合**
  - **目标**：清理 `vplib-scene` 中直接调用 `vplib-reader` 内部渲染状态的逻辑，改为通过 `vplib-common` 的事件接口解耦。
  - **细节**：L2 书架点击书籍触发“打开阅读”时，仅输出 `SceneAction::RequestOpenBook { book_id, file_path, progress }` 外部事件，不再切换至内部 L3 阅读状态机。
  - **验收**：`vplib-scene/Cargo.toml` 移除对 `vplib-reader` 的直接强依赖，`cargo check -p vplib-scene` 通过。

- [x] **T-V2-05：独立化 `vplib-reader` 渲染上下文与资产路径解析**
  - **目标**：确保 `vplib-reader` 可在无 `vplib-scene` 的环境下独立初始化 `wgpu` 渲染管线与中文字体图集。
  - **细节**：抽象 `AssetLocator` trait，支持通过环境变量或相对路径 `../common/assets/` 加载公共字体与翻页 Shader（`page_curl.wgsl`）。
  - **验收**：`vplib-reader/Cargo.toml` 不依赖 `vplib-scene` 与 `vplib-sync`，`cargo test -p vplib-reader` 通过。

---

- [x] **T-V2-06：拆分 `vplib-desktop-lib`（3D 图书馆宿主 `ConiLibrary.exe`）**
  - **完成**：`crates/vplib-desktop` 包名改为 `vplib-desktop-lib`（2.0.0），二进制 `ConiLibrary.exe`；移除 `ui/reader_hud.rs` 及全部 L3 阅读器工具栏/划词/翻页 UI 代码，新增 `ui/paths.rs` 与 `reader_launch.rs`；`start_reading` 改为输出 `vplib_common::SceneAction::RequestOpenBook` 并由 `reader_launch::launch_reader` 通过 `conireader://` 跨进程唤起；`vplib-scene` 移除 `vplib-reader` 依赖并导出 `SceneAction`。验证：`cargo check --workspace`、`cargo test --workspace -j 2` 全绿（vplib-desktop-lib 108 项通过），`cargo build --release -p vplib-desktop-lib` 生成 `ConiLibrary.exe`。

---

- [x] **T-V2-07：新建 `vplib-desktop-reader`（纯阅读器宿主 `ConiReader.exe`）**
  - **完成**：`crates/vplib-desktop-reader`（2.0.0，bin `ConiReader`）；CLI 支持 `conireader://open?...` 与绝对路径 `.epub/.txt/.pdf`（外部文件按 BLAKE3 哈希登记到共享库并原子复制到托管书库）；无参数显示“最近阅读（最多 20 本）”卡片；`db::begin_deferred_bookmark_writes` + 2 秒防抖持久化进度与书签，切书/退出时立即刷盘；快速加载系统 CJK 字体（直接读 simhei/msyh，跳过全量 fontdb 扫描）。
  - **验证**：`cargo test -p vplib-desktop-reader` 48 项全过；`cargo build --release -p vplib-desktop-reader` 生成 `ConiReader.exe`；隔离数据目录冒烟启动 3 次首帧日志 300–447 ms（热启动约 300–303 ms，Intel UHD 核显，冷启动 447 ms 未稳定 ≤ 300 ms，待后续优化）。
- [x] **T-V2-08：实现 Windows 跨进程唤起与降级引导逻辑**
  - **完成**：`vplib-desktop/src/reader_launch.rs` 优先查找 `<install>\reader\ConiReader.exe`（及同目录回退），其次检查 `HKCR\conireader` 注册表协议，通过 `ShellExecuteW` 传 `conireader://` URI；未安装返回 `ReaderLaunchError::Missing`，主窗口弹出 `ReaderMissingDialog`，提供“运行安装程序补装阅读器”“使用系统默认程序打开”“取消”三个操作。
  - **验证**：`cargo test -p vplib-desktop-lib` 111 项通过（1 ignored）；未在真实安装环境下执行带窗体的两条分支点击验证。
- [x] **T-V2-09：实现 Windows 命名管道 (Named Pipe) 实时进度回传**
  - **完成**：`vplib-common::ipc` 定义 `ProgressUpdated` JSON 编解码与客户端 `send_progress_update`；图书馆后台线程监听 `\.\pipe\conilibrary_v2_ipc`，解析后投递 `UserEvent::RefreshBookRibbon(book_id)`，仅重载对应分类书架以刷新进度丝带；阅读器持久化进度后异步发送消息，图书馆未运行时静默忽略错误。
  - **验证**：单元测试含真实命名管道端到端投递测试（`named_pipe_delivers_progress_update_to_listener`）通过；`cargo test -p vplib-common -p vplib-desktop-lib -p vplib-desktop-reader` 全绿；未双开窗口实机翻页验证 500ms 同步。
- [x] **T-V2-10：重构 `installer/` NSIS 脚本支持三组件选择安装**
  - **完成**：`installer/ConiLibrary.nsi` 启用 `MUI_PAGE_COMPONENTS`，`SEC_COMMON`（必选，部署 `common\assets`，初始化共享数据目录）、`SEC_LIBRARY`（`library\ConiLibrary.exe` + models + 快捷方式）、`SEC_READER`（`reader\ConiReader.exe` + 快捷方式 + `conireader://` 协议与 `.epub`/`.txt` 关联）；卸载仅清理程序文件，保留 `%LOCALAPPDATA%\ConiLibrary\shared` 用户数据。
  - **验证**：`makensis` 编译生成 `dist\ConiLibrary-V2.0-Setup.exe`（约 36 MB）；四种组件组合的静默安装未执行（会改动本机注册表与桌面快捷方式）。
- [x] **T-V2-11：升级根目录 `build.cmd` 构建菜单与 CI 参数**
  - **完成**：`build.cmd` 支持 `1..5` 目标参数并转交 `scripts/build-v2.ps1`（1=全部、2=Windows 完整 NSIS 安装包、3=Android 双 APK、4=仅图书馆、5=仅阅读器）；自动归集 `dist\staging\{common\assets,library,reader}` 供 NSIS 打包。
  - **验证**：`build.cmd 2` / `scripts/build-v2.ps1 -Choice 2` 非交互输出 `dist\ConiLibrary-V2.0-Setup.exe`；Android 目标 1/3 未验证（依赖 T-V2-12/13）。

- [x] **T-V2-12：拆分 Android Gradle 多模块工程 (`core-common` / `app-library` / `app-reader`)**
  - **完成**：`settings.gradle.kts` 改为 `:core-common`、`:app-library`、`:app-reader`；旧 `app/` 模块移除。`core-common`（Android Library，namespace `com.vplib.common`）承载共享 data/Room/parser/ui/state/uniFFI 绑定与 IPC 契约 `com.vplib.ipc.ReadingSyncContract`，并附 `CategoryRules`/models 资产与 Room schema；`app-library`（`com.conimade.conilibrary` v2.0.0）包含 `MainActivity`、3D 同步 UI 与 `FileProvider`；`app-reader`（`com.conimade.conireader` v2.0.0）包含新建 `ReaderActivity` 纯阅读入口（支持 `ACTION_OPEN_BOOK`/`ACTION_VIEW`/最近阅读）；原 21 个 Android 单元测试全部迁至 `core-common/src/test`（`:core-common:testDebugUnitTest` 通过）。
  - **验证**：`./gradlew :app-library:assembleDebug :app-reader:assembleDebug` 通过；Android 端未做真机/模拟器运行验证。
- [x] **T-V2-13：拆分 `vplib-ffi` 产物与 `scripts/` `cargo-ndk` 编译脚本**
  - **完成**：`vplib-ffi` 新增 Cargo features：`library = [dep:vplib-renderer, dep:vplib-scene, dep:vplib-sync, reader]`、`reader = [dep:vplib-reader]`、`default = [library, reader]`；`android_jni` 仅在 `library` feature 下编译，阅读器/材质函数按 feature 条件降级；重写 `scripts/build-rust.ps1`（`-Component library|reader|all`）与 `scripts/build-rust.sh` 分别输出 `app-library/.../libvplib_library.so` 与 `app-reader/.../libvplib_reader.so`；`MainActivity`/`LibrarySurfaceView` 加载 `vplib_library`，`ReaderActivity` 加载 `vplib_reader`；新增 `UserActivityNotifier` 使阅读器 UI 不再触发 `LibrarySurfaceView` 类初始化。
  - **验证**：`cargo check -p vplib-ffi --no-default-features --features reader` 与 `--features library` 通过；`scripts/build-rust.ps1 -Component all` 生成 `libvplib_library.so`（51.5 MB）与 `libvplib_reader.so`（45.1 MB）；`llvm-nm` 检查阅读器 .so 中 `vplib_scene`/`quinn` 符号为 0、JNI `Java_com_vplib_ui_library3d` 符号为 0，保留 25 个 UniFFI runtime 符号；图书馆 .so 含 scene/quinn 与 13 个 JNI 符号；两 APK 重新编译通过（阅读器 APK 体积仍约 79 MB，未达到“显著下降”预期，因 vplib-reader 仍链接 tokenizers/css 等依赖，待后续裁剪）。
- [x] **T-V2-14：实现 Android 跨 App `Intent` 唤起与 `FileProvider` 安全授权**
  - **完成**：`app-library` 配置 `FileProvider`（`com.conimade.conilibrary.fileprovider`，`res/xml/file_paths.xml` 暴露 `files/books/`）；`MainActivity` 点击书籍时通过 `ReadingSyncContract.ACTION_OPEN_BOOK` 拉起 `com.conimade.conireader`，携带 `FileProvider` Uri、`FLAG_GRANT_READ_URI_PERMISSION`、`ClipData`、`book_id`、`progress`、`book_title`；`ActivityNotFoundException` 时弹出降级对话框，可改用系统 `ACTION_VIEW` 选择器打开或取消；`ReaderActivity` 接收 Uri 后复制到本地 `BookContentStore` 并按同一 `book_id` 登记本地 Room 记录。
  - **验证**：`assembleDebug` 通过；未在双 APK 真机/模拟器环境点击验证。
- [x] **T-V2-15：实现 Android `ContentProvider` 进度与书签同步**
  - **完成**：定义签名权限 `com.conimade.permission.SYNC_READING_STATE`；`app-library` 新增 `ReadingStateProvider`（authority `com.conimade.conilibrary.provider`，路径 `/reading_progress`），通过 `BookDao.update` 写入进度/章节/偏移/状态并追加 sync_log，再 `notifyChange` 带 `book_id` 的 URI；`MainActivity` 注册 `ContentObserver`，收到变更后调用 `viewModel.applySyncResult(listOf(bookId))` 刷新 3D 书脊；`app-reader` 声明权限，并在翻页状态变化 700ms 防抖与 `onStop()` 时通过 `ContentResolver.update` 回写。
  - **验证**：`assembleDebug` 通过；未在真机/模拟器验证跨 App 实时刷新。

- [x] **T-V2-16：全链路端到端验证与文档同步更新**
  - **完成**：`README.md` 目录结构与构建目标说明更新为 V2.0（`core-common`/`app-library`/`app-reader`、`vplib-common`、`vplib-desktop-reader`、`installer/`、`docs/V2.0`）；`AGENTS.md` 导航索引将 `docs/V2.0/PRD.md` 与 `docs/V2.0/TECH_SPEC.md` 设为当前唯一真实来源，V1.1 文档标注为历史参考。
  - **验证**：Rust：`cargo test -p vplib-ffi -j 1` 20 项通过（V2.0 前序任务已跑过 `cargo test --workspace -j 1` 全绿）；Android：`:core-common:testDebugUnitTest` 全绿，`:app-library:assembleDebug :app-reader:assembleDebug` 通过；Windows 安装包此前已生成 `dist/ConiLibrary-V2.0-Setup.exe`。**未执行**的实机/带窗验证：NSIS 四种组件组合静默安装/卸载、Windows 双开窗口 500ms 丝带同步与唤起居中点击、Android 双 APK 真机/模拟器独立运行与跨包 Intent/ContentProvider 联动（环境无真机/模拟器且会改动本机安装与数据）。

- [x] **T-V2-17：Windows/Android 内置 `fonts/` 文津宋体并设为默认字体**
  - **完成**：Windows 构建脚本 `scripts/build-v2.ps1` 将仓库根 `fonts/*` 复制到 `dist/staging/common/assets/fonts/`，由既有 NSIS 递归打包 `common/assets`；`vplib-desktop` 与 `vplib-desktop-reader` 的 egui 字体安装优先加载 `common/assets/fonts/WenJinMinchoP{0,2,3}-Regular.ttf` 并把 P0 设为比例字体首选，缺失时回退系统 CJK 字体；`vplib-reader` 的 cosmic-text 默认 serif/sans 家族首选文津宋体，`vplib-renderer` 书脊栅格化优先查找内置 P0 字体；Android `core-common` 将根 `fonts` 加入共享 assets，Reader 内置字体列表首位新增默认“文津宋体”，Compose 通过 `Font(path, assetManager)` 加载三平面字体，两个 App 的主题与阅读页均默认使用文津宋体，并保留系统/导入字体选项及既有用户字体偏好。
  - **验证**：`cargo check --workspace`、`cargo test --workspace -j 2`；`./gradlew testDebugUnitTest`；`ReaderFontStoreSettingsTest` 校验三个字体资产随 APK 打包且默认字体 ID 为 `bundled:wenjin`。

- [x] **T-V2-18：修复 Android 打开 EPUB 提示“Rust 排版引擎未初始化”**
  - **完成**：`app-library` 与 `app-reader` 的 `jniLibs/arm64-v8a/` 均补齐 `libc++_shared.so`，并在 `scripts/build-rust.ps1` / `scripts/build-rust.sh` 构建后自动从 Android NDK sysroot 复制 `libc++_shared.so` 到对应 App 的 `jniLibs/<abi>/`，防止后续重新编译 `.so` 后再次遗漏；两个 App 的 `VplibRuntime` 均在真机成功初始化（`api_version=1.1.0`），EPUB 阅读入口正常。
  - **验证**：`./gradlew testDebugUnitTest`、`:app-library:assembleDebug`、`:app-reader:assembleDebug` 通过；APK 检查确认 `lib/arm64-v8a/libc++_shared.so` 已打包；在 GM1910 真机安装并启动两个 App，logcat 均输出 `VplibRuntime initialized api_version=1.1.0 callback=1`（ConiReader 为 `ConiReader initialized api_version=1.1.0 callback=1`），并验证 ConiReader 可打开 EPUB 样本。

- [x] **T-V2-19：Windows ConiReader 与 ConiLibrary 支持选择字体**
  - **完成**：ConiReader 阅读设置面板新增“阅读字体”下拉选择器，列出内置“文津宋体（内置）”及本机 Windows 已安装字体族；切换字体时按当前 `chapter_index + char_offset` 锚点重建 `TextMeasurer`/`Paginator` 重新分页，正文使用独立 egui 字体族渲染，工具栏/目录保持默认字体；选择写入 `reader_settings.json` 的可选 `font_family` 字段（`#[serde(default)]`，旧文件无损读取）。ConiLibrary 设置窗口新增“界面字体”选择器，选择写入 `window_state.json` 的可选 `ui_font_family` 字段并立即重装 egui 字体，保留既有窗口几何/全屏字段。两处均支持缺失/损坏字体自动回退内置文津宋体且不崩溃。
  - **验证**：`cargo check --workspace`、`cargo test --workspace -j 2` 全部通过；新增 `font_family_selection_persists_reflows_and_falls_back_for_missing_font` 与 `window_state` 兼容旧 JSON 测试通过。

- [x] **Android �Ķ�ҳȫ���������ײ�ϵͳ����Ŀ¼�������**
  - **���**��`ReaderContentScreen.kt` ���Ķ�ҳϵͳ�������� `statusBars()` ͳһΪ `systemBars()`�������Ķ�ҳĬ�����ض���״̬����ײ�������������м������Ŀ¼/�������ʱһ����ʾ��Ŀ¼�رպ�ͬ�����أ����ײ����� `navigationBarsPadding()` ��ֹ���������ڵ������棺`problems/20261230-android-reader-immersive-bottom-system-bar.md`��
  - **��֤**��`./gradlew :app-reader:testDebugUnitTest :core-common:testDebugUnitTest` ͨ����
---

- [x] **Android 阅读器全新打开时跳过前导空白页**
  - **完成情况**：在 `LibraryViewModel.loadReaderDocument` 中新增可读页判定与查找逻辑，若保存锚点对应的页面无可见文本/代码/表格/图片（如 EPUB spine 开头的空封面页/扉页），优先向后、其次向前跳转到第一个可读页面；已读出进度的书保持原位置不变。新增 3 项回归测试覆盖前导空白页跳过、已保存位置保留与末尾空白页回退。
  - **验收**：`.\gradlew.bat :core-common:testDebugUnitTest --tests "com.vplib.ui.library3d.LibraryViewModelTest"` 通过。报告见 `problems/20261231-android-reader-blank-leading-pages.md`。

---

## V2.1 极速冷启动与渐进式渲染管线优化（T-V21-01 ~ T-V21-10）

- [x] **T-V21-01：实现启动阶段微秒级性能探针 StartupProfiler**
  - **完成情况**：新增 `vplib-common/src/profiler.rs` 并在 `lib.rs` 导出 `StartupPhase` / `StartupProfiler` / `StartupReport`；全局 `AtomicBool` 零开销快速路径 + `OnceLock<Mutex<StartupProfiler>>`；支持 `T0`/`T1`/`T2`/`T3`/`T_IPC_ACTIVATE` 打点（同阶段首值保留、IPC 激活记录最新值），默认关闭，仅在 Debug 或 `VPLIB_PROFILE_STARTUP=1` / `--profile-startup` 时输出结构化耗时报告；提供 `format_lines()` / `print_report()`。
  - **验证**：`cargo test -p vplib-common --lib` 17 项通过，覆盖零开销关闭、环境变量/CLI 启用、多阶段差值与首个 IPC 时间戳语义。

- [x] **T-V21-02：vplib-renderer 单后端精准锁定与安全降级策略**
  - **完成情况**：在 `vplib-renderer/src/context.rs` 实现 `select_optimal_backends()`（Windows 锁定 `DX12`、Android 锁定 `VULKAN`、其他平台 `PRIMARY`）；`GpuContext::new()` 通过 `try_backend_attempts` 在目标设备 `request_adapter` 返回 `None` 时记录警告并回退 `PRIMARY` 重试一次，不 panic；导出至 `lib.rs`。
  - **验证**：`cargo test -p vplib-renderer --lib` 65 项通过，含后端计划与模拟空 Adapter 降级单测。

- [x] **T-V21-03：build.rs 着色器指纹生成与 DiskPipelineCache 原子持久化**
  - **完成情况**：`vplib-renderer/build.rs` 递归扫描渲染器及同级 `vplib-reader/shaders` 全部 `.wgsl`（含 `page_curl.wgsl`）并计算 BLAKE3，生成 `SHADER_FINGERPRINT` 与 `SHADER_FILE_COUNT`；`pipeline_cache.rs` 实现 `DiskPipelineCache`（后端/VendorID/DeviceID/驱动信息/指纹命名、独立 `cache/pipelines/` 目录、`VPLPIPE1` 封装+校验和、`.tmp -> sync_all -> rename`（Windows 覆盖采用 `.bak` 交换）、最多保留 3 个缓存文件、损坏文件自动剔除、不支持 PipelineCache 驱动自动跳过不崩溃）。
  - **验证**：`cargo test -p vplib-renderer --lib` 65 项通过，含原子写入回读、损坏缓存剔除、版本指纹失效与旧缓存裁剪测试。

- [x] **T-V21-04：fontdue 书脊图集后台光栅化与分帧流式上传（SpineAtlasStreamer）**
  - **完成情况**：新增 `vplib-renderer/src/atlas/spine_streamer.rs` 及导出；`SpineAtlasStreamer` 使用有界通道后台线程池按相机视锥体/距离优先级分批（每批 ≤ 8 本）光栅化书脊，主线程 `upload_pending` 通过 `queue.write_texture` 上传且单帧预算严格限制 ≤ 2MB，超出部分延后到下一帧。
  - **验证**：`cargo test -p vplib-renderer --lib` 通过，含大规模书单分批不阻塞主线程、2MB 上传预算硬上限及延迟余量单测。

- [x] **T-V21-05：Windows 端 ConiLibrary 原生窗口防白屏底色与首帧同步呈现**
  - **完成情况**：新增 `vplib-desktop/src/platform/win_background.rs`，在 `winit` 窗口创建后通过 Win32 `CreateSolidBrush` + `SetClassLongPtrW(GCLP_HBRBACKGROUND)` 注入暖木色背景刷并刷新客户区，消除初始化白闪；`main.rs` 接入 `StartupProfiler`（`T0` 进程入口、`T1` 窗口就绪、`T2` 首帧呈现并输出报告）。
  - **验证**：`cargo build --release -p vplib-desktop-lib` 通过；`cargo check --workspace`、`cargo test --workspace` 全绿；未执行人工 GUI 交互测量。

- [x] **T-V21-06：vplib-reader CPU 软光栅化渲染器（CpuSoftwareRenderer）**
  - **完成情况**：新增 `vplib-reader/src/render/cpu_fallback.rs`，复用 cosmic-text 排版输出与 `SwashCache`，支持 RGBA8888/BGRA8888 输出，可绘制背景色、文本与基础选区；提供 `render_plain_text` / 页面渲染计划接口与 `copy_into_u32`；与 GPU 排版共用避头尾引擎保证布局一致。
  - **验证**：`cargo test -p vplib-reader --lib render::` 11 项通过，含字形绘制、通道顺序交换、避头尾布局一致性与帧耗时预算单测。

- [x] **T-V21-07：ProgressiveRenderDriver 跨线程 Surface 移交与状态机热切换**
  - **完成情况**：新增 `vplib-reader/src/render/driver.rs`，实现 `ReaderRenderBackend`（`CpuFallback -> GpuActive`）、`ReadyGpuContext`、`WgpuReaderRenderer`、`ReaderGpuPipelines`（编译 `page_curl.wgsl`/`quad.wgsl` 与 glyphon 文本管线）及 `ProgressiveRenderDriver`；主线程创建 Instance + Surface，后台线程异步执行 adapter/device/管线初始化，失败保留 CPU 兜底；共享 `ReaderPageState` 在热切换时保持页面/选区状态。
  - **验证**：`cargo test -p vplib-reader --lib render::` 11 项通过；`cargo test --workspace` 全绿（`vplib-reader` 154 项）。

- [x] **T-V21-08：Windows 端 ConiReader（vplib-desktop-reader）零闪烁软硬切换集成**
  - **完成情况**：`Cargo.toml` 引入 `softbuffer`；新增 `soft_present.rs`，窗口创建后立即用 `CpuSoftwareRenderer` 渲染并通过 `softbuffer` 上屏首帧（BGRA/XRGB 小端）；随后初始化 `GpuHost`，GPU 首帧 `present()` 后在下一轮事件循环释放 softbuffer；`resumed` 中通过 `ReaderGpuPipelines::compile` 激活 `page_curl.wgsl` 翻页管线并保存 `PageCurlState`（默认 `Curl3D`）。
  - **验证**：`cargo build --release -p vplib-desktop-reader` 通过；`cargo test --workspace` 全绿；未执行真机人工耗时/视觉录屏测量。

- [x] **T-V21-09：Android 端 app-reader（vplib-ffi）渐进式渲染桥接**
  - **完成情况**：新增 `vplib-ffi/src/reader_ffi.rs`（reader feature 暴露 CPU 首帧 `render_cpu_reader_frame`、后台 GPU 初始化回调 `start_async_gpu_init`、状态桥 `ReaderProgressiveBridge`，Android 下通过 `ndk::NativeWindow` `lock`/`drop(auto unlockAndPost)` 写入首帧 RGBA 像素，并导出 JNI `nativeRenderCpuFrame` / `nativeBlitRgbaToSurface`）；新增 `app-reader/.../ReaderProgressiveBridge.kt`（`ReaderProgressiveSurfaceView` 优先 CPU 首帧，GPU 就绪后释放 Surface 给 wgpu）。
  - **验证**：`scripts/build-rust.ps1 -Component all` 成功重建双 `.so`（`llvm-nm` 确认两个 ReaderProgressiveBridge JNI 符号导出）；`build.cmd 3`（Android 双 APK debug）`BUILD SUCCESSFUL`；`cargo test -p vplib-ffi` 25 项通过。未执行 Android 真机/模拟器 Surface 占用实测。

- [x] **T-V21-10：实现 --prewarm 静默预热进程生命周期与命名管道秒切协议**
  - **完成情况**：`vplib-common/src/ipc.rs` 新增 `PREWARM_PIPE_NAME`、`IpcControlMessage::{PingPrewarm, ActivateBook, ShutdownPrewarm}` 编解码与 Windows 命名管道控制服务/客户端；`vplib-desktop-reader/src/main.rs` 支持 `--prewarm --parent-pid <PID>`，预热时隐藏窗口（`with_visible(false)` 且不调用显示），启动 60 秒空闲自毁与 5 秒父进程存活看门狗，收到 `ActivateBook` 后标记 `T_IPC_ACTIVATE`、显示窗口并加载目标 URI；`vplib-desktop/src/main.rs` 在驻留满 1.5 秒且无阅读器时后台拉起预热进程，`SceneAction::OpenBook` 优先经管道 `ActivateBook` 唤醒，失败则回收预热进程并冷启动，退出时 `ShutdownPrewarm` + 超时强制回收避免僵尸。
  - **验证**：`cargo test -p vplib-common --lib` 17 项通过（含 `control_messages_roundtrip...` 与命名管道 `ActivateBook` 往返 ≤ 50ms 单测）；`cargo test -p vplib-desktop-reader` 51 项通过（含预热参数解析、看门狗常量与进程存活检测）；`cargo test --workspace` 全绿；未执行双 GUI 进程人工端到端计时。
- [x] windows/android 点开软件，图书馆视图，每个书架头上应显示分类名
- [x] windows/android 书架视图，应该 让书架支持。无限制拖放，当前拖 到顶部就拖不了。拖到底部也拖不了。
  - **完成情况**：Android 端 `L2ShelfScreen.kt` 移除单指/双指平移的 `(zoom - 1) * 700` 边界夹紧，缩放时不再强制清零 `pan`，书架可无限制拖动；Windows 端 `vplib-desktop/src/main.rs` 在 L2 拖动中指针接近窗口边缘或触发 `CursorLeft` 时自动将指针回收到窗口中心并同步拖拽基准点，使书架可连续无限拖动。
  - **验证**：`cargo check --workspace` 通过；`cargo test -p vplib-desktop-lib --bin ConiLibrary ui::l2_shelf` 8 项通过；`./gradlew.bat :core-common:testDebugUnitTest` 通过。

- [x] windows/android 书架上的书可以随意拖拽摆放到新的书架,就跟现实当中的书架一样我可以把书从书架的。三格第二列拖到第一个第三列。
  - **完成情况**：两端 `books` 表新增可空同步字段 `shelf_slot`（0..29，按层优先 `tier * 5 + column`，NULL 为自动排版）：Android Room v1→v2 无损迁移（`ALTER TABLE books ADD COLUMN shelf_slot INTEGER`，导出 `2.json`）与 `SyncLogCodec` 22 字段编码；Windows `vplib-desktop` / `vplib-desktop-reader` rusqlite v2 同步字段、`vplib-sync::BookRecord.shelf_slot` 合并规则与两端 Field 映射。Android `L2ShelfScreen` 长按书脊拖拽到目标格并高亮，`LibraryViewModel.updateBookShelfSlot` 事务内写入/交换占用者并各自写 `sync_log`；`LibraryShelfLayout` 优先显式槽位。Windows `L2ShelfView` 书脊拖拽（区分单击抽书与 6px 拖拽阈值）、目标格高亮与 ghost 跟随；`WorkspaceController.move_book_to_slot` 校验槽位、占用者交换/回退首个空槽、递增 `sync_version`、写同步日志并刷新书架。
  - **验证**：`cargo check --workspace` 通过；`cargo test --workspace` 全绿（含 `vplib-scene` 显式槽位/越界回退测试与 `vplib-desktop` `move_book_to_slot` 交换、持久化、同步日志及非法槽位测试）；`./gradlew.bat testDebugUnitTest` 全绿（含 v1→v2 真实 SQLite 迁移保留数据、ViewModel 槽位交换写入与同步日志、`LibraryShelfLayout` 显式槽位/交换测试）。

- [x] windows/android 导入字体 , 名称没有正常显示。
  - **修复**：Android `ReaderFontStore` 持久化原始字体显示名并保留 Unicode/下划线，旧文件从文件名剥离 `_<8位hex>` 哈希后缀；Windows `vplib-desktop-reader` 新增 `platform/imported_fonts.rs` 原子存储导入字体，阅读设置字体列表展示系统字体与原始名称的导入字体并支持导入后自动选中。
  - **验证**：`./gradlew.bat :core-common:testDebugUnitTest --tests "com.vplib.data.parser.ReaderFontStoreSettingsTest"` 通过；`cargo test -p vplib-desktop-reader imported_fonts` 4 项通过；`cargo test -p vplib-desktop-reader font_family_selection` 通过；`cargo check -p vplib-desktop-reader -p vplib-common` 通过。

- [x] windows/android 导入字体可放到一个独立设置页。把现在的设置页做成多页面的设置。因为一页放不下，太拥挤了
  - **实现**：Windows 阅读器（vplib-desktop-reader）与 Android 阅读器（ReaderContentScreen）的阅读设置页改为「排版 / 字体 / 导入字体 / 代码」四个子页面切换；导入字体独立成页，原有全部控件与测试标记保持兼容。
  - **验证**：`cargo test -p vplib-desktop-reader` 55 项通过；`./gradlew.bat :core-common:testDebugUnitTest --tests com.vplib.ui.reader.ReaderContentScreenTest` 通过。

- [x] windows/android 书的侧封文字要紧凑一点。现在他们的间隔宽了。
  - **修复**：Windows plib-desktop/src/ui/l2_shelf.rs 竖排书脊标题改用 0.86em 紧凑行高，旋转英文标题增加轻微负字距；Android L2ShelfScreen.kt 收紧竖排标题/进度文字行高并给旋转标题加负 letterSpacing。
  - **验证**：cargo test -p vplib-desktop-lib l2_shelf 8 项通过；./gradlew.bat :core-common:compileDebugKotlin :core-common:testDebugUnitTest --tests "com.vplib.ui.library3d.*" 通过。
- [x] windows/android 字体支持 TTF、OTF、TTC、OTC
  - **实现**：Windows 导入字体白名单新增 `otc` 并更新文件对话框过滤器与界面提示；`vplib-reader` 系统字体目录扫描新增 `.otc`；Android `ReaderFontStore` 导入扩展名白名单新增 `otc` 并更新错误提示与阅读页说明文案。`ttcf` 集合魔数校验与系统/导入字体解析复用既有逻辑，兼容 TrueType/OpenType 单字体与 TTC/OTC 集合文件。
  - **验证**：`cargo test -p vplib-desktop-reader imported_fonts` 5 项通过（含 TTF/OTF/TTC/OTC 四种魔数导入与列表）；`./gradlew.bat :core-common:testDebugUnitTest --tests "com.vplib.data.parser.ReaderFontStoreSettingsTest"` 通过（含 `.otc` 文件列出与显示名测试）。
- [x] windows/android 字体导入支持批量导入，支持导入文件夹
  - **实现**：Windows plib-desktop-reader 新增 collect_font_files_in_folder / import_font_paths 递归扫描文件夹并批量导入 .ttf/.otf/.ttc/.otc，单个失败不中断批次且重复导入保持幂等；阅读设置“导入字体”页新增多选文件与选择文件夹两个入口及批量结果提示。Android ReaderFontStore 新增 importFonts 与 importFontTree（SAF 文档树递归扫描、逐文件容错），ReaderContentScreen 字体导入页改为多选文件与文件夹树两个选择入口并展示批量导入汇总。
  - **验证**：cargo test -p vplib-desktop-reader imported_fonts 6 项通过（含多文件+嵌套文件夹批量导入、忽略非字体文件、坏文件容错、幂等重复导入）；./gradlew.bat :core-common:testDebugUnitTest --tests "com.vplib.data.parser.ReaderFontStoreSettingsTest" 通过（含 SAF 字体目录树递归过滤排序与批量导入跳过无效字体）。
- [x] windows/android 图书导入支持批量导入，支持导入文件夹。
  - **实现**：Windows ConiLibrary 图书导入已具备多选文件与递归文件夹导入；补齐 ConiReader 独立阅读器 `pick_local_file` 为多选文件，新增 `pick_local_folder` 与 `collect_ebook_files_in_folder` 递归收集 EPUB/PDF/TXT，逐个登记/复制并隔离重复与失败项，完成后打开首本并提示批量结果。Android 图书库在 L1/L2 界面新增“导入文件夹”入口并接入 `LibraryViewModel.importFolder`，统一文件/文件夹导入结果汇总（导入数/重复数/不支持数/失败数）；Android ConiReader 独立阅读器补齐多选文件与 SAF 文件夹树导入并自动打开首本。
  - **验证**：`cargo test -p vplib-desktop-lib importer` 19 项通过（含递归文件夹导入 EPUB/PDF/TXT、50 本后台批量导入与大文件批次进度）；`cargo test -p vplib-desktop-reader` 58 项通过（含文件夹递归过滤排序测试）；`./gradlew.bat :core-common:testDebugUnitTest --tests "com.vplib.ui.library3d.LibraryScreenTest" --tests "com.vplib.data.parser.BookImporterTest"` 通过；`./gradlew.bat :app-reader:compileDebugKotlin :app-library:compileDebugKotlin` 通过。

## V2.2 阅读器外观系统（纸张底色 / 文字颜色 / 纸张纹路三向解耦）

- [x] **T-2201：定义 `ReaderAppearanceConfig` 三向解耦数据模型与预设常量**
  - **目标文件**：`rust-core/crates/vplib-common/src/config/appearance.rs`（及 `mod.rs` 导出）
  - **实现细节**：
    - 定义 `PaperTextureId` 枚举（`None`、`Cotton`、`Xuan`、`Laid`、`Linen`、`Kraft`）及序列化字符串映射。
    - 定义 `ReaderAppearanceConfig` 结构体，包含独立字段：`paper_color_preset`、`paper_color_hex`、`custom_paper_history`（最多 4 项 LRU）、`text_color_preset`、`text_color_hex`、`custom_text_history`（最多 4 项 LRU）、`paper_texture_id`、`texture_intensity`（`0.0..=1.0`）、`texture_scale`（`0.5..=2.0`）。
    - 提供 8 款内置纸张预设色板常量、7 款内置文字预设色板常量，以及 4 个快捷组合胶囊预设（默认象牙、古籍羊皮、护眼豆绿、夜间墨黑）。
  - **验收标准**：`cargo test -p vplib-common` 通过；缺失新字段的旧版 JSON 反序列化时自动回退至默认值（`#FBF9F5` + `#181818` + `Cotton` 0.35）。
  - **实现**：新增 `config::appearance` 模块并在 `config/mod.rs`、`lib.rs` 导出；实现 `PaperTextureId`（snake_case 序列化、`as_str`/`FromStr`/`parse_id`）、三向独立 `ReaderAppearanceConfig`（带 serde 缺省回退、强度/缩放钳制、历史色大写规范化与 4 格 LRU）、8 款纸张预设、7 款文字预设与 4 款快捷组合预设，并提供按 id 查询、预设应用与单维度更新方法。
  - **验证**：`cargo test -p vplib-common` 26 项通过（含默认值、旧 JSON 缺字段回退、纸纹字符串映射、两套色板与快捷组合、维度独立修改、LRU 历史与参数钳制、序列化往返）；`cargo check --workspace` 通过（仅存量无关警告）。

- [x] **T-2202：实现线性空间色彩转换、WCAG 对比度计算与语义派生色算法**
  - **目标文件**：`rust-core/crates/vplib-common/src/config/color_math.rs`
  - **实现细节**：
    - 实现 HEX 解析（支持 `#RRGGBB` 校验与容错）、sRGB ↔ 线性空间转换（`[f32; 3]`）及相对亮度（Relative Luminance）计算。
    - 实现 `wcag_contrast_ratio(paper_hex, text_hex) -> f32` 与 `suggest_readable_text_hex(paper_hex, text_hex) -> String`（保持文字色相与饱和度，二分搜索调整明度至对比度 ≥ 4.5）。
    - 实现 `ResolvedAppearancePalette` 派生结构：自动计算主/次文字色（`mix 0.50`）、分割线/引用框线色（`mix 0.22`）、以及适配深浅底色的批注高亮 RGBA。
  - **验收标准**：单元测试覆盖纯白/纯黑边界（对比度 21.0）、低对比度警告阈值（`< 3.0`）及一键亮度修复输出。
  - **实现**：新增 `config::color_math` 并在 `config/mod.rs` 导出；实现容错 HEX 解析与 `#RRGGBB` 规范化、sRGB/线性互转、相对亮度与 WCAG 对比度、`is_low_contrast`/`meets_wcag_aa`/`check_contrast` 报告、HSL 往返与 `suggest_readable_text_hex`（保持色相饱和度、16 步二分并针对 8-bit 量化回退校验至 `>= 4.5`）、`ResolvedAppearancePalette`（正文/页眉页脚 `mix 0.50`/分割线 `mix 0.22`/深浅纸批注高亮 RGBA `0.28` vs `0.22`/中缝阴影深纸衰减 `0.35`/浅深底色判定阈值 `0.18`）。
  - **验证**：`cargo test -p vplib-common` 36 项通过（含黑白对比度 21.0、`< 3.0` 低对比告警、一键修复保持色相并达 `>= 4.5`、非法 HEX 容错、线性 mix 派生色与深色纸高亮/中缝衰减）；`cargo check --workspace` 通过（仅存量无关警告）。

- [x] **T-2203：SQLite 配置表迁移与 `vplib-sync` 跨设备外观同步适配**
  - **目标文件**：`rust-core/crates/vplib-common/src/db/settings.rs`、`rust-core/crates/vplib-sync/src/sync_payload.rs`
  - **实现细节**：
    - 新增 `db::settings` 模块：`reader_preferences` 表幂等建表与 `ALTER TABLE ADD COLUMN` 增量迁移、旧 `theme_mode` 一次性映射、外观配置原子读写与 4 格 LRU 自定义色板更新方法。
    - 新增 `vplib-sync::sync_payload` 模块：`SyncPayload::Preferences` 携带 `ReaderAppearanceConfig`（含 `updated_at_ms`），支持 MessagePack 编解码与 LWW 合并（同时间戳确定性收敛）。
  - **实现**：`ensure_reader_preferences_schema`/`load_reader_appearance`/`save_reader_appearance`/`record_custom_paper_color`/`record_custom_text_color`；`merge_appearance_lww` 按 `updated_at_ms` 取新并在相等时用规范化 JSON 字典序收敛。
  - **验证**：`cargo test -p vplib-common -p vplib-sync` 全绿（vplib-common 40 项、vplib-sync 33 项，含双节点 SQLite 模拟同步 LWW 覆盖、同时间戳双向收敛、旧表 `theme_mode` 迁移幂等）；`cargo check --workspace` 通过（仅存量无关警告）。

- [x] **T-2204：实现周期性（Seamless）程序化纸纹高度场与切线微法线烘焙器**
  - **目标文件**：`rust-core/crates/vplib-reader/src/texture/paper_baker.rs`
  - **实现**：新增 `texture::paper_baker` 模块（512×512 RGBA8Unorm）：周期性梯度噪声、周期 Worley 与环绕贝塞尔植物纤维；为 Cotton/Xuan/Laid/Linen/Kraft 生成零均值高度（R）、切线微法线（G/B）、粗糙度（A）；版本化二进制缓存 `paper_tex_v1_<id>.bin`（魔数+版本+确定性种子+BLAKE3 校验，`.tmp -> fsync -> rename` 原子写入）；`load_or_bake_paper_texture` 优先读缓存。
  - **验证**：`cargo test -p vplib-reader texture::` 5 项通过（四边无缝梯度连续性、高度通道均值 127..129、None 中性贴图、缓存往返/损坏拒绝/种子不匹配拒绝/无残留临时文件、load_or_bake 缓存命中）；`cargo check --workspace` 通过（仅存量无关警告）。

- [x] **T-2205：构建 `PaperTextureManager` GPU 纹理缓存与 Uniform 绑定组**
  - **目标文件**：`rust-core/crates/vplib-reader/src/texture/gpu_paper.rs`
  - **实现**：新增 `PaperTextureManager`（Repeat 采样 + 线性三线性 Mipmap、CPU 2×2 盒滤波 Mip 链上传、最多 2 张活跃纹理 LRU 缓存与淘汰释放）；`#[repr(C)] PaperAppearanceUniform`（64 字节：线性纸色/字色/派生次文字色 + 强度/缩放/宽高比/深色纸标记），`update_uniform`/`update_appearance` 仅 `queue.write_buffer` 原地更新 64 字节。
  - **验证**：`cargo test -p vplib-reader texture::` 12 项通过（Uniform 64 字节布局与线性派生色、深色纸标记与非法宽高比回退、原地更新地址不变、LRU 保留最近 2 张并淘汰最旧、512 含 Mip 显存 ~1.33MB ≤ 4MB、Mip 盒滤波尺寸与均值）；`cargo check --workspace` 通过（仅存量无关警告）。

- [x] **T-2206：改造 `page_curl.wgsl` 与正文文本着色器实现物理级纸纹融合**
  - **目标文件**：`rust-core/crates/vplib-reader/shaders/page_curl.wgsl`、`rust-core/crates/vplib-reader/src/render_pass.rs`（实际路径）
  - **实现**：`page_curl.wgsl` 新增 group(1) 纸纹绑定与逻辑页面局部 UV（含 `texture_scale`/宽高比、双页左右独立平铺），零均值高度偏置、深色纸限幅、微法线扰动卷曲曲面法线；重写 `PAPER_WGSL` 为纸纹采样 + 零均值线性偏置 + 微法线光照 + 双页独立平铺与中缝阴影叠乘；`ReaderRenderPass` 接入 `PaperTextureManager`（页面与翻页管线共享绑定组）并新增 `set_appearance`；新增 `ReaderTheme::from_appearance` 同步 glyphon 文本色与批注高亮色。
  - **验证**：`cargo test -p vplib-reader render_pass::` 18 项通过（含 naga 校验 `PAGE_CURL_WGSL`/`PAPER_WGSL`、新外观→主题颜色/高亮 alpha、Uniform 64 字节）；`cargo check -p vplib-reader --tests` 通过（新代码无警告）。

- [x] **T-2207：暴露 `vplib-ffi`（UniFFI）与 `vplib-desktop-reader` 外观状态接口**
  - **目标文件**：`rust-core/crates/vplib-ffi/src/reader_api.rs`、`core-common/src/main/java/com/vplib/reader/ReaderAppearanceBridge.kt`
  - **实现**：新增 `reader_api` 模块与 UDL 契约（`ReaderAppearanceDto`、预设 DTO、对比度报告 DTO、`AppearanceChangedCallback`）；`VplibRuntime` 新增 `get/update/apply_remote_reader_appearance`、`paper/text/quick_*_presets`、`check_appearance_contrast`、`optimize_text_contrast`、`register/unregister_appearance_callback`（LWW 远端合并仅在采纳时派发回调）；Kotlin 新增 `ReaderAppearanceBridge` 封装上述接口与 ULong 回调句柄。
  - **验证**：`cargo build -p vplib-ffi --features reader` 通过；`cargo test -p vplib-ffi --features reader` 28 项通过；uniffi-bindgen 重新生成 `vplib.kt` 并核对方法名/`ULong` 回调句柄与 `ReaderAppearanceBridge.kt` 一致（未修改 gitignore 的生成文件）。

- [x] **T-2208：Windows 桌面端（`vplib-desktop-reader` / `egui`）外观设置面板实现**
  - **目标文件**：`rust-core/crates/vplib-desktop-reader/src/ui/appearance_panel.rs`
  - **实现**：新增 `appearance_panel` 模块（快捷组合胶囊栏、三标签切换、HSV 网格色盘 + 色相条 + HEX 输入 + 4 格历史、文字色页 `A` 预览与低对比告警/一键优化、纸纹 2×3 预览卡片与强度/大小滑块）；接入 `reader_hud` 新增“纸张与色彩”设置页，配置从 SQLite `reader_preferences` 读取并原子保存。
  - **验证**：`cargo check -p vplib-desktop-reader` 通过；`cargo test -p vplib-desktop-reader appearance_panel` 4 项通过（HSV 往返、三标签离屏绘制无 panic、低对比告警与修复达 AA、全部材质预览生成）。未进行窗口实操与帧率测量。

- [x] **T-2209：Android 移动端（`app-reader` / Jetpack Compose）外观设置面板实现**
  - **目标文件**：`app-reader/src/main/java/com/conimade/conireader/ui/settings/AppearanceBottomSheet.kt`
  - **实现**：半屏底部抽屉（上方保留 56% 实时预览区）、快捷组合胶囊栏、纸张/文字/纸纹三标签、预设色块与 A 字预览、HSV 滑杆 + HEX 取色弹窗与 4 格历史、6 种程序化纸纹微距预览网格、强度/大小滑块、WCAG 低对比提示条与一键优化；`AppearanceStore` 负责 SharedPreferences JSON 持久化、`ReaderAppearanceBridge` 推送及 `ConiLibrary` 跳转 Intent 外观参数读写。
  - **验证**：`./gradlew :app-reader:assembleDebug` 构建通过。未在真机/模拟器检查暗黑、横屏双页布局。

- [x] **T-2210：全链路回归测试与 V2.2 版本文档归档**
  - **目标文件**：`rust-core/crates/vplib-ffi/tests/reader_appearance_test.rs`、`docs/v2.2/PRD.md`、`docs/v2.2/TECH_SPEC.md`
  - **实现**：新增 5 项端到端集成测试（三向独立切换与 4 格 LRU 历史、SQLite 重启持久化、低对比度检测与 AA 修复/ReaderTheme 同步、5 种纸纹离线缓存生成复用、同步 MessagePack 往返与 LWW 合并）；PRD 验收项勾选并追加 V2.2.0 归档记录，TECH_SPEC 追加实现归档表；版本号更新至 `v2.2.0`（Android `app-reader`/`app-library` versionName、桌面端 `Cargo.toml`、NSIS `APP_VERSION`、`scripts/build-v2.ps1`、README）。
  - **验证**：`cargo test -p vplib-ffi --test reader_appearance_test` 5 项通过；`build.cmd 2 -CheckOnly` 实际执行完整 Windows 构建成功（release 编译 + `dist/ConiLibrary-V2.0-Setup.exe` 生成，退出码 0）。

- [x] **Android Reader 打开书籍提示“Rust 排版引擎未初始化”**
  - **根因**：V2.2 新增外观 FFI 后，jniLibs 中的 libvplib_reader.so / libvplib_library.so 未随 UDL 重建，JNA 加载时缺少 UniFFI 符号导致 runtime 为 null。
  - **修复**：重新执行 scripts/build-rust.ps1 -Component all 生成 arm64-v8a 原生库并重新打包 APK。
  - **验证**：./gradlew :app-reader:assembleDebug :app-library:assembleDebug 通过；GM1910 真机 ConiReader 点击最近阅读书籍正常进入正文页，ConiLibrary 启动日志 runtime 初始化成功。详见 problems/20270101-android-reader-engine-not-initialized-stale-so.md。
- [x] **Android Library 首页 L1 图书馆书架顶不显示（不可读）分类名**
  - **根因**：分类铭牌已烘焙并绘制，但宽度按书架 AABB 推导（约 2.2–3.1m）、高度再由文字宽高比除回（约 0.6–0.8m），竖直牌面又被 58° 俯视相机按 cos58°≈0.53 压扁，手机概览下文字仅约 5–7px 高，肉眼不可读。
  - **修复**：`l1_labels.rs` 将书架铭牌放大到统一上限（宽 8.0m / 高 2.4m，按文字宽高比自适应），并沿固定俯视相机 up 轴后仰，使牌面垂直于默认概览视线，消除纵向透视压缩；同步重建 Android `libvplib_library.so` 与 Debug APK。
  - **验证**：`cargo check --workspace` 与 `cargo test --workspace` 全绿；`scripts/build-rust.ps1 -Component library` 与 `./gradlew :app-library:assembleDebug` 成功；GM1910 真机启动 ConiLibrary 日志显示 `L1 shelf category labels ready: shelves=21 vertices=198`，截图确认 21 个分类名清晰可读。详见 problems/20270101-android-l1-shelf-category-labels-unreadable.md。

- [x] **Windows Library app / Reader app 软件没有 icon**
  - **根因**：两个桌面端二进制均未嵌入 Windows ICON 资源，也未给 winit 窗口设置图标；NSIS 快捷方式与协议/文件关联均引用 exe 图标索引 0，因此桌面、任务栏与标题栏只能显示系统默认空白图标。
  - **修复**：依据 Android 端书架/展开书本视觉生成多尺寸 `.ico` 与 256px `.png`（`rust-core/assets/icons/`），用 `rc.exe` 预编译 `.res` 并通过两个 crate 的 `build.rs` 在 Windows 目标链接进 `ConiLibrary.exe` / `ConiReader.exe`；同时在 `build_window_attributes` 中通过 `with_window_icon` 显式设置窗口/任务栏图标。
  - **验证**：`cargo check --workspace --offline` 与 `cargo build -p vplib-desktop-lib -p vplib-desktop-reader --offline` 通过；`ExtractIconEx` 确认两个 exe 均成功提取大/小图标句柄。详见 problems/20270101-windows-desktop-app-icons.md。

- [x] **Android Library app 书架页面书脊不再显示阅读进度**
  - **问题**：L2 书架书脊底部竖排绘制了 `0%~100%` 进度小字，无障碍描述也带进度。
  - **修复**：`ShelfSpine` 移除进度百分比文字与无障碍进度字段，保留标题与书签丝带；Windows 端核查本就不显示进度。详见 problems/20270101-android-shelf-spine-hide-progress.md。

- [x] **Windows Library app 导入文件夹阶段实时反馈扫描进度**
  - **问题**：文件夹导入在 `expand_inputs`/`collect_directory` 递归遍历期间不发出任何事件，大批量或慢速目录扫描时 UI 长时间停留在静态提示，随后才出现总数与导入进度。
  - **修复**：`ImportEvent` 新增 `ScanProgress { scanned_dirs, found_candidates }`，由 `ScanTracker` 在遍历目录树时立即发出初始心跳并按 100ms / 32 个目录节流持续上报，扫描结束再发最终统计后才发 `Started { total }`；桌面 UI 将心跳渲染为「正在扫描文件夹：已检查 N 个文件夹 · 发现 M 项可导入…」。详见 problems/20270101-windows-folder-import-scan-progress.md。

- [x] **Android Library app 导入文件夹阶段流式实时反馈扫描与导入进度**
  - **问题**：SAF 文件夹导入在递归扫描目录树和逐本导入期间没有任何进度回调，状态栏长期停留在静态「正在扫描文件夹…」，大批量文件夹体感卡死。
  - **修复**：BookImporter 新增 ImportProgress.Scanning/Importing 回调，目录遍历进入每个目录及发现候选项时实时上报，逐本导入时上报当前书名与已处理/总数/导入/跳过/失败统计；LibraryViewModel 将回调实时格式化为状态栏文案。详见 problems/20270101-android-folder-import-scan-progress.md。