#requires -Version 7.4
# Validate the public command wrappers without invoking a compiler or a network tool.
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
$temp = [IO.Directory]::CreateTempSubdirectory("PDF build 验证 ")
$variables = 'PATH','LOCALAPPDATA','ProgramFiles','ProgramFiles(x86)','ProgramW6432'
$before = @{}
foreach ($name in $variables) { $before[$name] = [Environment]::GetEnvironmentVariable($name) }
try {
    $folder = [IO.Directory]::CreateDirectory((Join-Path $temp.FullName 'build')).FullName
    $release = Join-Path $folder 'build-release.ps1'
    $portable = Join-Path $temp.FullName 'build-portable-exe.ps1'
    Copy-Item -LiteralPath "$repo/build/build-release.ps1" -Destination $release
    Copy-Item -LiteralPath "$repo/build-portable-exe.ps1" -Destination $portable
    $hostDir = [IO.Directory]::CreateDirectory((Join-Path $temp.FullName 'desktop/RustHost'))
    Set-Content -LiteralPath (Join-Path $hostDir.FullName 'Cargo.toml') -Value 'version = "2.11.0"'
    $stub = @'
param([string]$CacheRoot,[string]$RuntimeRoot,[string]$Assets,[string]$Ocr,[string]$Iscc,
      [switch]$AppLocalCrt,[switch]$IncludeSource,[switch]$Stable,[switch]$Offline,[switch]$ReuseWebModules)
[pscustomobject]@{
    Native=$true
    Stable=$Stable.IsPresent
    Offline=$Offline.IsPresent
    AppLocalCrt=$AppLocalCrt.IsPresent
    IncludeSource=$IncludeSource.IsPresent
    Compiler=$Iscc
    Assets=$Assets
    Ocr=$Ocr
    WebModules=$ReuseWebModules.IsPresent
}
'@
    Set-Content -LiteralPath (Join-Path $folder 'build-rust.ps1') -Value $stub
    # All environment locations are private test folders, even on machines
    # with real installations of the Inno Setup compiler.
    foreach ($name in $variables) {
        $location = [IO.Directory]::CreateDirectory((Join-Path $temp.FullName $name))
        [Environment]::SetEnvironmentVariable($name, $location.FullName)
    }
    function Assert-ReleaseRejected([hashtable]$opts,[string]$message) {
        try { $null = & $release @opts } catch {
            if ($_.Exception.Message.Contains($message)) { return }
            throw
        }
        throw "Wrongly accepted options containing $message"
    }
    Assert-ReleaseRejected @{} '-IsccExe'
    Assert-ReleaseRejected @{SkipInstaller=$true; Version='2.10.0'} 'version'
    foreach ($name in 'DotnetExe','UvExe','PythonRoot','LegacyRuntimeRoot','CleanDist','IncludeLegacyGui') {
        $opts = @{SkipInstaller=$true}
        $opts[$name] = if ($name -in 'CleanDist','IncludeLegacyGui') { $true } else { 'unused' }
        Assert-ReleaseRejected $opts "-$name"
    }
    Assert-ReleaseRejected @{IncludeSource=$true;LegacyWpf=$true} '-IncludeSource'
    $zip = & $release -SkipInstaller -IncludeSource -Version '2.11.0' -Offline -DotnetExe '' -CleanDist:$false -IncludeLegacyGui:$false
    if (!$zip.Native -or $zip.Stable -or $zip.Compiler -or !$zip.IncludeSource -or !$zip.Offline) { throw 'Preview ZIP options lost' }
    $zip = & $portable -Assets 'path with space' -Ocr 'ocr 目录' -AppLocalCrt -IncludeSource -ReuseWebModules
    if (!$zip.Native -or !$zip.AppLocalCrt -or !$zip.IncludeSource -or !$zip.WebModules -or $zip.Assets -ne 'path with space' -or $zip.Ocr -ne 'ocr 目录') {
        throw 'Portable entry did not use the native builder with the specified offline assets'
    }
    $six = Join-Path $env:LOCALAPPDATA 'Programs/Inno Setup 6/ISCC.exe'
    $seven = Join-Path ([Environment]::GetEnvironmentVariable('ProgramFiles(x86)')) 'Inno Setup 7/ISCC.exe'
    foreach ($file in $six,$seven) {
        [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($file)) | Out-Null
        [IO.File]::WriteAllText($file,'not executable')
        $current = & $release
        if (!$current.Native -or $current.Stable -or $current.Compiler -ne $file) {
            throw "Installer compiler discovery failed for $file"
        }
    }
    $stable = & $release -Channel stable -IsccExe $six -Version '2.11.0'
    if (!$stable.Native -or !$stable.Stable -or $stable.Compiler -ne $six) { throw 'Explicit compiler or channel lost' }
    Write-Output 'Native preview, stable and portable commands, compiler detection and legacy option checks passed'
} finally {
    foreach ($name in $variables) { [Environment]::SetEnvironmentVariable($name,$before[$name]) }
    $temp.Delete($true)
}
