using System.Globalization;
using System.Text;
using System.Text.RegularExpressions;

namespace Templnote.Core;

/// <summary>
/// Small, dependency-free formula evaluator for grid formula properties.
/// Syntax follows Notion closely: <c>prop("Status")</c>, <c>if(...)</c>,
/// comparison/arithmetic operators, and a set of text/date/math helpers.
/// </summary>
public static class GridFormula
{
    /// <summary>
    /// Evaluates <paramref name="expression"/> and returns a display string.
    /// <paramref name="resolveProperty"/> maps a property name or id to its value.
    /// Invalid expressions yield an empty string rather than throwing.
    /// </summary>
    public static string Evaluate(string expression, Func<string, string?> resolveProperty)
    {
        try
        {
            var parser = new Parser(expression, resolveProperty);
            var value = parser.ParseExpression();
            parser.ExpectEnd();
            return ToText(value);
        }
        catch (FormulaException)
        {
            return string.Empty;
        }
        catch
        {
            return string.Empty;
        }
    }

    public static bool TryEvaluate(string expression, Func<string, string?> resolveProperty, out string result)
    {
        try
        {
            var parser = new Parser(expression, resolveProperty);
            var value = parser.ParseExpression();
            parser.ExpectEnd();
            result = ToText(value);
            return true;
        }
        catch
        {
            result = string.Empty;
            return false;
        }
    }

    private sealed class FormulaException : Exception
    {
        public FormulaException(string message) : base(message) { }
    }

    private sealed class Parser
    {
        private readonly string _text;
        private readonly Func<string, string?> _resolve;
        private int _pos;

        public Parser(string text, Func<string, string?> resolve)
        {
            _text = text ?? string.Empty;
            _resolve = resolve;
        }

        public object? ParseExpression() => ParseOr();

        public bool IsAtEnd
        {
            get
            {
                SkipWhitespace();
                return _pos >= _text.Length;
            }
        }

        public bool HasUnconsumedInput
        {
            get
            {
                SkipWhitespace();
                return _pos < _text.Length;
            }
        }

        public void ExpectEnd()
        {
            SkipWhitespace();
            if (_pos < _text.Length)
                throw new FormulaException("Unexpected token at " + _pos);
        }

        private object? ParseOr()
        {
            var left = ParseAnd();
            while (true)
            {
                SkipWhitespace();
                if (MatchKeyword("or") || Match("||"))
                {
                    var right = ParseAnd();
                    left = Truthy(left) || Truthy(right);
                }
                else break;
            }
            return left;
        }

        private object? ParseAnd()
        {
            var left = ParseNot();
            while (true)
            {
                SkipWhitespace();
                if (MatchKeyword("and") || Match("&&"))
                {
                    var right = ParseNot();
                    left = Truthy(left) && Truthy(right);
                }
                else break;
            }
            return left;
        }

        private object? ParseNot()
        {
            SkipWhitespace();
            if (MatchKeyword("not") || Match("!"))
                return !Truthy(ParseNot());
            return ParseComparison();
        }

        private object? ParseComparison()
        {
            var left = ParseAdditive();
            SkipWhitespace();
            string? op = null;
            foreach (var candidate in new[] { "==", "!=", "<>", "<=", ">=", "=", "<", ">" })
            {
                if (Match(candidate)) { op = candidate; break; }
            }
            if (op is null) return left;
            var right = ParseAdditive();
            return op switch
            {
                "=" or "==" => Equal(left, right),
                "!=" or "<>" => !Equal(left, right),
                "<" => Compare(left, right) < 0,
                ">" => Compare(left, right) > 0,
                "<=" => Compare(left, right) <= 0,
                ">=" => Compare(left, right) >= 0,
                _ => false
            };
        }

        private object? ParseAdditive()
        {
            var left = ParseMultiplicative();
            while (true)
            {
                SkipWhitespace();
                if (Match("+"))
                {
                    var right = ParseMultiplicative();
                    if (left is string || right is string) left = ToText(left) + ToText(right);
                    else left = ToNumber(left) + ToNumber(right);
                }
                else if (Match("-"))
                {
                    var right = ParseMultiplicative();
                    left = ToNumber(left) - ToNumber(right);
                }
                else break;
            }
            return left;
        }

        private object? ParseMultiplicative()
        {
            var left = ParseUnary();
            while (true)
            {
                SkipWhitespace();
                if (Match("*"))
                {
                    var right = ParseUnary();
                    left = ToNumber(left) * ToNumber(right);
                }
                else if (Match("/"))
                {
                    var right = ParseUnary();
                    var divisor = ToNumber(right);
                    left = Math.Abs(divisor) < double.Epsilon ? 0d : ToNumber(left) / divisor;
                }
                else if (Match("%"))
                {
                    var right = ParseUnary();
                    var divisor = ToNumber(right);
                    left = Math.Abs(divisor) < double.Epsilon ? 0d : ToNumber(left) % divisor;
                }
                else break;
            }
            return left;
        }

        private object? ParseUnary()
        {
            SkipWhitespace();
            if (Match("-")) return -ToNumber(ParseUnary());
            if (Match("+")) return ToNumber(ParseUnary());
            return ParsePrimary();
        }

        private object? ParsePrimary()
        {
            SkipWhitespace();
            if (_pos >= _text.Length) throw new FormulaException("Unexpected end of formula");

            char ch = _text[_pos];
            if (ch == '(')
            {
                _pos++;
                var value = ParseOr();
                SkipWhitespace();
                if (!Match(")")) throw new FormulaException("Expected )");
                return value;
            }
            if (ch == '"' || ch == '\'')
                return ParseString(ch);
            if (char.IsDigit(ch) || (ch == '.' && _pos + 1 < _text.Length && char.IsDigit(_text[_pos + 1])))
                return ParseNumber();
            if (char.IsLetter(ch) || ch == '_')
                return ParseIdentifierOrCall();

            throw new FormulaException("Unexpected character '" + ch + "'");
        }

        private object? ParseIdentifierOrCall()
        {
            var name = ParseIdentifier();
            SkipWhitespace();
            if (Match("("))
            {
                var args = new List<object?>();
                SkipWhitespace();
                if (!Match(")"))
                {
                    while (true)
                    {
                        args.Add(ParseOr());
                        SkipWhitespace();
                        if (Match(",")) continue;
                        if (Match(")")) break;
                        throw new FormulaException("Expected , or ) in call to " + name);
                    }
                }
                if (args.Count == 0 && name.ToLowerInvariant() is not ("today" or "now"))
                    throw new FormulaException("Function requires arguments: " + name);
                return Call(name, args);
            }

            return name.ToLowerInvariant() switch
            {
                "true" => true,
                "false" => false,
                "null" or "empty" => null,
                _ => _resolve(name) ?? string.Empty
            };
        }

        private object? Call(string name, List<object?> args)
        {
            string lower = name.ToLowerInvariant();
            object? Arg(int i) => i < args.Count ? args[i] : null;
            string S(int i) => ToText(Arg(i));
            double N(int i) => ToNumber(Arg(i));

            switch (lower)
            {
                case "prop":
                case "property":
                    return _resolve(S(0)) ?? string.Empty;
                case "if":
                    return Truthy(Arg(0)) ? Arg(1) : Arg(2);
                case "and":
                    return args.All(Truthy);
                case "or":
                    return args.Any(Truthy);
                case "not":
                    return !Truthy(Arg(0));
                case "equal":
                case "equals":
                    return Equal(Arg(0), Arg(1));
                case "concat":
                    return string.Concat(args.Select(ToText));
                case "length":
                    return (double)S(0).Length;
                case "upper":
                case "uppercase":
                    return S(0).ToUpperInvariant();
                case "lower":
                case "lowercase":
                    return S(0).ToLowerInvariant();
                case "trim":
                    return S(0).Trim();
                case "substring":
                case "substr":
                {
                    var text = S(0);
                    int start = (int)Math.Max(0, Math.Min(text.Length, N(1)));
                    if (args.Count >= 3)
                    {
                        int len = (int)Math.Max(0, Math.Min(text.Length - start, N(2)));
                        return text.Substring(start, len);
                    }
                    return text[start..];
                }
                case "replace":
                case "replaceall":
                    return S(0).Replace(S(1), S(2), StringComparison.Ordinal);
                case "contains":
                    return S(0).Contains(S(1), StringComparison.OrdinalIgnoreCase);
                case "startswith":
                    return S(0).StartsWith(S(1), StringComparison.OrdinalIgnoreCase);
                case "endswith":
                    return S(0).EndsWith(S(1), StringComparison.OrdinalIgnoreCase);
                case "isempty":
                case "emptyvalue":
                case "empty":
                    return string.IsNullOrWhiteSpace(S(0));
                case "number":
                case "tonumber":
                case "to_number":
                    return N(0);
                case "text":
                case "totext":
                case "to_text":
                    return ToText(Arg(0));
                case "round":
                {
                    int digits = args.Count >= 2 ? (int)N(1) : 0;
                    return Math.Round(N(0), Math.Clamp(digits, 0, 15), MidpointRounding.AwayFromZero);
                }
                case "floor":
                    return Math.Floor(N(0));
                case "ceil":
                case "ceiling":
                    return Math.Ceiling(N(0));
                case "abs":
                    return Math.Abs(N(0));
                case "min":
                    return args.Count == 0 ? 0d : args.Select(ToNumber).Min();
                case "max":
                    return args.Count == 0 ? 0d : args.Select(ToNumber).Max();
                case "sum":
                    return args.Select(ToNumber).Sum();
                case "average":
                case "avg":
                    return args.Count == 0 ? 0d : args.Select(ToNumber).Average();
                case "format":
                case "formatnumber":
                {
                    int digits = args.Count >= 2 ? (int)N(1) : 2;
                    return N(0).ToString("F" + Math.Clamp(digits, 0, 15), CultureInfo.InvariantCulture);
                }
                case "now":
                    return DateTime.Now.ToString("yyyy-MM-dd HH:mm", CultureInfo.InvariantCulture);
                case "today":
                    return DateTime.Today.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture);
                case "year":
                    return ParseDate(S(0))?.Year ?? 0d;
                case "month":
                    return ParseDate(S(0))?.Month ?? 0d;
                case "day":
                    return ParseDate(S(0))?.Day ?? 0d;
                case "hour":
                    return ParseDate(S(0))?.Hour ?? 0d;
                case "minute":
                    return ParseDate(S(0))?.Minute ?? 0d;
                case "formatdate":
                    return ParseDate(S(0))?.ToString(S(1), CultureInfo.InvariantCulture) ?? string.Empty;
                case "dateadd":
                case "datesubtract":
                {
                    var date = ParseDate(S(0)) ?? DateTime.Today;
                    double amount = N(1) * (lower == "datesubtract" ? -1 : 1);
                    var unit = S(2).ToLowerInvariant();
                    var result = unit switch
                    {
                        "year" or "years" => date.AddYears((int)amount),
                        "month" or "months" => date.AddMonths((int)amount),
                        "week" or "weeks" => date.AddDays(amount * 7),
                        "hour" or "hours" => date.AddHours(amount),
                        "minute" or "minutes" => date.AddMinutes(amount),
                        _ => date.AddDays(amount)
                    };
                    return result.ToString("yyyy-MM-dd HH:mm", CultureInfo.InvariantCulture);
                }
                case "regexmatch":
                case "regex":
                    try { return Regex.IsMatch(S(0), S(1), RegexOptions.IgnoreCase, TimeSpan.FromMilliseconds(250)); }
                    catch { return false; }
                case "regexreplace":
                    try { return Regex.Replace(S(0), S(1), S(2), RegexOptions.IgnoreCase, TimeSpan.FromMilliseconds(250)); }
                    catch { return S(0); }
                case "join":
                {
                    var sep = args.Count >= 2 ? S(1) : ", ";
                    return string.Join(sep, S(0).Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries));
                }
                default:
                    throw new FormulaException("Unknown function: " + name);
            }
        }

        private string ParseString(char quote)
        {
            _pos++; // opening quote
            var sb = new StringBuilder();
            while (_pos < _text.Length)
            {
                char ch = _text[_pos++];
                if (ch == quote) return sb.ToString();
                if (ch == '\\' && _pos < _text.Length)
                {
                    char esc = _text[_pos++];
                    sb.Append(esc switch
                    {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        _ => esc
                    });
                }
                else sb.Append(ch);
            }
            throw new FormulaException("Unterminated string");
        }

        private object ParseNumber()
        {
            int start = _pos;
            while (_pos < _text.Length && (char.IsDigit(_text[_pos]) || _text[_pos] == '.')) _pos++;
            var raw = _text[start.._pos];
            if (!double.TryParse(raw, NumberStyles.Float, CultureInfo.InvariantCulture, out var value))
                throw new FormulaException("Invalid number: " + raw);
            return value;
        }

        private string ParseIdentifier()
        {
            int start = _pos;
            while (_pos < _text.Length && (char.IsLetterOrDigit(_text[_pos]) || _text[_pos] == '_')) _pos++;
            if (_pos == start) throw new FormulaException("Expected identifier");
            return _text[start.._pos];
        }

        private bool Match(string token)
        {
            if (_pos + token.Length > _text.Length) return false;
            if (!_text.AsSpan(_pos, token.Length).SequenceEqual(token.AsSpan())) return false;
            _pos += token.Length;
            return true;
        }

        private bool MatchKeyword(string keyword)
        {
            SkipWhitespace();
            if (_pos + keyword.Length > _text.Length) return false;
            if (!_text.AsSpan(_pos, keyword.Length).Equals(keyword.AsSpan(), StringComparison.OrdinalIgnoreCase))
                return false;
            int after = _pos + keyword.Length;
            if (after < _text.Length && (char.IsLetterOrDigit(_text[after]) || _text[after] == '_'))
                return false;
            _pos = after;
            return true;
        }

        private void SkipWhitespace()
        {
            while (_pos < _text.Length && char.IsWhiteSpace(_text[_pos])) _pos++;
        }
    }

    private static bool Truthy(object? value) => value switch
    {
        null => false,
        bool b => b,
        double d => Math.Abs(d) > double.Epsilon,
        string s => !string.IsNullOrWhiteSpace(s) &&
                    !s.Equals("false", StringComparison.OrdinalIgnoreCase) &&
                    !s.Equals("0", StringComparison.Ordinal),
        _ => true
    };

    private static double ToNumber(object? value) => value switch
    {
        null => 0d,
        double d => d,
        bool b => b ? 1d : 0d,
        string s => double.TryParse(s, NumberStyles.Float, CultureInfo.InvariantCulture, out var n)
            ? n
            : double.TryParse(s, NumberStyles.Float, CultureInfo.CurrentCulture, out n) ? n : 0d,
        _ => 0d
    };

    private static string ToText(object? value) => value switch
    {
        null => string.Empty,
        double d => d == Math.Truncate(d) && Math.Abs(d) < 1e15
            ? ((long)d).ToString(CultureInfo.InvariantCulture)
            : d.ToString("0.##########", CultureInfo.InvariantCulture),
        bool b => b ? "true" : "false",
        string s => s,
        DateTime dt => dt.ToString("yyyy-MM-dd HH:mm", CultureInfo.InvariantCulture),
        _ => value.ToString() ?? string.Empty
    };

    private static bool Equal(object? a, object? b)
    {
        if (a is null && b is null) return true;
        if (a is null || b is null) return false;
        if (IsNumeric(a) && IsNumeric(b)) return Math.Abs(ToNumber(a) - ToNumber(b)) < 1e-9;
        return string.Equals(ToText(a), ToText(b), StringComparison.OrdinalIgnoreCase);
    }

    private static int Compare(object? a, object? b)
    {
        if (IsNumeric(a) && IsNumeric(b)) return ToNumber(a).CompareTo(ToNumber(b));
        return string.Compare(ToText(a), ToText(b), StringComparison.OrdinalIgnoreCase);
    }

    private static bool IsNumeric(object? value)
        => value is double or bool || (value is string s && double.TryParse(s, NumberStyles.Float, CultureInfo.InvariantCulture, out _));

    private static DateTime? ParseDate(string value)
    {
        if (string.IsNullOrWhiteSpace(value)) return null;
        if (DateTime.TryParse(value, CultureInfo.CurrentCulture, DateTimeStyles.None, out var dt)) return dt;
        if (DateTime.TryParse(value, CultureInfo.InvariantCulture, DateTimeStyles.None, out dt)) return dt;
        return null;
    }
}
