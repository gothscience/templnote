using System.Globalization;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace Templnote.Engine;

/// <summary>
/// Qt-compatible JSON helpers. Qt's QJsonValue conversions are lenient and
/// typed at the same time; System.Text.Json needs a small shim to match them.
/// </summary>
public static class Json
{
    public static readonly JsonSerializerOptions CompactOptions = new()
    {
        WriteIndented = false,
        Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping
    };

    public static JsonObject Object() => new();
    public static JsonArray Array() => new();

    public static JsonNode? Clone(JsonNode? node) => node?.DeepClone();

    public static JsonObject? AsObject(JsonNode? node) => node as JsonObject;
    public static JsonArray? AsArray(JsonNode? node) => node as JsonArray;

    public static JsonNode? Get(JsonObject? obj, string key)
        => obj is not null && obj.TryGetPropertyValue(key, out var value) ? value : null;

    public static bool Has(JsonNode? node, string key) => node is JsonObject o && o.ContainsKey(key);

    public static string Str(JsonNode? node)
    {
        if (node is JsonValue v && v.TryGetValue<string>(out var s)) return s;
        return string.Empty;
    }

    public static int Int(JsonNode? node, int fallback = 0)
    {
        if (node is null) return fallback;
        if (node is JsonValue v)
        {
            if (v.TryGetValue<int>(out var i)) return i;
            if (v.TryGetValue<long>(out var l) && l is >= int.MinValue and <= int.MaxValue) return (int)l;
            if (v.TryGetValue<double>(out var d) && double.IsFinite(d) && d is >= int.MinValue and <= int.MaxValue) return (int)d;
            if (v.TryGetValue<string>(out var s) && int.TryParse(s, NumberStyles.Integer, CultureInfo.InvariantCulture, out var p)) return p;
        }
        return fallback;
    }

    public static long Long(JsonNode? node, long fallback = 0)
    {
        if (node is null) return fallback;
        if (node is JsonValue v)
        {
            if (v.TryGetValue<long>(out var l)) return l;
            if (v.TryGetValue<int>(out var i)) return i;
            if (v.TryGetValue<double>(out var d) && double.IsFinite(d) && d >= long.MinValue && d < 9223372036854775808.0) return (long)d;
            if (v.TryGetValue<string>(out var s) && long.TryParse(s, NumberStyles.Integer, CultureInfo.InvariantCulture, out var p)) return p;
        }
        return fallback;
    }

    public static ulong ULong(JsonNode? node, ulong fallback = 0)
    {
        if (node is null) return fallback;
        if (node is JsonValue v)
        {
            if (v.TryGetValue<ulong>(out var u)) return u;
            if (v.TryGetValue<long>(out var l) && l >= 0) return (ulong)l;
            if (v.TryGetValue<double>(out var d) && double.IsFinite(d) && d >= 0 && d < 18446744073709551616.0) return (ulong)d;
            if (v.TryGetValue<string>(out var s) && ulong.TryParse(s, NumberStyles.Integer, CultureInfo.InvariantCulture, out var p)) return p;
        }
        return fallback;
    }

    public static double Double(JsonNode? node, double fallback = 0)
    {
        if (node is null) return fallback;
        if (node is JsonValue v)
        {
            if (v.TryGetValue<double>(out var d)) return d;
            if (v.TryGetValue<int>(out var i)) return i;
            if (v.TryGetValue<long>(out var l)) return l;
            if (v.TryGetValue<string>(out var s) && double.TryParse(s, NumberStyles.Float, CultureInfo.InvariantCulture, out var p)) return p;
        }
        return fallback;
    }

    public static bool Bool(JsonNode? node, bool fallback = false)
    {
        if (node is null) return fallback;
        if (node is JsonValue v)
        {
            if (v.TryGetValue<bool>(out var b)) return b;
            if (v.TryGetValue<int>(out var i)) return i != 0;
            if (v.TryGetValue<string>(out var s))
                return s.Equals("true", StringComparison.OrdinalIgnoreCase);
        }
        return fallback;
    }

    public static JsonNode? Parse(string text)
    {
        try { return JsonNode.Parse(text); }
        catch (JsonException) { return null; }
    }

    public static string Serialize(JsonNode? node)
        => node?.ToJsonString(CompactOptions) ?? "null";

    /// <summary>
    /// Compact JSON with object keys in ordinal order, matching
    /// QJsonDocument::toJson(Compact) key ordering. Used for content hashes
    /// and CRDT operation identity.
    /// </summary>
    public static string Canonical(JsonNode? node)
    {
        var sb = new StringBuilder();
        WriteCanonical(sb, node);
        return sb.ToString();
    }

    private static void WriteCanonical(StringBuilder sb, JsonNode? node)
    {
        switch (node)
        {
            case null:
                sb.Append("null");
                break;
            case JsonObject obj:
                sb.Append('{');
                var first = true;
                foreach (var key in obj.Select(k => k.Key).OrderBy(k => k, StringComparer.Ordinal))
                {
                    if (!first) sb.Append(',');
                    first = false;
                    WriteString(sb, key);
                    sb.Append(':');
                    WriteCanonical(sb, obj[key]);
                }
                sb.Append('}');
                break;
            case JsonArray arr:
                sb.Append('[');
                for (var i = 0; i < arr.Count; ++i)
                {
                    if (i > 0) sb.Append(',');
                    WriteCanonical(sb, arr[i]);
                }
                sb.Append(']');
                break;
            case JsonValue value:
                sb.Append(value.ToJsonString(CompactOptions));
                break;
            default:
                sb.Append("null");
                break;
        }
    }

    private static void WriteString(StringBuilder sb, string text)
        => sb.Append(JsonSerializer.Serialize(text, CompactOptions));

    public static object? ToVariant(JsonNode? node)
    {
        switch (node)
        {
            case null: return null;
            case JsonObject obj:
            {
                var map = new Dictionary<string, object?>(StringComparer.Ordinal);
                foreach (var pair in obj) map[pair.Key] = ToVariant(pair.Value);
                return map;
            }
            case JsonArray arr:
                return arr.Select(ToVariant).ToList();
            case JsonValue value:
                if (value.TryGetValue<bool>(out var b)) return b;
                if (value.TryGetValue<int>(out var i)) return i;
                if (value.TryGetValue<long>(out var l)) return l;
                if (value.TryGetValue<double>(out var d)) return d;
                if (value.TryGetValue<string>(out var s)) return s;
                return null;
            default:
                return null;
        }
    }

    public static JsonNode? FromVariant(object? value)
    {
        switch (value)
        {
            case null: return null;
            case bool b: return JsonValue.Create(b);
            case int i: return JsonValue.Create(i);
            case long l: return JsonValue.Create(l);
            case double d: return JsonValue.Create(d);
            case float f: return JsonValue.Create(f);
            case string s: return JsonValue.Create(s);
            case Dictionary<string, object?> map:
            {
                var obj = new JsonObject();
                foreach (var pair in map) obj[pair.Key] = FromVariant(pair.Value);
                return obj;
            }
            case System.Collections.IEnumerable list:
            {
                var arr = new JsonArray();
                foreach (var item in list) arr.Add(FromVariant(item));
                return arr;
            }
            default: return JsonValue.Create(value.ToString());
        }
    }

    public static Dictionary<string, object?> ToVariantMap(JsonNode? node)
        => ToVariant(node) as Dictionary<string, object?> ?? new Dictionary<string, object?>(StringComparer.Ordinal);
}
