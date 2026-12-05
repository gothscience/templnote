namespace Templnote.Engine;

public static class AppPaths
{
    private static readonly HashSet<string> ReservedWindowsNames = new(StringComparer.OrdinalIgnoreCase)
    {
        "CON", "PRN", "AUX", "NUL",
        "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
        "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9"
    };

    public static string ConfigDirectory()
    {
        var env = Environment.GetEnvironmentVariable("TEMPLNOTE_CONFIG_DIR");
        if (!string.IsNullOrWhiteSpace(env) && Path.IsPathRooted(env) &&
            env.IndexOfAny(Path.GetInvalidPathChars()) < 0)
        {
            var full = Path.GetFullPath(env);
            Directory.CreateDirectory(full);
            return full;
        }
        var path = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "Templnote", "Templnote");
        Directory.CreateDirectory(path);
        return path;
    }

    private static string DataDirectory()
        => Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Templnote");

    public static string DocumentsDirectory()
    {
        var path = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.MyDocuments), "Templnote");
        Directory.CreateDirectory(path);
        return path;
    }

    public static string? ResolveVaultPath(string? targetPath)
    {
        if (string.IsNullOrWhiteSpace(targetPath)) return null;
        var root = Path.GetFullPath(DocumentsDirectory()).TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar);
        var rootWithSep = root + Path.DirectorySeparatorChar;
        var resolved = Path.IsPathRooted(targetPath)
            ? Path.GetFullPath(targetPath)
            : Path.GetFullPath(Path.Combine(root, targetPath));
        var inside = resolved.StartsWith(rootWithSep, StringComparison.OrdinalIgnoreCase);
        if (!inside && !string.Equals(resolved, root, StringComparison.OrdinalIgnoreCase))
            return null;
        // Lexical containment is not enough: a junction/symlink inside the vault
        // can point outside it. Refuse to traverse reparse points.
        if (inside && HasReparsePointSegment(root, resolved[rootWithSep.Length..]))
            return null;
        return resolved;
    }

    private static bool HasReparsePointSegment(string root, string relative)
    {
        var current = root;
        foreach (var segment in relative.Split(
                     new[] { Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar },
                     StringSplitOptions.RemoveEmptyEntries))
        {
            current = Path.Combine(current, segment);
            try
            {
                if ((File.GetAttributes(current) & FileAttributes.ReparsePoint) != 0)
                    return true;
            }
            catch (IOException) { /* not created yet */ }
            catch (UnauthorizedAccessException) { return true; /* cannot inspect: fail closed */ }
        }
        return false;
    }

    public static string PluginsDirectory() => Path.Combine(ConfigDirectory(), "plugins");
    public static string PluginSettingsDirectory() => Path.Combine(ConfigDirectory(), "plugin-settings");
    public static string CacheDirectory() => Path.Combine(DataDirectory(), "cache");
    public static string AutosaveDirectory() => Path.Combine(DataDirectory(), "autosave");
    public static string AttachmentsDirectory() => Path.Combine(DataDirectory(), "attachments");
    public static string TrashDirectory() => Path.Combine(DataDirectory(), "trash");

    public static string SanitizeFileName(string name)
    {
        var chars = name.Select(c =>
            c < 32 || "/\\:*?\"<>|".Contains(c) ? ' ' : c).ToArray();
        var text = new string(chars).Trim('.', ' ');
        if (text.Length == 0) text = "Untitled";
        var stem = Path.GetFileNameWithoutExtension(text);
        if (ReservedWindowsNames.Contains(stem)) text = "_" + text;
        return text;
    }

    public static string UniqueDocumentPath(string directory, string baseName)
        => UniquePath(directory, baseName, ".templnote", File.Exists);

    public static string UniqueDocumentPath(string baseName = "Untitled")
        => UniqueDocumentPath(DocumentsDirectory(), baseName);

    public static string UniqueDirectoryPath(string parentDirectory, string baseName)
        => UniquePath(parentDirectory, baseName, string.Empty, Directory.Exists);

    private static string UniquePath(string parentDirectory, string baseName, string extension, Func<string, bool> exists)
    {
        Directory.CreateDirectory(parentDirectory);
        var sanitized = SanitizeFileName(baseName);
        var candidate = Path.Combine(parentDirectory, sanitized + extension);
        var suffix = 2;
        while (exists(candidate))
            candidate = Path.Combine(parentDirectory, sanitized + " " + suffix++ + extension);
        return candidate;
    }
}
