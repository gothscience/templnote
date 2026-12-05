using System.Text;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using Templnote.Engine;

namespace Templnote.Core;

/// <summary>
/// Renders a Templnote document (engine JSON) to a styled, self-contained HTML
/// file. Images found under <paramref name="documentDirectory"/> are embedded as
/// data URIs (up to 2&nbsp;MB each); grid/database blocks are rendered as tables
/// via the optional resolver.
/// </summary>
public static class HtmlExporter
{
    public delegate (List<string> Headers, List<List<string>> Rows)? GridTableResolver(string gridId);

    private const int MaxEmbedBytes = 2 * 1024 * 1024;

    public static string ToHtml(
        JsonObject document,
        string? title = null,
        string? documentDirectory = null,
        GridTableResolver? gridTableProvider = null)
    {
        var blocks = Json.Get(document, "blocks") as JsonArray ?? new JsonArray();
        var ctx = new RenderContext(documentDirectory, gridTableProvider, blocks);
        var body = new StringBuilder();
        ctx.RenderLevel(string.Empty, body, 0);

        return "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\">" +
               "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">" +
               "<title>" + Escape(title ?? "Document") + "</title><style>" + Css +
               "</style></head><body>" + body + "</body></html>";
    }

    internal static string Escape(string text)
        => text.Replace("&", "&amp;", StringComparison.Ordinal)
               .Replace("<", "&lt;", StringComparison.Ordinal)
               .Replace(">", "&gt;", StringComparison.Ordinal);

    internal static string EscapeAttr(string text)
        => Escape(text).Replace("\"", "&quot;", StringComparison.Ordinal);

    internal static string ColorHex(string name) => name switch
    {
        "gray" => "#9CA3AF",
        "brown" => "#B45309",
        "orange" => "#EA580C",
        "yellow" => "#CA8A04",
        "green" => "#16A34A",
        "blue" => "#2563EB",
        "purple" => "#9333EA",
        "pink" => "#DB2777",
        "red" => "#DC2626",
        _ => "#DC2626"
    };

    internal static string InlineToHtml(string raw, IReadOnlyList<BlockSpan> spans)
    {
        var relevant = spans
            .Where(s => s.Kind is BlockSpan.Color or BlockSpan.Highlight or BlockSpan.Link)
            .ToList();
        if (relevant.Count == 0) return ApplyInlineMarkdown(Escape(raw));

        var points = new SortedSet<int> { 0, raw.Length };
        foreach (var span in relevant)
        {
            points.Add(Math.Clamp(span.Start, 0, raw.Length));
            points.Add(Math.Clamp(span.End, 0, raw.Length));
        }
        var ordered = points.ToList();
        var sb = new StringBuilder();
        for (var i = 0; i < ordered.Count - 1; ++i)
        {
            var start = ordered[i];
            var end = ordered[i + 1];
            if (end <= start) continue;
            var active = relevant
                .Where(s => s.Start <= start && s.End >= end)
                .OrderBy(s => s.Start).ThenByDescending(s => s.End)
                .ToList();
            var segment = ApplyInlineMarkdown(Escape(raw[start..end]));
            // Apply innermost-first so outer spans wrap them.
            for (var j = active.Count - 1; j >= 0; --j)
            {
                var span = active[j];
                segment = span.Kind switch
                {
                    BlockSpan.Color => $"<span style=\"color:{ColorHex(span.Value)}\">{segment}</span>",
                    BlockSpan.Highlight => span.Value.Length == 0
                        ? $"<mark>{segment}</mark>"
                        : $"<mark style=\"background:{ColorHex(span.Value)}\">{segment}</mark>",
                    BlockSpan.Link => $"<a href=\"{EscapeAttr(span.Value)}\">{segment}</a>",
                    _ => segment
                };
            }
            sb.Append(segment);
        }
        return sb.ToString();
    }

    internal static string ApplyInlineMarkdown(string escaped)
    {
        var s = escaped;
        s = Regex.Replace(s, @"\*\*([^*]+)\*\*", "<strong>$1</strong>");
        s = Regex.Replace(s, @"~~([^~]+)~~", "<del>$1</del>");
        s = Regex.Replace(s, @"`([^`]+)`", "<code>$1</code>");
        s = Regex.Replace(s, @"\[([^\]]+)\]\(([^)\s]+)\)", "<a href=\"$2\">$1</a>");
        s = Regex.Replace(s, @"==([^=]+)==", "<mark>$1</mark>");
        s = Regex.Replace(s, @"<u>(.*?)</u>", "<u>$1</u>", RegexOptions.IgnoreCase);
        s = Regex.Replace(s, @"\*([^*\n]+)\*", "<em>$1</em>");
        return s;
    }

    private sealed class RenderContext
    {
        private readonly string? _documentDirectory;
        private readonly GridTableResolver? _gridProvider;
        private readonly List<JsonObject> _blocks;
        private readonly Dictionary<string, int> _slugCounts = new(StringComparer.Ordinal);
        private readonly List<(int Level, string Slug, string Text)> _headings = new();

        public RenderContext(string? documentDirectory, GridTableResolver? gridProvider, JsonArray blocks)
        {
            _documentDirectory = documentDirectory;
            _gridProvider = gridProvider;
            _blocks = blocks.OfType<JsonObject>().ToList();
            foreach (var block in _blocks)
            {
                if (Json.Str(Json.Get(block, "type")) == "heading")
                {
                    var text = Json.Str(Json.Get(block, "text"));
                    var level = Math.Clamp(Json.Int(Json.Get(block, "headingLevel"), 1), 1, 6);
                    _headings.Add((level, UniqueSlug(Slugify(text)), text));
                }
            }
        }

        private string Slugify(string text)
        {
            var sb = new StringBuilder();
            foreach (var ch in text.ToLowerInvariant())
            {
                if (char.IsLetterOrDigit(ch)) sb.Append(ch);
                else if (ch is ' ' or '-' or '_') sb.Append('-');
            }
            return sb.Length == 0 ? "section" : sb.ToString();
        }

        private string UniqueSlug(string slug)
        {
            if (!_slugCounts.TryGetValue(slug, out var n))
            {
                _slugCounts[slug] = 1;
                return slug;
            }
            _slugCounts[slug] = ++n;
            return slug + "-" + n;
        }

        public void RenderLevel(string parentId, StringBuilder sb, int depth)
        {
            if (depth > 16) return;
            var inUl = false;
            var inOl = false;
            void CloseLists()
            {
                if (inUl) { sb.Append("</ul>"); inUl = false; }
                if (inOl) { sb.Append("</ol>"); inOl = false; }
            }

            foreach (var block in _blocks.Where(b => Json.Str(Json.Get(b, "parentId")) == parentId))
            {
                var type = Json.Str(Json.Get(block, "type"));
                var text = Json.Str(Json.Get(block, "text"));
                var id = Json.Str(Json.Get(block, "id"));
                var metadata = Json.Get(block, "metadata") as JsonObject;
                var spans = metadata is null
                    ? (IReadOnlyList<BlockSpan>)Array.Empty<BlockSpan>()
                    : BlockSpanOps.Parse(Json.ToVariant(Json.Get(metadata, BlockSpan.MetadataKey)));
                var inline = InlineToHtml(text, spans).Replace("\n", "<br>", StringComparison.Ordinal);

                switch (type)
                {
                    case "heading":
                    {
                        CloseLists();
                        var level = Math.Clamp(Json.Int(Json.Get(block, "headingLevel"), 1), 1, 6);
                        var slug = SlugFor(block);
                        sb.Append($"<h{level} id=\"{slug}\">{inline}</h{level}>");
                        break;
                    }
                    case "bullet":
                        if (!inUl) { CloseLists(); sb.Append("<ul>"); inUl = true; }
                        sb.Append($"<li>{inline}</li>");
                        break;
                    case "numberedList":
                        if (!inOl) { CloseLists(); sb.Append("<ol>"); inOl = true; }
                        sb.Append($"<li>{inline}</li>");
                        break;
                    case "todo":
                    {
                        if (!inUl) { CloseLists(); sb.Append("<ul class=\"todos\">"); inUl = true; }
                        var box = Json.Bool(Json.Get(metadata, "checked")) ? "☑" : "☐";
                        sb.Append($"<li>{box} {inline}</li>");
                        break;
                    }
                    case "toggle":
                        CloseLists();
                        var collapsed = Json.Bool(Json.Get(metadata, "collapsed"));
                        sb.Append(collapsed ? "<details>" : "<details open>");
                        sb.Append($"<summary>{inline}</summary>");
                        RenderLevel(id, sb, depth + 1);
                        sb.Append("</details>");
                        break;
                    case "columns":
                        CloseLists();
                        sb.Append("<div class=\"cols\">");
                        RenderLevel(id, sb, depth + 1);
                        sb.Append("</div>");
                        break;
                    case "column":
                        CloseLists();
                        sb.Append("<div class=\"col\">");
                        RenderLevel(id, sb, depth + 1);
                        sb.Append("</div>");
                        break;
                    case "quote":
                        CloseLists();
                        sb.Append($"<blockquote>{inline}</blockquote>");
                        break;
                    case "callout":
                    {
                        CloseLists();
                        var kind = Json.Str(Json.Get(metadata, "calloutType"));
                        if (kind.Length == 0) kind = "note";
                        sb.Append($"<div class=\"callout callout-{EscapeAttr(kind.ToLowerInvariant())}\">{inline}</div>");
                        break;
                    }
                    case "code":
                        CloseLists();
                        sb.Append($"<pre><code>{Escape(text)}</code></pre>");
                        break;
                    case "divider":
                        CloseLists();
                        sb.Append("<hr>");
                        break;
                    case "image":
                    {
                        CloseLists();
                        var src = Json.Str(Json.Get(metadata, "imageSource"));
                        sb.Append($"<p><img src=\"{EscapeAttr(ImageSrc(src))}\" alt=\"{EscapeAttr(text)}\"></p>");
                        break;
                    }
                    case "audio":
                    case "video":
                    {
                        CloseLists();
                        var url = Json.Str(Json.Get(metadata, "url"));
                        if (url.Length > 0)
                            sb.Append(type == "audio"
                                ? $"<p><audio controls src=\"{EscapeAttr(url)}\"></audio></p>"
                                : $"<p><video controls src=\"{EscapeAttr(url)}\"></video></p>");
                        break;
                    }
                    case "table":
                        CloseLists();
                        sb.Append(HtmlTable(metadata));
                        break;
                    case "gridView":
                    {
                        CloseLists();
                        var gridId = Json.Str(Json.Get(metadata, "gridId"));
                        if (gridId.Length == 0) gridId = Json.Str(Json.Get(metadata, "databaseId"));
                        var table = _gridProvider?.Invoke(gridId);
                        sb.Append(table is null
                            ? "<p><em>[Database]</em></p>"
                            : RenderDataTable(table.Value.Headers, table.Value.Rows));
                        break;
                    }
                    case "math":
                        CloseLists();
                        sb.Append($"<p class=\"math\">{Escape(text)}</p>");
                        break;
                    case "diagram":
                    case "chart":
                        CloseLists();
                        sb.Append($"<pre><code>{Escape(text)}</code></pre>");
                        break;
                    case "bookmark":
                    case "embed":
                    case "file":
                    case "pageLink":
                    {
                        CloseLists();
                        var url = Json.Str(Json.Get(metadata, "url"));
                        var pagePath = Json.Str(Json.Get(metadata, "pagePath"));
                        var href = url.Length > 0 ? url : pagePath;
                        var label = Json.Str(Json.Get(metadata, "title"));
                        if (label.Length == 0) label = text.Length > 0 ? text : href;
                        if (href.Length > 0)
                            sb.Append($"<p><a href=\"{EscapeAttr(href)}\">{Escape(label)}</a></p>");
                        else if (text.Length > 0)
                            sb.Append($"<p>{inline}</p>");
                        break;
                    }
                    case "tableOfContents":
                        CloseLists();
                        sb.Append("<nav class=\"toc\"><ul>");
                        foreach (var (level, slug, headingText) in _headings)
                        {
                            sb.Append($"<li class=\"toc-h{level}\"><a href=\"#{slug}\">{Escape(headingText)}</a></li>");
                        }
                        sb.Append("</ul></nav>");
                        break;
                    case "breadcrumb":
                        CloseLists();
                        break;
                    case "footnote":
                        CloseLists();
                        sb.Append($"<p class=\"footnote\">{inline}</p>");
                        break;
                    case "frontmatter":
                        break;
                    case "syncedBlock":
                        CloseLists();
                        if (text.Length > 0) sb.Append($"<p>{inline}</p>");
                        break;
                    default:
                        CloseLists();
                        if (text.Length > 0) sb.Append($"<p>{inline}</p>");
                        break;
                }
            }
            CloseLists();
        }

        private string SlugFor(JsonObject headingBlock)
        {
            // Headings were slugged in order during construction; match by position
            // is fragile, so recompute deterministically from text + occurrence index
            // is unnecessary — use the precomputed slug by matching text+level order.
            var text = Json.Str(Json.Get(headingBlock, "text"));
            var level = Math.Clamp(Json.Int(Json.Get(headingBlock, "headingLevel"), 1), 1, 6);
            var match = _headings.FirstOrDefault(h => h.Level == level && h.Text == text);
            return match.Slug ?? Slugify(text);
        }

        private string ImageSrc(string src)
        {
            if (string.IsNullOrWhiteSpace(src) || _documentDirectory is null) return src;
            try
            {
                var candidate = Path.IsPathRooted(src) ? src : Path.Combine(_documentDirectory, src);
                if (!File.Exists(candidate)) return src;
                var info = new FileInfo(candidate);
                if (info.Length > MaxEmbedBytes) return src;
                var mime = MimeForExtension(Path.GetExtension(candidate));
                return $"data:{mime};base64," + Convert.ToBase64String(File.ReadAllBytes(candidate));
            }
            catch { return src; }
        }

        private static string MimeForExtension(string ext) => ext.ToLowerInvariant() switch
        {
            ".png" => "image/png",
            ".jpg" or ".jpeg" => "image/jpeg",
            ".gif" => "image/gif",
            ".webp" => "image/webp",
            ".svg" => "image/svg+xml",
            ".bmp" => "image/bmp",
            _ => "application/octet-stream"
        };

        private static string HtmlTable(JsonObject? metadata)
        {
            var table = Json.Get(metadata, "table") as JsonObject;
            if (table is null) return string.Empty;
            var columns = Json.Get(table, "columns") as JsonArray;
            var rows = Json.Get(table, "rows") as JsonArray;
            if (columns is null || rows is null || columns.Count == 0) return string.Empty;
            var ids = columns.OfType<JsonObject>().Select(c => Json.Str(Json.Get(c, "id"))).ToList();
            var sb = new StringBuilder("<table>");
            var first = true;
            foreach (var rowNode in rows)
            {
                if (rowNode is not JsonObject row) continue;
                var cells = Json.Get(row, "cells") as JsonObject;
                sb.Append("<tr>");
                foreach (var id in ids)
                {
                    var value = cells is null ? string.Empty : Json.Str(Json.Get(cells, id));
                    var tag = first ? "th" : "td";
                    sb.Append($"<{tag}>{ApplyInlineMarkdown(Escape(value))}</{tag}>");
                }
                sb.Append("</tr>");
                first = false;
            }
            sb.Append("</table>");
            return sb.ToString();
        }

        private static string RenderDataTable(List<string> headers, List<List<string>> rows)
        {
            var sb = new StringBuilder("<table>");
            if (headers.Count > 0)
            {
                sb.Append("<tr>");
                foreach (var h in headers) sb.Append($"<th>{Escape(h)}</th>");
                sb.Append("</tr>");
            }
            foreach (var row in rows)
            {
                sb.Append("<tr>");
                foreach (var cell in row) sb.Append($"<td>{Escape(cell)}</td>");
                sb.Append("</tr>");
            }
            sb.Append("</table>");
            return sb.ToString();
        }
    }

    private const string Css = @"
body{font-family:system-ui,-apple-system,'Segoe UI',sans-serif;max-width:760px;margin:0 auto;padding:40px 24px;line-height:1.65;color:#1f2937;background:#ffffff}
h1{font-size:28px;margin:28px 0 12px}h2{font-size:22px;margin:24px 0 10px}h3{font-size:17px;margin:20px 0 8px}h4,h5,h6{margin:16px 0 6px}
p{margin:10px 0}ul,ol{margin:10px 0;padding-left:26px}li{margin:4px 0}
ul.todos{list-style:none;padding-left:4px}
pre{background:#f3f4f6;border:1px solid #e5e7eb;border-radius:8px;padding:14px;overflow-x:auto}
code{font-family:Consolas,'Cascadia Code',monospace;font-size:13px;background:#f3f4f6;padding:1px 5px;border-radius:4px}
pre code{background:transparent;padding:0}
blockquote{border-left:3px solid #d1d5db;margin:14px 0;padding:2px 0 2px 16px;color:#4b5563}
.callout{border-radius:8px;padding:12px 16px;margin:14px 0;background:#eff6ff;border:1px solid #bfdbfe}
.callout-tip{background:#f0fdf4;border-color:#bbf7d0}.callout-warning{background:#fffbeb;border-color:#fde68a}
.callout-important{background:#faf5ff;border-color:#e9d5ff}.callout-caution{background:#fef2f2;border-color:#fecaca}
table{border-collapse:collapse;margin:14px 0;width:100%}th,td{border:1px solid #e5e7eb;padding:7px 10px;text-align:left;font-size:14px}th{background:#f9fafb}
img{max-width:100%;border-radius:8px}hr{border:none;border-top:1px solid #e5e7eb;margin:26px 0}
a{color:#2563eb}.math{font-family:Georgia,serif;font-style:italic;text-align:center;font-size:17px}
.footnote{font-size:13px;color:#6b7280}.cols{display:flex;gap:20px}.col{flex:1}
.toc{background:#f9fafb;border:1px solid #e5e7eb;border-radius:8px;padding:12px 20px}
.toc-h2{margin-left:16px}.toc-h3{margin-left:32px}.toc-h4,.toc-h5,.toc-h6{margin-left:48px}
details{margin:10px 0}summary{cursor:pointer;font-weight:600}";
}
