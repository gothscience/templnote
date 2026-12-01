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
/// Root GPU-rendered application shell: custom Mica/Gradient caption bar,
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
    }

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
    private string _settingsSection = "General";
    private string _settingsSearch = string.Empty;
    private string _activeSettingsField = string.Empty;
    private float _hoverX = -1f;
    private float _hoverY = -1f;
    private int _lastHoveredIndex = -1;

    public void Dispose() => _splitRenderer.Dispose();

    public void Render(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, WallpaperCache wallpaper, MainViewModel vm, float width, float height)
    {
        var theme = ThemePalette.Current;
        _clickTargets.Clear();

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
        else if (theme.GetActiveGradient() is { } grad)
        {
            var start = Program.Motion.TweenColor("bg.gradStart", grad.Start, 0.35f, Easing.CubicOut);
            var end = Program.Motion.TweenColor("bg.gradEnd", grad.End, 0.35f, Easing.CubicOut);
            GpuDraw.FillMeshGradient(gpu, new GpuRect(0, 0, width, height), start, end, vm.Preferences.BackgroundGrain);
        }

        const float captionH = 34f;
        var navW = Program.Motion.Tween("shell.navW", _navCollapsed ? 0f : 48f, 0.28f, Easing.QuintOut);
        var explorerW = Program.Motion.Tween("shell.explorerW", _explorerCollapsed ? 0f : 200f, 0.28f, Easing.QuintOut);

        RenderCaptionBar(gpu, cache, icons, vm, width, captionH, theme);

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
            RenderExplorer(gpu, cache, icons, vm, new GpuRect(navW + explorerW - 200f, captionH, 200f, height - captionH), theme);
            GpuDraw.PopClip(gpu);
        }

        var contentX = navW + explorerW;
        var contentRect = new GpuRect(contentX, captionH, Math.Max(100f, width - contentX), Math.Max(100f, height - captionH));

        if (_activePage != _lastPage)
        {
            _prevPage = _lastPage;
            _lastPage = _activePage;
            Program.Motion.Snap("shell.pageT", 0f);
        }

        var pageT = Program.Motion.Tween("shell.pageT", 1f, 0.50f, Easing.CubicOut);
        if (pageT < 0.999f && _prevPage is { } prev && !MotionEngine.IsReducedMotion)
        {
            RenderPageTransition(gpu, cache, icons, wallpaper, vm, prev, _activePage, contentRect, theme, vm.Preferences.PageTransitionStyle, pageT);
        }
        else
        {
            _prevPage = null;
            RenderPage(gpu, cache, icons, wallpaper, vm, _activePage, contentRect, theme);
        }

        if (_globalSearchOpen)
        {
            if (_globalSearchNeedsSync)
            {
                _globalSearchNeedsSync = false;
                vm.SyncSearchIndex();
                if (_searchQuery.Length > 0) vm.Search(_searchQuery);
            }
            RenderGlobalSearchModal(gpu, cache, icons, vm, width, height, theme);
        }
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
                RenderHome(gpu, cache, icons, vm, contentRect, theme);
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
                RenderSettings(gpu, cache, vm, contentRect, theme);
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

        try
        {
            if (style == "Overlay")
            {
                RenderPage(gpu, cache, icons, wallpaper, vm, prev, contentRect, theme, recordTargets: false);
                GpuDraw.FillRect(gpu, contentRect, new GpuColor(0f, 0f, 0f, 0.28f * t));

                var offsetX = contentRect.Width * 0.55f * (1f - t);
                var layerBounds = new Silk.NET.Maths.Box2D<float>(contentRect.X, contentRect.Y, contentRect.X + contentRect.Width, contentRect.Y + contentRect.Height);
                var layerParams = new Silk.NET.Direct2D.LayerParameters
                {
                    ContentBounds = layerBounds,
                    GeometricMask = null,
                    MaskAntialiasMode = Silk.NET.Direct2D.AntialiasMode.PerPrimitive,
                    MaskTransform = new Silk.NET.Maths.Matrix3X2<float>(1f, 0f, 0f, 1f, 0f, 0f),
                    Opacity = t,
                    OpacityBrush = null,
                    LayerOptions = Silk.NET.Direct2D.LayerOptions.None
                };
                gpu.Context->PushLayer(&layerParams, (Silk.NET.Direct2D.ID2D1Layer*)null);
                SetTransform(gpu, System.Numerics.Matrix3x2.CreateTranslation(offsetX, 0f));
                try
                {
                    RenderPage(gpu, cache, icons, wallpaper, vm, next, contentRect, theme, recordTargets: true);
                }
                finally
                {
                    SetTransform(gpu, System.Numerics.Matrix3x2.Identity);
                    gpu.Context->PopLayer();
                }
            }
            else if (style == "Cube3D")
            {
                var angle = t * (MathF.PI * 0.5f);
                var outScaleX = MathF.Max(0.01f, MathF.Cos(angle));
                var inScaleX = MathF.Max(0.01f, MathF.Sin(angle));

                // Outgoing face hinges on left edge
                var mOut = System.Numerics.Matrix3x2.CreateScale(outScaleX, 1f - 0.14f * t, new System.Numerics.Vector2(contentRect.X, cy))
                           * System.Numerics.Matrix3x2.CreateTranslation(-contentRect.Width * 0.18f * t, 0f);
                SetTransform(gpu, mOut);
                RenderPage(gpu, cache, icons, wallpaper, vm, prev, contentRect, theme, recordTargets: false);
                GpuDraw.FillRect(gpu, contentRect, new GpuColor(0f, 0f, 0f, 0.32f * t));

                // Incoming face hinges on right edge
                var rightEdge = contentRect.X + contentRect.Width;
                var mIn = System.Numerics.Matrix3x2.CreateScale(inScaleX, 0.86f + 0.14f * t, new System.Numerics.Vector2(rightEdge, cy));
                SetTransform(gpu, mIn);
                RenderPage(gpu, cache, icons, wallpaper, vm, next, contentRect, theme, recordTargets: true);
                GpuDraw.FillRect(gpu, contentRect, new GpuColor(0f, 0f, 0f, 0.32f * (1f - t)));
            }
            else // DepthZoom
            {
                var outScale = 1f - 0.08f * t;
                SetTransform(gpu, System.Numerics.Matrix3x2.CreateScale(outScale, outScale, new System.Numerics.Vector2(cx, cy)));
                RenderPage(gpu, cache, icons, wallpaper, vm, prev, contentRect, theme, recordTargets: false);
                GpuDraw.FillRect(gpu, contentRect, new GpuColor(0f, 0f, 0f, 0.25f * t));

                var inScale = 0.88f + 0.12f * t;
                SetTransform(gpu, System.Numerics.Matrix3x2.CreateScale(inScale, inScale, new System.Numerics.Vector2(cx, cy)));
                RenderPage(gpu, cache, icons, wallpaper, vm, next, contentRect, theme, recordTargets: true);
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
        _clickTargets.Add((expBtn, () => _explorerCollapsed = !_explorerCollapsed));

        if (_activePage == AppPageKind.Editor && !string.IsNullOrEmpty(vm.CurrentRelativePath))
        {
            var suffix = vm.HasUnsavedChanges ? " •" : string.Empty;
            GpuDraw.DrawText(gpu, cache, vm.CurrentRelativePath + suffix,
                new GpuRect(86, 8, Math.Max(100f, width - 380f), 20), theme.TextSecondary, 12f);
            if (!string.IsNullOrEmpty(vm.LastSavedStatus))
            {
                GpuDraw.DrawText(gpu, cache, vm.LastSavedStatus,
                    new GpuRect(width - 280f, 9, 130f, 18), theme.TextMuted, 11f);
            }
        }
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

    private void RenderExplorer(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, MainViewModel vm, GpuRect rect, ThemePalette theme)
    {
        GpuDraw.DrawText(gpu, cache, "Files", new GpuRect(rect.X + 12, rect.Y + 8, 80, 20), theme.TextSecondary, 11f, bold: true);
        var newFolderBtn = new GpuRect(rect.X + rect.Width - 56, rect.Y + 6, 22, 22);
        if (newFolderBtn.Contains(_hoverX, _hoverY)) GpuDraw.FillRoundedRect(gpu, newFolderBtn, 5f, theme.HoverBackground);
        icons.DrawIcon("ic_fluent_folder_add_16_regular.svg", newFolderBtn.X + 3, newFolderBtn.Y + 3, 16, theme.TextSecondary);
        _clickTargets.Add((newFolderBtn, () => vm.CreateFolder()));

        var newDocBtn = new GpuRect(rect.X + rect.Width - 30, rect.Y + 6, 22, 22);
        if (newDocBtn.Contains(_hoverX, _hoverY)) GpuDraw.FillRoundedRect(gpu, newDocBtn, 5f, theme.HoverBackground);
        icons.DrawIcon("ic_fluent_document_add_16_regular.svg", newDocBtn.X + 3, newDocBtn.Y + 3, 16, theme.TextSecondary);
        _clickTargets.Add((newDocBtn, () => { vm.NewDocument("Untitled"); _activePage = AppPageKind.Editor; }));

        var activePath = vm.ActiveDocument?.DocumentPath;
        float y = rect.Y + 34f;
        foreach (var item in vm.ExplorerItems)
        {
            if (y > rect.Y + rect.Height - 24f) break;
            RenderExplorerRow(gpu, cache, icons, vm, item, new GpuRect(rect.X + 6, y, rect.Width - 12, 24),
                activePath, isChild: false, theme);
            y += 26f;

            if (item.IsFolder && item.IsExpanded)
            {
                foreach (var child in item.Children)
                {
                    if (y > rect.Y + rect.Height - 24f) break;
                    RenderExplorerRow(gpu, cache, icons, vm, child, new GpuRect(rect.X + 22, y, rect.Width - 28, 24),
                        activePath, isChild: true, theme);
                    y += 24f;
                }
            }
        }
    }

    private void RenderExplorerRow(
        GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, MainViewModel vm,
        ExplorerItem item, GpuRect row, string? activePath, bool isChild, ThemePalette theme)
    {
        var isSelected = !item.IsFolder && !string.IsNullOrEmpty(activePath) &&
                         string.Equals(item.Path, activePath, StringComparison.OrdinalIgnoreCase);
        var isHovered = row.Contains(_hoverX, _hoverY);
        var (ht, liftY) = AnimateHover($"exp.{item.Path}", isHovered, isChild ? 0f : 2f);
        var drawRow = new GpuRect(row.X, row.Y + liftY, row.Width, row.Height);
        GpuDraw.FillInteractiveSurface(gpu, drawRow, 5f, theme, isSelected, ht);
        if (isSelected)
            GpuDraw.FillRoundedRect(gpu, new GpuRect(drawRow.X, drawRow.Y + 4f, 3f, drawRow.Height - 8f), 1.5f, theme.Accent);

        var iconName = item.IsFolder
            ? (item.IsExpanded ? "ic_fluent_folder_open_16_regular.svg" : "ic_fluent_folder_16_regular.svg")
            : "ic_fluent_document_16_regular.svg";
        icons.DrawIcon(iconName, drawRow.X + 6, drawRow.Y + 4, 14, theme.TextSecondary);
        var textW = (!item.IsFolder && isHovered) ? drawRow.Width - 70 : drawRow.Width - 30;
        GpuDraw.DrawText(gpu, cache, item.Name, new GpuRect(drawRow.X + (isChild ? 24 : 26), drawRow.Y + 3, textW, 20),
            isChild ? theme.TextSecondary : theme.TextPrimary, 12f);
        if (!item.IsFolder && isHovered)
            AddExplorerActionButtons(icons, vm, item, row, theme);
        _clickTargets.Add((row, () =>
        {
            if (item.IsFolder) item.IsExpanded = !item.IsExpanded;
            else { vm.LoadDocument(item.Path); _activePage = AppPageKind.Editor; }
        }));
    }

    private void AddExplorerActionButtons(SvgIconCache icons, MainViewModel vm, ExplorerItem item, GpuRect row, ThemePalette theme)
    {
        var copyRect = new GpuRect(row.X + row.Width - 42, row.Y + 2, 20, 20);
        var delRect = new GpuRect(row.X + row.Width - 22, row.Y + 2, 20, 20);
        icons.DrawIcon("ic_fluent_copy_16_regular.svg", copyRect.X + 3, copyRect.Y + 3, 13, theme.TextSecondary);
        icons.DrawIcon("ic_fluent_delete_16_regular.svg", delRect.X + 3, delRect.Y + 3, 13, theme.TextSecondary);
        _clickTargets.Add((copyRect, () => vm.DuplicateExplorerFile(item)));
        _clickTargets.Add((delRect, () => vm.DeleteExplorerItem(item)));
    }

    private void RenderHome(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, MainViewModel vm, GpuRect rect, ThemePalette theme)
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
                RenderDocumentCard(gpu, cache, vm, doc.Path, doc.Title, cardRect, recentRowClip, theme);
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
                    for (int i = 0; i < folders.Count; i++)
                    {
                        float cx = rowX + i * (folderCardW + cardGap) - _homeFoldersScrollX;
                        if (cx + folderCardW < rowClip.X || cx > rowClip.X + rowClip.Width) continue;
                        var cardRect = new GpuRect(cx, y, folderCardW, folderCardH);
                        RenderFolderCard(gpu, cache, folders[i], cardRect, rowClip, theme);
                    }
                    RenderHorizontalEdgeFade(gpu, icons, vm, rowClip, _homeFoldersScrollX, _homeFoldersMaxScrollX,
                        step => Program.Motion.AddScrollImpulse("home.foldersX", step, 0f, _homeFoldersMaxScrollX), theme);
                    GpuDraw.PopClip(gpu);
                    y += folderCardH + 28f;
                }

                if (rootDocs.Count > 0)
                    RenderHomeDocsCarousel(gpu, cache, icons, vm, rootDocs, rowX, ref y, contentW, docCardW, docCardH, cardGap, theme);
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
                RenderHomeDocsCarousel(gpu, cache, icons, vm, folderDocs, rowX, ref y, contentW, docCardW, docCardH, cardGap, theme);
            }
        }

        float totalContentH = (y - startY) + 24f;
        _homeMaxScrollY = Math.Max(0f, totalContentH - viewRect.Height);
        if (_homeScrollY > _homeMaxScrollY) _homeScrollY = _homeMaxScrollY;

        GpuDraw.PopClip(gpu);
    }

    private void RenderHomeDocsCarousel(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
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
        for (int i = 0; i < docs.Count; i++)
        {
            float cx = rowX + i * (docCardW + cardGap) - _homeDocsScrollX;
            if (cx + docCardW < rowClip.X || cx > rowClip.X + rowClip.Width) continue;
            var cardRect = new GpuRect(cx, y, docCardW, docCardH);
            RenderDocumentCard(gpu, cache, vm, docs[i].Path, docs[i].Name, cardRect, rowClip, theme);
        }
        RenderHorizontalEdgeFade(gpu, icons, vm, rowClip, _homeDocsScrollX, _homeDocsMaxScrollX,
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

    private void RenderHorizontalEdgeFade(
        GpuDevice gpu,
        SvgIconCache icons,
        MainViewModel vm,
        GpuRect rowClip,
        float scrollX,
        float maxScrollX,
        Action<float> onScrollStep,
        ThemePalette theme)
    {
        if (maxScrollX <= 0f) return;

        const float fadeW = 96f;
        const float solidEdgeW = 16f;
        const float btnSize = 28f;
        const float step = 242f * 2f;
        var bg = theme.GetPageSurfaceBackground(vm.Preferences.PageSurfaceOpacity);
        var transparent = new GpuColor(bg.R, bg.G, bg.B, 0f);
        var solid = bg;

        if (scrollX > 0.5f)
        {
            float w = Math.Min(fadeW, rowClip.Width * 0.30f);
            float sw = Math.Min(solidEdgeW, w * 0.25f);
            GpuDraw.FillRect(gpu, new GpuRect(rowClip.X, rowClip.Y, sw, rowClip.Height), solid);
            GpuDraw.FillHorizontalGradientRect(gpu, new GpuRect(rowClip.X + sw, rowClip.Y, w - sw, rowClip.Height), solid, transparent);

            var btnRect = new GpuRect(rowClip.X + 6f, rowClip.Y + (rowClip.Height - btnSize) * 0.5f, btnSize, btnSize);
            var hovered = btnRect.Contains(_hoverX, _hoverY);
            GpuDraw.FillRoundedRect(gpu, btnRect, btnSize * 0.5f, hovered ? theme.HoverBackground : theme.TabActiveBackground);
            GpuDraw.DrawRoundedRect(gpu, btnRect, btnSize * 0.5f, theme.Border);
            icons.DrawIcon("ic_fluent_chevron_left_16_regular.svg", btnRect.X + 7f, btnRect.Y + 7f, 14f, theme.TextPrimary);
            _clickTargets.Insert(0, (btnRect, () => onScrollStep(-step)));
        }

        if (scrollX < maxScrollX - 0.5f)
        {
            float w = Math.Min(fadeW, rowClip.Width * 0.30f);
            float sw = Math.Min(solidEdgeW, w * 0.25f);
            float rightX = rowClip.X + rowClip.Width - w;
            GpuDraw.FillHorizontalGradientRect(gpu, new GpuRect(rightX, rowClip.Y, w - sw, rowClip.Height), transparent, solid);
            GpuDraw.FillRect(gpu, new GpuRect(rowClip.X + rowClip.Width - sw, rowClip.Y, sw, rowClip.Height), solid);

            var btnRect = new GpuRect(rowClip.X + rowClip.Width - btnSize - 6f, rowClip.Y + (rowClip.Height - btnSize) * 0.5f, btnSize, btnSize);
            var hovered = btnRect.Contains(_hoverX, _hoverY);
            GpuDraw.FillRoundedRect(gpu, btnRect, btnSize * 0.5f, hovered ? theme.HoverBackground : theme.TabActiveBackground);
            GpuDraw.DrawRoundedRect(gpu, btnRect, btnSize * 0.5f, theme.Border);
            icons.DrawIcon("ic_fluent_chevron_right_16_regular.svg", btnRect.X + 7f, btnRect.Y + 7f, 14f, theme.TextPrimary);
            _clickTargets.Insert(0, (btnRect, () => onScrollStep(step)));
        }
    }

    private void RenderDocumentCard(GpuDevice gpu, TextLayoutCache cache, MainViewModel vm, string path, string title, GpuRect rect, GpuRect viewport, ThemePalette theme)
    {
        var hovered = rect.Contains(_hoverX, _hoverY) && viewport.Contains(_hoverX, _hoverY);
        var (ht, liftY) = AnimateHover($"doc.{path}", hovered, 6f);
        var drawRect = new GpuRect(rect.X, rect.Y + liftY, rect.Width, rect.Height);
        GpuDraw.FillNeumorphicRaised(gpu, drawRect, 10f, theme);
        if (ht > 0.01f)
            GpuDraw.DrawRoundedRect(gpu, drawRect, 10f, theme.Border, 2f);

        var textClip = new GpuRect(drawRect.X + 14f, drawRect.Y + 12f, drawRect.Width - 28f, drawRect.Height - 24f);
        var prevXform = PushHoverScale(gpu, textClip, ht);
        GpuDraw.DrawText(gpu, cache, title, new GpuRect(drawRect.X + 16f, drawRect.Y + 16f, drawRect.Width - 32f, 26f), theme.TextPrimary, 14.5f, bold: true);

        var snippet = _homePreviews.GetSnippet(path);
        if (!string.IsNullOrEmpty(snippet))
        {
            GpuDraw.DrawText(gpu, cache, snippet, new GpuRect(drawRect.X + 16f, drawRect.Y + 46f, drawRect.Width - 32f, drawRect.Height - 82f), theme.TextSecondary, 11.5f);
        }
        else
        {
            GpuDraw.DrawText(gpu, cache, "Empty note", new GpuRect(drawRect.X + 16f, drawRect.Y + 46f, drawRect.Width - 32f, 20f), theme.TextMuted, 11.5f, italic: true);
        }

        var modifiedUtc = _homePreviews.GetLastWriteUtc(path);
        var modified = modifiedUtc > DateTime.MinValue ? HomePreviewCache.FormatRelativeTime(modifiedUtc.ToLocalTime()) : string.Empty;
        GpuDraw.DrawText(gpu, cache, modified, new GpuRect(drawRect.X + 16f, drawRect.Y + drawRect.Height - 26f, drawRect.Width - 32f, 18f), theme.TextMuted, 11f);
        PopHoverScale(gpu, ht, prevXform);

        var hit = IntersectRect(rect, viewport);
        if (hit.Width > 0f && hit.Height > 0f)
            _clickTargets.Add((hit, () => { vm.LoadDocument(path); _activePage = AppPageKind.Editor; }));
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
        GpuDraw.FillRect(gpu, new GpuRect(0, 0, width, height), new GpuColor(0f, 0f, 0f, 0.25f));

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
        GpuDraw.FillRoundedRect(gpu, new GpuRect(modalX + 2f, modalY + 4f, modalW, modalH), 10f, new GpuColor(0f, 0f, 0f, 0.18f));
        GpuDraw.FillRoundedRect(gpu, _globalSearchModalRect, 10f, theme.SurfaceBackground);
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

    private void RenderSettings(GpuDevice gpu, TextLayoutCache cache, MainViewModel vm, GpuRect rect, ThemePalette theme)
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
        foreach (var sec in new[] { "General", "Appearance", "Developer" })
        {
            var secRect = new GpuRect(sideRect.X + 10, sy, sideW - 20, 30);
            var secHt = Program.Motion.Damp($"settings.sec.{sec}", secRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
            GpuDraw.FillInteractiveSurface(gpu, secRect, 6f, theme, _settingsSection == sec, secHt);
            GpuDraw.DrawText(gpu, cache, sec, new GpuRect(secRect.X + 10, secRect.Y + 6, secRect.Width - 20, 20),
                _settingsSection == sec ? theme.TextPrimary : theme.TextSecondary, 13f, bold: _settingsSection == sec);
            var captured = sec;
            _clickTargets.Add((secRect, () => { _settingsSection = captured; _activeSettingsField = string.Empty; }));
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
            int genCount = (m1 ? 1 : 0) + (m2 ? 1 : 0) + (m3 ? 1 : 0);
            if (genCount > 0)
            {
                float genH = genCount * 62f + 14f;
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

            void DrawFontBox(GpuRect r, string fieldKey, string rawVal, string fallback)
            {
                var val = string.IsNullOrWhiteSpace(rawVal) ? fallback : rawVal;
                var box = new GpuRect(r.X + r.Width - 180, r.Y + 8, 180, 28);
                var active = _activeSettingsField == fieldKey;
                GpuDraw.FillRoundedRect(gpu, box, 5f, theme.SurfaceBackground);
                GpuDraw.DrawRoundedRect(gpu, box, 5f, active ? theme.Accent : theme.Border);
                GpuDraw.PushClip(gpu, new GpuRect(box.X + 8, box.Y + 2, box.Width - 16, box.Height - 4));
                GpuDraw.DrawText(gpu, cache, active ? val + "|" : val, new GpuRect(box.X + 10, box.Y + 6, 160, 18), theme.TextPrimary, 12f);
                GpuDraw.PopClip(gpu);
                _clickTargets.Add((box, () => _activeSettingsField = fieldKey));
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
                DrawFontBox(r, "UiFont", vm.Preferences.SansFont, "Geist"));
            DrawRow("Editor Font", "Font used for notes in the editor", r =>
                DrawFontBox(r, "EditorFont", vm.Preferences.SerifFont, "Merriweather 48pt"));
            DrawRow("Code Font", "Font used for code blocks and inline code", r =>
                DrawFontBox(r, "CodeFont", vm.Preferences.CodeFont, "Cascadia Code"));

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
    }

    private float _settingsScrollTarget;
    private float _settingsMaxScrollY;

    private GpuRect _opacitySliderRect;
    private GpuRect _grainSliderRect;
    private int _draggingSlider; // 0 = none, 1 = opacity, 2 = grain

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

    public bool OnPointerDown(MainViewModel vm, float x, float y)
    {
        if (_globalSearchOpen)
        {
            for (var i = _clickTargets.Count - 1; i >= 0; i--)
            {
                var (rect, onClick) = _clickTargets[i];
                if (rect.Contains(x, y))
                {
                    onClick();
                    return true;
                }
            }
            if (!_globalSearchModalRect.Contains(x, y))
                _globalSearchOpen = false;
            return true;
        }
        if (_activePage == AppPageKind.Editor && _splitRenderer.OnPointerDown(x, y))
            return true;
        if (_activePage == AppPageKind.Graph && _graphView.OnPointerDown(x, y))
            return true;

        foreach (var (rect, onClick) in _clickTargets)
        {
            if (rect.Contains(x, y))
            {
                onClick();
                return true;
            }
        }
        return false;
    }

    public bool OnPointerMove(MainViewModel vm, float x, float y)
    {
        _hoverX = x;
        _hoverY = y;
        if (_draggingSlider != 0)
        {
            UpdateSliderFromX(vm, x);
            return true;
        }
        if (_activePage == AppPageKind.Editor && _splitRenderer.OnPointerMove(vm.Workspace, x, y))
            return true;
        if (_activePage == AppPageKind.Graph && _graphView.OnPointerMove(x, y))
            return true;
        var hoveredIndex = -1;
        for (var i = 0; i < _clickTargets.Count; i++)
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

    public void OnPointerUp(MainViewModel vm)
    {
        _draggingSlider = 0;
        if (_activePage == AppPageKind.Editor)
            _splitRenderer.OnPointerUp(vm.Workspace);
        else if (_activePage == AppPageKind.Graph)
            _graphView.OnPointerUp(path => { vm.LoadDocument(path); _activePage = AppPageKind.Editor; });
    }

    public void OnWheel(MainViewModel vm, int delta)
    {
        if (_activePage == AppPageKind.Editor)
            _splitRenderer.ActiveSurface(vm.Workspace)?.OnWheel(delta);
        else if (_activePage == AppPageKind.Graph)
            _graphView.OnWheel(delta);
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

    public bool OnChar(MainViewModel vm, char ch)
    {
        if (_globalSearchOpen && !char.IsControl(ch))
        {
            _searchQuery += ch;
            _globalSearchSelected = 0;
            vm.Search(_searchQuery);
            return true;
        }
        if (_activePage == AppPageKind.Settings && !char.IsControl(ch) && !string.IsNullOrEmpty(_activeSettingsField))
        {
            switch (_activeSettingsField)
            {
                case "SettingsSearch": _settingsSearch += ch; return true;
                case "UiFont": vm.Preferences.SansFont += ch; return true;
                case "EditorFont": vm.Preferences.SerifFont += ch; return true;
                case "CodeFont": vm.Preferences.CodeFont += ch; return true;
            }
        }
        return _activePage == AppPageKind.Editor && (_splitRenderer.ActiveSurface(vm.Workspace)?.OnChar(ch) ?? false);
    }

    public bool OnKeyDown(MainViewModel vm, int vk, bool ctrl, bool shift)
    {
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
            if (vk is Win32.VK_RETURN or Win32.VK_ESCAPE)
            {
                _activeSettingsField = string.Empty;
                return true;
            }
            if (vk == Win32.VK_BACK)
            {
                switch (_activeSettingsField)
                {
                    case "SettingsSearch" when _settingsSearch.Length > 0: _settingsSearch = _settingsSearch[..^1]; return true;
                    case "UiFont" when vm.Preferences.SansFont.Length > 0: vm.Preferences.SansFont = vm.Preferences.SansFont[..^1]; return true;
                    case "EditorFont" when vm.Preferences.SerifFont.Length > 0: vm.Preferences.SerifFont = vm.Preferences.SerifFont[..^1]; return true;
                    case "CodeFont" when vm.Preferences.CodeFont.Length > 0: vm.Preferences.CodeFont = vm.Preferences.CodeFont[..^1]; return true;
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
}
