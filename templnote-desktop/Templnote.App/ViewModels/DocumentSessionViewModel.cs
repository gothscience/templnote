using System.Collections.ObjectModel;
using System.Collections.Specialized;
using System.ComponentModel;
using System.Text.Json.Nodes;
using System.Threading.Channels;
using Templnote.Core;
using Templnote.Engine;
using HtmlToMarkdownConverter = Templnote.Core.HtmlToMarkdown;

namespace Templnote.App.ViewModels;

/// <summary>
/// Isolated per-document editing session. Owns its own EditorHost, EditorSession,
/// block view-models, autosave timer, and dedicated background worker channel so
/// multiple open documents can be edited concurrently without blocking each other.
/// Multiple panes/tabs viewing the same file share one DocumentSessionViewModel.
/// </summary>
public sealed class DocumentSessionViewModel : BaseViewModel, IDisposable
{
    private readonly EditorHost _host;
    private readonly Action<Action>? _uiDispatch;
    private readonly System.Timers.Timer _autosaveTimer;
    private readonly Channel<Func<Task>> _workerChannel;
    private readonly CancellationTokenSource _workerCts = new();
    private readonly Task _workerTask;
    [ThreadStatic] private static bool _localEdit;

    private string _status = string.Empty;
    private string _lastSavedStatus = string.Empty;
    private bool _isDirty;
    private bool _disposed;

    public DocumentSessionViewModel(Action<Action>? uiDispatch = null)
    {
        _uiDispatch = uiDispatch;
        _host = new EditorHost();
        _host.AutoCommit = false;

        _autosaveTimer = new System.Timers.Timer(900) { AutoReset = false };
        _autosaveTimer.Elapsed += OnAutosaveElapsed;

        _workerChannel = Channel.CreateUnbounded<Func<Task>>(new UnboundedChannelOptions
        {
            SingleReader = true,
            SingleWriter = false
        });
        _workerTask = Task.Run(ProcessWorkerQueueAsync);

        _host.PatchApplied += OnHostPatch;
        _host.Session.RemoteApplied += OnSessionRemotePatch;
    }

    public EditorHost Host => _host;
    public BatchObservableCollection<BlockViewModel> Blocks { get; } = new();
    public string? DocumentPath => _host.DocumentPath;

    public bool IsGridFullPage => GridService.IsGridFullPagePath(_host.DocumentPath);

    public string CurrentTitle
    {
        get
        {
            if (_host.DocumentPath is null) return "Untitled";
            if (IsGridFullPage)
            {
                var h1 = Blocks.FirstOrDefault(b => b.Type == "heading" && !string.IsNullOrWhiteSpace(b.Text));
                if (h1 is not null) return h1.Text.Trim();
                var grid = Program.ViewModel.Grids.GetGrid(Path.GetDirectoryName(_host.DocumentPath)!);
                if (grid is not null && !string.IsNullOrWhiteSpace(grid.Schema.Title))
                    return grid.Schema.Title;
            }
            return Path.GetFileNameWithoutExtension(_host.DocumentPath);
        }
    }

    public string CurrentRelativePath
    {
        get
        {
            if (_host.DocumentPath is null) return "Untitled";
            var root = AppPaths.DocumentsDirectory();
            var rel = Path.GetRelativePath(root, _host.DocumentPath).Replace('\\', '/');
            if (rel.StartsWith("..", StringComparison.Ordinal) || Path.IsPathRooted(rel))
                return CurrentTitle;
            return rel.EndsWith(".templnote", StringComparison.OrdinalIgnoreCase)
                ? rel[..^".templnote".Length]
                : rel;
        }
    }

    public string Status
    {
        get => _status;
        set
        {
            if (SetProperty(ref _status, value))
                StatusReported?.Invoke(value);
        }
    }

    public string LastSavedStatus
    {
        get => _lastSavedStatus;
        private set => SetProperty(ref _lastSavedStatus, value);
    }

    public bool IsDirty
    {
        get => _isDirty;
        set
        {
            var changed = SetProperty(ref _isDirty, value);
            if (changed) OnPropertyChanged(nameof(HasUnsavedChanges));
            if (value)
            {
                // Always re-arm the autosave timer even when already dirty so edits
                // made while an async save is in flight are never stranded.
                _autosaveTimer?.Stop();
                _autosaveTimer?.Start();
            }
            else if (changed)
            {
                _autosaveTimer?.Stop();
            }
        }
    }

    public bool HasUnsavedChanges => IsDirty || _host.IsModified;
    public double EditorWidth => Preferences.Instance.LineWidth == "Wide" ? 1180 : 860;
    private long _editVersion;

    /// <summary>Raised before saving so all attached EditorSurfaceControls flush
    /// any queued TextBox text before committing.</summary>
    public event Action? BeforeSave;
    public event Action<string>? StatusReported;
    public event Action<DocumentSessionViewModel, bool>? DocumentSaved;
    public event Action<DocumentSessionViewModel>? BlocksSynced;
    public event Action<string, string>? BlockTextEdited;

    private async Task ProcessWorkerQueueAsync()
    {
        try
        {
            await foreach (var work in _workerChannel.Reader.ReadAllAsync(_workerCts.Token))
            {
                try { await work().ConfigureAwait(false); }
                catch (Exception ex) { Diagnostics.Error("Document worker error: " + ex.Message); }
            }
        }
        catch (OperationCanceledException) { }
    }

    private void EnqueueWorker(Action action)
        => _workerChannel.Writer.TryWrite(() => { action(); return Task.CompletedTask; });

    private void RunOnUI(Action action)
    {
        if (_disposed) return;
        if (_uiDispatch is null) { action(); return; }
        _uiDispatch(() => { if (!_disposed) action(); });
    }

    private void ApplyRemotePatchOnUI() => RunOnUI(() =>
    {
        lock (_host.SyncRoot) { SyncBlocks(); NormalizeMarkdownPrefixes(); }
        IsDirty = true;
    });

    private void OnHostPatch(Patch patch)
    {
        if (!_localEdit) ApplyRemotePatchOnUI();
    }

    private void OnSessionRemotePatch(Patch patch) => ApplyRemotePatchOnUI();

    public void OnRemoteOpsMerged()
        => RunOnUI(() =>
        {
            lock (_host.SyncRoot)
            {
                SyncBlocks();
                NormalizeMarkdownPrefixes();
            }
            EnqueueWorker(() =>
            {
                _host.CommitPending("sync");
            });
        });

    private bool ApplyLocal(JsonObject command, bool coalesce = false)
    {
        if (_host.Session.Document.Locked)
        {
            Status = "Page is locked";
            return false;
        }
        var previous = _localEdit;
        _localEdit = true;
        try
        {
            var ok = _host.ApplyCommand(command, null, coalesce);
            if (ok) Interlocked.Increment(ref _editVersion);
            return ok;
        }
        finally { _localEdit = previous; }
    }

    public void BeginUndoGroup() => _host.BeginUndoGroup();
    public void EndUndoGroup() => _host.EndUndoGroup();

    public void SetSelection(string blockId, int anchor, int head, bool updateLatestHistory = false)
    {
        var sel = new Selection { BlockId = blockId, Anchor = anchor, Head = head };
        if (updateLatestHistory) _host.Session.UpdateLatestAfterSelection(sel);
        else _host.Session.SetSelection(sel);
    }

    public bool LoadFromDisk(string path)
    {
        _autosaveTimer?.Stop();
        if (!_host.LoadFromDisk(path)) { Status = "Could not open document."; return false; }
        Interlocked.Increment(ref _editVersion);
        IsDirty = false;
        SyncBlocks();
        OnPropertyChanged(nameof(DocumentPath));
        OnPropertyChanged(nameof(CurrentTitle));
        OnPropertyChanged(nameof(CurrentRelativePath));
        OnPropertyChanged(nameof(HasUnsavedChanges));
        Status = "Opened " + CurrentTitle;
        return true;
    }

    public bool CreateUntitled()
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
        OnPropertyChanged(nameof(DocumentPath));
        OnPropertyChanged(nameof(CurrentTitle));
        OnPropertyChanged(nameof(CurrentRelativePath));
        return true;
    }

    private bool EnsureDocument()
    {
        if (_host.DocumentPath is not null) return true;
        return CreateUntitled();
    }

    public void NotifyPreferencesChanged()
    {
        OnPropertyChanged(nameof(EditorWidth));
        OnPropertyChanged(nameof(EffectiveFontFamily));
        foreach (var block in Blocks)
        {
            block.NotifyFontChanged();
            block.NotifyDebugBorderChanged();
        }
    }

    private static string GroupOf(string type) => type switch
    {
        "bullet" or "numberedList" or "todo" => "list",
        "heading" => "heading",
        _ => type
    };

    private static double GapBefore(string type, string? previous)
    {
        if (previous is null) return 16;
        if (GroupOf(type) == GroupOf(previous))
            return GroupOf(type) == "list" ? 4 : 6;
        return type == "heading" ? 20 : 14;
    }

    private static bool TryParseMarkdownPrefix(string text, out string type, out string remaining,
        out int level, out bool? isChecked, JsonObject metadata, bool requireCodeLanguage = false)
    {
        type = string.Empty;
        remaining = string.Empty;
        level = 0;
        isChecked = null;

        var hashes = text.TakeWhile(c => c == '#').Count();
        if (hashes is >= 1 and <= 6 && text.Length > hashes && text[hashes] == ' ')
        {
            type = "heading"; level = hashes; remaining = text[(hashes + 1)..];
            return true;
        }
        if (text.StartsWith("> [!", StringComparison.Ordinal) && text.Contains(']'))
        {
            var end = text.IndexOf(']');
            metadata["calloutType"] = text[4..end].ToLowerInvariant();
            type = "callout"; remaining = text[(end + 1)..].TrimStart();
            return true;
        }
        if ((text.StartsWith("```", StringComparison.Ordinal) || text.StartsWith("~~~", StringComparison.Ordinal))
            && (!requireCodeLanguage || text.Length > 3))
        {
            var language = text[3..].Trim();
            if (language.Length > 0) metadata["codeLanguage"] = language;
            type = "code"; remaining = string.Empty;
            return true;
        }
        if (text.StartsWith("- [+] ", StringComparison.Ordinal))
        { type = "toggle"; remaining = text[6..]; metadata["collapsed"] = false; return true; }
        if (text.StartsWith("- [ ] ", StringComparison.Ordinal))
        { type = "todo"; remaining = text[6..]; return true; }
        if (text.StartsWith("- [] ", StringComparison.Ordinal))
        { type = "todo"; remaining = text[5..]; return true; }
        if (text.StartsWith("- [x] ", StringComparison.OrdinalIgnoreCase))
        { type = "todo"; remaining = text[6..]; isChecked = true; return true; }
        if (text.Length >= 2 && text[1] == ' ' && text[0] is '-' or '*' or '+')
        { type = "bullet"; remaining = text[2..]; return true; }
        if (text.StartsWith("> ", StringComparison.Ordinal))
        { type = "quote"; remaining = text[2..]; return true; }
        if (text.TrimEnd() is "---" or "***" or "___")
        { type = "divider"; remaining = string.Empty; return true; }
        var dot = text.IndexOf(". ", StringComparison.Ordinal);
        if (dot > 0 && text[..dot].All(char.IsDigit))
        { type = "numberedList"; remaining = text[(dot + 2)..]; return true; }
        return false;
    }

    private void NormalizeMarkdownPrefixes()
    {
        var commands = new List<JsonObject>();
        foreach (var block in Blocks.Where(b => b.Type == "paragraph").ToList())
        {
            var text = block.Text;
            var metadata = new JsonObject();
            string type, remaining;
            int level = 0;
            bool? isChecked = null;

            if (text.StartsWith("![", StringComparison.Ordinal) && text.Contains("](") && text.EndsWith(')'))
            {
                var split = text.IndexOf("](", StringComparison.Ordinal);
                remaining = text[2..split];
                metadata["imageSource"] = text[(split + 2)..^1];
                type = "image";
            }
            else if (text.StartsWith("$$", StringComparison.Ordinal) && text.EndsWith("$$", StringComparison.Ordinal)
                     && text.Length > 4)
            { type = "math"; remaining = text[2..^2].Trim(); }
            else if (!TryParseMarkdownPrefix(text, out type, out remaining, out level, out isChecked, metadata))
                continue;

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

    public void SyncBlocks()
    {
        var sourceBlocks = _host.Session.Document.Blocks;
        if (sourceBlocks.Count == 0)
        {
            if (Blocks.Count > 0) Blocks.Clear();
            BlocksSynced?.Invoke(this);
            return;
        }

        Dictionary<string, BlockViewModel> blockById;
        if (Blocks.Count == 0)
        {
            var initial = new List<BlockViewModel>(sourceBlocks.Count);
            blockById = new Dictionary<string, BlockViewModel>(sourceBlocks.Count, StringComparer.Ordinal);
            for (var index = 0; index < sourceBlocks.Count; ++index)
            {
                var src = sourceBlocks[index];
                if (src.Id.Length == 0) continue;
                var created = new BlockViewModel { Id = src.Id };
                created.Sync(src);
                initial.Add(created);
                blockById[src.Id] = created;
            }
            Blocks.ReplaceAll(initial);
        }
        else
        {
            blockById = new Dictionary<string, BlockViewModel>(Blocks.Count, StringComparer.Ordinal);
            foreach (var b in Blocks) blockById[b.Id] = b;
            var incomingIds = new HashSet<string>(sourceBlocks.Count, StringComparer.Ordinal);

            for (var index = 0; index < sourceBlocks.Count; ++index)
            {
                var src = sourceBlocks[index];
                if (src.Id.Length == 0) continue;
                incomingIds.Add(src.Id);

                if (blockById.TryGetValue(src.Id, out var existing))
                {
                    existing.Sync(src);
                    if (index >= Blocks.Count || !ReferenceEquals(Blocks[index], existing))
                    {
                        var current = Blocks.IndexOf(existing);
                        if (current >= 0 && current != index) Blocks.Move(current, Math.Min(index, Blocks.Count - 1));
                    }
                }
                else
                {
                    var created = new BlockViewModel { Id = src.Id };
                    created.Sync(src);
                    Blocks.Insert(Math.Min(index, Blocks.Count), created);
                    blockById[src.Id] = created;
                }
            }

            for (var i = Blocks.Count - 1; i >= 0; --i)
            {
                if (!incomingIds.Contains(Blocks[i].Id))
                {
                    blockById.Remove(Blocks[i].Id);
                    Blocks.RemoveAt(i);
                }
            }
        }

        for (var i = 0; i < Blocks.Count; ++i)
        {
            var block = Blocks[i];
            var level = 0;
            var parent = block.ParentId;
            while (parent.Length > 0 && level < 8 && blockById.TryGetValue(parent, out var next))
            {
                ++level;
                parent = next.ParentId;
            }
            block.SetIndent(level, GapBefore(block.Type, i > 0 ? Blocks[i - 1].Type : null));
        }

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
            var alwaysBreaks = block.Type is "heading" or "divider" or "image" or "table"
                or "columns" or "column" or "code" or "callout" or "math" or "diagram" or "chart";
            if (alwaysBreaks || !string.IsNullOrWhiteSpace(block.Text))
                numbers.Remove(block.ParentId);
        }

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

        BlocksSynced?.Invoke(this);
    }

    private int IndexOfBlockId(string id)
    {
        for (int i = 0; i < Blocks.Count; i++)
            if (Blocks[i].Id == id) return i;
        return -1;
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
            BlockTextEdited?.Invoke(block.Id, text);
            if (block.Type == "heading" && IsGridFullPage)
                OnPropertyChanged(nameof(CurrentTitle));
            IsDirty = true;
            if (Status != "Edited") Status = "Edited";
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

    public void ToggleFormat(string blockId, int start, int end, string format)
    {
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
        SyncBlocks();
        IsDirty = true;
    }

    /// <summary>Toggles an attribute span (color/highlight/link/…) over a raw range.</summary>
    public void ToggleSpan(string blockId, int start, int end, string kind, string value = "")
    {
        if (!ApplyLocal(new JsonObject
        {
            ["type"] = "toggleSpan", ["blockId"] = blockId,
            ["start"] = start, ["end"] = end, ["format"] = kind, ["text"] = value
        }))
        {
            Status = "Could not apply span format.";
            return;
        }
        SyncBlocks();
        IsDirty = true;
    }

    public void SetBlockSpans(string blockId, IReadOnlyList<BlockSpan> spans)
    {
        var metadata = new JsonObject
        {
            [BlockSpan.MetadataKey] = Json.FromVariant(BlockSpanOps.ToVariant(spans))?.DeepClone()
        };
        if (!ApplyLocal(new JsonObject
        {
            ["type"] = "setSpans", ["blockId"] = blockId, ["metadata"] = metadata
        }))
        {
            Status = "Could not update spans.";
            return;
        }
        SyncBlocks();
        IsDirty = true;
    }

    /// <summary>Deep-duplicates a block subtree (fresh ids) right after the original.
    /// Returns the new subtree root id, or empty on failure.</summary>
    public string DuplicateBlock(string id)
    {
        if (!EnsureDocument()) return string.Empty;
        List<Block> clones;
        int insertRow;
        lock (_host.SyncRoot)
        {
            var doc = _host.Session.Document;
            clones = doc.CloneSubtreeWithNewIds(id);
            if (clones.Count == 0) return string.Empty;
            var subtreeIds = doc.CollectSubtreeIds(id);
            insertRow = subtreeIds.Count == 0 ? doc.Count : subtreeIds.Max(sid => doc.IndexOf(sid)) + 1;
        }
        InsertClonesAt(clones, insertRow);
        return clones[0].Id;
    }

    /// <summary>Inserts pre-cloned blocks (block clipboard paste) after a block.</summary>
    public string InsertBlockClones(IReadOnlyList<Block> clones, string afterId)
    {
        if (clones.Count == 0 || !EnsureDocument()) return string.Empty;
        var anchor = afterId.Length > 0 ? IndexOfBlockId(afterId) : Blocks.Count - 1;
        InsertClonesAt(clones, Math.Clamp(anchor + 1, 0, Blocks.Count));
        return clones[0].Id;
    }

    private void InsertClonesAt(IReadOnlyList<Block> clones, int insertRow)
    {
        BeginUndoGroup();
        try
        {
            for (var i = 0; i < clones.Count; ++i)
            {
                var clone = clones[i];
                var command = new JsonObject
                {
                    ["type"] = "insertBlock",
                    ["blockId"] = clone.Id,
                    ["blockType"] = (int)clone.Type,
                    ["text"] = clone.Text,
                    ["headingLevel"] = clone.HeadingLevel,
                    ["position"] = insertRow + i
                };
                var metadata = new JsonObject();
                foreach (var pair in clone.Metadata)
                    metadata[pair.Key] = Json.FromVariant(pair.Value)?.DeepClone();
                if (clone.ParentId.Length > 0) metadata["parentId"] = clone.ParentId;
                if (metadata.Count > 0) command["metadata"] = metadata;
                ApplyLocal(command);
            }
        }
        finally { EndUndoGroup(); }
        SyncBlocks();
        LastInsertedBlockId = clones[0].Id;
        IsDirty = true;
    }

    /// <summary>Moves a block one sibling step up/down (Alt+Arrow). Returns success.</summary>
    public bool MoveBlockSibling(string id, int delta)
    {
        var block = Blocks.FirstOrDefault(b => b.Id == id);
        if (block is null) return false;
        var siblings = Blocks.Where(b => string.Equals(b.ParentId, block.ParentId, StringComparison.Ordinal)).ToList();
        var index = siblings.FindIndex(b => string.Equals(b.Id, id, StringComparison.Ordinal));
        var destination = index + delta;
        if (index < 0 || destination < 0 || destination >= siblings.Count) return false;
        MoveBlockToParent(id, block.ParentId, destination);
        return true;
    }

    public List<FindMatch> FindMatches(string query, bool caseSensitive = false)
    {
        lock (_host.SyncRoot)
        {
            return FindReplace.Find(_host.Session.Document, query, caseSensitive);
        }
    }

    public bool ReplaceMatch(FindMatch match, string replacement)
    {
        var block = Blocks.FirstOrDefault(b => b.Id == match.BlockId);
        if (block is null) return false;
        var s = Math.Clamp(match.Start, 0, block.Text.Length);
        var e = Math.Clamp(match.End, s, block.Text.Length);
        SetBlockText(block, block.Text[..s] + replacement + block.Text[e..]);
        return true;
    }

    public int ReplaceAllMatches(string query, string replacement, bool caseSensitive)
    {
        if (FindMatches(query, caseSensitive).Count == 0) return 0;
        var total = 0;
        BeginUndoGroup();
        try
        {
            foreach (var block in Blocks.ToList())
            {
                var newText = FindReplace.ReplaceAllInText(block.Text, query, replacement, out var count, caseSensitive);
                if (count == 0) continue;
                total += count;
                SetBlockText(block, newText);
            }
        }
        finally { EndUndoGroup(); }
        SyncBlocks();
        IsDirty = true;
        Status = total == 1 ? "Replaced 1 match" : $"Replaced {total} matches";
        return total;
    }

    /// <summary>
    /// Pastes (possibly multi-line) text at a selection: the first line splices into
    /// the current block, middle/last lines become new typed blocks (markdown
    /// prefixes honored), and the suffix after the selection joins the last line.
    /// Returns where the caret should land.
    /// </summary>
    public (string FocusBlockId, int Caret) PasteMultilineText(string blockId, int selStart, int selEnd, string text)
    {
        var block = Blocks.FirstOrDefault(b => b.Id == blockId);
        if (block is null) return (blockId, 0);
        var normalized = text.Replace("\r\n", "\n", StringComparison.Ordinal)
                             .Replace("\r", "\n", StringComparison.Ordinal);
        var lines = normalized.Split('\n');
        if (lines.Length > 1 && lines[^1].Length == 0 && normalized.EndsWith('\n'))
            lines = lines[..^1];
        var s = Math.Clamp(Math.Min(selStart, selEnd), 0, block.Text.Length);
        var e = Math.Clamp(Math.Max(selStart, selEnd), s, block.Text.Length);

        if (lines.Length <= 1)
        {
            var insert = lines.Length == 1 ? lines[0] : string.Empty;
            SetBlockText(block, block.Text[..s] + insert + block.Text[e..]);
            return (blockId, s + insert.Length);
        }

        var prefix = block.Text[..s];
        var suffix = block.Text[e..];
        string? focusId = null;
        var focusCaret = 0;
        BeginUndoGroup();
        try
        {
            SetBlockText(block, prefix + lines[0]);
            var afterId = block.Id;
            for (var i = 1; i < lines.Length; ++i)
            {
                var isLast = i == lines.Length - 1;
                var lineText = lines[i];
                string type = "paragraph";
                var remaining = lineText;
                var level = 0;
                bool? isChecked = null;
                var meta = new JsonObject();
                if (!TryParseMarkdownPrefix(lineText, out type, out remaining, out level, out isChecked, meta))
                {
                    type = "paragraph";
                    remaining = lineText;
                }
                var useText = isLast ? remaining + suffix : remaining;
                if (isLast && remaining.Length == 0 && suffix.Length > 0 && type == "divider")
                {
                    type = "paragraph";
                    useText = suffix;
                }
                AddBlock(type, afterId);
                var created = Blocks.FirstOrDefault(b => b.Id == LastInsertedBlockId);
                if (created is null) break;
                if (level > 0 && created.Type == "heading" && created.HeadingLevel != level)
                    SetBlockType(created.Id, "heading", level);
                if (useText.Length > 0 && created.Text != useText)
                    SetBlockText(created, useText);
                if (isChecked is true) SetChecked(created, true);
                foreach (var kv in meta)
                {
                    if (kv.Key is "calloutType" or "codeLanguage" && kv.Value is JsonValue jv
                        && jv.TryGetValue<string>(out var metaValue))
                        SetBlockMetadata(created.Id, kv.Key, metaValue);
                }
                afterId = created.Id;
                if (isLast)
                {
                    focusId = created.Id;
                    focusCaret = remaining.Length;
                }
            }
        }
        finally { EndUndoGroup(); }
        return (focusId ?? block.Id, focusId is null ? s + lines[0].Length : focusCaret);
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
        if (text != block.Text) SetBlockText(block, text);

        // Also clear attribute spans over the (final-coordinate) range.
        SyncBlocks();
        var synced = Blocks.FirstOrDefault(b => b.Id == id);
        if (synced is not null && synced.EngineSpans.Count > 0)
        {
            var kept = BlockSpanOps.Subtract(synced.EngineSpans, s, e, synced.Text.Length);
            if (!kept.SequenceEqual(synced.EngineSpans))
                SetBlockSpans(id, kept);
        }
    }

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

    public bool HandleBackspace(BlockViewModel block, int caret)
    {
        if (caret > 0) return false;
        var index = Blocks.IndexOf(block);
        if (index <= 0) return true;

        static bool Structural(BlockViewModel b)
            => BlockCatalog.IsStructural(BlockTypes.FromName(b.Type));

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

    public void DeleteBlock(string id)
    {
        var index = IndexOfBlockId(id);
        if (index < 0) return;
        RemoveBlock(id);
        var focus = Blocks.Count == 0 ? string.Empty
            : Blocks[Math.Min(index, Blocks.Count - 1)].Id;
        if (focus.Length > 0) RequestFocus(focus, 0);
        Status = "Block deleted";
    }

    public bool AutoFormatBlock(BlockViewModel block, string text)
    {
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

        if (block.Type == "bullet")
        {
            if (text.StartsWith("[ ] ", StringComparison.Ordinal)) return Convert(Option("todo"), text[4..]);
            if (text.StartsWith("[] ", StringComparison.Ordinal)) return Convert(Option("todo"), text[3..]);
            if (text.StartsWith("[x] ", StringComparison.OrdinalIgnoreCase)) return Convert(Option("todo"), text[4..], checkedState: true);
            if (text.StartsWith("[+] ", StringComparison.Ordinal)) return Convert(Option("toggle"), text[4..]);
            return false;
        }

        if (block.Type == "quote")
        {
            if (text.StartsWith("[!", StringComparison.Ordinal) && text.Contains(']'))
            {
                var end = text.IndexOf(']');
                var kind = text[2..end].ToLowerInvariant();
                var calloutRemaining = text[(end + 1)..].TrimStart();
                BeginUndoGroup();
                try
                {
                    SetBlockType(block.Id, Option("callout").Name);
                    SetBlockText(block, calloutRemaining);
                    SetBlockMetadata(block.Id, "calloutType", kind);
                    RequestFocus(block.Id, calloutRemaining.Length);
                    return true;
                }
                finally { EndUndoGroup(); }
            }
            return false;
        }

        if (block.Type != "paragraph") return false;

        var meta = new JsonObject();
        if (!TryParseMarkdownPrefix(text, out var type, out var remaining, out var level, out var isChecked, meta, requireCodeLanguage: true))
            return false;

        BeginUndoGroup();
        try
        {
            if (type == "divider")
            {
                SetBlockText(block, string.Empty);
                SetBlockType(block.Id, Option("divider").Name);
                AddBlock("paragraph", block.Id);
                RequestFocus(LastInsertedBlockId, 0);
                return true;
            }
            SetBlockType(block.Id, type, level);
            SetBlockText(block, remaining);
            if (isChecked is true) SetChecked(block, true);
            foreach (var kv in meta)
            {
                if (kv.Key == "calloutType" && kv.Value is JsonValue cv && cv.TryGetValue<string>(out var ct))
                    SetBlockMetadata(block.Id, "calloutType", ct);
                else if (kv.Key == "codeLanguage" && kv.Value is JsonValue lv && lv.TryGetValue<string>(out var cl))
                    SetBlockMetadata(block.Id, "codeLanguage", cl);
            }
            RequestFocus(block.Id, remaining.Length);
            return true;
        }
        finally { EndUndoGroup(); }
    }

    public void IndentBlock(string id, int delta)
    {
        var index = IndexOfBlockId(id);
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
        var block = _host.Session.Document.FindBlock(blockId);
        if (block is null || !block.Metadata.TryGetValue(key, out var val) || val is null) return null;
        return Json.FromVariant(val) as JsonObject;
    }

    private void UpdateTableMetadata(string blockId, Func<JsonObject, bool> mutate, string? status = null)
    {
        var table = CurrentMetadata(blockId, "table");
        if (table is null || !mutate(table)) return;
        SetBlockMetadata(blockId, "table", Json.ToVariantMap(table));
        if (status is not null) Status = status;
    }

    public void SetTableCell(string blockId, string rowId, string columnId, string text)
    {
        var block = Blocks.FirstOrDefault(b => b.Id == blockId);
        if (block?.Type != "table") return;
        UpdateTableMetadata(blockId, table =>
        {
            if (Json.Get(table, "rows") is not JsonArray rows) return false;
            foreach (var node in rows)
            {
                if (node is not JsonObject row
                    || !string.Equals(Json.Str(Json.Get(row, "id")), rowId, StringComparison.Ordinal)) continue;
                if (Json.Get(row, "cells") is not JsonObject cells) return false;
                cells[columnId] = text;
                return true;
            }
            return false;
        });
    }

    public void AddTableRow(string blockId)
    {
        UpdateTableMetadata(blockId, table =>
        {
            if (Json.Get(table, "columns") is not JsonArray columns || Json.Get(table, "rows") is not JsonArray rows) return false;
            var cells = new Dictionary<string, object?>(StringComparer.Ordinal);
            var index = 1;
            foreach (var node in columns)
                if (node is JsonObject column)
                    cells[Json.Str(Json.Get(column, "id"))] = string.Empty;
            while (rows.Any(r => string.Equals(Json.Str(Json.Get(r as JsonObject, "id")), "r" + index, StringComparison.Ordinal)))
                ++index;
            rows.Add(new JsonObject { ["id"] = "r" + index, ["cells"] = Json.FromVariant(cells)?.DeepClone() });
            return true;
        }, "Row added");
    }

    public void AddTableColumn(string blockId)
    {
        UpdateTableMetadata(blockId, table =>
        {
            if (Json.Get(table, "columns") is not JsonArray columns || Json.Get(table, "rows") is not JsonArray rows) return false;
            var index = columns.Count + 1;
            var id = "c" + index;
            while (columns.Any(c => string.Equals(Json.Str(Json.Get(c as JsonObject, "id")), id, StringComparison.Ordinal)))
                id = "c" + ++index;
            columns.Add(new JsonObject { ["id"] = id, ["width"] = 160 });
            foreach (var node in rows)
                if (node is JsonObject row && Json.Get(row, "cells") is JsonObject cells)
                    cells[id] = string.Empty;
            return true;
        }, "Column added");
    }

    public void RemoveTableRow(string blockId, string rowId)
    {
        UpdateTableMetadata(blockId, table =>
        {
            if (Json.Get(table, "rows") is not JsonArray rows || rows.Count <= 1) return false;
            for (int i = 0; i < rows.Count; i++)
            {
                if (rows[i] is JsonObject r && string.Equals(Json.Str(Json.Get(r, "id")), rowId, StringComparison.Ordinal))
                {
                    rows.RemoveAt(i);
                    return true;
                }
            }
            return false;
        }, "Row removed");
    }

    public void RemoveTableColumn(string blockId, string colId)
    {
        UpdateTableMetadata(blockId, table =>
        {
            if (Json.Get(table, "columns") is not JsonArray columns || columns.Count <= 1) return false;
            int idx = -1;
            for (int i = 0; i < columns.Count; i++)
            {
                if (columns[i] is JsonObject c && string.Equals(Json.Str(Json.Get(c, "id")), colId, StringComparison.Ordinal))
                {
                    idx = i;
                    break;
                }
            }
            if (idx < 0) return false;
            columns.RemoveAt(idx);
            if (Json.Get(table, "rows") is JsonArray rows)
            {
                foreach (var node in rows)
                    if (node is JsonObject row && Json.Get(row, "cells") is JsonObject cells)
                        cells.Remove(colId);
            }
            return true;
        }, "Column removed");
    }

    public void ToggleCollapsed(string blockId)
    {
        var block = Blocks.FirstOrDefault(b => b.Id == blockId);
        if (block?.Type != "toggle") return;
        SetBlockMetadata(blockId, "collapsed", !block.IsCollapsed);
    }

    public void SetImageSource(string blockId, string source)
    {
        var block = Blocks.FirstOrDefault(b => b.Id == blockId);
        if (block?.Type != "image") return;
        var trimmed = source.Trim();
        if (!ApplyLocal(new JsonObject
        {
            ["type"] = "setImageSource", ["blockId"] = blockId, ["imageSource"] = trimmed
        })) return;
        block.ImageSource = trimmed;
        IsDirty = true;
        Status = "Image updated";
    }

    public void SetImageWidthRatio(string blockId, double ratio)
    {
        var block = Blocks.FirstOrDefault(b => b.Id == blockId);
        if (block?.Type != "image") return;
        var clamped = Math.Clamp(ratio, 0.2, 1.0);
        if (!ApplyLocal(new JsonObject
        {
            ["type"] = "setImageWidthRatio", ["blockId"] = blockId, ["imageWidthRatio"] = clamped
        })) return;
        block.ImageWidthRatio = clamped;
        IsDirty = true;
    }

    public string? CoverUrl => _host.Session.Document.CoverUrl;
    public float CoverOffsetY => _host.Session.Document.CoverOffsetY;
    public string? PageIcon => _host.Session.Document.PageIcon;
    public string? PageFontStyle => _host.Session.Document.FontStyle;
    public bool? PageSmallText => _host.Session.Document.SmallText;
    public bool IsPageLocked => _host.Session.Document.Locked;
    public bool PropertiesExpanded => _host.Session.Document.PropertiesExpanded;
    public string? GridId => _host.Session.Document.GridId;
    public IReadOnlyDictionary<string, string> PageProperties => _host.Session.Document.PageProperties;

    public bool EffectiveFullWidth => _host.Session.Document.IsFullWidth;

    public bool EffectiveSmallText => _host.Session.Document.SmallText ?? false;

    public string EffectiveFontFamily => (_host.Session.Document.FontStyle ?? "default") switch
    {
        "serif" => Preferences.Instance.ResolveFontFamily("Serif"),
        "mono" => Preferences.Instance.ResolveCodeFont(),
        _ => Preferences.Instance.ResolveEditorFontFamily()
    };

    public void SetCover(string? url, float offsetY = 0.5f)
    {
        if (IsPageLocked) { Status = "Page is locked"; return; }
        _host.Session.Document.SetCover(url, offsetY);
        IsDirty = true;
        Status = string.IsNullOrWhiteSpace(url) ? "Cover removed" : "Cover updated";
    }

    public void SetCoverOffsetY(float offsetY)
    {
        if (IsPageLocked) return;
        _host.Session.Document.SetCoverOffsetY(offsetY);
        IsDirty = true;
    }

    public void SetPageIcon(string? icon)
    {
        if (IsPageLocked) { Status = "Page is locked"; return; }
        _host.Session.Document.SetPageIcon(icon);
        IsDirty = true;
        Status = string.IsNullOrWhiteSpace(icon) ? "Icon removed" : "Icon updated";
    }

    public void SetPageFontStyle(string? fontStyle)
    {
        _host.Session.Document.SetFontStyle(fontStyle);
        IsDirty = true;
        NotifyPreferencesChanged();
    }

    public void SetPageSmallText(bool? smallText)
    {
        _host.Session.Document.SetSmallText(smallText);
        IsDirty = true;
    }

    public void SetPageFullWidth(bool fullWidth)
    {
        _host.Session.Document.SetFullWidth(fullWidth);
        IsDirty = true;
        OnPropertyChanged(nameof(EditorWidth));
    }

    public void SetPageLocked(bool locked)
    {
        _host.Session.Document.SetLocked(locked);
        IsDirty = true;
        Status = locked ? "Page locked" : "Page unlocked";
    }

    public void SetPropertiesExpanded(bool expanded)
    {
        _host.Session.Document.SetPropertiesExpanded(expanded);
        IsDirty = true;
    }

    public void SetPageProperty(string key, string? value)
    {
        if (IsPageLocked) { Status = "Page is locked"; return; }
        _host.Session.Document.SetPageProperty(key, value);
        IsDirty = true;
    }

    public IReadOnlyList<string> GetPageTags()
    {
        var list = new List<string>();
        foreach (var kv in _host.Session.Document.PageProperties)
        {
            if (string.Equals(kv.Key, "Tag", StringComparison.OrdinalIgnoreCase) && !string.IsNullOrWhiteSpace(kv.Value))
                list.Add(kv.Value);
            else if (kv.Key.StartsWith("tag:", StringComparison.OrdinalIgnoreCase))
                list.Add(kv.Key[4..]);
        }
        return list;
    }

    public bool HasTag(string tag)
    {
        var norm = TagStore.Normalize(tag);
        if (norm.Length == 0) return false;
        return _host.Session.Document.PageProperties.ContainsKey("tag:" + norm);
    }

    public string AddTag(string rawTag)
    {
        if (IsPageLocked) { Status = "Page is locked"; return string.Empty; }
        var tag = TagStore.Register(AppPaths.DocumentsDirectory(), rawTag);
        if (tag.Length == 0) return string.Empty;
        _host.Session.Document.SetPageProperty("tag:" + tag, tag);
        IsDirty = true;
        return tag;
    }

    public void RemoveTag(string tag)
    {
        if (IsPageLocked) { Status = "Page is locked"; return; }
        var norm = TagStore.Normalize(tag);
        if (norm.Length == 0) return;
        _host.Session.Document.SetPageProperty("tag:" + norm, null);
        if (_host.Session.Document.PageProperties.TryGetValue("Tag", out var legacy) &&
            string.Equals(legacy, norm, StringComparison.OrdinalIgnoreCase))
            _host.Session.Document.SetPageProperty("Tag", null);
        IsDirty = true;
    }

    public IReadOnlyList<string> GetAvailableTags(string? filter = null)
    {
        var set = new HashSet<string>(TagStore.GetAll(AppPaths.DocumentsDirectory()), StringComparer.OrdinalIgnoreCase);
        foreach (var t in GetPageTags()) set.Add(t);
        if (string.IsNullOrWhiteSpace(filter))
            return set.OrderBy(t => t, StringComparer.OrdinalIgnoreCase).ToArray();
        var q = filter.Trim();
        return set.Where(t => t.Contains(q, StringComparison.OrdinalIgnoreCase))
                  .OrderBy(t => t, StringComparer.OrdinalIgnoreCase)
                  .ToArray();
    }

    private long _cachedStatsVersion = -1;
    private (int Words, int Minutes) _cachedStats;

    public (int Words, int Minutes) GetWordCountAndReadingTime()
    {
        var ver = Interlocked.Read(ref _editVersion);
        if (_cachedStatsVersion == ver) return _cachedStats;
        int words = 0;
        for (int i = 0; i < Blocks.Count; i++)
        {
            var text = Blocks[i].Text;
            if (string.IsNullOrWhiteSpace(text)) continue;
            bool inWord = false;
            for (int c = 0; c < text.Length; c++)
            {
                if (char.IsWhiteSpace(text[c])) inWord = false;
                else if (!inWord) { inWord = true; words++; }
            }
        }
        int mins = words == 0 ? 0 : Math.Max(1, (int)Math.Ceiling(words / 200.0));
        _cachedStats = (words, mins);
        _cachedStatsVersion = ver;
        return _cachedStats;
    }

    public SubpageInfo? CreateAndLinkSubpage(string blockId, string? title = null, string? icon = null)
    {
        if (IsPageLocked) { Status = "Page is locked"; return null; }
        EnsureDocument();
        var info = SubpageHelper.CreateSubpage(DocumentPath, title, icon);
        var meta = new JsonObject
        {
            ["pagePath"] = info.RelativePath,
            ["title"] = info.Title,
            ["thumbnail"] = info.Icon ?? string.Empty
        };
        if (!ApplyLocal(new JsonObject
        {
            ["type"] = "setMetadata",
            ["blockId"] = blockId,
            ["metadata"] = meta
        })) return null;
        SyncBlocks();
        IsDirty = true;
        Status = "Sub-page created: " + info.Title;
        return info;
    }

    public void SyncBlockContent(string blockId, string syncId, string content, string? title = null)
    {
        if (IsPageLocked) { Status = "Page is locked"; return; }
        var id = string.IsNullOrWhiteSpace(syncId) ? SyncedBlockStore.CreateSyncId() : syncId;
        var root = AppPaths.DocumentsDirectory();
        var entry = SyncedBlockStore.Upsert(root, id, title, content, DocumentPath);
        var meta = new JsonObject
        {
            ["syncId"] = entry.SyncId,
            ["title"] = entry.Title
        };
        ApplyLocal(new JsonObject
        {
            ["type"] = "setMetadata",
            ["blockId"] = blockId,
            ["metadata"] = meta
        });
        var block = Blocks.FirstOrDefault(b => b.Id == blockId);
        if (block is not null && !string.Equals(block.Text, entry.Content, StringComparison.Ordinal))
            SetBlockText(block, entry.Content);
        IsDirty = true;
        Status = "Synced block updated";
    }

    public void SetColumnRatios(string blockId, IReadOnlyList<float> ratios)
    {
        if (IsPageLocked || ratios.Count == 0) return;
        var joined = string.Join(",", ratios.Select(r => Math.Clamp(r, 0.15f, 0.85f).ToString("0.###", System.Globalization.CultureInfo.InvariantCulture)));
        SetBlockMetadata(blockId, "columnRatios", joined);
    }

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
        Status = "Link inserted";
    }

    private void ApplyUndoRedo(Func<bool> action, string label, string emptyStatus)
    {
        bool ok;
        var previous = _localEdit;
        _localEdit = true;
        try { ok = action(); }
        finally { _localEdit = previous; }
        if (!ok) { Status = emptyStatus; return; }
        Interlocked.Increment(ref _editVersion);
        SyncBlocks();
        var sel = _host.Session.Selection;
        if (!sel.Empty) RequestFocus(sel.BlockId, sel.Anchor, sel.Head);
        IsDirty = true;
        Status = label;
    }

    public void Undo() => ApplyUndoRedo(_host.Undo, "Undo", "Nothing to undo");
    public void Redo() => ApplyUndoRedo(_host.Redo, "Redo", "Nothing to redo");

    private void CompleteSaveOnUI(bool ok, bool auto, string time, long? expectedVersion = null)
    {
        if (expectedVersion is { } v && Interlocked.Read(ref _editVersion) != v)
            return;
        if (ok)
        {
            if (!_host.IsModified)
            {
                IsDirty = false;
                OnPropertyChanged(nameof(HasUnsavedChanges));
            }
            LastSavedStatus = $"Last saved at {time}";
            Status = auto ? $"Saved automatically at {time}" : "Saved";
            DocumentSaved?.Invoke(this, auto);
        }
        else
        {
            Status = string.IsNullOrEmpty(_host.LastError) ? "Save failed." : $"Save failed: {_host.LastError}";
        }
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

        var saveVersion = Interlocked.Read(ref _editVersion);
        // Commit on this document's dedicated background worker thread so
        // disk I/O never blocks the UI thread or other open panes.
        EnqueueWorker(() =>
        {
            var ok = _host.CommitPending(auto ? "autosave" : "user-save");
            var time = DateTime.Now.ToString("HH:mm");
            RunOnUI(() => CompleteSaveOnUI(ok, auto, time, saveVersion));
        });
    }

    /// <summary>Synchronous save used during window closing or document discard/close.</summary>
    public bool SaveSync()
    {
        BeforeSave?.Invoke();
        _autosaveTimer?.Stop();
        if (!HasUnsavedChanges) return true;
        if (_host.DocumentPath is null && !EnsureDocument()) return false;
        var ok = _host.CommitPending("user-save");
        if (ok)
            CompleteSaveOnUI(true, false, DateTime.Now.ToString("HH:mm"));
        return ok;
    }

    private void OnAutosaveElapsed(object? sender, System.Timers.ElapsedEventArgs e)
        => RunOnUI(() => Save(auto: true));

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        if (_autosaveTimer is not null)
        {
            _autosaveTimer.Stop();
            _autosaveTimer.Elapsed -= OnAutosaveElapsed;
            _autosaveTimer.Dispose();
        }
        _workerChannel.Writer.TryComplete();
        _workerCts.Cancel();
        try { _workerTask.Wait(TimeSpan.FromSeconds(2)); } catch { }
        _host.PatchApplied -= OnHostPatch;
        _host.Session.RemoteApplied -= OnSessionRemotePatch;
        _host.Dispose();
        _workerCts.Dispose();
    }
}

public sealed class BatchObservableCollection<T> : ObservableCollection<T>
{
    public void ReplaceAll(IReadOnlyList<T> items)
    {
        CheckReentrancy();
        Items.Clear();
        for (var i = 0; i < items.Count; i++)
            Items.Add(items[i]);
        OnPropertyChanged(new PropertyChangedEventArgs("Count"));
        OnPropertyChanged(new PropertyChangedEventArgs("Item[]"));
        OnCollectionChanged(new NotifyCollectionChangedEventArgs(NotifyCollectionChangedAction.Reset));
    }
}
