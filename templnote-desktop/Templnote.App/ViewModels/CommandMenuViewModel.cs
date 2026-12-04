using System.Collections.ObjectModel;
using Templnote.Engine;

namespace Templnote.App.ViewModels;

/// <summary>A single row of the slash command menu. Headers are inert; every
/// other row is either a block type or a named action.</summary>
public sealed class CommandMenuItemViewModel : BaseViewModel
{
    public bool IsHeader { get; init; }
    public string Header { get; init; } = string.Empty;
    public BlockOption? Option { get; init; }
    public string ActionId { get; init; } = string.Empty;
    public string CustomLabel { get; init; } = string.Empty;
    public string CustomMarker { get; init; } = string.Empty;

    public string Label => IsHeader
        ? Header
        : Option?.Label ?? (CustomLabel.Length > 0 ? CustomLabel : "Import Markdown…");
    public string Marker => IsHeader
        ? string.Empty
        : Option?.Marker ?? (CustomMarker.Length > 0 ? CustomMarker : "↧");
    public string Shortcut => IsHeader ? string.Empty : Option?.Shortcut ?? string.Empty;

    private bool _isSelected;
    public bool IsSelected
    {
        get => _isSelected;
        set => SetProperty(ref _isSelected, value);
    }
}

/// <summary>Search, grouping and wrap-around selection for the slash menu.</summary>
public sealed class CommandMenuViewModel : BaseViewModel
{
    private const string ActionsCategory = "Actions";
    private readonly ObservableCollection<CommandMenuItemViewModel> _items = new();
    private readonly List<CommandMenuItemViewModel> _selectable = new();

    public ObservableCollection<CommandMenuItemViewModel> Items => _items;

    private string _query = string.Empty;
    public string Query
    {
        get => _query;
        set
        {
            if (SetProperty(ref _query, value)) Rebuild();
        }
    }

    private int _selectedIndex = -1;
    public CommandMenuItemViewModel? SelectedItem => _selectedIndex >= 0 && _selectedIndex < _selectable.Count
        ? _selectable[_selectedIndex]
        : null;

    public bool HasResults => _selectable.Count > 0;

    public CommandMenuViewModel() => Rebuild();

    public void Rebuild()
    {
        _items.Clear();
        _selectable.Clear();
        _selectedIndex = -1;
        var query = Query.Trim();

        foreach (var category in BlockCatalog.Categories)
        {
            var options = BlockCatalog.All
                .Where(o => o.Category == category && o.IsUserSelectable && o.Key != "gridView" && Matches(o, query))
                .ToList();
            if (options.Count == 0) continue;
            _items.Add(new CommandMenuItemViewModel { IsHeader = true, Header = category });
            foreach (var option in options)
            {
                var item = new CommandMenuItemViewModel { Option = option };
                _items.Add(item);
                _selectable.Add(item);
            }
        }

        var gridActions = new (string Id, string Label, string Terms)[]
        {
            ("grid:inline", "Grid - Inline", "grid inline table"),
            ("grid:fullpage", "Grid - Full page", "grid full page"),
            ("grid:table", "Table view", "grid table view"),
            ("grid:board", "Board view", "grid board kanban view"),
            ("grid:gallery", "Gallery view", "grid gallery view"),
            ("grid:list", "List view", "grid list view"),
            ("grid:calendar", "Calendar view", "grid calendar view")
        };
        var matchedGrid = gridActions.Where(a =>
            query.Length == 0 ||
            a.Label.Contains(query, StringComparison.OrdinalIgnoreCase) ||
            a.Terms.Contains(query, StringComparison.OrdinalIgnoreCase)).ToList();
        if (matchedGrid.Count > 0)
        {
            _items.Add(new CommandMenuItemViewModel { IsHeader = true, Header = "Grid" });
            foreach (var a in matchedGrid)
            {
                var item = new CommandMenuItemViewModel { ActionId = a.Id, CustomLabel = a.Label, CustomMarker = "GR" };
                _items.Add(item);
                _selectable.Add(item);
            }
        }

        if (query.Length == 0 || "Import Markdown".Contains(query, StringComparison.OrdinalIgnoreCase))
        {
            _items.Add(new CommandMenuItemViewModel { IsHeader = true, Header = ActionsCategory });
            var item = new CommandMenuItemViewModel { ActionId = "import" };
            _items.Add(item);
            _selectable.Add(item);
        }

        if (_selectable.Count > 0) SetSelected(0);
        OnPropertyChanged(nameof(HasResults));
        OnPropertyChanged(nameof(SelectedItem));
    }

    public void Move(int delta)
    {
        if (_selectable.Count == 0) return;
        SetSelected(BlockCatalog.WrapIndex(_selectedIndex + delta, _selectable.Count));
    }

    private void SetSelected(int index)
    {
        if (_selectedIndex == index) return;
        if (_selectedIndex >= 0 && _selectedIndex < _selectable.Count)
            _selectable[_selectedIndex].IsSelected = false;
        _selectedIndex = index;
        if (index >= 0 && index < _selectable.Count)
            _selectable[index].IsSelected = true;
        OnPropertyChanged(nameof(SelectedItem));
    }

    private static bool Matches(BlockOption option, string query)
        => query.Length == 0 || option.SearchTerms.Any(term => term.Contains(query, StringComparison.OrdinalIgnoreCase));
}
