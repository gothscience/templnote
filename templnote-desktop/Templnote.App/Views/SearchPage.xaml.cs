using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Documents;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Templnote.App.ViewModels;
using Templnote.Core;
using Windows.System;

namespace Templnote.App.Views;

public sealed partial class SearchPage : Page
{
    public MainViewModel ViewModel => App.ViewModel;

    public SearchPage()
    {
        InitializeComponent();
        DataContext = ViewModel;
        ViewModel.SyncSearchIndex();
        ResultsList.ContainerContentChanging += OnContainerContentChanging;
    }

    private void OnQueryKeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (e.Key == VirtualKey.Enter) OnSearch(sender, new RoutedEventArgs());
    }

    private void OnSearch(object sender, RoutedEventArgs e) => ViewModel.Search(QueryBox.Text);

    private void OnContainerContentChanging(ListViewBase sender, ContainerContentChangingEventArgs args)
    {
        if (args.Phase != 0 || args.Item is not SearchResult result) return;
        var block = FindNamed(args.ItemContainer, "SnippetBlock") as RichTextBlock;
        if (block is null) return;

        var paragraph = new Paragraph();
        var text = result.Snippet;
        var position = 0;
        foreach (var range in result.SnippetRanges.OrderBy(r => r.Start))
        {
            if (range.Start < position || range.Start >= text.Length) continue;
            if (range.Start > position)
                paragraph.Inlines.Add(new Run { Text = text[position..range.Start] });
            var length = Math.Min(range.Length, text.Length - range.Start);
            paragraph.Inlines.Add(new Run
            {
                Text = text.Substring(range.Start, length),
                FontWeight = Microsoft.UI.Text.FontWeights.SemiBold,
                Foreground = (Brush)Application.Current.Resources["Templnote.AccentBrush"]
            });
            position = range.Start + length;
        }
        if (position < text.Length)
            paragraph.Inlines.Add(new Run { Text = text[position..] });
        block.Blocks.Clear();
        block.Blocks.Add(paragraph);
    }

    private static DependencyObject? FindNamed(DependencyObject root, string name)
    {
        var count = VisualTreeHelper.GetChildrenCount(root);
        for (var i = 0; i < count; ++i)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            if (child is FrameworkElement element && element.Name == name) return child;
            var nested = FindNamed(child, name);
            if (nested is not null) return nested;
        }
        return null;
    }

    private void OnResultClicked(object sender, ItemClickEventArgs e)
    {
        if (e.ClickedItem is not SearchResult result) return;
        if (File.Exists(result.DocumentPath))
        {
            ViewModel.LoadDocument(result.DocumentPath);
            if (result.BlockId.Length > 0) ViewModel.ActiveDocument?.RequestFocus(result.BlockId, -1);
            MainWindow.NavigateFromPage(typeof(EditorPage));
        }
    }
}
