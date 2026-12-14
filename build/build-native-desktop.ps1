#requires -Version 7.4
# Run in a Visual Studio developer PowerShell with Rust MSVC and Git.
param(
    [Parameter(Mandatory)][string]$OutputDirectory,
    [string]$BrayerRepository = 'https://github.com/Snowyyyyyy1/brayer.git',
    [switch]$DebugBuild
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$root = (Resolve-Path "$PSScriptRoot/..").Path
$dest = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
if (Test-Path -LiteralPath $dest) { throw 'Choose a new output directory.' }
$revision = 'd45e6480f967d2ef297143c93582a11942a15f87'
$profile = if ($DebugBuild) { 'dev' } else { 'release' }
$folder = if ($DebugBuild) { 'debug' } else { 'release' }
$target = 'x86_64-pc-windows-msvc'
$work = (New-TemporaryFile).FullName
Remove-Item -LiteralPath $work
New-Item -ItemType Directory -Path $work | Out-Null
try {
    $checkout = Join-Path $work 'brayer'
    git init --quiet $checkout
    git -C $checkout fetch --depth=1 $BrayerRepository $revision
    git -C $checkout -c core.autocrlf=false checkout --quiet --detach $revision
    git -C $checkout apply "$root/build/patches/brayer-desktop.patch"
    Copy-Item -LiteralPath "$root/desktop/RustHost/engine/src/matrix_core.rs" -Destination "$checkout/src/engine/text_engine/matrix_core.rs"
    Copy-Item -LiteralPath "$root/desktop/RustHost/brayer-worker.rs" -Destination "$checkout/src/bin/pdfmath-brayer.rs"
    New-Item -ItemType Directory -Path "$checkout/src/bin/navigation" | Out-Null
    Copy-Item -LiteralPath "$root/desktop/RustHost/navigation.rs" -Destination "$checkout/src/bin/navigation/mod.rs"
    $flags = @('--locked', '--profile', $profile, '--target', $target, '--target-dir', "$work/target")
    cargo +stable build @flags --manifest-path "$checkout/Cargo.toml" --bin pdfmath-brayer
    cargo +stable build @flags --manifest-path "$root/desktop/RustHost/native/Cargo.toml" --bin pdfmath-native
    New-Item -ItemType Directory -Path $dest | Out-Null
    foreach ($name in 'pdfmath-native.exe','pdfmath-brayer.exe') {
        Copy-Item -LiteralPath "$work/target/$target/$folder/$name" -Destination $dest
    }
    foreach ($name in 'LICENSE-MIT','LICENSE-APACHE','NOTICE') {
        Copy-Item -LiteralPath "$checkout/$name" -Destination $dest
    }
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force
}
