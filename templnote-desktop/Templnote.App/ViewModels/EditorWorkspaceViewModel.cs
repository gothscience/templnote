using System.ComponentModel;
using Templnote.Core;

namespace Templnote.App.ViewModels;

public sealed class EditorTabItem : BaseViewModel
{
    private DocumentSessionViewModel _document;

    public EditorTabItem(DocumentSessionViewModel document)
    {
        _document = document;
        _document.PropertyChanged += OnDocumentPropertyChanged;
    }

    public Guid Id { get; } = Guid.NewGuid();

    public DocumentSessionViewModel Document
    {
        get => _document;
        set
        {
            if (ReferenceEquals(_document, value)) return;
            _document.PropertyChanged -= OnDocumentPropertyChanged;
            _document = value;
            _document.PropertyChanged += OnDocumentPropertyChanged;
            OnPropertyChanged();
            OnPropertyChanged(nameof(Title));
            OnPropertyChanged(nameof(HasUnsavedChanges));
        }
    }

    public string Title => _document.CurrentTitle;
    public bool HasUnsavedChanges => _document.HasUnsavedChanges;

    // Per-tab UI state so switching tabs or panes preserves scroll position.
    public double ScrollOffset { get; set; }

    private void OnDocumentPropertyChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(DocumentSessionViewModel.CurrentTitle) or nameof(DocumentSessionViewModel.DocumentPath))
            OnPropertyChanged(nameof(Title));
        else if (e.PropertyName is nameof(DocumentSessionViewModel.HasUnsavedChanges) or nameof(DocumentSessionViewModel.IsDirty))
            OnPropertyChanged(nameof(HasUnsavedChanges));
    }

    public void Detach()
    {
        _document.PropertyChanged -= OnDocumentPropertyChanged;
    }
}

public sealed class EditorWorkspaceViewModel : BaseViewModel
{
    public EditorWorkspaceTree<EditorTabItem> Tree { get; } = new();

    public EditorWorkspaceViewModel()
    {
        Tree.StructureChanged += () => OnPropertyChanged(nameof(Root));
        Tree.ActivePaneChanged += pane =>
        {
            OnPropertyChanged(nameof(ActivePane));
            OnPropertyChanged(nameof(ActiveTab));
            OnPropertyChanged(nameof(ActiveDocument));
            ActiveContextChanged?.Invoke();
        };
    }

    public SplitTreeNode<EditorTabItem> Root => Tree.Root;
    public PaneNode<EditorTabItem> ActivePane => Tree.ActivePane;
    public EditorTabItem? ActiveTab => Tree.ActivePane.ActiveTab;
    public DocumentSessionViewModel? ActiveDocument => ActiveTab?.Document;

    public event Action? ActiveContextChanged;
    public event Action<DocumentSessionViewModel>? TabDocumentClosed;

    public void SetActivePane(PaneNode<EditorTabItem> pane)
    {
        Tree.SetActivePane(pane);
    }

    public void SelectTab(PaneNode<EditorTabItem> pane, EditorTabItem tab)
    {
        pane.ActiveTab = tab;
        Tree.SetActivePane(pane);
        OnPropertyChanged(nameof(ActiveTab));
        OnPropertyChanged(nameof(ActiveDocument));
        ActiveContextChanged?.Invoke();
    }

    public EditorTabItem OpenDocument(DocumentSessionViewModel document, PaneNode<EditorTabItem>? targetPane = null)
    {
        var pane = targetPane ?? Tree.ActivePane;
        var existing = pane.Tabs.FirstOrDefault(t => ReferenceEquals(t.Document, document));
        if (existing is not null)
        {
            SelectTab(pane, existing);
            return existing;
        }
        var tab = new EditorTabItem(document);
        Tree.OpenTab(pane, tab, activate: true);
        OnPropertyChanged(nameof(ActiveTab));
        OnPropertyChanged(nameof(ActiveDocument));
        ActiveContextChanged?.Invoke();
        return tab;
    }

    public PaneNode<EditorTabItem> SplitPane(PaneNode<EditorTabItem> pane, SplitOrientation orientation, DocumentSessionViewModel? document = null)
    {
        var doc = document ?? pane.ActiveTab?.Document;
        var initialTab = doc is not null ? new EditorTabItem(doc) : null;
        var newPane = Tree.SplitPane(pane, orientation, initialTab, activateNewPane: true);
        OnPropertyChanged(nameof(ActiveTab));
        OnPropertyChanged(nameof(ActiveDocument));
        ActiveContextChanged?.Invoke();
        return newPane;
    }

    public void CloseTab(PaneNode<EditorTabItem> pane, EditorTabItem tab)
    {
        var doc = tab.Document;
        if (!Tree.CloseTab(pane, tab)) return;
        tab.Detach();

        // If no remaining tab references this document, notify MainViewModel so it can save & dispose it.
        var stillOpen = Tree.AllPanes().SelectMany(p => p.Tabs).Any(t => ReferenceEquals(t.Document, doc));
        if (!stillOpen)
            TabDocumentClosed?.Invoke(doc);

        OnPropertyChanged(nameof(ActiveTab));
        OnPropertyChanged(nameof(ActiveDocument));
        ActiveContextChanged?.Invoke();
    }

    public void CloseOtherTabs(PaneNode<EditorTabItem> pane, EditorTabItem keepTab)
    {
        var others = pane.Tabs.Where(t => !ReferenceEquals(t, keepTab)).ToList();
        foreach (var tab in others) CloseTab(pane, tab);
    }

    public void MoveTab(PaneNode<EditorTabItem> source, EditorTabItem tab, PaneNode<EditorTabItem> target, int insertIndex = -1)
    {
        if (Tree.MoveTab(source, tab, target, insertIndex))
        {
            OnPropertyChanged(nameof(ActiveTab));
            OnPropertyChanged(nameof(ActiveDocument));
            ActiveContextChanged?.Invoke();
        }
    }

    public void CycleTab(int delta)
    {
        var pane = Tree.ActivePane;
        if (pane.Tabs.Count <= 1 || pane.ActiveTab is null) return;
        var idx = pane.Tabs.IndexOf(pane.ActiveTab);
        if (idx < 0) return;
        var next = (idx + delta + pane.Tabs.Count) % pane.Tabs.Count;
        SelectTab(pane, pane.Tabs[next]);
    }
}
