using System.Text.Json;
using System.Text.Json.Nodes;
using Templnote.Engine;
using Templnote.Store;
using Xunit;

namespace Templnote.Store.Tests;

public sealed class DocumentStoreTests : IDisposable
{
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "tn-store-tests-" + Guid.NewGuid().ToString("N"));
    private readonly DocumentStore _store;

    public DocumentStoreTests()
    {
        Directory.CreateDirectory(_dir);
        _store = new DocumentStore(Path.Combine(_dir, "journal.sqlite"));
    }

    public void Dispose() { _store.Dispose(); Directory.Delete(_dir, true); }

    private static JsonObject Doc(string text) => new()
    {
        ["format"] = "templnote",
        ["version"] = 1,
        ["blocks"] = new JsonArray
        {
            new JsonObject { ["id"] = "b1", ["type"] = "paragraph", ["text"] = text }
        }
    };

    private static Patch MakePatch(string text = "x")
        => new()
        {
            Actor = Actor.Human(),
            Lamport = 1,
            Ops = new List<Op> { new() { Type = Op.OpType.ReplaceRange, Text = text } }
        };

    private string NewPath(string name = "note.templnote") => Path.Combine(_dir, name);

    [Fact]
    public void InitializeAndCommitIncrementRevision()
    {
        var path = NewPath();
        Assert.True(_store.Initialize(path, Doc("Hello")).Ok);
        Assert.Equal(1, _store.CurrentRevision(path));
        var loaded = _store.Load(path);
        Assert.True(loaded.Ok);
        Assert.Equal("Hello", loaded.Value.Document["blocks"]![0]!["text"]!.GetValue<string>());
        Assert.Equal(1, Json.Int(Json.Get(loaded.Value.Document, "tnRevision")));

        var committed = _store.Commit(path, 1, Doc("Hello there"), MakePatch(), 2, "edit");
        Assert.True(committed.Ok);
        Assert.Equal(2, committed.Value.Revision);
        Assert.Equal(2, _store.CurrentRevision(path));
        Assert.Equal(2, _store.Versions(path).Count);
        Assert.Equal(2, _store.Patches(path).Count);
    }

    [Fact]
    public void CommitWithStaleRevisionReportsConflict()
    {
        var path = NewPath();
        _store.Initialize(path, Doc("A"));
        var conflict = _store.Commit(path, 0, Doc("B"), MakePatch(), 1);
        Assert.False(conflict.Ok);
        Assert.Equal("conflict", conflict.Error);
        Assert.Equal("A", _store.Load(path).Value.Document["blocks"]![0]!["text"]!.GetValue<string>());
    }

    [Fact]
    public void ExternalFileEditIsDetected()
    {
        var path = NewPath();
        _store.Initialize(path, Doc("A"));
        var json = Json.Parse(File.ReadAllText(path)) as JsonObject;
        json!["blocks"]![0]!["text"] = "Tampered";
        File.WriteAllText(path, json.ToJsonString(new JsonSerializerOptions { WriteIndented = true }));
        var conflict = _store.Commit(path, 1, Doc("B"), MakePatch(), 1);
        Assert.False(conflict.Ok);
        Assert.Equal("conflict", conflict.Error);
    }

    [Fact]
    public void VersionsAndRestoreRoundTrip()
    {
        var path = NewPath();
        _store.Initialize(path, Doc("First"));
        var first = _store.Versions(path)[0];
        _store.Commit(path, 1, Doc("Second"), MakePatch(), 2);

        var restore = _store.Restore(path, first.Id);
        Assert.True(restore.Ok);
        Assert.Equal(3, restore.Value.Revision);
        Assert.Equal("First", _store.Load(path).Value.Document["blocks"]![0]!["text"]!.GetValue<string>());
    }

    [Fact]
    public void SnapshotRetentionKeepsCheckpointsAndNewest()
    {
        var path = NewPath();
        _store.SnapshotRetention = 1;
        _store.Initialize(path, Doc("0"));
        for (var i = 2; i <= 12; ++i)
            Assert.True(_store.Commit(path, i - 1, Doc(i.ToString()), MakePatch(), (ulong)i).Ok);

        var versions = _store.Versions(path);
        Assert.Contains(versions, v => v.Revision == 10);
        Assert.Contains(versions, v => v.Revision == 12);
        Assert.DoesNotContain(versions, v => v.Revision == 5);
    }

    [Fact]
    public void PruneJournalDropsOldPatchRows()
    {
        var path = NewPath();
        _store.SnapshotRetention = 1;
        _store.Initialize(path, Doc("0"));
        for (var i = 2; i <= 12; ++i)
            _store.Commit(path, i - 1, Doc(i.ToString()), MakePatch(), (ulong)i);
        var before = _store.Patches(path).Count;
        var removed = _store.PruneJournal(path);
        Assert.True(removed > 0);
        Assert.True(_store.Patches(path).Count < before);
    }

    [Fact]
    public void LoadRejectsDocumentWithoutBlocks()
    {
        var path = NewPath("bad.templnote");
        File.WriteAllText(path, "{\"format\":\"templnote\",\"version\":1}");
        var loaded = _store.Load(path);
        Assert.False(loaded.Ok);
        Assert.Contains("blocks", loaded.Error);
    }
}
