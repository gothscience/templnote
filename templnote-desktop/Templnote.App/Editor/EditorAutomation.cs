using System.Runtime.InteropServices;
using Templnote.Engine;

namespace Templnote.App.Editor;

/// <summary>
/// Immutable UI-Automation snapshot of an editor document, rebuilt on the UI
/// thread. Providers read it from arbitrary client threads; mutations flow
/// back through <see cref="IEditorAutomationHost"/> requests (posted to the
/// UI thread). Global text offsets join block display texts with '\n'.
/// </summary>
public interface IEditorAutomationHost
{
    EditorAutomationSnapshot? AutomationSnapshot { get; }
    void RequestAutomationSelection(string firstBlockId, int firstDisplayOffset, string lastBlockId, int lastDisplayOffset);
    void RequestAutomationScroll(string blockId);
}

public sealed record AutomationBlockInfo(
    string Id, string Text, string Type, int HeadingLevel,
    double X, double Y, double Width, double Height, bool IsOffscreen);

public sealed record EditorAutomationSnapshot(
    string Title,
    IReadOnlyList<AutomationBlockInfo> Blocks,
    int FocusedIndex,
    int SelectionStartGlobal,
    int SelectionEndGlobal,
    int FirstVisibleIndex,
    int LastVisibleIndex,
    long Generation)
{
    private string? _fullText;
    private int[]? _starts;

    public string FullText => _fullText ??= string.Join("\n", Blocks.Select(b => b.Text));

    public int[] BlockStarts => _starts ??= ComputeStarts();

    private int[] ComputeStarts()
    {
        var starts = new int[Blocks.Count];
        var pos = 0;
        for (var i = 0; i < Blocks.Count; ++i)
        {
            starts[i] = pos;
            pos += Blocks[i].Text.Length + 1; // '\n' separator
        }
        return starts;
    }

    public (int Index, int OffsetInBlock) Locate(int globalOffset)
    {
        if (Blocks.Count == 0) return (0, 0);
        var offset = Math.Clamp(globalOffset, 0, FullText.Length);
        var starts = BlockStarts;
        var index = 0;
        for (var i = 0; i < starts.Length; ++i)
        {
            if (starts[i] <= offset) index = i;
            else break;
        }
        return (index, Math.Clamp(offset - starts[index], 0, Blocks[index].Text.Length));
    }

    public int BlockGlobalStart(int index)
        => index >= 0 && index < BlockStarts.Length ? BlockStarts[index] : FullText.Length;

    public int BlockGlobalEnd(int index)
        => index >= 0 && index < Blocks.Count
            ? BlockStarts[index] + Blocks[index].Text.Length
            : FullText.Length;
}

[StructLayout(LayoutKind.Explicit, Size = 16)]
public struct UiaVariant
{
    [FieldOffset(0)] public ushort Vt;
    [FieldOffset(8)] public int IntVal;
    [FieldOffset(8)] public long LongVal;
    [FieldOffset(8)] public nint PtrVal;
    [FieldOffset(8)] public short BoolVal;

    public const ushort VtEmpty = 0;
    public const ushort VtI4 = 3;
    public const ushort VtR8 = 5;
    public const ushort VtBstr = 8;
    public const ushort VtBool = 11;
    public const ushort VtUnknown = 13;
    public const ushort VtArray = 0x2000;

    public static UiaVariant Empty => default;
    public static UiaVariant FromInt(int value) => new() { Vt = VtI4, IntVal = value };
    public static UiaVariant FromBool(bool value) => new() { Vt = VtBool, BoolVal = value ? (short)-1 : (short)0 };
    public static UiaVariant FromString(string value)
    {
        var variant = new UiaVariant { Vt = VtBstr };
        variant.PtrVal = Marshal.StringToBSTR(value);
        return variant;
    }
    public static UiaVariant FromIntArray(int[] values)
        => new() { Vt = (ushort)(VtArray | VtI4), PtrVal = AutomationSafeArray.Create(values) };
    public static UiaVariant FromDoubleArray(double[] values)
        => new() { Vt = (ushort)(VtArray | VtR8), PtrVal = AutomationSafeArray.Create(values) };
}

public static class AutomationSafeArray
{
    [DllImport("oleaut32.dll")]
    private static extern nint SafeArrayCreateVector(ushort vt, uint lowerBound, uint cElems);
    [DllImport("oleaut32.dll")]
    private static extern int SafeArrayAccessData(nint psa, out nint pvData);
    [DllImport("oleaut32.dll")]
    private static extern int SafeArrayUnaccessData(nint psa);

    public static nint Create(int[] values)
    {
        var psa = SafeArrayCreateVector(UiaVariant.VtI4, 0, (uint)values.Length);
        if (psa == IntPtr.Zero || values.Length == 0) return psa;
        if (SafeArrayAccessData(psa, out var data) == 0)
        {
            Marshal.Copy(values, 0, data, values.Length);
            SafeArrayUnaccessData(psa);
        }
        return psa;
    }

    public static nint Create(double[] values)
    {
        var psa = SafeArrayCreateVector(UiaVariant.VtR8, 0, (uint)values.Length);
        if (psa == IntPtr.Zero || values.Length == 0) return psa;
        if (SafeArrayAccessData(psa, out var data) == 0)
        {
            Marshal.Copy(values, 0, data, values.Length);
            SafeArrayUnaccessData(psa);
        }
        return psa;
    }

    public static nint CreateUnknowns(nint[] pointers)
    {
        var psa = SafeArrayCreateVector(UiaVariant.VtUnknown, 0, (uint)pointers.Length);
        if (psa == IntPtr.Zero || pointers.Length == 0) return psa;
        if (SafeArrayAccessData(psa, out var data) == 0)
        {
            Marshal.Copy(pointers, 0, data, pointers.Length);
            SafeArrayUnaccessData(psa);
        }
        return psa;
    }
}

public static class UiaNative
{
    [DllImport("UIAutomationCore.dll")]
    public static extern nint UiaReturnRawElementProvider(nint hwnd, nint wParam, nint lParam, nint provider);

    [DllImport("UIAutomationCore.dll")]
    public static extern int UiaRaiseAutomationEvent(nint provider, int eventId);

    public const int AutomationFocusChangedEventId = 20005;
}

[StructLayout(LayoutKind.Sequential)]
public struct UiaPoint
{
    public double X;
    public double Y;
}

[ComImport]
[Guid("30BEBFDD-6735-4C41-BAAD-6E2A3110CD9F")]
[InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
public interface IRawElementProviderSimple
{
    [PreserveSig] int get_ProviderOptions(out int options);
    [PreserveSig] int GetPropertyValue(int propertyId, out UiaVariant retVal);
    [PreserveSig] int GetHostRawElement(out IRawElementProviderSimple retVal);
    [PreserveSig] int Navigate(int direction, out IRawElementProviderSimple retVal);
    [PreserveSig] int GetPatternProvider(int patternId, out nint retVal);
}

[ComImport]
[Guid("3589C92C-63F3-4367-99BB-ADA653B77CF2")]
[InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
public interface ITextProvider
{
    [PreserveSig] int GetSelection(out nint retVal);
    [PreserveSig] int GetVisibleRanges(out nint retVal);
    [PreserveSig] int RangeFromChild(IRawElementProviderSimple childElement, out ITextRangeProvider retVal);
    [PreserveSig] int RangeFromPoint(UiaPoint point, out ITextRangeProvider retVal);
    [PreserveSig] int get_DocumentRange(out ITextRangeProvider retVal);
    [PreserveSig] int get_SupportedTextSelection(out int retVal);
}

[ComImport]
[Guid("5347AD7B-C355-46F8-AFF5-909033582F63")]
[InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
public interface ITextRangeProvider
{
    [PreserveSig] int Clone(out ITextRangeProvider retVal);
    [PreserveSig] int Compare(ITextRangeProvider range, [MarshalAs(UnmanagedType.Bool)] out bool retVal);
    [PreserveSig] int CompareEndpoints(int endpoint, ITextRangeProvider targetRange, int targetEndpoint, out int retVal);
    [PreserveSig] int ExpandToEnclosingUnit(int unit);
    [PreserveSig] int FindAttribute(int attributeId, UiaVariant value, [MarshalAs(UnmanagedType.Bool)] bool backward, out ITextRangeProvider retVal);
    [PreserveSig] int FindText([MarshalAs(UnmanagedType.LPWStr)] string text, [MarshalAs(UnmanagedType.Bool)] bool backward, [MarshalAs(UnmanagedType.Bool)] bool ignoreCase, out ITextRangeProvider retVal);
    [PreserveSig] int GetAttributeValue(int attributeId, out UiaVariant retVal);
    [PreserveSig] int GetBoundingRectangles(out nint retVal);
    [PreserveSig] int GetEnclosingElement(out IRawElementProviderSimple retVal);
    [PreserveSig] int GetText(int maxLength, [MarshalAs(UnmanagedType.LPWStr)] out string retVal);
    [PreserveSig] int Move(int unit, int count, out int retVal);
    [PreserveSig] int MoveEndpointByUnit(int endpoint, int unit, int count, out int retVal);
    [PreserveSig] int MoveEndpointByRange(int endpoint, ITextRangeProvider targetRange, int targetEndpoint);
    [PreserveSig] int Select();
    [PreserveSig] int AddToSelection();
    [PreserveSig] int RemoveFromSelection();
    [PreserveSig] int ScrollIntoView([MarshalAs(UnmanagedType.Bool)] bool alignToTop);
    [PreserveSig] int GetChildren(out nint retVal);
}

internal static class UiaConstants
{
    public const int SOk = 0;
    public const int SFalse = 1;
    public const int ENotImpl = unchecked((int)0x80004001);
    public const int EInvalidArg = unchecked((int)0x80070057);
    public const int ElementNotAvailable = unchecked((int)0x80040201);

    // NavigateDirection
    public const int NavParent = 0;
    public const int NavNextSibling = 1;
    public const int NavPreviousSibling = 2;
    public const int NavFirstChild = 3;
    public const int NavLastChild = 4;

    // ProviderOptions
    public const int ProviderClientSide = 0x0001;
    public const int ProviderServerSide = 0x0002;
    public const int ProviderOverride = 0x0008;

    // Property IDs (UIAutomationClient.h)
    public const int PropRuntimeId = 30000;
    public const int PropBoundingRectangle = 30001;
    public const int PropProcessId = 30002;
    public const int PropControlType = 30003;
    public const int PropLocalizedControlType = 30004;
    public const int PropName = 30005;
    public const int PropHasKeyboardFocus = 30008;
    public const int PropIsKeyboardFocusable = 30009;
    public const int PropIsEnabled = 30010;
    public const int PropAutomationId = 30011;
    public const int PropClassName = 30012;
    public const int PropIsControlElement = 30016;
    public const int PropIsContentElement = 30017;
    public const int PropNativeWindowHandle = 30020;
    public const int PropIsOffscreen = 30022;
    public const int PropFrameworkId = 30024;
    public const int PropProviderDescription = 30107;
    public const int PropHeadingLevel = 30173;

    // Control types
    public const int ControlTypeText = 50020;
    public const int ControlTypeDocument = 50030;
    public const int ControlTypeImage = 50006;
    public const int ControlTypeTable = 50036;

    // TextUnit
    public const int UnitCharacter = 0;
    public const int UnitFormat = 1;
    public const int UnitWord = 2;
    public const int UnitLine = 3;
    public const int UnitParagraph = 4;
    public const int UnitPage = 5;
    public const int UnitDocument = 6;

    public const int EndpointStart = 0;
    public const int EndpointEnd = 1;
}

// ---------------------------------------------------------------------------
// Providers
// ---------------------------------------------------------------------------

[ComVisible(true)]
[ClassInterface(ClassInterfaceType.None)]
public sealed class EditorRootProvider : IRawElementProviderSimple, ITextProvider
{
    private readonly IEditorAutomationHost _host;

    public EditorRootProvider(IEditorAutomationHost host) => _host = host;

    private EditorAutomationSnapshot? Snapshot => _host.AutomationSnapshot;

    public int get_ProviderOptions(out int options)
    {
        options = UiaConstants.ProviderServerSide | UiaConstants.ProviderOverride;
        return UiaConstants.SOk;
    }

    public int GetPatternProvider(int patternId, out nint retVal)
    {
        retVal = IntPtr.Zero;
        return UiaConstants.SOk;
    }

    public int GetHostRawElement(out IRawElementProviderSimple retVal)
    {
        retVal = null!;
        return UiaConstants.SOk;
    }

    public int GetPropertyValue(int propertyId, out UiaVariant retVal)
    {
        var snapshot = Snapshot;
        retVal = propertyId switch
        {
            UiaConstants.PropName => UiaVariant.FromString(snapshot?.Title ?? "Document"),
            UiaConstants.PropControlType => UiaVariant.FromInt(UiaConstants.ControlTypeDocument),
            UiaConstants.PropLocalizedControlType => UiaVariant.FromString("document"),
            UiaConstants.PropRuntimeId => UiaVariant.FromIntArray(new[] { (int)(snapshot?.Generation ?? 0), 0 }),
            UiaConstants.PropIsKeyboardFocusable => UiaVariant.FromBool(true),
            UiaConstants.PropIsEnabled => UiaVariant.FromBool(true),
            UiaConstants.PropIsControlElement => UiaVariant.FromBool(true),
            UiaConstants.PropIsContentElement => UiaVariant.FromBool(true),
            UiaConstants.PropHasKeyboardFocus => UiaVariant.FromBool(snapshot is not null),
            UiaConstants.PropIsOffscreen => UiaVariant.FromBool(false),
            UiaConstants.PropAutomationId => UiaVariant.FromString("TemplnoteEditor"),
            UiaConstants.PropClassName => UiaVariant.FromString("EditorSurface"),
            UiaConstants.PropFrameworkId => UiaVariant.FromString("Templnote"),
            UiaConstants.PropProviderDescription => UiaVariant.FromString("Templnote.Editor"),
            UiaConstants.PropProcessId => UiaVariant.FromInt(Environment.ProcessId),
            _ => UiaVariant.Empty
        };
        return UiaConstants.SOk;
    }

    public int Navigate(int direction, out IRawElementProviderSimple retVal)
    {
        retVal = null!;
        var snapshot = Snapshot;
        if (snapshot is null || snapshot.Blocks.Count == 0) return UiaConstants.SOk;
        retVal = direction switch
        {
            UiaConstants.NavFirstChild => new EditorBlockProvider(_host, 0),
            UiaConstants.NavLastChild => new EditorBlockProvider(_host, snapshot.Blocks.Count - 1),
            _ => null!
        };
        return UiaConstants.SOk;
    }

    // ITextProvider ----------------------------------------------------------

    public int get_DocumentRange(out ITextRangeProvider retVal)
    {
        var snapshot = Snapshot;
        if (snapshot is null) { retVal = null!; return UiaConstants.ElementNotAvailable; }
        retVal = new EditorTextRangeProvider(_host, 0, snapshot.FullText.Length);
        return UiaConstants.SOk;
    }

    public int get_SupportedTextSelection(out int retVal)
    {
        retVal = 1; // SupportedTextSelection_Single
        return UiaConstants.SOk;
    }

    public int GetSelection(out nint retVal)
    {
        retVal = IntPtr.Zero;
        var snapshot = Snapshot;
        if (snapshot is null) return UiaConstants.ElementNotAvailable;
        var range = new EditorTextRangeProvider(_host, snapshot.SelectionStartGlobal, snapshot.SelectionEndGlobal);
        retVal = AutomationSafeArray.CreateUnknowns(new[]
        {
            Marshal.GetComInterfaceForObject(range, typeof(ITextRangeProvider))
        });
        return UiaConstants.SOk;
    }

    public int GetVisibleRanges(out nint retVal)
    {
        retVal = IntPtr.Zero;
        var snapshot = Snapshot;
        if (snapshot is null) return UiaConstants.ElementNotAvailable;
        var first = Math.Clamp(snapshot.FirstVisibleIndex, 0, Math.Max(0, snapshot.Blocks.Count - 1));
        var last = Math.Clamp(snapshot.LastVisibleIndex, first, Math.Max(first, snapshot.Blocks.Count - 1));
        var range = new EditorTextRangeProvider(_host,
            snapshot.BlockGlobalStart(snapshot.Blocks.Count == 0 ? 0 : first),
            snapshot.Blocks.Count == 0 ? 0 : snapshot.BlockGlobalEnd(last));
        retVal = AutomationSafeArray.CreateUnknowns(new[]
        {
            Marshal.GetComInterfaceForObject(range, typeof(ITextRangeProvider))
        });
        return UiaConstants.SOk;
    }

    public int RangeFromChild(IRawElementProviderSimple childElement, out ITextRangeProvider retVal)
    {
        retVal = null!;
        var snapshot = Snapshot;
        if (snapshot is null || childElement is null) return UiaConstants.ElementNotAvailable;
        if (EditorBlockProvider.TryGetIndex(childElement, snapshot.Generation, out var index)
            && index >= 0 && index < snapshot.Blocks.Count)
        {
            retVal = new EditorTextRangeProvider(_host,
                snapshot.BlockGlobalStart(index), snapshot.BlockGlobalEnd(index));
            return UiaConstants.SOk;
        }
        return UiaConstants.EInvalidArg;
    }

    public int RangeFromPoint(UiaPoint point, out ITextRangeProvider retVal)
    {
        retVal = null!;
        var snapshot = Snapshot;
        if (snapshot is null) return UiaConstants.ElementNotAvailable;
        for (var i = 0; i < snapshot.Blocks.Count; ++i)
        {
            var block = snapshot.Blocks[i];
            if (point.X >= block.X && point.X <= block.X + block.Width
                && point.Y >= block.Y && point.Y <= block.Y + block.Height)
            {
                var fraction = block.Width > 0 ? (point.X - block.X) / block.Width : 0;
                var offset = (int)Math.Round(Math.Clamp(fraction, 0, 1) * block.Text.Length);
                var global = snapshot.BlockGlobalStart(i) + offset;
                retVal = new EditorTextRangeProvider(_host, global, global);
                return UiaConstants.SOk;
            }
        }
        var first = snapshot.Blocks.Count > 0 ? snapshot.BlockGlobalStart(0) : 0;
        retVal = new EditorTextRangeProvider(_host, first, first);
        return UiaConstants.SOk;
    }
}

[ComVisible(true)]
[ClassInterface(ClassInterfaceType.None)]
public sealed class EditorBlockProvider : IRawElementProviderSimple, ITextProvider
{
    private readonly IEditorAutomationHost _host;
    private readonly int _index;

    public EditorBlockProvider(IEditorAutomationHost host, int index)
    {
        _host = host;
        _index = index;
    }

    private EditorAutomationSnapshot? Snapshot => _host.AutomationSnapshot;

    private AutomationBlockInfo? Block => Snapshot is { } s && _index >= 0 && _index < s.Blocks.Count
        ? s.Blocks[_index]
        : null;

    public static bool TryGetIndex(IRawElementProviderSimple provider, long expectedGeneration, out int index)
    {
        index = -1;
        try
        {
            if (provider.GetPropertyValue(UiaConstants.PropRuntimeId, out var variant) != 0) return false;
            if (variant.Vt != (UiaVariant.VtArray | UiaVariant.VtI4) || variant.PtrVal == IntPtr.Zero) return false;
            if (AutomationSafeArrayAccess.TryReadInts(variant.PtrVal, out var ids) && ids.Length >= 2
                && ids[0] == (int)expectedGeneration)
            {
                index = ids[1] - 1;
                return index >= 0;
            }
        }
        catch { /* foreign provider */ }
        return false;
    }

    public int get_ProviderOptions(out int options)
    {
        options = UiaConstants.ProviderServerSide;
        return UiaConstants.SOk;
    }

    public int GetPatternProvider(int patternId, out nint retVal)
    {
        retVal = IntPtr.Zero;
        return UiaConstants.SOk;
    }

    public int GetHostRawElement(out IRawElementProviderSimple retVal)
    {
        retVal = new EditorRootProvider(_host);
        return UiaConstants.SOk;
    }

    public int GetPropertyValue(int propertyId, out UiaVariant retVal)
    {
        var snapshot = Snapshot;
        var block = Block;
        if (snapshot is null || block is null)
        {
            retVal = UiaVariant.Empty;
            return propertyId == UiaConstants.PropRuntimeId ? UiaConstants.SOk : UiaConstants.ElementNotAvailable;
        }

        retVal = propertyId switch
        {
            UiaConstants.PropName => UiaVariant.FromString(BlockName(block)),
            UiaConstants.PropControlType => UiaVariant.FromInt(ControlTypeFor(block.Type)),
            UiaConstants.PropLocalizedControlType => UiaVariant.FromString(LocalizedTypeFor(block.Type)),
            UiaConstants.PropRuntimeId => UiaVariant.FromIntArray(new[] { (int)snapshot.Generation, _index + 1 }),
            UiaConstants.PropBoundingRectangle => UiaVariant.FromDoubleArray(
                new[] { block.X, block.Y, block.Width, block.Height }),
            UiaConstants.PropIsKeyboardFocusable => UiaVariant.FromBool(true),
            UiaConstants.PropIsEnabled => UiaVariant.FromBool(true),
            UiaConstants.PropIsControlElement => UiaVariant.FromBool(true),
            UiaConstants.PropIsContentElement => UiaVariant.FromBool(true),
            UiaConstants.PropHasKeyboardFocus => UiaVariant.FromBool(snapshot.FocusedIndex == _index),
            UiaConstants.PropIsOffscreen => UiaVariant.FromBool(block.IsOffscreen),
            UiaConstants.PropAutomationId => UiaVariant.FromString("block-" + block.Id),
            UiaConstants.PropClassName => UiaVariant.FromString("EditorBlock"),
            UiaConstants.PropFrameworkId => UiaVariant.FromString("Templnote"),
            UiaConstants.PropProviderDescription => UiaVariant.FromString("Templnote.Editor"),
            UiaConstants.PropProcessId => UiaVariant.FromInt(Environment.ProcessId),
            UiaConstants.PropHeadingLevel => UiaVariant.FromInt(block.Type == "heading" ? Math.Clamp(block.HeadingLevel, 1, 6) : 0),
            _ => UiaVariant.Empty
        };
        return UiaConstants.SOk;
    }

    public int Navigate(int direction, out IRawElementProviderSimple retVal)
    {
        retVal = null!;
        var snapshot = Snapshot;
        if (snapshot is null) return UiaConstants.ElementNotAvailable;
        retVal = direction switch
        {
            UiaConstants.NavParent => new EditorRootProvider(_host),
            UiaConstants.NavNextSibling when _index + 1 < snapshot.Blocks.Count => new EditorBlockProvider(_host, _index + 1),
            UiaConstants.NavPreviousSibling when _index > 0 => new EditorBlockProvider(_host, _index - 1),
            _ => null!
        };
        return UiaConstants.SOk;
    }

    // ITextProvider ----------------------------------------------------------

    public int get_DocumentRange(out ITextRangeProvider retVal)
    {
        retVal = null!;
        var snapshot = Snapshot;
        if (snapshot is null || Block is null) return UiaConstants.ElementNotAvailable;
        retVal = new EditorTextRangeProvider(_host,
            snapshot.BlockGlobalStart(_index), snapshot.BlockGlobalEnd(_index));
        return UiaConstants.SOk;
    }

    public int get_SupportedTextSelection(out int retVal)
    {
        retVal = 1;
        return UiaConstants.SOk;
    }

    public int GetSelection(out nint retVal)
    {
        retVal = IntPtr.Zero;
        var snapshot = Snapshot;
        if (snapshot is null) return UiaConstants.ElementNotAvailable;
        var blockStart = snapshot.BlockGlobalStart(_index);
        var blockEnd = snapshot.BlockGlobalEnd(_index);
        var s = Math.Clamp(snapshot.SelectionStartGlobal, blockStart, blockEnd);
        var e = Math.Clamp(snapshot.SelectionEndGlobal, blockStart, blockEnd);
        if (e < s) (s, e) = (e, s);
        var range = new EditorTextRangeProvider(_host, s, e);
        retVal = AutomationSafeArray.CreateUnknowns(new[]
        {
            Marshal.GetComInterfaceForObject(range, typeof(ITextRangeProvider))
        });
        return UiaConstants.SOk;
    }

    public int GetVisibleRanges(out nint retVal)
    {
        retVal = IntPtr.Zero;
        var snapshot = Snapshot;
        if (snapshot is null || Block is null) return UiaConstants.ElementNotAvailable;
        var range = new EditorTextRangeProvider(_host,
            snapshot.BlockGlobalStart(_index), snapshot.BlockGlobalEnd(_index));
        retVal = AutomationSafeArray.CreateUnknowns(new[]
        {
            Marshal.GetComInterfaceForObject(range, typeof(ITextRangeProvider))
        });
        return UiaConstants.SOk;
    }

    public int RangeFromChild(IRawElementProviderSimple childElement, out ITextRangeProvider retVal)
        => get_DocumentRange(out retVal);

    public int RangeFromPoint(UiaPoint point, out ITextRangeProvider retVal)
    {
        retVal = null!;
        var block = Block;
        var snapshot = Snapshot;
        if (block is null || snapshot is null) return UiaConstants.ElementNotAvailable;
        var fraction = block.Width > 0 ? (point.X - block.X) / block.Width : 0;
        var offset = (int)Math.Round(Math.Clamp(fraction, 0, 1) * block.Text.Length);
        var global = snapshot.BlockGlobalStart(_index) + offset;
        retVal = new EditorTextRangeProvider(_host, global, global);
        return UiaConstants.SOk;
    }

    private static string BlockName(AutomationBlockInfo block)
    {
        var text = block.Text.Trim();
        if (text.Length == 0) return block.Type;
        var firstLine = text.Split('\n')[0];
        return firstLine.Length <= 200 ? firstLine : firstLine[..200];
    }

    private static int ControlTypeFor(string type) => type switch
    {
        "image" => UiaConstants.ControlTypeImage,
        "table" => UiaConstants.ControlTypeTable,
        _ => UiaConstants.ControlTypeText
    };

    private static string LocalizedTypeFor(string type) => type switch
    {
        "image" => "image",
        "table" => "table",
        _ => "text"
    };
}

internal static class AutomationSafeArrayAccess
{
    [DllImport("oleaut32.dll")]
    private static extern uint SafeArrayGetLBound(nint psa, uint dim);
    [DllImport("oleaut32.dll")]
    private static extern uint SafeArrayGetUBound(nint psa, uint dim);
    [DllImport("oleaut32.dll")]
    private static extern int SafeArrayAccessData(nint psa, out nint pvData);
    [DllImport("oleaut32.dll")]
    private static extern int SafeArrayUnaccessData(nint psa);

    public static bool TryReadInts(nint psa, out int[] values)
    {
        values = Array.Empty<int>();
        try
        {
            var count = (int)(SafeArrayGetUBound(psa, 1) - SafeArrayGetLBound(psa, 1) + 1);
            if (count <= 0 || count > 64) return false;
            if (SafeArrayAccessData(psa, out var data) != 0) return false;
            try
            {
                values = new int[count];
                Marshal.Copy(data, values, 0, count);
                return true;
            }
            finally { SafeArrayUnaccessData(psa); }
        }
        catch { return false; }
    }
}

[ComVisible(true)]
[ClassInterface(ClassInterfaceType.None)]
public sealed class EditorTextRangeProvider : ITextRangeProvider
{
    private readonly IEditorAutomationHost _host;
    private int _start;
    private int _end;

    public EditorTextRangeProvider(IEditorAutomationHost host, int start, int end)
    {
        _host = host;
        _start = Math.Min(start, end);
        _end = Math.Max(start, end);
    }

    private EditorAutomationSnapshot? Snapshot => _host.AutomationSnapshot;

    private void ClampToSnapshot(EditorAutomationSnapshot snapshot)
    {
        var len = snapshot.FullText.Length;
        _start = Math.Clamp(_start, 0, len);
        _end = Math.Clamp(_end, 0, len);
        if (_end < _start) _end = _start;
    }

    internal int StartOffset => _start;
    internal int EndOffset => _end;

    public int Clone(out ITextRangeProvider retVal)
    {
        retVal = new EditorTextRangeProvider(_host, _start, _end);
        return UiaConstants.SOk;
    }

    public int Compare(ITextRangeProvider range, out bool retVal)
    {
        retVal = false;
        if (range is not EditorTextRangeProvider other) return UiaConstants.EInvalidArg;
        retVal = _start == other._start && _end == other._end;
        return UiaConstants.SOk;
    }

    public int CompareEndpoints(int endpoint, ITextRangeProvider targetRange, int targetEndpoint, out int retVal)
    {
        retVal = 0;
        if (targetRange is not EditorTextRangeProvider other) return UiaConstants.EInvalidArg;
        var mine = endpoint == UiaConstants.EndpointEnd ? _end : _start;
        var theirs = targetEndpoint == UiaConstants.EndpointEnd ? other._end : other._start;
        retVal = mine.CompareTo(theirs);
        return UiaConstants.SOk;
    }

    public int ExpandToEnclosingUnit(int unit)
    {
        var snapshot = Snapshot;
        if (snapshot is null) return UiaConstants.ElementNotAvailable;
        ClampToSnapshot(snapshot);
        var text = snapshot.FullText;
        switch (unit)
        {
            case UiaConstants.UnitWord:
                _start = WordStart(text, _start);
                _end = WordEnd(text, _end);
                break;
            case UiaConstants.UnitLine:
                _start = LineStart(text, _start);
                _end = LineEnd(text, _end, _start);
                break;
            case UiaConstants.UnitParagraph:
            {
                var (firstIndex, _) = snapshot.Locate(_start);
                _start = snapshot.BlockGlobalStart(firstIndex);
                var (lastIndex, _) = snapshot.Locate(Math.Max(_start, _end - 1));
                _end = snapshot.BlockGlobalEnd(lastIndex);
                break;
            }
            case UiaConstants.UnitPage:
                _start = Math.Max(0, _start - 1000);
                _end = Math.Min(text.Length, _end + 1000);
                break;
            case UiaConstants.UnitDocument:
                _start = 0;
                _end = text.Length;
                break;
        }
        ClampToSnapshot(snapshot);
        return UiaConstants.SOk;
    }

    public int FindAttribute(int attributeId, UiaVariant value, bool backward, out ITextRangeProvider retVal)
    {
        retVal = null!;
        var snapshot = Snapshot;
        if (snapshot is null) return UiaConstants.ElementNotAvailable;
        ClampToSnapshot(snapshot);
        retVal = new EditorTextRangeProvider(_host, snapshot.FullText.Length, snapshot.FullText.Length);
        return UiaConstants.SOk;
    }

    public int FindText(string text, bool backward, bool ignoreCase, out ITextRangeProvider retVal)
    {
        retVal = null!;
        var snapshot = Snapshot;
        if (snapshot is null || string.IsNullOrEmpty(text)) return UiaConstants.ElementNotAvailable;
        ClampToSnapshot(snapshot);
        var full = snapshot.FullText;
        var comparison = ignoreCase ? StringComparison.OrdinalIgnoreCase : StringComparison.Ordinal;
        if (backward)
        {
            var hit = (_end - text.Length >= _start)
                ? full.LastIndexOf(text, _end - text.Length, _end - _start, comparison)
                : -1;
            if (hit < _start) hit = -1;
            if (hit >= 0) retVal = new EditorTextRangeProvider(_host, hit, hit + text.Length);
        }
        else
        {
            var hit = full.IndexOf(text, _start, Math.Max(0, _end - _start), comparison);
            if (hit >= 0 && hit + text.Length <= _end)
                retVal = new EditorTextRangeProvider(_host, hit, hit + text.Length);
        }
        return UiaConstants.SOk;
    }

    public int GetAttributeValue(int attributeId, out UiaVariant retVal)
    {
        retVal = UiaVariant.Empty;
        return Snapshot is null ? UiaConstants.ElementNotAvailable : UiaConstants.SOk;
    }

    public int GetBoundingRectangles(out nint retVal)
    {
        retVal = AutomationSafeArray.Create(Array.Empty<double>());
        var snapshot = Snapshot;
        if (snapshot is null) return UiaConstants.ElementNotAvailable;
        ClampToSnapshot(snapshot);
        var (index, localStart) = snapshot.Locate(_start);
        var (lastIndex, localEnd) = snapshot.Locate(_end);
        if (index == lastIndex && index >= 0 && index < snapshot.Blocks.Count)
        {
            var block = snapshot.Blocks[index];
            if (block.Width > 0 && block.Text.Length > 0)
            {
                var x1 = block.X + block.Width * localStart / block.Text.Length;
                var x2 = block.X + block.Width * localEnd / block.Text.Length;
                retVal = AutomationSafeArray.Create(new[] { x1, block.Y, Math.Max(1, x2 - x1), block.Height });
            }
        }
        return UiaConstants.SOk;
    }

    public int GetEnclosingElement(out IRawElementProviderSimple retVal)
    {
        retVal = null!;
        var snapshot = Snapshot;
        if (snapshot is null) return UiaConstants.ElementNotAvailable;
        ClampToSnapshot(snapshot);
        var (first, _) = snapshot.Locate(_start);
        var (last, _) = snapshot.Locate(_end);
        retVal = first == last
            ? new EditorBlockProvider(_host, first)
            : new EditorRootProvider(_host);
        return UiaConstants.SOk;
    }

    public int GetText(int maxLength, out string retVal)
    {
        retVal = string.Empty;
        var snapshot = Snapshot;
        if (snapshot is null) return UiaConstants.ElementNotAvailable;
        ClampToSnapshot(snapshot);
        var text = snapshot.FullText[_start.._end];
        if (maxLength >= 0 && text.Length > maxLength) text = text[..maxLength];
        retVal = text;
        return UiaConstants.SOk;
    }

    public int GetChildren(out nint retVal)
    {
        retVal = AutomationSafeArray.CreateUnknowns(Array.Empty<nint>());
        return Snapshot is null ? UiaConstants.ElementNotAvailable : UiaConstants.SOk;
    }

    public int Move(int unit, int count, out int retVal)
    {
        retVal = 0;
        var snapshot = Snapshot;
        if (snapshot is null) return UiaConstants.ElementNotAvailable;
        ClampToSnapshot(snapshot);
        if (count == 0) return UiaConstants.SOk;
        if (_start == _end)
        {
            var (movedTo, steps) = StepMany(snapshot, _start, unit, count);
            _start = _end = movedTo;
            retVal = steps;
        }
        else if (count > 0)
        {
            var (movedTo, steps) = StepMany(snapshot, _end, unit, count);
            _start = _end = movedTo;
            retVal = steps;
        }
        else
        {
            var (movedTo, steps) = StepMany(snapshot, _start, unit, count);
            _start = _end = movedTo;
            retVal = -steps;
        }
        ClampToSnapshot(snapshot);
        return UiaConstants.SOk;
    }

    public int MoveEndpointByUnit(int endpoint, int unit, int count, out int retVal)
    {
        retVal = 0;
        var snapshot = Snapshot;
        if (snapshot is null) return UiaConstants.ElementNotAvailable;
        ClampToSnapshot(snapshot);
        var current = endpoint == UiaConstants.EndpointEnd ? _end : _start;
        var (movedTo, steps) = StepMany(snapshot, current, unit, count);
        if (endpoint == UiaConstants.EndpointEnd)
        {
            _end = movedTo;
            if (_end < _start) _start = _end;
        }
        else
        {
            _start = movedTo;
            if (_start > _end) _end = _start;
        }
        retVal = count < 0 ? -steps : steps;
        ClampToSnapshot(snapshot);
        return UiaConstants.SOk;
    }

    public int MoveEndpointByRange(int endpoint, ITextRangeProvider targetRange, int targetEndpoint)
    {
        var snapshot = Snapshot;
        if (snapshot is null) return UiaConstants.ElementNotAvailable;
        if (targetRange is not EditorTextRangeProvider other) return UiaConstants.EInvalidArg;
        var value = targetEndpoint == UiaConstants.EndpointEnd ? other._end : other._start;
        if (endpoint == UiaConstants.EndpointEnd)
        {
            _end = value;
            if (_end < _start) _start = _end;
        }
        else
        {
            _start = value;
            if (_start > _end) _end = _start;
        }
        ClampToSnapshot(snapshot);
        return UiaConstants.SOk;
    }

    public int Select()
    {
        var snapshot = Snapshot;
        if (snapshot is null) return UiaConstants.ElementNotAvailable;
        ClampToSnapshot(snapshot);
        var (firstIndex, firstOffset) = snapshot.Locate(_start);
        var (lastIndex, lastOffset) = snapshot.Locate(_end);
        if (firstIndex < snapshot.Blocks.Count && lastIndex < snapshot.Blocks.Count)
        {
            _host.RequestAutomationSelection(
                snapshot.Blocks[firstIndex].Id, firstOffset,
                snapshot.Blocks[lastIndex].Id, lastOffset);
        }
        return UiaConstants.SOk;
    }

    public int AddToSelection() => UiaConstants.EInvalidArg;
    public int RemoveFromSelection() => UiaConstants.EInvalidArg;

    public int ScrollIntoView(bool alignToTop)
    {
        var snapshot = Snapshot;
        if (snapshot is null) return UiaConstants.ElementNotAvailable;
        ClampToSnapshot(snapshot);
        var (index, _) = snapshot.Locate(_start);
        if (index >= 0 && index < snapshot.Blocks.Count)
            _host.RequestAutomationScroll(snapshot.Blocks[index].Id);
        return UiaConstants.SOk;
    }

    // Unit stepping -----------------------------------------------------------

    private static (int NewPos, int Steps) StepMany(EditorAutomationSnapshot snapshot, int pos, int unit, int count)
    {
        var dir = Math.Sign(count);
        var remaining = Math.Abs(count);
        var steps = 0;
        var current = pos;
        while (remaining > 0)
        {
            var next = Step(snapshot, current, unit, dir);
            if (next == current) break;
            current = next;
            ++steps;
            --remaining;
        }
        return (current, steps);
    }

    private static int Step(EditorAutomationSnapshot snapshot, int pos, int unit, int dir)
    {
        var text = snapshot.FullText;
        pos = Math.Clamp(pos, 0, text.Length);
        switch (unit)
        {
            case UiaConstants.UnitCharacter:
            case UiaConstants.UnitFormat:
                return dir > 0
                    ? TextUtil.NextBoundary(text, pos)
                    : TextUtil.PreviousBoundary(text, pos);
            case UiaConstants.UnitWord:
                return dir > 0 ? TextUtil.JumpWordRight(text, pos) : TextUtil.JumpWordLeft(text, pos);
            case UiaConstants.UnitLine:
                return dir > 0 ? LineStepDown(text, pos) : LineStepUp(text, pos);
            case UiaConstants.UnitParagraph:
            {
                var (index, _) = snapshot.Locate(pos);
                if (dir > 0)
                    return index + 1 < snapshot.Blocks.Count
                        ? snapshot.BlockGlobalStart(index + 1)
                        : text.Length;
                var start = snapshot.BlockGlobalStart(index);
                return pos > start ? start : snapshot.BlockGlobalStart(Math.Max(0, index - 1));
            }
            case UiaConstants.UnitPage:
                return Math.Clamp(pos + dir * 2000, 0, text.Length);
            case UiaConstants.UnitDocument:
                return dir > 0 ? text.Length : 0;
            default:
                return pos;
        }
    }

    private static int LineStart(string text, int pos)
    {
        var nl = text.LastIndexOf('\n', Math.Max(0, Math.Min(pos, text.Length) - 1));
        return nl + 1;
    }

    private static int LineEnd(string text, int pos, int floor)
    {
        var from = Math.Max(floor, Math.Min(pos, text.Length));
        var nl = text.IndexOf('\n', from);
        return nl >= 0 ? nl : text.Length;
    }

    private static int LineStepDown(string text, int pos)
    {
        var lineStart = LineStart(text, pos);
        var col = pos - lineStart;
        var nl = text.IndexOf('\n', pos);
        if (nl < 0) return text.Length;
        var nextStart = nl + 1;
        var nextEnd = LineEnd(text, nextStart, nextStart);
        return Math.Min(nextStart + col, nextEnd);
    }

    private static int LineStepUp(string text, int pos)
    {
        var lineStart = LineStart(text, pos);
        if (lineStart == 0) return 0;
        var col = pos - lineStart;
        var prevEnd = lineStart - 1; // the '\n' itself
        var prevStart = LineStart(text, prevEnd);
        return Math.Min(prevStart + col, prevEnd);
    }

    private static int WordStart(string text, int pos)
    {
        var i = Math.Clamp(pos, 0, text.Length);
        while (i > 0 && TextUtil.IsWordChar(text[i - 1])) i = TextUtil.PreviousBoundary(text, i);
        return i;
    }

    private static int WordEnd(string text, int pos)
    {
        var i = Math.Clamp(pos, 0, text.Length);
        while (i < text.Length && TextUtil.IsWordChar(text[i])) i = TextUtil.NextBoundary(text, i);
        return i;
    }
}
