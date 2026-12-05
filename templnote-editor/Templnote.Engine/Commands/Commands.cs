using System.Text.Json.Nodes;
using static Templnote.Engine.Command;
using static Templnote.Engine.Op;

namespace Templnote.Engine;

public static partial class Commands
{
    private const int MaxDocumentJsonChars = 16 * 1024 * 1024;

    public static string Validate(Document document, Command command)
    {
        var needsBlock = command.Type is not CommandType.InsertBlock and not CommandType.ApplyJson;
        if (needsBlock && command.BlockId.Length == 0) return "Missing blockId.";
        var block = needsBlock ? document.FindBlock(command.BlockId) : null;
        if (needsBlock && block is null) return "Block not found.";
        var len = block?.Text.Length ?? 0;

        switch (command.Type)
        {
            case CommandType.InsertText:
                if (command.Position < 0 || command.Position > len) return "Insert position out of range.";
                if (command.Text.Length == 0) return "Nothing to insert.";
                break;
            case CommandType.DeleteRange:
            case CommandType.ReplaceRange:
                if (command.Start < 0 || command.End < command.Start || command.End > len) return "Invalid range.";
                break;
            case CommandType.ToggleFormat:
                if (command.Start < 0 || command.End < command.Start || command.End > len) return "Invalid format range.";
                if (command.Format.Length == 0) return "Missing format name.";
                break;
            case CommandType.ToggleSpan:
                if (command.Start < 0 || command.End <= command.Start || command.End > len) return "Invalid span range.";
                if (!BlockSpan.IsKnownKind(command.Format)) return "Unknown span kind.";
                if (command.Format == BlockSpan.Color && !BlockSpan.IsKnownColor(command.Text)) return "Unknown span color.";
                break;
            case CommandType.SetSpans:
                // Ranges are clamped against the block text in Apply; nothing to validate.
                break;
            case CommandType.SplitBlock:
                if (command.Position < 0 || command.Position > len) return "Split position out of range.";
                break;
            case CommandType.SetBlockType:
                if (!BlockTypes.IsValid(command.BlockType)) return "Invalid block type.";
                if (command.HeadingLevel < 0 || command.HeadingLevel > 6) return "Heading level out of range.";
                break;
            case CommandType.InsertBlock:
                if (command.AfterId.Length > 0 && document.FindBlock(command.AfterId) is null) return "Reference block not found.";
                if (!BlockTypes.IsValid(command.BlockType)) return "Invalid block type.";
                if (command.HeadingLevel < 0 || command.HeadingLevel > 6) return "Heading level out of range.";
                break;
            case CommandType.MergeWithPrevious:
                if (document.IndexOf(command.BlockId) <= 0) return "No previous block to merge with.";
                break;
            case CommandType.MoveBlock:
                if (command.Destination < 0 || command.Destination >= document.Count) return "Move destination out of range.";
                break;
            case CommandType.MoveBlockToParent:
                if (command.Destination < 0) return "Move destination out of range.";
                if (command.AfterId.Length > 0 && document.FindBlock(command.AfterId) is null)
                    return "Parent block not found.";
                break;
            case CommandType.ApplyJson:
                if (command.Text.Length == 0) return "Missing document JSON.";
                break;
            case CommandType.SetImageWidthRatio:
                if (!double.IsFinite(command.ImageWidthRatio) || command.ImageWidthRatio <= 0.0)
                    return "Width ratio must be positive.";
                break;
        }
        return string.Empty;
    }

    public static ApplyResult Apply(Document document, Command command)
    {
        var result = new ApplyResult();

        Op MakeOp(OpType type)
            => new()
            {
                Type = type,
                Actor = command.Actor.Clone(),
                Lamport = command.Lamport
            };

        switch (command.Type)
        {
            case CommandType.InsertText:
            {
                var block = document.FindBlock(command.BlockId);
                if (block is null) { result.Error = "Block not found."; return result; }
                var old = block.Text;
                if (command.Position < 0 || command.Position > old.Length) { result.Error = "Insert position out of range."; return result; }
                var position = Document.SnapToCodePointBoundary(old, command.Position);
                var next = old.Insert(position, command.Text);
                document.UpdateBlockText(command.BlockId, next);
                AdjustSpansAfterTextChange(document, command, result, block, old, next);
                var op = MakeOp(OpType.InsertText);
                op.BlockId = command.BlockId;
                op.Position = position;
                op.Text = command.Text;
                op.FullText = next;
                result.Ops.Add(op);
                break;
            }
            case CommandType.DeleteRange:
            {
                var block = document.FindBlock(command.BlockId);
                if (block is null) { result.Error = "Block not found."; return result; }
                var old = block.Text;
                if (command.Start < 0 || command.End < command.Start || command.End > old.Length) { result.Error = "Invalid range."; return result; }
                var start = Document.SnapToCodePointBoundary(old, command.Start);
                var end = Document.SnapToCodePointBoundary(old, command.End);
                if (end < start) end = start;
                var removed = old.Substring(start, end - start);
                var next = old.Remove(start, end - start);
                document.UpdateBlockText(command.BlockId, next);
                AdjustSpansAfterTextChange(document, command, result, block, old, next);
                var op = MakeOp(OpType.DeleteRange);
                op.BlockId = command.BlockId;
                op.Position = start;
                op.Length = end - start;
                op.FullText = next;
                op.Payload = JsonValue.Create(removed);
                result.Ops.Add(op);
                break;
            }
            case CommandType.ReplaceRange:
            case CommandType.SetText:
            {
                var block = document.FindBlock(command.BlockId);
                if (block is null) { result.Error = "Block not found."; return result; }
                var old = block.Text;
                var start = command.Type == CommandType.SetText ? 0 : Document.SnapToCodePointBoundary(old, command.Start);
                var end = command.Type == CommandType.SetText ? old.Length : Document.SnapToCodePointBoundary(old, command.End);
                if (end < start) end = start;
                if (start < 0 || end < start || end > old.Length) { result.Error = "Invalid range."; return result; }
                var removed = old.Substring(start, end - start);
                var next = old.Remove(start, end - start).Insert(start, command.Text);
                document.UpdateBlockText(command.BlockId, next);
                AdjustSpansAfterTextChange(document, command, result, block, old, next);
                var op = MakeOp(OpType.ReplaceRange);
                op.BlockId = command.BlockId;
                op.Position = start;
                op.Length = end - start;
                op.Text = command.Text;
                op.FullText = next;
                op.Payload = JsonValue.Create(removed);
                result.Ops.Add(op);
                break;
            }
            case CommandType.ToggleFormat:
            {
                var block = document.FindBlock(command.BlockId);
                if (block is null) { result.Error = "Block not found."; return result; }
                var old = block.Text;
                var formatted = ToggleFormat(old, command.Start, command.End, command.Format);
                if (!formatted.Ok) { result.Error = "Unsupported format: " + command.Format; return result; }
                document.UpdateBlockText(command.BlockId, formatted.Text!);
                AdjustSpansAfterTextChange(document, command, result, block, old, formatted.Text!);
                var op = MakeOp(OpType.ReplaceRange);
                op.BlockId = command.BlockId;
                op.Position = 0;
                op.Length = old.Length;
                op.Text = formatted.Text!;
                op.FullText = formatted.Text!;
                op.Payload = JsonValue.Create(old);
                op.Key = command.Format;
                result.Ops.Add(op);
                break;
            }
            case CommandType.ToggleSpan:
            {
                var block = document.FindBlock(command.BlockId);
                if (block is null) { result.Error = "Block not found."; return result; }
                var start = Document.SnapToCodePointBoundary(block.Text, command.Start);
                var end = Document.SnapToCodePointBoundary(block.Text, command.End);
                if (end <= start) { result.Error = "Empty span range."; return result; }
                var newSpans = BlockSpanOps.Toggle(block.Spans, command.Format, command.Text ?? string.Empty, start, end, block.Text.Length);
                block.SetSpans(newSpans);
                result.Ops.Add(MakeSpansOp(document, command, block.Id));
                break;
            }
            case CommandType.SetSpans:
            {
                var block = document.FindBlock(command.BlockId);
                if (block is null) { result.Error = "Block not found."; return result; }
                var spans = command.Metadata.TryGetValue(BlockSpan.MetadataKey, out var stored)
                    ? BlockSpanOps.Parse(stored)
                    : new List<BlockSpan>();
                block.SetSpans(spans);
                result.Ops.Add(MakeSpansOp(document, command, block.Id));
                break;
            }
            case CommandType.SetBlockType:
            {
                var block = document.FindBlock(command.BlockId);
                if (block is null) { result.Error = "Block not found."; return result; }
                var oldType = (int)block.Type;
                var oldLevel = block.HeadingLevel;
                if (!document.UpdateBlockType(command.BlockId, (BlockType)command.BlockType, command.HeadingLevel))
                {
                    result.Error = "Invalid block type or heading level.";
                    return result;
                }
                var effectiveLevel = block.HeadingLevel;
                var op = MakeOp(OpType.SetBlockType);
                op.BlockId = command.BlockId;
                op.BlockType = command.BlockType;
                op.HeadingLevel = effectiveLevel;
                op.Payload = JsonValue.Create(oldType);
                result.Ops.Add(op);
                if (oldLevel != effectiveLevel)
                {
                    var levelOp = MakeOp(OpType.SetHeadingLevel);
                    levelOp.BlockId = command.BlockId;
                    levelOp.BlockType = command.BlockType;
                    levelOp.HeadingLevel = effectiveLevel;
                    levelOp.Payload = JsonValue.Create(oldLevel);
                    result.Ops.Add(levelOp);
                }
                break;
            }
            case CommandType.SetAlignment:
            {
                var block = document.FindBlock(command.BlockId);
                if (block is null) { result.Error = "Block not found."; return result; }
                var old = block.Metadata.TryGetValue("align", out var value) ? value as string ?? "left" : "left";
                document.UpdateBlockAlignment(command.BlockId, command.Alignment);
                var op = MakeOp(OpType.SetAlignment);
                op.BlockId = command.BlockId;
                op.Text = command.Alignment;
                op.Payload = JsonValue.Create(old);
                result.Ops.Add(op);
                break;
            }
            case CommandType.SetMetadata:
            {
                var block = document.FindBlock(command.BlockId);
                if (block is null) { result.Error = "Block not found."; return result; }
                if (command.Metadata.TryGetValue("parentId", out var parent))
                {
                    var parentId = parent as string ?? string.Empty;
                    if (!document.UpdateBlockParent(command.BlockId, parentId))
                    {
                        result.Error = "Invalid parent assignment.";
                        return result;
                    }
                    if (command.Metadata.Count == 1)
                    {
                        var parentOp = MakeOp(OpType.SetMetadata);
                        parentOp.BlockId = command.BlockId;
                        parentOp.Payload = new JsonObject { ["parentId"] = parentId };
                        result.Ops.Add(parentOp);
                        break;
                    }
                    var remaining = new Dictionary<string, object?>(command.Metadata, StringComparer.Ordinal);
                    remaining.Remove("parentId");
                    document.UpdateBlockMetadata(command.BlockId, remaining);
                    var combinedOp = MakeOp(OpType.SetMetadata);
                    combinedOp.BlockId = command.BlockId;
                    var combinedPayload = Json.FromVariant(block.Metadata)?.DeepClone() as JsonObject ?? new JsonObject();
                    foreach (var pair in remaining)
                        if (pair.Value is null) combinedPayload[pair.Key] = null;
                    combinedPayload["parentId"] = parentId;
                    combinedOp.Payload = combinedPayload;
                    result.Ops.Add(combinedOp);
                    break;
                }
                document.UpdateBlockMetadata(command.BlockId, command.Metadata);
                var op = MakeOp(OpType.SetMetadata);
                op.BlockId = command.BlockId;
                var payload = Json.FromVariant(block.Metadata)?.DeepClone() as JsonObject ?? new JsonObject();
                foreach (var pair in command.Metadata)
                    if (pair.Value is null) payload[pair.Key] = null;
                op.Payload = payload;
                result.Ops.Add(op);
                break;
            }
            case CommandType.SetChecked:
                MetadataOp(document, command, result, "checked", d => d.UpdateBlockChecked(command.BlockId, command.Checked));
                break;
            case CommandType.SetCalloutType:
                MetadataOp(document, command, result, "calloutType", d => d.UpdateBlockCalloutType(command.BlockId, command.CalloutType));
                break;
            case CommandType.SetCodeLanguage:
                MetadataOp(document, command, result, "codeLanguage", d => d.UpdateBlockCodeLanguage(command.BlockId, command.Language));
                break;
            case CommandType.SetImageSource:
                MetadataOp(document, command, result, "imageSource", d => d.UpdateBlockImageSource(command.BlockId, command.ImageSource));
                break;
            case CommandType.SetImageWidthRatio:
                MetadataOp(document, command, result, "imageWidthRatio", d => d.UpdateBlockImageWidthRatio(command.BlockId, command.ImageWidthRatio));
                break;
            case CommandType.InsertBlock:
            {
                var created = Block.Create((BlockType)command.BlockType, command.Text);
                if (command.BlockId.Length > 0) created.Id = command.BlockId;
                foreach (var pair in command.Metadata)
                {
                    if (pair.Key == "parentId")
                        created.ParentId = pair.Value as string ?? string.Empty;
                    else
                        created.Metadata[pair.Key] = pair.Value;
                }
                if (created.Type == BlockType.Heading)
                    created.HeadingLevel = command.HeadingLevel > 0 ? command.HeadingLevel : 1;

                int row;
                if (command.Position >= 0 && command.Position <= document.Count) row = command.Position;
                else if (command.AfterId.Length == 0) row = document.Count;
                else row = document.IndexOf(command.AfterId) + 1;
                if (!document.InsertBlock(row, created)) { result.Error = "Duplicate block ID."; return result; }

                var op = MakeOp(OpType.InsertBlock);
                op.BlockId = created.Id;
                op.AfterId = command.AfterId;
                op.ParentId = created.ParentId;
                op.BlockType = (int)created.Type;
                op.HeadingLevel = created.HeadingLevel;
                op.Text = command.Text;
                op.FullText = command.Text;
                var payload = new JsonObject { ["id"] = created.Id };
                if (created.Metadata.Count > 0)
                    payload["metadata"] = Json.FromVariant(created.Metadata)?.DeepClone();
                op.Payload = payload;
                result.Ops.Add(op);
                break;
            }
            case CommandType.RemoveBlock:
            {
                var row = document.IndexOf(command.BlockId);
                var block = row >= 0 ? document.BlockAt(row) : null;
                if (block is null) { result.Error = "Block not found."; return result; }
                var json = block.ToJson();
                document.RemoveBlock(command.BlockId);
                var op = MakeOp(OpType.RemoveBlock);
                op.BlockId = command.BlockId;
                op.Position = row;
                op.Payload = json;
                result.Ops.Add(op);
                break;
            }
            case CommandType.SplitBlock:
            {
                var source = document.FindBlock(command.BlockId);
                var originalText = source?.Text ?? string.Empty;
                var sourceSpansBefore = source?.Spans;
                var newId = document.SplitBlock(command.BlockId, command.Position);
                if (newId.Length == 0) { result.Error = "Split failed."; return result; }
                var created = document.FindBlock(newId)!;
                // The source block is truncated locally; emit that change too so
                // remote replicas and CRDT replay do not keep the original text.
                var truncate = MakeOp(OpType.ReplaceRange);
                truncate.BlockId = command.BlockId;
                truncate.Position = 0;
                truncate.Length = originalText.Length;
                truncate.Text = source!.Text;
                truncate.FullText = source.Text;
                truncate.Payload = JsonValue.Create(originalText);
                result.Ops.Add(truncate);
                // Spans were split across source/new block inside Document.SplitBlock;
                // the tail rides the InsertBlock payload, the source side needs its own op.
                if (source is not null && sourceSpansBefore is not null
                    && !source.Spans.SequenceEqual(sourceSpansBefore))
                    result.Ops.Add(MakeSpansOp(document, command, source.Id));

                var op = MakeOp(OpType.InsertBlock);
                op.BlockId = newId;
                op.AfterId = command.BlockId;
                op.ParentId = created.ParentId;
                op.BlockType = (int)created.Type;
                op.HeadingLevel = created.HeadingLevel;
                op.Position = command.Position;
                op.Text = created.Text;
                op.FullText = created.Text;
                var payload = new JsonObject { ["id"] = newId };
                if (created.Metadata.Count > 0)
                    payload["metadata"] = Json.FromVariant(created.Metadata)?.DeepClone();
                op.Payload = payload;
                result.Ops.Add(op);
                break;
            }
            case CommandType.MergeWithPrevious:
            {
                var row = document.IndexOf(command.BlockId);
                var block = row >= 0 ? document.BlockAt(row) : null;
                var previous = row > 0 ? document.BlockAt(row - 1) : null;
                var previousText = previous?.Text ?? string.Empty;
                var previousSpansBefore = previous?.Spans;
                var mergedText = previousText + (block?.Text ?? string.Empty);
                if (block is null || previous is null || !document.MergeWithPrevious(command.BlockId))
                {
                    result.Error = "Merge failed.";
                    return result;
                }
                // Remote replicas need the appended text as well as the removal.
                var textOp = MakeOp(OpType.ReplaceRange);
                textOp.BlockId = previous.Id;
                textOp.Position = 0;
                textOp.Length = previousText.Length;
                textOp.Text = mergedText;
                textOp.FullText = mergedText;
                textOp.Payload = JsonValue.Create(previousText);
                result.Ops.Add(textOp);
                if (previous is not null && previousSpansBefore is not null
                    && !previous.Spans.SequenceEqual(previousSpansBefore))
                    result.Ops.Add(MakeSpansOp(document, command, previous.Id));

                var op = MakeOp(OpType.RemoveBlock);
                op.BlockId = command.BlockId;
                op.Position = row;
                op.Payload = block.ToJson();
                result.Ops.Add(op);
                break;
            }
            case CommandType.MoveBlock:
            {
                var row = document.IndexOf(command.BlockId);
                if (row < 0) { result.Error = "Block not found."; return result; }
                // Express the destination relative to a surviving neighbour:
                // an absolute row is meaningless on a replica with different
                // concurrent inserts.
                var others = document.Blocks.Where(b => b.Id != command.BlockId).ToList();
                var anchor = command.Destination > 0 && others.Count > 0
                    ? others[Math.Min(command.Destination - 1, others.Count - 1)].Id
                    : string.Empty;
                if (!document.MoveBlock(command.BlockId, command.Destination))
                {
                    result.Error = "Block move failed.";
                    return result;
                }
                var op = MakeOp(OpType.MoveBlock);
                op.BlockId = command.BlockId;
                op.Destination = command.Destination;
                op.AfterId = anchor;
                result.Ops.Add(op);
                break;
            }
            case CommandType.MoveBlockToParent:
            {
                var block = document.FindBlock(command.BlockId);
                if (block is null) { result.Error = "Block not found."; return result; }
                var parentId = command.AfterId;
                if (parentId.Length > 0)
                {
                    var parent = document.FindBlock(parentId);
                    if (parent is null) { result.Error = "Parent block not found."; return result; }
                    var ancestor = parent.ParentId;
                    var visited = new HashSet<string>(StringComparer.Ordinal) { parentId };
                    while (ancestor.Length > 0)
                    {
                        if (string.Equals(ancestor, command.BlockId, StringComparison.Ordinal))
                        {
                            result.Error = "Cannot move a block into its own descendant.";
                            return result;
                        }
                        if (!visited.Add(ancestor)) break;
                        ancestor = document.FindBlock(ancestor)?.ParentId ?? string.Empty;
                    }
                }

                var copy = block.Clone();
                document.RemoveBlock(command.BlockId);

                var siblings = document.Blocks.Where(b => string.Equals(b.ParentId, parentId, StringComparison.Ordinal)).ToList();
                var destination = Math.Clamp(command.Destination, 0, siblings.Count);
                int insertRow;
                if (siblings.Count == 0)
                {
                    if (parentId.Length == 0) insertRow = document.Count;
                    else
                    {
                        var parentRow = document.IndexOf(parentId);
                        insertRow = parentRow < 0 ? document.Count : parentRow + 1;
                    }
                }
                else if (destination >= siblings.Count)
                    insertRow = document.IndexOf(siblings[^1].Id) + 1;
                else
                    insertRow = document.IndexOf(siblings[destination].Id);

                copy.ParentId = parentId;
                document.InsertBlock(insertRow, copy);

                var moveOp = MakeOp(OpType.MoveBlock);
                moveOp.BlockId = command.BlockId;
                moveOp.Destination = insertRow;
                // An absolute row is not portable; carry the preceding sibling
                // so replicas resolve the same position after concurrent edits.
                moveOp.AfterId = destination > 0 && siblings.Count > 0
                    ? siblings[Math.Min(destination - 1, siblings.Count - 1)].Id
                    : string.Empty;
                result.Ops.Add(moveOp);
                if (parentId.Length > 0)
                {
                    var parentOp = MakeOp(OpType.SetParent);
                    parentOp.BlockId = command.BlockId;
                    parentOp.AfterId = parentId;
                    result.Ops.Add(parentOp);
                }
                break;
            }
            case CommandType.ApplyJson:
            {
                if (command.Text.Length > MaxDocumentJsonChars)
                {
                    result.Error = "Document JSON is too large.";
                    return result;
                }
                var parsed = Json.Parse(command.Text);
                if (parsed is not JsonObject obj) { result.Error = "Invalid document JSON"; return result; }
                var replacement = new Document();
                if (!replacement.FromJson(obj, out var error)) { result.Error = error; return result; }
                document.Restore(replacement);
                var op = MakeOp(OpType.ApplySnapshot);
                op.FullText = command.Text;
                op.Payload = obj.DeepClone();
                result.Ops.Add(op);
                break;
            }
            default:
                result.Error = "Unsupported command.";
                break;
        }
        return result;
    }

    private static void MetadataOp(Document document, Command command, ApplyResult result,
        string key, Action<Document> mutate)
    {
        var block = document.FindBlock(command.BlockId);
        if (block is null) { result.Error = "Block not found."; return; }
        mutate(document);
        // Replay must write the NEW value (null means "remove the key").
        // Writing the old value made every metadata toggle a no-op remotely.
        block.Metadata.TryGetValue(key, out var newValue);
        var op = new Op
        {
            Type = OpType.SetMetadata,
            BlockId = command.BlockId,
            Key = key,
            Actor = command.Actor.Clone(),
            Lamport = command.Lamport,
            Payload = Json.FromVariant(newValue)
        };
        result.Ops.Add(op);
    }

    /// <summary>Builds the SetMetadata op that carries a block's current spans to
    /// CRDT peers (null payload removes the key when the span list is empty).</summary>
    private static Op MakeSpansOp(Document document, Command command, string blockId)
    {
        var block = document.FindBlock(blockId);
        var spans = block?.Spans ?? Array.Empty<BlockSpan>();
        return new Op
        {
            Type = OpType.SetMetadata,
            BlockId = blockId,
            Key = BlockSpan.MetadataKey,
            Actor = command.Actor.Clone(),
            Lamport = command.Lamport,
            Payload = spans.Count > 0 ? Json.FromVariant(BlockSpanOps.ToVariant(spans)) : null
        };
    }

    /// <summary>After a text mutation, shifts the block's spans from old→new text
    /// coordinates and emits a spans op when they moved, so remote replicas keep
    /// color/highlight attached to the same characters.</summary>
    private static void AdjustSpansAfterTextChange(
        Document document, Command command, ApplyResult result, Block block, string oldText, string newText)
    {
        if (block.Spans.Count == 0) return;
        if (block.AdjustSpansForTextChange(oldText, newText))
            result.Ops.Add(MakeSpansOp(document, command, block.Id));
    }
}

