//! View-model structs passed from the app layer (`main.rs`) into the
//! renderer each frame: plain data, no behaviour.

/// Visual style of a text caret. Vim Normal/Visual modes use a
/// glyph-width block, Insert/Replace use a thin line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CaretStyle {
    Block,
    Line,
}

impl Default for CaretStyle {
    fn default() -> Self {
        CaretStyle::Line
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolbarAction {
    ToggleLeft,
    ToggleRight,
    Back,
    Forward,
    Home,
    Editor,
    Settings,
    Search,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowControl {
    Minimize,
    Maximize,
    Close,
}

/// One recent/favorite document row on the home screen.
pub struct HomeDocView {
    pub title: String,
    /// Folder relative to the library root (shown muted on the right).
    pub context: String,
    pub favorite: bool,
}

/// Clickable target on the home screen. `Doc` indexes the flattened
/// `favorites ++ recents` list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HomeHit {
    New,
    Doc(usize),
}

/// Home screen shown when no document is open (fresh library, last
/// document closed/deleted, or explicit `:home`).
pub struct HomeView {
    pub favorites: Vec<HomeDocView>,
    pub recents: Vec<HomeDocView>,
    /// Selected index into `favorites ++ recents`.
    pub selected: usize,
    /// Hover fade progress per hit target (buttons first, then rows).
    pub hover_p: Vec<f32>,
    pub version: u64,
}

/// Page header above the document blocks: full-surface-width cover
/// band, the centered page name (larger than H1), and a centered
/// tags row. Cover height animates via `cover_anim` (0..=1 spring),
/// so adding/removing a cover pushes content down / glides it up.
pub struct HeaderView {
    /// Stored page title ("" renders as muted placeholder).
    pub title: String,
    /// Placeholder text shown when title is empty ("Untitled" or "New database").
    pub title_placeholder: &'static str,
    /// Live inline-edit buffer + caret byte offset, when editing.
    pub title_edit: Option<(String, usize)>,
    /// Title-edit selection range (byte offsets), if any.
    pub sel: Option<(usize, usize)>,
    /// Insert-flash range + alpha factor for the title buffer.
    pub flash: Option<(usize, usize, f32)>,
    pub tags: Vec<String>,
    /// Cover attachment id, with focal point (0..=1) and zoom (>=1).
    pub cover_id: Option<String>,
    /// Transparent-border trim rect as fractions of the image
    /// ([x0, y0, x1, y1]); cover-fit frames this content rect so
    /// transparent margins never show as gaps. None = full image.
    pub cover_trim: Option<[f32; 4]>,
    pub focal_x: f32,
    pub focal_y: f32,
    pub zoom: f32,
    /// Cover band height animation progress (0..=1).
    pub cover_anim: f32,
    /// Hover-chrome fade (0..=1): buttons/ghosts/hint alpha.
    pub hover_alpha: f32,
    /// Glide offset for the inline-edit caret (spring-animated,
    /// mirroring the document caret).
    pub caret_offset: (f32, f32),
    /// Caret shape for the inline title editor.
    pub caret_style: CaretStyle,
    /// Pointer is over the cover band (enables drag/zoom affordances).
    pub hover_cover: bool,
    /// Pointer is over the title zone (enables add-cover/add-tag ghosts).
    pub hover_title: bool,
    pub dragging_cover: bool,
    /// Inline database properties block shown below the title when the
    /// open page is a row inside a database.
    pub row_props: Option<RowPropsView>,
}

/// A hit on the page header (cover band, its buttons, title, tags).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderHit {
    CopyPage,
    ChangeCover,
    RemoveCover,
    AddCover,
    AddTag,
    Tag(usize),
    Title,
    CoverBand,
}

/// Bottom status bar content (word count, block kind, zoom, ...).
pub struct StatusView {
    pub left: String,
    pub right: String,
    /// Short active Vim mode label (`NORMAL`, `INSERT`, ...).
    pub mode: String,
    /// Open `.templ` file buffers shown in the bottom bufferline.
    pub buffers: Vec<BufferTabView>,
    /// Active entry in `buffers`, if a document is open.
    pub active_buffer: Option<usize>,
    /// First tab in the currently visible bufferline window.
    pub buffer_start: usize,
    pub version: u64,
}

pub struct BufferTabView {
    pub title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BufferHit {
    Select(usize),
    Close(usize),
    ScrollBack,
    ScrollForward,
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
    /// Per-row mouse-hover progress (0..=1), parallel to `rows`.
    pub hover_p: Vec<f32>,
    /// First visible row (selected row is kept centered; rows
    /// above this index are scrolled off).
    pub first_row: usize,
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
    /// Per-option mouse-hover progress, parallel to `options`.
    pub hover_p: Vec<f32>,
}

/// One row of the block gutter context menu.
pub struct BlockMenuRowView {
    pub label: String,
    pub shortcut: Option<String>,
    pub danger: bool,
    pub disabled: bool,
    pub has_submenu: bool,
    pub separator_before: bool,
}

/// Block gutter context-menu popup (frosted overlay, like slash).
pub struct BlockMenuView {
    /// Desired top-left anchor (just right of the gutter icon at the
    /// block's top); the renderer clamps it into the window.
    pub anchor_x: f32,
    pub anchor_y: f32,
    pub items: Vec<BlockMenuRowView>,
    pub selected: usize,
    pub sel_y: f32,
    pub alpha: f32,
    pub y_offset: f32,
    pub submenu: Option<BlockSubmenuView>,
    pub version: u64,
    /// Per-item mouse-hover progress, parallel to `items`.
    pub hover_p: Vec<f32>,
}

pub struct BlockSubmenuView {
    pub items: Vec<BlockSubmenuRowView>,
    pub selected: usize,
    pub sel_y: f32,
    pub alpha: f32,
    /// First visible item index (windowing for short windows).
    pub start: usize,
    /// Number of visible items.
    pub visible: usize,
    /// Per-item mouse-hover progress, parallel to `items`.
    pub hover_p: Vec<f32>,
}

pub struct BlockSubmenuRowView {
    pub label: String,
    pub checked: bool,
}

/// Hit result for the block menu overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockMenuHit {
    Main(usize),
    Sub(usize),
    Panel,
}

pub struct ToolbarView {
    pub can_back: bool,
    pub can_forward: bool,
    pub title: String,
    /// Per-button hover fade (0..1), animated both directions.
    /// There is no persistent active-selected background.
    pub hover: Vec<(ToolbarAction, f32)>,
    pub version: u64,
}

/// Which inline editor a sidebar row's caret belongs to (the
/// renderer stores their raw positions separately for sampling).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowCaretKind {
    Meta,
    Rename,
}

/// Inline-editor caret for a sidebar row: byte offset into the
/// label plus the current glide offset (0 when settled/absent).
#[derive(Debug, Clone, Copy)]
pub struct RowCaret {
    pub byte: usize,
    pub offset: (f32, f32),
    pub kind: RowCaretKind,
    /// Caret shape for this inline editor.
    pub style: CaretStyle,
    /// Selection range (byte offsets into the label), if any.
    pub sel: Option<(usize, usize)>,
    /// Insert-flash range + alpha factor, if recently typed.
    pub flash: Option<(usize, usize, f32)>,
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
    /// Whether this row can be deleted (shows the hover trash icon).
    pub deletable: bool,
    /// Inline-editor caret (meta property / sidebar rename), if
    /// this row is currently being edited.
    pub caret: Option<RowCaret>,
}

/// One switcher icon button in a panel's header row (fixed
/// sides: File Explorer on the left; Outline/Properties/
/// Backlinks on the right). No selected background — hover
/// fade only. Rects are panel-relative logical coords.
pub struct PanelHeaderButton {
    pub id: crate::HeaderButtonId,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Hover fade (0..1), animated both directions.
    pub hover: f32,
}

pub struct SidebarView {
    pub open: bool,
    pub width: f32,
    /// Full (steady-state) panel width; header icons offset by
    /// `width - target_width` during slide animations so they
    /// ride the moving edge like the right panel's do.
    pub target_width: f32,
    pub focused: bool,
    pub version: u64,
    /// Animated selected-row highlight y (screen coords).
    pub selected_y: Option<f32>,
    pub rows: Vec<SidebarRowView>,
    /// Header switcher icons (panel-relative rects).
    pub header: Vec<PanelHeaderButton>,
    /// Explorer create-action icons in the compact row below
    /// the header border (panel-relative rects).
    pub actions: Vec<PanelHeaderButton>,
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
    /// Header switcher icons (panel-relative rects).
    pub header: Vec<PanelHeaderButton>,
}

/// One display row in the global-search palette: either a group
/// header or a hit.
pub struct SwitcherRowView {
    /// Group header label ("Pages", "Blocks", ...), if this is a header.
    pub header: Option<String>,
    /// Display title with `[match]` markers around query terms.
    pub title_hi: String,
    /// Secondary text (snippet/context) with `[match]` markers.
    pub sub_hi: String,
    pub icon: Option<&'static str>,
    /// Absolute index into the results list, `None` for headers.
    pub hit_index: Option<usize>,
}

pub struct SwitcherView {
    pub query: String,
    /// Caret shape for the query input.
    pub caret_style: CaretStyle,
    /// Query caret byte offset (len = end).
    pub caret_byte: usize,
    /// Query caret glide offset (0 when settled).
    pub caret_offset: (f32, f32),
    /// Query selection range (byte offsets), if any.
    pub sel: Option<(usize, usize)>,
    /// Insert-flash range + alpha factor for the query.
    pub flash: Option<(usize, usize, f32)>,
    pub rows: Vec<SwitcherRowView>,
    /// Absolute selected result index.
    pub selected: usize,
    pub version: u64,
    /// Fractional selected row within the window (slides).
    pub sel_y: f32,
    pub alpha: f32,
    pub y_offset: f32,
    /// Grow-down open animation progress (0..=1).
    pub grow: f32,
    /// Active filter description line.
    pub filter_label: String,
    /// Per-row mouse-hover progress, parallel to `rows`.
    pub hover_p: Vec<f32>,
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
    /// Per-row mouse-hover progress, parallel to `rows`.
    pub hover_p: Vec<f32>,
}

/// `[[` page-link completion popup (slash-menu chrome).
pub struct LinkPopupView {
    pub query: String,
    /// Visible page titles.
    pub rows: Vec<String>,
    /// Selected row within the visible window.
    pub selected: usize,
    pub version: u64,
    /// Fractional selected row within the window (slides).
    pub sel_y: f32,
    pub alpha: f32,
    pub y_offset: f32,
    /// Per-row mouse-hover progress, parallel to `rows`.
    pub hover_p: Vec<f32>,
}

/// Rich hover-card content for a database page link: breadcrumb,
/// bold title, and a miniature table preview.
#[derive(Debug, Clone)]
pub struct LinkPreviewDatabase {
    pub crumb: String,
    pub title: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub button_label: String,
}

/// Hover preview card for a link (internal targets preview their
/// page; broken targets are flagged).
pub struct LinkPreviewView {
    /// Anchor (link rect bottom-left), clamped by the renderer.
    pub x: f32,
    pub y: f32,
    /// Card lines: title first, then snippet lines.
    pub lines: Vec<String>,
    /// Present for database page links: renders the rich card.
    pub database: Option<LinkPreviewDatabase>,
    pub broken: bool,
    pub alpha: f32,
    pub y_offset: f32,
    pub version: u64,
}

/// Table-block cell focus/edit state for the renderer.
#[derive(Debug, Clone)]
pub struct TableFocusView {
    pub block_index: usize,
    pub row: usize,
    pub col: usize,
    /// (text, caret byte offset) while a cell edit is active.
    pub editing: Option<(String, usize)>,
    /// Caret shape for the active cell editor.
    pub caret_style: CaretStyle,
    /// Cell-edit selection range (byte offsets), if any.
    pub sel: Option<(usize, usize)>,
    /// Insert-flash range + alpha factor for the cell buffer.
    pub flash: Option<(usize, usize, f32)>,
}

/// Lightweight read-only snapshot of a database table rendered in an
/// inactive vertical split pane (e.g. while a row page is open in side peek).
#[derive(Debug, Clone)]
pub struct InactiveDbView {
    pub columns: Vec<(String, String)>,
    pub rows: Vec<Vec<String>>,
    pub peeked_row_idx: Option<usize>,
}

/// One property row displayed beneath the title on a database row page.
#[derive(Debug, Clone)]
pub struct RowPropItemView {
    pub name: String,
    pub kind: String,
    pub display: String,
}

/// Properties block displayed below the page title when editing a database row page.
#[derive(Debug, Clone)]
pub struct RowPropsView {
    pub items: Vec<RowPropItemView>,
    pub hover_row: Option<usize>,
    /// Currently inline-edited row index + live buffer + caret byte offset.
    pub editing: Option<(usize, String, usize)>,
}

/// Hit targets inside the row-page properties block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowPropHit {
    Value(usize),
    AddProperty,
}

/// A non-focused document pane rendered with the same block layout and
/// decoration pipeline as the active editor document.
pub struct PaneDocView<'a> {
    pub id: u64,
    pub doc: &'a editor_core::Document,
    pub title: &'a str,
    pub tags: &'a [String],
    pub cover_id: Option<&'a str>,
    pub cover_trim: Option<[f32; 4]>,
    pub cover_focal_x: f32,
    pub cover_focal_y: f32,
    pub cover_zoom: f32,
    pub cover_anim: f32,
    pub scroll: f32,
    pub caret_style: CaretStyle,
    pub caret_after: bool,
    pub source_blocks: &'a std::collections::HashSet<String>,
    /// Populated when this inactive pane holds a database page.
    pub database: Option<InactiveDbView>,
    /// Populated when this inactive pane holds a database row page.
    pub row_props: Option<RowPropsView>,
}

/// Interactive hit target on the database page view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DbHit {
    ViewPill,
    ViewSettings,
    NewRow,
    NewMenu,
    AddProperty,
    ColumnHeader(usize),
    NewPageRow,
    Cell(usize, usize),
    /// Hover `OPEN` / `CLOSE` pill button on the Name cell to open/close
    /// the row page in a vertical split pane.
    OpenRow(usize),
    /// Inside an open database popover (keeps clicks from closing it).
    PopoverPanel,
    PopoverKind(usize),
    PopoverConfirm,
    PopoverNameInput,
    PopoverViewSwitch(templnote_storage::DatabaseViewKind),
    PopoverNewAction(usize),
    PopoverColAction(usize),
    DatePrevMonth,
    DateNextMonth,
    DateToday,
    DateDay(i64, u32, u32),
    DateClear,
}

/// Metadata for one database column in the table view.
#[derive(Debug, Clone)]
pub struct DbColumnView {
    pub name: String,
    pub kind: String,
    /// `Some(false)` = ascending, `Some(true)` = descending.
    pub sort_desc: Option<bool>,
}

/// Which database toolbar/header popover is currently open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbPopoverKind {
    AddProperty,
    ViewSettings,
    NewMenu,
    ColumnMenu(usize),
    DatePicker(usize, usize),
}

/// Plain-data view model for the open database popover.
pub struct DbPopoverView {
    pub kind: DbPopoverKind,
    /// Anchor coordinates in logical window space.
    pub anchor_x: f32,
    pub anchor_y: f32,
    pub alpha: f32,
    pub y_offset: f32,
    pub name: String,
    pub options: String,
    pub selected_kind_idx: usize,
    pub focused_field: usize,
    pub hover_idx: Option<usize>,
    pub hover_hit: Option<DbHit>,
    pub column_is_title: bool,
    pub active_view_kind: templnote_storage::DatabaseViewKind,
    pub filter_count: usize,
    pub sort_count: usize,
    /// Date-picker state (used when `kind == DatePicker`).
    pub cal_year: i64,
    pub cal_month: u32,
    pub selected_date: Option<(i64, u32, u32)>,
    pub today_date: (i64, u32, u32),
}

/// Per-element hover fades (0..=1) for database chrome.
#[derive(Debug, Clone, Copy, Default)]
pub struct DbHoverView {
    pub view_pill: f32,
    pub settings_btn: f32,
    pub new_btn: f32,
    pub new_menu_btn: f32,
    pub add_property: f32,
    pub new_page_row: f32,
    pub hovered_row: Option<usize>,
    pub hovered_col_header: Option<usize>,
    /// Hover fade (0..=1) for the `OPEN` / `CLOSE` pill on the hovered row.
    pub open_pill: f32,
}

pub struct DatabaseView {
    pub columns: Vec<String>,
    /// Per-column schema metadata for icons, badges, and sorting.
    pub column_defs: Vec<DbColumnView>,
    /// Formatted cell strings (shared with app state; see
    /// `DatabaseState::view_rows`).
    pub rows: std::rc::Rc<Vec<Vec<String>>>,
    /// Caret shape for the active cell editor.
    pub caret_style: CaretStyle,
    /// Cell-editor caret byte offset.
    pub caret_byte: usize,
    /// Cell-editor caret glide offset (0 when settled).
    pub caret_offset: (f32, f32),
    /// Cell-editor selection range (byte offsets), if any.
    pub sel: Option<(usize, usize)>,
    /// Insert-flash range + alpha factor for the cell buffer.
    pub flash: Option<(usize, usize, f32)>,
    pub selected: (usize, usize),
    /// Spring-interpolated `(row, col)` for smooth focus ring gliding.
    pub sel_anim: (f32, f32),
    /// Whether the database grid currently holds keyboard focus.
    pub focused: bool,
    pub editing: Option<String>,
    pub scroll_x: f32,
    pub scroll_y: f32,
    pub version: u64,
    /// Cell-editor fade (0..=1) while an edit is open/closing.
    pub editor_alpha: f32,
    /// Just-added row animation: (row index, alpha, y_offset).
    pub new_row: Option<(usize, f32, f32)>,
    /// Just-added column animation: (col index, alpha).
    pub new_col: Option<(usize, f32)>,
    /// Hover fades for database controls/rows/headers.
    pub hover: DbHoverView,
    /// Open toolbar/header popover (Add property, View settings, New menu, Column menu).
    pub popover: Option<DbPopoverView>,
    /// Active database view kind (`table`, `board`, `calendar`).
    pub view_kind: templnote_storage::DatabaseViewKind,
    /// Grouped columns for Board view: `(header_label, vec![(row_title, subtitle)])`.
    pub groups: Vec<(String, Vec<(String, String)>)>,
    /// Active month for Calendar view.
    pub calendar_year: i64,
    pub calendar_month: u32,
    /// Calendar day buckets: `YYYY-MM-DD` → row titles.
    pub calendar_cells: std::collections::BTreeMap<String, Vec<String>>,
    /// Index of the visible row currently open in the side-peek split pane, if any.
    pub peeked_row_idx: Option<usize>,
}

/// Height of the database view-switcher tab bar above the grid/board/calendar.
pub const DB_TAB_H: f32 = 38.0;

/// Database grid geometry shared by the app layer (scroll math)
/// and the renderer (column widths/row height).
pub const DB_FIRST_COL_W: f32 = 260.0;
pub const DB_COL_W: f32 = 170.0;
pub const DB_ADD_PROP_W: f32 = 156.0;
pub const DB_ROW_H: f32 = 36.0;
/// Number of subtle empty ghost rows drawn beneath `+ New page`
/// when a table is newly created or has few rows.
pub const DB_MIN_GHOST_ROWS: usize = 4;

/// Emoji picker grid geometry (shared by app + renderer).
pub const EMOJI_COLS: usize = 13;
pub const EMOJI_VISIBLE_ROWS: usize = 6;

/// Emoji picker popup content (visible window of the filtered list).
pub struct EmojiView {
    pub query: String,
    /// Caret shape for the query input.
    pub caret_style: CaretStyle,
    /// Query caret byte offset (len = end).
    pub caret_byte: usize,
    /// Query caret glide offset (0 when settled).
    pub caret_offset: (f32, f32),
    /// Query selection range (byte offsets), if any.
    pub sel: Option<(usize, usize)>,
    /// Insert-flash range + alpha factor for the query.
    pub flash: Option<(usize, usize, f32)>,
    pub cells: Vec<String>,
    /// Fractional selected cell within the visible window (slides).
    pub sel_frac: f32,
    pub version: u64,
    pub alpha: f32,
    pub y_offset: f32,
    /// Per-cell mouse-hover progress, parallel to `cells`.
    pub hover_p: Vec<f32>,
}
