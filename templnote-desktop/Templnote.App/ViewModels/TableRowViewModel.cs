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
