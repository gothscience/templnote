using System.Collections.ObjectModel;

namespace Templnote.App.ViewModels;

/// <summary>An editable table cell. The view model keeps the identity needed
/// to write an edit back into the block's table metadata.</summary>
public sealed class TableCellViewModel : BaseViewModel
{
    private string _text = string.Empty;

    public string RowId { get; init; } = string.Empty;
    public string ColumnId { get; init; } = string.Empty;
    public int ColumnIndex { get; init; }

    public string Key => RowId + "|" + ColumnId;

    public string Text
    {
        get => _text;
        set => SetProperty(ref _text, value);
    }
}

public sealed class TableRowViewModel
{
    public string Id { get; set; } = string.Empty;
    public ObservableCollection<TableCellViewModel> Cells { get; } = new();
}

/// <summary>One visible column of a columns layout. Child blocks stay in the
/// flat document list; this group only drives the header/guide visuals.</summary>
public sealed class ColumnGroupViewModel : BaseViewModel
{
    private string _label = string.Empty;
    private double _width;

    public string Label
    {
        get => _label;
        set => SetProperty(ref _label, value);
    }

    public double Width
    {
        get => _width;
        set => SetProperty(ref _width, value);
    }
}
