# 玻璃工作台、第三方渠道与调用记录验收

| 检查 | 本轮结果 |
| --- | --- |
| 产品版本 | Windows WPF + .NET 10 + WebView2，功能提交 `b463be8`，玻璃界面提交 `ff4c490`，来源清单提交 `25542ae`。 |
| 真实桌面操作 | [打包后端的 EasyUI 验收](easyui-tests.json) 覆盖浅色、深色、减少动效、980 与 1380 窗口宽度、三份 PDF 和失败筛选。程序由 Debug 窗口驱动测试，使用与 Release 相同的 Web 资产及打包 Python。 |
| 服务端对账 | [退出后打开数据库重新计数](model-call-audit.json)，58 次翻译、4 次连接测试、1 次模型探测；唯一的 401 由错误密钥触发。58 次均匹配对应的任务、文件名和服务返回的 12 / 16 输入输出 Token。 |
| 输出文件 | [PDF 逐份审查](pdf-audit.json) 显示 7、2、1 页输出，末页都能取出中文文本。[原生回退验收](native-tests.json) 另覆盖仅译文、中文多版本、丢失响应时的恢复、渠道与保存目录重启恢复。 |
| 回归 | [Python 全套](python-all.txt) 149 项通过，输出包含 74 条警告。[49 项专项与 33 项 .NET 检查](../model-calls-b463be8/test-provenance.json) 记录命令、源码与结果绑定。 |
| 组件与产物 | [组件和资产比对](web-provenance.json) 验证了 20 个来源文件。安装器为 225,925,261 字节，较之前的 2c6d02b7d9a7 包增加 8,108 字节；压缩尺寸为 215.46 MiB。 |
| 常规入口和安装 | [直接运行 Release](payload-release.json) 和[安装后运行 Release](installed-release.json) 通过 WebView2 辅助功能参数启用 Windows UI Automation，程序启动参数为空。实际点击模型渠道与调用记录；[中文安装卸载](installer-smoke.json) 核对产品 DLL、Web 资产、注册项与用户文件保留。 |
| 可复查的身份 | [本轮总索引](verification-index.json)、[构建报告](build-report.json)、[运行时路径与源码绑定](provenance.json)、[独立复审](../../../reviews/native-desktop/MODEL-CALLS-INDEPENDENT-REVIEW-2026-12-10.md)。 |

[玻璃工作台](screens/02-easyui-workbench.png) · [三份文档与预览](screens/05-easyui-batch.png) · [窄窗口](screens/04-easyui-batch-980.png) · [模型选择器](screens/03-easyui-model-picker.png) · [深色输出页](screens/08-easyui-output-dark.png) · [全局调用记录](screens/10-model-calls.png) · [错误密钥诊断](screens/11-model-calls-failure.png) · [单篇文档用量](screens/12-article-model-calls.png) · [减少动效](screens/13-glass-reduced-motion.png)

翻译使用本机 HTTP 夹具，样本 PDF 经真实 Python/BabelDOC 管线处理。未测试付费服务商的在线翻译质量或账单。系统原生文件选择框、系统拖放与跨屏 DPI 也不在本轮通过项内。操作进程和管线的验收范围见原始报告。

本机 Python 3.12 的单调计时器分辨率约 16 毫秒。极短调用可能显示为 0 毫秒；用量独立取自服务响应。
