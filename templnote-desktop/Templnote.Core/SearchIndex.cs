using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using Templnote.Engine;

namespace Templnote.Core;

public sealed class SearchResult
{
    public string DocumentPath { get; set; } = string.Empty;
    public string DocumentTitle { get; set; } = string.Empty;
    public string BlockId { get; set; } = string.Empty;
    public string BlockText { get; set; } = string.Empty;
    public string Snippet { get; set; } = string.Empty;
    public List<(int Start, int Length)> Ranges { get; } = new();
    public List<(int Start, int Length)> SnippetRanges { get; } = new();
    public int MatchCount { get; set; }
    public int DocumentMatchCount { get; set; }
    public double Rank { get; set; }
}

public sealed class SearchOutcome
{
    public List<SearchResult> Results { get; } = new();
    public bool Truncated { get; set; }
}

/// <summary>In-memory derived index over all .templnote blocks.</summary>
public sealed partial class SearchIndex
{
    [GeneratedRegex(@"[\p{L}\p{N}_]+")]
    private static partial Regex TokenRegex();
    private sealed class IndexedBlock
    {
        public string Path { get; init; } = string.Empty;
        public string Title { get; init; } = string.Empty;
        public string BlockId { get; init; } = string.Empty;
        public string Text { get; init; } = string.Empty;
        public List<(string Text, int Start, int Length)> Tokens { get; init; } = new();
    }

    private readonly object _gate = new();
    private readonly List<IndexedBlock> _blocks = new();
    private readonly Dictionary<string, (long Ticks, List<IndexedBlock> Blocks)> _fileCache = new(StringComparer.OrdinalIgnoreCase);
    public string DocumentsRoot { get; }

    public SearchIndex(string documentsRoot) => DocumentsRoot = documentsRoot;

    public int Count { get { lock (_gate) return _blocks.Count; } }

    public void SyncIncremental()
    {
        if (!Directory.Exists(DocumentsRoot)) return;
        // Read documents outside the lock so a long disk scan cannot block searches.
        Dictionary<string, (long Ticks, List<IndexedBlock> Blocks)> cacheCopy;
        lock (_gate) cacheCopy = new Dictionary<string, (long Ticks, List<IndexedBlock> Blocks)>(_fileCache, StringComparer.OrdinalIgnoreCase);

        var fresh = new List<IndexedBlock>();
        var nextCache = new Dictionary<string, (long Ticks, List<IndexedBlock> Blocks)>(StringComparer.OrdinalIgnoreCase);
        foreach (var path in Directory.EnumerateFiles(DocumentsRoot, "*.templnote", SearchOption.AllDirectories))
        {
            try
            {
                var ticks = File.GetLastWriteTimeUtc(path).Ticks;
                if (cacheCopy.TryGetValue(path, out var cached) && cached.Ticks == ticks)
                {
                    nextCache[path] = cached;
                    fresh.AddRange(cached.Blocks);
                    continue;
                }
                var node = Json.Parse(File.ReadAllText(path));
                if (node is not JsonObject obj || Json.Get(obj, "blocks") is not JsonArray blocks) continue;
                var title = Path.GetFileNameWithoutExtension(path);
                var docBlocks = new List<IndexedBlock>();
                foreach (var value in blocks)
                {
                    if (value is not JsonObject block) continue;
                    var id = Json.Str(Json.Get(block, "id"));
                    var text = Json.Str(Json.Get(block, "text"));
                    if (id.Length == 0) continue;
                    docBlocks.Add(new IndexedBlock
                    {
                        Path = path, Title = title, BlockId = id, Text = text, Tokens = Tokenize(text)
                    });
                }
                nextCache[path] = (ticks, docBlocks);
                fresh.AddRange(docBlocks);
            }
            catch { /* unreadable documents are skipped by the derived index */ }
        }
        lock (_gate)
        {
            _fileCache.Clear();
            foreach (var pair in nextCache) _fileCache[pair.Key] = pair.Value;
            _blocks.Clear();
            _blocks.AddRange(fresh);
        }
    }

    public void AddDocument(string path, string title)
    {
        lock (_gate) AddDocumentLocked(path, title);
    }

    private void AddDocumentLocked(string path, string title)
    {
        try
        {
            var node = Json.Parse(File.ReadAllText(path));
            if (node is not JsonObject obj || Json.Get(obj, "blocks") is not JsonArray blocks) return;
            foreach (var value in blocks)
            {
                if (value is not JsonObject block) continue;
                var id = Json.Str(Json.Get(block, "id"));
                var text = Json.Str(Json.Get(block, "text"));
                if (id.Length == 0) continue;
                _blocks.Add(new IndexedBlock { Path = path, Title = title, BlockId = id, Text = text, Tokens = Tokenize(text) });
            }
        }
        catch { /* unreadable documents are skipped by the derived index */ }
    }

    public void UpsertBlock(string path, string title, string blockId, string text)
    {
        lock (_gate)
        {
            _blocks.RemoveAll(b => string.Equals(b.Path, path, StringComparison.OrdinalIgnoreCase) && b.BlockId == blockId);
            _blocks.Add(new IndexedBlock { Path = path, Title = title, BlockId = blockId, Text = text, Tokens = Tokenize(text) });
            _fileCache.Remove(path);
        }
    }

    public void RemoveDocument(string path)
    {
        lock (_gate)
        {
            _blocks.RemoveAll(b => string.Equals(b.Path, path, StringComparison.OrdinalIgnoreCase));
            _fileCache.Remove(path);
        }
    }

    public SearchOutcome Search(string query)
    {
        var outcome = new SearchOutcome();
        var terms = query.Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries);
        if (terms.Length == 0) return outcome;
        IndexedBlock[] snapshot;
        lock (_gate) snapshot = _blocks.ToArray();

        var perDocument = new Dictionary<string, SearchResult>(StringComparer.OrdinalIgnoreCase);
        var docMatchCounts = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        foreach (var block in snapshot)
        {
            var tokens = block.Tokens;
            var allMatched = true;
            foreach (var term in terms)
            {
                var matched = false;
                for (var i = 0; i < tokens.Count; i++)
                {
                    if (tokens[i].Text.StartsWith(term, StringComparison.OrdinalIgnoreCase))
                    {
                        matched = true;
                        break;
                    }
                }
                if (!matched) { allMatched = false; break; }
            }
            if (!allMatched) continue;

            docMatchCounts.TryGetValue(block.Path, out var docCount);
            docMatchCounts[block.Path] = docCount + 1;

            var rank = terms.Length + (block.Text.Contains(terms[0], StringComparison.OrdinalIgnoreCase) ? 1.0 : 0.0);
            if (!perDocument.TryGetValue(block.Path, out var existing) || rank > existing.Rank)
            {
                var ranges = new List<(int Start, int Length)>(terms.Length);
                foreach (var term in terms)
                {
                    for (var i = 0; i < tokens.Count; i++)
                    {
                        if (tokens[i].Text.StartsWith(term, StringComparison.OrdinalIgnoreCase))
                        {
                            ranges.Add((tokens[i].Start, tokens[i].Length));
                            break;
                        }
                    }
                }
                var result = new SearchResult
                {
                    DocumentPath = block.Path,
                    DocumentTitle = block.Title,
                    BlockId = block.BlockId,
                    BlockText = block.Text,
                    MatchCount = ranges.Count,
                    Rank = rank
                };
                result.Ranges.AddRange(ranges);
                result.Snippet = MakeSnippet(block.Text, ranges, result.SnippetRanges);
                perDocument[block.Path] = result;
            }
        }

        foreach (var result in perDocument.Values)
            if (docMatchCounts.TryGetValue(result.DocumentPath, out var count))
                result.DocumentMatchCount = count;

        outcome.Results.AddRange(perDocument.Values.OrderByDescending(r => r.Rank).Take(200));
        outcome.Truncated = perDocument.Count > 200;
        return outcome;
    }

    private static List<(string Text, int Start, int Length)> Tokenize(string text)
    {
        var tokens = new List<(string, int, int)>();
        foreach (Match match in TokenRegex().Matches(text))
            tokens.Add((match.Value, match.Index, match.Length));
        return tokens;
    }

    private static string MakeSnippet(string text, List<(int Start, int Length)> ranges,
        List<(int Start, int Length)> snippetRanges)
    {
        if (ranges.Count == 0) { snippetRanges.Clear(); return text.Length > 160 ? text[..160] + "…" : text; }
        var first = ranges.Min(r => r.Start);
        var last = ranges.Max(r => r.Start + r.Length);
        var from = Math.Max(0, first - 60);
        var to = Math.Min(text.Length, last + 80);
        var snippet = text[from..to];
        var prefix = from > 0 ? "…" : string.Empty;
        var suffix = to < text.Length ? "…" : string.Empty;
        foreach (var range in ranges)
            if (range.Start >= from && range.Start + range.Length <= to)
                snippetRanges.Add((prefix.Length + range.Start - from, range.Length));
        return prefix + snippet + suffix;
    }
}
