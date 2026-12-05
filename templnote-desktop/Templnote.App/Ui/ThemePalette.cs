using Templnote.App.Gpu;
using Templnote.Core;

namespace Templnote.App.Ui;

public sealed class ThemePalette
{
    public bool IsDark { get; init; }
    public GpuColor WindowBackground { get; init; }
    public GpuColor SurfaceBackground { get; init; }

    /// <summary>
    /// Returns the page-level surface background with the user's configured opacity.
    /// </summary>
    public GpuColor GetPageSurfaceBackground(float opacity)
    {
        var baseColor = IsDark ? GpuColor.FromHex(0x09090D, 1f) : SurfaceBackground;
        return new GpuColor(baseColor.R, baseColor.G, baseColor.B, Math.Clamp(opacity, 0f, 1f));
    }

    /// <summary>
    /// Returns the major color from the active gradient, or the default theme accent.
    /// </summary>
    public GpuColor GetAccentColor() =>
        GetActiveGradient() is { } grad
            ? new GpuColor(grad.Start.R, grad.Start.G, grad.Start.B, 1f)
            : Accent;

    /// <summary>
    /// Subtly tints a UI element color toward the active background gradient, if one is selected.
    /// </summary>
    public GpuColor GetGradientTint(GpuColor baseColor, float strength = 0.38f)
    {
        if (GetActiveGradient() is not { } grad)
            return baseColor;

        float tr = grad.Start.R + (grad.End.R - grad.Start.R) * 0.35f;
        float tg = grad.Start.G + (grad.End.G - grad.Start.G) * 0.35f;
        float tb = grad.Start.B + (grad.End.B - grad.Start.B) * 0.35f;
        float s = Math.Clamp(strength, 0f, 1f);

        return new GpuColor(
            baseColor.R + (tr - baseColor.R) * s,
            baseColor.G + (tg - baseColor.G) * s,
            baseColor.B + (tb - baseColor.B) * s,
            baseColor.A);
    }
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
        ("ocean", "Ocean", GpuColor.FromHex(0x7DD3FC, 0.55f), GpuColor.FromHex(0xA78BFA, 0.55f), GpuColor.FromHex(0x0E4F8A, 0.78f), GpuColor.FromHex(0x3B1D7A, 0.78f)),
        ("sunset", "Sunset", GpuColor.FromHex(0xFDBA74, 0.55f), GpuColor.FromHex(0xF472B6, 0.55f), GpuColor.FromHex(0x8C2D19, 0.78f), GpuColor.FromHex(0x6E1B55, 0.78f)),
        ("forest", "Forest", GpuColor.FromHex(0x6EE7B7, 0.55f), GpuColor.FromHex(0x38BDF8, 0.55f), GpuColor.FromHex(0x0D5C43, 0.78f), GpuColor.FromHex(0x134B6E, 0.78f)),
        ("lavender", "Lavender", GpuColor.FromHex(0xD8B4FE, 0.55f), GpuColor.FromHex(0xF472B6, 0.55f), GpuColor.FromHex(0x582182, 0.78f), GpuColor.FromHex(0x7A1E5A, 0.78f)),
        ("aurora", "Aurora", GpuColor.FromHex(0x5EEAD4, 0.55f), GpuColor.FromHex(0xC084FC, 0.55f), GpuColor.FromHex(0x0F6862, 0.78f), GpuColor.FromHex(0x4A2582, 0.78f))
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

    /// <summary>
    /// The gradient always shown behind the UI: the user's preset when one is
    /// selected, otherwise a subtle neutral theme gradient (the window surface
    /// is opaque now that Mica is gone, so there is no backdrop to fall through to).
    /// </summary>
    public (GpuColor Start, GpuColor End) GetBackgroundGradient() =>
        GetActiveGradient() ?? (IsDark
            ? (GpuColor.FromHex(0x12233A, 0.92f), GpuColor.FromHex(0x1A1230, 0.92f))
            : (GpuColor.FromHex(0xDCE7F3, 0.90f), GpuColor.FromHex(0xF3E9DC, 0.90f)));

    public static ThemePalette Dark { get; } = new()
    {
        IsDark = true,
        WindowBackground = GpuColor.FromHex(0x09090D, 1f),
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
        WindowBackground = GpuColor.FromHex(0xF4F5F7, 1f),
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
