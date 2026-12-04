using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using Templnote.Engine;

namespace Templnote.Harness.Secrets;

/// <summary>
/// Isolated secret store. Only HTTP provider transports should hold a reference;
/// never pass secret values into LLM prompts, tool schemas, or logs.
/// </summary>
public interface ISecretVault
{
    string? GetSecret(string key);
    void SetSecret(string key, string value);
    bool HasSecret(string key);
    void DeleteSecret(string key);
}

public sealed class DpapiSecretVault : ISecretVault
{
    private readonly string _vaultPath;
    private readonly object _gate = new();
    private Dictionary<string, string>? _cache;

    public DpapiSecretVault(string? vaultPath = null)
    {
        _vaultPath = string.IsNullOrWhiteSpace(vaultPath)
            ? Path.Combine(AppPaths.ConfigDirectory(), "secrets.bin")
            : vaultPath;
    }

    public string? GetSecret(string key)
    {
        lock (_gate)
        {
            var map = GetOrLoadUnlocked();
            return map.TryGetValue(key, out var val) && !string.IsNullOrEmpty(val) ? val : null;
        }
    }

    public bool HasSecret(string key) => GetSecret(key) is not null;

    public void SetSecret(string key, string value)
    {
        lock (_gate)
        {
            var map = GetOrLoadUnlocked();
            map[key] = value;
            SaveUnlocked(map);
        }
    }

    public void DeleteSecret(string key)
    {
        lock (_gate)
        {
            var map = GetOrLoadUnlocked();
            if (map.Remove(key))
                SaveUnlocked(map);
        }
    }

    private bool _loadFailed;

    private Dictionary<string, string> GetOrLoadUnlocked()
        => _cache ??= LoadUnlocked();

    private Dictionary<string, string> LoadUnlocked()
    {
        if (!File.Exists(_vaultPath)) return new(StringComparer.Ordinal);
        try
        {
            var encrypted = File.ReadAllBytes(_vaultPath);
            var plain = ProtectedData.Unprotect(encrypted, null, DataProtectionScope.CurrentUser);
            _loadFailed = false;
            return JsonSerializer.Deserialize<Dictionary<string, string>>(plain)
                   ?? new(StringComparer.Ordinal);
        }
        catch
        {
            _loadFailed = true;
            return new(StringComparer.Ordinal);
        }
    }

    private void SaveUnlocked(Dictionary<string, string> map)
    {
        if (_loadFailed) return;
        var dir = Path.GetDirectoryName(Path.GetFullPath(_vaultPath));
        if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
        var plain = Encoding.UTF8.GetBytes(JsonSerializer.Serialize(map));
        var encrypted = ProtectedData.Protect(plain, null, DataProtectionScope.CurrentUser);
        var tmp = _vaultPath + ".tmp";
        File.WriteAllBytes(tmp, encrypted);
        File.Move(tmp, _vaultPath, overwrite: true);
    }
}
