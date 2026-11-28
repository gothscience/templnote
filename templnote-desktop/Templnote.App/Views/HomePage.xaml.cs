using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Navigation;
using Templnote.App.ViewModels;

namespace Templnote.App.Views;

public sealed partial class HomePage : Page
{
    public MainViewModel ViewModel => App.ViewModel;

    public HomePage()
    {
        InitializeComponent();
        DataContext = ViewModel;
        ViewModel.SyncSearchIndex();
    }

    protected override void OnNavigatedTo(NavigationEventArgs e)
    {
        base.OnNavigatedTo(e);
        UpdateEmptyState();
    }

    private void UpdateEmptyState()
        => EmptyListText.Visibility = ViewModel.Documents.Count == 0
            ? Visibility.Visible : Visibility.Collapsed;

    private void OnRefresh(object sender, RoutedEventArgs e)
    {
        ViewModel.RefreshDocuments();
        UpdateEmptyState();
    }

    private void OnNewDocument(object sender, RoutedEventArgs e)
    {
        if (ViewModel.NewDocument(string.IsNullOrWhiteSpace(TitleBox.Text) ? "Untitled" : TitleBox.Text))
        {
            TitleBox.Text = string.Empty;
            UpdateEmptyState();
            MainWindow.NavigateFromPage(typeof(EditorPage));
        }
    }

    private void OnOpenDocument(object sender, ItemClickEventArgs e)
    {
        if (e.ClickedItem is DocumentItem item && ViewModel.LoadDocument(item.Path))
            MainWindow.NavigateFromPage(typeof(EditorPage));
    }
}
