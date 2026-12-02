using System.Text.Json;
using Templnote.Engine;

namespace Templnote.Core;

/// <summary>
/// Vault-local <c>_tags.json</c> registry so every created tag is immediately
/// available in "Browse all Tags" across all notes.
/// </summary>
public static class TagStore
{
    public const int MaxTagLength = 24;

    private static readonly Lock Gate = new();
    private static string? _cachedRoot;
    private static HashSet<string> _tags = new(StringComparer.OrdinalIgnoreCase);

    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        WriteIndented = true
    };

    public static string Normalize(string? raw)
    {
        if (string.IsNullOrWhiteSpace(raw)) return string.Empty;
        var trimmed = raw.Trim();
        return trimmed.Length > MaxTagLength ? trimmed[..MaxTagLength].TrimEnd() : trimmed;
    }

    public static IReadOnlyList<string> GetAll(string? vaultRoot = null)
    {
        var root = SyncedBlockStore.ResolveRoot(vaultRoot);
        lock (Gate)
        {
            EnsureLoadedLocked(root);
            return _tags.OrderBy(t => t, StringComparer.OrdinalIgnoreCase).ToArray();
        }
    }

    public static string Register(string? vaultRoot, string? rawTag)
    {
        var tag = Normalize(rawTag);
        if (tag.Length == 0) return string.Empty;
        var root = SyncedBlockStore.ResolveRoot(vaultRoot);
        lock (Gate)
        {
            EnsureLoadedLocked(root);
            if (_tags.Add(tag))
                SaveLocked(root);
            return tag;
        }
    }

    private static string StorePath(string root) => Path.Combine(root, "_tags.json");

    private static void EnsureLoadedLocked(string root)
    {
        if (string.Equals(_cachedRoot, root, StringComparison.OrdinalIgnoreCase))
            return;

        _cachedRoot = root;
        _tags = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var path = StorePath(root);
        if (!File.Exists(path)) return;
        try
        {
            var json = File.ReadAllText(path);
            var loaded = JsonSerializer.Deserialize<List<string>>(json, JsonOptions);
            if (loaded is null) return;
            foreach (var item in loaded)
            {
                var norm = Normalize(item);
                if (norm.Length > 0) _tags.Add(norm);
            }
        }
        catch
        {
            // Recover cleanly on next write.
        }
    }

    private static void SaveLocked(string root)
    {
        Directory.CreateDirectory(root);
        var path = StorePath(root);
        var tmp = path + ".tmp";
        var ordered = _tags.OrderBy(t => t, StringComparer.OrdinalIgnoreCase).ToArray();
        File.WriteAllText(tmp, JsonSerializer.Serialize(ordered, JsonOptions));
        File.Move(tmp, path, overwrite: true);
    }
}
