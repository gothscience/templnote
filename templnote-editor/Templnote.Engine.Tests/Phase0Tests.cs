using System.Text.Json.Nodes;
using Templnote.Engine;
using Xunit;

namespace Templnote.Engine.Tests;

public class Phase0Tests
{
    private static JsonObject DocWith(string text = "Hello world") => new()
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
        Assert.True(session.LoadJson(DocWith(text), out var err), err);
        return session;
    }

    private static IReadOnlyList<BlockSpan> SpansOf(EditorSession session, string id = "b1")
        => session.Document.FindBlock(id)!.Spans;

    // ---------- Word jump ----------

    [Theory]
    [InlineData("hello world foo", 15, 12)]
    [InlineData("hello world foo", 13, 12)]
    [InlineData("hello world foo", 12, 6)]
    [InlineData("hello world foo", 11, 6)]
    [InlineData("hello world foo", 6, 0)]
    [InlineData("hello world foo", 0, 0)]
    [InlineData("", 0, 0)]
    [InlineData("  hi", 4, 2)]
    public void WordJumpLeftCases(string text, int from, int expected)
        => Assert.Equal(expected, TextUtil.JumpWordLeft(text, from));

    [Theory]
    [InlineData("hello world foo", 0, 6)]
    [InlineData("hello world foo", 3, 6)]
    [InlineData("hello world foo", 6, 12)]
    [InlineData("hello world foo", 12, 15)]
    [InlineData("hello world foo", 15, 15)]
    [InlineData("", 0, 0)]
    [InlineData("  hi", 0, 2)]
    public void WordJumpRightCases(string text, int from, int expected)
        => Assert.Equal(expected, TextUtil.JumpWordRight(text, from));

    // ---------- Span toggle ----------

    [Fact]
    public void ToggleSpanColorAddsAndRemoves()
    {
        var session = SessionWith();
        var on = session.Apply(Command.ToggleSpan("b1", 0, 5, BlockSpan.Color, "red"));
        Assert.True(on.Ok, on.Error);
        Assert.Equal(new[] { new BlockSpan(BlockSpan.Color, "red", 0, 5) }, SpansOf(session));

        var off = session.Apply(Command.ToggleSpan("b1", 0, 5, BlockSpan.Color, "red"));
        Assert.True(off.Ok, off.Error);
        Assert.Empty(SpansOf(session));
    }

    [Fact]
    public void ToggleSpanNewColorWinsOverlap()
    {
        var session = SessionWith();
        Assert.True(session.Apply(Command.ToggleSpan("b1", 0, 5, BlockSpan.Color, "red")).Ok);
        Assert.True(session.Apply(Command.ToggleSpan("b1", 3, 8, BlockSpan.Color, "blue")).Ok);
        Assert.Equal(new[]
        {
            new BlockSpan(BlockSpan.Color, "red", 0, 3),
            new BlockSpan(BlockSpan.Color, "blue", 3, 8)
        }, SpansOf(session));
    }

    [Fact]
    public void ToggleSpanHighlightRecolorsByValue()
    {
        var session = SessionWith();
        Assert.True(session.Apply(Command.ToggleSpan("b1", 0, 5, BlockSpan.Highlight)).Ok);
        Assert.Equal(new[] { new BlockSpan(BlockSpan.Highlight, "", 0, 5) }, SpansOf(session));

        // A different highlight color replaces instead of toggling off.
        Assert.True(session.Apply(Command.ToggleSpan("b1", 0, 5, BlockSpan.Highlight, "red")).Ok);
        Assert.Equal(new[] { new BlockSpan(BlockSpan.Highlight, "red", 0, 5) }, SpansOf(session));

        // Same value again toggles off.
        Assert.True(session.Apply(Command.ToggleSpan("b1", 0, 5, BlockSpan.Highlight, "red")).Ok);
        Assert.Empty(SpansOf(session));
    }

    [Fact]
    public void ToggleSpanPartialUntoggleSplits()
    {
        var session = SessionWith("abcdefghij");
        Assert.True(session.Apply(Command.ToggleSpan("b1", 0, 10, BlockSpan.Bold)).Ok);
        Assert.True(session.Apply(Command.ToggleSpan("b1", 3, 5, BlockSpan.Bold)).Ok);
        Assert.Equal(new[]
        {
            new BlockSpan(BlockSpan.Bold, "", 0, 3),
            new BlockSpan(BlockSpan.Bold, "", 5, 10)
        }, SpansOf(session));
    }

    [Fact]
    public void ToggleSpanValidationRejectsBadKindAndColor()
    {
        var session = SessionWith();
        Assert.False(session.Apply(Command.ToggleSpan("b1", 0, 5, "neon")).Ok);
        Assert.False(session.Apply(Command.ToggleSpan("b1", 0, 5, BlockSpan.Color, "neon")).Ok);
        Assert.False(session.Apply(Command.ToggleSpan("b1", 5, 5, BlockSpan.Highlight)).Ok);
        Assert.False(session.Apply(Command.ToggleSpan("b1", 0, 99, BlockSpan.Highlight)).Ok);
    }

    [Fact]
    public void ToggleSpanUndoRedoRestores()
    {
        var session = SessionWith();
        Assert.True(session.Apply(Command.ToggleSpan("b1", 6, 11, BlockSpan.Highlight)).Ok);
        Assert.Single(SpansOf(session));
        Assert.True(session.Undo());
        Assert.Empty(SpansOf(session));
        Assert.True(session.Redo());
        Assert.Equal(new[] { new BlockSpan(BlockSpan.Highlight, "", 6, 11) }, SpansOf(session));
    }

    // ---------- Span shifting on text edits ----------

    [Fact]
    public void SpanExpandsWhenTypingInsideAndShiftsAfter()
    {
        var session = SessionWith();
        Assert.True(session.Apply(Command.ToggleSpan("b1", 0, 5, BlockSpan.Color, "red")).Ok);

        // Type inside the span (SetText path, like the surface): span grows.
        Assert.True(session.Apply(Command.SetText("b1", "HeXXllo world")).Ok);
        Assert.Equal(new[] { new BlockSpan(BlockSpan.Color, "red", 0, 7) }, SpansOf(session));

        // Type at the end boundary: span does not grow.
        Assert.True(session.Apply(Command.InsertText("b1", 7, "!")).Ok);
        Assert.Equal(new[] { new BlockSpan(BlockSpan.Color, "red", 0, 7) }, SpansOf(session));
    }

    [Fact]
    public void SpanDroppedWhenItsTextIsDeleted()
    {
        var session = SessionWith();
        Assert.True(session.Apply(Command.ToggleSpan("b1", 0, 5, BlockSpan.Color, "red")).Ok);
        Assert.True(session.Apply(Command.DeleteRange("b1", 0, 6)).Ok);
        Assert.Empty(SpansOf(session));
        Assert.Equal("world", session.Document.FindBlock("b1")!.Text);
    }

    [Fact]
    public void SpansRoundTripStripsPerWordColorsKeepsOthers()
    {
        var session = SessionWith();
        Assert.True(session.Apply(Command.ToggleSpan("b1", 0, 5, BlockSpan.Color, "purple")).Ok);
        Assert.True(session.Apply(Command.ToggleSpan("b1", 6, 11, BlockSpan.Highlight)).Ok);
        Assert.True(session.Apply(Command.ToggleSpan("b1", 0, 11, BlockSpan.Bold)).Ok);

        var json = session.ToJson();
        var restored = SessionWith();
        Assert.True(restored.LoadJson(json, out var err), err);
        // Per-word color/highlight spans are stripped on load (colors are
        // block-level now); other spans survive the round-trip.
        Assert.Equal(new[] { new BlockSpan(BlockSpan.Bold, "", 0, 11) }, SpansOf(restored));
    }

    [Fact]
    public void SpansSyncThroughCrdtOps()
    {
        var doc = DocWith();
        var a = new CrdtDocumentState();
        var b = new CrdtDocumentState();
        Assert.True(a.Load(doc, out var errA), errA);
        Assert.True(b.Load(doc.DeepClone() as JsonObject ?? doc, out var errB), errB);

        var toggle = Command.ToggleSpan("b1", 0, 5, BlockSpan.Color, "green");
        toggle.Actor = Actor.Human();
        toggle.Lamport = 10;
        Assert.Equal(string.Empty, a.Apply(toggle, out var ops));
        foreach (var op in ops) Assert.Equal(string.Empty, b.Observe(op));

        Assert.Equal(new[] { new BlockSpan(BlockSpan.Color, "green", 0, 5) }, b.Document.FindBlock("b1")!.Spans);

        // Text edit inside the span on A shifts it on B through the emitted spans op.
        var insert = Command.InsertText("b1", 2, "XX");
        insert.Actor = Actor.Human();
        insert.Lamport = 11;
        Assert.Equal(string.Empty, a.Apply(insert, out var ops2));
        foreach (var op in ops2) Assert.Equal(string.Empty, b.Observe(op));

        Assert.Equal("HeXXllo world", b.Document.FindBlock("b1")!.Text);
        Assert.Equal(new[] { new BlockSpan(BlockSpan.Color, "green", 0, 7) }, b.Document.FindBlock("b1")!.Spans);
    }

    [Fact]
    public void LoadStripsPerWordColorSpansButKeepsOthers()
    {
        var doc = new JsonObject
        {
            ["format"] = "templnote",
            ["version"] = 1,
            ["blocks"] = new JsonArray
            {
                new JsonObject
                {
                    ["id"] = "b1", ["type"] = "paragraph", ["text"] = "Hello world",
                    ["metadata"] = new JsonObject
                    {
                        ["spans"] = new JsonArray
                        {
                            new JsonObject { ["k"] = "color", ["v"] = "red", ["s"] = 0, ["e"] = 5 },
                            new JsonObject { ["k"] = "highlight", ["v"] = "green", ["s"] = 6, ["e"] = 11 },
                            new JsonObject { ["k"] = "bold", ["v"] = "", ["s"] = 0, ["e"] = 11 }
                        }
                    }
                }
            }
        };
        var session = new EditorSession();
        Assert.True(session.LoadJson(doc, out var err), err);
        Assert.Equal(new[] { new BlockSpan(BlockSpan.Bold, "", 0, 11) }, SpansOf(session));
    }

    // ---------- Split / merge spans ----------

    [Fact]
    public void SplitBlockDividesSpans()
    {
        var session = SessionWith("abcdefgh");
        var doc = session.Document;
        doc.FindBlock("b1")!.SetSpans(new[]
        {
            new BlockSpan(BlockSpan.Color, "red", 0, 3),
            new BlockSpan(BlockSpan.Bold, "", 4, 8)
        });

        var newId = doc.SplitBlock("b1", 5);
        Assert.False(string.IsNullOrEmpty(newId));
        Assert.Equal(new[]
        {
            new BlockSpan(BlockSpan.Color, "red", 0, 3),
            new BlockSpan(BlockSpan.Bold, "", 4, 5)
        }, doc.FindBlock("b1")!.Spans);
        Assert.Equal(new[] { new BlockSpan(BlockSpan.Bold, "", 0, 3) }, doc.FindBlock(newId)!.Spans);
    }

    [Fact]
    public void MergeWithPreviousCombinesSpans()
    {
        var docJson = new JsonObject
        {
            ["format"] = "templnote",
            ["version"] = 1,
            ["blocks"] = new JsonArray
            {
                new JsonObject { ["id"] = "b1", ["type"] = "paragraph", ["text"] = "abc" },
                new JsonObject { ["id"] = "b2", ["type"] = "paragraph", ["text"] = "def" }
            }
        };
        var session = new EditorSession();
        Assert.True(session.LoadJson(docJson, out var err), err);
        var doc = session.Document;
        doc.FindBlock("b1")!.SetSpans(new[] { new BlockSpan(BlockSpan.Highlight, "", 0, 2) });
        doc.FindBlock("b2")!.SetSpans(new[] { new BlockSpan(BlockSpan.Color, "red", 1, 3) });

        Assert.True(doc.MergeWithPrevious("b2"));
        Assert.Equal("abcdef", doc.FindBlock("b1")!.Text);
        Assert.Equal(new[]
        {
            new BlockSpan(BlockSpan.Highlight, "", 0, 2),
            new BlockSpan(BlockSpan.Color, "red", 4, 6)
        }, doc.FindBlock("b1")!.Spans);
    }

    // ---------- Subtree clone ----------

    [Fact]
    public void CloneSubtreeRemapsIdsAndParentsKeepsSpans()
    {
        var docJson = new JsonObject
        {
            ["format"] = "templnote",
            ["version"] = 1,
            ["blocks"] = new JsonArray
            {
                new JsonObject { ["id"] = "t1", ["type"] = "toggle", ["text"] = "parent" },
                new JsonObject { ["id"] = "c1", ["type"] = "paragraph", ["text"] = "child", ["parentId"] = "t1" },
                new JsonObject { ["id"] = "g1", ["type"] = "paragraph", ["text"] = "grand", ["parentId"] = "c1" },
                new JsonObject { ["id"] = "s1", ["type"] = "paragraph", ["text"] = "sibling" }
            }
        };
        var session = new EditorSession();
        Assert.True(session.LoadJson(docJson, out var err), err);
        session.Document.FindBlock("c1")!.SetSpans(new[] { new BlockSpan(BlockSpan.Color, "blue", 0, 5) });

        var clones = session.Document.CloneSubtreeWithNewIds("t1");

        Assert.Equal(3, clones.Count);
        Assert.All(clones, c => Assert.DoesNotContain(c.Id, new[] { "t1", "c1", "g1" }));
        Assert.Equal(3, clones.Select(c => c.Id).Distinct().Count());
        Assert.Equal(string.Empty, clones[0].ParentId);
        Assert.Equal(clones[0].Id, clones[1].ParentId);
        Assert.Equal(clones[1].Id, clones[2].ParentId);
        Assert.Equal(new[] { new BlockSpan(BlockSpan.Color, "blue", 0, 5) }, clones[1].Spans);
    }

    // ---------- Find / replace ----------

    [Fact]
    public void FindLocatesMatchesCaseInsensitively()
    {
        var session = SessionWith("Hello hello HELLO");
        var matches = FindReplace.Find(session.Document, "hello");
        Assert.Equal(3, matches.Count);
        Assert.Equal(new FindMatch("b1", 6, 11), matches[1]);
        Assert.DoesNotContain(FindReplace.Find(session.Document, "hello", caseSensitive: true),
            m => m.Start == 12);
        Assert.Single(FindReplace.Find(session.Document, "hello", caseSensitive: true));
    }

    [Fact]
    public void FindWholeWordSkipsPartials()
    {
        var session = SessionWith("cat scatter cat");
        Assert.Equal(2, FindReplace.Find(session.Document, "cat", wholeWord: true).Count);
        Assert.Equal(3, FindReplace.Find(session.Document, "cat").Count);
    }

    [Fact]
    public void ReplaceAllInTextCountsAndReplaces()
    {
        var result = FindReplace.ReplaceAllInText("one two one", "one", "1", out var count);
        Assert.Equal("1 two 1", result);
        Assert.Equal(2, count);
    }

    // ---------- Grid model additions ----------

    [Fact]
    public void ViewFilterConjunctionRoundTrips()
    {
        var view = new GridViewDefinition("v1", "V", GridViewLayout.Timeline,
            [new GridFilterRule("status", "after", "2026-01-01")], [], null, ["title"], null, "or");
        var json = view.ToJson();
        Assert.Equal("or", Json.Str(Json.Get(json, "filterConjunction")));
        Assert.Equal("Timeline", Json.Str(Json.Get(json, "layout")));
        var parsed = GridViewDefinition.FromJson(json);
        Assert.NotNull(parsed);
        Assert.Equal("or", parsed.FilterConjunction);
        Assert.Equal(GridViewLayout.Timeline, parsed.Layout);
        Assert.Equal(GridViewLayout.Chart, GridViewDefinition.FromJson(
            new JsonObject { ["id"] = "c", ["layout"] = "Chart" })!.Layout);
    }

    [Fact]
    public void SchemaTemplatesRoundTrip()
    {
        var schema = GridSchema.CreateEmpty("T");
        var block = Block.Create(BlockType.Paragraph, "hello");
        schema.Templates.Add(new GridTemplate("t1", "Mine", new List<Block> { block }));
        var parsed = GridSchema.FromJson(schema.ToJson());
        Assert.NotNull(parsed);
        var template = Assert.Single(parsed.Templates);
        Assert.Equal("Mine", template.Name);
        Assert.Equal("hello", template.Blocks[0].Text);
        Assert.Equal(block.Id, template.Blocks[0].Id);
    }
}
