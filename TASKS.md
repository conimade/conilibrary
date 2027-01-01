# 任务清单（TASKS.md）
 

# ConiLibrary / ConiReader V2.2 原子任务清单（TAKS.md）

> **目标**：实现阅读器“纸张底色、文字颜色、纸张纹路”三向完全解耦自定义、程序化无缝纸纹烘焙、`page_curl.wgsl` 物理级 3D 翻页贴合渲染，以及双端 UI 与局域网同步。
> **执行规范**：按序号顺序推进；每个任务完成后须通过对应模块的 `cargo test` / 平台编译检查后再进入下一项。
>   **文档路径**：`docs/v2.2/PRD.md`  `docs/v2.2/TECH_SPEC.md`

---

## 阶段一：`vplib-common` 数据模型、派生色与持久化（共享基座）

---

## 阶段二：`vplib-reader` 程序化纸纹烘焙与 `wgpu` 渲染管线

---

## 阶段三：跨平台 FFI 桥接与桌面/移动端 UI 交互

- [ ] **T-2209：Android 移动端（`app-reader` / Jetpack Compose）外观设置面板实现**
  - **目标文件**：`app-reader/src/main/java/com/conimade/conireader/ui/settings/AppearanceBottomSheet.kt`
  - **实现细节**：
    - 实现与桌面端一致的三段式底部半屏抽屉（保留上方 ≥ 55% 实时阅读预览区），包含预设色块、自定义 HSV/HEX 取色弹窗、4 格最近自定义历史、6 种纸纹微距预览网格与双调节滑块。
    - 接入 WCAG 对比度提示条与一键优化交互，并将配置持久化与 `ConiLibrary` 跳转启动参数打通。
  - **验收标准**：`./gradlew :app-reader:assembleDebug` 构建通过，暗黑/浅色模式及横屏双页下布局正常。

- [ ] **T-2210：全链路回归测试与 V2.2 版本文档归档**
  - **目标文件**：`tests/reader_appearance_test.rs`、`docs/v2.2/PRD.md`、`docs/v2.2/TECH_SPEC.md`
  - **实现细节**：
    - 编写端到端集成测试，覆盖三向独立切换互不重置、重启持久化、低对比度修复、离线纸纹缓存生成与双端同步合并。
    - 更新版本号至 `v2.2.0` 并执行 `build.cmd 2 -CheckOnly` 验证整体工程完整性。
  - **验收标准**：所有新增与存量测试全绿通过，无遗留编译器警告。
