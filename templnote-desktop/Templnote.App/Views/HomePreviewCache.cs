using System.Text.Json;
using Templnote.App.ViewModels;
using Templnote.Core;
using Templnote.Engine;

namespace Templnote.App.Views;

internal readonly record struct DocumentPreviewBlock(string Type, string Text, InlineTextModel Inline, bool Checked, int OrderNumber);

internal sealed record DocumentPreviewInfo(
    DateTime LastWriteUtc,
    string? PageIcon,
    string? CoverUrl,
    float CoverOffsetY,
    IReadOnlyList<string> Tags,
    IReadOnlyList<DocumentPreviewBlock> Blocks,
    string Snippet)
{
    public static readonly DocumentPreviewInfo Empty = new(
        DateTime.MinValue, null, null, 0.5f,
        Array.Empty<string>(), Array.Empty<DocumentPreviewBlock>(), string.Empty);
}

/// <summary>
/// Lightweight cache of document metadata (page icon, cover, tags) and structured
/// preview blocks for the Explorer and Home view document cards.
/// Keyed by full file path and invalidated when LastWriteTimeUtc changes.
/// </summary>
internal sealed class HomePreviewCache
{
    private readonly Dictionary<string, (DateTime CheckedUtc, DocumentPreviewInfo Info)> _cache =
        new(StringComparer.OrdinalIgnoreCase);
    private readonly HashSet<string> _pending = new(StringComparer.OrdinalIgnoreCase);
    private readonly object _gate = new();

    public DocumentPreviewInfo GetPreview(string path)
    {
        if (string.IsNullOrEmpty(path))
            return DocumentPreviewInfo.Empty;

        var now = DateTime.UtcNow;
        (DateTime CheckedUtc, DocumentPreviewInfo Info) entry;
        lock (_gate)
            if (_cache.TryGetValue(path, out entry) && (now - entry.CheckedUtc).TotalMilliseconds < 1000)
                return entry.Info;

        if (!File.Exists(path))
        {
            lock (_gate) _cache.Remove(path);
            return DocumentPreviewInfo.Empty;
        }

        DateTime lastWrite;
        try { lastWrite = File.GetLastWriteTimeUtc(path); }
        catch { return DocumentPreviewInfo.Empty; }
        lock (_gate)
        {
            if (_cache.TryGetValue(path, out entry) && entry.Info.LastWriteUtc == lastWrite && entry.CheckedUtc != default)
            {
                _cache[path] = (now, entry.Info);
                return entry.Info;
            }
            if (!_pending.Add(path))
                return entry.Info is not null ? entry.Info : DocumentPreviewInfo.Empty;
        }

        _ = Task.Run(() =>
        {
            var info = ExtractPreview(path, lastWrite);
            lock (_gate)
            {
                _pending.Remove(path);
                if (_cache.Count >= 256) EvictOldest(64);
                _cache[path] = (DateTime.UtcNow, info);
            }
            Program.Motion.RequestFrame();
        });
        lock (_gate)
            return _cache.TryGetValue(path, out entry) ? entry.Info : DocumentPreviewInfo.Empty;
    }

    private void EvictOldest(int count)
    {
        foreach (var kv in _cache.OrderBy(k => k.Value.CheckedUtc).Take(count).ToList())
            _cache.Remove(kv.Key);
    }

    public string GetSnippet(string path) => GetPreview(path).Snippet;

    public DateTime GetLastWriteUtc(string path) => GetPreview(path).LastWriteUtc;

    public static string FormatRelativeTime(DateTime lastWriteLocal)
    {
        var span = DateTime.Now - lastWriteLocal;
        if (span.TotalMinutes < 1) return "Just now";
        if (span.TotalMinutes < 60) return $"{(int)span.TotalMinutes}m ago";
        if (span.TotalHours < 24) return $"{(int)span.TotalHours}h ago";
        if (span.TotalDays < 7) return $"{(int)span.TotalDays}d ago";
        return lastWriteLocal.ToString("MMM d");
    }

    private static DocumentPreviewInfo ExtractPreview(string path, DateTime lastWriteUtc)
    {
        try
        {
            if (new FileInfo(path).Length > 16 * 1024 * 1024)
                return new DocumentPreviewInfo(
                    lastWriteUtc, null, null, 0.5f,
                    Array.Empty<string>(), Array.Empty<DocumentPreviewBlock>(), string.Empty);
            using var stream = File.OpenRead(path);
            using var doc = JsonDocument.Parse(stream);
            var root = doc.RootElement;

            string? pageIcon = null;
            if (root.TryGetProperty("pageIcon", out var iconEl) && iconEl.ValueKind == JsonValueKind.String)
            {
                var s = iconEl.GetString()?.Trim();
                if (!string.IsNullOrEmpty(s)) pageIcon = s;
            }

            string? coverUrl = null;
            if (root.TryGetProperty("coverUrl", out var coverEl) && coverEl.ValueKind == JsonValueKind.String)
            {
                var rawCover = coverEl.GetString()?.Trim();
                if (!string.IsNullOrEmpty(rawCover))
                    coverUrl = MediaAssetHelper.ResolveAssetPath(rawCover, path);
            }

            float coverOffsetY = 0.5f;
            if (root.TryGetProperty("coverOffsetY", out var offEl) && offEl.ValueKind == JsonValueKind.Number)
                coverOffsetY = Math.Clamp((float)offEl.GetDouble(), 0f, 1f);

            var tags = new List<string>();
            var seenTags = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            if (root.TryGetProperty("properties", out var propsEl) && propsEl.ValueKind == JsonValueKind.Object)
            {
                foreach (var prop in propsEl.EnumerateObject())
                {
                    if (string.Equals(prop.Name, "Tag", StringComparison.OrdinalIgnoreCase) && prop.Value.ValueKind == JsonValueKind.String)
                    {
                        var val = prop.Value.GetString()?.Trim();
                        if (!string.IsNullOrEmpty(val) && seenTags.Add(val)) tags.Add(val);
                    }
                    else if (prop.Name.StartsWith("tag:", StringComparison.OrdinalIgnoreCase))
                    {
                        var tagName = prop.Name[4..].Trim();
                        if (!string.IsNullOrEmpty(tagName) && seenTags.Add(tagName)) tags.Add(tagName);
                    }
                }
            }

            var previewBlocks = new List<DocumentPreviewBlock>(6);
            var snippetParts = new List<string>(4);
            int numberedOrder = 0;

            if (root.TryGetProperty("blocks", out var blocksEl) && blocksEl.ValueKind == JsonValueKind.Array)
            {
                foreach (var block in blocksEl.EnumerateArray())
                {
                    string type = "paragraph";
                    if (block.TryGetProperty("type", out var typeEl))
                    {
                        if (typeEl.ValueKind == JsonValueKind.String)
                            type = (typeEl.GetString() ?? "paragraph").ToLowerInvariant();
                        else if (typeEl.ValueKind == JsonValueKind.Number && typeEl.TryGetInt32(out int tInt) && BlockTypes.IsValid(tInt))
                            type = BlockTypes.Name((BlockType)tInt);
                    }

                    bool isChecked = block.TryGetProperty("checked", out var chkEl) && chkEl.ValueKind == JsonValueKind.True;
                    string text = block.TryGetProperty("text", out var textEl) && textEl.ValueKind == JsonValueKind.String
                        ? (textEl.GetString()?.Trim() ?? string.Empty)
                        : string.Empty;

                    if (type == "numberedList") numberedOrder++;
                    else numberedOrder = 0;

                    if (string.IsNullOrEmpty(text) && type != "divider")
                        continue;

                    if (previewBlocks.Count < 6)
                        previewBlocks.Add(new DocumentPreviewBlock(type, text, InlineTextModel.Parse(text, Array.Empty<int>()), isChecked, numberedOrder));

                    if (!string.IsNullOrEmpty(text) && snippetParts.Count < 4)
                        snippetParts.Add(text);

                    if (previewBlocks.Count >= 6 && snippetParts.Count >= 4)
                        break;
                }
            }

            string snippet = string.Empty;
            if (snippetParts.Count > 0)
            {
                var joined = string.Join(" ", snippetParts);
                snippet = joined.Length > 220 ? joined[..220] + "…" : joined;
            }

            return new DocumentPreviewInfo(
                lastWriteUtc,
                pageIcon,
                coverUrl,
                coverOffsetY,
                tags.Count > 0 ? tags : Array.Empty<string>(),
                previewBlocks.Count > 0 ? previewBlocks : Array.Empty<DocumentPreviewBlock>(),
                snippet);
        }
        catch
        {
            // Fall back to plain text if file is not JSON
        }

        try
        {
            using var reader = new StreamReader(path);
            var buf = new char[240];
            var read = reader.ReadBlock(buf, 0, buf.Length);
            if (read > 0)
            {
                var text = new string(buf, 0, read).Replace('\r', ' ').Replace('\n', ' ').Trim();
                var truncated = text.Length > 220 ? text[..220] + "…" : text;
                var blocks = string.IsNullOrEmpty(truncated)
                    ? Array.Empty<DocumentPreviewBlock>()
                    : new[] { new DocumentPreviewBlock("paragraph", truncated, InlineTextModel.Parse(truncated, Array.Empty<int>()), false, 0) };
                return new DocumentPreviewInfo(lastWriteUtc, null, null, 0.5f, Array.Empty<string>(), blocks, truncated);
            }
        }
        catch
        {
            // Ignore transient file read errors
        }

        return DocumentPreviewInfo.Empty with { LastWriteUtc = lastWriteUtc };
    }
}
