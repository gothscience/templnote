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
    public D3Dcolorvalue ToD2D() => new(SrgbToLinear(R), SrgbToLinear(G), SrgbToLinear(B), A);

    public static float SrgbToLinear(float c) =>
        c <= 0.04045f ? c / 12.92f : MathF.Pow((c + 0.055f) / 1.055f, 2.4f);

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

    public static string NormalizeFontName(string fontFamily)
    {
        if (string.IsNullOrWhiteSpace(fontFamily)) return "Geist";
        var hash = fontFamily.LastIndexOf('#');
        if (hash >= 0 && hash + 1 < fontFamily.Length)
            return fontFamily[(hash + 1)..];
        return fontFamily;
    }

    public nint GetFormat(string fontFamily, float fontSize, bool bold = false, bool italic = false)
    {
        var name = NormalizeFontName(fontFamily);
        var key = (name, fontSize, bold, italic);
        if (_formats.TryGetValue(key, out var ptr))
            return ptr;

        if (_formats.Count >= 128)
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

        var fmt = GetFormat(name, fontSize, bold, italic);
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
