# 可选 Python 接口

桌面版、WebUI 和原生命令行均无需 Python。已有 Python 集成或需要旧版命令入口时，可以另装这个包。它复用原工程的配置类型，在独立进程中运行 Rust 版 pdf2zh。请在干净的 Python 3.10+ 虚拟环境安装，不能与原来的 pdf2zh-next 共用同一导入目录。

从仓库根目录运行下面的命令构建和安装客户端。

    uv build --wheel --out-dir bindings/python/dist bindings/python
    python -m pip install bindings/python/dist/pdf2zh_next_native-2.11.0-py3-none-any.whl

建议把 `PDF2ZH_NATIVE_EXE` 设为可信 Rust 版 `pdf2zh` 的绝对路径。Windows 请指向 `pdf2zh.exe`，Linux 也支持显式指定自己信任的可执行包装脚本。请保留软件包里的字体、模型和运行库目录结构。

未指定时，客户端只自动查找 PATH 中的绝对目录，跳过旧版 Python 命令入口和普通脚本，支持 Linux 下指向 Rust 程序的符号链接。查找时仅读取程序格式和 Rust 版本标识，不会逐个启动候选程序。此检查只帮助识别版本，无法验证发布者身份。使用包含凭据或文档的请求前，请核对下载来源和校验值，避免把不受信任的目录加入 PATH。直接在终端运行 `pdf2zh` 仍遵循系统的命令搜索顺序。用解压目录内的 `./pdf2zh --version` 或 `.\pdf2zh.exe --version` 可确认实际的原生版本。

## 保留旧版命令

wheel 提供 `pdf2zh2` 和 `pdf2zh_next` 两个入口，使用标准库将参数、输入输出和退出码交给原生程序，启动时不导入 Pydantic 模型。原生程序保留 `pdf2zh` 命令名。请勿将 `PDF2ZH_NATIVE_EXE` 指向转发脚本或别名。运行 `pdf2zh2 --version` 和 `pdf2zh_next --version` 时都应看到 `(Rust)`。

两个入口均使用相同的 `PDF2ZH_HOME`、`PDF2ZH_*` 变量和 `config.v3.toml`。例如运行 `pdf2zh2 --config-file ./paper.toml --pages 1 --no-dual paper.pdf`。配置和凭据迁移请参阅[兼容说明](../../desktop/RustHost/service/settings.md)。

使用 Python 的 `ConfigManager` 读取已有工作区时，请在导入 `pdf2zh_next` 前把 `PDF2ZH_HOME` 设为该工作区数据根目录的绝对路径，默认配置位于其下的 `.config/pdf2zh/config.v3.toml`。便携版通常使用程序旁的 `home`。使用安装版或只读便携版时，请按[数据目录规则](../../desktop/RustHost/service/settings.md)确认实际路径，区分预览版与正式版。未指定环境变量时，Python 配置管理器沿用系统用户主目录，不自动查找桌面程序。

## 启动本机 Web 服务

旧脚本可继续调用 `python -m pdf2zh_next.http_api --server-port 7860`，也可在 Python 中调用以下函数。服务由 Rust 版 `pdf2zh --gui` 提供，函数阻塞到服务退出。

    from pdf2zh_next.http_api import run_server

    run_server(port=7860, host="127.0.0.1")

默认端口为 7860。`--port` 和 `--server-port` 等效，传入 0 可自动选择空闲端口。服务不会自动打开浏览器，也接受 `--no-browser`。请使用终端打印的完整地址。服务仅支持 `127.0.0.1`，主机和来源检查都使用这个地址。其他主机会被拒绝。需要远程访问时，请按[共享模式](../../webui/README.md)设置 HTTPS 代理或隧道并显式使用 `pdf2zh --gui --share --auth-file accounts.csv`。

### 继续使用 Uvicorn

旧脚本通过 `pdf2zh_next.http_api:app` 启动时，请选装 `asgi` 依赖。普通客户端、`run_server()` 和原生 Web 服务可跳过此步骤。

    python -m pip install "bindings/python/dist/pdf2zh_next_native-2.11.0-py3-none-any.whl[asgi]"
    python -m uvicorn pdf2zh_next.http_api:app --host 127.0.0.1 --port 7860 --workers 1 --lifespan on --no-proxy-headers --no-access-log

在本机打开 `http://127.0.0.1:7860/`。入口提供 ASGI 3 调用协议，保留原导入方式。路由和文件处理由 Rust 服务提供，没有 FastAPI 路由注册、依赖注入和 OpenAPI 对象。每个数据目录仅运行一个服务。请使用单进程、根路径和本机直连，并保留 Uvicorn 的 lifespan。反向代理、非回环客户端、跨站来源及转发头都会被拒绝。需要远程访问时请使用上面的原生共享模式。

Uvicorn 启动时在空闲回环端口拉起一个 Rust 子进程，退出时回收。配置 `PDF2ZH_AUTH_FILE` 后仍从该文件验证 Basic 认证。修改数据的 HTTP 请求须带首页提供的 `X-PDF2ZH-CSRF` 请求头，详见 [HTTP 接口](../../webui/README.md#http-接口)。上传和下载逐块转发。连接或读取超时时不会自动重发请求。若提交任务后连接断开，请先检查任务列表，避免重复计费。子进程意外退出时请重启 Uvicorn。

## 翻译文档

在应用中可沿用 SettingsModel 和三个高层翻译接口。所有 24 个渠道的设置类均可从 `pdf2zh_next` 或 `pdf2zh_next.config` 导入，两者使用同一组原有配置类型。

    import os
    from pdf2zh_next import SettingsModel, OpenAICompatibleSettings, do_translate_file

    settings = SettingsModel(translate_engine_settings=OpenAICompatibleSettings(
        openai_compatible_model=os.environ["MY_MODEL"],
        openai_compatible_base_url=os.environ["MY_ENDPOINT"],
        openai_compatible_api_key=os.environ["MY_KEY"],
    ))
    settings.basic.input_files = {"paper.pdf"}
    settings.translation.lang_out = "zh-CN"
    settings.translation.output = "./translated"
    print(do_translate_file(settings))

异步调用可用 await do_translate_file_async(settings)。逐事件处理用 async for event in do_translate_async_stream(settings, path)。finish 事件包含 translate_result 对象、token_usage 和工作进程峰值内存 peak_rss_bytes。取消异步任务或对生成器调用 aclose() 会通知 Rust 父进程回收任务。请求通过匿名管道发送，不能把 create_native_request 的内容写入日志。

直接传入原始配置或先调用 `settings.validate_settings()` 均可。DeepSeek v4 的思考模式和推理强度会一并传递给正文和术语渠道。如果在校验后修改了带私有思考选项的 OpenAI 代理地址，绑定会明确报错，防止将凭据转发到其他地址。自定义代理请使用对应的公开配置字段。

使用 `OpenAISettings` 时，若 `openai_base_url` 为 `None`，绑定沿用旧 SDK 的 `OPENAI_BASE_URL` 环境变量。两者都未设置时才采用官方默认地址。`AzureOpenAISettings` 的 `azure_openai_base_url` 为 `None` 时使用 `AZURE_OPENAI_ENDPOINT`，仍需配置 Azure API 密钥。正文和术语渠道分别判断，显式地址优先。其他渠道不会读取这两个变量。地址无效时会报错，设置对象保持原样。

## 直接翻译文本

需要自定义预处理时，可以让 Python 调用同一个 Rust 翻译渠道。一个连接共享缓存、频率限制和网络连接，允许多线程并发。退出上下文会关闭连接并取消未完成请求。

    from pdf2zh_next import NativeTranslator

    with NativeTranslator(settings) as translator:
        print(translator.translate("A numerical example."))
        print(translator.token_count.value)

原有 `pdf2zh_next.translator` 和 `pdf2zh_next.translator.utils` 工厂也可直接使用。

    from pdf2zh_next.translator import get_translator, get_term_translator

    with get_translator(settings) as body:
        print(body.translate("A numerical example."))

    terms = get_term_translator(settings)
    if terms is not None:
        with terms:
            print(terms.translate("A boundary condition."))
            print(terms.llm_translate("Extract the key terms from this paragraph."))

`terms.translate` 会将普通文本包装成翻译请求，需要 Rust 程序声明 `supports_term_text`。`terms.llm_translate` 直接发送调用方提供的提示。两者使用同一个术语渠道及其限流和用量统计。

每个工厂调用会打开一个独立的 Rust 客户端，可以多次翻译。创建时不发送测试译文。使用完毕请退出 `with` 或调用 `close()`。正文和术语工厂可分别关闭。术语工厂读取 `term_extraction_engine_settings`，未设置时返回 `None`。显式调用与文档的自动提词开关相互独立。Rust 根据原配置中的 `qps`、`term_qps` 和工作线程数执行限流。

六个原导出还包括 `BaseTranslator`、`BaseRateLimiter`、`QPSRateLimiter` 和 `get_rate_limiter`。后者返回供调用方自行使用的限流器。内置渠道均返回 `NativeTranslator`，支持 `isinstance(translator, BaseTranslator)`。自定义子类可继续实现 `do_translate` 和可选的 `do_llm_translate`。此包保留自定义类使用的限速与调用记录接口，不含旧版桌面服务、Python 服务商 SDK、`translator_impl` 内部类或 Peewee。

## 旧版低层接口

只有直接调用 create_babeldoc_config(settings, path) 并把结果交给 BabelDOC 的旧集成才需要安装可选的 babeldoc==0.6.2。工厂创建真实的 TranslationConfig，按原字段传递选项，正文和术语服务仍使用上述 Rust 子进程。外部程序自己调用 BabelDOC 排版会加载其 Python 依赖，不能套用 Rust 工作进程的内存数据。使用完毕调用 config.translator.close() 释放连接。历史的内部插件仍保存在 source/，无需随客户端一起安装。

关闭自动提词时，三个高层文档接口不传送停用的术语渠道配置。低层接口仍允许手动调用 `config.get_term_extraction_translator()`，已有的独立术语渠道和限流配置会保留。创建配置不会主动试译，也不会开启文档自动提词。

桌面、命令行和三个高层翻译接口不走此兼容分支。跨语言调用协议见 [Rust 引擎说明](../../desktop/RustHost/README.md)。

## 自定义 Python 翻译器

自己继承 `BaseTranslator` 并实现 `do_translate` 的扩展仍可用 `self.add_cache_impact_parameters(name, value)`、`self.cache` 和调用历史的 `set_worker_sink`。为避免不同模型共用译文，请给自定义类指定唯一的 `name`，并在并发翻译前登记会影响译文的参数。实例会合并相同的并发请求。`health_check()` 与 `ignore_cache=True` 跳过缓存和合并。

这一扩展接口在 Python 进程内运行用户回调。它用标准库 SQLite 保存译文，路径为 `<PDF2ZH_HOME 或用户目录>/.cache/pdf2zh/python-plugins.v1.db`。数据库键为渠道、语言、附加参数及原文的摘要，译文以明文保存。旧 Peewee 文件保留原样。仅此接口使用插件缓存。内置翻译渠道的缓存、进程和限速由 Rust 管理。

## 兼容边界

- `do_translate_async_stream` 每次只处理传入的文件，批量接口使用 `settings.basic.input_files`。即使启用调试也运行原生工作进程。`finish` 中的 `translate_result` 是绑定提供的只读对象，保留原有路径、时长、字符和 token 统计字段，峰值内存单位为 MiB。遇到翻译错误，生成器会先返回 `error` 事件，再抛出 `TranslationError` 的子类。
- `ConfigManager` 沿用原 Python 配置模块的路径和行为。需要将设置明确传给 Python 翻译接口。原生进程只接收这次调用的配置，渠道凭据经匿名管道传入。请避免记录配置对象和请求正文。
- 单个 JSON 请求和文本响应各限 16 MiB，PDF 进度事件每行限 1 MiB。文本服务启动以及 PDF 请求写入的等待上限各为 60 秒。上游翻译时限由渠道控制。关闭时先给原生进程 6 秒回收任务，超时后强制终止。异步调用方提前退出时建议使用 `contextlib.aclosing`。
- `BaseTranslator` 支持自定义实现常用的 `prompt`、占位符、限流和调用计数。通过工厂创建的内置翻译器是 `NativeTranslator`。调用 `translator.add_cache_impact_parameters("version", 2)` 后，相同请求按参数组合分别缓存。键应为字符串，值须能序列化为 JSON。只将摘要交给本机 Rust 程序，参数和摘要都不会发往模型。若旧可执行文件不支持该功能，调用会提示更新。仍无法通过 Python 直接改写 Rust 的数据库或注入任意 Python 排版回调。

## 本地验证

在仓库根目录、已安装当前 wheel 的独立 Linux 环境执行下列命令。将 `--bin` 指向实际原生程序，Windows 使用 `pdf2zh.exe`。

    python tests/native/rust-binding-contracts.py -v
    python -I -m pytest -c /dev/null --import-mode=importlib source/test/test_cache.py source/tests/test_translator_inflight.py
    python tests/native/rust-bindings.py --bin desktop/RustHost/target/release/pdf2zh --profiles

第一组通过本机模拟进程检查超长帧、写入阻塞、取消、异常传播和内存释放。第二组用原有的 12 项回归检查自定义翻译器的缓存、并发和错误处理，需要 pytest。第三组对 24 个渠道分别用原始和经 Python 校验后的配置握手，再通过回环服务器检查翻译、提词、缓存、并发和用量。测试不使用真实供应商账户。额外安装 BabelDOC 0.6.2 并准备其离线资源后，可加 `--legacy` 检查低层接口。

原配置兼容性可复用 [原单元测试](../../source/tests/config/) 和 [配置完整性测试](../../source/tests/test_config_engine_integrity.py)。在安装了 pytest 的 Linux 环境中执行以下命令，先确认导入路径指向安装的 wheel。

    python -c "import pdf2zh_next as p; print(p.__file__)"
    python -m pytest -q -c /dev/null --import-mode=importlib source/tests/config source/tests/test_config_engine_integrity.py
