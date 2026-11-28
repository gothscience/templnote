using System.Collections.ObjectModel;
using Microsoft.UI.Xaml.Media;

namespace Templnote.App.ViewModels;

public sealed class ExplorerItem : BaseViewModel
{
    private bool _isExpanded;
    private bool _isRenaming;
    private string _name = string.Empty;
    private string _editName = string.Empty;
    private ImageSource? _icon;

    public string Path { get; set; } = string.Empty;
    public bool IsFolder { get; init; }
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
        set
        {
            if (SetProperty(ref _isRenaming, value))
            {
                OnPropertyChanged(nameof(NameTextVisibility));
                OnPropertyChanged(nameof(RenameBoxVisibility));
            }
        }
    }

    public Microsoft.UI.Xaml.Visibility NameTextVisibility
        => _isRenaming ? Microsoft.UI.Xaml.Visibility.Collapsed : Microsoft.UI.Xaml.Visibility.Visible;

    public Microsoft.UI.Xaml.Visibility RenameBoxVisibility
        => _isRenaming ? Microsoft.UI.Xaml.Visibility.Visible : Microsoft.UI.Xaml.Visibility.Collapsed;

    public bool IsExpanded
    {
        get => _isExpanded;
        set => SetProperty(ref _isExpanded, value);
    }

    public ImageSource? Icon
    {
        get => _icon;
        set => SetProperty(ref _icon, value);
    }
}
