# PDFMathTranslate 2.9.3 Windows 验收

本版修复长 PDF 文件名导致的首页预览失败和左右列重叠。文件名在左列截断，悬停可查看全名，预览失败可以重试。页码在取得实际页面后显示。

## 最终构建与界面回归

- 源码提交为 `92ac4fb8b770a6a506c4279a07ed19fe143d0057`。最终构建 ID 为 `8d6cd9b1e331`。[构建报告](build-report.json) · [测试对象核对](comparison.json)
- 使用最终安装包内同一套 Python 和同一份 EasyUI 资源，在真实 Windows WPF 窗口中验证长文件名的选择、移除、重新导入和预览失败重试。分别检查 980 与 1380 两种窗口宽度对左右列的约束。[窗口测试](ui-result.json) · [修复后截图](screens/16-long-filename-980.png) · [预览失败与重试](screens/17-preview-retry.png)
- 三份 7、2、1 页测试 PDF 使用本机模型夹具完成翻译、排版、选择性导出与重复保存，核对第七页和输出文件。夹具用于验证流程和记录，真实付费模型的质量与计费未测试。[PDF 审计](pdf-audit.json) · [调用记录核对](model-call-audit.json)

## 正式 2.9.2 升级

- 从 GitHub 重新下载公开 2.9.2，核对发布资产和更新清单的 SHA-256 与字节数，再用原安装标识安装到隔离目录。[公开基线](public-baseline.json) · [正式 2.9.2 安装](baseline-install.json) · [2.9.2 首次检查更新](baseline-window-current.json)
- 发布前在隔离目录执行 2.9.2 到候选包的覆盖安装，不指定新安装位置，核对安装后的程序文件、用户测试文件和正常启动，最后验证中文卸载。[覆盖安装记录](upgrade.json) · [独立复审](independent-review.md)

## 公开发布和更新源

- [GitHub Release](https://github.com/zrws/PDFMathTranslate-next/releases/tag/v2.9.3) 的标签指向本次修复提交，更新清单列出正式安装包的 SHA-256 和大小。[匿名下载校验](public-update.json) · [更新服务从 2.9.2 下载验证](public-updater-client.json)
- 单独用实际安装的 2.9.2 在已开启自动检查更新的情况下演练。从启动自动发现、后台下载和校验，到使用「安装已校验的更新」触发安装、检查同目录的 2.9.3，以及再次启动和卸载。[应用内更新记录](updater-ui.json) · [最终安装检查](public-upgrade.json) · [正式版启动记录](public-upgrade-window.json)
