# 原版功能与 Rust 源码对照

对照起点为开发分支 [800c09e](https://github.com/zrws/PDFMathTranslate-next/commit/800c09e3c4d4e1eb3575c664082d8006030860c6)。它已包含 Rust 窗口、任务状态与若干原生组件，文档翻译仍会启动 Python、BabelDOC 和 PyMuPDF。复测原版时使用该分支的桌面补丁和原生组件。

下表中的原版模块主要位于 [source/pdf2zh_next](../../../../source/pdf2zh_next)。验证入口位于 [tests/native](../../../../tests/native)，测试所需的工具和数据见[复测步骤](reproduce.md)。

| 使用场景 | 原版代码 | 原生版代码 | 主要核验入口 |
| --- | --- | --- | --- |
| 命令行、环境变量和 TOML | `main.py`、`config/` | [cli](../../../../desktop/RustHost/service/src/cli)、[settings](../../../../desktop/RustHost/service/src/settings) | `rust-cli.py --compare-python`、`rust-cli-aliases.py` |
| 浏览器、登录与共享 | `gui.py`、`http_api.py` | [web.rs](../../../../desktop/RustHost/service/src/control/web.rs)、[webui](../../../../webui) | `rust-web.cjs`、`rust-web-{share,resume,preview,i18n,links,folders}.cjs` |
| 桌面文件、渠道、进度和记录 | `desktop/server.py`、`desktop/channels.py`、`desktop/storage.py` | [Windows 宿主](../../../../desktop/RustHost/src)、[控制器](../../../../desktop/RustHost/service/src/control) | `rust-workflow.py`、[rust-easyui.cjs](../../../../tests/native/rust-easyui.md)、`rust-web-history.py --contract`、`easyui-layout.cjs`、`rust-window.ps1` |
| 密钥、事务恢复和旧任务 | `desktop/protected_config.py`、`settings_transaction.py`、`snapshots.py` | [凭据](../../../../desktop/RustHost/service/src/settings/vault.rs)、[配置事务](../../../../desktop/RustHost/service/src/settings/migrate.rs)、[任务迁移](../../../../desktop/RustHost/service/src/control/migration.rs) | `rust-cli-migration.py`、设置与控制器单元测试 |
| 翻译、分流、限速、缓存和用量 | `translator/`、`desktop/call_history.py` | [渠道](../../../../desktop/RustHost/service/src/providers)、[调度](../../../../desktop/RustHost/vendor/brayer/src/engine/own_engine)、[记录](../../../../desktop/RustHost/service/src/control/calls.rs) | `rust-bindings.py --profiles`、`providers::` 单元测试 |
| 术语导入、自动提词与论文复用 | `desktop/paper_glossary.py`、BabelDOC 术语处理 | [CSV 管理](../../../../desktop/RustHost/service/src/settings/terms.rs)、[匹配](../../../../desktop/RustHost/vendor/brayer/src/engine/glossary.rs)、[复用](../../../../desktop/RustHost/service/src/control/paper.rs) | `rust-term-reuse.py`、`rust-provider-glossary.py`、`rust-cli-glossary.py` |
| 上传、预览和资源校验 | `desktop/preview.py`、`desktop/assets.py` | [预览](../../../../desktop/RustHost/service/src/preview.rs)、[资源](../../../../desktop/RustHost/service/src/assets.rs) | `rust-desktop-preview.py`、`rust-render-memory.py`、`rust-cli-assets.py` |
| 任务分组、取消、超时、进程回收 | `desktop/engine.py`、`desktop/worker.py`、`desktop/windows_job.py` | [任务调度](../../../../desktop/RustHost/service/src/control/worker.rs)、[进程树](../../../../desktop/RustHost/service/src/control/process_tree.rs)、[文档工作进程](../../../../desktop/RustHost/service/src/worker) | `rust-documents.py`、`rust-workflow.py`、`rust-desktop-flow.py`、`rust-web.cjs` |
| 版面、公式、字形、OCR 和回填 | `desktop/native_*.py`、BabelDOC 和 PyMuPDF | [PDF 与绘制](../../../../desktop/RustHost/vendor/brayer/src)、[文字排版](../../../../desktop/RustHost/vendor/brayer/src/engine/text_engine)、[视觉模型](../../../../desktop/RustHost/vendor/brayer/src/vision) | `rust-documents.py`、`rust-structure.py`、`dual-engine-audit.py`、`rust-formula-copy.py` |
| 合并页面、水印、目录、链接与另存 | `desktop/pdf_operations.py`、`desktop/exports.py` | [输出](../../../../desktop/RustHost/service/src/worker/output.rs)、[导航](../../../../desktop/RustHost/service/src/worker/navigation.rs)、[保存](../../../../desktop/RustHost/service/src/exports.rs) | `rust-structure.py`、`rust-navigation.py`、`rust-export-history.py`、`rust-workflow.py` |
| 供旧应用调用的接口 | `high_level.py`、`translator/__init__.py`、`http_api.py` | [文档协议](../../../../desktop/RustHost/service/src/api.rs)、[渠道协议](../../../../desktop/RustHost/service/src/providers/pipe.rs)、[可选客户端](../../../../bindings/python) | `rust-binding-contracts.py`、`rust-bindings.py --legacy`、`rust-binding-asgi.py` |

## 升级时须留意

- Windows 保留 WebView2 与内嵌 EasyUI，浏览器工作台使用内嵌的 HTML、CSS 和 JavaScript。界面和 C#、Gradio 原版存在差异。启动、任务、模型调用与 PDF 排版均可在没有 Python 环境的电脑上执行。
- [浏览器接口](../../../../desktop/RustHost/service/webui.md)保留常用操作。修改请求需通过来源及防伪令牌检查。链接导入优先由浏览器完成。遇到跨域限制或跳转时，本机页面可另选 Rust 下载公开 HTTPS 文档，或手动打开链接、下载后再导入。共享会话仅允许上传文件。
- [配置与旧数据](../../../../desktop/RustHost/service/settings.md)的可迁移范围取决于原文、输出和凭据能否核验。没有完整执行快照的旧网页记录需使用当前设置手动重新提交。请使用备份副本验证升级，勿让新旧程序同时写入同一工作区。
- [服务参数](../../../../desktop/RustHost/service/providers.md)以当前协议为准。测试使用回环服务核对认证字段和响应，未用个人账户向线上服务扣费。当前会记录模型请求和可获得的 Token 数，实际账单由服务商决定。
- 原生流程沿用可用的原版资源，使用独立的翻译和版面缓存。首次运行可能要重新计算。OCR 和公式检测是启发式或模型判断，图形、字符和断行处理存在差异。请以实际 PDF 检查译文、公式、表格、脚注、文本复制和印刷效果。
- [可选 Python 包](../../../../bindings/python/README.md)供已有调用方使用。旧 SDK 私有对象、自定义修改过的 Python 排版插件及原 Gradio 组件没有通用的二进制兼容层。直接取得旧 `TranslationConfig` 后在 Python 中自行运行 BabelDOC 的程序仍使用原有 Python 排版内存。
