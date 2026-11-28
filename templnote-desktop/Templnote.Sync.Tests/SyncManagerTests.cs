using System.Text.Json.Nodes;
using Templnote.Engine;
using Templnote.Sync;
using Xunit;
using static Templnote.Engine.Command;

namespace Templnote.Sync.Tests;

public sealed class SyncManagerTests
{
    private static JsonObject Doc(string text) => new()
    {
        ["format"] = "templnote",
        ["version"] = 1,
        ["blocks"] = new JsonArray
        {
            new JsonObject { ["id"] = "b1", ["type"] = "paragraph", ["text"] = text }
        }
    };

    private static CrdtDocumentState State(string text)
    {
        var state = new CrdtDocumentState();
        Assert.True(state.Load(Doc(text), out _));
        return state;
    }

    private static string Text(CrdtDocumentState state) => state.Document.FindBlock("b1")?.Text ?? string.Empty;

    private static async Task WaitFor(Func<bool> predicate)
    {
        var deadline = DateTime.UtcNow.AddSeconds(8);
        while (DateTime.UtcNow < deadline)
        {
            if (predicate()) return;
            await Task.Delay(50);
        }
        Assert.Fail("Timed out waiting for sync condition.");
    }

    [Fact]
    public async Task AuthenticatedPeersExchangeOps()
    {
        using var server = new SyncManager(0);
        using var client = new SyncManager(0);
        var a = State("Hello");
        var b = State("Hello");
        server.SetState(a);
        server.SetAuthToken("shared-secret");
        client.SetState(b);
        client.SetAuthToken("shared-secret");

        Assert.True(server.StartServer());
        var port = server.ServerPort;
        Assert.True(port > 0);
        client.ConnectToPeer("127.0.0.1", port);
        await WaitFor(() => server.AuthenticatedPeerCount == 1 && client.AuthenticatedPeerCount == 1);

        var edit = SetText("b1", "Synced");
        edit.Lamport = 1;
        edit.Actor = Actor.Agent("alice");
        a.Apply(edit, out _);
        server.Broadcast();
        await WaitFor(() => Text(b) == "Synced");
        Assert.Equal(Text(a), Text(b));
    }

    [Fact]
    public async Task WrongTokenIsRejected()
    {
        using var server = new SyncManager(0);
        using var client = new SyncManager(0);
        var errors = new List<string>();
        server.SyncError += message => errors.Add(message);
        var a = State("Hello");
        var b = State("Hello");
        server.SetState(a);
        server.SetAuthToken("right");
        client.SetState(b);
        client.SetAuthToken("wrong");

        Assert.True(server.StartServer());
        client.ConnectToPeer("127.0.0.1", server.ServerPort);
        await WaitFor(() => errors.Any(e => e.Contains("authentication")));

        a.Apply(SetText("b1", "Secret"), out _);
        server.Broadcast();
        await Task.Delay(400);
        Assert.Equal("Hello", Text(b));
    }

    [Fact]
    public void StopClosesListener()
    {
        using var server = new SyncManager(0);
        Assert.True(server.StartServer());
        Assert.True(server.Running);
        server.Stop();
        Assert.False(server.Running);
        Assert.Equal(0, server.ServerPort);
    }
}
