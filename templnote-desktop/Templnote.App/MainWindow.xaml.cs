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
    private const double ExpandedExplorerWidth = 190;
    private bool _navCollapsed;
    private bool _explorerCollapsed;
    private Storyboard? _navStoryboard;
    private Storyboard? _explorerStoryboard;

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
        _explorerCollapsed = !Templnote.Core.Preferences.Instance.ExpandExplorerOnLaunch;
        ApplyNavPaneState(animated: false);
        ApplyExplorerPaneState(animated: false);
        ExplorerTree.ItemsSource = App.ViewModel.ExplorerItems;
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
            UpdateGradient();
            _ = LoadNavToggleIconAsync();
            UpdateNavSelection(CurrentTag());
        };

        App.ViewModel.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName is nameof(MainViewModel.IsDirty)
                or nameof(MainViewModel.HasUnsavedChanges)
                or nameof(MainViewModel.CurrentTitle)
                or nameof(MainViewModel.CurrentRelativePath)
                or nameof(MainViewModel.LastSavedStatus))
            {
                UpdateTitle();
            }
        };
        if (AppWindow is not null) AppWindow.Closing += OnAppWindowClosing;
        foreach (var button in NavButtons)
        {
            button.GotFocus += OnNavGotFocus;
            button.LostFocus += OnNavLostFocus;
        }

        UpdateTitle();
        UpdateWallpaper();
        UpdateGradient();
        Templnote.Core.Preferences.Instance.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName == nameof(Templnote.Core.Preferences.WallpaperPath))
                DispatcherQueue.TryEnqueue(UpdateWallpaper);
            else if (e.PropertyName == nameof(Templnote.Core.Preferences.BackgroundGradient))
                DispatcherQueue.TryEnqueue(UpdateGradient);
        };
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

    private void ApplyExplorerPaneState(bool animated)
    {
        var target = _explorerCollapsed ? 0 : ExpandedExplorerWidth;
        var label = _explorerCollapsed ? "Expand file explorer" : "Collapse file explorer";
        AutomationProperties.SetName(ExplorerToggleButton, label);
        ToolTipService.SetToolTip(ExplorerToggleButton, label);

        _explorerStoryboard?.Stop();
        ExplorerPaneHost.IsHitTestVisible = !_explorerCollapsed;
        if (!animated)
        {
            ExplorerPaneHost.Width = target;
            return;
        }

        var animation = new DoubleAnimation
        {
            To = target,
            Duration = new Duration(TimeSpan.FromMilliseconds(220)),
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseInOut },
            EnableDependentAnimation = true
        };
        Storyboard.SetTarget(animation, ExplorerPaneHost);
        Storyboard.SetTargetProperty(animation, "Width");
        var storyboard = new Storyboard();
        storyboard.Children.Add(animation);
        storyboard.Completed += (_, _) => _explorerStoryboard = null;
        _explorerStoryboard = storyboard;
        storyboard.Begin();
    }

    private void OnToggleExplorerPane(object sender, RoutedEventArgs e)
    {
        _explorerCollapsed = !_explorerCollapsed;
        Templnote.Core.Preferences.Instance.ExpandExplorerOnLaunch = !_explorerCollapsed;
        ApplyExplorerPaneState(animated: true);
    }

    /// <summary>Load the bundled Fluent SVGs, recoloured to the current
    /// theme foreground so they match the caption buttons in light and dark.</summary>
    private async Task LoadNavToggleIconAsync()
    {
        var color = NavIconForeground();
        NavToggleIcon.Source = await LoadThemedSvgAsync("ic_fluent_panel_left_16_regular.svg", color);
        ExplorerToggleIcon.Source = await LoadThemedSvgAsync("ic_fluent_folder_open_16_regular.svg", color);
        var folderIcon = await LoadThemedSvgAsync("ic_fluent_folder_16_regular.svg", color);
        var fileIcon = await LoadThemedSvgAsync("ic_fluent_document_16_regular.svg", color);
        ExplorerNewFileIcon.Source = fileIcon;
        ExplorerNewFolderIcon.Source = folderIcon;
        App.ViewModel.SetExplorerIcons(folderIcon, fileIcon);
        HomeIcon.Source = await LoadThemedSvgAsync("ic_fluent_home_16_regular.svg", color);
        EditorIcon.Source = fileIcon;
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
        AppTitleBar.Background = new SolidColorBrush(transparent);
        bar.ButtonBackgroundColor = transparent;
        bar.ButtonInactiveBackgroundColor = transparent;
        var foreground = Application.Current.Resources.TryGetValue("TextFillColorPrimary", out var value) && value is Color color
            ? color
            : (Application.Current.RequestedTheme == ApplicationTheme.Light
                ? Microsoft.UI.Colors.Black : Microsoft.UI.Colors.White);

        bar.ButtonForegroundColor = foreground;
        bar.ButtonHoverForegroundColor = foreground;
        bar.ButtonPressedForegroundColor = foreground;
        bar.ButtonInactiveForegroundColor = foreground;
    }

    private void UpdateWallpaper()
    {
        var path = Templnote.Core.Preferences.Instance.WallpaperPath;
        if (!string.IsNullOrWhiteSpace(path) && File.Exists(path))
        {
            WallpaperImage.Source = new Microsoft.UI.Xaml.Media.Imaging.BitmapImage(new Uri(path))
            {
                CreateOptions = Microsoft.UI.Xaml.Media.Imaging.BitmapCreateOptions.IgnoreImageCache
            };
            WallpaperImage.Visibility = Visibility.Visible;
        }
        else
        {
            WallpaperImage.Source = null;
            WallpaperImage.Visibility = Visibility.Collapsed;
        }
    }

    private void UpdateGradient()
    {
        var key = Templnote.Core.Preferences.Instance.BackgroundGradient;
        var isDark = ContentFrame.ActualTheme == ElementTheme.Dark
            || (ContentFrame.ActualTheme == ElementTheme.Default && Application.Current.RequestedTheme == ApplicationTheme.Dark);
        var brush = ThemeService.GetGradientBrush(key, isDark);
        if (brush is not null)
        {
            GradientBackdrop.Background = brush;
            GradientBackdrop.Visibility = Visibility.Visible;
        }
        else
        {
            GradientBackdrop.Background = null;
            GradientBackdrop.Visibility = Visibility.Collapsed;
        }
    }

    private void UpdateTitle()
    {
        var name = App.ViewModel.CurrentTitle;
        var suffix = App.ViewModel.HasUnsavedChanges ? " •" : string.Empty;
        Title = string.IsNullOrEmpty(name) ? "Templnote" : $"Templnote — {name}{suffix}";

        var isEditor = ContentFrame.CurrentSourcePageType == typeof(EditorPage);
        var rel = App.ViewModel.CurrentRelativePath;
        if (isEditor && !string.IsNullOrEmpty(rel))
        {
            CaptionFileNameText.Text = rel + suffix;
            CaptionSavedStatusText.Text = App.ViewModel.LastSavedStatus;
            CaptionFileNameText.Visibility = Visibility.Visible;
            CaptionSavedStatusText.Visibility = string.IsNullOrEmpty(App.ViewModel.LastSavedStatus)
                ? Visibility.Collapsed
                : Visibility.Visible;
        }
        else
        {
            CaptionFileNameText.Visibility = Visibility.Collapsed;
            CaptionSavedStatusText.Visibility = Visibility.Collapsed;
        }
    }

    private void OnSaveAccelerator(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs args)
    {
        App.ViewModel.Save();
        args.Handled = true;
    }

    private void OnNewNoteAccelerator(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs args)
    {
        args.Handled = true;
        CreateNewFileInSelectedScope();
    }

    private void OnNewFolderAccelerator(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs args)
    {
        args.Handled = true;
        CreateNewFolderInline();
    }

    private void OnExplorerNewFileClick(object sender, RoutedEventArgs e)
        => CreateNewFileInSelectedScope();

    private void OnExplorerNewFolderClick(object sender, RoutedEventArgs e)
        => CreateNewFolderInline();

    private string? SelectedExplorerFolderPath()
    {
        if (ExplorerTree.SelectedItem is ExplorerItem selected)
        {
            if (selected.IsFolder) return selected.Path;
            if (!string.IsNullOrEmpty(selected.ParentFolderPath)) return selected.ParentFolderPath;
        }
        return null;
    }

    private void EnsureExplorerExpanded()
    {
        if (!_explorerCollapsed) return;
        _explorerCollapsed = false;
        Templnote.Core.Preferences.Instance.ExpandExplorerOnLaunch = true;
        ApplyExplorerPaneState(animated: true);
    }

    private static ExplorerItem? FindExplorerItemByPath(string path)
    {
        foreach (var item in App.ViewModel.ExplorerItems)
        {
            if (string.Equals(item.Path, path, StringComparison.OrdinalIgnoreCase))
                return item;
            foreach (var child in item.Children)
            {
                if (string.Equals(child.Path, path, StringComparison.OrdinalIgnoreCase))
                    return child;
            }
        }
        return null;
    }

    private void CreateNewFileInSelectedScope()
    {
        EnsureExplorerExpanded();
        var targetDirectory = SelectedExplorerFolderPath();
        var createdPath = App.ViewModel.CreateDocumentInExplorer(targetDirectory);
        if (createdPath is null) return;

        var createdItem = FindExplorerItemByPath(createdPath);
        if (createdItem is not null)
        {
            ExplorerTree.SelectedItem = createdItem;
            BeginRename(createdItem, openAfterRename: true);
        }
    }

    private void CreateNewFolderInline()
    {
        EnsureExplorerExpanded();
        var createdPath = App.ViewModel.CreateFolder("Untitled");
        if (createdPath is null) return;

        var createdItem = FindExplorerItemByPath(createdPath);
        if (createdItem is not null)
        {
            ExplorerTree.SelectedItem = createdItem;
            BeginRename(createdItem, openAfterRename: false);
        }
    }

    private void BeginRename(ExplorerItem item, bool openAfterRename)
    {
        item.EditName = item.Name;
        item.OpenAfterRename = openAfterRename;
        item.IsRenaming = true;

        DispatcherQueue.TryEnqueue(() =>
        {
            var container = ExplorerTree.ContainerFromItem(item) as DependencyObject;
            var box = container is null ? null : FindVisualChild<TextBox>(container);
            if (box is not null)
            {
                box.Focus(FocusState.Programmatic);
                box.SelectAll();
            }
        });
    }

    private static T? FindVisualChild<T>(DependencyObject root) where T : DependencyObject
    {
        var count = VisualTreeHelper.GetChildrenCount(root);
        for (var i = 0; i < count; i++)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            if (child is T match) return match;
            var nested = FindVisualChild<T>(child);
            if (nested is not null) return nested;
        }
        return null;
    }

    private void OnRenameBoxKeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (sender is not TextBox box || box.DataContext is not ExplorerItem item) return;
        if (e.Key == Windows.System.VirtualKey.Enter)
        {
            e.Handled = true;
            CommitRename(item);
        }
        else if (e.Key == Windows.System.VirtualKey.Escape)
        {
            e.Handled = true;
            CancelRename(item);
        }
    }

    private void OnRenameBoxLostFocus(object sender, RoutedEventArgs e)
    {
        if (sender is not TextBox box || box.DataContext is not ExplorerItem item) return;
        CommitRename(item);
    }

    private void CommitRename(ExplorerItem item)
    {
        if (!item.IsRenaming) return;
        item.IsRenaming = false;
        var openAfter = item.OpenAfterRename;
        item.OpenAfterRename = false;

        var newPath = App.ViewModel.RenameExplorerItem(item, item.EditName) ?? item.Path;
        var updatedItem = FindExplorerItemByPath(newPath);
        if (updatedItem is not null)
            ExplorerTree.SelectedItem = updatedItem;

        if (openAfter && !item.IsFolder && App.ViewModel.LoadDocument(newPath))
            Navigate(typeof(EditorPage), syncSelection: true);
    }

    private void CancelRename(ExplorerItem item)
    {
        if (!item.IsRenaming) return;
        item.IsRenaming = false;
        item.OpenAfterRename = false;
        item.EditName = item.Name;
        ExplorerTree.Focus(FocusState.Programmatic);
    }

    private void OnExplorerItemInvoked(TreeView sender, TreeViewItemInvokedEventArgs args)
    {
        if (args.InvokedItem is not ExplorerItem item || item.IsRenaming) return;
        ExplorerTree.SelectedItem = item;
        ActivateExplorerItem(item);
    }

    private void OnExplorerTreeKeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (ExplorerTree.SelectedItem is not ExplorerItem item || item.IsRenaming) return;
        if (e.Key is Windows.System.VirtualKey.Enter or Windows.System.VirtualKey.Space)
        {
            ActivateExplorerItem(item);
            e.Handled = true;
        }
        else if (e.Key == Windows.System.VirtualKey.F2)
        {
            BeginRename(item, openAfterRename: false);
            e.Handled = true;
        }
        else if (e.Key == Windows.System.VirtualKey.Delete)
        {
            _ = ConfirmAndDeleteExplorerItemAsync(item);
            e.Handled = true;
        }
    }

    private void ActivateExplorerItem(ExplorerItem item)
    {
        if (item.IsFolder)
        {
            item.IsExpanded = !item.IsExpanded;
            return;
        }

        if (App.ViewModel.LoadDocument(item.Path))
            Navigate(typeof(EditorPage), syncSelection: true);
    }

    private async Task ConfirmAndDeleteExplorerItemAsync(ExplorerItem item)
    {
        if (ContentFrame.XamlRoot is null) return;
        var kind = item.IsFolder ? "folder" : "file";
        var extra = item.IsFolder && item.Children.Count > 0
            ? $" and its {item.Children.Count} file(s)"
            : string.Empty;

        var dialog = new ContentDialog
        {
            Title = $"Delete {kind}?",
            Content = $"Delete “{item.Name}”{extra}? This cannot be undone.",
            PrimaryButtonText = "Delete",
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Close,
            XamlRoot = ContentFrame.XamlRoot
        };

        var result = await dialog.ShowAsync();
        if (result == ContentDialogResult.Primary)
            App.ViewModel.DeleteExplorerItem(item);
    }

    private bool _closeConfirmed;

    private void OnAppWindowClosing(AppWindow sender, AppWindowClosingEventArgs args)
    {
        if (_closeConfirmed || !App.ViewModel.HasAnyUnsavedChanges) return;
        args.Cancel = true;
        _ = ConfirmCloseAsync();
    }

    private async Task ConfirmCloseAsync()
    {
        var dialog = new ContentDialog
        {
            Title = "Unsaved changes",
            Content = "One or more open notes have changes that have not been saved.",
            PrimaryButtonText = "Save all",
            SecondaryButtonText = "Don't save",
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary,
            XamlRoot = ContentFrame.XamlRoot
        };
        var result = await dialog.ShowAsync();
        if (result == ContentDialogResult.Primary)
        {
            App.ViewModel.SaveAll();
            if (App.ViewModel.HasAnyUnsavedChanges)
            {
                App.ViewModel.Status = "Save failed — the note was not closed.";
                return;
            }
        }
        else if (result == ContentDialogResult.Secondary) App.ViewModel.DiscardAllChanges();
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
                UpdateTitle();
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
