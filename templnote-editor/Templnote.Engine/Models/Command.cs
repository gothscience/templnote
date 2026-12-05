using System.Text.Json.Nodes;

namespace Templnote.Engine;

public sealed class Command
{
    public enum CommandType : byte
    {
        InsertText, DeleteRange, ReplaceRange, ToggleFormat, SetBlockType,
        SetAlignment, SetMetadata, SplitBlock, MergeWithPrevious, InsertBlock,
        RemoveBlock, MoveBlock, SetText, SetChecked, SetCalloutType,
        SetCodeLanguage, SetImageSource, SetImageWidthRatio, ApplyJson,
        MoveBlockToParent, ToggleSpan, SetSpans
    }

    public CommandType Type { get; set; } = CommandType.ReplaceRange;
    public string BlockId { get; set; } = string.Empty;
    public string AfterId { get; set; } = string.Empty;
    public int Position { get; set; } = -1;
    public int Start { get; set; } = -1;
    public int End { get; set; } = -1;
    public string Text { get; set; } = string.Empty;
    public string Format { get; set; } = string.Empty;
    public string Alignment { get; set; } = string.Empty;
    public string CalloutType { get; set; } = string.Empty;
    public string Language { get; set; } = string.Empty;
    public string ImageSource { get; set; } = string.Empty;
    public double ImageWidthRatio { get; set; } = 1.0;
    public int BlockType { get; set; }
    public int HeadingLevel { get; set; }
    public int Destination { get; set; } = -1;
    public bool Checked { get; set; }
    public Dictionary<string, object?> Metadata { get; set; } = new(StringComparer.Ordinal);
    public Actor Actor { get; set; } = new();
    public ulong Lamport { get; set; }

    public static string TypeName(CommandType type) => type switch
    {
        CommandType.InsertText => "insertText",
        CommandType.DeleteRange => "deleteRange",
        CommandType.ReplaceRange => "replaceRange",
        CommandType.ToggleFormat => "toggleFormat",
        CommandType.SetBlockType => "setBlockType",
        CommandType.SetAlignment => "setAlignment",
        CommandType.SetMetadata => "setMetadata",
        CommandType.SplitBlock => "splitBlock",
        CommandType.MergeWithPrevious => "mergeWithPrevious",
        CommandType.InsertBlock => "insertBlock",
        CommandType.RemoveBlock => "removeBlock",
        CommandType.MoveBlock => "moveBlock",
        CommandType.SetText => "setText",
        CommandType.SetChecked => "setChecked",
        CommandType.SetCalloutType => "setCalloutType",
        CommandType.SetCodeLanguage => "setCodeLanguage",
        CommandType.SetImageSource => "setImageSource",
        CommandType.SetImageWidthRatio => "setImageWidthRatio",
        CommandType.ApplyJson => "applyJson",
        CommandType.MoveBlockToParent => "moveBlockToParent",
        CommandType.ToggleSpan => "toggleSpan",
        CommandType.SetSpans => "setSpans",
        _ => "replaceRange"
    };

    public static CommandType TypeFromName(string name, out bool known)
    {
        known = true;
        switch (name)
        {
            case "insertText": return CommandType.InsertText;
            case "deleteRange": return CommandType.DeleteRange;
            case "replaceRange": return CommandType.ReplaceRange;
            case "toggleFormat": return CommandType.ToggleFormat;
            case "setBlockType": return CommandType.SetBlockType;
            case "setAlignment": return CommandType.SetAlignment;
            case "setMetadata": return CommandType.SetMetadata;
            case "splitBlock": return CommandType.SplitBlock;
            case "mergeWithPrevious": return CommandType.MergeWithPrevious;
            case "insertBlock": return CommandType.InsertBlock;
            case "removeBlock": return CommandType.RemoveBlock;
            case "moveBlock": return CommandType.MoveBlock;
            case "setText": return CommandType.SetText;
            case "setChecked": return CommandType.SetChecked;
            case "setCalloutType": return CommandType.SetCalloutType;
            case "setCodeLanguage": return CommandType.SetCodeLanguage;
            case "setImageSource": return CommandType.SetImageSource;
            case "setImageWidthRatio": return CommandType.SetImageWidthRatio;
            case "applyJson": return CommandType.ApplyJson;
            case "moveBlockToParent": return CommandType.MoveBlockToParent;
            case "toggleSpan": return CommandType.ToggleSpan;
            case "setSpans": return CommandType.SetSpans;
            default:
                known = false;
                return CommandType.ReplaceRange;
        }
    }

    public static Command InsertText(string blockId, int position, string text)
        => new() { Type = CommandType.InsertText, BlockId = blockId, Position = position, Text = text };
    public static Command ReplaceRange(string blockId, int start, int end, string text)
        => new() { Type = CommandType.ReplaceRange, BlockId = blockId, Start = start, End = end, Text = text };
    public static Command DeleteRange(string blockId, int start, int end)
        => new() { Type = CommandType.DeleteRange, BlockId = blockId, Start = start, End = end };
    public static Command SetBlockType(string blockId, int type, int headingLevel = 0)
        => new() { Type = CommandType.SetBlockType, BlockId = blockId, BlockType = type, HeadingLevel = headingLevel };
    public static Command SetText(string blockId, string text)
        => new() { Type = CommandType.SetText, BlockId = blockId, Text = text };
    public static Command InsertBlock(string afterId, int type, string text = "")
        => new() { Type = CommandType.InsertBlock, AfterId = afterId, BlockType = type, Text = text };
    public static Command ToggleFormat(string blockId, int start, int end, string format)
        => new() { Type = CommandType.ToggleFormat, BlockId = blockId, Start = start, End = end, Format = format };

    /// <summary>Toggle an attribute span. <paramref name="kind"/> is a
    /// <see cref="BlockSpan"/> kind; <paramref name="value"/> carries the color
    /// name for color spans or the href for link spans.</summary>
    public static Command ToggleSpan(string blockId, int start, int end, string kind, string value = "")
        => new() { Type = CommandType.ToggleSpan, BlockId = blockId, Start = start, End = end, Format = kind, Text = value };

    /// <summary>Replace a block's spans wholesale (used as the undo inverse of ToggleSpan).</summary>
    public static Command SetSpans(string blockId, IReadOnlyList<BlockSpan> spans)
    {
        var command = new Command { Type = CommandType.SetSpans, BlockId = blockId };
        var variant = BlockSpanOps.ToVariant(spans);
        if (variant is not null) command.Metadata[BlockSpan.MetadataKey] = variant;
        return command;
    }

    public JsonObject ToJson()
    {
        var obj = new JsonObject { ["type"] = TypeName(Type) };
        if (BlockId.Length > 0) obj["blockId"] = BlockId;
        if (AfterId.Length > 0) obj["afterId"] = AfterId;
        if (Position >= 0) obj["position"] = Position;
        if (Start >= 0) obj["start"] = Start;
        if (End >= 0) obj["end"] = End;
        if (Text.Length > 0) obj["text"] = Text;
        if (Format.Length > 0) obj["format"] = Format;
        if (Alignment.Length > 0) obj["alignment"] = Alignment;
        if (CalloutType.Length > 0) obj["calloutType"] = CalloutType;
        if (Language.Length > 0) obj["language"] = Language;
        if (ImageSource.Length > 0) obj["imageSource"] = ImageSource;
        if (ImageWidthRatio != 1.0) obj["imageWidthRatio"] = ImageWidthRatio;
        if (BlockType != 0) obj["blockType"] = BlockType;
        if (HeadingLevel != 0) obj["headingLevel"] = HeadingLevel;
        if (Destination >= 0) obj["destination"] = Destination;
        if (Type == CommandType.SetChecked) obj["checked"] = Checked;
        if (Metadata.Count > 0) obj["metadata"] = Json.FromVariant(Metadata)?.DeepClone();
        if (Actor.Id.Length > 0) obj["actor"] = Actor.ToJson();
        if (Lamport > 0) obj["lamport"] = (long)Lamport;
        return obj;
    }

    public static Command FromJson(JsonObject? json, out string error)
    {
        error = string.Empty;
        var command = new Command();
        if (json is null) return command;
        command.Type = TypeFromName(Json.Str(Json.Get(json, "type")), out var known);
        if (!known) error = "Unknown command type.";
        command.BlockId = Json.Str(Json.Get(json, "blockId"));
        command.AfterId = Json.Str(Json.Get(json, "afterId"));
        command.Position = Json.Int(Json.Get(json, "position"), -1);
        command.Start = Json.Int(Json.Get(json, "start"), -1);
        command.End = Json.Int(Json.Get(json, "end"), -1);
        command.Text = Json.Str(Json.Get(json, "text"));
        command.Format = Json.Str(Json.Get(json, "format"));
        command.Alignment = Json.Str(Json.Get(json, "alignment"));
        command.CalloutType = Json.Str(Json.Get(json, "calloutType"));
        command.Language = Json.Str(Json.Get(json, "language"));
        command.ImageSource = Json.Str(Json.Get(json, "imageSource"));
        command.ImageWidthRatio = Json.Double(Json.Get(json, "imageWidthRatio"), 1.0);
        command.BlockType = Json.Int(Json.Get(json, "blockType"));
        command.HeadingLevel = Json.Int(Json.Get(json, "headingLevel"));
        command.Destination = Json.Int(Json.Get(json, "destination"), -1);
        command.Checked = Json.Bool(Json.Get(json, "checked"));
        command.Metadata = Json.ToVariantMap(Json.Get(json, "metadata"));
        if (Json.Has(json, "actor")) command.Actor = Actor.FromJson(Json.Get(json, "actor") as JsonObject);
        command.Lamport = Json.ULong(Json.Get(json, "lamport"));
        return command;
    }

    public Command Clone()
    {
        var copy = (Command)MemberwiseClone();
        copy.Actor = Actor.Clone();
        // Metadata values can be nested dictionaries/lists (tables, relations).
        // A shallow copy shared them between the caller, the history entry and
        // later redo replays, so mutating one corrupted the others.
        copy.Metadata = new Dictionary<string, object?>(Metadata.Count, StringComparer.Ordinal);
        foreach (var pair in Metadata)
            copy.Metadata[pair.Key] = CloneVariant(pair.Value);
        return copy;
    }

    private static object? CloneVariant(object? value) => value switch
    {
        null => null,
        Dictionary<string, object?> map => map.ToDictionary(
            kv => kv.Key, kv => CloneVariant(kv.Value), StringComparer.Ordinal),
        List<object?> list => list.Select(CloneVariant).ToList(),
        JsonNode node => node.DeepClone(),
        _ => value
    };
}

