using Templnote.App.Gpu;
using Templnote.App.Ui;
using Templnote.App.ViewModels;
using Templnote.Core;

namespace Templnote.App.Editor;

/// <summary>
/// Renders EditorWorkspaceTree&lt;EditorTabItem&gt; directly on the GPU scene graph,
/// supporting arbitrary nested vertical/horizontal splits, per-pane tab bars,
/// and draggable splitters.
/// </summary>
public sealed class SplitTreeRenderer : IDisposable
{
    private readonly Dictionary<Guid, GpuEditorSurface> _surfaces = new();
    private readonly HashSet<Guid> _renderedPanes = new();
    private readonly HashSet<int> _seenSplits = new();
    private readonly HashSet<int> _renderedSplits = new();
    private readonly Dictionary<Guid, EditorTabItem?> _lastActiveTabs = new();
    private readonly List<(GpuRect Rect, Action OnClick, GpuEditorSurface? Surface)> _clickTargets = new();
    private readonly List<(GpuRect Rect, SplitNode<EditorTabItem> Split, GpuRect Container)> _splitterTargets = new();
    private SplitNode<EditorTabItem>? _draggingSplit;
    private GpuRect _draggingContainer;

    public event Action? SearchRequested;

    public void Dispose()
    {
        foreach (var surface in _surfaces.Values) surface.Dispose();
        _surfaces.Clear();
    }

    public void Render(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        WallpaperCache images,
        EditorWorkspaceViewModel workspace,
        GpuRect bounds,
        ThemePalette theme)
    {
        _clickTargets.Clear();
        _splitterTargets.Clear();
        _renderedPanes.Clear();
        _renderedSplits.Clear();
        RenderNode(gpu, cache, icons, images, workspace, workspace.Root, bounds, theme);
        _seenSplits.IntersectWith(_renderedSplits);
        if (_surfaces.Count > _renderedPanes.Count)
        {
            foreach (var id in _surfaces.Keys.Where(k => !_renderedPanes.Contains(k)).ToList())
            {
                if (_surfaces.Remove(id, out var stale)) stale.Dispose();
                _lastActiveTabs.Remove(id);
            }
        }
    }

    private void RenderNode(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        WallpaperCache images,
        EditorWorkspaceViewModel workspace,
        SplitTreeNode<EditorTabItem> node,
        GpuRect bounds,
        ThemePalette theme)
    {
        if (node is PaneNode<EditorTabItem> pane)
        {
            RenderPane(gpu, cache, icons, images, workspace, pane, bounds, theme);
            return;
        }

        var split = (SplitNode<EditorTabItem>)node;
        const float splitterSize = 5f;
        var isVert = split.Orientation == SplitOrientation.Vertical;
        var total = isVert ? bounds.Width : bounds.Height;
        var avail = Math.Max(0f, total - splitterSize);
        var hash = split.GetHashCode();
        _renderedSplits.Add(hash);
        var splitKey = $"split.{(isVert ? "v" : "h")}.{hash}";
        var minPane = Math.Min(80f, avail * 0.5f);
        var targetFirst = Math.Clamp(avail * (float)split.Ratio, minPane, Math.Max(minPane, avail - minPane));
        if (_seenSplits.Add(hash))
            Program.Motion.Snap(splitKey, targetFirst);
        var first = Math.Clamp(
            _draggingSplit == split ? targetFirst : Program.Motion.Spring(splitKey, targetFirst, 300f, 34f),
            minPane, Math.Max(minPane, avail - minPane));
        var second = Math.Max(0f, avail - first);

        var r1 = isVert
            ? new GpuRect(bounds.X, bounds.Y, first, bounds.Height)
            : new GpuRect(bounds.X, bounds.Y, bounds.Width, first);
        var rSplit = isVert
            ? new GpuRect(bounds.X + first, bounds.Y, splitterSize, bounds.Height)
            : new GpuRect(bounds.X, bounds.Y + first, bounds.Width, splitterSize);
        var r2 = isVert
            ? new GpuRect(bounds.X + first + splitterSize, bounds.Y, second, bounds.Height)
            : new GpuRect(bounds.X, bounds.Y + first + splitterSize, bounds.Width, second);

        RenderNode(gpu, cache, icons, images, workspace, split.First, r1, theme);
        if (isVert)
            GpuDraw.DrawLine(gpu, rSplit.X + 2.5f, rSplit.Y, rSplit.X + 2.5f, rSplit.Y + rSplit.Height, theme.Border);
        else
            GpuDraw.DrawLine(gpu, rSplit.X, rSplit.Y + 2.5f, rSplit.X + rSplit.Width, rSplit.Y + 2.5f, theme.Border);
        _splitterTargets.Add((rSplit, split, bounds));
        RenderNode(gpu, cache, icons, images, workspace, split.Second, r2, theme);
    }

    private void RenderPane(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        WallpaperCache images,
        EditorWorkspaceViewModel workspace,
        PaneNode<EditorTabItem> pane,
        GpuRect bounds,
        ThemePalette theme)
    {
        const float tabBarH = 34f;
        var tabBarRect = new GpuRect(bounds.X, bounds.Y, bounds.Width, tabBarH);
        var surfaceRect = new GpuRect(bounds.X, bounds.Y + tabBarH, bounds.Width, Math.Max(1f, bounds.Height - tabBarH));

        // Search, Split Right (|) and Split Down (—) buttons on the right (registered before tabs so they always win)
        var splitDownRect = new GpuRect(tabBarRect.X + tabBarRect.Width - 30f, tabBarRect.Y + 5f, 24f, 24f);
        var splitRightRect = new GpuRect(splitDownRect.X - 28f, tabBarRect.Y + 5f, 24f, 24f);
        var searchRect = new GpuRect(splitRightRect.X - 28f, tabBarRect.Y + 5f, 24f, 24f);
        GpuDraw.PushClip(gpu, tabBarRect);
        try
        {
            icons.DrawIcon("ic_fluent_search_16_regular.svg", searchRect.X + 4f, searchRect.Y + 4f, 15f, theme.TextSecondary);
            icons.DrawIcon("ic_fluent_layout_column_two_16_regular.svg", splitRightRect.X + 4f, splitRightRect.Y + 4f, 15f, theme.TextSecondary);
            icons.DrawIcon("ic_fluent_layout_row_two_16_regular.svg", splitDownRect.X + 4f, splitDownRect.Y + 4f, 15f, theme.TextSecondary);
            _clickTargets.Add((searchRect, () => SearchRequested?.Invoke(), null));
            _clickTargets.Add((splitRightRect, () => workspace.SplitPane(pane, SplitOrientation.Vertical), null));
            _clickTargets.Add((splitDownRect, () => workspace.SplitPane(pane, SplitOrientation.Horizontal), null));

            float actionsLeft = searchRect.X - 6f;
            float stripAvailW = Math.Max(60f, actionsLeft - (tabBarRect.X + 6f) - 28f);
            float rawTotalW = 0f;
            foreach (var tab in pane.Tabs)
            {
                var tTitle = tab.HasUnsavedChanges ? $"{tab.Title} •" : tab.Title;
                rawTotalW += Math.Clamp(tTitle.Length * 7.5f + 38f, 90f, 180f) + 3f;
            }
            float shrink = rawTotalW > stripAvailW && rawTotalW > 0f ? stripAvailW / rawTotalW : 1f;

            // Register '+' New tab button before tabRects so it is never intercepted by the last tab
            var newTabX = Math.Min(tabBarRect.X + 6f + rawTotalW * shrink + 2f, actionsLeft - 24f);
            var newTabRect = new GpuRect(newTabX, tabBarRect.Y + 6f, 24f, 24f);
            GpuDraw.DrawText(gpu, cache, "+", newTabRect, theme.TextSecondary, 14f);
            _clickTargets.Add((newTabRect, () =>
            {
                workspace.SetActivePane(pane);
                Program.ViewModel.NewDocument("Untitled", targetPane: pane);
            }, null));

            GpuDraw.PushClip(gpu, new GpuRect(tabBarRect.X, tabBarRect.Y, Math.Max(1f, newTabX - 2f - tabBarRect.X), tabBarH));
            try
            {
                float tx = tabBarRect.X + 6f;
                float targetIndX = tx;
                float targetIndW = 0f;
                foreach (var tab in pane.Tabs)
                {
                    var isActive = ReferenceEquals(tab, pane.ActiveTab);
                    var title = tab.HasUnsavedChanges ? $"{tab.Title} •" : tab.Title;
                    var idealW = Math.Clamp(title.Length * 7.5f + 38f, 90f, 180f);
                    var tabW = Math.Max(48f, idealW * shrink);
                    var tabRect = new GpuRect(tx, tabBarRect.Y + 4f, tabW, tabBarH - 4f);

                    if (isActive)
                    {
                        targetIndX = tabRect.X;
                        targetIndW = tabRect.Width;
                    }

                    GpuDraw.DrawText(gpu, cache, title,
                        new GpuRect(tabRect.X + 8f, tabRect.Y + 6f, Math.Max(12f, tabW - 28f), 20f),
                        isActive ? theme.TextPrimary : theme.TextSecondary, 12f);

                    var closeRect = new GpuRect(tabRect.X + tabW - 22f, tabRect.Y + 5f, 18f, 18f);
                    GpuDraw.DrawText(gpu, cache, "×", closeRect, theme.TextSecondary, 13f);

                    var capturedTab = tab;
                    _clickTargets.Add((closeRect, () => workspace.CloseTab(pane, capturedTab), null));
                    _clickTargets.Add((tabRect, () => workspace.SelectTab(pane, capturedTab), null));

                    tx += tabW + 3f;
                }

                if (targetIndW > 0f)
                {
                    var indX = Program.Motion.Spring($"tab.indX.{pane.Id}", targetIndX, 300f, 24f);
                    var indW = Program.Motion.Spring($"tab.indW.{pane.Id}", targetIndW, 300f, 24f);
                    var indRect = new GpuRect(indX, tabBarRect.Y + tabBarH - 3f, indW, 2.5f);
                    var indColor = pane.IsFocused && workspace.Tree.PaneCount > 1 ? theme.Accent : theme.TextSecondary;
                    GpuDraw.FillRoundedRect(gpu, indRect, 1.25f, indColor);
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

        // Editor surface
        _renderedPanes.Add(pane.Id);
        if (!_surfaces.TryGetValue(pane.Id, out var surface))
        {
            surface = new GpuEditorSurface();
            _surfaces[pane.Id] = surface;
        }
        if (!_lastActiveTabs.TryGetValue(pane.Id, out var prevTab) || !ReferenceEquals(prevTab, pane.ActiveTab))
        {
            _lastActiveTabs[pane.Id] = pane.ActiveTab;
            Program.Motion.Snap($"tab.slide.{pane.Id}", 10f);
        }
        var slideX = Program.Motion.Damp($"tab.slide.{pane.Id}", 0f, 18f);
        var animatedSurfaceRect = new GpuRect(surfaceRect.X + slideX, surfaceRect.Y, surfaceRect.Width, surfaceRect.Height);
        GpuDraw.PushClip(gpu, surfaceRect);
        surface.SetDocument(pane.ActiveTab?.Document);
        surface.Render(gpu, cache, icons, images, animatedSurfaceRect, theme, isActivePane: pane.Id == workspace.ActivePane.Id);
        GpuDraw.PopClip(gpu);

        _clickTargets.Add((surfaceRect, () => workspace.SetActivePane(pane), surface));
    }

    public GpuEditorSurface? ActiveSurface(EditorWorkspaceViewModel workspace)
        => _surfaces.TryGetValue(workspace.ActivePane.Id, out var s) ? s : null;

    public bool OnPointerDown(float x, float y)
    {
        foreach (var (rect, split, container) in _splitterTargets)
        {
            if (rect.Contains(x, y))
            {
                _draggingSplit = split;
                _draggingContainer = container;
                return true;
            }
        }

        foreach (var (rect, onClick, surfaceTarget) in _clickTargets)
        {
            if (rect.Contains(x, y))
            {
                onClick();
                surfaceTarget?.OnPointerDown(x, y);
                return true;
            }
        }
        return false;
    }

    public bool OnPointerMove(EditorWorkspaceViewModel workspace, float x, float y)
    {
        if (_draggingSplit is not null)
        {
            if (_draggingSplit.Orientation == SplitOrientation.Vertical && _draggingContainer.Width > 20f)
                _draggingSplit.Ratio = (x - _draggingContainer.X) / _draggingContainer.Width;
            else if (_draggingSplit.Orientation == SplitOrientation.Horizontal && _draggingContainer.Height > 20f)
                _draggingSplit.Ratio = (y - _draggingContainer.Y) / _draggingContainer.Height;
            return true;
        }
        bool anySurfaceMoved = false;
        foreach (var surface in _surfaces.Values)
            if (surface.OnPointerMove(x, y)) anySurfaceMoved = true;
        return anySurfaceMoved;
    }

    public void OnPointerUp(EditorWorkspaceViewModel workspace)
    {
        _draggingSplit = null;
        ActiveSurface(workspace)?.OnPointerUp();
    }
}
