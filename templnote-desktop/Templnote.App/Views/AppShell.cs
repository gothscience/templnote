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
    private AppPageKind _activePage = AppPageKind.Editor;
    private bool _navCollapsed = Preferences.Instance.NavPaneCollapsed;
    private bool _explorerCollapsed = !Preferences.Instance.ExpandExplorerOnLaunch;
    private string _searchQuery = string.Empty;
    private string _settingsSection = "Appearance";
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

        if (!string.IsNullOrWhiteSpace(vm.Preferences.WallpaperPath))
            wallpaper.Draw(vm.Preferences.WallpaperPath, width, height);
        else if (theme.GetActiveGradient() is { } grad)
            GpuDraw.FillGradientRect(gpu, new GpuRect(0, 0, width, height), grad.Start, grad.End);

        const float captionH = 34f;
        var navW = _navCollapsed ? 0f : 48f;
        var explorerW = _explorerCollapsed ? 0f : 200f;

        RenderCaptionBar(gpu, cache, icons, vm, width, captionH, theme);

        if (!_navCollapsed)
            RenderNavRail(gpu, icons, new GpuRect(0, captionH, navW, height - captionH), theme);

        if (!_explorerCollapsed)
            RenderExplorer(gpu, cache, icons, vm, new GpuRect(navW, captionH, explorerW, height - captionH), theme);

        var contentX = navW + explorerW;
        var contentRect = new GpuRect(contentX, captionH, Math.Max(100f, width - contentX), Math.Max(100f, height - captionH));

        switch (_activePage)
        {
            case AppPageKind.Editor:
                _splitRenderer.Render(gpu, cache, icons, wallpaper, vm.Workspace, contentRect, theme);
                break;
            case AppPageKind.Home:
                RenderHome(gpu, cache, vm, contentRect, theme);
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
            if (_activePage == page || btnRect.Contains(_hoverX, _hoverY))
                GpuDraw.FillNeumorphicInset(gpu, btnRect, 6f, theme);
            if (_activePage == page)
                GpuDraw.FillRoundedRect(gpu, new GpuRect(btnRect.X, btnRect.Y + 8f, 3f, btnRect.Height - 16f), 1.5f, theme.Accent);
            icons.DrawIcon(icon, btnRect.X + 12, btnRect.Y + 10, 16,
                _activePage == page ? theme.Accent : theme.TextSecondary);
            var target = page;
            _clickTargets.Add((btnRect, () => _activePage = target));
            if (!isBottom) y += 40f;
        }
    }

    private void RenderExplorer(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, MainViewModel vm, GpuRect rect, ThemePalette theme)
    {
        GpuDraw.DrawText(gpu, cache, "Files", new GpuRect(rect.X + 12, rect.Y + 8, 80, 20), theme.TextSecondary, 11f, bold: true);
        var newBtn = new GpuRect(rect.X + rect.Width - 32, rect.Y + 6, 24, 24);
        if (newBtn.Contains(_hoverX, _hoverY)) GpuDraw.FillRoundedRect(gpu, newBtn, 5f, theme.HoverBackground);
        GpuDraw.DrawText(gpu, cache, "+", newBtn, theme.TextSecondary, 14f);
        _clickTargets.Add((newBtn, () => { vm.NewDocument("Untitled"); _activePage = AppPageKind.Editor; }));

        var activePath = vm.ActiveDocument?.DocumentPath;
        float y = rect.Y + 34f;
        foreach (var item in vm.ExplorerItems)
        {
            if (y > rect.Y + rect.Height - 24f) break;
            var row = new GpuRect(rect.X + 6, y, rect.Width - 12, 24);
            var isSelected = !item.IsFolder && !string.IsNullOrEmpty(activePath) &&
                             string.Equals(item.Path, activePath, StringComparison.OrdinalIgnoreCase);
            if (isSelected || row.Contains(_hoverX, _hoverY))
                GpuDraw.FillNeumorphicInset(gpu, row, 5f, theme);
            if (isSelected)
                GpuDraw.FillRoundedRect(gpu, new GpuRect(row.X, row.Y + 4f, 3f, row.Height - 8f), 1.5f, theme.Accent);

            var iconName = item.IsFolder
                ? (item.IsExpanded ? "ic_fluent_folder_open_16_regular.svg" : "ic_fluent_folder_16_regular.svg")
                : "ic_fluent_document_16_regular.svg";
            icons.DrawIcon(iconName, row.X + 6, row.Y + 4, 14, theme.TextSecondary);
            var isHovered = row.Contains(_hoverX, _hoverY);
            var textW = (!item.IsFolder && isHovered) ? row.Width - 70 : row.Width - 30;
            GpuDraw.DrawText(gpu, cache, item.Name, new GpuRect(row.X + 26, row.Y + 3, textW, 20), theme.TextPrimary, 12f);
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

    private void RenderHome(GpuDevice gpu, TextLayoutCache cache, MainViewModel vm, GpuRect rect, ThemePalette theme)
    {
        GpuDraw.FillRoundedRect(gpu, rect, 6f, theme.SurfaceBackground);
        GpuDraw.DrawText(gpu, cache, "Templnote", new GpuRect(rect.X + 36, rect.Y + 32, 300, 34), theme.TextPrimary, 24f, bold: true);
        float y = rect.Y + 84f;
        foreach (var doc in vm.Documents.Take(20))
        {
            var row = new GpuRect(rect.X + 36, y, 420, 28);
            GpuDraw.DrawText(gpu, cache, doc.Title, row, theme.TextPrimary, 13f);
            var d = doc;
            _clickTargets.Add((row, () => { vm.LoadDocument(d.Path); _activePage = AppPageKind.Editor; }));
            y += 30f;
        }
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
        foreach (var sec in new[] { "Appearance", "Developer" })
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
        var subtitle = _settingsSection == "Appearance"
            ? "Customize theme, fonts, gradient and wallpaper"
            : "Developer and diagnostic options";
        GpuDraw.DrawText(gpu, cache, subtitle, new GpuRect(contentX, y, contentW, 20), theme.TextSecondary, 12.5f);
        y += 32f;

        if (_settingsSection == "Appearance")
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
