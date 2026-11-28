using System.Text.Json.Nodes;

namespace Templnote.Engine;

public sealed class Op
{
    public enum OpType : byte
    {
        InsertText, DeleteRange, ReplaceRange, InsertBlock, RemoveBlock, MoveBlock,
        SetBlockType, SetHeadingLevel, SetAlignment, SetMetadata, SetParent, ApplySnapshot
    }

    public OpType Type { get; set; } = OpType.ReplaceRange;
    public string BlockId { get; set; } = string.Empty;
    public string AfterId { get; set; } = string.Empty;
    public string ParentId { get; set; } = string.Empty;
    public int Position { get; set; } = -1;
    public int Length { get; set; }
    public int Destination { get; set; } = -1;
    public string Text { get; set; } = string.Empty;
    public string FullText { get; set; } = string.Empty;
    public int BlockType { get; set; }
    public int HeadingLevel { get; set; }
    public string Key { get; set; } = string.Empty;
    public JsonNode? Payload { get; set; }
    public ulong Lamport { get; set; }
    public Actor Actor { get; set; } = new();

    public static string TypeName(OpType type) => type switch
    {
        OpType.InsertText => "insertText",
        OpType.DeleteRange => "deleteRange",
        OpType.ReplaceRange => "replaceRange",
        OpType.InsertBlock => "insertBlock",
        OpType.RemoveBlock => "removeBlock",
        OpType.MoveBlock => "moveBlock",
        OpType.SetBlockType => "setBlockType",
        OpType.SetHeadingLevel => "setHeadingLevel",
        OpType.SetAlignment => "setAlignment",
        OpType.SetMetadata => "setMetadata",
        OpType.SetParent => "setParent",
        OpType.ApplySnapshot => "applySnapshot",
        _ => "replaceRange"
    };

    // Unknown names fall through to ReplaceRange, matching opTypeFromName.
    public static OpType TypeFromName(string name) => name switch
    {
        "insertText" => OpType.InsertText,
        "deleteRange" => OpType.DeleteRange,
        "insertBlock" => OpType.InsertBlock,
        "removeBlock" => OpType.RemoveBlock,
        "moveBlock" => OpType.MoveBlock,
        "setBlockType" => OpType.SetBlockType,
        "setHeadingLevel" => OpType.SetHeadingLevel,
        "setAlignment" => OpType.SetAlignment,
        "setMetadata" => OpType.SetMetadata,
        "setParent" => OpType.SetParent,
        "applySnapshot" => OpType.ApplySnapshot,
        _ => OpType.ReplaceRange
    };

    public JsonObject ToJson()
    {
        var obj = new JsonObject
        {
            ["type"] = TypeName(Type),
            ["blockId"] = BlockId,
            ["lamport"] = (long)Lamport,
            ["actor"] = Actor.ToJson()
        };
        if (AfterId.Length > 0) obj["afterId"] = AfterId;
        if (ParentId.Length > 0) obj["parentId"] = ParentId;
        if (Position >= 0) obj["position"] = Position;
        if (Length > 0) obj["length"] = Length;
        if (Destination >= 0) obj["destination"] = Destination;
        if (Text.Length > 0) obj["text"] = Text;
        if (FullText.Length > 0) obj["fullText"] = FullText;
        if (BlockType != 0) obj["blockType"] = BlockType;
        if (HeadingLevel != 0) obj["headingLevel"] = HeadingLevel;
        if (Key.Length > 0) obj["key"] = Key;
        if (Payload is not null) obj["payload"] = Payload.DeepClone();
        return obj;
    }

    public static Op FromJson(JsonObject? json)
    {
        var op = new Op();
        if (json is null) return op;
        op.Type = TypeFromName(Json.Str(Json.Get(json, "type")));
        op.BlockId = Json.Str(Json.Get(json, "blockId"));
        op.AfterId = Json.Str(Json.Get(json, "afterId"));
        op.ParentId = Json.Str(Json.Get(json, "parentId"));
        op.Position = Json.Int(Json.Get(json, "position"), -1);
        op.Length = Json.Int(Json.Get(json, "length"));
        op.Destination = Json.Int(Json.Get(json, "destination"), -1);
        op.Text = Json.Str(Json.Get(json, "text"));
        op.FullText = Json.Str(Json.Get(json, "fullText"));
        op.BlockType = Json.Int(Json.Get(json, "blockType"));
        op.HeadingLevel = Json.Int(Json.Get(json, "headingLevel"));
        op.Key = Json.Str(Json.Get(json, "key"));
        op.Lamport = Json.ULong(Json.Get(json, "lamport"));
        op.Actor = Actor.FromJson(Json.Get(json, "actor") as JsonObject);
        var payload = Json.Get(json, "payload");
        op.Payload = payload?.DeepClone();
        return op;
    }

    public Op Clone()
    {
        var copy = (Op)MemberwiseClone();
        copy.Actor = Actor.Clone();
        copy.Payload = Payload?.DeepClone();
        return copy;
    }
}

