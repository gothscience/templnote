using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Text.Json.Nodes;
using Templnote.Core;
using Templnote.Engine;
using Templnote.Plugins;
using Templnote.Store;
using Templnote.Sync;
using HtmlToMarkdownConverter = Templnote.Core.HtmlToMarkdown;

namespace Templnote.App.ViewModels;

public sealed class MainViewModel : BaseViewModel, IDisposable
{
    private EditorHost? _controlHost;
    private readonly PluginManager _plugins;
    private readonly SearchIndex _search;
    private readonly GridService _grids;
    private ControlServer? _control;
    public GridService Grids => _grids;
    public int GridVersion { get; private set; }
    public event Action? GridChanged;
    public void NotifyGridChanged()
    {
        GridVersion++;
        GridChanged?.Invoke();
    }
    private readonly SyncManager _sync;
    private string? _pendingExpandedPath;
    private FileSystemWatcher? _vaultWatcher;
    private System.Timers.Timer? _watcherDebounceTimer;
    private readonly object _indexDebounceGate = new();
    private readonly Dictionary<(string Path, string BlockId), (string Title, string Text)> _pendingBlockIndex = new();
    private System.Threading.Timer? _indexDebounceTimer;
    private int _searchSyncRunning;
    private const int BlockIndexDebounceMs = 400;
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
    // ---- Named versions & diff ----

    public bool CreateNamedVersion(string label)
    {
        var path = _activeDocument?.DocumentPath;
        if (string.IsNullOrEmpty(path)) { StatusNotification = "No active document"; return false; }
        using var store = new Templnote.Store.DocumentStore();
        var result = store.CreateNamedVersion(path, string.IsNullOrWhiteSpace(label) ? "Untitled version" : label.Trim());
        StatusNotification = result.Ok ? $"Saved version '{result.Value.Label}'" : "Could not save version: " + result.Error;
        return result.Ok;
    }

    public bool RenameSnapshotVersion(string snapshotId, string label)
    {
        var path = _activeDocument?.DocumentPath;
        if (string.IsNullOrEmpty(path)) return false;
        using var store = new Templnote.Store.DocumentStore();
        return store.SetSnapshotLabel(path, snapshotId, label);
    }

    public List<Templnote.Core.DiffLine> GetVersionDiff(string snapshotId)
    {
        var path = _activeDocument?.DocumentPath;
        if (string.IsNullOrEmpty(path) || _activeDocument is null) return new List<Templnote.Core.DiffLine>();
        using var store = new Templnote.Store.DocumentStore();
        var snapshot = store.SnapshotDocument(path, snapshotId);
        if (!snapshot.Ok) return new List<Templnote.Core.DiffLine>();
        var currentJson = _activeDocument.Host.Session.ToJson();
        return Templnote.Core.DocumentDiff.Diff(
            Json.Get(snapshot.Value, "blocks") as JsonArray,
            Json.Get(currentJson, "blocks") as JsonArray);
    }

    // ---- Trash ----

    public bool RestoreTrashEntry(string trashId)
    {
        if (!Templnote.Core.TrashStore.Restore(trashId))
        {
            StatusNotification = "Could not restore item";
            return false;
        }
        RefreshDocuments();
        SyncSearchIndex();
        _grids.SyncVaultGrids();
        NotifyGridChanged();
        StatusNotification = "Restored";
        return true;
    }

    public bool DeleteTrashPermanently(string trashId)
    {
        var ok = Templnote.Core.TrashStore.DeletePermanently(trashId);
        if (ok) RefreshDocuments();
        return ok;
    }

    // ---- Export ----

    private HtmlExporter.GridTableResolver GridTableForExport => gridId =>
    {
        var query = _grids.QueryGrid(gridId);
        if (query is null) return null;
        var props = query.Schema.Properties.ToList();
        var headers = props.Select(p => p.Name).ToList();
        var rows = query.Rows.Select(r => (IReadOnlyList<string>)props
            .Select(p => FlattenExportValue(r.Values.TryGetValue(p.Id, out var v) ? v : string.Empty))
            .ToList()).ToList();
        return (headers, rows.Select(r => r.ToList()).ToList());
    };

    private static string FlattenExportValue(string value)
    {
        if (value.StartsWith("[", StringComparison.Ordinal))
        {
            try
            {
                if (JsonNode.Parse(value) is JsonArray arr)
                    return string.Join(", ", arr.Select(n => Json.Str(n)));
            }
            catch { /* keep raw */ }
        }
        return value;
    }

    public bool ExportActiveDocument(string format)
    {
        var doc = _activeDocument;
        if (doc?.DocumentPath is null) { StatusNotification = "No active document to export"; return false; }
        if (format == "csv")
        {
            var gid = doc.Host.Session.Document.GridId;
            if (string.IsNullOrEmpty(gid)) { StatusNotification = "CSV export is available for grids"; return false; }
            return ExportGridCsv(gid);
        }

        var docJson = doc.Host.Session.ToJson();
        var title = doc.CurrentTitle;
        var docDir = Path.GetDirectoryName(doc.DocumentPath);
        var (ext, filter) = format switch
        {
            "pdf" => ("pdf", "PDF files (*.pdf)\0*.pdf\0All files (*.*)\0*.*\0\0"),
            "docx" => ("docx", "Word documents (*.docx)\0*.docx\0All files (*.*)\0*.*\0\0"),
            _ => ("html", "HTML files (*.html)\0*.html\0All files (*.*)\0*.*\0\0")
        };
        var dest = Gpu.Win32.PickSaveFile(IntPtr.Zero,
            AppPaths.SanitizeFileName(title) + "." + ext, filter, ext);
        if (string.IsNullOrEmpty(dest)) return false;
        try
        {
            byte[] bytes = format switch
            {
                "pdf" => PdfExporter.ToPdf(docJson, title, GridTableForExport),
                "docx" => DocxExporter.ToDocx(docJson, title, docDir, GridTableForExport),
                _ => System.Text.Encoding.UTF8.GetBytes(HtmlExporter.ToHtml(docJson, title, docDir, GridTableForExport))
            };
            File.WriteAllBytes(dest, bytes);
            StatusNotification = $"Exported {Path.GetFileName(dest)}";
            return true;
        }
        catch (Exception ex)
        {
            StatusNotification = "Export failed: " + ex.Message;
            return false;
        }
    }

    public bool ExportGridCsv(string gridIdOrFolder)
    {
        var query = _grids.QueryGrid(gridIdOrFolder);
        if (query is null) { StatusNotification = "Grid not found"; return false; }
        var props = query.Schema.Properties.Where(p => p.Type != GridPropertyType.Title).ToList();
        var headers = new List<string> { "Name" };
        headers.AddRange(props.Select(p => p.Name));
        var rows = query.Rows.Select(r =>
        {
            var row = new List<string> { r.Title };
            row.AddRange(props.Select(p => FlattenExportValue(
                r.Values.TryGetValue(p.Id, out var v) ? v : string.Empty)));
            return (IReadOnlyList<string>)row;
        }).ToList();
        var dest = Gpu.Win32.PickSaveFile(IntPtr.Zero,
            AppPaths.SanitizeFileName(query.Schema.Title) + ".csv",
            "CSV files (*.csv)\0*.csv\0All files (*.*)\0*.*\0\0", "csv");
        if (string.IsNullOrEmpty(dest)) return false;
        try
        {
            File.WriteAllText(dest, CsvIO.ToCsv(headers, rows), new System.Text.UTF8Encoding(true));
            StatusNotification = $"Exported {Path.GetFileName(dest)}";
            return true;
        }
        catch (Exception ex)
        {
            StatusNotification = "CSV export failed: " + ex.Message;
            return false;
        }
    }

    // ---- Import ----

    public bool ImportNotionZip()
    {
        var path = Gpu.Win32.PickSingleFile(IntPtr.Zero, "Notion export (.zip)",
            "Zip files (*.zip)\0*.zip\0All files (*.*)\0*.*\0\0");
        if (string.IsNullOrEmpty(path)) return false;
        try
        {
            using var fs = File.OpenRead(path);
            return ImportVaultResult(NotionImporter.ImportZip(fs), "Notion Import");
        }
        catch (Exception ex) { StatusNotification = "Notion import failed: " + ex.Message; return false; }
    }

    public bool ImportEnex()
    {
        var path = Gpu.Win32.PickSingleFile(IntPtr.Zero, "Evernote export (.enex)",
            "Evernote files (*.enex)\0*.enex\0All files (*.*)\0*.*\0\0");
        if (string.IsNullOrEmpty(path)) return false;
        try
        {
            using var fs = File.OpenRead(path);
            return ImportVaultResult(EvernoteImporter.ImportEnex(fs), "Evernote Import");
        }
        catch (Exception ex) { StatusNotification = "Evernote import failed: " + ex.Message; return false; }
    }

    public bool ImportObsidianVault()
    {
        var folder = Gpu.Win32.PickFolder(IntPtr.Zero);
        if (string.IsNullOrEmpty(folder)) return false;
        try
        {
            var name = Path.GetFileName(folder.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar));
            return ImportVaultResult(ObsidianImporter.ImportFolder(folder),
                string.IsNullOrEmpty(name) ? "Obsidian Import" : name);
        }
        catch (Exception ex) { StatusNotification = "Obsidian import failed: " + ex.Message; return false; }
    }

    public bool ImportCsvFile()
    {
        var path = Gpu.Win32.PickSingleFile(IntPtr.Zero, "CSV spreadsheet",
            "CSV files (*.csv)\0*.csv\0All files (*.*)\0*.*\0\0");
        if (string.IsNullOrEmpty(path)) return false;
        try
        {
            return ImportCsvGrid(Path.GetFileNameWithoutExtension(path), File.ReadAllText(path));
        }
        catch (Exception ex) { StatusNotification = "CSV import failed: " + ex.Message; return false; }
    }

    private bool ImportVaultResult(VaultImportResult result, string baseFolderName)
    {
        var root = AppPaths.DocumentsDirectory();
        var baseDir = Path.Combine(root, AppPaths.SanitizeFileName(baseFolderName));
        Directory.CreateDirectory(baseDir);
        var count = 0;
        foreach (var page in result.Pages)
        {
            var docJson = MarkdownParser.Parse(page.Markdown);
            var relDir = Path.GetDirectoryName(page.RelativePath.Replace('/', Path.DirectorySeparatorChar)) ?? string.Empty;
            var dir = relDir.Length > 0 ? Path.Combine(baseDir, relDir) : baseDir;
            Directory.CreateDirectory(dir);
            var filePath = AppPaths.UniqueDocumentPath(dir, Path.GetFileName(page.RelativePath));
            File.WriteAllText(filePath, docJson.ToJsonString(new System.Text.Json.JsonSerializerOptions { WriteIndented = true }));
            foreach (var (assetRel, bytes) in page.Assets)
            {
                var assetPath = Path.Combine(baseDir, assetRel.Replace('/', Path.DirectorySeparatorChar));
                Directory.CreateDirectory(Path.GetDirectoryName(assetPath) ?? baseDir);
                if (!File.Exists(assetPath)) File.WriteAllBytes(assetPath, bytes);
            }
            ++count;
        }
        foreach (var csv in result.CsvGrids)
            ImportCsvGrid(csv.Name, csv.CsvText, baseDir);

        RefreshDocuments();
        RefreshExplorer();
        SyncSearchIndex();
        NotifyGridChanged();
        StatusNotification = $"Imported {count} page{(count == 1 ? string.Empty : "s")}";
        return count > 0;
    }

    public bool ImportCsvGrid(string name, string csvText, string? parentDir = null)
    {
        var (headers, rows) = CsvIO.Parse(csvText);
        if (headers.Count == 0) { StatusNotification = "CSV has no header row"; return false; }
        var titleIndex = CsvIO.InferTitleIndex(headers);
        var schema = GridSchema.CreateEmpty(string.IsNullOrWhiteSpace(name) ? "Imported" : name.Trim());
        var propByColumn = new Dictionary<int, (string Id, GridPropertyType Type)>();
        for (var c = 0; c < headers.Count; ++c)
        {
            if (c == titleIndex) continue;
            var values = rows.Select(r => c < r.Count ? r[c] : string.Empty).ToList();
            var typeName = CsvIO.InferTypeName(values);
            var propType = typeName switch
            {
                "Number" => GridPropertyType.Number,
                "Date" => GridPropertyType.Date,
                "Checkbox" => GridPropertyType.Checkbox,
                _ => GridPropertyType.Text
            };
            var baseId = SlugifyPropId(headers[c]);
            var propId = baseId;
            var suffix = 2;
            while (schema.Properties.Any(p => p.Id == propId)) propId = baseId + "_" + suffix++;
            var propName = string.IsNullOrWhiteSpace(headers[c]) ? $"Column {c + 1}" : headers[c].Trim();
            schema.Properties.Add(new GridPropertyDefinition(propId, propName, propType));
            propByColumn[c] = (propId, propType);
        }
        schema.Views[0] = schema.Views[0] with
        {
            VisiblePropertyIds = schema.Properties.Select(p => p.Id).ToList()
        };

        var folder = AppPaths.UniqueDirectoryPath(parentDir ?? AppPaths.DocumentsDirectory(), name);
        Directory.CreateDirectory(folder);
        _grids.SaveSchema(folder, schema);
        for (var r = 0; r < rows.Count; ++r)
        {
            var row = rows[r];
            var title = titleIndex < row.Count && row[titleIndex].Trim().Length > 0
                ? row[titleIndex].Trim()
                : $"Row {r + 1}";
            var props = new Dictionary<string, string>();
            foreach (var (col, (propId, propType)) in propByColumn)
            {
                var value = col < row.Count ? row[col] : string.Empty;
                if (propType == GridPropertyType.Checkbox)
                    value = string.Equals(value, "true", StringComparison.OrdinalIgnoreCase) ? "true" : "false";
                if (value.Length > 0) props[propId] = value;
            }
            _grids.CreateRow(schema.Id, title, props);
        }
        RefreshDocuments();
        RefreshExplorer();
        NotifyGridChanged();
        StatusNotification = $"Imported grid '{schema.Title}' ({rows.Count} rows)";
        return true;
    }

    private static string SlugifyPropId(string header)
    {
        var sb = new System.Text.StringBuilder();
        foreach (var ch in header.Trim().ToLowerInvariant())
        {
            if (char.IsLetterOrDigit(ch)) sb.Append(ch);
            else if (sb.Length > 0 && sb[^1] != '_') sb.Append('_');
        }
        var id = sb.ToString().Trim('_');
        return id.Length > 0 ? id : "column";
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
        _grids = new GridService(AppPaths.DocumentsDirectory(), _search.Database);
        _ = Task.Run(() => _grids.SyncVaultGrids());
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
                    host.AutoCommit = false;
                    var control = new ControlServer(host, AppPaths.ConfigDirectory(), _grids);
                    control.BackgroundDocumentChanged += (path, op) =>
                    {
                        if (_uiDispatch is not null)
                            _uiDispatch(() => HandleExternalDocumentChange(path, op));
                        else
                            HandleExternalDocumentChange(path, op);
                    };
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
            .Where(i => i.IsExpanded)
            .Select(i => i.Path)
            .ToHashSet(StringComparer.OrdinalIgnoreCase);
        var knownContainers = ExplorerItems
            .Where(i => i.Children.Count > 0)
            .Select(i => i.Path)
            .ToHashSet(StringComparer.OrdinalIgnoreCase);
        if (!string.IsNullOrEmpty(_pendingExpandedPath))
        {
            expanded.Add(_pendingExpandedPath);
            _pendingExpandedPath = null;
        }

        ExplorerItems.Clear();
        var root = AppPaths.DocumentsDirectory();
        var grids = _grids.ListGrids();
        var gridByReference = new Dictionary<string, IndexedGridRecord>(StringComparer.OrdinalIgnoreCase);
        foreach (var grid in grids)
        {
            var page = GridService.ResolveGridPagePath(grid.FolderPath);
            if (page is not null) gridByReference[Path.GetFullPath(page)] = grid;
            gridByReference[Path.GetFullPath(grid.FolderPath)] = grid;
        }

        var linkedGridIds = new HashSet<string>(StringComparer.Ordinal);
        var linkedByDocument = new Dictionary<string, List<IndexedGridRecord>>(StringComparer.OrdinalIgnoreCase);
        foreach (var documentPath in Directory.EnumerateFiles(root, "*.templnote", SearchOption.AllDirectories))
        {
            if (!TryReadDocument(documentPath, out var document)) continue;
            var references = new HashSet<string>(StringComparer.Ordinal);
            foreach (var block in document.Blocks)
            {
                if (block.Type == BlockType.GridView)
                {
                    var gridId = MetadataString(block, "gridId");
                    if (gridId.Length == 0) gridId = MetadataString(block, "databaseId");
                    if (gridId.Length > 0) references.Add(gridId);
                }
                if (block.Type == BlockType.PageLink)
                {
                    var pagePath = MetadataString(block, "pagePath");
                    var linkedPath = ResolveMentionedPath(documentPath, pagePath, root);
                    if (linkedPath is not null && gridByReference.TryGetValue(linkedPath, out var linkedGrid))
                        references.Add(linkedGrid.Schema.Id);
                }
            }

            var matches = grids.Where(g => references.Contains(g.Schema.Id)
                && !string.Equals(Path.GetFullPath(documentPath),
                    GridService.ResolveGridPagePath(g.FolderPath), StringComparison.OrdinalIgnoreCase)).ToList();
            if (matches.Count == 0) continue;
            linkedByDocument[Path.GetFullPath(documentPath)] = matches;
            foreach (var match in matches) linkedGridIds.Add(match.Schema.Id);
        }
        // The editor may contain unsaved grid/page-link blocks. The disk scan above
        // cannot see those yet, so merge references from open editor sessions too.
        var gridsById = grids.ToDictionary(g => g.Schema.Id, StringComparer.Ordinal);
        List<KeyValuePair<string, DocumentSessionViewModel>> openSessions;
        lock (_openDocuments) openSessions = _openDocuments.ToList();
        foreach (var (documentPath, session) in openSessions)
        {
            var refs = new HashSet<string>(StringComparer.Ordinal);
            foreach (var block in session.Blocks)
            {
                if (string.Equals(block.Type, "gridView", StringComparison.OrdinalIgnoreCase)
                    && block.GridId.Length > 0)
                    refs.Add(block.GridId);
                if (string.Equals(block.Type, "pageLink", StringComparison.OrdinalIgnoreCase))
                {
                    var linkedPath = ResolveMentionedPath(documentPath, block.PageLinkPath, root);
                    if (linkedPath is not null && gridByReference.TryGetValue(linkedPath, out var linkedGrid))
                        refs.Add(linkedGrid.Schema.Id);
                }
            }

            var matches = refs
                .Where(gridsById.ContainsKey)
                .Select(id => gridsById[id])
                .Where(g => !string.Equals(Path.GetFullPath(documentPath),
                    GridService.ResolveGridPagePath(g.FolderPath), StringComparison.OrdinalIgnoreCase))
                .ToList();
            if (matches.Count == 0) continue;
            linkedByDocument[Path.GetFullPath(documentPath)] = matches;
            foreach (var match in matches) linkedGridIds.Add(match.Schema.Id);
        }

        foreach (var dir in Directory.EnumerateDirectories(root).OrderBy(d => Path.GetFileName(d), StringComparer.OrdinalIgnoreCase))
        {
            var name = Path.GetFileName(dir);
            if (name.StartsWith(".", StringComparison.Ordinal)) continue;

            if (GridService.HasGridManifest(dir))
            {
                var gridRec = _grids.GetGrid(dir);
                if (gridRec is not null && linkedGridIds.Contains(gridRec.Schema.Id)) continue;
                var gridPagePath = GridService.ResolveGridPagePath(dir);
                var displayPath = gridPagePath ?? dir;
                var displayName = gridRec?.Schema.Title ?? name;
                ExplorerItems.Add(new ExplorerItem
                {
                    Path = displayPath,
                    Name = displayName,
                    IsFolder = false,
                    IsGrid = true
                });
                continue;
            }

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
                folder.Children.Add(CreateExplorerDocumentItem(file, dir, linkedByDocument, expanded, knownContainers));
            }

            ExplorerItems.Add(folder);
        }

        foreach (var file in Directory.EnumerateFiles(root, "*.templnote", SearchOption.TopDirectoryOnly)
                     .OrderBy(f => Path.GetFileNameWithoutExtension(f), StringComparer.OrdinalIgnoreCase))
        {
            ExplorerItems.Add(CreateExplorerDocumentItem(file, root, linkedByDocument, expanded, knownContainers));
        }
    }

    private static ExplorerItem CreateExplorerDocumentItem(
        string path,
        string parentPath,
        IReadOnlyDictionary<string, List<IndexedGridRecord>> linkedByDocument,
        HashSet<string> expanded,
        HashSet<string> knownContainers)
    {
        var fullPath = Path.GetFullPath(path);
        var item = new ExplorerItem
        {
            Path = fullPath,
            Name = Path.GetFileNameWithoutExtension(path),
            IsFolder = false,
            ParentFolderPath = parentPath
        };
        if (linkedByDocument.TryGetValue(fullPath, out var grids))
        {
            foreach (var grid in grids)
            {
                var gridPage = GridService.ResolveGridPagePath(grid.FolderPath);
                if (gridPage is null) continue;
                item.Children.Add(new ExplorerItem
                {
                    Path = gridPage,
                    Name = grid.Schema.Title,
                    IsFolder = false,
                    IsGrid = true,
                    ParentFolderPath = parentPath
                });
            }
            item.IsExpanded = item.Children.Count > 0
                && (!knownContainers.Contains(fullPath) || expanded.Contains(fullPath));
        }
        return item;
    }

    private static string MetadataString(Block block, string key)
        => block.Metadata.TryGetValue(key, out var value)
            ? Json.Str(Json.FromVariant(value))
            : string.Empty;

    private static string? ResolveMentionedPath(string sourcePath, string mention, string root)
    {
        if (string.IsNullOrWhiteSpace(mention)) return null;
        var candidates = Path.IsPathRooted(mention)
            ? new[] { mention }
            : new[] { Path.Combine(Path.GetDirectoryName(sourcePath) ?? root, mention), Path.Combine(root, mention) };
        foreach (var candidate in candidates)
        {
            try
            {
                var full = Path.GetFullPath(candidate);
                if (File.Exists(full) || Directory.Exists(full)) return full;
            }
            catch { }
        }
        return null;
    }

    private static bool TryReadDocument(string path, out Document document)
    {
        document = new Document();
        try { return document.FromUtf8Json(File.ReadAllBytes(path), out _, out _, out _); }
        catch { return false; }
    }

    public sealed record BacklinkInfo(string SourcePath, string SourceTitle, string BlockId, string Snippet);

    /// <summary>Finds blocks in other documents that link to the target: [[wiki-links]]
    /// by title and sub-page blocks whose pagePath resolves to the target file.</summary>
    public List<BacklinkInfo> GetBacklinks(string targetPath)
    {
        var results = new List<BacklinkInfo>();
        if (string.IsNullOrWhiteSpace(targetPath)) return results;
        string root;
        string targetFull;
        try
        {
            root = AppPaths.DocumentsDirectory();
            targetFull = Path.GetFullPath(targetPath);
        }
        catch { return results; }
        var targetTitle = Path.GetFileNameWithoutExtension(targetFull);

        foreach (var path in EnumerateDocumentPaths())
        {
            try
            {
                if (string.Equals(Path.GetFullPath(path), targetFull, StringComparison.OrdinalIgnoreCase)) continue;
            }
            catch { continue; }
            if (!TryReadDocument(path, out var document)) continue;
            foreach (var block in document.Blocks)
            {
                var linked = targetTitle.Length > 0
                             && block.Text.Contains("[[" + targetTitle + "]]", StringComparison.OrdinalIgnoreCase);
                if (!linked && block.Type == BlockType.PageLink)
                {
                    var pagePath = MetadataString(block, "pagePath");
                    var resolved = ResolveMentionedPath(path, pagePath, root);
                    if (resolved is not null
                        && string.Equals(Path.GetFullPath(resolved), targetFull, StringComparison.OrdinalIgnoreCase))
                        linked = true;
                }
                if (!linked) continue;
                var snippet = block.Text.Replace("\r", " ", StringComparison.Ordinal)
                                        .Replace("\n", " ", StringComparison.Ordinal).Trim();
                if (snippet.Length > 90) snippet = snippet[..90] + "…";
                results.Add(new BacklinkInfo(path, Path.GetFileNameWithoutExtension(path), block.Id, snippet));
                if (results.Count >= 100) return results;
            }
        }
        return results;
    }

    public List<BacklinkInfo> GetBacklinksForActive()
        => _activeDocument?.DocumentPath is { } path ? GetBacklinks(path) : new List<BacklinkInfo>();

    /// <summary>(blockId, trimmed text, level) for every heading in the active document.</summary>
    public IReadOnlyList<(string BlockId, string Text, int Level)> GetActiveOutline()
        => _activeDocument?.Blocks
            .Where(b => b.Type == "heading" && !string.IsNullOrWhiteSpace(b.Text))
            .Select(b => (b.Id, b.Text.Trim(), Math.Max(1, b.HeadingLevel)))
            .ToList() ?? new List<(string, string, int)>();

    public void RefreshPlugins()
    {
        Plugins.Clear();
        foreach (var info in _plugins.Plugins) Plugins.Add(info);
    }

    private DocumentSessionViewModel CreateAndRegisterSession()
    {
        var session = new DocumentSessionViewModel(_uiDispatch);
        session.StatusReported += status => Status = status;
        session.DocumentSaved += (_, auto) =>
        {
            if (session.DocumentPath is { } savedPath)
            {
                if (session.IsGridFullPage)
                {
                    var dir = Path.GetDirectoryName(savedPath);
                    if (!string.IsNullOrEmpty(dir))
                        RenameGridAndFolder(dir, session.CurrentTitle);
                }
                else if (!string.IsNullOrEmpty(session.GridId))
                {
                    var h1 = session.Blocks.FirstOrDefault(b => b.Type == "heading" && !string.IsNullOrWhiteSpace(b.Text))?.Text?.Trim();
                    if (!string.IsNullOrEmpty(h1))
                    {
                        var renamedPath = _grids.RenameRowFile(savedPath, h1);
                        if (!string.Equals(renamedPath, savedPath, StringComparison.OrdinalIgnoreCase))
                        {
                            lock (_openDocuments)
                            {
                                _openDocuments.Remove(savedPath);
                                _openDocuments[renamedPath] = session;
                            }
                            session.LoadFromDisk(renamedPath);
                            savedPath = renamedPath;
                        }
                    }
                    _grids.IndexRowFileIfGridRow(savedPath);
                    NotifyGridChanged();
                }
                else
                {
                    _grids.IndexRowFileIfGridRow(savedPath);
                    NotifyGridChanged();
                }
            }
            if (!auto) RefreshDocuments();
        };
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

    public string? RenameGridAndFolder(string gridIdOrFolder, string newTitle)
    {
        var rec = _grids.GetGrid(gridIdOrFolder);
        if (rec is null || string.IsNullOrWhiteSpace(newTitle)) return null;

        var oldFolder = Path.GetFullPath(rec.FolderPath);
        List<KeyValuePair<string, DocumentSessionViewModel>> movedDocs;
        lock (_openDocuments)
        {
            movedDocs = _openDocuments
                .Where(kv => kv.Key.StartsWith(oldFolder + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase))
                .ToList();
        }
        foreach (var (_, doc) in movedDocs)
            if (doc.HasUnsavedChanges) doc.SaveSync();

        if (!_grids.RenameGridFolder(rec.Schema.Id, newTitle, out _, out var newFolder))
            return null;

        if (!string.Equals(oldFolder, newFolder, StringComparison.OrdinalIgnoreCase))
        {
            foreach (var (oldPath, doc) in movedDocs)
            {
                var relative = Path.GetRelativePath(oldFolder, oldPath);
                var newDocPath = Path.Combine(newFolder, relative);
                lock (_openDocuments) _openDocuments.Remove(oldPath);
                if (File.Exists(newDocPath))
                {
                    doc.LoadFromDisk(newDocPath);
                    lock (_openDocuments) _openDocuments[Path.GetFullPath(newDocPath)] = doc;
                }
            }
            if (!_suppressPreferenceWrites && Preferences.Instance.LastDocumentPath is { } lp
                && lp.StartsWith(oldFolder + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase))
            {
                var relLast = Path.GetRelativePath(oldFolder, lp);
                Preferences.Instance.LastDocumentPath = Path.Combine(newFolder, relLast);
            }
        }

        NotifyGridChanged();
        RefreshDocuments();
        SyncSearchIndex();
        return newFolder;
    }

    /// <summary>
    /// Applies a grid-table cell edit to a row document. If the row is open with
    /// unsaved editor changes, those changes are committed first so the table edit
    /// cannot be silently overwritten by the next save.
    /// </summary>
    public bool ApplyGridRowUpdate(string docPath, IReadOnlyDictionary<string, string?> updates)
    {
        var full = Path.GetFullPath(docPath);
        var previous = _grids.GetRowPropertyValues(full, updates.Keys);
        var ok = ApplyGridRowUpdateCore(full, updates);
        if (ok)
        {
            var undoValues = updates.Keys.ToDictionary(
                key => key,
                key => previous.TryGetValue(key, out var value) ? value : null,
                StringComparer.Ordinal);
            PushGridUndo(
                () => ApplyGridRowUpdateCore(full, undoValues),
                () => ApplyGridRowUpdateCore(full, updates));
        }
        return ok;
    }

    private bool ApplyGridRowUpdateCore(string full, IReadOnlyDictionary<string, string?> updates)
    {
        DocumentSessionViewModel? open;
        lock (_openDocuments) _openDocuments.TryGetValue(full, out open);

        if (open is not null && open.HasUnsavedChanges && !open.SaveSync())
        {
            Status = "Could not save the open row before updating it.";
            return false;
        }

        var ok = _grids.UpdateRowProperties(full, updates);
        if (ok && open is not null && File.Exists(full))
            open.LoadFromDisk(full);

        NotifyGridChanged();
        return ok;
    }

    private readonly Stack<(Action Undo, Action Redo)> _gridUndo = new();
    private readonly Stack<(Action Undo, Action Redo)> _gridRedo = new();

    public bool CanUndoGrid => _gridUndo.Count > 0;
    public bool CanRedoGrid => _gridRedo.Count > 0;

    public void PushGridUndo(Action undo, Action redo)
    {
        _gridUndo.Push((undo, redo));
        _gridRedo.Clear();
    }

    public bool UndoGrid()
    {
        if (_gridUndo.Count == 0) return false;
        var entry = _gridUndo.Pop();
        entry.Undo();
        _gridRedo.Push(entry);
        return true;
    }

    public bool RedoGrid()
    {
        if (_gridRedo.Count == 0) return false;
        var entry = _gridRedo.Pop();
        entry.Redo();
        _gridUndo.Push(entry);
        return true;
    }

    public bool DeleteGridRow(string docPath)
    {
        var full = Path.GetFullPath(docPath);
        foreach (var pane in Workspace.Tree.AllPanes().ToList())
        {
            foreach (var tab in pane.Tabs.Where(t => string.Equals(t.Document.DocumentPath, full, StringComparison.OrdinalIgnoreCase)).ToList())
                Workspace.CloseTab(pane, tab);
        }
        lock (_openDocuments) _openDocuments.Remove(full);
        _grids.DeleteRow(full);
        NotifyGridChanged();
        SyncSearchIndex();
        return true;
    }

    public bool RenameGridRow(string docPath, string newTitle)
    {
        var full = Path.GetFullPath(docPath);
        DocumentSessionViewModel? open;
        lock (_openDocuments) _openDocuments.TryGetValue(full, out open);
        if (open is not null && open.HasUnsavedChanges && !open.SaveSync())
            return false;

        var previousTitle = open?.CurrentTitle ?? Path.GetFileNameWithoutExtension(full);
        var renamed = _grids.RenameRowFile(full, newTitle);
        if (string.IsNullOrEmpty(renamed)) return false;
        if (open is not null)
        {
            lock (_openDocuments) _openDocuments.Remove(full);
            open.LoadFromDisk(renamed);
            lock (_openDocuments) _openDocuments[Path.GetFullPath(renamed)] = open;
        }
        var renamedPath = renamed;
        PushGridUndo(
            () => RenameGridRow(renamedPath, previousTitle),
            () => RenameGridRow(full, newTitle));
        NotifyGridChanged();
        SyncSearchIndex();
        return true;
    }

    public bool OpenGridRowInSplit(string docPath)
    {
        var session = GetOrOpenDocument(docPath);
        if (session is null) return false;
        var panes = Workspace.Tree.AllPanes().ToList();
        if (panes.Count > 1)
        {
            var other = panes.FirstOrDefault(p => !ReferenceEquals(p, Workspace.ActivePane)) ?? panes[^1];
            Workspace.OpenDocument(session, other);
        }
        else
        {
            Workspace.SplitPane(Workspace.ActivePane, SplitOrientation.Vertical, session);
        }
        Status = "Opened " + session.CurrentTitle;
        return true;
    }

    public string? CreateFolder(string? name = null, string? targetDirectory = null)
    {
        var root = AppPaths.DocumentsDirectory();
        var parent = ResolveTargetDirectory(targetDirectory) ?? root;
        var path = AppPaths.UniqueDirectoryPath(parent, string.IsNullOrWhiteSpace(name) ? "Untitled" : name);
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
            if (item.IsGrid)
            {
                var gridFolder = File.Exists(item.Path) ? (Path.GetDirectoryName(item.Path) ?? item.Path) : item.Path;
                var newFolder = RenameGridAndFolder(gridFolder, newName);
                if (newFolder is null) return item.Path;
                var gridPage = GridService.ResolveGridPagePath(newFolder);
                if (gridPage is not null)
                {
                    var doc = GetOrOpenDocument(gridPage);
                    var h1 = doc?.Blocks.FirstOrDefault(b => b.Type == "heading");
                    if (doc is not null && h1 is not null)
                    {
                        doc.SetBlockText(h1, newName.Trim());
                        doc.SaveSync();
                    }
                    return gridPage;
                }
                return newFolder;
            }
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

            _pendingExpandedPath = item.IsExpanded ? targetPath : null;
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
            if (item.IsGrid)
            {
                var gridFolder = File.Exists(item.Path) ? (Path.GetDirectoryName(item.Path) ?? item.Path) : item.Path;
                if (!Directory.Exists(gridFolder))
                {
                    Status = "Item no longer exists: " + item.Name;
                    return false;
                }
                if (TrashStore.Stage(gridFolder) is null)
                {
                    Status = "Delete failed";
                    return false;
                }
                _grids.DeleteGridByFolder(gridFolder);
                NotifyGridChanged();
                Status = "Moved grid to trash: " + item.Name;
            }
            else if (item.IsFolder)
            {
                if (!Directory.Exists(item.Path))
                {
                    Status = "Item no longer exists: " + item.Name;
                    return false;
                }
                if (TrashStore.Stage(item.Path) is null)
                {
                    Status = "Delete failed";
                    return false;
                }
                Status = "Moved folder to trash: " + item.Name;
            }
            else
            {
                if (!File.Exists(item.Path))
                {
                    Status = "Item no longer exists: " + item.Name;
                    return false;
                }
                if (TrashStore.Stage(item.Path) is null)
                {
                    Status = "Delete failed";
                    return false;
                }
                Status = "Moved to trash: " + item.Name;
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
        // Typing fires this on every keystroke. Coalesce per block and flush on a
        // short trailing timer so we do not run a SQLite delete/insert per key.
        lock (_indexDebounceGate)
        {
            _pendingBlockIndex[(path, blockId)] = (title, text);
            _indexDebounceTimer ??= new System.Threading.Timer(
                _ => FlushPendingBlockIndex(), null, Timeout.Infinite, Timeout.Infinite);
            _indexDebounceTimer.Change(BlockIndexDebounceMs, Timeout.Infinite);
        }
    }

    private void FlushPendingBlockIndex()
    {
        List<((string Path, string BlockId) Key, string Title, string Text)> batch;
        lock (_indexDebounceGate)
        {
            if (_pendingBlockIndex.Count == 0) return;
            batch = _pendingBlockIndex.Select(kv => (kv.Key, kv.Value.Title, kv.Value.Text)).ToList();
            _pendingBlockIndex.Clear();
        }
        _ = Task.Run(() =>
        {
            try
            {
                lock (_lifecycleGate)
                {
                    if (_disposed) return;
                    foreach (var item in batch)
                        _search.UpsertBlock(item.Key.Path, item.Title, item.Key.BlockId, item.Text);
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
        // The vault walk + SQLite reads are expensive; never run them on the
        // render thread (global search used to trigger this inline).
        if (Interlocked.Exchange(ref _searchSyncRunning, 1) == 0)
        {
            _ = Task.Run(() =>
            {
                try
                {
                    lock (_lifecycleGate)
                    {
                        if (!_disposed) _search.SyncIncremental();
                    }
                }
                catch (Exception ex) { Diagnostics.Error("Search sync failed: " + ex.Message); }
                finally { Interlocked.Exchange(ref _searchSyncRunning, 0); }
            });
        }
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
            void RunOnUi(Action action)
            {
                if (_disposed) return;
                if (_uiDispatch is not null) _uiDispatch(action);
                else action();
            }

            void SyncGridFile(string filePath, string? oldFilePath = null)
            {
                if (_disposed) return;
                var name = Path.GetFileName(filePath);
                if (name.EndsWith(".tmp", StringComparison.OrdinalIgnoreCase) ||
                    name.EndsWith(".bak", StringComparison.OrdinalIgnoreCase))
                    return;

                var dir = Path.GetDirectoryName(filePath);
                if (string.IsNullOrEmpty(dir)) return;

                var isManifest = string.Equals(name, GridService.ManifestFileName, StringComparison.OrdinalIgnoreCase)
                    || string.Equals(name, GridService.LegacyManifestFileName, StringComparison.OrdinalIgnoreCase);
                var isRowPage = name.EndsWith(".templnote", StringComparison.OrdinalIgnoreCase)
                    && GridService.HasGridManifest(dir);
                if (!isManifest && !isRowPage) return;

                RunOnUi(() =>
                {
                    if (_disposed) return;
                    if (isManifest)
                        _grids.ReloadSchema(dir);
                    else if (oldFilePath is not null)
                        _grids.HandleExternalRowRename(oldFilePath, filePath);
                    else
                        _grids.IndexRowFileIfGridRow(filePath);
                    NotifyGridChanged();
                });
            }

            void SyncGridDeletion(string filePath)
            {
                if (_disposed) return;
                var name = Path.GetFileName(filePath);
                var dir = Path.GetDirectoryName(filePath);
                if (string.IsNullOrEmpty(dir) || !name.EndsWith(".templnote", StringComparison.OrdinalIgnoreCase))
                    return;
                if (!GridService.HasGridManifest(dir)) return;

                RunOnUi(() =>
                {
                    if (_disposed) return;
                    _grids.HandleExternalRowDeleted(filePath);
                    NotifyGridChanged();
                });
            }

            watcher.Created += (_, e) => { ScheduleRefresh(); ReloadIfOpen(e.FullPath); SyncGridFile(e.FullPath); };
            watcher.Deleted += (_, e) => { ScheduleRefresh(); SyncGridDeletion(e.FullPath); };
            watcher.Renamed += (_, e) => { ScheduleRefresh(); ReloadIfOpen(e.FullPath); SyncGridFile(e.FullPath, e.OldFullPath); };
            watcher.Changed += (_, e) => { ReloadIfOpen(e.FullPath); SyncGridFile(e.FullPath); };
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
            lock (_indexDebounceGate) { _indexDebounceTimer?.Dispose(); _indexDebounceTimer = null; }
            Harness.Dispose();
            _sync.Dispose();
            _search.Dispose();
            _controlHost?.Dispose();
        }
    }
}
