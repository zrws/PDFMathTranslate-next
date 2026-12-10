# WPF 内嵌官方 EasyUI：独立终审

分支 `codex/easyui-official-wpf`，基点 `1a035a4323d52d42c7e9494bc8960f72bf787889`。用户本轮明确授权 WPF 宿主内嵌官方 EasyUI，前轮“不引入 WebView”的实现选择不作为本轮禁止条件。审核者未参与实现，仅只读代码、来源/许可、运行记录、文件 SHA 和截图；未启动程序、联网或执行 Git 暂存。

**结论：本轮已识别阻断关闭，没有剩余的功能分支推送阻断；允许普通提交并推送供复审。** 不批准 main、force push、tag 或 Release，不把本轮 DEBUG 工作流称为完整新安装包验收。

## 代码边界与修复

EasyUiSurface 的导航与消息来源要求精确本地 entry；frame/new-window、权限和下载拒绝，WebResourceRequested 只放行本地同 host 的 entry/assets，CSP 禁止 connect/object/frame/form 外传，host object、开发工具、密码自动保存与自动填充关闭。网页消息只有枚举动作/字段，没有通用 HTTP、任意执行或任意文件读取入口。PDF 导入接受 CoreWebView2File 或原生文件选择器，网页提供的普通路径字符串不能直接作为导入能力；打开文件从已有任务保存列表按索引获取并限制 PDF/CSV。VM 新密钥未序列化回网页。以上为静态边界审核及有限运行检查，不宣称逐项完成了外网/权限攻击矩阵。

- W01：离开设置发 discardCredential，两个界面切换均清 NewApiKey/ClearChannelKey 并触发统一草稿重置；隐藏桥拒绝业务消息，页面不会以空密码框保留不可见旧草稿。R5 实际流程验证换页及切换原生后重新测试/保存仍使用正确已存密钥。
- W02：取消/重试改为一次 taskAction 带行 id，原生 dispatcher 同步验证/选择后执行旧命令，移除跨两次 RPC 对全局选择的依赖。实测先故意选择另一任务，再取消/重试目标行：仅目标取消并生成重试任务，另一项未被取消。
- W03：官方 Input 恢复页码输入/跳转，输入有界；预览结果与请求页码通过真实图像核对。

Python/BabelDOC、接口、持久化、原任务业务、安装器与更新器未改。VM 只增加清密钥草稿辅助方法；原生回退仍保留。网页保留语言/页码/输出、模型与渠道、术语、资源、保存与版本、历史/待同步、更新及界面切换动作。状态使用实际 VM/任务，不以模拟上传分支完成导入；真实上传 handler 始终传入官方组件。

## 官方来源与许可

固定源为 EasyUI `bffca39c47c9d212356ba62cc8bee7571c7adc82`。独立核 `.local/easyui-pinned-upstream` 的17份原件，SHA 全匹配 upstream.json；11份当前仍逐字节相同，6份有局部适配：文件上传、表格、展开行、模型选择、侧栏和开关。已对照适配为中文/主题/ARIA及真实动作回调；MorphingButton、Stepper、官方 tokens 等保持原件，没有把重写组件伪称官方直接使用。

EasyUI MIT 原文保留，ModelPicker 内嵌 LobeHub 版权/许可保留，npm 第三方许可汇总随 dist 发布。新增 WebView2 锁定包及 LICENSE/NOTICE 通过 csproj 的 GeneratePathProperty/Content Link 同时复制输出与发布目录，build-native 兼容预先存在的 licenses 目录。R5 实际目录中两份 WebView2 许可存在；不以 .NET SDK 条款代替新依赖许可。

## R5 实际证据与身份

`channels-workflow-8adfef5eb7`：actual_exit=0、passed=true、timeout=false、error=null、observer_errors=[]、surviving_identities=[]。这是本轮 DEBUG WPF/WebView2 加此前锁定包内 Python，source_mode=packaged；provenance 的 source_dirty=true 如实保留，不能把基点当实际实现提交。

实际 DLL SHA256 `D2F525A0DF7CC37CE4BA5B524203608E64C90E6984C788494D472114C605BF8B`、EXE `9B6D8107A8335E5F96387476F0337149A80F03C2858D284AB235C992FE27A35A`。33 个 native 源文件与11个包内 Python 的记录 SHA 均独立匹配；实际加载目录的4个 dist 文件与当前 dist 逐字节一致，另含 EasyUI MIT。后续只扩展 DEBUG 精准预览夹具，不把该测试文件的新字节说成 R5 已执行。

R5 真实导入7/2/1页三份文件，取消目标行后重试，最终三份 dual 任务完成、一份取消历史保留；七页输出及源旁/自定义目录、中文版本均实际产生。模型选择、密钥草稿丢弃、指定行操作、文章组和浅深色图有本轮记录。独立查看图03/04/07/08，模型弹出层、980窗口、文章记录和保存目录可读，内容以滚动容器容纳。

R5 原图09不是译文：旧测试以 textContent.includes("译文") 误选“仅译文”输出开关，预览仍为原文。该原件及原结果保留，不能作为译文第七页通过。精准复跑根 `easyui-translated-preview-8adfef5eb7` 复用任务 `ddf220b5ce5e4b9e`，使用唯一 aria-label 的预览开关并断言 aria-checked=true；网页 img src 与 `vm.PreviewAsync(7,true)` 的实际 PNG base64逐字节相同。结果 passed=true，实际 DLL `1AB4853E7CACFB66847FF1533CEF766DB54C138FF019B505B5D982946DFC1FE5`，仅夹具扩展。

独立目视 `09-easyui-page-seven-translated.png`：译文开关开启、第7/7、dual右侧中文明确可见，关闭了这项证据误判；没有重新翻译任务。该精准根所读 UI 结果不含外层 exit 字段，因此不补写独立外层退出值。

| 补证工件 | SHA256 |
| --- | --- |
| 精准预览 ui/ui-result.json | `703578F1751E7E03A6C9CC765FBD7966841E10DA518D295B61AFB08B91A24D49` |
| 精准译文第七页 PNG | `1FF37C4350B455124C0201EA604FE0FCCC56A2B31BB862C7B4B78C730E09BB73` |
| R5 provenance.json | `57AF7F992DF1152245EDAB1662E482E5BC8094805EFAA18130A6482751DEAC93` |

## 限制

图为运行中 WebView2 CapturePreviewAsync，不是 OS 输入自动化。系统文件/目录输入、拖放、跨屏 DPI/辅助功能未因这些图而通过。回环恒定回答及 last_page_has_chinese 不证明真实提供方翻译、公式或复杂版式质量；不继承旧质量通过。运行时依赖本机 WebView2；旧间歇引擎启动超时风险仍保留。未新增完整安装生命周期/性能矩阵、外联攻击矩阵或最终安装包复核结论。上述限制不阻断本轮普通功能分支供复审，也不构成发布许可。
