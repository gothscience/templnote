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
    public static readonly Guid IID_IDWriteFactory1 = new("30572f99-dac6-41db-a16e-0486307e606a");
    public static readonly Guid IID_IDWriteRenderingParams1 = new("94413cf4-a6fc-4248-8b50-6674348fcad3");

    [DllImport("dwrite.dll")]
    public static extern int DWriteCreateFactory(int factoryType, in Guid iid, out nint factory);

    public static void Release(nint ptr)
    {
        if (ptr == 0) return;
        var vtbl = *(nint**)ptr;
        ((delegate* unmanaged[Stdcall]<nint, uint>)vtbl[2])(ptr);
    }

    /// <summary>
    /// Creates rendering parameters tuned for the grayscale antialiasing that
    /// Direct2D is forced to use on the transparent UI surface. IDWriteFactory1
    /// is preferred because it can set the grayscale-only contrast enhancement.
    /// </summary>
    public static int CreateCustomRenderingParams(
        nint factory,
        float gamma,
        float enhancedContrast,
        float grayscaleEnhancedContrast,
        float clearTypeLevel,
        int pixelGeometry,
        int renderingMode,
        out nint renderingParams)
    {
        var vtbl = *(nint**)factory;
        var qi = (delegate* unmanaged[Stdcall]<nint, Guid*, nint*, int>)vtbl[0];
        var iidFactory1 = IID_IDWriteFactory1;
        nint factory1 = 0;
        if (qi(factory, &iidFactory1, &factory1) >= 0 && factory1 != 0)
        {
            var vtbl1 = *(nint**)factory1;
            // IDWriteFactory1::CreateCustomRenderingParams is vtable slot 25.
            var fn1 = (delegate* unmanaged[Stdcall]<nint, float, float, float, float, int, int, out nint, int>)vtbl1[25];
            var hr1 = fn1(factory1, gamma, enhancedContrast, grayscaleEnhancedContrast,
                clearTypeLevel, pixelGeometry, renderingMode, out renderingParams);
            Release(factory1);
            return hr1;
        }

        // IDWriteFactory::CreateCustomRenderingParams is vtable slot 12.
        var fn = (delegate* unmanaged[Stdcall]<nint, float, float, float, int, int, out nint, int>)vtbl[12];
        return fn(factory, gamma, enhancedContrast, clearTypeLevel, pixelGeometry, renderingMode, out renderingParams);
    }

    /// <summary>Creates the primary monitor's default rendering parameters.</summary>
    public static int CreateRenderingParams(nint factory, out nint renderingParams)
    {
        var vtbl = *(nint**)factory;
        // IDWriteFactory::CreateRenderingParams is vtable slot 10.
        return ((delegate* unmanaged[Stdcall]<nint, out nint, int>)vtbl[10])(factory, out renderingParams);
    }

    public static float GetGamma(nint renderingParams)
    {
        var vtbl = *(nint**)renderingParams;
        return ((delegate* unmanaged[Stdcall]<nint, float>)vtbl[3])(renderingParams);
    }

    public static float GetEnhancedContrast(nint renderingParams)
    {
        var vtbl = *(nint**)renderingParams;
        return ((delegate* unmanaged[Stdcall]<nint, float>)vtbl[4])(renderingParams);
    }

    /// <summary>Gets the grayscale enhanced contrast from an IDWriteRenderingParams1, if available.</summary>
    public static float GetGrayscaleEnhancedContrast(nint renderingParams, float fallback)
    {
        var vtbl = *(nint**)renderingParams;
        var qi = (delegate* unmanaged[Stdcall]<nint, Guid*, nint*, int>)vtbl[0];
        var iid = IID_IDWriteRenderingParams1;
        nint params1 = 0;
        if (qi(renderingParams, &iid, &params1) >= 0 && params1 != 0)
        {
            var vtbl1 = *(nint**)params1;
            // IDWriteRenderingParams1::GetGrayscaleEnhancedContrast is vtable slot 8.
            var value = ((delegate* unmanaged[Stdcall]<nint, float>)vtbl1[8])(params1);
            Release(params1);
            return value;
        }
        return fallback;
    }

    /// <summary>
    /// Gets the system font collection (<c>IDWriteFactory::GetSystemFontCollection</c>,
    /// slot 3). Passing false for localOnly includes every installed font family.
    /// </summary>
    public static int GetSystemFontCollection(nint factory, out nint collection)
    {
        var vtbl = *(nint**)factory;
        nint created = 0;
        var hr = ((delegate* unmanaged[Stdcall]<nint, nint*, int, int>)vtbl[3])(factory, &created, 0);
        collection = created;
        return hr;
    }

    /// <summary>
    /// Enumerates the family names in a font collection, sorted case-insensitively.
    /// Uses the en-US localized name when available, otherwise the first name.
    /// </summary>
    public static List<string> EnumerateFontFamilies(nint collection)
    {
        var result = new List<string>();
        if (collection == 0) return result;
        var vtbl = *(nint**)collection;
        // IDWriteFontCollection::GetFontFamilyCount (slot 3), GetFontFamily (slot 4)
        var count = ((delegate* unmanaged[Stdcall]<nint, uint>)vtbl[3])(collection);
        var getFamily = (delegate* unmanaged[Stdcall]<nint, uint, nint*, int>)vtbl[4];

        for (uint i = 0; i < count; i++)
        {
            nint family = 0;
            if (getFamily(collection, i, &family) < 0 || family == 0) continue;
            try
            {
                var familyVtbl = *(nint**)family;
                // IDWriteFontFamily inherits IDWriteFontList (slots 3-5), so
                // GetFamilyNames is slot 6.
                nint names = 0;
                if (((delegate* unmanaged[Stdcall]<nint, nint*, int>)familyVtbl[6])(family, &names) < 0 || names == 0)
                    continue;
                try
                {
                    var name = GetLocalizedString(names);
                    if (!string.IsNullOrWhiteSpace(name)
                        && !result.Contains(name, StringComparer.OrdinalIgnoreCase))
                        result.Add(name);
                }
                finally { Release(names); }
            }
            finally { Release(family); }
        }

        result.Sort(StringComparer.OrdinalIgnoreCase);
        return result;
    }

    private static string GetLocalizedString(nint localizedStrings)
    {
        var vtbl = *(nint**)localizedStrings;
        // IDWriteLocalizedStrings::GetCount (slot 3)
        var count = ((delegate* unmanaged[Stdcall]<nint, uint>)vtbl[3])(localizedStrings);
        if (count == 0) return string.Empty;

        uint index = 0;
        for (uint i = 0; i < count; i++)
        {
            // GetLocaleNameLength (slot 5): (index, uint* length) -> hr
            uint localeLen = 0;
            if (((delegate* unmanaged[Stdcall]<nint, uint, uint*, int>)vtbl[5])(localizedStrings, i, &localeLen) < 0)
                continue;
            var localeBuf = new char[localeLen + 1];
            fixed (char* p = localeBuf)
                ((delegate* unmanaged[Stdcall]<nint, uint, char*, uint, int>)vtbl[6])(localizedStrings, i, p, localeLen + 1);
            if (string.Equals(new string(localeBuf, 0, (int)localeLen), "en-US", StringComparison.OrdinalIgnoreCase))
            {
                index = i;
                break;
            }
        }

        // GetStringLength (slot 7): (index, uint* length) -> hr; GetString (slot 8)
        uint length = 0;
        if (((delegate* unmanaged[Stdcall]<nint, uint, uint*, int>)vtbl[7])(localizedStrings, index, &length) < 0
            || length == 0)
            return string.Empty;
        var buffer = new char[length + 1];
        fixed (char* p = buffer)
            ((delegate* unmanaged[Stdcall]<nint, uint, char*, uint, int>)vtbl[8])(localizedStrings, index, p, length + 1);
        return new string(buffer, 0, (int)length).TrimEnd('\0');
    }
    public static int CreateTextFormat(
        nint factory,
        nint fontCollection,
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
            return fn(factory, pFont, fontCollection, weight, style, stretch, fontSize, pLocale, out textFormat);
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

    private static int SetRangeInt(nint textLayout, int slot, int value, uint start, uint length)
    {
        var vtbl = *(nint**)textLayout;
        var range = new DWriteTextRange { StartPosition = start, Length = length };
        return ((delegate* unmanaged[Stdcall]<nint, int, DWriteTextRange, int>)vtbl[slot])(textLayout, value, range);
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
        => SetRangeInt(textLayout, 32, weight, start, length);

    public static int SetFontStyle(nint textLayout, int style, uint start, uint length)
        => SetRangeInt(textLayout, 33, style, start, length);

    public static int SetFontSize(nint textLayout, float size, uint start, uint length)
    {
        var vtbl = *(nint**)textLayout;
        // IDWriteTextLayout::SetFontSize is vtable slot 35
        var range = new DWriteTextRange { StartPosition = start, Length = length };
        return ((delegate* unmanaged[Stdcall]<nint, float, DWriteTextRange, int>)vtbl[35])(textLayout, size, range);
    }

    public static int SetUnderline(nint textLayout, bool hasUnderline, uint start, uint length)
        => SetRangeInt(textLayout, 36, hasUnderline ? 1 : 0, start, length);

    public static int SetStrikethrough(nint textLayout, bool hasStrike, uint start, uint length)
        => SetRangeInt(textLayout, 37, hasStrike ? 1 : 0, start, length);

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
