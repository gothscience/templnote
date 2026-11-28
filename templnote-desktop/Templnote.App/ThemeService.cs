using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Media;
using Templnote.Plugins;
using Windows.UI;

namespace Templnote.App;

public static class ThemeService
{
    private static readonly (string Key, string Resource)[] Palette =
    {
        ("background", "Templnote.Background"),
        ("surface", "Templnote.Surface"),
        ("text", "Templnote.Text"),
        ("accent", "Templnote.Accent")
    };

    private static readonly Dictionary<string, Brush?> Defaults = new(StringComparer.Ordinal);

    private static void CaptureDefaults()
    {
        // Only remember brushes that actually exist. If called before XAML is
        // loaded, retry on the next call instead of caching null and later
        // removing the real resources during Reset().
        foreach (var (_, resource) in Palette)
            Capture(resource);
        Capture("Templnote.AccentBrush");
    }

    private static void Capture(string resource)
    {
        if (Defaults.ContainsKey(resource)) return;
        if (Application.Current?.Resources.TryGetValue(resource, out var value) == true && value is Brush brush)
            Defaults[resource] = brush;
    }

    public static void Apply(string schemeKey, IEnumerable<ActiveTheme> themes)
    {
        CaptureDefaults();
        if (string.IsNullOrEmpty(schemeKey))
        {
            Reset();
            return;
        }
        var theme = themes.FirstOrDefault(t => t.SchemeKey == schemeKey);
        if (theme is null)
        {
            Reset();
            return;
        }
        var palette = Application.Current.RequestedTheme == ApplicationTheme.Light ? theme.Light : theme.Dark;
        foreach (var (key, resource) in Palette)
        {
            if (!palette.TryGetValue(key, out var value) || !TryParse(value, out var color)) continue;
            var brush = new SolidColorBrush(color);
            Application.Current.Resources[resource] = brush;
            if (resource == "Templnote.Accent")
                Application.Current.Resources["Templnote.AccentBrush"] = brush;
        }
    }

    public static bool IsTitleBarAccentEnabled()
    {
        try
        {
            using var key = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\DWM");
            return key?.GetValue("ColorPrevalence") is int value && value == 1;
        }
        catch
        {
            return false;
        }
    }

    public static Color GetWindowsAccentColor()
    {
        var uiSettings = new Windows.UI.ViewManagement.UISettings();
        return uiSettings.GetColorValue(Windows.UI.ViewManagement.UIColorType.Accent);
    }

    public static void Reset()
    {
        CaptureDefaults();
        foreach (var pair in Defaults)
        {
            if (pair.Value is null) Application.Current.Resources.Remove(pair.Key);
            else Application.Current.Resources[pair.Key] = pair.Value;
        }
        var accentBrush = new SolidColorBrush(GetWindowsAccentColor());
        Application.Current.Resources["Templnote.Accent"] = accentBrush;
        Application.Current.Resources["Templnote.AccentBrush"] = accentBrush;
    }

    private static bool TryParse(string value, out Color color)
    {
        color = default;
        var text = value.TrimStart('#');
        if (text.Length == 6 && byte.TryParse(text[..2], System.Globalization.NumberStyles.HexNumber, null, out var r)
            && byte.TryParse(text[2..4], System.Globalization.NumberStyles.HexNumber, null, out var g)
            && byte.TryParse(text[4..6], System.Globalization.NumberStyles.HexNumber, null, out var b))
        {
            color = Color.FromArgb(255, r, g, b);
            return true;
        }
        return false;
    }
}
