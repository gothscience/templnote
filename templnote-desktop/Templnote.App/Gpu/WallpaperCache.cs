using System.Runtime.InteropServices;
using Silk.NET.Core.Native;
using Silk.NET.Direct2D;
using Silk.NET.Maths;

namespace Templnote.App.Gpu;

/// <summary>
/// Loads and caches the user's wallpaper image via Windows Imaging Component (WIC)
/// into an ID2D1Bitmap for hardware-accelerated UniformToFill rendering.
/// </summary>
public sealed unsafe class WallpaperCache : IDisposable
{
    private static readonly Guid CLSID_WICImagingFactory = new("cacaf262-9370-4615-a13b-9f5539da4c0a");
    private static readonly Guid IID_IWICImagingFactory = new("ec5ec8a9-c395-4314-9c77-54d7a935ff70");
    private static readonly Guid GUID_WICPixelFormat32bppPBGRA = new("6fddc324-4e03-4bfe-b185-3d77768dc910");

    private const int MaxEntries = 32;
    private readonly GpuDevice _gpu;
    private readonly Dictionary<string, (nint BitmapPtr, float Width, float Height)> _cache = new(StringComparer.OrdinalIgnoreCase);

    public WallpaperCache(GpuDevice gpu) => _gpu = gpu;

    private bool TryGetBitmap(string? path, out ID2D1Bitmap* bitmap, out float bmpW, out float bmpH)
    {
        bitmap = null;
        bmpW = 0;
        bmpH = 0;
        if (string.IsNullOrWhiteSpace(path) || !File.Exists(path)) return false;
        if (_cache.TryGetValue(path, out var entry))
        {
            bitmap = (ID2D1Bitmap*)entry.BitmapPtr;
            bmpW = entry.Width;
            bmpH = entry.Height;
            return bitmap is not null && bmpW > 0 && bmpH > 0;
        }
        if (_cache.Count >= MaxEntries) Clear();
        var loaded = LoadBitmap(path);
        if (loaded is null) return false;
        var size = loaded->GetSize();
        _cache[path] = ((nint)loaded, size.X, size.Y);
        bitmap = loaded;
        bmpW = size.X;
        bmpH = size.Y;
        return bmpW > 0 && bmpH > 0;
    }

    public void DrawThumbnail(string? path, GpuRect rect, float opacity = 1f)
    {
        if (!TryGetBitmap(path, out var bitmap, out _, out _)) return;
        var dest = new Box2D<float>(rect.X, rect.Y, rect.X + rect.Width, rect.Y + rect.Height);
        _gpu.Context->DrawBitmap(bitmap, &dest, opacity, BitmapInterpolationMode.Linear, null);
    }

    public bool DrawImageFit(string? path, GpuRect rect, float opacity = 1f)
    {
        if (!TryGetBitmap(path, out var bitmap, out var bmpW, out var bmpH)) return false;
        float scale = Math.Min(rect.Width / bmpW, rect.Height / bmpH);
        float drawW = bmpW * scale;
        float drawH = bmpH * scale;
        float drawX = rect.X + (rect.Width - drawW) * 0.5f;
        float drawY = rect.Y + (rect.Height - drawH) * 0.5f;
        var dest = new Box2D<float>(drawX, drawY, drawX + drawW, drawY + drawH);
        _gpu.Context->DrawBitmap(bitmap, &dest, opacity, BitmapInterpolationMode.Linear, null);
        return true;
    }

    public void Draw(string? path, float width, float height, float opacity = 0.85f)
    {
        if (!TryGetBitmap(path, out var bitmap, out var bmpW, out var bmpH)) return;

        // UniformToFill
        var scale = Math.Max(width / bmpW, height / bmpH);
        var drawW = bmpW * scale;
        var drawH = bmpH * scale;
        var dx = (width - drawW) * 0.5f;
        var dy = (height - drawH) * 0.5f;

        var dest = new Box2D<float>(dx, dy, dx + drawW, dy + drawH);
        var src = new Box2D<float>(0, 0, bmpW, bmpH);
        _gpu.Context->DrawBitmap(bitmap, &dest, opacity, BitmapInterpolationMode.Linear, &src);
    }

    public (float Width, float Height) DrawAt(string? path, GpuRect bounds)
    {
        if (!TryGetBitmap(path, out var bitmap, out var bmpW, out var bmpH)) return (0, 0);
        var aspect = bmpH / bmpW;
        var drawW = bounds.Width;
        var drawH = Math.Min(360f, drawW * aspect);
        var dest = new Box2D<float>(bounds.X, bounds.Y, bounds.X + drawW, bounds.Y + drawH);
        var src = new Box2D<float>(0, 0, bmpW, bmpH);
        _gpu.Context->DrawBitmap(bitmap, &dest, 1f, BitmapInterpolationMode.Linear, &src);
        return (drawW, drawH);
    }

    private ID2D1Bitmap* LoadBitmap(string path)
    {
        if (CoCreateInstance(CLSID_WICImagingFactory, 0, 1, IID_IWICImagingFactory, out var factory) < 0 || factory == 0)
            return null;

        nint decoder = 0, frame = 0, converter = 0;
        try
        {
            var fVtbl = *(nint**)factory;
            // IWICImagingFactory::CreateDecoderFromFilename = slot 3
            var createDecoder = (delegate* unmanaged[Stdcall]<nint, char*, nint, uint, int, out nint, int>)fVtbl[3];
            fixed (char* pPath = path)
            {
                if (createDecoder(factory, pPath, 0, 0x80000000u /*GENERIC_READ*/, 0, out decoder) < 0)
                    return null;
            }

            var dVtbl = *(nint**)decoder;
            // IWICBitmapDecoder::GetFrame = slot 13
            var getFrame = (delegate* unmanaged[Stdcall]<nint, uint, out nint, int>)dVtbl[13];
            if (getFrame(decoder, 0, out frame) < 0) return null;

            // IWICImagingFactory::CreateFormatConverter = slot 10
            var createConv = (delegate* unmanaged[Stdcall]<nint, out nint, int>)fVtbl[10];
            if (createConv(factory, out converter) < 0) return null;

            var cVtbl = *(nint**)converter;
            // IWICFormatConverter::Initialize = slot 8
            var initConv = (delegate* unmanaged[Stdcall]<nint, nint, in Guid, int, nint, double, int, int>)cVtbl[8];
            if (initConv(converter, frame, GUID_WICPixelFormat32bppPBGRA, 0, 0, 0.0, 0) < 0) return null;

            ID2D1Bitmap* result = null;
            if (_gpu.Context->CreateBitmapFromWicBitmap((IWICBitmapSource*)converter, (BitmapProperties*)null, &result) >= 0)
                return result;
            return null;
        }
        finally
        {
            DWriteCom.Release(converter);
            DWriteCom.Release(frame);
            DWriteCom.Release(decoder);
            DWriteCom.Release(factory);
        }
    }

    private void Clear()
    {
        foreach (var entry in _cache.Values)
            if (entry.BitmapPtr != 0) ((ID2D1Bitmap*)entry.BitmapPtr)->Release();
        _cache.Clear();
    }

    public void Dispose() => Clear();

    [DllImport("ole32.dll")]
    private static extern int CoCreateInstance(in Guid rclsid, nint pUnkOuter, uint dwClsContext, in Guid riid, out nint ppv);
}
