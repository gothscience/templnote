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
    private readonly Dictionary<Guid, GpuRect> _surfaceBounds = new();
    private readonly HashSet<Guid> _renderedPanes = new();
    private readonly HashSet<int> _seenSplits = new();
    private readonly HashSet<int> _renderedSplits = new();
    private readonly Dictionary<Guid, EditorTabItem?> _lastActiveTabs = new();
    private readonly List<(GpuRect Rect, Action OnClick, GpuEditorSurface? Surface)> _clickTargets = new();
    private readonly List<(GpuRect Rect, SplitNode<EditorTabItem> Split, GpuRect Container)> _splitterTargets = new();
    private SplitNode<EditorTabItem>? _draggingSplit;
    private GpuRect _draggingContainer;
    private float _hoverX;
    private float _hoverY;
    public EditorTabItem? RenamingTab { get; private set; }
    public string RenameText { get; private set; } = string.Empty;
    public int RenameCaret { get; private set; }
    public bool RenameSelectAll { get; private set; }
    private GpuRect _renamingTabRect;
    public bool IsRenamingTab => RenamingTab is not null;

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
        _surfaceBounds.Clear();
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

        // AI Sparkle, Search, Split Right (|) and Split Down (—) buttons on the right (registered before tabs so they always win)
        var splitDownRect = new GpuRect(tabBarRect.X + tabBarRect.Width - 30f, tabBarRect.Y + 5f, 24f, 24f);
        var splitRightRect = new GpuRect(splitDownRect.X - 28f, tabBarRect.Y + 5f, 24f, 24f);
        var searchRect = new GpuRect(splitRightRect.X - 28f, tabBarRect.Y + 5f, 24f, 24f);
        var aiRect = new GpuRect(searchRect.X - 28f, tabBarRect.Y + 5f, 24f, 24f);
        var runningTasks = Program.ViewModel.Harness.ActiveTasks;
        float actionsLeft = aiRect.X - 6f;
        GpuDraw.PushClip(gpu, tabBarRect);
        try
        {
            if (Program.ViewModel.Harness.IsPanelOpen)
                GpuDraw.FillInteractiveSurface(gpu, aiRect, 5f, theme, true);
            icons.DrawIcon("ic_fluent_sparkle_16_regular.svg", aiRect.X + 4f, aiRect.Y + 4f, 15f,
                Program.ViewModel.Harness.IsPanelOpen ? theme.Accent : theme.TextSecondary);
            icons.DrawIcon("ic_fluent_search_16_regular.svg", searchRect.X + 4f, searchRect.Y + 4f, 15f, theme.TextSecondary);
            icons.DrawIcon("ic_fluent_layout_column_two_16_regular.svg", splitRightRect.X + 4f, splitRightRect.Y + 4f, 15f, theme.TextSecondary);
            icons.DrawIcon("ic_fluent_layout_row_two_16_regular.svg", splitDownRect.X + 4f, splitDownRect.Y + 4f, 15f, theme.TextSecondary);
            _clickTargets.Add((aiRect, () => Program.ViewModel.Harness.ToggleSidePanel(), null));
            _clickTargets.Add((searchRect, () => SearchRequested?.Invoke(), null));
            _clickTargets.Add((splitRightRect, () => workspace.SplitPane(pane, SplitOrientation.Vertical), null));
            _clickTargets.Add((splitDownRect, () => workspace.SplitPane(pane, SplitOrientation.Horizontal), null));

            if (runningTasks.Count > 0)
            {
                var badgeText = runningTasks.Count == 1 ? $"✦ {runningTasks.First().Title}" : $"✦ {runningTasks.Count} tasks";
                var badgeW = Math.Clamp(badgeText.Length * 6.5f + 16f, 70f, 170f);
                var badgeRect = new GpuRect(aiRect.X - badgeW - 6f, tabBarRect.Y + 6f, badgeW, 22f);
                GpuDraw.FillRoundedRect(gpu, badgeRect, 11f, theme.GetGradientTint(theme.HoverBackground, 0.9f));
                GpuDraw.FillMeshOverlay(gpu, badgeRect, theme, 0.35f, 11f);
                GpuDraw.DrawRoundedRect(gpu, badgeRect, 11f, theme.Accent, 1f);
                GpuDraw.DrawText(gpu, cache, badgeText, new GpuRect(badgeRect.X + 8f, badgeRect.Y + 3f, badgeW - 14f, 16f), theme.Accent, 10.5f, bold: true);
                _clickTargets.Add((badgeRect, () => Program.ViewModel.Harness.OpenSidePanel(), null));
                actionsLeft = badgeRect.X - 6f;
            }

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

                    var capturedTab = tab;
                    if (ReferenceEquals(tab, RenamingTab))
                    {
                        _renamingTabRect = tabRect;
                        var inputRect = new GpuRect(tabRect.X + 4f, tabRect.Y + 4f, Math.Max(20f, tabW - 8f), 20f);
                        GpuDraw.FillInteractiveSurface(gpu, inputRect, 5f, theme, true);
                        GpuDraw.DrawRoundedRect(gpu, inputRect, 5f, theme.Accent, 1f);
                        var innerRect = new GpuRect(inputRect.X + 5f, inputRect.Y + 2f, Math.Max(10f, inputRect.Width - 10f), 16f);
                        GpuDraw.PushClip(gpu, innerRect);
                        try
                        {
                            var layout = cache.GetOrCreateLayout(RenameText, Templnote.Core.Preferences.Instance.SansFont, 12f, 2000f, noWrap: true);
                            if (RenameSelectAll && !string.IsNullOrEmpty(RenameText) &&
                                DWriteCom.HitTestTextPosition(layout, (uint)RenameText.Length, false, out var selW, out _, out _) >= 0)
                            {
                                var selRect = new GpuRect(innerRect.X, innerRect.Y, Math.Min(selW, innerRect.Width), 16f);
                                GpuDraw.FillRoundedRect(gpu, selRect, 3f, new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, 0.28f));
                            }
                            GpuDraw.DrawText(gpu, cache, RenameText, innerRect, theme.TextPrimary, 12f, ellipsis: false);
                            if ((Environment.TickCount64 / 500) % 2 == 0)
                            {
                                var pos = (uint)Math.Clamp(RenameCaret, 0, RenameText.Length);
                                float cx = innerRect.X;
                                if (!string.IsNullOrEmpty(RenameText) && DWriteCom.HitTestTextPosition(layout, pos, false, out var hx, out _, out _) >= 0)
                                    cx = innerRect.X + hx;
                                cx = Math.Min(cx, innerRect.X + innerRect.Width - 2f);
                                GpuDraw.FillRect(gpu, new GpuRect(cx, innerRect.Y + 1f, 1.5f, 14f), theme.Accent);
                            }
                        }
                        finally { GpuDraw.PopClip(gpu); }
                        _clickTargets.Add((tabRect, () => { }, null));
                    }
                    else
                    {
                        bool isTabHovered = tabRect.Contains(_hoverX, _hoverY);
                        float textW = isTabHovered ? tabW - 50f : tabW - 16f;
                        GpuDraw.DrawTextFadeRight(gpu, cache, title,
                            new GpuRect(tabRect.X + 8f, tabRect.Y + 6f, Math.Max(12f, textW), 20f),
                            isActive ? theme.TextPrimary : theme.TextSecondary, 12f);

                        if (isTabHovered)
                        {
                            var penRect = new GpuRect(tabRect.X + tabW - 42f, tabRect.Y + 5f, 18f, 18f);
                            var closeRect = new GpuRect(tabRect.X + tabW - 22f, tabRect.Y + 5f, 18f, 18f);
                            icons.DrawIcon("ic_fluent_pen_16_regular.svg", penRect.X + 2f, penRect.Y + 2f, 14f, theme.TextSecondary);
                            icons.DrawIcon("ic_fluent_dismiss_16_regular.svg", closeRect.X + 2f, closeRect.Y + 2f, 14f, theme.TextSecondary);
                            _clickTargets.Add((penRect, () => BeginRenameTab(workspace, capturedTab), null));
                            _clickTargets.Add((closeRect, () => workspace.CloseTab(pane, capturedTab), null));
                        }
                        _clickTargets.Add((tabRect, () => workspace.SelectTab(pane, capturedTab), null));
                    }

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
        _surfaceBounds[pane.Id] = surfaceRect;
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

    public void StartTypewriterForDocument(DocumentSessionViewModel doc, IReadOnlyList<(string Id, string Text)> beforeBlocks)
    {
        foreach (var surface in _surfaces.Values)
        {
            if (ReferenceEquals(surface.Document, doc))
                surface.StartTypewriterReveal(beforeBlocks);
        }
    }

    public bool OnPointerDown(float x, float y)
    {
        if (RenamingTab is not null && !_renamingTabRect.Contains(x, y))
            CommitRename(Program.ViewModel);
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
        _hoverX = x;
        _hoverY = y;
        if (_draggingSplit is not null)
        {
            if (_draggingSplit.Orientation == SplitOrientation.Vertical && _draggingContainer.Width > 20f)
                _draggingSplit.Ratio = (x - _draggingContainer.X) / _draggingContainer.Width;
            else if (_draggingSplit.Orientation == SplitOrientation.Horizontal && _draggingContainer.Height > 20f)
                _draggingSplit.Ratio = (y - _draggingContainer.Y) / _draggingContainer.Height;
            return true;
        }
        foreach (var (id, bounds) in _surfaceBounds)
            if (bounds.Contains(x, y) && _surfaces.TryGetValue(id, out var surface))
                return surface.OnPointerMove(x, y);
        return false;
    }

    public bool OnWheel(EditorWorkspaceViewModel workspace, float x, float y, int delta)
    {
        foreach (var (id, bounds) in _surfaceBounds)
            if (bounds.Contains(x, y) && _surfaces.TryGetValue(id, out var surface))
            {
                surface.OnWheel(delta);
                return true;
            }
        var active = ActiveSurface(workspace);
        if (active is null) return false;
        active.OnWheel(delta);
        return true;
    }

    public void OnPointerLeave()
    {
        foreach (var surface in _surfaces.Values)
            surface.ClearPointerHover();
    }

    public void OnPointerUp(EditorWorkspaceViewModel workspace)
    {
        _draggingSplit = null;
        ActiveSurface(workspace)?.OnPointerUp();
    }

    public void BeginRenameTab(EditorWorkspaceViewModel workspace, EditorTabItem tab)
    {
        ActiveSurface(workspace)?.ClearFocus();
        RenamingTab = tab;
        RenameText = tab.Title;
        RenameCaret = RenameText.Length;
        RenameSelectAll = true;
    }

    public void CancelRename()
    {
        RenamingTab = null;
        RenameText = string.Empty;
        RenameCaret = 0;
        RenameSelectAll = false;
    }

    public void CommitRename(MainViewModel vm)
    {
        var tab = RenamingTab;
        var next = RenameText.Trim();
        CancelRename();
        if (tab is not null && !string.IsNullOrEmpty(next))
            vm.RenameDocument(tab.Document, next);
    }

    public bool OnRenameChar(char ch)
    {
        if (RenamingTab is null || char.IsControl(ch)) return false;
        var cur = RenameSelectAll ? string.Empty : RenameText;
        var pos = RenameSelectAll ? 0 : Math.Clamp(RenameCaret, 0, cur.Length);
        RenameSelectAll = false;
        RenameText = cur[..pos] + ch + cur[pos..];
        RenameCaret = pos + 1;
        return true;
    }

    public bool OnRenameKeyDown(MainViewModel vm, int vk, bool ctrl)
    {
        if (RenamingTab is null) return false;
        if (vk == Gpu.Win32.VK_ESCAPE) { CancelRename(); return true; }
        if (vk == Gpu.Win32.VK_RETURN) { CommitRename(vm); return true; }
        if (ctrl && vk == 'A') { RenameSelectAll = true; RenameCaret = RenameText.Length; return true; }
        if (ctrl && vk == 'C')
        {
            if (!string.IsNullOrEmpty(RenameText)) Gpu.Win32.SetClipboardText(Program.WindowHandle, RenameText);
            return true;
        }
        if (ctrl && vk == 'X')
        {
            if (!string.IsNullOrEmpty(RenameText))
            {
                Gpu.Win32.SetClipboardText(Program.WindowHandle, RenameText);
                RenameText = string.Empty;
                RenameCaret = 0;
                RenameSelectAll = false;
            }
            return true;
        }
        if (ctrl && vk == 'V')
        {
            var clip = Gpu.Win32.GetClipboardText(Program.WindowHandle);
            if (!string.IsNullOrEmpty(clip))
            {
                var clean = clip.Replace("\r\n", " ").Replace("\n", " ").Replace("\r", " ");
                var cur = RenameSelectAll ? string.Empty : RenameText;
                var pos = RenameSelectAll ? 0 : Math.Clamp(RenameCaret, 0, cur.Length);
                RenameSelectAll = false;
                RenameText = cur[..pos] + clean + cur[pos..];
                RenameCaret = pos + clean.Length;
            }
            return true;
        }
        if (vk == Gpu.Win32.VK_LEFT) { RenameSelectAll = false; RenameCaret = Math.Max(0, RenameCaret - 1); return true; }
        if (vk == Gpu.Win32.VK_RIGHT) { RenameSelectAll = false; RenameCaret = Math.Min(RenameText.Length, RenameCaret + 1); return true; }
        if (vk == Gpu.Win32.VK_HOME) { RenameSelectAll = false; RenameCaret = 0; return true; }
        if (vk == Gpu.Win32.VK_END) { RenameSelectAll = false; RenameCaret = RenameText.Length; return true; }
        if (vk == Gpu.Win32.VK_BACK)
        {
            if (RenameSelectAll) { RenameText = string.Empty; RenameCaret = 0; RenameSelectAll = false; return true; }
            var pos = Math.Clamp(RenameCaret, 0, RenameText.Length);
            if (pos > 0) { RenameText = RenameText[..(pos - 1)] + RenameText[pos..]; RenameCaret = pos - 1; }
            return true;
        }
        if (vk == Gpu.Win32.VK_DELETE)
        {
            if (RenameSelectAll) { RenameText = string.Empty; RenameCaret = 0; RenameSelectAll = false; return true; }
            var pos = Math.Clamp(RenameCaret, 0, RenameText.Length);
            if (pos < RenameText.Length) RenameText = RenameText[..pos] + RenameText[(pos + 1)..];
            return true;
        }
        return true;
    }
}
