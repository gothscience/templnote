using System.Security.Cryptography;
using System.Text;
using System.Text.Json.Nodes;
using Templnote.Engine;
using Templnote.Store;

namespace Templnote.Core;

public sealed class SearchResult
{
    public IndexedItemKind Kind { get; set; } = IndexedItemKind.Note;
    public string DocumentPath { get; set; } = string.Empty;
    public string RelativePath { get; set; } = string.Empty;
    public string DocumentTitle { get; set; } = string.Empty;
    public string Extension { get; set; } = string.Empty;
    public long SizeBytes { get; set; }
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

/// <summary>
/// Tier 1 hybrid search engine:
/// - In-memory hot metadata list for sub-millisecond filename/folder matching (1-2+ chars)
/// - SQLite WAL + FTS5 trigram index for O(k) arbitrary character search across all text (3+ chars)
/// - Optional FileSystemWatcher with debounced background incremental sync
/// </summary>
public sealed class SearchIndex : IDisposable
{
    private const long MaxTextFileBytes = 2 * 1024 * 1024; // 2 MB cap per plain-text file

    private static readonly HashSet<string> TextExtensions = new(StringComparer.OrdinalIgnoreCase)
    {
        ".md", ".txt", ".srt", ".vtt", ".json", ".csv", ".tsv", ".log",
        ".yaml", ".yml", ".xml", ".html", ".htm", ".css", ".js", ".ts",
        ".cs", ".py", ".fountain", ".tex", ".bib", ".ini", ".toml"
    };

    private static readonly HashSet<string> MediaExtensions = new(StringComparer.OrdinalIgnoreCase)
    {
        ".mp4", ".mov", ".mkv", ".avi", ".webm", ".m4v",
        ".mp3", ".wav", ".flac", ".aac", ".ogg", ".m4a",
        ".png", ".jpg", ".jpeg", ".webp", ".gif", ".svg", ".bmp", ".tiff",
        ".pdf"
    };

    private readonly object _gate = new();
    private readonly SearchDatabase _db;
    private readonly List<IndexedItemMeta> _hotItems = new();
    private readonly Dictionary<string, IndexedItemMeta> _itemCache = new(StringComparer.OrdinalIgnoreCase);
    private int _blockCount;

    private readonly FileSystemWatcher? _watcher;
    private readonly object _debounceGate = new();
    private CancellationTokenSource? _debounceCts;
    private bool _disposed;

    public string DocumentsRoot { get; }
    public string DatabasePath => _db.DbPath;
    public SearchDatabase Database => _db;

    public SearchIndex(string documentsRoot, string? dbPath = null, bool enableWatcher = false)
    {
        DocumentsRoot = Path.GetFullPath(documentsRoot);
        var resolvedDbPath = dbPath ?? DefaultDbPath(DocumentsRoot);
        _db = new SearchDatabase(resolvedDbPath);

        // Warm in-memory hot metadata from existing SQLite index immediately
        RefreshHotCacheFromDb();

        if (enableWatcher && Directory.Exists(DocumentsRoot))
        {
            _watcher = new FileSystemWatcher(DocumentsRoot)
            {
                IncludeSubdirectories = true,
                InternalBufferSize = 64 * 1024,
                NotifyFilter = NotifyFilters.FileName | NotifyFilters.DirectoryName |
                               NotifyFilters.LastWrite | NotifyFilters.Size
            };
            _watcher.Created += OnFsEvent;
            _watcher.Changed += OnFsEvent;
            _watcher.Deleted += OnFsEvent;
            _watcher.Renamed += OnFsRenamed;
            _watcher.Error += (_, _) => ScheduleSync();
            _watcher.EnableRaisingEvents = true;
        }
    }

    public int Count
    {
        get { lock (_gate) return _blockCount; }
    }

    public int ItemCount
    {
        get { lock (_gate) return _hotItems.Count; }
    }

    private readonly object _syncGate = new();

    public void SyncIncremental()
    {
        if (_disposed || !Directory.Exists(DocumentsRoot)) return;

        lock (_syncGate)
        {
        Dictionary<string, IndexedItemMeta> cacheCopy;
        lock (_gate) cacheCopy = new Dictionary<string, IndexedItemMeta>(_itemCache, StringComparer.OrdinalIgnoreCase);

        var seenPaths = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var upserts = new List<(IndexedItemMeta Meta, IReadOnlyList<(string BlockId, string Body)> Blocks)>();
        var dirs = EnumerateSafeDirectories(DocumentsRoot).ToList();

        // 1. Enumerate folders
        foreach (var dir in dirs)
        {
            seenPaths.Add(dir);
            try
            {
                var info = new DirectoryInfo(dir);
                var ticks = info.LastWriteTimeUtc.Ticks;
                if (cacheCopy.TryGetValue(dir, out var cached) &&
                    cached.Kind == IndexedItemKind.Folder &&
                    cached.MtimeTicks == ticks)
                {
                    continue;
                }

                var rel = Path.GetRelativePath(DocumentsRoot, dir);
                var parent = Path.GetDirectoryName(rel) ?? string.Empty;
                var meta = new IndexedItemMeta(0, IndexedItemKind.Folder, dir, rel, info.Name, parent, string.Empty, 0, ticks);
                upserts.Add((meta, Array.Empty<(string, string)>()));
            }
            catch { /* skip inaccessible directory */ }
        }

        // 2. Enumerate files (.templnote, text, media, other)
        foreach (var file in EnumerateSafeFiles(DocumentsRoot, dirs))
        {
            seenPaths.Add(file);
            try
            {
                var info = new FileInfo(file);
                var ticks = info.LastWriteTimeUtc.Ticks;
                var size = info.Length;
                var kind = ClassifyFile(info.Extension);

                if (cacheCopy.TryGetValue(file, out var cached) &&
                    cached.Kind == kind &&
                    cached.MtimeTicks == ticks &&
                    cached.SizeBytes == size)
                {
                    continue;
                }

                var rel = Path.GetRelativePath(DocumentsRoot, file);
                var parent = Path.GetDirectoryName(rel) ?? string.Empty;
                var name = kind == IndexedItemKind.Note
                    ? Path.GetFileNameWithoutExtension(file)
                    : info.Name;
                var meta = new IndexedItemMeta(0, kind, file, rel, name, parent, info.Extension, size, ticks);
                var blocks = ExtractBlocks(file, kind, size);
                upserts.Add((meta, blocks));
            }
            catch { /* skip unreadable file */ }
        }

        // 3. Detect deletions
        var deletes = new List<string>();
        foreach (var oldPath in cacheCopy.Keys)
        {
            if (!seenPaths.Contains(oldPath))
                deletes.Add(oldPath);
        }

        // 4. Commit to SQLite WAL
        var oldBlockCounts = deletes.Concat(upserts.Select(x => x.Meta.Path))
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .ToDictionary(path => path, path => _db.GetBlockCountForPath(path), StringComparer.OrdinalIgnoreCase);
        if (upserts.Count > 0 || deletes.Count > 0)
        {
            _db.ApplyBatch(upserts, deletes);
            UpdateHotCache(upserts.Select(x => x.Meta), deletes, oldBlockCounts);
        }
        }
    }

    private IndexedItemMeta BuildNoteMeta(string path, string title)
    {
        var full = Path.GetFullPath(path);
        var rel = SafeRelativePath(full);
        var parent = Path.GetDirectoryName(rel) ?? string.Empty;
        var info = new FileInfo(full);
        var exists = info.Exists;
        return new IndexedItemMeta(
            0,
            IndexedItemKind.Note,
            full,
            rel,
            title,
            parent,
            info.Extension,
            exists ? info.Length : 0,
            exists ? info.LastWriteTimeUtc.Ticks : DateTime.UtcNow.Ticks);
    }

    public void UpsertBlock(string path, string title, string blockId, string text)
    {
        if (_disposed) return;
        lock (_syncGate)
        {
            var meta = BuildNoteMeta(path, title);
            _db.UpsertSingleBlock(meta, blockId, text);
            bool existed;
            lock (_gate)
            {
                existed = _itemCache.ContainsKey(meta.Path);
                if (existed)
                {
                    _itemCache[meta.Path] = meta;
                    for (int i = 0; i < _hotItems.Count; i++)
                    {
                        if (string.Equals(_hotItems[i].Path, meta.Path, StringComparison.OrdinalIgnoreCase))
                        {
                            _hotItems[i] = meta;
                            break;
                        }
                    }
                }
            }
            if (!existed)
                UpdateHotCache(new[] { meta }, Array.Empty<string>());
        }
    }

    public void UpsertDocumentBlocks(string path, string title, IReadOnlyList<(string Id, string Text)> blocks)
    {
        if (_disposed) return;
        lock (_syncGate)
        {
            var meta = BuildNoteMeta(path, title);
            var oldCounts = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase)
            {
                [meta.Path] = _db.GetBlockCountForPath(meta.Path)
            };
            _db.ApplyBatch(new[] { (meta, blocks) }, Array.Empty<string>());
            UpdateHotCache(new[] { meta }, Array.Empty<string>(), oldCounts);
        }
    }

    public void RemoveDocument(string path)
    {
        if (_disposed) return;
        lock (_syncGate)
        {
            var full = Path.GetFullPath(path);
            var oldCounts = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase)
            {
                [full] = _db.GetBlockCountForPath(full)
            };
            _db.RemoveByPath(full);
            UpdateHotCache(Array.Empty<IndexedItemMeta>(), new[] { full }, oldCounts);
        }
    }

    public SearchOutcome Search(string query)
    {
        var outcome = new SearchOutcome();
        var terms = query.Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries);
        if (terms.Length == 0 || _disposed) return outcome;

        IndexedItemMeta[] hotSnapshot;
        lock (_gate) hotSnapshot = _hotItems.ToArray();

        var perDocument = new Dictionary<string, SearchResult>(StringComparer.OrdinalIgnoreCase);
        var docMatchCounts = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);

        // 1. Always search in-memory hot metadata (filenames, folder names, relative paths) in < 1 ms
        foreach (var item in hotSnapshot)
        {
            if (!MatchesAllTerms(item.Name, item.RelativePath, terms)) continue;

            docMatchCounts.TryGetValue(item.Path, out var cnt);
            docMatchCounts[item.Path] = cnt + 1;

            var rank = ScoreMetadataMatch(item, terms);
            var ranges = FindRanges(item.Name, terms);
            var result = new SearchResult
            {
                Kind = item.Kind,
                DocumentPath = item.Path,
                RelativePath = item.RelativePath,
                DocumentTitle = item.Name,
                Extension = item.Extension,
                SizeBytes = item.SizeBytes,
                BlockId = string.Empty,
                BlockText = item.RelativePath,
                Snippet = item.RelativePath,
                MatchCount = Math.Max(1, ranges.Count),
                Rank = rank
            };
            result.Ranges.AddRange(ranges);
            result.SnippetRanges.AddRange(FindRanges(item.RelativePath, terms));
            perDocument[item.Path] = result;
        }

        // 2. For 3+ char terms, query SQLite FTS5 trigram across all block/text content
        var trigramTerms = terms.Where(t => t.Length >= 3).ToArray();
        if (trigramTerms.Length > 0)
        {
            var hits = _db.QueryTrigram(trigramTerms, limit: 250);
            foreach (var hit in hits)
            {
                if (!MatchesAllTerms(hit.Body, hit.Title, terms)) continue;

                docMatchCounts.TryGetValue(hit.Path, out var cnt);
                docMatchCounts[hit.Path] = cnt + 1;

                var ranges = FindRanges(hit.Body, terms);
                var rank = 10.0 + terms.Length + (hit.Body.Contains(terms[0], StringComparison.OrdinalIgnoreCase) ? 1.0 : 0.0);

                if (!perDocument.TryGetValue(hit.Path, out var existing))
                {
                    var kind = SearchDatabase.ParseKind(hit.Kind);
                    var rel = SafeRelativePath(hit.Path);
                    var result = new SearchResult
                    {
                        Kind = kind,
                        DocumentPath = hit.Path,
                        RelativePath = rel,
                        DocumentTitle = hit.Title,
                        Extension = Path.GetExtension(hit.Path),
                        BlockId = hit.BlockId,
                        BlockText = hit.Body,
                        MatchCount = ranges.Count,
                        Rank = rank
                    };
                    result.Ranges.AddRange(ranges);
                    result.Snippet = MakeSnippet(hit.Body, ranges, result.SnippetRanges);
                    perDocument[hit.Path] = result;
                }
                else if (existing.BlockId.Length == 0 || rank > existing.Rank)
                {
                    existing.BlockId = hit.BlockId;
                    existing.BlockText = hit.Body;
                    existing.MatchCount = ranges.Count;
                    existing.Ranges.Clear();
                    existing.Ranges.AddRange(ranges);
                    existing.SnippetRanges.Clear();
                    existing.Snippet = MakeSnippet(hit.Body, ranges, existing.SnippetRanges);
                    if (rank > existing.Rank) existing.Rank = rank;
                }
            }
        }

        foreach (var result in perDocument.Values)
        {
            if (docMatchCounts.TryGetValue(result.DocumentPath, out var count))
                result.DocumentMatchCount = count;
        }

        outcome.Results.AddRange(perDocument.Values.OrderByDescending(r => r.Rank).Take(200));
        outcome.Truncated = perDocument.Count > 200;
        return outcome;
    }

    private void RefreshHotCacheFromDb()
    {
        var refreshed = _db.LoadAllItems();
        var count = _db.GetBlockCount();
        lock (_gate)
        {
            _itemCache.Clear();
            _hotItems.Clear();
            foreach (var pair in refreshed)
            {
                _itemCache[pair.Key] = pair.Value;
                _hotItems.Add(pair.Value);
            }
            _blockCount = count;
        }
    }

    private void UpdateHotCache(IEnumerable<IndexedItemMeta> upserts, IEnumerable<string> deletes,
        IReadOnlyDictionary<string, int>? previousBlockCounts = null)
    {
        var removed = new HashSet<string>(deletes, StringComparer.OrdinalIgnoreCase);
        var updated = upserts.ToDictionary(x => x.Path, StringComparer.OrdinalIgnoreCase);
        lock (_gate)
        {
            if (removed.Count > 0)
            {
                foreach (var path in removed)
                {
                    if (_itemCache.TryGetValue(path, out var old) && old.Kind == IndexedItemKind.Note &&
                        previousBlockCounts?.TryGetValue(path, out var oldCount) == true)
                        _blockCount = Math.Max(0, _blockCount - oldCount);
                }
                _hotItems.RemoveAll(x => removed.Contains(x.Path));
                foreach (var path in removed) _itemCache.Remove(path);
            }
            foreach (var (path, meta) in updated)
            {
                var oldCount = _itemCache.TryGetValue(path, out var old) && old.Kind == IndexedItemKind.Note &&
                               previousBlockCounts?.TryGetValue(path, out var count) == true ? count : 0;
                if (oldCount > 0)
                    _blockCount = Math.Max(0, _blockCount - oldCount);
                _itemCache[path] = meta;
                var index = _hotItems.FindIndex(x => string.Equals(x.Path, path, StringComparison.OrdinalIgnoreCase));
                if (index >= 0) _hotItems[index] = meta;
                else _hotItems.Add(meta);
                if (meta.Kind == IndexedItemKind.Note)
                    _blockCount += _db.GetBlockCountForPath(path);
            }
        }
    }

    private void OnFsEvent(object sender, FileSystemEventArgs e) => ScheduleSync();
    private void OnFsRenamed(object sender, RenamedEventArgs e) => ScheduleSync();

    private void ScheduleSync()
    {
        if (_disposed) return;
        CancellationToken token;
        lock (_debounceGate)
        {
            _debounceCts?.Cancel();
            _debounceCts?.Dispose();
            _debounceCts = new CancellationTokenSource();
            token = _debounceCts.Token;
        }

        _ = Task.Run(async () =>
        {
            try
            {
                await Task.Delay(150, token);
                if (!token.IsCancellationRequested && !_disposed)
                    SyncIncremental();
            }
            catch (OperationCanceledException) { }
            catch { /* background watcher errors must not crash the app */ }
        }, token);
    }

    private static IndexedItemKind ClassifyFile(string ext)
    {
        if (ext.Equals(".templnote", StringComparison.OrdinalIgnoreCase)) return IndexedItemKind.Note;
        if (TextExtensions.Contains(ext)) return IndexedItemKind.Text;
        if (MediaExtensions.Contains(ext)) return IndexedItemKind.Media;
        return IndexedItemKind.Other;
    }

    private static IReadOnlyList<(string BlockId, string Body)> ExtractBlocks(string path, IndexedItemKind kind, long sizeBytes)
    {
        if (kind == IndexedItemKind.Note)
        {
            if (sizeBytes > 16 * 1024 * 1024)
                return Array.Empty<(string, string)>();
            var node = Json.Parse(File.ReadAllText(path));
            if (node is not JsonObject obj || Json.Get(obj, "blocks") is not JsonArray blocks)
                return Array.Empty<(string, string)>();

            var list = new List<(string, string)>(blocks.Count);
            foreach (var value in blocks)
            {
                if (value is not JsonObject block) continue;
                var id = Json.Str(Json.Get(block, "id"));
                var text = Json.Str(Json.Get(block, "text"));
                if (id.Length == 0) continue;
                list.Add((id, text));
            }

            // Grid rows keep their cell values in page properties, not blocks.
            // Index them too so global search can find cell text.
            if (Json.Get(obj, "properties") is JsonObject properties)
            {
                foreach (var kv in properties)
                {
                    if (string.IsNullOrWhiteSpace(kv.Key) || kv.Value is null) continue;
                    var text = kv.Value is JsonArray arr
                        ? string.Join(" ", arr.Select(Json.Str).Where(s => s.Length > 0))
                        : Json.Str(kv.Value);
                    if (text.Length == 0) continue;
                    list.Add(("prop:" + kv.Key, text));
                }
            }

            return list;
        }

        if (kind == IndexedItemKind.Text && sizeBytes <= MaxTextFileBytes)
        {
            var list = new List<(string, string)>();
            var lineNum = 0;
            foreach (var line in File.ReadLines(path))
            {
                lineNum++;
                if (string.IsNullOrWhiteSpace(line)) continue;
                list.Add(($"L{lineNum}", line));
            }
            return list;
        }

        return Array.Empty<(string, string)>();
    }

    private static IEnumerable<string> EnumerateSafeDirectories(string root)
    {
        var stack = new Stack<string>();
        stack.Push(root);
        while (stack.Count > 0)
        {
            var current = stack.Pop();
            IEnumerable<string> subdirs;
            try { subdirs = Directory.EnumerateDirectories(current); }
            catch { continue; }

            foreach (var dir in subdirs)
            {
                var name = Path.GetFileName(dir);
                if (name.StartsWith('.') || name.Equals("node_modules", StringComparison.OrdinalIgnoreCase))
                    continue;
                // Junctions/symlinks can point back up the tree (or outside the
                // vault); following them makes enumeration unbounded.
                try
                {
                    if ((File.GetAttributes(dir) & FileAttributes.ReparsePoint) != 0) continue;
                }
                catch { continue; }
                yield return dir;
                stack.Push(dir);
            }
        }
    }

    private static IEnumerable<string> EnumerateSafeFiles(string root, IEnumerable<string> subdirs)
    {
        IEnumerable<string> rootFiles;
        try { rootFiles = Directory.EnumerateFiles(root, "*", SearchOption.TopDirectoryOnly); }
        catch { rootFiles = Array.Empty<string>(); }

        foreach (var file in rootFiles)
        {
            if (!Path.GetFileName(file).StartsWith('.'))
                yield return file;
        }

        foreach (var dir in subdirs)
        {
            IEnumerable<string> files;
            try { files = Directory.EnumerateFiles(dir, "*", SearchOption.TopDirectoryOnly); }
            catch { continue; }

            foreach (var file in files)
            {
                if (!Path.GetFileName(file).StartsWith('.'))
                    yield return file;
            }
        }
    }

    private string SafeRelativePath(string fullPath)
    {
        try { return Path.GetRelativePath(DocumentsRoot, fullPath); }
        catch { return fullPath; }
    }

    private static bool MatchesAllTerms(string primary, string secondary, string[] terms)
    {
        var pSpan = primary.AsSpan();
        var sSpan = secondary.AsSpan();
        foreach (var term in terms)
        {
            var tSpan = term.AsSpan();
            if (pSpan.IndexOf(tSpan, StringComparison.OrdinalIgnoreCase) < 0 &&
                sSpan.IndexOf(tSpan, StringComparison.OrdinalIgnoreCase) < 0)
            {
                return false;
            }
        }
        return true;
    }

    private static double ScoreMetadataMatch(IndexedItemMeta item, string[] terms)
    {
        var first = terms[0];
        double score = 40.0;
        if (item.Name.Equals(first, StringComparison.OrdinalIgnoreCase))
            score = 100.0;
        else if (item.Name.StartsWith(first, StringComparison.OrdinalIgnoreCase))
            score = 80.0;
        else if (item.Name.Contains(first, StringComparison.OrdinalIgnoreCase))
            score = 60.0;

        if (item.Kind == IndexedItemKind.Note) score += 2.0;
        else if (item.Kind == IndexedItemKind.Folder) score += 1.0;

        return score + terms.Length * 0.5;
    }

    private static List<(int Start, int Length)> FindRanges(string text, string[] terms)
    {
        var ranges = new List<(int Start, int Length)>(terms.Length);
        var span = text.AsSpan();
        foreach (var term in terms)
        {
            if (term.Length == 0) continue;
            var tSpan = term.AsSpan();
            var pos = 0;
            var hits = 0;
            while (pos < span.Length && hits < 16)
            {
                var idx = span[pos..].IndexOf(tSpan, StringComparison.OrdinalIgnoreCase);
                if (idx < 0) break;
                var abs = pos + idx;
                ranges.Add((abs, term.Length));
                pos = abs + term.Length;
                hits++;
            }
        }
        return ranges;
    }

    private static string MakeSnippet(string text, List<(int Start, int Length)> ranges,
        List<(int Start, int Length)> snippetRanges)
    {
        if (ranges.Count == 0) { snippetRanges.Clear(); return text.Length > 160 ? TextUtil.Truncate(text, 160) + "…" : text; }
        var first = ranges.Min(r => r.Start);
        var last = ranges.Max(r => r.Start + r.Length);
        var from = TextUtil.SnapToCodePointBoundary(text, Math.Max(0, first - 60));
        var to = TextUtil.SnapToCodePointBoundary(text, Math.Min(text.Length, last + 80));
        var snippet = text[from..to];
        var prefix = from > 0 ? "…" : string.Empty;
        var suffix = to < text.Length ? "…" : string.Empty;
        foreach (var range in ranges)
            if (range.Start >= from && range.Start + range.Length <= to)
                snippetRanges.Add((prefix.Length + range.Start - from, range.Length));
        return prefix + snippet + suffix;
    }

    private static string DefaultDbPath(string documentsRoot)
    {
        var bytes = SHA256.HashData(Encoding.UTF8.GetBytes(documentsRoot.ToLowerInvariant()));
        var hash = Convert.ToHexString(bytes)[..16].ToLowerInvariant();
        return Path.Combine(AppPaths.CacheDirectory(), "index", $"{hash}.db");
    }

    public void Dispose()
    {
        lock (_syncGate)
        {
            if (_disposed) return;
            _disposed = true;
            lock (_debounceGate)
            {
                _debounceCts?.Cancel();
                _debounceCts?.Dispose();
                _debounceCts = null;
            }
            _watcher?.Dispose();
            _db.Dispose();
        }
    }
}
