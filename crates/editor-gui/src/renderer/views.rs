//! View-model structs passed from the app layer (`main.rs`) into the
//! renderer each frame: plain data, no behaviour.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarAction {
    ToggleLeft,
    ToggleRight,
    Back,
    Forward,
    Reload,
}

/// Bottom status bar content (word count, block kind, zoom, ...).
pub struct StatusView {
    pub left: String,
    pub right: String,
    pub version: u64,
    /// Whether the settings popup is open (gear button highlighted).
    pub settings_open: bool,
}

/// Settings popup rows: (label, current value) pairs.
pub struct SettingsView {
    pub rows: Vec<(String, String)>,
    pub selected: usize,
    pub version: u64,
    /// Fractional selected row (slides between rows).
    pub sel_y: f32,
    /// Fade alpha (0..=1) and rise offset for the open animation.
    pub alpha: f32,
    pub y_offset: f32,
    /// Open font dropdown for a settings row, if any.
    pub dropdown: Option<FontDropdownView>,
    /// (row index, level 0..=1) of the graphical Blur slider, if any.
    pub blur: Option<(usize, f32)>,
}

/// Visible window of a font dropdown list.
pub struct FontDropdownView {
    /// Settings row the dropdown is anchored to.
    pub row_index: usize,
    /// Visible option labels (window of the full list).
    pub options: Vec<String>,
    /// Selected option index within the visible window.
    pub selected_in_window: usize,
    /// Fractional selected option within the window (slides).
    pub sel_y: f32,
    /// Open-animation fade (0..=1) and grow-down progress.
    pub alpha: f32,
    pub grow: f32,
}

pub struct ToolbarView {
    pub left_open: bool,
    pub right_open: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub version: u64,
}

pub struct SidebarRowView {
    pub node_id: String,
    pub label: String,
    pub depth: usize,
    pub y: f32,
    pub selected: bool,
    /// Lucide icon name drawn before the label, if any.
    pub icon: Option<&'static str>,
    /// Expand/collapse chevron state: Some(true) = expanded (down).
    /// Shown in place of the kind icon while the row is hovered.
    pub chevron_down: Option<bool>,
    /// Chevron flip progress: 0 = right, 1 = down (crossfades the
    /// two chevron icons while a folder expands/collapses).
    pub chevron_p: f32,
    /// Mouse is over this row (set by the app each frame).
    pub hovered: bool,
    /// Accordion animation: fade alpha and vertical offset.
    pub alpha: f32,
    pub y_offset: f32,
    /// Hover reveal progress (0..=1) for the icon crossfade/tint.
    pub hover_p: f32,
}

pub struct SidebarView {
    pub open: bool,
    pub width: f32,
    pub focused: bool,
    pub version: u64,
    /// Animated selected-row highlight y (screen coords).
    pub selected_y: Option<f32>,
    pub rows: Vec<SidebarRowView>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelSide {
    Left,
    Right,
}

pub struct RightPanelView {
    pub open: bool,
    pub width: f32,
    pub focused: bool,
    pub version: u64,
    /// Animated selected-row highlight y (screen coords).
    pub selected_y: Option<f32>,
    pub rows: Vec<SidebarRowView>,
}

pub struct SwitcherView {
    pub query: String,
    pub rows: Vec<String>,
    pub selected: usize,
    pub version: u64,
    /// Fractional selected row within the window (slides).
    pub sel_y: f32,
    pub alpha: f32,
    pub y_offset: f32,
}

pub struct SlashView {
    pub query: String,
    pub rows: Vec<String>,
    pub selected: usize,
    pub version: u64,
    /// Fractional selected row within the window (slides).
    pub sel_y: f32,
    pub alpha: f32,
    pub y_offset: f32,
}

/// Table-block cell focus/edit state for the renderer.
#[derive(Debug, Clone)]
pub struct TableFocusView {
    pub block_index: usize,
    pub row: usize,
    pub col: usize,
    /// (text, caret byte offset) while a cell edit is active.
    pub editing: Option<(String, usize)>,
}

pub struct DatabaseView {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub selected: (usize, usize),
    pub editing: Option<String>,
    pub scroll_x: f32,
    pub scroll_y: f32,
    pub version: u64,
    /// Fractional selected cell column/row (border slides between cells).
    pub sel_col_frac: f32,
    pub sel_row_frac: f32,
    /// Cell-editor fade (0..=1) while an edit is open/closing.
    pub editor_alpha: f32,
    /// Just-added row animation: (row index, alpha, y_offset).
    pub new_row: Option<(usize, f32, f32)>,
}

/// Emoji picker grid geometry (shared by app + renderer).
pub const EMOJI_COLS: usize = 13;
pub const EMOJI_VISIBLE_ROWS: usize = 6;

/// Emoji picker popup content (visible window of the filtered list).
pub struct EmojiView {
    pub query: String,
    pub cells: Vec<String>,
    /// Fractional selected cell within the visible window (slides).
    pub sel_frac: f32,
    pub version: u64,
    pub alpha: f32,
    pub y_offset: f32,
}
