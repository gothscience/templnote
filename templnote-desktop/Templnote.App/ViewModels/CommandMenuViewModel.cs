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

    public string Label => IsHeader ? Header : Option?.Label ?? "Import Markdown…";
    public string Marker => IsHeader ? string.Empty : Option?.Marker ?? "↧";
    public string Shortcut => IsHeader ? string.Empty : Option?.Shortcut ?? string.Empty;

    private bool _isSelected;
    public bool IsSelected
    {
        get => _isSelected;
        set => SetProperty(ref _isSelected, value);
    }

    private bool _isHovered;
    public bool IsHovered
    {
        get => _isHovered;
        set => SetProperty(ref _isHovered, value);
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
                .Where(o => o.Category == category && o.IsUserSelectable && Matches(o, query))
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

    public void Select(CommandMenuItemViewModel item)
    {
        var index = _selectable.IndexOf(item);
        if (index >= 0) SetSelected(index);
    }

    /// <summary>Hover moves the selection too, so keyboard and mouse can never
    /// point at two different rows.</summary>
    public void Hover(CommandMenuItemViewModel? item)
    {
        foreach (var candidate in _selectable)
            candidate.IsHovered = ReferenceEquals(candidate, item);
        if (item is not null) Select(item);
    }

    public void ClearHover()
    {
        foreach (var candidate in _selectable) candidate.IsHovered = false;
    }

    public void SelectFirst()
    {
        if (_selectable.Count > 0) SetSelected(0);
    }

    public void SelectLast()
    {
        if (_selectable.Count > 0) SetSelected(_selectable.Count - 1);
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
