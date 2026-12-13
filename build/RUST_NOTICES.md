# PDFMathTranslate Rust 桌面版

本程序按随附 LICENSE 分发。Python 3.12.13 与 BabelDOC 0.6.2（AGPL-3.0）继续处理翻译与排版。Python 依赖的许可保留在 uv-python 和 uv-tools 下。运行时锁文件在 build/dependency-locks，BabelDOC 补丁在 build/patches/babeldoc。模型与字体由应用另行校验和准备。

桌面使用 Rust、Windows API 和系统 WebView2。Rust 标准库及其依赖声明见 licenses/COPYRIGHT-library.html，Rust 包许可见 licenses/rust-dependencies.txt，WebView2 SDK 许可和声明见 licenses/WebView2-LICENSE.txt 和 licenses/WebView2-NOTICE.txt。webview2-rs 使用的 MIT 许可源自上游提交 edc2caf886175ccaebe86078c9cfe1ae2a187328。

本地工作台由 EasyUI 组件、React、Framer Motion 和 Lucide 构成。上游版本见 desktop/EasyUi.Web/upstream.json，许可见 licenses/EASYUI-LICENSE 和 licenses/THIRD-PARTY-LICENSES.txt。

源码与构建说明见 https://github.com/zrws/PDFMathTranslate-next/tree/codex/rust-easyui-desktop/desktop/RustHost 。
