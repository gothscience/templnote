using System.Net;
using System.Text.Json.Nodes;
using Templnote.Engine;

namespace Templnote.Plugins;

public static class NetworkPolicy
{
    public static bool IsAllowed(string url)
    {
        if (!Uri.TryCreate(url, UriKind.Absolute, out var uri)) return false;
        var scheme = uri.Scheme.ToLowerInvariant();
        if (scheme is "qrc" or "data" or "app-resource") return true;
        if (scheme is not ("http" or "https")) return false;
        var host = uri.Host.ToLowerInvariant();
        return host is "127.0.0.1" or "localhost" or "::1";
    }

    public static bool IsAllowedFetch(string url)
    {
        if (!Uri.TryCreate(url, UriKind.Absolute, out var uri)) return false;
        var scheme = uri.Scheme.ToLowerInvariant();
        if (scheme == "https") return true;
        if (scheme != "http") return false;
        var host = uri.Host.ToLowerInvariant();
        return host is "127.0.0.1" or "localhost" or "::1";
    }
}

public sealed class PluginHost
{
    private readonly PluginManager _manager;
    private readonly string _cacheDirectory;
    private static readonly System.Text.RegularExpressions.Regex KeyPattern =
        new(@"\A[A-Za-z0-9_-]{1,64}\z");

    public PluginHost(PluginManager manager, string? cacheDirectory = null)
    {
        _manager = manager;
        _cacheDirectory = cacheDirectory ?? manager.Paths.CacheDirectory;
    }

    private string CachePath(string pluginId, string key)
        => Path.Combine(_cacheDirectory, "plugin-cache", pluginId, key + ".json");

    private static bool SafeKey(string key) => KeyPattern.IsMatch(key);

    public bool CanFetch(string pluginId)
        => PluginId.IsValid(pluginId) && _manager.IsEnabled(pluginId) &&
           _manager.IsPluginApproved(pluginId) && _manager.PluginPermissions(pluginId).Contains("network");

    public bool HasPermission(string pluginId, string permission)
        => PluginId.IsValid(pluginId) && _manager.IsEnabled(pluginId) &&
           _manager.IsPluginApproved(pluginId) && _manager.PluginPermissions(pluginId).Contains(permission);

    public string FetchJson(string pluginId, string cacheKey, int ttlSeconds = 3600)
    {
        if (!PluginId.IsValid(pluginId) || !SafeKey(cacheKey)) return string.Empty;
        var path = CachePath(pluginId, cacheKey);
        if (!File.Exists(path)) return string.Empty;
        try
        {
            var node = Json.Parse(File.ReadAllText(path)) as JsonObject;
            if (node is null) return string.Empty;
            var stored = Json.Long(Json.Get(node, "_tnCachedAt"));
            var now = DateTimeOffset.UtcNow.ToUnixTimeSeconds();
            if (stored <= 0 || now - stored >= ttlSeconds) return string.Empty;
            return Json.Serialize(node);
        }
        catch { return string.Empty; }
    }

    public async Task<string> FetchJsonAsync(string pluginId, string url, string cacheKey, int ttlSeconds = 3600)
    {
        var cached = FetchJson(pluginId, cacheKey, ttlSeconds);
        if (cached.Length > 0) return cached;
        if (!CanFetch(pluginId) || !SafeKey(cacheKey) || !NetworkPolicy.IsAllowedFetch(url))
            return string.Empty;
        try
        {
            using var client = new HttpClient { Timeout = TimeSpan.FromSeconds(5) };
            var text = await client.GetStringAsync(url);
            var node = Json.Parse(text) as JsonObject;
            if (node is null) return string.Empty;
            node["_tnCachedAt"] = DateTimeOffset.UtcNow.ToUnixTimeSeconds();
            StoreCache(pluginId, cacheKey, node);
            return Json.Serialize(node);
        }
        catch { return string.Empty; }
    }

    private void StoreCache(string pluginId, string key, JsonObject value)
    {
        var path = CachePath(pluginId, key);
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        File.WriteAllText(path, Json.Serialize(value));
    }

    public bool ClearCache(string pluginId, string key)
    {
        if (!PluginId.IsValid(pluginId) || !SafeKey(key)) return false;
        var path = CachePath(pluginId, key);
        if (!File.Exists(path)) return false;
        File.Delete(path);
        return true;
    }
}
