using System.Net.Http.Headers;
using System.Runtime.CompilerServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Templnote.Harness.Secrets;

namespace Templnote.Harness.Providers;

public sealed record OpenRouterToolCallDelta(int Index, string? Id, string? Name, string? ArgumentsDelta);

public sealed record OpenRouterStreamEvent(
    string? TextDelta = null,
    OpenRouterToolCallDelta? ToolCall = null,
    bool IsDone = false,
    string? Error = null);

public sealed class OpenRouterClient
{
    public const string ApiKeySecretName = "openrouter_api_key";
    private const string Endpoint = "https://openrouter.ai/api/v1/chat/completions";

    private readonly HttpClient _http;
    private readonly ISecretVault _vault;

    public OpenRouterClient(ISecretVault vault, HttpClient? httpClient = null)
    {
        _vault = vault;
        _http = httpClient ?? new HttpClient();
    }

    public async IAsyncEnumerable<OpenRouterStreamEvent> StreamChatAsync(
        string model,
        JsonArray messages,
        JsonArray? tools = null,
        [EnumeratorCancellation] CancellationToken ct = default)
    {
        var apiKey = _vault.GetSecret(ApiKeySecretName);
        if (string.IsNullOrWhiteSpace(apiKey))
        {
            yield return new OpenRouterStreamEvent(Error: "OpenRouter API key is not configured.");
            yield break;
        }

        var body = new JsonObject
        {
            ["model"] = model,
            ["stream"] = true,
            ["messages"] = messages.DeepClone()
        };
        if (tools is { Count: > 0 })
            body["tools"] = tools.DeepClone();

        using var req = new HttpRequestMessage(HttpMethod.Post, Endpoint)
        {
            Content = new StringContent(body.ToJsonString(), Encoding.UTF8, "application/json")
        };
        req.Headers.Authorization = new AuthenticationHeaderValue("Bearer", apiKey);
        req.Headers.TryAddWithoutValidation("HTTP-Referer", "https://templnote.app");
        req.Headers.TryAddWithoutValidation("X-Title", "Templnote");

        using var resp = await _http.SendAsync(req, HttpCompletionOption.ResponseHeadersRead, ct);
        if (!resp.IsSuccessStatusCode)
        {
            var errText = await resp.Content.ReadAsStringAsync(ct);
            yield return new OpenRouterStreamEvent(Error: $"OpenRouter HTTP {(int)resp.StatusCode}: {errText}");
            yield break;
        }

        await using var stream = await resp.Content.ReadAsStreamAsync(ct);
        using var reader = new StreamReader(stream, Encoding.UTF8);
        while (!ct.IsCancellationRequested)
        {
            var line = await reader.ReadLineAsync(ct);
            if (line is null) break;
            if (!line.StartsWith("data:", StringComparison.Ordinal)) continue;
            var data = line["data:".Length..].Trim();
            if (data == "[DONE]")
            {
                yield return new OpenRouterStreamEvent(IsDone: true);
                yield break;
            }
            if (string.IsNullOrEmpty(data)) continue;

            foreach (var ev in ParseSsePayload(data))
                yield return ev;
        }
    }

    public static IEnumerable<OpenRouterStreamEvent> ParseSsePayload(string json)
    {
        JsonNode? root;
        try { root = JsonNode.Parse(json); }
        catch { yield break; }

        if (root?["error"]?["message"]?.GetValue<string>() is string errMsg)
        {
            yield return new OpenRouterStreamEvent(Error: errMsg);
            yield break;
        }

        var delta = root?["choices"]?[0]?["delta"];
        if (delta is null) yield break;

        if (delta["content"]?.GetValue<string>() is string text && text.Length > 0)
            yield return new OpenRouterStreamEvent(TextDelta: text);

        if (delta["tool_calls"] is JsonArray toolCalls)
        {
            foreach (var tc in toolCalls)
            {
                if (tc is null) continue;
                var idx = tc["index"]?.GetValue<int>() ?? 0;
                var id = tc["id"]?.GetValue<string>();
                var fn = tc["function"];
                var name = fn?["name"]?.GetValue<string>();
                var args = fn?["arguments"]?.GetValue<string>();
                yield return new OpenRouterStreamEvent(
                    ToolCall: new OpenRouterToolCallDelta(idx, id, name, args));
            }
        }
    }

    public async Task<(List<(string Id, string Name)> Models, string? Error)> FetchModelsAsync(CancellationToken ct = default)
    {
        var apiKey = _vault.GetSecret(ApiKeySecretName);
        if (string.IsNullOrWhiteSpace(apiKey))
            return (new List<(string, string)>(), "OpenRouter API key is not configured.");

        var (models, error, status) = await FetchModelsFromUrlAsync("https://openrouter.ai/api/v1/models/user", apiKey, ct);
        if (error is not null && status == System.Net.HttpStatusCode.NotFound)
            (models, error, _) = await FetchModelsFromUrlAsync("https://openrouter.ai/api/v1/models", apiKey, ct);

        return (models, error);
    }

    private async Task<(List<(string Id, string Name)> Models, string? Error, System.Net.HttpStatusCode Status)> FetchModelsFromUrlAsync(
        string url, string apiKey, CancellationToken ct)
    {
        using var req = new HttpRequestMessage(HttpMethod.Get, url);
        req.Headers.Authorization = new AuthenticationHeaderValue("Bearer", apiKey);
        req.Headers.TryAddWithoutValidation("HTTP-Referer", "https://templnote.app");
        req.Headers.TryAddWithoutValidation("X-Title", "Templnote");

        using var resp = await _http.SendAsync(req, ct);
        if (!resp.IsSuccessStatusCode)
            return (new List<(string, string)>(), $"OpenRouter HTTP {(int)resp.StatusCode}", resp.StatusCode);

        var json = await resp.Content.ReadAsStringAsync(ct);
        var root = JsonNode.Parse(json);
        var data = root?["data"] as JsonArray;
        var list = new List<(string Id, string Name)>();
        if (data is not null)
        {
            foreach (var item in data)
            {
                var id = item?["id"]?.GetValue<string>();
                if (string.IsNullOrWhiteSpace(id)) continue;
                var name = item?["name"]?.GetValue<string>();
                list.Add((id, string.IsNullOrWhiteSpace(name) ? id : name));
            }
        }
        list.Sort((a, b) => string.Compare(a.Name, b.Name, StringComparison.OrdinalIgnoreCase));
        return (list, null, resp.StatusCode);
    }
}
