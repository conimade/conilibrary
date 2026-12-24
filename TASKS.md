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
  - **实现要求**：使用 `cargo-ndk` 编译 `arm64-v8a` 目标（项目现阶段仅支持 ARMv8 / arm64-v8a，不再构建 `armeabi-v7a`），自动将生成的 `librust_core.so` 复制到 `app/src/main/jniLibs/` 对应架构目录，并检查 `.so` 体积是否超出 10MB 预警阈值。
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

- [ ] **T08：构建 L1 图书馆全局俯视空间拓扑与 AABB 碰撞体**
  - **前置依赖**：T05
  - **目标路径**：`rust-core/crates/vplib-scene/src/topology.rs`、`rust-core/crates/vplib-scene/src/aabb.rs`
  - **实现要求**：生成 L1 空间布局坐标：中央「常用书架」环形区、外围 21 分类书架群（按 A~E 五大色区排布）、底部「入口 & 服务台」、右侧「阅读区」；为每个书架组与地标构建三维 `AABB` 包围盒。
  - **验收标准（DoD）**：单元测试验证 21 个分类均分配到合法不重叠的书架组坐标，AABB 射线求交算法精确命中目标。

- [ ] **T09：实现 L1 俯视相机控制器（缩放、惯性平移、视角重置）**
  - **前置依赖**：T08
  - **目标路径**：`rust-core/crates/vplib-scene/src/l1_camera.rs`
  - **实现要求**：实现固定倾角俯视投影矩阵计算；支持单指阻尼惯性平移、双指捏合缩放（限制最小/最大视距边界）及一键复位指北视角。
  - **验收标准（DoD）**：单元测试验证连续边界外拖拽与极端缩放操作时，相机视点始终被钳制在合法馆区范围内。

- [ ] **T10：实现 L1 俯视图低多边形馆体与书架方阵渲染**
  - **前置依赖**：T07, T08, T09
  - **目标路径**：`rust-core/crates/vplib-renderer/src/l1_pass.rs`、`rust-core/crates/vplib-renderer/shaders/l1_overview.wgsl`
  - **实现要求**：编写 L1 俯视着色器，渲染木地板网格、五大分区色系书架顶面、中央「常用书架」圆形台、底部「服务台」及点击高亮描边效果。
  - **验收标准（DoD）**：在 Android 设备上清晰渲染出完整 L1 俯视图书馆全景，点击任意书架组或服务台有高亮视觉反馈。

- [ ] **T11：实现 L1 ↔ L2 ↔ L3 统一空间转场状态机**
  - **前置依赖**：T09, T10
  - **目标路径**：`rust-core/crates/vplib-scene/src/transition.rs`
  - **实现要求**：实现统一场景状态机 `OverviewL1 -> FlyingToShelf -> ShelfViewL2 -> BookPulledOut -> OpeningBook -> ReadingL3`；支持点击书架组飞入 L2，以及选中书脊后旋转展开书页平滑进入 L3 阅读模式，退出时反向收起回 L2。
  - **验收标准（DoD）**：单元测试验证全链路状态流转合法性，插值时间 `t=1.0` 时相机位置与目标对齐误差 `< 0.001`。

---

## 阶段四：L2 书架、GPU Instancing 书脊与动态文字图集（M2-Part2）

- [ ] **T12：构建 L2 木质书架网格与书脊几何体生成器**
  - **前置依赖**：T07
  - **目标路径**：`rust-core/crates/vplib-renderer/src/mesh.rs`
  - **实现要求**：程序化生成暖木色书架框架（5列×6层隔板与背板）及带微倒角边缘的单位书脊立方体 Mesh（含法线与 UV 坐标）。
  - **验收标准（DoD）**：单元测试验证生成网格的顶点法线归一化且无退化三角形。

- [ ] **T13：实现书脊 GPU Instancing 批量渲染管线**
  - **前置依赖**：T11, T12
  - **目标路径**：`rust-core/crates/vplib-renderer/src/instancing.rs`、`rust-core/crates/vplib-renderer/shaders/book_spine.wgsl`
  - **实现要求**：定义每实例数据结构 `SpineInstanceRaw`（世界矩阵、宽/高/厚缩放、21分类颜色 RGBA、图集 UV 偏移、状态位掩码：在读红金丝带/已读微光/搜索高亮闪烁）；实现视锥剔除与单次 `draw_indexed` 批量绘制。
  - **验收标准（DoD）**：注入 5,000 册模拟书籍数据，渲染帧 DrawCall 数量 `< 15`，中端设备帧率稳定 `≥ 50fps`。

- [ ] **T14：实现动态中文书脊纹理图集（Dynamic Spine Atlas）与 LRU 缓存**
  - **前置依赖**：T13
  - **目标路径**：`rust-core/crates/vplib-renderer/src/atlas.rs`
  - **实现要求**：集成 `fontdue` 加载系统/轻量中文字体，在 Rust 后台线程池按需光栅化当前可见 2~3 组书架的书名与作者；使用货架装箱算法写入 `2048×2048` 纹理图集，结合 LRU 队列淘汰不可见书架区块。
  - **验收标准（DoD）**：单元测试模拟连续切换 30 组不同中文书架，图集内存零泄漏且无文字错乱/越界。

- [ ] **T15：实现 L2 书架左右滑动、O(1) 书脊拾取与抽书动画**
  - **前置依赖**：T13, T14
  - **目标路径**：`rust-core/crates/vplib-scene/src/l2_shelf.rs`
  - **实现要求**：支持 L2 视图下水平滑动切换同区相邻书架；实现基于书脊累积宽度的 O(1) 二分查找拾取；命中书脊后执行 250ms 抽出 40% 书身 + 微仰角动画，并回调 `on_book_selected(book_id)`。
  - **验收标准（DoD）**：单元测试验证混排不同厚度书脊（18mm~55mm）时的点击拾取准确率 100%。

---

## 阶段五：本地书库管理、21 大分类与服务台检索（M3）

- [ ] **T16：构建 Room 数据库 Schema、Dao 与无损迁移基座**
  - **前置依赖**：T01, T04
  - **目标路径**：`app/src/main/java/com/vplib/data/db/{AppDatabase.kt,Entities.kt,Daos.kt,Migrations.kt}`
  - **实现要求**：建表 `books`（含 `progress`, `chapter_index`, `char_offset`）、`bookmarks`、`notes`（含 `chapter_index`, `start_char_offset`, `end_char_offset`, `style_type`）、`devices`、`sync_log`；严格禁用 `fallbackToDestructiveMigration()`；所有删除操作强制走 `is_deleted = 1` 软删除与 `tombstone` 日志。
  - **验收标准（DoD）**：使用内存数据库编写单元测试，验证增删改操作均同步生成正确的 `MessagePack` 增量日志。

- [ ] **T17：实现 21 大图书分类自动归类规则引擎**
  - **前置依赖**：T16
  - **目标路径**：`app/src/main/java/com/vplib/data/parser/CategoryClassifier.kt`、`app/src/main/assets/category_rules.json`
  - **实现要求**：内置全部 21 个标准分类及 A~E 分区色值映射；编写基于书名/作者/出版社/简介关键词权重与中图法前缀的自动分类器，未知书籍默认归入「文学与小说」或「生活与休闲」并支持手动调整。
  - **验收标准（DoD）**：单元测试提供 21 组典型书目样例，21 个分类命中准确率 100%。

- [ ] **T18：实现电子书批量导入（SAF）、元数据解析与 BLAKE3 去重**
  - **前置依赖**：T16, T17
  - **目标路径**：`app/src/main/java/com/vplib/data/parser/{BookImporter.kt,EpubMetaParser.kt,PdfMetaParser.kt,TxtMetaParser.kt}`
  - **实现要求**：支持 Android SAF 选单文件/多文件/文件夹递归扫描；流式计算 `BLAKE3` 哈希去重；提取书名、作者、封面缩略图（原子写入本地封面目录）、页数，并映射书脊视觉厚度（18~55mm）与空余书架槽位。
  - **验收标准（DoD）**：后台协程导入 50 本混合格式电子书无主线程卡顿，重复导入同一文件自动跳过。

- [ ] **T19：开发「服务台」全局检索与「图书分类索引」Compose UI**
  - **前置依赖**：T05, T11, T18
  - **目标路径**：`app/src/main/java/com/vplib/ui/library3d/{LibraryScreen.kt,ServiceDeskDialog.kt,CategoryIndexSheet.kt}`
  - **实现要求**：响应 Rust `on_landmark_clicked` 回调：点击「服务台」弹出搜索浮层（支持按书名/作者/ISBN/笔记检索），点击搜索结果触发 `navigate_to_shelf` 飞入定位；实现右下角「图书分类索引」卡片与 21 类藏书统计抽屉；同步维护中央「常用书架」列表。
  - **验收标准（DoD）**：Compose UI 测试验证搜索框输入防抖、分类筛选及与 Rust 导航回调的完整交互。

- [ ] **T20：开发 3D 抽书后的「书籍详情与分类调整」底部浮层**
  - **前置依赖**：T15, T18, T19
  - **目标路径**：`app/src/main/java/com/vplib/ui/library3d/BookDetailBottomSheet.kt`
  - **实现要求**：响应 Rust `on_book_selected(book_id)` 回调弹出详情卡片，展示封面、书名、作者、当前阅读进度、所在 21 分类标签；提供「开始阅读」按钮（触发 `open_book_in_reader` 进入 L3）、开关「置顶到常用书架」及「更改分类」。
  - **验收标准（DoD）**：更改书籍分类后，3D 书架对应旧槽位清空、新分类书架立即出现对应色系书脊。

---

## 阶段六：微信读书/多看级 Rust + wgpu 自研阅读内核（M4 · `vplib-reader`）

- [ ] **T21：实现 EPUB 容器解包与语义清洗管线（Semantic Sanitizer）**
  - **前置依赖**：T02, T05
  - **目标路径**：`rust-core/crates/vplib-reader/src/{epub_loader.rs,sanitizer.rs,txt_loader.rs}`
  - **实现要求**：
    1. 使用 `zip` + `roxmltree` 解析 EPUB `container.xml`、`content.opf` 与 `toc.ncx` 目录树；同时支持 TXT 自动编码识别（UTF-8/GBK）与正则章节切分。
    2. 使用 `html5ever` + `lightningcss` 将章节 XHTML 清洗为轻量语义块树 `Vec<SemanticBlock>`（仅保留标题、正文段落、引用、代码块、插图、分割线及粗体/斜体/首行缩进白名单样式），剥离原书硬编码背景与文字颜色以便主题接管。
  - **验收标准（DoD）**：单元测试解析含复杂内联样式的 EPUB3 样书，输出干净的语义块树且全局字符偏移量（`char_offset`）连续单调递增。

- [ ] **T22：实现中文专业排版引擎（避头尾法则）与异步双队列分页器**
  - **前置依赖**：T21
  - **目标路径**：`rust-core/crates/vplib-reader/src/{layout.rs,cjk_rules.rs,paginator.rs}`
  - **实现要求**：
    1. 集成 `cosmic-text` 优先加载系统字体（`/system/fonts/`），实现中英文混排自动 1/4 空格呼吸感、行首/行尾中文避头尾法则及连续全角标点挤压对齐。
    2. 实现后台双队列分页器：打开书籍时高优队列优先计算当前章及前后各 1 章（`< 30ms`），低优线程池静默计算全书页数；字号/行距变更时锚定当前段落 `char_offset` 重新定位，确保阅读位置零漂移。
  - **验收标准（DoD）**：加载 10MB 长篇小说首屏分页耗时 `< 50ms`；单元测试验证行首绝不出现禁则标点，连续切换字号后当前页首字偏移量一致。

- [ ] **T23：实现 `glyphon` 文本渲染管线与 `page_curl.wgsl` 物理级 3D 仿真翻页**
  - **前置依赖**：T07, T11, T22
  - **目标路径**：`rust-core/crates/vplib-reader/src/{render_pass.rs,pdf_bridge.rs}`、`rust-core/crates/vplib-reader/shaders/page_curl.wgsl`
  - **实现要求**：
    1. 集成 `glyphon` 渲染纸张纹理背景（羊皮纸/护眼绿/纯黑夜间）、荧光笔高亮矩形、划线波浪线、插图及页眉页脚状态栏；同时支持通过 JNI 接收 Android 原生 `PdfRenderer` 光栅化单页纹理。
    2. 编写 `page_curl.wgsl` 离屏双纹理（`TexCurrent` / `TexNext`）圆柱体卷曲映射与动态投影着色器，支持仿真 3D 卷曲翻页、平滑覆盖与上下滚动三种模式。
  - **验收标准（DoD）**：真机拖动仿真翻页帧率稳定 `≥ 60fps`，支持羊皮纸与纯黑夜间主题无缝切换。

- [ ] **T24：实现长按划词状态机、水滴光标与跨字号笔记持久化**
  - **前置依赖**：T22, T23
  - **目标路径**：`rust-core/crates/vplib-reader/src/selection.rs`、`app/src/main/java/com/vplib/ui/reader/ReaderOverlayUi.kt`
  - **实现要求**：
    1. 在 Rust 侧构建每页行级 `GlyphHitBox` 空间索引，实现触控状态机：`Idle -> LongPressWordSelected -> DraggingHandle -> MenuActive`，渲染选中高亮底色与左右水滴拖动手柄。
    2. 选中后通过 UniFFI `on_text_selected` 回调 Kotlin Compose 弹出悬浮工具条（复制 / 荧光划线 / 波浪线 / 写想法 / 查词），并将 `(chapter_index, start_char_offset, end_char_offset)` 存入 Room `notes` 表。
  - **验收标准（DoD）**：划线并添加批注后，调整字号重新分页，原划线与波浪线仍 100% 精准覆盖在对应文字下方。

- [ ] **T25：打通退出 L3 阅读 -> Room 增量日志 -> 3D 书脊丝带实时刷新闭环**
  - **前置依赖**：T16, T20, T24
  - **目标路径**：`app/src/main/java/com/vplib/ui/library3d/LibraryViewModel.kt`
  - **实现要求**：退出 L3 阅读模式时（收起书页动画返回 L2 书架），事务写入最新 `progress`、`chapter_index`、`char_offset`、`status`（`READING`/`FINISHED`）及 `sync_log`；调用 `apply_incremental_sync` 刷新目标书脊红/金书签丝带，并将该书置顶至中央「常用书架」。
  - **验收标准（DoD）**：端到端验证“L2 抽书 -> 同 Surface 展开进入 L3 翻页划线 -> 收起返回 L2 书架丝带立即出现且常用书架更新”。

---

## 阶段七：多设备服务发现与局域网同步（M5）

- [ ] **T26：实现 mDNS/DNS-SD 局域网服务注册与自动发现**
  - **前置依赖**：T02, T05
  - **目标路径**：`rust-core/crates/vplib-sync/src/discovery.rs`、`app/src/main/java/com/vplib/sync/MulticastLockManager.kt`
  - **实现要求**：在 Rust 侧使用 `mdns-sd` 注册并监听 `_vplib._tcp.local.` 服务（TXT 携带 `deviceId`、`deviceName`、`deviceType`、`port`、`certFp`）；Android 宿主侧在进入同步页或开启后台发现时安全申请/释放 `WifiManager.MulticastLock`。
  - **验收标准（DoD）**：同一局域网内两台设备启动后 3 秒内互相发现并返回在线设备列表。

- [ ] **T27：实现 UDP 广播兜底发现与扫码/手动 IP 直连解析**
  - **前置依赖**：T26
  - **目标路径**：`rust-core/crates/vplib-sync/src/udp_fallback.rs`
  - **实现要求**：在端口 `47890` 实现轻量 UDP 局域网广播心跳探测（应对部分路由器屏蔽 mDNS 组播的情况），并支持解析包含 `IP:Port + certFp + pairCode` 的二维码配对字符串。
  - **验收标准（DoD）**：模拟禁用了 mDNS 的局域网环境，通过 UDP 广播或二维码载荷在 2 秒内成功建立对端节点信息。

- [ ] **T28：实现自签名证书生成、6 位配对码鉴权与 TLS 证书固定（Pinning）**
  - **前置依赖**：T04, T26
  - **目标路径**：`rust-core/crates/vplib-sync/src/security.rs`
  - **实现要求**：首次启动使用 `rcgen` 生成 ECDSA P-256 自签名证书，通过 `atomic_fs` 安全持久化至应用私有密钥目录；实现首次配对 6 位动态验证码握手协议，配对成功后将对端 `cert_fp` 写入 `devices` 表（`trusted = 1`），拒绝所有未信任连接。
  - **验收标准（DoD）**：单元测试验证伪造证书或错误配对码的连接请求被 TLS 握手层直接拒绝。

- [ ] **T29：实现 QUIC 多路复用连接与 MessagePack 增量日志传输（Stream 0）**
  - **前置依赖**：T28
  - **目标路径**：`rust-core/crates/vplib-sync/src/quic_control.rs`
  - **实现要求**：基于 `quinn` 建立 QUIC 服务端与客户端；在最高优先级的 **Stream 0** 上实现双向控制协议：握手交换设备版本向量（Version Vector）-> 拉取增量 `sync_log` -> 传输 `MessagePack` 编码的元数据、阅读进度（`char_offset`）与划线笔记变更。
  - **验收标准（DoD）**：集成测试验证双节点连接后 1 秒内完成 500 条增量日志的序列化双向同步。

- [ ] **T30：实现电子书文件 2MB 分块传输、BLAKE3 校验与断点续传（Stream 1..N）**
  - **前置依赖**：T04, T29
  - **目标路径**：`rust-core/crates/vplib-sync/src/file_transfer.rs`
  - **实现要求**：在低优先级并发数据流 **Stream 1..N** 上按 2MB 切片传输电子书原文件；每块携带块序号与 `BLAKE3` 校验和，接收端写入 `.part.tmp` 临时文件并记录已确认偏移量，断网重连后从断点续传，全量校验通过后原子重命名入库。
  - **验收标准（DoD）**：模拟传输 60MB PDF 在 50% 处强制断开网络，恢复后从 50% 继续传输且最终文件哈希完全一致。

- [ ] **T31：实现增量冲突合并引擎（零丢失策略）**
  - **前置依赖**：T16, T29, T30
  - **目标路径**：`rust-core/crates/vplib-sync/src/merge_engine.rs`
  - **实现要求**：实现确定性冲突合并：`notes` 与 `bookmarks` 按 UUID 取并集（尊重 `tombstone` 删除标记）；阅读进度按配置取 `max(progress)` / 最新 `last_read_time` 或生成 `SyncConflictDto` 交由用户裁决；同书名不同 `content_hash` 自动重命名保留双副本。
  - **验收标准（DoD）**：单元测试覆盖“双端离线修改同一本书进度 + 新增不同划线 + 删除旧书签”复合冲突场景，零数据丢失。

- [ ] **T32：开发「附近设备与多端同步」Compose UI 面板及 3D 局部刷新**
  - **前置依赖**：T27, T31
  - **目标路径**：`app/src/main/java/com/vplib/ui/sync/{SyncPanelSheet.kt,PairingDialog.kt,ConflictResolveDialog.kt}`
  - **实现要求**：开发顶部设备角标与同步抽屉，展示附近在线设备、配对码输入/扫码、同步策略切换（全量同步 / 仅元数据与进度 / 手动选书）、实时传输进度条及冲突裁决弹窗；同步完成后调用 `apply_incremental_sync` 局部刷新受影响的 3D 书架。
  - **验收标准（DoD）**：两台设备实测同步一本新书、阅读进度与划线笔记，接收端无需重启即可在 3D 书架看到新增书脊且打开阅读器看到同步划线。

---

## 阶段八：画质分级、节能与发布压测（M6）

- [ ] **T33：实现三档画质自适应与静止按需降频节能策略**
  - **前置依赖**：T13, T14, T23
  - **目标路径**：`rust-core/crates/vplib-renderer/src/quality.rs`
  - **实现要求**：实现「极致档（1.0x 分辨率 / 4x MSAA）」、「均衡档（1.0x / 2x MSAA）」、「省电兼容档（0.75x / 关闭 MSAA / 1024 图集）」动态切换；当相机静止或阅读页无翻页拖拽动画时，渲染循环自动降频至 10fps 以降低待机发热与耗电。
  - **验收标准（DoD）**：切换画质档位实时生效无黑屏，静止阅读状态下 GPU 占用率显著下降。

- [ ] **T34：编写 5,000 册大书库与百万字长篇阅读性能压测脚本**
  - **前置依赖**：T32, T33
  - **目标路径**：`scripts/release-check.sh`、`rust-core/crates/vplib-scene/benches/library_bench.rs`
  - **实现要求**：编写压测用例注入 5,000 册模拟书籍数据与 10MB 级长篇小说，验证冷启动进入 L1 场景耗时 `≤ 2.5s`、开书首屏分页 `≤ 150ms`、Release `.so` 体积 `≤ 10MB` 及全套 Room Migration 无损测试通过。
  - **验收标准（DoD）**：运行 `scripts/release-check.sh` 全部检查项输出 `[PASS]`，生成签名可安装的 Release APK。
