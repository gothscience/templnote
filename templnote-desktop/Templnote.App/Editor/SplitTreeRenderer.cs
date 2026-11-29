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
    private readonly HashSet<Guid> _seenPanes = new();
    private readonly HashSet<int> _seenSplits = new();
    private readonly Dictionary<Guid, EditorTabItem?> _lastActiveTabs = new();
    private readonly List<(GpuRect Rect, Action OnClick, GpuEditorSurface? Surface)> _clickTargets = new();
    private readonly List<(GpuRect Rect, SplitNode<EditorTabItem> Split, GpuRect Container)> _splitterTargets = new();
    private SplitNode<EditorTabItem>? _draggingSplit;
    private GpuRect _draggingContainer;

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
        RenderNode(gpu, cache, icons, images, workspace, workspace.Root, bounds, theme);
        if (_surfaces.Count > _renderedPanes.Count)
        {
            foreach (var id in _surfaces.Keys.Where(k => !_renderedPanes.Contains(k)).ToList())
            {
                if (_surfaces.Remove(id, out var stale)) stale.Dispose();
                _seenPanes.Remove(id);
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

        if (split.Orientation == SplitOrientation.Vertical)
        {
            var splitKey = $"split.v.{split.GetHashCode()}";
            if (_seenSplits.Add(split.GetHashCode()))
                Program.Motion.Snap(splitKey, bounds.Width - splitterSize);
            var targetFirstW = Math.Max(80f, (bounds.Width - splitterSize) * (float)split.Ratio);
            var firstW = _draggingSplit == split
                ? targetFirstW
                : Program.Motion.Spring(splitKey, targetFirstW, 300f, 34f);
            var secondW = Math.Max(80f, bounds.Width - splitterSize - firstW);
            var r1 = new GpuRect(bounds.X, bounds.Y, firstW, bounds.Height);
            var rSplit = new GpuRect(bounds.X + firstW, bounds.Y, splitterSize, bounds.Height);
            var r2 = new GpuRect(bounds.X + firstW + splitterSize, bounds.Y, secondW, bounds.Height);

            RenderNode(gpu, cache, icons, images, workspace, split.First, r1, theme);
            GpuDraw.DrawLine(gpu, rSplit.X + 2.5f, rSplit.Y, rSplit.X + 2.5f, rSplit.Y + rSplit.Height, theme.Border);
            _splitterTargets.Add((rSplit, split, bounds));
            RenderNode(gpu, cache, icons, images, workspace, split.Second, r2, theme);
        }
        else
        {
            var splitKey = $"split.h.{split.GetHashCode()}";
            if (_seenSplits.Add(split.GetHashCode()))
                Program.Motion.Snap(splitKey, bounds.Height - splitterSize);
            var targetFirstH = Math.Max(80f, (bounds.Height - splitterSize) * (float)split.Ratio);
            var firstH = _draggingSplit == split
                ? targetFirstH
                : Program.Motion.Spring(splitKey, targetFirstH, 300f, 34f);
            var secondH = Math.Max(80f, bounds.Height - splitterSize - firstH);
            var r1 = new GpuRect(bounds.X, bounds.Y, bounds.Width, firstH);
            var rSplit = new GpuRect(bounds.X, bounds.Y + firstH, bounds.Width, splitterSize);
            var r2 = new GpuRect(bounds.X, bounds.Y + firstH + splitterSize, bounds.Width, secondH);

            RenderNode(gpu, cache, icons, images, workspace, split.First, r1, theme);
            GpuDraw.DrawLine(gpu, rSplit.X, rSplit.Y + 2.5f, rSplit.X + rSplit.Width, rSplit.Y + 2.5f, theme.Border);
            _splitterTargets.Add((rSplit, split, bounds));
            RenderNode(gpu, cache, icons, images, workspace, split.Second, r2, theme);
        }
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
        if (_seenPanes.Add(pane.Id))
        {
            Program.Motion.Snap($"pane.x.{pane.Id}", bounds.X);
            Program.Motion.Snap($"pane.y.{pane.Id}", bounds.Y);
            Program.Motion.Snap($"pane.w.{pane.Id}", bounds.Width);
            Program.Motion.Snap($"pane.h.{pane.Id}", bounds.Height);
        }
        else if (_draggingSplit is null)
        {
            bounds = new GpuRect(
                Program.Motion.Spring($"pane.x.{pane.Id}", bounds.X, 300f, 34f),
                Program.Motion.Spring($"pane.y.{pane.Id}", bounds.Y, 300f, 34f),
                Program.Motion.Spring($"pane.w.{pane.Id}", bounds.Width, 300f, 34f),
                Program.Motion.Spring($"pane.h.{pane.Id}", bounds.Height, 300f, 34f));
        }

        const float tabBarH = 34f;
        var tabBarRect = new GpuRect(bounds.X, bounds.Y, bounds.Width, tabBarH);
        var surfaceRect = new GpuRect(bounds.X, bounds.Y + tabBarH, bounds.Width, Math.Max(1f, bounds.Height - tabBarH));

        // Tab bar items (clipped to tabBarRect so tabs never overflow into adjacent panes)
        unsafe
        {
            var tabClip = new Silk.NET.Maths.Box2D<float>(tabBarRect.X, tabBarRect.Y, tabBarRect.X + tabBarRect.Width, tabBarRect.Y + tabBarRect.Height);
            gpu.Context->PushAxisAlignedClip(&tabClip, Silk.NET.Direct2D.AntialiasMode.PerPrimitive);
        }
        try
        {
        float tx = tabBarRect.X + 6f;
        float targetIndX = tx;
        float targetIndW = 0f;
        foreach (var tab in pane.Tabs)
        {
            var isActive = ReferenceEquals(tab, pane.ActiveTab);
            var title = tab.HasUnsavedChanges ? $"{tab.Title} •" : tab.Title;
            var tabW = Math.Clamp(title.Length * 7.5f + 38f, 90f, 180f);
            var tabRect = new GpuRect(tx, tabBarRect.Y + 4f, tabW, tabBarH - 4f);

            if (isActive)
            {
                targetIndX = tabRect.X;
                targetIndW = tabRect.Width;
            }

            GpuDraw.DrawText(gpu, cache, title,
                new GpuRect(tabRect.X + 10f, tabRect.Y + 6f, tabW - 30f, 20f),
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

        // '+' New tab button
        var newTabRect = new GpuRect(tx + 2f, tabBarRect.Y + 6f, 24f, 24f);
        GpuDraw.DrawText(gpu, cache, "+", newTabRect, theme.TextSecondary, 14f);
        _clickTargets.Add((newTabRect, () =>
        {
            workspace.SetActivePane(pane);
            Program.ViewModel.NewDocument("Untitled", targetPane: pane);
        }, null));

        // Split Right (|) and Split Down (—) buttons on the right
        var splitDownRect = new GpuRect(tabBarRect.X + tabBarRect.Width - 30f, tabBarRect.Y + 5f, 24f, 24f);
        var splitRightRect = new GpuRect(splitDownRect.X - 28f, tabBarRect.Y + 5f, 24f, 24f);
        icons.DrawIcon("ic_fluent_layout_column_two_16_regular.svg", splitRightRect.X + 4f, splitRightRect.Y + 4f, 15f, theme.TextSecondary);
        icons.DrawIcon("ic_fluent_layout_row_two_16_regular.svg", splitDownRect.X + 4f, splitDownRect.Y + 4f, 15f, theme.TextSecondary);
        _clickTargets.Add((splitRightRect, () => workspace.SplitPane(pane, SplitOrientation.Vertical), null));
        _clickTargets.Add((splitDownRect, () => workspace.SplitPane(pane, SplitOrientation.Horizontal), null));
        }
        finally
        {
            unsafe { gpu.Context->PopAxisAlignedClip(); }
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
        return ActiveSurface(workspace)?.OnPointerMove(x, y) ?? false;
    }

    public void OnPointerUp(EditorWorkspaceViewModel workspace)
    {
        _draggingSplit = null;
        ActiveSurface(workspace)?.OnPointerUp();
    }
}
