using System.Text.Json.Nodes;
using Templnote.Engine;
using Xunit;
using static Templnote.Engine.Command;
using static Templnote.Engine.Op;

namespace Templnote.Engine.Tests;

public class EngineTests
{
    private static JsonObject EmptyDoc(string text = "Hello world") => new()
    {
        ["format"] = "templnote",
        ["version"] = 1,
        ["blocks"] = new JsonArray
        {
            new JsonObject { ["id"] = "b1", ["type"] = "paragraph", ["text"] = text }
        }
    };

    private static EditorSession SessionWith(string text = "Hello world")
    {
        var session = new EditorSession();
        Assert.True(session.LoadJson(EmptyDoc(text), out _));
        return session;
    }

    private static string TextOf(EditorSession session, string id = "b1")
        => session.Document.FindBlock(id)?.Text ?? string.Empty;

    [Fact]
    public void NestedBlockMoveReparentsAndReorders()
    {
        var session = new EditorSession();
        var doc = new JsonObject
        {
            ["format"] = "templnote",
            ["version"] = 1,
            ["blocks"] = new JsonArray
            {
                new JsonObject { ["id"] = "cols", ["type"] = "columns", ["text"] = "" },
                new JsonObject { ["id"] = "col1", ["type"] = "column", ["text"] = "", ["parentId"] = "cols" },
                new JsonObject { ["id"] = "p1", ["type"] = "paragraph", ["text"] = "one", ["parentId"] = "col1" },
                new JsonObject { ["id"] = "col2", ["type"] = "column", ["text"] = "", ["parentId"] = "cols" },
                new JsonObject { ["id"] = "p2", ["type"] = "paragraph", ["text"] = "two", ["parentId"] = "col2" }
            }
        };
        Assert.True(session.LoadJson(doc, out _));

        var moved = session.Apply(new Command
        {
            Type = Command.CommandType.MoveBlockToParent,
            BlockId = "p1", AfterId = "col2", Destination = 0
        });
        Assert.True(moved.Ok, moved.Error);
        var blocks = session.ToJson()["blocks"]!.AsArray();
        var ids = blocks.Select(b => Json.Str(Json.Get(b as JsonObject, "id"))).ToArray();
        Assert.Equal(new[] { "cols", "col1", "col2", "p1", "p2" }, ids);
        Assert.Equal("col2", Json.Str(Json.Get(blocks[3] as JsonObject, "parentId")));

        var toTop = session.Apply(new Command
        {
            Type = Command.CommandType.MoveBlockToParent,
            BlockId = "p2", AfterId = "", Destination = 0
        });
        Assert.True(toTop.Ok, toTop.Error);
        blocks = session.ToJson()["blocks"]!.AsArray();
        Assert.Equal("p2", Json.Str(Json.Get(blocks[0] as JsonObject, "id")));
        Assert.Equal(string.Empty, Json.Str(Json.Get(blocks[0] as JsonObject, "parentId")));
    }

    [Fact]
    public void BlockJsonStripsCarriageReturns()
    {
        var block = new Block { Id = "b1", Type = BlockType.Paragraph, Text = "line\rtext" };
        Assert.Equal("linetext", Json.Str(Json.Get(block.ToJson(), "text")));
        Assert.Equal("math", BlockTypes.Name(BlockType.Math));
        Assert.Equal("diagram", BlockTypes.Name(BlockType.Diagram));
        Assert.Equal("chart", BlockTypes.Name(BlockType.Chart));
        Assert.True(BlockTypes.IsValid(16));
        Assert.True(BlockTypes.IsValid((int)BlockType.GridView));
        Assert.False(BlockTypes.IsValid(29));
    }

    [Fact]
    public void BlockCreateSeedsDefaultMetadata()
    {
        var table = Block.Create(BlockType.Table);
        var tableData = Assert.IsType<Dictionary<string, object?>>(table.Metadata["table"]);
        var columns = Assert.IsType<List<object?>>(tableData["columns"]);
        Assert.Equal(3, columns.Count);
        foreach (var column in columns)
            Assert.Equal(160, Assert.IsType<Dictionary<string, object?>>(column)["width"]);
        var rows = Assert.IsType<List<object?>>(tableData["rows"]);
        Assert.Equal(3, rows.Count);
        for (var row = 1; row <= rows.Count; ++row)
        {
            var data = Assert.IsType<Dictionary<string, object?>>(rows[row - 1]);
            Assert.Equal("r" + row, data["id"]);
            var cells = Assert.IsType<Dictionary<string, object?>>(data["cells"]);
            foreach (var id in new[] { "c1", "c2", "c3" }) Assert.Equal(string.Empty, cells[id]);
        }

        Assert.Equal(2, Block.Create(BlockType.Columns).Metadata["columns"]);
        Assert.Equal(false, Block.Create(BlockType.Toggle).Metadata["collapsed"]);
        Assert.Empty(Block.Create().Metadata);
        Assert.NotSame(tableData, Block.Create(BlockType.Table).Metadata["table"]);
    }

    [Fact]
    public void UnknownBlockTypeSurvivesRoundTripInMetadata()
    {
        var json = new JsonObject
        {
            ["id"] = "b1", ["type"] = "futureBlock", ["text"] = "hello"
        };
        var block = Block.FromJson(json);
        Assert.NotNull(block);
        Assert.Equal(BlockType.Paragraph, block!.Type);
        Assert.Equal("futureBlock", block.Metadata["originalType"]);

        var restored = Block.FromJson(block.ToJson());
        Assert.NotNull(restored);
        Assert.Equal(BlockType.Paragraph, restored!.Type);
        Assert.Equal("futureBlock", restored.Metadata["originalType"]);
        Assert.Equal("hello", restored.Text);
    }

    [Fact]
    public void HeadlessTypesRoundTrip()
    {
        var actor = Actor.Agent("agent-1", "Writer");
        Assert.Equal("agent", actor.ToJson()["kind"]!.GetValue<string>());
        var restored = Actor.FromJson(actor.ToJson());
        Assert.Equal(actor.Id, restored.Id);
        Assert.Equal(actor.Kind, restored.Kind);
        Assert.True(restored.IsAgent);

        var command = ReplaceRange("b1", 0, 5, "Goodbye");
        command.Actor = actor.Clone();
        command.Lamport = 42;
        var json = command.ToJson();
        Assert.Equal("replaceRange", json["type"]!.GetValue<string>());
        var back = Command.FromJson(json, out var error);
        Assert.Equal(string.Empty, error);
        Assert.Equal(command.Type, back.Type);
        Assert.Equal(command.BlockId, back.BlockId);
        Assert.Equal(0, back.Start);
        Assert.Equal(5, back.End);
        Assert.Equal("Goodbye", back.Text);
        Assert.Equal(42UL, back.Lamport);
        Assert.Equal("agent-1", back.Actor.Id);
    }

    [Fact]
    public void ApplyReplaceRange()
    {
        var session = SessionWith();
        var before = session.Revision;
        var applied = session.Apply(ReplaceRange("b1", 0, 5, "Goodbye"));
        Assert.True(applied.Ok);
        Assert.Equal(before + 1, session.Revision);
        Assert.Equal("Goodbye world", TextOf(session));
        var patch = applied.Value;
        Assert.Single(patch.Ops);
        Assert.Equal(OpType.ReplaceRange, patch.Ops[0].Type);
        Assert.Equal(Actor.ActorKind.Human, patch.Actor.Kind);
        Assert.True(patch.TimestampMs > 0);
    }

    [Fact]
    public void ApplyInsertAndDelete()
    {
        var session = SessionWith();
        Assert.True(session.Apply(Command.InsertText("b1", 5, " there")).Ok);
        Assert.Equal("Hello there world", TextOf(session));
        var deleted = session.Apply(DeleteRange("b1", 5, 11));
        Assert.True(deleted.Ok);
        Assert.Equal("Hello world", TextOf(session));
        Assert.Equal(OpType.DeleteRange, deleted.Value.Ops[0].Type);
        Assert.Equal(" there", deleted.Value.Ops[0].Payload!.GetValue<string>());
    }

    [Fact]
    public void InvalidCommandsRejected()
    {
        var session = SessionWith();
        Assert.False(session.CanApply(Command.InsertText("missing", 0, "x"), out _));
        Assert.False(session.Apply(DeleteRange("b1", 10, 5)).Ok);
        Assert.False(session.Apply(Command.SetText("nope", "x")).Ok);
        Assert.Equal(0, session.Revision);
        Assert.Equal("Hello world", TextOf(session));
    }

    [Fact]
    public void UndoRedo()
    {
        var session = SessionWith();
        Assert.False(session.CanUndo);
        Assert.True(session.Apply(Command.SetText("b1", "First")).Ok);
        Assert.True(session.Apply(Command.SetText("b1", "Second")).Ok);
        Assert.True(session.Undo());
        Assert.Equal("First", TextOf(session));
        Assert.True(session.Undo());
        Assert.Equal("Hello world", TextOf(session));
        Assert.False(session.CanUndo);
        Assert.True(session.Redo());
        Assert.Equal("First", TextOf(session));
        Assert.True(session.Redo());
        Assert.Equal("Second", TextOf(session));
        Assert.False(session.CanRedo);
    }

    [Fact]
    public void BlockCommands()
    {
        var session = SessionWith();
        Assert.False(session.Apply(new Command { Type = CommandType.SplitBlock, Position = 5 }).Ok);
        var split = session.Apply(new Command { Type = CommandType.SplitBlock, BlockId = "b1", Position = 5 });
        Assert.True(split.Ok);
        Assert.Equal(2, session.Document.Count);
        Assert.Equal("Hello", TextOf(session));
        Assert.False(string.IsNullOrEmpty(split.Value.Ops[1].BlockId));
        var newId = split.Value.Ops[1].BlockId;
        Assert.Equal(" world", TextOf(session, newId));
        Assert.True(session.Apply(SetBlockType(newId, (int)BlockType.Heading, 2)).Ok);
        var block = session.Document.FindBlock(newId)!;
        Assert.Equal(BlockType.Heading, block.Type);
        Assert.Equal(2, block.HeadingLevel);
    }

    [Fact]
    public void UpdateBlockTypeSeedsDefaultMetadataWithoutOverwriting()
    {
        var document = new Document();
        var block = Block.Create();
        Assert.True(document.AppendBlock(block));

        Assert.True(document.UpdateBlockType(block.Id, BlockType.Table));
        Assert.True(document.FindBlock(block.Id)!.Metadata.ContainsKey("table"));
        Assert.True(document.UpdateBlockMetadata(block.Id,
            new Dictionary<string, object?> { ["table"] = "custom" }));
        Assert.True(document.UpdateBlockType(block.Id, BlockType.Table));
        Assert.Equal("custom", document.FindBlock(block.Id)!.Metadata["table"]);

        Assert.True(document.UpdateBlockMetadata(block.Id,
            new Dictionary<string, object?> { ["columns"] = 4, ["collapsed"] = true }));
        Assert.True(document.UpdateBlockType(block.Id, BlockType.Columns));
        Assert.Equal(4, document.FindBlock(block.Id)!.Metadata["columns"]);
        Assert.True(document.UpdateBlockType(block.Id, BlockType.Toggle));
        Assert.Equal(true, document.FindBlock(block.Id)!.Metadata["collapsed"]);

        var fresh = Block.Create();
        Assert.True(document.AppendBlock(fresh));
        Assert.True(document.UpdateBlockType(fresh.Id, BlockType.Columns));
        Assert.Equal(2, document.FindBlock(fresh.Id)!.Metadata["columns"]);
        Assert.True(document.UpdateBlockType(fresh.Id, BlockType.Toggle));
        Assert.Equal(false, document.FindBlock(fresh.Id)!.Metadata["collapsed"]);
    }

    [Fact]
    public void SplitInheritsContinuationTypes()
    {
        foreach (var type in new[]
        {
            BlockType.Bullet, BlockType.NumberedList, BlockType.Todo,
            BlockType.Quote, BlockType.Callout, BlockType.Toggle
        })
            Assert.True(BlockTypes.InheritsOnSplit(type));
        foreach (var type in new[]
        {
            BlockType.Paragraph, BlockType.Heading, BlockType.Code,
            BlockType.Table, BlockType.Divider, BlockType.Columns
        })
            Assert.False(BlockTypes.InheritsOnSplit(type));

        var document = new Document();
        var block = Block.Create(BlockType.Callout, "Hello world");
        Assert.True(document.AppendBlock(block));
        var newId = document.SplitBlock(block.Id, 5);
        Assert.False(string.IsNullOrEmpty(newId));
        Assert.Equal(BlockType.Callout, document.FindBlock(newId)!.Type);
    }

    [Fact]
    public void FormatToggle()
    {
        var bold = Commands.ToggleFormat("hello world", 0, 5, "bold");
        Assert.True(bold.Ok);
        Assert.Equal("**hello** world", bold.Text);
        var unbold = Commands.ToggleFormat(bold.Text!, 0, 9, "bold");
        Assert.True(unbold.Ok);
        Assert.Equal("hello world", unbold.Text);
        var sub = Commands.ToggleFormat("abc", 1, 1, "subscript");
        Assert.True(sub.Ok);
        Assert.Equal("a<sub></sub>bc", sub.Text);
        Assert.Equal(6, sub.Start);
    }

    [Fact]
    public void InlineCodeToggleWrapsAndUnwrapsSelection()
    {
        var wrapped = Commands.ToggleFormat("hello world", 0, 5, "code");
        Assert.True(wrapped.Ok);
        Assert.Equal("`hello` world", wrapped.Text);
        Assert.Equal(0, wrapped.Start);
        Assert.Equal(7, wrapped.End);

        var unwrapped = Commands.ToggleFormat(wrapped.Text!, wrapped.Start, wrapped.End, "code");
        Assert.True(unwrapped.Ok);
        Assert.Equal("hello world", unwrapped.Text);
        Assert.Equal(0, unwrapped.Start);
        Assert.Equal(5, unwrapped.End);

        var inside = Commands.ToggleFormat("x `ab` y", 3, 5, "code");
        Assert.True(inside.Ok);
        Assert.Equal("x ab y", inside.Text);

        var caretInsideBold = Commands.ToggleFormat("hello **world**", 10, 10, "bold");
        Assert.True(caretInsideBold.Ok);
        Assert.Equal("hello world", caretInsideBold.Text);

        var partialStart = Commands.ToggleFormat("**hello world**", 2, 7, "bold");
        Assert.True(partialStart.Ok);
        Assert.Equal("hello** world**", partialStart.Text);

        var italicOnBold = Commands.ToggleFormat("**bold**", 2, 6, "italic");
        Assert.True(italicOnBold.Ok);
        Assert.Equal("***bold***", italicOnBold.Text);
    }

    [Fact]
    public void CollapsedCaretFormatToggle()
    {
        foreach (var (format, empty) in new[]
        {
            ("bold", "he****llo"),
            ("italic", "he**llo"),
            ("strike", "he~~~~llo"),
            ("code", "he``llo"),
            ("underline", "he<u></u>llo"),
            ("subscript", "he<sub></sub>llo"),
            ("superscript", "he<sup></sup>llo")
        })
        {
            var inserted = Commands.ToggleFormat("hello", 2, 2, format);
            Assert.True(inserted.Ok);
            Assert.Equal(empty, inserted.Text);
            var removed = Commands.ToggleFormat(inserted.Text!, inserted.Start, inserted.End, format);
            Assert.True(removed.Ok);
            Assert.Equal("hello", removed.Text);
        }
    }

    [Fact]
    public void PatchRoundTrip()
    {
        var patch = new Patch
        {
            Revision = 3,
            Ops = new List<Op> { new() { Type = OpType.ReplaceRange, Text = "Goodbye" } },
            Actor = Actor.Agent("agent-1", "Writer")
        };
        var back = Patch.FromJson(patch.ToJson());
        Assert.Equal(3, back.Revision);
        Assert.Single(back.Ops);
        Assert.Equal("Goodbye", back.Ops[0].Text);
        Assert.Equal("agent-1", back.Actor.Id);
    }

    [Fact]
    public void RemotePatchReplay()
    {
        var a = SessionWith();
        var b = SessionWith();
        var applied = a.Apply(ReplaceRange("b1", 0, 5, "Goodbye"));
        Assert.True(applied.Ok);
        Assert.True(b.ApplyRemote(applied.Value).Ok);
        Assert.Equal(TextOf(a), TextOf(b));
    }

    [Fact]
    public void ActorStamping()
    {
        var session = SessionWith();
        var command = Command.SetText("b1", "Stamped");
        command.Actor = Actor.Agent("writer-agent");
        var applied = session.Apply(command);
        Assert.True(applied.Ok);
        Assert.Equal(Actor.ActorKind.Agent, applied.Value.Actor.Kind);
        Assert.Equal("writer-agent", applied.Value.Actor.Id);
        Assert.True(applied.Value.Lamport >= 1);
    }

    private static JsonObject CrdtDoc(string text = "Hello") => new()
    {
        ["format"] = "templnote",
        ["version"] = 1,
        ["blocks"] = new JsonArray
        {
            new JsonObject { ["id"] = "b1", ["type"] = "paragraph", ["text"] = text }
        }
    };

    [Fact]
    public void CrdtConvergentMerge()
    {
        var a = new CrdtDocumentState();
        var b = new CrdtDocumentState();
        Assert.True(a.Load(CrdtDoc(), out _));
        Assert.True(b.Load(CrdtDoc(), out _));

        var alice = new Command { Type = CommandType.SetText, BlockId = "b1", Text = "Alice edit", Lamport = 2 };
        alice.Actor = Actor.Agent("alice");
        var bob = new Command { Type = CommandType.SetText, BlockId = "b1", Text = "Bob edit", Lamport = 2 };
        bob.Actor = Actor.Agent("bob");
        Assert.True(string.IsNullOrEmpty(a.Apply(alice, out var opsA)));
        Assert.True(string.IsNullOrEmpty(b.Apply(bob, out var opsB)));

        Assert.True(a.Merge(opsB) >= 0);
        Assert.True(b.Merge(opsA) >= 0);
        var textA = a.Document.FindBlock("b1")!.Text;
        var textB = b.Document.FindBlock("b1")!.Text;
        Assert.Equal(textA, textB);
        Assert.Equal("Bob edit", textA);
    }

    [Fact]
    public void CrdtMergeIdempotent()
    {
        var a = new CrdtDocumentState();
        var b = new CrdtDocumentState();
        a.Load(CrdtDoc(), out _);
        b.Load(CrdtDoc(), out _);
        var command = new Command { Type = CommandType.SetText, BlockId = "b1", Text = "shared", Lamport = 3 };
        command.Actor = Actor.Agent("writer");
        a.Apply(command, out var ops);
        Assert.Equal(0, a.Merge(ops));
        Assert.True(b.Merge(ops) > 0);
        Assert.Equal(0, b.Merge(ops));
        Assert.Equal("shared", b.Document.FindBlock("b1")!.Text);
    }

    [Fact]
    public void CrdtDifferentBlocksBothSurvive()
    {
        var a = new CrdtDocumentState();
        var b = new CrdtDocumentState();
        a.Load(CrdtDoc(), out _);
        b.Load(CrdtDoc(), out _);
        var alice = new Command { Type = CommandType.InsertBlock, AfterId = "b1", BlockType = 0, Text = "from Alice", Lamport = 4 };
        alice.Actor = Actor.Agent("alice");
        var bob = new Command { Type = CommandType.InsertBlock, AfterId = "b1", BlockType = 0, Text = "from Bob", Lamport = 4 };
        bob.Actor = Actor.Agent("bob");
        a.Apply(alice, out var opsA);
        b.Apply(bob, out var opsB);
        a.Merge(opsB);
        b.Merge(opsA);
        Assert.Equal(a.Document.Count, b.Document.Count);
        Assert.Equal(3, a.Document.Count);
        Assert.Equal(Json.Serialize(a.Serialize()), Json.Serialize(b.Serialize()));
        var all = string.Join("|", a.Document.Blocks.Select(bl => bl.Text));
        Assert.Contains("from Alice", all);
        Assert.Contains("from Bob", all);
    }

    [Fact]
    public void SessionWithCrdtBackend()
    {
        var session = new EditorSession();
        var crdt = new CrdtDocumentState();
        crdt.Load(CrdtDoc(), out _);
        session.SetDocumentState(crdt);
        Assert.True(session.Apply(Command.SetText("b1", "via CRDT")).Ok);
        Assert.True(session.Undo());
        Assert.Equal("Hello", TextOf(session));
    }

    [Fact]
    public void RemotePatchIsRecordedOnce()
    {
        var a = SessionWith();
        var b = SessionWith();
        var feed = new ChangeFeed(b);
        var count = 0;
        var remoteFlags = new List<bool>();
        feed.PatchSeen += (_, remote) => { count++; remoteFlags.Add(remote); };
        var applied = a.Apply(ReplaceRange("b1", 0, 5, "Goodbye"));
        Assert.True(b.ApplyRemote(applied.Value).Ok);
        Assert.Equal(1, count);
        Assert.True(remoteFlags[0]);
    }

    [Fact]
    public void SplitBlockOpReplaysTailText()
    {
        var a = SessionWith("Hello world");
        var b = SessionWith("Hello world");
        var split = a.Apply(new Command
        {
            Type = CommandType.SplitBlock, BlockId = "b1", Position = 5
        });
        Assert.True(split.Ok);
        Assert.True(b.ApplyRemote(split.Value).Ok);
        var newId = split.Value.Ops[1].BlockId;
        Assert.Equal(" world", b.Document.FindBlock(newId)?.Text);
    }

    [Fact]
    public void ItalicToggleUnwrapsExistingSpan()
    {
        var result = Commands.ToggleFormat("x *ab* y", 3, 5, "italic");
        Assert.True(result.Ok);
        Assert.Equal("x ab y", result.Text);
    }

    [Fact]
    public void CrdtUndoKeepsOpSetConsistent()
    {
        var session = new EditorSession();
        var crdt = new CrdtDocumentState();
        crdt.Load(CrdtDoc(), out _);
        session.SetDocumentState(crdt);
        var originalCount = crdt.OpSet().Count;
        Assert.True(session.Apply(Command.SetText("b1", "changed")).Ok);
        Assert.True(session.Undo());
        Assert.Equal("Hello", TextOf(session));
        Assert.Equal(originalCount, crdt.OpSet().Count);
        Assert.True(crdt.Lamport > 0 || originalCount == 0);
    }

    [Fact]
    public void CrdtSplitDoesNotDuplicateSourceText()
    {
        var a = new CrdtDocumentState();
        var b = new CrdtDocumentState();
        a.Load(CrdtDoc("Hello world"), out _);
        b.Load(CrdtDoc("Hello world"), out _);
        var command = new Command
        {
            Type = CommandType.SplitBlock, BlockId = "b1", Position = 5, Lamport = 2
        };
        command.Actor = Actor.Agent("alice");
        a.Apply(command, out var ops);
        b.Merge(ops);
        Assert.Equal("Hello", a.Document.FindBlock("b1")!.Text);
        Assert.Equal("Hello", b.Document.FindBlock("b1")!.Text);
        Assert.Contains(b.Document.Blocks, block => block.Text == " world");
    }

    [Fact]
    public void CrdtEmptyTextOverwritesPreviousValue()
    {
        var a = new CrdtDocumentState();
        var b = new CrdtDocumentState();
        a.Load(CrdtDoc("Hello world"), out _);
        b.Load(CrdtDoc("Hello world"), out _);
        var command = new Command { Type = CommandType.SetText, BlockId = "b1", Text = string.Empty, Lamport = 2 };
        command.Actor = Actor.Agent("alice");
        a.Apply(command, out var ops);
        b.Merge(ops);
        Assert.Equal(string.Empty, a.Document.FindBlock("b1")!.Text);
        Assert.Equal(string.Empty, b.Document.FindBlock("b1")!.Text);
    }

    [Fact]
    public void CrdtMetadataUsesNewValue()
    {
        var crdt = new CrdtDocumentState();
        crdt.Load(CrdtDoc(), out _);
        var command = new Command
        {
            Type = CommandType.SetChecked, BlockId = "b1", Checked = true, Lamport = 2
        };
        command.Actor = Actor.Agent("alice");
        crdt.Apply(command, out _);
        Assert.Equal(true, crdt.Document.FindBlock("b1")!.Metadata["checked"]);
    }

    [Fact]
    public void CrdtSetParentUpdatesBlockParent()
    {
        var doc = CrdtDoc();
        (doc["blocks"] as JsonArray)!.Add(new JsonObject { ["id"] = "p", ["type"] = "paragraph", ["text"] = "" });
        var crdt = new CrdtDocumentState();
        crdt.Load(doc, out _);
        var command = new Command
        {
            Type = CommandType.SetMetadata, BlockId = "b1", Lamport = 2,
            Metadata = new Dictionary<string, object?> { ["parentId"] = "p" }
        };
        command.Actor = Actor.Agent("alice");
        crdt.Apply(command, out _);
        Assert.Equal("p", crdt.Document.FindBlock("b1")!.ParentId);
    }

    [Fact]
    public void UndoRaisesPatchEvent()
    {
        var session = SessionWith();
        var count = 0;
        session.PatchApplied += _ => count++;
        Assert.True(session.Apply(Command.SetText("b1", "changed")).Ok);
        Assert.True(session.Undo());
        Assert.Equal(2, count);
    }

    [Fact]
    public void CrdtRemoteMoveSurvivesRebuild()
    {
        var doc = new JsonObject
        {
            ["format"] = "templnote",
            ["version"] = 1,
            ["blocks"] = new JsonArray
            {
                new JsonObject { ["id"] = "b1", ["type"] = "paragraph", ["text"] = "one" },
                new JsonObject { ["id"] = "b2", ["type"] = "paragraph", ["text"] = "two" },
                new JsonObject { ["id"] = "b3", ["type"] = "paragraph", ["text"] = "three" }
            }
        };
        var a = new CrdtDocumentState();
        var b = new CrdtDocumentState();
        a.Load(doc, out _);
        b.Load(doc, out _);
        var command = new Command
        {
            Type = CommandType.MoveBlock, BlockId = "b3", Destination = 0, Lamport = 2
        };
        command.Actor = Actor.Agent("alice");
        a.Apply(command, out var ops);
        b.Merge(ops);
        Assert.Equal("b3,b1,b2", string.Join(',', a.Document.Blocks.Select(x => x.Id)));
        Assert.Equal("b3,b1,b2", string.Join(',', b.Document.Blocks.Select(x => x.Id)));
    }

    [Fact]
    public void InsertBlockParentSurvivesCrdtMerge()
    {
        var a = new CrdtDocumentState();
        var b = new CrdtDocumentState();
        a.Load(CrdtDoc(), out _);
        b.Load(CrdtDoc(), out _);
        var command = new Command
        {
            Type = CommandType.InsertBlock,
            AfterId = "b1",
            BlockType = (int)BlockType.Paragraph,
            Text = "child",
            Lamport = 5
        };
        command.Actor = Actor.Agent("alice");
        command.Metadata["parentId"] = "b1";
        Assert.True(string.IsNullOrEmpty(a.Apply(command, out var ops)));
        Assert.True(b.Merge(ops) > 0);
        Assert.Equal("b1", b.Document.FindBlock(ops[0].BlockId)?.ParentId);
    }

    [Fact]
    public void TypingCoalesceGroupsWordAndRestoresSelection()
    {
        var session = SessionWith(string.Empty);
        session.SetSelection(new Selection { BlockId = "b1", Anchor = 0, Head = 0 });

        session.Apply(Command.SetText("b1", "h"), coalesce: true);
        session.UpdateLatestAfterSelection(new Selection { BlockId = "b1", Anchor = 1, Head = 1 });
        session.Apply(Command.SetText("b1", "he"), coalesce: true);
        session.UpdateLatestAfterSelection(new Selection { BlockId = "b1", Anchor = 2, Head = 2 });
        session.Apply(Command.SetText("b1", "hey"), coalesce: true);
        session.UpdateLatestAfterSelection(new Selection { BlockId = "b1", Anchor = 3, Head = 3 });

        // Word boundary (space after non-whitespace) starts a new undo step.
        session.Apply(Command.SetText("b1", "hey "), coalesce: true);
        session.UpdateLatestAfterSelection(new Selection { BlockId = "b1", Anchor = 4, Head = 4 });

        Assert.True(session.Undo());
        Assert.Equal("hey", TextOf(session));
        Assert.Equal(3, session.Selection.Head);

        Assert.True(session.Undo());
        Assert.Equal(string.Empty, TextOf(session));
        Assert.Equal(0, session.Selection.Head);

        Assert.True(session.Redo());
        Assert.Equal("hey", TextOf(session));
        Assert.Equal(3, session.Selection.Head);
    }

    [Fact]
    public void UndoGroupCombinesCompoundStructuralEditsAndPreservesSelection()
    {
        var session = SessionWith("hello world");
        session.SetSelection(new Selection { BlockId = "b1", Anchor = 2, Head = 5 });

        session.BeginUndoGroup();
        var split = session.Apply(new Command { Type = CommandType.SplitBlock, BlockId = "b1", Position = 5 });
        Assert.True(split.Ok);
        var newId = split.Value.Ops[1].BlockId;
        Assert.True(session.Apply(SetBlockType(newId, (int)BlockType.Bullet)).Ok);
        session.SetSelection(new Selection { BlockId = newId, Anchor = 0, Head = 6 });
        session.EndUndoGroup();

        Assert.Equal(2, session.Document.Count);
        Assert.True(session.Undo());
        Assert.Equal(1, session.Document.Count);
        Assert.Equal("hello world", TextOf(session));
        Assert.Equal("b1", session.Selection.BlockId);
        Assert.Equal(2, session.Selection.Anchor);
        Assert.Equal(5, session.Selection.Head);
        Assert.False(session.CanUndo);

        Assert.True(session.Redo());
        Assert.Equal(2, session.Document.Count);
        Assert.Equal(BlockType.Bullet, session.Document.FindBlock(newId)!.Type);
        Assert.Equal(newId, session.Selection.BlockId);
        Assert.Equal(0, session.Selection.Anchor);
        Assert.Equal(6, session.Selection.Head);
    }

    [Fact]
    public void UndoEmitsInverseOpsInPatchApplied()
    {
        var session = SessionWith("hello");
        Patch? lastPatch = null;
        session.PatchApplied += p => lastPatch = p;

        Assert.True(session.Apply(Command.InsertText("b1", 5, " world")).Ok);
        Assert.True(session.Undo());
        Assert.NotNull(lastPatch);
        Assert.Contains(lastPatch!.Ops, o => o.Type == Op.OpType.DeleteRange && o.Position == 5 && o.Length == 6);
    }

    [Fact]
    public void CrdtOpSetCompactsUnderHeavyTyping()
    {
        var session = new EditorSession();
        var crdt = new CrdtDocumentState();
        crdt.Load(CrdtDoc("start"), out _);
        session.SetDocumentState(crdt);

        for (var i = 0; i < 600; i++)
            Assert.True(session.Apply(Command.SetText("b1", $"text-{i}"), coalesce: true).Ok);

        Assert.True(crdt.OpSetPeek().Count <= 512);
        Assert.Equal("text-599", TextOf(session));
    }

    [Fact]
    public void Utf8LoadInitializesCrdtOpSetBeforeMerge()
    {
        var session = new EditorSession();
        session.SetDocumentState(new CrdtDocumentState());
        var bytes = System.Text.Encoding.UTF8.GetBytes(Json.Serialize(CrdtDoc("loaded")));
        Assert.True(session.LoadUtf8Json(bytes, out _, out _, out var error), error);
        var remote = new Op
        {
            Type = Op.OpType.ReplaceRange,
            BlockId = "b1",
            FullText = "merged",
            Lamport = 1,
            Actor = Actor.Agent("peer")
        };
        Assert.True(session.ApplyRemote(new Patch { Ops = [remote], Actor = remote.Actor, Lamport = 1 }).Ok);
        Assert.Equal("merged", TextOf(session));
    }

    [Fact]
    public void CrdtImportPreservesNonLexicalBlockOrderOnFirstMerge()
    {
        var doc = new JsonObject
        {
            ["format"] = "templnote",
            ["version"] = 1,
            ["blocks"] = new JsonArray
            {
                new JsonObject { ["id"] = "z", ["type"] = "paragraph", ["text"] = "first" },
                new JsonObject { ["id"] = "a", ["type"] = "paragraph", ["text"] = "second" }
            }
        };
        var state = new CrdtDocumentState();
        Assert.True(state.Load(doc, out _));
        state.Merge([new Op
        {
            Type = Op.OpType.ReplaceRange,
            BlockId = "z",
            FullText = "changed",
            Lamport = 1,
            Actor = Actor.Agent("peer")
        }]);
        Assert.Equal("z,a", string.Join(',', state.Document.Blocks.Select(x => x.Id)));
    }

    [Fact]
    public void CrdtRebuildKeepsAReinsertedBlockAfterRemoval()
    {
        var state = new CrdtDocumentState();
        Assert.True(state.Load(CrdtDoc("before"), out _));
        state.Merge([
            new Op { Type = Op.OpType.RemoveBlock, BlockId = "b1", Lamport = 1, Actor = Actor.Agent("peer") },
            new Op
            {
                Type = Op.OpType.InsertBlock, BlockId = "b1", FullText = "restored",
                BlockType = 0, Lamport = 2, Actor = Actor.Agent("peer")
            }
        ]);
        Assert.Equal("restored", state.Document.FindBlock("b1")?.Text);
    }

    [Fact]
    public void CrdtRebuildPreservesImportedPageMetadata()
    {
        var doc = CrdtDoc("before");
        doc["coverUrl"] = "cover.png";
        doc["pageIcon"] = "📘";
        doc["fullWidth"] = true;
        doc["properties"] = new JsonObject { ["status"] = "open" };
        var state = new CrdtDocumentState();
        Assert.True(state.Load(doc, out _));
        state.Merge([
            new Op
            {
                Type = Op.OpType.ReplaceRange,
                BlockId = "b1",
                FullText = "remote",
                Lamport = 1,
                Actor = Actor.Agent("peer")
            }
        ]);
        Assert.Equal("cover.png", state.Document.CoverUrl);
        Assert.Equal("📘", state.Document.PageIcon);
        Assert.True(state.Document.IsFullWidth);
        Assert.Equal("open", state.Document.PageProperties["status"]);
    }

    [Fact]
    public void CrdtCompactionStaysBoundedForLargeDocuments()
    {
        var blocks = new JsonArray();
        for (var i = 0; i < 600; i++)
            blocks.Add(new JsonObject { ["id"] = $"b{i}", ["type"] = "paragraph", ["text"] = i.ToString() });
        var state = new CrdtDocumentState();
        Assert.True(state.Load(new JsonObject { ["format"] = "templnote", ["version"] = 1, ["blocks"] = blocks }, out _));
        for (var i = 0; i < 530; i++)
        {
            var command = Command.SetText("b0", $"edit-{i}");
            command.Lamport = (ulong)(i + 1);
            Assert.True(string.IsNullOrEmpty(state.Apply(command, out _)));
        }
        Assert.True(state.OpSetPeek().Count <= 512);
        Assert.Equal("edit-529", state.Document.FindBlock("b0")!.Text);
    }
}
