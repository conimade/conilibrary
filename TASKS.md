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
