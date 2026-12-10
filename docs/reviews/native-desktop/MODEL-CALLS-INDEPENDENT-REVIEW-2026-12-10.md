# 第三方渠道、调用记录与玻璃界面独立审核

本轮从 2026-12-10 开始审核。审核者未参与实现，仅阅读源码、已有工件并作文件哈希比较；未启动应用、构建或外网请求，未修改业务文件或暂存。

## 最终结论（2026-12-11）

本轮所审范围无剩余阻断，允许普通提交并推送当前功能分支供复审；不批准合并 main、tag 或 Release。C05/C06/C07 均已整改，另保留一项非阻断的短调用计时精度限制。

产品实现为 `ff4c4905e51edb9c8d896831dbe6d7ccdd9b075a`，其后 `25542ae2a0dc1190d077004519339351a831798b` 只更新三个上游适配指纹与说明；调用功能实现与后端测试基点为 `b463be826acf3d3eafc2de7211529d0327987103`。最终构建 `7cddc527a8d8` 绑定 `25542ae`，`source_dirty=false`。运行驱动记录的全工作树 `source_dirty=true` 不等于产品源码漂移：两轮的 33 项原生源码及 14 项包内 Python 绑定均已独立匹配当前字节，包内全部 58 项产品文件另行逐项与仓库来源比较通过。

## 已审源码与修复

- 调用表仅接收固定字段，正文、响应原文、URL、认证字段及异常原文不进入记录。错误显示使用有限错误码，未知 Token 用量保留 null。任务 ID、文件名与渠道从父端冻结任务取值，探测记录使用该次草稿闭包，不读取后来切换的全局渠道。
- ContextVar 隔离并发调用用量；翻译命中本机缓存时跳过记录。耗时计入一次实际 `do_*` 引擎调用及其中重试等待，不包括此前队列、QPS 或 request budget 等待。记录数量不代表 HTTP 尝试次数或账单总量，强制结束前尚未返回的调用也不保证有完成记录。
- SQLite 按最近 2,000 行保留，支持按任务、失败状态及游标查询；查询使用参数绑定。数据独立保存在既有应用 home 的 `config/model-calls.sqlite3`，未替换任务历史文件。CLI/web 不设置 worker sink，调用观测默认不启用。
- **C05**：切服务时清旧地址、模型和未保存密钥，改变主机时丢弃未保存密钥；后端禁止不重新输入密钥就跨服务/主机继承凭据。旧任务重试增加来源比对，拒绝把当前渠道的新主机密钥发往旧快照地址。
- **C06**：原生 `SaveSettingsCommand` 保留渠道与偏好的事务性保存及成功后清凭据；Web 常规偏好改用独立 `SaveGeneralSettingsCommand`，不提交隐藏的渠道草稿。失败保存保留草稿。
- **C07**：玻璃追加后一度遗漏上传器、ModelPicker 和 GlassNavbar 的适配指纹。后续来源元数据修正保留上游原 SHA，并单列当前适配 SHA 与说明；不将适配正文冒称未修改原件。
- 自动更新、运行数据迁移、任务存储、设置事务和安装器文件均不在本轮功能修改范围。原有更新与历史保留逻辑未被替换。.NET 检查仍覆盖 preview 不访问正式更新源、旧 latest 协议、版本比较、安装前哈希复核、拒绝重定向和失败下载清理。

## 已核证据及限制

`model-calls-b463be8/test-provenance.json` 记录 49 项后端测试与 33 项 .NET 检查的命令、源码 SHA 和原始结果 SHA；两个日志 SHA 已独立匹配。23 项绑定中，后端与 VM 字节保持一致，`main.tsx` 和 DEBUG 验证入口因随后玻璃追加而改变，因此该记录不能单独证明新玻璃界面已通过。

`channels-workflow-dc40b64483` 是早期源码流程通过记录；`channels-workflow-843f08fcaa` 是原生回退源码轮，实际退出 1，原件保留。后者已完成大部分功能断言，但最终枚举测试 home 中的 Windows Content.IE5 重解析目录时失败，不能计为完整通过。最终实现将该验收枚举改为跳过重解析点，拒绝跟随本轮 home 以外的目标；新轮结果待核。

已独立目视 `channels-workflow-05551312f5` 的玻璃 02、03、04 图：导航七入口、模型表单、980 窗口中的语言、文件行和主动作未见横向挤出。该轮为布局初验，不能代替最终完整翻译流程。玻璃导航及导入卡使用固定 EasyUI 提交 `bffca39c47c9d212356ba62cc8bee7571c7adc82` 的 GlassNavbar/SpotlightCard，减少动效由 MotionConfig、页面过渡条件和停用指针跟随共同处理；未验证完整辅助技术、OS 输入、跨屏 DPI 或实际帧率。

## 最终包与真实流程

集中交付目录为 `docs/verification/native-desktop/glass-models-ff4c490`。全量 Python 日志为 149 passed、74 warnings，日志 SHA 与 web-provenance 匹配；专项 49 项和 .NET 33 项的命令及结果绑定另保留在 `model-calls-b463be8`。

- **EasyUI packaged 流程**：`channels-workflow-1031a19d4e`，实际退出 0、全部 UI 断言通过、无超时、观察器错误或存活身份。测试使用实际 DEBUG WPF 窗口、最终 Web bundle 和最终打包 Python，不能将 DEBUG DLL 称为 Release DLL。
- **独立数据库复核**：审核者使用标准库以只读模式重新打开该轮退出后的 SQLite。63 行为 58 条成功翻译、3 条成功测试、1 条失败测试及 1 条成功模型探测；与回环服务的 58 次翻译 POST、4 次测试 POST 对应。58 条翻译的任务 ID、文件名及返回的输入/输出 Token 12/16 全匹配；唯一失败为 HTTP 401，凭据、URL、正文与提示词夹具标识均未进入记录。该本机数据库 SHA256 为 `6BA7F55F6DB011ACDB2D4DE22FAC07A4C31E87671BF1D0D31B3B363D46F890C7`，数据库原件不需要提交到 Git。
- **原生回退 packaged 流程**：`channels-workflow-e9f79d3cf5`，实际退出 0，42 个 true 布尔检查（不含 passed）独立计数匹配。覆盖三篇文章、第七页、仅译文、源目录/自定义目录、多版本、丢失响应恢复、渠道及保存偏好重启恢复、凭据脱敏，无残留。此前 `843f08fcaa` 的枚举失败及 `4b983d51ff` 无完整 ui-result 的尝试仍保留，不继承为通过。
- **截图与文件身份**：已目视最终调用记录 10/11/12 图，任务筛选、401 原因、模型、用量和耗时可读；最终 UI 还实际断言译文第 7 页与相应后端 PNG 的完整字节相等，待译文件和任务切换后的源图身份也匹配。PDF 审查记录为 7、2、1 页输出，末页均有中文；源目录与自定义目录的实际保存及版本结果已断言。
- **组件及 Web 字节**：20 项上游/适配记录重新计算全部匹配。当前构建 dist、实际 DEBUG 发布目录、最终 Release payload 的 JS/CSS 哈希一致；安装记录继续核对安装后的同一 bundle。
- **最终包内容**：独立扫描 16,448 个载荷文件和 16,447 条 owned-files.tsv 记录，集合覆盖准确，重复、重解析点、额外文件、缺失和哈希不符均为 0。58 项产品源码/资产的仓库与包内字节全部匹配；Python、补丁、NuGet 锁及拥有清单 SHA 与构建报告一致。
- **中文安装与普通 Release 启动**：安装和卸载均退出 0。安装后 DLL、EXE 与 payload 哈希一致，实际正常窗口经 Windows UI Automation 进入渠道和调用记录页并退出 0，记录含本次 PID、创建时间、文件/脚本 SHA 与独立 home。argv 为空，无 DEBUG 验收入口，但显式启用了 `--force-renderer-accessibility` 环境参数以支持 UIA。未知用户文件保留、拥有应用文件移除、标准安装注册项清理均为真；该烟测未另做一次完整 Release 翻译。

关键 SHA256：

| 项目 | SHA256 |
| --- | --- |
| 安装器，225,925,261 B | `A26C20DF506DFA49DCD62788D3E4F7F8F65A37159462167CD71842C9CB82C679` |
| Release DLL | `2F6E18D2A5C722F33E2EC2FF86E7CAABEDD37DD7CA5370077B0ECC6EF39D67C2` |
| DEBUG 验收 DLL | `D7B0C2111678AB1228508FCE95D462C9FBA879B2C63C13FAEF34AACCE3830749` |
| EasyUI 流程 provenance | `9707014BCBFA09E6F707FA294A51EA3A74E8FCDB204C9B9EB21130E09EB0E03D` |
| 来源清单 upstream.json | `38BB9617964A6CD94050DDA54EF4E8E847FDAFB7D0FF8E9BBB023374C7660C5C` |
| installer-smoke.json | `5BE745C47A872F84FA302CC444B6D7281EF79F22DA4D132A108ACE3E19091BB1` |
| installed-release.json | `2871F5C6DFED50EA50B893940137E324A3892C6A42D3A802330F3F9DC07E5084` |

最终 verification-index 曾把 native_run 误写为整段对象字符串、native_ui_checks 误写为 0；衍生汇总已改为准确根与 42，审核者独立复算一致，原始 native-tests 未改。正文引用原始运行记录及已更正的摘要，不采用错误计数。

## 保留限制

**P2 计时精度**：本机 CPython 3.12.13 的 `time.get_clock_info('monotonic')` 实际为 GetTickCount64，分辨率 0.015625 秒；当前短调用的 0/15/16 ms 属于约 16 ms 的量化结果，不能解释为真正零耗时。建议后续使用该机基于 QueryPerformanceCounter 的 perf_counter，或在界面标明短耗时精度。此项不阻断功能分支推送。

本轮验证后端重启与退出后持久化，没有重做跨版本真实用户历史迁移。固定回环回复证明工作流、文件身份和返回用量采集，不证明真实服务商计费、全部第三方网络配置、翻译语义或公式质量。OS 文件/目录对话框输入、OS 拖放、跨屏 DPI、完整屏幕阅读器组合、实际帧率和全面 WebView 攻击矩阵仍不在通过范围内；普通 Release UIA 导航通过不扩展为这些能力通过。未发布任何 tag 或 Release，审核者未执行提交或推送。
