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

    public static bool IsPrivateOrReserved(IPAddress ip)
    {
        if (IPAddress.IsLoopback(ip) || IPAddress.Any.Equals(ip) || IPAddress.IPv6Any.Equals(ip))
            return true;
        if (ip.IsIPv4MappedToIPv6) ip = ip.MapToIPv4();
        var bytes = ip.GetAddressBytes();
        if (bytes.Length == 4)
        {
            if (bytes[0] == 10) return true; // 10.0.0.0/8
            if (bytes[0] == 100 && bytes[1] is >= 64 and <= 127) return true; // 100.64.0.0/10 CGNAT
            if (bytes[0] == 172 && bytes[1] is >= 16 and <= 31) return true; // 172.16.0.0/12
            if (bytes[0] == 192 && bytes[1] == 168) return true; // 192.168.0.0/16
            if (bytes[0] == 169 && bytes[1] == 254) return true; // 169.254.0.0/16 link-local
            if (bytes[0] == 198 && bytes[1] is 18 or 19) return true; // 198.18.0.0/15 benchmarking
            if (bytes[0] == 127) return true; // 127.0.0.0/8
            if (bytes[0] == 0) return true; // 0.0.0.0/8
            if (bytes[0] >= 224) return true; // 224.0.0.0/4 multicast + 240.0.0.0/4 reserved + 255.255.255.255 broadcast
        }
        else if (bytes.Length == 16)
        {
            if ((bytes[0] & 0xfe) == 0xfc) return true; // fc00::/7 unique local
            if (bytes[0] == 0xfe && (bytes[1] & 0xc0) == 0x80) return true; // fe80::/10 link-local
            if (bytes[0] == 0xff) return true; // ff00::/8 multicast
            if (bytes[0] == 0x00 && bytes[1] == 0x64 && bytes[2] == 0xff && bytes[3] == 0x9b) return true; // 64:ff9b::/96 NAT64
            if (bytes[0] == 0x20 && bytes[1] == 0x01 && bytes[2] == 0x00 && bytes[3] == 0x00) return true; // 2001::/32 Teredo
            if (bytes[0] == 0x20 && bytes[1] == 0x02) return true; // 2002::/16 6to4
        }
        return false;
    }

    public static SocketsHttpHandler CreateSafeHttpHandler() => new()
    {
        AllowAutoRedirect = false,
        ConnectCallback = async (context, ct) =>
        {
            var host = context.DnsEndPoint.Host;
            var addresses = await Dns.GetHostAddressesAsync(host, ct);
            if (addresses.Length == 0)
                throw new HttpRequestException($"DNS resolution returned no addresses for {host}.");
            var allowed = addresses.FirstOrDefault(ip => !IsPrivateOrReserved(ip));
            if (allowed is null)
                throw new HttpRequestException($"Blocked connection to private/reserved address for {host}.");

            var socket = new System.Net.Sockets.Socket(allowed.AddressFamily, System.Net.Sockets.SocketType.Stream, System.Net.Sockets.ProtocolType.Tcp)
            {
                NoDelay = true
            };
            try
            {
                await socket.ConnectAsync(new IPEndPoint(allowed, context.DnsEndPoint.Port), ct);
                return new System.Net.Sockets.NetworkStream(socket, ownsSocket: true);
            }
            catch
            {
                socket.Dispose();
                throw;
            }
        }
    };
}

public sealed class PluginHost
{
    private const int MaxResponseBytes = 4 * 1024 * 1024;
    private static readonly HttpClient SharedHttpClient = new(NetworkPolicy.CreateSafeHttpHandler())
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
