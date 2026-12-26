#requires -Version 7.4
# Smoke-test the portable launcher without modifying the source checkout.
param([Parameter(Mandatory)][string]$Bin)
$ErrorActionPreference = 'Stop'
$cli = (Resolve-Path -LiteralPath $Bin).Path
$pwsh = (Get-Process -Id $PID).Path
$temp = [IO.Directory]::CreateTempSubdirectory('启动 路径-')
$launcher = Join-Path $temp.FullName 'pdf2zh-portable.ps1'
$saved = @{}
foreach ($key in 'PDF2ZH_HOME','PDF2ZH_LEGACY_ROOT','PDF2ZH_NATIVE_EXE','_PDF2ZH_CLI_FORWARDING') {
    $saved[$key] = [Environment]::GetEnvironmentVariable($key)
}
try {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot '../../pdf2zh-portable.ps1') -Destination $launcher
    $env:PDF2ZH_HOME = $null
    $env:PDF2ZH_LEGACY_ROOT = $null
    $env:_PDF2ZH_CLI_FORWARDING = $null
    $env:PDF2ZH_NATIVE_EXE = $cli
    $version = & $launcher --version
    if ($LASTEXITCODE -ne 0 -or $version -notmatch '\(Rust\)') { throw 'Unexpected CLI version' }

    # Use the installed native pwsh executable as a controlled child probe.
    $env:PDF2ZH_NATIVE_EXE = $pwsh
    $probe = '$env:PDF2ZH_HOME; $env:PDF2ZH_LEGACY_ROOT; if ($env:PDF2ZH_NATIVE_EXE) {exit 90}; exit 17'
    $paths = @(& $launcher -NoProfile -NonInteractive -Command $probe)
    if ($LASTEXITCODE -ne 17 -or $paths.Count -ne 2 -or
        $paths[0] -ne (Join-Path $temp.FullName 'home') -or $paths[1] -ne $temp.FullName) {
        throw 'The launcher lost the default data paths or exit code'
    }
    if ($env:PDF2ZH_HOME -or $env:PDF2ZH_LEGACY_ROOT -or
        $env:PDF2ZH_NATIVE_EXE -ne $pwsh -or $env:_PDF2ZH_CLI_FORWARDING) {
        throw 'The launcher modified the calling shell'
    }
    $env:PDF2ZH_HOME = Join-Path $temp.FullName 'new'
    $env:PDF2ZH_LEGACY_ROOT = Join-Path $temp.FullName 'old'
    $paths = @(& $launcher -NoProfile -NonInteractive -Command $probe)
    if ($LASTEXITCODE -ne 17 -or $paths[0] -ne $env:PDF2ZH_HOME -or
        $paths[1] -ne $env:PDF2ZH_LEGACY_ROOT) { throw 'Explicit paths lost' }

    foreach ($bad in $launcher, 'relative.exe', 'C:relative.exe') {
        $env:PDF2ZH_NATIVE_EXE = $bad
        $rejected = $false
        try { & $launcher --version } catch { $rejected = $_.Exception.Message -match 'PDF2ZH_NATIVE_EXE' }
        if (!$rejected) { throw 'Accepted a relative or recursive launcher path' }
    }
    Write-Output 'Portable CLI paths, recursion guard, caller isolation and exit codes passed'
} finally {
    foreach ($key in $saved.Keys) {
        [Environment]::SetEnvironmentVariable($key, $saved[$key])
    }
    $temp.Delete($true)
}
