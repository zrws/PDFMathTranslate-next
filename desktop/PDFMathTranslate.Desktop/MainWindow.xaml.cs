using System.ComponentModel;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Data;
using FluentWindow = Wpf.Ui.Controls.FluentWindow;

namespace PDFMathTranslate.Desktop;

public partial class MainWindow : FluentWindow
{
    public WorkbenchViewModel ViewModel { get; } = new();
    private readonly SettingsPage settingsPage;
    private EasyUiSurface? easyUi;
    private bool usingEasyUi;
    internal double WindowReadyMs {get;private set;}
#if DEBUG
    internal bool AutomatedClose {get;set;}
#endif
    public MainWindow()
    {
        InitializeComponent(); DataContext=ViewModel;
        settingsPage=new SettingsPage(ViewModel);
        var pages=new Dictionary<Type,object> { [typeof(WorkbenchPage)]=new WorkbenchPage(ViewModel),[typeof(TasksPage)]=new TasksPage(ViewModel),[typeof(ResultsPage)]=new ResultsPage(ViewModel),[typeof(SettingsPage)]=settingsPage,[typeof(GlossaryPage)]=new GlossaryPage(ViewModel) };
        foreach(var page in pages.Values.Cast<Page>()) page.SetBinding(FrameworkElement.HeightProperty,new Binding(nameof(ActualHeight)){Source=Navigation,Mode=BindingMode.OneWay});
        Navigation.SetServiceProvider(new PageProvider(pages));
        Navigation.Navigating+=(_,_)=>{if(!usingEasyUi) ViewModel.DiscardChannelCredentialDraft();};
        Loaded+=async (_,_)=> {
            WindowReadyMs=(DateTime.UtcNow-System.Diagnostics.Process.GetCurrentProcess().StartTime.ToUniversalTime()).TotalMilliseconds;
            Navigation.Navigate(typeof(WorkbenchPage)); await ViewModel.InitializeAsync();
#if DEBUG
            var args=Environment.GetCommandLineArgs(); var index=Array.IndexOf(args,"--ui-test");
            if(index>=0 && index+1<args.Length)
            {
                await NativeUiVerification.RunAsync(this,ViewModel,args[index+1]);
                return;
            }
#endif
            await ShowEasyUiAsync();
        };
        Closing+=OnClosing;
    }
    internal void ShowPage(Type page)=>Navigation.Navigate(page);
    internal void ShowSettingsStorage(bool end)=>settingsPage.ScrollStorage(end);
    private async void SwitchInterface(object sender,RoutedEventArgs e)
    {
        if(usingEasyUi) ShowNativeInterface();
        else await ShowEasyUiAsync();
    }
    internal void ShowNativeInterface()
    {
        if(easyUi!=null) easyUi.IsActive=false;
        ViewModel.DiscardChannelCredentialDraft();
        usingEasyUi=false;
        EasyUiHost.Visibility=Visibility.Collapsed;
        Navigation.Visibility=NativeNotice.Visibility=NativeToolbar.Visibility=Visibility.Visible;
        InterfaceButton.Content="EasyUI 界面";
    }
    internal async Task<bool> ShowEasyUiAsync()
    {
        InterfaceButton.IsEnabled=false;
        try
        {
            ViewModel.DiscardChannelCredentialDraft();
            if(easyUi==null)
            {
                easyUi=new EasyUiSurface(this,ViewModel);
                EasyUiHost.Content=easyUi.View;
                EasyUiHost.Visibility=Visibility.Visible;
                await easyUi.InitializeAsync();
            }
            easyUi.IsActive=true;
            EasyUiHost.Visibility=Visibility.Visible;
            Navigation.Visibility=NativeNotice.Visibility=NativeToolbar.Visibility=Visibility.Collapsed;
            usingEasyUi=true;
            InterfaceButton.Content="原生界面";
            return true;
        }
        catch(Exception exception)
        {
            easyUi?.Dispose();easyUi=null;EasyUiHost.Content=null;
            ShowNativeInterface();
            ViewModel.Notice="EasyUI 界面暂不可用，已打开原生工作台。"+(exception is FileNotFoundException ? "请检查本地界面文件。" : "请检查 WebView2 运行时。");
            return false;
        }
        finally { InterfaceButton.IsEnabled=true; }
    }
#if DEBUG
    internal EasyUiSurface EasyUiForTest=>easyUi??throw new InvalidOperationException("EasyUI 未启动。");
#endif
    private void OnClosing(object? sender,CancelEventArgs e)
    {
#if DEBUG
        if(AutomatedClose){easyUi?.Dispose();ViewModel.Dispose();return;}
#endif
        if(ViewModel.Store.Tasks.Any(x=>!x.Terminal) && MessageBox.Show("仍有任务尚未完成。退出会中断翻译，是否退出？","退出 PDFMathTranslate",MessageBoxButton.YesNo,MessageBoxImage.Question)!=MessageBoxResult.Yes) { e.Cancel=true;return; }
        easyUi?.Dispose();ViewModel.Dispose();
    }
    private sealed class PageProvider(Dictionary<Type,object> pages) : IServiceProvider { public object? GetService(Type type)=>pages.GetValueOrDefault(type); }
}
