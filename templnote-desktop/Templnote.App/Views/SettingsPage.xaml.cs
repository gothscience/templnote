using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Navigation;
using Templnote.App.ViewModels;

namespace Templnote.App.Views;

public sealed partial class SettingsPage : Page
{
    public MainViewModel ViewModel => App.ViewModel;
    private bool _ready;
    private bool _settingPreferences;
    private string _activeSection = "Appearance";

    public SettingsPage()
    {
        InitializeComponent();
        DataContext = ViewModel;
        ThemeBox.Items.Add("Default");
        foreach (var theme in ViewModel.PluginManager.ActiveThemes)
            ThemeBox.Items.Add(theme.SchemeKey);
        ThemeBox.SelectedItem = string.IsNullOrEmpty(ViewModel.Preferences.Theme)
            ? "Default" : ViewModel.Preferences.Theme;
        ThemeBox.SelectionChanged += OnThemeSelectionChanged;

        ViewModel.PluginManager.ActiveThemesChanged += OnThemesChanged;

        _settingPreferences = true;
        SansFontBox.Text = ViewModel.Preferences.SansFont;
        SerifFontBox.Text = ViewModel.Preferences.SerifFont;
        CodeFontBox.Text = ViewModel.Preferences.CodeFont;
        WidthBox.SelectedItem = WidthBox.Items.OfType<ComboBoxItem>()
            .FirstOrDefault(i => i.Tag?.ToString() == ViewModel.Preferences.LineWidth);
        ColumnsBox.Value = ViewModel.Preferences.ColumnCount;
        RestoreSwitch.IsOn = ViewModel.Preferences.RestoreLastSession;
        DebugBordersSwitch.IsOn = ViewModel.Preferences.ShowBlockDebugBorders;
        _settingPreferences = false;

        ApplySectionAndFilter();
        Loaded += (_, _) => _ready = true;
    }

    private void OnThemesChanged()
    {
        foreach (var theme in ViewModel.PluginManager.ActiveThemes)
            if (!ThemeBox.Items.Contains(theme.SchemeKey)) ThemeBox.Items.Add(theme.SchemeKey);
    }

    protected override void OnNavigatedFrom(NavigationEventArgs e)
    {
        ViewModel.PluginManager.ActiveThemesChanged -= OnThemesChanged;
        base.OnNavigatedFrom(e);
    }

    private void OnBackToAppClicked(object sender, RoutedEventArgs e)
    {
        if (Frame.CanGoBack)
        {
            Frame.GoBack();
        }
        else
        {
            Frame.Navigate(typeof(EditorPage));
        }
    }

    private void OnSectionNavClicked(object sender, RoutedEventArgs e)
    {
        if (sender is not Button btn || btn.Tag is not string section) return;
        _activeSection = section;
        if (!string.IsNullOrEmpty(SearchBox.Text))
            SearchBox.Text = string.Empty;
        ApplySectionAndFilter();
    }

    private void OnSearchChanged(object sender, TextChangedEventArgs e)
    {
        ApplySectionAndFilter();
    }

    private void ApplySectionAndFilter()
    {
        var query = SearchBox.Text?.Trim() ?? string.Empty;
        var isSearching = query.Length > 0;

        var activeBrush = Application.Current.Resources.TryGetValue("SubtleFillColorSecondaryBrush", out var b) && b is Brush brush
            ? brush
            : new SolidColorBrush(Microsoft.UI.Colors.Transparent);
        var transparent = new SolidColorBrush(Microsoft.UI.Colors.Transparent);

        PreferencesNavButton.Background = !isSearching && _activeSection == "Preferences" ? activeBrush : transparent;
        AppearanceNavButton.Background = !isSearching && _activeSection == "Appearance" ? activeBrush : transparent;

        if (isSearching)
        {
            SectionTitle.Text = "Search results";
            SectionSubtitle.Text = $"Showing settings matching \"{query}\"";
        }
        else if (_activeSection == "Preferences")
        {
            SectionTitle.Text = "Preferences";
            SectionSubtitle.Text = "Manage editor and session behavior";
        }
        else
        {
            SectionTitle.Text = "Appearance";
            SectionSubtitle.Text = "Customize theme and fonts";
        }

        bool Matches(string text) => !isSearching || text.Contains(query, StringComparison.OrdinalIgnoreCase);

        var showTheme = (isSearching || _activeSection == "Appearance") && Matches("Theme Customize how Templnote is themed");
        var showSansFont = (isSearching || _activeSection == "Appearance") && Matches("Sans font Customize the sans-serif font used in the editor Geist");
        var showSerifFont = (isSearching || _activeSection == "Appearance") && Matches("Serif font Customize the serif font used in the editor Merriweather");
        var showCodeFont = (isSearching || _activeSection == "Appearance") && Matches("Code font Customize the font used in code blocks Cascadia Code");
        var showLineWidth = (isSearching || _activeSection == "Appearance") && Matches("Line width Choose between narrow or wide reading width");
        var showColumns = (isSearching || _activeSection == "Appearance") && Matches("Columns Number of columns in multi-column layout");
        var showRestore = (isSearching || _activeSection == "Preferences") && Matches("Restore last document Automatically reopen your last document on startup");
        var showDebug = (isSearching || _activeSection == "Preferences") && Matches("Show block borders and heights debug Display visual debug borders around editor blocks");

        var rows = new (FrameworkElement Row, FrameworkElement? Divider, bool Visible)[]
        {
            (RowTheme, DividerTheme, showTheme),
            (RowSansFont, DividerSansFont, showSansFont),
            (RowSerifFont, DividerSerifFont, showSerifFont),
            (RowCodeFont, DividerCodeFont, showCodeFont),
            (RowLineWidth, DividerLineWidth, showLineWidth),
            (RowColumns, null, showColumns),
            (RowRestore, DividerRestore, showRestore),
            (RowDebugBorders, null, showDebug)
        };

        // Show each visible row, and show a divider after it only if another visible row follows.
        for (var i = 0; i < rows.Length; i++)
        {
            rows[i].Row.Visibility = rows[i].Visible ? Visibility.Visible : Visibility.Collapsed;
            if (rows[i].Divider is { } divider)
            {
                var hasFollowingVisible = false;
                for (var j = i + 1; j < rows.Length; j++)
                {
                    if (rows[j].Visible)
                    {
                        hasFollowingVisible = true;
                        break;
                    }
                }
                divider.Visibility = rows[i].Visible && hasFollowingVisible ? Visibility.Visible : Visibility.Collapsed;
            }
        }
    }

    private void OnSansFontChanged(object sender, TextChangedEventArgs e)
    {
        if (_settingPreferences) return;
        ViewModel.Preferences.SansFont = SansFontBox.Text;
    }

    private void OnSerifFontChanged(object sender, TextChangedEventArgs e)
    {
        if (_settingPreferences) return;
        ViewModel.Preferences.SerifFont = SerifFontBox.Text;
    }

    private void OnCodeFontChanged(object sender, TextChangedEventArgs e)
    {
        if (_settingPreferences) return;
        ViewModel.Preferences.CodeFont = CodeFontBox.Text;
    }

    private void OnLineWidthChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_settingPreferences || sender is not ComboBox combo ||
            combo.SelectedItem is not ComboBoxItem item) return;
        ViewModel.Preferences.LineWidth = item.Tag?.ToString() ?? "Narrow";
    }

    private void OnColumnCountChanged(NumberBox sender, NumberBoxValueChangedEventArgs args)
    {
        if (_settingPreferences || double.IsNaN(args.NewValue)) return;
        ViewModel.Preferences.ColumnCount = (int)args.NewValue;
    }

    private void OnRestoreToggled(object sender, RoutedEventArgs e)
    {
        if (_settingPreferences) return;
        ViewModel.Preferences.RestoreLastSession = RestoreSwitch.IsOn;
    }

    private void OnDebugBordersToggled(object sender, RoutedEventArgs e)
    {
        if (_settingPreferences) return;
        ViewModel.Preferences.ShowBlockDebugBorders = DebugBordersSwitch.IsOn;
    }

    private void OnThemeSelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        // A ComboBox can raise SelectionChanged while the visual tree is still
        // being measured. Mutating Application.Resources there is a reentrant
        // layout change and crashes WinUI, so wait until the page is loaded and
        // then hop onto the dispatcher.
        if (!_ready || ThemeBox.SelectedItem is not string scheme) return;
        DispatcherQueue.TryEnqueue(() =>
        {
            var key = scheme == "Default" ? string.Empty : scheme;
            ViewModel.Preferences.Theme = key; // triggers MainViewModel's theme refresh
            ViewModel.Status = "Theme: " + scheme;
        });
    }
}
