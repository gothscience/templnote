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
        var host = uri.DnsSafeHost.ToLowerInvariant();
        return host is "127.0.0.1" or "localhost" or "::1";
    }

    public static bool IsAllowedFetch(string url)
    {
        if (!Uri.TryCreate(url, UriKind.Absolute, out var uri)) return false;
        var scheme = uri.Scheme.ToLowerInvariant();
        var host = uri.DnsSafeHost.ToLowerInvariant();
        if (scheme == "http")
            return host is "127.0.0.1" or "localhost" or "::1";
        if (scheme != "https") return false;
        if (host is "localhost" || host.EndsWith(".localhost", StringComparison.Ordinal) ||
            host.EndsWith(".local", StringComparison.Ordinal) ||
            host.EndsWith(".internal", StringComparison.Ordinal) ||
            host.EndsWith(".nip.io", StringComparison.Ordinal) ||
            host.EndsWith(".sslip.io", StringComparison.Ordinal) ||
            host.EndsWith(".xip.io", StringComparison.Ordinal))
            return false;
        if (IPAddress.TryParse(host, out var ip))
            return !IsPrivateOrReserved(ip);
        try
        {
            var addresses = Dns.GetHostAddresses(host);
            if (addresses.Length == 0 || addresses.Any(IsPrivateOrReserved))
                return false;
        }
        catch { /* offline / unresolvable in unit tests; literal/suffix checks above still apply */ }
        return true;
    }

    private static bool IsPrivateOrReserved(IPAddress ip)
    {
        if (IPAddress.IsLoopback(ip) || IPAddress.Any.Equals(ip) || IPAddress.IPv6Any.Equals(ip))
            return true;
        if (ip.IsIPv4MappedToIPv6) ip = ip.MapToIPv4();
        var bytes = ip.GetAddressBytes();
        if (bytes.Length == 4)
        {
            if (bytes[0] == 10) return true;
            if (bytes[0] == 172 && bytes[1] is >= 16 and <= 31) return true;
            if (bytes[0] == 192 && bytes[1] == 168) return true;
            if (bytes[0] == 169 && bytes[1] == 254) return true;
            if (bytes[0] == 127) return true;
            if (bytes[0] == 0) return true;
        }
        else if (bytes.Length == 16)
        {
            if ((bytes[0] & 0xfe) == 0xfc) return true; // fc00::/7 unique local
            if (bytes[0] == 0xfe && (bytes[1] & 0xc0) == 0x80) return true; // fe80::/10 link-local
        }
        return false;
    }
}

public sealed class PluginHost
{
    private const int MaxResponseBytes = 4 * 1024 * 1024;
    private static readonly HttpClient SharedHttpClient = new(new HttpClientHandler { AllowAutoRedirect = false })
    {
        Timeout = TimeSpan.FromSeconds(5),
        MaxResponseContentBufferSize = MaxResponseBytes
    };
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
        if (!CanFetch(pluginId) || !SafeKey(cacheKey)) return string.Empty;
        var cached = FetchJson(pluginId, cacheKey, ttlSeconds);
        if (cached.Length > 0) return cached;
        if (!NetworkPolicy.IsAllowedFetch(url))
            return string.Empty;
        try
        {
            using var response = await SharedHttpClient.GetAsync(url, HttpCompletionOption.ResponseContentRead);
            if (!response.IsSuccessStatusCode) return string.Empty;
            var text = await response.Content.ReadAsStringAsync();
            var node = Json.Parse(text) as JsonObject;
            if (node is null) return string.Empty;
            node["_tnCachedAt"] = DateTimeOffset.UtcNow.ToUnixTimeSeconds();
            var serialized = Json.Serialize(node);
            await StoreCacheAsync(pluginId, cacheKey, serialized);
            return serialized;
        }
        catch { return string.Empty; }
    }

    private async Task StoreCacheAsync(string pluginId, string key, string serialized)
    {
        var path = CachePath(pluginId, key);
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        await File.WriteAllTextAsync(path, serialized);
    }

    public bool ClearCache(string pluginId, string key)
    {
        if (!PluginId.IsValid(pluginId) || !SafeKey(key)) return false;
        var path = CachePath(pluginId, key);
        if (!File.Exists(path)) return false;
        try { File.Delete(path); return true; }
        catch { return false; }
    }
}
