//! Persisted settings: window size, panel layout, and zoom level,
//! stored as JSON under the XDG config directory.

use super::{
    DEFAULT_WINDOW_HEIGHT, DEFAULT_WINDOW_WIDTH, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, PanelItem,
    PanelState,
};
use std::path::Path;
use std::path::PathBuf;

fn default_left_item() -> Option<String> {
    Some("file_explorer".to_owned())
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct WindowSettings {
    width: u32,
    height: u32,
    #[serde(default)]
    left_open: bool,
    #[serde(default = "default_left_item")]
    left_item: Option<String>,
    #[serde(default)]
    left_width: Option<f32>,
    #[serde(default)]
    right_open: bool,
    #[serde(default)]
    right_item: Option<String>,
    #[serde(default)]
    right_width: Option<f32>,
    #[serde(default)]
    zoom: Option<f32>,
    #[serde(default)]
    editor_font: Option<String>,
    #[serde(default)]
    ui_font: Option<String>,
    #[serde(default)]
    code_font: Option<String>,
    #[serde(default)]
    editor_font_size: Option<f32>,
    #[serde(default)]
    snow_theme: Option<bool>,
    #[serde(default)]
    background: Option<String>,
    #[serde(default)]
    backdrop_blur: Option<f32>,
    #[serde(default)]
    debug_borders: Option<bool>,
    /// Theme preset id (see `renderer::themes`); absent →
    /// `"default-dark"` (swapped to `"default-light"` in Light mode).
    #[serde(default)]
    theme: Option<String>,
    /// Appearance mode: `"light"` / `"dark"` / `"system"`.
    /// Absent (older configs) defaults to `"system"`.
    #[serde(default)]
    theme_mode: Option<String>,
    #[serde(default = "default_true")]
    ruled_lines: bool,
    #[serde(default = "default_true")]
    line_numbers: bool,
}

fn default_true() -> bool {
    true
}

/// Appearance mode (Settings → Appearance). The resolved
/// light/dark family filters which theme presets the Theme row
/// cycles and swaps the current preset to its same-family twin
/// when the resolved family changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    Light,
    Dark,
    #[default]
    System,
}

impl ThemeMode {
    pub fn name(&self) -> &'static str {
        match self {
            ThemeMode::Light => "light",
            ThemeMode::Dark => "dark",
            ThemeMode::System => "system",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "light" => Some(ThemeMode::Light),
            "dark" => Some(ThemeMode::Dark),
            "system" => Some(ThemeMode::System),
            _ => None,
        }
    }

    /// Display name for the Settings Appearance row value.
    pub fn display_name(&self) -> &'static str {
        match self {
            ThemeMode::Light => "Light",
            ThemeMode::Dark => "Dark",
            ThemeMode::System => "System",
        }
    }

    /// Cycle Light → Dark → System (forward) or reverse.
    pub fn cycle(&self, forward: bool) -> Self {
        let all = [ThemeMode::Light, ThemeMode::Dark, ThemeMode::System];
        let cur = all.iter().position(|m| m == self).unwrap_or(2);
        let next = if forward {
            (cur + 1) % all.len()
        } else {
            (cur + all.len() - 1) % all.len()
        };
        all[next]
    }
}

/// Default font families (bundled in `assets/fonts/`).
pub const DEFAULT_EDITOR_FONT: &str = "Charter";

/// Word-style editor size ladder (points); persisted sizes snap to it.
pub const EDITOR_SIZE_LADDER: [f32; 12] = [
    9.0, 10.0, 11.0, 12.0, 14.0, 16.0, 18.0, 20.0, 24.0, 28.0, 32.0, 36.0,
];
/// Default editor body size in points.
pub const DEFAULT_EDITOR_SIZE_PT: f32 = 11.0;

/// Snaps a point size to the nearest ladder step (clamped to the ends).
pub fn snap_editor_size(pt: f32) -> f32 {
    EDITOR_SIZE_LADDER
        .iter()
        .copied()
        .min_by(|a, b| {
            (a - pt)
                .abs()
                .partial_cmp(&(b - pt).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .unwrap_or(DEFAULT_EDITOR_SIZE_PT)
}
pub const DEFAULT_UI_FONT: &str = "IBM Plex Sans";
pub const DEFAULT_CODE_FONT: &str = "Lilex";

pub struct PersistedSettings {
    pub size: (u32, u32),
    pub left: PanelState,
    pub right: PanelState,
    pub zoom: f32,
    pub editor_font: String,
    pub ui_font: String,
    pub code_font: String,
    /// Editor body font size in points (Word-style ladder).
    pub editor_font_size: f32,
    /// Trial 3D snow theme (default off).
    pub snow_theme: bool,
    /// App background spec: `none` / `gradient:N` / `wallpaper:/path`.
    pub background: String,
    /// Backdrop blur strength 0..=1.
    pub backdrop_blur: f32,
    /// Debug block borders overlay (Settings row, persisted).
    pub debug_borders: bool,
    /// Theme preset id (see renderer::themes registry): bundles
    /// a palette with its native background. Absent in older
    /// configs → "default-dark" (twinned to "default-light" in
    /// Light mode / on a light OS preference).
    pub theme_preset: String,
    /// Appearance mode filtering presets by light/dark family.
    /// Absent in older configs → System (follow the OS portal).
    pub theme_mode: ThemeMode,
    pub ruled_lines: bool,
    pub line_numbers: bool,
}

/// Extensions that must never reach the system opener as-is: a
/// crafted attachment/library file named e.g. `x.desktop` or
/// `run.sh` would otherwise execute or install on open. Staged
/// copies get a `.bin` suffix instead; in-place library files
/// are refused outright.
pub(crate) fn executable_extension_denied(path: &Path) -> bool {
    const DENIED: &[&str] = &[
        "desktop", "sh", "bash", "zsh", "fish", "csh", "ksh", "ps1", "bat", "cmd", "com", "exe",
        "msi", "scr", "pif", "jar", "war", "app", "workflow", "dmg", "pkg", "deb", "rpm", "run",
        "py", "pl", "rb", "js", "jse", "vbs", "vbe", "wsf", "wsh", "hta", "reg", "lnk", "url",
        "gadget", "sct", "ins", "isp", "mde", "msc", "msp", "mst", "vb",
    ];
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    DENIED.contains(&ext.as_str())
}

/// Opens a link URL with the system opener (http/https/mailto only).
pub(crate) fn open_url(url: &str) {
    // Scheme allowlist (case-sensitive: fails closed) plus
    // rejection of control/whitespace/quote/backslash/backtick
    // characters and absurd lengths, so arbitrary strings from
    // document link fields cannot smuggle surprises into
    // downstream desktop handlers. Passed as a single argv (no
    // shell) — these checks are defense in depth.
    let scheme_ok =
        url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:");
    let clean = url.len() <= 4096
        && !url.chars().any(|c| {
            c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`' | '\\')
        });
    if scheme_ok
        && clean
        && let Err(e) = std::process::Command::new("xdg-open").arg(url).spawn()
    {
        eprintln!("Failed to open URL: {e}");
    }
}

pub(crate) fn clamp_zoom(zoom: f32) -> f32 {
    if zoom.is_finite() && zoom > 0.0 {
        zoom.clamp(0.5, 3.0)
    } else {
        1.0
    }
}

/// Discrete zoom levels shared by every zoom entry point (keyboard,
/// wheel, settings row) so steps are consistent and reversible and
/// 100% is always a real stop.
pub const ZOOM_LADDER: &[f32] = &[
    0.50, 0.67, 0.75, 0.80, 0.90, 1.00, 1.10, 1.25, 1.50, 1.75, 2.00, 2.50, 3.00,
];

/// Snaps an arbitrary zoom value to the nearest ladder step.
pub(crate) fn snap_zoom(zoom: f32) -> f32 {
    let zoom = clamp_zoom(zoom);
    ZOOM_LADDER
        .iter()
        .min_by(|a, b| {
            (**a - zoom)
                .abs()
                .partial_cmp(&(**b - zoom).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .copied()
        .unwrap_or(1.0)
}

pub(crate) fn settings_path() -> PathBuf {
    let config_dir = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|home| Path::new(&home).join(".config"))
        })
        .unwrap_or_else(|| PathBuf::from(".config"));
    config_dir.join("templnote").join("settings.json")
}

pub(crate) fn clamp_panel_width(width: f32, fallback: f32) -> f32 {
    if width.is_finite() && width > 0.0 {
        width.clamp(180.0, 1000.0)
    } else {
        fallback
    }
}

fn default_settings() -> PersistedSettings {
    PersistedSettings {
        zoom: 1.0,
        editor_font: DEFAULT_EDITOR_FONT.to_string(),
        ui_font: DEFAULT_UI_FONT.to_string(),
        code_font: DEFAULT_CODE_FONT.to_string(),
        editor_font_size: DEFAULT_EDITOR_SIZE_PT,
        snow_theme: false,
        background: "none".to_string(),
        backdrop_blur: 0.6,
        debug_borders: false,
        theme_preset: "default-dark".to_string(),
        theme_mode: ThemeMode::System,
        ruled_lines: true,
        line_numbers: true,
        size: (DEFAULT_WINDOW_WIDTH, DEFAULT_WINDOW_HEIGHT),
        left: PanelState {
            open: false,
            item: Some(PanelItem::FileExplorer),
            user_width: None,
        },
        right: PanelState {
            open: false,
            item: None,
            user_width: None,
        },
    }
}

pub(crate) fn load_settings() -> PersistedSettings {
    let parse_panel = |open: bool, item: Option<String>, width: Option<f32>| PanelState {
        open,
        item: item.and_then(|name| PanelItem::from_name(&name)),
        user_width: width.map(|w| clamp_panel_width(w, 280.0)),
    };
    // Bounded read (settings file is tiny; a corrupt/huge file
    // must not allocate unboundedly here).
    let text = {
        use std::io::Read;
        let mut buf = Vec::new();
        match std::fs::File::open(settings_path()) {
            Ok(mut f) => {
                let _ = f.by_ref().take(1024 * 1024 + 1).read_to_end(&mut buf);
                String::from_utf8_lossy(&buf).into_owned()
            }
            Err(_) => return default_settings(),
        }
    };
    let Ok(settings) = serde_json::from_str::<WindowSettings>(&text) else {
        eprintln!(
            "Settings file {} is corrupt or oversized; using defaults (file left untouched until next save)",
            settings_path().display()
        );
        return default_settings();
    };
    // One-time migration: installs predating the size setting that
    // still carry the old Lilex editor default move to the serif
    // reading default (Lilex remains the code font).
    let editor_font = settings
        .editor_font
        .clone()
        .unwrap_or_else(|| DEFAULT_EDITOR_FONT.to_string());
    let editor_font = if editor_font == "Source Serif 4"
        && settings
            .editor_font_size
            .is_none_or(|pt| snap_editor_size(pt) == DEFAULT_EDITOR_SIZE_PT)
    {
        // Source Serif 4 was the editor default only briefly; the
        // default is now Charter (an explicit Source Serif choice at
        // a non-default size is preserved).
        DEFAULT_EDITOR_FONT.to_string()
    } else if settings.editor_font_size.is_none() && editor_font == "Lilex" {
        DEFAULT_EDITOR_FONT.to_string()
    } else {
        editor_font
    };
    PersistedSettings {
        zoom: snap_zoom(settings.zoom.unwrap_or(1.0)),
        editor_font,
        ui_font: settings
            .ui_font
            .clone()
            .unwrap_or_else(|| DEFAULT_UI_FONT.to_string()),
        code_font: settings
            .code_font
            .clone()
            .unwrap_or_else(|| DEFAULT_CODE_FONT.to_string()),
        editor_font_size: settings
            .editor_font_size
            .map(snap_editor_size)
            .unwrap_or(DEFAULT_EDITOR_SIZE_PT),
        snow_theme: settings.snow_theme.unwrap_or(false),
        background: settings
            .background
            .clone()
            .unwrap_or_else(|| "none".to_string()),
        backdrop_blur: settings.backdrop_blur.unwrap_or(0.6).clamp(0.0, 1.0),
        debug_borders: settings.debug_borders.unwrap_or(false),
        // Legacy/absent theme values migrate via the registry
        // normalizer (absent/unknown → "default-dark", the default).
        theme_preset: crate::renderer::themes::normalize_preset_id(settings.theme.as_deref()),
        theme_mode: ThemeMode::from_name(settings.theme_mode.as_deref().unwrap_or_default())
            .unwrap_or_default(),
        ruled_lines: settings.ruled_lines,
        line_numbers: settings.line_numbers,
        size: (
            settings.width.max(MIN_WINDOW_WIDTH),
            settings.height.max(MIN_WINDOW_HEIGHT),
        ),
        left: parse_panel(settings.left_open, settings.left_item, settings.left_width),
        right: parse_panel(
            settings.right_open,
            settings.right_item,
            settings.right_width,
        ),
    }
}

pub(crate) fn save_settings(settings: &PersistedSettings) {
    let path = settings_path();
    if let Some(parent) = path.parent()
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        eprintln!("Failed to create settings dir {}: {e}", parent.display());
        return;
    }
    let serialized = WindowSettings {
        width: settings.size.0.max(MIN_WINDOW_WIDTH),
        height: settings.size.1.max(MIN_WINDOW_HEIGHT),
        left_open: settings.left.open,
        left_item: settings.left.item.map(|item| item.name().to_owned()),
        left_width: settings.left.user_width,
        right_open: settings.right.open,
        right_item: settings.right.item.map(|item| item.name().to_owned()),
        right_width: settings.right.user_width,
        zoom: Some(clamp_zoom(settings.zoom)),
        editor_font: Some(settings.editor_font.clone()),
        ui_font: Some(settings.ui_font.clone()),
        code_font: Some(settings.code_font.clone()),
        editor_font_size: Some(settings.editor_font_size),
        snow_theme: Some(settings.snow_theme),
        background: Some(settings.background.clone()),
        backdrop_blur: Some(settings.backdrop_blur),
        debug_borders: Some(settings.debug_borders),
        theme: Some(settings.theme_preset.clone()),
        theme_mode: Some(settings.theme_mode.name().to_string()),
        ruled_lines: settings.ruled_lines,
        line_numbers: settings.line_numbers,
    };
    match serde_json::to_string_pretty(&serialized) {
        Ok(text) => {
            let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
            if let Err(e) = std::fs::write(&tmp, text)
                .and_then(|()| std::fs::rename(&tmp, &path))
            {
                let _ = std::fs::remove_file(&tmp);
                eprintln!("Failed to save settings {}: {e}", path.display());
            }
        }
        Err(e) => eprintln!("Failed to serialize settings: {e}"),
    }
}

#[cfg(test)]
mod size_tests {
    use super::{EDITOR_SIZE_LADDER, snap_editor_size};

    #[test]
    fn snap_editor_size_picks_nearest_ladder_step() {
        assert_eq!(snap_editor_size(11.0), 11.0);
        assert_eq!(snap_editor_size(11.4), 11.0);
        assert_eq!(snap_editor_size(13.2), 14.0);
        assert_eq!(snap_editor_size(4.0), 9.0);
        assert_eq!(snap_editor_size(99.0), 36.0);
        assert!(EDITOR_SIZE_LADDER.contains(&11.0));
    }
}

#[cfg(test)]
mod zoom_tests {
    use super::{ZOOM_LADDER, snap_zoom};

    #[test]
    fn snap_zoom_picks_nearest_ladder_step() {
        // The historical drift value from mixed step factors.
        assert_eq!(snap_zoom(1.0514812), 1.10);
        assert_eq!(snap_zoom(1.0), 1.0);
        assert_eq!(snap_zoom(1.04), 1.0);
        assert_eq!(snap_zoom(0.4), 0.5);
        assert_eq!(snap_zoom(9.0), 3.0);
        assert!(ZOOM_LADDER.contains(&1.0));
    }
}

#[cfg(test)]
mod theme_mode_tests {
    use super::ThemeMode;

    #[test]
    fn names_and_defaults() {
        assert_eq!(ThemeMode::default(), ThemeMode::System);
        assert_eq!(ThemeMode::from_name("light"), Some(ThemeMode::Light));
        assert_eq!(ThemeMode::from_name("Dark"), Some(ThemeMode::Dark));
        assert_eq!(ThemeMode::from_name("system"), Some(ThemeMode::System));
        assert_eq!(ThemeMode::from_name(""), None);
        assert_eq!(ThemeMode::from_name("sepia"), None);
        assert_eq!(ThemeMode::Light.name(), "light");
    }

    #[test]
    fn cycle_wraps_both_directions() {
        assert_eq!(ThemeMode::Light.cycle(true), ThemeMode::Dark);
        assert_eq!(ThemeMode::Dark.cycle(true), ThemeMode::System);
        assert_eq!(ThemeMode::System.cycle(true), ThemeMode::Light);
        assert_eq!(ThemeMode::Light.cycle(false), ThemeMode::System);
        assert_eq!(ThemeMode::System.cycle(false), ThemeMode::Dark);
    }

    #[test]
    fn default_theme_is_default_dark_light_twin() {
        let defaults = super::default_settings();
        assert_eq!(defaults.theme_mode, ThemeMode::System);
        assert_eq!(defaults.theme_preset, "default-dark");
    }
}
