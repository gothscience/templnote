using System.Runtime.InteropServices;

namespace Templnote.App.Gpu;

internal static unsafe class DCompCom
{
    public static readonly Guid IID_IDCompositionDevice = new("C37EA93A-E7AA-450D-B16F-9746CB0407F3");

    [DllImport("dcomp.dll")]
    public static extern int DCompositionCreateDevice(nint dxgiDevice, in Guid iid, out nint dcompositionDevice);

    public static int CreateTargetForHwnd(nint device, nint hwnd, bool topmost, out nint target)
    {
        var vtbl = *(nint**)device;
        // IDCompositionDevice::CreateTargetForHwnd is vtable slot 6
        return ((delegate* unmanaged[Stdcall]<nint, nint, int, out nint, int>)vtbl[6])(
            device, hwnd, topmost ? 1 : 0, out target);
    }

    public static int CreateVisual(nint device, out nint visual)
    {
        var vtbl = *(nint**)device;
        // IDCompositionDevice::CreateVisual is vtable slot 7
        return ((delegate* unmanaged[Stdcall]<nint, out nint, int>)vtbl[7])(device, out visual);
    }

    public static int Commit(nint device)
    {
        var vtbl = *(nint**)device;
        // IDCompositionDevice::Commit is vtable slot 3
        return ((delegate* unmanaged[Stdcall]<nint, int>)vtbl[3])(device);
    }

    public static int TargetSetRoot(nint target, nint visual)
    {
        var vtbl = *(nint**)target;
        // IDCompositionTarget::SetRoot is vtable slot 3
        return ((delegate* unmanaged[Stdcall]<nint, nint, int>)vtbl[3])(target, visual);
    }

    public static int VisualSetContent(nint visual, nint content)
    {
        var vtbl = *(nint**)visual;
        // IDCompositionVisual::SetContent is vtable slot 15
        return ((delegate* unmanaged[Stdcall]<nint, nint, int>)vtbl[15])(visual, content);
    }
}
