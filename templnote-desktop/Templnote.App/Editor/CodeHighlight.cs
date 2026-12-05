namespace Templnote.App.Editor;

/// <summary>
/// Lightweight single-pass tokenizer for code blocks producing the same
/// <see cref="SyntaxRun"/> shape the inline layout builder consumes.
/// Formats: code-kw (keyword), code-str (string), code-com (comment),
/// code-num (number). Runs are in display-text coordinates.
/// </summary>
public static class CodeHighlighter
{
    private static readonly HashSet<string> Keywords = new(StringComparer.Ordinal)
    {
        "if", "else", "elif", "for", "foreach", "while", "do", "switch", "case", "default",
        "break", "continue", "return", "yield", "throw", "try", "catch", "finally",
        "function", "func", "def", "fn", "lambda", "class", "interface", "struct", "enum",
        "void", "int", "long", "short", "byte", "float", "double", "bool", "boolean",
        "string", "var", "let", "const", "final", "static", "public", "private", "protected",
        "internal", "sealed", "abstract", "virtual", "override", "new", "async", "await",
        "import", "from", "export", "package", "using", "namespace", "include", "require",
        "go", "chan", "map", "type", "impl", "pub", "mod", "use", "in", "of", "is", "not",
        "and", "or", "xor", "this", "self", "super", "base", "true", "false", "null", "nil",
        "none", "None", "True", "False", "Null", "instanceof", "typeof", "sizeof", "print",
        "echo", "get", "set", "when", "where", "mut", "ref", "out", "inout", "guard", "defer"
    };

    private static readonly HashSet<string> HashCommentLanguages = new(StringComparer.Ordinal)
    {
        "python", "py", "shell", "bash", "sh", "zsh", "ruby", "rb", "perl", "pl", "yaml", "yml", "toml", "r"
    };

    public static List<SyntaxRun> Tokenize(string text, string? language)
    {
        var runs = new List<SyntaxRun>();
        if (string.IsNullOrEmpty(text)) return runs;
        var lang = (language ?? string.Empty).Trim().ToLowerInvariant();
        var hashComments = HashCommentLanguages.Contains(lang);
        var i = 0;
        while (i < text.Length)
        {
            var c = text[i];

            // Block comments /* … */
            if (c == '/' && i + 1 < text.Length && text[i + 1] == '*')
            {
                var start = i;
                i += 2;
                while (i + 1 < text.Length && !(text[i] == '*' && text[i + 1] == '/')) ++i;
                i = Math.Min(text.Length, i + 2);
                runs.Add(new SyntaxRun(start, i - start, "code-com", false));
                continue;
            }

            // Line comments // … and # … (hash for scripting languages)
            if ((c == '/' && i + 1 < text.Length && text[i + 1] == '/') || (c == '#' && hashComments))
            {
                var start = i;
                while (i < text.Length && text[i] != '\n') ++i;
                runs.Add(new SyntaxRun(start, i - start, "code-com", false));
                continue;
            }

            // Strings '…' "…" `…` with backslash escapes (no newline spanning
            // except template literals — keep it simple and line-bound).
            if (c is '"' or '\'' or '`')
            {
                var quote = c;
                var start = i++;
                while (i < text.Length)
                {
                    if (text[i] == '\\') { i += 2; continue; }
                    if (text[i] == quote) { ++i; break; }
                    if (text[i] == '\n' && quote != '`') break;
                    ++i;
                }
                i = Math.Min(i, text.Length);
                runs.Add(new SyntaxRun(start, i - start, "code-str", false));
                continue;
            }

            // Numbers (integers, decimals, hex-ish prefixes swallowed as word chars)
            if (char.IsDigit(c))
            {
                var start = i;
                while (i < text.Length && (char.IsLetterOrDigit(text[i]) || text[i] == '.' || text[i] == '_')) ++i;
                runs.Add(new SyntaxRun(start, i - start, "code-num", false));
                continue;
            }

            // Words → keywords
            if (char.IsLetter(c) || c == '_')
            {
                var start = i;
                while (i < text.Length && (char.IsLetterOrDigit(text[i]) || text[i] == '_')) ++i;
                var word = text[start..i];
                if (Keywords.Contains(word))
                    runs.Add(new SyntaxRun(start, word.Length, "code-kw", false));
                continue;
            }

            ++i;
        }
        return runs;
    }
}
