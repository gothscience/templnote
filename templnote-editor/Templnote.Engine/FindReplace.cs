using System.Text;

namespace Templnote.Engine;

public sealed record FindMatch(string BlockId, int Start, int End);

/// <summary>Pure document find/replace over block texts (editor Find bar backend).</summary>
public static class FindReplace
{
    public static List<FindMatch> Find(
        Document document, string query, bool caseSensitive = false, bool wholeWord = false)
    {
        var results = new List<FindMatch>();
        if (string.IsNullOrEmpty(query)) return results;
        var comparison = caseSensitive ? StringComparison.Ordinal : StringComparison.OrdinalIgnoreCase;
        foreach (var block in document.Blocks)
        {
            var text = block.Text;
            var from = 0;
            while (from <= text.Length - query.Length)
            {
                var hit = text.IndexOf(query, from, comparison);
                if (hit < 0) break;
                var end = hit + query.Length;
                if (!wholeWord || IsWholeWord(text, hit, end))
                    results.Add(new FindMatch(block.Id, hit, end));
                from = Math.Max(hit + 1, end);
            }
        }
        return results;
    }

    private static bool IsWholeWord(string text, int start, int end)
    {
        if (start > 0 && TextUtil.IsWordChar(text[start - 1])) return false;
        if (end < text.Length && TextUtil.IsWordChar(text[end])) return false;
        return true;
    }

    /// <summary>Replaces every non-overlapping occurrence in one string.</summary>
    public static string ReplaceAllInText(
        string text, string query, string replacement, out int count, bool caseSensitive = false)
    {
        count = 0;
        if (string.IsNullOrEmpty(query)) return text;
        var comparison = caseSensitive ? StringComparison.Ordinal : StringComparison.OrdinalIgnoreCase;
        var builder = new StringBuilder(text.Length);
        var from = 0;
        while (from <= text.Length - query.Length)
        {
            var hit = text.IndexOf(query, from, comparison);
            if (hit < 0) break;
            builder.Append(text, from, hit - from);
            builder.Append(replacement);
            ++count;
            from = hit + query.Length;
        }
        builder.Append(text, from, text.Length - from);
        return builder.ToString();
    }
}
