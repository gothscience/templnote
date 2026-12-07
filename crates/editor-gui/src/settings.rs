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
    snow_theme: Option<bool>,
    #[serde(default)]
    background: Option<String>,
    #[serde(default)]
    backdrop_blur: Option<f32>,
}

/// Default font families (bundled in `assets/fonts/`).
pub const DEFAULT_EDITOR_FONT: &str = "Lilex";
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
    /// Trial 3D snow theme (default on for evaluation).
    pub snow_theme: bool,
    /// App background spec: `none` / `gradient:N` / `wallpaper:/path`.
    pub background: String,
    /// Backdrop blur strength 0..=1.
    pub backdrop_blur: f32,
}

/// Opens a link URL with the system opener (http/https/mailto only).
pub(crate) fn open_url(url: &str) {
    if url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:") {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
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

pub(crate) fn load_settings() -> PersistedSettings {
    let parse_panel = |open: bool, item: Option<String>, width: Option<f32>| PanelState {
        open,
        item: item.and_then(|name| PanelItem::from_name(&name)),
        user_width: width.map(|w| clamp_panel_width(w, 280.0)),
    };
    let Ok(text) = std::fs::read_to_string(settings_path()) else {
        return PersistedSettings {
            zoom: 1.0,
            editor_font: DEFAULT_EDITOR_FONT.to_string(),
            ui_font: DEFAULT_UI_FONT.to_string(),
            code_font: DEFAULT_CODE_FONT.to_string(),
            snow_theme: false,
            background: "none".to_string(),
            backdrop_blur: 0.6,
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
        };
    };
    let Ok(settings) = serde_json::from_str::<WindowSettings>(&text) else {
        return PersistedSettings {
            zoom: 1.0,
            editor_font: DEFAULT_EDITOR_FONT.to_string(),
            ui_font: DEFAULT_UI_FONT.to_string(),
            code_font: DEFAULT_CODE_FONT.to_string(),
            snow_theme: false,
            background: "none".to_string(),
            backdrop_blur: 0.6,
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
        };
    };
    PersistedSettings {
        zoom: snap_zoom(settings.zoom.unwrap_or(1.0)),
        editor_font: settings
            .editor_font
            .clone()
            .unwrap_or_else(|| DEFAULT_EDITOR_FONT.to_string()),
        ui_font: settings
            .ui_font
            .clone()
            .unwrap_or_else(|| DEFAULT_UI_FONT.to_string()),
        code_font: settings
            .code_font
            .clone()
            .unwrap_or_else(|| DEFAULT_CODE_FONT.to_string()),
        snow_theme: settings.snow_theme.unwrap_or(false),
        background: settings
            .background
            .clone()
            .unwrap_or_else(|| "none".to_string()),
        backdrop_blur: settings.backdrop_blur.unwrap_or(0.6).clamp(0.0, 1.0),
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
        && std::fs::create_dir_all(parent).is_err()
    {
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
        snow_theme: Some(settings.snow_theme),
        background: Some(settings.background.clone()),
        backdrop_blur: Some(settings.backdrop_blur),
    };
    if let Ok(text) = serde_json::to_string_pretty(&serialized) {
        let _ = std::fs::write(&path, text);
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
