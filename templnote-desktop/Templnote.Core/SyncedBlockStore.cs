using System.Text.Json;
using Templnote.Engine;

namespace Templnote.Core;

public sealed record SyncedBlockEntry(
    string SyncId,
    string Title,
    string Content,
    DateTimeOffset UpdatedUtc,
    IReadOnlyList<string> Pages);

/// <summary>
/// Vault-local <c>_synced.json</c> store for reusable Synced Blocks referenced
/// by <c>syncId</c> across multiple documents.
/// </summary>
public static class SyncedBlockStore
{
    private sealed class MutableEntry
    {
        public string Title { get; set; } = string.Empty;
        public string Content { get; set; } = string.Empty;
        public DateTimeOffset UpdatedUtc { get; set; } = DateTimeOffset.UtcNow;
        public HashSet<string> Pages { get; set; } = new(StringComparer.OrdinalIgnoreCase);
    }

    private static readonly Lock Gate = new();
    private static string? _cachedRoot;
    private static Dictionary<string, MutableEntry> _cache = new(StringComparer.Ordinal);

    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        WriteIndented = true
    };

    public static string CreateSyncId()
        => "sync_" + Guid.NewGuid().ToString("N")[..12];

    public static string ResolveRoot(string? vaultRoot)
        => string.IsNullOrWhiteSpace(vaultRoot) ? AppPaths.DocumentsDirectory() : vaultRoot;

    public static SyncedBlockEntry? Get(string? vaultRoot, string syncId)
    {
        if (string.IsNullOrWhiteSpace(syncId)) return null;
        var root = ResolveRoot(vaultRoot);
        lock (Gate)
        {
            EnsureLoadedLocked(root);
            return _cache.TryGetValue(syncId, out var entry) ? ToRecord(syncId, entry) : null;
        }
    }

    public static SyncedBlockEntry Upsert(
        string? vaultRoot,
        string syncId,
        string? title,
        string content,
        string? documentPath = null)
    {
        var id = string.IsNullOrWhiteSpace(syncId) ? CreateSyncId() : syncId.Trim();
        var root = ResolveRoot(vaultRoot);
        lock (Gate)
        {
            EnsureLoadedLocked(root);
            if (!_cache.TryGetValue(id, out var entry))
            {
                entry = new MutableEntry();
                _cache[id] = entry;
            }
            if (title is not null) entry.Title = title;
            entry.Content = content ?? string.Empty;
            entry.UpdatedUtc = DateTimeOffset.UtcNow;
            AddPageLocked(entry, root, documentPath);
            SaveLocked(root);
            return ToRecord(id, entry);
        }
    }

    public static SyncedBlockEntry? RegisterPage(string? vaultRoot, string syncId, string? documentPath)
    {
        if (string.IsNullOrWhiteSpace(syncId)) return null;
        var root = ResolveRoot(vaultRoot);
        lock (Gate)
        {
            EnsureLoadedLocked(root);
            if (!_cache.TryGetValue(syncId, out var entry)) return null;
            if (AddPageLocked(entry, root, documentPath))
                SaveLocked(root);
            return ToRecord(syncId, entry);
        }
    }

    private static bool AddPageLocked(MutableEntry entry, string root, string? documentPath)
    {
        if (string.IsNullOrWhiteSpace(documentPath)) return false;
        var rel = Path.GetRelativePath(root, documentPath).Replace('\\', '/');
        return entry.Pages.Add(rel);
    }

    private static SyncedBlockEntry ToRecord(string id, MutableEntry entry)
        => new(id, entry.Title, entry.Content, entry.UpdatedUtc, entry.Pages.OrderBy(p => p, StringComparer.OrdinalIgnoreCase).ToArray());

    private static string StorePath(string root) => Path.Combine(root, "_synced.json");

    private static void EnsureLoadedLocked(string root)
    {
        if (string.Equals(_cachedRoot, root, StringComparison.OrdinalIgnoreCase))
            return;

        _cachedRoot = root;
        _cache = new Dictionary<string, MutableEntry>(StringComparer.Ordinal);

        var path = StorePath(root);
        if (!File.Exists(path)) return;
        try
        {
            var json = File.ReadAllText(path);
            var loaded = JsonSerializer.Deserialize<Dictionary<string, MutableEntry>>(json, JsonOptions);
            if (loaded is null) return;
            foreach (var kv in loaded)
            {
                if (string.IsNullOrWhiteSpace(kv.Key) || kv.Value is null) continue;
                kv.Value.Pages ??= new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                _cache[kv.Key] = kv.Value;
            }
        }
        catch
        {
            // Keep empty cache if corrupted; next write recovers cleanly.
        }
    }

    private static void SaveLocked(string root)
    {
        Directory.CreateDirectory(root);
        var path = StorePath(root);
        var tmp = path + ".tmp";
        var json = JsonSerializer.Serialize(_cache, JsonOptions);
        File.WriteAllText(tmp, json);
        File.Move(tmp, path, overwrite: true);
    }
}
