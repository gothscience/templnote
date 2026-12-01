using Templnote.Core;
using Xunit;

namespace Templnote.Core.Tests;

public sealed class EditorSplitTreeTests
{
    private sealed class FakeTab
    {
        public FakeTab(string name) => Name = name;
        public string Name { get; }
    }

    [Fact]
    public void SplitPane_VerticalAndHorizontal_CreatesNestedTree()
    {
        var tree = new EditorWorkspaceTree<FakeTab>();
        var rootPane = tree.ActivePane;
        var tabA = new FakeTab("A");
        tree.OpenTab(rootPane, tabA);

        var rightPane = tree.SplitPane(rootPane, SplitOrientation.Vertical, new FakeTab("B"));
        Assert.Equal(2, tree.PaneCount);
        Assert.Same(rightPane, tree.ActivePane);

        var bottomRightPane = tree.SplitPane(rightPane, SplitOrientation.Horizontal, new FakeTab("C"));
        Assert.Equal(3, tree.PaneCount);
        Assert.Same(bottomRightPane, tree.ActivePane);

        var rootSplit = Assert.IsType<SplitNode<FakeTab>>(tree.Root);
        Assert.Equal(SplitOrientation.Vertical, rootSplit.Orientation);
        Assert.Same(rootPane, rootSplit.First);

        var nestedSplit = Assert.IsType<SplitNode<FakeTab>>(rootSplit.Second);
        Assert.Equal(SplitOrientation.Horizontal, nestedSplit.Orientation);
        Assert.Same(rightPane, nestedSplit.First);
        Assert.Same(bottomRightPane, nestedSplit.Second);
    }

    [Fact]
    public void CloseTab_CollapsesPaneWhenLastTabCloses_UnlessRoot()
    {
        var tree = new EditorWorkspaceTree<FakeTab>();
        var left = tree.ActivePane;
        var t1 = new FakeTab("One");
        tree.OpenTab(left, t1);

        var t2 = new FakeTab("Two");
        var right = tree.SplitPane(left, SplitOrientation.Vertical, t2);
        Assert.Equal(2, tree.PaneCount);

        Assert.True(tree.CloseTab(right, t2));
        Assert.Equal(1, tree.PaneCount);
        Assert.Same(left, tree.Root);
        Assert.Same(left, tree.ActivePane);

        // Closing the sole tab on the root pane leaves the root pane open and empty.
        Assert.True(tree.CloseTab(left, t1));
        Assert.Equal(1, tree.PaneCount);
        Assert.Empty(left.Tabs);
        Assert.Null(left.ActiveTab);
    }

    [Fact]
    public void MoveTab_AcrossPanes_MovesAndCollapsesEmptySource()
    {
        var tree = new EditorWorkspaceTree<FakeTab>();
        var left = tree.ActivePane;
        var t1 = new FakeTab("One");
        tree.OpenTab(left, t1);

        var t2 = new FakeTab("Two");
        var right = tree.SplitPane(left, SplitOrientation.Vertical, t2);

        Assert.True(tree.MoveTab(right, t2, left, insertIndex: 0));
        Assert.Equal(1, tree.PaneCount);
        Assert.Equal(new[] { t2, t1 }, left.Tabs);
        Assert.Same(t2, left.ActiveTab);
        Assert.Same(left, tree.ActivePane);
    }

    [Fact]
    public void SplitRatio_ClampsToBounds()
    {
        var tree = new EditorWorkspaceTree<FakeTab>();
        var left = tree.ActivePane;
        tree.SplitPane(left, SplitOrientation.Vertical, new FakeTab("B"));
        var split = Assert.IsType<SplitNode<FakeTab>>(tree.Root);

        split.Ratio = 0.01;
        Assert.Equal(0.1, split.Ratio, 3);

        split.Ratio = 0.99;
        Assert.Equal(0.9, split.Ratio, 3);
    }

    [Fact]
    public void OpenTab_BackgroundDoesNotStealActivePane()
    {
        var tree = new EditorWorkspaceTree<FakeTab>();
        var left = tree.ActivePane;
        var right = tree.SplitPane(left, SplitOrientation.Vertical, new FakeTab("R1"));
        Assert.Same(right, tree.ActivePane);

        var bgTab = new FakeTab("L2");
        tree.OpenTab(left, bgTab, activate: false);
        Assert.Same(right, tree.ActivePane);
        Assert.Contains(bgTab, left.Tabs);
    }
}
