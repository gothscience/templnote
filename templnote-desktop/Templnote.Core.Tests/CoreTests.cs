using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Text.Json.Nodes;
using Templnote.Core;
using Templnote.Engine;
using Xunit;

namespace Templnote.Core.Tests;

public sealed class CoreTests : IDisposable
{
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "tn-core-tests-" + Guid.NewGuid().ToString("N"));

    public CoreTests() => Directory.CreateDirectory(_dir);
    public void Dispose() { try { Directory.Delete(_dir, true); } catch { /* best effort */ } }

    [Fact]
    public void MarkdownParsesAllBlockTypes()
    {
        var markdown = "# Title\nHello world\n\n- bullet\n1. numbered\n- [x] done\n> quoted\n\n```js\ncode\n```\n\n---\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n> [!NOTE] warning\n";
        var doc = MarkdownParser.Parse(markdown);
        var blocks = (JsonArray)doc["blocks"]!;
        var types = blocks.Select(b => Json.Str(Json.Get(b as JsonObject, "type"))).ToArray();
        Assert.Equal(new[] { "heading", "paragraph", "bullet", "numberedList", "todo", "quote", "code", "divider", "table", "callout" }, types);
        Assert.Equal(1, Json.Int(Json.Get(blocks[0] as JsonObject, "headingLevel")));
        Assert.True(Json.Bool(Json.Get(Json.Get(blocks[4] as JsonObject, "metadata") as JsonObject, "checked")));
        Assert.Equal("js", Json.Str(Json.Get(Json.Get(blocks[6] as JsonObject, "metadata") as JsonObject, "codeLanguage")));
        Assert.Contains("warning", Json.Str(Json.Get(blocks[9] as JsonObject, "text")));
        Assert.True(MarkdownParser.LooksLikeMarkdown("# Heading"));
        Assert.False(MarkdownParser.LooksLikeMarkdown("plain text"));
    }

    [Fact]
    public void FontDefaultsNeverUseSystemFonts()
    {
        Assert.Equal(Preferences.SansFontDefault, Preferences.ResolveFont("System"));
        Assert.Equal(Preferences.SansFontDefault, Preferences.ResolveFont("Sans"));
        Assert.Equal(Preferences.SerifFontDefault, Preferences.ResolveFont("Serif"));
        Assert.Equal(Preferences.CodeFontDefault, Preferences.ResolveFont("Mono"));
        Assert.Contains("#Geist", Preferences.SansFontDefault);
        Assert.Contains("#Merriweather 48pt", Preferences.SerifFontDefault);
        Assert.Contains("#Cascadia Code", Preferences.CodeFontDefault);
    }

    [Fact]
    public void HtmlToMarkdownConvertsCommonStructures()
    {
        var markdown = HtmlToMarkdown.Convert(
            "<h1>Hi</h1><p>A <strong>bold</strong> word</p><ul><li>one</li><li>two</li></ul><pre><code class=\"language-c\">x++;</code></pre>");
        Assert.Contains("# Hi", markdown);
        Assert.Contains("**bold**", markdown);
        Assert.Contains("- one", markdown);
        Assert.Contains("```c", markdown);
    }

    [Fact]
    public void SearchFindsPrefixMatchesAndSnippets()
    {
        var path = Path.Combine(_dir, "note.templnote");
        File.WriteAllText(path, new JsonObject
        {
            ["format"] = "templnote",
            ["version"] = 1,
            ["blocks"] = new JsonArray
            {
                new JsonObject { ["id"] = "b1", ["type"] = "paragraph", ["text"] = "Hello world, welcome to Templnote" }
            }
        }.ToJsonString());
        var index = new SearchIndex(_dir);
        index.SyncIncremental();
        Assert.Equal(1, index.Count);
        var outcome = index.Search("hel wel");
        Assert.Single(outcome.Results);
        Assert.Equal("b1", outcome.Results[0].BlockId);
        Assert.True(outcome.Results[0].Ranges.Count == 2);
        Assert.Contains("Hello", outcome.Results[0].Snippet);
        Assert.Empty(index.Search("missing").Results);
    }

    [Fact]
    public async Task ControlServerHandlesCommandsAndEvents()
    {
        var config = Path.Combine(_dir, "config");
        Directory.CreateDirectory(config);
        using var host = new EditorHost(Path.Combine(_dir, "journal.sqlite"));
        using var server = new ControlServer(host, config);
        Assert.True(server.Start(0, out var error), error);
        Assert.True(File.Exists(server.EndpointPath));

        using var client = new TcpClient();
        await client.ConnectAsync(IPAddress.Loopback, server.Port);
        using var reader = new StreamReader(client.GetStream(), Encoding.UTF8);
        var writer = new StreamWriter(client.GetStream(), Encoding.UTF8) { AutoFlush = true };
        var token = Json.Str(Json.Get(Json.Parse(File.ReadAllText(server.EndpointPath)) as JsonObject, "token"));

        var events = new Queue<JsonObject>();
        async Task<JsonObject> Call(string method, JsonObject? parameters = null, bool authorized = true)
        {
            var request = new JsonObject
            {
                ["id"] = 1,
                ["token"] = authorized ? token : "wrong",
                ["method"] = method,
                ["params"] = parameters?.DeepClone() ?? new JsonObject()
            };
            await writer.WriteLineAsync(Json.Serialize(request));
            while (true)
            {
                var line = await reader.ReadLineAsync().WaitAsync(TimeSpan.FromSeconds(10));
                var parsed = Json.Parse(line!) as JsonObject ?? throw new InvalidOperationException("bad reply");
                if (parsed.ContainsKey("ok")) return parsed; // skip patch events on subscribed sockets
                events.Enqueue(parsed);
            }
        }

        var unauthorized = await Call("ping", null, false);
        Assert.False(Json.Bool(Json.Get(unauthorized, "ok")));
        Assert.Equal("unauthorized", Json.Str(Json.Get(unauthorized, "error")));
        Assert.True(Json.Bool(Json.Get(Json.Get(await Call("ping"), "result") as JsonObject, "pong")));

        var created = await Call("create", new JsonObject { ["title"] = "Control Note" });
        Assert.True(Json.Bool(Json.Get(created, "ok")));
        Assert.True(File.Exists(Json.Str(Json.Get(Json.Get(created, "result") as JsonObject, "path"))));

        await Call("subscribe");
        var firstBlock = (host.Session.ToJson()["blocks"] as JsonArray)?[0] as JsonObject;
        var command = new JsonObject
        {
            ["type"] = "insertText",
            ["blockId"] = Json.Str(Json.Get(firstBlock, "id")),
            ["position"] = 0,
            ["text"] = "hello"
        };
        var apply = await Call("apply", new JsonObject { ["commands"] = new JsonArray(command) });
        Assert.True(Json.Bool(Json.Get(apply, "ok")), Json.Serialize(apply));
        var eventNode = events.Count > 0
            ? events.Dequeue()
            : Json.Parse((await reader.ReadLineAsync().WaitAsync(TimeSpan.FromSeconds(10)))!) as JsonObject;
        Assert.Equal("patch", Json.Str(Json.Get(eventNode, "event")));
    }

    [Fact]
    public async Task StreamEndRestoresAutoCommit()
    {
        var config = Path.Combine(_dir, "stream-config");
        Directory.CreateDirectory(config);
        using var host = new EditorHost(Path.Combine(_dir, "stream-journal.sqlite"));
        using var server = new ControlServer(host, config);
        Assert.True(server.Start(0, out var error), error);
        using var client = new TcpClient();
        await client.ConnectAsync(IPAddress.Loopback, server.Port);
        using var reader = new StreamReader(client.GetStream(), Encoding.UTF8);
        var writer = new StreamWriter(client.GetStream(), Encoding.UTF8) { AutoFlush = true };
        var token = Json.Str(Json.Get(Json.Parse(File.ReadAllText(server.EndpointPath)) as JsonObject, "token"));

        async Task<JsonObject> Call(string method, JsonObject? parameters = null)
        {
            var request = new JsonObject
            {
                ["id"] = 1,
                ["token"] = token,
                ["method"] = method,
                ["params"] = parameters?.DeepClone() ?? new JsonObject()
            };
            await writer.WriteLineAsync(Json.Serialize(request));
            while (true)
            {
                var line = await reader.ReadLineAsync().WaitAsync(TimeSpan.FromSeconds(10));
                var reply = Json.Parse(line!) as JsonObject ?? throw new InvalidOperationException("bad reply");
                if (reply.ContainsKey("ok")) return reply;
            }
        }

        Assert.True(Json.Bool(Json.Get(await Call("create", new JsonObject { ["title"] = "Stream Note" }), "ok")));
        Assert.True(host.AutoCommit);
        Assert.True(Json.Bool(Json.Get(await Call("stream_start"), "ok")));
        Assert.False(host.AutoCommit);
        Assert.True(Json.Bool(Json.Get(await Call("stream_delta", new JsonObject { ["text"] = "hello" }), "ok")));
        Assert.True(Json.Bool(Json.Get(await Call("stream_end"), "ok")));
        Assert.True(host.AutoCommit);
    }

    [Fact]
    public void HtmlMixedListsKeepDocumentOrder()
    {
        var markdown = HtmlToMarkdown.Convert("<ol><li>first</li></ol><ul><li>second</li></ul>");
        var ol = markdown.IndexOf("1. first", StringComparison.Ordinal);
        var ul = markdown.IndexOf("- second", StringComparison.Ordinal);
        Assert.True(ol >= 0 && ul >= 0);
        Assert.True(ol < ul, markdown);
    }

    [Fact]
    public void SearchIndexSyncIsIdempotent()
    {
        var path = Path.Combine(_dir, "note.templnote");
        File.WriteAllText(path, new JsonObject
        {
            ["format"] = "templnote",
            ["version"] = 1,
            ["blocks"] = new JsonArray
            {
                new JsonObject { ["id"] = "b1", ["type"] = "paragraph", ["text"] = "alpha" }
            }
        }.ToJsonString());
        var index = new SearchIndex(_dir);
        index.SyncIncremental();
        index.SyncIncremental();
        Assert.Equal(1, index.Count);
        Assert.Single(index.Search("alpha").Results);
    }

    [Fact]
    public void LooksLikeMarkdownDetectsExtendedInlineSyntax()
    {
        foreach (var text in new[]
        {
            "*italic*", "_italic_", "`code`", "[label](url)", "![alt](url)",
            "~~~\ncode\n~~~", "Title\n===", "Title\n---",
            "<u>under</u>", "<sub>low</sub>", "<sup>high</sup>", "<code>x</code>"
        })
            Assert.True(MarkdownParser.LooksLikeMarkdown(text), text);
        Assert.False(MarkdownParser.LooksLikeMarkdown("plain text"));
    }

    [Fact]
    public void MarkdownParsesTildeFencesAndSpecialFences()
    {
        var blocks = MarkdownParser.Blocks("~~~js\nlet x = 1;\n~~~\n\n~~~mermaid\ngraph TD;\n~~~\n\n~~~chart\npie\n~~~\n");
        Assert.Equal(new[] { "code", "diagram", "chart" },
            blocks.Select(b => Json.Str(Json.Get(b as JsonObject, "type"))));
        Assert.Equal("js", Json.Str(Json.Get(Json.Get(blocks[0] as JsonObject, "metadata") as JsonObject, "codeLanguage")));
        Assert.Equal("let x = 1;", Json.Str(Json.Get(blocks[0] as JsonObject, "text")));
        Assert.Equal("graph TD;", Json.Str(Json.Get(blocks[1] as JsonObject, "text")));
        Assert.Equal("pie", Json.Str(Json.Get(blocks[2] as JsonObject, "text")));

        var backtick = MarkdownParser.Blocks("```mermaid\nx;\n```\n");
        Assert.Equal("diagram", Json.Str(Json.Get(backtick[0] as JsonObject, "type")));
    }

    [Fact]
    public void MarkdownParsesSetextHeadingsAndKeepsDivider()
    {
        var blocks = MarkdownParser.Blocks("Title\n===\n\nSubtitle\n---\n\n---\n");
        Assert.Equal(new[] { "heading", "heading", "divider" },
            blocks.Select(b => Json.Str(Json.Get(b as JsonObject, "type"))));
        Assert.Equal(1, Json.Int(Json.Get(blocks[0] as JsonObject, "headingLevel")));
        Assert.Equal("Title", Json.Str(Json.Get(blocks[0] as JsonObject, "text")));
        Assert.Equal(2, Json.Int(Json.Get(blocks[1] as JsonObject, "headingLevel")));
        Assert.Equal("Subtitle", Json.Str(Json.Get(blocks[1] as JsonObject, "text")));
    }

    [Fact]
    public void MarkdownParsesEscapedPipesAndTableAlignment()
    {
        var block = MarkdownParser.Blocks("| Left | Center | Right |\n| :--- | :---: | ---: |\n| a \\| b | c | d |\n")[0] as JsonObject;
        var metadata = Json.Get(block, "metadata") as JsonObject;
        var table = Json.Get(metadata, "table") as JsonObject;
        var columns = (JsonArray)Json.Get(table, "columns")!;
        var align = (JsonArray)Json.Get(table, "align")!;
        Assert.Equal(new[] { "left", "center", "right" }, align.Select(Json.Str));
        Assert.Equal(new[] { 160, 160, 160 }, columns.Select(c => Json.Int(Json.Get(c as JsonObject, "width"))));
        var rows = (JsonArray)Json.Get(table, "rows")!;
        var cells = Json.Get(rows[1] as JsonObject, "cells") as JsonObject;
        Assert.Equal("a | b", Json.Str(Json.Get(cells, "c1")));
        Assert.Contains("a | b", Json.Str(Json.Get(metadata, "plainText")));
    }

    [Fact]
    public void MarkdownParsesImageAndMathBlocks()
    {
        var blocks = MarkdownParser.Blocks("![Logo](logo.png?a=1&b=2)\n\n$$\nE = mc^2\n$$\n\n$$x+1$$\n");
        Assert.Equal(new[] { "image", "math", "math" },
            blocks.Select(b => Json.Str(Json.Get(b as JsonObject, "type"))));
        Assert.Equal("Logo", Json.Str(Json.Get(blocks[0] as JsonObject, "text")));
        Assert.Equal("logo.png?a=1&b=2",
            Json.Str(Json.Get(Json.Get(blocks[0] as JsonObject, "metadata") as JsonObject, "imageSource")));
        Assert.Equal("E = mc^2", Json.Str(Json.Get(blocks[1] as JsonObject, "text")));
        Assert.Equal("x+1", Json.Str(Json.Get(blocks[2] as JsonObject, "text")));

        var unclosed = MarkdownParser.Blocks("$$\nnever closed\n");
        Assert.Equal("paragraph", Json.Str(Json.Get(unclosed[0] as JsonObject, "type")));
    }

    [Fact]
    public void MarkdownParsesToggleSyntax()
    {
        var blocks = MarkdownParser.Blocks(
            "- [+] Details\n\n<details>More info</details>\n\n<details>\nmulti\nline\n</details>\n");
        Assert.Equal(new[] { "toggle", "toggle", "toggle" },
            blocks.Select(b => Json.Str(Json.Get(b as JsonObject, "type"))));
        Assert.Equal("Details", Json.Str(Json.Get(blocks[0] as JsonObject, "text")));
        Assert.Equal("More info", Json.Str(Json.Get(blocks[1] as JsonObject, "text")));
        Assert.Equal("multi\nline", Json.Str(Json.Get(blocks[2] as JsonObject, "text")));
        Assert.True(Json.Bool(Json.Get(Json.Get(blocks[0] as JsonObject, "metadata") as JsonObject, "collapsed")));
    }

    [Fact]
    public void MarkdownParsesColumnsAndNestedBlocks()
    {
        var blocks = MarkdownParser.Blocks(
            "before\n\n:::columns 3\n:::column\nFirst\n- item\n:::column\nSecond\n:::\nafter\n");
        Assert.Equal(new[] { "paragraph", "columns", "column", "paragraph", "bullet", "column", "paragraph", "paragraph" },
            blocks.Select(b => Json.Str(Json.Get(b as JsonObject, "type"))));
        var columnsId = Json.Str(Json.Get(blocks[1] as JsonObject, "id"));
        Assert.Equal(3, Json.Int(Json.Get(Json.Get(blocks[1] as JsonObject, "metadata") as JsonObject, "columns")));
        var column1Id = Json.Str(Json.Get(blocks[2] as JsonObject, "id"));
        Assert.Equal(columnsId, Json.Str(Json.Get(blocks[2] as JsonObject, "parentId")));
        Assert.Equal(column1Id, Json.Str(Json.Get(blocks[3] as JsonObject, "parentId")));
        Assert.Equal(column1Id, Json.Str(Json.Get(blocks[4] as JsonObject, "parentId")));
        var column2Id = Json.Str(Json.Get(blocks[5] as JsonObject, "id"));
        Assert.Equal(columnsId, Json.Str(Json.Get(blocks[5] as JsonObject, "parentId")));
        Assert.Equal(column2Id, Json.Str(Json.Get(blocks[6] as JsonObject, "parentId")));
        Assert.Equal(string.Empty, Json.Str(Json.Get(blocks[7] as JsonObject, "parentId")));
        Assert.Equal("after", Json.Str(Json.Get(blocks[7] as JsonObject, "text")));

        var defaults = MarkdownParser.Blocks(":::columns\n:::column\nx\n:::\n");
        Assert.Equal(2, Json.Int(Json.Get(Json.Get(defaults[0] as JsonObject, "metadata") as JsonObject, "columns")));
    }

    [Fact]
    public void MarkdownParserHandlesMalformedColumnsDefensively()
    {
        var blocks = MarkdownParser.Blocks(":::column\norphan\n:::\n:::columns\n:::columns 0\nno close\n");
        Assert.NotEmpty(blocks);
        Assert.All(blocks, block => Assert.False(string.IsNullOrEmpty(Json.Str(Json.Get(block as JsonObject, "id")))));
    }

    [Fact]
    public void MarkdownExporterEmitsIdiomaticMarkdown()
    {
        var markdown = "# Title\n\nParagraph *with* `code`.\n\n- one\n1. two\n- [x] done\n\n> quoted\n\n"
            + "```js\nx();\n```\n\n---\n\n> [!TIP] head up\n\n![Logo](logo.png)\n\n$$x^2$$\n\n"
            + "```mermaid\nx\n```\n\n```chart\ny\n```\n\n- [+] fold\n";
        var output = MarkdownExporter.ToMarkdown(MarkdownParser.Parse(markdown));
        Assert.Contains("# Title", output);
        Assert.Contains("Paragraph *with* `code`.", output);
        Assert.Contains("- one", output);
        Assert.Contains("1. two", output);
        Assert.Contains("- [x] done", output);
        Assert.Contains("> quoted", output);
        Assert.Contains("```js\nx();\n```", output);
        Assert.Contains("---", output);
        Assert.Contains("> [!TIP] head up", output);
        Assert.Contains("![Logo](logo.png)", output);
        Assert.Contains("$$x^2$$", output);
        Assert.Contains("```mermaid\nx\n```", output);
        Assert.Contains("```chart\ny\n```", output);
        Assert.Contains("- [+] fold", output);
        Assert.Equal(output, MarkdownExporter.ToMarkdown(
            (MarkdownParser.Parse(markdown)["blocks"] as JsonArray)!.OfType<JsonObject>()));
    }

    [Fact]
    public void MarkdownExporterEmitsTablesWithAlignmentAndEscapedPipes()
    {
        var output = MarkdownExporter.ToMarkdown(
            MarkdownParser.Parse("| A | B |\n| :---: | ---: |\n| x \\| y | z |\n"));
        Assert.Contains("| A | B |", output);
        Assert.Contains("| :---: | ---: |", output);
        Assert.Contains(@"x \| y", output);
    }

    [Fact]
    public void MarkdownExporterIndentsNestedColumns()
    {
        var output = MarkdownExporter.ToMarkdown(
            MarkdownParser.Parse(":::columns 3\n:::column\nFirst\n:::column\nSecond\n:::\n"));
        Assert.Contains(":::columns 3", output);
        Assert.Contains("\n  :::column", output);
        Assert.Contains("\n    First", output);
        Assert.EndsWith(":::", output);
    }

    [Fact]
    public void HtmlToMarkdownConvertsLinksImagesAndPreservesInlineTags()
    {
        var markdown = HtmlToMarkdown.Convert(
            "<p><a href=\"https://example.com/?a=1&amp;b=2\">site</a> and "
            + "<img src=\"pic.png?x=1&amp;y=2\" alt=\"A &quot;B&quot;\" /></p>"
            + "<p><u>under</u> <sub>low</sub> <sup>high</sup> <code>x</code></p>");
        Assert.Contains("[site](https://example.com/?a=1&b=2)", markdown);
        Assert.Contains("![A \"B\"](pic.png?x=1&y=2)", markdown);
        Assert.Contains("<u>under</u>", markdown);
        Assert.Contains("<sub>low</sub>", markdown);
        Assert.Contains("<sup>high</sup>", markdown);
        Assert.Contains("`x`", markdown);
    }

    [Fact]
    public void MarkdownParserAndExporterHandleGitHubExtensions()
    {
        var md = "---\ntitle: Test\n---\n\n3. third item\n  - nested bullet\n\n[^1]: Footnote body\n\n<details><summary>More</summary>Hidden</details>\n\n    indented();\n";
        var doc = MarkdownParser.Parse(md);
        var exported = MarkdownExporter.ToMarkdown(doc);
        Assert.Contains("---\ntitle: Test\n---", exported);
        Assert.Contains("3. third item", exported);
        Assert.Contains("  - nested bullet", exported);
        Assert.Contains("[^1]: Footnote body", exported);
        Assert.Contains("- [+] More", exported);
        Assert.Contains("```", exported);
    }

    [Fact]
    public void HtmlToMarkdownStripsCfHtmlHeaders()
    {
        var body = "<html><body><p>Hi</p></body></html>";
        var template = "Version:0.9\r\nStartHTML:00000000\r\nEndHTML:00000000\r\n"
            + "StartFragment:00000000\r\nEndFragment:00000000\r\n";
        var start = template.Length;
        var header = template
            .Replace("StartHTML:00000000", "StartHTML:" + start.ToString("D8"), StringComparison.Ordinal)
            .Replace("EndHTML:00000000", "EndHTML:" + (start + body.Length).ToString("D8"), StringComparison.Ordinal);
        var html = header + body;
        Assert.Equal(body, HtmlToMarkdown.StripHtmlHeaders(html));
        Assert.DoesNotContain("Version:", HtmlToMarkdown.Convert(html));

        var invalid = "StartHTML:999\r\nEndHTML:1\r\n<html>x</html>";
        Assert.Equal(invalid, HtmlToMarkdown.StripHtmlHeaders(invalid));
    }

    [Fact]
    public void SearchIndexIndexesFoldersMediaTextAndArbitrarySubstrings()
    {
        var scriptsDir = Path.Combine(_dir, "ScriptsFolder");
        Directory.CreateDirectory(scriptsDir);
        var notePath = Path.Combine(scriptsDir, "SceneOne.templnote");
        File.WriteAllText(notePath, new JsonObject
        {
            ["id"] = "s1",
            ["blocks"] = new JsonArray
            {
                new JsonObject { ["id"] = "b1", ["type"] = "paragraph", ["text"] = "Cinematography stabilization test" }
            }
        }.ToJsonString());
        var srtPath = Path.Combine(scriptsDir, "dialogue.srt");
        File.WriteAllText(srtPath, "1\n00:00:01,000 --> 00:00:03,000\nSubterranean resonance");
        var videoPath = Path.Combine(scriptsDir, "broll_night_01.mp4");
        File.WriteAllBytes(videoPath, new byte[] { 0, 1, 2, 3 });

        using var index = new SearchIndex(_dir, Path.Combine(_dir, "test_index.db"));
        index.SyncIncremental();

        // 1-2 char query matches filenames/folders in RAM, not block body
        var shortFolder = index.Search("Sc");
        Assert.Contains(shortFolder.Results, r => r.DocumentTitle == "ScriptsFolder");
        Assert.Contains(shortFolder.Results, r => r.DocumentTitle == "SceneOne");
        Assert.Empty(index.Search("ma").Results); // "Cinematography" is only in block body

        // 3+ char mid-word substring matches across .templnote, .srt, and .mp4 filename
        var midNote = index.Search("tograp");
        Assert.Contains(midNote.Results, r => r.DocumentPath == notePath && r.BlockId == "b1");

        var midSrt = index.Search("terrane");
        Assert.Contains(midSrt.Results, r => r.DocumentPath == srtPath);

        var mediaHit = index.Search("broll");
        Assert.Contains(mediaHit.Results, r => r.DocumentPath == videoPath && r.Kind == Templnote.Store.IndexedItemKind.Media);

        // Deleting a file removes it on next incremental sync
        File.Delete(srtPath);
        index.SyncIncremental();
        Assert.DoesNotContain(index.Search("terrane").Results, r => r.DocumentPath == srtPath);
    }

    [Fact]
    public void SearchIndexIncludesGridPageProperties()
    {
        var gridDir = Path.Combine(_dir, "GridRows");
        Directory.CreateDirectory(gridDir);
        var rowPath = Path.Combine(gridDir, "Row.templnote");
        File.WriteAllText(rowPath, new JsonObject
        {
            ["id"] = "r1",
            ["gridId"] = "g1",
            ["rowId"] = "row1",
            ["blocks"] = new JsonArray
            {
                new JsonObject { ["id"] = "b1", ["type"] = "heading", ["text"] = "Row" }
            },
            ["properties"] = new JsonObject
            {
                ["status"] = "in_progress",
                ["notes"] = "Zebra migration notes"
            }
        }.ToJsonString());

        using var index = new SearchIndex(_dir, Path.Combine(_dir, "grid_index.db"));
        index.SyncIncremental();

        var hit = index.Search("zebra");
        Assert.Contains(hit.Results, r => r.DocumentPath == rowPath && r.BlockId == "prop:notes");
    }

    [Fact]
    public async Task SearchIndexWatcherDetectsNewFiles()
    {
        var dbPath = Path.Combine(_dir, "watcher_index.db");
        using var index = new SearchIndex(_dir, dbPath, enableWatcher: true);
        index.SyncIncremental();

        var notePath = Path.Combine(_dir, "LiveNote.txt");
        File.WriteAllText(notePath, "Quantum entanglement notes");

        var found = false;
        for (var i = 0; i < 30; i++)
        {
            await Task.Delay(100);
            if (index.Search("entangle").Results.Any(r => r.DocumentPath == notePath))
            {
                found = true;
                break;
            }
        }
        Assert.True(found);
    }

    [Fact]
    public void HtmlToMarkdownHandlesEntitiesInlineCodeAndUtf8Offsets()
    {
        Assert.Equal("`&lt;`", HtmlToMarkdown.Convert("<CODE>&amp;lt;</CODE>"));
        Assert.Equal("`List<int>`", HtmlToMarkdown.Convert("<code>List<int></code>"));
        Assert.Equal("- One", HtmlToMarkdown.Convert("<UL><LI>One</LI></UL>"));

        const string body = "<html><body>Hello — world</body></html>";
        var prefix = "Version:0.9\r\nStartHTML:";
        var bodyStartByte = System.Text.Encoding.UTF8.GetByteCount(prefix + "00000000\r\nEndHTML:00000000\r\n");
        var bodyEndByte = bodyStartByte + System.Text.Encoding.UTF8.GetByteCount(body);
        var cfHtml = $"{prefix}{bodyStartByte:D8}\r\nEndHTML:{bodyEndByte:D8}\r\n{body}";
        Assert.Equal("Hello — world", HtmlToMarkdown.Convert(cfHtml));
    }

    [Fact]
    public void MarkdownRoundTripsExpandedToggleNestedFenceAndNonTablePipe()
    {
        var md = "- [-] Expanded toggle\n\n````csharp\n```\nnested\n```\n````\n\n| just a line starting with pipe";
        var parsed = MarkdownParser.Parse(md);
        var blocks = parsed["blocks"]!.AsArray();
        Assert.Equal("toggle", blocks[0]!["type"]!.GetValue<string>());
        Assert.False(blocks[0]!["metadata"]!["collapsed"]!.GetValue<bool>());
        Assert.Equal("code", blocks[1]!["type"]!.GetValue<string>());
        Assert.Contains("```", blocks[1]!["text"]!.GetValue<string>());
        Assert.Equal("paragraph", blocks[2]!["type"]!.GetValue<string>());

        var exported = MarkdownExporter.ToMarkdown(parsed);
        Assert.Contains("- [-] Expanded toggle", exported);
        Assert.Contains("````csharp", exported);
    }

    [Fact]
    public void MediaAssetHelperCopiesAndResolvesAssets()
    {
        var docPath = Path.Combine(_dir, "note.tn");
        var srcFile = Path.Combine(_dir, "sample.png");
        File.WriteAllBytes(srcFile, new byte[] { 1, 2, 3, 4 });

        var rel = MediaAssetHelper.CopyToAssets(srcFile, docPath);
        Assert.NotNull(rel);
        Assert.StartsWith("assets/", rel!);
        var resolved = MediaAssetHelper.ResolveAssetPath(rel, docPath);
        Assert.True(File.Exists(resolved));

        var pasted = MediaAssetHelper.SaveBytesToAssets(new byte[] { 5, 6, 7 }, ".bmp", docPath);
        Assert.NotNull(pasted);
        Assert.True(File.Exists(MediaAssetHelper.ResolveAssetPath(pasted, docPath)));
        Assert.Equal("https://example.com/a.png", MediaAssetHelper.ResolveAssetPath("https://example.com/a.png", docPath));
        Assert.Equal("1.5 KB", MediaAssetHelper.FormatFileSize(1536));
    }

    [Fact]
    public void SyncedBlockStorePersistsAndTracksPages()
    {
        var vaultDir = Path.Combine(_dir, "syncvault");
        Directory.CreateDirectory(vaultDir);
        var docA = Path.Combine(vaultDir, "pageA.templnote");
        var docB = Path.Combine(vaultDir, "sub", "pageB.templnote");

        var id = SyncedBlockStore.CreateSyncId();
        var e1 = SyncedBlockStore.Upsert(vaultDir, id, "Navbar", "Home | Docs", docA);
        Assert.Equal("Home | Docs", e1.Content);
        Assert.Single(e1.Pages);

        var e2 = SyncedBlockStore.RegisterPage(vaultDir, id, docB);
        Assert.NotNull(e2);
        Assert.Equal(2, e2!.Pages.Count);

        var fetched = SyncedBlockStore.Get(vaultDir, id);
        Assert.NotNull(fetched);
        Assert.Equal("Navbar", fetched!.Title);
        Assert.Equal("Home | Docs", fetched.Content);
    }

    [Fact]
    public void SubpageHelperCreatesAndReadsSummary()
    {
        var parentPath = Path.Combine(_dir, "ProjectHub.templnote");
        File.WriteAllText(parentPath, "{}");

        var first = SubpageHelper.CreateSubpage(parentPath, "Roadmap", "🎯");
        var second = SubpageHelper.CreateSubpage(parentPath, "Roadmap", "🎯");

        Assert.True(File.Exists(first.FullPath));
        Assert.True(File.Exists(second.FullPath));
        Assert.NotEqual(first.FullPath, second.FullPath);
        Assert.Contains("ProjectHub", first.FullPath);

        var summary = SubpageHelper.ReadSummary(first.FullPath);
        Assert.NotNull(summary);
        Assert.Equal("Roadmap", summary!.Title);
        Assert.Equal("🎯", summary.Icon);
    }

    [Fact]
    public void TagStoreNormalizesRegistersAndDeduplicates()
    {
        var vaultDir = Path.Combine(_dir, "tagvault");
        Directory.CreateDirectory(vaultDir);

        var t1 = TagStore.Register(vaultDir, "  Note-taking  ");
        var t2 = TagStore.Register(vaultDir, "note-taking");
        var longTag = TagStore.Register(vaultDir, "ThisTagNameIsWayLongerThanTwentyFourChars");

        Assert.Equal("Note-taking", t1);
        Assert.Equal("note-taking", t2);
        Assert.True(longTag.Length <= TagStore.MaxTagLength);

        var all = TagStore.GetAll(vaultDir);
        Assert.Equal(2, all.Count);
    }
}
