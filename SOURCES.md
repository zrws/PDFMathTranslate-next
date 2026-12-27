# Windows Rust 桌面版的来源与修改说明

本项目维护 [zrws/PDFMathTranslate-next](https://github.com/zrws/PDFMathTranslate-next) 的 Windows 桌面分支。以下说明对应 2026 年 12 月的 Rust 迁移。各上游项目由各自的作者和贡献者维护，本分支的集成、修改和发行由本项目负责。

## 我们的贡献

**zrws / PDFMathTranslate-next 项目组**在原有 Windows 桌面分支上推进 Rust 迁移。我们保留原有的 PDF 翻译工作方式，将桌面程序接入本机 Rust 服务，并对引擎、页面交互和发行包做了以下改动。

| 工作 | 本项目实现或改进的部分 | 可核查的提交 |
| --- | --- | --- |
| 文档翻译 | 将桌面任务、配置与渠道请求交给 Rust 服务，为每份文档启动独立工作进程。保留原有配置与可选的 Python 客户端接口 | [服务与工作进程](https://github.com/zrws/PDFMathTranslate-next/commit/556b1f979376a420740c9b8182dada8afdb9bc86)、[配置兼容](https://github.com/zrws/PDFMathTranslate-next/commit/69f4225e66b68f9e48e72f7f9735cea415e44e2d) |
| PDF 与内存 | 分页处理文档，按区域渲染大图，流式读取矢量指令，在多个页面和输出文件之间复用不可变数据 | [分页与排版](https://github.com/zrws/PDFMathTranslate-next/commit/d18397e2e35ec3b8110e4a3e643cf4a618e51d94)、[大图渲染](https://github.com/zrws/PDFMathTranslate-next/commit/93da2696001ec25c76fc2455bf858c91ed319d23)、[矢量指令](https://github.com/zrws/PDFMathTranslate-next/commit/7c8d723d2f4c2c08619729e1a1603dd3ce11b625) |
| 论文版面 | 分离公式字形，减少复制时的重字，调整脚注和链接在译文中的位置，保护扫描页的 OCR 文字层 | [公式复制](https://github.com/zrws/PDFMathTranslate-next/commit/6a12b07e90026da60ff46e1f0809d1f581e9287d)、[脚注定位](https://github.com/zrws/PDFMathTranslate-next/commit/3f288307b534f308807d9687eaf9f528f62dab23)、[引用链接](https://github.com/zrws/PDFMathTranslate-next/commit/f225ecb673358722ec5ef9c0b45880fea1a75e27)、[OCR](https://github.com/zrws/PDFMathTranslate-next/commit/57feb6d3a1561606d5684937591f9806b6849e1a) |
| 渠道与工作台 | 统一连接测试和翻译时的凭据检查，本机地址绕过代理。修改连接配置后使旧测试结果失效，切换渠道时保护未保存的内容 | [渠道请求](https://github.com/zrws/PDFMathTranslate-next/commit/574489a91549e479789c66736e38ea7ec0e7ff18)、[桌面交互](https://github.com/zrws/PDFMathTranslate-next/commit/2f1aae7e337a173b9317fc8a60f2177aa24d2a20) |
| 队列与交付 | 共享未变动的任务行，增量推送进度。将程序、资源校验、对应源码和许可打包，编写 Windows 联调测试 | [队列更新](https://github.com/zrws/PDFMathTranslate-next/commit/38338fbd044d3c571c20cb5d83aa5b9fa6682f56)、[打包校验](https://github.com/zrws/PDFMathTranslate-next/commit/40a58fa17c42f41b4435765fe91b3d528cc3f1ab)、[联调脚本](tests/native/rust-easyui-scenario.cjs) |

本次 Windows 桌面更新保留顶部导航和双栏工作台，由本项目实现[分区滚动与输入层次](https://github.com/zrws/PDFMathTranslate-next/commit/d9e1b3b7674b562323280cb57901f21f04bcc829)、[预览图像分块处理与取消状态同步](https://github.com/zrws/PDFMathTranslate-next/commit/68c7761ab574e5bfa2d1cf8c0a7b8190e43a642d)、[专注阅读和长列表按需渲染](https://github.com/zrws/PDFMathTranslate-next/commit/2f2b5ef6f865a728cb33842ec5c27863a4bd089b)以及[翻页边界焦点修复](https://github.com/zrws/PDFMathTranslate-next/commit/03fd6214a4cd5c9363e0b924297138d0ee1c93c7)。[桌面交互测试](tests/native/easyui-layout.cjs)覆盖页面布局、键鼠操作、请求延迟、保存与删除确认。

### 一项可复核的内存改进

我们在桌面任务队列中复用未变化的任务行。测试保留 500 个活动任务和 50 个已完成任务，连续更新同一任务 40 次。在向界面发送进度的场景中，任务表、待发送消息和增量数据的堆内存峰值从 6,199,587 字节降至 4,032,682 字节，下降 **34.95%**。该数字只衡量队列相关分配，未计入 WebView2、网络或 PDF 工作进程。

[测试数据](docs/verification/native-desktop/rust-native/queue-allocations.json) · [复测脚本](tests/native/rust-queue-memory.py) · [原版功能与 Rust 实现对照](docs/verification/native-desktop/rust-native/mapping.md)

## PDF 处理内核

[Brayer](https://github.com/Snowyyyyyy1/brayer/tree/d45e6480f967d2ef297143c93582a11942a15f87) 提供 Rust PDF 解析、渲染、版面分析与重排基础。上游版本为 `d45e6480f967d2ef297143c93582a11942a15f87`，版权归 Brayer 贡献者所有。

- 本仓库在 [8e61c45](https://github.com/zrws/PDFMathTranslate-next/commit/8e61c45f230793dc97aa574e22e74c67ff50d371) 引入上游库，省略其独立命令行和服务入口。后续修改见[本地源码](desktop/RustHost/vendor/brayer)与[引擎改动记录](desktop/RustHost/vendor/brayer/UPSTREAM.md)。
- 本项目增加分页读取、共享不可变 PDF 数据、流式写出、分段预览和模型回收，调整公式、链接、表格、OCR 及多语种排版。独立工作进程接入本项目的[翻译服务、渠道、缓存及任务队列](desktop/RustHost/service/src)。
- Brayer 原始代码可选择 [MIT](desktop/RustHost/vendor/brayer/LICENSE-MIT) 或 [Apache-2.0](desktop/RustHost/vendor/brayer/LICENSE-APACHE) 许可。请同时保留 [NOTICE](desktop/RustHost/vendor/brayer/NOTICE)。本项目的改编版还包含 AGPL 代码与 [Adobe CMap 数据](desktop/RustHost/vendor/brayer/LICENSE-ADOBE-CMAP)，具体组合见 [Cargo.toml](desktop/RustHost/vendor/brayer/Cargo.toml)。

## Windows 页面

[EasyUI](https://github.com/Surajmaurya1/easyui/tree/bffca39c47c9d212356ba62cc8bee7571c7adc82) 提供导航栏、文件选择区、模型选择器、表格和弹窗等组件。上游版本为 `bffca39c47c9d212356ba62cc8bee7571c7adc82`。Copyright (c) 2026 Suraj Maurya，使用 [MIT 许可](desktop/EasyUi.Web/EASYUI-LICENSE)。

- [组件来源清单](desktop/EasyUi.Web/upstream.json) 记录组件下载地址、上游校验值和本地改动。本项目对中文标签、无障碍名称、窄窗口导航、窗口控制按钮及文件导入方式等进行了适配。
- 本项目用 React 和 TypeScript 组织[七个工作页面](desktop/EasyUi.Web/src/main.tsx)，包括翻译工作台、文档输出、术语表、任务队列、模型渠道、调用记录和设置。详情见[高级设置](desktop/EasyUi.Web/src/AdvancedSettings.tsx)与[调用记录](desktop/EasyUi.Web/src/CallHistory.tsx)。
- [Base UI](https://github.com/mui/base-ui) 的 Dialog、Popover、Progress 和 Tooltip 负责专注预览、选模浮层、进度和快捷键提示。[Motion](https://github.com/motiondivision/motion) 驱动界面过渡。[TanStack Virtual](https://github.com/TanStack/virtual) 在批量导入时只挂载可见文件和相邻行。三者采用 MIT 许可，图标使用 [Lucide](https://lucide.dev/license)。
- 本项目制作了[导入区的纸张图标](desktop/EasyUi.Web/src/components/DocumentMark.tsx)，实现了[批量搜索和键盘导航](desktop/EasyUi.Web/src/PendingDocuments.tsx)、[原译文分别记页与专注预览](desktop/EasyUi.Web/src/DocumentPreview.tsx)，并对接 Windows 的减少动画偏好。Rust 服务确认取消状态，宿主按块处理预览图像。切换阅读模式时复用当前页并恢复阅读位置。保存结果和删除渠道前会核对页面上的任务或渠道编号，删除术语前会核对当前词表版本。
- 构建时将页面资源嵌入 `PDFMathTranslate.exe`。[Rust 宿主](desktop/RustHost/src) 创建 Win32 窗口，使用 Microsoft WebView2 显示页面。[消息桥](desktop/EasyUi.Web/src/bridge.ts) 将页面操作交给宿主处理。依赖版本由 [package-lock.json](desktop/EasyUi.Web/package-lock.json) 锁定，包内 `licenses` 目录保留 EasyUI 及其他依赖的许可。

## 翻译流程与兼容性

本次迁移从本仓库的 [800c09e](https://github.com/zrws/PDFMathTranslate-next/commit/800c09e3c4d4e1eb3575c664082d8006030860c6) 开始。该版本已经包含 Windows Rust 宿主与 EasyUI 页面，文档处理仍调用 Python。开发时使用以下两个项目作对照。

| 上游项目 | 版本依据 | 使用与改动 |
| --- | --- | --- |
| [PDFMathTranslate-next](https://github.com/PDFMathTranslate-next/PDFMathTranslate-next) | 本仓库保留的 [Python 项目元数据](https://github.com/zrws/PDFMathTranslate-next/blob/800c09e3c4d4e1eb3575c664082d8006030860c6/source/pyproject.toml) 标注 pdf2zh-next 2.9.0，AGPL-3.0 | 参考原有配置、命令行参数、翻译渠道和任务流程，使用 Rust 实现桌面后端。原 Python 源码保留于仓库的 `source` 目录 |
| [BabelDOC](https://github.com/funstory-ai/BabelDOC) | [PyPI 0.6.2](https://pypi.org/project/BabelDOC/0.6.2/)，AGPL-3.0，Copyright (C) 2024 funstory.ai limited | 参照 `formular_helper.is_formulas_font` 改写[公式字体识别](desktop/RustHost/vendor/brayer/src/engine/text_engine/font_rule.rs)。旧版比较使用本仓库的 BabelDOC 补丁 |

原桌面版包含本地修改。上表中的包版本仅标明参考来源，复测时请使用本仓库对应提交。详见[功能与源码对照](https://github.com/zrws/PDFMathTranslate-next/blob/bcf79d2231e5badf71831862a7ed0ff75c978df2/docs/verification/native-desktop/rust-native/mapping.md)。

## 开源与再分发

本分支按 [GNU Affero General Public License v3](LICENSE) 分发，保留[原项目许可](source/LICENSE)。上游组件、字形表、字体、模型、图标和运行库仍适用各自的许可。ONNX Runtime、DocLayout-YOLO、RapidOCR、BabelDOC-Assets、WebView2 及其他资源的来源与许可见[第三方声明](build/RUST_NOTICES.md)。

发布二进制版本时，请向接收者提供与该版本一致的完整对应源码、修改、构建说明及许可。按[构建文档](build/rust-distribution.md)启用 `--include-source` 可将构建所用的源码放入包内 `licenses/source.zip`。通过网络提供修改后的程序时，请依照 AGPL 第 13 条向远程交互用户提供获取对应源码的入口。
