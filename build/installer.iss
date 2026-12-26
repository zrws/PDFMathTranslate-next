; PDFMathTranslate Inno Setup 安装脚本
;
; 用法（通常由 build-release.ps1 调用）：
;   ISCC.exe /DAppVersion=2.9.0 /DPayloadRoot="..\dist\payload" installer.iss
;
; 设计要点：
;   - 默认 per-user 安装（{localappdata}\Programs），免 UAC，静默更新无需管理员；
;     高级用户仍可在向导中改到其他目录（如 Program Files）。
;   - 用户数据（home\ 下的配置与密钥）不在安装清单中，升级/卸载均不会覆盖或删除。
;   - 更新 = 整包重装：以 /SILENT 重新运行本安装器即可（升级时默认沿用原目录）。

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef PayloadRoot
  #define PayloadRoot "..\dist\payload"
#endif
#ifndef InstallerOutputDir
  #define InstallerOutputDir "..\dist"
#endif

#ifndef AppGuid
  #define AppGuid "{{7C1F9A3E-52B4-4D6E-9F0A-1B2C3D4E5F60}"
#endif
#ifndef AppGroup
  #define AppGroup "PDFMathTranslate"
#endif

#ifdef RustStable
  #define RustNative 1
#endif
#ifdef RustPreview
  #define RustNative 1
  #define AppShortcut "PDFMathTranslate Rust 预览版"
#else
  #define AppShortcut "PDFMathTranslate"
#endif

[Setup]
#ifdef RustNative
  #if Ver >= EncodeVer(7, 0, 0)
SetupArchitecture=x64
  #endif
#endif
AppId={#AppGuid}
#ifdef RustPreview
AppName=PDFMathTranslate Rust 预览版
AppVerName=PDFMathTranslate Rust 预览版 {#AppVersion}
DefaultDirName={localappdata}\Programs\PDFMathTranslate-Rust
UsePreviousAppDir=yes
UninstallDisplayName=PDFMathTranslate Rust 预览版 {#AppVersion}
ArchitecturesAllowed=x64compatible
#else
AppName=PDFMathTranslate
#ifdef RustStable
ArchitecturesAllowed=x64compatible
#endif
AppVerName=PDFMathTranslate {#AppVersion}
DefaultDirName={autopf}\PDFMathTranslate
UninstallDisplayName=PDFMathTranslate {#AppVersion}
PrivilegesRequiredOverridesAllowed=dialog
#endif
AppVersion={#AppVersion}
AppPublisher=PDFMathTranslate-next
AppPublisherURL=https://github.com/zrws/PDFMathTranslate-next
AppSupportURL=https://github.com/zrws/PDFMathTranslate-next/issues
#ifndef RustPreview
AppUpdatesURL=https://github.com/zrws/PDFMathTranslate-next/releases/latest
#endif
DefaultGroupName={#AppGroup}
UninstallDisplayIcon={app}\PDFMathTranslate.exe
PrivilegesRequired=lowest
; 始终显示安装目录页，让用户可以确认或更改安装路径。
DisableDirPage=no
DisableProgramGroupPage=no
AllowNoIcons=yes
OutputDir={#InstallerOutputDir}
OutputBaseFilename=PDFMathTranslate-Setup-{#AppVersion}
SetupIconFile=..\launcher\Assets\app.ico
Compression=lzma2/normal
SolidCompression=yes
; Use the native controls and Windows appearance, with the same brand asset as EasyUI.
WizardStyle=modern dynamic windows11 hidebevels
DisableWelcomePage=no
WizardSmallImageFile=..\desktop\EasyUi.Web\src\assets\app-mark.png
WizardSmallImageFileDynamicDark=..\desktop\EasyUi.Web\src\assets\app-mark.png
WizardImageFile=assets\wizard-light.png
WizardImageFileDynamicDark=assets\wizard-dark.png
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=no
AppMutex=Global\PDFMathTranslateNextSingleInstance

[Languages]
Name: "chinesesimplified"; MessagesFile: "languages\ChineseSimplified.isl"

[Messages]
; 覆盖产品专用文案；通用安装、错误和卸载提示由官方简体中文语言包提供。
SetupAppTitle=安装 - %1
SetupWindowTitle=安装 - %1
UninstallAppTitle=卸载 - %1
UninstallAppFullTitle=卸载 %1
WelcomeLabel1=安装 PDFMathTranslate
WelcomeLabel2=即将安装 [name/ver]。点击“下一步”选择安装位置。
WizardSelectDir=选择安装位置
SelectDirDesc=选择程序文件的保存位置。
SelectDirLabel3=安装程序将把 [name] 安装到以下文件夹。
SelectDirBrowseLabel=点击“下一步”继续；如需更换目录，请点击“浏览”。
DiskSpaceGBLabel=至少需要 [gb] GB 可用磁盘空间。
DiskSpaceMBLabel=至少需要 [mb] MB 可用磁盘空间。
WizardSelectTasks=选择附加任务
SelectTasksDesc=还需要执行哪些附加任务？
SelectTasksLabel2=请选择安装 [name] 时要执行的附加任务，然后点击“下一步”。
WizardReady=准备安装
ReadyLabel1=安装程序已准备好在你的电脑上安装 [name]。
ReadyLabel2a=点击“安装”开始安装，或点击“上一步”检查或更改设置。
ReadyLabel2b=点击“安装”开始安装。
WizardInstalling=正在安装
InstallingLabel=正在安装 [name]，请稍候…
FinishedHeadingLabel=[name] 安装完成
FinishedLabelNoIcons=[name] 已安装完成。
FinishedLabel=[name] 已安装完成，可通过开始菜单或桌面图标启动。
ClickFinish=点击“完成”关闭安装向导。
RunEntryExec=运行 %1
RunEntryShellExec=打开 %1
ButtonNext=下一步(&N) >
ButtonBack=< 上一步(&B)
ButtonInstall=安装(&I)
ButtonFinish=完成(&F)
ButtonCancel=取消
ButtonBrowse=浏览(&R)...
ButtonYes=是(&Y)
ButtonNo=否(&N)
ButtonOK=确定
ConfirmUninstall=卸载 %1？%n%n已保存的译文和个人数据将保留。
UninstallStatusLabel=正在从电脑中移除 %1，请稍候…
UninstalledAll=%1 已成功卸载。

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "startmenu"; Description: "创建开始菜单快捷方式"; GroupDescription: "快捷方式："

[Files]
; 只接收由相应版本构建器生成、按哈希登记的程序文件。
; PrepareToInstall reads this file before extraction, so keep it at the front of the stream.
Source: "{#PayloadRoot}\owned-files.tsv"; Flags: dontcopy
Source: "{#PayloadRoot}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs uninsneveruninstall sortfilesbyextension

[Icons]
Name: "{group}\{#AppShortcut}"; Filename: "{app}\PDFMathTranslate.exe"; Tasks: startmenu
Name: "{group}\卸载 {#AppShortcut}"; Filename: "{uninstallexe}"; Tasks: startmenu
Name: "{autodesktop}\{#AppGroup}"; Filename: "{app}\PDFMathTranslate.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\PDFMathTranslate.exe"; Description: "{cm:LaunchProgram,{#AppShortcut}}"; Flags: nowait postinstall skipifsilent

[Code]
var PreviousFiles: TArrayOfString;

function GetFileAttributesW(Name: String): LongWord;
  external 'GetFileAttributesW@kernel32.dll stdcall';
function NativeLastError(): LongWord;
  external 'GetLastError@kernel32.dll stdcall';

// Pascal Script overload resolution can select the ANSI Pos overload for a
// literal needle. Keep indices in the same Unicode character units as Copy.
function UnicodePos(const Needle, Value: String): Integer;
var I: Integer;
begin
  Result:=0;
  for I:=1 to Length(Value)-Length(Needle)+1 do
    if Copy(Value,I,Length(Needle))=Needle then begin Result:=I;exit;end;
end;

function SafeOwnedPath(RelativeName: String; AllowMissing: Boolean): Boolean;
var Candidate, Root, FirstPart, Remaining, Part, Parent, Leaf: String; Attr, ErrorCode: LongWord; Separator: Integer;
begin
  Result := False;
  if (RelativeName='') or (UnicodePos('..',RelativeName)>0) or
     (UnicodePos(':',RelativeName)>0) or (Copy(RelativeName,1,1)='\') or
     (UnicodePos('/',RelativeName)>0) then exit;
  Remaining:=RelativeName;
  while Remaining<>'' do begin
    Separator:=UnicodePos('\',Remaining);
    if Separator=0 then begin Part:=Remaining; Remaining:=''; end
    else begin Part:=Copy(Remaining,1,Separator-1);Delete(Remaining,1,Separator);end;
    if (Part='') or (Part='.') or (Trim(Part)<>Part) or
       (Copy(Part,Length(Part),1)='.') or (UnicodePos('~',Part)>0) then exit;
  end;
  Separator:=UnicodePos('\',RelativeName);
  if Separator=0 then FirstPart:=Lowercase(RelativeName)
  else FirstPart:=Lowercase(Copy(RelativeName,1,Separator-1));
  if (FirstPart='home') or (FirstPart='outputs') or (FirstPart='pdf2zh_files') or
     (FirstPart='logs') or (FirstPart='config') or (FirstPart='cache') or
     (FirstPart='.cache') or (FirstPart='.config') or (FirstPart='downloads') then exit;
  Root := RemoveBackslashUnlessRoot(ExpandConstant('{app}'));
  Candidate := Root+'\'+RelativeName;Leaf:=Candidate;
  // Never traverse a junction/symlink installed or changed by another writer.
  while Candidate<>'' do begin
    Attr := GetFileAttributesW(Candidate);
    if Attr=$FFFFFFFF then begin
      ErrorCode:=NativeLastError();
      if (not AllowMissing) or ((ErrorCode<>2) and (ErrorCode<>3)) then exit;
    end else begin
      if (Attr and $400)<>0 then exit;
      if (Candidate<>Leaf) and ((Attr and $10)=0) then exit;
      if (Candidate=Leaf) and ((Attr and $10)<>0) then exit;
    end;
    Parent:=ExtractFileDir(Candidate);
    if Parent=Candidate then break;
    Candidate:=Parent;
  end;
  Result := True;
end;
// Only obsolete, hash-matching files in our previous ownership list may be
// removed on upgrade. Unknown and modified files, home and outputs survive.
procedure RemoveObsoleteOwnedFiles();
var NewLines: TArrayOfString; I, J, P: Integer;
    RelativeName, OldHash, Candidate: String; StillOwned: Boolean; NewNames: TStringList;
begin
  if GetArrayLength(PreviousFiles)=0 then exit;
  if not LoadStringsFromFile(ExpandConstant('{tmp}\owned-files.tsv'), NewLines) then exit;
  NewNames:=TStringList.Create;
  try
  NewNames.CaseSensitive:=False;
  NewNames.Sorted:=True;
  NewNames.Duplicates:=dupIgnore;
  for J:=0 to GetArrayLength(NewLines)-1 do begin
    P:=UnicodePos('|',NewLines[J]);
    if P>1 then NewNames.Add(Copy(NewLines[J],1,P-1));
  end;
  for I := 0 to GetArrayLength(PreviousFiles)-1 do begin
    P := UnicodePos('|', PreviousFiles[I]);
    if P > 1 then begin
      RelativeName := Copy(PreviousFiles[I], 1, P-1);
      OldHash := Copy(PreviousFiles[I], P+1, MaxInt);
      // Fail closed on paths not produced by the builder.
      StillOwned := NewNames.Find(RelativeName,J);
      if (not StillOwned) and SafeOwnedPath(RelativeName,False) then begin
        Candidate := ExpandConstant('{app}\')+RelativeName;
        if FileExists(Candidate) and
           (CompareText(GetSHA256OfFile(Candidate),OldHash)=0) then begin
          if not DeleteFile(Candidate) then Log('保留无法删除的旧程序文件：'+RelativeName);
        end;
      end;
    end;
  end;
  finally NewNames.Free; end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var Lines: TArrayOfString; I, P: Integer; RelativeName, Candidate, Parent: String;
begin
  if CurUninstallStep<>usUninstall then exit;
  if not LoadStringsFromFile(ExpandConstant('{app}\owned-files.tsv'),Lines) then exit;
  for I:=0 to GetArrayLength(Lines)-1 do begin
    P:=UnicodePos('|',Lines[I]);
    if P>1 then begin
      RelativeName:=Copy(Lines[I],1,P-1);
      if SafeOwnedPath(RelativeName,False) then begin
        Candidate:=ExpandConstant('{app}\')+RelativeName;
        if FileExists(Candidate) and (CompareText(GetSHA256OfFile(Candidate),Copy(Lines[I],P+1,MaxInt))=0) then begin
          if DeleteFile(Candidate) then begin
            Parent:=ExtractFileDir(Candidate);
            while Length(Parent)>Length(ExpandConstant('{app}')) do begin
              if not RemoveDir(Parent) then break;
              Parent:=ExtractFileDir(Parent);
            end;
          end else Log('保留无法删除的程序文件：'+RelativeName);
        end else Log('保留内容已修改或不存在的程序文件：'+RelativeName);
      end else Log('保留路径不受许可的程序文件：'+RelativeName);
    end;
  end;
  DeleteFile(ExpandConstant('{app}\owned-files.tsv'));
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  // Leave the old dependencies intact until the replacement has succeeded.
  if CurStep=ssInstall then begin
    if SafeOwnedPath('owned-files.tsv',False) then
      LoadStringsFromFile(ExpandConstant('{app}\owned-files.tsv'), PreviousFiles);
  end;
  if CurStep=ssPostInstall then begin
    try
      RemoveObsoleteOwnedFiles();
    except
      Log('部分旧程序文件暂时无法清理，已保留。');
    end;
  end;
end;

#ifdef RustNative
// The frameless host needs ICoreWebView2Settings9. Check before replacing the installed app.
function SupportedWebView(Root: Integer): Boolean;
var Version: String; Installed, Minimum: Int64;
begin
  Result:=False;
  if not RegQueryStringValue(Root, 'Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}', 'pv', Version) then exit;
  if not StrToVersion(Version, Installed) then exit;
  if not StrToVersion('123.0.2420.47', Minimum) then exit;
  Result:=ComparePackedVersion(Installed, Minimum)>=0;
end;
#endif

function PrepareToInstall(var NeedsRestart: Boolean): String;
var Lines: TArrayOfString; I, P: Integer;
begin
  Result:='';
#ifdef RustNative
  if not (SupportedWebView(HKLM32) or SupportedWebView(HKCU) or SupportedWebView(HKLM64)) then begin
    Result:='请先安装或更新 Microsoft Edge WebView2 运行时（123.0.2420.47 或更新版本），再重新运行安装程序。现有版本已保留。';exit;
  end;
#ifndef RustLocalCRT
  if not (FileExists(ExpandConstant('{sys}\msvcp140.dll')) and
          FileExists(ExpandConstant('{sys}\msvcp140_1.dll')) and
          FileExists(ExpandConstant('{sys}\vcruntime140.dll')) and
          FileExists(ExpandConstant('{sys}\vcruntime140_1.dll'))) then begin
    Result:='请先安装 Microsoft Visual C++ x64 运行库（https://aka.ms/vs/17/release/vc_redist.x64.exe），再重新运行安装程序。';exit;
  end;
#endif
#endif
#ifdef RustStable
  if FileExists(ExpandConstant('{app}\rust-preview.marker')) then begin
    Result:='该目录含独立的 Rust 预览版，请选择正式版的安装目录。';exit;
  end;
#endif
#ifdef RustPreview
  if (FileExists(ExpandConstant('{app}\PDFMathTranslate.exe')) or
      FileExists(ExpandConstant('{app}\owned-files.tsv'))) and
      not FileExists(ExpandConstant('{app}\rust-preview.marker')) then begin
    Result:='此目录已有其他版本，请为 Rust 预览版选择独立的可写目录。';exit;
  end;
#endif
  if not SafeOwnedPath('owned-files.tsv',True) or not SafeOwnedPath('unins000.exe',True) or not SafeOwnedPath('unins000.dat',True) then begin
    Result:='现有安装元数据路径不受许可，请更换目录。';exit;
  end;
  ExtractTemporaryFile('owned-files.tsv');
  if not LoadStringsFromFile(ExpandConstant('{tmp}\owned-files.tsv'),Lines) then begin
    Result:='无法读取程序文件清单，请重新下载安装包。';exit;
  end;
  if GetArrayLength(Lines)=0 then begin Result:='安装文件清单为空，已停止安装。';exit;end;
  for I:=0 to GetArrayLength(Lines)-1 do begin
    P:=UnicodePos('|',Lines[I]);
    if (P<=1) or not SafeOwnedPath(Copy(Lines[I],1,P-1),True) then begin
      Result:='安装路径含不可确认的目录、链接或不受许可的文件，请更换目录后重试。';exit;
    end;
  end;
end;
