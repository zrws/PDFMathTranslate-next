# EasyUI 参考的原生界面改版

分支 `codex/easyui-native-2026-12-10`，基于 `b76c50de63a03f9d8c085adc674bc9ac33a2d8a8`。用户明确授权按 EasyUI 的交互参考改版，保留 WPF 与已有业务。组件映射见 [设计记录](reviews/native-desktop/EASYUI-NATIVE-BRIEF-2026-12-10.md)。

- 工作台用 CardAction 与 DataGrid 组成批量导入区，整理语言和输出选项，扩大右侧预览，固定提交位置。长文件名省略显示并保留完整工具提示。
- 渠道页用 AutoSuggestBox 搜索和选择真实探测结果，支持查看完整列表和手动输入。渠道更换清除旧建议。探测、测试和保存按钮显示真实请求状态。
- 工作台与任务队列用库 Badge 映射准备、翻译与排版、整理、完成，继续显示后端具体阶段。文档输出保留按文章归组，并将每个版本的实际路径和打开操作放入可展开条目。
- WPF UI 与 XamlFlair 使用既有锁定版本。组件检查未发现手写样式、模板、画刷或 Storyboard。Python、BabelDOC、接口、安装器与更新器源码对基点无差异。五个修改后的页面均保留原有命令与事件绑定。

## 本轮验证

`verification/native-desktop/easyui-validation-094de3b809` 的 Debug、Release、33 项 .NET 检查和组件约束均退出 0。Release 编译报告包含基点已有的 CS0168 警告。

`verification/native-desktop/channels-workflow-97a3ed3351` 使用本轮 Debug WPF 与此前包内 Python 后端，实际 0，耗时约 301 秒，观察错误和剩余自有进程为 0。记录的 31 个原生源码文件、11 个包内 Python 文件和 DLL SHA 均与测试字节相符。模型真实过滤、渠道切换、503 错误反馈、页面动效实际时钟及减少动效、980 DIP、长文件名和浅深色均有本轮证据。实际完成 7/2/1 页的三份双语任务及一份七页仅译文。源目录保存、目录切换、中文版本、丢响应恢复、展开版本的实际路径和两种操作、重启均通过。回环夹具提供文本回答，BabelDOC 完成排版和输出。补充的 `easyui-validation-094de3b809/pdf-body-check.json` 确认四份产物的 17 页均能提取到实际夹具正文。

前一轮 `channels-workflow-dfc5ac24cf` 实际 1，首任务发生已知间歇引擎超时，另两任务完成。保留原件及失败状态。新版对该超时的根因没有给出结论。首个布局验证 `channels-workflow-2ba9641792` 通过，运行的是较早的界面字节。

Windows Computer Use 在隔离 Debug 实例实测打开并关闭 PDF 文件选择器。隔离 USERPROFILE 初始缺 Desktop，显示了路径提示，嵌套窗口的文件名焦点操作未完成多选。多选业务由程序内运行测试覆盖。跨屏 DPI、OS 拖放、文件夹选择器输入、真实提供方翻译与公式质量未在本轮验收。最终 PNG 为实际 WPF 窗口 VisualTree 渲染。

本机 Release 预览在 `.local/easyui-native-preview-20261210/PDFMathTranslate.exe`，独立便携 home 与原日常配置分开，引入既有本地锁定运行时和已复制的离线资源。首次直接从 Build 目录复制的 apphost 找到系统的旧 .NET。改用 Release publish 产物后，实际观察到包内私有 .NET 10.0.14、非零 HWND 与翻译服务已就绪。该入口依赖此电脑上的本地运行时目录。

[独立复审](reviews/native-desktop/LOCAL-EASYUI-NATIVE-REVIEW-2026-12-10.md) 核查差异、SHA、测试和关键图后确认本轮功能分支没有阻断项。

## 界面截图

- [工作台](verification/native-desktop/channels-workflow-97a3ed3351/ui/04-batch-ready.png)
- [980 DIP 窄窗口](verification/native-desktop/channels-workflow-97a3ed3351/ui/03-three-files-980.png)
- [渠道与模型](verification/native-desktop/channels-workflow-97a3ed3351/ui/02-channel-management.png)
- [七页译文与任务阶段](verification/native-desktop/channels-workflow-97a3ed3351/ui/06-translated-page-seven.png)
- [文章记录与展开后的版本](verification/native-desktop/channels-workflow-97a3ed3351/ui/07-article-history-and-save-directory.png)
- [深色输出](verification/native-desktop/channels-workflow-97a3ed3351/ui/08-results-dark.png)
