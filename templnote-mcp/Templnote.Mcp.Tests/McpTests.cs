using System.Diagnostics;
using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Text.Json.Nodes;
using Templnote.Engine;
using Templnote.Mcp;
using Xunit;

namespace Templnote.Mcp.Tests;

public sealed class McpTests : IDisposable
{
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "tn-mcp-tests-" + Guid.NewGuid().ToString("N"));
    private readonly string _exe = typeof(McpServer).Assembly.Location;
    private readonly List<Process> _children = new();

    public McpTests() => Directory.CreateDirectory(_dir);

    public void Dispose()
    {
        foreach (var child in _children) try { child.Kill(); } catch { /* already exited */ }
        try { Directory.Delete(_dir, true); } catch { /* best effort */ }
    }

    private (Process Process, string Config) Spawn(TcpListener? server = null)
    {
        var port = server is null ? 1 : ((IPEndPoint)server.LocalEndpoint).Port;
        var config = Path.Combine(_dir, "ai-control.json");
        File.WriteAllText(config, new JsonObject
        {
            ["port"] = port,
            ["token"] = "test-token",
            ["host"] = "127.0.0.1"
        }.ToJsonString());
        var dotnet = Environment.GetEnvironmentVariable("DOTNET_HOST_PATH");
        if (string.IsNullOrEmpty(dotnet) || !File.Exists(dotnet))
            dotnet = @"C:\Program Files\dotnet\dotnet.exe";
        var start = new ProcessStartInfo(dotnet)
        {
            ArgumentList = { _exe },
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            UseShellExecute = false
        };
        start.Environment["TEMPLNOTE_CONTROL_FILE"] = config;
        var process = Process.Start(start)!;
        _children.Add(process);
        return (process, config);
    }

    private static async Task Notify(Process process, JsonObject notification)
    {
        await process.StandardInput.WriteLineAsync(Json.Serialize(notification));
        await process.StandardInput.FlushAsync();
    }

    private static async Task<JsonObject> Send(Process process, JsonObject request)
    {
        await Notify(process, request);
        var line = await process.StandardOutput.ReadLineAsync().WaitAsync(TimeSpan.FromSeconds(10));
        Assert.False(line is null, "MCP server exited without a reply.");
        return Json.Parse(line!) as JsonObject ?? throw new InvalidOperationException("invalid reply");
    }

    private static Task<JsonObject> Initialize(Process process)
        => Send(process, new JsonObject
        {
            ["jsonrpc"] = "2.0",
            ["id"] = 1,
            ["method"] = "initialize",
            ["params"] = new JsonObject
            {
                ["protocolVersion"] = "2024-11-05",
                ["capabilities"] = new JsonObject(),
                ["clientInfo"] = new JsonObject { ["name"] = "test", ["version"] = "1" }
            }
        });

    [Fact]
    public async Task ListsExactToolSet()
    {
        var (process, _) = Spawn();
        var init = await Initialize(process);
        Assert.Equal("2024-11-05", init["result"]!["protocolVersion"]!.GetValue<string>());
        await Notify(process, new JsonObject { ["jsonrpc"] = "2.0", ["method"] = "notifications/initialized" });
        var listed = await Send(process, new JsonObject { ["jsonrpc"] = "2.0", ["id"] = 2, ["method"] = "tools/list" });
        var names = listed["result"]!["tools"]!.AsArray().Select(t => Json.Str(Json.Get(t as JsonObject, "name"))).ToArray();
        Assert.Equal(new[]
        {
            "templnote_context", "templnote_create_document", "templnote_apply",
            "templnote_stream_start", "templnote_stream_delta", "templnote_stream_end",
            "templnote_cancel", "templnote_write_markdown", "templnote_subscribe"
        }, names);
    }

    [Fact]
    public async Task ToolCallUsesControlServerAndWrapsResult()
    {
        var listener = new TcpListener(IPAddress.Loopback, 0);
        listener.Start();
        var (process, _) = Spawn(listener);
        await Initialize(process);
        JsonObject? received = null;
        var serve = Task.Run(async () =>
        {
            using var client = await listener.AcceptTcpClientAsync();
            using var reader = new StreamReader(client.GetStream(), Encoding.UTF8);
            var line = await reader.ReadLineAsync();
            received = Json.Parse(line!) as JsonObject;
            var id = Json.Get(received, "id")?.DeepClone();
            var reply = new JsonObject
            {
                ["id"] = id,
                ["ok"] = true,
                ["result"] = new JsonObject { ["open"] = true, ["revision"] = 3 }
            };
            var bytes = Encoding.UTF8.GetBytes(Json.Serialize(reply) + "\n");
            await client.GetStream().WriteAsync(bytes);
            await client.GetStream().FlushAsync();
        });

        var result = await Send(process, Call("templnote_context", new JsonObject()));
        await serve;
        Assert.Equal("context", Json.Str(Json.Get(received, "method")));
        Assert.Equal("test-token", Json.Str(Json.Get(received, "token")));
        var text = Json.Str(Json.Get(result["result"]!["content"]![0] as JsonObject, "text"));
        Assert.Contains("\"revision\":3", text);
        Assert.False(Json.Has(Json.Get(result, "result"), "isError"));
    }

    [Fact]
    public async Task SubscribeReturnsPatchEvent()
    {
        var listener = new TcpListener(IPAddress.Loopback, 0);
        listener.Start();
        var (process, _) = Spawn(listener);
        await Initialize(process);
        var serve = Task.Run(async () =>
        {
            using var client = await listener.AcceptTcpClientAsync();
            using var reader = new StreamReader(client.GetStream(), Encoding.UTF8);
            await reader.ReadLineAsync();
            var stream = client.GetStream();
            var ack = Encoding.UTF8.GetBytes(Json.Serialize(new JsonObject
            {
                ["id"] = 1, ["ok"] = true, ["result"] = new JsonObject { ["subscribed"] = true }
            }) + "\n");
            await stream.WriteAsync(ack);
            var patch = Encoding.UTF8.GetBytes(Json.Serialize(new JsonObject
            {
                ["event"] = "patch",
                ["patch"] = new JsonObject { ["revision"] = 7, ["ops"] = new JsonArray() }
            }) + "\n");
            await stream.WriteAsync(patch);
            await stream.FlushAsync();
        });

        var result = await Send(process, Call("templnote_subscribe", new JsonObject()));
        await serve;
        var text = Json.Str(Json.Get(result["result"]!["content"]![0] as JsonObject, "text"));
        Assert.Contains("\"revision\":7", text);
    }

    [Fact]
    public async Task ControlErrorsBecomeIsErrorResults()
    {
        var listener = new TcpListener(IPAddress.Loopback, 0);
        listener.Start();
        var (process, _) = Spawn(listener);
        await Initialize(process);
        var serve = Task.Run(async () =>
        {
            using var client = await listener.AcceptTcpClientAsync();
            using var reader = new StreamReader(client.GetStream(), Encoding.UTF8);
            await reader.ReadLineAsync();
            var bytes = Encoding.UTF8.GetBytes(Json.Serialize(new JsonObject
            {
                ["id"] = 1, ["ok"] = false, ["error"] = "no document is open"
            }) + "\n");
            await client.GetStream().WriteAsync(bytes);
            await client.GetStream().FlushAsync();
        });

        var result = await Send(process, Call("templnote_apply", new JsonObject { ["commands"] = new JsonArray() }));
        await serve;
        Assert.True(Json.Bool(Json.Get(result["result"] as JsonObject, "isError")));
        var text = Json.Str(Json.Get(result["result"]!["content"]![0] as JsonObject, "text"));
        Assert.Contains("no document is open", text);
    }

    private static JsonObject Call(string name, JsonObject arguments) => new()
    {
        ["jsonrpc"] = "2.0",
        ["id"] = 7,
        ["method"] = "tools/call",
        ["params"] = new JsonObject { ["name"] = name, ["arguments"] = arguments }
    };
}
