using System.Text;
using System.Text.Json.Nodes;
using Templnote.Engine;

namespace Templnote.Core;

public static class MarkdownExporter
{
    public static string ToMarkdown(JsonObject document)
        => ToMarkdown(Json.Get(document, "blocks") as JsonArray ?? new JsonArray());

    public static string ToMarkdown(JsonArray blocks)
        => ToMarkdown(blocks.OfType<JsonObject>());

    public static string ToMarkdown(IEnumerable<JsonObject> blocks)
    {
        var list = blocks.Where(block => block is not null).ToList();
        var byId = new Dictionary<string, JsonObject>(StringComparer.Ordinal);
        foreach (var block in list)
        {
            var id = Json.Str(Json.Get(block, "id"));
            if (id.Length > 0) byId[id] = block;
        }
        var depths = new Dictionary<string, int>(StringComparer.Ordinal);
        foreach (var block in list)
        {
            var id = Json.Str(Json.Get(block, "id"));
            var depth = Depth(block, byId, depths, new HashSet<string>(StringComparer.Ordinal));
            if (id.Length > 0) depths[id] = depth;
        }

        var output = new StringBuilder();
        var openColumns = new Stack<(string Id, int Depth)>();
        var visitedColumns = new HashSet<string>(StringComparer.Ordinal);
        var previousType = string.Empty;
        var previousDepth = 0;

        foreach (var block in list)
        {
            var type = Json.Str(Json.Get(block, "type"));
            var id = Json.Str(Json.Get(block, "id"));
            var depth = depths.TryGetValue(id, out var value) ? value : 0;
            while (openColumns.Count > 0 && !IsDescendantOfColumns(block, openColumns.Peek().Id, byId, visitedColumns))
            {
                var (_, colDepth) = openColumns.Pop();
                if (output.Length > 0) output.Append('\n');
                output.Append(Indent(":::", colDepth));
            }

            if (output.Length > 0)
            {
                var tight = (IsList(type) && IsList(previousType) && depth == previousDepth)
                    || type is "column" or "columns"
                    || previousType is "column" or "columns";
                output.Append(tight ? '\n' : "\n\n");
            }
            output.Append(Indent(Emit(block, type), depth));
            previousType = type;
            previousDepth = depth;
            if (type == "columns")
                openColumns.Push((id.Length > 0 ? id : "__columns__", depth));
        }

        while (openColumns.Count > 0)
        {
            var (_, colDepth) = openColumns.Pop();
            if (output.Length > 0) output.Append('\n');
            output.Append(Indent(":::", colDepth));
        }
        return output.ToString().TrimEnd();
    }

    private static bool IsList(string type)
        => type is "bullet" or "numberedList" or "todo" or "toggle";

    private static int Depth(JsonObject block, Dictionary<string, JsonObject> byId,
        Dictionary<string, int> depths, HashSet<string> visited)
    {
        var id = Json.Str(Json.Get(block, "id"));
        if (visited.Contains(id)) return 0;
        if (depths.TryGetValue(id, out var known)) return known;
        var parentId = Json.Str(Json.Get(block, "parentId"));
        if (parentId.Length == 0) return 0;
        visited.Add(id);
        var depth = byId.TryGetValue(parentId, out var parent)
            ? Depth(parent, byId, depths, visited) + 1
            : 1;
        visited.Remove(id);
        depths[id] = depth;
        return depth;
    }

    private static bool IsDescendantOfColumns(JsonObject block, string targetColumnsId,
        Dictionary<string, JsonObject> byId, HashSet<string> visited)
    {
        visited.Clear();
        var current = block;
        for (var guard = 0; guard < 64; ++guard)
        {
            var id = Json.Str(Json.Get(current, "id"));
            if (!visited.Add(id)) return false;
            if (string.Equals(Json.Str(Json.Get(current, "type")), "columns", StringComparison.Ordinal))
            {
                var colId = id.Length > 0 ? id : "__columns__";
                if (string.Equals(colId, targetColumnsId, StringComparison.Ordinal)) return true;
            }
            var parentId = Json.Str(Json.Get(current, "parentId"));
            if (parentId.Length == 0 || !byId.TryGetValue(parentId, out var parent)) return false;
            current = parent;
        }
        return false;
    }

    private static string Indent(string markdown, int level)
    {
        if (level <= 0) return markdown;
        var prefix = new string(' ', level * 2);
        return string.Join('\n', markdown.Split('\n')
            .Select(line => line.Length > 0 ? prefix + line : line));
    }

    private static string FenceFor(string text)
    {
        var maxRun = 0;
        var run = 0;
        foreach (var ch in text)
        {
            if (ch == '`')
            {
                if (++run > maxRun) maxRun = run;
            }
            else run = 0;
        }
        return new string('`', Math.Max(3, maxRun + 1));
    }

    private static string ListIndent(JsonObject? metadata)
        => new(' ', Math.Max(0, Json.Int(Json.Get(metadata, "listIndent"), 0)) * 2);

    private static string Emit(JsonObject block, string type)
    {
        var text = Json.Str(Json.Get(block, "text"));
        var metadata = Json.Get(block, "metadata") as JsonObject;
        switch (type)
        {
            case "heading":
            {
                var level = Math.Clamp(Json.Int(Json.Get(block, "headingLevel"), 1), 1, 6);
                return new string('#', level) + " " + text;
            }
            case "bullet":
                return ListIndent(metadata) + "- " + text;
            case "numberedList":
            {
                var num = Math.Max(1, Json.Int(Json.Get(metadata, "listNumber"), 1));
                return $"{ListIndent(metadata)}{num}. {text}";
            }
            case "todo":
                return ListIndent(metadata) + (Json.Bool(Json.Get(metadata, "checked")) ? "- [x] " + text : "- [ ] " + text);
            case "quote":
                return string.Join('\n', text.Split('\n').Select(line => "> " + line));
            case "code":
            {
                var language = Json.Str(Json.Get(metadata, "codeLanguage"));
                var fence = FenceFor(text);
                return fence + language + "\n" + text + "\n" + fence;
            }
            case "divider": return "---";
            case "callout":
            {
                var calloutType = Json.Str(Json.Get(metadata, "calloutType"));
                if (calloutType.Length == 0) calloutType = "NOTE";
                var prefix = "> [!" + calloutType.ToUpperInvariant() + "]";
                var lines = text.Split('\n');
                var sb = new System.Text.StringBuilder(prefix);
                if (lines[0].Length > 0) sb.Append(' ').Append(lines[0]);
                for (var i = 1; i < lines.Length; ++i) sb.Append("\n> ").Append(lines[i]);
                return sb.ToString();
            }
            case "table": return EmitTable(metadata, text);
            case "image":
                return "![" + text + "](" + Json.Str(Json.Get(metadata, "imageSource")) + ")";
            case "math":
                return text.Contains('\n') ? "$$\n" + text + "\n$$" : "$$" + text + "$$";
            case "diagram": return "```mermaid\n" + text + "\n```";
            case "chart": return "```chart\n" + text + "\n```";
            case "toggle":
            {
                var collapsed = Json.Bool(Json.Get(metadata, "collapsed"), true);
                return (collapsed ? "- [+] " : "- [-] ") + text;
            }
            case "columns":
            {
                var count = Json.Int(Json.Get(metadata, "columns"), 2);
                return ":::columns " + (count < 1 ? 2 : count);
            }
            case "column": return ":::column";
            case "footnote": return text;
            case "frontmatter": return "---\n" + text + "\n---";
            default: return text;
        }
    }

    private static string EmitTable(JsonObject? metadata, string fallback)
    {
        var table = Json.Get(metadata, "table") as JsonObject;
        if (table is null) return fallback;
        var columns = Json.Get(table, "columns") as JsonArray ?? new JsonArray();
        var rows = Json.Get(table, "rows") as JsonArray ?? new JsonArray();
        if (columns.Count == 0) return fallback;

        var ids = columns.Select(column => Json.Str(Json.Get(column as JsonObject, "id"))).ToList();
        var globalAlign = Json.Get(table, "align") as JsonArray;
        var aligns = new List<string>();
        for (var i = 0; i < ids.Count; ++i)
        {
            var align = globalAlign is not null && i < globalAlign.Count
                ? Json.Str(globalAlign[i])
                : Json.Str(Json.Get(columns[i] as JsonObject, "align"));
            aligns.Add(align is "left" or "center" or "right" ? align : string.Empty);
        }

        static string Escape(string value) => value.Replace("|", "\\|", StringComparison.Ordinal);
        static string Cell(JsonObject? row, string id)
            => Escape(Json.Str(Json.Get(Json.Get(row, "cells") as JsonObject, id)));

        var output = new StringBuilder();
        var header = rows.Count > 0 ? rows[0] as JsonObject : null;
        output.Append("| ").Append(string.Join(" | ", ids.Select(id => Cell(header, id)))).Append(" |");
        output.Append("\n| ").Append(string.Join(" | ", aligns.Select(align => align switch
        {
            "left" => ":---",
            "center" => ":---:",
            "right" => "---:",
            _ => "---"
        }))).Append(" |");
        for (var r = 1; r < rows.Count; ++r)
        {
            var row = rows[r] as JsonObject;
            output.Append("\n| ").Append(string.Join(" | ", ids.Select(id => Cell(row, id)))).Append(" |");
        }
        return output.ToString();
    }
}
