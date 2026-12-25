# Scene Vault

[English](docs/README.en.md) | 简体中文

Scene Vault 是面向各类游戏的 **Windows 本地优先**截图管理与创作辅助桌面应用，基于
Tauri 2、Rust、Vue 3 与 SQLite 构建。可选的本地 Python 视觉引擎提供人脸检测、
角色名标注、头像裁剪与 Face Bank 角色建议。

## 设计原则

- **本地优先**：截图与资料保存在你自己的磁盘；数据库只存索引与业务关系，绝不擅自
  移动或上传文件。没有网络、没有 AI 引擎时，发现、分类、索引与归档依然完整可用。
- **通用采集**：监听一个或多个游戏截图目录，识别稳定写入的新图片，完成人工分类与
  角色标记，可靠归档到本地目录或 NAS 共享。不绑定特定游戏、引擎或截图工具。
- **AI 可选、可替换**：识别引擎以独立进程运行（开发态为系统 Python，发布版内嵌为
  sidecar），模型与运行方式可替换；ArcFace 权重由用户自备，不随包分发。

> OCR、图片描述、通用自动标签、Embedding、语义搜索与 RAG 为后续路线图能力，
> 当前未实现。

## 安装

**系统要求**：Windows 10/11 x64（需 WebView2 运行时——Win11 预装，Win10 随 Edge
提供，应用安装时会自动补装）。无需 Node、Rust 或 Python。

从 [Releases](https://github.com/awillheartwu/scene_vault/releases) 下载安装包：

| 安装包 | 内容 | 体积 |
|---|---|---|
| `scene-vault-<version>-ai-setup.exe` | 应用 + 内置 AI 引擎（YuNet/SFace/中文标注字体） | ~110 MB |
| `scene-vault-<version>-setup.exe` | 仅应用（AI 引擎按需另行启用） | ~6 MB |

当前版本变更和收尾结果见[发布说明](docs/RELEASE_NOTES.md)，体积以实际下载文件为准。

**快速开始**：安装并启动 → 新建项目 → 添加**截图源目录**（游戏截图存放处）与
**归档目录**（本地文件夹或 NAS `\\...` 共享）→ 开始会话 → 截图自动发现与登记；
“导入截图”可批量登记目录中已有的旧图。标记为“人物”后，AI 引擎会自动给出角色
建议（低置信度仍由你人工确认）；未分类/游戏截图/收藏等分类保持人工语义。

## 界面预览

> 截图位于 `docs/screenshots/`（示例项目截图，不含敏感内容）。

| 页面 | 截图 |
|---|---|
| 项目总览（Home） | ![Home](docs/screenshots/home.png) |
| 捕获页（Capture） | ![Capture](docs/screenshots/capture.png) |
| 人物工作台（Workbench） | ![Workbench](docs/screenshots/workbench.png) |
| 设置：数据安全 | ![数据安全](docs/screenshots/settings-data-safety.png) |
| 设置：视觉引擎 | ![视觉引擎](docs/screenshots/settings-vision.png) |
| 历史页（History） | ![History](docs/screenshots/history.png) |

## 核心特性

- **截图采集**：多源目录监听、内容哈希去重（相同截图只登记一次）、稳定写入判定、
  会话中途新增目录自动挂载、断点与重试恢复
- **分类与角色**：人物/游戏截图/收藏/待分类、角色标记与重命名/合并/代表头像、
  人物名称/别名查询、快捷分类弹窗（全局快捷键）
- **可选 AI**：人脸检测、Face Bank 角色建议、标注图与头像生成、SFace/ArcFace 切换
- **可靠归档**：本地或 NAS、原子写入、失败自动重试退避、NAS 断线不丢数据
- **文件生命周期**：项目级原图重新定位、归档目标找回（归档目录改名或搬迁后按采集 ID
  递归找回）与缺失/替换检查；原图永不删除，归档目标可经明确确认移入回收站或从 UNC/NAS
  永久删除
- **版本与游玩记录（1.0.23）**：独立游戏版本档案、项目总览与单版本双层随记、自动挂机
  扣减游玩计时与全局趋势，以及未配置时保持零网络依赖的可选通用外部连接器
  （`protocolVersion: 1`）
- **评分清单**：为归档的人物目录自动维护 `project.json`（人物 ↔ 图片对应表），供打分
  插件直接读取；全局开关控制自动维护，关闭后仍可手动生成
- **数据安全**：完整性预检、一致性备份（SHA-256 清单）、两阶段恢复与失败回滚、
  数据库打不开时的最小恢复界面、迁移前自动备份
- **规模**：1.0 守门为单项目 1 万张截图 / 1 万文件源目录 / 100 角色；列表服务端分页
- **日志与诊断**：结构化本地日志、设置页资源与引擎状态面板、数据体检与索引维护
- **Ren'Py 适配**：多游戏安装、说话人建议和按游戏覆盖的自动隐藏 UI 截图设置
- **图片与性能**：可配置归档尺寸、PNG/JPEG/无损 WebP 和 JPEG 质量；后台处理并行度
  统一控制图片与人脸任务，加载、保存和资源采样写入可关闭的独立性能日志

## 从源码构建

### 前端与测试

```powershell
pnpm install
pnpm test               # 测试类型检查 + 前端测试（版本收尾时）
pnpm build              # 类型检查 + 生产构建
start-tauri-dev.bat     # 开发模式（vite + cargo run）
```

### Rust 后端

```powershell
cargo test --manifest-path src-tauri/Cargo.toml
```

### Python 引擎（可选）

```powershell
$env:PYTHONPATH = "python/src"
python -m unittest discover -s python/tests
python -m scene_vault_ai health
```

### Windows 发布包

`scripts/release-windows.ps1` 一键构建两个 NSIS 安装包：前端构建 → PyInstaller
sidecar → 模型/字体打包 → NSIS 出包。常用参数：`-SkipAI`（只出小包）、
`-AffinityMask`（可选 CPU 亲和性掩码，默认不限核）、`-SignCertificatePath`（可选签名）。
GitHub Actions（`.github/workflows/release-windows.yml`）在推送 `v*` 标签时自动
构建并把安装包挂到 Release。

环境配置与 Windows 一键安装脚本见[开发指南](docs/DEVELOPMENT.md)。

## 仓库结构

```text
src/                 Vue 前端
tests/               前端测试
src-tauri/           Tauri/Rust 后端、SQLite 迁移与打包配置
python/              可选的本地 AI 引擎（版本化 JSON 协议）
scripts/             开发与发布脚本
docs/                产品、架构、验收与开发文档
AGENTS.md             AI Agent 工作约束
```

## 文档

- [项目定位卡](docs/project-profile.md)
- [文档索引](docs/README.md)
- [项目背景](docs/PROJECT_CONTEXT.md)
- [系统架构](docs/ARCHITECTURE.md)
- [数据模型](docs/DATA_MODEL.md)
- [Capture Session 工作流（含 Windows 实机验收清单）](docs/CAPTURE_WORKFLOW.md)
- [人脸识别基准测试](docs/BENCHMARK.md)
- [资源与存储说明](docs/RESOURCE_USAGE.md)
- [开发指南](docs/DEVELOPMENT.md)
- [开发路线图](docs/ROADMAP.md)
- [Python AI 协议](python/README.md)

## 数据与许可

- 数据库与用户数据位于 Tauri 应用数据目录（`%APPDATA%` / `%LOCALAPPDATA%` 下），
  不随仓库或素材目录存放；默认卸载会保留用户数据，若卸载时勾选“删除应用数据”则会
  一并删除主数据库与默认备份目录。
- 随包标注字体（得意黑）为 SIL OFL-1.1 许可；YuNet/SFace 模型来自 opencv_zoo。
- ArcFace 权重（`w600k_r50.onnx`）为 non-commercial 许可，由用户自行提供，应用
  不随包分发；未提供时自动回退内置 SFace。

## 常见问题

- **AI 建议总是不出现？** 先确认设置页“视觉引擎”显示“内置引擎已就绪”；再确认
  截图里能检测到人脸（无脸/过小脸会明确提示且不入样本库）。动漫/游戏立绘脸的
  相似度普遍偏低，阈值 0.5 时可能无建议——可在“识别建议设置”中降低置信度阈值，
  或切换到 ArcFace（效果更好但需要自备权重）。
- **切换识别器后新截图没有建议？** 切换后需在项目里“重建人脸样本库”，待分类图会
  自动按新模型重新提取特征；已标记人物图的重建由样本库重建完成。
- **首次触发 AI 有点慢？** 内置引擎为单文件自解压程序，首次调用需几秒解压；之后
  常驻 worker 复用模型，恢复正常速度。
- **安装时提示“未知发布者”？** 安装包暂未代码签名，Windows SmartScreen 会提示，
  点“更多信息 → 仍要运行”即可；不影响功能。
- **如何把安装包分享给别人？** 直接分发两个安装包即可，目标机器无需安装
  Node/Rust/Python；私有仓库的 Release 链接只有成员可见，可用 Forgejo Release 或
  网盘托管。
- **数据备份在哪？** 设置 → 资源与存储 → 数据安全：一键预检、备份（SHA-256 清单）、
  恢复（两阶段 + 失败回滚）与索引维护；数据库损坏时应用会自动进入最小恢复界面。
  备份范围与换机步骤见下文「备份与换机恢复」。

## 备份与换机恢复

- 备份只保存 SQLite 里的索引与元数据（项目、角色、分类、笔记、Face Bank、设置等），
  不包含源截图、NAS 归档、系统凭据库里的外部连接器 PAT，也不包含你自备的 ArcFace 权重。
- 新版首次启动且需要升级数据库结构时，应用会在迁移前自动把旧数据库单独备份到
  `backups/automatic/`（最多保留最近 3 份），不会清理你在“数据安全”里手动创建的备份。
- 建议定期在设置 → 资源与存储 → 数据安全里点“立即备份”，并把手动备份生成的
  `.sqlite` 文件和旁边的 `.manifest.json` 清单一起复制到 NAS 或另一块磁盘。
- 数据库损坏、打不开或换机时，先安装或打开 Scene Vault，能打开就进入设置 → 资源与存储 →
  数据安全，打不开则应用会自动进入最小恢复界面。
- 在恢复入口选择之前创建的备份文件，确认后应用会校验并暂存备份，并在重启时执行两阶段
  恢复，失败会自动回滚到原数据库。
- 恢复后源截图和 NAS 归档仍按原路径使用，如果换机后路径变了，再到项目里重新定位来源
  目录或找回归档目标。
- 外部连接器需重新输入 PAT（由应用保存到系统凭据库）；模型路径设置会随数据库恢复，但
  自备权重文件（如 ArcFace）不会随数据库备份恢复，换机后请检查路径是否仍然有效，必要
  时重新选择模型文件。
- 默认卸载会保留数据库和默认备份目录，但如果在卸载界面勾选“删除应用数据”，或系统盘
  发生损坏，都会同时清除主库与默认备份目录；卸载重装前请先把 `.sqlite` 和
  `.manifest.json` 复制到应用数据目录之外（如 NAS 或移动硬盘）。
