using Microsoft.UI.Xaml;
using Templnote.App.ViewModels;

namespace Templnote.App;

public partial class App : Application
{
    private Window? _window;

    public static Window? CurrentWindow => (Application.Current as App)?._window;

    // Created lazily so App.xaml resources are loaded before the view model
    // applies theme overrides (a static initializer would run too early).
    private static readonly Lazy<MainViewModel> LazyViewModel = new(CreateViewModel);

    public static MainViewModel ViewModel => LazyViewModel.Value;

    private static MainViewModel CreateViewModel()
    {
        Diagnostics.Info("Creating view model");
        try { return new MainViewModel(); }
        catch (Exception ex) { Diagnostics.Error("ViewModel construction failed", ex); throw; }
    }

    public App()
    {
        InitializeComponent();
        UnhandledException += (_, e) => Diagnostics.Error("UnhandledException: " + e.Message, e.Exception);
        AppDomain.CurrentDomain.UnhandledException += (_, e)
            => Diagnostics.Error("AppDomain.UnhandledException: " + e.ExceptionObject);
        TaskScheduler.UnobservedTaskException += (_, e)
            => Diagnostics.Error("UnobservedTaskException: " + e.Exception.Message, e.Exception);
        Diagnostics.Info("App constructed");
    }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        Diagnostics.Info("OnLaunched");
        try
        {
            _window = new MainWindow();
            _window.Activate();
            Diagnostics.Info("Window activated");
        }
        catch (Exception ex)
        {
            Diagnostics.Error("Window activation failed", ex);
            throw;
        }
    }
}
