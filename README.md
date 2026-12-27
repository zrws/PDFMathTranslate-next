# PDFMathTranslate-next · Rust 桌面版

在 Windows 上打开 PDF、选择翻译渠道和语种，即可生成单语译文、左右对照或逐页对照的 PDF。Linux 可用同一套命令行和本地 Web 界面。

**Windows x64 · v2.11.2**　[下载安装版](https://github.com/zrws/PDFMathTranslate-next/releases/download/v2.11.2/PDFMathTranslate-Setup-2.11.2.exe) · [下载便携版](https://github.com/zrws/PDFMathTranslate-next/releases/download/v2.11.2/PDFMathTranslate-2.11.2-windows-x64.zip) · [发行说明与校验值](https://github.com/zrws/PDFMathTranslate-next/releases/tag/v2.11.2)

当前开发分支为 [codex/rust-easyui-desktop](https://github.com/zrws/PDFMathTranslate-next/tree/codex/rust-easyui-desktop)。本次重写从 [800c09e](https://github.com/zrws/PDFMathTranslate-next/commit/800c09e3c4d4e1eb3575c664082d8006030860c6) 开始。该提交仍通过 Python 排版。核对新版时请检查程序的版本输出是否带 `(Rust)`。

## 我们的贡献

**[zrws / PDFMathTranslate-next](https://github.com/zrws/PDFMathTranslate-next/tree/codex/rust-easyui-desktop) 项目组**在已有的 Rust 窗口和 EasyUI 页面基础上，将文档处理和翻译调度从 Python 迁移到了 Rust。现在，Windows 安装版和便携版都无需安装 Python，就能完成从导入论文、识别扫描页到排版和保存译文的全过程。

| 我们做了什么 | 对使用者的影响 |
| --- | --- |
| 将文档处理移入独立的 Rust 工作进程，分页读取、分块渲染，复用 PDF 和字体数据 | 大文档处理时减少重复分配，任务结束后释放模型和页面内存 |
| 改进公式裁切、上标与脚注定位、双语页生成及链接重定位 | 在单语和双语 PDF 中保留更多原有数学符号与可点击引用 |
| 接入 24 种翻译引擎，统一渠道配置、请求限速、术语提取和调用记录 | 可按任务选择渠道，查看正文与术语的用量，复用已有术语表 |
| 将七个桌面页面与本机服务连接，补上草稿保护、历史恢复和输出校验 | 能批量提交、跟踪进度、切换原译文预览，重启后继续查看结果 |

[查看本项目的改动、提交和内存测试](SOURCES.md#我们的贡献) · [对照本次迁移前后的代码](https://github.com/zrws/PDFMathTranslate-next/compare/800c09e3c4d4e1eb3575c664082d8006030860c6...codex/rust-easyui-desktop)

## Windows 版的内核与页面来源

- **PDF 内核**基于 [Snowyyyyyy1/brayer](https://github.com/Snowyyyyyy1/brayer/tree/d45e6480f967d2ef297143c93582a11942a15f87) 改编。我们在本仓库接入 Rust 文档工作进程，并调整 PDF 读写、内存管理、公式保护、OCR 和译文排版。
- **桌面页面**用 React 和 TypeScript 编写，采用 [Suraj Maurya 的 EasyUI 组件](https://github.com/Surajmaurya1/easyui/tree/bffca39c47c9d212356ba62cc8bee7571c7adc82)。[工作台、模型渠道和任务等页面](desktop/EasyUi.Web/src/main.tsx) 由本项目组合实现，经 WebView2 显示在 Rust 窗口中。
- **翻译流程**沿用 [PDFMathTranslate-next](https://github.com/PDFMathTranslate-next/PDFMathTranslate-next) 的配置和使用方式，部分公式字体规则参照 [BabelDOC](https://github.com/funstory-ai/BabelDOC) 改写。

[来源、版本与修改说明](SOURCES.md) · [项目许可 AGPL-3.0](LICENSE) · [第三方许可与资源](build/RUST_NOTICES.md)

## Windows 版的验证范围

Windows x64 安装版和便携版的测试覆盖 WebView2 窗口、系统文件选择器、模型探测、短请求测试、术语提取、翻译、保存和原译文预览。测试使用本机模拟的 OpenAI 兼容接口。各服务商的在线权限、限流和译文质量取决于实际账号和模型。详见[桌面联调方法](tests/native/rust-easyui.md)。

已知限制包括密集表格中的型号可能被翻译、表头错位和个别模型在译文中添加多余符号。重要文档请对照原文复核。

## 选择下载包

本次仅发布 Windows x64。日常使用可运行安装程序。需要独立存放程序和数据时，请将便携版完整解压到可写目录。两个包都包含版面分析模型、字体、OCR 资源和对应源码 `licenses/source.zip`。GitHub 自动生成的 Source code 压缩包不含编译好的程序。更新清单 `latest.json` 供安装版使用。

**旧版用户请先[备份并选择迁移方式](使用说明.md#从旧版升级)。** 旧 Python 版也有名为 `pdf2zh` 的命令。请在新版程序目录中使用 `.\pdf2zh.exe` 或 `./pdf2zh`，先核对 `--version` 带有 `(Rust)`。使用新版无需安装原来的 Python 包。

## 快速使用

**Windows x64**　解压完整便携包到可写目录，保留文件之间的相对位置，双击 `PDFMathTranslate.exe`。需要 Microsoft Edge WebView2 Runtime 123.0.2420.47 或更新版本。缺少运行时时也可用 `.\pdf2zh.exe --gui` 打开本机浏览器界面。未附带 VC 运行库的包还需要 [VC++ x64 运行库](https://aka.ms/vs/17/release/vc_redist.x64.exe)。

**Linux x64（自行构建）**　运行环境需要 glibc 2.35 或更新版本、libstdc++、OpenSSL 3 和系统根证书。进入含 `pdf2zh` 的目录，运行 `./pdf2zh --gui --server-port 0`，用浏览器打开终端显示的本机链接。按 Ctrl+C 关闭。

**浏览器界面**　在“设置”里选择服务、模型和凭据，校验所需资源，上传 PDF 并提交翻译。完成后在“文档输出”中下载。详细步骤见 [Web 使用说明](webui/README.md)。

**Windows 桌面工作台**

1. 在“模型渠道”里选择服务。使用兼容接口时填写地址、模型名称和密钥。支持连接测试的渠道可先测试再保存。
2. 准备字体、版面模型和需要的 OCR 模型。带资源的便携包可直接校验本地文件。
3. 按 Ctrl+O 或拖入 PDF，选页码、语种和保存位置。文档较多时可以按文件名搜索。搜索只改变显示范围，提交仍包含全部待译文档。内存紧张时选节能档。
4. 在任务队列中查看进度，完成后进入文档输出。重名文件会另存版本。

**本机排版与翻译服务是两件事。** 字体、版面检测、文字识别和 PDF 写出可在本机运行。使用在线翻译渠道时，待翻译文本和相关上下文会发送至该渠道。选择本地模型并在本地备齐资源后可以离线运行。若另行配置远程排版服务，页面图像也会发给该服务。

~~~powershell
.\pdf2zh.exe --version
.\pdf2zh.exe --help
.\pdf2zh.exe --gui --server-port 0
.\pdf2zh.exe --config-file .\paper.toml --resource-tier eco --pages 1,3-5 --lang-out zh-CN --no-mono .\paper.pdf
~~~

[使用说明](使用说明.md) · [构建与打包](build/rust-distribution.md) · [本地 Web 模式](webui/README.md) · [Python 接入](bindings/python/README.md) · [验证与内存对照](docs/verification/native-desktop/rust-native/README.md)

## 运行方式

Windows 窗口、后端服务、任务队列、命令行、翻译渠道、PDF 读写和排版逻辑由 Rust 实现。桌面界面使用随程序内嵌的 EasyUI 与系统 WebView2，模型通过 ONNX Runtime CPU 推理。常规发行包无需安装 Python、.NET SDK、Node.js 或外部 PDF 工具。构建与比对测试仍有独立的工具依赖。选用 CLI 翻译器等外部服务时，仍需准备对应程序。

- 文档任务在独立进程内执行。默认同时处理一份文档，按资源档位分组排版，处理完回收模型和页面内存。
- 原文和译文复用不可变的 PDF 数据。输出阶段合并相同资源，逐个压缩写出。低内存档会限制本地线程数和 API 并发。
- 支持公式和行内样式保护、混合扫描与文字页、自动术语提取、手工 CSV、正文与术语分流、历史重试和版本保存。不同字体、版面与模型的还原质量请以实际文档为准。
- 通过 `pdf2zh translate-json` 接入文档翻译，通过 `pdf2zh provider-json` 接入文本服务。已有 Python 应用可选装轻量客户端。

## 源码

~~~bash
git clone -b codex/rust-easyui-desktop https://github.com/zrws/PDFMathTranslate-next.git
cd PDFMathTranslate-next
~~~

本地交付的补丁或源码包可能包含尚未推送到远端分支的提交。请以随包记录的提交和校验值为准。

| 目录 | 内容 |
| --- | --- |
| [desktop/RustHost](desktop/RustHost/README.md) | Windows 宿主、命令行、本机服务、文档引擎与 Cargo 锁 |
| [desktop/EasyUi.Web](desktop/EasyUi.Web) | Windows 工作台源码，编译时嵌入 |
| [webui](webui) | 浏览器工作台，静态文件随本地服务嵌入 |
| [bindings/python](bindings/python) | 原有配置模型和高层翻译 API 的客户端 |
| [build](build) | 依赖校验、资源准备、便携包及 Inno Setup |
| [tests/native](tests/native) | 输出核查、协议、窗口、兼容性与内存测试 |
| [source](source) | 原 Python 代码、配置定义与对照基线 |
| [launcher](launcher) 和 [desktop](desktop/README.md) 中的旧项目 | 旧版 C#、WPF 源码与历史构建入口 |

## 许可与致谢

本项目以 [GNU AGPL v3](LICENSE) 开源。感谢上述项目的作者与贡献者。各上游组件、字体、模型和运行库保留各自的版权和许可。再分发时请阅读[来源说明](SOURCES.md)和[分发说明](build/RUST_NOTICES.md)，一并提供相应的源码、构建说明和许可声明。
