using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Runtime.CompilerServices;
using System.Text.Json.Nodes;
using Microsoft.UI;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Media;
using Windows.UI.Text;
using Templnote.Core;
using Templnote.Engine;
using Templnote.Sync;
using HtmlToMarkdownConverter = Templnote.Core.HtmlToMarkdown;
using Templnote.Plugins;

namespace Templnote.App.ViewModels;

public sealed class MainViewModel : BaseViewModel, IDisposable
{
    private readonly EditorHost _host;
    private readonly PluginManager _plugins;
    private readonly SearchIndex _search;
    private readonly ControlServer _control;
    private readonly SyncManager _sync;
    private readonly DispatcherQueue? _dispatcher;
    [ThreadStatic] private static bool _localEdit;
    private string _lastTheme = string.Empty;
    private string _status = string.Empty;
    private string _lastSavedStatus = string.Empty;
    private bool _isDirty;
    private readonly DispatcherQueueTimer? _autosaveTimer;

    public MainViewModel()
    {
        _dispatcher = DispatcherQueue.GetForCurrentThread();
        _host = new EditorHost();
        _host.Session.LightweightHistory = true;
        // The store writes the whole document + journal on every commit. Commit
        // on idle instead of on every keystroke so typing stays responsive and
        // the revision history does not grow once per character.
        _host.AutoCommit = false;
        _autosaveTimer = _dispatcher?.CreateTimer();
        if (_autosaveTimer is not null)
        {
            _autosaveTimer.Interval = TimeSpan.FromMilliseconds(900);
            _autosaveTimer.Tick += (_, _) => Save(auto: true);
        }
        _plugins = new PluginManager();
        _search = new SearchIndex(AppPaths.DocumentsDirectory());
        Documents = new ObservableCollection<DocumentItem>();
        ExplorerItems = new ObservableCollection<ExplorerItem>();
        Blocks = new ObservableCollection<BlockViewModel>();
        SearchResults = new ObservableCollection<SearchResult>();
        Plugins = new ObservableCollection<PluginInfo>();

        _control = new ControlServer(_host, AppPaths.ConfigDirectory());
        _sync = new SyncManager();

        // Patches applied through the control server or a peer must refresh the
        // visible block list even though they did not originate in the UI.
        _host.PatchApplied += OnHostPatch;
        _host.Session.RemoteApplied += OnSessionRemotePatch;

        Preferences.Instance.Changed += OnPreferencesChanged;
        RefreshDocuments();
        RefreshPlugins();
        _lastTheme = Preferences.Instance.Theme;
        ThemeService.Apply(_lastTheme, _plugins.ActiveThemes);

        // Defer background services so startup and first frame render immediately
        Task.Run(() =>
        {
            if (!_control.Start(0, out var controlError))
                Diagnostics.Error("Control server did not start: " + controlError);
            _sync.SetAuthToken(_control.Token);
            _sync.Gate = _host.SyncRoot;
            _sync.RemoteOpsMerged += OnRemoteOpsMerged;
            _host.Sync = _sync;
            if (!_sync.Running && !_sync.StartServer())
                Diagnostics.Error("Sync server did not start.");
        });

        if (Preferences.Instance.RestoreLastSession &&
            File.Exists(Preferences.Instance.LastDocumentPath))
            LoadDocument(Preferences.Instance.LastDocumentPath);
    }

    private void OnHostPatch(Patch patch)
    {
        // Commands from the control server or MCP are not local UI edits, so
        // they must also schedule a commit now that AutoCommit is off.
        if (!_localEdit) RunOnUI(() =>
        {
            lock (_host.SyncRoot) { SyncBlocks(); NormalizeMarkdownPrefixes(); }
            IsDirty = true;
        });
    }

    private void OnSessionRemotePatch(Patch patch)
        => RunOnUI(() =>
        {
            lock (_host.SyncRoot) { SyncBlocks(); NormalizeMarkdownPrefixes(); }
            IsDirty = true;
        });

    private void OnRemoteOpsMerged(int count)
        => RunOnUI(() =>
        {
            lock (_host.SyncRoot)
            {
                SyncBlocks();
                NormalizeMarkdownPrefixes();
                _host.CommitPending("sync");
            }
        });

    private void RunOnUI(Action action)
    {
        if (_dispatcher is null || _dispatcher.HasThreadAccess) { action(); return; }
        _dispatcher.TryEnqueue(() => action());
    }

    /// <summary>Mark commands issued by the UI so the PatchApplied handler does
    /// not reconcile the whole block list a second time for every keystroke.</summary>
    private bool ApplyLocal(JsonObject command, bool coalesce = false)
    {
        var previous = _localEdit;
        _localEdit = true;
        try { return _host.ApplyCommand(command, null, coalesce); }
        finally { _localEdit = previous; }
    }

    public void BeginUndoGroup() => _host.BeginUndoGroup();
    public void EndUndoGroup() => _host.EndUndoGroup();
    public void BreakUndoCoalesce() => _host.BreakUndoCoalesce();

    public void SetSelection(string blockId, int anchor, int head, bool updateLatestHistory = false)
    {
        var sel = new Selection { BlockId = blockId, Anchor = anchor, Head = head };
        if (updateLatestHistory) _host.Session.UpdateLatestAfterSelection(sel);
        else _host.Session.SetSelection(sel);
    }

    public ObservableCollection<DocumentItem> Documents { get; }
    public ObservableCollection<ExplorerItem> ExplorerItems { get; }
    public ObservableCollection<BlockViewModel> Blocks { get; }
    public ObservableCollection<SearchResult> SearchResults { get; }
    public ObservableCollection<PluginInfo> Plugins { get; }
    public string CurrentTitle => _host.DocumentPath is null
        ? "Untitled"
        : System.IO.Path.GetFileNameWithoutExtension(_host.DocumentPath);

    public string CurrentRelativePath
    {
        get
        {
            if (_host.DocumentPath is null) return "Untitled";
            var root = AppPaths.DocumentsDirectory();
            var rel = System.IO.Path.GetRelativePath(root, _host.DocumentPath).Replace('\\', '/');
            if (rel.StartsWith("..", StringComparison.Ordinal) || System.IO.Path.IsPathRooted(rel))
                return CurrentTitle;
            return rel.EndsWith(".templnote", StringComparison.OrdinalIgnoreCase)
                ? rel[..^".templnote".Length]
                : rel;
        }
    }

    public string Status { get => _status; set => SetProperty(ref _status, value); }
    public string LastSavedStatus { get => _lastSavedStatus; private set => SetProperty(ref _lastSavedStatus, value); }

    public bool IsDirty
    {
        get => _isDirty;
        set
        {
            if (!SetProperty(ref _isDirty, value)) return;
            if (value)
            {
                // Debounce: every edit restarts the idle timer, so a burst of
                // keystrokes produces one commit instead of one per character.
                _autosaveTimer?.Stop();
                _autosaveTimer?.Start();
            }
            else _autosaveTimer?.Stop();
        }
    }

    public bool HasUnsavedChanges => IsDirty || _host.IsModified;
    public bool HasBlocks => Blocks.Count > 0;
    public bool HasSearchResults => SearchResults.Count > 0;

    /// <summary>The editor installs a flush hook so an autosave cannot race
    /// ahead of text that is still queued in the TextBox layer.</summary>
    public Action? BeforeSave { get; set; }

    /// <summary>Selection range produced by the last format command, so the
    /// toolbar can keep the selection instead of collapsing it to a caret.</summary>
    public int LastFormatStart { get; private set; }
    public int LastFormatEnd { get; private set; }
    public PluginManager PluginManager => _plugins;
    public IReadOnlyList<ActiveTheme> ActiveThemes => _plugins.ActiveThemes;
    public Preferences Preferences => Preferences.Instance;
    public double EditorWidth => Preferences.Instance.LineWidth == "Wide" ? 1180 : 860;

    /// <summary>The editor always writes to a real document. Starting to type
    /// with no note open creates one, so "Start writing…" cannot lead to a
    /// document that silently fails to save.</summary>
    private bool EnsureDocument()
    {
        if (_host.DocumentPath is not null) return true;
        var path = _host.CreateDocument("Untitled");
        if (path is null)
        {
            Status = "Could not create a document.";
            return false;
        }
        Preferences.Instance.LastDocumentPath = path;
        SyncBlocks();
        OnPropertyChanged(nameof(CurrentTitle));
        OnPropertyChanged(nameof(CurrentRelativePath));
        return true;
    }

    private void OnPreferencesChanged()
    {
        OnPropertyChanged(nameof(EditorWidth));
        UpdateColumnGuides();
        if (_lastTheme != Preferences.Instance.Theme)
        {
            _lastTheme = Preferences.Instance.Theme;
            ThemeService.Apply(_lastTheme, _plugins.ActiveThemes);
        }
        foreach (var block in Blocks)
        {
            block.NotifyFontChanged();
            block.NotifyDebugBorderChanged();
        }
    }

    private ImageSource? _explorerFolderIcon;
    private ImageSource? _explorerFileIcon;

    public void SetExplorerIcons(ImageSource? folderIcon, ImageSource? fileIcon)
    {
        _explorerFolderIcon = folderIcon;
        _explorerFileIcon = fileIcon;
        foreach (var item in ExplorerItems)
        {
            item.Icon = item.IsFolder ? folderIcon : fileIcon;
            foreach (var child in item.Children)
                child.Icon = fileIcon;
        }
    }

    public void RefreshDocuments()
    {
        Documents.Clear();
        var directory = AppPaths.DocumentsDirectory();
        foreach (var path in Directory.EnumerateFiles(directory, "*.templnote", SearchOption.AllDirectories).OrderBy(p => p))
            Documents.Add(new DocumentItem { Path = path });
        OnPropertyChanged(nameof(Documents));
        RefreshExplorer();
    }

    public void RefreshExplorer()
    {
        var expanded = ExplorerItems
            .Where(i => i.IsFolder && i.IsExpanded)
            .Select(i => i.Path)
            .ToHashSet(StringComparer.OrdinalIgnoreCase);

        ExplorerItems.Clear();
        var root = AppPaths.DocumentsDirectory();

        // Only one level of folders is allowed: folders at root contain files only.
        foreach (var dir in Directory.EnumerateDirectories(root).OrderBy(d => System.IO.Path.GetFileName(d), StringComparer.OrdinalIgnoreCase))
        {
            var name = System.IO.Path.GetFileName(dir);
            if (name.StartsWith(".", StringComparison.Ordinal)) continue;

            var folder = new ExplorerItem
            {
                Path = dir,
                Name = name,
                IsFolder = true,
                IsExpanded = expanded.Contains(dir),
                Icon = _explorerFolderIcon
            };

            foreach (var file in Directory.EnumerateFiles(dir, "*.templnote", SearchOption.TopDirectoryOnly)
                         .OrderBy(f => System.IO.Path.GetFileNameWithoutExtension(f), StringComparer.OrdinalIgnoreCase))
            {
                folder.Children.Add(new ExplorerItem
                {
                    Path = file,
                    Name = System.IO.Path.GetFileNameWithoutExtension(file),
                    IsFolder = false,
                    ParentFolderPath = dir,
                    Icon = _explorerFileIcon
                });
            }

            ExplorerItems.Add(folder);
        }

        foreach (var file in Directory.EnumerateFiles(root, "*.templnote", SearchOption.TopDirectoryOnly)
                     .OrderBy(f => System.IO.Path.GetFileNameWithoutExtension(f), StringComparer.OrdinalIgnoreCase))
        {
            ExplorerItems.Add(new ExplorerItem
            {
                Path = file,
                Name = System.IO.Path.GetFileNameWithoutExtension(file),
                IsFolder = false,
                Icon = _explorerFileIcon
            });
        }
    }

    public void RefreshPlugins()
    {
        Plugins.Clear();
        foreach (var info in _plugins.Plugins) Plugins.Add(info);
    }

    public string? CreateDocumentInExplorer(string? targetDirectory = null)
    {
        if (IsDirty || _host.IsModified) Save();
        var resolvedDirectory = ResolveTargetDirectory(targetDirectory);
        var path = _host.CreateDocument("Untitled", resolvedDirectory);
        if (path is null) { Status = "Could not create document."; return null; }
        RefreshDocuments();
        var root = System.IO.Path.GetFullPath(AppPaths.DocumentsDirectory());
        if (resolvedDirectory is not null && !string.Equals(resolvedDirectory, root, StringComparison.OrdinalIgnoreCase))
        {
            var folder = ExplorerItems.FirstOrDefault(i => i.IsFolder && string.Equals(i.Path, resolvedDirectory, StringComparison.OrdinalIgnoreCase));
            if (folder is not null) folder.IsExpanded = true;
        }
        Status = "Created " + System.IO.Path.GetFileName(path);
        return path;
    }

    private static string? ResolveTargetDirectory(string? targetDirectory)
    {
        if (string.IsNullOrWhiteSpace(targetDirectory)) return null;
        var root = System.IO.Path.GetFullPath(AppPaths.DocumentsDirectory());
        var fullTarget = System.IO.Path.GetFullPath(targetDirectory);
        var parent = System.IO.Path.GetDirectoryName(fullTarget);
        if (string.Equals(fullTarget, root, StringComparison.OrdinalIgnoreCase) ||
            string.Equals(parent, root, StringComparison.OrdinalIgnoreCase))
        {
            return fullTarget;
        }
        return null;
    }

    public bool NewDocument(string title, string? targetDirectory = null)
    {
        if (IsDirty || _host.IsModified) Save();
        var root = System.IO.Path.GetFullPath(AppPaths.DocumentsDirectory());
        var resolvedDirectory = ResolveTargetDirectory(targetDirectory);

        var path = _host.CreateDocument(title, resolvedDirectory);
        if (path is null) { Status = "Could not create document."; return false; }
        RefreshDocuments();
        if (resolvedDirectory is not null && !string.Equals(resolvedDirectory, root, StringComparison.OrdinalIgnoreCase))
        {
            var folder = ExplorerItems.FirstOrDefault(i => i.IsFolder && string.Equals(i.Path, resolvedDirectory, StringComparison.OrdinalIgnoreCase));
            if (folder is not null) folder.IsExpanded = true;
        }
        LoadDocument(path);
        Status = "Created " + System.IO.Path.GetFileName(path);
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
            Status = "Created folder " + System.IO.Path.GetFileName(path);
            return path;
        }
        catch (Exception ex)
        {
            Status = "Could not create folder: " + ex.Message;
            return null;
        }
    }

    public string? RenameExplorerItem(ExplorerItem item, string newName)
    {
        var sanitized = AppPaths.SanitizeFileName(newName ?? string.Empty);
        if (string.IsNullOrWhiteSpace(newName) || string.Equals(sanitized, item.Name, StringComparison.Ordinal))
            return item.Path;

        try
        {
            var currentDoc = _host.DocumentPath;
            string targetPath;
            if (item.IsFolder)
            {
                var root = AppPaths.DocumentsDirectory();
                targetPath = AppPaths.UniqueDirectoryPath(root, sanitized);
                Directory.Move(item.Path, targetPath);
                if (!string.IsNullOrEmpty(currentDoc) &&
                    currentDoc.StartsWith(item.Path + System.IO.Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase))
                {
                    var relative = System.IO.Path.GetRelativePath(item.Path, currentDoc);
                    var movedDoc = System.IO.Path.Combine(targetPath, relative);
                    if (File.Exists(movedDoc)) LoadDocument(movedDoc);
                }
            }
            else
            {
                var parent = System.IO.Path.GetDirectoryName(item.Path) ?? AppPaths.DocumentsDirectory();
                targetPath = AppPaths.UniqueDocumentPath(parent, sanitized);
                File.Move(item.Path, targetPath);
                if (!string.IsNullOrEmpty(currentDoc) &&
                    string.Equals(currentDoc, item.Path, StringComparison.OrdinalIgnoreCase))
                {
                    LoadDocument(targetPath);
                }
            }

            RefreshDocuments();
            SyncSearchIndex();
            Status = "Renamed to " + (item.IsFolder ? System.IO.Path.GetFileName(targetPath) : System.IO.Path.GetFileNameWithoutExtension(targetPath));
            return targetPath;
        }
        catch (Exception ex)
        {
            Status = "Rename failed: " + ex.Message;
            return null;
        }
    }

    public bool DeleteExplorerItem(ExplorerItem item)
    {
        try
        {
            var currentPath = _host.DocumentPath;
            if (item.IsFolder)
            {
                if (Directory.Exists(item.Path))
                    Directory.Delete(item.Path, recursive: true);
                Status = "Deleted folder " + item.Name;
            }
            else
            {
                if (File.Exists(item.Path))
                    File.Delete(item.Path);
                Status = "Deleted " + item.Name;
            }

            RefreshDocuments();
            SyncSearchIndex();

            if (!string.IsNullOrEmpty(currentPath) && !File.Exists(currentPath))
            {
                var fallback = Documents.FirstOrDefault();
                if (fallback is not null)
                    LoadDocument(fallback.Path);
                else
                {
                    Blocks.Clear();
                    IsDirty = false;
                    OnPropertyChanged(nameof(CurrentTitle));
                    OnPropertyChanged(nameof(CurrentRelativePath));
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

    public bool LoadDocument(string path)
    {
        if (HasUnsavedChanges) Save();
        if (!_host.LoadFromDisk(path)) { Status = "Could not open document."; return false; }
        Preferences.Instance.LastDocumentPath = path;
        SyncBlocks(); // indexes the open document from the freshest in-memory state
        NormalizeMarkdownPrefixes();
        OnPropertyChanged(nameof(CurrentTitle));
        OnPropertyChanged(nameof(CurrentRelativePath));
        Status = "Opened " + CurrentTitle;
        return true;
    }

    /// <summary>
    /// Documents written by the headless/MCP side can contain literal markdown
    /// prefixes ("- [ ] hello", "# Hello"). Promoting them to typed blocks on
    /// open puts the marker in the gutter and makes every block's text begin
    /// at the same column. The same conversion happens while typing, so this
    /// only affects content that bypassed the editor.
    /// </summary>
    private void NormalizeMarkdownPrefixes()
    {
        var commands = new List<JsonObject>();
        foreach (var block in Blocks.Where(b => b.Type == "paragraph").ToList())
        {
            var text = block.Text;
            string type;
            string remaining;
            int level = 0;
            bool? isChecked = null;
            var metadata = new JsonObject();

            var hashes = text.TakeWhile(c => c == '#').Count();
            if (hashes is >= 1 and <= 6 && text.Length > hashes && text[hashes] == ' ')
            {
                type = "heading"; level = hashes; remaining = text[(hashes + 1)..];
            }
            else if (text.StartsWith("> [!", StringComparison.Ordinal) && text.Contains(']'))
            {
                var end = text.IndexOf(']');
                metadata["calloutType"] = text[4..end].ToLowerInvariant();
                type = "callout"; remaining = text[(end + 1)..].TrimStart();
            }
            else if (text.StartsWith("```", StringComparison.Ordinal) || text.StartsWith("~~~", StringComparison.Ordinal))
            {
                var language = text[3..].Trim();
                if (language.Length > 0) metadata["codeLanguage"] = language;
                type = "code"; remaining = string.Empty;
            }
            else if (text.StartsWith("- [+] ", StringComparison.Ordinal))
            { type = "toggle"; remaining = text[6..]; metadata["collapsed"] = false; }
            else if (text.StartsWith("- [ ] ", StringComparison.Ordinal))
            { type = "todo"; remaining = text[6..]; }
            else if (text.StartsWith("- [x] ", StringComparison.OrdinalIgnoreCase))
            { type = "todo"; remaining = text[6..]; isChecked = true; }
            else if (text.Length >= 2 && text[1] == ' ' && text[0] is '-' or '*' or '+')
            { type = "bullet"; remaining = text[2..]; }
            else if (text.StartsWith("> ", StringComparison.Ordinal))
            { type = "quote"; remaining = text[2..]; }
            else if (text.StartsWith("![", StringComparison.Ordinal) && text.Contains("](") && text.EndsWith(')'))
            {
                var split = text.IndexOf("](", StringComparison.Ordinal);
                remaining = text[2..split];
                metadata["imageSource"] = text[(split + 2)..^1];
                type = "image";
            }
            else if (text.StartsWith("$$", StringComparison.Ordinal) && text.EndsWith("$$", StringComparison.Ordinal)
                     && text.Length > 4)
            { type = "math"; remaining = text[2..^2].Trim(); }
            else if (text.TrimEnd() is "---" or "***" or "___")
            { type = "divider"; remaining = string.Empty; }
            else
            {
                var dot = text.IndexOf(". ", StringComparison.Ordinal);
                if (dot > 0 && text[..dot].All(char.IsDigit))
                { type = "numberedList"; remaining = text[(dot + 2)..]; }
                else continue;
            }

            commands.Add(new JsonObject
            {
                ["type"] = "setBlockType", ["blockId"] = block.Id,
                ["blockType"] = BlockCatalog.ToInt(type), ["headingLevel"] = level
            });
            commands.Add(new JsonObject { ["type"] = "setText", ["blockId"] = block.Id, ["text"] = remaining });
            if (isChecked is not null)
                commands.Add(new JsonObject { ["type"] = "setChecked", ["blockId"] = block.Id, ["checked"] = isChecked.Value });
            if (metadata.Count > 0)
                commands.Add(new JsonObject { ["type"] = "setMetadata", ["blockId"] = block.Id, ["metadata"] = metadata });
        }

        if (commands.Count == 0) return;
        foreach (var command in commands) ApplyLocal(command);
        SyncBlocks();
        IsDirty = true;
    }

    /// <summary>Throw away in-memory edits and re-read the document from disk.</summary>
    public void DiscardChanges()
    {
        _autosaveTimer?.Stop();
        var path = _host.DocumentPath;
        if (path is not null && !_host.LoadFromDisk(path))
        {
            Status = "Could not discard changes.";
            return;
        }
        IsDirty = false;
        SyncBlocks();
        OnPropertyChanged(nameof(CurrentTitle));
        OnPropertyChanged(nameof(CurrentRelativePath));
        Status = "Changes discarded";
    }

    private static string GroupOf(string type) => type switch
    {
        "bullet" or "numberedList" or "todo" => "list",
        "heading" => "heading",
        _ => type
    };

    /// <summary>Tight spacing inside a run of related blocks, extra air when
    /// the block type changes — the rhythm used by Notion-style editors.</summary>
    private static double GapBefore(string type, string? previous)
    {
        if (previous is null) return 16;
        if (GroupOf(type) == GroupOf(previous))
            return GroupOf(type) == "list" ? 4 : 6;
        return type == "heading" ? 20 : 14;
    }

    /// <summary>
    /// Reconcile the visible block list with the document in place. Reusing
    /// existing view models keeps ListView containers alive, so inserting or
    /// splitting a block no longer flashes the whole editor.
    /// </summary>
    private void SyncBlocks()
    {
        if (_host.Session.ToJson()["blocks"] is not JsonArray array)
        {
            Blocks.Clear();
            return;
        }

        var byId = Blocks.ToDictionary(b => b.Id, StringComparer.Ordinal);
        var incomingIds = new HashSet<string>(StringComparer.Ordinal);

        for (var index = 0; index < array.Count; ++index)
        {
            if (array[index] is not JsonObject json) continue;
            var id = Json.Str(Json.Get(json, "id"));
            if (id.Length == 0) continue;
            incomingIds.Add(id);

            if (byId.TryGetValue(id, out var existing))
            {
                existing.Sync(json);
                var current = Blocks.IndexOf(existing);
                if (current >= 0 && current != index) Blocks.Move(current, index);
            }
            else
            {
                var created = new BlockViewModel { Id = id };
                created.Sync(json);
                Blocks.Insert(Math.Min(index, Blocks.Count), created);
            }
        }

        for (var i = Blocks.Count - 1; i >= 0; --i)
            if (!incomingIds.Contains(Blocks[i].Id)) Blocks.RemoveAt(i);

        var parents = Blocks.ToDictionary(b => b.Id, b => b.ParentId, StringComparer.Ordinal);
        for (var i = 0; i < Blocks.Count; ++i)
        {
            var block = Blocks[i];
            var level = 0;
            var parent = block.ParentId;
            while (parent.Length > 0 && level < 8 && parents.TryGetValue(parent, out var next))
            {
                ++level;
                parent = next;
            }
            block.SetIndent(level, GapBefore(block.Type, i > 0 ? Blocks[i - 1].Type : null));
        }

        // Ordinals are derived from sibling position, so inserting, deleting
        // or moving a numbered item renumbers the whole run automatically.
        var numbers = new Dictionary<string, int>(StringComparer.Ordinal);
        foreach (var block in Blocks)
        {
            if (block.Type == "numberedList")
            {
                numbers.TryGetValue(block.ParentId, out var previous);
                var number = previous + 1;
                numbers[block.ParentId] = number;
                block.SetNumber(number);
                continue;
            }
            // Blank paragraphs don't interrupt a list; real content or a
            // structural block starts a new run at 1.
            var alwaysBreaks = block.Type is "heading" or "divider" or "image" or "table"
                or "columns" or "column" or "code" or "callout" or "math" or "diagram" or "chart";
            if (alwaysBreaks || !string.IsNullOrWhiteSpace(block.Text))
                numbers.Remove(block.ParentId);
        }

        var blockById = Blocks.ToDictionary(b => b.Id, StringComparer.Ordinal);
        foreach (var block in Blocks)
        {
            var parentId = block.ParentId;
            var dimmed = false;
            for (var guard = 0; parentId.Length > 0 && guard < 8; ++guard)
            {
                if (!blockById.TryGetValue(parentId, out var parent)) break;
                if (parent.Type == "toggle" && parent.IsCollapsed) { dimmed = true; break; }
                parentId = parent.ParentId;
            }
            block.SetChildOpacity(dimmed ? 0.35 : 1.0);
        }

        UpdateColumnGuides();
        OnPropertyChanged(nameof(HasBlocks));
        IndexOpenDocument();
    }

    private readonly Dictionary<string, string> _indexedText = new(StringComparer.Ordinal);
    private string _indexedPath = string.Empty;

    /// <summary>Keep the derived search index in sync with the open document.
    /// Only blocks whose text actually changed are re-indexed; a full rebuild
    /// is needed only when the document changes or a block disappears.</summary>
    private void IndexOpenDocument()
    {
        var path = _host.DocumentPath;
        if (path is null) return;
        var current = Blocks.ToDictionary(b => b.Id, b => b.Text, StringComparer.Ordinal);
        var title = CurrentTitle;
        Task.Run(() =>
        {
            lock (_indexedText)
            {
                if (_indexedPath.Length > 0 && _indexedPath != path) _search.RemoveDocument(_indexedPath);
                if (_indexedPath != path || _indexedText.Keys.Except(current.Keys).Any())
                {
                    _search.RemoveDocument(path);
                    _indexedText.Clear();
                    _indexedPath = path;
                }
                foreach (var (id, text) in current)
                {
                    if (_indexedText.TryGetValue(id, out var previous) && previous == text) continue;
                    _search.UpsertBlock(path, title, id, text);
                    _indexedText[id] = text;
                }
            }
        });
    }

    private void UpdateColumnGuides()
    {
        var usable = Math.Max(320, EditorWidth - 112);
        foreach (var block in Blocks.Where(b => b.HasColumns))
        {
            var count = Math.Clamp(block.ColumnCount == 0 ? 2 : block.ColumnCount, 2, 5);
            block.SetColumnGroups(Enumerable.Range(0, count).Select(i => new ColumnGroupViewModel
            {
                Label = $"Column {i + 1}",
                Width = usable / count
            }));
        }
    }

    public void SetBlockText(BlockViewModel block, string text, bool coalesce = false)
    {
        text = text.Replace("\r\n", "\n", StringComparison.Ordinal)
                   .Replace("\r", "\n", StringComparison.Ordinal);
        if (block.Text == text) return;
        var command = new JsonObject
        {
            ["type"] = "setText",
            ["blockId"] = block.Id,
            ["text"] = text
        };
        if (ApplyLocal(command, coalesce))
        {
            block.Text = text;
            if (_host.DocumentPath is { } path)
            {
                _search.UpsertBlock(path, CurrentTitle, block.Id, text);
                _indexedText[block.Id] = text;
            }
            IsDirty = true;
            Status = "Edited";
        }
        else Status = "Edit rejected.";
    }

    public void SetChecked(BlockViewModel block, bool value)
    {
        var command = new JsonObject
        {
            ["type"] = "setChecked",
            ["blockId"] = block.Id,
            ["checked"] = value
        };
        if (ApplyLocal(command)) { block.Checked = value; IsDirty = true; }
    }

    private static HashSet<string> IdSet(IEnumerable<BlockViewModel> blocks)
        => new(blocks.Select(b => b.Id), StringComparer.Ordinal);

    public void AddBlock(string type = "paragraph", string afterId = "")
    {
        if (!EnsureDocument()) return;
        var anchor = afterId.Length > 0 ? afterId : Blocks.LastOrDefault()?.Id ?? string.Empty;
        var before = IdSet(Blocks);
        var command = new JsonObject
        {
            ["type"] = "insertBlock",
            ["afterId"] = anchor,
            ["blockType"] = BlockCatalog.ToInt(type),
            ["text"] = string.Empty
        };
        if (!ApplyLocal(command)) { Status = "Could not add block."; return; }
        SyncBlocks();
        LastInsertedBlockId = Blocks.FirstOrDefault(b => !before.Contains(b.Id))?.Id ?? string.Empty;
        IsDirty = true;
    }

    public void RemoveBlock(string id)
    {
        if (!ApplyLocal(new JsonObject { ["type"] = "removeBlock", ["blockId"] = id }))
        {
            Status = "Could not remove block.";
            return;
        }
        SyncBlocks();
        IsDirty = true;
    }

    /// <summary>Enter at a caret position: keep the prefix, create a new block with the tail.</summary>
    public void SplitBlock(string id, int position)
    {
        var before = IdSet(Blocks);
        if (!ApplyLocal(new JsonObject
        {
            ["type"] = "splitBlock", ["blockId"] = id, ["position"] = position
        }))
        {
            Status = "Could not split block.";
            return;
        }
        SyncBlocks();
        LastInsertedBlockId = Blocks.FirstOrDefault(b => !before.Contains(b.Id))?.Id ?? string.Empty;
        IsDirty = true;
    }

    /// <summary>Backspace at offset 0: pull the text into the previous block and remove this one.</summary>
    public void MergeWithPrevious(string id)
    {
        if (!ApplyLocal(new JsonObject
        {
            ["type"] = "mergeWithPrevious", ["blockId"] = id
        }))
        {
            Status = "No previous block to merge with.";
            return;
        }
        SyncBlocks();
        IsDirty = true;
    }

    /// <summary>Move a block to a child index inside another block (or to top level).</summary>
    public void MoveBlockToParent(string id, string parentId, int destination)
    {
        var dragged = Blocks.FirstOrDefault(b => b.Id == id);
        if (dragged is null) return;
        var parent = Blocks.FirstOrDefault(b => b.Id == parentId);
        if (dragged.Type == "columns" && parentId.Length > 0) { Status = "A columns layout cannot be nested."; return; }
        if (dragged.Type == "column" && parentId.Length > 0 && parent?.Type != "columns")
        {
            Status = "Columns belong inside a columns layout.";
            return;
        }
        if (!ApplyLocal(new JsonObject
        {
            ["type"] = "moveBlockToParent", ["blockId"] = id,
            ["afterId"] = parentId, ["destination"] = destination
        }))
        {
            Status = "Could not move block.";
            return;
        }
        SyncBlocks();
        IsDirty = true;
    }

    public void SetBlockType(string id, string type, int headingLevel = 0)
    {
        if (!ApplyLocal(new JsonObject
        {
            ["type"] = "setBlockType", ["blockId"] = id,
            ["blockType"] = BlockCatalog.ToInt(type), ["headingLevel"] = headingLevel
        }))
        {
            Status = "Could not change block type.";
            return;
        }
        SyncBlocks();
        IsDirty = true;
    }

    /// <summary>Apply a markdown inline format (bold/italic/underline/strike/sub/sup) to a selection.</summary>
    public void ToggleFormat(string blockId, int start, int end, string format)
    {
        // The engine computes the exact selection after inserting/removing
        // markers; use the same routine so callers can restore the selection.
        var block = Blocks.FirstOrDefault(b => b.Id == blockId);
        var predicted = block is null ? null : Commands.ToggleFormat(block.Text, start, end, format);
        var applied = ApplyLocal(new JsonObject
        {
            ["type"] = "toggleFormat", ["blockId"] = blockId,
            ["start"] = start, ["end"] = end, ["format"] = format
        });
        if (!applied)
        {
            Status = "Could not apply format.";
            return;
        }
        LastFormatStart = predicted?.Start ?? Math.Min(start, end);
        LastFormatEnd = predicted?.End ?? LastFormatStart;
        SyncBlocks();
        IsDirty = true;
    }

    public void SetBlockMetadata(string id, string key, object? value)
    {
        var metadata = new JsonObject { [key] = Json.FromVariant(value)?.DeepClone() };
        if (!ApplyLocal(new JsonObject
        {
            ["type"] = "setMetadata", ["blockId"] = id, ["metadata"] = metadata
        }))
        {
            Status = "Could not update block.";
            return;
        }
        SyncBlocks();
        IsDirty = true;
    }

    public void ImportMarkdown(string markdown, bool append)
    {
        if (!EnsureDocument()) return;
        var document = MarkdownParser.Parse(markdown);
        if (append && _host.Session.ToJson()["blocks"] is JsonArray existing)
        {
            var combined = new JsonArray();
            foreach (var block in existing) combined.Add(block?.DeepClone());
            foreach (var block in document["blocks"] as JsonArray ?? new JsonArray()) combined.Add(block?.DeepClone());
            document["blocks"] = combined;
        }
        if (!ApplyLocal(new JsonObject
        {
            ["type"] = "applyJson", ["text"] = Json.Serialize(document)
        }))
        {
            Status = "Markdown import failed.";
            return;
        }
        SyncBlocks();
        IsDirty = true;
        Status = "Imported markdown";
    }

    public string HtmlToMarkdown(string html) => HtmlToMarkdownConverter.Convert(html);

    /// <summary>Remove inline formatting only from the selected range. Each
    /// active format is unwrapped by the same engine routine the format
    /// buttons use, so markers outside the selection and nested spans survive;
    /// the whole change is one undoable edit.</summary>
    public void ClearBlockFormat(string id, int start, int end)
    {
        var block = Blocks.FirstOrDefault(b => b.Id == id);
        if (block is null) return;
        var s = Math.Clamp(Math.Min(start, end), 0, block.Text.Length);
        var e = Math.Clamp(Math.Max(start, end), s, block.Text.Length);
        var text = block.Text;
        var formats = new HashSet<string>(StringComparer.Ordinal);
        foreach (var span in block.Inline.Spans)
            if (span.RawEnd > s && span.RawStart < e) formats.Add(span.Format);

        foreach (var format in formats)
        {
            var result = Commands.ToggleFormat(text, s, e, format);
            if (!result.Ok || result.Text is null) continue;
            text = result.Text;
            s = Math.Clamp(result.Start, 0, text.Length);
            e = Math.Clamp(result.End, s, text.Length);
        }
        LastFormatStart = s;
        LastFormatEnd = e;
        if (text != block.Text) SetBlockText(block, text);
    }

    // Deferred focus: delegates are recreated after structural commands, so a
    // direct focus request right after SyncBlocks() would hit a stale item.
    public string LastInsertedBlockId { get; private set; } = string.Empty;
    public string PendingFocusId { get; private set; } = string.Empty;
    public int PendingFocusPosition { get; private set; }
    public int PendingFocusAnchor { get; private set; } = -1;

    public void RequestFocus(string id, int position = -1)
    {
        PendingFocusId = id;
        PendingFocusPosition = position;
        PendingFocusAnchor = position;
    }

    public void RequestFocus(string id, int anchor, int head)
    {
        PendingFocusId = id;
        PendingFocusAnchor = anchor;
        PendingFocusPosition = head;
    }

    public void ClearFocusRequest() => PendingFocusId = string.Empty;

    /// <summary>
    /// Mirrors Editor.qml's onBackspacePressed: demote a specialized block
    /// first, then merge into the previous editable block (or remove it).
    /// Returns true when the keystroke was consumed by the editor.
    /// </summary>
    public bool HandleBackspace(BlockViewModel block, int caret)
    {
        if (caret > 0) return false;
        var index = Blocks.IndexOf(block);
        if (index <= 0) return true; // always keep the first block

        static bool Structural(BlockViewModel b)
            => BlockCatalog.IsStructural(BlockTypes.FromName(b.Type));

        // A structural block cannot host a caret. If one is immediately before
        // the current block, Backspace removes the structural block instead of
        // silently merging past it — this is the keyboard counterpart of the
        // delete affordance in the gutter.
        var previous = Blocks[index - 1];
        if (Structural(previous))
        {
            RemoveBlock(previous.Id);
            RequestFocus(block.Id, 0);
            Status = "Block deleted";
            return true;
        }

        var type = block.Type;
        if (Structural(block))
        {
            RemoveBlock(block.Id);
            RequestFocus(previous.Id, -1);
            Status = "Block deleted";
            return true;
        }

        if (type != "paragraph")
        {
            SetBlockType(block.Id, "paragraph");
            RequestFocus(block.Id, 0);
            return true;
        }

        var before = Blocks.Take(index).LastOrDefault(b => !Structural(b));
        if (before is null)
        {
            RemoveBlock(previous.Id);
            RequestFocus(block.Id, 0);
            return true;
        }

        if (block.Text.Length == 0)
        {
            RemoveBlock(block.Id);
            RequestFocus(before.Id, -1);
        }
        else
        {
            MergeWithPrevious(block.Id);
            RequestFocus(before.Id, -1);
        }
        return true;
    }

    /// <summary>Delete a block from the editor (used by the gutter button for
    /// blocks that have no editable text layer).</summary>
    public void DeleteBlock(string id)
    {
        var index = Blocks.ToList().FindIndex(b => b.Id == id);
        if (index < 0) return;
        RemoveBlock(id);
        var focus = Blocks.Count == 0 ? string.Empty
            : Blocks[Math.Min(index, Blocks.Count - 1)].Id;
        if (focus.Length > 0) RequestFocus(focus, 0);
        Status = "Block deleted";
    }

    /// <summary>
    /// Markdown auto-formatting triggered by a trailing space/fence. Returns
    /// true when the conversion already installed a focus request; the caller
    /// must not overwrite it with the pre-conversion caret position.
    /// </summary>
    public bool AutoFormatBlock(BlockViewModel block, string text)
    {
        if (block.Type != "paragraph") return false;
        static BlockOption Option(string key)
            => BlockCatalog.ByKey(key) ?? throw new InvalidOperationException($"Unknown block key: {key}");
        bool Convert(BlockOption option, string remaining, bool checkedState = false)
        {
            BeginUndoGroup();
            try
            {
                SetBlockType(block.Id, option.Name, option.HeadingLevel);
                SetBlockText(block, remaining);
                if (checkedState) SetChecked(block, true);
                RequestFocus(block.Id, remaining.Length);
                return true;
            }
            finally { EndUndoGroup(); }
        }

        var hashes = text.TakeWhile(c => c == '#').Count();
        if (hashes is >= 1 and <= 6 && text.Length > hashes && text[hashes] == ' ')
            return Convert(Option($"heading:{hashes}"), text[(hashes + 1)..]);

        var divider = text.TrimEnd();
        if (divider is "---" or "***" or "___")
        {
            BeginUndoGroup();
            try
            {
                SetBlockText(block, string.Empty);
                SetBlockType(block.Id, Option("divider").Name);
                AddBlock("paragraph", block.Id);
                RequestFocus(LastInsertedBlockId, 0);
                return true;
            }
            finally { EndUndoGroup(); }
        }
        if (text.StartsWith("> [!", StringComparison.Ordinal) && text.Contains(']'))
        {
            var end = text.IndexOf(']');
            var kind = text[4..end].ToLowerInvariant();
            var remaining = text[(end + 1)..].TrimStart();
            BeginUndoGroup();
            try
            {
                SetBlockType(block.Id, Option("callout").Name);
                SetBlockText(block, remaining);
                SetBlockMetadata(block.Id, "calloutType", kind);
                RequestFocus(block.Id, remaining.Length);
                return true;
            }
            finally { EndUndoGroup(); }
        }
        if (text.StartsWith("```", StringComparison.Ordinal) && text.Length > 3)
        {
            var language = text[3..].Trim();
            BeginUndoGroup();
            try
            {
                SetBlockType(block.Id, Option("code").Name);
                SetBlockText(block, string.Empty);
                if (language.Length > 0) SetBlockMetadata(block.Id, "codeLanguage", language);
                RequestFocus(block.Id, 0);
                return true;
            }
            finally { EndUndoGroup(); }
        }
        if (text.StartsWith("~~~", StringComparison.Ordinal) && text.Length > 3)
        {
            var language = text[3..].Trim();
            BeginUndoGroup();
            try
            {
                SetBlockType(block.Id, Option("code").Name);
                SetBlockText(block, string.Empty);
                if (language.Length > 0) SetBlockMetadata(block.Id, "codeLanguage", language);
                RequestFocus(block.Id, 0);
                return true;
            }
            finally { EndUndoGroup(); }
        }
        if (text.StartsWith("- [+] ", StringComparison.Ordinal))
            return Convert(Option("toggle"), text[6..]);
        if (text.StartsWith("> ", StringComparison.Ordinal)) return Convert(Option("quote"), text[2..]);
        if (text.StartsWith("- [ ] ", StringComparison.Ordinal)) return Convert(Option("todo"), text[6..]);
        if (text.StartsWith("- [x] ", StringComparison.OrdinalIgnoreCase)) return Convert(Option("todo"), text[6..], checkedState: true);
        foreach (var marker in new[] { "- ", "* ", "+ " })
            if (text.StartsWith(marker, StringComparison.Ordinal)) return Convert(Option("bullet"), text[2..]);
        var dot = text.IndexOf(". ");
        if (dot > 0 && text[..dot].All(char.IsDigit)) return Convert(Option("numberedList"), text[(dot + 2)..]);
        return false;
    }

    /// <summary>Paste helper: split the block at the caret, parse markdown/HTML into blocks, keep the suffix.</summary>
    public void ImportMarkdownAt(string markdown, string blockId, int start, int end)
    {
        if (_host.Session.ToJson()["blocks"] is not JsonArray array) return;
        string prefix = string.Empty, suffix = string.Empty;
        foreach (var node in array)
        {
            if (node is not JsonObject b || Json.Str(Json.Get(b, "id")) != blockId) continue;
            var text = Json.Str(Json.Get(b, "text"));
            prefix = text[..Math.Clamp(start, 0, text.Length)];
            suffix = text[Math.Clamp(end, start, text.Length)..];
            break;
        }
        var sourceBlock = Blocks.FirstOrDefault(b => b.Id == blockId);
        if (sourceBlock is null) return;
        BeginUndoGroup();
        try
        {
            SetBlockText(sourceBlock, prefix);
            var parsed = MarkdownParser.Parse(markdown);
            var afterId = blockId;
            var known = IdSet(Blocks);
            foreach (var node in parsed["blocks"] as JsonArray ?? new JsonArray())
            {
                if (node is not JsonObject source) continue;
                var command = new JsonObject
                {
                    ["type"] = "insertBlock",
                    ["afterId"] = afterId,
                    ["blockType"] = BlockCatalog.ToInt(Json.Str(Json.Get(source, "type"))),
                    ["text"] = Json.Str(Json.Get(source, "text")),
                    ["headingLevel"] = Json.Int(Json.Get(source, "headingLevel")),
                    ["metadata"] = Json.Get(source, "metadata")?.DeepClone() ?? new JsonObject()
                };
                if (!ApplyLocal(command)) continue;
                if (_host.Session.ToJson()["blocks"] is JsonArray current)
                    foreach (var candidate in current)
                    {
                        var id = Json.Str(Json.Get(candidate as JsonObject, "id"));
                        if (id.Length > 0 && known.Add(id)) afterId = id;
                    }
            }
            SyncBlocks();
            if (suffix.Length > 0)
            {
                AddBlock("paragraph", afterId);
                var tail = Blocks.FirstOrDefault(b => b.Id == LastInsertedBlockId);
                if (tail is not null) SetBlockText(tail, suffix);
            }
            var last = Blocks.LastOrDefault();
            if (last is not null) RequestFocus(last.Id, -1);
        }
        finally { EndUndoGroup(); }
    }

    public void AddTable()
        => ImportMarkdown("| Column 1 | Column 2 | Column 3 |\n| --- | --- | --- |\n|  |  |  |\n", append: true);

    public void AddColumns(int count = 0)
    {
        if (!EnsureDocument()) return;
        if (count == 0) count = Preferences.Instance.ColumnCount;
        count = Math.Clamp(count, 2, 5);
        var layoutCommand = new JsonObject
        {
            ["type"] = "insertBlock",
            ["afterId"] = Blocks.LastOrDefault()?.Id ?? string.Empty,
            ["blockType"] = 12,
            ["text"] = string.Empty,
            ["metadata"] = new JsonObject { ["columns"] = count }
        };
        var before = IdSet(Blocks);
        if (!ApplyLocal(layoutCommand)) { Status = "Could not add columns."; return; }
        SyncBlocks();
        var layoutId = Blocks.FirstOrDefault(b => !before.Contains(b.Id))?.Id ?? string.Empty;
        if (layoutId.Length == 0) { Status = "Could not add columns."; return; }
        AddColumnChildren(layoutId, count);
        IsDirty = true;
        Status = $"Added {count} columns";
    }

    /// <summary>Give a columns block its child columns and one empty paragraph
    /// per column. Safe to call again: existing children are left alone.</summary>
    public void AddColumnChildren(string layoutId, int count = 0)
    {
        var layout = Blocks.FirstOrDefault(b => b.Id == layoutId);
        if (layout?.HasColumns != true) return;
        if (count <= 0) count = Preferences.Instance.ColumnCount;
        count = Math.Clamp(count, 2, 5);
        SetBlockMetadata(layoutId, "columns", count);
        var after = layoutId;
        var existing = Blocks.Where(b => b.ParentId == layoutId).ToList();
        for (var i = existing.Count; i < count; ++i)
        {
            var beforeColumn = IdSet(Blocks);
            if (!ApplyLocal(new JsonObject
            {
                ["type"] = "insertBlock", ["afterId"] = after,
                ["blockType"] = (int)BlockType.Column, ["text"] = string.Empty,
                ["metadata"] = new JsonObject { ["width"] = 160, ["parentId"] = layoutId }
            })) break;
            SyncBlocks();
            var columnId = Blocks.FirstOrDefault(b => !beforeColumn.Contains(b.Id))?.Id ?? string.Empty;
            if (columnId.Length == 0) break;
            after = columnId;
            ApplyLocal(new JsonObject
            {
                ["type"] = "insertBlock", ["afterId"] = after,
                ["blockType"] = (int)BlockType.Paragraph, ["text"] = string.Empty,
                ["metadata"] = new JsonObject { ["parentId"] = columnId }
            });
            SyncBlocks();
        }
    }

    /// <summary>Tab / Shift+Tab nest a list item under its previous sibling or
    /// lift it out one level. Non-list blocks keep the focus-navigation Tab.</summary>
    public void IndentBlock(string id, int delta)
    {
        var index = Blocks.ToList().FindIndex(b => b.Id == id);
        if (index < 0) return;
        var block = Blocks[index];
        if (delta > 0)
        {
            if (index == 0) { Status = "No list item above to nest under."; return; }
            var previous = Blocks[index - 1];
            if (previous.Type is not ("bullet" or "numberedList" or "todo" or "toggle"))
            {
                Status = "No list item above to nest under.";
                return;
            }
            var destination = Blocks.Count(b => b.ParentId == previous.Id);
            MoveBlockToParent(id, previous.Id, destination);
        }
        else
        {
            if (block.ParentId.Length == 0) { Status = "Already at the top level."; return; }
            var parent = Blocks.FirstOrDefault(b => b.Id == block.ParentId);
            if (parent is null) return;
            var siblings = Blocks.Where(b => b.ParentId == block.ParentId).ToList();
            var destination = siblings.FindIndex(b => b.Id == block.Id) + 1;
            MoveBlockToParent(id, parent.ParentId, destination);
        }
        RequestFocus(id, -1);
    }

    private JsonObject? CurrentMetadata(string blockId, string key)
    {
        if (_host.Session.ToJson()["blocks"] is not JsonArray blocks) return null;
        foreach (var node in blocks)
        {
            if (node is not JsonObject block
                || !string.Equals(Json.Str(Json.Get(block, "id")), blockId, StringComparison.Ordinal)) continue;
            if (Json.Get(block, "metadata") is not JsonObject metadata) return null;
            return Json.Get(metadata, key)?.DeepClone() as JsonObject;
        }
        return null;
    }

    /// <summary>Write a single cell back through the command pipeline so the
    /// edit participates in undo/redo and replication like any other change.</summary>
    public void SetTableCell(string blockId, string rowId, string columnId, string text)
    {
        var block = Blocks.FirstOrDefault(b => b.Id == blockId);
        if (block?.Type != "table") return;
        var table = CurrentMetadata(blockId, "table");
        if (table is null || Json.Get(table, "rows") is not JsonArray rows) return;
        foreach (var node in rows)
        {
            if (node is not JsonObject row
                || !string.Equals(Json.Str(Json.Get(row, "id")), rowId, StringComparison.Ordinal)) continue;
            if (Json.Get(row, "cells") is not JsonObject cells) return;
            cells[columnId] = text;
            SetBlockMetadata(blockId, "table", Json.ToVariantMap(table));
            return;
        }
    }

    public void AddTableRow(string blockId)
    {
        var table = CurrentMetadata(blockId, "table");
        if (table is null) return;
        if (Json.Get(table, "columns") is not JsonArray columns) return;
        if (Json.Get(table, "rows") is not JsonArray rows) return;
        var cells = new Dictionary<string, object?>(StringComparer.Ordinal);
        var index = 1;
        foreach (var node in columns)
            if (node is JsonObject column)
                cells[Json.Str(Json.Get(column, "id"))] = string.Empty;
        while (rows.Any(r => string.Equals(Json.Str(Json.Get(r as JsonObject, "id")), "r" + index, StringComparison.Ordinal)))
            ++index;
        rows.Add(new JsonObject { ["id"] = "r" + index, ["cells"] = Json.FromVariant(cells)?.DeepClone() });
        SetBlockMetadata(blockId, "table", Json.ToVariantMap(table));
        Status = "Row added";
    }

    public void AddTableColumn(string blockId)
    {
        var table = CurrentMetadata(blockId, "table");
        if (table is null) return;
        if (Json.Get(table, "columns") is not JsonArray columns) return;
        if (Json.Get(table, "rows") is not JsonArray rows) return;
        var index = columns.Count + 1;
        var id = "c" + index;
        while (columns.Any(c => string.Equals(Json.Str(Json.Get(c as JsonObject, "id")), id, StringComparison.Ordinal)))
            id = "c" + ++index;
        columns.Add(new JsonObject { ["id"] = id, ["width"] = 160 });
        foreach (var node in rows)
            if (node is JsonObject row && Json.Get(row, "cells") is JsonObject cells)
                cells[id] = string.Empty;
        SetBlockMetadata(blockId, "table", Json.ToVariantMap(table));
        Status = "Column added";
    }

    public void ToggleCollapsed(string blockId)
    {
        var block = Blocks.FirstOrDefault(b => b.Id == blockId);
        if (block?.Type != "toggle") return;
        SetBlockMetadata(blockId, "collapsed", !block.IsCollapsed);
    }

    /// <summary>Pick an image and copy it next to the note so the stored URI
    /// keeps working when the original file is moved.</summary>
    public async Task SetImageFromFile(string blockId, Windows.Storage.StorageFile file)
    {
        var block = Blocks.FirstOrDefault(b => b.Id == blockId);
        if (block?.Type != "image") return;
        var folder = System.IO.Path.Combine(AppPaths.ConfigDirectory(), "images");
        Directory.CreateDirectory(folder);
        var name = Guid.NewGuid().ToString("N") + System.IO.Path.GetExtension(file.Name);
        var target = await file.CopyAsync(
            await Windows.Storage.StorageFolder.GetFolderFromPathAsync(folder),
            name, Windows.Storage.NameCollisionOption.ReplaceExisting);
        ApplyLocal(new JsonObject
        {
            ["type"] = "setImageSource", ["blockId"] = blockId, ["imageSource"] = target.Path
        });
        block.ImageSource = target.Path;
        IsDirty = true;
        Status = "Image added";
    }

    public void SetImageSource(string blockId, string source)
    {
        var block = Blocks.FirstOrDefault(b => b.Id == blockId);
        if (block?.Type != "image") return;
        ApplyLocal(new JsonObject
        {
            ["type"] = "setImageSource", ["blockId"] = blockId, ["imageSource"] = source.Trim()
        });
        block.ImageSource = source.Trim();
        IsDirty = true;
        Status = "Image updated";
    }

    public void SetImageWidth(string blockId, double ratio)
    {
        var block = Blocks.FirstOrDefault(b => b.Id == blockId);
        if (block?.Type != "image") return;
        ApplyLocal(new JsonObject
        {
            ["type"] = "setImageWidthRatio", ["blockId"] = blockId,
            ["imageWidthRatio"] = Math.Clamp(ratio, 0.2, 1.0)
        });
        block.ImageWidthRatio = Math.Clamp(ratio, 0.2, 1.0);
        IsDirty = true;
    }

    /// <summary>Wrap a selection in a markdown link. The URL is escaped so a
    /// ')' inside it cannot break the inline span parser.</summary>
    public void ApplyLink(string blockId, int start, int end, string url)
    {
        var block = Blocks.FirstOrDefault(b => b.Id == blockId);
        if (block is null) return;
        var s = Math.Clamp(Math.Min(start, end), 0, block.Text.Length);
        var e = Math.Clamp(Math.Max(start, end), s, block.Text.Length);
        var label = block.Text[s..e];
        if (label.Length == 0) label = "link";
        var safeUrl = url.Trim().Replace("(", "%28", StringComparison.Ordinal)
                         .Replace(")", "%29", StringComparison.Ordinal);
        var text = block.Text[..s] + "[" + label + "](" + safeUrl + ")" + block.Text[e..];
        SetBlockText(block, text);
        LastFormatStart = s + 1;
        LastFormatEnd = LastFormatStart + label.Length;
        Status = "Link inserted";
    }

    public string ExportMarkdown()
    {
        BeforeSave?.Invoke();
        if (_host.Session.ToJson()["blocks"] is not JsonArray blocks) return string.Empty;
        var document = new JsonObject
        {
            ["format"] = "templnote",
            ["version"] = 1,
            ["blocks"] = blocks.DeepClone()
        };
        return MarkdownExporter.ToMarkdown(document);
    }

    public void Undo()
    {
        if (!_host.Undo()) { Status = "Nothing to undo"; return; }
        SyncBlocks();
        NormalizeMarkdownPrefixes();
        var sel = _host.Session.Selection;
        if (!sel.Empty) RequestFocus(sel.BlockId, sel.Anchor, sel.Head);
        // Undo is an edit, not a save: the document can still differ from disk.
        IsDirty = true;
        Status = "Undo";
    }

    public void Redo()
    {
        if (!_host.Redo()) { Status = "Nothing to redo"; return; }
        SyncBlocks();
        NormalizeMarkdownPrefixes();
        var sel = _host.Session.Selection;
        if (!sel.Empty) RequestFocus(sel.BlockId, sel.Anchor, sel.Head);
        IsDirty = true;
        Status = "Redo";
    }

    public void Save(bool auto = false)
    {
        BeforeSave?.Invoke();
        _autosaveTimer?.Stop();
        if (!HasUnsavedChanges)
        {
            if (!auto) Status = "Nothing to save";
            return;
        }
        if (_host.DocumentPath is null && !EnsureDocument()) return;
        if (_host.CommitPending(auto ? "autosave" : "user-save"))
        {
            IsDirty = false;
            LastSavedStatus = $"Last saved at {DateTime.Now:HH:mm}";
            Status = auto ? $"Saved automatically at {DateTime.Now:HH:mm}" : "Saved";
            if (!auto) RefreshDocuments();
        }
        else Status = string.IsNullOrEmpty(_host.LastError) ? "Save failed." : $"Save failed: {_host.LastError}";
    }

    public void Search(string text)
    {
        SearchResults.Clear();
        foreach (var result in _search.Search(text).Results) SearchResults.Add(result);
        OnPropertyChanged(nameof(HasSearchResults));
        Status = $"{SearchResults.Count} results";
    }

    public void SyncSearchIndex()
    {
        // SyncIncremental reads every document from disk; adding them again
        // would index every block twice.
        _search.SyncIncremental();
        IndexOpenDocument();
    }

    public void SetPluginEnabled(string id, bool enabled)
    {
        // Never replace items in an ObservableCollection that a ListView is
        // currently measuring - that is a reentrant layout change and crashes
        // WinUI. Update the existing item in place instead.
        var info = Plugins.FirstOrDefault(p => p.Id == id);
        if (info is null || info.Enabled == enabled) return;
        if (enabled) _plugins.EnablePlugin(id);
        else _plugins.DisablePlugin(id);
        info.RefreshEnabled(_plugins.IsEnabled(id));
    }

    public void Dispose()
    {
        _autosaveTimer?.Stop();
        BeforeSave = null;
        Preferences.Instance.Changed -= OnPreferencesChanged;
        _host.PatchApplied -= OnHostPatch;
        _host.Session.RemoteApplied -= OnSessionRemotePatch;
        _sync.RemoteOpsMerged -= OnRemoteOpsMerged;
        _control.Dispose();
        _sync.Dispose();
        _host.Dispose();
    }
}

