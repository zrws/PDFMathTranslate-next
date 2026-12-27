# Windows 宿主与 EasyUI 联调

测试通过两条匿名管道把 Chromium 的 `chrome.webview` 消息交给 Windows 测试程序。它读取编译进宿主的 HTML、JavaScript、样式和图标，调用 Rust 窗口的消息分发、状态增量、预览回复和真实后端。发行 EXE 没有测试管道。测试使用合成的一页英文 PDF 和回环服务，提供一个测试模型和固定回答，不需要个人凭据。

## 在 Windows 上运行

1. 按[打包说明](../../build/rust-distribution.md)构建 EasyUI 和 Windows x64 便携预览版，带上本地字体、版面及 OCR 资源。使用新目录和同一份前端构建产物。准备程序需要的运行库。
2. 准备 Node.js 22 或更新版本、Playwright Core 和 Chromium。下面示例使用 PowerShell 7。替换本机浏览器路径和带资源的 `app` 路径。把 `PDFTOTEXT` 设为 Poppler 的 `pdftotext.exe`，可额外核对两份译文和双语页原文。省略该环境变量时仍会核对 CSV 和 PDF 副本。
3. 在仓库根目录运行。使用全新输出路径，以免覆盖既有记录。

~~~powershell
npm install --prefix .local/easyui-tools --no-save --ignore-scripts playwright-core@1.62.1
$env:NODE_PATH = (Resolve-Path .local/easyui-tools/node_modules).Path
$env:CHROMIUM_PATH = 'C:\Program Files\Google\Chrome\Application\chrome.exe'
$env:PDFTOTEXT = 'C:\Tools\poppler\bin\pdftotext.exe'
$built = cargo test --release --locked --no-run --message-format=json --manifest-path desktop/RustHost/Cargo.toml -p pdfmathtranslate-host --bin PDFMathTranslate
if ($LASTEXITCODE -ne 0) { throw 'Windows 宿主测试程序构建失败' }
$exe = ($built | ConvertFrom-Json | Where-Object { $_.profile.test -and $_.executable }).executable
node tests/native/rust-easyui.cjs "$exe" dist/windows-preview/app .local/easyui-run
~~~

在 Linux 上交叉验证时，把 Windows 宿主测试 EXE、Windows 便携版和全新目录依次传入，再追加 Wine 程序的路径。宿主和服务在 Wine 内运行，浏览器与回环服务在 Linux 上运行。测试目录必须能够通过 Wine 的 `Z:` 盘访问。两种方式都使用单独的 `home` 和 `Downloads` 目录。准备足够空间容纳一份模型缓存。

## 核验范围

- 从“新建”开始，探测模型、测试连接、保存并切换默认渠道。检查密钥没有出现在宿主返回给界面的状态或回复中。
- 改动模型 ID 后，原测试结果失效。勾选清除密钥后，密码框会清空并禁用。取消清除不恢复输入过的临时密钥。
- 在渠道页内新建、选其他渠道或离开该页时，未保存的内容需要确认。取消导航后，模型输入与导航栏高亮仍停留在当前渠道。还原设置后核对请求速率。
- 在 640 × 480 窗口切换深色和浅色，检查术语表、设置中的开源说明和渠道草稿确认。
- 导入 `讲义.pdf`，打开原文预览，通过工作台提交。自动提取 `spectral imaging` 并使用译法“光谱成像”。在队列中检查进度、正文和术语各一次调用、两项各 28 Token。
- 切换到译文预览，检查页面已解码。展开两条调用记录，核对输入输出用量。对比工作目录与自动保存目录里的两个 PDF 和一份术语表。
- 输出目录有 `result.json` 和各步骤截图。任务峰值取自工作进程，浏览器、宿主和系统 WebView2 的内存另计。

浏览器替代了 WebView2 的 JavaScript 桥和文件对象传递。实际窗口创建、文件选择器、系统缩放与 WebView2 运行库需另用 [rust-window.ps1](rust-window.ps1) 在 Windows 上检查。

## Windows 发行包实机自动化

在独立的 Windows 测试账户或一次性 Windows 运行器上，用上述 Node.js 依赖运行以下命令。将第一个路径换为解压后的便携目录或安装目录，第二个路径必须尚不存在。

~~~powershell
node tests/native/rust-webview.cjs C:\Test\PDFMathTranslate C:\Test\ui-evidence
~~~

测试启动发行包里的 EXE，经回环调试端口控制该进程的 WebView2 窗口。使用独立配置目录、合成文档和本地模拟渠道。安装版会在测试账户的下载目录写入译文。测试覆盖窗口最大化与还原、渠道密钥与草稿保护、无输出时的恢复、保存与预览、历史任务与待译文档切换、错误输入修正、深浅色切换和关闭窗口。请勿在已有生产配置的账户上运行。
