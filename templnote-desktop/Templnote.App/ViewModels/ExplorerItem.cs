using System.Collections.ObjectModel;

namespace Templnote.App.ViewModels;

public sealed class ExplorerItem : BaseViewModel
{
    private bool _isExpanded;
    private bool _isRenaming;
    private string _name = string.Empty;
    private string _editName = string.Empty;

    public string Path { get; set; } = string.Empty;
    public bool IsFolder { get; init; }
    public bool IsGrid { get; init; }
    public string ParentFolderPath { get; init; } = string.Empty;
    public bool OpenAfterRename { get; set; }
    public ObservableCollection<ExplorerItem> Children { get; } = new();

    public string Name
    {
        get => _name;
        set => SetProperty(ref _name, value);
    }

    public string EditName
    {
        get => _editName;
        set => SetProperty(ref _editName, value);
    }

    public bool IsRenaming
    {
        get => _isRenaming;
        set => SetProperty(ref _isRenaming, value);
    }

    public bool IsExpanded
    {
        get => _isExpanded;
        set => SetProperty(ref _isExpanded, value);
    }
}
