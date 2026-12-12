# Isolated Windows UI Automation exercise of the packaged executable.
param(
    [Parameter(Mandatory)][string]$Payload,
    [Parameter(Mandatory)][string]$Assets,
    [Parameter(Mandatory)][string]$Sample
)
$ErrorActionPreference='Stop'
$exe=(Resolve-Path -LiteralPath (Join-Path $Payload 'PDFMathTranslate.exe')).Path
$samplePath=(Resolve-Path -LiteralPath $Sample).Path
$box=Join-Path $PSScriptRoot ('../../.local/rust-window-'+[guid]::NewGuid().ToString('N').Substring(0,10))
$box=(New-Item -ItemType Directory -Path $box).FullName
Write-Output $box
$homeDir=Join-Path $box 'home'
$dest=Join-Path $box '中文保存目录'
New-Item -ItemType Directory -Path $dest,"$homeDir/.cache" | Out-Null
Copy-Item -LiteralPath $Assets -Destination "$homeDir/.cache/babeldoc" -Recurse
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class RustProof {
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr h,uint msg,IntPtr wp,string value);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h,uint msg,IntPtr wp,IntPtr lp);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h,IntPtr dc,uint flags);
    [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h,int x,int y,int w,int height,bool repaint);
}
'@
function Get-Controls {
    $app.Refresh()
    if($app.HasExited){throw "Application exited $($app.ExitCode)"}
    if($app.MainWindowHandle -eq [IntPtr]::Zero){return}
    $root=[Windows.Automation.AutomationElement]::FromHandle($app.MainWindowHandle)
    $root.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)
}
function Find-Control([string]$Name,[string]$Kind,[int]$Wait=45) {
    $until=(Get-Date).AddSeconds($Wait)
    do{
        foreach($item in (Get-Controls)){
            try{
                if($item.Current.ControlType.ProgrammaticName -eq "ControlType.$Kind" -and $item.Current.Name -like $Name -and $item.Current.IsEnabled){return $item}
            }catch [Windows.Automation.ElementNotAvailableException]{}
        }
        Start-Sleep -Milliseconds 260
    }while((Get-Date) -lt $until)
    throw "Control unavailable $Name ($Kind)"
}
function Invoke-Control([string]$Name,[string]$Kind='Button') {
    $item=Find-Control $Name $Kind
    $pattern=$null
    if($item.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke()}
    else{$item.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern).Toggle()}
}
function Save-Frame([string]$Name){
    Start-Sleep -Milliseconds 1000
    $root=[Windows.Automation.AutomationElement]::FromHandle($app.MainWindowHandle)
    $size=$root.Current.BoundingRectangle
    $image=[Drawing.Bitmap]::new([int]$size.Width,[int]$size.Height)
    $graphics=[Drawing.Graphics]::FromImage($image)
    $dc=$graphics.GetHdc()
    try{if(![RustProof]::PrintWindow($app.MainWindowHandle,$dc,2)){throw 'PrintWindow failed'}}
    finally{$graphics.ReleaseHdc($dc);$graphics.Dispose()}
    $image.Save((Join-Path $box "$Name.png"),[Drawing.Imaging.ImageFormat]::Png)
    $image.Dispose()
}
function Wait-Preference([string]$Mode){
    $until=(Get-Date).AddSeconds(12)
    do{
        # Observe the writer without denying its atomic rename on Windows.
        $share=[IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete
        $stream=[IO.File]::Open("$homeDir/config/desktop-state.json",'Open','Read',$share)
        $reader=[IO.StreamReader]::new($stream)
        try { $prefs=($reader.ReadToEnd() | ConvertFrom-Json).prefs }
        finally { $reader.Dispose() }
        if($prefs.save_mode -eq $Mode -and ($Mode -eq 'source' -or $prefs.download_dir -eq $dest)){return}
        Start-Sleep -Milliseconds 260
    }while((Get-Date) -lt $until)
    throw "Expected mode $Mode"
}
function Set-DialogPath([string]$Path){
    $until=(Get-Date).AddSeconds(12)
    do{
        $dialog=Get-Controls|Where-Object {$_.Current.ControlType.ProgrammaticName -eq 'ControlType.Window' -and $_.Current.ClassName -eq '#32770'}|Select-Object -First 1
        if($dialog){
            $nodes=$dialog.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)
            $edit=$nodes|Where-Object {$_.Current.ClassName -eq 'Edit' -and $_.Current.AutomationId -in @('1148','1152')}|Select-Object -First 1
            $ok=$nodes|Where-Object {$_.Current.ClassName -eq 'Button' -and $_.Current.AutomationId -eq '1'}|Select-Object -First 1
            if($ok -and $edit){
                if(!$edit.Current.NativeWindowHandle -or !$ok.Current.NativeWindowHandle){throw 'Missing dialog handle'}
                $null=[RustProof]::SendMessage([IntPtr]$edit.Current.NativeWindowHandle,12,0,$Path)
                $null=[RustProof]::PostMessage([IntPtr]$ok.Current.NativeWindowHandle,245,0,0)
                return
            }
        }
        Start-Sleep -Milliseconds 250
    }while((Get-Date) -lt $until)
    throw 'No native path picker'
}
$start=[Diagnostics.ProcessStartInfo]::new($exe)
$start.UseShellExecute=$false
$start.WorkingDirectory=$box
$start.Environment['PDF2ZH_HOME']=$homeDir
$start.Environment['HTTP_PROXY']='http://127.0.0.1:9'
$start.Environment['HTTPS_PROXY']='http://127.0.0.1:9'
$start.Environment['WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS']='--force-renderer-accessibility'
$app=[Diagnostics.Process]::Start($start)
try{
    $null=Find-Control '渠道管理' Button 90
    Invoke-Control '设置' Hyperlink
    $null=Find-Control '保存设置' Button 80
    Invoke-Control '默认保存到源 PDF 旁边'
    Invoke-Control '保存目录与方式'
    Wait-Preference 'source'
    Invoke-Control '选择目录'
    Set-DialogPath $dest
    Wait-Preference 'custom'
    Save-Frame 'settings'
    Invoke-Control '翻译工作台' Hyperlink
    Invoke-Control '拖入要翻译的 PDF*'
    Set-DialogPath $samplePath
    $null=Find-Control '预览页码' Edit 60
    $null=Find-Control '开始翻译' Button
    Save-Frame 'preview'
    [void][RustProof]::MoveWindow($app.MainWindowHandle,50,50,980,850,$true)
    Save-Frame 'preview-narrow'
    Invoke-Control '切换深色'
    $null=Find-Control '切换浅色' Button
    Save-Frame 'dark'
    Invoke-Control '移除 *'
    $null=Find-Control '拖入要翻译的 PDF*' Button
    $app.Refresh()
    $result=[ordered]@{passed=$true;sha256=(Get-FileHash $exe).Hash;native_directory_verified=$true;long_preview_verified=$true;theme=$true;host_working_set_bytes=$app.WorkingSet64}
    $result|ConvertTo-Json|Set-Content "$box/window.json"
    $result
}catch{
    Write-Output $_.Exception.Message
    Get-Controls|ForEach-Object { "$($_.Current.ControlType.ProgrammaticName) $($_.Current.ClassName) $($_.Current.AutomationId) $($_.Current.Name)" }|Set-Content "$box/controls.txt"
    Save-Frame 'failure'
    throw
}finally{
    if(!$app.HasExited){
        $null=$app.CloseMainWindow()
        if(!$app.WaitForExit(20000)){$app.Kill($true);throw 'Window did not close normally'}
        if($app.ExitCode -ne 0){throw "Window exited $($app.ExitCode)"}
    }
}
