# PDFMathTranslate 2.9.2 Windows 验收

## 渠道切换与界面

保留 EasyUI 的玻璃导航和内置卡片，整理 Windows 外框，将原生界面入口移到设置。首页把渠道名称和模型 ID 放在可收缩的列里，长文本可悬停查看，操作按钮始终保留空间。

- [渠道切换和主要页面检查](ui-result.json) 使用两个不同模型渠道在首页执行 A → B → A。长渠道名称和模型 ID 的专项检查覆盖首页回显和按钮边界。主要页面共七个，在 980 像素浅色和 1380 像素深色两种窗口组合下检查溢出和导航。
- [调用记录](model-call-audit.json) 和 [PDF 检查](pdf-audit.json) 使用本机模型服务，核对渠道请求、审计记录和排版输出。该场景的输入包含 7、2、1 页 PDF。
- [首页长渠道截图](screens/14-workbench-after-long-channel.png) · [浅色设置](screens/after-settings-light.png) · [深色设置](screens/after-settings-dark.png)

## 按钮验收

保存目录通过实际的后台偏好、目标文件和目录清单来判定。勾选双语对照在源文件旁保存，只生成双语 PDF。切换默认目录并选中仅译文，只生成译文 PDF。手动指定其他目录并重复保存，检查两个独立文件和“第2版”后缀。[按钮清单](buttons.md) · [原生目录选择验证](native-directory-buttons.json)

## Windows 安装与更新

安装向导的欢迎和完成页采用现有 EasyUI SpotlightCard 生成的浅色、深色画面。Inno Setup 使用原生 Windows 11 风格并跟随系统主题，安装位置、快捷方式、中文卸载和静默升级沿用原生控件与原有流程。[插图构建源](../../../../desktop/EasyUi.Web/installer-artwork/image.tsx) · [Inno Setup 向导主题](https://jrsoftware.org/inno-setup/documentation/topic_setup_wizardstyle.htm)

- [构建与回归核对](comparison.json) 记录产品提交、安装器校验值和实际测试使用的 Web 资源。另有 [49 项 Python 回归](python.txt) 和 [33 项 .NET 检查](dotnet.json)。
- [覆盖升级与中文卸载](upgrade.json) 从校验后的公开 2.9.1 覆盖至 2.9.2，在隔离目录验证启动、卸载注册项和用户文件保留。覆盖后未发现旧的未归属程序文件。原生目录选择的首次自动输入未正确定位目录，随后在真实对话框中选择测试目录并读回。[正式窗口验证](upgraded-release.json)
- [独立复审记录](independent-review.md)

2.9.2 安装包为 183.87 MiB，上一版为 183.13 MiB，按未舍入尺寸计算增加约 0.73 MiB。本轮保留同一套 Python 和 BabelDOC 运行依赖。[构建报告](build-report.json)

[正式 Release](https://github.com/zrws/PDFMathTranslate-next/releases/tag/v2.9.2) · [公开更新清单和安装包核验](public-update.json) · [2.9.1 更新客户端实测](public-updater-client.json)

## 应用图标

图标用 Codex 内置生图生成，以透明 PNG 为源转换为网页 PNG 和 Windows 多尺寸 ICO。同一图标用于 EasyUI 导航和页面图标、WPF 窗口和原生回退界面、应用可执行文件及安装器。[网页 PNG](../../../../desktop/EasyUi.Web/src/assets/app-mark.png) · [Windows ICO](../../../../launcher/Assets/app.ico)

<details>
<summary>生图提示词</summary>

Use case: logo-brand. Create one original centered Windows application icon for PDFMathTranslate, a polished academic PDF translator, on a genuinely transparent square background. A single rounded-square app tile, deep clean cobalt-to-azure blue with a subtle luminous glass rim, nearly front-on. Inside it, a bold white stylized document sheet with a folded corner and one simple strong blue sigma (Σ) cutout as an unmistakable mathematical mark. Use broad solid shapes, one restrained highlight, excellent white-to-blue contrast. The page and sigma should feel like one distinctive monogram. Icon fills about 90 percent of canvas, equal transparent margins, without a drop shadow beyond the tile. It must read at 16, 24, and 32 pixels. No tiny lines, no additional type, no watermark, no mockup, no reference to an existing product logo.

</details>

实际安装和流程在一台 Windows 电脑验证。模型接入使用本机夹具，实际付费模型和不同屏幕缩放比例未覆盖。

[中文安装欢迎页实拍](screens/setup-welcome.jpg) · [应用图标尺寸实拍](screens/logo-sizes.png)
