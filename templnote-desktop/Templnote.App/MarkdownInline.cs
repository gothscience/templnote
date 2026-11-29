using System.Text.RegularExpressions;

namespace Templnote.App;

/// <summary>A parsed inline format span in the raw block text.</summary>
public sealed record InlineSpan(int RawStart, int RawEnd, int OpenLength, int CloseLength, string Format);

/// <summary>A coloured run in the rendered view.</summary>
public sealed record SyntaxRun(int Start, int Length, string? Format, bool IsSyntax);

/// <summary>
/// Maps the raw markdown text of a block to the text shown in the editor.
/// Syntax delimiters of hidden spans are removed from the display text; the
/// delimiters of the span under the caret are kept and mapped 1:1 so the
/// caret stays exactly where the user sees it.
/// </summary>
public sealed partial class InlineTextModel
{
    /// <summary>
    /// One inline syntax. <see cref="InlineSpec.Open"/> is the length of the
    /// leading delimiter; the trailing delimiter is derived per match from
    /// <c>match.Length - Open - group.Length</c>, which lets links and images
    /// hide a variable-length <c>](url)</c> tail. Group 1 is always the text
    /// that stays visible.
    /// </summary>
    private sealed record InlineSpec(Regex Pattern, string Format, int Open);

    [GeneratedRegex(@"`([^`\n]+)`", RegexOptions.Singleline)]
    private static partial Regex CodeRegex();
    [GeneratedRegex(@"\\([\\`*_{}\[\]()#+\-.!~|<>])")]
    private static partial Regex EscapeRegex();
    [GeneratedRegex(@"\$`([^`\n]+)`\$|\$([^$\n]+?)\$")]
    private static partial Regex InlineMathRegex();
    [GeneratedRegex(@"!\[([^\]\n]*)\]\(([^)\s]+)\)", RegexOptions.Singleline)]
    private static partial Regex ImageRegex();
    [GeneratedRegex(@"\[\^([^\]\s]+)\]")]
    private static partial Regex FootnoteRefRegex();
    [GeneratedRegex(@"\[([^\]\n]+)\]\[([^\]\n]*)\]")]
    private static partial Regex RefLinkRegex();
    [GeneratedRegex(@"\[([^\]\n]+)\]\(([^)\s]+)\)", RegexOptions.Singleline)]
    private static partial Regex LinkRegex();
    [GeneratedRegex(@"<(https?://[^>]+)>|\b((?:https?://|www\.)[^\s<>()]+|[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,})")]
    private static partial Regex AutolinkRegex();
    [GeneratedRegex(@"\*\*\*([^\n]+?)\*\*\*|___([^\n]+?)___")]
    private static partial Regex BoldItalicRegex();
    [GeneratedRegex(@"\*\*([^\n]+?)\*\*|__([^\n]+?)__")]
    private static partial Regex BoldRegex();
    [GeneratedRegex(@"~~([^\n]+?)~~")]
    private static partial Regex StrikeRegex();
    [GeneratedRegex(@"<u>([^\n]+?)</u>", RegexOptions.IgnoreCase)]
    private static partial Regex UnderlineRegex();
    [GeneratedRegex(@"<sub>([^\n]+?)</sub>", RegexOptions.IgnoreCase)]
    private static partial Regex SubscriptRegex();
    [GeneratedRegex(@"<sup>([^\n]+?)</sup>", RegexOptions.IgnoreCase)]
    private static partial Regex SuperscriptRegex();
    [GeneratedRegex(@"<kbd>([^\n]+?)</kbd>", RegexOptions.IgnoreCase)]
    private static partial Regex KbdRegex();
    [GeneratedRegex(@"<mark>([^\n]+?)</mark>", RegexOptions.IgnoreCase)]
    private static partial Regex MarkRegex();
    [GeneratedRegex(@"==([^\n]+?)==")]
    private static partial Regex HighlightRegex();
    [GeneratedRegex(@"%%([^\n]+?)%%")]
    private static partial Regex CommentRegex();
    [GeneratedRegex(@"<del>([^\n]+?)</del>", RegexOptions.IgnoreCase)]
    private static partial Regex DelRegex();
    [GeneratedRegex(@"<ins>([^\n]+?)</ins>", RegexOptions.IgnoreCase)]
    private static partial Regex InsRegex();
    [GeneratedRegex(@"\*([^*\n]+?)\*|(?<!\w)_([^_\n]+?)_(?!\w)", RegexOptions.Singleline)]
    private static partial Regex ItalicRegex();
    [GeneratedRegex(@"(?<!\w)(@[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,38}))\b")]
    private static partial Regex MentionRegex();
    [GeneratedRegex(@"((?:[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+)?#\d+)\b")]
    private static partial Regex IssueRefRegex();

    // Order matters: code and escapes first, then math/images/links/autolinks,
    // then bolditalic -> bold -> italic, and finally repo refs.
    private static readonly InlineSpec[] Specs =
    {
        new(CodeRegex(), "code", 1),
        new(EscapeRegex(), "escape", 1),
        new(InlineMathRegex(), "math", 1),
        new(ImageRegex(), "image", 2),
        new(FootnoteRefRegex(), "footnoteRef", 0),
        new(RefLinkRegex(), "reflink", 1),
        new(LinkRegex(), "link", 1),
        new(AutolinkRegex(), "autolink", 0),
        new(BoldItalicRegex(), "bolditalic", 3),
        new(BoldRegex(), "bold", 2),
        new(StrikeRegex(), "strike", 2),
        new(UnderlineRegex(), "underline", 3),
        new(SubscriptRegex(), "subscript", 5),
        new(SuperscriptRegex(), "superscript", 5),
        new(KbdRegex(), "kbd", 5),
        new(MarkRegex(), "mark", 6),
        new(HighlightRegex(), "mark", 2),
        new(CommentRegex(), "comment", 2),
        new(DelRegex(), "strike", 5),
        new(InsRegex(), "underline", 5),
        new(ItalicRegex(), "italic", 1),
        new(MentionRegex(), "mention", 0),
        new(IssueRefRegex(), "issueref", 0)
    };

    public string Raw { get; }
    public IReadOnlyList<InlineSpan> Spans { get; }
    public string Display { get; }
    public IReadOnlyList<int> RawToDisplay { get; }
    public IReadOnlyList<int> DisplayToRaw { get; }
    public IReadOnlyList<SyntaxRun> Runs { get; }
    public bool[] Hidden { get; }

    private InlineTextModel(string raw, IReadOnlyList<InlineSpan> spans, IReadOnlyList<int> revealed,
        string display, IReadOnlyList<int> rawToDisplay, IReadOnlyList<int> displayToRaw,
        IReadOnlyList<SyntaxRun> runs, bool[] hidden)
    {
        Raw = raw;
        Spans = spans;
        Display = display;
        RawToDisplay = rawToDisplay;
        DisplayToRaw = displayToRaw;
        Runs = runs;
        Hidden = hidden;
    }

    /// <summary>Rebuild the raw markdown from the edited display text, keeping
    /// the syntax of spans that are currently hidden.</summary>
    public string ToRawText(string display)
    {
        var sb = new System.Text.StringBuilder(Raw.Length);
        var d = 0;
        for (var i = 0; i < Raw.Length; ++i)
        {
            if (Hidden[i]) sb.Append(Raw[i]);
            else if (d < display.Length) sb.Append(display[d++]);
        }
        while (d < display.Length) sb.Append(display[d++]);
        return sb.ToString();
    }

    public static InlineTextModel Parse(string raw, IReadOnlyList<int> revealed)
    {
        var spans = new List<InlineSpan>();
        var claimed = new bool[raw.Length];
        foreach (var spec in Specs)
        {
            // Search only the still-unclaimed gaps. Running a regex over the
            // whole string lets a bogus match such as "* and *" swallow the
            // delimiter of a real "*italic*" span later in the line.
            var start = 0;
            while (start < raw.Length)
            {
                while (start < raw.Length && claimed[start]) start++;
                if (start >= raw.Length) break;
                var end = start;
                while (end < raw.Length && !claimed[end]) end++;
                foreach (Match match in spec.Pattern.Matches(raw[start..end]))
                {
                    Group? group = null;
                    for (var g = 1; g < match.Groups.Count; ++g)
                    {
                        if (match.Groups[g].Success) { group = match.Groups[g]; break; }
                    }
                    if (group is null || group.Length == 0) continue;
                    if (spec.Open > 0 && match.Length <= spec.Open + group.Length) continue;
                    var open = Math.Min(spec.Open, group.Index - match.Index);
                    var close = Math.Max(0, match.Length - open - group.Length);
                    var index = start + match.Index;
                    for (var i = index; i < index + match.Length; ++i) claimed[i] = true;
                    spans.Add(new InlineSpan(index, index + match.Length, open, close, spec.Format));
                }
                start = end;
            }
        }
        spans.Sort((a, b) => a.RawStart.CompareTo(b.RawStart));

        var hidden = new bool[raw.Length];
        for (var i = 0; i < spans.Count; ++i)
        {
            if (revealed.Contains(i)) continue;
            var span = spans[i];
            if (span.Format == "comment")
            {
                for (var p = span.RawStart; p < span.RawEnd; ++p) hidden[p] = true;
                continue;
            }
            for (var p = span.RawStart; p < span.RawStart + span.OpenLength; ++p) hidden[p] = true;
            for (var p = span.RawEnd - span.CloseLength; p < span.RawEnd; ++p) hidden[p] = true;
        }

        var display = new System.Text.StringBuilder(raw.Length);
        var rawToDisplay = new int[raw.Length + 1];
        var displayToRaw = new List<int> { 0 };
        var runs = new List<SyntaxRun>();
        var d = 0;
        for (var i = 0; i < raw.Length; ++i)
        {
            rawToDisplay[i] = d;
            if (hidden[i]) continue;
            display.Append(raw[i]);
            d++;
            displayToRaw.Add(i + 1);
        }
        rawToDisplay[raw.Length] = d;

        // Rendered content of each span keeps its formatting.
        foreach (var span in spans)
        {
            var start = rawToDisplay[span.RawStart + span.OpenLength];
            var end = rawToDisplay[span.RawEnd - span.CloseLength];
            if (end > start) runs.Add(new SyntaxRun(start, end - start, span.Format, false));
        }

        // Merge visible syntax delimiters into muted runs.
        foreach (var index in revealed)
        {
            if (index < 0 || index >= spans.Count) continue;
            var span = spans[index];
            AddRun(runs, span.RawStart, span.OpenLength, span.Format, true, rawToDisplay, hidden);
            if (span.Format is "link" or "image" && span.CloseLength > 3)
            {
                // In Obsidian Live Preview, "](" and ")" are muted while the URL itself is underlined/accented.
                var closeStart = span.RawEnd - span.CloseLength;
                AddRun(runs, closeStart, 2, span.Format, true, rawToDisplay, hidden);
                AddRun(runs, closeStart + 2, span.CloseLength - 3, span.Format, false, rawToDisplay, hidden);
                AddRun(runs, span.RawEnd - 1, 1, span.Format, true, rawToDisplay, hidden);
            }
            else
            {
                AddRun(runs, span.RawEnd - span.CloseLength, span.CloseLength, span.Format, true, rawToDisplay, hidden);
            }
        }

        runs.Sort((a, b) => a.Start.CompareTo(b.Start));
        return new InlineTextModel(raw, spans, revealed, display.ToString(), rawToDisplay,
            displayToRaw.ToArray(), runs, hidden);
    }

    private static void AddRun(List<SyntaxRun> runs, int rawStart, int length, string? format, bool isSyntax,
        IReadOnlyList<int> rawToDisplay, bool[] hidden)
    {
        var start = rawToDisplay[rawStart];
        var end = rawToDisplay[Math.Min(rawStart + length, rawToDisplay.Count - 1)];
        if (end <= start) return;
        runs.Add(new SyntaxRun(start, end - start, format, isSyntax));
    }

    /// <summary>Splice a display-text edit into the raw markdown. Only the
    /// exact inserted/deleted range is mapped, so hidden syntax elsewhere in
    /// the block cannot shift.</summary>
    public static string ApplyDisplayEdit(InlineTextModel model, string oldDisplay, string newDisplay)
    {
        if (oldDisplay == newDisplay) return model.Raw;
        var prefix = 0;
        while (prefix < oldDisplay.Length && prefix < newDisplay.Length
               && oldDisplay[prefix] == newDisplay[prefix]) prefix++;
        var oldSuffix = 0;
        var newSuffix = 0;
        while (oldSuffix < oldDisplay.Length - prefix && newSuffix < newDisplay.Length - prefix
               && oldDisplay[oldDisplay.Length - 1 - oldSuffix] == newDisplay[newDisplay.Length - 1 - newSuffix])
        { oldSuffix++; newSuffix++; }
        var rawStart = model.ToRaw(prefix);
        var rawEnd = model.ToRaw(oldDisplay.Length - oldSuffix);
        var inserted = newDisplay[prefix..(newDisplay.Length - newSuffix)];
        if (inserted.Length == 0)
        {
            foreach (var span in model.Spans)
            {
                if (rawStart == span.RawStart && rawEnd == span.RawEnd - span.CloseLength)
                {
                    rawEnd = span.RawEnd;
                    break;
                }
            }
        }
        return model.Raw[..rawStart] + inserted + model.Raw[rawEnd..];
    }

    /// <summary>Map a display caret position to a raw caret position.</summary>
    public int ToRaw(int displayPosition)
    {
        var p = Math.Clamp(displayPosition, 0, Display.Length);
        return Math.Clamp(DisplayToRaw[p], 0, Raw.Length);
    }

    /// <summary>Map a raw caret position to a display caret position.</summary>
    public int ToDisplay(int rawPosition)
        => RawToDisplay[Math.Clamp(rawPosition, 0, Raw.Length)];

    /// <summary>The span whose raw range contains or touches the caret, or -1.</summary>
    public int SpanAtRaw(int rawPosition)
    {
        for (var i = 0; i < Spans.Count; ++i)
            if (rawPosition >= Spans[i].RawStart && rawPosition <= Spans[i].RawEnd) return i;
        return -1;
    }

    /// <summary>All span indices intersecting [rawStart, rawEnd].</summary>
    public List<int> SpansInRange(int rawStart, int rawEnd)
    {
        var lo = Math.Min(rawStart, rawEnd);
        var hi = Math.Max(rawStart, rawEnd);
        var result = new List<int>();
        for (var i = 0; i < Spans.Count; ++i)
            if (Spans[i].RawEnd >= lo && Spans[i].RawStart <= hi) result.Add(i);
        return result;
    }
}
