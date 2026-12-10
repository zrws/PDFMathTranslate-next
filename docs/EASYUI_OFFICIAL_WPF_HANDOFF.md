# PDFMathTranslate-next · EasyUI 工作台

应用以 .NET 10 WPF 窗口启动，由 WebView2 从安装目录加载 EasyUI 界面。窗口标题栏提供原生工作台入口。WebView2 运行时或本地界面加载失败时，应用打开 WPF UI 原生工作台。两套界面共用一个 WorkbenchViewModel、一份设置和一个受认证的 Python/BabelDOC 后端。

## 组件

| 页面或操作 | 使用的 EasyUI 组件 |
| --- | --- |
| 工作区导航 | Sidebar |
| 论文多选和拖放 | Animated File Upload |
| 任务、术语搜索与排序 | Advanced Data Table |
| 按文章展开历次翻译 | Expandable Data Row |
| 渠道模型查找 | Model Picker |
| 提交、保存和渠道测试反馈 | Morphing Button |
| 翻译阶段 | Stepper |
| 表单、按钮、开关、反馈 | Form Input/Select、Button、Stretch Switch、Badge、Alert |

EasyUI 源码取自固定的 [官方组件 registry](https://github.com/Surajmaurya1/easyui/tree/bffca39c47c9d212356ba62cc8bee7571c7adc82/public/r)。[来源清单](../desktop/EasyUi.Web/upstream.json) 记录 registry 哈希、原始文件哈希及中文化、无障碍标签和业务接入的差异。前端使用官方主题变量、Tailwind 布局类与 Framer Motion。WPF 标题栏、PDF 位图和结构布局由各自框架负责。

## 行为与边界

- 工作台默认翻译全部页面，每份 PDF 创建独立任务。任务操作通过行 ID 提交，状态与翻译阶段由后台事件同步。原文和译文预览可输入页码跳转。
- 源目录模式把结果直接保存到源 PDF 旁边。自定义目录按文章建文件夹，文档输出按文章和历史任务查看版本。保存使用用户选中的版本类型，重名递增 `_第2版`。已有任务和历史沿用原生后端的模型。
- 渠道可建档、测试、探测模型、保存和切换。界面收到的状态包含密钥是否已设置。离开设置或换界面时清除未保存的密钥草稿。密钥保存在已有的 Windows DPAPI 存储中。
- 本地 HTML、脚本和样式由固定的虚拟 HTTPS 来源加载。WebView2 屏蔽外部网络、子框架、外部导航、弹窗、下载、自动填充和 Host Objects。桥按白名单转发操作。PDF 导入接收真实文件对象或本机文件选择器，打开结果从既有任务的已保存文件取路径。
- 界面动态状态按 WPF 与任务事件合并推送，停在原生工作台时暂停网页同步。界面主题和减少动效继续使用同一应用设置。

## 本地构建与验证

按 [桌面构建说明](../desktop/README.md) 准备锁定的运行工具。`build/build-native.ps1` 先运行 `npm ci` 和 `npm run build`，再打包前端、私有 .NET 与 Python。安装包使用系统的 WebView2 运行时。EasyUI 及 npm 依赖的许可随 `easyui` 分发，WebView2 SDK 许可随 `licenses` 分发。

`tests/native/channels_acceptance.py --easyui` 使用隔离应用数据、真实 WPF 窗口、WebView2 和打包的 BabelDOC。这项流程的专用回环提供方返回固定中文文本，用于检查流程、保存选择和 PDF 输出。

2026-12-10 的新运行通过 33 项 .NET 检查，并完成 [EasyUI 端到端验收](verification/native-desktop/channels-workflow-8adfef5eb7/result.json)。三份 PDF 分别生成 7、2、1 页双语结果。测试验证了渠道连接和模型选取、离开设置时丢弃密钥草稿、指定行的取消和重试、源目录和自定义目录保存，以及 `_第2版` 的实际写入。[PDF 页数及末页审计](verification/native-desktop/channels-workflow-8adfef5eb7/pdf-audit.json)与[构建和截图哈希](verification/native-desktop/channels-workflow-8adfef5eb7/easyui-build-binding.json)随分支提交。

复审发现首轮跳页用例误选了输出开关，原图显示的是原文第 7 页。补验复用该次任务，精确操作预览开关，并将界面位图与后端译文位图逐字节比较。[补验结果](verification/native-desktop/easyui-translated-preview-8adfef5eb7/ui/ui-result.json) · [第 7 页译文](verification/native-desktop/easyui-translated-preview-8adfef5eb7/ui/09-easyui-page-seven-translated.png)

Release 预览从独立便携目录启动。Windows UI 自动化读取到 WPF 标题栏、原生界面切换按钮、本地页面和翻译服务就绪状态。通过程序内部 WebView2 驱动生成的截图覆盖工作台、模型列表、批处理、任务表和深色历史页。实体文件拖放、跨屏 DPI 和真实服务商的译文质量保留为各自独立的验收项。
