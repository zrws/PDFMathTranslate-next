using System.Diagnostics;
using System.Collections.Specialized;
using System.ComponentModel;
using System.Text.Json;
using System.Windows;
using System.Windows.Threading;
using CommunityToolkit.Mvvm.Input;
using Microsoft.Web.WebView2.Core;
using Microsoft.Web.WebView2.Wpf;
using Microsoft.Win32;
using Wpf.Ui.Appearance;

namespace PDFMathTranslate.Desktop;

internal sealed class EasyUiSurface : IDisposable
{
    private static readonly Uri Entry = new("https://pdfmathtranslate.local/index.html");
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);
    private readonly MainWindow window;
    private readonly WorkbenchViewModel vm;
    private readonly DispatcherTimer pump;
    // Upload IDs include an eight-character prefix, up to 176 Unicode characters and the PDF suffix.
    private const int MaxDocumentIdLength = 400;
    private CancellationTokenSource? preview;
    private string? previousSnapshot;
    private bool connected;
    private bool active;
    private bool disposed;
    private bool dirty=true;
    private int keyReset;

    internal EasyUiSurface(MainWindow window,WorkbenchViewModel vm)
    {
        this.window=window;
        this.vm=vm;
        pump=new DispatcherTimer(TimeSpan.FromMilliseconds(160),DispatcherPriority.Background,(_,_)=>{pump!.Stop();SendState();},window.Dispatcher);
        pump.Stop();
        vm.SettingsSaved+=ResetKey;
        vm.ChannelDraftReset+=ResetKey;
        vm.PropertyChanged+=Invalidate;
        vm.Store.PropertyChanged+=Invalidate;
        vm.Appearance.PropertyChanged+=Invalidate;
        vm.Channels.CollectionChanged+=InvalidateCollection;
        vm.DetectedModels.CollectionChanged+=InvalidateCollection;
        vm.Services.CollectionChanged+=InvalidateCollection;
        vm.GlossaryRows.CollectionChanged+=InvalidateCollection;
        SystemParameters.StaticPropertyChanged+=Invalidate;
    }

    internal WebView2 View {get;}=new();
    internal bool IsActive
    {
        set
        {
            active=value;
            if(value){dirty=true;SendState();}
            else pump.Stop();
        }
    }

    internal async Task InitializeAsync()
    {
        var folder=Path.Combine(AppContext.BaseDirectory,"easyui");
        if(!File.Exists(Path.Combine(folder,"index.html"))) throw new FileNotFoundException();
        var root=RuntimePaths.OptionalEnvironment("PDF2ZH_APP_ROOT") ?? AppContext.BaseDirectory;
        var home=BackendSupervisor.ResolveHome(root);
        var data=Path.Combine(home,"easyui-webview");
        using var timeout=new CancellationTokenSource(TimeSpan.FromSeconds(25));
        var environment=await CoreWebView2Environment.CreateAsync(userDataFolder:data).WaitAsync(timeout.Token);
        await View.EnsureCoreWebView2Async(environment).WaitAsync(timeout.Token);
        var core=View.CoreWebView2;
        core.Settings.AreHostObjectsAllowed=false;
        core.Settings.AreDevToolsEnabled=false;
        core.Settings.AreDefaultContextMenusEnabled=false;
        core.Settings.AreBrowserAcceleratorKeysEnabled=false;
        core.Settings.IsStatusBarEnabled=false;
        core.Settings.IsGeneralAutofillEnabled=false;
        core.Settings.IsPasswordAutosaveEnabled=false;
        core.SetVirtualHostNameToFolderMapping(Entry.Host,folder,CoreWebView2HostResourceAccessKind.Deny);
        core.NavigationStarting+=(_,eventArgs)=>eventArgs.Cancel=eventArgs.Uri!=Entry.AbsoluteUri;
        core.FrameNavigationStarting+=(_,eventArgs)=>eventArgs.Cancel=true;
        core.NewWindowRequested+=(_,eventArgs)=>eventArgs.Handled=true;
        core.PermissionRequested+=(_,eventArgs)=>eventArgs.State=CoreWebView2PermissionState.Deny;
        core.DownloadStarting+=(_,eventArgs)=>eventArgs.Cancel=true;
        core.AddWebResourceRequestedFilter("*",CoreWebView2WebResourceContext.All,CoreWebView2WebResourceRequestSourceKinds.All);
        core.WebResourceRequested+=(_,eventArgs)=>
        {
            if(!LocalResource(eventArgs.Request.Uri))
                eventArgs.Response=environment.CreateWebResourceResponse(null,403,"Forbidden","");
        };
        core.WebMessageReceived+=Receive;
        var loaded = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        void Navigated(object? sender,CoreWebView2NavigationCompletedEventArgs args)
        {
            if(args.IsSuccess) loaded.TrySetResult();
            else loaded.TrySetException(new InvalidOperationException("本地页面加载失败。"));
        }
        core.NavigationCompleted+=Navigated;
        try
        {
            core.Navigate(Entry.AbsoluteUri);
            await loaded.Task.WaitAsync(timeout.Token);
        }
        finally {core.NavigationCompleted-=Navigated;}
        var until=DateTime.UtcNow.AddSeconds(8);
        while(!connected && DateTime.UtcNow<until) await Task.Delay(50,timeout.Token);
        if(!connected) throw new InvalidOperationException("EasyUI 未完成启动。");
    }

    private static bool LocalResource(string address)
    {
        if(!Uri.TryCreate(address,UriKind.Absolute,out var uri)||uri.Scheme!=Entry.Scheme||uri.Host!=Entry.Host||!uri.IsDefaultPort||uri.UserInfo.Length>0) return false;
        return uri.AbsolutePath==Entry.AbsolutePath||uri.AbsolutePath.StartsWith("/assets/",StringComparison.Ordinal);
    }

    private void SendState()
    {
        if(disposed||!connected||!dirty) return;
        dirty=false;
        var selected=vm.SelectedTask;
        var snapshot=new
        {
            vm.Ready,vm.AssetsReady,vm.ServiceState,vm.SyncState,vm.Notice,vm.AssetsState,vm.AssetsProgress,vm.EffectivePolicy,vm.VersionDescription,
            vm.CanSubmit,vm.ImportBusy,vm.SubmitLabel,vm.BatchSummary,vm.LanguageSummary,vm.WorkSaveDestination,
            vm.Pages,vm.AllPages,vm.Dual,vm.Mono,vm.AutoTerms,vm.SaveDirectory,vm.TaskDirectory,vm.UseSourceDirectory,
            source=vm.SourceLanguage?.Code,target=vm.TargetLanguage?.Code,vm.Languages,targets=vm.TargetLanguages,
            vm.ChannelGuides,vm.ActiveChannelId,vm.Channels,selectedChannel=vm.SelectedChannel?.Id,vm.ActiveChannelName,vm.ActiveModel,vm.ChannelName,vm.ChannelState,
            vm.Service,vm.Services,vm.BaseUrl,vm.Model,vm.DetectedModels,vm.ApiKeyState,vm.ClearChannelKey,keyReset,
            vm.Qps,vm.Tiers,tier=vm.Tier?.Code,vm.AutoCheckUpdates,vm.UpdateState,vm.CanDownloadUpdate,vm.CanInstallUpdate,
            dark=ApplicationThemeManager.GetAppTheme()==ApplicationTheme.Dark,
            reduceMotion=vm.Appearance.ReduceMotion||!SystemParameters.ClientAreaAnimation,
            theme=vm.Appearance.ThemeChoice?.Code,themes=vm.Appearance.Themes,
            files=vm.Files.Select(x=>new {x.Id,x.Filename,x.Pages,x.Bytes}), selectedFile=vm.SelectedFile?.Id,
            tasks=vm.Store.Tasks.OrderBy(x=>x.Terminal).Select(TaskData),selectedTask=selected?.Id,vm.Store.Summary,
            moreHistory=vm.Store.HistoryCursor!=null,vm.ExportDirectory,vm.ExportDestination,vm.ExportToSource,
            vm.ExportDual,vm.ExportMono,vm.ExportGlossary,vm.HasSourceDirectory,vm.HasDualOutput,vm.HasMonoOutput,vm.HasGlossaryOutput,
            canExport=vm.ExportCommand.CanExecute(null),canCancel=vm.CancelCommand.CanExecute(null),canRetry=vm.RetryCommand.CanExecute(null),
            vm.DataDirectory,vm.GlossaryRows
        };
        var message=JsonSerializer.Serialize(new {type="state",data=snapshot},Json);
        if(message==previousSnapshot) return;
        previousSnapshot=message;
        View.CoreWebView2.PostWebMessageAsJson(message);
    }

    private static object TaskData(TaskRow task)=>new
    {
        task.Id,task.Filename,task.Status,task.Phase,task.StatusLabel,task.Stage,task.Error,task.Progress,task.Terminal,
        task.ArticleKey,task.ArticleTitle,task.CreatedLabel,task.ChannelName,task.Languages,task.Kinds,task.SavedFiles
    };

    private void ScheduleState()
    {
        dirty=true;
        if(active&&!pump.IsEnabled) pump.Start();
    }

    private void Invalidate(object? sender,PropertyChangedEventArgs args)=>ScheduleState();
    private void InvalidateCollection(object? sender,NotifyCollectionChangedEventArgs args)=>ScheduleState();
    private void ResetKey(){keyReset++;ScheduleState();}

    private async void Receive(object? sender,CoreWebView2WebMessageReceivedEventArgs args)
    {
        if(disposed||args.Source!=Entry.AbsoluteUri) return;
        int id=0;
        try
        {
            var raw=args.WebMessageAsJson;
            if(raw.Length>50000) return;
            using var document=JsonDocument.Parse(raw);
            var request=document.RootElement;
            var action=request.GetProperty("action").GetString();
            if(action=="ready"){connected=true;previousSnapshot=null;dirty=true;SendState();return;}
            id=request.GetProperty("id").GetInt32();
            if(id<=0) return;
            if(!connected||!active) throw new InvalidOperationException("EasyUI 工作台当前未激活。");
            var payload=request.TryGetProperty("data",out var data)?data:default;
            var result=await Dispatch(action,payload,args);
            if(!disposed) {SendState();Reply(id,true,result);}
        }
        catch(Exception exception) when(!disposed)
        {
            if(id>0) Reply(id,false,exception is InvalidOperationException?exception.Message:"操作未完成，请检查输入后重试。");
        }
        catch(Exception) when(disposed) { }
    }

    private void Reply(int id,bool ok,object? data)=>View.CoreWebView2.PostWebMessageAsJson(JsonSerializer.Serialize(new {type="reply",id,ok,data},Json));

    private async Task<object?> Dispatch(string? action,JsonElement data,CoreWebView2WebMessageReceivedEventArgs message)
    {
        switch(action)
        {
            case "modelCalls":
                return await vm.ReadCallsAsync(Text(data,"taskId",80),data.GetProperty("before").GetInt64(),data.GetProperty("failures").GetBoolean());
            case "field": SetField(Text(data,"field",40),data.GetProperty("value"));break;
            case "selectFile": vm.SelectedFile=vm.Files.FirstOrDefault(x=>x.Id==Text(data,"id",MaxDocumentIdLength));break;
            case "removeFile": vm.RemoveFileCommand.Execute(vm.Files.FirstOrDefault(x=>x.Id==Text(data,"id",MaxDocumentIdLength)));break;
            case "previewTask":
                var taskToPreview=vm.Store.Tasks.FirstOrDefault(x=>x.Id==Text(data,"id",80));
                if(taskToPreview==null) throw new InvalidOperationException("找不到要预览的任务。");
                vm.SelectedFile=null;
                vm.SelectedTask=taskToPreview;
                break;
            case "selectTask": vm.SelectedTask=vm.Store.Tasks.FirstOrDefault(x=>x.Id==Text(data,"id",80));break;
            case "taskAction":
                var taskId=Text(data,"id",80);
                var command=Text(data,"name",10) switch
                {
                    "cancel"=>vm.CancelCommand,
                    "retry"=>vm.RetryCommand,
                    _=>throw new InvalidOperationException("未知的任务操作。")
                };
                vm.SelectedTask=vm.Store.Tasks.FirstOrDefault(x=>x.Id==taskId)
                    ??throw new InvalidOperationException("该任务已不在当前队列中。");
                await Execute(command);
                break;
            case "discardCredential": vm.DiscardChannelCredentialDraft();break;
            case "selectChannel": vm.SelectedChannel=vm.Channels.FirstOrDefault(x=>x.Id==Text(data,"id",80));break;
            case "openFile": OpenSaved(Text(data,"task",80),data.GetProperty("index").GetInt32(),data.GetProperty("folder").GetBoolean());break;
            case "import":
                if(message.AdditionalObjects.Count!=1||message.AdditionalObjects[0] is not CoreWebView2File file)
                    throw new InvalidOperationException("请通过文件选择器或拖放导入本地 PDF。");
                return await ImportOne(file.Path);
            case "browsePdf":
                var picker=new OpenFileDialog{Title="选择待翻译 PDF",Filter="PDF 文档 (*.pdf)|*.pdf",Multiselect=true};
                if(picker.ShowDialog(window)==true) await vm.ImportAsync(picker.FileNames);
                break;
            case "browseGlossary":
                var glossary=new OpenFileDialog{Title="导入术语表",Filter="术语 CSV (*.csv)|*.csv"};
                if(glossary.ShowDialog(window)==true) await vm.ImportGlossaryAsync(glossary.FileName);
                break;
            case "folder":
                var target=Text(data,"target",20);
                if(target is not ("default" or "task" or "export")) throw new InvalidOperationException("未知的目录操作。");
                var folder=new OpenFolderDialog{Title="选择保存目录"};
                if(folder.ShowDialog(window)==true)
                {
                    if(target=="export"){vm.ExportDirectory=folder.FolderName;vm.ExportToSource=false;}
                    else if(target=="task") vm.TaskDirectory=folder.FolderName;
                    else {vm.SaveDirectory=folder.FolderName;vm.UseSourceDirectory=false;await Execute(vm.SaveDirectoryCommand);}
                }
                break;
            case "preview":
                var translated=data.GetProperty("output").GetBoolean();
                var identity=vm.SelectedFile?.Id ?? vm.SelectedTask?.Id;
                if(identity!=Text(data,"identity",MaxDocumentIdLength) || translated && (vm.SelectedFile!=null || vm.SelectedTask?.Status!="done"))
                    throw new InvalidOperationException("预览目标已变更。");
                preview?.Cancel();
                preview?.Dispose();
                preview=new CancellationTokenSource();
                var frame=await vm.PreviewAsync(Math.Clamp(data.GetProperty("page").GetInt32(),1,200000),translated,preview.Token);
                return frame==null?null:new {image="data:image/png;base64,"+Convert.ToBase64String(frame.Image),frame.Page,frame.Pages};
            case "loadGlossary": await vm.LoadGlossaryAsync();break;
            case "command": return await Command(Text(data,"name",40));
            default: throw new InvalidOperationException("未知的界面操作。");
        }
        return null;
    }

    private async Task<object> ImportOne(string path)
    {
        if(!Path.IsPathFullyQualified(path)||!path.EndsWith(".pdf",StringComparison.OrdinalIgnoreCase))
            throw new InvalidOperationException("仅支持本地 PDF 文件。");
        var previous=vm.Files.Select(x=>x.Id).ToHashSet();
        await vm.ImportAsync([path]);
        var imported=vm.Files.LastOrDefault(x=>!previous.Contains(x.Id));
        return imported!=null?new {imported.Id}:throw new InvalidOperationException(vm.Notice);
    }

    private void OpenSaved(string taskId,int index,bool directory)
    {
        var saved=vm.Store.Tasks.FirstOrDefault(x=>x.Id==taskId)?.SavedFiles;
        if(saved==null||index<0||index>=saved.Count||!File.Exists(saved[index].FullPath))
            throw new InvalidOperationException("文件已移动或尚未保存，请重新保存结果。");
        var path=saved[index].FullPath;
        if(!directory && Path.GetExtension(path).ToLowerInvariant() is ".pdf" or ".csv")
            Process.Start(new ProcessStartInfo(path){UseShellExecute=true});
        if(directory)
        {
            var info=new ProcessStartInfo("explorer.exe"){UseShellExecute=false};
            info.ArgumentList.Add("/select,"+path);
            Process.Start(info);
        }
    }

    private async Task<object?> Command(string name)
    {
        IAsyncRelayCommand? command=name switch
        {
            "submit"=>vm.SubmitCommand,"export"=>vm.ExportCommand,
            "saveSettings"=>vm.SaveGeneralSettingsCommand,"saveDirectory"=>vm.SaveDirectoryCommand,"saveChannel"=>vm.SaveChannelCommand,
            "activateChannel"=>vm.ActivateChannelCommand,"deleteChannel"=>vm.DeleteChannelCommand,"testChannel"=>vm.TestChannelCommand,
            "discoverModels"=>vm.DiscoverModelsCommand,"moreHistory"=>vm.MoreHistoryCommand,"clearHistory"=>vm.ClearHistoryCommand,
            "prepareAssets"=>vm.PrepareAssetsCommand,"cancelAssets"=>vm.CancelAssetsCommand,"restart"=>vm.RestartServiceCommand,
            "resume"=>vm.ResumePendingCommand,"checkUpdate"=>vm.CheckUpdateCommand,"downloadUpdate"=>vm.DownloadUpdateCommand,
            _=>null
        };
        if(command!=null)
        {
            var priorTaskCount=vm.Store.Tasks.Count;
            var exportTask=vm.SelectedTask;
            var priorFileCount=exportTask?.SavedFiles.Count??0;
            await Execute(command);
            return new {success=name switch
            {
                "submit"=>vm.Store.Tasks.Count>priorTaskCount && vm.Files.Count==0,
                "export"=>(exportTask?.SavedFiles.Count??0)>priorFileCount,
                "testChannel"=>vm.ChannelState.Contains("成功",StringComparison.Ordinal),
                "discoverModels"=>vm.ChannelState.StartsWith("已发现",StringComparison.Ordinal),
                "saveChannel"=>vm.ChannelState.StartsWith("已保存并使用",StringComparison.Ordinal),
                "saveSettings"=>vm.Notice.StartsWith("设置已保存",StringComparison.Ordinal),
                _=>true
            }};
        }
        switch(name)
        {
            case "newChannel":vm.NewChannelCommand.Execute(null);break;
            case "clearFiles":vm.ClearFilesCommand.Execute(null);break;
            case "defaultExport":vm.UseDefaultExportDirectoryCommand.Execute(null);break;
            case "dismissPending":vm.DismissPendingCommand.Execute(null);break;
            case "toggleTheme":vm.Appearance.ToggleThemeCommand.Execute(null);break;
            case "showNativeInterface":window.ShowNativeInterface();break;
            case "installUpdate":vm.InstallUpdateCommand.Execute(null);break;
            default:throw new InvalidOperationException("未知的界面命令。");
        }
        return null;
    }

    private static async Task Execute(IAsyncRelayCommand command)
    {
        if(!command.CanExecute(null)) throw new InvalidOperationException("当前无法执行此操作。");
        await command.ExecuteAsync(null);
    }

    private static string Text(JsonElement data,string name,int max)=>Bounded(data.GetProperty(name),max);
    private static string Bounded(JsonElement value,int max)
    {
        var text=value.GetString()??"";
        if(text.Length>max) throw new InvalidOperationException("输入长度超过限制。");
        return text;
    }

    private void SetField(string field,JsonElement value)
    {
        switch(field)
        {
            case "source":vm.SourceLanguage=vm.Languages.FirstOrDefault(x=>x.Code==Bounded(value,32));break;
            case "target":vm.TargetLanguage=vm.TargetLanguages.FirstOrDefault(x=>x.Code==Bounded(value,32));break;
            case "tier":vm.Tier=vm.Tiers.FirstOrDefault(x=>x.Code==Bounded(value,32));break;
            case "theme":vm.Appearance.ThemeChoice=vm.Appearance.Themes.FirstOrDefault(x=>x.Code==Bounded(value,32));break;
            case "allPages":vm.AllPages=value.GetBoolean();break;
            case "pages":vm.Pages=Bounded(value,4000);break;
            case "dual":vm.Dual=value.GetBoolean();break;
            case "mono":vm.Mono=value.GetBoolean();break;
            case "autoTerms":vm.AutoTerms=value.GetBoolean();break;
            case "useSourceDirectory":vm.UseSourceDirectory=value.GetBoolean();break;
            case "saveDirectory":vm.SaveDirectory=Bounded(value,32767);break;
            case "taskDirectory":vm.TaskDirectory=Bounded(value,32767);break;
            case "exportDirectory":vm.ExportDirectory=Bounded(value,32767);break;
            case "exportToSource":vm.ExportToSource=value.GetBoolean();break;
            case "exportDual":vm.ExportDual=value.GetBoolean();break;
            case "exportMono":vm.ExportMono=value.GetBoolean();break;
            case "exportGlossary":vm.ExportGlossary=value.GetBoolean();break;
            case "channelName":vm.ChannelName=Bounded(value,80);break;
            case "service":vm.Service=Bounded(value,100);break;
            case "model":vm.Model=Bounded(value,256);break;
            case "baseUrl":vm.BaseUrl=Bounded(value,4096);break;
            case "apiKey":vm.NewApiKey=Bounded(value,8192);break;
            case "clearChannelKey":vm.ClearChannelKey=value.GetBoolean();break;
            case "qps":vm.Qps=Bounded(value,8);break;
            case "reduceMotion":vm.Appearance.ReduceMotion=value.GetBoolean();break;
            case "autoCheckUpdates":vm.AutoCheckUpdates=value.GetBoolean();break;
            default:throw new InvalidOperationException("未知的界面字段。");
        }
    }

    public void Dispose()
    {
        if(disposed) return;
        disposed=true;
        vm.SettingsSaved-=ResetKey;
        vm.ChannelDraftReset-=ResetKey;
        vm.PropertyChanged-=Invalidate;
        vm.Store.PropertyChanged-=Invalidate;
        vm.Appearance.PropertyChanged-=Invalidate;
        vm.Channels.CollectionChanged-=InvalidateCollection;
        vm.DetectedModels.CollectionChanged-=InvalidateCollection;
        vm.Services.CollectionChanged-=InvalidateCollection;
        vm.GlossaryRows.CollectionChanged-=InvalidateCollection;
        SystemParameters.StaticPropertyChanged-=Invalidate;
        pump.Stop();
        preview?.Cancel();
        preview?.Dispose();
        if(View.CoreWebView2!=null) View.CoreWebView2.WebMessageReceived-=Receive;
        View.Dispose();
    }
}
