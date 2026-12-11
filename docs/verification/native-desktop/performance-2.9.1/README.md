# PDFMathTranslate 2.9.1 性能和 Windows 安装验收

正常 Release 启动的 EasyUI 可见时间中位数由 13.00 秒降至 6.40 秒。单页排版模型的中位初始化由 8.32 秒降至 6.48 秒，峰值工作集由 424.50 MiB 降至 348.02 MiB，在推理与其后一秒等待期间的 CPU 累计时间由 10.80 秒降至 9.05 秒。Windows 电脑测试结果见下表。

本轮从 `b3540a2` 开始，最终产品源码为 `ce73b08dae3d023e4c93b8d033d536a25aaa74ea`。保留 WPF、EasyUI、锁定的 Python 与 BabelDOC。新启动流程重叠 WebView2 和 Python 后端初始化，并按需创建原生回退页面；正常空闲时不再进行固定 160 毫秒轮询。后端未就绪时，导入 PDF 和渠道编辑入口显示等待状态。

BabelDOC 将模型文件直接交给 ONNX Runtime，并从其会话读取原有类别和步长。Windows 任务的推理线程在等待时休眠。CoreML 分支仍保留需要的模型图变换。[ONNX Runtime 线程文档](https://onnxruntime.ai/docs/performance/tune-performance/threading.html)

安装器使用 LZMA2 固实压缩并将升级清单安排在压缩流首位。桌面载荷省去 Tcl/Tk、IDLE、ensurepip 和 CPython 开发头文件及导入库。与上一次 WPF 安装包相比，下载体积从 215.46 MiB 降至 183.13 MiB，下降 15.00%；解压载荷从 758.71 MiB 降至 743.37 MiB。[Inno Setup 固实压缩文档](https://jrsoftware.org/inno-setup/documentation/topic_setup_solidcompression.htm)

| 证据 | 内容 |
| --- | --- |
| [性能和尺寸对照](comparison.json) | 同一台 Windows 电脑上交替运行旧、新版本，每版三次取中位数。启动指标为从进程启动到 EasyUI 导航可见；模型对照覆盖初始化、单页推理和等待期间 CPU。 |
| [回归测试清单](regressions.json) | 49 项 Python 专项和 33 项 .NET 检查。旧 WPF 版对照的一次翻译超时已记录，未用于推算整篇翻译加速。 |
| [打包应用运行](ui-result.json) | 真正 Windows WPF 窗口，使用候选包的 Python 和同一 Web 资源，完成 7、2、1 页翻译。末页有中文，58 次翻译请求与 SQLite 对账。 |
| [提前关闭](early-close.json) | 在真实 Release 窗口出现时关闭，退出码为 0，没有直属 Python 后端存活。 |
| [覆盖升级](upgrade.json) | 使用从 GitHub 下载并校验的公开 2.9.0 安装器安装后，使用新包覆盖，核验用户文件、窗口运行和中文卸载。 |
| [更新协议](update-protocol.json) | 生产 UpdateService 按 2.9.0 版本请求回环清单，下载真实候选安装器并重新核验大小和 SHA-256；当前版本不会收到同版本更新。 |

公开旧版 2.9.0 的更新器在文件写入句柄关闭前尝试读取同一文件以校验 SHA-256。公开 tag 的更新器源码在本机回环夹具中重现了 Windows 错误 32。若旧版遇到此问题，请下载 2.9.1 安装包在原目录覆盖一次。线上更新清单继续包含完整的安装包校验值。[复现证据](legacy-update-limit.json)

性能数值为本机受控测试结果。单页 ONNX 合成图未产生检测框，六次的类别和步长元数据一致；三份实际生成的 PDF 用于独立验证工作流。三份 PDF 的回环模型服务用于验证任务、排版和调用记录；线上模型耗时、真实论文翻译质量和 GPU 使用不在本轮测量范围内。

公开 2.9.0 没有程序文件归属清单。覆盖后实测仍保留约 386.72 MiB 的旧文件，中文卸载后隔离安装目录只剩测试 home。下载体积降幅和全新解压载荷不代表覆盖安装当下释放了同等磁盘空间。

正式 v2.9.1 已发布，tag 指向产品源码 ce73b08。公开更新清单和下载安装包均已独立做 SHA-256 对照，生产更新客户端也通过了从正式源发现、下载和校验的流程。[GitHub Release](https://github.com/zrws/PDFMathTranslate-next/releases/tag/v2.9.1) · [公开产物校验](public-update.json) · [更新客户端实测](public-updater-client.json) · [独立复审](independent-review.md)
