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
            var firstW = Math.Max(80f, (bounds.Width - splitterSize) * (float)split.Ratio);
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
            var firstH = Math.Max(80f, (bounds.Height - splitterSize) * (float)split.Ratio);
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
        foreach (var tab in pane.Tabs)
        {
            var isActive = ReferenceEquals(tab, pane.ActiveTab);
            var title = tab.HasUnsavedChanges ? $"{tab.Title} •" : tab.Title;
            var tabW = Math.Clamp(title.Length * 7.5f + 38f, 90f, 180f);
            var tabRect = new GpuRect(tx, tabBarRect.Y + 4f, tabW, tabBarH - 4f);

            if (isActive)
            {
                GpuDraw.FillNeumorphicRaised(gpu, tabRect, 6f, theme);
                var border = pane.IsFocused && workspace.Tree.PaneCount > 1 ? theme.Accent : theme.Border;
                GpuDraw.DrawRoundedRect(gpu, tabRect, 6f, border);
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
        surface.SetDocument(pane.ActiveTab?.Document);
        surface.Render(gpu, cache, icons, images, surfaceRect, theme);

        _clickTargets.Add((surfaceRect, () => workspace.SetActivePane(pane), surface));
    }

    public GpuEditorSurface? ActiveSurface(EditorWorkspaceViewModel workspace)
        => _surfaces.TryGetValue(workspace.ActivePane.Id, out var s) ? s : null;

    public bool OnPointerDown(EditorWorkspaceViewModel workspace, float x, float y)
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
