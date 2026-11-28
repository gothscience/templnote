using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Templnote.App.ViewModels;
using Templnote.Engine;
using Windows.Foundation;
using VirtualKey = Windows.System.VirtualKey;

namespace Templnote.App.Views;

/// <summary>Slash-triggered block command menu: detection, positioning,
/// wrap-around navigation and application of the chosen block type.</summary>
public sealed partial class EditorSurfaceControl
{
    private readonly CommandMenuViewModel _commandMenu = new();
    private string _menuBlockId = string.Empty;
    private int _menuCaret;
    private TextBox? _menuAnchor;
    private bool _menuOpen;
    private bool _settingMenuQuery;
    private ScrollMode _savedEditorScrollMode = ScrollMode.Auto;

    private void InitialiseCommandMenu()
    {
        // The toolbar and the slash menu offer exactly the same block types;
        // structural ones clear the current text and continue in a new block.
        foreach (var option in BlockCatalog.All.Where(o => o.IsUserSelectable))
            BlockTypeBox.Items.Add(new ComboBoxItem { Content = option.Label, Tag = option.Key });
        CommandList.ItemsSource = _commandMenu.Items;
        // Hover must work no matter which child of the item template is under
        // the cursor; ScrollViewer can consume pointer events before a XAML
        // handler on the item itself sees them.
        CommandList.AddHandler(UIElement.PointerMovedEvent,
            new PointerEventHandler(OnCommandListPointerMoved), handledEventsToo: true);
    }

    /// <summary>Called after the '/' has been committed, so the engine text and
    /// the inline model are in sync before the character is removed again.</summary>
    private void ConsumeSlashAndOpen(string blockId, int displayCaretAfterSlash)
    {
        EnsureTextSynced();
        var block = ViewModel.Blocks.FirstOrDefault(b => b.Id == blockId);
        if (block is null) return;
        var raw = block.Text;
        if (raw.Length == 0) return;
        var rawCaret = Math.Clamp(block.Inline.ToRaw(displayCaretAfterSlash), 0, raw.Length);
        var slash = rawCaret - 1;
        if (slash < 0 || slash >= raw.Length || raw[slash] != '/')
            slash = raw.LastIndexOf('/', Math.Clamp(rawCaret - 1, 0, raw.Length - 1));
        if (slash < 0) return;

        ViewModel.SetBlockText(block, raw.Remove(slash, 1));
        _lastDisplay[block.Id] = block.DisplayText;
        var box = FindBlockTextBox(block);
        if (box is not null)
        {
            _settingDisplay = true;
            box.Text = block.DisplayText;
            box.SelectionStart = Math.Clamp(block.Inline.ToDisplay(slash), 0, box.Text.Length);
            _settingDisplay = false;
            _menuAnchor = box;
        }

        _menuBlockId = block.Id;
        _menuCaret = slash;
        _settingMenuQuery = true;
        CommandSearchBox.Text = string.Empty;
        _settingMenuQuery = false;
        _commandMenu.Query = string.Empty;
        _menuOpen = true;
        // Freeze the document scroll while the menu owns input. The offset is
        // untouched, so restoring the mode puts the user back exactly where
        // they were.
        _savedEditorScrollMode = EditorScroll.VerticalScrollMode;
        EditorScroll.VerticalScrollMode = ScrollMode.Disabled;
        CommandMenu.Visibility = Visibility.Visible;
        PlaceCommandMenu();
        UpdateMenuEmptyState();
        DispatcherQueue.TryEnqueue(UpdateStickyHeader);
        CommandSearchBox.Focus(FocusState.Programmatic);
    }

    /// <summary>Pick the side with enough room for the menu; when neither side
    /// fits, use the larger one and clamp the height so the menu stays on screen.</summary>
    private void PlaceCommandMenu()
    {
        if (_menuAnchor is null) return;
        var block = ViewModel.Blocks.FirstOrDefault(b => b.Id == _menuBlockId);
        if (block is null) return;
        var display = block.DisplayText;
        var caretDisplay = Math.Clamp(block.Inline.ToDisplay(_menuCaret), 0, display.Length);
        var point = CaretAt(_menuAnchor, block, caretDisplay);
        var caret = _menuAnchor.TransformToVisual(EditorRoot)
            .TransformBounds(new Rect(point.X, point.Y, 1, point.LineHeight));

        var width = Math.Clamp(EditorRoot.ActualWidth - 16, 240, 340);
        CommandMenu.Width = width;
        CommandMenu.MaxHeight = Math.Min(380, Math.Max(160, EditorRoot.ActualHeight - 16));
        CommandMenu.Visibility = Visibility.Visible;
        CommandMenu.UpdateLayout();
        // DesiredSize reports the uncapped content height; the scroll viewer
        // inside the border is what actually limits the visible menu.
        var desired = Math.Min(CommandMenu.MaxHeight,
            CommandMenu.ActualHeight > 0 ? CommandMenu.ActualHeight : CommandMenu.DesiredSize.Height);
        var gap = 8;
        var below = EditorRoot.ActualHeight - caret.Bottom - gap;
        var above = caret.Top - gap;
        double top;
        if (below >= desired)
        {
            top = caret.Bottom + gap;
        }
        else if (above >= desired)
        {
            top = caret.Top - desired - gap;
        }
        else if (below >= above)
        {
            CommandMenu.MaxHeight = Math.Max(160, below);
            top = caret.Bottom + gap;
        }
        else
        {
            CommandMenu.MaxHeight = Math.Max(160, above);
            top = caret.Top - CommandMenu.MaxHeight - gap;
        }
        top = Math.Clamp(top, 8, Math.Max(8, EditorRoot.ActualHeight - CommandMenu.MaxHeight - 8));
        var left = Math.Clamp(caret.Left - 12, 8, Math.Max(8, EditorRoot.ActualWidth - width - 8));
        CommandMenu.Margin = new Thickness(left, top, 0, 0);
        CommandMenu.UpdateLayout();
    }

    private void CloseCommandMenu(bool restoreFocus)
    {
        if (!_menuOpen) return;
        _menuOpen = false;
        EditorScroll.VerticalScrollMode = _savedEditorScrollMode;
        CommandMenu.Visibility = Visibility.Collapsed;
        var id = _menuBlockId;
        var caret = _menuCaret;
        _menuBlockId = string.Empty;
        _menuAnchor = null;
        _commandMenu.ClearHover();
        if (!restoreFocus || id.Length == 0) return;
        ViewModel.RequestFocus(id, caret);
        ApplyPendingFocus();
    }

    private void OnCommandSearchChanged(object sender, TextChangedEventArgs e)
    {
        if (_settingMenuQuery) return;
        _commandMenu.Query = CommandSearchBox.Text;
        PlaceCommandMenu();
        UpdateMenuEmptyState();
        EnsureMenuItemVisible(_commandMenu.SelectedItem);
        DispatcherQueue.TryEnqueue(UpdateStickyHeader);
    }

    private void OnCommandSearchKeyDown(object sender, KeyRoutedEventArgs e)
    {
        switch (e.Key)
        {
            case VirtualKey.Escape:
                e.Handled = true;
                CloseCommandMenu(restoreFocus: true);
                break;
            case VirtualKey.Up:
                e.Handled = true;
                _commandMenu.Move(-1);
                EnsureMenuItemVisible(_commandMenu.SelectedItem);
                break;
            case VirtualKey.Down:
                e.Handled = true;
                _commandMenu.Move(1);
                EnsureMenuItemVisible(_commandMenu.SelectedItem);
                break;
            case VirtualKey.Home:
                e.Handled = true;
                _commandMenu.SelectFirst();
                EnsureMenuItemVisible(_commandMenu.SelectedItem);
                break;
            case VirtualKey.End:
                e.Handled = true;
                _commandMenu.SelectLast();
                EnsureMenuItemVisible(_commandMenu.SelectedItem);
                break;
            case VirtualKey.Back when CommandSearchBox.Text.Length == 0:
                e.Handled = true;
                CloseCommandMenu(restoreFocus: true);
                break;
            case VirtualKey.Enter:
            case VirtualKey.Tab:
                e.Handled = true;
                ApplyCommandItem(_commandMenu.SelectedItem);
                break;
        }
    }

    private void UpdateMenuEmptyState()
    {
        var hasResults = _commandMenu.HasResults;
        CommandList.Visibility = hasResults ? Visibility.Visible : Visibility.Collapsed;
        CommandEmptyState.Visibility = hasResults ? Visibility.Collapsed : Visibility.Visible;
        if (!hasResults) CommandStickyHeader.Visibility = Visibility.Collapsed;
    }

    /// <summary>The category header stays pinned once its real row scrolls off.</summary>
    private void UpdateStickyHeader()
    {
        if (!_menuOpen || !_commandMenu.HasResults)
        {
            CommandStickyHeader.Visibility = Visibility.Collapsed;
            return;
        }
        var offset = CommandListScroll.VerticalOffset;
        string? header = null;
        var headerY = double.MinValue;
        for (var index = 0; index < _commandMenu.Items.Count; ++index)
        {
            var item = _commandMenu.Items[index];
            if (!item.IsHeader) continue;
            var container = CommandList.ContainerFromIndex(index) as FrameworkElement;
            if (container is null) continue;
            var rect = container.TransformToVisual(CommandListContent)
                .TransformBounds(new Rect(0, 0, container.ActualWidth, container.ActualHeight));
            if (rect.Top > offset + 1) break;
            header = item.Header;
            headerY = rect.Top;
        }
        if (header is null || headerY >= offset - 1)
        {
            CommandStickyHeader.Visibility = Visibility.Collapsed;
            return;
        }
        CommandStickyHeaderText.Text = header;
        CommandStickyHeader.Visibility = Visibility.Visible;
    }

    private void OnCommandListScrollChanged(object sender, ScrollViewerViewChangedEventArgs e)
        => UpdateStickyHeader();

    private void OnCommandItemPointerEntered(object sender, PointerRoutedEventArgs e)
    {
        if (sender is FrameworkElement element && element.DataContext is CommandMenuItemViewModel item && !item.IsHeader)
            _commandMenu.Hover(item);
    }

    private void OnCommandItemPointerExited(object sender, PointerRoutedEventArgs e)
        => _commandMenu.Hover(null);

    /// <summary>PointerMoved covers the whole list so hover works no matter
    /// which child of the item template is under the cursor.</summary>
    private void OnCommandListPointerMoved(object sender, PointerRoutedEventArgs e)
    {
        if (!_menuOpen) return;
        for (DependencyObject? current = e.OriginalSource as DependencyObject; current is not null;
             current = VisualTreeHelper.GetParent(current))
        {
            if (current is not FrameworkElement element
                || element.DataContext is not CommandMenuItemViewModel item || item.IsHeader) continue;
            _commandMenu.Hover(item);
            return;
        }
        _commandMenu.Hover(null);
    }

    private void OnCommandItemTapped(object sender, TappedRoutedEventArgs e)
    {
        if (_menuOpen && sender is FrameworkElement element
            && element.DataContext is CommandMenuItemViewModel item && !item.IsHeader)
        {
            _commandMenu.Select(item);
            ApplyCommandItem(item);
        }
    }

    private static T? FindAncestor<T>(DependencyObject element) where T : DependencyObject
    {
        for (DependencyObject? current = element; current is not null; current = VisualTreeHelper.GetParent(current))
            if (current is T match) return match;
        return null;
    }

    private void OnEditorRootPointerPressed(object sender, PointerRoutedEventArgs e)
    {
        if (_menuOpen && !(e.OriginalSource is DependencyObject menuSource && IsInside(menuSource, CommandMenu)))
            CloseCommandMenu(restoreFocus: false);
        if (!_toolbarVisible || e.OriginalSource is not DependencyObject source
            || IsInside(source, SelectionToolbar)) return;

        HideToolbar();
    }

    private void OnEditorRootKeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (e.Key != VirtualKey.Escape || !_toolbarVisible) return;
        if (FocusManager.GetFocusedElement() is TextBox box) box.SelectionLength = 0;
        HideToolbar();
        e.Handled = true;
    }

    private void OnEditorScrollChanged(object sender, ScrollViewerViewChangedEventArgs e)
    {
        HideLinkSuggestions();
        if (_menuOpen) CloseCommandMenu(restoreFocus: false);
    }

    private void EnsureMenuItemVisible(CommandMenuItemViewModel? item)
    {
        if (item is null) return;
        var index = _commandMenu.Items.IndexOf(item);
        var container = CommandList.ContainerFromIndex(index) as FrameworkElement;
        if (container is null)
        {
            CommandList.UpdateLayout();
            container = CommandList.ContainerFromIndex(index) as FrameworkElement;
        }
        if (container is null) return;
        var rect = container.TransformToVisual(CommandListContent)
            .TransformBounds(new Rect(0, 0, container.ActualWidth, container.ActualHeight));
        var view = CommandListScroll;
        var viewportTop = view.VerticalOffset;
        var viewportBottom = viewportTop + view.ViewportHeight;
        if (rect.Top < viewportTop)
            view.ChangeView(null, Math.Max(0, rect.Top - 4), null, true);
        else if (rect.Bottom > viewportBottom)
            view.ChangeView(null, rect.Bottom - view.ViewportHeight + 4, null, true);
    }

    private void ApplyCommandItem(CommandMenuItemViewModel? item)
    {
        if (item is null || item.IsHeader || !_menuOpen) return;
        var id = _menuBlockId;
        var caret = _menuCaret;
        var option = item.Option;
        var action = item.ActionId;
        CloseCommandMenu(restoreFocus: false);
        if (id.Length == 0) return;
        EnsureTextSynced();
        var block = ViewModel.Blocks.FirstOrDefault(b => b.Id == id);
        if (block is null) return;

        if (option is not null)
        {
            // Math/diagram/chart carry source text in the UI even though the
            // engine classifies them as structured blocks.
            var editableHere = option.IsTextEditable || option.Key is "math" or "diagram" or "chart";
            if (!editableHere) ViewModel.SetBlockText(block, string.Empty);
            ViewModel.SetBlockType(block.Id, option.Name, option.HeadingLevel);
            if (!editableHere)
            {
                if (option.Key == "columns") ViewModel.AddColumnChildren(block.Id);
                // Structural blocks have no editable layer: continue typing in
                // a fresh paragraph right below, like the markdown divider does.
                ViewModel.AddBlock("paragraph", block.Id);
                ViewModel.RequestFocus(ViewModel.LastInsertedBlockId, 0);
            }
            else
            {
                ViewModel.RequestFocus(block.Id, Math.Clamp(caret, 0, block.Text.Length));
            }
            ApplyPendingFocus();
        }
        else if (action == "import")
        {
            ViewModel.RequestFocus(block.Id, Math.Clamp(caret, 0, block.Text.Length));
            ApplyPendingFocus();
            _ = ImportMarkdownAsync();
        }
    }
}
