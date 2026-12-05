using System.Collections.Concurrent;
using System.Runtime.InteropServices;
using Templnote.App.Gpu;
using Templnote.App.Ui;
using Templnote.App.ViewModels;
using Templnote.App.Views;

namespace Templnote.App;

public static unsafe class Program
{
    private static readonly ConcurrentQueue<Action> UiQueue = new();
    private static nint _hwnd;
    private static GpuDevice? _gpu;
    private static TextLayoutCache? _textCache;
    private static SvgIconCache? _iconCache;
    private static WallpaperCache? _wallpaperCache;
    private static AppShell? _shell;
    private static Win32.WndProc? _wndProcDelegate;
    private const int InitialWindowWidth = 1500;
    private const int InitialWindowHeight = 1000;
    private const int MinLogicalWidth = 800;
    private const int MinLogicalHeight = 600;

    public static MainViewModel ViewModel { get; private set; } = null!;
    public static nint WindowHandle => _hwnd;
    public static MotionEngine Motion { get; } = new();
    public static void PostToUi(Action action)
    {
        UiQueue.Enqueue(action);
        if (_hwnd != 0)
        {
            Win32.PostMessageW(_hwnd, 0x8000, 0, 0);
            Win32.InvalidateRect(_hwnd, null, false);
        }
    }

    [STAThread]
    public static void Main(string[] args)
    {
        var startTicks = System.Diagnostics.Stopwatch.GetTimestamp();
        string? benchDocPath = null;
        var benchMode = false;
        for (var i = 0; i < args.Length; i++)
        {
            if (args[i] == "--bench-startup")
            {
                benchMode = true;
                if (i + 1 < args.Length && !args[i + 1].StartsWith("--", StringComparison.Ordinal))
                    benchDocPath = args[++i];
            }
        }

        AppDomain.CurrentDomain.UnhandledException += (_, e) =>
            Diagnostics.Error("Unhandled", e.ExceptionObject as Exception);
        try
        {
            RunApp(startTicks, benchMode, benchDocPath);
        }
        catch (Exception ex)
        {
            Diagnostics.Error("Fatal", ex);
            throw;
        }
    }

    // Fonts come from the system font collection (see GpuDevice); no bundled fonts ship.

    private static bool _benchMode;
    private static long _startTicks;
    private static double _msWindowShown;
    private static double _msFirstFrame;
    private static bool _firstFrameRecorded;
    private static bool _benchPrinted;

    private static double ElapsedMs(long startTicks) =>
        (System.Diagnostics.Stopwatch.GetTimestamp() - startTicks) * 1000.0 / System.Diagnostics.Stopwatch.Frequency;

    private static void RunApp(long startTicks, bool benchMode, string? benchDocPath)
    {
        _startTicks = startTicks;
        _benchMode = benchMode;

        Win32.SetProcessDpiAwarenessContext((nint)(-4)); // PerMonitorV2
        Templnote.Core.Preferences.SystemDefaultFontFamily = Win32.GetSystemDefaultFontFace();

        var hInstance = Win32.GetModuleHandleW(null);
        _wndProcDelegate = WndProc;

        fixed (char* className = "TemplnoteGpuWindow")
        {
            var wc = new Win32.WNDCLASSEXW
            {
                cbSize = (uint)Marshal.SizeOf<Win32.WNDCLASSEXW>(),
                lpfnWndProc = Marshal.GetFunctionPointerForDelegate(_wndProcDelegate),
                hInstance = hInstance,
                hCursor = Win32.LoadCursorW(0, (nint)32512), // IDC_ARROW
                lpszClassName = className
            };
            Win32.RegisterClassExW(&wc);
        }

        // Center on the work area of the active display (cursor's monitor, or nearest/primary).
        Win32.POINT cursor = default;
        Win32.GetCursorPos(&cursor);
        var monitor = Win32.MonitorFromPoint(cursor, Win32.MONITOR_DEFAULTTONEAREST);
        Win32.MONITORINFO mi = new() { cbSize = (uint)sizeof(Win32.MONITORINFO) };
        int startX = 100;
        int startY = 100;
        if (monitor != 0 && Win32.GetMonitorInfoW(monitor, &mi))
        {
            startX = Math.Max(mi.rcWork.left, mi.rcWork.left + (mi.rcWork.right - mi.rcWork.left - InitialWindowWidth) / 2);
            startY = Math.Max(mi.rcWork.top, mi.rcWork.top + (mi.rcWork.bottom - mi.rcWork.top - InitialWindowHeight) / 2);
        }

        // Create hidden first with WS_EX_NOREDIRECTIONBITMAP (0x00200000) so GDI
        // does not paint an opaque white redirection surface over DirectComposition.
        _hwnd = Win32.CreateWindowExW(
            0x00200000,
            "TemplnoteGpuWindow",
            "Templnote",
            Win32.WS_OVERLAPPEDWINDOW & ~0x00080000u, // Omit WS_SYSMENU so DWM does not draw native caption buttons
            startX, startY, InitialWindowWidth, InitialWindowHeight,
            0, 0, hInstance, 0);

        nint hIcon = 0;
        var iconPath = Path.Combine(AppContext.BaseDirectory, "Assets", "logo", "logo.ico");
        if (File.Exists(iconPath))
        {
            hIcon = Win32.LoadImageW(0, iconPath, Win32.IMAGE_ICON, 0, 0, Win32.LR_LOADFROMFILE | Win32.LR_DEFAULTSIZE);
            if (hIcon != 0)
            {
                Win32.SendMessageW(_hwnd, Win32.WM_SETICON, Win32.ICON_SMALL, hIcon);
                Win32.SendMessageW(_hwnd, Win32.WM_SETICON, Win32.ICON_BIG, hIcon);
            }
        }

        // The window surface is fully opaque (no Mica backdrop): the app paints
        // its own gradient background, which also enables ClearType text.
        // Keep the immersive dark-mode attribute in sync with the theme.
        SyncDwmTheme();
        Templnote.Core.Preferences.Instance.Changed += SyncDwmTheme;
        Templnote.Core.Preferences.Instance.Changed += ApplyUiScale;
        int backdropNone = 1; // DWMSBT_NONE
        Win32.DwmSetWindowAttribute(_hwnd, Win32.DWMWA_SYSTEMBACKDROP_TYPE, &backdropNone, sizeof(int));
        int noColor = unchecked((int)0xFFFFFFFE); // DWMWA_COLOR_NONE
        Win32.DwmSetWindowAttribute(_hwnd, 35 /*DWMWA_CAPTION_COLOR*/, &noColor, sizeof(int));
        Win32.DwmSetWindowAttribute(_hwnd, 34 /*DWMWA_BORDER_COLOR*/, &noColor, sizeof(int));
        // Trigger WM_NCCALCSIZE so the standard title bar is removed immediately.
        Win32.SetWindowPos(_hwnd, 0, 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0004 | 0x0020); // SWP_NOSIZE|SWP_NOMOVE|SWP_NOZORDER|SWP_FRAMECHANGED

        Win32.RECT rc = default;
        Win32.GetClientRect(_hwnd, &rc);
        var dpi = Win32.GetDpiForWindow(_hwnd);
        _gpu = new GpuDevice(_hwnd, (uint)Math.Max(1, rc.right - rc.left), (uint)Math.Max(1, rc.bottom - rc.top), dpi,
            Templnote.Core.Preferences.Instance.UiScale);
        SanitizeFontPreferences(_gpu);
        _textCache = new TextLayoutCache(_gpu);
        _iconCache = new SvgIconCache(_gpu);
        _wallpaperCache = new WallpaperCache(_gpu);

        var msGpuReady = ElapsedMs(startTicks);
        ViewModel = new MainViewModel(action =>
        {
            UiQueue.Enqueue(action);
            if (_hwnd != 0)
            {
                Win32.PostMessageW(_hwnd, 0x8000, 0, 0); // WM_APP wake-up
                Win32.InvalidateRect(_hwnd, null, false);
            }
        }, initialDocumentPath: benchDocPath, suppressPreferenceWrites: benchMode);
        ViewModel.NotificationRaised += (title, msg) =>
        {
            if (_hwnd == 0) return;
            void ShowIfUnfocused()
            {
                if (!Win32.IsWindowFocused(_hwnd))
                    Win32.ShowSystemNotification(_hwnd, title, msg);
            }
            UiQueue.Enqueue(ShowIfUnfocused);
            Win32.PostMessageW(_hwnd, 0x8000, 0, 0);
        };
        var msViewModelReady = ElapsedMs(startTicks);
        _shell = new AppShell(forceEditorPage: benchDocPath is not null);

        Win32.ShowWindow(_hwnd, Win32.SW_SHOW);
        Win32.DragAcceptFiles(_hwnd, true);
        _msWindowShown = ElapsedMs(startTicks);
        Win32.InvalidateRect(_hwnd, null, false);
        Win32.UpdateWindow(_hwnd);

        Win32.MSG msg = default;
        while (Win32.GetMessageW(&msg, 0, 0, 0) > 0)
        {
            while (UiQueue.TryDequeue(out var preWork))
                preWork();
            Win32.TranslateMessage(&msg);
            Win32.DispatchMessageW(&msg);
            while (UiQueue.TryDequeue(out var work))
                work();

            if (_benchMode && !_benchPrinted && _firstFrameRecorded && !ViewModel.IsInitialLoadPending)
            {
                _benchPrinted = true;
                var msReady = ElapsedMs(_startTicks);
                var blocks = ViewModel.ActiveDocument?.Blocks.Count ?? 0;
                Console.WriteLine($"GpuReady={msGpuReady:F1}ms ViewModelReady={msViewModelReady:F1}ms WindowShown={_msWindowShown:F1}ms FirstFrame={_msFirstFrame:F1}ms InteractiveReady={msReady:F1}ms Blocks={blocks}");
                Console.Out.Flush();
                Win32.PostQuitMessage(0);
            }
        }

        Templnote.Core.Preferences.Instance.Changed -= SyncDwmTheme;
        Templnote.Core.Preferences.Instance.Changed -= ApplyUiScale;
        _hwnd = 0;
        ViewModel.SaveAll();
        ViewModel.Dispose();
        while (UiQueue.TryDequeue(out var leftover))
            leftover();
        _shell.Dispose();
        if (hIcon != 0) Win32.DestroyIcon(hIcon);
        _wallpaperCache.Dispose();
        _iconCache.Dispose();
        _textCache.Dispose();
        _gpu.Dispose();
    }

    public static float CurrentAiPanelWidth { get; set; }

    public static void MinimizeWindow()
    {
        if (_hwnd != 0) Win32.ShowWindow(_hwnd, 6 /*SW_MINIMIZE*/);
    }

    public static void ToggleMaximizeWindow()
    {
        if (_hwnd != 0) Win32.ShowWindow(_hwnd, Win32.IsZoomed(_hwnd) ? 9 /*SW_RESTORE*/ : 3 /*SW_MAXIMIZE*/);
    }

    public static void CloseWindow()
    {
        if (_hwnd != 0) Win32.SendMessageW(_hwnd, 0x0010 /*WM_CLOSE*/, 0, 0);
    }

    /// <summary>
    /// Clears stored font choices whose family is not installed on this
    /// system (e.g. the formerly bundled Geist/Merriweather/Cascadia Code),
    /// so resolution falls back to the per-slot defaults.
    /// </summary>
    private static void SanitizeFontPreferences(GpuDevice gpu)
    {
        var prefs = Templnote.Core.Preferences.Instance;
        if (!string.IsNullOrWhiteSpace(prefs.SansFont)
            && !gpu.FontFamilies.Contains(TextLayoutCache.NormalizeFontName(prefs.SansFont), StringComparer.OrdinalIgnoreCase))
            prefs.SansFont = string.Empty;
        if (!string.IsNullOrWhiteSpace(prefs.SerifFont)
            && !gpu.FontFamilies.Contains(TextLayoutCache.NormalizeFontName(prefs.SerifFont), StringComparer.OrdinalIgnoreCase))
            prefs.SerifFont = string.Empty;
        if (!string.IsNullOrWhiteSpace(prefs.CodeFont)
            && !gpu.FontFamilies.Contains(TextLayoutCache.NormalizeFontName(prefs.CodeFont), StringComparer.OrdinalIgnoreCase))
            prefs.CodeFont = string.Empty;
    }

    private static void ApplyUiScale()
    {
        _gpu?.SetUiScale(Templnote.Core.Preferences.Instance.UiScale);
    }

    private static void SyncDwmTheme()
    {
        if (_hwnd == 0) return;
        int dark = ThemePalette.Current.IsDark ? 1 : 0;
        Win32.DwmSetWindowAttribute(_hwnd, Win32.DWMWA_USE_IMMERSIVE_DARK_MODE, &dark, sizeof(int));
        Win32.InvalidateRect(_hwnd, null, false);
    }

    private static nint WndProc(nint hWnd, uint msg, nint wParam, nint lParam)
    {
        switch (msg)
        {
            case Win32.WM_MOUSELEAVE:
                _shell?.OnPointerLeave(ViewModel);
                Win32.InvalidateRect(hWnd, null, false);
                return 0;
            case Win32.WM_NCCALCSIZE:
                if (wParam != 0)
                {
                    if (Win32.IsZoomed(hWnd))
                    {
                        var ncp = (Win32.NCCALCSIZE_PARAMS*)lParam;
                        var mon = Win32.MonitorFromWindow(hWnd, Win32.MONITOR_DEFAULTTONEAREST);
                        Win32.MONITORINFO mi = new() { cbSize = (uint)sizeof(Win32.MONITORINFO) };
                        if (mon != 0 && Win32.GetMonitorInfoW(mon, &mi))
                            ncp->rgrc0 = mi.rcWork;
                    }
                    return 0;
                }
                break;
            case Win32.WM_NCHITTEST:
                if (_gpu is not null)
                {
                    Win32.RECT wr = default;
                    Win32.GetWindowRect(hWnd, &wr);
                    int sx = Win32.LowWord(lParam);
                    int sy = Win32.HighWord(lParam);
                    if (!Win32.IsZoomed(hWnd))
                    {
                        const int border = 6;
                        bool left = sx < wr.left + border;
                        bool right = sx >= wr.right - border;
                        bool top = sy < wr.top + border;
                        bool bottom = sy >= wr.bottom - border;
                        if (top && left) return Win32.HTTOPLEFT;
                        if (top && right) return Win32.HTTOPRIGHT;
                        if (bottom && left) return Win32.HTBOTTOMLEFT;
                        if (bottom && right) return Win32.HTBOTTOMRIGHT;
                        if (left) return Win32.HTLEFT;
                        if (right) return Win32.HTRIGHT;
                        if (top) return Win32.HTTOP;
                        if (bottom) return Win32.HTBOTTOM;
                    }

                    var scale = 96f / _gpu.Dpi;
                    var lx = (sx - wr.left) * scale;
                    var ly = (sy - wr.top) * scale;
                    if (ly < 34f)
                    {
                        var capRight = _gpu.LogicalWidth - CurrentAiPanelWidth;
                        if (lx > 80f && lx < capRight - 114f && !(_shell?.IsCaptionInteractive(lx, ly) ?? false))
                            return Win32.HTCAPTION;
                    }
                }
                return Win32.HTCLIENT;
            case Win32.WM_ERASEBKGND:
                return 1;
            case Win32.WM_GETMINMAXINFO:
            {
                var res = Win32.DefWindowProcW(hWnd, msg, wParam, lParam);
                var mmi = (Win32.MINMAXINFO*)lParam;
                var dpi = Win32.GetDpiForWindow(hWnd);
                var scale = dpi > 0 ? dpi / 96f : 1f;
                var minW = (int)MathF.Round(MinLogicalWidth * scale);
                var minH = (int)MathF.Round(MinLogicalHeight * scale);
                if (mmi->ptMaxTrackSize.x > 0) minW = Math.Min(minW, mmi->ptMaxTrackSize.x);
                if (mmi->ptMaxTrackSize.y > 0) minH = Math.Min(minH, mmi->ptMaxTrackSize.y);
                mmi->ptMinTrackSize.x = minW;
                mmi->ptMinTrackSize.y = minH;
                return res;
            }
            case Win32.WM_SIZE:
                if (_gpu is not null)
                {
                    var w = (uint)Win32.LowWord(lParam);
                    var h = (uint)Win32.HighWord(lParam);
                    _gpu.Resize(w, h, Win32.GetDpiForWindow(hWnd));
                    Win32.InvalidateRect(hWnd, null, false);
                }
                return 0;
            case Win32.WM_DPICHANGED:
                if (_gpu is not null)
                {
                    Win32.RECT rc = default;
                    Win32.GetClientRect(hWnd, &rc);
                    _gpu.Resize((uint)(rc.right - rc.left), (uint)(rc.bottom - rc.top), Win32.LowWord(wParam));
                    Win32.InvalidateRect(hWnd, null, false);
                }
                return 0;
            case Win32.WM_PAINT:
                Win32.PAINTSTRUCT ps = default;
                Win32.BeginPaint(hWnd, &ps);
                if (_gpu is not null && _textCache is not null && _iconCache is not null && _wallpaperCache is not null && _shell is not null)
                {
                    Motion.BeginFrame();
                    _gpu.BeginFrame(ThemePalette.Current.WindowBackground.ToD2D());
                    _shell.Render(_gpu, _textCache, _iconCache, _wallpaperCache, ViewModel, _gpu.LogicalWidth, _gpu.LogicalHeight);
                    _gpu.EndFrame();
                    if (!_firstFrameRecorded)
                    {
                        _firstFrameRecorded = true;
                        _msFirstFrame = ElapsedMs(_startTicks);
                    }
                }
                Win32.EndPaint(hWnd, &ps);
                if (Motion.HasActiveAnimations)
                    Win32.InvalidateRect(hWnd, null, false);
                return 0;
            case Win32.WM_LBUTTONDOWN:
                if (_shell is not null && _gpu is not null)
                {
                    var scale = 96f / _gpu.Dpi;
                    _shell.OnPointerDown(ViewModel, Win32.LowWord(lParam) * scale, Win32.HighWord(lParam) * scale);
                    Win32.InvalidateRect(hWnd, null, false);
                }
                return 0;
            case Win32.WM_MOUSEMOVE:
                if (_shell is not null && _gpu is not null)
                {
                    var track = new Win32.TRACKMOUSEEVENT
                    {
                        cbSize = (uint)sizeof(Win32.TRACKMOUSEEVENT),
                        dwFlags = 0x00000002, // TME_LEAVE
                        hwndTrack = hWnd
                    };
                    Win32.TrackMouseEvent(ref track);
                    var scale = 96f / _gpu.Dpi;
                    if (_shell.OnPointerMove(ViewModel, Win32.LowWord(lParam) * scale, Win32.HighWord(lParam) * scale))
                        Win32.InvalidateRect(hWnd, null, false);
                }
                return 0;
            case Win32.WM_LBUTTONUP:
                if (_shell is not null)
                {
                    _shell.OnPointerUp(ViewModel);
                    Win32.InvalidateRect(hWnd, null, false);
                }
                return 0;
            case Win32.WM_MOUSEWHEEL:
                if (_shell is not null)
                {
                    _shell.OnWheel(ViewModel, Win32.HighWord(wParam));
                    Win32.InvalidateRect(hWnd, null, false);
                }
                return 0;
            case Win32.WM_DROPFILES:
                if (_shell is not null)
                {
                    var files = Win32.ReadDropFiles(wParam);
                    Win32.DragFinish(wParam);
                    if (files.Length > 0)
                    {
                        _shell.OnFilesDropped(ViewModel, files);
                        Win32.InvalidateRect(hWnd, null, false);
                    }
                }
                return 0;
            case Win32.WM_CHAR:
                if (_shell is not null && _shell.OnChar(ViewModel, (char)wParam.ToInt64()))
                    Win32.InvalidateRect(hWnd, null, false);
                return 0;
            case Win32.WM_KEYDOWN:
                if (_shell is not null)
                {
                    var ctrl = Win32.IsKeyDown(Win32.VK_CONTROL);
                    var shift = Win32.IsKeyDown(Win32.VK_SHIFT);
                    if (_shell.OnKeyDown(ViewModel, (int)wParam.ToInt64(), ctrl, shift))
                        Win32.InvalidateRect(hWnd, null, false);
                }
                return 0;
            case 0x8000: // WM_APP wake-up for UiQueue
                return 0;
            case Win32.WM_TRAYICON:
            {
                var evt = (int)lParam.ToInt64();
                if (evt is Win32.NIN_BALLOONUSERCLICK or 0x0202 /* WM_LBUTTONUP */)
                    Win32.FocusWindow(hWnd);
                return 0;
            }
            case 0x003D: // WM_GETOBJECT (UI Automation provider for the active editor)
                return _shell is not null ? _shell.GetAutomationProvider(ViewModel, wParam, lParam) : IntPtr.Zero;
            case 0x8337: // WM_TEMPLNOTE_UIA wake-up (pending automation requests)
                _shell?.ProcessAutomationRequests(ViewModel);
                return 0;
            case Win32.WM_DESTROY:
                Win32.RemoveTrayIcon(hWnd);
                Win32.PostQuitMessage(0);
                return 0;
        }
        return Win32.DefWindowProcW(hWnd, msg, wParam, lParam);
    }
}
