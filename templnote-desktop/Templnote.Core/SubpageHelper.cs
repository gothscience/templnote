using System.Text.Json;
using Templnote.Engine;

namespace Templnote.Core;

public sealed record SubpageInfo(string FullPath, string RelativePath, string Title, string? Icon, string Snippet);

/// <summary>
/// Creates and inspects nested sub-pages stored in a folder named after their
/// parent note (e.g., <c>ParentNote/SubPage.templnote</c>).
/// </summary>
public static class SubpageHelper
{
    public static SubpageInfo CreateSubpage(string? parentDocumentPath, string? title = null, string? icon = null)
    {
        var root = AppPaths.DocumentsDirectory();
        var cleanTitle = SanitizeTitle(string.IsNullOrWhiteSpace(title) ? "Untitled sub-page" : title.Trim());

        string subDir;
        if (!string.IsNullOrWhiteSpace(parentDocumentPath))
        {
            var parentDir = Path.GetDirectoryName(parentDocumentPath) ?? root;
            var parentName = Path.GetFileNameWithoutExtension(parentDocumentPath);
            subDir = Path.Combine(parentDir, string.IsNullOrWhiteSpace(parentName) ? "Subpages" : parentName);
        }
        else
        {
            subDir = Path.Combine(root, "Subpages");
        }

        Directory.CreateDirectory(subDir);

        var candidate = Path.Combine(subDir, cleanTitle + ".templnote");
        var suffix = 2;
        while (File.Exists(candidate))
        {
            candidate = Path.Combine(subDir, $"{cleanTitle} ({suffix}).templnote");
            suffix++;
        }

        var finalTitle = Path.GetFileNameWithoutExtension(candidate);
        var doc = new Document();
        if (!string.IsNullOrWhiteSpace(icon)) doc.SetPageIcon(icon);
        doc.AppendBlock(new Block
        {
            Id = Guid.NewGuid().ToString("N")[..12],
            Type = BlockType.Heading,
            HeadingLevel = 1,
            Text = finalTitle
        });
        doc.AppendBlock(new Block
        {
            Id = Guid.NewGuid().ToString("N")[..12],
            Type = BlockType.Paragraph,
            Text = string.Empty
        });

        var json = doc.ToJson().ToJsonString(new JsonSerializerOptions { WriteIndented = true });
        File.WriteAllText(candidate, json);

        var rel = Path.GetRelativePath(root, candidate).Replace('\\', '/');
        return new SubpageInfo(candidate, rel, finalTitle, icon, string.Empty);
    }

    public static SubpageInfo? ReadSummary(string pathOrRelative)
    {
        if (string.IsNullOrWhiteSpace(pathOrRelative)) return null;
        var root = Path.TrimEndingDirectorySeparator(Path.GetFullPath(AppPaths.DocumentsDirectory()));
        string full;
        if (Path.IsPathRooted(pathOrRelative))
        {
            full = Path.GetFullPath(pathOrRelative);
            if (!full.EndsWith(".templnote", StringComparison.OrdinalIgnoreCase))
                return null;
        }
        else
        {
            full = Path.GetFullPath(Path.Combine(root, pathOrRelative));
            if (!full.StartsWith(root + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase) &&
                !string.Equals(full, root, StringComparison.OrdinalIgnoreCase))
                return null;
        }

        if (!File.Exists(full)) return null;
        try
        {
            var bytes = File.ReadAllBytes(full);
            var doc = new Document();
            if (!doc.FromUtf8Json(bytes, out _, out _, out _)) return null;

            var title = Path.GetFileNameWithoutExtension(full);
            var snippet = string.Empty;
            foreach (var b in doc.Blocks)
            {
                if (string.IsNullOrWhiteSpace(b.Text)) continue;
                if (b.Type == BlockType.Heading && b.HeadingLevel == 1 && snippet.Length == 0)
                {
                    title = b.Text.Trim();
                    continue;
                }
                snippet = b.Text.Trim();
                if (snippet.Length > 90) snippet = snippet[..87] + "...";
                break;
            }
            var rel = Path.GetRelativePath(root, full).Replace('\\', '/');
            return new SubpageInfo(full, rel, title, doc.PageIcon, snippet);
        }
        catch
        {
            return null;
        }
    }

    private static string SanitizeTitle(string raw)
    {
        var invalid = Path.GetInvalidFileNameChars();
        var chars = raw.Select(c => invalid.Contains(c) ? '-' : c).ToArray();
        var result = new string(chars).Trim().TrimEnd('.');
        return string.IsNullOrWhiteSpace(result) ? "Untitled sub-page" : result;
    }
}
