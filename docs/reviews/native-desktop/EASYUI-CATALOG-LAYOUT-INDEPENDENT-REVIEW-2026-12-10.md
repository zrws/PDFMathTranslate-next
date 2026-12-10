# EasyUI 目录选型与工作台布局独立复审

审核日期：2026-12-10。审核者未参与实现，只读检查本轮差异、现有运行记录及截图；未运行程序、构建或外网请求，未暂存文件。

## 结论

本轮所审范围未发现剩余阻断，可在 `codex/easyui-official-wpf` 普通提交并推送供复审。该结论针对当前工作树和下述实际运行字节，不批准合并 main、tag 或 Release，也不是新安装包验收。

## 已关闭的问题

- **L01 预览目标混用**：前端按有效待译文件或任务建立预览身份，待译文件存在时不使用译文；目标变化通过组件 key 重置局部译文状态。任务行的 `previewTask` 在选任务前清空 `SelectedFile`，宿主发起请求前核对 identity 和译文可用条件。前端清理旧 effect 后忽略旧响应。提交移除所选文件时同步选择剩余文件，避免保留已经离开待译列表的对象。
- 最终夹具为三篇 PDF 写入不同的 `Paper 1/2/3` 首页标识。DEBUG 验证不仅看标题，还将待译文件、历史任务、取消任务切换后的实际 WebView 图像 data URI 与对应后端源 PNG 完整字节比较；译文第 7 页也比较对应后端 PNG。原先“译文状态残留后显示错误文件”及“切换未完成任务后卡住”的路径已获本轮覆盖。
- `SmoothAccordion` 增加唯一 trigger/panel ID、`aria-controls`、`aria-labelledby`、`aria-expanded` 与按钮 type。长文件名采用图标和页数独立槽、文本截断并保留完整可访问名称。工作台恢复真实批次摘要。

## 本轮证据与视觉

最终运行根：`docs/verification/native-desktop/channels-workflow-9f123fc4d5`。

- `result.json`：`passed=true`、`actual_exit=0`、无超时、观察器错误或存活身份；`ui/ui-result.json` 全部检查通过。
- `actual-tasks.json`：3 个真实完成任务及 1 个取消任务。`pdf-audit.json` 记录双语输出分别 1、2、7 页，末页有中文。实际验证包含三文件导入、模型与渠道命令、隐藏密钥草稿清理、按行身份取消/重试、源目录输出、自定义目录及重复保存版本。
- 已独立目视 04、05、07、08、09 五图。980×720 与 1380×920 窗口的文件行、语言、主要按钮和翻页区域未见横向挤出；长标题仍留页数和移除入口。文章归组、浅色/深色的保存路径文字可读。09 显示第 7/7 页、译文开关开启及右半中文。
- 本轮 33 项原生源码及 11 项包内 Python 文件与 provenance 全部匹配；driver、ownership helper 哈希匹配。运行 DLL/EXE、隔离 profile 与记录一致；当前 Web dist 的 4 个文件与实际发布目录逐字节哈希相等。

记录的基点为 `1b37334dd165faaff11d9069eb45ae4147a92762`，`source_dirty=true`，因此不能把该基点称为已包含本轮全部源码的冻结提交。后端使用现有 packaged runtime，界面为本轮实际 DEBUG 发布。

关键 SHA256：

| 项目 | SHA256 |
| --- | --- |
| 实际 UI DLL | `91B5FC8715D0F39945DCEBFE656DB8AED15CAB289E4D12570AB7DEE0244100D5` |
| provenance.json | `BA53699A3363A6FBBB9A3804BF5F000D648A26F689B35CAC6EADEEF0A823C5EF` |
| result.json | `94944D37347DD276C2EA189DC4F4204D3E289A63BDB255C4BB9B26C44E09C72F` |
| ui/ui-result.json | `D30930B1E6A7DD28912E91CECD604A0E79B7A0CE09DFEC137700D71717ADE63A` |
| 当前 main.tsx | `4CB07E9CB9B6F4C2245A8A1A25172983E8F6F05C65E2F9594BF9FF268AD64E0D` |
| upstream.json | `114B8FD27D64326FB4FC75E2E123777405A7AC8534644E46D1C2B310E45253B6` |

## 142 项目录与来源

目录正文有 142 行、142 个不同预览 URL，另有 12 项交互抽查记录；本机有 142 张默认态预览及对应元数据，12 项交互记录均为通过。审核者核对了结构、记录和采用组件源码，没有独立操作全部 142 项，不能据此宣称它们的全部交互或辅助技术路径通过。

采用组件仍来自 EasyUI 固定提交 `bffca39c47c9d212356ba62cc8bee7571c7adc82`。`upstream.json` 的 18 项当前文件哈希均匹配；原有 17 项 pinned 原件与记录匹配。新增 SmoothAccordion 原件与该提交本机 checkout 的原文匹配，SHA256 为 `0AEA9F90244EA982D08063B747C01F486A408583466F46A980147CAC2D58E59A`，注册表 SHA256 为 `7812BE3D1FEEAC5580DEEE90F8F473598F02C785C2D32228679A5EAF7A46483F`；ARIA 适配后指纹已单列。上传器只清理本机组件持有的完成 File 对象，已导入列表由真实宿主状态统一展示；未将演示上传结果接入业务。

本轮未引入新依赖或新自写 CSS 文件，布局使用既有组件与工具类。EasyUI 许可及 WebView2 LICENSE/NOTICE 在实际发布目录保留。

## 验证边界

本结论不继承旧轮界面通过结果。现有 PDF 断言证明流程、页数与预览文件身份，固定回环回复不证明翻译语义、公式质量或任意论文排版。截图来自真实 WPF 窗口中的 WebView2 CapturePreviewAsync，不代表系统文件对话框多选、OS 拖放、跨屏 DPI、完整屏幕阅读器或全部键盘路径已经验收。本轮也未重做完整安装升级、资源性能基准或全面 WebView 攻击矩阵。
