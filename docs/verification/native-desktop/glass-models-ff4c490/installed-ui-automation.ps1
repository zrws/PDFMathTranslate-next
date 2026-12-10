param([string]$InstallPath,[string]$OutputFile)
$ErrorActionPreference='Stop'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
$evidence=[ordered]@{passed=$false;window_visible=$false;channels_page=$false;calls_page=$false;clean_exit=$false}
$start=New-Object Diagnostics.ProcessStartInfo
$start.FileName=Join-Path $InstallPath 'PDFMathTranslate.exe'
$start.UseShellExecute=$false
$ownedHome=Join-Path (Resolve-Path .local).Path ('glass-installed-home-'+[guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $ownedHome|Out-Null
foreach($key in @('PDF2ZH_APP_ROOT','PDF2ZH_SOURCE_ROOT','PDF2ZH_RUNTIME_ROOT','WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS')){$start.Environment.Remove($key)|Out-Null}
$start.Environment['PDF2ZH_HOME']=$ownedHome
$start.Environment['WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS']='--force-renderer-accessibility'
$start.WorkingDirectory=$ownedHome
$evidence.executable=$start.FileName
$evidence.executable_sha256=(Get-FileHash -LiteralPath $start.FileName).Hash
$evidence.dll_sha256=(Get-FileHash -LiteralPath (Join-Path $InstallPath 'PDFMathTranslate.dll')).Hash
$evidence.script_sha256=(Get-FileHash -LiteralPath $PSCommandPath).Hash
$evidence.argv=@()
$evidence.webview_accessibility_option=$start.Environment['WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS']
$evidence.owned_home=$ownedHome
$p=$null
try {
    if(Get-Process PDFMathTranslate -ErrorAction SilentlyContinue|Where-Object {$_.Path -notlike '*\.local\glass-final-debug\*' -and $_.Path -notlike '*\.local\glass-native-final\*'}){throw '已有零售窗口，不能使用常规单实例入口验收'}
    $p=[Diagnostics.Process]::Start($start);$evidence.pid=$p.Id;$evidence.started_utc=$p.StartTime.ToUniversalTime().ToString("o")
    $deadline=(Get-Date).AddSeconds(65)
    do{$p.Refresh();if($p.HasExited){throw '零售窗口提前退出'};if($p.MainWindowHandle -ne 0){break};Start-Sleep -Milliseconds 350}while((Get-Date) -lt $deadline)
    $root=[Windows.Automation.AutomationElement]::FromHandle($p.MainWindowHandle)
    $evidence.window_visible=$p.MainWindowHandle -ne 0
    function Find-DesktopElement([string]$name,$kind){
        $a=[Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty,$name)
        $b=[Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty,$kind)
        $query=[Windows.Automation.AndCondition]::new($a,$b)
        $until=(Get-Date).AddSeconds(35)
        do{$el=$root.FindFirst([Windows.Automation.TreeScope]::Descendants,$query);if($el){return $el};Start-Sleep -Milliseconds 350}while((Get-Date) -lt $until)
        throw "零售窗口未发现 $name"
    }
    foreach($page in @(@('模型渠道','新建','channels_page'),@('调用记录','刷新记录','calls_page'))){
        $a=Find-DesktopElement $page[0] ([Windows.Automation.ControlType]::Hyperlink)
        $a.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
        $null=Find-DesktopElement $page[1] ([Windows.Automation.ControlType]::Button)
        $evidence[$page[2]]=$true
    }
} catch {$evidence.error=$_.Exception.Message}
finally {
    if($p -and !$p.HasExited){$null=$p.CloseMainWindow();$evidence.clean_exit=$p.WaitForExit(12000);if(!$evidence.clean_exit){$p.Kill($true);$p.WaitForExit()}}
    if($p -and $p.HasExited){$evidence.exit_code=$p.ExitCode};$evidence.passed=$evidence.window_visible -and $evidence.channels_page -and $evidence.calls_page -and $evidence.clean_exit
    $evidence|ConvertTo-Json|Set-Content -LiteralPath $OutputFile -Encoding utf8NoBOM
}



