using System.Text.Json.Nodes;
using Templnote.Engine;

namespace Templnote.Plugins;

public static class Validator
{
    public static JsonObject Validate(IEnumerable<string> directories)
    {
        var results = new JsonArray();
        var allOk = true;
        foreach (var dir in directories)
        {
            var errors = new JsonArray();
            var warnings = new JsonArray();
            var id = string.Empty;
            var version = string.Empty;
            var permissions = new JsonArray();
            var manifestPath = Path.Combine(dir, "manifest.json");

            if (!File.Exists(manifestPath))
            {
                errors.Add("missing manifest.json");
                results.Add(new JsonObject
                {
                    ["dir"] = dir, ["id"] = id, ["version"] = version,
                    ["permissions"] = permissions, ["errors"] = errors,
                    ["warnings"] = warnings, ["ok"] = false
                });
                allOk = false;
                continue;
            }

            var manifest = PluginManifestParser.FromFile(manifestPath, out var error);
            if (manifest is null || !manifest.IsValid)
                errors.Add(error.Length > 0 ? error : "invalid manifest");

            JsonObject raw;
            if (manifest is not null)
            {
                raw = manifest.Raw;
            }
            else
            {
                try { raw = Json.Parse(File.ReadAllText(manifestPath)) as JsonObject ?? new JsonObject(); }
                catch { raw = new JsonObject(); }
            }
            // Bundled plugins are copied verbatim from the v1 Qt tree. They
            // legitimately self-identify as bundled and predate the schema
            // version fields, so validate them as legacy bundled packages.
            var bundled = Json.Bool(Json.Get(raw, "bundled"));
            if (!bundled && Json.Int(Json.Get(raw, "schemaVersion")) != 1)
                errors.Add("manifest schemaVersion must be 1");
            var api = Json.Str(Json.Get(raw, "sdkApiVersion"));
            if (!bundled && (api.Length == 0 || !api.StartsWith("0.", StringComparison.Ordinal)))
                errors.Add("unsupported sdkApiVersion: " + api);

            if (manifest is not null)
            {
                id = manifest.Id;
                version = manifest.Version;
                if (!PluginId.IsValid(id)) errors.Add("invalid plugin id");

                if (Json.Get(raw, "capabilities") is JsonObject capabilities &&
                    Json.Get(capabilities, "decorations") is JsonArray decorations)
                    foreach (var value in decorations)
                    {
                        var component = Json.Str(Json.Get(value as JsonObject, "component"));
                        if (PluginManifestParser.IsUnsafeComponentDeclaration(component))
                            errors.Add("unsafe decoration component path: " + component);
                    }
                var settingsComponent = Json.Str(Json.Get(Json.Get(raw, "settings") as JsonObject, "component"));
                if (settingsComponent.Length > 0 && PluginManifestParser.IsUnsafeComponentDeclaration(settingsComponent))
                    errors.Add("unsafe settings component path: " + settingsComponent);

                foreach (var dec in manifest.Decorations)
                    CheckComponent(errors, "decoration/" + dec.Slot, dec.ComponentPath);
                if (manifest.SettingsComponent.Length > 0)
                    CheckComponent(errors, "settings", manifest.SettingsComponentPath);
                var icon = Json.Str(Json.Get(raw, "icon"));
                if (icon.Length > 0 && PluginManifestParser.IsUnsafeComponentDeclaration(icon))
                    errors.Add("unsafe icon path: " + icon);
            }

            if (Json.Get(raw, "permissions") is JsonArray declaredPermissions)
                foreach (var value in declaredPermissions)
                {
                    var permission = Json.Str(value);
                    permissions.Add(permission);
                    if (permission != "network") errors.Add("unknown permission: " + permission);
                }

            foreach (var key in new[] { "hosts", "platforms" })
            {
                if (!raw.ContainsKey(key)) continue;
                if (Json.Get(raw, key) is not JsonArray values)
                {
                    errors.Add(key + ": must be an array");
                    continue;
                }
                if (values.Count == 0) warnings.Add(key + ": declared but empty");
                foreach (var value in values)
                {
                    if (value is not JsonValue jsonValue || !jsonValue.TryGetValue<string>(out _))
                        errors.Add(key + ": entries must be strings");
                }
            }

            if (!bundled && !File.Exists(Path.Combine(dir, "LICENSE"))) warnings.Add("no LICENSE file");

            var ok = errors.Count == 0;
            allOk &= ok;
            results.Add(new JsonObject
            {
                ["dir"] = dir,
                ["id"] = id,
                ["version"] = version,
                ["permissions"] = permissions.DeepClone(),
                ["errors"] = errors.DeepClone(),
                ["warnings"] = warnings.DeepClone(),
                ["ok"] = ok
            });
        }
        return new JsonObject { ["results"] = results, ["ok"] = allOk };
    }

    private static void CheckComponent(JsonArray errors, string label, string path)
    {
        if (path.Length == 0) { errors.Add(label + ": unsafe or missing path"); return; }
        if (path.StartsWith("qrc:", StringComparison.Ordinal) || path.StartsWith(":", StringComparison.Ordinal))
            return; // compiled resource; file existence does not apply
        if (!File.Exists(path)) { errors.Add(label + ": file not found: " + path); return; }
        var extension = Path.GetExtension(path).TrimStart('.').ToLowerInvariant();
        if (extension is not ("qml" or "js" or "mjs"))
            errors.Add(label + ": unsupported component type: " + extension);
    }
}
