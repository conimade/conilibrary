## 阶段十：阅读打开性能优化（EPUB/TXT 解析缓存与按章懒加载）（R01–R06）

> **全局执行约束（继承 AGENTS.md 最高优先级宪章）**：
> 1. **原文件唯一真实来源**：严禁把 EPUB/TXT 转换为私有电子书格式替代原文件；书库 `books/` 下的托管原文件与 `library.db` 中的记录保持原样，解析缓存只是可随时删除重建的派生数据。
> 2. **缓存隔离**：缓存仅允许写入平台缓存目录（Windows `%LOCALAPPDATA%\ConiLibrary\cache\reader\`，Android `context.cacheDir/reader/`），严禁写入 `books/`、数据库文件或同步目录。
> 3. **数据安全**：缓存写入必须走 `写入 .tmp -> fsync -> 原子 rename`；缓存损坏、版本不匹配、`content_hash` 不匹配时必须静默降级为重新解析原文件并覆盖，绝不能导致打不开书或删除用户数据。
> 4. **强制确认门禁**：R05 涉及 `vplib.udl` / FFI 函数签名变更，实施前必须按 `AGENTS.md` 第 2 节获得人类开发者明确批准。

---

## 阶段十一：Windows 桌面端批量导入分类可见性与卡顿修复（T54–T56）

> **问题现场（2026-12-28 记录）**：
> 1. Windows 桌面端在 `%LOCALAPPDATA%\ConiLibrary` 焕新后，批量导入约 900 本 EPUB（`books/` 最终落盘 963 本）。导入进行约 5 分钟期间，界面右下角 21 类分类索引始终显示“馆藏 0 本”且 21 类计数全部为 0；但只读核对 `library.db` 可见 963 条记录均已写入 `category_id`（1..21 正常分布，无 0/未分类），即分类逻辑本身已生效，只是 UI 书库目录直到整批 `ImportEvent::Finished` 才重新加载。
> 2. 批量导入约 900 本期间窗口表现为“卡住/无响应”：实测 `ConiLibrary.exe` 导入工作线程持续占满约 1 个 CPU 核心，约 5 分钟才处理约 963 本（约 3 本/秒），中途任务管理器报告窗口 `Responding=False` / `IsHungAppWindow=True`；且界面分类计数全程不变化，用户无法判断导入是否仍在推进或已经卡死。

---



---












