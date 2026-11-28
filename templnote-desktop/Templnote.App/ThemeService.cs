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

    public static readonly (string Key, string Name, Color LightStart, Color LightEnd, Color DarkStart, Color DarkEnd)[] GradientPresets =
    {
        ("ocean", "Ocean", Color.FromArgb(255, 168, 218, 255), Color.FromArgb(255, 196, 181, 253), Color.FromArgb(255, 15, 52, 96), Color.FromArgb(255, 44, 30, 82)),
        ("sunset", "Sunset", Color.FromArgb(255, 255, 196, 168), Color.FromArgb(255, 253, 164, 175), Color.FromArgb(255, 92, 34, 24), Color.FromArgb(255, 76, 29, 61)),
        ("forest", "Forest", Color.FromArgb(255, 167, 243, 208), Color.FromArgb(255, 186, 230, 253), Color.FromArgb(255, 16, 61, 46), Color.FromArgb(255, 18, 52, 74)),
        ("lavender", "Lavender", Color.FromArgb(255, 233, 213, 255), Color.FromArgb(255, 251, 207, 232), Color.FromArgb(255, 59, 29, 86), Color.FromArgb(255, 83, 25, 63)),
        ("aurora", "Aurora", Color.FromArgb(255, 153, 246, 228), Color.FromArgb(255, 221, 214, 254), Color.FromArgb(255, 17, 68, 65), Color.FromArgb(255, 49, 34, 92))
    };

    public static LinearGradientBrush? GetGradientBrush(string key, bool isDark)
    {
        if (string.IsNullOrEmpty(key)) return null;
        foreach (var preset in GradientPresets)
        {
            if (preset.Key != key) continue;
            var start = isDark ? preset.DarkStart : preset.LightStart;
            var end = isDark ? preset.DarkEnd : preset.LightEnd;
            return new LinearGradientBrush
            {
                StartPoint = new Windows.Foundation.Point(0, 0),
                EndPoint = new Windows.Foundation.Point(1, 1),
                GradientStops =
                {
                    new GradientStop { Color = start, Offset = 0.0 },
                    new GradientStop { Color = end, Offset = 1.0 }
                }
            };
        }
        return null;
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
