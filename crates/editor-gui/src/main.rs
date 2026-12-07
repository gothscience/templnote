mod renderer;

mod app_database;
mod app_input;
mod app_media;
mod app_panels;
mod app_storage;
mod app_tree;
mod app_views;
mod settings;

use settings::{
    PersistedSettings, clamp_panel_width, clamp_zoom, load_settings, open_url, save_settings,
};

use editor_core::{Block, BlockKind, Cursor, Document};
use renderer::{
    DatabaseView, PanelSide, Renderer, RightPanelView, SIDEBAR_ROW_H, SidebarRowView, SidebarView,
    StatusView, SwitcherView, ToolbarAction, ToolbarView,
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
    BlockDto, BlockUpsert, LibraryIndex, PropertyDef, SearchHit, Workspace, block_to_dto,
    default_library_dir, import_markdown_file, migrate_and_remove_legacy_workspace,
    resolve_workspace_db, scan_templ_files,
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
}

impl PanelItem {
    fn name(&self) -> &'static str {
        match self {
            PanelItem::FileExplorer => "file_explorer",
            PanelItem::Outline => "outline",
        }
    }

    fn display_name(&self) -> &'static str {
        match self {
            PanelItem::FileExplorer => "File Explorer",
            PanelItem::Outline => "Outline",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        match name {
            "file_explorer" => Some(PanelItem::FileExplorer),
            "outline" => Some(PanelItem::Outline),
            _ => None,
        }
    }
}

type SavedBlocks = HashMap<String, (u64, BlockDto)>;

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
    /// Whether this node has children worth revealing (an arrow is
    /// shown only then). Plain single-page files are leaves.
    expandable: bool,
}

struct SidebarEditState {
    node_id: String,
    buffer: String,
}

struct SwitcherState {
    query: String,
    results: Vec<SearchHit>,
    selected: usize,
    start: usize,
    version: u64,
}

struct DbRow {
    page_id: String,
    title: String,
    values: std::collections::BTreeMap<String, serde_json::Value>,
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
    Media(BlockKind),
    Database,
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
        name: "Heading 3",
        aliases: &["h3"],
        action: SlashAction::Block(BlockKind::Heading3),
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
        action: SlashAction::Block(BlockKind::Callout),
    },
    SlashCommand {
        name: "Code",
        aliases: &["codeblock", "snippet"],
        action: SlashAction::Block(BlockKind::Code),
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
    let first = positions[0] as i32;
    let last = *positions.last().unwrap() as i32;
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

fn slash_filtered_commands(query: &str) -> Vec<usize> {
    let mut scored: Vec<(i32, usize)> = SLASH_COMMANDS
        .iter()
        .enumerate()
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

struct SlashState {
    query: String,
    selected: usize,
    start: usize,
    version: u64,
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
    cursor_pos: PhysicalPosition<f64>,
    last_click: Option<(Instant, PhysicalPosition<f64>, u32)>,
    storage: Option<Workspace>,
    page_id: Option<String>,
    page_title: String,
    page_revision: u64,
    saved_doc_revision: u64,
    event_proxy: Option<EventLoopProxy<()>>,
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
    save_deadline: Option<Instant>,
    videos: HashMap<String, VideoPlayer>,
    video_deadline: Option<Instant>,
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
    slash_menu: Option<SlashState>,
    slash_version_counter: u64,
    database: Option<DatabaseState>,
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
    /// IME composing text, mirrored into the renderer for display.
    ime_preedit: Option<String>,
    /// Scrollbar thumb grab offset (pointer y - thumb top), while dragging.
    dragging_scrollbar: Option<f32>,
    /// Caret affinity at wrap boundaries (see Renderer::set_caret_after).
    caret_after: bool,
    /// Saved (cursor, scroll) per (file, page) for view restoration.
    page_views: HashMap<(PathBuf, String), (Cursor, f32)>,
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
    block.attachment_id.hash(&mut hasher);
    for span in &block.content {
        span.hash(&mut hasher);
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

fn chrono_like_now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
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
    #[allow(dead_code)]
    temp_path: PathBuf,
}

fn probe_video_dimensions(path: &Path) -> (u32, u32) {
    let fallback = (640, 360);
    let Ok(output) = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
    else {
        return fallback;
    };
    let text = String::from_utf8_lossy(&output.stdout);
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
    // Cap the decode size to keep frame buffers small.
    if width > 640 {
        let height = (height * 640 / width).max(2);
        (640, height & !1)
    } else {
        (width & !1, height & !1)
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
        let mut renderer = Renderer::new(window.clone(), event_loop.owned_display_handle());
        renderer.set_zoom(self.zoom);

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
                if let Some(renderer) = &mut self.renderer {
                    renderer.set_os_scale(scale_factor);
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
                        if self.panel_focus == PanelFocus::Editor
                            && !self.database_focused
                            && !text.is_empty()
                        {
                            self.doc.insert_str(&text);
                            self.desired_column = None;
                            self.caret_after = true;
                        }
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
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos = position;
                let (lx, ly) = self.logical_mouse_pos();
                if let Some(grab) = self.dragging_scrollbar
                    && let Some(renderer) = &mut self.renderer
                {
                    renderer.scrollbar_drag_to(ly - grab);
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
                self.dragging = false;
                self.dragging_scrollbar = None;
                if self.dragging_divider.take().is_some() {
                    self.mark_settings_dirty();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if self.modifiers.control_key() {
                    // Ctrl+wheel zooms (scroll up = zoom in).
                    let up = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y > 0.0,
                        MouseScrollDelta::PixelDelta(pos) => pos.y > 0.0,
                    };
                    let factor = if up { 1.15 } else { 1.0 / 1.15 };
                    let zoom = self.zoom * factor;
                    self.apply_zoom(zoom);
                } else if let Some(renderer) = &mut self.renderer {
                    match delta {
                        // Positive wheel values mean "scroll up".
                        MouseScrollDelta::LineDelta(_, y) => renderer.scroll_by_lines(-y),
                        MouseScrollDelta::PixelDelta(pos) => {
                            renderer.scroll_by(-(pos.y as f32) / renderer.scale())
                        }
                    }
                }
                self.request_redraw();
            }
            WindowEvent::DroppedFile(path) => {
                self.handle_media_file(path);
            }
            WindowEvent::RedrawRequested => {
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
                }
                let sidebar = self.sidebar_view();
                let right_panel = self.right_panel_view();
                let toolbar = self.toolbar_view();
                let switcher = self.switcher_view();
                let slash = self.slash_view();
                let database = self.database_view();
                let status = self.status_view();
                if let Some(renderer) = &mut self.renderer {
                    renderer.set_caret_after(self.caret_after);
                    renderer.render(
                        &self.doc,
                        &sidebar,
                        &right_panel,
                        &toolbar,
                        switcher.as_ref(),
                        slash.as_ref(),
                        database.as_ref(),
                        &status,
                    );
                }
                if let (Some(window), Some(renderer)) = (&self.window, &self.renderer)
                    && let Some((cx, cy, ch)) = renderer.caret_screen_pos(self.doc.cursor())
                {
                    window.set_ime_cursor_area(
                        winit::dpi::LogicalPosition::new(cx as f64, cy as f64),
                        winit::dpi::LogicalSize::new(2.0, ch as f64),
                    );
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
        cursor_pos: PhysicalPosition::new(0.0, 0.0),
        last_click: None,
        storage: None,
        page_id: None,
        page_title: String::new(),
        page_revision: 0,
        saved_doc_revision: 0,
        event_proxy: Some(event_loop.create_proxy()),
        last_saved_blocks: HashMap::new(),
        last_saved_order: Vec::new(),
        last_ext_check: None,
        last_tree_rebuild: None,
        last_seen_doc_revision: 0,
        save_deadline: None,
        videos: HashMap::new(),
        video_deadline: None,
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
        slash_menu: None,
        slash_version_counter: 0,
        database: None,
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
        ime_preedit: None,
        dragging_scrollbar: None,
        caret_after: false,
        page_views: HashMap::new(),
        status_counts: None,
    };
    event_loop.run_app(&mut app).unwrap();
}
