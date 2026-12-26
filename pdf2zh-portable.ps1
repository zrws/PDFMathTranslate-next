# Entry point for the Rust portable app and for an existing source build.
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$windowsHost = [IO.Path]::DirectorySeparatorChar -eq '\'
if ($env:_PDF2ZH_CLI_FORWARDING) {
    throw '请将 PDF2ZH_NATIVE_EXE 指向原生 pdf2zh 程序，避免重复调用启动脚本。'
}
$exe = if ($env:PDF2ZH_NATIVE_EXE) {
    # Windows PowerShell 5.1 does not expose Path.IsPathFullyQualified().
    # A drive-relative path (C:foo) or a single leading slash is unsafe.
    $absolute = if ($windowsHost) {
        $env:PDF2ZH_NATIVE_EXE -match '^(?:[A-Z]:[\\/]|[\\/]{2}[^\\/]+[\\/][^\\/]+[\\/])'
    } else {
        [IO.Path]::IsPathRooted($env:PDF2ZH_NATIVE_EXE)
    }
    if (!$absolute) { throw 'PDF2ZH_NATIVE_EXE 需要原生程序的绝对路径。' }
    $env:PDF2ZH_NATIVE_EXE
} else {
    $name = if ($windowsHost) { 'pdf2zh.exe' } else { 'pdf2zh' }
    @(
        (Join-Path $PSScriptRoot $name)
        (Join-Path $PSScriptRoot "desktop/RustHost/target/release/$name")
        (Join-Path $PSScriptRoot "desktop/RustHost/target/debug/$name")
    ) | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
}
if (!$exe -or !(Test-Path -LiteralPath $exe -PathType Leaf)) {
    throw '请先构建 Rust 版或将 PDF2ZH_NATIVE_EXE 指向已安装的 pdf2zh。参见 build/rust-distribution.md。'
}
$program = Get-Item -LiteralPath $exe -Force
if ($program.FullName -eq $PSCommandPath -or
    $program.Extension -in '.ps1', '.psm1' -or
    $program.BaseName -in 'pdf2zh2', 'pdf2zh_next' -or
    ($windowsHost -and $program.Extension -ne '.exe')) {
    throw 'PDF2ZH_NATIVE_EXE 只能指向原生程序。Windows 请使用 pdf2zh.exe。'
}

# Keep the caller's environment intact even if it invokes this script again.
$previousHome = $env:PDF2ZH_HOME
$previousRoot = $env:PDF2ZH_LEGACY_ROOT
$previousExe = $env:PDF2ZH_NATIVE_EXE
$previousForwarding = $env:_PDF2ZH_CLI_FORWARDING
try {
    if (!$previousHome) { $env:PDF2ZH_HOME = Join-Path $PSScriptRoot 'home' }
    if (!$previousRoot) { $env:PDF2ZH_LEGACY_ROOT = $PSScriptRoot }
    $env:PDF2ZH_NATIVE_EXE = $null
    $env:_PDF2ZH_CLI_FORWARDING = '1'
    & $program.FullName @args
    $result = $LASTEXITCODE
} finally {
    $env:PDF2ZH_HOME = $previousHome
    $env:PDF2ZH_LEGACY_ROOT = $previousRoot
    $env:PDF2ZH_NATIVE_EXE = $previousExe
    $env:_PDF2ZH_CLI_FORWARDING = $previousForwarding
}
exit $result
