using System.Text.Json;

namespace Templnote.App.Views;

/// <summary>
/// Lightweight cache of document preview snippets and timestamps for the Home view.
/// Keyed by full file path and invalidated when LastWriteTimeUtc changes.
/// </summary>
internal sealed class HomePreviewCache
{
    private readonly Dictionary<string, (DateTime CheckedUtc, DateTime LastWriteUtc, string Snippet)> _cache =
        new(StringComparer.OrdinalIgnoreCase);

    private (DateTime LastWriteUtc, string Snippet) GetOrRefresh(string path)
    {
        if (string.IsNullOrEmpty(path))
            return (DateTime.MinValue, string.Empty);

        var now = DateTime.UtcNow;
        if (_cache.TryGetValue(path, out var entry) && (now - entry.CheckedUtc).TotalMilliseconds < 1000)
            return (entry.LastWriteUtc, entry.Snippet);

        if (!File.Exists(path))
        {
            _cache.Remove(path);
            return (DateTime.MinValue, string.Empty);
        }

        var lastWrite = File.GetLastWriteTimeUtc(path);
        if (entry.LastWriteUtc == lastWrite && entry.CheckedUtc != default)
        {
            _cache[path] = (now, lastWrite, entry.Snippet);
            return (lastWrite, entry.Snippet);
        }

        var snippet = ExtractSnippet(path);
        if (_cache.Count >= 256)
            _cache.Clear();
        _cache[path] = (now, lastWrite, snippet);
        return (lastWrite, snippet);
    }

    public string GetSnippet(string path) => GetOrRefresh(path).Snippet;

    public DateTime GetLastWriteUtc(string path) => GetOrRefresh(path).LastWriteUtc;

    public static string FormatRelativeTime(DateTime lastWriteLocal)
    {
        var span = DateTime.Now - lastWriteLocal;
        if (span.TotalMinutes < 1) return "Just now";
        if (span.TotalMinutes < 60) return $"{(int)span.TotalMinutes}m ago";
        if (span.TotalHours < 24) return $"{(int)span.TotalHours}h ago";
        if (span.TotalDays < 7) return $"{(int)span.TotalDays}d ago";
        return lastWriteLocal.ToString("MMM d");
    }

    private static string ExtractSnippet(string path)
    {
        try
        {
            using var stream = File.OpenRead(path);
            using var doc = JsonDocument.Parse(stream);
            var root = doc.RootElement;

            var parts = new List<string>(4);
            if (root.TryGetProperty("blocks", out var blocks) && blocks.ValueKind == JsonValueKind.Array)
            {
                foreach (var block in blocks.EnumerateArray())
                {
                    if (block.TryGetProperty("text", out var textEl) && textEl.ValueKind == JsonValueKind.String)
                    {
                        var text = textEl.GetString()?.Trim();
                        if (!string.IsNullOrEmpty(text))
                        {
                            parts.Add(text);
                            if (parts.Count >= 4) break;
                        }
                    }
                }
            }

            if (parts.Count > 0)
            {
                var joined = string.Join(" ", parts);
                return joined.Length > 220 ? joined[..220] + "…" : joined;
            }
        }
        catch
        {
            // Fall back to plain text if file is not JSON
            try
            {
                var raw = File.ReadLines(path).Take(6).Select(l => l.Trim()).Where(l => l.Length > 0);
                var joined = string.Join(" ", raw);
                return joined.Length > 220 ? joined[..220] + "…" : joined;
            }
            catch { }
        }

        return string.Empty;
    }
}
