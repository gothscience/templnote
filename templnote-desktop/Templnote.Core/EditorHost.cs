using System.Text.Json.Nodes;
using Templnote.Engine;
using Templnote.Store;
using Templnote.Sync;

namespace Templnote.Core;

public sealed class EditorHost : IDisposable
{
    private readonly DocumentStore _store;
    private readonly object _gate = new();
    private readonly List<Op> _pendingOps = new();
    private bool _modified;
    private bool _suppressBroadcast;

    public EditorSession Session { get; } = new();
    public string? DocumentPath { get; private set; }
    public int LoadedRevision { get; private set; }
    public bool AutoCommit { get; set; } = true;
    public bool IsStreaming { get; set; }
    public bool IsModified => _modified;
    public SyncManager? Sync { get; set; }

    public string LastError { get; private set; } = string.Empty;

    /// <summary>Lock shared by UI commands and background sync/control threads.</summary>
    public object SyncRoot => _gate;

    public event Action<Patch>? PatchApplied;

    public EditorHost(string? journalPath = null)
    {
        _store = new DocumentStore(journalPath);
        var gate = new CapabilityGate();
        gate.SetRole("local-human", CapabilityGate.Role.Owner);
        gate.SetRole("mini-harness", CapabilityGate.Role.Owner);
        Session.CapabilityGate = gate;
        Session.PatchApplied += patch => PatchApplied?.Invoke(patch);
    }

    public bool LoadFromDisk(string path)
    {
        lock (_gate)
        {
        if (Sync is null)
        {
            var direct = _store.LoadIntoSession(path, Session);
            if (!direct.Ok) return false;
            DocumentPath = path;
            LoadedRevision = direct.Value.Revision;
            _modified = false;
            _pendingOps.Clear();
            return true;
        }

        var loaded = _store.Load(path);
        if (!loaded.Ok) return false;
        var crdt = new CrdtDocumentState();
        if (!crdt.Load(loaded.Value.Document, out _)) return false;
        DocumentPath = path;
        LoadedRevision = loaded.Value.Revision;
        _modified = false;
        _pendingOps.Clear();
        // Make the CRDT state the session's backing store so local edits
        // are recorded in the op set that SyncManager broadcasts.
        Sync.Gate = _gate;
        Session.SetDocumentState(crdt);
        Sync.SetState(crdt);
        if (!Sync.Running) Sync.StartServer();
        return true;
        }
    }

    public string? CreateDocument(string title, string? directory = null)
    {
        var targetDirectory = string.IsNullOrWhiteSpace(directory)
            ? AppPaths.DocumentsDirectory()
            : directory;
        var path = AppPaths.UniqueDocumentPath(targetDirectory, title);
        var document = new JsonObject
        {
            ["format"] = "templnote",
            ["version"] = 1,
            ["blocks"] = new JsonArray
            {
                new JsonObject { ["id"] = Guid.NewGuid().ToString("D"), ["type"] = "paragraph", ["text"] = string.Empty }
            }
        };
        if (!_store.Initialize(path, document).Ok) return null;
        if (!LoadFromDisk(path)) return null;
        return path;
    }

    public bool ApplyCommand(JsonObject json, Actor? forcedActor = null, bool coalesce = false)
    {
        lock (_gate)
        {
            var command = Command.FromJson(json, out var error);
            if (error.Length > 0) { LastError = error; return false; }
            if (forcedActor is not null && Json.Str(Json.Get(json, "actor")).Length == 0)
                command.Actor = forcedActor.Clone();
            var applied = Session.Apply(command, coalesce);
            if (!applied.Ok) { LastError = applied.Error; return false; }
            LastError = string.Empty;
            // Record the ops before any auto-commit so the journal entry contains
            // the edit that triggered it.
            _pendingOps.AddRange(applied.Value.Ops);
            _modified = true;
            if (AutoCommit && !CommitPending("editor"))
            {
                CancelPending();
                LastError = "Commit failed: " + (DocumentPath is null ? "no document" : "store rejected the edit");
                return false;
            }
            // PatchApplied is raised by the session event subscribed in the
            // constructor, so undo/redo and remote patches are published too.
            // CRDT-backed sessions already contain these ops; push them to peers.
            if (!_suppressBroadcast) Sync?.Broadcast();
            return true;
        }
    }

    public bool Undo() => ApplyHistoryStep(Session.Undo);
    public bool Redo() => ApplyHistoryStep(Session.Redo);

    private bool ApplyHistoryStep(Func<bool> step)
    {
        lock (_gate)
        {
            var preStepHistory = Session.CaptureHistory();
            if (!step()) return false;
            _modified = true;
            if (AutoCommit && !CommitPending("editor"))
            {
                CancelPending(preStepHistory);
                return false;
            }
            Sync?.Broadcast();
            return true;
        }
    }

    public void BeginUndoGroup() { lock (_gate) Session.BeginUndoGroup(); }
    public void EndUndoGroup() { lock (_gate) Session.EndUndoGroup(); }

    public bool ApplyCommands(IEnumerable<JsonObject> commands, string label, Actor? actor, out string error)
    {
        lock (_gate)
        {
        error = string.Empty;
        var list = commands as IList<JsonObject> ?? commands.ToList();
        if (list.Count == 0) { error = "no commands"; return false; }
        var previous = AutoCommit;
        var previousSuppress = _suppressBroadcast;
        var preBatchHistory = Session.CaptureHistory();
        AutoCommit = false;
        _suppressBroadcast = true;
        try
        {
            foreach (var command in list)
            {
                if (!ApplyCommand(command, actor))
                {
                    CancelPending(preBatchHistory);
                    error = "command rejected";
                    return false;
                }
            }
            if (!CommitPending(label, actor))
            {
                CancelPending(preBatchHistory);
                error = "commit failed";
                return false;
            }
            Sync?.Broadcast();
            return true;
        }
        finally
        {
            _suppressBroadcast = previousSuppress;
            AutoCommit = previous;
        }
        }
    }

    public bool CommitPending(string label = "editor", Actor? actor = null)
    {
        lock (_gate)
        {
        if (DocumentPath is null) { LastError = "No document open."; return false; }
        var patch = new Patch
        {
            Actor = (actor ?? Session.Actor).Clone(),
            Lamport = Session.Lamport,
            TimestampMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds(),
            Ops = _pendingOps.Select(o => o.Clone()).ToList()
        };
        var docJson = Session.ToJson();
        var committed = _store.Commit(DocumentPath, LoadedRevision, docJson, patch, Session.Lamport, label);
        if (!committed.Ok && committed.Error == "conflict" && label is "autosave" or "user-save" or "editor-save")
            committed = _store.Commit(DocumentPath, LoadedRevision, docJson, patch, Session.Lamport, label, force: true);
        if (!committed.Ok) { LastError = committed.Error; return false; }
        LastError = string.Empty;
        LoadedRevision = committed.Value.Revision;
        _pendingOps.Clear();
        _modified = false;
        return true;
        }
    }

    public bool CancelPending() => CancelPending(null);

    private bool CancelPending(object? restoreHistory)
    {
        lock (_gate)
        {
            _pendingOps.Clear();
            if (DocumentPath is null) return true;
            if (!LoadFromDisk(DocumentPath)) return false;
            if (restoreHistory is not null)
                Session.RestoreHistory(restoreHistory);
            return true;
        }
    }

    public bool SaveCurrentDocument() => CommitPending("editor-save");

    public List<SnapshotInfo> Versions()
    {
        lock (_gate) return DocumentPath is null ? new List<SnapshotInfo>() : _store.Versions(DocumentPath);
    }

    public List<PatchEntry> Patches()
    {
        lock (_gate) return DocumentPath is null ? new List<PatchEntry>() : _store.Patches(DocumentPath);
    }

    public JsonObject Context()
    {
        lock (_gate)
            return new JsonObject
            {
                ["open"] = DocumentPath is not null,
                ["path"] = DocumentPath ?? string.Empty,
                ["revision"] = LoadedRevision,
                ["blocks"] = Session.ToJson()["blocks"]?.DeepClone() ?? new JsonArray(),
                ["autoCommit"] = AutoCommit,
                ["streaming"] = IsStreaming
            };
    }

    public void Dispose() => _store.Dispose();
}
