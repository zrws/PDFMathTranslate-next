using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Data;
using System.Windows.Interop;
using System.Windows.Media;
using Wpf.Ui.Appearance;
using FluentWindow = Wpf.Ui.Controls.FluentWindow;

namespace PDFMathTranslate.Desktop;

public partial class MainWindow : FluentWindow
{
    public WorkbenchViewModel ViewModel { get; } = new();
    private readonly PageProvider pages;
    private EasyUiSurface? easyUi;
    private bool usingEasyUi;
    private const int WindowBorderColor = 34; // DWMWA_BORDER_COLOR
    private const uint NoWindowBorder = 0xFFFFFFFE;
    private const uint DefaultWindowBorder = 0xFFFFFFFF;
    private static readonly Brush EasyUiLightBackground = Brushes.WhiteSmoke;
    private static readonly Brush EasyUiDarkBackground = Brushes.Black;
    internal double WindowReadyMs {get;private set;}
#if DEBUG
    internal bool AutomatedClose {get;set;}
#endif
    public MainWindow()
    {
        InitializeComponent(); DataContext=ViewModel;
        pages=new PageProvider(this);
        Navigation.SetServiceProvider(pages);
        Navigation.Navigating+=(_,_)=>{if(!usingEasyUi) ViewModel.DiscardChannelCredentialDraft();};
        Loaded+=async (_,_)=> {
            WindowReadyMs=(DateTime.UtcNow-System.Diagnostics.Process.GetCurrentProcess().StartTime.ToUniversalTime()).TotalMilliseconds;
#if DEBUG
            var args=Environment.GetCommandLineArgs(); var index=Array.IndexOf(args,"--ui-test");
            if(index>=0 && index+1<args.Length)
            {
                Navigation.Navigate(typeof(WorkbenchPage));
                await ViewModel.InitializeAsync();
                await NativeUiVerification.RunAsync(this,ViewModel,args[index+1]);
                return;
            }
#endif
            var backend = ViewModel.InitializeAsync();
            await ShowEasyUiAsync();
            await backend;
        };
        Closing+=OnClosing;
    }
    internal void ShowPage(Type page)=>Navigation.Navigate(page);
    internal void ShowSettingsStorage(bool end)=>((SettingsPage)pages.GetService(typeof(SettingsPage))!).ScrollStorage(end);
    private async void SwitchInterface(object sender,RoutedEventArgs e)
    {
        await ShowEasyUiAsync();
    }
    internal void ShowNativeInterface()
    {
        if(easyUi!=null) easyUi.IsActive=false;
        ViewModel.DiscardChannelCredentialDraft();
        usingEasyUi=false;
        EasyUiHost.Visibility=Visibility.Collapsed;
        Navigation.Visibility=NativeNotice.Visibility=NativeToolbar.Visibility=Visibility.Visible;
        if (Navigation.SelectedItem is null) Navigation.Navigate(typeof(WorkbenchPage));
        ApplyWindowAppearance();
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
            ApplyWindowAppearance();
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
    protected override void OnSourceInitialized(EventArgs e)
    {
        base.OnSourceInitialized(e);
        ViewModel.Appearance.PropertyChanged+=OnAppearanceChanged;
    }

    protected override void OnClosed(EventArgs e)
    {
        ViewModel.Appearance.PropertyChanged-=OnAppearanceChanged;
        base.OnClosed(e);
    }

    private void OnAppearanceChanged(object? sender, PropertyChangedEventArgs e)
    {
        if(e.PropertyName==nameof(DesktopAppearance.ThemeAction)) ApplyWindowAppearance();
    }

    private void ApplyWindowAppearance()
    {
        WindowControls.Height=usingEasyUi?32:38;
        WindowControls.Title=usingEasyUi?string.Empty:Title;

        var minimal=usingEasyUi&&!SystemParameters.HighContrast;
        if(minimal)
            Background=ApplicationThemeManager.GetAppTheme()==ApplicationTheme.Dark?EasyUiDarkBackground:EasyUiLightBackground;
        else
            SetResourceReference(BackgroundProperty,"ApplicationBackgroundBrush");

        if(OperatingSystem.IsWindowsVersionAtLeast(10,0,22000))
        {
            var color=minimal?NoWindowBorder:DefaultWindowBorder;
            DwmSetWindowAttribute(new WindowInteropHelper(this).Handle,WindowBorderColor,in color,sizeof(uint));
        }
    }

    [DllImport("dwmapi.dll")]
    private static extern int DwmSetWindowAttribute(nint window,int attribute,in uint value,int size);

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
    private sealed class PageProvider(MainWindow window) : IServiceProvider
    {
        private readonly Dictionary<Type, Page> cache = [];
        public object? GetService(Type type)
        {
            if (cache.TryGetValue(type, out var cached)) return cached;
            var vm = window.ViewModel;
            Page? page = type == typeof(WorkbenchPage) ? new WorkbenchPage(vm)
                : type == typeof(TasksPage) ? new TasksPage(vm)
                : type == typeof(ResultsPage) ? new ResultsPage(vm)
                : type == typeof(SettingsPage) ? new SettingsPage(vm)
                : type == typeof(GlossaryPage) ? new GlossaryPage(vm) : null;
            if (page is null) return null;
            page.SetBinding(FrameworkElement.HeightProperty, new Binding(nameof(ActualHeight))
                { Source=window.Navigation, Mode=BindingMode.OneWay });
            cache.Add(type, page);
            return page;
        }
    }
}
