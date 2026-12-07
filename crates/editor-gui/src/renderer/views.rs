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
}

pub struct SidebarView {
    pub open: bool,
    pub width: f32,
    pub focused: bool,
    pub version: u64,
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
    pub rows: Vec<SidebarRowView>,
}

pub struct SwitcherView {
    pub query: String,
    pub rows: Vec<String>,
    pub selected: usize,
    pub version: u64,
}

pub struct SlashView {
    pub query: String,
    pub rows: Vec<String>,
    pub selected: usize,
    pub version: u64,
}

pub struct DatabaseView {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub selected: (usize, usize),
    pub editing: Option<String>,
    pub scroll_x: f32,
    pub scroll_y: f32,
    pub version: u64,
}
