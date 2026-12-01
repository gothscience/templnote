using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Runtime.CompilerServices;

namespace Templnote.Core;

public enum SplitOrientation
{
    Vertical,   // Side-by-side (left | right)
    Horizontal  // Stacked (top / bottom)
}

public abstract class SplitTreeNode<TTab> : INotifyPropertyChanged where TTab : class
{
    public Guid Id { get; } = Guid.NewGuid();
    public SplitNode<TTab>? Parent { get; internal set; }

    public event PropertyChangedEventHandler? PropertyChanged;

    protected void OnPropertyChanged([CallerMemberName] string? name = null)
        => PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));
}

public sealed class PaneNode<TTab> : SplitTreeNode<TTab> where TTab : class
{
    private TTab? _activeTab;
    private bool _isFocused;

    public ObservableCollection<TTab> Tabs { get; } = new();

    public TTab? ActiveTab
    {
        get => _activeTab;
        set
        {
            if (ReferenceEquals(_activeTab, value)) return;
            _activeTab = value;
            OnPropertyChanged();
        }
    }

    public bool IsFocused
    {
        get => _isFocused;
        internal set
        {
            if (_isFocused == value) return;
            _isFocused = value;
            OnPropertyChanged();
        }
    }
}

public sealed class SplitNode<TTab> : SplitTreeNode<TTab> where TTab : class
{
    private SplitTreeNode<TTab> _first;
    private SplitTreeNode<TTab> _second;
    private double _ratio = 0.5;

    public SplitNode(SplitOrientation orientation, SplitTreeNode<TTab> first, SplitTreeNode<TTab> second, double ratio = 0.5)
    {
        Orientation = orientation;
        _first = first;
        _second = second;
        _first.Parent = this;
        _second.Parent = this;
        _ratio = Math.Clamp(ratio, 0.1, 0.9);
    }

    public SplitOrientation Orientation { get; }

    public SplitTreeNode<TTab> First
    {
        get => _first;
        internal set
        {
            if (ReferenceEquals(_first, value)) return;
            _first = value;
            _first.Parent = this;
            OnPropertyChanged();
        }
    }

    public SplitTreeNode<TTab> Second
    {
        get => _second;
        internal set
        {
            if (ReferenceEquals(_second, value)) return;
            _second = value;
            _second.Parent = this;
            OnPropertyChanged();
        }
    }

    public double Ratio
    {
        get => _ratio;
        set
        {
            var clamped = Math.Clamp(value, 0.1, 0.9);
            if (Math.Abs(_ratio - clamped) < 0.0001) return;
            _ratio = clamped;
            OnPropertyChanged();
        }
    }
}

/// <summary>
/// Manages an arbitrary nested binary tree of split editor panes, each with
/// its own tab collection and active tab, plus active-pane focus tracking.
/// </summary>
public sealed class EditorWorkspaceTree<TTab> where TTab : class
{
    private SplitTreeNode<TTab> _root;
    private PaneNode<TTab> _activePane;

    public EditorWorkspaceTree()
    {
        var initial = new PaneNode<TTab> { IsFocused = true };
        _root = initial;
        _activePane = initial;
    }

    public SplitTreeNode<TTab> Root => _root;
    public PaneNode<TTab> ActivePane => _activePane;

    public event Action? StructureChanged;
    public event Action<PaneNode<TTab>>? ActivePaneChanged;

    public IEnumerable<PaneNode<TTab>> AllPanes() => EnumeratePanes(_root);

    private static IEnumerable<PaneNode<TTab>> EnumeratePanes(SplitTreeNode<TTab> node)
    {
        if (node is PaneNode<TTab> pane)
        {
            yield return pane;
            yield break;
        }
        if (node is SplitNode<TTab> split)
        {
            foreach (var p in EnumeratePanes(split.First)) yield return p;
            foreach (var p in EnumeratePanes(split.Second)) yield return p;
        }
    }

    public int PaneCount => AllPanes().Count();

    public void SetActivePane(PaneNode<TTab> pane)
    {
        if (ReferenceEquals(_activePane, pane)) return;
        if (!ContainsNode(_root, pane)) return;
        _activePane.IsFocused = false;
        _activePane = pane;
        _activePane.IsFocused = true;
        ActivePaneChanged?.Invoke(pane);
    }

    private static bool ContainsNode(SplitTreeNode<TTab> root, PaneNode<TTab> target)
    {
        if (ReferenceEquals(root, target)) return true;
        if (root is SplitNode<TTab> split)
            return ContainsNode(split.First, target) || ContainsNode(split.Second, target);
        return false;
    }

    public void OpenTab(PaneNode<TTab> pane, TTab tab, bool activate = true)
    {
        if (!pane.Tabs.Contains(tab))
            pane.Tabs.Add(tab);
        if (activate)
        {
            pane.ActiveTab = tab;
            SetActivePane(pane);
        }
    }

    public PaneNode<TTab> SplitPane(PaneNode<TTab> target, SplitOrientation orientation, TTab? initialTab = null, bool activateNewPane = true)
    {
        var newPane = new PaneNode<TTab>();
        if (initialTab is not null)
        {
            newPane.Tabs.Add(initialTab);
            newPane.ActiveTab = initialTab;
        }

        var parent = target.Parent;
        var split = new SplitNode<TTab>(orientation, target, newPane);
        if (parent is null)
        {
            _root = split;
            split.Parent = null;
        }
        else if (ReferenceEquals(parent.First, target))
        {
            parent.First = split;
        }
        else
        {
            parent.Second = split;
        }

        if (activateNewPane)
            SetActivePane(newPane);

        StructureChanged?.Invoke();
        return newPane;
    }

    /// <summary>
    /// Closes a tab in the given pane. If the pane becomes empty and is not
    /// the sole root pane, collapses it and promotes its sibling.
    /// </summary>
    public bool CloseTab(PaneNode<TTab> pane, TTab tab)
    {
        var index = pane.Tabs.IndexOf(tab);
        if (index < 0) return false;

        var wasActive = ReferenceEquals(pane.ActiveTab, tab);
        pane.Tabs.RemoveAt(index);

        if (pane.Tabs.Count == 0)
        {
            if (pane.Parent is null)
            {
                pane.ActiveTab = null;
                return true;
            }
            CollapsePane(pane);
            return true;
        }

        if (wasActive)
        {
            var nextIndex = Math.Min(index, pane.Tabs.Count - 1);
            pane.ActiveTab = pane.Tabs[nextIndex];
        }
        return true;
    }

    /// <summary>
    /// Moves a tab within the same pane or across panes, collapsing the source
    /// pane if it becomes empty.
    /// </summary>
    public bool MoveTab(PaneNode<TTab> source, TTab tab, PaneNode<TTab> target, int insertIndex = -1)
    {
        var oldIndex = source.Tabs.IndexOf(tab);
        if (oldIndex < 0) return false;

        if (ReferenceEquals(source, target))
        {
            var targetIndex = insertIndex < 0 ? source.Tabs.Count - 1 : Math.Clamp(insertIndex, 0, source.Tabs.Count - 1);
            if (oldIndex != targetIndex)
                source.Tabs.Move(oldIndex, targetIndex);
            source.ActiveTab = tab;
            SetActivePane(source);
            return true;
        }

        var wasSourceActive = ReferenceEquals(source.ActiveTab, tab);
        source.Tabs.RemoveAt(oldIndex);

        var destIndex = insertIndex < 0 ? target.Tabs.Count : Math.Clamp(insertIndex, 0, target.Tabs.Count);
        target.Tabs.Insert(destIndex, tab);
        target.ActiveTab = tab;

        if (source.Tabs.Count == 0 && source.Parent is not null)
        {
            CollapsePane(source, focusFallback: target);
        }
        else if (wasSourceActive)
        {
            source.ActiveTab = source.Tabs.Count > 0 ? source.Tabs[Math.Min(oldIndex, source.Tabs.Count - 1)] : null;
        }

        SetActivePane(target);
        return true;
    }

    private void CollapsePane(PaneNode<TTab> pane, PaneNode<TTab>? focusFallback = null)
    {
        var parent = pane.Parent;
        if (parent is null) return;

        var sibling = ReferenceEquals(parent.First, pane) ? parent.Second : parent.First;
        var grandParent = parent.Parent;
        if (grandParent is null)
        {
            _root = sibling;
            sibling.Parent = null;
        }
        else if (ReferenceEquals(grandParent.First, parent))
        {
            grandParent.First = sibling;
        }
        else
        {
            grandParent.Second = sibling;
        }

        if (ReferenceEquals(_activePane, pane))
        {
            var nextFocus = focusFallback ?? EnumeratePanes(sibling).First();
            SetActivePane(nextFocus);
        }

        StructureChanged?.Invoke();
    }
}
