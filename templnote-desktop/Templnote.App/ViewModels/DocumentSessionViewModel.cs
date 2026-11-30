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
        _host.Session.LightweightHistory = true;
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

    public string CurrentTitle => _host.DocumentPath is null
        ? "Untitled"
        : Path.GetFileNameWithoutExtension(_host.DocumentPath);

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
            if (!SetProperty(ref _isDirty, value)) return;
            OnPropertyChanged(nameof(HasUnsavedChanges));
            if (value)
            {
                _autosaveTimer?.Stop();
                _autosaveTimer?.Start();
            }
            else _autosaveTimer?.Stop();
        }
    }

    public bool HasUnsavedChanges => IsDirty || _host.IsModified;
    public bool HasBlocks => Blocks.Count > 0;
    public int LastFormatStart { get; private set; }
    public int LastFormatEnd { get; private set; }
    public double EditorWidth => Preferences.Instance.LineWidth == "Wide" ? 1180 : 860;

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

    private void OnHostPatch(Patch patch)
    {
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

    public bool LoadFromDisk(string path)
    {
        if (!_host.LoadFromDisk(path)) { Status = "Could not open document."; return false; }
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
        UpdateColumnGuides();
        foreach (var block in Blocks)
        {
            block.NotifyFontChanged();
            block.NotifyDebugBorderChanged();
        }
    }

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

    private static double GapBefore(string type, string? previous)
    {
        if (previous is null) return 16;
        if (GroupOf(type) == GroupOf(previous))
            return GroupOf(type) == "list" ? 4 : 6;
        return type == "heading" ? 20 : 14;
    }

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

    public void SyncBlocks()
    {
        var sourceBlocks = _host.Session.Document.Blocks;
        if (sourceBlocks.Count == 0)
        {
            if (Blocks.Count > 0) Blocks.Clear();
            UpdateColumnGuides();
            OnPropertyChanged(nameof(HasBlocks));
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
                    var current = Blocks.IndexOf(existing);
                    if (current >= 0 && current != index) Blocks.Move(current, index);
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

        UpdateColumnGuides();
        OnPropertyChanged(nameof(HasBlocks));
        BlocksSynced?.Invoke(this);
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
            BlockTextEdited?.Invoke(block.Id, text);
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
        var index = Blocks.ToList().FindIndex(b => b.Id == id);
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
            return false;
        }

        if (block.Type != "paragraph") return false;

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
        if ((text.StartsWith("```", StringComparison.Ordinal) || text.StartsWith("~~~", StringComparison.Ordinal)) && text.Length > 3)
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
        if (text.StartsWith("- [] ", StringComparison.Ordinal)) return Convert(Option("todo"), text[5..]);
        if (text.StartsWith("- [x] ", StringComparison.OrdinalIgnoreCase)) return Convert(Option("todo"), text[6..], checkedState: true);
        foreach (var marker in new[] { "- ", "* ", "+ " })
            if (text.StartsWith(marker, StringComparison.Ordinal)) return Convert(Option("bullet"), text[2..]);
        var dot = text.IndexOf(". ");
        if (dot > 0 && text[..dot].All(char.IsDigit)) return Convert(Option("numberedList"), text[(dot + 2)..]);
        return false;
    }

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

        // Commit on this document's dedicated background worker thread so
        // disk I/O never blocks the UI thread or other open panes.
        EnqueueWorker(() =>
        {
            var ok = _host.CommitPending(auto ? "autosave" : "user-save");
            var time = DateTime.Now.ToString("HH:mm");
            RunOnUI(() =>
            {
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
            });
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
        {
            IsDirty = false;
            OnPropertyChanged(nameof(HasUnsavedChanges));
            LastSavedStatus = $"Last saved at {DateTime.Now:HH:mm}";
            Status = "Saved";
            DocumentSaved?.Invoke(this, false);
        }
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
