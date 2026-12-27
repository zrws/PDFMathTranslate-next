# PDFMathTranslate Rust 版许可与来源

PDFMathTranslate-next 按 GNU Affero General Public License v3 分发，许可全文见随附的 LICENSE。版本及对应的仓库提交在 version.json 中，构建脚本和说明在源码的 build/rust-distribution.md。源码仓库为 https://github.com/zrws/PDFMathTranslate-next 。若 version.json 中 modified 为 true，该提交是本地构建的起点。对外分发修改版或提供网络服务时，发布者还需向接收者提供实际对应的完整源代码、修改和构建说明，遵守 AGPL 第 6、13 条。

含源码的发行包在程序目录的 `licenses/source.zip` 提供对应的 Rust 程序、界面、构建脚本、依赖清单与许可。ZIP 注释与 version.json 中的 commit 指向同一提交。未附此文件时，请同时取得发布者在下载位置提供的对应源码。

## 我们的贡献

zrws / PDFMathTranslate-next 项目组将文档翻译迁入独立的 Rust 工作进程，改进了大文档内存管理、公式与链接保留、翻译渠道接入和术语复用。我们还将七个 Windows 工作页面接入本机服务，完善了任务队列、用量查询、译文预览和便携版打包。具体改动和上游版本见源码中的 SOURCES.md。

## 程序与组件

- Rust 标准库与第三方组件的许可见 licenses/COPYRIGHT-library.html、licenses/rust-dependencies.txt。依赖版本和哈希见 licenses/Cargo.lock。
- 本程序通过 jpeg-encoder 使用独立 JPEG 小组的部分代码。This software is based in part on the work of the Independent JPEG Group.
- 两个平台的本地 Web 界面包含 Lucide 和 Feather 图标。版权与许可全文见本文末尾。
- 原文令牌统计使用 [tiktoken](https://github.com/goliajp/rust-tiktoken) 的 OpenAI o200k_base 词表。其 MIT 许可见 licenses/rust-dependencies.txt 中的 tiktoken-vocab-openai。tiktoken 上游声明还列出了其他可选词表，本次构建仅启用 vocab-o200k_base。
- 排版及 PDF 处理使用经本地修改的 Brayer，来自 https://github.com/Snowyyyyyy1/brayer 。其 MIT、Apache-2.0 许可、源代码版本及 Adobe 字形表等声明见 licenses/brayer。
- 自定义公式字体分类参照 [BabelDOC 0.6.2](https://pypi.org/project/BabelDOC/0.6.2/) 的 `formular_helper.is_formulas_font` 用 Rust 改写。原作者为 BabelDOC 贡献者，适用 AGPL-3.0，详见本程序 LICENSE 与 licenses/brayer/UPSTREAM.md。
- 中日韩字符映射源于 Adobe CMap Resources 和 Adobe Mapping Resources for PDF，使用 poppler-data 0.4.12 的 cMap 目录。BSD 三条款许可与版权声明见 licenses/brayer/LICENSE-ADOBE-CMAP。重建方式见 build/rust-cmaps.py。
- ONNX Runtime 1.32.0 的原生 CPU 库由 Microsoft 提供，许可和第三方声明见 licenses/onnxruntime。运行库来源与哈希见 licenses/rust-runtime.lock.json。Rust 文档工作进程在加载前设置 ORT_DISABLE_TELEMETRY=1，并在创建环境时调用运行库的遥测关闭接口。该设置仅作用于本程序的排版和 OCR，不修改系统设置，也不控制另行使用的翻译服务。
- Windows 桌面程序使用系统 WebView2 Runtime 和随附的 WebView2Loader.dll。WebView2 SDK 的许可和声明见 licenses/WebView2-LICENSE.txt 及 licenses/WebView2-NOTICE.txt。工作台使用 EasyUI、React、Framer Motion 和 Lucide 等组件，许可见 licenses/EASYUI-LICENSE 和 licenses/THIRD-PARTY-LICENSES.txt。
- Windows 上的 ONNX Runtime 需要 Microsoft Visual C++ x64 运行库。若随附 msvcp140、vcruntime140 系列文件，这些 Microsoft Visual Studio 2022 可再发行文件归 Microsoft Corporation 所有，使用与再分发受适用的 Microsoft 许可条款约束。参见 https://visualstudio.microsoft.com/license-terms/ 和 https://learn.microsoft.com/visualstudio/releases/2022/redistribution 。也可从 https://aka.ms/vs/17/release/vc_redist.x64.exe 安装官方运行库。

## 可选的离线资源

程序可以使用随附或按需下载的排版模型、字体及 OCR 模型。文件校验值和字体版权声明位于 licenses/resources。资源来源和适用条款如下。

- 包内 Noto Sans Math 3.000 和 Noto Sans Symbols 2 2.008 取自 [Google Fonts](https://github.com/google/fonts/tree/d50d12f162efc7bde4ce60f64b03949c56c9f317/ofl)，按 SIL Open Font License 1.1 分发。版权及完整许可见 notosansmath-OFL.txt 和 notosanssymbols2-OFL.txt。Noto Sans Math 字体另含 Copyright 2022 Google LLC. All Rights Reserved.
- https://github.com/funstory-ai/BabelDOC-Assets 提供字体集合。SIL Open Font License 1.1 见 OFL.txt，字体权利人及 NAVER Maru Buri 说明见 fonts.txt。原始字体文件保留自身的版权元数据。
- DocLayout-YOLO DocStructBench 权重来自 https://huggingface.co/wybxc/DocLayout-YOLO-DocStructBench-onnx ，上游项目见 https://github.com/opendatalab/DocLayout-YOLO ，按 AGPL-3.0 提供。
- PP-OCRv6 文字检测与识别模型、文字方向分类模型由 RapidOCR 提供，源自 PaddleOCR。版权归 Baidu 和相关权利人所有。模型文件未经修改。Apache-2.0 全文见 licenses/brayer/LICENSE-APACHE，具体版本、许可与来源参见 licenses/resources/RapidOCR-MODEL_LICENSES.md 和 ocr.lock.json。

## Lucide and Feather

ISC License

Copyright (c) for portions of Lucide are held by Cole Bemis 2013-2023 as part of Feather (MIT). All other copyright (c) for Lucide are held by Lucide Contributors 2025.

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.

---

The MIT License (MIT) (for portions derived from Feather)

Copyright (c) 2013-2023 Cole Bemis

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
