using System.Text.Json.Nodes;

namespace Templnote.Engine;

public sealed class Block
{
    public string Id { get; set; } = string.Empty;
    public string ParentId { get; set; } = string.Empty;
    public BlockType Type { get; set; } = BlockType.Paragraph;
    public string Text { get; set; } = string.Empty;
    public int HeadingLevel { get; set; }
    public Dictionary<string, object?> Metadata { get; set; } = new(StringComparer.Ordinal);

    /// <summary>Block-level text color metadata key (value is a color name; absent = default).</summary>
    public const string TextColorMetadataKey = "textColor";

    /// <summary>Block-level highlight/background color metadata key (value is a color name; absent = none).</summary>
    public const string HighlightColorMetadataKey = "highlightColor";

    /// <summary>Inline attribute spans (color/highlight/link/…) over <see cref="Text"/>,
    /// backed by the <c>spans</c> metadata key so persistence, CRDT field sync and
    /// JSON round-trips carry them without a schema change.</summary>
    public IReadOnlyList<BlockSpan> Spans
        => Metadata.TryGetValue(BlockSpan.MetadataKey, out var stored)
            ? BlockSpanOps.Parse(stored)
            : Array.Empty<BlockSpan>();

    public void SetSpans(IEnumerable<BlockSpan> spans)
    {
        var normalized = BlockSpanOps.Normalize(spans, Text.Length);
        if (normalized.Count == 0) Metadata.Remove(BlockSpan.MetadataKey);
        else Metadata[BlockSpan.MetadataKey] = BlockSpanOps.ToVariant(normalized);
    }

    /// <summary>Removes legacy per-word color/highlight spans (colors are block-level now).</summary>
    public void StripPerWordColorSpans()
    {
        if (!Metadata.ContainsKey(BlockSpan.MetadataKey)) return;
        var before = Spans;
        var kept = before.Where(s => s.Kind is not (BlockSpan.Color or BlockSpan.Highlight)).ToList();
        if (kept.Count == before.Count) return;
        SetSpans(kept);
    }

    /// <summary>
    /// Remaps spans after the block text changed from <paramref name="oldText"/> to
    /// <paramref name="newText"/> using common prefix/suffix anchoring: positions in
    /// the untouched prefix/suffix shift by the length delta, positions inside the
    /// changed region collapse to its start. Returns true when spans changed.
    /// </summary>
    public bool AdjustSpansForTextChange(string oldText, string newText)
    {
        var before = Spans;
        if (before.Count == 0 || oldText == newText) return false;
        var normalized = BlockSpanOps.Remap(before, oldText, newText);
        if (normalized.SequenceEqual(before)) return false;
        SetSpansKeepingTextLength(normalized, newText.Length);
        return true;
    }

    private void SetSpansKeepingTextLength(List<BlockSpan> normalized, int textLength)
    {
        // SetSpans clamps against this.Text; during a text change the caller may
        // not have assigned the new text yet, so write the variant directly.
        if (normalized.Count == 0) Metadata.Remove(BlockSpan.MetadataKey);
        else Metadata[BlockSpan.MetadataKey] = BlockSpanOps.ToVariant(
            BlockSpanOps.Normalize(normalized, textLength));
    }

    public Block Clone()
    {
        var copy = new Block
        {
            Id = Id,
            ParentId = ParentId,
            Type = Type,
            Text = Text,
            HeadingLevel = HeadingLevel,
            Metadata = CloneDictionary(Metadata)
        };
        return copy;
    }

    private static Dictionary<string, object?> CloneDictionary(Dictionary<string, object?> source)
    {
        var copy = new Dictionary<string, object?>(source.Count, StringComparer.Ordinal);
        foreach (var pair in source)
            copy[pair.Key] = CloneValue(pair.Value);
        return copy;
    }

    private static object? CloneValue(object? value) => value switch
    {
        Dictionary<string, object?> dict => CloneDictionary(dict),
        List<object?> list => list.Select(CloneValue).ToList(),
        JsonNode node => node.DeepClone(),
        _ => value
    };

    public static Block Create(BlockType type = BlockType.Paragraph, string text = "")
    {
        var block = new Block
        {
            Id = Guid.NewGuid().ToString("D"),
            Type = type,
            Text = text
        };
        if (type == BlockType.Heading) block.HeadingLevel = 1;
        block.Metadata = MetadataFor(type);
        return block;
    }

    /// <summary>Fresh default metadata for a newly created block type.</summary>
    public static Dictionary<string, object?> MetadataFor(BlockType type) => type switch
    {
        BlockType.Table => new Dictionary<string, object?> { ["table"] = NewTableMetadata() },
        BlockType.Columns => new Dictionary<string, object?> { ["columns"] = 2 },
        BlockType.Toggle => new Dictionary<string, object?> { ["collapsed"] = false },
        BlockType.GridView => new Dictionary<string, object?> { ["gridId"] = string.Empty, ["viewId"] = string.Empty },
        _ => new Dictionary<string, object?>(StringComparer.Ordinal)
    };

    private static Dictionary<string, object?> NewTableMetadata()
    {
        var columns = new List<object?>
        {
            new Dictionary<string, object?> { ["id"] = "c1", ["width"] = 160 },
            new Dictionary<string, object?> { ["id"] = "c2", ["width"] = 160 },
            new Dictionary<string, object?> { ["id"] = "c3", ["width"] = 160 }
        };
        var rows = new List<object?>();
        for (var row = 1; row <= 3; ++row)
        {
            var id = "r" + row;
            var cells = new Dictionary<string, object?>
            {
                ["c1"] = string.Empty, ["c2"] = string.Empty, ["c3"] = string.Empty
            };
            rows.Add(new Dictionary<string, object?> { ["id"] = id, ["cells"] = cells });
        }
        return new Dictionary<string, object?>
        {
            ["columns"] = columns,
            ["rows"] = rows
        };
    }

    public JsonObject ToJson()
    {
        var obj = new JsonObject
        {
            ["id"] = Id,
            ["parentId"] = ParentId,
            ["type"] = BlockTypes.Name(Type),
            // CR is a WinUI keyboard artifact, never part of a block's text.
            ["text"] = Text.Contains('\r') ? Text.Replace("\r", string.Empty, StringComparison.Ordinal) : Text,
            ["headingLevel"] = HeadingLevel
        };
        if (Metadata.Count > 0) obj["metadata"] = Json.FromVariant(Metadata)?.DeepClone();
        return obj;
    }

    public static Block? FromJson(JsonObject? json)
    {
        if (json is null) return null;
        var id = Json.Str(Json.Get(json, "id"));
        if (id.Length == 0) return null;
        var typeName = Json.Str(Json.Get(json, "type"));
        var type = BlockTypes.FromName(typeName);
        // Unknown types deliberately degrade to a paragraph, but keep the
        // original name so the information survives a save/load round trip.
        var unknownType = typeName.Length > 0 &&
            !string.Equals(typeName, BlockTypes.Name(type), StringComparison.Ordinal);
        var block = new Block { Id = id, Type = type };
        block.ParentId = Json.Str(Json.Get(json, "parentId"));
        block.Text = Json.Str(Json.Get(json, "text"));
        if (type == BlockType.Heading)
        {
            var level = Json.Int(Json.Get(json, "headingLevel"), 1);
            block.HeadingLevel = level >= 1 && level <= 6 ? level : 1;
        }
        else block.HeadingLevel = 0;

        var metadata = Json.Get(json, "metadata") as JsonObject;
        if (metadata is not null) block.Metadata = Json.ToVariantMap(metadata);
        block.StripPerWordColorSpans();
        if (unknownType) block.Metadata["originalType"] = typeName;
        return block;
    }
}
