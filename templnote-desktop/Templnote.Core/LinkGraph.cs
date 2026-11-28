using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using Templnote.Engine;

namespace Templnote.Core;

public sealed record GraphNode(string Path, string Title);
public sealed record GraphEdge(string Source, string Target, string Label);
public sealed record Backlink(string Path, string Title, string Snippet);

public sealed partial class LinkGraph
{
    [GeneratedRegex(@"\[\[([^\]]+)\]\]")]
    private static partial Regex WikiLinkRegex();
    private sealed record LinkedDocument(string Path, string Title, string Text);

    public string DocumentsRoot { get; }

    private readonly Dictionary<string, (long Ticks, LinkedDocument Document)> _cache = new(StringComparer.OrdinalIgnoreCase);

    public LinkGraph(string documentsRoot) => DocumentsRoot = documentsRoot;

    private List<LinkedDocument> ReadDocuments()
    {
        var result = new List<LinkedDocument>();
        if (!Directory.Exists(DocumentsRoot)) return result;
        var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (var path in Directory.EnumerateFiles(DocumentsRoot, "*.templnote", SearchOption.AllDirectories))
        {
            seen.Add(path);
            var ticks = File.GetLastWriteTimeUtc(path).Ticks;
            if (_cache.TryGetValue(path, out var cached) && cached.Ticks == ticks)
            {
                result.Add(cached.Document);
                continue;
            }
            try
            {
                var node = Json.Parse(File.ReadAllText(path));
                if (node is not JsonObject obj) continue;
                var text = string.Join('\n', (Json.Get(obj, "blocks") as JsonArray ?? new JsonArray())
                    .Select(b => Json.Str(Json.Get(b as JsonObject, "text"))));
                var document = new LinkedDocument(path, Path.GetFileNameWithoutExtension(path), text);
                _cache[path] = (ticks, document);
                result.Add(document);
            }
            catch { /* unreadable documents are skipped */ }
        }
        foreach (var stale in _cache.Keys.Where(k => !seen.Contains(k)).ToList()) _cache.Remove(stale);
        return result;
    }

    private static IEnumerable<string> WikiTargets(string text)
    {
        foreach (Match match in WikiLinkRegex().Matches(text))
        {
            var target = match.Groups[1].Value.Trim();
            if (target.Length > 0) yield return target;
        }
    }

    public (List<GraphNode> Nodes, List<GraphEdge> Edges) Build()
    {
        var documents = ReadDocuments();
        var nodes = documents.Select(d => new GraphNode(d.Path, d.Title)).ToList();
        var edges = new List<GraphEdge>();
        var byTitle = documents.GroupBy(d => d.Title.ToLowerInvariant())
            .ToDictionary(g => g.Key, g => g.First().Path, StringComparer.OrdinalIgnoreCase);
        foreach (var document in documents)
            foreach (var target in WikiTargets(document.Text))
            {
                if (!byTitle.TryGetValue(target.ToLowerInvariant(), out var targetPath)) continue;
                if (string.Equals(targetPath, document.Path, StringComparison.OrdinalIgnoreCase)) continue;
                edges.Add(new GraphEdge(document.Path, targetPath, target));
            }
        return (nodes, edges);
    }

    public List<Backlink> BacklinksFor(string target)
    {
        var needle = "[[" + target.Trim() + "]]";
        if (target.Trim().Length == 0) return new List<Backlink>();
        var result = new List<Backlink>();
        foreach (var document in ReadDocuments())
        {
            var at = document.Text.IndexOf(needle, StringComparison.OrdinalIgnoreCase);
            if (at < 0) continue;
            var from = Math.Max(0, at - 60);
            var length = Math.Min(document.Text.Length - from, needle.Length + 80);
            result.Add(new Backlink(document.Path, document.Title, document.Text.Substring(from, length)));
        }
        return result;
    }
}
