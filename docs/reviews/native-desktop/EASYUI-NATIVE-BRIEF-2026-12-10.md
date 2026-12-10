# EasyUI 参考的 WPF 组件界面修订

用户已明确授权直接实施，保留 WPF、全部现有功能与真实状态绑定，使用组件库和动效库，禁止手写样式。基点 b76c50de，分支 codex/easyui-native-2026-12-10。现有已跟踪工作区干净，旧未跟踪材料保留。

## 参考与映射

查阅 EasyUI 官方组件及 public/prompts 原文；GitHub 访问使用单次 127.0.0.1:7897 代理。EasyUI 是 React/Tailwind/Framer Motion，参考交互原则，不在原生程序引入 WebView 或 React。官方仓库 MIT，未复制组件源码。官方 prompt commit bffca39c47c9d212356ba62cc8bee7571c7adc82；Anti-Slop UI 828a28b1a0ad8d799dd39282bfa3c1013880944d 作为研究资料，没有安装/执行远端技能。

| 来源 | 原生映射 |
| --- | --- |
| https://easyui.site/components/animated-file-upload | CardAction 多选/拖入入口、DataGrid 文件列表、库 ProgressRing 绑定 ImportBusy；沿用真实导入和逐份移除/清空命令。 |
| https://easyui.site/components/model-picker | AutoSuggestBox OriginalItemsSource 默认过滤，Model 仍为双向输入；已有渠道、探测和服务接口不变。 |
| https://easyui.site/components/advanced-data-table | 原虚拟化 DataGrid、真实共享 TaskStore/TaskRow 与操作命令，保留选择/进度/重试/取消/保存。 |
| https://easyui.site/components/expandable-data-row | 文章组 ListBox 与 CardExpander 版本详情，保留完整路径/打开文件/目录动作。 |
| https://easyui.site/components/morphing-button | 库 Button、原 AsyncRelayCommand.IsRunning、忙碌文本与原有 InfoBar 结果；不伪造网络成功或自制按钮动画。 |
| https://easyui.site/components/stepper | ItemsControl + Badge，严格按已有 status/phase 展示准备、翻译与排版、整理、完成；不根据百分比推断。 |

## 视觉范围

WPF UI 4.3.0 负责外观、主题/焦点/按压/禁用状态，XamlFlair.WPF 1.2.13 继续负责真实页面淡入及减少动效策略。统一 8/12/16/24 间距、BodyStrong/Caption/Subtitle 层级；缩窄导航、压缩参数、扩大预览、固定主动作。无 CSS、自定义 Style/Setter/ControlTemplate/Storyboard/Brush/Path/Canvas/Border，未另写弹簧动画或新配色。

不修改 Python/BabelDOC、渠道密钥、任务创建、批次快照、设置/事务、输出过滤、源目录平放、版本与幂等保存、更新器和安装卸载逻辑。仅新增只读阶段表示、忙碌文本转换及界面组合。编译/组件约束/.NET 阶段测试、真实多份和七页翻译、目录/输出/重启、浅深色/窄窗/错误状态及 OS 原生窗口操作均用本轮新根验证。远程模型只由回环夹具替代，公式/语义质量不作本轮通过承诺。
