using System.Security.Cryptography;
using System.Text;
using System.Text.Json.Nodes;
using static Templnote.Engine.Command;
using static Templnote.Engine.Op;

namespace Templnote.Engine;

public sealed class JsonDocumentState : IDocumentState
{
    public Document Document { get; } = new();
    public ulong Lamport { get; set; }

    public string Apply(Command command, out List<Op> ops)
    {
        var validationError = Commands.Validate(Document, command);
        if (validationError.Length > 0) { ops = new List<Op>(); return validationError; }
        var result = Commands.Apply(Document, command);
        if (!result.Ok) { ops = new List<Op>(); return result.Error; }
        ops = result.Ops;
        foreach (var op in ops) Lamport = Math.Max(Lamport, op.Lamport);
        return string.Empty;
    }

    public string Observe(Op op)
    {
        _metadataSource = Document;
        try { return Apply(CommandFromOp(op, false), out _); }
        finally { _metadataSource = null; }
    }

    internal static Command CommandFromOp(Op op, bool external)
    {
        switch (op.Type)
        {
            case OpType.InsertText:
                return Command.InsertText(op.BlockId, op.Position, op.Text);
            case OpType.DeleteRange:
                return Command.DeleteRange(op.BlockId, op.Position, op.Position + op.Length);
            case OpType.ReplaceRange:
                return Command.ReplaceRange(op.BlockId, op.Position, op.Position + op.Length, op.Text);
            case OpType.InsertBlock:
            {
                var cmd = Command.InsertBlock(op.AfterId, op.BlockType, op.Text.Length > 0 ? op.Text : op.FullText);
                cmd.BlockId = op.BlockId;
                cmd.Position = op.Position;
                cmd.HeadingLevel = op.HeadingLevel;
                if (op.ParentId.Length > 0) cmd.Metadata["parentId"] = op.ParentId;
                if (op.Payload is JsonObject payload && Json.Get(payload, "metadata") is JsonObject metadata)
                    foreach (var pair in metadata)
                        cmd.Metadata[pair.Key] = Json.ToVariant(pair.Value);
                return cmd;
            }
            case OpType.RemoveBlock:
                return new Command { Type = CommandType.RemoveBlock, BlockId = op.BlockId };
            case OpType.MoveBlock:
                return new Command { Type = CommandType.MoveBlock, BlockId = op.BlockId, Destination = op.Destination };
            case OpType.SetBlockType:
                return Command.SetBlockType(op.BlockId, op.BlockType, op.HeadingLevel);
            case OpType.SetHeadingLevel:
                return Command.SetBlockType(op.BlockId, (int)(op.BlockType == 0 ? BlockType.Paragraph : (BlockType)op.BlockType), op.HeadingLevel);
            case OpType.SetAlignment:
                return new Command { Type = CommandType.SetAlignment, BlockId = op.BlockId, Alignment = op.Text };
            case OpType.SetMetadata:
            {
                var cmd = new Command { Type = CommandType.SetMetadata, BlockId = op.BlockId };
                if (op.Key.Length > 0)
                {
                    var block = CurrentBlockForMetadata(op);
                    cmd.Metadata = block is null
                        ? new Dictionary<string, object?>(StringComparer.Ordinal)
                        : new Dictionary<string, object?>(block.Metadata, StringComparer.Ordinal);
                    cmd.Metadata[op.Key] = Json.ToVariant(op.Payload);
                }
                else cmd.Metadata = Json.ToVariantMap(op.Payload);
                return cmd;
            }
            case OpType.SetParent:
            {
                // Only the parent key is replayed; UpdateBlockMetadata merges,
                // so copying the whole map would write parentId as plain metadata.
                return new Command
                {
                    Type = CommandType.SetMetadata,
                    BlockId = op.BlockId,
                    Metadata = new Dictionary<string, object?> { ["parentId"] = op.AfterId }
                };
            }
            case OpType.ApplySnapshot:
                if (external)
                {
                    var text = op.FullText.Length > 0
                        ? op.FullText
                        : (op.Payload is JsonObject obj ? Json.Serialize(obj) : string.Empty);
                    return new Command { Type = CommandType.ApplyJson, Text = text };
                }
                return new Command(); // Json backend has no ApplySnapshot mapping.
            default:
                return new Command();
        }
    }

    // The SetMetadata mapping needs the live block; populated by the state that
    // owns the document before CommandFromOp is called.
    [ThreadStatic] private static Document? _metadataSource;

    internal static void SetMetadataSource(Document? document) => _metadataSource = document;

    private static Block? CurrentBlockForMetadata(Op op) => _metadataSource?.FindBlock(op.BlockId);

    public JsonObject Serialize() => Document.ToJson();

    public bool Load(JsonObject json, out string error) => Document.FromJson(json, out error);

    public bool LoadFromHistory(JsonObject json, out string error) => Document.FromJson(json, out error);
}

