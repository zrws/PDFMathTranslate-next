# Isolated Windows UI Automation exercise of the packaged executable.
param(
    [Parameter(Mandatory)][string]$Payload,
    [Parameter(Mandatory)][string]$Assets,
    [Parameter(Mandatory)][string]$Sample,
    [string]$WorkflowFixture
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
if($WorkflowFixture){
    # Only use an isolated, completed rust-workflow.py run. Recreate a pre-auto-save
    # result in a private copy and keep the original, verified outputs untouched.
    $fixture=(Resolve-Path -LiteralPath $WorkflowFixture).Path
    if(!(Test-Path -LiteralPath "$fixture/test.marker") -or (Split-Path $fixture -Leaf) -notlike 'rust-flow-*'){throw 'Use a workflow fixture'}
    foreach($dir in 'config','.config','work'){Copy-Item -LiteralPath "$fixture/home/$dir" -Destination "$homeDir/$dir" -Recurse}
    $config="$homeDir/config/desktop-state.json"
    $copy=Get-Content $config -Raw|ConvertFrom-Json -AsHashtable
    $paper=@($copy.tasks.Values | Where-Object {$_.filename -eq '含术语论文.pdf'} | Sort-Object created_at -Descending)
    if($paper.Count -ne 2){throw 'Missing two paper versions'}
    $old=$paper[-1]
    $old.saved_paths=@()
    $old.options.Remove('auto_export')
    $copy.exports=@{}
    $copy.receipts=@{}
    foreach($entry in $copy.tasks.Values){
        foreach($output in $entry.outputs.Values){$output.path=$output.path.Replace("$fixture\home\","$homeDir\")}
    }
    $copy|ConvertTo-Json -Depth 55 -Compress|Set-Content $config -Encoding utf8NoBOM
}
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class RustProof {
    [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr h,int command);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h,out System.Drawing.Rectangle rect);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h,out System.Drawing.Rectangle rect);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h,ref System.Drawing.Point point);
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
    Invoke-Element $item
}
function Invoke-Element($item) {
    $pattern=$null
    if($item.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke()}
    elseif($item.TryGetCurrentPattern([Windows.Automation.ExpandCollapsePattern]::Pattern,[ref]$pattern)){$pattern.Expand()}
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
    $handle=$app.MainWindowHandle
    $frame=[Drawing.Rectangle]::Empty
    $area=[Drawing.Rectangle]::Empty
    $origin=[Drawing.Point]::Empty
    $null=[RustProof]::GetWindowRect($handle,[ref]$frame)
    $null=[RustProof]::ClientToScreen($handle,[ref]$origin)
    if($frame.Y -ne $origin.Y){throw 'Native caption still visible'}
    $null=Find-Control '关闭窗口' Button 12
    Save-Frame 'easyui'
    Invoke-Control '最大化窗口'
    $null=Find-Control '还原窗口' Button 10
    if(![RustProof]::IsZoomed($handle)){throw 'maximize failed'}
    $null=[RustProof]::GetClientRect($handle,[ref]$area)
    if($area.Width -le 0 -or $area.Height -le 0){throw 'Maximized client area invalid'}
    Save-Frame 'maximized'
    Invoke-Control '还原窗口'
    $null=Find-Control '最大化窗口' Button 10
    if([RustProof]::IsZoomed($handle)){throw 'restore failed'}
    Invoke-Control '最小化窗口'
    Start-Sleep -Milliseconds 750
    if(![RustProof]::IsIconic($handle)){throw 'minimize failed'}
    $null=[RustProof]::ShowWindowAsync($handle,9)
    Start-Sleep -Milliseconds 750
    if([RustProof]::IsIconic($handle)){throw 'restore from minimized failed'}
    Invoke-Control '设置' Hyperlink
    $null=Find-Control '保存设置' Button 80
    Invoke-Control '默认保存到源 PDF 旁边'
    Invoke-Control '保存目录与方式'
    Wait-Preference 'source'
    Invoke-Control '选择目录'
    Set-DialogPath $dest
    Wait-Preference 'custom'
    Save-Frame 'settings'
    if($WorkflowFixture){
        Invoke-Control '文档输出' Hyperlink
        Invoke-Control '*含术语论文*'
        $null=Find-Control '查看版本' Button
        $versions=@(Get-Controls|Where-Object {$_.Current.ControlType.ProgrammaticName -eq 'ControlType.Button' -and $_.Current.Name -eq '查看版本'})
        if($versions.Count -ne 2){throw 'Missing version buttons'}
        Invoke-Element $versions[-1]
        $null=Find-Control '打开暂存目录' Button 12
        $field=Find-Control '保存目录' Edit
        if($field.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).Current.Value -ne $dest){throw 'Directory did not follow settings'}
        Save-Frame 'legacy-version'
        Invoke-Control '保存选中结果'
        $null=Find-Control '所在目录' Button 15
        $saved=Join-Path $dest '含术语论文/含术语论文_双语对照.pdf'
        if((Get-FileHash -LiteralPath $saved).Hash -ne $old.outputs.dual.sha256){throw 'Saved PDF differs from selected version'}
        Save-Frame 'saved-version'
        Invoke-Control '模型渠道' Hyperlink
        Invoke-Control '本地测试 b'
        $null=Find-Control '切换到此渠道' Button
        Save-Frame 'channel-options'
        Invoke-Control '保存渠道'
        $null=Find-Control '*已保存*本地测试 b*当前使用*本地测试 a*' Text 12
        Invoke-Control '切换到此渠道'
        $null=Find-Control '*已切换到*本地测试 b*' Text 12
        $null=Find-Control 'test-b' Text 12
        $state=Get-Content $config -Raw|ConvertFrom-Json
        if(($state.channels.profiles|Where-Object id -eq $state.channels.active_id).model -ne 'test-b'){throw 'Active model was not persisted'}
        $null=Find-Control '保存渠道' Button 10
        Save-Frame 'default-model'
        Invoke-Control '调用记录' Hyperlink
        $null=Find-Control '查看调用' Button 18
        $groups=@(Get-Controls|Where-Object {$_.Current.ControlType.ProgrammaticName -eq 'ControlType.Button' -and $_.Current.Name -eq '查看调用'})
        if($groups.Count -lt 3){throw 'Missing document groups'}
        Save-Frame 'documents'
        Invoke-Control '查看调用'
        $null=Find-Control '展开详情' Button 12
        Invoke-Control '返回文件列表'
        $null=Find-Control '查看调用' Button 12
        $result=[ordered]@{passed=$true;sha256=(Get-FileHash $exe).Hash;version=$old.id;pdf=$saved;sha256_pdf=$old.outputs.dual.sha256;save_channel=$true;switch_channel=$true;groups=$groups.Count}
        Invoke-Control '关闭窗口'
        if(!$app.WaitForExit(25000) -or $app.ExitCode -ne 0){throw 'EasyUI close did not exit cleanly'}
        $result.window_controls=$true
        $result|ConvertTo-Json|Set-Content "$box/window.json"
        $result
        return
    }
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
