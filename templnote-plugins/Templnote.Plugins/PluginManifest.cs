using System.Text.Json.Nodes;
using Templnote.Engine;

namespace Templnote.Plugins;

public static class PluginManifestParser
{
    public static PluginManifest? FromFile(string path, out string error)
    {
        error = string.Empty;
        try
        {
            var text = File.ReadAllText(path);
            var node = Json.Parse(text);
            if (node is not JsonObject obj)
            {
                error = $"JSON error in '{path}': invalid JSON";
                return null;
            }
            var dir = Path.GetDirectoryName(Path.GetFullPath(path)) ?? string.Empty;
            var manifest = FromJson(obj, dir);
            if (!manifest.IsValid)
            {
                error = manifest.Id.Length == 0
                    ? "Plugin manifest is missing 'id'."
                    : $"Plugin ID '{manifest.Id}' contains invalid characters.";
            }
            return manifest;
        }
        catch (Exception ex)
        {
            error = $"Failed to open '{path}': {ex.Message}";
            return null;
        }
    }

    public static PluginManifest FromJson(JsonObject json, string pluginDir)
    {
        var manifest = new PluginManifest { Raw = (JsonObject)json.DeepClone(), Directory = pluginDir };
        var id = Json.Str(Json.Get(json, "id")).Trim();
        manifest.Id = id;
        manifest.Name = Json.Str(Json.Get(json, "name")).Trim();
        if (manifest.Name.Length == 0) manifest.Name = id;
        manifest.Version = Json.Str(Json.Get(json, "version"));
        if (manifest.Version.Length == 0) manifest.Version = "1.0.0";
        manifest.Description = Json.Str(Json.Get(json, "description"));
        manifest.Author = Json.Str(Json.Get(json, "author"));
        manifest.Bundled = Json.Bool(Json.Get(json, "bundled"));
        manifest.AgentCreated = Json.Bool(Json.Get(json, "agentCreated"));

        if (Json.Get(json, "dependencies") is JsonArray deps)
            foreach (var dep in deps)
            {
                var value = Json.Str(dep).Trim();
                if (value.Length > 0) manifest.Dependencies.Add(value);
            }

        var capabilities = Json.Get(json, "capabilities") as JsonObject;
        var theme = Json.Get(capabilities, "theme") as JsonObject;
        if (theme is not null)
        {
            manifest.HasTheme = true;
            manifest.Theme.SchemeKey = Json.Str(Json.Get(theme, "schemeKey"));
            if (manifest.Theme.SchemeKey.Length == 0) manifest.Theme.SchemeKey = id;
            manifest.Theme.Name = Json.Get(theme, "name") as JsonObject ?? new JsonObject();
            manifest.Theme.DarkPalette = Palette(Json.Get(theme, "dark"));
            manifest.Theme.LightPalette = Palette(Json.Get(theme, "light"));
        }

        if (Json.Get(capabilities, "decorations") is JsonArray decorations)
        {
            foreach (var value in decorations)
            {
                if (value is not JsonObject decoration) continue;
                var slot = Json.Str(Json.Get(decoration, "slot"));
                var component = Json.Str(Json.Get(decoration, "component"));
                if (slot.Length == 0 || component.Length == 0) continue;
                var resolved = SafeComponentPath(pluginDir, component);
                if (resolved.Length == 0) continue;
                manifest.Decorations.Add(new PluginDecorationDef
                {
                    Slot = slot,
                    Component = component,
                    ComponentPath = resolved,
                    ZOrder = Json.Int(Json.Get(decoration, "zOrder"))
                });
            }
        }

        var settings = Json.Get(json, "settings") as JsonObject;
        manifest.SettingsComponent = Json.Str(Json.Get(settings, "component"));
        if (manifest.SettingsComponent.Length > 0)
            manifest.SettingsComponentPath = SafeComponentPath(pluginDir, manifest.SettingsComponent);
        manifest.SettingsDefaults = Json.ToVariantMap(Json.Get(settings, "defaults"));

        if (Json.Get(settings, "fields") is JsonArray fields)
            foreach (var value in fields)
            {
                if (value is not JsonObject field) continue;
                var fieldType = Json.Str(Json.Get(field, "type"));
                if (fieldType.Length == 0) fieldType = "string";
                var def = new PluginFieldDef
                {
                    Key = Json.Str(Json.Get(field, "key")),
                    Type = fieldType,
                    Label = Json.Str(Json.Get(field, "label")),
                    Description = Json.Str(Json.Get(field, "description")),
                    From = Json.Double(Json.Get(field, "from")),
                    To = Json.Double(Json.Get(field, "to"), 100),
                    Step = Json.Double(Json.Get(field, "step"), 1),
                    Decimals = Json.Int(Json.Get(field, "decimals"))
                };
                if (def.Label.Length == 0) def.Label = def.Key;
                if (Json.Get(field, "options") is JsonArray options)
                    foreach (var option in options) def.Options.Add(Json.Str(option));
                manifest.Fields.Add(def);
            }

        if (Json.Get(json, "permissions") is JsonArray permissions)
            foreach (var value in permissions)
            {
                var permission = Json.Str(value);
                // Only permissions the host actually gates are permitted.
                if (permission == "network") manifest.Permissions.Add(permission);
            }

        manifest.Icon = Json.Str(Json.Get(json, "icon"));
        if (manifest.Icon.Length > 0) manifest.IconPath = SafeComponentPath(pluginDir, manifest.Icon);

        manifest.Category = Json.Str(Json.Get(json, "category")).Trim();
        if (manifest.Category.Length == 0)
            manifest.Category = manifest.HasTheme ? "theme"
                : manifest.Decorations.Count > 0 ? "decoration" : "general";
        return manifest;
    }

    private static Dictionary<string, string> Palette(JsonNode? node)
    {
        var result = new Dictionary<string, string>(StringComparer.Ordinal);
        if (node is not JsonObject obj) return result;
        foreach (var pair in obj)
        {
            var value = pair.Value as JsonValue;
            if (value is not null && value.TryGetValue<string>(out var s)) result[pair.Key] = s;
        }
        return result;
    }

    /// <summary>
    /// Mirrors safeComponentUrl(): qrc/app resources are accepted; local paths
    /// must remain inside the plugin directory both lexically and canonically.
    /// </summary>
    public static string SafeComponentPath(string pluginDir, string path)
    {
        if (path.Length == 0) return string.Empty;
        if (path.StartsWith("qrc:", StringComparison.Ordinal) || path.StartsWith(":", StringComparison.Ordinal))
            return path;

        if (string.IsNullOrEmpty(pluginDir)) return string.Empty;
        var basePath = Path.GetFullPath(pluginDir);
        var resolved = Path.GetFullPath(Path.IsPathRooted(path) ? path : Path.Combine(basePath, path));
        var relative = Path.GetRelativePath(basePath, resolved);
        if (relative == ".." || relative.StartsWith(".." + Path.DirectorySeparatorChar, StringComparison.Ordinal) ||
            Path.IsPathRooted(relative)) return string.Empty;

        try
        {
            var canonicalBase = Path.TrimEndingDirectorySeparator(Path.GetFullPath(basePath));
            var baseDirInfo = new DirectoryInfo(canonicalBase);
            if (baseDirInfo.Exists && (baseDirInfo.Attributes.HasFlag(FileAttributes.ReparsePoint) || baseDirInfo.LinkTarget is not null))
                return string.Empty;

            // Walk intermediate directories from basePath to resolved to block symlink/junction traversal.
            var cursor = Path.GetDirectoryName(resolved);
            while (!string.IsNullOrEmpty(cursor) &&
                   !string.Equals(cursor, canonicalBase, StringComparison.OrdinalIgnoreCase) &&
                   cursor.StartsWith(canonicalBase + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase))
            {
                var dirInfo = new DirectoryInfo(cursor);
                if (dirInfo.Exists && (dirInfo.Attributes.HasFlag(FileAttributes.ReparsePoint) || dirInfo.LinkTarget is not null))
                    return string.Empty;
                cursor = Path.GetDirectoryName(cursor);
            }

            var fileInfo = new FileInfo(resolved);
            if (fileInfo.Exists)
            {
                if (fileInfo.Attributes.HasFlag(FileAttributes.ReparsePoint) || fileInfo.LinkTarget is not null)
                {
                    var linkTarget = fileInfo.ResolveLinkTarget(true)?.FullName ?? string.Empty;
                    if (linkTarget.Length == 0 || (!linkTarget.Equals(canonicalBase, StringComparison.OrdinalIgnoreCase) &&
                        !linkTarget.StartsWith(canonicalBase + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase)))
                        return string.Empty;
                }
                var canonicalResolved = fileInfo.FullName;
                if (canonicalResolved != canonicalBase &&
                    !canonicalResolved.StartsWith(canonicalBase + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase))
                    return string.Empty;
            }
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or System.Security.SecurityException)
        {
            return string.Empty;
        }
        return resolved;
    }

    public static bool IsUnsafeComponentDeclaration(string value)
    {
        if (value.Length == 0 || Path.IsPathRooted(value) || value.Contains('\\')) return true;
        return value.Split('/', StringSplitOptions.RemoveEmptyEntries)
            .Any(part => part is ".." or ".");
    }
}
