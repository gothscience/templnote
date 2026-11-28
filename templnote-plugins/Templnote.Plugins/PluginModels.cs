using System.Collections.ObjectModel;
using System.Text.Json.Nodes;

namespace Templnote.Plugins;

public sealed class PluginThemeDef
{
    public string SchemeKey { get; set; } = string.Empty;
    public JsonObject Name { get; set; } = new();
    public Dictionary<string, string> DarkPalette { get; set; } = new(StringComparer.Ordinal);
    public Dictionary<string, string> LightPalette { get; set; } = new(StringComparer.Ordinal);
    public bool IsValid => SchemeKey.Length > 0 && DarkPalette.Count > 0 && LightPalette.Count > 0;
}

public sealed class PluginDecorationDef
{
    public string Slot { get; set; } = string.Empty;
    public string Component { get; set; } = string.Empty;
    public string ComponentPath { get; set; } = string.Empty;
    public int ZOrder { get; set; }
}

public sealed class PluginFieldDef
{
    public string Key { get; set; } = string.Empty;
    public string Type { get; set; } = "string";
    public string Label { get; set; } = string.Empty;
    public string Description { get; set; } = string.Empty;
    public double From { get; set; }
    public double To { get; set; } = 100;
    public double Step { get; set; } = 1;
    public int Decimals { get; set; }
    public List<string> Options { get; } = new();
}

public sealed class PluginManifest
{
    public string Id { get; set; } = string.Empty;
    public string Name { get; set; } = string.Empty;
    public string Version { get; set; } = "1.0.0";
    public string Description { get; set; } = string.Empty;
    public string Author { get; set; } = string.Empty;
    public bool Bundled { get; set; }
    public string Category { get; set; } = string.Empty;
    public List<string> Dependencies { get; } = new();
    public bool HasTheme { get; set; }
    public PluginThemeDef Theme { get; set; } = new();
    public List<PluginDecorationDef> Decorations { get; } = new();
    public string SettingsComponent { get; set; } = string.Empty;
    public string SettingsComponentPath { get; set; } = string.Empty;
    public Dictionary<string, object?> SettingsDefaults { get; set; } = new(StringComparer.Ordinal);
    public List<PluginFieldDef> Fields { get; } = new();
    public List<string> Permissions { get; } = new();
    public string Icon { get; set; } = string.Empty;
    public string IconPath { get; set; } = string.Empty;
    public bool AgentCreated { get; set; }
    public JsonObject Raw { get; set; } = new();
    public string Directory { get; set; } = string.Empty;

    public bool IsValid => PluginId.IsValid(Id);
    public bool HasSettings => SettingsComponent.Length > 0 || Fields.Count > 0;
    public bool HasThemeDefinition => HasTheme && Theme.IsValid;
}

public sealed class PluginInfo : System.ComponentModel.INotifyPropertyChanged
{
    private bool _enabled;

    public event System.ComponentModel.PropertyChangedEventHandler? PropertyChanged;

    public string Id { get; set; } = string.Empty;
    public string Name { get; set; } = string.Empty;
    public string Description { get; set; } = string.Empty;
    public string Version { get; set; } = string.Empty;
    public string Author { get; set; } = string.Empty;
    public bool Bundled { get; set; }
    public string Category { get; set; } = string.Empty;
    public bool HasSettings { get; set; }
    public bool HasTheme { get; set; }
    public bool Enabled
    {
        get => _enabled;
        set
        {
            if (_enabled == value) return;
            _enabled = value;
            PropertyChanged?.Invoke(this, new System.ComponentModel.PropertyChangedEventArgs(nameof(Enabled)));
        }
    }
    /// <summary>Force a binding refresh even when the value did not change
    /// (used after a rejected enable/disable request).</summary>
    public void RefreshEnabled(bool value)
    {
        _enabled = value;
        PropertyChanged?.Invoke(this, new System.ComponentModel.PropertyChangedEventArgs(nameof(Enabled)));
    }

    public string SchemeKey { get; set; } = string.Empty;
    public string Icon { get; set; } = string.Empty;

    public JsonObject ToJson()
    {
        var obj = new JsonObject
        {
            ["id"] = Id,
            ["name"] = Name,
            ["version"] = Version,
            ["description"] = Description,
            ["author"] = Author,
            ["bundled"] = Bundled,
            ["category"] = Category,
            ["hasSettings"] = HasSettings,
            ["enabled"] = Enabled,
            ["dependencies"] = new JsonArray(),
            ["hasTheme"] = HasTheme
        };
        if (HasTheme) obj["schemeKey"] = SchemeKey;
        return obj;
    }
}

public sealed class PluginPaths
{
    public string ConfigDirectory { get; set; } = string.Empty;
    public string PluginsDirectory { get; set; } = string.Empty;
    public string PluginSettingsDirectory { get; set; } = string.Empty;
    public string CacheDirectory { get; set; } = string.Empty;
    public string BundledSourceDirectory { get; set; } = string.Empty;

    public static PluginPaths Defaults()
    {
        var env = Environment.GetEnvironmentVariable("TEMPLNOTE_CONFIG_DIR");
        var config = string.IsNullOrEmpty(env)
            ? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Templnote", "Templnote")
            : env;
        Directory.CreateDirectory(config);
        var plugins = Path.Combine(config, "plugins");
        var settings = Path.Combine(config, "plugin-settings");
        Directory.CreateDirectory(plugins);
        Directory.CreateDirectory(settings);
        var cache = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Templnote", "cache");
        var bundledEnv = Environment.GetEnvironmentVariable("TEMPLNOTE_BUNDLED_PLUGINS_DIR");
        var appBundled = Path.Combine(AppContext.BaseDirectory, "bundled-plugins");
        var source = string.Empty;
        if (!string.IsNullOrEmpty(bundledEnv) && Directory.Exists(bundledEnv)) source = bundledEnv;
        else if (Directory.Exists(appBundled)) source = appBundled;
        return new PluginPaths
        {
            ConfigDirectory = config,
            PluginsDirectory = plugins,
            PluginSettingsDirectory = settings,
            CacheDirectory = cache,
            BundledSourceDirectory = source
        };
    }

    public bool IsEmpty => string.IsNullOrEmpty(ConfigDirectory);
}

public sealed class ActiveTheme
{
    public string PluginId { get; set; } = string.Empty;
    public string SchemeKey { get; set; } = string.Empty;
    public JsonObject Name { get; set; } = new();
    public Dictionary<string, string> Dark { get; set; } = new(StringComparer.Ordinal);
    public Dictionary<string, string> Light { get; set; } = new(StringComparer.Ordinal);
}

public sealed class ActiveDecoration
{
    public string PluginId { get; set; } = string.Empty;
    public string Slot { get; set; } = string.Empty;
    public string Component { get; set; } = string.Empty;
    public int ZOrder { get; set; }
}

public sealed class PluginSettingsDescriptor
{
    public string Id { get; set; } = string.Empty;
    public string Name { get; set; } = string.Empty;
    public string Description { get; set; } = string.Empty;
    public string Version { get; set; } = string.Empty;
    public bool Enabled { get; set; }
    public bool Bundled { get; set; }
    public string Category { get; set; } = string.Empty;
    public bool HasSettings { get; set; }
    public bool HasTheme { get; set; }
    public string SchemeKey { get; set; } = string.Empty;
    public List<string> Dependencies { get; } = new();
    public List<string> Permissions { get; } = new();
    public List<PluginFieldDef> Fields { get; } = new();
    public Dictionary<string, object?> Defaults { get; set; } = new(StringComparer.Ordinal);
}

public static class PluginId
{
    public static bool IsValid(string id)
        => System.Text.RegularExpressions.Regex.IsMatch(id, @"\A[A-Za-z0-9_-]+\z");
}

public static class PluginColors
{
    private static readonly HashSet<string> Named = new(StringComparer.OrdinalIgnoreCase)
    {
        "transparent", "white", "black", "red", "green", "blue", "yellow", "cyan",
        "magenta", "gray", "grey", "orange", "purple", "pink"
    };

    public static bool IsValid(string? value)
    {
        if (value is null) return false;
        var text = value.Trim();
        if (Named.Contains(text)) return true;
        return System.Text.RegularExpressions.Regex.IsMatch(text, @"\A#(?:[0-9a-fA-F]{3,4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})\z");
    }
}
