# PDFMathTranslate-next 完整 Rust 迁移方案

[总跟踪 #2](https://github.com/zrws/PDFMathTranslate-next/issues/2) · [PR #1](https://github.com/zrws/PDFMathTranslate-next/pull/1) · [审查基线 3e4bd11](https://github.com/zrws/PDFMathTranslate-next/commit/3e4bd1131ad7772bf47f78742ee35b183add51c1) · [现有 Rust 桌面程序](../../desktop/RustHost/README.md)

目标是保留原版功能、译文完整性、数学公式及排版质量，逐步移除 Python。本文描述计划与验收要求，任务状态以 GitHub Issues 和验收证据为准。Windows x64 首先验收，Linux 和 macOS 分别记录支持情况。

## 交付边界

| 层级 | 完成条件 |
|---|---|
| L1 应用 Rust 化 | 桌面、工作进程、CLI、HTTP API、调度及业务逻辑均由 Rust 执行 |
| L2 无 Python 交付 | 正式安装包、运行链、离线任务和错误回退均不需要 Python 解释器、DLL、PyO3 或脚本。开发用原版对照环境单独保存 |
| L3 底层纯 Rust 化 | 逐个替换第三方原生库并验证质量，操作系统和硬件驱动单列。L2 合格不能证明 L3 已完成 |

延续 `codex/rust-preview-runtime-parity` 上的 PR #1，目标为 `codex/rust-easyui-desktop`。不直接修改 main，不自动合并。保留兼容版和可回退构建，按模块提交。所有新增依赖或移植代码记录源仓库、版本、修改范围、许可证与分发义务。

## 架构与复用

```mermaid
flowchart TD
    A["桌面、CLI、HTTP API"] --> B["统一配置和任务管理"]
    B --> C["独立 Rust 工作进程"]
    C --> D["解析、字体与文档中间表示"]
    D --> E["版面、OCR、表格与段落"]
    E --> F["公式和样式"]
    F --> G["翻译、术语及缓存"]
    G --> H["全文排版与 PDF 重建"]
    H --> I["独立检查后发布"]
```

沿用现有 RustHost、数学核心和固定版本 Brayer。将 [Brayer 补丁](../../build/patches/brayer-desktop.patch) 按功能逐步拆分，保持 [Linux 构建](../../build/build-native-worker.sh)、[Windows 构建](../../build/build-native-desktop.ps1) 和暂存脚本同步。解析、段落、公式和排版以原版函数及可重放数据为依据。隔离进程崩溃、取消和超时，禁止在已发出模型请求后静默切换引擎重复付费。

按依赖关系逐步组织 Cargo Workspace，避免与功能无关的大规模重构。

| 目标目录 | 模块 |
|---|---|
| apps/ | desktop、worker、cli、http-api |
| crates/ 基础服务 | core、config、resources、storage、diagnostics、pipeline、scheduler |
| crates/ PDF | pdf-core、pdf-parser、pdf-render、pdf-writer、pdf-structure |
| crates/ 文档 | document-il、geometry、fonts、typography、paragraph、reading-order、formula、styles、typesetting |
| crates/ 模型和翻译 | inference、layout-analysis、ocr、table-detection、translator、providers、glossary、translation-cache |
| crates/ 交付 | quality、export |
| tests/ | fixtures、golden、differential、regression、visual、integration、performance |
| reference/、models/、assets/、build/、docs/ | 基准清单、资源、构建和证据。大文件按许可和校验和管理 |

### 社区组件评估

每项候选都要先做最小集成试验，比较原版结果、Windows 离线支持、Python 依赖、许可证、维护成本和退出方案。候选清单不代表已经选型。

| 方向 | 候选及用途 |
|---|---|
| 原版与解析 | [BabelDOC](https://github.com/funstory-ai/BabelDOC) 作算法基准，[Brayer](https://github.com/Snowyyyyyy1/brayer) 作现有实现，评估 lopdf、pdf-rs、Hayro 的解析与独立渲染 |
| 字体和布局 | 参考 Typst，评估 rustybuzz、fontations、ttf-parser、subsetter、unicode-linebreak、rstar |
| 推理 | 保留 DocLayout-YOLO 及原版 OCR 权重。先对齐 ort，再评估 tract、Candle。未经张量与精度对照不替换模型或量化 |
| 服务与桌面 | 评估或沿用 reqwest、Tokio、Rayon、serde、toml、rusqlite、egui/eframe、Axum |

## 执行顺序

P0 涉及内容正确性和发布条件，P1 补齐应用功能，P2 处理性能和后续依赖替换。优先级不改变依赖关系。M0 的最小基准可用后即可修复已复现问题，完整样本库持续扩充。M11 的配置框架可在 M2 后开始，M13 之前必须完成整合。

| 编号 | 任务 | 优先级 | 验收依赖 | 人周 |
|---|---|---|---|---|
| [M0](#m0) [#3](https://github.com/zrws/PDFMathTranslate-next/issues/3) | 冻结原版基准，建立双引擎差异测试 | P0 | 无 | 2–3 |
| [M1](#m1) [#4](https://github.com/zrws/PDFMathTranslate-next/issues/4) | 修复空译文仍成功导出及参数失效 | P0 | M0 | 1–2 |
| [M2](#m2) [#5](https://github.com/zrws/PDFMathTranslate-next/issues/5) | 建立与 BabelDOC 兼容的文档中间表示 | P0 | M0 | 2–4 |
| [M3](#m3) [#6](https://github.com/zrws/PDFMathTranslate-next/issues/6) | 对齐 PDF 字符、图形和页面结构解析 | P0 | M2 | 3–6 |
| [M4](#m4) [#7](https://github.com/zrws/PDFMathTranslate-next/issues/7) | 对齐版面推理、OCR 和表格检测 | P0 | M3 M1 | 3–6 |
| [M5](#m5) [#8](https://github.com/zrws/PDFMathTranslate-next/issues/8) | 迁移阅读顺序和段落边界算法 | P0 | M4 | 2–4 |
| [M6](#m6) [#10](https://github.com/zrws/PDFMathTranslate-next/issues/10) | 迁移数学公式识别、图形归属与偏移计算 | P0 | M5 M7 | 4–7 |
| [M7](#m7) [#9](https://github.com/zrws/PDFMathTranslate-next/issues/9) | 完善字体度量、复杂文字塑形及富文本 | P0 | M3 | 2–4 |
| [M8](#m8) [#11](https://github.com/zrws/PDFMathTranslate-next/issues/11) | 迁移翻译渠道、缓存、术语与内容验证 | P1 | M1 M2 | 3–5 |
| [M9](#m9) [#12](https://github.com/zrws/PDFMathTranslate-next/issues/12) | 实现全文两阶段排版与公式同步重定位 | P0 | M6 M7 M8 | 5–8 |
| [M10](#m10) [#13](https://github.com/zrws/PDFMathTranslate-next/issues/13) | 完善 PDF 重建、导航保留和所有导出模式 | P0 | M9 | 2–4 |
| [M11](#m11) [#14](https://github.com/zrws/PDFMathTranslate-next/issues/14) | 补齐桌面工作流、配置迁移、CLI 和 HTTP API | P1 | M2 M8 M10 | 4–7 |
| [M12](#m12) [#15](https://github.com/zrws/PDFMathTranslate-next/issues/15) | 完成长文档、性能和异常恢复验证 | P2 | M10 M11 | 2–4 |
| [M13](#m13) [#16](https://github.com/zrws/PDFMathTranslate-next/issues/16) | 完成独立验收和无 Python 发布 | P0 | M0 M1 M2 M3 M4 M5 M6 M7 M8 M9 M10 M11 M12 | 2–4 |
| [L3](#l3) [#17](https://github.com/zrws/PDFMathTranslate-next/issues/17) | 审计并逐项替换底层非 Rust 依赖 | P2 | M13 | 另估 |

L1–L2 初估 37–68 人周，L3 另估。人周是工作量，实际排期在 M0 审计后根据复用率和测试差异调整。

## 缺陷登记

以下为基线问题与待验证风险。复现结论和原版预期分开记录。

| 编号 | 处理内容 | 归属 |
|---|---|---|
| BUG-001、002 | 已复现空译文被筛掉并仍发布成功，普通短段及含公式段均需测试 | M1 |
| BUG-003 | 已复现 min_text_length 为 5 仍发送两至四个字符的英文段落 | M1 |
| BUG-004 | [核对 #21](https://github.com/zrws/PDFMathTranslate-next/issues/21) 后确认 0.6.2 忽略旧表格模型，两种配置均需验证 | M1、M4 |
| BUG-005、006 | 校验占位符异常、缩短译文造成信息损失的风险 | M1、M8 |
| BUG-007、008 | 区分主动保留与失败，去除语言、渠道、缓存、术语、并发等硬编码 | M1、M8、M11 |
| BUG-009 | 批注等复杂文档结构的保留能力有限 | M10 |
| BUG-010 | 兼容流程仍可调用 Python | M13 |

## M0

**冻结原版基准，建立双引擎差异测试**

对照入口包括 source/pdf2zh_next/high_level.py、tests/native/dual-engine-audit.py、tests/native/babeldoc-layout.py。

1. 登记原版每项功能、配置、默认值、源函数和入口，记录 Rust 调用路径、差异和测试编号。固定 BabelDOC 0.6.2 及项目补丁、模型、字体、提示词、随机设置、依赖版本和 SHA-256。
2. 实现仅解析、固定 IL、固定译文、端到端四种重放。导出每个阶段的对象和坐标，用稳定 ID 定位首个差异。对固定译文无法匹配的分段明确报错。

**验收**　交付可重复生成的基准清单和报告。收集至少 200 份有权使用的文档和 300 个合成用例，分离独立验收集。验证故意删除一个公式或一段译文会导致检测失败。

## M1

**修复空译文仍成功导出及参数失效**

对照入口包括 desktop/RustHost/brayer-worker.rs、build/patches/brayer-desktop.patch、tests/native/standalone-parity.py。

1. 复现一页两段，模拟服务正常翻译第一段，对第二段 Conclusion 或 Measured {v0} is positive. 在批量、单段和重试时均返回空串。当前可得到成功文件。按段落 ID 记录处理结果，在筛选排版对象之前核对所有待译段落。
2. 区分策略保留、无需翻译、失败和未排入。覆盖 BUG-001–008，核对旧表格选项的实际语义，修复最短长度、空白回复、重复或未知占位符和缩译丢信息。将硬编码设置接入统一配置，后续模型与界面功能分别由 M4 和 M11 补齐。

**验收**　空译文耗尽重试后明确报告页码及段落，禁止发布成功结果。阈值为 5 时 AB、Cat、Dog、Book 不发送，测试边界 5 和改动阈值。分别测试表格开关的实际调用行为。保护已有输出并验证三种模式。

## M2

**建立与 BabelDOC 兼容的文档中间表示**

对照入口包括 BabelDOC document_il、desktop/RustHost/engine/src、Brayer rawdict 与 text_engine。

1. 定义文档、页面、版面、段落、行、字符、公式、字体、样式、曲线、Form、XObject、图形状态和排版单元的字段映射，明确单位、原点、旋转及变换方向。
2. 使用稳定 ID 与作用域引用保存字符编码、视觉与逻辑边界、基线、绘制顺序、字体资源、裁剪与透明度。实现版本化序列化、反序列化和阶段重放。

**验收**　嵌套 Form 内重名字体、旋转页面及分数可往返重放，关键字段无损，无悬空引用。与原版逐页逐对象比较，未映射字段逐条说明。

## M3

**对齐 PDF 字符、图形和页面结构解析**

对照入口包括 BabelDOC new_parser、Brayer rawdict.rs、interp、tests/native/parser-parity.py。

1. 对齐 Type 0/1/3、CID、TrueType、OpenType、子集字体、CMap、ToUnicode 缺失、连字、字间距、基线偏移、隐藏或重叠文字、竖排与旋转。
2. 重放文本、路径、剪裁、描边、填充、蒙版、透明度、标记内容和嵌套 XObject。核对页面继承、UserUnit、CropBox、MediaBox、对象流、交叉引用流及增量更新。

**验收**　输出字符、字形、图形和页面差异。按基准统一坐标后，字符一致率目标 ≥99.99%，位置误差 P99 ≤0.25 pt，页面尺寸误差 ≤0.01 pt。解释全部剩余差异，受保护内容无新增丢失。

## M4

**对齐版面推理、OCR 和表格检测**

对照入口包括 BabelDOC LayoutParser、TableParser、Brayer vision/doclayout.rs、ocr_engine.rs、table.rs。

1. 复用同一组模型权重。逐步比较 DPI、RGB、插值、Letterbox、归一化、张量、输出解码、置信度、NMS 和坐标反变换。
2. 迁移扫描检测、混合页面去重、方向识别和 OCR 兼容模式。保留 0.6.2 的旧选项兼容语义，结合几何检测覆盖无框表格、合并单元格、表注、矩阵和表内公式。

**验收**　固定模型对照检测框、类别、漏检和 OCR 字符错误率，按文档类型报告。测试旧表格选项的两种状态。对实际启用的模型验证缺资源提示，禁止静默退回其他引擎。

### 旧表格选项的实际行为

项目锁定的 BabelDOC 0.6.2 wheel SHA-256 为 `fa7252aa2b4b57c833334a0ab3f3466a1de8300953aaff86b53cd5df4b30db1e`。应用项目补丁后，应用层在开启 translate_table_text 时会构造 RapidOCRModel，但该类是兼容占位实现。TranslationConfig 在 translation_config.py 第 331 行无条件清空 table_model，high_level.py 第 904 行的 TableParser 分支因此不会运行。关闭这个选项也不能推导出所有单元格都跳过翻译。

[兼容性测试](../../tests/native/table_policy.py) 检查上述源码条件，并用同一 Rust 工作进程程序分别运行两种配置，比较有框和无框样例的正文请求、译文坐标与表格线。使用开发用的已打补丁环境运行，字体准备见 [最小基准](../verification/native-desktop/m0-replay/)。此测试没有运行原版完整翻译或真实 OCR。若引入新的表格模型，单独定义配置及验收，不能将其视为 0.6.2 的现有能力。

```sh
HOME=/tmp/fixturehome python tests/native/table_policy.py .local/quality-ref ./native-replay/pdfmath-brayer
```

## M5

**迁移阅读顺序和段落边界算法**

对照入口包括 BabelDOC ParagraphFinder、Brayer text_engine/extract.rs、tests/native/reading-order.py。

1. 按原版顺序迁移字符归属、空格推断、行构建、短行拆分、行距和缩进、断词恢复、上下标、段落合并及交替行号。
2. 处理多栏正文、跨栏标题、图注、表注、页眉页脚、列表、脚注、代码、参考文献及跨页衔接。记录每个合并和切分决定。

**验收**　用人工标注与原版双重核对阅读顺序、段落边界和应译范围。双栏、首页和附录不得新增跨栏串行、倒序或无故拆句。

## M6

**迁移数学公式识别、图形归属与偏移计算**

对照入口包括 BabelDOC styles_and_formulas.py、Brayer text_engine/extract.rs 与 mutate.rs、tests/native/babeldoc-legacy-formulas.py。

1. 按原版顺序处理公式分类与分组、数学逗号、重叠合并、偏移、可翻译公式、边界更新、图形收集、非公式线条清理、二次偏移和样式。覆盖 OCR 及跳过偏移分支。
2. 收集每条曲线、分数线、蒙版和 Form 的所有候选公式，按包含、重叠、距离与原版冲突规则唯一分配。检查嵌套字体作用域及表格与矩阵区分。

**验收**　覆盖多层分数、根号、积分、求和、矩阵、分段函数、多行推导、上下标、向量、化学式和编号。比较归一化相对坐标与图形归属，不新增丢失、重复、错位或裁剪。

## M7

**完善字体度量、复杂文字塑形及富文本**

对照入口包括 BabelDOC 字体映射与 StylesAndFormulas、Brayer metrics、ttf、text_engine/layout.rs。

1. 对齐字体家族选择、字形查找、回退、度量、基线、上升部和下降部。保留数学字体及嵌入与子集化所需映射。
2. 保留粗斜体、字号、颜色、强调、链接、删除线、下划线、上下标和行内代码。验证简繁中文、日文、韩文、拉丁文字、双向文本及原版支持的复杂文字。

**验收**　使用原版字体集比较字宽、基线、复制和搜索结果。不得新增 .notdef、乱码、错误替换数学字形或错误样式作用域。

## M8

**迁移翻译渠道、缓存、术语与内容验证**

对照入口包括 source/pdf2zh_next/translator、desktop/paper_glossary.py、BabelDOC ILTranslator、ILTranslatorLLMOnly 及 AutomaticTermExtractor。

1. 从原版注册表导出渠道清单，逐个迁移单段与批量请求、上下文、提示词、模型设置、连接测试、取消、限流、超时、重试、Token 和缓存键。
2. 支持自动术语、论文专属词表、CSV 导入导出、冲突处理、独立术语模型和并发。校验公式及标签、数字与单位、引用、关键术语、否定词、截断、空白和原文返回。

**验收**　用录制或模拟响应验证全部渠道，覆盖错误 JSON、限流、超时及缓存隔离。重试有上限，无无故重复计费。不能证明缩译完整时保留原译并交回排版。

## M9

**实现全文两阶段排版与公式同步重定位**

对照入口包括 BabelDOC typesetting.py、Brayer text_engine/layout.rs、tests/native/babeldoc-layout.py。

1. 迁移排版单元构建、预排版、最佳缩放搜索、按单元数加权的全文众数、多众数和回退、第二次布局。跨块先汇总全局统计，保证分块边界不改变字号决策。
2. 对齐断行预测、中英文间距、标点禁则与悬挂、公式基线、行距、首行缩进、右侧与下方可用区域、绘制顺序。字符、曲线、图片及 Form 统一应用仿射变换。

**验收**　固定译文比较每段字号、断行、可用区域和最终坐标。测试超长译文与跨块分数。不能放下时显式失败，不得删除、隐藏内容或任意缩小字号。

## M10

**完善 PDF 重建、导航保留和所有导出模式**

对照入口包括 BabelDOC pdf_creater.py、desktop/RustHost/navigation.rs、brayer-worker.rs、tests/native/export-parity.py。

1. 修复 BUG-009。保留页面尺寸、旋转、资源、字体、图片、矢量图形、书签、批注、链接、图层和元数据。为加密文件、数字签名和交互式表单定义可验证的处理策略。
2. 支持单语、双语、同时输出、译文优先、交替页、页码范围、仅保留翻译页、分块合并、水印、压缩、命名及兼容设置。映射重排后的跳转页码和坐标。

**验收**　在临时目录生成，用独立解析器和渲染器重开检查。模拟取消、目标已存在和磁盘不足，不覆盖已有文件。无法保留重要结构时给出原因。

## M11

**补齐桌面工作流、配置迁移、CLI 和 HTTP API**

对照入口包括 desktop/RustHost/native/src、source/pdf2zh_next/desktop、main.py、http_api.py、docs/DESKTOP_API_CONTRACT.md。

1. M2 后可先建统一配置模型，最终整合依赖 M8、M10。对齐文件队列、预览与同步缩放、渠道和术语管理、任务恢复、日志历史、用量、资源、国际化、更新与回滚。
2. 兼容旧配置和历史数据，凭据按系统机制保护，迁移前备份。逐项映射 CLI 参数、退出码、HTTP 路由、上传下载、鉴权、进度、取消和错误返回。

**验收**　每个参数均验证读取、编辑、保存、恢复、传入及实际行为。回放原版 CLI 和 HTTP 调用。在 Windows 检查迁移失败回退、重启和取消，日志不含密钥。

## M12

**完成长文档、性能和异常恢复验证**

对照入口包括 tests/native/performance.py、tests/native/owned_process.py、Rust worker 和调度器。

1. 建立同机、同模型、同字体、同缓存状态的性能基线。分离网络、模型与本地耗时，记录冷启动、峰值内存、吞吐、请求次数及失败率。
2. 根据剖析结果引入有界队列、并行解析、资源共享、字体度量缓存、延迟加载和中间数据释放。测试 1000 页、连续任务、断网、低内存、磁盘满、损坏模型、休眠恢复和长路径。

**验收**　交付可复跑报告。冷启动降低 50%、非模型处理耗时与峰值内存各降低 30% 为目标。记录未达项并复跑质量测试，性能提升不能掩盖功能回退。

## M13

**完成独立验收和无 Python 发布**

对照入口包括 build/、tests/native/installer.ps1、desktop/RustHost、正式发布产物。

1. 修复 BUG-010。先对候选包禁用 Python 回退，运行独立验收集和全部功能测试。保留原版参考环境与旧版回滚包，验收通过后从正式运行链及安装包移除 Python。
2. 在未安装 Python、pip、uv、Conda 和开发工具的全新 Windows x64 虚拟机及实机测试安装、离线资源、解析、翻译、OCR、导出、配置、历史、升级、回滚和卸载。

**验收**　提交安装目录、动态库和进程树审计，Python 解释器、DLL、脚本调用和回退路径均为零。提供全量质量报告、依赖许可清单、可复现构建步骤与失败回滚演练。

## L3

**审计并逐项替换底层非 Rust 依赖**

对照入口包括 Cargo.lock、构建脚本、安装包动态库及模型推理后端。

1. 可从 M0 开始盘点。区分 Rust、C/C++、系统 API、驱动与构建期依赖，追踪传递依赖、许可证、平台和实际运行加载情况。
2. 评估 ONNX Runtime、SQLite、渲染、字体、图像、压缩和 TLS 的纯 Rust 替代。逐项比较模型精度、数据库兼容、字形、像素、性能与离线安装。

**验收**　每项替换单独提交，可回滚。保留尚无等价实现的待办并公开原因。只有范围内非 Rust 库全部完成替换且 M13 全套复测通过，才标记纯 Rust 目标完成。

## 原版算法对照重点

### 段落和公式

- 段落状态由识别进入策略保留或待翻译，再经过有界重试、内容校验、布局和最终写入。对每个源 ID 保留拆合关系、页码、原文、译文、占位符、请求次数和原因。每个源段落只能有一个最终结果。识别总数等于成功写入、合理保留和明确失败之和。存在失败或未排入时不得发布为完整成功。
- 对照 `styles_and_formulas.py` 中 process_page_formulas → process_comma_formulas → merge_overlapping_formulas → process_page_offsets → process_translatable_formulas → update_all_formula_data → collect_contained_elements → remove_non_formula_lines_from_paragraphs → 再计算偏移和边界 → process_page_styles。保留原版配置分支。
- 对照 _calculate_element_formula_iou、_is_element_contained_exact、_calculate_element_formula_distance、_is_fraction_bar、_collect_element_formula_candidates 和 _resolve_assignment_conflicts。禁止按遍历顺序抢占图形。针对 Computer Modern、Latin Modern、STIX、Cambria Math、Symbol、CID 和私用区字符独立验证。
- PDF 指令至少覆盖 q/Q/cm、BT/ET、Tf/Ts、Tm/Td/TD、Tj/TJ、路径与裁剪、Do、BMC/BDC/EMC。对字符、曲线、蒙版和嵌套资源同时验证图形状态栈。

### 排版

对照 `typesetting.py` 的 create_typesetting_units、preprocess_document、_get_optimal_scale、_find_optimal_scale_and_layout、retypeset_with_precomputed_scale 和 typesetting_document。再逐项核对 render_page、render_paragraph、_get_width_before_next_break_point、_layout_typesetting_units、get_max_right_space、get_max_bottom_space 和 _update_paragraph_render_order。

TypesettingUnit.relocate、_transform_curve_for_relocation、_transform_form_for_relocation 与 render 共享坐标基准。简单移动缩放采用 `p' = t + s(p - o)`，其中 o 为原参考点，t 为目标参考点，s 为统一缩放。嵌套对象、旋转或剪切采用完整矩阵。缩放前后检查内部相对位置、笔画、裁剪与绘制顺序。

### 翻译和兼容

渠道以原版注册表为准，逐项核对 OpenAI、OpenAI Compatible、Azure OpenAI、DeepSeek、Gemini、Ollama 及其他原版提供商。记录原始请求、批量 ID、重试和计量的脱敏样例。不要提交密钥或未经许可的文档。桌面、CLI 和 API 共用配置与校验规则，旧版配置迁移保留可恢复备份。

## 测试与发布标准

### 样本与对照

| 文档主类别 | 数量 | 文档主类别 | 数量 |
|---|---:|---|---:|
| 数学论文 | 30 | AI、计算机论文 | 30 |
| 双栏论文 | 25 | 复杂表格 | 20 |
| 物理化学 | 20 | 扫描 PDF | 20 |
| 图文混排 | 15 | 特殊字体 | 15 |
| 多语言 | 10 | 超长文档 | 10 |
| 异常结构 | 5 | 合计 | 200 |

按唯一文件哈希分组去重，额外保留至少 300 个合成边界用例。独立验收集不用于调参。每次报告附基线提交、候选提交、依赖和资源哈希、配置、运行命令、样本覆盖、失败清单与差异截图。原版错误经人工确认后登记预期差异。

| 层级 | 证据 |
|---|---|
| T1–T3 | 函数单测、与原版逐函数差异、IL 往返与字段对照 |
| T4–T6 | 页面集成、固定译文布局、真实端到端翻译 |
| T7–T8 | 两种独立渲染路径在 144 和 300 DPI 比较原文保留区、图片、公式、表格、文字和遮挡，另做桌面工作流回放 |
| T9–T10 | 性能与压力报告、全新 Windows x64 安装与离线实机验证 |

可从 [已有测试目录](../../tests/native/) 和 [已有验证记录](../verification/native-desktop/) 取得样例。原版和 Rust 必须使用一致的页码、字体、模型及配置。分别记录固定译文和真实翻译结果。仅三种 Rust 输出模式之间像素一致，不能证明原版等价。

### 发布否决条件

- 原版功能登记项与配置行为测试全部验收。按文档类别报告成功率、阅读顺序、版面和 OCR 指标，各项不得低于原版。对历史差异逐项追踪，不能通过缩小分母或调低标准过关。
- 在约定回归与验收集上，静默漏译、公式丢失或重复、图形结构破坏、严重重叠或裁剪、图片丢失和缺字均不得新增。单个严重缺陷即可阻止发布。
- 盲评按翻译完整性 25%、公式完整性 25%、可读性 20%、布局保持 15%、图表 10%、字体样式 5% 记录分项和总分。换行和字形差异同时检查文本与几何，禁止仅靠像素相似度放行。
- 无 Python 发布包须在未装 Python、pip、uv、Conda 和开发工具的系统上验证。离线测试使用已准备的本地资源和本地翻译服务。不能以模拟服务测试代替真实渠道验收。
- 每次回归缺陷先添加能失败的用例，再提交修复。禁止硬编码样例、隐藏错误、删除功能来提高进度。仅在独立验收后移除兼容路径，保留旧版本回滚能力。

## 进度和交付记录

M0 建立功能、算法、社区与依赖清单。每行包含 ID、原版文件与函数、输入输出、分支条件、Rust 模块与实际入口、测试编号、差异、验证环境、提交和证据链接。后续模块更新清单、已知问题、基准报告和发布核对表。

按未开始 → 已审查 → 已实现 → 已接入 → 已验证 → 已验收记录。功能完成率按已验收项除以登记总数，算法对照率按已通过算法除以应迁移算法数，文档通过率按合格文档除以固定样本总数。单独列出 Python 运行依赖、进程、动态库、回退路径及体积。清单冻结前不估算进度百分比。Issue 关闭数不代表质量完成率。
