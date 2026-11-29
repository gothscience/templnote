using Templnote.App.Editor;
using Templnote.App.Gpu;
using Templnote.App.Ui;
using Templnote.App.ViewModels;
using Templnote.Core;

namespace Templnote.App.Views;

public enum AppPageKind { Home, Editor, Search, Graph, Settings }

/// <summary>
/// Root GPU-rendered application shell: custom Mica/Gradient caption bar,
/// Fluent SVG icon nav rail, file explorer, and Home/Editor/Search/Graph/Settings.
/// </summary>
public sealed class AppShell : IDisposable
{
    private readonly SplitTreeRenderer _splitRenderer = new();
    private readonly List<(GpuRect Rect, Action OnClick)> _clickTargets = new();
    private readonly HomePreviewCache _homePreviews = new();
    private AppPageKind _activePage = Preferences.Instance.RestoreLastSession && File.Exists(Preferences.Instance.LastDocumentPath)
        ? AppPageKind.Editor
        : AppPageKind.Home;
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
            GpuDraw.FillGradientRect(gpu, new GpuRect(0, 0, width, height), start, end);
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
    }

    private void RenderPage(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        WallpaperCache wallpaper,
        MainViewModel vm,
        AppPageKind page,
        GpuRect contentRect,
        ThemePalette theme)
    {
        switch (page)
        {
            case AppPageKind.Editor:
                _splitRenderer.Render(gpu, cache, icons, wallpaper, vm.Workspace, contentRect, theme);
                break;
            case AppPageKind.Home:
                RenderHome(gpu, cache, icons, vm, contentRect, theme);
                break;
            case AppPageKind.Search:
                RenderSearch(gpu, cache, vm, contentRect, theme);
                break;
            case AppPageKind.Graph:
                RenderGraph(gpu, cache, vm, contentRect, theme);
                break;
            case AppPageKind.Settings:
                RenderSettings(gpu, cache, vm, contentRect, theme);
                break;
        }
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
                RenderPage(gpu, cache, icons, wallpaper, vm, prev, contentRect, theme);
                GpuDraw.FillRect(gpu, contentRect, new GpuColor(0f, 0f, 0f, 0.28f * t));

                var offsetX = contentRect.Width * 0.55f * (1f - t);
                SetTransform(gpu, System.Numerics.Matrix3x2.CreateTranslation(offsetX, 0f));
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
                try
                {
                    RenderPage(gpu, cache, icons, wallpaper, vm, next, contentRect, theme);
                }
                finally
                {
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
                RenderPage(gpu, cache, icons, wallpaper, vm, prev, contentRect, theme);
                GpuDraw.FillRect(gpu, contentRect, new GpuColor(0f, 0f, 0f, 0.32f * t));

                // Incoming face hinges on right edge
                var rightEdge = contentRect.X + contentRect.Width;
                var mIn = System.Numerics.Matrix3x2.CreateScale(inScaleX, 0.86f + 0.14f * t, new System.Numerics.Vector2(rightEdge, cy));
                SetTransform(gpu, mIn);
                RenderPage(gpu, cache, icons, wallpaper, vm, next, contentRect, theme);
                GpuDraw.FillRect(gpu, contentRect, new GpuColor(0f, 0f, 0f, 0.32f * (1f - t)));
            }
            else // DepthZoom
            {
                var outScale = 1f - 0.08f * t;
                SetTransform(gpu, System.Numerics.Matrix3x2.CreateScale(outScale, outScale, new System.Numerics.Vector2(cx, cy)));
                RenderPage(gpu, cache, icons, wallpaper, vm, prev, contentRect, theme);
                GpuDraw.FillRect(gpu, contentRect, new GpuColor(0f, 0f, 0f, 0.25f * t));

                var inScale = 0.88f + 0.12f * t;
                SetTransform(gpu, System.Numerics.Matrix3x2.CreateScale(inScale, inScale, new System.Numerics.Vector2(cx, cy)));
                RenderPage(gpu, cache, icons, wallpaper, vm, next, contentRect, theme);
            }
        }
        finally
        {
            SetTransform(gpu, System.Numerics.Matrix3x2.Identity);
            GpuDraw.PopClip(gpu);
        }
    }

    private static (float T, float LiftY) AnimateHover(string key, bool hovered, float maxLift = 6f)
    {
        var t = Program.Motion.Damp($"hover.{key}", hovered ? 1f : 0f, 14f);
        return (t, -maxLift * t);
    }

    private static unsafe void PushHoverScale(GpuDevice gpu, GpuRect rect, float ht, float maxScale = 1.03f)
    {
        GpuDraw.PushClip(gpu, rect);
        if (ht > 0.005f)
        {
            var s = 1f + (maxScale - 1f) * ht;
            var m = System.Numerics.Matrix3x2.CreateScale(s, s, new System.Numerics.Vector2(rect.X + rect.Width * 0.5f, rect.Y + rect.Height * 0.5f));
            gpu.Context->SetTransform((Silk.NET.Maths.Matrix3X2<float>*)&m);
        }
    }

    private static unsafe void PopHoverScale(GpuDevice gpu, float ht)
    {
        if (ht > 0.005f)
        {
            var id = System.Numerics.Matrix3x2.Identity;
            gpu.Context->SetTransform((Silk.NET.Maths.Matrix3X2<float>*)&id);
        }
        GpuDraw.PopClip(gpu);
    }

    private static GpuColor LerpColor(GpuColor a, GpuColor b, float t) => new(
        a.R + (b.R - a.R) * t,
        a.G + (b.G - a.G) * t,
        a.B + (b.B - a.B) * t,
        a.A + (b.A - a.A) * t);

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
            ("ic_fluent_search_16_regular.svg", AppPageKind.Search),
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
            if (_activePage == page || ht > 0.01f)
                GpuDraw.FillRoundedRect(gpu, drawRect, 6f, LerpColor(theme.SurfaceBackground, theme.HoverBackground, _activePage == page ? 1f : ht));
            if (ht > 0.01f)
                GpuDraw.DrawRoundedRect(gpu, drawRect, 6f, LerpColor(theme.Border, theme.Accent, ht), 1.5f);
            if (_activePage == page)
                GpuDraw.FillRoundedRect(gpu, new GpuRect(drawRect.X, drawRect.Y + 8f, 3f, drawRect.Height - 16f), 1.5f, theme.Accent);
            icons.DrawIcon(icon, drawRect.X + 12, drawRect.Y + 10, 16,
                _activePage == page ? theme.Accent : LerpColor(theme.TextSecondary, theme.Accent, ht));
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
            var row = new GpuRect(rect.X + 6, y, rect.Width - 12, 24);
            var isSelected = !item.IsFolder && !string.IsNullOrEmpty(activePath) &&
                             string.Equals(item.Path, activePath, StringComparison.OrdinalIgnoreCase);
            var isHovered = row.Contains(_hoverX, _hoverY);
            var (ht, liftY) = AnimateHover($"exp.{item.Path}", isHovered, 2f);
            var drawRow = new GpuRect(row.X, row.Y + liftY, row.Width, row.Height);
            if (isSelected || ht > 0.01f)
                GpuDraw.FillRoundedRect(gpu, drawRow, 5f, LerpColor(theme.SurfaceBackground, theme.HoverBackground, isSelected ? 1f : ht));
            if (ht > 0.01f)
                GpuDraw.DrawRoundedRect(gpu, drawRow, 5f, LerpColor(theme.Border, theme.Accent, ht), 1.25f);
            if (isSelected)
                GpuDraw.FillRoundedRect(gpu, new GpuRect(drawRow.X, drawRow.Y + 4f, 3f, drawRow.Height - 8f), 1.5f, theme.Accent);

            var iconName = item.IsFolder
                ? (item.IsExpanded ? "ic_fluent_folder_open_16_regular.svg" : "ic_fluent_folder_16_regular.svg")
                : "ic_fluent_document_16_regular.svg";
            icons.DrawIcon(iconName, drawRow.X + 6, drawRow.Y + 4, 14, theme.TextSecondary);
            var textW = (!item.IsFolder && isHovered) ? drawRow.Width - 70 : drawRow.Width - 30;
            GpuDraw.DrawText(gpu, cache, item.Name, new GpuRect(drawRow.X + 26, drawRow.Y + 3, textW, 20), theme.TextPrimary, 12f);
            var captured = item;
            if (!item.IsFolder && isHovered)
            {
                var copyRect = new GpuRect(row.X + row.Width - 42, row.Y + 2, 20, 20);
                var delRect = new GpuRect(row.X + row.Width - 22, row.Y + 2, 20, 20);
                icons.DrawIcon("ic_fluent_copy_16_regular.svg", copyRect.X + 3, copyRect.Y + 3, 13, theme.TextSecondary);
                icons.DrawIcon("ic_fluent_delete_16_regular.svg", delRect.X + 3, delRect.Y + 3, 13, theme.TextSecondary);
                _clickTargets.Add((copyRect, () => vm.DuplicateExplorerFile(captured)));
                _clickTargets.Add((delRect, () => vm.DeleteExplorerItem(captured)));
            }
            _clickTargets.Add((row, () =>
            {
                if (captured.IsFolder) captured.IsExpanded = !captured.IsExpanded;
                else { vm.LoadDocument(captured.Path); _activePage = AppPageKind.Editor; }
            }));
            y += 26f;

            if (item.IsFolder && item.IsExpanded)
            {
                foreach (var child in item.Children)
                {
                    if (y > rect.Y + rect.Height - 24f) break;
                    var childRow = new GpuRect(rect.X + 22, y, rect.Width - 28, 24);
                    var childSelected = !string.IsNullOrEmpty(activePath) &&
                                        string.Equals(child.Path, activePath, StringComparison.OrdinalIgnoreCase);
                    var childHovered = childRow.Contains(_hoverX, _hoverY);
                    if (childSelected || childHovered)
                        GpuDraw.FillNeumorphicInset(gpu, childRow, 5f, theme);
                    if (childSelected)
                        GpuDraw.FillRoundedRect(gpu, new GpuRect(childRow.X, childRow.Y + 4f, 3f, childRow.Height - 8f), 1.5f, theme.Accent);

                    icons.DrawIcon("ic_fluent_document_16_regular.svg", childRow.X + 6, childRow.Y + 4, 14, theme.TextSecondary);
                    var childTextW = childHovered ? childRow.Width - 68 : childRow.Width - 28;
                    GpuDraw.DrawText(gpu, cache, child.Name, new GpuRect(childRow.X + 24, childRow.Y + 3, childTextW, 20), theme.TextSecondary, 12f);
                    var c = child;
                    if (childHovered)
                    {
                        var copyRect = new GpuRect(childRow.X + childRow.Width - 42, childRow.Y + 2, 20, 20);
                        var delRect = new GpuRect(childRow.X + childRow.Width - 22, childRow.Y + 2, 20, 20);
                        icons.DrawIcon("ic_fluent_copy_16_regular.svg", copyRect.X + 3, copyRect.Y + 3, 13, theme.TextSecondary);
                        icons.DrawIcon("ic_fluent_delete_16_regular.svg", delRect.X + 3, delRect.Y + 3, 13, theme.TextSecondary);
                        _clickTargets.Add((copyRect, () => vm.DuplicateExplorerFile(c)));
                        _clickTargets.Add((delRect, () => vm.DeleteExplorerItem(c)));
                    }
                    _clickTargets.Add((childRow, () => { vm.LoadDocument(c.Path); _activePage = AppPageKind.Editor; }));
                    y += 24f;
                }
            }
        }
    }

    private void RenderHome(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, MainViewModel vm, GpuRect rect, ThemePalette theme)
    {
        GpuDraw.FillRoundedRect(gpu, rect, 6f, theme.SurfaceBackground);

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
                .Where(d => File.Exists(d.Path))
                .OrderByDescending(d => File.GetLastWriteTimeUtc(d.Path))
                .Take(maxRecentCols)
                .ToList();

            var recentRowClip = new GpuRect(viewRect.X + padX - 8f, y - 8f, contentW + 16f, docCardH + 16f);
            GpuDraw.PushClip(gpu, recentRowClip);
            float rxCard = viewRect.X + padX;
            foreach (var doc in recentDocs)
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

                    RenderHorizontalSectionHeader(gpu, cache, icons, "Folders", rowX, y, contentW, _homeFoldersScrollX, _homeFoldersMaxScrollX,
                        step => _homeFoldersScrollX = Math.Clamp(_homeFoldersScrollX + step, 0f, _homeFoldersMaxScrollX), theme);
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
                    RenderHorizontalEdgeFade(gpu, icons, rowClip, _homeFoldersScrollX, _homeFoldersMaxScrollX,
                        step => _homeFoldersScrollX = Math.Clamp(_homeFoldersScrollX + step, 0f, _homeFoldersMaxScrollX), theme);
                    GpuDraw.PopClip(gpu);
                    y += folderCardH + 28f;
                }

                if (rootDocs.Count > 0)
                {
                    float totalRowW = rootDocs.Count * docCardW + (rootDocs.Count - 1) * cardGap;
                    _homeDocsMaxScrollX = Math.Max(0f, totalRowW - contentW);
                    if (_homeDocsScrollX > _homeDocsMaxScrollX) _homeDocsScrollX = _homeDocsMaxScrollX;

                    RenderHorizontalSectionHeader(gpu, cache, icons, "Documents", rowX, y, contentW, _homeDocsScrollX, _homeDocsMaxScrollX,
                        step => _homeDocsScrollX = Math.Clamp(_homeDocsScrollX + step, 0f, _homeDocsMaxScrollX), theme);
                    y += 28f;

                    var rowClip = new GpuRect(rowX - 8f, y - 8f, contentW + 16f, docCardH + 16f);
                    _homeDocsRowRect = rowClip;
                    GpuDraw.PushClip(gpu, rowClip);
                    for (int i = 0; i < rootDocs.Count; i++)
                    {
                        float cx = rowX + i * (docCardW + cardGap) - _homeDocsScrollX;
                        if (cx + docCardW < rowClip.X || cx > rowClip.X + rowClip.Width) continue;
                        var cardRect = new GpuRect(cx, y, docCardW, docCardH);
                        RenderDocumentCard(gpu, cache, vm, rootDocs[i].Path, rootDocs[i].Name, cardRect, rowClip, theme);
                    }
                    RenderHorizontalEdgeFade(gpu, icons, rowClip, _homeDocsScrollX, _homeDocsMaxScrollX,
                        step => _homeDocsScrollX = Math.Clamp(_homeDocsScrollX + step, 0f, _homeDocsMaxScrollX), theme);
                    GpuDraw.PopClip(gpu);
                    y += docCardH + 24f;
                }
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
                float totalRowW = folderDocs.Count * docCardW + (folderDocs.Count - 1) * cardGap;
                _homeDocsMaxScrollX = Math.Max(0f, totalRowW - contentW);
                if (_homeDocsScrollX > _homeDocsMaxScrollX) _homeDocsScrollX = _homeDocsMaxScrollX;

                RenderHorizontalSectionHeader(gpu, cache, icons, "Documents", rowX, y, contentW, _homeDocsScrollX, _homeDocsMaxScrollX,
                    step => _homeDocsScrollX = Math.Clamp(_homeDocsScrollX + step, 0f, _homeDocsMaxScrollX), theme);
                y += 28f;

                var rowClip = new GpuRect(rowX - 8f, y - 8f, contentW + 16f, docCardH + 16f);
                _homeDocsRowRect = rowClip;
                GpuDraw.PushClip(gpu, rowClip);
                for (int i = 0; i < folderDocs.Count; i++)
                {
                    float cx = rowX + i * (docCardW + cardGap) - _homeDocsScrollX;
                    if (cx + docCardW < rowClip.X || cx > rowClip.X + rowClip.Width) continue;
                    var cardRect = new GpuRect(cx, y, docCardW, docCardH);
                    RenderDocumentCard(gpu, cache, vm, folderDocs[i].Path, folderDocs[i].Name, cardRect, rowClip, theme);
                }
                RenderHorizontalEdgeFade(gpu, icons, rowClip, _homeDocsScrollX, _homeDocsMaxScrollX,
                    step => _homeDocsScrollX = Math.Clamp(_homeDocsScrollX + step, 0f, _homeDocsMaxScrollX), theme);
                GpuDraw.PopClip(gpu);
                y += docCardH + 24f;
            }
        }

        float totalContentH = (y - startY) + 24f;
        _homeMaxScrollY = Math.Max(0f, totalContentH - viewRect.Height);
        if (_homeScrollY > _homeMaxScrollY) _homeScrollY = _homeMaxScrollY;

        GpuDraw.PopClip(gpu);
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

    private static DateTime GetItemModifiedUtc(ExplorerItem item)
    {
        if (!item.IsFolder)
            return File.Exists(item.Path) ? File.GetLastWriteTimeUtc(item.Path) : DateTime.MinValue;

        var latest = Directory.Exists(item.Path) ? Directory.GetLastWriteTimeUtc(item.Path) : DateTime.MinValue;
        foreach (var child in item.Children)
        {
            if (File.Exists(child.Path))
            {
                var t = File.GetLastWriteTimeUtc(child.Path);
                if (t > latest) latest = t;
            }
        }
        return latest;
    }

    private void RenderRecentCard(GpuDevice gpu, TextLayoutCache cache, MainViewModel vm, DocumentItem doc, GpuRect rect, ThemePalette theme)
    {
        var hovered = rect.Contains(_hoverX, _hoverY);
        var (ht, liftY) = AnimateHover($"recent.{doc.Path}", hovered);
        var drawRect = new GpuRect(rect.X, rect.Y + liftY, rect.Width, rect.Height);
        GpuDraw.FillNeumorphicRaised(gpu, drawRect, 8f, theme);
        if (ht > 0.01f)
            GpuDraw.DrawRoundedRect(gpu, drawRect, 8f, LerpColor(theme.Border, theme.Accent, ht));

        var dotColor = theme.Accent;
        PushHoverScale(gpu, drawRect, ht);
        GpuDraw.FillRoundedRect(gpu, new GpuRect(drawRect.X + 12f, drawRect.Y + 14f, 8f, 8f), 4f, dotColor);
        GpuDraw.DrawText(gpu, cache, doc.Title, new GpuRect(drawRect.X + 26f, drawRect.Y + 10f, drawRect.Width - 38f, 22f), theme.TextPrimary, 13f, bold: true);

        var rel = File.Exists(doc.Path) ? HomePreviewCache.FormatRelativeTime(File.GetLastWriteTime(doc.Path)) : string.Empty;
        GpuDraw.DrawText(gpu, cache, rel, new GpuRect(drawRect.X + 12f, drawRect.Y + drawRect.Height - 26f, drawRect.Width - 24f, 18f), theme.TextMuted, 11.5f);
        PopHoverScale(gpu, ht);

        var path = doc.Path;
        _clickTargets.Add((rect, () => { vm.LoadDocument(path); _activePage = AppPageKind.Editor; }));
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
            GpuDraw.DrawRoundedRect(gpu, bodyBackRect, 10f, LerpColor(theme.Border, theme.Accent, ht));

        // Stacked paper sheets peeking out
        if (folder.Children.Count > 1)
        {
            var backSheet = new GpuRect(rect.X + 18f, rect.Y + 18f, rect.Width - 36f, rect.Height - 40f);
            GpuDraw.FillRoundedRect(gpu, backSheet, 6f, theme.HoverBackground);
            GpuDraw.DrawRoundedRect(gpu, backSheet, 6f, theme.Border);
        }

        var frontSheet = new GpuRect(rect.X + 12f, rect.Y + 24f, rect.Width - 24f, rect.Height - 40f);
        GpuDraw.FillRoundedRect(gpu, frontSheet, 6f, theme.TabActiveBackground);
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
        GpuDraw.DrawRoundedRect(gpu, rect, 10f, hovered ? theme.Accent : theme.Border);

        // Folder name & item count
        GpuDraw.DrawText(gpu, cache, folder.Name, new GpuRect(pocketRect.X + 14f, pocketRect.Y + pocketRect.Height - 46f, pocketRect.Width - 28f, 22f), theme.TextPrimary, 14f, bold: true);
        var countText = folder.Children.Count == 1 ? "1 item" : $"{folder.Children.Count} items";
        GpuDraw.DrawText(gpu, cache, countText, new GpuRect(pocketRect.X + 14f, pocketRect.Y + pocketRect.Height - 24f, pocketRect.Width - 28f, 18f), theme.TextSecondary, 12f);

        var folderPath = folder.Path;
        _clickTargets.Add((rect, () => { _homeFolderPath = folderPath; _homeScrollY = 0f; _homeDocsScrollX = 0f; }));
    }

    private void RenderHorizontalSectionHeader(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        string title,
        float x,
        float y,
        float width,
        float scrollX,
        float maxScrollX,
        Action<float> onScrollStep,
        ThemePalette theme)
    {
        GpuDraw.DrawText(gpu, cache, title, new GpuRect(x, y + 2f, 200f, 20f), theme.TextSecondary, 12.5f, bold: true);
    }

    private void RenderHorizontalEdgeFade(
        GpuDevice gpu,
        SvgIconCache icons,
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
        var bg = theme.SurfaceBackground;
        var transparent = new GpuColor(bg.R, bg.G, bg.B, 0f);
        var solid = new GpuColor(bg.R, bg.G, bg.B, 1f);

        if (scrollX > 0.5f)
        {
            float w = Math.Min(fadeW, rowClip.Width * 0.30f);
            float sw = Math.Min(solidEdgeW, w * 0.25f);
            GpuDraw.FillRect(gpu, new GpuRect(rowClip.X, rowClip.Y, sw, rowClip.Height), solid);
            GpuDraw.FillHorizontalGradientRect(gpu, new GpuRect(rowClip.X + sw, rowClip.Y, w - sw, rowClip.Height), solid, transparent);

            var btnRect = new GpuRect(rowClip.X + 6f, rowClip.Y + (rowClip.Height - btnSize) * 0.5f, btnSize, btnSize);
            var hovered = btnRect.Contains(_hoverX, _hoverY);
            GpuDraw.FillRoundedRect(gpu, btnRect, btnSize * 0.5f, hovered ? theme.HoverBackground : theme.TabActiveBackground);
            GpuDraw.DrawRoundedRect(gpu, btnRect, btnSize * 0.5f, hovered ? theme.Accent : theme.Border);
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
            GpuDraw.DrawRoundedRect(gpu, btnRect, btnSize * 0.5f, hovered ? theme.Accent : theme.Border);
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
            GpuDraw.DrawRoundedRect(gpu, drawRect, 10f, LerpColor(theme.Border, theme.Accent, ht), 2f);

        var textClip = new GpuRect(drawRect.X + 14f, drawRect.Y + 12f, drawRect.Width - 28f, drawRect.Height - 24f);
        PushHoverScale(gpu, textClip, ht);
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

        var modified = File.Exists(path) ? HomePreviewCache.FormatRelativeTime(File.GetLastWriteTime(path)) : string.Empty;
        GpuDraw.DrawText(gpu, cache, modified, new GpuRect(drawRect.X + 16f, drawRect.Y + drawRect.Height - 26f, drawRect.Width - 32f, 18f), theme.TextMuted, 11f);
        PopHoverScale(gpu, ht);

        _clickTargets.Add((rect, () => { vm.LoadDocument(path); _activePage = AppPageKind.Editor; }));
    }

    private void RenderSearch(GpuDevice gpu, TextLayoutCache cache, MainViewModel vm, GpuRect rect, ThemePalette theme)
    {
        GpuDraw.FillRoundedRect(gpu, rect, 6f, theme.SurfaceBackground);
        var box = new GpuRect(rect.X + 36, rect.Y + 28, Math.Min(480f, rect.Width - 72f), 34f);
        GpuDraw.FillRoundedRect(gpu, box, 6f, theme.TabActiveBackground);
        GpuDraw.DrawRoundedRect(gpu, box, 6f, theme.Accent);
        var display = _searchQuery.Length == 0 ? "Type to search notes…" : _searchQuery;
        GpuDraw.DrawText(gpu, cache, display, new GpuRect(box.X + 12, box.Y + 8, box.Width - 24, 20),
            _searchQuery.Length == 0 ? theme.TextMuted : theme.TextPrimary, 13f);

        float y = rect.Y + 78f;
        foreach (var res in vm.SearchResults.Take(20))
        {
            var row = new GpuRect(rect.X + 36, y, rect.Width - 72f, 28f);
            GpuDraw.DrawText(gpu, cache, $"{res.DocumentTitle} — {res.Snippet}", row, theme.TextPrimary, 12.5f);
            var r = res;
            _clickTargets.Add((row, () =>
            {
                vm.LoadDocument(r.DocumentPath);
                if (r.BlockId.Length > 0) vm.ActiveDocument?.RequestFocus(r.BlockId, -1);
                _activePage = AppPageKind.Editor;
            }));
            y += 30f;
        }
    }

    private void RenderGraph(GpuDevice gpu, TextLayoutCache cache, MainViewModel vm, GpuRect rect, ThemePalette theme)
    {
        GpuDraw.FillRoundedRect(gpu, rect, 6f, theme.SurfaceBackground);
        var docs = vm.Documents.Take(24).ToList();
        GpuDraw.DrawText(gpu, cache, $"Graph ({docs.Count} notes)",
            new GpuRect(rect.X + 24, rect.Y + 20, 300, 24), theme.TextSecondary, 13f);

        if (docs.Count == 0) return;
        var cx = rect.X + rect.Width * 0.5f;
        var cy = rect.Y + rect.Height * 0.5f;
        var radius = Math.Min(rect.Width, rect.Height) * 0.34f;
        var positions = new (DocumentItem Doc, float X, float Y)[docs.Count];

        for (int i = 0; i < docs.Count; i++)
        {
            var angle = (float)(2.0 * Math.PI * i / docs.Count);
            positions[i] = (docs[i], cx + radius * MathF.Cos(angle), cy + radius * MathF.Sin(angle));
        }

        for (int i = 0; i < positions.Length; i++)
        {
            var next = (i + 1) % positions.Length;
            GpuDraw.DrawLine(gpu, positions[i].X, positions[i].Y, positions[next].X, positions[next].Y, theme.Border, 1f);
        }

        foreach (var (doc, nx, ny) in positions)
        {
            var nodeRect = new GpuRect(nx - 6f, ny - 6f, 12f, 12f);
            GpuDraw.FillRoundedRect(gpu, nodeRect, 6f, theme.Accent);
            GpuDraw.DrawText(gpu, cache, doc.Title, new GpuRect(nx + 10f, ny - 8f, 140f, 18f), theme.TextPrimary, 11f);
            var d = doc;
            _clickTargets.Add((new GpuRect(nx - 10f, ny - 10f, 120f, 24f), () => { vm.LoadDocument(d.Path); _activePage = AppPageKind.Editor; }));
        }
    }

    private void RenderSettings(GpuDevice gpu, TextLayoutCache cache, MainViewModel vm, GpuRect rect, ThemePalette theme)
    {
        GpuDraw.FillRoundedRect(gpu, rect, 6f, theme.SurfaceBackground);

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
            if (_settingsSection == sec)
                GpuDraw.FillRoundedRect(gpu, secRect, 6f, theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, sec, new GpuRect(secRect.X + 10, secRect.Y + 6, secRect.Width - 20, 20),
                _settingsSection == sec ? theme.TextPrimary : theme.TextSecondary, 13f, bold: _settingsSection == sec);
            var captured = sec;
            _clickTargets.Add((secRect, () => { _settingsSection = captured; _activeSettingsField = string.Empty; }));
            sy += 34f;
        }

        // Right settings content
        var contentX = rect.X + sideW + 32f;
        var contentW = Math.Min(680f, rect.Width - sideW - 64f);
        var y = rect.Y + 24f;

        GpuDraw.DrawText(gpu, cache, _settingsSection, new GpuRect(contentX, y, contentW, 28), theme.TextPrimary, 20f, bold: true);
        y += 28f;
        var subtitle = _settingsSection switch
        {
            "General" => "Startup and general behavior",
            "Appearance" => "Customize theme, fonts, gradient and wallpaper",
            _ => "Developer and diagnostic options"
        };
        GpuDraw.DrawText(gpu, cache, subtitle, new GpuRect(contentX, y, contentW, 20), theme.TextSecondary, 12.5f);
        y += 32f;

        if (_settingsSection == "General")
        {
            var cardRect = new GpuRect(contentX, y, contentW, 200f);
            GpuDraw.FillRoundedRect(gpu, cardRect, 8f, theme.TabActiveBackground);
            GpuDraw.DrawRoundedRect(gpu, cardRect, 8f, theme.Border);

            void DrawToggleRow(float rowY, string title, string desc, bool isOn, Action onToggle)
            {
                var row = new GpuRect(cardRect.X + 16f, rowY, cardRect.Width - 32f, 48f);
                GpuDraw.DrawText(gpu, cache, title, new GpuRect(row.X, row.Y + 2f, 260f, 20f), theme.TextPrimary, 13f);
                GpuDraw.DrawText(gpu, cache, desc, new GpuRect(row.X, row.Y + 24f, 320f, 16f), theme.TextMuted, 11.5f);

                var toggleRect = new GpuRect(row.X + row.Width - 64f, row.Y + 10f, 64f, 28f);
                GpuDraw.FillRoundedRect(gpu, toggleRect, 14f, isOn ? theme.Accent : theme.SurfaceBackground);
                GpuDraw.DrawRoundedRect(gpu, toggleRect, 14f, isOn ? theme.Accent : theme.Border);
                GpuDraw.DrawText(gpu, cache, isOn ? "On" : "Off", new GpuRect(toggleRect.X + (isOn ? 22f : 20f), toggleRect.Y + 5f, 30f, 18f),
                    isOn ? GpuColor.FromHex(0xFFFFFF, 1f) : theme.TextSecondary, 12f, bold: isOn);
                _clickTargets.Add((toggleRect, onToggle));
            }

            DrawToggleRow(cardRect.Y + 14f,
                "Open last document on startup",
                "Otherwise opens the homepage on launch",
                vm.Preferences.RestoreLastSession,
                () => vm.Preferences.RestoreLastSession = !vm.Preferences.RestoreLastSession);

            GpuDraw.DrawLine(gpu, cardRect.X + 16f, cardRect.Y + 70f, cardRect.X + cardRect.Width - 16f, cardRect.Y + 70f, theme.Border, 0.5f);

            DrawToggleRow(cardRect.Y + 78f,
                "Reduce motion",
                "Disable custom UI and page switching animations",
                vm.Preferences.ReduceMotion,
                () => vm.Preferences.ReduceMotion = !vm.Preferences.ReduceMotion);

            GpuDraw.DrawLine(gpu, cardRect.X + 16f, cardRect.Y + 134f, cardRect.X + cardRect.Width - 16f, cardRect.Y + 134f, theme.Border, 0.5f);

            var transRow = new GpuRect(cardRect.X + 16f, cardRect.Y + 142f, cardRect.Width - 32f, 48f);
            var motionOff = vm.Preferences.ReduceMotion;
            GpuDraw.DrawText(gpu, cache, "Page switching animation", new GpuRect(transRow.X, transRow.Y + 2f, 240f, 20f),
                motionOff ? theme.TextMuted : theme.TextPrimary, 13f);
            GpuDraw.DrawText(gpu, cache, motionOff ? "Inactive while Reduce motion is On" : "Choose how pages transition",
                new GpuRect(transRow.X, transRow.Y + 24f, 260f, 16f), theme.TextMuted, 11.5f);

            var styles = new (string Id, string Label)[]
            {
                ("DepthZoom", "Depth Zoom"),
                ("Overlay", "Overlay"),
                ("Cube3D", "3D Cube")
            };
            float bx = transRow.X + transRow.Width - 266f;
            foreach (var (id, label) in styles)
            {
                var pill = new GpuRect(bx, transRow.Y + 10f, 84f, 28f);
                var active = !motionOff && vm.Preferences.PageTransitionStyle == id;
                var bg = motionOff
                    ? theme.SurfaceBackground
                    : (active ? theme.Accent : theme.SurfaceBackground);
                var border = motionOff
                    ? theme.Border
                    : (active ? theme.Accent : theme.Border);
                var fg = motionOff
                    ? theme.TextMuted
                    : (active ? GpuColor.FromHex(0xFFFFFF, 1f) : theme.TextSecondary);
                GpuDraw.FillRoundedRect(gpu, pill, 6f, bg);
                GpuDraw.DrawRoundedRect(gpu, pill, 6f, border);
                GpuDraw.DrawText(gpu, cache, label, new GpuRect(pill.X + 8f, pill.Y + 6f, 68f, 16f), fg, 11.5f, bold: active);
                if (!motionOff)
                {
                    var capturedId = id;
                    _clickTargets.Add((pill, () => vm.Preferences.PageTransitionStyle = capturedId));
                }
                bx += 90f;
            }
        }
        else if (_settingsSection == "Appearance")
        {
            var cardRect = new GpuRect(contentX, y, contentW, 380f);
            GpuDraw.FillRoundedRect(gpu, cardRect, 8f, theme.TabActiveBackground);
            GpuDraw.DrawRoundedRect(gpu, cardRect, 8f, theme.Border);

            float ry = y + 12f;
            void DrawRow(string title, string desc, Action<GpuRect> drawRight)
            {
                var rowRect = new GpuRect(contentX + 16, ry, contentW - 32, 48f);
                GpuDraw.DrawText(gpu, cache, title, new GpuRect(rowRect.X, rowRect.Y + 4, 280, 20), theme.TextPrimary, 13f, bold: true);
                GpuDraw.DrawText(gpu, cache, desc, new GpuRect(rowRect.X, rowRect.Y + 24, 340, 18), theme.TextSecondary, 11.5f);
                drawRight(rowRect);
                ry += 56f;
                GpuDraw.DrawLine(gpu, contentX + 16, ry - 4f, contentX + contentW - 16, ry - 4f, theme.Border, 0.5f);
            }

            // 1. Color scheme (System / Light / Dark)
            DrawRow("Color scheme", "Choose System, Light, or Dark theme", r =>
            {
                var scheme = string.IsNullOrEmpty(vm.Preferences.Theme) ? "System" : vm.Preferences.Theme;
                var btn = new GpuRect(r.X + r.Width - 110, r.Y + 8, 110, 28);
                GpuDraw.FillRoundedRect(gpu, btn, 5f, theme.SurfaceBackground);
                GpuDraw.DrawRoundedRect(gpu, btn, 5f, theme.Border);
                GpuDraw.DrawText(gpu, cache, scheme, new GpuRect(btn.X + 12, btn.Y + 6, 86, 18), theme.TextPrimary, 12f);
                _clickTargets.Add((btn, () =>
                {
                    var next = scheme switch { "System" => "Light", "Light" => "Dark", _ => "System" };
                    vm.Preferences.Theme = next == "System" ? string.Empty : next;
                }));
            });

            // 2. UI Font
            DrawRow("UI Font", "Font used throughout the interface", r =>
            {
                var val = string.IsNullOrWhiteSpace(vm.Preferences.SansFont) ? "Geist" : vm.Preferences.SansFont;
                var box = new GpuRect(r.X + r.Width - 180, r.Y + 8, 180, 28);
                GpuDraw.FillRoundedRect(gpu, box, 5f, theme.SurfaceBackground);
                GpuDraw.DrawRoundedRect(gpu, box, 5f, _activeSettingsField == "UiFont" ? theme.Accent : theme.Border);
                GpuDraw.DrawText(gpu, cache, val, new GpuRect(box.X + 10, box.Y + 6, 160, 18), theme.TextPrimary, 12f);
                _clickTargets.Add((box, () => _activeSettingsField = "UiFont"));
            });

            // 3. Editor Font
            DrawRow("Editor Font", "Font used for notes in the editor", r =>
            {
                var val = string.IsNullOrWhiteSpace(vm.Preferences.SerifFont) ? "Merriweather 48pt" : vm.Preferences.SerifFont;
                var box = new GpuRect(r.X + r.Width - 180, r.Y + 8, 180, 28);
                GpuDraw.FillRoundedRect(gpu, box, 5f, theme.SurfaceBackground);
                GpuDraw.DrawRoundedRect(gpu, box, 5f, _activeSettingsField == "EditorFont" ? theme.Accent : theme.Border);
                GpuDraw.DrawText(gpu, cache, val, new GpuRect(box.X + 10, box.Y + 6, 160, 18), theme.TextPrimary, 12f);
                _clickTargets.Add((box, () => _activeSettingsField = "EditorFont"));
            });

            // 4. Code Font
            DrawRow("Code Font", "Font used for code blocks and inline code", r =>
            {
                var val = string.IsNullOrWhiteSpace(vm.Preferences.CodeFont) ? "Cascadia Code" : vm.Preferences.CodeFont;
                var box = new GpuRect(r.X + r.Width - 180, r.Y + 8, 180, 28);
                GpuDraw.FillRoundedRect(gpu, box, 5f, theme.SurfaceBackground);
                GpuDraw.DrawRoundedRect(gpu, box, 5f, _activeSettingsField == "CodeFont" ? theme.Accent : theme.Border);
                GpuDraw.DrawText(gpu, cache, val, new GpuRect(box.X + 10, box.Y + 6, 160, 18), theme.TextPrimary, 12f);
                _clickTargets.Add((box, () => _activeSettingsField = "CodeFont"));
            });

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
                GpuDraw.FillRoundedRect(gpu, browse, 5f, theme.SurfaceBackground);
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

                GpuDraw.FillRoundedRect(gpu, clear, 5f, theme.SurfaceBackground);
                GpuDraw.DrawRoundedRect(gpu, clear, 5f, theme.Border);
                GpuDraw.DrawText(gpu, cache, "Clear", new GpuRect(clear.X + 14, clear.Y + 6, 44, 18), theme.TextSecondary, 12f);
                _clickTargets.Add((clear, () => vm.Preferences.WallpaperPath = string.Empty));
            });
        }
        else if (_settingsSection == "Developer")
        {
            var cardRect = new GpuRect(contentX, y, contentW, 76f);
            GpuDraw.FillRoundedRect(gpu, cardRect, 8f, theme.TabActiveBackground);
            GpuDraw.DrawRoundedRect(gpu, cardRect, 8f, theme.Border);

            var rowRect = new GpuRect(contentX + 16, y + 14, contentW - 32, 48f);
            GpuDraw.DrawText(gpu, cache, "Block Border Highlight", new GpuRect(rowRect.X, rowRect.Y + 4, 280, 20), theme.TextPrimary, 13f, bold: true);
            GpuDraw.DrawText(gpu, cache, "Display visual debug borders around editor blocks", new GpuRect(rowRect.X, rowRect.Y + 24, 360, 18), theme.TextSecondary, 11.5f);

            var toggle = new GpuRect(rowRect.X + rowRect.Width - 64, rowRect.Y + 10, 64, 28);
            GpuDraw.FillRoundedRect(gpu, toggle, 14f, vm.Preferences.ShowBlockDebugBorders ? theme.Accent : theme.SurfaceBackground);
            GpuDraw.DrawRoundedRect(gpu, toggle, 14f, theme.Border);
            GpuDraw.DrawText(gpu, cache, vm.Preferences.ShowBlockDebugBorders ? "On" : "Off",
                new GpuRect(toggle.X + 18, toggle.Y + 6, 32, 18), theme.TextPrimary, 12f);
            _clickTargets.Add((toggle, () => vm.Preferences.ShowBlockDebugBorders = !vm.Preferences.ShowBlockDebugBorders));
        }
    }

    public bool OnPointerDown(MainViewModel vm, float x, float y)
    {
        if (_activePage == AppPageKind.Editor && _splitRenderer.OnPointerDown(vm.Workspace, x, y))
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
        if (_activePage == AppPageKind.Editor && _splitRenderer.OnPointerMove(vm.Workspace, x, y))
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
        if (_activePage == AppPageKind.Editor)
            _splitRenderer.OnPointerUp(vm.Workspace);
    }

    public void OnWheel(MainViewModel vm, int delta)
    {
        if (_activePage == AppPageKind.Editor)
            _splitRenderer.ActiveSurface(vm.Workspace)?.OnWheel(delta);
        else if (_activePage == AppPageKind.Home)
        {
            if (_homeFoldersMaxScrollX > 0f && _homeFoldersRowRect.Contains(_hoverX, _hoverY))
                Program.Motion.AddScrollImpulse("home.foldersX", -delta * 0.55f, 0f, _homeFoldersMaxScrollX);
            else if (_homeDocsMaxScrollX > 0f && _homeDocsRowRect.Contains(_hoverX, _hoverY))
                Program.Motion.AddScrollImpulse("home.docsX", -delta * 0.55f, 0f, _homeDocsMaxScrollX);
            else
                Program.Motion.AddScrollImpulse("home.scrollY", -delta * 0.45f, 0f, _homeMaxScrollY);
        }
    }

    public bool OnChar(MainViewModel vm, char ch)
    {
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
        if (_activePage == AppPageKind.Search && !char.IsControl(ch))
        {
            _searchQuery += ch;
            vm.Search(_searchQuery);
            return true;
        }
        return _activePage == AppPageKind.Editor && (_splitRenderer.ActiveSurface(vm.Workspace)?.OnChar(ch) ?? false);
    }

    public bool OnKeyDown(MainViewModel vm, int vk, bool ctrl, bool shift)
    {
        if (ctrl && vk == 'S') { vm.Save(); return true; }
        if (_activePage == AppPageKind.Settings && vk == Win32.VK_BACK && !string.IsNullOrEmpty(_activeSettingsField))
        {
            switch (_activeSettingsField)
            {
                case "SettingsSearch" when _settingsSearch.Length > 0: _settingsSearch = _settingsSearch[..^1]; return true;
                case "UiFont" when vm.Preferences.SansFont.Length > 0: vm.Preferences.SansFont = vm.Preferences.SansFont[..^1]; return true;
                case "EditorFont" when vm.Preferences.SerifFont.Length > 0: vm.Preferences.SerifFont = vm.Preferences.SerifFont[..^1]; return true;
                case "CodeFont" when vm.Preferences.CodeFont.Length > 0: vm.Preferences.CodeFont = vm.Preferences.CodeFont[..^1]; return true;
            }
        }
        if (_activePage == AppPageKind.Search && vk == Win32.VK_BACK && _searchQuery.Length > 0)
        {
            _searchQuery = _searchQuery[..^1];
            vm.Search(_searchQuery);
            return true;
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
