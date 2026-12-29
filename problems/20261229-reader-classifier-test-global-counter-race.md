# 问题记录：vplib-reader 分类器语义测试并行执行时全局计数器竞态导致随机失败

## 作者
- Buffy（Freebuff 编码代理）

## 现象
- **环境**：Windows 11，Rust stable MSVC，`rust-core` workspace，`vplib-reader` crate。
- **操作步骤**：在 `rust-core` 下执行 `cargo test --workspace`（默认并行测试线程）。
- **预期结果**：所有单元测试通过。
- **实际结果**：
  `classifier::tests::batch_pipeline_runs_rules_first_then_lazy_semantic_and_drops_it` 失败：
  `assertion left == right failed: model memory must be released when the batch finishes, left: 1, right: 0`
  单独运行该测试则通过。

## 根因
- **核心原因**：两个测试（`classifier/mod.rs` 的批处理测试与 `classifier/semantic.rs` 的 `semantic_top1_translates_abstract_titles`）都会加载 ONNX 语义模型，并断言进程级全局计数 `ACTIVE_SEMANTIC_CLASSIFIERS` 的绝对值（0 或 1）。Rust 测试默认并行执行，两个测试同时加载模型时计数叠加，导致断言随机失败。
- **代码定位**：`rust-core/crates/vplib-reader/src/classifier/semantic.rs`（`ACTIVE_SEMANTIC_CLASSIFIERS`、`active_semantic_classifiers` 及测试模块）、`rust-core/crates/vplib-reader/src/classifier/mod.rs`（`batch_pipeline_runs_rules_first_then_lazy_semantic_and_drops_it`）。
- **诊断佐证**：`cargo test --workspace` 一次失败（left: 1）；单独运行 `cargo test -p vplib-reader --lib batch_pipeline_runs_rules_first` 通过；`cargo test -p vplib-reader --lib` 全部 136 项通过。

## 修复
- **修改方案**：为依赖全局模型计数的两个测试增加共享互斥锁，使其串行执行，不改变生产代码与断言强度。
- **代码变更**：
  - `semantic.rs` 测试模块新增 `pub(crate) static MODEL_TEST_LOCK: std::sync::Mutex<()>`；
  - `semantic_top1_translates_abstract_titles` 与 `batch_pipeline_runs_rules_first_then_lazy_semantic_and_drops_it` 在加载模型前获取该锁（忽略 poison）。
- **边界处理**：仅 `#[cfg(test)]` 代码，不影响发布构建；其余测试仍可并行。

## 本机验证
- **自动化测试**：`cargo test -p vplib-reader --lib` → 136 passed；`cargo test --workspace -j 1` → 全绿。
- **构建与部署**：`cargo check --workspace` 通过（未单独重新打包）。
- **手动验证场景**：仅在命令行测试环境验证，无 UI 场景。
