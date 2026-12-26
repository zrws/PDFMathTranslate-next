# PDFMathTranslate-next 本地 Web 界面

从新版程序目录运行 `./pdf2zh --gui` 或 `./pdf2zh --webui`。Windows PowerShell 把下文的 `./pdf2zh` 换成 `.\pdf2zh.exe`。请先确认 `--version` 输出带 `(Rust)`。启动后，在浏览器中打开终端打印的本机地址。默认端口为 7860。指定 `--server-port 0` 可让系统分配空闲端口。按 Ctrl+C 退出并回收正在运行的翻译进程。

```sh
./pdf2zh --webui --server-port 0
./pdf2zh --webui --ui-lang zh-TW
./pdf2zh --gui --auth-file accounts.csv --enabled-services OpenAICompatible,DeepL
./pdf2zh --gui --disable-gui-sensitive-input --disable-config-auto-save
```

Rust 可执行文件内嵌 `index.html`、`app.js`、`i18n.js`、`styles.css` 和 `ui.css`。修改这些文件后需要重新构建。服务端位于 [desktop/RustHost/service/src/control](../desktop/RustHost/service/src/control/)。它与桌面端共用配置、上传目录、历史记录、任务队列和工作进程。每个数据目录同时只允许一个写入进程。可用 `PDF2ZH_HOME` 指定独立的绝对路径。

如需保留旧 Web 历史，首次运行前将 `PDF2ZH_LEGACY_ROOT` 指向可信的旧启动目录，即含 `pdf2zh_files/tasks.json` 的目录。请使用绝对路径。默认从可执行文件所在目录查找。已有历史不会被覆盖。

移动便携目录或更换盘符时，请先退出程序并复制完整数据目录。程序会核对新目录中文件和历史记录的摘要，自动恢复符合条件的原文、输出和术语快照。外部目录仍需自行核对，详见[迁移说明](../desktop/RustHost/service/webui.md#迁移已有数据)。

## 使用

1. 第一次运行时等待排版资源校验。如果缺少文件，在首页点击“准备 / 重试资源”。翻译扫描页还需要 OCR 模型，可以单独准备。
2. 在“设置”中选择服务、模型和凭据。按需展开“服务高级参数”，调整超时、温度和推理选项等。术语提取可使用独立的大模型、密钥和限流参数。正文、提词均支持每秒请求数、每分钟请求数、并发或自定义限流。界面按原版 Gradio 规则换算为每秒请求数与线程池大小，资源档位同时限制二者。每次只处理一份文档。
3. 选择或拖入一份或多份 PDF。每份最大 100 MiB，最多 10,000 页。浏览器依次上传，点击“批量翻译”会提交尚未译过的文件。本机页面支持“从 HTTPS 链接导入”。浏览器优先直接读取允许跨站访问且无跳转的公开文档。失败后可选择“用本机程序下载”，将完整地址（包括查询参数）交给本机 Rust 服务。服务只下载公开 HTTPS 域名下的文件，使用 443 端口，最多跟随 5 次 HTTPS 跳转，限时 90 秒。它不使用浏览器登录信息或系统代理。需要登录或代理时，可先确认地址可信，点击“在新标签页打开原链接”，下载 PDF 后再拖入。共享页面仅支持文件上传。
4. 在工作台选择页码与翻译方向，调整单双语、水印、页序、图表、公式、OCR、分批处理等选项。译文生成后可在预览区切换原文和任一输出版本。离开工作台或隐藏标签页时，页面会取消预览请求并释放当前图片。返回后恢复所选版本和页码，后台翻译不受影响。
5. 在“任务队列”中查看进度、取消任务或重试失败和取消的任务。重试沿用原任务的设置快照。更新密钥后仍会核对服务地址。翻译完成后会显示引擎耗时、翻译进程的峰值内存、可用的词元用量等。若有跳过的扫描页或未能排入原版面的译文，请核对提示。内存统计只包含单个翻译工作进程，不含浏览器或服务主进程。
6. 在“文档输出”预览或下载已生成的版本。浏览器决定下载位置。本机模式下，点击预览按钮旁的“打开文件位置”可找到应用保留的原始输出。Windows 会在资源管理器中选中文件，Linux 和 macOS 会打开所在文件夹。清空历史记录前先下载要保留的文件。清空仅移除已结束的任务，暂存文件不会被删除。
7. “术语表”支持导入 CSV、按原文、译文或文件名搜索、分页浏览、删除指定术语和下载自动提取的词表。若收到提取不完整的提示，请检查服务与模型设置并核对译文。自动导出文件使用带 BOM 的 UTF-8 编码。可导入 UTF-8 或带字节序标记（BOM）的 UTF-16LE、UTF-16BE。原始 CSV 和转换后的 UTF-8 副本各不得超过 20 MiB。新上传的原文和译文各限 8192 个 UTF-8 字节，附加列与旧文件保留原行为。要下载自动词表，请同时开启“自动术语提取”和“提供自动提取词表下载”。也可点击任务队列中相应条目旁的 CSV 按钮，下载指定论文的词表。同一论文在配置相符时可以复用已校验的自动词表。

如果本页提交过的原文或从旧任务重新载入的原文仍有任务在排队或翻译，再次提交前会提示可能重复计费。选择“取消”会保留本批文件，选择“继续提交”可以生成新版本。已完成的任务不会触发此提示。独立上传的文件即使同名，也按不同文档处理。

本机模式可以在“设置”开启“翻译完成后打开输出目录”。此选项默认关闭，切换后立即生效。开启后，仅当前标签页新提交或手动重试的任务可触发，每批最多打开一次，定位首份完成的 PDF。关闭开关或刷新页面会停止跟踪此前提交的任务。共享页面禁用此功能。系统没有可用的文件管理器时，仍可在“文档输出”下载译文。

导入[旧 Web 历史](../desktop/RustHost/service/settings.md#迁移与回退)后，若有通过校验的原文副本，点击“按当前设置载入原文”，检查设置后手动提交。找不到原文时请重新上传。旧 Web 记录缺少完整的渠道快照，无法按原配置重试。

刷新页面会重新读取现有任务。服务重启后，中断的任务需要手动重试。要改用当前服务、修改页码或重新选择输出版本，在“任务队列”点击“按当前设置载入原文”，确认设置后手动翻译。源文件缺失或被修改时请重新导入。更详细的恢复说明见 [Rust 服务文档](../desktop/RustHost/service/webui.md)。

首次打开时，界面会按浏览器的首选语言显示，可在顶栏或“设置”里切换简体中文、繁体中文、英语、日语、韩语、法语、德语、西班牙语、俄语、意大利语和葡萄牙语。支持跟随系统、浅色和深色主题。界面语言与翻译语言分别设置。

启动时显式指定的界面语言优先于网页保存的偏好。例如 `--ui-lang en` 会让新打开的页面使用英语。各语言代码依次为 `zh`、`zh-TW`、`en`、`ja`、`ko`、`fr`、`de`、`es`、`ru`、`it`、`pt`。部分后端诊断信息会使用原始语言。

## 本机访问与配置

- 服务仅绑定 `127.0.0.1`。同一计算机上的其他本地进程也能访问此地址。多人共用设备时，建议传入 `--auth-file`。文件使用 UTF-8 编码，每行一个 `用户名,密码`，请限制文件访问权限。文件缺失、为空或格式错误时服务会停止启动。
- `--disable-gui-sensitive-input` 锁定网页上的服务、地址、模型和密钥。通过 `--enabled-services` 可以进一步限定允许使用的引擎。依赖外部程序的服务需要先在本机启动配置中选定。
- `--disable-config-auto-save` 使设置更改仅在当前进程中生效。任务历史、上传的文档和生成的文件仍保存在数据目录中。包含凭据的设置不会进入任务快照。
- 服务端拒绝客户端指定的源文件路径、自动导出目录及可执行程序。“打开文件位置”仅允许本机页面定位已完成任务的输出，需核对文件位置、大小及 SHA-256 摘要。共享模式下没有此按钮和接口。

## 可选的临时 HTTPS 共享

普通本机使用无需配置以下选项。共享会让其他用户通过 HTTPS 使用本机的翻译服务、占用计算资源并产生翻译费用。**所有登录用户都能互相查看和下载本次会话的文件、取消任务、清空记录**。仅向可信人员提供访问权限，并遵守文档、翻译服务与隧道服务的使用条款。

1. 在本机配置好翻译服务，准备并校验所需资源，退出本机 Web 界面。创建 UTF-8 编码的 `accounts.csv`，每行一个 `用户名,密码`，共享模式要求每个密码至少 12 个字符，建议使用随机生成的独立密码。限制账户文件的读取权限。
2. 以下方式选择一种。必须显式传入 `--share` 以及认证文件。保持代理或隧道的访问控制与日志脱敏，不要记录 Authorization 头。

**自有 HTTPS 反向代理**。将自有域名的 HTTPS 根路径反向代理到同一台机器的 `http://127.0.0.1:7860`，保留完整的 Host 和 Origin，并由代理覆盖写入单一的 `X-Forwarded-Proto: https`。只允许 HTTPS 访问。将下方占位域名替换为实际域名，域名可带非默认端口。

```sh
PDF2ZH_SHARE_ORIGIN=https://translate.example.org ./pdf2zh --gui --share --auth-file accounts.csv --server-port 7860
```

**已安装的 cloudflared**。指定可信程序的绝对路径，由程序创建临时 HTTPS 隧道。共享域名由第三方提供，流量和认证请求通过该服务。此方式依赖可访问的 Cloudflare Quick Tunnels，服务提供方可能限制文件大小、并发或可用时长。程序不会下载安装 cloudflared。

```sh
PDF2ZH_CLOUDFLARED=/usr/local/bin/cloudflared ./pdf2zh --webui --share --auth-file accounts.csv --server-port 0
```

在 Windows PowerShell 中，可先运行 `$env:PDF2ZH_SHARE_ORIGIN = "https://translate.example.org"` 或 `$env:PDF2ZH_CLOUDFLARED = "C:\Tools\cloudflared.exe"`，再单独运行相应的 `pdf2zh` 命令。两项环境变量不能同时设置。

共享进程仍只监听本机。浏览器使用终端打印的 HTTPS 地址。共享时使用独立的临时工作区，只复用清单列出的静态字体和模型，启动时照常校验。不会导入旧文档、历史记录、手工词表、自定义提示词、欢迎页或旧任务缓存。翻译使用启动时选定的渠道，禁用外部命令翻译、网页修改配置、资源管理和手动术语表写入。共享期间请及时下载需要保留的文件。按 Ctrl+C 正常退出会停止隧道并清理临时工作区，强行结束进程或断电可能留下数据目录下的 `tmp/web-share-*` 文件夹。

## HTTP 接口

浏览器和程序化客户端均需使用启动时打印的主机及端口。如果设置了登录文件，所有请求都需要 HTTP Basic 凭据。请求来源必须与当前地址一致。所有修改操作还要把首页 `<meta name="pdf2zh-csrf">` 的 `content` 值放入请求头 `X-PDF2ZH-CSRF`。重启服务后重新获取。

| 方法 | 路径 | 功能 |
|---|---|---|
| GET | `/api/version` | 检查版本 |
| GET / PUT | `/api/settings` | 查询和修改翻译设置 |
| GET / PUT | `/api/prefs` | 查询和修改页面偏好 |
| GET | `/api/assets/status` | 查询资源校验或下载进度 |
| POST | `/api/assets/prepare`、`/api/assets/prepare-ocr`、`/api/assets/cancel` | 准备资源或停止准备 |
| POST | `/api/files` | 通过 multipart 字段 `file` 上传 PDF，返回 `file_id`、`filename`、`pages`、`size` |
| GET | `/api/files/{id}/preview` | 按 `page` 和 `width` 预览上传的 PDF |
| POST / GET / DELETE | `/api/tasks` | 新建任务、读取队列与近期历史、清空已结束的任务 |
| GET | `/api/history?limit=50` | 按游标读取进行中和历史任务，通过 `next_cursor` 请求下一页 |
| GET | `/api/tasks/{id}` | 读取单个任务 |
| GET | `/api/tasks/{id}/source` | 校验已上传的 PDF，返回上传标识、文件名、大小和页数 |
| POST | `/api/tasks/{id}/cancel`、`/api/tasks/{id}/retry` | 取消或重试 |
| GET | `/api/tasks/{id}/preview`、`/api/tasks/{id}/source-preview` | 预览译文或原文 |
| GET | `/api/tasks/{id}/download?kind=dual` | 下载指定版本 |
| POST | `/api/reveal` | 本机直接访问时，以 `{"task_id":"…","kind":"dual"}` 定位对应输出文件，需要同源 `Origin` 和 CSRF 请求头。旧的 `{"path":"…"}` 仅按字符串与已登记的输出路径匹配。响应中的 `revealed` 仅含下载文件名 |
| GET / POST | `/api/glossary` | 读取条目或通过 multipart 字段 `file` 导入 CSV |
| DELETE | `/api/glossary` | 以 `application/json` 发送 `{"source":"...","file":"terms.csv"}`，支持长术语及句点、斜杠等特殊字符。也兼容查询参数 `?source=...&file=terms.csv` 和旧路径 `/api/glossary/{source}` |

术语表接口支持可选的 `offset` 和 `limit` 查询参数，每页 1 至 200 条。使用 `GET /api/glossary?offset=0&limit=100&q=cell` 搜索原文、译文和文件名，按字面匹配并忽略大小写，最多输入 256 个字符，返回含 `rows` 和 `total` 的对象。仅传 `q` 时默认每页 100 条。不带搜索和分页参数时仍返回完整数组。大数组使用临时存储分块返回，最多同时传输两个大数组。客户端仍需读取全部条目，建议日常使用分页。共享模式下所有修改请求还必须携带与外部 HTTPS 地址完全相同的 `Origin`，并通过反向代理转发。

创建和重试请求支持 `Idempotency-Key`。相同的请求标识和参数在 24 小时内可重放，参数冲突会返回 HTTP 409。预览响应使用 PNG，并通过 `X-Page-Count` 和 `X-Page-Index` 提供页数和当前页。PDF 版本包括 `dual`、`mono`、`dual_no_watermark` 和 `mono_no_watermark`，词表下载使用 `glossary`。

## 自动验收

在仓库根目录运行下方命令。测试使用本地 OpenAI 兼容模拟服务和临时数据目录，通过真实 Chromium 浏览器验证上传、预览、翻译、取消和下载。需要 Node.js 20 以上、Playwright、Chromium、已完成资源准备的数据目录，以及可以加载的本机 ONNX Runtime。

```sh
node tests/native/rust-web.cjs /path/to/pdf2zh /path/to/prepared-home /path/to/sample.pdf
node tests/native/rust-web-share.cjs /path/to/pdf2zh
node tests/native/rust-web-i18n.cjs /path/to/pdf2zh
node tests/native/rust-web-resume.cjs
node tests/native/rust-web-glossary.cjs /path/to/pdf2zh
node tests/native/rust-web-preview.cjs
node tests/native/rust-web-folders.cjs
```

使用系统 Chromium 时可指定 `CHROMIUM_PATH`。第一项测试还会中断临时 Web 服务，移动数据目录，再启动桌面控制服务，检查任务和词表快照恢复、模型连接释放、幂等提交、历史记录、SSE、调用日志与导出。第二项测试只需要 Node.js 和 Rust 可执行文件，使用本机请求模拟 HTTPS 反向代理。第三项测试在 Chromium 中切换 11 种界面语言，检查不同窗口尺寸、未保存的输入和启动参数优先级。第四项使用本地页面和模拟响应，验证刷新、网络中断、确认取消时队列切换、文件定位及共享模式限制。第五项模拟两条慢速的大词表下载，在客户端中断后验证服务释放资源。第六项检查切页、隐藏窗口、迟到的响应和后台任务完成时的预览与图片释放。第七项模拟文件定位请求，检查自动打开目录的授权、批量、重连和共享限制。测试都不会公开站点或向外部翻译服务发送样本。
