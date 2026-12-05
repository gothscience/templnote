using System.Text;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using Templnote.Engine;

namespace Templnote.Core;

public static partial class MarkdownParser
{
    [GeneratedRegex(@"^(-{3,}|\*{3,}|_{3,})$")]
    private static partial Regex DividerRegex();
    [GeneratedRegex(@"^\s*:?-{3,}:?\s*$")]
    private static partial Regex SeparatorRegex();
    [GeneratedRegex(@"^(={3,}|-{3,})$")]
    private static partial Regex SetextRegex();
    [GeneratedRegex(@"^\s*(?<left>:)?-{3,}(?<right>:)?\s*$")]
    private static partial Regex AlignmentRegex();
    [GeneratedRegex(@"^(#{1,6})\s+(.*)$")]
    private static partial Regex HeadingRegex();
    [GeneratedRegex(@"^>\s*\[!(\w+)\]\s*(.*)$")]
    private static partial Regex CalloutRegex();
    [GeneratedRegex(@"^\s*[-*+]\s+\[([ xX])\]\s+(.*)$")]
    private static partial Regex TodoRegex();
    [GeneratedRegex(@"^\s*[-*+]\s+(.*)$")]
    private static partial Regex BulletRegex();
    [GeneratedRegex(@"^\s*(\d+)\.\s+(.*)$")]
    private static partial Regex NumberedRegex();
    [GeneratedRegex(@"^\[\^([^\]\s]+)\]:\s*(.*)$")]
    private static partial Regex FootnoteDefRegex();
    [GeneratedRegex(@"<summary>(.*?)</summary>", RegexOptions.IgnoreCase | RegexOptions.Singleline)]
    private static partial Regex SummaryRegex();
    [GeneratedRegex(@"^\s*-\s*\[([+\-])\]\s+(.*)$")]
    private static partial Regex ToggleRegex();
    [GeneratedRegex(@"^!\[([^\]]*)\]\(([^)]+)\)$")]
    private static partial Regex ImageRegex();
    [GeneratedRegex(@"^:::columns(?:\s+(\d+))?")]
    private static partial Regex ColumnsRegex();
    [GeneratedRegex(@"\*[^*\r\n]+?\*")]
    private static partial Regex StarEmphasisRegex();
    [GeneratedRegex(@"_[^_\r\n]+?_")]
    private static partial Regex UnderscoreEmphasisRegex();
    [GeneratedRegex(@"`[^`\r\n]+`")]
    private static partial Regex BacktickRegex();
    [GeneratedRegex(@"!?\[[^\]\r\n]*\]\([^)\r\n]+\)")]
    private static partial Regex LinkRegex();
    [GeneratedRegex(@"<(?:u|sub|sup|code)(?:\s[^>]*)?>", RegexOptions.IgnoreCase)]
    private static partial Regex InlineTagRegex();
    [GeneratedRegex(@"<color:([a-z]+)>|<mark(?:\s+data-c=""([a-z]+)"")?>|</color>|</mark>", RegexOptions.IgnoreCase)]
    private static partial Regex SpanTagRegex();

    private static JsonObject MakeBlock(string type, string text, int headingLevel = 0,
        Dictionary<string, object?>? metadata = null, string parentId = "")
    {
        var block = new JsonObject
        {
            ["id"] = Guid.NewGuid().ToString("D"),
            ["parentId"] = parentId,
            ["type"] = type,
            ["text"] = text
        };
        if (headingLevel > 0) block["headingLevel"] = headingLevel;
        if (metadata is { Count: > 0 }) block["metadata"] = Json.FromVariant(metadata)?.DeepClone();
        return block;
    }

    private static bool IsDivider(string line) => DividerRegex().IsMatch(line.Trim());

    private static List<string> TableCells(string line)
    {
        var trimmed = line.Trim();
        if (trimmed.StartsWith('|')) trimmed = trimmed[1..];
        if (trimmed.EndsWith('|') && !trimmed.EndsWith("\\|", StringComparison.Ordinal))
            trimmed = trimmed[..^1];
        var cells = new List<string>();
        var cell = new StringBuilder();
        for (var i = 0; i < trimmed.Length; ++i)
        {
            if (trimmed[i] == '\\' && i + 1 < trimmed.Length && trimmed[i + 1] == '|')
            {
                cell.Append('|');
                ++i;
            }
            else if (trimmed[i] == '|')
            {
                cells.Add(cell.ToString());
                cell.Clear();
            }
            else cell.Append(trimmed[i]);
        }
        cells.Add(cell.ToString());
        return cells;
    }

    private static bool IsSeparatorRow(List<string> cells)
        => cells.Count > 0 && cells.All(SeparatorRegex().IsMatch);

    private static string AlignmentOf(string cell)
    {
        var match = AlignmentRegex().Match(cell);
        if (!match.Success) return "left";
        var left = match.Groups["left"].Success;
        var right = match.Groups["right"].Success;
        if (left && right) return "center";
        return left ? "left" : right ? "right" : "left";
    }

    private static JsonObject TableBlock(List<string> header, List<List<string>> rows,
        List<string>? aligns = null, string parentId = "")
    {
        var columns = new JsonArray();
        var alignValues = new JsonArray();
        var cells = new Dictionary<string, object?>(StringComparer.Ordinal);
        for (var i = 0; i < header.Count; ++i)
        {
            var id = "c" + (i + 1);
            var align = aligns is not null && i < aligns.Count ? aligns[i] : "left";
            columns.Add(new JsonObject { ["id"] = id, ["width"] = 160, ["align"] = align });
            alignValues.Add(align);
            cells[id] = header[i].Trim();
        }
        var rowList = new JsonArray
        {
            new JsonObject { ["id"] = "r1", ["cells"] = Json.FromVariant(cells)?.DeepClone() }
        };
        for (var r = 0; r < rows.Count; ++r)
        {
            var rowCells = new Dictionary<string, object?>(StringComparer.Ordinal);
            for (var c = 0; c < header.Count; ++c)
                rowCells["c" + (c + 1)] = c < rows[r].Count ? rows[r][c].Trim() : string.Empty;
            rowList.Add(new JsonObject
            {
                ["id"] = "r" + (r + 2),
                ["cells"] = Json.FromVariant(rowCells)?.DeepClone()
            });
        }
        var plain = new List<string> { string.Join(" | ", header) };
        plain.AddRange(rows.Select(row => string.Join(" | ", row)));
        var metadata = new Dictionary<string, object?>
        {
            ["table"] = Json.ToVariant(new JsonObject
            {
                ["columns"] = columns,
                ["rows"] = rowList,
                ["align"] = alignValues
            })!,
            ["plainText"] = string.Join('\n', plain)
        };
        return MakeBlock("table", string.Empty, 0, metadata, parentId);
    }

    public static JsonArray Blocks(string markdown)
    {
        var blocks = new JsonArray();
        var lines = markdown.Split(["\r\n", "\n", "\r"], StringSplitOptions.None);
        var paragraph = new List<string>();
        var columnsId = string.Empty;
        var currentColumnId = string.Empty;
        var parent = string.Empty;

        void FlushParagraph()
        {
            if (paragraph.Count == 0) return;
            blocks.Add(MakeBlock("paragraph", string.Join('\n', paragraph), 0, null, parent));
            paragraph.Clear();
        }

        for (var i = 0; i < lines.Length; ++i)
        {
            parent = columnsId.Length > 0 ? currentColumnId : string.Empty;
            var line = lines[i];
            var trimmed = line.Trim();
            if (trimmed.Length == 0) { FlushParagraph(); continue; }

            if (i == 0 && trimmed == "---")
            {
                var endIdx = -1;
                for (var j = 1; j < lines.Length; ++j)
                {
                    if (lines[j].Trim() == "---") { endIdx = j; break; }
                }
                if (endIdx > 0)
                {
                    var fm = string.Join('\n', lines[1..endIdx]);
                    blocks.Add(MakeBlock("frontmatter", fm, 0, null, parent));
                    i = endIdx;
                    continue;
                }
            }

            if (trimmed.StartsWith(":::columns", StringComparison.Ordinal))
            {
                FlushParagraph();
                var match = ColumnsRegex().Match(trimmed);
                var count = match.Success && int.TryParse(match.Groups[1].Value, out var parsed) && parsed > 0
                    ? parsed
                    : 2;
                currentColumnId = string.Empty;
                var columnsBlock = MakeBlock("columns", string.Empty, 0,
                    new Dictionary<string, object?> { ["columns"] = count });
                columnsId = Json.Str(Json.Get(columnsBlock, "id"));
                blocks.Add(columnsBlock);
                continue;
            }

            if (trimmed.StartsWith(":::column", StringComparison.Ordinal))
            {
                FlushParagraph();
                if (columnsId.Length > 0)
                {
                    var columnBlock = MakeBlock("column", string.Empty, 0, null, columnsId);
                    currentColumnId = Json.Str(Json.Get(columnBlock, "id"));
                    blocks.Add(columnBlock);
                }
                else blocks.Add(MakeBlock("paragraph", line, 0, null, parent));
                continue;
            }

            if (trimmed.StartsWith(":::", StringComparison.Ordinal))
            {
                FlushParagraph();
                if (columnsId.Length > 0)
                {
                    columnsId = string.Empty;
                    currentColumnId = string.Empty;
                }
                else blocks.Add(MakeBlock("paragraph", line, 0, null, parent));
                continue;
            }

            if (trimmed.StartsWith("```", StringComparison.Ordinal)
                || trimmed.StartsWith("~~~", StringComparison.Ordinal))
            {
                FlushParagraph();
                var fenceChar = trimmed[0];
                var fenceLen = 0;
                while (fenceLen < trimmed.Length && trimmed[fenceLen] == fenceChar) fenceLen++;
                var language = trimmed[fenceLen..].Trim();
                var code = new List<string>();
                ++i;
                while (i < lines.Length)
                {
                    var closeTrim = lines[i].Trim();
                    var closeLen = 0;
                    while (closeLen < closeTrim.Length && closeTrim[closeLen] == fenceChar) closeLen++;
                    if (closeLen >= fenceLen && closeLen == closeTrim.Length) break;
                    var rawCodeLine = lines[i++];
                    if (parent.Length > 0 && rawCodeLine.StartsWith("  ", StringComparison.Ordinal))
                        rawCodeLine = rawCodeLine[2..];
                    code.Add(rawCodeLine);
                }
                var body = string.Join('\n', code);
                if (language.Equals("mermaid", StringComparison.OrdinalIgnoreCase))
                    blocks.Add(MakeBlock("diagram", body, 0, null, parent));
                else if (language.Equals("chart", StringComparison.OrdinalIgnoreCase))
                    blocks.Add(MakeBlock("chart", body, 0, null, parent));
                else
                {
                    var metadata = language.Length > 0
                        ? new Dictionary<string, object?> { ["codeLanguage"] = language }
                        : null;
                    blocks.Add(MakeBlock("code", body, 0, metadata, parent));
                }
                continue;
            }

            if (trimmed.StartsWith("$$", StringComparison.Ordinal))
            {
                FlushParagraph();
                var original = new List<string> { trimmed };
                var first = trimmed[2..];
                var close = first.IndexOf("$$", StringComparison.Ordinal);
                if (close >= 0)
                {
                    blocks.Add(MakeBlock("math", first[..close].Trim(), 0, null, parent));
                    continue;
                }
                var inner = new List<string> { first };
                var closed = false;
                while (i + 1 < lines.Length)
                {
                    ++i;
                    var next = lines[i].Trim();
                    original.Add(next);
                    var end = next.IndexOf("$$", StringComparison.Ordinal);
                    if (end >= 0)
                    {
                        inner.Add(next[..end]);
                        closed = true;
                        break;
                    }
                    inner.Add(next);
                }
                blocks.Add(closed
                    ? MakeBlock("math", string.Join('\n', inner).Trim(), 0, null, parent)
                    : MakeBlock("paragraph", string.Join('\n', original), 0, null, parent));
                continue;
            }

            if (IsDivider(trimmed))
            {
                FlushParagraph();
                blocks.Add(MakeBlock("divider", string.Empty, 0, null, parent));
                continue;
            }

            if (trimmed.StartsWith('|')
                && i + 1 < lines.Length
                && lines[i + 1].Trim().StartsWith('|')
                && IsSeparatorRow(TableCells(lines[i + 1])))
            {
                FlushParagraph();
                var tableLines = new List<List<string>>();
                while (i < lines.Length && lines[i].Trim().StartsWith('|'))
                    tableLines.Add(TableCells(lines[i++]));
                --i;
                if (tableLines.Count > 0)
                {
                    var header = tableLines[0];
                    var aligns = new List<string>();
                    var rows = new List<List<string>>();
                    foreach (var cells in tableLines.Skip(1))
                    {
                        if (IsSeparatorRow(cells))
                        {
                            if (aligns.Count == 0) aligns.AddRange(cells.Select(AlignmentOf));
                        }
                        else rows.Add(cells);
                    }
                    blocks.Add(TableBlock(header, rows, aligns, parent));
                }
                continue;
            }

            var heading = HeadingRegex().Match(trimmed);
            if (heading.Success)
            {
                FlushParagraph();
                blocks.Add(MakeBlock("heading", heading.Groups[2].Value, heading.Groups[1].Value.Length,
                    null, parent));
                continue;
            }

            static void CollectQuotedLines(string[] srcLines, ref int idx, List<string> target)
            {
                while (idx < srcLines.Length && srcLines[idx].Trim().StartsWith('>'))
                {
                    var quoted = srcLines[idx].Trim()[1..];
                    if (quoted.StartsWith(' ')) quoted = quoted[1..];
                    target.Add(quoted);
                    ++idx;
                }
            }

            var callout = CalloutRegex().Match(trimmed);
            if (callout.Success)
            {
                FlushParagraph();
                var calloutLines = new List<string>();
                var inlineText = callout.Groups[2].Value.Trim();
                if (inlineText.Length > 0) calloutLines.Add(inlineText);
                ++i;
                CollectQuotedLines(lines, ref i, calloutLines);
                --i;
                var text = string.Join('\n', calloutLines);
                blocks.Add(MakeBlock("callout", text, 0,
                    new Dictionary<string, object?> { ["calloutType"] = callout.Groups[1].Value }, parent));
                continue;
            }

            if (trimmed.StartsWith('>'))
            {
                FlushParagraph();
                var quote = new List<string>();
                CollectQuotedLines(lines, ref i, quote);
                --i;
                blocks.Add(MakeBlock("quote", string.Join('\n', quote), 0, null, parent));
                continue;
            }

            var toggle = ToggleRegex().Match(line);
            if (toggle.Success)
            {
                FlushParagraph();
                var collapsed = toggle.Groups[1].Value == "+";
                blocks.Add(MakeBlock("toggle", toggle.Groups[2].Value.Trim(), 0,
                    new Dictionary<string, object?> { ["collapsed"] = collapsed }, parent));
                continue;
            }

            var footnote = FootnoteDefRegex().Match(trimmed);
            if (footnote.Success)
            {
                FlushParagraph();
                blocks.Add(MakeBlock("footnote", trimmed, 0,
                    new Dictionary<string, object?> { ["footnoteId"] = footnote.Groups[1].Value }, parent));
                continue;
            }

            if (trimmed.StartsWith("<details", StringComparison.OrdinalIgnoreCase))
            {
                FlushParagraph();
                var open = trimmed.IndexOf('>');
                if (open >= 0)
                {
                    var afterOpen = trimmed[(open + 1)..];
                    const string closeTag = "</details>";
                    var close = afterOpen.IndexOf(closeTag, StringComparison.OrdinalIgnoreCase);
                    var rawInner = string.Empty;
                    if (close >= 0)
                    {
                        rawInner = afterOpen[..close].Trim();
                    }
                    else
                    {
                        var inner = new List<string>();
                        var found = false;
                        for (var j = i + 1; j < lines.Length; ++j)
                        {
                            var candidate = lines[j].Trim();
                            var end = candidate.IndexOf(closeTag, StringComparison.OrdinalIgnoreCase);
                            if (end >= 0)
                            {
                                inner.Add(candidate[..end]);
                                i = j;
                                found = true;
                                break;
                            }
                            inner.Add(candidate);
                        }
                        if (found) rawInner = string.Join('\n', inner).Trim();
                    }

                    if (rawInner.Length > 0)
                    {
                        var sumMatch = SummaryRegex().Match(rawInner);
                        if (sumMatch.Success)
                        {
                            var title = sumMatch.Groups[1].Value.Trim();
                            var body = SummaryRegex().Replace(rawInner, string.Empty, 1).Trim();
                            var toggleBlock = MakeBlock("toggle", title, 0,
                                new Dictionary<string, object?> { ["collapsed"] = true }, parent);
                            var toggleId = Json.Str(Json.Get(toggleBlock, "id"));
                            blocks.Add(toggleBlock);
                            if (body.Length > 0)
                                blocks.Add(MakeBlock("paragraph", body, 0, null, toggleId));
                            continue;
                        }
                        blocks.Add(MakeBlock("toggle", rawInner, 0,
                            new Dictionary<string, object?> { ["collapsed"] = true }, parent));
                        continue;
                    }
                }
                blocks.Add(MakeBlock("paragraph", line, 0, null, parent));
                continue;
            }

            var leadingSpaces = line.TakeWhile(c => c == ' ').Count();
            var listIndent = leadingSpaces / 2;

            var todo = TodoRegex().Match(line);
            if (todo.Success)
            {
                FlushParagraph();
                blocks.Add(MakeBlock("todo", todo.Groups[2].Value, 0, new Dictionary<string, object?>
                {
                    ["listIndent"] = listIndent,
                    ["checked"] = todo.Groups[1].Value.Equals("x", StringComparison.OrdinalIgnoreCase)
                }, parent));
                continue;
            }

            var bullet = BulletRegex().Match(line);
            if (bullet.Success)
            {
                FlushParagraph();
                var meta = listIndent > 0 ? new Dictionary<string, object?> { ["listIndent"] = listIndent } : null;
                blocks.Add(MakeBlock("bullet", bullet.Groups[1].Value, 0, meta, parent));
                continue;
            }

            var numbered = NumberedRegex().Match(line);
            if (numbered.Success)
            {
                FlushParagraph();
                var num = int.TryParse(numbered.Groups[1].Value, out var n) ? n : 1;
                var meta = new Dictionary<string, object?>();
                if (listIndent > 0) meta["listIndent"] = listIndent;
                if (num != 1) meta["listNumber"] = num;
                blocks.Add(MakeBlock("numberedList", numbered.Groups[2].Value, 0, meta.Count > 0 ? meta : null, parent));
                continue;
            }

            if (line.StartsWith("    ", StringComparison.Ordinal) || line.StartsWith('\t'))
            {
                FlushParagraph();
                var code = new List<string>();
                while (i < lines.Length && (lines[i].StartsWith("    ", StringComparison.Ordinal) || lines[i].StartsWith('\t')))
                {
                    var l = lines[i++];
                    code.Add(l.StartsWith('\t') ? l[1..] : l[4..]);
                }
                --i;
                blocks.Add(MakeBlock("code", string.Join('\n', code), 0, null, parent));
                continue;
            }

            var image = ImageRegex().Match(trimmed);
            if (image.Success)
            {
                FlushParagraph();
                blocks.Add(MakeBlock("image", image.Groups[1].Value.Trim(), 0,
                    new Dictionary<string, object?> { ["imageSource"] = image.Groups[2].Value.Trim() }, parent));
                continue;
            }

            if (i + 1 < lines.Length && SetextRegex().IsMatch(lines[i + 1].Trim()))
            {
                FlushParagraph();
                var level = lines[i + 1].Trim().StartsWith('=') ? 1 : 2;
                blocks.Add(MakeBlock("heading", trimmed, level, null, parent));
                ++i;
                continue;
            }

            paragraph.Add(line);
        }
        FlushParagraph();
        ImportSpanTags(blocks);
        return blocks;
    }

    /// <summary>Converts exporter-emitted &lt;color:name&gt;/&lt;mark&gt; tags back into
    /// attribute spans so Markdown round-trips stay lossless.</summary>
    private static void ImportSpanTags(JsonArray blocks)
    {
        foreach (var node in blocks)
        {
            if (node is not JsonObject block) continue;
            var type = Json.Str(Json.Get(block, "type"));
            if (type is "code" or "math" or "diagram" or "chart" or "frontmatter" or "table" or "image" or "columns" or "column")
                continue;
            var text = Json.Str(Json.Get(block, "text"));
            if (text.Length == 0 || !text.Contains('<')) continue;
            var matches = SpanTagRegex().Matches(text);
            if (matches.Count == 0) continue;

            var clean = new StringBuilder(text.Length);
            var spans = new List<BlockSpan>();
            var stack = new List<(string Kind, string Value, int Start)>();
            var pos = 0;
            foreach (Match match in matches)
            {
                clean.Append(text, pos, match.Index - pos);
                pos = match.Index + match.Length;
                var tag = match.Value;
                if (tag.StartsWith("</", StringComparison.Ordinal))
                {
                    var kind = tag.Contains("color", StringComparison.OrdinalIgnoreCase)
                        ? BlockSpan.Color : BlockSpan.Highlight;
                    var idx = stack.FindLastIndex(e => e.Kind == kind);
                    if (idx >= 0)
                    {
                        for (var j = stack.Count - 1; j >= idx; --j)
                        {
                            var entry = stack[j];
                            if (clean.Length > entry.Start)
                                spans.Add(new BlockSpan(entry.Kind, entry.Value, entry.Start, clean.Length));
                        }
                        stack.RemoveRange(idx, stack.Count - idx);
                    }
                }
                else if (tag.StartsWith("<mark", StringComparison.OrdinalIgnoreCase))
                {
                    var hlColor = match.Groups[2].Success ? match.Groups[2].Value.ToLowerInvariant() : string.Empty;
                    if (!string.IsNullOrEmpty(hlColor) && !BlockSpan.IsKnownColor(hlColor)) hlColor = string.Empty;
                    stack.Add((BlockSpan.Highlight, hlColor, clean.Length));
                }
                else
                {
                    var color = match.Groups[1].Value.ToLowerInvariant();
                    if (BlockSpan.IsKnownColor(color))
                        stack.Add((BlockSpan.Color, color, clean.Length));
                }
            }
            clean.Append(text, pos, text.Length - pos);
            foreach (var entry in stack)
            {
                if (clean.Length > entry.Start)
                    spans.Add(new BlockSpan(entry.Kind, entry.Value, entry.Start, clean.Length));
            }

            block["text"] = clean.ToString();
            var normalized = BlockSpanOps.Normalize(spans, clean.Length);
            if (normalized.Count == 0) continue;
            var metadata = Json.Get(block, "metadata") as JsonObject ?? new JsonObject();
            metadata[BlockSpan.MetadataKey] = Json.FromVariant(BlockSpanOps.ToVariant(normalized))?.DeepClone();
            block["metadata"] = metadata;
        }
    }

    public static JsonObject Parse(string markdown) => new()
    {
        ["format"] = "templnote",
        ["version"] = 1,
        ["blocks"] = Blocks(markdown)
    };

    public static bool LooksLikeMarkdown(string text)
        => text.Split('\n').Any(line =>
        {
            var trimmed = line.Trim();
            return HeadingRegex().IsMatch(trimmed)
                || TodoRegex().IsMatch(line)
                || BulletRegex().IsMatch(line)
                || NumberedRegex().IsMatch(line)
                || trimmed.StartsWith('>')
                || trimmed.StartsWith("```", StringComparison.Ordinal)
                || trimmed.StartsWith("~~~", StringComparison.Ordinal)
                || (trimmed.StartsWith('|') && trimmed.EndsWith('|'))
                || DividerRegex().IsMatch(trimmed)
                || SetextRegex().IsMatch(trimmed)
                || trimmed.Contains("**", StringComparison.Ordinal)
                || trimmed.Contains("~~", StringComparison.Ordinal)
                || StarEmphasisRegex().IsMatch(trimmed)
                || UnderscoreEmphasisRegex().IsMatch(trimmed)
                || BacktickRegex().IsMatch(trimmed)
                || LinkRegex().IsMatch(trimmed)
                || InlineTagRegex().IsMatch(trimmed);
        });
}
