mod renderer;

mod app_database;
mod app_input;
mod app_links;
mod app_media;
mod app_panels;
mod app_storage;
mod app_table;
mod app_tree;
mod app_views;
mod settings;

use settings::{
    EDITOR_SIZE_LADDER, PersistedSettings, ZOOM_LADDER, clamp_panel_width, clamp_zoom,
    executable_extension_denied, load_settings, open_url, save_settings, snap_editor_size,
};

use editor_core::{
    Block, BlockKind, CalloutKind, Cursor, Document, grapheme_floor, next_char_boundary,
    prev_char_boundary,
};
use renderer::{
    BlockMenuHit, BlockMenuRowView, BlockMenuView, BlockSubmenuRowView, BlockSubmenuView,
    DB_COL_W, DB_FIRST_COL_W, DB_ROW_H, DatabaseView, EMOJI_COLS, EMOJI_VISIBLE_ROWS, EmojiView,
    FontDropdownView, HeaderHit, PanelSide, Renderer, RightPanelView, SIDEBAR_ROW_H,
    SettingsView,
    SidebarRowView, SidebarView, StatusView, SwitcherRowView, SwitcherView, TableFocusView,
    ToolbarAction, ToolbarView,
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
    BlockDto, BlockUpsert, GlobalHit, GlobalHitKind, LibraryIndex, LinkRef, PropertyDef,
    Workspace, block_to_dto, default_library_dir, import_markdown_file,
    migrate_and_remove_legacy_workspace, resolve_workspace_db, scan_templ_files,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

    fn display_name(&self) -> &'static str {
        match self {
            PanelItem::FileExplorer => "File Explorer",
            PanelItem::Outline => "Outline",
            PanelItem::Properties => "Properties",
            PanelItem::Backlinks => "Backlinks",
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

#[derive(Debug, Clone)]
struct PanelState {
    open: bool,
    item: Option<PanelItem>,
    /// User-chosen width; None means proportional (~20% of window).
    user_width: Option<f32>,
}

#[derive(Debug, Clone)]
enum TreeKind {
    Folder(PathBuf),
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
    grow_spring: Spring,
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
    results: Vec<GlobalHit>,
    selected: usize,
    start: usize,
    version: u64,
    alpha_spring: Spring,
    y_spring: Spring,
    sel_spring: Spring,
    grow_spring: Spring,
    /// Per-row mouse-hover springs (keyed by absolute result index).
    hover_anims: HashMap<usize, Spring>,
    closing: bool,
    filter: Option<GlobalHitKind>,
}

struct DbRow {
    page_id: String,
    title: String,
    values: std::collections::BTreeMap<String, serde_json::Value>,
}

/// In-progress table-cell edit (plain text; committed as one span).
struct TableEditState {
    block_index: usize,
    row: usize,
    col: usize,
    text: String,
    caret: usize,
    original_spans: Vec<editor_core::InlineSpan>,
}

struct DatabaseState {
    database_id: String,
    page_id: String,
    schema: Vec<PropertyDef>,
    rows: Vec<DbRow>,
    selected: (usize, usize),
    editing: Option<String>,
    scroll_x: f32,
    scroll_y: f32,
    version: u64,
    sel_col_spring: Spring,
    sel_row_spring: Spring,
    editor_spring: Spring,
    last_row_count: usize,
    row_birth: Option<(Instant, usize)>,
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
    Database,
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
        aliases: &["table", "database view"],
        action: SlashAction::Database,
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

/// In-progress gutter drag (press captured on a block's gutter icon;
/// becomes a drag past a small movement threshold, else a click
/// that opens the context menu on release).
/// In-progress cover drag (pointer captured on the cover band;
/// pans the image within its range). Persisted on release.
struct CoverDrag {
    start_x: f32,
    start_y: f32,
    start_focal_x: f32,
    start_focal_y: f32,
}

/// Inline page-name editing state (header title).
#[derive(Debug, Clone)]
struct TitleEditState {
    buffer: String,
    caret: usize,
}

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

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    doc: Document,
    modifiers: ModifiersState,
    clipboard: Option<arboard::Clipboard>,
    /// Fallback when the OS clipboard is unavailable.
    internal_clipboard: String,
    /// Block-local x to keep while moving up/down through visual lines.
    desired_column: Option<f32>,
    dragging: bool,
    dragging_blur: bool,
    cursor_pos: PhysicalPosition<f64>,
    last_click: Option<(Instant, PhysicalPosition<f64>, u32)>,
    storage: Option<Workspace>,
    page_id: Option<String>,
    page_title: String,
    page_revision: u64,
    saved_doc_revision: u64,
    event_proxy: Option<EventLoopProxy<()>>,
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
    expanded_nodes: HashSet<String>,
    selected_node: Option<String>,
    left_panel: PanelState,
    right_panel: PanelState,
    panel_focus: PanelFocus,
    sidebar_scroll: f32,
    right_scroll: f32,
    sidebar_version: u64,
    right_version: u64,
    settings_dirty: bool,
    dragging_divider: Option<PanelSide>,
    left_empty_selected: usize,
    right_empty_selected: usize,
    library_dirty: bool,
    sidebar_edit: Option<SidebarEditState>,
    switcher: Option<SwitcherState>,
    emoji_picker: Option<EmojiPickerState>,
    slash_menu: Option<SlashState>,
    link_popup: Option<LinkPopupState>,
    link_preview: Option<LinkPreviewState>,
    /// Bounded hover-preview content cache (href → lines/broken);
    /// broken results are never cached. Cleared on inspector refresh.
    preview_cache: HashMap<String, (Vec<String>, bool)>,
    /// Wiki title resolution cache (trimmed/lowercased title →
    /// candidate; None = known missing, so repeated hovers and
    /// broken-link checks don't rescan every page title).
    /// Cleared on inspector refresh.
    wiki_title_cache: HashMap<String, Option<WikiCandidate>>,
    /// Debounced cover-state persist (wheel zoom fires per tick).
    cover_persist_deadline: Option<Instant>,
    /// Heading paths cached by document revision (outline panel
    /// rebuilds per frame; the scan is O(blocks) without this).
    heading_cache: std::cell::RefCell<Option<(u64, Vec<Cursor>)>>,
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
    /// Title-edit caret glide (mirrors the document caret springs).
    title_caret_anim: Option<(Spring, Spring)>,
    last_title_caret_pos: Option<(f32, f32)>,
    title_caret_offset: (f32, f32),
    /// Backlinks to the current page from the library index.
    page_backlinks: Vec<LinkRef>,
    /// Broken internal links in the current page (hrefs, for the
    /// renderer's red broken-link styling) — recomputed on save.
    broken_link_hrefs: HashSet<String>,
    /// Broken links library-wide (backlinks panel section).
    broken_links_all: Vec<LinkRef>,
    inspector_version: u64,
    meta_edit: Option<MetaEditState>,
    block_menu: Option<BlockMenuState>,
    gutter_drag: Option<GutterDrag>,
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
    /// Active theme preset id (see renderer::themes registry);
    /// default "sepia".
    theme_preset: String,
    /// App background spec (`none`/`gradient:N`/`wallpaper:/path`).
    background: String,
    background_version: u64,
    backdrop_blur: f32,
    settings_sel_spring: Option<Spring>,
    settings_alpha_spring: Option<Spring>,
    settings_y_spring: Option<Spring>,
    /// Per-row mouse-hover springs for the settings page rows.
    settings_hover_anims: HashMap<usize, Spring>,
    /// Caret-slide animation: (start, from-position).
    caret_anim: Option<(Spring, Spring)>,
    last_caret_pos: Option<(f32, f32)>,
    /// Smooth-scroll target, if a wheel/keyboard scroll is settling.
    scroll_spring: Option<Spring>,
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

fn initial_from_library(dir: &Path) -> PathBuf {
    let legacy = dir.join("workspace.db");
    if legacy.exists() {
        match migrate_and_remove_legacy_workspace(&legacy, dir) {
            Ok(count) => {
                eprintln!("Migrated {count} page(s) from workspace.db into .templ files")
            }
            Err(e) => eprintln!("Legacy workspace migration failed (kept workspace.db): {e}"),
        }
    }
    let recent = scan_templ_files(dir).into_iter().max_by_key(|path| {
        std::fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok()
    });
    recent.unwrap_or_else(|| dir.join("Untitled.templ"))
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
    StartupTarget::Library(default_library_dir())
}

/// Native file picker via kdialog (KDE/Wayland), falling back to zenity.
fn pick_file_dialog(title: &str, filter: Option<&str>) -> Option<PathBuf> {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_owned());
    let mut kdialog = Command::new("kdialog");
    kdialog
        .arg("--title")
        .arg(title)
        .arg("--getopenfilename")
        .arg(&home);
    if let Some(filter) = filter {
        kdialog.arg(filter);
    }
    match kdialog.output() {
        Ok(output) => {
            if !output.status.success() {
                return None;
            }
            let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            (!text.is_empty()).then(|| PathBuf::from(text))
        }
        Err(_) => {
            let output = Command::new("zenity")
                .arg("--file-selection")
                .arg(format!("--title={title}"))
                .output()
                .ok()?;
            if !output.status.success() {
                return None;
            }
            let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            (!text.is_empty()).then(|| PathBuf::from(text))
        }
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
        if let Some((sx, sy)) = &mut self.caret_anim
            && let Some(pos) = self.last_caret_pos
        {
            sx.retarget(pos.0);
            sy.retarget(pos.1);
            sx.step(dt);
            sy.step(dt);
            let off = (sx.value - pos.0, sy.value - pos.1);
            if let Some(renderer) = &mut self.renderer {
                renderer.set_caret_offset(off);
            }
            if sx.settled(0.5) && sy.settled(0.5) {
                self.caret_anim = None;
                if let Some(renderer) = &mut self.renderer {
                    renderer.set_caret_offset((0.0, 0.0));
                }
            }
        }
        if let Some(spring) = &mut self.scroll_spring {
            spring.step(dt);
            if let Some(renderer) = &mut self.renderer {
                if spring.settled(0.5) {
                    renderer.set_scroll(spring.target);
                } else {
                    renderer.set_scroll(spring.value.clamp(0.0, renderer.max_scroll()));
                }
            }
            if spring.settled(0.5) {
                self.scroll_spring = None;
            }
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
        // Title-edit caret glide (offset only, like the doc caret).
        if let Some((sx, sy)) = &mut self.title_caret_anim
            && let Some(pos) = self.last_title_caret_pos
        {
            sx.retarget(pos.0);
            sy.retarget(pos.1);
            sx.step(dt);
            sy.step(dt);
            self.title_caret_offset = (sx.value - pos.0, sy.value - pos.1);
            if sx.settled(0.5) && sy.settled(0.5) {
                self.title_caret_anim = None;
                self.title_caret_offset = (0.0, 0.0);
            }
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
            sw.grow_spring.step(dt);
            app_views::step_hover_anims(&mut sw.hover_anims, dt);
        }
        if self.switcher.as_ref().is_some_and(|sw| {
            sw.closing
                && sw.alpha_spring.settled(0.001)
                && sw.y_spring.settled(0.05)
                && sw.grow_spring.settled(0.001)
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
        if self.meta_edit.as_ref().is_some_and(|edit| {
            edit.alpha_spring.target == 0.0 && edit.alpha_spring.settled(0.001)
        }) {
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
            dd.grow_spring.step(dt);
            dd.sel_spring.step(dt);
            app_views::step_hover_anims(&mut dd.hover_anims, dt);
        }
        if self.font_dropdown.as_ref().is_some_and(|dd| {
            dd.closing && dd.alpha_spring.settled(0.001) && dd.grow_spring.settled(0.005)
        }) {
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
        }
        if let Some(spring) = &mut self.sidebar_scroll_spring {
            spring.step(dt);
            self.sidebar_scroll = spring.value.max(0.0);
            if spring.settled(0.5) {
                self.sidebar_scroll = spring.target.max(0.0);
                self.sidebar_scroll_spring = None;
            }
        }
        if let Some(spring) = &mut self.right_scroll_spring {
            spring.step(dt);
            self.right_scroll = spring.value.max(0.0);
            if spring.settled(0.5) {
                self.right_scroll = spring.target.max(0.0);
                self.right_scroll_spring = None;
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
                renderer.set_fade(spring.value.clamp(0.0, 1.0));
            }
            if spring.settled(0.005) {
                self.fade_anim = None;
                if let Some(renderer) = &self.renderer {
                    renderer.set_fade(1.0);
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
        let pos = (px, py);
        if let Some(prev) = self.last_caret_pos {
            let dist = ((pos.0 - prev.0).powi(2) + (pos.1 - prev.1).powi(2)).sqrt();
            if dist > 2.0 {
                match &mut self.caret_anim {
                    Some((sx, sy)) => {
                        sx.retarget(pos.0);
                        sy.retarget(pos.1);
                    }
                    None => {
                        self.caret_anim = Some((
                            Spring::new(prev.0, pos.0, 550.0, 46.0),
                            Spring::new(prev.1, pos.1, 550.0, 46.0),
                        ));
                    }
                }
            }
        }
        self.last_caret_pos = Some(pos);
    }

    /// Same glide sampling for the header title-edit caret.
    pub(crate) fn sample_title_caret_after_render(&mut self) {
        if self.title_edit.is_none() {
            self.clear_title_caret_anim();
            return;
        }
        let Some((px, py, _ph)) = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.title_caret_screen_pos())
        else {
            return;
        };
        let pos = (px, py);
        if let Some(prev) = self.last_title_caret_pos {
            let dist = ((pos.0 - prev.0).powi(2) + (pos.1 - prev.1).powi(2)).sqrt();
            if dist > 2.0 {
                match &mut self.title_caret_anim {
                    Some((sx, sy)) => {
                        sx.retarget(pos.0);
                        sy.retarget(pos.1);
                    }
                    None => {
                        self.title_caret_anim = Some((
                            Spring::new(prev.0, pos.0, 550.0, 46.0),
                            Spring::new(prev.1, pos.1, 550.0, 46.0),
                        ));
                    }
                }
            }
        }
        self.last_title_caret_pos = Some(pos);
    }

    fn animations_active(&self) -> bool {
        if self.caret_anim.is_some()
            || self.title_caret_anim.is_some()
            || !self.cover_anim.settled(0.001)
            || !self.cover_hover_alpha.settled(0.001)
            || self.scroll_spring.is_some()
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
                .is_some_and(|dd| !dd.alpha_spring.settled(0.001) || !dd.grow_spring.settled(0.005))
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
            // autoscroll even when every spring has settled.
            || self.gutter_drag.as_ref().is_some_and(|d| d.dragging)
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
                    || db
                        .row_birth
                        .is_some_and(|(at, _)| at.elapsed() < Duration::from_millis(200))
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

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let attrs = Window::default_attributes()
            .with_title("Mini GPU Editor")
            .with_inner_size(winit::dpi::LogicalSize::new(
                self.startup_size.0 as f64,
                self.startup_size.1 as f64,
            ))
            .with_min_inner_size(winit::dpi::LogicalSize::new(
                MIN_WINDOW_WIDTH as f64,
                MIN_WINDOW_HEIGHT as f64,
            ));

        let window = Arc::new(event_loop.create_window(attrs).unwrap());
        window.set_ime_allowed(true);
        let mut renderer = Renderer::new(window.clone(), &|| event_loop.owned_display_handle());
        renderer.set_zoom(self.zoom);
        renderer.set_fonts(&self.editor_font, &self.ui_font, &self.code_font);
        renderer.set_editor_font_size(self.editor_font_size);
        renderer.set_snow_theme(self.snow_theme);
        renderer.set_debug_borders(self.debug_borders);
        // Data-driven preset: palette always follows the preset;
        // backdrop follows it unless a wallpaper overrides.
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
                    } => {
                        renderer.set_backdrop_gradient(*stops, *band_color, *band_strength)
                    }
                    renderer::themes::BgDef::Solid => {
                        renderer.set_background("none")
                    }
                }
            }
        }
        renderer.set_backdrop_blur(self.backdrop_blur);

        // Open the workspace and load its default page (in-memory only if
        // storage is unavailable). A positional file argument may be a
        // .templ document (opened directly) or a .md/.txt file (parsed
        // and imported into a new .templ in the Templnote folder).
        let (workspace_path, library_dir) = match startup_target_from_args() {
            StartupTarget::Db(path) => {
                let dir = path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."));
                (path, dir)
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
                    (resolved, dir)
                } else {
                    let dest_dir = default_library_dir();
                    match import_markdown_file(&path, &dest_dir) {
                        Ok(templ_path) => {
                            eprintln!("Imported {} into {}", path.display(), templ_path.display());
                            (templ_path, dest_dir)
                        }
                        Err(e) => {
                            eprintln!(
                                "Failed to import {}: {e} (opening default library)",
                                path.display()
                            );
                            let initial = initial_from_library(&dest_dir);
                            (initial, dest_dir)
                        }
                    }
                }
            }
        };
        self.library_dir = Some(library_dir);
        match Workspace::open(&workspace_path) {
            Ok(mut storage) => match storage.ensure_default_page() {
                Ok(page) => {
                    let page_id = page.id.clone();
                    let title = page.title.clone();
                    match storage.load_document(&page_id) {
                        Ok(Some((_title, doc, revision))) => {
                            self.doc = doc;
                            self.page_revision = revision;
                            self.saved_doc_revision = self.doc.revision();
                            self.last_seen_doc_revision = self.doc.revision();
                            self.reset_saved_blocks();
                            self.page_title = title.clone();
                            window.set_title(&format!("Mini GPU Editor — {title}"));
                        }
                        Ok(None) => eprintln!("Default page vanished during load"),
                        Err(e) => eprintln!("Failed to load default page: {e}"),
                    }
                    self.page_id = Some(page_id);
                    self.storage = Some(storage);
                    // Startup loads the page directly (no
                    // switch_to_page): populate inspector data
                    // (meta/tags/backlinks/broken links) here too.
                    self.refresh_inspector();
                    self.start_storage_watcher(&workspace_path);
                }
                Err(e) => eprintln!("Failed to open default page: {e}"),
            },
            Err(e) => {
                eprintln!(
                    "Failed to open workspace at {}: {e} (continuing in-memory)",
                    workspace_path.display()
                );
            }
        }

        window.request_redraw();

        if let Some(dir) = self.library_dir.clone() {
            self.index = LibraryIndex::open(&dir).ok();
            self.start_indexer(dir);
            self.rebuild_library_tree();
        }
        self.refresh_database_state();

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.refresh_media_cache();
    }

    fn window_event(&mut self, _event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                // Flush any pending debounced save (document and window
                // size) before exiting so the last changes aren't lost.
                self.sync_storage(true);
                self.flush_window_size();
                _event_loop.exit();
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
                if self.cover_drag.is_some() {
                    self.handle_cover_motion(lx, ly);
                    self.request_redraw();
                    return;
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
                    if over_sep != self.cursor_ew_resize {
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
                    || self
                        .renderer
                        .as_ref()
                        .is_some_and(|r| {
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
            }
            WindowEvent::MouseWheel { delta, .. } => {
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
                        MouseScrollDelta::LineDelta(_, y) => self.queue_scroll(-y * 30.0),
                        MouseScrollDelta::PixelDelta(pos) => {
                            let scale = self
                                .renderer
                                .as_ref()
                                .map_or(1.0, |renderer| renderer.scale());
                            self.queue_scroll(-(pos.y as f32) / scale)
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
                self.poll_videos();
                if self.library_dirty
                    && self
                        .last_tree_rebuild
                        .is_none_or(|t| t.elapsed() >= Duration::from_millis(1000))
                {
                    self.library_dirty = false;
                    self.last_tree_rebuild = Some(Instant::now());
                    self.rebuild_library_tree();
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
                let column_hover = if let Some(drag) = &self.column_resize {
                    Some((drag.top, drag.boundary))
                } else {
                    let (lx, ly) = self.logical_mouse_pos();
                    self.renderer
                        .as_ref()
                        .and_then(|r| r.separator_at_point(lx, ly))
                };
                if let Some(renderer) = &mut self.renderer {
                    renderer.set_caret_after(self.caret_after);
                    renderer.set_source_blocks(&self.source_blocks);
                    renderer.set_broken_hrefs(&self.broken_link_hrefs);
                    renderer.render(
                        &self.doc,
                        &sidebar,
                        &right_panel,
                        &toolbar,
                        switcher.as_ref(),
                        slash.as_ref(),
                        link_popup.as_ref(),
                        link_preview.as_ref(),
                        database.as_ref(),
                        settings.as_ref(),
                        emoji.as_ref(),
                        block_menu.as_ref(),
                        &status,
                        table_focus.as_ref(),
                        header.as_ref(),
                        column_hover,
                    );
                }
                self.sample_caret_after_render();
                self.sample_title_caret_after_render();
                if let (Some(window), Some(renderer)) = (&self.window, &self.renderer)
                    && let Some((cx, cy, ch)) = renderer.caret_screen_pos(self.doc.cursor())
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

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, _event: ()) {
        // Storage/library watcher fired (external/MCP edit): redraw,
        // which runs sync_storage() and reloads if the revision changed;
        // the library tree is rebuilt from the index too.
        self.library_dirty = true;
        self.request_redraw();
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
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
    // Wayland first: when a Wayland display is available (the common case,
    // even when XWayland also provides DISPLAY), force winit's Wayland
    // backend instead of letting it fall back to X11. On an X11-only
    // session nothing is forced and winit uses X11 as before.
    #[allow(unused_mut)]
    let mut builder = EventLoop::builder();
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
    let persisted = load_settings();
    let initial_size = persisted.size;
    let mut app = App {
        window: None,
        renderer: None,
        doc: Document::new(),
        modifiers: ModifiersState::empty(),
        clipboard: arboard::Clipboard::new().ok(),
        internal_clipboard: String::new(),
        desired_column: None,
        dragging: false,
        dragging_blur: false,
        cursor_pos: PhysicalPosition::new(0.0, 0.0),
        last_click: None,
        storage: None,
        page_id: None,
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
        expanded_nodes: HashSet::new(),
        selected_node: None,
        left_panel: persisted.left,
        right_panel: persisted.right,
        panel_focus: PanelFocus::Editor,
        sidebar_scroll: 0.0,
        right_scroll: 0.0,
        sidebar_version: 0,
        right_version: 0,
        settings_dirty: false,
        dragging_divider: None,
        left_empty_selected: 0,
        right_empty_selected: 0,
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
        title_caret_anim: None,
        last_title_caret_pos: None,
        title_caret_offset: (0.0, 0.0),
        page_backlinks: Vec::new(),
        broken_link_hrefs: HashSet::new(),
        broken_links_all: Vec::new(),
        inspector_version: 0,
        meta_edit: None,
        block_menu: None,
        gutter_drag: None,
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
        theme_preset: persisted.theme_preset,
        background: persisted.background,
        background_version: 0,
        backdrop_blur: persisted.backdrop_blur,
        settings_sel_spring: None,
        settings_alpha_spring: None,
        settings_y_spring: None,
        settings_hover_anims: HashMap::new(),
        caret_anim: None,
        last_caret_pos: None,
        scroll_spring: None,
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
        settings_selected: 0,
        ime_preedit: None,
        dragging_scrollbar: None,
        caret_after: false,
        page_views: HashMap::new(),
        page_view_order: std::collections::VecDeque::new(),
        status_counts: None,
    };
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
