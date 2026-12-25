# 文档索引

本表列出 `docs/` 下的全部 Markdown 文档与 [python/README.md](../python/README.md)，
只说明唯一职责和主要读者，不复制正文。修改文档前先确认
[项目定位卡](project-profile.md)。

| 文档 | 唯一职责 | 主要读者 |
| --- | --- | --- |
| [project-profile.md](project-profile.md) | 项目状态、四维定位（R2/S1/D1/C0）、高成本组件边界、规范例外与复核触发 | 维护者、审查与接手者、AI Agent |
| [README.md](README.md) | 本索引，说明 `docs/` 全部文档与 `python/README.md` 的职责和读者 | 所有协作者、新读者 |
| [PROJECT_CONTEXT.md](PROJECT_CONTEXT.md) | 产品定位、当前能力与非目标 | 产品、开发、验收 |
| [ARCHITECTURE.md](ARCHITECTURE.md) | 组件边界、数据流与系统级不变量 | Rust、前端、集成开发 |
| [DATA_MODEL.md](DATA_MODEL.md) | 表关系、字段语义与数据约束 | 后端、迁移、外部连接器开发 |
| [CAPTURE_WORKFLOW.md](CAPTURE_WORKFLOW.md) | Capture Session 行为规则、失败恢复与 Windows 实机验收清单 | 开发、验收、排障 |
| [DEVELOPMENT.md](DEVELOPMENT.md) | 环境、日常检查、版本收尾、迁移、发布与文档职责 | 维护者、发布执行者 |
| [README.en.md](README.en.md) | 英文项目介绍、安装、特性、文档入口与 FAQ | English readers |
| [RELEASE_NOTES.md](RELEASE_NOTES.md) | 按版本记录用户可读变更、收尾验证与发布说明 | 用户、维护者、发布公告脚本 |
| [BENCHMARK.md](BENCHMARK.md) | 人脸识别评测口径、历史结果与重跑条件 | 识别开发、模型调优 |
| [RESOURCE_USAGE.md](RESOURCE_USAGE.md) | 资源与磁盘测量口径、历史快照与清理方案 | 性能优化、存储维护 |
| [ROADMAP.md](ROADMAP.md) | 尚未完成的工作 | 产品规划、维护者 |
| [screenshots/README.md](screenshots/README.md) | README 展示截图的命名、内容与采集要求 | 更新展示材料的维护者 |
| [python/README.md](../python/README.md) | Python AI 引擎的安装、JSON 协议、常驻 worker、错误码、测试与 Windows sidecar 交接 | AI 引擎开发、Rust 集成 |

临时分析与一次性工作文档统一放在被 `.gitignore` 忽略的本地 `work/` 或 `docs/work/` 目录，不入库也不列入本索引。非 Markdown 资产包括 `screenshots/*.png`（界面截图）与 `benchmarks/*.json`（基准结果示例与存档）。
