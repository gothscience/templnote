using System.Net.Sockets;
using System.Text;
using System.Text.Json.Nodes;
using Templnote.Engine;

namespace Templnote.Mcp;

public sealed class ControlClient
{
    private const int MaxResponseChars = 4 * 1024 * 1024;
    private const int MaxConfigBytes = 64 * 1024;

    private static string ConfigPath()
        => Environment.GetEnvironmentVariable("TEMPLNOTE_CONTROL_FILE")
           ?? Path.Combine(AppPaths.ConfigDirectory(), "ai-control.json");

    private static async Task<(int Port, string Token)> ReadConfigAsync()
    {
        var path = ConfigPath();
        var info = new FileInfo(path);
        if (info.Exists && info.Length > MaxConfigBytes)
            throw new InvalidOperationException("Templnote control config exceeds maximum size.");
        var raw = await File.ReadAllTextAsync(path);
        var node = Json.Parse(raw) as JsonObject;
        var port = Json.Int(Json.Get(node, "port"));
        var token = Json.Str(Json.Get(node, "token"));
        if (port is < 1 or > 65535 || token.Length == 0)
            throw new InvalidOperationException("Templnote control config is missing a valid port or token");
        return (port, token);
    }

    public static async Task<JsonNode?> RequestAsync(string method, JsonObject parameters, bool waitForEvent = false)
    {
        var (port, token) = await ReadConfigAsync();
        using var client = new TcpClient();
        using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(10));
        try
        {
            await client.ConnectAsync("127.0.0.1", port, cts.Token);
            using var stream = client.GetStream();
            var request = new JsonObject
            {
                ["id"] = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds(),
                ["token"] = token,
                ["method"] = method,
                ["params"] = parameters.DeepClone()
            };
            var bytes = Encoding.UTF8.GetBytes(Json.Serialize(request) + "\n");
            await stream.WriteAsync(bytes, cts.Token);
            await stream.FlushAsync(cts.Token);

            using var reader = new StreamReader(stream, Encoding.UTF8, false, 1024, leaveOpen: true);
            var ackLine = await reader.ReadLineAsync(cts.Token);
            if (ackLine is null) throw new InvalidOperationException("Templnote control connection closed.");
            if (ackLine.Length > MaxResponseChars) throw new InvalidOperationException("Templnote control response exceeds maximum size.");
            var ack = Json.Parse(ackLine) as JsonObject;
            if (ack is null) throw new InvalidOperationException("Templnote control returned invalid JSON.");
            if (!Json.Bool(Json.Get(ack, "ok")))
            {
                var reason = Json.Str(Json.Get(ack, "error"));
                throw new InvalidOperationException(reason.Length == 0 ? "Templnote error" : reason);
            }

            if (!waitForEvent) return Json.Get(ack, "result")?.DeepClone();

            using var eventCts = new CancellationTokenSource(TimeSpan.FromSeconds(120));
            var eventLine = await reader.ReadLineAsync(eventCts.Token);
            if (eventLine is null) throw new InvalidOperationException("Templnote control connection closed.");
            if (eventLine.Length > MaxResponseChars) throw new InvalidOperationException("Templnote control event exceeds maximum size.");
            var eventNode = Json.Parse(eventLine);
            if (eventNode is JsonObject eventObj)
                return (Json.Get(eventObj, "patch") ?? eventObj).DeepClone();
            return eventNode?.DeepClone();
        }
        catch (OperationCanceledException)
        {
            throw new InvalidOperationException("Templnote control request timed out");
        }
    }
}
