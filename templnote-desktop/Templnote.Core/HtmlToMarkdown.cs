using System.Text.RegularExpressions;

namespace Templnote.Core;

public static partial class HtmlToMarkdown
{
    [GeneratedRegex(@"<(?!(?:/?(?:u|sub|sup))\b)[^>]*>", RegexOptions.IgnoreCase)]
    private static partial Regex TagRegex();
    [GeneratedRegex(@"&#(\d+);")]
    private static partial Regex NumericEntityRegex();
    [GeneratedRegex(@"<li[^>]*>(.*?)</li>", RegexOptions.Singleline)]
    private static partial Regex ListItemRegex();
    [GeneratedRegex(@"<tr[^>]*>(.*?)</tr>", RegexOptions.Singleline)]
    private static partial Regex TableRowRegex();
    [GeneratedRegex(@"<t[hd][^>]*>(.*?)</t[hd]>", RegexOptions.Singleline)]
    private static partial Regex TableCellRegex();
    [GeneratedRegex(@"<code[^>]*>(.*?)</code>", RegexOptions.Singleline)]
    private static partial Regex CodeRegex();
    [GeneratedRegex(@"class=""language-([^"" ]+)""")]
    private static partial Regex LanguageRegex();
    [GeneratedRegex(@"<(script|style)[^>]*>.*?</\1>", RegexOptions.Singleline | RegexOptions.IgnoreCase)]
    private static partial Regex ScriptStyleRegex();
    [GeneratedRegex(@"<pre[^>]*>.*?</pre>", RegexOptions.Singleline | RegexOptions.IgnoreCase)]
    private static partial Regex PreRegex();
    [GeneratedRegex(@"<table[^>]*>.*?</table>", RegexOptions.Singleline | RegexOptions.IgnoreCase)]
    private static partial Regex TableRegex();
    [GeneratedRegex(@"<ul[^>]*>.*?</ul>", RegexOptions.Singleline | RegexOptions.IgnoreCase)]
    private static partial Regex UnorderedRegex();
    [GeneratedRegex(@"<ol[^>]*>.*?</ol>", RegexOptions.Singleline | RegexOptions.IgnoreCase)]
    private static partial Regex OrderedRegex();
    [GeneratedRegex(@"<blockquote[^>]*>(.*?)</blockquote>", RegexOptions.Singleline | RegexOptions.IgnoreCase)]
    private static partial Regex QuoteRegex();
    [GeneratedRegex(@"<(/?(?:u|sub|sup))\b[^>]*>", RegexOptions.IgnoreCase)]
    private static partial Regex PreservedTagSanitizeRegex();
    [GeneratedRegex(@"<(strong|b)\b[^>]*>(.*?)</\1>", RegexOptions.Singleline | RegexOptions.IgnoreCase)]
    private static partial Regex StrongRegex();
    [GeneratedRegex(@"<(em|i)\b[^>]*>(.*?)</\1>", RegexOptions.Singleline | RegexOptions.IgnoreCase)]
    private static partial Regex EmRegex();
    [GeneratedRegex(@"<(del|s)\b[^>]*>(.*?)</\1>", RegexOptions.Singleline | RegexOptions.IgnoreCase)]
    private static partial Regex StrikeRegex();
    [GeneratedRegex(@"<h([1-6])\b[^>]*>", RegexOptions.IgnoreCase)]
    private static partial Regex HeadingOpenRegex();
    [GeneratedRegex(@"</h[1-6]\s*>", RegexOptions.IgnoreCase)]
    private static partial Regex HeadingCloseRegex();
    [GeneratedRegex(@"<br\s*/?>", RegexOptions.IgnoreCase)]
    private static partial Regex BreakRegex();
    [GeneratedRegex(@"</(p|div|section|article)>", RegexOptions.IgnoreCase)]
    private static partial Regex BlockEndRegex();
    [GeneratedRegex(@"\n{3,}")]
    private static partial Regex ManyNewlinesRegex();
    [GeneratedRegex(@"<a\b[^>]*href\s*=\s*(?:""([^""]*)""|'([^']*)'|([^\s>]+))[^>]*>(.*?)</a>",
        RegexOptions.Singleline | RegexOptions.IgnoreCase)]
    private static partial Regex AnchorRegex();
    [GeneratedRegex(@"<img\b[^>]*/?>", RegexOptions.IgnoreCase)]
    private static partial Regex ImageRegex();
    [GeneratedRegex(@"\bsrc\s*=\s*(?:""([^""]*)""|'([^']*)'|([^\s>]+))", RegexOptions.IgnoreCase)]
    private static partial Regex SrcRegex();
    [GeneratedRegex(@"\balt\s*=\s*(?:""([^""]*)""|'([^']*)'|([^\s>]+))", RegexOptions.IgnoreCase)]
    private static partial Regex AltRegex();
    [GeneratedRegex(@"StartHTML:\s*(\d+)", RegexOptions.IgnoreCase)]
    private static partial Regex StartHtmlRegex();
    [GeneratedRegex(@"EndHTML:\s*(\d+)", RegexOptions.IgnoreCase)]
    private static partial Regex EndHtmlRegex();

    private static string StripTags(string text)
        => PreservedTagSanitizeRegex().Replace(TagRegex().Replace(text, string.Empty), m => "<" + m.Groups[1].Value.ToLowerInvariant() + ">");

    private static string DecodeEntities(string text)
    {
        var value = text
            .Replace("&nbsp;", " ", StringComparison.Ordinal)
            .Replace("&amp;", "&", StringComparison.Ordinal)
            .Replace("&lt;", "<", StringComparison.Ordinal)
            .Replace("&gt;", ">", StringComparison.Ordinal)
            .Replace("&quot;", "\"", StringComparison.Ordinal)
            .Replace("&apos;", "'", StringComparison.Ordinal)
            .Replace("&#39;", "'", StringComparison.Ordinal);
        return NumericEntityRegex().Replace(value, match =>
            int.TryParse(match.Groups[1].Value, out var code) && code is > 0 and <= 0x10ffff
                ? char.ConvertFromUtf32(code)
                : match.Value);
    }

    private static string InnerText(string html) => DecodeEntities(StripTags(html)).Trim();

    private static string AttributeValue(Match tag, Regex attribute)
    {
        var match = attribute.Match(tag.Value);
        if (!match.Success) return string.Empty;
        for (var i = 1; i <= 3; ++i)
            if (match.Groups[i].Success) return DecodeEntities(match.Groups[i].Value);
        return string.Empty;
    }

    private static string ConvertList(string html, bool ordered)
    {
        var output = new System.Text.StringBuilder();
        var index = 1;
        foreach (Match match in ListItemRegex().Matches(html))
        {
            var marker = ordered ? $"{index++}. " : "- ";
            output.Append(marker).Append(InnerText(match.Groups[1].Value)).Append('\n');
        }
        return output.ToString();
    }

    private static string ConvertTable(string html)
    {
        var rows = new List<List<string>>();
        foreach (Match row in TableRowRegex().Matches(html))
            rows.Add(TableCellRegex().Matches(row.Groups[1].Value)
                .Select(cell => InnerText(cell.Groups[1].Value)).ToList());
        if (rows.Count == 0) return string.Empty;
        var columns = rows.Max(row => row.Count);
        var output = new System.Text.StringBuilder();
        for (var i = 0; i < rows.Count; ++i)
        {
            var padded = rows[i];
            while (padded.Count < columns) padded.Add(string.Empty);
            output.Append("| ").Append(string.Join(" | ", padded)).Append(" |\n");
            if (i == 0) output.Append("| ").Append(string.Join(" | ", Enumerable.Repeat("---", columns))).Append(" |\n");
        }
        return output.ToString();
    }

    private static string ConvertCodeBlock(string html)
    {
        var match = CodeRegex().Match(html);
        var body = DecodeEntities(match.Success ? match.Groups[1].Value : html);
        var language = LanguageRegex().Match(html);
        return "```" + (language.Success ? language.Groups[1].Value : string.Empty) + "\n" + body.Trim() + "\n```\n";
    }

    public static string StripHtmlHeaders(string html)
    {
        if (string.IsNullOrEmpty(html)) return html;
        var firstTag = html.IndexOf('<');
        if (firstTag < 0) return html;
        var header = html[..firstTag];
        var start = StartHtmlRegex().Match(header);
        var end = EndHtmlRegex().Match(header);
        if (!start.Success || !end.Success
            || !int.TryParse(start.Groups[1].Value, out var startAt)
            || !int.TryParse(end.Groups[1].Value, out var endAt)
            || startAt < 0 || endAt < startAt || endAt > html.Length) return html;
        return html.Substring(startAt, endAt - startAt);
    }

    public static string Convert(string html)
    {
        var token = "\uE000" + Guid.NewGuid().ToString("N") + "_";
        var codeMarker = token + "CB\uE001";
        var tableMarker = token + "TB\uE001";
        var ulistMarker = token + "UL\uE001";
        var olistMarker = token + "OL\uE001";
        var quoteMarker = token + "QT\uE001";

        var source = ScriptStyleRegex().Replace(StripHtmlHeaders(html), string.Empty);
        var codeBlocks = new List<string>();
        source = PreRegex().Replace(source, m => { codeBlocks.Add(ConvertCodeBlock(m.Value)); return "\n" + codeMarker + "\n"; });

        var tables = new List<string>();
        source = TableRegex().Replace(source, m => { tables.Add(ConvertTable(m.Value)); return "\n" + tableMarker + "\n"; });

        var unorderedLists = new List<string>();
        source = UnorderedRegex().Replace(source, m => { unorderedLists.Add(ConvertList(m.Value, false)); return "\n" + ulistMarker + "\n"; });
        var orderedLists = new List<string>();
        source = OrderedRegex().Replace(source, m => { orderedLists.Add(ConvertList(m.Value, true)); return "\n" + olistMarker + "\n"; });

        var quotes = new List<string>();
        source = QuoteRegex().Replace(source, m =>
        {
            quotes.Add(string.Join('\n', InnerText(m.Groups[1].Value).Split('\n').Select(line => "> " + line)));
            return "\n" + quoteMarker + "\n";
        });

        source = HeadingOpenRegex().Replace(source, m => "\n" + new string('#', int.Parse(m.Groups[1].Value)) + " ");
        source = HeadingCloseRegex().Replace(source, "\n");

        source = BreakRegex().Replace(source, "\n");
        source = BlockEndRegex().Replace(source, "\n");
        source = AnchorRegex().Replace(source, match =>
        {
            var group = match.Groups[1].Success ? match.Groups[1]
                : match.Groups[2].Success ? match.Groups[2] : match.Groups[3];
            return "[" + match.Groups[4].Value + "](" + DecodeEntities(group.Value) + ")";
        });
        source = ImageRegex().Replace(source, match =>
            "![" + AttributeValue(match, AltRegex()) + "](" + AttributeValue(match, SrcRegex()) + ")");
        source = StrongRegex().Replace(source, "**$2**");
        source = EmRegex().Replace(source, "*$2*");
        source = StrikeRegex().Replace(source, "~~$2~~");
        source = CodeRegex().Replace(source, "`$1`");
        source = StripTags(source);
        source = DecodeEntities(source);

        string Restore(string text, string marker, List<string> values)
        {
            if (values.Count == 0) return text;
            var sb = new System.Text.StringBuilder(text.Length);
            var pos = 0;
            var index = 0;
            while (true)
            {
                var at = text.IndexOf(marker, pos, StringComparison.Ordinal);
                if (at < 0)
                {
                    sb.Append(text, pos, text.Length - pos);
                    break;
                }
                sb.Append(text, pos, at - pos);
                sb.Append(index < values.Count ? values[index] : string.Empty);
                pos = at + marker.Length;
                ++index;
            }
            return sb.ToString();
        }
        source = Restore(source, codeMarker, codeBlocks);
        source = Restore(source, tableMarker, tables);
        source = Restore(source, ulistMarker, unorderedLists);
        source = Restore(source, olistMarker, orderedLists);
        source = Restore(source, quoteMarker, quotes);
        return ManyNewlinesRegex().Replace(source, "\n\n").Trim();
    }
}
