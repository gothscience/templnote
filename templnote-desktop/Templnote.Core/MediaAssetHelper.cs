using System.Net;
using System.Text.RegularExpressions;
using Templnote.Engine;
using Templnote.Plugins;

namespace Templnote.Core;

public sealed record BookmarkMetadata(string Title, string Description, string ImageUrl, string Domain);

/// <summary>
/// Manages vault-local <c>assets/</c> storage for images/files and async URL
/// metadata fetching for web bookmarks and embeds.
/// </summary>
public static partial class MediaAssetHelper
{
    private static readonly HttpClient Http = new(NetworkPolicy.CreateSafeHttpHandler())
    {
        Timeout = TimeSpan.FromSeconds(5),
        MaxResponseContentBufferSize = 2 * 1024 * 1024
    };

    static MediaAssetHelper()
    {
        Http.DefaultRequestHeaders.UserAgent.ParseAdd("Templnote/1.0");
    }

    public static string GetVaultRoot(string? documentPath)
    {
        if (!string.IsNullOrWhiteSpace(documentPath))
        {
            var dir = Path.GetDirectoryName(documentPath);
            if (!string.IsNullOrEmpty(dir)) return dir;
        }
        return AppPaths.DocumentsDirectory();
    }

    public static string? CopyToAssets(string sourceFilePath, string? documentPath)
    {
        if (string.IsNullOrWhiteSpace(sourceFilePath) || !File.Exists(sourceFilePath))
            return null;

        var vaultRoot = GetVaultRoot(documentPath);
        var assetsDir = Path.Combine(vaultRoot, "assets");
        Directory.CreateDirectory(assetsDir);

        var name = Path.GetFileNameWithoutExtension(sourceFilePath);
        var ext = Path.GetExtension(sourceFilePath);
        var safeName = string.Concat(name.Where(c => char.IsLetterOrDigit(c) || c is '-' or '_'));
        if (safeName.Length == 0) safeName = "asset";
        var fileName = $"{safeName}_{Guid.NewGuid():N}"[..Math.Min(safeName.Length + 9, 40)] + ext;
        var destPath = Path.Combine(assetsDir, fileName);
        File.Copy(sourceFilePath, destPath, overwrite: true);
        return $"assets/{fileName}";
    }

    public static string? SaveBytesToAssets(byte[] bytes, string ext, string? documentPath)
    {
        if (bytes.Length == 0) return null;
        var vaultRoot = GetVaultRoot(documentPath);
        var assetsDir = Path.Combine(vaultRoot, "assets");
        Directory.CreateDirectory(assetsDir);

        if (!ext.StartsWith('.')) ext = "." + ext;
        var fileName = $"paste_{Guid.NewGuid().ToString("N")[..8]}{ext}";
        var destPath = Path.Combine(assetsDir, fileName);
        File.WriteAllBytes(destPath, bytes);
        return $"assets/{fileName}";
    }

    public static string ResolveAssetPath(string? source, string? documentPath)
    {
        if (string.IsNullOrWhiteSpace(source)) return string.Empty;
        if (source.StartsWith("http://", StringComparison.OrdinalIgnoreCase) ||
            source.StartsWith("https://", StringComparison.OrdinalIgnoreCase))
            return source;

        var vaultRoot = Path.TrimEndingDirectorySeparator(Path.GetFullPath(GetVaultRoot(documentPath)));
        var docsRoot = Path.TrimEndingDirectorySeparator(Path.GetFullPath(AppPaths.DocumentsDirectory()));
        var attachmentsRoot = Path.TrimEndingDirectorySeparator(Path.GetFullPath(AppPaths.AttachmentsDirectory()));

        var full = Path.GetFullPath(Path.IsPathRooted(source)
            ? source
            : Path.Combine(vaultRoot, source.Replace('/', Path.DirectorySeparatorChar)));

        static bool IsWithin(string candidate, string root) =>
            string.Equals(candidate, root, StringComparison.OrdinalIgnoreCase) ||
            candidate.StartsWith(root + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase);

        if (!IsWithin(full, vaultRoot) && !IsWithin(full, docsRoot) && !IsWithin(full, attachmentsRoot))
            return string.Empty;

        return full;
    }

    public static string FormatFileSize(long bytes)
    {
        if (bytes < 1024) return $"{bytes} B";
        if (bytes < 1024 * 1024) return $"{bytes / 1024.0:0.#} KB";
        if (bytes < 1024L * 1024 * 1024) return $"{bytes / (1024.0 * 1024):0.#} MB";
        return $"{bytes / (1024.0 * 1024 * 1024):0.##} GB";
    }

    public static async Task<BookmarkMetadata> FetchBookmarkMetadataAsync(string url, CancellationToken ct = default)
    {
        if (!Uri.TryCreate(url, UriKind.Absolute, out var uri) ||
            (uri.Scheme != Uri.UriSchemeHttp && uri.Scheme != Uri.UriSchemeHttps) ||
            !NetworkPolicy.IsAllowedFetch(url))
        {
            return new BookmarkMetadata(url, string.Empty, string.Empty, string.Empty);
        }

        var domain = uri.Host;
        try
        {
            using var resp = await Http.GetAsync(uri, HttpCompletionOption.ResponseContentRead, ct);
            if (!resp.IsSuccessStatusCode)
                return new BookmarkMetadata(domain, url, string.Empty, domain);

            var html = await resp.Content.ReadAsStringAsync(ct);
            if (html.Length > 120_000) html = html[..120_000];

            var title = ExtractMeta(html, "og:title") ?? ExtractTitle(html) ?? domain;
            var desc = ExtractMeta(html, "og:description") ?? ExtractMeta(html, "description") ?? string.Empty;
            var img = ExtractMeta(html, "og:image") ?? string.Empty;
            if (!string.IsNullOrEmpty(img) && !img.StartsWith("http", StringComparison.OrdinalIgnoreCase))
            {
                if (Uri.TryCreate(uri, img, out var absImg))
                    img = absImg.AbsoluteUri;
            }
            return new BookmarkMetadata(
                WebUtility.HtmlDecode(title).Trim(),
                WebUtility.HtmlDecode(desc).Trim(),
                img.Trim(),
                domain);
        }
        catch
        {
            return new BookmarkMetadata(domain, url, string.Empty, domain);
        }
    }

    private static string? ExtractTitle(string html)
    {
        var m = TitleRegex().Match(html);
        return m.Success ? m.Groups[1].Value : null;
    }

    private static string? ExtractMeta(string html, string nameOrProp)
    {
        foreach (Match m in MetaTagRegex().Matches(html))
        {
            var tag = m.Value;
            if (!tag.Contains(nameOrProp, StringComparison.OrdinalIgnoreCase)) continue;
            var cm = ContentAttrRegex().Match(tag);
            if (cm.Success) return cm.Groups[1].Value;
        }
        return null;
    }

    [GeneratedRegex(@"<title[^>]*>(.*?)</title>", RegexOptions.IgnoreCase | RegexOptions.Singleline)]
    private static partial Regex TitleRegex();

    [GeneratedRegex(@"<meta\s+[^>]*>", RegexOptions.IgnoreCase | RegexOptions.Singleline)]
    private static partial Regex MetaTagRegex();

    [GeneratedRegex(@"content\s*=\s*[""']([^""']*)[""']", RegexOptions.IgnoreCase)]
    private static partial Regex ContentAttrRegex();
}
