# 从 Python 配置迁移到 Rust

桌面、Web 和命令行共用 [Rust 配置解析器](src/settings/schema.rs)。旧版 `config.v3.toml` 可以直接作为输入。只有需要兼容 Python 调用方或保留旧命令入口时，才需要安装[可选的 Python 包](../../../bindings/python/README.md)。

## 先验证已有配置

1. 关闭旧版桌面和 Web 服务，备份整个用户数据目录。检查自定义 TOML 中的命令、服务地址和认证文件，优先使用可信来源的配置。
2. 从新程序目录运行 `pdf2zh --version` 和 `pdf2zh --help`。Windows PowerShell 请用 `.\pdf2zh.exe`，Linux 可用 `./pdf2zh`。
3. 已有本机活动渠道时，先运行 `pdf2zh --resource-tier eco --pages 1 --only-include-translated-page --no-dual --output ./check paper.pdf`。这里仅生成第一页的译文。使用其他配置时，增加 `--config-file ./paper.toml` 并为该配置提供所需凭据。翻译会把文本发给所选服务，请选用获准处理的测试文档。
4. 只想临时查看或调整参数时，运行 `pdf2zh --gui --server-port 0 --disable-config-auto-save`。在终端给出的本机地址打开界面，退出时按 Ctrl+C。该开关仅让设置修改在会话内生效，上传文件、历史和缓存仍可能写入本机。

命令行翻译不会回写 TOML。批量输入支持单个文件、多个文件或目录，按路径去重，逐份交给独立工作进程。用 `--` 分隔以连字符开头的文件名。`--json` 按行输出进度与结果，批次中有失败时退出码非零。解析参数或打开文件失败也需检查标准错误。程序对接可用 [translate-json 与 provider-json](../README.md#可供其他程序调用的协议)。

## 配置位置和覆盖顺序

`PDF2ZH_HOME` 指定绝对路径时优先。程序同级有 `portable.marker` 时使用旁边的 `home`。无标记且与 Windows 桌面程序同目录时使用 `%LOCALAPPDATA%\PDFMathTranslate`，其他情况使用系统用户主目录。下表路径均相对于该数据根目录。

| 路径 | 内容和用途 |
| --- | --- |
| `.config/pdf2zh/config.v3.toml` | 默认配置。使用 UTF-8，兼容 BOM 和旧版以字符串 `"null"` 表示的空值，最大 8 MiB |
| `config/desktop-state.json` | 桌面偏好、渠道及加密凭据、任务和导出记录 |
| `config/legacy-backup/` | 明文配置迁移前的加密归档 |
| `config/.credentials.key` | Linux 本机随机密钥，仅文件所有者可读写 |
| `.config/pdf2zh/glossaries/` | 手动导入或编辑后生成的 CSV 副本 |
| `work/glossary-snapshots/` | 任务引用的不可变词表副本，按内容摘要校验 |
| `.cache/babeldoc/` | 字体、模型和工作文件。开启 `--debug` 会保留调试材料，可能包含文档内容 |
| `.cache/pdf2zh/` | 翻译、排版和论文术语缓存 |

优先级由高到低为命令行、`PDF2ZH_*` 环境变量、显式 `--config-file` 选中的 TOML、默认 TOML、[内置默认值](src/settings/defaults.json)。普通字段逐项覆盖，正文和提词引擎分开选择。同一层中同时开启多个服务时，沿用原版元数据顺序取首个开启项。建议正文和提词各只打开一个服务。未选服务时默认使用 `SiliconFlowFree`。

- 常规翻译和 `--gui` 未指定配置文件、引擎或服务详情时，可读取桌面活动渠道及其凭据。显式覆盖这些项目时，请自行提供对应凭据。更换引擎、协议、主机或端口后不能沿用原地址绑定的加密凭据。
- `--config-file` 或 `PDF2ZH_CONFIG_FILE` 才能选择其他配置文件。TOML 中的 `config_file` 不会把保存操作重定向至其他文件。
- 旧版 TOML 的顶层引擎开关、`[basic]`、`[gui_settings]`、`[translation]`、`[pdf]` 和 `[服务名_detail]` 都保留。`report_interval` 是顶层字段。命令行使用连字符，环境变量使用 `PDF2ZH_` 加大写字段名和下划线。环境变量不带节名。
- 布尔选项可用 `=true` 或 `=false` 明确赋值。帮助中带 `(=false)` 的裸开关沿用旧版关闭语义，例如 `--translate-table-text` 会关闭表格翻译。要启用时请写 `--translate-table-text=true`。
- 命令行翻译只处理本次指定的输入。默认 TOML 和自定义 TOML 中 `[basic]` 节里的 `input_files` 都会被忽略，避免更换设置后意外重传旧文档。位置参数和 `--input-files` 二选一，两者都优先于环境变量 `PDF2ZH_INPUT_FILES`。选项和环境变量接受单一路径、JSON 字符串数组或带引号的 Python 列表、集合字面量。解析器不会执行这些字符串。`translate-json` 仍使用请求中指定的文件。

## 配置示例

下例使用本机已有的 Ollama 模型。先按本机情况修改模型名，保存为 `paper.toml`，再运行 `pdf2zh --config-file ./paper.toml paper.pdf`。

~~~toml
ollama = true
report_interval = 0.2

[translation]
lang_in = "en"
lang_out = "zh-CN"
output = "./translated"
qps = 2
pool_max_workers = 2
no_auto_extract_glossary = true

[pdf]
pages = "1,3-5"
only_include_translated_page = true
no_dual = true
watermark_output_mode = "watermarked"
translate_table_text = true

[ollama_detail]
ollama_host = "http://127.0.0.1:11434"
ollama_model = "gemma2"
~~~

下例改为正文走 OpenAI 兼容网关，术语由独立的 OpenAI 服务提取。请替换示例地址和模型，通过当前进程的 `PDF2ZH_OPENAI_COMPATIBLE_API_KEY`、`PDF2ZH_TERM_OPENAI_API_KEY` 分别提供凭据。避免把密钥写进命令历史或 URL。

~~~toml
openaicompatible = true
term_openai = true

[translation]
lang_out = "zh"
qps = 4
term_qps = 1
term_pool_max_workers = 1
save_auto_extracted_glossary = true

[openaicompatible_detail]
openai_compatible_base_url = "https://gateway.example.org/v1"
openai_compatible_model = "your-model"

[term_openai_detail]
term_openai_model = "gpt-4o-mini"
~~~

使用 OpenAI 官方接口且需要指定计费组织或项目时，可以设置环境变量 `OPENAI_ORG_ID` 和 `OPENAI_PROJECT_ID`。仅 OpenAI 渠道的 `https://api.openai.com` 标准端口会收到这两个请求头。其他网关和兼容渠道不会继承它们。

支持原版 24 种正文服务，14 种带 `support_llm = "yes"` 的服务可单独提词。提词服务的开关、节名和普通字段名都加 `term_` 前缀。未配置独立提词服务时跟随支持提词的正文服务。若正文不支持且没有独立提词服务，自动提词关闭。CLITranslator 的命令和后处理程序、Claude Code 的路径只能由可信的本机配置或命令行提供。地址必须是 HTTP 或 HTTPS，不得包含用户信息、查询参数或片段。

| 原版参数或命令 | 兼容用法 |
| --- | --- |
| `--openaicompatible` | 也接受 `--openai-compatible` |
| `--openai-send-temprature` | 也接受 `--openai-send-temperature`。需要显式开启时加 `=true` |
| `--tencentmechinetranslation` | 也接受 `--tencent-machine-translation` |
| `--pool-max-workers` | 也接受 `--pool-max-worker` |
| `--gui` | 也接受 `--webui` |
| `pdf2zh` | 原生可执行文件。可单独使用，无需 Python |
| `pdf2zh2`、`pdf2zh_next` | 可选 wheel 提供的标准库转发入口。安装后优先使用 `PDF2ZH_NATIVE_EXE` 指定的原生程序绝对路径，否则从 PATH 找 `pdf2zh`。Windows 只在 PATH 的绝对目录内找 `pdf2zh.exe` |

独立程序也可以直接使用命令别名。Bash 已将原生程序放入 PATH 时，当前交互终端可运行 `alias pdf2zh2=pdf2zh` 和 `alias pdf2zh_next=pdf2zh`。PowerShell 在软件目录中运行 `Set-Alias pdf2zh2 (Resolve-Path .\pdf2zh.exe).Path` 和 `Set-Alias pdf2zh_next (Resolve-Path .\pdf2zh.exe).Path`。可选 wheel 不会安装名为 `pdf2zh` 的脚本，避免遮蔽原生程序。请勿在同一 Python 环境混装原版和新绑定。

仓库根目录的 `pdf2zh-portable.ps1` 使用 `PDF2ZH_NATIVE_EXE` 指定的原生程序绝对路径。未设置时才查找同级程序或仓库中已编译的版本。脚本默认把 `PDF2ZH_HOME` 设为脚本旁的 `home`，把 `PDF2ZH_LEGACY_ROOT` 设为脚本所在目录，保留调用方显式指定的目录。子进程结束后会恢复终端中的原始环境。

## 资源、页码和兼容边界

| 显式资源档位 | 本地计算线程上限 | 每组页数上限 | 请求速率上限 | 同时在途请求上限 |
| --- | ---: | ---: | ---: | ---: |
| `--resource-tier eco` | 2 | 2 | 2 次/秒 | 4 |
| `--resource-tier balanced` | 4 | 4 | 4 次/秒 | 8 |
| `--resource-tier performance` | 8 | 8 | 8 次/秒 | 16 |

- 实际线程受可用 CPU 数限制。命令行未指定档位时，本地计算和页分组使用均衡档，正文与提词各自的请求速率及线程池按配置计算，原生上限为 128。正文线程池默认跟随 `qps`，提词线程池留空或设为 0 时跟随正文。`SiliconFlowFree` 保留用户设定的请求速率，旧版会强制设为 20。资源档位仍可进一步限制速率。
- 桌面和网页的导入与预览限制为 10,000 页。命令行及 `translate-json` 按 PDF 实际页数选页，最多支持 100,000 页。不使用 `--only-include-translated-page` 时，还需保留和处理所有未选页。
- `--max-pages-per-part` 按 PDF 原始页码分段。未指定时整份文档计为一段，CLI 和 TOML 也接受旧版的 `0` 表示不分段。界面中清空该项即可。原 Python 验证器要求正数至少为 50，Rust 也接受 1 至 49。各段在进度中权重相同，段内按需再分成小组排版。每组受档位上限约束，不能跨段。
- `--pages` 支持单页、范围和逗号组合。只保留选中页面请加 `--only-include-translated-page`。`--no-dual` 和 `--no-mono` 不能同时启用。例如一份 101 页的文档指定 `--max-pages-per-part 50 --pages 48-50,101`，原文共分三段，所选页分别在第 1 和第 3 段。进度事件中的 `part_index` 和 `total_parts` 沿用这些段号和总数，段内的 `group_index` 从 1 开始计数。
- `--warmup` 校验并准备排版资源，`--warmup --ocr` 额外准备识别模型。翻译时 `--ocr` 启用自动识别。自动识别优先于强制 `--ocr-workaround`，需要扫描检测。使用 `--generate-offline-assets 目录` 或 `--restore-offline-assets 文件.zip` 处理离线资源，详见[原生分发说明](../../../build/rust-distribution.md)。
- 命令行翻译添加 `--debug` 会保留 `<数据目录>/.cache/babeldoc/working/rust-*/progress.jsonl` 和分组中间 PDF。各段第一组文件名形如 `part-00001.pdf`，后续组形如 `part-00001-group-00002.pdf`。成功后终端会显示目录位置，`--json` 的完成事件也包含 `debug_dir`。中间 PDF 含文档内容，失败或取消后也可能留有文件，请按需清理。排查问题时先检查日志和文档的敏感信息。
- `--ignore-cache` 可绕过翻译和版面缓存。`--enhance-compatibility` 会跳过清理、关闭富文本并让双语页面译文在前。公式匹配选项沿用 `formular_font_pattern`、`formular_char_pattern` 拼写。规则使用 Rust regex，不支持 Python 正则中的环视和反向引用。
- 语言可传入代码或旧版 GUI 的英文语言名。`zh` 会规范为 `zh-CN`。自动检测 `auto` 只用于源语言。`--ui-lang` 控制 Web 界面显示语言，与译文语言分开。
- `--share` 必须在命令行显式给出，需配合 `--gui`、认证文件和已配置的反向代理或隧道。详见 [Web 访问与安全范围](../../../webui/README.md)。

## 表格过滤和标题上下文

设置 `--translate-table-text=false` 或在 TOML 中写入 `translate_table_text = false` 后，程序保留已识别的表格原文，正文翻译和自动提词均跳过相应内容。即使版面检测漏掉表格，只要一个原生文字段落的非空白字形都明确属于 PDF 结构树中的同一个 `TD` 或 `TH`，程序也会跳过该段。标签缺失、字形归属冲突或结构树校验失败时仍按版面判断。两种方法都可能漏检。处理敏感文档时请先脱敏或使用可信的本地服务。若配置了远程版面识别，版面服务仍需接收页面图像。

默认批量大模型翻译可以引用已选页中的首个标题和最近标题，帮助后续段落沿用术语。标题取自参与翻译的可见文字，每条最多 160 个字符，跨分段保留到这份文档处理结束。自定义系统提示、自动提词和逐段回退不会附加这两条标题。标题上下文变化时，程序会为相同正文分别缓存译文。

## 选页与扫描件

页码从 1 开始，闭区间包含两端。重复或重叠的范围会按原文顺序去重。`--pages=-` 选中全文，`--pages=-5` 选前五页，`--pages=5-` 从第 5 页选到最后。若终点超过末页，保留与文档相交的部分，例如在四页文档上指定 `--pages=2-99` 会选中第 2 至 4 页。完全越界、倒序、零页码或空分项会报错。`--only-include-translated-page` 按选页范围保留页面，遇到不需要翻译的公式页也会保留该页。

程序按选中页面检查可见文字和图像覆盖范围。可见非空字符少于 20 个且图像覆盖至少一半页面时，按扫描页处理。隐藏文字层不计入可见字符。已安装 OCR 模型时，扫描页可单独识别。未安装且未显式指定 OCR 时，如果扫描页占所选页的比例低于 80%，程序保留这些页并提示跳过的页数。达到 80% 时会提示准备 OCR 资源。显式开启 OCR 需要安装识别模型，可运行 `--warmup --ocr` 预装资源，或者直接运行以下命令。

~~~bash
pdf2zh scan.pdf --ocr --lang-in zh-CN --lang-out en --no-dual
~~~

`--skip-scanned-detection` 可以在未开启自动或强制 OCR 时跳过扫描识别。`--ocr-workaround` 会用白底黑字重绘译文，禁用富文本并保留非公式线条。`--ocr` 或 `--auto-enable-ocr-workaround` 优先启用自动模式，不会强制所有页面使用白底黑字。

中文或日文扫描件应显式指定原文语言和不同的目标语言。`--lang-in auto` 不会开启这条特殊规则。识别器使用 PP-OCRv6 小型模型，字典含汉字、平假名和片假名，缺少韩文音节。原文为中文时可识别以汉字书写的正文，日文行须含假名。单行至少需要三个相应字符并通过置信度检查。倾斜水印、短印章、公式及模型标为应忽略的标识会保留。`--min-text-length` 还会在合并段落后按字符数过滤，默认值为 5。

开启自动或强制 OCR 后，程序还会检查原生文字页中的插图。插图需至少占页面面积的 2%，短边不少于 36 磅。重叠区域先合并，同一页逐图识别并释放像素。纯色图、密集词云、终端截图及已有文字覆盖的位置会跳过。个别图像读取失败时会记录提示并继续。图中标签同样遵守 `--min-text-length` 和 `--split-short-lines`。开启短行拆分后，当前行宽小于区域内行宽中位数乘以 `--short-line-split-factor` 时，下一行另起一段。原生文字的字体和矢量线条选项只作用于相应的 PDF 对象。

## 迁移与回退

如只补导旧 Web 历史，请退出桌面端和 Web 服务，单独执行 `.\pdf2zh.exe --import-legacy-history 'D:\旧应用'` 或 `./pdf2zh --import-legacy-history "$HOME/old-app"`。参数为包含 `pdf2zh_files/tasks.json` 的可信绝对目录。命令使用 `PDF2ZH_HOME` 选定本机工作区，独占写入，不启动服务，不读取旧账户配置。此操作只能直接在命令行发起，不支持由环境变量、TOML、共享或其他模式触发。

补导要求工作区全新，或本版本在首次启动时确认没有旧数据且保留了补导资格。已有任务、上传、输出、术语快照、迁移备份或旧版完成标记均会阻止操作。首次创建任务和清空记录会撤销资格，即使清空时没有任务也一样。命令先核对 JSON 语法，路径错误或 JSON 不完整时可修正后重试。若复制中断，请保留原件及当前目录，改用全新的 `PDF2ZH_HOME`。需要连同渠道一起导入时请按下段直接使用新的空目录。

首次在本机 Web 界面导入旧版数据时，可把 `PDF2ZH_LEGACY_ROOT` 设为旧应用的可信绝对目录，其中应包含 `home/.config/pdf2zh/config.v3.toml` 和 `pdf2zh_files/tasks.json`。`PDF2ZH_HOME` 应指向独立的新数据目录。程序按需复制配置、历史、旧输出和通过校验的上传副本，保留原件。迁移过的历史不会重复导入。已由早期版本迁移的可见记录，可借助原始历史备份和旧目录补回缺失的上传副本。已完成的文件可下载。旧 Web 任务缺少完整渠道快照，只能“按当前设置载入原文”并手动提交。原文不可用时请重新导入文档。共享模式不从该路径导入，Windows 桌面启动器仍使用自身所在目录。

~~~bash
PDF2ZH_LEGACY_ROOT=/path/to/old-app PDF2ZH_HOME=/path/to/new-data pdf2zh --gui --server-port 0
~~~

在原电脑、原账户下移动已有便携版时，先退出所有实例并备份完整 `home`，再移动整个目录。若有尚未完成的旧版迁移或未受保护的历史备份，先在原位置正常启动一次完成迁移。移动后，程序会在同一账户下核对旧配置归档的解密结果及原始哈希，并识别随目录移动的本机上传词表。重试历史任务前还需校验对应词表快照。用户在命令行或独立 TOML 指定的外部路径不会自动迁移。升级、移动或换盘时，还应检查默认保存位置、所有外部路径和待同步操作，确保仍指向预期目录。Windows 宿主会在写入未确认的旧自定义目录前提示。若无法核实目的地，自动恢复不会写入。若新旧移动介质使用了完全相同的目录和盘符，仍需人工确认介质归属。

Windows 换机或换账户时，先在原环境导出需要的 PDF 和词表，单独保管凭据，再退出并备份整个工作区。在新环境指定全新、可写的数据目录，重新配置渠道，按需导入 PDF 和词表。请勿混用两套目录的配置和密钥。旧账户的加密迁移归档或中断的事务可能导致服务在进入设置界面前就无法启动。如果已遇到此问题，可先把 `PDF2ZH_HOME` 指向新的空目录。保留原目录，用原机器与原账户核对。

桌面或 Web 服务初始化时会检查旧配置、迁移标志和未完成的设置事务。旧明文凭据归档经过解密比对后再替换配置。默认设置与渠道提交失败会回滚，进程异常中止后的恢复信息位于 `config/settings-transaction.private.json`。遇到恢复错误时请保留原目录和日志，停止所有写入进程后再处理。

Windows 使用当前用户的 DPAPI。Linux 使用 XChaCha20-Poly1305 和 `config/.credentials.key`，要求当前用户拥有该文件且其他用户无访问权限。密钥与密文保存在同一数据目录，能读取整个目录的人也可能恢复凭据。请限制目录权限，禁止将个人目录加入安装包或发送给他人。

以 `--gui --config-file` 指向独立 TOML 时，界面保存会更新所选文件。文件在会话中被外部修改或是符号链接时，保存会中止。首次迁移明文凭据会先写入 `config/legacy-backup/cli-<原始文件 SHA256>.json`，原文件的 `_pdf2zh_local_v1` 字段随后存放受保护的凭据和服务来源。保存时会重新生成 TOML，注释、排版和字段顺序可能改变。旧 Python 版本无法自动解密新凭据，回退时请恢复迁移前的独立备份或重新输入密钥。

## 手动词表

如果脚本依赖自动提词生成的 CSV，请加 `--save-auto-extracted-glossary`，或在 `[translation]` 中设置 `save_auto_extracted_glossary = true`。旧版 Python 配置默认关闭保存，调用 BabelDOC 时漏传了该值，实际有提取结果就会生成文件。Rust 执行配置中的开关，默认不另存 CSV。只有启用自动提词并成功提取到术语时，才有内容可供导出。

使用 `--glossaries` 或 `[translation]` 下的 `glossaries` 指定文件，多个路径用英文逗号或分号分隔，文件名不能含这些分隔符。手动词表支持 UTF-8 和带字节序标记（BOM）的 UTF-16LE、UTF-16BE。CSV 支持引号内换行、`source,target[,tgt_lng]` 表头和老版无表头两列文件。界面导入时原文件和生成的 UTF-8 副本各限 20 MiB，新上传的原文和译文各最多 8192 个 UTF-8 字节。旧文件及附加元数据列沿用原行为。编辑外部词表时会生成本地副本，保留原件。

界面通过 `GET /api/glossary?offset=0&limit=100&q=word` 请求一页，`limit` 范围为 1–200。按原文、译文或文件名做不区分大小写的字面匹配，`total` 为筛选后的记录数。旧调用方省略这三个参数时仍收到完整 JSON 数组。大响应通过临时文件逐条序列化后发送，需要可用的临时磁盘空间。客户端若一次性解析整个数组仍会占用大量内存。

## 在仓库根目录验证

~~~bash
cargo test --locked --manifest-path desktop/RustHost/Cargo.toml -p pdfmath-service --lib -- cli:: settings::
python3 -B tests/native/rust-cli.py --bin desktop/RustHost/target/release/pdf2zh
python3 -B tests/native/rust-cli-migration.py --bin desktop/RustHost/target/release/pdf2zh
python3 -B tests/native/rust-distribution.py
~~~

在已安装原 Python 依赖的测试环境中，用已准备好的字体模型目录和 ONNX Runtime 库执行下列命令。`--assets` 会生成一个测试 PDF，使用本机模拟服务验证正文和提词的独立请求、输出文件及取消清理。比较项包括 [Python 默认配置](../../../source/pdf2zh_next/config/cli_env_model.py)、[234 个命令行字段和布尔动作](../../../source/pdf2zh_next/config/main.py)、153 个旧版语言名称。模拟服务无法验证真实供应商账户、配额或网络可用性。

~~~bash
python3 -B tests/native/rust-cli.py --bin "$BIN" --compare-python --assets "$ASSETS" --ort "$ORT"
python3 -B tests/native/rust-cli-glossary.py --bin "$BIN" --compare-python --search --stream
~~~

上例 `BIN` 是原生程序路径，`ASSETS` 目录含 `fonts` 和 `models`，`ORT` 为平台的 ONNX Runtime 动态库路径。词表测试依赖 Linux 的 `/proc`。它生成 70 万行、19,600,000 字节的 CSV，对比 Python 构建完整列表与 Rust 分页、搜索和完整响应的进程内存峰值。它只测词表操作，翻译文档需另用 [PDF 性能测试](../../../tests/native/rust-service-bench.py)。

安装可选 wheel 后，在该独立环境运行 `python -B tests/native/rust-cli-aliases.py --bin "$BIN"`。测试会检查两个别名的路径选择、中文及带空格参数、退出码、递归保护和避免导入 Python 模型。

PowerShell 7.4 及更新版本可运行 `pwsh -NoProfile -File tests/native/rust-cli-portable.ps1 -Bin ./pdf2zh.exe` 检查便携启动脚本。请将 `-Bin` 改为已构建的原生程序路径。
