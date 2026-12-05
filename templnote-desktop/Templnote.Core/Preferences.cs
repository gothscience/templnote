using System.ComponentModel;
using System.Runtime.CompilerServices;
using System.Text.Json.Nodes;
using Templnote.Engine;

namespace Templnote.Core;

/// <summary>
/// Behavioural preferences ported from qml/Preferences.qml. Persisted in the
/// app config directory and applied at startup.
/// </summary>
public sealed class Preferences : INotifyPropertyChanged
{
    private static readonly string PathValue = System.IO.Path.Combine(
        AppPaths.ConfigDirectory(), "preferences.json");

    public static Preferences Instance { get; } = Load();

    public event PropertyChangedEventHandler? PropertyChanged;
    public event Action? Changed;

    private string _fontFamily = "Sans";
    private string _sansFont = string.Empty;
    private string _serifFont = string.Empty;
    private string _codeFont = string.Empty;
    private string _lineWidth = "Narrow";
    private int _columnCount = 2;
    private bool _restoreLastSession = false;
    private string _lastDocumentPath = string.Empty;
    private bool _expandExplorerOnLaunch = true;
    private bool _typewriterAiEdits = true;
    private bool _spellCheckEnabled = true;
    private string _settingsActiveSection = string.Empty;
    private bool _showBlockDebugBorders;
    private string _theme = string.Empty;
    private string _wallpaperPath = string.Empty;
    private string _backgroundGradient = string.Empty;
    private bool _navPaneCollapsed;
    private bool _reduceMotion;
    private string _pageTransitionStyle = "Overlay";
    private string _graphViewStyle = "Topographical";
    private float _graphCenterGravity = 0f;
    private float _pageSurfaceOpacity = 0.75f;
    private float _backgroundGrain = 0.30f;
    private float _explorerSplitRatio = 0.65f;
    private float _uiFontSize = 15f;
    private float _editorFontSize = 17f;

    public string FontFamily
    {
        get => _fontFamily;
        set => Set(ref _fontFamily, NormalizeFont(value));
    }

    public string SansFont
    {
        get => _sansFont;
        set => Set(ref _sansFont, value?.Trim() ?? string.Empty);
    }

    public string SerifFont
    {
        get => _serifFont;
        set => Set(ref _serifFont, value?.Trim() ?? string.Empty);
    }

    public string CodeFont
    {
        get => _codeFont;
        set => Set(ref _codeFont, value?.Trim() ?? string.Empty);
    }

    public const string SansFontDefault = "Segoe UI";
    public const string SerifFontDefault = "Georgia";
    public const string CodeFontDefault = "Consolas";

    /// <summary>
    /// The detected Windows default UI font family. The app sets this at
    /// startup from the system message font; it is the effective UI font
    /// whenever no explicit sans font is stored.
    /// </summary>
    public static string SystemDefaultFontFamily { get; set; } = SansFontDefault;

    public string ResolveFontFamily(string choice) => choice switch
    {
        "Mono" => ResolveCodeFont(),
        "Serif" => NormalizeStoredFont(_serifFont, SerifFontDefault),
        _ => NormalizeStoredFont(_sansFont, SystemDefaultFontFamily)
    };

    public string ResolveCodeFont() => NormalizeStoredFont(_codeFont, CodeFontDefault);

    /// <summary>
    /// The font used for editor text without an explicit per-page style:
    /// the Editor Font setting when one is stored, otherwise the Sans/UI font.
    /// </summary>
    public string ResolveEditorFontFamily() =>
        !string.IsNullOrWhiteSpace(NormalizeStoredFont(_serifFont, string.Empty))
            ? ResolveFontFamily("Serif")
            : ResolveFontFamily(FontFamily);

    /// <summary>
    /// Returns a stored font choice ready for DirectWrite. Empty means the
    /// slot default; values saved while bundled fonts shipped (ms-appx paths
    /// or .ttf/.otf references) point at deleted files, so they also fall
    /// back to the slot default.
    /// </summary>
    private static string NormalizeStoredFont(string? value, string fallback)
    {
        if (string.IsNullOrWhiteSpace(value)) return fallback;
        var v = value.Trim();
        if (v.Contains("ms-appx", StringComparison.OrdinalIgnoreCase)
            || v.Contains(".ttf", StringComparison.OrdinalIgnoreCase)
            || v.Contains(".otf", StringComparison.OrdinalIgnoreCase))
            return fallback;
        var hash = v.LastIndexOf('#');
        return hash >= 0 ? v[(hash + 1)..].Trim() : v;
    }

    private readonly List<string> _recentFonts = new();

    /// <summary>Most recently chosen font families, newest first (max 5).</summary>
    public IReadOnlyList<string> RecentFonts => _recentFonts;

    public void AddRecentFont(string? name)
    {
        var normalized = NormalizeStoredFont(name, string.Empty);
        if (string.IsNullOrWhiteSpace(normalized)) return;
        _recentFonts.RemoveAll(f => string.Equals(f, normalized, StringComparison.OrdinalIgnoreCase));
        _recentFonts.Insert(0, normalized);
        if (_recentFonts.Count > 5)
            _recentFonts.RemoveRange(5, _recentFonts.Count - 5);
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(RecentFonts)));
        Changed?.Invoke();
        ScheduleSave();
    }

    public string LineWidth
    {
        get => _lineWidth;
        set => Set(ref _lineWidth, value == "Wide" ? "Wide" : "Narrow");
    }

    public int ColumnCount
    {
        get => _columnCount;
        set => Set(ref _columnCount, Math.Clamp(value, 2, 5));
    }

    public bool RestoreLastSession
    {
        get => _restoreLastSession;
        set => Set(ref _restoreLastSession, value);
    }

    public string LastDocumentPath
    {
        get => _lastDocumentPath;
        set => Set(ref _lastDocumentPath, value ?? string.Empty);
    }

    public bool ExpandExplorerOnLaunch
    {
        get => _expandExplorerOnLaunch;
        set => Set(ref _expandExplorerOnLaunch, value);
    }

    /// <summary>Animate AI document edits in a typewriter manner.</summary>
    public bool TypewriterAiEdits
    {
        get => _typewriterAiEdits;
        set => Set(ref _typewriterAiEdits, value);
    }

    /// <summary>Underline misspelled words in the editor (Windows spellchecker).</summary>
    public bool SpellCheckEnabled
    {
        get => _spellCheckEnabled;
        set => Set(ref _spellCheckEnabled, value);
    }

    public string SettingsActiveSection
    {
        get => _settingsActiveSection;
        set => Set(ref _settingsActiveSection, value ?? string.Empty);
    }

    /// <summary>Debug-only: draw a border around the currently focused block.</summary>
    public bool ShowBlockDebugBorders
    {
        get => _showBlockDebugBorders;
        set => Set(ref _showBlockDebugBorders, value);
    }

    /// <summary>Active theme scheme key; empty means the Fluent default.</summary>
    public string Theme
    {
        get => _theme;
        set => Set(ref _theme, value ?? string.Empty);
    }

    /// <summary>Optional path to a custom wallpaper image on the main surface.</summary>
    public string WallpaperPath
    {
        get => _wallpaperPath;
        set => Set(ref _wallpaperPath, value ?? string.Empty);
    }

    /// <summary>Optional preset key for a translucent gradient on the main surface.</summary>
    public string BackgroundGradient
    {
        get => _backgroundGradient;
        set => Set(ref _backgroundGradient, value ?? string.Empty);
    }

    /// <summary>Whether the navigation rail is collapsed into the caption bar.</summary>
    public bool NavPaneCollapsed
    {
        get => _navPaneCollapsed;
        set => Set(ref _navPaneCollapsed, value);
    }

    /// <summary>Disables custom UI animations and snaps transitions immediately.</summary>
    public bool ReduceMotion
    {
        get => _reduceMotion;
        set => Set(ref _reduceMotion, value);
    }

    /// <summary>Page switching animation style: DepthZoom, Overlay, or Cube3D.</summary>
    public string PageTransitionStyle
    {
        get => _pageTransitionStyle;
        set => Set(ref _pageTransitionStyle, NormalizeTransitionStyle(value));
    }

    /// <summary>Graph view visual style: Topographical, Constellation, or Tree.</summary>
    public string GraphViewStyle
    {
        get => _graphViewStyle;
        set => Set(ref _graphViewStyle, NormalizeGraphViewStyle(value));
    }

    /// <summary>Center gravity strength in the Graph view (-1.000 to 1.000).</summary>
    public float GraphCenterGravity
    {
        get => _graphCenterGravity;
        set => Set(ref _graphCenterGravity, Math.Clamp(value, -1f, 1f));
    }

    public float PageSurfaceOpacity
    {
        get => _pageSurfaceOpacity;
        set => Set(ref _pageSurfaceOpacity, Math.Clamp(value, 0f, 1f));
    }

    public float BackgroundGrain
    {
        get => _backgroundGrain;
        set => Set(ref _backgroundGrain, Math.Clamp(value, 0f, 1f));
    }

    public float ExplorerSplitRatio
    {
        get => _explorerSplitRatio;
        set => Set(ref _explorerSplitRatio, Math.Clamp(value, 0.15f, 0.85f));
    }

    /// <summary>
    /// Base UI font size in points (the 13pt default text size). Applied as
    /// effective DPI scaling, so fonts and spacing grow together.
    /// </summary>
    public float UiFontSize
    {
        get => _uiFontSize;
        set => Set(ref _uiFontSize, Math.Clamp(value, 8f, 36f));
    }

    /// <summary>Base editor font size in points; all editor text scales proportionally to it.</summary>
    public float EditorFontSize
    {
        get => _editorFontSize;
        set => Set(ref _editorFontSize, Math.Clamp(value, 8f, 36f));
    }

    /// <summary>UI scale factor derived from <see cref="UiFontSize"/> (13 = 100%).</summary>
    public float UiScale => UiFontSize / 13f;

    /// <summary>Editor scale factor derived from <see cref="EditorFontSize"/> (15 = 100%).</summary>
    public float EditorScale => EditorFontSize / 15f;

    public static string ResolveFont(string preference) => preference switch
    {
        "Mono" => CodeFontDefault,
        "Serif" => SerifFontDefault,
        _ => SystemDefaultFontFamily
    };

    private void Set<T>(ref T field, T value, [CallerMemberName] string? name = null)
    {
        if (EqualityComparer<T>.Default.Equals(field, value)) return;
        field = value;
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));
        Changed?.Invoke();
        ScheduleSave();
    }

    private static Preferences Load()
    {
        var result = new Preferences();
        try
        {
            if (!File.Exists(PathValue)) return result;
            var node = Json.Parse(File.ReadAllText(PathValue)) as JsonObject;
            if (node is null) return result;
            string Str(string key, string fallback)
            {
                var value = Json.Str(Json.Get(node, key));
                return value.Length == 0 ? fallback : value;
            }
            result._fontFamily = NormalizeFont(Str("fontFamily", "Sans"));
            result._sansFont = Str("sansFont", string.Empty);
            result._serifFont = Str("serifFont", string.Empty);
            result._codeFont = Str("codeFont", string.Empty);
            result._lineWidth = Str("lineWidth", "Narrow") == "Wide" ? "Wide" : "Narrow";
            result._columnCount = Math.Clamp(Json.Int(Json.Get(node, "columnCount"), 2), 2, 5);
            result._restoreLastSession = Json.Bool(Json.Get(node, "restoreLastSession"));
            result._lastDocumentPath = Json.Str(Json.Get(node, "lastDocumentPath"));
            result._expandExplorerOnLaunch = Json.Bool(Json.Get(node, "expandExplorerOnLaunch")) || !node.ContainsKey("expandExplorerOnLaunch");
            result._typewriterAiEdits = Json.Bool(Json.Get(node, "typewriterAiEdits")) || !node.ContainsKey("typewriterAiEdits");
            result._spellCheckEnabled = Json.Bool(Json.Get(node, "spellCheckEnabled")) || !node.ContainsKey("spellCheckEnabled");
            result._settingsActiveSection = Json.Str(Json.Get(node, "settingsActiveSection"));
            result._showBlockDebugBorders = Json.Bool(Json.Get(node, "showBlockDebugBorders"));
            result._theme = Json.Str(Json.Get(node, "theme"));
            result._wallpaperPath = Json.Str(Json.Get(node, "wallpaperPath"));
            result._backgroundGradient = Json.Str(Json.Get(node, "backgroundGradient"));
            result._navPaneCollapsed = Json.Bool(Json.Get(node, "navPaneCollapsed"));
            result._reduceMotion = Json.Bool(Json.Get(node, "reduceMotion"));
            result._pageTransitionStyle = NormalizeTransitionStyle(Str("pageTransitionStyle", "Overlay"));
            result._graphViewStyle = NormalizeGraphViewStyle(Str("graphViewStyle", "Topographical"));
            if (Json.Get(node, "graphCenterGravity") is JsonValue gv && gv.TryGetValue<double>(out var gVal))
                result._graphCenterGravity = Math.Clamp((float)gVal, -1f, 1f);
            if (Json.Get(node, "pageSurfaceOpacity") is JsonValue pv && pv.TryGetValue<double>(out var pVal))
                result._pageSurfaceOpacity = Math.Clamp((float)pVal, 0f, 1f);
            else if (Json.Get(node, "editorSurfaceOpacity") is JsonValue ev && ev.TryGetValue<double>(out var eVal))
                result._pageSurfaceOpacity = Math.Clamp((float)eVal, 0f, 1f);
            if (Json.Get(node, "backgroundGrain") is JsonValue bgv && bgv.TryGetValue<double>(out var bgVal))
                result._backgroundGrain = Math.Clamp((float)bgVal, 0f, 1f);
            if (Json.Get(node, "explorerSplitRatio") is JsonValue esv && esv.TryGetValue<double>(out var esVal))
                result._explorerSplitRatio = Math.Clamp((float)esVal, 0.15f, 0.85f);
            if (Json.Get(node, "recentFonts") is JsonArray recent)
            {
                foreach (var item in recent)
                {
                    var name = Json.Str(item);
                    if (!string.IsNullOrWhiteSpace(name))
                        result._recentFonts.Add(name.Trim());
                }
                if (result._recentFonts.Count > 5)
                    result._recentFonts.RemoveRange(5, result._recentFonts.Count - 5);
            }
            if (Json.Get(node, "uiFontScale") is JsonValue uiv && uiv.TryGetValue<double>(out var uiScale))
                result._uiFontSize = Math.Clamp((float)uiScale * 13f, 8f, 36f);
            if (Json.Get(node, "editorFontScale") is JsonValue edv && edv.TryGetValue<double>(out var edScale))
                result._editorFontSize = Math.Clamp((float)edScale * 15f, 8f, 36f);
            if (Json.Get(node, "uiFontSize") is JsonValue uif && uif.TryGetValue<double>(out var uiSize))
                result._uiFontSize = Math.Clamp((float)uiSize, 8f, 36f);
            if (Json.Get(node, "editorFontSize") is JsonValue edf && edf.TryGetValue<double>(out var edSize))
                result._editorFontSize = Math.Clamp((float)edSize, 8f, 36f);
        }
        catch { /* corrupt preferences are ignored and rewritten on next change */ }
        return result;
    }

    private static string NormalizeFont(string value) => value switch
    {
        // "System" is accepted only for old preference files and maps to the
        // app default — no code path falls back to a system font any more.
        "Mono" or "Serif" => value,
        _ => "Sans"
    };

    private static string NormalizeTransitionStyle(string value) => value switch
    {
        "DepthZoom" or "Cube3D" => value,
        _ => "Overlay"
    };

    private static string NormalizeGraphViewStyle(string value) => value switch
    {
        "Constellation" or "Tree" => value,
        _ => "Topographical"
    };

    private readonly object _saveGate = new();
    private CancellationTokenSource? _saveDebounceCts;

    private static readonly System.Text.Json.JsonSerializerOptions SaveJsonOptions = new() { WriteIndented = true };

    private void ScheduleSave()
    {
        CancellationToken token;
        lock (_saveGate)
        {
            _saveDebounceCts?.Cancel();
            _saveDebounceCts?.Dispose();
            _saveDebounceCts = new CancellationTokenSource();
            token = _saveDebounceCts.Token;
        }

        _ = Task.Run(async () =>
        {
            try
            {
                await Task.Delay(250, token);
                if (!token.IsCancellationRequested)
                    Save();
            }
            catch (OperationCanceledException) { }
        }, token);
    }

    private void Save()
    {
        try
        {
            lock (_saveGate)
            {
                var node = new JsonObject
                {
                    ["fontFamily"] = _fontFamily,
                    ["sansFont"] = _sansFont,
                    ["serifFont"] = _serifFont,
                    ["codeFont"] = _codeFont,
                    ["lineWidth"] = _lineWidth,
                    ["columnCount"] = _columnCount,
                    ["restoreLastSession"] = _restoreLastSession,
                    ["lastDocumentPath"] = _lastDocumentPath,
                    ["expandExplorerOnLaunch"] = _expandExplorerOnLaunch,
                    ["typewriterAiEdits"] = _typewriterAiEdits,
                    ["spellCheckEnabled"] = _spellCheckEnabled,
                    ["settingsActiveSection"] = _settingsActiveSection,
                    ["showBlockDebugBorders"] = _showBlockDebugBorders,
                    ["theme"] = _theme,
                    ["wallpaperPath"] = _wallpaperPath,
                    ["backgroundGradient"] = _backgroundGradient,
                    ["navPaneCollapsed"] = _navPaneCollapsed,
                    ["reduceMotion"] = _reduceMotion,
                    ["pageTransitionStyle"] = _pageTransitionStyle,
                    ["graphViewStyle"] = _graphViewStyle,
                    ["graphCenterGravity"] = _graphCenterGravity,
                    ["pageSurfaceOpacity"] = _pageSurfaceOpacity,
                    ["backgroundGrain"] = _backgroundGrain,
                    ["explorerSplitRatio"] = _explorerSplitRatio,
                    ["uiFontSize"] = _uiFontSize,
                    ["editorFontSize"] = _editorFontSize,
                    ["recentFonts"] = new JsonArray(_recentFonts.Select(f => (JsonNode)JsonValue.Create(f)!).ToArray())
                };
                var json = node.ToJsonString(SaveJsonOptions);
                var dir = Path.GetDirectoryName(PathValue);
                if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
                var tmp = PathValue + ".tmp";
                File.WriteAllText(tmp, json);
                File.Move(tmp, PathValue, overwrite: true);
            }
        }
        catch { /* preferences are best-effort */ }
    }
}
