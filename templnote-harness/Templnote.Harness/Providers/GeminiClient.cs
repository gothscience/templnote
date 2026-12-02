using System.Runtime.CompilerServices;
using System.Text;
using System.Text.Json.Nodes;
using Templnote.Harness.Secrets;

namespace Templnote.Harness.Providers;

public sealed class GeminiClient
{
    public const string ApiKeySecretName = "gemini_api_key";
    private readonly HttpClient _http;
    private readonly ISecretVault _vault;

    public GeminiClient(ISecretVault vault, HttpClient? httpClient = null)
    {
        _vault = vault;
        _http = httpClient ?? new HttpClient();
    }

    public async IAsyncEnumerable<OpenRouterStreamEvent> StreamChatAsync(
        string model,
        JsonArray openAiMessages,
        [EnumeratorCancellation] CancellationToken ct = default)
    {
        var apiKey = _vault.GetSecret(ApiKeySecretName);
        if (string.IsNullOrWhiteSpace(apiKey))
        {
            yield return new OpenRouterStreamEvent(Error: "Gemini API key is not configured.");
            yield break;
        }

        var contents = new JsonArray();
        foreach (var msg in openAiMessages)
        {
            if (msg is not JsonObject m) continue;
            var role = m["role"]?.GetValue<string>() == "assistant" ? "model" : "user";
            var text = m["content"]?.GetValue<string>() ?? string.Empty;
            if (text.Length == 0) continue;
            contents.Add(new JsonObject
            {
                ["role"] = role,
                ["parts"] = new JsonArray { new JsonObject { ["text"] = text } }
            });
        }

        var body = new JsonObject { ["contents"] = contents };
        var url = $"https://generativelanguage.googleapis.com/v1beta/models/{Uri.EscapeDataString(model)}:streamGenerateContent?alt=sse";

        using var req = new HttpRequestMessage(HttpMethod.Post, url)
        {
            Content = new StringContent(body.ToJsonString(), Encoding.UTF8, "application/json")
        };
        req.Headers.TryAddWithoutValidation("x-goog-api-key", apiKey);

        using var resp = await _http.SendAsync(req, HttpCompletionOption.ResponseHeadersRead, ct);
        if (!resp.IsSuccessStatusCode)
        {
            var errText = await resp.Content.ReadAsStringAsync(ct);
            yield return new OpenRouterStreamEvent(Error: $"Gemini HTTP {(int)resp.StatusCode}: {errText}");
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
            if (string.IsNullOrEmpty(data)) continue;
            foreach (var ev in ParseSsePayload(data))
                yield return ev;
        }
        yield return new OpenRouterStreamEvent(IsDone: true);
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

        var parts = root?["candidates"]?[0]?["content"]?["parts"] as JsonArray;
        if (parts is null) yield break;
        foreach (var p in parts)
        {
            if (p?["text"]?.GetValue<string>() is string text && text.Length > 0)
                yield return new OpenRouterStreamEvent(TextDelta: text);
        }
    }

    public async Task<(List<(string Id, string Name)> Models, string? Error)> FetchModelsAsync(CancellationToken ct = default)
    {
        var apiKey = _vault.GetSecret(ApiKeySecretName);
        if (string.IsNullOrWhiteSpace(apiKey))
            return (new List<(string, string)>(), "Gemini API key is not configured.");

        const string url = "https://generativelanguage.googleapis.com/v1beta/models";
        using var req = new HttpRequestMessage(HttpMethod.Get, url);
        req.Headers.TryAddWithoutValidation("x-goog-api-key", apiKey);
        using var resp = await _http.SendAsync(req, ct);
        if (!resp.IsSuccessStatusCode)
            return (new List<(string, string)>(), $"Gemini HTTP {(int)resp.StatusCode}");

        var json = await resp.Content.ReadAsStringAsync(ct);
        var root = JsonNode.Parse(json);
        var arr = root?["models"] as JsonArray;
        var list = new List<(string Id, string Name)>();
        if (arr is not null)
        {
            foreach (var item in arr)
            {
                var methods = item?["supportedGenerationMethods"] as JsonArray;
                bool supportsGenerate = methods is not null && methods.Any(m => m?.GetValue<string>() == "generateContent");
                if (!supportsGenerate) continue;

                var fullName = item?["name"]?.GetValue<string>();
                if (string.IsNullOrWhiteSpace(fullName)) continue;
                var id = fullName.StartsWith("models/", StringComparison.Ordinal) ? fullName["models/".Length..] : fullName;
                var display = item?["displayName"]?.GetValue<string>();
                list.Add((id, string.IsNullOrWhiteSpace(display) ? id : display));
            }
        }
        list.Sort((a, b) => string.Compare(a.Name, b.Name, StringComparison.OrdinalIgnoreCase));
        return (list, null);
    }
}
