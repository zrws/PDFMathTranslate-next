# Rust 翻译渠道与验证

桌面程序、命令行和 Python 绑定共用 [Rust 渠道实现](src/providers/mod.rs)。配置沿用 [Python 渠道模型](../../../source/pdf2zh_next/config/translate_engine_model.py) 的字段名，读取 `translate_engine_settings` 和 `term_extraction_engine_settings`。配置默认值见 [defaults.json](src/settings/defaults.json)。

构造请求时，建议将原始配置对象传给 Python 绑定。旧版 `settings.validate_settings()` 会把 DeepSeek 转换成 OpenAI 配置，单独调用 `model_dump` 会丢失私有的思考模式参数。[绑定的序列化逻辑](../../../bindings/python/pdf2zh_next/_protocol.py) 可根据原始公开字段无损还原这类设置。如果用户更改了代理地址并保留无法安全传递的私有字段，绑定将报错，不会把请求改发到默认地址。

## 对照范围

按 [Python 原适配器](../../../source/pdf2zh_next/translator/) 核对了 24 个渠道的请求、响应和模型参数。其中 14 个支持自定义模型提示、批量翻译和自动提词，另 10 个只接收文本。下表的验证使用本地模拟服务和测试命令。没有用真实账户调用收费接口，供应商当前的模型可用性、额度及线上响应仍需由实际服务确认。

### 可接收提示词的 14 个渠道

前九个渠道走 OpenAI Chat Completions 协议，发送 Bearer 凭据和模型名，从 `choices[0].message.content` 读取结果。兼容网关将 `refusal` 设为空字符串或 `false` 时，正常内容仍可使用。明确拒答、内容过滤或截断的回复不会写入缓存。端点和选项由 [模型解析器](../vendor/brayer/src/engine/engines.rs) 与 [请求实现](src/providers/network/wire.rs) 共同决定。若启用 JSON 模式，调用方还需请求 JSON 格式才发送 `response_format`。SiliconFlow 的规则另列。

| 渠道 | 端点、配置和返回值 |
|---|---|
| OpenAI | 默认 `api.openai.com/v1`。支持自定义地址、超时、温度和推理强度。保留原字段名 `openai_send_temprature`。 |
| OpenAICompatible | 使用指定的 Base URL。按开关发送温度、推理强度。只有主机名精确匹配 `opencode.ai` 时才加会话头。 |
| AliyunDashScope | 默认 `dashscope.aliyuncs.com/compatible-mode/v1`，可指定地址、超时和温度。 |
| DeepSeek | `api.deepseek.com/v1`。仅 `deepseek-v4-` 系列设置 `thinking.type`，启用思考后可选 `high` 或 `max`。 |
| ModelScope | `api-inference.modelscope.cn/v1` |
| Zhipu | `open.bigmodel.cn/api/paas/v4` |
| Gemini | `generativelanguage.googleapis.com/v1beta/openai/` |
| Grok | `api.x.ai/v1` |
| Groq | `api.groq.com/openai/v1` |
| AzureOpenAI | `/openai/deployments/{部署名}/chat/completions`。按路径段编码部署名，通过 `api-key` 头和 `api-version` 参数鉴权及指定版本。 |
| SiliconFlow | 可选 `enable_thinking` 参数。按原适配器约定，打开渠道 JSON 开关就发送 `response_format`，包括普通文本请求。 |
| SiliconFlowFree | 首次需要服务时并行检查两个 `chatproxy` 节点。读取 `/config` 的速率和并发上限。发送 `text` 及可选 `requestJsonMode`，读取 `content`。 |
| Ollama | `/api/chat`，关闭流式返回，读取 `message.content`。兼容 `localhost`、`127.0.0.1:11434`、`[::1]` 和 `:11434`。裸主机默认使用 HTTP 和端口 11434，带协议地址沿用指定协议的端口。输出上限取 `num_predict` 和输入 Unicode 字符数的 5 倍中的较大值，兼容负数设置。 |
| Xinference | `/v1/chat/completions`，模型名可用英文分号分隔。支持候选模型回退，清除响应里的 `<end_of_turn>`。 |

### 只接收文本的 10 个渠道

| 渠道 | 请求、结果和兼容处理 |
|---|---|
| QwenMt | DashScope 的 `qwen-mt` 模型。用户消息传原文，`translation_options` 传源语言、目标语言及领域。 |
| Google | `translate.google.com/m`，提取并解码 `t0` 或 `result-container` 的文本。按 5000 字符分段。 |
| Bing | 先取 `IG`、`IID`、令牌和 key，再向 `/ttranslatev3` 提交表单。按 1000 字符分段。 |
| DeepL | `/v2/translate` 和 `DeepL-Auth-Key`。密钥以 `:fx` 结尾时选免费端点。自动检测时省略源语言。 |
| Azure | 微软文本翻译 `/translate`，API 3.0 和 `chinaeast2` 区域，处理简繁中文语言代码。 |
| TencentMechineTranslation | 保留该拼写。腾讯 TMT 的 `TextTranslate`，TC3 签名、北京区域、项目编号 0，识别 HTTP 200 内的业务错误。 |
| AnythingLLM | 配置填写完整端点。发送 `message`、`mode=chat` 和 `sessionId=translation_expert`，读取 `textResponse`。 |
| Dify | 配置填写完整工作流端点。使用阻塞模式，在 `inputs` 内传 `lang_in`、`lang_out` 和 `text`，读取 `data.outputs.text`。 |
| ClaudeCode | 调用本地 Claude 命令，限制为一轮，禁用工具，解析流式 JSON 的助手文本或结果。子进程移除 `ANTHROPIC_API_KEY`，限时 120 秒。 |
| CLITranslator | 直接启动本地程序，标准输入传 UTF-8 原文，可接后处理命令，超时可设 1 至 300 秒。请只配置受信任的程序和参数。 |

各渠道的语言别名和自动检测映射见 [language.rs](src/providers/language.rs)。Google 和 Bing 分段保留全文，尽量避开公式标记。网页服务可能改变 HTML 结构或限制访问，模拟测试只覆盖已知结构。

## PDF 翻译和术语

- [调度器](../vendor/brayer/src/engine/own_engine/scheduler.rs) 在模型批次中为段落分配编号。只有响应的编号、译文、公式占位符和富文本标签通过检查，才能回填并复用。允许模型移动公式或在标记组件间插入空格。缺失、重复、错配的标记会触发回退，避免静默丢弃公式。
- [译文检查](../vendor/brayer/src/engine/own_engine/quality.rs)会先剔除占位符和样式标记，再检查跨语种的长段正文。明显照抄和极端截断按已有的错误回退策略处理。存疑但可用的译文仅用于本次排版，跳过长期缓存。短语、人名和引文等保留原文有可能是合理的。检查无法代替人工核对译文。
- 自定义系统提示用于正文。批量和逐段回退都带入当前段落命中的术语。普通模型文本调用按需读取用户 CSV。单独传入的模型提示保留调用方文本。术语抽取有自己的提示及输出结构，独立设置可选模型、QPS 和工作线程数。未指定提词渠道时复用支持提示词的正文渠道。
- [术语表](../vendor/brayer/src/engine/glossary.rs) 归一化大小写和空白，按字面量匹配重叠词条。先列的用户词表优先于后列的词表，用户译法优先于自动译法。同一轮提词按译法出现次数投票，平票时采用文档顺序靠前的译法。导出的自动术语 CSV 不重复列出用户词条。
- [提词流程](../vendor/brayer/src/engine/own_engine/brief.rs) 分批读取文档文本，扫描页复用已识别的文字。原生文本页合并投票，扫描页按当前处理的页组提词，后续页组沿用已有译法。相同提词块去重，增量术语共享已有词条。提词中断或失败的记录不能作为完整提词结果继续使用。

## 并发、缓存和错误处理

直接运行原生命令行或调用 Python 绑定时，OpenAI 正文和术语渠道分别解析地址。只有 `openai_base_url` 未指定时才读取旧 SDK 的 `OPENAI_BASE_URL`。AzureOpenAI 独立处理，仅在 `azure_openai_base_url` 未指定时读取 `AZURE_OPENAI_ENDPOINT`，仍需提供原有 API 密钥。命令行参数、`PDF2ZH_*`、TOML 和已有渠道中指定的地址优先。环境地址无效会报错，不会回退到官方服务。此兼容逻辑不改写用户配置，不影响其他渠道、桌面或原始 JSON 协议。最终地址参与缓存键计算。

使用 OpenAI 时，只有发往 `https://api.openai.com` 默认端口的请求才读取 `OPENAI_ORG_ID` 和 `OPENAI_PROJECT_ID` 并设置可选计费请求头。组织和项目也参与缓存隔离。自建网关、其他端口和 OpenAICompatible 渠道不会收到这两项环境变量。

正文和术语都有速率和并发限制，同时受全局资源档位限制。重试也需重新取得配额。初始化渠道不会试译一段文字。普通 HTTP 429 遵循 `Retry-After` 或指数退避。连接失败、408、5xx 最多尝试 5 次。发送后超时不会由 HTTP 层自动重发。认证失败、权限不足、明确欠费或单模型渠道返回 404 会阻止同一任务继续向该渠道发送请求。独立术语渠道停用后仍可处理正常的正文请求。

渠道配置的超时优先，例如 AliyunDashScope 默认配置为 500 秒。未另设时，使用 OpenAI SDK 协议的前九个渠道及 AzureOpenAI、SiliconFlow、QwenMt 的单次 HTTP 请求上限为 600 秒。Ollama 同样使用 600 秒，给 CPU 推理留出时间。SiliconFlowFree 翻译上限为 100 秒，节点检查和读取配置各限 5 秒。其余 HTTP 渠道为 60 秒。连接阶段另限 15 秒，等待期间可取消。

常规网络响应上限为 4 MiB。HTTP 客户端不自动跟随重定向。错误输出使用固定分类，避免回显密钥、完整请求地址、响应体和本地命令的标准错误。模型调用记录包含渠道用途、模型名、时长、状态及可用的 token 数量。即使模型拒答、截断或返回空译文，也会计入响应中已报告的用量。此类译文不会进入缓存。超时或断线时无法推算供应商的实际计费。

[缓存](src/providers/cache.rs) 在应用数据目录下使用 `.cache/pdf2zh/translations.v1.db`。默认上限为 10 万条和 256 MiB。缓存键包含渠道、地址、语言对、模型参数、提示内容及其中命中的术语、正文或提词用途及 JSON 模式，使用摘要作键。普通渠道更换密钥不影响已有译文缓存。Dify 的应用密钥还决定同一端点调用哪个工作流，因此缓存键会纳入工作流密钥的摘要，缓存中不保存原始密钥。自动提词结果恢复为 CSV 后，只要实际发送的提示及模型参数不变，仍可复用正文缓存。命中的术语译法变更会生成新的缓存键。**缓存中的译文可直接读取**，敏感文档可设置 `translation.ignore_cache=true` 关闭读写和同文请求合并。

## 本地文本接口

使用 `pdf2zh provider-json` 启动一个可复用进程。[Python 绑定](../../../bindings/python/pdf2zh_next/native_translator.py) 使用同一接口。所有输入输出均为 UTF-8 单行 JSON，单帧上限 16 MiB。密钥随第一行的设置对象经标准输入传入。避免把密钥写进命令行或日志。

1. 首行提供 `settings`，可选 `resource_tier` 和 `cancel_on_eof`。收到 `{"type":"ready","supports_prompt":true,"term_supports_prompt":true,"supports_term_text":true,"supports_cache_scope":true}` 后根据前三个布尔值判断正文提示、提词提示和术语渠道普通翻译是否可用。旧版本缺少 `supports_term_text` 或 `supports_cache_scope` 时按 `false` 处理。失败则返回 `type=error`。
2. 每个请求分配不重复的非负 64 位整数 `id`。例如 `{"id":7,"kind":"text","text":"A boundary condition."}`。`text` 翻译原文，`prompt` 发送自备正文提示，`term` 发送自备提词提示。`term_text` 使用术语渠道翻译普通文本，自动附加翻译提示及匹配的用户术语，和 `term` 共用术语渠道的限流与用量统计。两种请求的缓存按回复格式分开。可选 `ignore_cache` 和 `json_mode`，默认均为 `false`。当握手包含 `supports_cache_scope=true` 时，请求可加 `cache_scope` 字段，值为参数的 SHA-256 摘要（64 个小写十六进制字符）。摘要只区分缓存和并发中的相同请求，不会发送给翻译渠道。未指定摘要的请求继续使用原有缓存键。
3. 响应含同一 `id` 及 `output` 或 `error`。多个请求可乱序完成。不能识别请求编号时返回 `id=null`。最多 16 个工作线程，排队请求最多 128 个，接收的在途文本预算 32 MiB。默认在标准输入关闭后排空队列。设置 `cancel_on_eof=true` 可在客户端关闭时取消任务，并在排队超限时返回错误。
4. `cache_hit=true` 表示成功读取已有本地缓存，计入原 Python 口径的 `translate_cache_call_count`。等待同文在途请求并共享成功结果时返回 `coalesced=true`，单独计入 `translate_coalesced_call_count`。一个调用只要有任一分段实际发出请求，两者均为 `false`。
5. `token_usage.main` 和 `token_usage.term` 分别给出该进程正文和术语的累计 `total`、`prompt`、`completion`、`cache_hit_prompt`。读取最新累计值即可。这里的 `cache_hit_prompt` 是模型服务端报告的提示词缓存 token 数，与本地译文缓存无关。

## 复验步骤

在仓库根目录打开 Bash，使用已有的 Rust 工具链和已安装的字体资源运行以下测试。若资源另存于其他目录，请把 `PDF2ZH_TEST_FONT_DIR` 改为实际的字体目录。指定该变量后，缺少测试字体会导致测试失败。

```bash
cd desktop/RustHost
cargo test --locked -p pdfmath-service --lib -- providers::
export PDF2ZH_TEST_FONT_DIR="$HOME/.cache/babeldoc/fonts"
cargo test --locked -p brayer --lib -- \
  engine::typeset:: engine::layout_rpc:: engine::text_engine::layout:: \
  engine::own_engine:: engine::glossary:: ttf:: canvas::
cd ../..
```

- [渠道测试](src/providers/tests.rs) 与 [网络测试](src/providers/network/tests.rs) 将各渠道指向回环服务器或本地测试进程。检查路径、请求头、参数、响应、认证失败、限流、取消、超时、恢复词表后的缓存命中、模型隔离、并发及命令进程清理。
- [排版测试](../vendor/brayer/src/engine/text_engine/layout.rs) 校验中文和双向文字中的公式基线、缩放、样式与右边界。[字形测试](../vendor/brayer/src/engine/typeset/shaping.rs) 校验混合文字顺序、字体覆盖和字形宽度。可另用 [单页公式样例](../vendor/brayer/tests/fixtures/math-page.pdf) 检查行内公式和独立公式的实际输出。
- [Python 调用测试](../../../tests/native/rust-bindings.py) 验证多个乱序请求、同文并发合并、附加缓存参数、JSON 请求隔离、术语翻译与提词提示、关闭时取消，以及原 BabelDOC 适配接口。`--profiles` 还会对 24 个渠道分别使用原始和已验证的 Python 配置进行握手，检查模型能力声明，全程不发送测试译文。
- [离线进程协议测试](../../../tests/native/rust-binding-contracts.py) 使用本地模拟命令验证已转换的 DeepSeek 参数、旧版导入、超长响应、空闲内存、子进程中断与超时回收。

在安装了当前仓库 [Python 绑定](../../../bindings/python/) 的环境中执行以下命令。最后一条额外需要原 BabelDOC 0.6.2 及配套离线资源。

```bash
python tests/native/rust-binding-contracts.py -v
python tests/native/rust-bindings.py --bin desktop/RustHost/target/release/pdf2zh --profiles
python tests/native/rust-bindings.py --bin desktop/RustHost/target/release/pdf2zh --legacy
```
