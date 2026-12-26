#requires -Version 7.4
# The desktop launcher, service and native libraries form one portable directory.
param(
    [string]$CacheRoot,
    [string]$RuntimeRoot,
    [string]$Assets,
    [string]$Ocr,
    [switch]$AppLocalCrt,
    [switch]$IncludeSource,
    [switch]$Offline,
    [switch]$ReuseWebModules
)
& (Join-Path $PSScriptRoot 'build/build-rust.ps1') @PSBoundParameters
