using System.Collections.ObjectModel;
using System.Text.Json.Nodes;
using Templnote.Engine;

namespace Templnote.Plugins;

public sealed class PluginManager
{
    private readonly PluginPaths _paths;
    private readonly Dictionary<string, PluginManifest> _manifests = new(StringComparer.Ordinal);
    private readonly Dictionary<string, List<string>> _pluginDirs = new(StringComparer.Ordinal);
    private readonly Dictionary<string, string> _bundledExpectedId = new(StringComparer.Ordinal);
    private readonly HashSet<string> _enabled = new(StringComparer.Ordinal);
    private readonly HashSet<string> _known = new(StringComparer.Ordinal);
    private readonly HashSet<string> _approved = new(StringComparer.Ordinal);
    private readonly HashSet<string> _newBundled = new(StringComparer.Ordinal);
    private readonly Dictionary<string, Dictionary<string, object?>> _settings = new(StringComparer.Ordinal);

    private int _stateRevision;
    private int _settingsRevision;
    private string _lastPluginError = string.Empty;

    public ObservableCollection<PluginInfo> Plugins { get; } = new();
    public IReadOnlyList<ActiveTheme> ActiveThemes { get; private set; } = Array.Empty<ActiveTheme>();
    public IReadOnlyDictionary<string, List<ActiveDecoration>> ActiveDecorations { get; private set; }
        = new Dictionary<string, List<ActiveDecoration>>(StringComparer.Ordinal);
    public int StateRevision => _stateRevision;
    public int SettingsRevision => _settingsRevision;
    public string LastPluginError => _lastPluginError;
    public PluginPaths Paths => _paths;

    public event Action? PluginsChanged;
    public event Action? ActiveThemesChanged;
    public event Action? ActiveDecorationsChanged;
    public event Action? StateRevisionChanged;
    public event Action? SettingsRevisionChanged;
    public event Action<string, string>? PluginSettingChanged;
    public event Action<string>? PluginEnabled;
    public event Action<string>? PluginDisabled;
    public event Action<string, List<string>>? DependenciesRequired;
    public event Action<string, List<string>>? DependentsWillBreak;
    public event Action? PluginErrorChanged;
    public event Action<string>? PluginNeedsApproval;
    public event Action<string>? PluginApproved;

    public PluginManager(PluginPaths? paths = null)
    {
        _paths = paths ?? PluginPaths.Defaults();
        Directory.CreateDirectory(_paths.PluginsDirectory);
        Directory.CreateDirectory(_paths.PluginSettingsDirectory);
        InstallBundledPlugins();
        DiscoverPlugins();
        LoadEnabledState();
        RebuildActiveState();
        LoadApprovals();
    }

    public void SetPaths(PluginPaths paths)
    {
        _paths.ConfigDirectory = paths.ConfigDirectory;
        _paths.PluginsDirectory = paths.PluginsDirectory;
        _paths.PluginSettingsDirectory = paths.PluginSettingsDirectory;
        _paths.CacheDirectory = paths.CacheDirectory;
        _paths.BundledSourceDirectory = paths.BundledSourceDirectory;
        _approved.Clear();
        _settings.Clear();
        _newBundled.Clear();
        InstallBundledPlugins();
        DiscoverPlugins();
        LoadEnabledState();
        RebuildActiveState();
        LoadApprovals();
        PluginsChanged?.Invoke();
    }

    private string StateFile => Path.Combine(_paths.ConfigDirectory, "Templnote.conf");
    private string ApprovalsFile => Path.Combine(_paths.ConfigDirectory, "plugin-approvals.json");
    private string SettingsFile(string id) => Path.Combine(_paths.PluginSettingsDirectory, id + ".json");

    private void LoadEnabledState()
    {
        var initialized = false;
        var enabled = new HashSet<string>(StringComparer.Ordinal);
        var known = new HashSet<string>(StringComparer.Ordinal);
        if (File.Exists(StateFile))
        {
            var section = string.Empty;
            foreach (var raw in File.ReadAllLines(StateFile))
            {
                var line = raw.Trim();
                if (line.StartsWith('[') && line.EndsWith(']')) { section = line[1..^1]; continue; }
                if (section != "plugins") continue;
                var eq = line.IndexOf('=');
                if (eq < 0) continue;
                var key = line[..eq].Trim();
                var value = line[(eq + 1)..].Trim();
                if (key == "initialized") initialized = value.Equals("true", StringComparison.OrdinalIgnoreCase);
                else if (key == "enabled") foreach (var id in value.Split(',', StringSplitOptions.RemoveEmptyEntries)) enabled.Add(id.Trim());
                else if (key == "knownPlugins") foreach (var id in value.Split(',', StringSplitOptions.RemoveEmptyEntries)) known.Add(id.Trim());
            }
        }
        if (!initialized)
        {
            foreach (var manifest in _manifests.Values.Where(m => m.Bundled)) enabled.Add(manifest.Id);
        }
        foreach (var id in _newBundled)
            if (_manifests.ContainsKey(id)) enabled.Add(id);
        foreach (var id in _manifests.Keys) known.Add(id);
        foreach (var id in _newBundled) known.Add(id);
        _enabled.Clear();
        foreach (var id in enabled) if (_manifests.ContainsKey(id)) _enabled.Add(id);
        _known.Clear();
        foreach (var id in known) _known.Add(id);
        // The state file now reflects current enabled/known plugins, so this
        // installation is initialised even if the file did not exist before.
        SaveEnabledState(true);
        foreach (var info in Plugins) info.Enabled = _enabled.Contains(info.Id);
    }

    private void SaveEnabledState(bool initialized)
    {
        Directory.CreateDirectory(_paths.ConfigDirectory);
        var lines = new List<string>
        {
            "[plugins]",
            "enabled=" + string.Join(',', _enabled.OrderBy(id => id, StringComparer.Ordinal)),
            "initialized=" + (initialized ? "true" : "false"),
            "knownPlugins=" + string.Join(',', _known.OrderBy(id => id, StringComparer.Ordinal))
        };
        File.WriteAllLines(StateFile, lines);
    }

    private void LoadApprovals()
    {
        _approved.Clear();
        if (!File.Exists(ApprovalsFile)) return;
        try
        {
            var node = Json.Parse(File.ReadAllText(ApprovalsFile)) as JsonObject;
            if (node is null) return;
            foreach (var pair in node)
                if (Json.Bool(pair.Value)) _approved.Add(pair.Key);
        }
        catch { /* corrupt approvals are ignored */ }
    }

    private void SaveApprovals()
    {
        var obj = new JsonObject();
        foreach (var id in _approved.OrderBy(id => id, StringComparer.Ordinal)) obj[id] = true;
        File.WriteAllText(ApprovalsFile, Json.Serialize(obj));
    }

    private void DiscoverPlugins()
    {
        _manifests.Clear();
        _pluginDirs.Clear();
        foreach (var dir in Directory.EnumerateDirectories(_paths.PluginsDirectory))
        {
            var manifestPath = Path.Combine(dir, "manifest.json");
            if (!File.Exists(manifestPath)) continue;
            var manifest = PluginManifestParser.FromFile(manifestPath, out _);
            if (manifest is null || !manifest.IsValid) continue;
            manifest.Bundled = IsBundledDir(dir, manifest.Id);
            if (!_pluginDirs.TryGetValue(manifest.Id, out var dirs))
                _pluginDirs[manifest.Id] = dirs = new List<string>();
            dirs.Add(dir);
            if (!_manifests.ContainsKey(manifest.Id) || manifest.Bundled) _manifests[manifest.Id] = manifest;
        }
        Plugins.Clear();
        foreach (var manifest in _manifests.Values.OrderBy(m => m.Name, StringComparer.OrdinalIgnoreCase))
        {
            Plugins.Add(new PluginInfo
            {
                Id = manifest.Id,
                Name = manifest.Name,
                Description = manifest.Description,
                Version = manifest.Version,
                Author = manifest.Author,
                Bundled = manifest.Bundled,
                Category = manifest.Category,
                HasSettings = manifest.HasSettings,
                HasTheme = manifest.HasThemeDefinition,
                Enabled = _enabled.Contains(manifest.Id),
                SchemeKey = manifest.Theme.SchemeKey,
                Icon = manifest.IconPath
            });
        }
        PluginsChanged?.Invoke();
    }

    private static bool MarkerDeclaresId(string dir, string id)
    {
        var marker = Path.Combine(dir, ".templnote-bundled");
        return File.Exists(marker) && File.ReadAllText(marker).Trim() == id;
    }

    private bool IsBundledDir(string dir, string id)
    {
        var key = Path.GetFullPath(dir);
        if (_bundledExpectedId.TryGetValue(key, out var expected) && expected == id) return true;
        return MarkerDeclaresId(dir, id);
    }

    private void InstallBundledPlugins()
    {
        var source = _paths.BundledSourceDirectory;
        if (string.IsNullOrEmpty(source)
            || !Directory.Exists(source)
            || string.Equals(Path.GetFullPath(source), Path.GetFullPath(_paths.PluginsDirectory), StringComparison.OrdinalIgnoreCase))
            return;
        foreach (var dir in Directory.EnumerateDirectories(source))
        {
            var name = Path.GetFileName(dir);
            var target = Path.Combine(_paths.PluginsDirectory, name);
            var sourceManifest = PluginManifestParser.FromFile(Path.Combine(dir, "manifest.json"), out _);
            var copy = !Directory.Exists(target);
            if (!copy && sourceManifest is not null)
            {
                var targetManifest = PluginManifestParser.FromFile(Path.Combine(target, "manifest.json"), out _);
                copy = targetManifest is null || CompareVersions(sourceManifest.Version, targetManifest.Version) > 0;
            }
            if (copy)
            {
                if (Directory.Exists(target)) Directory.Delete(target, true);
                CopyDirectory(dir, target);
                if (sourceManifest is not null) _newBundled.Add(sourceManifest.Id);
            }
            if (sourceManifest is not null)
            {
                _bundledExpectedId[Path.GetFullPath(target)] = sourceManifest.Id;
                File.WriteAllText(Path.Combine(target, ".templnote-bundled"), sourceManifest.Id + "\n");
            }
        }
    }

    private static int CompareVersions(string a, string b)
    {
        var left = a.Split('.').Select(v => int.TryParse(v, out var n) ? n : 0).ToArray();
        var right = b.Split('.').Select(v => int.TryParse(v, out var n) ? n : 0).ToArray();
        for (var i = 0; i < Math.Max(left.Length, right.Length); ++i)
        {
            var l = i < left.Length ? left[i] : 0;
            var r = i < right.Length ? right[i] : 0;
            if (l != r) return l.CompareTo(r);
        }
        return 0;
    }

    private static void CopyDirectory(string source, string target)
    {
        Directory.CreateDirectory(target);
        foreach (var file in Directory.EnumerateFiles(source)) File.Copy(file, Path.Combine(target, Path.GetFileName(file)), true);
        foreach (var dir in Directory.EnumerateDirectories(source))
            CopyDirectory(dir, Path.Combine(target, Path.GetFileName(dir)));
    }

    public bool IsEnabled(string id) => PluginId.IsValid(id) && _enabled.Contains(id);
    public bool IsBundled(string id) => _manifests.TryGetValue(id, out var m) && m.Bundled;
    public bool IsPluginApproved(string id) => _approved.Contains(id) || IsBundled(id);
    public bool NeedsApproval(string id)
        => _manifests.TryGetValue(id, out var m) && m.AgentCreated && !IsPluginApproved(id);

    public List<string> PendingApprovalPlugins()
        => _manifests.Keys.Where(NeedsApproval).OrderBy(id => id, StringComparer.Ordinal).ToList();

    public bool ApprovePlugin(string id)
    {
        if (!_manifests.ContainsKey(id)) return false;
        _approved.Add(id);
        SaveApprovals();
        PluginApproved?.Invoke(id);
        BumpState();
        return true;
    }

    private void BumpState() { ++_stateRevision; StateRevisionChanged?.Invoke(); }

    public bool EnablePlugin(string id)
    {
        if (!_manifests.TryGetValue(id, out var manifest)) return false;
        if (manifest.AgentCreated && !IsPluginApproved(id))
        {
            SetError("Plugin needs approval before enabling.");
            PluginNeedsApproval?.Invoke(id);
            return false;
        }
        var missing = MissingDependencies(id);
        if (missing.Count > 0) return false;
        var toEnable = CollectDependencies(id, new HashSet<string>(StringComparer.Ordinal) { id });
        var newlyEnabled = new List<string>();
        foreach (var dep in toEnable)
        {
            if (_enabled.Add(dep))
            {
                newlyEnabled.Add(dep);
                UpdateModelEnabled(dep, true);
                PluginEnabled?.Invoke(dep);
            }
        }
        if (newlyEnabled.Count > 0) DependenciesRequired?.Invoke(id, newlyEnabled);
        if (_enabled.Add(id)) PluginEnabled?.Invoke(id);
        UpdateModelEnabled(id, true);
        SaveEnabledState(true);
        RebuildActiveState();
        BumpState();
        return true;
    }

    public bool DisablePlugin(string id)
    {
        if (!_enabled.Contains(id)) return false;
        var dependents = DependentsOf(id);
        if (dependents.Count > 0) DependentsWillBreak?.Invoke(id, dependents);
        foreach (var dep in dependents)
        {
            _enabled.Remove(dep);
            UpdateModelEnabled(dep, false);
            PluginDisabled?.Invoke(dep);
        }
        _enabled.Remove(id);
        UpdateModelEnabled(id, false);
        PluginDisabled?.Invoke(id);
        SaveEnabledState(true);
        RebuildActiveState();
        BumpState();
        return true;
    }

    private void UpdateModelEnabled(string id, bool enabled)
    {
        var info = Plugins.FirstOrDefault(p => p.Id == id);
        if (info is not null) info.Enabled = enabled;
    }

    private void SetError(string error)
    {
        _lastPluginError = error;
        PluginErrorChanged?.Invoke();
    }

    private List<string> CollectDependencies(string id, HashSet<string> visited)
    {
        var result = new List<string>();
        if (!_manifests.TryGetValue(id, out var manifest)) return result;
        foreach (var dep in manifest.Dependencies)
        {
            if (!visited.Add(dep)) continue;
            result.AddRange(CollectDependencies(dep, visited));
            if (!_enabled.Contains(dep)) result.Add(dep);
        }
        return result;
    }

    public List<string> MissingDependencies(string id)
    {
        var missing = new List<string>();
        void Collect(string current, HashSet<string> visited)
        {
            if (!_manifests.TryGetValue(current, out var manifest)) return;
            foreach (var dep in manifest.Dependencies)
            {
                if (!visited.Add(dep)) continue;
                if (!_manifests.ContainsKey(dep)) missing.Add(dep);
                Collect(dep, visited);
            }
        }
        if (_manifests.ContainsKey(id)) Collect(id, new HashSet<string>(StringComparer.Ordinal));
        return missing;
    }

    public List<string> DependentsOf(string id)
    {
        var result = new List<string>();
        void Collect(string target, HashSet<string> visited)
        {
            foreach (var (candidate, manifest) in _manifests)
            {
                if (!_enabled.Contains(candidate) || !visited.Add(candidate)) continue;
                if (manifest.Dependencies.Contains(target))
                {
                    result.Add(candidate);
                    Collect(candidate, visited);
                }
            }
        }
        Collect(id, new HashSet<string>(StringComparer.Ordinal));
        return result;
    }

    public JsonObject PluginInfo(string id)
        => Plugins.FirstOrDefault(p => p.Id == id)?.ToJson() ?? new JsonObject();

    public bool CanUninstall(string id) => _manifests.ContainsKey(id) && !IsBundled(id);

    public bool UninstallPlugin(string id)
    {
        if (!CanUninstall(id)) return false;
        DisablePlugin(id);
        var removed = true;
        if (_pluginDirs.TryGetValue(id, out var dirs))
            foreach (var dir in dirs)
                try { Directory.Delete(dir, true); }
                catch { removed = false; }
        _approved.Remove(id);
        SaveApprovals();
        DiscoverPlugins();
        RebuildActiveState();
        BumpState();
        return removed && !_manifests.ContainsKey(id);
    }

    public void RescanPlugins()
    {
        DiscoverPlugins();
        _enabled.RemoveWhere(id => !_manifests.ContainsKey(id));
        RebuildActiveState();
        BumpState();
    }

    public Dictionary<string, object?> PluginSettings(string id)
    {
        if (!_manifests.TryGetValue(id, out var manifest))
            return new Dictionary<string, object?>(StringComparer.Ordinal);
        if (!_settings.TryGetValue(id, out var values))
        {
            values = new Dictionary<string, object?>(manifest.SettingsDefaults, StringComparer.Ordinal);
            var file = SettingsFile(id);
            if (File.Exists(file))
            {
                try
                {
                    if (Json.Parse(File.ReadAllText(file)) is JsonObject saved)
                        foreach (var pair in saved)
                            values[pair.Key] = Json.ToVariant(pair.Value);
                }
                catch { /* corrupt settings file falls back to defaults */ }
            }
            values = SanitizePaletteOverrides(values);
            _settings[id] = values;
        }
        var merged = new Dictionary<string, object?>(manifest.SettingsDefaults, StringComparer.Ordinal);
        foreach (var pair in values) merged[pair.Key] = pair.Value;
        return merged;
    }

    private static Dictionary<string, object?> SanitizePaletteOverrides(Dictionary<string, object?> defaults)
    {
        var copy = new Dictionary<string, object?>(defaults, StringComparer.Ordinal);
        if (!copy.TryGetValue("themeOverrides", out var overrides)) return copy;
        if (overrides is not Dictionary<string, object?> map) { copy.Remove("themeOverrides"); return copy; }
        var clean = new Dictionary<string, object?>(StringComparer.Ordinal);
        foreach (var (mode, value) in map)
        {
            if (value is not Dictionary<string, object?> palette) continue;
            var valid = new Dictionary<string, object?>(StringComparer.Ordinal);
            foreach (var (key, color) in palette)
                if (PluginColors.IsValid(color as string)) valid[key] = color;
            if (valid.Count > 0) clean[mode] = valid;
        }
        copy["themeOverrides"] = clean;
        return copy;
    }

    public object? PluginSetting(string id, string key)
        => PluginSettings(id).TryGetValue(key, out var value) ? value : null;

    public bool SetPluginSetting(string id, string key, object? value)
    {
        if (!_manifests.ContainsKey(id)) return false;
        var settings = new Dictionary<string, object?>(PluginSettings(id), StringComparer.Ordinal);
        if (key == "themeOverrides")
        {
            if (value is string text) value = Json.ToVariant(Json.Parse(text));
            if (value is not Dictionary<string, object?>) return false;
        }
        settings[key] = value;
        _settings[id] = SanitizePaletteOverrides(settings);
        var obj = new JsonObject();
        foreach (var pair in _settings[id]) obj[pair.Key] = Json.FromVariant(pair.Value)?.DeepClone();
        File.WriteAllText(SettingsFile(id), Json.Serialize(obj));
        RebuildActiveState();
        ++_settingsRevision;
        SettingsRevisionChanged?.Invoke();
        PluginSettingChanged?.Invoke(id, key);
        return true;
    }

    public bool ResetPluginSettings(string id)
    {
        if (!_manifests.TryGetValue(id, out var manifest)) return false;
        _settings[id] = SanitizePaletteOverrides(manifest.SettingsDefaults);
        if (File.Exists(SettingsFile(id))) File.Delete(SettingsFile(id));
        RebuildActiveState();
        ++_settingsRevision;
        SettingsRevisionChanged?.Invoke();
        PluginSettingChanged?.Invoke(id, string.Empty);
        return true;
    }

    public Dictionary<string, Dictionary<string, string>> ThemeOverrides(string id)
    {
        var result = new Dictionary<string, Dictionary<string, string>>(StringComparer.Ordinal);
        if (PluginSetting(id, "themeOverrides") is not Dictionary<string, object?> map) return result;
        foreach (var (mode, value) in map)
        {
            if (value is not Dictionary<string, object?> palette) continue;
            var colors = new Dictionary<string, string>(StringComparer.Ordinal);
            foreach (var (key, color) in palette) if (color is string s) colors[key] = s;
            result[mode] = colors;
        }
        return result;
    }

    public bool SetThemeOverride(string id, string mode, string key, string value)
    {
        if (!_manifests.ContainsKey(id)) return false;
        if (value.Length > 0 && !PluginColors.IsValid(value)) return false;
        var overrides = ThemeOverrides(id);
        if (!overrides.TryGetValue(mode, out var palette))
            overrides[mode] = palette = new Dictionary<string, string>(StringComparer.Ordinal);
        if (value.Length == 0) palette.Remove(key);
        else palette[key] = value;
        var map = new Dictionary<string, object?>(StringComparer.Ordinal);
        foreach (var (modeName, colors) in overrides)
        {
            var inner = new Dictionary<string, object?>(StringComparer.Ordinal);
            foreach (var (colorKey, colorValue) in colors) inner[colorKey] = colorValue;
            map[modeName] = inner;
        }
        return SetPluginSetting(id, "themeOverrides", map);
    }

    public bool ResetThemeOverrides(string id)
        => SetPluginSetting(id, "themeOverrides", new Dictionary<string, object?>(StringComparer.Ordinal));

    private void RebuildActiveState()
    {
        var themes = new List<ActiveTheme>();
        foreach (var id in _enabled.Where(IsEnabled).OrderBy(id => id, StringComparer.Ordinal))
        {
            if (!_manifests.TryGetValue(id, out var manifest) || !manifest.HasThemeDefinition) continue;
            var overrides = ThemeOverrides(id);
            var theme = new ActiveTheme
            {
                PluginId = id,
                SchemeKey = manifest.Theme.SchemeKey,
                Name = (JsonObject)manifest.Theme.Name.DeepClone(),
                Dark = ApplyOverrides(manifest.Theme.DarkPalette, overrides, "dark"),
                Light = ApplyOverrides(manifest.Theme.LightPalette, overrides, "light")
            };
            themes.Add(theme);
        }
        if (!SameThemes(ActiveThemes, themes)) { ActiveThemes = themes; ActiveThemesChanged?.Invoke(); }

        var decorations = new Dictionary<string, List<ActiveDecoration>>(StringComparer.Ordinal);
        foreach (var id in _enabled.Where(IsEnabled))
        {
            if (!_manifests.TryGetValue(id, out var manifest)) continue;
            foreach (var dec in manifest.Decorations)
            {
                if (!decorations.TryGetValue(dec.Slot, out var list))
                    decorations[dec.Slot] = list = new List<ActiveDecoration>();
                list.Add(new ActiveDecoration
                {
                    PluginId = id,
                    Slot = dec.Slot,
                    Component = dec.ComponentPath,
                    ZOrder = dec.ZOrder
                });
            }
        }
        foreach (var list in decorations.Values)
            list.Sort((a, b) => a.ZOrder != b.ZOrder
                ? a.ZOrder.CompareTo(b.ZOrder)
                : string.CompareOrdinal(a.PluginId, b.PluginId));
        ActiveDecorations = decorations;
        ActiveDecorationsChanged?.Invoke();
    }

    private static Dictionary<string, string> ApplyOverrides(Dictionary<string, string> palette,
        Dictionary<string, Dictionary<string, string>> overrides, string mode)
    {
        var result = new Dictionary<string, string>(palette, StringComparer.Ordinal);
        if (overrides.TryGetValue(mode, out var modeOverrides))
            foreach (var pair in modeOverrides) result[pair.Key] = pair.Value;
        return result;
    }

    private static bool SameThemes(IReadOnlyList<ActiveTheme> a, IReadOnlyList<ActiveTheme> b)
    {
        if (a.Count != b.Count) return false;
        for (var i = 0; i < a.Count; ++i)
        {
            var left = a[i];
            var right = b[i];
            if (left.PluginId != right.PluginId || left.SchemeKey != right.SchemeKey ||
                Json.Serialize(left.Name) != Json.Serialize(right.Name)) return false;
            foreach (var (key, value) in left.Dark)
                if (!right.Dark.TryGetValue(key, out var other) || other != value) return false;
            foreach (var (key, value) in left.Light)
                if (!right.Light.TryGetValue(key, out var other) || other != value) return false;
            if (left.Dark.Count != right.Dark.Count || left.Light.Count != right.Light.Count) return false;
        }
        return true;
    }

    public List<ActiveDecoration> DecorationsForSlot(string slot)
        => ActiveDecorations.TryGetValue(slot, out var list) ? list.ToList() : new List<ActiveDecoration>();

    public List<PluginFieldDef> DeclarativeSettings(string id)
        => _manifests.TryGetValue(id, out var manifest) ? manifest.Fields.ToList() : new List<PluginFieldDef>();

    public List<string> PluginPermissions(string id)
        => _manifests.TryGetValue(id, out var manifest) ? manifest.Permissions.ToList() : new List<string>();

    public List<PluginInfo> PluginsModel() => Plugins.ToList();

    public string SettingsComponent(string id)
        => _manifests.TryGetValue(id, out var manifest) ? manifest.SettingsComponentPath : string.Empty;

    public Dictionary<string, string> PluginFiles(string id)
    {
        var files = new Dictionary<string, string>(StringComparer.Ordinal);
        if (!_pluginDirs.TryGetValue(id, out var dirs) || dirs.Count == 0) return files;
        foreach (var file in Directory.EnumerateFiles(dirs[0]))
        {
            var ext = Path.GetExtension(file).TrimStart('.').ToLowerInvariant();
            if (ext is not ("qml" or "js" or "mjs" or "json")) continue;
            if (Path.GetFileName(file) == "manifest.json") continue;
            var info = new FileInfo(file);
            if (info.Length > 64 * 1024) continue;
            files[Path.GetFileName(file)] = File.ReadAllText(file);
        }
        return files;
    }

    public bool RollbackPlugin(string id)
    {
        if (!_pluginDirs.TryGetValue(id, out var dirs) || dirs.Count == 0) return false;
        var backup = dirs[0] + ".tnbak";
        if (!Directory.Exists(backup)) return false;
        Directory.Delete(dirs[0], true);
        Directory.Move(backup, dirs[0]);
        RescanPlugins();
        return true;
    }

    public JsonObject ValidatePlugin(string id)
    {
        if (!_pluginDirs.TryGetValue(id, out var dirs) || dirs.Count == 0)
            return new JsonObject { ["ok"] = false, ["errors"] = new JsonArray("unknown plugin") };
        var result = Validator.Validate(new[] { dirs[0] });
        return result;
    }

    public JsonObject ApplyPluginTool(string call)
    {
        var node = Json.Parse(call) as JsonObject;
        if (node is null) return new JsonObject { ["ok"] = false, ["error"] = "invalid tool call" };
        var name = Json.Str(Json.Get(node, "name"));
        if (name.Length == 0) name = Json.Str(Json.Get(Json.Get(node, "function") as JsonObject, "name"));
        var arguments = Json.Get(node, "arguments");
        if (arguments is null) arguments = new JsonObject();
        if (arguments is JsonValue stringValue && stringValue.TryGetValue<string>(out var text))
            arguments = Json.Parse(text) ?? new JsonObject();
        var args = arguments as JsonObject ?? new JsonObject();

        return name switch
        {
            "approvePlugin" or "enablePlugin" => new JsonObject { ["ok"] = false, ["error"] = "Plugin approval requires explicit user consent." },
            "createPlugin" => CreatePluginFromTool(args),
            "writePluginFile" => WritePluginFile(
                Json.Str(Json.Get(args, "pluginId")),
                Json.Str(Json.Get(args, "path")),
                Json.Str(Json.Get(args, "contents")))
                ? new JsonObject { ["ok"] = true }
                : new JsonObject { ["ok"] = false, ["error"] = LastPluginError },
            "validatePlugin" => ValidatePlugin(Json.Str(Json.Get(args, "pluginId"))),
            "rescanPlugins" => RescanFromTool(),
            _ => new JsonObject { ["ok"] = false, ["error"] = "Unknown plugin tool: " + name }
        };
    }

    private JsonObject RescanFromTool()
    {
        RescanPlugins();
        return new JsonObject { ["ok"] = true };
    }

    private JsonObject CreatePluginFromTool(JsonObject args)
    {
        var id = Json.Str(Json.Get(args, "id"));
        var ok = CreatePlugin(id, Json.Str(Json.Get(args, "name")));
        return new JsonObject
        {
            ["ok"] = ok,
            ["error"] = ok ? string.Empty : LastPluginError
        };
    }

    public bool CreatePlugin(string id, string name)
    {
        if (!PluginId.IsValid(id)) { SetError("Invalid plugin id."); return false; }
        var dir = Path.Combine(_paths.PluginsDirectory, id);
        if (Directory.Exists(dir)) { SetError("Target already exists."); return false; }
        Directory.CreateDirectory(dir);
        var manifest = new JsonObject
        {
            ["schemaVersion"] = 1,
            ["sdkApiVersion"] = "0.1",
            ["id"] = id,
            ["name"] = name.Length == 0 ? id : name,
            ["version"] = "1.0.0",
            ["description"] = "Describe your plugin here.",
            ["author"] = "Templnote",
            ["category"] = "theme",
            ["dependencies"] = new JsonArray(),
            ["capabilities"] = new JsonObject(),
            ["settings"] = new JsonObject { ["component"] = "Settings.qml", ["defaults"] = new JsonObject() },
            ["agentCreated"] = true
        };
        File.WriteAllText(Path.Combine(dir, "manifest.json"), Json.Serialize(manifest));
        RescanPlugins();
        PluginNeedsApproval?.Invoke(id);
        return true;
    }

    public bool WritePluginFile(string id, string relativePath, string contents)
    {
        if (!_manifests.TryGetValue(id, out var manifest) || !NeedsApproval(id))
        {
            SetError("Plugin must be agent-authored, unapproved and disabled.");
            return false;
        }
        if (string.IsNullOrEmpty(relativePath) || Path.IsPathRooted(relativePath) ||
            relativePath.Split('/', '\\').Any(p => p == ".."))
        {
            SetError("Unsafe plugin file path.");
            return false;
        }
        var ext = Path.GetExtension(relativePath).TrimStart('.').ToLowerInvariant();
        if (ext is not ("qml" or "json" or "js" or "mjs" or "txt" or "svg" or "frag"))
        {
            SetError("Unsupported plugin file type.");
            return false;
        }
        if (string.Equals(Path.GetFileName(relativePath), "manifest.json", StringComparison.OrdinalIgnoreCase))
        {
            SetError("Cannot overwrite plugin manifest.json.");
            return false;
        }
        var dir = _pluginDirs.TryGetValue(id, out var dirs) && dirs.Count > 0 ? dirs[0] : string.Empty;
        if (dir.Length == 0) { SetError("Unknown plugin."); return false; }
        var target = Path.GetFullPath(Path.Combine(dir, relativePath));
        var canonicalBase = new DirectoryInfo(dir).FullName;
        if (!target.StartsWith(canonicalBase + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase))
        {
            SetError("Plugin file path escapes the plugin directory.");
            return false;
        }
        if (HasReparsePointInPath(canonicalBase, target))
        {
            SetError("Plugin file path traverses a symlink or junction.");
            return false;
        }
        Directory.CreateDirectory(Path.GetDirectoryName(target)!);
        File.WriteAllText(target, contents);
        RescanPlugins();
        return true;
    }

    private static bool HasReparsePointInPath(string baseDir, string target)
    {
        var current = Path.GetDirectoryName(target);
        while (!string.IsNullOrEmpty(current) && current.Length >= baseDir.Length)
        {
            if (Directory.Exists(current))
            {
                var info = new DirectoryInfo(current);
                if (info.Attributes.HasFlag(FileAttributes.ReparsePoint) || info.LinkTarget is not null)
                    return true;
            }
            if (string.Equals(current, baseDir, StringComparison.OrdinalIgnoreCase)) break;
            current = Path.GetDirectoryName(current);
        }
        if (File.Exists(target))
        {
            var fileInfo = new FileInfo(target);
            if (fileInfo.Attributes.HasFlag(FileAttributes.ReparsePoint) || fileInfo.LinkTarget is not null)
                return true;
        }
        return false;
    }
}
