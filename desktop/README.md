# 桌面程序

本分支的 Windows 入口是 [RustHost](RustHost/README.md)。同目录的 `pdf2zh.exe` 同时提供本机服务、命令行、预览和翻译工作进程。单独启动 `pdf2zh.exe --gui` 可以使用浏览器界面。Linux x64 发行包使用同一服务和浏览器界面。

| 部分 | 当前代码 |
| --- | --- |
| Windows 窗口、本机文件选择、进程回收、更新 | `RustHost/src` |
| 工作台与交互 | `EasyUi.Web/src`，构建时打进宿主 |
| 队列、渠道、配置、术语、缓存、预览 | `RustHost/service/src` |
| 版本、选页、导出、历史、数学辅助函数 | `RustHost/engine/src` 及 `RustHost/service/src` |
| PDF 模型、文字追踪、公式保护、OCR 和嵌字 | `RustHost/vendor/brayer/src` |
| 命令行启动的浏览器工作台 | [webui](../webui/README.md) |

## 开发与发布

Windows 桌面端需要 WebView2 Runtime。先在 `desktop/EasyUi.Web` 运行 `npm ci` 和 `npm run build`，再在 `desktop/RustHost` 中构建。正式使用请按照[构建与打包](../build/rust-distribution.md)将运行库和字体放入正确位置。仅构建单个宿主文件无法启动翻译服务。

预览安装器使用独立应用标识，默认安装到 `%LOCALAPPDATA%\Programs\PDFMathTranslate-Rust`。程序目录中的 `portable.marker` 会让程序优先把数据写到旁边的 `home`。预览目录只读时改用 `%LOCALAPPDATA%\PDFMathTranslate-Rust`。希望与已有版本隔离时，不要沿用旧版的 `PDF2ZH_HOME`。正式版数据默认为 `%LOCALAPPDATA%\PDFMathTranslate`。数据包含历史 PDF、缓存及与本机用户绑定的渠道配置，重新打包时务必使用干净的构建产物。

## 旧工程

原 WPF 项目、根目录 `launcher` 及 `source/pdf2zh_next/desktop` 保留用于行为比对与旧安装包维护。`build/build-release.ps1` 默认选择 Rust，旧工程需要显式的 `-LegacyWpf` 或 `-LegacyWebView`。历史交接文档和旧验证材料中的运行库、内存、目录及构建说明只适用于当时的版本。

用户操作请参阅[使用说明](../使用说明.md)，可重跑的验证见[原生引擎测试](../docs/verification/native-desktop/rust-native/README.md)。
