# Rust 版构建与打包

这些命令从仓库根目录执行。Windows x64 包含内嵌工作台的 PDFMathTranslate.exe、同目录的 pdf2zh.exe 和原生动态库。Linux x64 包含 pdf2zh 和 Linux 版 ONNX Runtime。运行程序无需 Python、.NET、Node.js 或额外的 Brayer 仓库。Linux 需要兼容构建机的 glibc、libstdc++、OpenSSL 和系统证书。

## Windows x64

Windows 安装程序和桌面窗口要求 [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) 123.0.2420.47 或更新版本。已解压的便携包可用 `.\pdf2zh.exe --gui --server-port 0 --ui-lang zh` 启动本机浏览器界面，该方式无需 WebView2。两种界面的本地排版和 OCR 都依赖 Microsoft Visual C++ x64 运行库。

使用独立的 PowerShell 7.4 或更新版本进程。准备 Git、Node/npm、rustup、LLVM-MinGW 的 windres、dlltool 和 C 编译器，确保这些工具位于 PATH 中。构建脚本使用 Python 3.11 或更新版本的标准库处理哈希、离线资源和软件许可。安装器向导使用 Inno Setup 6.7.0 引入的 `hidebevels` 样式，制作安装包请用 6.7.0 或更新版本。

需要完整的 Windows GNU x64 主机工具链。如果系统默认使用 MSVC，也请运行下方的安装命令。构建脚本在当前进程中选择该 GNU 工具链运行格式检查、Clippy、测试与发布构建。rust-docs 提供随包分发的 Rust 标准库许可证。发布文件位于 CacheRoot 下的 target/x86_64-pc-windows-gnu/release。

~~~powershell
rustup toolchain install stable-x86_64-pc-windows-gnu --profile default --component "clippy,rustfmt,rust-docs"
rustc +stable-x86_64-pc-windows-gnu -vV

# 编译并创建便携目录、ZIP 和构建报告
./build/build-rust.ps1 -CacheRoot D:\rust

# 编译并创建独立预览版安装程序
./build/build-rust.ps1 -CacheRoot D:\rust -Iscc D:\inno\ISCC.exe
~~~

- 默认使用系统的 Microsoft Visual C++ x64 运行库，微软提供[官方下载](https://aka.ms/vs/17/release/vc_redist.x64.exe)。需要随程序部署且具备相应使用或再分发授权时，加上 `-AppLocalCrt`，按锁文件提取 VC143 的四个 x64 可再发行 DLL。请按 [Microsoft 对应版本的许可](https://learn.microsoft.com/visualstudio/releases/2022/redistribution)使用。这些文件不受本项目 AGPL 许可覆盖。
- `-Assets D:\models\babeldoc` 一并打包字体与排版模型。若 OCR 模型已在 `babeldoc\models` 中，脚本会同时打包完整的三个模型。也可用 `-Ocr D:\models\ocr` 另指定识别模型目录。
- 已经运行下方的 rust-runtime.py 时可传 -RuntimeRoot。-Offline 使用已有 Cargo、npm 和运行库缓存，-ReuseWebModules 复用本地安装的前端依赖。
- 默认每次在 dist/rust-preview-* 下生成独立的 app 目录和 build-report.json。使用 -Stable 需要干净的 Git 工作区。正式安装版使用 `%LOCALAPPDATA%\PDFMathTranslate`，预览版与便携版在可写的程序目录下创建 `home`。直接调用 stage-rust.py 时，`--installed` 仅可与 `--stable` 一起使用。
- 首次安装 Rust 预览版时，安装向导默认选择当前用户可写的 `%LOCALAPPDATA%\Programs\PDFMathTranslate-Rust`，无需管理员权限。升级沿用已登记的预览版安装位置。选择其他目录时，请确认当前用户可以直接写入，避免只读介质和同步目录。卸载会保留 `home` 下的个人数据。
- 安装器使用仓库的 build/installer.iss 和简体中文语言包。旧 WPF 构建继续使用原有脚本及条件分支。

兼容入口 `./build-portable-exe.ps1` 和 `./build/build-release.ps1` 也默认构建 Rust。前者输出便携目录和 ZIP。后者默认制作预览版安装器，按 `-IsccExe`、PATH、标准系统和用户安装目录寻找 Inno Setup 7 或 6。加 `-SkipInstaller` 可只制作 ZIP，`-Channel stable` 对应正式版。旧运行时路径、`-IncludeLegacyGui` 等参数只用于显式选择的历史构建。请使用新的输出目录，Rust 构建不会执行 `-CleanDist`。

预览版使用单独的安装标识和快捷方式。预览版的 `portable.marker` 用于确定数据目录，`rust-preview.marker` 用于避免跨渠道覆盖，请保留这两个文件。若手动设置了 `PDF2ZH_HOME`，桌面和命令行都会优先使用这个绝对路径。要隔离测试数据，请取消该环境变量或另设专用目录。桌面程序使用单实例锁，切换版本前请退出正在运行的程序。

未设置 `PDF2ZH_HOME` 时，若便携目录只读或不可写，Windows 会使用 `%LOCALAPPDATA%\PDFMathTranslate-Rust`（预览版）或 `%LOCALAPPDATA%\PDFMathTranslate`（正式版）。Linux 使用 `$XDG_DATA_HOME` 或 `~/.local/share` 下同名目录。显式选择的数据目录、磁盘已满或其他 I/O 错误不会触发自动切换。

### 验证预览版升级和卸载

建议在全新 Windows x64 测试账户或虚拟机中执行，避免修改正在使用的预览版安装记录。先安装 WebView2 和必要的 VC++ 运行库。将下列 `$setup` 改为本次生成的安装器路径。

~~~powershell
$ErrorActionPreference = 'Stop'
$setup = (Resolve-Path '.\dist\windows-preview\PDFMathTranslate-Setup-2.11.0-rust-preview.exe').Path
$dest = Join-Path $env:TEMP ("PDFMathTranslate Test " + [guid]::NewGuid())
$flags = '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART'
$installFlags = "$flags /NOICONS /MERGETASKS=!startmenu,!desktopicon /SP-"
function Invoke-PreviewTest([string]$exe, [string]$options) {
    $p = Start-Process -FilePath $exe -ArgumentList $options -PassThru -Wait
    if ($p.ExitCode -ne 0) { throw "Exit $($p.ExitCode) $exe" }
}
Invoke-PreviewTest $setup "$installFlags /DIR=`"$dest`""
foreach ($file in 'portable.marker','rust-preview.marker','pdf2zh.exe','PDFMathTranslate.exe') {
    if (!(Test-Path -LiteralPath "$dest\$file" -PathType Leaf)) { throw "Missing $file" }
}
New-Item -ItemType Directory -Force "$dest\home" | Out-Null
$check = Join-Path $dest 'home\keep.txt'
Set-Content -LiteralPath $check -Value 'keep'
Invoke-PreviewTest $setup $installFlags
if ((Get-Content -LiteralPath $check) -ne 'keep') { throw 'Upgrade changed home' }
Invoke-PreviewTest "$dest\unins000.exe" $flags
if ((Get-Content -LiteralPath $check) -ne 'keep') { throw 'Uninstall changed home' }
if (Test-Path -LiteralPath "$dest\pdf2zh.exe") { throw 'Service binary still present' }
~~~

安装器重装时沿用上次登记的目录。升级只会清理旧清单内已停用且校验值未变的程序文件，仍随包分发的程序文件会被新版替换。卸载按清单核验文件，保留用户数据、额外文件和内容被修改的程序文件。静默安装不会启动桌面，请另在真实的 WebView2 环境下检查窗口与翻译功能。

## Linux x64

安装带 rust-docs 的 stable Rust、C 工具链、pkg-config、OpenSSL 开发文件和 Python 3.11 或更新版本。

~~~bash
(cd desktop/RustHost && cargo build --locked --release -p pdfmath-service)
python3 -B build/rust-runtime.py --target linux-x64 --out .local/deps
python3 -B build/stage-rust.py --target linux-x64 \
  --release-dir desktop/RustHost/target/release --runtime .local/deps \
  --out dist/linux-preview --archive
dist/linux-preview/app/pdf2zh --version
~~~

Linux 发行物为 tar.gz，保留程序的可执行权限。Rust 依赖要先通过 Cargo 下载。ONNX Runtime 上游 Linux 库使用 manylinux_2_28，最终程序支持的最低发行版还取决于构建机和链接的系统库。

## 从已交叉编译的 Windows 发布目录打包

在构建 Windows 宿主前运行 `(cd desktop/EasyUi.Web && npm ci && npm run build)`。保留对应的 dist 目录，打包时会逐个核对二进制中嵌入的页面和资源。下例假定 Windows 发布目录内已有两个来自同一版本的 x64 可执行文件。

~~~bash
python3 -B build/rust-runtime.py --target windows-x64 --out .local/deps
python3 -B build/stage-rust.py --target windows-x64 \
  --release-dir desktop/RustHost/target/x86_64-pc-windows-gnu/release \
  --runtime .local/deps --out dist/windows-preview --archive
~~~

如获授权并选择应用本地部署 VC143 文件，应在这两步都加上 --app-local-crt。Windows 版从 NuGet 验证 WebView2 SDK，再对照 Cargo 锁定的 webview2-com-sys 逐字节验证加载器。ONNX Runtime 取自 Microsoft 官方 PyPI 的 1.32.0 CPU 包，仅提取校验过的原生库和许可证。下载和提取使用 build/rust-runtime.lock.json 的固定 SHA-256。rust-runtime.py 支持 --target all、--cache 和 --offline，已备好依赖后 stage-rust.py 全程离线。

如需从交叉编译的 Windows 目录制作安装程序，可在 Linux 的 Wine 环境下调用已安装的 Inno Setup 编译器。运行前确认便携目录从未启动过，所有文件仍与构建报告一致。

~~~bash
WINEPREFIX="$HOME/.wine" python3 -B build/rust-inno.py \
  --stage dist/windows-preview \
  --iscc "$HOME/.wine/drive_c/Program Files (x86)/Inno Setup 6/ISCC.exe"
~~~

请根据实际安装路径指定 ISCC.exe。使用 --wine 可选择 Wine 程序。安装器和更新后的校验报告保存在同一个输出目录。

### 正式版更新清单

只有干净、已提交的源码可以构建正式版。使用 `build/build-rust.ps1 -Stable -Iscc D:\inno\ISCC.exe`，或为 Windows 的 `stage-rust.py` 添加 `--stable --installed` 后调用 `rust-inno.py`。编译成功后，脚本在该次发布目录写入安装器、`build-report.json` 和 `latest.json`。预览版、单独的 ZIP 和 Linux 包不生成更新清单。构建脚本只生成本地文件，不会打标签、创建 GitHub Release 或上传。

兼容旧版和 Rust 桌面的清单含版本、安装器 URL、SHA-256、字节数和简短说明。URL 对应本仓库的 `v<版本>` 标签及 `PDFMathTranslate-Setup-<版本>.exe` 文件名。若决定发布，请先核对文件名、字节数及两个文件在 `build-report.json` 中的哈希，再把安装器、清单和对应源码放在同一次正式发布中。发布完成后，桌面更新器从 GitHub 最新正式发布的资产列表中查找 `latest.json`。不要将清单放入 `app` 目录或预览版发布中。

`source/.github/workflows/` 属于保留的上游 Python 源码，GitHub Actions 不会将这个子目录作为本仓库的工作流入口。

## 离线资源、验证和发布

准备资源的机器需要网络或已经验证的本地缓存。在软件目录执行下列命令，Windows 请将 `./pdf2zh` 换成 `.\pdf2zh.exe`。第一条命令准备 34 个字体和 DocLayout-YOLO，需要扫描识别时执行第二条命令。第三条会将基础资源和已备齐的 OCR 模型写入 ZIP。最后一条可在离线机器上执行。

~~~bash
./pdf2zh --warmup
./pdf2zh --warmup --ocr
./pdf2zh --generate-offline-assets ./offline
./pdf2zh --restore-offline-assets ./offline/offline_assets_rust_v1.zip
~~~

导入器也能读取含相同版本字体和排版模型的旧 BabelDOC ZIP。它只读取锁定路径，逐项校验大小及 SHA3-256 或 SHA-256，不解压其他缓存。Rust 输出的 ZIP 不含旧 Python 运行时专用文件，旧 BabelDOC 不一定能导入。离线资源用于本地版面分析、字体和识别，使用远程翻译渠道仍需连接相应服务。

分发时可在 `stage-rust.py` 增加 `--assets`，指向含 `fonts` 和 `models` 的资源根目录，例如 `<数据目录>/.cache/babeldoc`。可另用 `--ocr` 指向三个 OCR 文件所在目录。基础资源包包含 35 项。显式指定 OCR 或检测到任一 OCR 文件时，构建脚本会要求全套 38 项通过校验，并只将这些文件写入 `app/resources/babeldoc`。也可在首次启动前对刚生成的便携包执行以下命令。

~~~bash
python3 -B build/seed-rust-assets.py --app dist/linux-preview/app \
  --assets /path/to/babeldoc --ocr /path/to/ocr
python3 -B tests/native/rust-distribution.py
pwsh -NoProfile -File tests/native/rust-distribution.ps1
~~~

以上测试使用小型模拟文件检查打包和 PowerShell 入口。若已有验证过的缓存，可通过以下命令实际导出和还原 ZIP。省略 `--ocr` 仅验证 35 项，提供它会再验证 38 项版本。脚本逐项复核文件哈希，临时磁盘需至少容纳压缩包和一份解压资源。

~~~bash
python3 -B tests/native/rust-cli-assets.py --bin dist/linux-preview/app/pdf2zh \
  --assets /path/to/babeldoc --ocr /path/to/ocr
~~~

构建报告位于 app 目录外，记录源码提交、工作区状态、依赖锁、组件哈希、资源数量及归档校验值。owned-files.tsv 只登记程序文件，供安装器在升级或卸载时校验。请始终使用新的输出目录，避免将已经使用过的工作区或 home 数据带入分发包。

对外发布前请核对随附的 THIRD_PARTY_NOTICES.md 和 licenses，保留源码修改与构建指令，并在同一下载位置提供与二进制文件对应的完整源码。工作区有未提交修改时，仓库的提交标识不能单独代表本次发布的源码。模型和字体仍须遵守各自的许可条款。

### 将对应源码随预览包交付

在干净的 Git 提交上构建本机程序和所需界面。使用 Windows PowerShell 入口时，在 `build-rust.ps1`、`build-release.ps1` 或 `build-portable-exe.ps1` 后加 `-IncludeSource`。直接调用 Python 打包脚本时，为上方 Windows 或 Linux 的 `stage-rust.py` 命令添加 `--include-source`。例如在完成前述 Linux 编译和运行库准备后执行

~~~bash
python3 -B build/stage-rust.py --target linux-x64 \
  --release-dir desktop/RustHost/target/release --runtime .local/deps \
  --out dist/linux-source-preview --include-source --archive
python3 -B tests/native/rust-distribution.py -k source
~~~

脚本用 `git archive` 从当前提交生成 `app/licenses/source.zip`。便携归档和用该目录制作的安装器都包含此文件。打包前后检查工作树和提交，若缺少 Git 元数据、必需文件、存在本地修改或提交发生变化则停下。请让输出目录位于仓库外或被忽略的 `dist` 目录下。已编译产物由 `--release-dir` 提供，应确保它们确实来自本次提交。

源码包包含原生程序、Brayer、两个界面、构建脚本、直接使用的资源、许可证和依赖锁文件。仅归档规定范围内的源文件和明确列出的构建输入。不会复制历史验收日志、缓存、用户配置、已编译程序或离线模型。复核时可查看 ZIP 注释中的提交标识，对照 `version.json` 的 `commit` 和 `local_source`，以及 `build-report.json` 中 `source_archive` 的字节数、文件数和 SHA-256。下载者可解压后在源码根目录按上文编译。解压目录没有 Git 历史，重新打包自用预览版时省略 `--include-source` 与 `--stable`。Cargo 和 npm 仍需要按锁文件获取依赖或读取预先准备的缓存。

归档还提供[可选 Python 客户端](../bindings/python/README.md)、旧命令转发入口和构建该 wheel 所需的共享配置类型。它们只在源码 ZIP 中，运行原生程序无需解压或安装。下载源码后若要继续使用旧的 Python 集成，请在全新的虚拟环境构建该客户端。解压目录不包含旧排版服务或历史测量记录，文档中指向 `docs/verification` 的报告和涉及历史基线的对照测试请在对应提交的完整仓库中查看。

未添加 `--include-source` 时，发布者需另行提供与程序对应的源码。提供网络服务时还应让远程用户能直接获取当前运行版本的对应源码。若默认分支未合入本次修改，仓库主页可能指向不同版本。

## 命令行兼容与配置验证

在打包好的程序目录中执行 `./pdf2zh --help` 可查看本次构建实际支持的翻译引擎及参数。下面以 Linux 为例，Windows PowerShell 使用 `.\pdf2zh.exe`。请先确认版本输出有 `(Rust)`。直接输入 `pdf2zh` 可能启动系统 PATH 中的旧 Python 程序。

~~~bash
./pdf2zh --version
./pdf2zh --config-file ~/paper.toml --pages 1,3-5 --lang-out zh --no-dual paper.pdf
./pdf2zh --gui --server-port 0 --disable-config-auto-save
~~~

如要保留旧版的 `pdf2zh2` 和 `pdf2zh_next` 命令，可在终端为 `pdf2zh` 设置别名，或单独安装兼容 wheel。安装包和便携包只包含原生入口。有关旧版默认值、渠道和提词配置、凭据迁移、回退与资源限制，请参阅[从 Python 配置迁移到 Rust](../desktop/RustHost/service/settings.md)。

可以对刚生成的 Linux 目录运行参数回归与大词表测试。下列测试只需要 Python 3.11 及以上版本的标准库，不使用真实账户，不发起外部翻译请求。

~~~bash
python3 -B tests/native/rust-cli.py --bin dist/linux-preview/app/pdf2zh
python3 -B tests/native/rust-cli-glossary.py --bin dist/linux-preview/app/pdf2zh --search --stream
~~~

在安装了原版依赖的环境中，可加 `--compare-python` 对照 Python 配置或全量词表读取。词表测试覆盖 70 万行、19.6 MB 的 CSV，分别记录分页、搜索和完整数组的进程内存。翻译过程请另用 `tests/native/rust-service-bench.py` 测量。
