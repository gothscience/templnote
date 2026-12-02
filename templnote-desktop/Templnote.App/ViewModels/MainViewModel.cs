using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Text.Json.Nodes;
using Templnote.Core;
using Templnote.Engine;
using Templnote.Plugins;
using Templnote.Sync;
using HtmlToMarkdownConverter = Templnote.Core.HtmlToMarkdown;

namespace Templnote.App.ViewModels;

public sealed class MainViewModel : BaseViewModel, IDisposable
{
    private EditorHost? _controlHost;
    private readonly PluginManager _plugins;
    private readonly SearchIndex _search;
    private ControlServer? _control;
    private readonly SyncManager _sync;
    private FileSystemWatcher? _vaultWatcher;
    private System.Timers.Timer? _watcherDebounceTimer;
    public HarnessClient Harness { get; } = new();
    private string? _statusNotification;
    public int StatusNotificationId { get; private set; }
    public event Action<string, string>? NotificationRaised;

    public string? StatusNotification
    {
        get => _statusNotification;
        set
        {
            _statusNotification = value;
            if (!string.IsNullOrWhiteSpace(value))
            {
                StatusNotificationId++;
                NotificationRaised?.Invoke("Templnote", value);
            }
        }
    }

    public event Action<DocumentSessionViewModel, IReadOnlyList<(string Id, string Text)>>? DocumentTypewriterRequested;

    public List<SnapshotInfo> ActiveDocumentVersions()
    {
        var path = _activeDocument?.DocumentPath;
        if (string.IsNullOrEmpty(path)) return new();
        using var store = new Templnote.Store.DocumentStore();
        return store.Versions(path);
    }

    public bool RestoreDocumentVersion(string snapshotId)
    {
        var path = _activeDocument?.DocumentPath;
        if (string.IsNullOrEmpty(path)) return false;
        using var store = new Templnote.Store.DocumentStore();
        var res = store.Restore(path, snapshotId);
        if (!res.Ok) return false;
        LoadDocument(path);
        StatusNotification = $"Restored revision {res.Value.Revision}";
        return true;
    }
    private readonly Action<Action>? _uiDispatch;
    private readonly Dictionary<string, DocumentSessionViewModel> _openDocuments = new(StringComparer.OrdinalIgnoreCase);
    private readonly object _lifecycleGate = new();
    private readonly CancellationTokenSource _disposeCts = new();
    private volatile bool _disposed;

    private readonly bool _suppressPreferenceWrites;
    private DocumentSessionViewModel? _activeDocument;
    private string _status = string.Empty;

    public bool IsInitialLoadPending { get; private set; }

    public MainViewModel(Action<Action>? uiDispatch = null, string? initialDocumentPath = null, bool suppressPreferenceWrites = false)
    {
        _uiDispatch = uiDispatch;
        _suppressPreferenceWrites = suppressPreferenceWrites;

        _plugins = new PluginManager(deferInit: _uiDispatch is not null);
        _search = new SearchIndex(AppPaths.DocumentsDirectory(), enableWatcher: true);
        Documents = new ObservableCollection<DocumentItem>();
        ExplorerItems = new ObservableCollection<ExplorerItem>();
        SearchResults = new ObservableCollection<SearchResult>();
        Plugins = new ObservableCollection<PluginInfo>();
        Workspace = new EditorWorkspaceViewModel();

        Workspace.ActiveContextChanged += OnWorkspaceActiveContextChanged;
        Workspace.TabDocumentClosed += OnTabDocumentClosed;

        Harness.ApprovalRequested += tool =>
        {
            var msg = $"Permission needed: Allow {tool}?";
            if (_uiDispatch is not null)
                _uiDispatch(() => StatusNotification = msg);
            else
                StatusNotification = msg;
        };

        _sync = new SyncManager();

        Preferences.Instance.Changed += OnPreferencesChanged;

        var startupDocPath = initialDocumentPath ??
            (Preferences.Instance.RestoreLastSession ? Preferences.Instance.LastDocumentPath : null);
        var hasStartupDoc = !string.IsNullOrWhiteSpace(startupDocPath) && File.Exists(startupDocPath);

        if (_uiDispatch is null)
        {
            _controlHost = new EditorHost();
            _controlHost.Session.LightweightHistory = true;
            _controlHost.AutoCommit = false;
            _control = new ControlServer(_controlHost, AppPaths.ConfigDirectory());
            _control.BackgroundDocumentChanged += (path, op) =>
            {
                RefreshDocuments();
                StatusNotification = $"AI updated {Path.GetFileName(path)} ({op})";
            };
            RefreshDocuments();
            RefreshPlugins();
            if (hasStartupDoc) LoadDocument(startupDocPath!);
        }
        else
        {
            if (hasStartupDoc)
            {
                IsInitialLoadPending = true;
                var fullPath = Path.GetFullPath(startupDocPath!);
                _ = Task.Run(() =>
                {
                    if (_disposed) return;
                    var session = CreateAndRegisterSession();
                    var ok = !_disposed && session.LoadFromDisk(fullPath);
                    _uiDispatch(() =>
                    {
                        if (_disposed) { session.Dispose(); IsInitialLoadPending = false; return; }
                        if (ok)
                        {
                            DocumentSessionViewModel targetSession;
                            lock (_openDocuments)
                            {
                                if (_openDocuments.TryGetValue(fullPath, out var existing))
                                {
                                    session.Dispose();
                                    targetSession = existing;
                                }
                                else
                                {
                                    _openDocuments[fullPath] = session;
                                    targetSession = session;
                                }
                            }
                            Workspace.OpenDocument(targetSession);
                            if (!_suppressPreferenceWrites)
                                Preferences.Instance.LastDocumentPath = targetSession.DocumentPath ?? fullPath;
                            Status = "Opened " + targetSession.CurrentTitle;
                        }
                        else
                        {
                            session.Dispose();
                            Status = "Could not open document.";
                        }
                        IsInitialLoadPending = false;
                    });
                }, _disposeCts.Token);
            }

            _ = Task.Run(() =>
            {
                try
                {
                    if (_disposed) return;
                    var docs = EnumerateDocumentPaths().ToList();
                    _uiDispatch(() =>
                    {
                        if (_disposed) return;
                        ApplyDocumentList(docs);
                    });
                }
                catch (Exception ex) { Diagnostics.Error("Document scan failed: " + ex.Message); }
            }, _disposeCts.Token);
            _ = Task.Run(() =>
            {
                try
                {
                    if (_disposed) return;
                    _plugins.Initialize();
                    _uiDispatch(() => { if (!_disposed) RefreshPlugins(); });
                }
                catch (Exception ex) { Diagnostics.Error("Plugin init failed: " + ex.Message); }
            }, _disposeCts.Token);
        }

        _ = Task.Run(() =>
        {
            try
            {
                lock (_lifecycleGate)
                {
                    if (_disposed) return;
                    var host = new EditorHost();
                    host.Session.LightweightHistory = true;
                    host.AutoCommit = false;
                    var control = new ControlServer(host, AppPaths.ConfigDirectory());
                    control.BackgroundDocumentChanged += (path, op) =>
                        _uiDispatch?.Invoke(() => HandleExternalDocumentChange(path, op));
                    _controlHost = host;
                    _control = control;

                    if (!control.Start(0, out var controlError))
                        Diagnostics.Error("Control server did not start: " + controlError);
                    _sync.SetAuthToken(control.Token);
                    _sync.Gate = host.SyncRoot;
                    _sync.RemoteOpsMerged += OnRemoteOpsMerged;
                    host.Sync = _sync;
                    if (!_sync.Running && !_sync.StartServer())
                        Diagnostics.Error("Sync server did not start.");
                }
                if (_uiDispatch is not null)
                    StartVaultWatcher();
            }
            catch (Exception ex)
            {
                Diagnostics.Error("Server startup failed: " + ex.Message);
            }
        }, _disposeCts.Token);
    }

    public EditorWorkspaceViewModel Workspace { get; }
    public ObservableCollection<DocumentItem> Documents { get; }
    public ObservableCollection<ExplorerItem> ExplorerItems { get; }
    public ObservableCollection<SearchResult> SearchResults { get; }
    public ObservableCollection<PluginInfo> Plugins { get; }

    public DocumentSessionViewModel? ActiveDocument
    {
        get => _activeDocument;
        private set
        {
            if (ReferenceEquals(_activeDocument, value)) return;
            if (_activeDocument is not null)
                _activeDocument.PropertyChanged -= OnActiveDocumentPropertyChanged;
            _activeDocument = value;
            if (_activeDocument is not null)
                _activeDocument.PropertyChanged += OnActiveDocumentPropertyChanged;

            OnPropertyChanged();
            OnPropertyChanged(nameof(CurrentTitle));
            OnPropertyChanged(nameof(CurrentRelativePath));
            OnPropertyChanged(nameof(LastSavedStatus));
            OnPropertyChanged(nameof(IsDirty));
            OnPropertyChanged(nameof(HasUnsavedChanges));
        }
    }

    public string CurrentTitle => _activeDocument?.CurrentTitle ?? string.Empty;
    public string CurrentRelativePath => _activeDocument?.CurrentRelativePath ?? string.Empty;
    public string LastSavedStatus => _activeDocument?.LastSavedStatus ?? string.Empty;
    public bool IsDirty => _activeDocument?.IsDirty ?? false;
    public bool HasUnsavedChanges => _activeDocument?.HasUnsavedChanges ?? false;
    public string Status { get => _status; set => SetProperty(ref _status, value); }
    public PluginManager PluginManager => _plugins;
    public Preferences Preferences => Preferences.Instance;
    public double EditorWidth => Preferences.Instance.LineWidth == "Wide" ? 1180 : 860;

    private void OnWorkspaceActiveContextChanged()
    {
        ActiveDocument = Workspace.ActiveDocument;
        if (!_suppressPreferenceWrites && ActiveDocument?.DocumentPath is { } path)
            Preferences.Instance.LastDocumentPath = path;
    }

    private void OnActiveDocumentPropertyChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(DocumentSessionViewModel.CurrentTitle))
            OnPropertyChanged(nameof(CurrentTitle));
        else if (e.PropertyName is nameof(DocumentSessionViewModel.CurrentRelativePath))
            OnPropertyChanged(nameof(CurrentRelativePath));
        else if (e.PropertyName is nameof(DocumentSessionViewModel.LastSavedStatus))
            OnPropertyChanged(nameof(LastSavedStatus));
        else if (e.PropertyName is nameof(DocumentSessionViewModel.IsDirty))
        {
            OnPropertyChanged(nameof(IsDirty));
            OnPropertyChanged(nameof(HasUnsavedChanges));
        }
        else if (e.PropertyName is nameof(DocumentSessionViewModel.HasUnsavedChanges))
            OnPropertyChanged(nameof(HasUnsavedChanges));
    }

    private void OnTabDocumentClosed(DocumentSessionViewModel doc)
    {
        if (doc.HasUnsavedChanges && doc.DocumentPath is { } dp && File.Exists(dp))
            doc.SaveSync();
        if (doc.DocumentPath is { } path)
        {
            var full = Path.GetFullPath(path);
            lock (_openDocuments) _openDocuments.Remove(full);
        }
        doc.Dispose();
    }

    private DocumentSessionViewModel[] SnapshotOpenDocuments()
    {
        lock (_openDocuments) return _openDocuments.Values.ToArray();
    }

    private void OnRemoteOpsMerged(int count)
    {
        foreach (var doc in SnapshotOpenDocuments())
            doc.OnRemoteOpsMerged();
    }

    private void OnPreferencesChanged()
    {
        OnPropertyChanged(nameof(EditorWidth));
        foreach (var doc in SnapshotOpenDocuments())
            doc.NotifyPreferencesChanged();
    }

    private static IEnumerable<string> EnumerateDocumentPaths() =>
        Directory.EnumerateFiles(AppPaths.DocumentsDirectory(), "*.templnote", SearchOption.AllDirectories)
            .OrderBy(p => p);

    private void ApplyDocumentList(IEnumerable<string> paths)
    {
        Documents.Clear();
        foreach (var path in paths) Documents.Add(new DocumentItem { Path = path });
        OnPropertyChanged(nameof(Documents));
        RefreshExplorer();
    }

    public void RefreshDocuments() => ApplyDocumentList(EnumerateDocumentPaths());

    public void RefreshExplorer()
    {
        var expanded = ExplorerItems
            .Where(i => i.IsFolder && i.IsExpanded)
            .Select(i => i.Path)
            .ToHashSet(StringComparer.OrdinalIgnoreCase);

        ExplorerItems.Clear();
        var root = AppPaths.DocumentsDirectory();

        foreach (var dir in Directory.EnumerateDirectories(root).OrderBy(d => Path.GetFileName(d), StringComparer.OrdinalIgnoreCase))
        {
            var name = Path.GetFileName(dir);
            if (name.StartsWith(".", StringComparison.Ordinal)) continue;

            var folder = new ExplorerItem
            {
                Path = dir,
                Name = name,
                IsFolder = true,
                IsExpanded = expanded.Contains(dir)
            };

            foreach (var file in Directory.EnumerateFiles(dir, "*.templnote", SearchOption.TopDirectoryOnly)
                         .OrderBy(f => Path.GetFileNameWithoutExtension(f), StringComparer.OrdinalIgnoreCase))
            {
                folder.Children.Add(new ExplorerItem
                {
                    Path = file,
                    Name = Path.GetFileNameWithoutExtension(file),
                    IsFolder = false,
                    ParentFolderPath = dir
                });
            }

            ExplorerItems.Add(folder);
        }

        foreach (var file in Directory.EnumerateFiles(root, "*.templnote", SearchOption.TopDirectoryOnly)
                     .OrderBy(f => Path.GetFileNameWithoutExtension(f), StringComparer.OrdinalIgnoreCase))
        {
            ExplorerItems.Add(new ExplorerItem
            {
                Path = file,
                Name = Path.GetFileNameWithoutExtension(file),
                IsFolder = false
            });
        }
    }

    public void RefreshPlugins()
    {
        Plugins.Clear();
        foreach (var info in _plugins.Plugins) Plugins.Add(info);
    }

    private DocumentSessionViewModel CreateAndRegisterSession()
    {
        var session = new DocumentSessionViewModel(_uiDispatch);
        session.StatusReported += status => Status = status;
        session.DocumentSaved += (_, auto) => { if (!auto) RefreshDocuments(); };
        session.BlocksSynced += IndexDocument;
        session.BlockTextEdited += (blockId, text) => IndexSingleBlock(session, blockId, text);
        return session;
    }

    private string? CreateAndExpandInExplorer(string title, string? targetDirectory)
    {
        var resolvedDirectory = ResolveTargetDirectory(targetDirectory);
        using var tempHost = new EditorHost();
        var path = tempHost.CreateDocument(title, resolvedDirectory);
        if (path is null) { Status = "Could not create document."; return null; }
        RefreshDocuments();
        var root = Path.GetFullPath(AppPaths.DocumentsDirectory());
        if (resolvedDirectory is not null && !string.Equals(resolvedDirectory, root, StringComparison.OrdinalIgnoreCase))
        {
            var folder = ExplorerItems.FirstOrDefault(i => i.IsFolder && string.Equals(i.Path, resolvedDirectory, StringComparison.OrdinalIgnoreCase));
            if (folder is not null) folder.IsExpanded = true;
        }
        return path;
    }

    public string? CreateDocumentInExplorer(string? targetDirectory = null)
    {
        var path = CreateAndExpandInExplorer("Untitled", targetDirectory);
        if (path is not null) Status = "Created " + Path.GetFileName(path);
        return path;
    }

    private static string? ResolveTargetDirectory(string? targetDirectory)
    {
        if (string.IsNullOrWhiteSpace(targetDirectory)) return null;
        var root = Path.GetFullPath(AppPaths.DocumentsDirectory());
        var fullTarget = Path.GetFullPath(targetDirectory);
        var parent = Path.GetDirectoryName(fullTarget);
        if (string.Equals(fullTarget, root, StringComparison.OrdinalIgnoreCase) ||
            string.Equals(parent, root, StringComparison.OrdinalIgnoreCase))
            return fullTarget;
        return null;
    }

    public bool NewDocument(string title, string? targetDirectory = null, PaneNode<EditorTabItem>? targetPane = null)
    {
        var path = CreateAndExpandInExplorer(title, targetDirectory);
        if (path is null) return false;
        LoadDocument(path, targetPane);
        Status = "Created " + Path.GetFileName(path);
        return true;
    }

    public DocumentSessionViewModel? GetOrOpenDocument(string path)
    {
        var fullPath = Path.GetFullPath(path);
        lock (_openDocuments)
        {
            if (_openDocuments.TryGetValue(fullPath, out var existing))
                return existing;
        }

        var session = CreateAndRegisterSession();
        if (!session.LoadFromDisk(fullPath))
        {
            session.Dispose();
            Status = "Could not open document.";
            return null;
        }
        lock (_openDocuments) _openDocuments[fullPath] = session;
        return session;
    }

    public bool LoadDocument(string path, PaneNode<EditorTabItem>? targetPane = null)
    {
        var session = GetOrOpenDocument(path);
        if (session is null) return false;
        Workspace.OpenDocument(session, targetPane);
        if (!_suppressPreferenceWrites)
            Preferences.Instance.LastDocumentPath = session.DocumentPath ?? path;
        Status = "Opened " + session.CurrentTitle;
        return true;
    }

    public string? CreateFolder(string? name = null)
    {
        var root = AppPaths.DocumentsDirectory();
        var path = AppPaths.UniqueDirectoryPath(root, string.IsNullOrWhiteSpace(name) ? "Untitled" : name);
        try
        {
            Directory.CreateDirectory(path);
            RefreshExplorer();
            Status = "Created folder " + Path.GetFileName(path);
            return path;
        }
        catch (Exception ex)
        {
            Status = "Could not create folder: " + ex.Message;
            return null;
        }
    }

    public bool RenameDocument(DocumentSessionViewModel doc, string newName)
    {
        if (string.IsNullOrEmpty(doc.DocumentPath)) return false;
        var item = new ExplorerItem
        {
            Path = doc.DocumentPath,
            Name = doc.CurrentTitle,
            IsFolder = false
        };
        return RenameExplorerItem(item, newName) is not null;
    }

    public string? RenameExplorerItem(ExplorerItem item, string newName)
    {
        var sanitized = AppPaths.SanitizeFileName(newName ?? string.Empty);
        if (string.IsNullOrWhiteSpace(newName) || string.Equals(sanitized, item.Name, StringComparison.Ordinal))
            return item.Path;

        try
        {
            string targetPath;
            if (item.IsFolder)
            {
                var root = AppPaths.DocumentsDirectory();
                targetPath = AppPaths.UniqueDirectoryPath(root, sanitized);
                List<KeyValuePair<string, DocumentSessionViewModel>> movedDocs;
                lock (_openDocuments)
                {
                    movedDocs = _openDocuments
                        .Where(kv => kv.Key.StartsWith(item.Path + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase))
                        .ToList();
                }
                foreach (var (_, doc) in movedDocs)
                    if (doc.HasUnsavedChanges) doc.SaveSync();
                Directory.Move(item.Path, targetPath);
                foreach (var (oldPath, doc) in movedDocs)
                {
                    var relative = Path.GetRelativePath(item.Path, oldPath);
                    var newDocPath = Path.Combine(targetPath, relative);
                    lock (_openDocuments) _openDocuments.Remove(oldPath);
                    if (File.Exists(newDocPath))
                    {
                        doc.LoadFromDisk(newDocPath);
                        lock (_openDocuments) _openDocuments[Path.GetFullPath(newDocPath)] = doc;
                    }
                    else
                    {
                        foreach (var pane in Workspace.Tree.AllPanes().ToList())
                            foreach (var tab in pane.Tabs.Where(t => ReferenceEquals(t.Document, doc)).ToList())
                                Workspace.CloseTab(pane, tab);
                    }
                }
                if (!_suppressPreferenceWrites && Preferences.Instance.LastDocumentPath is { } lp
                    && lp.StartsWith(item.Path + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase))
                {
                    var relLast = Path.GetRelativePath(item.Path, lp);
                    Preferences.Instance.LastDocumentPath = Path.Combine(targetPath, relLast);
                }
            }
            else
            {
                var parent = Path.GetDirectoryName(item.Path) ?? AppPaths.DocumentsDirectory();
                targetPath = AppPaths.UniqueDocumentPath(parent, sanitized);
                var oldFull = Path.GetFullPath(item.Path);
                DocumentSessionViewModel? openDoc;
                lock (_openDocuments) _openDocuments.TryGetValue(oldFull, out openDoc);
                if (openDoc is not null && openDoc.HasUnsavedChanges)
                    openDoc.SaveSync();
                File.Move(item.Path, targetPath);
                if (openDoc is not null)
                {
                    lock (_openDocuments) _openDocuments.Remove(oldFull);
                    openDoc.LoadFromDisk(targetPath);
                    lock (_openDocuments) _openDocuments[Path.GetFullPath(targetPath)] = openDoc;
                }
                if (!_suppressPreferenceWrites
                    && string.Equals(Preferences.Instance.LastDocumentPath, oldFull, StringComparison.OrdinalIgnoreCase))
                    Preferences.Instance.LastDocumentPath = Path.GetFullPath(targetPath);
            }

            RefreshDocuments();
            SyncSearchIndex();
            Status = "Renamed to " + (item.IsFolder ? Path.GetFileName(targetPath) : Path.GetFileNameWithoutExtension(targetPath));
            return targetPath;
        }
        catch (Exception ex)
        {
            Status = "Rename failed: " + ex.Message;
            return null;
        }
    }

    public bool DuplicateExplorerFile(ExplorerItem item)
    {
        if (item.IsFolder || !File.Exists(item.Path)) return false;
        try
        {
            var parent = Path.GetDirectoryName(item.Path) ?? AppPaths.DocumentsDirectory();
            var target = AppPaths.UniqueDocumentPath(parent, item.Name + " Copy");
            File.Copy(item.Path, target);
            RefreshDocuments();
            SyncSearchIndex();
            Status = "Copied " + Path.GetFileNameWithoutExtension(target);
            return true;
        }
        catch (Exception ex)
        {
            Status = "Copy failed: " + ex.Message;
            return false;
        }
    }

    public bool DeleteExplorerItem(ExplorerItem item)
    {
        try
        {
            if (item.IsFolder)
            {
                if (Directory.Exists(item.Path) && !Gpu.Win32.MoveToRecycleBin(item.Path))
                {
                    Status = "Delete cancelled or failed";
                    return false;
                }
                Status = "Moved folder to Recycle Bin: " + item.Name;
            }
            else
            {
                if (File.Exists(item.Path) && !Gpu.Win32.MoveToRecycleBin(item.Path))
                {
                    Status = "Delete cancelled or failed";
                    return false;
                }
                Status = "Moved to Recycle Bin: " + item.Name;
            }

            RefreshDocuments();
            SyncSearchIndex();

            // Close any tabs whose underlying file no longer exists.
            foreach (var pane in Workspace.Tree.AllPanes().ToList())
            {
                foreach (var tab in pane.Tabs.ToList())
                {
                    if (tab.Document.DocumentPath is { } p && !File.Exists(p))
                        Workspace.CloseTab(pane, tab);
                }
            }
            return true;
        }
        catch (Exception ex)
        {
            Status = "Delete failed: " + ex.Message;
            return false;
        }
    }

    private void IndexDocument(DocumentSessionViewModel session)
    {
        var path = session.DocumentPath;
        if (path is null) return;
        var snapshot = new List<(string Id, string Text)>(session.Blocks.Count);
        for (var i = 0; i < session.Blocks.Count; i++)
        {
            var b = session.Blocks[i];
            snapshot.Add((b.Id, b.Text));
        }
        var title = session.CurrentTitle;
        _ = Task.Run(() =>
        {
            try
            {
                lock (_lifecycleGate)
                {
                    if (!_disposed)
                        _search.UpsertDocumentBlocks(path, title, snapshot);
                }
            }
            catch (Exception ex) { Diagnostics.Error("IndexDocument failed: " + ex.Message); }
        });
    }

    private void IndexSingleBlock(DocumentSessionViewModel session, string blockId, string text)
    {
        var path = session.DocumentPath;
        if (path is null) return;
        var title = session.CurrentTitle;
        _ = Task.Run(() =>
        {
            try
            {
                lock (_lifecycleGate)
                {
                    if (!_disposed)
                        _search.UpsertBlock(path, title, blockId, text);
                }
            }
            catch (Exception ex) { Diagnostics.Error("IndexSingleBlock failed: " + ex.Message); }
        });
    }

    public void Save(bool auto = false) => ActiveDocument?.Save(auto);

    public void SaveAll()
    {
        foreach (var doc in SnapshotOpenDocuments())
            if (doc.HasUnsavedChanges) doc.SaveSync();
    }

    public void Search(string text)
    {
        SearchResults.Clear();
        foreach (var result in _search.Search(text).Results) SearchResults.Add(result);
        Status = $"{SearchResults.Count} results";
    }

    public void SyncSearchIndex()
    {
        _search.SyncIncremental();
        foreach (var doc in SnapshotOpenDocuments())
            IndexDocument(doc);
    }

    private void StartVaultWatcher()
    {
        try
        {
            var root = AppPaths.DocumentsDirectory();
            Directory.CreateDirectory(root);
            _watcherDebounceTimer = new System.Timers.Timer(150) { AutoReset = false };
            _watcherDebounceTimer.Elapsed += (_, _) =>
            {
                if (_disposed) return;
                _uiDispatch?.Invoke(() =>
                {
                    if (!_disposed) RefreshDocuments();
                });
            };

            var watcher = new FileSystemWatcher(root)
            {
                IncludeSubdirectories = true,
                NotifyFilter = NotifyFilters.FileName | NotifyFilters.DirectoryName | NotifyFilters.LastWrite
            };
            void ScheduleRefresh()
            {
                if (_disposed) return;
                lock (_lifecycleGate)
                {
                    if (_disposed) return;
                    _watcherDebounceTimer?.Stop();
                    _watcherDebounceTimer?.Start();
                }
            }
            void ReloadIfOpen(string filePath)
            {
                if (_disposed || !filePath.EndsWith(".templnote", StringComparison.OrdinalIgnoreCase)) return;
                _uiDispatch?.Invoke(() =>
                {
                    if (_disposed) return;
                    DocumentSessionViewModel? openDoc;
                    lock (_openDocuments)
                        _openDocuments.TryGetValue(Path.GetFullPath(filePath), out openDoc);
                    if (openDoc is not null && !openDoc.HasUnsavedChanges)
                        openDoc.LoadFromDisk(filePath);
                });
            }
            watcher.Created += (_, e) => { ScheduleRefresh(); ReloadIfOpen(e.FullPath); };
            watcher.Deleted += (_, _) => ScheduleRefresh();
            watcher.Renamed += (_, e) => { ScheduleRefresh(); ReloadIfOpen(e.FullPath); };
            watcher.Changed += (_, e) => ReloadIfOpen(e.FullPath);
            watcher.EnableRaisingEvents = true;
            _vaultWatcher = watcher;
        }
        catch (Exception ex)
        {
            Diagnostics.Error("Vault watcher failed: " + ex.Message);
        }
    }

    private void HandleExternalDocumentChange(string path, string op)
    {
        if (_disposed) return;
        RefreshDocuments();
        var full = Path.GetFullPath(path);
        DocumentSessionViewModel? openDoc;
        lock (_openDocuments)
            _openDocuments.TryGetValue(full, out openDoc);
        if (openDoc is not null)
        {
            IReadOnlyList<(string Id, string Text)>? before = null;
            if (Preferences.Instance.TypewriterAiEdits && op is "import_markdown" or "patch_markdown" or "apply")
                before = openDoc.Blocks.Select(b => (b.Id, b.Text)).ToList();
            openDoc.LoadFromDisk(full);
            if (before is not null)
                DocumentTypewriterRequested?.Invoke(openDoc, before);
        }
        else if (op == "create_open")
        {
            LoadDocument(full);
            if (Preferences.Instance.TypewriterAiEdits && _activeDocument is { } createdDoc)
                DocumentTypewriterRequested?.Invoke(createdDoc, Array.Empty<(string, string)>());
        }
        StatusNotification = $"AI updated {Path.GetFileName(path)} ({op})";
    }

    public void Dispose()
    {
        lock (_lifecycleGate)
        {
            _disposed = true;
            _disposeCts.Cancel();
            _disposeCts.Dispose();
            Preferences.Instance.Changed -= OnPreferencesChanged;
            Workspace.ActiveContextChanged -= OnWorkspaceActiveContextChanged;
            Workspace.TabDocumentClosed -= OnTabDocumentClosed;
            if (_activeDocument is not null)
                _activeDocument.PropertyChanged -= OnActiveDocumentPropertyChanged;
            _sync.RemoteOpsMerged -= OnRemoteOpsMerged;
            DocumentSessionViewModel[] snapshot;
            lock (_openDocuments)
            {
                snapshot = _openDocuments.Values.ToArray();
                _openDocuments.Clear();
            }
            foreach (var doc in snapshot) doc.Dispose();
            _control?.Dispose();
            _vaultWatcher?.Dispose();
            _watcherDebounceTimer?.Dispose();
            Harness.Dispose();
            _sync.Dispose();
            _search.Dispose();
            _controlHost?.Dispose();
        }
    }
}
