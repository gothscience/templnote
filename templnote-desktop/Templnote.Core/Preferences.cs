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

    public const string SansFontDefault = "ms-appx:///Assets/Fonts/Geist-Regular.ttf#Geist";
    public const string SerifFontDefault = "ms-appx:///Assets/Fonts/Merriweather-Regular.ttf#Merriweather 48pt";
    public const string CodeFontDefault = "ms-appx:///Assets/Fonts/CascadiaCode-Regular.otf#Cascadia Code";

    public string ResolveFontFamily(string choice) => choice switch
    {
        "Mono" => ResolveCodeFont(),
        "Serif" => !string.IsNullOrWhiteSpace(_serifFont) ? _serifFont : ResolveFont("Serif"),
        _ => !string.IsNullOrWhiteSpace(_sansFont) ? _sansFont : ResolveFont("Sans")
    };

    public string ResolveCodeFont() =>
        !string.IsNullOrWhiteSpace(_codeFont) ? _codeFont : ResolveFont("Mono");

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

    public static string ResolveFont(string preference) => preference switch
    {
        "Mono" => CodeFontDefault,
        "Serif" => SerifFontDefault,
        _ => SansFontDefault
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
                    ["explorerSplitRatio"] = _explorerSplitRatio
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
