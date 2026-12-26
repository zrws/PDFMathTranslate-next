# Rust 浏览器界面与桌面服务

## 本机使用

构建后的 `pdf2zh` 内嵌 [网页资源](../../../webui/)。修改网页后，需要重新编译可执行文件。使用浏览器无需安装 Python、Gradio 或 Node.js。翻译仍需准备字体、排版模型、ONNX Runtime 和可用的翻译服务。

```sh
pdf2zh --webui --server-port 0
pdf2zh --gui --ui-lang zh --resource-tier eco --auth-file accounts.csv
```

两种启动参数打开同一个服务。默认监听 `127.0.0.1:7860`，上例中的端口 0 会请求系统分配空闲端口。在浏览器中打开终端打印的地址。网页优先使用显式配置的界面语言，其次使用保存的偏好或浏览器语言。结束时按 Ctrl+C。桌面程序与普通 Web 模式共用本机数据目录并独占写锁，可通过 `PDF2ZH_HOME` 指定另一绝对路径。

1. 首页确认资源状态。缺少必备资源时点击“准备 / 重试资源”。处理扫描页时另行准备 OCR。
2. 在“设置”保存服务、模型与限流参数。可以为提词指定独立服务。免费引擎也会将文本发送到相应服务，请先确认文档允许上传。
3. 导入 PDF，建议先选第一页试译。每份文档上限 100 MiB、10,000 页。多文件逐个上传、依次翻译。工作进程退出后释放模型内存。
4. 在“任务队列”查看进度、峰值内存和警告，在“文档输出”切换预览并下载。峰值指翻译工作进程，不包含浏览器或控制服务。浏览器管理下载位置。在本机直连页面中，可点击“打开文件位置”定位应用保留的输出副本。

## 迁移已有数据

旧 Web 服务把文件保存在启动目录中的 `pdf2zh_files`。若该目录与新程序不在同一位置，首次启动前可设置 `PDF2ZH_LEGACY_ROOT` 为可信旧目录的绝对路径。它应包含 `pdf2zh_files/tasks.json` 或 `home/.config/pdf2zh/`，默认值是可执行文件所在目录。普通模式只在本机任务历史为空且未完成迁移时读取旧历史，会保留原件并校验复制的输出。已有本机设置和历史保留原值。共享会话不导入这些文件。

**移动便携目录**时先正常退出，完整复制本机数据目录，包括隐藏目录。若根路径或盘符变动，首次打开会校验新目录里与旧任务匹配的原文、输出及术语快照。只接受 `work/uploads/`、`work/outputs/<任务编号>/` 和 `work/glossary-snapshots/` 中符合记录的普通文件，按 SHA-256 校验，不会访问旧盘查找文件。文档较多时首次校验可能耗时。内容不符、链接以及目录结构不符的文件不会自动关联。

服务保留历史保存记录及自定义外部路径。只有原来指向数据目录下 `Downloads` 或 `downloads` 的默认目录会在确认迁移后自动跟随。已重定位的旧任务重试时不再自动写入原先的外部目录。请先核对默认保存位置，再手动保存需要的版本。要使用原文所在目录自动保存，请重新从当前设备导入 PDF。

## 功能对照

| 原入口 | Rust 实现 | 保留的行为与边界 |
|---|---|---|
| `source/pdf2zh_next/gui.py` | [网页](../../../webui/index.html)、[界面逻辑](../../../webui/app.js) | 语言、页码、水印、批量、OCR、词表、限流、独立提词及高级 PDF 选项。HTTPS 导入直接由浏览器获取，需来源允许跨站读取且无重定向 |
| `http_api.py` | [web.rs](src/control/web.rs)、[reveal.rs](src/control/reveal.rs) | 保留版本、设置、偏好、上传、预览、队列、下载、文件定位和词表接口。响应隐藏本机路径、密钥和设置快照。仅本机页面可定位已完成任务中通过目录和摘要校验的输出。共享模式禁用 `/api/reveal` |
| `desktop/server.py` | [server.rs](src/control/server.rs)、[auth.rs](src/control/auth.rs) | 私有标准输入引导、Bearer、一次性 SSE 票据、任务配置、渠道、模型调用、输出导出及收据。上述桌面权限不向网页开放 |
| `desktop/storage.py`、`runtime.py` | [store.rs](src/control/store.rs)、[history_reader.rs](src/control/history_reader.rs)、[migration.rs](src/control/migration.rs) | 原子写入、独占锁、旧历史与可验证产物复制、分页游标、重启纠错 |
| `desktop/engine.py`、`paper_glossary.py` | [worker.rs](src/control/worker.rs)、[paper.rs](src/control/paper.rs) | 单队列、独立 Rust 子进程、工作心跳、取消和退出回收、校验译文与论文术语快照 |

按 HTTP 方法与路径对照，本机模式为原桌面服务的 35 组接口和原 Web 服务的 19 组接口均提供了对应路由。部分请求增加鉴权和校验，响应隐藏敏感字段，主要差异见上表。

浏览器通过轮询 `/api/history` 加载所有活动任务和每页 50 条历史。旧 `/api/tasks` 也提供活动任务和最近 50 条记录。词表按 100 条分页，支持原文、译文或文件名搜索。旧版完整数组接口在超过 128 KiB 时使用匿名临时文件，按 64 KiB 分块返回，避免在内存中展开大型 CSV。预览缓存同时限制为 8 张图片、32 MiB。完整接口及共享设置见 [网页使用指南](../../../webui/README.md)。

## 中断与恢复

- 浏览器刷新后重新读取队列，服务仍运行时继续跟踪当前任务。初始请求失败会逐步延长重连间隔，只重试读取。提交和重试可携带 `Idempotency-Key`。同一标签页保留未确认请求的摘要和随机编号。在同一数据目录中，24 小时内同编号、同参数返回原任务，参数冲突返回 409。
- 进程异常退出后，原排队中、翻译中的任务会显示为中断。使用“重试”按原快照新建任务，避免重启时自动产生翻译费用。系统会校验服务地址、凭据来源、原文与术语快照。可用缓存可减少重复计算，重试仍可能产生新的模型请求。
- 若要更换渠道、页码或输出选项，在任务旁点击“按当前设置载入原文”。它只核对本机上传副本及摘要并切回工作台，确认参数后再手动提交。没有可用上传副本的历史条目需重新导入。
- 桌面自动保存中断且已生成译文时，重启后保留完成状态并提示核对缺失的文件。先核对已导出的版本，再补存。清空队列会保留运行中任务和磁盘上的产物。
- 普通网页仅监听本机。多用户设备建议使用 UTF-8 的 `--auth-file`，每行填写 `用户名,密码`。临时共享必须显式选择 `--share`、认证文件及受信任的 HTTPS 入口。共享使用独立临时目录，全部登录者共享本次会话中的文件与队列。正常退出后临时工作区清除。

## 验证

从仓库根目录运行。Node 脚本用于测试，网页本身随 Rust 程序发布。浏览器测试需要 Node.js 20 以上、Playwright 和 Chromium。若使用系统浏览器，设置 `CHROMIUM_PATH`。服务器及模拟翻译服务仅在本机运行。

```sh
cargo test --locked --manifest-path desktop/RustHost/Cargo.toml -p pdfmath-service --lib control::
node tests/native/rust-web-resume.cjs
node tests/native/rust-web-i18n.cjs /path/to/pdf2zh
node tests/native/rust-web-share.cjs /path/to/pdf2zh
node tests/native/rust-web-glossary.cjs /path/to/pdf2zh
node tests/native/rust-web.cjs /path/to/pdf2zh /path/to/prepared-home /path/to/sample.pdf
```

第一项检查接口、鉴权、分页、状态恢复和进程回收。第二项模拟网络中断、跨任务取消弹窗和丢失提交响应。第三项切换 11 种语言及三种窗口宽度。第四项只模拟本地代理，不会公开站点。第五项用 6 万条记录验证慢速客户端、断开回收和长术语删除。最后一项需要已校验的资源目录与 ONNX Runtime，使用本机模拟的 OpenAI 兼容接口，通过实际翻译引擎和浏览器检查 PDF、术语、下载、重启、SSE、调用记录及导出。该项检验程序行为，不能评价真实模型的翻译质量。

如需测量大型词表的实际内存，在 Linux 上执行 `python3 tests/native/rust-cli-glossary.py --bin /path/to/pdf2zh --search --stream`。此测量脚本使用 Python 标准库驱动服务，正式程序无需 Python。

## 控制服务启动与历史记录内存

在 Linux 上可直接执行 `python3 tests/native/rust-web-history.py --bin /path/to/pdf2zh`。脚本会先后启动两个独立的 Rust 控制服务，分别读取空历史和 1,000 条模拟旧任务。可通过 `--tasks` 更改数量。与原 Python 控制服务对比时，使用装有旧版依赖的 Python 3.12 环境，在仓库根目录运行以下命令。如果已有 [原版基准目录](../../../tests/native/rust-legacy-reference.py)，只需运行第二条命令并替换对应路径。

```sh
python tests/native/rust-legacy-reference.py .local/history-reference
python tests/native/rust-web-history.py --bin /path/to/pdf2zh --legacy-root .local/history-reference --contract
```

同一场景中两个服务读取完全相同的初始 JSON，分别使用临时数据目录。脚本通过标准输入引导服务，经带有会话凭据的 HTTP 接口读取健康状态、设置、每页 50 条的全部历史和首项任务配置。它会检查任务顺序、数量和敏感字段是否已隐藏，再关闭管道并等待服务正常退出。初始数据模拟旧版创建后取消的任务，每条包含一份设置快照和一份幂等请求回放副本。从 Linux `/proc/<pid>/status` 读取主进程驻留内存与峰值。本项不启动浏览器或翻译工作进程。

默认旧版文件先写入 `tasks`，随后写入 `keys`。Rust 按条目读取请求记录，保留仍在历史里的任务本身，释放重复的排队快照。若 `keys` 在前，程序读完后再核对。若任务已经从历史中清除，程序会在回放期限内保留独立快照。

加上 `--contract` 后，脚本会在内存测量结束后再启动一对独立服务，按原版 Linux 文件锁方式验证运行时独占和退出后释放，并比较 15 组桌面 API 响应的字段和类型，核对可用服务、渠道字段、历史顺序、任务选项及旧客户端只提交下载目录时的偏好设置。
