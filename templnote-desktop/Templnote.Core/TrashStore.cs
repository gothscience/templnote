using System.Text.Json;
using Templnote.Engine;

namespace Templnote.Core;

public sealed record TrashEntry(string Id, string OriginalPath, string Name, bool IsFolder, DateTimeOffset DeletedUtc);

/// <summary>
/// In-app trash: deleted explorer items are staged under
/// <see cref="AppPaths.TrashDirectory"/> (outside the vault, so search/grid
/// indexing never sees them) with a manifest for restore/permanent delete.
/// Follows the same cache + atomic-write pattern as <see cref="CommentStore"/>.
/// </summary>
public static class TrashStore
{
    private sealed class MutableEntry
    {
        public string OriginalPath { get; set; } = string.Empty;
        public string Name { get; set; } = string.Empty;
        public bool IsFolder { get; set; }
        public DateTimeOffset DeletedUtc { get; set; }
    }

    private static readonly Lock Gate = new();
    private static Dictionary<string, MutableEntry>? _cache;
    private static string _cachedRoot = string.Empty;

    private static readonly JsonSerializerOptions JsonOptions = new() { WriteIndented = true };

    private static string GetRoot()
    {
        var env = Environment.GetEnvironmentVariable("TEMPLNOTE_TRASH_DIR");
        return string.IsNullOrWhiteSpace(env) ? AppPaths.TrashDirectory() : env;
    }

    private static string ManifestPath => Path.Combine(GetRoot(), "_trash.json");

    /// <summary>Moves a file/folder into trash. Returns the entry, or null on failure.</summary>
    public static TrashEntry? Stage(string fullPath)
    {
        if (string.IsNullOrWhiteSpace(fullPath)) return null;
        var full = Path.GetFullPath(fullPath);
        var isFolder = Directory.Exists(full);
        if (!isFolder && !File.Exists(full)) return null;

        var id = Guid.NewGuid().ToString("N");
        var name = isFolder
            ? Path.GetFileName(full.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar))
            : Path.GetFileName(full);
        if (string.IsNullOrEmpty(name)) name = "item";

        lock (Gate)
        {
            EnsureLoadedLocked();
            var destDir = Path.Combine(GetRoot(), id);
            Directory.CreateDirectory(destDir);
            var dest = Path.Combine(destDir, name);
            try
            {
                MovePath(full, dest);
            }
            catch
            {
                return null;
            }
            var entry = new MutableEntry
            {
                OriginalPath = full,
                Name = name,
                IsFolder = isFolder,
                DeletedUtc = DateTimeOffset.UtcNow
            };
            _cache![id] = entry;
            SaveLocked();
            return new TrashEntry(id, full, name, isFolder, entry.DeletedUtc);
        }
    }

    public static IReadOnlyList<TrashEntry> List()
    {
        lock (Gate)
        {
            EnsureLoadedLocked();
            return _cache!
                .OrderByDescending(kv => kv.Value.DeletedUtc)
                .Select(kv => new TrashEntry(kv.Key, kv.Value.OriginalPath, kv.Value.Name, kv.Value.IsFolder, kv.Value.DeletedUtc))
                .ToList();
        }
    }

    /// <summary>Moves a trashed item back to its original location (suffixed on collision).</summary>
    public static bool Restore(string id)
    {
        lock (Gate)
        {
            EnsureLoadedLocked();
            if (!_cache!.TryGetValue(id, out var entry)) return false;
            var staged = Path.Combine(GetRoot(), id, entry.Name);
            if (!File.Exists(staged) && !Directory.Exists(staged)) return false;

            var dest = entry.OriginalPath;
            var parent = Path.GetDirectoryName(dest);
            if (!string.IsNullOrEmpty(parent)) Directory.CreateDirectory(parent);
            if (File.Exists(dest) || Directory.Exists(dest))
                dest = UniqueRestorePath(dest);
            try
            {
                MovePath(staged, dest);
                CleanupEntryDir(id);
                _cache.Remove(id);
                SaveLocked();
                return true;
            }
            catch { return false; }
        }
    }

    public static bool DeletePermanently(string id)
    {
        lock (Gate)
        {
            EnsureLoadedLocked();
            var dir = Path.Combine(GetRoot(), id);
            try
            {
                if (Directory.Exists(dir)) Directory.Delete(dir, recursive: true);
            }
            catch { return false; }
            _cache!.Remove(id);
            SaveLocked();
            return true;
        }
    }

    private static string UniqueRestorePath(string dest)
    {
        var dir = Path.GetDirectoryName(dest) ?? GetRoot();
        var name = Path.GetFileNameWithoutExtension(dest);
        var ext = Path.GetExtension(dest);
        var candidate = Path.Combine(dir, name + " (restored)" + ext);
        var n = 2;
        while (File.Exists(candidate) || Directory.Exists(candidate))
            candidate = Path.Combine(dir, $"{name} (restored {n++}){ext}");
        return candidate;
    }

    private static void CleanupEntryDir(string id)
    {
        try
        {
            var dir = Path.Combine(GetRoot(), id);
            if (Directory.Exists(dir) && !Directory.EnumerateFileSystemEntries(dir).Any())
                Directory.Delete(dir);
        }
        catch { /* best effort */ }
    }

    private static void MovePath(string source, string dest)
    {
        if (Directory.Exists(source))
        {
            try { Directory.Move(source, dest); }
            catch (IOException) { CopyDirectory(source, dest); Directory.Delete(source, recursive: true); }
        }
        else
        {
            try { File.Move(source, dest); }
            catch (IOException) { File.Copy(source, dest); File.Delete(source); }
        }
    }

    private static void CopyDirectory(string source, string dest)
    {
        Directory.CreateDirectory(dest);
        foreach (var file in Directory.GetFiles(source))
            File.Copy(file, Path.Combine(dest, Path.GetFileName(file)));
        foreach (var dir in Directory.GetDirectories(source))
            CopyDirectory(dir, Path.Combine(dest, Path.GetFileName(dir)));
    }

    private static void EnsureLoadedLocked()
    {
        var root = GetRoot();
        if (_cache is not null && string.Equals(_cachedRoot, root, StringComparison.OrdinalIgnoreCase)) return;
        _cachedRoot = root;
        _cache = new Dictionary<string, MutableEntry>(StringComparer.Ordinal);
        try
        {
            if (!File.Exists(ManifestPath)) return;
            var loaded = JsonSerializer.Deserialize<Dictionary<string, MutableEntry>>(File.ReadAllText(ManifestPath), JsonOptions);
            if (loaded is null) return;
            foreach (var kv in loaded)
            {
                if (!string.IsNullOrWhiteSpace(kv.Key) && kv.Value is not null)
                    _cache[kv.Key] = kv.Value;
            }
        }
        catch { _cache = new Dictionary<string, MutableEntry>(StringComparer.Ordinal); }
    }

    private static void SaveLocked()
    {
        Directory.CreateDirectory(GetRoot());
        var tmp = ManifestPath + ".tmp";
        File.WriteAllText(tmp, JsonSerializer.Serialize(_cache, JsonOptions));
        File.Move(tmp, ManifestPath, overwrite: true);
    }
}
