using System.Text.Json;

namespace Templnote.App.Gpu;

public sealed record FluentEmojiEntry(
    string Glyph,
    string Name,
    string Category,
    string[] Keywords,
    string FileName)
{
    public string FullPath { get; } = Path.Combine(FluentEmojiCatalog.EmojiDirectory, FileName);
}

/// <summary>
/// Loads the packaged Fluent UI Emoji 3D catalog (Assets/emojis/index.json) once
/// and provides O(1) glyph lookup and zero-allocation category/keyword search.
/// </summary>
public static class FluentEmojiCatalog
{
    public static readonly string EmojiDirectory = Path.Combine(AppContext.BaseDirectory, "Assets", "emojis");

    public static readonly string[] Categories =
    [
        "All",
        "Smileys & Emotion",
        "People & Body",
        "Animals & Nature",
        "Food & Drink",
        "Travel & Places",
        "Activities",
        "Objects",
        "Symbols",
        "Flags"
    ];

    private static readonly object Sync = new();
    private static List<FluentEmojiEntry>? _all;
    private static Dictionary<string, FluentEmojiEntry>? _byGlyph;
    private static Dictionary<string, FluentEmojiEntry>? _byNormalizedGlyph;

    public static IReadOnlyList<FluentEmojiEntry> All
    {
        get
        {
            EnsureLoaded();
            return _all!;
        }
    }

    public static bool TryGetByGlyph(string? glyph, out FluentEmojiEntry? entry)
    {
        entry = null;
        if (string.IsNullOrWhiteSpace(glyph)) return false;
        EnsureLoaded();
        if (_byGlyph!.TryGetValue(glyph, out entry)) return true;
        var norm = NormalizeGlyph(glyph);
        return norm.Length > 0 && _byNormalizedGlyph!.TryGetValue(norm, out entry);
    }

    public static void Filter(string? query, string? category, List<FluentEmojiEntry> destination)
    {
        EnsureLoaded();
        destination.Clear();
        bool hasCategory = !string.IsNullOrWhiteSpace(category) && !string.Equals(category, "All", StringComparison.OrdinalIgnoreCase);
        bool hasQuery = !string.IsNullOrWhiteSpace(query);
        string q = hasQuery ? query!.Trim() : string.Empty;

        var list = _all!;
        for (int i = 0; i < list.Count; i++)
        {
            var item = list[i];
            if (hasCategory && !string.Equals(item.Category, category, StringComparison.OrdinalIgnoreCase))
                continue;
            if (hasQuery && !MatchesQuery(item, q))
                continue;
            destination.Add(item);
        }
    }

    private static bool MatchesQuery(FluentEmojiEntry item, string query)
    {
        if (item.Name.Contains(query, StringComparison.OrdinalIgnoreCase)) return true;
        if (item.Glyph.Contains(query, StringComparison.Ordinal)) return true;
        for (int i = 0; i < item.Keywords.Length; i++)
        {
            if (item.Keywords[i].Contains(query, StringComparison.OrdinalIgnoreCase))
                return true;
        }
        return false;
    }

    private static string NormalizeGlyph(string glyph)
    {
        if (!glyph.Contains('\uFE0F') && !glyph.Contains('\uFE0E'))
            return glyph.Trim();
        return glyph.Replace("\uFE0F", string.Empty, StringComparison.Ordinal)
                    .Replace("\uFE0E", string.Empty, StringComparison.Ordinal)
                    .Trim();
    }

    private static void EnsureLoaded()
    {
        if (_all is not null) return;
        lock (Sync)
        {
            if (_all is not null) return;
            var all = new List<FluentEmojiEntry>(1650);
            var byGlyph = new Dictionary<string, FluentEmojiEntry>(1650, StringComparer.Ordinal);
            var byNorm = new Dictionary<string, FluentEmojiEntry>(1650, StringComparer.Ordinal);

            var indexPath = Path.Combine(EmojiDirectory, "index.json");
            if (File.Exists(indexPath))
            {
                using var stream = File.OpenRead(indexPath);
                using var doc = JsonDocument.Parse(stream);
                if (doc.RootElement.ValueKind == JsonValueKind.Array)
                {
                    foreach (var el in doc.RootElement.EnumerateArray())
                    {
                        var glyph = el.TryGetProperty("g", out var gProp) ? gProp.GetString() ?? "" : "";
                        var name = el.TryGetProperty("n", out var nProp) ? nProp.GetString() ?? "" : "";
                        var cat = el.TryGetProperty("c", out var cProp) ? cProp.GetString() ?? "" : "";
                        var file = el.TryGetProperty("f", out var fProp) ? fProp.GetString() ?? "" : "";
                        if (string.IsNullOrEmpty(glyph) || string.IsNullOrEmpty(file) ||
                            Path.IsPathRooted(file) || file.Contains("..", StringComparison.Ordinal))
                            continue;

                        string[] keywords = Array.Empty<string>();
                        if (el.TryGetProperty("k", out var kProp) && kProp.ValueKind == JsonValueKind.Array)
                        {
                            var kList = new List<string>(kProp.GetArrayLength());
                            foreach (var k in kProp.EnumerateArray())
                            {
                                var ks = k.GetString();
                                if (!string.IsNullOrWhiteSpace(ks)) kList.Add(ks);
                            }
                            keywords = kList.ToArray();
                        }

                        var entry = new FluentEmojiEntry(glyph, name, cat, keywords, file);
                        all.Add(entry);
                        byGlyph.TryAdd(glyph, entry);
                        var norm = NormalizeGlyph(glyph);
                        if (norm.Length > 0) byNorm.TryAdd(norm, entry);
                    }
                }
            }

            _byGlyph = byGlyph;
            _byNormalizedGlyph = byNorm;
            _all = all;
        }
    }
}
