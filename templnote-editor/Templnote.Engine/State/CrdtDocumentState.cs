using System.Security.Cryptography;
using System.Text;
using System.Text.Json.Nodes;
using static Templnote.Engine.Command;
using static Templnote.Engine.Op;

namespace Templnote.Engine;

public sealed class CrdtDocumentState : IDocumentState
{
    private struct Field
    {
        public object? Value;
        public bool HasValue;
        public ulong Clock;
        public string Actor;
    }

    private sealed class Versioned
    {
        public Field Text;
        public Field Type;
        public Field HeadingLevel;
        public Field ParentId;
        public Dictionary<string, Field> Fields { get; } = new(StringComparer.Ordinal);
    }

    public Document Document { get; } = new();
    public ulong Lamport { get; set; }

    /// <summary>Changes whenever the op set is rebuilt, so peers can reset
    /// incremental delivery cursors instead of trusting an index forever.</summary>
    public int Generation { get; private set; }
    public int CompactionEpoch { get; private set; }

    private const int MaxOpsBeforeCompact = 512;

    private readonly List<Op> _opSet = new();
    private readonly HashSet<string> _opKeys = new(StringComparer.Ordinal);
    private readonly Dictionary<string, Versioned> _versions = new(StringComparer.Ordinal);
    private readonly List<Op> _pendingOps = new();
    private bool _keysInitialized;

    public IReadOnlyList<Op> OpSet() => _opSet.Select(o => o.Clone()).ToList();

    /// <summary>Live op list for callers that clone only the slice they send.</summary>
    public IReadOnlyList<Op> OpSetPeek() => _opSet;

    private void EnsureOpKeys()
    {
        if (_keysInitialized) return;
        _keysInitialized = true;
        foreach (var op in _opSet)
            _opKeys.Add(OpKey(op));
    }

    private static string OpKey(Op op)
    {
        var payload = op.Payload as JsonObject;
        var payloadJson = payload is null ? "{}" : Json.Canonical(payload);
        using var hasher = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        void Add(string s)
        {
            Span<byte> lenBytes = stackalloc byte[4];
            System.Buffers.Binary.BinaryPrimitives.WriteInt32LittleEndian(lenBytes, s.Length);
            hasher.AppendData(lenBytes);
            if (s.Length == 0) return;
            var maxBytes = Encoding.UTF8.GetMaxByteCount(s.Length);
            if (maxBytes <= 256)
            {
                Span<byte> buf = stackalloc byte[256];
                var written = Encoding.UTF8.GetBytes(s, buf);
                hasher.AppendData(buf[..written]);
            }
            else
            {
                var rented = System.Buffers.ArrayPool<byte>.Shared.Rent(maxBytes);
                try
                {
                    var written = Encoding.UTF8.GetBytes(s, rented);
                    hasher.AppendData(rented, 0, written);
                }
                finally { System.Buffers.ArrayPool<byte>.Shared.Return(rented); }
            }
        }
        void AddNumber(long n) => Add(n.ToString(System.Globalization.CultureInfo.InvariantCulture));
        AddNumber((int)op.Type);
        Add(op.Actor.Id);
        Add(op.BlockId);
        Add(op.AfterId);
        Add(op.ParentId);
        AddNumber((long)op.Lamport);
        AddNumber(op.Position);
        AddNumber(op.Length);
        AddNumber(op.Destination);
        Add(op.Text);
        Add(op.FullText);
        AddNumber(op.BlockType);
        AddNumber(op.HeadingLevel);
        Add(op.Key);
        Add(payloadJson);
        return Convert.ToHexString(hasher.GetHashAndReset()).ToLowerInvariant();
    }

    private static int CompareOps(Op a, string aKey, Op b, string bKey)
    {
        var cmp = a.Lamport.CompareTo(b.Lamport);
        if (cmp != 0) return cmp;
        cmp = string.CompareOrdinal(a.Actor.Id, b.Actor.Id);
        if (cmp != 0) return cmp;
        cmp = ((int)a.Type).CompareTo((int)b.Type);
        if (cmp != 0) return cmp;
        if (a.Type == OpType.InsertBlock && b.Type == OpType.InsertBlock &&
            a.Actor.Id == "import" && b.Actor.Id == "import")
        {
            cmp = a.Destination.CompareTo(b.Destination);
            if (cmp != 0) return cmp;
        }
        cmp = string.CompareOrdinal(a.BlockId, b.BlockId);
        if (cmp != 0) return cmp;
        cmp = a.Position.CompareTo(b.Position);
        if (cmp != 0) return cmp;
        return string.CompareOrdinal(aKey, bKey);
    }

    private static bool Wins(ulong clock, string actor, ulong currentClock, string currentActor)
    {
        if (clock != currentClock) return clock > currentClock;
        return string.CompareOrdinal(actor, currentActor) > 0;
    }

    private static void SetField(ref Field field, object? value, ulong clock, string actor)
    {
        if (Wins(clock, actor, field.Clock, field.Actor))
        {
            field.Value = value;
            field.HasValue = true;
            field.Clock = clock;
            field.Actor = actor;
        }
    }

    public string Apply(Command command, out List<Op> ops)
    {
        var validationError = Commands.Validate(Document, command);
        if (validationError.Length > 0) { ops = new List<Op>(); return validationError; }

        List<Op> resultOps;
        if (command.Type is CommandType.InsertText or CommandType.DeleteRange or CommandType.ReplaceRange or CommandType.SetText)
        {
            var block = Document.FindBlock(command.BlockId);
            if (block is null) { ops = new List<Op>(); return "Block not found."; }
            var old = block.Text;
            var op = new Op { Actor = command.Actor.Clone(), Lamport = command.Lamport, BlockId = command.BlockId };
            switch (command.Type)
            {
                case CommandType.InsertText:
                {
                    var position = Document.SnapToCodePointBoundary(old, command.Position);
                    op.Type = OpType.InsertText;
                    op.Position = position;
                    op.Text = command.Text;
                    op.FullText = old.Insert(position, command.Text);
                    break;
                }
                case CommandType.DeleteRange:
                {
                    var start = Document.SnapToCodePointBoundary(old, command.Start);
                    var end = Document.SnapToCodePointBoundary(old, command.End);
                    if (end < start) end = start;
                    op.Type = OpType.DeleteRange;
                    op.Position = start;
                    op.Length = end - start;
                    op.FullText = old.Remove(start, end - start);
                    op.Payload = JsonValue.Create(old.Substring(start, end - start));
                    break;
                }
                default: // ReplaceRange / SetText
                {
                    var start = command.Type == CommandType.SetText ? 0 : Document.SnapToCodePointBoundary(old, command.Start);
                    var end = command.Type == CommandType.SetText ? old.Length : Document.SnapToCodePointBoundary(old, command.End);
                    if (end < start) end = start;
                    op.Type = OpType.ReplaceRange;
                    op.Position = start;
                    op.Length = end - start;
                    op.Text = command.Text;
                    op.FullText = old.Remove(start, end - start).Insert(start, command.Text);
                    op.Payload = JsonValue.Create(old.Substring(start, end - start));
                    break;
                }
            }
            resultOps = new List<Op>(1) { op };
            // Keep attribute spans attached to their characters: when the edit
            // moves them, append a spans SetMetadata op (applied incrementally
            // right after the text op, and carried to peers on sync).
            if (block.Spans.Count > 0)
            {
                var adjusted = BlockSpanOps.Remap(block.Spans, old, op.FullText);
                if (!adjusted.SequenceEqual(block.Spans))
                {
                    resultOps.Add(new Op
                    {
                        Type = OpType.SetMetadata,
                        Key = BlockSpan.MetadataKey,
                        BlockId = command.BlockId,
                        Actor = command.Actor.Clone(),
                        Lamport = command.Lamport,
                        Payload = adjusted.Count > 0
                            ? Json.FromVariant(BlockSpanOps.ToVariant(adjusted))
                            : null
                    });
                }
            }
        }
        else
        {
            var scratch = Document.Clone();
            var result = Commands.Apply(scratch, command);
            if (!result.Ok) { ops = new List<Op>(); return result.Error; }
            resultOps = result.Ops;
        }

        EnsureOpKeys();
        ops = resultOps; // Original, un-normalized ops (deliberate).
        foreach (var original in resultOps)
        {
            var op = original.Clone();
            if (op.Actor.Id.Length == 0) op.Actor = command.Actor.Clone();
            if (op.Lamport == 0) op.Lamport = command.Lamport;
            if (_opSet.Count > 0) op.Lamport = Math.Max(op.Lamport, _opSet[^1].Lamport);
            _opKeys.Add(OpKey(op));
            _opSet.Add(op);
            Lamport = Math.Max(Lamport, op.Lamport);
            ApplyOpIncrementally(op);
        }
        CompactIfNeeded();
        ++Generation;
        return string.Empty;
    }

    internal bool TryRollbackTail(int count)
    {
        if (count <= 0 || count > _opSet.Count) return false;
        _opSet.RemoveRange(_opSet.Count - count, count);
        _opKeys.Clear();
        _keysInitialized = false;
        Rebuild();
        ++Generation;
        return true;
    }

    /// <summary>Compact the op log when it grows past MaxOpsBeforeCompact by
    /// replacing historical ops with a single snapshot op. Rebuilding one
    /// InsertBlock per block never reduced the op count below the threshold for
    /// documents larger than it, so compaction used to run on every command.</summary>
    public void CompactIfNeeded()
    {
        if (_opSet.Count <= MaxOpsBeforeCompact) return;
        var snapshot = Document.ToJson();
        _opSet.Clear();
        _opSet.Add(new Op
        {
            Type = OpType.ApplySnapshot,
            Lamport = Lamport,
            Actor = Actor.System(),
            Payload = snapshot
        });
        _opKeys.Clear();
        _keysInitialized = false;
        _versions.Clear();
        _pendingOps.Clear();
        Rebuild();
        ++Generation;
        ++CompactionEpoch;
    }

    public string Observe(Op op)
    {
        EnsureOpKeys();
        var key = OpKey(op);
        if (_opKeys.Contains(key)) return string.Empty;
        var outOfOrder = op.Lamport <= Lamport;
        _opKeys.Add(key);
        _opSet.Add(op.Clone());
        Lamport = Math.Max(Lamport, op.Lamport);
        if (outOfOrder) Rebuild();
        else ApplyOpIncrementally(op);
        CompactIfNeeded();
        ++Generation;
        return string.Empty;
    }

    public int Merge(IEnumerable<Op> remoteOps)
    {
        EnsureOpKeys();
        var added = 0;
        foreach (var op in remoteOps)
        {
            var key = OpKey(op);
            if (_opKeys.Contains(key)) continue;
            _opKeys.Add(key);
            _opSet.Add(op.Clone());
            Lamport = Math.Max(Lamport, op.Lamport);
            ++added;
        }
        if (added > 0)
        {
            Rebuild();
            CompactIfNeeded();
            ++Generation;
        }
        return added;
    }

    private void ApplyOpIncrementally(Op op)
    {
        if (op.Type == OpType.ApplySnapshot && op.Payload is JsonObject snapObj)
        {
            var replacement = new Document();
            if (replacement.FromJson(snapObj, out _))
            {
                Document.Restore(replacement);
                _versions.Clear();
                foreach (var b in Document.Blocks)
                    _versions[b.Id] = BuildVersionedFromBlock(b, op.Lamport, op.Actor.Id);
            }
            return;
        }
        if (op.Type == OpType.InsertBlock)
        {
            InsertBlockFromOp(Document, op, _versions, createVersion: true);
            ReplayPendingFor(op.BlockId);
            return;
        }

        var index = Document.IndexOf(op.BlockId);
        if (index < 0)
        {
            // A text/metadata op can arrive before the InsertBlock it belongs to.
            // Keep it so it can be replayed once the block appears instead of
            // silently dropping the edit.
            _pendingOps.Add(op.Clone());
            return;
        }
        if (op.Type == OpType.RemoveBlock)
        {
            Document.RemoveBlock(op.BlockId);
            _versions.Remove(op.BlockId);
            _pendingOps.RemoveAll(p => string.Equals(p.BlockId, op.BlockId, StringComparison.Ordinal));
            return;
        }
        if (!_versions.TryGetValue(op.BlockId, out var v))
        {
            v = NewVersioned();
            _versions[op.BlockId] = v;
        }
        if (!ApplyVersionedField(v, op, Document)) return;
        WriteVersioned(Document, index, v);
    }

    private void ReplayPendingFor(string blockId)
    {
        if (_pendingOps.Count == 0) return;
        var ready = _pendingOps.Where(p => string.Equals(p.BlockId, blockId, StringComparison.Ordinal)).ToList();
        if (ready.Count == 0) return;
        _pendingOps.RemoveAll(p => string.Equals(p.BlockId, blockId, StringComparison.Ordinal));
        foreach (var pending in ready)
        {
            var index = Document.IndexOf(pending.BlockId);
            if (index < 0) { _pendingOps.Add(pending); continue; }
            if (!_versions.TryGetValue(pending.BlockId, out var v))
            {
                v = NewVersioned();
                _versions[pending.BlockId] = v;
            }
            if (!ApplyVersionedField(v, pending, Document)) continue;
            WriteVersioned(Document, index, v);
        }
    }

    private static void InsertBlockFromOp(Document target, Op op, Dictionary<string, Versioned> versions, bool createVersion)
    {
        if (target.FindBlock(op.BlockId) is not null) return;
        var type = BlockTypes.IsValid(op.BlockType) ? (BlockType)op.BlockType : BlockType.Paragraph;
        var metadata = op.Payload is JsonObject payload && Json.Get(payload, "metadata") is JsonObject metaObj
            ? Json.ToVariantMap(metaObj)
            : new Dictionary<string, object?>(StringComparer.Ordinal);
        var block = new Block
        {
            Id = op.BlockId,
            ParentId = op.ParentId,
            Type = type,
            HeadingLevel = type == BlockType.Heading && op.HeadingLevel <= 0 ? 1 : op.HeadingLevel,
            Text = op.FullText,
            Metadata = metadata
        };
        var row = target.Count;
        if (op.AfterId.Length > 0)
        {
            var anchor = target.IndexOf(op.AfterId);
            if (anchor >= 0) row = anchor + 1;
        }
        else if (op.Position >= 0) row = Math.Clamp(op.Position, 0, target.Count);
        target.InsertBlock(row, block);
        if (createVersion)
            versions[op.BlockId] = BuildVersionedFromOp(block, op);
    }

    private static Versioned BuildVersionedFromOp(Block block, Op op)
    {
        var version = NewVersioned();
        version.Text = FieldValue(block.Text, op.Lamport, op.Actor.Id);
        version.Type = FieldValue((int)block.Type, op.Lamport, op.Actor.Id);
        version.HeadingLevel = FieldValue(block.HeadingLevel, op.Lamport, op.Actor.Id);
        version.ParentId = FieldValue(block.ParentId, op.Lamport, op.Actor.Id);
        if (op.Payload is JsonObject payload && Json.Get(payload, "metadata") is JsonObject metadata)
            foreach (var pair in metadata)
                version.Fields[pair.Key] = FieldValue(Json.ToVariant(pair.Value), op.Lamport, op.Actor.Id);
        return version;
    }

    private static Versioned BuildVersionedFromBlock(Block block, ulong lamport, string actorId)
    {
        var version = NewVersioned();
        version.Text = FieldValue(block.Text, lamport, actorId);
        version.Type = FieldValue((int)block.Type, lamport, actorId);
        version.HeadingLevel = FieldValue(block.HeadingLevel, lamport, actorId);
        version.ParentId = FieldValue(block.ParentId, lamport, actorId);
        foreach (var pair in block.Metadata)
            version.Fields[pair.Key] = FieldValue(pair.Value, lamport, actorId);
        return version;
    }

    private static Versioned NewVersioned() => new();

    private static Field FieldValue(object? value, ulong clock, string actor)
        => new() { Value = value, HasValue = true, Clock = clock, Actor = actor };

    private bool ApplyVersionedField(Versioned version, Op op, Document target)
    {
        switch (op.Type)
        {
            case OpType.InsertText:
            case OpType.DeleteRange:
            case OpType.ReplaceRange:
                // FullText is authoritative for these ops even when it is empty;
                // deleting to nothing must overwrite the previous text.
                SetField(ref version.Text, op.FullText, op.Lamport, op.Actor.Id);
                break;
            case OpType.SetBlockType:
                SetField(ref version.Type, op.BlockType, op.Lamport, op.Actor.Id);
                SetField(ref version.HeadingLevel, op.HeadingLevel, op.Lamport, op.Actor.Id);
                break;
            case OpType.SetHeadingLevel:
                SetField(ref version.HeadingLevel, op.HeadingLevel, op.Lamport, op.Actor.Id);
                break;
            case OpType.SetAlignment:
            {
                version.Fields.TryGetValue("align", out var field);
                SetField(ref field, op.Text, op.Lamport, op.Actor.Id);
                version.Fields["align"] = field;
                break;
            }
            case OpType.SetMetadata:
                if (op.Key.Length > 0)
                {
                    version.Fields.TryGetValue(op.Key, out var field);
                    SetField(ref field, Json.ToVariant(op.Payload), op.Lamport, op.Actor.Id);
                    version.Fields[op.Key] = field;
                }
                else if (op.Payload is JsonObject obj)
                {
                    foreach (var pair in obj)
                    {
                        version.Fields.TryGetValue(pair.Key, out var field);
                        SetField(ref field, Json.ToVariant(pair.Value), op.Lamport, op.Actor.Id);
                        version.Fields[pair.Key] = field;
                    }
                }
                break;
            case OpType.SetParent:
                SetField(ref version.ParentId, op.AfterId, op.Lamport, op.Actor.Id);
                break;
            case OpType.MoveBlock:
            {
                var source = target.IndexOf(op.BlockId);
                if (source < 0) return false;
                int destination;
                if (op.AfterId.Length > 0)
                {
                    var anchor = target.IndexOf(op.AfterId);
                    if (anchor < 0) return false;
                    // Document.MoveBlock removes source before inserting at destination,
                    // shifting anchor left by 1 when source < anchor.
                    destination = source < anchor ? anchor : anchor + 1;
                }
                else destination = 0;
                if (destination >= 0 && destination < target.Count)
                    target.MoveBlock(op.BlockId, destination);
                return false; // movement is applied directly, no field write needed
            }
            default:
                return false;
        }
        return true;
    }

    private static void WriteVersioned(Document document, int index, Versioned version)
    {
        var source = document.BlockAt(index);
        if (source is null) return;
        var block = source.Clone();
        if (version.Text.HasValue) block.Text = version.Text.Value as string ?? string.Empty;
        if (version.Type.HasValue)
        {
            var rawType = Convert.ToInt32(version.Type.Value);
            if (BlockTypes.IsValid(rawType)) block.Type = (BlockType)rawType;
        }
        if (version.HeadingLevel.HasValue)
        {
            var level = Convert.ToInt32(version.HeadingLevel.Value);
            block.HeadingLevel = block.Type == BlockType.Heading ? Math.Clamp(level, 1, 6) : 0;
        }
        if (version.ParentId.HasValue) block.ParentId = version.ParentId.Value as string ?? string.Empty;
        if (version.Fields.TryGetValue("parentId", out var parentField) && parentField.HasValue)
        {
            block.ParentId = parentField.Value as string ?? string.Empty;
            block.Metadata.Remove("parentId");
        }
        foreach (var pair in version.Fields)
        {
            if (!pair.Value.HasValue || pair.Key == "parentId") continue;
            if (pair.Value.Value is null) block.Metadata.Remove(pair.Key);
            else block.Metadata[pair.Key] = pair.Value.Value;
        }
        document.SetBlock(index, block);
    }

    private void Rebuild()
    {
        _versions.Clear();
        _pendingOps.Clear();
        // Cache the identity hash once; recomputing SHA256 inside every
        // comparison made rebuilds O(N log N) hash operations.
        var ordered = _opSet.Select(o => (Op: o.Clone(), Key: OpKey(o)))
            .OrderBy(x => x, Comparer<(Op Op, string Key)>.Create((a, b) => CompareOps(a.Op, a.Key, b.Op, b.Key)))
            .Select(x => x.Op).ToList(); // stable, like std::stable_sort

        var rebuilt = new Document();
        var deferred = new List<Op>();
        // Single ordered replay. The previous version pre-inserted every
        // InsertBlock first and then skipped any later insert whose block
        // already existed, which permanently lost blocks that were removed and
        // then re-inserted (e.g. undoing a delete through the inverse-command
        // path).
        foreach (var op in ordered)
        {
            if (op.Type == OpType.ApplySnapshot && op.Payload is JsonObject snapObj)
            {
                var replacement = new Document();
                if (replacement.FromJson(snapObj, out _))
                {
                    rebuilt.Restore(replacement);
                    _versions.Clear();
                    foreach (var b in rebuilt.Blocks)
                        _versions[b.Id] = BuildVersionedFromBlock(b, op.Lamport, op.Actor.Id);
                }
                continue;
            }


            if (op.Type == OpType.InsertBlock)
            {
                if (rebuilt.FindBlock(op.BlockId) is not null) continue;
                InsertBlockFromOp(rebuilt, op, _versions, createVersion: true);
                continue;
            }
            var index = rebuilt.IndexOf(op.BlockId);
            if (index < 0) { deferred.Add(op); continue; }
            if (op.Type == OpType.RemoveBlock)
            {
                rebuilt.RemoveBlock(op.BlockId);
                _versions.Remove(op.BlockId);
                continue;
            }
            if (!_versions.TryGetValue(op.BlockId, out var v))
            {
                v = NewVersioned();
                _versions[op.BlockId] = v;
            }
            ApplyVersionedField(v, op, rebuilt);
        }

        // Repair out-of-order delivery where a block operation sorted before
        // its InsertBlock. Field clocks keep the winner deterministic.
        foreach (var op in deferred)
        {
            var index = rebuilt.IndexOf(op.BlockId);
            if (index < 0) continue;
            if (op.Type == OpType.RemoveBlock)
            {
                rebuilt.RemoveBlock(op.BlockId);
                _versions.Remove(op.BlockId);
                continue;
            }
            if (!_versions.TryGetValue(op.BlockId, out var version))
                _versions[op.BlockId] = version = NewVersioned();
            if (ApplyVersionedField(version, op, rebuilt))
                WriteVersioned(rebuilt, rebuilt.IndexOf(op.BlockId), version);
        }

        // Page metadata uses LWW per key and is replayed after the document
        // baseline so a later field update is not overwritten by a snapshot.
        for (var i = 0; i < rebuilt.Count; ++i)
            if (_versions.TryGetValue(rebuilt.Blocks[i].Id, out var version))
                WriteVersioned(rebuilt, i, version);
        Document.Restore(rebuilt);
    }

    public JsonObject Serialize() => Document.ToJson();

    public bool Load(JsonObject json, out string error) => LoadInternal(json, out error, resetLamport: true);

    public bool LoadFromHistory(JsonObject json, out string error) => LoadInternal(json, out error, resetLamport: false);

    private bool LoadInternal(JsonObject json, out string error, bool resetLamport)
    {
        if (!Document.FromJson(json, out error)) return false;
        var savedLamport = Lamport;
        Clear();
        if (!resetLamport) Lamport = savedLamport;
        var previousId = string.Empty;
        for (var row = 0; row < Document.Blocks.Count; ++row)
        {
            var block = Document.Blocks[row];
            var op = new Op
            {
                Type = OpType.InsertBlock,
                BlockId = block.Id,
                ParentId = block.ParentId,
                AfterId = previousId,
                Destination = row,
                BlockType = (int)block.Type,
                HeadingLevel = block.HeadingLevel,
                FullText = block.Text,
                Payload = block.Metadata.Count > 0
                    ? new JsonObject { ["metadata"] = Json.FromVariant(block.Metadata)?.DeepClone() }
                    : null,
                Lamport = 0,
                Actor = Actor.Import()
            };
            _opSet.Add(op);
            var version = NewVersioned();
            version.Text = FieldValue(block.Text, op.Lamport, string.Empty);
            version.Type = FieldValue((int)block.Type, op.Lamport, string.Empty);
            version.HeadingLevel = FieldValue(block.HeadingLevel, op.Lamport, string.Empty);
            version.ParentId = FieldValue(block.ParentId, op.Lamport, string.Empty);
            foreach (var pair in block.Metadata)
                version.Fields[pair.Key] = FieldValue(pair.Value, op.Lamport, string.Empty);
            _versions[block.Id] = version;
            previousId = block.Id;
        }
        // Preserve the complete imported document baseline, including page
        // metadata that has no block-level insertion representation.
        _opSet.Add(new Op
        {
            Type = OpType.ApplySnapshot,
            Lamport = 0,
            Actor = Actor.Import(),
            Payload = Document.ToJson()
        });
        ++Generation;
        ++CompactionEpoch;
        return true;
    }

    public void Clear()
    {
        _opSet.Clear();
        _opKeys.Clear();
        _versions.Clear();
        _pendingOps.Clear();
        _keysInitialized = false;
        Lamport = 0;
        ++Generation;
    }
}
