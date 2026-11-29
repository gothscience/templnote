using System.Text.Json.Nodes;
using static Templnote.Engine.Command;
using static Templnote.Engine.Op;

namespace Templnote.Engine;

public static partial class Commands
{
    private sealed class FormatSpec
    {
        public string Open = string.Empty;
        public string Close = string.Empty;
        public System.Text.RegularExpressions.Regex? CompiledRegex;
        public bool InlineTag;
    }

    private static readonly FormatSpec BoldSpec = new() { Open = "**", Close = "**", CompiledRegex = new(@"\*\*(.+?)\*\*", System.Text.RegularExpressions.RegexOptions.Singleline | System.Text.RegularExpressions.RegexOptions.Compiled) };
    private static readonly FormatSpec ItalicSpec = new() { Open = "*", Close = "*", CompiledRegex = new(@"\*([^*\n]+?)\*", System.Text.RegularExpressions.RegexOptions.Singleline | System.Text.RegularExpressions.RegexOptions.Compiled) };
    private static readonly FormatSpec UnderlineSpec = new() { Open = "<u>", Close = "</u>", InlineTag = true, CompiledRegex = new(@"<underline>(.*?)</underline>", System.Text.RegularExpressions.RegexOptions.Singleline | System.Text.RegularExpressions.RegexOptions.IgnoreCase | System.Text.RegularExpressions.RegexOptions.Compiled) };
    private static readonly FormatSpec StrikeSpec = new() { Open = "~~", Close = "~~", CompiledRegex = new(@"~~(.+?)~~", System.Text.RegularExpressions.RegexOptions.Singleline | System.Text.RegularExpressions.RegexOptions.Compiled) };
    private static readonly FormatSpec CodeSpec = new() { Open = "`", Close = "`", CompiledRegex = new(@"`([^`\n]+)`", System.Text.RegularExpressions.RegexOptions.Singleline | System.Text.RegularExpressions.RegexOptions.Compiled) };
    private static readonly FormatSpec SubscriptSpec = new() { Open = "<sub>", Close = "</sub>", InlineTag = true, CompiledRegex = new(@"<subscript>(.*?)</subscript>", System.Text.RegularExpressions.RegexOptions.Singleline | System.Text.RegularExpressions.RegexOptions.IgnoreCase | System.Text.RegularExpressions.RegexOptions.Compiled) };
    private static readonly FormatSpec SuperscriptSpec = new() { Open = "<sup>", Close = "</sup>", InlineTag = true, CompiledRegex = new(@"<superscript>(.*?)</superscript>", System.Text.RegularExpressions.RegexOptions.Singleline | System.Text.RegularExpressions.RegexOptions.IgnoreCase | System.Text.RegularExpressions.RegexOptions.Compiled) };

    private static FormatSpec? SpecFor(string format) => format switch
    {
        "bold" => BoldSpec,
        "italic" => ItalicSpec,
        "underline" => UnderlineSpec,
        "strike" => StrikeSpec,
        "code" => CodeSpec,
        "subscript" => SubscriptSpec,
        "superscript" => SuperscriptSpec,
        _ => null
    };

    public static FormatResult ToggleFormat(string raw, int start, int end, string format)
    {
        var spec = SpecFor(format);
        if (spec is null) return new FormatResult();
        var s = Math.Clamp(Math.Min(start, end), 0, raw.Length);
        var e = Math.Clamp(Math.Max(start, end), 0, raw.Length);
        var selected = raw.Substring(s, e - s);
        var tag = format;

        // Collapsed caret: insert an empty marker pair and leave the caret
        // between the markers, or remove the pair when the caret is already
        // inside it. Every format supports this, not just script tags.
        if (s == e)
        {
            var open = spec.Open;
            var close = spec.Close;
            if (s >= open.Length && s + close.Length <= raw.Length &&
                string.Compare(raw, s - open.Length, open, 0, open.Length, StringComparison.OrdinalIgnoreCase) == 0 &&
                string.Compare(raw, s, close, 0, close.Length, StringComparison.OrdinalIgnoreCase) == 0)
            {
                var next = raw.Remove(s - open.Length, open.Length + close.Length);
                return new FormatResult { Text = next, Start = s - open.Length, End = s - open.Length };
            }
            // Caret on the boundary between two adjacent spans of the same
            // format (e.g. <sub>a</sub>|<sub>b</sub>): merge them.
            if (s >= close.Length && s + open.Length <= raw.Length &&
                string.Compare(raw, s - close.Length, close, 0, close.Length, StringComparison.OrdinalIgnoreCase) == 0 &&
                string.Compare(raw, s, open, 0, open.Length, StringComparison.OrdinalIgnoreCase) == 0)
            {
                var next = raw.Remove(s, open.Length);
                return new FormatResult { Text = next, Start = s, End = s };
            }
            var inserted = raw.Insert(s, close).Insert(s, open);
            // If the caret is inside an existing span of this format, unwrap it.
            if (TryUnwrapAtCaret(raw, s, spec, tag, out var unwrapped))
                return unwrapped;
            return new FormatResult { Text = inserted, Start = s + open.Length, End = s + open.Length };
        }

        // Selection already wrapped.
        if (e <= raw.Length && selected.Length >= spec.Open.Length + spec.Close.Length &&
            string.Compare(raw, s, spec.Open, 0, spec.Open.Length, StringComparison.OrdinalIgnoreCase) == 0 &&
            string.Compare(raw, e - spec.Close.Length, spec.Close, 0, spec.Close.Length, StringComparison.OrdinalIgnoreCase) == 0)
        {
            var next = raw.Remove(e - spec.Close.Length, spec.Close.Length)
                          .Remove(s, spec.Open.Length);
            return new FormatResult
            {
                Text = next,
                Start = s,
                End = s + selected.Length - spec.Open.Length - spec.Close.Length
            };
        }

        // Surrounding tags already exist: remove them.
        if (s >= spec.Open.Length && e + spec.Close.Length <= raw.Length &&
            string.Compare(raw, s - spec.Open.Length, spec.Open, 0, spec.Open.Length, StringComparison.OrdinalIgnoreCase) == 0 &&
            string.Compare(raw, e, spec.Close, 0, spec.Close.Length, StringComparison.OrdinalIgnoreCase) == 0 &&
            !(tag == "italic" && ((s - 2 >= 0 && raw[s - 2] == '*') || (e + 1 < raw.Length && raw[e + 1] == '*'))))
        {
            var next = raw.Remove(e, spec.Close.Length).Remove(s - spec.Open.Length, spec.Open.Length);
            return new FormatResult { Text = next, Start = s - spec.Open.Length, End = e - spec.Open.Length };
        }

        if (spec.InlineTag && spec.CompiledRegex is not null)
        {
            foreach (System.Text.RegularExpressions.Match match in spec.CompiledRegex.Matches(raw))
            {
                var group = match.Groups[1];
                var contentStart = group.Index;
                var contentEnd = group.Index + group.Length;
                if (s < contentStart || e > contentEnd) continue;
                var content = group.Value;
                if (s == contentStart && e == contentEnd)
                {
                    var next = raw.Remove(contentEnd, spec.Close.Length).Remove(match.Index, spec.Open.Length);
                    return new FormatResult { Text = next, Start = match.Index, End = match.Index + (e - s) };
                }
                var before = content[..(s - contentStart)];
                var after = content[(e - contentStart)..];
                var rebuilt = (before.Length > 0 ? spec.Open + before + spec.Close : string.Empty)
                    + selected
                    + (after.Length > 0 ? spec.Open + after + spec.Close : string.Empty);
                var newStart = match.Index + (before.Length > 0 ? spec.Open.Length + before.Length + spec.Close.Length : 0);
                var nextText = raw.Remove(match.Index, match.Length).Insert(match.Index, rebuilt);
                return new FormatResult { Text = nextText, Start = newStart, End = newStart + selected.Length };
            }
        }
        else if (spec.CompiledRegex is not null)
        {
            foreach (System.Text.RegularExpressions.Match match in spec.CompiledRegex.Matches(raw))
            {
                if (tag == "italic" && IsPartOfBold(raw, match)) continue;
                var group = match.Groups[1];
                // The regex capture group already excludes the marker characters,
                // for italic as well as for the other formats.
                var contentStart = group.Index;
                var contentEnd = group.Index + group.Length;
                if (s < contentStart || e > contentEnd) continue;
                var content = raw.Substring(contentStart, contentEnd - contentStart);
                if (s == contentStart && e == contentEnd)
                {
                    var closeAt = match.Index + match.Length - spec.Close.Length;
                    var next = raw.Remove(closeAt, spec.Close.Length).Remove(match.Index, spec.Open.Length);
                    return new FormatResult { Text = next, Start = match.Index, End = match.Index + (e - s) };
                }
                var before = content[..(s - contentStart)];
                var after = content[(e - contentStart)..];
                var rebuilt = (before.Length > 0 ? spec.Open + before + spec.Close : string.Empty)
                    + selected
                    + (after.Length > 0 ? spec.Open + after + spec.Close : string.Empty);
                var newStart = match.Index + (before.Length > 0 ? spec.Open.Length + before.Length + spec.Close.Length : 0);
                var nextText = raw.Remove(match.Index, match.Length).Insert(match.Index, rebuilt);
                return new FormatResult { Text = nextText, Start = newStart, End = newStart + selected.Length };
            }
        }

        var wrapped = raw.Remove(s, e - s).Insert(s, spec.Open + selected + spec.Close);
        return new FormatResult { Text = wrapped, Start = s, End = e + spec.Open.Length + spec.Close.Length };
    }

    private static bool TryUnwrapAtCaret(string raw, int caret, FormatSpec spec, string tag, out FormatResult result)
    {
        result = default!;
        if (spec.CompiledRegex is null) return false;
        foreach (System.Text.RegularExpressions.Match match in spec.CompiledRegex.Matches(raw))
        {
            if (tag == "italic" && IsPartOfBold(raw, match)) continue;
            if (caret < match.Index || caret > match.Index + match.Length) continue;
            var group = match.Groups[1];
            var closeAt = match.Index + match.Length - spec.Close.Length;
            var next = raw.Remove(closeAt, spec.Close.Length).Remove(match.Index, spec.Open.Length);
            var pos = Math.Clamp(caret - spec.Open.Length, match.Index, match.Index + group.Length);
            result = new FormatResult { Text = next, Start = pos, End = pos };
            return true;
        }
        return false;
    }

    private static bool IsPartOfBold(string raw, System.Text.RegularExpressions.Match match)
    {
        var start = match.Index;
        var end = match.Index + match.Length;
        return (start > 0 && raw[start - 1] == '*') || (end < raw.Length && raw[end] == '*');
    }
}
