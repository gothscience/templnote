using Silk.NET.Direct2D;
using Silk.NET.DXGI;
using Silk.NET.Maths;

namespace Templnote.App.Gpu;

public static unsafe class GpuDraw
{
    public static void FillRect(GpuDevice gpu, GpuRect rect, GpuColor color)
    {
        var r = new Box2D<float>(rect.X, rect.Y, rect.X + rect.Width, rect.Y + rect.Height);
        gpu.Context->FillRectangle(&r, (ID2D1Brush*)gpu.GetBrush(color.ToD2D()));
    }

    public static void DrawRect(GpuDevice gpu, GpuRect rect, GpuColor color, float strokeWidth = 1f)
    {
        var r = new Box2D<float>(rect.X, rect.Y, rect.X + rect.Width, rect.Y + rect.Height);
        gpu.Context->DrawRectangle(&r, (ID2D1Brush*)gpu.GetBrush(color.ToD2D()), strokeWidth, null);
    }

    public static void FillRoundedRect(GpuDevice gpu, GpuRect rect, float radius, GpuColor color)
    {
        var rr = new RoundedRect(new Box2D<float>(rect.X, rect.Y, rect.X + rect.Width, rect.Y + rect.Height), radius, radius);
        gpu.Context->FillRoundedRectangle(&rr, (ID2D1Brush*)gpu.GetBrush(color.ToD2D()));
    }

    public static void DrawRoundedRect(GpuDevice gpu, GpuRect rect, float radius, GpuColor color, float strokeWidth = 1f)
    {
        var rr = new RoundedRect(new Box2D<float>(rect.X, rect.Y, rect.X + rect.Width, rect.Y + rect.Height), radius, radius);
        gpu.Context->DrawRoundedRectangle(&rr, (ID2D1Brush*)gpu.GetBrush(color.ToD2D()), strokeWidth, null);
    }

    public static void DrawLine(GpuDevice gpu, float x1, float y1, float x2, float y2, GpuColor color, float strokeWidth = 1f)
    {
        gpu.Context->DrawLine(new Vector2D<float>(x1, y1), new Vector2D<float>(x2, y2),
            (ID2D1Brush*)gpu.GetBrush(color.ToD2D()), strokeWidth, null);
    }

    public static void FillCircle(GpuDevice gpu, float cx, float cy, float radius, GpuColor color)
    {
        var e = new Ellipse(new Vector2D<float>(cx, cy), radius, radius);
        gpu.Context->FillEllipse(&e, (ID2D1Brush*)gpu.GetBrush(color.ToD2D()));
    }

    public static void DrawCircle(GpuDevice gpu, float cx, float cy, float radius, GpuColor color, float strokeWidth = 1f)
    {
        var e = new Ellipse(new Vector2D<float>(cx, cy), radius, radius);
        gpu.Context->DrawEllipse(&e, (ID2D1Brush*)gpu.GetBrush(color.ToD2D()), strokeWidth, null);
    }

    public static void DrawBezier(GpuDevice gpu, float x0, float y0, float cx1, float cy1, float cx2, float cy2, float x1, float y1, GpuColor color, float strokeWidth = 1f)
    {
        // Subdivide cubic Bezier into smooth line segments so we don't allocate path geometries per edge.
        const int steps = 14;
        float px = x0, py = y0;
        var brush = (ID2D1Brush*)gpu.GetBrush(color.ToD2D());
        for (int i = 1; i <= steps; i++)
        {
            float t = i / (float)steps;
            float u = 1f - t;
            float nx = u * u * u * x0 + 3f * u * u * t * cx1 + 3f * u * t * t * cx2 + t * t * t * x1;
            float ny = u * u * u * y0 + 3f * u * u * t * cy1 + 3f * u * t * t * cy2 + t * t * t * y1;
            gpu.Context->DrawLine(new Vector2D<float>(px, py), new Vector2D<float>(nx, ny), brush, strokeWidth, null);
            px = nx;
            py = ny;
        }
    }

    public static void FillNeumorphicRaised(GpuDevice gpu, GpuRect rect, float radius, Templnote.App.Ui.ThemePalette theme, GpuColor? fill = null, float meshOpacity = 0.55f)
    {
        var s = theme.NeuShadow;
        var h = theme.NeuHighlight;
        // Soft top-left highlight
        for (int i = 4; i >= 1; i--)
        {
            float t = (5 - i) / 4f;
            float spread = i * 0.8f;
            float alpha = h.A * (0.04f + 0.14f * t * t);
            FillRoundedRect(gpu,
                new GpuRect(rect.X - 2f - spread, rect.Y - 2f - spread, rect.Width + spread * 2f, rect.Height + spread * 2f),
                radius + spread,
                new GpuColor(h.R, h.G, h.B, alpha));
        }
        // Soft bottom-right shadow
        for (int i = 7; i >= 1; i--)
        {
            float t = (8 - i) / 7f;
            float spread = i * 0.9f;
            float alpha = s.A * (0.02f + 0.12f * t * t);
            FillRoundedRect(gpu,
                new GpuRect(rect.X + 2.5f - spread * 0.4f, rect.Y + 2.5f - spread * 0.4f, rect.Width + spread * 1.4f, rect.Height + spread * 1.4f),
                radius + spread * 0.7f,
                new GpuColor(s.R, s.G, s.B, alpha));
        }
        FillRoundedRect(gpu, rect, radius, fill ?? theme.TabActiveBackground);
        FillMeshOverlay(gpu, rect, theme, meshOpacity, radius);
    }

    /// <summary>
    /// Draws a frosted-glass, neumorphic elevated card (without mesh gradient overlay),
    /// combining soft top-left highlight, bottom-right drop shadow, translucent glass fill,
    /// and a crisp specular glass border.
    /// </summary>
    public static void FillElevatedCard(GpuDevice gpu, GpuRect rect, float radius, Templnote.App.Ui.ThemePalette theme, float lift = 1f)
    {
        float strength = Math.Clamp(lift, 0f, 1f);
        var s = theme.NeuShadow;
        var h = theme.NeuHighlight;

        if (strength > 0.01f)
        {
            // Soft neumorphic top-left highlight
            for (int i = 4; i >= 1; i--)
            {
                float t = (5 - i) / 4f;
                float spread = i * 0.9f * strength;
                float alpha = h.A * (0.04f + 0.14f * t * t) * strength;
                FillRoundedRect(gpu,
                    new GpuRect(rect.X - 2f - spread, rect.Y - 2f - spread, rect.Width + spread * 2f, rect.Height + spread * 2f),
                    radius + spread,
                    new GpuColor(h.R, h.G, h.B, alpha));
            }
            // Soft neumorphic bottom-right shadow
            for (int i = 7; i >= 1; i--)
            {
                float t = (8 - i) / 7f;
                float spread = i * 1.15f * strength;
                float offsetY = 2.5f * strength;
                float alpha = s.A * (0.025f + 0.13f * t * t) * strength;
                FillRoundedRect(gpu,
                    new GpuRect(rect.X + offsetY - spread * 0.4f, rect.Y + offsetY - spread * 0.4f, rect.Width + spread * 1.4f, rect.Height + spread * 1.4f),
                    radius + spread * 0.7f,
                    new GpuColor(s.R, s.G, s.B, alpha));
            }
        }

        // Frosted-glass body (high enough opacity so underlying text doesn't ghost through)
        var glassFill = theme.IsDark
            ? new GpuColor(0.16f, 0.16f, 0.21f, 0.88f * strength + 0.08f)
            : new GpuColor(1f, 1f, 1f, 0.90f * strength + 0.08f);
        FillRoundedRect(gpu, rect, radius, glassFill);

        // Crisp glass rim border
        var rimColor = theme.IsDark
            ? new GpuColor(1f, 1f, 1f, 0.18f * strength)
            : new GpuColor(1f, 1f, 1f, 0.70f * strength);
        DrawRoundedRect(gpu, rect, radius, rimColor, 1f);
    }

    /// <summary>
    /// Overlays the active background mesh gradient onto a UI element at a subtle opacity, clipped to rounded corners.
    /// Uses a cached bitmap brush + FillRoundedRectangle to avoid per-frame geometry and layer allocations.
    /// </summary>
    public static void FillMeshOverlay(GpuDevice gpu, GpuRect rect, Templnote.App.Ui.ThemePalette theme, float opacity = 0.32f, float radius = 6f)
    {
        if (opacity <= 0.001f || theme.GetActiveGradient() is null || _meshBrush.Handle is null || rect.Width <= 0.5f || rect.Height <= 0.5f)
            return;

        var brush = (ID2D1Brush*)_meshBrush.Handle;
        brush->SetOpacity(Math.Clamp(opacity, 0f, 1f));
        var xform = new Matrix3X2<float>(rect.Width / 256f, 0f, 0f, rect.Height / 256f, rect.X, rect.Y);
        brush->SetTransform(&xform);

        var dst = new Box2D<float>(rect.X, rect.Y, rect.X + rect.Width, rect.Y + rect.Height);
        if (radius > 0.1f)
        {
            var rr = new RoundedRect(dst, radius, radius);
            gpu.Context->FillRoundedRectangle(&rr, brush);
        }
        else
        {
            gpu.Context->FillRectangle(&dst, brush);
        }
    }

    public static void FillNeumorphicInset(GpuDevice gpu, GpuRect rect, float radius, Templnote.App.Ui.ThemePalette theme, GpuColor? fill = null)
    {
        var s = theme.NeuShadow;
        for (int i = 5; i >= 1; i--)
        {
            float t = (6 - i) / 5f;
            float spread = i * 0.7f;
            float alpha = s.A * (0.02f + 0.10f * t * t);
            FillRoundedRect(gpu,
                new GpuRect(rect.X + 1.5f - spread * 0.3f, rect.Y + 1.5f - spread * 0.3f, rect.Width + spread * 1.1f, rect.Height + spread * 1.1f),
                radius + spread * 0.55f,
                new GpuColor(s.R, s.G, s.B, alpha));
        }
        FillRoundedRect(gpu, rect, radius, fill ?? theme.HoverBackground);
        FillMeshOverlay(gpu, rect, theme, 0.85f, radius);
    }

    /// <summary>
    /// Centralized fill + mesh gradient overlay + border for interactive buttons, rows, and pills.
    /// </summary>
    public static void FillInteractiveSurface(
        GpuDevice gpu,
        GpuRect rect,
        float radius,
        Templnote.App.Ui.ThemePalette theme,
        bool isSelected,
        float hoverT = 0f,
        bool drawBorder = true)
    {
        float t = isSelected ? 1f : Math.Clamp(hoverT, 0f, 1f);
        if (t <= 0.01f)
            return;

        var hb = theme.GetGradientTint(theme.HoverBackground, 0.80f);
        FillRoundedRect(gpu, rect, radius, new GpuColor(hb.R, hb.G, hb.B, hb.A * t));
        FillMeshOverlay(gpu, rect, theme, t, radius);
        if (drawBorder)
            DrawRoundedRect(gpu, rect, radius, theme.Border, 1.25f);
    }

    public static void FillHorizontalGradientRect(GpuDevice gpu, GpuRect rect, GpuColor leftColor, GpuColor rightColor)
        => FillLinearGradientRect(gpu, rect, leftColor, rightColor, horizontal: true);

    public static void FillVerticalGradientRect(GpuDevice gpu, GpuRect rect, GpuColor topColor, GpuColor bottomColor)
        => FillLinearGradientRect(gpu, rect, topColor, bottomColor, horizontal: false);

    private sealed class EdgeFadeCache
    {
        public Silk.NET.Core.Native.ComPtr<ID2D1LinearGradientBrush> Brush;
        public nint ContextPtr;
        public float StartQ = -1f;
        public float EndQ = -1f;
        public float SpanQ = -1f;
    }

    private static readonly EdgeFadeCache _vEdgeFade = new();
    private static readonly EdgeFadeCache _hEdgeFade = new();

    public static bool PushVerticalEdgeFadeLayer(GpuDevice gpu, GpuRect rect, float topFadeH, float bottomFadeH)
        => PushEdgeFadeLayerCore(gpu, rect, topFadeH, bottomFadeH, horizontal: false, _vEdgeFade);

    public static bool PushHorizontalEdgeFadeLayer(GpuDevice gpu, GpuRect rect, float leftFadeW, float rightFadeW)
        => PushEdgeFadeLayerCore(gpu, rect, leftFadeW, rightFadeW, horizontal: true, _hEdgeFade);

    private static bool PushEdgeFadeLayerCore(
        GpuDevice gpu,
        GpuRect rect,
        float startFade,
        float endFade,
        bool horizontal,
        EdgeFadeCache cache)
    {
        float span = horizontal ? rect.Width : rect.Height;
        if (span <= 4f || (startFade <= 0.5f && endFade <= 0.5f))
            return false;

        var ctxPtr = (nint)gpu.Context;
        float startQ = MathF.Round(startFade * 2f) * 0.5f;
        float endQ = MathF.Round(endFade * 2f) * 0.5f;
        float spanQ = MathF.Round(span);

        if (cache.ContextPtr != ctxPtr || cache.Brush.Handle is null ||
            MathF.Abs(cache.StartQ - startQ) > 0.1f ||
            MathF.Abs(cache.EndQ - endQ) > 0.1f ||
            MathF.Abs(cache.SpanQ - spanQ) > 0.5f)
        {
            cache.Brush.Dispose();
            cache.Brush = default;
            cache.ContextPtr = ctxPtr;
            cache.StartQ = startQ;
            cache.EndQ = endQ;
            cache.SpanQ = spanQ;

            float tStart = Math.Clamp(startQ / span, 0f, 0.45f);
            float tEnd = Math.Clamp(endQ / span, 0f, 0.45f);
            var stops = stackalloc GradientStop[14];
            int stopCount = 0;

            if (tStart > 0.001f)
            {
                const int n = 5;
                for (int i = 0; i <= n; i++)
                {
                    float u = i / (float)n;
                    float a = u * u * (3f - 2f * u);
                    stops[stopCount++] = new GradientStop(u * tStart, new GpuColor(1f, 1f, 1f, a).ToD2D());
                }
            }
            else
            {
                stops[stopCount++] = new GradientStop(0f, new GpuColor(1f, 1f, 1f, 1f).ToD2D());
            }

            if (tEnd > 0.001f)
            {
                float endBegin = 1f - tEnd;
                const int n = 5;
                for (int i = 0; i <= n; i++)
                {
                    float u = i / (float)n;
                    float a = 1f - (u * u * (3f - 2f * u));
                    stops[stopCount++] = new GradientStop(endBegin + u * tEnd, new GpuColor(1f, 1f, 1f, a).ToD2D());
                }
            }
            else
            {
                stops[stopCount++] = new GradientStop(1f, new GpuColor(1f, 1f, 1f, 1f).ToD2D());
            }

            Silk.NET.Core.Native.ComPtr<ID2D1GradientStopCollection> stopColl = default;
            if (gpu.Context->CreateGradientStopCollection(stops, (uint)stopCount, Gamma.Gamma10, ExtendMode.Clamp, ref stopColl) < 0)
                return false;

            var lgProps = new LinearGradientBrushProperties(
                new Vector2D<float>(0f, 0f),
                horizontal ? new Vector2D<float>(rect.Width, 0f) : new Vector2D<float>(0f, rect.Height));
            gpu.Context->CreateLinearGradientBrush(&lgProps, null, stopColl, ref cache.Brush);
            stopColl.Dispose();
        }

        if (cache.Brush.Handle is null)
            return false;

        var brushXform = new Matrix3X2<float>(1f, 0f, 0f, 1f, rect.X, rect.Y);
        cache.Brush.Handle->SetTransform(&brushXform);

        var lp = new LayerParameters(
            new Box2D<float>(rect.X, rect.Y, rect.X + rect.Width, rect.Y + rect.Height),
            null,
            AntialiasMode.PerPrimitive,
            Matrix3X2<float>.Identity,
            1f,
            (ID2D1Brush*)cache.Brush.Handle,
            LayerOptions.None);
        gpu.Context->PushLayer(&lp, (ID2D1Layer*)null);
        return true;
    }

    public static void PushOpacityLayer(GpuDevice gpu, GpuRect rect, float opacity)
    {
        var lp = new LayerParameters(
            new Box2D<float>(rect.X, rect.Y, rect.X + rect.Width, rect.Y + rect.Height),
            null,
            AntialiasMode.PerPrimitive,
            Matrix3X2<float>.Identity,
            Math.Clamp(opacity, 0f, 1f),
            null,
            LayerOptions.None);
        gpu.Context->PushLayer(&lp, (ID2D1Layer*)null);
    }

    public static void PushRoundedClip(GpuDevice gpu, GpuRect rect, float radius)
    {
        var rr = new RoundedRect(new Box2D<float>(rect.X, rect.Y, rect.X + rect.Width, rect.Y + rect.Height), radius, radius);
        ID2D1RoundedRectangleGeometry* geo = null;
        gpu.Factory->CreateRoundedRectangleGeometry(&rr, &geo);
        var lp = new LayerParameters(
            new Box2D<float>(rect.X, rect.Y, rect.X + rect.Width, rect.Y + rect.Height),
            (ID2D1Geometry*)geo,
            AntialiasMode.PerPrimitive,
            Matrix3X2<float>.Identity,
            1f,
            null,
            LayerOptions.None);
        gpu.Context->PushLayer(&lp, (ID2D1Layer*)null);
        if (geo is not null) geo->Release();
    }

    public static void PopLayer(GpuDevice gpu) => gpu.Context->PopLayer();

    private static Silk.NET.Core.Native.ComPtr<ID2D1BitmapBrush> _ditherBrush;
    private static nint _ditherContextPtr;
    private static Silk.NET.Core.Native.ComPtr<ID2D1Bitmap> _meshBmp;
    private static Silk.NET.Core.Native.ComPtr<ID2D1BitmapBrush> _meshBrush;
    private static nint _meshContextPtr;
    private static GpuColor _meshStart;
    private static GpuColor _meshEnd;

    public static void ReleaseDeviceResources()
    {
        _ditherBrush.Dispose();
        _ditherBrush = default;
        _ditherContextPtr = 0;
        _meshBrush.Dispose();
        _meshBrush = default;
        _meshBmp.Dispose();
        _meshBmp = default;
        _meshContextPtr = 0;
    }

    public static void FillMeshGradient(GpuDevice gpu, GpuRect rect, GpuColor start, GpuColor end, float grain = 0.30f)
    {
        var bmp = GetOrCreateMeshBitmap(gpu, start, end);
        if (bmp is not null)
        {
            var dst = new Box2D<float>(rect.X, rect.Y, rect.X + rect.Width, rect.Y + rect.Height);
            gpu.Context->DrawBitmap(bmp, &dst, 1f, BitmapInterpolationMode.Linear, null);

            if (grain > 0.001f)
            {
                var dither = GetDitherBrush(gpu);
                if (dither is not null)
                {
                    ((ID2D1Brush*)dither)->SetOpacity(Math.Clamp(grain, 0f, 1f) * 0.03f);
                    gpu.Context->FillRectangle(&dst, (ID2D1Brush*)dither);
                }
            }
            return;
        }
        FillLinearGradientRect(gpu, rect, start, end, horizontal: false);
    }

    private static ID2D1Bitmap* GetOrCreateMeshBitmap(GpuDevice gpu, GpuColor start, GpuColor end)
    {
        var ctxPtr = (nint)gpu.Context;
        if (_meshContextPtr == ctxPtr && _meshBmp.Handle is not null &&
            GpuColor.Close(_meshStart, start) && GpuColor.Close(_meshEnd, end))
        {
            return _meshBmp.Handle;
        }

        _meshBrush.Dispose();
        _meshBrush = default;
        _meshBmp.Dispose();
        _meshBmp = default;
        _meshContextPtr = ctxPtr;
        _meshStart = start;
        _meshEnd = end;

        const int size = 256;
        const int componentCount = size * size * 4;
        var pixels = System.Buffers.ArrayPool<Half>.Shared.Rent(componentCount);

        try
        {
        // Convert endpoints to Oklab once for perceptual interpolation.
        ToOklab(start, out float l0, out float a0, out float b0);
        ToOklab(end, out float l1, out float a1, out float b1);

        // Midpoint shifted slightly brighter/more saturated for a vibrant radial glow.
        float midL = MathF.Min(1f, (l0 + l1) * 0.5f + 0.08f);
        float midA = (a0 + a1) * 0.5f * 1.25f;
        float midB = (b0 + b1) * 0.5f * 1.25f;

        for (int y = 0; y < size; y++)
        {
            float v = y / (float)(size - 1);
            for (int x = 0; x < size; x++)
            {
                float u = x / (float)(size - 1);

                // Smooth diagonal base in Oklab
                float diag = Math.Clamp(u * 0.6f + v * 0.4f, 0f, 1f);
                float t = diag * diag * (3f - 2f * diag);

                float l = l0 + (l1 - l0) * t;
                float a = a0 + (a1 - a0) * t;
                float b = b0 + (b1 - b0) * t;
                float alpha = start.A + (end.A - start.A) * t;

                // Soft radial mesh glow 1 (upper-left)
                float dx1 = u - 0.18f;
                float dy1 = v - 0.22f;
                float g1 = MathF.Exp(-(dx1 * dx1 + dy1 * dy1) * 3.8f);
                l += (l0 + 0.08f - l) * (g1 * 0.45f);
                a += (a0 * 1.25f - a) * (g1 * 0.45f);
                b += (b0 * 1.25f - b) * (g1 * 0.45f);

                // Soft radial mesh glow 2 (center-right)
                float dx2 = u - 0.78f;
                float dy2 = v - 0.72f;
                float g2 = MathF.Exp(-(dx2 * dx2 + dy2 * dy2) * 3.2f);
                l += (midL - l) * (g2 * 0.35f);
                a += (midA - a) * (g2 * 0.35f);
                b += (midB - b) * (g2 * 0.35f);

                FromOklab(l, a, b, out float r, out float g, out float bl);

                // The bitmap feeds the 8-bit sRGB UI surface, so store gamma-encoded
                // values (premultiplied by alpha) rather than linear-light values.
                float sr = GpuColor.LinearToSrgb(Math.Clamp(r, 0f, 1f));
                float sg = GpuColor.LinearToSrgb(Math.Clamp(g, 0f, 1f));
                float sb = GpuColor.LinearToSrgb(Math.Clamp(bl, 0f, 1f));

                int idx = (y * size + x) * 4;
                pixels[idx + 0] = (Half)(sr * alpha);
                pixels[idx + 1] = (Half)(sg * alpha);
                pixels[idx + 2] = (Half)(sb * alpha);
                pixels[idx + 3] = (Half)Math.Clamp(alpha, 0f, 1f);
            }
        }

        var bmpProps = new BitmapProperties(
            new Silk.NET.Direct2D.PixelFormat(Format.FormatR16G16B16A16Float, Silk.NET.Direct2D.AlphaMode.Premultiplied),
            96f, 96f);
        fixed (Half* pixelsPtr = pixels)
            gpu.Context->CreateBitmap(new Vector2D<uint>(size, size), pixelsPtr, size * 8, &bmpProps, _meshBmp.GetAddressOf());
        if (_meshBmp.Handle is not null)
        {
            var bbProps = new BitmapBrushProperties(ExtendMode.Clamp, ExtendMode.Clamp, BitmapInterpolationMode.Linear);
            var brushProps = new BrushProperties(1f, Matrix3X2<float>.Identity);
            gpu.Context->CreateBitmapBrush(_meshBmp.Handle, &bbProps, &brushProps, _meshBrush.GetAddressOf());
        }
        return _meshBmp.Handle;
        }
        finally
        {
            System.Buffers.ArrayPool<Half>.Shared.Return(pixels);
        }
    }

    private static void ToOklab(GpuColor c, out float L, out float a, out float b)
    {
        float r = GpuColor.SrgbToLinear(c.R);
        float g = GpuColor.SrgbToLinear(c.G);
        float bl = GpuColor.SrgbToLinear(c.B);

        float l = MathF.Cbrt(0.4122214708f * r + 0.5363325363f * g + 0.0514459929f * bl);
        float m = MathF.Cbrt(0.2119034982f * r + 0.6806995451f * g + 0.1073969566f * bl);
        float s = MathF.Cbrt(0.0883024619f * r + 0.2817188376f * g + 0.6299787005f * bl);

        L = 0.2104542553f * l + 0.7936177850f * m - 0.0040720468f * s;
        a = 1.9779984951f * l - 2.4285922050f * m + 0.4505937099f * s;
        b = 0.0259040371f * l + 0.7827717662f * m - 0.8086757660f * s;
    }

    private static void FromOklab(float L, float a, float b, out float r, out float g, out float bl)
    {
        float l_ = L + 0.3963377774f * a + 0.2158037573f * b;
        float m_ = L - 0.1055613458f * a - 0.0638541728f * b;
        float s_ = L - 0.0894841775f * a - 1.2914855480f * b;

        float l = l_ * l_ * l_;
        float m = m_ * m_ * m_;
        float s = s_ * s_ * s_;

        r = +4.0767416621f * l - 3.3077115913f * m + 0.2309699292f * s;
        g = -1.2684380046f * l + 2.6097574011f * m - 0.3413193965f * s;
        bl = -0.0041960863f * l - 0.7034186147f * m + 1.7076147010f * s;
    }

    private static void FillLinearGradientRect(GpuDevice gpu, GpuRect rect, GpuColor start, GpuColor end, bool horizontal)
    {
        const int stopCount = 9;
        var stops = stackalloc GradientStop[stopCount];
        for (int i = 0; i < stopCount; i++)
        {
            float t = i / (float)(stopCount - 1);
            float s = t * t * (3f - 2f * t);
            var c = new GpuColor(
                start.R + (end.R - start.R) * s,
                start.G + (end.G - start.G) * s,
                start.B + (end.B - start.B) * s,
                start.A + (end.A - start.A) * s);
            stops[i] = new GradientStop(t, c.ToD2D());
        }

        Silk.NET.Core.Native.ComPtr<ID2D1GradientStopCollection> stopColl = default;
        if (gpu.Context->CreateGradientStopCollection(stops, stopCount, Gamma.Gamma10, ExtendMode.Clamp, ref stopColl) < 0)
            return;

        var lgProps = new LinearGradientBrushProperties(
            new Vector2D<float>(rect.X, rect.Y),
            new Vector2D<float>(horizontal ? rect.X + rect.Width : rect.X, horizontal ? rect.Y : rect.Y + rect.Height));
        Silk.NET.Core.Native.ComPtr<ID2D1LinearGradientBrush> brush = default;
        if (gpu.Context->CreateLinearGradientBrush(&lgProps, null, stopColl, ref brush) >= 0)
        {
            var r = new Box2D<float>(rect.X, rect.Y, rect.X + rect.Width, rect.Y + rect.Height);
            gpu.Context->FillRectangle(&r, (ID2D1Brush*)brush.Handle);
            brush.Dispose();

            var dither = GetDitherBrush(gpu);
            if (dither is not null)
                gpu.Context->FillRectangle(&r, (ID2D1Brush*)dither);
        }
        stopColl.Dispose();
    }

    private static ID2D1BitmapBrush* GetDitherBrush(GpuDevice gpu)
    {
        var ctxPtr = (nint)gpu.Context;
        if (_ditherContextPtr == ctxPtr && _ditherBrush.Handle is not null)
            return _ditherBrush.Handle;

        _ditherBrush.Dispose();
        _ditherBrush = default;
        _ditherContextPtr = ctxPtr;

        const int size = 64;
        var pixels = stackalloc byte[size * size * 4];
        uint state = 0x9E3779B9u;
        for (int i = 0; i < size * size; i++)
        {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            byte v = (byte)(state & 0xFF);
            int idx = i * 4;
            pixels[idx + 0] = v;
            pixels[idx + 1] = v;
            pixels[idx + 2] = v;
            pixels[idx + 3] = 255;
        }

        var bmpProps = new BitmapProperties(
            new Silk.NET.Direct2D.PixelFormat(Format.FormatB8G8R8A8Unorm, Silk.NET.Direct2D.AlphaMode.Premultiplied),
            96f, 96f);
        Silk.NET.Core.Native.ComPtr<ID2D1Bitmap> bmp = default;
        if (gpu.Context->CreateBitmap(new Vector2D<uint>(size, size), pixels, size * 4, &bmpProps, bmp.GetAddressOf()) < 0)
            return null;

        var bbProps = new BitmapBrushProperties(ExtendMode.Wrap, ExtendMode.Wrap, BitmapInterpolationMode.NearestNeighbor);
        var brushProps = new BrushProperties(0.018f, Matrix3X2<float>.Identity);
        gpu.Context->CreateBitmapBrush(bmp.Handle, &bbProps, &brushProps, _ditherBrush.GetAddressOf());
        bmp.Dispose();
        return _ditherBrush.Handle;
    }

    public static void PushClip(GpuDevice gpu, GpuRect rect)
    {
        var clip = new Box2D<float>(rect.X, rect.Y, rect.X + rect.Width, rect.Y + rect.Height);
        gpu.Context->PushAxisAlignedClip(&clip, AntialiasMode.PerPrimitive);
    }

    public static void PopClip(GpuDevice gpu)
    {
        gpu.Context->PopAxisAlignedClip();
    }

    public static void DrawText(
        GpuDevice gpu,
        TextLayoutCache cache,
        string text,
        GpuRect rect,
        GpuColor color,
        float fontSize = 13f,
        string? fontFamily = null,
        bool bold = false,
        bool italic = false,
        bool ellipsis = true)
    {
        if (string.IsNullOrEmpty(text)) return;
        fontFamily ??= Templnote.Core.Preferences.Instance.ResolveFontFamily(
            Templnote.Core.Preferences.Instance.FontFamily);
        var layout = cache.GetOrCreateLayout(text, fontFamily, fontSize, rect.Width, bold, italic, ellipsis);
        gpu.Context->DrawTextLayout(
            new Vector2D<float>(rect.X, rect.Y),
            (IDWriteTextLayout*)layout,
            (ID2D1Brush*)gpu.GetBrush(color.ToD2D()),
            DrawTextOptions.EnableColorFont);
    }

    public static void DrawTextFadeRight(
        GpuDevice gpu,
        TextLayoutCache cache,
        string text,
        GpuRect rect,
        GpuColor color,
        float fontSize = 13f,
        string? fontFamily = null,
        bool bold = false,
        float fadeWidth = 22f)
    {
        if (string.IsNullOrEmpty(text) || rect.Width <= 1f || rect.Height <= 1f) return;
        fontFamily ??= Templnote.Core.Preferences.Instance.ResolveFontFamily(
            Templnote.Core.Preferences.Instance.FontFamily);
        var layout = cache.GetOrCreateLayout(text, fontFamily, fontSize, 2000f, bold, false, false);
        DrawLayoutFadeRight(gpu, layout, rect, color, fadeWidth);
    }

    public static void DrawLayoutFadeRight(GpuDevice gpu, nint layout, GpuRect rect, GpuColor color, float fadeWidth = 18f)
    {
        if (layout == 0 || rect.Width <= 1f || rect.Height <= 1f) return;
        float textW = DWriteCom.GetMetrics(layout, out var m) >= 0 ? m.Width : rect.Width;
        if (textW <= rect.Width)
        {
            PushClip(gpu, rect);
            try
            {
                gpu.Context->DrawTextLayout(
                    new Vector2D<float>(rect.X, rect.Y),
                    (IDWriteTextLayout*)layout,
                    (ID2D1Brush*)gpu.GetBrush(color.ToD2D()),
                    DrawTextOptions.EnableColorFont);
            }
            finally { PopClip(gpu); }
            return;
        }

        float fw = Math.Min(fadeWidth, rect.Width * 0.45f);
        float solidW = Math.Max(0f, rect.Width - fw);
        if (solidW > 0.5f)
        {
            PushClip(gpu, new GpuRect(rect.X, rect.Y, solidW, rect.Height));
            try
            {
                gpu.Context->DrawTextLayout(
                    new Vector2D<float>(rect.X, rect.Y),
                    (IDWriteTextLayout*)layout,
                    (ID2D1Brush*)gpu.GetBrush(color.ToD2D()),
                    DrawTextOptions.EnableColorFont);
            }
            finally { PopClip(gpu); }
        }

        const int steps = 6;
        float stepW = fw / steps;
        for (int i = 0; i < steps; i++)
        {
            float sx = rect.X + solidW + i * stepW;
            float alpha = color.A * (1f - (i + 0.5f) / steps);
            PushClip(gpu, new GpuRect(sx, rect.Y, stepW + 0.5f, rect.Height));
            try
            {
                gpu.Context->DrawTextLayout(
                    new Vector2D<float>(rect.X, rect.Y),
                    (IDWriteTextLayout*)layout,
                    (ID2D1Brush*)gpu.GetBrush((color with { A = alpha }).ToD2D()),
                    DrawTextOptions.EnableColorFont);
            }
            finally { PopClip(gpu); }
        }
    }
}
