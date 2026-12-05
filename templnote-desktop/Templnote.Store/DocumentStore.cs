using System.Collections.Concurrent;
using System.Diagnostics;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Microsoft.Data.Sqlite;
using Templnote.Engine;

namespace Templnote.Store;

public sealed class StoredDocument
{
    public JsonObject Document { get; set; } = new();
    public int Revision { get; set; }
    public ulong Lamport { get; set; }
    public string Path { get; set; } = string.Empty;
}

public sealed class CommitResult
{
    public bool Ok { get; set; }
    public int Revision { get; set; }
    public string Error { get; set; } = string.Empty;
}

public sealed class PatchEntry
{
    public int Sequence { get; set; }
    public int Revision { get; set; }
    public Patch Patch { get; set; } = new();
    public long TimestampMs { get; set; }
}

public sealed class DocumentStore : IDisposable
{
    private const string RevisionKey = "tnRevision";
    private const string LamportKey = "tnLamport";
    private const string LockSuffix = ".tnlock";
    private const long MaxDocumentBytes = 64L * 1024 * 1024;
    private const int CheckpointEvery = 10;
    private static readonly JsonSerializerOptions IndentedOptions = new() { WriteIndented = true };

    private static string NormalizePath(string path)
        => string.IsNullOrEmpty(path) ? path : Path.GetFullPath(path);

    private readonly string _journalPath;
    private readonly SqliteConnection _connection;
    private readonly object _dbGate = new();
    private int _snapshotRetention = 50;

    public event Action<string, int, Patch>? Committed;
    public event Action<string, int>? Restored;

    public string JournalPath => _journalPath;
    public int SnapshotRetention { get => _snapshotRetention; set => _snapshotRetention = Math.Max(1, value); }

    public DocumentStore(string? journalPath = null)
    {
        _journalPath = string.IsNullOrEmpty(journalPath)
            ? Path.Combine(AppPaths.CacheDirectory(), "journal.sqlite")
            : journalPath;
        Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(_journalPath))!);
        _connection = new SqliteConnection("Data Source=" + _journalPath + ";Pooling=False");
        _connection.Open();
        EnsureSchema();
    }

    private void EnsureSchema()
    {
        Execute("CREATE TABLE IF NOT EXISTS patches (sequence INTEGER PRIMARY KEY AUTOINCREMENT, path TEXT NOT NULL, revision INTEGER NOT NULL, patch_json TEXT NOT NULL, timestamp INTEGER NOT NULL)");
        Execute("CREATE INDEX IF NOT EXISTS patches_path ON patches(path, revision)");
        Execute("CREATE TABLE IF NOT EXISTS snapshots (id TEXT PRIMARY KEY, path TEXT NOT NULL, revision INTEGER NOT NULL, timestamp INTEGER NOT NULL, actor_json TEXT NOT NULL, label TEXT NOT NULL, document_json TEXT NOT NULL)");
        Execute("CREATE INDEX IF NOT EXISTS snapshots_path ON snapshots(path, revision)");
        Execute("CREATE TABLE IF NOT EXISTS document_state (path TEXT PRIMARY KEY, revision INTEGER NOT NULL, doc_hash TEXT NOT NULL)");
    }

    private void Execute(string sql, params (string, object?)[] parameters)
    {
        lock (_dbGate)
        {
            using var cmd = _connection.CreateCommand();
            cmd.CommandText = sql;
            foreach (var (name, value) in parameters)
                cmd.Parameters.AddWithValue(name, value ?? DBNull.Value);
            cmd.ExecuteNonQuery();
        }
    }

    private static string HashableDocumentJson(JsonObject document)
    {
        var content = (JsonObject)document.DeepClone();
        content.Remove(RevisionKey);
        content.Remove(LamportKey);
        content.Remove("formatVersion");
        return Json.Canonical(content);
    }

    private static string HashJson(string bytes)
        => Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(bytes))).ToLowerInvariant();

    private static string DocumentHash(JsonObject document) => HashJson(HashableDocumentJson(document));

    private sealed record JournalState(int Revision, string Hash);
    private static JournalState NoState => new(-1, string.Empty);

    private JournalState ReadJournalState(string path)
    {
        lock (_dbGate)
        {
            using var cmd = _connection.CreateCommand();
            cmd.CommandText = "SELECT revision, doc_hash FROM document_state WHERE path = $path";
            cmd.Parameters.AddWithValue("$path", path);
            using var reader = cmd.ExecuteReader();
            if (reader.Read()) return new JournalState(reader.GetInt32(0), reader.GetString(1));
            return NoState;
        }
    }

    private void WriteJournalState(string path, int revision, string hash)
        => Execute("INSERT INTO document_state(path, revision, doc_hash) VALUES($path, $revision, $hash) " +
                   "ON CONFLICT(path) DO UPDATE SET revision = excluded.revision, doc_hash = excluded.doc_hash",
                   ("$path", path), ("$revision", revision), ("$hash", hash));

    public Result<StoredDocument> Load(string path)
    {
        try
        {
            var info = new FileInfo(path);
            if (!info.Exists) return Result<StoredDocument>.Failure("Cannot open document: file not found");
            if (info.Length > MaxDocumentBytes) return Result<StoredDocument>.Failure("Document is too large.");
            var node = Json.Parse(File.ReadAllText(path));
            if (node is not JsonObject obj) return Result<StoredDocument>.Failure("Invalid document JSON");
            if (Json.Get(obj, "blocks") is not JsonArray)
                return Result<StoredDocument>.Failure("Invalid document: missing 'blocks' array");

            var fileRevision = Json.Int(Json.Get(obj, RevisionKey));
            var normalized = NormalizePath(path);
            var journal = ReadJournalState(normalized);
            return Result<StoredDocument>.Success(new StoredDocument
            {
                Document = obj,
                Path = normalized,
                Revision = Math.Max(fileRevision, journal.Revision),
                Lamport = Json.ULong(Json.Get(obj, LamportKey))
            });
        }
        catch (Exception ex)
        {
            return Result<StoredDocument>.Failure("Cannot open document: " + ex.Message);
        }
    }

    public Result<(int Revision, ulong Lamport)> LoadIntoSession(string path, EditorSession session)
    {
        try
        {
            var info = new FileInfo(path);
            if (!info.Exists) return Result<(int, ulong)>.Failure("Cannot open document: file not found");
            if (info.Length > MaxDocumentBytes) return Result<(int, ulong)>.Failure("Document is too large.");
            var bytes = File.ReadAllBytes(path);
            if (!session.LoadUtf8Json(bytes, out var fileRevision, out var lamport, out var error))
                return Result<(int, ulong)>.Failure(error);
            var journal = ReadJournalState(NormalizePath(path));
            return Result<(int, ulong)>.Success((Math.Max(fileRevision, journal.Revision), lamport));
        }
        catch (Exception ex)
        {
            return Result<(int, ulong)>.Failure("Cannot open document: " + ex.Message);
        }
    }

    private static void WriteFile(string path, JsonObject document, int revision, ulong lamport)
    {
        var outDoc = (JsonObject)document.DeepClone();
        outDoc["formatVersion"] = 2;
        outDoc[RevisionKey] = revision;
        outDoc[LamportKey] = (long)lamport;
        Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(path))!);
        var temp = path + ".tmp-" + Guid.NewGuid().ToString("N");
        try
        {
            File.WriteAllText(temp, outDoc.ToJsonString(IndentedOptions));
            File.Move(temp, path, true);
        }
        finally
        {
            if (File.Exists(temp)) File.Delete(temp);
        }
    }

    private sealed class FileLock : IDisposable
    {
        private readonly string _path;
        private FileStream? _stream;
        public bool Locked { get; private set; }

        public FileLock(string path)
        {
            _path = path;
            var deadline = DateTime.UtcNow.AddSeconds(5);
            while (DateTime.UtcNow < deadline)
            {
                try
                {
                    if (File.Exists(_path))
                    {
                        var lockOwner = File.ReadAllText(_path);
                        var orphaned = true;
                        var fields = lockOwner.Split(':', 2);
                        if (int.TryParse(fields[0], out var pid))
                        {
                            try
                            {
                                using var proc = Process.GetProcessById(pid);
                                orphaned = proc.HasExited ||
                                    (fields.Length > 1 &&
                                     long.TryParse(fields[1], out var startTicks) &&
                                     proc.StartTime.ToUniversalTime().Ticks != startTicks);
                            }
                            catch { orphaned = true; }
                        }
                        if (!orphaned) { Thread.Sleep(50); continue; }
                        // Acquire exclusively without deleting first to avoid a TOCTOU race
                        // where another process creates the lock right before File.Delete.
                        _stream = new FileStream(_path, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None);
                    }
                    else
                    {
                        _stream = new FileStream(_path, FileMode.CreateNew, FileAccess.ReadWrite, FileShare.None);
                    }
                    _stream.SetLength(0);
                    using var current = Process.GetCurrentProcess();
                    var owner = $"{Environment.ProcessId}:{current.StartTime.ToUniversalTime().Ticks}";
                    var bytes = Encoding.UTF8.GetBytes(owner);
                    _stream.Write(bytes);
                    _stream.Flush();
                    Locked = true;
                    return;
                }
                catch (IOException)
                {
                    Thread.Sleep(50);
                }
            }
        }

        public void Dispose()
        {
            _stream?.Dispose();
            // Never remove a lock file owned by another writer.
            if (!Locked) return;
            try { File.Delete(_path); } catch { /* best effort */ }
        }
    }

    public Result<CommitResult> Initialize(string path, JsonObject document)
    {
        var loaded = Load(path);
        var patch = new Patch { Actor = Actor.System(), TimestampMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() };
        return Commit(path, loaded.Ok ? loaded.Value.Revision : 0, document, patch, 0, "initial");
    }

    public Result<CommitResult> Commit(string path, int expectedRevision, JsonObject document,
        Patch patch, ulong lamport, string label = "", bool force = false)
    {
        path = NormalizePath(path);
        var dir = Path.GetDirectoryName(path);
        if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
        using var fileLock = new FileLock(path + LockSuffix);
        if (!fileLock.Locked)
            return Result<CommitResult>.Failure("Document is locked by another writer.");

        var current = Load(path);
        var diskRevision = current.Ok ? current.Value.Revision : 0;
        if (!force && diskRevision != expectedRevision) return Result<CommitResult>.Failure("conflict");

        var journal = ReadJournalState(path);
        if (!force && journal.Revision >= 0 && current.Ok && DocumentHash(current.Value.Document) != journal.Hash)
            return Result<CommitResult>.Failure("conflict");

        var newRevision = diskRevision + 1;
        // Keep the previous bytes so a failed journal transaction can roll the
        // document file back. Without this the file would carry a revision the
        // journal never recorded, poisoning every subsequent CAS check.
        var previousBytes = current.Ok ? File.ReadAllBytes(path) : null;
        void RestoreFile()
        {
            try
            {
                if (previousBytes is null)
                {
                    if (File.Exists(path)) File.Delete(path);
                }
                else
                {
                    var tmp = path + ".restore.tmp";
                    File.WriteAllBytes(tmp, previousBytes);
                    File.Move(tmp, path, overwrite: true);
                }
            }
            catch { /* best effort; the journal is still consistent */ }
        }

        try { WriteFile(path, document, newRevision, lamport); }
        catch (Exception ex) { return Result<CommitResult>.Failure(ex.Message); }

        var snapshotJson = HashableDocumentJson(document);
        var hash = HashJson(snapshotJson);
        var now = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();

        lock (_dbGate)
        using (var transaction = _connection.BeginTransaction())
        {
            try
            {
                WriteJournalState(path, newRevision, hash);
                Execute("INSERT INTO patches(path, revision, patch_json, timestamp) VALUES($path, $revision, $patch, $timestamp)",
                    ("$path", path), ("$revision", newRevision), ("$patch", Json.Serialize(patch.ToJson())), ("$timestamp", now));
                var writeSnapshot = label != "autosave"
                    || newRevision == 1
                    || newRevision % CheckpointEvery == 0;
                if (writeSnapshot)
                {
                    var snapshot = new SnapshotInfo
                    {
                        Id = Guid.NewGuid().ToString("D"),
                        Revision = newRevision,
                        TimestampMs = now,
                        Actor = patch.Actor.Clone(),
                        Label = label
                    };
                    Execute("INSERT INTO snapshots(id, path, revision, timestamp, actor_json, label, document_json) VALUES($id, $path, $revision, $timestamp, $actor, $label, $document)",
                        ("$id", snapshot.Id), ("$path", path), ("$revision", newRevision), ("$timestamp", now),
                        ("$actor", Json.Serialize(snapshot.Actor.ToJson())), ("$label", label), ("$document", snapshotJson));
                    PruneSnapshots(path);
                }
                transaction.Commit();
            }
            catch (Exception ex)
            {
                transaction.Rollback();
                RestoreFile();
                return Result<CommitResult>.Failure("Commit failed: " + ex.Message);
            }
        }

        var result = new CommitResult { Ok = true, Revision = newRevision };
        Committed?.Invoke(path, newRevision, patch);
        return Result<CommitResult>.Success(result);
    }

    public List<SnapshotInfo> Versions(string path)
    {
        path = NormalizePath(path);
        lock (_dbGate)
        {
            var versions = new List<SnapshotInfo>();
            using var cmd = _connection.CreateCommand();
            cmd.CommandText = "SELECT id, revision, timestamp, actor_json, label FROM snapshots WHERE path = $path ORDER BY revision ASC";
            cmd.Parameters.AddWithValue("$path", path);
            using var reader = cmd.ExecuteReader();
            while (reader.Read())
            {
                var actorNode = Json.Parse(reader.GetString(3));
                versions.Add(new SnapshotInfo
                {
                    Id = reader.GetString(0),
                    Revision = reader.GetInt32(1),
                    TimestampMs = reader.GetInt64(2),
                    Actor = Actor.FromJson(actorNode as JsonObject),
                    Label = reader.GetString(4)
                });
            }
            return versions;
        }
    }

    public Result<JsonObject> SnapshotDocument(string path, string snapshotId)
    {
        path = NormalizePath(path);
        lock (_dbGate)
        {
            using var cmd = _connection.CreateCommand();
            cmd.CommandText = "SELECT document_json FROM snapshots WHERE path = $path AND id = $id";
            cmd.Parameters.AddWithValue("$path", path);
            cmd.Parameters.AddWithValue("$id", snapshotId);
            var value = cmd.ExecuteScalar() as string;
            if (value is null) return Result<JsonObject>.Failure("Snapshot not found.");
            var node = Json.Parse(value);
            if (node is not JsonObject obj) return Result<JsonObject>.Failure("Invalid snapshot JSON");
            return Result<JsonObject>.Success(obj);
        }
    }

    public Result<CommitResult> Restore(string path, string snapshotId)
    {
        var snapshot = SnapshotDocument(path, snapshotId);
        if (!snapshot.Ok) return Result<CommitResult>.Failure(snapshot.Error);
        var current = Load(path);
        if (!current.Ok) return Result<CommitResult>.Failure(current.Error);
        var patch = new Patch
        {
            Actor = Actor.System(),
            TimestampMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds(),
            Ops = new List<Op> { new() { Type = Op.OpType.ReplaceRange } }
        };
        var committed = Commit(path, current.Value.Revision, snapshot.Value, patch, current.Value.Lamport, "restore:" + snapshotId);
        if (committed.Ok) Restored?.Invoke(path, committed.Value.Revision);
        return committed;
    }

    /// <summary>Checkpoints the current document state as a named snapshot.</summary>
    public Result<SnapshotInfo> CreateNamedVersion(string path, string label)
    {
        var current = Load(path);
        if (!current.Ok) return Result<SnapshotInfo>.Failure(current.Error);
        var patch = new Patch
        {
            Actor = Actor.Human(),
            TimestampMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds(),
            Ops = new List<Op>()
        };
        var committed = Commit(path, current.Value.Revision, current.Value.Document, patch, current.Value.Lamport, label);
        if (!committed.Ok) return Result<SnapshotInfo>.Failure(committed.Error);
        var info = Versions(path).LastOrDefault(v => v.Revision == committed.Value.Revision);
        return info is not null
            ? Result<SnapshotInfo>.Success(info)
            : Result<SnapshotInfo>.Failure("Snapshot was not recorded.");
    }

    public bool SetSnapshotLabel(string path, string snapshotId, string label)
    {
        path = NormalizePath(path);
        lock (_dbGate)
        {
            Execute("UPDATE snapshots SET label = $label WHERE path = $path AND id = $id",
                ("$path", path), ("$id", snapshotId), ("$label", label));
            return true;
        }
    }

    public List<PatchEntry> Patches(string path)
    {
        path = NormalizePath(path);
        lock (_dbGate)
        {
            var entries = new List<PatchEntry>();
            using var cmd = _connection.CreateCommand();
            cmd.CommandText = "SELECT sequence, revision, patch_json, timestamp FROM patches WHERE path = $path ORDER BY sequence ASC";
            cmd.Parameters.AddWithValue("$path", path);
            using var reader = cmd.ExecuteReader();
            while (reader.Read())
            {
                var node = Json.Parse(reader.GetString(2));
                entries.Add(new PatchEntry
                {
                    Sequence = reader.GetInt32(0),
                    Revision = reader.GetInt32(1),
                    TimestampMs = reader.GetInt64(3),
                    Patch = Patch.FromJson(node as JsonObject)
                });
            }
            return entries;
        }
    }

    public int CurrentRevision(string path)
    {
        try
        {
            var info = new FileInfo(path);
            if (!info.Exists || info.Length > MaxDocumentBytes) return -1;
            var node = Json.Parse(File.ReadAllText(path));
            var fileRevision = Json.Int(Json.Get(node as JsonObject, RevisionKey));
            return Math.Max(fileRevision, ReadJournalState(NormalizePath(path)).Revision);
        }
        catch { return -1; }
    }

    private int PruneSnapshots(string path)
    {
        var rows = 0;
        using (var cmd = _connection.CreateCommand())
        {
            cmd.CommandText = "DELETE FROM snapshots WHERE path = $path AND revision % $every != 0 " +
                              "AND id NOT IN (SELECT id FROM snapshots WHERE path = $path ORDER BY revision DESC LIMIT $limit)";
            cmd.Parameters.AddWithValue("$path", path);
            cmd.Parameters.AddWithValue("$every", CheckpointEvery);
            cmd.Parameters.AddWithValue("$limit", _snapshotRetention);
            rows = cmd.ExecuteNonQuery();
        }
        return Math.Max(0, rows);
    }

    public int PruneJournal(string path)
    {
        path = NormalizePath(path);
        lock (_dbGate)
        {
            using var transaction = _connection.BeginTransaction();
        var removed = PruneSnapshots(path);
        using (var cmd = _connection.CreateCommand())
        {
            cmd.CommandText = "SELECT MIN(revision) FROM snapshots WHERE path = $path";
            cmd.Parameters.AddWithValue("$path", path);
            var oldest = cmd.ExecuteScalar();
            if (oldest is not null && oldest != DBNull.Value)
            {
                using var del = _connection.CreateCommand();
                del.CommandText = "DELETE FROM patches WHERE path = $path AND revision < $oldest";
                del.Parameters.AddWithValue("$path", path);
                del.Parameters.AddWithValue("$oldest", oldest);
                removed += Math.Max(0, del.ExecuteNonQuery());
            }
        }
            transaction.Commit();
            return removed;
        }
    }

    public void Dispose()
    {
        _connection.Close();
        _connection.Dispose();
    }
}
