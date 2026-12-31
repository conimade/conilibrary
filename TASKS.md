# 任务清单（TASKS.md）

# 🚀 V2.1 极速冷启动与渐进式渲染管线优化（./docs/v2.1/PRD.md & TECH_SPEC.md）

## 执行约束（遵循 AGENTS.md 宪章）

- 所有本地缓存文件必须存放于独立的应用缓存目录（如 `cache/pipelines/`），严禁混入用户书库目录或改动 SQLite Schema。
- 涉及磁盘写入的管线缓存必须使用“写临时文件 -> 刷盘 -> 原子重命名”模式。
- 每个任务完成后必须通过 `cargo check --workspace`、`cargo test` 及对应宿主的构建验证（`build.cmd 4 -CheckOnly` / `build.cmd 5 -CheckOnly`）方可标记完成。

## 当前状态

- V2.1 全部任务（`T-V21-01` ~ `T-V21-10`）已完成并归档至 `archives/complete_tasks.md`。
- 当前没有待执行任务。
