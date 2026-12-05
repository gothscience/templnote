namespace Templnote.Engine;

/// <summary>
/// One inline formatting span over a half-open UTF-16 range of a block's
/// <see cref="Block.Text"/>. Spans are the proper attribute layer for
/// color/highlight/link formatting (the legacy bold/italic/etc. formats
/// remain markdown syntax inside the text and coexist with spans).
/// Persisted as the <c>spans</c> metadata key so the existing CRDT field
/// versioning, JSON round-trip and op sync carry them with no schema change.
/// </summary>
public sealed record BlockSpan(string Kind, string Value, int Start, int End)
{
    public const string MetadataKey = "spans";

    public const string Bold = "bold";
    public const string Italic = "italic";
    public const string Underline = "underline";
    public const string Strike = "strike";
    public const string Code = "code";
    public const string Subscript = "subscript";
    public const string Superscript = "superscript";
    public const string Highlight = "highlight";
    public const string Color = "color";
    public const string Link = "link";

    private static readonly HashSet<string> KnownKinds = new(StringComparer.Ordinal)
    {
        Bold, Italic, Underline, Strike, Code, Subscript, Superscript, Highlight, Color, Link
    };

    private static readonly HashSet<string> KnownColors = new(StringComparer.Ordinal)
    {
        "gray", "brown", "orange", "yellow", "green", "blue", "purple", "pink", "red"
    };

    public static bool IsKnownKind(string? kind) => kind is not null && KnownKinds.Contains(kind);

    public static bool IsKnownColor(string? color) => color is not null && KnownColors.Contains(color);

    public static IReadOnlyCollection<string> Colors => KnownColors;

    /// <summary>Kinds whose identity includes the value (a range has one color,
    /// one link target, or one highlight color; empty highlight value = default).</summary>
    public bool SameIdentity(BlockSpan other)
        => string.Equals(Kind, other.Kind, StringComparison.Ordinal)
           && (Kind is not (Color or Link or Highlight) || string.Equals(Value, other.Value, StringComparison.Ordinal));
}

public static class BlockSpanOps
{
    /// <summary>Parses a stored <c>spans</c> variant value (list of maps) tolerantly.</summary>
    public static List<BlockSpan> Parse(object? value)
    {
        var result = new List<BlockSpan>();
        switch (value)
        {
            case null:
                break;
            case System.Collections.IEnumerable items when value is not string:
                foreach (var item in items)
                {
                    var span = ParseOne(item);
                    if (span is not null) result.Add(span);
                }
                break;
            default:
            {
                var single = ParseOne(value);
                if (single is not null) result.Add(single);
                break;
            }
        }
        return result;
    }

    private static BlockSpan? ParseOne(object? item)
    {
        // Variant maps from Json.ToVariant are Dictionary<string, object?>.
        Dictionary<string, object?>? map = item switch
        {
            Dictionary<string, object?> dict => dict,
            System.Text.Json.Nodes.JsonObject obj => Json.ToVariantMap(obj),
            _ => null
        };
        if (map is null) return null;
        var kind = map.TryGetValue("k", out var k) ? k as string : null;
        if (string.IsNullOrEmpty(kind)) return null;
        var val = map.TryGetValue("v", out var v) ? v?.ToString() ?? string.Empty : string.Empty;
        var start = AsInt(map.TryGetValue("s", out var s) ? s : null);
        var end = AsInt(map.TryGetValue("e", out var e) ? e : null);
        if (start is null || end is null || end.Value <= start.Value) return null;
        return new BlockSpan(kind, val, start.Value, end.Value);
    }

    private static int? AsInt(object? value) => value switch
    {
        int i => i,
        long l => l is >= int.MinValue and <= int.MaxValue ? (int)l : null,
        double d => double.IsFinite(d) ? (int)Math.Round(d) : null,
        float f => float.IsFinite(f) ? (int)Math.Round(f) : null,
        string s when int.TryParse(s, out var parsed) => parsed,
        System.Text.Json.Nodes.JsonValue jv when jv.TryGetValue<int>(out var ji) => ji,
        System.Text.Json.Nodes.JsonValue jv2 when jv2.TryGetValue<long>(out var jl) => jl is >= int.MinValue and <= int.MaxValue ? (int)jl : null,
        _ => null
    };

    /// <summary>Serializes spans to the variant shape stored under the spans metadata key.</summary>
    public static object? ToVariant(IReadOnlyList<BlockSpan> spans)
    {
        if (spans.Count == 0) return null;
        var list = new List<object?>(spans.Count);
        foreach (var span in spans)
        {
            list.Add(new Dictionary<string, object?>(StringComparer.Ordinal)
            {
                ["k"] = span.Kind,
                ["v"] = span.Value,
                ["s"] = span.Start,
                ["e"] = span.End
            });
        }
        return list;
    }

    /// <summary>
    /// Clamps spans to the text, drops empties, sorts, and merges spans with
    /// the same kind+value that overlap or touch.
    /// </summary>
    public static List<BlockSpan> Normalize(IEnumerable<BlockSpan> spans, int textLength)
    {
        var clamped = new List<BlockSpan>();
        foreach (var span in spans)
        {
            if (span is null || string.IsNullOrEmpty(span.Kind)) continue;
            var start = Math.Clamp(span.Start, 0, textLength);
            var end = Math.Clamp(span.End, 0, textLength);
            if (end <= start) continue;
            clamped.Add(new BlockSpan(span.Kind, span.Value ?? string.Empty, start, end));
        }
        clamped.Sort(static (a, b) =>
        {
            var c = a.Start.CompareTo(b.Start);
            if (c != 0) return c;
            c = b.End.CompareTo(a.End);
            if (c != 0) return c;
            c = string.CompareOrdinal(a.Kind, b.Kind);
            return c != 0 ? c : string.CompareOrdinal(a.Value, b.Value);
        });

        // Merge within each (kind, value) group independently: interleaving
        // kinds (color/highlight/color) must not block same-kind merging.
        var merged = new List<BlockSpan>(clamped.Count);
        foreach (var group in clamped.GroupBy(s => (s.Kind, s.Value)))
        {
            BlockSpan? current = null;
            foreach (var span in group.OrderBy(s => s.Start).ThenByDescending(s => s.End))
            {
                if (current is not null && span.Start <= current.End)
                {
                    if (span.End > current.End) current = current with { End = span.End };
                    continue;
                }
                if (current is not null) merged.Add(current);
                current = span;
            }
            if (current is not null) merged.Add(current);
        }
        merged.Sort(static (a, b) =>
        {
            var c = a.Start.CompareTo(b.Start);
            if (c != 0) return c;
            c = b.End.CompareTo(a.End);
            if (c != 0) return c;
            c = string.CompareOrdinal(a.Kind, b.Kind);
            return c != 0 ? c : string.CompareOrdinal(a.Value, b.Value);
        });
        return merged;
    }

    /// <summary>
    /// Toggles [start,end) for (kind,value): if a same-identity span already
    /// covers the range, that portion is removed; otherwise same-kind spans
    /// are subtracted over the range and a new span is added (so a new color
    /// or link wins over the overlap).
    /// </summary>
    public static List<BlockSpan> Toggle(
        IReadOnlyList<BlockSpan> spans, string kind, string value, int start, int end, int textLength)
    {
        value ??= string.Empty;
        var probe = new BlockSpan(kind, value, start, end);
        var fullyCovered = spans.Any(s => s.SameIdentity(probe) && s.Start <= start && s.End >= end);

        var result = new List<BlockSpan>(spans.Count + 1);
        foreach (var span in spans)
        {
            var sameKind = string.Equals(span.Kind, kind, StringComparison.Ordinal);
            var sameIdentity = span.SameIdentity(probe);
            if (fullyCovered)
            {
                if (sameIdentity)
                {
                    if (span.Start < start) result.Add(span with { End = start });
                    if (span.End > end) result.Add(span with { Start = end });
                }
                else result.Add(span);
            }
            else if (sameKind)
            {
                if (span.Start < start) result.Add(span with { End = Math.Min(span.End, start) });
                if (span.End > end) result.Add(span with { Start = Math.Max(span.Start, end) });
            }
            else result.Add(span);
        }
        if (!fullyCovered) result.Add(probe);
        return Normalize(result, textLength);
    }

    /// <summary>
    /// Remaps spans after a text change using common prefix/suffix anchoring:
    /// positions in the untouched prefix/suffix shift by the length delta,
    /// positions inside the changed region collapse to its start.
    /// </summary>
    public static List<BlockSpan> Remap(IReadOnlyList<BlockSpan> spans, string oldText, string newText)
    {
        if (spans.Count == 0 || oldText == newText) return spans.ToList();

        var prefix = 0;
        var maxPrefix = Math.Min(oldText.Length, newText.Length);
        while (prefix < maxPrefix && oldText[prefix] == newText[prefix]) ++prefix;
        var suffix = 0;
        var maxSuffix = Math.Min(oldText.Length - prefix, newText.Length - prefix);
        while (suffix < maxSuffix
               && oldText[oldText.Length - 1 - suffix] == newText[newText.Length - 1 - suffix])
            ++suffix;

        var oldMidEnd = oldText.Length - suffix;
        var delta = newText.Length - oldText.Length;
        int Map(int x)
        {
            if (x <= prefix) return x;
            if (x >= oldMidEnd) return x + delta;
            return prefix;
        }

        return Normalize(
            spans.Select(s => s with { Start = Map(s.Start), End = Map(s.End) }),
            newText.Length);
    }

    /// <summary>Returns spans with [start,end) carved out (used by clear-format).</summary>
    public static List<BlockSpan> Subtract(
        IReadOnlyList<BlockSpan> spans, int start, int end, int textLength)
    {
        if (end <= start) return Normalize(spans, textLength);
        var result = new List<BlockSpan>(spans.Count);
        foreach (var span in spans)
        {
            if (span.End <= start || span.Start >= end) { result.Add(span); continue; }
            if (span.Start < start) result.Add(span with { End = start });
            if (span.End > end) result.Add(span with { Start = end });
        }
        return Normalize(result, textLength);
    }
}
