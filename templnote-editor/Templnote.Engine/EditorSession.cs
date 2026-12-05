using System.Text.Json.Nodes;

namespace Templnote.Engine;

public sealed class EditorSession
{
    private const int MaxHistory = 200;
    private const long CoalesceWindowMs = 1200;

    private sealed class HistoryEntry
    {
        public JsonObject? BeforeSnapshot { get; set; }
        public JsonObject? AfterSnapshot { get; set; }
        public List<Command> ForwardCommands { get; } = new();
        public List<Command> InverseCommands { get; } = new();
        public List<Op> ForwardOps { get; } = new();
        public List<Op> InverseOps { get; } = new();
        public Selection BeforeSelection { get; init; } = new();
        public Selection AfterSelection { get; set; } = new();
        public int RevisionBefore { get; init; }
        public int RevisionAfter { get; set; }
        public long TimestampMs { get; set; }
        public string? CoalesceBlockId { get; set; }
        public string? LastText { get; set; }
        public bool Coalesceable { get; set; }
        public int CrdtOpCount { get; set; }
        public int CompactionEpoch { get; set; }
        public bool RemoteInterleaved { get; set; }
    }

    private readonly LinkedList<HistoryEntry> _undo = new();
    private readonly LinkedList<HistoryEntry> _redo = new();
    private readonly IDocumentState _defaultState = new JsonDocumentState();
    private IDocumentState _state;
    private Actor _actor = Actor.Human();
    private Selection _selection = new();
    private int _revision;
    private CapabilityGate? _gate;
    private int _groupDepth;
    private HistoryEntry? _activeGroup;

    public event Action<Patch>? PatchApplied;
    public event Action<Patch>? RemoteApplied;
    public event Action<int>? RevisionChanged;
    public event Action<Selection>? SelectionChanged;
    public event Action? HistoryChanged;
    public event Action? DocumentReplaced;

    public EditorSession() => _state = _defaultState;

    public IDocumentState DocumentState => _state;
    public Document Document => _state.Document;
    public Actor Actor { get => _actor; set => _actor = value; }
    public CapabilityGate? CapabilityGate { get => _gate; set => _gate = value; }
    public int Revision => _revision;
    public ulong Lamport => _state.Lamport;
    public Selection Selection => _selection.Clone();
    public bool CanUndo => _undo.Count > 0;
    public bool CanRedo => _redo.Count > 0;

    public void BeginUndoGroup()
    {
        if (_groupDepth == 0)
        {
            _activeGroup = new HistoryEntry
            {
                BeforeSelection = _selection.Clone(),
                RevisionBefore = _revision,
                TimestampMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds()
            };
        }
        _groupDepth++;
    }

    public void EndUndoGroup()
    {
        if (_groupDepth <= 0) return;
        _groupDepth--;
        if (_groupDepth > 0 || _activeGroup is null) return;

        var group = _activeGroup;
        _activeGroup = null;
        if (group.ForwardCommands.Count == 0 && group.BeforeSnapshot is null) return;

        group.AfterSelection = _selection.Clone();
        group.RevisionAfter = _revision;
        group.Coalesceable = false;
        PushHistory(group);
    }

    public void BreakUndoCoalesce()
    {
        if (_undo.Last is not null)
            _undo.Last.Value.Coalesceable = false;
    }

    private static void Stamp(Command command, Actor actor, ulong lamport)
    {
        if (command.Actor.Id.Length == 0) command.Actor = actor.Clone();
        command.Lamport = Math.Max(command.Lamport, lamport + 1);
    }

    public Result<Patch> Apply(Command original) => Apply(original, coalesce: false);

    public Result<Patch> Apply(Command original, bool coalesce)
    {
        var command = original.Clone();
        Stamp(command, _actor, Lamport);

        if (_gate is not null && !_gate.Allows(command, out var reason))
            return Result<Patch>.Failure(reason);

        var beforeSelection = _selection.Clone();
        var revisionBefore = _revision;
        var beforeSnapshot = command.Type == Command.CommandType.ApplyJson ? _state.Serialize() : null;
        var preState = CapturePreState(command);
        var prevOpCount = (_state as CrdtDocumentState)?.OpSetPeek().Count ?? 0;

        var error = _state.Apply(command, out var ops);
        if (error.Length > 0) return Result<Patch>.Failure(error);

        var postOpCount = (_state as CrdtDocumentState)?.OpSetPeek().Count ?? 0;
        var addedCrdtOps = Math.Max(0, postOpCount - prevOpCount);

        var patch = new Patch
        {
            Revision = _revision + 1,
            Ops = ops,
            Actor = command.Actor.Clone(),
            Lamport = command.Lamport,
            TimestampMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds(),
            Before = beforeSelection.Clone(),
            After = _selection.Clone()
        };

        UpdatePatchSelection(command, ops, patch);

        _revision++;
        patch.Revision = _revision;
        _state.Lamport = Math.Max(_state.Lamport, command.Lamport);
        _selection = patch.After.Clone();

        var afterSnapshot = command.Type == Command.CommandType.ApplyJson ? _state.Serialize() : null;
        var (forwardCmds, inverseCmds, inverseOps) = BuildStepCommands(command, ops, preState);

        if (_activeGroup is not null)
        {
            if (beforeSnapshot is not null && _activeGroup.BeforeSnapshot is null)
                _activeGroup.BeforeSnapshot = beforeSnapshot;
            if (afterSnapshot is not null)
                _activeGroup.AfterSnapshot = afterSnapshot;
            _activeGroup.ForwardCommands.AddRange(forwardCmds);
            _activeGroup.InverseCommands.InsertRange(0, inverseCmds);
            _activeGroup.ForwardOps.AddRange(ops.Select(o => o.Clone()));
            _activeGroup.InverseOps.InsertRange(0, inverseOps);
            _activeGroup.CrdtOpCount += addedCrdtOps;
            _activeGroup.AfterSelection = _selection.Clone();
            _activeGroup.RevisionAfter = _revision;
        }
        else if (coalesce && TryCoalesceTyping(command, inverseCmds, ops, inverseOps, addedCrdtOps, patch.TimestampMs))
        {
            // Merged into the top undo entry.
        }
        else
        {
            var entry = new HistoryEntry
            {
                BeforeSnapshot = beforeSnapshot,
                AfterSnapshot = afterSnapshot,
                BeforeSelection = beforeSelection,
                AfterSelection = _selection.Clone(),
                RevisionBefore = revisionBefore,
                RevisionAfter = _revision,
                TimestampMs = patch.TimestampMs,
                CrdtOpCount = addedCrdtOps,
                CompactionEpoch = (_state as CrdtDocumentState)?.CompactionEpoch ?? 0,
                Coalesceable = coalesce && IsTextEdit(command.Type),
                CoalesceBlockId = coalesce && IsTextEdit(command.Type) ? command.BlockId : null,
                LastText = coalesce && IsTextEdit(command.Type) ? _state.Document.FindBlock(command.BlockId)?.Text : null
            };
            entry.ForwardCommands.AddRange(forwardCmds);
            entry.InverseCommands.AddRange(inverseCmds);
            entry.ForwardOps.AddRange(ops.Select(o => o.Clone()));
            entry.InverseOps.AddRange(inverseOps);
            PushHistory(entry);
        }

        PatchApplied?.Invoke(patch);
        RevisionChanged?.Invoke(_revision);
        SelectionChanged?.Invoke(_selection);
        return Result<Patch>.Success(patch);
    }

    private static bool IsTextEdit(Command.CommandType type)
        => type is Command.CommandType.InsertText
            or Command.CommandType.DeleteRange
            or Command.CommandType.ReplaceRange
            or Command.CommandType.SetText;

    private bool TryCoalesceTyping(
        Command command,
        List<Command> inverseCmds,
        List<Op> ops,
        List<Op> inverseOps,
        int addedCrdtOps,
        long timestampMs)
    {
        if (!IsTextEdit(command.Type) || _undo.Last is null) return false;
        // After an undo, typing must start a fresh history entry; coalescing into
        // the pre-undo entry would silently discard the redo stack.
        if (_redo.Count != 0) return false;
        var top = _undo.Last.Value;
        if (!top.Coalesceable || top.RemoteInterleaved) return false;
        if (top.RevisionAfter != _revision - 1) return false;
        if (!string.Equals(top.CoalesceBlockId, command.BlockId, StringComparison.Ordinal)) return false;
        if (timestampMs - top.TimestampMs > CoalesceWindowMs) return false;

        var newText = _state.Document.FindBlock(command.BlockId)?.Text ?? string.Empty;
        var prevText = top.LastText ?? string.Empty;
        if (ShouldBreakCoalesceOnBoundary(prevText, newText)) return false;

        // Replace forward command with a single SetText to the latest text so
        // Redo jumps directly to the end of the coalesced burst, while prepending
        // inverseCmds so InverseCommands restores the pre-burst text in order.
        top.ForwardCommands.Clear();
        top.ForwardCommands.Add(new Command
        {
            Type = Command.CommandType.SetText,
            BlockId = command.BlockId,
            Text = newText
        });
        top.InverseCommands.InsertRange(0, inverseCmds);
        top.ForwardOps.AddRange(ops.Select(o => o.Clone()));
        top.InverseOps.InsertRange(0, inverseOps);
        top.AfterSelection = _selection.Clone();
        top.RevisionAfter = _revision;
        top.TimestampMs = timestampMs;
        top.LastText = newText;
        top.CrdtOpCount += addedCrdtOps;
        _redo.Clear();
        HistoryChanged?.Invoke();
        return true;
    }

    private static bool ShouldBreakCoalesceOnBoundary(string prevText, string newText)
    {
        if (prevText.Length == 0 || newText.Length == 0) return false;
        // Break when switching from typing to deleting or vice versa, or on
        // inserting whitespace after non-whitespace (word boundary).
        var grew = newText.Length > prevText.Length;
        var shrank = newText.Length < prevText.Length;
        if (!grew && !shrank) return true;
        if (grew && newText.Length - prevText.Length == 1)
        {
            var last = newText[^1];
            var prevLast = prevText[^1];
            if (char.IsWhiteSpace(last) && !char.IsWhiteSpace(prevLast)) return true;
        }
        return false;
    }

    private void UpdatePatchSelection(Command command, List<Op> ops, Patch patch)
    {
        if (command.Type == Command.CommandType.SetText)
        {
            var len = _state.Document.FindBlock(command.BlockId)?.Text.Length ?? 0;
            if (patch.After.BlockId == command.BlockId)
            {
                patch.After.Anchor = Math.Clamp(patch.After.Anchor, 0, len);
                patch.After.Head = Math.Clamp(patch.After.Head, 0, len);
            }
            return;
        }

        if (command.Type == Command.CommandType.MergeWithPrevious && ops.Count > 0 && ops[0].Type == Op.OpType.ReplaceRange)
        {
            patch.After.BlockId = ops[0].BlockId;
            patch.After.Anchor = patch.After.Head = ops[0].Length;
            return;
        }
        if (command.Type == Command.CommandType.ToggleFormat && ops.Count > 0 && ops[0].Type == Op.OpType.ReplaceRange)
        {
            var oldText = ops[0].Payload is JsonValue pv && pv.TryGetValue<string>(out var s) ? s : string.Empty;
            var formatted = Commands.ToggleFormat(oldText, command.Start, command.End, command.Format);
            if (formatted.Ok)
            {
                patch.After.BlockId = command.BlockId;
                patch.After.Anchor = formatted.Start;
                patch.After.Head = formatted.End;
                return;
            }
        }

        foreach (var op in ops)
        {
            switch (op.Type)
            {
                case Op.OpType.InsertText:
                    patch.After.BlockId = op.BlockId;
                    patch.After.Anchor = patch.After.Head = op.Position + op.Text.Length;
                    break;
                case Op.OpType.DeleteRange:
                    patch.After.BlockId = op.BlockId;
                    patch.After.Anchor = patch.After.Head = op.Position;
                    break;
                case Op.OpType.ReplaceRange:
                    patch.After.BlockId = op.BlockId;
                    patch.After.Anchor = patch.After.Head = op.Position + op.Text.Length;
                    break;
                case Op.OpType.InsertBlock:
                    patch.After.BlockId = op.BlockId;
                    patch.After.Anchor = patch.After.Head = 0;
                    break;
                case Op.OpType.RemoveBlock:
                    patch.After = new Selection();
                    break;
            }
        }
    }

    private sealed class PreCommandState
    {
        public string BlockText { get; init; } = string.Empty;
        public int BlockRow { get; init; } = -1;
        public Block? BlockClone { get; init; }
        public Block? PreviousBlockClone { get; init; }
        public int OldSiblingIndex { get; init; } = -1;
    }

    private PreCommandState CapturePreState(Command command)
    {
        var doc = _state.Document;
        var block = command.BlockId.Length > 0 ? doc.FindBlock(command.BlockId) : null;
        var row = command.BlockId.Length > 0 ? doc.IndexOf(command.BlockId) : -1;
        var siblingIndex = -1;
        if (command.Type == Command.CommandType.MoveBlockToParent && block is not null)
        {
            var siblings = doc.Blocks.Where(b => string.Equals(b.ParentId, block.ParentId, StringComparison.Ordinal)).ToList();
            siblingIndex = siblings.FindIndex(b => string.Equals(b.Id, block.Id, StringComparison.Ordinal));
        }

        return new PreCommandState
        {
            BlockText = block?.Text ?? string.Empty,
            BlockRow = row,
            BlockClone = block is not null && command.Type is Command.CommandType.RemoveBlock
                or Command.CommandType.MergeWithPrevious
                or Command.CommandType.SetBlockType
                or Command.CommandType.SetAlignment
                or Command.CommandType.SetMetadata
                or Command.CommandType.SetChecked
                or Command.CommandType.SetCalloutType
                or Command.CommandType.SetCodeLanguage
                or Command.CommandType.SetImageSource
                or Command.CommandType.SetImageWidthRatio
                or Command.CommandType.ToggleSpan
                or Command.CommandType.SetSpans
                or Command.CommandType.MoveBlockToParent
                ? block.Clone()
                : null,
            PreviousBlockClone = command.Type == Command.CommandType.MergeWithPrevious && row > 0
                ? doc.BlockAt(row - 1)?.Clone()
                : null,
            OldSiblingIndex = siblingIndex
        };
    }

    private static Command BuildInsertCommandFromBlock(Block block, int row)
    {
        var cmd = Command.InsertBlock(string.Empty, (int)block.Type, block.Text);
        cmd.BlockId = block.Id;
        cmd.Position = row;
        cmd.HeadingLevel = block.HeadingLevel;
        cmd.Metadata = new Dictionary<string, object?>(block.Metadata, StringComparer.Ordinal);
        if (block.ParentId.Length > 0) cmd.Metadata["parentId"] = block.ParentId;
        return cmd;
    }

    private (List<Command> Forward, List<Command> Inverse, List<Op> InverseOps) BuildStepCommands(
        Command command,
        List<Op> ops,
        PreCommandState pre)
    {
        var forward = new List<Command>();
        var inverse = new List<Command>();
        var inverseOps = new List<Op>();

        switch (command.Type)
        {
            case Command.CommandType.InsertText:
                forward.Add(command.Clone());
                inverse.Add(Command.DeleteRange(command.BlockId, command.Position, command.Position + command.Text.Length));
                inverseOps.Add(new Op { Type = Op.OpType.DeleteRange, BlockId = command.BlockId, Position = command.Position, Length = command.Text.Length, FullText = pre.BlockText });
                break;

            case Command.CommandType.DeleteRange:
            {
                var removed = pre.BlockText.Substring(command.Start, command.End - command.Start);
                forward.Add(command.Clone());
                inverse.Add(Command.InsertText(command.BlockId, command.Start, removed));
                inverseOps.Add(new Op { Type = Op.OpType.InsertText, BlockId = command.BlockId, Position = command.Start, Text = removed, FullText = pre.BlockText });
                break;
            }

            case Command.CommandType.ReplaceRange:
            {
                var removed = pre.BlockText.Substring(command.Start, command.End - command.Start);
                forward.Add(command.Clone());
                inverse.Add(Command.ReplaceRange(command.BlockId, command.Start, command.Start + command.Text.Length, removed));
                inverseOps.Add(new Op { Type = Op.OpType.ReplaceRange, BlockId = command.BlockId, Position = command.Start, Length = command.Text.Length, Text = removed, FullText = pre.BlockText });
                break;
            }

            case Command.CommandType.SetText:
            case Command.CommandType.ToggleFormat:
            {
                var afterText = _state.Document.FindBlock(command.BlockId)?.Text ?? string.Empty;
                forward.Add(Command.SetText(command.BlockId, afterText));
                inverse.Add(Command.SetText(command.BlockId, pre.BlockText));
                inverseOps.Add(new Op { Type = Op.OpType.ReplaceRange, BlockId = command.BlockId, Position = 0, Length = afterText.Length, Text = pre.BlockText, FullText = pre.BlockText });
                break;
            }

            case Command.CommandType.InsertBlock:
            {
                var createdId = ops.FirstOrDefault(o => o.Type == Op.OpType.InsertBlock)?.BlockId ?? string.Empty;
                var created = createdId.Length > 0 ? _state.Document.FindBlock(createdId) : null;
                var createdRow = createdId.Length > 0 ? _state.Document.IndexOf(createdId) : -1;
                if (created is not null)
                {
                    forward.Add(BuildInsertCommandFromBlock(created, createdRow));
                    inverse.Add(new Command { Type = Command.CommandType.RemoveBlock, BlockId = createdId });
                    inverseOps.Add(new Op { Type = Op.OpType.RemoveBlock, BlockId = createdId, Position = createdRow });
                }
                break;
            }

            case Command.CommandType.RemoveBlock:
                forward.Add(command.Clone());
                if (pre.BlockClone is not null)
                {
                    inverse.Add(BuildInsertCommandFromBlock(pre.BlockClone, pre.BlockRow));
                    inverseOps.Add(new Op { Type = Op.OpType.InsertBlock, BlockId = pre.BlockClone.Id, Position = pre.BlockRow, BlockType = (int)pre.BlockClone.Type, HeadingLevel = pre.BlockClone.HeadingLevel, Text = pre.BlockClone.Text, FullText = pre.BlockClone.Text });
                }
                break;

            case Command.CommandType.SplitBlock:
            {
                var newId = ops.FirstOrDefault(o => o.Type == Op.OpType.InsertBlock)?.BlockId ?? string.Empty;
                var created = newId.Length > 0 ? _state.Document.FindBlock(newId) : null;
                var createdRow = newId.Length > 0 ? _state.Document.IndexOf(newId) : -1;
                var sourceAfter = _state.Document.FindBlock(command.BlockId)?.Text ?? string.Empty;
                forward.Add(Command.SetText(command.BlockId, sourceAfter));
                if (created is not null)
                    forward.Add(BuildInsertCommandFromBlock(created, createdRow));

                if (newId.Length > 0)
                {
                    inverse.Add(new Command { Type = Command.CommandType.RemoveBlock, BlockId = newId });
                    inverseOps.Add(new Op { Type = Op.OpType.RemoveBlock, BlockId = newId, Position = createdRow });
                }
                inverse.Add(Command.SetText(command.BlockId, pre.BlockText));
                inverseOps.Add(new Op { Type = Op.OpType.ReplaceRange, BlockId = command.BlockId, Position = 0, Length = sourceAfter.Length, Text = pre.BlockText, FullText = pre.BlockText });
                break;
            }

            case Command.CommandType.MergeWithPrevious:
            {
                forward.Add(command.Clone());
                if (pre.PreviousBlockClone is not null)
                {
                    inverse.Add(Command.SetText(pre.PreviousBlockClone.Id, pre.PreviousBlockClone.Text));
                    inverseOps.Add(new Op { Type = Op.OpType.ReplaceRange, BlockId = pre.PreviousBlockClone.Id, Position = 0, Length = _state.Document.FindBlock(pre.PreviousBlockClone.Id)?.Text.Length ?? 0, Text = pre.PreviousBlockClone.Text, FullText = pre.PreviousBlockClone.Text });
                }
                if (pre.BlockClone is not null)
                {
                    inverse.Add(BuildInsertCommandFromBlock(pre.BlockClone, pre.BlockRow));
                    inverseOps.Add(new Op { Type = Op.OpType.InsertBlock, BlockId = pre.BlockClone.Id, Position = pre.BlockRow, BlockType = (int)pre.BlockClone.Type, HeadingLevel = pre.BlockClone.HeadingLevel, Text = pre.BlockClone.Text, FullText = pre.BlockClone.Text });
                }
                break;
            }

            case Command.CommandType.SetBlockType:
                forward.Add(command.Clone());
                if (pre.BlockClone is not null)
                {
                    var currentBlock = Document.FindBlock(command.BlockId);
                    if (currentBlock is not null)
                    {
                        var removedMeta = new Dictionary<string, object?>(StringComparer.Ordinal);
                        foreach (var key in currentBlock.Metadata.Keys)
                        {
                            if (!pre.BlockClone.Metadata.ContainsKey(key))
                                removedMeta[key] = null;
                        }
                        if (removedMeta.Count > 0)
                            inverse.Add(new Command { Type = Command.CommandType.SetMetadata, BlockId = command.BlockId, Metadata = removedMeta });
                    }
                    inverse.Add(Command.SetBlockType(command.BlockId, (int)pre.BlockClone.Type, pre.BlockClone.HeadingLevel));
                    inverseOps.Add(new Op { Type = Op.OpType.SetBlockType, BlockId = command.BlockId, BlockType = (int)pre.BlockClone.Type, HeadingLevel = pre.BlockClone.HeadingLevel });
                }
                break;

            case Command.CommandType.SetAlignment:
                forward.Add(command.Clone());
                if (pre.BlockClone is not null)
                {
                    var oldAlign = pre.BlockClone.Metadata.TryGetValue("align", out var val) ? val as string ?? "left" : "left";
                    inverse.Add(new Command { Type = Command.CommandType.SetAlignment, BlockId = command.BlockId, Alignment = oldAlign });
                    inverseOps.Add(new Op { Type = Op.OpType.SetAlignment, BlockId = command.BlockId, Text = oldAlign });
                }
                break;

            case Command.CommandType.SetChecked:
            case Command.CommandType.SetCalloutType:
            case Command.CommandType.SetCodeLanguage:
            case Command.CommandType.SetImageSource:
            case Command.CommandType.SetImageWidthRatio:
            case Command.CommandType.ToggleSpan:
            case Command.CommandType.SetSpans:
            case Command.CommandType.SetMetadata:
            {
                forward.Add(command.Clone());
                if (pre.BlockClone is not null)
                {
                    var current = _state.Document.FindBlock(command.BlockId);
                    var restore = new Dictionary<string, object?>(StringComparer.Ordinal);
                    foreach (var pair in pre.BlockClone.Metadata)
                        restore[pair.Key] = pair.Value;
                    if (current is not null)
                    {
                        foreach (var key in current.Metadata.Keys)
                            if (!pre.BlockClone.Metadata.ContainsKey(key))
                                restore[key] = null;
                        if (current.ParentId != pre.BlockClone.ParentId)
                            restore["parentId"] = pre.BlockClone.ParentId;
                    }
                    inverse.Add(new Command
                    {
                        Type = Command.CommandType.SetMetadata,
                        BlockId = command.BlockId,
                        Metadata = restore
                    });
                    inverseOps.Add(new Op { Type = Op.OpType.SetMetadata, BlockId = command.BlockId, Payload = Json.FromVariant(restore) });
                }
                break;
            }

            case Command.CommandType.MoveBlock:
                forward.Add(command.Clone());
                inverse.Add(new Command { Type = Command.CommandType.MoveBlock, BlockId = command.BlockId, Destination = pre.BlockRow });
                inverseOps.Add(new Op { Type = Op.OpType.MoveBlock, BlockId = command.BlockId, Destination = pre.BlockRow });
                break;

            case Command.CommandType.MoveBlockToParent:
                forward.Add(command.Clone());
                if (pre.BlockClone is not null)
                {
                    inverse.Add(new Command
                    {
                        Type = Command.CommandType.MoveBlockToParent,
                        BlockId = command.BlockId,
                        AfterId = pre.BlockClone.ParentId,
                        Destination = Math.Max(0, pre.OldSiblingIndex)
                    });
                    inverseOps.Add(new Op { Type = Op.OpType.SetParent, BlockId = command.BlockId, AfterId = pre.BlockClone.ParentId });
                }
                break;
        }

        return (forward, inverse, inverseOps);
    }

    public bool CanApply(Command original, out string reason)
    {
        reason = string.Empty;
        var command = original.Clone();
        if (command.Actor.Id.Length == 0) command.Actor = _actor.Clone();
        if (_gate is not null && !_gate.Allows(command, out reason)) return false;
        reason = Commands.Validate(_state.Document, command);
        return reason.Length == 0;
    }

    public Result<Patch> ApplyRemote(Patch patch)
    {
        if (_gate is not null)
        {
            var probe = new Command { Type = Command.CommandType.SetChecked, Actor = patch.Actor.Clone() };
            if (!_gate.Allows(probe, out var reason))
                return Result<Patch>.Failure(reason);
            foreach (var op in patch.Ops)
            {
                var opProbe = new Command { Type = Command.CommandType.SetChecked, Actor = op.Actor.Clone() };
                if (!_gate.Allows(opProbe, out var opReason))
                    return Result<Patch>.Failure(opReason);
            }
        }

        var rollbackSnapshot = patch.Ops.Count > 1 ? _state.Serialize() : null;
        foreach (var op in patch.Ops)
        {
            var error = _state.Observe(op);
            if (error.Length > 0)
            {
                if (rollbackSnapshot is not null)
                    _state.LoadFromHistory(rollbackSnapshot, out _);
                return Result<Patch>.Failure("Remote op failed: " + error);
            }
        }

        _revision++;
        var local = patch.Clone();
        local.Revision = _revision;
        _state.Lamport = Math.Max(Lamport, patch.Lamport);
        // Mark the top undo entry (and any open undo group) so we do not roll back CRDT tail ops past a remote op.
        if (_activeGroup is not null)
            _activeGroup.RemoteInterleaved = true;
        if (_undo.Last is not null)
        {
            _undo.Last.Value.RemoteInterleaved = true;
            _undo.Last.Value.Coalesceable = false;
        }

        RemoteApplied?.Invoke(local);
        RevisionChanged?.Invoke(_revision);
        return Result<Patch>.Success(local);
    }

    private void PushHistory(HistoryEntry entry)
    {
        _undo.AddLast(entry);
        while (_undo.Count > MaxHistory) _undo.RemoveFirst();
        _redo.Clear();
        HistoryChanged?.Invoke();
    }

    private void NotifyHistoryPatch(List<Op> ops, Selection before, Selection after)
    {
        var patch = new Patch
        {
            Revision = _revision,
            Ops = ops.Select(o => o.Clone()).ToList(),
            Actor = _actor.Clone(),
            Lamport = _state.Lamport,
            TimestampMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds(),
            Before = before.Clone(),
            After = after.Clone()
        };
        PatchApplied?.Invoke(patch);
    }

    public bool Undo()
    {
        if (_gate is not null && !_gate.Allows(new Command { Type = Command.CommandType.SetChecked, Actor = _actor.Clone() }, out _))
            return false;
        if (_undo.Count == 0) return false;
        var entry = _undo.Last!.Value;
        entry.Coalesceable = false;

        List<Op> emittedOps;
        if (entry.BeforeSnapshot is not null)
        {
            if (!_state.LoadFromHistory(entry.BeforeSnapshot, out _)) return false;
            emittedOps = entry.InverseOps;
        }
        else if (_state is CrdtDocumentState crdt && !entry.RemoteInterleaved &&
                 entry.CrdtOpCount > 0 && entry.CompactionEpoch == crdt.CompactionEpoch &&
                 crdt.TryRollbackTail(entry.CrdtOpCount))
        {
            emittedOps = entry.InverseOps;
        }
        else
        {
            var rollbackSnapshot = entry.InverseCommands.Count > 1 ? _state.Serialize() : null;
            emittedOps = new List<Op>();
            foreach (var rawCmd in entry.InverseCommands)
            {
                var cmd = rawCmd.Clone();
                Stamp(cmd, _actor, Lamport);
                if (_state.Apply(cmd, out var ops).Length > 0)
                {
                    if (rollbackSnapshot is not null)
                        _state.LoadFromHistory(rollbackSnapshot, out _);
                    return false;
                }
                _state.Lamport = Math.Max(_state.Lamport, cmd.Lamport);
                emittedOps.AddRange(ops);
            }
        }

        _undo.RemoveLast();
        _redo.AddLast(entry);
        _revision = entry.RevisionBefore;
        _selection = entry.BeforeSelection.Clone();
        NotifyHistoryPatch(emittedOps, entry.AfterSelection, _selection);
        RevisionChanged?.Invoke(_revision);
        SelectionChanged?.Invoke(_selection);
        HistoryChanged?.Invoke();
        return true;
    }

    public bool Redo()
    {
        if (_gate is not null && !_gate.Allows(new Command { Type = Command.CommandType.SetChecked, Actor = _actor.Clone() }, out _))
            return false;
        if (_redo.Count == 0) return false;
        var entry = _redo.Last!.Value;

        List<Op> emittedOps;
        if (entry.AfterSnapshot is not null)
        {
            if (!_state.LoadFromHistory(entry.AfterSnapshot, out _)) return false;
            emittedOps = entry.ForwardOps;
        }
        else
        {
            var rollbackSnapshot = entry.ForwardCommands.Count > 1 ? _state.Serialize() : null;
            var prevOpCount = (_state as CrdtDocumentState)?.OpSetPeek().Count ?? 0;
            emittedOps = new List<Op>();
            foreach (var rawCmd in entry.ForwardCommands)
            {
                var cmd = rawCmd.Clone();
                Stamp(cmd, _actor, Lamport);
                if (_state.Apply(cmd, out var ops).Length > 0)
                {
                    if (rollbackSnapshot is not null)
                        _state.LoadFromHistory(rollbackSnapshot, out _);
                    return false;
                }
                _state.Lamport = Math.Max(_state.Lamport, cmd.Lamport);
                emittedOps.AddRange(ops);
            }
            var postOpCount = (_state as CrdtDocumentState)?.OpSetPeek().Count ?? 0;
            entry.CrdtOpCount = Math.Max(0, postOpCount - prevOpCount);
            entry.CompactionEpoch = (_state as CrdtDocumentState)?.CompactionEpoch ?? 0;
            entry.RemoteInterleaved = false;
        }

        _redo.RemoveLast();
        _undo.AddLast(entry);
        _revision = entry.RevisionAfter;
        _selection = entry.AfterSelection.Clone();
        NotifyHistoryPatch(emittedOps, entry.BeforeSelection, _selection);
        RevisionChanged?.Invoke(_revision);
        SelectionChanged?.Invoke(_selection);
        HistoryChanged?.Invoke();
        return true;
    }

    public void ClearHistory()
    {
        _undo.Clear();
        _redo.Clear();
        _activeGroup = null;
        _groupDepth = 0;
        HistoryChanged?.Invoke();
    }

    private sealed record HistorySnapshot(List<HistoryEntry> Undo, List<HistoryEntry> Redo);

    /// <summary>Capture undo/redo state so a document reload (for example when
    /// cancelling a stream) can restore it instead of silently losing it.</summary>
    public object CaptureHistory() => new HistorySnapshot(_undo.ToList(), _redo.ToList());

    public void RestoreHistory(object? snapshot)
    {
        if (snapshot is not HistorySnapshot saved) return;
        _undo.Clear();
        _redo.Clear();
        foreach (var entry in saved.Undo) _undo.AddLast(entry);
        foreach (var entry in saved.Redo) _redo.AddLast(entry);
        HistoryChanged?.Invoke();
    }

    public void SetSelection(Selection selection)
    {
        if (_selection.SameAs(selection)) return;
        _selection = selection.Clone();
        SelectionChanged?.Invoke(_selection);
    }

    public void UpdateLatestAfterSelection(Selection selection)
    {
        SetSelection(selection);
        if (_undo.Last is not null && _redo.Count == 0 && _undo.Last.Value.RevisionAfter == _revision)
            _undo.Last.Value.AfterSelection = selection.Clone();
    }

    public JsonObject ToJson() => _state.Serialize();
    public string DocumentJson() => Json.Serialize(_state.Serialize());

    public bool LoadJson(JsonObject json, out string error)
    {
        if (_gate is not null && !_gate.Allows(new Command { Type = Command.CommandType.ApplyJson, Actor = _actor.Clone() }, out error))
            return false;
        if (!_state.Load(json, out error)) return false;
        _revision = 0;
        _selection = new Selection();
        ClearHistory();
        DocumentReplaced?.Invoke();
        RevisionChanged?.Invoke(0);
        return true;
    }

    public bool LoadUtf8Json(ReadOnlySpan<byte> utf8Json, out int tnRevision, out ulong tnLamport, out string error)
    {
        tnRevision = 0;
        tnLamport = 0;
        if (_gate is not null && !_gate.Allows(new Command { Type = Command.CommandType.ApplyJson, Actor = _actor.Clone() }, out error))
            return false;
        JsonObject? parsed;
        try { parsed = JsonNode.Parse(utf8Json) as JsonObject; }
        catch (System.Text.Json.JsonException ex) { error = ex.Message; return false; }
        if (parsed is null) { error = "Invalid document JSON."; return false; }
        tnRevision = Json.Int(Json.Get(parsed, "tnRevision"));
        tnLamport = Json.ULong(Json.Get(parsed, "tnLamport"));
        // Route through IDocumentState.Load so CRDT state (op set/versions) is
        // rebuilt. Writing Document directly left a CrdtDocumentState with a
        // stale op log, so the next merge/rebuild dropped the loaded blocks.
        if (!_state.Load(parsed, out error))
            return false;
        _state.Lamport = tnLamport;
        _revision = 0;
        _selection = new Selection();
        ClearHistory();
        DocumentReplaced?.Invoke();
        RevisionChanged?.Invoke(0);
        return true;
    }

    public void SetDocumentState(IDocumentState? state)
    {
        if (state is null || ReferenceEquals(state, _state)) return;
        if (!ReferenceEquals(_state, _defaultState) && _state is IDisposable disposable) disposable.Dispose();
        _state = state;
        DocumentReplaced?.Invoke();
    }
}
