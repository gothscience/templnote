using System.Text;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Animation;
using Microsoft.UI.Xaml.Media.Imaging;
using Templnote.App.ViewModels;
using Templnote.App.Views;
using Windows.Storage;
using Windows.UI;

namespace Templnote.App;

public sealed partial class MainWindow : Window
{
    private const double ExpandedNavWidth = 48;
    private bool _navCollapsed;
    private Storyboard? _navStoryboard;

    public MainWindow()
    {
        InitializeComponent();
        if (AppWindow.Presenter is Microsoft.UI.Windowing.OverlappedPresenter presenter)
        {
            presenter.PreferredMinimumWidth = 1200;
            presenter.PreferredMinimumHeight = 800;
        }
        AppWindow.Resize(new Windows.Graphics.SizeInt32(1200, 800));
        var iconPath = Path.Combine(AppContext.BaseDirectory, "Assets", "logo", "logo.ico");
        if (File.Exists(iconPath))
            AppWindow.SetIcon(iconPath);
        _navCollapsed = Templnote.Core.Preferences.Instance.NavPaneCollapsed;
        ApplyNavPaneState(animated: false);
        _ = LoadNavToggleIconAsync();
        SystemBackdrop = new MicaBackdrop();

        // Remove the standard title bar; content extends into the caption area.
        ExtendsContentIntoTitleBar = true;
        SetTitleBar(AppTitleBar);
        Activated += OnWindowActivated;
        _uiSettings.ColorValuesChanged += OnSystemColorValuesChanged;
        UpdateCaptionButtons();

        ContentFrame.ActualThemeChanged += (_, _) =>
        {
            ThemeService.Apply(Templnote.Core.Preferences.Instance.Theme, App.ViewModel.ActiveThemes);
            UpdateCaptionButtons();
            _ = LoadNavToggleIconAsync();
            UpdateNavSelection(CurrentTag());
        };

        App.ViewModel.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName is nameof(MainViewModel.IsDirty) or nameof(MainViewModel.CurrentTitle))
                UpdateTitle();
        };
        if (AppWindow is not null) AppWindow.Closing += OnAppWindowClosing;
        foreach (var button in NavButtons)
        {
            button.GotFocus += OnNavGotFocus;
            button.LostFocus += OnNavLostFocus;
        }

        UpdateTitle();
        UpdateNavSelection("Home");
        Navigate(typeof(HomePage));
    }

    /// <summary>The caption-bar toggle is always present; only the rail's
    /// width and the control's accessible name change with the state.</summary>
    private void ApplyNavPaneState(bool animated)
    {
        var target = _navCollapsed ? 0 : ExpandedNavWidth;
        var label = _navCollapsed ? "Expand navigation" : "Collapse navigation";
        AutomationProperties.SetName(NavToggleButton, label);
        ToolTipService.SetToolTip(NavToggleButton, label);

        _navStoryboard?.Stop();
        NavPaneHost.IsHitTestVisible = !_navCollapsed;
        if (!animated)
        {
            NavPaneHost.Width = target;
            return;
        }

        var animation = new DoubleAnimation
        {
            To = target,
            Duration = new Duration(TimeSpan.FromMilliseconds(220)),
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseInOut },
            // Width is a dependent animation; WinUI ignores it without this.
            EnableDependentAnimation = true
        };
        Storyboard.SetTarget(animation, NavPaneHost);
        Storyboard.SetTargetProperty(animation, "Width");
        var storyboard = new Storyboard();
        storyboard.Children.Add(animation);
        storyboard.Completed += (_, _) => _navStoryboard = null;
        _navStoryboard = storyboard;
        storyboard.Begin();
    }

    private void OnToggleNavPane(object sender, RoutedEventArgs e)
    {
        _navCollapsed = !_navCollapsed;
        Templnote.Core.Preferences.Instance.NavPaneCollapsed = _navCollapsed;
        ApplyNavPaneState(animated: true);
    }

    /// <summary>Load the bundled Fluent SVGs, recoloured to the current
    /// theme foreground so they match the caption buttons in light and dark.</summary>
    private async Task LoadNavToggleIconAsync()
    {
        var color = NavIconForeground();
        NavToggleIcon.Source = await LoadThemedSvgAsync("ic_fluent_panel_left_16_regular.svg", color);
        HomeIcon.Source = await LoadThemedSvgAsync("ic_fluent_home_16_regular.svg", color);
        EditorIcon.Source = await LoadThemedSvgAsync("ic_fluent_document_16_regular.svg", color);
        SearchIcon.Source = await LoadThemedSvgAsync("ic_fluent_search_16_regular.svg", color);
        GraphIcon.Source = await LoadThemedSvgAsync("ic_fluent_flow_16_regular.svg", color);
        SettingsIcon.Source = await LoadThemedSvgAsync("ic_fluent_settings_16_regular.svg", color);
    }

    private static async Task<SvgImageSource?> LoadThemedSvgAsync(string fileName, Color color)
    {
        try
        {
            var path = Path.Combine(AppContext.BaseDirectory, "Assets", fileName);
            if (!File.Exists(path)) { Diagnostics.Error("Missing navigation icon: " + path); return null; }
            var svg = await File.ReadAllTextAsync(path);
            svg = svg.Replace("#212121", $"#{color.R:X2}{color.G:X2}{color.B:X2}", StringComparison.Ordinal);
            using var stream = new MemoryStream(Encoding.UTF8.GetBytes(svg));
            var source = new SvgImageSource { RasterizePixelWidth = 16, RasterizePixelHeight = 16 };
            await source.SetSourceAsync(stream.AsRandomAccessStream());
            return source;
        }
        catch (Exception ex)
        {
            Diagnostics.Error("Could not load navigation icon: " + fileName, ex);
            return null;
        }
    }

    private static Color NavIconForeground()
        => Application.Current.Resources.TryGetValue("TextFillColorPrimary", out var value) && value is Color color
            ? color
            : (Application.Current.RequestedTheme == ApplicationTheme.Light
                ? Microsoft.UI.Colors.Black : Microsoft.UI.Colors.White);

    private readonly Windows.UI.ViewManagement.UISettings _uiSettings = new();
    private bool _isWindowActive = true;

    private void OnWindowActivated(object sender, WindowActivatedEventArgs args)
    {
        _isWindowActive = args.WindowActivationState != WindowActivationState.Deactivated;
        UpdateCaptionButtons();
    }

    private void OnSystemColorValuesChanged(Windows.UI.ViewManagement.UISettings sender, object args)
    {
        DispatcherQueue.TryEnqueue(() =>
        {
            ThemeService.Apply(Templnote.Core.Preferences.Instance.Theme, App.ViewModel.ActiveThemes);
            UpdateCaptionButtons();
            _ = LoadNavToggleIconAsync();
            UpdateNavSelection(CurrentTag());
        });
    }

    /// <summary>Use the same adaptive foreground as the app's other icons for
    /// the minimize/maximize/close glyphs in the extended caption area.</summary>
    private void UpdateCaptionButtons()
    {
        if (AppWindow is null) return;
        var bar = AppWindow.TitleBar;
        var transparent = Color.FromArgb(0, 0, 0, 0);
        Color foreground;

        if (ThemeService.IsTitleBarAccentEnabled() && _isWindowActive)
        {
            var accent = ThemeService.GetWindowsAccentColor();
            AppTitleBar.Background = new SolidColorBrush(accent);
            bar.ButtonBackgroundColor = accent;
            bar.ButtonInactiveBackgroundColor = transparent;
            var luminance = (0.2126 * accent.R + 0.7152 * accent.G + 0.0722 * accent.B) / 255.0;
            foreground = luminance > 0.5 ? Microsoft.UI.Colors.Black : Microsoft.UI.Colors.White;
        }
        else
        {
            AppTitleBar.Background = new SolidColorBrush(transparent);
            bar.ButtonBackgroundColor = transparent;
            bar.ButtonInactiveBackgroundColor = transparent;
            foreground = Application.Current.Resources.TryGetValue("TextFillColorPrimary", out var value) && value is Color color
                ? color
                : (Application.Current.RequestedTheme == ApplicationTheme.Light
                    ? Microsoft.UI.Colors.Black : Microsoft.UI.Colors.White);
        }

        bar.ButtonForegroundColor = foreground;
        bar.ButtonHoverForegroundColor = foreground;
        bar.ButtonPressedForegroundColor = foreground;
        bar.ButtonInactiveForegroundColor = foreground;
    }

    private void UpdateTitle()
    {
        var name = App.ViewModel.CurrentTitle;
        var suffix = App.ViewModel.HasUnsavedChanges ? " •" : string.Empty;
        Title = string.IsNullOrEmpty(name) ? "Templnote" : $"Templnote — {name}{suffix}";
    }

    private void OnSaveAccelerator(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs args)
    {
        App.ViewModel.Save();
        args.Handled = true;
    }

    private void OnNewNoteAccelerator(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs args)
    {
        args.Handled = true;
        if (!App.ViewModel.NewDocument("Untitled")) return;
        Navigate(typeof(EditorPage), syncSelection: true);
    }

    private bool _closeConfirmed;

    private void OnAppWindowClosing(AppWindow sender, AppWindowClosingEventArgs args)
    {
        if (_closeConfirmed || !App.ViewModel.HasUnsavedChanges) return;
        args.Cancel = true;
        _ = ConfirmCloseAsync();
    }

    private async Task ConfirmCloseAsync()
    {
        var dialog = new ContentDialog
        {
            Title = "Unsaved changes",
            Content = $"“{App.ViewModel.CurrentTitle}” has changes that have not been saved.",
            PrimaryButtonText = "Save",
            SecondaryButtonText = "Don't save",
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary,
            XamlRoot = ContentFrame.XamlRoot
        };
        var result = await dialog.ShowAsync();
        if (result == ContentDialogResult.Primary)
        {
            App.ViewModel.Save();
            if (App.ViewModel.HasUnsavedChanges)
            {
                App.ViewModel.Status = "Save failed — the note was not closed.";
                return;
            }
        }
        else if (result == ContentDialogResult.Secondary) App.ViewModel.DiscardChanges();
        else return;

        _closeConfirmed = true;
        Close();
    }

    private static string TagFor(Type page) => page.Name switch
    {
        nameof(EditorPage) => "Editor",
        nameof(SearchPage) => "Search",
        nameof(GraphPage) => "Graph",
        nameof(SettingsPage) => "Settings",
        _ => "Home"
    };

    private static Type PageFor(string tag) => tag switch
    {
        "Editor" => typeof(EditorPage),
        "Search" => typeof(SearchPage),
        "Graph" => typeof(GraphPage),
        "Settings" => typeof(SettingsPage),
        _ => typeof(HomePage)
    };

    private string CurrentTag() => TagFor(ContentFrame.CurrentSourcePageType ?? typeof(HomePage));

    private IEnumerable<Button> NavButtons
        => NavList.Children.OfType<Button>().Append(SettingsButton);

    private Brush ActiveBrush
        => NavPane.Resources.TryGetValue("NavButtonActiveBrush", out var value) && value is Brush brush
            ? brush
            : new SolidColorBrush(Microsoft.UI.Colors.Transparent);

    private bool IsSelected(Button button)
        => string.Equals(button.Tag?.ToString(), CurrentTag(), StringComparison.Ordinal);

    private void OnNavGotFocus(object sender, RoutedEventArgs e)
    {
        if (sender is Button button && !IsSelected(button))
            button.Background = ActiveBrush;
    }

    private void OnNavLostFocus(object sender, RoutedEventArgs e)
    {
        if (sender is Button button && !IsSelected(button))
            button.Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent);
    }

    private void UpdateNavSelection(string tag)
    {
        // Only two colours: transparent normally, the active brush for hover,
        // focus, pressed and selected. The pill distinguishes selection.
        foreach (var button in NavButtons)
            button.Background = string.Equals(button.Tag?.ToString(), tag, StringComparison.Ordinal)
                ? ActiveBrush
                : new SolidColorBrush(Microsoft.UI.Colors.Transparent);

        foreach (var name in new[] { "Home", "Editor", "Search", "Graph", "Settings" })
            if (RootGrid.FindName(name + "Pill") is UIElement pill)
                pill.Visibility = string.Equals(name, tag, StringComparison.Ordinal)
                    ? Visibility.Visible : Visibility.Collapsed;
    }

    private void OnNavClicked(object sender, RoutedEventArgs e)
    {
        var tag = (sender as Button)?.Tag?.ToString() ?? "Home";
        UpdateNavSelection(tag);
        Navigate(PageFor(tag));
    }

    /// <summary>Navigate from a page while keeping the navigation pane in sync.</summary>
    public static void NavigateFromPage(Type page)
    {
        (App.CurrentWindow as MainWindow)?.Navigate(page, syncSelection: true);
    }

    private bool _navigating;
    private Type? _queuedPage;
    private bool _queuedSyncSelection;

    private void Navigate(Type page, bool syncSelection = false)
    {
        // Frame.Navigate is not reentrant; rapid clicks are coalesced.
        if (_navigating)
        {
            _queuedPage = page;
            _queuedSyncSelection = syncSelection;
            return;
        }
        if (ContentFrame.CurrentSourcePageType == page) return;

        _navigating = true;
        try
        {
            if (syncSelection) UpdateNavSelection(TagFor(page));
            Diagnostics.Info("Navigating to " + page.Name);
            try
            {
                ContentFrame.Navigate(page);
                Diagnostics.Info("Navigated to " + page.Name);
            }
            catch (Exception ex)
            {
                Diagnostics.Error("Navigation to " + page.Name + " failed", ex);
            }
        }
        finally
        {
            DispatcherQueue.TryEnqueue(() =>
            {
                _navigating = false;
                if (_queuedPage is not null)
                {
                    var next = _queuedPage;
                    var sync = _queuedSyncSelection;
                    _queuedPage = null;
                    Navigate(next, sync);
                }
            });
        }
    }
}
