mod renderer;

mod app_buffers;
mod app_database;
mod app_fields;
mod app_home;
mod app_input;
mod app_links;
mod app_media;
mod app_panels;
mod app_panes;
mod app_storage;
mod app_table;
mod app_tree;
mod app_views;
mod app_vim;
mod media_cache;
mod settings;
mod vim;

use settings::{
    EDITOR_SIZE_LADDER, PersistedSettings, ThemeMode, ZOOM_LADDER, clamp_panel_width, clamp_zoom,
    executable_extension_denied, load_settings, open_url, save_settings, snap_editor_size,
};

use editor_core::{
    Block, BlockKind, CalloutKind, Cursor, Document, grapheme_floor, is_word_char,
    next_char_boundary, prev_char_boundary,
};
use renderer::{
    BlockMenuHit, BlockMenuRowView, BlockMenuView, BlockSubmenuRowView, BlockSubmenuView,
    BufferHit, CaretStyle, DB_COL_W, DB_FIRST_COL_W, DB_ROW_H, DatabaseView, DbColumnView, DbHit,
    DbHoverView, DbPopoverKind, DbPopoverView, EMOJI_COLS, EMOJI_VISIBLE_ROWS, EmojiView,
    FontDropdownView, HeaderHit, HomeDocView, HomeHit, HomeView, InactiveDbView,
    PanelHeaderButton, PanelSide, Renderer, RightPanelView, RowCaret, RowCaretKind, RowPropHit,
    RowPropItemView, RowPropsView, SIDEBAR_ROW_H, SettingsView, SidebarRowView, SidebarView,
    StatusView, SwitcherRowView, SwitcherView, TableFocusView, ToolbarAction, ToolbarView,
};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::io::{Cursor as IoCursor, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    Arc, Mutex,
    mpsc::{Receiver, sync_channel},
};
use std::time::{Duration, Instant};
use templnote_storage::{
    BlockDto, BlockUpsert, GlobalHit, GlobalHitKind, LibraryIndex, LinkRef, PropertyDef, Workspace,
    block_to_dto, default_library_dir, default_workspace_db_path, import_markdown_file,
    resolve_workspace_db,
};
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalPosition,
    event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey},
    window::{Window, WindowId},
};

const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(500);
const SAVE_DEBOUNCE: Duration = Duration::from_millis(300);
const MIN_WINDOW_WIDTH: u32 = 640;
const MIN_WINDOW_HEIGHT: u32 = 400;
const DEFAULT_WINDOW_WIDTH: u32 = 800;
const DEFAULT_WINDOW_HEIGHT: u32 = 600;

#[derive(Debug, Clone, Copy)]
pub(crate) enum AppUserEvent {
    StorageChanged,
    TreeBuilt,
    ThemeChanged,
    MediaDecoded,
}

/// Identity of a panel header button: a panel-item switcher
/// icon, or a File Explorer create action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum HeaderButtonId {
    Switch(PanelItem),
    /// New .templ document (in the selected folder, else root).
    CreateFile,
    /// New folder — always at the library root.
    CreateFolder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum PanelItem {
    FileExplorer,
    Outline,
    /// Page properties & tags editor (the inspector).
    Properties,
    /// Pages/blocks linking to the current page, plus broken links.
    Backlinks,
}

impl PanelItem {
    fn name(&self) -> &'static str {
        match self {
            PanelItem::FileExplorer => "file_explorer",
            PanelItem::Outline => "outline",
            PanelItem::Properties => "properties",
            PanelItem::Backlinks => "backlinks",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        match name {
            "file_explorer" => Some(PanelItem::FileExplorer),
            "outline" => Some(PanelItem::Outline),
            "properties" => Some(PanelItem::Properties),
            "backlinks" => Some(PanelItem::Backlinks),
            _ => None,
        }
    }
}

type SavedBlocks = HashMap<String, (u64, BlockDto)>;

// Theme presets are data-driven: see `renderer::themes`
// (embedded built-ins + user JSON files in the config themes dir).

/// In-flight panel-item switch: outgoing item (None = panel was
/// empty) crossfades+drifts out while the incoming item fades
/// in; spring progress 0→1 over ~300ms.
#[derive(Debug, Clone)]
struct PanelTransition {
    from: Option<PanelItem>,
    to: PanelItem,
    spring: Spring,
}

#[derive(Debug, Clone)]
struct PanelState {
    open: bool,
    item: Option<PanelItem>,
    /// User-chosen width; None means proportional (~20% of window).
    user_width: Option<f32>,
}

#[derive(Debug, Clone)]
enum TreeKind {
    #[allow(dead_code)]
    Folder(PathBuf),
    #[allow(dead_code)]
    File(PathBuf),
    Page { file: PathBuf, page_id: String },
    DatabasePage { file: PathBuf, page_id: String },
    RowPage { file: PathBuf, page_id: String },
}

#[derive(Debug, Clone)]
struct TreeNode {
    node_id: String,
    label: String,
    depth: usize,
    kind: TreeKind,
    icon: Option<&'static str>,
    chevron_down: Option<bool>,
    /// Whether this node has children worth revealing (an arrow is
    /// shown only then). Plain single-page files are leaves.
    expandable: bool,
}

struct SidebarEditState {
    node_id: String,
    buffer: String,
    caret: usize,
    sel: Option<(usize, usize)>,
    history: FieldHistory,
    vim: app_fields::FieldVim,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FontCategory {
    Editor,
    Ui,
    Code,
    /// Editor point-size dropdown (same popup chrome, pt ladder items).
    EditorSize,
}

struct FontDropdownState {
    category: FontCategory,
    options: Vec<String>,
    selected: usize,
    scroll: usize,
    alpha_spring: Spring,
    sel_spring: Spring,
    /// Per-option mouse-hover springs (keyed by absolute option index).
    hover_anims: HashMap<usize, Spring>,
    /// Playing the two-way close animation (fade/grow back out).
    closing: bool,
}

/// Damped harmonic-oscillator animation (physics-based easing):
/// acceleration = -k*(value-target) - c*velocity, integrated with
/// semi-implicit Euler substeps. Damping ratio \u{3b6} = c / (2\u{221a}(k\u{00b7}m)):
/// \u{3b6}=1 is critically damped (smooth, no overshoot), \u{3b6}\u{2248}0.5-0.7 bounces.
#[derive(Debug, Clone, Copy)]
struct Spring {
    value: f32,
    velocity: f32,
    target: f32,
    stiffness: f32,
    damping: f32,
}

impl Spring {
    /// Standard popup fade-in (0 -> 1) used by every popup window:
    /// slow, critically damped (settles in ~300ms, no overshoot),
    /// matching the selection-slide feel.
    fn popup_in() -> Self {
        Self::new(0.0, 1.0, 350.0, 37.0)
    }

    /// Standard popup slide-in (10px -> 0), same gentle tuning.
    fn popup_y() -> Self {
        Self::new(10.0, 0.0, 350.0, 37.0)
    }

    /// Selection-slide spring settled at `value` (k350/c37) —
    /// the one tuning every popup/panel/database selection uses.
    fn sel(value: f32) -> Self {
        Self::new(value, value, 350.0, 37.0)
    }

    /// Mouse-hover fade spring (300/30), starts at 0.
    fn hover() -> Self {
        Self::new(0.0, 0.0, 300.0, 30.0)
    }

    fn new(value: f32, target: f32, stiffness: f32, damping: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
            target,
            stiffness,
            damping,
        }
    }

    fn step(&mut self, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        let steps = (dt / (1.0 / 120.0)).ceil().max(1.0) as u32;
        let h = dt / steps as f32;
        for _ in 0..steps {
            let accel = -self.stiffness * (self.value - self.target) - self.damping * self.velocity;
            self.velocity += accel * h;
            self.value += self.velocity * h;
        }
    }

    fn retarget(&mut self, target: f32) {
        self.target = target;
    }

    /// Retargets a selection-slide spring (row units) with a
    /// full-travel glide: the highlight physically travels the
    /// whole distance to the new row (velocity preserved across
    /// retargets, so repeated steps chase smoothly) and the plain
    /// critically-damped k350/c37 spring settles it in ~250ms.
    /// Only large jumps (wrap-around, Home/End, query resets —
    /// more than 2 rows away) catch up: the value is pulled to
    /// within 0.5 rows of the target with a moderate approach
    /// velocity, so long lists never sweep and rapid stepping
    /// trails at most ~2 rows. The renderer clamps the drawn
    /// quad pinned exactly to the selected row, so the bar
    /// stays centered on the text at every instant.
    /// Called every frame from the view builders; the catch-up
    /// only fires while the spring is still far behind the target.
    fn retarget_sel(&mut self, target: f32) {
        let delta = target - self.value;
        if delta.abs() > 2.0 {
            let dir = delta.signum();
            self.value = target - dir * 0.5;
            self.velocity = dir * 4.0;
        }
        self.retarget(target);
    }

    fn settled(&self, eps: f32) -> bool {
        (self.value - self.target).abs() <= eps && self.velocity.abs() <= eps * 20.0
    }
}

/// Advances a scroll spring one step with rubber-band release
/// semantics shared by the doc and panel springs. Returns
/// `(display_offset, clear_spring)`: overscroll shows while in
/// flight; settled inside bounds hard-snaps to the pixel grid
/// and clears (no creep tail); from overscroll it retargets
/// the bound with bouncy underdamped tuning (decaying rebounds
/// ∝ pull). `idle_beyond` (input quiet ~80ms while past a
/// bound) starts the bounce immediately instead of waiting
/// for the overdamped approach to settle first.
fn step_scroll_spring(
    spring: &mut Spring,
    dt: f32,
    max: f32,
    scale: f32,
    idle_beyond: bool,
) -> (f32, bool) {
    spring.step(dt);
    if idle_beyond {
        spring.stiffness = 120.0;
        spring.damping = 4.8;
        spring.retarget(renderer::pixel_snap(spring.target.clamp(0.0, max), scale));
        return (spring.value, false);
    }
    if spring.settled(0.5) {
        let end = renderer::pixel_snap(spring.value.clamp(0.0, max), scale);
        if spring.value < 0.0 || spring.value > max {
            spring.stiffness = 120.0;
            spring.damping = 4.8;
            spring.retarget(end);
            (spring.value, false)
        } else {
            (end, true)
        }
    } else {
        (spring.value, false)
    }
}

/// Smooth caret glide shared by every text input (document,
/// page title, meta inspector, sidebar rename, table cell,
/// switcher/emoji search, database cell): after each render the
/// raw caret screen position is sampled; when it moves, a spring
/// (260/32, critically damped) chases it and the renderer draws
/// the caret at raw + offset, so typing/backspacing/word jumps
/// glide instead of jumping. Offset returns to (0,0) on settle.
#[derive(Debug, Clone, Default)]
struct CaretGlide {
    anim: Option<(Spring, Spring)>,
    last_pos: Option<(f32, f32)>,
    offset: (f32, f32),
}

impl CaretGlide {
    fn clear(&mut self) {
        self.anim = None;
        self.last_pos = None;
        self.offset = (0.0, 0.0);
    }

    fn active(&self) -> bool {
        self.anim.is_some()
    }

    /// Records the caret's raw position after a render, starting
    /// or retargeting the glide when it moved.
    fn sample(&mut self, pos: (f32, f32)) {
        if let Some(prev) = self.last_pos {
            let dist = ((pos.0 - prev.0).powi(2) + (pos.1 - prev.1).powi(2)).sqrt();
            if dist > 2.0 {
                match &mut self.anim {
                    Some((sx, sy)) => {
                        sx.retarget(pos.0);
                        sy.retarget(pos.1);
                    }
                    None => {
                        self.anim = Some((
                            Spring::new(prev.0, pos.0, 260.0, 32.0),
                            Spring::new(prev.1, pos.1, 260.0, 32.0),
                        ));
                    }
                }
            }
        }
        self.last_pos = Some(pos);
    }

    fn step(&mut self, dt: f32) {
        if let Some((sx, sy)) = &mut self.anim
            && let Some(pos) = self.last_pos
        {
            sx.retarget(pos.0);
            sy.retarget(pos.1);
            sx.step(dt);
            sy.step(dt);
            self.offset = (sx.value - pos.0, sy.value - pos.1);
            if sx.settled(0.5) && sy.settled(0.5) {
                self.anim = None;
                self.offset = (0.0, 0.0);
            }
        }
    }
}

/// Per-node accordion animation for tree rows (staggered unfold).
struct RowAnim {
    /// Earliest start (stagger delay after expansion).
    at: Instant,
    alpha: Spring,
    y: Spring,
}

/// A row animating out after collapse (rendered briefly as it folds
/// back into its parent). `frac` is its starting fractional tree
/// index (its old slot in the new layout); `y` springs it from 0 to
/// the parent slot offset while `alpha` springs 1 -> 0.
struct DepartingRow {
    frac: f32,
    node_id: String,
    label: String,
    depth: usize,
    icon: Option<&'static str>,
    chevron_down: Option<bool>,
    selected: bool,
    alpha: Spring,
    y: Spring,
}

/// Standard ease-out cubic (used for departing-row fades).
fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

struct EmojiPickerState {
    alpha_spring: Spring,
    y_spring: Spring,
    sel_spring: Spring,
    /// Query selection (Ctrl+A) + field-local undo history.
    sel: Option<(usize, usize)>,
    caret: usize,
    history: FieldHistory,
    vim: app_fields::FieldVim,
    /// Per-cell mouse-hover springs (keyed by absolute result index).
    hover_anims: HashMap<usize, Spring>,
    closing: bool,
    query: String,
    /// Filtered emoji characters (all, when the query is empty).
    results: Vec<&'static str>,
    selected: usize,
    scroll_row: usize,
    version: u64,
}

struct SwitcherState {
    query: String,
    /// Query selection (Ctrl+A) + field-local undo history.
    sel: Option<(usize, usize)>,
    caret: usize,
    history: FieldHistory,
    vim: app_fields::FieldVim,
    results: Vec<GlobalHit>,
    selected: usize,
    start: usize,
    version: u64,
    alpha_spring: Spring,
    y_spring: Spring,
    sel_spring: Spring,
    /// Per-row mouse-hover springs (keyed by absolute result index).
    hover_anims: HashMap<usize, Spring>,
    closing: bool,
    filter: Option<GlobalHitKind>,
}

struct DbRow {
    page_id: String,
    title: String,
    values: std::collections::BTreeMap<String, serde_json::Value>,
    created_at: i64,
    updated_at: i64,
}

/// In-progress table-cell edit (plain text; committed as one span).
struct TableEditState {
    block_index: usize,
    row: usize,
    col: usize,
    text: String,
    caret: usize,
    anchor: Option<usize>,
    original_spans: Vec<editor_core::InlineSpan>,
    history: FieldHistory,
    vim: app_fields::FieldVim,
}

struct DbPopoverState {
    kind: DbPopoverKind,
    anchor_x: f32,
    anchor_y: f32,
    /// Open animation progress (0..=1).
    spring: Spring,
    /// Property name input buffer (Add Property / Rename).
    name: String,
    /// Comma-separated options input buffer (for select / multi_select).
    options: String,
    /// Selected index inside `ADD_PROPERTY_KINDS` (Add Property).
    selected_kind_idx: usize,
    /// 0 = name input, 1 = options input.
    focused_field: usize,
    /// Currently hovered item index inside the popover.
    hover_idx: Option<usize>,
    /// Currently hovered specific hit inside the popover (date picker controls/days).
    hover_hit: Option<DbHit>,
    /// Displayed month/year in the DatePicker popover.
    cal_year: i64,
    cal_month: u32,
    /// Currently selected date `(year, month, day)` in the DatePicker popover.
    selected_date: Option<(i64, u32, u32)>,
}

/// State for the inline database-properties block displayed below the title
/// when the active page is a row inside a database.
struct RowPropsState {
    database_id: String,
    database_page_id: String,
    row_page_id: String,
    schema: Vec<PropertyDef>,
    values: HashMap<String, serde_json::Value>,
    created_at: i64,
    updated_at: i64,
    relation_titles: HashMap<String, String>,
    hover_row: Option<usize>,
    editing: Option<(usize, String, usize)>,
}

struct DatabaseState {
    database_id: String,
    page_id: String,
    schema: Vec<PropertyDef>,
    rows: Vec<DbRow>,
    /// Row indices after applying active view filters and sorts.
    visible_row_indices: Vec<usize>,
    /// Saved views for this database (`table`, `board`, `calendar`).
    views: Vec<templnote_storage::DatabaseViewDto>,
    /// Index of the active view inside `views` (when non-empty).
    active_view_idx: usize,
    /// Active view kind (mirrors active saved view or defaults to Table).
    view_kind: templnote_storage::DatabaseViewKind,
    /// Active view configuration (filters, sorts, group_by, date_property_id, hidden cols).
    view_config: templnote_storage::DatabaseViewConfig,
    /// Grouped buckets (populated when `group_by` is active, e.g. Board view).
    groups: Vec<templnote_storage::RowGroup>,
    /// Calendar buckets (`YYYY-MM-DD` → original row indices).
    calendar: std::collections::BTreeMap<String, Vec<usize>>,
    /// Resolved titles for `relation` property target page IDs.
    relation_titles: std::collections::HashMap<String, String>,
    /// Formatted cell strings for the grid view, rebuilt only on
    /// refresh (the view builder clones this Rc per frame instead
    /// of reformatting every cell every frame).
    view_rows: std::rc::Rc<Vec<Vec<String>>>,
    selected: (usize, usize),
    editing: Option<String>,
    /// Cell-editor selection (Ctrl+A) + field-local undo history.
    edit_sel: Option<(usize, usize)>,
    edit_caret: usize,
    edit_history: FieldHistory,
    vim: app_fields::FieldVim,
    scroll_x: f32,
    scroll_y: f32,
    version: u64,
    sel_col_spring: Spring,
    sel_row_spring: Spring,
    editor_spring: Spring,
    last_row_count: usize,
    row_birth: Option<(Instant, usize)>,
    col_birth: Option<(Instant, usize)>,
    popover: Option<DbPopoverState>,
    hover_anims: HashMap<DbHit, Spring>,
    hovered_row: Option<usize>,
    hovered_col_header: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelFocus {
    Editor,
    Left,
    Right,
}

#[derive(Debug, Clone)]
struct HistoryEntry {
    file: PathBuf,
    page_id: String,
}

#[derive(Debug, Clone, Copy)]
enum SlashAction {
    Block(BlockKind),
    Callout(CalloutKind),
    Media(BlockKind),
    /// Creates a new database child page and inserts a reference link block.
    Database,
    /// Inserts an inline `DatabaseView` block pointing to a database page.
    DatabaseInline,
    /// Marks the current page as a reusable template.
    Template,
    Columns(u8),
}

struct SlashCommand {
    name: &'static str,
    aliases: &'static [&'static str],
    action: SlashAction,
}

const SLASH_COMMANDS: &[SlashCommand] = &[
    SlashCommand {
        name: "Text",
        aliases: &["paragraph", "plain"],
        action: SlashAction::Block(BlockKind::Paragraph),
    },
    SlashCommand {
        name: "Heading 1",
        aliases: &["h1", "title"],
        action: SlashAction::Block(BlockKind::Heading1),
    },
    SlashCommand {
        name: "Heading 2",
        aliases: &["h2"],
        action: SlashAction::Block(BlockKind::Heading2),
    },
    SlashCommand {
        name: "Table",
        aliases: &["table", "grid"],
        action: SlashAction::Block(BlockKind::Table),
    },
    SlashCommand {
        name: "Heading 3",
        aliases: &["h3"],
        action: SlashAction::Block(BlockKind::Heading3),
    },
    SlashCommand {
        name: "Heading 4",
        aliases: &["h4"],
        action: SlashAction::Block(BlockKind::Heading4),
    },
    SlashCommand {
        name: "Heading 5",
        aliases: &["h5"],
        action: SlashAction::Block(BlockKind::Heading5),
    },
    SlashCommand {
        name: "Heading 6",
        aliases: &["h6"],
        action: SlashAction::Block(BlockKind::Heading6),
    },
    SlashCommand {
        name: "Bulleted list",
        aliases: &["bullet", "list", "ul"],
        action: SlashAction::Block(BlockKind::BulletList),
    },
    SlashCommand {
        name: "Numbered list",
        aliases: &["numbered", "ordered", "ol"],
        action: SlashAction::Block(BlockKind::NumberedList),
    },
    SlashCommand {
        name: "To-do",
        aliases: &["todo", "check", "checkbox"],
        action: SlashAction::Block(BlockKind::Todo),
    },
    SlashCommand {
        name: "Quote",
        aliases: &["blockquote"],
        action: SlashAction::Block(BlockKind::Quote),
    },
    SlashCommand {
        name: "Callout",
        aliases: &["note", "info", "highlight"],
        action: SlashAction::Callout(CalloutKind::Note),
    },
    SlashCommand {
        name: "Callout · Tip",
        aliases: &["tip", "hint"],
        action: SlashAction::Callout(CalloutKind::Tip),
    },
    SlashCommand {
        name: "Callout · Important",
        aliases: &["important"],
        action: SlashAction::Callout(CalloutKind::Important),
    },
    SlashCommand {
        name: "Callout · Warning",
        aliases: &["warning", "warn"],
        action: SlashAction::Callout(CalloutKind::Warning),
    },
    SlashCommand {
        name: "Callout · Caution",
        aliases: &["caution", "danger"],
        action: SlashAction::Callout(CalloutKind::Caution),
    },
    SlashCommand {
        name: "Code",
        aliases: &["codeblock", "snippet"],
        action: SlashAction::Block(BlockKind::Code),
    },
    SlashCommand {
        name: "Toggle",
        aliases: &["toggle", "details", "collapse", "fold"],
        action: SlashAction::Block(BlockKind::Toggle),
    },
    SlashCommand {
        name: "Math",
        aliases: &["math", "latex", "equation", "tex"],
        action: SlashAction::Block(BlockKind::Math),
    },
    SlashCommand {
        name: "Diagram",
        aliases: &["diagram", "mermaid", "chart", "graph"],
        action: SlashAction::Block(BlockKind::Diagram),
    },
    SlashCommand {
        name: "Divider",
        aliases: &["hr", "horizontal rule", "line"],
        action: SlashAction::Block(BlockKind::Divider),
    },
    SlashCommand {
        name: "Image",
        aliases: &["picture", "photo"],
        action: SlashAction::Media(BlockKind::Image),
    },
    SlashCommand {
        name: "Audio",
        aliases: &["sound", "music"],
        action: SlashAction::Media(BlockKind::Audio),
    },
    SlashCommand {
        name: "Video",
        aliases: &["movie", "film"],
        action: SlashAction::Media(BlockKind::Video),
    },
    SlashCommand {
        name: "File",
        aliases: &["attachment", "upload"],
        action: SlashAction::Media(BlockKind::File),
    },
    SlashCommand {
        name: "Database",
        aliases: &["db", "database page", "new database"],
        action: SlashAction::Database,
    },
    SlashCommand {
        name: "Database · Inline",
        aliases: &["inline database", "database view", "linked database", "board", "calendar"],
        action: SlashAction::DatabaseInline,
    },
    SlashCommand {
        name: "Save as template",
        aliases: &["template", "page template"],
        action: SlashAction::Template,
    },
    SlashCommand {
        name: "Columns · 2",
        aliases: &["columns", "columns 2", "layout", "side by side"],
        action: SlashAction::Columns(2),
    },
    SlashCommand {
        name: "Columns · 3",
        aliases: &["columns 3"],
        action: SlashAction::Columns(3),
    },
    SlashCommand {
        name: "Columns · 4",
        aliases: &["columns 4"],
        action: SlashAction::Columns(4),
    },
    SlashCommand {
        name: "Columns · 5",
        aliases: &["columns 5"],
        action: SlashAction::Columns(5),
    },
];

fn fuzzy_score(text: &str, query: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let text_chars: Vec<char> = text.to_lowercase().chars().collect();
    let query_chars: Vec<char> = query.to_lowercase().chars().collect();
    let mut positions = Vec::with_capacity(query_chars.len());
    let mut search_from = 0usize;
    for qc in &query_chars {
        let mut found = None;
        while search_from < text_chars.len() {
            let idx = search_from;
            search_from += 1;
            if text_chars[idx] == *qc {
                found = Some(idx);
                break;
            }
        }
        positions.push(found?);
    }
    let first = positions.first().copied().unwrap_or(0) as i32;
    let last = positions.last().copied().unwrap_or(0) as i32;
    let contiguous = positions.windows(2).all(|w| w[1] == w[0] + 1);
    let mut score = 1000
        - (last - first) * 2
        - first * 10
        - (text_chars.len() as i32 - query_chars.len() as i32);
    if contiguous {
        score += 50;
    }
    Some(score)
}

fn slash_filtered_commands(query: &str, in_column: bool) -> Vec<usize> {
    let mut scored: Vec<(i32, usize)> = SLASH_COMMANDS
        .iter()
        .enumerate()
        .filter(|(_, cmd)| !(in_column && matches!(cmd.action, SlashAction::Database)))
        .filter_map(|(i, cmd)| {
            let mut best: Option<i32> = None;
            for candidate in std::iter::once(cmd.name).chain(cmd.aliases.iter().copied()) {
                if let Some(score) = fuzzy_score(candidate, query) {
                    best = Some(best.map_or(score, |b| b.max(score)));
                }
            }
            best.map(|score| (score, i))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, i)| i).collect()
}

/// Refreshes a slash state's cached filter if its query changed
/// (called from the view builder and key handler; the fuzzy
/// filter itself allocates per candidate, so it must not run
/// per frame).
fn refresh_slash_filter(state: &mut SlashState, in_column: bool) {
    if state.filtered_query != state.query {
        state.filtered = slash_filtered_commands(&state.query, in_column);
        state.filtered_query = state.query.clone();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockMenuAction {
    /// "Turn into" parent row: opens the kind submenu.
    TurnIntoParent,
    /// Format submenus (alignment / text color / highlight / font).
    AlignParent,
    TextColorParent,
    HighlightParent,
    FontParent,
    /// Column submenu (move/add/remove columns, ungroup).
    ColumnParent,
    Duplicate,
    Delete,
    MoveUp,
    MoveDown,
    CopyMarkdown,
    SelectBlock,
    ToggleDone,
    ToggleCollapse,
    /// Math/Diagram blocks: switch between source and preview.
    ToggleSourcePreview,
}

#[derive(Debug, Clone)]
struct BlockMenuItem {
    label: String,
    shortcut: Option<&'static str>,
    action: BlockMenuAction,
    danger: bool,
    disabled: bool,
    separator_before: bool,
}

/// One row of a block-menu submenu (dynamic per submenu kind).
#[derive(Debug, Clone)]
struct SubmenuItem {
    label: String,
    checked: bool,
    action: SubmenuAction,
}

#[derive(Debug, Clone)]
enum SubmenuAction {
    TurnInto(BlockKind),
    Align(editor_core::BlockAlign),
    TextColor(Option<editor_core::NamedColor>),
    Highlight(Option<editor_core::NamedColor>),
    Font(Option<String>),
    MoveToColumn(usize),
    SetColumnCount(usize),
    AddColumnLeft,
    AddColumnRight,
    RemoveColumn,
    UngroupColumns,
}

struct BlockMenuState {
    block_path: Cursor,
    items: Vec<BlockMenuItem>,
    selected: usize,
    alpha_spring: Spring,
    y_spring: Spring,
    sel_spring: Spring,
    sub_open: bool,
    /// Dynamic rows for the currently open submenu.
    sub_items: Vec<SubmenuItem>,
    sub_selected: usize,
    sub_alpha_spring: Spring,
    sub_sel_spring: Spring,
    /// Per-item mouse-hover springs (main items / submenu items).
    hover_anims: HashMap<usize, Spring>,
    sub_hover_anims: HashMap<usize, Spring>,
    closing: bool,
}

/// In-progress cover drag (pointer captured on the cover band;
/// pans the image within its range). Persisted on release.
struct CoverDrag {
    start_x: f32,
    start_y: f32,
    start_focal_x: f32,
    start_focal_y: f32,
}

/// Shared sampler body for field-caret glides: inactive fields
/// clear their glide; active fields sample the raw position.
fn sample_glide(glide: &mut CaretGlide, active: bool, pos: Option<(f32, f32, f32)>) {
    if !active {
        glide.clear();
        return;
    }
    if let Some((x, y, _)) = pos {
        glide.sample((x, y));
    }
}

/// Which modal text field an insert flash belongs to (keyed
/// diffing of live buffers in `update_field_flashes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FieldKind {
    Title,
    Meta,
    Rename,
    Table,
    Switcher,
    Emoji,
    Db,
}

/// What kind of edit a modal text field just made (drives undo
/// coalescing: consecutive inserts are one undo step).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FieldEditKind {
    Insert,
    Delete,
}

/// Increments a popup version counter and returns the new
/// value (free fn so callers holding a borrow of the popup
/// state can still bump the counter field disjointly).
fn next_version(counter: &mut u64) -> u64 {
    *counter += 1;
    *counter
}

/// Field-local undo/redo for modal text editors (page title,
/// inspector meta, sidebar rename, table/switcher/emoji/db
/// cells). Snapshots are `(buffer, caret, anchor)` taken
/// *before* each edit; the history lives
/// only for the editing session and never touches the document
/// undo stack.
#[derive(Debug, Clone, Default)]
struct FieldHistory {
    undo: Vec<(String, usize, Option<usize>)>,
    redo: Vec<(String, usize, Option<usize>)>,
    last: Option<FieldEditKind>,
}

impl FieldHistory {
    /// Captures the pre-edit state. Consecutive inserts coalesce
    /// (the snapshot from before the first keystroke is kept);
    /// any new edit clears the redo stack.
    fn record(&mut self, buffer: &str, caret: usize, anchor: Option<usize>, kind: FieldEditKind) {
        let coalesce = kind == FieldEditKind::Insert && self.last == Some(FieldEditKind::Insert);
        if !coalesce {
            self.undo.push((buffer.to_owned(), caret, anchor));
            if self.undo.len() > 100 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.last = Some(kind);
    }

    /// Ends insert coalescing (caret movement, selection
    /// changes): the next edit starts a fresh undo step.
    fn break_coalescing(&mut self) {
        self.last = None;
    }

    fn undo(&mut self, buffer: &mut String, caret: &mut usize, anchor: &mut Option<usize>) -> bool {
        let Some((text, pos, anch)) = self.undo.pop() else {
            return false;
        };
        self.redo
            .push((std::mem::replace(buffer, text), *caret, *anchor));
        *caret = pos;
        *anchor = anch;
        self.last = None;
        true
    }

    fn redo(&mut self, buffer: &mut String, caret: &mut usize, anchor: &mut Option<usize>) -> bool {
        let Some((text, pos, anch)) = self.redo.pop() else {
            return false;
        };
        self.undo
            .push((std::mem::replace(buffer, text), *caret, *anchor));
        *caret = pos;
        *anchor = anch;
        self.last = None;
        true
    }
}

/// Selection range for a caret+anchor pair (None when collapsed).
fn sel_range(caret: usize, anchor: Option<usize>) -> Option<(usize, usize)> {
    anchor.and_then(|a| (a != caret).then_some((a.min(caret), a.max(caret))))
}

/// Deletes the caret+anchor selection in place (caret lands at
/// its start, anchor cleared). Returns true if there was one.
#[cfg(test)]
fn take_caret_selection(
    buffer: &mut String,
    caret: &mut usize,
    anchor: &mut Option<usize>,
) -> bool {
    let Some((start, end)) = sel_range(*caret, *anchor) else {
        *anchor = None;
        return false;
    };
    buffer.replace_range(start..end, "");
    *caret = start;
    *anchor = None;
    true
}

/// Deletes an append-field selection range. Returns true if one
/// was active.
#[cfg(test)]
fn take_range_selection(buffer: &mut String, sel: &mut Option<(usize, usize)>) -> bool {
    let Some((start, end)) = sel.take() else {
        return false;
    };
    let end = end.min(buffer.len());
    let start = start.min(end);
    buffer.replace_range(start..end, "");
    true
}

/// Single-line paste form (newlines become spaces): modal
/// fields are one-line buffers.
fn single_line(text: &str) -> String {
    text.chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect()
}

/// Word-left target (document-editor semantics): skip non-word
/// chars, then the word run. The caret is floored to a grapheme
/// boundary first so the result is always a safe slice point.
fn word_left_offset(text: &str, caret: usize) -> usize {
    let mut offset = grapheme_floor(text, caret);
    while offset > 0 {
        let prev = prev_char_boundary(text, offset);
        if is_word_char(text[prev..].chars().next().unwrap_or(' ')) {
            break;
        }
        offset = prev;
    }
    while offset > 0 {
        let prev = prev_char_boundary(text, offset);
        if !is_word_char(text[prev..].chars().next().unwrap_or(' ')) {
            break;
        }
        offset = prev;
    }
    offset
}

/// Word-right target: skip non-word chars, then the word run.
fn word_right_offset(text: &str, caret: usize) -> usize {
    let mut offset = grapheme_floor(text, caret);
    while offset < text.len() {
        let next = next_char_boundary(text, offset);
        if is_word_char(text[offset..].chars().next().unwrap_or(' ')) {
            break;
        }
        offset = next;
    }
    while offset < text.len() {
        let next = next_char_boundary(text, offset);
        if !is_word_char(text[offset..].chars().next().unwrap_or(' ')) {
            break;
        }
        offset = next;
    }
    offset
}

/// Inline page-name editing state (header title).
#[derive(Debug, Clone)]
struct TitleEditState {
    buffer: String,
    caret: usize,
    anchor: Option<usize>,
    history: FieldHistory,
    vim: app_fields::FieldVim,
}

/// In-progress gutter drag (press captured on a block's gutter
/// icon; becomes a drag past a small movement threshold, else a
/// click that opens the context menu on release).
struct GutterDrag {
    block_path: Cursor,
    start_x: f32,
    grab_offset_x: f32,
    start_y: f32,
    dragging: bool,
    /// Mouse y minus the dragged block's screen top at drag start
    /// (float-follow anchor).
    grab_offset: f32,
}

/// In-progress rubber-band (marquee) block selection: pressed
/// on empty canvas outside the text tracks, dragged over
/// blocks. The selection is the live reading-order range from
/// the start block to the block nearest the pointer.
struct MarqueeDrag {
    start_x: f32,
    start_y: f32,
    /// Block nearest the press point (range start).
    start_path: Cursor,
    /// Caret a plain click (no drag) at the press point would
    /// place — released-click fallback preserves margin clicks.
    click_cursor: Cursor,
    /// Selection before the drag (additive union base, and
    /// what Esc restores).
    base_paths: Vec<Cursor>,
    /// Ctrl/Cmd held at press: union with `base_paths`.
    additive: bool,
    dragging: bool,
}

/// Drop target for a tree file drag: a folder row, or the
/// library root (empty panel area).
#[derive(Debug, Clone)]
enum TreeDropTarget {
    Folder(PathBuf),
    Root,
}

/// In-progress File Explorer row drag: press captured on a
/// .templ file row; becomes a drag past a small threshold
/// (GPU-captured row ghost follows the pointer), else a plain
/// click that activates the file on release.
struct TreeDrag {
    node_id: String,
    path: PathBuf,
    start_x: f32,
    start_y: f32,
    row_rect: (f32, f32, f32, f32),
    grab_offset_x: f32,
    grab_offset_y: f32,
    target: Option<TreeDropTarget>,
    hover_since: Option<(PathBuf, Instant)>,
    dragging: bool,
}

/// In-progress column separator resize drag.
struct ColumnResizeDrag {
    top: usize,
    boundary: usize,
    start_x: f32,
    start_weights: Vec<f32>,
}

/// A `[[…]]` page-link candidate (resolved page for insertion).
#[derive(Debug, Clone)]
struct WikiCandidate {
    file_path: String,
    page_id: String,
    title: String,
}

/// `[[` completion popup: tracks the typed query inside the
/// document text itself (the doc holds `[[query`, the popup mirrors
/// results) so Enter replaces the range with a real link span.
struct LinkPopupState {
    /// Block the `[[` started in (full path, columns-aware).
    block_path: Cursor,
    /// Byte offset of the first `[` in that block's plain text.
    query_start: usize,
    results: Vec<WikiCandidate>,
    selected: usize,
    start: usize,
    version: u64,
    alpha_spring: Spring,
    y_spring: Spring,
    sel_spring: Spring,
    hover_anims: HashMap<usize, Spring>,
    closing: bool,
}

/// Link hover preview card. Content is built once per href (page
/// load on hover is too slow per frame); x/y follow the link rect.
struct LinkPreviewState {
    href: String,
    x: f32,
    y: f32,
    lines: Vec<String>,
    database: Option<renderer::LinkPreviewDatabase>,
    broken: bool,
    version: u64,
    alpha_spring: Spring,
    y_spring: Spring,
    closing: bool,
}

/// Inline value editing in the Properties panel. `key` is the
/// property key ("" while adding a new one, when the buffer is
/// `key=value`); buffers are plain text (tags are comma-separated).
#[derive(Debug, Clone)]
struct MetaEditState {
    key: String,
    buffer: String,
    caret: usize,
    sel: Option<(usize, usize)>,
    history: FieldHistory,
    vim: app_fields::FieldVim,
    /// Editor spring (fade/slide in on open, out on commit — the
    /// row's edited value crossfades via the panel version bump).
    alpha_spring: Spring,
}

struct SlashState {
    query: String,
    /// Cached filtered command indices for `filtered_query`
    /// (refreshed on query change instead of recomputing the
    /// fuzzy filter every frame/keypress).
    filtered: Vec<usize>,
    filtered_query: String,
    selected: usize,
    start: usize,
    version: u64,
    alpha_spring: Spring,
    y_spring: Spring,
    sel_spring: Spring,
    /// Per-row mouse-hover springs (keyed by absolute row index).
    hover_anims: HashMap<usize, Spring>,
    closing: bool,
}

#[derive(Debug, Clone)]
enum PendingDelete {
    Node {
        node_id: String,
        title: String,
        message: String,
    },
    DatabaseBlock {
        db_page_id: Option<String>,
        block_path: Cursor,
        title: String,
        message: String,
    },
}

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    doc: Document,
    /// Split topology and snapshots for unfocused document panes.
    panes: app_panes::PaneSet,
    pane_prefix: bool,
    pane_divider_drag: Option<app_panes::DividerHit>,
    quit_requested: bool,
    close_warning: bool,
    delete_dialog: Option<PendingDelete>,
    /// Reusable Vim engine state for the main document editor.
    doc_vim: vim::VimEngine,
    /// Active Visual-mode anchor/active endpoints (mirrored into
    /// `doc`'s selection for rendering and copy).
    vim_visual: Option<app_vim::VimVisualState>,
    /// Last `f`/`t`/`F`/`T` search for `;`/`,`.
    vim_last_find: Option<(char, bool, bool)>,
    modifiers: ModifiersState,
    clipboard: Option<arboard::Clipboard>,
    /// Fallback when the OS clipboard is unavailable.
    internal_clipboard: String,
    /// Rich internal clipboard: whole blocks copied from a
    /// multi-block selection (or one block via Copy as
    /// Markdown). Paste inserts these verbatim (fresh ids);
    /// any plain-text copy invalidates it.
    block_clipboard: Option<Vec<editor_core::Block>>,
    /// Anchor block for Shift+click gutter range extension
    /// (last Ctrl-clicked block). Path-based; revalidated
    /// against the live document on use.
    block_select_anchor: Option<Cursor>,
    /// Block-local x to keep while moving up/down through visual lines.
    desired_column: Option<f32>,
    dragging: bool,
    dragging_blur: bool,
    cursor_pos: PhysicalPosition<f64>,
    last_click: Option<(Instant, PhysicalPosition<f64>, u32)>,
    storage: Option<Workspace>,
    page_id: Option<String>,
    /// Session-only open document buffers (one per .templ file).
    open_buffers: Vec<app_buffers::OpenBuffer>,
    /// Active entry in `open_buffers`; avoids filesystem checks per frame.
    active_buffer: Option<usize>,
    /// First visible tab in the bottom bufferline.
    buffer_start: usize,
    /// True while no document is open (home screen).
    home_open: bool,
    /// Recent/favorite documents shown on the home screen.
    home_favorites: Vec<app_home::HomeEntry>,
    home_recents: Vec<app_home::HomeEntry>,
    home_selected: usize,
    home_hover_anims: HashMap<HomeHit, Spring>,
    home_version: u64,
    page_title: String,
    page_revision: u64,
    saved_doc_revision: u64,
    event_proxy: Option<EventLoopProxy<AppUserEvent>>,
    /// File the storage watcher thread currently watches;
    /// respawned only when the open file changes (each switch
    /// otherwise leaks a parked watcher thread + inotify instance.
    watched_db_path: Option<PathBuf>,
    /// Storage watcher ownership: setting the stop flag and
    /// dropping the handle (detaching) lets the old watcher
    /// thread exit within ~50ms and drop its inotify watcher
    /// instead of leaking one parked thread + fd per file opened
    /// over the session.
    watcher_stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    watcher_thread: Option<std::thread::JoinHandle<()>>,
    /// DTO snapshot of what is currently in the database, for diffing.
    /// Last-saved DTOs keyed by block id, with the fingerprint of the
    /// block content/position at save time (incremental autosave).
    last_saved_blocks: SavedBlocks,
    last_saved_order: Vec<String>,
    /// Last external-revision check (throttles the per-frame SQL query).
    last_ext_check: Option<Instant>,
    /// Last library-tree rebuild (debounces watcher-triggered rebuilds).
    last_tree_rebuild: Option<Instant>,
    last_seen_doc_revision: u64,
    /// Caret rect last sent via `set_ime_cursor_area`. Sending it
    /// unconditionally every frame makes KWin reply with a
    /// text-input `done` event per call; winit surfaces that as an
    /// IME event, whose handler requests a redraw — a
    /// self-sustaining ~8000 fps spin at idle. Only send on change.
    last_ime_rect: Option<(f32, f32, f32)>,
    /// Instant of the last rendered frame; paces animation
    /// redraws (see `about_to_wait`).
    last_frame_instant: Option<Instant>,
    /// Last attempt to learn the display refresh rate (monitor
    /// modes arrive asynchronously after window creation).
    last_refresh_probe: Option<Instant>,
    save_deadline: Option<Instant>,
    videos: HashMap<String, VideoPlayer>,
    video_deadline: Option<Instant>,
    /// Most recently staged externally-opened attachment temp
    /// file (removed when the next one is staged, bounding
    /// temp accumulation to one file).
    last_external_temp: Option<PathBuf>,
    audio_handle: Option<rodio::MixerDeviceSink>,
    audio_player: Option<rodio::Player>,
    audio_playing: Option<String>,
    library_dir: Option<PathBuf>,
    index: Option<LibraryIndex>,
    tree_nodes: Vec<TreeNode>,
    tree_build_rx: Option<Receiver<(Vec<TreeNode>, Vec<TreeNode>)>>,
    expanded_nodes: HashSet<String>,
    selected_node: Option<String>,
    left_panel: PanelState,
    saved_panels: Option<(bool, bool)>,
    right_panel: PanelState,
    panel_focus: PanelFocus,
    sidebar_scroll: f32,
    right_scroll: f32,
    sidebar_version: u64,
    right_version: u64,
    settings_dirty: bool,
    dragging_divider: Option<PanelSide>,

    library_dirty: bool,
    sidebar_edit: Option<SidebarEditState>,
    switcher: Option<SwitcherState>,
    emoji_picker: Option<EmojiPickerState>,
    slash_menu: Option<SlashState>,
    link_popup: Option<LinkPopupState>,
    link_preview: Option<LinkPreviewState>,
    /// Bounded hover-preview content cache (href → lines/broken);
    /// broken results are never cached. Cleared on inspector refresh.
    preview_cache: HashMap<String, (Vec<String>, bool, Option<renderer::LinkPreviewDatabase>)>,
    /// Wiki title resolution cache (trimmed/lowercased title →
    /// candidate; None = known missing, so repeated hovers and
    /// broken-link checks don't rescan every page title).
    /// Cleared on inspector refresh.
    wiki_title_cache: HashMap<String, Option<WikiCandidate>>,
    /// Debounced cover-state persist (wheel zoom fires per tick).
    cover_persist_deadline: Option<Instant>,
    /// Heading paths cached by document revision (outline panel
    /// rebuilds per frame; the scan is O(blocks) without this).
    heading_cache: std::cell::RefCell<Option<(u64, std::rc::Rc<Vec<Cursor>>)>>,
    link_version_counter: u64,
    /// Blocks forced to source view (Math/Diagram rendered-preview
    /// toggle); the cursor block always shows source while editing.
    source_blocks: HashSet<String>,
    /// Standalone page properties of the current page (inspector).
    page_meta: std::collections::BTreeMap<String, serde_json::Value>,
    page_tags: Vec<String>,
    /// (favorite, archived) of the current page.
    page_flags: (bool, bool),
    /// Page cover (attachment id + focal point + zoom), stored in
    /// page meta; band height animates via `cover_anim`.
    cover_id: Option<String>,
    cover_trim: Option<[f32; 4]>,
    cover_focal_x: f32,
    cover_focal_y: f32,
    cover_zoom: f32,
    cover_anim: Spring,
    /// Hover-chrome fade for cover buttons/ghosts/hint.
    cover_hover_alpha: Spring,
    cover_drag: Option<CoverDrag>,
    /// Inline page-name editing in the header.
    title_edit: Option<TitleEditState>,
    /// Debounced title autosave (flushed from `sync_storage`
    /// beside the block/save + cover persists): the deadline
    /// pushed out on every observed buffer change.
    title_persist_deadline: Option<Instant>,
    /// Last title buffer the autosave loop observed; a change
    /// vs this (typing, paste, IME, field undo) re-arms the
    /// debounce without per-keypress hooks.
    title_last_seen: String,
    /// The DB title has moved ahead of the .templ filename:
    /// the file rename/reopen + index/tree sync runs once when
    /// title editing ends (`finish_title_file_sync`).
    title_file_dirty: bool,
    /// Title-edit caret glide (mirrors the document caret springs).
    title_glide: CaretGlide,
    /// Backlinks to the current page from the library index.
    page_backlinks: Vec<LinkRef>,
    /// Broken internal links in the current page (hrefs, for the
    /// renderer's red broken-link styling) — recomputed on save.
    broken_link_hrefs: HashSet<String>,
    /// Maps database id -> hosting page id, so database button
    /// blocks can render link hits to their database page.
    database_page_ids: HashMap<String, String>,
    /// Broken links library-wide (backlinks panel section).
    broken_links_all: Vec<LinkRef>,
    inspector_version: u64,
    meta_edit: Option<MetaEditState>,
    block_menu: Option<BlockMenuState>,
    gutter_drag: Option<GutterDrag>,
    /// Active rubber-band block-selection drag.
    marquee_drag: Option<MarqueeDrag>,
    /// Active tree file drag (press captured on a file row).
    tree_drag: Option<TreeDrag>,
    column_resize: Option<ColumnResizeDrag>,
    hover_gutter_block: Option<renderer::BlockPath>,
    /// Whether the pointer is currently over the window (cleared
    /// on leave/blur so no stale gutter icon lingers).
    pointer_inside: bool,
    /// Per-block gutter icon fade springs (hover in/out).
    gutter_hover_anims: std::collections::HashMap<renderer::BlockPath, Spring>,
    /// Live-reorder glide springs by block id (FLIP offsets).
    block_glides: std::collections::HashMap<String, Spring>,
    /// Spring tracking the dragged block's floating top edge.
    drag_float: Option<Spring>,
    drag_float_x: Option<Spring>,
    cursor_ew_resize: bool,
    slash_version_counter: u64,
    database: Option<DatabaseState>,
    /// Tracked vertical split pane used as the Notion-style side peek for
    /// a database row page: `(peek_pane_id, row_page_id)`.
    db_peek_pane: Option<(app_panes::PaneId, String)>,
    /// Inline properties metadata when the active page is a database row page.
    row_props: Option<RowPropsState>,
    table_focus: Option<(usize, usize, usize)>,
    table_edit: Option<TableEditState>,
    database_focused: bool,
    db_version_counter: u64,
    history_back: Vec<HistoryEntry>,
    history_forward: Vec<HistoryEntry>,
    pending_history_prev: Option<HistoryEntry>,
    suppress_history: bool,
    toolbar_version: u64,
    startup_size: (u32, u32),
    last_saved_size: (u32, u32),
    pending_window_size: Option<(u32, u32)>,
    size_save_deadline: Option<Instant>,
    /// User zoom (multiplied by the OS scale factor in the renderer).
    zoom: f32,
    /// Selected font families per category (persisted in settings).
    editor_font: String,
    ui_font: String,
    code_font: String,
    /// Editor body size in points (persisted; Word-style ladder).
    editor_font_size: f32,
    /// Open font dropdown in the settings page, if any.
    font_dropdown: Option<FontDropdownState>,
    /// Whether the settings popup (from the status-bar gear) is open.
    settings_open: bool,
    /// Trial 3D snow theme on/off (Settings row).
    snow_theme: bool,
    /// Debug block borders overlay on/off (Settings row, persisted).
    debug_borders: bool,
    ruled_lines: bool,
    line_numbers: bool,
    /// Active theme preset id (see renderer::themes registry);
    /// default "default-dark" / "default-light" per appearance mode.
    theme_preset: String,
    /// Appearance mode (Light/Dark/System) filtering presets
    /// by family; System follows the portal color-scheme.
    theme_mode: ThemeMode,
    /// Last resolved OS preference (portal watcher thread owns
    /// the shared atomic; `sync_storage` adopts changes).
    system_light: bool,
    system_scheme_shared: Arc<std::sync::atomic::AtomicBool>,
    /// App background spec (`none`/`gradient:N`/`wallpaper:/path`).
    background: String,
    background_version: u64,
    backdrop_blur: f32,
    settings_sel_spring: Option<Spring>,
    settings_alpha_spring: Option<Spring>,
    settings_y_spring: Option<Spring>,
    /// Per-row mouse-hover springs for the settings page rows.
    settings_hover_anims: HashMap<usize, Spring>,
    /// Toolbar button hover fades (two-way springs; buttons
    /// have no persistent active-selected background).
    toolbar_hover_anims: HashMap<renderer::ToolbarAction, Spring>,
    /// Status-bar gear hover fade (two-way spring).
    /// Document caret glide (drives the renderer's caret offset).
    doc_glide: CaretGlide,
    /// Caret glides for the remaining text inputs, sampled and
    /// stepped exactly like the document/title glides.
    meta_glide: CaretGlide,
    rename_glide: CaretGlide,
    switcher_glide: CaretGlide,
    emoji_glide: CaretGlide,
    db_glide: CaretGlide,
    /// Document selection-fade animation start + last seen range.
    sel_fade_start: Option<Instant>,
    prev_doc_sel: Option<(Cursor, Cursor)>,
    /// Smooth-scroll target, if a wheel/keyboard scroll is settling.
    scroll_spring: Option<Spring>,
    /// Trackpad flick velocity estimate (px/s, EMA) seeding the
    /// doc scroll spring's initial velocity for momentum.
    scroll_vel_ema: f32,
    last_scroll_queue_t: Option<Instant>,
    /// Last doc scroll input time (any wheel/trackpad queue):
    /// ~80ms of quiet past a bound starts the overscroll
    /// bounce immediately instead of waiting for settle.
    last_doc_scroll_input: Option<Instant>,
    last_left_scroll_input: Option<Instant>,
    last_right_scroll_input: Option<Instant>,
    /// Last cursor the animated caret-reveal check observed;
    /// a change triggers a reveal glide if the caret lands
    /// outside the comfortable viewport margins.
    last_caret_cursor: Option<Cursor>,
    /// Smooth panel (sidebar) scrolling springs.
    sidebar_scroll_spring: Option<Spring>,
    right_scroll_spring: Option<Spring>,
    /// Accordion animations for entering tree rows, keyed by node id.
    row_anims: HashMap<String, RowAnim>,
    /// Rows folding away after a collapse (kept ~180ms).
    departing_rows: Vec<DepartingRow>,
    /// Sliding selection-highlight springs per panel.
    left_sel_spring: Option<Spring>,
    right_sel_spring: Option<Spring>,
    /// Per-row hover-reveal springs per panel (two-way: spring to 1
    /// on hover, back to 0 on leave, velocity preserved).
    left_hover_anims: HashMap<String, Spring>,
    right_hover_anims: HashMap<String, Spring>,
    /// Per-node chevron flip animations (0 = right, 1 = down).
    chevron_anims: HashMap<String, Spring>,
    /// Page-crossfade start time.
    fade_anim: Option<Spring>,
    last_anim_instant: Option<Instant>,
    /// Panel slide animations: (start, from_width, to_width).
    left_panel_anim: Option<Spring>,
    right_panel_anim: Option<Spring>,
    /// Panel header switcher icon hover fades (two-way springs).
    panel_header_hover: HashMap<HeaderButtonId, Spring>,
    /// Panel-item switch crossfade+drift transitions.
    left_panel_transition: Option<PanelTransition>,
    right_panel_transition: Option<PanelTransition>,
    settings_selected: usize,
    /// IME composing text, mirrored into the renderer for display.
    ime_preedit: Option<String>,
    /// Scrollbar thumb grab offset (pointer y - thumb top), while dragging.
    dragging_scrollbar: Option<f32>,
    /// Caret affinity at wrap boundaries (see Renderer::set_caret_after).
    caret_after: bool,
    /// Saved (cursor, scroll) per (file, page) for view restoration.
    page_views: HashMap<(PathBuf, String), (Cursor, f32)>,
    /// Insertion order of `page_views` keys for bounded LRU
    /// eviction (the map itself is unbounded over a long
    /// session browsing a large library).
    page_view_order: std::collections::VecDeque<(PathBuf, String)>,
    /// Cached (revision, word count, char count) for the status bar.
    status_counts: Option<(u64, usize, usize, Instant)>,
}

/// Cheap content fingerprint of a block (kind/level/marks/text and
/// position), used to detect changed blocks at save time without
/// cloning the whole document into DTOs first.
fn block_fingerprint(block: &Block, pos: usize) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    pos.hash(&mut hasher);
    block.kind.hash(&mut hasher);
    block.level.hash(&mut hasher);
    block.checked.hash(&mut hasher);
    block.language.hash(&mut hasher);
    block.align.hash(&mut hasher);
    block.font.hash(&mut hasher);
    block.attachment_id.hash(&mut hasher);
    block.callout_kind.name().hash(&mut hasher);
    block.collapsed.hash(&mut hasher);
    for span in &block.content {
        span.hash(&mut hasher);
    }
    // Table grids live outside `content`: without these, cell
    // edits fingerprint as unchanged and the incremental autosave
    // would silently drop them.
    if let Some(table) = &block.table {
        for align in &table.align {
            align.name().hash(&mut hasher);
        }
        for row in &table.rows {
            row.len().hash(&mut hasher);
            for cell in row {
                for span in cell {
                    span.hash(&mut hasher);
                }
            }
        }
    }
    // Columns: weights + every child block recursively (the
    // incremental diff only fingerprints top-level blocks, but
    // column docs always full-save — the hash still needs to
    // distinguish nested edits for safety).
    for w in &block.column_weights {
        w.to_bits().hash(&mut hasher);
    }
    if let Some(cols) = &block.columns {
        cols.len().hash(&mut hasher);
        for (ci, doc) in cols.iter().enumerate() {
            ci.hash(&mut hasher);
            for (j, child) in doc.blocks().iter().enumerate() {
                block_fingerprint(child, j).hash(&mut hasher);
            }
        }
    }
    hasher.finish()
}

/// Always uses a single `workspace.db` inside the library directory
/// (all pages, databases, rows, and attachments live in one database;
/// no per-page `.templ` files are created or migrated).
fn initial_from_library(dir: &Path) -> Option<PathBuf> {
    Some(dir.join("workspace.db"))
}

enum StartupTarget {
    Library(PathBuf),
    Db(PathBuf),
    File(PathBuf),
}

fn startup_target_from_args() -> StartupTarget {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--workspace"
            && let Some(value) = args.next()
        {
            let path = PathBuf::from(&value);
            return if path.is_dir() || path.extension().is_none() {
                StartupTarget::Library(path)
            } else {
                StartupTarget::Db(resolve_workspace_db(&path))
            };
        }
        if let Some(value) = arg.strip_prefix("--workspace=") {
            let path = PathBuf::from(value);
            return if path.is_dir() || path.extension().is_none() {
                StartupTarget::Library(path)
            } else {
                StartupTarget::Db(resolve_workspace_db(&path))
            };
        }
        if !arg.starts_with('-') {
            return StartupTarget::File(PathBuf::from(arg));
        }
    }
    StartupTarget::Db(default_workspace_db_path())
}

/// Watches the portal color-scheme (`org.freedesktop.appearance`)
/// on a dedicated thread with its own Tokio runtime (ashpd/zbus
/// is Tokio-based): polls every 2s, publishes changes into the
/// shared atomic, and wakes the event loop so `sync_storage`
/// can swap the theme twin live in System mode.
fn spawn_system_scheme_watcher(
    proxy: EventLoopProxy<AppUserEvent>,
    shared: Arc<std::sync::atomic::AtomicBool>,
) {
    std::thread::spawn(move || {
        let rt = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                eprintln!("System theme watcher unavailable: {e}");
                return;
            }
        };
        rt.block_on(async move {
            use ashpd::desktop::settings::{ColorScheme, Settings};
            let settings = match Settings::new().await {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("System theme watcher: settings portal unavailable: {e}");
                    return;
                }
            };
            let mut logged_err = false;
            loop {
                match settings.color_scheme().await {
                    Ok(scheme) => {
                        let light = match scheme {
                            ColorScheme::PreferDark => Some(false),
                            ColorScheme::PreferLight => Some(true),
                            ColorScheme::NoPreference => None,
                        };
                        if let Some(light) = light {
                            let prev = shared.swap(light, std::sync::atomic::Ordering::Relaxed);
                            if prev != light {
                                let _ = proxy.send_event(AppUserEvent::ThemeChanged);
                            }
                        }
                        logged_err = false;
                    }
                    Err(e) => {
                        if !logged_err {
                            eprintln!("System theme watcher: {e}");
                            logged_err = true;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
    });
}

/// File-type presets for [`pick_file_dialog`] (portal filters).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickFilter {
    /// Image files (cover picker, wallpaper chooser).
    Images,
    /// templnote/Markdown documents (Ctrl+O open dialog).
    Documents,
}

/// Native file picker via the XDG Desktop Portal FileChooser
/// (`org.freedesktop.portal.FileChooser`): every modern Linux
/// desktop/compositor with a portal backend (KDE, GNOME,
/// Niri/wlr, …) serves the same dialog, unlike shelling out to
/// kdialog/zenity which may be absent or broken outside their
/// home environments. Blocks like the old dialog did; returns
/// `None` on cancel or when no portal backend answers.
fn pick_file_dialog(title: &str, filter: Option<PickFilter>) -> Option<PathBuf> {
    // ashpd/zbus (Tokio feature) needs a real Tokio runtime
    // context; a per-call current-thread runtime is plenty for
    // a single modal dialog.
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("File picker runtime unavailable: {e}");
            return None;
        }
    };
    rt.block_on(pick_file_dialog_portal(title, filter))
}

async fn pick_file_dialog_portal(title: &str, filter: Option<PickFilter>) -> Option<PathBuf> {
    use ashpd::desktop::file_chooser::{FileFilter, SelectedFiles};

    let mut request = SelectedFiles::open_file()
        .title(title)
        .modal(true)
        .multiple(false);
    match filter {
        Some(PickFilter::Images) => {
            request = request.filter(FileFilter::new("Images").mimetype("image/*"));
        }
        Some(PickFilter::Documents) => {
            request = request.filter(
                FileFilter::new("templnote documents")
                    .glob("*.templ")
                    .glob("*.md")
                    .glob("*.markdown")
                    .glob("*.txt"),
            );
        }
        None => {}
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_owned());
    let request = match request.current_folder(home) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("File picker: invalid current folder: {e}");
            return None;
        }
    };
    let sent = match request.send().await {
        Ok(r) => r,
        Err(e) => {
            eprintln!("File picker portal request failed (no portal backend?): {e}");
            return None;
        }
    };
    let files = match sent.response() {
        Ok(f) => f,
        Err(ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled)) => {
            return None;
        }
        Err(e) => {
            eprintln!("File picker portal failed: {e}");
            return None;
        }
    };
    files
        .uris()
        .first()
        .and_then(|uri| file_uri_to_path(uri.as_str()))
}

/// `file://` URI → path (percent-decoded; a non-empty host
/// segment, which portals don't emit, is dropped).
fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path_part: &str = if rest.starts_with('/') {
        // Empty host: rest already is "/abs/path".
        rest
    } else {
        // Host segment present: keep from the first slash on.
        &rest[rest.find('/')?..]
    };
    let bytes = path_part.as_bytes();
    let mut decoded: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| -> Option<u8> {
                match b {
                    b'0'..=b'9' => Some(b - b'0'),
                    b'a'..=b'f' => Some(b - b'a' + 10),
                    b'A'..=b'F' => Some(b - b'A' + 10),
                    _ => None,
                }
            };
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                decoded.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Some(PathBuf::from(std::ffi::OsString::from_vec(decoded)))
    }
    #[cfg(not(unix))]
    {
        String::from_utf8(decoded).ok().map(PathBuf::from)
    }
}

#[cfg(test)]
mod pick_file_dialog_tests {
    use super::file_uri_to_path;
    use std::path::PathBuf;

    #[test]
    fn file_uri_decodes_paths() {
        assert_eq!(
            file_uri_to_path("file:///home/nil/Pictures/cat.png"),
            Some(PathBuf::from("/home/nil/Pictures/cat.png"))
        );
        assert_eq!(
            file_uri_to_path("file:///home/nil/My%20Docs/a%20b.templ"),
            Some(PathBuf::from("/home/nil/My Docs/a b.templ"))
        );
        // UTF-8 percent-encoded (é = %C3%A9).
        assert_eq!(
            file_uri_to_path("file:///tmp/caf%C3%A9.png"),
            Some(PathBuf::from("/tmp/café.png"))
        );
        assert_eq!(file_uri_to_path("https://example.com/x.png"), None);
        assert_eq!(file_uri_to_path("file:relative"), None);
    }
}

struct VideoFrame {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

struct VideoPlayer {
    receiver: Receiver<VideoFrame>,
    frame: Option<Arc<VideoFrame>>,
    playing: bool,
    /// When playback was last paused (None while playing);
    /// paused players are evicted after a grace period so their
    /// decoder thread/process/temp file don't live for the
    /// whole page session.
    paused_since: Option<Instant>,
    temp_path: PathBuf,
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        // The staged decode source in the temp dir is ours alone;
        // remove it when the player is replaced/cleared instead of
        // leaking one file per played video.
        let _ = std::fs::remove_file(&self.temp_path);
    }
}

fn probe_video_dimensions(path: &Path) -> (u32, u32) {
    let fallback = (640, 360);
    // Bounded probe: protocol whitelist (local file only, no
    // network/pipe tricks from crafted containers), stdin closed,
    // and a hard timeout so a pathological file cannot hang the
    // UI thread inside ffprobe forever.
    let mut child = match Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return fallback,
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return fallback;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return fallback,
        }
    }
    let mut text = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_string(&mut text);
    }
    let text = text.as_str();
    let Some(first) = text.lines().next() else {
        return fallback;
    };
    let mut parts = first.split(',');
    let (Some(width), Some(height)) = (parts.next(), parts.next()) else {
        return fallback;
    };
    let (Ok(width), Ok(height)) = (width.trim().parse::<u32>(), height.trim().parse::<u32>())
    else {
        return fallback;
    };
    if width == 0 || height == 0 {
        return fallback;
    }
    // Cap both dimensions (in u64, so crafted metadata with
    // extreme aspect ratios cannot overflow): the decoder thread
    // allocates width*height*4 bytes per frame, so an uncapped
    // height from container metadata is a memory bomb.
    let (mut w, mut h) = (width as u64, height as u64);
    if w > 640 {
        h = h * 640 / w;
        w = 640;
    }
    if h > 720 {
        w = w * 720 / h.max(1);
        h = 720;
    }
    let w = (w.max(2) as u32) & !1;
    let h = (h.max(2) as u32) & !1;
    (w.max(2), h.max(2))
}

impl App {
    /// Advances all running animations by one frame (called at the top
    /// of every redraw): caret slide, smooth scroll, panel cleanup,
    /// and the page crossfade.
    pub(crate) fn update_animations(&mut self) {
        let now = Instant::now();
        let dt = self
            .last_anim_instant
            .map(|t| now.duration_since(t).as_secs_f32().min(0.05))
            .unwrap_or(0.016);
        self.last_anim_instant = Some(now);
        // Caret spring: step toward the target sampled after the last
        // render (see `sample_caret_after_render`); retargeting keeps
        // velocity, so continuous typing/backspacing glides smoothly.
        if self.doc_glide.active() {
            self.doc_glide.step(dt);
            let off = self.doc_glide.offset;
            if let Some(renderer) = &mut self.renderer {
                renderer.set_caret_offset(off);
            }
        }
        // Animated caret reveal: when the cursor moves (typing,
        // arrows, jumps, link navigation) and lands outside the
        // comfortable margins, glide the scroll spring to it
        // instead of snapping. Manual wheel scrolling doesn't
        // move the cursor, so it never fights the reveal.
        {
            let cursor_now = self.doc.cursor();
            if self.last_caret_cursor != Some(cursor_now) {
                let modal_open = self.title_edit.is_some()
                    || self.table_edit.is_some()
                    || self.meta_edit.is_some()
                    || self.sidebar_edit.is_some()
                    || self.database_focused
                    || self.settings_open
                    || self.switcher.is_some()
                    || self.block_menu.is_some()
                    || self.slash_menu.is_some()
                    || self.link_popup.is_some()
                    || self.emoji_picker.is_some()
                    || self.panel_focus != PanelFocus::Editor;
                if !modal_open {
                    let reveal_target = self.renderer.as_ref().and_then(|renderer| {
                        renderer.caret_screen_pos(cursor_now).map(|(_, cy, ch)| {
                            let margin = 40.0;
                            let top = renderer::TOOLBAR_H + margin;
                            let bottom = renderer.logical_height() - renderer::STATUS_H - margin;
                            let offset = renderer.scroll_offset();
                            if cy < top {
                                offset + (cy - top)
                            } else if cy + ch > bottom {
                                offset + (cy + ch - bottom)
                            } else {
                                offset
                            }
                        })
                    });
                    if let Some(target) = reveal_target {
                        self.scroll_to_animated(target);
                    }
                    // Only mark seen when the caret position was
                    // found (or a modal is open): a brand-new
                    // block isn't in last frame's layout yet, and
                    // retrying next frame is what makes the
                    // reveal fire for fresh blocks/lines.
                    if reveal_target.is_some() {
                        self.last_caret_cursor = Some(cursor_now);
                    }
                } else {
                    self.last_caret_cursor = Some(cursor_now);
                }
            }
        }
        // Doc scroll spring: shared settle/bounce step (see
        // step_scroll_spring), with the ~80ms idle-bounce trigger.
        let doc_max = self.renderer.as_ref().map_or(0.0, |r| r.max_scroll());
        let doc_scale = self.renderer.as_ref().map_or(1.0, |r| r.scale());
        let idle_beyond_doc = self
            .last_doc_scroll_input
            .is_some_and(|t| t.elapsed() > Duration::from_millis(80))
            && self.scroll_spring.as_ref().is_some_and(|s| {
                s.value < 0.0 || s.value > doc_max || s.target < 0.0 || s.target > doc_max
            });
        let mut clear_scroll_spring = false;
        if let Some(spring) = &mut self.scroll_spring {
            let (off, clr) = step_scroll_spring(spring, dt, doc_max, doc_scale, idle_beyond_doc);
            if let Some(renderer) = &mut self.renderer {
                renderer.set_scroll(off);
            }
            clear_scroll_spring = clr;
        }
        if clear_scroll_spring {
            self.scroll_spring = None;
        }
        // Cover band growth + hover-chrome fade. Hover is sampled
        // from last frame's header rects (renderer hit fields).
        self.cover_anim.step(dt);
        {
            let (lx, ly) = self.logical_mouse_pos();
            let hover = self.cover_drag.is_some()
                || self.renderer.as_ref().is_some_and(|r| {
                    r.point_in_cover_band(lx, ly) || r.point_in_title_zone(lx, ly)
                });
            self.cover_hover_alpha
                .retarget(if hover { 1.0 } else { 0.0 });
        }
        self.cover_hover_alpha.step(dt);
        // Caret glides for the non-document inputs (offsets are
        // read by the view builders each frame).
        self.title_glide.step(dt);
        self.meta_glide.step(dt);
        self.rename_glide.step(dt);
        self.switcher_glide.step(dt);
        self.emoji_glide.step(dt);
        self.db_glide.step(dt);
        // Selection fade-in and per-field insert flashes are currently
        // disabled (stubs return 1.0 / None); avoid per-frame diffing
        // and 300ms idle redraw storms.
        let sel_alpha = self.selection_fade_alpha(now);
        if let Some(renderer) = &mut self.renderer {
            renderer.set_selection_alpha(sel_alpha);
        }
        for anim in [&mut self.left_panel_anim, &mut self.right_panel_anim] {
            if let Some(spring) = anim {
                spring.step(dt);
                if spring.settled(0.5) {
                    *anim = None;
                }
            }
        }
        if let Some(sw) = &mut self.switcher {
            sw.alpha_spring.step(dt);
            sw.y_spring.step(dt);
            sw.sel_spring.step(dt);
            app_views::step_hover_anims(&mut sw.hover_anims, dt);
        }
        if self.switcher.as_ref().is_some_and(|sw| {
            sw.closing && sw.alpha_spring.settled(0.001) && sw.y_spring.settled(0.05)
        }) {
            self.switcher = None;
        }
        if let Some(state) = &mut self.slash_menu {
            state.alpha_spring.step(dt);
            state.y_spring.step(dt);
            state.sel_spring.step(dt);
            app_views::step_hover_anims(&mut state.hover_anims, dt);
        }
        if self.slash_menu.as_ref().is_some_and(|state| {
            state.closing && state.alpha_spring.settled(0.001) && state.y_spring.settled(0.05)
        }) {
            self.slash_menu = None;
        }
        // Link completion popup + hover preview: same two-way
        // spring lifecycle (fade/rise in on open, fade/sink back
        // out on close, dropped only once settled).
        if let Some(state) = &mut self.link_popup {
            state.alpha_spring.step(dt);
            state.y_spring.step(dt);
            state.sel_spring.step(dt);
            app_views::step_hover_anims(&mut state.hover_anims, dt);
        }
        if self.link_popup.as_ref().is_some_and(|state| {
            state.closing && state.alpha_spring.settled(0.001) && state.y_spring.settled(0.05)
        }) {
            self.link_popup = None;
        }
        if let Some(state) = &mut self.link_preview {
            state.alpha_spring.step(dt);
            state.y_spring.step(dt);
        }
        if self.link_preview.as_ref().is_some_and(|state| {
            state.closing && state.alpha_spring.settled(0.001) && state.y_spring.settled(0.05)
        }) {
            self.link_preview = None;
        }
        if let Some(edit) = &mut self.meta_edit {
            edit.alpha_spring.step(dt);
        }
        // Meta edit finished fading out (commit or cancel).
        if self
            .meta_edit
            .as_ref()
            .is_some_and(|edit| edit.alpha_spring.target == 0.0 && edit.alpha_spring.settled(0.001))
        {
            self.meta_edit = None;
        }
        if let Some(picker) = &mut self.emoji_picker {
            picker.alpha_spring.step(dt);
            picker.y_spring.step(dt);
            picker.sel_spring.step(dt);
            app_views::step_hover_anims(&mut picker.hover_anims, dt);
        }
        if self.emoji_picker.as_ref().is_some_and(|picker| {
            picker.closing && picker.alpha_spring.settled(0.001) && picker.y_spring.settled(0.05)
        }) {
            self.emoji_picker = None;
        }
        if let Some(dd) = &mut self.font_dropdown {
            dd.alpha_spring.step(dt);
            dd.sel_spring.step(dt);
            app_views::step_hover_anims(&mut dd.hover_anims, dt);
        }
        if self
            .font_dropdown
            .as_ref()
            .is_some_and(|dd| dd.closing && dd.alpha_spring.settled(0.001))
        {
            self.font_dropdown = None;
        }
        if let Some(mb) = &mut self.block_menu {
            mb.alpha_spring.step(dt);
            mb.y_spring.step(dt);
            mb.sel_spring.step(dt);
            mb.sub_alpha_spring.step(dt);
            mb.sub_sel_spring.step(dt);
            app_views::step_hover_anims(&mut mb.hover_anims, dt);
            app_views::step_hover_anims(&mut mb.sub_hover_anims, dt);
        }
        if self.block_menu.as_ref().is_some_and(|mb| {
            mb.closing && mb.alpha_spring.settled(0.001) && mb.y_spring.settled(0.05)
        }) {
            self.block_menu = None;
        }
        for spring in self.gutter_hover_anims.values_mut() {
            spring.step(dt);
        }
        self.gutter_hover_anims
            .retain(|_, sp| sp.target > 0.5 || !sp.settled(0.001));
        self.block_glides.retain(|_, sp| {
            sp.step(dt);
            !sp.settled(0.5)
        });
        if let Some(f) = &mut self.drag_float {
            f.step(dt);
        }
        if let Some(f) = &mut self.drag_float_x {
            f.step(dt);
        }
        if let Some(spring) = &mut self.settings_sel_spring {
            spring.step(dt);
        }
        app_views::step_hover_anims(&mut self.settings_hover_anims, dt);
        if let Some(db) = &mut self.database {
            db.sel_col_spring.step(dt);
            db.sel_row_spring.step(dt);
            db.editor_spring.step(dt);
            app_views::step_hover_anims(&mut db.hover_anims, dt);
            if let Some(pop) = &mut db.popover {
                pop.spring.step(dt);
            }
            if db
                .popover
                .as_ref()
                .is_some_and(|p| p.spring.target <= 0.001 && p.spring.settled(0.01))
            {
                db.popover = None;
            }
        }
        // Panel springs: same rubber-band + pixel-snap settle
        // as the doc spring (overscroll shows while in flight).
        let scale = self.renderer.as_ref().map_or(1.0, |r| r.scale());
        let left_max = self.panel_max_scroll(PanelSide::Left);
        let right_max = self.panel_max_scroll(PanelSide::Right);
        let mut clear_left_spring = false;
        if let Some(spring) = &mut self.sidebar_scroll_spring {
            let idle_beyond = self
                .last_left_scroll_input
                .is_some_and(|t| t.elapsed() > Duration::from_millis(80))
                && (spring.value < 0.0
                    || spring.value > left_max
                    || spring.target < 0.0
                    || spring.target > left_max);
            let (off, clr) = step_scroll_spring(spring, dt, left_max, scale, idle_beyond);
            self.sidebar_scroll = off;
            clear_left_spring = clr;
        }
        if clear_left_spring {
            self.sidebar_scroll_spring = None;
        }
        let mut clear_right_spring = false;
        if let Some(spring) = &mut self.right_scroll_spring {
            let idle_beyond = self
                .last_right_scroll_input
                .is_some_and(|t| t.elapsed() > Duration::from_millis(80))
                && (spring.value < 0.0
                    || spring.value > right_max
                    || spring.target < 0.0
                    || spring.target > right_max);
            let (off, clr) = step_scroll_spring(spring, dt, right_max, scale, idle_beyond);
            self.right_scroll = off;
            clear_right_spring = clr;
        }
        if clear_right_spring {
            self.right_scroll_spring = None;
        }
        // Tree-drag panel autoscroll: DIRECT clamped offset at a
        // steady proximity-scaled rate — no spring, no rubber
        // overscroll while drag & dropping (the per-event spring
        // queueing raced ahead and bounced at the ends).
        if self.tree_drag.as_ref().is_some_and(|d| d.dragging) && self.pointer_inside {
            let (lx, ly) = self.logical_mouse_pos();
            let panel_w = self.effective_panel_width(PanelSide::Left);
            if lx < panel_w {
                let view_top =
                    renderer::TOOLBAR_H + renderer::PANEL_HEADER_H + renderer::PANEL_ACTION_ROW_H;
                let view_bottom = self.logical_window_height() - renderer::STATUS_H;
                let max = self.panel_max_scroll(PanelSide::Left);
                if ly < view_top + 36.0 {
                    let prox = ((view_top + 36.0 - ly) / 36.0).clamp(0.0, 1.0);
                    let speed = 160.0 + 520.0 * prox;
                    self.sidebar_scroll = (self.sidebar_scroll - speed * dt).clamp(0.0, max);
                    self.sidebar_scroll_spring = None;
                } else if ly > view_bottom - 36.0 {
                    let prox = ((ly - (view_bottom - 36.0)) / 36.0).clamp(0.0, 1.0);
                    let speed = 160.0 + 520.0 * prox;
                    self.sidebar_scroll = (self.sidebar_scroll + speed * dt).clamp(0.0, max);
                    self.sidebar_scroll_spring = None;
                }
            }
        }
        // Scrollbar fade/widen drive: hot while dragging or
        // hovered (pointer over the retained hit rect).
        let scrollbar_hot = self.dragging_scrollbar.is_some()
            || (self.pointer_inside
                && self.renderer.as_ref().is_some_and(|r| {
                    let (lx, ly) = self.logical_mouse_pos();
                    r.scrollbar_at_point(lx, ly).is_some()
                }));
        if let Some(renderer) = &mut self.renderer {
            renderer.set_scrollbar_hot(scrollbar_hot);
            renderer.step_scrollbar(dt);
        }
        // Panel header icon hover fades (two-way springs).
        {
            let (lx, ly) = self.logical_mouse_pos();
            let hovered_header = if self.pointer_inside {
                self.renderer
                    .as_ref()
                    .and_then(|r| r.panel_header_at_point(lx, ly))
                    .map(|(_, item)| item)
            } else {
                None
            };
            for (item, spring) in &mut self.panel_header_hover {
                spring.retarget(if Some(*item) == hovered_header {
                    1.0
                } else {
                    0.0
                });
            }
            if let Some(item) = hovered_header {
                self.panel_header_hover
                    .entry(item)
                    .or_insert_with(Spring::hover)
                    .retarget(1.0);
            }
            app_views::step_hover_anims(&mut self.panel_header_hover, dt);
        }
        // Panel-item switch transitions (crossfade+drift).
        for tr in [
            &mut self.left_panel_transition,
            &mut self.right_panel_transition,
        ]
        .into_iter()
        .flatten()
        {
            tr.spring.step(dt);
        }
        if self
            .left_panel_transition
            .as_ref()
            .is_some_and(|tr| tr.spring.settled(0.01))
        {
            self.left_panel_transition = None;
        }
        if self
            .right_panel_transition
            .as_ref()
            .is_some_and(|tr| tr.spring.settled(0.01))
        {
            self.right_panel_transition = None;
        }
        // Toolbar/gear hover fades: retarget toward the hovered
        // button each frame (springs fade both in and out), then
        // step; settled fade-outs are dropped by step_hover_anims.
        {
            let (lx, ly) = self.logical_mouse_pos();
            let toolbar_hovered = if self.pointer_inside {
                self.renderer
                    .as_ref()
                    .and_then(|r| r.toolbar_at_point(lx, ly))
            } else {
                None
            };
            for (action, spring) in &mut self.toolbar_hover_anims {
                spring.retarget(if Some(*action) == toolbar_hovered {
                    1.0
                } else {
                    0.0
                });
            }
            if let Some(action) = toolbar_hovered {
                self.toolbar_hover_anims
                    .entry(action)
                    .or_insert_with(Spring::hover)
                    .retarget(1.0);
            }
            app_views::step_hover_anims(&mut self.toolbar_hover_anims, dt);
            if self.home_open {
                let home_hovered = if self.pointer_inside {
                    self.renderer.as_ref().and_then(|r| r.home_at_point(lx, ly))
                } else {
                    None
                };
                for (hit, spring) in &mut self.home_hover_anims {
                    spring.retarget(if Some(*hit) == home_hovered { 1.0 } else { 0.0 });
                }
                if let Some(hit) = home_hovered {
                    self.home_hover_anims
                        .entry(hit)
                        .or_insert_with(Spring::hover)
                        .retarget(1.0);
                }
                app_views::step_hover_anims(&mut self.home_hover_anims, dt);
            }
        }
        if let Some(spring) = &mut self.settings_alpha_spring {
            spring.step(dt);
        }
        if let Some(spring) = &mut self.settings_y_spring {
            spring.step(dt);
        }
        // Settings fully closed: drop the springs so the page goes away.
        if !self.settings_open
            && self
                .settings_alpha_spring
                .as_ref()
                .is_some_and(|spring| spring.target == 0.0 && spring.settled(0.001))
        {
            self.settings_alpha_spring = None;
            self.settings_y_spring = None;
        }
        self.row_anims.retain(|_, anim| {
            if Instant::now() >= anim.at {
                anim.alpha.step(dt);
                anim.y.step(dt);
            }
            !(anim.alpha.settled(0.001) && anim.y.settled(0.5))
        });
        self.departing_rows.retain_mut(|dep| {
            dep.alpha.step(dt);
            dep.y.step(dt);
            !(dep.alpha.settled(0.001) && dep.y.settled(0.5))
        });
        if let Some(spring) = &mut self.left_sel_spring {
            spring.step(dt);
        }
        if let Some(spring) = &mut self.right_sel_spring {
            spring.step(dt);
        }
        for anims in [&mut self.left_hover_anims, &mut self.right_hover_anims] {
            for spring in anims.values_mut() {
                spring.step(dt);
            }
            anims.retain(|_, spring| spring.target > 0.5 || !spring.settled(0.001));
        }
        self.chevron_anims.retain(|_, spring| {
            spring.step(dt);
            !spring.settled(0.05)
        });
        if let Some(spring) = &mut self.fade_anim {
            spring.step(dt);
            if let Some(renderer) = &self.renderer {
                renderer.set_scene_blend(spring.value.clamp(0.0, 1.0));
            }
            if spring.settled(0.005) {
                self.fade_anim = None;
                if let Some(renderer) = &self.renderer {
                    renderer.set_scene_blend(1.0);
                }
            }
        }
    }

    /// Samples the caret's true screen position after a render (the
    /// layout is fresh, so the offset is always valid — sampling
    /// pre-render from the previous frame's layout could read past
    /// the old buffer's end after an edit and fall back to (0,0)).
    /// Starts/retargets the caret spring when the caret has moved.
    pub(crate) fn sample_caret_after_render(&mut self) {
        let Some((px, py, _ph)) = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.caret_screen_pos(self.doc.cursor()))
        else {
            return;
        };
        self.doc_glide.sample((px, py));
    }

    /// Same glide sampling for the header title-edit caret.
    pub(crate) fn sample_title_caret_after_render(&mut self) {
        let pos = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.title_caret_screen_pos());
        sample_glide(&mut self.title_glide, self.title_edit.is_some(), pos);
    }

    /// Same glide sampling for the inspector meta editor caret.
    pub(crate) fn sample_meta_caret_after_render(&mut self) {
        let pos = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.meta_caret_screen_pos());
        sample_glide(&mut self.meta_glide, self.meta_edit.is_some(), pos);
    }

    /// Same glide sampling for the sidebar rename caret.
    pub(crate) fn sample_rename_caret_after_render(&mut self) {
        let pos = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.rename_caret_screen_pos());
        sample_glide(&mut self.rename_glide, self.sidebar_edit.is_some(), pos);
    }

    /// Same glide sampling for the quick-switcher query caret.
    pub(crate) fn sample_switcher_caret_after_render(&mut self) {
        let pos = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.switcher_caret_screen_pos());
        sample_glide(&mut self.switcher_glide, self.switcher.is_some(), pos);
    }

    /// Same glide sampling for the emoji-picker query caret.
    pub(crate) fn sample_emoji_caret_after_render(&mut self) {
        let pos = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.emoji_caret_screen_pos());
        sample_glide(&mut self.emoji_glide, self.emoji_picker.is_some(), pos);
    }

    /// Same glide sampling for the database cell-editor caret.
    pub(crate) fn sample_db_caret_after_render(&mut self) {
        let active = self
            .database
            .as_ref()
            .is_some_and(|db| db.editing.is_some());
        let pos = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.db_caret_screen_pos());
        sample_glide(&mut self.db_glide, active, pos);
    }

    /// Screen position of the currently-active field's caret
    /// (IME anchor; priority mirrors key routing: title, meta,
    /// switcher, emoji, rename, database cell, then document).
    fn active_caret_pos(&self, renderer: &Renderer) -> Option<(f32, f32, f32)> {
        if self.title_edit.is_some() {
            renderer.title_caret_screen_pos()
        } else if self.meta_edit.is_some() {
            renderer.meta_caret_screen_pos()
        } else if self.switcher.is_some() {
            renderer.switcher_caret_screen_pos()
        } else if self.emoji_picker.is_some() {
            renderer.emoji_caret_screen_pos()
        } else if self.sidebar_edit.is_some() {
            renderer.rename_caret_screen_pos()
        } else if self
            .database
            .as_ref()
            .is_some_and(|db| db.editing.is_some())
        {
            renderer.db_caret_screen_pos()
        } else {
            renderer.caret_screen_pos(self.doc.cursor())
        }
    }

    /// Selection highlight fade-in alpha (0.35 -> 1 over 180ms
    /// after a new selection appears; resets the fade on change).
    fn selection_fade_alpha(&mut self, now: Instant) -> f32 {
        let _ = now;
        1.0
    }

    /// Live insert-flash for a field: (byte range, alpha factor
    /// 1->0 over 300ms), mirroring the document insert flash.
    fn field_flash(&self, kind: FieldKind) -> Option<(usize, usize, f32)> {
        let _ = kind;
        None
    }

    fn clear_unfocused_selections(&mut self) {
        if self.panel_focus != PanelFocus::Editor && self.title_edit.is_some() {
            self.commit_title_edit();
        }
        if self.panel_focus != PanelFocus::Left
            && let Some(edit) = &mut self.sidebar_edit
        {
            edit.sel = None;
        }
        if self.panel_focus != PanelFocus::Right
            && let Some(edit) = &mut self.meta_edit
        {
            edit.sel = None;
        }
        let editor_focused = self.panel_focus == PanelFocus::Editor
            && !self.database_focused
            && !self.settings_open
            && self.title_edit.is_none()
            && self.switcher.is_none()
            && self.emoji_picker.is_none()
            && self.sidebar_edit.is_none()
            && self.meta_edit.is_none();
        if !editor_focused && (self.doc.selection_anchor().is_some() || self.vim_visual.is_some()) {
            self.clear_active_document_selection();
        }
    }

    pub(crate) fn clear_active_document_selection(&mut self) {
        self.doc.clear_selection();
        self.vim_visual = None;
        if matches!(
            self.doc_vim.mode(),
            vim::VimMode::Visual | vim::VimMode::VisualLine
        ) {
            self.doc_vim.set_mode(vim::VimMode::Normal);
        }
    }

    fn animations_active(&self) -> bool {
        if self.doc_glide.active()
            || self.title_glide.active()
            || self.meta_glide.active()
            || self.rename_glide.active()
            || self.switcher_glide.active()
            || self.emoji_glide.active()
            || self.db_glide.active()
            || self.sel_fade_start.is_some()
            || !self.cover_anim.settled(0.001)
            || !self.cover_hover_alpha.settled(0.001)
            || self.scroll_spring.is_some()
            || self
                .renderer
                .as_ref()
                .is_some_and(|r| r.scrollbar_animating())
            || !self.toolbar_hover_anims.is_empty()
            || !self.home_hover_anims.is_empty()
            || !self.panel_header_hover.is_empty()
            || self.left_panel_transition.is_some()
            || self.right_panel_transition.is_some()
            || self.tree_drag.as_ref().is_some_and(|d| d.dragging)
            || !self.row_anims.is_empty()
            || !self.departing_rows.is_empty()
            || self
                .left_sel_spring
                .as_ref()
                .is_some_and(|spring| !spring.settled(0.5))
            || self
                .right_sel_spring
                .as_ref()
                .is_some_and(|spring| !spring.settled(0.5))
            || self.fade_anim.is_some()
            || self.left_panel_anim.is_some()
            || self.right_panel_anim.is_some()
            || self
                .renderer
                .as_ref()
                .is_some_and(|r| r.unsaved_dialog_animating() || r.delete_dialog_animating())
        {
            return true;
        }
        let popup_active = |a: &Spring, y: &Spring| !a.settled(0.001) || !y.settled(0.05);
        self.switcher
            .as_ref()
            .is_some_and(|sw| popup_active(&sw.alpha_spring, &sw.y_spring))
            || self
                .slash_menu
                .as_ref()
                .is_some_and(|state| popup_active(&state.alpha_spring, &state.y_spring))
            || self
                .link_popup
                .as_ref()
                .is_some_and(|state| popup_active(&state.alpha_spring, &state.y_spring))
            || self
                .link_preview
                .as_ref()
                .is_some_and(|state| popup_active(&state.alpha_spring, &state.y_spring))
            || self
                .meta_edit
                .as_ref()
                .is_some_and(|edit| !edit.alpha_spring.settled(0.001))
            || self
                .emoji_picker
                .as_ref()
                .is_some_and(|picker| popup_active(&picker.alpha_spring, &picker.y_spring))
            || self
                .font_dropdown
                .as_ref()
                .is_some_and(|dd| !dd.alpha_spring.settled(0.001))
            || self.left_hover_anims.values().any(|s| !s.settled(0.001))
            || self.right_hover_anims.values().any(|s| !s.settled(0.001))
            || self.chevron_anims.values().any(|s| !s.settled(0.05))
            || self
                .settings_alpha_spring
                .as_ref()
                .is_some_and(|s| !s.settled(0.001))
            || self
                .settings_y_spring
                .as_ref()
                .is_some_and(|s| !s.settled(0.05))
            || self
                .switcher
                .as_ref()
                .is_some_and(|sw| !sw.sel_spring.settled(0.05))
            || self
                .slash_menu
                .as_ref()
                .is_some_and(|state| !state.sel_spring.settled(0.05))
            || self
                .link_popup
                .as_ref()
                .is_some_and(|state| !state.sel_spring.settled(0.05))
            || self
                .emoji_picker
                .as_ref()
                .is_some_and(|picker| !picker.sel_spring.settled(0.05))
            || self
                .font_dropdown
                .as_ref()
                .is_some_and(|dd| !dd.sel_spring.settled(0.05))
            || self.block_menu.as_ref().is_some_and(|mb| {
                !mb.alpha_spring.settled(0.001)
                    || !mb.y_spring.settled(0.05)
                    || !mb.sel_spring.settled(0.05)
                    || !mb.sub_alpha_spring.settled(0.001)
                    || !mb.sub_sel_spring.settled(0.05)
            })
            || self.gutter_hover_anims.values().any(|s| !s.settled(0.001))
            || !self.block_glides.is_empty()
            || self.drag_float.is_some_and(|f| !f.settled(0.5))
            || self.drag_float_x.is_some_and(|f| !f.settled(0.5))
            // Held gutter drags keep frames flowing for edge
            // autoscroll — but only while the pointer is in an
            // edge zone AND scrolling that way can still move
            // (at the scroll limit the drag would otherwise spin
            // redraws at 60fps until release).
            || self.gutter_drag.as_ref().is_some_and(|d| {
                d.dragging
                    && self.pointer_inside
                    && self.renderer.as_ref().is_some_and(|r| {
                        let (_, ly) = self.logical_mouse_pos();
                        let top_edge = renderer::TOOLBAR_H + 8.0;
                        let bottom_edge = r.logical_height() - renderer::STATUS_H - 8.0;
                        (ly < top_edge + 40.0 && r.scroll_offset() > 0.0)
                            || (ly > bottom_edge - 40.0
                                && r.scroll_offset() < r.max_scroll())
                    })
            })
            || self
                .settings_sel_spring
                .as_ref()
                .is_some_and(|spring| !spring.settled(0.05))
            || self
                .switcher
                .as_ref()
                .is_some_and(|sw| sw.hover_anims.values().any(|s| !s.settled(0.001)))
            || self
                .slash_menu
                .as_ref()
                .is_some_and(|state| state.hover_anims.values().any(|s| !s.settled(0.001)))
            || self
                .link_popup
                .as_ref()
                .is_some_and(|state| state.hover_anims.values().any(|s| !s.settled(0.001)))
            || self
                .emoji_picker
                .as_ref()
                .is_some_and(|picker| picker.hover_anims.values().any(|s| !s.settled(0.001)))
            || self
                .font_dropdown
                .as_ref()
                .is_some_and(|dd| dd.hover_anims.values().any(|s| !s.settled(0.001)))
            || self.block_menu.as_ref().is_some_and(|mb| {
                mb.hover_anims.values().any(|s| !s.settled(0.001))
                    || mb.sub_hover_anims.values().any(|s| !s.settled(0.001))
            })
            || self
                .settings_hover_anims
                .values()
                .any(|s| !s.settled(0.001))
            || self.sidebar_scroll_spring.is_some()
            || self.right_scroll_spring.is_some()
            || self.database.as_ref().is_some_and(|db| {
                !db.sel_col_spring.settled(0.05)
                    || !db.sel_row_spring.settled(0.05)
                    || !db.editor_spring.settled(0.001)
                    || db.hover_anims.values().any(|s| !s.settled(0.001))
                    || db
                        .popover
                        .as_ref()
                        .is_some_and(|p| !p.spring.settled(0.005))
                    || db
                        .row_birth
                        .is_some_and(|(at, _)| at.elapsed() < Duration::from_millis(240))
                    || db
                        .col_birth
                        .is_some_and(|(at, _)| at.elapsed() < Duration::from_millis(240))
            })
            || self
                .renderer
                .as_ref()
                .is_some_and(|renderer| renderer.snow_active())
            || self
                .renderer
                .as_ref()
                .is_some_and(|renderer| renderer.backdrop_pending())
            || self
                .renderer
                .as_ref()
                .is_some_and(|renderer| renderer.backdrop_transitioning())
            || self
                .renderer
                .as_ref()
                .is_some_and(|renderer| renderer.insert_flash_active())
    }
}

impl ApplicationHandler<AppUserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let startup_size = self.startup_size;
        let make_window = || {
            let attrs = Window::default_attributes()
                .with_title("templnote")
                .with_decorations(false)
                .with_transparent(true)
                .with_inner_size(winit::dpi::LogicalSize::new(
                    startup_size.0 as f64,
                    startup_size.1 as f64,
                ))
                .with_min_inner_size(winit::dpi::LogicalSize::new(
                    MIN_WINDOW_WIDTH as f64,
                    MIN_WINDOW_HEIGHT as f64,
                ));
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

        let (window, mut renderer) = Renderer::new(
            &make_window,
            &|| event_loop.owned_display_handle(),
            self.event_proxy.clone(),
        );
        window.set_ime_allowed(true);
        renderer.set_zoom(self.zoom);
        renderer.set_fonts(&self.editor_font, &self.ui_font, &self.code_font);
        renderer.set_editor_font_size(self.editor_font_size);
        renderer.set_snow_theme(self.snow_theme);
        renderer.set_debug_borders(self.debug_borders);
        // Data-driven preset: palette always follows the preset;
        // backdrop follows it unless a wallpaper overrides.
        // The appearance mode wins over a mismatched saved
        // preset (explicit Light/Dark; System is seeded from
        // the preset itself until the watcher thread polls).
        self.theme_preset =
            renderer::themes::twin_id(&self.theme_preset.clone(), self.resolved_light());
        {
            let def = renderer::themes::find_preset(&self.theme_preset.clone());
            renderer.set_theme_palette(def.palette.clone());
            if self.background.starts_with("wallpaper:") {
                renderer.set_background(&self.background.clone());
            } else {
                self.background = "none".to_string();
                match &def.background {
                    renderer::themes::BgDef::Gradient {
                        stops,
                        band_color,
                        band_strength,
                        pattern,
                    } => renderer.set_backdrop_gradient(
                        renderer::themes::BgDef::expand_stops(stops),
                        *band_color,
                        *band_strength,
                        pattern.as_id(),
                    ),
                    renderer::themes::BgDef::Solid => renderer.set_background("none"),
                }
            }
        }
        renderer.set_backdrop_blur(self.backdrop_blur);

        // Open the workspace and load an existing page without ever
        // creating an Untitled one; when there is no document to
        // resume, show the home screen. A positional file argument
        // may be a .templ document (opened directly) or a .md/.txt
        // file (parsed and imported into a new .templ in the
        // templnote folder).
        let (workspace_path, library_dir) = match startup_target_from_args() {
            StartupTarget::Db(path) => {
                let dir = path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."));
                (Some(path), dir)
            }
            StartupTarget::Library(dir) => (initial_from_library(&dir), dir),
            StartupTarget::File(path) => {
                let is_templ = path.extension().is_some_and(|ext| ext == "templ");
                if is_templ {
                    let resolved = resolve_workspace_db(&path);
                    let dir = resolved
                        .parent()
                        .map(Path::to_path_buf)
                        .unwrap_or_else(|| PathBuf::from("."));
                    (Some(resolved), dir)
                } else {
                    let dest_dir = default_library_dir();
                    match import_markdown_file(&path, &dest_dir) {
                        Ok(templ_path) => {
                            eprintln!("Imported {} into {}", path.display(), templ_path.display());
                            (Some(templ_path), dest_dir)
                        }
                        Err(e) => {
                            eprintln!(
                                "Failed to import {}: {e} (opening default library)",
                                path.display()
                            );
                            (initial_from_library(&dest_dir), dest_dir)
                        }
                    }
                }
            }
        };
        self.library_dir = Some(library_dir.clone());
        self.index = LibraryIndex::open(&library_dir).ok();
        self.start_indexer(library_dir.clone());

        let mut loaded = false;
        if let Some(path) = &workspace_path {
            match Workspace::open(path) {
                Ok(storage) => {
                    if let Some(page_id) = app_home::preferred_existing_page(&storage) {
                        let title = match storage.load_document(&page_id) {
                            Ok(Some((_title, doc, revision))) => {
                                self.doc = doc;
                                self.doc_vim.reset_transient();
                                self.doc_vim.set_mode(vim::VimMode::Normal);
                                self.vim_visual = None;
                                self.page_revision = revision;
                                self.saved_doc_revision = self.doc.revision();
                                self.last_seen_doc_revision = self.doc.revision();
                                self.reset_saved_blocks();
                                Some(_title)
                            }
                            Ok(None) => {
                                eprintln!("Startup page vanished during load");
                                None
                            }
                            Err(e) => {
                                eprintln!("Failed to load startup page: {e}");
                                None
                            }
                        };
                        if let Some(title) = title {
                            self.page_id = Some(page_id);
                            self.home_open = false;
                            if let Some((left, right)) = self.saved_panels.take() {
                                self.left_panel.open = left;
                                self.right_panel.open = right;
                            }
                            self.page_title = title.clone();
                            self.storage = Some(storage);
                            self.track_active_buffer();
                            // Startup loads the page directly (no
                            // switch_to_page): populate inspector
                            // data (meta/tags/backlinks/broken links)
                            // here too.
                            self.refresh_inspector();
                            self.start_storage_watcher(path);
                            window.set_title(&format!("templnote — {title}"));
                            loaded = true;
                        }
                    }
                }
                Err(e) => {
                    eprintln!(
                        "Failed to open workspace at {}: {e} (showing home)",
                        path.display()
                    );
                }
            }
        }
        if !loaded {
            self.enter_home();
        } else {
            self.open_buffers.clear();
            self.active_buffer = None;
            self.enter_home();
        }

        window.request_redraw();

        self.rebuild_library_tree();
        self.refresh_database_state();

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.refresh_media_cache();
    }

    fn window_event(&mut self, _event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if self.close_warning {
            match &event {
                WindowEvent::MouseWheel { .. } => return,
                WindowEvent::KeyboardInput {
                    event:
                        KeyEvent {
                            logical_key: winit::keyboard::Key::Named(NamedKey::Escape),
                            state: ElementState::Pressed,
                            ..
                        },
                    ..
                } => {
                    self.close_warning = false;
                    self.quit_requested = false;
                    self.request_redraw();
                    return;
                }
                WindowEvent::KeyboardInput { .. } => return,
                _ => {}
            }
        }
        match event {
            WindowEvent::CloseRequested => {
                if self.has_unsaved_page_changes() {
                    self.close_warning = true;
                    if let Some(window) = &self.window {
                        window.set_title("templnote — unsaved changes; use :write before quitting");
                    }
                    self.request_redraw();
                } else {
                    self.flush_window_size();
                    _event_loop.exit();
                }
            }
            WindowEvent::Resized(new_size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(new_size.width, new_size.height);
                }
                // Persist the logical size (physical / effective scale).
                let scale = self.renderer.as_ref().map_or(1.0, |r| r.scale());
                let size = (
                    ((new_size.width as f32 / scale) as u32).max(MIN_WINDOW_WIDTH),
                    ((new_size.height as f32 / scale) as u32).max(MIN_WINDOW_HEIGHT),
                );
                if size != self.last_saved_size {
                    self.pending_window_size = Some(size);
                    self.size_save_deadline = Some(Instant::now() + SAVE_DEBOUNCE);
                }
                self.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let (Some(window), Some(renderer)) = (&self.window, &mut self.renderer) {
                    renderer.set_os_scale(scale_factor);
                    renderer.update_frame_interval(window);
                }
                self.request_redraw();
            }
            WindowEvent::Ime(ime) => {
                use winit::event::Ime;
                match ime {
                    Ime::Enabled => {}
                    Ime::Disabled => {
                        self.ime_preedit = None;
                        if let Some(renderer) = &mut self.renderer {
                            renderer.set_ime_preedit(None);
                        }
                    }
                    Ime::Preedit(text, _selection) => {
                        self.ime_preedit = if text.is_empty() { None } else { Some(text) };
                        if let Some(renderer) = &mut self.renderer {
                            renderer.set_ime_preedit(self.ime_preedit.clone());
                        }
                    }
                    Ime::Commit(text) => {
                        self.ime_preedit = None;
                        if let Some(renderer) = &mut self.renderer {
                            renderer.set_ime_preedit(None);
                        }
                        self.route_ime_commit(&text);
                    }
                }
                self.request_redraw();
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }
            WindowEvent::Focused(focused) => {
                if !focused {
                    // Avoid stuck modifiers if focus was lost mid-chord.
                    self.modifiers = ModifiersState::empty();
                    // Pointer may be over another window now: drop
                    // the gutter hover instead of leaving a stale
                    // icon on the last-hovered block.
                    self.pointer_inside = false;
                    self.update_gutter_hover();
                    self.request_redraw();
                } else {
                    // The pointer may still be over the window from
                    // before the blur (cursor_pos keeps its spot).
                    self.pointer_inside = self.cursor_pos.x >= 0.0;
                    self.update_gutter_hover();
                    self.request_redraw();
                }
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        logical_key,
                        physical_key,
                        state: ElementState::Pressed,
                        ..
                    },
                ..
            } => {
                // Ctrl+\ / Ctrl+Shift+\ toggle panels by *physical* key:
                // the logical character varies with layout and Shift
                // (`\` becomes `|`), which broke the logical match.
                let command = self.modifiers.control_key() || self.modifiers.super_key();
                if command && matches!(physical_key, PhysicalKey::Code(KeyCode::Backslash)) {
                    if self.modifiers.shift_key() {
                        self.toggle_panel(PanelSide::Right);
                    } else {
                        self.toggle_panel(PanelSide::Left);
                    }
                    self.request_redraw();
                } else {
                    self.handle_key(logical_key);
                    self.request_redraw();
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.pointer_inside = false;
                self.cursor_pos = winit::dpi::PhysicalPosition::new(-10000.0, -10000.0);
                self.update_gutter_hover();
                self.request_redraw();
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.pointer_inside = true;
                self.cursor_pos = position;
                let (lx, ly) = self.logical_mouse_pos();
                if let Some(grab) = self.dragging_scrollbar
                    && let Some(renderer) = &mut self.renderer
                {
                    self.scroll_spring = None;
                    renderer.scrollbar_drag_to(ly - grab);
                    self.request_redraw();
                    return;
                }
                if self.dragging_blur
                    && let Some(frac) = self
                        .renderer
                        .as_ref()
                        .and_then(|renderer| renderer.blur_slider_x_fraction(lx))
                {
                    self.apply_backdrop_blur(frac);
                    self.request_redraw();
                    return;
                }
                if self.pane_divider_drag.is_some() {
                    self.pane_divider_drag_to(lx, ly);
                    self.request_redraw();
                    return;
                }
                if let Some(side) = self.dragging_divider {
                    let window_width = self.logical_window_width();
                    let width = match side {
                        PanelSide::Left => lx,
                        PanelSide::Right => window_width - lx,
                    };
                    self.resize_panel_to(side, width);
                    self.request_redraw();
                    return;
                }
                if self.column_resize.is_some() {
                    self.handle_column_resize_motion(lx);
                    self.request_redraw();
                    return;
                }
                if self.gutter_drag.is_some() {
                    self.handle_gutter_motion(lx, ly);
                    self.request_redraw();
                    return;
                }
                if self.tree_drag.is_some() {
                    self.handle_tree_drag_motion(lx, ly);
                    self.request_redraw();
                    return;
                }
                if self.cover_drag.is_some() {
                    self.handle_cover_motion(lx, ly);
                    self.request_redraw();
                    return;
                }
                if self.marquee_drag.is_some() {
                    self.handle_marquee_motion(lx, ly);
                }
                if self.dragging
                    && let Some(cursor) = self
                        .renderer
                        .as_ref()
                        .and_then(|renderer| renderer.cursor_at_point(lx, ly))
                {
                    self.doc.place_cursor(cursor, true);
                    self.desired_column = None;
                    self.caret_after = false;
                    self.request_redraw();
                }
                // Gutter hover follows the mouse anywhere on a block.
                if self.update_gutter_hover() {
                    self.request_redraw();
                }
                // Separator hover: ew-resize cursor affordance.
                {
                    let over_sep = self.column_resize.is_some()
                        || self
                            .renderer
                            .as_ref()
                            .is_some_and(|r| r.separator_at_point(lx, ly).is_some());
                    if let Some(dir) = self.resize_direction_at(lx, ly) {
                        if let Some(window) = &self.window {
                            use winit::window::{CursorIcon, ResizeDirection};
                            let icon = match dir {
                                ResizeDirection::North => CursorIcon::NResize,
                                ResizeDirection::South => CursorIcon::SResize,
                                ResizeDirection::East => CursorIcon::EResize,
                                ResizeDirection::West => CursorIcon::WResize,
                                ResizeDirection::NorthEast => CursorIcon::NeResize,
                                ResizeDirection::NorthWest => CursorIcon::NwResize,
                                ResizeDirection::SouthEast => CursorIcon::SeResize,
                                ResizeDirection::SouthWest => CursorIcon::SwResize,
                            };
                            window.set_cursor(icon);
                        }
                        self.cursor_ew_resize = true;
                    } else if over_sep != self.cursor_ew_resize {
                        self.cursor_ew_resize = over_sep;
                        if let Some(window) = &self.window {
                            window.set_cursor(if over_sep {
                                winit::window::CursorIcon::EwResize
                            } else {
                                winit::window::CursorIcon::Default
                            });
                        }
                    }
                }
                // Bool/link hover preview card follows the pointer.
                if self.update_link_preview(lx, ly) {
                    self.request_redraw();
                }
                // Panel row hover (icon swap) needs a redraw on move;
                // so does popup hover (wash follows the mouse rows).
                // Cover/title-zone hover fades the header chrome in.
                if self.left_panel.open
                    || self.right_panel.open
                    || self.renderer.as_ref().is_some_and(|r| {
                        r.point_in_cover_band(lx, ly)
                            || r.point_in_title_zone(lx, ly)
                            || r.separator_at_point(lx, ly).is_some()
                    })
                    || self.switcher.is_some()
                    || self.slash_menu.is_some()
                    || self.link_popup.is_some()
                    || self.link_preview.is_some()
                    || self.emoji_picker.is_some()
                    || self.block_menu.is_some()
                    || self.font_dropdown.is_some()
                    || self.settings_open
                {
                    self.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Middle,
                ..
            } => {
                let (lx, ly) = self.logical_mouse_pos();
                if let Some(hit) = self
                    .renderer
                    .as_ref()
                    .and_then(|r| r.buffer_at_point(lx, ly))
                {
                    let idx = match hit {
                        crate::BufferHit::Select(i) | crate::BufferHit::Close(i) => Some(i),
                        _ => None,
                    };
                    if let Some(i) = idx {
                        self.close_buffer(i);
                    }
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                self.handle_mouse_press();
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                ..
            } => {
                self.handle_gutter_release();
                self.handle_tree_drag_release();
                self.handle_marquee_release();
                self.column_resize = None;
                if let Some(renderer) = &mut self.renderer {
                    renderer.set_resizing(false);
                    renderer.set_resize_at_limit(false);
                }
                if self.cursor_ew_resize {
                    self.cursor_ew_resize = false;
                    if let Some(window) = &self.window {
                        window.set_cursor(winit::window::CursorIcon::Default);
                    }
                }
                self.finish_cover_drag();
                self.dragging = false;
                self.dragging_blur = false;
                self.dragging_scrollbar = None;
                if self.dragging_divider.take().is_some() {
                    self.mark_settings_dirty();
                }
                if self.pane_divider_drag.take().is_some()
                    && let Some(window) = &self.window
                {
                    window.set_cursor(winit::window::CursorIcon::Default);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (lx, ly) = self.logical_mouse_pos();
                let left = if self.left_panel.open {
                    self.effective_panel_width(PanelSide::Left) + renderer::CARD_GAP
                } else {
                    renderer::CARD_GAP
                };
                let right = if self.right_panel.open {
                    self.effective_panel_width(PanelSide::Right) + renderer::CARD_GAP
                } else {
                    renderer::CARD_GAP
                };
                let work_w = (self.logical_window_width() - left - right).max(0.0);
                let work_h =
                    (self.logical_window_height() - renderer::TOOLBAR_H - renderer::STATUS_H)
                        .max(0.0);
                if self.switcher.is_none()
                    && self.emoji_picker.is_none()
                    && self.slash_menu.is_none()
                    && self.link_popup.is_none()
                {
                    if let Some(target) = self
                        .panes
                        .tree
                        .layout(left, renderer::TOOLBAR_H, work_w, work_h)
                        .into_iter()
                        .map(|r| {
                            let (ix, iy, iw, ih) = renderer::inset_floating_pane_rect(
                                r.x,
                                r.y,
                                r.width,
                                r.height,
                                left,
                                renderer::TOOLBAR_H,
                                work_w,
                                work_h,
                            );
                            (r.id, ix, iy, iw, ih)
                        })
                        .find(|(_, rx, ry, rw, rh)| {
                            lx >= *rx && lx <= *rx + *rw && ly >= *ry && ly <= *ry + *rh
                        })
                        .map(|(id, _, _, _, _)| id)
                        && target != self.panes.active
                    {
                        self.pane_focus(target);
                    }
                }
                if self
                    .emoji_picker
                    .as_ref()
                    .is_some_and(|picker| !picker.closing)
                {
                    let down = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y < 0.0,
                        MouseScrollDelta::PixelDelta(pos) => pos.y < 0.0,
                    };
                    if let Some(picker) = &mut self.emoji_picker {
                        let max_row = picker
                            .results
                            .len()
                            .div_ceil(EMOJI_COLS)
                            .saturating_sub(EMOJI_VISIBLE_ROWS);
                        if down {
                            picker.scroll_row = (picker.scroll_row + 1).min(max_row);
                        } else {
                            picker.scroll_row = picker.scroll_row.saturating_sub(1);
                        }
                        picker.version += 1;
                    }
                } else if self.modifiers.control_key() {
                    // Ctrl+wheel zooms (scroll up = zoom in).
                    let up = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y > 0.0,
                        MouseScrollDelta::PixelDelta(pos) => pos.y > 0.0,
                    };
                    let zoom = if up { self.zoom_up() } else { self.zoom_down() };
                    self.apply_zoom(zoom);
                } else if self.handle_cover_wheel(delta) {
                    // Wheel over the cover band zoomed the cover.
                } else if self.queue_panel_scroll_at_pointer(delta) {
                    // Wheel was over a side panel: panel scrolled.
                } else {
                    // Positive wheel values mean "scroll up"; smooth
                    // towards the queued target in update_animations.
                    match delta {
                        MouseScrollDelta::LineDelta(_, y) => self.queue_scroll(-y * 30.0, false),
                        MouseScrollDelta::PixelDelta(pos) => {
                            let scale = self
                                .renderer
                                .as_ref()
                                .map_or(1.0, |renderer| renderer.scale());
                            self.queue_scroll(-(pos.y as f32) / scale, true)
                        }
                    }
                }
                self.request_redraw();
            }
            WindowEvent::DroppedFile(path) => {
                self.handle_media_file(path);
            }
            WindowEvent::RedrawRequested => {
                self.last_frame_instant = Some(Instant::now());
                self.sync_storage(false);
                self.clear_unfocused_selections();
                self.sync_linked_panes();
                self.apply_decoded_cover_trims();
                self.poll_videos();
                if self.library_dirty
                    && self
                        .last_tree_rebuild
                        .is_none_or(|t| t.elapsed() >= Duration::from_millis(1000))
                {
                    self.library_dirty = false;
                    self.last_tree_rebuild = Some(Instant::now());
                    self.rebuild_library_tree();
                    if self.home_open {
                        self.refresh_home_entries();
                    }
                    // The indexer may have just finished: backlinks
                    // and broken-link state can change without a
                    // page switch or save.
                    self.refresh_inspector();
                }
                self.update_animations();
                self.update_gutter_hover();
                let sidebar = self.sidebar_view();
                let right_panel = self.right_panel_view();
                let toolbar = self.toolbar_view();
                let switcher = self.switcher_view();
                let slash = self.slash_view();
                let link_popup = self.link_popup_view();
                let link_preview = self.link_preview_view();
                let database = self.database_view();
                let status = self.status_view();
                let settings = self.settings_view();
                let emoji = self.emoji_view();
                let block_menu = self.block_menu_view();
                let table_focus = self.table_focus_view();
                let header = self.header_view();
                let home = self.home_view();
                let column_hover = if let Some(drag) = &self.column_resize {
                    Some((drag.top, drag.boundary))
                } else {
                    let (lx, ly) = self.logical_mouse_pos();
                    self.renderer
                        .as_ref()
                        .and_then(|r| r.separator_at_point(lx, ly))
                };
                let mut inactive_views: Vec<_> = self
                    .panes
                    .inactive
                    .iter()
                    .filter(|(id, _)| self.panes.tree.contains(**id))
                    .map(|(id, state)| renderer::PaneDocView {
                        id: id.0,
                        doc: &state.doc,
                        title: &state.title,
                        tags: &state.tags,
                        cover_id: state.cover_id.as_deref(),
                        cover_trim: state.cover_trim,
                        cover_focal_x: state.cover_focal_x,
                        cover_focal_y: state.cover_focal_y,
                        cover_zoom: state.cover_zoom,
                        cover_anim: state.cover_anim,
                        scroll: state.scroll,
                        caret_style: match state.vim.mode() {
                            vim::VimMode::Insert | vim::VimMode::Replace => CaretStyle::Line,
                            _ => CaretStyle::Block,
                        },
                        caret_after: state.caret_after,
                        source_blocks: &state.source_blocks,
                        database: self.inactive_db_view(state.page_id.as_deref()),
                        row_props: self.row_props_view_for_page(state.page_id.as_deref()),
                    })
                    .collect();
                inactive_views.sort_by_key(|pane| pane.id);
                let modal_mouse_pos = self.logical_mouse_pos();
                if let Some(renderer) = &mut self.renderer {
                    let left = if sidebar.open {
                        sidebar.width + renderer::CARD_GAP
                    } else {
                        renderer::CARD_GAP
                    };
                    let right = if right_panel.open {
                        right_panel.width + renderer::CARD_GAP
                    } else {
                        renderer::CARD_GAP
                    };
                    let work_w = (renderer.logical_width() - left - right).max(0.0);
                    let work_h =
                        (renderer.logical_height() - renderer::TOOLBAR_H - renderer::STATUS_H)
                            .max(0.0);
                    let panes = self
                        .panes
                        .tree
                        .layout(left, renderer::TOOLBAR_H, work_w, work_h)
                        .into_iter()
                        .map(|r| {
                            let (ix, iy, iw, ih) = renderer::inset_floating_pane_rect(
                                r.x,
                                r.y,
                                r.width,
                                r.height,
                                left,
                                renderer::TOOLBAR_H,
                                work_w,
                                work_h,
                            );
                            (r.id.0, ix, iy, iw, ih)
                        })
                        .collect();
                    renderer.set_pane_layout(self.panes.active.0, panes);
                    renderer.set_caret_after(self.caret_after);
                    renderer.set_doc_caret_style(match self.doc_vim.mode() {
                        vim::VimMode::Insert | vim::VimMode::Replace => CaretStyle::Line,
                        _ => CaretStyle::Block,
                    });
                    renderer.set_source_blocks(&self.source_blocks);
                    renderer.set_broken_hrefs(&self.broken_link_hrefs);
                    renderer.set_database_page_ids(&self.database_page_ids);
                    let delete_dialog_view = self.delete_dialog.as_ref().map(|d| match d {
                        PendingDelete::Node { title, message, .. }
                        | PendingDelete::DatabaseBlock { title, message, .. } => {
                            (title.clone(), message.clone())
                        }
                    });
                    renderer.set_delete_dialog(delete_dialog_view);
                    renderer.render(
                        &self.doc,
                        &inactive_views,
                        &sidebar,
                        &right_panel,
                        &toolbar,
                        switcher.as_ref(),
                        slash.as_ref(),
                        link_popup.as_ref(),
                        link_preview.as_ref(),
                        database.as_ref(),
                        settings.as_ref(),
                        home.as_ref(),
                        emoji.as_ref(),
                        block_menu.as_ref(),
                        &status,
                        table_focus.as_ref(),
                        header.as_ref(),
                        column_hover,
                        self.close_warning,
                        self.close_warning && !self.panes.inactive.is_empty(),
                        modal_mouse_pos,
                        self.ruled_lines,
                        self.line_numbers,
                    );
                }
                self.sample_caret_after_render();
                self.sample_title_caret_after_render();
                self.sample_meta_caret_after_render();
                self.sample_rename_caret_after_render();
                self.sample_switcher_caret_after_render();
                self.sample_emoji_caret_after_render();
                self.sample_db_caret_after_render();
                let active_caret_pos = self
                    .renderer
                    .as_ref()
                    .and_then(|renderer| self.active_caret_pos(renderer));
                if let (Some(window), Some(_renderer)) = (&self.window, &self.renderer)
                    && let Some((cx, cy, ch)) = active_caret_pos
                {
                    let rect = (cx, cy, ch);
                    if self.last_ime_rect != Some(rect) {
                        self.last_ime_rect = Some(rect);
                        window.set_ime_cursor_area(
                            winit::dpi::LogicalPosition::new(cx as f64, cy as f64),
                            winit::dpi::LogicalSize::new(2.0, ch as f64),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: AppUserEvent) {
        match event {
            AppUserEvent::StorageChanged => {
                // External/MCP edit: redraw, sync the open page and
                // rebuild the library view from the refreshed index.
                self.library_dirty = true;
            }
            AppUserEvent::TreeBuilt => {
                let result = self
                    .tree_build_rx
                    .as_ref()
                    .and_then(|receiver| receiver.try_recv().ok());
                if let Some((nodes, before)) = result {
                    self.tree_build_rx = None;
                    self.finish_tree_rebuild(nodes, &before);
                }
            }
            AppUserEvent::ThemeChanged => {}
            AppUserEvent::MediaDecoded => {}
        }
        self.request_redraw();
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.quit_requested {
            if self.has_unsaved_page_changes() {
                self.quit_requested = false;
                self.close_warning = true;
                if let Some(window) = &self.window {
                    window.set_title("templnote — unsaved changes; use :write before quitting");
                }
                self.request_redraw();
            } else {
                event_loop.exit();
            }
            return;
        }
        // Learn the display refresh rate once winit has the modes
        // (unavailable at right after window creation); retrying
        // stops as soon as the renderer knows it.
        if self
            .renderer
            .as_ref()
            .is_some_and(|r| !r.frame_interval_known())
            && self
                .last_refresh_probe
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(250))
        {
            self.last_refresh_probe = Some(Instant::now());
            if let (Some(window), Some(renderer)) = (&self.window, &mut self.renderer) {
                renderer.update_frame_interval(window);
            }
        }
        // Timers exist only for a pending debounced save and for video
        // frame pacing; otherwise sleep until the next OS event.
        let now = Instant::now();
        let mut wake: Option<Instant> = None;
        if let Some(deadline) = self.save_deadline {
            if deadline <= now {
                self.request_redraw();
            } else {
                wake = Some(deadline);
            }
        }
        if let Some(deadline) = self.cover_persist_deadline {
            if deadline <= now {
                self.request_redraw();
            } else {
                wake = Some(match wake {
                    Some(existing) => existing.min(deadline),
                    None => deadline,
                });
            }
        }
        if let Some(deadline) = self.size_save_deadline {
            if deadline <= now {
                self.flush_window_size();
            } else {
                wake = Some(match wake {
                    Some(existing) => existing.min(deadline),
                    None => deadline,
                });
            }
        }
        if self.library_dirty
            && let Some(t) = self.last_tree_rebuild
        {
            let deadline = t + Duration::from_millis(1000);
            if deadline <= now {
                self.request_redraw();
            } else {
                wake = Some(match wake {
                    Some(existing) => existing.min(deadline),
                    None => deadline,
                });
            }
        }
        // Paused video players are evicted by poll_videos after a
        // 10s grace period; wake up when the earliest expiry hits
        // (poll only runs on redraws).
        if let Some(deadline) = self
            .videos
            .values()
            .filter_map(|p| p.paused_since)
            .map(|t| t + Duration::from_secs(10))
            .min()
        {
            if deadline <= now {
                self.request_redraw();
            } else {
                wake = Some(match wake {
                    Some(existing) => existing.min(deadline),
                    None => deadline,
                });
            }
        }
        if self.videos.values().any(|player| player.playing) {
            let deadline = *self.video_deadline.get_or_insert(now);
            let effective = if deadline <= now {
                self.request_redraw();
                let next = Instant::now() + Duration::from_millis(33);
                self.video_deadline = Some(next);
                next
            } else {
                deadline
            };
            wake = Some(match wake {
                Some(existing) => existing.min(effective),
                None => effective,
            });
        }
        if self.animations_active() {
            // `request_redraw` wakes the loop immediately, preempting
            // `WaitUntil`, so requesting unconditionally here spins
            // at full speed. Request only once per 16ms frame budget;
            // before that, sleep until the budget elapses.
            let interval = self
                .renderer
                .as_ref()
                .map_or(Duration::from_millis(16), |r| r.frame_interval());
            let due = self
                .last_frame_instant
                .is_none_or(|t| now.duration_since(t) >= interval);
            if due {
                self.request_redraw();
            }
            let deadline = match self.last_frame_instant {
                Some(t) if !due => t + interval,
                _ => now + interval,
            };
            wake = Some(match wake {
                Some(existing) => existing.min(deadline),
                None => deadline,
            });
        }
        match wake {
            Some(deadline) => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    {
        let args: Vec<String> = std::env::args().collect();
        if let Some(pos) = args.iter().position(|arg| arg == "--templnote-probe-gpu") {
            let key = args.get(pos + 1).map(String::as_str).unwrap_or("{}");
            renderer::run_gpu_probe_child(key);
        }
    }
    // Wayland first: when a Wayland display is available (the common case,
    // even when XWayland also provides DISPLAY), force winit's Wayland
    // backend instead of letting it fall back to X11. On an X11-only
    // session nothing is forced and winit uses X11 as before.
    #[allow(unused_mut)]
    let mut builder = EventLoop::<AppUserEvent>::with_user_event();
    #[cfg(target_os = "linux")]
    {
        use winit::platform::wayland::EventLoopBuilderExtWayland;
        let wayland_available = ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"]
            .iter()
            .any(|key| std::env::var(key).is_ok_and(|value| !value.is_empty()));
        if wayland_available {
            builder.with_wayland();
        }
    }
    let event_loop = builder.build().unwrap();
    let mut persisted = load_settings();
    let initial_size = persisted.size;
    // Fixed panel sides: left is always File Explorer; right
    // cycles Outline/Properties/Backlinks. Migrate any legacy
    // assignment (an inspector item parked on the left moves
    // right if that slot is free, else Outline is the default).
    {
        let left_prev = persisted.left.item;
        let right_prev = persisted.right.item;
        persisted.left.item = Some(PanelItem::FileExplorer);
        persisted.right.item = match right_prev {
            Some(p @ (PanelItem::Outline | PanelItem::Properties | PanelItem::Backlinks)) => {
                Some(p)
            }
            _ => match left_prev {
                Some(p @ (PanelItem::Outline | PanelItem::Properties | PanelItem::Backlinks)) => {
                    Some(p)
                }
                _ => Some(PanelItem::Outline),
            },
        };
    }
    // System-mode seed: the saved preset's own family, until
    // the portal watcher reports the OS preference (first poll
    // lands within a frame or two and flips the twin if needed).
    let initial_system_light = renderer::themes::find_preset(&persisted.theme_preset)
        .palette
        .light;
    let mut app = App {
        window: None,
        renderer: None,
        doc: Document::new(),
        panes: app_panes::PaneSet::new(),
        pane_prefix: false,
        pane_divider_drag: None,
        quit_requested: false,
        close_warning: false,
        delete_dialog: None,
        doc_vim: vim::VimEngine::new(),
        vim_visual: None,
        vim_last_find: None,
        modifiers: ModifiersState::empty(),
        clipboard: arboard::Clipboard::new().ok(),
        internal_clipboard: String::new(),
        block_clipboard: None,
        block_select_anchor: None,
        desired_column: None,
        dragging: false,
        dragging_blur: false,
        cursor_pos: PhysicalPosition::new(0.0, 0.0),
        last_click: None,
        storage: None,
        page_id: None,
        open_buffers: Vec::new(),
        active_buffer: None,
        buffer_start: 0,
        page_title: String::new(),
        page_revision: 0,
        saved_doc_revision: 0,
        event_proxy: Some(event_loop.create_proxy()),
        watched_db_path: None,
        watcher_stop: None,
        watcher_thread: None,
        last_saved_blocks: HashMap::new(),
        last_saved_order: Vec::new(),
        last_ext_check: None,
        last_tree_rebuild: None,
        last_seen_doc_revision: 0,
        save_deadline: None,
        videos: HashMap::new(),
        video_deadline: None,
        last_external_temp: None,
        audio_handle: None,
        audio_player: None,
        audio_playing: None,
        library_dir: None,
        index: None,
        tree_nodes: Vec::new(),
        tree_build_rx: None,
        expanded_nodes: HashSet::new(),
        selected_node: None,
        left_panel: persisted.left,
        saved_panels: None,
        right_panel: persisted.right,
        panel_focus: PanelFocus::Editor,
        sidebar_scroll: 0.0,
        right_scroll: 0.0,
        sidebar_version: 0,
        right_version: 0,
        settings_dirty: false,
        dragging_divider: None,

        library_dirty: false,
        sidebar_edit: None,
        switcher: None,
        emoji_picker: None,
        slash_menu: None,
        link_popup: None,
        link_preview: None,
        preview_cache: HashMap::new(),
        wiki_title_cache: HashMap::new(),
        cover_persist_deadline: None,
        heading_cache: std::cell::RefCell::new(None),
        link_version_counter: 0,
        source_blocks: HashSet::new(),
        page_meta: std::collections::BTreeMap::new(),
        page_tags: Vec::new(),
        page_flags: (false, false),
        cover_id: None,
        cover_trim: None,
        cover_focal_x: 0.5,
        cover_focal_y: 0.5,
        cover_zoom: 1.0,
        cover_anim: Spring::sel(0.0),
        cover_hover_alpha: Spring::sel(0.0),
        cover_drag: None,
        title_edit: None,
        title_persist_deadline: None,
        title_last_seen: String::new(),
        title_file_dirty: false,
        title_glide: CaretGlide::default(),
        page_backlinks: Vec::new(),
        broken_link_hrefs: HashSet::new(),
        database_page_ids: HashMap::new(),
        broken_links_all: Vec::new(),
        inspector_version: 0,
        meta_edit: None,
        block_menu: None,
        gutter_drag: None,
        marquee_drag: None,
        tree_drag: None,
        column_resize: None,
        hover_gutter_block: None,
        pointer_inside: false,
        gutter_hover_anims: std::collections::HashMap::new(),
        block_glides: std::collections::HashMap::new(),
        drag_float: None,
        drag_float_x: None,
        cursor_ew_resize: false,
        slash_version_counter: 0,
        database: None,
        db_peek_pane: None,
        row_props: None,
        table_focus: None,
        table_edit: None,
        database_focused: false,
        db_version_counter: 0,
        history_back: Vec::new(),
        history_forward: Vec::new(),
        pending_history_prev: None,
        suppress_history: false,
        toolbar_version: 0,
        startup_size: initial_size,
        last_saved_size: initial_size,
        pending_window_size: None,
        size_save_deadline: None,
        zoom: persisted.zoom,
        editor_font: persisted.editor_font,
        ui_font: persisted.ui_font,
        code_font: persisted.code_font,
        editor_font_size: persisted.editor_font_size,
        font_dropdown: None,
        settings_open: false,
        snow_theme: persisted.snow_theme,
        debug_borders: persisted.debug_borders,
        ruled_lines: persisted.ruled_lines,
        line_numbers: persisted.line_numbers,
        theme_preset: persisted.theme_preset,
        theme_mode: persisted.theme_mode,
        system_light: initial_system_light,
        system_scheme_shared: Arc::new(std::sync::atomic::AtomicBool::new(initial_system_light)),
        background: persisted.background,
        background_version: 0,
        backdrop_blur: persisted.backdrop_blur,
        settings_sel_spring: None,
        settings_alpha_spring: None,
        settings_y_spring: None,
        settings_hover_anims: HashMap::new(),
        toolbar_hover_anims: HashMap::new(),
        home_open: false,
        home_favorites: Vec::new(),
        home_recents: Vec::new(),
        home_selected: 0,
        home_hover_anims: HashMap::new(),
        home_version: 0,
        doc_glide: CaretGlide::default(),
        meta_glide: CaretGlide::default(),
        rename_glide: CaretGlide::default(),
        switcher_glide: CaretGlide::default(),
        emoji_glide: CaretGlide::default(),
        db_glide: CaretGlide::default(),
        sel_fade_start: None,
        prev_doc_sel: None,
        scroll_spring: None,
        scroll_vel_ema: 0.0,
        last_scroll_queue_t: None,
        last_doc_scroll_input: None,
        last_left_scroll_input: None,
        last_right_scroll_input: None,
        last_caret_cursor: None,
        sidebar_scroll_spring: None,
        right_scroll_spring: None,
        row_anims: HashMap::new(),
        departing_rows: Vec::new(),
        left_sel_spring: None,
        right_sel_spring: None,
        left_hover_anims: HashMap::new(),
        right_hover_anims: HashMap::new(),
        chevron_anims: HashMap::new(),
        last_anim_instant: None,
        last_ime_rect: None,
        last_frame_instant: None,
        last_refresh_probe: None,
        fade_anim: None,
        left_panel_anim: None,
        right_panel_anim: None,
        panel_header_hover: HashMap::new(),
        left_panel_transition: None,
        right_panel_transition: None,
        settings_selected: 0,
        ime_preedit: None,
        dragging_scrollbar: None,
        caret_after: false,
        page_views: HashMap::new(),
        page_view_order: std::collections::VecDeque::new(),
        status_counts: None,
    };
    if let Some(proxy) = app.event_proxy.clone() {
        spawn_system_scheme_watcher(proxy, app.system_scheme_shared.clone());
    }
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("event loop exited with error: {e}");
    }
}

#[cfg(test)]
mod spring_tests {
    use super::Spring;

    #[test]
    fn underdamped_spring_overshoots_then_settles() {
        // Panel-like params (k=200, c=15): should overshoot the target.
        let mut spring = Spring::new(0.0, 300.0, 200.0, 15.0);
        let mut overshot = false;
        for _ in 0..240 {
            spring.step(1.0 / 60.0);
            if spring.value > 300.0 {
                overshot = true;
            }
        }
        assert!(overshot, "underdamped spring should overshoot");
        assert!(
            spring.settled(0.5),
            "spring should settle, value={}",
            spring.value
        );
        assert!((spring.value - 300.0).abs() < 0.5);
    }

    #[test]
    fn critically_damped_spring_does_not_overshoot() {
        // Caret-like params (k=280, c=33 ≈ critical): monotonic approach.
        let mut spring = Spring::new(0.0, 100.0, 280.0, 33.0);
        for _ in 0..240 {
            spring.step(1.0 / 60.0);
            assert!(spring.value <= 100.0 + 0.5, "overshot: {}", spring.value);
        }
        assert!(spring.settled(0.5));
    }

    #[test]
    fn retarget_preserves_velocity() {
        let mut spring = Spring::new(0.0, 100.0, 200.0, 15.0);
        for _ in 0..10 {
            spring.step(1.0 / 60.0);
        }
        let velocity_before = spring.velocity;
        spring.retarget(0.0);
        assert_eq!(spring.velocity, velocity_before);
        assert_eq!(spring.target, 0.0);
    }
}

#[cfg(test)]
mod field_history_tests {
    use super::{FieldEditKind, FieldHistory, word_left_offset, word_right_offset};

    #[test]
    fn word_offsets_match_document_semantics() {
        // Skip trailing spaces, then the word run.
        assert_eq!(word_left_offset("hello world  ", 13), 6);
        assert_eq!(word_left_offset("hello, world", 12), 7);
        assert_eq!(word_left_offset("hello   ", 8), 0);
        assert_eq!(word_left_offset("", 0), 0);
        assert_eq!(word_left_offset("abc", 0), 0);
        // Right: skip non-word, then the word run.
        assert_eq!(word_right_offset("  hi there", 0), 4);
        assert_eq!(word_right_offset("hi there", 0), 2);
        assert_eq!(word_right_offset("hi  ", 2), 4);
        assert_eq!(word_right_offset("", 0), 0);
        // Mid-word carets land on the run edges.
        assert_eq!(word_left_offset("hello world", 8), 6);
        assert_eq!(word_right_offset("hello world", 8), 11);
    }

    #[test]
    fn field_history_coalesces_inserts_and_redoes() {
        let mut history = FieldHistory::default();
        let mut buffer = String::from("a");
        let mut caret = 1usize;
        let mut anchor: Option<usize> = None;
        // Two consecutive inserts coalesce into one undo step.
        history.record(&buffer, caret, anchor, FieldEditKind::Insert);
        buffer.push('b');
        caret += 1;
        history.record(&buffer, caret, anchor, FieldEditKind::Insert);
        buffer.push('c');
        caret += 1;
        assert!(history.undo(&mut buffer, &mut caret, &mut anchor));
        assert_eq!((buffer.as_str(), caret), ("a", 1));
        assert!(history.redo(&mut buffer, &mut caret, &mut anchor));
        assert_eq!((buffer.as_str(), caret), ("abc", 3));
        // A delete after inserts is its own step.
        history.record(&buffer, caret, anchor, FieldEditKind::Delete);
        buffer.pop();
        caret -= 1;
        assert!(history.undo(&mut buffer, &mut caret, &mut anchor));
        assert_eq!((buffer.as_str(), caret), ("abc", 3));
        // Undo exhaustion is a clean false.
        assert!(history.undo(&mut buffer, &mut caret, &mut anchor));
        assert!(!history.undo(&mut buffer, &mut caret, &mut anchor));
    }

    #[test]
    fn caret_glide_settles_back_to_zero_offset() {
        use super::CaretGlide;
        let mut glide = CaretGlide::default();
        glide.sample((10.0, 20.0));
        assert!(!glide.active());
        glide.sample((60.0, 20.0));
        assert!(glide.active());
        glide.step(1.0 / 60.0);
        // Mid-glide the drawn caret trails the raw position.
        assert!(glide.offset.0 < 0.0 && glide.offset.0 > -60.0);
        for _ in 0..120 {
            glide.step(1.0 / 60.0);
        }
        assert!(!glide.active());
        assert_eq!(glide.offset, (0.0, 0.0));
        // Clearing (editor closed / page switch) resets fully.
        glide.sample((200.0, 20.0));
        glide.clear();
        assert!(!glide.active());
        assert_eq!(glide.offset, (0.0, 0.0));
        glide.sample((260.0, 20.0));
        assert!(!glide.active());
    }

    #[test]
    fn field_history_new_edit_clears_redo() {
        let mut history = FieldHistory::default();
        let mut buffer = String::from("x");
        let mut caret = 1usize;
        let mut anchor: Option<usize> = None;
        history.record(&buffer, caret, anchor, FieldEditKind::Delete);
        buffer.pop();
        caret -= 1;
        assert!(history.undo(&mut buffer, &mut caret, &mut anchor));
        history.record(&buffer, caret, anchor, FieldEditKind::Insert);
        buffer.push('y');
        assert!(!history.redo(&mut buffer, &mut caret, &mut anchor));
    }

    #[test]
    fn selection_helpers_take_and_replace() {
        use super::{sel_range, take_caret_selection, take_range_selection};
        let mut buffer = String::from("hello world");
        let mut caret = 11usize;
        let mut anchor = Some(6usize);
        assert_eq!(sel_range(caret, anchor), Some((6, 11)));
        assert!(take_caret_selection(&mut buffer, &mut caret, &mut anchor));
        assert_eq!((buffer.as_str(), caret, anchor), ("hello ", 6, None));
        assert!(!take_caret_selection(&mut buffer, &mut caret, &mut anchor));
        let mut sel = Some((0, 6usize));
        assert!(take_range_selection(&mut buffer, &mut sel));
        assert_eq!(buffer.as_str(), "");
        assert_eq!(sel, None);
    }
}
