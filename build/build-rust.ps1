#requires -Version 7.4
# Native Windows x64 build. Run in a dedicated pwsh process.
param(
    [string]$CacheRoot,
    [string]$RuntimeRoot,
    [string]$Assets,
    [string]$Ocr,
    [string]$Iscc,
    [switch]$AppLocalCrt,
    [switch]$IncludeSource,
    [switch]$Stable,
    [switch]$Offline,
    [switch]$ReuseWebModules
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$repo = (Resolve-Path -LiteralPath "$PSScriptRoot/..").Path
if (!$CacheRoot) { $CacheRoot = Join-Path $repo '.local/rust-build' }
if ($Iscc) { $Iscc = (Resolve-Path -LiteralPath $Iscc).Path }
if ($Assets) { $Assets = (Resolve-Path -LiteralPath $Assets).Path }
if ($Ocr) { $Ocr = (Resolve-Path -LiteralPath $Ocr).Path }
if ($Ocr -and !$Assets) { throw '请用 -Assets 指定字体和排版模型目录。' }
if ($RuntimeRoot) { $RuntimeRoot = (Resolve-Path -LiteralPath $RuntimeRoot).Path }
$CacheRoot = [IO.Path]::GetFullPath($CacheRoot, $PWD.ProviderPath)
# Keep rustc, cargo fmt, Clippy, tests, distribution metadata and release
# artifacts on the same GNU host even when the user's default is MSVC.
$target = 'x86_64-pc-windows-gnu'
$env:RUSTUP_TOOLCHAIN = "stable-$target"
$env:CARGO_BUILD_TARGET = $target
$env:CARGO_TARGET_DIR = Join-Path $CacheRoot 'target'
$env:TEMP = Join-Path $CacheRoot 'temp'
$env:TMP = $env:TEMP
$env:npm_config_cache = Join-Path $CacheRoot 'npm'
$env:PYTHONDONTWRITEBYTECODE = '1'
$env:PYTHONUTF8 = '1'
Remove-Item Env:RUSTFLAGS,Env:CARGO_ENCODED_RUSTFLAGS -ErrorAction SilentlyContinue
[IO.Directory]::CreateDirectory($env:TEMP) | Out-Null
[IO.Directory]::CreateDirectory($env:npm_config_cache) | Out-Null
if ($Offline) {
    $env:CARGO_NET_OFFLINE = 'true'
    $env:npm_config_offline = 'true'
}
Set-Location -LiteralPath $repo
if (!((rustc -vV) -contains "host: $target")) {
    throw '需要 Rust GNU x64 主机工具链。请用 rustup toolchain install stable-x86_64-pc-windows-gnu --profile default 安装。'
}
$stageOptions = @()
if ($IncludeSource) { $stageOptions += '--include-source' }
if ($Stable) {
    if (git status --porcelain) { throw '正式版需要干净且已提交的源码。' }
    $prefix = 'rust-stable-'
    $stageOptions += '--stable'
    if ($Iscc) { $stageOptions += '--installed' }
} else {
    $prefix = 'rust-preview-'
}
if (!$Iscc) { $stageOptions += '--archive' }
if ($Assets) { $stageOptions += @('--assets',$Assets) }
if ($Ocr) { $stageOptions += @('--ocr',$Ocr) }
$runtimeOptions = @()
if ($AppLocalCrt) {
    $runtimeOptions += '--app-local-crt'
    $stageOptions += '--app-local-crt'
}
if ($Offline) { $runtimeOptions += '--offline' }
if (!$RuntimeRoot) {
    $RuntimeRoot = Join-Path $CacheRoot 'runtime'
    python -B build/rust-runtime.py --target windows-x64 --out $RuntimeRoot @runtimeOptions
}
Push-Location desktop/EasyUi.Web
try {
    if (!$ReuseWebModules -or !(Test-Path node_modules)) { npm.cmd ci --no-audit --no-fund }
    npm.cmd run build
} finally { Pop-Location }
Push-Location desktop/RustHost
try {
    # rustfmt has no --target switch. It runs via RUSTUP_TOOLCHAIN above.
    cargo fmt --check
    cargo clippy --workspace --target $target --locked --all-targets -- -D warnings
    cargo test --workspace --target $target --locked
    cargo build --workspace --target $target --release --locked
} finally { Pop-Location }
$id = $prefix + [guid]::NewGuid().ToString('N').Substring(0,10)
$out = Join-Path $repo "dist/$id"
$release = Join-Path $env:CARGO_TARGET_DIR "$target/release"
python -B build/stage-rust.py --target windows-x64 --release-dir $release --runtime $RuntimeRoot --out $out @stageOptions
if ($Iscc) {
    python -B build/rust-inno.py --stage $out --iscc $Iscc
}
Write-Output $out
