using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using PdfSharpCore;
using PdfSharpCore.Drawing;
using PdfSharpCore.Pdf;
using Templnote.Engine;

namespace Templnote.Core;

/// <summary>
/// Renders a block document to a paginated PDF (A4) with PdfSharpCore.
/// Layout is text-first: headings, wrapped paragraphs, lists, code, tables.
/// Images render as placeholders in this version.
/// </summary>
public static class PdfExporter
{
    private const double Margin = 48;
    private const double LineFactor = 1.28;

    public static byte[] ToPdf(
        JsonObject document,
        string? title = null,
        HtmlExporter.GridTableResolver? gridTableProvider = null)
    {
        var blocks = Json.Get(document, "blocks") as JsonArray ?? new JsonArray();
        var doc = new PdfDocument();
        doc.Info.Title = title ?? "Document";
        var layout = new PdfLayout(doc);

        var listCounter = 0;
        foreach (var node in blocks)
        {
            if (node is not JsonObject block) continue;
            var type = Json.Str(Json.Get(block, "type"));
            var text = StripInline(Json.Str(Json.Get(block, "text")));
            var metadata = Json.Get(block, "metadata") as JsonObject;

            switch (type)
            {
                case "heading":
                {
                    listCounter = 0;
                    var level = Math.Clamp(Json.Int(Json.Get(block, "headingLevel"), 1), 1, 6);
                    var size = level switch { 1 => 20.0, 2 => 16.0, 3 => 13.0, _ => 11.5 };
                    layout.Heading(text, size);
                    break;
                }
                case "bullet":
                    layout.Bullet(text, "• ");
                    break;
                case "numberedList":
                    layout.Bullet(text, $"{++listCounter}.  ");
                    break;
                case "todo":
                {
                    listCounter = 0;
                    var box = Json.Bool(Json.Get(metadata, "checked")) ? "[x] " : "[ ] ";
                    layout.Paragraph(box + text);
                    break;
                }
                case "toggle":
                    listCounter = 0;
                    layout.Paragraph(text);
                    break;
                case "quote":
                    listCounter = 0;
                    layout.Quote(StripInline(text));
                    break;
                case "callout":
                    listCounter = 0;
                    layout.Callout(text, metadata);
                    break;
                case "code":
                case "math":
                case "diagram":
                case "chart":
                    listCounter = 0;
                    layout.Code(text);
                    break;
                case "divider":
                    listCounter = 0;
                    layout.Divider();
                    break;
                case "table":
                    listCounter = 0;
                    layout.TableBlock(metadata);
                    break;
                case "gridView":
                {
                    listCounter = 0;
                    var gridId = Json.Str(Json.Get(metadata, "gridId"));
                    if (gridId.Length == 0) gridId = Json.Str(Json.Get(metadata, "databaseId"));
                    var table = gridTableProvider?.Invoke(gridId);
                    if (table is not null) layout.DataTable(table.Value.Headers, table.Value.Rows);
                    else layout.Paragraph("[Database]", italic: true);
                    break;
                }
                case "image":
                    listCounter = 0;
                    layout.Paragraph($"[Image: {(text.Length > 0 ? text : "image")}]", italic: true, gray: true);
                    break;
                case "bookmark":
                case "embed":
                case "file":
                case "audio":
                case "video":
                case "pageLink":
                {
                    listCounter = 0;
                    var url = Json.Str(Json.Get(metadata, "url"));
                    var label = Json.Str(Json.Get(metadata, "title"));
                    if (label.Length == 0) label = text.Length > 0 ? text : url;
                    if (label.Length > 0) layout.Paragraph(url.Length > 0 && url != label ? $"{label} ({url})" : label);
                    break;
                }
                case "footnote":
                    listCounter = 0;
                    layout.Paragraph(text, small: true, gray: true);
                    break;
                case "frontmatter":
                case "tableOfContents":
                case "breadcrumb":
                case "columns":
                case "column":
                    break;
                default:
                    listCounter = 0;
                    if (text.Length > 0) layout.Paragraph(text);
                    break;
            }
        }

        using var stream = new MemoryStream();
        doc.Save(stream, false);
        return stream.ToArray();
    }

    internal static string StripInline(string text)
    {
        var s = text;
        s = Regex.Replace(s, @"\[([^\]]+)\]\(([^)]+)\)", "$1");
        s = Regex.Replace(s, @"\*\*\*([^*]+)\*\*\*", "$1");
        s = Regex.Replace(s, @"\*\*([^*]+)\*\*", "$1");
        s = Regex.Replace(s, @"__([^_]+)__", "$1");
        s = Regex.Replace(s, @"~~([^~]+)~~", "$1");
        s = Regex.Replace(s, @"`([^`]+)`", "$1");
        s = Regex.Replace(s, @"==([^=]+)==", "$1");
        s = Regex.Replace(s, @"<[^>]+>", string.Empty);
        s = Regex.Replace(s, @"\*([^*\n]+)\*", "$1");
        s = Regex.Replace(s, @"_([^_\n]+)_", "$1");
        return s;
    }

    private sealed class PdfLayout
    {
        private readonly PdfDocument _doc;
        private PdfPage _page = null!;
        private XGraphics _gfx = null!;
        private double _y;

        private readonly XFont _body = new("Helvetica", 11);
        private readonly XFont _bodyItalic = new("Helvetica", 11, XFontStyle.Italic);
        private readonly XFont _small = new("Helvetica", 9.5);
        private readonly XFont _code = new("Courier", 9.5);
        private readonly XBrush _black = XBrushes.Black;
        private readonly XBrush _gray = new XSolidBrush(XColor.FromArgb(255, 107, 114, 128));
        private readonly XBrush _calloutFill = new XSolidBrush(XColor.FromArgb(255, 239, 246, 255));

        public PdfLayout(PdfDocument doc)
        {
            _doc = doc;
            NewPage();
        }

        private double PageWidth => _page.Width.Point;
        private double PageHeight => _page.Height.Point;
        private double ContentWidth => PageWidth - Margin * 2;

        private void NewPage()
        {
            _page = _doc.AddPage();
            _page.Size = PageSize.A4;
            _gfx = XGraphics.FromPdfPage(_page);
            _y = Margin;
        }

        private void EnsureSpace(double height)
        {
            if (_y + height > PageHeight - Margin)
            {
                NewPage();
            }
        }

        private List<string> Wrap(string text, XFont font, double width)
        {
            var lines = new List<string>();
            foreach (var paragraph in text.Split('\n'))
            {
                if (paragraph.Length == 0) { lines.Add(string.Empty); continue; }
                var current = string.Empty;
                foreach (var word in paragraph.Split(' ', StringSplitOptions.RemoveEmptyEntries))
                {
                    var candidate = current.Length == 0 ? word : current + " " + word;
                    if (_gfx.MeasureString(candidate, font).Width <= width || current.Length == 0)
                    {
                        if (current.Length == 0 && _gfx.MeasureString(candidate, font).Width > width)
                        {
                            foreach (var chunk in HardBreak(word, font, width)) lines.Add(chunk);
                            current = string.Empty;
                        }
                        else current = candidate;
                    }
                    else
                    {
                        lines.Add(current);
                        current = word;
                        if (_gfx.MeasureString(current, font).Width > width)
                        {
                            foreach (var chunk in HardBreak(word, font, width)) lines.Add(chunk);
                            current = string.Empty;
                        }
                    }
                }
                if (current.Length > 0) lines.Add(current);
            }
            return lines;
        }

        private IEnumerable<string> HardBreak(string word, XFont font, double width)
        {
            var start = 0;
            while (start < word.Length)
            {
                var length = 1;
                while (start + length <= word.Length
                       && _gfx.MeasureString(word[start..(start + length)], font).Width <= width)
                    ++length;
                length = Math.Max(1, length - 1);
                yield return word[start..(start + length)];
                start += length;
            }
        }

        private void DrawLines(List<string> lines, XFont font, XBrush brush, double x, double width, double indent = 0)
        {
            var lineHeight = font.Size * LineFactor;
            foreach (var line in lines)
            {
                EnsureSpace(lineHeight);
                if (line.Length > 0)
                    _gfx.DrawString(line, font, brush, new XPoint(x + indent, _y), XStringFormats.TopLeft);
                _y += lineHeight;
            }
        }

        public void Heading(string text, double size)
        {
            if (text.Length == 0) return;
            var font = new XFont("Helvetica", size, XFontStyle.Bold);
            _y += size * 0.5;
            DrawLines(Wrap(text, font, ContentWidth), font, _black, Margin, ContentWidth);
            _y += size * 0.35;
        }

        public void Paragraph(string text, bool italic = false, bool gray = false, bool small = false)
        {
            if (text.Length == 0) { _y += 4; return; }
            var font = small ? _small : italic ? _bodyItalic : _body;
            var lines = Wrap(text, font, ContentWidth);
            DrawLines(lines, font, gray ? _gray : _black, Margin, ContentWidth);
            _y += 5;
        }

        public void Bullet(string text, string marker)
        {
            var font = _body;
            var lines = Wrap(text, font, ContentWidth - 18);
            var lineHeight = font.Size * LineFactor;
            if (lines.Count == 0) lines.Add(string.Empty);
            EnsureSpace(lineHeight);
            _gfx.DrawString(marker, font, _black, new XPoint(Margin, _y), XStringFormats.TopLeft);
            DrawLines(lines, font, _black, Margin + 18, ContentWidth - 18);
            _y += 2;
        }

        public void Quote(string text)
        {
            var lines = Wrap(text, _bodyItalic, ContentWidth - 18);
            _gfx.DrawLine(new XPen(XColor.FromArgb(255, 209, 213, 219), 2.2),
                Margin + 2, _y, Margin + 2, _y + lines.Count * _body.Size * LineFactor);
            DrawLines(lines, _bodyItalic, _gray, Margin + 18, ContentWidth - 18);
            _y += 4;
        }

        public void Callout(string text, JsonObject? metadata)
        {
            var lines = Wrap(text, _body, ContentWidth - 24);
            var height = lines.Count * _body.Size * LineFactor + 12;
            EnsureSpace(height);
            _gfx.DrawRectangle(_calloutFill, Margin, _y, ContentWidth, height);
            var savedY = _y;
            _y += 6;
            DrawLines(lines, _body, _black, Margin + 12, ContentWidth - 24);
            _y = savedY + height + 6;
        }

        public void Code(string text)
        {
            var font = _code;
            var lines = new List<string>();
            foreach (var rawLine in text.Split('\n'))
            {
                if (rawLine.Length == 0) { lines.Add(string.Empty); continue; }
                if (_gfx.MeasureString(rawLine, font).Width <= ContentWidth) lines.Add(rawLine);
                else lines.AddRange(HardBreak(rawLine, font, ContentWidth));
            }
            DrawLines(lines, font, _black, Margin, ContentWidth);
            _y += 5;
        }

        public void Divider()
        {
            EnsureSpace(18);
            _y += 8;
            _gfx.DrawLine(new XPen(XColor.FromArgb(255, 209, 213, 219), 0.8), Margin, _y, Margin + ContentWidth, _y);
            _y += 10;
        }

        public void TableBlock(JsonObject? metadata)
        {
            var table = Json.Get(metadata, "table") as JsonObject;
            if (table is null) return;
            var columns = Json.Get(table, "columns") as JsonArray;
            var rows = Json.Get(table, "rows") as JsonArray;
            if (columns is null || rows is null || columns.Count == 0) return;
            var ids = columns.OfType<JsonObject>().Select(c => Json.Str(Json.Get(c, "id"))).ToList();
            var rowTexts = rows.OfType<JsonObject>()
                .Select(r =>
                {
                    var cells = Json.Get(r, "cells") as JsonObject;
                    return ids.Select(id => cells is null ? string.Empty : StripInline(Json.Str(Json.Get(cells, id)))).ToList();
                })
                .ToList();
            DataTable(ids.Select(id => id).ToList(), rowTexts, headerIsIds: true);
        }

        public void DataTable(List<string> headers, List<List<string>> rows, bool headerIsIds = false)
        {
            if (headers.Count == 0) return;
            var colW = ContentWidth / headers.Count;
            var font = _small;
            var lineHeight = font.Size * LineFactor;

            void DrawRow(IReadOnlyList<string> cells, bool header)
            {
                var wrapped = cells.Select(c => Wrap(c, font, colW - 8)).ToList();
                var rowHeight = Math.Max(1, wrapped.Max(w => w.Count)) * lineHeight + 6;
                EnsureSpace(rowHeight);
                var rowY = _y;
                var rowFont = header ? new XFont("Helvetica", 9.5, XFontStyle.Bold) : font;
                if (header)
                    _gfx.DrawRectangle(new XSolidBrush(XColor.FromArgb(255, 243, 244, 246)), Margin, rowY, ContentWidth, rowHeight);
                for (var c = 0; c < cells.Count; ++c)
                {
                    var cellX = Margin + c * colW;
                    var cy = rowY + 3;
                    foreach (var line in wrapped[c])
                    {
                        if (line.Length > 0)
                            _gfx.DrawString(line, rowFont, _black, new XPoint(cellX + 4, cy), XStringFormats.TopLeft);
                        cy += lineHeight;
                    }
                }
                _gfx.DrawLine(new XPen(XColor.FromArgb(255, 209, 213, 219), 0.6), Margin, rowY + rowHeight, Margin + ContentWidth, rowY + rowHeight);
                _y = rowY + rowHeight;
            }

            DrawRow(headers, header: true);
            foreach (var row in rows)
            {
                var cells = new List<string>();
                for (var i = 0; i < headers.Count; ++i)
                    cells.Add(i < row.Count ? row[i] : string.Empty);
                DrawRow(cells, header: false);
            }
            _y += 6;
        }
    }
}
