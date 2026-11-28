using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Templnote.App.ViewModels;
using Templnote.Core;

namespace Templnote.App.Views;

/// <summary>
/// Recursively renders an EditorWorkspaceTree into nested Grids with draggable
/// PaneSplitters and EditorPaneControl leaves, reusing EditorPaneControl
/// instances by PaneNode.Id across layout rebuilds.
/// </summary>
public sealed class SplitTreeView : UserControl
{
    private readonly List<EditorPaneControl> _activePanes = new();
    private EditorWorkspaceViewModel? _workspace;

    public SplitTreeView()
    {
        Loaded += (_, _) => Rebuild();
    }

    public void Bind(EditorWorkspaceViewModel workspace)
    {
        if (ReferenceEquals(_workspace, workspace)) return;
        if (_workspace is not null)
            _workspace.Tree.StructureChanged -= OnStructureChanged;

        _workspace = workspace;
        _workspace.Tree.StructureChanged += OnStructureChanged;
        Rebuild();
    }

    private void OnStructureChanged() => Rebuild();

    private void Rebuild()
    {
        if (_workspace is null)
        {
            Content = null;
            return;
        }

        _activePanes.Clear();
        Content = BuildNode(_workspace.Tree.Root);
    }

    private UIElement BuildNode(SplitTreeNode<EditorTabItem> node)
    {
        if (node is PaneNode<EditorTabItem> pane)
        {
            var control = new EditorPaneControl();
            control.Bind(pane);
            _activePanes.Add(control);
            return control;
        }

        var split = (SplitNode<EditorTabItem>)node;
        var grid = new Grid { Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent) };

        if (split.Orientation == SplitOrientation.Vertical)
        {
            var col0 = new ColumnDefinition { Width = new GridLength(split.Ratio, GridUnitType.Star) };
            var colSplit = new ColumnDefinition { Width = new GridLength(5, GridUnitType.Pixel) };
            var col1 = new ColumnDefinition { Width = new GridLength(1.0 - split.Ratio, GridUnitType.Star) };
            grid.ColumnDefinitions.Add(col0);
            grid.ColumnDefinitions.Add(colSplit);
            grid.ColumnDefinitions.Add(col1);

            var first = BuildNode(split.First);
            var second = BuildNode(split.Second);
            var splitter = CreateSplitter(split, grid, col0, col1, null, null);

            Grid.SetColumn((FrameworkElement)first, 0);
            Grid.SetColumn(splitter, 1);
            Grid.SetColumn((FrameworkElement)second, 2);

            grid.Children.Add(first);
            grid.Children.Add(splitter);
            grid.Children.Add(second);
        }
        else
        {
            var row0 = new RowDefinition { Height = new GridLength(split.Ratio, GridUnitType.Star) };
            var rowSplit = new RowDefinition { Height = new GridLength(5, GridUnitType.Pixel) };
            var row1 = new RowDefinition { Height = new GridLength(1.0 - split.Ratio, GridUnitType.Star) };
            grid.RowDefinitions.Add(row0);
            grid.RowDefinitions.Add(rowSplit);
            grid.RowDefinitions.Add(row1);

            var first = BuildNode(split.First);
            var second = BuildNode(split.Second);
            var splitter = CreateSplitter(split, grid, null, null, row0, row1);

            Grid.SetRow((FrameworkElement)first, 0);
            Grid.SetRow(splitter, 1);
            Grid.SetRow((FrameworkElement)second, 2);

            grid.Children.Add(first);
            grid.Children.Add(splitter);
            grid.Children.Add(second);
        }

        return grid;
    }

    private static FrameworkElement CreateSplitter(
        SplitNode<EditorTabItem> split,
        Grid container,
        ColumnDefinition? col0,
        ColumnDefinition? col1,
        RowDefinition? row0,
        RowDefinition? row1)
    {
        var isVertical = split.Orientation == SplitOrientation.Vertical;
        var hairline = new Border
        {
            Width = isVertical ? 1 : double.NaN,
            Height = isVertical ? double.NaN : 1,
            HorizontalAlignment = isVertical ? HorizontalAlignment.Center : HorizontalAlignment.Stretch,
            VerticalAlignment = isVertical ? VerticalAlignment.Stretch : VerticalAlignment.Center,
            Background = (Brush)Application.Current.Resources["CardStrokeColorDefaultBrush"]
        };

        var handle = new Border
        {
            Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent),
            Child = hairline
        };

        bool dragging = false;

        handle.PointerEntered += (_, _) =>
        {
            hairline.Background = (Brush)Application.Current.Resources["Templnote.Accent"];
        };
        handle.PointerExited += (_, _) =>
        {
            if (!dragging)
                hairline.Background = (Brush)Application.Current.Resources["CardStrokeColorDefaultBrush"];
        };
        handle.PointerPressed += (_, e) =>
        {
            dragging = true;
            handle.CapturePointer(e.Pointer);
            e.Handled = true;
        };
        handle.PointerMoved += (_, e) =>
        {
            if (!dragging) return;
            var pos = e.GetCurrentPoint(container).Position;
            var total = isVertical ? container.ActualWidth : container.ActualHeight;
            if (total <= 20) return;

            var ratio = Math.Clamp((isVertical ? pos.X : pos.Y) / total, 0.1, 0.9);
            split.Ratio = ratio;
            if (col0 is not null && col1 is not null)
            {
                col0.Width = new GridLength(ratio, GridUnitType.Star);
                col1.Width = new GridLength(1.0 - ratio, GridUnitType.Star);
            }
            if (row0 is not null && row1 is not null)
            {
                row0.Height = new GridLength(ratio, GridUnitType.Star);
                row1.Height = new GridLength(1.0 - ratio, GridUnitType.Star);
            }
            e.Handled = true;
        };
        handle.PointerReleased += (_, e) =>
        {
            if (!dragging) return;
            dragging = false;
            handle.ReleasePointerCapture(e.Pointer);
            hairline.Background = (Brush)Application.Current.Resources["CardStrokeColorDefaultBrush"];
            e.Handled = true;
        };
        handle.PointerCanceled += (_, _) =>
        {
            dragging = false;
            hairline.Background = (Brush)Application.Current.Resources["CardStrokeColorDefaultBrush"];
        };

        return handle;
    }
}
