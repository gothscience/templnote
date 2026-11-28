using System.Collections.Specialized;
using System.ComponentModel;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Templnote.App.ViewModels;
using Templnote.Core;
using Windows.ApplicationModel.DataTransfer;

namespace Templnote.App.Views;

public sealed partial class EditorPaneControl : UserControl
{
    private const string DragTabDataKey = "TemplnoteTabDrag";
    private PaneNode<EditorTabItem>? _pane;

    public EditorPaneControl()
    {
        InitializeComponent();
        Surface.SurfaceActivated += OnSurfaceActivated;
        PointerPressed += (_, _) => ActivatePane();
    }

    public PaneNode<EditorTabItem>? Pane => _pane;

    public void Bind(PaneNode<EditorTabItem> pane)
    {
        if (ReferenceEquals(_pane, pane)) return;
        if (_pane is not null)
        {
            _pane.Tabs.CollectionChanged -= OnTabsCollectionChanged;
            _pane.PropertyChanged -= OnPanePropertyChanged;
            foreach (var t in _pane.Tabs) t.PropertyChanged -= OnTabPropertyChanged;
        }

        _pane = pane;
        _pane.Tabs.CollectionChanged += OnTabsCollectionChanged;
        _pane.PropertyChanged += OnPanePropertyChanged;
        foreach (var t in _pane.Tabs) t.PropertyChanged += OnTabPropertyChanged;

        RebuildTabs();
        SyncActiveSurface();
    }

    private void OnSurfaceActivated() => ActivatePane();

    private void ActivatePane()
    {
        if (_pane is not null)
            App.ViewModel.Workspace.SetActivePane(_pane);
    }

    private void OnTabsCollectionChanged(object? sender, NotifyCollectionChangedEventArgs e)
    {
        if (e.OldItems is not null)
            foreach (EditorTabItem oldTab in e.OldItems)
                oldTab.PropertyChanged -= OnTabPropertyChanged;
        if (e.NewItems is not null)
            foreach (EditorTabItem newTab in e.NewItems)
                newTab.PropertyChanged += OnTabPropertyChanged;

        RebuildTabs();
        SyncActiveSurface();
    }

    private void OnPanePropertyChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(PaneNode<EditorTabItem>.ActiveTab))
        {
            RebuildTabs();
            SyncActiveSurface();
        }
        else if (e.PropertyName == nameof(PaneNode<EditorTabItem>.IsFocused))
        {
            RebuildTabs();
        }
    }

    private void OnTabPropertyChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(EditorTabItem.Title) or nameof(EditorTabItem.HasUnsavedChanges))
            RebuildTabs();
    }

    private void SyncActiveSurface()
    {
        var active = _pane?.ActiveTab;
        if (active is null)
        {
            Surface.SetDocument(null);
            Surface.Visibility = Visibility.Collapsed;
            EmptyPaneOverlay.Visibility = Visibility.Visible;
        }
        else
        {
            EmptyPaneOverlay.Visibility = Visibility.Collapsed;
            Surface.Visibility = Visibility.Visible;
            Surface.SetDocument(active.Document);
        }
    }

    private void RebuildTabs()
    {
        TabsPanel.Children.Clear();
        if (_pane is null) return;

        foreach (var tab in _pane.Tabs)
        {
            var isActive = ReferenceEquals(tab, _pane.ActiveTab);
            TabsPanel.Children.Add(CreateTabElement(tab, isActive));
        }
    }

    private UIElement CreateTabElement(EditorTabItem tab, bool isActive)
    {
        var label = new TextBlock
        {
            Text = tab.HasUnsavedChanges ? $"{tab.Title} •" : tab.Title,
            FontSize = 12,
            MaxWidth = 170,
            TextTrimming = TextTrimming.CharacterEllipsis,
            VerticalAlignment = VerticalAlignment.Center,
            Foreground = (Brush)Application.Current.Resources[isActive
                ? "TextFillColorPrimaryBrush"
                : "TextFillColorSecondaryBrush"]
        };

        var closeBtn = new Button
        {
            Width = 20,
            Height = 20,
            Padding = new Thickness(0),
            Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent),
            BorderThickness = new Thickness(0),
            CornerRadius = new CornerRadius(4),
            VerticalAlignment = VerticalAlignment.Center,
            Content = new FontIcon
            {
                Glyph = "\uE711",
                FontSize = 9,
                Foreground = (Brush)Application.Current.Resources["TextFillColorSecondaryBrush"]
            }
        };
        ToolTipService.SetToolTip(closeBtn, "Close tab (Ctrl+W)");
        closeBtn.Click += (_, e) =>
        {
            if (_pane is not null)
                App.ViewModel.Workspace.CloseTab(_pane, tab);
        };

        var row = new StackPanel
        {
            Orientation = Orientation.Horizontal,
            Spacing = 6,
            VerticalAlignment = VerticalAlignment.Center
        };
        row.Children.Add(label);
        row.Children.Add(closeBtn);

        var pill = new Border
        {
            Height = 30,
            Padding = new Thickness(10, 0, 6, 0),
            CornerRadius = isActive ? new CornerRadius(6, 6, 0, 0) : new CornerRadius(6),
            BorderThickness = isActive ? new Thickness(1, 1, 1, 0) : new Thickness(0),
            BorderBrush = isActive
                ? (Brush)Application.Current.Resources["CardStrokeColorDefaultBrush"]
                : new SolidColorBrush(Microsoft.UI.Colors.Transparent),
            Background = isActive
                ? (Brush)Application.Current.Resources["LayerFillColorDefaultBrush"]
                : new SolidColorBrush(Microsoft.UI.Colors.Transparent),
            Child = row,
            CanDrag = true,
            AllowDrop = true,
            Tag = tab
        };

        if (isActive && _pane is not null && _pane.IsFocused && App.ViewModel.Workspace.Tree.PaneCount > 1)
        {
            pill.BorderBrush = (Brush)Application.Current.Resources["Templnote.Accent"];
        }

        pill.PointerPressed += (_, e) =>
        {
            if (_pane is null) return;
            var point = e.GetCurrentPoint(pill);
            if (point.Properties.IsMiddleButtonPressed)
            {
                App.ViewModel.Workspace.CloseTab(_pane, tab);
                e.Handled = true;
                return;
            }
            App.ViewModel.Workspace.SelectTab(_pane, tab);
        };

        pill.ContextFlyout = BuildTabContextMenu(tab);

        pill.DragStarting += (_, args) =>
        {
            if (_pane is null) return;
            args.Data.RequestedOperation = DataPackageOperation.Move;
            args.Data.Properties[DragTabDataKey] = (_pane, tab);
        };
        pill.DragOver += (_, args) =>
        {
            if (args.DataView.Properties.ContainsKey(DragTabDataKey))
            {
                args.AcceptedOperation = DataPackageOperation.Move;
                args.Handled = true;
            }
        };
        pill.Drop += (_, args) =>
        {
            if (_pane is null) return;
            if (args.DataView.Properties.TryGetValue(DragTabDataKey, out var payload)
                && payload is ValueTuple<PaneNode<EditorTabItem>, EditorTabItem> info)
            {
                var insertIndex = _pane.Tabs.IndexOf(tab);
                App.ViewModel.Workspace.MoveTab(info.Item1, info.Item2, _pane, insertIndex);
                args.Handled = true;
            }
        };

        return pill;
    }

    private MenuFlyout BuildTabContextMenu(EditorTabItem tab)
    {
        var flyout = new MenuFlyout();

        var splitRight = new MenuFlyoutItem { Text = "Split right" };
        splitRight.Click += (_, _) =>
        {
            if (_pane is not null)
                App.ViewModel.Workspace.SplitPane(_pane, SplitOrientation.Vertical, tab.Document);
        };

        var splitDown = new MenuFlyoutItem { Text = "Split down" };
        splitDown.Click += (_, _) =>
        {
            if (_pane is not null)
                App.ViewModel.Workspace.SplitPane(_pane, SplitOrientation.Horizontal, tab.Document);
        };

        var close = new MenuFlyoutItem { Text = "Close" };
        close.Click += (_, _) =>
        {
            if (_pane is not null)
                App.ViewModel.Workspace.CloseTab(_pane, tab);
        };

        var closeOthers = new MenuFlyoutItem { Text = "Close others" };
        closeOthers.Click += (_, _) =>
        {
            if (_pane is not null)
                App.ViewModel.Workspace.CloseOtherTabs(_pane, tab);
        };

        flyout.Items.Add(splitRight);
        flyout.Items.Add(splitDown);
        flyout.Items.Add(new MenuFlyoutSeparator());
        flyout.Items.Add(close);
        flyout.Items.Add(closeOthers);
        return flyout;
    }

    private void OnTabStripDragOver(object sender, DragEventArgs e)
    {
        if (e.DataView.Properties.ContainsKey(DragTabDataKey))
        {
            e.AcceptedOperation = DataPackageOperation.Move;
            e.Handled = true;
        }
    }

    private void OnTabStripDrop(object sender, DragEventArgs e)
    {
        if (_pane is null) return;
        if (e.DataView.Properties.TryGetValue(DragTabDataKey, out var payload)
            && payload is ValueTuple<PaneNode<EditorTabItem>, EditorTabItem> info)
        {
            App.ViewModel.Workspace.MoveTab(info.Item1, info.Item2, _pane);
            e.Handled = true;
        }
    }

    private void OnNewTabClicked(object sender, RoutedEventArgs e)
    {
        if (_pane is null) return;
        App.ViewModel.Workspace.SetActivePane(_pane);
        App.ViewModel.NewDocument("Untitled", targetPane: _pane);
    }

    private void OnSplitVerticalClicked(object sender, RoutedEventArgs e)
    {
        if (_pane is not null)
            App.ViewModel.Workspace.SplitPane(_pane, SplitOrientation.Vertical);
    }

    private void OnSplitHorizontalClicked(object sender, RoutedEventArgs e)
    {
        if (_pane is not null)
            App.ViewModel.Workspace.SplitPane(_pane, SplitOrientation.Horizontal);
    }
}
