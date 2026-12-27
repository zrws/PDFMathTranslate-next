# Windows Rust 桌面版的来源与修改说明

本项目维护 [zrws/PDFMathTranslate-next](https://github.com/zrws/PDFMathTranslate-next) 的 Windows 桌面分支。以下说明对应 2026 年 12 月的 Rust 迁移。各上游项目由各自的作者和贡献者维护，本分支的集成、修改和发行由本项目负责。

## PDF 处理内核

[Brayer](https://github.com/Snowyyyyyy1/brayer/tree/d45e6480f967d2ef297143c93582a11942a15f87) 提供 Rust PDF 解析、渲染、版面分析与重排基础。上游版本为 `d45e6480f967d2ef297143c93582a11942a15f87`，版权归 Brayer 贡献者所有。

- 本仓库在 [8e61c45](https://github.com/zrws/PDFMathTranslate-next/commit/8e61c45f230793dc97aa574e22e74c67ff50d371) 引入上游库，省略其独立命令行和服务入口。后续修改见[本地源码](desktop/RustHost/vendor/brayer)与[引擎改动记录](desktop/RustHost/vendor/brayer/UPSTREAM.md)。
- 本项目增加分页读取、共享不可变 PDF 数据、流式写出、分段预览和模型回收，调整公式、链接、表格、OCR 及多语种排版。独立工作进程接入本项目的[翻译服务、渠道、缓存及任务队列](desktop/RustHost/service/src)。
- Brayer 原始代码可选择 [MIT](desktop/RustHost/vendor/brayer/LICENSE-MIT) 或 [Apache-2.0](desktop/RustHost/vendor/brayer/LICENSE-APACHE) 许可。请同时保留 [NOTICE](desktop/RustHost/vendor/brayer/NOTICE)。本项目的改编版还包含 AGPL 代码与 [Adobe CMap 数据](desktop/RustHost/vendor/brayer/LICENSE-ADOBE-CMAP)，具体组合见 [Cargo.toml](desktop/RustHost/vendor/brayer/Cargo.toml)。

## Windows 页面

[EasyUI](https://github.com/Surajmaurya1/easyui/tree/bffca39c47c9d212356ba62cc8bee7571c7adc82) 提供导航栏、文件选择区、模型选择器、表格和弹窗等组件。上游版本为 `bffca39c47c9d212356ba62cc8bee7571c7adc82`。Copyright (c) 2026 Suraj Maurya，使用 [MIT 许可](desktop/EasyUi.Web/EASYUI-LICENSE)。

- [组件来源清单](desktop/EasyUi.Web/upstream.json) 记录组件下载地址、上游校验值和本地改动。本项目对中文标签、无障碍名称、窄窗口导航、窗口控制按钮及文件导入方式等进行了适配。
- 本项目用 React 和 TypeScript 组织[七个工作页面](desktop/EasyUi.Web/src/main.tsx)，包括翻译工作台、文档输出、术语表、任务队列、模型渠道、调用记录和设置。详情见[高级设置](desktop/EasyUi.Web/src/AdvancedSettings.tsx)与[调用记录](desktop/EasyUi.Web/src/CallHistory.tsx)。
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
