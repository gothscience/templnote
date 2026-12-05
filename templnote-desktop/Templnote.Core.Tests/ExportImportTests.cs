using System.IO.Compression;
using System.Text;
using System.Text.Json.Nodes;
using DocumentFormat.OpenXml.Packaging;
using DocumentFormat.OpenXml.Wordprocessing;
using Templnote.Core;
using Templnote.Engine;
using Xunit;

namespace Templnote.Core.Tests;

public sealed class ExportImportTests
{
    private static JsonObject Doc(params JsonObject[] blocks)
    {
        var arr = new JsonArray();
        foreach (var b in blocks) arr.Add(b);
        return new JsonObject
        {
            ["format"] = "templnote",
            ["version"] = 1,
            ["blocks"] = arr
        };
    }

    private static JsonObject Block(string type, string text, int level = 0, JsonObject? metadata = null)
    {
        var block = new JsonObject
        {
            ["id"] = Guid.NewGuid().ToString("D"),
            ["type"] = type,
            ["text"] = text
        };
        if (level > 0) block["headingLevel"] = level;
        if (metadata is not null) block["metadata"] = metadata;
        return block;
    }

    [Fact]
    public void HtmlExportContainsStyledStructure()
    {
        var doc = Doc(
            Block("heading", "My Title", 1),
            Block("paragraph", "Hello **bold** world"));

        var html = HtmlExporter.ToHtml(doc, "My Title");

        Assert.Contains("<h1", html);
        Assert.Contains("My Title", html);
        Assert.Contains("<strong>bold</strong>", html);
        Assert.Contains("<style>", html);
        Assert.StartsWith("<!DOCTYPE html>", html);
    }

    [Fact]
    public void PdfExportProducesValidPdf()
    {
        var doc = Doc(
            Block("heading", "My Title", 1),
            Block("paragraph", "Hello world, this is a test paragraph for PDF export."),
            Block("bullet", "First item"),
            Block("code", "var x = 1;"));

        var bytes = PdfExporter.ToPdf(doc, "My Title");

        Assert.True(bytes.Length > 400, $"PDF too small: {bytes.Length} bytes");
        Assert.Equal("%PDF", Encoding.ASCII.GetString(bytes[..4]));
    }

    [Fact]
    public void DocxExportIsReadable()
    {
        var doc = Doc(
            Block("heading", "My Title", 1),
            Block("paragraph", "Hello **bold** world"),
            Block("bullet", "Bullet one"),
            Block("bullet", "Bullet two"));

        var bytes = DocxExporter.ToDocx(doc, "My Title");

        using var stream = new MemoryStream(bytes);
        using var wordDoc = WordprocessingDocument.Open(stream, false);
        var text = wordDoc.MainDocumentPart?.Document?.Body?.InnerText ?? string.Empty;
        Assert.Contains("My Title", text);
        Assert.Contains("Hello bold world", text);
        Assert.Contains("Bullet one", text);
    }

    [Fact]
    public void CsvRoundTripsQuotedFields()
    {
        var csv = CsvIO.ToCsv(
            new[] { "Name", "Note" },
            new[]
            {
                new[] { "Alpha", "has, comma" },
                new[] { "Beta \"quoted\"", "line1\nline2" }
            });

        var (headers, rows) = CsvIO.Parse(csv);

        Assert.Equal(new[] { "Name", "Note" }, headers);
        Assert.Equal(2, rows.Count);
        Assert.Equal("has, comma", rows[0][1]);
        Assert.Equal("Beta \"quoted\"", rows[1][0]);
        Assert.Equal("line1\nline2", rows[1][1]);
    }

    [Fact]
    public void CsvTypeInferenceDetectsColumns()
    {
        Assert.Equal("Number", CsvIO.InferTypeName(new[] { "1", "2.5", "300" }));
        Assert.Equal("Date", CsvIO.InferTypeName(new[] { "2026-01-01", "2026-02-03" }));
        Assert.Equal("Checkbox", CsvIO.InferTypeName(new[] { "true", "false" }));
        Assert.Equal("Text", CsvIO.InferTypeName(new[] { "hello", "world" }));
        Assert.Equal(1, CsvIO.InferTitleIndex(new[] { "Due", "Name", "Status" }));
    }

    [Fact]
    public void NotionZipImportRewritesLinksAndAssets()
    {
        using var zipStream = new MemoryStream();
        using (var zip = new ZipArchive(zipStream, ZipArchiveMode.Create, leaveOpen: true))
        {
            AddEntry(zip, "Main Page 0123456789abcdef0123456789abcdef.html",
                "<html><head><title>Main Page</title></head><body>" +
                "<h1>Main Page</h1><p>See <a href=\"Child Page fedcba9876543210fedcba9876543210.html\">Child Page</a></p>" +
                "<figure><img src=\"Main Page/img.png\"></figure></body></html>");
            AddEntry(zip, "Child Page fedcba9876543210fedcba9876543210.html",
                "<html><head><title>Child Page</title></head><body><p>Child body</p></body></html>");
            AddEntry(zip, "Main Page/img.png", new byte[] { 1, 2, 3, 4 });
            AddEntry(zip, "Tasks 00112233445566778899aabbccddeeff.csv", "Name,Status\nTask One,todo\n");
        }
        zipStream.Position = 0;

        var result = NotionImporter.ImportZip(zipStream);

        Assert.Equal(2, result.Pages.Count);
        var main = result.Pages.First(p => p.Title == "Main Page");
        Assert.Contains("[[Child Page]]", main.Markdown);
        Assert.Contains("assets/", main.Markdown);
        Assert.Single(main.Assets);
        Assert.Single(result.CsvGrids);
        Assert.Equal("Name,Status", result.CsvGrids[0].CsvText.Split('\n')[0].Trim());
    }

    [Fact]
    public void EvernoteImportRewritesMedia()
    {
        var pngBytes = new byte[] { 137, 80, 78, 71, 1, 2, 3 };
        var hash = Convert.ToHexString(System.Security.Cryptography.MD5.HashData(pngBytes)).ToLowerInvariant();
        var enex = $@"<?xml version=""1.0"" encoding=""UTF-8""?>
<!DOCTYPE en-export SYSTEM ""http://xml.evernote.com/pub/Edt.dtd"">
<en-export><note><title>Grocery List</title><created>20260101T120000Z</created>
<content><![CDATA[<?xml version=""1.0"" encoding=""UTF-8""?><en-note><div>Milk and eggs</div><en-media type=""image/png"" hash=""{hash}""/></en-note>]]></content>
<resource><data encoding=""base64"">{Convert.ToBase64String(pngBytes)}</data><mime>image/png</mime>
<resource-attributes><file-name>photo.png</file-name></resource-attributes></resource>
</note></en-export>";

        using var stream = new MemoryStream(Encoding.UTF8.GetBytes(enex));
        var result = EvernoteImporter.ImportEnex(stream);

        var page = Assert.Single(result.Pages);
        Assert.Equal("Grocery List", page.Title);
        Assert.Contains("Milk and eggs", page.Markdown);
        Assert.Contains("assets/photo.png", page.Markdown);
        Assert.Single(page.Assets);
    }

    private static void AddEntry(ZipArchive zip, string name, string content)
    {
        var entry = zip.CreateEntry(name);
        using var writer = new StreamWriter(entry.Open());
        writer.Write(content);
    }

    private static void AddEntry(ZipArchive zip, string name, byte[] content)
    {
        var entry = zip.CreateEntry(name);
        using var stream = entry.Open();
        stream.Write(content, 0, content.Length);
    }
}
