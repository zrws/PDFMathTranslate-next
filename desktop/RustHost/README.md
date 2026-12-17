# Rust 桌面版

[完整 Rust 迁移方案与验收标准](../../docs/rust-migration/00-master-plan.md)

## 无 Python 的桌面预览版

`native/` 提供独立的 Rust 图形界面和任务控制器。它通过标准输入调用同目录的 Rust 工作进程 `pdfmath-brayer`，不启动 Python、WebView2 或本地 HTTP 服务。两个程序必须配套使用。原 EasyUI 版的构建、默认引擎、已有配置和升级渠道均保持原样。

在仓库根目录构建，使用全新的目标目录。Windows x64 需要 Visual Studio C++ 生成工具、Git、Rust stable MSVC 和 PowerShell 7.4。Linux 需要 Git、Rust、C 编译器、pkg-config 和 OpenSSL 开发包。

```powershell
./build/build-native-desktop.ps1 -OutputDirectory ./native-preview
./native-preview/pdfmath-native.exe
```

```sh
BUILD_DESKTOP=1 ./build/build-native-worker.sh ./native-preview
./native-preview/pdfmath-native paper.pdf
```

- 开始前按下文「独立 Rust 预览程序」准备四款字体。版面模型、OCR 模型和 ONNX Runtime 需另行准备。构建不会自动下载这些资源。Linux 需要可用的图形会话和 OpenGL。
- 拖入多份 PDF 或通过命令行指定路径。Windows 还可使用文件选择器。填写服务根地址、模型、密钥和现有输出目录。正文将发往指定的 OpenAI 兼容服务，桌面程序不会保存密钥。工作进程的请求可能产生费用，取消任务不会撤销已发送的请求。
- 「最短翻译长度」默认 5 个字符。正文段落短于阈值时保留原文，等于阈值时仍可翻译。设为 0 仅关闭长度过滤。独立工作进程接受同名参数 `min_text_length`（非负整数）。
- 支持整篇英译简中。选择单语、双语或同时输出。每份文档按顺序处理，结果保存在「文件名-译文/result」。输出位置留空时按每份源文件的所在目录保存。同批次重名或已有同名目录时追加序号。再次开始不会重新提交本次队列中已完成的文档。失败或取消可能留下含原文和译文的 work 目录，请妥善保管。
- 该预览版没有接管原版的渠道管理、自动术语提取、自定义词表、页码范围、更新和历史记录。它不读取旧版账户与任务数据。扫描件、复杂公式、链接和书签的保真度仍需实测。

测试控制器可在 `native/` 运行 `cargo test --locked`。在仓库根目录运行 `python tests/native/standalone-parity.py ./native-preview/pdfmath-native` 可通过相同的 Rust 进程控制器验证三种输出模式。Python 在此仅用于生成和检查测试数据、模拟翻译服务。此测试不覆盖真实翻译质量和 Windows 图形交互。

在上述测试命令末尾追加 Matplotlib 的 `cmmi10.ttf` 路径，可额外运行行内分数测试。它检查整句只产生一个公式占位符、分子分母与横线同步移动、横线不侵入两侧正文框，以及模型漏写、重复和虚构占位符时的处理。单段回复出现占位符错误时，支持提示词的服务最多增加一次跳过缓存的纠正请求，可能产生额外费用。缩短译文时，错误的占位符会使该候选被丢弃。

独立引擎只合并同一文本块内按左侧正文、分子、分母、右侧正文依次出现且几何位置匹配的四行。表格单元格、跨块或多层分数不适用此合并规则。矩阵保护只检查现有版面模型已标为表格的区域，要求两侧均有足够高的 TeX 括号、内部有数学字体且没有普通文字。独立引擎按提取到的字体名称判断，无法复现兼容版对每个字符所属 XObject 的检查。当前测试覆盖合成字形和规则，没有覆盖真实模型的检测召回率。

### 与原版的差异及验收边界

比较基准为开发分支 800c09e 上的 EasyUI 和带项目补丁的 BabelDOC 0.6.2。下表区别功能覆盖和已验证结果。

| 项目 | 独立 Rust 桌面现状 |
| --- | --- |
| 语种、模型与术语 | 仅整篇英译简中、OpenAI 兼容服务。没有原版多渠道管理、自动提词、手动词表及术语缓存复用。 |
| 任务与保存 | 支持顺序队列、取消、进度和重名编号。无跨会话恢复、版本管理、调用账单或补存。工作目录会保留。 |
| 文件输出 | 有单语、并排双语和同时输出。无指定页码、交替双语、独立水印设置。 |
| 导航 | 普通页面保留链接坐标、页内跳转、命名目标和书签。并排版的链接位于左侧原文。单语版沿用原坐标，重排后未必对准译文。带链接的旋转页或非零裁剪原点页、非链接批注及未支持的动作会在翻译请求前停止。 |
| 质量检查 | 检查页数、尺寸、缺字、未排入的行、重复行、损坏的标识符和引擎复核状态。启用 120 秒启动、300 秒无响应、30 秒退出时限。不能证明翻译语义、阅读顺序或数学公式完全正确。 |

11 页合成测试覆盖不同页宽、跨分块输出、带上标的简单公式、图形、外链、跨页跳转和两级书签。按 144 dpi 比较三种输出的译文侧，并将公式和图形区域与源文件比较。额外的文本批注测试要求拒绝输出且本机模拟服务收到零次请求。

以 math/0209272、math/0302270、math/9902004 为输入，另做导航重建专项检查。用相同页面尺寸的空白文档接收导航，逐页比较 PyMuPDF 的 get_links 记录（忽略 PDF 内部对象编号）及 get_toc 的层级、标题和页码。三篇分别保留 72、173、861 个链接，共 7 条书签。该检查没有运行正文翻译，也没有检验重排后的命中位置。

## Windows x64 2.10.1 的保存与渠道

新任务按提交时选择的目录和输出类型自动保存。选「源 PDF 旁边」时直接写入原目录，选其他目录时按文章建文件夹。已存在的文件保留，新版本带编号。保存失败时可以从「文档输出」选中相应版本补存。改默认目录只影响之后的任务和另存操作，已有文件不会移动。

旧版显示完成但没有保存记录时，请在「文档输出」展开文章，点「查看版本」，核对文件路径和版本号，再点「保存选中结果」。保留原有应用数据。在同一台电脑的安装版还可以查看 `%LOCALAPPDATA%\PDFMathTranslate\work\outputs`。使用 `PDF2ZH_HOME` 的用户请查看该目录下的 `work\outputs`。

「保存渠道」只保存所编辑的渠道。星标代表当前默认模型。选择其他已保存渠道后点「切换到此渠道」，或直接在工作台选择。调用记录按文件内容归类，同一文件的多次翻译和术语请求可以一起查看。无文档的渠道测试和模型探测单列。历史任务已清理时，无法再确定内容相同的记录按任务分别显示。

## 安装与升级

正式安装沿用 2.9.3 的安装标识和 GitHub Releases 更新协议，使用已配置的 `PDF2ZH_HOME`，否则使用 `%LOCALAPPDATA%\PDFMathTranslate`。升级前请先退出旧版和预览版。无标题栏窗口的拖动区域需要 [Microsoft Edge WebView2 Runtime 123.0.2420.47 或更新版本](https://learn.microsoft.com/en-us/microsoft-edge/webview2/release-notes/sdk/1-0-2420-47)。安装器在替换文件前检测运行时。新版使用 Rust 和 WebView2，不再提供 WPF 备用界面。首次安装需准备排版资源，翻译仍需要配置模型渠道。

构建正式安装包时，在下方脚本参数后加 `-Stable`，使用干净的已提交源码、原版运行时和指定的 ISCC。版本由 `Cargo.toml` 读取，输出安装包和构建报告写入 `dist/rust-stable-*`。省略该开关只会生成独立预览。正式包不含预览数据、便携标记或个人密钥，版本清单将启用正式更新检测。三篇论文及普通文档的已知限制见[排版实测](../../docs/verification/native-desktop/rust-reading/README.md)。

这个目录是 Windows x64 桌面程序的另一套入口。Rust 负责 Win32 窗口、WebView2、本机文件选择、后端进程、任务事件、渠道和导出。窗口内直接加载 EasyUI 的本地 React 组件与 Framer Motion，沿用原工作台的组件和交互。运行时无需 Node、.NET 或 WPF，需要系统已有 WebView2。原有 WPF 发布脚本仍独立可用。

翻译继续通过专用管道启动随包的 CPython 3.12.13 与 BabelDOC 0.6.2。本机接口使用每次启动生成的令牌。任务进程、Python 依赖、布局模型与字体仍占用磁盘和内存。桌面主进程的工作集不能代表整套软件用量。

Rust 动态库负责行聚类、页面字形归属、版面输入张量、版面缓存、矩阵与分数线识别、行内数学括号和占位符保护。锁定的 CPU 模型在推理时保留页面像素和缩放，缩减人工灰边，结果缓存在 `home/.cache/pdf2zh/layout-v2`。旧版缓存不混用。云端大模型仍按整段接收内容。详见[三篇旧论文的空缓存实测与限制](../../docs/verification/native-desktop/rust-first-pass/README.md)。

## 2.10.0 发布后的分支

分支将版面模型的缩放尺寸、灰边填充、置信度筛选和坐标还原移入 Rust。OpenCV 直接缩放 RGB 数据，Rust 将其转换为模型所需的 BGR 平面。桌面确认框使用 EasyUI SettleModal，进度使用 Base UI Progress。详见[分阶段测量与界面检查](../../docs/verification/native-desktop/rust-layout-input/README.md)。这些后续改动未包含在已发布的 2.10.0 安装包中。

## 独立预览版使用方法

从可写的非系统盘目录运行 `app/PDFMathTranslate.exe`。安装器使用独立应用标识，默认放在安装器所在目录下的 `PDFMathTranslate-Rust`。请先关闭现有桌面版。两个版本共享单实例锁，预览版不自动安装正式更新。预览版保留单独的数据目录，需要在模型渠道页配置自己的服务。

在没有显式设置 `PDF2ZH_HOME` 时，`portable.marker` 使用户数据位于程序旁的 `home`，包括 WebView2、文档、下载、模型与字体、翻译历史、术语和临时文件。Windows 仍可能产生系统缓存。安装器不含模型和字体，首次使用可在设置里准备资源。卸载保留用户数据。

在工作台的「页码与输出」中勾选「提取术语」。成功提取的有效词表保存在 `home/.cache/pdf2zh/paper-glossaries`。同一 PDF 改名不影响复用，修改内容、语种或提取配置会分别处理。全文词表支持按页重译，分段结果仅用于相同页范围。指定手动词表或忽略缓存时不走自动复用。复用记录随任务保存，仍可在文档输出单独保存术语 CSV。清除任务历史不会删除独立的词表缓存。要重置自动复用，可关闭应用后备份并移走该目录。正文另有 SQLite 缓存。

## 在非 C 盘构建

从仓库根目录的独立 PowerShell 7.4+ 进程执行。需要 Git、Python 3.12+、Node/npm、x86_64-pc-windows-gnu 的 stable Rust、Clippy、rustfmt、LLVM-MinGW 的 windres 与 dlltool。此次使用 Rust 1.100.1、LLVM-MinGW 20261202、Inno Setup 6.7.1。GNU 构建在此目录执行以加载 `.cargo/config.toml` 中的 LLD 设置。将工具链和包缓存放在非系统盘，GNU 链接器临时路径建议使用 ASCII 字符。

```powershell
$env:CARGO_HOME='D:\rust\cargo'
$env:RUSTUP_HOME='D:\rust\rustup'
$env:Path="$env:CARGO_HOME\bin;D:\rust\llvm-mingw\bin;$env:Path"
./build/build-rust.ps1 -RuntimePayload D:\runtime\pdfmathtranslate-2.9.3 -CacheRoot D:\rust -Iscc D:\inno\ISCC.exe
```

省略 `-Iscc` 仅生成便携目录。已有与锁文件匹配的前端依赖时可指定 `-ReuseWebModules`。每次构建写入独立的 `dist/rust-preview-*` 目录，先校验原始 2.9.3 的 owned-files.tsv，再按清单校验并复制 Python 运行环境，重新应用锁定补丁，当前产品源码取自 Git 跟踪的文件。无需复制旧的配置、模型、.NET 或 WPF。初始输入须是与 `docs/verification/native-desktop/windows-2.9.3/build-report.json` 一致的已解包目录。输出报告中安装体积不含首次启动产生的数据。

如已有离线资源，打包完成且首次运行之前，可用以下命令将锁定的 182 个文件复制到本机预览目录。它会校验大小与 SHA3-256，不会复制用户数据库。

```powershell
python -B build/seed-rust-assets.py --app $app --assets $babeldocCache
```

## 复测

- `cargo test --locked` 验证宿主逻辑。独立集成测试由 `python -B tests/native/rust-workflow.py --payload $app --assets $babeldocCache --test-exe $rustTestBinary` 启动，参数是 cargo test 输出中列出的测试程序路径。使用本地模拟的 OpenAI 兼容服务、隔离目录及真实 Python/BabelDOC。它不访问付费服务。
- `tests/native/rust-window.ps1 -Payload $app -Assets $babeldocCache -Sample $pdf` 用 Windows UI Automation 操作桌面窗口。选择测试用长文件名 PDF，运行前关闭其他实例。
- 用便携目录的 Python 设置 `PYTHONPATH` 指向 `uv-tools/pdf2zh-next/Lib/site-packages`，`USERPROFILE` 和 `HOME` 指向有离线资源的测试目录，再运行 `tests/native/babeldoc-layout.py` 和 `tests/native/babeldoc-legacy-formulas.py --font <cmmi10.ttf>`。字体使用 Matplotlib 自带的测试字体。用原 2.9.3 运行环境对照时添加 `--baseline`。

## Rust 排版预览与全文对比

构建便携目录时同时指定 `-PreviewEngineWheel <BabelDOC 0.8.2 cp311-abi3-win_amd64 的 wheel 路径>` 和 `-PreviewPyMuPDFWheel <PyMuPDF 1.26.7 cp310-abi3-win_amd64 的 wheel 路径>`。脚本校验两份 wheel 的哈希，并从固定提交构建 Brayer。BabelDOC 0.8.2 需要 PyMuPDF 1.26.7 或更高的 1.x，随包兼容引擎仍使用 1.25.2。新版 PyMuPDF 只装进 Rust 预览目录，不替换兼容运行时。预览缺少套件就不选用 Rust IL 工作进程。预览依赖仅供本地验证，不能与 `-Iscc` 或 `-Stable` 合用。工作台选择英语到简体中文、全部页面、仅双语对照时，可在页码与输出中试用。自动术语提取支持与正文相同的 OpenAI 兼容渠道。自定义词表、单独术语渠道、其他输出与特殊排版参数等仍需兼容引擎。引擎在请求前选定，失败后不会自动在第二个引擎重复请求。

上游 [BabelDOC](https://github.com/funstory-ai/BabelDOC/blob/main/docs/release-notes/v0.7.0.md) 已将 PDF 解析、版面与段落处理、排版及写出迁移到 Rust，仍由 Python 提供模型和翻译服务接口。[Brayer](https://github.com/Snowyyyyyy1/brayer) 则是独立的纯 Rust 引擎。两者不是兼容引擎的等价替换，不能仅凭支持某项功能就默认切换。扫描件、复杂表格、公式重叠、跨栏阅读顺序和多种双语输出仍须逐项验证。

`tests/native/babeldoc-rust-parity.py <0.6.2 的 Python> <0.8.2 的 Python> <新输出目录>` 用同一份合成双页 PDF、实际版面模型和固定词句替换分别生成单语和双语输出，不调用翻译供应商。也可用 `--source <论文.pdf>` 对真实论文运行固定术语替换。测试记录请求哈希、逐页尺寸、文本、链接、书签及 144 dpi 像素差异。只把旧版虚拟空格 U+0001 与新版普通空格的差异单独记为信息，其余差异均需审阅，不能将像素差异直接判成质量下降。两套解释器须各自安装对应版本及依赖（旧引擎使用锁定的 `bitstring==4.3.1`、`PyMuPDF==1.25.2`），并预置字体与版面模型以避免运行时下载。此测试只比较上游引擎，不替代打包后的 Windows 工作流和论文样本验收。

Rust 核心负责文档排队、取消和保存状态判定、术语缓存校验。Python 控制服务继续管理持久化和兼容调用。按文章复用术语时会匹配论文摘要、语言、模型与排版参数。忽略缓存或使用外部词表时跳过复用。

用预览目录的 Python 和上文的 PYTHONPATH，另备 psutil、SentencePiece、ONNX Runtime 和 PyMuPDF。将 `PDFMATH_BENCH_ROOT` 指向含 `papers` 和 `models` 的测试目录，使用 legacy-mt 的 OPUS-MT 英中量化模型与三篇公开论文。`$testHome` 为含 `.cache/babeldoc` 离线资源的隔离目录，`$results` 为新目录。

```powershell
$env:PDF2ZH_ORT_DYLIB="$app/uv-tools/pdf2zh-next/Lib/site-packages/onnxruntime/capi/onnxruntime.dll"
& $python -B tests/native/legacy-mt/brayer.py $results --home $testHome
& $python -B tests/native/dual-engine-audit.py "$env:PDFMATH_BENCH_ROOT/papers" $results --render "$results/render" --check
```

逐篇清空译文缓存，计时含工作进程启动，不含模型预加载。峰值数组依次为工作进程、工作进程与本地模型服务的合计工作集字节数，每 100 毫秒采样。全文测量关闭自动提词，词表另用工作流测试验证。审查脚本检查译文侧的数学字体字形、公式截图、已知漏译标题和占位符。连续六个相同拉丁单词只提示复核，可能来自参考文献。上述检查不能判定译文语义是否准确。

### 独立 Rust 预览程序

在 Linux 上安装 Git、Rust、C 编译器、pkg-config 和 OpenSSL 开发包。在仓库根目录运行以下命令。构建脚本获取与 Windows 打包脚本相同的 Brayer 提交，应用项目补丁并按 Cargo.lock 编译。目标目录须尚未创建。开发测试可设置 PROFILE=dev。

```sh
build/build-native-worker.sh ./native-preview
./native-preview/pdfmath-brayer --inspect paper.pdf
```

`--inspect` 逐页输出 JSON，包含页号、页面边界、非空白字符数和行数，无需翻译服务或版面模型。它不验证公式语义或最终渲染。

`--native` 从标准输入读取一行 JSON。仅支持整篇英译简中和 OpenAI 兼容服务。通过管道传入下列字段，避免将服务密钥写入命令行或仓库。服务会收到待翻译内容。

| 字段 | 值 |
| --- | --- |
| input | 原始 PDF 路径 |
| output | 尚不存在的绝对目录路径，父目录须存在 |
| mode | mono、dual 或 both |
| base_url | 服务根地址，使用 HTTPS 或本机回环 HTTP，省略 chat/completions |
| model | 服务模型名称 |
| api_key | 对应服务的密钥 |

程序仅在质量检查通过后发布 result 目录。失败时返回非零退出码，不自动切换引擎。工作目录 work 会保留含原文、译文的中间文件，包括单语任务用于质量检查的对照文件。单语 PDF 在组装阶段仅写入译文侧图层，保留公式和图形。不要将 work 作为交付物。预览阶段建议用 PDF2ZH_NO_BRIEF=1 禁用额外的摘要请求。

字体从 ~/.cache/babeldoc/fonts 读取，需准备 SourceHanSansCN 和 SourceHanSerifCN 的 Regular、Bold 四款 TTF。复杂页面还需 ~/.cache/babeldoc/models 下的版面模型，扫描件需要 OCR 模型。通过 PDF2ZH_ORT_DYLIB 指向相容的 ONNX Runtime 动态库。命令行本身不调用 Python。原 EasyUI 桌面仍使用 Python 控制服务。只有在新构建的 rust-preview 目录中额外创建 native-mono-enabled 空文件时，符合既有 Brayer 限制的单语或同时输出任务才会走这条路径。旧版程序不支持此标记。

### 验证范围

- 在 Linux 上通过 PROFILE=dev 构建，运行 `python tests/native/standalone-parity.py ./native-preview/pdfmath-brayer`。测试进程使用 PyMuPDF 和本机固定响应服务，Rust 子进程的 PATH 为空。11 页不同宽度的合成文档覆盖跨分块合并、原文残留检查和已有目录拒绝覆盖。三种模式的译文侧在 144 dpi 逐像素一致。
- 对 math/0209272、math/0302270、math/9902004 运行独立程序的 --inspect，共 90 页均有文字及行记录，页宽高与 PyMuPDF 一致。另用 `python tests/native/parser-parity.py <核心动态库> <PDF路径...>` 比较兼容路径的内容流与原版 BabelDOC 0.6.2。90 页均一致，另有 1000 组嵌套字典和 1000 组字号样本。
- 这些检查未证明与桌面兼容引擎的译文排版一致。真实论文整译、扫描件、链接与书签保留、Windows 桌面端到端测试仍需验收。正式版默认引擎保持不变。

### 原版数学保护代码复核

基准为 BabelDOC 0.6.2 官方 wheel 加本仓库 13 组锁定补丁。用 build/apply-engine-patches.py 核对补丁前后的文件散列。独立引擎为 Brayer d45e6480 加 brayer-desktop.patch。以下是源码和定向测试的结果，不代表完整译文等价。

| 原版保护 | 独立 Rust 路径及差距 |
| --- | --- |
| 0005 的 formular_helper.is_formulas_font 识别缺少 ToUnicode 的旧 TeX 字体 | 在行内判断中解码 BASE64、去子集前缀并匹配专用字体族。保留原有的整页模型选择条件。原版字体用例中排除 None 后的 21 个名称，修改前基础分类有 10 个差异，修改后逐项一致。 |
| 0006 的 StylesAndFormulas._is_fraction_bar 检查横线两侧墨迹并排除表格线 | Brayer 的 promote_fraction_spans 检查横线与上下文字的位置。两套阈值不同。旧分数样本的 x、y、横线保留，但两侧正文拆成两个请求项，尚未证明行内整体重排等价。 |
| 0008 的 il_translator 在覆盖段落前核对公式对象及数量，异常时重试或保留原文 | Brayer 的 batch_flaw 检查模型响应。补充最终 restored 阶段重复、缺失和越界编号的计数，将其传入分块报告，工作进程拒绝发布异常结果。拒绝整份输出和原版逐段回退仍有差异。 |
| 0009 在段落识别前调用 protect_matrices，通过两侧高括号及内部数学字形把误判的表格改成独立公式 | 兼容路径已有 engine/src/matrix.rs，独立程序未找到相同的调用路径。不能把兼容核心的测试算作独立程序的矩阵验收。 |
| 0011 中的 _find_optimal_scale_and_layout 逐级调整字号并保留兼容排版 | Brayer 的 place_on_lines 按各行可用宽度、基线和最小缩放检查能否放下。两者折行和缩放策略不同。 |

复测 tests/native/babeldoc-legacy-formulas.py 生成的两个无 ToUnicode 样本，使用 Matplotlib 的 cmmi10.ttf 及本机模拟翻译。上下标样本的 x、i、2 共用一个占位符，原始相对偏移 (8,4)、(14,-6) 在输出中为 (4.8,2.4)、(8.4,-3.6)。分数样本中分子和分母基线分别为 94 和 107，横线位于 97，宽 13。尚需对比整段流畅度、真实模型译文和复杂矩阵。
