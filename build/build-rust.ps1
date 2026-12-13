#requires -Version 7.4
# Run in a dedicated pwsh process. No state or environment variables are persisted.
param(
    [Parameter(Mandatory)][string]$RuntimePayload,
    [Parameter(Mandatory)][string]$CacheRoot,
    [string]$Iscc,
    [string]$PreviewEngineWheel,
    [string]$PreviewPyMuPDFWheel,
    [switch]$Stable,
    [switch]$ReuseWebModules
)
$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$true
$repo=(Resolve-Path -LiteralPath "$PSScriptRoot/..").Path
$payload=(Resolve-Path -LiteralPath $RuntimePayload).Path
if ([bool]$PreviewEngineWheel -ne [bool]$PreviewPyMuPDFWheel) {
    throw 'Supply both -PreviewEngineWheel and -PreviewPyMuPDFWheel.'
}
if ($PreviewEngineWheel) {
    if ($Stable -or $Iscc) { throw 'Preview engines are for local builds only.' }
    $PreviewEngineWheel=(Resolve-Path -LiteralPath $PreviewEngineWheel).Path
    $PreviewPyMuPDFWheel=(Resolve-Path -LiteralPath $PreviewPyMuPDFWheel).Path
}
if ($Iscc) { $Iscc=(Resolve-Path -LiteralPath $Iscc).Path }
if (![IO.Path]::IsPathFullyQualified($CacheRoot) -or $CacheRoot -match '^C:' -or $repo -match '^C:') {
    throw '请将源码和构建缓存放在非 C 盘，缓存路径使用绝对路径。'
}
$env:CARGO_TARGET_DIR=Join-Path $CacheRoot 'target'
if (!$env:CARGO_HOME -or $env:CARGO_HOME -match '^C:') { $env:CARGO_HOME=Join-Path $CacheRoot 'cargo' }
if (!$env:RUSTUP_HOME -or $env:RUSTUP_HOME -match '^C:') { $env:RUSTUP_HOME=Join-Path $CacheRoot 'rustup' }
$env:TEMP=Join-Path $CacheRoot 'temp'
$env:TMP=$env:TEMP
$env:npm_config_cache=Join-Path $CacheRoot 'npm'
$env:Path="$env:CARGO_HOME\bin;$env:Path"
$env:PYTHONDONTWRITEBYTECODE='1'
$env:PYTHONUTF8='1'
Remove-Item Env:RUSTFLAGS,Env:CARGO_ENCODED_RUSTFLAGS -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $env:TEMP,$env:npm_config_cache | Out-Null
Set-Location -LiteralPath $repo
$source=git rev-parse HEAD
$prefix='rust-preview-'
$stageOptions=@()
if ($PreviewEngineWheel) { $stageOptions+=@('--preview-engines',$PreviewEngineWheel,'--preview-pymupdf',$PreviewPyMuPDFWheel) }
if ($Stable) {
    if (!$Iscc -or (git status --porcelain -uno)) { throw '正式版需要指定 ISCC 和已提交的源码。' }
    $prefix='rust-stable-'
    $stageOptions+='--stable'
}
$id=$prefix+[guid]::NewGuid().ToString('N').Substring(0,10)
$out=Join-Path $repo "dist/$id"
New-Item -ItemType Directory -Path $out | Out-Null
Write-Output $out
Push-Location desktop/EasyUi.Web
try {
    if (!$ReuseWebModules -or !(Test-Path node_modules)) { npm.cmd ci --no-audit --no-fund }
    npm.cmd run build
} finally { Pop-Location }
Push-Location desktop/RustHost
try {
    if (!((rustc -vV) -contains 'host: x86_64-pc-windows-gnu')) { throw '需要 Rust Windows GNU x64 工具链。' }
    cargo fmt --check
    cargo clippy --locked --all-targets -- -D warnings
    cargo test --locked
    cargo build --release --locked
} finally { Pop-Location }
python -B build/stage-rust.py --payload $payload --binary "$env:CARGO_TARGET_DIR/release/PDFMathTranslate.exe" --out $out @stageOptions
$report=Get-Content -LiteralPath "$out/build-report.json" -Raw | ConvertFrom-Json -AsHashtable
if ($Iscc) {
    $version=$report.version
    if ($Stable) {
        if ($report.source_commit -ne $source -or $report.channel -ne 'stable' -or $report.source_dirty) { throw '正式版标识或源码不一致。' }
        $flags=@('/DRustStable=1')
    } else {
        $version+='-rust-preview'
        $flags=@('/DRustPreview=1','/DAppGuid=PDFMathTranslateNext-Rust-Preview','/DAppGroup=PDFMathTranslate Rust Preview')
    }
    & $Iscc /Q @flags "/DAppVersion=$version" "/DPayloadRoot=$out\app" "/DInstallerOutputDir=$out" build/installer.iss
    if ($Stable -and ((git rev-parse HEAD) -ne $source -or (git status --porcelain -uno))) { throw '构建过程中源码已变化。' }
    $installer=Get-Item -LiteralPath "$out/PDFMathTranslate-Setup-$version.exe"
    $report.installer_sha256=(Get-FileHash -LiteralPath $installer.FullName).Hash
    $report.installer_bytes=$installer.Length
}
$report | ConvertTo-Json | Set-Content -LiteralPath "$out/build-report.json" -Encoding utf8
Write-Output $report
