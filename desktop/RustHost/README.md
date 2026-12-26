# Rust 引擎与 Windows 宿主

版本见 [Cargo.toml](Cargo.toml)。请从仓库根目录阅读[构建说明](../../build/rust-distribution.md)。用户操作和离线资源使用方法见[使用说明](../../使用说明.md)。

## 程序边界

- `PDFMathTranslate.exe` 是 Win32 与 WebView2 宿主。构建脚本将 `../EasyUi.Web/dist` 快照嵌入 EXE。文件选择、导出、打开所在目录、最小化、主题及受限更新均由 Rust 管理。窗口最小化时释放预览，支持相应接口时请求 WebView2 回收内存。消息队列将连续状态更新合并，保留操作回执的顺序。首次连接和重新连接时发送完整状态。进度更新只传输有变化的任务行，不重复传输静态目录和未改动的术语表页。前端不接受序号和任务标识对不上的增量更新，会重新请求完整状态。
- `pdf2zh.exe` 或 `pdf2zh` 是独立 Rust 服务。命令行及本机 Web 模式均可单独使用。宿主从同一程序目录启动 `serve`，在匿名管道中发送启动参数与会话令牌。内部服务仅监听回环地址。
- `worker` 处理一份文档。它从标准输入接收选定渠道、文件位置和资源策略。私有协议使用随机标识隔离日志和事件。退出后由操作系统回收字形、页面、版面模型与 OCR 会话。Windows Job Object 和 Unix 进程组用于异常退出和取消时清理后代进程。
- `preview` 只处理当前页或元数据，不加载翻译模型。预览缓存按帧数和字节数双重限制。用户集成应使用下方两个公开协议。
- `engine` 以 Rust 库方式链接。它也保留早期原生辅助模块的 C ABI，便于旧版对照。发行包运行时不需要将其加载到 Python 中。
- `vendor/brayer` 是固定版本的 [Brayer](vendor/brayer/UPSTREAM.md) 库及本地修改。Rust 负责 PDF 对象、字形与段落、版面分析、翻译调度、公式占位、OCR 识别和 PDF 重排。神经网络推理由原生 ONNX Runtime CPU 库执行。

## 资源与内存

默认每次运行一个文档工作进程。节能、平衡、性能档分别将同一排版组限制在最多 2、4、8 页。逻辑分段按原始页数与 `max_pages_per_part` 计算，组不跨段。每段可以包含多个排版组。页面组在内存中排版，导入输出文档后丢弃字形追踪、中间画布和推理结果。每个组都继承同一文档的翻译会话与术语上下文。最后一次页面分析结束后，程序释放版面和识别模型。图片识别关闭时，OCR 会话可在读完最后一个扫描分组时提前释放。写出 PDF 前先关闭翻译会话，自动术语表按批写出。扫描和文字页按页分流，OCR 术语直接从已识别的文字中提取。

PDF 解析器读取不可变的文件快照。默认启用 `paged-input`。输入达到 32 MiB 时，先复制到私有临时文件，解析器按需映射，图像解码与写出使用短期映射窗口。即使原文件被其他应用替换或缩短，已打开的快照也不受影响。临时文件分配失败时回退到内存快照。多数图像和字体流通过 `StreamBytes` 共用快照区间。压缩输出先合并内容和字典都相同的资源，再按对象写出。未压缩且至少 2 MiB 的流使用间接 `/Length`，直接压缩到目标文件。`skip_clean` 或增强兼容模式会跳过合并及压缩。源文件、输出对象索引和已生成的资源仍会占用内存，超大图片解码、罕见字体、OCR 和复杂矢量图都有可能形成峰值。

大图预览先裁去画布外的图像，按总像素数限制解码缓存。对方向、透明度、采样和色彩空间符合条件的 RGB 或灰度图，原始数据、Flate 和 JPEG 可按横条读取或转换。渐进 JPEG 仍需保留系数或分量数据。支持横向差分与 PNG 行预测。预览画布符合大小限制时，90 度、180 度、270 度的旋转及镜像可以在小画布上改变方向。一位黑白扫描、简单模板和部分索引色图保持紧凑的样本数据，按行带展开颜色。带透明蒙版、任意角度或特殊色彩转换的图片可能使用整图解码。画布交给版面模型前原地去除透明通道。位图 OCR 会跳过内部为单一颜色且仅边缘有裁切痕迹的大图，含有正文的图块继续识别。

本地版面缓存保存经尺寸、模型版本、类别和数值检查的检测框。远程模型请求和忽略缓存的任务不读写这套缓存。常规纯文本页可跳过神经网络。带数学字体、版面规则或图表处理需求的页会按需运行版面分析。`--debug` 将阶段数据和分组 PDF 保存在 `.cache/babeldoc/working/rust-*` 下。普通运行不会保留这些工作稿。

## 用户数据和升级

Windows 预览安装默认位置是 `%LOCALAPPDATA%\Programs\PDFMathTranslate-Rust`。带 `portable.marker` 的预览和便携版默认把数据放在程序旁的 `home`。正式版使用 `%LOCALAPPDATA%\PDFMathTranslate`。显式指定 `PDF2ZH_HOME` 时优先使用该绝对路径。便携目录只读时回退到本机用户目录，预览版和正式版分开保存。仅正式安装版连接 GitHub 检查安装器更新。不要将可写的个人数据目录复制到发行物。

| 相对数据根目录的位置 | 用途 |
| --- | --- |
| `.config/pdf2zh/config.v3.toml` | CLI 与默认模型配置 |
| `config/legacy-backup` | 旧明文配置迁移前的加密备份 |
| `.cache/babeldoc/fonts`、`.cache/babeldoc/models` | 清单验证过的字体与模型 |
| `.cache/pdf2zh/layout-v3` | 本地版面预测缓存 |
| `.cache/pdf2zh/translations.v1.db` | 按渠道、模型、设置及文本区分的请求缓存 |
| `.cache/pdf2zh/paper-glossaries` | 可按文档、页码和配置复用的术语表 |
| `work/uploads` | 导入文档的本机副本 |
| `work/outputs` | 应用中各任务的暂存结果 |
| `ui/save-locations.json` | 确认过的保存路径摘要，与电脑、当前 Windows 用户和数据目录绑定 |
| `easyui-webview` | Windows WebView2 用户数据 |

配置项与升级流程见[配置及旧版兼容](service/settings.md)，渠道清单见[翻译服务](service/providers.md)，接口映射见[浏览器工作台](service/webui.md)。

历史文件按条读取。任务仍在队列时，重放记录可引用任务。清除队列后，保留期限内仍允许按提交标识重放。多次另存的记录各自保留文件位置、指纹或核验结果。同一任务的恢复信息可在导出与回执之间共用，已分叉的旧路径不会在读取时合并。

渠道凭据由本机用户保护。迁移前备份全部数据并另行保管密钥。旧输出未自动导出时，进入文档输出查看具体版本，核对目录后再保存。旧版验证报告中的 CPython、BabelDOC、`pdfmath_core.dll` 加载路径与 182 文件资源清单均适用于历史工程。

## 可供其他程序调用的协议

协议使用标准输入、标准输出，UTF-8，每行一条 JSON。调用方应通过私有管道传入设置。请勿将含有模型密钥的 JSON 写入日志、URL、进程参数或测试记录。可以用[可选 Python 客户端](../../bindings/python/README.md)直接复用 `SettingsModel`。

### 文档翻译

运行 `pdf2zh translate-json`，输入一条对象。`file` 为本机路径。`settings` 与 Python 的 `SettingsModel.model_dump(mode="json")` 对应，包含 `translate_engine_settings`、可选 `term_extraction_engine_settings`、`translation` 和 `pdf`。下例需要本机已有可用 Ollama 服务，模型名按实际环境修改。

~~~json
{"file":"paper.pdf","resource_tier":"eco","settings":{"translate_engine_settings":{"translate_engine_type":"Ollama","ollama_model":"qwen3:8b"},"translation":{"lang_in":"en","lang_out":"zh-CN","output":"./translated","no_auto_extract_glossary":true},"pdf":{"pages":"1","only_include_translated_page":true,"no_dual":true}}}
~~~

- 可选顶层参数有 `resource_tier`、`ocr`、`cancel_on_eof`。默认允许发送请求后关闭写端。长驻调用方可置 `cancel_on_eof=true`，关闭写端即取消。请求后写入额外字节也表示取消。
- 事件类型包括 `startup`、`progress_start`、`progress_update`、`progress_end` 和模型用量等。阶段切换不受同一阶段内的刷新间隔限制。
- 成功时读取 `finish.outputs`，其中可能有 `dual`、`mono`、`dual_no_watermark`、`mono_no_watermark`、`glossary`。路径是最终已发布的文件。失败时读取 `error.error` 并检查进程退出码。
- `peak_rss_bytes` 是文档工作进程峰值。Linux 优先读取 `/proc/self/status` 的 `VmHWM`，Windows 读取 `PeakWorkingSetSize`，不含服务、窗口、浏览器和独立模型。`total_seconds` 是文档工作进程内的时间。`unplaced_lines`、`skipped_scans` 表示需人工检查的行数与页数。`token_usage` 按 `main` 和 `term` 分别记录。渠道未提供令牌统计时不可由这些值推算费用。

### 文本与术语服务

运行 `pdf2zh provider-json`。第一行发送 `{"settings":{…},"cancel_on_eof":true}`。`ready` 响应中的 `supports_prompt`、`term_supports_prompt` 分别表示可用能力。之后每行发送一个带独立非负整数 `id`（u64） 的对象。

~~~json
{"id":1,"kind":"text","text":"A boundary condition.","ignore_cache":false}
{"id":2,"kind":"prompt","text":"Translate the following text into Chinese.","json_mode":false}
~~~

基础调用类型为 `text`、`prompt` 和 `term`。服务允许并发，必须按 `id` 对应响应。读取 `output` 或 `error`，另可检查 `cache_hit` 与累计 `token_usage`。单帧上限为 16 MiB。握手包含 `supports_term_text=true` 时，还支持 `kind="term_text"`，使用术语专用渠道执行普通翻译。`kind="term"` 直接发送提词提示。若 `supports_cache_scope=true`，可以在请求中附加 `cache_scope` 摘要，按客户端设置区分缓存，见[接口说明](service/providers.md#本地文本接口)。默认输入结束时排空已提交任务，显式开启 `cancel_on_eof` 时取消。协议本身不启动浏览器，也不读取 PDF 和版面模型。

## 验证

在本目录执行以下命令。Windows 编译前需要准备 EasyUI 和资源编译器。单独的 Brayer 测试运行在工作区依赖上。

~~~bash
cargo fmt --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test --locked -p brayer --lib
~~~

[验证记录](../../docs/verification/native-desktop/rust-native/README.md) 包含实际平台、样本、命令及限制。`tests/native/rust-window.ps1` 需要有真实 WebView2 的交互式 Windows 桌面。Wine 下的控制器测试与 Chromium 的布局测试覆盖不同部分。
