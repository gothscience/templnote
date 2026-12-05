using System.Globalization;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using DocumentFormat.OpenXml;
using DocumentFormat.OpenXml.Packaging;
using DocumentFormat.OpenXml.Wordprocessing;
using A = DocumentFormat.OpenXml.Drawing;
using DW = DocumentFormat.OpenXml.Drawing.Wordprocessing;
using PIC = DocumentFormat.OpenXml.Drawing.Pictures;
using Templnote.Engine;

namespace Templnote.Core;

/// <summary>
/// Renders a block document to a .docx (WordprocessingML) stream: styled
/// headings, lists with real numbering, tables, callouts as shaded single-cell
/// tables, embedded images, and inline formatting/colors from spans+markdown.
/// </summary>
public static partial class DocxExporter
{
    public static byte[] ToDocx(
        JsonObject document,
        string? title = null,
        string? documentDirectory = null,
        HtmlExporter.GridTableResolver? gridTableProvider = null)
    {
        var blocks = Json.Get(document, "blocks") as JsonArray ?? new JsonArray();
        using var stream = new MemoryStream();
        using (var wordDoc = WordprocessingDocument.Create(stream, WordprocessingDocumentType.Document, false))
        {
            var mainPart = wordDoc.AddMainDocumentPart();
            mainPart.Document = new DocumentFormat.OpenXml.Wordprocessing.Document();
            var body = mainPart.Document.AppendChild(new Body());
            var numbering = new NumberingBuilder(mainPart);
            CreateStyles(mainPart);
            if (title is { Length: > 0 })
                body.AppendChild(ParagraphRuns(new List<OpenXmlElement>
                {
                    MakeRun(title, bold: true, sizeHalfPoints: 40)
                }, styleId: "Heading1"));

            var ctx = new Ctx(mainPart, numbering, documentDirectory, gridTableProvider);
            foreach (var node in blocks)
            {
                if (node is not JsonObject block) continue;
                ctx.Emit(block, body);
            }
            mainPart.Document.Save();
        }
        return stream.ToArray();
    }

    private sealed class Ctx
    {
        private readonly MainDocumentPart _main;
        private readonly NumberingBuilder _numbering;
        private readonly string? _docDir;
        private readonly HtmlExporter.GridTableResolver? _gridProvider;
        private int _currentListNumId;
        private bool _currentListIsDecimal;
        private int _imageId;

        public Ctx(MainDocumentPart main, NumberingBuilder numbering, string? docDir,
            HtmlExporter.GridTableResolver? gridProvider)
        {
            _main = main;
            _numbering = numbering;
            _docDir = docDir;
            _gridProvider = gridProvider;
        }

        private void ResetList()
        {
            _currentListNumId = 0;
        }

        public void Emit(JsonObject block, Body body)
        {
            var type = Json.Str(Json.Get(block, "type"));
            var text = Json.Str(Json.Get(block, "text"));
            var metadata = Json.Get(block, "metadata") as JsonObject;
            var spans = metadata is null
                ? (IReadOnlyList<BlockSpan>)Array.Empty<BlockSpan>()
                : BlockSpanOps.Parse(Json.ToVariant(Json.Get(metadata, BlockSpan.MetadataKey)));

            switch (type)
            {
                case "heading":
                {
                    ResetList();
                    var level = Math.Clamp(Json.Int(Json.Get(block, "headingLevel"), 1), 1, 6);
                    body.AppendChild(ParagraphRuns(BuildRuns(text, spans), styleId: "Heading" + level));
                    break;
                }
                case "bullet":
                    EmitListItem(body, text, spans, decimalList: false);
                    break;
                case "numberedList":
                    EmitListItem(body, text, spans, decimalList: true);
                    break;
                case "todo":
                {
                    ResetList();
                    var prefix = Json.Bool(Json.Get(metadata, "checked")) ? "[x] " : "[ ] ";
                    var runs = new List<OpenXmlElement> { MakeRun(prefix) };
                    runs.AddRange(BuildRuns(text, spans));
                    body.AppendChild(ParagraphRuns(runs));
                    break;
                }
                case "quote":
                    ResetList();
                    body.AppendChild(ParagraphRuns(BuildRuns(text, spans), styleId: "Quote"));
                    break;
                case "callout":
                {
                    ResetList();
                    var kind = Json.Str(Json.Get(metadata, "calloutType")).ToLowerInvariant();
                    var fill = kind switch
                    {
                        "tip" => "E2EFDA",
                        "warning" => "FFF2CC",
                        "important" => "E8DAEF",
                        "caution" => "FCE4EC",
                        _ => "DCE6F1"
                    };
                    var table = new Table();
                    table.AppendChild(new TableProperties(
                        new TableWidth { Width = "5000", Type = TableWidthUnitValues.Pct },
                        new TableBorders(
                            LeftBorder(fill), TopBorder(fill), RightBorder(fill), BottomBorder(fill))));
                    var cell = new TableCell(new TableCellProperties(new Shading { Val = ShadingPatternValues.Clear, Fill = fill }));
                    cell.AppendChild(ParagraphRuns(BuildRuns(text, spans)));
                    table.AppendChild(new TableRow(cell));
                    body.AppendChild(table);
                    body.AppendChild(new Paragraph());
                    break;
                }
                case "code":
                case "math":
                case "diagram":
                case "chart":
                    ResetList();
                    foreach (var line in text.Split('\n'))
                        body.AppendChild(ParagraphRuns(new List<OpenXmlElement> { MakeRun(line, font: "Consolas", sizeHalfPoints: 19) }, styleId: "CodeBlock"));
                    break;
                case "divider":
                    ResetList();
                    body.AppendChild(new Paragraph(new ParagraphProperties(new ParagraphBorders(
                        new BottomBorder { Val = BorderValues.Single, Size = 6, Color = "BFBFBF" }))));
                    break;
                case "table":
                    ResetList();
                    var tableBlock = BuildTableBlock(metadata);
                    if (tableBlock is not null) body.AppendChild(tableBlock);
                    break;
                case "gridView":
                {
                    ResetList();
                    var gridId = Json.Str(Json.Get(metadata, "gridId"));
                    if (gridId.Length == 0) gridId = Json.Str(Json.Get(metadata, "databaseId"));
                    var data = _gridProvider?.Invoke(gridId);
                    if (data is not null) body.AppendChild(BuildDataTable(data.Value.Headers, data.Value.Rows));
                    else body.AppendChild(ParagraphRuns(new List<OpenXmlElement> { MakeRun("[Database]", italic: true) }));
                    break;
                }
                case "image":
                {
                    ResetList();
                    var para = ImageParagraph(text, Json.Str(Json.Get(metadata, "imageSource")));
                    if (para is not null) body.AppendChild(para);
                    else if (text.Length > 0) body.AppendChild(ParagraphRuns(BuildRuns(text, spans)));
                    break;
                }
                case "bookmark":
                case "embed":
                case "file":
                case "audio":
                case "video":
                case "pageLink":
                {
                    ResetList();
                    var url = Json.Str(Json.Get(metadata, "url"));
                    var pagePath = Json.Str(Json.Get(metadata, "pagePath"));
                    var href = url.Length > 0 ? url : pagePath;
                    var label = Json.Str(Json.Get(metadata, "title"));
                    if (label.Length == 0) label = text.Length > 0 ? text : href;
                    if (label.Length > 0)
                    {
                        var runs = href.Length > 0
                            ? new List<OpenXmlElement> { MakeHyperlink(href, new List<OpenXmlElement> { MakeRun(label, underline: true, colorHex: "2563EB") }) }
                            : BuildRuns(label, spans);
                        body.AppendChild(ParagraphRuns(runs));
                    }
                    break;
                }
                case "footnote":
                    ResetList();
                    body.AppendChild(ParagraphRuns(BuildRuns(text, spans)));
                    break;
                case "frontmatter":
                case "tableOfContents":
                case "breadcrumb":
                case "columns":
                case "column":
                    break;
                default:
                    ResetList();
                    if (text.Length > 0) body.AppendChild(ParagraphRuns(BuildRuns(text, spans)));
                    break;
            }
        }

        private void EmitListItem(Body body, string text, IReadOnlyList<BlockSpan> spans, bool decimalList)
        {
            if (_currentListNumId == 0 || _currentListIsDecimal != decimalList)
            {
                _currentListNumId = _numbering.NextInstance(decimalList ? 1 : 0);
                _currentListIsDecimal = decimalList;
            }
            var pPr = new ParagraphProperties(
                new NumberingProperties(
                    new NumberingLevelReference { Val = 0 },
                    new NumberingId { Val = _currentListNumId }));
            var para = new Paragraph(pPr);
            para.Append(BuildRuns(text, spans));
            body.AppendChild(para);
        }

        private Table? BuildTableBlock(JsonObject? metadata)
        {
            var tableObj = Json.Get(metadata, "table") as JsonObject;
            if (tableObj is null) return null;
            var columns = Json.Get(tableObj, "columns") as JsonArray;
            var rows = Json.Get(tableObj, "rows") as JsonArray;
            if (columns is null || rows is null || columns.Count == 0) return null;
            var ids = columns.OfType<JsonObject>().Select(c => Json.Str(Json.Get(c, "id"))).ToList();
            var dataRows = rows.OfType<JsonObject>().Select(r =>
            {
                var cells = Json.Get(r, "cells") as JsonObject;
                return ids.Select(id => cells is null ? string.Empty : Json.Str(Json.Get(cells, id))).ToList();
            }).ToList();
            return BuildDataTable(ids, dataRows, headerBold: true);
        }

        private Table BuildDataTable(List<string> headers, List<List<string>> rows, bool headerBold = true)
        {
            var table = new Table();
            table.AppendChild(new TableProperties(
                new TableWidth { Width = "5000", Type = TableWidthUnitValues.Pct },
                new TableBorders(
                    LeftBorder("BFBFBF"), TopBorder("BFBFBF"), RightBorder("BFBFBF"), BottomBorder("BFBFBF"),
                    new InsideHorizontalBorder { Val = BorderValues.Single, Size = 4, Color = "BFBFBF" },
                    new InsideVerticalBorder { Val = BorderValues.Single, Size = 4, Color = "BFBFBF" })));

            void AddRow(IReadOnlyList<string> cells, bool header)
            {
                var tr = new TableRow();
                foreach (var cellText in cells)
                {
                    var tc = new TableCell();
                    if (header)
                        tc.AppendChild(new TableCellProperties(new Shading { Val = ShadingPatternValues.Clear, Fill = "F3F4F6" }));
                    tc.AppendChild(new Paragraph(MakeRun(cellText, bold: header)));
                    tr.AppendChild(tc);
                }
                table.AppendChild(tr);
            }

            if (headers.Count > 0) AddRow(headers, headerBold);
            foreach (var row in rows)
            {
                var cells = new List<string>();
                for (var i = 0; i < headers.Count; ++i)
                    cells.Add(i < row.Count ? row[i] : string.Empty);
                AddRow(cells, header: false);
            }
            return table;
        }

        private Paragraph? ImageParagraph(string altText, string src)
        {
            if (_docDir is null || string.IsNullOrWhiteSpace(src)) return null;
            try
            {
                var candidate = Path.IsPathRooted(src) ? src : Path.Combine(_docDir, src);
                if (!File.Exists(candidate)) return null;
                var ext = Path.GetExtension(candidate).ToLowerInvariant();
                PartTypeInfo? partType = ext switch
                {
                    ".png" => ImagePartType.Png,
                    ".jpg" or ".jpeg" => ImagePartType.Jpeg,
                    ".gif" => ImagePartType.Gif,
                    ".bmp" => ImagePartType.Bmp,
                    _ => null
                };
                if (partType is null) return null;
                var bytes = File.ReadAllBytes(candidate);
                var part = _main.AddImagePart(partType.Value);
                using (var imageStream = new MemoryStream(bytes))
                    part.FeedData(imageStream);
                var relId = _main.GetIdOfPart(part);
                var (cx, cy) = ImageExtent(bytes, ext);
                var drawing = BuildDrawing(relId, cx, cy, ++_imageId, altText);
                return new Paragraph(new Run(drawing));
            }
            catch { return null; }
        }

        private Hyperlink MakeHyperlink(string url, List<OpenXmlElement> runs)
        {
            var hyperlink = new Hyperlink { History = true };
            if (Uri.TryCreate(url, UriKind.Absolute, out var uri))
                hyperlink.Id = _main.AddHyperlinkRelationship(uri, true).Id;
            hyperlink.Append(runs);
            return hyperlink;
        }

        private List<OpenXmlElement> BuildRuns(string text, IReadOnlyList<BlockSpan> spans)
        {
            var relevant = spans
                .Where(s => s.Kind is BlockSpan.Color or BlockSpan.Highlight or BlockSpan.Link)
                .ToList();
            if (relevant.Count == 0) return TokenizeInline(text, null, null, null);

            var points = new SortedSet<int> { 0, text.Length };
            foreach (var span in relevant)
            {
                points.Add(Math.Clamp(span.Start, 0, text.Length));
                points.Add(Math.Clamp(span.End, 0, text.Length));
            }
            var ordered = points.ToList();
            var result = new List<OpenXmlElement>();
            for (var i = 0; i < ordered.Count - 1; ++i)
            {
                var start = ordered[i];
                var end = ordered[i + 1];
                if (end <= start) continue;
                var segment = text[start..end];
                var active = relevant.Where(s => s.Start <= start && s.End >= end).ToList();
                var colorSpan = active.FirstOrDefault(s => s.Kind == BlockSpan.Color);
                var highlightSpan = active.FirstOrDefault(s => s.Kind == BlockSpan.Highlight);
                var linkSpan = active.FirstOrDefault(s => s.Kind == BlockSpan.Link);
                var runs = TokenizeInline(segment,
                    colorSpan is null ? null : HtmlExporter.ColorHex(colorSpan.Value)[1..],
                    highlightSpan is null ? null : HighlightValue(highlightSpan.Value),
                    null);
                if (linkSpan is not null && linkSpan.Value.Length > 0)
                    result.Add(MakeHyperlink(linkSpan.Value, runs));
                else result.AddRange(runs);
            }
            return result;
        }

        private List<OpenXmlElement> TokenizeInline(string text, string? colorHex, string? highlight, string? _)
        {
            var result = new List<OpenXmlElement>();
            var pos = 0;
            while (pos < text.Length)
            {
                var match = InlineTokenRegex().Match(text, pos);
                if (!match.Success || match.Index >= text.Length)
                {
                    AppendRun(result, text[pos..], colorHex, highlight);
                    break;
                }
                if (match.Index > pos)
                    AppendRun(result, text[pos..match.Index], colorHex, highlight);

                var token = match.Value;
                if (match.Groups["bold"].Success)
                    result.Add(MakeRun(match.Groups["bold"].Value, bold: true, colorHex: colorHex, highlight: highlight));
                else if (match.Groups["italic"].Success)
                    result.Add(MakeRun(match.Groups["italic"].Value, italic: true, colorHex: colorHex, highlight: highlight));
                else if (match.Groups["code"].Success)
                    result.Add(MakeRun(match.Groups["code"].Value, font: "Consolas", colorHex: colorHex, highlight: highlight));
                else if (match.Groups["strike"].Success)
                    result.Add(MakeRun(match.Groups["strike"].Value, strike: true, colorHex: colorHex, highlight: highlight));
                else if (match.Groups["mark"].Success)
                    result.Add(MakeRun(match.Groups["mark"].Value, colorHex: colorHex, highlight: highlight ?? "yellow"));
                else if (match.Groups["linkLabel"].Success)
                {
                    var url = match.Groups["linkUrl"].Value;
                    var labelRuns = new List<OpenXmlElement>
                    {
                        MakeRun(match.Groups["linkLabel"].Value, underline: true, colorHex: colorHex ?? "2563EB", highlight: highlight)
                    };
                    result.Add(MakeHyperlink(url, labelRuns));
                }
                else if (match.Groups["underline"].Success)
                    result.Add(MakeRun(match.Groups["underline"].Value, underline: true, colorHex: colorHex, highlight: highlight));
                else if (match.Groups["sub"].Success)
                    result.Add(MakeRun(match.Groups["sub"].Value, subscript: true, colorHex: colorHex, highlight: highlight));
                else if (match.Groups["sup"].Success)
                    result.Add(MakeRun(match.Groups["sup"].Value, superscript: true, colorHex: colorHex, highlight: highlight));
                else
                    AppendRun(result, token, colorHex, highlight);

                pos = match.Index + match.Length;
            }
            return result;
        }

        private void AppendRun(List<OpenXmlElement> result, string text, string? colorHex, string? highlight)
        {
            if (text.Length == 0) return;
            result.Add(MakeRun(text, colorHex: colorHex, highlight: highlight));
        }
    }

    [System.Text.RegularExpressions.GeneratedRegex(
        @"\*\*(?<bold>[^*]+)\*\*|\*(?<italic>[^*]+)\*|`(?<code>[^`]+)`|~~(?<strike>[^~]+)~~|==(?<mark>[^=]+)==|\[(?<linkLabel>[^\]]+)\]\((?<linkUrl>[^)\s]+)\)|<u>(?<underline>.*?)</u>|<sub>(?<sub>.*?)</sub>|<sup>(?<sup>.*?)</sup>",
        RegexOptions.IgnoreCase)]
    private static partial Regex InlineTokenRegex();

    private static HighlightColorValues WordHighlight(string name) => name switch
    {
        "red" => HighlightColorValues.Red,
        "green" => HighlightColorValues.Green,
        "blue" => HighlightColorValues.Blue,
        "cyan" => HighlightColorValues.Cyan,
        "magenta" => HighlightColorValues.Magenta,
        "darkBlue" => HighlightColorValues.DarkBlue,
        "darkCyan" => HighlightColorValues.DarkCyan,
        "darkGray" => HighlightColorValues.DarkGray,
        "darkGreen" => HighlightColorValues.DarkGreen,
        "darkMagenta" => HighlightColorValues.DarkMagenta,
        "darkRed" => HighlightColorValues.DarkRed,
        "darkYellow" => HighlightColorValues.DarkYellow,
        "lightGray" => HighlightColorValues.LightGray,
        "black" => HighlightColorValues.Black,
        "none" => HighlightColorValues.None,
        _ => HighlightColorValues.Yellow
    };

    private static string HighlightValue(string colorName) => colorName switch
    {
        "red" => "red",
        "green" => "green",
        "blue" => "blue",
        "yellow" => "yellow",
        "pink" => "magenta",
        "purple" => "darkMagenta",
        "orange" or "brown" => "darkYellow",
        "gray" => "darkGray",
        _ => "yellow"
    };

    private static Run MakeRun(
        string text,
        bool bold = false,
        bool italic = false,
        bool strike = false,
        bool underline = false,
        string? font = null,
        int? sizeHalfPoints = null,
        string? colorHex = null,
        string? highlight = null,
        bool superscript = false,
        bool subscript = false)
    {
        var run = new Run();
        var rp = new RunProperties();
        if (font is not null) rp.Append(new RunFonts { Ascii = font, HighAnsi = font });
        if (bold) rp.Append(new Bold());
        if (italic) rp.Append(new Italic());
        if (strike) rp.Append(new Strike());
        if (colorHex is not null) rp.Append(new Color { Val = colorHex });
        if (sizeHalfPoints is not null) rp.Append(new FontSize { Val = sizeHalfPoints.Value.ToString(CultureInfo.InvariantCulture) });
        if (highlight is not null) rp.Append(new Highlight { Val = WordHighlight(highlight) });
        if (underline) rp.Append(new Underline { Val = UnderlineValues.Single });
        if (superscript) rp.Append(new VerticalTextAlignment { Val = VerticalPositionValues.Superscript });
        if (subscript) rp.Append(new VerticalTextAlignment { Val = VerticalPositionValues.Subscript });
        if (rp.HasChildren) run.Append(rp);
        // Preserve line breaks inside multi-line run text.
        var lines = text.Split('\n');
        for (var i = 0; i < lines.Length; ++i)
        {
            if (i > 0) run.Append(new Break());
            if (lines[i].Length > 0) run.Append(new Text(lines[i]) { Space = SpaceProcessingModeValues.Preserve });
        }
        return run;
    }

    private static Paragraph ParagraphRuns(List<OpenXmlElement> runs, string? styleId = null)
    {
        var para = new Paragraph();
        if (styleId is not null)
            para.AppendChild(new ParagraphProperties(new ParagraphStyleId { Val = styleId }));
        para.Append(runs);
        return para;
    }

    private static LeftBorder LeftBorder(string color) => new() { Val = BorderValues.Single, Size = 4, Color = color };
    private static TopBorder TopBorder(string color) => new() { Val = BorderValues.Single, Size = 4, Color = color };
    private static RightBorder RightBorder(string color) => new() { Val = BorderValues.Single, Size = 4, Color = color };
    private static BottomBorder BottomBorder(string color) => new() { Val = BorderValues.Single, Size = 4, Color = color };

    [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.AggressiveInlining)]
    private static Drawing BuildDrawing(string relId, long cx, long cy, int id, string name)
        => new(
            new DW.Inline(new DW.Extent { Cx = cx, Cy = cy },
                new DW.EffectExtent { LeftEdge = 0, TopEdge = 0, RightEdge = 0, BottomEdge = 0 },
                new DW.DocProperties { Id = new UInt32Value((uint)id), Name = name.Length > 0 ? name : "Image" },
                new A.Graphic(new A.GraphicData(
                    new PIC.Picture(
                        new PIC.NonVisualPictureProperties(
                            new PIC.NonVisualDrawingProperties { Id = new UInt32Value(0u), Name = name.Length > 0 ? name : "Image" },
                            new PIC.NonVisualPictureDrawingProperties()),
                        new PIC.BlipFill(
                            new A.Blip { Embed = relId },
                            new A.Stretch(new A.FillRectangle())),
                        new PIC.ShapeProperties(
                            new A.Transform2D(new A.Offset { X = 0, Y = 0 }, new A.Extents { Cx = cx, Cy = cy }),
                            new A.PresetGeometry(new A.AdjustValueList()) { Preset = A.ShapeTypeValues.Rectangle }))
                ) { Uri = "http://schemas.openxmlformats.org/drawingml/2006/picture" })));

    private static (long Cx, long Cy) ImageExtent(byte[] bytes, string ext)
    {
        const long maxCx = 6L * 914400;
        var (w, h) = ext switch
        {
            ".png" => PngSize(bytes),
            ".gif" => GifSize(bytes),
            ".bmp" => BmpSize(bytes),
            _ => JpegSize(bytes)
        };
        if (w <= 0 || h <= 0) return (maxCx, maxCx * 2 / 3);
        var cx = Math.Min(maxCx, (long)w * 9525);
        var cy = (long)(cx * ((double)h / w));
        return (cx, Math.Max(1, cy));
    }

    private static (int W, int H) PngSize(byte[] b)
        => b.Length >= 24 ? (BitConverter.ToInt32(b.AsSpan(16, 4).ToArray().Reverse().ToArray()), BitConverter.ToInt32(b.AsSpan(20, 4).ToArray().Reverse().ToArray())) : (0, 0);

    private static (int W, int H) GifSize(byte[] b)
        => b.Length >= 10 ? (BitConverter.ToUInt16(b, 6), BitConverter.ToUInt16(b, 8)) : (0, 0);

    private static (int W, int H) BmpSize(byte[] b)
        => b.Length >= 26 ? (BitConverter.ToInt32(b, 18), Math.Abs(BitConverter.ToInt32(b, 22))) : (0, 0);

    private static (int W, int H) JpegSize(byte[] b)
    {
        var i = 2;
        while (i + 9 < b.Length)
        {
            if (b[i] != 0xFF) { ++i; continue; }
            var marker = b[i + 1];
            if (marker is 0xC0 or 0xC1 or 0xC2)
            {
                var h = (b[i + 5] << 8) | b[i + 6];
                var w = (b[i + 7] << 8) | b[i + 8];
                return (w, h);
            }
            var len = (b[i + 2] << 8) | b[i + 3];
            if (len < 2) break;
            i += 2 + len;
        }
        return (0, 0);
    }

    private sealed class NumberingBuilder
    {
        private readonly NumberingDefinitionsPart _part;
        private readonly Numbering _numbering;
        private int _nextNumId = 1;

        public NumberingBuilder(MainDocumentPart main)
        {
            _part = main.NumberingDefinitionsPart ?? main.AddNewPart<NumberingDefinitionsPart>();
            _numbering = new Numbering();
            _part.Numbering = _numbering;

            _numbering.AppendChild(BuildAbstract(0, isDecimal: false));
            _numbering.AppendChild(BuildAbstract(1, isDecimal: true));
        }

        public int NextInstance(int abstractId)
        {
            var numId = _nextNumId++;
            var instance = new NumberingInstance { NumberID = numId };
            instance.AppendChild(new AbstractNumId { Val = abstractId });
            _numbering.AppendChild(instance);
            return numId;
        }

        private static AbstractNum BuildAbstract(int id, bool isDecimal)
        {
            var abstractNum = new AbstractNum { AbstractNumberId = id };
            var level = new Level { LevelIndex = 0 };
            level.Append(new NumberingFormat { Val = isDecimal ? NumberFormatValues.Decimal : NumberFormatValues.Bullet });
            level.Append(new LevelText { Val = isDecimal ? "%1." : "•" });
            level.Append(new ParagraphProperties(new Indentation { Left = "360", Hanging = "360" }));
            abstractNum.AppendChild(level);
            return abstractNum;
        }
    }

    private static void CreateStyles(MainDocumentPart main)
    {
        var stylesPart = main.StyleDefinitionsPart ?? main.AddNewPart<StyleDefinitionsPart>();
        var styles = new Styles();

        Style MakeStyle(string id, string name, int? sizeHalfPoints, bool bold, string? after, string? before, bool italic = false, string? font = null, string? color = null, string? shading = null)
        {
            var style = new Style { Type = StyleValues.Paragraph, StyleId = id };
            style.Append(new StyleName { Val = name });
            style.Append(new BasedOn { Val = "Normal" });
            var pPr = new ParagraphProperties();
            if (before is not null || after is not null)
            {
                var spacing = new SpacingBetweenLines();
                if (before is not null) spacing.Before = before;
                if (after is not null) spacing.After = after;
                pPr.Append(spacing);
            }
            if (shading is not null)
                pPr.Append(new Shading { Val = ShadingPatternValues.Clear, Fill = shading });
            if (pPr.HasChildren) style.Append(pPr);
            var rPr = new RunProperties();
            if (font is not null) rPr.Append(new RunFonts { Ascii = font, HighAnsi = font });
            if (bold) rPr.Append(new Bold());
            if (italic) rPr.Append(new Italic());
            if (color is not null) rPr.Append(new Color { Val = color });
            if (sizeHalfPoints is not null) rPr.Append(new FontSize { Val = sizeHalfPoints.Value.ToString(CultureInfo.InvariantCulture) });
            if (rPr.HasChildren) style.Append(rPr);
            return style;
        }

        var normal = MakeStyle("Normal", "Normal", 22, false, "120", "0");
        normal.Default = true;
        styles.Append(normal);
        styles.Append(MakeStyle("Heading1", "heading 1", 40, true, "120", "360"));
        styles.Append(MakeStyle("Heading2", "heading 2", 32, true, "100", "280"));
        styles.Append(MakeStyle("Heading3", "heading 3", 28, true, "80", "220"));
        styles.Append(MakeStyle("Heading4", "heading 4", 24, true, "80", "160"));
        styles.Append(MakeStyle("Heading5", "heading 5", 22, true, "60", "140"));
        styles.Append(MakeStyle("Heading6", "heading 6", 22, true, "60", "120"));
        styles.Append(MakeStyle("Quote", "Quote", 22, false, "120", "120", italic: true, color: "4B5563"));
        styles.Append(MakeStyle("CodeBlock", "Code Block", 19, false, "0", "0", font: "Consolas", shading: "F3F4F6"));

        stylesPart.Styles = styles;
    }
}
