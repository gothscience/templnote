using System.Text.Json.Nodes;
using Templnote.Core;
using Xunit;

namespace Templnote.Core.Tests;

public sealed class HistoryTests : IDisposable
{
    private readonly string _root = Path.Combine(Path.GetTempPath(), "tn-history-" + Guid.NewGuid().ToString("N"));
    private readonly string _trashDir;

    public HistoryTests()
    {
        Directory.CreateDirectory(_root);
        _trashDir = Path.Combine(_root, "trash");
        Environment.SetEnvironmentVariable("TEMPLNOTE_TRASH_DIR", _trashDir);
    }

    public void Dispose()
    {
        Environment.SetEnvironmentVariable("TEMPLNOTE_TRASH_DIR", null);
        try { Directory.Delete(_root, recursive: true); } catch { /* best effort */ }
    }

    [Fact]
    public void TrashStageAndRestoreRoundTrips()
    {
        var file = Path.Combine(_root, "note.txt");
        File.WriteAllText(file, "hello trash");

        var entry = TrashStore.Stage(file);
        Assert.NotNull(entry);
        Assert.False(File.Exists(file));
        Assert.Single(TrashStore.List());

        Assert.True(TrashStore.Restore(entry!.Id));
        Assert.True(File.Exists(file));
        Assert.Equal("hello trash", File.ReadAllText(file));
        Assert.Empty(TrashStore.List());
    }

    [Fact]
    public void TrashDeletePermanentlyRemoves()
    {
        var file = Path.Combine(_root, "gone.txt");
        File.WriteAllText(file, "bye");

        var entry = TrashStore.Stage(file);
        Assert.NotNull(entry);
        Assert.True(TrashStore.DeletePermanently(entry!.Id));
        Assert.Empty(TrashStore.List());
        Assert.False(File.Exists(file));
    }

    [Fact]
    public void TrashFolderRoundTrips()
    {
        var dir = Path.Combine(_root, "folder");
        Directory.CreateDirectory(dir);
        File.WriteAllText(Path.Combine(dir, "inner.txt"), "inside");

        var entry = TrashStore.Stage(dir);
        Assert.NotNull(entry);
        Assert.True(entry!.IsFolder);
        Assert.False(Directory.Exists(dir));

        Assert.True(TrashStore.Restore(entry.Id));
        Assert.Equal("inside", File.ReadAllText(Path.Combine(dir, "inner.txt")));
    }

    private static JsonObject Block(string id, string text)
        => new()
        {
            ["id"] = id,
            ["type"] = "paragraph",
            ["text"] = text
        };

    [Fact]
    public void DocumentDiffDetectsContextModifiedRemovedAdded()
    {
        var oldBlocks = new JsonArray { Block("a", "same"), Block("b", "before"), Block("c2", "removed") };
        var newBlocks = new JsonArray { Block("a", "same"), Block("b", "after"), Block("d", "added") };

        var lines = DocumentDiff.Diff(oldBlocks, newBlocks);

        Assert.Equal(DiffKind.Context, lines[0].Kind);
        Assert.Equal("same", lines[0].Text);
        Assert.Contains(lines, l => l.Kind == DiffKind.Modified && l.Text == "after" && l.OldText == "before");
        Assert.Contains(lines, l => l.Kind == DiffKind.Removed && l.Text == "removed");
        Assert.Contains(lines, l => l.Kind == DiffKind.Added && l.Text == "added");
    }
}
