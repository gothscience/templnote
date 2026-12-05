using System.Net;
using System.Text.RegularExpressions;
using Templnote.Engine;

namespace Templnote.Core;

/// <summary>Imports an Obsidian vault folder: .md files keep their relative
/// structure, [[wikilink]] embeds of attachments become Markdown images copied
/// next to each page under assets/.</summary>
public static partial class ObsidianImporter
{
    public static VaultImportResult ImportFolder(string folderPath)
    {
        var result = new VaultImportResult();
        if (!Directory.Exists(folderPath)) return result;

        var allFiles = Directory.EnumerateFiles(folderPath, "*", SearchOption.AllDirectories).ToList();
        var byName = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        foreach (var file in allFiles)
        {
            var name = Path.GetFileName(file);
            if (!byName.ContainsKey(name)) byName[name] = file;
        }

        var usedAssetTargets = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var mdFiles = allFiles
            .Where(f => f.EndsWith(".md", StringComparison.OrdinalIgnoreCase))
            .OrderBy(f => f, StringComparer.OrdinalIgnoreCase);

        foreach (var file in mdFiles)
        {
            var rel = Path.GetRelativePath(folderPath, file).Replace('\\', '/');
            var relNoExt = rel.EndsWith(".md", StringComparison.OrdinalIgnoreCase) ? rel[..^3] : rel;
            var pageDir = NotionImporter.DirectoryOf(relNoExt);
            var assets = new Dictionary<string, byte[]>(StringComparer.Ordinal);
            var markdown = File.ReadAllText(file);

            markdown = EmbedRegex().Replace(markdown, match =>
            {
                var inner = match.Groups[1].Value;
                var parts = inner.Split('|');
                var target = parts[0].Split('#')[0].Trim();
                var alt = parts.Length > 1 ? parts[1] : string.Empty;
                var decoded = WebUtility.UrlDecode(target);
                if (!byName.TryGetValue(Path.GetFileName(decoded), out var source)) return match.Value;
                var assetRel = CopyAsset(source, pageDir, assets, usedAssetTargets);
                return assetRel is null ? match.Value : $"![{alt}]({assetRel})";
            });

            markdown = MdImageRegex().Replace(markdown, match =>
            {
                var src = match.Groups[2].Value;
                if (src.StartsWith("http", StringComparison.OrdinalIgnoreCase)) return match.Value;
                var decoded = WebUtility.UrlDecode(src);
                var resolved = Path.GetFullPath(Path.Combine(Path.GetDirectoryName(file) ?? folderPath, decoded));
                if (!File.Exists(resolved)) return match.Value;
                var assetRel = CopyAsset(resolved, pageDir, assets, usedAssetTargets);
                return assetRel is null ? match.Value : $"![{match.Groups[1].Value}]({assetRel})";
            });

            var titleMatch = H1Regex().Match(markdown);
            var title = titleMatch.Success ? titleMatch.Groups[1].Value.Trim() : Path.GetFileNameWithoutExtension(file);
            result.Pages.Add(new ImportedPage(relNoExt, title, markdown, assets));
        }

        return result;
    }

    private static string? CopyAsset(
        string sourceFullPath, string pageDir,
        Dictionary<string, byte[]> assets, HashSet<string> usedTargets)
    {
        try
        {
            var fileName = Path.GetFileName(sourceFullPath);
            var prefix = pageDir.Length > 0 ? pageDir + "/assets/" : "assets/";
            var target = prefix + fileName;
            if (!usedTargets.Add(target))
            {
                var name = Path.GetFileNameWithoutExtension(fileName);
                var ext = Path.GetExtension(fileName);
                var n = 2;
                do { target = $"{prefix}{name} ({n++}){ext}"; } while (!usedTargets.Add(target));
            }
            assets[target] = File.ReadAllBytes(sourceFullPath);
            // Markdown srcs are relative to the page: asset sits in <pageDir>/assets/.
            var srcRelative = target.StartsWith(pageDir + "/", StringComparison.Ordinal) && pageDir.Length > 0
                ? target[(pageDir.Length + 1)..]
                : target;
            return srcRelative;
        }
        catch { return null; }
    }

    [GeneratedRegex(@"!\[\[([^\]]+)\]\]")]
    private static partial Regex EmbedRegex();

    [GeneratedRegex("""!\[([^\]]*)\]\(([^)]+)\)""")]
    private static partial Regex MdImageRegex();

    [GeneratedRegex(@"^#\s+(.+)$", RegexOptions.Multiline)]
    private static partial Regex H1Regex();
}
