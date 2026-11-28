using System.Text.Json.Nodes;

namespace Templnote.Engine;

public sealed class Selection
{
    public string BlockId { get; set; } = string.Empty;
    public int Anchor { get; set; }
    public int Head { get; set; }

    public int Start => Math.Min(Anchor, Head);
    public int End => Math.Max(Anchor, Head);
    public bool Collapsed => Anchor == Head;
    public bool Empty => BlockId.Length == 0;

    public JsonObject ToJson() => new()
    {
        ["blockId"] = BlockId,
        ["anchor"] = Anchor,
        ["head"] = Head
    };

    public static Selection FromJson(JsonObject? json)
    {
        var selection = new Selection();
        if (json is null) return selection;
        selection.BlockId = Json.Str(Json.Get(json, "blockId"));
        selection.Anchor = Json.Int(Json.Get(json, "anchor"));
        selection.Head = Json.Int(Json.Get(json, "head"));
        return selection;
    }

    public Selection Clone() => new() { BlockId = BlockId, Anchor = Anchor, Head = Head };

    public bool SameAs(Selection other)
        => BlockId == other.BlockId && Anchor == other.Anchor && Head == other.Head;
}

