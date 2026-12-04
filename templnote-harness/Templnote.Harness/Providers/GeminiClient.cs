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
        JsonArray? tools = null,
        [EnumeratorCancellation] CancellationToken ct = default)
    {
        var apiKey = _vault.GetSecret(ApiKeySecretName);
        if (string.IsNullOrWhiteSpace(apiKey))
        {
            yield return new OpenRouterStreamEvent(Error: "Gemini API key is not configured.");
            yield break;
        }

        var contents = new JsonArray();
        var systemParts = new JsonArray();
        foreach (var msg in openAiMessages)
        {
            if (msg is not JsonObject m) continue;
            var rawRole = m["role"]?.GetValue<string>() ?? "user";
            var parts = BuildGeminiParts(m["content"]);
            if (parts.Count == 0) continue;

            if (rawRole == "system")
            {
                foreach (var p in parts)
                    if (p is not null) systemParts.Add(p.DeepClone());
                continue;
            }

            var role = rawRole == "assistant" ? "model" : "user";
            contents.Add(new JsonObject
            {
                ["role"] = role,
                ["parts"] = parts
            });
        }

        var body = new JsonObject { ["contents"] = contents };
        if (systemParts.Count > 0)
            body["systemInstruction"] = new JsonObject { ["parts"] = systemParts };
        if (tools is { Count: > 0 })
        {
            var decls = new JsonArray();
            foreach (var t in tools)
            {
                if (t?["function"] is JsonObject fn)
                {
                    var decl = new JsonObject { ["name"] = fn["name"]?.DeepClone() };
                    if (fn["description"] is { } desc) decl["description"] = desc.DeepClone();
                    if (fn["parameters"] is { } prm) decl["parameters"] = prm.DeepClone();
                    decls.Add(decl);
                }
            }
            if (decls.Count > 0)
                body["tools"] = new JsonArray { new JsonObject { ["functionDeclarations"] = decls } };
        }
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

        await foreach (var data in SseStreamHelper.ReadDataLinesAsync(resp, ct))
        {
            foreach (var ev in ParseSsePayload(data))
                yield return ev;
        }
        yield return new OpenRouterStreamEvent(IsDone: true);
    }

    private static JsonArray BuildGeminiParts(JsonNode? contentNode)
    {
        var parts = new JsonArray();
        if (contentNode is JsonValue v && v.TryGetValue<string>(out var str) && str.Length > 0)
        {
            parts.Add(new JsonObject { ["text"] = str });
            return parts;
        }
        if (contentNode is JsonArray arr)
        {
            foreach (var item in arr)
            {
                if (item is not JsonObject obj) continue;
                var type = obj["type"]?.GetValue<string>();
                if (type == "text" && obj["text"] is JsonValue tv && tv.TryGetValue<string>(out var t) && t.Length > 0)
                {
                    parts.Add(new JsonObject { ["text"] = t });
                }
                else if (type == "image_url" && obj["image_url"]?["url"] is JsonValue uv && uv.TryGetValue<string>(out var url) &&
                         url.StartsWith("data:", StringComparison.OrdinalIgnoreCase))
                {
                    var comma = url.IndexOf(',');
                    var semi = url.IndexOf(';');
                    if (comma > 5 && semi > 5 && semi < comma)
                    {
                        var mime = url[5..semi];
                        var b64 = url[(comma + 1)..];
                        parts.Add(new JsonObject
                        {
                            ["inlineData"] = new JsonObject { ["mimeType"] = mime, ["data"] = b64 }
                        });
                    }
                }
            }
        }
        return parts;
    }

    public async Task<(string Text, string? Error)> CompleteAsync(string model, string prompt, CancellationToken ct = default)
    {
        var apiKey = _vault.GetSecret(ApiKeySecretName);
        if (string.IsNullOrWhiteSpace(apiKey))
            return (string.Empty, "Gemini API key is not configured.");

        var body = new JsonObject
        {
            ["contents"] = new JsonArray
            {
                new JsonObject
                {
                    ["role"] = "user",
                    ["parts"] = new JsonArray { new JsonObject { ["text"] = prompt } }
                }
            }
        };
        var url = $"https://generativelanguage.googleapis.com/v1beta/models/{Uri.EscapeDataString(model)}:generateContent";
        using var req = new HttpRequestMessage(HttpMethod.Post, url)
        {
            Content = new StringContent(body.ToJsonString(), Encoding.UTF8, "application/json")
        };
        req.Headers.TryAddWithoutValidation("x-goog-api-key", apiKey);
        using var resp = await _http.SendAsync(req, ct);
        var json = await resp.Content.ReadAsStringAsync(ct);
        if (!resp.IsSuccessStatusCode)
            return (string.Empty, $"Gemini HTTP {(int)resp.StatusCode}: {json}");
        try
        {
            var root = JsonNode.Parse(json);
            var parts = root?["candidates"]?[0]?["content"]?["parts"] as JsonArray;
            var text = string.Join("", parts?.Select(p => p?["text"]?.GetValue<string>() ?? string.Empty) ?? []);
            return (text, null);
        }
        catch (Exception ex)
        {
            return (string.Empty, "Could not parse completion response: " + ex.Message);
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
