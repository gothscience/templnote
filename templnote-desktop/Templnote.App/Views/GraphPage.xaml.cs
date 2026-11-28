using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;
using Templnote.App.ViewModels;
using Templnote.Core;
using Templnote.Engine;
using Windows.UI;
using Microsoft.UI;

namespace Templnote.App.Views;

public sealed partial class GraphPage : Page
{
    private static LinkGraph? _sharedGraph;
    private LinkGraph? _graph;
    private readonly Dictionary<string, (double X, double Y)> _positions = new(StringComparer.OrdinalIgnoreCase);
    private readonly List<GraphNode> _nodes = new();
    private readonly List<GraphEdge> _edges = new();

    public MainViewModel ViewModel => App.ViewModel;

    public GraphPage()
    {
        InitializeComponent();
        Loaded += (_, _) => Reload();
    }

    private void Reload()
    {
        var root = AppPaths.DocumentsDirectory();
        if (_sharedGraph is null || !string.Equals(_sharedGraph.DocumentsRoot, root, StringComparison.OrdinalIgnoreCase))
            _sharedGraph = new LinkGraph(root);
        _graph = _sharedGraph;
        var result = _graph.Build();
        _nodes.Clear();
        _nodes.AddRange(result.Nodes);
        _edges.Clear();
        _edges.AddRange(result.Edges);
        NodeList.Items.Clear();
        foreach (var node in _nodes) NodeList.Items.Add(node.Title);
        EmptyState.Visibility = _nodes.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
        Layout();
    }

    private void Layout()
    {
        GraphCanvas.Children.Clear();
        _positions.Clear();
        var width = GraphCanvas.ActualWidth;
        var height = GraphCanvas.ActualHeight;
        if (width <= 0 || height <= 0 || _nodes.Count == 0) return;

        var radius = Math.Max(80, Math.Min(width, height) * 0.35);
        var centerX = width / 2;
        var centerY = height / 2;
        for (var i = 0; i < _nodes.Count; ++i)
        {
            var angle = 2 * Math.PI * i / _nodes.Count - Math.PI / 2;
            _positions[_nodes[i].Path] = (centerX + Math.Cos(angle) * radius, centerY + Math.Sin(angle) * radius);
        }

        foreach (var edge in _edges)
        {
            if (!_positions.TryGetValue(edge.Source, out var a) || !_positions.TryGetValue(edge.Target, out var b)) continue;
            var line = new Line
            {
                X1 = a.X, Y1 = a.Y, X2 = b.X, Y2 = b.Y,
                Stroke = new SolidColorBrush(Color.FromArgb(140, 122, 162, 247)),
                StrokeThickness = 1.5
            };
            GraphCanvas.Children.Add(line);
        }
        foreach (var node in _nodes)
        {
            if (!_positions.TryGetValue(node.Path, out var p)) continue;
            var circle = new Ellipse
            {
                Width = 84, Height = 84,
                Fill = (Brush)Application.Current.Resources["Templnote.Surface"],
                Stroke = (Brush)Application.Current.Resources["Templnote.AccentBrush"],
                StrokeThickness = 2
            };
            Canvas.SetLeft(circle, p.X - 42);
            Canvas.SetTop(circle, p.Y - 42);
            GraphCanvas.Children.Add(circle);
            var label = new TextBlock
            {
                Text = node.Title.Length > 12 ? node.Title[..11] + "…" : node.Title,
                Foreground = (Brush)Application.Current.Resources["Templnote.Text"],
                FontSize = 11,
                TextAlignment = TextAlignment.Center,
                Width = 80
            };
            Canvas.SetLeft(label, p.X - 40);
            Canvas.SetTop(label, p.Y - 8);
            GraphCanvas.Children.Add(label);
        }
    }

    private bool _layoutPending;

    private void OnCanvasSizeChanged(object sender, SizeChangedEventArgs e)
    {
        // Adding/removing Canvas children from inside SizeChanged reenters the
        // measure pass and can crash the native XAML layout engine.
        if (_layoutPending) return;
        _layoutPending = true;
        DispatcherQueue.TryEnqueue(() =>
        {
            _layoutPending = false;
            Layout();
        });
    }

    private void OnCanvasPressed(object sender, PointerRoutedEventArgs e)
    {
        var point = e.GetCurrentPoint(GraphCanvas).Position;
        foreach (var node in _nodes)
            if (_positions.TryGetValue(node.Path, out var p) &&
                (point.X - p.X) * (point.X - p.X) + (point.Y - p.Y) * (point.Y - p.Y) <= 42 * 42)
            {
                ShowBacklinks(node.Title);
                return;
            }
    }

    private void ShowBacklinks(string title)
    {
        BacklinkList.Items.Clear();
        foreach (var backlink in _graph!.BacklinksFor(title)) BacklinkList.Items.Add(backlink);
    }

    private void OnNodeSelected(object sender, SelectionChangedEventArgs e)
    {
        if (sender is ListView list && list.SelectedItem is string title) ShowBacklinks(title);
    }

    private void OnBacklinkSelected(object sender, SelectionChangedEventArgs e)
    {
        if (sender is ListView list && list.SelectedItem is Backlink backlink && File.Exists(backlink.Path))
        {
            ViewModel.LoadDocument(backlink.Path);
            MainWindow.NavigateFromPage(typeof(EditorPage));
        }
    }
}
