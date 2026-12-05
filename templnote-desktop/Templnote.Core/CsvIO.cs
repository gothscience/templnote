using System.Globalization;
using System.Text;

namespace Templnote.Core;

/// <summary>RFC-4180-style CSV parsing/writing plus column type inference for grid import.</summary>
public static class CsvIO
{
    public static (List<string> Headers, List<List<string>> Rows) Parse(string text)
    {
        var records = ParseRecords(text);
        if (records.Count == 0) return (new List<string>(), new List<List<string>>());
        var headers = records[0];
        var rows = records.Skip(1).Where(r => r.Count > 0 && !(r.Count == 1 && r[0].Length == 0)).ToList();
        return (headers, rows);
    }

    private static List<List<string>> ParseRecords(string text)
    {
        var records = new List<List<string>>();
        var field = new StringBuilder();
        var record = new List<string>();
        var inQuotes = false;

        void EndField()
        {
            record.Add(field.ToString());
            field.Clear();
        }

        void EndRecord()
        {
            EndField();
            records.Add(new List<string>(record));
            record.Clear();
        }

        for (var i = 0; i < text.Length; ++i)
        {
            var c = text[i];
            if (inQuotes)
            {
                if (c == '"')
                {
                    if (i + 1 < text.Length && text[i + 1] == '"') { field.Append('"'); ++i; }
                    else inQuotes = false;
                }
                else field.Append(c);
            }
            else if (c == '"' && field.Length == 0)
            {
                inQuotes = true;
            }
            else if (c == ',')
            {
                EndField();
            }
            else if (c == '\r')
            {
                if (i + 1 < text.Length && text[i + 1] == '\n') ++i;
                EndRecord();
            }
            else if (c == '\n')
            {
                EndRecord();
            }
            else field.Append(c);
        }
        if (field.Length > 0 || record.Count > 0) EndRecord();
        return records;
    }

    public static string ToCsv(IReadOnlyList<string> headers, IReadOnlyList<IReadOnlyList<string>> rows)
    {
        var sb = new StringBuilder();
        AppendRecord(sb, headers);
        foreach (var row in rows) AppendRecord(sb, row);
        return sb.ToString();
    }

    private static void AppendRecord(StringBuilder sb, IReadOnlyList<string> fields)
    {
        for (var i = 0; i < fields.Count; ++i)
        {
            if (i > 0) sb.Append(',');
            var value = fields[i] ?? string.Empty;
            if (value.Contains(',') || value.Contains('"') || value.Contains('\n') || value.Contains('\r'))
            {
                sb.Append('"').Append(value.Replace("\"", "\"\"", StringComparison.Ordinal)).Append('"');
            }
            else sb.Append(value);
        }
        sb.Append("\r\n");
    }

    /// <summary>Index of the Title/Name column (case-insensitive), default 0.</summary>
    public static int InferTitleIndex(IReadOnlyList<string> headers)
    {
        for (var i = 0; i < headers.Count; ++i)
        {
            if (string.Equals(headers[i].Trim(), "Title", StringComparison.OrdinalIgnoreCase)
                || string.Equals(headers[i].Trim(), "Name", StringComparison.OrdinalIgnoreCase))
                return i;
        }
        return 0;
    }

    /// <summary>Infers a grid property type name ("Number"/"Date"/"Checkbox"/"Text") from sample values.</summary>
    public static string InferTypeName(IReadOnlyList<string> values)
    {
        var nonEmpty = values.Select(v => v?.Trim() ?? string.Empty).Where(v => v.Length > 0).Take(20).ToList();
        if (nonEmpty.Count == 0) return "Text";
        if (nonEmpty.All(v => bool.TryParse(v, out _))) return "Checkbox";
        if (nonEmpty.All(v => double.TryParse(v, NumberStyles.Float, CultureInfo.InvariantCulture, out _))) return "Number";
        if (nonEmpty.All(v => DateTime.TryParseExact(v, new[] { "yyyy-MM-dd", "yyyy/MM/dd", "MM/dd/yyyy", "dd/MM/yyyy" },
                CultureInfo.InvariantCulture, DateTimeStyles.None, out _))) return "Date";
        return "Text";
    }
}
