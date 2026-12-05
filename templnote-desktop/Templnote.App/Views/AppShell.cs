using System.Diagnostics;
using Templnote.App.Editor;
using Templnote.App.Gpu;
using Templnote.App.Ui;
using Templnote.App.ViewModels;
using Templnote.Core;
using Templnote.Store;

namespace Templnote.App.Views;

public enum AppPageKind { Home, Editor, Graph, Settings }

/// <summary>
/// Root GPU-rendered application shell: custom Gradient caption bar,
/// Fluent SVG icon nav rail, file explorer, and Home/Editor/Graph/Settings.
/// </summary>
public sealed class AppShell : IDisposable
{
    private readonly SplitTreeRenderer _splitRenderer = new();
    private readonly List<(GpuRect Rect, Action OnClick)> _clickTargets = new();
    private readonly HomePreviewCache _homePreviews = new();
    private readonly GraphView _graphView = new();
    private AppPageKind _activePage;

    public AppShell(bool forceEditorPage = false)
    {
        _activePage = forceEditorPage || (Preferences.Instance.RestoreLastSession && File.Exists(Preferences.Instance.LastDocumentPath))
            ? AppPageKind.Editor
            : AppPageKind.Home;
        _splitRenderer.SearchRequested += OpenGlobalSearch;
        Templnote.App.Editor.GpuEditorSurface.ImagePreviewRequested += OnImagePreviewRequested;
        Templnote.App.Editor.GpuEditorSurface.SubpageOpenRequested += OnSubpageOpenRequested;
        Templnote.App.Editor.GpuEditorSurface.GridRowOpenRequested += OnGridRowOpenRequested;
        Templnote.App.Editor.GpuEditorSurface.BreadcrumbNavigateRequested += OnBreadcrumbNavigateRequested;
    }

    private void OnImagePreviewRequested(string path) => _previewImagePath = path;
    private void OnSubpageOpenRequested(string path) { if (File.Exists(path)) { Program.ViewModel.LoadDocument(path); _activePage = AppPageKind.Editor; _pageAppearanceOpen = false; } }
    private void OnGridRowOpenRequested(string path) { if (File.Exists(path)) { Program.ViewModel.OpenGridRowInSplit(path); _activePage = AppPageKind.Editor; _pageAppearanceOpen = false; } }
    private void OnBreadcrumbNavigateRequested(string? folderRel) { _homeFolderPath = string.IsNullOrEmpty(folderRel) ? null : Path.Combine(Templnote.Engine.AppPaths.DocumentsDirectory(), folderRel); _activePage = AppPageKind.Home; _pageAppearanceOpen = false; }
    private void OnDocumentTypewriterRequested(Templnote.App.ViewModels.DocumentSessionViewModel doc, System.Collections.Generic.IReadOnlyList<(string Id, string Text)> before) => _splitRenderer.StartTypewriterForDocument(doc, before);

    private bool _pageAppearanceOpen;

    private void OpenGlobalSearch()
    {
        _globalSearchOpen = true;
        _globalSearchSelected = 0;
        _globalSearchNeedsSync = true;
    }
    private AppPageKind _lastRenderedPage = (AppPageKind)(-1);
    private string? _homeFolderPath;
    private bool _homeSortByModified = true;
    private bool _homeSortAscending;
    private float _homeScrollY;
    private float _homeMaxScrollY;
    private float _homeFoldersScrollX;
    private float _homeFoldersMaxScrollX;
    private GpuRect _homeFoldersRowRect;
    private float _homeDocsScrollX;
    private float _homeDocsMaxScrollX;
    private GpuRect _homeDocsRowRect;
    private bool _navCollapsed = Preferences.Instance.NavPaneCollapsed;
    private bool _explorerCollapsed = !Preferences.Instance.ExpandExplorerOnLaunch;
    private string? _curWallpaperPath;
    private string? _prevWallpaperPath;
    private AppPageKind _lastPage = AppPageKind.Home;
    private AppPageKind? _prevPage;
    private string _searchQuery = string.Empty;
    private bool _globalSearchOpen;
    private int _globalSearchSelected;
    private GpuRect _globalSearchModalRect;
    private bool _globalSearchNeedsSync;
    private bool _pageTransitionActive;
    private string _settingsSection = "General";
    private string _settingsSearch = string.Empty;
    private string _activeSettingsField = string.Empty;
    private string? _connectProviderModal;
    private bool _connectProviderKeyVisible;
    private GpuRect _connectProviderModalRect;
    private string? _providerMenuOpen;
    private GpuRect _providerMenuRect;
    private string _modelsSearch = string.Empty;
    private readonly HashSet<string> _expandedModelProviders = new(StringComparer.OrdinalIgnoreCase) { "openrouter", "google" };
    private bool _aiModelPickerOpen;
    private GpuRect _aiModelPickerRect;
    private string _aiModelPickerSearch = string.Empty;
    private float _aiModelPickerScrollY;
    private float _aiModelPickerMaxScroll;
    private float _aiModelPickerListHeight;
    private int _aiModelPickerSelected;
    private readonly List<(float Y, float Height)> _aiModelPickerRowBounds = new();
    private float _hoverX = -1f;
    private float _hoverY = -1f;
    private int _lastHoveredIndex = -1;
    private MainViewModel? _wiredTypewriterVm;

    public void Dispose()
    {
        Templnote.App.Editor.GpuEditorSurface.ImagePreviewRequested -= OnImagePreviewRequested;
        Templnote.App.Editor.GpuEditorSurface.SubpageOpenRequested -= OnSubpageOpenRequested;
        Templnote.App.Editor.GpuEditorSurface.GridRowOpenRequested -= OnGridRowOpenRequested;
        Templnote.App.Editor.GpuEditorSurface.BreadcrumbNavigateRequested -= OnBreadcrumbNavigateRequested;
        if (_wiredTypewriterVm is not null) { _wiredTypewriterVm.DocumentTypewriterRequested -= OnDocumentTypewriterRequested; _wiredTypewriterVm = null; }
        _splitRenderer.Dispose();
    }

    public void Render(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, WallpaperCache wallpaper, MainViewModel vm, float width, float height)
    {
        if (!ReferenceEquals(_wiredTypewriterVm, vm))
        {
            if (_wiredTypewriterVm is not null) _wiredTypewriterVm.DocumentTypewriterRequested -= OnDocumentTypewriterRequested;
            _wiredTypewriterVm = vm;
            vm.DocumentTypewriterRequested += OnDocumentTypewriterRequested;
        }
        var theme = ThemePalette.Current;
        _clickTargets.Clear();
        if (_activePage != AppPageKind.Settings) CloseFontPopup();

        var wp = vm.Preferences.WallpaperPath;
        if (!string.Equals(wp, _curWallpaperPath, StringComparison.OrdinalIgnoreCase))
        {
            _prevWallpaperPath = _curWallpaperPath;
            _curWallpaperPath = wp;
            Program.Motion.Snap("bg.wallpaperFade", 0f);
        }

        var wpT = Program.Motion.Tween("bg.wallpaperFade", 1f, 0.35f, Easing.CubicOut);
        if (!string.IsNullOrWhiteSpace(_prevWallpaperPath) && wpT < 0.999f)
            wallpaper.Draw(_prevWallpaperPath, width, height, 0.85f * (1f - wpT));

        if (!string.IsNullOrWhiteSpace(wp))
            wallpaper.Draw(wp, width, height, 0.85f * wpT);
        else
        {
            var grad = theme.GetBackgroundGradient();
            var start = Program.Motion.TweenColor("bg.gradStart", grad.Start, 0.35f, Easing.CubicOut);
            var end = Program.Motion.TweenColor("bg.gradEnd", grad.End, 0.35f, Easing.CubicOut);
            GpuDraw.FillMeshGradient(gpu, new GpuRect(0, 0, width, height), start, end, vm.Preferences.BackgroundGrain);
        }

        const float captionH = 34f;
        var navW = Program.Motion.Tween("shell.navW", _navCollapsed ? 0f : 48f, 0.28f, Easing.QuintOut);
        var explorerW = Program.Motion.Tween("shell.explorerW", _explorerCollapsed ? 0f : 200f, 0.28f, Easing.QuintOut);
        var aiPanelW = Math.Clamp(
            Program.Motion.Spring("shell.aiPanelW", vm.Harness.IsPanelOpen ? 340f : 0f, 300f, 34f),
            0f, 340f);
        Program.CurrentAiPanelWidth = aiPanelW;

        RenderCaptionBar(gpu, cache, icons, vm, Math.Max(200f, width - aiPanelW), captionH, theme);

        if (navW > 0.5f)
        {
            var navRect = new GpuRect(0, captionH, navW, height - captionH);
            GpuDraw.PushClip(gpu, navRect);
            RenderNavRail(gpu, icons, new GpuRect(navW - 48f, captionH, 48f, height - captionH), theme);
            GpuDraw.PopClip(gpu);
        }

        if (explorerW > 0.5f)
        {
            var expRect = new GpuRect(navW, captionH, explorerW, height - captionH);
            GpuDraw.PushClip(gpu, expRect);
            RenderExplorer(gpu, cache, icons, wallpaper, vm, new GpuRect(navW + explorerW - 200f, captionH, 200f, height - captionH), theme);
            GpuDraw.PopClip(gpu);
        }

        var contentX = navW + explorerW;
        var contentRect = new GpuRect(contentX, captionH, Math.Max(100f, width - contentX - aiPanelW), Math.Max(100f, height - captionH));

        if (_activePage != _lastPage)
        {
            _prevPage = _lastPage;
            _lastPage = _activePage;
            Program.Motion.Snap("shell.pageSpring", 0f);
        }

        var pageSpring = Program.Motion.Spring("shell.pageSpring", 100f, stiffness: 160f, damping: 22f);
        var pageT = pageSpring / 100f;
        if (pageSpring < 99.9f && _prevPage is { } prev && !MotionEngine.IsReducedMotion)
        {
            RenderPageTransition(gpu, cache, icons, wallpaper, vm, prev, _activePage, contentRect, theme, vm.Preferences.PageTransitionStyle, pageT);
        }
        else
        {
            _pageTransitionActive = false;
            _prevPage = null;
            RenderPage(gpu, cache, icons, wallpaper, vm, _activePage, contentRect, theme);
        }

        if (_globalSearchOpen)
        {
            if (_globalSearchNeedsSync)
            {
                _globalSearchNeedsSync = false;
                _ = Task.Run(vm.SyncSearchIndex);
                if (_searchQuery.Length > 0) vm.Search(_searchQuery);
            }
            RenderGlobalSearchModal(gpu, cache, icons, vm, width, height, theme);
        }

        if (vm.Harness.IsInlineEditOpen && _activePage == AppPageKind.Editor)
            RenderInlineAiBar(gpu, cache, icons, vm, contentRect, theme);

        if (aiPanelW > 0.5f)
        {
            var panelRect = new GpuRect(width - aiPanelW, 0f, aiPanelW, Math.Max(100f, height));
            GpuDraw.PushClip(gpu, panelRect);
            RenderAiSidePanel(gpu, cache, icons, wallpaper, vm, new GpuRect(width - aiPanelW, 0f, 340f, Math.Max(100f, height)), theme);
            GpuDraw.PopClip(gpu);
        }

        if (_versionHistoryOpen)
            RenderVersionHistoryModal(gpu, cache, vm, width, height, theme);

        if (_linksPanelOpen)
            RenderLinksModal(gpu, cache, vm, width, height, theme);

        if (_trashOpen)
            RenderTrashModal(gpu, cache, vm, width, height, theme);

        if (_connectProviderModal is not null)
            RenderConnectProviderModal(gpu, cache, icons, vm, width, height, theme);

        if (_previewImagePath is not null)
            RenderImageLightbox(gpu, cache, wallpaper, width, height, theme);

        float flyoutVis = Program.Motion.Damp("app.pageAppearanceVis", _pageAppearanceOpen && _activePage == AppPageKind.Editor ? 1f : 0f, 18f);
        if (flyoutVis > 0.02f && vm.ActiveDocument is not null)
            RenderPageAppearanceFlyout(gpu, cache, icons, vm, width, theme, flyoutVis);

        if (!string.IsNullOrEmpty(vm.StatusNotification))
            RenderToastNotification(gpu, cache, vm, width, height, theme);
    }

    private void RenderPage(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        WallpaperCache wallpaper,
        MainViewModel vm,
        AppPageKind page,
        GpuRect contentRect,
        ThemePalette theme,
        bool recordTargets = true)
    {
        var savedCount = _clickTargets.Count;
        switch (page)
        {
            case AppPageKind.Editor:
                _splitRenderer.Render(gpu, cache, icons, wallpaper, vm.Workspace, contentRect, theme);
                break;
            case AppPageKind.Home:
                RenderHome(gpu, cache, icons, wallpaper, vm, contentRect, theme);
                break;
            case AppPageKind.Graph:
                if (recordTargets && _lastRenderedPage != AppPageKind.Graph)
                {
                    vm.RefreshDocuments();
                    _graphView.InvalidateDocuments();
                }
                RenderGraph(gpu, cache, vm, contentRect, theme);
                break;
            case AppPageKind.Settings:
                RenderSettings(gpu, cache, icons, vm, contentRect, theme);
                break;
        }
        if (!recordTargets && _clickTargets.Count > savedCount)
            _clickTargets.RemoveRange(savedCount, _clickTargets.Count - savedCount);
        if (recordTargets)
            _lastRenderedPage = _activePage;
    }

    private unsafe void RenderPageTransition(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        WallpaperCache wallpaper,
        MainViewModel vm,
        AppPageKind prev,
        AppPageKind next,
        GpuRect contentRect,
        ThemePalette theme,
        string style,
        float t)
    {
        GpuDraw.PushClip(gpu, contentRect);
        var cx = contentRect.X + contentRect.Width * 0.5f;
        var cy = contentRect.Y + contentRect.Height * 0.5f;

        static void SetTransform(GpuDevice g, System.Numerics.Matrix3x2 mat) =>
            g.Context->SetTransform((Silk.NET.Maths.Matrix3X2<float>*)&mat);

        static int PageOrder(AppPageKind p) => p switch
        {
            AppPageKind.Home => 0,
            AppPageKind.Editor => 1,
            AppPageKind.Graph => 2,
            AppPageKind.Settings => 3,
            _ => 1
        };

        void RenderPageTransformed(AppPageKind page, System.Numerics.Matrix3x2 transform, float opacity, bool recordTargets, float dimAlpha = 0f)
        {
            var layerBounds = new Silk.NET.Maths.Box2D<float>(contentRect.X, contentRect.Y, contentRect.X + contentRect.Width, contentRect.Y + contentRect.Height);
            var layerParams = new Silk.NET.Direct2D.LayerParameters
            {
                ContentBounds = layerBounds,
                GeometricMask = null,
                MaskAntialiasMode = Silk.NET.Direct2D.AntialiasMode.PerPrimitive,
                MaskTransform = new Silk.NET.Maths.Matrix3X2<float>(1f, 0f, 0f, 1f, 0f, 0f),
                Opacity = Math.Clamp(opacity, 0f, 1f),
                OpacityBrush = null,
                LayerOptions = Silk.NET.Direct2D.LayerOptions.None
            };
            gpu.Context->PushLayer(&layerParams, (Silk.NET.Direct2D.ID2D1Layer*)null);
            SetTransform(gpu, transform);
            try
            {
                RenderPage(gpu, cache, icons, wallpaper, vm, page, contentRect, theme, recordTargets);
                if (dimAlpha > 0.005f)
                    GpuDraw.FillRect(gpu, contentRect, new GpuColor(0f, 0f, 0f, Math.Clamp(dimAlpha, 0f, 0.6f)));
            }
            finally
            {
                SetTransform(gpu, System.Numerics.Matrix3x2.Identity);
                gpu.Context->PopLayer();
            }
        }

        float dir = PageOrder(next) >= PageOrder(prev) ? 1f : -1f;
        float fadeT = Math.Clamp(t, 0f, 1f);
        _pageTransitionActive = fadeT < 0.999f;

        try
        {
            if (style == "Overlay")
            {
                // Outgoing page recedes with subtle parallax & scale
                var outTransform =
                    System.Numerics.Matrix3x2.CreateScale(1f - 0.03f * fadeT, 1f - 0.03f * fadeT, new System.Numerics.Vector2(cx, cy)) *
                    System.Numerics.Matrix3x2.CreateTranslation(-dir * contentRect.Width * 0.14f * t, 0f);
                RenderPageTransformed(prev, outTransform, 1f - 0.65f * fadeT, recordTargets: false, dimAlpha: 0.22f * fadeT);

                // Soft leading-edge shadow on the incoming sheet
                var offsetX = dir * contentRect.Width * 0.42f * (1f - t);
                const float shadowW = 28f;
                float edgeX = dir > 0 ? contentRect.X + offsetX : contentRect.X + contentRect.Width + offsetX;
                var shadowRect = dir > 0
                    ? new GpuRect(edgeX - shadowW, contentRect.Y, shadowW, contentRect.Height)
                    : new GpuRect(edgeX, contentRect.Y, shadowW, contentRect.Height);
                var shadowDark = new GpuColor(0f, 0f, 0f, 0.22f * (1f - fadeT));
                var shadowClear = new GpuColor(0f, 0f, 0f, 0f);
                GpuDraw.FillHorizontalGradientRect(gpu, shadowRect, dir > 0 ? shadowClear : shadowDark, dir > 0 ? shadowDark : shadowClear);

                // Incoming page slides in smoothly
                var inTransform = System.Numerics.Matrix3x2.CreateTranslation(offsetX, 0f);
                RenderPageTransformed(next, inTransform, MathF.Min(1f, fadeT * 1.25f), recordTargets: true);
            }
            else if (style == "Cube3D")
            {
                float leftX = contentRect.X;
                float rightX = contentRect.X + contentRect.Width;
                float outAnchorX = dir > 0 ? leftX : rightX;
                float inAnchorX = dir > 0 ? rightX : leftX;

                var outScaleX = MathF.Max(0.005f, 1f - fadeT);
                var inScaleX = MathF.Max(0.005f, fadeT);

                var mOut = System.Numerics.Matrix3x2.CreateScale(outScaleX, 1f - 0.06f * fadeT, new System.Numerics.Vector2(outAnchorX, cy));
                RenderPageTransformed(prev, mOut, 1f - 0.35f * fadeT, recordTargets: false, dimAlpha: 0.28f * fadeT);

                var mIn = System.Numerics.Matrix3x2.CreateScale(inScaleX, 0.94f + 0.06f * fadeT, new System.Numerics.Vector2(inAnchorX, cy));
                RenderPageTransformed(next, mIn, 0.65f + 0.35f * fadeT, recordTargets: true, dimAlpha: 0.28f * (1f - fadeT));
            }
            else // DepthZoom
            {
                var outScale = 1f - 0.035f * fadeT;
                var mOut = System.Numerics.Matrix3x2.CreateScale(outScale, outScale, new System.Numerics.Vector2(cx, cy));
                RenderPageTransformed(prev, mOut, 1f - fadeT, recordTargets: false, dimAlpha: 0.16f * fadeT);

                var inScale = 0.965f + 0.035f * t;
                var mIn = System.Numerics.Matrix3x2.CreateScale(inScale, inScale, new System.Numerics.Vector2(cx, cy));
                RenderPageTransformed(next, mIn, fadeT, recordTargets: true);
            }
        }
        finally
        {
            SetTransform(gpu, System.Numerics.Matrix3x2.Identity);
            GpuDraw.PopClip(gpu);
        }
    }

    private static GpuRect IntersectRect(GpuRect a, GpuRect b)
    {
        float x1 = Math.Max(a.X, b.X);
        float y1 = Math.Max(a.Y, b.Y);
        float x2 = Math.Min(a.X + a.Width, b.X + b.Width);
        float y2 = Math.Min(a.Y + a.Height, b.Y + b.Height);
        return x2 > x1 && y2 > y1 ? new GpuRect(x1, y1, x2 - x1, y2 - y1) : default;
    }

    private static (float T, float LiftY) AnimateHover(string key, bool hovered, float maxLift = 6f)
    {
        var t = Program.Motion.Damp($"hover.{key}", hovered ? 1f : 0f, 14f);
        return (t, -maxLift * t);
    }

    private static unsafe System.Numerics.Matrix3x2 PushHoverScale(GpuDevice gpu, GpuRect rect, float ht, float maxScale = 1.03f)
    {
        GpuDraw.PushClip(gpu, rect);
        System.Numerics.Matrix3x2 prev = System.Numerics.Matrix3x2.Identity;
        if (ht > 0.005f)
        {
            gpu.Context->GetTransform((Silk.NET.Maths.Matrix3X2<float>*)&prev);
            var s = 1f + (maxScale - 1f) * ht;
            var m = System.Numerics.Matrix3x2.CreateScale(s, s, new System.Numerics.Vector2(rect.X + rect.Width * 0.5f, rect.Y + rect.Height * 0.5f)) * prev;
            gpu.Context->SetTransform((Silk.NET.Maths.Matrix3X2<float>*)&m);
        }
        return prev;
    }

    private static unsafe void PopHoverScale(GpuDevice gpu, float ht, System.Numerics.Matrix3x2 prev)
    {
        if (ht > 0.005f)
            gpu.Context->SetTransform((Silk.NET.Maths.Matrix3X2<float>*)&prev);
        GpuDraw.PopClip(gpu);
    }

    private void RenderCaptionBar(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, MainViewModel vm, float width, float h, ThemePalette theme)
    {
        var navBtn = new GpuRect(10, 3, 28, 28);
        var expBtn = new GpuRect(42, 3, 28, 28);
        if (navBtn.Contains(_hoverX, _hoverY)) GpuDraw.FillRoundedRect(gpu, navBtn, 5f, theme.HoverBackground);
        if (expBtn.Contains(_hoverX, _hoverY)) GpuDraw.FillRoundedRect(gpu, expBtn, 5f, theme.HoverBackground);
        icons.DrawIcon("ic_fluent_panel_left_16_regular.svg", navBtn.X + 6, navBtn.Y + 6, 16, theme.TextSecondary);
        icons.DrawIcon("ic_fluent_folder_open_16_regular.svg", expBtn.X + 6, expBtn.Y + 6, 16, theme.TextSecondary);
        _clickTargets.Add((navBtn, () => _navCollapsed = !_navCollapsed));
        _clickTargets.Add((expBtn, () =>
        {
            if (!_explorerCollapsed) CancelExplorerRename();
            _explorerCollapsed = !_explorerCollapsed;
        }));

        if (_activePage == AppPageKind.Editor && !string.IsNullOrEmpty(vm.CurrentRelativePath))
        {
            var suffix = vm.HasUnsavedChanges ? " •" : string.Empty;
            GpuDraw.DrawText(gpu, cache, vm.CurrentRelativePath + suffix,
                new GpuRect(86, 8, Math.Max(100f, width - 440f), 20), theme.TextSecondary, 12f);
            if (vm.ActiveDocument?.IsPageLocked == true)
            {
                var lockPill = new GpuRect(width - 340f, 6f, 62f, 22f);
                GpuDraw.FillRoundedRect(gpu, lockPill, 6f, theme.HoverBackground);
                GpuDraw.DrawText(gpu, cache, "🔒 Locked", new GpuRect(lockPill.X + 6f, lockPill.Y + 3f, 54f, 16f), theme.Accent, 10.5f, bold: true);
                _clickTargets.Add((lockPill, () => vm.ActiveDocument?.SetPageLocked(false)));
            }
            if (!string.IsNullOrEmpty(vm.LastSavedStatus))
            {
                GpuDraw.DrawText(gpu, cache, vm.LastSavedStatus,
                    new GpuRect(width - 270f, 9, 120f, 18), theme.TextMuted, 11f);
            }
            var dotsBtn = new GpuRect(width - 144f, 4f, 30f, 26f);
            if (dotsBtn.Contains(_hoverX, _hoverY) || _pageAppearanceOpen)
                GpuDraw.FillRoundedRect(gpu, dotsBtn, 5f, theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, "•••", new GpuRect(dotsBtn.X + 6f, dotsBtn.Y + 4f, 22f, 18f), theme.TextSecondary, 12f, bold: true);
            _clickTargets.Add((dotsBtn, () => _pageAppearanceOpen = !_pageAppearanceOpen));
        }

        var minBtn = new GpuRect(width - 108f, 3f, 32f, 28f);
        var maxBtn = new GpuRect(width - 74f, 3f, 32f, 28f);
        var clsBtn = new GpuRect(width - 40f, 3f, 32f, 28f);

        if (minBtn.Contains(_hoverX, _hoverY)) GpuDraw.FillRoundedRect(gpu, minBtn, 5f, theme.HoverBackground);
        if (maxBtn.Contains(_hoverX, _hoverY)) GpuDraw.FillRoundedRect(gpu, maxBtn, 5f, theme.HoverBackground);
        bool clsHover = clsBtn.Contains(_hoverX, _hoverY);
        if (clsHover) GpuDraw.FillRoundedRect(gpu, clsBtn, 5f, GpuColor.FromHex(0xC42B1C));

        icons.DrawIcon("ic_fluent_subtract_16_regular.svg", minBtn.X + 8f, minBtn.Y + 6f, 16f, theme.TextSecondary);
        icons.DrawIcon("ic_fluent_maximize_16_regular.svg", maxBtn.X + 8f, maxBtn.Y + 6f, 16f, theme.TextSecondary);
        icons.DrawIcon("ic_fluent_dismiss_16_regular.svg", clsBtn.X + 8f, clsBtn.Y + 6f, 16f,
            clsHover ? GpuColor.FromHex(0xFFFFFF) : theme.TextSecondary);

        _clickTargets.Add((minBtn, Program.MinimizeWindow));
        _clickTargets.Add((maxBtn, Program.ToggleMaximizeWindow));
        _clickTargets.Add((clsBtn, Program.CloseWindow));
    }

    private void RenderNavRail(GpuDevice gpu, SvgIconCache icons, GpuRect rect, ThemePalette theme)
    {
        var items = new (string Icon, AppPageKind Page)[]
        {
            ("ic_fluent_home_16_regular.svg", AppPageKind.Home),
            ("ic_fluent_document_16_regular.svg", AppPageKind.Editor),
            ("ic_fluent_flow_16_regular.svg", AppPageKind.Graph),
            ("ic_fluent_settings_16_regular.svg", AppPageKind.Settings)
        };

        float y = rect.Y + 8f;
        foreach (var (icon, page) in items)
        {
            var isBottom = page == AppPageKind.Settings;
            var btnRect = new GpuRect(rect.X + 4, isBottom ? rect.Y + rect.Height - 44f : y, 40, 36);
            var isHovered = btnRect.Contains(_hoverX, _hoverY);
            var (ht, liftY) = AnimateHover($"nav.{page}", isHovered, 3f);
            var drawRect = new GpuRect(btnRect.X, btnRect.Y + liftY, btnRect.Width, btnRect.Height);
            GpuDraw.FillInteractiveSurface(gpu, drawRect, 6f, theme, _activePage == page, ht);
            if (_activePage == page)
                GpuDraw.FillRoundedRect(gpu, new GpuRect(drawRect.X, drawRect.Y + 8f, 3f, drawRect.Height - 16f), 1.5f, theme.Accent);
            icons.DrawIcon(icon, drawRect.X + 12, drawRect.Y + 10, 16,
                _activePage == page ? theme.Accent : GpuColor.Lerp(theme.TextSecondary, theme.Accent, ht));
            var target = page;
            _clickTargets.Add((btnRect, () => _activePage = target));
            if (!isBottom) y += 40f;
        }
    }

    private void RenderExplorer(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, WallpaperCache wallpaper, MainViewModel vm, GpuRect rect, ThemePalette theme)
    {
        _explorerRenameRect = default;
        _explorerRenameRowRect = default;
        const float minTopH = 140f;
        const float minBottomH = 140f;
        float topH = rect.Height >= minTopH + minBottomH
            ? Math.Clamp(rect.Height * vm.Preferences.ExplorerSplitRatio, minTopH, rect.Height - minBottomH)
            : rect.Height * 0.5f;

        _explorerSidebarRect = rect;
        _explorerSplitDividerRect = new GpuRect(rect.X, rect.Y + topH - 4f, rect.Width, 8f);

        var topRect = new GpuRect(rect.X, rect.Y, rect.Width, topH);
        GpuDraw.PushClip(gpu, topRect);
        try
        {
            GpuDraw.DrawText(gpu, cache, "Files", new GpuRect(topRect.X + 12, topRect.Y + 8, 80, 20), theme.TextSecondary, 11f, bold: true);
            var newFolderBtn = new GpuRect(topRect.X + topRect.Width - 56, topRect.Y + 6, 22, 22);
            if (newFolderBtn.Contains(_hoverX, _hoverY)) GpuDraw.FillRoundedRect(gpu, newFolderBtn, 5f, theme.HoverBackground);
            icons.DrawIcon("ic_fluent_folder_add_16_regular.svg", newFolderBtn.X + 3, newFolderBtn.Y + 3, 16, theme.TextSecondary);
            _clickTargets.Add((newFolderBtn, () => vm.CreateFolder(targetDirectory: GetExplorerCreateDirectory(vm))));

            var newDocBtn = new GpuRect(topRect.X + topRect.Width - 30, topRect.Y + 6, 22, 22);
            if (newDocBtn.Contains(_hoverX, _hoverY)) GpuDraw.FillRoundedRect(gpu, newDocBtn, 5f, theme.HoverBackground);
            icons.DrawIcon("ic_fluent_document_add_16_regular.svg", newDocBtn.X + 3, newDocBtn.Y + 3, 16, theme.TextSecondary);
            _clickTargets.Add((newDocBtn, () => { vm.NewDocument("Untitled", targetDirectory: GetExplorerCreateDirectory(vm)); _activePage = AppPageKind.Editor; }));

            var activePath = vm.ActiveDocument?.DocumentPath;
            var listRect = new GpuRect(topRect.X, topRect.Y + 34f, topRect.Width, Math.Max(0f, topRect.Height - 34f));
            _explorerTopRect = listRect;
            _explorerScrollY = Program.Motion.Damp("exp.scrollY", _explorerScrollTarget, 18f);

            // Fallback for empty space. Registered before the rows so the reverse hit-test
            // loop (topmost target wins) lets every row and action button take priority.
            _clickTargets.Add((listRect, () =>
            {
                _explorerFocused = true;
                _splitRenderer.ActiveSurface(vm.Workspace)?.ClearFocus();
                EnsureExplorerSelection(vm);
            }));

            GpuDraw.PushClip(gpu, listRect);
            try
            {
                float startY = listRect.Y + 2f - Math.Clamp(_explorerScrollY, 0f, _explorerMaxScroll);
                float y = startY;
                foreach (var item in vm.ExplorerItems)
                {
                    var row = new GpuRect(topRect.X + 6, y, topRect.Width - 12, 24);
                    if (row.Y + row.Height >= listRect.Y && row.Y <= listRect.Y + listRect.Height)
                        RenderExplorerRow(gpu, cache, icons, wallpaper, vm, item, row, activePath, isChild: false, theme);
                    y += 26f;

                    if (item.Children.Count > 0 && item.IsExpanded)
                    {
                        // Indent guide from the parent icon down to the last child.
                        float guideX = topRect.X + 6f + (item.IsFolder ? 13f : 26f);
                        float guideBottom = y + (item.Children.Count - 1) * 26f + 12f;
                        var guideColor = new GpuColor(theme.Border.R, theme.Border.G, theme.Border.B, 0.55f);
                        GpuDraw.DrawLine(gpu, guideX, row.Y + 12f, guideX, guideBottom, guideColor, 1f);
                        foreach (var child in item.Children)
                        {
                            var childRow = new GpuRect(topRect.X + 22, y, topRect.Width - 28, 24);
                            if (childRow.Y + childRow.Height >= listRect.Y && childRow.Y <= listRect.Y + listRect.Height)
                                RenderExplorerRow(gpu, cache, icons, wallpaper, vm, child, childRow, activePath, isChild: true, theme);
                            y += 26f;
                        }
                    }
                }
                float totalContentH = y - startY;
                _explorerMaxScroll = Math.Max(0f, totalContentH - listRect.Height + 6f);
                _explorerScrollTarget = Math.Clamp(_explorerScrollTarget, 0f, _explorerMaxScroll);

                if (_explorerMaxScroll > 0f)
                {
                    float trackH = Math.Max(1f, listRect.Height - 4f);
                    float thumbH = Math.Clamp(trackH * (listRect.Height / Math.Max(1f, totalContentH)), 24f, trackH);
                    _explorerThumbHeight = thumbH;
                    float thumbY = listRect.Y + 2f +
                        (Math.Clamp(_explorerScrollY, 0f, _explorerMaxScroll) / _explorerMaxScroll) * (trackH - thumbH);
                    _explorerScrollThumbRect = new GpuRect(listRect.X + listRect.Width - 6f, thumbY, 4f, thumbH);
                    var thumbColor = _explorerScrollThumbRect.Contains(_hoverX, _hoverY) || _explorerScrollDragging
                        ? theme.Accent : theme.Border;
                    GpuDraw.FillRoundedRect(gpu, _explorerScrollThumbRect, 2f, thumbColor);
                }
            }
            finally
            {
                GpuDraw.PopClip(gpu);
            }
        }
        finally
        {
            GpuDraw.PopClip(gpu);
        }

        // Draggable horizontal divider between file explorer and AI chat sessions
        bool dividerHover = _explorerSplitDividerRect.Contains(_hoverX, _hoverY) || _draggingExplorerSplit;
        GpuDraw.FillRect(gpu, new GpuRect(rect.X, rect.Y + topH, rect.Width, 1f), dividerHover ? theme.Accent : theme.Border);
        if (dividerHover)
            GpuDraw.FillRoundedRect(gpu, new GpuRect(rect.X + rect.Width / 2f - 14f, rect.Y + topH - 1f, 28f, 3f), 1.5f, theme.Accent);
        _clickTargets.Add((_explorerSplitDividerRect, () => _draggingExplorerSplit = true));

        var bottomRect = new GpuRect(rect.X, rect.Y + topH + 1f, rect.Width, Math.Max(0f, rect.Height - topH - 1f));
        _aiSessionsRect = bottomRect;
        RenderAiSessionsSidebar(gpu, cache, icons, vm, bottomRect, theme);
    }

    private void RenderAiSessionsSidebar(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, MainViewModel vm, GpuRect rect, ThemePalette theme)
    {
        if (rect.Height < 28f) return;
        GpuDraw.PushClip(gpu, rect);
        try
        {
            GpuDraw.DrawText(gpu, cache, "Agents", new GpuRect(rect.X + 12, rect.Y + 8, 90, 20), theme.TextSecondary, 11f, bold: true);
            var newChatBtn = new GpuRect(rect.X + rect.Width - 30, rect.Y + 6, 22, 22);
            if (newChatBtn.Contains(_hoverX, _hoverY)) GpuDraw.FillRoundedRect(gpu, newChatBtn, 5f, theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, "+", new GpuRect(newChatBtn.X + 6f, newChatBtn.Y + 1f, 14f, 18f), theme.TextSecondary, 14f);
            _clickTargets.Add((newChatBtn, () =>
            {
                vm.Harness.NewChat();
                vm.Harness.OpenSidePanel();
                _aiChatScrollY = 0f;
            }));

            var sessions = vm.Harness.Sessions;
            var activeChatId = vm.Harness.ActiveChatId;
            var listRect = new GpuRect(rect.X, rect.Y + 32f, rect.Width, Math.Max(0f, rect.Height - 32f));
            GpuDraw.PushClip(gpu, listRect);
            try
            {
                float startY = listRect.Y + 2f - Math.Clamp(_aiSessionsScrollY, 0f, Math.Max(0f, _aiSessionsMaxScroll));
                float y = startY;
                foreach (var s in sessions)
                {
                    var row = new GpuRect(rect.X + 6, y, rect.Width - 12, 24);
                    if (row.Y + row.Height >= listRect.Y && row.Y <= listRect.Y + listRect.Height)
                    {
                        bool isActive = s.Id == activeChatId;
                        bool isHovered = row.Contains(_hoverX, _hoverY);
                        bool isRenaming = vm.Harness.RenamingChatId == s.Id;
                        var (ht, liftY) = AnimateHover($"aisess.{s.Id}", isHovered, 1.5f);
                        var drawRow = new GpuRect(row.X, row.Y + liftY, row.Width, row.Height);
                        GpuDraw.FillInteractiveSurface(gpu, drawRow, 5f, theme, isActive, ht);
                        if (isActive)
                            GpuDraw.FillRoundedRect(gpu, new GpuRect(drawRow.X, drawRow.Y + 4f, 3f, drawRow.Height - 8f), 1.5f, theme.Accent);

                        // Status badge: red = needs approval, yellow = running, green = done, muted = empty
                        var statusBg = !string.IsNullOrEmpty(s.PendingApprovalId)
                            ? GpuColor.FromHex(0xEF4444)
                            : (s.IsRunning
                                ? GpuColor.FromHex(0xEAB308)
                                : (s.IsDone ? GpuColor.FromHex(0x22C55E) : theme.TextMuted));
                        GpuDraw.FillRoundedRect(gpu, new GpuRect(drawRow.X + 8f, drawRow.Y + 7f, 10f, 10f), 5f, statusBg);

                        if (isRenaming)
                        {
                            DrawAiTextField(gpu, cache, vm, new GpuRect(drawRow.X + 24f, drawRow.Y + 3f, drawRow.Width - 30f, 18f),
                                "rename_chat", vm.Harness.RenameChatText, "Chat title", 11.5f, theme);
                        }
                        else
                        {
                            var capturedId = s.Id;
                            // Register the row before its hover buttons so the buttons win
                            // the reverse hit-test and are actually clickable.
                            _clickTargets.Add((row, () =>
                            {
                                if (vm.Harness.RenamingChatId is not null) vm.Harness.CancelRenameChat();
                                vm.Harness.SwitchChat(capturedId);
                                vm.Harness.OpenSidePanel();
                                _aiChatScrollY = 0f;
                            }));
                            if (isHovered)
                            {
                                var penRect = new GpuRect(drawRow.X + drawRow.Width - 62f, drawRow.Y + 2f, 20f, 20f);
                                var pinRect = new GpuRect(drawRow.X + drawRow.Width - 42f, drawRow.Y + 2f, 20f, 20f);
                                var delRect = new GpuRect(drawRow.X + drawRow.Width - 22f, drawRow.Y + 2f, 20f, 20f);

                                DrawPenIcon(gpu, penRect.X + 4f, penRect.Y + 4f, theme.TextSecondary);
                                DrawPinIcon(gpu, pinRect.X + 4f, pinRect.Y + 4f, s.IsPinned ? theme.Accent : theme.TextSecondary);
                                icons.DrawIcon("ic_fluent_delete_16_regular.svg", delRect.X + 3f, delRect.Y + 3f, 13f, theme.TextSecondary);

                                _clickTargets.Add((penRect, () => vm.Harness.BeginRenameChat(capturedId)));
                                _clickTargets.Add((pinRect, () => vm.Harness.TogglePinChat(capturedId)));
                                _clickTargets.Add((delRect, () => vm.Harness.CloseChat(capturedId)));
                            }
                            else if (s.IsPinned)
                            {
                                DrawPinIcon(gpu, drawRow.X + drawRow.Width - 18f, drawRow.Y + 6f, theme.Accent);
                            }

                            var textW = isHovered ? drawRow.Width - 88f : (s.IsPinned ? drawRow.Width - 46f : drawRow.Width - 30f);
                            GpuDraw.DrawTextFadeRight(gpu, cache, s.Title, new GpuRect(drawRow.X + 24f, drawRow.Y + 3f, Math.Max(20f, textW), 18f),
                                isActive ? theme.TextPrimary : theme.TextSecondary, 12f);
                        }
                    }
                    y += 26f;
                }
                float totalH = y - startY;
                _aiSessionsMaxScroll = Math.Max(0f, totalH - listRect.Height + 6f);
            }
            finally
            {
                GpuDraw.PopClip(gpu);
            }
        }
        finally
        {
            GpuDraw.PopClip(gpu);
        }
    }

    private static void DrawPenIcon(GpuDevice gpu, float x, float y, GpuColor color)
    {
        GpuDraw.DrawLine(gpu, x + 2f, y + 10f, x + 9f, y + 3f, color, 1.4f);
        GpuDraw.DrawLine(gpu, x + 8f, y + 2f, x + 10f, y + 4f, color, 1.4f);
        GpuDraw.DrawLine(gpu, x + 1.5f, y + 10.5f, x + 3.5f, y + 10.5f, color, 1.2f);
    }

    private static void DrawPinIcon(GpuDevice gpu, float x, float y, GpuColor color)
    {
        GpuDraw.DrawLine(gpu, x + 4f, y + 2f, x + 8f, y + 2f, color, 1.4f);
        GpuDraw.DrawLine(gpu, x + 6f, y + 2f, x + 6f, y + 6f, color, 1.4f);
        GpuDraw.DrawLine(gpu, x + 3f, y + 6f, x + 9f, y + 6f, color, 1.5f);
        GpuDraw.DrawLine(gpu, x + 6f, y + 6f, x + 6f, y + 10.5f, color, 1.3f);
    }

    private void RenderExplorerRow(
        GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, WallpaperCache wallpaper, MainViewModel vm,
        ExplorerItem item, GpuRect row, string? activePath, bool isChild, ThemePalette theme)
    {
        var isSelected = !item.IsFolder && !string.IsNullOrEmpty(activePath) &&
                         string.Equals(item.Path, activePath, StringComparison.OrdinalIgnoreCase);
        var isKeyboardSelected = _explorerFocused && !string.IsNullOrEmpty(_explorerSelectedPath) &&
                                 string.Equals(item.Path, _explorerSelectedPath, StringComparison.OrdinalIgnoreCase);
        var isFolderSelected = item.IsFolder && !string.IsNullOrEmpty(_explorerSelectedPath) &&
                               string.Equals(item.Path, _explorerSelectedPath, StringComparison.OrdinalIgnoreCase);
        // Clamp the visual row and its interaction rects to the visible explorer viewport.
        // The hover rect includes the row's maximum lift so the top 2px never becomes a
        // dead strip when the row animates upward.
        float maxLift = 2f;
        float visibleTop = Math.Max(row.Y, _explorerTopRect.Y);
        float visibleBottom = Math.Min(row.Y + row.Height, _explorerSplitDividerRect.Y);
        float hoverTop = Math.Max(visibleTop - maxLift, _explorerTopRect.Y);
        var hoverRect = new GpuRect(row.X, hoverTop, row.Width, Math.Max(0f, visibleBottom - hoverTop));
        var isHovered = hoverRect.Height > 0f && hoverRect.Contains(_hoverX, _hoverY);
        var (ht, liftY) = AnimateHover($"exp.{item.Path}", isHovered, maxLift);
        var drawRow = new GpuRect(row.X, row.Y + liftY, row.Width, row.Height);
        float clickTop = Math.Max(drawRow.Y, _explorerTopRect.Y);
        float clickBottom = Math.Min(drawRow.Y + drawRow.Height, _explorerSplitDividerRect.Y);
        var hitRow = new GpuRect(row.X, clickTop, row.Width, Math.Max(0f, clickBottom - clickTop));
        GpuDraw.FillInteractiveSurface(gpu, drawRow, 5f, theme, isSelected || isKeyboardSelected || isFolderSelected, ht);
        if (isSelected || isFolderSelected)
            GpuDraw.FillRoundedRect(gpu, new GpuRect(drawRow.X, drawRow.Y + 4f, 3f, drawRow.Height - 8f), 1.5f, theme.Accent);
        else if (isKeyboardSelected)
            GpuDraw.DrawRoundedRect(gpu, drawRow, 5f, theme.Accent, 1f);

        bool hasChildren = item.Children.Count > 0;
        if (item.IsFolder)
        {
            var iconName = item.IsExpanded ? "ic_fluent_folder_open_16_regular.svg" : "ic_fluent_folder_16_regular.svg";
            icons.DrawIcon(iconName, drawRow.X + 6, drawRow.Y + 4, 14, theme.TextSecondary);
        }
        else
        {
            float itemIconX = drawRow.X + (hasChildren ? 19f : 6f);
            var pageIcon = _homePreviews.GetPreview(item.Path).PageIcon;
            if (!string.IsNullOrEmpty(pageIcon))
            {
                var emojiRect = new GpuRect(itemIconX - 1f, drawRow.Y + 4f, 16f, 16f);
                if (!wallpaper.Emojis.DrawEmoji(pageIcon, emojiRect))
                    GpuDraw.DrawText(gpu, cache, pageIcon, emojiRect, theme.TextPrimary, 12f);
            }
            else
            {
                var docIcon = item.IsGrid ? "ic_fluent_grid_16_regular.svg" : "ic_fluent_document_16_regular.svg";
                icons.DrawIcon(docIcon, itemIconX, drawRow.Y + 4, 14, theme.TextSecondary);
            }
        }
        // Folders have no chevron, so their text anchors right after the icon
        // (+26) like plain docs; only docs with children reserve chevron space.
        var textX = drawRow.X + (isChild ? 24 : (!item.IsFolder && hasChildren ? 38 : 26));
        var textW = (!item.IsFolder && isHovered) ? drawRow.Width - 70 : drawRow.Width - (isChild ? 28 : 30);
        if (item.IsRenaming)
        {
            var fieldRect = new GpuRect(textX, drawRow.Y + 2f,
                Math.Max(40f, drawRow.X + drawRow.Width - textX - 8f), 20f);
            GpuDraw.FillRoundedRect(gpu, fieldRect, 4f, theme.TabActiveBackground);
            GpuDraw.DrawRoundedRect(gpu, fieldRect, 4f, theme.Accent, 1f);
            DrawExplorerInlineTextField(gpu, cache,
                new GpuRect(fieldRect.X + 4f, fieldRect.Y + 2f, fieldRect.Width - 8f, fieldRect.Height - 4f),
                item.EditName, _explorerRenameCaret, _explorerRenameSelectAll, theme);
            _explorerRenameRect = fieldRect;
            _explorerRenameRowRect = hitRow;
        }
        else
        {
            GpuDraw.DrawTextFadeRight(gpu, cache, item.Name, new GpuRect(textX, drawRow.Y + 3, Math.Max(20f, textW), 20),
                theme.TextPrimary, 12f);
        }
        if (hitRow.Height > 0f)
        {
            _clickTargets.Add((hitRow, () =>
            {
                _explorerSelectedPath = item.Path;
                if (item.IsFolder)
                {
                    item.IsExpanded = !item.IsExpanded;
                    _explorerFocused = true;
                    _splitRenderer.ActiveSurface(vm.Workspace)?.ClearFocus();
                }
                else
                {
                    vm.LoadDocument(item.Path);
                    _activePage = AppPageKind.Editor;
                    _explorerFocused = false;
                }
            }));
            // Only attach hover actions to fully visible rows. Clamping a partially
            // scrolled row would otherwise detach its icons from the row itself.
            bool rowFullyVisible = row.Y >= _explorerTopRect.Y - 0.5f &&
                                   row.Y + row.Height <= _explorerSplitDividerRect.Y + 0.5f;
            // Register the action buttons after the row so their targets win the
            // reverse hit-test; otherwise the row would swallow copy/delete/rename clicks.
            if (!item.IsRenaming && isHovered && rowFullyVisible)
                AddExplorerActionButtons(icons, vm, item, hitRow, theme);
            if (!item.IsRenaming && hasChildren && !item.IsFolder)
            {
                var expandRect = new GpuRect(hitRow.X + 3f, hitRow.Y + 2f, 18f, 20f);
                icons.DrawIcon(item.IsExpanded
                        ? "ic_fluent_chevron_down_16_regular.svg"
                        : "ic_fluent_chevron_right_16_regular.svg",
                    expandRect.X + 2f, expandRect.Y + 3f, 12f, theme.TextMuted);
                _clickTargets.Add((expandRect, () => item.IsExpanded = !item.IsExpanded));
            }
        }
    }

    private void AddExplorerActionButtons(SvgIconCache icons, MainViewModel vm, ExplorerItem item, GpuRect row, ThemePalette theme)
    {
        var right = row.X + row.Width;
        // Folders only have rename. Grids have rename + delete; their copy action is
        // hidden because a page-only file copy does not duplicate the grid itself.
        var penRect = item.IsFolder
            ? new GpuRect(right - 22f, row.Y + 2f, 20f, 20f)
            : item.IsGrid
                ? new GpuRect(right - 42f, row.Y + 2f, 20f, 20f)
                : new GpuRect(right - 62f, row.Y + 2f, 20f, 20f);
        icons.DrawIcon("ic_fluent_pen_16_regular.svg", penRect.X + 2f, penRect.Y + 2f, 14f, theme.TextSecondary);
        _clickTargets.Add((penRect, () => BeginExplorerRename(vm, item)));

        if (item.IsFolder) return;

        if (!item.IsGrid)
        {
            var copyRect = new GpuRect(right - 42f, row.Y + 2f, 20f, 20f);
            icons.DrawIcon("ic_fluent_copy_16_regular.svg", copyRect.X + 3f, copyRect.Y + 3f, 13f, theme.TextSecondary);
            _clickTargets.Add((copyRect, () => vm.DuplicateExplorerFile(item)));
        }

        var delRect = new GpuRect(right - 22f, row.Y + 2f, 20f, 20f);
        icons.DrawIcon("ic_fluent_delete_16_regular.svg", delRect.X + 3f, delRect.Y + 3f, 13f, theme.TextSecondary);
        _clickTargets.Add((delRect, () =>
        {
            var rowsBefore = BuildVisibleExplorerRows(vm);
            var index = rowsBefore.FindIndex(r => string.Equals(r.Item.Path, item.Path, StringComparison.OrdinalIgnoreCase));
            if (vm.DeleteExplorerItem(item))
                SyncExplorerSelectionAfterDelete(vm, index);
        }));
    }

    private void SyncExplorerSelectionAfterDelete(MainViewModel vm, int deletedIndex)
    {
        var rows = BuildVisibleExplorerRows(vm);
        if (rows.Count == 0)
        {
            _explorerSelectedPath = null;
            return;
        }
        if (!string.IsNullOrEmpty(_explorerSelectedPath) &&
            rows.Any(r => string.Equals(r.Item.Path, _explorerSelectedPath, StringComparison.OrdinalIgnoreCase)))
            return;
        var next = Math.Clamp(deletedIndex, 0, rows.Count - 1);
        _explorerSelectedPath = rows[next].Item.Path;
        ScrollExplorerToRow(rows[next].Y, rows[next].Height);
    }

    private static ExplorerItem? FindExplorerItem(MainViewModel vm, string? path)
    {
        if (string.IsNullOrEmpty(path)) return null;
        foreach (var item in vm.ExplorerItems)
        {
            var found = FindExplorerItem(item, path);
            if (found is not null) return found;
        }
        return null;
    }

    private static ExplorerItem? FindExplorerItem(ExplorerItem item, string path)
    {
        if (string.Equals(item.Path, path, StringComparison.OrdinalIgnoreCase)) return item;
        foreach (var child in item.Children)
        {
            var found = FindExplorerItem(child, path);
            if (found is not null) return found;
        }
        return null;
    }

    private string? GetExplorerCreateDirectory(MainViewModel vm)
    {
        var selected = FindExplorerItem(vm, _explorerSelectedPath);
        if (selected is null)
        {
            var activePath = vm.ActiveDocument?.DocumentPath;
            selected = FindExplorerItem(vm, activePath);
            if (selected is null && !string.IsNullOrEmpty(activePath))
                return Path.GetDirectoryName(activePath);
        }
        if (selected is null) return null;
        if (selected.IsFolder) return selected.Path;
        if (!string.IsNullOrEmpty(selected.ParentFolderPath)) return selected.ParentFolderPath;
        return Path.GetDirectoryName(selected.Path);
    }

    private void BeginExplorerRename(MainViewModel vm, ExplorerItem item)
    {
        var targetPath = item.Path;
        if (_explorerRenamingItem is not null && !ReferenceEquals(_explorerRenamingItem, item) &&
            CommitExplorerRename(vm))
        {
            // Committing the previous rename rebuilt the explorer collection.
            var refreshed = FindExplorerItem(vm, targetPath);
            if (refreshed is null) return;
            item = refreshed;
        }
        _explorerRenamingItem = item;
        item.IsRenaming = true;
        item.EditName = item.Name;
        _explorerRenameCaret = item.EditName.Length;
        _explorerRenameSelectAll = true;
        _explorerSelectedPath = item.Path;
        _explorerFocused = true;
        _splitRenderer.ActiveSurface(vm.Workspace)?.ClearFocus();
    }

    private bool CommitExplorerRename(MainViewModel vm)
    {
        var item = _explorerRenamingItem;
        if (item is null) return false;
        var oldPath = item.Path;
        var wasExpanded = item.IsExpanded;
        var newName = (item.EditName ?? string.Empty).Trim();
        item.IsRenaming = false;
        item.EditName = string.Empty;
        _explorerRenamingItem = null;
        _explorerRenameSelectAll = false;
        _explorerRenameCaret = 0;
        if (string.IsNullOrWhiteSpace(newName) || string.Equals(newName, item.Name, StringComparison.Ordinal))
            return false;

        var result = vm.RenameExplorerItem(item, newName);
        if (result is null) return false;
        _explorerSelectedPath = result;
        _explorerFocused = true;
        if (wasExpanded && FindExplorerItem(vm, result) is { } renamed)
            renamed.IsExpanded = true;
        return !string.Equals(result, oldPath, StringComparison.OrdinalIgnoreCase);
    }

    private void CancelExplorerRename()
    {
        if (_explorerRenamingItem is null) return;
        _explorerRenamingItem.IsRenaming = false;
        _explorerRenamingItem.EditName = string.Empty;
        _explorerRenamingItem = null;
        _explorerRenameSelectAll = false;
        _explorerRenameCaret = 0;
    }

    private void InsertExplorerRenameText(string text)
    {
        var item = _explorerRenamingItem;
        if (item is null || string.IsNullOrEmpty(text)) return;
        if (_explorerRenameSelectAll)
        {
            item.EditName = text;
            _explorerRenameCaret = text.Length;
            _explorerRenameSelectAll = false;
            return;
        }
        var current = item.EditName;
        var pos = Math.Clamp(_explorerRenameCaret, 0, current.Length);
        item.EditName = current[..pos] + text + current[pos..];
        _explorerRenameCaret = pos + text.Length;
    }

    private bool HandleExplorerRenameKeyDown(MainViewModel vm, int vk, bool ctrl, bool shift)
    {
        var item = _explorerRenamingItem;
        if (item is null) return false;
        if (vk == Win32.VK_ESCAPE) { CancelExplorerRename(); return true; }
        if (vk == Win32.VK_RETURN) { CommitExplorerRename(vm); return true; }
        if (ctrl && vk == 'A')
        {
            _explorerRenameSelectAll = true;
            _explorerRenameCaret = item.EditName.Length;
            return true;
        }
        if (ctrl && vk == 'C')
        {
            if (!string.IsNullOrEmpty(item.EditName))
                Win32.SetClipboardText(Program.WindowHandle, item.EditName);
            return true;
        }
        if (ctrl && vk == 'X')
        {
            if (!string.IsNullOrEmpty(item.EditName))
            {
                Win32.SetClipboardText(Program.WindowHandle, item.EditName);
                item.EditName = string.Empty;
                _explorerRenameCaret = 0;
                _explorerRenameSelectAll = false;
            }
            return true;
        }
        if (ctrl && vk == 'V')
        {
            var clip = Win32.GetClipboardText(Program.WindowHandle);
            if (!string.IsNullOrEmpty(clip))
                InsertExplorerRenameText(clip.Replace("\r\n", " ").Replace("\n", " ").Replace("\r", " ").Trim());
            return true;
        }
        switch (vk)
        {
            case Win32.VK_LEFT:
                _explorerRenameCaret = _explorerRenameSelectAll
                    ? 0
                    : Templnote.Engine.TextUtil.PreviousBoundary(item.EditName, _explorerRenameCaret);
                _explorerRenameSelectAll = false;
                return true;
            case Win32.VK_RIGHT:
                _explorerRenameCaret = _explorerRenameSelectAll
                    ? item.EditName.Length
                    : Templnote.Engine.TextUtil.NextBoundary(item.EditName, _explorerRenameCaret);
                _explorerRenameSelectAll = false;
                return true;
            case Win32.VK_HOME:
                _explorerRenameCaret = 0;
                _explorerRenameSelectAll = false;
                return true;
            case Win32.VK_END:
                _explorerRenameCaret = item.EditName.Length;
                _explorerRenameSelectAll = false;
                return true;
            case Win32.VK_BACK:
                if (_explorerRenameSelectAll)
                {
                    item.EditName = string.Empty;
                    _explorerRenameCaret = 0;
                    _explorerRenameSelectAll = false;
                }
                else if (_explorerRenameCaret > 0)
                {
                    var start = Templnote.Engine.TextUtil.PreviousBoundary(item.EditName, _explorerRenameCaret);
                    item.EditName = item.EditName[..start] + item.EditName[_explorerRenameCaret..];
                    _explorerRenameCaret = start;
                }
                return true;
            case Win32.VK_DELETE:
                if (_explorerRenameSelectAll)
                {
                    item.EditName = string.Empty;
                    _explorerRenameCaret = 0;
                    _explorerRenameSelectAll = false;
                }
                else if (_explorerRenameCaret < item.EditName.Length)
                {
                    var end = Templnote.Engine.TextUtil.NextBoundary(item.EditName, _explorerRenameCaret);
                    item.EditName = item.EditName[.._explorerRenameCaret] + item.EditName[end..];
                }
                return true;
        }
        // Swallow all other keys while the rename field owns input.
        return true;
    }

    private void RenderHome(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, WallpaperCache wallpaper, MainViewModel vm, GpuRect rect, ThemePalette theme)
    {
        GpuDraw.FillRoundedRect(gpu, rect, 6f, theme.GetPageSurfaceBackground(vm.Preferences.PageSurfaceOpacity));

        const float padX = 36f;
        const float headerH = 56f;
        var headerRect = new GpuRect(rect.X + padX, rect.Y + 16f, rect.Width - padX * 2f, headerH);

        // Breadcrumb / Back navigation on the left
        var activeFolder = _homeFolderPath is null
            ? null
            : vm.ExplorerItems.FirstOrDefault(i => i.IsFolder && string.Equals(i.Path, _homeFolderPath, StringComparison.OrdinalIgnoreCase));
        if (_homeFolderPath is not null && activeFolder is null)
            _homeFolderPath = null;

        float bx = headerRect.X;
        if (activeFolder is not null)
        {
            var backBtn = new GpuRect(bx, headerRect.Y + 8f, 64f, 28f);
            if (backBtn.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, backBtn, 6f, theme.HoverBackground);
            icons.DrawIcon("ic_fluent_arrow_left_16_regular.svg", backBtn.X + 8f, backBtn.Y + 7f, 14f, theme.TextSecondary);
            GpuDraw.DrawText(gpu, cache, "Back", new GpuRect(backBtn.X + 25f, backBtn.Y + 5f, backBtn.Width - 28f, 20f), theme.TextSecondary, 13f);
            _clickTargets.Add((backBtn, () => { _homeFolderPath = null; _homeScrollY = 0f; _homeDocsScrollX = 0f; }));
            bx += 72f;

            var docsCrumb = new GpuRect(bx, headerRect.Y + 6f, 96f, 32f);
            if (docsCrumb.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, docsCrumb, 6f, theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, "Documents", new GpuRect(docsCrumb.X + 6f, docsCrumb.Y + 5f, 90f, 24f), theme.TextSecondary, 16f);
            _clickTargets.Add((docsCrumb, () => { _homeFolderPath = null; _homeScrollY = 0f; _homeDocsScrollX = 0f; }));
            bx += 100f;

            GpuDraw.DrawText(gpu, cache, "/", new GpuRect(bx, headerRect.Y + 11f, 14f, 24f), theme.TextMuted, 16f);
            bx += 16f;
            GpuDraw.DrawText(gpu, cache, activeFolder.Name, new GpuRect(bx, headerRect.Y + 11f, Math.Max(120f, headerRect.Width - (bx - headerRect.X) - 290f), 26f), theme.TextPrimary, 17f, bold: true);
        }
        else
        {
            GpuDraw.DrawText(gpu, cache, "Documents", new GpuRect(bx, headerRect.Y + 9f, 220f, 28f), theme.TextPrimary, 20f, bold: true);
        }

        // Right-aligned minimal controls: Sort mode, Asc/Desc, + Folder, + Note
        float rx = headerRect.X + headerRect.Width;

        var newNoteBtn = new GpuRect(rx - 92f, headerRect.Y + 8f, 92f, 28f);
        GpuDraw.FillRoundedRect(gpu, newNoteBtn, 6f, newNoteBtn.Contains(_hoverX, _hoverY) ? theme.HoverBackground : theme.TabActiveBackground);
        GpuDraw.DrawRoundedRect(gpu, newNoteBtn, 6f, theme.Border);
        GpuDraw.DrawText(gpu, cache, "+ New note", new GpuRect(newNoteBtn.X + 10f, newNoteBtn.Y + 5f, 76f, 18f), theme.TextPrimary, 12.5f);
        _clickTargets.Add((newNoteBtn, () =>
        {
            var created = vm.CreateDocumentInExplorer(_homeFolderPath);
            if (created is not null)
            {
                vm.LoadDocument(created);
                _activePage = AppPageKind.Editor;
            }
        }));
        rx -= 100f;

        if (activeFolder is null)
        {
            var newFolderBtn = new GpuRect(rx - 98f, headerRect.Y + 8f, 98f, 28f);
            if (newFolderBtn.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, newFolderBtn, 6f, theme.HoverBackground);
            GpuDraw.DrawRoundedRect(gpu, newFolderBtn, 6f, theme.Border);
            GpuDraw.DrawText(gpu, cache, "+ New folder", new GpuRect(newFolderBtn.X + 10f, newFolderBtn.Y + 5f, 82f, 18f), theme.TextSecondary, 12.5f);
            _clickTargets.Add((newFolderBtn, () => vm.CreateFolder()));
            rx -= 106f;
        }

        var orderBtn = new GpuRect(rx - 28f, headerRect.Y + 8f, 28f, 28f);
        if (orderBtn.Contains(_hoverX, _hoverY))
            GpuDraw.FillRoundedRect(gpu, orderBtn, 6f, theme.HoverBackground);
        GpuDraw.DrawRoundedRect(gpu, orderBtn, 6f, theme.Border);
        icons.DrawIcon(_homeSortAscending ? "ic_fluent_arrow_up_16_regular.svg" : "ic_fluent_arrow_down_16_regular.svg",
            orderBtn.X + 7f, orderBtn.Y + 7f, 14f, theme.TextSecondary);
        _clickTargets.Add((orderBtn, () => _homeSortAscending = !_homeSortAscending));
        rx -= 34f;

        var sortLabel = _homeSortByModified ? "Sort: Modified" : "Sort: Name";
        var sortBtn = new GpuRect(rx - 104f, headerRect.Y + 8f, 104f, 28f);
        if (sortBtn.Contains(_hoverX, _hoverY))
            GpuDraw.FillRoundedRect(gpu, sortBtn, 6f, theme.HoverBackground);
        GpuDraw.DrawRoundedRect(gpu, sortBtn, 6f, theme.Border);
        GpuDraw.DrawText(gpu, cache, sortLabel, new GpuRect(sortBtn.X + 10f, sortBtn.Y + 5f, 88f, 18f), theme.TextSecondary, 12.5f);
        _clickTargets.Add((sortBtn, () =>
        {
            _homeSortByModified = !_homeSortByModified;
            _homeSortAscending = !_homeSortByModified;
        }));

        // Scrollable viewport
        var viewRect = new GpuRect(rect.X, rect.Y + headerH + 16f, rect.Width, Math.Max(40f, rect.Height - headerH - 16f));
        GpuDraw.PushClip(gpu, viewRect);

        float contentW = Math.Max(200f, viewRect.Width - padX * 2f);
        _homeScrollY = Program.Motion.Scroll("home.scrollY", 0f, _homeMaxScrollY);
        _homeFoldersScrollX = Program.Motion.Scroll("home.foldersX", 0f, _homeFoldersMaxScrollX);
        _homeDocsScrollX = Program.Motion.Scroll("home.docsX", 0f, _homeDocsMaxScrollX);
        float y = viewRect.Y + 8f - _homeScrollY;
        float startY = y;

        float vTopFadeH = Math.Clamp(_homeScrollY / 24f, 0f, 1f) * 34f;
        float vBotFadeH = Math.Clamp((_homeMaxScrollY - _homeScrollY) / 24f, 0f, 1f) * 34f;
        bool vFadePushed = GpuDraw.PushVerticalEdgeFadeLayer(gpu, viewRect, vTopFadeH, vBotFadeH);
        try
        {

        // 1. Recent strip (only at root)
        const float docCardW = 180f;
        const float docCardH = 254f; // ~A4 portrait ratio (1 : 1.414)
        const float cardGap = 18f;

        if (activeFolder is null && vm.Documents.Count > 0)
        {
            GpuDraw.DrawText(gpu, cache, "Recent", new GpuRect(viewRect.X + padX, y, 200f, 20f), theme.TextSecondary, 12.5f, bold: true);
            y += 28f;

            int maxRecentCols = Math.Max(1, (int)((contentW + cardGap) / (docCardW + cardGap)));
            var recentDocs = vm.Documents
                .Select(d => (Doc: d, Modified: _homePreviews.GetLastWriteUtc(d.Path)))
                .Where(x => x.Modified > DateTime.MinValue)
                .OrderByDescending(x => x.Modified)
                .Take(maxRecentCols)
                .ToList();

            var recentRowClip = new GpuRect(viewRect.X + padX - 8f, y - 8f, contentW + 16f, docCardH + 16f);
            GpuDraw.PushClip(gpu, recentRowClip);
            float rxCard = viewRect.X + padX;
            foreach (var (doc, _) in recentDocs)
            {
                var cardRect = new GpuRect(rxCard, y, docCardW, docCardH);
                RenderDocumentCard(gpu, cache, icons, wallpaper, vm, doc.Path, doc.Title, cardRect, recentRowClip, theme);
                rxCard += docCardW + cardGap;
            }
            GpuDraw.PopClip(gpu);

            y += docCardH + 28f;
        }

        // 2. Horizontal Scrolling Rows for Folders & Documents
        const float folderCardW = 224f;
        const float folderCardH = 196f;
        float rowX = viewRect.X + padX;
        _homeFoldersRowRect = default;
        _homeDocsRowRect = default;
        _homeFoldersMaxScrollX = 0f;
        _homeDocsMaxScrollX = 0f;

        if (activeFolder is null)
        {
            var folders = SortExplorerItems(vm.ExplorerItems.Where(i => i.IsFolder).ToList());
            var rootDocs = SortExplorerItems(vm.ExplorerItems.Where(i => !i.IsFolder).ToList());

            if (folders.Count == 0 && rootDocs.Count == 0)
            {
                GpuDraw.DrawText(gpu, cache, "No folders or notes yet. Click \"+ New note\" to start writing.",
                    new GpuRect(rowX, y + 20f, contentW, 24f), theme.TextMuted, 13.5f);
                y += 60f;
            }
            else
            {
                if (folders.Count > 0)
                {
                    float totalRowW = folders.Count * folderCardW + (folders.Count - 1) * cardGap;
                    _homeFoldersMaxScrollX = Math.Max(0f, totalRowW - contentW);
                    if (_homeFoldersScrollX > _homeFoldersMaxScrollX) _homeFoldersScrollX = _homeFoldersMaxScrollX;

                    RenderHorizontalSectionHeader(gpu, cache, "Folders", rowX, y, theme);
                    y += 28f;

                    var rowClip = new GpuRect(rowX - 8f, y - 8f, contentW + 16f, folderCardH + 16f);
                    _homeFoldersRowRect = rowClip;
                    GpuDraw.PushClip(gpu, rowClip);
                    float leftFadeW = Math.Clamp(_homeFoldersScrollX / 24f, 0f, 1f) * 56f;
                    float rightFadeW = Math.Clamp((_homeFoldersMaxScrollX - _homeFoldersScrollX) / 24f, 0f, 1f) * 56f;
                    bool hFadePushed = GpuDraw.PushHorizontalEdgeFadeLayer(gpu, rowClip, leftFadeW, rightFadeW);
                    try
                    {
                        for (int i = 0; i < folders.Count; i++)
                        {
                            float cx = rowX + i * (folderCardW + cardGap) - _homeFoldersScrollX;
                            if (cx + folderCardW < rowClip.X || cx > rowClip.X + rowClip.Width) continue;
                            var cardRect = new GpuRect(cx, y, folderCardW, folderCardH);
                            RenderFolderCard(gpu, cache, folders[i], cardRect, rowClip, theme);
                        }
                    }
                    finally
                    {
                        if (hFadePushed) GpuDraw.PopLayer(gpu);
                    }
                    RenderHorizontalScrollButtons(gpu, icons, rowClip, _homeFoldersScrollX, _homeFoldersMaxScrollX,
                        step => Program.Motion.AddScrollImpulse("home.foldersX", step, 0f, _homeFoldersMaxScrollX), theme);
                    GpuDraw.PopClip(gpu);
                    y += folderCardH + 28f;
                }

                if (rootDocs.Count > 0)
                    RenderHomeDocsCarousel(gpu, cache, icons, wallpaper, vm, rootDocs, rowX, ref y, contentW, docCardW, docCardH, cardGap, theme);
            }
        }
        else
        {
            var folderDocs = SortExplorerItems(activeFolder.Children.ToList());
            if (folderDocs.Count == 0)
            {
                GpuDraw.DrawText(gpu, cache, "No notes in this folder yet.",
                    new GpuRect(rowX, y + 20f, contentW, 24f), theme.TextMuted, 13.5f);
                y += 60f;
            }
            else
            {
                RenderHomeDocsCarousel(gpu, cache, icons, wallpaper, vm, folderDocs, rowX, ref y, contentW, docCardW, docCardH, cardGap, theme);
            }
        }

        float totalContentH = (y - startY) + 24f;
        _homeMaxScrollY = Math.Max(0f, totalContentH - viewRect.Height);
        if (_homeScrollY > _homeMaxScrollY) _homeScrollY = _homeMaxScrollY;
        }
        finally
        {
            if (vFadePushed) GpuDraw.PopLayer(gpu);
        }

        GpuDraw.PopClip(gpu);
    }

    private void RenderHomeDocsCarousel(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        WallpaperCache wallpaper,
        MainViewModel vm,
        List<ExplorerItem> docs,
        float rowX,
        ref float y,
        float contentW,
        float docCardW,
        float docCardH,
        float cardGap,
        ThemePalette theme)
    {
        float totalRowW = docs.Count * docCardW + (docs.Count - 1) * cardGap;
        _homeDocsMaxScrollX = Math.Max(0f, totalRowW - contentW);
        if (_homeDocsScrollX > _homeDocsMaxScrollX) _homeDocsScrollX = _homeDocsMaxScrollX;

        RenderHorizontalSectionHeader(gpu, cache, "Documents", rowX, y, theme);
        y += 28f;

        var rowClip = new GpuRect(rowX - 8f, y - 8f, contentW + 16f, docCardH + 16f);
        _homeDocsRowRect = rowClip;
        GpuDraw.PushClip(gpu, rowClip);
        float leftFadeW = Math.Clamp(_homeDocsScrollX / 24f, 0f, 1f) * 56f;
        float rightFadeW = Math.Clamp((_homeDocsMaxScrollX - _homeDocsScrollX) / 24f, 0f, 1f) * 56f;
        bool hFadePushed = GpuDraw.PushHorizontalEdgeFadeLayer(gpu, rowClip, leftFadeW, rightFadeW);
        try
        {
            for (int i = 0; i < docs.Count; i++)
            {
                float cx = rowX + i * (docCardW + cardGap) - _homeDocsScrollX;
                if (cx + docCardW < rowClip.X || cx > rowClip.X + rowClip.Width) continue;
                var cardRect = new GpuRect(cx, y, docCardW, docCardH);
                RenderDocumentCard(gpu, cache, icons, wallpaper, vm, docs[i].Path, docs[i].Name, cardRect, rowClip, theme);
            }
        }
        finally
        {
            if (hFadePushed) GpuDraw.PopLayer(gpu);
        }
        RenderHorizontalScrollButtons(gpu, icons, rowClip, _homeDocsScrollX, _homeDocsMaxScrollX,
            step => Program.Motion.AddScrollImpulse("home.docsX", step, 0f, _homeDocsMaxScrollX), theme);
        GpuDraw.PopClip(gpu);
        y += docCardH + 24f;
    }

    private List<ExplorerItem> SortExplorerItems(List<ExplorerItem> items)
    {
        IEnumerable<ExplorerItem> ordered = _homeSortByModified
            ? (_homeSortAscending
                ? items.OrderBy(GetItemModifiedUtc)
                : items.OrderByDescending(GetItemModifiedUtc))
            : (_homeSortAscending
                ? items.OrderBy(i => i.Name, StringComparer.OrdinalIgnoreCase)
                : items.OrderByDescending(i => i.Name, StringComparer.OrdinalIgnoreCase));
        return ordered.ToList();
    }

    private DateTime GetItemModifiedUtc(ExplorerItem item)
    {
        if (!item.IsFolder)
            return _homePreviews.GetLastWriteUtc(item.Path);

        var latest = DateTime.MinValue;
        foreach (var child in item.Children)
        {
            var t = _homePreviews.GetLastWriteUtc(child.Path);
            if (t > latest) latest = t;
        }
        return latest;
    }

    private void RenderFolderCard(GpuDevice gpu, TextLayoutCache cache, ExplorerItem folder, GpuRect rect, GpuRect viewport, ThemePalette theme)
    {
        var hovered = rect.Contains(_hoverX, _hoverY) && viewport.Contains(_hoverX, _hoverY);
        var (ht, liftY) = AnimateHover($"folder.{folder.Path}", hovered);
        rect = new GpuRect(rect.X, rect.Y + liftY, rect.Width, rect.Height);

        // Folder back-plate + top-left tab (neumorphic raised)
        var tabRect = new GpuRect(rect.X, rect.Y, rect.Width * 0.36f, 22f);
        var backColor = theme.IsDark ? GpuColor.FromHex(0x2A2A34, 1f) : GpuColor.FromHex(0xE4E6EB, 1f);
        GpuDraw.FillRoundedRect(gpu, tabRect, 7f, backColor);
        var bodyBackRect = new GpuRect(rect.X, rect.Y + 10f, rect.Width, rect.Height - 10f);
        GpuDraw.FillNeumorphicRaised(gpu, bodyBackRect, 10f, theme, backColor);
        if (ht > 0.01f)
            GpuDraw.DrawRoundedRect(gpu, bodyBackRect, 10f, theme.Border);

        // Stacked paper sheets peeking out
        if (folder.Children.Count > 1)
        {
            var backSheet = new GpuRect(rect.X + 18f, rect.Y + 18f, rect.Width - 36f, rect.Height - 40f);
            GpuDraw.FillRoundedRect(gpu, backSheet, 6f, theme.HoverBackground);
            GpuDraw.DrawRoundedRect(gpu, backSheet, 6f, theme.Border);
        }

        var frontSheet = new GpuRect(rect.X + 12f, rect.Y + 24f, rect.Width - 24f, rect.Height - 40f);
        GpuDraw.FillRoundedRect(gpu, frontSheet, 6f, theme.TabActiveBackground);
        GpuDraw.FillMeshOverlay(gpu, frontSheet, theme, 0.32f);
        GpuDraw.DrawRoundedRect(gpu, frontSheet, 6f, theme.Border);

        if (folder.Children.Count > 0)
        {
            var topDoc = folder.Children[0];
            var textClip = new GpuRect(frontSheet.X + 12f, frontSheet.Y + 10f, frontSheet.Width - 24f, frontSheet.Height - 20f);
            GpuDraw.PushClip(gpu, textClip);
            GpuDraw.DrawText(gpu, cache, topDoc.Name, new GpuRect(frontSheet.X + 12f, frontSheet.Y + 12f, frontSheet.Width - 24f, 22f), theme.TextPrimary, 12.5f, bold: true);
            var snippet = _homePreviews.GetSnippet(topDoc.Path);
            if (!string.IsNullOrEmpty(snippet))
                GpuDraw.DrawText(gpu, cache, snippet, new GpuRect(frontSheet.X + 12f, frontSheet.Y + 36f, frontSheet.Width - 24f, 44f), theme.TextMuted, 10.5f);
            GpuDraw.PopClip(gpu);
        }

        // Translucent front pocket covering lower half
        var pocketRect = new GpuRect(rect.X, rect.Y + rect.Height * 0.50f, rect.Width, rect.Height * 0.50f);
        var pocketFill = theme.IsDark
            ? GpuColor.FromHex(0x22222A, 0.94f)
            : GpuColor.FromHex(0xF8F9FA, 0.94f);
        GpuDraw.FillRoundedRect(gpu, pocketRect, 10f, pocketFill);
        GpuDraw.DrawRoundedRect(gpu, rect, 10f, theme.Border);

        // Folder name & item count
        GpuDraw.DrawText(gpu, cache, folder.Name, new GpuRect(pocketRect.X + 14f, pocketRect.Y + pocketRect.Height - 46f, pocketRect.Width - 28f, 22f), theme.TextPrimary, 14f, bold: true);
        var countText = folder.Children.Count == 1 ? "1 item" : $"{folder.Children.Count} items";
        GpuDraw.DrawText(gpu, cache, countText, new GpuRect(pocketRect.X + 14f, pocketRect.Y + pocketRect.Height - 24f, pocketRect.Width - 28f, 18f), theme.TextSecondary, 12f);

        var folderPath = folder.Path;
        var hit = IntersectRect(rect, viewport);
        if (hit.Width > 0f && hit.Height > 0f)
            _clickTargets.Add((hit, () => { _homeFolderPath = folderPath; _homeScrollY = 0f; _homeDocsScrollX = 0f; }));
    }

    private void RenderHorizontalSectionHeader(
        GpuDevice gpu,
        TextLayoutCache cache,
        string title,
        float x,
        float y,
        ThemePalette theme)
    {
        GpuDraw.DrawText(gpu, cache, title, new GpuRect(x, y + 2f, 200f, 20f), theme.TextSecondary, 12.5f, bold: true);
    }

    private void RenderHorizontalScrollButtons(
        GpuDevice gpu,
        SvgIconCache icons,
        GpuRect rowClip,
        float scrollX,
        float maxScrollX,
        Action<float> onScrollStep,
        ThemePalette theme)
    {
        if (maxScrollX <= 0f) return;

        const float btnSize = 28f;
        const float step = 242f * 2f;

        if (scrollX > 0.5f)
        {
            var btnRect = new GpuRect(rowClip.X + 6f, rowClip.Y + (rowClip.Height - btnSize) * 0.5f, btnSize, btnSize);
            var hovered = btnRect.Contains(_hoverX, _hoverY);
            GpuDraw.FillRoundedRect(gpu, btnRect, btnSize * 0.5f, hovered ? theme.HoverBackground : theme.TabActiveBackground);
            GpuDraw.DrawRoundedRect(gpu, btnRect, btnSize * 0.5f, theme.Border);
            icons.DrawIcon("ic_fluent_chevron_left_16_regular.svg", btnRect.X + 7f, btnRect.Y + 7f, 14f, theme.TextPrimary);
            _clickTargets.Insert(0, (btnRect, () => onScrollStep(-step)));
        }

        if (scrollX < maxScrollX - 0.5f)
        {
            var btnRect = new GpuRect(rowClip.X + rowClip.Width - btnSize - 6f, rowClip.Y + (rowClip.Height - btnSize) * 0.5f, btnSize, btnSize);
            var hovered = btnRect.Contains(_hoverX, _hoverY);
            GpuDraw.FillRoundedRect(gpu, btnRect, btnSize * 0.5f, hovered ? theme.HoverBackground : theme.TabActiveBackground);
            GpuDraw.DrawRoundedRect(gpu, btnRect, btnSize * 0.5f, theme.Border);
            icons.DrawIcon("ic_fluent_chevron_right_16_regular.svg", btnRect.X + 7f, btnRect.Y + 7f, 14f, theme.TextPrimary);
            _clickTargets.Insert(0, (btnRect, () => onScrollStep(step)));
        }
    }

    private void RenderDocumentCard(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        WallpaperCache wallpaper,
        MainViewModel vm,
        string path,
        string title,
        GpuRect rect,
        GpuRect viewport,
        ThemePalette theme)
    {
        var hovered = rect.Contains(_hoverX, _hoverY) && viewport.Contains(_hoverX, _hoverY);
        var (ht, liftY) = AnimateHover($"doc.{path}", hovered, 6f);
        var drawRect = new GpuRect(rect.X, rect.Y + liftY, rect.Width, rect.Height);
        GpuDraw.FillNeumorphicRaised(gpu, drawRect, 10f, theme);

        var info = _homePreviews.GetPreview(path);
        bool hasCover = !string.IsNullOrEmpty(info.CoverUrl);
        bool hasIcon = !string.IsNullOrEmpty(info.PageIcon);
        bool hasTags = info.Tags.Count > 0;

        GpuDraw.PushRoundedClip(gpu, drawRect, 10f);
        try
        {
            float cy = drawRect.Y;
            if (hasCover)
            {
                const float coverH = 42f;
                var coverRect = new GpuRect(drawRect.X, drawRect.Y, drawRect.Width, coverH);
                var coverFallback = new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, 0.16f);
                GpuDraw.FillRect(gpu, coverRect, coverFallback);
                wallpaper.DrawCover(info.CoverUrl, coverRect, info.CoverOffsetY, 1f);
                GpuDraw.FillRect(gpu, new GpuRect(drawRect.X, drawRect.Y + coverH - 1f, drawRect.Width, 1f), theme.Border);
                cy = drawRect.Y + coverH;
            }
            else
            {
                cy = drawRect.Y + 12f;
            }

            float padX = 14f;
            float contentW = Math.Max(40f, drawRect.Width - padX * 2f);
            float iconSize = 30f;
            float titleY = cy;

            if (hasIcon)
            {
                float iconY = hasCover ? (cy - iconSize * 0.5f) : cy;
                var iconRect = new GpuRect(drawRect.X + padX, iconY, iconSize, iconSize);
                if (!wallpaper.Emojis.DrawEmoji(info.PageIcon!, iconRect))
                    GpuDraw.DrawText(gpu, cache, info.PageIcon!, iconRect, theme.TextPrimary, 21f);

                if (hasTags)
                {
                    // Tags aligned to the bottom-right of the icon, clear below cover border
                    float tagsX = drawRect.X + padX + iconSize + 8f;
                    float tagsY = hasCover ? Math.Max(cy + 4f, iconY + iconSize - 15f) : (iconY + iconSize - 16f);
                    RenderCardTagsRow(gpu, cache, info.Tags, tagsX, tagsY, drawRect.X + drawRect.Width - padX - tagsX, theme);
                    titleY = Math.Max(iconY + iconSize, tagsY + 15f) + 5f;
                }
                else if (hasCover)
                {
                    titleY = iconY + iconSize + 5f;
                }
                else
                {
                    // No cover & no tags: place Title beside icon cleanly to maximize block preview height
                    GpuDraw.DrawTextFadeRight(gpu, cache, title, new GpuRect(drawRect.X + padX + iconSize + 8f, cy + 5f, Math.Max(20f, contentW - iconSize - 8f), 22f), theme.TextPrimary, 13.5f, bold: true);
                    titleY = iconY + iconSize + 6f;
                }
            }
            else
            {
                if (hasCover) cy += 7f;
                if (hasTags)
                {
                    RenderCardTagsRow(gpu, cache, info.Tags, drawRect.X + padX, cy, contentW, theme);
                    titleY = cy + 19f;
                }
                else
                {
                    titleY = cy;
                }
            }

            if (!(!hasCover && hasIcon && !hasTags))
            {
                GpuDraw.DrawTextFadeRight(gpu, cache, title, new GpuRect(drawRect.X + padX, titleY, contentW, 20f), theme.TextPrimary, 13.5f, bold: true);
                titleY += 22f;
            }

            float footerY = drawRect.Y + drawRect.Height - 22f;
            float previewBottom = footerY - 4f;
            if (previewBottom > titleY + 10f)
                RenderCardPreviewBlocks(gpu, cache, icons, info.Blocks, drawRect.X + padX, titleY, contentW, previewBottom, theme);

            var modifiedUtc = info.LastWriteUtc;
            var modified = modifiedUtc > DateTime.MinValue ? HomePreviewCache.FormatRelativeTime(modifiedUtc.ToLocalTime()) : string.Empty;
            GpuDraw.DrawText(gpu, cache, modified, new GpuRect(drawRect.X + padX, footerY, contentW, 16f), theme.TextMuted, 10.5f);
        }
        finally
        {
            GpuDraw.PopLayer(gpu);
        }

        if (ht > 0.01f)
            GpuDraw.DrawRoundedRect(gpu, drawRect, 10f, theme.Border, 2f);

        var hit = IntersectRect(rect, viewport);
        if (hit.Width > 0f && hit.Height > 0f)
            _clickTargets.Add((hit, () => { vm.LoadDocument(path); _activePage = AppPageKind.Editor; }));
    }

    private static void RenderCardTagsRow(
        GpuDevice gpu,
        TextLayoutCache cache,
        IReadOnlyList<string> tags,
        float startX,
        float y,
        float maxWidth,
        ThemePalette theme)
    {
        if (tags.Count == 0 || maxWidth < 24f) return;
        float x = startX;
        float limitX = startX + maxWidth;
        var pillBg = new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, theme.IsDark ? 0.22f : 0.14f);
        var pillBorder = new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, theme.IsDark ? 0.36f : 0.28f);

        for (int i = 0; i < tags.Count; i++)
        {
            var tag = tags[i];
            float estW = Math.Clamp(tag.Length * 5.6f + 12f, 26f, 74f);
            if (x + estW > limitX)
            {
                int rem = tags.Count - i;
                if (rem > 0 && x + 22f <= limitX)
                {
                    var moreRect = new GpuRect(x, y, 22f, 15f);
                    GpuDraw.FillRoundedRect(gpu, moreRect, 7.5f, theme.HoverBackground);
                    GpuDraw.DrawText(gpu, cache, $"+{rem}", new GpuRect(moreRect.X + 4f, moreRect.Y + 1f, 16f, 13f), theme.TextMuted, 9f);
                }
                break;
            }
            var pill = new GpuRect(x, y, estW, 15f);
            GpuDraw.FillRoundedRect(gpu, pill, 7.5f, pillBg);
            GpuDraw.DrawRoundedRect(gpu, pill, 7.5f, pillBorder, 0.75f);
            GpuDraw.DrawTextFadeRight(gpu, cache, tag, new GpuRect(pill.X + 5f, pill.Y + 1f, pill.Width - 10f, 13f), theme.TextPrimary, 9.5f);
            x += estW + 4f;
        }
    }

    private static void RenderCardPreviewBlocks(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        IReadOnlyList<DocumentPreviewBlock> blocks,
        float x,
        float y,
        float w,
        float maxY,
        ThemePalette theme)
    {
        if (blocks.Count == 0)
        {
            if (y + 16f <= maxY)
                GpuDraw.DrawText(gpu, cache, "Empty note", new GpuRect(x, y, w, 16f), theme.TextMuted, 10.5f, italic: true);
            return;
        }

        for (int i = 0; i < blocks.Count; i++)
        {
            var b = blocks[i];
            if (b.Type == "divider")
            {
                if (y + 7f > maxY) break;
                GpuDraw.FillRect(gpu, new GpuRect(x, y + 3f, w, 1f), theme.Border);
                y += 7f;
                continue;
            }

            float rowH = b.Type switch
            {
                "heading1" => 17f,
                "heading2" or "heading3" => 15.5f,
                "code" or "callout" => 17f,
                _ => 15f
            };
            if (y + rowH > maxY) break;

            switch (b.Type)
            {
                case "heading1":
                    DrawInlinePreviewText(gpu, cache, b.Inline, new GpuRect(x, y, w, rowH), theme.TextPrimary, theme, 11.5f, bold: true);
                    break;
                case "heading2":
                case "heading3":
                    DrawInlinePreviewText(gpu, cache, b.Inline, new GpuRect(x, y, w, rowH), theme.TextPrimary, theme, 10.5f, bold: true);
                    break;
                case "bullet":
                    GpuDraw.FillRoundedRect(gpu, new GpuRect(x + 2f, y + 5.5f, 3.5f, 3.5f), 1.75f, theme.Accent);
                    DrawInlinePreviewText(gpu, cache, b.Inline, new GpuRect(x + 10f, y, Math.Max(10f, w - 10f), rowH), theme.TextSecondary, theme, 10f);
                    break;
                case "numbered":
                    GpuDraw.DrawText(gpu, cache, $"{Math.Max(1, b.OrderNumber)}.", new GpuRect(x, y, 14f, rowH), theme.TextMuted, 9.5f);
                    DrawInlinePreviewText(gpu, cache, b.Inline, new GpuRect(x + 14f, y, Math.Max(10f, w - 14f), rowH), theme.TextSecondary, theme, 10f);
                    break;
                case "todo":
                {
                    var box = new GpuRect(x + 1f, y + 2.5f, 9.5f, 9.5f);
                    if (b.Checked)
                    {
                        GpuDraw.FillRoundedRect(gpu, box, 2.5f, theme.Accent);
                        icons.DrawIcon("ic_fluent_checkmark_12_regular.svg", box.X + 1f, box.Y + 1f, 7.5f, new GpuColor(1f, 1f, 1f, 1f));
                    }
                    else
                    {
                        GpuDraw.DrawRoundedRect(gpu, box, 2.5f, theme.TextMuted, 1f);
                    }
                    DrawInlinePreviewText(gpu, cache, b.Inline, new GpuRect(x + 14f, y, Math.Max(10f, w - 14f), rowH),
                        b.Checked ? theme.TextMuted : theme.TextSecondary, theme, 10f);
                    break;
                }
                case "quote":
                    GpuDraw.FillRect(gpu, new GpuRect(x + 1f, y + 2f, 2f, rowH - 4f), theme.Accent);
                    DrawInlinePreviewText(gpu, cache, b.Inline, new GpuRect(x + 7f, y, Math.Max(10f, w - 7f), rowH), theme.TextMuted, theme, 10f);
                    break;
                case "callout":
                    GpuDraw.FillRoundedRect(gpu, new GpuRect(x, y + 1f, w, rowH - 2f), 4f, new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, 0.12f));
                    GpuDraw.FillRect(gpu, new GpuRect(x + 1f, y + 3f, 2f, rowH - 6f), theme.Accent);
                    DrawInlinePreviewText(gpu, cache, b.Inline, new GpuRect(x + 7f, y + 1f, Math.Max(10f, w - 10f), rowH - 2f), theme.TextPrimary, theme, 10f);
                    break;
                case "code":
                    GpuDraw.FillRoundedRect(gpu, new GpuRect(x, y + 1f, w, rowH - 2f), 4f, theme.HoverBackground);
                    GpuDraw.DrawTextFadeRight(gpu, cache, b.Text, new GpuRect(x + 5f, y + 1f, Math.Max(10f, w - 10f), rowH - 2f), theme.TextPrimary, 9.5f, fontFamily: "Consolas");
                    break;
                default:
                    DrawInlinePreviewText(gpu, cache, b.Inline, new GpuRect(x, y, w, rowH), theme.TextSecondary, theme, 10f);
                    break;
            }

            y += rowH + 1.5f;
        }
    }

    private static unsafe void DrawInlinePreviewText(
        GpuDevice gpu,
        TextLayoutCache cache,
        InlineTextModel inline,
        GpuRect rect,
        GpuColor color,
        ThemePalette theme,
        float fontSize,
        bool bold = false)
    {
        var text = inline.Display;
        if (string.IsNullOrEmpty(text) || rect.Width <= 2f || rect.Height <= 2f) return;

        var runs = inline.Runs;
        if (runs.Count == 0)
        {
            GpuDraw.DrawTextFadeRight(gpu, cache, text, rect, color, fontSize, bold: bold);
            return;
        }

        var fmt = cache.GetFormat("Segoe UI", fontSize, bold, false);
        nint layout = cache.CreateLayout(text, fmt, 4096f);
        try
        {
            var accentBrush = (nint)gpu.GetEffectBrush(theme.Accent.ToD2D());
            for (int i = 0; i < runs.Count; i++)
            {
                var run = runs[i];
                if (run.IsSyntax) continue;
                uint start = (uint)Math.Clamp(run.Start, 0, text.Length);
                uint len = (uint)Math.Clamp(run.Length, 0, text.Length - (int)start);
                if (len == 0) continue;

                switch (run.Format)
                {
                    case "bold": DWriteCom.SetFontWeight(layout, 700, start, len); break;
                    case "italic": DWriteCom.SetFontStyle(layout, 2, start, len); break;
                    case "bolditalic":
                        DWriteCom.SetFontWeight(layout, 700, start, len);
                        DWriteCom.SetFontStyle(layout, 2, start, len);
                        break;
                    case "underline": DWriteCom.SetUnderline(layout, true, start, len); break;
                    case "link":
                    case "autolink":
                    case "reflink":
                        DWriteCom.SetUnderline(layout, true, start, len);
                        DWriteCom.SetDrawingEffect(layout, accentBrush, start, len);
                        break;
                    case "strike": DWriteCom.SetStrikethrough(layout, true, start, len); break;
                    case "code":
                    case "kbd":
                        DWriteCom.SetFontFamilyName(layout, TextLayoutCache.NormalizeFontName(Preferences.Instance.ResolveCodeFont()), start, len);
                        break;
                }
            }

            GpuDraw.DrawLayoutFadeRight(gpu, layout, rect, color);
        }
        finally
        {
            DWriteCom.Release(layout);
        }
    }

    private void RenderGlobalSearchModal(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        MainViewModel vm,
        float width,
        float height,
        ThemePalette theme)
    {
        // Dimmed backdrop
        GpuDraw.FillRect(gpu, new GpuRect(0, 0, width, height), new GpuColor(0f, 0f, 0f, 0.65f));

        const float inputH = 44f;
        const float rowH = 34f;
        const float footerH = 32f;
        const int maxVisibleRows = 8;

        var results = vm.SearchResults;
        var hasCreateRow = _searchQuery.Trim().Length > 0;
        var totalRows = Math.Min(results.Count, maxVisibleRows) + (hasCreateRow ? 1 : 0);
        var modalW = Math.Min(600f, Math.Max(320f, width - 48f));
        var modalH = inputH + 1f + Math.Max(rowH, totalRows * rowH + 8f) + 1f + footerH;
        var modalX = (width - modalW) * 0.5f;
        var modalY = Math.Max(48f, height * 0.16f);

        _globalSearchModalRect = new GpuRect(modalX, modalY, modalW, modalH);

        // Subtle shadow + card background
        GpuDraw.FillRoundedRect(gpu, new GpuRect(modalX + 2f, modalY + 4f, modalW, modalH), 10f, new GpuColor(0f, 0f, 0f, 0.25f));
        GpuDraw.FillRoundedRect(gpu, _globalSearchModalRect, 10f, theme.SurfaceBackground with { A = 1f });
        GpuDraw.FillMeshOverlay(gpu, _globalSearchModalRect, theme, 0.28f);
        GpuDraw.DrawRoundedRect(gpu, _globalSearchModalRect, 10f, theme.Border, 1f);

        // Top search input bar
        var inputRect = new GpuRect(modalX + 16f, modalY + 11f, modalW - 32f, 22f);
        var display = _searchQuery.Length == 0 ? "Search files, folders, and text…" : _searchQuery;
        GpuDraw.DrawText(gpu, cache, display, inputRect, _searchQuery.Length == 0 ? theme.TextMuted : theme.TextPrimary, 14f);

        // Blinking/visible accent caret
        var caretX = modalX + 16f + (_searchQuery.Length > 0 ? _searchQuery.Length * 7.8f : 0f);
        GpuDraw.FillRect(gpu, new GpuRect(Math.Min(caretX, modalX + modalW - 20f), modalY + 12f, 1.5f, 18f), theme.Accent);

        // Divider below input
        GpuDraw.FillRect(gpu, new GpuRect(modalX + 1f, modalY + inputH, modalW - 2f, 1f), theme.Border);

        // Results list
        var listY = modalY + inputH + 5f;
        var visibleCount = Math.Min(results.Count, maxVisibleRows);
        var maxIndex = Math.Max(0, visibleCount + (hasCreateRow ? 1 : 0) - 1);
        if (_globalSearchSelected > maxIndex) _globalSearchSelected = maxIndex;

        for (var i = 0; i < visibleCount; i++)
        {
            var res = results[i];
            var rowRect = new GpuRect(modalX + 8f, listY + i * rowH, modalW - 16f, rowH - 2f);
            var isSelected = i == _globalSearchSelected;
            var isHovered = rowRect.Contains(_hoverX, _hoverY);

            if (isSelected)
                GpuDraw.FillRoundedRect(gpu, rowRect, 6f, new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, 0.22f));
            else if (isHovered)
                GpuDraw.FillRoundedRect(gpu, rowRect, 6f, theme.HoverBackground);

            var iconName = res.Kind switch
            {
                IndexedItemKind.Folder => "ic_fluent_folder_16_regular.svg",
                IndexedItemKind.Media => "ic_fluent_video_16_regular.svg",
                IndexedItemKind.Text => "ic_fluent_text_description_16_regular.svg",
                _ => "ic_fluent_document_16_regular.svg"
            };
            icons.DrawIcon(iconName, rowRect.X + 10f, rowRect.Y + 8f, 16f, isSelected ? theme.Accent : theme.TextSecondary);

            var titleX = rowRect.X + 34f;
            var titleW = res.DocumentTitle.Length * 7.2f;
            GpuDraw.DrawText(gpu, cache, res.DocumentTitle,
                new GpuRect(titleX, rowRect.Y + 7f, Math.Min(titleW + 4f, rowRect.Width - 60f), 18f),
                theme.TextPrimary, 13f);

            // Inline muted parent folder or snippet
            var secondary = !string.IsNullOrEmpty(res.BlockId) && !string.IsNullOrEmpty(res.Snippet)
                ? res.Snippet
                : Path.GetDirectoryName(res.RelativePath) ?? string.Empty;
            if (!string.IsNullOrEmpty(secondary))
            {
                var secX = titleX + Math.Min(titleW + 10f, rowRect.Width * 0.45f);
                var secW = Math.Max(0f, rowRect.X + rowRect.Width - secX - 10f);
                if (secW > 30f)
                {
                    GpuDraw.DrawText(gpu, cache, secondary,
                        new GpuRect(secX, rowRect.Y + 8f, secW, 16f),
                        theme.TextMuted, 11.5f);
                }
            }

            var captured = res;
            _clickTargets.Add((rowRect, () => ActivateGlobalSearchResult(vm, captured)));
        }

        if (hasCreateRow)
        {
            var createIdx = visibleCount;
            var rowRect = new GpuRect(modalX + 8f, listY + createIdx * rowH, modalW - 16f, rowH - 2f);
            var isSelected = createIdx == _globalSearchSelected;
            if (isSelected)
                GpuDraw.FillRoundedRect(gpu, rowRect, 6f, new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, 0.22f));
            else if (rowRect.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, rowRect, 6f, theme.HoverBackground);

            GpuDraw.DrawText(gpu, cache, $"+ Create Note: {_searchQuery.Trim()}",
                new GpuRect(rowRect.X + 12f, rowRect.Y + 7f, rowRect.Width - 24f, 18f),
                theme.TextSecondary, 13f);
            _clickTargets.Add((rowRect, () => CreateNoteFromSearch(vm)));
        }
        else if (visibleCount == 0)
        {
            GpuDraw.DrawText(gpu, cache, "Type to search files, folders, and notes…",
                new GpuRect(modalX + 18f, listY + 7f, modalW - 36f, 18f),
                theme.TextMuted, 12.5f);
        }

        // Bottom footer bar
        var footerY = modalY + modalH - footerH;
        GpuDraw.FillRect(gpu, new GpuRect(modalX + 1f, footerY, modalW - 2f, 1f), theme.Border);
        GpuDraw.DrawText(gpu, cache, "Enter  Open    ↑↓  Navigate",
            new GpuRect(modalX + 14f, footerY + 8f, modalW * 0.6f, 16f), theme.TextMuted, 11.5f);
        var rightHint = results.Count > 0 ? $"{results.Count} results  •  Esc  Close" : "Esc  Close";
        var rightW = rightHint.Length * 6.5f;
        GpuDraw.DrawText(gpu, cache, rightHint,
            new GpuRect(modalX + modalW - rightW - 14f, footerY + 8f, rightW + 4f, 16f), theme.TextMuted, 11.5f);
    }

    private void ActivateGlobalSearchResult(MainViewModel vm, SearchResult res)
    {
        _globalSearchOpen = false;
        if (res.Kind == IndexedItemKind.Folder)
        {
            _homeFolderPath = res.DocumentPath;
            _homeScrollY = 0f;
            _homeDocsScrollX = 0f;
            _activePage = AppPageKind.Home;
            return;
        }
        if (res.Kind == IndexedItemKind.Note || res.Kind == IndexedItemKind.Text)
        {
            vm.LoadDocument(res.DocumentPath);
            if (!string.IsNullOrEmpty(res.BlockId))
            {
                if (res.Ranges.Count > 0)
                {
                    var (start, length) = res.Ranges[0];
                    vm.ActiveDocument?.RequestFocus(res.BlockId, start, start + length);
                }
                else
                {
                    vm.ActiveDocument?.RequestFocus(res.BlockId, -1);
                }
            }
            _activePage = AppPageKind.Editor;
            return;
        }
        try
        {
            if (res.Kind == IndexedItemKind.Media)
                Process.Start(new ProcessStartInfo("explorer.exe", $"/select,\"{res.DocumentPath}\"") { UseShellExecute = true });
            else
                Process.Start(new ProcessStartInfo(res.DocumentPath) { UseShellExecute = true });
        }
        catch { /* ignore shell launch failures */ }
    }

    private void CreateNoteFromSearch(MainViewModel vm)
    {
        var title = _searchQuery.Trim();
        _globalSearchOpen = false;
        if (title.Length == 0) return;
        vm.NewDocument(title);
        _activePage = AppPageKind.Editor;
    }

    private void RenderGraph(GpuDevice gpu, TextLayoutCache cache, MainViewModel vm, GpuRect rect, ThemePalette theme)
    {
        _graphView.Render(gpu, cache, vm, rect, theme);
    }

    private void RenderSettings(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, MainViewModel vm, GpuRect rect, ThemePalette theme)
    {
        GpuDraw.FillRoundedRect(gpu, rect, 6f, theme.GetPageSurfaceBackground(vm.Preferences.PageSurfaceOpacity));

        // Left settings sidebar
        const float sideW = 200f;
        var sideRect = new GpuRect(rect.X, rect.Y, sideW, rect.Height);
        GpuDraw.DrawLine(gpu, rect.X + sideW, rect.Y, rect.X + sideW, rect.Y + rect.Height, theme.Border);

        var backRect = new GpuRect(sideRect.X + 12, sideRect.Y + 14, sideW - 24, 28);
        GpuDraw.DrawText(gpu, cache, "← Back to app", new GpuRect(backRect.X + 6, backRect.Y + 5, backRect.Width - 12, 20), theme.TextSecondary, 12.5f);
        _clickTargets.Add((backRect, () => { _activeSettingsField = string.Empty; _activePage = AppPageKind.Editor; }));

        var searchBox = new GpuRect(sideRect.X + 12, sideRect.Y + 50, sideW - 24, 28);
        GpuDraw.FillRoundedRect(gpu, searchBox, 5f, theme.TabActiveBackground);
        GpuDraw.DrawRoundedRect(gpu, searchBox, 5f, _activeSettingsField == "SettingsSearch" ? theme.Accent : theme.Border);
        GpuDraw.DrawText(gpu, cache, _settingsSearch.Length == 0 ? "Search" : _settingsSearch,
            new GpuRect(searchBox.X + 8, searchBox.Y + 6, searchBox.Width - 16, 18),
            _settingsSearch.Length == 0 ? theme.TextMuted : theme.TextPrimary, 12f);
        _clickTargets.Add((searchBox, () => _activeSettingsField = "SettingsSearch"));

        float sy = sideRect.Y + 92f;
        foreach (var sec in new[] { "General", "Appearance", "Providers", "Models", "Data", "Developer" })
        {
            var secRect = new GpuRect(sideRect.X + 10, sy, sideW - 20, 30);
            var secHt = Program.Motion.Damp($"settings.sec.{sec}", secRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
            GpuDraw.FillInteractiveSurface(gpu, secRect, 6f, theme, _settingsSection == sec, secHt);
            GpuDraw.DrawText(gpu, cache, sec, new GpuRect(secRect.X + 10, secRect.Y + 6, secRect.Width - 20, 20),
                _settingsSection == sec ? theme.TextPrimary : theme.TextSecondary, 13f, bold: _settingsSection == sec);
            var captured = sec;
            _clickTargets.Add((secRect, () =>
            {
                _settingsSection = captured;
                _activeSettingsField = string.Empty;
                _settingsScrollTarget = 0f;
                _providerMenuOpen = null;
                CloseFontPopup();
            }));
            sy += 34f;
        }

        // Right settings content (scrollable + clipped)
        var contentViewport = new GpuRect(rect.X + sideW, rect.Y, Math.Max(100f, rect.Width - sideW), rect.Height);
        var contentX = rect.X + sideW + 32f;
        var contentW = Math.Min(680f, rect.Width - sideW - 64f);
        _settingsScrollTarget = Math.Clamp(_settingsScrollTarget, 0f, _settingsMaxScrollY);
        var scrollY = Program.Motion.Damp("settings.scrollY", _settingsScrollTarget, 16f);
        var startY = rect.Y + 24f - scrollY;
        var y = startY;

        GpuDraw.PushClip(gpu, contentViewport);
        try
        {
        var searchFilter = _settingsSearch.Trim();
        var isSearching = searchFilter.Length > 0;
        bool MatchesSearch(string title, string desc) =>
            !isSearching ||
            title.Contains(searchFilter, StringComparison.OrdinalIgnoreCase) ||
            desc.Contains(searchFilter, StringComparison.OrdinalIgnoreCase);

        GpuDraw.DrawText(gpu, cache, isSearching ? $"Search: \"{searchFilter}\"" : _settingsSection, new GpuRect(contentX, y, contentW, 28), theme.TextPrimary, 20f, bold: true);
        y += 28f;
        var subtitle = isSearching
            ? "Filtered settings across all sections"
            : _settingsSection switch
            {
                "General" => "Startup and general behavior",
                "Appearance" => "Customize theme, fonts, gradient and wallpaper",
                "Providers" => "Connect and manage model providers",
                "Models" => "Choose which models appear in model picker",
                "Data" => "Import, export, trash and versions",
                _ => "Developer and diagnostic options"
            };
        GpuDraw.DrawText(gpu, cache, subtitle, new GpuRect(contentX, y, contentW, 20), theme.TextSecondary, 12.5f);
        y += 32f;

        void DrawToggleButton(string key, GpuRect toggleRect, bool isOn, Action onToggle)
        {
            var toggleHt = Program.Motion.Damp(key, toggleRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
            GpuDraw.FillRoundedRect(gpu, toggleRect, 14f, theme.SurfaceBackground);
            GpuDraw.FillInteractiveSurface(gpu, toggleRect, 14f, theme, isOn, toggleHt);
            GpuDraw.DrawRoundedRect(gpu, toggleRect, 14f, theme.Border);
            GpuDraw.DrawText(gpu, cache, isOn ? "On" : "Off", new GpuRect(toggleRect.X + (isOn ? 22f : 20f), toggleRect.Y + 5f, 30f, 18f),
                isOn ? theme.TextPrimary : theme.TextSecondary, 12f, bold: isOn);
            _clickTargets.Add((toggleRect, onToggle));
        }

        void DrawOptionPills(string keyPrefix, float bx, float pillY, (string Id, string Label, float W)[] options, string activeId, bool enabled, Action<string> onSelect)
        {
            foreach (var (id, label, pillW) in options)
            {
                var pill = new GpuRect(bx, pillY, pillW, 28f);
                var active = enabled && activeId == id;
                var pillHt = Program.Motion.Damp($"{keyPrefix}.{id}", enabled && pill.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
                var fg = !enabled ? theme.TextMuted : (active ? theme.TextPrimary : theme.TextSecondary);
                GpuDraw.FillRoundedRect(gpu, pill, 6f, theme.SurfaceBackground);
                if (enabled)
                    GpuDraw.FillInteractiveSurface(gpu, pill, 6f, theme, active, pillHt);
                GpuDraw.DrawRoundedRect(gpu, pill, 6f, theme.Border);
                GpuDraw.DrawText(gpu, cache, label, new GpuRect(pill.X + 8f, pill.Y + 6f, pillW - 16f, 16f), fg, 11.5f, bold: active);
                if (enabled)
                {
                    var capturedId = id;
                    _clickTargets.Add((pill, () => onSelect(capturedId)));
                }
                bx += pillW + 8f;
            }
        }

        if (_settingsSection == "General" || isSearching)
        {
            bool m1 = MatchesSearch("Open last document on startup", "Otherwise opens the homepage on launch");
            bool m2 = MatchesSearch("Reduce motion", "Disable custom UI and page switching animations");
            bool m3 = MatchesSearch("Page switching animation", "Choose how pages transition");
            bool m4 = MatchesSearch("Typewriter AI edits", "Animate AI document edits character by character");
            bool m5 = MatchesSearch("Spellcheck", "Underline misspelled words in the editor");
            int genCount = (m1 ? 1 : 0) + (m2 ? 1 : 0) + (m3 ? 1 : 0) + (m4 ? 1 : 0) + (m5 ? 1 : 0);
            if (genCount > 0)
            {
                float genH = genCount * 64f + 14f;
                var cardRect = new GpuRect(contentX, y, contentW, genH);
                GpuDraw.FillRoundedRect(gpu, cardRect, 8f, theme.TabActiveBackground);
                GpuDraw.DrawRoundedRect(gpu, cardRect, 8f, theme.Border);

                float gy = cardRect.Y + 14f;
                void DrawToggleRow(string title, string desc, bool isOn, Action onToggle)
                {
                    var row = new GpuRect(cardRect.X + 16f, gy, cardRect.Width - 32f, 48f);
                    GpuDraw.DrawText(gpu, cache, title, new GpuRect(row.X, row.Y + 2f, 260f, 20f), theme.TextPrimary, 13f);
                    GpuDraw.DrawText(gpu, cache, desc, new GpuRect(row.X, row.Y + 24f, 320f, 16f), theme.TextMuted, 11.5f);
                    var toggleRect = new GpuRect(row.X + row.Width - 64f, row.Y + 10f, 64f, 28f);
                    DrawToggleButton($"settings.toggle.{title}", toggleRect, isOn, onToggle);
                    gy += 64f;
                }

                if (m1)
                {
                    DrawToggleRow("Open last document on startup", "Otherwise opens the homepage on launch",
                        vm.Preferences.RestoreLastSession, () => vm.Preferences.RestoreLastSession = !vm.Preferences.RestoreLastSession);
                    if (m2 || m3) GpuDraw.DrawLine(gpu, cardRect.X + 16f, gy - 8f, cardRect.X + cardRect.Width - 16f, gy - 8f, theme.Border, 0.5f);
                }
                if (m2)
                {
                    DrawToggleRow("Reduce motion", "Disable custom UI and page switching animations",
                        vm.Preferences.ReduceMotion, () => vm.Preferences.ReduceMotion = !vm.Preferences.ReduceMotion);
                    if (m3) GpuDraw.DrawLine(gpu, cardRect.X + 16f, gy - 8f, cardRect.X + cardRect.Width - 16f, gy - 8f, theme.Border, 0.5f);
                }
                if (m3)
                {
                    var transRow = new GpuRect(cardRect.X + 16f, gy, cardRect.Width - 32f, 48f);
                    var motionOff = vm.Preferences.ReduceMotion;
                    GpuDraw.DrawText(gpu, cache, "Page switching animation", new GpuRect(transRow.X, transRow.Y + 2f, 240f, 20f),
                        motionOff ? theme.TextMuted : theme.TextPrimary, 13f);
                    GpuDraw.DrawText(gpu, cache, motionOff ? "Inactive while Reduce motion is On" : "Choose how pages transition",
                        new GpuRect(transRow.X, transRow.Y + 24f, 260f, 16f), theme.TextMuted, 11.5f);

                    DrawOptionPills("settings.trans", transRow.X + transRow.Width - 268f, transRow.Y + 10f,
                        [("DepthZoom", "Depth Zoom", 84f), ("Overlay", "Overlay", 84f), ("Cube3D", "3D Cube", 84f)],
                        vm.Preferences.PageTransitionStyle, !motionOff, id => vm.Preferences.PageTransitionStyle = id);
                    gy += 64f;
                }
                if (m4)
                {
                    if (m1 || m2 || m3) GpuDraw.DrawLine(gpu, cardRect.X + 16f, gy - 8f, cardRect.X + cardRect.Width - 16f, gy - 8f, theme.Border, 0.5f);
                    DrawToggleRow("Typewriter AI edits", "Animate AI document edits character by character",
                        vm.Preferences.TypewriterAiEdits, () => vm.Preferences.TypewriterAiEdits = !vm.Preferences.TypewriterAiEdits);
                }
                if (m5)
                {
                    if (m1 || m2 || m3 || m4) GpuDraw.DrawLine(gpu, cardRect.X + 16f, gy - 8f, cardRect.X + cardRect.Width - 16f, gy - 8f, theme.Border, 0.5f);
                    DrawToggleRow("Spellcheck", "Underline misspelled words in the editor",
                        vm.Preferences.SpellCheckEnabled, () => vm.Preferences.SpellCheckEnabled = !vm.Preferences.SpellCheckEnabled);
                }
                y += genH + (isSearching ? 16f : 0f);
            }
        }
        if (_settingsSection == "Appearance" || isSearching)
        {
            (string Title, string Desc)[] appMeta =
            [
                ("Color scheme", "Choose System, Light, or Dark theme"),
                ("UI Font", "Font used throughout the interface"),
                ("Editor Font", "Font used for notes in the editor"),
                ("Code Font", "Font used for code blocks and inline code"),
                ("Background Gradient", "Translucent gradient overlay"),
                ("Wallpaper", "Custom background image"),
                ("Graph view style", "Visual theme for the physics-based graph"),
                ("Page surface opacity", "Transparency of page surface backgrounds"),
                ("Background grain", "Film grain texture over background gradients")
            ];
            int appMatches = 0;
            foreach (var (t, d) in appMeta) if (MatchesSearch(t, d)) appMatches++;
            if (appMatches > 0)
            {
            float appH = appMatches * 56f + 44f;
            var cardRect = new GpuRect(contentX, y, contentW, isSearching ? appH : 548f);
            GpuDraw.FillRoundedRect(gpu, cardRect, 8f, theme.TabActiveBackground);
            GpuDraw.DrawRoundedRect(gpu, cardRect, 8f, theme.Border);

            float ry = y + 12f;
            void DrawRow(string title, string desc, Action<GpuRect> drawRight)
            {
                if (!MatchesSearch(title, desc)) return;
                var rowRect = new GpuRect(contentX + 16, ry, contentW - 32, 48f);
                GpuDraw.DrawText(gpu, cache, title, new GpuRect(rowRect.X, rowRect.Y + 4, 280, 20), theme.TextPrimary, 13f, bold: true);
                GpuDraw.DrawText(gpu, cache, desc, new GpuRect(rowRect.X, rowRect.Y + 24, 340, 18), theme.TextSecondary, 11.5f);
                drawRight(rowRect);
                ry += 56f;
                GpuDraw.DrawLine(gpu, contentX + 16, ry - 4f, contentX + contentW - 16, ry - 4f, theme.Border, 0.5f);
            }

            void DrawSettingsDropdownBox(GpuRect box, string fieldKey, string text, string renderFont)
            {
                bool isOpen = _fontPopupField == fieldKey;
                if (isOpen) _fontAnchorRect = box;
                var ht = Program.Motion.Damp($"settings.fontbox.{fieldKey}", box.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
                GpuDraw.FillRoundedRect(gpu, box, 5f, theme.SurfaceBackground);
                GpuDraw.FillInteractiveSurface(gpu, box, 5f, theme, isOpen, ht);
                GpuDraw.DrawRoundedRect(gpu, box, 5f, isOpen ? theme.Accent : theme.Border);
                GpuDraw.DrawText(gpu, cache, text, new GpuRect(box.X + 10, box.Y + 6, box.Width - 34, 18), theme.TextPrimary, 12f, fontFamily: renderFont);
                GpuDraw.DrawText(gpu, cache, isOpen ? "⌃" : "⌄", new GpuRect(box.X + box.Width - 20, box.Y + 5, 14, 18), theme.TextSecondary, 12f);
                _clickTargets.Add((box, () =>
                {
                    if (_fontPopupField == fieldKey)
                    {
                        CloseFontPopup();
                    }
                    else
                    {
                        _fontPopupField = fieldKey;
                        _fontSearch = string.Empty;
                        _fontSelectedIndex = 0;
                        _fontScrollY = 0f;
                        _fontScrollDragging = false;
                        _fontRowsDirty = true;
                    }
                }));
            }

            // 1. Color scheme (System / Light / Dark)
            DrawRow("Color scheme", "Choose System, Light, or Dark theme", r =>
            {
                var scheme = string.IsNullOrEmpty(vm.Preferences.Theme) ? "System" : vm.Preferences.Theme;
                var btn = new GpuRect(r.X + r.Width - 110, r.Y + 8, 110, 28);
                var btnHt = Program.Motion.Damp("settings.scheme", btn.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
                GpuDraw.FillRoundedRect(gpu, btn, 5f, theme.SurfaceBackground);
                GpuDraw.FillInteractiveSurface(gpu, btn, 5f, theme, false, btnHt);
                GpuDraw.DrawRoundedRect(gpu, btn, 5f, theme.Border);
                GpuDraw.DrawText(gpu, cache, scheme, new GpuRect(btn.X + 12, btn.Y + 6, 86, 18), theme.TextPrimary, 12f);
                _clickTargets.Add((btn, () =>
                {
                    var next = scheme switch { "System" => "Light", "Light" => "Dark", _ => "System" };
                    vm.Preferences.Theme = next == "System" ? string.Empty : next;
                }));
            });

            // 2-4. Fonts
            DrawRow("UI Font", "Font used throughout the interface", r =>
            {
                DrawSettingsDropdownBox(new GpuRect(r.X + r.Width - 286, r.Y + 8, 178, 28), "UiFont",
                    FontFieldEffective(vm, "UiFont"), FontFieldEffective(vm, "UiFont"));
                DrawSettingsDropdownBox(new GpuRect(r.X + r.Width - 100, r.Y + 8, 92, 28), "UiFontSize",
                    FontSizeLabel(vm.Preferences.UiFontSize), FontFieldEffective(vm, "UiFont"));
            });
            DrawRow("Editor Font", "Font used for notes in the editor", r =>
            {
                DrawSettingsDropdownBox(new GpuRect(r.X + r.Width - 286, r.Y + 8, 178, 28), "EditorFont",
                    FontFieldEffective(vm, "EditorFont"), FontFieldEffective(vm, "EditorFont"));
                DrawSettingsDropdownBox(new GpuRect(r.X + r.Width - 100, r.Y + 8, 92, 28), "EditorFontSize",
                    FontSizeLabel(vm.Preferences.EditorFontSize), FontFieldEffective(vm, "EditorFont"));
            });
            DrawRow("Code Font", "Font used for code blocks and inline code", r =>
                DrawSettingsDropdownBox(new GpuRect(r.X + r.Width - 200, r.Y + 8, 200, 28), "CodeFont",
                    FontFieldEffective(vm, "CodeFont"), FontFieldEffective(vm, "CodeFont")));

            // 5. Background Gradient (5 circles + 1 clear)
            DrawRow("Background Gradient", "Translucent gradient overlay", r =>
            {
                float gx = r.X + r.Width - 196;
                var clearCircle = new GpuRect(gx, r.Y + 10, 24, 24);
                GpuDraw.FillRoundedRect(gpu, clearCircle, 12f, theme.SurfaceBackground);
                GpuDraw.DrawRoundedRect(gpu, clearCircle, 12f,
                    string.IsNullOrEmpty(vm.Preferences.BackgroundGradient) ? theme.Accent : theme.Border, 1.5f);
                GpuDraw.DrawText(gpu, cache, "×", new GpuRect(clearCircle.X + 7, clearCircle.Y + 3, 14, 18), theme.TextSecondary, 12f);
                _clickTargets.Add((clearCircle, () => vm.Preferences.BackgroundGradient = string.Empty));
                gx += 32f;

                foreach (var preset in ThemePalette.GradientPresets)
                {
                    var cRect = new GpuRect(gx, r.Y + 10, 24, 24);
                    var col = theme.IsDark ? preset.DarkStart : preset.LightStart;
                    GpuDraw.FillRoundedRect(gpu, cRect, 12f, new GpuColor(col.R, col.G, col.B, 1f));
                    if (vm.Preferences.BackgroundGradient == preset.Key)
                        GpuDraw.DrawRoundedRect(gpu, cRect, 12f, theme.Accent, 2f);
                    var key = preset.Key;
                    _clickTargets.Add((cRect, () =>
                    {
                        vm.Preferences.BackgroundGradient = key;
                        vm.Preferences.WallpaperPath = string.Empty;
                    }));
                    gx += 32f;
                }
            });

            // 6. Wallpaper (Browse + Clear)
            DrawRow("Wallpaper", string.IsNullOrEmpty(vm.Preferences.WallpaperPath) ? "None selected" : Path.GetFileName(vm.Preferences.WallpaperPath), r =>
            {
                var browse = new GpuRect(r.X + r.Width - 144, r.Y + 8, 72, 28);
                var clear = new GpuRect(r.X + r.Width - 64, r.Y + 8, 64, 28);
                var browseHt = Program.Motion.Damp("settings.wp.browse", browse.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
                GpuDraw.FillRoundedRect(gpu, browse, 5f, theme.SurfaceBackground);
                GpuDraw.FillInteractiveSurface(gpu, browse, 5f, theme, false, browseHt);
                GpuDraw.DrawRoundedRect(gpu, browse, 5f, theme.Border);
                GpuDraw.DrawText(gpu, cache, "Browse", new GpuRect(browse.X + 12, browse.Y + 6, 54, 18), theme.TextPrimary, 12f);
                _clickTargets.Add((browse, () =>
                {
                    var picked = Win32.PickImageFile(Program.WindowHandle);
                    if (!string.IsNullOrEmpty(picked))
                    {
                        vm.Preferences.WallpaperPath = picked;
                        vm.Preferences.BackgroundGradient = string.Empty;
                    }
                }));

                var clearHt = Program.Motion.Damp("settings.wp.clear", clear.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
                GpuDraw.FillRoundedRect(gpu, clear, 5f, theme.SurfaceBackground);
                GpuDraw.FillInteractiveSurface(gpu, clear, 5f, theme, false, clearHt);
                GpuDraw.DrawRoundedRect(gpu, clear, 5f, theme.Border);
                GpuDraw.DrawText(gpu, cache, "Clear", new GpuRect(clear.X + 14, clear.Y + 6, 44, 18), theme.TextSecondary, 12f);
                _clickTargets.Add((clear, () => vm.Preferences.WallpaperPath = string.Empty));
            });

            // 7. Graph view style (Topographical / Constellation / Tree)
            DrawRow("Graph view style", "Visual theme for the physics-based graph", r =>
            {
                DrawOptionPills("settings.graph", r.X + r.Width - 278f, r.Y + 8f,
                    [("Topographical", "Topo", 78f), ("Constellation", "Constellation", 98f), ("Tree", "Tree", 78f)],
                    vm.Preferences.GraphViewStyle, true, id => vm.Preferences.GraphViewStyle = id);
            });

            void DrawSliderRow(string title, string desc, float value, Action<GpuRect> onTrackRect, Action onStartDrag)
            {
                DrawRow(title, desc, r =>
                {
                    float trackW = 160f;
                    float trackH = 6f;
                    float trackX = r.X + r.Width - trackW - 48f;
                    float trackY = r.Y + 21f;
                    var trackRect = new GpuRect(trackX, trackY, trackW, trackH);
                    var hitRect = new GpuRect(trackX - 8f, r.Y + 8f, trackW + 16f, 32f);
                    onTrackRect(trackRect);

                    var clamped = Math.Clamp(value, 0f, 1f);
                    GpuDraw.FillRoundedRect(gpu, trackRect, 3f, theme.SurfaceBackground);
                    GpuDraw.DrawRoundedRect(gpu, trackRect, 3f, theme.Border);
                    if (clamped > 0f)
                        GpuDraw.FillRoundedRect(gpu, new GpuRect(trackX, trackY, trackW * clamped, trackH), 3f, theme.GetAccentColor());

                    float thumbX = trackX + trackW * clamped;
                    var thumbRect = new GpuRect(thumbX - 7f, trackY - 4f, 14f, 14f);
                    GpuDraw.FillRoundedRect(gpu, thumbRect, 7f, theme.GetAccentColor());
                    GpuDraw.DrawRoundedRect(gpu, thumbRect, 7f, theme.Border);

                    GpuDraw.DrawText(gpu, cache, $"{(int)MathF.Round(clamped * 100f)}%",
                        new GpuRect(trackX + trackW + 10f, r.Y + 14f, 40f, 20f), theme.TextSecondary, 12f);

                    _clickTargets.Add((hitRect, onStartDrag));
                });
            }

            // 8. Page surface opacity slider
            DrawSliderRow("Page surface opacity", "Transparency of page surface backgrounds",
                vm.Preferences.PageSurfaceOpacity,
                rect => _opacitySliderRect = rect,
                () =>
                {
                    _draggingSlider = 1;
                    UpdateSliderFromX(vm, _hoverX);
                });

            // 9. Background grain slider
            DrawSliderRow("Background grain", "Film grain texture over background gradients",
                vm.Preferences.BackgroundGrain,
                rect => _grainSliderRect = rect,
                () =>
                {
                    _draggingSlider = 2;
                    UpdateSliderFromX(vm, _hoverX);
                });
            if (isSearching) y += appH + 16f;
            else y += 548f;
            }
        }
        if (_settingsSection == "Providers" || isSearching)
        {
            var allProviders = new (string Id, string Name, string Desc, string Icon)[]
            {
                ("google", "Google", "Gemini models for fast, structured responses", "ic_fluent_sparkle_16_regular.svg"),
                ("openrouter", "OpenRouter", "Access all supported models from one provider", "ic_fluent_flow_16_regular.svg")
            };

            if (MatchesSearch("Providers", "Connect and manage model providers OpenRouter Google API key"))
            {
                GpuDraw.DrawText(gpu, cache, "Connected providers", new GpuRect(contentX, y, contentW, 20f), theme.TextPrimary, 13f, bold: true);
                y += 28f;

                var connected = allProviders.Where(p => vm.Harness.IsProviderConnected(p.Id)).ToList();
                if (connected.Count == 0)
                {
                    var emptyCard = new GpuRect(contentX, y, contentW, 50f);
                    GpuDraw.FillNeumorphicRaised(gpu, emptyCard, 8f, theme, theme.TabActiveBackground, meshOpacity: 0.35f);
                    GpuDraw.DrawRoundedRect(gpu, emptyCard, 8f, theme.Border);
                    GpuDraw.DrawText(gpu, cache, "No connected providers", new GpuRect(emptyCard.X + 16f, emptyCard.Y + 15f, emptyCard.Width - 32f, 20f), theme.TextMuted, 12.5f);
                    y += 68f;
                }
                else
                {
                    float rowH = 52f;
                    var connCard = new GpuRect(contentX, y, contentW, connected.Count * rowH);
                    GpuDraw.FillNeumorphicRaised(gpu, connCard, 8f, theme, theme.TabActiveBackground, meshOpacity: 0.35f);
                    GpuDraw.DrawRoundedRect(gpu, connCard, 8f, theme.Border);

                    for (int i = 0; i < connected.Count; i++)
                    {
                        var (pid, pname, _, picon) = connected[i];
                        var ry = y + i * rowH;
                        if (i > 0)
                            GpuDraw.DrawLine(gpu, contentX + 16f, ry, contentX + contentW - 16f, ry, theme.Border);

                        icons.DrawIcon(picon, contentX + 16f, ry + 18f, 16f, theme.Accent);
                        GpuDraw.DrawText(gpu, cache, pname, new GpuRect(contentX + 42f, ry + 16f, 120f, 20f), theme.TextPrimary, 13f, bold: true);

                        var badgeRect = new GpuRect(contentX + 42f + Math.Min(110f, pname.Length * 8.5f + 12f), ry + 16f, 54f, 20f);
                        GpuDraw.FillRoundedRect(gpu, badgeRect, 4f, theme.HoverBackground);
                        GpuDraw.DrawRoundedRect(gpu, badgeRect, 4f, theme.Border, 1f);
                        GpuDraw.DrawText(gpu, cache, "API key", new GpuRect(badgeRect.X + 8f, badgeRect.Y + 2f, 44f, 16f), theme.TextSecondary, 10.5f);

                        GpuDraw.DrawText(gpu, cache, pname, new GpuRect(contentX + contentW - 140f, ry + 16f, 84f, 20f), theme.TextSecondary, 12f);

                        var moreBtn = new GpuRect(contentX + contentW - 44f, ry + 12f, 28f, 28f);
                        var moreHt = Program.Motion.Damp($"settings.prov.more.{pid}", moreBtn.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
                        GpuDraw.FillInteractiveSurface(gpu, moreBtn, 6f, theme, _providerMenuOpen == pid, moreHt);
                        GpuDraw.DrawText(gpu, cache, "•••", new GpuRect(moreBtn.X + 5f, moreBtn.Y + 5f, 22f, 18f), theme.TextSecondary, 11f);
                        var capPid = pid;
                        _clickTargets.Add((moreBtn, () =>
                        {
                            _providerMenuOpen = _providerMenuOpen == capPid ? null : capPid;
                            _providerMenuRect = new GpuRect(moreBtn.X - 122f, moreBtn.Y + moreBtn.Height + 4f, 150f, 66f);
                        }));
                    }
                    y += connected.Count * rowH + 18f;
                }

                GpuDraw.DrawText(gpu, cache, "Popular providers", new GpuRect(contentX, y, contentW, 20f), theme.TextPrimary, 13f, bold: true);
                y += 28f;

                var popular = allProviders.Where(p => !vm.Harness.IsProviderConnected(p.Id)).ToList();
                if (popular.Count == 0)
                {
                    var allDoneCard = new GpuRect(contentX, y, contentW, 50f);
                    GpuDraw.FillNeumorphicRaised(gpu, allDoneCard, 8f, theme, theme.TabActiveBackground, meshOpacity: 0.35f);
                    GpuDraw.DrawRoundedRect(gpu, allDoneCard, 8f, theme.Border);
                    GpuDraw.DrawText(gpu, cache, "All available providers are connected", new GpuRect(allDoneCard.X + 16f, allDoneCard.Y + 15f, allDoneCard.Width - 32f, 20f), theme.TextMuted, 12.5f);
                    y += 66f;
                }
                else
                {
                    float rowH = 66f;
                    var popCard = new GpuRect(contentX, y, contentW, popular.Count * rowH);
                    GpuDraw.FillNeumorphicRaised(gpu, popCard, 8f, theme, theme.TabActiveBackground, meshOpacity: 0.35f);
                    GpuDraw.DrawRoundedRect(gpu, popCard, 8f, theme.Border);

                    for (int i = 0; i < popular.Count; i++)
                    {
                        var (pid, pname, pdesc, picon) = popular[i];
                        var ry = y + i * rowH;
                        if (i > 0)
                            GpuDraw.DrawLine(gpu, contentX + 16f, ry, contentX + contentW - 16f, ry, theme.Border);

                        icons.DrawIcon(picon, contentX + 16f, ry + 15f, 16f, theme.TextPrimary);
                        GpuDraw.DrawText(gpu, cache, pname, new GpuRect(contentX + 42f, ry + 12f, 240f, 20f), theme.TextPrimary, 13f, bold: true);
                        GpuDraw.DrawText(gpu, cache, pdesc, new GpuRect(contentX + 42f, ry + 34f, contentW - 160f, 18f), theme.TextSecondary, 11.5f);

                        var connBtn = new GpuRect(contentX + contentW - 108f, ry + 18f, 92f, 30f);
                        var connHt = Program.Motion.Damp($"settings.prov.conn.{pid}", connBtn.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
                        GpuDraw.FillRoundedRect(gpu, connBtn, 6f, theme.SurfaceBackground);
                        GpuDraw.FillInteractiveSurface(gpu, connBtn, 6f, theme, false, connHt);
                        GpuDraw.DrawRoundedRect(gpu, connBtn, 6f, theme.Border);
                        GpuDraw.DrawText(gpu, cache, "+  Connect", new GpuRect(connBtn.X + 13f, connBtn.Y + 6f, 76f, 18f), theme.TextPrimary, 12f, bold: true);
                        var capPid = pid;
                        _clickTargets.Add((connBtn, () =>
                        {
                            _connectProviderModal = capPid;
                            _connectProviderKeyVisible = false;
                            vm.Harness.ApiKeyInput = string.Empty;
                            vm.Harness.FocusField("api_key");
                            _providerMenuOpen = null;
                        }));
                    }
                    y += popular.Count * rowH + 18f;
                }
            }
        }
        if (_settingsSection == "Models" || isSearching)
        {
            if (MatchesSearch("Models", "Choose which models appear in model picker OpenRouter Google"))
            {
                var mSearchBox = new GpuRect(contentX, y, contentW, 34f);
                GpuDraw.FillNeumorphicRaised(gpu, mSearchBox, 8f, theme, theme.TabActiveBackground, meshOpacity: 0.35f);
                GpuDraw.DrawRoundedRect(gpu, mSearchBox, 8f, _activeSettingsField == "ModelsSearch" ? theme.Accent : theme.Border);
                GpuDraw.DrawText(gpu, cache, "⌕", new GpuRect(mSearchBox.X + 12f, mSearchBox.Y + 7f, 16f, 20f), theme.TextMuted, 14f);
                GpuDraw.DrawText(gpu, cache, _modelsSearch.Length == 0 ? "Search models" : _modelsSearch,
                    new GpuRect(mSearchBox.X + 32f, mSearchBox.Y + 8f, mSearchBox.Width - 44f, 18f),
                    _modelsSearch.Length == 0 ? theme.TextMuted : theme.TextPrimary, 12.5f);
                _clickTargets.Add((mSearchBox, () => _activeSettingsField = "ModelsSearch"));
                y += 48f;

                var modelProviders = new (string Id, string Name, string Icon)[]
                {
                    ("openrouter", "OpenRouter", "ic_fluent_flow_16_regular.svg"),
                    ("google", "Google", "ic_fluent_sparkle_16_regular.svg")
                };

                bool anyConnected = false;
                foreach (var (pid, pname, picon) in modelProviders)
                {
                    if (!vm.Harness.IsProviderConnected(pid)) continue;
                    anyConnected = true;

                    bool expanded = _expandedModelProviders.Contains(pid);
                    var hdrW = Math.Min(contentW, 180f);
                    var hdrRect = new GpuRect(contentX, y, hdrW, 28f);
                    var hdrHt = Program.Motion.Damp($"settings.models.hdr.{pid}", hdrRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
                    GpuDraw.FillInteractiveSurface(gpu, hdrRect, 6f, theme, expanded, hdrHt, drawBorder: expanded);
                    GpuDraw.DrawText(gpu, cache, expanded ? "⌄" : "›", new GpuRect(hdrRect.X + 8f, hdrRect.Y + (expanded ? 2f : 4f), 14f, 18f), theme.TextSecondary, 13f);
                    icons.DrawIcon(picon, hdrRect.X + 24f, hdrRect.Y + 6f, 15f, theme.Accent);
                    GpuDraw.DrawText(gpu, cache, pname, new GpuRect(hdrRect.X + 46f, hdrRect.Y + 5f, hdrRect.Width - 52f, 18f), theme.TextPrimary, 12.5f, bold: true);
                    var capPid = pid;
                    _clickTargets.Add((hdrRect, () =>
                    {
                        if (!_expandedModelProviders.Add(capPid))
                            _expandedModelProviders.Remove(capPid);
                    }));

                    var refreshBtn = new GpuRect(contentX + contentW - 76f, y + 2f, 76f, 24f);
                    var refHt = Program.Motion.Damp($"settings.models.ref.{pid}", refreshBtn.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
                    GpuDraw.FillInteractiveSurface(gpu, refreshBtn, 6f, theme, false, refHt);
                    GpuDraw.DrawRoundedRect(gpu, refreshBtn, 6f, theme.Border, 1f);
                    GpuDraw.DrawText(gpu, cache, vm.Harness.IsProviderLoading(pid) ? "Syncing…" : "↻ Refresh",
                        new GpuRect(refreshBtn.X + 9f, refreshBtn.Y + 4f, 62f, 16f), theme.TextSecondary, 11f);
                    _clickTargets.Add((refreshBtn, () => vm.Harness.FetchModels(capPid)));
                    y += 34f;

                    if (!expanded) continue;

                    if (vm.Harness.IsProviderLoading(pid))
                    {
                        var loadCard = new GpuRect(contentX, y, contentW, 44f);
                        GpuDraw.FillNeumorphicRaised(gpu, loadCard, 8f, theme, theme.TabActiveBackground, meshOpacity: 0.3f);
                        GpuDraw.DrawRoundedRect(gpu, loadCard, 8f, theme.Border);
                        GpuDraw.DrawText(gpu, cache, $"Loading {pname} models...", new GpuRect(loadCard.X + 14f, loadCard.Y + 12f, loadCard.Width - 28f, 20f), theme.TextMuted, 12f);
                        y += 56f;
                        continue;
                    }

                    var err = vm.Harness.GetProviderError(pid);
                    var allModels = vm.Harness.GetProviderModels(pid);
                    if (!string.IsNullOrWhiteSpace(err) && allModels.Count == 0)
                    {
                        var errCard = new GpuRect(contentX, y, contentW, 48f);
                        GpuDraw.FillRoundedRect(gpu, errCard, 8f, new GpuColor(0.94f, 0.27f, 0.27f, 0.12f));
                        GpuDraw.DrawRoundedRect(gpu, errCard, 8f, GpuColor.FromHex(0xEF4444), 1f);
                        GpuDraw.DrawTextFadeRight(gpu, cache, err, new GpuRect(errCard.X + 14f, errCard.Y + 14f, errCard.Width - 104f, 20f), theme.TextPrimary, 12f);
                        var retryBtn = new GpuRect(errCard.X + errCard.Width - 78f, errCard.Y + 10f, 66f, 28f);
                        GpuDraw.FillRoundedRect(gpu, retryBtn, 6f, theme.HoverBackground);
                        GpuDraw.DrawRoundedRect(gpu, retryBtn, 6f, theme.Border);
                        GpuDraw.DrawText(gpu, cache, "Retry", new GpuRect(retryBtn.X + 17f, retryBtn.Y + 5f, 40f, 18f), theme.TextPrimary, 11.5f);
                        _clickTargets.Add((retryBtn, () => vm.Harness.FetchModels(capPid)));
                        y += 60f;
                        continue;
                    }

                    var query = _modelsSearch.Trim();
                    var filtered = string.IsNullOrEmpty(query)
                        ? allModels
                        : allModels.Where(m =>
                            m.Name.Contains(query, StringComparison.OrdinalIgnoreCase) ||
                            m.Id.Contains(query, StringComparison.OrdinalIgnoreCase)).ToList();

                    if (filtered.Count == 0)
                    {
                        var emptyCard = new GpuRect(contentX, y, contentW, 44f);
                        GpuDraw.FillNeumorphicRaised(gpu, emptyCard, 8f, theme, theme.TabActiveBackground, meshOpacity: 0.3f);
                        GpuDraw.DrawRoundedRect(gpu, emptyCard, 8f, theme.Border);
                        GpuDraw.DrawText(gpu, cache, "No matching models", new GpuRect(emptyCard.X + 14f, emptyCard.Y + 12f, emptyCard.Width - 28f, 20f), theme.TextMuted, 12f);
                        y += 56f;
                        continue;
                    }

                    const float mRowH = 40f;
                    var listCard = new GpuRect(contentX, y, contentW, filtered.Count * mRowH);
                    GpuDraw.FillNeumorphicRaised(gpu, listCard, 8f, theme, theme.TabActiveBackground, meshOpacity: 0.35f);
                    GpuDraw.DrawRoundedRect(gpu, listCard, 8f, theme.Border);

                    for (int i = 0; i < filtered.Count; i++)
                    {
                        var ry = y + i * mRowH;
                        if (ry + mRowH < contentViewport.Y || ry > contentViewport.Y + contentViewport.Height)
                            continue;
                        var m = filtered[i];
                        if (i > 0)
                            GpuDraw.DrawLine(gpu, contentX + 14f, ry, contentX + contentW - 14f, ry, theme.Border);

                        GpuDraw.DrawTextFadeRight(gpu, cache, m.Name, new GpuRect(contentX + 16f, ry + 11f, contentW - 86f, 18f), theme.TextPrimary, 12.5f);

                        var swRect = new GpuRect(contentX + contentW - 54f, ry + 10f, 38f, 20f);
                        GpuDraw.FillRoundedRect(gpu, swRect, 10f, m.Enabled ? theme.Accent : theme.SurfaceBackground);
                        if (m.Enabled)
                            GpuDraw.FillMeshOverlay(gpu, swRect, theme, 0.35f, 10f);
                        else
                            GpuDraw.DrawRoundedRect(gpu, swRect, 10f, theme.Border, 1f);
                        float knobX = m.Enabled ? swRect.X + swRect.Width - 18f : swRect.X + 2f;
                        GpuDraw.FillRoundedRect(gpu, new GpuRect(knobX, swRect.Y + 2f, 16f, 16f), 8f, GpuColor.FromHex(0xFFFFFF));

                        var capMid = m.Id;
                        _clickTargets.Add((swRect, () => vm.Harness.ToggleModelEnabled(capPid, capMid)));
                    }
                    y += filtered.Count * mRowH + 18f;
                }

                if (!anyConnected)
                {
                    var noProvCard = new GpuRect(contentX, y, contentW, 74f);
                    GpuDraw.FillNeumorphicRaised(gpu, noProvCard, 8f, theme, theme.TabActiveBackground, meshOpacity: 0.35f);
                    GpuDraw.DrawRoundedRect(gpu, noProvCard, 8f, theme.Border);
                    GpuDraw.DrawText(gpu, cache, "No providers connected. Connect a provider first.",
                        new GpuRect(noProvCard.X + 16f, noProvCard.Y + 14f, contentW - 140f, 20f), theme.TextSecondary, 12.5f);
                    GpuDraw.DrawText(gpu, cache, "Once connected, your supported models will appear here.",
                        new GpuRect(noProvCard.X + 16f, noProvCard.Y + 38f, contentW - 140f, 18f), theme.TextMuted, 11.5f);
                    var goBtn = new GpuRect(noProvCard.X + noProvCard.Width - 116f, noProvCard.Y + 22f, 100f, 30f);
                    GpuDraw.FillRoundedRect(gpu, goBtn, 6f, theme.Accent);
                    GpuDraw.DrawText(gpu, cache, "Providers", new GpuRect(goBtn.X + 20f, goBtn.Y + 6f, 70f, 18f), GpuColor.FromHex(0xFFFFFF), 12f, bold: true);
                    _clickTargets.Add((goBtn, () => { _settingsSection = "Providers"; _settingsScrollTarget = 0f; }));
                    y += 88f;
                }
            }
        }
        if (_settingsSection == "Data" || isSearching)
        {
            const float dataCardH = 452f;
            var cardRect = new GpuRect(contentX, y, contentW, dataCardH);
            GpuDraw.FillRoundedRect(gpu, cardRect, 8f, theme.TabActiveBackground);
            GpuDraw.DrawRoundedRect(gpu, cardRect, 8f, theme.Border);

            float by = cardRect.Y + 14f;
            void DataRow(string label, string desc, string button, Func<bool> onClick)
            {
                GpuDraw.DrawText(gpu, cache, label, new GpuRect(cardRect.X + 16f, by + 2f, 240f, 18f), theme.TextPrimary, 12.5f, bold: true);
                GpuDraw.DrawText(gpu, cache, desc, new GpuRect(cardRect.X + 16f, by + 22f, 360f, 16f), theme.TextMuted, 11f);
                var btn = new GpuRect(cardRect.X + cardRect.Width - 150f, by + 4f, 134f, 28f);
                GpuDraw.FillRoundedRect(gpu, btn, 6f, theme.HoverBackground);
                GpuDraw.DrawText(gpu, cache, button, new GpuRect(btn.X + 10f, btn.Y + 6f, btn.Width - 16f, 16f), theme.TextPrimary, 11.5f, bold: true);
                _clickTargets.Add((btn, () => onClick()));
                by += 52f;
            }

            DataRow("Export page (HTML)", "Active page as a styled HTML file", "Export\u2026", () => vm.ExportActiveDocument("html"));
            DataRow("Export page (PDF)", "Active page as a printable PDF", "Export\u2026", () => vm.ExportActiveDocument("pdf"));
            DataRow("Export page (DOCX)", "Active page as a Word document", "Export\u2026", () => vm.ExportActiveDocument("docx"));
            DataRow("Import Notion export", "Notion HTML export (.zip) with attachments", "Import\u2026", () => vm.ImportNotionZip());
            DataRow("Import CSV to grid", "Spreadsheet (.csv) becomes a new grid", "Import\u2026", () => vm.ImportCsvFile());
            DataRow("Import Obsidian vault", "Folder of Markdown files", "Import\u2026", () => vm.ImportObsidianVault());
            DataRow("Import Evernote", "Export file (.enex) with attachments", "Import\u2026", () => vm.ImportEnex());
            DataRow("Trash", $"{Templnote.Core.TrashStore.List().Count} deleted items", "Open trash", () => { _trashOpen = true; return true; });
            y += dataCardH + 16f;
        }
        if (_settingsSection == "Developer" || isSearching)
        {
            if (MatchesSearch("Block Border Highlight", "Display visual debug borders around editor blocks"))
            {
                var cardRect = new GpuRect(contentX, y, contentW, 76f);
                GpuDraw.FillRoundedRect(gpu, cardRect, 8f, theme.TabActiveBackground);
                GpuDraw.DrawRoundedRect(gpu, cardRect, 8f, theme.Border);

                var rowRect = new GpuRect(contentX + 16, y + 14, contentW - 32, 48f);
                GpuDraw.DrawText(gpu, cache, "Block Border Highlight", new GpuRect(rowRect.X, rowRect.Y + 4, 280, 20), theme.TextPrimary, 13f, bold: true);
                GpuDraw.DrawText(gpu, cache, "Display visual debug borders around editor blocks", new GpuRect(rowRect.X, rowRect.Y + 24, 360, 18), theme.TextSecondary, 11.5f);

                var toggle = new GpuRect(rowRect.X + rowRect.Width - 64, rowRect.Y + 10, 64, 28);
                DrawToggleButton("settings.dev.borders", toggle, vm.Preferences.ShowBlockDebugBorders,
                    () => vm.Preferences.ShowBlockDebugBorders = !vm.Preferences.ShowBlockDebugBorders);
                y += 76f;
            }
        }
        _settingsMaxScrollY = Math.Max(0f, (y - startY) + 32f - contentViewport.Height);
        }
        finally
        {
            GpuDraw.PopClip(gpu);
        }

        RenderFontPopup(gpu, cache, vm, theme);

        if (_providerMenuOpen is not null)
        {
            var menu = _providerMenuRect;
            GpuDraw.FillRoundedRect(gpu, menu, 8f, theme.SurfaceBackground with { A = 1f });
            GpuDraw.FillNeumorphicRaised(gpu, menu, 8f, theme, theme.TabActiveBackground with { A = 1f }, meshOpacity: 0.45f);
            GpuDraw.DrawRoundedRect(gpu, menu, 8f, theme.Border, 1.25f);
            var capProv = _providerMenuOpen;

            var updRect = new GpuRect(menu.X + 6f, menu.Y + 6f, menu.Width - 12f, 26f);
            var updHt = Program.Motion.Damp("prov.menu.upd", updRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
            GpuDraw.FillInteractiveSurface(gpu, updRect, 5f, theme, false, updHt);
            GpuDraw.DrawText(gpu, cache, "Update API key", new GpuRect(updRect.X + 10f, updRect.Y + 5f, updRect.Width - 20f, 16f), theme.TextPrimary, 12f);
            _clickTargets.Add((updRect, () =>
            {
                _connectProviderModal = capProv;
                _connectProviderKeyVisible = false;
                vm.Harness.ApiKeyInput = string.Empty;
                vm.Harness.FocusField("api_key");
                _providerMenuOpen = null;
            }));

            var disRect = new GpuRect(menu.X + 6f, menu.Y + 34f, menu.Width - 12f, 26f);
            var disHt = Program.Motion.Damp("prov.menu.dis", disRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
            GpuDraw.FillInteractiveSurface(gpu, disRect, 5f, theme, false, disHt);
            GpuDraw.DrawText(gpu, cache, "Disconnect", new GpuRect(disRect.X + 10f, disRect.Y + 5f, disRect.Width - 20f, 16f), GpuColor.FromHex(0xEF4444), 12f);
            _clickTargets.Add((disRect, () =>
            {
                vm.Harness.DisconnectProvider(capProv);
                _providerMenuOpen = null;
            }));
        }
    }

    private float _settingsScrollTarget;
    private float _settingsMaxScrollY;

    // Settings font dropdown popup (mirrors the AI model picker pattern):
    // filter box + wrapped, own-font rows with keyboard focus and autoscroll.
    private const float FontPopupWidth = 300f;
    private const float FontPopupTextWidth = 252f;
    private const float FontPopupItemFontSize = 12.5f;
    private const float FontPopupMaxListHeight = 264f;

    private sealed record FontPopupRow(string Label, string? StoreValue, string RenderFont, bool IsHeader);

    private string? _fontPopupField;
    private GpuRect _fontPopupRect;
    private GpuRect _fontAnchorRect;
    private GpuRect _fontListViewportRect;
    private GpuRect _fontPopupThumbRect;
    private float _fontThumbHeight;
    private bool _fontScrollDragging;
    private float _fontScrollDragOffsetY;
    private string _fontSearch = string.Empty;
    private int _fontSelectedIndex;
    private float _fontScrollY;
    private float _fontListHeight;
    private float _fontMaxScroll;
    private float _fontTotalHeight;
    private bool _fontRowsDirty;
    private bool _fontScrollToSelectionPending;
    private readonly List<FontPopupRow> _fontRows = new();
    private readonly List<(float Y, float H)> _fontRowBounds = new();
    private readonly List<int> _fontSelectableRowIndices = new();

    private GpuRect _opacitySliderRect;
    private GpuRect _grainSliderRect;
    private int _draggingSlider; // 0 = none, 1 = opacity, 2 = grain
    private GpuRect _explorerSidebarRect;
    private GpuRect _explorerSplitDividerRect;
    private bool _draggingExplorerSplit;
    private GpuRect _aiSessionsRect;
    private float _aiSessionsScrollY;
    private float _aiSessionsMaxScroll;
    private GpuRect _explorerTopRect;
    private float _explorerScrollY;
    private float _explorerScrollTarget;
    private float _explorerMaxScroll;
    private bool _explorerScrollDragging;
    private float _explorerScrollDragOffsetY;
    private float _explorerThumbHeight;
    private GpuRect _explorerScrollThumbRect;
    private bool _explorerFocused;
    private string? _explorerSelectedPath;
    private ExplorerItem? _explorerRenamingItem;
    private int _explorerRenameCaret;
    private bool _explorerRenameSelectAll;
    private GpuRect _explorerRenameRect;
    private GpuRect _explorerRenameRowRect;
    private bool _aiContextMenuOpen;
    private GpuRect _aiContextMenuRect;
    private string? _previewImagePath;
    private GpuRect _previewImageModalRect;
    private GpuRect _versionHistoryModalRect;
    private bool _aiChatAutoScroll = true;

    private static string FontSizeLabel(float pt) => $"{(int)Math.Round(pt)}";

    private static string FontFieldDefaultName(string field) => field switch
    {
        "EditorFont" => Preferences.SerifFontDefault,
        "CodeFont" => Preferences.CodeFontDefault,
        _ => Preferences.SystemDefaultFontFamily
    };

    private static string FontFieldStored(MainViewModel vm, string field) => field switch
    {
        "UiFont" => vm.Preferences.SansFont,
        "EditorFont" => vm.Preferences.SerifFont,
        _ => vm.Preferences.CodeFont
    };

    private static string FontFieldEffective(MainViewModel vm, string field) => field switch
    {
        "EditorFont" => vm.Preferences.ResolveFontFamily("Serif"),
        "CodeFont" => vm.Preferences.ResolveCodeFont(),
        _ => vm.Preferences.ResolveFontFamily("Sans")
    };

    private void CloseFontPopup()
    {
        _fontPopupField = null;
        _fontScrollDragging = false;
    }

    private bool IsCurrentFontRow(MainViewModel vm, string field, FontPopupRow row)
    {
        if (field is "UiFontSize" or "EditorFontSize")
        {
            int currentPt = (int)Math.Round(field == "UiFontSize" ? vm.Preferences.UiFontSize : vm.Preferences.EditorFontSize);
            return row.StoreValue is not null
                   && int.TryParse(row.StoreValue, out var pt)
                   && pt == currentPt;
        }
        var stored = FontFieldStored(vm, field);
        if (row.StoreValue is null)
            return string.IsNullOrWhiteSpace(stored);
        return !string.IsNullOrWhiteSpace(stored)
            && string.Equals(row.StoreValue, FontFieldEffective(vm, field), StringComparison.OrdinalIgnoreCase);
    }

    private int FindCurrentFontSelectableIndex(MainViewModel vm)
    {
        var field = _fontPopupField ?? "UiFont";
        for (int i = 0; i < _fontSelectableRowIndices.Count; i++)
        {
            if (IsCurrentFontRow(vm, field, _fontRows[_fontSelectableRowIndices[i]]))
                return i;
        }
        return 0;
    }

    private void BuildFontPopupRows(MainViewModel vm, GpuDevice gpu, TextLayoutCache cache)
    {
        _fontRows.Clear();
        _fontSelectableRowIndices.Clear();
        _fontRowBounds.Clear();
        var field = _fontPopupField ?? "UiFont";
        var q = _fontSearch.Trim();
        bool filtering = q.Length > 0;
        var defaultName = FontFieldDefaultName(field);

        bool Matches(string name) => !filtering || name.Contains(q, StringComparison.OrdinalIgnoreCase);

        void AddRow(string label, string? storeValue, string renderFont, bool isHeader)
        {
            if (!isHeader) _fontSelectableRowIndices.Add(_fontRows.Count);
            _fontRows.Add(new FontPopupRow(label, storeValue, renderFont, isHeader));
        }

        if (field is "UiFontSize" or "EditorFontSize")
        {
            var sizeRenderFont = FontFieldEffective(vm, field == "UiFontSize" ? "UiFont" : "EditorFont");
            var sizes = new List<int> { 8, 9, 10, 11, 12, 14, 16, 18, 20, 24, 28 };
            int currentPt = (int)Math.Round(field == "UiFontSize" ? vm.Preferences.UiFontSize : vm.Preferences.EditorFontSize);
            if (!sizes.Contains(currentPt))
            {
                int insertAt = sizes.FindIndex(s => s > currentPt);
                if (insertAt < 0) sizes.Add(currentPt); else sizes.Insert(insertAt, currentPt);
            }
            foreach (var pt in sizes)
            {
                var label = pt.ToString();
                if (!filtering || label.Contains(q, StringComparison.OrdinalIgnoreCase))
                    AddRow(label, pt.ToString(), sizeRenderFont, false);
            }
        }
        else
        {
        if (Matches(defaultName))
            AddRow(defaultName + " (default)", null, defaultName, false);

        if (!filtering && vm.Preferences.RecentFonts.Count > 0)
        {
            AddRow("Recent", null, defaultName, true);
            foreach (var recent in vm.Preferences.RecentFonts)
                AddRow(recent, recent, recent, false);
        }

        if (!filtering)
            AddRow("All fonts", null, defaultName, true);
        foreach (var family in gpu.FontFamilies)
        {
            if (Matches(family))
                AddRow(family, family, family, false);
        }
        }

        // Measure wrapped row heights once per build (uncached layouts; the
        // cached layouts are only created for rows actually drawn).
        float y = 0f;
        foreach (var row in _fontRows)
        {
            float h;
            if (row.IsHeader)
            {
                h = 20f;
            }
            else
            {
                var fmt = cache.GetFormat(row.RenderFont, FontPopupItemFontSize);
                var layout = cache.CreateLayout(row.Label, fmt, FontPopupTextWidth);
                h = DWriteCom.GetMetrics(layout, out var m) >= 0
                    ? Math.Clamp(m.Height + 10f, 26f, 72f)
                    : 26f;
                DWriteCom.Release(layout);
            }
            _fontRowBounds.Add((y, h));
            y += h;
        }
        _fontTotalHeight = y;
    }

    private void EnsureFontSelectionVisible()
    {
        if (_fontSelectableRowIndices.Count == 0
            || _fontSelectedIndex < 0
            || _fontSelectedIndex >= _fontSelectableRowIndices.Count)
            return;
        var rowIdx = _fontSelectableRowIndices[_fontSelectedIndex];
        if (rowIdx >= _fontRowBounds.Count) return;
        var (ry, rh) = _fontRowBounds[rowIdx];
        if (ry < _fontScrollY)
            _fontScrollY = ry;
        else if (ry + rh > _fontScrollY + _fontListHeight)
            _fontScrollY = Math.Max(0f, ry + rh - _fontListHeight);
        _fontScrollY = Math.Clamp(_fontScrollY, 0f, _fontMaxScroll);
    }

    private int FontSelectableIndexAt(float x, float y)
    {
        if (!_fontListViewportRect.Contains(x, y)) return -1;
        float contentY = y - _fontListViewportRect.Y + _fontScrollY;
        for (int i = 0; i < _fontSelectableRowIndices.Count; i++)
        {
            var (ry, rh) = _fontRowBounds[_fontSelectableRowIndices[i]];
            if (contentY >= ry && contentY < ry + rh) return i;
        }
        return -1;
    }

    private void SelectFontPopupRow(MainViewModel vm, FontPopupRow row)
    {
        if (row.IsHeader || _fontPopupField is null) return;
        if (_fontPopupField is "UiFontSize" or "EditorFontSize")
        {
            if (row.StoreValue is not null && int.TryParse(row.StoreValue, out var pt))
            {
                if (_fontPopupField == "UiFontSize") vm.Preferences.UiFontSize = pt;
                else vm.Preferences.EditorFontSize = pt;
            }
            CloseFontPopup();
            return;
        }
        var value = row.StoreValue;
        switch (_fontPopupField)
        {
            case "UiFont": vm.Preferences.SansFont = value ?? string.Empty; break;
            case "EditorFont": vm.Preferences.SerifFont = value ?? string.Empty; break;
            default: vm.Preferences.CodeFont = value ?? string.Empty; break;
        }
        if (value is not null)
            vm.Preferences.AddRecentFont(value);
        CloseFontPopup();
    }

    private void RenderFontPopup(GpuDevice gpu, TextLayoutCache cache, MainViewModel vm, ThemePalette theme)
    {
        var field = _fontPopupField;
        if (field is null) return;

        if (_fontRowsDirty)
        {
            BuildFontPopupRows(vm, gpu, cache);
            _fontSelectedIndex = FindCurrentFontSelectableIndex(vm);
            _fontScrollToSelectionPending = true;
            _fontRowsDirty = false;
        }

        float listH = _fontRows.Count == 0 ? 36f : Math.Min(FontPopupMaxListHeight, Math.Max(48f, _fontTotalHeight));
        _fontListHeight = listH;
        _fontMaxScroll = Math.Max(0f, _fontTotalHeight - listH);
        _fontScrollY = Math.Clamp(_fontScrollY, 0f, _fontMaxScroll);
        if (_fontScrollToSelectionPending)
        {
            EnsureFontSelectionVisible();
            _fontScrollToSelectionPending = false;
        }

        float windowW = gpu.LogicalWidth;
        float windowH = gpu.LogicalHeight;
        float popupW = Math.Min(FontPopupWidth, Math.Max(180f, windowW - 16f));
        float popupH = 44f + listH + 12f;
        float px = Math.Clamp(_fontAnchorRect.X + _fontAnchorRect.Width - popupW, 8f, Math.Max(8f, windowW - popupW - 8f));
        float py = _fontAnchorRect.Y + _fontAnchorRect.Height + 6f;
        if (py + popupH > windowH - 8f) py = _fontAnchorRect.Y - popupH - 6f;
        py = Math.Clamp(py, 40f, Math.Max(40f, windowH - popupH - 8f));
        var popupRect = new GpuRect(px, py, popupW, popupH);
        _fontPopupRect = popupRect;

        GpuDraw.FillRoundedRect(gpu, popupRect, 10f, theme.SurfaceBackground with { A = 1f });
        GpuDraw.FillNeumorphicRaised(gpu, popupRect, 10f, theme, theme.TabActiveBackground with { A = 1f }, meshOpacity: 0.45f);
        GpuDraw.DrawRoundedRect(gpu, popupRect, 10f, theme.Border, 1.25f);

        var searchRect = new GpuRect(popupRect.X + 8f, popupRect.Y + 8f, popupRect.Width - 16f, 28f);
        GpuDraw.FillRoundedRect(gpu, searchRect, 6f, theme.SurfaceBackground with { A = 1f });
        GpuDraw.DrawRoundedRect(gpu, searchRect, 6f, theme.Accent, 1f);
        GpuDraw.DrawText(gpu, cache, "⌕", new GpuRect(searchRect.X + 8f, searchRect.Y + 5f, 14f, 18f), theme.TextMuted, 12.5f);
        GpuDraw.DrawTextFadeRight(gpu, cache,
            _fontSearch.Length == 0 ? "Search fonts (↑↓ Enter)" : _fontSearch + "|",
            new GpuRect(searchRect.X + 24f, searchRect.Y + 6f, searchRect.Width - 32f, 16f),
            _fontSearch.Length == 0 ? theme.TextMuted : theme.TextPrimary, 11.5f);

        var listViewport = new GpuRect(popupRect.X + 4f, popupRect.Y + 44f, popupRect.Width - 8f, listH);
        _fontListViewportRect = listViewport;

        if (_fontRows.Count == 0)
        {
            GpuDraw.DrawText(gpu, cache, "No matching fonts", new GpuRect(listViewport.X + 10f, listViewport.Y + 12f, listViewport.Width - 20f, 18f), theme.TextMuted, 11.5f);
            return;
        }

        _fontSelectedIndex = _fontSelectableRowIndices.Count > 0
            ? Math.Clamp(_fontSelectedIndex, 0, _fontSelectableRowIndices.Count - 1)
            : 0;

        GpuDraw.PushClip(gpu, listViewport);
        try
        {
            float scrollW = _fontMaxScroll > 0f ? 10f : 0f;
            int selectableIdx = -1;
            for (int i = 0; i < _fontRows.Count; i++)
            {
                var row = _fontRows[i];
                var (relY, rowH) = _fontRowBounds[i];
                float drawY = listViewport.Y + relY - _fontScrollY;
                if (drawY + rowH < listViewport.Y || drawY > listViewport.Y + listViewport.Height)
                {
                    if (!row.IsHeader) selectableIdx++;
                    continue;
                }

                if (row.IsHeader)
                {
                    GpuDraw.DrawText(gpu, cache, row.Label.ToUpperInvariant(),
                        new GpuRect(listViewport.X + 10f, drawY + 4f, listViewport.Width - 20f, 14f), theme.TextMuted, 10f, bold: true);
                    continue;
                }

                selectableIdx++;
                var itemRect = new GpuRect(listViewport.X + 2f, drawY, listViewport.Width - 4f - scrollW, rowH);
                bool isCurrent = IsCurrentFontRow(vm, field, row);
                bool isFocus = selectableIdx == _fontSelectedIndex;
                var ht = Program.Motion.Damp($"settings.font.{field}.row.{selectableIdx}", itemRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
                GpuDraw.FillInteractiveSurface(gpu, itemRect, 6f, theme, isFocus || isCurrent, ht);
                if (isFocus)
                    GpuDraw.DrawRoundedRect(gpu, itemRect, 6f, theme.Accent, 1f);
                if (isCurrent)
                    GpuDraw.DrawText(gpu, cache, "✓", new GpuRect(itemRect.X + itemRect.Width - 22f, itemRect.Y + 5f, 16f, 16f), theme.Accent, 12f, bold: true);

                var layout = cache.GetOrCreateLayout(row.Label, row.RenderFont, FontPopupItemFontSize, FontPopupTextWidth, noWrap: false);
                GpuDraw.DrawLayoutFadeRight(gpu, layout,
                    new GpuRect(itemRect.X + 10f, itemRect.Y + 5f, FontPopupTextWidth, Math.Max(10f, rowH - 9f)),
                    isCurrent ? theme.Accent : theme.TextPrimary, 0f);

                var capRow = row;
                var hitRect = new GpuRect(
                    itemRect.X,
                    Math.Max(itemRect.Y, listViewport.Y),
                    itemRect.Width,
                    Math.Min(itemRect.Y + itemRect.Height, listViewport.Y + listViewport.Height) - Math.Max(itemRect.Y, listViewport.Y));
                if (hitRect.Height > 0f)
                {
                    _clickTargets.Add((hitRect, () => SelectFontPopupRow(vm, capRow)));
                }
            }
        }
        finally
        {
            GpuDraw.PopClip(gpu);
        }

        if (_fontMaxScroll > 0f)
        {
            float trackH = listViewport.Height - 4f;
            float thumbH = Math.Clamp(trackH * (listH / Math.Max(1f, _fontTotalHeight)), 20f, trackH);
            _fontThumbHeight = thumbH;
            float thumbY = listViewport.Y + 2f + (_fontScrollY / _fontMaxScroll) * (trackH - thumbH);
            _fontPopupThumbRect = new GpuRect(listViewport.X + listViewport.Width - 6f, thumbY, 4f, thumbH);
            var thumbColor = _fontPopupThumbRect.Contains(_hoverX, _hoverY) || _fontScrollDragging ? theme.Accent : theme.Border;
            GpuDraw.FillRoundedRect(gpu, _fontPopupThumbRect, 2f, thumbColor);
        }
    }

    public void OnFilesDropped(MainViewModel vm, string[] files)
    {
        if (files.Length == 0) return;
        if (!vm.Harness.IsPanelOpen) vm.Harness.OpenSidePanel();
        vm.Harness.AddAttachments(files);
    }

    private void UpdateSliderFromX(MainViewModel vm, float x)
    {
        var rect = _draggingSlider == 2 ? _grainSliderRect : _opacitySliderRect;
        if (rect.Width <= 0f) return;
        var t = Math.Clamp((x - rect.X) / rect.Width, 0f, 1f);
        if (_draggingSlider == 2)
            vm.Preferences.BackgroundGrain = t;
        else
            vm.Preferences.PageSurfaceOpacity = t;
    }

    private bool TryDispatchOverlayClick(GpuRect bounds, float x, float y)
    {
        for (var i = _clickTargets.Count - 1; i >= 0; i--)
        {
            var (rect, onClick) = _clickTargets[i];
            if (bounds.Contains(rect.X + 1f, rect.Y + 1f) && rect.Contains(x, y))
            {
                onClick();
                return true;
            }
        }
        return false;
    }

    private int FindOverlayHoveredIndex(GpuRect bounds, float x, float y)
    {
        for (var i = _clickTargets.Count - 1; i >= 0; i--)
        {
            var r = _clickTargets[i].Rect;
            if (bounds.Contains(r.X + 1f, r.Y + 1f) && r.Contains(x, y))
                return i;
        }
        return -1;
    }

    public bool OnPointerDown(MainViewModel vm, float x, float y)
    {
        if (_pageTransitionActive) return true;
        if (_previewImagePath is not null)
        {
            if (_previewImageModalRect.Contains(x, y))
                TryDispatchOverlayClick(_previewImageModalRect, x, y);
            else
                _previewImagePath = null;
            return true;
        }
        if (_versionHistoryOpen)
        {
            if (_versionHistoryModalRect.Contains(x, y))
                TryDispatchOverlayClick(_versionHistoryModalRect, x, y);
            else
                _versionHistoryOpen = false;
            return true;
        }
        if (_linksPanelOpen)
        {
            if (_linksPanelRect.Contains(x, y))
                TryDispatchOverlayClick(_linksPanelRect, x, y);
            else
                _linksPanelOpen = false;
            return true;
        }
        if (_trashOpen)
        {
            if (_trashRect.Contains(x, y))
                TryDispatchOverlayClick(_trashRect, x, y);
            else
                _trashOpen = false;
            return true;
        }
        if (_fontPopupField is not null)
        {
            if (_fontPopupRect.Contains(x, y))
            {
                if (_fontMaxScroll > 0f && _fontPopupThumbRect.Contains(x, y))
                {
                    _fontScrollDragging = true;
                    _fontScrollDragOffsetY = y - _fontPopupThumbRect.Y;
                    return true;
                }
                TryDispatchOverlayClick(_fontPopupRect, x, y);
                return true;
            }
            CloseFontPopup();
            return true;
        }
        if (_connectProviderModal is not null)
        {
            if (_connectProviderModalRect.Contains(x, y))
                TryDispatchOverlayClick(_connectProviderModalRect, x, y);
            else
            {
                _connectProviderModal = null;
                vm.Harness.ApiKeyInput = string.Empty;
            }
            return true;
        }
        if (_providerMenuOpen is not null)
        {
            if (_providerMenuRect.Contains(x, y))
                TryDispatchOverlayClick(_providerMenuRect, x, y);
            else
                _providerMenuOpen = null;
            return true;
        }
        if (_aiModelPickerOpen)
        {
            if (_aiModelPickerRect.Contains(x, y))
                TryDispatchOverlayClick(_aiModelPickerRect, x, y);
            else
                _aiModelPickerOpen = false;
            return true;
        }
        if (_aiContextMenuOpen)
        {
            if (_aiContextMenuRect.Contains(x, y))
                TryDispatchOverlayClick(_aiContextMenuRect, x, y);
            else
                _aiContextMenuOpen = false;
            return true;
        }
        if (_explorerRenamingItem is not null)
        {
            if (_explorerRenameRect.Contains(x, y) || _explorerRenameRowRect.Contains(x, y))
                return true;
            // If the edit changed the filesystem, the explorer collection is rebuilt;
            // consume this click rather than dispatching to targets captured before refresh.
            if (CommitExplorerRename(vm))
                return true;
        }
        if (_explorerMaxScroll > 0f && _explorerScrollThumbRect.Contains(x, y))
        {
            _explorerScrollDragging = true;
            _explorerScrollDragOffsetY = y - _explorerScrollThumbRect.Y;
            return true;
        }
        if (!_explorerCollapsed && _explorerSplitDividerRect.Contains(x, y))
        {
            _draggingExplorerSplit = true;
            return true;
        }
        if (_explorerCollapsed || !_explorerTopRect.Contains(x, y))
            _explorerFocused = false;
        if (_globalSearchOpen)
        {
            if (_globalSearchModalRect.Contains(x, y))
                TryDispatchOverlayClick(_globalSearchModalRect, x, y);
            else
                _globalSearchOpen = false;
            return true;
        }
        if (_activePage == AppPageKind.Editor && _splitRenderer.OnPointerDown(x, y))
            return true;
        if (_activePage == AppPageKind.Graph && _graphView.OnPointerDown(x, y))
            return true;

        for (int i = _clickTargets.Count - 1; i >= 0; i--)
        {
            var (rect, onClick) = _clickTargets[i];
            if (rect.Contains(x, y))
            {
                onClick();
                return true;
            }
        }
        return false;
    }

    public bool IsCaptionInteractive(float x, float y)
    {
        for (int i = _clickTargets.Count - 1; i >= 0; i--)
        {
            var rect = _clickTargets[i].Rect;
            if (rect.Y < 34f && rect.Contains(x, y)) return true;
        }
        return false;
    }

    public bool OnPointerMove(MainViewModel vm, float x, float y)
    {
        bool wasToastHovered = IsToastHovered;
        _hoverX = x;
        _hoverY = y;
        if (wasToastHovered != IsToastHovered)
            return true;
        if (_draggingSlider != 0)
        {
            UpdateSliderFromX(vm, x);
            return true;
        }
        if (_draggingExplorerSplit)
        {
            if (_explorerSidebarRect.Height >= 280f)
            {
                float topH = Math.Clamp(y - _explorerSidebarRect.Y, 140f, _explorerSidebarRect.Height - 140f);
                vm.Preferences.ExplorerSplitRatio = topH / _explorerSidebarRect.Height;
            }
            return true;
        }
        if (_explorerScrollDragging)
        {
            float trackStart = _explorerTopRect.Y + 2f;
            float trackH = Math.Max(1f, _explorerTopRect.Height - 4f);
            float range = Math.Max(1f, trackH - _explorerThumbHeight);
            float frac = Math.Clamp((y - _explorerScrollDragOffsetY - trackStart) / range, 0f, 1f);
            _explorerScrollTarget = frac * _explorerMaxScroll;
            _explorerScrollY = _explorerScrollTarget;
            return true;
        }
        if (_fontScrollDragging)
        {
            float trackStart = _fontListViewportRect.Y + 2f;
            float trackH = Math.Max(1f, _fontListViewportRect.Height - 4f);
            float range = Math.Max(1f, trackH - _fontThumbHeight);
            float frac = Math.Clamp((y - _fontScrollDragOffsetY - trackStart) / range, 0f, 1f);
            _fontScrollY = frac * _fontMaxScroll;
            return true;
        }
        if (_fontPopupField is not null && _fontPopupRect.Contains(x, y))
        {
            var idx = FontSelectableIndexAt(x, y);
            if (idx >= 0) _fontSelectedIndex = idx;
            _lastHoveredIndex = FindOverlayHoveredIndex(_fontPopupRect, x, y);
            return true;
        }
        if (_connectProviderModal is not null)
        {
            _lastHoveredIndex = _connectProviderModalRect.Contains(x, y) ? FindOverlayHoveredIndex(_connectProviderModalRect, x, y) : -1;
            return true;
        }
        if (_versionHistoryOpen)
        {
            _lastHoveredIndex = _versionHistoryModalRect.Contains(x, y) ? FindOverlayHoveredIndex(_versionHistoryModalRect, x, y) : -1;
            return true;
        }
        if (_linksPanelOpen)
        {
            _lastHoveredIndex = _linksPanelRect.Contains(x, y) ? FindOverlayHoveredIndex(_linksPanelRect, x, y) : -1;
            return true;
        }
        if (_trashOpen)
        {
            _lastHoveredIndex = _trashRect.Contains(x, y) ? FindOverlayHoveredIndex(_trashRect, x, y) : -1;
            return true;
        }
        if (_providerMenuOpen is not null && _providerMenuRect.Contains(x, y))
        {
            _lastHoveredIndex = FindOverlayHoveredIndex(_providerMenuRect, x, y);
            return true;
        }
        if (_aiModelPickerOpen && _aiModelPickerRect.Contains(x, y))
        {
            _lastHoveredIndex = FindOverlayHoveredIndex(_aiModelPickerRect, x, y);
            return true;
        }
        if (_aiContextMenuOpen && _aiContextMenuRect.Contains(x, y))
        {
            _lastHoveredIndex = FindOverlayHoveredIndex(_aiContextMenuRect, x, y);
            return true;
        }
        if (_activePage == AppPageKind.Editor && _splitRenderer.OnPointerMove(vm.Workspace, x, y))
            return true;
        if (_activePage == AppPageKind.Graph && _graphView.OnPointerMove(x, y))
            return true;
        var hoveredIndex = -1;
        // Match OnPointerDown's reverse order so the hovered target is the same one a
        // click would dispatch (topmost registered target wins).
        for (var i = _clickTargets.Count - 1; i >= 0; i--)
        {
            if (_clickTargets[i].Rect.Contains(x, y))
            {
                hoveredIndex = i;
                break;
            }
        }
        if (hoveredIndex != _lastHoveredIndex)
        {
            _lastHoveredIndex = hoveredIndex;
            return true;
        }
        return false;
    }

    public void OnPointerLeave(MainViewModel vm)
    {
        _hoverX = float.NegativeInfinity;
        _hoverY = float.NegativeInfinity;
        _lastHoveredIndex = -1;
        _splitRenderer.OnPointerLeave();
        _graphView.OnPointerMove(_hoverX, _hoverY);
    }

    public void OnPointerUp(MainViewModel vm)
    {
        _fontScrollDragging = false;
        _explorerScrollDragging = false;
        _draggingSlider = 0;
        _draggingExplorerSplit = false;
        if (_activePage == AppPageKind.Editor)
            _splitRenderer.OnPointerUp(vm.Workspace);
        else if (_activePage == AppPageKind.Graph)
            _graphView.OnPointerUp(path => { vm.LoadDocument(path); _activePage = AppPageKind.Editor; });
    }

    public void OnWheel(MainViewModel vm, int delta)
    {
        if (_fontPopupField is not null && _fontPopupRect.Contains(_hoverX, _hoverY))
        {
            _fontScrollY = Math.Clamp(_fontScrollY - delta * 0.4f, 0f, _fontMaxScroll);
            return;
        }
        if (_connectProviderModal is not null)
            return;
        if (_aiModelPickerOpen && _aiModelPickerRect.Contains(_hoverX, _hoverY))
        {
            _aiModelPickerScrollY = Math.Clamp(_aiModelPickerScrollY - delta * 0.4f, 0f, _aiModelPickerMaxScroll);
            return;
        }
        if (_aiContextMenuOpen && _aiContextMenuRect.Contains(_hoverX, _hoverY))
            return;
        if (!_explorerCollapsed && _explorerTopRect.Contains(_hoverX, _hoverY))
        {
            if (_explorerRenamingItem is not null)
                CommitExplorerRename(vm);
            _explorerScrollTarget = Math.Clamp(_explorerScrollTarget - delta * 0.45f, 0f, _explorerMaxScroll);
            return;
        }
        if (!_explorerCollapsed && _aiSessionsRect.Contains(_hoverX, _hoverY))
        {
            _aiSessionsScrollY = Math.Clamp(_aiSessionsScrollY - delta * 0.4f, 0f, _aiSessionsMaxScroll);
            return;
        }
        if (vm.Harness.IsPanelOpen && _aiPanelRect.Contains(_hoverX, _hoverY))
        {
            _aiChatScrollY = Math.Clamp(_aiChatScrollY - delta * 0.4f, 0f, _aiChatMaxScroll);
            _aiChatAutoScroll = _aiChatScrollY >= _aiChatMaxScroll - 4f;
            return;
        }
        if (_activePage == AppPageKind.Editor)
            _splitRenderer.OnWheel(vm.Workspace, _hoverX, _hoverY, delta);
        else if (_activePage == AppPageKind.Graph)
            _graphView.OnWheel(delta, _hoverX, _hoverY);
        else if (_activePage == AppPageKind.Home)
        {
            if (_homeFoldersMaxScrollX > 0f && _homeFoldersRowRect.Contains(_hoverX, _hoverY))
                Program.Motion.AddScrollImpulse("home.foldersX", -delta * 0.55f, 0f, _homeFoldersMaxScrollX);
            else if (_homeDocsMaxScrollX > 0f && _homeDocsRowRect.Contains(_hoverX, _hoverY))
                Program.Motion.AddScrollImpulse("home.docsX", -delta * 0.55f, 0f, _homeDocsMaxScrollX);
            else
                Program.Motion.AddScrollImpulse("home.scrollY", -delta * 0.45f, 0f, _homeMaxScrollY);
        }
        else if (_activePage == AppPageKind.Settings && _settingsMaxScrollY > 0f)
        {
            _settingsScrollTarget = Math.Clamp(_settingsScrollTarget - delta * 0.45f, 0f, _settingsMaxScrollY);
        }
    }

    private static List<(ExplorerItem Item, ExplorerItem? Parent, float Y, float Height)> BuildVisibleExplorerRows(MainViewModel vm)
    {
        var list = new List<(ExplorerItem, ExplorerItem?, float, float)>();
        float y = 2f;
        foreach (var item in vm.ExplorerItems)
        {
            list.Add((item, null, y, 24f));
            y += 26f;
            // Documents can hold linked-grid children too, so mirror the renderer's
            // expansion rule instead of only walking folder children.
            if (item.IsExpanded && item.Children.Count > 0)
            {
                foreach (var child in item.Children)
                {
                    list.Add((child, item, y, 24f));
                    y += 26f;
                }
            }
        }
        return list;
    }

    private void EnsureExplorerSelection(MainViewModel vm)
    {
        var rows = BuildVisibleExplorerRows(vm);
        if (rows.Count == 0) { _explorerSelectedPath = null; return; }
        if (!string.IsNullOrEmpty(_explorerSelectedPath) && rows.Any(r => string.Equals(r.Item.Path, _explorerSelectedPath, StringComparison.OrdinalIgnoreCase)))
            return;
        var active = vm.ActiveDocument?.DocumentPath;
        var match = !string.IsNullOrEmpty(active)
            ? rows.FirstOrDefault(r => string.Equals(r.Item.Path, active, StringComparison.OrdinalIgnoreCase))
            : default;
        _explorerSelectedPath = match.Item?.Path ?? rows[0].Item.Path;
    }

    private void ScrollExplorerToRow(float rowY, float rowH)
    {
        if (_explorerTopRect.Height <= 0f) return;
        if (rowY < _explorerScrollTarget)
            _explorerScrollTarget = Math.Max(0f, rowY - 2f);
        else if (rowY + rowH > _explorerScrollTarget + _explorerTopRect.Height)
            _explorerScrollTarget = Math.Clamp(rowY + rowH - _explorerTopRect.Height + 6f, 0f, _explorerMaxScroll);
    }

    private bool HandleExplorerKeyDown(MainViewModel vm, int vk)
    {
        if (vk == Win32.VK_ESCAPE)
        {
            _explorerFocused = false;
            return true;
        }
        var rows = BuildVisibleExplorerRows(vm);
        if (rows.Count == 0) return false;

        int idx = rows.FindIndex(r => string.Equals(r.Item.Path, _explorerSelectedPath, StringComparison.OrdinalIgnoreCase));
        if (idx < 0) idx = 0;
        var current = rows[idx];

        switch (vk)
        {
            case Win32.VK_UP:
                idx = Math.Max(0, idx - 1);
                break;
            case Win32.VK_DOWN:
                idx = Math.Min(rows.Count - 1, idx + 1);
                break;
            case Win32.VK_HOME:
                idx = 0;
                break;
            case Win32.VK_END:
                idx = rows.Count - 1;
                break;
            case Win32.VK_RIGHT:
                if (current.Item.Children.Count > 0)
                {
                    if (!current.Item.IsExpanded)
                    {
                        current.Item.IsExpanded = true;
                        rows = BuildVisibleExplorerRows(vm);
                    }
                    else if (idx + 1 < rows.Count)
                    {
                        idx++;
                    }
                }
                break;
            case Win32.VK_LEFT:
                if (current.Item.Children.Count > 0 && current.Item.IsExpanded)
                {
                    current.Item.IsExpanded = false;
                    rows = BuildVisibleExplorerRows(vm);
                }
                else if (current.Parent is not null)
                {
                    int pIdx = rows.FindIndex(r => ReferenceEquals(r.Item, current.Parent));
                    if (pIdx >= 0) idx = pIdx;
                }
                break;
            case Win32.VK_RETURN:
                if (current.Item.IsFolder)
                {
                    current.Item.IsExpanded = !current.Item.IsExpanded;
                    return true;
                }
                vm.LoadDocument(current.Item.Path);
                _activePage = AppPageKind.Editor;
                _explorerFocused = false;
                return true;
            case Win32.VK_DELETE:
                vm.DeleteExplorerItem(current.Item);
                var after = BuildVisibleExplorerRows(vm);
                if (after.Count == 0) _explorerSelectedPath = null;
                else
                {
                    var nextIdx = Math.Clamp(idx, 0, after.Count - 1);
                    _explorerSelectedPath = after[nextIdx].Item.Path;
                    ScrollExplorerToRow(after[nextIdx].Y, after[nextIdx].Height);
                }
                return true;
            default:
                return false;
        }

        idx = Math.Clamp(idx, 0, rows.Count - 1);
        _explorerSelectedPath = rows[idx].Item.Path;
        ScrollExplorerToRow(rows[idx].Y, rows[idx].Height);
        return true;
    }

    private void EnsureModelPickerSelectionVisible()
    {
        if (_aiModelPickerSelected < 0 || _aiModelPickerSelected >= _aiModelPickerRowBounds.Count)
            return;
        var (ry, rh) = _aiModelPickerRowBounds[_aiModelPickerSelected];
        if (ry < _aiModelPickerScrollY)
            _aiModelPickerScrollY = ry;
        else if (ry + rh > _aiModelPickerScrollY + _aiModelPickerListHeight)
            _aiModelPickerScrollY = Math.Max(0f, ry + rh - _aiModelPickerListHeight);
        _aiModelPickerScrollY = Math.Clamp(_aiModelPickerScrollY, 0f, _aiModelPickerMaxScroll);
    }

    public bool OnChar(MainViewModel vm, char ch)
    {
        if (_activePage == AppPageKind.Editor && _splitRenderer.OnRenameChar(ch))
            return true;
        if (_versionNamingActive && !char.IsControl(ch))
        {
            _versionNameInput += ch;
            return true;
        }
        if (_explorerRenamingItem is not null)
        {
            if (!char.IsControl(ch))
                InsertExplorerRenameText(ch.ToString());
            return true;
        }
        if (_globalSearchOpen && !char.IsControl(ch))
        {
            _searchQuery += ch;
            _globalSearchSelected = 0;
            vm.Search(_searchQuery);
            return true;
        }
        if (_fontPopupField is not null && !char.IsControl(ch))
        {
            _fontSearch += ch;
            _fontSelectedIndex = 0;
            _fontScrollY = 0f;
            _fontRowsDirty = true;
            return true;
        }
        if (_activePage == AppPageKind.Settings && !char.IsControl(ch) && !string.IsNullOrEmpty(_activeSettingsField))
        {
            switch (_activeSettingsField)
            {
                case "SettingsSearch": _settingsSearch += ch; return true;
                case "ModelsSearch": _modelsSearch += ch; return true;
            }
        }
        if (_aiModelPickerOpen && !char.IsControl(ch))
        {
            _aiModelPickerSearch += ch;
            _aiModelPickerSelected = 0;
            _aiModelPickerScrollY = 0f;
            return true;
        }
        if ((vm.Harness.IsInlineEditOpen || vm.Harness.IsPanelOpen || vm.Harness.RenamingChatId is not null || _connectProviderModal is not null) && !string.IsNullOrEmpty(vm.Harness.ActiveInputField) && !char.IsControl(ch))
        {
            vm.Harness.InsertText(ch.ToString());
            return true;
        }
        return _activePage == AppPageKind.Editor && (_splitRenderer.ActiveSurface(vm.Workspace)?.OnChar(ch) ?? false);
    }

    public bool OnKeyDown(MainViewModel vm, int vk, bool ctrl, bool shift)
    {
        if (_previewImagePath is not null && vk == Win32.VK_ESCAPE)
        {
            _previewImagePath = null;
            return true;
        }
        if (_activePage == AppPageKind.Editor && _splitRenderer.OnRenameKeyDown(vm, vk, ctrl))
            return true;
        if (_explorerRenamingItem is not null && HandleExplorerRenameKeyDown(vm, vk, ctrl, shift))
            return true;
        if (ctrl && shift && vk == 'H')
        {
            _versionHistoryOpen = !_versionHistoryOpen;
            return true;
        }
        if (ctrl && !shift && vk == 'H' && _activePage != AppPageKind.Editor)
        {
            _versionHistoryOpen = !_versionHistoryOpen;
            return true;
        }
        if (_versionHistoryOpen && vk == Win32.VK_ESCAPE)
        {
            if (_versionNamingActive) { _versionNamingActive = false; _versionNameInput = string.Empty; return true; }
            _versionHistoryOpen = false;
            return true;
        }
        if (ctrl && shift && vk == 'B')
        {
            if (_linksPanelOpen && _linksPanelTab == "backlinks") _linksPanelOpen = false;
            else OpenLinksPanel(vm, "backlinks");
            return true;
        }
        if (ctrl && shift && vk == 'O')
        {
            if (_linksPanelOpen && _linksPanelTab == "outline") _linksPanelOpen = false;
            else OpenLinksPanel(vm, "outline");
            return true;
        }
        if (_linksPanelOpen && vk == Win32.VK_ESCAPE)
        {
            _linksPanelOpen = false;
            return true;
        }
        if (_trashOpen && vk == Win32.VK_ESCAPE)
        {
            _trashOpen = false;
            return true;
        }
        if (_versionNamingActive)
        {
            if (vk == Win32.VK_ESCAPE) { _versionNamingActive = false; _versionNameInput = string.Empty; return true; }
            if (vk == Win32.VK_BACK && _versionNameInput.Length > 0) { _versionNameInput = _versionNameInput[..^1]; return true; }
            if (vk == Win32.VK_RETURN)
            {
                vm.CreateNamedVersion(_versionNameInput);
                _versionNamingActive = false;
                _versionNameInput = string.Empty;
                return true;
            }
            return true;
        }
        if (ctrl && shift && vk == 'E')
        {
            _explorerCollapsed = false;
            _explorerFocused = true;
            _splitRenderer.ActiveSurface(vm.Workspace)?.ClearFocus();
            EnsureExplorerSelection(vm);
            return true;
        }
        if (_explorerFocused && HandleExplorerKeyDown(vm, vk))
            return true;
        if (ctrl && shift && vk == 'K')
        {
            vm.Harness.ToggleSidePanel();
            if (vm.Harness.IsPanelOpen) _splitRenderer.ActiveSurface(vm.Workspace)?.ClearFocus();
            return true;
        }
        if (ctrl && !shift && vk == 'K')
        {
            vm.Harness.ToggleInlineAi();
            if (vm.Harness.IsInlineEditOpen) _splitRenderer.ActiveSurface(vm.Workspace)?.ClearFocus();
            return true;
        }
        if (_fontPopupField is not null)
        {
            int count = _fontSelectableRowIndices.Count;
            if (vk == Win32.VK_ESCAPE)
            {
                CloseFontPopup();
                return true;
            }
            if (vk == Win32.VK_RETURN)
            {
                if (count > 0)
                {
                    var idx = Math.Clamp(_fontSelectedIndex, 0, count - 1);
                    SelectFontPopupRow(vm, _fontRows[_fontSelectableRowIndices[idx]]);
                }
                return true;
            }
            if (vk == Win32.VK_BACK)
            {
                if (_fontSearch.Length > 0)
                {
                    _fontSearch = _fontSearch[..^1];
                    _fontSelectedIndex = 0;
                    _fontScrollY = 0f;
                    _fontRowsDirty = true;
                }
                return true;
            }
            if (ctrl && vk == Win32.VK_V)
            {
                var clip = Win32.GetClipboardText(Program.WindowHandle);
                if (!string.IsNullOrEmpty(clip))
                {
                    _fontSearch += clip.Replace("\r\n", "").Replace("\n", "").Replace("\r", "").Trim();
                    _fontSelectedIndex = 0;
                    _fontScrollY = 0f;
                    _fontRowsDirty = true;
                }
                return true;
            }
            if (count == 0) return true;
            int page = Math.Max(1, (int)(_fontListHeight / 28f));
            if (vk == Win32.VK_DOWN)
            {
                _fontSelectedIndex = (_fontSelectedIndex + 1) % count;
                EnsureFontSelectionVisible();
                return true;
            }
            if (vk == Win32.VK_UP)
            {
                _fontSelectedIndex = (_fontSelectedIndex - 1 + count) % count;
                EnsureFontSelectionVisible();
                return true;
            }
            if (vk == Win32.VK_PRIOR)
            {
                _fontSelectedIndex = Math.Max(0, _fontSelectedIndex - page);
                EnsureFontSelectionVisible();
                return true;
            }
            if (vk == Win32.VK_NEXT)
            {
                _fontSelectedIndex = Math.Min(count - 1, _fontSelectedIndex + page);
                EnsureFontSelectionVisible();
                return true;
            }
            if (vk == Win32.VK_HOME)
            {
                _fontSelectedIndex = 0;
                EnsureFontSelectionVisible();
                return true;
            }
            if (vk == Win32.VK_END)
            {
                _fontSelectedIndex = count - 1;
                EnsureFontSelectionVisible();
                return true;
            }
            return true;
        }
        if (_aiModelPickerOpen)
        {
            var enabled = vm.Harness.GetEnabledModels();
            var q = _aiModelPickerSearch.Trim();
            var filtered = string.IsNullOrEmpty(q)
                ? enabled
                : enabled.Where(m => m.Name.Contains(q, StringComparison.OrdinalIgnoreCase) || m.Id.Contains(q, StringComparison.OrdinalIgnoreCase)).ToList();

            if (vk == Win32.VK_ESCAPE)
            {
                _aiModelPickerOpen = false;
                return true;
            }
            if (vk == Win32.VK_BACK)
            {
                if (_aiModelPickerSearch.Length > 0)
                {
                    _aiModelPickerSearch = _aiModelPickerSearch[..^1];
                    _aiModelPickerSelected = 0;
                    _aiModelPickerScrollY = 0f;
                }
                return true;
            }
            if (ctrl && vk == 'V')
            {
                var clip = Win32.GetClipboardText(Program.WindowHandle);
                if (!string.IsNullOrEmpty(clip))
                {
                    _aiModelPickerSearch += clip.Replace("\r\n", "").Replace("\n", "").Replace("\r", "").Trim();
                    _aiModelPickerSelected = 0;
                    _aiModelPickerScrollY = 0f;
                }
                return true;
            }
            if (vk == Win32.VK_DOWN && filtered.Count > 0)
            {
                _aiModelPickerSelected = (_aiModelPickerSelected + 1) % filtered.Count;
                EnsureModelPickerSelectionVisible();
                return true;
            }
            if (vk == Win32.VK_UP && filtered.Count > 0)
            {
                _aiModelPickerSelected = (_aiModelPickerSelected - 1 + filtered.Count) % filtered.Count;
                EnsureModelPickerSelectionVisible();
                return true;
            }
            if (vk == Win32.VK_RETURN && filtered.Count > 0)
            {
                var idx = Math.Clamp(_aiModelPickerSelected, 0, filtered.Count - 1);
                var chosen = filtered[idx];
                vm.Harness.SelectModel(chosen.Provider, chosen.Id);
                _aiModelPickerOpen = false;
                return true;
            }
            return true;
        }
        if ((vm.Harness.IsInlineEditOpen || vm.Harness.IsPanelOpen || vm.Harness.RenamingChatId is not null || _connectProviderModal is not null) && !string.IsNullOrEmpty(vm.Harness.ActiveInputField))
        {
            if (_connectProviderModal is not null)
            {
                if (vk == Win32.VK_ESCAPE)
                {
                    _connectProviderModal = null;
                    vm.Harness.ApiKeyInput = string.Empty;
                    return true;
                }
                if (vk == Win32.VK_RETURN)
                {
                    if (!string.IsNullOrWhiteSpace(vm.Harness.ApiKeyInput))
                    {
                        vm.Harness.ConnectProvider(_connectProviderModal, vm.Harness.ApiKeyInput);
                        _connectProviderModal = null;
                        vm.Harness.ApiKeyInput = string.Empty;
                    }
                    return true;
                }
            }
            if (vk == Win32.VK_ESCAPE)
            {
                if (vm.Harness.RenamingChatId is not null) vm.Harness.CancelRenameChat();
                else vm.Harness.CloseAi();
                return true;
            }
            if (ctrl && vk == 'A')
            {
                vm.Harness.SelectAll = true;
                vm.Harness.CaretPos = vm.Harness.GetActiveFieldText().Length;
                return true;
            }
            if (ctrl && vk == 'C')
            {
                var txt = vm.Harness.GetActiveFieldText();
                if (string.IsNullOrEmpty(txt) && vm.Harness.IsPanelOpen && !string.IsNullOrEmpty(vm.Harness.LastOutput))
                    txt = vm.Harness.LastOutput;
                if (!string.IsNullOrEmpty(txt))
                    Win32.SetClipboardText(Program.WindowHandle, txt);
                return true;
            }
            if (ctrl && vk == 'X')
            {
                var txt = vm.Harness.GetActiveFieldText();
                if (!string.IsNullOrEmpty(txt))
                {
                    Win32.SetClipboardText(Program.WindowHandle, txt);
                    vm.Harness.SelectAll = false;
                    vm.Harness.CaretPos = 0;
                    vm.Harness.SetActiveFieldText(string.Empty);
                }
                return true;
            }
            if (ctrl && vk == 'V')
            {
                if (vm.Harness.IsPanelOpen && vm.Harness.ActiveInputField == "panel_prompt")
                {
                    var clipFiles = Win32.GetClipboardFiles(Program.WindowHandle);
                    if (clipFiles.Length > 0)
                    {
                        vm.Harness.AddAttachments(clipFiles);
                        return true;
                    }
                    var clipImg = Win32.TrySaveClipboardImage(Program.WindowHandle);
                    if (!string.IsNullOrEmpty(clipImg))
                    {
                        vm.Harness.AddAttachments([clipImg]);
                        return true;
                    }
                }
                var clip = Win32.GetClipboardText(Program.WindowHandle);
                if (!string.IsNullOrEmpty(clip))
                {
                    var clean = clip.Replace("\r\n", " ").Replace("\n", " ").Replace("\r", " ");
                    vm.Harness.InsertText(clean);
                }
                return true;
            }
            if (vk == Win32.VK_LEFT)
            {
                vm.Harness.SelectAll = false;
                vm.Harness.CaretPos = Math.Max(0, vm.Harness.CaretPos - 1);
                return true;
            }
            if (vk == Win32.VK_RIGHT)
            {
                vm.Harness.SelectAll = false;
                vm.Harness.CaretPos = Math.Min(vm.Harness.GetActiveFieldText().Length, vm.Harness.CaretPos + 1);
                return true;
            }
            if (vk == Win32.VK_HOME)
            {
                vm.Harness.SelectAll = false;
                vm.Harness.CaretPos = 0;
                return true;
            }
            if (vk == Win32.VK_END)
            {
                vm.Harness.SelectAll = false;
                vm.Harness.CaretPos = vm.Harness.GetActiveFieldText().Length;
                return true;
            }
            if (vk == Win32.VK_BACK)
            {
                vm.Harness.Backspace();
                return true;
            }
            if (vk == Win32.VK_DELETE)
            {
                vm.Harness.DeleteForward();
                return true;
            }
            if (vk == Win32.VK_RETURN)
            {
                if (vm.Harness.RenamingChatId is not null)
                {
                    vm.Harness.CommitRenameChat();
                    return true;
                }
                if (vm.Harness.IsInlineEditOpen && !string.IsNullOrWhiteSpace(vm.Harness.InlinePromptText))
                {
                    var p = vm.Harness.InlinePromptText;
                    vm.Harness.InlinePromptText = string.Empty;
                    vm.Harness.CaretPos = 0;
                    vm.Harness.RunPrompt(p, vm.Harness.InlineSelectionText);
                    return true;
                }
                if (vm.Harness.IsPanelOpen && vm.Harness.ActiveInputField == "panel_prompt" && (!string.IsNullOrWhiteSpace(vm.Harness.PanelPromptText) || vm.Harness.ActiveAttachments.Count > 0))
                {
                    var p = vm.Harness.PanelPromptText;
                    vm.Harness.PanelPromptText = string.Empty;
                    vm.Harness.CaretPos = 0;
                    vm.Harness.RunPrompt(p);
                    return true;
                }
            }
            // Swallow all other keys while an AI input is focused so editor never moves/edits.
            return true;
        }
        if (ctrl && vk == 'P')
        {
            if (_globalSearchOpen) _globalSearchOpen = false;
            else OpenGlobalSearch();
            return true;
        }
        if (_globalSearchOpen)
        {
            const int maxVisibleRows = 8;
            var visibleCount = Math.Min(vm.SearchResults.Count, maxVisibleRows);
            var hasCreateRow = _searchQuery.Trim().Length > 0;
            var maxIndex = Math.Max(0, visibleCount + (hasCreateRow ? 1 : 0) - 1);

            if (vk == Win32.VK_ESCAPE) { _globalSearchOpen = false; return true; }
            if (ctrl && vk == 'V')
            {
                var clip = Win32.GetClipboardText(Program.WindowHandle);
                if (!string.IsNullOrEmpty(clip))
                {
                    _searchQuery += clip.Replace("\r\n", " ").Replace("\n", " ").Replace("\r", " ").Trim();
                    _globalSearchSelected = 0;
                    vm.Search(_searchQuery);
                }
                return true;
            }
            if (ctrl && (vk == 'A' || vk == Win32.VK_BACK))
            {
                if (_searchQuery.Length > 0) { _searchQuery = string.Empty; _globalSearchSelected = 0; vm.Search(_searchQuery); }
                return true;
            }
            if (vk == Win32.VK_BACK && _searchQuery.Length > 0)
            {
                _searchQuery = _searchQuery[..^1];
                _globalSearchSelected = 0;
                vm.Search(_searchQuery);
                return true;
            }
            if (vk == Win32.VK_DOWN)
            {
                _globalSearchSelected = Math.Min(maxIndex, _globalSearchSelected + 1);
                return true;
            }
            if (vk == Win32.VK_UP)
            {
                _globalSearchSelected = Math.Max(0, _globalSearchSelected - 1);
                return true;
            }
            if (vk == Win32.VK_RETURN)
            {
                if (_globalSearchSelected < visibleCount)
                    ActivateGlobalSearchResult(vm, vm.SearchResults[_globalSearchSelected]);
                else if (hasCreateRow)
                    CreateNoteFromSearch(vm);
                return true;
            }
            return true;
        }
        if (ctrl && vk == 'S') { vm.Save(); return true; }
        if (_activePage == AppPageKind.Settings && !string.IsNullOrEmpty(_activeSettingsField))
        {
            if (ctrl && vk == 'V')
            {
                var clip = Win32.GetClipboardText(Program.WindowHandle);
                if (!string.IsNullOrEmpty(clip))
                {
                    var clean = clip.Replace("\r\n", "").Replace("\n", "").Replace("\r", "").Trim();
                    switch (_activeSettingsField)
                    {
                        case "SettingsSearch": _settingsSearch += clean; return true;
                        case "ModelsSearch": _modelsSearch += clean; return true;
                    }
                }
                return true;
            }
            if (vk == Win32.VK_ESCAPE)
            {
                _activeSettingsField = string.Empty;
                return true;
            }
            if (vk == Win32.VK_RETURN)
            {
                _activeSettingsField = string.Empty;
                return true;
            }
            if (vk == Win32.VK_BACK)
            {
                switch (_activeSettingsField)
                {
                    case "SettingsSearch" when _settingsSearch.Length > 0: _settingsSearch = _settingsSearch[..^1]; return true;
                    case "ModelsSearch" when _modelsSearch.Length > 0: _modelsSearch = _modelsSearch[..^1]; return true;
                }
            }
        }
        if (_activePage != AppPageKind.Editor) return false;

        if (ctrl && vk == 0xDC)
        {
            vm.Workspace.SplitPane(vm.Workspace.ActivePane, shift ? SplitOrientation.Horizontal : SplitOrientation.Vertical);
            return true;
        }
        if (ctrl && vk == 'W' && vm.Workspace.ActiveTab is { } tab)
        {
            vm.Workspace.CloseTab(vm.Workspace.ActivePane, tab);
            return true;
        }
        if (ctrl && vk == Win32.VK_TAB)
        {
            vm.Workspace.CycleTab(shift ? -1 : 1);
            return true;
        }

        return _splitRenderer.ActiveSurface(vm.Workspace)?.OnKeyDown(vk, ctrl, shift) ?? false;
    }

    /// <summary>WM_GETOBJECT entry: returns the active editor's UIA provider pointer, or 0.</summary>
    public nint GetAutomationProvider(MainViewModel vm, nint wParam, nint lParam)
        => _splitRenderer.ActiveSurface(vm.Workspace)?.HandleGetObject(wParam, lParam) ?? IntPtr.Zero;

    /// <summary>Drains automation requests posted from UIA client threads.</summary>
    public void ProcessAutomationRequests(MainViewModel vm)
        => _splitRenderer.ActiveSurface(vm.Workspace)?.ProcessPendingAutomationRequests();

    private bool _versionHistoryOpen;
    private bool _linksPanelOpen;
    private string _linksPanelTab = "backlinks";
    private GpuRect _linksPanelRect;
    private List<MainViewModel.BacklinkInfo> _linksBacklinks = new();
    private bool _trashOpen;
    private GpuRect _trashRect;
    private bool _versionNamingActive;
    private string _versionNameInput = string.Empty;
    private List<Templnote.Core.DiffLine>? _versionDiffLines;
    private string _versionDiffTitle = string.Empty;
    private float _aiChatScrollY;
    private float _aiChatMaxScroll;
    private GpuRect _aiPanelRect;

    private static void DrawExplorerInlineTextField(
        GpuDevice gpu,
        TextLayoutCache cache,
        GpuRect textRect,
        string text,
        int caretPos,
        bool selectAll,
        ThemePalette theme)
    {
        const float fontSize = 12f;
        GpuDraw.PushClip(gpu, textRect);
        try
        {
            var layout = cache.GetOrCreateLayout(text, Preferences.Instance.SansFont, fontSize, 10000f, noWrap: true);
            float hitX = 0f, hitY = 0f, scrollX = 0f;
            var pos = (uint)Math.Clamp(caretPos, 0, text.Length);
            if (text.Length > 0 &&
                DWriteCom.HitTestTextPosition(layout, pos, false, out hitX, out hitY, out _) >= 0 &&
                hitX > textRect.Width - 6f)
                scrollX = hitX - (textRect.Width - 6f);

            if (selectAll && text.Length > 0 &&
                DWriteCom.HitTestTextPosition(layout, (uint)text.Length, false, out var selW, out _, out _) >= 0)
            {
                var selRect = new GpuRect(textRect.X, textRect.Y,
                    Math.Min(selW - scrollX, textRect.Width), fontSize + 3f);
                if (selRect.Width > 0f)
                    GpuDraw.FillRoundedRect(gpu, selRect, 3f,
                        new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, 0.25f));
            }

            var drawRect = scrollX > 0f
                ? new GpuRect(textRect.X - scrollX, textRect.Y, textRect.Width + scrollX, textRect.Height)
                : textRect;
            GpuDraw.DrawText(gpu, cache, text, drawRect,
                text.Length > 0 ? theme.TextPrimary : theme.TextMuted, fontSize, ellipsis: false);

            if ((Environment.TickCount64 / 500) % 2 == 0)
            {
                float cx = Math.Clamp(textRect.X + hitX - scrollX, textRect.X, textRect.X + textRect.Width - 2f);
                float cy = textRect.Y + hitY + 1f;
                GpuDraw.FillRect(gpu, new GpuRect(cx, cy, 1.5f, fontSize + 2f), theme.Accent);
            }
        }
        finally
        {
            GpuDraw.PopClip(gpu);
        }
    }

    private static void DrawAiTextField(
        GpuDevice gpu,
        TextLayoutCache cache,
        MainViewModel vm,
        GpuRect textRect,
        string fieldName,
        string displayText,
        string placeholder,
        float fontSize,
        ThemePalette theme,
        bool multiline = false)
    {
        bool focused = vm.Harness.ActiveInputField == fieldName;
        bool hasText = !string.IsNullOrEmpty(displayText);
        string shown = hasText ? displayText : placeholder;

        GpuDraw.PushClip(gpu, textRect);
        try
        {
            var layout = cache.GetOrCreateLayout(
                hasText ? displayText : string.Empty,
                Templnote.Core.Preferences.Instance.SansFont,
                fontSize,
                multiline ? Math.Max(16f, textRect.Width) : 10000f,
                noWrap: !multiline);

            float hitX = 0f, hitY = 0f;
            float scrollX = 0f;
            if (focused && hasText)
            {
                var pos = (uint)Math.Clamp(vm.Harness.CaretPos, 0, displayText.Length);
                if (DWriteCom.HitTestTextPosition(layout, pos, false, out hitX, out hitY, out _) >= 0 && !multiline && hitX > textRect.Width - 6f)
                    scrollX = hitX - (textRect.Width - 6f);
            }

            if (focused && vm.Harness.SelectAll && hasText &&
                DWriteCom.HitTestTextPosition(layout, (uint)displayText.Length, false, out var selW, out _, out _) >= 0)
            {
                var selRect = new GpuRect(textRect.X, textRect.Y, Math.Min(selW - scrollX, textRect.Width), fontSize + 4f);
                if (selRect.Width > 0f)
                    GpuDraw.FillRoundedRect(gpu, selRect, 3f, new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, 0.25f));
            }

            var drawRect = scrollX > 0f
                ? new GpuRect(textRect.X - scrollX, textRect.Y, textRect.Width + scrollX, textRect.Height)
                : textRect;
            GpuDraw.DrawText(gpu, cache, shown, drawRect, hasText ? theme.TextPrimary : theme.TextMuted, fontSize, ellipsis: !multiline && !focused);

            if (focused && (Environment.TickCount64 / 500) % 2 == 0)
            {
                float cx = Math.Clamp(textRect.X + hitX - scrollX, textRect.X, textRect.X + textRect.Width - 2f);
                float cy = textRect.Y + hitY + 1f;
                GpuDraw.FillRect(gpu, new GpuRect(cx, cy, 1.5f, fontSize + 2f), theme.Accent);
            }
        }
        finally
        {
            GpuDraw.PopClip(gpu);
        }
    }

    private static void DrawAiSparkleBadge(GpuDevice gpu, SvgIconCache icons, GpuRect rect, ThemePalette theme, float iconSize = 15f)
    {
        float radius = rect.Width * 0.5f;
        GpuDraw.FillRoundedRect(gpu, rect, radius, theme.HoverBackground);
        GpuDraw.DrawRoundedRect(gpu, rect, radius, theme.Border, 1f);
        float offset = (rect.Width - iconSize) * 0.5f;
        icons.DrawIcon("ic_fluent_sparkle_16_regular.svg", rect.X + offset, rect.Y + offset, iconSize, theme.Accent);
    }

    private void DrawAiSendButton(GpuDevice gpu, SvgIconCache icons, GpuRect rect, ThemePalette theme, bool enabled, Action onClick)
    {
        float radius = rect.Width * 0.5f;
        GpuDraw.FillRoundedRect(gpu, rect, radius, enabled ? theme.Accent : theme.HoverBackground);
        const float iconSize = 14f;
        float offset = (rect.Width - iconSize) * 0.5f;
        icons.DrawIcon("ic_fluent_send_16_regular.svg", rect.X + offset, rect.Y + offset, iconSize,
            enabled ? GpuColor.FromHex(0xFFFFFF) : theme.TextMuted);
        _clickTargets.Add((rect, onClick));
    }

    private void RenderInlineAiBar(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, MainViewModel vm, GpuRect bounds, ThemePalette theme)
    {
        var barW = Math.Clamp(bounds.Width - 64f, 280f, 580f);
        const float barH = 44f;
        var barRect = new GpuRect(
            bounds.X + (bounds.Width - barW) * 0.5f,
            bounds.Y + Math.Min(120f, bounds.Height * 0.22f),
            barW,
            barH);

        GpuDraw.FillNeumorphicRaised(gpu, barRect, 22f, theme, theme.TabActiveBackground, meshOpacity: 0.35f);
        GpuDraw.DrawRoundedRect(gpu, barRect, 22f, theme.Border, 1.25f);

        var badgeRect = new GpuRect(barRect.X + 8f, barRect.Y + 8f, 28f, 28f);
        DrawAiSparkleBadge(gpu, icons, badgeRect, theme, 15f);

        var textRect = new GpuRect(badgeRect.X + 38f, barRect.Y + 12f, barW - 92f, 20f);
        DrawAiTextField(gpu, cache, vm, textRect, "inline_prompt", vm.Harness.InlinePromptText, "Edit with AI", 13.5f, theme);
        _clickTargets.Add((textRect, () =>
        {
            vm.Harness.FocusField("inline_prompt");
            _splitRenderer.ActiveSurface(vm.Workspace)?.ClearFocus();
        }));

        var hasText = !string.IsNullOrEmpty(vm.Harness.InlinePromptText);
        var sendRect = new GpuRect(barRect.X + barW - 36f, barRect.Y + 8f, 28f, 28f);
        DrawAiSendButton(gpu, icons, sendRect, theme, hasText, () =>
        {
            if (!hasText) return;
            var p = vm.Harness.InlinePromptText;
            vm.Harness.InlinePromptText = string.Empty;
            vm.Harness.RunPrompt(p, vm.Harness.InlineSelectionText);
        });
    }

    private void RenderAiSidePanel(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, WallpaperCache wallpapers, MainViewModel vm, GpuRect rect, ThemePalette theme)
    {
        _aiPanelRect = rect;
        GpuDraw.FillRect(gpu, rect, theme.TabActiveBackground);
        GpuDraw.FillMeshOverlay(gpu, rect, theme, 0.25f, 0f);
        GpuDraw.FillRect(gpu, new GpuRect(rect.X, rect.Y, 1f, rect.Height), theme.Border);

        var sessions = vm.Harness.Sessions;
        var activeSession = vm.Harness.ActiveSession;

        var headerRect = new GpuRect(rect.X, rect.Y, rect.Width, 42f);
        var iconCircle = new GpuRect(headerRect.X + 14f, headerRect.Y + 9f, 24f, 24f);
        DrawAiSparkleBadge(gpu, icons, iconCircle, theme, 14f);
        var headerTitle = activeSession.Title.Length > 24 ? activeSession.Title[..24] + "..." : activeSession.Title;
        GpuDraw.DrawText(gpu, cache, headerTitle, new GpuRect(iconCircle.X + 32f, headerRect.Y + 12f, Math.Max(60f, headerRect.Width - 96f), 20f), theme.TextPrimary, 13f, bold: true);
        if (activeSession.IsRunning)
            GpuDraw.FillRoundedRect(gpu, new GpuRect(rect.X + rect.Width - 48f, headerRect.Y + 18f, 6f, 6f), 3f, theme.Accent);

        var newChatBtn = new GpuRect(rect.X + rect.Width - 36f, headerRect.Y + 9f, 24f, 24f);
        GpuDraw.FillInteractiveSurface(gpu, newChatBtn, 5f, theme, false);
        GpuDraw.DrawText(gpu, cache, "+", new GpuRect(newChatBtn.X + 7f, newChatBtn.Y + 2f, 14f, 18f), theme.TextSecondary, 14f);
        _clickTargets.Add((newChatBtn, () =>
        {
            vm.Harness.NewChat();
            _aiChatScrollY = 0f;
        }));

        var attachments = vm.Harness.ActiveAttachments;
        float attStripH = attachments.Count > 0 ? 48f : 0f;
        var hasPanelText = !string.IsNullOrEmpty(vm.Harness.PanelPromptText);
        float promptInnerW = Math.Max(40f, rect.Width - 48f);
        nint promptMeasure = hasPanelText
            ? cache.GetOrCreateLayout(vm.Harness.PanelPromptText, Templnote.Core.Preferences.Instance.SansFont, 13f, promptInnerW, noWrap: false)
            : 0;
        float promptTextH = promptMeasure != 0 && DWriteCom.GetMetrics(promptMeasure, out var pMetrics) >= 0 ? pMetrics.Height : 20f;
        float promptH = Math.Clamp(promptTextH + 8f, 36f, 84f);
        float composerH = 76f + promptH + attStripH;
        var composerRect = new GpuRect(rect.X + 12f, rect.Y + rect.Height - composerH - 12f, rect.Width - 24f, composerH);
        GpuDraw.FillNeumorphicRaised(gpu, composerRect, 12f, theme, theme.TabActiveBackground, meshOpacity: 0.45f);
        GpuDraw.DrawRoundedRect(gpu, composerRect, 12f, theme.Border, 1.25f);

        float contentTopY = composerRect.Y + 10f;
        if (attachments.Count > 0)
        {
            RenderAttachmentStrip(gpu, cache, icons, wallpapers, vm, attachments,
                new GpuRect(composerRect.X + 10f, contentTopY, composerRect.Width - 20f, 42f), theme, allowDismiss: true);
            contentTopY += 48f;
        }

        var docTitle = vm.Workspace.ActiveTab?.Title ?? "No note";
        var docPill = new GpuRect(composerRect.X + 10f, contentTopY, Math.Min(180f, composerRect.Width - 20f), 22f);
        GpuDraw.FillRoundedRect(gpu, docPill, 11f, theme.HoverBackground);
        GpuDraw.DrawRoundedRect(gpu, docPill, 11f, theme.Border, 1f);
        GpuDraw.DrawTextFadeRight(gpu, cache, $"AI  {docTitle}", new GpuRect(docPill.X + 9f, docPill.Y + 3f, docPill.Width - 16f, 16f), theme.TextSecondary, 11f);

        var promptArea = new GpuRect(composerRect.X + 12f, contentTopY + 28f, composerRect.Width - 24f, promptH);
        DrawAiTextField(gpu, cache, vm, promptArea, "panel_prompt", vm.Harness.PanelPromptText, "Ask Templnote AI", 13f, theme, multiline: true);
        _clickTargets.Add((promptArea, () =>
        {
            vm.Harness.FocusField("panel_prompt");
            _splitRenderer.ActiveSurface(vm.Workspace)?.ClearFocus();
        }));

        // '+' Add Context button on bottom-left of composer
        var plusRect = new GpuRect(composerRect.X + 10f, composerRect.Y + composerH - 34f, 24f, 24f);
        if (_aiContextMenuOpen)
            _aiContextMenuRect = new GpuRect(plusRect.X - 2f, plusRect.Y - 116f, 184f, 110f);
        GpuDraw.FillInteractiveSurface(gpu, plusRect, 6f, theme, _aiContextMenuOpen);
        GpuDraw.DrawText(gpu, cache, "+", new GpuRect(plusRect.X + 7f, plusRect.Y + 2f, 14f, 18f),
            _aiContextMenuOpen ? theme.Accent : theme.TextSecondary, 14f);
        _clickTargets.Add((plusRect, () =>
        {
            _aiContextMenuOpen = !_aiContextMenuOpen;
            if (_aiContextMenuOpen) _aiModelPickerOpen = false;
        }));

        // Model picker chip next to '+'
        var shortModel = vm.Harness.GetModelDisplayName();
        var modelChipRect = new GpuRect(composerRect.X + 38f, composerRect.Y + composerH - 33f, Math.Min(156f, composerRect.Width - 142f), 22f);
        var modelChipHt = Program.Motion.Damp("ai.modelchip", modelChipRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
        GpuDraw.FillInteractiveSurface(gpu, modelChipRect, 6f, theme, _aiModelPickerOpen, modelChipHt, drawBorder: _aiModelPickerOpen);
        GpuDraw.DrawTextFadeRight(gpu, cache, shortModel, new GpuRect(modelChipRect.X + 6f, modelChipRect.Y + 3f, modelChipRect.Width - 22f, 16f),
            _aiModelPickerOpen ? theme.Accent : theme.TextSecondary, 11f);
        GpuDraw.DrawText(gpu, cache, "⌄", new GpuRect(modelChipRect.X + modelChipRect.Width - 14f, modelChipRect.Y + 1f, 12f, 16f), theme.TextMuted, 11f);
        _clickTargets.Add((modelChipRect, () =>
        {
            _aiModelPickerOpen = !_aiModelPickerOpen;
            if (_aiModelPickerOpen)
            {
                _aiContextMenuOpen = false;
                _aiModelPickerSearch = string.Empty;
                _aiModelPickerScrollY = 0f;
                var enabled = vm.Harness.GetEnabledModels();
                var activeIdx = -1;
                for (int i = 0; i < enabled.Count; i++)
                {
                    if (string.Equals(enabled[i].Id, vm.Harness.ModelId, StringComparison.OrdinalIgnoreCase) &&
                        string.Equals(enabled[i].Provider, vm.Harness.ModelProvider, StringComparison.OrdinalIgnoreCase))
                    {
                        activeIdx = i;
                        break;
                    }
                }
                _aiModelPickerSelected = Math.Max(0, activeIdx);
            }
        }));

        var modeLabel = vm.Harness.AutoApprove ? "Auto" : "Ask";
        var modeRect = new GpuRect(composerRect.X + composerRect.Width - 94f, composerRect.Y + composerH - 32f, 48f, 22f);
        GpuDraw.FillInteractiveSurface(gpu, modeRect, 6f, theme, vm.Harness.AutoApprove);
        GpuDraw.DrawText(gpu, cache, modeLabel, new GpuRect(modeRect.X + 8f, modeRect.Y + 3f, 34f, 16f), vm.Harness.AutoApprove ? theme.Accent : theme.TextSecondary, 11f, bold: true);
        _clickTargets.Add((modeRect, () =>
        {
            vm.Harness.SetApprovalMode(!vm.Harness.AutoApprove);
        }));

        var sendPanelRect = new GpuRect(composerRect.X + composerRect.Width - 38f, composerRect.Y + composerH - 35f, 28f, 28f);
        if (activeSession.IsRunning)
        {
            GpuDraw.FillRoundedRect(gpu, sendPanelRect, 14f, GpuColor.FromHex(0xEF4444));
            GpuDraw.FillRoundedRect(gpu, new GpuRect(sendPanelRect.X + 9f, sendPanelRect.Y + 9f, 10f, 10f), 2f, GpuColor.FromHex(0xFFFFFF));
            _clickTargets.Add((sendPanelRect, () => vm.Harness.CancelActiveChat()));
        }
        else
        {
            bool canSend = hasPanelText || attachments.Count > 0;
            DrawAiSendButton(gpu, icons, sendPanelRect, theme, canSend, () =>
            {
                if (!canSend) return;
                _aiChatAutoScroll = true;
                var p = vm.Harness.PanelPromptText;
                vm.Harness.PanelPromptText = string.Empty;
                vm.Harness.RunPrompt(p);
            });
        }

        float bodyTop = headerRect.Y + headerRect.Height + 8f;
        if (sessions.Count > 1)
        {
            float sx = rect.X + 12f;
            float sy = headerRect.Y + headerRect.Height + 2f;
            float maxX = rect.X + rect.Width - 12f;
            const float pillH = 22f;
            foreach (var s in sessions)
            {
                bool isActive = s.Id == activeSession.Id;
                var label = s.Title.Length > 15 ? s.Title[..15] + "..." : s.Title;
                float pillW = Math.Clamp(label.Length * 6.4f + 38f, 72f, maxX - (rect.X + 12f));
                if (sx + pillW > maxX && sx > rect.X + 12f)
                {
                    sx = rect.X + 12f;
                    sy += pillH + 4f;
                }
                var pill = new GpuRect(sx, sy, pillW, pillH);
                GpuDraw.FillInteractiveSurface(gpu, pill, 11f, theme, isActive);
                if (isActive)
                    GpuDraw.DrawRoundedRect(gpu, pill, 11f, theme.Accent, 1f);
                else
                    GpuDraw.DrawRoundedRect(gpu, pill, 11f, theme.Border, 1f);

                var dotColor = s.PendingApprovalId is not null
                    ? GpuColor.FromHex(0xF59E0B)
                    : (s.IsRunning ? theme.Accent : theme.TextMuted);
                GpuDraw.FillRoundedRect(gpu, new GpuRect(pill.X + 8f, pill.Y + 8f, 6f, 6f), 3f, dotColor);
                GpuDraw.DrawText(gpu, cache, label, new GpuRect(pill.X + 18f, pill.Y + 3f, pill.Width - 36f, 16f),
                    isActive ? theme.TextPrimary : theme.TextSecondary, 11f, bold: isActive);

                var capturedId = s.Id;
                _clickTargets.Add((pill, () =>
                {
                    vm.Harness.SwitchChat(capturedId);
                    _aiChatScrollY = 0f;
                }));

                var closeBtn = new GpuRect(pill.X + pill.Width - 18f, pill.Y + 3f, 14f, 16f);
                GpuDraw.DrawText(gpu, cache, "×", closeBtn, theme.TextMuted, 11.5f);
                _clickTargets.Add((closeBtn, () =>
                {
                    vm.Harness.CloseChat(capturedId);
                    _aiChatScrollY = 0f;
                }));

                sx += pillW + 6f;
            }
            bodyTop = sy + pillH + 8f;
        }

        var bodyRect = new GpuRect(rect.X + 16f, bodyTop, rect.Width - 32f, Math.Max(40f, composerRect.Y - bodyTop - 8f));
        if (vm.Harness.Messages.Count > 0 || !string.IsNullOrEmpty(vm.Harness.PendingApprovalId))
        {
            GpuDraw.PushClip(gpu, bodyRect);
            try
            {
                float startY = bodyRect.Y + 4f - Math.Clamp(_aiChatScrollY, 0f, Math.Max(0f, _aiChatMaxScroll));
                float y = startY;
                foreach (var msg in vm.Harness.Messages)
                {
                    if (string.IsNullOrEmpty(msg.Text)) continue;
                    if (msg.Role == "tool")
                    {
                        var pill = new GpuRect(bodyRect.X, y, Math.Min(bodyRect.Width, msg.Text.Length * 7f + 42f), 24f);
                        GpuDraw.FillRoundedRect(gpu, pill, 12f, theme.HoverBackground);
                        GpuDraw.DrawRoundedRect(gpu, pill, 12f, theme.Border, 1f);
                        icons.DrawIcon("ic_fluent_sparkle_16_regular.svg", pill.X + 8f, pill.Y + 5f, 13f, theme.Accent);
                        GpuDraw.DrawText(gpu, cache, msg.Text, new GpuRect(pill.X + 26f, pill.Y + 4f, pill.Width - 34f, 16f), theme.TextSecondary, 11f);
                        var capturedMsg = msg;
                        _clickTargets.Add((pill, () => capturedMsg.Expanded = !capturedMsg.Expanded));
                        y += 28f;

                        if (msg.Expanded && !string.IsNullOrWhiteSpace(msg.Details))
                        {
                            var dLayout = cache.GetOrCreateLayout(msg.Details, Templnote.Core.Preferences.Instance.CodeFont, 11f, Math.Max(40f, bodyRect.Width - 20f), noWrap: false);
                            float dH = DWriteCom.GetMetrics(dLayout, out var dm) >= 0 ? Math.Max(18f, dm.Height) : 20f;
                            var dRect = new GpuRect(bodyRect.X + 6f, y, bodyRect.Width - 12f, dH + 12f);
                            GpuDraw.FillRoundedRect(gpu, dRect, 6f, theme.HoverBackground);
                            GpuDraw.DrawText(gpu, cache, msg.Details, new GpuRect(dRect.X + 8f, dRect.Y + 6f, dRect.Width - 16f, dH + 2f), theme.TextMuted, 11f, fontFamily: Templnote.Core.Preferences.Instance.CodeFont, ellipsis: false);
                            y += dRect.Height + 6f;
                        }
                        continue;
                    }

                    if (msg.Role == "user")
                    {
                        var layout = cache.GetOrCreateLayout(msg.Text, Templnote.Core.Preferences.Instance.SansFont, 12.5f, Math.Max(40f, bodyRect.Width - 20f), noWrap: false);
                        float textH = DWriteCom.GetMetrics(layout, out var metrics) >= 0 ? Math.Max(18f, metrics.Height) : 20f;
                        float attH = msg.Attachments.Count > 0 ? 46f : 0f;
                        var bubble = new GpuRect(bodyRect.X, y, bodyRect.Width, textH + 16f + attH);
                        GpuDraw.FillRoundedRect(gpu, bubble, 10f, theme.HoverBackground);
                        GpuDraw.DrawRoundedRect(gpu, bubble, 10f, theme.Border, 1f);
                        if (msg.Attachments.Count > 0)
                        {
                            RenderAttachmentStrip(gpu, cache, icons, wallpapers, vm, msg.Attachments,
                                new GpuRect(bubble.X + 10f, bubble.Y + 8f, bubble.Width - 20f, 40f), theme, allowDismiss: false);
                        }
                        GpuDraw.DrawText(gpu, cache, msg.Text, new GpuRect(bubble.X + 10f, bubble.Y + 8f + attH, bubble.Width - 20f, textH + 2f), theme.TextPrimary, 12.5f, ellipsis: false);
                        y += bubble.Height + 10f;
                        continue;
                    }

                    // Assistant message: split on ``` fenced code blocks
                    var segments = msg.Text.Split("```");
                    for (int s = 0; s < segments.Length; s++)
                    {
                        var seg = segments[s].Trim('\r', '\n');
                        if (string.IsNullOrEmpty(seg)) continue;
                        bool isCode = (s % 2) == 1;
                        if (isCode)
                        {
                            var nl = seg.IndexOf('\n');
                            var codeBody = nl >= 0 && nl < 20 && !seg[..nl].Contains(' ') ? seg[(nl + 1)..] : seg;
                            var cLayout = cache.GetOrCreateLayout(codeBody, Templnote.Core.Preferences.Instance.CodeFont, 11.5f, Math.Max(40f, bodyRect.Width - 20f), noWrap: false);
                            float cH = DWriteCom.GetMetrics(cLayout, out var cm) >= 0 ? Math.Max(20f, cm.Height) : 24f;
                            var card = new GpuRect(bodyRect.X, y, bodyRect.Width, cH + 28f);
                            GpuDraw.FillRoundedRect(gpu, card, 8f, theme.HoverBackground);
                            GpuDraw.DrawRoundedRect(gpu, card, 8f, theme.Border, 1f);

                            var copyRect = new GpuRect(card.X + card.Width - 48f, card.Y + 4f, 42f, 18f);
                            GpuDraw.FillRoundedRect(gpu, copyRect, 4f, theme.TabActiveBackground);
                            GpuDraw.DrawText(gpu, cache, "Copy", new GpuRect(copyRect.X + 7f, copyRect.Y + 2f, 32f, 14f), theme.Accent, 10.5f, bold: true);
                            var capturedCode = codeBody;
                            _clickTargets.Add((copyRect, () =>
                            {
                                Win32.SetClipboardText(Program.WindowHandle, capturedCode);
                                vm.StatusNotification = "Copied code to clipboard";
                            }));

                            GpuDraw.DrawText(gpu, cache, codeBody, new GpuRect(card.X + 10f, card.Y + 24f, card.Width - 20f, cH + 2f), theme.TextPrimary, 11.5f, fontFamily: Templnote.Core.Preferences.Instance.CodeFont, ellipsis: false);
                            y += card.Height + 8f;
                        }
                        else if (seg.TrimStart().StartsWith("[Error]", StringComparison.Ordinal))
                        {
                            var errLayout = cache.GetOrCreateLayout(seg, Templnote.Core.Preferences.Instance.SansFont, 12f, Math.Max(40f, bodyRect.Width - 20f), noWrap: false);
                            float errH = DWriteCom.GetMetrics(errLayout, out var em) >= 0 ? Math.Max(18f, em.Height) : 20f;
                            var errCard = new GpuRect(bodyRect.X, y, bodyRect.Width, errH + 16f);
                            GpuDraw.FillRoundedRect(gpu, errCard, 8f, new GpuColor(0.94f, 0.27f, 0.27f, 0.14f));
                            GpuDraw.DrawRoundedRect(gpu, errCard, 8f, GpuColor.FromHex(0xEF4444), 1f);
                            GpuDraw.DrawText(gpu, cache, seg, new GpuRect(errCard.X + 10f, errCard.Y + 8f, errCard.Width - 20f, errH + 2f), theme.TextPrimary, 12f, ellipsis: false);
                            y += errCard.Height + 10f;
                        }
                        else
                        {
                            y = RenderAssistantMarkdownSegment(gpu, cache, seg, bodyRect.X + 2f, y, bodyRect.Width - 4f, theme);
                        }
                    }

                    if (!activeSession.IsRunning && !string.IsNullOrWhiteSpace(msg.Text))
                    {
                        var copyMsgRect = new GpuRect(bodyRect.X + 2f, y - 4f, 44f, 18f);
                        GpuDraw.FillInteractiveSurface(gpu, copyMsgRect, 4f, theme, false);
                        GpuDraw.DrawText(gpu, cache, "Copy", new GpuRect(copyMsgRect.X + 8f, copyMsgRect.Y + 2f, 30f, 14f), theme.TextMuted, 10.5f);
                        var capturedText = msg.Text;
                        _clickTargets.Add((copyMsgRect, () =>
                        {
                            Win32.SetClipboardText(Program.WindowHandle, capturedText);
                            vm.StatusNotification = "Copied response to clipboard";
                        }));
                        y += 22f;
                    }
                }

                if (!string.IsNullOrEmpty(vm.Harness.PendingApprovalId))
                {
                    var card = new GpuRect(bodyRect.X, y + 4f, bodyRect.Width, 96f);
                    GpuDraw.FillNeumorphicRaised(gpu, card, 10f, theme, theme.TabActiveBackground, meshOpacity: 0.45f);
                    GpuDraw.DrawRoundedRect(gpu, card, 10f, theme.Accent, 1.25f);
                    GpuDraw.DrawText(gpu, cache, $"Allow {vm.Harness.PendingApprovalTool}?", new GpuRect(card.X + 12f, card.Y + 12f, card.Width - 24f, 22f), theme.TextPrimary, 13f, bold: true);

                    var appBtn = new GpuRect(card.X + 12f, card.Y + 48f, 84f, 28f);
                    GpuDraw.FillRoundedRect(gpu, appBtn, 6f, theme.Accent);
                    GpuDraw.DrawText(gpu, cache, "Allow", new GpuRect(appBtn.X + 24f, appBtn.Y + 5f, 50f, 18f), GpuColor.FromHex(0xFFFFFF), 12f, bold: true);
                    _clickTargets.Add((appBtn, () => vm.Harness.RespondApproval(true)));

                    var decBtn = new GpuRect(card.X + 106f, card.Y + 48f, 84f, 28f);
                    GpuDraw.FillRoundedRect(gpu, decBtn, 6f, theme.HoverBackground);
                    GpuDraw.DrawRoundedRect(gpu, decBtn, 6f, theme.Border, 1f);
                    GpuDraw.DrawText(gpu, cache, "Deny", new GpuRect(decBtn.X + 24f, decBtn.Y + 5f, 50f, 18f), theme.TextPrimary, 12f);
                    _clickTargets.Add((decBtn, () => vm.Harness.RespondApproval(false)));
                    y += 106f;
                }

                float totalContentH = y - startY;
                _aiChatMaxScroll = Math.Max(0f, totalContentH - bodyRect.Height + 16f);
                if (_aiChatAutoScroll) _aiChatScrollY = _aiChatMaxScroll;
            }
            finally
            {
                GpuDraw.PopClip(gpu);
            }
        }
        else
        {
            float y = bodyRect.Y + Math.Max(16f, (bodyRect.Height - 210f) * 0.5f);
            var bigBadge = new GpuRect(bodyRect.X, y, 42f, 42f);
            DrawAiSparkleBadge(gpu, icons, bigBadge, theme, 20f);

            y += 56f;
            GpuDraw.DrawText(gpu, cache, "How can I help you today?", new GpuRect(bodyRect.X, y, bodyRect.Width, 24f), theme.TextPrimary, 15f, bold: true);
            y += 32f;

            var suggestions = new[]
            {
                "Summarize this page",
                "Translate this page",
                "Analyze for insights",
                "Create a task tracker"
            };
            foreach (var sug in suggestions)
            {
                var row = new GpuRect(bodyRect.X, y, bodyRect.Width, 28f);
                bool blockedByMenu = _aiContextMenuOpen && _aiContextMenuRect.Contains(_hoverX, _hoverY);
                var ht = Program.Motion.Damp($"ai.sug.{sug}", !blockedByMenu && row.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
                GpuDraw.FillInteractiveSurface(gpu, row, 6f, theme, false, ht);
                GpuDraw.DrawText(gpu, cache, sug, new GpuRect(row.X + 8f, row.Y + 5f, row.Width - 16f, 18f), theme.TextSecondary, 12.5f);
                var captured = sug;
                _clickTargets.Add((row, () => vm.Harness.RunPrompt(captured)));
                y += 30f;
            }
        }

        if (_aiModelPickerOpen)
        {
            var enabledModels = vm.Harness.GetEnabledModels();
            var q = _aiModelPickerSearch.Trim();
            var filtered = string.IsNullOrEmpty(q)
                ? enabledModels
                : enabledModels.Where(m => m.Name.Contains(q, StringComparison.OrdinalIgnoreCase) || m.Id.Contains(q, StringComparison.OrdinalIgnoreCase)).ToList();

            float pickerW = Math.Min(296f, rect.Width - 20f);
            float nameColW = Math.Max(80f, pickerW - 102f);
            _aiModelPickerRowBounds.Clear();
            float totalListH = 0f;
            foreach (var m in filtered)
            {
                var ml = cache.GetOrCreateLayout(m.Name, Templnote.Core.Preferences.Instance.SansFont, 11.5f, nameColW, noWrap: false);
                float mh = DWriteCom.GetMetrics(ml, out var mm) >= 0 ? mm.Height : 16f;
                float rh = Math.Clamp(mh + 10f, 26f, 44f);
                _aiModelPickerRowBounds.Add((totalListH, rh));
                totalListH += rh + 2f;
            }

            float headerAndSearchH = enabledModels.Count > 0 ? 46f : 32f;
            float listH = filtered.Count == 0 ? 44f : Math.Min(260f, Math.Max(32f, totalListH));
            _aiModelPickerListHeight = listH;
            _aiModelPickerMaxScroll = Math.Max(0f, totalListH - listH);
            _aiModelPickerScrollY = Math.Clamp(_aiModelPickerScrollY, 0f, _aiModelPickerMaxScroll);

            float pickerH = headerAndSearchH + listH + 8f;
            float pickerX = Math.Max(rect.X + 8f, Math.Min(composerRect.X + 8f, rect.X + rect.Width - pickerW - 8f));
            float pickerY = Math.Max(rect.Y + 48f, modelChipRect.Y - pickerH - 6f);
            var pickerRect = new GpuRect(pickerX, pickerY, pickerW, pickerH);
            _aiModelPickerRect = pickerRect;

            GpuDraw.FillRoundedRect(gpu, pickerRect, 10f, theme.SurfaceBackground with { A = 1f });
            GpuDraw.FillNeumorphicRaised(gpu, pickerRect, 10f, theme, theme.TabActiveBackground with { A = 1f }, meshOpacity: 0.45f);
            GpuDraw.DrawRoundedRect(gpu, pickerRect, 10f, theme.Border, 1.25f);

            if (enabledModels.Count == 0)
            {
                GpuDraw.DrawText(gpu, cache, "Models", new GpuRect(pickerRect.X + 12f, pickerRect.Y + 8f, pickerRect.Width - 24f, 16f), theme.TextMuted, 11f);
                var goSettingsRect = new GpuRect(pickerRect.X + 6f, pickerRect.Y + 28f, pickerRect.Width - 12f, 36f);
                var goHt = Program.Motion.Damp("ai.mpick.empty", goSettingsRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
                GpuDraw.FillInteractiveSurface(gpu, goSettingsRect, 6f, theme, false, goHt);
                GpuDraw.DrawText(gpu, cache, "Configure providers & models in Settings", new GpuRect(goSettingsRect.X + 8f, goSettingsRect.Y + 9f, goSettingsRect.Width - 16f, 18f), theme.Accent, 11.5f);
                _clickTargets.Add((goSettingsRect, () =>
                {
                    _aiModelPickerOpen = false;
                    _activePage = AppPageKind.Settings;
                    _settingsSection = vm.Harness.HasSavedApiKey ? "Models" : "Providers";
                    _settingsScrollTarget = 0f;
                }));
            }
            else
            {
                var searchRect = new GpuRect(pickerRect.X + 8f, pickerRect.Y + 8f, pickerRect.Width - 16f, 28f);
                GpuDraw.FillRoundedRect(gpu, searchRect, 6f, theme.SurfaceBackground with { A = 1f });
                GpuDraw.DrawRoundedRect(gpu, searchRect, 6f, theme.Accent, 1f);
                GpuDraw.DrawText(gpu, cache, "⌕", new GpuRect(searchRect.X + 8f, searchRect.Y + 5f, 14f, 18f), theme.TextMuted, 12.5f);
                GpuDraw.DrawTextFadeRight(gpu, cache,
                    _aiModelPickerSearch.Length == 0 ? "Search models (↑↓ Enter)" : _aiModelPickerSearch,
                    new GpuRect(searchRect.X + 24f, searchRect.Y + 6f, searchRect.Width - 32f, 16f),
                    _aiModelPickerSearch.Length == 0 ? theme.TextMuted : theme.TextPrimary, 11.5f);

                var listViewport = new GpuRect(pickerRect.X + 4f, pickerRect.Y + headerAndSearchH, pickerRect.Width - 8f, listH);
                if (filtered.Count == 0)
                {
                    GpuDraw.DrawText(gpu, cache, "No matching models", new GpuRect(listViewport.X + 10f, listViewport.Y + 12f, listViewport.Width - 20f, 18f), theme.TextMuted, 11.5f);
                }
                else
                {
                    _aiModelPickerSelected = Math.Clamp(_aiModelPickerSelected, 0, filtered.Count - 1);
                    GpuDraw.PushClip(gpu, listViewport);
                    try
                    {
                        float scrollW = _aiModelPickerMaxScroll > 0f ? 6f : 0f;
                        for (int i = 0; i < filtered.Count; i++)
                        {
                            var (relY, rowH) = _aiModelPickerRowBounds[i];
                            float drawY = listViewport.Y + relY - _aiModelPickerScrollY;
                            if (drawY + rowH < listViewport.Y || drawY > listViewport.Y + listViewport.Height)
                                continue;

                            var m = filtered[i];
                            bool isSel = string.Equals(vm.Harness.ModelId, m.Id, StringComparison.OrdinalIgnoreCase) &&
                                         string.Equals(vm.Harness.ModelProvider, m.Provider, StringComparison.OrdinalIgnoreCase);
                            bool isKeySel = i == _aiModelPickerSelected;

                            var itemRect = new GpuRect(listViewport.X + 2f, drawY, listViewport.Width - 4f - scrollW, rowH);
                            var ht = Program.Motion.Damp($"ai.mpick.{m.Provider}.{m.Id}", itemRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
                            GpuDraw.FillInteractiveSurface(gpu, itemRect, 6f, theme, isKeySel || isSel, ht);

                            if (isSel)
                                GpuDraw.DrawText(gpu, cache, "✓", new GpuRect(itemRect.X + 6f, itemRect.Y + 5f, 14f, 16f), theme.Accent, 11.5f, bold: true);

                            GpuDraw.DrawText(gpu, cache, m.Name, new GpuRect(itemRect.X + 22f, itemRect.Y + 5f, nameColW, rowH - 8f),
                                isSel ? theme.Accent : theme.TextPrimary, 11.5f, bold: isSel, ellipsis: false);

                            var provTag = m.Provider == "google" ? "Google" : "OpenRouter";
                            GpuDraw.DrawText(gpu, cache, provTag, new GpuRect(itemRect.X + itemRect.Width - 62f, itemRect.Y + 6f, 56f, 14f), theme.TextMuted, 10f);

                            var capM = m;
                            var hitRect = new GpuRect(
                                itemRect.X,
                                Math.Max(itemRect.Y, listViewport.Y),
                                itemRect.Width,
                                Math.Min(itemRect.Y + itemRect.Height, listViewport.Y + listViewport.Height) - Math.Max(itemRect.Y, listViewport.Y));
                            if (hitRect.Height > 0f)
                            {
                                _clickTargets.Add((hitRect, () =>
                                {
                                    vm.Harness.SelectModel(capM.Provider, capM.Id);
                                    _aiModelPickerOpen = false;
                                }));
                            }
                        }
                    }
                    finally
                    {
                        GpuDraw.PopClip(gpu);
                    }

                    if (_aiModelPickerMaxScroll > 0f)
                    {
                        float trackH = listViewport.Height - 4f;
                        float thumbH = Math.Max(20f, trackH * (listH / totalListH));
                        float thumbY = listViewport.Y + 2f + (_aiModelPickerScrollY / _aiModelPickerMaxScroll) * (trackH - thumbH);
                        GpuDraw.FillRoundedRect(gpu, new GpuRect(listViewport.X + listViewport.Width - 5f, thumbY, 3f, thumbH), 1.5f, theme.Border);
                    }
                }
            }
        }
        if (_aiContextMenuOpen)
        {
            var menuRect = _aiContextMenuRect;
            GpuDraw.FillRoundedRect(gpu, menuRect, 10f, theme.SurfaceBackground with { A = 1f });
            GpuDraw.FillNeumorphicRaised(gpu, menuRect, 10f, theme, theme.TabActiveBackground with { A = 1f }, meshOpacity: 0.45f);
            GpuDraw.DrawRoundedRect(gpu, menuRect, 10f, theme.Border, 1.25f);
            GpuDraw.DrawText(gpu, cache, "Add Context", new GpuRect(menuRect.X + 12f, menuRect.Y + 8f, menuRect.Width - 24f, 16f), theme.TextMuted, 11f);

            var items = new (string Label, string Icon, Action OnClick)[]
            {
                ("Files", "ic_fluent_document_16_regular.svg", () =>
                {
                    _aiContextMenuOpen = false;
                    var picked = Win32.PickFiles(Program.WindowHandle);
                    if (picked.Length > 0) vm.Harness.AddAttachments(picked);
                }),
                ("Folder", "ic_fluent_folder_16_regular.svg", () =>
                {
                    _aiContextMenuOpen = false;
                    var dir = Win32.PickFolder(Program.WindowHandle);
                    if (!string.IsNullOrEmpty(dir)) vm.Harness.AddAttachments([dir]);
                }),
                ("Active Note", "ic_fluent_sparkle_16_regular.svg", () =>
                {
                    _aiContextMenuOpen = false;
                    if (vm.ActiveDocument?.DocumentPath is string p) vm.Harness.AddAttachments([p]);
                })
            };

            float my = menuRect.Y + 28f;
            foreach (var (label, icon, onClick) in items)
            {
                var itemRect = new GpuRect(menuRect.X + 6f, my, menuRect.Width - 12f, 24f);
                var ht = Program.Motion.Damp($"ai.ctx.{label}", itemRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
                GpuDraw.FillInteractiveSurface(gpu, itemRect, 6f, theme, false, ht);
                icons.DrawIcon(icon, itemRect.X + 8f, itemRect.Y + 5f, 14f, theme.TextSecondary);
                GpuDraw.DrawText(gpu, cache, label, new GpuRect(itemRect.X + 28f, itemRect.Y + 4f, itemRect.Width - 36f, 16f), theme.TextPrimary, 12f);
                _clickTargets.Add((itemRect, onClick));
                my += 26f;
            }
        }
    }

    private unsafe void RenderAttachmentStrip(
        GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, WallpaperCache wallpapers, MainViewModel vm,
        IReadOnlyList<HarnessAttachment> attachments, GpuRect rect, ThemePalette theme, bool allowDismiss)
    {
        GpuDraw.PushClip(gpu, rect);
        try
        {
            float x = rect.X;
            foreach (var att in attachments)
            {
                if (x >= rect.X + rect.Width - 20f) break;
                var capturedPath = att.Path;
                if (att.Kind == "image")
                {
                    var thumb = new GpuRect(x, rect.Y, 40f, 40f);
                    GpuDraw.FillRoundedRect(gpu, thumb, 8f, theme.HoverBackground);
                    wallpapers.DrawThumbnail(att.Path, new GpuRect(thumb.X + 1f, thumb.Y + 1f, thumb.Width - 2f, thumb.Height - 2f));
                    GpuDraw.DrawRoundedRect(gpu, thumb, 8f, theme.Border, 1f);
                    if (allowDismiss)
                    {
                        var dismiss = new GpuRect(thumb.X + thumb.Width - 15f, thumb.Y + 2f, 13f, 13f);
                        GpuDraw.FillRoundedRect(gpu, dismiss, 6.5f, theme.TabActiveBackground);
                        GpuDraw.DrawText(gpu, cache, "×", new GpuRect(dismiss.X + 3f, dismiss.Y - 1f, 10f, 14f), theme.TextPrimary, 10.5f, bold: true);
                        _clickTargets.Add((dismiss, () => vm.Harness.RemoveAttachment(capturedPath)));
                    }
                    _clickTargets.Add((thumb, () => _previewImagePath = capturedPath));
                    x += 46f;
                }
                else
                {
                    float pillW = Math.Min(132f, Math.Max(74f, att.Name.Length * 6.5f + (allowDismiss ? 44f : 28f)));
                    var pill = new GpuRect(x, rect.Y + 7f, pillW, 26f);
                    GpuDraw.FillInteractiveSurface(gpu, pill, 13f, theme, false);
                    GpuDraw.DrawRoundedRect(gpu, pill, 13f, theme.Border, 1f);
                    var icon = att.Kind == "folder" ? "ic_fluent_folder_16_regular.svg" : "ic_fluent_document_16_regular.svg";
                    icons.DrawIcon(icon, pill.X + 7f, pill.Y + 6f, 13f, theme.TextSecondary);
                    float textW = pill.Width - (allowDismiss ? 42f : 28f);
                    GpuDraw.DrawTextFadeRight(gpu, cache, att.Name, new GpuRect(pill.X + 23f, pill.Y + 5f, Math.Max(16f, textW), 16f), theme.TextPrimary, 11f);
                    if (allowDismiss)
                    {
                        var dismiss = new GpuRect(pill.X + pill.Width - 18f, pill.Y + 5f, 14f, 16f);
                        GpuDraw.DrawText(gpu, cache, "×", dismiss, theme.TextMuted, 11.5f);
                        _clickTargets.Add((dismiss, () => vm.Harness.RemoveAttachment(capturedPath)));
                    }
                    x += pillW + 6f;
                }
            }
        }
        finally
        {
            GpuDraw.PopClip(gpu);
        }
    }

    private static float RenderAssistantMarkdownSegment(
        GpuDevice gpu, TextLayoutCache cache, string text, float x, float y, float width, ThemePalette theme)
    {
        var lines = text.Replace("\r\n", "\n").Split('\n');
        foreach (var rawLine in lines)
        {
            var line = rawLine.TrimEnd();
            if (string.IsNullOrWhiteSpace(line))
            {
                y += 6f;
                continue;
            }
            var trimmed = line.TrimStart();
            bool bold = false;
            float fontSize = 12.5f;
            float indent = 0f;
            string display = trimmed;

            if (trimmed.StartsWith("### ", StringComparison.Ordinal))
            {
                bold = true;
                fontSize = 13f;
                display = trimmed[4..];
            }
            else if (trimmed.StartsWith("## ", StringComparison.Ordinal))
            {
                bold = true;
                fontSize = 14f;
                display = trimmed[3..];
            }
            else if (trimmed.StartsWith("# ", StringComparison.Ordinal))
            {
                bold = true;
                fontSize = 15f;
                display = trimmed[2..];
            }
            else if (trimmed.StartsWith("- ", StringComparison.Ordinal) || trimmed.StartsWith("* ", StringComparison.Ordinal))
            {
                indent = 10f;
                display = "•  " + trimmed[2..];
            }

            display = display.Replace("**", string.Empty).Replace("`", string.Empty);
            float drawW = Math.Max(40f, width - indent);
            var layout = cache.GetOrCreateLayout(display, Templnote.Core.Preferences.Instance.SansFont, fontSize, drawW, bold: bold, noWrap: false);
            float h = DWriteCom.GetMetrics(layout, out var m) >= 0 ? Math.Max(16f, m.Height) : 18f;
            GpuDraw.DrawText(gpu, cache, display, new GpuRect(x + indent, y, drawW, h + 2f), theme.TextPrimary, fontSize, bold: bold, ellipsis: false);
            y += h + 4f;
        }
        return y + 6f;
    }

    private void RenderImageLightbox(GpuDevice gpu, TextLayoutCache cache, WallpaperCache wallpaper, float width, float height, ThemePalette theme)
    {
        GpuDraw.FillRect(gpu, new GpuRect(0, 0, width, height), new GpuColor(0f, 0f, 0f, 0.65f));
        float modalW = Math.Min(760f, width - 80f);
        float modalH = Math.Min(560f, height - 80f);
        var modal = new GpuRect((width - modalW) * 0.5f, (height - modalH) * 0.5f, modalW, modalH);
        _previewImageModalRect = modal;

        GpuDraw.FillRoundedRect(gpu, modal, 14f, theme.TabActiveBackground with { A = 0.98f });
        GpuDraw.FillNeumorphicRaised(gpu, modal, 14f, theme, theme.TabActiveBackground with { A = 0.98f }, meshOpacity: 0.4f);
        GpuDraw.DrawRoundedRect(gpu, modal, 14f, theme.Border, 1.25f);

        var name = Path.GetFileName(_previewImagePath) ?? "Image";
        GpuDraw.DrawTextFadeRight(gpu, cache, name, new GpuRect(modal.X + 16f, modal.Y + 12f, modal.Width - 60f, 20f), theme.TextPrimary, 13f, bold: true);

        var closeBtn = new GpuRect(modal.X + modal.Width - 34f, modal.Y + 10f, 24f, 24f);
        GpuDraw.FillInteractiveSurface(gpu, closeBtn, 6f, theme, false);
        GpuDraw.DrawText(gpu, cache, "×", new GpuRect(closeBtn.X + 7f, closeBtn.Y + 2f, 14f, 18f), theme.TextPrimary, 14f);
        _clickTargets.Add((closeBtn, () => _previewImagePath = null));

        var imgRect = new GpuRect(modal.X + 16f, modal.Y + 42f, modal.Width - 32f, modal.Height - 58f);
        if (!wallpaper.DrawImageFit(_previewImagePath, imgRect))
            GpuDraw.DrawText(gpu, cache, "Unable to load image preview.", new GpuRect(imgRect.X + 12f, imgRect.Y + 12f, imgRect.Width - 24f, 22f), theme.TextMuted, 12.5f);
    }

    private void RenderTrashModal(GpuDevice gpu, TextLayoutCache cache, MainViewModel vm, float width, float height, ThemePalette theme)
    {
        GpuDraw.FillRect(gpu, new GpuRect(0, 0, width, height), new GpuColor(0f, 0f, 0f, 0.65f));
        const float modalW = 560f;
        const float modalH = 420f;
        var rect = new GpuRect((width - modalW) * 0.5f, (height - modalH) * 0.5f, modalW, modalH);
        _trashRect = rect;
        GpuDraw.FillRoundedRect(gpu, rect, 12f, theme.SurfaceBackground with { A = 1f });
        GpuDraw.FillNeumorphicRaised(gpu, rect, 12f, theme, theme.TabActiveBackground with { A = 1f }, meshOpacity: 0.45f);
        GpuDraw.DrawRoundedRect(gpu, rect, 12f, theme.Border, 1.25f);

        var entries = Templnote.Core.TrashStore.List();
        GpuDraw.DrawText(gpu, cache, $"Trash ({entries.Count})", new GpuRect(rect.X + 16f, rect.Y + 14f, 260f, 22f), theme.TextPrimary, 14f, bold: true);
        var closeRect = new GpuRect(rect.X + modalW - 36f, rect.Y + 12f, 24f, 24f);
        GpuDraw.DrawText(gpu, cache, "×", new GpuRect(closeRect.X + 6f, closeRect.Y + 2f, 14f, 18f), theme.TextSecondary, 14f);
        _clickTargets.Add((closeRect, () => _trashOpen = false));

        float y = rect.Y + 48f;
        if (entries.Count == 0)
        {
            GpuDraw.DrawText(gpu, cache, "Trash is empty. Deleted pages and folders land here first.",
                new GpuRect(rect.X + 16f, y, modalW - 32f, 20f), theme.TextMuted, 12.5f);
            return;
        }

        foreach (var entry in entries.Take(9))
        {
            var row = new GpuRect(rect.X + 14f, y, modalW - 28f, 40f);
            GpuDraw.FillInteractiveSurface(gpu, row, 6f, theme, false);
            GpuDraw.DrawText(gpu, cache, entry.Name, new GpuRect(row.X + 10f, row.Y + 5f, row.Width - 170f, 16f), theme.TextPrimary, 12f, bold: true);
            GpuDraw.DrawText(gpu, cache, entry.OriginalPath, new GpuRect(row.X + 10f, row.Y + 23f, row.Width - 170f, 14f), theme.TextMuted, 10.5f);
            var restoreBtn = new GpuRect(row.X + row.Width - 150f, row.Y + 8f, 66f, 24f);
            GpuDraw.FillRoundedRect(gpu, restoreBtn, 5f, theme.Accent);
            GpuDraw.DrawText(gpu, cache, "Restore", new GpuRect(restoreBtn.X + 8f, restoreBtn.Y + 4f, 52f, 16f), GpuColor.FromHex(0xFFFFFF), 11f, bold: true);
            var delBtn = new GpuRect(row.X + row.Width - 78f, row.Y + 8f, 70f, 24f);
            GpuDraw.FillRoundedRect(gpu, delBtn, 5f, theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, "Delete", new GpuRect(delBtn.X + 10f, delBtn.Y + 4f, 52f, 16f), GpuColor.FromHex(0xEF4444), 11f, bold: true);
            var capturedId = entry.Id;
            _clickTargets.Add((restoreBtn, () => vm.RestoreTrashEntry(capturedId)));
            _clickTargets.Add((delBtn, () => vm.DeleteTrashPermanently(capturedId)));
            y += 44f;
        }
        if (entries.Count > 9)
            GpuDraw.DrawText(gpu, cache, $"+{entries.Count - 9} more in trash",
                new GpuRect(rect.X + 16f, y + 2f, 300f, 16f), theme.TextMuted, 11f);
    }

    private void RenderVersionHistoryModal(GpuDevice gpu, TextLayoutCache cache, MainViewModel vm, float width, float height, ThemePalette theme)
    {
        GpuDraw.FillRect(gpu, new GpuRect(0, 0, width, height), new GpuColor(0f, 0f, 0f, 0.65f));
        const float modalW = 460f;
        var modalH = _versionDiffLines is not null ? 560f : 380f;
        var rect = new GpuRect((width - modalW) * 0.5f, (height - modalH) * 0.5f, modalW, modalH);
        _versionHistoryModalRect = rect;
        GpuDraw.FillRoundedRect(gpu, rect, 12f, theme.SurfaceBackground with { A = 1f });
        GpuDraw.FillNeumorphicRaised(gpu, rect, 12f, theme, theme.TabActiveBackground with { A = 1f }, meshOpacity: 0.45f);
        GpuDraw.DrawRoundedRect(gpu, rect, 12f, theme.Border, 1.25f);

        GpuDraw.DrawText(gpu, cache, "Version History (Ctrl+Shift+H)", new GpuRect(rect.X + 16f, rect.Y + 14f, 260f, 22f), theme.TextPrimary, 14f, bold: true);
        var nameBtn = new GpuRect(rect.X + modalW - 170f, rect.Y + 12f, 96f, 24f);
        GpuDraw.FillRoundedRect(gpu, nameBtn, 5f, theme.HoverBackground);
        GpuDraw.DrawText(gpu, cache, "Name version", new GpuRect(nameBtn.X + 8f, nameBtn.Y + 4f, 84f, 16f), theme.TextPrimary, 11f, bold: true);
        _clickTargets.Add((nameBtn, () => { _versionNamingActive = true; _versionNameInput = string.Empty; }));
        var closeRect = new GpuRect(rect.X + modalW - 36f, rect.Y + 12f, 24f, 24f);
        GpuDraw.DrawText(gpu, cache, "×", new GpuRect(closeRect.X + 6f, closeRect.Y + 2f, 14f, 18f), theme.TextSecondary, 14f);
        _clickTargets.Add((closeRect, () => _versionHistoryOpen = false));

        if (_versionNamingActive)
        {
            var inputRect = new GpuRect(rect.X + 14f, rect.Y + 46f, modalW - 110f, 28f);
            GpuDraw.FillRoundedRect(gpu, inputRect, 6f, theme.SurfaceBackground);
            GpuDraw.DrawRoundedRect(gpu, inputRect, 6f, theme.Accent, 1.25f);
            GpuDraw.DrawText(gpu, cache, _versionNameInput.Length > 0 ? _versionNameInput : "Version name…",
                new GpuRect(inputRect.X + 10f, inputRect.Y + 6f, inputRect.Width - 16f, 16f),
                _versionNameInput.Length > 0 ? theme.TextPrimary : theme.TextMuted, 12f);
            var saveBtn = new GpuRect(inputRect.X + inputRect.Width + 8f, inputRect.Y, 84f, 28f);
            GpuDraw.FillRoundedRect(gpu, saveBtn, 6f, theme.Accent);
            GpuDraw.DrawText(gpu, cache, "Save", new GpuRect(saveBtn.X + 22f, saveBtn.Y + 6f, 44f, 16f), GpuColor.FromHex(0xFFFFFF), 11.5f, bold: true);
            _clickTargets.Add((saveBtn, () =>
            {
                vm.CreateNamedVersion(_versionNameInput);
                _versionNamingActive = false;
                _versionNameInput = string.Empty;
            }));
        }

        var versions = vm.ActiveDocumentVersions();
        float y = rect.Y + (_versionNamingActive ? 84f : 48f);
        if (versions.Count == 0)
        {
            GpuDraw.DrawText(gpu, cache, "No saved snapshots for this document.", new GpuRect(rect.X + 16f, y, modalW - 32f, 20f), theme.TextMuted, 12.5f);
            return;
        }

        foreach (var v in versions.Take(8))
        {
            var row = new GpuRect(rect.X + 14f, y, modalW - 28f, 36f);
            GpuDraw.FillInteractiveSurface(gpu, row, 6f, theme, false);
            var who = string.IsNullOrWhiteSpace(v.Actor?.DisplayName) ? "User" : v.Actor.DisplayName;
            var label = $"r{v.Revision} • {who} • {v.Label}";
            GpuDraw.DrawText(gpu, cache, label, new GpuRect(row.X + 10f, row.Y + 9f, row.Width - 96f, 18f), theme.TextPrimary, 12f);

            var restoreBtn = new GpuRect(row.X + row.Width - 74f, row.Y + 6f, 64f, 24f);
            GpuDraw.FillRoundedRect(gpu, restoreBtn, 5f, theme.Accent);
            GpuDraw.DrawText(gpu, cache, "Restore", new GpuRect(restoreBtn.X + 10f, restoreBtn.Y + 4f, 50f, 16f), GpuColor.FromHex(0xFFFFFF), 11f, bold: true);
            var snapId = v.Id;
            var diffBtn = new GpuRect(row.X + row.Width - 150f, row.Y + 6f, 62f, 24f);
            GpuDraw.FillRoundedRect(gpu, diffBtn, 5f, theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, "Diff", new GpuRect(diffBtn.X + 16f, diffBtn.Y + 4f, 36f, 16f), theme.TextSecondary, 11f, bold: true);
            _clickTargets.Add((diffBtn, () =>
            {
                _versionDiffLines = vm.GetVersionDiff(snapId);
                _versionDiffTitle = $"r{v.Revision}";
            }));
            _clickTargets.Add((restoreBtn, () =>
            {
                vm.RestoreDocumentVersion(snapId);
                _versionHistoryOpen = false;
            }));
            y += 40f;
        }

        if (_versionDiffLines is not null)
        {
            y += 4f;
            GpuDraw.DrawLine(gpu, rect.X + 14f, y, rect.X + modalW - 14f, y, theme.Border, 0.5f);
            y += 10f;
            GpuDraw.DrawText(gpu, cache, $"Changes since {_versionDiffTitle}",
                new GpuRect(rect.X + 16f, y, modalW - 32f, 16f), theme.TextPrimary, 12f, bold: true);
            y += 20f;
            var shown = 0;
            foreach (var line in _versionDiffLines)
            {
                if (shown++ > 60 || y > rect.Y + modalH - 34f) break;
                switch (line.Kind)
                {
                    case Templnote.Core.DiffKind.Context:
                        GpuDraw.DrawText(gpu, cache, "  " + line.Text,
                            new GpuRect(rect.X + 16f, y, modalW - 32f, 15f), theme.TextMuted, 11f);
                        y += 17f;
                        break;
                    case Templnote.Core.DiffKind.Added:
                        GpuDraw.FillRoundedRect(gpu, new GpuRect(rect.X + 14f, y, modalW - 28f, 16f), 3f, GpuColor.FromHex(0x22C55E, 0.14f));
                        GpuDraw.DrawText(gpu, cache, "+ " + line.Text,
                            new GpuRect(rect.X + 16f, y + 1f, modalW - 32f, 15f), theme.TextPrimary, 11f);
                        y += 17f;
                        break;
                    case Templnote.Core.DiffKind.Removed:
                        GpuDraw.FillRoundedRect(gpu, new GpuRect(rect.X + 14f, y, modalW - 28f, 16f), 3f, GpuColor.FromHex(0xEF4444, 0.12f));
                        GpuDraw.DrawText(gpu, cache, "- " + line.Text,
                            new GpuRect(rect.X + 16f, y + 1f, modalW - 32f, 15f), theme.TextPrimary, 11f);
                        y += 17f;
                        break;
                    case Templnote.Core.DiffKind.Modified:
                        GpuDraw.FillRoundedRect(gpu, new GpuRect(rect.X + 14f, y, modalW - 28f, 16f), 3f, GpuColor.FromHex(0xEF4444, 0.12f));
                        GpuDraw.DrawText(gpu, cache, "- " + (line.OldText ?? string.Empty),
                            new GpuRect(rect.X + 16f, y + 1f, modalW - 32f, 15f), theme.TextPrimary, 11f);
                        y += 17f;
                        if (y > rect.Y + modalH - 34f) break;
                        GpuDraw.FillRoundedRect(gpu, new GpuRect(rect.X + 14f, y, modalW - 28f, 16f), 3f, GpuColor.FromHex(0x22C55E, 0.14f));
                        GpuDraw.DrawText(gpu, cache, "+ " + line.Text,
                            new GpuRect(rect.X + 16f, y + 1f, modalW - 32f, 15f), theme.TextPrimary, 11f);
                        y += 17f;
                        break;
                }
            }
            if (_versionDiffLines.Count > 60)
                GpuDraw.DrawText(gpu, cache, $"+{_versionDiffLines.Count - 60} more changes",
                    new GpuRect(rect.X + 16f, y, modalW - 32f, 15f), theme.TextMuted, 11f);
        }
    }

    private void OpenLinksPanel(MainViewModel vm, string tab)
    {
        _linksPanelOpen = true;
        _linksPanelTab = tab;
        _linksBacklinks = vm.GetBacklinksForActive();
    }

    private void RenderLinksModal(GpuDevice gpu, TextLayoutCache cache, MainViewModel vm, float width, float height, ThemePalette theme)
    {
        GpuDraw.FillRect(gpu, new GpuRect(0, 0, width, height), new GpuColor(0f, 0f, 0f, 0.65f));
        const float modalW = 520f;
        const float modalH = 460f;
        var rect = new GpuRect((width - modalW) * 0.5f, (height - modalH) * 0.5f, modalW, modalH);
        _linksPanelRect = rect;
        GpuDraw.FillRoundedRect(gpu, rect, 12f, theme.SurfaceBackground with { A = 1f });
        GpuDraw.FillNeumorphicRaised(gpu, rect, 12f, theme, theme.TabActiveBackground with { A = 1f }, meshOpacity: 0.45f);
        GpuDraw.DrawRoundedRect(gpu, rect, 12f, theme.Border, 1.25f);

        var backTab = new GpuRect(rect.X + 16f, rect.Y + 12f, 104f, 26f);
        var outlineTab = new GpuRect(backTab.X + backTab.Width + 8f, backTab.Y, 84f, 26f);
        foreach (var (tabRect, tabId, label) in new[] { (backTab, "backlinks", "Backlinks"), (outlineTab, "outline", "Outline") })
        {
            var active = _linksPanelTab == tabId;
            if (active) GpuDraw.FillRoundedRect(gpu, tabRect, 6f, theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, label, new GpuRect(tabRect.X + 10f, tabRect.Y + 5f, tabRect.Width - 16f, 16f),
                active ? theme.TextPrimary : theme.TextSecondary, 12f, bold: active);
            var capturedTab = tabId;
            _clickTargets.Add((tabRect, () => _linksPanelTab = capturedTab));
        }
        var closeRect = new GpuRect(rect.X + modalW - 36f, rect.Y + 12f, 24f, 24f);
        GpuDraw.DrawText(gpu, cache, "×", new GpuRect(closeRect.X + 6f, closeRect.Y + 2f, 14f, 18f), theme.TextSecondary, 14f);
        _clickTargets.Add((closeRect, () => _linksPanelOpen = false));

        float y = rect.Y + 52f;
        if (_linksPanelTab == "backlinks")
        {
            if (_linksBacklinks.Count == 0)
            {
                GpuDraw.DrawText(gpu, cache, "No pages link here yet. Link with [[Page]] or a sub-page block.",
                    new GpuRect(rect.X + 16f, y, modalW - 32f, 20f), theme.TextMuted, 12.5f);
            }
            else
            {
                foreach (var link in _linksBacklinks.Take(9))
                {
                    var row = new GpuRect(rect.X + 14f, y, modalW - 28f, 42f);
                    GpuDraw.FillInteractiveSurface(gpu, row, 6f, theme, false);
                    GpuDraw.DrawText(gpu, cache, link.SourceTitle, new GpuRect(row.X + 10f, row.Y + 5f, row.Width - 20f, 16f), theme.TextPrimary, 12f, bold: true);
                    GpuDraw.DrawText(gpu, cache, link.Snippet, new GpuRect(row.X + 10f, row.Y + 23f, row.Width - 20f, 16f), theme.TextMuted, 11f);
                    var captured = link;
                    _clickTargets.Add((row, () =>
                    {
                        vm.LoadDocument(captured.SourcePath);
                        vm.ActiveDocument?.RequestFocus(captured.BlockId);
                        _linksPanelOpen = false;
                    }));
                    y += 46f;
                }
                if (_linksBacklinks.Count > 9)
                    GpuDraw.DrawText(gpu, cache, $"+{_linksBacklinks.Count - 9} more",
                        new GpuRect(rect.X + 16f, y + 2f, 200f, 16f), theme.TextMuted, 11f);
            }
        }
        else
        {
            var outline = vm.GetActiveOutline();
            if (outline.Count == 0)
            {
                GpuDraw.DrawText(gpu, cache, "No headings in this page.",
                    new GpuRect(rect.X + 16f, y, modalW - 32f, 20f), theme.TextMuted, 12.5f);
            }
            else
            {
                foreach (var (blockId, text, level) in outline.Take(14))
                {
                    var row = new GpuRect(rect.X + 14f, y, modalW - 28f, 30f);
                    GpuDraw.FillInteractiveSurface(gpu, row, 6f, theme, false);
                    var indent = (level - 1) * 14f;
                    GpuDraw.DrawText(gpu, cache, text,
                        new GpuRect(row.X + 10f + indent, row.Y + 6f, row.Width - 30f - indent, 16f),
                        theme.TextPrimary, 12f, bold: level == 1);
                    var capturedId = blockId;
                    _clickTargets.Add((row, () =>
                    {
                        vm.ActiveDocument?.RequestFocus(capturedId, 0);
                        _linksPanelOpen = false;
                    }));
                    y += 32f;
                }
            }
        }

        GpuDraw.DrawText(gpu, cache, "Ctrl+Shift+B backlinks · Ctrl+Shift+O outline · Esc closes",
            new GpuRect(rect.X + 16f, rect.Y + modalH - 26f, modalW - 32f, 16f), theme.TextMuted, 10.5f);
    }

    private void RenderConnectProviderModal(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, MainViewModel vm, float width, float height, ThemePalette theme)
    {
        if (_connectProviderModal is null) return;
        GpuDraw.FillRect(gpu, new GpuRect(0, 0, width, height), new GpuColor(0f, 0f, 0f, 0.65f));
        const float mw = 460f;
        const float mh = 216f;
        var modal = new GpuRect((width - mw) * 0.5f, Math.Max(40f, (height - mh) * 0.36f), mw, mh);
        _connectProviderModalRect = modal;
        GpuDraw.FillRoundedRect(gpu, modal, 12f, theme.SurfaceBackground with { A = 1f });
        GpuDraw.FillNeumorphicRaised(gpu, modal, 12f, theme, theme.TabActiveBackground with { A = 1f }, meshOpacity: 0.45f);
        GpuDraw.DrawRoundedRect(gpu, modal, 12f, theme.Border, 1.25f);

        var provName = _connectProviderModal == "google" ? "Google" : "OpenRouter";
        var provIcon = _connectProviderModal == "google" ? "ic_fluent_sparkle_16_regular.svg" : "ic_fluent_flow_16_regular.svg";
        GpuDraw.DrawText(gpu, cache, "Connect   ›", new GpuRect(modal.X + 20f, modal.Y + 18f, 76f, 18f), theme.TextSecondary, 12.5f);
        icons.DrawIcon(provIcon, modal.X + 94f, modal.Y + 19f, 15f, theme.Accent);
        GpuDraw.DrawText(gpu, cache, provName, new GpuRect(modal.X + 115f, modal.Y + 18f, 180f, 18f), theme.TextPrimary, 13f, bold: true);

        var closeModal = new GpuRect(modal.X + modal.Width - 36f, modal.Y + 14f, 24f, 24f);
        var closeHt = Program.Motion.Damp("prov.modal.close", closeModal.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
        GpuDraw.FillInteractiveSurface(gpu, closeModal, 6f, theme, false, closeHt);
        GpuDraw.DrawText(gpu, cache, "×", new GpuRect(closeModal.X + 7f, closeModal.Y + 2f, 14f, 18f), theme.TextSecondary, 14f);
        _clickTargets.Add((closeModal, () =>
        {
            _connectProviderModal = null;
            vm.Harness.ApiKeyInput = string.Empty;
        }));

        GpuDraw.DrawText(gpu, cache,
            $"Enter your {provName} API key to connect your account and use {provName} models in Templnote.",
            new GpuRect(modal.X + 20f, modal.Y + 46f, modal.Width - 40f, 34f), theme.TextSecondary, 12f);

        GpuDraw.DrawText(gpu, cache, $"{provName} API key", new GpuRect(modal.X + 20f, modal.Y + 88f, modal.Width - 40f, 18f), theme.TextPrimary, 12f, bold: true);
        var inputRect = new GpuRect(modal.X + 20f, modal.Y + 110f, modal.Width - 40f, 36f);
        bool isFocused = vm.Harness.ActiveInputField == "api_key";
        GpuDraw.FillRoundedRect(gpu, inputRect, 6f, theme.SurfaceBackground with { A = 1f });
        GpuDraw.DrawRoundedRect(gpu, inputRect, 6f, isFocused ? theme.Accent : theme.Border, 1.5f);

        var displayKey = _connectProviderKeyVisible
            ? vm.Harness.ApiKeyInput
            : new string('•', vm.Harness.ApiKeyInput.Length);
        var textFieldRect = new GpuRect(inputRect.X + 12f, inputRect.Y + 9f, inputRect.Width - 62f, 18f);
        DrawAiTextField(gpu, cache, vm, textFieldRect, "api_key", displayKey, "API key", 12.5f, theme);
        _clickTargets.Add((inputRect, () =>
        {
            vm.Harness.FocusField("api_key");
            _splitRenderer.ActiveSurface(vm.Workspace)?.ClearFocus();
        }));

        var eyeBtn = new GpuRect(inputRect.X + inputRect.Width - 44f, inputRect.Y + 6f, 38f, 24f);
        var eyeHt = Program.Motion.Damp("prov.modal.eye", eyeBtn.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
        GpuDraw.FillInteractiveSurface(gpu, eyeBtn, 5f, theme, _connectProviderKeyVisible, eyeHt);
        GpuDraw.DrawText(gpu, cache, _connectProviderKeyVisible ? "Hide" : "Show",
            new GpuRect(eyeBtn.X + 5f, eyeBtn.Y + 4f, 30f, 16f), theme.TextSecondary, 10.5f);
        _clickTargets.Add((eyeBtn, () =>
        {
            _connectProviderKeyVisible = !_connectProviderKeyVisible;
            vm.Harness.FocusField("api_key");
        }));

        bool canContinue = !string.IsNullOrWhiteSpace(vm.Harness.ApiKeyInput);
        var contBtn = new GpuRect(modal.X + modal.Width - 108f, modal.Y + modal.Height - 48f, 88f, 32f);
        GpuDraw.FillRoundedRect(gpu, contBtn, 6f, canContinue ? theme.Accent : theme.HoverBackground);
        if (canContinue) GpuDraw.FillMeshOverlay(gpu, contBtn, theme, 0.35f, 6f);
        else GpuDraw.DrawRoundedRect(gpu, contBtn, 6f, theme.Border);
        GpuDraw.DrawText(gpu, cache, "Continue", new GpuRect(contBtn.X + 16f, contBtn.Y + 7f, 66f, 18f),
            canContinue ? GpuColor.FromHex(0xFFFFFF) : theme.TextMuted, 12f, bold: true);
        _clickTargets.Add((contBtn, () =>
        {
            if (!canContinue || _connectProviderModal is null) return;
            vm.Harness.ConnectProvider(_connectProviderModal, vm.Harness.ApiKeyInput);
            _connectProviderModal = null;
            vm.Harness.ApiKeyInput = string.Empty;
        }));
    }

    private int _toastId;
    private double _toastRemainingSeconds = 5.0;
    private long _toastLastTickMs;
    private GpuRect _toastRect;
    public bool IsToastHovered => _toastRect.Width > 0f && _toastRect.Contains(_hoverX, _hoverY);

    private void RenderToastNotification(GpuDevice gpu, TextLayoutCache cache, MainViewModel vm, float width, float height, ThemePalette theme)
    {
        var msg = vm.StatusNotification ?? string.Empty;
        if (string.IsNullOrEmpty(msg))
        {
            _toastRect = default;
            return;
        }

        if (vm.StatusNotificationId != _toastId)
        {
            _toastId = vm.StatusNotificationId;
            _toastRemainingSeconds = 5.0;
            _toastLastTickMs = Environment.TickCount64;
        }

        var toastW = Math.Clamp(msg.Length * 6.8f + 56f, 220f, Math.Min(420f, width - 36f));
        var rect = new GpuRect(width - toastW - 18f, height - 54f, toastW, 40f);
        _toastRect = rect;

        bool isHovered = rect.Contains(_hoverX, _hoverY);
        var now = Environment.TickCount64;
        var dt = Math.Clamp((now - _toastLastTickMs) / 1000.0, 0.0, 0.25);
        _toastLastTickMs = now;
        if (!isHovered)
        {
            _toastRemainingSeconds -= dt;
            if (_toastRemainingSeconds <= 0.0)
            {
                _toastRect = default;
                vm.StatusNotification = null;
                return;
            }
        }

        GpuDraw.FillRoundedRect(gpu, rect, 8f, theme.SurfaceBackground with { A = 1f });
        GpuDraw.FillNeumorphicRaised(gpu, rect, 8f, theme, theme.TabActiveBackground with { A = 1f }, meshOpacity: 0.45f);
        GpuDraw.DrawRoundedRect(gpu, rect, 8f, theme.Accent, 1f);

        GpuDraw.PushClip(gpu, new GpuRect(rect.X + 2f, rect.Y + 2f, rect.Width - 4f, rect.Height - 4f));
        try
        {
            float textRightPad = isHovered ? 38f : 14f;
            var textRect = new GpuRect(rect.X + 12f, rect.Y + 9f, Math.Max(40f, toastW - 12f - textRightPad), 18f);
            GpuDraw.DrawTextFadeRight(gpu, cache, msg, textRect, theme.TextPrimary, 12f);

            if (isHovered)
            {
                var dismiss = new GpuRect(rect.X + toastW - 28f, rect.Y + 8f, 20f, 20f);
                var disHt = Program.Motion.Damp("toast.dismiss", dismiss.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
                GpuDraw.FillInteractiveSurface(gpu, dismiss, 5f, theme, false, disHt);
                GpuDraw.DrawText(gpu, cache, "×", new GpuRect(dismiss.X + 5f, dismiss.Y + 1f, 12f, 16f), theme.TextSecondary, 12.5f);
            }
            _clickTargets.Add((rect, () =>
            {
                _toastRect = default;
                vm.StatusNotification = null;
            }));

            float progress = (float)Math.Clamp(_toastRemainingSeconds / 5.0, 0.0, 1.0);
            float trackW = Math.Max(20f, toastW - 16f);
            var trackRect = new GpuRect(rect.X + 8f, rect.Y + rect.Height - 6f, trackW, 2.5f);
            GpuDraw.FillRoundedRect(gpu, trackRect, 1.25f, theme.Border);
            if (progress > 0.01f)
            {
                var fillRect = new GpuRect(trackRect.X, trackRect.Y, trackW * progress, 2.5f);
                GpuDraw.FillRoundedRect(gpu, fillRect, 1.25f, theme.Accent);
            }
        }
        finally
        {
            GpuDraw.PopClip(gpu);
        }
    }

    private void RenderPageAppearanceFlyout(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, MainViewModel vm, float width, ThemePalette theme, float visibility)
    {
        var doc = vm.ActiveDocument;
        if (doc is null) return;

        float flyW = 248f;
        float flyH = 216f;
        float x = Math.Max(12f, width - flyW - 116f);
        float y = 38f - (1f - visibility) * 8f;
        var rect = new GpuRect(x, y, flyW, flyH);

        GpuDraw.PushOpacityLayer(gpu, rect, visibility);
        try
        {
            GpuDraw.FillElevatedCard(gpu, rect, 10f, theme, visibility);

            // Font selector
            GpuDraw.DrawText(gpu, cache, "STYLE", new GpuRect(x + 14f, y + 10f, 100f, 14f), theme.TextMuted, 10f, bold: true);
            string activeFont = doc.PageFontStyle ?? "default";
            var fonts = new (string Key, string Label, string Sample)[]
            {
                ("default", "Default", "Ag"),
                ("serif", "Serif", "Ag"),
                ("mono", "Mono", "Ag")
            };
            float fw = (flyW - 36f) / 3f;
            for (int i = 0; i < fonts.Length; i++)
            {
                var (key, label, sample) = fonts[i];
                var fr = new GpuRect(x + 14f + i * (fw + 4f), y + 28f, fw, 42f);
                bool active = string.Equals(activeFont, key, StringComparison.Ordinal);
                GpuDraw.FillRoundedRect(gpu, fr, 6f, active ? theme.HoverBackground : theme.CodeBackground);
                if (active) GpuDraw.DrawRoundedRect(gpu, fr, 6f, theme.Accent, 1.25f);
                string fontFam = key switch
                {
                    "serif" => Preferences.Instance.ResolveFontFamily("Serif"),
                    "mono" => Preferences.Instance.ResolveCodeFont(),
                    _ => Preferences.Instance.ResolveEditorFontFamily()
                };
                GpuDraw.DrawText(gpu, cache, sample, new GpuRect(fr.X, fr.Y + 4f, fw, 18f), active ? theme.Accent : theme.TextPrimary, 14f, fontFam, bold: true);
                GpuDraw.DrawText(gpu, cache, label, new GpuRect(fr.X + 8f, fr.Y + 24f, fw - 12f, 14f), theme.TextSecondary, 10f);
                var kCopy = key;
                _clickTargets.Add((fr, () => doc.SetPageFontStyle(kCopy)));
            }

            // Toggles
            float ty = y + 82f;
            void DrawToggleRow(string label, bool value, Action onToggle)
            {
                var rowR = new GpuRect(x + 10f, ty, flyW - 20f, 28f);
                if (rowR.Contains(_hoverX, _hoverY)) GpuDraw.FillRoundedRect(gpu, rowR, 6f, theme.HoverBackground);
                GpuDraw.DrawText(gpu, cache, label, new GpuRect(rowR.X + 8f, rowR.Y + 6f, 150f, 16f), theme.TextPrimary, 12f);

                var pillR = new GpuRect(rowR.X + rowR.Width - 38f, rowR.Y + 6f, 30f, 16f);
                GpuDraw.FillRoundedRect(gpu, pillR, 8f, value ? theme.Accent : theme.Border);
                var knobR = new GpuRect(value ? pillR.X + 16f : pillR.X + 2f, pillR.Y + 2f, 12f, 12f);
                GpuDraw.FillRoundedRect(gpu, knobR, 6f, GpuColor.FromHex(0xFFFFFF));

                _clickTargets.Add((rowR, onToggle));
                ty += 30f;
            }

            DrawToggleRow("Small text", doc.EffectiveSmallText, () => doc.SetPageSmallText(!doc.EffectiveSmallText));
            DrawToggleRow("Full width", doc.EffectiveFullWidth, () => doc.SetPageFullWidth(!doc.EffectiveFullWidth));
            DrawToggleRow("Lock page", doc.IsPageLocked, () => doc.SetPageLocked(!doc.IsPageLocked));

            // Cover shortcut row
            var covR = new GpuRect(x + 10f, ty + 4f, flyW - 20f, 26f);
            if (covR.Contains(_hoverX, _hoverY)) GpuDraw.FillRoundedRect(gpu, covR, 6f, theme.HoverBackground);
            bool hasCov = !string.IsNullOrWhiteSpace(doc.CoverUrl);
            GpuDraw.DrawText(gpu, cache, hasCov ? "Remove cover" : "Add cover image…", new GpuRect(covR.X + 8f, covR.Y + 5f, flyW - 36f, 16f), theme.TextSecondary, 11.5f);
            _clickTargets.Add((covR, () =>
            {
                if (hasCov) doc.SetCover(null);
                else
                {
                    var picked = Win32.PickImageFile(Program.WindowHandle);
                    if (!string.IsNullOrEmpty(picked))
                    {
                        var rel = Templnote.Core.MediaAssetHelper.CopyToAssets(picked, doc.DocumentPath);
                        if (!string.IsNullOrEmpty(rel)) doc.SetCover(rel);
                    }
                }
                _pageAppearanceOpen = false;
            }));
        }
        finally
        {
            GpuDraw.PopLayer(gpu);
        }
    }
}
