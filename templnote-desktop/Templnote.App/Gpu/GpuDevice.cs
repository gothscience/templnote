using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Silk.NET.Core.Native;
using Silk.NET.Direct2D;
using Silk.NET.Direct3D11;
using Silk.NET.DXGI;
using Silk.NET.Maths;
using D2D = Silk.NET.Direct2D;
using D3D11 = Silk.NET.Direct3D11;
using DXGI = Silk.NET.DXGI;

namespace Templnote.App.Gpu;

/// <summary>
/// Owns the Direct3D 11 device, DXGI flip-model swapchain, Direct2D device
/// context, and DirectWrite factory for hardware-accelerated 2D + text rendering.
/// </summary>
public sealed unsafe class GpuDevice : IDisposable
{
    private readonly D3D11.D3D11 _d3d11;
    private readonly DXGI.DXGI _dxgi;
    private readonly D2D.D2D _d2d;

    private ComPtr<ID3D11Device> _d3dDevice;
    private ComPtr<ID3D11DeviceContext> _d3dContext;
    private ComPtr<IDXGISwapChain1> _swapChain;
    private ComPtr<ID2D1Factory1> _d2dFactory;
    private ComPtr<ID2D1Device> _d2dDevice;
    private ComPtr<ID2D1DeviceContext> _d2dContext;
    private ComPtr<ID2D1Bitmap1> _targetBitmap;
    private ComPtr<ID2D1Bitmap1> _uiTargetBitmap;
    private ComPtr<ID2D1Bitmap1> _downsampleBitmap;
    private ComPtr<ID2D1Bitmap1> _effectBitmap;
    private int _ssaa = 1;
    private ComPtr<ID2D1Effect> _colorEffect;
    private ComPtr<ID2D1ColorContext> _srgbContext;
    private ComPtr<ID2D1ColorContext> _scrgbContext;
    private bool _useColorManagement;
    private nint _dwriteFactory;
    private nint _textRenderingParams;
    private nint _fontCollection;
    private List<string> _fontFamilies = new();
    private nint _dcompDevice;
    private nint _dcompTarget;
    private nint _dcompVisual;
    private ComPtr<ID2D1SolidColorBrush> _sharedBrush;
    private readonly Dictionary<uint, ComPtr<ID2D1SolidColorBrush>> _effectBrushes = new();

    private uint _width = 1200;
    private uint _height = 800;
    private float _dpi = 96f;
    private float _actualDpi = 96f;
    private float _uiScale = 1f;

    public GpuDevice(nint hwnd, uint width, uint height, float dpi, float uiScale = 1f)
    {
        _width = Math.Max(1, width);
        _height = Math.Max(1, height);
        _actualDpi = Math.Max(96f, dpi);
        _uiScale = Math.Clamp(uiScale, 0.8f, 1.6f);
        _dpi = _actualDpi * _uiScale;

#pragma warning disable CS0618
        _d3d11 = D3D11.D3D11.GetApi();
        _dxgi = DXGI.DXGI.GetApi();
#pragma warning restore CS0618
        _d2d = D2D.D2D.GetApi();

        CreateDeviceAndSwapChain(hwnd);
        CreateD2DResources();
        CreateSwapChainTarget();
        CreateUiTarget();
    }

    public ID2D1DeviceContext* Context => _d2dContext.Handle;
    public ID2D1Factory1* Factory => _d2dFactory.Handle;
    public nint DWrite => _dwriteFactory;
    /// <summary>
    /// The system DirectWrite font collection shared by all text formats,
    /// or 0 if it could not be created (DirectWrite falls back internally).
    /// </summary>
    public nint FontCollection => _fontCollection;
    /// <summary>Sorted family names of every font installed on the system.</summary>
    public IReadOnlyList<string> FontFamilies => _fontFamilies;
    public float Dpi => _dpi;
    public float LogicalWidth => _width * 96f / _dpi;
    public float LogicalHeight => _height * 96f / _dpi;

    private void CreateDeviceAndSwapChain(nint hwnd)
    {
        var flags = (uint)CreateDeviceFlag.BgraSupport;
        D3DFeatureLevel featureLevel = D3DFeatureLevel.Level110;
        SilkMarshal.ThrowHResult(_d3d11.CreateDevice(
            (IDXGIAdapter*)null,
            D3DDriverType.Hardware,
            0,
            flags,
            &featureLevel,
            1,
            D3D11.D3D11.SdkVersion,
            _d3dDevice.GetAddressOf(),
            null,
            _d3dContext.GetAddressOf()));

        using var dxgiDevice = _d3dDevice.QueryInterface<IDXGIDevice>();
        ComPtr<IDXGIAdapter> adapter = default;
        SilkMarshal.ThrowHResult(dxgiDevice.GetAdapter(ref adapter));
        ComPtr<IDXGIFactory2> factory = default;
        var factoryGuid = IDXGIFactory2.Guid;
        SilkMarshal.ThrowHResult(adapter.GetParent(&factoryGuid, (void**)&factory));

        var desc = new SwapChainDesc1
        {
            Width = _width,
            Height = _height,
            Format = Format.FormatR16G16B16A16Float,
            Stereo = 0,
            SampleDesc = new SampleDesc(1, 0),
            BufferUsage = DXGI.DXGI.UsageRenderTargetOutput,
            BufferCount = 2,
            Scaling = Scaling.Stretch,
            SwapEffect = SwapEffect.FlipDiscard,
            AlphaMode = DXGI.AlphaMode.Ignore
        };

        SilkMarshal.ThrowHResult(factory.CreateSwapChainForComposition(
            (IUnknown*)_d3dDevice.Handle,
            &desc,
            (IDXGIOutput*)null,
            _swapChain.GetAddressOf()));

        SilkMarshal.ThrowHResult(DCompCom.DCompositionCreateDevice((nint)dxgiDevice.Handle, DCompCom.IID_IDCompositionDevice, out _dcompDevice));
        SilkMarshal.ThrowHResult(DCompCom.CreateTargetForHwnd(_dcompDevice, hwnd, true, out _dcompTarget));
        SilkMarshal.ThrowHResult(DCompCom.CreateVisual(_dcompDevice, out _dcompVisual));
        SilkMarshal.ThrowHResult(DCompCom.VisualSetContent(_dcompVisual, (nint)_swapChain.Handle));
        SilkMarshal.ThrowHResult(DCompCom.TargetSetRoot(_dcompTarget, _dcompVisual));
        SilkMarshal.ThrowHResult(DCompCom.Commit(_dcompDevice));

        adapter.Dispose();
        factory.Dispose();
    }

    private void CreateD2DResources()
    {
        var options = new FactoryOptions { DebugLevel = DebugLevel.None };
        var factoryGuid = ID2D1Factory1.Guid;
        SilkMarshal.ThrowHResult(_d2d.D2D1CreateFactory(
            FactoryType.SingleThreaded,
            &factoryGuid,
            &options,
            (void**)_d2dFactory.GetAddressOf()));

        using var dxgiDevice = _d3dDevice.QueryInterface<IDXGIDevice>();
        SilkMarshal.ThrowHResult(_d2dFactory.CreateDevice(dxgiDevice, ref _d2dDevice));
        SilkMarshal.ThrowHResult(_d2dDevice.CreateDeviceContext(DeviceContextOptions.None, ref _d2dContext));

        SilkMarshal.ThrowHResult(DWriteCom.DWriteCreateFactory(0, DWriteCom.IID_IDWriteFactory, out _dwriteFactory));

        CreateFontCollection();
        CreateTextRenderingParams();

        var white = new D3Dcolorvalue(1f, 1f, 1f, 1f);
        SilkMarshal.ThrowHResult(_d2dContext.CreateSolidColorBrush(&white, null, ref _sharedBrush));

        CreateColorManagement();
    }

    /// <summary>
    /// Grabs the system font collection and enumerates its families for the
    /// settings font dropdowns. Guarantees the default families are present
    /// even if enumeration partially fails.
    /// </summary>
    private void CreateFontCollection()
    {
        try
        {
            if (DWriteCom.GetSystemFontCollection(_dwriteFactory, out var collection) >= 0
                && collection != 0)
            {
                _fontCollection = collection;
                _fontFamilies = DWriteCom.EnumerateFontFamilies(collection);
            }
        }
        catch (Exception ex)
        {
            Diagnostics.Error("System font collection unavailable", ex);
            _fontCollection = 0;
        }

        foreach (var fallback in new[] { Win32.GetSystemDefaultFontFace(), "Georgia", "Consolas" })
        {
            if (!_fontFamilies.Contains(fallback, StringComparer.OrdinalIgnoreCase))
                _fontFamilies.Add(fallback);
        }
        _fontFamilies.Sort(StringComparer.OrdinalIgnoreCase);
    }

    /// <summary>
    /// Uses grayscale antialiasing with DirectWrite's default rendering mode
    /// for all text. ClearType's horizontal-only subpixel rendering made
    /// curves and diagonals look uneven/fringed; DEFAULT lets DirectWrite
    /// pick the recommended mode per font/size (symmetric smoothing at
    /// larger sizes, crisper hinting at small sizes), and the gamma/contrast
    /// values â€” including grayscale enhanced contrast â€” come from the
    /// display's calibrated monitor parameters, matching GPUI/Zed.
    /// </summary>
    private void CreateTextRenderingParams()
    {
        var gamma = 1.8f;
        var enhancedContrast = 0.5f;
        var grayscaleEnhancedContrast = 1.0f;
        if (DWriteCom.CreateRenderingParams(_dwriteFactory, out var monitorParams) >= 0 && monitorParams != 0)
        {
            gamma = DWriteCom.GetGamma(monitorParams);
            enhancedContrast = DWriteCom.GetEnhancedContrast(monitorParams);
            grayscaleEnhancedContrast = DWriteCom.GetGrayscaleEnhancedContrast(monitorParams, grayscaleEnhancedContrast);
            DWriteCom.Release(monitorParams);
        }

        const float clearTypeLevel = 1.0f;
        const int pixelGeometryRgb = 1;
        const int renderingModeDefault = 0; // DWRITE_RENDERING_MODE_DEFAULT (recommended per font/size)

        if (DWriteCom.CreateCustomRenderingParams(
                _dwriteFactory, gamma, enhancedContrast, grayscaleEnhancedContrast,
                clearTypeLevel, pixelGeometryRgb, renderingModeDefault, out var renderingParams) >= 0
            && renderingParams != 0)
        {
            _textRenderingParams = renderingParams;
            _d2dContext.SetTextRenderingParams((IDWriteRenderingParams*)renderingParams);
        }

        _d2dContext.SetTextAntialiasMode(TextAntialiasMode.Grayscale);
    }

    /// <summary>
    /// Sets up the sRGB -&gt; scRGB color management effect used to composite the
    /// 8-bit sRGB UI surface onto the floating-point scRGB swap chain. Rendering the
    /// UI into an 8-bit sRGB surface keeps text antialiasing (and all other
    /// alpha blending) in gamma space, which avoids the thin, harsh glyphs produced
    /// by blending in linear light directly on the scRGB target.
    /// </summary>
    private void CreateColorManagement()
    {
        try
        {
            SilkMarshal.ThrowHResult(_d2dContext.CreateColorContext(
                ColorSpace.Srgb, (byte*)null, 0, _srgbContext.GetAddressOf()));
            SilkMarshal.ThrowHResult(_d2dContext.CreateColorContext(
                ColorSpace.Scrgb, (byte*)null, 0, _scrgbContext.GetAddressOf()));

            var clsid = new Guid("1A28524C-FDD6-4AA4-AE8F-837EB8267B37"); // CLSID_D2D1ColorManagement
            SilkMarshal.ThrowHResult(_d2dContext.CreateEffect(&clsid, _colorEffect.GetAddressOf()));

            SetEffectColorContext(0, _srgbContext.Handle);   // SourceColorContext
            SetEffectColorContext(2, _scrgbContext.Handle);  // DestinationColorContext
            SetEffectEnum(4, 1);                             // AlphaMode = Premultiplied
            SetEffectEnum(5, 2);                             // Quality = Best (needed for scRGB)

            _useColorManagement = true;
        }
        catch (Exception ex)
        {
            // If effects are unavailable, fall back to drawing the sRGB surface directly.
            // This path bypasses color management and lifts all colors, so log it.
            Diagnostics.Error("ColorManagement effect unavailable; falling back to direct draw", ex);
            _useColorManagement = false;
            _colorEffect.Dispose();
            _colorEffect = default;
            _srgbContext.Dispose();
            _srgbContext = default;
            _scrgbContext.Dispose();
            _scrgbContext = default;
        }
    }

    private void SetEffectColorContext(uint index, ID2D1ColorContext* context)
    {
        ID2D1ColorContext* value = context;
        SilkMarshal.ThrowHResult(_colorEffect.Handle->SetValue(
            index, PropertyType.ColorContext, (byte*)&value, (uint)sizeof(ID2D1ColorContext*)));
    }

    private void SetEffectEnum(uint index, int value)
    {
        SilkMarshal.ThrowHResult(_colorEffect.Handle->SetValue(
            index, PropertyType.Enum, (byte*)&value, sizeof(int)));
    }

    private void CreateSwapChainTarget()
    {
        ComPtr<IDXGISurface> surface = default;
        var surfGuid = IDXGISurface.Guid;
        SilkMarshal.ThrowHResult(_swapChain.GetBuffer(0, &surfGuid, (void**)&surface));

        var props = new BitmapProperties1
        {
            PixelFormat = new D2D.PixelFormat(Format.FormatR16G16B16A16Float, D2D.AlphaMode.Premultiplied),
            DpiX = _dpi,
            DpiY = _dpi,
            BitmapOptions = BitmapOptions.Target | BitmapOptions.CannotDraw
        };

        SilkMarshal.ThrowHResult(_d2dContext.CreateBitmapFromDxgiSurface(surface, &props, ref _targetBitmap));
        _d2dContext.SetTarget((ID2D1Image*)_targetBitmap.Handle);
        _d2dContext.SetDpi(_dpi, _dpi);
        surface.Dispose();
    }

    /// <summary>
    /// Creates the offscreen 8-bit sRGB surface the UI is rendered into. Its results
    /// are color-managed to scRGB and composited onto the floating-point swap chain.
    /// </summary>
    private void CreateUiTarget()
    {
        _d2dContext.SetTarget((ID2D1Image*)null);
        _uiTargetBitmap.Dispose();
        _uiTargetBitmap = default;
        _downsampleBitmap.Dispose();
        _downsampleBitmap = default;
        _effectBitmap.Dispose();
        _effectBitmap = default;

        // Supersample the UI surface (up to 4x) and downsample in halving
        // passes at composite time. Glyphs rasterize at ~4x ppem where
        // hinting/ClearType artifacts vanish, giving smooth curves for
        // every font. Capped so very large windows stay within sane memory.
        _ssaa = ComputeSsaa(_width, _height);

        CreateSurfaceBitmap(
            _width * (uint)_ssaa, _height * (uint)_ssaa,
            Format.FormatB8G8R8A8Unorm, _dpi * _ssaa, ref _uiTargetBitmap);

        if (_ssaa >= 4)
        {
            CreateSurfaceBitmap(
                _width * 2, _height * 2,
                Format.FormatR16G16B16A16Float, _dpi * 2f, ref _downsampleBitmap);
        }

        if (_useColorManagement && _ssaa > 1)
        {
            // Realize the color-management effect into a bitmap with known DPI
            // at the UI surface resolution. Drawing the raw effect output into
            // a different-DPI target mis-maps its DIP size and zooms the image.
            CreateSurfaceBitmap(
                _width * (uint)_ssaa, _height * (uint)_ssaa,
                Format.FormatR16G16B16A16Float, _dpi * _ssaa, ref _effectBitmap);
        }

        if (_useColorManagement && _colorEffect.Handle is not null)
            _colorEffect.Handle->SetInput(0, (ID2D1Image*)_uiTargetBitmap.Handle, true);
    }

    private static int ComputeSsaa(uint width, uint height)
    {
        const long maxPixels = 33_000_000;
        long pixels = (long)width * height;
        int ss = 4;
        while (ss > 1 && (pixels * ss * ss > maxPixels || width * (uint)ss > 16384 || height * (uint)ss > 16384))
            ss--;
        return ss;
    }

    private void CreateSurfaceBitmap(uint width, uint height, Format format, float dpi, ref ComPtr<ID2D1Bitmap1> slot)
    {
        var texDesc = new Texture2DDesc
        {
            Width = width,
            Height = height,
            MipLevels = 1,
            ArraySize = 1,
            Format = format,
            SampleDesc = new SampleDesc(1, 0),
            Usage = Usage.Default,
            BindFlags = (uint)BindFlag.ShaderResource | (uint)BindFlag.RenderTarget,
            CPUAccessFlags = 0,
            MiscFlags = 0
        };

        ComPtr<ID3D11Texture2D> texture = default;
        SilkMarshal.ThrowHResult(_d3dDevice.CreateTexture2D(
            &texDesc, (SubresourceData*)null, texture.GetAddressOf()));

        using var surface = texture.QueryInterface<IDXGISurface>();
        var props = new BitmapProperties1
        {
            PixelFormat = new D2D.PixelFormat(format, D2D.AlphaMode.Premultiplied),
            DpiX = dpi,
            DpiY = dpi,
            BitmapOptions = BitmapOptions.Target
        };

        SilkMarshal.ThrowHResult(_d2dContext.CreateBitmapFromDxgiSurface(
            surface, &props, slot.GetAddressOf()));
        texture.Dispose();
    }

    public void Resize(uint width, uint height, float dpi, bool force = false)
    {
        width = Math.Max(1, width);
        height = Math.Max(1, height);
        _actualDpi = Math.Max(96f, dpi);
        var effectiveDpi = _actualDpi * _uiScale;
        if (!force && _width == width && _height == height && Math.Abs(_dpi - effectiveDpi) < 0.1f) return;

        _width = width;
        _height = height;
        _dpi = effectiveDpi;

        _d2dContext.SetTarget((ID2D1Image*)null);
        _targetBitmap.Dispose();
        _targetBitmap = default;

        SilkMarshal.ThrowHResult(_swapChain.ResizeBuffers(0, _width, _height, Format.FormatUnknown, 0));
        CreateSwapChainTarget();
        CreateUiTarget();
        if (_dcompDevice != 0) DCompCom.Commit(_dcompDevice);
    }

    /// <summary>
    /// Applies the UI display scale by adjusting the effective DPI, so fonts
    /// and spacing grow together exactly like Windows display scaling.
    /// </summary>
    public void SetUiScale(float scale)
    {
        scale = Math.Clamp(scale, 0.8f, 1.6f);
        if (Math.Abs(_uiScale - scale) < 0.001f) return;
        _uiScale = scale;
        Resize(_width, _height, _actualDpi, force: true);
    }

    public float UiScale => _uiScale;

    public void BeginFrame(D3Dcolorvalue clearColor)
    {
        _d2dContext.SetTarget((ID2D1Image*)_uiTargetBitmap.Handle);
        var dpi = _dpi * _ssaa;
        _d2dContext.SetDpi(dpi, dpi);
        _d2dContext.BeginDraw();
        _d2dContext.Clear(&clearColor);
    }

    public void EndFrame()
    {
        var hr = _d2dContext.EndDraw((ulong*)null, (ulong*)null);
        if (hr < 0) return;

        ID2D1Image* effectOutput = null;
        ID2D1Image* source;
        if (_useColorManagement && _colorEffect.Handle is not null)
        {
            _colorEffect.Handle->GetOutput(&effectOutput);
            source = effectOutput is not null ? effectOutput : (ID2D1Image*)_uiTargetBitmap.Handle;
        }
        else
        {
            source = (ID2D1Image*)_uiTargetBitmap.Handle;
        }

        var identity = Matrix3X2<float>.Identity;
        // Explicit destination rectangles: effect-output DPI is not reliable,
        // so never rely on the source image's reported DIP size for scaling.
        var destRect = new Box2D<float>(0f, 0f, LogicalWidth, LogicalHeight);

        // Realize the color-managed output into a known-DPI bitmap first when
        // supersampling (see CreateUiTarget); downsample passes then operate
        // on a bitmap whose DIP size is exact.
        if (effectOutput is not null && _ssaa > 1 && _effectBitmap.Handle is not null)
        {
            _d2dContext.SetTarget((ID2D1Image*)_effectBitmap.Handle);
            var ssDpi = _dpi * _ssaa;
            _d2dContext.SetDpi(ssDpi, ssDpi);
            _d2dContext.SetTransform(&identity);
            _d2dContext.BeginDraw();
            var eClear = new D3Dcolorvalue(0f, 0f, 0f, 1f);
            _d2dContext.Clear(&eClear);
            _d2dContext.DrawImage(effectOutput, (Vector2D<float>*)null, &destRect,
                InterpolationMode.Linear, CompositeMode.SourceOver);
            hr = _d2dContext.EndDraw((ulong*)null, (ulong*)null);
            DWriteCom.Release((nint)effectOutput);
            effectOutput = null;
            if (hr < 0) return;
            source = (ID2D1Image*)_effectBitmap.Handle;
        }

        // Downsample pass 1 (4x -> 2x) when supersampling: a 2x linear
        // minification averages each 2x2 block, approximating analytic coverage.
        if (_ssaa >= 4 && _downsampleBitmap.Handle is not null)
        {
            _d2dContext.SetTarget((ID2D1Image*)_downsampleBitmap.Handle);
            _d2dContext.SetDpi(_dpi * 2f, _dpi * 2f);
            _d2dContext.SetTransform(&identity);
            _d2dContext.BeginDraw();
            var dsClear = new D3Dcolorvalue(0f, 0f, 0f, 1f);
            _d2dContext.Clear(&dsClear);
            _d2dContext.DrawImage(source, (Vector2D<float>*)null, &destRect,
                InterpolationMode.Linear, CompositeMode.SourceOver);
            hr = _d2dContext.EndDraw((ulong*)null, (ulong*)null);
            if (effectOutput is not null)
            {
                DWriteCom.Release((nint)effectOutput);
                effectOutput = null;
            }
            if (hr < 0) return;
            source = (ID2D1Image*)_downsampleBitmap.Handle;
        }

        // Final composite onto the scRGB swap chain (with pass 2 of the
        // downsample when supersampling: 2x -> 1x linear minification).
        var interpolation = _ssaa > 1 ? InterpolationMode.Linear
            : effectOutput is not null ? InterpolationMode.NearestNeighbor : InterpolationMode.Linear;
        _d2dContext.SetTarget((ID2D1Image*)_targetBitmap.Handle);
        _d2dContext.SetDpi(_dpi, _dpi);
        _d2dContext.SetTransform(&identity);
        _d2dContext.BeginDraw();
        var opaqueBlack = new D3Dcolorvalue(0f, 0f, 0f, 1f);
        _d2dContext.Clear(&opaqueBlack);
        if (source is not null)
        {
            _d2dContext.DrawImage(source, (Vector2D<float>*)null, &destRect,
                interpolation, CompositeMode.SourceOver);
        }

        hr = _d2dContext.EndDraw((ulong*)null, (ulong*)null);
        if (effectOutput is not null)
            DWriteCom.Release((nint)effectOutput);
        if (hr >= 0)
        {
            _swapChain.Present(1, 0);
            if (_dcompDevice != 0) DCompCom.Commit(_dcompDevice);
        }
    }

    public ID2D1SolidColorBrush* GetBrush(D3Dcolorvalue color)
    {
        _sharedBrush.SetColor(&color);
        return _sharedBrush.Handle;
    }

    public ID2D1SolidColorBrush* GetEffectBrush(D3Dcolorvalue color)
    {
        var key = ((uint)(Math.Clamp(color.R, 0f, 1f) * 255f) << 24)
                | ((uint)(Math.Clamp(color.G, 0f, 1f) * 255f) << 16)
                | ((uint)(Math.Clamp(color.B, 0f, 1f) * 255f) << 8)
                | (uint)(Math.Clamp(color.A, 0f, 1f) * 255f);
        if (!_effectBrushes.TryGetValue(key, out var brush))
        {
            SilkMarshal.ThrowHResult(_d2dContext.CreateSolidColorBrush(&color, null, ref brush));
            _effectBrushes[key] = brush;
        }
        return brush.Handle;
    }

    public void Dispose()
    {
        GpuDraw.ReleaseDeviceResources();
        _d2dContext.SetTarget((ID2D1Image*)null);
        foreach (var b in _effectBrushes.Values)
            b.Dispose();
        _effectBrushes.Clear();
        _sharedBrush.Dispose();
        _targetBitmap.Dispose();
        _uiTargetBitmap.Dispose();
        _downsampleBitmap.Dispose();
        _effectBitmap.Dispose();
        _colorEffect.Dispose();
        _srgbContext.Dispose();
        _scrgbContext.Dispose();
        DWriteCom.Release(_textRenderingParams);
        _textRenderingParams = 0;
        DWriteCom.Release(_fontCollection);
        _fontCollection = 0;
        DWriteCom.Release(_dwriteFactory);
        _dwriteFactory = 0;
        DWriteCom.Release(_dcompVisual);
        DWriteCom.Release(_dcompTarget);
        DWriteCom.Release(_dcompDevice);
        _dcompVisual = _dcompTarget = _dcompDevice = 0;
        _d2dContext.Dispose();
        _d2dDevice.Dispose();
        _d2dFactory.Dispose();
        _swapChain.Dispose();
        _d3dContext.Dispose();
        _d3dDevice.Dispose();
        _d2d.Dispose();
        _dxgi.Dispose();
        _d3d11.Dispose();
    }
}

