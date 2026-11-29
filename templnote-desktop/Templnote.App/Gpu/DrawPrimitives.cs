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

    public static void FillNeumorphicRaised(GpuDevice gpu, GpuRect rect, float radius, Templnote.App.Ui.ThemePalette theme, GpuColor? fill = null)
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
    }

    public static void FillGradientRect(GpuDevice gpu, GpuRect rect, GpuColor start, GpuColor end)
    {
        var stops = stackalloc GradientStop[2];
        stops[0] = new GradientStop(0f, start.ToD2D());
        stops[1] = new GradientStop(1f, end.ToD2D());

        Silk.NET.Core.Native.ComPtr<ID2D1GradientStopCollection> stopColl = default;
        if (gpu.Context->CreateGradientStopCollection(stops, 2, Gamma.Gamma22, ExtendMode.Clamp, ref stopColl) < 0)
            return;

        var lgProps = new LinearGradientBrushProperties(
            new Vector2D<float>(rect.X, rect.Y),
            new Vector2D<float>(rect.X + rect.Width, rect.Y + rect.Height));
        Silk.NET.Core.Native.ComPtr<ID2D1LinearGradientBrush> brush = default;
        if (gpu.Context->CreateLinearGradientBrush(&lgProps, null, stopColl, ref brush) >= 0)
        {
            var r = new Box2D<float>(rect.X, rect.Y, rect.X + rect.Width, rect.Y + rect.Height);
            gpu.Context->FillRectangle(&r, (ID2D1Brush*)brush.Handle);
            brush.Dispose();
        }
        stopColl.Dispose();
    }

    public static void FillHorizontalGradientRect(GpuDevice gpu, GpuRect rect, GpuColor leftColor, GpuColor rightColor)
    {
        var stops = stackalloc GradientStop[2];
        stops[0] = new GradientStop(0f, leftColor.ToD2D());
        stops[1] = new GradientStop(1f, rightColor.ToD2D());

        Silk.NET.Core.Native.ComPtr<ID2D1GradientStopCollection> stopColl = default;
        if (gpu.Context->CreateGradientStopCollection(stops, 2, Gamma.Gamma22, ExtendMode.Clamp, ref stopColl) < 0)
            return;

        var lgProps = new LinearGradientBrushProperties(
            new Vector2D<float>(rect.X, rect.Y),
            new Vector2D<float>(rect.X + rect.Width, rect.Y));
        Silk.NET.Core.Native.ComPtr<ID2D1LinearGradientBrush> brush = default;
        if (gpu.Context->CreateLinearGradientBrush(&lgProps, null, stopColl, ref brush) >= 0)
        {
            var r = new Box2D<float>(rect.X, rect.Y, rect.X + rect.Width, rect.Y + rect.Height);
            gpu.Context->FillRectangle(&r, (ID2D1Brush*)brush.Handle);
            brush.Dispose();
        }
        stopColl.Dispose();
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
        string fontFamily = "Geist",
        bool bold = false,
        bool italic = false,
        bool ellipsis = true)
    {
        if (string.IsNullOrEmpty(text)) return;
        var layout = cache.GetOrCreateLayout(text, fontFamily, fontSize, rect.Width, bold, italic, ellipsis);
        gpu.Context->DrawTextLayout(
            new Vector2D<float>(rect.X, rect.Y),
            (IDWriteTextLayout*)layout,
            (ID2D1Brush*)gpu.GetBrush(color.ToD2D()),
            DrawTextOptions.EnableColorFont);
    }
}
