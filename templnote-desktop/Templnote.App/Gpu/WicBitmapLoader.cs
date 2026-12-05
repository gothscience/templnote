using System.Runtime.InteropServices;
using Silk.NET.Direct2D;
using Silk.NET.Maths;

namespace Templnote.App.Gpu;

/// <summary>
/// Shared WIC bitmap loader and smooth Direct2D image drawer with a single persistent
/// IWICImagingFactory so WallpaperCache and FluentEmojiCache share one COM pipeline.
/// </summary>
internal sealed unsafe class WicBitmapLoader : IDisposable
{
    private static readonly Guid CLSID_WICImagingFactory = new("cacaf262-9370-4615-a13b-9f5539da4c0a");
    private static readonly Guid IID_IWICImagingFactory = new("ec5ec8a9-c395-4314-9c77-54d7a935ff70");
    private static readonly Guid GUID_WICPixelFormat32bppPBGRA = new("6fddc324-4e03-4bfe-b185-3d77768dc910");

    private nint _wicFactory;

    private nint EnsureWicFactory()
    {
        if (_wicFactory != 0) return _wicFactory;
        if (CoCreateInstance(CLSID_WICImagingFactory, 0, 1, IID_IWICImagingFactory, out var factory) < 0 || factory == 0)
            return 0;
        _wicFactory = factory;
        return _wicFactory;
    }

    public ID2D1Bitmap* LoadBitmap(GpuDevice gpu, string path)
    {
        var factory = EnsureWicFactory();
        if (factory == 0) return null;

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

            var imageProps = new BitmapProperties
            {
                // The UI renders into an 8-bit sRGB surface, so WIC's PBGRA bytes
                // (sRGB-encoded) should be interpreted as plain UNORM values.
                PixelFormat = new PixelFormat(Silk.NET.DXGI.Format.FormatB8G8R8A8Unorm, AlphaMode.Premultiplied),
                DpiX = 96f,
                DpiY = 96f
            };
            ID2D1Bitmap* result = null;
            if (gpu.Context->CreateBitmapFromWicBitmap((IWICBitmapSource*)converter, &imageProps, &result) >= 0)
                return result;
            if (gpu.Context->CreateBitmapFromWicBitmap((IWICBitmapSource*)converter, (BitmapProperties*)null, &result) >= 0)
                return result;
            return null;
        }
        finally
        {
            DWriteCom.Release(converter);
            DWriteCom.Release(frame);
            DWriteCom.Release(decoder);
        }
    }

    public static void DrawImageSmooth(
        GpuDevice gpu,
        ID2D1Bitmap* bitmap,
        float drawX,
        float drawY,
        float scaleX,
        float scaleY,
        Box2D<float>* srcRect = null,
        Vector2D<float>* targetOffset = null)
    {
        Matrix3X2<float> prevXform = default;
        gpu.Context->GetTransform(&prevXform);
        var prevSys = new System.Numerics.Matrix3x2(
            prevXform.M11, prevXform.M12,
            prevXform.M21, prevXform.M22,
            prevXform.M31, prevXform.M32);
        var localSys = System.Numerics.Matrix3x2.CreateScale(scaleX, scaleY) *
                       System.Numerics.Matrix3x2.CreateTranslation(drawX, drawY);
        var combinedSys = localSys * prevSys;
        var combined = new Matrix3X2<float>(
            combinedSys.M11, combinedSys.M12,
            combinedSys.M21, combinedSys.M22,
            combinedSys.M31, combinedSys.M32);
        var interp = Math.Min(scaleX, scaleY) < 0.7f
            ? InterpolationMode.MultiSampleLinear
            : InterpolationMode.HighQualityCubic;
        gpu.Context->SetTransform(&combined);
        gpu.Context->DrawImage((ID2D1Image*)bitmap, targetOffset, srcRect, interp, CompositeMode.SourceOver);
        gpu.Context->SetTransform(&prevXform);
    }

    public void Dispose()
    {
        if (_wicFactory != 0)
        {
            DWriteCom.Release(_wicFactory);
            _wicFactory = 0;
        }
    }

    [DllImport("ole32.dll")]
    private static extern int CoCreateInstance(
        in Guid rclsid,
        nint pUnkOuter,
        uint dwClsContext,
        in Guid riid,
        out nint ppv);
}
