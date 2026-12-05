namespace Templnote.Engine;

/// <summary>UTF-16-safe string helpers. Slicing by raw <see cref="string.Length"/>
/// can split a surrogate pair and produce lone surrogates.</summary>
public static class TextUtil
{
    public static bool IsHighSurrogate(char c) => char.IsHighSurrogate(c);
    public static bool IsLowSurrogate(char c) => char.IsLowSurrogate(c);

    /// <summary>Moves <paramref name="index"/> back one unit when it points at
    /// the low half of a surrogate pair.</summary>
    public static int SnapToCodePointBoundary(string text, int index)
    {
        if (index <= 0 || index >= text.Length) return Math.Clamp(index, 0, text.Length);
        if (char.IsLowSurrogate(text[index]) && char.IsHighSurrogate(text[index - 1]))
            return index - 1;
        return index;
    }

    /// <summary>Index just before the code point ending at <paramref name="index"/>.</summary>
    public static int PreviousBoundary(string text, int index)
    {
        index = Math.Clamp(index, 0, text.Length);
        if (index == 0) return 0;
        return index >= 2 && char.IsLowSurrogate(text[index - 1]) && char.IsHighSurrogate(text[index - 2])
            ? index - 2
            : index - 1;
    }

    /// <summary>Index just after the code point starting at <paramref name="index"/>.</summary>
    public static int NextBoundary(string text, int index)
    {
        index = Math.Clamp(index, 0, text.Length);
        if (index >= text.Length) return text.Length;
        return index + 1 < text.Length && char.IsHighSurrogate(text[index]) && char.IsLowSurrogate(text[index + 1])
            ? index + 2
            : index + 1;
    }

    public static bool IsWordChar(char c) => char.IsLetterOrDigit(c) || c == '_';

    /// <summary>Ctrl+Left target: start of the current/previous word.</summary>
    public static int JumpWordLeft(string text, int index)
    {
        var i = Math.Clamp(index, 0, text.Length);
        while (i > 0 && !IsWordChar(text[i - 1])) i = PreviousBoundary(text, i);
        while (i > 0 && IsWordChar(text[i - 1])) i = PreviousBoundary(text, i);
        return i;
    }

    /// <summary>Ctrl+Right target: start of the next word.</summary>
    public static int JumpWordRight(string text, int index)
    {
        var i = Math.Clamp(index, 0, text.Length);
        if (i < text.Length && IsWordChar(text[i]))
        {
            while (i < text.Length && IsWordChar(text[i])) i = NextBoundary(text, i);
        }
        while (i < text.Length && !IsWordChar(text[i])) i = NextBoundary(text, i);
        return i;
    }

    /// <summary>Truncates without splitting a UTF-16 surrogate pair.</summary>
    public static string Truncate(string text, int maxLength)
    {
        if (maxLength <= 0) return string.Empty;
        if (text.Length <= maxLength) return text;
        var cut = SnapToCodePointBoundary(text, maxLength);
        return text[..cut];
    }
}
