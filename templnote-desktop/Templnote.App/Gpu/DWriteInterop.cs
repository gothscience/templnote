using System.Runtime.InteropServices;

namespace Templnote.App.Gpu;

[StructLayout(LayoutKind.Sequential)]
internal struct DWriteTextRange
{
    public uint StartPosition;
    public uint Length;
}

[StructLayout(LayoutKind.Sequential)]
internal struct DWriteTextMetrics
{
    public float Left;
    public float Top;
    public float Width;
    public float WidthIncludingTrailingWhitespace;
    public float Height;
    public float LayoutWidth;
    public float LayoutHeight;
    public uint MaxBidiReorderingDepth;
    public uint LineCount;
}

[StructLayout(LayoutKind.Sequential)]
internal struct DWriteHitTestMetrics
{
    public uint TextPosition;
    public uint Length;
    public float Left;
    public float Top;
    public float Width;
    public float Height;
    public uint BidiLevel;
    public int IsText;
    public int IsTrimmed;
}

internal static unsafe class DWriteCom
{
    public static readonly Guid IID_IDWriteFactory = new("b859ee5a-d838-4b5b-a2e8-1adc7d93db48");

    [DllImport("dwrite.dll")]
    public static extern int DWriteCreateFactory(int factoryType, in Guid iid, out nint factory);

    public static void Release(nint ptr)
    {
        if (ptr == 0) return;
        var vtbl = *(nint**)ptr;
        ((delegate* unmanaged[Stdcall]<nint, uint>)vtbl[2])(ptr);
    }

    public static int CreateTextFormat(
        nint factory,
        string fontFamily,
        int weight,
        int style,
        int stretch,
        float fontSize,
        string locale,
        out nint textFormat)
    {
        var vtbl = *(nint**)factory;
        var fn = (delegate* unmanaged[Stdcall]<nint, char*, nint, int, int, int, float, char*, out nint, int>)vtbl[15];
        fixed (char* pFont = fontFamily)
        fixed (char* pLocale = locale)
            return fn(factory, pFont, 0, weight, style, stretch, fontSize, pLocale, out textFormat);
    }

    public static int CreateTextLayout(
        nint factory,
        string text,
        nint textFormat,
        float maxWidth,
        float maxHeight,
        out nint textLayout)
    {
        var vtbl = *(nint**)factory;
        var fn = (delegate* unmanaged[Stdcall]<nint, char*, uint, nint, float, float, out nint, int>)vtbl[18];
        fixed (char* pText = text)
            return fn(factory, pText, (uint)text.Length, textFormat, maxWidth, maxHeight, out textLayout);
    }

    public static int SetTextAlignment(nint textFormatOrLayout, int alignment)
    {
        var vtbl = *(nint**)textFormatOrLayout;
        // IDWriteTextFormat::SetTextAlignment is vtable slot 3 (0=Leading, 1=Trailing, 2=Center)
        return ((delegate* unmanaged[Stdcall]<nint, int, int>)vtbl[3])(textFormatOrLayout, alignment);
    }

    public static int SetWordWrapping(nint textFormatOrLayout, int wordWrapping)
    {
        var vtbl = *(nint**)textFormatOrLayout;
        return ((delegate* unmanaged[Stdcall]<nint, int, int>)vtbl[5])(textFormatOrLayout, wordWrapping);
    }

    public static int SetFontFamilyName(nint textLayout, string fontFamily, uint start, uint length)
    {
        var vtbl = *(nint**)textLayout;
        // IDWriteTextLayout::SetFontFamilyName is vtable slot 31
        var range = new DWriteTextRange { StartPosition = start, Length = length };
        fixed (char* pFont = fontFamily)
            return ((delegate* unmanaged[Stdcall]<nint, char*, DWriteTextRange, int>)vtbl[31])(textLayout, pFont, range);
    }

    public static int SetFontWeight(nint textLayout, int weight, uint start, uint length)
    {
        var vtbl = *(nint**)textLayout;
        // IDWriteTextLayout::SetFontWeight is vtable slot 32
        var range = new DWriteTextRange { StartPosition = start, Length = length };
        return ((delegate* unmanaged[Stdcall]<nint, int, DWriteTextRange, int>)vtbl[32])(textLayout, weight, range);
    }

    public static int SetFontStyle(nint textLayout, int style, uint start, uint length)
    {
        var vtbl = *(nint**)textLayout;
        // IDWriteTextLayout::SetFontStyle is vtable slot 33
        var range = new DWriteTextRange { StartPosition = start, Length = length };
        return ((delegate* unmanaged[Stdcall]<nint, int, DWriteTextRange, int>)vtbl[33])(textLayout, style, range);
    }

    public static int SetFontSize(nint textLayout, float size, uint start, uint length)
    {
        var vtbl = *(nint**)textLayout;
        // IDWriteTextLayout::SetFontSize is vtable slot 35
        var range = new DWriteTextRange { StartPosition = start, Length = length };
        return ((delegate* unmanaged[Stdcall]<nint, float, DWriteTextRange, int>)vtbl[35])(textLayout, size, range);
    }

    public static int SetUnderline(nint textLayout, bool hasUnderline, uint start, uint length)
    {
        var vtbl = *(nint**)textLayout;
        // IDWriteTextLayout::SetUnderline is vtable slot 36
        var range = new DWriteTextRange { StartPosition = start, Length = length };
        return ((delegate* unmanaged[Stdcall]<nint, int, DWriteTextRange, int>)vtbl[36])(textLayout, hasUnderline ? 1 : 0, range);
    }

    public static int SetStrikethrough(nint textLayout, bool hasStrike, uint start, uint length)
    {
        var vtbl = *(nint**)textLayout;
        // IDWriteTextLayout::SetStrikethrough is vtable slot 37
        var range = new DWriteTextRange { StartPosition = start, Length = length };
        return ((delegate* unmanaged[Stdcall]<nint, int, DWriteTextRange, int>)vtbl[37])(textLayout, hasStrike ? 1 : 0, range);
    }

    public static int SetDrawingEffect(nint textLayout, nint effectBrush, uint start, uint length)
    {
        var vtbl = *(nint**)textLayout;
        // IDWriteTextLayout::SetDrawingEffect is vtable slot 38
        var range = new DWriteTextRange { StartPosition = start, Length = length };
        return ((delegate* unmanaged[Stdcall]<nint, nint, DWriteTextRange, int>)vtbl[38])(textLayout, effectBrush, range);
    }

    public static int GetMetrics(nint textLayout, out DWriteTextMetrics metrics)
    {
        var vtbl = *(nint**)textLayout;
        return ((delegate* unmanaged[Stdcall]<nint, out DWriteTextMetrics, int>)vtbl[60])(textLayout, out metrics);
    }

    public static int HitTestPoint(nint textLayout, float pointX, float pointY, out bool isTrailing, out bool isInside, out DWriteHitTestMetrics metrics)
    {
        var vtbl = *(nint**)textLayout;
        // IDWriteTextLayout::HitTestPoint is vtable slot 64
        var hr = ((delegate* unmanaged[Stdcall]<nint, float, float, out int, out int, out DWriteHitTestMetrics, int>)vtbl[64])(
            textLayout, pointX, pointY, out int t, out int i, out metrics);
        isTrailing = t != 0;
        isInside = i != 0;
        return hr;
    }

    public static int HitTestTextPosition(nint textLayout, uint textPosition, bool isTrailingHit, out float pointX, out float pointY, out DWriteHitTestMetrics metrics)
    {
        var vtbl = *(nint**)textLayout;
        // IDWriteTextLayout::HitTestTextPosition is vtable slot 65
        return ((delegate* unmanaged[Stdcall]<nint, uint, int, out float, out float, out DWriteHitTestMetrics, int>)vtbl[65])(
            textLayout, textPosition, isTrailingHit ? 1 : 0, out pointX, out pointY, out metrics);
    }
}
