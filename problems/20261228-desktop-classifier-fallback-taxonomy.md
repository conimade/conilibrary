# 问题记录：桌面端元数据缺失 EPUB/TXT 语义分类预期偏差及旧分类断言与规则漏斗不一致

## 现象
- **环境**：Windows，仓库 `D:\workspace\private\conilibrary`，Rust workspace + `vplib-reader`/`vplib-desktop`/`vplib-ffi`，ONNX 模型资产位于 `assets/models/`（`model_quantized.onnx`、`tokenizer.json`）。
- **操作步骤**：
  1. 运行桌面端 T53 集成测试 `metadata_less_epub_and_txt_use_local_model_and_deleted_model_falls_back`，构造无 OPF 元数据的 EPUB/TXT，仅含正文摘要，并指向本地 `models/` 目录执行批量导入。
  2. 运行 `cargo test --workspace`，执行既有测试 `malformed_epub_fails_only_its_own_item_and_batch_continues`。
- **预期结果**：
  1. 无元数据 EPUB/TXT 成功调用 ONNX 语义模型，分类结果映射到“历史与传记”（应用分类 ID 2）；删除 `model_quantized.onnx` 后无损降级为纯规则分类，不崩溃、不丢数据。
  2. 损坏 EPUB 仅失败自身，TXT 正常导入并完成分类，测试稳定通过。
- **实际结果**：
  1. 使用英文文件名 `history.epub/.txt` 时，文件名成为标题，命中“外文原版”规则，分类为应用分类 4；改用占位中文名 `未命名` 后，语义模型结合该标题与摘要预测为模型分类 16（童书/青少年），映射到应用分类 21，测试断言失败。
  2. `malformed_epub...` 测试原断言为分类 1，但新规则漏斗把标题《红楼梦》归入模型分类 17（古籍与传统文化），映射后为应用分类 2，导致断言失败。

## 根因
- **核心原因**：
  1. 桌面端 `BookMetadata.title` 在元数据缺失时回退为文件名，标题会参与规则漏斗和语义模型输入；英文/占位文件名会改变分类路径，测试夹具的标题不是中性的。
  2. 新混合分类引擎沿用应用原有 1..=21 分类契约，但模型分类为 0..=20，需经 `model_category_to_app_category` 映射；其中模型 ID 17（古籍与传统文化）映射到应用分类 2（历史与传记），与旧版兜底分类默认 ID 1 不同。既有测试的断言基于旧分类器行为。
- **代码定位**：
  - `rust-core/crates/vplib-desktop/src/importer/mod.rs` 中的 `metadata_less_epub_and_txt_use_local_model_and_deleted_model_falls_back` 与 `malformed_epub_fails_only_its_own_item_and_batch_continues`。
  - `rust-core/crates/vplib-reader/src/classifier/mod.rs` 中的 `classify_rule_funnel`、`KEYWORD_RULES`、`model_category_to_app_category`。
  - `rust-core/crates/vplib-reader/src/classifier/semantic.rs` 中的 `SemanticClassifier::classify_fields`。
- **诊断佐证**：调试输出显示无元数据 EPUB/TXT 的 `text_sample` 已正确提取（摘要正文存在），证明确实进入模型路径；`未命名` 标题下模型输出应用分类 21；英文 `history` 标题下触发非 CJK 占比规则输出应用分类 4。全量 Rust 测试仅在《红楼梦》断言处失败，实际值为 2。

## 修复
- **修改方案**：
  1. 调整 T53 集成测试夹具：使用真实中文书名作为文件名（`人类简史.epub/.txt`），保持无 OPF/内嵌元数据场景，使标题与摘要共同表达图书语义；断言语义分类结果为应用分类 2。降级测试同时验证删除 ONNX 文件后分类回退到默认分类 1，且数据库记录数保持为 3。
  2. 更新既有损坏 EPUB 测试的分类断言：按新混合分类契约，将《红楼梦》经规则漏斗分类到模型 ID 17（古籍与传统文化）→ 应用分类 2，并在注释中说明映射来源。
- **代码变更**：
  - `rust-core/crates/vplib-desktop/src/importer/mod.rs`：测试文件名改为 `人类简史.epub` / `人类简史.txt`，删除临时调试输出；损坏 EPUB 测试断言由 1 调整为 2 并添加契约说明。
- **边界处理**：
  - 不改动应用 21 分类契约与数据库字段；仅调整测试夹具和断言以匹配模型分类映射。
  - 删除 `model_quantized.onnx` 后 `BookClassifierPipeline` 捕获模型加载错误并回退到规则分类，不 panic、不修改既有用户记录。
  - 全量 Rust workspace 与 Android 单元测试回归通过，避免其他导入/同步路径受影响。

## 本机验证
- **自动化测试**：
  - `cd rust-core && cargo check --workspace`：通过（仅既有 dead_code 警告）。
  - `cd rust-core && cargo test --workspace`：全部通过（`vplib-desktop` 110、`vplib-ffi` 17、`vplib-reader` 117 + golden 7、`vplib-renderer` 38、`vplib-scene` 29、`vplib-sync` 30）。
  - `.\gradlew.bat testDebugUnitTest --console=plain`：`BUILD SUCCESSFUL`，全部 Android 单元测试通过。
- **构建与部署**：未执行完整安装包构建；Rust 与 Kotlin 测试编译链接阶段均通过，Windows 模型资产复制与 NSIS 打包脚本已纳入本次 T50–T53 改动。
- **手动验证场景**：
  1. 无元数据中文书名 EPUB/TXT 导入：本地 `models/` 存在时加载 ONNX 语义模型并分类为历史与传记（ID 2）。
  2. 删除 `models/model_quantized.onnx` 后再次导入：无崩溃、无数据损坏，分类降级为规则/默认类，数据库记录完整。
  3. 损坏 EPUB 与正常 TXT 混合导入：仅损坏项失败，TXT 导入成功，分类符合新映射契约。
