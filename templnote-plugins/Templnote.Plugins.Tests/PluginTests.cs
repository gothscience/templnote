using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Templnote.Engine;
using Templnote.Plugins;
using Xunit;

namespace Templnote.Plugins.Tests;

public sealed class PluginTests : IDisposable
{
    private readonly string _root = Path.Combine(Path.GetTempPath(), "tn-plugins-tests-" + Guid.NewGuid().ToString("N"));
    private readonly PluginPaths _paths;

    public PluginTests()
    {
        Directory.CreateDirectory(_root);
        _paths = new PluginPaths
        {
            ConfigDirectory = Path.Combine(_root, "config"),
            PluginsDirectory = Path.Combine(_root, "config", "plugins"),
            PluginSettingsDirectory = Path.Combine(_root, "config", "plugin-settings"),
            CacheDirectory = Path.Combine(_root, "cache")
        };
        Directory.CreateDirectory(_paths.PluginsDirectory);
        Directory.CreateDirectory(_paths.PluginSettingsDirectory);
        Directory.CreateDirectory(_paths.CacheDirectory);
    }

    public void Dispose() { try { Directory.Delete(_root, true); } catch { /* best effort */ } }

    private string Plugin(string id, string extra = "")
    {
        var dir = Path.Combine(_paths.PluginsDirectory, id);
        Directory.CreateDirectory(dir);
        var manifest = $$"""
        {
          "schemaVersion": 1,
          "sdkApiVersion": "0.1",
          "id": "{{id}}",
          "name": "{{id}}",
          "version": "1.0.0",
          "author": "Templnote",
          "category": "general",
          "capabilities": {{{extra}}},
          "settings": { "defaults": {} }
        }
        """;
        File.WriteAllText(Path.Combine(dir, "manifest.json"), manifest);
        File.WriteAllText(Path.Combine(dir, "LICENSE"), "BSD-3-Clause\n");
        return dir;
    }

    private static JsonObject Result(JsonObject result, string id)
        => result["results"]!.AsArray().OfType<JsonObject>().First(r => Json.Str(Json.Get(r, "id")) == id);

    [Fact]
    public void ValidatorAcceptsValidAndRejectsBadPackages()
    {
        var valid = Plugin("valid-plugin");
        var badSchema = Plugin("bad-schema");
        var badManifest = Json.Parse(File.ReadAllText(Path.Combine(badSchema, "manifest.json"))) as JsonObject;
        badManifest!.Remove("schemaVersion");
        File.WriteAllText(Path.Combine(badSchema, "manifest.json"), Json.Serialize(badManifest));
        var badPermission = Plugin("bad-permission");
        var permissionManifest = Json.Parse(File.ReadAllText(Path.Combine(badPermission, "manifest.json"))) as JsonObject;
        permissionManifest!["permissions"] = new JsonArray("clipboard");
        File.WriteAllText(Path.Combine(badPermission, "manifest.json"), Json.Serialize(permissionManifest));

        var result = Validator.Validate(new[] { valid, badSchema, badPermission });
        Assert.True(Json.Bool(Json.Get(result, "ok")) is false);
        Assert.True(Json.Bool(Json.Get(Result(result, "valid-plugin"), "ok")));
        Assert.Contains("schemaVersion", Result(result, "bad-schema")["errors"]!.AsArray().Select(Json.Str).Aggregate((a, b) => a + " " + b));
        Assert.Contains("unknown permission: clipboard", Result(result, "bad-permission")["errors"]!.AsArray().Select(Json.Str));
    }

    [Fact]
    public void LegacyBundledManifestValidates()
    {
        var dir = Path.Combine(_paths.PluginsDirectory, "legacy-bundled");
        Directory.CreateDirectory(dir);
        File.WriteAllText(Path.Combine(dir, "manifest.json"), """
        {
          "id": "legacy-bundled",
          "name": "Legacy",
          "version": "1.0.0",
          "bundled": true,
          "capabilities": {},
          "settings": { "component": "Settings.qml", "defaults": {} }
        }
        """);
        File.WriteAllText(Path.Combine(dir, "Settings.qml"), "// legacy component\n");
        var result = Validator.Validate(new[] { dir });
        Assert.True(Json.Bool(Json.Get(result, "ok")), Json.Serialize(result));
    }

    [Fact]
    public void IdValidationUsesTrueEndAnchor()
    {
        Assert.True(PluginId.IsValid("plugin_a-1"));
        Assert.False(PluginId.IsValid("plugin\n"));
        Assert.False(PluginId.IsValid("../escape"));
    }

    [Fact]
    public void EnablingPluginAutoEnablesDependencies()
    {
        Plugin("dep");
        Plugin("main");
        var manifestPath = Path.Combine(_paths.PluginsDirectory, "main", "manifest.json");
        var manifest = Json.Parse(File.ReadAllText(manifestPath)) as JsonObject;
        manifest!["dependencies"] = new JsonArray("dep");
        File.WriteAllText(manifestPath, Json.Serialize(manifest));

        var manager = new PluginManager(_paths);
        var required = new List<string>();
        manager.DependenciesRequired += (_, deps) => required.AddRange(deps);
        Assert.True(manager.EnablePlugin("main"));
        Assert.True(manager.IsEnabled("main"));
        Assert.True(manager.IsEnabled("dep"));
        Assert.Contains("dep", required);
    }

    [Fact]
    public void DisablingDependencyDisablesEnabledDependents()
    {
        Plugin("dep");
        Plugin("main");
        var manifestPath = Path.Combine(_paths.PluginsDirectory, "main", "manifest.json");
        var manifest = Json.Parse(File.ReadAllText(manifestPath)) as JsonObject;
        manifest!["dependencies"] = new JsonArray("dep");
        File.WriteAllText(manifestPath, Json.Serialize(manifest));
        var manager = new PluginManager(_paths);
        manager.EnablePlugin("main");

        var broken = new List<string>();
        manager.DependentsWillBreak += (_, deps) => broken.AddRange(deps);
        Assert.True(manager.DisablePlugin("dep"));
        Assert.Contains("main", broken);
        Assert.False(manager.IsEnabled("main"));
    }

    [Fact]
    public void AgentCreatedPluginsRequireApproval()
    {
        var manager = new PluginManager(_paths);
        Assert.True(manager.CreatePlugin("agent-made", "Agent Made"));
        Assert.True(manager.NeedsApproval("agent-made"));
        Assert.False(manager.EnablePlugin("agent-made"));
        Assert.False(manager.IsEnabled("agent-made"));
        Assert.True(manager.ApprovePlugin("agent-made"));
        Assert.True(manager.EnablePlugin("agent-made"));
    }

    [Fact]
    public void ThemeOverridesAreValidatedAndExposed()
    {
        Plugin("theme-demo", """
        "theme": {
          "schemeKey": "demo",
          "name": { "dark": "Demo", "light": "Demo" },
          "dark": { "background": "#1a1b26", "text": "#c0caf5" },
          "light": { "background": "#ffffff", "text": "#000000" }
        }
        """);
        var manager = new PluginManager(_paths);
        manager.EnablePlugin("theme-demo");
        Assert.Contains(manager.ActiveThemes, t => t.SchemeKey == "demo");
        Assert.False(manager.SetThemeOverride("theme-demo", "dark", "background", "not-a-color"));
        Assert.True(manager.SetThemeOverride("theme-demo", "dark", "background", "#000000"));
        var theme = manager.ActiveThemes.First(t => t.PluginId == "theme-demo");
        Assert.Equal("#000000", theme.Dark["background"]);
        Assert.True(manager.SetThemeOverride("theme-demo", "dark", "background", ""));
        Assert.Equal("#1a1b26", manager.ActiveThemes.First(t => t.PluginId == "theme-demo").Dark["background"]);
    }

    [Fact]
    public void SettingsMergeDefaultsAndPersist()
    {
        var dir = Plugin("settings-demo");
        var manifest = Json.Parse(File.ReadAllText(Path.Combine(dir, "manifest.json"))) as JsonObject;
        manifest!["settings"] = new JsonObject
        {
            ["defaults"] = new JsonObject { ["paperGrain"] = 0.035, ["preset"] = "Journal" },
            ["fields"] = new JsonArray
            {
                new JsonObject { ["key"] = "paperGrain", ["type"] = "number", ["label"] = "Grain" }
            }
        };
        File.WriteAllText(Path.Combine(dir, "manifest.json"), Json.Serialize(manifest));
        var manager = new PluginManager(_paths);
        Assert.Equal("Journal", Json.Str(Json.FromVariant(manager.PluginSetting("settings-demo", "preset"))));
        Assert.Contains(manager.Plugins, p => p.Id == "settings-demo");
        Assert.True(manager.SetPluginSetting("settings-demo", "paperGrain", 0.05));
        Assert.Equal("Journal", Json.Str(Json.FromVariant(manager.PluginSetting("settings-demo", "preset"))));
        Assert.True(File.Exists(Path.Combine(_paths.PluginSettingsDirectory, "settings-demo.json")));
    }

    [Fact]
    public void RescanToolActuallyRescans()
    {
        var dir = Plugin("rescan-demo");
        var manager = new PluginManager(_paths);
        Assert.Contains(manager.Plugins, p => p.Id == "rescan-demo");
        Directory.Delete(dir, true);
        var result = manager.ApplyPluginTool("{\"name\":\"rescanPlugins\"}");
        Assert.True(Json.Bool(Json.Get(result, "ok")));
        Assert.DoesNotContain(manager.Plugins, p => p.Id == "rescan-demo");
    }

    [Fact]
    public void ResetSettingsWithoutFileIsSafe()
    {
        Plugin("no-settings");
        var manager = new PluginManager(_paths);
        Assert.True(manager.ResetPluginSettings("no-settings"));
    }

    [Fact]
    public async Task CacheIsScopedAndKeysCannotEscape()
    {
        var manager = new PluginManager(_paths);
        var host = new PluginHost(manager);
        var marker = Path.Combine(_paths.CacheDirectory, "plugin-cache", "marker.json");
        Directory.CreateDirectory(Path.GetDirectoryName(marker)!);
        File.WriteAllText(marker, "{}");
        Assert.Equal(string.Empty, host.FetchJson("paper-background", "../marker"));
        Assert.False(host.ClearCache("paper-background", "../marker"));
        Assert.True(File.Exists(marker));
        Assert.Equal(string.Empty, host.FetchJson("../evil", "key"));

        var scoped = Path.Combine(_paths.CacheDirectory, "plugin-cache", "plugin-a", "weather.json");
        Directory.CreateDirectory(Path.GetDirectoryName(scoped)!);
        var value = new JsonObject { ["_tnCachedAt"] = DateTimeOffset.UtcNow.ToUnixTimeSeconds(), ["value"] = 42 };
        File.WriteAllText(scoped, Json.Serialize(value));
        Assert.Contains("42", host.FetchJson("plugin-a", "weather"));
        Assert.Equal(string.Empty, host.FetchJson("plugin-b", "weather"));
        Assert.True(host.ClearCache("plugin-a", "weather"));
        Assert.False(File.Exists(scoped));
        await Task.CompletedTask;
    }

    [Fact]
    public void NetworkPolicyAllowsOnlyLoopbackHttp()
    {
        Assert.True(NetworkPolicy.IsAllowed("qrc:/theme.qml"));
        Assert.True(NetworkPolicy.IsAllowed("http://localhost:8080/api"));
        Assert.True(NetworkPolicy.IsAllowedFetch("https://example.com/data.json"));
        Assert.False(NetworkPolicy.IsAllowed("https://example.com/data.json"));
        Assert.False(NetworkPolicy.IsAllowedFetch("http://example.com/data.json"));
        Assert.False(NetworkPolicy.IsAllowed("file:///C:/secret.txt"));
    }
}
