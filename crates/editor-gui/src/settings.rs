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
}

pub struct PersistedSettings {
    pub size: (u32, u32),
    pub left: PanelState,
    pub right: PanelState,
    pub zoom: f32,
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

fn settings_path() -> PathBuf {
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
        zoom: clamp_zoom(settings.zoom.unwrap_or(1.0)),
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
    };
    if let Ok(text) = serde_json::to_string_pretty(&serialized) {
        let _ = std::fs::write(&path, text);
    }
}
