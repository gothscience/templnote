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
    private nint _dwriteFactory;
    private nint _dcompDevice;
    private nint _dcompTarget;
    private nint _dcompVisual;
    private ComPtr<ID2D1SolidColorBrush> _sharedBrush;
    private readonly Dictionary<uint, ComPtr<ID2D1SolidColorBrush>> _effectBrushes = new();

    private uint _width = 1200;
    private uint _height = 800;
    private float _dpi = 96f;

    public GpuDevice(nint hwnd, uint width, uint height, float dpi)
    {
        _width = Math.Max(1, width);
        _height = Math.Max(1, height);
        _dpi = Math.Max(96f, dpi);

#pragma warning disable CS0618
        _d3d11 = D3D11.D3D11.GetApi();
        _dxgi = DXGI.DXGI.GetApi();
#pragma warning restore CS0618
        _d2d = D2D.D2D.GetApi();

        CreateDeviceAndSwapChain(hwnd);
        CreateD2DResources();
        CreateSwapChainTarget();
    }

    public ID2D1DeviceContext* Context => _d2dContext.Handle;
    public ID2D1Factory1* Factory => _d2dFactory.Handle;
    public nint DWrite => _dwriteFactory;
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
            Format = Format.FormatB8G8R8A8Unorm,
            Stereo = 0,
            SampleDesc = new SampleDesc(1, 0),
            BufferUsage = DXGI.DXGI.UsageRenderTargetOutput,
            BufferCount = 2,
            Scaling = Scaling.Stretch,
            SwapEffect = SwapEffect.FlipDiscard,
            AlphaMode = DXGI.AlphaMode.Premultiplied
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

        var white = new D3Dcolorvalue(1f, 1f, 1f, 1f);
        SilkMarshal.ThrowHResult(_d2dContext.CreateSolidColorBrush(&white, null, ref _sharedBrush));
    }

    [DllImport("dwrite.dll")]
    private static extern int DWriteCreateFactory(DWriteFactoryType factoryType, Guid* iid, void** factory);

    private enum DWriteFactoryType { Shared = 0, Isolated = 1 }

    private void CreateSwapChainTarget()
    {
        ComPtr<IDXGISurface> surface = default;
        var surfGuid = IDXGISurface.Guid;
        SilkMarshal.ThrowHResult(_swapChain.GetBuffer(0, &surfGuid, (void**)&surface));

        var props = new BitmapProperties1
        {
            PixelFormat = new D2D.PixelFormat(Format.FormatB8G8R8A8Unorm, D2D.AlphaMode.Premultiplied),
            DpiX = _dpi,
            DpiY = _dpi,
            BitmapOptions = BitmapOptions.Target | BitmapOptions.CannotDraw
        };

        SilkMarshal.ThrowHResult(_d2dContext.CreateBitmapFromDxgiSurface(surface, &props, ref _targetBitmap));
        _d2dContext.SetTarget((ID2D1Image*)_targetBitmap.Handle);
        _d2dContext.SetDpi(_dpi, _dpi);
        surface.Dispose();
    }

    public void Resize(uint width, uint height, float dpi)
    {
        width = Math.Max(1, width);
        height = Math.Max(1, height);
        dpi = Math.Max(96f, dpi);
        if (_width == width && _height == height && Math.Abs(_dpi - dpi) < 0.1f) return;

        _width = width;
        _height = height;
        _dpi = dpi;

        _d2dContext.SetTarget((ID2D1Image*)null);
        _targetBitmap.Dispose();
        _targetBitmap = default;

        SilkMarshal.ThrowHResult(_swapChain.ResizeBuffers(0, _width, _height, Format.FormatUnknown, 0));
        CreateSwapChainTarget();
        if (_dcompDevice != 0) DCompCom.Commit(_dcompDevice);
    }

    public void BeginFrame(D3Dcolorvalue clearColor)
    {
        _d2dContext.BeginDraw();
        _d2dContext.Clear(&clearColor);
    }

    public void EndFrame()
    {
        var hr = _d2dContext.EndDraw((ulong*)null, (ulong*)null);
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
        _d2dContext.SetTarget((ID2D1Image*)null);
        foreach (var b in _effectBrushes.Values)
            b.Dispose();
        _effectBrushes.Clear();
        _sharedBrush.Dispose();
        _targetBitmap.Dispose();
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
