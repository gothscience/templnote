using System.Globalization;
using System.Runtime.InteropServices;

namespace Templnote.App.Editor;

/// <summary>
/// Spellchecking backed by the Windows COM spellchecker
/// (<c>ISpellCheckerFactory</c>, CLSID_SpellCheckerFactory), the same engine
/// behind Settings/Office squiggles — user dictionary included. All calls are
/// expected from the UI thread (this type is not thread-safe).
/// Interface GUIDs and vtable orders are from spellcheck.h (Windows SDK).
/// </summary>
public sealed class WindowsSpellChecker : IDisposable
{
    private static Guid ClsidSpellCheckerFactory = new("7AB36653-1796-484B-BDFA-E74F1DB7C1DC");
    private static Guid IidSpellCheckerFactory = new("8E018A9D-2415-4677-BF08-794EA61F94BB");

    [ComImport]
    [Guid("8E018A9D-2415-4677-BF08-794EA61F94BB")]
    [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface ISpellCheckerFactory
    {
        [PreserveSig] int get_SupportedLanguages(out IntPtr value);
        [PreserveSig] int IsSupported([MarshalAs(UnmanagedType.LPWStr)] string languageTag,
            [MarshalAs(UnmanagedType.Bool)] out bool value);
        [PreserveSig] int CreateSpellChecker([MarshalAs(UnmanagedType.LPWStr)] string languageTag,
            out ISpellChecker value);
    }

    [ComImport]
    [Guid("B6FD0B71-E2BC-4653-8D05-F197E412770B")]
    [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface ISpellChecker
    {
        [PreserveSig] int get_LanguageTag([MarshalAs(UnmanagedType.LPWStr)] out string value);
        [PreserveSig] int Check([MarshalAs(UnmanagedType.LPWStr)] string text, out IEnumSpellingError value);
        [PreserveSig] int Suggest([MarshalAs(UnmanagedType.LPWStr)] string word, out IntPtr value);
        [PreserveSig] int Add([MarshalAs(UnmanagedType.LPWStr)] string word);
        [PreserveSig] int Ignore([MarshalAs(UnmanagedType.LPWStr)] string word);
    }

    [ComImport]
    [Guid("803E3BD4-2828-4410-8290-418D1D73C762")]
    [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IEnumSpellingError
    {
        [PreserveSig] int Next(out ISpellingError value);
    }

    [ComImport]
    [Guid("B7C82D61-FBE8-4B47-9B27-6C0D2E0DE0A3")]
    [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface ISpellingError
    {
        [PreserveSig] int get_StartIndex(out uint value);
        [PreserveSig] int get_Length(out uint value);
        [PreserveSig] int get_CorrectiveAction(out int value);
        [PreserveSig] int get_Replacement([MarshalAs(UnmanagedType.LPWStr)] out string value);
    }

    [DllImport("ole32.dll")]
    private static extern int CoCreateInstance(ref Guid rclsid, IntPtr pUnkOuter, uint dwClsContext,
        ref Guid riid, out IntPtr ppv);

    private delegate int EnumStringNextDelegate(IntPtr self, uint celt, IntPtr rgelt, out uint fetched);

    private ISpellChecker? _checker;
    private object? _factory;

    public bool Available => _checker is not null;

    public WindowsSpellChecker()
    {
        try { Initialize(); }
        catch { _checker = null; }
    }

    private void Initialize()
    {
        // CLSCTX_ALL = 0x17 (inproc + local server) — factory is in-proc.
        var hr = CoCreateInstance(ref ClsidSpellCheckerFactory, IntPtr.Zero, 0x17,
            ref IidSpellCheckerFactory, out var factoryPtr);
        if (hr != 0 || factoryPtr == IntPtr.Zero) return;
        try
        {
            var factory = (ISpellCheckerFactory)Marshal.GetObjectForIUnknown(factoryPtr);
            _factory = factory;

            var languages = new List<string>();
            if (factory.get_SupportedLanguages(out var enumPtr) == 0 && enumPtr != IntPtr.Zero)
            {
                try { languages = ReadEnumString(enumPtr); }
                finally { Marshal.Release(enumPtr); }
            }
            if (languages.Count == 0) return;

            var culture = CultureInfo.CurrentUICulture.Name;
            var chosen = languages.Contains(culture) ? culture
                : languages.Contains("en-US") ? "en-US"
                : languages.FirstOrDefault(l => l.StartsWith("en", StringComparison.OrdinalIgnoreCase)) ?? languages[0];

            if (factory.CreateSpellChecker(chosen, out var checker) == 0)
                _checker = checker;
        }
        finally
        {
            Marshal.Release(factoryPtr);
        }
    }

    /// <summary>Returns (start,length) ranges in UTF-16 units for misspelled spans.</summary>
    public List<(int Start, int Length)> Check(string text)
    {
        var result = new List<(int, int)>();
        if (_checker is null || string.IsNullOrEmpty(text)) return result;
        try
        {
            if (_checker.Check(text, out var errors) != 0 || errors is null) return result;
            try
            {
                while (true)
                {
                    var rc = errors.Next(out var error);
                    if (rc != 0 || error is null) break; // S_FALSE (1) = exhausted
                    try
                    {
                        if (error.get_StartIndex(out var start) == 0
                            && error.get_Length(out var length) == 0
                            && length > 0)
                        {
                            result.Add(((int)start, (int)length));
                        }
                    }
                    finally { Marshal.ReleaseComObject(error); }
                }
            }
            finally { Marshal.ReleaseComObject(errors); }
        }
        catch { /* spellcheck is best-effort decoration */ }
        return result;
    }

    public List<string> Suggest(string word)
    {
        var result = new List<string>();
        if (_checker is null || string.IsNullOrEmpty(word)) return result;
        try
        {
            if (_checker.Suggest(word, out var enumPtr) == 0 && enumPtr != IntPtr.Zero)
            {
                try { result = ReadEnumString(enumPtr); }
                finally { Marshal.Release(enumPtr); }
            }
        }
        catch { /* best-effort */ }
        return result;
    }

    public void AddToDictionary(string word)
    {
        if (_checker is null || string.IsNullOrEmpty(word)) return;
        try { _checker.Add(word); } catch { /* best-effort */ }
    }

    private static List<string> ReadEnumString(IntPtr enumStringPtr)
    {
        var result = new List<string>();
        var vtable = Marshal.ReadIntPtr(enumStringPtr);
        var nextPtr = Marshal.ReadIntPtr(vtable, 3 * IntPtr.Size);
        var next = Marshal.GetDelegateForFunctionPointer<EnumStringNextDelegate>(nextPtr);
        const uint batch = 16;
        var buffer = Marshal.AllocHGlobal((int)(batch * IntPtr.Size));
        try
        {
            while (true)
            {
                var rc = next(enumStringPtr, batch, buffer, out var fetched);
                if (rc != 0 || fetched == 0) break;
                for (var i = 0u; i < fetched; ++i)
                {
                    var bstr = Marshal.ReadIntPtr(buffer, (int)(i * IntPtr.Size));
                    if (bstr == IntPtr.Zero) continue;
                    try { result.Add(Marshal.PtrToStringBSTR(bstr) ?? string.Empty); }
                    finally { Marshal.FreeBSTR(bstr); }
                }
                if (fetched < batch) break;
            }
        }
        finally { Marshal.FreeHGlobal(buffer); }
        return result;
    }

    public void Dispose()
    {
        try { if (_checker is not null) Marshal.ReleaseComObject(_checker); } catch { }
        try { if (_factory is not null) Marshal.ReleaseComObject(_factory); } catch { }
        _checker = null;
        _factory = null;
    }
}
