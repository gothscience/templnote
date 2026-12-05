using System.Runtime.InteropServices;

namespace Templnote.App.Gpu;

internal static unsafe class Win32
{
    public const int WM_DESTROY = 0x0002;
    public const int WM_SIZE = 0x0005;
    public const int WM_PAINT = 0x000F;
    public const int WM_ERASEBKGND = 0x0014;
    public const int WM_GETMINMAXINFO = 0x0024;
    public const int WM_DPICHANGED = 0x02E0;
    public const int WM_NCCALCSIZE = 0x0083;
    public const int WM_NCHITTEST = 0x0084;
    public const int WM_KEYDOWN = 0x0100;
    public const int WM_CHAR = 0x0102;
    public const int WM_MOUSEMOVE = 0x0200;
    public const int WM_MOUSELEAVE = 0x02A3;
    public const int WM_LBUTTONDOWN = 0x0201;
    public const int WM_LBUTTONUP = 0x0202;
    public const int WM_MOUSEWHEEL = 0x020A;
    public const int WM_DROPFILES = 0x0233;

    public const int HTCLIENT = 1;
    public const int HTCAPTION = 2;
    public const int HTLEFT = 10;
    public const int HTRIGHT = 11;
    public const int HTTOP = 12;
    public const int HTTOPLEFT = 13;
    public const int HTTOPRIGHT = 14;
    public const int HTBOTTOM = 15;
    public const int HTBOTTOMLEFT = 16;
    public const int HTBOTTOMRIGHT = 17;

    public const uint WS_OVERLAPPEDWINDOW = 0x00CF0000;
    public const int SW_SHOW = 5;
    public const uint MONITOR_DEFAULTTONEAREST = 0x00000002;

    public const int VK_BACK = 0x08;
    public const int VK_TAB = 0x09;
    public const int VK_RETURN = 0x0D;
    public const int VK_SHIFT = 0x10;
    public const int VK_CONTROL = 0x11;
    public const int VK_C = 0x43;
    public const int VK_V = 0x56;
    public const int VK_X = 0x58;
    public const int VK_A = 0x41;
    public const int VK_Y = 0x59;
    public const int VK_Z = 0x5A;
    public const int VK_ESCAPE = 0x1B;
    public const int VK_LEFT = 0x25;
    public const int VK_UP = 0x26;
    public const int VK_RIGHT = 0x27;
    public const int VK_DOWN = 0x28;
    public const int VK_HOME = 0x24;
    public const int VK_END = 0x23;
    public const int VK_PRIOR = 0x21; // Page Up
    public const int VK_NEXT = 0x22;  // Page Down
    public const int VK_MENU = 0x12;  // Alt
    public const int VK_F3 = 0x72;
    public const int VK_DELETE = 0x2E;

    public const int DWMWA_USE_IMMERSIVE_DARK_MODE = 20;
    public const int DWMWA_SYSTEMBACKDROP_TYPE = 38;
    public const int DWMSBT_MAINWINDOW = 2; // Mica

    public delegate nint WndProc(nint hWnd, uint msg, nint wParam, nint lParam);

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct WNDCLASSEXW
    {
        public uint cbSize;
        public uint style;
        public nint lpfnWndProc;
        public int cbClsExtra;
        public int cbWndExtra;
        public nint hInstance;
        public nint hIcon;
        public nint hCursor;
        public nint hbrBackground;
        public char* lpszMenuName;
        public char* lpszClassName;
        public nint hIconSm;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct MSG
    {
        public nint hwnd;
        public uint message;
        public nint wParam;
        public nint lParam;
        public uint time;
        public POINT pt;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct POINT { public int x, y; }
    [StructLayout(LayoutKind.Sequential)]
    public struct TRACKMOUSEEVENT
    {
        public uint cbSize;
        public uint dwFlags;
        public nint hwndTrack;
        public uint dwHoverTime;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int left, top, right, bottom; }

    [StructLayout(LayoutKind.Sequential)]
    public struct MINMAXINFO
    {
        public POINT ptReserved;
        public POINT ptMaxSize;
        public POINT ptMaxPosition;
        public POINT ptMinTrackSize;
        public POINT ptMaxTrackSize;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct NCCALCSIZE_PARAMS
    {
        public RECT rgrc0;
        public RECT rgrc1;
        public RECT rgrc2;
        public nint lppos;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct MONITORINFO
    {
        public uint cbSize;
        public RECT rcMonitor;
        public RECT rcWork;
        public uint dwFlags;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct MARGINS { public int cxLeftWidth, cxRightWidth, cyTopHeight, cyBottomHeight; }

    [DllImport("user32.dll", SetLastError = true)]
    public static extern bool SetProcessDpiAwarenessContext(nint value);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern ushort RegisterClassExW(WNDCLASSEXW* lpwcx);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern nint CreateWindowExW(
        uint dwExStyle, string lpClassName, string lpWindowName, uint dwStyle,
        int x, int y, int nWidth, int nHeight,
        nint hWndParent, nint hMenu, nint hInstance, nint lpParam);

    [DllImport("user32.dll")] public static extern bool ShowWindow(nint hWnd, int nCmdShow);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(nint hWnd, nint hWndInsertAfter, int X, int Y, int cx, int cy, uint uFlags);
    [DllImport("user32.dll")] public static extern bool UpdateWindow(nint hWnd);
    [DllImport("user32.dll")] public static extern void PostQuitMessage(int nExitCode);
    [DllImport("user32.dll")] public static extern nint DefWindowProcW(nint hWnd, uint msg, nint wParam, nint lParam);
    [DllImport("user32.dll")] public static extern int GetMessageW(MSG* lpMsg, nint hWnd, uint wMsgFilterMin, uint wMsgFilterMax);
    [DllImport("user32.dll")] public static extern bool TranslateMessage(MSG* lpMsg);
    [DllImport("user32.dll")] public static extern nint DispatchMessageW(MSG* lpMsg);
    public const int WM_SETICON = 0x0080;
    public const int ICON_SMALL = 0;
    public const int ICON_BIG = 1;
    public const uint IMAGE_ICON = 1;
    public const uint LR_LOADFROMFILE = 0x0010;
    public const uint LR_DEFAULTSIZE = 0x0040;
    public const uint FR_PRIVATE = 0x10;

    [StructLayout(LayoutKind.Sequential)]
    public struct PAINTSTRUCT
    {
        public nint hdc;
        public int fErase;
        public RECT rcPaint;
        public int fRestore;
        public int fIncUpdate;
        public fixed byte rgbReserved[32];
    }

    [DllImport("user32.dll")] public static extern nint BeginPaint(nint hWnd, PAINTSTRUCT* lpPaint);
    [DllImport("user32.dll")] public static extern bool EndPaint(nint hWnd, PAINTSTRUCT* lpPaint);
    [DllImport("user32.dll")] public static extern nint SendMessageW(nint hWnd, uint msg, nint wParam, nint lParam);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern nint LoadImageW(nint hInst, string name, uint type, int cx, int cy, uint fuLoad);
    public const int DEFAULT_GUI_FONT = 17;

    [DllImport("gdi32.dll")] public static extern nint GetStockObject(int fnObject);
    [DllImport("gdi32.dll", CharSet = CharSet.Unicode)] public static extern int GetTextFaceW(nint hgdiobj, int cch, char* lpszFace);

    /// <summary>Returns the Windows default UI (message) font family name, e.g. "Segoe UI".</summary>
    public static string GetSystemDefaultFontFace()
    {
        var font = GetStockObject(DEFAULT_GUI_FONT);
        if (font != 0)
        {
            Span<char> buffer = stackalloc char[64];
            fixed (char* p = buffer)
            {
                var len = GetTextFaceW(font, buffer.Length, p);
                if (len > 0) return new string(buffer[..len]);
            }
        }
        return "Segoe UI";
    }
    [DllImport("user32.dll")] public static extern bool OpenClipboard(nint hWndNewOwner);
    [DllImport("user32.dll")] public static extern bool CloseClipboard();
    [DllImport("user32.dll")] public static extern bool EmptyClipboard();
    [DllImport("user32.dll")] public static extern nint GetClipboardData(uint uFormat);
    [DllImport("user32.dll")] public static extern nint SetClipboardData(uint uFormat, nint hMem);
    [DllImport("kernel32.dll")] public static extern nint GlobalLock(nint hMem);
    [DllImport("kernel32.dll")] public static extern bool GlobalUnlock(nint hMem);
    [DllImport("kernel32.dll")] public static extern nint GlobalAlloc(uint uFlags, nuint dwBytes);
    [DllImport("kernel32.dll")] public static extern nuint GlobalSize(nint hMem);

    private static bool TryOpenClipboard(nint hWnd)
    {
        for (var i = 0; i < 5; i++)
        {
            if (OpenClipboard(hWnd)) return true;
            Thread.Sleep(10);
        }
        return false;
    }

    public static string? GetClipboardText(nint hWnd)
    {
        if (!TryOpenClipboard(hWnd)) return null;
        try
        {
            var h = GetClipboardData(13); // CF_UNICODETEXT
            if (h == 0) return null;
            var ptr = GlobalLock(h);
            if (ptr == 0) return null;
            try { return Marshal.PtrToStringUni(ptr); }
            finally { GlobalUnlock(h); }
        }
        finally { CloseClipboard(); }
    }

    public static void SetClipboardText(nint hWnd, string text)
    {
        if (!TryOpenClipboard(hWnd)) return;
        try
        {
            EmptyClipboard();
            var bytes = (nuint)((text.Length + 1) * 2);
            var hMem = GlobalAlloc(0x0042, bytes); // GMEM_MOVEABLE | GMEM_ZEROINIT
            if (hMem == 0) return;
            var ptr = GlobalLock(hMem);
            if (ptr == 0)
            {
                GlobalFree(hMem);
                return;
            }
            Marshal.Copy(text.ToCharArray(), 0, ptr, text.Length);
            GlobalUnlock(hMem);
            if (SetClipboardData(13, hMem) == 0)
                GlobalFree(hMem);
        }
        finally { CloseClipboard(); }
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern uint RegisterClipboardFormat(string lpszFormat);

    private static uint _htmlClipboardFormat;
    private static uint _templnoteBlocksClipboardFormat;

    /// <summary>CF_HTML format id ("HTML Format"), registered lazily.</summary>
    public static uint HtmlClipboardFormat
        => _htmlClipboardFormat != 0 ? _htmlClipboardFormat : _htmlClipboardFormat = RegisterClipboardFormat("HTML Format");

    /// <summary>Private format carrying Templnote block JSON for rich paste.</summary>
    public static uint TemplnoteBlocksClipboardFormat
        => _templnoteBlocksClipboardFormat != 0 ? _templnoteBlocksClipboardFormat : _templnoteBlocksClipboardFormat = RegisterClipboardFormat("Templnote Blocks");

    /// <summary>Replaces the clipboard contents with several formats at once
    /// (CF_UNICODETEXT=13, CF_HTML, "Templnote Blocks", …).</summary>
    public static void SetClipboardFormats(nint hWnd, IReadOnlyList<(uint Format, byte[] Data)> formats)
    {
        if (!TryOpenClipboard(hWnd)) return;
        try
        {
            EmptyClipboard();
            foreach (var (format, data) in formats)
            {
                var hMem = GlobalAlloc(0x0042, (nuint)Math.Max(1, data.Length)); // GMEM_MOVEABLE | GMEM_ZEROINIT
                if (hMem == 0) continue;
                var ptr = GlobalLock(hMem);
                if (ptr == 0) { GlobalFree(hMem); continue; }
                Marshal.Copy(data, 0, ptr, data.Length);
                GlobalUnlock(hMem);
                if (SetClipboardData(format, hMem) == 0)
                    GlobalFree(hMem);
            }
        }
        finally { CloseClipboard(); }
    }

    public static byte[]? GetClipboardBytes(nint hWnd, uint format)
    {
        if (!TryOpenClipboard(hWnd)) return null;
        try
        {
            var h = GetClipboardData(format);
            if (h == 0) return null;
            var size = GlobalSize(h);
            if (size == 0) return null;
            var ptr = GlobalLock(h);
            if (ptr == 0) return null;
            try
            {
                var bytes = new byte[(int)size];
                Marshal.Copy(ptr, bytes, 0, bytes.Length);
                return bytes;
            }
            finally { GlobalUnlock(h); }
        }
        finally { CloseClipboard(); }
    }

    [DllImport("kernel32.dll")]
    public static extern nint GlobalFree(nint hMem);

    [DllImport("user32.dll")]
    public static extern bool DestroyIcon(nint hIcon);

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct OPENFILENAMEW
    {
        public int lStructSize;
        public nint hwndOwner;
        public nint hInstance;
        public string? lpstrFilter;
        public nint lpstrCustomFilter;
        public int nMaxCustFilter;
        public int nFilterIndex;
        public nint lpstrFile;
        public int nMaxFile;
        public nint lpstrFileTitle;
        public int nMaxFileTitle;
        public string? lpstrInitialDir;
        public string? lpstrTitle;
        public int Flags;
        public short nFileOffset;
        public short nFileExtension;
        public string? lpstrDefExt;
        public nint lCustData;
        public nint lpfnHook;
        public string? lpTemplateName;
        public nint pvReserved;
        public int dwReserved;
        public int FlagsEx;
    }

    [DllImport("comdlg32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool GetOpenFileNameW(ref OPENFILENAMEW lpofn);

    public static string? PickImageFile(nint owner)
        => PickSingleFile(owner, "Select Image", "Images\0*.png;*.jpg;*.jpeg;*.webp;*.bmp\0All Files\0*.*\0\0");

    public static string? PickSingleFile(nint owner, string title = "Select File", string filter = "All Files\0*.*\0\0")
    {
        var buffer = new char[4096];
        var handle = GCHandle.Alloc(buffer, GCHandleType.Pinned);
        try
        {
            var ofn = new OPENFILENAMEW
            {
                lStructSize = Marshal.SizeOf<OPENFILENAMEW>(),
                hwndOwner = owner,
                lpstrFilter = filter,
                lpstrFile = handle.AddrOfPinnedObject(),
                nMaxFile = buffer.Length,
                lpstrTitle = title,
                Flags = 0x00080000 | 0x00001000 | 0x00000800 // OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST
            };
            if (!GetOpenFileNameW(ref ofn)) return null;
            return new string(buffer).TrimEnd('\0');
        }
        finally
        {
            handle.Free();
        }
    }

    [DllImport("comdlg32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool GetSaveFileNameW(ref OPENFILENAMEW lpofn);

    public static string? PickSaveFile(nint owner, string defaultFileName, string filter, string defExt)
    {
        var buffer = new char[4096];
        defaultFileName.CopyTo(0, buffer, 0, Math.Min(defaultFileName.Length, buffer.Length - 1));
        var handle = GCHandle.Alloc(buffer, GCHandleType.Pinned);
        try
        {
            var ofn = new OPENFILENAMEW
            {
                lStructSize = Marshal.SizeOf<OPENFILENAMEW>(),
                hwndOwner = owner,
                lpstrFilter = filter,
                lpstrFile = handle.AddrOfPinnedObject(),
                nMaxFile = buffer.Length,
                lpstrDefExt = defExt,
                Flags = 0x00080000 | 0x00000002 | 0x00000800 | 0x00001000 // EXPLORER | OVERWRITEPROMPT | PATHMUSTEXIST | FILEMUSTEXIST-ish
            };
            if (!GetSaveFileNameW(ref ofn)) return null;
            return new string(buffer).TrimEnd('\0');
        }
        finally
        {
            handle.Free();
        }
    }

    [DllImport("user32.dll")] public static extern bool IsClipboardFormatAvailable(uint format);

    public static bool TryGetClipboardImageBmpBytes(nint hWnd, out byte[] bmpBytes)
    {
        bmpBytes = Array.Empty<byte>();
        const uint CF_DIB = 8;
        if (!IsClipboardFormatAvailable(CF_DIB)) return false;
        if (!TryOpenClipboard(hWnd)) return false;
        try
        {
            var handle = GetClipboardData(CF_DIB);
            if (handle == 0) return false;
            var ptr = GlobalLock(handle);
            if (ptr == 0) return false;
            try
            {
                int dibSize = (int)GlobalSize(handle);
                if (dibSize < 40) return false;
                int headerSize = Marshal.ReadInt32(ptr, 0);
                int width = Marshal.ReadInt32(ptr, 4);
                int height = Marshal.ReadInt32(ptr, 8);
                int bpp = Marshal.ReadInt16(ptr, 14);
                int compression = Marshal.ReadInt32(ptr, 16);
                int clrUsed = Marshal.ReadInt32(ptr, 32);
                if (headerSize < 40 || headerSize > dibSize || width <= 0 || height == 0) return false;

                int extraBytes = 0;
                if (headerSize == 40 && compression == 3 /* BI_BITFIELDS */)
                    extraBytes = 12;
                else if (bpp <= 8)
                    extraBytes = (clrUsed > 0 ? clrUsed : (1 << bpp)) * 4;
                else if (clrUsed > 0)
                    extraBytes = clrUsed * 4;

                bmpBytes = new byte[14 + dibSize];
                bmpBytes[0] = (byte)'B';
                bmpBytes[1] = (byte)'M';
                BitConverter.TryWriteBytes(bmpBytes.AsSpan(2, 4), bmpBytes.Length);
                BitConverter.TryWriteBytes(bmpBytes.AsSpan(10, 4), 14 + headerSize + extraBytes);
                Marshal.Copy(ptr, bmpBytes, 14, dibSize);
                return true;
            }
            finally { GlobalUnlock(handle); }
        }
        catch { return false; }
        finally { CloseClipboard(); }
    }

    public static string[] PickFiles(nint owner)
    {
        var buffer = new char[8192];
        var handle = GCHandle.Alloc(buffer, GCHandleType.Pinned);
        try
        {
            var ofn = new OPENFILENAMEW
            {
                lStructSize = Marshal.SizeOf<OPENFILENAMEW>(),
                hwndOwner = owner,
                lpstrFilter = "All Files\0*.*\0Images\0*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif\0Videos\0*.mp4;*.mkv;*.mov;*.avi;*.webm\0\0",
                lpstrFile = handle.AddrOfPinnedObject(),
                nMaxFile = buffer.Length,
                lpstrTitle = "Attach Files",
                Flags = 0x00080000 | 0x00000200 | 0x00001000 | 0x00000800 // OFN_EXPLORER | OFN_ALLOWMULTISELECT | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST
            };
            if (!GetOpenFileNameW(ref ofn)) return Array.Empty<string>();
            var raw = new string(buffer);
            var parts = raw.Split('\0', StringSplitOptions.RemoveEmptyEntries);
            if (parts.Length == 0) return Array.Empty<string>();
            if (parts.Length == 1) return [parts[0]];
            var dir = parts[0];
            var result = new string[parts.Length - 1];
            for (int i = 1; i < parts.Length; i++)
                result[i - 1] = Path.Combine(dir, parts[i]);
            return result;
        }
        finally
        {
            handle.Free();
        }
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct BROWSEINFOW
    {
        public nint hwndOwner;
        public nint pidlRoot;
        public nint pszDisplayName;
        public string lpszTitle;
        public uint ulFlags;
        public nint lpfn;
        public nint lParam;
        public int iImage;
    }

    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    private static extern nint SHBrowseForFolderW(ref BROWSEINFOW lpbi);

    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    private static extern bool SHGetPathFromIDListW(nint pidl, char* pszPath);

    [DllImport("ole32.dll")]
    private static extern void CoTaskMemFree(nint pv);

    public static string? PickFolder(nint owner)
    {
        var bi = new BROWSEINFOW
        {
            hwndOwner = owner,
            lpszTitle = "Select Folder to Attach",
            ulFlags = 0x0040 | 0x0001 // BIF_NEWDIALOGSTYLE | BIF_RETURNONLYFSDIRS
        };
        var pidl = SHBrowseForFolderW(ref bi);
        if (pidl == 0) return null;
        try
        {
            var pathBuf = new char[4096];
            fixed (char* pBuf = pathBuf)
                return SHGetPathFromIDListW(pidl, pBuf) ? new string(pathBuf).TrimEnd('\0') : null;
        }
        finally
        {
            CoTaskMemFree(pidl);
        }
    }

    [DllImport("shell32.dll")] public static extern void DragAcceptFiles(nint hWnd, bool fAccept);
    [DllImport("shell32.dll", CharSet = CharSet.Unicode)] public static extern uint DragQueryFileW(nint hDrop, uint iFile, char* lpszFile, uint cch);
    [DllImport("shell32.dll")] public static extern void DragFinish(nint hDrop);

    public static string[] ReadDropFiles(nint hDrop)
    {
        uint count = DragQueryFileW(hDrop, 0xFFFFFFFF, null, 0);
        if (count == 0) return Array.Empty<string>();
        var list = new List<string>((int)count);
        for (uint i = 0; i < count; i++)
        {
            uint needed = DragQueryFileW(hDrop, i, null, 0);
            if (needed == 0) continue;
            var buf = new char[needed + 1];
            fixed (char* pBuf = buf)
            {
                uint len = DragQueryFileW(hDrop, i, pBuf, (uint)buf.Length);
                if (len > 0) list.Add(new string(buf, 0, (int)len));
            }
        }
        return list.ToArray();
    }

    public static string[] GetClipboardFiles(nint hWnd)
    {
        if (!TryOpenClipboard(hWnd)) return Array.Empty<string>();
        try
        {
            var h = GetClipboardData(15); // CF_HDROP
            if (h == 0) return Array.Empty<string>();
            return ReadDropFiles(h);
        }
        finally { CloseClipboard(); }
    }

    public static string? TrySaveClipboardImage(nint hWnd)
    {
        if (!TryGetClipboardImageBmpBytes(hWnd, out var bmpBytes)) return null;
        try
        {
            var dir = Path.Combine(Templnote.Engine.AppPaths.AttachmentsDirectory(), "clipboard");
            Directory.CreateDirectory(dir);
            var file = Path.Combine(dir, $"paste-{DateTime.Now:yyyyMMdd-HHmmss-fff}.bmp");
            File.WriteAllBytes(file, bmpBytes);
            return file;
        }
        catch { return null; }
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct SHFILEOPSTRUCTW
    {
        public nint hwnd;
        public uint wFunc;
        public string pFrom;
        public string? pTo;
        public ushort fFlags;
        public int fAnyOperationsAborted;
        public nint hNameMappings;
        public string? lpszProgressTitle;
    }

    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    private static extern int SHFileOperationW(ref SHFILEOPSTRUCTW lpFileOp);

    public static bool MoveToRecycleBin(string path)
    {
        var op = new SHFILEOPSTRUCTW
        {
            wFunc = 3, // FO_DELETE
            pFrom = path + "\0\0",
            fFlags = 0x0040 | 0x0010 | 0x0004 // FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT
        };
        return SHFileOperationW(ref op) == 0;
    }

    [DllImport("user32.dll")] public static extern bool InvalidateRect(nint hWnd, RECT* lpRect, bool bErase);
    [DllImport("user32.dll")] public static extern bool GetClientRect(nint hWnd, RECT* lpRect);
    [DllImport("user32.dll")] public static extern nint GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(nint hWnd);
    [DllImport("user32.dll")] public static extern bool IsIconic(nint hWnd);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern nint LoadIconW(nint hInstance, nint lpIconName);

    public const int WM_TRAYICON = 0x8001;
    public const int NIN_BALLOONUSERCLICK = 0x0405;
    private const int SW_RESTORE = 9;
    private static bool _trayRegistered;

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct NOTIFYICONDATAW
    {
        public uint cbSize;
        public nint hWnd;
        public uint uID;
        public uint uFlags;
        public uint uCallbackMessage;
        public nint hIcon;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string szTip;
        public uint dwState;
        public uint dwStateMask;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string szInfo;
        public uint uTimeoutOrVersion;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)] public string szInfoTitle;
        public uint dwInfoFlags;
        public Guid guidItem;
        public nint hBalloonIcon;
    }

    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    private static extern bool Shell_NotifyIconW(uint dwMessage, ref NOTIFYICONDATAW lpData);

    public static bool IsWindowFocused(nint hWnd) => hWnd != 0 && GetForegroundWindow() == hWnd;

    public static void FocusWindow(nint hWnd)
    {
        if (hWnd == 0) return;
        if (IsIconic(hWnd)) ShowWindow(hWnd, SW_RESTORE);
        SetForegroundWindow(hWnd);
    }

    public static void ShowSystemNotification(nint hWnd, string title, string message)
    {
        if (hWnd == 0 || string.IsNullOrWhiteSpace(message)) return;
        const uint NIM_ADD = 0x00;
        const uint NIM_MODIFY = 0x01;
        const uint NIF_MESSAGE = 0x01;
        const uint NIF_ICON = 0x02;
        const uint NIF_TIP = 0x04;
        const uint NIF_INFO = 0x10;
        const uint NIIF_INFO = 0x01;

        var safeTitle = title.Length > 63 ? title[..63] : title;
        var safeMsg = message.Length > 255 ? message[..255] : message;

        var nid = new NOTIFYICONDATAW
        {
            cbSize = (uint)Marshal.SizeOf<NOTIFYICONDATAW>(),
            hWnd = hWnd,
            uID = 1,
            uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_INFO,
            uCallbackMessage = WM_TRAYICON,
            hIcon = LoadIconW(0, 32512), // IDI_APPLICATION
            szTip = "Templnote",
            szInfoTitle = safeTitle,
            szInfo = safeMsg,
            uTimeoutOrVersion = 5000,
            dwInfoFlags = NIIF_INFO
        };

        if (!_trayRegistered)
        {
            _trayRegistered = Shell_NotifyIconW(NIM_ADD, ref nid);
        }
        else
        {
            Shell_NotifyIconW(NIM_MODIFY, ref nid);
        }
    }

    public static void RemoveTrayIcon(nint hWnd)
    {
        if (!_trayRegistered || hWnd == 0) return;
        var nid = new NOTIFYICONDATAW
        {
            cbSize = (uint)Marshal.SizeOf<NOTIFYICONDATAW>(),
            hWnd = hWnd,
            uID = 1
        };
        Shell_NotifyIconW(0x02 /* NIM_DELETE */, ref nid);
        _trayRegistered = false;
    }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(nint hWnd, RECT* lpRect);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(nint hwnd);
    [DllImport("user32.dll")] public static extern short GetKeyState(int nVirtKey);
    [DllImport("user32.dll")] public static extern bool IsZoomed(nint hWnd);
    [DllImport("user32.dll")] public static extern bool GetCursorPos(POINT* lpPoint);
    [DllImport("user32.dll")] public static extern nint MonitorFromPoint(POINT pt, uint dwFlags);
    [DllImport("user32.dll")] public static extern nint MonitorFromWindow(nint hwnd, uint dwFlags);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern bool GetMonitorInfoW(nint hMonitor, MONITORINFO* lpmi);
    [DllImport("user32.dll")] public static extern nint LoadCursorW(nint hInstance, nint lpCursorName);
    [DllImport("user32.dll")] public static extern bool TrackMouseEvent(ref TRACKMOUSEEVENT lpEventTrack);
    [DllImport("user32.dll")] public static extern bool PostMessageW(nint hWnd, uint msg, nint wParam, nint lParam);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] public static extern nint GetModuleHandleW(string? lpModuleName);

    [DllImport("dwmapi.dll")] public static extern int DwmExtendFrameIntoClientArea(nint hwnd, MARGINS* pMarInset);
    [DllImport("dwmapi.dll")] public static extern int DwmSetWindowAttribute(nint hwnd, int dwAttribute, int* pvAttribute, int cbAttribute);

    public static bool IsKeyDown(int vk) => (GetKeyState(vk) & 0x8000) != 0;
    public static int LowWord(nint value) => (short)(value.ToInt64() & 0xFFFF);
    public static int HighWord(nint value) => (short)((value.ToInt64() >> 16) & 0xFFFF);
}
