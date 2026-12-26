# Start the native local web server with the same settings as the CLI.
& (Join-Path $PSScriptRoot 'pdf2zh-portable.ps1') --gui @args
exit $LASTEXITCODE
