using Templnote.App.Gpu;
using Templnote.Core;

namespace Templnote.App.Ui;

public sealed class ThemePalette
{
    public bool IsDark { get; init; }
    public GpuColor WindowBackground { get; init; }
    public GpuColor SurfaceBackground { get; init; }
    public GpuColor TabActiveBackground { get; init; }
    public GpuColor HoverBackground { get; init; }
    public GpuColor Border { get; init; }
    public GpuColor TextPrimary { get; init; }
    public GpuColor TextSecondary { get; init; }
    public GpuColor TextMuted { get; init; }
    public GpuColor Accent { get; init; }
    public GpuColor SelectionTint { get; init; }
    public GpuColor CodeBackground { get; init; }
    public GpuColor CalloutBackground { get; init; }
    public GpuColor NeuHighlight { get; init; }
    public GpuColor NeuShadow { get; init; }

    public static readonly (string Key, string Name, GpuColor LightStart, GpuColor LightEnd, GpuColor DarkStart, GpuColor DarkEnd)[] GradientPresets =
    {
        ("ocean", "Ocean", GpuColor.FromHex(0xA8DAFF, 0.35f), GpuColor.FromHex(0xC4B5FD, 0.35f), GpuColor.FromHex(0x0F3460, 0.45f), GpuColor.FromHex(0x2C1E52, 0.45f)),
        ("sunset", "Sunset", GpuColor.FromHex(0xFFC4A8, 0.35f), GpuColor.FromHex(0xFDA4AF, 0.35f), GpuColor.FromHex(0x5C2218, 0.45f), GpuColor.FromHex(0x4C1D3D, 0.45f)),
        ("forest", "Forest", GpuColor.FromHex(0xA7F3D0, 0.35f), GpuColor.FromHex(0xBAE6FD, 0.35f), GpuColor.FromHex(0x103D2E, 0.45f), GpuColor.FromHex(0x12344A, 0.45f)),
        ("lavender", "Lavender", GpuColor.FromHex(0xE9D5FF, 0.35f), GpuColor.FromHex(0xFBCFE8, 0.35f), GpuColor.FromHex(0x3B1D56, 0.45f), GpuColor.FromHex(0x53193F, 0.45f)),
        ("aurora", "Aurora", GpuColor.FromHex(0x99F6E4, 0.35f), GpuColor.FromHex(0xDDD6FE, 0.35f), GpuColor.FromHex(0x114441, 0.45f), GpuColor.FromHex(0x31225C, 0.45f))
    };

    public (GpuColor Start, GpuColor End)? GetActiveGradient()
    {
        var key = Preferences.Instance.BackgroundGradient;
        if (string.IsNullOrEmpty(key)) return null;
        foreach (var p in GradientPresets)
        {
            if (p.Key == key)
                return IsDark ? (p.DarkStart, p.DarkEnd) : (p.LightStart, p.LightEnd);
        }
        return null;
    }

    public static ThemePalette Dark { get; } = new()
    {
        IsDark = true,
        WindowBackground = new GpuColor(0f, 0f, 0f, 0f),
        SurfaceBackground = GpuColor.FromHex(0x1E1E24, 0.95f),
        TabActiveBackground = GpuColor.FromHex(0x26262E, 0.97f),
        HoverBackground = GpuColor.FromHex(0x2E2E38, 0.95f),
        Border = GpuColor.FromHex(0x32323E, 1f),
        TextPrimary = GpuColor.FromHex(0xE4E4E7, 1f),
        TextSecondary = GpuColor.FromHex(0xA1A1AA, 1f),
        TextMuted = GpuColor.FromHex(0x71717A, 1f),
        Accent = GpuColor.FromHex(0x7AA2F7, 1f),
        SelectionTint = GpuColor.FromHex(0x7AA2F7, 0.30f),
        CodeBackground = GpuColor.FromHex(0x141418, 0.98f),
        CalloutBackground = GpuColor.FromHex(0x252530, 0.95f),
        NeuHighlight = GpuColor.FromHex(0xFFFFFF, 0.08f),
        NeuShadow = GpuColor.FromHex(0x000000, 0.45f)
    };

    public static ThemePalette Light { get; } = new()
    {
        IsDark = false,
        WindowBackground = new GpuColor(0f, 0f, 0f, 0f),
        SurfaceBackground = GpuColor.FromHex(0xF4F5F7, 0.95f),
        TabActiveBackground = GpuColor.FromHex(0xFFFFFF, 0.98f),
        HoverBackground = GpuColor.FromHex(0xE6E8EC, 0.95f),
        Border = GpuColor.FromHex(0xDCDFE6, 1f),
        TextPrimary = GpuColor.FromHex(0x18181B, 1f),
        TextSecondary = GpuColor.FromHex(0x52525B, 1f),
        TextMuted = GpuColor.FromHex(0xA1A1AA, 1f),
        Accent = GpuColor.FromHex(0x2563EB, 1f),
        SelectionTint = GpuColor.FromHex(0x2563EB, 0.25f),
        CodeBackground = GpuColor.FromHex(0xECEEF2, 0.98f),
        CalloutBackground = GpuColor.FromHex(0xEEF2F7, 0.95f),
        NeuHighlight = GpuColor.FromHex(0xFFFFFF, 0.85f),
        NeuShadow = GpuColor.FromHex(0x94A3B8, 0.35f)
    };

    public static bool IsSystemDark()
    {
        try
        {
            using var key = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(
                @"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
            if (key?.GetValue("AppsUseLightTheme") is int v)
                return v == 0;
        }
        catch { }
        return true;
    }

    public static ThemePalette Current => Preferences.Instance.Theme switch
    {
        "Light" => Light,
        "Dark" => Dark,
        _ => IsSystemDark() ? Dark : Light
    };
}
