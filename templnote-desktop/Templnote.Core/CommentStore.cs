using System.Text.Json;
using Templnote.Engine;

namespace Templnote.Core;

public sealed record CommentMessage(string Author, string Text, DateTimeOffset CreatedUtc);

/// <summary>
/// One comment thread anchored to a block (RangeStart/RangeEnd are raw text
/// offsets, or -1 for a whole-block comment). DocumentPath is vault-relative.
/// </summary>
public sealed record CommentThread(
    string Id,
    string DocumentPath,
    string BlockId,
    int RangeStart,
    int RangeEnd,
    bool Resolved,
    DateTimeOffset CreatedUtc,
    IReadOnlyList<CommentMessage> Messages);

/// <summary>
/// Vault-local <c>_comments.json</c> store for block-anchored comment threads,
/// following the same cache + atomic-write pattern as <see cref="SyncedBlockStore"/>.
/// </summary>
public static class CommentStore
{
    private sealed class MutableMessage
    {
        public string Author { get; set; } = string.Empty;
        public string Text { get; set; } = string.Empty;
        public DateTimeOffset CreatedUtc { get; set; } = DateTimeOffset.UtcNow;
    }

    private sealed class MutableThread
    {
        public string DocumentPath { get; set; } = string.Empty;
        public string BlockId { get; set; } = string.Empty;
        public int RangeStart { get; set; } = -1;
        public int RangeEnd { get; set; } = -1;
        public bool Resolved { get; set; }
        public DateTimeOffset CreatedUtc { get; set; } = DateTimeOffset.UtcNow;
        public List<MutableMessage> Messages { get; set; } = new();
    }

    private static readonly Lock Gate = new();
    private static string? _cachedRoot;
    private static Dictionary<string, MutableThread> _cache = new(StringComparer.Ordinal);

    private static readonly JsonSerializerOptions JsonOptions = new() { WriteIndented = true };

    public static string ResolveRoot(string? vaultRoot)
        => string.IsNullOrWhiteSpace(vaultRoot) ? AppPaths.DocumentsDirectory() : vaultRoot;

    public static IReadOnlyList<CommentThread> ForBlock(string? vaultRoot, string? documentPath, string blockId)
    {
        if (string.IsNullOrEmpty(documentPath) || string.IsNullOrEmpty(blockId)) return Array.Empty<CommentThread>();
        var root = ResolveRoot(vaultRoot);
        var rel = Relative(root, documentPath);
        lock (Gate)
        {
            EnsureLoadedLocked(root);
            return _cache
                .Where(kv => string.Equals(kv.Value.DocumentPath, rel, StringComparison.OrdinalIgnoreCase)
                             && string.Equals(kv.Value.BlockId, blockId, StringComparison.Ordinal))
                .OrderBy(kv => kv.Value.CreatedUtc)
                .Select(kv => ToRecord(kv.Key, kv.Value))
                .ToList();
        }
    }

    public static IReadOnlyList<CommentThread> ForDocument(string? vaultRoot, string? documentPath)
    {
        if (string.IsNullOrEmpty(documentPath)) return Array.Empty<CommentThread>();
        var root = ResolveRoot(vaultRoot);
        var rel = Relative(root, documentPath);
        lock (Gate)
        {
            EnsureLoadedLocked(root);
            return _cache
                .Where(kv => string.Equals(kv.Value.DocumentPath, rel, StringComparison.OrdinalIgnoreCase))
                .OrderBy(kv => kv.Value.CreatedUtc)
                .Select(kv => ToRecord(kv.Key, kv.Value))
                .ToList();
        }
    }

    public static int CountForBlock(string? vaultRoot, string? documentPath, string blockId, bool unresolvedOnly = true)
        => ForBlock(vaultRoot, documentPath, blockId).Count(t => !unresolvedOnly || !t.Resolved);

    public static CommentThread AddThread(
        string? vaultRoot, string documentPath, string blockId,
        int rangeStart, int rangeEnd, string author, string text)
    {
        var root = ResolveRoot(vaultRoot);
        var id = "cmt_" + Guid.NewGuid().ToString("N")[..12];
        lock (Gate)
        {
            EnsureLoadedLocked(root);
            var thread = new MutableThread
            {
                DocumentPath = Relative(root, documentPath),
                BlockId = blockId,
                RangeStart = rangeStart,
                RangeEnd = rangeEnd,
                Resolved = false,
                CreatedUtc = DateTimeOffset.UtcNow,
                Messages = new List<MutableMessage>
                {
                    new() { Author = author, Text = text, CreatedUtc = DateTimeOffset.UtcNow }
                }
            };
            _cache[id] = thread;
            SaveLocked(root);
            return ToRecord(id, thread);
        }
    }

    public static bool Reply(string? vaultRoot, string threadId, string author, string text)
    {
        var root = ResolveRoot(vaultRoot);
        lock (Gate)
        {
            EnsureLoadedLocked(root);
            if (!_cache.TryGetValue(threadId, out var thread)) return false;
            thread.Messages.Add(new MutableMessage
            {
                Author = author,
                Text = text,
                CreatedUtc = DateTimeOffset.UtcNow
            });
            SaveLocked(root);
            return true;
        }
    }

    public static bool SetResolved(string? vaultRoot, string threadId, bool resolved)
    {
        var root = ResolveRoot(vaultRoot);
        lock (Gate)
        {
            EnsureLoadedLocked(root);
            if (!_cache.TryGetValue(threadId, out var thread)) return false;
            thread.Resolved = resolved;
            SaveLocked(root);
            return true;
        }
    }

    private static string Relative(string root, string? documentPath)
    {
        if (string.IsNullOrWhiteSpace(documentPath)) return string.Empty;
        try { return Path.GetRelativePath(root, documentPath).Replace('\\', '/'); }
        catch { return documentPath; }
    }

    private static CommentThread ToRecord(string id, MutableThread thread)
        => new(id, thread.DocumentPath, thread.BlockId, thread.RangeStart, thread.RangeEnd,
            thread.Resolved, thread.CreatedUtc,
            thread.Messages.Select(m => new CommentMessage(m.Author, m.Text, m.CreatedUtc)).ToArray());

    private static string StorePath(string root) => Path.Combine(root, "_comments.json");

    private static void EnsureLoadedLocked(string root)
    {
        if (string.Equals(_cachedRoot, root, StringComparison.OrdinalIgnoreCase)) return;
        _cachedRoot = root;
        _cache = new Dictionary<string, MutableThread>(StringComparer.Ordinal);
        var path = StorePath(root);
        if (!File.Exists(path)) return;
        try
        {
            var loaded = JsonSerializer.Deserialize<Dictionary<string, MutableThread>>(File.ReadAllText(path), JsonOptions);
            if (loaded is null) return;
            foreach (var kv in loaded)
            {
                if (string.IsNullOrWhiteSpace(kv.Key) || kv.Value is null) continue;
                kv.Value.Messages ??= new List<MutableMessage>();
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
        File.WriteAllText(tmp, JsonSerializer.Serialize(_cache, JsonOptions));
        File.Move(tmp, path, overwrite: true);
    }
}
