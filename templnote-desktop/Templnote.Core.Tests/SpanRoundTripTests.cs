using System.Text.Json.Nodes;
using Templnote.Core;
using Templnote.Engine;
using Xunit;

namespace Templnote.Core.Tests;

public sealed class SpanRoundTripTests : IDisposable
{
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "tn-span-tests-" + Guid.NewGuid().ToString("N"));

    public SpanRoundTripTests() => Directory.CreateDirectory(_dir);
    public void Dispose() { try { Directory.Delete(_dir, true); } catch { /* best effort */ } }

    private static JsonObject ParagraphWithSpans(string text, params BlockSpan[] spans)
    {
        var block = new JsonObject
        {
            ["id"] = "b1",
            ["type"] = "paragraph",
            ["text"] = text
        };
        if (spans.Length > 0)
        {
            block["metadata"] = new JsonObject
            {
                [BlockSpan.MetadataKey] = Json.FromVariant(BlockSpanOps.ToVariant(spans.ToList()))
            };
        }
        return block;
    }

    [Fact]
    public void ExportWrapsColorAndHighlightSpans()
    {
        var doc = new JsonObject
        {
            ["format"] = "templnote",
            ["version"] = 1,
            ["blocks"] = new JsonArray
            {
                ParagraphWithSpans("Hello world",
                    new BlockSpan(BlockSpan.Color, "red", 0, 5),
                    new BlockSpan(BlockSpan.Highlight, "", 6, 11))
            }
        };

        var markdown = MarkdownExporter.ToMarkdown(doc);

        Assert.Contains("<color:red>Hello</color>", markdown);
        Assert.Contains("<mark>world</mark>", markdown);
    }

    [Fact]
    public void ExportThenParseRoundTripsSpans()
    {
        var doc = new JsonObject
        {
            ["format"] = "templnote",
            ["version"] = 1,
            ["blocks"] = new JsonArray
            {
                ParagraphWithSpans("Hello world",
                    new BlockSpan(BlockSpan.Color, "blue", 0, 5),
                    new BlockSpan(BlockSpan.Highlight, "", 6, 11))
            }
        };

        var markdown = MarkdownExporter.ToMarkdown(doc);
        var parsed = MarkdownParser.Parse(markdown);
        var blocks = (JsonArray)parsed["blocks"]!;
        var first = blocks.First() as JsonObject;

        Assert.Equal("Hello world", Json.Str(Json.Get(first, "text")));
        var metadata = Json.Get(first, "metadata") as JsonObject;
        var spans = BlockSpanOps.Parse(Json.ToVariant(Json.Get(metadata, BlockSpan.MetadataKey)));
        Assert.Equal(new[]
        {
            new BlockSpan(BlockSpan.Color, "blue", 0, 5),
            new BlockSpan(BlockSpan.Highlight, "", 6, 11)
        }, spans);
    }

    [Fact]
    public void OverlappingSpansNestInExport()
    {
        var doc = new JsonObject
        {
            ["format"] = "templnote",
            ["version"] = 1,
            ["blocks"] = new JsonArray
            {
                ParagraphWithSpans("abcdefgh",
                    new BlockSpan(BlockSpan.Color, "green", 0, 8),
                    new BlockSpan(BlockSpan.Highlight, "", 3, 5))
            }
        };

        var markdown = MarkdownExporter.ToMarkdown(doc);
        // Segments reopen outer tags, which round-trips to the same spans.
        Assert.Contains("<color:green>abc</color><color:green><mark>de</mark></color><color:green>fgh</color>", markdown);

        var parsed = MarkdownParser.Parse(markdown);
        var blocks = (JsonArray)parsed["blocks"]!;
        var first = blocks.First() as JsonObject;
        Assert.Equal("abcdefgh", Json.Str(Json.Get(first, "text")));
        var metadata = Json.Get(first, "metadata") as JsonObject;
        var spans = BlockSpanOps.Parse(Json.ToVariant(Json.Get(metadata, BlockSpan.MetadataKey)));
        Assert.Contains(new BlockSpan(BlockSpan.Color, "green", 0, 8), spans);
        Assert.Contains(new BlockSpan(BlockSpan.Highlight, "", 3, 5), spans);
    }

    [Fact]
    public void HighlightColorRoundTripsThroughMarkdown()
    {
        var doc = new JsonObject
        {
            ["format"] = "templnote",
            ["version"] = 1,
            ["blocks"] = new JsonArray
            {
                ParagraphWithSpans("Hello world",
                    new BlockSpan(BlockSpan.Highlight, "green", 6, 11))
            }
        };

        var markdown = MarkdownExporter.ToMarkdown(doc);
        Assert.Contains("<mark data-c=\"green\">world</mark>", markdown);

        var parsed = MarkdownParser.Parse(markdown);
        var blocks = (JsonArray)parsed["blocks"]!;
        var first = blocks.First() as JsonObject;
        Assert.Equal("Hello world", Json.Str(Json.Get(first, "text")));
        var metadata = Json.Get(first, "metadata") as JsonObject;
        var spans = BlockSpanOps.Parse(Json.ToVariant(Json.Get(metadata, BlockSpan.MetadataKey)));
        Assert.Equal(new[] { new BlockSpan(BlockSpan.Highlight, "green", 6, 11) }, spans);
    }

    [Fact]
    public void CommentStorePersistsThreadsRepliesAndResolution()
    {
        var docPath = Path.Combine(_dir, "note.templnote");

        var thread = CommentStore.AddThread(_dir, docPath, "b1", 0, 5, "You", "Check this");
        Assert.False(string.IsNullOrEmpty(thread.Id));
        Assert.Equal(0, thread.RangeStart);
        Assert.Equal(5, thread.RangeEnd);
        Assert.Single(thread.Messages);
        Assert.True(File.Exists(Path.Combine(_dir, "_comments.json")));

        Assert.Equal(1, CommentStore.CountForBlock(_dir, docPath, "b1"));
        Assert.Equal(0, CommentStore.CountForBlock(_dir, docPath, "other"));

        Assert.True(CommentStore.Reply(_dir, thread.Id, "You", "Fixed"));
        var threads = CommentStore.ForBlock(_dir, docPath, "b1");
        Assert.Single(threads);
        Assert.Equal(2, threads[0].Messages.Count);
        Assert.Equal("Fixed", threads[0].Messages[1].Text);

        Assert.True(CommentStore.SetResolved(_dir, thread.Id, true));
        Assert.Equal(0, CommentStore.CountForBlock(_dir, docPath, "b1"));
        Assert.Equal(1, CommentStore.CountForBlock(_dir, docPath, "b1", unresolvedOnly: false));
    }
}
