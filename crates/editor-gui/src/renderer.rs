use crate::Spring;
use editor_core::{
    BlockKind, CalloutKind, CellAlign, Cursor, Document, InlineSpan, NamedColor, TableData,
};
use glyphon::{
    Attrs, Buffer, Cache, Color, Cursor as TextCursor, Family, FontSystem, Metrics, Resolution,
    Shaping, Style, SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer, Viewport, Weight,
};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::num::NonZeroU64;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wgpu::util::DeviceExt as _;
use winit::event_loop::OwnedDisplayHandle;
use winit::window::Window;

mod backdrop;
mod highlight;
mod snow3d;
pub mod themes;
mod views;

use highlight::highlight_code_spans;
pub use views::{
    BlockMenuHit, BlockMenuRowView, BlockMenuView, BlockSubmenuRowView, BlockSubmenuView,
    BufferHit, BufferTabView, CaretStyle, DB_ADD_PROP_W, DB_COL_W, DB_FIRST_COL_W,
    DB_MIN_GHOST_ROWS, DB_ROW_H, DatabaseView, DbColumnView, DbHit, DbHoverView, DbPopoverKind,
    DbPopoverView, EMOJI_COLS, EMOJI_VISIBLE_ROWS, EmojiView, FontDropdownView, HeaderHit,
    HeaderView, HomeDocView, HomeHit, HomeView, InactiveDbView, LinkPopupView, LinkPreviewDatabase,
    LinkPreviewView,
    PaneDocView, PanelHeaderButton, PanelSide, RightPanelView, RowCaret, RowCaretKind, RowPropHit,
    RowPropItemView, RowPropsView, SettingsView, SidebarRowView, SidebarView, SlashView,
    StatusView, SwitcherRowView, SwitcherView, TableFocusView, ToolbarAction, ToolbarView,
    WindowControl,
};

/// Bundled font faces as static slices (zero-copy fontdb sources).
const BUNDLED_FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf"),
    include_bytes!("../assets/fonts/IBMPlexSans-Italic.ttf"),
    include_bytes!("../assets/fonts/IBMPlexSans-Medium.ttf"),
    include_bytes!("../assets/fonts/IBMPlexSans-Bold.ttf"),
    include_bytes!("../assets/fonts/IBMPlexSans-BoldItalic.ttf"),
    include_bytes!("../assets/fonts/Lilex-Regular.ttf"),
    include_bytes!("../assets/fonts/Lilex-Italic.ttf"),
    include_bytes!("../assets/fonts/Lilex-Medium.ttf"),
    include_bytes!("../assets/fonts/Lilex-Bold.ttf"),
    include_bytes!("../assets/fonts/Lilex-BoldItalic.ttf"),
    include_bytes!("../assets/fonts/Charter-Regular.ttf"),
    include_bytes!("../assets/fonts/Charter-Italic.ttf"),
    include_bytes!("../assets/fonts/Charter-Bold.ttf"),
    include_bytes!("../assets/fonts/Charter-BoldItalic.ttf"),
];

const MARGIN_LEFT: f32 = 40.0;
const MARGIN_TOP: f32 = 40.0;
const LEVEL_INDENT: f32 = 28.0;
const DIVIDER_HEIGHT: f32 = 28.0;
pub const SIDEBAR_ROW_H: f32 = 26.0;
/// Height of the panel header row (switcher icons) at the top
/// of each side panel, below the toolbar.
pub const PANEL_HEADER_H: f32 = 36.0;
/// Height of the File Explorer action row (create file/folder
/// icons) directly below the header border, above the tree.
pub const PANEL_ACTION_ROW_H: f32 = 32.0;
pub const TOOLBAR_H: f32 = 52.0;
/// Height of the bottom status bar band (including outer gap).
pub const STATUS_H: f32 = 42.0;
/// Gap around every floating card surface (px).
pub const CARD_GAP: f32 = 8.0;
/// Corner radius of every floating card surface (px).
pub const CARD_RADIUS: f32 = 12.0;
/// Border width of every floating card surface (px).
pub const CARD_BORDER_W: f32 = 1.0;

/// Icon name for a panel item's header switcher button.
fn panel_item_icon(item: crate::PanelItem) -> &'static str {
    match item {
        crate::PanelItem::FileExplorer => "folder",
        crate::PanelItem::Outline => "list-tree",
        crate::PanelItem::Properties => "sliders-horizontal",
        crate::PanelItem::Backlinks => "link-2",
    }
}

/// Icon name for any panel header button (switcher or action).
fn header_button_icon(id: crate::HeaderButtonId) -> &'static str {
    match id {
        crate::HeaderButtonId::Switch(item) => panel_item_icon(item),
        crate::HeaderButtonId::CreateFile => "file-plus",
        crate::HeaderButtonId::CreateFolder => "folder-plus",
    }
}

fn toolbar_buttons(width: f32) -> Vec<(ToolbarAction, f32, f32, &'static str)> {
    // (action, x, width, label)
    vec![
        (ToolbarAction::Home, 8.0, 32.0, "\u{2302}"),
        (ToolbarAction::Settings, 44.0, 32.0, "\u{2699}"),
        (ToolbarAction::Editor, 80.0, 32.0, "\u{25a4}"),
        (ToolbarAction::ToggleLeft, 116.0, 32.0, "\u{25e7}"),
        (ToolbarAction::Back, 152.0, 32.0, "\u{2039}"),
        (ToolbarAction::Forward, 188.0, 32.0, "\u{203a}"),
        (ToolbarAction::ToggleRight, width - 204.0, 32.0, "\u{25e8}"),
        (ToolbarAction::Search, width - 164.0, 32.0, "\u{25e8}"),
    ]
}

fn bufferline_geometry(status: &StatusView, width: f32) -> (f32, f32, usize, usize, bool) {
    let info_w = if width >= 720.0 {
        260.0
    } else if width >= 520.0 {
        190.0
    } else {
        70.0
    };
    let visible = ((width - info_w - 130.0).max(120.0) / 120.0)
        .floor()
        .max(1.0) as usize;
    let overflow = status.buffers.len() > visible;
    let first_x = if overflow { info_w + 32.0 } else { info_w };
    let usable = (width - first_x - 100.0).max(48.0);
    let tab_width = (usable / visible as f32).min(136.0).max(48.0);
    let max_start = status.buffers.len().saturating_sub(visible);
    let start = if overflow {
        status.buffer_start.min(max_start)
    } else {
        0
    };
    (first_x, tab_width, visible, start, overflow)
}
const TABLE_ROW_H: f32 = DB_ROW_H;
const TABLE_HEADER_H: f32 = 36.0;

/// Color palette for the whole chrome/document. Data-driven
/// presets live in `themes.json`; `default-dark` / `default-light`
/// are the defaults, with Sepia and gradient families optional.
/// Every hard-coded color in the renderer goes through here so
/// every preset stays complete.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct Theme {
    pub sepia: bool,
    /// Light-family preset (white editor surface, dark ink chrome).
    #[serde(default)]
    pub light: bool,
    pub panel: [f32; 3],
    pub panel_dark: [f32; 3],
    pub raised: [f32; 3],
    pub border: [f32; 3],
    pub text: (u8, u8, u8),
    pub text_bright: (u8, u8, u8),
    pub text_muted: (u8, u8, u8),
    pub text_faint: (u8, u8, u8),
    pub link: (u8, u8, u8),
    pub accent_rgb: (u8, u8, u8),
    pub danger: (u8, u8, u8),
    pub debug_text: (u8, u8, u8),
    pub icon: String,
    pub icon_disabled: String,
    pub icon_selected: String,
    pub danger_icon: String,
    pub selection: [f32; 3],
    pub hover: [f32; 3],
    pub sel_soft: [f32; 3],
    pub sel_soft_dim: [f32; 3],
    pub accent: [f32; 3],
    /// Indexed by CalloutKind order: Note, Tip, Important, Warning, Caution.
    pub debug_plate: [f32; 4],
}

/// The one and only editor-surface pair, identical across ALL
/// presets: true AMOLED black for dark presets, softened
/// soft-white for light presets. Preset hues never reach it.
pub(crate) const EDITOR_SURFACE_DARK: [f32; 3] = [0.0, 0.0, 0.0];
pub(crate) const EDITOR_SURFACE_LIGHT: [f32; 3] = [0.9804, 0.9569, 0.9294];

impl Theme {
    pub fn dark() -> Self {
        Self {
            sepia: false,
            light: false,
            panel: [0.0, 0.0, 0.0],
            panel_dark: [0.0, 0.0, 0.0],
            raised: [0.0, 0.0, 0.0],
            border: [0.16, 0.16, 0.18],
            text: (235, 238, 242),
            text_bright: (240, 243, 248),
            text_muted: (212, 220, 230),
            text_faint: (176, 186, 204),
            link: (95, 155, 250),
            accent_rgb: (89, 166, 255),
            danger: (255, 139, 139),
            debug_text: (255, 180, 120),
            icon: "#E8EDF4".to_string(),
            icon_disabled: "#9AA3B1".to_string(),
            icon_selected: "#F0F3F8".to_string(),
            danger_icon: "#FF8B8B".to_string(),
            selection: [0.2, 0.28, 0.42],
            hover: [0.16, 0.17, 0.2],
            sel_soft: [0.16, 0.22, 0.32],
            sel_soft_dim: [0.12, 0.15, 0.2],
            accent: [0.35, 0.6, 1.0],
            debug_plate: [0.07, 0.07, 0.09, 0.88],
        }
    }

    /// The fixed editor surface for this palette's family —
    /// identical for every preset in the family.
    pub fn editor_surface(&self) -> [f32; 3] {
        if self.light {
            EDITOR_SURFACE_LIGHT
        } else {
            EDITOR_SURFACE_DARK
        }
    }
    pub fn editor_surface4(&self, a: f32) -> [f32; 4] {
        let s = self.editor_surface();
        [s[0], s[1], s[2], a]
    }
    pub fn panel4(&self, a: f32) -> [f32; 4] {
        [self.panel[0], self.panel[1], self.panel[2], a]
    }
    pub fn panel_dark4(&self, a: f32) -> [f32; 4] {
        [
            self.panel_dark[0],
            self.panel_dark[1],
            self.panel_dark[2],
            a,
        ]
    }
    pub fn raised4(&self, a: f32) -> [f32; 4] {
        [self.raised[0], self.raised[1], self.raised[2], a]
    }
    pub fn border4(&self, a: f32) -> [f32; 4] {
        [self.border[0], self.border[1], self.border[2], a]
    }
    pub fn accent4(&self, a: f32) -> [f32; 4] {
        [self.accent[0], self.accent[1], self.accent[2], a]
    }
    pub fn danger4(&self, a: f32) -> [f32; 4] {
        [
            self.danger.0 as f32 / 255.0,
            self.danger.1 as f32 / 255.0,
            self.danger.2 as f32 / 255.0,
            a,
        ]
    }
    pub fn sel_soft4(&self, a: f32) -> [f32; 4] {
        [self.sel_soft[0], self.sel_soft[1], self.sel_soft[2], a]
    }
    pub fn sel_soft_dim4(&self, a: f32) -> [f32; 4] {
        [
            self.sel_soft_dim[0],
            self.sel_soft_dim[1],
            self.sel_soft_dim[2],
            a,
        ]
    }
    pub fn hover_color(&self, alpha: f32) -> [f32; 4] {
        [self.hover[0], self.hover[1], self.hover[2], 0.35 * alpha]
    }
    pub fn sel_color(&self, alpha: f32) -> [f32; 4] {
        [
            self.selection[0],
            self.selection[1],
            self.selection[2],
            alpha,
        ]
    }
    pub fn text_color(&self) -> Color {
        Color::rgb(self.text.0, self.text.1, self.text.2)
    }
    pub fn muted_color(&self) -> Color {
        Color::rgb(self.text_muted.0, self.text_muted.1, self.text_muted.2)
    }
    pub fn link_color(&self) -> Color {
        Color::rgb(self.link.0, self.link.1, self.link.2)
    }
    /// Maps the legacy dark-UI text tuples passed by popup text
    /// call sites onto this theme's roles. Identity for the base
    /// dark palette (its fields equal the legacy tuples); active
    /// for Sepia-family and every light preset.
    pub fn remap(&self, rgb: (u8, u8, u8)) -> (u8, u8, u8) {
        match rgb {
            (240, 243, 248) => self.text_bright,
            (233, 239, 247) | (235, 240, 248) | (235, 238, 242) => self.text,
            (212, 220, 230) | (200, 210, 226) => self.text_muted,
            (176, 186, 204) => self.text_faint,
            (255, 139, 139) | (255, 150, 150) => self.danger,
            (255, 180, 120) => self.debug_text,
            (140, 205, 255) => self.link,
            (220, 225, 235) => self.text,
            _ => rgb,
        }
    }
    /// Popup text gets an extra contrast lift in light appearances.
    /// Accent colors remain unchanged; only neutral text roles are
    /// darkened, and dark-mode colors pass through as-is.
    pub fn popup_text(&self, rgb: (u8, u8, u8)) -> (u8, u8, u8) {
        let mapped = self.remap(rgb);
        let neutral = [
            self.text,
            self.text_bright,
            self.text_muted,
            self.text_faint,
            (218, 225, 234),
            (242, 245, 250),
        ]
        .contains(&rgb)
            || matches!(
                rgb,
                (240, 243, 248)
                    | (233, 239, 247)
                    | (235, 240, 248)
                    | (235, 238, 242)
                    | (212, 220, 230)
                    | (200, 210, 226)
                    | (176, 186, 204)
                    | (220, 225, 235)
                    | (154, 163, 177)
            );
        if self.light && neutral {
            let darken = |c: u8| (c as f32 * 0.78).round() as u8;
            (darken(mapped.0), darken(mapped.1), darken(mapped.2))
        } else {
            mapped
        }
    }
}

/// A colour with its alpha scaled (popup fade animations).
/// Drawn selection-slide value: pinned *exactly* to the
/// selected row. The spring still travels full-distance
/// underneath (velocity chase, settle tail driving redraws),
/// but any drawn lag at all reads as misalignment and is
/// direction-dependent — trailing above the row (moving down)
/// sinks the text toward the bar's bottom edge, trailing below
/// (moving up) lifts it toward the top, and even a +-0.03-row
/// bound leaves a ~1.5px up/down swing during holds (measured
/// in the font dropdown: +1.0px vs -0.5px glyph center). Exact
/// pinning makes the bar's position identical in both
/// directions at every instant; only the common-mode glyph ink
/// offset within the row remains, which the per-popup text
/// specs are tuned to center.
fn clamped_sel_slide(_sel_y: f32, selected: usize, len: usize) -> f32 {
    if len == 0 {
        return 0.0;
    }
    (selected as f32).clamp(0.0, (len - 1) as f32)
}

/// Shared rect hit-test for the uniform `(x, y, w, h, payload)`
/// hit lists every popup/panel maintains (previously the same
/// `.find(|(hx, hy, hw, hh, _)| ...)` body copied at ~9 sites).
fn hit_index(hits: &[(f32, f32, f32, f32, usize)], x: f32, y: f32) -> Option<usize> {
    hits.iter()
        .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
        .map(|h| h.4)
}

fn hit_string(hits: &[(f32, f32, f32, f32, String)], x: f32, y: f32) -> Option<String> {
    hits.iter()
        .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
        .map(|h| h.4.clone())
}

/// Fixed binary palette for everything INSIDE the editor surface
/// (selection, block panels, callouts, tables, scrollbar):
/// chosen ONLY by the light/dark surface kind, never by preset
/// hues. Theme presets color the chrome around the editor; the
/// writing surface itself is always one of these two sets. The
/// caret is the one exception — it follows the preset accent
/// (see `Renderer::caret_color`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct EditorPalette {
    pub selection: [f32; 4],
    pub flash_rgb: [f32; 3],
    pub drag_wash: [f32; 4],
    pub code_panel: ([f32; 4], [f32; 4]),
    pub math_panel: ([f32; 4], [f32; 4]),
    pub diagram_panel: ([f32; 4], [f32; 4]),
    pub callout_bg: [[f32; 4]; 5],
    pub callout_accent: [[f32; 4]; 5],
    pub quote_bar: [f32; 4],
    pub divider: [f32; 4],
    pub bullet: [f32; 4],
    pub code_span_bg: [f32; 4],
    pub db_row: [f32; 4],
    pub table_header: [f32; 4],
    pub table_sep: [f32; 4],
    pub table_focus: [f32; 4],
    pub scroll_track: [f32; 4],
    pub scroll_thumb: [f32; 4],
}

impl EditorPalette {
    pub fn for_light(light: bool) -> Self {
        if light { EDITOR_LIGHT } else { EDITOR_DARK }
    }
    pub fn flash4(&self, a: f32) -> [f32; 4] {
        [self.flash_rgb[0], self.flash_rgb[1], self.flash_rgb[2], a]
    }
    pub fn callout_colors(&self, kind: CalloutKind) -> ([f32; 4], [f32; 4]) {
        let i = match kind {
            CalloutKind::Note => 0,
            CalloutKind::Tip => 1,
            CalloutKind::Important => 2,
            CalloutKind::Warning => 3,
            CalloutKind::Caution => 4,
        };
        (self.callout_bg[i], self.callout_accent[i])
    }
}

pub(crate) const EDITOR_DARK: EditorPalette = EditorPalette {
    selection: [0.35, 0.50, 0.80, 0.45],
    flash_rgb: [0.40, 0.60, 0.95],
    drag_wash: [0.35, 0.50, 0.90, 0.10],
    code_panel: ([0.20, 0.21, 0.23, 1.0], [0.13, 0.14, 0.16, 1.0]),
    math_panel: ([0.23, 0.21, 0.25, 1.0], [0.15, 0.14, 0.17, 1.0]),
    diagram_panel: ([0.18, 0.22, 0.21, 1.0], [0.12, 0.15, 0.14, 1.0]),
    callout_bg: [
        [0.10, 0.14, 0.20, 1.0],
        [0.06, 0.16, 0.11, 1.0],
        [0.16, 0.10, 0.24, 1.0],
        [0.20, 0.16, 0.06, 1.0],
        [0.20, 0.08, 0.09, 1.0],
    ],
    callout_accent: [
        [0.30, 0.50, 0.85, 1.0],
        [0.25, 0.75, 0.45, 1.0],
        [0.62, 0.42, 0.95, 1.0],
        [0.90, 0.68, 0.20, 1.0],
        [0.92, 0.35, 0.35, 1.0],
    ],
    quote_bar: [0.45, 0.52, 0.62, 1.0],
    divider: [0.45, 0.47, 0.50, 1.0],
    bullet: [0.75, 0.77, 0.80, 1.0],
    code_span_bg: [0.18, 0.20, 0.23, 1.0],
    db_row: [0.16, 0.19, 0.24, 1.0],
    table_header: [0.15, 0.16, 0.18, 0.95],
    table_sep: [0.30, 0.32, 0.35, 1.0],
    table_focus: [0.40, 0.60, 0.95, 1.0],
    scroll_track: [0.16, 0.17, 0.19, 1.0],
    scroll_thumb: [0.45, 0.48, 0.55, 1.0],
};

pub(crate) const EDITOR_LIGHT: EditorPalette = EditorPalette {
    selection: [0.55, 0.70, 0.95, 0.50],
    flash_rgb: [0.30, 0.50, 0.90],
    drag_wash: [0.35, 0.50, 0.90, 0.10],
    code_panel: ([0.9804, 0.9569, 0.9294, 1.0], [0.9804, 0.9569, 0.9294, 1.0]),
    math_panel: ([0.91, 0.89, 0.92, 1.0], [0.96, 0.95, 0.97, 1.0]),
    diagram_panel: ([0.89, 0.91, 0.90, 1.0], [0.95, 0.96, 0.95, 1.0]),
    callout_bg: [
        [0.87, 0.91, 0.96, 1.0],
        [0.86, 0.93, 0.89, 1.0],
        [0.90, 0.87, 0.96, 1.0],
        [0.96, 0.92, 0.83, 1.0],
        [0.96, 0.88, 0.86, 1.0],
    ],
    callout_accent: [
        [0.18, 0.40, 0.68, 1.0],
        [0.16, 0.50, 0.35, 1.0],
        [0.45, 0.32, 0.75, 1.0],
        [0.62, 0.45, 0.05, 1.0],
        [0.72, 0.25, 0.22, 1.0],
    ],
    quote_bar: [0.45, 0.52, 0.62, 1.0],
    divider: [0.72, 0.72, 0.70, 1.0],
    bullet: [0.45, 0.47, 0.50, 1.0],
    code_span_bg: [0.9804, 0.9569, 0.9294, 1.0],
    db_row: [0.91, 0.93, 0.97, 1.0],
    table_header: [0.93, 0.93, 0.92, 0.95],
    table_sep: [0.78, 0.78, 0.76, 1.0],
    table_focus: [0.25, 0.50, 0.85, 1.0],
    scroll_track: [0.90, 0.90, 0.89, 1.0],
    scroll_thumb: [0.65, 0.65, 0.63, 1.0],
};

/// Fixed document-text palette, deliberately INDEPENDENT of the
/// theme preset's hues: the words on the page render in the same
/// black/white pair in every preset (near-white ink on the black
/// editor surface, near-black ink on the white surface; see
/// DOC_TEXT_LIGHT). Only the surrounding chrome themes.
pub(crate) const DOC_TEXT: (u8, u8, u8) = (235, 238, 242);
pub(crate) const DOC_TEXT_FAINT: (u8, u8, u8) = (110, 115, 125);

/// Light-editor counterpart palette: the editor surface is only
/// ever softened black/white, and document ink is the matching
/// black/white pair — preset hues never reach document text.
pub(crate) const DOC_TEXT_LIGHT: (u8, u8, u8) = (26, 26, 26);
pub(crate) const DOC_TEXT_FAINT_LIGHT: (u8, u8, u8) = (120, 120, 120);

pub(crate) fn doc_color_for(light: bool) -> Color {
    let c = if light { DOC_TEXT_LIGHT } else { DOC_TEXT };
    Color::rgb(c.0, c.1, c.2)
}

pub(crate) fn doc_faint_color_for(light: bool) -> Color {
    let c = if light {
        DOC_TEXT_FAINT_LIGHT
    } else {
        DOC_TEXT_FAINT
    };
    Color::rgb(c.0, c.1, c.2)
}

/// Named-color ramp for the light (white-surface) editor.
pub(crate) fn doc_named_rgb_light(color: NamedColor) -> (u8, u8, u8) {
    match color {
        NamedColor::Gray => (110, 110, 110),
        NamedColor::Brown => (150, 90, 40),
        NamedColor::Orange => (195, 85, 15),
        NamedColor::Yellow => (160, 120, 0),
        NamedColor::Green => (70, 110, 20),
        NamedColor::Blue => (25, 85, 170),
        NamedColor::Purple => (100, 60, 170),
        NamedColor::Pink => (185, 40, 85),
        NamedColor::Red => (190, 40, 35),
    }
}

pub(crate) fn doc_named_rgb_for(color: NamedColor, light: bool) -> (u8, u8, u8) {
    if light {
        doc_named_rgb_light(color)
    } else {
        doc_named_rgb(color)
    }
}

/// Background ramp for inline text highlights. Dark surfaces use
/// subdued versions of the named colors so near-white document text
/// stays legible over them; light-surface colors remain unchanged.
fn doc_highlight_rgb_for(color: NamedColor, light: bool) -> (u8, u8, u8) {
    if light {
        return doc_named_rgb_light(color);
    }
    let (r, g, b) = doc_named_rgb(color);
    let darken = |channel: u8| ((channel as f32 * 0.52).round() as u8).max(24);
    (darken(r), darken(g), darken(b))
}

/// Document named-color ramp (user-applied colors, highlights,
/// and code highlighting), fixed across presets.
pub(crate) fn doc_named_rgb(color: NamedColor) -> (u8, u8, u8) {
    match color {
        NamedColor::Gray => (140, 148, 160),
        NamedColor::Brown => (175, 120, 85),
        NamedColor::Orange => (235, 140, 60),
        NamedColor::Yellow => (240, 200, 60),
        NamedColor::Green => (90, 200, 120),
        NamedColor::Blue => (95, 155, 250),
        NamedColor::Purple => (180, 125, 250),
        NamedColor::Pink => (245, 130, 180),
        NamedColor::Red => (240, 95, 95),
    }
}

fn faded(rgb: (u8, u8, u8), a: f32) -> Color {
    Color::rgba(
        rgb.0,
        rgb.1,
        rgb.2,
        (255.0 * a.clamp(0.0, 1.0)).round() as u8,
    )
}

fn span_rgb_f32(span: &InlineSpan, light: bool) -> [f32; 4] {
    match span.color {
        Some(color) => {
            let (r, g, b) = doc_named_rgb_for(color, light);
            [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0]
        }
        None => {
            let t = if light { DOC_TEXT_LIGHT } else { DOC_TEXT };
            [
                t.0 as f32 / 255.0,
                t.1 as f32 / 255.0,
                t.2 as f32 / 255.0,
                1.0,
            ]
        }
    }
}

/// Block text metrics derived from the editor body size (`body_px`,
/// from the persisted point size) and code size (`code_px` = body
/// −1pt). Heading proportions match the original fixed sizes
/// relative to the old 22px body; body line-height is 1.5× for
/// comfortable long-form reading.
fn metrics_for(kind: BlockKind, body_px: f32, code_px: f32) -> Metrics {
    let scaled = |font_ratio: f32, line_ratio: f32| {
        let font = body_px * font_ratio;
        Metrics::new(font, font * line_ratio)
    };
    match kind {
        BlockKind::Heading1 => scaled(1.82, 1.20),
        BlockKind::Heading2 => scaled(1.45, 1.25),
        BlockKind::Heading3 => scaled(1.18, 1.31),
        BlockKind::Heading4 => scaled(1.09, 1.33),
        BlockKind::Heading5 => scaled(1.00, 1.36),
        BlockKind::Heading6 => scaled(0.91, 1.40),
        BlockKind::Code | BlockKind::Math | BlockKind::Diagram => {
            Metrics::new(code_px, code_px * 1.4)
        }
        BlockKind::Footnote => scaled(0.70, 1.33),
        BlockKind::Toggle => scaled(1.09, 1.33),
        _ => scaled(1.00, 1.50),
    }
}

/// Per-kind vertical margins `(before, after)` in logical px at
/// the default editor size — Notion-like rhythm: headings own
/// large space on BOTH sides (section breaks), list items sit
/// nearly touching (see the same-kind override in
/// `gap_between`), and code/math/diagram/table/media blocks are
/// distinct objects with clear air on both sides; dividers are
/// full section breaks. Every kind is symmetric
/// (`before == after`), so the gap between two blocks depends
/// only on their kinds, never on direction:
/// `gap(A, B) == gap(B, A)`.
fn block_margins(kind: BlockKind) -> (f32, f32) {
    match kind {
        BlockKind::Heading1 => (34.0, 34.0),
        BlockKind::Heading2 => (26.0, 26.0),
        BlockKind::Heading3 => (20.0, 20.0),
        BlockKind::Heading4 | BlockKind::Heading5 | BlockKind::Heading6 => (16.0, 16.0),
        BlockKind::BulletList | BlockKind::NumberedList | BlockKind::Todo => (4.0, 4.0),
        BlockKind::Toggle => (6.0, 6.0),
        BlockKind::Quote => (8.0, 8.0),
        BlockKind::Callout => (14.0, 14.0),
        BlockKind::Code
        | BlockKind::Math
        | BlockKind::Diagram
        | BlockKind::Table
        | BlockKind::Image
        | BlockKind::Audio
        | BlockKind::Video
        | BlockKind::File
        | BlockKind::Columns
        | BlockKind::DatabaseView => (16.0, 16.0),
        BlockKind::Divider => (26.0, 26.0),
        BlockKind::Footnote => (4.0, 4.0),
        BlockKind::Paragraph => (6.0, 6.0),
    }
}

/// Vertical gap between two adjacent visible blocks: the larger
/// of the previous block's after-margin and the next block's
/// before-margin, tightened when the blocks belong together —
/// consecutive items of the same list/todo/footnote run sit
/// nearly touching (one visual unit), and a more-indented child
/// hugs its parent. `scale` tracks the editor font size
/// (`body_px / 22` at layout time).
fn gap_between(
    prev_kind: BlockKind,
    prev_level: u32,
    next_kind: BlockKind,
    next_level: u32,
    scale: f32,
) -> f32 {
    let (_, prev_after) = block_margins(prev_kind);
    let (next_before, _) = block_margins(next_kind);
    let mut gap = prev_after.max(next_before);
    if prev_kind == next_kind {
        // Same-kind runs read as one unit: lists/todos/footnotes
        // tighten hard; quotes a little less so lines still read
        // as separate utterances.
        gap = match prev_kind {
            BlockKind::BulletList
            | BlockKind::NumberedList
            | BlockKind::Todo
            | BlockKind::Footnote => gap.min(2.0),
            BlockKind::Quote => gap.min(4.0),
            _ => gap,
        };
    }
    if next_level > prev_level {
        // Subordinate content (toggle/list children) hugs its parent.
        gap = gap.min(3.0);
    }
    gap * scale
}

fn kind_display_name(kind: BlockKind) -> &'static str {
    kind.display_name()
}

fn placeholder_text(kind: BlockKind) -> &'static str {
    match kind {
        BlockKind::Heading1 => "Heading 1",
        BlockKind::Heading2 => "Heading 2",
        BlockKind::Heading3 => "Heading 3",
        BlockKind::BulletList => "List item",
        BlockKind::NumberedList => "List item",
        BlockKind::Todo => "To-do",
        BlockKind::Quote => "Quote",
        BlockKind::Callout => "Callout",
        BlockKind::Code => "Type code...",
        BlockKind::Math => "Type math, e.g. \\frac{1}{2}...",
        BlockKind::Diagram => "Diagram source (mermaid)...",
        BlockKind::Footnote => "Footnote...",
        BlockKind::Toggle => "Toggle title...",
        _ => "Type something, press Enter for new block...",
    }
}

fn attrs_for_span<'a>(
    span: &InlineSpan,
    kind: BlockKind,
    default_color: Color,
    editor_font: &'a str,
    code_font: &'a str,
    light: bool,
    font_override: Option<&'a str>,
) -> Attrs<'a> {
    // Inline math sets in the serif editor face, italic — like
    // textbook math, even in a code block's neighbourhood.
    let family = if span.code {
        Family::Name(code_font)
    } else if let Some(f) = font_override {
        Family::Name(f)
    } else if span.math {
        Family::Name(editor_font)
    } else if matches!(kind, BlockKind::Code | BlockKind::Math | BlockKind::Diagram) {
        Family::Name(code_font)
    } else {
        Family::Name(editor_font)
    };
    // Editor text always renders at regular weight (page title
    // included); bold/heading emphasis stays in the document
    // data only and does not change the shaped weight.
    let style = if span.italic || span.math {
        Style::Italic
    } else {
        Style::Normal
    };
    // Document text colors are preset-independent (see DOC_*).
    let color = match span.color {
        Some(named) => {
            let (r, g, b) = doc_named_rgb_for(named, light);
            Color::rgb(r, g, b)
        }
        None if span.subscript => {
            if light {
                Color::rgb(130, 130, 130)
            } else {
                Color::rgb(150, 160, 175)
            }
        }
        None if span.superscript => {
            if light {
                Color::rgb(25, 85, 170)
            } else {
                Color::rgb(120, 180, 255)
            }
        }
        None if span.link.is_some() || span.footnote.is_some() => {
            if light {
                Color::rgb(25, 85, 170)
            } else {
                Color::rgb(95, 155, 250)
            }
        }
        None => default_color,
    };
    let mut attrs = Attrs::new()
        .family(family)
        .weight(Weight::NORMAL)
        .style(style)
        .color(color);
    if span.underline || span.link.is_some() {
        attrs = attrs.underline(glyphon::cosmic_text::UnderlineStyle::Single);
    }
    attrs
}

/// Screen rectangles (x, y, w, h) covered by a plain-text byte range
/// within a shaped buffer whose origin sits at (`left`, in the frame
/// whose blocks were laid out at `top_screen` for this block).
fn range_rects(
    buffer: &Buffer,
    seg_start: usize,
    seg_end: usize,
    top_screen: f32,
    left: f32,
) -> Vec<(f32, f32, f32, f32)> {
    let mut rects = Vec::new();
    if seg_start >= seg_end {
        return rects;
    }
    let starts = buffer_line_starts(buffer);
    for run in buffer.layout_runs() {
        let (Some(first), Some(last)) = (run.glyphs.first(), run.glyphs.last()) else {
            continue;
        };
        // Glyph indexes are line-relative; the segment range is global.
        let line_start = starts.get(run.line_i).copied().unwrap_or(0);
        let isect_start = seg_start.max(line_start + first.start);
        let isect_end = seg_end.min(line_start + last.end);
        if isect_start >= isect_end {
            continue;
        }
        let x_left = run
            .cursor_position(&TextCursor::new(run.line_i, isect_start - line_start))
            .unwrap_or(first.x);
        let mut x_right = run
            .cursor_position(&TextCursor::new(run.line_i, isect_end - line_start))
            .unwrap_or(run.line_w);
        // When the range continues past this run (wrapped line or next
        // block), highlight to the full shaped line width so trailing
        // spaces at the wrap point are covered too.
        if isect_end >= line_start + last.end && seg_end >= line_start + last.end {
            x_right = x_right.max(run.line_w);
        }
        if x_right <= x_left {
            continue;
        }
        rects.push((
            left + x_left,
            top_screen + run.line_top,
            x_right - x_left,
            run.line_height,
        ));
    }
    rects
}

/// Shaping-cache keys (header buffers; table sel/flash rect maps).
type TableRects = HashMap<(usize, usize, usize), (f32, f32, f32, f32)>;
type TableFlashes = HashMap<(usize, usize, usize), (f32, f32, f32, f32, f32)>;
type TitleCacheKey = (String, u32, u32, bool, bool, String);
type ChipCacheKey = (String, u32, bool, String);
type LabelCacheKey = (String, u32, String, (u8, u8, u8, u8));

/// A shaped block buffer kept between frames, keyed by block id. Reused
/// when the block's text and the wrap width haven't changed.
struct CachedBuffer {
    signature: u64,
    max_width: f32,
    buffer: Rc<Buffer>,
}

/// Cheap allocation-free cache key for a block's display spans.
fn cosmic_align(align: editor_core::BlockAlign) -> glyphon::cosmic_text::Align {
    match align {
        editor_core::BlockAlign::Left => glyphon::cosmic_text::Align::Left,
        editor_core::BlockAlign::Center => glyphon::cosmic_text::Align::Center,
        editor_core::BlockAlign::Right => glyphon::cosmic_text::Align::Right,
        editor_core::BlockAlign::Justify => glyphon::cosmic_text::Align::Justified,
    }
}

fn spans_signature(
    kind: BlockKind,
    spans: &[InlineSpan],
    max_width: f32,
    align: editor_core::BlockAlign,
    font: Option<&str>,
    light: bool,
) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    kind.hash(&mut hasher);
    align.hash(&mut hasher);
    font.hash(&mut hasher);
    // Glyph colours are baked into the cached buffer at shaping
    // time from the theme family (doc_color_for / named colours
    // are binary light/dark), so the signature must split on it
    // or a mode switch reuses buffers shaped with the old ink.
    light.hash(&mut hasher);
    max_width.to_bits().hash(&mut hasher);
    for span in spans {
        span.hash(&mut hasher);
    }
    hasher.finish()
}

/// One block's position before scrolling is applied, during a frame.
/// Identity of a laid-out block: top-level index, optional
/// column index inside a Columns container, and index within
/// its list (top-level index when `column` is None).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct BlockPath {
    pub(crate) top: usize,
    pub(crate) column: Option<usize>,
    pub(crate) index: usize,
}

/// Gutter-drag drop resolution (see `drag_target_at_point`).
#[derive(Debug, Clone, Copy)]
pub enum DragTarget {
    /// Insert before this path (index may equal list length to append).
    Before(Cursor),
    /// Pair the dragged block with `target` into a new 2-column
    /// group (`side` -1 = dragged left of target, +1 = right).
    NewColumn { target: Cursor, side: i32 },
}

/// Live gutter-drag drop preview (set by the app each motion).
#[derive(Debug, Clone, Copy)]
pub(crate) enum DragPreview {
    Before(BlockPath),
    NewColumn(BlockPath, i32),
}

/// Screen-space column group rect for drag targeting.
struct GroupRectScreen {
    top_index: usize,
    x0: f32,
    top: f32,
    width: f32,
    height: f32,
    /// (x, width, column, is_empty_placeholder_column)
    tracks: Vec<(f32, f32, usize, bool)>,
}

pub(crate) fn path_from_cursor(cursor: &Cursor) -> BlockPath {
    match cursor.column {
        Some((top, col)) => BlockPath {
            top,
            column: Some(col),
            index: cursor.block_index,
        },
        None => BlockPath {
            top: cursor.block_index,
            column: None,
            index: cursor.block_index,
        },
    }
}

pub(crate) fn cursor_from_path(path: BlockPath, byte_offset: usize) -> Cursor {
    Cursor {
        block_index: path.index,
        byte_offset,
        column: path.column.map(|c| (path.top, c)),
    }
}

/// Nearest block to a point among `(path, track_left, top,
/// width, height)` rects in reading order: vertical distance
/// to the band wins, horizontal distance to the track breaks
/// ties (columns sharing a band). Pure for testing.
fn nearest_block_path_in(
    rects: &[(BlockPath, f32, f32, f32, f32)],
    x: f32,
    y: f32,
) -> Option<BlockPath> {
    let mut best: Option<(i64, i64, BlockPath)> = None;
    for &(path, track_left, top, width, height) in rects {
        let dy = if y < top {
            top - y
        } else if y >= top + height {
            y - (top + height)
        } else {
            0.0
        };
        let dx = if x < track_left {
            track_left - x
        } else if x >= track_left + width {
            x - (track_left + width)
        } else {
            0.0
        };
        let key = (dy as i64, dx as i64);
        if best.as_ref().is_none_or(|(bdy, bdx, _)| key < (*bdy, *bdx)) {
            best = Some((key.0, key.1, path));
        }
    }
    best.map(|(_, _, p)| p)
}

/// Physical-pixel glyph bounds for doc content: horizontally
/// the center pane (between side panels), vertically the full
/// window height — content scrolls underneath the frosted
/// toolbar/status bars and shows through their blur instead
/// of being clipped at the bar edges.
#[cfg(test)]
fn center_pane_bounds(left: f32, right: f32, logical_h: f32, scale: f32) -> TextBounds {
    TextBounds {
        left: (left * scale).max(0.0) as i32,
        top: 0,
        right: (right * scale) as i32,
        bottom: (logical_h * scale) as i32,
    }
}

/// Physical-pixel scissor rect for doc content: center pane
/// horizontally, full height vertically (bars frost over it).
fn center_column_scissor_rect(
    left: f32,
    right: f32,
    scale: f32,
    phys_w: u32,
    phys_h: u32,
) -> (u32, u32, u32, u32) {
    let sx = ((left * scale).max(0.0) as u32).min(phys_w);
    let ex = ((right * scale).max(0.0) as u32).min(phys_w);
    (sx, 0, ex.saturating_sub(sx), phys_h)
}

/// Snaps a logical-px scroll offset to the physical-pixel grid
/// (anti-shimmer settle: text rests razor-sharp, no fractional
/// glyph offsets).
pub(crate) fn pixel_snap(v: f32, scale: f32) -> f32 {
    if scale <= 0.0 {
        v
    } else {
        (v * scale).round() / scale
    }
}

/// Maximum rubber-band overscroll past either end (logical px).
/// On release the overscroll springs back with a decaying
/// bounce (see the settle logic in `main.rs`): a harder pull
/// (larger displayed overscroll) bounces higher and more times
/// before resting, like a ball dropped from greater height.
pub(crate) const RUBBER_MAX_OVERSCROLL: f32 = 80.0;

fn rubber_resist(over: f32) -> f32 {
    RUBBER_MAX_OVERSCROLL * (1.0 - (-over / RUBBER_MAX_OVERSCROLL).exp())
}

fn rubber_unresist(disp: f32) -> f32 {
    let d = disp.min(RUBBER_MAX_OVERSCROLL * 0.999);
    -RUBBER_MAX_OVERSCROLL * (1.0 - d / RUBBER_MAX_OVERSCROLL).ln()
}

/// Applies `delta` to a scroll target with rubber-band
/// resistance past `[0, max]`: the display target can exceed
/// the bounds by less than `RUBBER_MAX_OVERSCROLL`, with
/// stiffness growing the further it is pulled. Incremental
/// deltas are un-resisted first so repeated events compose.
pub(crate) fn rubberize_target(current: f32, delta: f32, max: f32) -> f32 {
    let raw_current = if current < 0.0 {
        -rubber_unresist(-current)
    } else if current > max {
        max + rubber_unresist(current - max)
    } else {
        current
    };
    let raw = raw_current + delta;
    if raw < 0.0 {
        -rubber_resist(-raw)
    } else if raw > max {
        max + rubber_resist(raw - max)
    } else {
        raw
    }
}

/// Physical-pixel scissor rect for the center pane (same rect
/// as `center_pane_bounds`, for quad/media/caret draws).
fn center_pane_scissor_rect(
    left: f32,
    right: f32,
    logical_h: f32,
    scale: f32,
    phys_w: u32,
    phys_h: u32,
) -> (u32, u32, u32, u32) {
    let sx = ((left * scale).max(0.0) as u32).min(phys_w);
    let sy = ((TOOLBAR_H * scale) as u32).min(phys_h);
    let ex = ((right * scale).max(0.0) as u32).min(phys_w);
    let ey = (((logical_h - STATUS_H) * scale) as u32).min(phys_h);
    (sx, sy, ex.saturating_sub(sx), ey.saturating_sub(sy))
}

fn pane_scissor_rect(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    scale: f32,
    phys_w: u32,
    phys_h: u32,
) -> (u32, u32, u32, u32) {
    let sx = (x * scale).max(0.0).min(phys_w as f32) as u32;
    let sy = (y * scale).max(0.0).min(phys_h as f32) as u32;
    let ex = ((x + width) * scale).max(0.0).min(phys_w as f32) as u32;
    let ey = ((y + height) * scale).max(0.0).min(phys_h as f32) as u32;
    (sx, sy, ex.saturating_sub(sx), ey.saturating_sub(sy))
}

/// Thumb height for a scrollbar track, clamped to the track even
/// when a short split pane makes it smaller than the usual minimum.
fn scrollbar_thumb_height(track: f32, content: f32, min_thumb: f32) -> f32 {
    if track <= 0.0 || content <= track {
        return track.max(0.0);
    }
    (track * track / content).clamp(min_thumb.min(track), track)
}

/// Column separator geometry (unscrolled coordinates).
struct SeparatorGeom {
    x: f32,
    top: f32,
    height: f32,
    top_index: usize,
    boundary: usize,
}

/// Column group rect + track layout (unscrolled coordinates),
/// for drag-target hit testing.
struct GroupRect {
    top_index: usize,
    x0: f32,
    top: f32,
    width: f32,
    height: f32,
    /// (x, width, column, is_empty_placeholder_column)
    tracks: Vec<(f32, f32, usize, bool)>,
}

struct LaidOutBlock {
    path: BlockPath,
    prefix_icon: Option<&'static str>,
    /// Track/column width this block was shaped at.
    width: f32,
    /// Content-left x of the track (before indent).
    track_left: f32,
    buffer: Rc<Buffer>,
    base_top: f32,
    /// Top of the caption/text buffer (below any media).
    buffer_top: f32,
    height: f32,
    line_height: f32,
    media_height: f32,
    media_width: f32,
    media_texture: Option<wgpu::Texture>,
    attachment_id: Option<String>,
    is_empty: bool,
    kind: BlockKind,
    /// Atomic page-link / database button block: never shows a caret.
    non_editable: bool,
    /// Screen x of the text (after indent + prefix).
    left: f32,
    /// Screen x where indent/prefixes begin.
    prefix_left: f32,
    /// Table geometry (unscrolled doc coords): (row, col, x1, y1, x2, y2).
    table_cells: Vec<(usize, usize, f32, f32, f32, f32)>,
    table_col_widths: Vec<f32>,
    table_row_heights: Vec<f32>,
}

/// One visual (possibly wrapped) line within a block.
#[derive(Clone, Copy)]
struct VisualLine {
    path: BlockPath,
    line_top: f32,
    line_height: f32,
}

/// Where one block landed in the most recent frame (screen coordinates,
/// i.e. after scrolling), used for hit-testing and visual navigation.
struct FrameBlock {
    path: BlockPath,
    /// Track/column width the block was shaped at.
    width: f32,
    track_left: f32,
    top: f32,
    height: f32,
    line_height: f32,
    media_height: f32,
    prefix_left: f32,
    attachment_id: Option<String>,
    is_empty: bool,
    kind: BlockKind,
    non_editable: bool,
    left: f32,
    buffer: Rc<Buffer>,
    /// Table cells in screen coords: (row, col, x1, y1, x2, y2).
    table_cells: Vec<(usize, usize, f32, f32, f32, f32)>,
}

/// Identity of the cached offscreen scene. The *document* caret
/// is not part of the scene (drawn fresh on every present);
/// field carets/selections (title, rows, popups, cells) bake
/// into scene quads and are covered by the header/panel/popup/
/// database/anim ticks below.
#[derive(Clone, PartialEq)]
struct SceneKey {
    revision: u64,
    epoch: u64,
    sidebar_version: u64,
    right_version: u64,
    toolbar_version: u64,
    left_width_bits: u32,
    right_width_bits: u32,
    switcher_version: u64,
    block_menu_version: u64,
    database_version: u64,
    slash_version: u64,
    link_popup_version: u64,
    link_preview_version: u64,
    source_tick: u64,
    broken_tick: u64,
    settings_version: u64,
    home_version: u64,
    emoji_version: u64,
    /// Quantized popup spring state (alpha/y-offset of all popups).
    /// Without this the cached-scene fast path would freeze the
    /// first (nearly transparent) animation frame on screen until
    /// some unrelated change busts the cache.
    popup_anim_tick: u64,
    /// Gutter icon fades + dragged block (baked into the scene;
    /// hover-only changes must invalidate or the icon freezes on
    /// whichever block the last full render happened to show).
    gutter_tick: u64,
    /// Quantized per-block glide offsets (FLIP animation frames
    /// must invalidate the cached scene or offsets freeze).
    glide_tick: u64,
    flash_tick: u64,
    /// Quantized caret-blink / selection-fade alphas + table
    /// cell insert-flash state (baked into the scene).
    anim_tick: u64,
    /// Hash of the page-header view (title/tags/cover state);
    /// changes while the cover spring animates or is dragged.
    header_tick: u64,
    /// Hovered/dragged column separator (top index, boundary).
    column_tick: u64,
    selection: Option<(Cursor, Cursor)>,
    /// Order-independent fold of the multi-block selection ids
    /// (whole-block bands bake into scene quads).
    block_selection_tick: u64,
    /// Quantized marquee rubber-band rect (baked into quads).
    marquee_tick: u64,
    /// Quantized scrollbar fade alpha + hot/wide state (baked).
    scrollbar_tick: u64,
    scroll_bits: u32,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    scale_bits: u32,
    ime_hash: u64,
    status_version: u64,
    unsaved_dialog_tick: u8,
    unsaved_alpha_tick: u16,
    unsaved_hover: u8,
    notebook_tick: u8,
}

/// Rust mirror of the `MediaQuad` struct in `media.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct MediaQuad {
    pos: [f32; 2],
    size: [f32; 2],
    uv_offset: [f32; 2],
    uv_scale: [f32; 2],
    tint: [f32; 4],
}

struct MediaTexture {
    texture: wgpu::Texture,
    width: u32,
    height: u32,
}

/// Work item for the background media worker. Newly added media
/// carries its in-memory bytes so display never waits on a DB read;
/// existing attachments are read from a read-only workspace.
enum MediaRequest {
    Bytes {
        id: String,
        filename: String,
        data: Vec<u8>,
        db_path: std::path::PathBuf,
    },
    FromDb {
        id: String,
        db_path: std::path::PathBuf,
    },
}

/// First message uploads the decoded image; the trim follows in a
/// separate message so the first visible frame is never delayed by
/// scanning for transparent borders.
enum DecodedMedia {
    Image {
        id: String,
        filename: String,
        rgba: Vec<u8>,
        w: u32,
        h: u32,
    },
    Trim {
        id: String,
        rect: [f32; 4],
    },
    Failed {
        id: String,
    },
}

/// Offloads both SQLite blob reads and image decoding from the UI
/// thread. A single worker processes requests in order and wakes the
/// event loop as soon as an image is ready, so a cover shows up
/// without blocking or waiting for an unrelated redraw.
struct MediaDecoder {
    tx: Option<std::sync::mpsc::Sender<MediaRequest>>,
    rx: std::sync::mpsc::Receiver<DecodedMedia>,
}

impl MediaDecoder {
    fn new(waker: Option<winit::event_loop::EventLoopProxy<crate::AppUserEvent>>) -> Self {
        let (tx, req_rx) = std::sync::mpsc::channel::<MediaRequest>();
        let (res_tx, rx) = std::sync::mpsc::channel::<DecodedMedia>();
        if std::thread::Builder::new()
            .name("media-decode".into())
            .spawn(move || {
                let wake = || {
                    let _ = waker
                        .as_ref()
                        .map(|w| w.send_event(crate::AppUserEvent::MediaDecoded));
                };
                for req in req_rx {
                    let (id, db_path, inline) = match req {
                        MediaRequest::Bytes {
                            id,
                            filename,
                            data,
                            db_path,
                        } => (id, db_path, Some((filename, data))),
                        MediaRequest::FromDb { id, db_path } => (id, db_path, None),
                    };
                    // Fast path: raw decoded pixels already cached.
                    // No SQLite blob read, no PNG/JPEG decompression.
                    if let Some(cached) = crate::media_cache::load(&db_path, &id) {
                        let filename = match inline {
                            Some((name, _)) => name,
                            None => templnote_storage::Workspace::open_read_only(&db_path)
                                .ok()
                                .and_then(|ws| ws.get_attachment_info(&id).ok().flatten())
                                .map(|(name, _)| name)
                                .unwrap_or_else(|| id.clone()),
                        };
                        let _ = res_tx.send(DecodedMedia::Image {
                            id: id.clone(),
                            filename,
                            rgba: cached.rgba,
                            w: cached.w,
                            h: cached.h,
                        });
                        wake();
                        if cached.trim != [0.0, 0.0, 1.0, 1.0] {
                            let _ = res_tx.send(DecodedMedia::Trim {
                                id,
                                rect: cached.trim,
                            });
                            wake();
                        }
                        continue;
                    }
                    // Cache miss: use in-memory bytes from insert or
                    // read the compressed blob from SQLite off-thread.
                    let (filename, data) = match inline {
                        Some(x) => x,
                        None => match templnote_storage::Workspace::open_read_only(&db_path)
                            .ok()
                            .and_then(|ws| ws.get_attachment(&id).ok().flatten())
                        {
                            Some(att) => (att.filename, att.data),
                            None => {
                                let _ = res_tx.send(DecodedMedia::Failed { id });
                                wake();
                                continue;
                            }
                        },
                    };
                    let Some((rgba, w, h)) = decode_media_bytes(&data) else {
                        let _ = res_tx.send(DecodedMedia::Failed { id });
                        wake();
                        continue;
                    };
                    let rect = crate::app_media::transparent_trim_rgba(&rgba, w, h);
                    let _ = crate::media_cache::store(&db_path, &id, w, h, rect, &rgba);
                    let _ = res_tx.send(DecodedMedia::Image {
                        id: id.clone(),
                        filename,
                        rgba,
                        w,
                        h,
                    });
                    wake();
                    if rect != [0.0, 0.0, 1.0, 1.0] {
                        let _ = res_tx.send(DecodedMedia::Trim { id, rect });
                        wake();
                    }
                }
            })
            .is_err()
        {
            return Self { tx: None, rx };
        }
        Self { tx: Some(tx), rx }
    }
}

fn decode_media_bytes(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    // Header-only dimension guard before allocating the full bitmap
    // (decompression-bomb protection for untrusted attachments).
    let dims = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    if dims.0 > 8192 || dims.1 > 8192 || (dims.0 as u64) * (dims.1 as u64) > 32_000_000 {
        return None;
    }
    let decoded = image::load_from_memory(bytes).ok()?.to_rgba8();
    // Display caps at the ~720px column; decode beyond ~2x that is
    // pure memory waste (a 12MP photo is ~48MB at full res).
    const MAX_DIM: u32 = 1440;
    let image = if decoded.width() > MAX_DIM || decoded.height() > MAX_DIM {
        let scale = (MAX_DIM as f32 / decoded.width().max(decoded.height()) as f32).min(1.0);
        let w = (decoded.width() as f32 * scale).round().max(1.0) as u32;
        let h = (decoded.height() as f32 * scale).round().max(1.0) as u32;
        image::imageops::resize(&decoded, w, h, image::imageops::FilterType::Triangle)
    } else {
        decoded
    };
    let (w, h) = (image.width(), image.height());
    Some((image.into_raw(), w, h))
}

/// Rust mirror of the `QuadInstance` struct in `quad.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct QuadInstance {
    pos: [f32; 2],
    size: [f32; 2],
    color: [f32; 4],
}

/// Rust mirror of the `Globals` uniform in `quad.wgsl` (padded to 16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    screen_size: [f32; 2],
    _padding: [f32; 2],
}

/// Global byte offset at which each logical line (split at `\n`) of a
/// shaped buffer starts. Cosmic-text glyph/cursor indexes are
/// line-relative, while block offsets are global (including the `\n`
/// bytes), so conversions between the two go through this table.
/// Derived from layout runs: a logical line's length is the largest
/// glyph end among its (possibly several wrapped) runs.
fn buffer_line_starts(buffer: &Buffer) -> Vec<usize> {
    let mut lens: Vec<usize> = Vec::new();
    for run in buffer.layout_runs() {
        if run.line_i >= lens.len() {
            lens.resize(run.line_i + 1, 0);
        }
        if let Some(last) = run.glyphs.last() {
            lens[run.line_i] = lens[run.line_i].max(last.end);
        }
    }
    let mut starts = Vec::with_capacity(lens.len());
    let mut acc = 0usize;
    for len in &lens {
        starts.push(acc);
        acc += len + 1; // +1 for the '\n' terminating the line
    }
    starts
}

/// Maps a global block byte offset to cosmic-text's (line, line-local
/// index) form using a `buffer_line_starts` table.
fn global_to_line_cursor(offset: usize, starts: &[usize]) -> (usize, usize) {
    if starts.is_empty() {
        return (0, offset);
    }
    let mut line = 0usize;
    for (i, &start) in starts.iter().enumerate() {
        if start <= offset {
            line = i;
        } else {
            break;
        }
    }
    (line, offset - starts[line])
}

/// Hit-tests a shaped buffer, returning the global block byte offset
/// (converting cosmic-text's line-local result).
fn hit_global_offset(buffer: &Buffer, x: f32, y: f32) -> Option<usize> {
    let cursor = buffer.hit(x, y)?;
    let starts = buffer_line_starts(buffer);
    Some(starts.get(cursor.line).copied().unwrap_or(0) + cursor.index)
}

/// Byte range in `new` that differs from `old` (common prefix/suffix
/// diff). For deletions (empty new range) the flash covers the
/// grapheme before the join point. `None` when unchanged.
fn flash_range(old: &str, new: &str) -> Option<(usize, usize)> {
    let ob = old.as_bytes();
    let nb = new.as_bytes();
    let mut p = 0usize;
    while p < ob.len().min(nb.len()) && ob[p] == nb[p] {
        p += 1;
    }
    let mut suf = 0usize;
    while suf < (ob.len() - p).min(nb.len() - p) && ob[ob.len() - 1 - suf] == nb[nb.len() - 1 - suf]
    {
        suf += 1;
    }
    let (mut a, mut b) = (p, nb.len() - suf);
    if a == b {
        if p == 0 {
            return None;
        }
        a = p - 1;
        while a > 0 && !new.is_char_boundary(a) {
            a -= 1;
        }
        b = p.min(new.len());
        while b < new.len() && !new.is_char_boundary(b) {
            b += 1;
        }
        if a == b {
            return None;
        }
    }
    Some((a, b))
}

/// Pixel position of the caret for `byte_offset` within a shaped block buffer.
///
/// Returns `(0.0, 0.0)` for an empty block, where the placeholder text is
/// shown but the caret still belongs at the start.
fn compute_cursor_pos(
    buffer: &Buffer,
    byte_offset: usize,
    is_empty: bool,
    after: bool,
) -> (f32, f32) {
    if is_empty {
        return (0.0, 0.0);
    }
    let affinity = if after {
        glyphon::cosmic_text::Affinity::After
    } else {
        glyphon::cosmic_text::Affinity::Before
    };
    let starts = buffer_line_starts(buffer);
    let (line, local) = global_to_line_cursor(byte_offset, &starts);
    buffer
        .cursor_position(&TextCursor::new_with_affinity(line, local, affinity))
        .unwrap_or((0.0, 0.0))
}

/// Folds sidebar row caret byte/selection into a panel version
/// so baked row carets/selections never freeze on cached frames
/// (offset/flash terms are already folded app-side).
fn fold_row_carets(mut version: u64, rows: &[SidebarRowView]) -> u64 {
    for row in rows {
        if let Some(c) = &row.caret {
            version = version.wrapping_mul(1_000_003)
                ^ (c.byte as u64)
                ^ ((matches!(c.style, CaretStyle::Block) as u64) << 24);
            if let Some((s, e)) = &c.sel {
                version = version.wrapping_mul(1_000_003)
                    ^ ((*s as u64) << 32)
                    ^ ((*e as u64) << 48);
            }
        }
    }
    version
}

/// Positions for several byte offsets in one buffer, sharing a
/// single line-starts computation (sel+flash+caret lookups in a
/// field would otherwise rebuild it 3-5x per frame).
fn compute_cursor_positions(buffer: &Buffer, offsets: &[usize]) -> Vec<(f32, f32)> {
    let starts = buffer_line_starts(buffer);
    offsets
        .iter()
        .map(|&off| {
            let (line, local) = global_to_line_cursor(off, &starts);
            buffer
                .cursor_position(&TextCursor::new(line, local))
                .unwrap_or((0.0, 0.0))
        })
        .collect()
}

/// Half-width fallback for a block caret when there is no glyph
/// under it (empty input or EOL).
fn caret_block_fallback_width(h: f32) -> f32 {
    (h * 0.28).clamp(3.0, 12.0)
}

/// Width of the glyph (grapheme cluster) starting at `byte_offset`
/// in a shaped buffer. Falls back to half a cell at EOL/empty.
fn glyph_width_at(buffer: &Buffer, byte_offset: usize, is_empty: bool, h: f32, after: bool) -> f32 {
    let fallback = caret_block_fallback_width(h);
    if is_empty {
        return fallback;
    }
    let starts = buffer_line_starts(buffer);
    let (line, local) = global_to_line_cursor(byte_offset, &starts);
    for run in buffer.layout_runs() {
        if run.line_i != line {
            continue;
        }
        for glyph in run.glyphs {
            let under_caret = if after {
                local > glyph.start && local <= glyph.end
            } else {
                local >= glyph.start && local < glyph.end
            };
            if under_caret {
                return glyph.w.max(1.0);
            }
        }
    }
    // At the start of a line there is no preceding glyph for an
    // after-affinity caret. Cover the first glyph instead.
    if after {
        for run in buffer.layout_runs() {
            if run.line_i == line
                && let Some(glyph) = run
                    .glyphs
                    .iter()
                    .find(|glyph| local >= glyph.start && local < glyph.end)
            {
                return glyph.w.max(1.0);
            }
        }
    }
    let mut last_glyph_width = None;
    for run in buffer.layout_runs() {
        if run.line_i != line {
            continue;
        }
        if let Some(last) = run.glyphs.last() {
            last_glyph_width = Some(last.w);
        }
    }
    // EOL: half of the last glyph in the logical line, else fallback.
    if let Some(half) = last_glyph_width.map(|width| width * 0.5)
        && half > 0.5
    {
        return half;
    }
    fallback
}

fn caret_block_width(
    buffer: Option<&Buffer>,
    byte_offset: usize,
    is_empty: bool,
    h: f32,
    after: bool,
) -> f32 {
    match buffer {
        Some(buf) => glyph_width_at(buf, byte_offset, is_empty, h, after),
        None => caret_block_fallback_width(h),
    }
}

/// Style-aware caret quad. `raw_x` is the true caret x; `width`
/// is the measured block width (ignored for `CaretStyle::Line`).
fn caret_quad_styled(
    raw_x: f32,
    raw_y: f32,
    h: f32,
    off: (f32, f32),
    color: [f32; 4],
    style: CaretStyle,
    width: f32,
) -> QuadInstance {
    let (base_x, base_w) = match style {
        CaretStyle::Line => (raw_x - 1.0, 2.0),
        CaretStyle::Block => (raw_x, width.max(1.0)),
    };
    let stretch = off.0.abs().min(28.0);
    let x = if off.0 < 0.0 { base_x + off.0 } else { base_x };
    QuadInstance {
        pos: [x, raw_y],
        size: [base_w + stretch, h],
        color,
    }
}

/// Screen-size uniform shared by the quad and media pipelines.
fn create_globals(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Buffer, wgpu::BindGroupLayout, wgpu::BindGroup) {
    let globals_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Globals Buffer"),
        contents: bytemuck::bytes_of(&Globals {
            screen_size: [width as f32, height as f32],
            _padding: [0.0, 0.0],
        }),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });

    let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Globals Bind Group Layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                // The WGSL `Globals` struct is 8 bytes; the buffer itself
                // is padded to 16 bytes.
                min_binding_size: NonZeroU64::new(8),
            },
            count: None,
        }],
    });

    let globals_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Globals Bind Group"),
        layout: &globals_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: globals_buffer.as_entire_binding(),
        }],
    });

    (globals_buffer, globals_layout, globals_bind_group)
}

/// Shared instanced-quad pipeline factory (quad/fade/shadow
/// shaders all share this layout: globals uniform + per-instance
/// pos/size/color, alpha blending). `label` names the shader,
/// pipeline layout, and pipeline ("Quad", "Fade", "Shadow").
fn create_instanced_quad_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    globals_layout: &wgpu::BindGroupLayout,
    shader_src: &str,
    label: &str,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(&format!("{label} Shader")),
        source: wgpu::ShaderSource::Wgsl(shader_src.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(&format!("{label} Pipeline Layout")),
        bind_group_layouts: &[Some(globals_layout)],
        immediate_size: 0,
    });
    let vertex_buffers = [Some(wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<QuadInstance>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 8,
                shader_location: 1,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 16,
                shader_location: 2,
                format: wgpu::VertexFormat::Float32x4,
            },
        ],
    })];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(&format!("{label} Pipeline")),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: &vertex_buffers,
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct RoundedQuadInstance {
    pub(crate) pos: [f32; 2],
    pub(crate) size: [f32; 2],
    pub(crate) color: [f32; 4],
    pub(crate) border_color: [f32; 4],
    pub(crate) radius: f32,
    pub(crate) border_width: f32,
    pub(crate) _pad: [f32; 2],
}

const ROUNDED_QUAD_SHADER: &str = r#"
struct Globals {
    screen_size: vec2<f32>,
};
@group(0) @binding(0) var<uniform> globals: Globals;

struct VsIn {
    @location(0) pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) border_color: vec4<f32>,
    @location(4) params: vec2<f32>,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) local_pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) border_color: vec4<f32>,
    @location(4) params: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32, inst: VsIn) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(0.0, 1.0),
        vec2(1.0, 0.0), vec2(1.0, 1.0), vec2(0.0, 1.0),
    );
    let local_pos = corners[vid] * inst.size;
    let pixel_pos = inst.pos + local_pos;
    let ndc = (pixel_pos / globals.screen_size) * 2.0 - 1.0;

    var out: VsOut;
    out.clip_pos = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.local_pos = local_pos;
    out.size = inst.size;
    out.color = inst.color;
    out.border_color = inst.border_color;
    out.params = inst.params;
    return out;
}

fn rounded_box_sdf(p: vec2<f32>, half_size: vec2<f32>, r: f32) -> f32 {
    let q = abs(p - half_size) - (half_size - vec2<f32>(r));
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let half_size = in.size * 0.5;
    let r = min(in.params.x, min(half_size.x, half_size.y));
    let bw = max(in.params.y, 0.0);
    let d = rounded_box_sdf(in.local_pos, half_size, r);
    let aa = max(fwidth(d), 0.5);
    let outer = 1.0 - smoothstep(-aa, aa, d);
    if outer <= 0.001 {
        discard;
    }
    var col = in.color.rgb;
    var alpha = in.color.a;
    if bw > 0.0 && in.border_color.a > 0.001 {
        let inner = 1.0 - smoothstep(-aa, aa, d + bw);
        let ring = clamp(1.0 - inner, 0.0, 1.0) * in.border_color.a;
        if alpha <= 0.001 {
            col = in.border_color.rgb;
            alpha = ring;
        } else {
            col = mix(col, in.border_color.rgb, ring);
            alpha = max(alpha, ring);
        }
    }
    if alpha <= 0.001 {
        discard;
    }
    return vec4<f32>(col, alpha * outer);
}
"#;

fn create_rounded_quad_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    globals_layout: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Rounded Quad Shader"),
        source: wgpu::ShaderSource::Wgsl(ROUNDED_QUAD_SHADER.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Rounded Quad Pipeline Layout"),
        bind_group_layouts: &[Some(globals_layout)],
        immediate_size: 0,
    });
    let vertex_buffers = [Some(wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<RoundedQuadInstance>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 8,
                shader_location: 1,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 16,
                shader_location: 2,
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: 32,
                shader_location: 3,
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: 48,
                shader_location: 4,
                format: wgpu::VertexFormat::Float32x2,
            },
        ],
    })];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Rounded Quad Pipeline"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: &vertex_buffers,
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Insets internal edges of a split pane rect by `CARD_GAP / 2` so adjacent
/// floating panes always sit `CARD_GAP` pixels apart while outer edges align
/// cleanly with the surrounding work-area gap.
pub(crate) fn inset_floating_pane_rect(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    work_x: f32,
    work_y: f32,
    work_w: f32,
    work_h: f32,
) -> (f32, f32, f32, f32) {
    let half = CARD_GAP * 0.5;
    let eps = 0.5;
    let left_pad = if x > work_x + eps { half } else { 0.0 };
    let top_pad = if y > work_y + eps { half } else { 0.0 };
    let right_pad = if x + w < work_x + work_w - eps { half } else { 0.0 };
    let bottom_pad = if y + h < work_y + work_h - eps { half } else { 0.0 };
    (
        x + left_pad,
        y + top_pad,
        (w - left_pad - right_pad).max(0.0),
        (h - top_pad - bottom_pad).max(0.0),
    )
}

/// Fullscreen textured-triangle blit of the cached scene texture.
fn create_blit_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
) -> (
    wgpu::RenderPipeline,
    wgpu::BindGroupLayout,
    wgpu::BindGroupLayout,
    wgpu::Sampler,
) {
    // Fullscreen textured-triangle blit of the cached scene.
    let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Blit Shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("blit.wgsl").into()),
    });
    let blit_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Blit Bind Group Layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    multisampled: false,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(16),
                },
                count: None,
            },
        ],
    });
    // Scene blit also binds the previous scene texture so the
    // fullscreen pass can crossfade old -> new without dimming.
    let scene_blit_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Scene Blit Bind Group Layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    multisampled: false,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(16),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    multisampled: false,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                },
                count: None,
            },
        ],
    });
    let blit_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Blit Pipeline Layout"),
        bind_group_layouts: &[Some(&scene_blit_layout)],
        immediate_size: 0,
    });
    let blit_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("Blit Sampler"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let blit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Blit Pipeline"),
        layout: Some(&blit_pipeline_layout),
        vertex: wgpu::VertexState {
            module: &blit_shader,
            entry_point: Some("vs_main"),
            buffers: &[],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &blit_shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        multiview_mask: None,
        cache: None,
    });

    (blit_pipeline, blit_layout, scene_blit_layout, blit_sampler)
}

/// Textured instanced quads for image/video blocks.
/// Drag-layer shader: like media.wgsl but outputs tint alpha
/// forced opaque (captured scene alpha is not trustworthy).
const DRAG_SHADER: &str = r#"
@group(0) @binding(0) var media_tex: texture_2d<f32>;
@group(0) @binding(1) var media_sampler: sampler;

struct Globals {
    screen_size: vec2<f32>,
};
@group(1) @binding(0) var<uniform> globals: Globals;

struct MediaQuad {
    @location(0) pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) uv_offset: vec2<f32>,
    @location(3) uv_scale: vec2<f32>,
    @location(4) tint: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) tint: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32, quad: MediaQuad) -> VertexOut {
    var corners = array<vec2<f32>, 6>(
        vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(0.0, 1.0),
        vec2(0.0, 1.0), vec2(1.0, 0.0), vec2(1.0, 1.0),
    );
    let corner = corners[vid];
    let pixel_pos = quad.pos + corner * quad.size;
    let ndc = (pixel_pos / globals.screen_size) * 2.0 - 1.0;
    var out: VertexOut;
    out.clip_pos = vec4(ndc.x, -ndc.y, 0.0, 1.0);
    out.uv = quad.uv_offset + corner * quad.uv_scale;
    out.tint = quad.tint;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let texel = textureSample(media_tex, media_sampler, in.uv);
    return vec4(texel.rgb * in.tint.rgb, in.tint.a);
}
"#;

fn create_media_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    blit_layout: &wgpu::BindGroupLayout,
    globals_layout: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    create_media_pipeline_with_shader(
        device,
        format,
        blit_layout,
        globals_layout,
        include_str!("media.wgsl"),
        "Media Shader",
        "Media Pipeline",
    )
}

/// Media-pipeline variant with a custom fragment shader. The drag
/// layer uses it to force alpha = tint.a: the captured scene
/// texture's alpha channel is unreliable (blended passes), which
/// made the floating block translucent over its own shadow.
fn create_media_pipeline_with_shader(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    blit_layout: &wgpu::BindGroupLayout,
    globals_layout: &wgpu::BindGroupLayout,
    shader_src: &'static str,
    shader_label: &str,
    pipeline_label: &str,
) -> wgpu::RenderPipeline {
    let media_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(shader_label),
        source: wgpu::ShaderSource::Wgsl(shader_src.into()),
    });
    let media_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Media Pipeline Layout"),
        bind_group_layouts: &[Some(blit_layout), Some(globals_layout)],
        immediate_size: 0,
    });
    let media_vertex_layout = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<MediaQuad>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 8,
                shader_location: 1,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 16,
                shader_location: 2,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 24,
                shader_location: 3,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 32,
                shader_location: 4,
                format: wgpu::VertexFormat::Float32x4,
            },
        ],
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(pipeline_label),
        layout: Some(&media_pipeline_layout),
        vertex: wgpu::VertexState {
            module: &media_shader,
            entry_point: Some("vs_main"),
            buffers: &[Some(media_vertex_layout)],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &media_shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// (slash, settings, emoji-picker, font-dropdown, switcher,
/// link-popup, link-preview, home rects) from `draw_frame_quads`.
type PopupRects = (
    Option<(f32, f32, f32, f32)>,
    Option<(f32, f32, f32, f32)>,
    Option<(f32, f32, f32, f32)>,
    Option<(f32, f32, f32, f32)>,
    Option<(f32, f32, f32, f32)>,
    Option<(f32, f32, f32, f32)>,
    Option<(f32, f32, f32, f32)>,
    Option<(f32, f32, f32, f32)>,
    // Quad index range `[start, end)` of doc/database content
    // in the main quad buffer (drawn scissored to the center
    // pane so scrolled content can't bleed over the bars).
    (usize, usize),
    // Doc media instance indices (drawn scissored likewise;
    // chrome icons excluded).
    std::collections::HashSet<usize>,
);

/// Cover band height for a given editor-surface width: ~24% of
/// the width, clamped so narrow windows stay modest and wide
/// ones don't become a billboard.
pub(crate) fn cover_band_height(surface_w: f32) -> f32 {
    (surface_w * 0.24).clamp(150.0, 300.0)
}

fn pane_cover_band_height(surface_w: f32, surface_h: f32) -> f32 {
    // Reserve room for the title/tags chrome and a usable scroll
    // area below the cover, even in short horizontal split panes.
    cover_band_height(surface_w).min((surface_h - 180.0).max(90.0))
}

/// UV window into the cover image for the given band/focal/zoom,
/// plus the draggable pixel ranges per axis. The image is scaled
/// to cover the band (overflow cropped by the band edges), then
/// zoomed (>= 1, never out past fit); the focal point (0..=1)
/// positions the visible window within the remaining range.
/// `parallax_px` shifts the window up in image space (the image
/// visually lags the scroll), clamped to the available range.
#[allow(clippy::too_many_arguments)]
fn cover_uv_rect(
    img_w: f32,
    img_h: f32,
    band_w: f32,
    band_h: f32,
    focal_x: f32,
    focal_y: f32,
    zoom: f32,
    parallax_px: f32,
) -> ([f32; 2], [f32; 2], f32, f32) {
    let (img_w, img_h) = (img_w.max(1.0), img_h.max(1.0));
    let s0 = (band_w / img_w).max(band_h / img_h);
    let s = s0 * zoom.max(1.0);
    let vw = band_w / s;
    let vh = band_h / s;
    let range_x = (img_w - vw).max(0.0);
    let range_y = (img_h - vh).max(0.0);
    let left = (focal_x.clamp(0.0, 1.0) * range_x).clamp(0.0, range_x);
    let top = (focal_y.clamp(0.0, 1.0) * range_y - parallax_px / s).clamp(0.0, range_y);
    (
        [left / img_w, top / img_h],
        [vw / img_w, vh / img_h],
        range_x * s,
        range_y * s,
    )
}

/// `cover_uv_rect` over a transparent-border-trimmed sub-rect of
/// the image (fractions [x0, y0, x1, y1]): the trimmed content is
/// what cover-fits the band, so transparent margins in the source
/// image never show as gaps. Ranges stay in band pixels.
#[allow(clippy::too_many_arguments)]
fn cover_uv_rect_trimmed(
    img_w: f32,
    img_h: f32,
    trim: Option<[f32; 4]>,
    band_w: f32,
    band_h: f32,
    focal_x: f32,
    focal_y: f32,
    zoom: f32,
    parallax_px: f32,
) -> ([f32; 2], [f32; 2], f32, f32) {
    let Some(t) = trim else {
        return cover_uv_rect(
            img_w,
            img_h,
            band_w,
            band_h,
            focal_x,
            focal_y,
            zoom,
            parallax_px,
        );
    };
    let tw = ((t[2] - t[0]).clamp(0.001, 1.0)) * img_w;
    let th = ((t[3] - t[1]).clamp(0.001, 1.0)) * img_h;
    let (off, scale, range_x, range_y) =
        cover_uv_rect(tw, th, band_w, band_h, focal_x, focal_y, zoom, parallax_px);
    (
        [
            t[0] + off[0] * (tw / img_w.max(1.0)),
            t[1] + off[1] * (th / img_h.max(1.0)),
        ],
        [
            scale[0] * (tw / img_w.max(1.0)),
            scale[1] * (th / img_h.max(1.0)),
        ],
        range_x,
        range_y,
    )
}

/// Focal point that keeps the image point under the cursor fixed
/// when zooming from `z0` to `z1` (cursor in band pixels).
#[allow(clippy::too_many_arguments)]
fn cover_zoom_anchor_focal(
    img_w: f32,
    img_h: f32,
    band_w: f32,
    band_h: f32,
    focal_x: f32,
    focal_y: f32,
    z0: f32,
    z1: f32,
    cursor_x: f32,
    cursor_y: f32,
) -> (f32, f32) {
    let (img_w, img_h) = (img_w.max(1.0), img_h.max(1.0));
    let s0 = (band_w / img_w).max(band_h / img_h);
    let convert = |focal: f32, img: f32, band: f32, z_old: f32, z_new: f32, cur: f32| {
        let s_old = s0 * z_old.max(1.0);
        let s_new = s0 * z_new.max(1.0);
        let vw_old = band / s_old;
        let range_old = (img - vw_old).max(0.0);
        let img_point = focal.clamp(0.0, 1.0) * range_old + cur / s_old;
        let vw_new = band / s_new;
        let range_new = (img - vw_new).max(0.0);
        if range_new <= 0.0 {
            return focal;
        }
        ((img_point - cur / s_new) / range_new).clamp(0.0, 1.0)
    };
    (
        convert(focal_x, img_w, band_w, z0, z1, cursor_x),
        convert(focal_y, img_h, band_h, z0, z1, cursor_y),
    )
}

/// Inputs for `layout_document` (shared geometry computed by `render`).
struct LayoutCtx<'a> {
    base_x: f32,
    column_width: f32,
    content_top: f32,
    show_doc: bool,
    header: Option<&'a HeaderView>,
    /// Editor surface (center pane) geometry: the cover band spans
    /// this width edge to edge.
    surface_left: f32,
    surface_top: f32,
    surface_width: f32,
    surface_height: f32,
    /// Real document cursor for active-block detection (child
    /// column layouts receive the parent document's cursor).
    active_cursor: Option<Cursor>,
    /// (container top index, column) when laying out a child
    /// column document recursively.
    path_prefix: Option<(usize, usize)>,
    /// Shared equation numbers (computed once for the whole
    /// document in reading order; child layouts reuse them).
    equation_numbers: Option<&'a std::collections::HashMap<String, usize>>,
    /// Shared shaped-buffer id set across recursive column
    /// layouts (top-level layout retains against the union).
    shaped_ids: Option<&'a std::cell::RefCell<std::collections::HashSet<String>>>,
}

/// Outputs of `layout_document` consumed by the decoration/text passes.
struct LayoutOutput {
    laid_out: Vec<LaidOutBlock>,
    prefix_buffers: Vec<(Rc<Buffer>, f32, f32)>,
    /// (buffer, left, unscrolled top) per table cell.
    table_buffers: Vec<(Rc<Buffer>, f32, f32)>,
    code_labels: Vec<(Rc<Buffer>, f32, f32)>,
    caret_pos: (f32, f32),
    caret_height: f32,
    /// Lucide icon per block (callout/todo prefixes), parallel to laid_out.
    prefix_icons: Vec<Option<&'static str>>,
    /// Page header geometry (unscrolled document coordinates).
    header: Option<HeaderLayout>,
    /// Final y cursor (document bottom, unscrolled).
    end_y: f32,
    separators: Vec<SeparatorGeom>,
    group_rects: Vec<GroupRect>,
    scroll: f32,
    view_top: f32,
    view_bottom: f32,
}

/// Page-header geometry in unscrolled document coordinates,
/// produced by `layout_document` and drawn by `render`.
struct HeaderLayout {
    /// Total header height (cover + title + tags + gaps).
    height: f32,
    cover: Option<CoverGeom>,
    title_buffer: Rc<Buffer>,
    title_top: f32,
    title_height: f32,
    tags: Vec<TagGeom>,
    /// Reserved row above the title (unscrolled top, height) that
    /// hosts the "Add cover" ghost pill when there's no cover.
    cover_ghost_row: Option<(f32, f32)>,
    /// Reserved row below the title (unscrolled top, height) that
    /// hosts the "Add tag" ghost pill when there are no tags.
    /// The space is always reserved so pills never overlap the
    /// toolbar above or the first block below.
    tag_ghost_row: Option<(f32, f32)>,
    /// Unscrolled bottom of the tags area (title-zone extent).
    tags_bottom: f32,
    copy_button: (f32, f32, f32, f32),
    divider_y: f32,
    /// Unscrolled top of the inline database-properties block (row pages only).
    row_props_top: Option<f32>,
}

struct CoverGeom {
    /// Draw rect for this page pane, sized to its visible surface.
    x0: f32,
    top: f32,
    width: f32,
    height: f32,
    /// Visible pane surface rect for hit-testing and button placement.
    vis_x0: f32,
    vis_width: f32,
    img_w: f32,
    img_h: f32,
    uv_offset: [f32; 2],
    uv_scale: [f32; 2],
    range_x: f32,
    range_y: f32,
}

struct TagGeom {
    buffer: Rc<Buffer>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// Vendored Lucide icon SVGs (ISC — see assets/icons/LICENSE).
fn icon_svg(name: &str) -> Option<&'static str> {
    Some(match name {
        "panel-left" => include_str!("../assets/icons/panel-left.svg"),
        "panel-right" => include_str!("../assets/icons/panel-right.svg"),
        "chevron-left" => include_str!("../assets/icons/chevron-left.svg"),
        "chevron-right" => include_str!("../assets/icons/chevron-right.svg"),
        "chevron-down" => include_str!("../assets/icons/chevron-down.svg"),
        "rotate-cw" => include_str!("../assets/icons/rotate-cw.svg"),
        "home" => include_str!("../assets/icons/home.svg"),
        "settings" => include_str!("../assets/icons/settings.svg"),
        "lightbulb" => include_str!("../assets/icons/lightbulb.svg"),
        "info" => include_str!("../assets/icons/info.svg"),
        "flag" => include_str!("../assets/icons/flag.svg"),
        "triangle-alert" => include_str!("../assets/icons/triangle-alert.svg"),
        "octagon-alert" => include_str!("../assets/icons/octagon-alert.svg"),
        "square" => include_str!("../assets/icons/square.svg"),
        "square-check-big" => include_str!("../assets/icons/square-check-big.svg"),
        "folder" => include_str!("../assets/icons/folder.svg"),
        "file-plus" => include_str!("../assets/icons/file-plus.svg"),
        "folder-plus" => include_str!("../assets/icons/folder-plus.svg"),
        "list-tree" => include_str!("../assets/icons/list-tree.svg"),
        "link-2" => include_str!("../assets/icons/link-2.svg"),
        "sliders-horizontal" => include_str!("../assets/icons/sliders-horizontal.svg"),
        "file" => include_str!("../assets/icons/file.svg"),
        "file-text" => include_str!("../assets/icons/file-text.svg"),
        "copy" => include_str!("../assets/icons/copy.svg"),
        "database" => include_str!("../assets/icons/database.svg"),
        "table" => include_str!("../assets/icons/table.svg"),
        "search" => include_str!("../assets/icons/search.svg"),
        "trash-2" => include_str!("../assets/icons/trash-2.svg"),
        "image-plus" => include_str!("../assets/icons/image-plus.svg"),
        "refresh-ccw" => include_str!("../assets/icons/refresh-ccw.svg"),
        "move" => include_str!("../assets/icons/move.svg"),
        "plus" => include_str!("../assets/icons/plus.svg"),
        "grip-vertical" => include_str!("../assets/icons/grip-vertical.svg"),
        "minus" => include_str!("../assets/icons/minus.svg"),
        "maximize" => include_str!("../assets/icons/maximize.svg"),
        "x" => include_str!("../assets/icons/x.svg"),
        "check" => include_str!("../assets/icons/check.svg"),
        _ => return None,
    })
}

pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    instance: wgpu::Instance,
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    font_system: FontSystem,
    atlas: TextAtlas,
    /// Rate-limit latch for text-prepare failure logging.
    text_error_logged: bool,
    swash_cache: SwashCache,
    text_renderer: TextRenderer,
    overlay_text_renderer: TextRenderer,
    viewport: Viewport,
    quad_pipeline: wgpu::RenderPipeline,
    rounded_quad_pipeline: wgpu::RenderPipeline,
    corner_pipeline: wgpu::RenderPipeline,
    corner_params_buf: wgpu::Buffer,
    corner_bind_group: wgpu::BindGroup,
    fade_pipeline: wgpu::RenderPipeline,
    page_divider_pipeline: wgpu::RenderPipeline,
    shadow_pipeline: wgpu::RenderPipeline,
    globals_buffer: wgpu::Buffer,
    globals_bind_group: wgpu::BindGroup,
    buffer_cache: HashMap<String, CachedBuffer>,
    /// Rendered math/diagram preview texts keyed by
    /// (block id, source hash, is_math): layout re-renders every
    /// visible inactive preview block per frame otherwise.
    preview_text_cache: HashMap<(String, u64, bool), String>,
    prefix_cache: HashMap<(String, u32, u32, bool), Rc<Buffer>>,
    /// Page-header shaping caches (title + tag chips + button labels).
    title_cache: Option<(TitleCacheKey, Rc<Buffer>)>,
    last_title_buffer: Option<Rc<Buffer>>,
    last_title_origin_screen: Option<(f32, f32)>,
    last_title_caret_screen: Option<(f32, f32, f32)>,
    /// Raw edit-caret screen positions for the other text inputs
    /// (same glide sampling as the title caret).
    last_meta_caret_screen: Option<(f32, f32, f32)>,
    last_rename_caret_screen: Option<(f32, f32, f32)>,
    last_switcher_caret_screen: Option<(f32, f32, f32)>,
    last_emoji_caret_screen: Option<(f32, f32, f32)>,
    last_db_caret_screen: Option<(f32, f32, f32)>,
    chip_cache: HashMap<ChipCacheKey, Rc<Buffer>>,
    label_cache: HashMap<LabelCacheKey, Rc<Buffer>>,
    /// Header hit rects in SCREEN coordinates, rebuilt every render.
    last_cover_band_screen: Option<(f32, f32, f32, f32)>,
    last_cover_ranges: (f32, f32),
    last_cover_geom: Option<(f32, f32, f32, f32, f32, f32)>,
    last_cover_buttons: Vec<(f32, f32, f32, f32, HeaderHit)>,
    last_title_rect_screen: Option<(f32, f32, f32, f32)>,
    last_title_zone_screen: Option<(f32, f32, f32, f32)>,
    last_page_copy_hit: Option<(f32, f32, f32, f32)>,
    last_tag_hits_screen: Vec<(f32, f32, f32, f32, usize)>,
    last_add_cover_screen: Option<(f32, f32, f32, f32)>,
    last_add_tag_screen: Option<(f32, f32, f32, f32)>,
    last_separator_hits_screen: Vec<(f32, f32, f32, f32, usize, usize)>,
    drag_preview: Option<DragPreview>,
    /// Rubber-band block-selection rectangle (screen coords:
    /// x, y, w, h) while a marquee drag is active.
    marquee_rect: Option<(f32, f32, f32, f32)>,
    drag_x_offset: f32,
    resizing: bool,
    resize_at_limit: bool,
    last_group_hits_screen: Vec<GroupRectScreen>,
    quad_buffer: Option<wgpu::Buffer>,
    quad_capacity: usize,
    caret_buffer: Option<wgpu::Buffer>,
    blit_pipeline: wgpu::RenderPipeline,
    blit_layout: wgpu::BindGroupLayout,
    scene_blit_layout: wgpu::BindGroupLayout,
    blit_sampler: wgpu::Sampler,
    blit_bind_group: Option<wgpu::BindGroup>,
    media_pipeline: wgpu::RenderPipeline,
    drag_pipeline: wgpu::RenderPipeline,
    media_decoder: MediaDecoder,
    /// Attachments queued for background blob read + decoding.
    media_in_flight: HashSet<String>,
    /// IDs that should be retained (kept in sync with `prune_media`).
    media_wanted: HashSet<String>,
    /// Cover trim rects computed off-thread, consumed by the app.
    decoded_cover_trims: Vec<(String, [f32; 4])>,
    media_labels: HashMap<String, String>,
    media_textures: HashMap<String, MediaTexture>,
    media_bind_groups: HashMap<String, wgpu::BindGroup>,
    media_buffer: Option<wgpu::Buffer>,
    media_capacity: usize,
    scene_epoch: u64,
    /// Center-area split layout supplied by the app (pane id, rect).
    pane_rects: Vec<(u64, f32, f32, f32, f32)>,
    active_pane_id: Option<u64>,
    pane_content_signature: u64,
    last_sidebar_hits: Vec<(f32, f32, f32, f32, String)>,
    /// Sidebar row highlighted as the current tree-drag drop target.
    tree_drop_node: Option<String>,
    last_gutter_hits: Vec<(f32, f32, f32, f32, BlockPath)>,
    last_block_menu_hits: Vec<(f32, f32, f32, f32, usize)>,
    last_block_submenu_hits: Vec<(f32, f32, f32, f32, usize)>,
    #[allow(clippy::type_complexity)]
    last_block_menu_panels: (Option<(f32, f32, f32, f32)>, Option<(f32, f32, f32, f32)>),
    /// Reused scratch for drag-target band collection (avoids a
    /// fresh allocation per motion event while dragging).
    /// Block whose gutter drag icon is shown (mouse hover).
    /// (block, alpha) gutter-icon fade values from hover springs.
    gutter_alphas: Vec<(BlockPath, f32)>,
    /// Per-block visual glide offsets (FLIP drag animation).
    block_glide_offsets: std::collections::HashMap<String, f32>,
    /// GPU drag layer: captured copy of the dragged block's last
    /// rendered pixels, composited as one textured quad per frame
    /// (no layout/shaping while purely floating). The block is
    /// hidden from the base scene while capture is active.
    drag_texture: Option<wgpu::Texture>,
    drag_texture_cap: (u32, u32),
    /// Physical (w,h) of the copied region inside `drag_texture`.
    drag_capture_physical: (u32, u32),
    /// Logical (x,y,w,h) of the copied region at capture time.
    drag_capture_logical: (f32, f32, f32, f32),
    /// Whether a drag capture is active (the block at
    /// `drag_gutter_block` is hidden from the base scene; the index
    /// follows live reorders via `set_drag_gutter`).
    drag_capture_active: bool,
    /// Current float top (logical screen y) of the drag quad.
    drag_top: f32,
    drag_instance_buffer: Option<wgpu::Buffer>,
    drag_shadow_buffer: Option<wgpu::Buffer>,
    /// Block currently being gutter-dragged (highlight + icon).
    drag_gutter_block: Option<BlockPath>,
    /// Document column left edge from the last frame (gutter x).
    last_base_x: f32,
    last_column_width: f32,
    last_sidebar_trash_hits: Vec<(f32, f32, f32, f32, String)>,
    last_table_hits: Vec<(f32, f32, f32, f32, usize, usize)>,
    last_db_hits: Vec<(f32, f32, f32, f32, DbHit)>,
    last_row_prop_hits: Vec<(f32, f32, f32, f32, RowPropHit)>,
    last_switcher_hits: Vec<(f32, f32, f32, f32, usize)>,
    last_slash_hits: Vec<(f32, f32, f32, f32, usize)>,
    last_link_popup_hits: Vec<(f32, f32, f32, f32, usize)>,
    /// Debug block borders overlay (Settings row).
    debug_borders: bool,
    /// (x, y, label) debug labels collected during the last
    /// frame's quad pass, drawn in the text pass.
    last_debug_labels: Vec<(f32, f32, String)>,
    /// Blocks forced to source view (Math/Diagram preview toggle).
    source_blocks: HashSet<String>,
    /// Hrefs known broken (red link styling); set by the app.
    broken_hrefs: HashSet<String>,
    last_settings_hits: Vec<(f32, f32, f32, f32, usize)>,
    last_font_dropdown_hits: Vec<(f32, f32, f32, f32, usize)>,
    last_emoji_hits: Vec<(f32, f32, f32, f32, usize)>,
    /// (x, y, w, h) of the status-bar settings gear button.
    last_settings_button: Option<(f32, f32, f32, f32)>,
    /// (x, y, w, h) of the settings Blur slider track (hit area).
    last_blur_slider: Option<(f32, f32, f32, f32)>,
    /// Latest table focus/edit view (for caret computation).
    last_table_focus: Option<TableFocusView>,
    /// (x, y, w, h, block_index) toggle chevron hit rects (screen coords).
    last_toggle_hits: Vec<(f32, f32, f32, f32, BlockPath)>,
    /// Edit-caret positions from the last layout:
    /// (block,row,col) -> (x,y,h,glyph-width) unscrolled.
    table_carets: HashMap<(usize, usize, usize), (f32, f32, f32, f32)>,
    /// Table cell-edit selection rects (x, y, w, h) unscrolled.
    table_sels: TableRects,
    /// Table cell insert-flash rects (x, y, w, h, alpha factor).
    table_flashes: TableFlashes,
    /// (x, y, w, h) of the settings page in the center panel.
    last_settings_rect: Option<(f32, f32, f32, f32)>,
    /// (x, y, w, h) of the home screen in the center panel.
    last_home_rect: Option<(f32, f32, f32, f32)>,
    /// (x, y, w, h, hit) clickable home buttons and document rows.
    last_home_hits: Vec<(f32, f32, f32, f32, HomeHit)>,
    /// Click targets for the bottom bufferline.
    last_buffer_hits: Vec<(f32, f32, f32, f32, BufferHit)>,
    last_right_hits: Vec<(f32, f32, f32, f32, String)>,
    last_right_trash_hits: Vec<(f32, f32, f32, f32, String)>,
    last_toolbar_hits: Vec<(f32, f32, f32, f32, ToolbarAction)>,
    last_window_control_hits: Vec<(f32, f32, f32, f32, WindowControl)>,
    /// Panel header switcher hits from the last frame:
    /// (side, item, x, y, w, h) in screen coords.
    last_panel_header_hits: Vec<(PanelSide, crate::HeaderButtonId, f32, f32, f32, f32)>,
    last_unsaved_hits: Vec<(f32, f32, f32, f32, u8)>,
    unsaved_dialog_alpha: crate::Spring,
    unsaved_dialog_step_at: Instant,
    delete_dialog: Option<(String, String)>,
    last_delete_dialog_text: Option<(String, String)>,
    last_delete_dialog_hits: Vec<(f32, f32, f32, f32, u8)>,
    delete_dialog_alpha: crate::Spring,
    delete_dialog_step_at: Instant,
    unsaved_save_all_visible: bool,
    last_link_hits: Vec<(f32, f32, f32, f32, String)>,
    /// Database id -> hosting page id (for database button links).
    database_page_ids: HashMap<String, String>,
    /// (x, thumb_y, w, thumb_h, track_top, track_h)
    last_scrollbar: Option<(f32, f32, f32, f32, f32, f32)>,
    /// Scrollbar fade (0 = idle-hidden … 1 = fully shown):
    /// springs toward 1 while scrolling/hovered/dragging,
    /// back to 0 after ~1.2s idle.
    scrollbar_alpha: Spring,
    scrollbar_hot: bool,
    scrollbar_last_offset: f32,
    scrollbar_last_activity: Option<Instant>,
    /// Smoothed scroll velocity (logical px/s) for dynamic
    /// shaping overscan during fast flings.
    scroll_vel_smooth: f32,
    scroll_seen_offset: f32,
    scroll_seen_at: Option<Instant>,
    last_left_divider_x: Option<f32>,
    last_right_divider_x: Option<f32>,
    scene_texture: Option<wgpu::Texture>,
    previous_scene_texture: Option<wgpu::Texture>,
    scene_key: Option<SceneKey>,
    stats_enabled: bool,
    full_frames: u64,
    blit_frames: u64,
    frame_blocks: Vec<FrameBlock>,
    /// Visual lines of the last full frame, cached for Arrow/Page nav.
    frame_lines: Vec<VisualLine>,
    /// Last-access tick per media texture id (LRU eviction).
    media_last_used: HashMap<String, u64>,
    media_tick: u64,
    /// Active color palette (from the selected theme preset).
    theme: Theme,
    /// Fixed binary palette for editor-internal surfaces
    /// (derived from `theme.light` only; see EditorPalette).
    editor_palette: EditorPalette,
    show_line_numbers: bool,
    /// Selected font families (editor document / UI chrome / code).
    editor_font: String,
    /// Editor body size in points (drives all block metrics).
    editor_size_pt: f32,
    /// Target animation frame interval from the display refresh
    /// rate (e.g. ~6ms at 165Hz); the event loop paces redraws to
    /// this while springs are active.
    frame_interval: std::time::Duration,
    /// Whether `frame_interval` came from a real monitor report
    /// (vs the 60Hz fallback used until modes are advertised).
    frame_interval_known: bool,
    ui_font: String,
    code_font: String,
    /// Blit crossfade uniform (alpha in the first f32).
    fade_uniform: wgpu::Buffer,
    /// Transient caret-slide offset (logical px), (0,0) when idle.
    caret_offset: (f32, f32),
    /// Fixed translucent caret alpha; never blink.
    caret_alpha: f32,
    /// Selection highlight fade-in alpha multiplier.
    selection_alpha: f32,
    /// Previous caret block's plain text, for insert-flash diffing.
    prev_active_block: Option<(BlockPath, String)>,
    /// Recent-edit highlight: (block idx, byte start, byte end, at).
    insert_flash: Option<(BlockPath, usize, usize, Instant)>,
    scroll_offset: f32,
    content_height: f32,
    /// Display scale factor from the OS (1.0, 1.25, 2.0, ...).
    os_scale: f32,
    /// User zoom multiplier (Ctrl+/Ctrl-/Ctrl+0), persisted in settings.
    zoom: f32,
    /// Effective scale: `os_scale * zoom`. All layout/hit-testing is in
    /// logical coordinates; only GPU uploads are scaled.
    scale: f32,
    /// Caret affinity at soft-wrap boundaries: true = after (caret
    /// sticks to the following line when arriving via Right/Down).
    caret_after: bool,
    /// Caret shape for the document editor (Vim mode).
    doc_caret_style: CaretStyle,
    /// IME composing text shown at the caret (not part of the document).
    ime_preedit: Option<String>,
    /// Trial 3D snow theme (own pass after the blit; see snow3d.rs).
    snow: snow3d::SnowTheme,
    bloom: snow3d::BloomChain,
    /// App background (wallpaper/gradient, frosted behind panels).
    backdrop: backdrop::Backdrop,
    /// Frosted-surface rects collected during `draw_frame_quads`.
    pending_frost: Vec<QuadInstance>,
    /// Rounded frosted-surface rects drawn in the scene pass.
    pending_rounded_frost: Vec<RoundedQuadInstance>,
    /// Solid rounded card fills drawn before doc quads in the scene pass.
    pending_card_quads: Vec<RoundedQuadInstance>,
    /// Crisp 1px rounded borders drawn after doc quads/media in the scene pass.
    pending_card_borders: Vec<RoundedQuadInstance>,
    /// Toolbar/status-bar frost quads: drawn in the OVERLAY
    /// pass (above doc text) so scrolling content hides behind
    /// the blurry bars instead of painting over them.
    pending_bar_frost: Vec<QuadInstance>,
    /// Rounded toolbar/status-bar frost cards drawn in the overlay pass.
    pending_bar_rounded_frost: Vec<RoundedQuadInstance>,
    pending_overlay_frost: Vec<QuadInstance>,
    depth_texture: Option<wgpu::Texture>,
    last_snow_frame: Option<Instant>,
    last_snow_scroll: f32,
}

/// Stable identity of a physical GPU across wgpu instances/connections.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
struct AdapterKey {
    backend: String,
    vendor: u32,
    device: u32,
    pci_bus_id: String,
}

impl From<&wgpu::AdapterInfo> for AdapterKey {
    fn from(info: &wgpu::AdapterInfo) -> Self {
        Self {
            backend: info.backend.to_string(),
            vendor: info.vendor,
            device: info.device,
            pci_bus_id: info.device_pci_bus_id.clone(),
        }
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct ProbeVerdict {
    working: HashSet<AdapterKey>,
    failed: HashSet<AdapterKey>,
}

static ACTIVE_GPU_LABEL: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub(crate) fn active_gpu_label() -> &'static str {
    ACTIVE_GPU_LABEL
        .get()
        .map(String::as_str)
        .unwrap_or("Unknown")
}

/// A verified wgpu display context: the surface has been configured and
/// actually acquired + presented a frame on this adapter.
struct GpuContext {
    instance: wgpu::Instance,
    window: Arc<Window>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
}

/// Configures the surface and acquires, clears, and presents one frame.
///
/// Surface capabilities alone don't guarantee presentation works: on some
/// Wayland compositors a driver reports a compatible surface but the
/// compositor rejects its dmabufs, invalidating the surface on the first
/// present. Probing with an error scope lets us reject that adapter and
/// try another one instead of panicking.
fn probe_surface(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    surface: &wgpu::Surface<'static>,
    config: &wgpu::SurfaceConfiguration,
) -> Result<(), String> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // Two configure + present cycles: the first present hands a buffer
        // to the compositor, and the second configure/acquire exposes
        // failures such as a rejected dmabuf import or invalidated surface.
        for _ in 0..2 {
            surface.configure(device, config);
            let frame = match surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(frame)
                | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
                wgpu::CurrentSurfaceTexture::Outdated => continue,
                other => return Err(format!("surface unavailable: {other:?}")),
            };
            let view = frame.texture.create_view(&Default::default());
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Probe Clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            queue.submit(Some(encoder.finish()));
            queue.present(frame);
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
        }
        Ok(())
    }));
    let captured = pollster::block_on(scope.pop());
    match result {
        Ok(Ok(())) => match captured {
            None => Ok(()),
            Some(e) => Err(format!("wgpu error: {e}")),
        },
        Ok(Err(e)) => Err(format!("{e}; wgpu error: {captured:?}")),
        Err(_) => Err(format!("wgpu panicked: {captured:?}")),
    }
}

/// On Linux prefer Vulkan so we don't dlopen EGL for every GPU just to
/// enumerate GL adapters; GL is the fallback when Vulkan is unavailable or
/// can't present. `WGPU_BACKEND` still overrides via `with_env`.
fn candidate_backends() -> Vec<wgpu::Backends> {
    if cfg!(target_os = "linux") {
        vec![wgpu::Backends::VULKAN, wgpu::Backends::GL]
    } else {
        vec![wgpu::Backends::all()]
    }
}

/// All surface-compatible adapters on `instance`, integrated first, then
/// discrete, virtual, and software adapters. Deduplicated by `AdapterInfo`.
fn candidate_adapters(
    instance: &wgpu::Instance,
    surface: &wgpu::Surface<'_>,
    backends: wgpu::Backends,
) -> Vec<wgpu::Adapter> {
    let mut out: Vec<wgpu::Adapter> = Vec::new();
    let mut seen: HashSet<wgpu::AdapterInfo> = HashSet::new();
    let mut push = |adapter: Result<wgpu::Adapter, wgpu::RequestAdapterError>| {
        if let Ok(a) = adapter
            && a.is_surface_supported(surface)
            && seen.insert(a.get_info())
        {
            out.push(a);
        }
    };
    for power in [
        wgpu::PowerPreference::HighPerformance,
        wgpu::PowerPreference::LowPower,
    ] {
        push(pollster::block_on(instance.request_adapter(
            &wgpu::RequestAdapterOptions {
                power_preference: power,
                force_fallback_adapter: false,
                compatible_surface: Some(surface),
                apply_limit_buckets: false,
            },
        )));
    }
    for adapter in pollster::block_on(instance.enumerate_adapters(backends)) {
        push(Ok(adapter));
    }
    push(pollster::block_on(instance.request_adapter(
        &wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            force_fallback_adapter: true,
            compatible_surface: Some(surface),
            apply_limit_buckets: false,
        },
    )));
    fn rank(adapter: &wgpu::Adapter) -> u8 {
        match adapter.get_info().device_type {
            wgpu::DeviceType::IntegratedGpu => 0,
            wgpu::DeviceType::DiscreteGpu => 1,
            wgpu::DeviceType::VirtualGpu => 2,
            wgpu::DeviceType::Cpu => 3,
            wgpu::DeviceType::Other => 4,
        }
    }
    out.sort_by_key(rank);
    out
}

/// Create a verified display context on `window` for `adapter`.
fn try_gpu_context(
    instance: &wgpu::Instance,
    window: Arc<Window>,
    adapter: &wgpu::Adapter,
    width: u32,
    height: u32,
) -> Result<GpuContext, String> {
    let surface = instance
        .create_surface(window.clone())
        .map_err(|e| format!("cannot create surface: {e}"))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Editor Device"),
        ..Default::default()
    }))
    .map_err(|e| format!("request_device failed: {e}"))?;
    let mut config = surface
        .get_default_config(adapter, width, height)
        .ok_or_else(|| "surface is not supported by the adapter".to_string())?;
    let caps = surface.get_capabilities(adapter);
    if caps
        .alpha_modes
        .contains(&wgpu::CompositeAlphaMode::PreMultiplied)
    {
        config.alpha_mode = wgpu::CompositeAlphaMode::PreMultiplied;
    } else if caps
        .alpha_modes
        .contains(&wgpu::CompositeAlphaMode::PostMultiplied)
    {
        config.alpha_mode = wgpu::CompositeAlphaMode::PostMultiplied;
    }
    probe_surface(&device, &queue, &surface, &config)?;
    Ok(GpuContext {
        instance: instance.clone(),
        window,
        device,
        queue,
        surface,
        config,
    })
}

/// Probe one adapter in a short-lived child process with its own Wayland
/// connection. On Wayland, a driver whose dmabufs the compositor rejects
/// triggers a protocol error that kills the *entire* connection, so a bad
/// adapter cannot be tried on the application's connection at all. winit
/// also forbids creating a second event loop in one process, hence the
/// subprocess (one per candidate, since a protocol error kills that
/// connection too).
///
/// Returns `None` if the probe could not run; in that case the caller
/// tries the adapter directly with error-scoped configuration.
#[cfg(target_os = "linux")]
fn isolated_adapter_probe(key: &AdapterKey) -> Option<bool> {
    let exe = std::env::current_exe().ok()?;
    let arg = serde_json::to_string(key).ok()?;
    let output = std::process::Command::new(exe)
        .arg("--templnote-probe-gpu")
        .arg(arg)
        .output()
        .ok()?;
    let stdout = String::from_utf8(output.stdout).ok()?;
    let line = stdout.lines().last()?;
    let verdict: ProbeVerdict = serde_json::from_str(line).ok()?;
    Some(verdict.working.contains(key))
}

#[cfg(not(target_os = "linux"))]
fn isolated_adapter_probe(_key: &AdapterKey) -> Option<bool> {
    None
}

/// Entry point for `--templnote-probe-gpu <AdapterKey JSON>`: try that
/// single adapter on a fresh display connection and print a JSON verdict.
#[cfg(target_os = "linux")]
pub fn run_gpu_probe_child(key_json: &str) -> ! {
    use winit::application::ApplicationHandler;
    use winit::event_loop::{ActiveEventLoop, EventLoop};

    let Ok(key) = serde_json::from_str::<AdapterKey>(key_json) else {
        println!(
            "{}",
            serde_json::to_string(&ProbeVerdict::default()).unwrap()
        );
        std::process::exit(0);
    };

    struct ProbeApp {
        key: AdapterKey,
    }

    impl ApplicationHandler<()> for ProbeApp {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            let mut verdict = ProbeVerdict::default();
            let display_handle = event_loop.owned_display_handle();
            let make_window = || {
                let attrs = Window::default_attributes()
                    .with_title("templnote-probe")
                    .with_decorations(false)
                    .with_transparent(true)
                    .with_inner_size(winit::dpi::LogicalSize::new(320.0, 240.0));
                #[cfg(target_os = "linux")]
                let attrs = {
                    let attrs = winit::platform::wayland::WindowAttributesExtWayland::with_name(
                        attrs,
                        "templnote",
                        "templnote",
                    );
                    winit::platform::x11::WindowAttributesExtX11::with_name(
                        attrs,
                        "templnote",
                        "templnote",
                    )
                };
                Arc::new(event_loop.create_window(attrs).unwrap())
            };
            let backends = candidate_backends();
            for backend in backends {
                let mut desc = wgpu::InstanceDescriptor::new_with_display_handle(Box::new(
                    display_handle.clone(),
                ));
                desc.backends = backend;
                let desc = desc.with_env();
                let effective = desc.backends;
                if !effective.contains(wgpu::Backends::from_comma_list(&self.key.backend)) {
                    continue;
                }
                let instance = wgpu::Instance::new(desc);
                let Ok(enum_window) =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make_window()))
                else {
                    break;
                };
                let size = enum_window.inner_size();
                let width = size.width.max(1);
                let height = size.height.max(1);
                let Ok(Ok(enum_surface)) =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        instance.create_surface(enum_window.clone())
                    }))
                else {
                    break;
                };
                let adapters = candidate_adapters(&instance, &enum_surface, effective);
                if std::env::var("TEMPLNOTE_GPU_DEBUG").is_ok() {
                    eprintln!(
                        "probe child: target={:?} candidates={:?}",
                        self.key,
                        adapters
                            .iter()
                            .map(|a| AdapterKey::from(&a.get_info()))
                            .collect::<Vec<_>>()
                    );
                }
                drop(enum_surface);
                drop(enum_window);
                let Some(adapter) = adapters
                    .iter()
                    .find(|a| AdapterKey::from(&a.get_info()) == self.key)
                    .cloned()
                else {
                    continue;
                };
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    try_gpu_context(&instance, make_window(), &adapter, width, height)
                }));
                match outcome {
                    Ok(Ok(ctx)) => {
                        verdict.working.insert(self.key.clone());
                        drop(ctx);
                    }
                    Ok(Err(_)) | Err(_) => {
                        verdict.failed.insert(self.key.clone());
                    }
                }
                break;
            }
            println!("{}", serde_json::to_string(&verdict).unwrap());
            // A rejected dmabuf can kill this probe's Wayland connection;
            // avoid tearing down winit state on a dead connection.
            std::process::exit(0);
        }

        fn window_event(
            &mut self,
            _event_loop: &ActiveEventLoop,
            _window_id: winit::window::WindowId,
            _event: winit::event::WindowEvent,
        ) {
        }
    }

    let Ok(event_loop) = EventLoop::<()>::new() else {
        println!(
            "{}",
            serde_json::to_string(&ProbeVerdict::default()).unwrap()
        );
        std::process::exit(0);
    };
    let mut app = ProbeApp { key };
    let _ = event_loop.run_app(&mut app);
    println!(
        "{}",
        serde_json::to_string(&ProbeVerdict::default()).unwrap()
    );
    std::process::exit(0);
}

/// Find an adapter + surface pair that can genuinely present on this
/// display, without assuming any particular vendor or ICD.
fn create_gpu_context(
    make_window: &dyn Fn() -> Arc<Window>,
    make_display_handle: &dyn Fn() -> OwnedDisplayHandle,
) -> Result<GpuContext, String> {
    let mut tried_backends: HashSet<wgpu::Backends> = HashSet::new();
    let mut errors: Vec<String> = Vec::new();

    for backend in candidate_backends() {
        let mut desc =
            wgpu::InstanceDescriptor::new_with_display_handle(Box::new(make_display_handle()));
        desc.backends = backend;
        let desc = desc.with_env();
        let backends = desc.backends;
        if !tried_backends.insert(backends) {
            continue;
        }
        let instance = wgpu::Instance::new(desc);
        // Enumerate on a disposable window; adapters belong to the
        // instance, not the window/surface.
        let enum_window = make_window();
        let size = enum_window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let Ok(enum_surface) = instance.create_surface(enum_window.clone()) else {
            errors.push(format!("{backends:?}: cannot create surface"));
            drop(enum_window);
            continue;
        };
        let adapters = candidate_adapters(&instance, &enum_surface, backends);
        drop(enum_surface);
        drop(enum_window);
        if adapters.is_empty() {
            errors.push(format!("{backends:?}: no surface-compatible adapters"));
            continue;
        }

        for adapter in adapters {
            let info = adapter.get_info();
            let label = format!(
                "{:?} {} ({:?}, vendor {:#x}, device {:#x})",
                info.backend, info.name, info.device_type, info.vendor, info.device
            );
            // Only touch the application's Wayland connection with an
            // adapter already proven to present on a separate connection.
            if isolated_adapter_probe(&AdapterKey::from(&info)) == Some(false) {
                errors.push(format!("{label}: rejected by isolated present probe"));
                continue;
            }
            match try_gpu_context(&instance, make_window(), &adapter, width, height) {
                Ok(ctx) => {
                    let short_label = format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type);
                    let _ = ACTIVE_GPU_LABEL.set(short_label.clone());
                    eprintln!("templnote: using GPU: {short_label}");
                    if !errors.is_empty() {
                        eprintln!("templnote: rejected GPU candidates: {}", errors.join("; "));
                    }
                    return Ok(ctx);
                }
                Err(e) => errors.push(format!("{label}: {e}")),
            }
        }
    }
    Err(format!("no usable GPU adapter: {}", errors.join("; ")))
}

/// Lazy-shaping band around the viewport (unscrolled px): blocks
/// outside it get estimated heights instead of shaped buffers, so a
/// 100k-block document does not shape/cache every block at load
/// (that was ~38 KiB of shaped buffer per block, retained forever).
const SHAPE_MARGIN_BEFORE: f32 = 1200.0;
const SHAPE_MARGIN_AFTER: f32 = 3600.0;

/// Estimated wrapped-line count for a block at `max_width` without
/// shaping: chars-per-line from an average glyph advance (~0.55em),
/// honoring explicit newlines. Only used for offscreen blocks far
/// from the viewport; heights become exact once a block is shaped.
fn estimate_block_lines(block: &editor_core::Block, max_width: f32, font_size: f32) -> usize {
    let chars_per_line = (max_width / (font_size * 0.55)).max(4.0);
    let mut lines = 0usize;
    for span in &block.content {
        for seg in span.text.split('\n') {
            // Byte length (O(1)) instead of chars().count() (O(n)
            // per span per frame): extrapolate the char count
            // from a bounded 256-byte sample's bytes/char ratio.
            // This only sizes offscreen placeholders, so small
            // estimation error for mixed-width text is fine.
            let est_chars = if seg.is_empty() {
                0.0
            } else {
                let sample_end = seg.len().min(256);
                let mut sample_end = sample_end;
                while sample_end > 0 && !seg.is_char_boundary(sample_end) {
                    sample_end -= 1;
                }
                let sample_chars = seg[..sample_end].chars().count().max(1) as f32;
                let bytes_per_char = (sample_end as f32 / sample_chars).max(1.0);
                seg.len() as f32 / bytes_per_char
            };
            lines += ((est_chars / chars_per_line).ceil() as usize).max(1);
        }
    }
    lines.max(1)
}

/// Frame interval for the window's current monitor refresh rate,
/// clamped to [4ms, 17ms] (60Hz fallback when unknown).
fn monitor_frame_interval(window: &Window) -> Option<std::time::Duration> {
    // None until the compositor has advertised the output's modes
    // (not yet populated when the window is first created); the
    // caller retries until this succeeds.
    let mhz = window.current_monitor()?.refresh_rate_millihertz()?;
    let hz = ((mhz + 500) / 1000).max(1).clamp(24, 360);
    let interval = std::time::Duration::from_secs_f32(1.0 / hz as f32).clamp(
        std::time::Duration::from_millis(4),
        std::time::Duration::from_millis(17),
    );
    if std::env::var("RENDER_STATS").is_ok_and(|v| v == "1") {
        eprintln!("frame interval: {interval:?} (refresh {hz}Hz)");
    }
    Some(interval)
}

impl Renderer {
    pub fn unsaved_dialog_animating(&self) -> bool {
        !self.unsaved_dialog_alpha.settled(0.01)
    }

    pub fn delete_dialog_animating(&self) -> bool {
        !self.delete_dialog_alpha.settled(0.01)
    }

    pub fn set_delete_dialog(&mut self, dialog: Option<(String, String)>) {
        let changed = self.delete_dialog != dialog;
        if let Some(ref d) = dialog {
            self.last_delete_dialog_text = Some(d.clone());
        }
        if changed {
            let was_open = self.delete_dialog.is_some();
            self.delete_dialog = dialog;
            if self.delete_dialog.is_some() && !was_open {
                self.delete_dialog_step_at = Instant::now();
                self.delete_dialog_alpha.retarget(1.0);
                // Seed immediate visual response on the very first frame.
                self.delete_dialog_alpha.step(0.016);
            } else if self.delete_dialog.is_none() && was_open {
                self.delete_dialog_step_at = Instant::now();
                self.delete_dialog_alpha.retarget(0.0);
            }
            self.scene_epoch = self.scene_epoch.wrapping_add(1);
        }
    }

    pub fn delete_dialog_at_point(&self, x: f32, y: f32) -> Option<u8> {
        self.last_delete_dialog_hits
            .iter()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(_, _, _, _, action)| *action)
    }

    pub fn new(
        make_window: &dyn Fn() -> Arc<Window>,
        make_display_handle: &dyn Fn() -> OwnedDisplayHandle,
        media_waker: Option<winit::event_loop::EventLoopProxy<crate::AppUserEvent>>,
    ) -> (Arc<Window>, Self) {
        let GpuContext {
            instance,
            window,
            device,
            queue,
            surface,
            config,
        } = create_gpu_context(make_window, make_display_handle)
            .expect("Failed to initialize a usable GPU adapter");

        let (frame_interval, frame_interval_known) = monitor_frame_interval(&window)
            .map_or((std::time::Duration::from_millis(16), false), |d| (d, true));
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let os_scale = (window.scale_factor() as f32).max(0.01);

        let cache = Cache::new(&device);
        let mut atlas = TextAtlas::new(&device, &queue, &cache, config.format);
        let text_renderer =
            TextRenderer::new(&mut atlas, &device, wgpu::MultisampleState::default(), None);
        let overlay_text_renderer =
            TextRenderer::new(&mut atlas, &device, wgpu::MultisampleState::default(), None);
        let viewport = Viewport::new(&device, &cache);

        let (globals_buffer, globals_layout, globals_bind_group) =
            create_globals(&device, width, height);
        let quad_pipeline = create_instanced_quad_pipeline(
            &device,
            config.format,
            &globals_layout,
            include_str!("quad.wgsl"),
            "Quad",
        );
        let fade_pipeline = create_instanced_quad_pipeline(
            &device,
            config.format,
            &globals_layout,
            include_str!("fade.wgsl"),
            "Fade",
        );
        let page_divider_pipeline = create_instanced_quad_pipeline(
            &device,
            config.format,
            &globals_layout,
            include_str!("page_divider.wgsl"),
            "Page Divider",
        );
        let shadow_pipeline = create_instanced_quad_pipeline(
            &device,
            config.format,
            &globals_layout,
            include_str!("shadow.wgsl"),
            "Shadow",
        );
        let rounded_quad_pipeline =
            create_rounded_quad_pipeline(&device, config.format, &globals_layout);
        let (blit_pipeline, blit_layout, scene_blit_layout, blit_sampler) =
            create_blit_pipeline(&device, config.format);
        let media_pipeline =
            create_media_pipeline(&device, config.format, &blit_layout, &globals_layout);
        let drag_pipeline = create_media_pipeline_with_shader(
            &device,
            config.format,
            &blit_layout,
            &globals_layout,
            DRAG_SHADER,
            "Drag Shader",
            "Drag Pipeline",
        );
        let snow = snow3d::SnowTheme::new(&device, config.format);
        let bloom = snow3d::BloomChain::new(&device, config.format);
        let backdrop = backdrop::Backdrop::new(&device, &queue, config.format);

        // System fonts are mmap-backed by fontdb and only touched
        // pages become resident; bundled defaults are added zero-copy
        // from static slices (no per-face Vec copies on the heap).
        let mut font_system = FontSystem::new();
        for data in BUNDLED_FONTS {
            font_system
                .db_mut()
                .load_font_source(fontdb::Source::Binary(
                    Arc::new(data) as Arc<dyn AsRef<[u8]> + Send + Sync>
                ));
        }

        let fade_uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Fade Uniform"),
            contents: bytemuck::bytes_of(&[1.0f32, 0.0, 0.0, 0.0]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let corner_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rounded_corners"),
            source: wgpu::ShaderSource::Wgsl(
                r#"
struct CornerParams {
    size: vec2<f32>,
    radius: f32,
    _pad: f32,
};
@group(0) @binding(0) var<uniform> params: CornerParams;

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return vec4<f32>(pos[idx], 0.0, 1.0);
}

fn corner_sdf(pos: vec2<f32>, half: vec2<f32>, radius: f32) -> f32 {
    let p = abs(pos - half) - (half - vec2<f32>(radius));
    return length(max(p, vec2<f32>(0.0))) + min(max(p.x, p.y), 0.0) - radius;
}

@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let half = params.size * 0.5;
    let r = params.radius;
    let d0 = corner_sdf(frag.xy, half, r);
    // Compute fwidth in uniform control flow (required by WGSL).
    let aa = max(fwidth(d0) * 0.65, 0.5);
    // Fast path: interior pixels far from any corner stay untouched.
    if d0 < -2.0 {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    if d0 > 2.0 {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    // 4x rotated-grid supersampling (RGSS) with smoothstep AA
    // for silky-smooth anti-aliased corners at any DPI/scale.
    let s0 = 1.0 - smoothstep(-aa, aa, corner_sdf(frag.xy + vec2<f32>(-0.375, -0.125), half, r));
    let s1 = 1.0 - smoothstep(-aa, aa, corner_sdf(frag.xy + vec2<f32>( 0.125, -0.375), half, r));
    let s2 = 1.0 - smoothstep(-aa, aa, corner_sdf(frag.xy + vec2<f32>( 0.375,  0.125), half, r));
    let s3 = 1.0 - smoothstep(-aa, aa, corner_sdf(frag.xy + vec2<f32>(-0.125,  0.375), half, r));
    let alpha = (s0 + s1 + s2 + s3) * 0.25;
    // Subtle 1px hairline border along the inside of the rounded edge.
    let border_band = smoothstep(-2.0, -0.5, d0) * (1.0 - smoothstep(-0.5, 0.5, d0));
    let border_tint = border_band * 0.14;
    return vec4<f32>(border_tint, border_tint, border_tint, alpha);
}
"#
                .into(),
            ),
        });
        let corner_params_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("corner_params"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let corner_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("corner_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let corner_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("corner_bind_group"),
            layout: &corner_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: corner_params_buf.as_entire_binding(),
            }],
        });
        let corner_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("corner_pl"),
            bind_group_layouts: &[Some(&corner_bgl)],
            immediate_size: 0,
        });
        let corner_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("corner_pipeline"),
            layout: Some(&corner_pl),
            vertex: wgpu::VertexState {
                module: &corner_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &corner_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::SrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::Zero,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let renderer = Self {
            device,
            queue,
            instance,
            window: window.clone(),
            surface,
            config,
            font_system,
            atlas,
            text_error_logged: false,
            swash_cache: SwashCache::new(),
            text_renderer,
            overlay_text_renderer,
            viewport,
            quad_pipeline,
            rounded_quad_pipeline,
            corner_pipeline,
            corner_params_buf,
            corner_bind_group,
            fade_pipeline,
            page_divider_pipeline,
            shadow_pipeline,
            globals_buffer,
            globals_bind_group,
            buffer_cache: HashMap::new(),
            preview_text_cache: HashMap::new(),
            prefix_cache: HashMap::new(),
            title_cache: None,
            last_title_buffer: None,
            last_title_origin_screen: None,
            last_title_caret_screen: None,
            last_meta_caret_screen: None,
            last_rename_caret_screen: None,
            last_switcher_caret_screen: None,
            last_emoji_caret_screen: None,
            last_db_caret_screen: None,
            chip_cache: HashMap::new(),
            label_cache: HashMap::new(),
            last_cover_band_screen: None,
            last_cover_ranges: (0.0, 0.0),
            last_cover_geom: None,
            last_cover_buttons: Vec::new(),
            last_title_rect_screen: None,
            last_title_zone_screen: None,
            last_page_copy_hit: None,
            last_tag_hits_screen: Vec::new(),
            last_add_cover_screen: None,
            last_add_tag_screen: None,
            last_separator_hits_screen: Vec::new(),
            drag_preview: None,
            marquee_rect: None,
            drag_x_offset: 0.0,
            resizing: false,
            resize_at_limit: false,
            last_group_hits_screen: Vec::new(),
            quad_buffer: None,
            quad_capacity: 0,
            caret_buffer: None,
            blit_pipeline,
            blit_layout,
            scene_blit_layout,
            blit_sampler,
            blit_bind_group: None,
            media_pipeline,
            drag_pipeline,
            media_decoder: MediaDecoder::new(media_waker),
            media_in_flight: HashSet::new(),
            media_wanted: HashSet::new(),
            decoded_cover_trims: Vec::new(),
            media_labels: HashMap::new(),
            media_textures: HashMap::new(),
            media_bind_groups: HashMap::new(),
            media_buffer: None,
            media_capacity: 0,
            scene_epoch: 0,
            pane_rects: Vec::new(),
            active_pane_id: None,
            pane_content_signature: 0,
            last_sidebar_hits: Vec::new(),
            tree_drop_node: None,
            last_gutter_hits: Vec::new(),
            last_block_menu_hits: Vec::new(),
            last_block_submenu_hits: Vec::new(),
            last_block_menu_panels: (None, None),
            gutter_alphas: Vec::new(),
            block_glide_offsets: std::collections::HashMap::new(),
            drag_texture: None,
            drag_texture_cap: (0, 0),
            drag_capture_physical: (0, 0),
            drag_capture_logical: (0.0, 0.0, 0.0, 0.0),
            drag_capture_active: false,
            drag_top: 0.0,
            drag_instance_buffer: None,
            drag_shadow_buffer: None,
            drag_gutter_block: None,
            last_base_x: 0.0,
            last_column_width: 720.0,
            last_sidebar_trash_hits: Vec::new(),
            last_table_hits: Vec::new(),
            last_db_hits: Vec::new(),
            last_row_prop_hits: Vec::new(),
            last_switcher_hits: Vec::new(),
            last_slash_hits: Vec::new(),
            last_link_popup_hits: Vec::new(),
            debug_borders: false,
            last_debug_labels: Vec::new(),
            source_blocks: HashSet::new(),
            broken_hrefs: HashSet::new(),
            last_settings_hits: Vec::new(),
            last_font_dropdown_hits: Vec::new(),
            last_emoji_hits: Vec::new(),
            last_settings_button: None,
            last_blur_slider: None,
            last_table_focus: None,
            last_toggle_hits: Vec::new(),
            table_carets: HashMap::new(),
            table_sels: HashMap::new(),
            table_flashes: HashMap::new(),
            last_settings_rect: None,
            last_home_rect: None,
            last_home_hits: Vec::new(),
            last_buffer_hits: Vec::new(),
            last_right_hits: Vec::new(),
            last_right_trash_hits: Vec::new(),
            last_toolbar_hits: Vec::new(),
            last_window_control_hits: Vec::new(),
            last_panel_header_hits: Vec::new(),
            last_unsaved_hits: Vec::new(),
            unsaved_dialog_alpha: crate::Spring::new(0.0, 0.0, 350.0, 37.0),
            unsaved_dialog_step_at: Instant::now(),
            delete_dialog: None,
            last_delete_dialog_text: None,
            last_delete_dialog_hits: Vec::new(),
            delete_dialog_alpha: crate::Spring::new(0.0, 0.0, 420.0, 32.0),
            delete_dialog_step_at: Instant::now(),
            unsaved_save_all_visible: false,
            last_link_hits: Vec::new(),
            database_page_ids: HashMap::new(),
            last_scrollbar: None,
            scrollbar_alpha: Spring::hover(),
            scrollbar_hot: false,
            scrollbar_last_offset: 0.0,
            scrollbar_last_activity: None,
            scroll_vel_smooth: 0.0,
            scroll_seen_offset: 0.0,
            scroll_seen_at: None,
            last_left_divider_x: None,
            last_right_divider_x: None,
            scene_texture: None,
            previous_scene_texture: None,
            scene_key: None,
            stats_enabled: std::env::var("RENDER_STATS")
                .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true")),
            full_frames: 0,
            blit_frames: 0,
            frame_blocks: Vec::new(),
            frame_lines: Vec::new(),
            media_last_used: HashMap::new(),
            media_tick: 0,
            fade_uniform,
            caret_offset: (0.0, 0.0),
            caret_alpha: 0.55,
            selection_alpha: 1.0,
            prev_active_block: None,
            insert_flash: None,
            theme: Theme::dark(),
            editor_palette: EDITOR_DARK,
            show_line_numbers: false,
            editor_font: "Charter".to_string(),
            editor_size_pt: 11.0,
            frame_interval,
            frame_interval_known,
            ui_font: "IBM Plex Sans".to_string(),
            code_font: "Lilex".to_string(),
            scroll_offset: 0.0,
            content_height: 0.0,
            os_scale,
            zoom: 1.0,
            scale: os_scale,
            caret_after: false,
            doc_caret_style: CaretStyle::Line,
            ime_preedit: None,
            snow,
            bloom,
            backdrop,
            pending_frost: Vec::new(),
            pending_rounded_frost: Vec::new(),
            pending_card_quads: Vec::new(),
            pending_card_borders: Vec::new(),
            pending_bar_frost: Vec::new(),
            pending_bar_rounded_frost: Vec::new(),
            pending_overlay_frost: Vec::new(),
            depth_texture: None,
            last_snow_frame: None,
            last_snow_scroll: 0.0,
        };

        (window, renderer)
    }

    /// Effective scale (OS scale × user zoom).
    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    pub fn logical_width(&self) -> f32 {
        self.config.width as f32 / self.scale
    }

    pub fn logical_height(&self) -> f32 {
        self.config.height as f32 / self.scale
    }

    /// Height available to the active pane's document viewport.
    pub fn view_height(&self) -> f32 {
        self.active_pane_id
            .and_then(|id| self.pane_rects.iter().find(|pane| pane.0 == id))
            .map(|pane| pane.4)
            .unwrap_or_else(|| (self.logical_height() - TOOLBAR_H - STATUS_H).max(1.0))
            .max(1.0)
    }

    /// Updates the OS display scale (window moved to another monitor /
    /// scale-factor change). Invalidates the cached scene.
    pub fn set_os_scale(&mut self, scale_factor: f64) {
        let os_scale = (scale_factor as f32).max(0.01);
        if (os_scale - self.os_scale).abs() < f32::EPSILON {
            return;
        }
        self.os_scale = os_scale;
        self.scale = self.os_scale * self.zoom;
        self.scene_epoch += 1;
        self.clamp_scroll();
    }

    /// Applies the three font-category choices (editor/ui/code),
    /// invalidating shaped-buffer caches so text re-shapes at once.
    pub fn set_fonts(&mut self, editor: &str, ui: &str, code: &str) {
        self.editor_font = editor.to_string();
        self.ui_font = ui.to_string();
        self.code_font = code.to_string();
        self.buffer_cache.clear();
        self.prefix_cache.clear();
        self.title_cache = None;
        self.chip_cache.clear();
        self.label_cache.clear();
        self.scene_epoch += 1;
    }

    /// Editor body size in layout px: 1pt = 96/72 px at 100% zoom
    /// (the global zoom/OS scale multiply on top at upload).
    pub fn body_px(&self) -> f32 {
        self.editor_size_pt * (96.0 / 72.0)
    }

    /// Code size in layout px: body −1pt, floored at 8pt.
    pub fn code_px(&self) -> f32 {
        (self.editor_size_pt - 1.0).max(8.0) * (96.0 / 72.0)
    }

    /// Body line height in layout px (1.5× body font size).
    pub fn body_line_px(&self) -> f32 {
        self.body_px() * 1.5
    }

    /// Target interval between animation frames (display refresh).
    pub fn frame_interval(&self) -> std::time::Duration {
        self.frame_interval
    }

    /// Re-reads the refresh rate (monitor changed / scale changed).
    /// Returns true when a real monitor value is now known.
    pub fn update_frame_interval(&mut self, window: &Window) -> bool {
        match monitor_frame_interval(window) {
            Some(d) => {
                self.frame_interval = d;
                self.frame_interval_known = true;
                true
            }
            None => false,
        }
    }

    pub fn frame_interval_known(&self) -> bool {
        self.frame_interval_known
    }

    /// Sets the editor body size in points; clears shaped caches so
    /// every block re-wraps at the new size on the next frame.
    pub fn set_editor_font_size(&mut self, pt: f32) {
        let pt = pt.clamp(8.0, 48.0);
        if (pt - self.editor_size_pt).abs() < f32::EPSILON {
            return;
        }
        self.editor_size_pt = pt;
        self.buffer_cache.clear();
        self.prefix_cache.clear();
        self.scene_epoch += 1;
    }

    /// Sets the transient caret-slide offset (logical px).
    pub fn set_caret_offset(&mut self, offset: (f32, f32)) {
        self.caret_offset = offset;
    }

    /// Sets the selection-highlight fade-in alpha multiplier.
    pub fn set_selection_alpha(&mut self, alpha: f32) {
        self.selection_alpha = alpha.clamp(0.0, 1.0);
    }

    /// Caret color follows the preset accent at a steady translucent
    /// alpha, with caller-provided opacity for popup transitions.
    fn caret_color(&self, alpha: f32) -> [f32; 4] {
        self.theme.accent4(alpha * self.caret_alpha)
    }

    fn cached_math_preview(&mut self, block_id: &str, src: &str) -> String {
        use std::hash::Hash;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        src.hash(&mut hasher);
        let key = (block_id.to_owned(), hasher.finish(), true);
        if let Some(v) = self.preview_text_cache.get(&key) {
            return v.clone();
        }
        let rendered = editor_core::render_math_preview(src);
        if self.preview_text_cache.len() > 256 {
            self.preview_text_cache.clear();
        }
        self.preview_text_cache.insert(key, rendered.clone());
        rendered
    }

    fn cached_diagram_preview(&mut self, block_id: &str, src: &str) -> String {
        use std::hash::Hash;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        src.hash(&mut hasher);
        let key = (block_id.to_owned(), hasher.finish(), false);
        if let Some(v) = self.preview_text_cache.get(&key) {
            return v.clone();
        }
        let rendered = editor_core::render_diagram_preview(src);
        if self.preview_text_cache.len() > 256 {
            self.preview_text_cache.clear();
        }
        self.preview_text_cache.insert(key, rendered.clone());
        rendered
    }

    /// Sets the page-crossfade alpha for the blit (1.0 = opaque).
    pub fn insert_flash_active(&self) -> bool {
        false
    }

    /// Preserve the currently displayed scene and begin a GPU-only
    /// blend to the next rendered scene.
    pub fn begin_scene_transition(&mut self) {
        let Some(current) = self.scene_texture.as_ref() else {
            return;
        };
        let previous = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Previous Scene"),
            size: wgpu::Extent3d {
                width: self.config.width,
                height: self.config.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.config.format,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Capture Previous Scene"),
            });
        encoder.copy_texture_to_texture(
            current.as_image_copy(),
            previous.as_image_copy(),
            wgpu::Extent3d {
                width: self.config.width,
                height: self.config.height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(Some(encoder.finish()));
        self.previous_scene_texture = Some(previous);
        self.blit_bind_group = None;
        self.queue.write_buffer(
            &self.fade_uniform,
            0,
            bytemuck::bytes_of(&[0.0f32, 0.0, 0.0, 0.0]),
        );
    }

    pub fn set_scene_blend(&self, t: f32) {
        self.queue.write_buffer(
            &self.fade_uniform,
            0,
            bytemuck::bytes_of(&[t.clamp(0.0, 1.0), 0.0, 0.0, 0.0]),
        );
    }

    /// Enables/disables the trial 3D snow theme.
    /// Sets the app background (`none` / `gradient:N` /
    /// `wallpaper:/path`) and invalidates the cached scene.
    pub fn set_background(&mut self, spec: &str) {
        self.backdrop.set_source(&self.device, &self.queue, spec);
        self.scene_epoch += 1;
    }

    pub fn set_backdrop_blur(&mut self, level: f32) {
        self.backdrop.set_blur_level(level);
        self.scene_epoch += 1;
    }

    pub fn bump_scene_epoch(&mut self) {
        self.scene_epoch += 1;
    }

    pub fn set_pane_layout(&mut self, active: u64, panes: Vec<(u64, f32, f32, f32, f32)>) {
        if self.active_pane_id != Some(active) || self.pane_rects != panes {
            self.active_pane_id = Some(active);
            self.pane_rects = panes;
            self.scene_epoch = self.scene_epoch.wrapping_add(1);
        }
    }

    pub fn backdrop_transitioning(&self) -> bool {
        self.backdrop.transitioning()
    }

    pub fn backdrop_pending(&self) -> bool {
        self.backdrop.has_pending()
    }

    pub fn backdrop_on(&self) -> bool {
        // Independent of theme: any active backdrop (gradient or
        // wallpaper, in any preset incl. Sepia) frosts the panels.
        self.backdrop.enabled()
    }

    pub fn set_snow_theme(&mut self, on: bool) {
        // Snow is a dark-surface effect; ignored on light presets
        // (the dark Sepia preset keeps snow like other dark presets).
        if on && self.theme.light {
            return;
        }
        self.snow.set_enabled(on);
    }

    pub fn snow_active(&self) -> bool {
        self.snow.active() && !self.theme.light
    }

    /// Switches the color palette to a preset's data-driven
    /// palette (see `themes::registry`). Invalidates the cached
    /// scene; light presets also force the dark-only snow off.
    pub fn set_theme_palette(&mut self, theme: Theme) {
        if self.theme != theme {
            if theme.light {
                self.snow.set_enabled(false);
            }
            self.editor_palette = EditorPalette::for_light(theme.light);
            self.theme = theme;
            // Shaped buffers bake glyph colours in at shaping
            // time; drop the block/prefix caches so text
            // re-shapes with the new palette's ink instead of
            // keeping the previous mode's. (Title/chip/label
            // caches key on the family/colour already.)
            self.buffer_cache.clear();
            self.prefix_cache.clear();
            self.scene_epoch += 1;
        }
    }

    /// Sets a data-driven gradient backdrop (stops + optional
    /// banding tint). Independent of the wallpaper source: the
    /// caller chooses gradient vs solid vs wallpaper.
    pub fn set_backdrop_gradient(
        &mut self,
        stops: [[f32; 3]; 6],
        band_color: [f32; 3],
        band_strength: f32,
        pattern: f32,
    ) {
        self.backdrop
            .set_gradient(stops, band_color, band_strength, pattern);
        self.scene_epoch += 1;
    }

    fn ensure_depth_view(&mut self) -> Option<wgpu::TextureView> {
        let (w, h) = (self.config.width, self.config.height);
        let needs = match &self.depth_texture {
            Some(t) => t.width() != w || t.height() != h,
            None => true,
        };
        if needs {
            self.depth_texture = Some(self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Snow3D Depth"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Depth24Plus,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            }));
        }
        self.depth_texture
            .as_ref()
            .map(|t| t.create_view(&wgpu::TextureViewDescriptor::default()))
    }

    /// Updates + draws the 3D snow pass into `encoder` over `view`.
    fn draw_snow(&mut self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView) {
        if !self.snow.active() {
            return;
        }
        let lw = self.logical_width();
        let lh = self.logical_height();
        let now = Instant::now();
        let dt = self
            .last_snow_frame
            .map_or(0.016, |t| now.duration_since(t).as_secs_f32());
        self.last_snow_frame = Some(now);
        let scroll_delta = self.scroll_offset - self.last_snow_scroll;
        self.last_snow_scroll = self.scroll_offset;
        let left_edge = self.last_left_divider_x;
        let right_edge = self.last_right_divider_x;
        self.snow
            .update(&self.queue, dt, lw, lh, left_edge, right_edge, scroll_delta);
        let Some(depth_view) = self.ensure_depth_view() else {
            return;
        };
        if !self
            .bloom
            .ensure(&self.device, self.config.width, self.config.height)
        {
            return;
        }
        let Some(snow_view) = self.bloom.snow_view() else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Snow3D Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &snow_view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 0.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        self.snow.draw(&mut pass);
        drop(pass);
        self.bloom
            .composite(&self.device, &self.queue, encoder, view);
    }

    /// All font family names known to the font DB (system + bundled),
    /// deduplicated and sorted. Feeds the settings font dropdowns.
    pub fn available_font_families(&mut self) -> Vec<String> {
        let mut families = std::collections::BTreeSet::new();
        for face in self.font_system.db_mut().faces() {
            if let Some((name, _)) = face.families.first() {
                families.insert(name.clone());
            }
        }
        families.into_iter().collect()
    }

    /// Sets the user zoom level (clamped to 0.5..=3.0), applied on top
    /// of the OS scale. Invalidates the cached scene.
    pub fn set_zoom(&mut self, zoom: f32) {
        let zoom = zoom.clamp(0.5, 3.0);
        if (zoom - self.zoom).abs() < f32::EPSILON {
            return;
        }
        self.zoom = zoom;
        self.scale = self.os_scale * self.zoom;
        self.scene_epoch += 1;
        self.clamp_scroll();
    }

    /// Sets caret affinity at soft-wrap boundaries.
    pub fn set_caret_after(&mut self, after: bool) {
        self.caret_after = after;
    }

    /// Sets the document editor's caret shape (Vim mode).
    pub fn set_doc_caret_style(&mut self, style: CaretStyle) {
        if self.doc_caret_style != style {
            self.doc_caret_style = style;
            self.scene_epoch += 1;
        }
    }

    /// (block, alpha) gutter-icon fades for this frame (hover
    /// springs from the app layer; the dragged block is forced to
    /// full alpha at draw time).
    pub fn set_gutter_alphas(&mut self, alphas: Vec<(BlockPath, f32)>) {
        self.gutter_alphas = alphas;
    }

    /// Per-block visual y offsets (drag FLIP animation), keyed by
    /// block id; applied to laid-out positions only, never to the
    /// layout stacking itself.
    pub fn set_block_glides(&mut self, glides: Vec<(String, f32)>) {
        self.block_glide_offsets = glides.into_iter().collect();
    }

    /// Whether the GPU drag layer captured a block (base scene
    /// hides it; it composites as a textured quad instead).
    pub fn drag_active(&self) -> bool {
        self.drag_capture_active
    }

    /// Whether this block is currently hidden from the base
    /// scene (captured into the GPU drag layer).
    fn is_drag_hidden(&self, path: BlockPath) -> bool {
        self.drag_capture_active && self.drag_gutter_block == Some(path)
    }

    /// Copies the block's current rendered pixels from the scene
    /// texture into the drag texture and hides it from the base
    /// scene. Returns false when no scene/block is available yet
    /// (caller falls back to glide-offset floating). Idempotent
    /// while a capture is active.
    pub fn begin_drag_capture(&mut self, path: BlockPath) -> bool {
        if self.drag_capture_active {
            return true;
        }
        let Some(fb) = self
            .frame_blocks
            .iter()
            .find(|b| b.path == path && b.height > 0.0)
        else {
            return false;
        };
        let x0 = (fb.prefix_left - 36.0).max(0.0);
        let x1 = fb.prefix_left + fb.width + 36.0;
        let y0 = (fb.top - 2.0).max(0.0);
        let y1 = fb.top + fb.height + 2.0;
        if self.begin_drag_capture_rect(x0, y0, x1, y1) {
            self.drag_gutter_block = Some(path);
            true
        } else {
            false
        }
    }

    /// Captures an arbitrary screen rect (logical coords) from
    /// the scene texture as the floating drag ghost (tree rows).
    pub fn begin_drag_capture_rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) -> bool {
        if self.drag_capture_active {
            return true;
        }
        let Some(scene) = self.scene_texture.clone() else {
            return false;
        };
        let scale = self.scale;
        let px = |v: f32| (v * scale).round() as u32;
        let cx = px(x0).min(self.config.width.saturating_sub(1));
        let cy = px(y0).min(self.config.height.saturating_sub(1));
        let cw = px(x1).saturating_sub(cx).min(self.config.width - cx).max(1);
        let ch = px(y1)
            .saturating_sub(cy)
            .min(self.config.height - cy)
            .max(1);
        if self.drag_texture.is_none()
            || self.drag_texture_cap.0 < cw
            || self.drag_texture_cap.1 < ch
        {
            self.drag_texture = Some(self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Drag Capture"),
                size: wgpu::Extent3d {
                    width: cw,
                    height: ch,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.config.format,
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            }));
            self.drag_texture_cap = (cw, ch);
            self.media_bind_groups.remove("__drag__");
        }
        let tex = self.drag_texture.clone().unwrap();
        self.media_textures.insert(
            "__drag__".to_string(),
            MediaTexture {
                texture: tex.clone(),
                width: cw,
                height: ch,
            },
        );
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Drag Capture Copy"),
            });
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &scene,
                mip_level: 0,
                origin: wgpu::Origin3d { x: cx, y: cy, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d { x: 0, y: 0, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: cw,
                height: ch,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(Some(encoder.finish()));
        self.drag_capture_active = true;
        self.drag_capture_physical = (cw, ch);
        self.drag_capture_logical = (x0, y0, x1 - x0, y1 - y0);
        self.drag_top = y0;
        true
    }

    /// Float top (logical screen y) for the drag quad this frame.
    pub fn set_drag_top(&mut self, top: f32) {
        self.drag_top = top;
    }

    /// Ends the capture: the block renders in the base scene again
    /// (with whatever glide offset the app sets for landing).
    pub fn end_drag_capture(&mut self) {
        self.drag_capture_active = false;
        self.media_textures.remove("__drag__");
        self.media_bind_groups.remove("__drag__");
    }

    /// Block currently being gutter-dragged (highlight + icon).
    pub fn set_drag_gutter(&mut self, block: Option<BlockPath>) {
        self.drag_gutter_block = block;
    }

    pub fn set_drag_preview(&mut self, preview: Option<DragPreview>) {
        self.drag_preview = preview;
    }

    /// Rubber-band rectangle for an active marquee drag
    /// (screen coords x, y, w, h; None clears it).
    pub fn set_marquee_rect(&mut self, rect: Option<(f32, f32, f32, f32)>) {
        self.marquee_rect = rect;
    }

    /// True when the point lies inside a visible block's text
    /// track (its band and track width). Presses outside every
    /// track — margins, inter-block gaps, below the content —
    /// are empty canvas and may start a marquee drag instead
    /// of placing the caret / starting a text selection.
    pub fn point_in_text_track(&self, x: f32, y: f32) -> bool {
        self.frame_blocks.iter().any(|b| {
            b.height > 0.0
                && y >= b.top
                && y < b.top + b.height
                && x >= b.prefix_left
                && x < b.track_left + b.width
        })
    }

    /// Block nearest the point (vertical distance to its band
    /// first, then horizontal distance to its track), clamped
    /// to the first/last block outside the content. Used for
    /// marquee endpoints, whose pointer may be in a margin.
    pub fn nearest_block_at_point(&self, x: f32, y: f32) -> Option<BlockPath> {
        let rects: Vec<(BlockPath, f32, f32, f32, f32)> = self
            .frame_blocks
            .iter()
            .filter(|b| b.height > 0.0)
            .map(|b| (b.path, b.track_left, b.top, b.width, b.height))
            .collect();
        nearest_block_path_in(&rects, x, y)
    }

    pub fn set_drag_x_offset(&mut self, offset: f32) {
        self.drag_x_offset = offset;
    }

    pub fn set_resizing(&mut self, resizing: bool) {
        self.resizing = resizing;
        if !resizing {
            self.resize_at_limit = false;
        }
    }

    pub fn set_resize_at_limit(&mut self, at_limit: bool) {
        self.resize_at_limit = at_limit;
    }

    /// Captured drag texture rect (logical x, y, w, h).
    pub fn drag_capture_rect(&self) -> (f32, f32, f32, f32) {
        self.drag_capture_logical
    }

    /// Block whose gutter icon is under the point, if any.
    pub fn gutter_at_point(&self, x: f32, y: f32) -> Option<BlockPath> {
        self.last_gutter_hits
            .iter()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(_, _, _, _, p)| *p)
    }

    /// Screen rect of a block's gutter icon from the last frame.
    pub fn gutter_rect_for(&self, path: &BlockPath) -> Option<(f32, f32, f32, f32)> {
        self.last_gutter_hits
            .iter()
            .find(|(_, _, _, _, p)| p == path)
            .map(|(x, y, w, h, _)| (*x, *y, *w, *h))
    }

    /// Visible block whose screen band contains the point (mouse
    /// must be at/right of the gutter column). Hidden (zero-height)
    /// blocks never match.
    /// Visible block whose screen band contains the point
    /// (columns-aware: among same-band candidates the track
    /// containing x wins). Hidden (zero-height) blocks never match.
    pub fn block_at_point(&self, x: f32, y: f32) -> Option<BlockPath> {
        let candidates: Vec<&FrameBlock> = self
            .frame_blocks
            .iter()
            .filter(|b| b.height > 0.0 && b.top <= y && y < b.top + b.height)
            .collect();
        if let Some(hit) = candidates
            .iter()
            .copied()
            .find(|b| x >= b.prefix_left - 36.0 && x < b.prefix_left + b.width + 36.0)
        {
            return Some(hit.path);
        }
        candidates.first().map(|b| b.path)
    }

    /// (screen top, height) of a block in the last frame.
    pub fn frame_block_geometry(&self, path: &BlockPath) -> Option<(f32, f32)> {
        self.frame_blocks
            .iter()
            .find(|b| &b.path == path)
            .map(|b| (b.top, b.height))
    }

    /// Drop target for a gutter drag released at (x, y): inside a
    /// column group it resolves to that column (insert before the
    /// first block below y, or append); near a plain block's
    /// left/right edge it proposes pairing into a new column;
    /// elsewhere it is the flat insertion point.
    pub fn drag_target_at_point(&self, x: f32, y: f32) -> Option<DragTarget> {
        if let Some(gr) = self
            .last_group_hits_screen
            .iter()
            .find(|g| x >= g.x0 && x < g.x0 + g.width && y >= g.top && y < g.top + g.height)
        {
            let track = gr
                .tracks
                .iter()
                .find(|(tx, tw, _, _)| x >= *tx && x < *tx + *tw)
                .or_else(|| {
                    gr.tracks
                        .iter()
                        .min_by_key(|(tx, _, _, _)| (*tx - x).abs() as i64)
                })?;
            let col = track.2;
            let col_blocks: Vec<&FrameBlock> = self
                .frame_blocks
                .iter()
                .filter(|b| b.path.top == gr.top_index && b.path.column == Some(col))
                .collect();
            let ins = col_blocks
                .iter()
                .position(|b| b.top > y)
                .map(|i| col_blocks[i].path.index)
                .unwrap_or_else(|| col_blocks.last().map(|b| b.path.index + 1).unwrap_or(0));
            return Some(DragTarget::Before(Cursor {
                block_index: ins,
                byte_offset: 0,
                column: Some((gr.top_index, col)),
            }));
        }
        // Flat fallback with edge-pairing near plain blocks.
        let mut target: Option<&FrameBlock> = None;
        for fb in &self.frame_blocks {
            if fb.height > 0.0 && fb.top <= y && y < fb.top + fb.height {
                target = Some(fb);
                break;
            }
            if fb.top > y {
                target = Some(fb);
                break;
            }
        }
        let fb = target.or_else(|| self.frame_blocks.last())?;
        if fb.path.column.is_none() && fb.height > 0.0 && y >= fb.top && y < fb.top + fb.height {
            if x < fb.prefix_left + 28.0 {
                return Some(DragTarget::NewColumn {
                    target: cursor_from_path(fb.path, 0),
                    side: -1,
                });
            }
            if x > fb.prefix_left + fb.width - 28.0 {
                return Some(DragTarget::NewColumn {
                    target: cursor_from_path(fb.path, 0),
                    side: 1,
                });
            }
        }
        // Insert before the first block starting below y (or
        // append after the last block of its list).
        let last = self.frame_blocks.last()?;
        let before = self.frame_blocks.iter().find(|b| b.top > y).unwrap_or(last);
        if before.top > y {
            Some(DragTarget::Before(cursor_from_path(before.path, 0)))
        } else {
            Some(DragTarget::Before(cursor_from_path(
                BlockPath {
                    top: before.path.top,
                    column: before.path.column,
                    index: before.path.index + 1,
                },
                0,
            )))
        }
    }

    /// Last frame's text-column width (resize-drag math).
    pub fn column_width(&self) -> f32 {
        self.last_column_width
    }

    /// Column separator under the point: (container top index,
    /// boundary column index after which the separator sits).
    pub fn separator_at_point(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        self.last_separator_hits_screen
            .iter()
            .find(|(hx, hy, hw, hh, _, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(_, _, _, _, top, boundary)| (*top, *boundary))
    }

    pub fn block_menu_at_point(&self, x: f32, y: f32) -> Option<BlockMenuHit> {
        let inside = |x: f32, y: f32, r: &(f32, f32, f32, f32)| {
            x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
        };
        for (hx, hy, hw, hh, i) in &self.last_block_submenu_hits {
            if x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh {
                return Some(BlockMenuHit::Sub(*i));
            }
        }
        for (hx, hy, hw, hh, i) in &self.last_block_menu_hits {
            if x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh {
                return Some(BlockMenuHit::Main(*i));
            }
        }
        let (main, sub) = &self.last_block_menu_panels;
        if main.as_ref().is_some_and(|r| inside(x, y, r))
            || sub.as_ref().is_some_and(|r| inside(x, y, r))
        {
            return Some(BlockMenuHit::Panel);
        }
        None
    }

    /// Sets the IME preedit text to render at the caret.
    pub fn set_ime_preedit(&mut self, preedit: Option<String>) {
        self.ime_preedit = preedit.filter(|s| !s.is_empty());
    }

    /// Reconfigure the surface without aborting the app if the compositor
    /// or driver rejects it (e.g. dmabuf import failure or device loss).
    fn try_configure(&self) -> bool {
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.surface.configure(&self.device, &self.config);
        }));
        let error = pollster::block_on(scope.pop());
        match result {
            Ok(()) if error.is_none() => true,
            Ok(()) => {
                eprintln!(
                    "templnote: surface reconfigure failed: {}",
                    error.expect("checked above")
                );
                false
            }
            Err(_) => {
                eprintln!("templnote: surface reconfigure panicked: {error:?}");
                false
            }
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        let max_dim = self.device.limits().max_texture_dimension_2d.max(1);
        let width = width.min(max_dim);
        let height = height.min(max_dim);
        self.config.width = width;
        self.config.height = height;
        self.depth_texture = None;
        self.clamp_scroll();
        self.try_configure();
        self.queue.write_buffer(
            &self.globals_buffer,
            0,
            bytemuck::bytes_of(&Globals {
                screen_size: [width as f32, height as f32],
                _padding: [0.0, 0.0],
            }),
        );
    }

    pub fn max_scroll(&self) -> f32 {
        (self.content_height - self.view_height()).max(0.0)
    }

    fn clamp_scroll(&mut self) {
        self.scroll_offset = self.scroll_offset.clamp(0.0, self.max_scroll());
    }

    pub fn scroll_offset(&self) -> f32 {
        self.scroll_offset
    }

    /// Sets the absolute scroll offset. Deliberately NOT
    /// clamped: the app-side scroll spring drives this and
    /// rubber-band overscroll (offsets beyond `[0, max]`) must
    /// be displayable while it settles back. Callers that
    /// restore saved offsets clamp themselves.
    pub fn set_scroll(&mut self, offset: f32) {
        self.scroll_offset = offset;
    }

    /// Scrolls by `delta` pixels (positive scrolls the content up).
    pub fn scroll_by(&mut self, delta: f32) {
        self.scroll_offset += delta;
        self.clamp_scroll();
    }

    /// Number of visual lines in a page: the actual wrapped/heading
    /// lines fitting the viewport in the last frame, minus a 2-line
    /// overlap margin.
    pub fn page_lines(&self) -> i32 {
        if self.frame_blocks.is_empty() {
            return ((self.view_height() / self.body_line_px()) as i32 - 2).max(1);
        }
        let view_h = self.view_height();
        let mut count: i32 = 0;
        for block in &self.frame_blocks {
            for run in block.buffer.layout_runs() {
                let y = block.top + block.media_height + run.line_top;
                if y < view_h {
                    count += 1;
                }
            }
            if block.is_empty {
                count += 1;
            }
        }
        (count - 2).max(1)
    }

    /// Maps a point in window coordinates to the nearest cursor position
    /// in the last rendered frame.
    pub fn cursor_at_point(&self, x: f32, y: f32) -> Option<Cursor> {
        let frame = self.frame_blocks.first()?;
        // Columns share y bands: among blocks whose band contains
        // y, prefer the one whose track contains x.
        let mut candidates: Vec<&FrameBlock> = self
            .frame_blocks
            .iter()
            .filter(|b| b.height > 0.0 && y >= b.top && y < b.top + b.height)
            .collect();
        let block = if candidates.is_empty() {
            if y < frame.top {
                frame
            } else {
                self.frame_blocks.last()?
            }
        } else if candidates.len() == 1 {
            candidates[0]
        } else {
            candidates
                .iter()
                .copied()
                .find(|b| x >= b.prefix_left - 36.0 && x < b.prefix_left + b.width + 36.0)
                .unwrap_or(candidates[0])
        };
        candidates.clear();
        if block.is_empty {
            return Some(cursor_from_path(block.path, 0));
        }
        if block.media_height > 0.0 && y < block.top + block.media_height {
            // Click on the media itself: caret goes to the caption start.
            return Some(cursor_from_path(block.path, 0));
        }
        let local_x = (x - block.left).max(0.0);
        let local_y = (y - block.top - block.media_height)
            .clamp(0.0, (block.height - block.media_height - 1.0).max(0.0));
        let byte_offset = hit_global_offset(&block.buffer, local_x, local_y).unwrap_or(0);
        Some(cursor_from_path(block.path, byte_offset))
    }

    /// If the point hits a todo checkbox in the last frame, returns that
    /// block's cursor (at its start).
    pub fn todo_checkbox_at_point(&self, x: f32, y: f32) -> Option<Cursor> {
        for block in &self.frame_blocks {
            if block.kind != BlockKind::Todo {
                continue;
            }
            let checkbox_left = block.left - 32.0;
            if x >= checkbox_left - 4.0
                && x < block.left
                && y >= block.top - 4.0
                && y < block.top + 36.0
            {
                return Some(cursor_from_path(block.path, 0));
            }
        }
        None
    }

    /// Caret position relative to its block's buffer origin.
    fn cursor_local_pos(&self, cursor: Cursor) -> Option<(f32, f32)> {
        let block = self
            .frame_blocks
            .iter()
            .find(|b| b.path == path_from_cursor(&cursor))?;
        Some(compute_cursor_pos(
            &block.buffer,
            cursor.byte_offset,
            block.is_empty,
            self.caret_after,
        ))
    }

    fn current_visual_line(&self, cursor: Cursor) -> Option<(usize, f32, f32)> {
        let (cx, cy) = self.cursor_local_pos(cursor)?;
        let path = path_from_cursor(&cursor);
        let idx = self
            .frame_lines
            .iter()
            .position(|line| line.path == path && (line.line_top - cy).abs() < 0.01)?;
        Some((idx, cx, cy))
    }

    /// Moves the cursor by `line_delta` *visual* lines (wrapped lines
    /// included), keeping `goal_x` (block-local) if given. Returns the new
    /// cursor and the x that was used.
    pub fn visual_move_cursor(
        &self,
        cursor: Cursor,
        line_delta: i32,
        goal_x: Option<f32>,
    ) -> Option<(Cursor, f32)> {
        let (idx, cx, _) = self.current_visual_line(cursor)?;
        let cur_path = path_from_cursor(&cursor);
        // In a column, vertical movement stays within the column;
        // at its boundary the flat neighbour (reading order) wins.
        let in_column = cur_path.column.is_some();
        let lines: Vec<usize> = self
            .frame_lines
            .iter()
            .enumerate()
            .filter(|(_, l)| {
                !in_column || (l.path.top == cur_path.top && l.path.column == cur_path.column)
            })
            .map(|(i, _)| i)
            .collect();
        let fc = lines.iter().position(|&i| i == idx)?;
        let used_x = goal_x.unwrap_or(cx);
        let flat_neighbour = |down: bool| -> Option<Cursor> {
            let pos = self.frame_blocks.iter().position(|b| b.path == cur_path)?;
            let nb = if down {
                self.frame_blocks.get(pos + 1)
            } else if pos > 0 {
                self.frame_blocks.get(pos - 1)
            } else {
                None
            }?;
            let byte = if down {
                0
            } else {
                nb.buffer
                    .layout_runs()
                    .last()
                    .and_then(|r| r.glyphs.last())
                    .map(|g| g.end)
                    .unwrap_or(0)
            };
            Some(cursor_from_path(nb.path, byte))
        };
        let target_fc = (fc as i32 + line_delta).clamp(0, lines.len() as i32 - 1) as usize;
        if target_fc == fc {
            // Boundary within the (column) line list: line start/end,
            // then cross to the flat neighbour block.
            let line = self.frame_lines[idx];
            let block = self.frame_blocks.iter().find(|b| b.path == line.path)?;
            if block.is_empty {
                return Some((flat_neighbour(line_delta > 0).unwrap_or(cursor), used_x));
            }
            let offset = if line_delta < 0 {
                hit_global_offset(&block.buffer, 0.0, line.line_top)
            } else {
                hit_global_offset(
                    &block.buffer,
                    f32::MAX,
                    line.line_top + line.line_height / 2.0,
                )
            };
            let offset = offset?;
            if offset != cursor.byte_offset {
                return Some((cursor_from_path(line.path, offset), used_x));
            }
            return Some((flat_neighbour(line_delta > 0).unwrap_or(cursor), used_x));
        }
        let line = self.frame_lines[lines[target_fc]];
        let block = self.frame_blocks.iter().find(|b| b.path == line.path)?;
        if block.is_empty {
            return Some((cursor_from_path(line.path, 0), used_x));
        }
        let local_y = line.line_top + line.line_height / 2.0;
        let byte_offset = hit_global_offset(&block.buffer, used_x, local_y)?;
        Some((cursor_from_path(line.path, byte_offset), used_x))
    }

    /// Start (`end == false`) or end of the visual line the cursor is on.
    pub fn visual_line_boundary(&self, cursor: Cursor, end: bool) -> Option<Cursor> {
        let (idx, _, _) = self.current_visual_line(cursor)?;
        let VisualLine {
            path,
            line_top,
            line_height,
        } = self.frame_lines[idx];
        let block = self.frame_blocks.iter().find(|b| b.path == path)?;
        if block.is_empty {
            return Some(cursor_from_path(path, 0));
        }
        // Find this run within the block's layout runs.
        let run = block
            .buffer
            .layout_runs()
            .find(|r| (r.line_top - line_top).abs() < 0.01)?;
        let line_start = buffer_line_starts(&block.buffer)
            .get(run.line_i)
            .copied()
            .unwrap_or(0);
        let byte_offset = if run.glyphs.is_empty() {
            hit_global_offset(&block.buffer, 0.0, line_top + line_height / 2.0).unwrap_or(0)
        } else if end {
            line_start + run.glyphs.last().unwrap().end
        } else {
            line_start + run.glyphs.first().unwrap().start
        };
        Some(cursor_from_path(path, byte_offset))
    }

    /// First cursor position on the last rendered visual line of a
    /// block, including soft-wrapped lines.
    pub fn last_visual_line_start(&self, cursor: Cursor) -> Option<Cursor> {
        let path = path_from_cursor(&cursor);
        let line = self
            .frame_lines
            .iter()
            .rev()
            .find(|line| line.path == path)?;
        let block = self.frame_blocks.iter().find(|block| block.path == path)?;
        if block.is_empty {
            return Some(cursor_from_path(path, 0));
        }
        let run = block
            .buffer
            .layout_runs()
            .find(|run| (run.line_top - line.line_top).abs() < 0.01)?;
        let line_start = buffer_line_starts(&block.buffer)
            .get(run.line_i)
            .copied()
            .unwrap_or(0);
        let offset = run
            .glyphs
            .first()
            .map(|glyph| line_start + glyph.start)
            .unwrap_or_else(|| hit_global_offset(&block.buffer, 0.0, line.line_top).unwrap_or(0));
        Some(cursor_from_path(path, offset))
    }

    #[allow(clippy::too_many_arguments)]
    fn scene_key(
        &self,
        doc: &Document,
        sidebar: &SidebarView,
        right: &RightPanelView,
        toolbar: &ToolbarView,
        switcher: Option<&SwitcherView>,
        slash: Option<&SlashView>,
        link_popup: Option<&LinkPopupView>,
        link_preview: Option<&LinkPreviewView>,
        database: Option<&DatabaseView>,
        settings: Option<&SettingsView>,
        home: Option<&HomeView>,
        emoji: Option<&EmojiView>,
        block_menu: Option<&BlockMenuView>,
        status: &StatusView,
        header: Option<&HeaderView>,
        column_hover: Option<(usize, usize)>,
        table_focus: Option<&TableFocusView>,
        unsaved_warning: bool,
        save_all_visible: bool,
        unsaved_alpha: f32,
        unsaved_hover: u8,
        ruled_lines: bool,
        line_numbers: bool,
    ) -> SceneKey {
        SceneKey {
            revision: doc.revision(),
            epoch: self.scene_epoch,
            sidebar_version: if sidebar.open {
                fold_row_carets(sidebar.version, &sidebar.rows)
            } else {
                0
            },
            right_version: if right.open {
                fold_row_carets(right.version, &right.rows)
            } else {
                0
            },
            toolbar_version: toolbar.version,
            left_width_bits: if sidebar.open {
                sidebar.width.to_bits()
            } else {
                0
            },
            right_width_bits: if right.open { right.width.to_bits() } else { 0 },
            switcher_version: switcher.map_or(0, |s| s.version),
            block_menu_version: block_menu.map_or(0, |mb| mb.version),
            database_version: database.map_or(0, |d| {
                let mut v = d.version;
                v ^= ((d.editor_alpha.clamp(0.0, 1.0) * 64.0).round() as i64 as u64) << 8;
                if let Some((idx, a, dy)) = &d.new_row {
                    v ^= ((*idx as u64) << 20)
                        ^ (((a.clamp(0.0, 1.0) * 64.0).round() as i64 as u64) << 32)
                        ^ (((dy * 16.0).round() as i64 as u64) << 40);
                }
                v
            }),
            slash_version: slash.map_or(0, |s| s.version),
            link_popup_version: link_popup.map_or(0, |s| s.version),
            link_preview_version: link_preview.map_or(0, |s| s.version),
            source_tick: Self::set_tick(&self.source_blocks),
            broken_tick: Self::set_tick(&self.broken_hrefs),
            settings_version: settings.map_or(0, |s| s.version),
            home_version: home.map_or(0, |h| h.version),
            emoji_version: emoji.map_or(0, |e| e.version),
            popup_anim_tick: {
                let mix = |acc: u64, alpha: f32, y_offset: f32| {
                    acc.wrapping_mul(1_000_003)
                        ^ ((alpha.clamp(0.0, 1.0) * 2048.0).round() as u64)
                        ^ (((y_offset * 32.0).round() as i64 as u64) << 16)
                };
                let mut tick = 0u64;
                if let Some(sw) = switcher {
                    tick = mix(tick, sw.alpha, sw.y_offset);
                    tick ^= ((sw.caret_offset.0 * 32.0).round() as i64 as u64)
                        ^ (((sw.caret_offset.1 * 32.0).round() as i64 as u64) << 20);
                    if let Some((fs, fe, fa)) = &sw.flash {
                        tick ^= ((*fs as u64) << 32)
                            ^ ((*fe as u64) << 48)
                            ^ (((fa * 64.0).round() as i64 as u64) << 8);
                    }
                    if let Some((sel_s, sel_e)) = &sw.sel {
                        tick ^= ((*sel_s as u64) << 40) ^ ((*sel_e as u64) << 52);
                    }
                }
                if let Some(sw) = slash {
                    tick = mix(tick, sw.alpha, sw.y_offset);
                }
                if let Some(sv) = settings {
                    tick = mix(tick, sv.alpha, sv.y_offset);
                    if let Some(dd) = &sv.dropdown {
                        tick = mix(tick, dd.alpha, dd.grow * 10.0);
                    }
                }
                if let Some(ev) = emoji {
                    tick = mix(tick, ev.alpha, ev.y_offset);
                    tick ^= ((ev.caret_offset.0 * 32.0).round() as i64 as u64)
                        ^ (((ev.caret_offset.1 * 32.0).round() as i64 as u64) << 20);
                    if let Some((fs, fe, fa)) = &ev.flash {
                        tick ^= ((*fs as u64) << 32)
                            ^ ((*fe as u64) << 48)
                            ^ (((fa * 64.0).round() as i64 as u64) << 8);
                    }
                    if let Some((sel_s, sel_e)) = &ev.sel {
                        tick ^= ((*sel_s as u64) << 40) ^ ((*sel_e as u64) << 52);
                    }
                }
                if let Some(lp) = link_popup {
                    tick = mix(tick, lp.alpha, lp.y_offset);
                }
                if let Some(lp) = link_preview {
                    tick = mix(tick, lp.alpha, lp.y_offset);
                }
                if let Some(mb) = block_menu {
                    tick = mix(tick, mb.alpha, mb.y_offset);
                    if let Some(sub) = &mb.submenu {
                        tick = mix(tick, sub.alpha, 0.0);
                    }
                }
                tick
            },
            gutter_tick: {
                // Commutative fold (no clone+sort per frame):
                // order-independent sum of per-entry hashes.
                fn path_hash(p: &BlockPath) -> u64 {
                    let mut h = 0xcbf2_9ce4_8422_2325u64;
                    for v in [
                        p.top as u64,
                        p.column.map_or(u64::MAX, |c| c as u64),
                        p.index as u64,
                    ] {
                        h ^= v.wrapping_add(0x9e37_79b9_7f4a_7c15);
                        h = h.wrapping_mul(0x0000_0100_0000_01b3);
                    }
                    h
                }
                let mut tick = self.drag_gutter_block.map_or(0, |p| path_hash(&p) | 2048);
                for (p, a) in &self.gutter_alphas {
                    let e = path_hash(p) ^ ((a.clamp(0.0, 1.0) * 2048.0).round() as u64);
                    tick = tick.wrapping_add(e.wrapping_mul(0x9e37_79b9_7f4a_7c15));
                }
                tick
            },
            glide_tick: {
                let mut tick = 0u64;
                for (id, v) in &self.block_glide_offsets {
                    let q = (v * 32.0).round() as i64;
                    let mut h = 0xcbf2_9ce4_8422_2325u64;
                    for b in id.bytes() {
                        h ^= b as u64;
                        h = h.wrapping_mul(0x0000_0100_0000_01b3);
                    }
                    // Commutative fold (no sort): order-free sum.
                    tick = tick.wrapping_add(h ^ ((q as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)));
                }
                tick
            },
            column_tick: column_hover.map_or(0, |(top, b)| ((top as u64) << 16) | b as u64),
            header_tick: {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                use std::hash::Hash;
                match header {
                    None => 0u8.hash(&mut hasher),
                    Some(hv) => {
                        1u8.hash(&mut hasher);
                        hv.title.hash(&mut hasher);
                        hv.title_edit.hash(&mut hasher);
                        hv.tags.hash(&mut hasher);
                        hv.cover_id.hash(&mut hasher);
                        // Quantized so a settled spring (tiny float
                        // residue) doesn't bust the cache forever.
                        ((hv.focal_x * 4096.0).round() as i64).hash(&mut hasher);
                        ((hv.focal_y * 4096.0).round() as i64).hash(&mut hasher);
                        ((hv.zoom * 4096.0).round() as i64).hash(&mut hasher);
                        ((hv.cover_anim.clamp(0.0, 1.0) * 512.0).round() as i64).hash(&mut hasher);
                        ((hv.hover_alpha.clamp(0.0, 1.0) * 512.0).round() as i64).hash(&mut hasher);
                        ((hv.caret_offset.0 * 32.0).round() as i64).hash(&mut hasher);
                        ((hv.caret_offset.1 * 32.0).round() as i64).hash(&mut hasher);
                        if let Some((fs, fe, fa)) = &hv.flash {
                            fs.hash(&mut hasher);
                            fe.hash(&mut hasher);
                            ((fa * 64.0).round() as i64).hash(&mut hasher);
                        }
                        hv.sel.hash(&mut hasher);
                        hv.caret_style.hash(&mut hasher);
                        hv.hover_cover.hash(&mut hasher);
                        hv.hover_title.hash(&mut hasher);
                        hv.dragging_cover.hash(&mut hasher);
                    }
                }
                hasher.finish()
            },
            // Quantized (16ms) while a flash is live so the fade
            // updates; 0 once expired — an ever-growing elapsed
            // count would bust the scene cache on every later
            // frame even though nothing is flashing.
            flash_tick: if self.insert_flash_active() {
                self.insert_flash
                    .map_or(0, |(_, _, _, t)| t.elapsed().as_millis() as u64 / 16 + 1)
            } else {
                0
            },
            anim_tick: {
                let mut t = ((self.caret_alpha * 64.0).round() as i64 as u64)
                    ^ (((self.selection_alpha * 64.0).round() as i64 as u64) << 16);
                if let Some(tf) = table_focus {
                    // Cell text/caret/selection are baked into the
                    // scene; fold the whole focus state so cell
                    // edits (incl. deletions, which produce no
                    // flash) never freeze on the cached frame.
                    t ^= ((tf.block_index as u64) << 8)
                        ^ ((tf.row as u64) << 20)
                        ^ ((tf.col as u64) << 32)
                        ^ ((matches!(tf.caret_style, CaretStyle::Block) as u64) << 7);
                    if let Some((text, caret)) = &tf.editing {
                        use std::hash::{Hash, Hasher};
                        let mut h = std::collections::hash_map::DefaultHasher::new();
                        text.hash(&mut h);
                        caret.hash(&mut h);
                        t ^= h.finish();
                        if let Some((sel_s, sel_e)) = &tf.sel {
                            t ^= ((*sel_s as u64) << 40) ^ ((*sel_e as u64) << 52);
                        }
                    }
                    if let Some((fs, fe, fa)) = &tf.flash {
                        t ^= ((*fs as u64) << 32)
                            ^ ((*fe as u64) << 48)
                            ^ (((fa * 64.0).round() as i64 as u64) << 8);
                    }
                }
                t
            },
            selection: doc.selection_range(),
            block_selection_tick: {
                use std::collections::hash_map::DefaultHasher;
                use std::hash::{Hash, Hasher};
                let mut tick = 0u64;
                for id in doc.selected_block_ids() {
                    let mut h = DefaultHasher::new();
                    id.hash(&mut h);
                    tick = tick.wrapping_add(h.finish().wrapping_mul(0x9e37_79b9_7f4a_7c15));
                }
                tick
            },
            marquee_tick: match self.marquee_rect {
                None => 0,
                Some((x, y, w, h)) => {
                    let q = |v: f32| (v * 2.0).round() as i64 as u64;
                    q(x) ^ (q(y) << 21) ^ (q(w) << 42) ^ (q(h) << 63)
                }
            },
            scrollbar_tick: ((self.scrollbar_alpha.value.clamp(0.0, 1.0) * 255.0) as u64)
                | ((self.scrollbar_hot as u64) << 8),
            scroll_bits: self.scroll_offset.to_bits(),
            width: self.config.width,
            height: self.config.height,
            format: self.config.format,
            scale_bits: self.scale.to_bits(),
            ime_hash: {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                self.ime_preedit.hash(&mut hasher);
                hasher.finish()
            },
            status_version: status.version,
            unsaved_dialog_tick: (unsaved_warning as u8) | ((save_all_visible as u8) << 1),
            unsaved_alpha_tick: (unsaved_alpha * 1024.0).round() as u16,
            unsaved_hover,
            notebook_tick: (ruled_lines as u8) | ((line_numbers as u8) << 1),
        }
    }

    pub fn right_at_point(&self, x: f32, y: f32) -> Option<String> {
        self.last_right_hits
            .iter()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(_, _, _, _, node_id)| node_id.clone())
    }

    pub fn divider_at_point(&self, x: f32) -> Option<PanelSide> {
        if let Some(left_x) = self.last_left_divider_x
            && (x - left_x).abs() <= 5.0
        {
            return Some(PanelSide::Left);
        }
        if let Some(right_x) = self.last_right_divider_x
            && (x - right_x).abs() <= 5.0
        {
            return Some(PanelSide::Right);
        }
        None
    }

    /// Panel header button at a point, if any.
    pub fn panel_header_at_point(
        &self,
        x: f32,
        y: f32,
    ) -> Option<(PanelSide, crate::HeaderButtonId)> {
        self.last_panel_header_hits
            .iter()
            .find(|(_, _, hx, hy, hw, hh)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(side, id, _, _, _, _)| (*side, *id))
    }

    pub fn toolbar_at_point(&self, x: f32, y: f32) -> Option<ToolbarAction> {
        if y >= TOOLBAR_H {
            return None;
        }
        self.last_toolbar_hits
            .iter()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(_, _, _, _, action)| *action)
    }

    pub fn window_control_at_point(&self, x: f32, y: f32) -> Option<WindowControl> {
        self.last_window_control_hits
            .iter()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(_, _, _, _, control)| *control)
    }

    /// Page-header hit test (screen coordinates): buttons and
    /// ghosts first, then tag chips, title, and the cover band.
    pub fn header_hit_at_point(&self, x: f32, y: f32) -> Option<HeaderHit> {
        let inside =
            |r: &(f32, f32, f32, f32)| x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3;
        if self.last_page_copy_hit.as_ref().is_some_and(inside) {
            return Some(HeaderHit::CopyPage);
        }
        if let Some((_, _, _, _, hit)) = self
            .last_cover_buttons
            .iter()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
        {
            return Some(*hit);
        }
        if let Some(r) = &self.last_add_cover_screen
            && inside(r)
        {
            return Some(HeaderHit::AddCover);
        }
        if let Some(r) = &self.last_add_tag_screen
            && inside(r)
        {
            return Some(HeaderHit::AddTag);
        }
        if let Some((_, _, _, _, i)) = self
            .last_tag_hits_screen
            .iter()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
        {
            return Some(HeaderHit::Tag(*i));
        }
        if let Some(r) = &self.last_title_rect_screen
            && inside(r)
        {
            return Some(HeaderHit::Title);
        }
        if self.point_in_cover_band(x, y) {
            return Some(HeaderHit::CoverBand);
        }
        None
    }

    pub fn unsaved_dialog_at_point(&self, x: f32, y: f32) -> Option<u8> {
        self.last_unsaved_hits
            .iter()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(_, _, _, _, action)| *action)
    }

    /// Whether the point is inside the visible cover band.
    pub fn point_in_cover_band(&self, x: f32, y: f32) -> bool {
        self.last_cover_band_screen.is_some_and(|(bx, by, bw, bh)| {
            bh > 0.5 && x >= bx && x < bx + bw && y >= by && y < by + bh
        })
    }

    /// Whether the point is inside the title zone (title row plus
    /// the ghost-pill margin above/below it).
    pub fn point_in_title_zone(&self, x: f32, y: f32) -> bool {
        self.last_title_zone_screen
            .is_some_and(|(bx, by, bw, bh)| x >= bx && x < bx + bw && y >= by && y < by + bh)
    }

    /// Draggable pixel ranges of the cover image at the current
    /// zoom (0 on an axis the image exactly fills).
    pub fn cover_ranges(&self) -> (f32, f32) {
        self.last_cover_ranges
    }

    /// Focal point keeping the image point under (x, y) fixed when
    /// zooming the cover from `z0` to `z1`.
    pub fn cover_zoom_anchor(
        &self,
        x: f32,
        y: f32,
        focal_x: f32,
        focal_y: f32,
        z0: f32,
        z1: f32,
    ) -> Option<(f32, f32)> {
        let (img_w, img_h, band_w, band_h, bx, by) = self.last_cover_geom?;
        Some(cover_zoom_anchor_focal(
            img_w,
            img_h,
            band_w,
            band_h,
            focal_x,
            focal_y,
            z0,
            z1,
            x - bx,
            y - by,
        ))
    }

    /// Raw (unoffset) screen position of the title-edit caret.
    pub fn title_caret_screen_pos(&self) -> Option<(f32, f32, f32)> {
        self.last_title_caret_screen
    }

    pub fn meta_caret_screen_pos(&self) -> Option<(f32, f32, f32)> {
        self.last_meta_caret_screen
    }

    pub fn rename_caret_screen_pos(&self) -> Option<(f32, f32, f32)> {
        self.last_rename_caret_screen
    }

    pub fn switcher_caret_screen_pos(&self) -> Option<(f32, f32, f32)> {
        self.last_switcher_caret_screen
    }

    pub fn emoji_caret_screen_pos(&self) -> Option<(f32, f32, f32)> {
        self.last_emoji_caret_screen
    }

    pub fn db_caret_screen_pos(&self) -> Option<(f32, f32, f32)> {
        self.last_db_caret_screen
    }

    /// Draws a sidebar row's inline-editor caret quad (glide
    /// offset applied) and records its raw screen position for
    /// the app's caret-glide sampler.
    /// Selection + insert-flash quads for byte ranges in a
    /// shaped buffer (shared by title/rows/switcher/emoji/db
    /// draws), clamped to `max_x`. Positions are batched.
    #[allow(clippy::too_many_arguments)]
    fn push_range_quads(
        &self,
        buf: &Buffer,
        origin_x: f32,
        origin_y: f32,
        h: f32,
        sel: &Option<(usize, usize)>,
        flash: &Option<(usize, usize, f32)>,
        alpha_mult: f32,
        max_x: f32,
        quads: &mut Vec<QuadInstance>,
    ) {
        let mut offsets: Vec<usize> = Vec::new();
        if let Some((s, e)) = sel {
            offsets.push(*s);
            offsets.push(*e);
        }
        if let Some((s, e, _)) = flash {
            offsets.push(*s);
            offsets.push(*e);
        }
        if offsets.is_empty() {
            return;
        }
        let positions = compute_cursor_positions(buf, &offsets);
        let max_local = (max_x - origin_x).max(0.0);
        let mut next = 0usize;
        if sel.is_some() {
            let (sx, sy) = positions[next];
            let (ex, _) = positions[next + 1];
            next += 2;
            let sx = sx.min(max_local);
            let ex = ex.min(max_local);
            let mut c = self.editor_palette.selection;
            c[3] *= self.selection_alpha * alpha_mult;
            quads.push(QuadInstance {
                pos: [origin_x + sx, origin_y + sy],
                size: [(ex - sx).max(1.0), h],
                color: c,
            });
        }
        if let Some((_, _, fa)) = flash {
            let (sx, sy) = positions[next];
            let (ex, _) = positions[next + 1];
            let sx = sx.min(max_local);
            let ex = ex.min(max_local);
            let mut c = self.editor_palette.flash4(0.3 * fa);
            c[3] *= alpha_mult;
            quads.push(QuadInstance {
                pos: [origin_x + sx, origin_y + sy],
                size: [(ex - sx).max(1.0), h],
                color: c,
            });
        }
    }

    fn push_row_caret(
        &mut self,
        buf: &Buffer,
        text_x: f32,
        row: &SidebarRowView,
        max_x: f32,
        quads: &mut Vec<QuadInstance>,
    ) {
        let Some(caret) = &row.caret else {
            return;
        };
        let (cx, cy) = compute_cursor_pos(
            buf,
            caret.byte.min(row.label.len()),
            row.label.is_empty(),
            false,
        );
        let h = buf
            .layout_runs()
            .next()
            .map(|run| run.line_height)
            .unwrap_or(20.0);
        let top = row.y + row.y_offset + 3.0;
        let raw = (text_x + cx, top + cy, h);
        match caret.kind {
            RowCaretKind::Meta => self.last_meta_caret_screen = Some(raw),
            RowCaretKind::Rename => self.last_rename_caret_screen = Some(raw),
        }
        self.push_range_quads(
            buf,
            text_x,
            top,
            h,
            &caret.sel,
            &caret.flash,
            row.alpha.clamp(0.0, 1.0),
            max_x,
            quads,
        );
        let color = self.caret_color(row.alpha.clamp(0.0, 1.0));
        let width = caret_block_width(
            Some(buf),
            caret.byte.min(row.label.len()),
            row.label.is_empty(),
            h,
            false,
        );
        quads.push(caret_quad_styled(
            raw.0,
            raw.1 + caret.offset.1,
            h,
            caret.offset,
            color,
            caret.style,
            width,
        ));
    }

    /// Byte offset in the title edit buffer under a screen point
    /// (click-to-position while editing the page name).
    pub fn title_caret_at_point(&self, x: f32, y: f32) -> Option<usize> {
        let buf = self.last_title_buffer.as_ref()?;
        let (ox, oy) = self.last_title_origin_screen?;
        hit_global_offset(buf, x - ox, y - oy)
    }

    pub fn slash_at_point(&self, x: f32, y: f32) -> Option<usize> {
        hit_index(&self.last_slash_hits, x, y)
    }

    pub fn link_at_point(&self, x: f32, y: f32) -> Option<String> {
        self.link_rect_at_point(x, y).map(|(_, _, _, _, url)| url)
    }

    /// Like `link_at_point` but returns the full rect (for anchoring
    /// the hover preview card).
    pub fn link_rect_at_point(&self, x: f32, y: f32) -> Option<(f32, f32, f32, f32, String)> {
        self.last_link_hits
            .iter()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .cloned()
    }

    pub fn link_popup_at_point(&self, x: f32, y: f32) -> Option<usize> {
        hit_index(&self.last_link_popup_hits, x, y)
    }

    /// Sets the source-forced block set / broken-href set and
    /// invalidates the cached scene when either changed (both are
    /// baked into shaped buffers).
    pub fn set_source_blocks(&mut self, blocks: &HashSet<String>) {
        if self.source_blocks != *blocks {
            self.source_blocks = blocks.clone();
            self.scene_epoch += 1;
        }
    }

    /// Toggles the debug block-borders overlay (invalidates the
    /// cached scene when the flag actually changes).
    pub fn set_debug_borders(&mut self, on: bool) {
        if self.debug_borders != on {
            self.debug_borders = on;
            self.scene_epoch += 1;
        }
    }

    pub fn set_broken_hrefs(&mut self, hrefs: &HashSet<String>) {
        if self.broken_hrefs != *hrefs {
            self.broken_hrefs = hrefs.clone();
            self.scene_epoch += 1;
        }
    }

    pub fn set_database_page_ids(&mut self, ids: &HashMap<String, String>) {
        if self.database_page_ids != *ids {
            self.database_page_ids = ids.clone();
            self.scene_epoch += 1;
        }
    }

    fn set_tick(set: &HashSet<String>) -> u64 {
        let mut tick = 0u64;
        for item in set {
            let mut h = 0xcbf2_9ce4_8422_2325u64;
            for b in item.bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
            tick = tick.wrapping_add(h ^ 0x9e37_79b9_7f4a_7c15);
        }
        tick
    }

    /// Determines whether a point is on the document scrollbar track;
    /// returns true if it hits the thumb.
    pub fn scrollbar_at_point(&self, x: f32, y: f32) -> Option<bool> {
        let (track_x, thumb_y, track_w, thumb_h, track_top, track_h) = self.last_scrollbar?;
        if x >= track_x - 4.0
            && x < track_x + track_w + 4.0
            && y >= track_top
            && y < track_top + track_h
        {
            Some(y >= thumb_y && y < thumb_y + thumb_h)
        } else {
            None
        }
    }

    /// Drags the scrollbar thumb so its top is at `thumb_top` (logical
    /// coords, typically the pointer y minus the grab offset).
    pub fn scrollbar_drag_to(&mut self, thumb_top: f32) {
        let Some((_x, _thumb_y, _w, thumb_h, track_top, track_h)) = self.last_scrollbar else {
            return;
        };
        let span = (track_h - thumb_h).max(1.0);
        let fraction = ((thumb_top - track_top) / span).clamp(0.0, 1.0);
        self.scroll_offset = pixel_snap(fraction * self.content_height, self.scale);
        self.clamp_scroll();
    }

    /// Hover/drag state for the scrollbar fade+widen (driven by
    /// the app each frame from pointer/drag state).
    pub fn set_scrollbar_hot(&mut self, hot: bool) {
        self.scrollbar_hot = hot;
    }

    /// Whether the scrollbar fade needs continued frames.
    pub fn scrollbar_animating(&self) -> bool {
        !self.scrollbar_alpha.settled(0.02) || self.scrollbar_engaged()
    }

    fn scrollbar_engaged(&self) -> bool {
        self.scrollbar_hot
            || self
                .scrollbar_last_activity
                .is_some_and(|t| t.elapsed() < Duration::from_millis(1200))
    }

    /// Steps the scrollbar fade spring; scroll motion counts as
    /// activity (keeps the bar visible ~1.2s after settling).
    pub fn step_scrollbar(&mut self, dt: f32) {
        if (self.scroll_offset - self.scrollbar_last_offset).abs() > 0.01 {
            self.scrollbar_last_activity = Some(Instant::now());
        }
        self.scrollbar_last_offset = self.scroll_offset;
        self.scrollbar_alpha.target = if self.scrollbar_engaged() { 1.0 } else { 0.0 };
        self.scrollbar_alpha.step(dt);
        if !self.scrollbar_engaged() && self.scrollbar_alpha.value < 0.001 {
            self.scrollbar_alpha.value = 0.0;
        }
    }

    /// Current scrollbar thumb top (logical y), if a scrollbar is shown.
    pub fn scrollbar_thumb_top(&self) -> Option<f32> {
        self.last_scrollbar.map(|(_, thumb_y, _, _, _, _)| thumb_y)
    }

    /// Caret screen position (logical x, y, height) from the last frame.
    pub fn caret_screen_pos(&self, cursor: Cursor) -> Option<(f32, f32, f32)> {
        let block = self
            .frame_blocks
            .iter()
            .find(|b| b.path == path_from_cursor(&cursor))?;
        if block.non_editable {
            return None;
        }
        if block.kind == BlockKind::Table {
            if let Some(tf) = &self.last_table_focus
                && block.path.column.is_none()
                && tf.block_index == block.path.top
            {
                if let Some((ex, ey, eh, _)) =
                    self.table_carets.get(&(block.path.top, tf.row, tf.col))
                {
                    return Some((*ex, ey - self.scroll_offset, *eh));
                }
                if let Some(cell) = block
                    .table_cells
                    .iter()
                    .find(|(r, c, ..)| *r == tf.row && *c == tf.col)
                {
                    return Some((cell.2 + 8.0, cell.3 + 4.0, 30.0));
                }
            }
            if let Some(cell) = block.table_cells.first() {
                return Some((cell.2 + 8.0, cell.3 + 4.0, 30.0));
            }
            return None;
        }
        let (cx, cy) = self.cursor_local_pos(cursor)?;
        Some((
            block.left + cx,
            block.top + block.media_height + cy,
            block.line_height,
        ))
    }

    /// Document table cell (block, row, col) at a point, if any.
    pub fn doc_table_cell_at_point(&self, x: f32, y: f32) -> Option<(usize, usize, usize)> {
        for block in &self.frame_blocks {
            // Cell editing is top-level only in v1; tables inside
            // columns render but do not take cell focus.
            if block.kind != BlockKind::Table || block.path.column.is_some() {
                continue;
            }
            for (r, c, x1, y1, x2, y2) in &block.table_cells {
                if x >= *x1 && x < *x2 && y >= *y1 && y < *y2 {
                    return Some((block.path.top, *r, *c));
                }
            }
        }
        None
    }

    pub fn toggle_at_point(&self, x: f32, y: f32) -> Option<BlockPath> {
        self.last_toggle_hits
            .iter()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(_, _, _, _, p)| *p)
    }

    /// Window index of the emoji picker cell at a point, if any.
    pub fn emoji_at_point(&self, x: f32, y: f32) -> Option<usize> {
        hit_index(&self.last_emoji_hits, x, y)
    }

    /// Window index of the font dropdown option at a point, if any.
    pub fn font_dropdown_at_point(&self, x: f32, y: f32) -> Option<usize> {
        hit_index(&self.last_font_dropdown_hits, x, y)
    }

    /// Row index of the settings popup at a point, if any.
    pub fn settings_at_point(&self, x: f32, y: f32) -> Option<usize> {
        hit_index(&self.last_settings_hits, x, y)
    }

    /// Whether a point is inside the settings page (center panel).
    pub fn settings_page_at_point(&self, x: f32, y: f32) -> bool {
        self.last_settings_rect
            .is_some_and(|(hx, hy, hw, hh)| x >= hx && x < hx + hw && y >= hy && y < hy + hh)
    }

    /// Home-screen button or document row at a point, if any.
    pub fn home_at_point(&self, x: f32, y: f32) -> Option<HomeHit> {
        self.last_home_hits
            .iter()
            .rev()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(_, _, _, _, hit)| *hit)
    }

    /// Bufferline tab, close button or overflow control at a point.
    pub fn buffer_at_point(&self, x: f32, y: f32) -> Option<BufferHit> {
        self.last_buffer_hits
            .iter()
            .rev()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(_, _, _, _, hit)| *hit)
    }

    /// Whether a point is on the status-bar settings gear button.
    pub fn settings_button_at_point(&self, x: f32, y: f32) -> bool {
        self.last_settings_button
            .is_some_and(|(hx, hy, hw, hh)| x >= hx && x < hx + hw && y >= hy && y < hy + hh)
    }

    /// Blur-slider fraction at a point (hit + drag), if any.
    pub fn blur_slider_fraction_at(&self, x: f32, y: f32) -> Option<f32> {
        let (tx, ty, tw, th) = self.last_blur_slider?;
        (x >= tx - 6.0 && x <= tx + tw + 6.0 && y >= ty && y < ty + th)
            .then(|| ((x - tx) / tw).clamp(0.0, 1.0))
    }

    pub fn blur_slider_x_fraction(&self, x: f32) -> Option<f32> {
        let (tx, _ty, tw, _th) = self.last_blur_slider?;
        Some(((x - tx) / tw).clamp(0.0, 1.0))
    }

    pub fn sidebar_at_point(&self, x: f32, y: f32) -> Option<String> {
        hit_string(&self.last_sidebar_hits, x, y)
    }

    /// Screen rect (x, y, w, h) of a sidebar row from the last
    /// frame (tree-drag ghost capture / drop targeting).
    pub fn sidebar_hit_rect(&self, node_id: &str) -> Option<(f32, f32, f32, f32)> {
        self.last_sidebar_hits
            .iter()
            .find(|(_, _, _, _, id)| id == node_id)
            .map(|(x, y, w, h, _)| (*x, *y, *w, *h))
    }

    /// Sets the sidebar row highlighted as tree-drag drop target.
    pub fn set_tree_drop_target(&mut self, node_id: Option<String>) {
        self.tree_drop_node = node_id;
    }

    /// Node under the hover trash icon of a left-panel row, if any.
    pub fn sidebar_trash_at_point(&self, x: f32, y: f32) -> Option<String> {
        hit_string(&self.last_sidebar_trash_hits, x, y)
    }

    /// Node under the hover trash icon of a right-panel row, if any.
    pub fn right_trash_at_point(&self, x: f32, y: f32) -> Option<String> {
        hit_string(&self.last_right_trash_hits, x, y)
    }

    pub fn switcher_at_point(&self, x: f32, y: f32) -> Option<usize> {
        hit_index(&self.last_switcher_hits, x, y)
    }

    pub fn db_hit_at_point(&self, x: f32, y: f32) -> Option<(DbHit, f32, f32, f32, f32)> {
        // Iterate in reverse so overlay popover hits win over underlying table hits.
        self.last_db_hits
            .iter()
            .rev()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(hx, hy, hw, hh, hit)| (*hit, *hx, *hy, *hw, *hh))
    }

    pub fn row_prop_hit_at_point(&self, x: f32, y: f32) -> Option<RowPropHit> {
        self.last_row_prop_hits
            .iter()
            .rev()
            .find(|(hx, hy, hw, hh, _)| x >= *hx && x < *hx + *hw && y >= *hy && y < *hy + *hh)
            .map(|(_, _, _, _, hit)| *hit)
    }

    fn note_frame(&mut self, full: bool) {
        if full {
            self.full_frames += 1;
        } else {
            self.blit_frames += 1;
        }
        if self.stats_enabled {
            let total = self.full_frames + self.blit_frames;
            if total <= 5 || total.is_multiple_of(120) {
                eprintln!(
                    "render stats: full={} blit={}",
                    self.full_frames, self.blit_frames
                );
            }
        }
    }

    fn acquire_frame(&mut self) -> Option<wgpu::SurfaceTexture> {
        match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => Some(frame),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                drop(frame);
                self.try_configure();
                None
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.try_configure();
                None
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                match self.instance.create_surface(self.window.clone()) {
                    Ok(surface) => {
                        self.surface = surface;
                        self.try_configure();
                    }
                    Err(e) => eprintln!("Failed to recreate surface: {e}"),
                }
                None
            }
            wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded
            | wgpu::CurrentSurfaceTexture::Validation => None,
        }
    }

    fn ensure_scene_texture(&mut self) -> wgpu::Texture {
        let needs_new = match &self.scene_texture {
            Some(texture) => {
                texture.width() != self.config.width
                    || texture.height() != self.config.height
                    || texture.format() != self.config.format
            }
            None => true,
        };
        if needs_new {
            self.scene_texture = Some(self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Scene Cache"),
                size: wgpu::Extent3d {
                    width: self.config.width,
                    height: self.config.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.config.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            }));
            self.scene_key = None;
            self.blit_bind_group = None;
            self.previous_scene_texture = None;
        }
        self.scene_texture.clone().unwrap()
    }

    fn blit_bind_group(&mut self) -> Option<wgpu::BindGroup> {
        if let Some(bind_group) = &self.blit_bind_group {
            return Some(bind_group.clone());
        }
        let texture = self.scene_texture.as_ref()?;
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let previous_view = self
            .previous_scene_texture
            .as_ref()
            .unwrap_or(texture)
            .create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blit Bind Group"),
            layout: &self.scene_blit_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.blit_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.fade_uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&previous_view),
                },
            ],
        });
        self.blit_bind_group = Some(bind_group.clone());
        Some(bind_group)
    }

    fn write_caret(&mut self, quad: &QuadInstance) {
        if self.caret_buffer.is_none() {
            self.caret_buffer = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Caret Buffer"),
                size: std::mem::size_of::<QuadInstance>() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let buffer = self.caret_buffer.as_ref().unwrap();
        let scaled = QuadInstance {
            pos: [quad.pos[0] * self.scale, quad.pos[1] * self.scale],
            size: [quad.size[0] * self.scale, quad.size[1] * self.scale],
            color: quad.color,
        };
        self.queue.write_buffer(
            buffer,
            0,
            bytemuck::cast_slice(std::slice::from_ref(&scaled)),
        );
    }

    fn caret_quad_at(&self, cursor: Cursor) -> Option<QuadInstance> {
        if self.is_drag_hidden(path_from_cursor(&cursor)) {
            return None;
        }
        let block = self
            .frame_blocks
            .iter()
            .find(|b| b.path == path_from_cursor(&cursor))?;
        if block.non_editable {
            return None;
        }
        let color = self.caret_color(1.0);
        let style = self.doc_caret_style;
        let (line_y_off, line_h) = match style {
            CaretStyle::Block => (0.0, block.line_height.max(1.0)),
            CaretStyle::Line => (2.0, (block.line_height - 4.0).max(1.0)),
        };
        if block.kind == BlockKind::Table {
            let (x, y, h) = self.caret_screen_pos(cursor)?;
            let table_tf = self
                .last_table_focus
                .as_ref()
                .filter(|tf| block.path.column.is_none() && tf.block_index == block.path.top);
            let style = table_tf.map_or(style, |tf| tf.caret_style);
            let width = table_tf
                .and_then(|tf| {
                    self.table_carets
                        .get(&(block.path.top, tf.row, tf.col))
                        .map(|(_, _, _, w)| *w)
                })
                .unwrap_or_else(|| caret_block_fallback_width(h));
            return Some(caret_quad_styled(
                x,
                y + match style {
                    CaretStyle::Block => self.caret_offset.1,
                    CaretStyle::Line => 2.0 + self.caret_offset.1,
                },
                match style {
                    CaretStyle::Block => h.max(1.0),
                    CaretStyle::Line => (h - 4.0).max(1.0),
                },
                self.caret_offset,
                color,
                style,
                width,
            ));
        }
        let (cx, cy) = self.cursor_local_pos(cursor)?;
        let width = caret_block_width(
            Some(&block.buffer),
            cursor.byte_offset,
            block.is_empty,
            block.line_height,
            self.caret_after,
        );
        Some(caret_quad_styled(
            block.left + cx,
            block.top + cy + line_y_off + self.caret_offset.1,
            line_h,
            self.caret_offset,
            color,
            style,
            width,
        ))
    }

    fn enqueue_media_request(&mut self, id: String, req: MediaRequest) {
        self.touch_media(&id);
        self.media_wanted.insert(id.clone());
        if self.media_textures.contains_key(&id) || self.media_in_flight.contains(&id) {
            return;
        }
        // Bound concurrent queued jobs so a document with many
        // offscreen images cannot pile up unbounded work.
        const MAX_IN_FLIGHT: usize = 16;
        if self.media_in_flight.len() >= MAX_IN_FLIGHT {
            return;
        }
        let Some(tx) = &self.media_decoder.tx else {
            return;
        };
        if tx.send(req).is_ok() {
            self.media_in_flight.insert(id);
        }
    }

    /// Queues in-memory bytes from a newly added attachment directly
    /// to the decoder, skipping the SQLite read-back on the hot path.
    pub fn queue_media_bytes(
        &mut self,
        id: String,
        filename: String,
        data: Vec<u8>,
        db_path: std::path::PathBuf,
    ) {
        self.enqueue_media_request(
            id.clone(),
            MediaRequest::Bytes {
                id,
                filename,
                data,
                db_path,
            },
        );
    }

    /// Queues an existing attachment for background blob read + decoding.
    /// Neither the SQLite read nor the decode touches the UI thread.
    pub fn queue_attachment(&mut self, id: String, db_path: std::path::PathBuf) {
        self.enqueue_media_request(id.clone(), MediaRequest::FromDb { id, db_path });
    }

    /// Uploads finished background decodes and returns true when a
    /// new texture or trim became available (invalidates cached scene).
    pub fn poll_decoded_media(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.media_decoder.rx.try_recv() {
            match msg {
                DecodedMedia::Image {
                    id,
                    filename,
                    rgba,
                    w,
                    h,
                } => {
                    self.media_in_flight.remove(&id);
                    if !self.media_wanted.contains(&id) {
                        continue;
                    }
                    self.media_labels.insert(id.clone(), filename);
                    let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                        label: Some("Media Image"),
                        size: wgpu::Extent3d {
                            width: w,
                            height: h,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: wgpu::TextureFormat::Rgba8UnormSrgb,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                        view_formats: &[],
                    });
                    self.queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &texture,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        &rgba,
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(w * 4),
                            rows_per_image: Some(h),
                        },
                        wgpu::Extent3d {
                            width: w,
                            height: h,
                            depth_or_array_layers: 1,
                        },
                    );
                    self.media_textures.insert(
                        id.clone(),
                        MediaTexture {
                            texture: texture.clone(),
                            width: w,
                            height: h,
                        },
                    );
                    self.touch_media(&id);
                    self.evict_media_over_budget(&id);
                    changed = true;
                }
                DecodedMedia::Trim { id, rect } => {
                    if self.media_wanted.contains(&id) {
                        self.decoded_cover_trims.push((id, rect));
                        changed = true;
                    }
                }
                DecodedMedia::Failed { id } => {
                    self.media_in_flight.remove(&id);
                }
            }
        }
        if changed {
            self.scene_epoch = self.scene_epoch.wrapping_add(1);
        }
        changed
    }

    /// Cover trim rects computed on the decode worker.
    pub fn take_decoded_cover_trims(&mut self) -> Vec<(String, [f32; 4])> {
        std::mem::take(&mut self.decoded_cover_trims)
    }

    pub fn set_media_label(&mut self, id: &str, label: &str) {
        self.media_labels.insert(id.to_owned(), label.to_owned());
    }

    /// Uploads a decoded video frame; bumps the scene epoch so the
    /// cached scene is re-rendered with the new frame.
    pub fn set_video_frame(&mut self, id: &str, width: u32, height: u32, data: &[u8]) {
        let needs_new = match self.media_textures.get(id) {
            Some(entry) => entry.width != width || entry.height != height,
            None => true,
        };
        if needs_new {
            let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Video Frame"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            self.media_textures.insert(
                id.to_owned(),
                MediaTexture {
                    texture,
                    width,
                    height,
                },
            );
            self.media_bind_groups.remove(id);
            self.touch_media(id);
            self.evict_media_over_budget(id);
        }
        let texture = &self.media_textures.get(id).unwrap().texture;
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.scene_epoch += 1;
    }

    fn touch_media(&mut self, id: &str) {
        self.media_tick += 1;
        self.media_last_used.insert(id.to_owned(), self.media_tick);
    }

    /// Evicts least-recently-used media textures (and their bind groups
    /// / pending bytes) while total GPU bytes exceed the budget.
    fn evict_media_over_budget(&mut self, keep: &str) {
        const BUDGET: u64 = 256 * 1024 * 1024;
        loop {
            let total: u64 = self
                .media_textures
                .values()
                .map(|t| t.width as u64 * t.height as u64 * 4)
                .sum();
            if total <= BUDGET {
                break;
            }
            let victim = self
                .media_last_used
                .iter()
                .filter(|(vid, _)| vid.as_str() != keep && self.media_textures.contains_key(*vid))
                .min_by_key(|(_, tick)| **tick)
                .map(|(vid, _)| vid.clone());
            let Some(victim) = victim else { break };
            self.media_textures.remove(&victim);
            self.media_bind_groups.remove(&victim);
            self.media_last_used.remove(&victim);
        }
    }

    /// Whether a decoded texture or an in-flight decode exists for `id`.
    pub fn has_media(&self, id: &str) -> bool {
        self.media_textures.contains_key(id) || self.media_in_flight.contains(id)
    }

    pub fn has_media_label(&self, id: &str) -> bool {
        self.media_labels.contains_key(id)
    }

    /// Drops every cached media asset whose id is not in `keep`
    /// (called when the set of live panes changes).
    pub fn prune_media(&mut self, keep: &HashSet<String>) {
        // Icons (and the drag capture) live in the same maps but
        // are page-independent: retaining them avoids re-parsing
        // and re-uploading every icon on every page switch.
        let retained =
            |id: &String| keep.contains(id) || id.starts_with("icon:") || id == "__drag__";
        let before = self.media_textures.len();
        let before_pending = self.media_in_flight.len();
        self.media_textures.retain(|id, _| retained(id));
        self.media_bind_groups.retain(|id, _| retained(id));
        self.media_labels.retain(|id, _| retained(id));
        self.media_last_used.retain(|id, _| retained(id));
        self.media_wanted.retain(|id| retained(id));
        self.media_in_flight.retain(|id| retained(id));
        if self.media_textures.len() != before || self.media_in_flight.len() != before_pending {
            // Invalidate the cached scene so a pruned image doesn't
            // linger or flicker until an unrelated cache bust.
            self.scene_epoch = self.scene_epoch.wrapping_add(1);
        }
    }

    /// Rasterizes a vendored Lucide SVG (tinted) into a cached texture
    /// stored alongside media textures; `None` for unknown names.
    fn icon_texture(&mut self, name: &str, color: &str) -> Option<()> {
        let key = format!("icon:{name}:{color}");
        if self.media_textures.contains_key(&key) {
            self.touch_media(&key);
            return Some(());
        }
        let svg = icon_svg(name)?.replace("currentColor", color);
        let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).ok()?;
        const PX: u32 = 48;
        let mut pixmap = resvg::tiny_skia::Pixmap::new(PX, PX)?;
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(PX as f32 / 24.0, PX as f32 / 24.0),
            &mut pixmap.as_mut(),
        );
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Icon"),
            size: wgpu::Extent3d {
                width: PX,
                height: PX,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        // tiny-skia stores premultiplied alpha; the media pipeline
        // alpha-blends straight-alpha textures, so demultiply first.
        let mut icon_data = pixmap.data().to_vec();
        for px in icon_data.as_chunks_mut::<4>().0 {
            let a = px[3];
            if a > 0 && a < 255 {
                let inv = 255.0 / a as f32;
                px[0] = (px[0] as f32 * inv).min(255.0) as u8;
                px[1] = (px[1] as f32 * inv).min(255.0) as u8;
                px[2] = (px[2] as f32 * inv).min(255.0) as u8;
            }
        }
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &icon_data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(PX * 4),
                rows_per_image: Some(PX),
            },
            wgpu::Extent3d {
                width: PX,
                height: PX,
                depth_or_array_layers: 1,
            },
        );
        self.media_textures.insert(
            key.clone(),
            MediaTexture {
                texture,
                width: PX,
                height: PX,
            },
        );
        self.touch_media(&key);
        self.evict_media_over_budget(&key);
        Some(())
    }

    /// Queues one icon instance (logical coords) for the media pass.
    #[allow(clippy::too_many_arguments)]
    fn push_icon(
        &mut self,
        name: &str,
        color: &str,
        x: f32,
        y: f32,
        size: f32,
        alpha: f32,
        media_instances: &mut Vec<MediaQuad>,
        media_draws: &mut Vec<(String, usize)>,
    ) {
        if self.icon_texture(name, color).is_none() {
            return;
        }
        media_instances.push(MediaQuad {
            pos: [x, y],
            size: [size, size],
            uv_offset: [0.0, 0.0],
            uv_scale: [1.0, 1.0],
            tint: [1.0, 1.0, 1.0, alpha],
        });
        media_draws.push((format!("icon:{name}:{color}"), media_instances.len() - 1));
    }

    fn push_notebook_guides(
        &mut self,
        blocks: &[LaidOutBlock],
        base_x: f32,
        column_width: f32,
        scroll: f32,
        pane_top: f32,
        pane_bottom: f32,
        rules: bool,
        numbers: bool,
        quads: &mut Vec<QuadInstance>,
        text_specs: &mut Vec<(Rc<Buffer>, f32, f32, TextBounds, Color)>,
    ) {
        if !rules && !numbers {
            return;
        }
        let mut lines = Vec::new();
        for block in blocks {
            if matches!(
                block.kind,
                BlockKind::Table
                    | BlockKind::Columns
                    | BlockKind::Divider
                    | BlockKind::Image
                    | BlockKind::Audio
                    | BlockKind::Video
                    | BlockKind::File
            ) {
                continue;
            }
            for run in block.buffer.layout_runs() {
                lines.push((block.buffer_top + run.line_top - scroll, run.line_height));
            }
        }
        lines.sort_by(|a, b| a.0.total_cmp(&b.0));
        let bounds = TextBounds {
            left: 0,
            top: pane_top as i32,
            right: self.logical_width() as i32,
            bottom: pane_bottom as i32,
        };
        let rule_color = if self.theme.light {
            [0.56, 0.53, 0.48, 0.42]
        } else {
            let mut color = self.editor_palette.divider;
            color[3] = 0.23;
            color
        };
        for (index, (line_top, line_height)) in lines.into_iter().enumerate() {
            if line_top + line_height < pane_top || line_top > pane_bottom {
                continue;
            }
            if rules {
                quads.push(QuadInstance {
                    pos: [base_x, line_top + line_height - 1.0],
                    size: [column_width, 1.0],
                    color: rule_color,
                });
            }
            if numbers {
                let number_color = self.theme.muted_color();
                let mut buffer = Buffer::new(
                    &mut self.font_system,
                    Metrics::new(11.0, line_height.max(14.0)),
                );
                buffer.set_size(Some(28.0), Some(line_height.max(14.0)));
                buffer.set_text(
                    &(index + 1).to_string(),
                    &Attrs::new()
                        .family(Family::Name(&self.ui_font))
                        .color(number_color),
                    Shaping::Advanced,
                    Some(glyphon::cosmic_text::Align::Right),
                );
                buffer.shape_until_scroll(&mut self.font_system, false);
                let number_x = base_x + 2.0;
                let y = line_top + ((line_height - 14.0) * 0.5).max(0.0);
                text_specs.push((Rc::new(buffer), number_x, y, bounds, number_color));
            }
        }
    }

    fn page_divider_color(&self) -> [f32; 4] {
        if self.theme.light {
            let (r, g, b) = self.theme.text_faint;
            [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 0.72]
        } else {
            self.theme.border4(0.5)
        }
    }

    /// Returns an already-decoded texture; decoding happens on the
    /// background worker via `set_media_bytes` / `poll_decoded_media`.
    fn image_texture(&mut self, id: &str) -> Option<(wgpu::Texture, u32, u32)> {
        let entry = self.media_textures.get(id)?;
        let result = (entry.texture.clone(), entry.width, entry.height);
        self.touch_media(id);
        Some(result)
    }

    fn media_bind_group(&mut self, id: &str) -> Option<wgpu::BindGroup> {
        if let Some(bind_group) = self.media_bind_groups.get(id) {
            return Some(bind_group.clone());
        }
        let entry = self.media_textures.get(id)?;
        let view = entry
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Media Bind Group"),
            layout: &self.blit_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.blit_sampler),
                },
                // Shared blit layout has a third (fade uniform) binding;
                // media shaders don't use it but the layout requires it.
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.fade_uniform.as_entire_binding(),
                },
            ],
        });
        self.media_bind_groups
            .insert(id.to_owned(), bind_group.clone());
        Some(bind_group)
    }

    /// If the point hits a media block's media area, returns its
    /// path, attachment id and kind.
    pub fn media_at_point(&self, x: f32, y: f32) -> Option<(BlockPath, String, BlockKind)> {
        for block in &self.frame_blocks {
            if !matches!(
                block.kind,
                BlockKind::Image | BlockKind::Audio | BlockKind::Video | BlockKind::File
            ) {
                continue;
            }
            let media_bottom = if block.kind == BlockKind::Image || block.media_height > 0.0 {
                block.top + block.media_height
            } else {
                block.top + block.height
            };
            if x >= block.prefix_left
                && y >= block.top
                && y < media_bottom
                && let Some(id) = &block.attachment_id
            {
                return Some((block.path, id.clone(), block.kind));
            }
        }
        None
    }

    /// Presents the cached scene texture plus a fresh caret quad.
    fn present_cached(&mut self, caret: QuadInstance, show_caret: bool) {
        let Some(blit_bind_group) = self.blit_bind_group() else {
            return;
        };
        let Some(frame) = self.acquire_frame() else {
            return;
        };
        self.write_caret(&caret);
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Caret Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.blit_pipeline);
            pass.set_bind_group(0, &blit_bind_group, &[]);
            pass.draw(0..3, 0..1);
            if show_caret {
                // The live caret clips to the active split pane
                // like all other doc content.
                let (sx, sy, sw, sh) =
                    self.active_pane_id
                        .and_then(|id| {
                            self.pane_rects.iter().find(|pane| pane.0 == id).map(
                                |(_, x, y, w, h)| {
                                    pane_scissor_rect(
                                        *x,
                                        *y,
                                        *w,
                                        *h,
                                        self.scale,
                                        self.config.width,
                                        self.config.height,
                                    )
                                },
                            )
                        })
                        .unwrap_or_else(|| {
                            center_pane_scissor_rect(
                                self.last_left_divider_x.unwrap_or(0.0),
                                self.last_right_divider_x
                                    .unwrap_or_else(|| self.logical_width()),
                                self.logical_height(),
                                self.scale,
                                self.config.width,
                                self.config.height,
                            )
                        });
                pass.set_scissor_rect(sx, sy, sw, sh);
                pass.set_pipeline(&self.quad_pipeline);
                pass.set_bind_group(0, &self.globals_bind_group, &[]);
                pass.set_vertex_buffer(0, self.caret_buffer.as_ref().unwrap().slice(..));
                pass.draw(0..6, 0..1);
            }
        }
        self.draw_snow(&mut encoder, &view);
        self.draw_drag_layer(&mut encoder, &view);
        self.draw_rounded_corners(&mut encoder, &view);
        self.queue.submit(Some(encoder.finish()));
        self.queue.present(frame);
        self.note_frame(false);
    }

    /// Logs a text prepare/render failure once per failure streak
    /// (the frame is skipped instead of panicking).
    fn note_text_problem(&mut self, what: &str, err: impl std::fmt::Display) {
        if !self.text_error_logged {
            eprintln!("{what} failed (skipping frame): {err}");
            self.text_error_logged = true;
        }
    }

    /// GPU drag layer for the cached-scene fast path: soft shadow
    /// rects + the captured block texture at the float position.
    /// (The full-render path draws the same quad via the overlay
    /// media pass in `draw_frame_quads`.)
    fn draw_rounded_corners(&self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView) {
        let radius = 0.0 * self.scale;
        if self.window.is_maximized() || radius <= 0.0 {
            return;
        }
        let params: [f32; 4] = [self.config.width as f32, self.config.height as f32, radius, 0.0];
        self.queue
            .write_buffer(&self.corner_params_buf, 0, bytemuck::cast_slice(&params));
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rounded_corners_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.corner_pipeline);
        pass.set_bind_group(0, &self.corner_bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    fn draw_drag_layer(&mut self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView) {
        if self.drag_texture.is_none() || !self.drag_capture_active {
            return;
        }
        let (cx, _cy, cw, ch) = self.drag_capture_logical;
        let (cap_w, cap_h) = self.drag_capture_physical;
        let (tex_w, tex_h) = self.drag_texture_cap;
        let s = self.scale;
        let dx = self.drag_x_offset;
        // One soft shadow: SDF falloff (see shadow.wgsl) with
        // blur/corner radii encoded in color.r/g (px / 255),
        // expanded by the blur around a slight down-right bias.
        // Much tighter and smoother than the old double quad.
        let blur = 9.0 * s;
        let shadows = [QuadInstance {
            pos: [(cx + dx + 1.0) * s - blur, (self.drag_top + 4.0) * s - blur],
            size: [cw * s + 2.0 * blur, ch * s + 2.0 * blur],
            color: [blur / 255.0, (9.0 * s) / 255.0, 0.0, 0.32],
        }];
        if self.drag_shadow_buffer.is_none() {
            self.drag_shadow_buffer = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Drag Shadow Buffer"),
                size: (std::mem::size_of::<QuadInstance>() * shadows.len()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let shadow_buffer = self.drag_shadow_buffer.clone().unwrap();
        self.queue
            .write_buffer(&shadow_buffer, 0, bytemuck::cast_slice(&shadows));
        let media = MediaQuad {
            pos: [(cx + dx) * s, self.drag_top * s],
            size: [cw * s, ch * s],
            uv_offset: [0.0, 0.0],
            uv_scale: [
                cap_w as f32 / tex_w.max(1) as f32,
                cap_h as f32 / tex_h.max(1) as f32,
            ],
            tint: [1.0, 1.0, 1.0, 1.0],
        };
        if self.drag_instance_buffer.is_none() {
            self.drag_instance_buffer = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Drag Instance Buffer"),
                size: std::mem::size_of::<MediaQuad>() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let instance_buffer = self.drag_instance_buffer.clone().unwrap();
        self.queue
            .write_buffer(&instance_buffer, 0, bytemuck::bytes_of(&media));
        let Some(bind_group) = self.media_bind_group("__drag__") else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Drag Layer Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.shadow_pipeline);
        pass.set_bind_group(0, &self.globals_bind_group, &[]);
        pass.set_vertex_buffer(0, shadow_buffer.slice(..));
        pass.draw(0..6, 0..shadows.len() as u32);
        pass.set_pipeline(&self.drag_pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.set_bind_group(1, &self.globals_bind_group, &[]);
        pass.set_vertex_buffer(0, instance_buffer.slice(..));
        pass.draw(0..6, 0..1);
    }

    /// Shapes every block buffer, stacks them vertically, updates the
    /// frame hit-test/nav caches, and reveals the caret.
    /// Width of a prefix label ("3.", "[1]"), reusing the shaped
    /// prefix cache instead of shaping a throwaway buffer per block
    /// per layout (that was O(blocks) shaping on every frame).
    fn measure_prefix(&mut self, label: &str, metrics: Metrics) -> f32 {
        let key = (
            label.to_owned(),
            metrics.font_size.to_bits(),
            metrics.line_height.to_bits(),
            self.theme.light,
        );
        if let Some(cached) = self.prefix_cache.get(&key) {
            return cached
                .layout_runs()
                .next()
                .map(|run| run.line_w)
                .unwrap_or(12.0);
        }
        let mut buf = Buffer::new(&mut self.font_system, metrics);
        buf.set_size(None, None);
        buf.set_text(
            label,
            &Attrs::new().family(Family::Name(&self.ui_font)),
            Shaping::Advanced,
            None,
        );
        buf.shape_until_scroll(&mut self.font_system, false);
        let w = buf
            .layout_runs()
            .next()
            .map(|run| run.line_w)
            .unwrap_or(12.0);
        self.prefix_cache.insert(key, Rc::new(buf));
        w
    }

    /// Centered page-title buffer (cached): the stored page name,
    /// always larger than H1, or the live inline-edit buffer.
    fn title_buffer(&mut self, text: &str, column_width: f32, placeholder: bool) -> Rc<Buffer> {
        let body_px = self.body_px();
        let title_px = (body_px * 2.25).max(body_px * 1.82 * 1.08).min(68.0);
        let key = (
            text.to_owned(),
            title_px.to_bits(),
            column_width.to_bits(),
            self.theme.light,
            placeholder,
            self.editor_font.clone(),
        );
        if let Some((cached_key, buf)) = &self.title_cache
            && *cached_key == key
        {
            return buf.clone();
        }
        let color = if placeholder {
            doc_faint_color_for(self.theme.light)
        } else {
            doc_color_for(self.theme.light)
        };
        let mut buf = Buffer::new(
            &mut self.font_system,
            Metrics::new(title_px, title_px * 1.18),
        );
        buf.set_size(Some(column_width), None);
        buf.set_text(
            text,
            &Attrs::new()
                .family(Family::Name(&self.editor_font))
                .color(color)
                .weight(Weight::NORMAL),
            Shaping::Advanced,
            Some(glyphon::cosmic_text::Align::Center),
        );
        buf.shape_until_scroll(&mut self.font_system, false);
        let rc = Rc::new(buf);
        self.title_cache = Some((key, rc.clone()));
        rc
    }

    /// Small cached label buffer (button/hint text).
    fn label_buffer(&mut self, text: &str, size: f32, color: Color, font: &str) -> Rc<Buffer> {
        let key = (
            text.to_owned(),
            size.to_bits(),
            font.to_owned(),
            (color.r(), color.g(), color.b(), color.a()),
        );
        if let Some(buf) = self.label_cache.get(&key) {
            return buf.clone();
        }
        let mut buf = Buffer::new(&mut self.font_system, Metrics::new(size, size * 1.3));
        buf.set_size(None, None);
        buf.set_text(
            text,
            &Attrs::new().family(Family::Name(font)).color(color),
            Shaping::Advanced,
            None,
        );
        buf.shape_until_scroll(&mut self.font_system, false);
        let rc = Rc::new(buf);
        if self.label_cache.len() > 256 {
            self.label_cache.clear();
        }
        self.label_cache.insert(key, rc.clone());
        rc
    }

    /// Tag chip buffer ("#tag", natural width), cached.
    fn chip_buffer(&mut self, tag: &str) -> Rc<Buffer> {
        let size = (self.body_px() * 0.60).clamp(11.0, 16.0);
        let key = (
            tag.to_owned(),
            size.to_bits(),
            self.theme.light,
            self.editor_font.clone(),
        );
        if let Some(buf) = self.chip_cache.get(&key) {
            return buf.clone();
        }
        let font = self.editor_font.clone();
        let mut buf = Buffer::new(&mut self.font_system, Metrics::new(size, size * 1.3));
        buf.set_size(None, None);
        buf.set_text(
            &format!("#{tag}"),
            &Attrs::new()
                .family(Family::Name(&font))
                .color(doc_color_for(self.theme.light)),
            Shaping::Advanced,
            None,
        );
        buf.shape_until_scroll(&mut self.font_system, false);
        let rc = Rc::new(buf);
        if self.chip_cache.len() > 512 {
            self.chip_cache.clear();
        }
        self.chip_cache.insert(key, rc.clone());
        rc
    }

    /// Computes the page-header geometry (cover band + centered
    /// title + tags row) in unscrolled document coordinates. The
    /// cover band height follows the animation spring, so content
    /// below glides down/up as it opens/closes.
    fn layout_header(
        &mut self,
        hv: &HeaderView,
        base_x: f32,
        column_width: f32,
        surface_left: f32,
        surface_top: f32,
        surface_width: f32,
        surface_height: f32,
    ) -> Option<HeaderLayout> {
        // A page cover belongs to its pane. Size and crop it against
        // that pane's visible width so splitting never leaves one
        // app-wide cover behind the individual pages.
        let band_w = surface_width.max(0.0);
        let band_h = pane_cover_band_height(band_w, surface_height);
        let cover_anim_h = if hv.cover_id.is_some() {
            band_h * hv.cover_anim.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let mut y = surface_top + cover_anim_h;
        let cover = hv.cover_id.as_ref().and_then(|id| {
            // Media textures decode lazily on first draw; request
            // it here so the band geometry exists on frame one.
            if !self.media_textures.contains_key(id) {
                self.image_texture(id);
            }
            self.media_textures.get(id).map(|tex| {
                let (img_w, img_h) = (tex.width as f32, tex.height as f32);
                // Subtle parallax: the image lags the scroll by
                // 22% of it, within whatever range zoom leaves.
                let parallax = (self.scroll_offset * 0.22).clamp(0.0, band_h * 0.5);
                let (uv_offset, uv_scale, range_x, range_y) = cover_uv_rect_trimmed(
                    img_w,
                    img_h,
                    hv.cover_trim,
                    band_w,
                    band_h,
                    hv.focal_x,
                    hv.focal_y,
                    hv.zoom,
                    parallax,
                );
                // Zoom-anchor math operates in trimmed-image space
                // (focal/zoom are relative to the content rect).
                let (geom_w, geom_h) = match hv.cover_trim {
                    Some(t) => (
                        ((t[2] - t[0]).clamp(0.001, 1.0) * img_w).max(1.0),
                        ((t[3] - t[1]).clamp(0.001, 1.0) * img_h).max(1.0),
                    ),
                    None => (img_w, img_h),
                };
                CoverGeom {
                    x0: surface_left,
                    top: surface_top,
                    width: band_w,
                    height: cover_anim_h,
                    vis_x0: surface_left,
                    vis_width: surface_width,
                    img_w: geom_w,
                    img_h: geom_h,
                    uv_offset,
                    uv_scale,
                    range_x,
                    range_y,
                }
            })
        });
        // Dedicated row above the title for the "Add cover" ghost
        // pill (only when there is no cover band above it): the
        // space is always reserved so the pill never clips into
        // the toolbar and hovering causes no layout shift.
        let has_cover = hv.cover_id.is_some();
        let cover_ghost_row = if has_cover { None } else { Some((y, 36.0)) };
        y += if has_cover { 26.0 } else { 36.0 };
        let (title_text, placeholder) = match &hv.title_edit {
            // Blank edit: show the placeholder so the caret anchors
            // at its centered start instead of the buffer's left edge.
            Some((buf, _)) if buf.is_empty() => (hv.title_placeholder.to_owned(), true),
            Some((buf, _)) => (buf.clone(), false),
            None if hv.title.trim().is_empty() => (hv.title_placeholder.to_owned(), true),
            None => (hv.title.clone(), false),
        };
        let title_buffer = self.title_buffer(&title_text, column_width, placeholder);
        let title_height: f32 = title_buffer
            .layout_runs()
            .map(|r| r.line_height)
            .sum::<f32>()
            .max(1.0);
        let title_top = y;
        y += title_height;
        // Tags row: centered chips, wrapping within the measure.
        // The row's space is always reserved (28px when empty, for
        // the "Add tag" ghost pill) so it never overlaps the first
        // block below.
        let mut tags: Vec<TagGeom> = Vec::new();
        y += 12.0;
        let tags_top = y;
        let mut tag_ghost_row = None;
        if !hv.tags.is_empty() {
            let chip_h = 26.0f32;
            let mut rows: Vec<Vec<(Rc<Buffer>, f32)>> = Vec::new();
            let mut row: Vec<(Rc<Buffer>, f32)> = Vec::new();
            let mut row_w = 0.0f32;
            for tag in &hv.tags {
                let buf = self.chip_buffer(tag);
                let text_w = buf.layout_runs().next().map(|r| r.line_w).unwrap_or(40.0);
                let w = text_w + 20.0;
                if !row.is_empty() && row_w + 8.0 + w > column_width {
                    rows.push(std::mem::take(&mut row));
                    row_w = 0.0;
                }
                if !row.is_empty() {
                    row_w += 8.0;
                }
                row.push((buf, w));
                row_w += w;
            }
            if !row.is_empty() {
                rows.push(row);
            }
            let rows_h = rows.len() as f32 * chip_h + (rows.len().saturating_sub(1) as f32) * 6.0;
            let mut ry = y;
            for row in rows {
                let total: f32 = row.iter().map(|(_, w)| *w).sum::<f32>()
                    + (row.len().saturating_sub(1) as f32) * 8.0;
                let mut cx = base_x + ((column_width - total) / 2.0).max(0.0);
                for (buf, w) in row {
                    tags.push(TagGeom {
                        buffer: buf,
                        x: cx,
                        y: ry,
                        w,
                        h: chip_h,
                    });
                    cx += w + 8.0;
                }
                ry += chip_h + 6.0;
            }
            y += rows_h;
        } else {
            tag_ghost_row = Some((tags_top, 28.0));
            y += 28.0;
        }
        let tags_bottom = y;
        let copy_button = (base_x + column_width - 24.0, y + 2.0, 22.0, 22.0);
        let divider_y = y + 30.0;
        let row_props_top = if let Some(rp) = &hv.row_props {
            let top = y + 40.0;
            y = top + rp.items.len() as f32 * 30.0 + 38.0;
            Some(top)
        } else {
            y += 44.0;
            None
        };
        Some(HeaderLayout {
            height: y - surface_top,
            cover,
            title_buffer,
            title_top,
            title_height,
            tags,
            cover_ghost_row,
            tag_ghost_row,
            tags_bottom,
            copy_button,
            divider_y,
            row_props_top,
        })
    }

    fn layout_document(&mut self, doc: &Document, ctx: &LayoutCtx) -> LayoutOutput {
        let base_x = ctx.base_x;
        let column_width = ctx.column_width;
        let content_top = ctx.content_top;
        let show_doc = ctx.show_doc;
        let cursor = doc.cursor();
        let mut laid_out: Vec<LaidOutBlock> = Vec::with_capacity(doc.blocks().len());
        let mut separators: Vec<SeparatorGeom> = Vec::new();
        let mut group_rects: Vec<GroupRect> = Vec::new();
        // (buffer, left, unscrolled top) for bullet/number/todo prefixes.
        let mut prefix_buffers: Vec<(Rc<Buffer>, f32, f32)> = Vec::new();
        let mut table_buffers: Vec<(Rc<Buffer>, f32, f32)> = Vec::new();
        self.table_carets.clear();
        self.table_sels.clear();
        self.table_flashes.clear();
        let mut prefix_icons: Vec<Option<&'static str>> = Vec::with_capacity(doc.blocks().len());
        let mut code_labels: Vec<(Rc<Buffer>, f32, f32)> = Vec::new();
        let mut caret_pos = (base_x, content_top);
        let body_px = self.body_px();
        let code_px = self.code_px();
        let body_line_px = body_px * 1.5;
        let mut caret_height = body_line_px;
        let mut y_cursor = content_top;
        let mut numbered_counters: HashMap<u32, usize> = HashMap::new();
        let mut skip_below_level: Option<u32> = None;
        // Pairwise inter-block spacing (see `gap_between`): gaps
        // are added BEFORE each visible block (never after the
        // last one), scaled with the editor font size.
        let gap_scale = (body_px / 22.0).clamp(0.7, 1.6);
        let mut prev_visible: Option<(BlockKind, u32)> = None;
        let empty_buffer: Rc<Buffer> = {
            let mut buf = Buffer::new(&mut self.font_system, Metrics::new(body_px, body_line_px));
            buf.set_size(Some(column_width), None);
            buf.shape_until_scroll(&mut self.font_system, false);
            Rc::new(buf)
        };
        // Blocks whose bands intersect this range (plus the active
        // block) are shaped; all others get estimated heights.
        // Overscan grows with smoothed scroll velocity so fast
        // flings shape ahead of the viewport instead of flashing
        // estimated (unshaped) blocks.
        let now = Instant::now();
        if let Some(t) = self.scroll_seen_at {
            let dt = (now - t).as_secs_f32().max(0.001);
            let inst = (self.scroll_offset - self.scroll_seen_offset) / dt;
            self.scroll_vel_smooth += (inst - self.scroll_vel_smooth) * 0.35;
        }
        self.scroll_seen_at = Some(now);
        self.scroll_seen_offset = self.scroll_offset;
        let vel_extra = (self.scroll_vel_smooth.abs() * 0.40).clamp(0.0, 1800.0);
        let shape_top = ctx.surface_top + self.scroll_offset - SHAPE_MARGIN_BEFORE - vel_extra;
        let shape_bottom = ctx.surface_top
            + self.scroll_offset
            + ctx.surface_height
            + SHAPE_MARGIN_AFTER
            + vel_extra;
        let mut shaped_ids: HashSet<String> = HashSet::new();
        let shaped_cell_local = std::cell::RefCell::new(std::collections::HashSet::new());
        let shaped_cell = ctx.shaped_ids.unwrap_or(&shaped_cell_local);
        // Equation numbers by block id for rendered Math labels.
        let owned_equation_numbers;
        let equation_numbers: &std::collections::HashMap<String, usize> = match ctx.equation_numbers
        {
            Some(m) => m,
            None => {
                owned_equation_numbers = doc.equation_numbers();
                &owned_equation_numbers
            }
        };
        // Page header (cover + title + tags) sits above the blocks;
        // blocks start below it. Its height animates with the
        // cover spring, pushing content down / gliding it up.
        let header_layout: Option<HeaderLayout> = if ctx.show_doc || ctx.header.is_some() {
            ctx.header.and_then(|hv| {
                self.layout_header(
                    hv,
                    base_x,
                    column_width,
                    ctx.surface_left,
                    ctx.surface_top,
                    ctx.surface_width,
                    ctx.surface_height,
                )
            })
        } else {
            None
        };
        if let Some(hl) = &header_layout {
            y_cursor = ctx.surface_top + hl.height;
            caret_pos = (base_x, y_cursor);
        }

        // 1. Get a shaped Buffer per block (cached by id + signature +
        //    width) and stack them vertically at unscrolled positions.
        for (idx, block) in doc.blocks().iter().enumerate() {
            let cur_path = BlockPath {
                top: ctx.path_prefix.map(|(t, _)| t).unwrap_or(idx),
                column: ctx.path_prefix.map(|(_, c)| c),
                index: idx,
            };
            let is_active = match ctx.active_cursor {
                Some(real) => path_from_cursor(&real) == cur_path,
                None => idx == cursor.block_index,
            };
            // Rendered preview (Math/Diagram) unless the block is
            // being edited (source shows under the caret) or the
            // user toggled this block back to source.
            let preview_mode = matches!(block.kind, BlockKind::Math | BlockKind::Diagram)
                && !is_active
                && !block.is_text_empty()
                && !self.source_blocks.contains(&block.id);
            let metrics = if preview_mode && block.kind == BlockKind::Math {
                Metrics::new(body_px * 1.12, body_px * 1.12 * 1.45)
            } else {
                metrics_for(block.kind, body_px, code_px)
            };
            let glide = self
                .block_glide_offsets
                .get(&block.id)
                .copied()
                .unwrap_or(0.0);

            if skip_below_level.is_some_and(|limit| block.level > limit) {
                numbered_counters.clear();
                prefix_icons.push(None);
                laid_out.push(LaidOutBlock {
                    path: cur_path,
                    prefix_icon: None,
                    width: column_width,
                    track_left: base_x,
                    buffer: empty_buffer.clone(),
                    base_top: y_cursor,
                    buffer_top: y_cursor,
                    height: 0.0,
                    line_height: 30.0,
                    media_height: 0.0,
                    media_width: 0.0,
                    media_texture: None,
                    attachment_id: None,
                    is_empty: true,
                    kind: block.kind,
                    non_editable: block.is_non_editable_link(),
                    left: base_x + block.level as f32 * LEVEL_INDENT,
                    prefix_left: base_x + block.level as f32 * LEVEL_INDENT,
                    table_cells: Vec::new(),
                    table_col_widths: Vec::new(),
                    table_row_heights: Vec::new(),
                });
                continue;
            }
            skip_below_level = None;

            // Space between this block and the previous visible
            // one (hidden/collapsed blocks neither take a gap nor
            // become the "previous" block).
            if let Some((prev_kind, prev_level)) = prev_visible {
                y_cursor += gap_between(prev_kind, prev_level, block.kind, block.level, gap_scale);
            }

            if block.kind == BlockKind::Columns {
                numbered_counters.clear();
                prefix_icons.push(None);
                let group_top = y_cursor;
                let empty_cols: Vec<Document> = Vec::new();
                let cols_docs = block.columns.as_ref().unwrap_or(&empty_cols);
                let n = cols_docs.len().max(1);
                let mut weights: Vec<f32> = block
                    .column_weights
                    .iter()
                    .map(|w| if w.is_finite() && *w > 0.0 { *w } else { 1.0 })
                    .collect();
                weights.truncate(n);
                while weights.len() < n {
                    weights.push(1.0);
                }
                let sum: f32 = weights.iter().sum::<f32>().max(0.001);
                let sep_w = 1.0f32;
                let avail = (column_width - sep_w * (n - 1) as f32).max(100.0);
                let mut track_x = base_x;
                let mut tracks: Vec<(f32, f32, usize, bool)> = Vec::new();
                let mut col_heights: Vec<f32> = Vec::new();
                let mut group_h = 0.0f32;
                for (c, child_doc) in cols_docs.iter().enumerate() {
                    let tw = avail * weights[c] / sum;
                    let pad_l = if c > 0 { 12.0 } else { 0.0 };
                    let pad_r = if c + 1 < n { 12.0 } else { 0.0 };
                    let child_ctx = LayoutCtx {
                        base_x: track_x + pad_l,
                        column_width: (tw - pad_l - pad_r).max(40.0),
                        content_top: group_top,
                        show_doc: true,
                        header: None,
                        surface_left: ctx.surface_left,
                        surface_top: ctx.surface_top,
                        surface_width: ctx.surface_width,
                        surface_height: ctx.surface_height,
                        active_cursor: ctx.active_cursor,
                        path_prefix: Some((idx, c)),
                        equation_numbers: Some(equation_numbers),
                        shaped_ids: Some(shaped_cell),
                    };
                    let parent_carets = std::mem::take(&mut self.table_carets);
                    let parent_sels = std::mem::take(&mut self.table_sels);
                    let parent_flashes = std::mem::take(&mut self.table_flashes);
                    let out = self.layout_document(child_doc, &child_ctx);
                    let child_carets = std::mem::take(&mut self.table_carets);
                    let child_sels = std::mem::take(&mut self.table_sels);
                    let child_flashes = std::mem::take(&mut self.table_flashes);
                    self.table_carets = parent_carets;
                    self.table_sels = parent_sels;
                    self.table_flashes = parent_flashes;
                    for ((_, r, cc), v) in child_carets {
                        self.table_carets.insert((idx, r, cc), v);
                    }
                    for ((_, r, cc), v) in child_sels {
                        self.table_sels.insert((idx, r, cc), v);
                    }
                    for ((_, r, cc), v) in child_flashes {
                        self.table_flashes.insert((idx, r, cc), v);
                    }
                    group_h = group_h.max(out.end_y - group_top);
                    col_heights.push(out.end_y - group_top);
                    for mut lb in out.laid_out {
                        let inner = lb.path.index;
                        lb.prefix_icon = out.prefix_icons.get(inner).copied().flatten();
                        lb.path.top = idx;
                        lb.path.column = Some(c);
                        laid_out.push(lb);
                    }
                    prefix_buffers.extend(out.prefix_buffers);
                    table_buffers.extend(out.table_buffers);
                    code_labels.extend(out.code_labels);
                    let is_empty_col = child_doc.blocks().len() == 1
                        && child_doc.blocks()[0].kind == BlockKind::Paragraph
                        && child_doc.blocks()[0].is_text_empty();
                    tracks.push((track_x, tw, c, is_empty_col));
                    track_x += tw + sep_w;
                }
                for (b, pair) in tracks.windows(2).enumerate() {
                    // The edge only spans where BOTH neighbours
                    // have content — no dangling line past the
                    // shorter column's end.
                    let h = col_heights[b].min(col_heights[b + 1]);
                    separators.push(SeparatorGeom {
                        x: pair[0].0 + pair[0].1,
                        top: group_top,
                        height: h,
                        top_index: idx,
                        boundary: b,
                    });
                }
                group_rects.push(GroupRect {
                    top_index: idx,
                    x0: base_x,
                    top: group_top,
                    width: column_width,
                    height: group_h,
                    tracks,
                });
                laid_out.push(LaidOutBlock {
                    path: cur_path,
                    prefix_icon: None,
                    width: column_width,
                    track_left: base_x,
                    buffer: empty_buffer.clone(),
                    base_top: group_top,
                    buffer_top: group_top,
                    height: group_h,
                    line_height: 30.0,
                    media_height: 0.0,
                    media_width: 0.0,
                    media_texture: None,
                    attachment_id: None,
                    is_empty: true,
                    kind: block.kind,
                    non_editable: block.is_non_editable_link(),
                    left: base_x,
                    prefix_left: base_x,
                    table_cells: Vec::new(),
                    table_col_widths: Vec::new(),
                    table_row_heights: Vec::new(),
                });
                y_cursor = group_top + group_h;
                prev_visible = Some((BlockKind::Table, 0));
                continue;
            }

            if block.kind == BlockKind::Table {
                numbered_counters.clear();
                prefix_icons.push(None);
                let focus = self.last_table_focus.clone();
                let default_table;
                let table: &TableData = match &block.table {
                    Some(t) => t,
                    None => {
                        default_table = TableData::default_grid();
                        &default_table
                    }
                };
                let cols = table.cols().max(1);
                let col_w = column_width / cols as f32;
                let cell_metrics = Metrics::new(code_px, code_px * 1.33);
                let est_table_h = TABLE_HEADER_H + table.rows.len() as f32 * TABLE_ROW_H;
                let table_in_band =
                    is_active || (y_cursor + est_table_h >= shape_top && y_cursor <= shape_bottom);
                if !table_in_band {
                    laid_out.push(LaidOutBlock {
                        path: cur_path,
                        prefix_icon: None,
                        width: column_width,
                        track_left: base_x,
                        buffer: empty_buffer.clone(),
                        base_top: y_cursor + glide,
                        buffer_top: y_cursor + glide,
                        height: est_table_h,
                        line_height: 30.0,
                        media_height: 0.0,
                        media_width: 0.0,
                        media_texture: None,
                        attachment_id: None,
                        is_empty: table.rows.iter().all(|row| {
                            row.iter()
                                .all(|cell| cell.iter().all(|s| s.text.is_empty()))
                        }),
                        kind: BlockKind::Table,
                        non_editable: false,
                        left: base_x,
                        prefix_left: base_x,
                        table_cells: Vec::new(),
                        table_col_widths: vec![col_w; cols],
                        table_row_heights: vec![TABLE_ROW_H; table.rows.len()],
                    });
                    y_cursor += est_table_h;
                    prev_visible = Some((block.kind, block.level));
                    continue;
                }
                shaped_ids.insert(block.id.clone());
                let mut cells: Vec<(usize, usize, f32, f32, f32, f32)> = Vec::new();
                let mut row_heights: Vec<f32> = Vec::new();
                let mut ty = y_cursor;
                for (r, row) in table.rows.iter().enumerate() {
                    // Lazy rows: shape only rows in/near the viewport
                    // band (plus the row being edited); other rows
                    // keep estimated heights + hit rects. A huge
                    // table otherwise shapes every cell on load.
                    let row_in_band = (ty + TABLE_ROW_H >= shape_top && ty <= shape_bottom)
                        || focus
                            .as_ref()
                            .is_some_and(|tf| tf.block_index == idx && tf.row == r);
                    if !row_in_band {
                        let row_h = 30.0;
                        for c in 0..cols {
                            let cell_x = base_x + c as f32 * col_w;
                            cells.push((
                                r,
                                c,
                                cell_x,
                                ty + glide,
                                cell_x + col_w,
                                ty + row_h + glide,
                            ));
                        }
                        row_heights.push(row_h);
                        ty += row_h;
                        continue;
                    }
                    let mut row_buffers: Vec<(Rc<Buffer>, f32, bool, usize, f32)> = Vec::new();
                    let mut row_h = 30.0f32;
                    for c in 0..cols {
                        let base_spans: &[InlineSpan] =
                            row.get(c).map(|s| s.as_slice()).unwrap_or(&[]);
                        let editing_here = matches!(&focus, Some(tf)
                            if tf.block_index == idx
                                && tf.row == r
                                && tf.col == c
                                && tf.editing.is_some());
                        let edit_owned: Vec<InlineSpan>;
                        let spans: &[InlineSpan] = if editing_here {
                            let text = focus.as_ref().unwrap().editing.as_ref().unwrap().0.clone();
                            let plain: String =
                                base_spans.iter().map(|s| s.text.as_str()).collect();
                            edit_owned = if text == plain {
                                base_spans.to_vec()
                            } else if text.is_empty() {
                                Vec::new()
                            } else {
                                let mut span = base_spans.first().cloned().unwrap_or_default();
                                span.text = text;
                                span.link = None;
                                span.footnote = None;
                                span.subscript = false;
                                span.superscript = false;
                                vec![span]
                            };
                            &edit_owned
                        } else {
                            base_spans
                        };
                        let cell_w = (col_w - 16.0).max(20.0);
                        let signature = spans_signature(
                            BlockKind::Paragraph,
                            spans,
                            cell_w,
                            block.align,
                            block.font.as_deref(),
                            self.theme.light,
                        );
                        let cache_key = format!("{}:table:{r}:{c}", block.id);
                        let buffer: Rc<Buffer> = match self.buffer_cache.get(&cache_key) {
                            Some(cached)
                                if cached.signature == signature && cached.max_width == cell_w =>
                            {
                                cached.buffer.clone()
                            }
                            _ => {
                                let mut buf = Buffer::new(&mut self.font_system, cell_metrics);
                                buf.set_size(Some(cell_w), None);
                                let default_attrs = attrs_for_span(
                                    &InlineSpan::new(""),
                                    BlockKind::Paragraph,
                                    doc_color_for(self.theme.light),
                                    &self.editor_font,
                                    &self.code_font,
                                    self.theme.light,
                                    block.font.as_deref(),
                                );
                                let rich: Vec<(String, Attrs)> = spans
                                    .iter()
                                    .map(|span| {
                                        let a = attrs_for_span(
                                            span,
                                            BlockKind::Paragraph,
                                            doc_color_for(self.theme.light),
                                            &self.editor_font,
                                            &self.code_font,
                                            self.theme.light,
                                            block.font.as_deref(),
                                        );
                                        (span.text.clone(), a)
                                    })
                                    .collect();
                                buf.set_rich_text(
                                    rich.iter().map(|(t, a)| (t.as_str(), a.clone())),
                                    &default_attrs,
                                    Shaping::Advanced,
                                    Some(cosmic_align(block.align)),
                                );
                                buf.shape_until_scroll(&mut self.font_system, false);
                                let rc = Rc::new(buf);
                                self.buffer_cache.insert(
                                    cache_key,
                                    CachedBuffer {
                                        signature,
                                        max_width: cell_w,
                                        buffer: rc.clone(),
                                    },
                                );
                                rc
                            }
                        };
                        let bh = buffer
                            .layout_runs()
                            .map(|run| run.line_height)
                            .sum::<f32>()
                            .max(cell_metrics.line_height);
                        row_h = row_h.max(bh + 8.0);
                        let text_w = buffer
                            .layout_runs()
                            .map(|run| run.line_w)
                            .fold(0.0f32, f32::max);
                        row_buffers.push((
                            buffer,
                            base_x + c as f32 * col_w,
                            editing_here,
                            c,
                            text_w,
                        ));
                    }
                    for (buffer, cell_x, editing_here, c, text_w) in &row_buffers {
                        let top = ty + 4.0 + glide;
                        let align = table.align.get(*c).copied().unwrap_or_default();
                        let text_x = match align {
                            CellAlign::Left => cell_x + 8.0,
                            CellAlign::Center => cell_x + ((col_w - text_w) / 2.0).max(8.0),
                            CellAlign::Right => cell_x + (col_w - 8.0 - text_w).max(8.0),
                        };
                        if !self.is_drag_hidden(cur_path) {
                            table_buffers.push((buffer.clone(), text_x, top));
                        }
                        cells.push((
                            r,
                            *c,
                            *cell_x,
                            ty + glide,
                            cell_x + col_w,
                            ty + row_h + glide,
                        ));
                        if *editing_here {
                            let (text, caret_byte) =
                                focus.as_ref().unwrap().editing.as_ref().unwrap();
                            let (cx, cy) =
                                compute_cursor_pos(buffer, *caret_byte, text.is_empty(), false);
                            let caret_width = caret_block_width(
                                Some(buffer.as_ref()),
                                *caret_byte,
                                text.is_empty(),
                                cell_metrics.line_height,
                                false,
                            );
                            self.table_carets.insert(
                                (idx, r, *c),
                                (text_x + cx, top + cy, cell_metrics.line_height, caret_width),
                            );
                            let tf = focus.as_ref().unwrap();
                            if let Some((sel_s, sel_e)) = &tf.sel {
                                let (sx, sy) =
                                    compute_cursor_pos(buffer, *sel_s, text.is_empty(), false);
                                let (ex, _) =
                                    compute_cursor_pos(buffer, *sel_e, text.is_empty(), false);
                                self.table_sels.insert(
                                    (idx, r, *c),
                                    (
                                        text_x + sx,
                                        top + sy,
                                        (ex - sx).max(1.0),
                                        cell_metrics.line_height,
                                    ),
                                );
                            }
                            if let Some((fs, fe, fa)) = &tf.flash {
                                let (sx, sy) =
                                    compute_cursor_pos(buffer, *fs, text.is_empty(), false);
                                let (ex, _) =
                                    compute_cursor_pos(buffer, *fe, text.is_empty(), false);
                                self.table_flashes.insert(
                                    (idx, r, *c),
                                    (
                                        text_x + sx,
                                        top + sy,
                                        (ex - sx).max(1.0),
                                        cell_metrics.line_height,
                                        *fa,
                                    ),
                                );
                            }
                        }
                    }
                    row_heights.push(row_h);
                    ty += row_h;
                }
                let height = ty - y_cursor;
                if is_active {
                    let mut placed = false;
                    if let Some(tf) = &focus
                        && tf.block_index == idx
                        && let Some(cell) =
                            cells.iter().find(|(r, c, ..)| *r == tf.row && *c == tf.col)
                    {
                        // Match caret_screen_pos: while editing, the
                        // caret sits at the edit position, not the
                        // cell origin (full/fast paths must agree).
                        caret_pos = match (
                            tf.editing.as_ref(),
                            self.table_carets.get(&(idx, tf.row, tf.col)),
                        ) {
                            (Some(_), Some((ex, ey, _, _))) => (*ex, *ey),
                            _ => (cell.2 + 8.0, cell.3 + 4.0),
                        };
                        placed = true;
                    }
                    if !placed && let Some(cell) = cells.first() {
                        caret_pos = (cell.2 + 8.0, cell.3 + 4.0);
                    }
                    caret_height = 30.0;
                }
                let mut dummy = Buffer::new(&mut self.font_system, metrics);
                dummy.set_size(Some(column_width), None);
                dummy.shape_until_scroll(&mut self.font_system, false);
                laid_out.push(LaidOutBlock {
                    path: cur_path,
                    prefix_icon: None,
                    width: column_width,
                    track_left: base_x,
                    buffer: Rc::new(dummy),
                    base_top: y_cursor + glide,
                    buffer_top: y_cursor + glide,
                    height,
                    line_height: 30.0,
                    media_height: 0.0,
                    media_width: 0.0,
                    media_texture: None,
                    attachment_id: None,
                    is_empty: table.rows.iter().all(|row| {
                        row.iter()
                            .all(|cell| cell.iter().all(|s| s.text.is_empty()))
                    }),
                    kind: BlockKind::Table,
                    non_editable: false,
                    left: base_x,
                    prefix_left: base_x,
                    table_cells: cells,
                    table_col_widths: vec![col_w; cols],
                    table_row_heights: row_heights,
                });
                y_cursor += height;
                prev_visible = Some((block.kind, block.level));
                continue;
            }

            // Indent + prefix geometry.
            let number_gutter = if self.show_line_numbers { 36.0 } else { 0.0 };
            let prefix_left = base_x + number_gutter + block.level as f32 * LEVEL_INDENT;
            let (prefix_text, prefix_width): (Option<String>, f32) = match block.kind {
                // Callout/todo/bullet prefixes are drawn as icons
                // (see draw_frame_quads), not text.
                BlockKind::Callout
                | BlockKind::BulletList
                | BlockKind::Todo
                | BlockKind::Toggle => (None, 32.0),
                BlockKind::NumberedList => {
                    numbered_counters.retain(|lvl, _| *lvl <= block.level);
                    let counter = numbered_counters.entry(block.level).or_insert(0);
                    *counter += 1;
                    let label = format!("{}.", *counter);
                    // Measure the label with the real font (cached)
                    // so large numbers never crowd the text.
                    let measured = self.measure_prefix(&label, metrics);
                    (Some(label), measured + 14.0)
                }
                BlockKind::Quote => (None, 20.0),
                BlockKind::DatabaseView => (None, 28.0),
                BlockKind::Footnote => {
                    let label = format!("[{}]", block.language.as_deref().unwrap_or("?"));
                    let measured = self.measure_prefix(&label, metrics);
                    (Some(label), measured + 10.0)
                }
                _ => (None, 0.0),
            };
            if block.kind != BlockKind::NumberedList {
                numbered_counters.clear();
            }
            prefix_icons.push(match block.kind {
                BlockKind::Toggle => Some(if block.collapsed {
                    "chevron-right"
                } else {
                    "chevron-down"
                }),
                BlockKind::Callout => Some(match block.callout_kind {
                    CalloutKind::Note => "info",
                    CalloutKind::Tip => "lightbulb",
                    CalloutKind::Important => "flag",
                    CalloutKind::Warning => "triangle-alert",
                    CalloutKind::Caution => "octagon-alert",
                }),
                BlockKind::Todo => Some(if block.checked {
                    "square-check-big"
                } else {
                    "square"
                }),
                BlockKind::DatabaseView => Some("table"),
                _ => None,
            });
            let text_left = prefix_left + prefix_width;
            let max_width = (base_x + column_width - text_left).max(100.0);

            // Media sizing: images (and playing videos) get a textured
            // area above the caption; audio/video/file get a placeholder
            // row with their filename. Peek at already-decoded textures
            // first: decoding an image is deferred until its block is
            // actually shaped (in/near the viewport).
            let peek_dims: Option<(wgpu::Texture, u32, u32)> = match block.kind {
                BlockKind::Image | BlockKind::Video => {
                    block.attachment_id.as_deref().and_then(|id| {
                        self.media_textures
                            .get(id)
                            .map(|entry| (entry.texture.clone(), entry.width, entry.height))
                    })
                }
                _ => None,
            };
            let size_media = |dims: &Option<(wgpu::Texture, u32, u32)>| {
                let (texture, width, height) = match block.kind {
                    BlockKind::Image | BlockKind::Video => match dims {
                        Some((texture, iw, ih)) => {
                            let mut w = (*iw as f32).min(max_width);
                            let mut h = w * (*ih as f32).max(1.0) / (*iw as f32).max(1.0);
                            if h > 520.0 {
                                h = 520.0;
                                w = h * (*iw as f32) / (*ih as f32).max(1.0);
                            }
                            (Some(texture.clone()), w, h)
                        }
                        None => (None, max_width, 80.0),
                    },
                    BlockKind::Audio | BlockKind::File => (None, max_width, 56.0),
                    _ => (None, 0.0, 0.0),
                };
                let offset = if block.kind == BlockKind::Image
                    || (block.kind == BlockKind::Video && texture.is_some())
                {
                    height + 8.0
                } else if matches!(
                    block.kind,
                    BlockKind::Audio | BlockKind::Video | BlockKind::File
                ) {
                    // Centre the placeholder label in its row.
                    ((height - metrics.line_height) / 2.0).max(0.0)
                } else {
                    0.0
                };
                (texture, width, height, offset)
            };
            let (mut media_texture, mut media_width, mut media_height, mut media_offset) =
                size_media(&peek_dims);

            // Lazy shaping: far-offscreen blocks keep an estimated
            // height (scrollbar/content height become approximate
            // until they enter the shape band) and are not shaped,
            // decoded, or cached.
            let est_lines = estimate_block_lines(block, max_width, metrics.font_size);
            let est_buffer_h = (est_lines as f32 * metrics.line_height).max(metrics.line_height);
            let est_total = if block.kind == BlockKind::Divider {
                DIVIDER_HEIGHT
            } else if block.kind == BlockKind::Image
                || (block.kind == BlockKind::Video && media_texture.is_some())
            {
                media_offset + est_buffer_h
            } else if matches!(
                block.kind,
                BlockKind::Audio | BlockKind::Video | BlockKind::File
            ) {
                media_height.max(est_buffer_h)
            } else {
                est_buffer_h
            };
            let should_shape =
                is_active || (y_cursor + est_total >= shape_top && y_cursor <= shape_bottom);
            if !should_shape {
                if block.kind == BlockKind::Toggle && block.collapsed {
                    skip_below_level = Some(block.level);
                }
                laid_out.push(LaidOutBlock {
                    path: cur_path,
                    prefix_icon: None,
                    width: column_width,
                    track_left: base_x,
                    buffer: empty_buffer.clone(),
                    base_top: y_cursor + glide,
                    buffer_top: y_cursor + media_offset + glide,
                    height: est_total,
                    line_height: metrics.line_height,
                    media_height: media_offset,
                    media_width,
                    media_texture: media_texture.clone(),
                    attachment_id: block.attachment_id.clone(),
                    is_empty: block.is_text_empty(),
                    kind: block.kind,
                    non_editable: block.is_non_editable_link(),
                    left: text_left,
                    prefix_left,
                    table_cells: Vec::new(),
                    table_col_widths: Vec::new(),
                    table_row_heights: Vec::new(),
                });
                y_cursor += est_total;
                prev_visible = Some((block.kind, block.level));
                continue;
            }
            // Shaping this block: decode its image now if needed.
            if block.kind == BlockKind::Image
                && media_texture.is_none()
                && let Some((texture, iw, ih)) = block
                    .attachment_id
                    .as_deref()
                    .and_then(|id| self.image_texture(id))
            {
                let decoded = Some((texture, iw, ih));
                let (t, w, h, o) = size_media(&decoded);
                media_texture = t;
                media_width = w;
                media_height = h;
                media_offset = o;
            }
            shaped_ids.insert(block.id.clone());
            let has_media_texture = media_texture.is_some();
            let buffer_base_top = y_cursor + media_offset;

            // Display spans: placeholder for the active empty block,
            // filename label for empty audio/video/file blocks,
            // otherwise the block's own segments (empty for dividers).
            let is_placeholder =
                block.is_text_empty() && is_active && block.kind != BlockKind::Divider;
            let placeholder_span;
            let label_span;
            let owned_spans: Vec<InlineSpan>;
            let (display_spans, default_color): (&[InlineSpan], Color) = if is_placeholder {
                let mut span = InlineSpan::new(placeholder_text(block.kind));
                span.color = Some(NamedColor::Gray);
                placeholder_span = span;
                (
                    std::slice::from_ref(&placeholder_span),
                    doc_faint_color_for(self.theme.light),
                )
            } else if matches!(
                block.kind,
                BlockKind::Audio | BlockKind::Video | BlockKind::File
            ) && block.content.is_empty()
            {
                let label = block
                    .attachment_id
                    .as_deref()
                    .and_then(|id| self.media_labels.get(id))
                    .cloned()
                    .unwrap_or_else(|| match block.kind {
                        BlockKind::Audio => "Audio".to_owned(),
                        BlockKind::Video => "Video".to_owned(),
                        _ => "File".to_owned(),
                    });
                label_span = InlineSpan::new(label);
                (
                    std::slice::from_ref(&label_span),
                    doc_color_for(self.theme.light),
                )
            } else if preview_mode {
                // View-only rendered preview; the stored source is
                // untouched and returns when the block activates.
                let plain = block.plain_text();
                let mut span = if block.kind == BlockKind::Math {
                    let mut s = InlineSpan::new(self.cached_math_preview(&block.id, &plain));
                    s.math = true;
                    s
                } else {
                    InlineSpan::new(self.cached_diagram_preview(&block.id, &plain))
                };
                if span.text.is_empty() {
                    span.text = plain;
                }
                owned_spans = vec![span];
                (&owned_spans, doc_color_for(self.theme.light))
            } else if !is_active
                && block.content.iter().any(|span| {
                    span.math
                        || span
                            .link
                            .as_ref()
                            .is_some_and(|h| self.broken_hrefs.contains(h))
                })
            {
                // Inactive blocks: typeset inline math and paint
                // broken internal links red. The active block keeps
                // source spans so caret offsets stay exact.
                let mut rendered_math: Vec<Option<String>> =
                    Vec::with_capacity(block.content.len());
                for span in &block.content {
                    rendered_math.push(if span.math {
                        Some(self.cached_math_preview(&block.id, &span.text))
                    } else {
                        None
                    });
                }
                owned_spans = block
                    .content
                    .iter()
                    .zip(rendered_math)
                    .map(|(span, rendered)| {
                        let mut s = span.clone();
                        if let Some(r) = rendered {
                            s.text = r;
                        }
                        if s.link
                            .as_ref()
                            .is_some_and(|h| self.broken_hrefs.contains(h))
                        {
                            s.color = Some(NamedColor::Red);
                        }
                        s
                    })
                    .collect();
                (&owned_spans, doc_color_for(self.theme.light))
            } else {
                (&block.content, doc_color_for(self.theme.light))
            };
            // Cosmic-text emits no layout run for the empty line after a
            // trailing '\n' (Shift+Enter at a block's end), so the block
            // would keep its old height and the caret would fall back to
            // the block origin until text is typed on the new line. A
            // sentinel trailing space forces that last line to exist;
            // real offsets are unaffected (the sentinel is past the end
            // of the block text and cursor clamping absorbs it).
            let mut sentinel_spans: Vec<InlineSpan>;
            let display_spans: &[InlineSpan] = if !is_placeholder
                && display_spans.last().is_some_and(|s| s.text.ends_with('\n'))
            {
                sentinel_spans = display_spans.to_vec();
                sentinel_spans.push(InlineSpan::new(" "));
                &sentinel_spans
            } else {
                display_spans
            };
            let signature = spans_signature(
                block.kind,
                display_spans,
                max_width,
                block.align,
                block.font.as_deref(),
                self.theme.light,
            );

            let buffer: Rc<Buffer> = match self.buffer_cache.get(&block.id) {
                Some(cached) if cached.signature == signature && cached.max_width == max_width => {
                    cached.buffer.clone()
                }
                _ => {
                    let mut buf = Buffer::new(&mut self.font_system, metrics);
                    buf.set_size(Some(max_width), None);
                    let default_attrs = attrs_for_span(
                        &InlineSpan::new(""),
                        block.kind,
                        default_color,
                        &self.editor_font,
                        &self.code_font,
                        self.theme.light,
                        block.font.as_deref(),
                    );
                    let highlighted;
                    let effective_spans: &[InlineSpan] = if block.kind == BlockKind::Code
                        && !is_placeholder
                    {
                        let plain: String = display_spans.iter().map(|s| s.text.as_str()).collect();
                        highlighted = highlight_code_spans(&plain, block.language.as_deref());
                        &highlighted
                    } else {
                        display_spans
                    };
                    buf.set_rich_text(
                        effective_spans.iter().map(|span| {
                            (
                                span.text.as_str(),
                                attrs_for_span(
                                    span,
                                    block.kind,
                                    default_color,
                                    &self.editor_font,
                                    &self.code_font,
                                    self.theme.light,
                                    block.font.as_deref(),
                                ),
                            )
                        }),
                        &default_attrs,
                        Shaping::Advanced,
                        Some(cosmic_align(block.align)),
                    );
                    buf.shape_until_scroll(&mut self.font_system, false);
                    let rc = Rc::new(buf);
                    self.buffer_cache.insert(
                        block.id.clone(),
                        CachedBuffer {
                            signature,
                            max_width,
                            buffer: rc.clone(),
                        },
                    );
                    rc
                }
            };

            if show_doc
                && !self.is_drag_hidden(cur_path)
                && let Some(prefix) = &prefix_text
            {
                let key = (
                    prefix.clone(),
                    metrics.font_size.to_bits(),
                    metrics.line_height.to_bits(),
                    self.theme.light,
                );
                let prefix_buffer: Rc<Buffer> = match self.prefix_cache.get(&key) {
                    Some(cached) => cached.clone(),
                    None => {
                        let mut buf = Buffer::new(&mut self.font_system, metrics);
                        buf.set_size(None, None);
                        buf.set_text(
                            prefix,
                            &Attrs::new()
                                .family(Family::Name(&self.ui_font))
                                .color(doc_color_for(self.theme.light)),
                            Shaping::Advanced,
                            None,
                        );
                        buf.shape_until_scroll(&mut self.font_system, false);
                        let rc = Rc::new(buf);
                        self.prefix_cache.insert(key, rc.clone());
                        rc
                    }
                };
                prefix_buffers.push((prefix_buffer, prefix_left, y_cursor + glide));
            }

            if show_doc
                && !self.is_drag_hidden(cur_path)
                && matches!(
                    block.kind,
                    BlockKind::Code | BlockKind::Math | BlockKind::Diagram
                )
            {
                // Rendered Math shows its equation number (and
                // label) instead of the bare "math" tag.
                let eq_label_owned;
                let lang_owned;
                let lang: &str = if preview_mode && block.kind == BlockKind::Math {
                    eq_label_owned = match (equation_numbers.get(&block.id), block.equation_label())
                    {
                        (Some(n), Some(label)) => format!("({n}) · {label}"),
                        (Some(n), None) => format!("({n})"),
                        _ => "math".to_owned(),
                    };
                    &eq_label_owned
                } else {
                    match &block.language {
                        Some(l) if !(block.kind == BlockKind::Math && l.starts_with("eq:")) => l,
                        _ => {
                            lang_owned = match block.kind {
                                BlockKind::Math => "math",
                                BlockKind::Diagram => "diagram",
                                _ => "code",
                            };
                            lang_owned
                        }
                    }
                };
                // Language label at the code panel's top-right.
                let key = (
                    format!("lang:{lang}"),
                    13.0f32.to_bits(),
                    18.0f32.to_bits(),
                    self.theme.light,
                );
                let label_buf: Rc<Buffer> = match self.prefix_cache.get(&key) {
                    Some(cached) => cached.clone(),
                    None => {
                        let mut buf = Buffer::new(&mut self.font_system, Metrics::new(13.0, 18.0));
                        buf.set_size(None, None);
                        buf.set_text(
                            lang,
                            &Attrs::new()
                                .family(Family::Name(&self.ui_font))
                                .color(self.theme.muted_color()),
                            Shaping::Advanced,
                            None,
                        );
                        buf.shape_until_scroll(&mut self.font_system, false);
                        let rc = Rc::new(buf);
                        self.prefix_cache.insert(key, rc.clone());
                        rc
                    }
                };
                let w = label_buf
                    .layout_runs()
                    .next()
                    .map(|run| run.line_w)
                    .unwrap_or(0.0);
                let x = base_x + column_width - w - 18.0;
                code_labels.push((label_buf, x, y_cursor + glide - 3.0));
            }

            if is_active {
                // Insert-flash: diff this block's text against the
                // previous frame's to highlight the changed range.
                let new_text: String = block
                    .content
                    .iter()
                    .map(|span| span.text.as_str())
                    .collect();
                if let Some((prev_path, prev_text)) = &self.prev_active_block
                    && *prev_path == cur_path
                    && *prev_text != new_text
                {
                    self.insert_flash = flash_range(prev_text, &new_text)
                        .map(|(a, b)| (cur_path, a, b, Instant::now()));
                }
                self.prev_active_block = Some((cur_path, new_text));
                let (cx, cy) = compute_cursor_pos(
                    &buffer,
                    cursor.byte_offset,
                    block.is_text_empty(),
                    self.caret_after,
                );
                caret_pos = (text_left + cx, buffer_base_top + glide + cy);
                caret_height = metrics.line_height;
                if block.kind == BlockKind::Divider {
                    // Centre the caret on the divider line itself.
                    caret_pos.1 =
                        buffer_base_top + glide + DIVIDER_HEIGHT / 2.0 - caret_height / 2.0;
                }
            }

            let buffer_height = buffer
                .layout_runs()
                .map(|run| run.line_height)
                .sum::<f32>()
                .max(metrics.line_height);
            let block_height = if block.kind == BlockKind::Divider {
                DIVIDER_HEIGHT
            } else if block.kind == BlockKind::Image
                || (block.kind == BlockKind::Video && has_media_texture)
            {
                media_offset + buffer_height
            } else if matches!(
                block.kind,
                BlockKind::Audio | BlockKind::Video | BlockKind::File
            ) {
                media_height.max(buffer_height)
            } else {
                buffer_height
            };

            laid_out.push(LaidOutBlock {
                path: cur_path,
                prefix_icon: None,
                width: column_width,
                track_left: base_x,
                buffer,
                base_top: y_cursor + glide,
                buffer_top: buffer_base_top + glide,
                height: block_height,
                line_height: metrics.line_height,
                media_height: media_offset,
                media_width,
                media_texture,
                attachment_id: block.attachment_id.clone(),
                is_empty: block.is_text_empty(),
                kind: block.kind,
                non_editable: block.is_non_editable_link(),
                left: text_left,
                prefix_left,
                table_cells: Vec::new(),
                table_col_widths: Vec::new(),
                table_row_heights: Vec::new(),
            });
            y_cursor += block_height;
            prev_visible = Some((block.kind, block.level));
            if block.kind == BlockKind::Toggle && block.collapsed {
                skip_below_level = Some(block.level);
            }
        }

        // Bound the shaped-buffer cache to this layout's shape
        // band; buffers for blocks scrolled far away are dropped
        // and re-shaped when they return. Child layouts merge
        // their ids into the shared cell instead of retaining
        // (which would evict the parent's earlier shapes).
        if ctx.path_prefix.is_none() {
            let mut all = shaped_ids;
            all.extend(shaped_cell.borrow().iter().cloned());
            self.buffer_cache.retain(|id, _| {
                all.contains(id.as_str())
                    || id
                        .split(':')
                        .next()
                        .is_some_and(|owner| all.contains(owner))
            });
        } else {
            shaped_cell.borrow_mut().extend(shaped_ids.iter().cloned());
        }
        if self.prefix_cache.len() > 1024 {
            self.prefix_cache.clear();
        }
        // Gaps are added before blocks, so `y_cursor` already ends
        // exactly at the last visible block's bottom.
        // Grouped-cursor caret: child layouts can't know the real
        // cursor, so resolve it here from the matched laid-out block.
        if let Some(real) = ctx.active_cursor
            && real.column.is_some()
            && let Some(lb) = laid_out.iter().find(|l| l.path == path_from_cursor(&real))
        {
            let (cx, cy) =
                compute_cursor_pos(&lb.buffer, real.byte_offset, lb.is_empty, self.caret_after);
            caret_pos = (lb.left + cx, lb.buffer_top + cy);
            caret_height = lb.line_height;
        }

        self.content_height = (y_cursor - ctx.surface_top).max(0.0) + MARGIN_TOP;
        // Caret reveal is animated app-side (scroll spring);
        // layout no longer snaps the offset here.
        let scroll = self.scroll_offset;

        // Remember this frame's layout (screen coordinates) for
        // hit-testing and visual-line navigation.
        if ctx.path_prefix.is_none() {
            self.frame_blocks = laid_out
                .iter()
                .filter(|block| block.kind != BlockKind::Columns)
                .map(|block| FrameBlock {
                    path: block.path,
                    width: block.width,
                    track_left: block.track_left,
                    top: block.base_top - scroll,
                    height: block.height,
                    line_height: block.line_height,
                    media_height: block.media_height,
                    prefix_left: block.prefix_left,
                    attachment_id: block.attachment_id.clone(),
                    is_empty: block.is_empty,
                    kind: block.kind,
                    non_editable: block.non_editable,
                    left: block.left,
                    buffer: block.buffer.clone(),
                    table_cells: block
                        .table_cells
                        .iter()
                        .map(|(r, c, x1, y1, x2, y2)| {
                            (*r, *c, *x1, *y1 - scroll, *x2, *y2 - scroll)
                        })
                        .collect(),
                })
                .collect();
            // Cache visual lines once per full frame (nav keys reuse them
            // instead of re-walking every buffer's runs per keypress).
            self.frame_lines.clear();
            for block in &self.frame_blocks {
                if block.kind == BlockKind::Table {
                    self.frame_lines.push(VisualLine {
                        path: block.path,
                        line_top: 0.0,
                        line_height: block.height,
                    });
                    continue;
                }
                for run in block.buffer.layout_runs() {
                    self.frame_lines.push(VisualLine {
                        path: block.path,
                        line_top: run.line_top,
                        line_height: run.line_height,
                    });
                }
            }
        }
        // Viewport band (with margin) for culling decorations and text
        // areas of off-screen blocks.
        let view_top = ctx.surface_top + scroll - 240.0;
        let view_bottom = ctx.surface_top + scroll + ctx.surface_height + 240.0;

        // Prefix icons for top-level entries come from the
        // parallel vec built during the loop (child entries were
        // assigned during Columns recursion).
        for lb in laid_out.iter_mut() {
            if lb.path.column.is_none() {
                lb.prefix_icon = prefix_icons.get(lb.path.top).copied().flatten();
            }
        }

        LayoutOutput {
            end_y: y_cursor,
            separators,
            group_rects,
            laid_out,
            prefix_buffers,
            table_buffers,
            code_labels,
            caret_pos,
            caret_height,
            prefix_icons,
            header: header_layout,
            scroll,
            view_top,
            view_bottom,
        }
    }

    /// Draws all overlay quads behind the text: toolbar, panel
    /// backgrounds, document decorations (code/callout backgrounds,
    /// selection, links), the database grid, and popup panels
    /// (switcher / slash menu).
    /// Layered soft drop shadow: concentric rects expanding over a
    /// tight spread with a constant per-layer alpha approximate a
    /// Gaussian falloff. Drawn behind the popup frost surface, so only
    /// the halo outside the panel shows.
    fn push_soft_shadow(
        shadow_quads: &mut Vec<QuadInstance>,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        alpha: f32,
    ) {
        const LAYERS: usize = 9;
        const SPREAD: f32 = 10.0;
        for i in (1..=LAYERS).rev() {
            let e = SPREAD * i as f32 / LAYERS as f32;
            shadow_quads.push(QuadInstance {
                pos: [x + 2.0 - e, y + 4.0 - e],
                size: [w + 2.0 * e, h + 2.0 * e],
                color: [0.0, 0.0, 0.0, 0.045 * alpha],
            });
        }
    }

    /// Hover trash affordance at a row's right edge: fades with the
    /// same hover spring as the chevron crossfade (so it animates back
    /// out when the pointer leaves) and returns its hit rect.
    fn push_row_trash(
        renderer: &mut Renderer,
        row: &SidebarRowView,
        row_y: f32,
        right_edge: f32,
        media_instances: &mut Vec<MediaQuad>,
        media_draws: &mut Vec<(String, usize)>,
    ) -> Option<(f32, f32, f32, f32)> {
        if !row.deletable {
            return None;
        }
        let size = 16.0;
        let x = right_edge - 10.0 - size;
        if x < 0.0 {
            return None;
        }
        let y = row_y + 5.0;
        // The hover spring drives the reveal AND the closing
        // animation: after the pointer leaves, hover_p keeps decaying
        // (the spring is retained until settled) so the trash fades
        // out smoothly instead of popping away.
        if row.hover_p > 0.001 {
            let tint = renderer.theme.danger_icon.clone();
            renderer.push_icon(
                "trash-2",
                &tint,
                x,
                y,
                size,
                row.alpha * row.hover_p.clamp(0.0, 1.0),
                media_instances,
                media_draws,
            );
        }
        // Only clickable while the pointer is actually on the row.
        if row.hovered {
            Some((x - 2.0, y - 2.0, size + 4.0, size + 4.0))
        } else {
            None
        }
    }

    /// Crisp 1px border defining a popup window edge.
    /// Creates one UI-font text buffer, shapes it, pushes its spec,
    /// and returns its measured width (for right-aligned values the
    /// caller measures first via a 0-width probe spec... see the
    /// shortcut call sites which keep their measure-then-push code).
    #[allow(clippy::too_many_arguments)]
    fn push_overlay_text(
        &mut self,
        specs: &mut Vec<(Rc<Buffer>, f32, f32, TextBounds, Color)>,
        text: &str,
        x: f32,
        y: f32,
        bounds: TextBounds,
        rgb: (u8, u8, u8),
        spec_rgb: (u8, u8, u8),
        alpha: f32,
        font_size: f32,
        line_height: f32,
        width: f32,
    ) -> f32 {
        let mut buf = Buffer::new(&mut self.font_system, Metrics::new(font_size, line_height));
        buf.set_size(Some(width), None);
        // Always regular weight: selected popup items are
        // emphasized by the selection background and brighter
        // text color only, never by bold.
        let attrs = Attrs::new()
            .family(Family::Name(&self.ui_font))
            .color(faded(self.theme.popup_text(rgb), alpha));
        buf.set_text(text, &attrs, Shaping::Advanced, None);
        buf.shape_until_scroll(&mut self.font_system, false);
        let w = buf
            .layout_runs()
            .next()
            .map(|run| run.line_w)
            .unwrap_or(0.0);
        // No vertical nudge: callers place the spec so the line box
        // is centered in its row (e.g. 15/20 metrics at row+4 in a
        // 28px row), which pixel-measures at the row center. A
        // blanket +2px here (plus 16/24 metrics) seated glyphs
        // ~4px below center in the block menu vs the search rows.
        specs.push((
            Rc::new(buf),
            x,
            y,
            bounds,
            faded(self.theme.popup_text(spec_rgb), alpha),
        ));
        w
    }

    /// Like `push_overlay_text`, but bold (for rich hover-card titles).
    #[allow(clippy::too_many_arguments)]
    fn push_overlay_bold_text(
        &mut self,
        specs: &mut Vec<(Rc<Buffer>, f32, f32, TextBounds, Color)>,
        text: &str,
        x: f32,
        y: f32,
        bounds: TextBounds,
        rgb: (u8, u8, u8),
        alpha: f32,
        font_size: f32,
        line_height: f32,
        width: f32,
    ) {
        let mut buf = Buffer::new(&mut self.font_system, Metrics::new(font_size, line_height));
        buf.set_size(Some(width), None);
        let color = faded(self.theme.popup_text(rgb), alpha);
        let attrs = Attrs::new()
            .family(Family::Name(&self.ui_font))
            .weight(Weight::BOLD)
            .color(color);
        buf.set_text(text, &attrs, Shaping::Advanced, None);
        buf.shape_until_scroll(&mut self.font_system, false);
        specs.push((Rc::new(buf), x, y, bounds, color));
    }

    /// Shared popup-window chrome: soft shadow + frosted-glass
    /// surface + crisp border, all scaled by the popup fade alpha.
    #[allow(clippy::too_many_arguments)]
    fn push_popup_panel(
        &mut self,
        shadow_quads: &mut Vec<QuadInstance>,
        overlay_quads: &mut Vec<QuadInstance>,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        alpha: f32,
    ) {
        Self::push_soft_shadow(shadow_quads, x, y, w, h, alpha);
        self.pending_overlay_frost.push(QuadInstance {
            pos: [x, y],
            size: [w, h],
            color: self.theme.raised4(alpha),
        });
        Self::push_panel_border(overlay_quads, x, y, w, h, alpha, &self.theme);
    }

    /// Panel header row: switcher icon buttons (icon + fading
    /// hover wash only, no selected background) over a bottom
    /// border line. Buttons are panel-relative in the view;
    /// `panel_x` is the panel's screen left edge.
    #[allow(clippy::too_many_arguments)]
    fn draw_panel_header(
        &mut self,
        quads: &mut Vec<QuadInstance>,
        media_instances: &mut Vec<MediaQuad>,
        media_draws: &mut Vec<(String, usize)>,
        side: PanelSide,
        panel_x: f32,
        width: f32,
        buttons: &[PanelHeaderButton],
        show_border: bool,
        x_offset: f32,
    ) {
        for btn in buttons {
            let hx = panel_x + btn.x + x_offset;
            self.last_panel_header_hits
                .push((side, btn.id, hx, btn.y, btn.w, btn.h));
            if btn.hover > 0.001 {
                quads.push(QuadInstance {
                    pos: [hx, btn.y],
                    size: [btn.w, btn.h],
                    color: self.theme.raised4(btn.hover),
                });
            }
            self.push_icon(
                header_button_icon(btn.id),
                &self.theme.icon.clone(),
                hx + (btn.w - 18.0) / 2.0,
                btn.y + (btn.h - 18.0) / 2.0,
                18.0,
                1.0,
                media_instances,
                media_draws,
            );
        }
        if show_border {
            quads.push(QuadInstance {
                pos: [panel_x, TOOLBAR_H + PANEL_HEADER_H],
                size: [width, 1.0],
                color: self.theme.border4(1.0),
            });
        }
    }

    /// Screen rectangle of a full-width, single-line database button
    /// row (spans the whole text track, at normal line height).
    fn database_row_rect(&self, block: &LaidOutBlock, top_screen: f32) -> (f32, f32, f32, f32) {
        (block.track_left, top_screen, block.width, block.height)
    }

    /// Flat tinted row background with a subtle hover highlight.
    fn push_database_row(
        &self,
        quads: &mut Vec<QuadInstance>,
        rect: (f32, f32, f32, f32),
        hovered: bool,
    ) {
        let (x, y, w, h) = rect;
        quads.push(QuadInstance {
            pos: [x, y],
            size: [w, h],
            color: self.editor_palette.db_row,
        });
        if hovered {
            quads.push(QuadInstance {
                pos: [x, y],
                size: [w, h],
                color: self.editor_palette.flash4(0.10),
            });
        }
    }

    /// Draws a filled rounded rectangle using horizontal scanline bands
    /// for smooth small-radius pills, buttons, and badges.
    fn push_rounded_rect(
        quads: &mut Vec<QuadInstance>,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        color: [f32; 4],
    ) {
        if w <= 0.0 || h <= 0.0 || color[3] <= 0.001 {
            return;
        }
        let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
        if r < 0.5 {
            quads.push(QuadInstance {
                pos: [x, y],
                size: [w, h],
                color,
            });
            return;
        }
        let steps = r.ceil() as i32;
        if h > 2.0 * r {
            quads.push(QuadInstance {
                pos: [x, y + r],
                size: [w, h - 2.0 * r],
                color,
            });
        }
        for i in 0..steps {
            let sy = i as f32;
            let dy = r - (sy + 0.5);
            let inset = (r - (r * r - dy * dy).max(0.0).sqrt()).max(0.0);
            let band_h = 1.0_f32.min(r - sy);
            if band_h <= 0.0 {
                continue;
            }
            quads.push(QuadInstance {
                pos: [x + inset, y + sy],
                size: [(w - 2.0 * inset).max(0.0), band_h],
                color,
            });
            quads.push(QuadInstance {
                pos: [x + inset, y + h - sy - band_h],
                size: [(w - 2.0 * inset).max(0.0), band_h],
                color,
            });
        }
    }

    fn push_panel_border(
        quads: &mut Vec<QuadInstance>,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        alpha: f32,
        theme: &Theme,
    ) {
        let border = theme.border4(0.9 * alpha);
        for (pos, size) in [
            ([x, y], [w, 1.0]),
            ([x, y + h - 1.0], [w, 1.0]),
            ([x, y], [1.0, h]),
            ([x + w - 1.0, y], [1.0, h]),
        ] {
            quads.push(QuadInstance {
                pos,
                size,
                color: border,
            });
        }
    }

    /// Shapes one home-screen text run and returns its buffer and width.
    #[allow(clippy::too_many_arguments)]
    fn shape_home_text(
        font_system: &mut FontSystem,
        text: &str,
        size: f32,
        line_h: f32,
        family: &str,
        weight: Weight,
        color: Color,
        max_width: Option<f32>,
    ) -> (Rc<Buffer>, f32) {
        let mut buf = Buffer::new(font_system, Metrics::new(size, line_h));
        buf.set_size(max_width, None);
        buf.set_text(
            text,
            &Attrs::new()
                .family(Family::Name(family))
                .weight(weight)
                .color(color),
            Shaping::Advanced,
            None,
        );
        buf.shape_until_scroll(font_system, false);
        let width = buf
            .layout_runs()
            .next()
            .map(|run| run.line_w)
            .unwrap_or(0.0);
        (Rc::new(buf), width)
    }

    /// Renders the home screen (logo mark + wordmark, quick actions,
    /// favorites and recent documents) into the center pane and
    /// records its click targets. Returns the pane rect.
    #[allow(clippy::too_many_arguments)]
    fn draw_home(
        &mut self,
        hv: &HomeView,
        (px, py, pw, ph): (f32, f32, f32, f32),
        quads: &mut Vec<QuadInstance>,
        media_instances: &mut Vec<MediaQuad>,
        media_draws: &mut Vec<(String, usize)>,
        text_specs: &mut Vec<(Rc<Buffer>, f32, f32, TextBounds, Color)>,
    ) -> Option<(f32, f32, f32, f32)> {
        self.last_home_hits.clear();
        let col_w = 720.0f32.min((pw - 2.0 * MARGIN_LEFT).max(100.0));
        let base_x = px + ((pw - col_w) / 2.0).max(MARGIN_LEFT);
        let top = py + 56.0;
        let page_bounds = TextBounds {
            left: px as i32,
            top: py as i32,
            right: (px + pw) as i32,
            bottom: (py + ph) as i32,
        };
        let bright = self.theme.text_bright;
        let normal = self.theme.text;
        let muted = self.theme.muted_color();
        let faint = Color::rgb(
            self.theme.text_faint.0,
            self.theme.text_faint.1,
            self.theme.text_faint.2,
        );
        let accent_text = Color::rgb(
            self.theme.accent_rgb.0,
            self.theme.accent_rgb.1,
            self.theme.accent_rgb.2,
        );
        let ui_font = self.ui_font.clone();
        let icon_color = self.theme.icon.clone();
        let mut draw = |buf: Rc<Buffer>, x: f32, y: f32, color: Color| {
            text_specs.push((buf, x, y, page_bounds, color));
        };

        // Logo: geometric "t" mark + serif wordmark, centered as a group.
        let mark = 46.0f32;
        let (word_buf, word_w) = Self::shape_home_text(
            &mut self.font_system,
            "templnote",
            38.0,
            48.0,
            "Charter",
            Weight::BOLD,
            Color::rgb(bright.0, bright.1, bright.2),
            None,
        );
        let logo_x = px + ((pw - (mark + 14.0 + word_w)) / 2.0).max(MARGIN_LEFT);
        quads.push(QuadInstance {
            pos: [logo_x, top],
            size: [mark, mark],
            color: self.theme.accent4(0.95),
        });
        let glyph = if self.theme.light {
            [1.0, 1.0, 1.0, 0.95]
        } else {
            [0.06, 0.09, 0.14, 0.92]
        };
        for (gx, gy, gw, gh) in [
            (10.0, 13.0, 26.0, 5.0),
            (20.5, 13.0, 5.0, 24.0),
            (16.0, 32.0, 14.0, 5.0),
        ] {
            quads.push(QuadInstance {
                pos: [logo_x + gx, top + gy],
                size: [gw, gh],
                color: glyph,
            });
        }
        draw(
            word_buf,
            logo_x + mark + 14.0,
            top + 1.0,
            Color::rgb(bright.0, bright.1, bright.2),
        );

        // Quick actions: New document.
        let btn_y = top + mark + 34.0;
        let btn_h = 36.0;
        let mut bx = base_x;
        for (idx, (hit, label, icon, width, primary)) in
            [(HomeHit::New, "New document", "plus", 156.0, true)]
                .into_iter()
                .enumerate()
        {
            let hp = hv.hover_p.get(idx).copied().unwrap_or(0.0).clamp(0.0, 1.0);
            quads.push(QuadInstance {
                pos: [bx, btn_y],
                size: [width, btn_h],
                color: if primary {
                    self.theme.accent4(0.88 + 0.12 * hp)
                } else {
                    self.theme.raised4(0.75 + 0.25 * hp)
                },
            });
            if !primary {
                quads.push(QuadInstance {
                    pos: [bx, btn_y],
                    size: [width, 1.0],
                    color: self.theme.border4(1.0),
                });
            }
            self.push_icon(
                icon,
                if primary { "#FFFFFF" } else { &icon_color },
                bx + 12.0,
                btn_y + (btn_h - 16.0) / 2.0,
                16.0,
                1.0,
                media_instances,
                media_draws,
            );
            let text_color = if primary {
                Color::rgb(255, 255, 255)
            } else {
                Color::rgb(bright.0, bright.1, bright.2)
            };
            let (label_buf, _) = Self::shape_home_text(
                &mut self.font_system,
                label,
                14.0,
                20.0,
                &ui_font,
                Weight::MEDIUM,
                text_color,
                Some(width - 44.0),
            );
            draw(label_buf, bx + 36.0, btn_y + 8.0, text_color);
            self.last_home_hits.push((bx, btn_y, width, btn_h, hit));
            bx += width + 10.0;
        }

        // Favorites and recent documents.
        let mut y = btn_y + btn_h + 34.0;
        let row_pitch = 40.0f32;
        let row_h = 36.0f32;
        let doc_limit = py + ph - 16.0;
        let entries: Vec<(&HomeDocView, usize)> = hv
            .favorites
            .iter()
            .enumerate()
            .map(|(i, e)| (e, i))
            .chain(
                hv.recents
                    .iter()
                    .enumerate()
                    .map(|(i, e)| (e, hv.favorites.len() + i)),
            )
            .collect();
        let mut current_section = None;
        for (i, (entry, flat_idx)) in entries.iter().enumerate() {
            let section = if i < hv.favorites.len() { 0 } else { 1 };
            if current_section != Some(section) {
                current_section = Some(section);
                let heading = if section == 0 {
                    "Favorites"
                } else {
                    "Recent documents"
                };
                let (heading_buf, _) = Self::shape_home_text(
                    &mut self.font_system,
                    heading,
                    12.0,
                    18.0,
                    &ui_font,
                    Weight::BOLD,
                    faint,
                    None,
                );
                draw(heading_buf, base_x + 2.0, y, faint);
                y += 24.0;
            }
            if y + row_h > doc_limit {
                break;
            }
            let selected = *flat_idx == hv.selected;
            let hp = hv
                .hover_p
                .get(1 + *flat_idx)
                .copied()
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            if selected {
                quads.push(QuadInstance {
                    pos: [base_x, y],
                    size: [col_w, row_h],
                    color: self.theme.sel_color(0.95),
                });
            }
            if hp > 0.001 {
                quads.push(QuadInstance {
                    pos: [base_x, y],
                    size: [col_w, row_h],
                    color: self.theme.hover_color(hp),
                });
            }
            let row_rgb = if selected || hp > 0.5 { bright } else { normal };
            let row_color = Color::rgb(row_rgb.0, row_rgb.1, row_rgb.2);
            self.push_icon(
                "file-text",
                &icon_color,
                base_x + 10.0,
                y + (row_h - 16.0) / 2.0,
                16.0,
                if selected || hp > 0.5 { 1.0 } else { 0.75 },
                media_instances,
                media_draws,
            );
            let title = if entry.title.trim().is_empty() {
                "Untitled"
            } else {
                &entry.title
            };
            let (title_buf, title_w) = Self::shape_home_text(
                &mut self.font_system,
                title,
                15.0,
                20.0,
                &ui_font,
                Weight::MEDIUM,
                row_color,
                Some(col_w - 190.0),
            );
            draw(title_buf, base_x + 36.0, y + 7.0, row_color);
            if entry.favorite && title_w < col_w - 190.0 {
                let (star_buf, _) = Self::shape_home_text(
                    &mut self.font_system,
                    "\u{2605}",
                    13.0,
                    20.0,
                    &ui_font,
                    Weight::NORMAL,
                    accent_text,
                    None,
                );
                draw(star_buf, base_x + 44.0 + title_w, y + 7.0, accent_text);
            }
            if !entry.context.is_empty() {
                let (ctx_buf, ctx_w) = Self::shape_home_text(
                    &mut self.font_system,
                    &entry.context,
                    13.0,
                    18.0,
                    &ui_font,
                    Weight::NORMAL,
                    muted,
                    Some(col_w - 210.0),
                );
                draw(ctx_buf, base_x + col_w - 14.0 - ctx_w, y + 8.0, muted);
            }
            self.last_home_hits
                .push((base_x, y, col_w, row_pitch, HomeHit::Doc(*flat_idx)));
            y += row_pitch;
            if section == 0 && i + 1 == hv.favorites.len() {
                y += 12.0;
            }
        }
        if entries.is_empty() && y + 60.0 <= doc_limit {
            let (empty_buf, _) = Self::shape_home_text(
                &mut self.font_system,
                "No documents yet",
                16.0,
                24.0,
                &ui_font,
                Weight::MEDIUM,
                Color::rgb(normal.0, normal.1, normal.2),
                None,
            );
            draw(
                empty_buf,
                base_x + 2.0,
                y + 4.0,
                Color::rgb(normal.0, normal.1, normal.2),
            );
            let (hint_buf, _) = Self::shape_home_text(
                &mut self.font_system,
                "Create a new document to get started.",
                13.0,
                20.0,
                &ui_font,
                Weight::NORMAL,
                faint,
                None,
            );
            draw(hint_buf, base_x + 2.0, y + 30.0, faint);
        }
        Some((px, py, pw, ph))
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_frame_quads(
        &mut self,
        doc: &Document,
        show_doc_selection: bool,
        laid_out: &[LaidOutBlock],
        sidebar: &SidebarView,
        right: &RightPanelView,
        switcher: Option<&SwitcherView>,
        toolbar: &ToolbarView,
        slash: Option<&SlashView>,
        link_popup: Option<&LinkPopupView>,
        link_preview: Option<&LinkPreviewView>,
        database: Option<&DatabaseView>,
        settings: Option<&SettingsView>,
        home: Option<&HomeView>,
        emoji: Option<&EmojiView>,
        block_menu: Option<&BlockMenuView>,
        _prefix_icons: &[Option<&'static str>],
        table_focus: Option<&TableFocusView>,
        base_x: f32,
        column_width: f32,
        content_top: f32,
        db_top_y: f32,
        scroll: f32,
        view_top: f32,
        view_bottom: f32,
        quads: &mut Vec<QuadInstance>,
        media_instances: &mut Vec<MediaQuad>,
        media_draws: &mut Vec<(String, usize)>,
        overlay_quads: &mut Vec<QuadInstance>,
        overlay_media_instances: &mut Vec<MediaQuad>,
        overlay_media_draws: &mut Vec<(String, usize)>,
        shadow_quads: &mut Vec<QuadInstance>,
        ruled_lines: bool,
        line_numbers: bool,
        mouse_pos: (f32, f32),
        text_specs: &mut Vec<(Rc<Buffer>, f32, f32, TextBounds, Color)>,
    ) -> PopupRects {
        self.pending_frost.clear();
        self.pending_rounded_frost.clear();
        self.pending_card_quads.clear();
        self.pending_card_borders.clear();
        self.pending_bar_frost.clear();
        self.pending_bar_rounded_frost.clear();
        self.pending_overlay_frost.clear();
        let panel_bottom = if home.is_none() && settings.is_none() {
            self.logical_height() - STATUS_H
        } else {
            self.logical_height() - CARD_GAP
        };
        let panel_h = (panel_bottom - TOOLBAR_H).max(0.0);
        // Full-window main background shown inside all gaps between floating cards.
        if self.backdrop_on() {
            self.pending_frost.push(QuadInstance {
                pos: [0.0, 0.0],
                size: [self.logical_width(), self.logical_height()],
                color: [1.0, 1.0, 1.0, 1.0],
            });
        }
        self.last_sidebar_trash_hits.clear();
        self.last_right_trash_hits.clear();
        self.last_gutter_hits.clear();
        self.last_debug_labels.clear();
        self.last_block_menu_panels = (None, None);
        self.last_blur_slider = None;
        self.last_toggle_hits.clear();
        let show_doc = database.is_none() && settings.is_none() && home.is_none();
        // Top toolbar (full width, above the panels). Its
        // background draws ON TOP of doc content (frost bars
        // in the overlay pass; the flat bar is deferred to
        // the divider block at the end) so scrolling text
        // hides behind the bar instead of painting over it.
        // Raised button highlights and icons ride the overlay
        // pass for the same reason.
        // The bar frosts over blurred scene content in every
        // preset (sampled in the overlay pass), so it is queued
        // unconditionally; the flat-toolbar path is gone.
        let toolbar_y = CARD_GAP;
        let toolbar_h = (TOOLBAR_H - 2.0 * CARD_GAP).max(0.0);
        self.pending_bar_rounded_frost.push(RoundedQuadInstance {
            pos: [CARD_GAP, toolbar_y],
            size: [(self.logical_width() - 2.0 * CARD_GAP).max(0.0), toolbar_h],
            color: self.theme.panel_dark4(1.0),
            border_color: self.theme.border4(1.0),
            radius: CARD_RADIUS,
            border_width: CARD_BORDER_W,
            _pad: [0.0, 0.0],
        });
        let toolbar_btn_y = toolbar_y + 4.0;
        let toolbar_btn_h = (toolbar_h - 8.0).max(0.0);
        self.last_toolbar_hits.clear();
        self.last_window_control_hits.clear();
        self.last_panel_header_hits.clear();
        for (action, bx, bw, _) in toolbar_buttons(self.logical_width()) {
            if (home.is_some() || settings.is_some())
                && !matches!(
                    action,
                    ToolbarAction::Home | ToolbarAction::Editor | ToolbarAction::Settings
                )
            {
                continue;
            }
            self.last_toolbar_hits
                .push((bx, toolbar_btn_y, bw, toolbar_btn_h, action));
            let (icon, enabled) = match action {
                ToolbarAction::ToggleLeft => ("panel-left", true),
                ToolbarAction::ToggleRight => ("panel-right", true),
                ToolbarAction::Back => ("chevron-left", toolbar.can_back),
                ToolbarAction::Forward => ("chevron-right", toolbar.can_forward),
                ToolbarAction::Home => ("home", true),
                ToolbarAction::Editor => ("file-text", true),
                ToolbarAction::Settings => ("settings", true),
                ToolbarAction::Search => ("search", true),
            };
            // No persistent active-selected background: buttons
            // show only their icon plus the fading hover wash.
            let hover_a = if enabled {
                toolbar
                    .hover
                    .iter()
                    .find(|(a, _)| *a == action)
                    .map(|(_, v)| *v)
                    .unwrap_or(0.0)
            } else {
                0.0
            };
            if hover_a > 0.001 {
                overlay_quads.push(QuadInstance {
                    pos: [bx, toolbar_btn_y],
                    size: [bw, toolbar_btn_h],
                    color: self.theme.raised4(hover_a),
                });
            }
            let color: String = if enabled {
                self.theme.icon.clone()
            } else {
                self.theme.icon_disabled.clone()
            };
            self.push_icon(
                icon,
                &color,
                bx + (bw - 18.0) / 2.0,
                toolbar_y + (toolbar_h - 18.0) / 2.0,
                18.0,
                1.0,
                overlay_media_instances,
                overlay_media_draws,
            );
        }
        for (control, bx, icon) in [
            (
                WindowControl::Minimize,
                self.logical_width() - 120.0,
                "minus",
            ),
            (
                WindowControl::Maximize,
                self.logical_width() - 80.0,
                "maximize",
            ),
            (WindowControl::Close, self.logical_width() - 40.0, "x"),
        ] {
            self.last_window_control_hits
                .push((bx, toolbar_y, 40.0, toolbar_h, control));
            self.push_icon(
                icon,
                &self.theme.icon.clone(),
                bx + 12.0,
                toolbar_y + (toolbar_h - 16.0) / 2.0,
                16.0,
                1.0,
                overlay_media_instances,
                overlay_media_draws,
            );
        }
        // Left panel background + selected row + divider.
        if sidebar.open {
            let left_w = (sidebar.width - CARD_GAP).max(0.0);
            if self.backdrop_on() {
                self.pending_rounded_frost.push(RoundedQuadInstance {
                    pos: [CARD_GAP, TOOLBAR_H],
                    size: [left_w, panel_h],
                    color: self.theme.panel4(1.0),
                    border_color: self.theme.border4(1.0),
                    radius: CARD_RADIUS,
                    border_width: CARD_BORDER_W,
                    _pad: [0.0, 0.0],
                });
            } else {
                self.pending_card_quads.push(RoundedQuadInstance {
                    pos: [CARD_GAP, TOOLBAR_H],
                    size: [left_w, panel_h],
                    color: self.theme.panel4(1.0),
                    border_color: [0.0; 4],
                    radius: CARD_RADIUS,
                    border_width: 0.0,
                    _pad: [0.0, 0.0],
                });
            }
            self.pending_card_borders.push(RoundedQuadInstance {
                pos: [CARD_GAP, TOOLBAR_H],
                size: [left_w, panel_h],
                color: [0.0; 4],
                border_color: self.theme.border4(1.0),
                radius: CARD_RADIUS,
                border_width: CARD_BORDER_W,
                _pad: [0.0, 0.0],
            });
            // Left icons ride the panel's moving (right) edge
            // during slide animations: offset by the width delta
            // from steady state, mirroring the right panel whose
            // panel_x already moves with its width. Zero when open.
            let slide_offset = sidebar.width - sidebar.target_width;
            self.draw_panel_header(
                quads,
                media_instances,
                media_draws,
                PanelSide::Left,
                CARD_GAP,
                left_w,
                &sidebar.header,
                true,
                slide_offset,
            );
            // Explorer create actions: compact borderless row
            // below the header border, above the tree items.
            self.draw_panel_header(
                quads,
                media_instances,
                media_draws,
                PanelSide::Left,
                CARD_GAP,
                left_w,
                &sidebar.actions,
                false,
                slide_offset,
            );
            for row in &sidebar.rows {
                let row_y = row.y + row.y_offset;
                if self.tree_drop_node.as_deref() == Some(row.node_id.as_str()) {
                    quads.push(QuadInstance {
                        pos: [CARD_GAP, row_y],
                        size: [left_w, SIDEBAR_ROW_H],
                        color: self.theme.sel_soft4(row.alpha),
                    });
                }
                if row.selected {
                    quads.push(QuadInstance {
                        pos: [CARD_GAP, sidebar.selected_y.unwrap_or(row_y)],
                        size: [left_w, SIDEBAR_ROW_H],
                        color: if sidebar.focused {
                            self.theme.sel_soft4(row.alpha)
                        } else {
                            self.theme.sel_soft_dim4(row.alpha)
                        },
                    });
                } else if row.hover_p > 0.001 {
                    quads.push(QuadInstance {
                        pos: [CARD_GAP, row_y],
                        size: [left_w, SIDEBAR_ROW_H],
                        color: self.theme.hover_color(row.alpha * row.hover_p),
                    });
                }
                let color: String = if row.selected || row.hover_p > 0.5 {
                    self.theme.icon_selected.clone()
                } else {
                    self.theme.icon.clone()
                };
                let x = CARD_GAP + slide_offset + 10.0 + row.depth as f32 * 16.0;
                // Kind icon normally; hovering an expandable row
                // crossfades it into the expand/collapse chevron.
                // Clipped to the (possibly animating) panel width so
                // icons reveal/hide progressively with the panel
                // instead of floating over the document or popping.
                if let Some(hit) = Self::push_row_trash(
                    self,
                    row,
                    row_y,
                    sidebar.width,
                    media_instances,
                    media_draws,
                ) {
                    self.last_sidebar_trash_hits.push((
                        hit.0,
                        hit.1,
                        hit.2,
                        hit.3,
                        row.node_id.clone(),
                    ));
                }
                if x + 16.0 <= sidebar.width {
                    if row.hover_p > 0.001 && row.chevron_down.is_some() {
                        if let Some(icon) = row.icon {
                            self.push_icon(
                                icon,
                                &color,
                                x,
                                row_y + 5.0,
                                16.0,
                                row.alpha * (1.0 - row.hover_p),
                                media_instances,
                                media_draws,
                            );
                        }
                        // Chevron flips two-way: crossfade right ->
                        // down (and back) with chevron_p.
                        let cp = row.chevron_p.clamp(0.0, 1.0);
                        if cp < 0.999 {
                            self.push_icon(
                                "chevron-right",
                                &color,
                                x,
                                row_y + 5.0,
                                16.0,
                                row.alpha * row.hover_p * (1.0 - cp),
                                media_instances,
                                media_draws,
                            );
                        }
                        if cp > 0.001 {
                            self.push_icon(
                                "chevron-down",
                                &color,
                                x,
                                row_y + 5.0,
                                16.0,
                                row.alpha * row.hover_p * cp,
                                media_instances,
                                media_draws,
                            );
                        }
                    } else if let Some(icon) = row.icon {
                        self.push_icon(
                            icon,
                            &color,
                            x,
                            row_y + 5.0,
                            16.0,
                            row.alpha,
                            media_instances,
                            media_draws,
                        );
                    }
                }
            }
        }
        // Right panel background + selected row + divider.
        if right.open {
            let panel_x = self.logical_width() - right.width;
            let right_w = (right.width - CARD_GAP).max(0.0);
            if self.backdrop_on() {
                self.pending_rounded_frost.push(RoundedQuadInstance {
                    pos: [panel_x, TOOLBAR_H],
                    size: [right_w, panel_h],
                    color: self.theme.panel4(1.0),
                    border_color: self.theme.border4(1.0),
                    radius: CARD_RADIUS,
                    border_width: CARD_BORDER_W,
                    _pad: [0.0, 0.0],
                });
            } else {
                self.pending_card_quads.push(RoundedQuadInstance {
                    pos: [panel_x, TOOLBAR_H],
                    size: [right_w, panel_h],
                    color: self.theme.panel4(1.0),
                    border_color: [0.0; 4],
                    radius: CARD_RADIUS,
                    border_width: 0.0,
                    _pad: [0.0, 0.0],
                });
            }
            self.pending_card_borders.push(RoundedQuadInstance {
                pos: [panel_x, TOOLBAR_H],
                size: [right_w, panel_h],
                color: [0.0; 4],
                border_color: self.theme.border4(1.0),
                radius: CARD_RADIUS,
                border_width: CARD_BORDER_W,
                _pad: [0.0, 0.0],
            });
            self.draw_panel_header(
                quads,
                media_instances,
                media_draws,
                PanelSide::Right,
                panel_x,
                right_w,
                &right.header,
                true,
                0.0,
            );
            for row in &right.rows {
                let row_y = row.y + row.y_offset;
                if row.selected {
                    quads.push(QuadInstance {
                        pos: [panel_x, right.selected_y.unwrap_or(row_y)],
                        size: [right_w, SIDEBAR_ROW_H],
                        color: if right.focused {
                            self.theme.sel_soft4(row.alpha)
                        } else {
                            self.theme.sel_soft_dim4(row.alpha)
                        },
                    });
                } else if row.hover_p > 0.001 {
                    quads.push(QuadInstance {
                        pos: [panel_x, row_y],
                        size: [right_w, SIDEBAR_ROW_H],
                        color: self.theme.hover_color(row.alpha * row.hover_p),
                    });
                }
                let color: String = if row.selected || row.hover_p > 0.5 {
                    self.theme.icon_selected.clone()
                } else {
                    self.theme.icon.clone()
                };
                let x = panel_x + 10.0 + row.depth as f32 * 16.0;
                // Same panel-width clip as the left panel: icons
                // must not draw past the (possibly animating)
                // right panel edge onto the document.
                if x - panel_x + 16.0 <= right.width
                    && row.hover_p > 0.001
                    && row.chevron_down.is_some()
                {
                    if let Some(icon) = row.icon {
                        self.push_icon(
                            icon,
                            &color,
                            x,
                            row_y + 5.0,
                            16.0,
                            row.alpha * (1.0 - row.hover_p),
                            media_instances,
                            media_draws,
                        );
                    }
                    let cp = row.chevron_p.clamp(0.0, 1.0);
                    if cp < 0.999 {
                        self.push_icon(
                            "chevron-right",
                            &color,
                            x,
                            row_y + 5.0,
                            16.0,
                            row.alpha * row.hover_p * (1.0 - cp),
                            media_instances,
                            media_draws,
                        );
                    }
                    if cp > 0.001 {
                        self.push_icon(
                            "chevron-down",
                            &color,
                            x,
                            row_y + 5.0,
                            16.0,
                            row.alpha * row.hover_p * cp,
                            media_instances,
                            media_draws,
                        );
                    }
                } else if x - panel_x + 16.0 <= right.width
                    && let Some(icon) = row.icon
                {
                    self.push_icon(
                        icon,
                        &color,
                        x,
                        row_y + 5.0,
                        16.0,
                        row.alpha,
                        media_instances,
                        media_draws,
                    );
                }
                if let Some(hit) = Self::push_row_trash(
                    self,
                    row,
                    row_y,
                    self.logical_width(),
                    media_instances,
                    media_draws,
                ) {
                    self.last_right_trash_hits.push((
                        hit.0,
                        hit.1,
                        hit.2,
                        hit.3,
                        row.node_id.clone(),
                    ));
                }
            }
        }
        if home.is_none() && settings.is_none() {
            // Each editor split pane floats as its own rounded card with 8px gaps
            // and a crisp 1px border over the main background.
            let panes_to_draw: Vec<(f32, f32, f32, f32)> = if !self.pane_rects.is_empty() {
                self.pane_rects
                    .iter()
                    .map(|(_, x, y, w, h)| (*x, *y, *w, *h))
                    .collect()
            } else {
                let center_x = if sidebar.open {
                    sidebar.width + CARD_GAP
                } else {
                    CARD_GAP
                };
                let center_right = self.logical_width()
                    - if right.open {
                        right.width + CARD_GAP
                    } else {
                        CARD_GAP
                    };
                vec![(
                    center_x,
                    TOOLBAR_H,
                    (center_right - center_x).max(0.0),
                    (self.logical_height() - TOOLBAR_H - STATUS_H).max(0.0),
                )]
            };
            for (px, py, pw, ph) in panes_to_draw {
                self.pending_card_quads.push(RoundedQuadInstance {
                    pos: [px, py],
                    size: [pw, ph],
                    color: self.theme.editor_surface4(1.0),
                    border_color: [0.0; 4],
                    radius: CARD_RADIUS,
                    border_width: 0.0,
                    _pad: [0.0, 0.0],
                });
                self.pending_card_borders.push(RoundedQuadInstance {
                    pos: [px, py],
                    size: [pw, ph],
                    color: [0.0; 4],
                    border_color: self.theme.border4(1.0),
                    radius: CARD_RADIUS,
                    border_width: CARD_BORDER_W,
                    _pad: [0.0, 0.0],
                });
            }
        }
        // Doc/database quad range: scissored to the center pane
        // at draw time so scrolled content can't bleed over
        // the toolbar/status bar or side panels.
        let doc_quad_start = quads.len();
        let mut doc_media: std::collections::HashSet<usize> = std::collections::HashSet::new();
        if show_doc {
            // Multi-block selection bands: selected block paths,
            // with a selected Columns container expanding to all
            // of its children (the container has no laid-out
            // entry of its own).
            let block_selection: std::collections::HashSet<BlockPath> = {
                let mut set = std::collections::HashSet::new();
                for path in doc.selected_block_paths() {
                    let rp = path_from_cursor(&path);
                    set.insert(rp);
                    if path.column.is_none()
                        && let Some(block) = doc.block_at_cursor_path(&path)
                        && block.kind == BlockKind::Columns
                        && let Some(cols) = &block.columns
                    {
                        for (col, col_doc) in cols.iter().enumerate() {
                            for idx in 0..col_doc.blocks().len() {
                                set.insert(BlockPath {
                                    top: rp.top,
                                    column: Some(col),
                                    index: idx,
                                });
                            }
                        }
                    }
                }
                set
            };
            for laid_out in laid_out.iter() {
                // Gutter: drag icon slot left of the column (hover /
                // while dragging), hit rect for press handling, and
                // a highlight wash behind the dragged block.
                if laid_out.height > 0.0 {
                    let gutter_x = if laid_out.path.column.is_some() {
                        laid_out.prefix_left - 28.0
                    } else {
                        base_x - 28.0
                    };
                    // Center the 16px icon on the FIRST LINE's line
                    // box (per-block line height): headings, code
                    // and paragraphs each align to their own first
                    // text line instead of a fixed +3px at block top.
                    let gutter_y =
                        laid_out.base_top - scroll + ((laid_out.line_height - 16.0) / 2.0).max(0.0);
                    // Only viewport-band blocks need gutter hits:
                    // retaining one entry per block (100k+ on huge
                    // documents) made every mouse-move hit test a
                    // linear scan over the whole document.
                    if laid_out.base_top + laid_out.height >= view_top
                        && laid_out.base_top <= view_bottom
                    {
                        self.last_gutter_hits.push((
                            gutter_x - 2.0,
                            gutter_y - 2.0,
                            28.0,
                            22.0,
                            laid_out.path,
                        ));
                    }
                    if self.drag_gutter_block == Some(laid_out.path)
                        && !self.is_drag_hidden(laid_out.path)
                    {
                        quads.push(QuadInstance {
                            pos: [gutter_x - 4.0, laid_out.base_top - scroll],
                            size: [laid_out.width + 32.0, laid_out.height],
                            color: self.editor_palette.drag_wash,
                        });
                    }
                    let gutter_alpha = if self.drag_gutter_block == Some(laid_out.path) {
                        1.0
                    } else {
                        self.gutter_alphas
                            .iter()
                            .find(|(b, _)| *b == laid_out.path)
                            .map(|(_, a)| *a)
                            .unwrap_or(0.0)
                    };
                    if gutter_alpha > 0.001 && !self.is_drag_hidden(laid_out.path) {
                        self.push_icon(
                            "grip-vertical",
                            &self.theme.icon.clone(),
                            gutter_x + 4.0,
                            gutter_y,
                            16.0,
                            gutter_alpha,
                            media_instances,
                            media_draws,
                        );
                    }
                    // Debug borders: outline every visible block's
                    // laid-out rect with an `[idx] Kind · W×H` label
                    // (collected here, drawn in the text pass).
                    if self.debug_borders
                        && !self.is_drag_hidden(laid_out.path)
                        && laid_out.base_top + laid_out.height >= view_top
                        && laid_out.base_top <= view_bottom
                    {
                        let x = laid_out.prefix_left;
                        let y = laid_out.base_top - scroll;
                        let w = (laid_out.track_left + laid_out.width - x).max(0.0);
                        let h = laid_out.height;
                        let color = [0.95, 0.55, 0.25, 0.85];
                        for (pos, size) in [
                            ([x, y], [w, 1.0]),
                            ([x, y + h - 1.0], [w, 1.0]),
                            ([x, y], [1.0, h]),
                            ([x + w - 1.0, y], [1.0, h]),
                        ] {
                            overlay_quads.push(QuadInstance { pos, size, color });
                        }
                        let label_y = (y - 15.0).max(TOOLBAR_H + 2.0);
                        let label = format!(
                            "[{}] {} · {}×{}",
                            match laid_out.path.column {
                                None => laid_out.path.top.to_string(),
                                Some(c) =>
                                    format!("{}.{}:{}", laid_out.path.top, c, laid_out.path.index),
                            },
                            kind_display_name(laid_out.kind),
                            w.round() as i64,
                            h.round() as i64
                        );
                        // Backing plate so labels stay readable
                        // where the gap above a block is tighter
                        // than the label height. (Must be queued
                        // here: the overlay instance buffer is
                        // snapshotted before the text pass.)
                        overlay_quads.push(QuadInstance {
                            pos: [x + 1.0, label_y - 1.0],
                            size: [label.chars().count() as f32 * 6.3 + 10.0, 15.0],
                            color: self.theme.debug_plate,
                        });
                        self.last_debug_labels.push((x, label_y, label));
                    }
                }
                if self.is_drag_hidden(laid_out.path) {
                    // Captured into the GPU drag layer; skip all base
                    // decorations/text for this block this frame.
                    continue;
                }
                if laid_out.base_top + laid_out.height < view_top || laid_out.base_top > view_bottom
                {
                    continue;
                }
                let top_screen = laid_out.buffer_top - scroll;
                if laid_out.kind == BlockKind::DatabaseView {
                    let rect = self.database_row_rect(laid_out, laid_out.base_top - scroll);
                    let hovered = mouse_pos.0 >= rect.0
                        && mouse_pos.0 < rect.0 + rect.2
                        && mouse_pos.1 >= rect.1
                        && mouse_pos.1 < rect.1 + rect.3;
                    self.push_database_row(quads, rect, hovered);
                    if let Some(page_id) = doc
                        .block_at_path(
                            laid_out.path.top,
                            laid_out.path.column,
                            laid_out.path.index,
                        )
                        .and_then(|b| b.database_ref.as_ref())
                        .and_then(|r| self.database_page_ids.get(&r.database_id))
                    {
                        self.last_link_hits.push((
                            rect.0,
                            rect.1,
                            rect.2,
                            rect.3,
                            format!("page:{page_id}"),
                        ));
                    }
                } else if let Some(href) = doc
                    .block_at_path(
                        laid_out.path.top,
                        laid_out.path.column,
                        laid_out.path.index,
                    )
                    .filter(|b| b.is_non_editable_link())
                    .and_then(|b| b.content.first())
                    .and_then(|s| s.link.clone())
                {
                    // Whole-block page links are clickable across the
                    // entire row, not just the text span.
                    self.last_link_hits.push((
                        laid_out.track_left,
                        laid_out.base_top - scroll,
                        laid_out.width,
                        laid_out.height,
                        href,
                    ));
                }
                if laid_out.kind == BlockKind::Table {
                    let top = laid_out.base_top - scroll;
                    let grid_x = laid_out.track_left;
                    let grid_w = laid_out.width;
                    let total_h: f32 = laid_out.table_row_heights.iter().sum();
                    if let Some(h0) = laid_out.table_row_heights.first() {
                        quads.push(QuadInstance {
                            pos: [grid_x, top],
                            size: [grid_w, *h0],
                            color: self.editor_palette.table_header,
                        });
                    }
                    let sep = self.theme.border4(1.0);
                    let mut cy = top;
                    for rh in &laid_out.table_row_heights {
                        quads.push(QuadInstance {
                            pos: [grid_x, cy],
                            size: [grid_w, 1.0],
                            color: sep,
                        });
                        cy += rh;
                    }
                    quads.push(QuadInstance {
                        pos: [grid_x, cy],
                        size: [grid_w, 1.0],
                        color: sep,
                    });
                    let mut cx = grid_x;
                    for cw in &laid_out.table_col_widths {
                        quads.push(QuadInstance {
                            pos: [cx, top],
                            size: [1.0, total_h],
                            color: sep,
                        });
                        cx += cw;
                    }
                    quads.push(QuadInstance {
                        pos: [cx, top],
                        size: [1.0, total_h],
                        color: sep,
                    });
                    if let Some(tf) = table_focus
                        && laid_out.path.column.is_none()
                        && tf.block_index == laid_out.path.top
                        && let Some(cell) = laid_out
                            .table_cells
                            .iter()
                            .find(|(r, c, ..)| *r == tf.row && *c == tf.col)
                    {
                        let wdt = if tf.editing.is_some() { 3.0 } else { 2.0 };
                        let (fx1, fy1) = (cell.2, cell.3 - scroll);
                        let (fw, fh) = (cell.4 - cell.2, cell.5 - cell.3);
                        let fc = self.editor_palette.table_focus;
                        quads.push(QuadInstance {
                            pos: [fx1, fy1],
                            size: [fw, wdt],
                            color: fc,
                        });
                        quads.push(QuadInstance {
                            pos: [fx1, fy1 + fh - wdt],
                            size: [fw, wdt],
                            color: fc,
                        });
                        quads.push(QuadInstance {
                            pos: [fx1, fy1],
                            size: [wdt, fh],
                            color: fc,
                        });
                        quads.push(QuadInstance {
                            pos: [fx1 + fw - wdt, fy1],
                            size: [wdt, fh],
                            color: fc,
                        });
                        if let Some((sx, sy, sw2, sh)) =
                            self.table_sels.get(&(laid_out.path.top, tf.row, tf.col))
                        {
                            let mut c = self.editor_palette.selection;
                            c[3] *= self.selection_alpha;
                            quads.push(QuadInstance {
                                pos: [*sx, *sy - scroll],
                                size: [*sw2, *sh],
                                color: c,
                            });
                        }
                    }
                } else if matches!(
                    laid_out.kind,
                    BlockKind::Code | BlockKind::Math | BlockKind::Diagram
                ) {
                    // Tinted panel behind the whole code block (with a
                    // slightly lighter 1px border), spanning the column.
                    let bg_x = (laid_out.prefix_left - 10.0).max(laid_out.track_left);
                    let bg_top = laid_out.base_top - scroll - 6.0;
                    let bg_w = (laid_out.track_left + laid_out.width - bg_x).max(0.0);
                    let bg_h = laid_out.height + 12.0;
                    let (panel_a, panel_b) = match laid_out.kind {
                        BlockKind::Math => self.editor_palette.math_panel,
                        BlockKind::Diagram => self.editor_palette.diagram_panel,
                        _ => self.editor_palette.code_panel,
                    };
                    quads.push(QuadInstance {
                        pos: [bg_x, bg_top],
                        size: [bg_w, bg_h],
                        color: panel_a,
                    });
                    quads.push(QuadInstance {
                        pos: [bg_x + 1.0, bg_top + 1.0],
                        size: [(bg_w - 2.0).max(0.0), (bg_h - 2.0).max(0.0)],
                        color: panel_b,
                    });
                }
                if laid_out.kind == BlockKind::Callout {
                    // Tinted panel + accent bar, like code but warmer.
                    let bg_x = (laid_out.prefix_left - 8.0).max(laid_out.track_left);
                    let bg_top = laid_out.base_top - scroll - 6.0;
                    let bg_w = (laid_out.track_left + laid_out.width - bg_x).max(0.0);
                    let bg_h = laid_out.height + 12.0;
                    let callout_kind = doc
                        .block_at_path(laid_out.path.top, laid_out.path.column, laid_out.path.index)
                        .map(|b| b.callout_kind)
                        .unwrap_or_default();
                    let (callout_bg, callout_accent) =
                        self.editor_palette.callout_colors(callout_kind);
                    quads.push(QuadInstance {
                        pos: [bg_x, bg_top],
                        size: [bg_w, bg_h],
                        color: callout_bg,
                    });
                    quads.push(QuadInstance {
                        pos: [bg_x, bg_top],
                        size: [3.0, bg_h],
                        color: callout_accent,
                    });
                }
                if laid_out.kind == BlockKind::Divider {
                    quads.push(QuadInstance {
                        pos: [
                            laid_out.prefix_left,
                            top_screen + laid_out.height / 2.0 - 1.0,
                        ],
                        size: [
                            (laid_out.track_left + laid_out.width - laid_out.prefix_left).max(0.0),
                            2.0,
                        ],
                        color: self.editor_palette.divider,
                    });
                }
                if laid_out.kind == BlockKind::Quote {
                    quads.push(QuadInstance {
                        pos: [laid_out.prefix_left + 2.0, top_screen],
                        size: [3.0, laid_out.height],
                        color: self.editor_palette.quote_bar,
                    });
                }
                if laid_out.kind == BlockKind::BulletList {
                    quads.push(QuadInstance {
                        pos: [
                            laid_out.prefix_left + 13.0,
                            top_screen + (laid_out.line_height - 6.0) / 2.0,
                        ],
                        size: [6.0, 6.0],
                        color: self.editor_palette.bullet,
                    });
                }
                if laid_out.kind == BlockKind::Toggle {
                    self.last_toggle_hits.push((
                        laid_out.prefix_left + 4.0,
                        top_screen,
                        24.0,
                        laid_out.line_height.max(24.0),
                        laid_out.path,
                    ));
                }
                if let Some(icon) = laid_out.prefix_icon {
                    self.push_icon(
                        icon,
                        &self.theme.icon.clone(),
                        laid_out.prefix_left + 8.0,
                        top_screen + (laid_out.line_height - 16.0) / 2.0,
                        16.0,
                        1.0,
                        media_instances,
                        media_draws,
                    );
                }
                if laid_out.media_texture.is_some()
                    && let Some(att_id) = &laid_out.attachment_id
                {
                    doc_media.insert(media_instances.len());
                    media_instances.push(MediaQuad {
                        pos: [laid_out.prefix_left, laid_out.base_top - scroll],
                        size: [laid_out.media_width, laid_out.media_height - 8.0],
                        uv_offset: [0.0, 0.0],
                        uv_scale: [1.0, 1.0],
                        tint: [1.0, 1.0, 1.0, 1.0],
                    });
                    media_draws.push((att_id.clone(), media_instances.len() - 1));
                }
                // Multi-block selection band: the whole laid-out
                // block (track width) tinted behind its text.
                if block_selection.contains(&laid_out.path) {
                    let mut sel_color = self.editor_palette.selection;
                    sel_color[3] *= self.selection_alpha.max(0.85);
                    quads.push(QuadInstance {
                        pos: [laid_out.track_left, laid_out.base_top - scroll],
                        size: [laid_out.width, laid_out.height],
                        color: sel_color,
                    });
                }
                // Segment decorations.
                let mut seg_pos = 0usize;
                for span in doc
                    .block_at_path(laid_out.path.top, laid_out.path.column, laid_out.path.index)
                    .map(|b| b.content.as_slice())
                    .unwrap_or(&[])
                {
                    let seg_end = seg_pos + span.text.len();
                    let needs_bg = span.highlight.is_some() || span.code;
                    if needs_bg || span.underline || span.strikethrough || span.link.is_some() {
                        let bg_color = match span.highlight {
                            Some(named) => {
                                let (r, g, b) = doc_highlight_rgb_for(named, self.theme.light);
                                Some([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0])
                            }
                            None if span.code => Some(self.editor_palette.code_span_bg),
                            None => None,
                        };
                        for (x, y, w, h) in range_rects(
                            &laid_out.buffer,
                            seg_pos,
                            seg_end,
                            top_screen,
                            laid_out.left,
                        ) {
                            if let Some(color) = bg_color {
                                // Inline code gets a little horizontal
                                // padding so the tint reads as a chip.
                                let (px, pw) = if span.code && span.highlight.is_none() {
                                    (x - 2.5, w + 5.0)
                                } else {
                                    (x, w)
                                };
                                quads.push(QuadInstance {
                                    pos: [px, y + 2.0],
                                    size: [pw, (h - 4.0).max(0.0)],
                                    color,
                                });
                            }
                            if span.underline || span.link.is_some() {
                                quads.push(QuadInstance {
                                    pos: [x, y + h - 4.0],
                                    size: [w, 2.5],
                                    color: span_rgb_f32(span, self.theme.light),
                                });
                            }
                            if let Some(url) = &span.link {
                                self.last_link_hits.push((x, y, w, h, url.clone()));
                            }
                            if let Some(label) = &span.footnote {
                                self.last_link_hits
                                    .push((x, y, w, h, format!("footnote:{label}")));
                            }
                            if span.strikethrough {
                                quads.push(QuadInstance {
                                    pos: [x, y + h * 0.55],
                                    size: [w, 2.0],
                                    color: span_rgb_f32(span, self.theme.light),
                                });
                            }
                        }
                    }
                    seg_pos = seg_end;
                }
            }
            if show_doc_selection && let Some((sel_start, sel_end)) = doc.selection_range() {
                let paths = doc.flat_paths();
                let start_path = path_from_cursor(&sel_start);
                let end_path = path_from_cursor(&sel_end);
                let sp = paths.iter().position(|p| path_from_cursor(p) == start_path);
                let ep = paths.iter().position(|p| path_from_cursor(p) == end_path);
                if let (Some(sp), Some(ep)) = (sp, ep) {
                    for fp in sp..=ep {
                        let want = path_from_cursor(&paths[fp]);
                        let Some(lidx) = laid_out.iter().position(|l| l.path == want) else {
                            continue;
                        };
                        let lb = &laid_out[lidx];
                        if lb.base_top + lb.height < view_top || lb.base_top > view_bottom {
                            continue;
                        }
                        // (`usize::MAX` simply clamps to each run's last glyph.)
                        let seg_start = if fp == sp { sel_start.byte_offset } else { 0 };
                        let seg_end = if fp == ep {
                            sel_end.byte_offset
                        } else {
                            usize::MAX
                        };
                        let top_screen = lb.buffer_top - scroll;
                        for (x, y, w, h) in
                            range_rects(&lb.buffer, seg_start, seg_end, top_screen, lb.left)
                        {
                            let mut sel_color = self.editor_palette.selection;
                            sel_color[3] *= self.selection_alpha;
                            quads.push(QuadInstance {
                                pos: [x, y],
                                size: [w, h],
                                color: sel_color,
                            });
                        }
                        // Bridge the inter-block gap when the selection
                        // continues into the next block of the same track.
                        if fp < ep
                            && let Some(nb) = laid_out
                                .get(lidx + 1)
                                .filter(|n| n.path == path_from_cursor(&paths[fp + 1]))
                        {
                            let gap_top = lb.base_top + lb.height - scroll;
                            let gap_h = (nb.base_top - scroll - gap_top).max(0.0);
                            if gap_h > 0.0 {
                                let w = lb
                                    .buffer
                                    .layout_runs()
                                    .last()
                                    .map(|run| run.line_w)
                                    .unwrap_or(0.0);
                                if w > 0.0 {
                                    let mut sel_color = self.editor_palette.selection;
                                    sel_color[3] *= self.selection_alpha;
                                    quads.push(QuadInstance {
                                        pos: [lb.left, gap_top],
                                        size: [w, gap_h],
                                        color: sel_color,
                                    });
                                }
                            }
                        }
                    }
                }
            }
            // Marquee rubber band (screen coords, already
            // normalized by the app): translucent fill + border.
            if let Some((mx, my, mw, mh)) = self.marquee_rect
                && mw > 0.0
                && mh > 0.0
            {
                let mut fill = self.editor_palette.selection;
                fill[3] = 0.18;
                let mut border = self.editor_palette.selection;
                border[3] = 0.85;
                quads.push(QuadInstance {
                    pos: [mx, my],
                    size: [mw, mh],
                    color: fill,
                });
                quads.push(QuadInstance {
                    pos: [mx, my],
                    size: [mw, 1.5],
                    color: border,
                });
                quads.push(QuadInstance {
                    pos: [mx, my + mh - 1.5],
                    size: [mw, 1.5],
                    color: border,
                });
                quads.push(QuadInstance {
                    pos: [mx, my],
                    size: [1.5, mh],
                    color: border,
                });
                quads.push(QuadInstance {
                    pos: [mx + mw - 1.5, my],
                    size: [1.5, mh],
                    color: border,
                });
            }
        } else if let Some(db) = database {
            use templnote_storage::DatabaseViewKind;
            let tab_y = db_top_y;
            let tab_h = views::DB_TAB_H;
            let pane_right = self
                .active_pane_id
                .and_then(|id| self.pane_rects.iter().find(|p| p.0 == id))
                .map_or(self.logical_width(), |p| p.1 + p.3);
            let table_right = (pane_right - 24.0).max(base_x + 180.0);
            let table_w = (table_right - base_x).max(180.0);

            // Minimal active-view pill (left): shows only the active view.
            let active_label = match db.view_kind {
                DatabaseViewKind::Table => "Table",
                DatabaseViewKind::Board => "Board",
                DatabaseViewKind::Calendar => "Calendar",
            };
            let pill_w = (active_label.len() as f32 * 8.0 + 44.0).max(86.0);
            let pill_h = 28.0_f32;
            let pill_y = tab_y + (tab_h - pill_h) * 0.5;
            let pill_bg = self
                .theme
                .raised4((if self.theme.light { 0.85 } else { 0.72 }) + 0.16 * db.hover.view_pill);
            Self::push_rounded_rect(quads, base_x, pill_y, pill_w, pill_h, 14.0, pill_bg);
            if !self.theme.light {
                // Subtle hairline border for dark/AMOLED themes.
                let b = self.theme.border4(0.45 + 0.25 * db.hover.view_pill);
                quads.push(QuadInstance { pos: [base_x + 12.0, pill_y], size: [pill_w - 24.0, 1.0], color: b });
                quads.push(QuadInstance { pos: [base_x + 12.0, pill_y + pill_h - 1.0], size: [pill_w - 24.0, 1.0], color: b });
            }

            // Right-side toolbar controls: sliders button + split primary `New | v`.
            let new_h = 28.0_f32;
            let new_y = tab_y + (tab_h - new_h) * 0.5;
            let menu_w = 24.0_f32;
            let new_main_w = 48.0_f32;
            let split_total_w = new_main_w + menu_w;
            let split_x = table_right - split_total_w;
            let accent = self.theme.accent4(1.0);
            let lift = |c: [f32; 4], amt: f32| -> [f32; 4] {
                [
                    (c[0] + amt).min(1.0),
                    (c[1] + amt).min(1.0),
                    (c[2] + amt).min(1.0),
                    c[3],
                ]
            };
            Self::push_rounded_rect(
                quads,
                split_x,
                new_y,
                split_total_w,
                new_h,
                6.0,
                lift(accent, 0.08 * db.hover.new_btn.max(db.hover.new_menu_btn)),
            );
            // Hover highlight on whichever half is hovered.
            if db.hover.new_btn > 0.01 {
                quads.push(QuadInstance {
                    pos: [split_x, new_y],
                    size: [new_main_w, new_h],
                    color: [1.0, 1.0, 1.0, 0.10 * db.hover.new_btn],
                });
            }
            if db.hover.new_menu_btn > 0.01 {
                quads.push(QuadInstance {
                    pos: [split_x + new_main_w, new_y],
                    size: [menu_w, new_h],
                    color: [1.0, 1.0, 1.0, 0.10 * db.hover.new_menu_btn],
                });
            }
            // Hairline divider inside split `New | v` button.
            quads.push(QuadInstance {
                pos: [split_x + new_main_w, new_y + 4.0],
                size: [1.0, new_h - 8.0],
                color: [1.0, 1.0, 1.0, 0.28],
            });

            // Sliders/settings icon button to the left of `New`.
            let sliders_s = 28.0_f32;
            let sliders_x = split_x - sliders_s - 8.0;
            if db.hover.settings_btn > 0.01 {
                Self::push_rounded_rect(
                    quads,
                    sliders_x,
                    new_y,
                    sliders_s,
                    sliders_s,
                    6.0,
                    self.theme.raised4(0.85 * db.hover.settings_btn),
                );
            }

            let body_top = tab_y + tab_h + 4.0;
            let hairline = self.theme.border4(if self.theme.light { 0.55 } else { 0.45 });
            let hairline_soft = self.theme.border4(if self.theme.light { 0.38 } else { 0.30 });

            match db.view_kind {
                DatabaseViewKind::Table => {
                    let col_widths: Vec<f32> = db
                        .columns
                        .iter()
                        .enumerate()
                        .map(|(i, _)| if i == 0 { DB_FIRST_COL_W } else { DB_COL_W })
                        .collect();
                    let cols_total_w: f32 = col_widths.iter().sum();
                    let origin_x = base_x - db.scroll_x;
                    let header_y = body_top;
                    let content_right = (origin_x + cols_total_w + DB_ADD_PROP_W).max(table_right);
                    let row_w = content_right - base_x;

                    // Column-header hover washes.
                    let mut hx = origin_x;
                    for (ci, &cw) in col_widths.iter().enumerate() {
                        if db.hover.hovered_col_header == Some(ci) && hx + cw >= base_x {
                            quads.push(QuadInstance {
                                pos: [hx.max(base_x), header_y],
                                size: [(hx + cw - hx.max(base_x)).max(0.0), TABLE_HEADER_H],
                                color: self.theme.raised4(0.45),
                            });
                        }
                        hx += cw;
                    }
                    if db.hover.add_property > 0.01 {
                        quads.push(QuadInstance {
                            pos: [hx.max(base_x), header_y],
                            size: [DB_ADD_PROP_W, TABLE_HEADER_H],
                            color: self.theme.raised4(0.45 * db.hover.add_property),
                        });
                    }

                    // Bottom border of header row (full table width).
                    quads.push(QuadInstance {
                        pos: [base_x, header_y + TABLE_HEADER_H - 1.0],
                        size: [row_w, 1.0],
                        color: hairline,
                    });

                    // Total visual rows: real rows + `+ New page` row + ghost rows when short.
                    let real_rows = db.rows.len();
                    let ghost_rows = if real_rows < DB_MIN_GHOST_ROWS {
                        DB_MIN_GHOST_ROWS - real_rows
                    } else {
                        0
                    };
                    let total_visual_rows = real_rows + 1 + ghost_rows;
                    let grid_bottom =
                        header_y + TABLE_HEADER_H + total_visual_rows as f32 * DB_ROW_H;

                    // Hover wash on data rows and `+ New page` row.
                    if let Some(hr) = db.hover.hovered_row
                        && hr < real_rows
                    {
                        let ry = header_y + TABLE_HEADER_H + hr as f32 * DB_ROW_H - db.scroll_y;
                        if ry + DB_ROW_H > header_y + TABLE_HEADER_H && ry < self.logical_height() {
                            quads.push(QuadInstance {
                                pos: [base_x, ry],
                                size: [row_w, DB_ROW_H],
                                color: self.theme.raised4(0.32),
                            });
                        }
                    }
                    if db.hover.new_page_row > 0.01 {
                        let ry =
                            header_y + TABLE_HEADER_H + real_rows as f32 * DB_ROW_H - db.scroll_y;
                        if ry + DB_ROW_H > header_y + TABLE_HEADER_H && ry < self.logical_height() {
                            quads.push(QuadInstance {
                                pos: [base_x, ry],
                                size: [row_w, DB_ROW_H],
                                color: self.theme.raised4(0.42 * db.hover.new_page_row),
                            });
                        }
                    }

                    // Horizontal row separators (including `+ New page` and ghost rows).
                    for i in 0..total_visual_rows {
                        let y =
                            header_y + TABLE_HEADER_H + (i as f32 + 1.0) * DB_ROW_H - db.scroll_y;
                        if y < header_y + TABLE_HEADER_H || y > self.logical_height() {
                            continue;
                        }
                        quads.push(QuadInstance {
                            pos: [base_x, y - 1.0],
                            size: [row_w, 1.0],
                            color: if i < real_rows {
                                hairline
                            } else {
                                hairline_soft
                            },
                        });
                    }

                    // Vertical column separators extending cleanly through ghost rows.
                    let mut sep_x = origin_x;
                    for &w in &col_widths {
                        sep_x += w;
                        if sep_x >= base_x && sep_x <= self.logical_width() {
                            quads.push(QuadInstance {
                                pos: [sep_x, header_y + TABLE_HEADER_H],
                                size: [
                                    1.0,
                                    (grid_bottom - (header_y + TABLE_HEADER_H))
                                        .max(0.0)
                                        .min(self.logical_height()),
                                ],
                                color: hairline_soft,
                            });
                        }
                    }

                    // Hover `OPEN` / `CLOSE` side-peek pill on the Name cell (matches Notion).
                    if let Some(hr) = db.hover.hovered_row
                        && hr < real_rows
                        && !col_widths.is_empty()
                    {
                        let ry = header_y + TABLE_HEADER_H + hr as f32 * DB_ROW_H - db.scroll_y;
                        let name_w = col_widths[0];
                        let is_peeked = db.peeked_row_idx == Some(hr);
                        let pill_w = if is_peeked { 68.0_f32 } else { 62.0_f32 };
                        let pill_h = 22.0_f32;
                        let px = origin_x + name_w - pill_w - 8.0;
                        let py = ry + (DB_ROW_H - pill_h) * 0.5;
                        if px >= base_x
                            && ry + DB_ROW_H > header_y + TABLE_HEADER_H
                            && ry < self.logical_height()
                        {
                            let bg = self
                                .theme
                                .raised4(0.86 + 0.14 * db.hover.open_pill);
                            Self::push_rounded_rect(quads, px, py, pill_w, pill_h, 5.0, bg);
                            let border = self
                                .theme
                                .border4(0.65 + 0.25 * db.hover.open_pill);
                            quads.push(QuadInstance { pos: [px + 4.0, py], size: [pill_w - 8.0, 1.0], color: border });
                            quads.push(QuadInstance { pos: [px + 4.0, py + pill_h - 1.0], size: [pill_w - 8.0, 1.0], color: border });
                            quads.push(QuadInstance { pos: [px, py + 4.0], size: [1.0, pill_h - 8.0], color: border });
                            quads.push(QuadInstance { pos: [px + pill_w - 1.0, py + 4.0], size: [1.0, pill_h - 8.0], color: border });
                        }
                    }

                    // Status pill background in data rows.
                    for (r, row) in db.rows.iter().enumerate() {
                        let ry = header_y + TABLE_HEADER_H + r as f32 * DB_ROW_H - db.scroll_y;
                        if ry + DB_ROW_H < header_y + TABLE_HEADER_H || ry > self.logical_height() {
                            continue;
                        }
                        let mut rx = origin_x;
                        for (c, &cw) in col_widths.iter().enumerate() {
                            if let (Some(col_def), Some(val)) = (db.column_defs.get(c), row.get(c))
                                && col_def.kind == "status"
                                && !val.trim().is_empty()
                                && rx + cw >= base_x
                                && rx <= self.logical_width()
                            {
                                let pill_color = match val.to_ascii_lowercase().as_str() {
                                    "done" | "complete" | "completed" => [0.22, 0.65, 0.38, 0.24],
                                    "in progress" | "doing" | "active" => {
                                        let a = self.theme.accent4(0.24);
                                        a
                                    }
                                    _ => self.theme.raised4(0.85),
                                };
                                let pw = (val.len() as f32 * 7.5 + 24.0).min(cw - 16.0).max(48.0);
                                Self::push_rounded_rect(
                                    quads,
                                    rx + 8.0,
                                    ry + 7.0,
                                    pw,
                                    22.0,
                                    11.0,
                                    pill_color,
                                );
                            }
                            rx += cw;
                        }
                    }

                    // Smoothly animated focus ring around selected cell when focused or editing.
                    if (db.focused || db.editing.is_some())
                        && !db.rows.is_empty()
                        && !col_widths.is_empty()
                    {
                        let row_f = db.sel_anim.0.clamp(0.0, (db.rows.len() - 1) as f32);
                        let col_f = db.sel_anim.1.clamp(0.0, (col_widths.len() - 1) as f32);
                        let c0 = col_f.floor() as usize;
                        let c1 = (c0 + 1).min(col_widths.len() - 1);
                        let ct = col_f - c0 as f32;
                        let x0 = origin_x + col_widths[..c0].iter().sum::<f32>();
                        let x1 = origin_x + col_widths[..c1].iter().sum::<f32>();
                        let cell_x = x0 + (x1 - x0) * ct;
                        let cell_w = col_widths[c0] + (col_widths[c1] - col_widths[c0]) * ct;
                        let row_dy = match db.new_row {
                            Some((idx, _, dy)) if idx == db.selected.0 => dy,
                            _ => 0.0,
                        };
                        let cell_y =
                            header_y + TABLE_HEADER_H + row_f * DB_ROW_H - db.scroll_y + row_dy;
                        if db.editor_alpha > 0.01 {
                            quads.push(QuadInstance {
                                pos: [cell_x, cell_y],
                                size: [cell_w, DB_ROW_H],
                                color: self.theme.accent4(0.14 * db.editor_alpha),
                            });
                        }
                        let border = self.theme.accent4(0.92);
                        let bw = 2.0_f32;
                        quads.push(QuadInstance { pos: [cell_x, cell_y], size: [cell_w, bw], color: border });
                        quads.push(QuadInstance { pos: [cell_x, cell_y + DB_ROW_H - bw], size: [cell_w, bw], color: border });
                        quads.push(QuadInstance { pos: [cell_x, cell_y], size: [bw, DB_ROW_H], color: border });
                        quads.push(QuadInstance { pos: [cell_x + cell_w - bw, cell_y], size: [bw, DB_ROW_H], color: border });
                    }
                }
                DatabaseViewKind::Board => {
                    let col_w = 240.0_f32;
                    let col_gap = 14.0_f32;
                    let card_h = 62.0_f32;
                    let card_gap = 10.0_f32;
                    let mut bx = base_x - db.scroll_x;
                    for (_label, cards) in &db.groups {
                        let lane_h = (52.0 + cards.len() as f32 * (card_h + card_gap) + 20.0)
                            .max(160.0);
                        Self::push_rounded_rect(
                            quads,
                            bx,
                            body_top,
                            col_w,
                            lane_h,
                            8.0,
                            self.theme.raised4(0.55),
                        );
                        let mut cy = body_top + 42.0;
                        for _ in cards {
                            Self::push_rounded_rect(
                                quads,
                                bx + 8.0,
                                cy,
                                col_w - 16.0,
                                card_h,
                                6.0,
                                self.theme.panel_dark4(0.92),
                            );
                            quads.push(QuadInstance {
                                pos: [bx + 8.0, cy],
                                size: [col_w - 16.0, 1.0],
                                color: hairline_soft,
                            });
                            cy += card_h + card_gap;
                        }
                        bx += col_w + col_gap;
                    }
                }
                DatabaseViewKind::Calendar => {
                    let cal_w = table_w.max(560.0);
                    let cell_w = cal_w / 7.0;
                    let cell_h = 84.0_f32;
                    let grid_y = body_top + 34.0;
                    for r in 0..6 {
                        for c in 0..7 {
                            let cx = base_x + c as f32 * cell_w;
                            let cy = grid_y + r as f32 * cell_h;
                            Self::push_rounded_rect(
                                quads,
                                cx + 1.0,
                                cy + 1.0,
                                cell_w - 2.0,
                                cell_h - 2.0,
                                4.0,
                                self.theme.raised4(0.32),
                            );
                        }
                    }
                }
            }

            // Frosted-glass popover background (Add property, View settings, New menu, Column menu, DatePicker).
            if let Some(pop) = &db.popover
                && pop.alpha > 0.01
            {
                let (pw, ph) = match pop.kind {
                    DbPopoverKind::AddProperty => (296.0_f32, 310.0_f32),
                    DbPopoverKind::ViewSettings => (220.0_f32, 168.0_f32),
                    DbPopoverKind::NewMenu => (188.0_f32, 84.0_f32),
                    DbPopoverKind::ColumnMenu(_) => (188.0_f32, 124.0_f32),
                    DbPopoverKind::DatePicker(_, _) => (268.0_f32, 316.0_f32),
                };
                let px = pop
                    .anchor_x
                    .clamp(8.0, (self.logical_width() - pw - 8.0).max(8.0));
                let py = (pop.anchor_y + pop.y_offset)
                    .clamp(TOOLBAR_H + 6.0, (self.logical_height() - STATUS_H - ph - 8.0).max(TOOLBAR_H + 6.0));
                self.push_popup_panel(shadow_quads, overlay_quads, px, py, pw, ph, pop.alpha);
                match pop.kind {
                    DbPopoverKind::AddProperty => {
                        // Name input box.
                        let name_y = py + 32.0;
                        Self::push_rounded_rect(
                            overlay_quads,
                            px + 12.0,
                            name_y,
                            pw - 24.0,
                            28.0,
                            5.0,
                            self.theme.panel_dark4(0.85 * pop.alpha),
                        );
                        if pop.focused_field == 0 {
                            overlay_quads.push(QuadInstance {
                                pos: [px + 14.0, name_y + 27.0],
                                size: [pw - 28.0, 1.5],
                                color: self.theme.accent4(0.95 * pop.alpha),
                            });
                        }
                        // 2-column kind grid.
                        let list_top = py + 70.0;
                        let row_h = 24.0_f32;
                        let col_w = (pw - 20.0) * 0.5;
                        for idx in 0..crate::app_database::ADD_PROPERTY_KINDS.len() {
                            let r = idx / 2;
                            let c = idx % 2;
                            let rx = px + 8.0 + c as f32 * (col_w + 4.0);
                            let ry = list_top + r as f32 * row_h;
                            if idx == pop.selected_kind_idx {
                                Self::push_rounded_rect(
                                    overlay_quads,
                                    rx,
                                    ry,
                                    col_w,
                                    row_h - 2.0,
                                    5.0,
                                    self.theme.accent4(0.24 * pop.alpha),
                                );
                            } else if pop.hover_idx == Some(idx) {
                                Self::push_rounded_rect(
                                    overlay_quads,
                                    rx,
                                    ry,
                                    col_w,
                                    row_h - 2.0,
                                    5.0,
                                    self.theme.raised4(0.65 * pop.alpha),
                                );
                            }
                        }
                        // Confirm button.
                        let btn_y = py + ph - 38.0;
                        Self::push_rounded_rect(
                            overlay_quads,
                            px + 12.0,
                            btn_y,
                            pw - 24.0,
                            26.0,
                            5.0,
                            self.theme.accent4(pop.alpha),
                        );
                    }
                    DbPopoverKind::DatePicker(_, _) => {
                        // Top date display pill.
                        Self::push_rounded_rect(
                            overlay_quads,
                            px + 12.0,
                            py + 12.0,
                            pw - 24.0,
                            30.0,
                            6.0,
                            self.theme.panel_dark4(0.75 * pop.alpha),
                        );
                        let b = self.theme.border4(0.55 * pop.alpha);
                        overlay_quads.push(QuadInstance { pos: [px + 16.0, py + 41.0], size: [pw - 32.0, 1.0], color: b });

                        // Month header controls hover (`Today`, `<`, `>`).
                        let hdr_y = py + 50.0;
                        if pop.hover_hit == Some(DbHit::DateToday) {
                            Self::push_rounded_rect(
                                overlay_quads,
                                px + pw - 108.0,
                                hdr_y,
                                46.0,
                                22.0,
                                4.0,
                                self.theme.raised4(0.75 * pop.alpha),
                            );
                        }
                        if pop.hover_hit == Some(DbHit::DatePrevMonth) {
                            Self::push_rounded_rect(
                                overlay_quads,
                                px + pw - 58.0,
                                hdr_y,
                                22.0,
                                22.0,
                                4.0,
                                self.theme.raised4(0.75 * pop.alpha),
                            );
                        }
                        if pop.hover_hit == Some(DbHit::DateNextMonth) {
                            Self::push_rounded_rect(
                                overlay_quads,
                                px + pw - 34.0,
                                hdr_y,
                                22.0,
                                22.0,
                                4.0,
                                self.theme.raised4(0.75 * pop.alpha),
                            );
                        }

                        // 6x7 day grid highlights (selected / today / hover).
                        let grid_x = px + 14.0;
                        let grid_y = py + 98.0;
                        let cell_w = (pw - 28.0) / 7.0;
                        let cell_h = 28.0_f32;
                        let first_wd =
                            crate::app_database::weekday_of(pop.cal_year, pop.cal_month, 1) as i32;
                        let dim =
                            crate::app_database::days_in_month(pop.cal_year, pop.cal_month) as i32;
                        let (prev_y, prev_m) = if pop.cal_month == 1 {
                            (pop.cal_year - 1, 12)
                        } else {
                            (pop.cal_year, pop.cal_month - 1)
                        };
                        let prev_dim = crate::app_database::days_in_month(prev_y, prev_m) as i32;
                        let (next_y, next_m) = if pop.cal_month == 12 {
                            (pop.cal_year + 1, 1)
                        } else {
                            (pop.cal_year, pop.cal_month + 1)
                        };
                        for slot in 0..42i32 {
                            let r = slot / 7;
                            let c = slot % 7;
                            let day_offset = slot - first_wd + 1;
                            let (dy, dm, dd) = if day_offset < 1 {
                                (prev_y, prev_m, (prev_dim + day_offset) as u32)
                            } else if day_offset > dim {
                                (next_y, next_m, (day_offset - dim) as u32)
                            } else {
                                (pop.cal_year, pop.cal_month, day_offset as u32)
                            };
                            let cx = grid_x + c as f32 * cell_w + 2.0;
                            let cy = grid_y + r as f32 * cell_h + 1.0;
                            let cw = cell_w - 4.0;
                            let ch = cell_h - 2.0;
                            let is_sel = pop.selected_date == Some((dy, dm, dd));
                            let is_today = pop.today_date == (dy, dm, dd);
                            let is_hover = pop.hover_hit == Some(DbHit::DateDay(dy, dm, dd));
                            if is_sel {
                                Self::push_rounded_rect(
                                    overlay_quads,
                                    cx,
                                    cy,
                                    cw,
                                    ch,
                                    6.0,
                                    self.theme.accent4(pop.alpha),
                                );
                            } else if is_hover {
                                Self::push_rounded_rect(
                                    overlay_quads,
                                    cx,
                                    cy,
                                    cw,
                                    ch,
                                    6.0,
                                    self.theme.raised4(0.8 * pop.alpha),
                                );
                            } else if is_today {
                                Self::push_rounded_rect(
                                    overlay_quads,
                                    cx,
                                    cy,
                                    cw,
                                    ch,
                                    6.0,
                                    self.theme.accent4(0.18 * pop.alpha),
                                );
                            }
                        }

                        // Divider + Clear button hover.
                        let div_y = py + ph - 44.0;
                        overlay_quads.push(QuadInstance {
                            pos: [px + 10.0, div_y],
                            size: [pw - 20.0, 1.0],
                            color: self.theme.border4(0.45 * pop.alpha),
                        });
                        if pop.hover_hit == Some(DbHit::DateClear) {
                            Self::push_rounded_rect(
                                overlay_quads,
                                px + 6.0,
                                div_y + 6.0,
                                pw - 12.0,
                                32.0,
                                5.0,
                                self.theme.raised4(0.75 * pop.alpha),
                            );
                        }
                    }
                    DbPopoverKind::ViewSettings => {
                        let list_top = py + 32.0;
                        let row_h = 30.0_f32;
                        for idx in 0..3usize {
                            let ry = list_top + idx as f32 * row_h;
                            let active = match idx {
                                0 => pop.active_view_kind == DatabaseViewKind::Table,
                                1 => pop.active_view_kind == DatabaseViewKind::Board,
                                _ => pop.active_view_kind == DatabaseViewKind::Calendar,
                            };
                            if active {
                                overlay_quads.push(QuadInstance {
                                    pos: [px + 6.0, ry],
                                    size: [pw - 12.0, row_h - 2.0],
                                    color: self.theme.accent4(0.22 * pop.alpha),
                                });
                            } else if pop.hover_idx == Some(idx) {
                                overlay_quads.push(QuadInstance {
                                    pos: [px + 6.0, ry],
                                    size: [pw - 12.0, row_h - 2.0],
                                    color: self.theme.raised4(0.65 * pop.alpha),
                                });
                            }
                        }
                    }
                    DbPopoverKind::NewMenu => {
                        let list_top = py + 10.0;
                        let row_h = 30.0_f32;
                        for idx in 0..2usize {
                            if pop.hover_idx == Some(idx) {
                                overlay_quads.push(QuadInstance {
                                    pos: [px + 6.0, list_top + idx as f32 * row_h],
                                    size: [pw - 12.0, row_h - 2.0],
                                    color: self.theme.raised4(0.75 * pop.alpha),
                                });
                            }
                        }
                    }
                    DbPopoverKind::ColumnMenu(_) => {
                        let list_top = py + 12.0;
                        let row_h = 32.0_f32;
                        for idx in 0..3usize {
                            if pop.hover_idx == Some(idx) {
                                overlay_quads.push(QuadInstance {
                                    pos: [px + 6.0, list_top + idx as f32 * row_h],
                                    size: [pw - 12.0, row_h - 2.0],
                                    color: self.theme.raised4(0.75 * pop.alpha),
                                });
                            }
                        }
                    }
                }
            }
        }
        if show_doc {
            self.push_notebook_guides(
                laid_out,
                base_x,
                column_width,
                scroll,
                view_top + 240.0 - scroll,
                view_bottom - 240.0 - scroll,
                ruled_lines,
                line_numbers,
                quads,
                text_specs,
            );
        }
        let doc_quad_range = (doc_quad_start, quads.len());
        let mut switcher_rect: Option<(f32, f32, f32, f32)> = None;
        if let Some(sw) = switcher {
            // Global-search palette: anchored under the topbar search
            // icon (top-right), growing downward as it opens.
            let panel_w = 560.0f32.min(self.logical_width() - 16.0).max(200.0);
            let panel_x = (self.logical_width() - panel_w - 12.0).max(8.0);
            let panel_y = TOOLBAR_H + 8.0 + sw.y_offset;
            let full_h = 44.0 + 24.0 + sw.rows.len() as f32 * 28.0 + 12.0;
            let grow = sw.grow.clamp(0.0, 1.0);
            // Clamp to the window: rows are windowed to 8 results
            // plus up to 8 group headers, which can exceed the
            // panel height on short windows and overflow past
            // the status bar.
            let panel_h = (68.0 + (full_h - 68.0) * grow)
                .min((self.logical_height() - STATUS_H - panel_y - 8.0).max(68.0));
            // The palette is its own frosted-glass window, drawn in
            // the overlay pass above the base scene: the frost pass
            // samples the blurred scene itself (strength from the
            // Settings blur slider, see Backdrop::blur_scene), with
            // no tint quad on top. Border and drop shadow define the
            // window edge.
            self.push_popup_panel(
                shadow_quads,
                overlay_quads,
                panel_x,
                panel_y,
                panel_w,
                panel_h,
                sw.alpha,
            );
            // Mouse-hover wash on unselected rows (explorer-style,
            // under the selection bar).
            for (i, row) in sw.rows.iter().enumerate() {
                let y = panel_y + 68.0 + i as f32 * 28.0;
                if y + 28.0 > panel_y + panel_h + 0.5 {
                    break;
                }
                let hp = sw.hover_p.get(i).copied().unwrap_or(0.0);
                if hp > 0.001 && row.hit_index != Some(sw.selected) {
                    overlay_quads.push(QuadInstance {
                        pos: [panel_x, y],
                        size: [panel_w, 28.0],
                        color: self.theme.hover_color(sw.alpha * hp),
                    });
                }
            }
            let sel_row = sw
                .rows
                .iter()
                .position(|r| r.hit_index == Some(sw.selected));
            if let Some(sel_row) = sel_row {
                let sel_slide = clamped_sel_slide(sw.sel_y, sel_row, sw.rows.len());
                let sy = panel_y + 68.0 + sel_slide * 28.0;
                if sy + 28.0 <= panel_y + panel_h + 0.5 {
                    overlay_quads.push(QuadInstance {
                        pos: [panel_x, sy],
                        size: [panel_w, 28.0],
                        color: self.theme.sel_color(sw.alpha),
                    });
                }
            }
            // Row kind icons must be queued here (before the media
            // buffer upload), not in the later text pass.
            for (i, row) in sw.rows.iter().enumerate() {
                let y = panel_y + 68.0 + i as f32 * 28.0;
                if y + 28.0 > panel_y + panel_h + 0.5 {
                    break;
                }
                if let Some(icon) = row.icon {
                    self.push_icon(
                        icon,
                        &self.theme.icon.clone(),
                        panel_x + 12.0,
                        y + 6.0,
                        16.0,
                        sw.alpha,
                        overlay_media_instances,
                        overlay_media_draws,
                    );
                }
            }
            switcher_rect = Some((panel_x, panel_y, panel_w, panel_h));
        }
        // Slash-command popup, anchored at the caret.
        let mut slash_rect: Option<(f32, f32, f32, f32)> = None;
        if let Some(sw) = slash {
            let panel_w = 280.0f32.min(self.logical_width() - 16.0).max(180.0);
            let panel_h = 48.0 + sw.rows.len() as f32 * 28.0;
            let (caret_x, caret_y, caret_h) = self.caret_screen_pos(doc.cursor()).unwrap_or((
                base_x,
                content_top,
                self.body_line_px(),
            ));
            let x = caret_x.clamp(8.0, (self.logical_width() - panel_w - 8.0).max(8.0));
            let mut y = caret_y + caret_h + 4.0 + sw.y_offset;
            if y + panel_h > self.logical_height() - STATUS_H - 8.0 {
                y = (caret_y - panel_h - 4.0).max(TOOLBAR_H + 4.0);
            }
            slash_rect = Some((x, y, panel_w, panel_h));
            self.push_popup_panel(
                shadow_quads,
                overlay_quads,
                x,
                y,
                panel_w,
                panel_h,
                sw.alpha,
            );
            for i in 0..sw.rows.len() {
                if i == sw.selected {
                    continue;
                }
                let hp = sw.hover_p.get(i).copied().unwrap_or(0.0);
                if hp > 0.001 {
                    overlay_quads.push(QuadInstance {
                        pos: [x, y + 40.0 + i as f32 * 28.0],
                        size: [panel_w, 28.0],
                        color: self.theme.hover_color(sw.alpha * hp),
                    });
                }
            }
            if sw.selected < sw.rows.len() {
                let sel_slide = clamped_sel_slide(sw.sel_y, sw.selected, sw.rows.len());
                overlay_quads.push(QuadInstance {
                    pos: [x, y + 40.0 + sel_slide * 28.0],
                    size: [panel_w, 28.0],
                    color: self.theme.sel_color(sw.alpha),
                });
            }
        }
        // `[[` link-completion popup, anchored at the caret (same
        // chrome/animation as slash, independently hit-tested).
        let mut link_popup_rect: Option<(f32, f32, f32, f32)> = None;
        if let Some(lp) = link_popup {
            let panel_w = 300.0f32.min(self.logical_width() - 16.0).max(180.0);
            let panel_h = 48.0 + lp.rows.len() as f32 * 28.0;
            let (caret_x, caret_y, caret_h) = self.caret_screen_pos(doc.cursor()).unwrap_or((
                base_x,
                content_top,
                self.body_line_px(),
            ));
            let x = caret_x.clamp(8.0, (self.logical_width() - panel_w - 8.0).max(8.0));
            let mut y = caret_y + caret_h + 4.0 + lp.y_offset;
            if y + panel_h > self.logical_height() - STATUS_H - 8.0 {
                y = (caret_y - panel_h - 4.0).max(TOOLBAR_H + 4.0);
            }
            link_popup_rect = Some((x, y, panel_w, panel_h));
            self.push_popup_panel(
                shadow_quads,
                overlay_quads,
                x,
                y,
                panel_w,
                panel_h,
                lp.alpha,
            );
            for i in 0..lp.rows.len() {
                if i == lp.selected {
                    continue;
                }
                let hp = lp.hover_p.get(i).copied().unwrap_or(0.0);
                if hp > 0.001 {
                    overlay_quads.push(QuadInstance {
                        pos: [x, y + 40.0 + i as f32 * 28.0],
                        size: [panel_w, 28.0],
                        color: self.theme.hover_color(lp.alpha * hp),
                    });
                }
            }
            if lp.selected < lp.rows.len() {
                let sel_slide = clamped_sel_slide(lp.sel_y, lp.selected, lp.rows.len());
                overlay_quads.push(QuadInstance {
                    pos: [x, y + 40.0 + sel_slide * 28.0],
                    size: [panel_w, 28.0],
                    color: self.theme.sel_color(lp.alpha),
                });
            }
        }
        // Link hover preview card, anchored under the link rect.
        let mut link_preview_rect: Option<(f32, f32, f32, f32)> = None;
        if let Some(lp) = link_preview {
            let panel_w = 340.0f32.min(self.logical_width() - 16.0).max(200.0);
            let panel_h = if lp.database.is_some() {
                178.0
            } else {
                20.0 + lp.lines.len() as f32 * 20.0
            };
            let x =
                lp.x.clamp(8.0, (self.logical_width() - panel_w - 8.0).max(8.0));
            let mut y = lp.y + 6.0 + lp.y_offset;
            if y + panel_h > self.logical_height() - STATUS_H - 8.0 {
                y = (lp.y - panel_h - 6.0).max(TOOLBAR_H + 4.0);
            }
            link_preview_rect = Some((x, y, panel_w, panel_h));
            self.push_popup_panel(
                shadow_quads,
                overlay_quads,
                x,
                y,
                panel_w,
                panel_h,
                lp.alpha,
            );
            if lp.broken {
                overlay_quads.push(QuadInstance {
                    pos: [x, y],
                    size: [panel_w, 2.0],
                    color: self.theme.danger4(lp.alpha),
                });
            }
        }
        // Settings is a standalone floating card filling the work area.
        let mut settings_rect: Option<(f32, f32, f32, f32)> = None;
        if let Some(sv) = settings {
            let x = if sidebar.open {
                sidebar.width + CARD_GAP
            } else {
                CARD_GAP
            };
            let right_edge = self.logical_width()
                - if right.open {
                    right.width + CARD_GAP
                } else {
                    CARD_GAP
                };
            let (page_x, page_y, page_w, page_h) = (
                x,
                TOOLBAR_H,
                (right_edge - x).max(0.0),
                (self.logical_height() - CARD_GAP - TOOLBAR_H).max(0.0),
            );
            let settings_column_width = 720.0f32.min((page_w - 2.0 * MARGIN_LEFT).max(100.0));
            let settings_base_x =
                page_x + ((page_w - settings_column_width) / 2.0).max(MARGIN_LEFT);
            let settings_content_top = page_y + MARGIN_TOP;
            if self.backdrop_on() {
                self.pending_rounded_frost.push(RoundedQuadInstance {
                    pos: [page_x, page_y],
                    size: [page_w, page_h],
                    color: self.theme.raised4(sv.alpha),
                    border_color: self.theme.border4(sv.alpha),
                    radius: CARD_RADIUS,
                    border_width: CARD_BORDER_W,
                    _pad: [0.0, 0.0],
                });
            } else {
                self.pending_card_quads.push(RoundedQuadInstance {
                    pos: [page_x, page_y],
                    size: [page_w, page_h],
                    color: self.theme.panel4(sv.alpha),
                    border_color: [0.0; 4],
                    radius: CARD_RADIUS,
                    border_width: 0.0,
                    _pad: [0.0, 0.0],
                });
            }
            self.pending_card_borders.push(RoundedQuadInstance {
                pos: [page_x, page_y],
                size: [page_w, page_h],
                color: [0.0; 4],
                border_color: self.theme.border4(sv.alpha),
                radius: CARD_RADIUS,
                border_width: CARD_BORDER_W,
                _pad: [0.0, 0.0],
            });
            for (i, _) in sv.rows.iter().enumerate() {
                if i < sv.first_row || i == sv.selected {
                    continue;
                }
                let hp = sv.hover_p.get(i).copied().unwrap_or(0.0);
                if hp <= 0.001 {
                    continue;
                }
                let y =
                    settings_content_top + 56.0 + (i - sv.first_row) as f32 * 34.0 + sv.y_offset;
                if y > page_y + page_h - 30.0 {
                    break;
                }
                quads.push(QuadInstance {
                    pos: [settings_base_x, y],
                    size: [settings_column_width, 30.0],
                    color: self.theme.hover_color(sv.alpha * hp),
                });
            }
            if sv.selected < sv.rows.len() {
                let sel_slide = clamped_sel_slide(sv.sel_y, sv.selected, sv.rows.len());
                let y = settings_content_top
                    + 56.0
                    + (sel_slide - sv.first_row as f32) * 34.0
                    + sv.y_offset;
                quads.push(QuadInstance {
                    pos: [settings_base_x, y],
                    size: [settings_column_width, 30.0],
                    color: self.theme.sel_color(sv.alpha),
                });
            }
            if let Some((brow, level)) = sv.blur
                && brow < sv.rows.len()
            {
                let track_w = 120.0;
                let track_x = settings_base_x + settings_column_width - 12.0 - track_w;
                let row_y =
                    settings_content_top + 56.0 + (brow - sv.first_row) as f32 * 34.0 + sv.y_offset;
                let track_y = row_y + 15.0;
                let frac = level.clamp(0.0, 1.0);
                self.last_blur_slider = Some((track_x, row_y, track_w, 34.0));
                quads.push(QuadInstance {
                    pos: [track_x, track_y],
                    size: [track_w, 4.0],
                    color: self.theme.border4(sv.alpha),
                });
                if frac > 0.0 {
                    quads.push(QuadInstance {
                        pos: [track_x, track_y],
                        size: [track_w * frac, 4.0],
                        color: self.theme.accent4(sv.alpha),
                    });
                }
                let kx = track_x + track_w * frac;
                quads.push(QuadInstance {
                    pos: [kx - 3.0, track_y - 5.0],
                    size: [6.0, 14.0],
                    color: self.theme.raised4(sv.alpha),
                });
            }
            settings_rect = Some((page_x, page_y, page_w, page_h));
        }
        self.last_settings_rect = settings_rect;
        // Home screen is a standalone floating card filling the work area.
        let home_rect = home.and_then(|hv| {
            let x = if sidebar.open {
                sidebar.width + CARD_GAP
            } else {
                CARD_GAP
            };
            let right_edge = self.logical_width()
                - if right.open {
                    right.width + CARD_GAP
                } else {
                    CARD_GAP
                };
            let rect = (
                x,
                TOOLBAR_H,
                (right_edge - x).max(0.0),
                (self.logical_height() - CARD_GAP - TOOLBAR_H).max(0.0),
            );
            if self.backdrop_on() {
                self.pending_rounded_frost.push(RoundedQuadInstance {
                    pos: [rect.0, rect.1],
                    size: [rect.2, rect.3],
                    color: self.theme.panel4(1.0),
                    border_color: self.theme.border4(1.0),
                    radius: CARD_RADIUS,
                    border_width: CARD_BORDER_W,
                    _pad: [0.0, 0.0],
                });
            } else {
                self.pending_card_quads.push(RoundedQuadInstance {
                    pos: [rect.0, rect.1],
                    size: [rect.2, rect.3],
                    color: self.theme.panel4(1.0),
                    border_color: [0.0; 4],
                    radius: CARD_RADIUS,
                    border_width: 0.0,
                    _pad: [0.0, 0.0],
                });
            }
            self.pending_card_borders.push(RoundedQuadInstance {
                pos: [rect.0, rect.1],
                size: [rect.2, rect.3],
                color: [0.0; 4],
                border_color: self.theme.border4(1.0),
                radius: CARD_RADIUS,
                border_width: CARD_BORDER_W,
                _pad: [0.0, 0.0],
            });
            self.draw_home(hv, rect, quads, media_instances, media_draws, text_specs)
        });
        self.last_home_rect = home_rect;
        // Emoji picker popup (centered, like the switcher).
        let mut emoji_rect: Option<(f32, f32, f32, f32)> = None;
        if let Some(ev) = emoji {
            let panel_w = (EMOJI_COLS as f32 * 40.0 + 24.0)
                .min(self.logical_width() - 16.0)
                .max(200.0);
            let panel_h = 40.0 + EMOJI_VISIBLE_ROWS as f32 * 40.0 + 12.0;
            let panel_x = ((self.logical_width() - panel_w) / 2.0).max(8.0);
            let panel_y = 80.0 + ev.y_offset;
            self.push_popup_panel(
                shadow_quads,
                overlay_quads,
                panel_x,
                panel_y,
                panel_w,
                panel_h,
                ev.alpha,
            );
            if !ev.cells.is_empty() {
                let cell_pos = |idx: usize| -> (f32, f32) {
                    let col = (idx % EMOJI_COLS) as f32;
                    let row = (idx / EMOJI_COLS) as f32;
                    (
                        panel_x + 12.0 + col * 40.0 + 2.0,
                        panel_y + 40.0 + row * 40.0 + 2.0,
                    )
                };
                let sel_cell = ev.sel_frac.round().clamp(0.0, (ev.cells.len() - 1) as f32) as usize;
                for (idx, _) in ev.cells.iter().enumerate() {
                    if idx == sel_cell {
                        continue;
                    }
                    let hp = ev.hover_p.get(idx).copied().unwrap_or(0.0);
                    if hp > 0.001 {
                        let (cx, cy) = cell_pos(idx);
                        overlay_quads.push(QuadInstance {
                            pos: [cx, cy],
                            size: [36.0, 36.0],
                            color: self.theme.hover_color(ev.alpha * hp),
                        });
                    }
                }
                // Highlight pinned to the selected cell (nearest
                // cell to the spring value): interpolating between
                // cells would leave it straddling cells mid-flight,
                // misaligned with the glyph in both directions.
                let (sx, sy) = cell_pos(sel_cell);
                overlay_quads.push(QuadInstance {
                    pos: [sx, sy],
                    size: [36.0, 36.0],
                    color: self.theme.sel_color(ev.alpha),
                });
            }
            emoji_rect = Some((panel_x, panel_y, panel_w, panel_h));
        }
        // Block gutter context menu (anchored at the gutter icon),
        // with its "Turn into" submenu flying out to the side.
        if let Some(menu) = block_menu {
            let panel_w = 248.0f32.min(self.logical_width() - 16.0).max(180.0);
            let row_h = 28.0;
            let panel_h = 8.0 + menu.items.len() as f32 * row_h + 4.0;
            let x = menu
                .anchor_x
                .clamp(8.0, (self.logical_width() - panel_w - 8.0).max(8.0));
            let mut y = menu.anchor_y + menu.y_offset;
            if y + panel_h > self.logical_height() - STATUS_H - 8.0 {
                y = (menu.anchor_y - panel_h + menu.y_offset).max(TOOLBAR_H + 4.0);
            }
            self.push_popup_panel(
                shadow_quads,
                overlay_quads,
                x,
                y,
                panel_w,
                panel_h,
                menu.alpha,
            );
            for i in 0..menu.items.len() {
                if i == menu.selected {
                    continue;
                }
                let hp = menu.hover_p.get(i).copied().unwrap_or(0.0);
                if hp > 0.001 {
                    overlay_quads.push(QuadInstance {
                        pos: [x, y + 4.0 + i as f32 * row_h],
                        size: [panel_w, row_h],
                        color: self.theme.hover_color(menu.alpha * hp),
                    });
                }
            }
            if menu.selected < menu.items.len() {
                let sel_slide = clamped_sel_slide(menu.sel_y, menu.selected, menu.items.len());
                overlay_quads.push(QuadInstance {
                    pos: [x, y + 4.0 + sel_slide * row_h],
                    size: [panel_w, row_h],
                    color: self
                        .theme
                        .sel_color(menu.alpha * if menu.submenu.is_some() { 0.35 } else { 1.0 }),
                });
            }
            for (i, item) in menu.items.iter().enumerate() {
                let ry = y + 4.0 + i as f32 * row_h;
                if item.separator_before && i > 0 {
                    overlay_quads.push(QuadInstance {
                        pos: [x + 10.0, ry],
                        size: [panel_w - 20.0, 1.0],
                        color: self.theme.border4(0.35 * menu.alpha),
                    });
                }
                if item.has_submenu {
                    self.push_icon(
                        "chevron-right",
                        &self.theme.icon.clone(),
                        x + panel_w - 26.0,
                        ry + 6.0,
                        16.0,
                        menu.alpha,
                        overlay_media_instances,
                        overlay_media_draws,
                    );
                }
            }
            self.last_block_menu_panels.0 = Some((x, y, panel_w, panel_h));
            if let Some(sub) = &menu.submenu {
                let sub_w = 204.0f32.min(self.logical_width() - 16.0).max(160.0);
                let sub_h = 8.0 + sub.visible as f32 * row_h + 4.0;
                let parent_top = y + 4.0 + menu.selected as f32 * row_h;
                let mut sx = x + panel_w + 4.0;
                if sx + sub_w > self.logical_width() - 8.0 {
                    sx = (x - sub_w - 4.0).max(8.0);
                }
                // Align the submenu's first row exactly with the
                // parent row (rows start 4px below the panel top on
                // both panels, so shift the panel up by that padding).
                let sy = (parent_top - 4.0).clamp(
                    TOOLBAR_H + 4.0,
                    (self.logical_height() - STATUS_H - sub_h - 8.0).max(TOOLBAR_H + 4.0),
                );
                self.push_popup_panel(shadow_quads, overlay_quads, sx, sy, sub_w, sub_h, sub.alpha);
                for (i, _) in sub
                    .items
                    .iter()
                    .enumerate()
                    .skip(sub.start)
                    .take(sub.visible)
                {
                    if i == sub.selected {
                        continue;
                    }
                    let hp = sub.hover_p.get(i).copied().unwrap_or(0.0);
                    if hp > 0.001 {
                        overlay_quads.push(QuadInstance {
                            pos: [sx, sy + 4.0 + (i - sub.start) as f32 * row_h],
                            size: [sub_w, row_h],
                            color: self.theme.hover_color(sub.alpha * hp),
                        });
                    }
                }
                if sub.selected < sub.items.len() {
                    let sel_slide = clamped_sel_slide(sub.sel_y, sub.selected, sub.items.len());
                    let rel = (sel_slide - sub.start as f32).clamp(0.0, (sub.visible - 1) as f32);
                    overlay_quads.push(QuadInstance {
                        pos: [sx, sy + 4.0 + rel * row_h],
                        size: [sub_w, row_h],
                        color: self.theme.sel_color(sub.alpha),
                    });
                }
                for (i, item) in sub
                    .items
                    .iter()
                    .enumerate()
                    .skip(sub.start)
                    .take(sub.visible)
                {
                    if item.checked {
                        self.push_icon(
                            "check",
                            &self.theme.icon.clone(),
                            sx + 10.0,
                            sy + 4.0 + (i - sub.start) as f32 * row_h + 6.0,
                            16.0,
                            sub.alpha,
                            overlay_media_instances,
                            overlay_media_draws,
                        );
                    }
                }
                self.last_block_menu_panels.1 = Some((sx, sy, sub_w, sub_h));
            }
        }
        // Font dropdown popup: right-aligned under its settings row's
        // value, growing downward from the row (flipping above it
        // when there is no room below).
        let mut font_dropdown_rect: Option<(f32, f32, f32, f32)> = None;
        if let Some(sv) = settings
            && let Some(dd) = &sv.dropdown
        {
            let (page_x, page_y, page_w, page_h) =
                settings_rect.unwrap_or((base_x, content_top, column_width, 0.0));
            let settings_column_width = 720.0f32.min((page_w - 2.0 * MARGIN_LEFT).max(100.0));
            let settings_base_x =
                page_x + ((page_w - settings_column_width) / 2.0).max(MARGIN_LEFT);
            let settings_content_top = page_y + MARGIN_TOP;
            let panel_w = settings_column_width.min(420.0);
            let full_h = dd.options.len() as f32 * 24.0 + 8.0;
            let x = settings_base_x + settings_column_width - panel_w;
            let row_top = settings_content_top
                + 56.0
                + dd.row_index.saturating_sub(sv.first_row) as f32 * 34.0
                + sv.y_offset;
            let row_bottom = row_top + 34.0;
            let page_bottom = page_y + page_h;
            let drawn_h = full_h * dd.grow.clamp(0.0, 1.2);
            let y = if row_bottom + 4.0 + full_h <= page_bottom - 8.0 {
                row_bottom + 4.0
            } else {
                (row_top - 4.0 - drawn_h).max(page_y + 4.0)
            };
            let alpha = sv.alpha * dd.alpha.clamp(0.0, 1.0);
            self.push_popup_panel(shadow_quads, overlay_quads, x, y, panel_w, drawn_h, alpha);
            for i in 0..dd.options.len() {
                if i == dd.selected_in_window {
                    continue;
                }
                let oy = y + 4.0 + i as f32 * 24.0;
                if oy + 24.0 > y + drawn_h {
                    break;
                }
                let hp = dd.hover_p.get(i).copied().unwrap_or(0.0);
                if hp > 0.001 {
                    overlay_quads.push(QuadInstance {
                        pos: [x, oy],
                        size: [panel_w, 24.0],
                        color: self.theme.hover_color(alpha * hp),
                    });
                }
            }
            if dd.selected_in_window < dd.options.len()
                && 4.0
                    + clamped_sel_slide(dd.sel_y, dd.selected_in_window, dd.options.len()) * 24.0
                    + 24.0
                    <= drawn_h
            {
                overlay_quads.push(QuadInstance {
                    pos: [
                        x,
                        y + 4.0
                            + clamped_sel_slide(dd.sel_y, dd.selected_in_window, dd.options.len())
                                * 24.0,
                    ],
                    size: [panel_w, 24.0],
                    color: self.theme.sel_color(alpha),
                });
            }
            font_dropdown_rect = Some((x, y, panel_w, drawn_h));
        }
        // Toolbar bottom border rides the overlay pass (above
        // the bar frost), like the status bar's border/gear.

        (
            slash_rect,
            settings_rect,
            emoji_rect,
            font_dropdown_rect,
            switcher_rect,
            link_popup_rect,
            link_preview_rect,
            home_rect,
            doc_quad_range,
            doc_media,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        doc: &Document,
        inactive_panes: &[PaneDocView<'_>],
        sidebar: &SidebarView,
        right: &RightPanelView,
        toolbar: &ToolbarView,
        switcher: Option<&SwitcherView>,
        slash: Option<&SlashView>,
        link_popup: Option<&LinkPopupView>,
        link_preview: Option<&LinkPreviewView>,
        database: Option<&DatabaseView>,
        settings: Option<&SettingsView>,
        home: Option<&HomeView>,
        emoji: Option<&EmojiView>,
        block_menu: Option<&BlockMenuView>,
        status: &StatusView,
        table_focus: Option<&TableFocusView>,
        header: Option<&HeaderView>,
        column_hover: Option<(usize, usize)>,
        unsaved_warning: bool,
        save_all_visible: bool,
        mouse_pos: (f32, f32),
        ruled_lines: bool,
        line_numbers: bool,
    ) {
        if self.backdrop.poll(&self.device, &self.queue) {
            self.scene_epoch += 1;
        }
        self.show_line_numbers = line_numbers;
        if unsaved_warning {
            self.unsaved_save_all_visible = save_all_visible;
        }
        self.unsaved_dialog_alpha
            .retarget(if unsaved_warning { 1.0 } else { 0.0 });
        let now = Instant::now();
        let dt = now
            .duration_since(self.unsaved_dialog_step_at)
            .as_secs_f32();
        self.unsaved_dialog_step_at = now;
        self.unsaved_dialog_alpha.step(dt.min(0.05));
        let unsaved_alpha = self.unsaved_dialog_alpha.value.clamp(0.0, 1.0);
        let dialog_visible = unsaved_warning || unsaved_alpha > 0.01;
        let save_all_visible = save_all_visible || self.unsaved_save_all_visible;
        let unsaved_hover = if unsaved_warning {
            self.unsaved_dialog_at_point(mouse_pos.0, mouse_pos.1)
                .unwrap_or(u8::MAX)
        } else {
            u8::MAX
        };
        self.poll_decoded_media();
        self.last_table_focus = table_focus.cloned();
        if self.backdrop.transitioning() || self.delete_dialog_animating() {
            // Crossfade / delete modal animation in progress: force
            // full renders so the blend animates smoothly instead of
            // freezing on the cached scene.
            self.scene_epoch += 1;
        }
        let show_doc = database.is_none() && settings.is_none() && home.is_none();
        // Field-caret raw positions are rebuilt by this frame's
        // draw; clear up front so fast-path frames (which skip
        // the draw sections) can't leave stale samples behind.
        self.last_title_caret_screen = None;
        self.last_meta_caret_screen = None;
        self.last_rename_caret_screen = None;
        self.last_switcher_caret_screen = None;
        self.last_emoji_caret_screen = None;
        self.last_db_caret_screen = None;
        // Exactly one caret on screen: while any non-document
        // text input is being edited (title, meta, sidebar
        // rename, switcher, emoji), the document caret hides and
        // only that field's caret shows. Table-cell editing is
        // exempt — its caret IS the document caret, redirected
        // to the cell. Slash/link popups edit document text, so
        // they keep the document caret.
        let hide_doc_caret = header.is_some_and(|hv| hv.title_edit.is_some())
            || switcher.is_some()
            || emoji.is_some()
            || sidebar.focused
            || right.focused
            || sidebar.rows.iter().any(|row| row.caret.is_some())
            || right.rows.iter().any(|row| row.caret.is_some());
        let show_doc_selection = show_doc && !hide_doc_caret && !sidebar.focused && !right.focused;
        let mut pane_signature = 0xcbf29ce484222325u64;
        for pane in inactive_panes {
            pane_signature ^= pane.id;
            pane_signature = pane_signature.wrapping_mul(0x100000001b3);
            pane_signature ^= pane.doc.revision();
            pane_signature = pane_signature.wrapping_mul(0x100000001b3);
            pane_signature ^= pane.scroll.to_bits() as u64;
            pane_signature = pane_signature.wrapping_mul(0x100000001b3);
            let cursor = pane.doc.cursor();
            pane_signature ^= cursor.block_index as u64;
            pane_signature = pane_signature.wrapping_mul(0x100000001b3);
            pane_signature ^= cursor.byte_offset as u64;
            pane_signature = pane_signature.wrapping_mul(0x100000001b3);
            if let Some((top, column)) = cursor.column {
                pane_signature ^= ((top as u64) << 32) ^ column as u64;
            }
            pane_signature ^= matches!(pane.caret_style, CaretStyle::Block) as u64;
            pane_signature ^= (pane.caret_after as u64) << 1;
            pane_signature = pane_signature.wrapping_mul(0x100000001b3);
            pane_signature ^= pane
                .title
                .bytes()
                .fold(0u64, |h, b| h.wrapping_mul(0x100000001b3) ^ u64::from(b));
            for tag in pane.tags {
                pane_signature ^= tag
                    .bytes()
                    .fold(0u64, |h, b| h.wrapping_mul(0x100000001b3) ^ u64::from(b));
                pane_signature = pane_signature.wrapping_mul(0x100000001b3);
            }
            if let Some(id) = pane.cover_id {
                pane_signature ^= id
                    .bytes()
                    .fold(0u64, |h, b| h.wrapping_mul(0x100000001b3) ^ u64::from(b));
            }
            pane_signature ^= pane.cover_focal_x.to_bits() as u64;
            pane_signature ^= (pane.cover_focal_y.to_bits() as u64).rotate_left(13);
            pane_signature ^= (pane.cover_zoom.to_bits() as u64).rotate_left(27);
            pane_signature ^=
                ((pane.cover_anim.clamp(0.0, 1.0) * 512.0).round() as i64 as u64).rotate_left(41);
            if let Some(trim) = pane.cover_trim {
                for value in trim {
                    pane_signature ^= value.to_bits() as u64;
                    pane_signature = pane_signature.wrapping_mul(0x100000001b3);
                }
            }
            let mut source_ids: Vec<_> = pane.source_blocks.iter().collect();
            source_ids.sort();
            for id in source_ids {
                pane_signature ^= id
                    .bytes()
                    .fold(0u64, |h, b| h.wrapping_mul(0x100000001b3) ^ u64::from(b));
                pane_signature = pane_signature.wrapping_mul(0x100000001b3);
            }
        }
        if pane_signature != self.pane_content_signature {
            self.pane_content_signature = pane_signature;
            self.scene_epoch = self.scene_epoch.wrapping_add(1);
        }
        let sidebar_width = if sidebar.open { sidebar.width } else { 0.0 };
        let right_width = if right.open { right.width } else { 0.0 };
        if self
            .insert_flash
            .is_some_and(|(_, _, _, t)| t.elapsed().as_secs_f32() >= 0.3)
        {
            self.insert_flash = None;
        }
        // Fast path: the scene is unchanged since the last full render
        // (same revision/selection/scroll/size/views), so just blit the
        // cached scene texture and draw the caret where it is now.
        let key = self.scene_key(
            doc,
            sidebar,
            right,
            toolbar,
            switcher,
            slash,
            link_popup,
            link_preview,
            database,
            settings,
            home,
            emoji,
            block_menu,
            status,
            header,
            column_hover,
            table_focus,
            unsaved_warning,
            save_all_visible,
            unsaved_alpha,
            unsaved_hover,
            ruled_lines,
            line_numbers,
        );
        if self.scene_texture.is_some()
            && self.scene_key == Some(key.clone())
            && let Some(caret) = self.caret_quad_at(doc.cursor())
        {
            // Caret reveal now animates via the app-side scroll
            // spring (offset changes bust the scene key above),
            // so a key match here needs no reveal adjustment.
            self.present_cached(caret, show_doc && !hide_doc_caret);
            return;
        }
        // Centered document column within the space between panels.
        let active_rect = self
            .active_pane_id
            .and_then(|id| self.pane_rects.iter().find(|p| p.0 == id))
            .copied();
        let (pane_left, pane_top, pane_width, _pane_height) =
            active_rect.map(|(_, x, y, w, h)| (x, y, w, h)).unwrap_or((
                sidebar_width,
                TOOLBAR_H,
                (self.logical_width() - sidebar_width - right_width).max(200.0),
                self.logical_height() - TOOLBAR_H - STATUS_H,
            ));
        let avail_w = pane_width.max(120.0);
        let column_width = 720.0f32.min((avail_w - 2.0 * MARGIN_LEFT).max(100.0));
        let base_x = pane_left + ((avail_w - column_width) / 2.0).max(MARGIN_LEFT);
        let content_top = pane_top + MARGIN_TOP;
        self.last_base_x = base_x;
        self.last_column_width = column_width;
        self.last_left_divider_x = sidebar.open.then_some(sidebar.width);
        self.last_right_divider_x = right.open.then_some(self.logical_width() - right.width);
        self.viewport.update(
            &self.queue,
            Resolution {
                width: self.config.width,
                height: self.config.height,
            },
        );

        // Drop cached buffers for blocks that no longer exist.
        let mut live_ids: HashSet<&str> = doc.flat_blocks().iter().map(|b| b.id.as_str()).collect();
        for pane in inactive_panes {
            live_ids.extend(pane.doc.flat_blocks().iter().map(|b| b.id.as_str()));
        }
        self.buffer_cache.retain(|id, _| {
            // Plain block buffers are keyed by block id; table-cell
            // buffers by "<id>:table:<row>:<col>".
            live_ids.contains(id.as_str())
                || id
                    .split(':')
                    .next()
                    .is_some_and(|owner| live_ids.contains(owner))
        });

        let layout = self.layout_document(
            doc,
            &LayoutCtx {
                base_x,
                column_width,
                content_top,
                show_doc,
                header,
                surface_left: pane_left,
                surface_top: pane_top,
                surface_width: pane_width.max(0.0),
                surface_height: _pane_height.max(0.0),
                active_cursor: Some(doc.cursor()),
                path_prefix: None,
                equation_numbers: None,
                shaped_ids: None,
            },
        );
        let laid_out = layout.laid_out;
        let prefix_buffers = layout.prefix_buffers;
        let table_buffers = layout.table_buffers;
        let code_labels = layout.code_labels;
        let caret_pos = layout.caret_pos;
        let caret_height = layout.caret_height;
        let prefix_icons = layout.prefix_icons;
        let scroll = layout.scroll;
        let header_layout = layout.header;
        let separators = layout.separators;
        let group_rects = layout.group_rects;
        let view_top = layout.view_top;
        let view_bottom = layout.view_bottom;
        let active_frame_blocks = std::mem::take(&mut self.frame_blocks);
        let active_frame_lines = std::mem::take(&mut self.frame_lines);
        let active_content_height = self.content_height;
        let active_scroll = self.scroll_offset;
        let active_scroll_seen_at = self.scroll_seen_at;
        let active_scroll_seen_offset = self.scroll_seen_offset;
        let active_scroll_vel_smooth = self.scroll_vel_smooth;
        let active_caret_after = self.caret_after;
        let active_source_blocks = self.source_blocks.clone();
        let active_table_carets = std::mem::take(&mut self.table_carets);
        let active_table_sels = std::mem::take(&mut self.table_sels);
        let active_table_flashes = std::mem::take(&mut self.table_flashes);
        let mut inactive_layouts = Vec::new();
        for pane in inactive_panes {
            let Some((_, px, py, pw, ph)) = self
                .pane_rects
                .iter()
                .find(|rect| rect.0 == pane.id)
                .copied()
            else {
                continue;
            };
            self.scroll_offset = pane.scroll.max(0.0);
            self.caret_after = pane.caret_after;
            self.source_blocks = pane.source_blocks.clone();
            self.scroll_seen_at = None;
            self.scroll_seen_offset = self.scroll_offset;
            self.scroll_vel_smooth = 0.0;
            self.table_carets.clear();
            self.table_sels.clear();
            self.table_flashes.clear();
            let pane_column_width = 720.0f32.min((pw - 2.0 * MARGIN_LEFT).max(100.0));
            let pane_base_x = px + ((pw - pane_column_width) / 2.0).max(MARGIN_LEFT);
            let pane_header = HeaderView {
                title: pane.title.to_owned(),
                title_placeholder: "Untitled",
                title_edit: None,
                sel: None,
                flash: None,
                tags: pane.tags.to_vec(),
                cover_id: pane.cover_id.map(str::to_owned),
                cover_trim: pane.cover_trim,
                focal_x: pane.cover_focal_x,
                focal_y: pane.cover_focal_y,
                zoom: pane.cover_zoom,
                cover_anim: pane.cover_anim,
                hover_alpha: 0.0,
                caret_offset: (0.0, 0.0),
                caret_style: pane.caret_style,
                hover_cover: false,
                hover_title: false,
                dragging_cover: false,
                row_props: pane.row_props.clone(),
            };
            let pane_layout = self.layout_document(
                pane.doc,
                &LayoutCtx {
                    base_x: pane_base_x,
                    column_width: pane_column_width,
                    content_top: py + MARGIN_TOP,
                    show_doc: pane.database.is_none(),
                    header: Some(&pane_header),
                    surface_left: px,
                    surface_top: py,
                    surface_width: pw,
                    surface_height: ph,
                    active_cursor: Some(pane.doc.cursor()),
                    path_prefix: None,
                    equation_numbers: None,
                    shaped_ids: None,
                },
            );
            inactive_layouts.push((
                pane.id,
                pane.doc,
                pane.title,
                pane.cover_id,
                pane.caret_style,
                pane.scroll.max(0.0),
                px,
                py,
                pw,
                ph,
                pane_base_x,
                pane_column_width,
                pane_layout,
                pane.database.clone(),
                pane.row_props.clone(),
            ));
        }
        self.frame_blocks = active_frame_blocks;
        self.frame_lines = active_frame_lines;
        self.content_height = active_content_height;
        self.scroll_offset = active_scroll;
        self.scroll_seen_at = active_scroll_seen_at;
        self.scroll_seen_offset = active_scroll_seen_offset;
        self.scroll_vel_smooth = active_scroll_vel_smooth;
        self.caret_after = active_caret_after;
        self.source_blocks = active_source_blocks;
        self.table_carets = active_table_carets;
        self.table_sels = active_table_sels;
        self.table_flashes = active_table_flashes;

        // 2. Inline decorations (highlight/code backgrounds, underline,
        //    strikethrough), selection highlights, quote bars, dividers,
        //    then the caret. All are drawn behind the text.
        let mut quads: Vec<QuadInstance> = Vec::new();
        let mut page_divider_quads: Vec<QuadInstance> = Vec::new();
        let mut extra_specs: Vec<(Rc<Buffer>, f32, f32, TextBounds, Color)> = Vec::new();
        let mut media_instances: Vec<MediaQuad> = Vec::new();
        let mut media_draws: Vec<(String, usize)> = Vec::new();
        let mut overlay_quads: Vec<QuadInstance> = Vec::new();
        let mut overlay_media_instances: Vec<MediaQuad> = Vec::new();
        let mut overlay_media_draws: Vec<(String, usize)> = Vec::new();
        let mut shadow_quads: Vec<QuadInstance> = Vec::new();
        let mut fade_instances: Vec<QuadInstance> = Vec::new();
        let mut cover_instance_idx: Option<usize> = None;
        let mut cover_fade_idx: Option<usize> = None;
        let mut cover_att_id: Option<String> = None;
        let mut cover_vis_rect: Option<(f32, f32, f32, f32)> = None;
        self.last_link_hits.clear();
        let table_focus_arg = self.last_table_focus.clone();
        let (
            slash_rect,
            settings_rect,
            emoji_rect,
            font_dropdown_rect,
            switcher_rect,
            link_popup_rect,
            link_preview_rect,
            _home_rect,
            doc_quad_range,
            doc_media,
        ) = self.draw_frame_quads(
            doc,
            show_doc_selection,
            &laid_out,
            sidebar,
            right,
            switcher,
            toolbar,
            slash,
            link_popup,
            link_preview,
            database,
            settings,
            home,
            emoji,
            block_menu,
            &prefix_icons,
            table_focus_arg.as_ref(),
            base_x,
            column_width,
            content_top,
            content_top + header_layout.as_ref().map_or(0.0, |hl| hl.height + 8.0),
            scroll,
            view_top,
            view_bottom,
            &mut quads,
            &mut media_instances,
            &mut media_draws,
            &mut overlay_quads,
            &mut overlay_media_instances,
            &mut overlay_media_draws,
            &mut shadow_quads,
            ruled_lines,
            line_numbers,
            mouse_pos,
            &mut extra_specs,
        );
        let mut doc_media = doc_media;
        let mut inactive_cover_fades = HashMap::new();
        let mut inactive_cover_draws: Vec<(String, usize, (u32, u32, u32, u32))> = Vec::new();
        let mut pane_doc_ranges = vec![(
            doc_quad_range,
            pane_scissor_rect(
                pane_left,
                pane_top,
                pane_width,
                _pane_height,
                self.scale,
                self.config.width,
                self.config.height,
            ),
        )];
        let mut inactive_media_scissors = HashMap::new();
        for (
            _id,
            _pane_doc,
            _title,
            cover_id,
            _caret_style,
            pane_scroll,
            px,
            py,
            pw,
            ph,
            _pane_base_x,
            _pane_column_width,
            pane_layout,
            inactive_db,
            inactive_row_props,
        ) in &inactive_layouts
        {
            if settings.is_some() {
                continue;
            }
            let start = quads.len();
            let clip = pane_scissor_rect(
                *px,
                *py,
                *pw,
                *ph,
                self.scale,
                self.config.width,
                self.config.height,
            );
            if let Some(header_layout) = &pane_layout.header {
                let text_bounds = TextBounds {
                    left: clip.0 as i32,
                    top: clip.1 as i32,
                    right: clip.0.saturating_add(clip.2) as i32,
                    bottom: clip.1.saturating_add(clip.3) as i32,
                };
                // Render row-page properties block on unfocused row pages so
                // focused and unfocused pages always look identical.
                if let (Some(rp_top), Some(rp)) = (header_layout.row_props_top, inactive_row_props)
                {
                    let row_h = 30.0_f32;
                    let key_w = 148.0_f32.min(*_pane_column_width * 0.4);
                    let val_x = *_pane_base_x + key_w + 8.0;
                    let val_w = (*_pane_column_width - key_w - 12.0).max(80.0);
                    let ui_f = self.ui_font.clone();
                    for (idx, item) in rp.items.iter().enumerate() {
                        let ry = rp_top + idx as f32 * row_h - *pane_scroll;
                        if ry + row_h < *py || ry > *py + *ph {
                            continue;
                        }
                        let glyph = crate::app_database::property_kind_glyph(&item.kind);
                        let key_label = format!("{glyph}  {}", item.name);
                        let kbuf =
                            self.label_buffer(&key_label, 13.5, self.theme.muted_color(), &ui_f);
                        extra_specs.push((
                            kbuf,
                            *_pane_base_x,
                            ry + 5.0,
                            text_bounds,
                            self.theme.muted_color(),
                        ));
                        if item.kind == "status" && !item.display.is_empty() {
                            let pill_c = match item.display.to_ascii_lowercase().as_str() {
                                "done" | "complete" | "completed" => [0.22, 0.65, 0.38, 0.24],
                                "in progress" | "doing" | "active" => self.theme.accent4(0.24),
                                _ => self.theme.raised4(0.85),
                            };
                            let pw = (item.display.len() as f32 * 7.5 + 22.0)
                                .min(val_w)
                                .max(48.0);
                            Self::push_rounded_rect(
                                &mut quads,
                                val_x,
                                ry + 4.0,
                                pw,
                                22.0,
                                11.0,
                                pill_c,
                            );
                            let vbuf = self.label_buffer(
                                &item.display,
                                13.0,
                                self.theme.text_color(),
                                &ui_f,
                            );
                            extra_specs.push((
                                vbuf,
                                val_x + 10.0,
                                ry + 6.0,
                                text_bounds,
                                self.theme.text_color(),
                            ));
                        } else {
                            let (disp, col) = if item.display.is_empty() {
                                ("Empty", self.theme.muted_color())
                            } else {
                                (item.display.as_str(), self.theme.text_color())
                            };
                            let vbuf = self.label_buffer(disp, 13.5, col, &ui_f);
                            extra_specs.push((vbuf, val_x, ry + 5.0, text_bounds, col));
                        }
                    }
                    let add_y = rp_top + rp.items.len() as f32 * row_h + 2.0 - *pane_scroll;
                    let abuf = self.label_buffer(
                        "+  Add a property",
                        13.0,
                        self.theme.muted_color(),
                        &ui_f,
                    );
                    extra_specs.push((
                        abuf,
                        *_pane_base_x,
                        add_y + 3.0,
                        text_bounds,
                        self.theme.muted_color(),
                    ));
                }
                // If this inactive pane holds a database page, render its live
                // table grid (minimal Table pill + header + rows + CLOSE indicator).
                if let Some(idb) = inactive_db {
                    let db_x = *_pane_base_x;
                    let db_w = (*px + *pw - db_x - 24.0).max(200.0);
                    let db_top = *py + MARGIN_TOP + header_layout.height + 8.0 - *pane_scroll;
                    let pill_h = 26.0_f32;
                    let pill_w = 84.0_f32;
                    Self::push_rounded_rect(
                        &mut quads,
                        db_x,
                        db_top,
                        pill_w,
                        pill_h,
                        13.0,
                        self.theme.raised4(if self.theme.light { 0.85 } else { 0.72 }),
                    );
                    self.push_icon(
                        "table",
                        &self.theme.icon.clone(),
                        db_x + 11.0,
                        db_top + 6.0,
                        14.0,
                        0.9,
                        &mut media_instances,
                        &mut media_draws,
                    );
                    let mut pbuf = Buffer::new(&mut self.font_system, Metrics::new(13.5, 19.0));
                    pbuf.set_size(Some(50.0), Some(22.0));
                    pbuf.set_text(
                        "Table",
                        &Attrs::new()
                            .family(Family::Name(&self.ui_font))
                            .weight(Weight::MEDIUM)
                            .color(self.theme.text_color()),
                        Shaping::Advanced,
                        None,
                    );
                    pbuf.shape_until_scroll(&mut self.font_system, false);
                    extra_specs.push((
                        Rc::new(pbuf),
                        db_x + 30.0,
                        db_top + 3.0,
                        text_bounds,
                        self.theme.text_color(),
                    ));
                    let hdr_y = db_top + 36.0;
                    let hairline = self.theme.border4(if self.theme.light { 0.55 } else { 0.45 });
                    let hairline_soft =
                        self.theme.border4(if self.theme.light { 0.38 } else { 0.30 });
                    quads.push(QuadInstance {
                        pos: [db_x, hdr_y + TABLE_HEADER_H - 1.0],
                        size: [db_w, 1.0],
                        color: hairline,
                    });
                    let col_ws: Vec<f32> = idb
                        .columns
                        .iter()
                        .enumerate()
                        .map(|(i, _)| if i == 0 { 220.0 } else { 150.0 })
                        .collect();
                    let mut cx = db_x;
                    for (ci, (cname, ckind)) in idb.columns.iter().enumerate() {
                        let cw = col_ws[ci];
                        if cx < *px + *pw {
                            let glyph = crate::app_database::property_kind_glyph(ckind);
                            let htxt = format!("{glyph}  {cname}");
                            let mut hbuf =
                                Buffer::new(&mut self.font_system, Metrics::new(13.0, 19.0));
                            hbuf.set_size(Some((cw - 12.0).max(20.0)), Some(TABLE_HEADER_H));
                            hbuf.set_text(
                                &htxt,
                                &Attrs::new()
                                    .family(Family::Name(&self.ui_font))
                                    .color(self.theme.muted_color()),
                                Shaping::Advanced,
                                None,
                            );
                            hbuf.shape_until_scroll(&mut self.font_system, false);
                            extra_specs.push((
                                Rc::new(hbuf),
                                cx + 8.0,
                                hdr_y + 7.0,
                                text_bounds,
                                self.theme.muted_color(),
                            ));
                        }
                        cx += cw;
                    }
                    let real_rows = idb.rows.len();
                    let ghost_rows = if real_rows < DB_MIN_GHOST_ROWS {
                        DB_MIN_GHOST_ROWS - real_rows
                    } else {
                        0
                    };
                    let total_vrows = real_rows + 1 + ghost_rows;
                    for r in 0..total_vrows {
                        let ry = hdr_y + TABLE_HEADER_H + r as f32 * DB_ROW_H;
                        if idb.peeked_row_idx == Some(r) {
                            quads.push(QuadInstance {
                                pos: [db_x, ry],
                                size: [db_w, DB_ROW_H],
                                color: self.theme.accent4(0.12),
                            });
                            quads.push(QuadInstance {
                                pos: [db_x, ry],
                                size: [2.0, DB_ROW_H],
                                color: self.theme.accent4(0.9),
                            });
                        }
                        quads.push(QuadInstance {
                            pos: [db_x, ry + DB_ROW_H - 1.0],
                            size: [db_w, 1.0],
                            color: if r < real_rows {
                                hairline
                            } else {
                                hairline_soft
                            },
                        });
                        if let Some(row) = idb.rows.get(r) {
                            let mut rx = db_x;
                            for (ci, val) in row.iter().enumerate() {
                                let cw = col_ws.get(ci).copied().unwrap_or(150.0);
                                if rx < *px + *pw {
                                    let disp = if ci == 0 && val.is_empty() {
                                        "Untitled"
                                    } else {
                                        val.as_str()
                                    };
                                    let col = if ci == 0 && val.is_empty() {
                                        self.theme.muted_color()
                                    } else {
                                        self.theme.text_color()
                                    };
                                    let mut cbuf = Buffer::new(
                                        &mut self.font_system,
                                        Metrics::new(13.5, 19.0),
                                    );
                                    cbuf.set_size(Some((cw - 16.0).max(20.0)), Some(DB_ROW_H));
                                    let mut attrs = Attrs::new()
                                        .family(Family::Name(&self.ui_font))
                                        .color(col);
                                    if ci == 0 && !val.is_empty() {
                                        attrs = attrs.weight(Weight::MEDIUM);
                                    }
                                    cbuf.set_text(disp, &attrs, Shaping::Advanced, None);
                                    cbuf.shape_until_scroll(&mut self.font_system, false);
                                    extra_specs.push((
                                        Rc::new(cbuf),
                                        rx + 8.0,
                                        ry + 8.0,
                                        text_bounds,
                                        col,
                                    ));
                                }
                                rx += cw;
                            }
                        } else if r == real_rows {
                            let mut nbuf =
                                Buffer::new(&mut self.font_system, Metrics::new(13.0, 19.0));
                            nbuf.set_size(Some(140.0), Some(DB_ROW_H));
                            nbuf.set_text(
                                "+  New page",
                                &Attrs::new()
                                    .family(Family::Name(&self.ui_font))
                                    .color(self.theme.muted_color()),
                                Shaping::Advanced,
                                None,
                            );
                            nbuf.shape_until_scroll(&mut self.font_system, false);
                            extra_specs.push((
                                Rc::new(nbuf),
                                db_x + 8.0,
                                ry + 8.0,
                                text_bounds,
                                self.theme.muted_color(),
                            ));
                        }
                    }
                    let mut sx = db_x;
                    for &cw in &col_ws {
                        sx += cw;
                        if sx < *px + *pw {
                            quads.push(QuadInstance {
                                pos: [sx, hdr_y + TABLE_HEADER_H],
                                size: [1.0, total_vrows as f32 * DB_ROW_H],
                                color: hairline_soft,
                            });
                        }
                    }
                }
                if let (Some(cover), Some(att_id)) = (header_layout.cover.as_ref(), cover_id)
                    && cover.height > 0.5
                    && self.media_textures.contains_key(*att_id)
                {
                    let screen_top = cover.top - *pane_scroll;
                    let media_index = media_instances.len();
                    media_instances.push(MediaQuad {
                        pos: [cover.x0, screen_top],
                        size: [cover.width, cover.height],
                        uv_offset: cover.uv_offset,
                        uv_scale: cover.uv_scale,
                        tint: [1.0, 1.0, 1.0, 1.0],
                    });
                    media_draws.push(((*att_id).to_owned(), media_index));
                    doc_media.insert(media_index);
                    inactive_media_scissors.insert(media_index, clip);
                    inactive_cover_draws.push(((*att_id).to_owned(), media_index, clip));
                    let fade_index = fade_instances.len();
                    let surface = self.theme.editor_surface();
                    fade_instances.push(QuadInstance {
                        pos: [cover.x0, screen_top],
                        size: [cover.width, cover.height],
                        color: [surface[0], surface[1], surface[2], 0.55],
                    });
                    inactive_cover_fades.insert(media_index, fade_index);
                }
                extra_specs.push((
                    header_layout.title_buffer.clone(),
                    *_pane_base_x,
                    header_layout.title_top - *pane_scroll,
                    text_bounds,
                    doc_color_for(self.theme.light),
                ));
                let (copy_x, copy_y, copy_w, copy_h) = header_layout.copy_button;
                self.push_icon(
                    "copy",
                    "#A9B3C2",
                    copy_x + (copy_w - 16.0) * 0.5,
                    copy_y - *pane_scroll + (copy_h - 16.0) * 0.5,
                    16.0,
                    0.78,
                    &mut media_instances,
                    &mut media_draws,
                );
                let divider_y = header_layout.divider_y - *pane_scroll;
                if divider_y >= *py && divider_y < *py + *ph {
                    page_divider_quads.push(QuadInstance {
                        pos: [*_pane_base_x, divider_y],
                        size: [*_pane_column_width, 1.0],
                        color: self.page_divider_color(),
                    });
                }
                for tag in &header_layout.tags {
                    let screen_y = tag.y - *pane_scroll;
                    quads.push(QuadInstance {
                        pos: [tag.x, screen_y],
                        size: [tag.w, tag.h],
                        color: self.editor_palette.code_span_bg,
                    });
                    let text_w = tag
                        .buffer
                        .layout_runs()
                        .next()
                        .map(|run| run.line_w)
                        .unwrap_or(0.0);
                    let line_h = tag
                        .buffer
                        .layout_runs()
                        .next()
                        .map(|run| run.line_height)
                        .unwrap_or(16.0);
                    extra_specs.push((
                        tag.buffer.clone(),
                        tag.x + (tag.w - text_w) / 2.0,
                        screen_y + (tag.h - line_h) / 2.0,
                        text_bounds,
                        doc_color_for(self.theme.light),
                    ));
                }
            }
            for block in pane_layout.laid_out.iter().filter(|block| {
                block.base_top + block.height >= pane_layout.view_top
                    && block.base_top <= pane_layout.view_bottom
            }) {
                let y = block.base_top - *pane_scroll;
                if let Some(icon) = block.prefix_icon {
                    let before = media_instances.len();
                    self.push_icon(
                        icon,
                        &self.theme.icon.clone(),
                        block.prefix_left + 8.0,
                        y + (block.line_height - 16.0) / 2.0,
                        16.0,
                        1.0,
                        &mut media_instances,
                        &mut media_draws,
                    );
                    for index in before..media_instances.len() {
                        doc_media.insert(index);
                        inactive_media_scissors.insert(index, clip);
                    }
                }
                match block.kind {
                    BlockKind::Code | BlockKind::Math | BlockKind::Diagram => {
                        quads.push(QuadInstance {
                            pos: [block.track_left, y],
                            size: [block.width, block.height],
                            color: self.theme.panel4(0.42),
                        });
                    }
                    BlockKind::Divider => {
                        quads.push(QuadInstance {
                            pos: [block.track_left, y + block.height * 0.5],
                            size: [block.width, 1.0],
                            color: self.editor_palette.divider,
                        });
                    }
                    BlockKind::DatabaseView => {
                        let rect = self.database_row_rect(block, y);
                        self.push_database_row(&mut quads, rect, false);
                    }
                    _ => {}
                }
                for (_, _, x1, y1, x2, y2) in &block.table_cells {
                    let x1 = *x1;
                    let y1 = *y1 - *pane_scroll;
                    let x2 = *x2;
                    let y2 = *y2 - *pane_scroll;
                    let border = self.theme.border4(0.9);
                    quads.extend([
                        QuadInstance {
                            pos: [x1, y1],
                            size: [(x2 - x1).max(0.0), 1.0],
                            color: border,
                        },
                        QuadInstance {
                            pos: [x1, y2 - 1.0],
                            size: [(x2 - x1).max(0.0), 1.0],
                            color: border,
                        },
                        QuadInstance {
                            pos: [x1, y1],
                            size: [1.0, (y2 - y1).max(0.0)],
                            color: border,
                        },
                        QuadInstance {
                            pos: [x2 - 1.0, y1],
                            size: [1.0, (y2 - y1).max(0.0)],
                            color: border,
                        },
                    ]);
                }
                if block.media_texture.is_some()
                    && let Some(att_id) = &block.attachment_id
                {
                    let index = media_instances.len();
                    doc_media.insert(index);
                    inactive_media_scissors.insert(index, clip);
                    media_instances.push(MediaQuad {
                        pos: [block.prefix_left, y],
                        size: [block.media_width, (block.media_height - 8.0).max(0.0)],
                        uv_offset: [0.0, 0.0],
                        uv_scale: [1.0, 1.0],
                        tint: [1.0, 1.0, 1.0, 1.0],
                    });
                    media_draws.push((att_id.clone(), index));
                }
            }
            for separator in &pane_layout.separators {
                quads.push(QuadInstance {
                    pos: [separator.x, separator.top - *pane_scroll],
                    size: [1.0, separator.height],
                    color: self.editor_palette.divider,
                });
            }
            if inactive_db.is_none() {
                self.push_notebook_guides(
                    &pane_layout.laid_out,
                    *_pane_base_x,
                    *_pane_column_width,
                    *pane_scroll,
                    *py,
                    *py + *ph,
                    ruled_lines,
                    line_numbers,
                    &mut quads,
                    &mut extra_specs,
                );
            }
            let scroll_top = pane_layout
                .header
                .as_ref()
                .map_or(*py + MARGIN_TOP, |header| *py + header.height + 8.0);
            let scroll_height = (*py + *ph - scroll_top).max(0.0);
            let content_height = (pane_layout.end_y - scroll_top + MARGIN_TOP).max(scroll_height);
            if scroll_height > 0.0 && content_height > scroll_height + 1.0 {
                let thumb_height = scrollbar_thumb_height(scroll_height, content_height, 28.0);
                let travel = (scroll_height - thumb_height).max(0.0);
                let max_scroll = (content_height - scroll_height).max(1.0);
                let thumb_y = scroll_top + (*pane_scroll / max_scroll * travel).clamp(0.0, travel);
                quads.push(QuadInstance {
                    pos: [*px + *pw - 8.0, scroll_top],
                    size: [4.0, scroll_height],
                    color: self.editor_palette.scroll_track,
                });
                quads.push(QuadInstance {
                    pos: [*px + *pw - 8.0, thumb_y],
                    size: [4.0, thumb_height],
                    color: self.editor_palette.scroll_thumb,
                });
            }
            let end = quads.len();
            pane_doc_ranges.push(((start, end), clip));
        }

        // Draw only the thin shared dividers between panes. Focus
        // does not add an outline around the active pane.
        for i in 0..self.pane_rects.len() {
            let (_, ax, ay, aw, ah) = self.pane_rects[i];
            for &(_, bx, by, bw, bh) in &self.pane_rects[i + 1..] {
                let color = self.editor_palette.divider;
                if (ax + aw - bx).abs() <= 0.5 || (bx + bw - ax).abs() <= 0.5 {
                    let top = ay.max(by);
                    let bottom = (ay + ah).min(by + bh);
                    if bottom > top {
                        let x = if (ax + aw - bx).abs() <= 0.5 {
                            (ax + aw + bx) * 0.5
                        } else {
                            (bx + bw + ax) * 0.5
                        };
                        quads.push(QuadInstance {
                            pos: [x - 0.5, top],
                            size: [1.0, bottom - top],
                            color,
                        });
                    }
                }
                if (ay + ah - by).abs() <= 0.5 || (by + bh - ay).abs() <= 0.5 {
                    let left = ax.max(bx);
                    let right = (ax + aw).min(bx + bw);
                    if right > left {
                        let y = if (ay + ah - by).abs() <= 0.5 {
                            (ay + ah + by) * 0.5
                        } else {
                            (by + bh + ay) * 0.5
                        };
                        quads.push(QuadInstance {
                            pos: [left, y - 0.5],
                            size: [right - left, 1.0],
                            color,
                        });
                    }
                }
            }
        }
        // Document scrollbar in the center pane's right edge.
        // Fades out when idle (hit rect retained so hover can
        // wake it) and widens while hot (hover/drag).
        {
            let track_w = if self.scrollbar_hot { 10.0 } else { 6.0 };
            let track_x = pane_left + pane_width - 12.0 - (track_w - 6.0);
            let track_top = content_top + 8.0;
            let pane_bottom = pane_top + _pane_height;
            let track_h = (pane_bottom - track_top - 8.0).max(0.0);
            let view_h = (pane_bottom - content_top).max(0.0);
            if self.content_height > view_h && track_h > 0.0 {
                let thumb_h = scrollbar_thumb_height(track_h, self.content_height, 32.0);
                let thumb_y = track_top
                    + (self.scroll_offset / self.content_height * (track_h - thumb_h))
                        .clamp(0.0, track_h - thumb_h);
                self.last_scrollbar =
                    Some((track_x, thumb_y, track_w, thumb_h, track_top, track_h));
                let alpha = self.scrollbar_alpha.value.clamp(0.0, 1.0);
                if alpha > 0.02 {
                    let mut track_color = self.editor_palette.scroll_track;
                    track_color[3] *= alpha;
                    let mut thumb_color = self.editor_palette.scroll_thumb;
                    thumb_color[3] *= alpha;
                    quads.push(QuadInstance {
                        pos: [track_x, track_top],
                        size: [track_w, track_h],
                        color: track_color,
                    });
                    quads.push(QuadInstance {
                        pos: [track_x, thumb_y],
                        size: [track_w, thumb_h],
                        color: thumb_color,
                    });
                }
            } else {
                self.last_scrollbar = None;
            }
        }
        // Bottom status bar floats as its own rounded card with 8px gaps.
        if settings.is_none() && home.is_none() {
            let bar_y = self.logical_height() - STATUS_H + CARD_GAP;
            let bar_h = (STATUS_H - 2.0 * CARD_GAP).max(0.0);
            self.pending_bar_rounded_frost.push(RoundedQuadInstance {
                pos: [CARD_GAP, bar_y],
                size: [(self.logical_width() - 2.0 * CARD_GAP).max(0.0), bar_h],
                color: self.theme.panel4(1.0),
                border_color: self.theme.border4(1.0),
                radius: CARD_RADIUS,
                border_width: CARD_BORDER_W,
                _pad: [0.0, 0.0],
            });
            self.last_buffer_hits.clear();
            if !status.buffers.is_empty() {
                let (first_x, tab_width, visible, start, overflow) =
                    bufferline_geometry(status, self.logical_width());
                let tab_y = bar_y + 3.0;
                let tab_h = (bar_h - 6.0).max(0.0);
                if overflow {
                    self.last_buffer_hits
                        .push((66.0, tab_y, 18.0, tab_h, BufferHit::ScrollBack));
                    self.last_buffer_hits.push((
                        84.0,
                        tab_y,
                        18.0,
                        tab_h,
                        BufferHit::ScrollForward,
                    ));
                    if start > 0 {
                        self.push_icon(
                            "chevron-left",
                            &self.theme.icon.clone(),
                            69.0,
                            tab_y + (tab_h - 14.0) / 2.0,
                            14.0,
                            1.0,
                            &mut overlay_media_instances,
                            &mut overlay_media_draws,
                        );
                    }
                    if start + visible < status.buffers.len() {
                        self.push_icon(
                            "chevron-right",
                            &self.theme.icon.clone(),
                            87.0,
                            tab_y + (tab_h - 14.0) / 2.0,
                            14.0,
                            1.0,
                            &mut overlay_media_instances,
                            &mut overlay_media_draws,
                        );
                    }
                }
                for index in start..(start + visible).min(status.buffers.len()) {
                    let x = first_x + (index - start) as f32 * tab_width;
                    let active = status.active_buffer == Some(index);
                    if active {
                        overlay_quads.push(QuadInstance {
                            pos: [x, tab_y],
                            size: [tab_width, tab_h],
                            color: self.theme.sel_color(0.7),
                        });
                        overlay_quads.push(QuadInstance {
                            pos: [x, tab_y + tab_h - 2.0],
                            size: [tab_width, 2.0],
                            color: self.theme.accent4(1.0),
                        });
                    }
                    self.last_buffer_hits.push((
                        x,
                        tab_y,
                        tab_width,
                        tab_h,
                        BufferHit::Select(index),
                    ));
                    let close_x = x + tab_width - 19.0;
                    self.last_buffer_hits.push((
                        close_x,
                        tab_y,
                        19.0,
                        tab_h,
                        BufferHit::Close(index),
                    ));
                    let close_color = if active {
                        self.theme.icon.clone()
                    } else {
                        self.theme.icon_disabled.clone()
                    };
                    self.push_icon(
                        "x",
                        &close_color,
                        close_x + 4.0,
                        tab_y + (tab_h - 11.0) / 2.0,
                        11.0,
                        0.85,
                        &mut overlay_media_instances,
                        &mut overlay_media_draws,
                    );
                    if index + 1 < (start + visible).min(status.buffers.len()) {
                        overlay_quads.push(QuadInstance {
                            pos: [x + tab_width - 1.0, tab_y + 4.0],
                            size: [1.0, tab_h - 8.0],
                            color: self.theme.border4(0.55),
                        });
                    }
                }
            } else {
                self.last_buffer_hits.clear();
            }
            self.last_settings_button = None;
        } else {
            self.last_settings_button = None;
            self.last_buffer_hits.clear();
        }
        // The caret is not baked into the cached scene; it's drawn fresh
        // in the present pass below.

        // Layout is logical; GPU quads are physical.
        for (
            _id,
            _pane_doc,
            _title,
            _cover_id,
            _caret_style,
            pane_scroll,
            x,
            y,
            width,
            height,
            _pane_base_x,
            _pane_column_width,
            pane_layout,
            inactive_db,
            _inactive_row_props,
        ) in &inactive_layouts
        {
            if settings.is_some() || inactive_db.is_some() {
                continue;
            }
            let clip = pane_scissor_rect(
                *x,
                *y,
                *width,
                *height,
                self.scale,
                self.config.width,
                self.config.height,
            );
            let bounds = TextBounds {
                left: clip.0 as i32,
                top: clip.1 as i32,
                right: clip.0.saturating_add(clip.2) as i32,
                bottom: clip.1.saturating_add(clip.3) as i32,
            };
            for block in &pane_layout.laid_out {
                extra_specs.push((
                    block.buffer.clone(),
                    block.left,
                    block.buffer_top - *pane_scroll,
                    bounds,
                    self.theme.text_color(),
                ));
            }
            for (buffer, left, top) in pane_layout
                .prefix_buffers
                .iter()
                .chain(pane_layout.table_buffers.iter())
                .chain(pane_layout.code_labels.iter())
                .filter(|(_, _, top)| {
                    *top >= pane_layout.view_top - 40.0 && *top <= pane_layout.view_bottom
                })
            {
                extra_specs.push((
                    buffer.clone(),
                    *left,
                    *top - *pane_scroll,
                    bounds,
                    self.theme.text_color(),
                ));
            }
        }

        // Column separators: 1px edges between tracks (widened +
        // accented on hover/drag), plus group rects for drag-drop
        // targeting. Screen rects are stored for hit-testing.
        self.last_separator_hits_screen.clear();
        self.last_group_hits_screen.clear();
        if show_doc {
            for gr in &group_rects {
                self.last_group_hits_screen.push(GroupRectScreen {
                    top_index: gr.top_index,
                    x0: gr.x0,
                    top: gr.top - scroll,
                    width: gr.width,
                    height: gr.height,
                    tracks: gr.tracks.clone(),
                });
            }
            // Empty columns get a faint "+" affordance (they are
            // otherwise invisible blank track space).
            for gr in &group_rects {
                for (tx, tw, _, is_empty) in &gr.tracks {
                    if *is_empty {
                        self.push_icon(
                            "plus",
                            "#8a8f98",
                            tx + tw / 2.0 - 8.0,
                            gr.top - scroll + 24.0,
                            16.0,
                            0.4,
                            &mut media_instances,
                            &mut media_draws,
                        );
                    }
                }
            }
            let ui_font = self.ui_font.clone();
            let chip_bounds = TextBounds {
                left: 0,
                top: 0,
                right: self.logical_width() as i32,
                bottom: self.logical_height() as i32,
            };
            for sep in &separators {
                let sy = sep.top - scroll;
                if sy + sep.height < TOOLBAR_H || sy > self.logical_height() {
                    continue;
                }
                // Drawn full-band: the parts under the bars are
                // covered by the bar frost drawn above them.
                let hovered = column_hover == Some((sep.top_index, sep.boundary));
                let wdt = if hovered { 3.0 } else { 1.0 };
                let sep_color = if hovered && self.resizing && self.resize_at_limit {
                    self.editor_palette.flash4(1.0)
                } else if hovered {
                    self.editor_palette.selection
                } else {
                    self.editor_palette.divider
                };
                quads.push(QuadInstance {
                    pos: [sep.x - (wdt - 1.0) / 2.0, sy],
                    size: [wdt, sep.height],
                    color: sep_color,
                });
                self.last_separator_hits_screen.push((
                    sep.x - 5.0,
                    sy,
                    10.0,
                    sep.height,
                    sep.top_index,
                    sep.boundary,
                ));
                // Hover/drag chip: resize hint, or live widths while dragging.
                if hovered {
                    let label = if self.resizing {
                        self.last_group_hits_screen
                            .iter()
                            .find(|g| g.top_index == sep.top_index)
                            .map(|g| {
                                let l = g.tracks.get(sep.boundary).map(|t| t.1).unwrap_or(0.0);
                                let r = g.tracks.get(sep.boundary + 1).map(|t| t.1).unwrap_or(0.0);
                                format!("{}px · {}px", l.round() as i64, r.round() as i64)
                            })
                            .unwrap_or_default()
                    } else {
                        "Drag to resize · Double-click to equalize".to_owned()
                    };
                    let buf = self.label_buffer(&label, 12.5, Color::rgb(255, 255, 255), &ui_font);
                    let tw = buf.layout_runs().next().map(|r| r.line_w).unwrap_or(120.0);
                    let chip_w = tw + 20.0;
                    let chip_x = (sep.x - chip_w / 2.0)
                        .clamp(4.0, (self.logical_width() - chip_w - 4.0).max(4.0));
                    let chip_y = sy + 8.0;
                    quads.push(QuadInstance {
                        pos: [chip_x, chip_y],
                        size: [chip_w, 28.0],
                        color: [0.04, 0.04, 0.04, 0.82],
                    });
                    extra_specs.push((
                        buf,
                        chip_x + 10.0,
                        chip_y + 6.0,
                        chip_bounds,
                        Color::rgb(255, 255, 255),
                    ));
                }
            }
            // Gutter-drag drop preview: target-column wash +
            // insertion bar (or edge bar for column pairing).
            if let Some(preview) = self.drag_preview {
                match preview {
                    DragPreview::Before(path) => {
                        if let Some(col) = path.column
                            && let Some(gr) = self
                                .last_group_hits_screen
                                .iter()
                                .find(|g| g.top_index == path.top)
                            && let Some((tx, tw, _, _)) =
                                gr.tracks.iter().find(|(_, _, c, _)| *c == col)
                        {
                            let mut wash = self.editor_palette.drag_wash;
                            wash[3] *= 0.6;
                            quads.push(QuadInstance {
                                pos: [*tx, gr.top],
                                size: [*tw, gr.height],
                                color: wash,
                            });
                        }
                        let fb = self
                            .frame_blocks
                            .iter()
                            .find(|b| b.path == path)
                            .or_else(|| {
                                self.frame_blocks.iter().rev().find(|b| {
                                    b.path.top == path.top && b.path.column == path.column
                                })
                            });
                        if let Some(fb) = fb {
                            let y = if fb.path == path {
                                fb.top
                            } else {
                                fb.top + fb.height
                            };
                            quads.push(QuadInstance {
                                pos: [fb.track_left, y - 1.0],
                                size: [fb.width, 2.5],
                                color: self.editor_palette.selection,
                            });
                        }
                    }
                    DragPreview::NewColumn(target, side) => {
                        if let Some(fb) = self.frame_blocks.iter().find(|b| b.path == target) {
                            let x = if side < 0 {
                                fb.track_left - 6.0
                            } else {
                                fb.track_left + fb.width + 6.0
                            };
                            quads.push(QuadInstance {
                                pos: [x, fb.top],
                                size: [2.5, fb.height],
                                color: self.editor_palette.selection,
                            });
                        }
                    }
                }
            }
        }

        // Page header: cover band, centered title, tags row, and
        // hover chrome (buttons/ghosts/hint). Hit rects are stored
        // in screen coordinates for the app layer.
        self.last_cover_band_screen = None;
        self.last_title_buffer = None;
        self.last_title_origin_screen = None;
        self.last_cover_geom = None;
        self.last_cover_ranges = (0.0, 0.0);
        self.last_cover_buttons.clear();
        self.last_title_rect_screen = None;
        self.last_title_zone_screen = None;
        self.last_page_copy_hit = None;
        self.last_tag_hits_screen.clear();
        self.last_add_cover_screen = None;
        self.last_add_tag_screen = None;
        let active_header_quad_start = quads.len();
        let active_header_media_start = media_instances.len();
        if let (Some(hl), Some(hv)) = (&header_layout, header) {
            let header_clip = pane_doc_ranges[0].1;
            let full_bounds = TextBounds {
                left: header_clip.0 as i32,
                top: header_clip.1 as i32,
                right: header_clip.0.saturating_add(header_clip.2) as i32,
                bottom: header_clip.1.saturating_add(header_clip.3) as i32,
            };
            let white = Color::rgb(255, 255, 255);
            let ui_font = self.ui_font.clone();
            let alpha = hv.hover_alpha.clamp(0.0, 1.0);
            // Cover band (animated height; full surface width).
            if let Some(cov) = &hl.cover {
                let screen_top = cov.top - scroll;
                if cov.height > 0.5
                    && let Some(cover_id) = &hv.cover_id
                    && self.media_textures.contains_key(cover_id)
                {
                    media_instances.push(MediaQuad {
                        pos: [cov.x0, screen_top],
                        size: [cov.width, cov.height],
                        uv_offset: cov.uv_offset,
                        uv_scale: cov.uv_scale,
                        tint: [1.0, 1.0, 1.0, 1.0],
                    });
                    media_draws.push((cover_id.clone(), media_instances.len() - 1));
                    cover_instance_idx = Some(media_instances.len() - 1);
                    // Keep the scissor fixed to the pane as the cover
                    // scrolls; clipping to the moving cover rect lets it
                    // paint into the neighbouring pane.
                    cover_vis_rect = Some((pane_left, pane_top, pane_width, _pane_height));
                    cover_att_id = Some(cover_id.clone());
                    // GPU bottom fade into the surface color
                    // (per-pixel smoothstep + dither; drawn right
                    // after the cover, under panels/text).
                    let surf = self.theme.editor_surface();
                    fade_instances.push(QuadInstance {
                        pos: [cov.x0, screen_top],
                        size: [cov.width, cov.height],
                        color: [surf[0], surf[1], surf[2], 0.55],
                    });
                    cover_fade_idx = Some(fade_instances.len() - 1);
                }
                self.last_cover_band_screen =
                    Some((cov.vis_x0, screen_top, cov.vis_width, cov.height));
                self.last_cover_geom = Some((
                    cov.img_w, cov.img_h, cov.width, cov.height, cov.x0, screen_top,
                ));
                self.last_cover_ranges = (cov.range_x, cov.range_y);
                // Hover buttons: Change / Remove, top-right.
                if alpha > 0.02 && cov.height > 40.0 {
                    let btn_h = 30.0f32;
                    let btn_y = screen_top + 12.0;
                    let label_w = |this: &mut Self, label: &str| {
                        let buf = this.label_buffer(label, 12.5, white, &ui_font);
                        let tw = buf.layout_runs().next().map(|r| r.line_w).unwrap_or(40.0);
                        (buf, tw + 16.0 + 6.0 + 22.0)
                    };
                    let (change_buf, change_w) = label_w(self, "Change");
                    let (remove_buf, remove_w) = label_w(self, "Remove");
                    let right_edge = cov.vis_x0 + cov.vis_width - 12.0;
                    let remove_x = right_edge - remove_w;
                    let change_x = remove_x - 8.0 - change_w;
                    for (buf, icon, bx, bw, hit) in [
                        (
                            change_buf,
                            "refresh-ccw",
                            change_x,
                            change_w,
                            HeaderHit::ChangeCover,
                        ),
                        (
                            remove_buf,
                            "trash-2",
                            remove_x,
                            remove_w,
                            HeaderHit::RemoveCover,
                        ),
                    ] {
                        quads.push(QuadInstance {
                            pos: [bx, btn_y],
                            size: [bw, btn_h],
                            color: [0.04, 0.04, 0.04, 0.72 * alpha],
                        });
                        self.push_icon(
                            icon,
                            "#ffffff",
                            bx + 11.0,
                            btn_y + (btn_h - 16.0) / 2.0,
                            16.0,
                            alpha,
                            &mut media_instances,
                            &mut media_draws,
                        );
                        extra_specs.push((
                            buf,
                            bx + 33.0,
                            btn_y + (btn_h - 16.25) / 2.0,
                            full_bounds,
                            white,
                        ));
                        if alpha > 0.3 {
                            self.last_cover_buttons.push((bx, btn_y, bw, btn_h, hit));
                        }
                    }
                }
            }
            // Title (centered buffer already shaped with Center align).
            let title_screen_top = hl.title_top - scroll;
            extra_specs.push((
                hl.title_buffer.clone(),
                base_x,
                title_screen_top,
                full_bounds,
                doc_color_for(self.theme.light),
            ));
            self.last_title_rect_screen =
                Some((base_x, title_screen_top, column_width, hl.title_height));
            let (copy_x, copy_y, copy_w, copy_h) = hl.copy_button;
            let copy_screen_y = copy_y - scroll;
            self.push_icon(
                "copy",
                "#A9B3C2",
                copy_x + (copy_w - 16.0) * 0.5,
                copy_screen_y + (copy_h - 16.0) * 0.5,
                16.0,
                0.78,
                &mut media_instances,
                &mut media_draws,
            );
            self.last_page_copy_hit = Some((copy_x, copy_screen_y, copy_w, copy_h));
            let divider_y = hl.divider_y - scroll;
            if divider_y >= pane_top && divider_y < pane_top + _pane_height {
                page_divider_quads.push(QuadInstance {
                    pos: [base_x, divider_y],
                    size: [column_width, 1.0],
                    color: self.page_divider_color(),
                });
            }
            let zone_top = hl.cover_ghost_row.map(|(t, _)| t).unwrap_or(hl.title_top);
            let zone_bottom = hl.tags_bottom;
            self.last_title_zone_screen = Some((
                base_x,
                zone_top - scroll,
                column_width,
                zone_bottom - zone_top,
            ));
            // Inline-edit caret over the title text (glides via the
            // app-sampled offset, mirroring the document caret).
            self.last_title_buffer = Some(hl.title_buffer.clone());
            self.last_title_origin_screen = Some((base_x, title_screen_top));
            if let Some((_, caret)) = &hv.title_edit {
                let (cx, cy) = compute_cursor_pos(&hl.title_buffer, *caret, false, true);
                let caret_h = hl
                    .title_buffer
                    .layout_runs()
                    .next()
                    .map(|r| r.line_height)
                    .unwrap_or(24.0);
                let raw_x = base_x + cx;
                let raw_y = title_screen_top + cy;
                self.last_title_caret_screen = Some((raw_x, raw_y, caret_h));
                self.push_range_quads(
                    &hl.title_buffer,
                    base_x,
                    title_screen_top,
                    caret_h,
                    &hv.sel,
                    &hv.flash,
                    1.0,
                    base_x + column_width,
                    &mut quads,
                );
                let caret_color = self.caret_color(1.0);
                let caret_width =
                    caret_block_width(Some(&hl.title_buffer), *caret, false, caret_h, true);
                quads.push(caret_quad_styled(
                    raw_x,
                    raw_y + hv.caret_offset.1,
                    caret_h,
                    hv.caret_offset,
                    caret_color,
                    hv.caret_style,
                    caret_width,
                ));
            }
            // Inline database properties block (when this page is a row inside a database).
            self.last_row_prop_hits.clear();
            if let (Some(rp_top), Some(rp)) = (hl.row_props_top, &hv.row_props) {
                let row_h = 30.0_f32;
                let key_w = 148.0_f32.min(column_width * 0.4);
                let val_x = base_x + key_w + 8.0;
                let val_w = (column_width - key_w - 12.0).max(80.0);
                let prop_bounds = TextBounds {
                    left: (base_x * self.scale) as i32,
                    top: (view_top * self.scale) as i32,
                    right: ((base_x + column_width) * self.scale) as i32,
                    bottom: (view_bottom * self.scale) as i32,
                };
                let ui_f = self.ui_font.clone();
                for (idx, item) in rp.items.iter().enumerate() {
                    let ry = rp_top + idx as f32 * row_h - scroll;
                    if ry + row_h < view_top || ry > view_bottom {
                        continue;
                    }
                    let is_hover = rp.hover_row == Some(idx);
                    if is_hover {
                        Self::push_rounded_rect(
                            &mut quads,
                            base_x - 4.0,
                            ry + 1.0,
                            column_width + 8.0,
                            row_h - 2.0,
                            5.0,
                            self.theme.raised4(0.45),
                        );
                    }
                    let glyph = crate::app_database::property_kind_glyph(&item.kind);
                    let key_label = format!("{glyph}  {}", item.name);
                    let kbuf = self.label_buffer(
                        &key_label,
                        13.5,
                        self.theme.muted_color(),
                        &ui_f,
                    );
                    extra_specs.push((
                        kbuf,
                        base_x,
                        ry + 5.0,
                        prop_bounds,
                        self.theme.muted_color(),
                    ));
                    self.last_row_prop_hits.push((
                        val_x - 4.0,
                        ry,
                        val_w + 8.0,
                        row_h,
                        RowPropHit::Value(idx),
                    ));
                    let is_editing = rp.editing.as_ref().is_some_and(|(ei, _, _)| *ei == idx);
                    if is_editing
                        && let Some((_, edit_buf, _)) = &rp.editing
                    {
                        Self::push_rounded_rect(
                            &mut quads,
                            val_x - 4.0,
                            ry + 2.0,
                            val_w + 4.0,
                            row_h - 4.0,
                            4.0,
                            self.theme.panel_dark4(0.85),
                        );
                        quads.push(QuadInstance {
                            pos: [val_x - 4.0, ry + row_h - 3.0],
                            size: [val_w + 4.0, 1.5],
                            color: self.theme.accent4(0.95),
                        });
                        let vbuf = self.label_buffer(
                            edit_buf,
                            13.5,
                            self.theme.text_color(),
                            &ui_f,
                        );
                        extra_specs.push((
                            vbuf,
                            val_x + 2.0,
                            ry + 5.0,
                            prop_bounds,
                            self.theme.text_color(),
                        ));
                    } else if item.kind == "status" && !item.display.is_empty() {
                        let pill_c = match item.display.to_ascii_lowercase().as_str() {
                            "done" | "complete" | "completed" => [0.22, 0.65, 0.38, 0.24],
                            "in progress" | "doing" | "active" => self.theme.accent4(0.24),
                            _ => self.theme.raised4(0.85),
                        };
                        let pw = (item.display.len() as f32 * 7.5 + 22.0)
                            .min(val_w)
                            .max(48.0);
                        Self::push_rounded_rect(&mut quads, val_x, ry + 4.0, pw, 22.0, 11.0, pill_c);
                        let vbuf = self.label_buffer(
                            &item.display,
                            13.0,
                            self.theme.text_color(),
                            &ui_f,
                        );
                        extra_specs.push((
                            vbuf,
                            val_x + 10.0,
                            ry + 6.0,
                            prop_bounds,
                            self.theme.text_color(),
                        ));
                    } else {
                        let (disp, col) = if item.display.is_empty() {
                            ("Empty", self.theme.muted_color())
                        } else {
                            (item.display.as_str(), self.theme.text_color())
                        };
                        let vbuf = self.label_buffer(disp, 13.5, col, &ui_f);
                        extra_specs.push((vbuf, val_x, ry + 5.0, prop_bounds, col));
                    }
                }
                // `+ Add a property` row below properties list.
                let add_y = rp_top + rp.items.len() as f32 * row_h + 2.0 - scroll;
                self.last_row_prop_hits
                    .push((base_x, add_y, 160.0, 26.0, RowPropHit::AddProperty));
                let abuf = self.label_buffer(
                    "+  Add a property",
                    13.0,
                    self.theme.muted_color(),
                    &ui_f,
                );
                extra_specs.push((
                    abuf,
                    base_x,
                    add_y + 3.0,
                    prop_bounds,
                    self.theme.muted_color(),
                ));
            }
            // Ghost pills (add cover / add tag) on title-zone hover.
            let faint_rgb = if self.theme.light {
                DOC_TEXT_FAINT_LIGHT
            } else {
                DOC_TEXT_FAINT
            };
            let faint = doc_faint_color_for(self.theme.light);
            let ghost = |this: &mut Self,
                         extra_specs: &mut Vec<(Rc<Buffer>, f32, f32, TextBounds, Color)>,
                         quads: &mut Vec<QuadInstance>,
                         media_instances: &mut Vec<MediaQuad>,
                         media_draws: &mut Vec<(String, usize)>,
                         label: &str,
                         icon: &str,
                         cy: f32|
             -> (f32, f32, f32, f32) {
                let buf = this.label_buffer(label, 12.5, faint, &ui_font);
                let tw = buf.layout_runs().next().map(|r| r.line_w).unwrap_or(60.0);
                let w = tw + 16.0 + 6.0 + 22.0;
                let x = base_x + (column_width - w) / 2.0;
                quads.push(QuadInstance {
                    pos: [x, cy],
                    size: [w, 28.0],
                    color: [
                        faint_rgb.0 as f32 / 255.0,
                        faint_rgb.1 as f32 / 255.0,
                        faint_rgb.2 as f32 / 255.0,
                        0.12 * alpha,
                    ],
                });
                this.push_icon(
                    icon,
                    "#8a8f98",
                    x + 11.0,
                    cy + 6.0,
                    16.0,
                    alpha,
                    media_instances,
                    media_draws,
                );
                extra_specs.push((buf, x + 33.0, cy + 6.0, full_bounds, faint));
                (x, cy, w, 28.0)
            };
            if hv.cover_id.is_none() && hv.hover_title && alpha > 0.02 {
                // Centered in the reserved ghost row above the title.
                let gy = hl
                    .cover_ghost_row
                    .map(|(t, h)| t - scroll + (h - 28.0) / 2.0)
                    .unwrap_or(title_screen_top - 36.0);
                self.last_add_cover_screen = Some(ghost(
                    self,
                    &mut extra_specs,
                    &mut quads,
                    &mut media_instances,
                    &mut media_draws,
                    "Add cover",
                    "image-plus",
                    gy,
                ));
            }
            if hv.tags.is_empty() && hv.hover_title && alpha > 0.02 {
                // Centered in the reserved tags row below the title.
                let gy = hl
                    .tag_ghost_row
                    .map(|(t, h)| t - scroll + (h - 28.0) / 2.0)
                    .unwrap_or(title_screen_top + hl.title_height + 10.0);
                self.last_add_tag_screen = Some(ghost(
                    self,
                    &mut extra_specs,
                    &mut quads,
                    &mut media_instances,
                    &mut media_draws,
                    "Add tag",
                    "plus",
                    gy,
                ));
            }
            // Tag chips: neutral wash + centered text.
            for (i, tag) in hl.tags.iter().enumerate() {
                let sy = tag.y - scroll;
                quads.push(QuadInstance {
                    pos: [tag.x, sy],
                    size: [tag.w, tag.h],
                    color: self.editor_palette.code_span_bg,
                });
                let text_w = tag
                    .buffer
                    .layout_runs()
                    .next()
                    .map(|r| r.line_w)
                    .unwrap_or(0.0);
                let line_h = tag
                    .buffer
                    .layout_runs()
                    .next()
                    .map(|r| r.line_height)
                    .unwrap_or(16.0);
                extra_specs.push((
                    tag.buffer.clone(),
                    tag.x + (tag.w - text_w) / 2.0,
                    sy + (tag.h - line_h) / 2.0,
                    full_bounds,
                    doc_color_for(self.theme.light),
                ));
                self.last_tag_hits_screen.push((tag.x, sy, tag.w, tag.h, i));
            }
        }
        if quads.len() > active_header_quad_start {
            pane_doc_ranges.push((
                (active_header_quad_start, quads.len()),
                pane_scissor_rect(
                    pane_left,
                    pane_top,
                    pane_width,
                    _pane_height,
                    self.scale,
                    self.config.width,
                    self.config.height,
                ),
            ));
        }
        for index in active_header_media_start..media_instances.len() {
            doc_media.insert(index);
        }
        pane_doc_ranges.sort_by_key(|(range, _)| range.0);

        // 3. Pass all block buffers (and prefix buffers) as TextAreas.
        // Clip active document glyphs to the focused pane. The quad
        // pass uses the same pane rect; without this, glyphs from the
        // focused document spill into adjacent split panes.
        let (bounds_x, bounds_y, bounds_w, bounds_h) = pane_scissor_rect(
            pane_left,
            pane_top,
            pane_width,
            _pane_height,
            self.scale,
            self.config.width,
            self.config.height,
        );
        let bounds = TextBounds {
            left: bounds_x as i32,
            top: bounds_y as i32,
            right: bounds_x.saturating_add(bounds_w) as i32,
            bottom: bounds_y.saturating_add(bounds_h) as i32,
        };
        let mut text_areas: Vec<TextArea> = if show_doc {
            let mut areas: Vec<TextArea> = laid_out
                .iter()
                .filter(|block| {
                    block.base_top + block.height >= view_top
                        && block.base_top <= view_bottom
                        && !self.is_drag_hidden(block.path)
                })
                .map(|block| TextArea {
                    buffer: &block.buffer,
                    left: block.left * self.scale,
                    top: (block.buffer_top - scroll) * self.scale,
                    scale: self.scale,
                    bounds,
                    default_color: doc_color_for(self.theme.light),
                    custom_glyphs: &[],
                })
                .collect();
            areas.extend(
                prefix_buffers
                    .iter()
                    .filter(|(_, _, base_top)| {
                        *base_top >= view_top - 40.0 && *base_top <= view_bottom
                    })
                    .map(|(buf, left, base_top)| TextArea {
                        buffer: buf,
                        left: *left * self.scale,
                        top: (base_top - scroll) * self.scale,
                        scale: self.scale,
                        bounds,
                        default_color: doc_color_for(self.theme.light),
                        custom_glyphs: &[],
                    }),
            );
            areas.extend(
                table_buffers
                    .iter()
                    .filter(|(_, _, base_top)| {
                        *base_top >= view_top - 40.0 && *base_top <= view_bottom
                    })
                    .map(|(buf, left, base_top)| TextArea {
                        buffer: buf,
                        left: *left * self.scale,
                        top: (base_top - scroll) * self.scale,
                        scale: self.scale,
                        bounds,
                        default_color: doc_color_for(self.theme.light),
                        custom_glyphs: &[],
                    }),
            );
            areas.extend(
                code_labels
                    .iter()
                    .filter(|(_, _, top)| *top >= view_top - 40.0 && *top <= view_bottom)
                    .map(|(buf, left, top)| TextArea {
                        buffer: buf,
                        left: *left * self.scale,
                        top: (*top - scroll) * self.scale,
                        scale: self.scale,
                        bounds,
                        default_color: self.theme.muted_color(),
                        custom_glyphs: &[],
                    }),
            );
            areas
        } else {
            Vec::new()
        };
        // Extra ephemeral buffers (table cells, sidebar rows, switcher
        // rows): collect them (behind Rc) first, then build TextAreas.
        let mut overlay_specs: Vec<(Rc<Buffer>, f32, f32, TextBounds, Color)> = Vec::new();
        let title_left = (140.0 * self.scale).round() / self.scale;
        let title_right = ((self.logical_width() - 140.0) * self.scale).round() / self.scale;
        let title_width = (title_right - title_left).max(80.0);
        let mut title_buffer = Buffer::new(&mut self.font_system, Metrics::new(14.0, 19.0));
        title_buffer.set_size(Some(title_width), Some(TOOLBAR_H));
        title_buffer.set_text(
            &toolbar.title,
            &Attrs::new()
                .family(Family::Name(&self.ui_font))
                .color(self.theme.text_color()),
            Shaping::Advanced,
            Some(glyphon::cosmic_text::Align::Center),
        );
        title_buffer.shape_until_scroll(&mut self.font_system, false);
        let title_top = (10.0 * self.scale).round() / self.scale;
        overlay_specs.push((
            Rc::new(title_buffer),
            title_left,
            title_top,
            TextBounds {
                left: title_left as i32,
                top: 0,
                right: (title_left + title_width) as i32,
                bottom: TOOLBAR_H as i32,
            },
            self.theme.text_color(),
        ));
        self.last_unsaved_hits.clear();
        if dialog_visible {
            overlay_quads.push(QuadInstance {
                pos: [0.0, 0.0],
                size: [self.logical_width(), self.logical_height()],
                color: [0.0, 0.0, 0.0, 0.48 * unsaved_alpha],
            });
            let w = if save_all_visible { 410.0 } else { 360.0 };
            let h = 148.0;
            let x = (self.logical_width() - w) * 0.5;
            let y = (self.logical_height() - h) * 0.5;
            self.push_popup_panel(
                &mut shadow_quads,
                &mut overlay_quads,
                x,
                y,
                w,
                h,
                unsaved_alpha,
            );
            let bounds = TextBounds {
                left: x as i32,
                top: y as i32,
                right: (x + w) as i32,
                bottom: (y + h) as i32,
            };
            self.push_overlay_text(
                &mut overlay_specs,
                "Unsaved changes",
                x + 20.0,
                y + 20.0,
                bounds,
                self.theme.text_bright,
                self.theme.text_bright,
                unsaved_alpha,
                19.0,
                24.0,
                w - 40.0,
            );
            self.push_overlay_text(
                &mut overlay_specs,
                "Save your changes before leaving?",
                x + 20.0,
                y + 54.0,
                bounds,
                self.theme.text,
                self.theme.text,
                unsaved_alpha,
                15.0,
                20.0,
                w - 40.0,
            );
            let bw = if save_all_visible { 104.0 } else { 96.0 };
            let gap = 8.0;
            let labels: &[(u8, &str)] = if save_all_visible {
                &[(0, "Save"), (1, "Save All"), (2, "Cancel")]
            } else {
                &[(0, "Save"), (2, "Cancel")]
            };
            let total = labels.len() as f32 * bw + (labels.len() as f32 - 1.0) * gap;
            let mut bx = x + w - 18.0 - total;
            let by = y + h - 44.0;
            for (action, label) in labels {
                overlay_quads.push(QuadInstance {
                    pos: [bx, by],
                    size: [bw, 28.0],
                    color: if *action == unsaved_hover {
                        self.theme.sel_soft4(unsaved_alpha)
                    } else {
                        self.theme.raised4(unsaved_alpha)
                    },
                });
                self.last_unsaved_hits.push((bx, by, bw, 28.0, *action));
                self.push_overlay_text(
                    &mut overlay_specs,
                    label,
                    bx + 10.0,
                    by + 6.0,
                    bounds,
                    self.theme.text_bright,
                    self.theme.text_bright,
                    unsaved_alpha,
                    14.0,
                    18.0,
                    bw - 20.0,
                );
                bx += bw + gap;
            }
        }
        self.last_delete_dialog_hits.clear();
        self.delete_dialog_alpha
            .retarget(if self.delete_dialog.is_some() {
                1.0
            } else {
                0.0
            });
        let del_now = Instant::now();
        let del_dt = del_now
            .duration_since(self.delete_dialog_step_at)
            .as_secs_f32();
        self.delete_dialog_step_at = del_now;
        self.delete_dialog_alpha.step(del_dt.min(0.05));
        let del_alpha = self.delete_dialog_alpha.value.clamp(0.0, 1.0);
        if (self.delete_dialog.is_some() || del_alpha > 0.01)
            && let Some((title, message)) = self
                .delete_dialog
                .as_ref()
                .or(self.last_delete_dialog_text.as_ref())
                .cloned()
        {
            overlay_quads.push(QuadInstance {
                pos: [0.0, 0.0],
                size: [self.logical_width(), self.logical_height()],
                color: [0.0, 0.0, 0.0, 0.48 * del_alpha],
            });
            let w = 420.0_f32;
            let h = 168.0_f32;
            let x = (self.logical_width() - w) * 0.5;
            let y = (self.logical_height() - h) * 0.5 + (1.0 - del_alpha) * 14.0;
            self.push_popup_panel(
                &mut shadow_quads,
                &mut overlay_quads,
                x,
                y,
                w,
                h,
                del_alpha,
            );
            let bounds = TextBounds {
                left: x as i32,
                top: y as i32,
                right: (x + w) as i32,
                bottom: (y + h) as i32,
            };
            self.push_overlay_text(
                &mut overlay_specs,
                &title,
                x + 20.0,
                y + 20.0,
                bounds,
                self.theme.text_bright,
                self.theme.text_bright,
                del_alpha,
                19.0,
                24.0,
                w - 40.0,
            );
            self.push_overlay_text(
                &mut overlay_specs,
                &message,
                x + 20.0,
                y + 52.0,
                bounds,
                self.theme.text,
                self.theme.text,
                del_alpha,
                14.0,
                19.0,
                w - 40.0,
            );
            let bw = 96.0_f32;
            let gap = 8.0_f32;
            let labels: &[(u8, &str)] = &[(0, "Delete"), (1, "Cancel")];
            let total = labels.len() as f32 * bw + (labels.len() as f32 - 1.0) * gap;
            let mut bx = x + w - 18.0 - total;
            let by = y + h - 44.0;
            for (action, label) in labels {
                let bg = if *action == 0 {
                    [0.72, 0.20, 0.20, 0.90 * del_alpha]
                } else {
                    self.theme.raised4(del_alpha)
                };
                overlay_quads.push(QuadInstance {
                    pos: [bx, by],
                    size: [bw, 28.0],
                    color: bg,
                });
                self.last_delete_dialog_hits.push((bx, by, bw, 28.0, *action));
                self.push_overlay_text(
                    &mut overlay_specs,
                    label,
                    bx + 14.0,
                    by + 6.0,
                    bounds,
                    self.theme.text_bright,
                    self.theme.text_bright,
                    del_alpha,
                    14.0,
                    18.0,
                    bw - 20.0,
                );
                bx += bw + gap;
            }
        }

        if let Some(db) = database
            && settings.is_none()
        {
            use templnote_storage::DatabaseViewKind;
            self.last_table_hits.clear();
            self.last_db_hits.clear();
            let db_scale = self.scale;
            let clamp_db = |l: f32, t: f32, r: f32, b: f32| TextBounds {
                left: ((l * db_scale) as i32).clamp(bounds.left, bounds.right),
                top: ((t * db_scale) as i32).clamp(bounds.top, bounds.bottom),
                right: ((r * db_scale) as i32).clamp(bounds.left, bounds.right),
                bottom: ((b * db_scale) as i32).clamp(bounds.top, bounds.bottom),
            };
            let ui_font_name = self.ui_font.clone();
            let make_cell = |font_system: &mut FontSystem,
                             text: &str,
                             size: f32,
                             medium: bool,
                             color: Color,
                             width: f32|
             -> Buffer {
                let mut buf = Buffer::new(font_system, Metrics::new(size, size + 6.0));
                buf.set_size(Some(width.max(10.0)), Some(DB_ROW_H));
                let mut attrs = Attrs::new()
                    .family(Family::Name(&ui_font_name))
                    .color(color);
                if medium {
                    attrs = attrs.weight(Weight::MEDIUM);
                }
                buf.set_text(text, &attrs, Shaping::Advanced, None);
                buf.shape_until_scroll(font_system, false);
                buf
            };
            let header_h = header_layout.as_ref().map_or(0.0, |hl| hl.height + 8.0);
            let tab_y = content_top + header_h;
            let tab_h = views::DB_TAB_H;
            let pane_right = self
                .active_pane_id
                .and_then(|id| self.pane_rects.iter().find(|p| p.0 == id))
                .map_or(self.logical_width(), |p| p.1 + p.3);
            let table_right = (pane_right - 24.0).max(base_x + 180.0);
            let table_w = (table_right - base_x).max(180.0);
            let icon_color = self.theme.icon.clone();
            let muted_icon = if self.theme.light { "#6f737a" } else { "#8c929c" };

            // Minimal active-view pill (left).
            let (active_label, active_icon) = match db.view_kind {
                DatabaseViewKind::Table => ("Table", "table"),
                DatabaseViewKind::Board => ("Board", "list-tree"),
                DatabaseViewKind::Calendar => ("Calendar", "file-text"),
            };
            let pill_w = (active_label.len() as f32 * 8.0 + 44.0).max(86.0);
            let pill_h = 28.0_f32;
            let pill_y = tab_y + (tab_h - pill_h) * 0.5;
            self.last_db_hits
                .push((base_x, pill_y, pill_w, pill_h, DbHit::ViewPill));
            self.push_icon(
                active_icon,
                &icon_color,
                base_x + 11.0,
                pill_y + 7.0,
                14.0,
                0.92,
                &mut media_instances,
                &mut media_draws,
            );
            extra_specs.push((
                Rc::new(make_cell(
                    &mut self.font_system,
                    active_label,
                    14.0,
                    true,
                    self.theme.text_color(),
                    pill_w - 30.0,
                )),
                base_x + 30.0,
                pill_y + 4.0,
                clamp_db(base_x, pill_y, base_x + pill_w, pill_y + pill_h),
                self.theme.text_color(),
            ));

            // Right-side controls: sliders + split `New | v`.
            let new_h = 28.0_f32;
            let new_y = tab_y + (tab_h - new_h) * 0.5;
            let menu_w = 24.0_f32;
            let new_main_w = 48.0_f32;
            let split_x = table_right - (new_main_w + menu_w);
            self.last_db_hits
                .push((split_x, new_y, new_main_w, new_h, DbHit::NewRow));
            self.last_db_hits.push((
                split_x + new_main_w,
                new_y,
                menu_w,
                new_h,
                DbHit::NewMenu,
            ));
            let on_accent = Color::rgb(255, 255, 255);
            extra_specs.push((
                Rc::new(make_cell(
                    &mut self.font_system,
                    "New",
                    13.5,
                    true,
                    on_accent,
                    new_main_w - 6.0,
                )),
                split_x + 11.0,
                new_y + 4.0,
                clamp_db(split_x, new_y, split_x + new_main_w, new_y + new_h),
                on_accent,
            ));
            self.push_icon(
                "chevron-down",
                "#ffffff",
                split_x + new_main_w + 5.0,
                new_y + 7.0,
                14.0,
                0.95,
                &mut media_instances,
                &mut media_draws,
            );

            let sliders_s = 28.0_f32;
            let sliders_x = split_x - sliders_s - 8.0;
            self.last_db_hits
                .push((sliders_x, new_y, sliders_s, sliders_s, DbHit::ViewSettings));
            self.push_icon(
                "sliders-horizontal",
                muted_icon,
                sliders_x + 6.5,
                new_y + 6.5,
                15.0,
                0.85 + 0.15 * db.hover.settings_btn,
                &mut media_instances,
                &mut media_draws,
            );

            let body_top = tab_y + tab_h + 4.0;
            let col_widths: Vec<f32> = db
                .columns
                .iter()
                .enumerate()
                .map(|(i, _)| if i == 0 { DB_FIRST_COL_W } else { DB_COL_W })
                .collect();
            let origin_x = base_x - db.scroll_x;

            if db.view_kind == DatabaseViewKind::Table {
                // Header row: `Aa Name` + property type glyphs + `+ Add property`.
                let mut x = origin_x;
                for (c, col_def) in db.column_defs.iter().enumerate() {
                    let w = col_widths[c];
                    let col_alpha = match db.new_col {
                        Some((idx, a)) if idx == c => a.clamp(0.0, 1.0),
                        _ => 1.0,
                    };
                    if x + w >= base_x && x <= self.logical_width() {
                        self.last_db_hits.push((
                            x.max(base_x),
                            body_top,
                            (x + w - x.max(base_x)).max(0.0),
                            TABLE_HEADER_H,
                            DbHit::ColumnHeader(c),
                        ));
                        let glyph = crate::app_database::property_kind_glyph(&col_def.kind);
                        let sort_suffix = match col_def.sort_desc {
                            Some(true) => " ↓",
                            Some(false) => " ↑",
                            None => "",
                        };
                        let label_color = faded(self.theme.text_muted, col_alpha);
                        extra_specs.push((
                            Rc::new(make_cell(
                                &mut self.font_system,
                                glyph,
                                13.0,
                                false,
                                label_color,
                                22.0,
                            )),
                            x + 8.0,
                            body_top + 7.0,
                            clamp_db(x, body_top, x + w, body_top + TABLE_HEADER_H),
                            label_color,
                        ));
                        let header_text = format!("{}{}", col_def.name, sort_suffix);
                        extra_specs.push((
                            Rc::new(make_cell(
                                &mut self.font_system,
                                &header_text,
                                13.5,
                                false,
                                label_color,
                                w - 34.0,
                            )),
                            x + 28.0,
                            body_top + 7.0,
                            clamp_db(x, body_top, x + w, body_top + TABLE_HEADER_H),
                            label_color,
                        ));
                    }
                    x += w;
                }
                // Trailing `+ Add property` header cell.
                if x <= self.logical_width() {
                    self.last_db_hits.push((
                        x.max(base_x),
                        body_top,
                        DB_ADD_PROP_W,
                        TABLE_HEADER_H,
                        DbHit::AddProperty,
                    ));
                    self.push_icon(
                        "plus",
                        muted_icon,
                        x + 10.0,
                        body_top + 9.0,
                        14.0,
                        0.72 + 0.28 * db.hover.add_property,
                        &mut media_instances,
                        &mut media_draws,
                    );
                    let add_color = faded(
                        self.theme.text_muted,
                        0.78 + 0.22 * db.hover.add_property,
                    );
                    extra_specs.push((
                        Rc::new(make_cell(
                            &mut self.font_system,
                            "Add property",
                            13.5,
                            false,
                            add_color,
                            DB_ADD_PROP_W - 32.0,
                        )),
                        x + 28.0,
                        body_top + 7.0,
                        clamp_db(x, body_top, x + DB_ADD_PROP_W, body_top + TABLE_HEADER_H),
                        add_color,
                    ));
                }
            } else if db.view_kind == DatabaseViewKind::Board {
                let col_w = 240.0_f32;
                let col_gap = 14.0_f32;
                let card_h = 62.0_f32;
                let card_gap = 10.0_f32;
                let mut bx = base_x - db.scroll_x;
                for (label, cards) in &db.groups {
                    let header = format!("{label}  ({})", cards.len());
                    extra_specs.push((
                        Rc::new(make_cell(
                            &mut self.font_system,
                            &header,
                            14.0,
                            true,
                            self.theme.text_color(),
                            col_w - 16.0,
                        )),
                        bx + 10.0,
                        body_top + 10.0,
                        clamp_db(bx, body_top, bx + col_w, body_top + 38.0),
                        self.theme.text_color(),
                    ));
                    let mut cy = body_top + 42.0;
                    for (title, subtitle) in cards {
                        extra_specs.push((
                            Rc::new(make_cell(
                                &mut self.font_system,
                                title,
                                14.0,
                                true,
                                self.theme.text_color(),
                                col_w - 32.0,
                            )),
                            bx + 16.0,
                            cy + 8.0,
                            clamp_db(bx + 8.0, cy, bx + col_w - 8.0, cy + card_h),
                            self.theme.text_color(),
                        ));
                        if !subtitle.is_empty() {
                            extra_specs.push((
                                Rc::new(make_cell(
                                    &mut self.font_system,
                                    subtitle,
                                    13.0,
                                    false,
                                    self.theme.muted_color(),
                                    col_w - 32.0,
                                )),
                                bx + 16.0,
                                cy + 32.0,
                                clamp_db(bx + 8.0, cy, bx + col_w - 8.0, cy + card_h),
                                self.theme.muted_color(),
                            ));
                        }
                        cy += card_h + card_gap;
                    }
                    bx += col_w + col_gap;
                }
            } else if db.view_kind == DatabaseViewKind::Calendar {
                let cal_w = table_w.max(560.0);
                let cell_w = cal_w / 7.0;
                let cell_h = 84.0_f32;
                let grid_y = body_top + 34.0;
                let title = format!("{:04}-{:02}", db.calendar_year, db.calendar_month);
                extra_specs.push((
                    Rc::new(make_cell(
                        &mut self.font_system,
                        &title,
                        14.0,
                        true,
                        self.theme.text_color(),
                        200.0,
                    )),
                    base_x + 4.0,
                    body_top + 4.0,
                    clamp_db(base_x, body_top, base_x + 220.0, body_top + 30.0),
                    self.theme.text_color(),
                ));
                let days = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
                for (c, d) in days.iter().enumerate() {
                    let cx = base_x + c as f32 * cell_w;
                    extra_specs.push((
                        Rc::new(make_cell(
                            &mut self.font_system,
                            d,
                            13.0,
                            true,
                            self.theme.muted_color(),
                            cell_w - 8.0,
                        )),
                        cx + 6.0,
                        body_top + 16.0,
                        clamp_db(cx, body_top, cx + cell_w, grid_y),
                        self.theme.muted_color(),
                    ));
                }
                for day_num in 1..=31u32 {
                    let slot = (day_num - 1) as usize;
                    let r = slot / 7;
                    let c = slot % 7;
                    let cx = base_x + c as f32 * cell_w;
                    let cy = grid_y + r as f32 * cell_h;
                    let key = format!(
                        "{:04}-{:02}-{:02}",
                        db.calendar_year, db.calendar_month, day_num
                    );
                    extra_specs.push((
                        Rc::new(make_cell(
                            &mut self.font_system,
                            &day_num.to_string(),
                            13.0,
                            true,
                            self.theme.muted_color(),
                            cell_w - 10.0,
                        )),
                        cx + 6.0,
                        cy + 4.0,
                        clamp_db(cx, cy, cx + cell_w, cy + cell_h),
                        self.theme.muted_color(),
                    ));
                    if let Some(items) = db.calendar_cells.get(&key) {
                        for (ii, item) in items.iter().take(2).enumerate() {
                            extra_specs.push((
                                Rc::new(make_cell(
                                    &mut self.font_system,
                                    item,
                                    13.0,
                                    false,
                                    self.theme.text_color(),
                                    cell_w - 12.0,
                                )),
                                cx + 6.0,
                                cy + 26.0 + ii as f32 * 22.0,
                                clamp_db(cx, cy, cx + cell_w, cy + cell_h),
                                self.theme.text_color(),
                            ));
                        }
                    }
                }
            }

            // Data rows for Table view.
            for (r, row) in db.rows.iter().enumerate() {
                if db.view_kind != DatabaseViewKind::Table {
                    break;
                }
                let (row_alpha, row_dy) = match db.new_row {
                    Some((idx, a, dy)) if idx == r => (a.clamp(0.0, 1.0), dy),
                    _ => (1.0, 0.0),
                };
                let y =
                    body_top + TABLE_HEADER_H + r as f32 * DB_ROW_H - db.scroll_y + row_dy;
                if y + DB_ROW_H < body_top + TABLE_HEADER_H || y > self.logical_height() {
                    continue;
                }
                let mut x = origin_x;
                for (c, value) in row.iter().enumerate() {
                    let w = col_widths[c];
                    let col_alpha = match db.new_col {
                        Some((idx, a)) if idx == c => row_alpha * a.clamp(0.0, 1.0),
                        _ => row_alpha,
                    };
                    if x + w >= base_x && x <= self.logical_width() {
                        self.last_table_hits.push((x, y, w, DB_ROW_H, r, c));
                        self.last_db_hits
                            .push((x, y, w, DB_ROW_H, DbHit::Cell(r, c)));
                        let is_editing_cell = db.selected == (r, c) && db.editing.is_some();
                        let display = if is_editing_cell
                            && let Some(editing) = &db.editing
                        {
                            editing.clone()
                        } else if c == 0 && value.is_empty() {
                            "Untitled".to_owned()
                        } else {
                            value.clone()
                        };
                        let cell_color = if !is_editing_cell && c == 0 && value.is_empty() {
                            faded(self.theme.text_muted, col_alpha * 0.7)
                        } else {
                            faded(self.theme.text, col_alpha)
                        };
                        let cell_buf = Rc::new(make_cell(
                            &mut self.font_system,
                            &display,
                            14.0,
                            c == 0 && !value.is_empty(),
                            cell_color,
                            w - 20.0,
                        ));
                        if is_editing_cell {
                            let caret_byte = db.caret_byte.min(display.len());
                            let (cx, cy) = compute_cursor_pos(
                                &cell_buf,
                                caret_byte,
                                display.is_empty(),
                                false,
                            );
                            let h = cell_buf
                                .layout_runs()
                                .next()
                                .map(|run| run.line_height)
                                .unwrap_or(20.0);
                            let raw = ((x + 10.0 + cx).min(x + w - 4.0), y + 8.0 + cy, h);
                            self.last_db_caret_screen = Some(raw);
                            self.push_range_quads(
                                &cell_buf,
                                x + 10.0,
                                y + 8.0,
                                h,
                                &db.sel,
                                &db.flash,
                                col_alpha.clamp(0.0, 1.0),
                                x + w - 2.0,
                                &mut quads,
                            );
                            let color = self.caret_color(col_alpha.clamp(0.0, 1.0));
                            let width = caret_block_width(
                                Some(&cell_buf),
                                caret_byte,
                                display.is_empty(),
                                h,
                                false,
                            );
                            quads.push(caret_quad_styled(
                                raw.0,
                                raw.1 + db.caret_offset.1,
                                h,
                                db.caret_offset,
                                color,
                                db.caret_style,
                                width,
                            ));
                        }
                        extra_specs.push((
                            cell_buf,
                            x + 10.0,
                            y + 8.0,
                            clamp_db(x, y, x + w, y + DB_ROW_H),
                            cell_color,
                        ));
                        // Draw `OPEN` / `CLOSE` side-peek pill on hovered Name cell.
                        if c == 0 && db.hover.hovered_row == Some(r) && !is_editing_cell {
                            let is_peeked = db.peeked_row_idx == Some(r);
                            let pill_w = if is_peeked { 68.0_f32 } else { 62.0_f32 };
                            let pill_h = 22.0_f32;
                            let px = x + w - pill_w - 8.0;
                            let py = y + (DB_ROW_H - pill_h) * 0.5;
                            self.last_db_hits
                                .push((px, py, pill_w, pill_h, DbHit::OpenRow(r)));
                            self.push_icon(
                                "panel-right",
                                muted_icon,
                                px + 6.0,
                                py + 4.5,
                                13.0,
                                0.8 + 0.2 * db.hover.open_pill,
                                &mut media_instances,
                                &mut media_draws,
                            );
                            let label = if is_peeked { "CLOSE" } else { "OPEN" };
                            let lc = faded(
                                self.theme.text_muted,
                                0.82 + 0.18 * db.hover.open_pill,
                            );
                            extra_specs.push((
                                Rc::new(make_cell(
                                    &mut self.font_system,
                                    label,
                                    10.5,
                                    true,
                                    lc,
                                    pill_w - 22.0,
                                )),
                                px + 22.0,
                                py + 3.0,
                                clamp_db(px, py, px + pill_w, py + pill_h),
                                lc,
                            ));
                        }
                    }
                    x += w;
                }
            }

            // `+ New page` inline row immediately below the last data row.
            if db.view_kind == DatabaseViewKind::Table {
                let ny = body_top + TABLE_HEADER_H + db.rows.len() as f32 * DB_ROW_H - db.scroll_y;
                if ny + DB_ROW_H >= body_top + TABLE_HEADER_H && ny <= self.logical_height() {
                    let hit_w = (origin_x + col_widths.iter().sum::<f32>() + DB_ADD_PROP_W)
                        .max(table_right)
                        - base_x;
                    self.last_db_hits
                        .push((base_x, ny, hit_w.max(200.0), DB_ROW_H, DbHit::NewPageRow));
                    self.push_icon(
                        "plus",
                        muted_icon,
                        base_x + 10.0,
                        ny + 11.0,
                        14.0,
                        0.68 + 0.32 * db.hover.new_page_row,
                        &mut media_instances,
                        &mut media_draws,
                    );
                    let np_color = faded(self.theme.text_muted, 0.72 + 0.28 * db.hover.new_page_row);
                    extra_specs.push((
                        Rc::new(make_cell(
                            &mut self.font_system,
                            "New page",
                            13.5,
                            false,
                            np_color,
                            180.0,
                        )),
                        base_x + 30.0,
                        ny + 8.0,
                        clamp_db(base_x, ny, table_right, ny + DB_ROW_H),
                        np_color,
                    ));
                }
            }

            // Popover overlay text and hit targets.
            if let Some(pop) = &db.popover
                && pop.alpha > 0.01
            {
                let (pw, ph) = match pop.kind {
                    DbPopoverKind::AddProperty => (296.0_f32, 310.0_f32),
                    DbPopoverKind::ViewSettings => (220.0_f32, 168.0_f32),
                    DbPopoverKind::NewMenu => (188.0_f32, 84.0_f32),
                    DbPopoverKind::ColumnMenu(_) => (188.0_f32, 124.0_f32),
                    DbPopoverKind::DatePicker(_, _) => (268.0_f32, 316.0_f32),
                };
                let px = pop
                    .anchor_x
                    .clamp(8.0, (self.logical_width() - pw - 8.0).max(8.0));
                let py = (pop.anchor_y + pop.y_offset).clamp(
                    TOOLBAR_H + 6.0,
                    (self.logical_height() - STATUS_H - ph - 8.0).max(TOOLBAR_H + 6.0),
                );
                let pop_bounds = clamp_db(px, py, px + pw, py + ph);
                self.last_db_hits
                    .push((px, py, pw, ph, DbHit::PopoverPanel));
                let p_text = faded(self.theme.text, pop.alpha);
                let p_muted = faded(self.theme.text_muted, pop.alpha);

                match pop.kind {
                    DbPopoverKind::AddProperty => {
                        overlay_specs.push((
                            Rc::new(make_cell(
                                &mut self.font_system,
                                "Add property",
                                13.0,
                                true,
                                p_muted,
                                pw - 24.0,
                            )),
                            px + 12.0,
                            py + 9.0,
                            pop_bounds,
                            p_muted,
                        ));
                        let name_y = py + 32.0;
                        self.last_db_hits
                            .push((px + 12.0, name_y, pw - 24.0, 28.0, DbHit::PopoverNameInput));
                        let name_str = if pop.name.is_empty() {
                            "Property name…"
                        } else {
                            &pop.name
                        };
                        let name_col = if pop.name.is_empty() { p_muted } else { p_text };
                        overlay_specs.push((
                            Rc::new(make_cell(
                                &mut self.font_system,
                                name_str,
                                13.5,
                                false,
                                name_col,
                                pw - 36.0,
                            )),
                            px + 18.0,
                            name_y + 4.0,
                            pop_bounds,
                            name_col,
                        ));
                        let list_top = py + 70.0;
                        let row_h = 24.0_f32;
                        let col_w = (pw - 20.0) * 0.5;
                        for (idx, (kind_id, label)) in
                            crate::app_database::ADD_PROPERTY_KINDS.iter().enumerate()
                        {
                            let r = idx / 2;
                            let c_idx = idx % 2;
                            let rx = px + 8.0 + c_idx as f32 * (col_w + 4.0);
                            let ry = list_top + r as f32 * row_h;
                            self.last_db_hits.push((
                                rx,
                                ry,
                                col_w,
                                row_h,
                                DbHit::PopoverKind(idx),
                            ));
                            let glyph = crate::app_database::property_kind_glyph(kind_id);
                            let line = format!("{glyph}  {label}");
                            let c = if idx == pop.selected_kind_idx {
                                p_text
                            } else {
                                p_muted
                            };
                            overlay_specs.push((
                                Rc::new(make_cell(
                                    &mut self.font_system,
                                    &line,
                                    12.5,
                                    idx == pop.selected_kind_idx,
                                    c,
                                    col_w - 10.0,
                                )),
                                rx + 7.0,
                                ry + 2.0,
                                pop_bounds,
                                c,
                            ));
                        }
                        let btn_y = py + ph - 38.0;
                        self.last_db_hits.push((
                            px + 12.0,
                            btn_y,
                            pw - 24.0,
                            26.0,
                            DbHit::PopoverConfirm,
                        ));
                        let on_btn = Color::rgba(255, 255, 255, (pop.alpha * 255.0) as u8);
                        overlay_specs.push((
                            Rc::new(make_cell(
                                &mut self.font_system,
                                "Create property",
                                13.0,
                                true,
                                on_btn,
                                pw - 24.0,
                            )),
                            px + 92.0,
                            btn_y + 3.0,
                            pop_bounds,
                            on_btn,
                        ));
                    }
                    DbPopoverKind::DatePicker(_, _) => {
                        // Top date display text.
                        let top_label = match pop.selected_date {
                            Some((y, m, d)) => crate::app_database::format_date_short(y, m, d),
                            None => "Select a date".to_owned(),
                        };
                        let top_col = if pop.selected_date.is_some() {
                            p_text
                        } else {
                            p_muted
                        };
                        overlay_specs.push((
                            Rc::new(make_cell(
                                &mut self.font_system,
                                &top_label,
                                13.5,
                                false,
                                top_col,
                                pw - 40.0,
                            )),
                            px + 22.0,
                            py + 17.0,
                            pop_bounds,
                            top_col,
                        ));

                        // Month header row (`Dec 2026`, `Today`, `<`, `>`).
                        let hdr_y = py + 50.0;
                        let month_title = format!(
                            "{} {}",
                            crate::app_database::month_name_short(pop.cal_month),
                            pop.cal_year
                        );
                        overlay_specs.push((
                            Rc::new(make_cell(
                                &mut self.font_system,
                                &month_title,
                                13.5,
                                true,
                                p_text,
                                110.0,
                            )),
                            px + 16.0,
                            hdr_y + 2.0,
                            pop_bounds,
                            p_text,
                        ));
                        self.last_db_hits
                            .push((px + pw - 108.0, hdr_y, 46.0, 22.0, DbHit::DateToday));
                        overlay_specs.push((
                            Rc::new(make_cell(
                                &mut self.font_system,
                                "Today",
                                12.0,
                                false,
                                p_muted,
                                46.0,
                            )),
                            px + pw - 102.0,
                            hdr_y + 2.0,
                            pop_bounds,
                            p_muted,
                        ));
                        self.last_db_hits
                            .push((px + pw - 58.0, hdr_y, 22.0, 22.0, DbHit::DatePrevMonth));
                        overlay_specs.push((
                            Rc::new(make_cell(
                                &mut self.font_system,
                                "‹",
                                15.0,
                                false,
                                p_muted,
                                20.0,
                            )),
                            px + pw - 51.0,
                            hdr_y,
                            pop_bounds,
                            p_muted,
                        ));
                        self.last_db_hits
                            .push((px + pw - 34.0, hdr_y, 22.0, 22.0, DbHit::DateNextMonth));
                        overlay_specs.push((
                            Rc::new(make_cell(
                                &mut self.font_system,
                                "›",
                                15.0,
                                false,
                                p_muted,
                                20.0,
                            )),
                            px + pw - 27.0,
                            hdr_y,
                            pop_bounds,
                            p_muted,
                        ));

                        // Weekday headers.
                        let grid_x = px + 14.0;
                        let cell_w = (pw - 28.0) / 7.0;
                        for (c_idx, wd) in ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"].iter().enumerate() {
                            let cx = grid_x + c_idx as f32 * cell_w;
                            overlay_specs.push((
                                Rc::new(make_cell(
                                    &mut self.font_system,
                                    wd,
                                    11.5,
                                    false,
                                    p_muted,
                                    cell_w,
                                )),
                                cx + 9.0,
                                py + 76.0,
                                pop_bounds,
                                p_muted,
                            ));
                        }

                        // 6x7 day numbers & hits.
                        let grid_y = py + 98.0;
                        let cell_h = 28.0_f32;
                        let first_wd =
                            crate::app_database::weekday_of(pop.cal_year, pop.cal_month, 1) as i32;
                        let dim =
                            crate::app_database::days_in_month(pop.cal_year, pop.cal_month) as i32;
                        let (prev_y, prev_m) = if pop.cal_month == 1 {
                            (pop.cal_year - 1, 12)
                        } else {
                            (pop.cal_year, pop.cal_month - 1)
                        };
                        let prev_dim = crate::app_database::days_in_month(prev_y, prev_m) as i32;
                        let (next_y, next_m) = if pop.cal_month == 12 {
                            (pop.cal_year + 1, 1)
                        } else {
                            (pop.cal_year, pop.cal_month + 1)
                        };
                        for slot in 0..42i32 {
                            let r = slot / 7;
                            let c_idx = slot % 7;
                            let day_offset = slot - first_wd + 1;
                            let (dy, dm, dd, in_month) = if day_offset < 1 {
                                (prev_y, prev_m, (prev_dim + day_offset) as u32, false)
                            } else if day_offset > dim {
                                (next_y, next_m, (day_offset - dim) as u32, false)
                            } else {
                                (pop.cal_year, pop.cal_month, day_offset as u32, true)
                            };
                            let cx = grid_x + c_idx as f32 * cell_w;
                            let cy = grid_y + r as f32 * cell_h;
                            self.last_db_hits.push((
                                cx,
                                cy,
                                cell_w,
                                cell_h,
                                DbHit::DateDay(dy, dm, dd),
                            ));
                            let is_sel = pop.selected_date == Some((dy, dm, dd));
                            let num_str = dd.to_string();
                            let pad_x = if dd < 10 { 13.0 } else { 9.0 };
                            let col = if is_sel {
                                Color::rgba(255, 255, 255, (pop.alpha * 255.0) as u8)
                            } else if in_month {
                                p_text
                            } else {
                                faded(self.theme.text_muted, pop.alpha * 0.55)
                            };
                            overlay_specs.push((
                                Rc::new(make_cell(
                                    &mut self.font_system,
                                    &num_str,
                                    12.5,
                                    is_sel,
                                    col,
                                    cell_w,
                                )),
                                cx + pad_x,
                                cy + 5.0,
                                pop_bounds,
                                col,
                            ));
                        }

                        // `Clear` action row.
                        let div_y = py + ph - 44.0;
                        self.last_db_hits.push((
                            px + 6.0,
                            div_y + 6.0,
                            pw - 12.0,
                            32.0,
                            DbHit::DateClear,
                        ));
                        overlay_specs.push((
                            Rc::new(make_cell(
                                &mut self.font_system,
                                "Clear",
                                13.0,
                                false,
                                p_text,
                                pw - 28.0,
                            )),
                            px + 16.0,
                            div_y + 12.0,
                            pop_bounds,
                            p_text,
                        ));
                    }
                    DbPopoverKind::ViewSettings => {
                        overlay_specs.push((
                            Rc::new(make_cell(
                                &mut self.font_system,
                                "Layout",
                                12.5,
                                true,
                                p_muted,
                                pw - 24.0,
                            )),
                            px + 12.0,
                            py + 10.0,
                            pop_bounds,
                            p_muted,
                        ));
                        let views = [
                            ("Table", DatabaseViewKind::Table),
                            ("Board", DatabaseViewKind::Board),
                            ("Calendar", DatabaseViewKind::Calendar),
                        ];
                        let list_top = py + 32.0;
                        let row_h = 30.0_f32;
                        for (idx, (label, vkind)) in views.iter().enumerate() {
                            let ry = list_top + idx as f32 * row_h;
                            self.last_db_hits.push((
                                px + 6.0,
                                ry,
                                pw - 12.0,
                                row_h,
                                DbHit::PopoverViewSwitch(*vkind),
                            ));
                            let active = pop.active_view_kind == *vkind;
                            let txt = if active {
                                format!("✓  {label}")
                            } else {
                                format!("    {label}")
                            };
                            overlay_specs.push((
                                Rc::new(make_cell(
                                    &mut self.font_system,
                                    &txt,
                                    13.5,
                                    active,
                                    if active { p_text } else { p_muted },
                                    pw - 24.0,
                                )),
                                px + 14.0,
                                ry + 5.0,
                                pop_bounds,
                                if active { p_text } else { p_muted },
                            ));
                        }
                        let info = format!(
                            "{} filter(s) · {} sort(s)",
                            pop.filter_count, pop.sort_count
                        );
                        overlay_specs.push((
                            Rc::new(make_cell(
                                &mut self.font_system,
                                &info,
                                12.5,
                                false,
                                p_muted,
                                pw - 24.0,
                            )),
                            px + 12.0,
                            py + ph - 32.0,
                            pop_bounds,
                            p_muted,
                        ));
                    }
                    DbPopoverKind::NewMenu => {
                        let list_top = py + 10.0;
                        let row_h = 30.0_f32;
                        for (idx, label) in ["+  New page", "+  Add property"].iter().enumerate() {
                            let ry = list_top + idx as f32 * row_h;
                            self.last_db_hits.push((
                                px + 6.0,
                                ry,
                                pw - 12.0,
                                row_h,
                                DbHit::PopoverNewAction(idx),
                            ));
                            overlay_specs.push((
                                Rc::new(make_cell(
                                    &mut self.font_system,
                                    label,
                                    13.5,
                                    false,
                                    p_text,
                                    pw - 24.0,
                                )),
                                px + 14.0,
                                ry + 5.0,
                                pop_bounds,
                                p_text,
                            ));
                        }
                    }
                    DbPopoverKind::ColumnMenu(_) => {
                        let list_top = py + 12.0;
                        let row_h = 32.0_f32;
                        let items = [
                            "Sort ascending",
                            "Sort descending",
                            if pop.column_is_title {
                                "Delete (locked)"
                            } else {
                                "Delete property"
                            },
                        ];
                        for (idx, label) in items.iter().enumerate() {
                            let ry = list_top + idx as f32 * row_h;
                            self.last_db_hits.push((
                                px + 6.0,
                                ry,
                                pw - 12.0,
                                row_h,
                                DbHit::PopoverColAction(idx),
                            ));
                            let c = if idx == 2 && pop.column_is_title {
                                p_muted
                            } else {
                                p_text
                            };
                            overlay_specs.push((
                                Rc::new(make_cell(
                                    &mut self.font_system,
                                    label,
                                    13.5,
                                    false,
                                    c,
                                    pw - 24.0,
                                )),
                                px + 14.0,
                                ry + 6.0,
                                pop_bounds,
                                c,
                            ));
                        }
                    }
                }
            }
        }

        if sidebar.open {
            self.last_sidebar_hits.clear();
            // Rows slide horizontally with the panel's moving right
            // edge, mirroring the right panel's `panel_x` offset:
            // zero when settled, negative while closing/opening.
            let slide_offset = sidebar.width - sidebar.target_width;
            for row in &sidebar.rows {
                self.last_sidebar_hits.push((
                    CARD_GAP,
                    row.y + row.y_offset,
                    (sidebar.width - CARD_GAP).max(0.0),
                    SIDEBAR_ROW_H,
                    row.node_id.clone(),
                ));
                let mut buf = Buffer::new(&mut self.font_system, Metrics::new(15.0, 20.0));
                let text_x = CARD_GAP
                    + slide_offset
                    + 10.0
                    + row.depth as f32 * 16.0
                    + 18.0
                    + 2.0 * row.hover_p;
                let right_pad = if row.deletable { 30.0 } else { 8.0 };
                buf.set_size(Some((sidebar.width - text_x - right_pad).max(20.0)), None);
                buf.set_ellipsize(glyphon::cosmic_text::Ellipsize::End(
                    glyphon::cosmic_text::EllipsizeHeightLimit::Lines(1),
                ));
                let attrs =
                    Attrs::new()
                        .family(Family::Name(&self.ui_font))
                        .color(if row.selected {
                            faded(self.theme.text_bright, row.alpha)
                        } else {
                            faded(self.theme.text, row.alpha)
                        });
                buf.set_text(&row.label, &attrs, Shaping::Advanced, None);
                buf.shape_until_scroll(&mut self.font_system, false);
                if sidebar.focused {
                    self.push_row_caret(&buf, text_x, row, sidebar.width, &mut quads);
                }
                extra_specs.push((
                    Rc::new(buf),
                    text_x,
                    row.y + row.y_offset + 3.0,
                    TextBounds {
                        left: 0,
                        top: row.y as i32,
                        right: sidebar.width as i32,
                        bottom: (row.y + SIDEBAR_ROW_H) as i32,
                    },
                    faded(self.theme.text, row.alpha),
                ));
            }
        }

        if let Some(sw) = switcher {
            self.last_switcher_hits.clear();
            if let Some((panel_x, panel_y, panel_w, panel_h)) = switcher_rect {
                let query_text = if sw.query.is_empty() {
                    "Search pages, blocks, databases, files…".to_owned()
                } else {
                    sw.query.clone()
                };
                let query_rgb = if sw.query.is_empty() {
                    (218, 225, 234)
                } else {
                    (240, 243, 248)
                };
                self.push_overlay_text(
                    &mut overlay_specs,
                    &query_text,
                    panel_x + 16.0,
                    panel_y + 10.0,
                    TextBounds {
                        left: panel_x as i32,
                        top: panel_y as i32,
                        right: (panel_x + panel_w) as i32,
                        bottom: (panel_y + 44.0) as i32,
                    },
                    query_rgb,
                    (240, 243, 248),
                    sw.alpha,
                    17.0,
                    24.0,
                    panel_w - 32.0,
                );
                {
                    let mut caret_query_buf: Option<Rc<Buffer>> = None;
                    let raw = if sw.query.is_empty() {
                        // No query yet: caret at the placeholder's
                        // start (single-caret rule hides the doc
                        // caret while the switcher is open).
                        (panel_x + 16.0, panel_y + 10.0, 24.0)
                    } else {
                        let ui_font = self.ui_font.clone();
                        let query_rgb = self.theme.popup_text((240, 243, 248));
                        let qbuf = self.label_buffer(
                            &sw.query,
                            17.0,
                            Color::rgb(query_rgb.0, query_rgb.1, query_rgb.2),
                            &ui_font,
                        );
                        self.push_range_quads(
                            &qbuf,
                            panel_x + 16.0,
                            panel_y + 10.0,
                            24.0,
                            &sw.sel,
                            &sw.flash,
                            sw.alpha.clamp(0.0, 1.0),
                            panel_x + panel_w - 8.0,
                            &mut overlay_quads,
                        );
                        let caret_byte = sw.caret_byte.min(sw.query.len());
                        let (cx, _) =
                            compute_cursor_pos(&qbuf, caret_byte, sw.query.is_empty(), false);
                        caret_query_buf = Some(qbuf);
                        (
                            (panel_x + 16.0 + cx).min(panel_x + panel_w - 10.0),
                            panel_y + 10.0,
                            24.0,
                        )
                    };
                    self.last_switcher_caret_screen = Some(raw);
                    let width = caret_block_width(
                        caret_query_buf.as_deref(),
                        sw.caret_byte.min(sw.query.len()),
                        sw.query.is_empty(),
                        24.0,
                        false,
                    );
                    overlay_quads.push(caret_quad_styled(
                        raw.0,
                        raw.1 + sw.caret_offset.1,
                        raw.2,
                        sw.caret_offset,
                        self.caret_color(sw.alpha.clamp(0.0, 1.0)),
                        sw.caret_style,
                        width,
                    ));
                }
                // Filter-scope hint line.
                if panel_h > 50.0 {
                    self.push_overlay_text(
                        &mut overlay_specs,
                        &sw.filter_label,
                        panel_x + 16.0,
                        panel_y + 47.0,
                        TextBounds {
                            left: panel_x as i32,
                            top: (panel_y + 44.0) as i32,
                            right: (panel_x + panel_w) as i32,
                            bottom: (panel_y + 68.0) as i32,
                        },
                        (212, 220, 230),
                        (212, 220, 230),
                        sw.alpha,
                        12.0,
                        16.0,
                        panel_w - 32.0,
                    );
                }
                for (i, row) in sw.rows.iter().enumerate() {
                    let y = panel_y + 68.0 + i as f32 * 28.0;
                    if y + 28.0 > panel_y + panel_h + 0.5 {
                        break;
                    }
                    let is_selected = row.hit_index == Some(sw.selected);
                    let is_header = row.header.is_some();
                    if let Some(hit_index) = row.hit_index {
                        self.last_switcher_hits
                            .push((panel_x, y, panel_w, 28.0, hit_index));
                    }
                    let text_x = panel_x + 36.0;
                    let title_w = (panel_w - 36.0 - 16.0).max(60.0);
                    let label = if is_header {
                        row.header.clone().unwrap_or_default()
                    } else if row.sub_hi.is_empty() {
                        row.title_hi.clone()
                    } else {
                        format!("{} \u{2014} {}", row.title_hi, row.sub_hi)
                    };
                    let mut buf = Buffer::new(&mut self.font_system, Metrics::new(15.0, 20.0));
                    buf.set_size(Some(if is_header { panel_w - 32.0 } else { title_w }), None);
                    buf.set_ellipsize(glyphon::cosmic_text::Ellipsize::End(
                        glyphon::cosmic_text::EllipsizeHeightLimit::Lines(1),
                    ));
                    let row_rgb = if is_header {
                        (242, 245, 250)
                    } else if is_selected || sw.hover_p.get(i).copied().unwrap_or(0.0) > 0.5 {
                        (240, 243, 248)
                    } else {
                        (235, 240, 248)
                    };
                    let mut attrs = Attrs::new()
                        .family(Family::Name(&self.ui_font))
                        .color(faded(self.theme.popup_text(row_rgb), sw.alpha));
                    if is_header {
                        attrs = attrs.weight(Weight::BOLD);
                    }
                    if label.contains('[') {
                        // `[match]` markers: highlighted term runs in
                        // bright blue bold, markers stripped.
                        let mut spans: Vec<(String, Attrs)> = Vec::new();
                        let mut cur = String::new();
                        let mut hi = false;
                        let hi_attrs = attrs
                            .clone()
                            .color(self.theme.link_color())
                            .weight(Weight::BOLD);
                        for ch in label.chars() {
                            match ch {
                                '[' => {
                                    if !cur.is_empty() {
                                        spans.push((std::mem::take(&mut cur), attrs.clone()));
                                    }
                                    hi = true;
                                }
                                ']' => {
                                    if !cur.is_empty() {
                                        spans.push((std::mem::take(&mut cur), hi_attrs.clone()));
                                    }
                                    hi = false;
                                }
                                _ => cur.push(ch),
                            }
                        }
                        if !cur.is_empty() {
                            let a = if hi { hi_attrs } else { attrs.clone() };
                            spans.push((cur, a));
                        }
                        buf.set_rich_text(
                            spans.iter().map(|(t, a)| (t.as_str(), a.clone())),
                            &attrs,
                            Shaping::Advanced,
                            None,
                        );
                    } else {
                        buf.set_text(&label, &attrs, Shaping::Advanced, None);
                    }
                    buf.shape_until_scroll(&mut self.font_system, false);
                    overlay_specs.push((
                        Rc::new(buf),
                        if is_header { panel_x + 16.0 } else { text_x },
                        y + 4.0,
                        TextBounds {
                            left: panel_x as i32,
                            top: y as i32,
                            right: (panel_x + panel_w) as i32,
                            bottom: (y + 28.0) as i32,
                        },
                        faded(self.theme.popup_text(self.theme.text), sw.alpha),
                    ));
                }
            }
        }

        if right.open {
            let panel_x = self.logical_width() - right.width;
            self.last_right_hits.clear();
            for row in &right.rows {
                self.last_right_hits.push((
                    panel_x,
                    row.y + row.y_offset,
                    right.width,
                    SIDEBAR_ROW_H,
                    row.node_id.clone(),
                ));
                let mut row_buf = Buffer::new(&mut self.font_system, Metrics::new(15.0, 20.0));
                let text_x = panel_x + 10.0 + row.depth as f32 * 16.0 + 18.0 + 2.0 * row.hover_p;
                let right_pad = if row.deletable { 30.0 } else { 8.0 };
                row_buf.set_size(
                    Some((right.width - (text_x - panel_x) - right_pad).max(20.0)),
                    None,
                );
                row_buf.set_ellipsize(glyphon::cosmic_text::Ellipsize::End(
                    glyphon::cosmic_text::EllipsizeHeightLimit::Lines(1),
                ));
                let attrs =
                    Attrs::new()
                        .family(Family::Name(&self.ui_font))
                        .color(if row.selected {
                            faded(self.theme.text_bright, row.alpha)
                        } else {
                            faded(self.theme.text, row.alpha)
                        });
                row_buf.set_text(&row.label, &attrs, Shaping::Advanced, None);
                row_buf.shape_until_scroll(&mut self.font_system, false);
                if right.focused {
                    self.push_row_caret(&row_buf, text_x, row, self.logical_width(), &mut quads);
                }
                extra_specs.push((
                    Rc::new(row_buf),
                    text_x,
                    row.y + row.y_offset + 3.0,
                    TextBounds {
                        left: panel_x as i32,
                        top: row.y as i32,
                        right: self.logical_width() as i32,
                        bottom: (row.y + SIDEBAR_ROW_H) as i32,
                    },
                    faded(self.theme.text, row.alpha),
                ));
            }
        }

        // Slash-command popup text.
        self.last_slash_hits.clear();
        if let (Some(sw), Some((px, py, pw, _ph))) = (slash, slash_rect) {
            let query_text = format!("/{}", sw.query);
            self.push_overlay_text(
                &mut overlay_specs,
                &query_text,
                px + 12.0,
                py + 10.0,
                TextBounds {
                    left: px as i32,
                    top: py as i32,
                    right: (px + pw) as i32,
                    bottom: (py + 40.0) as i32,
                },
                (240, 243, 248),
                (240, 243, 248),
                sw.alpha,
                17.0,
                24.0,
                pw - 24.0,
            );
            for (i, label) in sw.rows.iter().enumerate() {
                let y = py + 40.0 + i as f32 * 28.0;
                self.last_slash_hits.push((px, y, pw, 28.0, i));
                self.push_overlay_text(
                    &mut overlay_specs,
                    label,
                    px + 12.0,
                    y + 4.0,
                    TextBounds {
                        left: px as i32,
                        top: y as i32,
                        right: (px + pw) as i32,
                        bottom: (y + 28.0) as i32,
                    },
                    if i == sw.selected || sw.hover_p.get(i).copied().unwrap_or(0.0) > 0.5 {
                        (240, 243, 248)
                    } else {
                        (233, 239, 247)
                    },
                    (235, 240, 248),
                    sw.alpha,
                    15.0,
                    20.0,
                    pw - 24.0,
                );
            }
        }

        // `[[` link-completion popup text.
        self.last_link_popup_hits.clear();
        if let (Some(lp), Some((px, py, pw, _ph))) = (link_popup, link_popup_rect) {
            let query_text = format!("[[{}", lp.query);
            self.push_overlay_text(
                &mut overlay_specs,
                &query_text,
                px + 12.0,
                py + 10.0,
                TextBounds {
                    left: px as i32,
                    top: py as i32,
                    right: (px + pw) as i32,
                    bottom: (py + 40.0) as i32,
                },
                (240, 243, 248),
                (240, 243, 248),
                lp.alpha,
                17.0,
                24.0,
                pw - 24.0,
            );
            for (i, label) in lp.rows.iter().enumerate() {
                let y = py + 40.0 + i as f32 * 28.0;
                self.last_link_popup_hits.push((px, y, pw, 28.0, i));
                self.push_overlay_text(
                    &mut overlay_specs,
                    label,
                    px + 12.0,
                    y + 4.0,
                    TextBounds {
                        left: px as i32,
                        top: y as i32,
                        right: (px + pw) as i32,
                        bottom: (y + 28.0) as i32,
                    },
                    if i == lp.selected || lp.hover_p.get(i).copied().unwrap_or(0.0) > 0.5 {
                        (240, 243, 248)
                    } else {
                        (233, 239, 247)
                    },
                    (235, 240, 248),
                    lp.alpha,
                    15.0,
                    20.0,
                    pw - 24.0,
                );
            }
        }

        // Link hover preview card content.
        if let (Some(lp), Some((px, py, pw, ph))) = (link_preview, link_preview_rect) {
            let bounds = TextBounds {
                left: px as i32,
                top: py as i32,
                right: (px + pw) as i32,
                bottom: (py + ph) as i32,
            };
            if let Some(db) = &lp.database {
                // Breadcrumb row: database icon + workspace / parent.
                self.push_icon(
                    "table",
                    &self.theme.icon.clone(),
                    px + 12.0,
                    py + 10.0,
                    16.0,
                    0.9,
                    &mut overlay_media_instances,
                    &mut overlay_media_draws,
                );
                self.push_overlay_text(
                    &mut overlay_specs,
                    &db.crumb,
                    px + 34.0,
                    py + 9.0,
                    bounds,
                    (165, 175, 190),
                    (165, 175, 190),
                    lp.alpha,
                    12.0,
                    18.0,
                    pw - 46.0,
                );
                self.push_overlay_bold_text(
                    &mut overlay_specs,
                    &db.title,
                    px + 12.0,
                    py + 33.0,
                    bounds,
                    (240, 243, 248),
                    lp.alpha,
                    16.0,
                    22.0,
                    pw - 24.0,
                );
                // Miniature table preview with a blue "New" action.
                let (tx, ty, tw, th) = (px + 12.0, py + 62.0, pw - 24.0, 104.0);
                let border = self.theme.border4(lp.alpha * 0.75);
                overlay_quads.push(QuadInstance {
                    pos: [tx, ty],
                    size: [tw, th],
                    color: self.theme.panel4(lp.alpha * 0.55),
                });
                overlay_quads.push(QuadInstance {
                    pos: [tx, ty],
                    size: [tw, 26.0],
                    color: self.theme.raised4(lp.alpha * 0.55),
                });
                for r in 1..4 {
                    overlay_quads.push(QuadInstance {
                        pos: [tx, ty + 26.0 * r as f32],
                        size: [tw, 1.0],
                        color: border,
                    });
                }
                let ncols = db.columns.len().clamp(1, 3);
                let col_w = tw / ncols as f32;
                for c in 1..ncols {
                    overlay_quads.push(QuadInstance {
                        pos: [tx + col_w * c as f32, ty],
                        size: [1.0, th],
                        color: border,
                    });
                }
                let btn_w = 44.0;
                let btn_h = 18.0;
                let btn_x = tx + tw - btn_w - 6.0;
                let btn_y = ty + 4.0;
                Self::push_rounded_rect(
                    &mut overlay_quads,
                    btn_x,
                    btn_y,
                    btn_w,
                    btn_h,
                    4.0,
                    self.theme.accent4(lp.alpha),
                );
                self.push_overlay_text(
                    &mut overlay_specs,
                    &db.button_label,
                    btn_x + 6.0,
                    btn_y + 2.0,
                    bounds,
                    (255, 255, 255),
                    (255, 255, 255),
                    lp.alpha,
                    11.0,
                    14.0,
                    btn_w - 12.0,
                );
                for (c, title) in db.columns.iter().take(3).enumerate() {
                    self.push_overlay_text(
                        &mut overlay_specs,
                        title,
                        tx + 8.0 + c as f32 * col_w,
                        ty + 5.0,
                        bounds,
                        (175, 185, 200),
                        (175, 185, 200),
                        lp.alpha,
                        11.0,
                        15.0,
                        (col_w - 12.0).max(20.0),
                    );
                }
                for (r, row) in db.rows.iter().take(3).enumerate() {
                    for (c, cell) in row.iter().take(3).enumerate() {
                        if cell.is_empty() {
                            continue;
                        }
                        self.push_overlay_text(
                            &mut overlay_specs,
                            cell,
                            tx + 8.0 + c as f32 * col_w,
                            ty + 26.0 + r as f32 * 26.0 + 5.0,
                            bounds,
                            (205, 213, 226),
                            (205, 213, 226),
                            lp.alpha,
                            11.0,
                            15.0,
                            (col_w - 12.0).max(20.0),
                        );
                    }
                }
            } else {
                for (i, line) in lp.lines.iter().enumerate() {
                    let y = py + 10.0 + i as f32 * 20.0;
                    let rgb = if i == 0 {
                        if lp.broken {
                            (255, 150, 150)
                        } else {
                            (240, 243, 248)
                        }
                    } else {
                        (200, 210, 226)
                    };
                    self.push_overlay_text(
                        &mut overlay_specs,
                        line,
                        px + 12.0,
                        y,
                        bounds,
                        rgb,
                        rgb,
                        lp.alpha,
                        14.0,
                        19.0,
                        pw - 24.0,
                    );
                }
            }
        }

        // Debug block labels (`[idx] Kind · W×H` above each
        // visible block's border).
        if self.debug_borders {
            for i in 0..self.last_debug_labels.len() {
                let (lx, ly, label) = self.last_debug_labels[i].clone();
                self.push_overlay_text(
                    &mut overlay_specs,
                    &label,
                    lx + 3.0,
                    ly,
                    TextBounds {
                        left: (lx - 2.0) as i32,
                        top: (ly - 2.0) as i32,
                        right: (lx + 260.0) as i32,
                        bottom: (ly + 16.0) as i32,
                    },
                    (255, 180, 120),
                    (255, 180, 120),
                    1.0,
                    11.0,
                    14.0,
                    260.0,
                );
            }
        }

        // Settings page texts (title + label/value rows in the
        // document column of the center panel).
        self.last_settings_hits.clear();
        if let (Some(sv), Some((px, py, pw, ph))) = (settings, settings_rect) {
            let settings_column_width = 720.0f32.min((pw - 2.0 * MARGIN_LEFT).max(100.0));
            let settings_base_x = px + ((pw - settings_column_width) / 2.0).max(MARGIN_LEFT);
            let settings_content_top = py + MARGIN_TOP;
            let page_bounds = TextBounds {
                left: px as i32,
                top: py as i32,
                right: (px + pw) as i32,
                bottom: (py + ph) as i32,
            };
            let mut title_buf = Buffer::new(&mut self.font_system, Metrics::new(26.0, 34.0));
            title_buf.set_size(Some(settings_column_width), None);
            title_buf.set_text(
                "Settings",
                &Attrs::new()
                    .family(Family::Name(&self.ui_font))
                    .weight(Weight::BOLD)
                    .color(faded(self.theme.text_bright, sv.alpha)),
                Shaping::Advanced,
                None,
            );
            title_buf.shape_until_scroll(&mut self.font_system, false);
            extra_specs.push((
                Rc::new(title_buf),
                settings_base_x + 12.0,
                settings_content_top + 8.0 + sv.y_offset,
                page_bounds,
                faded(self.theme.text_bright, sv.alpha),
            ));
            for (i, (label, value)) in sv.rows.iter().enumerate() {
                if i < sv.first_row {
                    continue;
                }
                let y =
                    settings_content_top + 56.0 + (i - sv.first_row) as f32 * 34.0 + sv.y_offset;
                if y > py + ph - 30.0 {
                    break;
                }
                // Rows covered by the open font dropdown still draw
                // their label (left of the right-aligned panel, hence
                // uncovered), but their value sits behind the panel
                // and is suppressed, as is their hit rect.
                let covered_by_dropdown =
                    font_dropdown_rect.is_some_and(|(_, dy, _, dh)| y < dy + dh && y + 30.0 > dy);
                if !covered_by_dropdown {
                    // Hit height is the full 34px row pitch (the
                    // 30px selection bar leaves a 4px dead band
                    // that was neither clickable nor hoverable).
                    self.last_settings_hits.push((
                        settings_base_x,
                        y,
                        settings_column_width,
                        34.0,
                        i,
                    ));
                }
                let selected = i == sv.selected;
                let color = if selected || sv.hover_p.get(i).copied().unwrap_or(0.0) > 0.5 {
                    faded(self.theme.text_bright, sv.alpha)
                } else {
                    faded(self.theme.text, sv.alpha)
                };
                let attrs = Attrs::new()
                    .family(Family::Name(&self.ui_font))
                    .color(color);
                let mut label_buf = Buffer::new(&mut self.font_system, Metrics::new(15.0, 20.0));
                label_buf.set_size(Some(settings_column_width), None);
                label_buf.set_text(label, &attrs, Shaping::Advanced, None);
                label_buf.shape_until_scroll(&mut self.font_system, false);
                extra_specs.push((
                    Rc::new(label_buf),
                    settings_base_x + 12.0,
                    y + 5.0,
                    page_bounds,
                    color,
                ));
                if !covered_by_dropdown {
                    let mut value_buf =
                        Buffer::new(&mut self.font_system, Metrics::new(15.0, 20.0));
                    value_buf.set_size(Some(settings_column_width), None);
                    value_buf.set_text(value, &attrs, Shaping::Advanced, None);
                    value_buf.shape_until_scroll(&mut self.font_system, false);
                    let value_w = value_buf
                        .layout_runs()
                        .next()
                        .map(|run| run.line_w)
                        .unwrap_or(0.0);
                    let value_inset = if sv.blur.is_some_and(|(brow, _)| brow == i) {
                        144.0
                    } else {
                        12.0
                    };
                    extra_specs.push((
                        Rc::new(value_buf),
                        settings_base_x + settings_column_width - value_inset - value_w,
                        y + 5.0,
                        page_bounds,
                        color,
                    ));
                }
            }
        }

        // Block gutter context menu texts.
        let (block_menu_rect, block_submenu_rect) = self.last_block_menu_panels;
        self.last_block_menu_hits.clear();
        self.last_block_submenu_hits.clear();
        if let (Some(menu), Some((px, py, pw, _ph))) = (block_menu, block_menu_rect) {
            for (i, item) in menu.items.iter().enumerate() {
                let ry = py + 4.0 + i as f32 * 28.0;
                self.last_block_menu_hits.push((px, ry, pw, 28.0, i));
                let base_rgb = if item.danger {
                    (255, 139, 139)
                } else if item.disabled {
                    (154, 163, 177)
                } else if i == menu.selected || menu.hover_p.get(i).copied().unwrap_or(0.0) > 0.5 {
                    (240, 243, 248)
                } else {
                    (233, 239, 247)
                };
                let bounds = TextBounds {
                    left: px as i32,
                    top: ry as i32,
                    right: (px + pw) as i32,
                    bottom: (ry + 28.0) as i32,
                };
                self.push_overlay_text(
                    &mut overlay_specs,
                    &item.label,
                    px + 12.0,
                    ry + 4.0,
                    bounds,
                    base_rgb,
                    base_rgb,
                    menu.alpha,
                    15.0,
                    20.0,
                    pw - 24.0,
                );
                if let Some(shortcut) = &item.shortcut {
                    let mut sbuf = Buffer::new(&mut self.font_system, Metrics::new(15.0, 20.0));
                    sbuf.set_size(None, None);
                    sbuf.set_text(
                        shortcut,
                        &Attrs::new()
                            .family(Family::Name(&self.ui_font))
                            .color(faded(
                                self.theme.popup_text(self.theme.text_faint),
                                menu.alpha,
                            )),
                        Shaping::Advanced,
                        None,
                    );
                    sbuf.shape_until_scroll(&mut self.font_system, false);
                    let swd = sbuf
                        .layout_runs()
                        .next()
                        .map(|run| run.line_w)
                        .unwrap_or(0.0);
                    overlay_specs.push((
                        Rc::new(sbuf),
                        px + pw - 12.0 - swd,
                        ry + 4.0,
                        bounds,
                        faded(self.theme.popup_text(self.theme.text_faint), menu.alpha),
                    ));
                }
            }
            if let (Some(sub), Some((sx, sy, sw2, _sh))) = (&menu.submenu, block_submenu_rect) {
                for (i, item) in sub
                    .items
                    .iter()
                    .enumerate()
                    .skip(sub.start)
                    .take(sub.visible)
                {
                    let ry = sy + 4.0 + (i - sub.start) as f32 * 28.0;
                    self.last_block_submenu_hits.push((sx, ry, sw2, 28.0, i));
                    let base_rgb =
                        if i == sub.selected || sub.hover_p.get(i).copied().unwrap_or(0.0) > 0.5 {
                            (240, 243, 248)
                        } else {
                            (233, 239, 247)
                        };
                    self.push_overlay_text(
                        &mut overlay_specs,
                        &item.label,
                        sx + 32.0,
                        ry + 4.0,
                        TextBounds {
                            left: sx as i32,
                            top: ry as i32,
                            right: (sx + sw2) as i32,
                            bottom: (ry + 28.0) as i32,
                        },
                        base_rgb,
                        base_rgb,
                        sub.alpha,
                        15.0,
                        20.0,
                        // Label starts at sx+32: width must end
                        // 12px inside the right edge (was sw2-24,
                        // spilling 8px past the panel, clipped).
                        sw2 - 44.0,
                    );
                }
            }
        }

        // Font dropdown texts (options under the selected settings row).
        self.last_font_dropdown_hits.clear();
        if let (Some(sv), Some((dd_x, dd_y, dd_w, _dd_h))) = (settings, font_dropdown_rect)
            && let Some(dd) = &sv.dropdown
        {
            for (i, label) in dd.options.iter().enumerate() {
                let y = dd_y + 4.0 + i as f32 * 24.0;
                // Grow animation: options below the drawn edge aren't
                // visible (or clickable) yet.
                if y + 24.0 > dd_y + _dd_h {
                    break;
                }
                self.last_font_dropdown_hits.push((dd_x, y, dd_w, 24.0, i));
                let selected = i == dd.selected_in_window;
                self.push_overlay_text(
                    &mut overlay_specs,
                    label,
                    dd_x + 12.0,
                    // Spec top +1 (not +2): pixel-measured glyph ink
                    // in these 24px rows sits ~1.5px below center
                    // with the line box centered at +2; +1 centers
                    // the ink itself.
                    y + 1.0,
                    TextBounds {
                        left: dd_x as i32,
                        top: y as i32,
                        right: (dd_x + dd_w) as i32,
                        bottom: (y + 24.0) as i32,
                    },
                    if selected || dd.hover_p.get(i).copied().unwrap_or(0.0) > 0.5 {
                        (240, 243, 248)
                    } else {
                        (233, 239, 247)
                    },
                    (235, 240, 248),
                    sv.alpha * dd.alpha,
                    15.0,
                    20.0,
                    dd_w - 24.0,
                );
            }
        }

        // Emoji picker texts (query line + grid cells). Cell glyphs
        // come from the system colour-emoji font via text fallback.
        self.last_emoji_hits.clear();
        if let (Some(ev), Some((px, py, pw, _ph))) = (emoji, emoji_rect) {
            let panel_bounds = TextBounds {
                left: px as i32,
                top: py as i32,
                right: (px + pw) as i32,
                bottom: (py + 40.0 + EMOJI_VISIBLE_ROWS as f32 * 40.0 + 12.0) as i32,
            };
            let query_text = if ev.query.is_empty() {
                "Emoji".to_string()
            } else {
                format!("Emoji: {}", ev.query)
            };
            let mut query_buf = Buffer::new(&mut self.font_system, Metrics::new(17.0, 24.0));
            query_buf.set_size(Some(pw - 24.0), None);
            query_buf.set_text(
                &query_text,
                &Attrs::new()
                    .family(Family::Name(&self.ui_font))
                    .color(faded(
                        self.theme.popup_text(self.theme.text_bright),
                        ev.alpha,
                    )),
                Shaping::Advanced,
                None,
            );
            query_buf.shape_until_scroll(&mut self.font_system, false);
            if ev.query.is_empty() {
                let raw = (px + 12.0, py + 12.0, 24.0);
                self.last_emoji_caret_screen = Some(raw);
                let width = caret_block_width(None, 0, true, 24.0, false);
                overlay_quads.push(caret_quad_styled(
                    raw.0,
                    raw.1 + ev.caret_offset.1,
                    raw.2,
                    ev.caret_offset,
                    self.caret_color(ev.alpha.clamp(0.0, 1.0)),
                    ev.caret_style,
                    width,
                ));
            } else {
                let prefix_len = query_text.len() - ev.query.len();
                let adj_sel = ev.sel.map(|(s, e)| (prefix_len + s, prefix_len + e));
                let adj_flash = ev
                    .flash
                    .map(|(s, e, a)| (prefix_len + s, prefix_len + e, a));
                self.push_range_quads(
                    &query_buf,
                    px + 12.0,
                    py + 12.0,
                    24.0,
                    &adj_sel,
                    &adj_flash,
                    ev.alpha.clamp(0.0, 1.0),
                    px + pw - 8.0,
                    &mut overlay_quads,
                );
                let caret_byte = prefix_len + ev.caret_byte.min(ev.query.len());
                let (cx, cy) = compute_cursor_pos(&query_buf, caret_byte, false, false);
                let raw = ((px + 12.0 + cx).min(px + pw - 10.0), py + 12.0 + cy, 24.0);
                self.last_emoji_caret_screen = Some(raw);
                let width = caret_block_width(Some(&query_buf), caret_byte, false, 24.0, false);
                overlay_quads.push(caret_quad_styled(
                    raw.0,
                    raw.1 + ev.caret_offset.1,
                    raw.2,
                    ev.caret_offset,
                    self.caret_color(ev.alpha.clamp(0.0, 1.0)),
                    ev.caret_style,
                    width,
                ));
            }
            overlay_specs.push((
                Rc::new(query_buf),
                px + 12.0,
                py + 12.0,
                panel_bounds,
                faded(self.theme.popup_text(self.theme.text_bright), ev.alpha),
            ));
            if ev.cells.is_empty() {
                let mut empty_buf = Buffer::new(&mut self.font_system, Metrics::new(16.0, 24.0));
                empty_buf.set_size(Some(pw - 24.0), None);
                empty_buf.set_text(
                    "No emojis match",
                    &Attrs::new()
                        .family(Family::Name(&self.ui_font))
                        .color(faded(self.theme.popup_text(self.theme.text), ev.alpha)),
                    Shaping::Advanced,
                    None,
                );
                empty_buf.shape_until_scroll(&mut self.font_system, false);
                overlay_specs.push((
                    Rc::new(empty_buf),
                    px + 12.0,
                    py + 48.0,
                    panel_bounds,
                    faded(self.theme.popup_text(self.theme.text), ev.alpha),
                ));
            }
            for (i, ch) in ev.cells.iter().enumerate() {
                let col = (i % EMOJI_COLS) as f32;
                let row = (i / EMOJI_COLS) as f32;
                let cell_x = px + 12.0 + col * 40.0;
                let cell_y = py + 40.0 + row * 40.0;
                self.last_emoji_hits.push((cell_x, cell_y, 40.0, 40.0, i));
                let mut buf = Buffer::new(&mut self.font_system, Metrics::new(20.0, 28.0));
                buf.set_size(Some(36.0), Some(36.0));
                buf.set_text(
                    ch,
                    &Attrs::new().family(Family::SansSerif),
                    Shaping::Advanced,
                    None,
                );
                buf.shape_until_scroll(&mut self.font_system, false);
                let w = buf
                    .layout_runs()
                    .next()
                    .map(|run| run.line_w)
                    .unwrap_or(0.0);
                overlay_specs.push((
                    Rc::new(buf),
                    cell_x + (40.0 - w) / 2.0,
                    cell_y + 4.0,
                    panel_bounds,
                    faded(self.theme.popup_text(self.theme.text_bright), ev.alpha),
                ));
            }
        }

        // Status bar text (left/right aligned within the floating bottom card).
        if settings.is_none() && home.is_none() {
            let bar_top = self.logical_height() - STATUS_H + CARD_GAP;
            let bar_h = (STATUS_H - 2.0 * CARD_GAP).max(0.0);
            let status_metrics = Metrics::new(14.0, 20.0);
            let status_bounds = TextBounds {
                left: (CARD_GAP * self.scale) as i32,
                top: (bar_top * self.scale) as i32,
                right: ((self.logical_width() - CARD_GAP) * self.scale) as i32,
                bottom: ((bar_top + bar_h) * self.scale) as i32,
            };
            let mut left_buf = Buffer::new(&mut self.font_system, status_metrics);
            let left_text = if status.mode.is_empty() {
                status.left.clone()
            } else if status.left.is_empty() {
                status.mode.clone()
            } else {
                format!("{}   {}", status.mode, status.left)
            };
            let left_x = CARD_GAP + 14.0;
            let left_max_w = if status.buffers.is_empty() {
                None
            } else {
                let (first_x, _, _, _, overflow) =
                    bufferline_geometry(status, self.logical_width());
                Some((first_x - left_x - if overflow { 32.0 } else { 10.0 }).max(54.0))
            };
            left_buf.set_size(left_max_w, Some(bar_h));
            left_buf.set_text(
                &left_text,
                &Attrs::new()
                    .family(Family::Name(&self.ui_font))
                    .color(self.theme.text_color()),
                Shaping::Advanced,
                None,
            );
            left_buf.shape_until_scroll(&mut self.font_system, false);
            let status_text_y = bar_top + (bar_h - 20.0) / 2.0;
            // Overlay specs: drawn after the bar frost pass so
            // the status text sits on top of its frosted bar.
            overlay_specs.push((
                Rc::new(left_buf),
                left_x,
                status_text_y,
                status_bounds,
                self.theme.text_color(),
            ));
            if !status.buffers.is_empty() {
                let (first_x, tab_width, visible, start, _) =
                    bufferline_geometry(status, self.logical_width());
                let tab_text_y = bar_top + (bar_h - 16.0) / 2.0;
                for index in start..(start + visible).min(status.buffers.len()) {
                    let title = &status.buffers[index].title;
                    let active = status.active_buffer == Some(index);
                    let color = if active {
                        self.theme.text_bright
                    } else {
                        self.theme.text_muted
                    };
                    let mut buf = Buffer::new(&mut self.font_system, Metrics::new(12.0, 16.0));
                    buf.set_size(Some((tab_width - 28.0).max(12.0)), Some(18.0));
                    buf.set_text(
                        title,
                        &Attrs::new()
                            .family(Family::Name(&self.ui_font))
                            .weight(if active {
                                Weight::MEDIUM
                            } else {
                                Weight::NORMAL
                            })
                            .color(Color::rgb(color.0, color.1, color.2)),
                        Shaping::Advanced,
                        None,
                    );
                    buf.shape_until_scroll(&mut self.font_system, false);
                    overlay_specs.push((
                        Rc::new(buf),
                        first_x + (index - start) as f32 * tab_width + 7.0,
                        tab_text_y,
                        status_bounds,
                        Color::rgb(color.0, color.1, color.2),
                    ));
                }
            }
            let mut right_buf = Buffer::new(&mut self.font_system, status_metrics);
            right_buf.set_size(None, None);
            right_buf.set_text(
                &status.right,
                &Attrs::new()
                    .family(Family::Name(&self.ui_font))
                    .color(self.theme.text_color()),
                Shaping::Advanced,
                None,
            );
            right_buf.shape_until_scroll(&mut self.font_system, false);
            let right_w = right_buf
                .layout_runs()
                .next()
                .map(|run| run.line_w)
                .unwrap_or(0.0);
            overlay_specs.push((
                Rc::new(right_buf),
                self.logical_width() - CARD_GAP - 14.0 - right_w,
                status_text_y,
                status_bounds,
                self.theme.text_color(),
            ));
        }

        // IME preedit text at the caret (not part of the document).
        if show_doc && let Some(preedit) = &self.ime_preedit {
            let kind = doc
                .block_at_cursor_path(&doc.cursor())
                .map(|b| b.kind)
                .unwrap_or(BlockKind::Paragraph);
            let preedit_metrics = metrics_for(kind, self.body_px(), self.code_px());
            let mut buf = Buffer::new(&mut self.font_system, preedit_metrics);
            buf.set_size(None, None);
            buf.set_text(
                preedit,
                &Attrs::new()
                    .family(Family::Name(&self.editor_font))
                    .color(self.theme.text_color())
                    .underline(glyphon::cosmic_text::UnderlineStyle::Single),
                Shaping::Advanced,
                None,
            );
            buf.shape_until_scroll(&mut self.font_system, false);
            extra_specs.push((
                Rc::new(buf),
                caret_pos.0,
                caret_pos.1 - scroll,
                bounds,
                self.theme.text_color(),
            ));
        }

        // Scale + upload every quad/media buffer only now that
        // ALL sections above (document, header, database, panels,
        // popups) have pushed their instances — uploading earlier
        // silently dropped later pushes (draw count is taken from
        // the final vec lengths below).
        if self.scale != 1.0 {
            for quad in &mut quads {
                quad.pos = [quad.pos[0] * self.scale, quad.pos[1] * self.scale];
                quad.size = [quad.size[0] * self.scale, quad.size[1] * self.scale];
            }
            for media in &mut media_instances {
                media.pos = [media.pos[0] * self.scale, media.pos[1] * self.scale];
                media.size = [media.size[0] * self.scale, media.size[1] * self.scale];
            }
            for quad in &mut fade_instances {
                quad.pos = [quad.pos[0] * self.scale, quad.pos[1] * self.scale];
                quad.size = [quad.size[0] * self.scale, quad.size[1] * self.scale];
            }
            for quad in &mut overlay_quads {
                quad.pos = [quad.pos[0] * self.scale, quad.pos[1] * self.scale];
                quad.size = [quad.size[0] * self.scale, quad.size[1] * self.scale];
            }
            for quad in &mut shadow_quads {
                quad.pos = [quad.pos[0] * self.scale, quad.pos[1] * self.scale];
                quad.size = [quad.size[0] * self.scale, quad.size[1] * self.scale];
            }
            for media in &mut overlay_media_instances {
                media.pos = [media.pos[0] * self.scale, media.pos[1] * self.scale];
                media.size = [media.size[0] * self.scale, media.size[1] * self.scale];
            }
            for quad in &mut self.pending_overlay_frost {
                quad.pos = [quad.pos[0] * self.scale, quad.pos[1] * self.scale];
                quad.size = [quad.size[0] * self.scale, quad.size[1] * self.scale];
            }
            for quad in &mut self.pending_frost {
                quad.pos = [quad.pos[0] * self.scale, quad.pos[1] * self.scale];
                quad.size = [quad.size[0] * self.scale, quad.size[1] * self.scale];
            }
            for quad in &mut self.pending_bar_frost {
                quad.pos = [quad.pos[0] * self.scale, quad.pos[1] * self.scale];
                quad.size = [quad.size[0] * self.scale, quad.size[1] * self.scale];
            }
            for quad in &mut self.pending_rounded_frost {
                quad.pos = [quad.pos[0] * self.scale, quad.pos[1] * self.scale];
                quad.size = [quad.size[0] * self.scale, quad.size[1] * self.scale];
                quad.radius *= self.scale;
                quad.border_width *= self.scale;
            }
            for quad in &mut self.pending_card_quads {
                quad.pos = [quad.pos[0] * self.scale, quad.pos[1] * self.scale];
                quad.size = [quad.size[0] * self.scale, quad.size[1] * self.scale];
                quad.radius *= self.scale;
                quad.border_width *= self.scale;
            }
            for quad in &mut self.pending_card_borders {
                quad.pos = [quad.pos[0] * self.scale, quad.pos[1] * self.scale];
                quad.size = [quad.size[0] * self.scale, quad.size[1] * self.scale];
                quad.radius *= self.scale;
                quad.border_width *= self.scale;
            }
            for quad in &mut self.pending_bar_rounded_frost {
                quad.pos = [quad.pos[0] * self.scale, quad.pos[1] * self.scale];
                quad.size = [quad.size[0] * self.scale, quad.size[1] * self.scale];
                quad.radius *= self.scale;
                quad.border_width *= self.scale;
            }
        }

        // Procedural diagonal hatch textures ONLY the main background behind
        // floating cards; all cards (editor panes, settings, opaque home,
        // side panels, toolbar, status bar) draw above it and stay clean.
        let hatch_color = if self.theme.light {
            ([0.43, 0.31, 0.34], 0.085)
        } else {
            ([0.82, 0.85, 0.90], 0.085)
        };
        let hatch_quad = [QuadInstance {
            pos: [0.0, 0.0],
            size: [self.config.width as f32, self.config.height as f32],
            color: [
                hatch_color.0[0],
                hatch_color.0[1],
                hatch_color.0[2],
                -hatch_color.1,
            ],
        }];
        let hatch_buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Main Background Hatch"),
                contents: bytemuck::cast_slice(&hatch_quad),
                usage: wgpu::BufferUsages::VERTEX,
            });

        // Reuse one quad vertex buffer, growing it only when needed.
        let quad_buffer = if quads.is_empty() {
            None
        } else {
            let needed = quads.len() * std::mem::size_of::<QuadInstance>();
            if self.quad_buffer.is_none() || self.quad_capacity < needed {
                self.quad_buffer = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Quad Buffer"),
                    size: needed as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
                self.quad_capacity = needed;
            }
            let buffer = self.quad_buffer.as_ref().unwrap();
            self.queue
                .write_buffer(buffer, 0, bytemuck::cast_slice(&quads));
            self.quad_buffer.clone()
        };
        let page_divider_buffer = if page_divider_quads.is_empty() {
            None
        } else {
            Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("Page Divider Buffer"),
                        contents: bytemuck::cast_slice(&page_divider_quads),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
            )
        };

        // Reuse one media instance buffer, growing it only when needed.
        let media_buffer_handle = if media_instances.is_empty() {
            None
        } else {
            let needed = media_instances.len() * std::mem::size_of::<MediaQuad>();
            if self.media_buffer.is_none() || self.media_capacity < needed {
                self.media_buffer = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Media Instance Buffer"),
                    size: needed as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
                self.media_capacity = needed;
            }
            let buffer = self.media_buffer.as_ref().unwrap();
            self.queue
                .write_buffer(buffer, 0, bytemuck::cast_slice(&media_instances));
            self.media_buffer.clone()
        };

        // Cover bottom-fade instances (drawn right after the cover
        // quad, before panels/text; see the scene pass below).
        let fade_buffer = if fade_instances.is_empty() {
            None
        } else {
            Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("Cover Fade Buffer"),
                        contents: bytemuck::cast_slice(&fade_instances),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
            )
        };

        // Overlay (search palette) buffers, composited above the
        // blurred base scene in the overlay pass below.
        let shadow_buffer = if shadow_quads.is_empty() {
            None
        } else {
            Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("Overlay Shadow Buffer"),
                        contents: bytemuck::cast_slice(&shadow_quads),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
            )
        };
        let overlay_quad_buffer = if overlay_quads.is_empty() {
            None
        } else {
            Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("Overlay Quad Buffer"),
                        contents: bytemuck::cast_slice(&overlay_quads),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
            )
        };
        let overlay_frost_buffer = if self.pending_overlay_frost.is_empty() {
            None
        } else {
            Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("Overlay Frost Quads"),
                        contents: bytemuck::cast_slice(&self.pending_overlay_frost),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
            )
        };
        let overlay_media_buffer = if overlay_media_instances.is_empty() {
            None
        } else {
            Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("Overlay Media Buffer"),
                        contents: bytemuck::cast_slice(&overlay_media_instances),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
            )
        };

        let scale = self.scale;
        text_areas.extend(
            extra_specs
                .iter()
                .map(|(buf, left, top, bounds, color)| TextArea {
                    buffer: buf,
                    left: *left * scale,
                    top: *top * scale,
                    scale,
                    bounds: TextBounds {
                        left: (bounds.left as f32 * scale) as i32,
                        top: (bounds.top as f32 * scale) as i32,
                        right: (bounds.right as f32 * scale) as i32,
                        bottom: (bounds.bottom as f32 * scale) as i32,
                    },
                    default_color: *color,
                    custom_glyphs: &[],
                }),
        );

        if let Err(e) = self.text_renderer.prepare(
            &self.device,
            &self.queue,
            &mut self.font_system,
            &mut self.atlas,
            &self.viewport,
            text_areas,
            &mut self.swash_cache,
        ) {
            self.note_text_problem("prepare text", e);
            return;
        }
        self.text_error_logged = false;
        if !overlay_specs.is_empty() {
            let overlay_areas: Vec<TextArea> = overlay_specs
                .iter()
                .map(|(buf, left, top, bounds, color)| TextArea {
                    buffer: buf,
                    left: *left * scale,
                    top: *top * scale,
                    scale,
                    bounds: TextBounds {
                        left: (bounds.left as f32 * scale) as i32,
                        top: (bounds.top as f32 * scale) as i32,
                        right: (bounds.right as f32 * scale) as i32,
                        bottom: (bounds.bottom as f32 * scale) as i32,
                    },
                    default_color: *color,
                    custom_glyphs: &[],
                })
                .collect();
            if let Err(e) = self.overlay_text_renderer.prepare(
                &self.device,
                &self.queue,
                &mut self.font_system,
                &mut self.atlas,
                &self.viewport,
                overlay_areas,
                &mut self.swash_cache,
            ) {
                self.note_text_problem("prepare overlay text", e);
                return;
            }
            self.text_error_logged = false;
        }

        let Some(frame) = self.acquire_frame() else {
            return;
        };
        let scene_texture = self.ensure_scene_texture();
        let scene_view = scene_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        if self.backdrop.enabled() {
            self.backdrop.update(
                &self.device,
                &self.queue,
                &mut encoder,
                self.config.width,
                self.config.height,
            );
        }
        let frost_buffer = if self.backdrop_on() && !self.pending_frost.is_empty() {
            Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("Backdrop Frost Quads"),
                        contents: bytemuck::cast_slice(&self.pending_frost),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
            )
        } else {
            None
        };
        let rounded_frost_buffer = if self.backdrop_on() && !self.pending_rounded_frost.is_empty() {
            Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("Backdrop Rounded Frost Quads"),
                        contents: bytemuck::cast_slice(&self.pending_rounded_frost),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
            )
        } else {
            None
        };
        let card_quad_buffer = if !self.pending_card_quads.is_empty() {
            Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("Floating Card Quads"),
                        contents: bytemuck::cast_slice(&self.pending_card_quads),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
            )
        } else {
            None
        };
        let card_border_buffer = if !self.pending_card_borders.is_empty() {
            Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("Floating Card Borders"),
                        contents: bytemuck::cast_slice(&self.pending_card_borders),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
            )
        } else {
            None
        };
        let bar_rounded_frost_buffer = if !self.pending_bar_rounded_frost.is_empty() {
            Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("Bar Rounded Frost Quads"),
                        contents: bytemuck::cast_slice(&self.pending_bar_rounded_frost),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
            )
        } else {
            None
        };
        // Toolbar/status frost: drawn in the overlay pass (above
        // doc text, sampling the blurred scene) instead of here
        // at the back of the scene. Always active: the bars are
        // frosted glass in every preset.
        let bar_frost_buffer = if !self.pending_bar_frost.is_empty() {
            Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("Bar Frost Quads"),
                        contents: bytemuck::cast_slice(&self.pending_bar_frost),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
            )
        } else {
            None
        };
        // Doc content clips horizontally to the center pane
        // but extends full-height under the frosted bars
        // (their blur shows the content shapes through).
        let pane_scissor = if let Some((_, x, y, w, h)) = active_rect {
            pane_scissor_rect(
                x,
                y,
                w,
                h,
                self.scale,
                self.config.width,
                self.config.height,
            )
        } else {
            center_column_scissor_rect(
                if sidebar.open { sidebar.width } else { 0.0 },
                self.logical_width() - if right.open { right.width } else { 0.0 },
                self.scale,
                self.config.width,
                self.config.height,
            )
        };
        {
            // Full scene (decorations + field carets + text; the
            // document caret is added live at present) into the cache.
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Scene Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &scene_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: self.theme.panel_dark[0] as f64,
                            g: self.theme.panel_dark[1] as f64,
                            b: self.theme.panel_dark[2] as f64,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if let Some(frost_buffer) = &frost_buffer
                && let Some(frost_bg) = self.backdrop.frost_bind_group()
            {
                pass.set_pipeline(self.backdrop.frost_pipeline());
                pass.set_bind_group(0, frost_bg, &[]);
                pass.set_vertex_buffer(0, frost_buffer.slice(..));
                pass.draw(0..6, 0..self.pending_frost.len() as u32);
            }

            // Hatch sits strictly on the main background beneath every floating card.
            pass.set_pipeline(&self.quad_pipeline);
            pass.set_bind_group(0, &self.globals_bind_group, &[]);
            pass.set_vertex_buffer(0, hatch_buffer.slice(..));
            pass.draw(0..6, 0..1);

            if let Some(rfrost_buffer) = &rounded_frost_buffer
                && let Some(frost_bg) = self.backdrop.frost_bind_group()
            {
                pass.set_pipeline(self.backdrop.rounded_frost_pipeline());
                pass.set_bind_group(0, frost_bg, &[]);
                pass.set_vertex_buffer(0, rfrost_buffer.slice(..));
                pass.draw(0..6, 0..self.pending_rounded_frost.len() as u32);
            }

            if let Some(card_buffer) = &card_quad_buffer {
                pass.set_pipeline(&self.rounded_quad_pipeline);
                pass.set_bind_group(0, &self.globals_bind_group, &[]);
                pass.set_vertex_buffer(0, card_buffer.slice(..));
                pass.draw(0..6, 0..self.pending_card_quads.len() as u32);
            }

            if let Some(quad_buffer) = &quad_buffer {
                pass.set_pipeline(&self.quad_pipeline);
                pass.set_bind_group(0, &self.globals_bind_group, &[]);
                pass.set_vertex_buffer(0, quad_buffer.slice(..));
                // Three segments: chrome before the doc range
                // (unscissored), doc/database content scissored
                // to the center pane, chrome after it unscissored.
                let mut cursor = 0usize;
                for ((start, end), scissor) in &pane_doc_ranges {
                    let start = (*start).min(quads.len());
                    let end = (*end).min(quads.len());
                    if start > cursor {
                        pass.set_scissor_rect(0, 0, self.config.width, self.config.height);
                        pass.draw(0..6, cursor as u32..start as u32);
                    }
                    if end > start {
                        pass.set_scissor_rect(scissor.0, scissor.1, scissor.2, scissor.3);
                        pass.draw(0..6, start as u32..end as u32);
                    }
                    cursor = end.max(cursor);
                }
                if cursor < quads.len() {
                    pass.set_scissor_rect(0, 0, self.config.width, self.config.height);
                    pass.draw(0..6, cursor as u32..quads.len() as u32);
                }
            }
            if let Some(page_divider_buffer) = &page_divider_buffer {
                pass.set_pipeline(&self.page_divider_pipeline);
                pass.set_bind_group(0, &self.globals_bind_group, &[]);
                pass.set_vertex_buffer(0, page_divider_buffer.slice(..));
                pass.set_scissor_rect(0, 0, self.config.width, self.config.height);
                pass.draw(0..6, 0..page_divider_quads.len() as u32);
            }

            // Cover image + bottom fade: drawn after panels/
            // toolbar quads but scissored to the visible surface
            // rect, so the full-width band never paints over the
            // side panels (and reframes seamlessly as they toggle).
            if let (Some(cover_idx), Some(media_buffer), Some(att_id), Some(vis)) = (
                cover_instance_idx,
                &media_buffer_handle,
                &cover_att_id,
                cover_vis_rect,
            ) && let Some(bind_group) = self.media_bind_group(att_id)
            {
                let stride = std::mem::size_of::<MediaQuad>() as u64;
                let sx = (vis.0 * self.scale).max(0.0) as u32;
                let sy = (vis.1 * self.scale).max(0.0) as u32;
                let sw =
                    ((vis.2 * self.scale).round() as u32).min(self.config.width.saturating_sub(sx));
                let sh = (((vis.1 + vis.3) * self.scale) - sy as f32).max(0.0) as u32;
                let sh = sh.min(self.config.height.saturating_sub(sy));
                pass.set_scissor_rect(sx, sy, sw, sh);
                pass.set_pipeline(&self.media_pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.set_bind_group(1, &self.globals_bind_group, &[]);
                pass.set_vertex_buffer(
                    0,
                    media_buffer
                        .slice((cover_idx as u64 * stride)..((cover_idx as u64 + 1) * stride)),
                );
                pass.draw(0..6, 0..1);
                if let (Some(fade_buffer), Some(fade_idx)) = (&fade_buffer, cover_fade_idx) {
                    pass.set_pipeline(&self.fade_pipeline);
                    pass.set_bind_group(0, &self.globals_bind_group, &[]);
                    pass.set_vertex_buffer(0, fade_buffer.slice(..));
                    pass.draw(0..6, fade_idx as u32..fade_idx as u32 + 1);
                }
                pass.set_scissor_rect(0, 0, self.config.width, self.config.height);
            }
            if let Some(media_buffer) = &media_buffer_handle {
                let stride = std::mem::size_of::<MediaQuad>() as u64;
                for (att_id, media_idx, clip) in &inactive_cover_draws {
                    let Some(bind_group) = self.media_bind_group(att_id) else {
                        continue;
                    };
                    pass.set_scissor_rect(clip.0, clip.1, clip.2, clip.3);
                    pass.set_pipeline(&self.media_pipeline);
                    pass.set_bind_group(0, &bind_group, &[]);
                    pass.set_bind_group(1, &self.globals_bind_group, &[]);
                    pass.set_vertex_buffer(
                        0,
                        media_buffer.slice(
                            (*media_idx as u64 * stride)..((*media_idx as u64 + 1) * stride),
                        ),
                    );
                    pass.draw(0..6, 0..1);
                    if let Some(fade_idx) = inactive_cover_fades.get(media_idx)
                        && let Some(fade_buffer) = &fade_buffer
                    {
                        pass.set_pipeline(&self.fade_pipeline);
                        pass.set_bind_group(0, &self.globals_bind_group, &[]);
                        pass.set_vertex_buffer(0, fade_buffer.slice(..));
                        pass.draw(0..6, *fade_idx as u32..*fade_idx as u32 + 1);
                    }
                }
                pass.set_scissor_rect(0, 0, self.config.width, self.config.height);
            }

            if let Err(e) = self
                .text_renderer
                .render(&self.atlas, &self.viewport, &mut pass)
            {
                self.note_text_problem("render text", e);
                return;
            }
            self.text_error_logged = false;

            if let Some(media_buffer) = &media_buffer_handle {
                let stride = std::mem::size_of::<MediaQuad>() as u64;
                for (att_id, instance_idx) in &media_draws {
                    // The cover already drew above (under panels).
                    if Some(*instance_idx) == cover_instance_idx
                        || inactive_cover_fades.contains_key(instance_idx)
                    {
                        continue;
                    }
                    let Some(bind_group) = self.media_bind_group(att_id) else {
                        continue;
                    };
                    // Doc media (images) clips to the center
                    // pane like doc text/quads; chrome icons
                    // (toolbar/gutter) stay unscissored.
                    let doc_media = doc_media.contains(instance_idx);
                    if doc_media {
                        let clip = inactive_media_scissors
                            .get(instance_idx)
                            .copied()
                            .unwrap_or(pane_scissor);
                        pass.set_scissor_rect(clip.0, clip.1, clip.2, clip.3);
                    }
                    pass.set_pipeline(&self.media_pipeline);
                    pass.set_bind_group(0, &bind_group, &[]);
                    pass.set_bind_group(1, &self.globals_bind_group, &[]);
                    pass.set_vertex_buffer(
                        0,
                        media_buffer.slice(
                            (*instance_idx as u64 * stride)..((*instance_idx as u64 + 1) * stride),
                        ),
                    );
                    pass.draw(0..6, 0..1);
                    if doc_media {
                        pass.set_scissor_rect(0, 0, self.config.width, self.config.height);
                    }
                }
            }
            if let Some(border_buffer) = &card_border_buffer {
                pass.set_pipeline(&self.rounded_quad_pipeline);
                pass.set_bind_group(0, &self.globals_bind_group, &[]);
                pass.set_vertex_buffer(0, border_buffer.slice(..));
                pass.set_scissor_rect(0, 0, self.config.width, self.config.height);
                pass.draw(0..6, 0..self.pending_card_borders.len() as u32);
            }
        }

        // Overlay pass: the search palette floats above the base
        // scene. The scene texture (rendered without the palette) is
        // blurred and sampled under the palette surface, so content
        // behind the window shows through heavy frost blur instead
        // of sharp text drawn over the popup.
        if !overlay_quads.is_empty()
            || bar_frost_buffer.is_some()
            || bar_rounded_frost_buffer.is_some()
            || !overlay_media_draws.is_empty()
        {
            // Scene blur feeds popup frost and the bar frost;
            // the overlay pass also runs for icons alone, so
            // skip the full-scene pyramid when neither needs it.
            let scene_frost_bg = if self.pending_overlay_frost.is_empty()
                && self.pending_bar_frost.is_empty()
                && self.pending_bar_rounded_frost.is_empty()
            {
                None
            } else {
                    self.backdrop.blur_scene(
                        &self.device,
                        &self.queue,
                        &mut encoder,
                        &scene_texture,
                        self.config.width,
                        self.config.height,
                    )
                };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Overlay Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &scene_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Some(shadow_buffer) = &shadow_buffer {
                pass.set_pipeline(&self.quad_pipeline);
                pass.set_bind_group(0, &self.globals_bind_group, &[]);
                pass.set_vertex_buffer(0, shadow_buffer.slice(..));
                pass.draw(0..6, 0..shadow_quads.len() as u32);
            }
            if let (Some(frost_buffer), Some(frost_bg)) = (&overlay_frost_buffer, &scene_frost_bg) {
                pass.set_pipeline(self.backdrop.frost_pipeline());
                pass.set_bind_group(0, frost_bg, &[]);
                pass.set_vertex_buffer(0, frost_buffer.slice(..));
                pass.draw(0..6, 0..self.pending_overlay_frost.len() as u32);
            }
            // Toolbar/status frost bars: above doc content (and
            // below overlay popups), sampling the BLURRED SCENE
            // like popup frost — content under the bars shows
            // through as blurred shapes at the Blur slider level.
            if let (Some(bar_buffer), Some(bar_bg)) = (&bar_frost_buffer, &scene_frost_bg) {
                pass.set_pipeline(self.backdrop.frost_pipeline());
                pass.set_bind_group(0, bar_bg, &[]);
                pass.set_vertex_buffer(0, bar_buffer.slice(..));
                pass.draw(0..6, 0..self.pending_bar_frost.len() as u32);
            }
            if let (Some(bar_buffer), Some(bar_bg)) = (&bar_rounded_frost_buffer, &scene_frost_bg) {
                pass.set_pipeline(self.backdrop.rounded_frost_pipeline());
                pass.set_bind_group(0, bar_bg, &[]);
                pass.set_vertex_buffer(0, bar_buffer.slice(..));
                pass.draw(0..6, 0..self.pending_bar_rounded_frost.len() as u32);
            }
            if let Some(quad_buffer) = &overlay_quad_buffer {
                pass.set_pipeline(&self.quad_pipeline);
                pass.set_bind_group(0, &self.globals_bind_group, &[]);
                pass.set_vertex_buffer(0, quad_buffer.slice(..));
                pass.draw(0..6, 0..overlay_quads.len() as u32);
            }
            if let Err(e) =
                self.overlay_text_renderer
                    .render(&self.atlas, &self.viewport, &mut pass)
            {
                self.note_text_problem("render overlay text", e);
                return;
            }
            self.text_error_logged = false;
            if let Some(media_buffer) = &overlay_media_buffer {
                let stride = std::mem::size_of::<MediaQuad>() as u64;
                for (att_id, instance_idx) in &overlay_media_draws {
                    let Some(bind_group) = self.media_bind_group(att_id) else {
                        continue;
                    };
                    pass.set_pipeline(&self.media_pipeline);
                    pass.set_bind_group(0, &bind_group, &[]);
                    pass.set_bind_group(1, &self.globals_bind_group, &[]);
                    pass.set_vertex_buffer(
                        0,
                        media_buffer.slice(
                            (*instance_idx as u64 * stride)..((*instance_idx as u64 + 1) * stride),
                        ),
                    );
                    pass.draw(0..6, 0..1);
                }
            }
        }

        let blit_bind_group = self.blit_bind_group();

        let hide_caret = self
            .frame_blocks
            .iter()
            .find(|b| b.path == path_from_cursor(&doc.cursor()))
            .is_some_and(|b| b.non_editable);
        let caret = if hide_caret {
            QuadInstance {
                pos: [0.0, 0.0],
                size: [0.0, 0.0],
                color: [0.0, 0.0, 0.0, 0.0],
            }
        } else {
            let color = self.caret_color(1.0);
            let cursor = doc.cursor();
            let cursor_path = path_from_cursor(&cursor);
            let block = self.frame_blocks.iter().find(|b| b.path == cursor_path);
            let table_tf = block
                .filter(|b| b.kind == BlockKind::Table && b.path.column.is_none())
                .and_then(|b| {
                    self.last_table_focus
                        .as_ref()
                        .filter(|tf| tf.block_index == b.path.top)
                });
            let style = table_tf.map_or(self.doc_caret_style, |tf| tf.caret_style);
            let width = match block {
                Some(b) if b.kind == BlockKind::Table => table_tf
                    .and_then(|tf| {
                        self.table_carets
                            .get(&(b.path.top, tf.row, tf.col))
                            .map(|(_, _, _, w)| *w)
                    })
                    .unwrap_or_else(|| caret_block_fallback_width(caret_height)),
                Some(b) => glyph_width_at(
                    &b.buffer,
                    cursor.byte_offset,
                    b.is_empty,
                    b.line_height,
                    self.caret_after,
                ),
                None => caret_block_fallback_width(caret_height),
            };
            let (y_off, h) = match style {
                CaretStyle::Block => (self.caret_offset.1, caret_height.max(1.0)),
                CaretStyle::Line => (2.0 + self.caret_offset.1, (caret_height - 4.0).max(1.0)),
            };
            caret_quad_styled(
                caret_pos.0,
                caret_pos.1 - scroll + y_off,
                h,
                self.caret_offset,
                color,
                style,
                width,
            )
        };
        self.write_caret(&caret);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Caret Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Some(blit_bind_group) = &blit_bind_group {
                pass.set_pipeline(&self.blit_pipeline);
                pass.set_bind_group(0, blit_bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
            if show_doc && !hide_doc_caret {
                let (sx, sy, sw, sh) = active_rect.map_or_else(
                    || {
                        center_pane_scissor_rect(
                            self.last_left_divider_x.unwrap_or(0.0),
                            self.last_right_divider_x
                                .unwrap_or_else(|| self.logical_width()),
                            self.logical_height(),
                            self.scale,
                            self.config.width,
                            self.config.height,
                        )
                    },
                    |(_, x, y, width, height)| {
                        pane_scissor_rect(
                            x,
                            y,
                            width,
                            height,
                            self.scale,
                            self.config.width,
                            self.config.height,
                        )
                    },
                );
                pass.set_scissor_rect(sx, sy, sw, sh);
                pass.set_pipeline(&self.quad_pipeline);
                pass.set_bind_group(0, &self.globals_bind_group, &[]);
                pass.set_vertex_buffer(0, self.caret_buffer.as_ref().unwrap().slice(..));
                pass.draw(0..6, 0..1);
            }
        }

        self.draw_snow(&mut encoder, &view);
        self.draw_drag_layer(&mut encoder, &view);
        self.draw_rounded_corners(&mut encoder, &view);
        self.queue.submit(Some(encoder.finish()));
        self.queue.present(frame);
        self.scene_key = Some(self.scene_key(
            doc,
            sidebar,
            right,
            toolbar,
            switcher,
            slash,
            link_popup,
            link_preview,
            database,
            settings,
            home,
            emoji,
            block_menu,
            status,
            header,
            column_hover,
            table_focus,
            unsaved_warning,
            save_all_visible,
            unsaved_alpha,
            unsaved_hover,
            ruled_lines,
            line_numbers,
        ));
        self.note_frame(true);
        self.atlas.trim();
    }
}

#[cfg(test)]
mod multiline_tests {
    use super::*;

    fn shaped(text: &str) -> Buffer {
        let mut fs = FontSystem::new();
        let mut buf = Buffer::new(&mut fs, Metrics::new(22.0, 30.0));
        buf.set_size(Some(400.0), None);
        buf.set_text(text, &Attrs::new(), Shaping::Advanced, None);
        buf.shape_until_scroll(&mut fs, false);
        buf
    }

    #[test]
    fn line_starts_and_global_conversion() {
        let buf = shaped("ab\ncde");
        assert_eq!(buffer_line_starts(&buf), vec![0, 3]);
        assert_eq!(global_to_line_cursor(0, &[0, 3]), (0, 0));
        assert_eq!(global_to_line_cursor(2, &[0, 3]), (0, 2)); // the '\n'
        assert_eq!(global_to_line_cursor(3, &[0, 3]), (1, 0));
        assert_eq!(global_to_line_cursor(6, &[0, 3]), (1, 3));

        // Empty middle line and trailing newline.
        let buf = shaped("a\n\nb\n");
        assert_eq!(buffer_line_starts(&buf), vec![0, 2, 3, 5]);
    }

    #[test]
    fn multiline_caret_and_hit_are_global() {
        let buf = shaped("ab\ncde");
        // Caret on the second line resolves to that line's top (30px),
        // not the (0,0) fallback, for both affinities.
        let (x, y) = compute_cursor_pos(&buf, 4, false, true);
        assert!(x > 0.0 && (y - 30.0).abs() < 0.01, "got ({x}, {y})");
        let (x, y) = compute_cursor_pos(&buf, 3, false, false);
        assert!(
            (x).abs() < 0.01 && (y - 30.0).abs() < 0.01,
            "got ({x}, {y})"
        );
        // Hit on line 2 converts back to a global offset (>= 3).
        let off = hit_global_offset(&buf, 1.0, 45.0).expect("hit");
        assert!(off >= 3, "hit offset {off} should be on line 2");
        let off0 = hit_global_offset(&buf, 1.0, 5.0).expect("hit");
        assert!(off0 < 3, "hit offset {off0} should be on line 1");
    }

    #[test]
    fn block_caret_width_uses_affinity_on_wrapped_lines() {
        let mut fs = FontSystem::new();
        let mut buf = Buffer::new(&mut fs, Metrics::new(22.0, 30.0));
        buf.set_size(Some(90.0), None);
        let text = "WiWiWiWiWiWiWiWiWiWiWiWi";
        buf.set_text(text, &Attrs::new(), Shaping::Advanced, None);
        buf.shape_until_scroll(&mut fs, false);
        let runs: Vec<_> = buf.layout_runs().collect();
        assert!(runs.len() > 1, "test text should wrap");
        let pair = runs
            .iter()
            .skip(1)
            .find_map(|run| {
                run.glyphs.windows(2).find(|pair| {
                    (pair[0].w - pair[1].w).abs() > 0.5 && pair[0].end == pair[1].start
                })
            })
            .expect("wrapped run should contain adjacent glyphs with different widths");
        let offset = pair[0].end;
        assert!(
            (glyph_width_at(&buf, offset, false, 30.0, true) - pair[0].w).abs() < 0.1,
            "after-affinity caret should cover the preceding glyph"
        );
        assert!(
            (glyph_width_at(&buf, offset, false, 30.0, false) - pair[1].w).abs() < 0.1,
            "before-affinity caret should cover the following glyph"
        );
    }

    #[test]
    fn probe_all_icons_rasterize() {
        for name in [
            "panel-left",
            "panel-right",
            "chevron-left",
            "chevron-right",
            "chevron-down",
            "rotate-cw",
            "settings",
            "lightbulb",
            "square",
            "square-check-big",
            "folder",
            "file",
            "file-text",
            "database",
            "table",
            "image-plus",
            "refresh-ccw",
            "move",
            "plus",
            "trash-2",
            "grip-vertical",
            "check",
        ] {
            let svg = icon_svg(name).expect("svg");
            let tree = usvg::Tree::from_str(svg, &usvg::Options::default());
            eprintln!("icon {name}: parse={tree:?}", tree = tree.is_ok());
            let tree = tree.expect("parse");
            let mut pixmap = resvg::tiny_skia::Pixmap::new(48, 48).expect("pixmap");
            resvg::render(
                &tree,
                resvg::tiny_skia::Transform::from_scale(2.0, 2.0),
                &mut pixmap.as_mut(),
            );
            let non_empty = pixmap.data().iter().any(|b| *b != 0);
            eprintln!("icon {name}: non_empty={non_empty}");
            assert!(non_empty, "icon {name} rendered blank");
        }
    }

    #[test]
    fn trailing_newline_sentinel_line() {
        // Regression: Shift+Enter at a block's end leaves a trailing
        // '\n'; cosmic-text emits no run for the empty line after it,
        // so the layout loop feeds a sentinel space. The caret at the
        // real end offset must land on that new line immediately.
        let buf = shaped("hello\n ");
        let height: f32 = buf.layout_runs().map(|r| r.line_height).sum();
        assert!((height - 60.0).abs() < 0.01, "height {height}");
        let (x, y) = compute_cursor_pos(&buf, 6, false, true);
        assert!(
            x.abs() < 0.01 && (y - 30.0).abs() < 0.01,
            "caret ({x}, {y})"
        );
        assert_eq!(buffer_line_starts(&buf), vec![0, 6]);
    }
}

#[cfg(test)]
mod gutter_tests {
    #[test]
    fn clamped_sel_slide_never_enters_neighbour_row() {
        use super::clamped_sel_slide;
        // Drawn quad pinned exactly to the selected row in both
        // directions, however far the spring trails/overshoots.
        assert!((clamped_sel_slide(8.4, 7, 14) - 7.0).abs() < 0.001);
        assert!((clamped_sel_slide(100.0, 0, 5) - 0.0).abs() < 0.001);
        assert!((clamped_sel_slide(5.5, 7, 14) - 7.0).abs() < 0.001);
        assert!((clamped_sel_slide(6.2, 7, 14) - 7.0).abs() < 0.001);
        // Settled values pass through untouched.
        assert!((clamped_sel_slide(7.0, 7, 14) - 7.0).abs() < 0.001);
        assert!((clamped_sel_slide(3.0, 3, 14) - 3.0).abs() < 0.001);
        assert_eq!(clamped_sel_slide(1.0, 0, 0), 0.0);
    }

    #[test]
    fn nearest_block_path_prefers_vertical_then_track() {
        use super::{BlockPath, nearest_block_path_in};
        let p = |top: usize, column: Option<usize>, index: usize| BlockPath { top, column, index };
        // Two stacked blocks with a gap, plus a column sibling
        // sharing the first band.
        let rects = [
            (p(0, None, 0), 100.0, 0.0, 400.0, 20.0),
            (p(2, Some(0), 0), 100.0, 26.0, 180.0, 20.0),
            (p(2, Some(1), 0), 300.0, 26.0, 180.0, 20.0),
            (p(3, None, 3), 100.0, 52.0, 400.0, 20.0),
        ];
        // Inside the gap, closer to the first block.
        assert_eq!(nearest_block_path_in(&rects, 200.0, 22.0), Some(rects[0].0));
        // In the gap closer to the column row, right track wins.
        assert_eq!(nearest_block_path_in(&rects, 350.0, 24.0), Some(rects[2].0));
        // Above the first / below the last clamps to the ends.
        assert_eq!(
            nearest_block_path_in(&rects, 200.0, -50.0),
            Some(rects[0].0)
        );
        assert_eq!(
            nearest_block_path_in(&rects, 200.0, 500.0),
            Some(rects[3].0)
        );
        assert_eq!(nearest_block_path_in(&[], 0.0, 0.0), None);
    }

    #[test]
    fn spans_signature_splits_on_theme_family() {
        use super::{BlockKind, InlineSpan, spans_signature};
        let spans = vec![InlineSpan::new("hello")];
        let dark = spans_signature(
            BlockKind::Paragraph,
            &spans,
            400.0,
            editor_core::BlockAlign::Left,
            None,
            false,
        );
        let dark2 = spans_signature(
            BlockKind::Paragraph,
            &spans,
            400.0,
            editor_core::BlockAlign::Left,
            None,
            false,
        );
        let light = spans_signature(
            BlockKind::Paragraph,
            &spans,
            400.0,
            editor_core::BlockAlign::Left,
            None,
            true,
        );
        assert_eq!(dark, dark2);
        assert_ne!(dark, light);
    }

    #[test]
    fn center_pane_rects_clip_to_pane() {
        use super::{
            STATUS_H, center_column_scissor_rect, center_pane_bounds, center_pane_scissor_rect,
        };
        // Glyph bounds: pane horizontally, full height vertically
        // (content frosts under the bars instead of clipping).
        let b = center_pane_bounds(0.0, 800.0, 600.0, 1.0);
        assert_eq!((b.left, b.top, b.right, b.bottom), (0, 0, 800, 600));
        // Panels insets + HiDPI scale.
        let b = center_pane_bounds(280.0, 520.0, 600.0, 2.0);
        assert_eq!(b.left, 560);
        assert_eq!(b.right, 1040);
        assert_eq!(b.top, 0);
        assert_eq!(b.bottom, 1200);
        // Column scissor: pane horizontally, full height.
        assert_eq!(
            center_column_scissor_rect(280.0, 520.0, 2.0, 1600, 1200),
            (560, 0, 480, 1200)
        );
        // Scissor rect saturates at the physical surface.
        let (sx, sy, sw, sh) = center_pane_scissor_rect(280.0, 520.0, 600.0, 2.0, 1600, 1200);
        assert_eq!((sx, sw), (560, 480));
        assert_eq!(sy + sh, ((600.0 - STATUS_H) * 2.0) as u32);
        let (sx, _, sw, _) = center_pane_scissor_rect(9000.0, 9500.0, 600.0, 1.0, 800, 600);
        assert_eq!((sx, sw), (800, 0));
    }

    #[test]
    fn split_pane_scissor_clips_all_four_edges() {
        use super::pane_scissor_rect;
        assert_eq!(
            pane_scissor_rect(100.0, 50.0, 200.0, 300.0, 2.0, 1000, 900),
            (200, 100, 400, 600)
        );
        assert_eq!(
            pane_scissor_rect(-20.0, -10.0, 100.0, 100.0, 2.0, 100, 100),
            (0, 0, 100, 100)
        );
    }

    #[test]
    fn scrollbar_thumb_handles_short_split_panes() {
        use super::scrollbar_thumb_height;
        assert_eq!(scrollbar_thumb_height(23.440002, 400.0, 28.0), 23.440002);
        assert_eq!(scrollbar_thumb_height(0.0, 400.0, 28.0), 0.0);
        assert_eq!(scrollbar_thumb_height(100.0, 400.0, 28.0), 28.0);
        assert_eq!(scrollbar_thumb_height(100.0, 100.0, 32.0), 100.0);
    }

    #[test]
    fn rubberize_and_pixel_snap() {
        use super::{RUBBER_MAX_OVERSCROLL, pixel_snap, rubberize_target};
        // In-range motion is untouched.
        assert_eq!(rubberize_target(100.0, 50.0, 1000.0), 150.0);
        // Past either end: resisted, strictly inside the cap.
        let t = rubberize_target(0.0, -100.0, 1000.0);
        assert!(t < 0.0 && t > -RUBBER_MAX_OVERSCROLL, "{t}");
        let t2 = rubberize_target(t, -100.0, 1000.0);
        assert!(
            t < t2 || t2 < t,
            "further pull moves further out: {t} -> {t2}"
        );
        assert!(t2 > -RUBBER_MAX_OVERSCROLL && t2 < t, "{t2} vs {t}");
        let t3 = rubberize_target(1000.0, 100.0, 1000.0);
        assert!(t3 > 1000.0 && t3 < 1000.0 + RUBBER_MAX_OVERSCROLL, "{t3}");
        // Pulling back returns toward/into range.
        let back = rubberize_target(t, 30.0, 1000.0);
        assert!(back > t && back <= 0.0, "{back}");
        // Pixel snap: whole physical pixels, identity on grid.
        assert_eq!(pixel_snap(123.4, 1.0), 123.0);
        assert_eq!(pixel_snap(123.4, 2.0), 123.5);
        assert_eq!(pixel_snap(123.5, 2.0), 123.5);
        assert_eq!(pixel_snap(-10.2, 2.0), -10.0);
    }
}

#[cfg(test)]
mod theme_tests {
    use super::Theme;
    use super::themes::{find_preset, registry};
    use editor_core::NamedColor;

    #[test]
    fn registry_palettes_are_distinct_and_familied() {
        let reg = registry();
        let palettes: Vec<&Theme> = reg.iter().map(|d| &d.palette).collect();
        for i in 0..palettes.len() {
            for j in (i + 1)..palettes.len() {
                assert_ne!(palettes[i], palettes[j], "presets {i} and {j} identical");
            }
        }
        for def in reg.iter() {
            // Editor surface is ONE shared constant per family —
            // preset hues never reach it.
            if def.palette.light {
                assert_eq!(
                    def.palette.editor_surface(),
                    super::EDITOR_SURFACE_LIGHT,
                    "{} surface",
                    def.id
                );
                assert!(def.palette.text.0 < 120, "{} ink", def.id);
            } else {
                assert_eq!(
                    def.palette.editor_surface(),
                    super::EDITOR_SURFACE_DARK,
                    "{} surface",
                    def.id
                );
                assert!(def.palette.text.0 > 200, "{} ink", def.id);
            }
        }
        // Sepia family = dark-sepia + its light twin.
        assert_eq!(reg.iter().filter(|d| d.palette.sepia).count(), 2);
        // Document palette is FIXED per surface kind (the editor
        // text palette does not theme with the preset's hues).
        assert_eq!(super::doc_named_rgb(NamedColor::Blue), (95, 155, 250));
        assert_eq!(super::doc_named_rgb(NamedColor::Red), (240, 95, 95));
        assert_eq!(super::DOC_TEXT, (235, 238, 242));
        assert_eq!(
            super::doc_named_rgb_for(NamedColor::Blue, true),
            (25, 85, 170)
        );
        assert_eq!(
            super::doc_highlight_rgb_for(NamedColor::Blue, true),
            (25, 85, 170)
        );
        assert_eq!(
            super::doc_highlight_rgb_for(NamedColor::Blue, false),
            (49, 81, 130)
        );
        let base_dark = Theme::dark();
        // Remap is identity under Dark-family palettes, maps under Sepia.
        assert_eq!(base_dark.remap((240, 243, 248)), (240, 243, 248));
        let sepia = &find_preset("sepia").palette;
        assert_eq!(sepia.remap((240, 243, 248)), sepia.text_bright);
        assert_eq!(sepia.remap((255, 139, 139)), sepia.danger);
        let light = &find_preset("default-light").palette;
        let popup_ink = light.popup_text((240, 243, 248));
        assert!(popup_ink.0 < light.text_bright.0);
        assert!(popup_ink.1 < light.text_bright.1);
        assert!(popup_ink.2 < light.text_bright.2);
        assert_eq!(light.popup_text((140, 205, 255)), light.link);
        assert_eq!(base_dark.popup_text((240, 243, 248)), (240, 243, 248));
    }
}

#[cfg(test)]
mod gap_tests {
    use super::gap_between;
    use editor_core::BlockKind;

    #[test]
    fn notion_like_pairwise_gaps() {
        let g = |a: BlockKind, al: u32, b: BlockKind, bl: u32| gap_between(a, al, b, bl, 1.0);
        // Same-kind runs tighten (lists/todos/footnotes ≈ touching).
        assert_eq!(g(BlockKind::BulletList, 0, BlockKind::BulletList, 0), 2.0);
        assert_eq!(
            g(BlockKind::NumberedList, 0, BlockKind::NumberedList, 0),
            2.0
        );
        assert_eq!(g(BlockKind::Todo, 0, BlockKind::Todo, 0), 2.0);
        assert_eq!(g(BlockKind::Footnote, 0, BlockKind::Footnote, 0), 2.0);
        assert_eq!(g(BlockKind::Quote, 0, BlockKind::Quote, 0), 4.0);
        assert_eq!(g(BlockKind::Paragraph, 0, BlockKind::Paragraph, 0), 6.0);
        // Cross-kind: max(prev.after, next.before).
        assert_eq!(g(BlockKind::Paragraph, 0, BlockKind::BulletList, 0), 6.0);
        assert_eq!(g(BlockKind::BulletList, 0, BlockKind::Paragraph, 0), 6.0);
        // Symmetric margins: direction never matters (every kind
        // has before == after, so gap(A, B) == gap(B, A)).
        for heading in [
            BlockKind::Heading1,
            BlockKind::Heading2,
            BlockKind::Heading3,
            BlockKind::Heading4,
        ] {
            assert_eq!(
                g(BlockKind::Paragraph, 0, heading, 0),
                g(heading, 0, BlockKind::Paragraph, 0),
                "{heading:?} asymmetric"
            );
            assert_eq!(
                g(BlockKind::Code, 0, heading, 0),
                g(heading, 0, BlockKind::Code, 0),
                "{heading:?} asymmetric vs code"
            );
        }
        assert_eq!(g(BlockKind::Paragraph, 0, BlockKind::Heading1, 0), 34.0);
        assert_eq!(g(BlockKind::Heading1, 0, BlockKind::Paragraph, 0), 34.0);
        assert_eq!(g(BlockKind::Paragraph, 0, BlockKind::Heading2, 0), 26.0);
        assert_eq!(g(BlockKind::Paragraph, 0, BlockKind::Heading3, 0), 20.0);
        assert_eq!(g(BlockKind::Heading3, 0, BlockKind::Paragraph, 0), 20.0);
        // Embedded objects float with air on both sides.
        assert_eq!(g(BlockKind::Paragraph, 0, BlockKind::Code, 0), 16.0);
        assert_eq!(g(BlockKind::Code, 0, BlockKind::Paragraph, 0), 16.0);
        assert_eq!(g(BlockKind::Paragraph, 0, BlockKind::Divider, 0), 26.0);
        assert_eq!(g(BlockKind::Math, 0, BlockKind::Table, 0), 16.0);
        // Subordinate child hugs its parent.
        assert_eq!(g(BlockKind::Toggle, 0, BlockKind::Paragraph, 1), 3.0);
        assert_eq!(g(BlockKind::Heading2, 0, BlockKind::Paragraph, 1), 3.0);
        assert_eq!(g(BlockKind::BulletList, 0, BlockKind::BulletList, 1), 2.0);
        // Returning to top level restores the cross-kind gap.
        assert_eq!(g(BlockKind::Paragraph, 1, BlockKind::Paragraph, 0), 6.0);
        // Scale multiplies through (font-size tracking).
        assert_eq!(
            gap_between(BlockKind::Paragraph, 0, BlockKind::Heading1, 0, 1.5),
            51.0
        );
        assert_eq!(
            gap_between(BlockKind::BulletList, 0, BlockKind::BulletList, 0, 2.0),
            4.0
        );
    }
}

#[cfg(test)]
mod cover_tests {
    use super::{
        cover_band_height, cover_uv_rect, cover_uv_rect_trimmed, cover_zoom_anchor_focal,
        pane_cover_band_height,
    };

    #[test]
    fn band_height_clamps() {
        assert_eq!(cover_band_height(400.0), 150.0);
        assert_eq!(cover_band_height(2000.0), 300.0);
        assert!((cover_band_height(1000.0) - 240.0).abs() < 0.01);
    }

    #[test]
    fn pane_cover_height_fits_short_horizontal_splits() {
        assert_eq!(pane_cover_band_height(2000.0, 700.0), 300.0);
        assert_eq!(pane_cover_band_height(2000.0, 300.0), 120.0);
        assert_eq!(pane_cover_band_height(2000.0, 240.0), 90.0);
    }

    #[test]
    fn uv_window_covers_band_and_pans() {
        // 1600x900 image in a 1200x288 band at fit: width-limited
        // scale 0.75, visible height 384px of the 900.
        let (off, scale, range_x, range_y) =
            cover_uv_rect(1600.0, 900.0, 1200.0, 288.0, 0.5, 0.5, 1.0, 0.0);
        assert!(range_x.abs() < 0.01, "width exactly fills: {range_x}");
        assert!((range_y - (900.0 - 384.0) * 0.75).abs() < 0.5);
        assert!(
            off[1] > 0.28 && off[1] < 0.30,
            "centered vertically: {}",
            off[1]
        );
        assert!((scale[0] - 1.0).abs() < 0.01);
        // Focal extremes pin the window to the edges.
        let (off0, _, _, _) = cover_uv_rect(1600.0, 900.0, 1200.0, 288.0, 0.5, 0.0, 1.0, 0.0);
        let (off1, _, _, _) = cover_uv_rect(1600.0, 900.0, 1200.0, 288.0, 0.5, 1.0, 1.0, 0.0);
        assert!(off0[1].abs() < 0.001);
        assert!((off1[1] + scale[1] - 1.0).abs() < 0.001);
        // Zoom 2 shrinks the window on both axes.
        let (_, scale2, rx2, _) = cover_uv_rect(1600.0, 900.0, 1200.0, 288.0, 0.5, 0.5, 2.0, 0.0);
        assert!((scale2[0] - 0.5).abs() < 0.01);
        assert!(rx2 > 0.0);
        // Parallax shifts the window up but never out of range.
        let (offp, _, _, _) = cover_uv_rect(1600.0, 900.0, 1200.0, 288.0, 0.5, 0.5, 1.0, 10_000.0);
        assert!(offp[1] <= off[1] + 0.001 && offp[1] >= 0.0);
    }

    #[test]
    fn zoom_anchor_keeps_cursor_image_point() {
        // Zooming 1x -> 2x anchored at band point (300, 100) must
        // keep the same image point under the cursor.
        let (img_w, img_h, band_w, band_h): (f32, f32, f32, f32) = (1600.0, 900.0, 1200.0, 288.0);
        let s0 = (band_w / img_w).max(band_h / img_h);
        let point_at = |fx: f32, fy: f32, zoom: f32, cx: f32, cy: f32| {
            let s = s0 * zoom;
            let vw = band_w / s;
            let vh = band_h / s;
            (
                fx.clamp(0.0, 1.0) * (img_w - vw).max(0.0) + cx / s,
                fy.clamp(0.0, 1.0) * (img_h - vh).max(0.0) + cy / s,
            )
        };
        let before = point_at(0.5, 0.5, 1.0, 300.0, 100.0);
        let (fx, fy) = cover_zoom_anchor_focal(
            img_w, img_h, band_w, band_h, 0.5, 0.5, 1.0, 2.0, 300.0, 100.0,
        );
        let after = point_at(fx, fy, 2.0, 300.0, 100.0);
        assert!((before.0 - after.0).abs() < 0.5, "{before:?} vs {after:?}");
        assert!((before.1 - after.1).abs() < 0.5, "{before:?} vs {after:?}");
        // Anchoring at the band center with centered focal keeps
        // the focal at center.
        let (cx, cy) = cover_zoom_anchor_focal(
            img_w, img_h, band_w, band_h, 0.5, 0.5, 1.0, 3.0, 600.0, 144.0,
        );
        assert!((cx - 0.5).abs() < 0.01 && (cy - 0.5).abs() < 0.01);
    }

    #[test]
    fn trimmed_uv_frames_content_not_margins() {
        // 1455x963 image with ~64px transparent side margins:
        // trim [0.044, 0, 0.956, 1]. At fit zoom the visible
        // window must start at/after the content edge (no
        // transparent pixels sampled at the band's left edge).
        let trim = [64.0 / 1455.0, 0.0, 1391.0 / 1455.0, 1.0];
        let (off, scale, _, _) =
            cover_uv_rect_trimmed(1455.0, 963.0, Some(trim), 1920.0, 300.0, 0.5, 0.5, 1.0, 0.0);
        assert!(
            off[0] >= trim[0] - 0.001,
            "left edge in content: {}",
            off[0]
        );
        assert!(
            off[0] + scale[0] <= trim[2] + 0.001,
            "right edge in content: {}",
            off[0] + scale[0]
        );
        // Without trim the window includes the margins.
        let (off_full, _, _, _) = cover_uv_rect(1455.0, 963.0, 1920.0, 300.0, 0.5, 0.5, 1.0, 0.0);
        assert!(off_full[0] < trim[0], "untrimmed starts in margin");
        // None trim == plain cover_uv_rect.
        let a = cover_uv_rect_trimmed(800.0, 600.0, None, 1200.0, 300.0, 0.3, 0.7, 1.5, 0.0);
        let b = cover_uv_rect(800.0, 600.0, 1200.0, 300.0, 0.3, 0.7, 1.5, 0.0);
        assert_eq!(a, b);
    }
}

#[cfg(test)]
mod weight_tests {
    use super::{Weight, attrs_for_span};
    use editor_core::{BlockKind, InlineSpan};
    use glyphon::Color;

    #[test]
    fn editor_spans_always_shape_at_regular_weight() {
        // Bold markup, headings, and toggles keep their document
        // data but must render at Weight::NORMAL (regular), like
        // the page title.
        let mut bold = InlineSpan::new("b");
        bold.bold = true;
        for (span, kind) in [
            (&bold, BlockKind::Paragraph),
            (&InlineSpan::new("h"), BlockKind::Heading1),
            (&InlineSpan::new("t"), BlockKind::Toggle),
            (&InlineSpan::new("p"), BlockKind::Paragraph),
        ] {
            let attrs = attrs_for_span(
                span,
                kind,
                Color::rgb(255, 255, 255),
                "Serif",
                "Mono",
                false,
                None,
            );
            assert_eq!(attrs.weight, Weight::NORMAL, "kind {kind:?}");
        }
    }
}
