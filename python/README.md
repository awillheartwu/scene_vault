# Scene Vault AI Engine

这是 Scene Vault 的可选本地处理引擎。桌面应用与素材历史不依赖 Python 启动；
Python 只处理 Rust 指定的一张本地图片，不扫描目录、不操作 SQLite，也不直接写入
NAS。

引擎版本以 `python/pyproject.toml` 为准，协议版本为 `1`，已提供：

- 严格的 JSON 请求校验和机器可读错误；
- Windows Unicode 路径图片读取；
- YuNet 人脸检测和可独立测试的主脸评分；
- 中文/Unicode 角色名标注；
- 头像裁剪；
- SFace / ArcFace 主脸特征提取与模型身份返回；
- 人脸数量、主脸清晰度和面积比例等样本质量信息；
- 同目录唯一临时文件写入和原子替换；
- 无脸时保留标注大图的降级结果。

## 安装与源码运行

核心协议没有第三方运行时依赖：

```powershell
python -m pip install -e "./python[dev]"
```

安装单图视觉处理能力：

```powershell
python -m pip install -e "./python[vision,dev]"
```

未安装包时，在仓库根目录运行：

```powershell
$env:PYTHONPATH = "python/src"
python -m scene_vault_ai health
'{"protocolVersion":1,"action":"health","payload":{}}' |
  python -m scene_vault_ai request
```

`request` 从标准输入读取一个 JSON object。标准输出始终只有一行 JSON；日志只写入
标准错误。成功退出码为 `0`，协议、配置或处理错误的退出码为 `1`。`request` 每次处理
一个请求后退出；常驻 `worker` 与 Rust 的集成方式见
[系统架构](../docs/ARCHITECTURE.md) 的「Python AI 协议」。

## 常驻 worker

`worker` 在同一个进程内从 stdin 逐行读取 JSON，并为每行向 stdout 写出一行响应：

```powershell
$requests = @(
  '{"protocolVersion":1,"requestId":"health-1","action":"health","payload":{}}',
  '{"protocolVersion":1,"requestId":"health-2","action":"health","payload":{}}'
) -join "`n"
$requests | python -m scene_vault_ai worker
```

- 输入输出均为 UTF-8 JSON Lines；空行忽略，单行最大 1 MiB。
- 单个请求的 JSON、协议或处理错误只返回该请求的错误响应，不终止 worker。
- stdin 到达 EOF 时正常退出；桌面端负责超时、崩溃重启与关闭生命周期。
- 请求串行执行。YuNet 按完整检测配置和模型文件身份缓存，SFace / ArcFace 按模型文件
  身份分别缓存；配置、路径或同路径文件变化会替换对应旧实例，加载失败不会进入缓存，
  推理异常会淘汰对应实例以便下一请求重新加载。
- 进度继续写 stderr，格式为 `SVPROGRESS` JSON，并在请求提供 ID 时包含
  `requestId`。stdout 不允许写日志或非协议内容。

Rust 主程序默认使用 `worker`，并在首次请求时执行健康握手。worker 无法启动、超时、
退出或返回损坏的协议响应时，Rust 会先停止该进程，再仅对当前请求降级到 `request`；
业务错误响应不会重复执行。`vision.worker` 和 `vision.request` 日志可用于比较模式与
耗时。

SFace / ArcFace 特征的 `faceFeatureModelVersion` 会附带模型文件 SHA-256 指纹。即使
模型路径不变，只要权重文件被替换，worker 会重新加载模型，Rust 也会将新旧 Face Bank
样本视为不同模型空间；替换权重后需要在人物工作台重建 Face Bank。

诊断或 A/B 验收时，可在启动 Scene Vault 前设置
`SCENE_VAULT_VISION_MODE=oneshot` 强制一次性模式；`worker` 或未设置保持默认常驻模式。
无效值会记录警告并安全回退到 worker。该环境变量只改变 Python 调用生命周期，不改变
任务触发、串行顺序或失败恢复状态机。桌面端会根据通用设置自动写入
`SCENE_VAULT_IMAGE_PROCESSING_THREADS`，限制 OpenCV 和数值计算库的图片处理线程数；
直接运行 Python 模块时也可手动设置该变量（有效范围 1–32，默认 4）。可复现的模型加载、
推理、内存和崩溃重启基准使用：

```powershell
python\.venv\Scripts\python.exe python\tools\benchmark_worker.py `
  --python python\.venv\Scripts\python.exe `
  --module-root python\src `
  --input C:\path\to\capture.png `
  --yunet-model C:\path\to\yunet.onnx `
  --sface-model C:\path\to\sface.onnx `
  --iterations 10
```

## processScreenshot

请求顶层只允许 `protocolVersion`、可选 `requestId`、`action` 和 `payload`：

```json
{
  "protocolVersion": 1,
  "requestId": "7d73d5f2-5536-4eb1-8fc3-f89496588a25",
  "action": "processScreenshot",
  "payload": {
    "inputPath": "D:\\Screenshots\\001.png",
    "annotatedOutputPath": "D:\\SceneVaultCache\\001.png",
    "avatarOutputPath": "D:\\SceneVaultCache\\avatars\\001.png",
    "characterName": "星见 Aurora",
    "detectFace": true,
    "annotate": true,
    "cropAvatar": true,
    "yunetModelPath": "D:\\SceneVaultModels\\face_detection_yunet.onnx",
    "recognizer": "sface",
    "sfaceModelPath": "D:\\SceneVaultModels\\face_recognition_sface.onnx",
    "annotation": {
      "fontPath": "D:\\SceneVaultResources\\NotoSansCJK-Regular.ttc",
      "fontSize": 48,
      "faceTextPosition": "above",
      "fallbackPosition": "top_left"
    },
    "crop": {
      "aspectRatio": "1:1",
      "scaleX": 1.8,
      "scaleTop": 1.3,
      "scaleBottom": 1.8,
      "minSize": 224
    }
  }
}
```

三个处理开关默认均为 `true`。字段约束：

- 所有路径必须是绝对、本地文件系统路径；拒绝相对路径、URI、UNC/NAS 和 Windows
  device namespace。
- 输入、标注输出和头像输出必须互不相同。
- `annotate=true` 时必须传入 `annotatedOutputPath` 和 `characterName`。
- `cropAvatar=true` 时必须启用检测并传入 `avatarOutputPath`。
- `detectFace=true` 时必须传入 `yunetModelPath`；模型由 Rust/安装包提供，不在
  Python 包中硬编码。
- `recognizer` 可选 `sface`（默认）或 `arcface`。SFace 只有在提供
  `sfaceModelPath` 时提取特征；ArcFace 必须提供 `arcfaceModelPath`。
- 输出支持 PNG、JPEG、WebP 和 BMP。

`processScreenshot.payload` 支持可选的 `pngCompressLevel`（整数 0–9）；省略或 null 使用
Pillow 默认的 6。仅影响 PNG 输出，仍保留 fsync 与原子重命名。Rust 仅在有效归档格式为
JPEG/WebP、确定会重编码时传 1；可能直接复制到归档的 keep/png 策略保持默认值。
旧引擎若明确拒绝这个未知字段，Rust 会省略该字段并重试一次。

### 可选主脸选择区域 faceRoi

协议版本仍为 `1`。`processScreenshot.payload` 可添加独立的 `faceRoi` 字段：

```json
"faceRoi": { "x": 0.25, "y": 0.2, "width": 0.5, "height": 0.6 }
```

四个字段必须齐全且无额外字段，都是有限 JSON 数字（不接受布尔值或字符串）。
`x`、`y` 是相对整张原图左上角的归一化坐标，允许为 0；`width`、`height` 必须
大于 0。各值均在 `[0,1]`，且 `x + width <= 1`、`y + height <= 1`。
省略或传 `null` 表示不指定 ROI，完全沿用原有自动主脸评分和无脸降级行为。
非空 ROI 要求 `detectFace=true`；无效 ROI 返回 `invalid_payload`。

引擎先检测整张图片，只保留脸框中心位于 ROI 内（含边界）的候选。恰好一张时采用
该脸；多于一张时按可选的 `roi` 组决定（见下），默认返回 `roi_multiple_faces`，
不自动挑选。没有候选时，将 ROI 左右各扩大其宽度的 `roi.expandRatio`（默认 0.15）、
上下各扩大其高度的同比例，裁切到图片边界；像素边界
向外取整后，仅在此裁剪图上再检测一次。裁剪检测框和全部五点 landmarks 会平移回
原图坐标，再按原始 ROI 的中心条件筛选；零张返回 `roi_no_face`，多张仍返回
`roi_multiple_faces`。这两个错误均为 `ok=false`、`data=null`，且不写标注或头像输出；
多脸错误的 `error.details.faceCount` 给出框内候选数。检测器本身失败仍返回检测错误。

### 可选框选策略 roi

`processScreenshot.payload` 可添加独立的 `roi` object，配合 `faceRoi` 使用：

```json
"roi": { "expandRatio": 0.15, "multipleFaces": "largest" }
```

- `expandRatio`：没有候选时向外扩边重试的比例，有限数字且落在 `[0, 0.5]`，默认 `0.15`；
  `0` 表示不扩边，只在原选区内判定。
- `multipleFaces`：选区内多于一张脸时的策略，取值 `error`（默认，返回
  `roi_multiple_faces`）、`largest`（取面积最大的一张）、`sharpest`（取清晰度最高的一张）。

两个字段都可省略，未知字段、越界比例或未知策略返回 `invalid_payload`。不传 `roi`
时行为与之前完全一致。

### 可选大脸检测策略 bigFace

协议版本仍为 `1`。`processScreenshot.payload` 可添加独立的 `bigFace` object，用于
修复“特写大脸在原尺寸下被拆成两个碎片框或只给出半脸框”的检测缺陷：

```json
"bigFace": { "mode": "auto", "minImageSide": 1600, "minFaceSize": 600 }
```

- `mode`：`off`（默认，保持历史行为）、`auto`（大图额外做一次缩小检测，仅在判定为
  “缩小结果明显更完整”时采用）、`normalized`（手动强制，只用缩小检测）。
- `minImageSide`：`auto` 的启用门槛，图片长边小于该值时不跑第二次检测，取值 `0–16384`。
- `minFaceSize`：判定“大脸”的最小边阈值（缩小结果映射回原图后的像素），取值 `0–8192`。

三个字段可省略；`bigFace` 缺失或为 `null` 时 `mode` 为 `off`，object 存在但省略
`mode` 时为 `auto`（其余字段默认 `1600` 与 `600`）。未知字段、非法 mode 或越界值
返回 `invalid_payload`。

`auto` 的行为：先按原尺寸检测，再对长边缩到 `512` 的副本检测一次，把框和五点
landmarks 映射回原图坐标。采用缩小结果需同时满足：最佳框最小边达到 `minFaceSize`、
面积至少是原尺寸最佳框的 `1.5` 倍、置信度不低于原尺寸最佳框减 `0.05`；缩小结果为空
时保留原尺寸结果，原尺寸结果为空时采用缩小结果。`normalized` 不做回退：缩小结果为空
时按无脸处理（`roi_no_face` 或 `face_not_detected`）。采用缩小结果时响应的
`faceCount` 为缩小结果的数量（例如两个碎片框合并为一张整脸后为 `1`），标注、头像与
特征仍使用原图坐标；清晰度按映射回原图的框在原图上重新计算。所有检测入口（含
`faceRoi` 的扩边重试裁剪）共用这一策略。

仅提特征时使用同一 `processScreenshot` 请求，设置 `annotate=false`、
`cropAvatar=false`，省略对应输出路径，并提供识别器模型路径。最终处理时传入相同
`faceRoi`，开启所需输出；特征、标注和头像共用同一选脸结果，均使用原图及原图坐标。
人工 ROI 只保存在请求的独立字段中，不替代响应的实际像素 `faceBox`，响应不回传 ROI。
指定 ROI 时成功响应的 `faceCount` 为框内选中数量 `1`；未指定时仍为整图检测数量。
`faceSharpness` 对应选中的检测框，`faceAreaRatio` 仍相对整张图片计算。

检测参数可通过可选的 `detection` object 调整；未知字段、错误类型、非有限数字和
越界参数会被拒绝。

标注位置可通过可选的 `annotation` 字段调整：

- `faceTextPosition`：检测到人脸时名字优先放置的方向，取值 `above` / `right` /
  `below` / `left` / `custom`，默认 `above`。前四者放不下时按固定顺序
  （上 → 右 → 下 → 左）降级。
- `textOffsetX` / `textOffsetY`：仅当 `faceTextPosition` 为 `custom` 时生效；
  名字中心相对人脸框中心的位置，单位为脸框宽度/高度的倍数，取值范围
  [-3, 3]。放不下时同样按固定顺序降级。
- `fallbackPosition`：未检测到人脸时名字落在画面的角落，取值 `top_left` /
  `top_right` / `bottom_left` / `bottom_right`，默认 `top_left`。

成功响应：

```json
{
  "protocolVersion": 1,
  "requestId": "7d73d5f2-5536-4eb1-8fc3-f89496588a25",
  "ok": true,
  "action": "processScreenshot",
  "data": {
    "inputPath": "D:\\Screenshots\\001.png",
    "imageWidth": 1920,
    "imageHeight": 1080,
    "annotatedPath": "D:\\SceneVaultCache\\001.png",
    "avatarPath": null,
    "faceDetected": false,
    "faceBox": null,
    "faceFeature": null,
    "faceFeatureModelId": null,
    "faceFeatureModelVersion": null,
    "faceCount": 0,
    "faceSharpness": null,
    "faceAreaRatio": null,
    "warnings": ["face_not_detected", "avatar_not_generated"],
    "timings": {
      "processorInitMs": 18.2,
      "readMs": 12.4,
      "detectMs": 35.6,
      "featureMs": 0.0,
      "annotateMs": 22.1,
      "cropMs": 0.0,
      "writeMs": 9.8,
      "processTotalMs": 80.7,
      "serviceTotalMs": 99.1
    }
  },
  "error": null
}
```

`faceFeature` 是可选特征向量。成功提取时，响应同时返回
`faceFeatureModelId` / `faceFeatureModelVersion`；Rust 必须按这两个字段和向量维度
隔离特征空间，不能跨模型比较。`faceCount` 是 YuNet 检出数量，建议仍基于主脸；
`faceSharpness` 和 `faceAreaRatio` 供 Rust 判断样本是否适合登记到 Face Bank。
`requestId` 由调用方生成并由引擎原样返回，用于关联 Rust 与 Python 日志；旧调用方可
省略。`timings` 是诊断基线，不属于业务判断依据，单位均为毫秒。

SFace 使用 `opencv-contrib-python-headless` 中的 `FaceRecognizerSF`；ArcFace 使用
用户提供的 ONNX 模型和 5 点对齐。特征提取失败只追加识别器对应的 warning，不影响
标注和头像输出。模型权重不随 Python 包分发。

未指定 ROI 时，没有检测到人脸是成功降级：标注大图仍会生成，头像路径为空。模型缺失、图片损坏或
写入失败才返回失败：

```json
{
  "protocolVersion": 1,
  "requestId": "7d73d5f2-5536-4eb1-8fc3-f89496588a25",
  "ok": false,
  "action": "processScreenshot",
  "data": null,
  "error": {
    "code": "image_decode_failed",
    "message": "screenshot could not be decoded",
    "details": {
      "path": "D:\\Screenshots\\001.png"
    }
  }
}
```

Rust 应根据 `error.code` 分类处理，不要解析英文 `message`。当前稳定错误码包括：

```text
invalid_json
invalid_request
invalid_payload
unsupported_protocol_version
unsupported_action
capability_unavailable
input_not_found
input_read_failed
resource_not_found
image_decode_failed
face_detection_failed
roi_no_face
roi_multiple_faces
output_write_failed
internal_error
```

## 测试

```powershell
$env:PYTHONPATH = "python/src"
python -m unittest discover -s python/tests -v
python -m compileall -q python/src python/tests python/sidecar.py
```

版本收尾获授权后，WSL/Linux 下固定 CPU 0–9 运行测试：

```bash
PYTHONPATH=python/src taskset -c 0-9 python -m unittest discover -s python/tests -v
```

`test_face_roi.py` 覆盖 ROI 校验、整图筛选、扩框重检、坐标与 landmarks 平移、
框内无脸/多脸错误，以及特征和最终输出共用选脸结果；这些测试不需要模型权重。

常规测试使用 fake detector 验证无脸降级、主脸结果和头像裁剪，因此不需要提交模型
权重。持有 YuNet ONNX 模型时可额外运行真实模型 smoke test：

```powershell
$env:SCENE_VAULT_TEST_YUNET_MODEL = "D:\Models\face_detection_yunet.onnx"
python -m unittest python.tests.test_vision_processing.RealYuNetSmokeTests -v
```

## Windows Sidecar 交接

`sidecar.py` 是 PyInstaller 入口。构建环境需要安装：

```powershell
python -m pip install -e "./python[vision,packaging]"
pyinstaller --noconfirm --clean --onefile `
  --name scene-vault-ai `
  --paths python/src `
  --collect-all cv2 `
  --collect-all PIL `
  python/sidecar.py
```

可交付安装包还必须提供：

1. 经过真实 smoke test 的 YuNet ONNX 模型；
2. 允许再分发、覆盖中文字符的 Unicode 字体；
3. 与目标 Windows 架构一致的 Python/OpenCV/NumPy/Pillow runtime。

源码会优先使用请求中的 `annotation.fontPath`，未提供时才尝试 Windows 常见系统
字体。正式安装包不应仅依赖系统字体，因为精简版或非中文 Windows 不保证存在合适
字体。模型和字体最终路径由 Rust 解析为本地绝对路径并随每个请求传入。模型权重和
未确认许可的字体不会提交到仓库。
