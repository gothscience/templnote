using System.Collections.Concurrent;
using System.Diagnostics;
using System.Net.Http.Headers;
using System.Text;
using System.Text.Json.Nodes;
using Templnote.Engine;
using Templnote.Harness.Secrets;

namespace Templnote.Harness.Mcp;

public sealed record McpToolInfo(string ServerName, string Name, string Description, JsonObject InputSchema)
{
    public string NamespacedName => $"mcp__{ServerName}__{Name}";
}

public sealed class McpServerConfig
{
    public string Name { get; init; } = string.Empty;
    public string? Command { get; init; }
    public List<string> Args { get; init; } = new();
    public Dictionary<string, string> Env { get; init; } = new(StringComparer.Ordinal);
    public string? Url { get; init; }
    public string? SecretKey { get; init; }
    public Dictionary<string, string> Headers { get; init; } = new(StringComparer.OrdinalIgnoreCase);

    public static List<McpServerConfig> LoadFromFile(string? path = null)
    {
        var file = string.IsNullOrWhiteSpace(path)
            ? Path.Combine(AppPaths.ConfigDirectory(), "mcp-servers.json")
            : path;
        if (!File.Exists(file)) return new();

        try
        {
            var root = JsonNode.Parse(File.ReadAllText(file)) as JsonObject;
            var servers = root?["mcpServers"] as JsonObject;
            if (servers is null) return new();

            var list = new List<McpServerConfig>();
            foreach (var kv in servers)
            {
                if (kv.Value is not JsonObject obj) continue;
                var cfg = new McpServerConfig
                {
                    Name = kv.Key,
                    Command = obj["command"]?.GetValue<string>(),
                    Url = obj["url"]?.GetValue<string>(),
                    SecretKey = obj["secretKey"]?.GetValue<string>()
                };
                if (obj["args"] is JsonArray args)
                    foreach (var a in args)
                        if (a?.GetValue<string>() is string s) cfg.Args.Add(s);
                if (obj["env"] is JsonObject env)
                    foreach (var e in env)
                        if (e.Value?.GetValue<string>() is string s) cfg.Env[e.Key] = s;
                if (obj["headers"] is JsonObject hdrs)
                    foreach (var h in hdrs)
                        if (h.Value?.GetValue<string>() is string s) cfg.Headers[h.Key] = s;
                list.Add(cfg);
            }
            return list;
        }
        catch
        {
            return new();
        }
    }
}

public interface IMcpTransport : IAsyncDisposable
{
    Task<JsonObject> RequestAsync(string method, JsonObject? parameters, CancellationToken ct);
    Task NotifyAsync(string method, JsonObject? parameters, CancellationToken ct);
}

public sealed class StdioMcpTransport : IMcpTransport
{
    private readonly Process _process;
    private readonly StreamWriter _stdin;
    private readonly StreamReader _stdout;
    private readonly SemaphoreSlim _gate = new(1, 1);
    private int _nextId;

    public StdioMcpTransport(McpServerConfig config, ISecretVault vault)
    {
        var psi = new ProcessStartInfo(config.Command ?? throw new InvalidOperationException("Missing command"))
        {
            UseShellExecute = false,
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            CreateNoWindow = true
        };
        foreach (var arg in config.Args) psi.ArgumentList.Add(arg);
        foreach (var (k, v) in config.Env)
            psi.Environment[k] = ResolveSecretRef(v, vault);

        _process = Process.Start(psi) ?? throw new InvalidOperationException($"Failed to start MCP server '{config.Name}'");
        _process.ErrorDataReceived += (_, _) => { };
        _process.BeginErrorReadLine();
        _stdin = _process.StandardInput;
        _stdout = _process.StandardOutput;
    }

    public async Task<JsonObject> RequestAsync(string method, JsonObject? parameters, CancellationToken ct)
    {
        await _gate.WaitAsync(ct);
        try
        {
            var id = Interlocked.Increment(ref _nextId);
            var req = new JsonObject
            {
                ["jsonrpc"] = "2.0",
                ["id"] = id,
                ["method"] = method,
                ["params"] = parameters?.DeepClone() ?? new JsonObject()
            };
            await _stdin.WriteLineAsync(req.ToJsonString().AsMemory(), ct);
            await _stdin.FlushAsync(ct);

            while (!ct.IsCancellationRequested)
            {
                var line = await _stdout.ReadLineAsync(ct);
                if (line is null) throw new IOException("MCP server closed stdout.");
                if (string.IsNullOrWhiteSpace(line)) continue;
                JsonObject? msg;
                try { msg = JsonNode.Parse(line) as JsonObject; }
                catch (System.Text.Json.JsonException) { continue; }
                if (msg is null) continue;
                if (msg["id"] is JsonValue idVal && idVal.TryGetValue<int>(out var msgId) && msgId == id)
                {
                    if (msg["error"] is JsonObject err)
                        throw new InvalidOperationException(err["message"]?.GetValue<string>() ?? "MCP error");
                    return msg["result"] as JsonObject ?? new JsonObject();
                }
            }
            throw new OperationCanceledException(ct);
        }
        finally
        {
            _gate.Release();
        }
    }

    public async Task NotifyAsync(string method, JsonObject? parameters, CancellationToken ct)
    {
        await _gate.WaitAsync(ct);
        try
        {
            var note = new JsonObject
            {
                ["jsonrpc"] = "2.0",
                ["method"] = method,
                ["params"] = parameters?.DeepClone() ?? new JsonObject()
            };
            await _stdin.WriteLineAsync(note.ToJsonString().AsMemory(), ct);
            await _stdin.FlushAsync(ct);
        }
        finally
        {
            _gate.Release();
        }
    }

    private static string ResolveSecretRef(string value, ISecretVault vault)
    {
        if (value.StartsWith("${SECRET:", StringComparison.Ordinal) && value.EndsWith('}'))
        {
            var key = value["${SECRET:".Length..^1];
            return vault.GetSecret(key) ?? string.Empty;
        }
        return value;
    }

    public ValueTask DisposeAsync()
    {
        try { if (!_process.HasExited) _process.Kill(entireProcessTree: true); } catch { }
        _process.Dispose();
        _gate.Dispose();
        return ValueTask.CompletedTask;
    }
}

public sealed class HttpMcpTransport : IMcpTransport
{
    private readonly HttpClient _http;
    private readonly McpServerConfig _config;
    private readonly ISecretVault _vault;
    private int _nextId;

    public HttpMcpTransport(McpServerConfig config, ISecretVault vault, HttpClient? httpClient = null)
    {
        _config = config;
        _vault = vault;
        _http = httpClient ?? new HttpClient();
    }

    public async Task<JsonObject> RequestAsync(string method, JsonObject? parameters, CancellationToken ct)
    {
        var id = Interlocked.Increment(ref _nextId);
        var reqObj = new JsonObject
        {
            ["jsonrpc"] = "2.0",
            ["id"] = id,
            ["method"] = method,
            ["params"] = parameters?.DeepClone() ?? new JsonObject()
        };
        if (!Uri.TryCreate(_config.Url, UriKind.Absolute, out var endpointUri) ||
            (endpointUri.Scheme != Uri.UriSchemeHttps &&
             !(endpointUri.Scheme == Uri.UriSchemeHttp && endpointUri.IsLoopback)))
        {
            throw new InvalidOperationException("Refusing to send MCP credentials over non-HTTPS non-loopback URL.");
        }
        using var req = new HttpRequestMessage(HttpMethod.Post, endpointUri)
        {
            Content = new StringContent(reqObj.ToJsonString(), Encoding.UTF8, "application/json")
        };
        if (!string.IsNullOrWhiteSpace(_config.SecretKey) && _vault.GetSecret(_config.SecretKey) is string token)
            req.Headers.Authorization = new AuthenticationHeaderValue("Bearer", token);
        foreach (var (k, v) in _config.Headers)
            req.Headers.TryAddWithoutValidation(k, v);

        using var resp = await _http.SendAsync(req, ct);
        resp.EnsureSuccessStatusCode();
        var body = await resp.Content.ReadAsStringAsync(ct);
        var parsed = JsonNode.Parse(body) as JsonObject;
        if (parsed?["error"] is JsonObject err)
            throw new InvalidOperationException(err["message"]?.GetValue<string>() ?? "MCP HTTP error");
        return parsed?["result"] as JsonObject ?? new JsonObject();
    }

    public async Task NotifyAsync(string method, JsonObject? parameters, CancellationToken ct)
    {
        if (!Uri.TryCreate(_config.Url, UriKind.Absolute, out var endpointUri) ||
            (endpointUri.Scheme != Uri.UriSchemeHttps &&
             !(endpointUri.Scheme == Uri.UriSchemeHttp && endpointUri.IsLoopback)))
        {
            throw new InvalidOperationException("Refusing to send MCP credentials over non-HTTPS non-loopback URL.");
        }
        var noteObj = new JsonObject
        {
            ["jsonrpc"] = "2.0",
            ["method"] = method,
            ["params"] = parameters?.DeepClone() ?? new JsonObject()
        };
        using var req = new HttpRequestMessage(HttpMethod.Post, endpointUri)
        {
            Content = new StringContent(noteObj.ToJsonString(), Encoding.UTF8, "application/json")
        };
        if (!string.IsNullOrWhiteSpace(_config.SecretKey) && _vault.GetSecret(_config.SecretKey) is string token)
            req.Headers.Authorization = new AuthenticationHeaderValue("Bearer", token);
        foreach (var (k, v) in _config.Headers)
            req.Headers.TryAddWithoutValidation(k, v);

        using var resp = await _http.SendAsync(req, ct);
        resp.EnsureSuccessStatusCode();
    }

    public ValueTask DisposeAsync() => ValueTask.CompletedTask;
}

public sealed class McpClientManager : IAsyncDisposable
{
    private readonly ISecretVault _vault;
    private readonly ConcurrentDictionary<string, IMcpTransport> _transports = new(StringComparer.Ordinal);
    private readonly ConcurrentDictionary<string, McpToolInfo> _tools = new(StringComparer.Ordinal);

    public IReadOnlyCollection<string> ConnectedServers => _transports.Keys.ToArray();
    public IReadOnlyCollection<McpToolInfo> Tools => _tools.Values.ToArray();

    public McpClientManager(ISecretVault vault) => _vault = vault;

    public async Task ReloadAsync(string? configPath = null, CancellationToken ct = default)
    {
        await DisposeAsync();
        var configs = McpServerConfig.LoadFromFile(configPath);
        foreach (var cfg in configs)
        {
            IMcpTransport? transport = null;
            try
            {
                transport = !string.IsNullOrWhiteSpace(cfg.Command)
                    ? new StdioMcpTransport(cfg, _vault)
                    : !string.IsNullOrWhiteSpace(cfg.Url)
                        ? new HttpMcpTransport(cfg, _vault)
                        : throw new InvalidOperationException("No command or url");

                await transport.RequestAsync("initialize", new JsonObject
                {
                    ["protocolVersion"] = "2024-11-05",
                    ["capabilities"] = new JsonObject(),
                    ["clientInfo"] = new JsonObject { ["name"] = "templnote-harness", ["version"] = "0.1.0" }
                }, ct);
                await transport.NotifyAsync("notifications/initialized", new JsonObject(), ct);

                var listRes = await transport.RequestAsync("tools/list", new JsonObject(), ct);
                if (listRes["tools"] is JsonArray arr)
                {
                    foreach (var item in arr)
                    {
                        if (item is not JsonObject t) continue;
                        var name = t["name"]?.GetValue<string>() ?? string.Empty;
                        if (name.Length == 0) continue;
                        var info = new McpToolInfo(
                            cfg.Name,
                            name,
                            t["description"]?.GetValue<string>() ?? string.Empty,
                            t["inputSchema"] as JsonObject ?? new JsonObject { ["type"] = "object", ["properties"] = new JsonObject() });
                        _tools[info.NamespacedName] = info;
                    }
                }
                _transports[cfg.Name] = transport;
            }
            catch
            {
                if (transport is not null)
                {
                    try { await transport.DisposeAsync(); } catch { }
                }
                // Individual server failure should not block other servers.
            }
        }
    }

    public bool TryGetTool(string namespacedName, out McpToolInfo? info) => _tools.TryGetValue(namespacedName, out info);

    public async Task<JsonObject> CallToolAsync(string namespacedName, JsonObject args, CancellationToken ct)
    {
        if (!_tools.TryGetValue(namespacedName, out var info))
            return new JsonObject { ["error"] = $"Unknown MCP tool: {namespacedName}" };
        if (!_transports.TryGetValue(info.ServerName, out var transport))
            return new JsonObject { ["error"] = $"MCP server '{info.ServerName}' is not connected." };

        return await transport.RequestAsync("tools/call", new JsonObject
        {
            ["name"] = info.Name,
            ["arguments"] = args.DeepClone()
        }, ct);
    }

    public async ValueTask DisposeAsync()
    {
        _tools.Clear();
        foreach (var (_, t) in _transports)
            await t.DisposeAsync();
        _transports.Clear();
    }
}
