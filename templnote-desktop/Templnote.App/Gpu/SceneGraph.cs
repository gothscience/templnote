using Silk.NET.Core.Native;
using Silk.NET.DXGI;

namespace Templnote.App.Gpu;

public readonly record struct GpuRect(float X, float Y, float Width, float Height)
{
    public bool Contains(float px, float py)
        => px >= X && px <= X + Width && py >= Y && py <= Y + Height;
}

public readonly record struct GpuColor(float R, float G, float B, float A = 1f)
{
    // Colors are authored in sRGB. The UI is rendered into an 8-bit sRGB surface
    // (so antialiasing and blending happen in gamma space) and only linearized when
    // it is composited onto the floating-point scRGB swap chain.
    public D3Dcolorvalue ToD2D() => new(R, G, B, A);

    public static float SrgbToLinear(float c) =>
        c <= 0.04045f ? c / 12.92f : MathF.Pow((c + 0.055f) / 1.055f, 2.4f);

    public static float LinearToSrgb(float c) =>
        c <= 0.0031308f ? c * 12.92f : 1.055f * MathF.Pow(c, 1f / 2.4f) - 0.055f;

    public static bool Close(GpuColor a, GpuColor b, float eps = 0.0005f) =>
        MathF.Abs(a.R - b.R) < eps &&
        MathF.Abs(a.G - b.G) < eps &&
        MathF.Abs(a.B - b.B) < eps &&
        MathF.Abs(a.A - b.A) < eps;

    public static GpuColor Lerp(GpuColor a, GpuColor b, float t) => new(
        a.R + (b.R - a.R) * t,
        a.G + (b.G - a.G) * t,
        a.B + (b.B - a.B) * t,
        a.A + (b.A - a.A) * t);

    public static GpuColor FromHex(uint rgb, float alpha = 1f) => new(
        ((rgb >> 16) & 0xFF) / 255f,
        ((rgb >> 8) & 0xFF) / 255f,
        (rgb & 0xFF) / 255f,
        alpha);
}

/// <summary>
/// Caches DirectWrite IDWriteTextFormat and IDWriteTextLayout instances so
/// typing or scrolling only re-layouts the single modified block rather than
/// every block in every split pane.
/// </summary>
public sealed class TextLayoutCache : IDisposable
{
    private readonly GpuDevice _gpu;
    private readonly Dictionary<(string Font, float Size, bool Bold, bool Italic), nint> _formats = new();
    private readonly Dictionary<(string Text, string Font, float Size, bool Bold, bool Italic, int WidthBucket, bool NoWrap), nint> _layouts = new();
    private readonly Queue<(string Text, string Font, float Size, bool Bold, bool Italic, int WidthBucket, bool NoWrap)> _layoutOrder = new();

    public TextLayoutCache(GpuDevice gpu) => _gpu = gpu;

    /// <summary>
    /// When enabled (during editor rendering), requested font sizes are
    /// multiplied by <see cref="EditorScaleFactor"/> so the editor can scale
    /// proportionally to its own setting while the UI scales via effective DPI.
    /// </summary>
    public float EditorScaleFactor { get; set; } = 1f;
    public bool EditorScalingEnabled { get; set; }

    private float ScaleFontSize(float fontSize)
        => EditorScalingEnabled ? fontSize * EditorScaleFactor : fontSize;

    public static string NormalizeFontName(string fontFamily)
    {
        if (string.IsNullOrWhiteSpace(fontFamily))
            return Templnote.Core.Preferences.Instance.ResolveFontFamily(
                Templnote.Core.Preferences.Instance.FontFamily);
        var hash = fontFamily.LastIndexOf('#');
        var name = hash >= 0 && hash + 1 < fontFamily.Length
            ? fontFamily[(hash + 1)..]
            : fontFamily;
        // Values saved while bundled fonts shipped ("ms-appx:///.../Geist-Regular.ttf#Geist")
        // reference deleted files; map the bundled families to current defaults.
        if (fontFamily.Contains(".ttf", StringComparison.OrdinalIgnoreCase)
            || fontFamily.Contains(".otf", StringComparison.OrdinalIgnoreCase)
            || fontFamily.Contains("ms-appx", StringComparison.OrdinalIgnoreCase))
        {
            return name switch
            {
                "Geist" => Templnote.Core.Preferences.Instance.ResolveFontFamily("Sans"),
                "Merriweather" or "Merriweather 48pt" => Templnote.Core.Preferences.SerifFontDefault,
                "Cascadia Code" => Templnote.Core.Preferences.CodeFontDefault,
                _ => Templnote.Core.Preferences.Instance.ResolveFontFamily("Sans")
            };
        }
        // Older bundled Merriweather files used the "Merriweather 48pt" family name.
        return name == "Merriweather 48pt" ? "Merriweather" : name;
    }

    public nint GetFormat(string fontFamily, float fontSize, bool bold = false, bool italic = false)
    {
        var name = NormalizeFontName(fontFamily);
        return GetFormatScaled(name, ScaleFontSize(fontSize), bold, italic);
    }

    private nint GetFormatScaled(string name, float fontSize, bool bold, bool italic)
    {
        var key = (name, fontSize, bold, italic);
        if (_formats.TryGetValue(key, out var ptr))
            return ptr;

        if (_formats.Count >= 512)
        {
            foreach (var old in _formats.Values)
                DWriteCom.Release(old);
            _formats.Clear();
            // Layouts hold references to formats; clear them together to avoid dangling use.
            foreach (var oldLayout in _layouts.Values)
                DWriteCom.Release(oldLayout);
            _layouts.Clear();
            _layoutOrder.Clear();
        }

        SilkMarshal.ThrowHResult(DWriteCom.CreateTextFormat(
            _gpu.DWrite,
            _gpu.FontCollection,
            name,
            bold ? 600 : 400,
            italic ? 2 : 0,
            5,
            fontSize,
            "en-US",
            out var fmt));

        _formats[key] = fmt;
        return fmt;
    }

    public nint GetOrCreateLayout(string text, string fontFamily, float fontSize, float maxWidth, bool bold = false, bool italic = false, bool noWrap = false)
    {
        var name = NormalizeFontName(fontFamily);
        fontSize = ScaleFontSize(fontSize);
        var widthBucket = Math.Max(1, (int)MathF.Round(maxWidth));
        var key = (text, name, fontSize, bold, italic, widthBucket, noWrap);
        if (_layouts.TryGetValue(key, out var cached))
            return cached;

        const int maxLayouts = 1024;
        if (_layouts.Count >= 1024)
        {
            while (_layouts.Count >= maxLayouts && _layoutOrder.Count > 0)
            {
                var oldKey = _layoutOrder.Dequeue();
                if (_layouts.Remove(oldKey, out var oldPtr))
                    DWriteCom.Release(oldPtr);
            }
        }

        var fmt = GetFormatScaled(name, fontSize, bold, italic);
        SilkMarshal.ThrowHResult(DWriteCom.CreateTextLayout(
            _gpu.DWrite,
            text,
            fmt,
            widthBucket,
            10000f,
            out var layout));

        if (noWrap)
            DWriteCom.SetWordWrapping(layout, 1);

        _layouts[key] = layout;
        _layoutOrder.Enqueue(key);
        return layout;
    }

    public nint CreateLayout(string text, nint format, float maxWidth, float maxHeight = 10000f)
    {
        SilkMarshal.ThrowHResult(DWriteCom.CreateTextLayout(
            _gpu.DWrite,
            text,
            format,
            Math.Max(1f, maxWidth),
            Math.Max(1f, maxHeight),
            out var layout));
        return layout;
    }

    public void Dispose()
    {
        foreach (var ptr in _layouts.Values)
            DWriteCom.Release(ptr);
        _layouts.Clear();
        _layoutOrder.Clear();

        foreach (var ptr in _formats.Values)
            DWriteCom.Release(ptr);
        _formats.Clear();
    }
}
