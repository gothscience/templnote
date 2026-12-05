using System.IO.Compression;
using System.Net;
using System.Text;
using System.Text.RegularExpressions;
using Templnote.Engine;

namespace Templnote.Core;

/// <summary>One imported page: vault-relative path (no extension), display title,
/// converted Markdown, and asset files keyed by vault-relative target path.</summary>
public sealed record ImportedPage(
    string RelativePath,
    string Title,
    string Markdown,
    Dictionary<string, byte[]> Assets);

public sealed record CsvGridImport(string Name, string CsvText);

public sealed class VaultImportResult
{
    public List<ImportedPage> Pages { get; } = new();
    public List<CsvGridImport> CsvGrids { get; } = new();
}

/// <summary>Imports a Notion HTML export zip: HTML pages become Markdown pages
/// (internal .html links rewired to [[wiki links]], images copied to assets),
/// and exported database CSVs are returned as grid imports.</summary>
public static partial class NotionImporter
{
    public static VaultImportResult ImportZip(Stream zipStream)
    {
        var result = new VaultImportResult();
        var entries = new Dictionary<string, byte[]>(StringComparer.OrdinalIgnoreCase);
        using (var zip = new ZipArchive(zipStream, ZipArchiveMode.Read, leaveOpen: true))
        {
            foreach (var entry in zip.Entries)
            {
                if (entry.Name.Length == 0) continue;
                using var ms = new MemoryStream();
                using (var entryStream = entry.Open())
                    entryStream.CopyTo(ms);
                entries[entry.FullName.Replace('\\', '/')] = ms.ToArray();
            }
        }

        var titleByFileName = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        foreach (var (path, bytes) in entries)
        {
            if (!path.EndsWith(".html", StringComparison.OrdinalIgnoreCase)) continue;
            var fileName = Path.GetFileName(path);
            titleByFileName[fileName] =
                ExtractTitle(bytes) ?? CleanNotionName(Path.GetFileNameWithoutExtension(fileName));
        }

        foreach (var (path, bytes) in entries)
        {
            if (path.EndsWith(".csv", StringComparison.OrdinalIgnoreCase))
            {
                var name = CleanNotionName(Path.GetFileNameWithoutExtension(path));
                result.CsvGrids.Add(new CsvGridImport(name, Encoding.UTF8.GetString(bytes)));
            }
        }

        foreach (var (path, bytes) in entries)
        {
            if (!path.EndsWith(".html", StringComparison.OrdinalIgnoreCase)) continue;
            var fileName = Path.GetFileName(path);
            var title = titleByFileName.TryGetValue(fileName, out var t) ? t : "Untitled";
            var dir = DirectoryOf(path);
            var assets = new Dictionary<string, byte[]>(StringComparer.Ordinal);
            var usedNames = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

            var html = Encoding.UTF8.GetString(bytes);
            html = ImgSrcRegex().Replace(html, match =>
            {
                var src = match.Groups[1].Value;
                var resolved = ResolveEntryPath(entries, dir, WebUtility.UrlDecode(src));
                if (resolved is null || !entries.TryGetValue(resolved, out var data)) return match.Value;
                var assetName = UniqueAssetName(Path.GetFileName(resolved), usedNames);
                var targetRel = "assets/" + assetName;
                assets[targetRel] = data;
                return match.Value.Replace(src, targetRel, StringComparison.Ordinal);
            });

            var markdown = HtmlToMarkdown.Convert(html);
            markdown = PageLinkRegex().Replace(markdown, match =>
            {
                var target = Path.GetFileName(WebUtility.UrlDecode(match.Groups[2].Value));
                return titleByFileName.TryGetValue(target, out var linkedTitle)
                    ? $"[[{linkedTitle}]]"
                    : match.Value;
            });

            result.Pages.Add(new ImportedPage(
                AppPaths.SanitizeFileName(title), title, markdown, assets));
        }

        return result;
    }

    private static string? ExtractTitle(byte[] bytes)
    {
        var html = Encoding.UTF8.GetString(bytes);
        var match = TitleRegex().Match(html);
        if (!match.Success) return null;
        var title = WebUtility.HtmlDecode(match.Groups[1].Value).Trim();
        return title.Length > 0 ? title : null;
    }

    internal static string CleanNotionName(string name)
    {
        var cleaned = Regex.Replace(name, @"\s[0-9a-f]{32}$", string.Empty, RegexOptions.IgnoreCase);
        cleaned = Regex.Replace(cleaned, @"\s[0-9a-f]{8}-[0-9a-f-]{27,}$", string.Empty, RegexOptions.IgnoreCase);
        return cleaned.Trim();
    }

    internal static string DirectoryOf(string path)
    {
        var idx = path.LastIndexOf('/');
        return idx >= 0 ? path[..idx] : string.Empty;
    }

    internal static string? ResolveEntryPath(Dictionary<string, byte[]> entries, string dir, string src)
    {
        if (string.IsNullOrWhiteSpace(src) || src.StartsWith("http", StringComparison.OrdinalIgnoreCase)) return null;
        var clean = src.Split('#')[0].TrimStart('/');
        var candidates = new[] { clean, (dir.Length > 0 ? dir + "/" + clean : clean) };
        foreach (var candidate in candidates)
        {
            var normalized = NormalizePath(candidate);
            if (entries.ContainsKey(normalized)) return normalized;
        }
        var baseName = Path.GetFileName(clean);
        foreach (var key in entries.Keys)
        {
            if (string.Equals(Path.GetFileName(key), baseName, StringComparison.OrdinalIgnoreCase))
                return key;
        }
        return null;
    }

    private static string NormalizePath(string path)
    {
        var parts = new List<string>();
        foreach (var segment in path.Replace('\\', '/').Split('/', StringSplitOptions.RemoveEmptyEntries))
        {
            if (segment == ".") continue;
            if (segment == "..")
            {
                if (parts.Count > 0) parts.RemoveAt(parts.Count - 1);
                continue;
            }
            parts.Add(segment);
        }
        return string.Join("/", parts);
    }

    internal static string UniqueAssetName(string fileName, HashSet<string> used)
    {
        var clean = AppPaths.SanitizeFileName(fileName);
        if (used.Add(clean)) return clean;
        var name = Path.GetFileNameWithoutExtension(clean);
        var ext = Path.GetExtension(clean);
        for (var n = 2; ; ++n)
        {
            var candidate = $"{name} ({n}){ext}";
            if (used.Add(candidate)) return candidate;
        }
    }

    [GeneratedRegex(@"<title>([^<]+)</title>", RegexOptions.IgnoreCase)]
    private static partial Regex TitleRegex();

    [GeneratedRegex("<img[^>]+src=\"([^\"]+)\"", RegexOptions.IgnoreCase)]
    private static partial Regex ImgSrcRegex();

    [GeneratedRegex(@"\[([^\]]*)\]\(([^)]+?\.html)(#[^)]*)?\)")]
    private static partial Regex PageLinkRegex();
}
