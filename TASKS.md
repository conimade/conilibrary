# 虚拟3D个人图书馆 App（V1.1）— AI Agent 超细粒度开发任务清单

> **Agent 全局执行协议（必读）**
> 1. **最高宪章**：开始任何操作前必须遵守根目录 `AGENTS.md` 中的《用户数据绝对安全规范》与《变更前强制确认机制》。
> 2. **原子化节奏**：每次仅领取并完成 **1 个 `[ ]` 任务**。单次变更严格限制在该任务指定的目标路径内，严禁顺手重构无关文件。
> 3. **验证门禁**：编码完成后必须执行对应的检验命令（Rust 侧 `cargo check/test` 或 Android 侧 `./gradlew testDebugUnitTest`），全部通过后再将该任务勾选为 `[x]`。
> 4. **已完成任务**：已勾选（`[x]`）的任务已移至 [`archives/complete_tasks.md`](archives/complete_tasks.md) 归档。

---

## 阶段十四：语法高亮增强与交互体验升级（`vplib-reader`）

---

---

## 阶段十一：真机测试暴露的未实现功能（待开发）

> 说明：以下任务来自 `TESTS_TASKS.md` 全量原子真机测试任务（TET 开头）与真机测试/代码核查。此前部分任务虽已勾选，但 Android 真机链路实际为桩实现或仅完成 UI 占位；必须逐项实现并通过对应真机用例后再勾选。所有开发必须遵守 `AGENTS.md` 数据安全规范，测试书库一律使用隔离目录/独立数据库，禁止读写用户真实书库或清空应用数据。

- [ ] **T47：隔离测试书库/导入通道（支撑 L1/L2/L3 全链路真机测试）**
  - **前置依赖**：T01, T04, T14
  - **目标路径**：`app/src/main/java/com/vplib/data/parser/`、`app/src/main/java/com/vplib/data/db/`、`app/src/main/java/com/vplib/ui/library3d/`、`tests/device/Run-RealDeviceTests.ps1`
  - **实现要求**：提供不触碰用户真实数据的隔离测试书库机制（独立 DB 文件/应用私有测试目录，或在应用内提供显式导入入口并允许测试指定隔离输出路径），包含 EPUB/TXT/PDF 样例书与初始阅读进度；真机测试启动时自动/显式装载该隔离书库，使书架与书脊有真实数据。
  - **验收标准（DoD）**：真机 TET07/TET08/TET09（对应 T20/T24/T25）不再因无书可点而阻塞；测试可看到书籍详情、开始阅读与书脊状态。

- [ ] **T59：将 `VplibRuntime` 与阅读/导航/同步运行链路真正接入 Android 宿主**
  - **前置依赖**：T47, T48, T49, T53
  - **目标路径**：`app/src/main/java/com/vplib/ui/library3d/LibraryViewModelHost.kt`、`app/src/main/java/com/vplib/MainActivity.kt`、`rust-core/crates/vplib-ffi/src/{lib.rs,vplib.udl,android_jni.rs}`
  - **实现要求**：`LibraryViewModelHost` 不再传入 `runtime = null`，通过 UniFFI 实例化并注入 `VplibRuntime`；实现并接线 `navigate_to_shelf`、`open_book_in_reader`、`apply_incremental_sync`、场景事件回调与阅读器状态回调，替换所有空桩；保证 JNI 线程安全与生命周期释放。
  - **验收标准（DoD）**：真机点击书架/开始阅读/退出/搜索等操作日志可看到对应 Rust 运行时调用与回调；Rust/Android 端无未处理异常。

---

