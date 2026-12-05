using System.Security.Cryptography;
using System.Text.RegularExpressions;
using System.Xml;
using System.Xml.Linq;
using Templnote.Engine;

namespace Templnote.Core;

/// <summary>Imports an Evernote .enex export: notes become pages, ENML body is
/// converted to Markdown, and en-media attachments are copied to assets/ with
/// their img tags rewritten.</summary>
public static partial class EvernoteImporter
{
    public static VaultImportResult ImportEnex(Stream stream)
    {
        var result = new VaultImportResult();

        var settings = new XmlReaderSettings
        {
            DtdProcessing = DtdProcessing.Ignore,
            XmlResolver = null
        };
        XDocument doc;
        using (var reader = XmlReader.Create(stream, settings))
            doc = XDocument.Load(reader);

        foreach (var note in doc.Descendants("note"))
        {
            var title = note.Element("title")?.Value.Trim();
            if (string.IsNullOrEmpty(title)) title = "Untitled";
            var content = note.Element("content")?.Value ?? string.Empty;

            var assets = new Dictionary<string, byte[]>(StringComparer.Ordinal);
            var byHash = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            var usedNames = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

            foreach (var resource in note.Elements("resource"))
            {
                var dataText = resource.Element("data")?.Value ?? string.Empty;
                byte[] bytes;
                try { bytes = Convert.FromBase64String(dataText); }
                catch { continue; }
                var mime = resource.Element("mime")?.Value ?? string.Empty;
                var fileName = resource.Element("resource-attributes")?.Element("file-name")?.Value;
                if (string.IsNullOrWhiteSpace(fileName))
                    fileName = "attachment-" + Convert.ToHexString(SHA256.HashData(bytes))[..8].ToLowerInvariant() + ExtensionForMime(mime);
                var assetName = NotionImporter.UniqueAssetName(fileName, usedNames);
                var target = "assets/" + assetName;
                assets[target] = bytes;
                var hash = Convert.ToHexString(MD5.HashData(bytes)).ToLowerInvariant();
                byHash[hash] = target;
            }

            var html = EnMediaRegex().Replace(content, match =>
            {
                var hash = match.Groups[1].Value;
                return byHash.TryGetValue(hash, out var target)
                    ? $"<img src=\"{target}\" alt=\"\"/>"
                    : string.Empty;
            });

            var markdown = HtmlToMarkdown.Convert(html);
            result.Pages.Add(new ImportedPage(
                AppPaths.SanitizeFileName(title), title, markdown, assets));
        }

        return result;
    }

    private static string ExtensionForMime(string mime) => mime.ToLowerInvariant() switch
    {
        "image/png" => ".png",
        "image/jpeg" => ".jpg",
        "image/gif" => ".gif",
        "image/webp" => ".webp",
        "image/svg+xml" => ".svg",
        "audio/mpeg" => ".mp3",
        "audio/wav" or "audio/x-wav" => ".wav",
        "application/pdf" => ".pdf",
        _ => ".bin"
    };

    [GeneratedRegex("""<en-media[^>]*hash="([0-9a-fA-F]+)"[^>]*>""", RegexOptions.IgnoreCase)]
    private static partial Regex EnMediaRegex();
}
