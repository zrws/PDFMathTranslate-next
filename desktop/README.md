# Windows 原生桌面预览

渠道与批量修订（2026-11-04）：具名渠道可保存、切换、测试连接和探测模型；密钥以 Windows 本机 DPAPI 保护，不在界面/API 回显。原明文配置迁入原生 home 时先保存可恢复原字节的 DPAPI 归档，再提交脱敏 TOML；用户原配置不修改。受保护归档属于当前 Windows 用户，不能用它代替跨电脑密钥备份。旧引擎翻译入口继续保留，模型探测仅支持 OpenAI 兼容接口。

工作台默认翻译全部页面，多选文件创建逐份独立任务，整批固定提交时的渠道与输出选项。源目录模式将 `文章名_双语对照.pdf` / `文章名_译文.pdf` 直接放在原 PDF 旁；自定义目录按文章建子文件夹。记录按文章归组，重名保留 `第2版` 等版本。默认目录可单独记忆，结果页还能改本次保存目录与输出类型。当前实现及新测试入口见 docs/CHANNELS_BATCH_OUTPUT_HANDOFF_2026-11-04.md 与 tests/native/channels_acceptance.py。

默认发行入口 `PDFMathTranslate.Desktop` 使用 WPF、.NET 10 和 WPF UI 4.3.0。WPF 窗口内的 WebView2 从本地加载 EasyUI 官方组件与 Framer Motion。标题栏可以切换到原生界面，缺少 WebView2 运行时时自动打开原生界面。Python/BabelDOC 继续负责翻译、排版与 CLI。参见 [EasyUI 交接说明](../docs/EASYUI_OFFICIAL_WPF_HANDOFF.md)。

2026-11-04 的 Ardot 界面修订恢复顶部工具栏、原五页导航顺序与左参数右预览，页面由 WPF UI 的 Card/CardControl/CardExpander/InfoBar/DataGrid 等组件组合；原生界面不写 CSS、自定义 Style 或 ControlTemplate。XamlFlair.WPF 1.2.13 提供实际 180ms 淡入，适配缓存页面、减少动效与退出时的透明度恢复；外观偏好保存在本应用数据目录 desktop/appearance.json。组件约束可运行 tests/native/component_contract.py 检查；设计依据见 docs/reviews/native-desktop/ARDOT-COMPONENT-BRIEF-2026-11-04.md。

构建工具可放在项目外的个人工具目录。准备根目录 global.json 指定的 .NET SDK、uv、完整 CPython 3.12.13、Inno Setup 6.7.1，以及可运行 `npm` 的 Node.js 22。构建按 npm 锁生成本地前端，再按 build/dependency-locks/windows-py312.txt 的哈希锁安装 Python 依赖。在仓库根运行以下命令。

```powershell
./build/build-release.ps1 -DotnetExe '<本地 SDK>/dotnet.exe' -UvExe '<本地 uv>/uv.exe' -PythonRoot '<本地 CPython 完整目录>' -IsccExe '<本地 Inno>/ISCC.exe'
```

`-Offline` 使用本仓库 `.local/uv-cache` 和 `.local/easyui-npm-cache` 中预先缓存的依赖。每轮创建新的洁净 venv 与 payload，验证哈希后应用三个 BabelDOC 补丁。NuGet 以 packages.lock.json 锁定。预览构建报告、安装包与 payload 路径写入新的 `dist/native-*/build-report.json`。

安装包自带私有 .NET 10 与单套 Python，不带 SDK、模型、字体缓存或用户配置。首次使用需在「设置」的翻译资源组显式准备 BabelDOC 资源；也可由运维把经清单校验的离线资源放进应用数据目录的 `.cache/babeldoc`。默认 GPU 关闭，翻译任务并发为 1。

数据默认存于 `%LOCALAPPDATA%/PDFMathTranslate`；`portable.marker` 放在应用根目录时改用旁边的 home。测试可通过 PDF2ZH_HOME 指定独立目录。PDF2ZH_APP_ROOT、PDF2ZH_RUNTIME_ROOT、PDF2ZH_SOURCE_ROOT 用于明确的本地开发配置；Release 忽略 development-run.json。应用独占 home 的 writer lock，WPF 与显式旧入口不能同时写入。

旧 WebView 源码保留在 launcher，必须显式 `-LegacyWebView` 才走原构建流程；需另备 WebView2。其本地 HTTP 同样使用随机会话认证，WebView 仅给精确回环源附加认证头，直接浏览器访问会被拒绝。start-webui.py、Gradio 与 CLI 源码兼容入口仍保留，开发者单独运行时应使用自己的隔离 home；默认安装包不暴露它们。

显式旧入口构建可用 `-LegacyRuntimeRoot '<含 uv-tools/uv-python 的目录>'`、`-PythonRoot '<版本化 CPython>'` 和相同的本地 DotnetExe/IsccExe；preview/stable 元数据保持独立，preview 不生成正式 latest.json。已验证旧 .NET 编译、真实认证引导和占位端口拒绝，未运行旧 WebView GUI/完整旧安装器，不能把它们列为全部通过。

预览更新源关闭。未来稳定频道保留 Releases/latest.json、版本比较与 SHA256 校验；仓库没有既有数字签名验证，不把 SHA256 描述成发布者签名。测试只使用本地假 feed。安装/升级删除旧文件前检查拥有清单、哈希和路径，卸载保留未知/修改过的文件与数据目录；该检查不宣称抵抗恶意并发文件替换。

验收入口：tests/native/acceptance.py（真实 BabelDOC + 本地 LLM 夹具）、tests/native/performance.py、tests/native/installer.ps1、desktop/PDFMathTranslate.Tests。DEBUG 的 --ui-test 在真实运行的 WPF 视图内执行流程并渲染 PNG；它不等同于操作系统输入、文件对话框或跨屏 DPI 验收。当前证据与未验证项见 docs/NATIVE_DESKTOP_REVIEW_HANDOFF.md。
