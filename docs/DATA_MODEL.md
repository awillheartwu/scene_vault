# 数据模型

## 核心关系

```text
projects ──< project_assets >── assets ──< asset_tags >── tags
    │                                 └──< collection_assets >── collections
    ├──< characters
    ├──< project_source_directories
    ├──< project_versions ──< project_version_installations ──► project_engine_integrations
    │        │
    │        ├──< play_sessions
    │        ├──< project_notes（project_version_id 可空：空为项目总览，非空为版本随记）
    │        └──< version_external_syncs >── external_connector_profiles
    ├──< project_external_bindings >──────── external_connector_profiles
    └──< capture_sessions ──< capture_items ──< capture_faces
                                      │              │
                                      │              └──► characters
                                      ├──► project_versions（可空）
                                      ├──► characters
                                      └──► assets

characters ──< character_face_samples
library_roots ──< assets（路径归属；后续可增加显式 root_id）
```

## 通用素材表

### `projects`

创作项目。封面通过可空 `cover_asset_id` 引用素材。最近使用的来源和归档目录仅用于
预填；Capture Session 使用会话快照，不能依赖项目上的可变值恢复历史。

### `assets` 与 `project_assets`

`assets` 是全局素材索引，不强制属于单一项目；`project_assets` 表达素材与项目的
多对多关系。数据库保存路径、类型、状态和元数据，不保存素材二进制。源文件消失时将
状态标记为 `missing`，不直接删除记录。

### `tags`、`asset_tags`、`collections`、`collection_assets`

标签为全局、大小写不敏感唯一；素材与标签、合集均为多对多。合集可独立存在，也可
通过可空 `project_id` 归属项目。

### `library_roots`

保存用户选择的通用素材扫描根目录、启用状态和最后扫描信息。

## Capture Session 表

### `project_source_directories`

保存项目级截图来源目录及启用状态。一次会话覆盖该项目所有启用来源，并为每个来源建立
快照。路径只用于定位；跨来源去重以内容指纹为准。

### `capture_sessions` 与 `capture_session_baseline_files`

`capture_sessions` 表示一次连续采集，保存项目、开始/结束时间和状态；归档目标由项目
持有。`session_source_directories` 是会话启动时对启用来源的快照，之后修改项目来源
不会重写历史会话。
`capture_session_baseline_files` 保存会话开始时每个来源内已有图片的规范路径、大小和
修改时间，用于排除旧文件，同时允许同名文件被覆盖后作为新截图发现。

### `capture_items`

一张被发现截图及其完整生命周期。主要字段语义：

- `source_path`：源文件定位；源图不因归档被移动或删除。
- `classification`：`unclassified` / `person` / `scene` / `private`。
- `character_id`：人物截图的主角色；场景和收藏必须为空。
- `status`：`awaiting_label` / `queued` / `processing` / `archive_pending` /
  `completed` / `failed`。
- 处理与归档路径：本地派生产物、最终大图、头像和关联 `asset_id`。
- 失败恢复：`failure_stage`、尝试次数、下次重试时间、warning 和阶段时间。
- 识别建议：`suggested_character_id`、置信度、来源和复查状态。建议只是候选，确认后
  通过改判状态机更新主角色并重新处理，而不是仅修改复查状态。
- 闭集校验：选定角色分数、其他角色最佳分数和 `unverified` / `ok` / `flagged` 状态。
- `face_count`：检测到的人脸数量；当前建议仍只基于主脸。
- 文件身份：`source_file_state`、`destination_file_state` 和
  `destination_avatar_file_state` 分别记录原图、大图归档和头像归档的
  `available` / `missing` / `replaced` / `unavailable` 状态；路径重新定位不改变人物、
  分类、归档和人脸关系。
- 人工介入与并发：`manual_face_roi_json` 保存用户框选主脸的归一化选区，
  `manual_face_roi_ready` 标记该选区是否已成功重算特征；`processing_version`
  在选区变更或撤销分类时递增，用于拒绝过期结果；`operation_owner` 表示当前持有该
  图片的重置操作，非空时其他写入方必须等待。
- 大脸检测模式：`face_detection_mode`（`0023`）按截图保存是否强制使用缩小检测
  （`auto` 默认 / `normalized` 即「整脸优化」）；随框选请求一起写入，撤销分类回到
  `auto`，重处理时透传给视觉引擎。

已完成项改判时保留旧归档，待新归档成功后再替换旧文件和资产关系。改判为 `scene` 或
`private` 会清空角色、建议和对应 Face Bank 样本。旧的 item 级特征列已废弃，运行时
只读写 `capture_faces`。

### `capture_archive_fingerprints`

每张截图、每个归档目标路径一行，保存应用**已校验写入**的目标内容 SHA-256（`0024`）。
它回答“这个目标文件还是我们写的那一个吗”：

- 归档复用、临时副本校验和重命名结果确认都以内容哈希比较，长度相同不再视为相等。
- 同路径替换必须同时满足：目标是该截图记录的目标、当前内容匹配已记录的旧指纹、且
  目标没有被其他截图或项目共享（共享目标一律不替换）。
- 历史归档没有指纹时不自动认领：先用仍然存在的本地派生产物（标注图/头像）与目标
  逐字节比对，一致才补记指纹；证明不了身份时保留原文件，把修复结果写到
  `<原名> - repaired-<短ID>.<扩展名>`，同一条目重试复用同一名字。
- 指纹按输出逐个记录：标注图成功、头像失败的中间状态可以安全重试，不会互相作废。

### `ignored_capture_contents`

保存用户从 Scene Vault 删除的截图内容哈希，作用域为项目。来源目录仍存在相同内容时，
发现和导入流程保持忽略；只有内容哈希变化才会登记为新的 Capture Item。该表不保存图片
二进制，也不授权应用删除原图。

### 撤销分类不落库

撤销分类（`重置`）不建队列表：一次任务只活在进程内存里，预览冻结名单和每个文件的
身份快照，执行时逐张串行处理，日志（`capture.reset`）是唯一持久痕迹。应用重启后
任务消失，用户重新发起即可；已删除的归档文件和已完成的图片不需要旧日志，缺失文件在
下一轮按“已完成”跳过。

数据库里只剩两处与撤销相关的状态：

- `capture_items.operation_owner`（`0021`）：撤销期间值为 `reset:<job>`，阻止
  识别、改判、删除等写入方同时操作该图片；每张图片处理结束后立即释放，应用启动时清扫
  被强杀留下的 `reset:*` 占用。`processing_version` 只在撤销提交成功时 +1，用于
  作废在途识别结果；失败的尝试不改变它，因此可以重试。
- `capture_items.reset_generation`（`0022`）：成功撤销的次数。保留了旧归档、之后
  重新归档时用它生成不会冲突的文件名（模板没有 `{seq}` 时加 ` - reset-N` 后缀）。

### `capture_faces`

一张截图可有多个人脸行，保存索引、主脸标记、边界框、特征、模型身份、清晰度、面积
比例和可空的人工确认角色。当前只写一条主脸记录，但表结构为未来多人支持保留空间。

数据库约束：

- `(capture_item_id, face_index)` 唯一；
- 每个 `capture_item_id` 最多一条 `is_primary = 1`；
- 删除 Capture Item 时级联删除人脸；删除角色时确认角色引用置空；
- 特征必须携带 `model_id`、`model_version` 和维度，匹配禁止跨模型进行。

特征是可再生数据。重处理和样本库重建应在取得新结果后原子替换整组人脸记录，不能把
未知来源或不兼容的旧向量迁移到新模型空间。

### `characters` 与 `character_face_samples`

角色名在项目内大小写不敏感唯一，别名保存于 JSON；`avatar_asset_id` 引用用户确认的
代表头像。重命名只影响之后的归档文件名。角色合并会迁移 Capture Item、建议、素材
关系和样本，去重后删除源角色。

人物工作台只允许从当前角色已完成人脸处理和归档的截图中设置代表头像；清除后，角色
卡片回退显示最近一张可用头像。设置和清除都不修改源截图或已归档文件。

`character_face_samples` 表示“这张具体主脸被确认属于该角色”。同一角色、截图最多一
条，保存特征、模型身份、质量数据以及 `active` / `revoked`、`flagged` 状态。只有模型
身份匹配且处于可用状态的样本参与建议。无脸、低质量、缺模型身份或角色改判时删除不再
成立的旧样本；暂时性引擎失败不会被误当成新的无脸结论。

### `asset_characters`

素材与角色的多对多关系，为未来多角色标注和搜索保留。当前 Capture 工作流的归档命名
仍以 `capture_items.character_id` 的主角色为准。

### `project_notes`

`content` 是本地 Markdown 工作副本，`content_revision` 在每次本地内容变更时单调递增用于同步条件写回；`last_synced_content` 作为共同基线检测外部修改与并发冲突。

- 当前版本为每项目一条根笔记（`笔记.md`）；随 `S1-2` 演进后扩展可空 `project_version_id`（`NULL` 为项目根 `笔记.md`，非空为版本随记 `笔记/<安全文件名>.md`），并允许 `destination_directory` / `remote_path` 为空，确保未配归档目录时仍可离线读写 SQLite。完整产品语义见 [Capture Session 工作流](CAPTURE_WORKFLOW.md)。

## 游戏版本、游玩会话与外部连接器（规划演进）

以下表随 `S1-1 ~ S2` 分阶段追加迁移落地，均保持完全离线可用并遵循开源通用命名：

- **`project_versions`**：独立于本机安装目录的游戏发行版本。主键 `id` 为不可变 UUID v4（作为外部推送幂等键 `svVersionId`）；保存展示标签 `version_label`、比较键 `normalized_key`、识别来源 `label_source`、游戏脚本版本 `script_version`（**严禁与引擎 SDK 字段 `engine_version` 混用**）、原文对话块总数 `dialogue_count`（`NULL` 表示未知，与 `0` 严格区分）及来源 `dialogue_count_source`、单层目录名 `source_directory_name`、只读归档状态与顺序。
- **`project_dialogue_totals` / `project_dialogue_total_versions`**（`0043`）：保存可选的项目合计和手选代表包 ID。版本页「对话块」卡片上的「配置合计」按钮打开配置。创建新版时可同时替换一个或多个代表包，保留所有旧版记录。移除安装关联保留已采集对话数，删除发行版记录需确认合计影响。缺测时显示已知小计，已选包涉及多个目标时按当前档案的作品分组。合计仅用于本地显示，连接器继续按发行版发送采集计数和累计有效秒数。
- **`project_version_installations`**：关联项目、可空 `project_version_id`、本机安装路径与可选 `project_engine_integrations`；同一版本可挂多份安装，移除安装记录不影响版本、已归档截图、随记和计时。`capture_items.project_version_id` 与 `capture_sessions.project_version_id` 可空。首次为安装绑定版本时，自动补齐同一目录内已入库且未归属的截图。改绑到另一个版本时，该目录内已入库的截图随目录迁移。归属更新和安装绑定在同一事务提交，独立登记的子安装目录按自己的绑定归属。单版本归档大小由该版本截图关联的 `capture_image_facts` 聚合得出。
- **`play_sessions`**：保存自动计时和手动补录的项目、版本、起止时间、检查点、原始时长
  `raw_duration_seconds`、挂机扣减 `idle_deduction_seconds`、有效时长 `effective_duration_seconds`、
  跟踪模式与状态（`running` / `completed` / `recovered`）。`started_at_known` 区分可用于
  日期分析的开始时间与占位时间。旧手动补录缺少这个标记，迁移后统一归入日期未知，保留原有
  时间戳和时长。项目和版本总时长继续计入日期未知的记录。
- **`external_connector_profiles` / `project_external_bindings` / `version_external_syncs`**：按环境档案（`test` / `prod` / `custom`）隔离外部服务地址、系统凭据键（不存明文 PAT）、脱敏令牌前缀、作品绑定与按 `(project_version_id, profile_id)` 唯一的推送修订、冻结待发快照（含 `pushedAt`）、外部版本 ID 与已采纳修订。
- **版本发送目标与送达状态**（`0044` / `0045`）：未发送版本可沿用项目默认，也可单独指定作品，远端版本 ID 可留空交由收件箱确认。首次发送前持久化目标、完整快照与未确认送达标记 `pending_delivery_uncertain`，未知结果按原字节重放。默认绑定修改只清理该档案下未发送且继承默认的远端版本选择。历史迁移通过快照恢复能确认的目标，无法确认且无快照可重放的版本保留原记录并暂停发送。同一档案内的已知远端版本 ID 及重定向会参与冲突检查。

## 设置

`settings` 以键值 JSON 保存非敏感设置；凭据应进入系统凭据存储。主要键：

- `app.general`：分类/笔记快捷键、收藏默认显示、组合/拆分窗口、笔记失焦保存和空队列
  自动关闭。
- `capture.vision`：Python、模型、字体和识别器路径。
- `capture.processing`：检测、标注和头像裁剪参数。
- `capture.recognition`：提取时机、按模型区分的建议阈值、margin、闭集校验和样本质量
  门槛。
- `capture.archive_naming`：模板与分隔符。`{character}` 永远指主角色；设置只影响
  新归档。

## 引擎适配

- `project_engine_integrations`：每次引擎安装一行（一个项目可安装多个游戏）：引擎类型、
  游戏根目录、Python 主版本、bridge 版本、元数据缓存目录与安装清单哈希；`game_directory`
  全局唯一，元数据按截图来源路径归属到对应安装。
- `capture_engine_metadata`：一次截图的引擎上下文（说话人、对话、分辨率、原始 payload
  JSON、与现有角色精确匹配的建议）。payload 为权威副本，列字段用于查询与建议。
- `projects.archive_output_size`：项目级归档输出尺寸（inherit/keep/1080p/1440p/2160p）；
  `inherit` 时使用全局设置 `archive.output_size`。
- `projects.archive_output_format` 与 `projects.archive_output_quality`：项目级归档
  格式（inherit/keep/png/jpeg/webp）与 JPEG 质量（空表示继承全局）；`inherit` 时分别
  使用全局设置中的同名字段。
- `project_engine_integrations.auto_hide_ui`：迁移 0032 添加，保存安装时写入配置的回退值。
- 迁移 0033 添加 `projects.renpy_auto_hide_ui` 和
  `project_engine_integrations.auto_hide_ui_override`；`NULL` 分别表示跟随全局和跟随项目，
  `0/1` 为显式关闭/启用。0033 保留旧安装选择，0034 将未改动且一致的旧选择提升为同值
  项目覆盖，不一致或后来改过的选择保留。已应用迁移不再修改，不改既有截图。
  全局默认保存于 `settings['renpy.screenshot']` 的 `autoHideUi`，
  默认关闭；有效策略还以版本化 JSON 写入应用本地缓存供桥读取，不把主数据库交给 Python。
  插件 1.1.6 支持截图时读取最新策略；重装未传旧 `autoHideUi` 参数时保留安装覆盖。
- `project_engine_integrations.engine_version`：安装时从 Ren'Py 版本文件读取的
  精确引擎版本；`capture_engine_metadata.engine_version` 是 bridge 1.1.4 起随截图上报
  的运行中版本，两者都可能为空（旧安装/旧截图）。
  旧引擎支持 `__init__.py` 的版本 tuple + `vc_version.py` 修订号；首页会限时补全空版本。
- `capture_image_facts`：每张截图一行（`capture_item_id` 主键，随截图级联删除），
  `source_json` 记录原图的宽高与格式，`destination_json` 记录归档图的宽高、格式、字节
  数、实际质量（`qualityKind` 为 lossless/quality/unknown）、请求的尺寸规格与是否应用。
  只描述应用实际见过的文件：检测到替换或重新归档时刷新或清空，读取时还会核对归档文件
  的当前大小，避免展示旧数据。

## 全局约定

- ID 使用 UUID 字符串；时间使用 UTC RFC 3339 文本。
- SQLite 启用 foreign keys、WAL 和 busy timeout。
- 路径保存 Windows 原生路径或 UNC 路径，不保存 WSL 映射路径。
- 文件路径只用于定位；去重使用文件大小、修改时间和内容哈希组合。
- 所有结构变化通过 `src-tauri/migrations/` 中的新编号迁移完成，已执行迁移不可修改。
- AI 建议必须可被人工确认、覆盖或撤销；AI 不拥有业务真值。
