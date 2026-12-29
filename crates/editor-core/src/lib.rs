//! Block-based document model with inline formatting segments.
//!
//! A `Document` is a list of `Block`s. Each block has a kind (paragraph,
//! heading, list item, ...), an indent level, and content made of
//! `InlineSpan` segments. The plain text of a block is the concatenation
//! of its segment texts; cursor byte offsets always refer to that plain
//! text. This is the canonical model that storage and MCP serialize.

use std::collections::{HashMap, HashSet, VecDeque};

use unicode_segmentation::UnicodeSegmentation;

mod links;
mod markdown;
mod render;
mod spans;

pub use links::LinkTarget;
pub use markdown::{block_to_markdown, parse_inline_markdown};
pub use render::{math_label, render_diagram_preview, render_math_preview, strip_math_label};
use spans::*;
pub use spans::{
    SpanAttrs, grapheme_floor, is_word_char, next_char_boundary, parse_span_attrs,
    prev_char_boundary,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NamedColor {
    Gray,
    Brown,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Pink,
    Red,
}

impl NamedColor {
    pub fn name(&self) -> &'static str {
        match self {
            NamedColor::Gray => "gray",
            NamedColor::Brown => "brown",
            NamedColor::Orange => "orange",
            NamedColor::Yellow => "yellow",
            NamedColor::Green => "green",
            NamedColor::Blue => "blue",
            NamedColor::Purple => "purple",
            NamedColor::Pink => "pink",
            NamedColor::Red => "red",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "gray" | "grey" => NamedColor::Gray,
            "brown" => NamedColor::Brown,
            "orange" => NamedColor::Orange,
            "yellow" => NamedColor::Yellow,
            "green" => NamedColor::Green,
            "blue" => NamedColor::Blue,
            "purple" => NamedColor::Purple,
            "pink" => NamedColor::Pink,
            "red" => NamedColor::Red,
            _ => return None,
        })
    }

    pub const ALL: [NamedColor; 9] = [
        NamedColor::Gray,
        NamedColor::Brown,
        NamedColor::Orange,
        NamedColor::Yellow,
        NamedColor::Green,
        NamedColor::Blue,
        NamedColor::Purple,
        NamedColor::Pink,
        NamedColor::Red,
    ];
}

/// Formatting carried by one run of text.
#[derive(Debug, Clone, PartialEq, Default, Hash)]
pub struct InlineSpan {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub code: bool,
    pub color: Option<NamedColor>,
    pub highlight: Option<NamedColor>,
    pub link: Option<String>,
    /// Footnote reference label (definition blocks carry it in
    /// their `language` field), e.g. `[^1]` -> Some("1").
    pub footnote: Option<String>,
    pub subscript: bool,
    pub superscript: bool,
    /// Inline math (`$…$`): `text` holds the inner LaTeX-ish source
    /// without the delimiters. Rendered previews typeset it; the
    /// stored text stays the source.
    pub math: bool,
}

impl InlineSpan {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }

    fn same_marks(&self, other: &InlineSpan) -> bool {
        self.bold == other.bold
            && self.italic == other.italic
            && self.underline == other.underline
            && self.strikethrough == other.strikethrough
            && self.code == other.code
            && self.color == other.color
            && self.highlight == other.highlight
            && self.link == other.link
            && self.footnote == other.footnote
            && self.subscript == other.subscript
            && self.superscript == other.superscript
            && self.math == other.math
    }

    /// The typed target of this span's link, when it has one.
    pub fn link_target(&self) -> Option<LinkTarget> {
        self.link.as_deref().map(LinkTarget::parse)
    }
}

/// Paragraph alignment for a block (rendered via cosmic-text
/// `Align`); Left is the default and persists as "left".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum BlockAlign {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

impl BlockAlign {
    pub fn name(&self) -> &'static str {
        match self {
            BlockAlign::Left => "left",
            BlockAlign::Center => "center",
            BlockAlign::Right => "right",
            BlockAlign::Justify => "justify",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "left" | "start" => BlockAlign::Left,
            "center" | "centre" => BlockAlign::Center,
            "right" | "end" => BlockAlign::Right,
            "justify" | "justified" => BlockAlign::Justify,
            _ => return None,
        })
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            BlockAlign::Left => "Left",
            BlockAlign::Center => "Center",
            BlockAlign::Right => "Right",
            BlockAlign::Justify => "Justify",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum BlockKind {
    #[default]
    Paragraph,
    Heading1,
    Heading2,
    Heading3,
    Heading4,
    Heading5,
    Heading6,
    BulletList,
    NumberedList,
    Todo,
    Quote,
    Callout,
    Code,
    Divider,
    Image,
    Audio,
    Video,
    File,
    Table,
    Math,
    Diagram,
    Footnote,
    Toggle,
    /// Side-by-side columns; each column is its own child
    /// `Document` (stored in `Block::columns`), so every block
    /// kind and editing command works inside a column.
    Columns,
    /// Inline linked view of a database page stored in the same
    /// workspace (`Block::database_ref` holds the target database id
    /// and optional view id).
    DatabaseView,
}

impl BlockKind {
    pub fn name(&self) -> &'static str {
        match self {
            BlockKind::Paragraph => "paragraph",
            BlockKind::Heading1
            | BlockKind::Heading2
            | BlockKind::Heading3
            | BlockKind::Heading4
            | BlockKind::Heading5
            | BlockKind::Heading6 => "heading",
            BlockKind::BulletList => "bulleted_list_item",
            BlockKind::NumberedList => "numbered_list_item",
            BlockKind::Todo => "todo",
            BlockKind::Quote => "quote",
            BlockKind::Callout => "callout",
            BlockKind::Code => "code",
            BlockKind::Divider => "divider",
            BlockKind::Image => "image",
            BlockKind::Audio => "audio",
            BlockKind::Video => "video",
            BlockKind::File => "file",
            BlockKind::Table => "table",
            BlockKind::Math => "math",
            BlockKind::Diagram => "diagram",
            BlockKind::Footnote => "footnote",
            BlockKind::Toggle => "toggle",
            BlockKind::Columns => "columns",
            BlockKind::DatabaseView => "database_view",
        }
    }

    /// Friendly display name ("Heading 1", "Bullet", …) for UI
    /// labels (status bar, debug borders). Single source of truth
    /// shared by the GUI renderer and app views.
    pub fn display_name(&self) -> &'static str {
        match self {
            BlockKind::Paragraph => "Paragraph",
            BlockKind::Heading1 => "Heading 1",
            BlockKind::Heading2 => "Heading 2",
            BlockKind::Heading3 => "Heading 3",
            BlockKind::Heading4 => "Heading 4",
            BlockKind::Heading5 => "Heading 5",
            BlockKind::Heading6 => "Heading 6",
            BlockKind::BulletList => "Bulleted list",
            BlockKind::NumberedList => "Numbered list",
            BlockKind::Todo => "To-do",
            BlockKind::Quote => "Quote",
            BlockKind::Callout => "Callout",
            BlockKind::Code => "Code",
            BlockKind::Divider => "Divider",
            BlockKind::Image => "Image",
            BlockKind::Audio => "Audio",
            BlockKind::Video => "Video",
            BlockKind::File => "File",
            BlockKind::Table => "Table",
            BlockKind::Math => "Math",
            BlockKind::Diagram => "Diagram",
            BlockKind::Footnote => "Footnote",
            BlockKind::Toggle => "Toggle",
            BlockKind::Columns => "Columns",
            BlockKind::DatabaseView => "Database view",
        }
    }

    /// Heading level (1..6) for heading kinds.
    pub fn heading_level(&self) -> Option<u32> {
        match self {
            BlockKind::Heading1 => Some(1),
            BlockKind::Heading2 => Some(2),
            BlockKind::Heading3 => Some(3),
            BlockKind::Heading4 => Some(4),
            BlockKind::Heading5 => Some(5),
            BlockKind::Heading6 => Some(6),
            _ => None,
        }
    }

    pub fn from_name(name: &str, level: u32) -> Option<Self> {
        Some(match name.trim() {
            "paragraph" => BlockKind::Paragraph,
            "heading" => match level {
                1 => BlockKind::Heading1,
                2 => BlockKind::Heading2,
                3 => BlockKind::Heading3,
                4 => BlockKind::Heading4,
                5 => BlockKind::Heading5,
                _ => BlockKind::Heading6,
            },
            "bulleted_list_item" | "bullet_list" | "bullet" => BlockKind::BulletList,
            "numbered_list_item" | "numbered_list" | "numbered" => BlockKind::NumberedList,
            "todo" | "to_do" => BlockKind::Todo,
            "quote" => BlockKind::Quote,
            "callout" => BlockKind::Callout,
            "code" => BlockKind::Code,
            "divider" => BlockKind::Divider,
            "image" => BlockKind::Image,
            "audio" => BlockKind::Audio,
            "video" => BlockKind::Video,
            "file" => BlockKind::File,
            "table" => BlockKind::Table,
            "math" => BlockKind::Math,
            "diagram" => BlockKind::Diagram,
            "footnote" => BlockKind::Footnote,
            "toggle" => BlockKind::Toggle,
            "columns" | "column_list" => BlockKind::Columns,
            "database_view" | "linked_database" => BlockKind::DatabaseView,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CellAlign {
    #[default]
    Left,
    Center,
    Right,
}

impl CellAlign {
    pub fn name(&self) -> &'static str {
        match self {
            CellAlign::Left => "left",
            CellAlign::Center => "center",
            CellAlign::Right => "right",
        }
    }

    pub fn from_name(name: &str) -> Self {
        match name.trim().to_lowercase().as_str() {
            "center" => CellAlign::Center,
            "right" => CellAlign::Right,
            _ => CellAlign::Left,
        }
    }
}

/// GitHub alert/callout variants (stored on Callout blocks).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CalloutKind {
    #[default]
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl CalloutKind {
    pub fn name(&self) -> &'static str {
        match self {
            CalloutKind::Note => "note",
            CalloutKind::Tip => "tip",
            CalloutKind::Important => "important",
            CalloutKind::Warning => "warning",
            CalloutKind::Caution => "caution",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.trim().to_lowercase().as_str() {
            "note" => CalloutKind::Note,
            "tip" => CalloutKind::Tip,
            "important" => CalloutKind::Important,
            "warning" => CalloutKind::Warning,
            "caution" => CalloutKind::Caution,
            _ => return None,
        })
    }
}

/// Structured data for a Table block: alignments per column and
/// rows of cells, each cell a list of inline spans. Row 0 is the
/// header row.
#[derive(Debug, Clone, PartialEq)]
pub struct TableData {
    pub align: Vec<CellAlign>,
    pub rows: Vec<Vec<Vec<InlineSpan>>>,
}

impl Default for TableData {
    fn default() -> Self {
        Self::default_grid()
    }
}

/// Hard caps for table shape: a crafted table must not be able
/// to amplify a small file into unbounded in-memory cells.
pub const MAX_TABLE_COLS: usize = 4096;
pub const MAX_TABLE_CELLS: usize = 262_144;

impl TableData {
    pub fn default_grid() -> Self {
        Self {
            align: vec![CellAlign::Left, CellAlign::Left],
            rows: vec![vec![Vec::new(), Vec::new()], vec![Vec::new(), Vec::new()]],
        }
    }

    pub fn cols(&self) -> usize {
        self.rows
            .iter()
            .map(|r| r.len())
            .max()
            .unwrap_or(0)
            .max(self.align.len())
    }

    /// Pads alignments/rows so every row has the same column count
    /// covering at least `row`/`col`.
    pub fn ensure_shape(&mut self, row: usize, col: usize) {
        // Belt-and-braces caps: a pathological `align` vector or
        // ragged crafted table must not force every row to pad to
        // its length (see storage DTO truncation, the primary
        // guard). Total cells are capped so a small crafted file
        // cannot amplify into gigabytes of row padding.
        let cols = self
            .cols()
            .max(col.saturating_add(1))
            .clamp(1, MAX_TABLE_COLS);
        let max_rows = (MAX_TABLE_CELLS / cols).max(1);
        let row = row.min(max_rows.saturating_sub(1));
        self.align.resize(cols, CellAlign::Left);
        while self.rows.len() <= row {
            self.rows.push(vec![Vec::new(); cols]);
        }
        for r in &mut self.rows {
            r.resize(cols, Vec::new());
        }
    }

    pub fn normalized(mut self) -> Self {
        // Column count comes from the HEADER row (row 0), never
        // from the widest row: deriving it from the widest row
        // lets one crafted wide row force every row to pad to
        // its width (a ~8 KB file materializing the full cell
        // cap). Legitimate tables are rectangular, so truncating
        // body rows to the header width loses nothing.
        let cols = self
            .rows
            .first()
            .map(|r| r.len())
            .unwrap_or(0)
            .clamp(1, MAX_TABLE_COLS);
        for row in &mut self.rows {
            row.truncate(cols);
        }
        self.align.truncate(cols);
        let max_rows = (MAX_TABLE_CELLS / cols).max(1);
        self.rows.truncate(max_rows);
        self.ensure_shape(0, cols - 1);
        self
    }
}

/// Reference carried by a `BlockKind::DatabaseView` block pointing
/// to a database hosted on another page in the same workspace.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DatabaseRef {
    pub database_id: String,
    pub view_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Block {
    pub id: String,
    pub kind: BlockKind,
    pub level: u32,
    pub checked: bool,
    pub language: Option<String>,
    /// For media kinds (image/audio/video/file): the attachment holding
    /// the actual bytes (see templnote-storage's attachments table).
    pub attachment_id: Option<String>,
    /// Structured grid for Table blocks (None for other kinds).
    pub table: Option<TableData>,
    /// Alert variant for Callout blocks (Note for legacy rows).
    pub callout_kind: CalloutKind,
    /// Collapsed state for Toggle blocks (later phases).
    pub collapsed: bool,
    /// Paragraph alignment (Left unless set via the block menu).
    pub align: BlockAlign,
    /// Per-block font family override (None = global editor font).
    pub font: Option<String>,
    /// Child documents for Columns blocks (one per column);
    /// `None` for every other kind. Columns never nest (a Columns
    /// block's children are ordinary block lists).
    pub columns: Option<Vec<Document>>,
    /// Relative column widths for Columns blocks (fractions,
    /// same length as `columns`); empty elsewhere.
    pub column_weights: Vec<f32>,
    /// Target database reference for `DatabaseView` blocks.
    pub database_ref: Option<DatabaseRef>,
    pub content: Vec<InlineSpan>,
}

impl Block {
    pub fn new(kind: BlockKind, text: &str) -> Self {
        Self {
            id: generate_id(),
            kind,
            level: 0,
            checked: false,
            language: None,
            attachment_id: None,
            table: None,
            callout_kind: CalloutKind::Note,
            collapsed: false,
            align: BlockAlign::Left,
            font: None,
            columns: None,
            column_weights: Vec::new(),
            database_ref: None,
            content: if text.is_empty() {
                Vec::new()
            } else {
                vec![InlineSpan::new(text)]
            },
        }
    }

    /// Fresh block with default metadata and the given content
    /// spans (the one construction every creation site shares;
    /// set `language`/`checked`/`attachment_id` afterwards when
    /// the site needs them).
    pub fn blank(kind: BlockKind, level: u32, content: Vec<InlineSpan>) -> Self {
        Self {
            id: generate_id(),
            kind,
            level,
            checked: false,
            language: None,
            attachment_id: None,
            table: None,
            callout_kind: CalloutKind::Note,
            collapsed: false,
            align: BlockAlign::Left,
            font: None,
            columns: None,
            column_weights: Vec::new(),
            database_ref: None,
            content,
        }
    }

    /// True for database button rows and for blocks consisting solely
    /// of a link to another page: they are non-editable, have no caret,
    /// and are skipped by cursor navigation.
    pub fn is_non_editable_link(&self) -> bool {
        if self.kind == BlockKind::DatabaseView {
            return true;
        }
        if self.content.len() != 1 || self.content[0].text.is_empty() {
            return false;
        }
        matches!(
            self.content[0]
                .link
                .as_deref()
                .map(LinkTarget::parse),
            Some(LinkTarget::Page(_)) | Some(LinkTarget::PageBlock { .. })
        )
    }

    pub fn plain_text(&self) -> String {
        if let Some(table) = &self.table {
            return table
                .rows
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|cell| {
                            cell.iter()
                                .map(|span| span.text.as_str())
                                .collect::<String>()
                        })
                        .collect::<Vec<_>>()
                        .join(" | ")
                })
                .collect::<Vec<_>>()
                .join("\n");
        }
        self.content.iter().map(|s| s.text.as_str()).collect()
    }

    /// Plain text of one table cell (empty for non-table blocks).
    pub fn table_cell_text(&self, row: usize, col: usize) -> String {
        self.table
            .as_ref()
            .and_then(|t| t.rows.get(row))
            .and_then(|r| r.get(col))
            .map(|cell| cell.iter().map(|s| s.text.as_str()).collect())
            .unwrap_or_default()
    }

    /// Equation label for a Math block (`\label{…}` in source, or
    /// the `eq:<label>` language convention used by import/MCP).
    /// Numbering (`(1)`, `(2)`, …) is derived from document order
    /// by `Document::equation_numbers`.
    pub fn equation_label(&self) -> Option<String> {
        if self.kind != BlockKind::Math {
            return None;
        }
        if let Some(rest) = self
            .language
            .as_deref()
            .and_then(|lang| lang.strip_prefix("eq:"))
            && !rest.trim().is_empty()
        {
            return Some(rest.trim().to_owned());
        }
        math_label(&self.plain_text())
    }

    /// Sets (or clears, with `None`/empty) the equation label,
    /// stored in the `eq:<label>` language slot so older files
    /// keep round-tripping through the existing column.
    pub fn set_equation_label(&mut self, label: Option<&str>) {
        if self.kind != BlockKind::Math {
            return;
        }
        self.language = label
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| format!("eq:{l}"));
    }

    /// Every span in the block, including table cells (for
    /// whole-block color/highlight application and menu checks).
    pub fn all_spans(&self) -> Vec<&InlineSpan> {
        let mut out: Vec<&InlineSpan> = self.content.iter().collect();
        if let Some(table) = &self.table {
            for row in &table.rows {
                for cell in row {
                    out.extend(cell.iter());
                }
            }
        }
        out
    }

    pub fn byte_len(&self) -> usize {
        self.content.iter().map(|s| s.text.len()).sum()
    }

    pub fn is_text_empty(&self) -> bool {
        self.byte_len() == 0
    }

    pub fn text_range(&self, start: usize, end: usize) -> String {
        content_text_range(&self.content, start, end)
    }
}

pub fn generate_id() -> String {
    ulid::Ulid::generate().to_string()
}

const MAX_INDENT_LEVEL: u32 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub block_index: usize,
    pub byte_offset: usize,
    /// `Some((container_top_index, column_index))` when the cursor
    /// is inside a Columns block's child document (`block_index`
    /// is then the index within that column); `None` for ordinary
    /// top-level blocks.
    pub column: Option<(usize, usize)>,
}

impl Cursor {
    pub fn new(block_index: usize, byte_offset: usize) -> Self {
        Self {
            block_index,
            byte_offset,
            column: None,
        }
    }

    /// Reading-order key: top-level blocks sort by their index;
    /// a Columns container's children sort at the container's
    /// position, column-major.
    fn order_key(&self) -> (usize, usize, usize, usize) {
        match self.column {
            Some((top, col)) => (top, col + 1, self.block_index, self.byte_offset),
            None => (self.block_index, 0, self.block_index, self.byte_offset),
        }
    }
}

impl PartialOrd for Cursor {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Cursor {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.order_key().cmp(&other.order_key())
    }
}

#[derive(Debug, Clone)]
struct Snapshot {
    blocks: Vec<Block>,
    cursor: Cursor,
    selection_anchor: Option<Cursor>,
    /// Multi-block selection (block ids) at snapshot time, so
    /// undo/redo restores the selection mode the user was in.
    selected_blocks: HashSet<String>,
    /// Estimated retained bytes, computed once at push time
    /// (all owned strings incl. table cells), so stack totals
    /// are O(steps) per push rather than O(steps x document).
    bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Typing,
    /// Consecutive deletions (Backspace/Delete/word-delete) coalesce.
    Deleting,
    /// Consecutive block moves/drag steps coalesce into one undo unit.
    BlockMove,
    Other,
}

const MAX_UNDO_STEPS: usize = 200;
/// Upper bound on the retained size of one undo/redo stack. Snapshots
/// deep-clone the whole document, so on huge documents the step cap
/// alone could retain hundreds of MB; the oldest entries are dropped
/// once the estimated total exceeds this budget (64 MiB).
const MAX_UNDO_BYTES: usize = 64 * 1024 * 1024;

/// Hidden-toggle flags per block list (keyed by column path;
/// None = top-level list), stamped with the document revision.
type HiddenCache = std::collections::HashMap<Option<(usize, usize)>, (u64, Vec<bool>)>;

#[derive(Debug)]
pub struct Document {
    blocks: Vec<Block>,
    cursor: Cursor,
    selection_anchor: Option<Cursor>,
    /// Multi-block selection: ids of whole blocks selected as
    /// units (GUI gutter Ctrl/Shift-click), distinct from the
    /// text range selection above. The two modes are mutually
    /// exclusive — entering one clears the other. Ids (not
    /// indexes) so the selection survives moves and edits; ids
    /// of deleted blocks simply stop resolving.
    selected_blocks: HashSet<String>,
    undo_stack: VecDeque<Snapshot>,
    redo_stack: VecDeque<Snapshot>,
    last_edit_kind: Option<EditKind>,
    revision: u64,
    /// Lazily computed hidden-by-collapsed-toggle flags keyed
    /// by revision (see `is_block_hidden`): navigation queries
    /// this per candidate block, so the ancestor scan runs once
    /// per revision instead of once per query.
    hidden_cache: std::cell::RefCell<HiddenCache>,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

// Manual Clone: the hidden-flag cache is per-instance scratch and
// starts empty on the clone (child column documents clone the
// same way, recursively through Block).
impl Clone for Document {
    fn clone(&self) -> Self {
        Self {
            blocks: self.blocks.clone(),
            cursor: self.cursor,
            selection_anchor: self.selection_anchor,
            selected_blocks: self.selected_blocks.clone(),
            undo_stack: self.undo_stack.clone(),
            redo_stack: self.redo_stack.clone(),
            last_edit_kind: self.last_edit_kind,
            revision: self.revision,
            hidden_cache: std::cell::RefCell::new(std::collections::HashMap::new()),
        }
    }
}

impl Document {
    pub fn new() -> Self {
        Self::from_blocks(vec![Block::new(BlockKind::Paragraph, "")])
    }

    pub fn from_blocks(blocks: Vec<Block>) -> Self {
        Self::from_blocks_with_revision(blocks, 0)
    }

    pub fn from_blocks_with_revision(blocks: Vec<Block>, revision: u64) -> Self {
        let blocks = if blocks.is_empty() {
            vec![Block::new(BlockKind::Paragraph, "")]
        } else {
            blocks
        };
        let mut doc = Self {
            blocks,
            cursor: Cursor {
                block_index: 0,
                column: None,
                byte_offset: 0,
            },
            selection_anchor: None,
            selected_blocks: HashSet::new(),
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            last_edit_kind: None,
            revision,
            hidden_cache: std::cell::RefCell::new(std::collections::HashMap::new()),
        };
        // Normalize crafted/legacy containers (empty columns,
        // <2-column groups) so layout never sees degenerate
        // shapes; then clamp the initial cursor into a real block.
        doc.normalize_columns();
        doc.cursor = doc.clamp_cursor(doc.cursor);
        doc
    }

    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    // ----- column-aware block resolution -------------------------------
    //
    // A cursor addresses a block either at top level
    // (`column: None`, `block_index` = top-level index) or inside
    // one column of a Columns container (`column: Some((top, col))`,
    // `block_index` = index within that column's document).
    // Reading order is column-major: top-level blocks in order,
    // with a container's columns spliced in at its position.

    /// Block list addressed by (top-level index, column): the
    /// top-level list for `None`, a column's list otherwise.
    fn list_at(&self, top: usize, column: Option<usize>) -> Option<&Vec<Block>> {
        match column {
            None => Some(&self.blocks),
            Some(col) => self
                .blocks
                .get(top)?
                .columns
                .as_ref()?
                .get(col)
                .map(|d| &d.blocks),
        }
    }

    fn list_at_mut(&mut self, top: usize, column: Option<usize>) -> Option<&mut Vec<Block>> {
        match column {
            None => Some(&mut self.blocks),
            Some(col) => self
                .blocks
                .get_mut(top)?
                .columns
                .as_mut()?
                .get_mut(col)
                .map(|d| &mut d.blocks),
        }
    }

    /// The block list containing the cursor (falls back to the
    /// top-level list for a stale cursor; `clamp_cursor` keeps
    /// cursors valid at every entry point).
    fn cursor_list(&self) -> &Vec<Block> {
        match self.cursor.column {
            Some((top, _)) => self
                .list_at(top, self.cursor.column.map(|(_, c)| c))
                .unwrap_or(&self.blocks),
            None => &self.blocks,
        }
    }

    fn cursor_list_mut(&mut self) -> &mut Vec<Block> {
        if let Some((top, col)) = self.cursor.column {
            let valid = self
                .blocks
                .get(top)
                .and_then(|b| b.columns.as_ref())
                .and_then(|cols| cols.get(col))
                .is_some();
            if valid {
                return &mut self.blocks[top].columns.as_mut().unwrap()[col].blocks;
            }
        }
        &mut self.blocks
    }

    fn block_at_cursor(&self) -> &Block {
        let list = self.cursor_list();
        &list[self.cursor.block_index.min(list.len().saturating_sub(1))]
    }

    fn block_at_cursor_mut(&mut self) -> &mut Block {
        let idx = self.cursor.block_index;
        let list = self.cursor_list_mut();
        let idx = idx.min(list.len().saturating_sub(1));
        &mut list[idx]
    }

    /// Resolves a path cursor to its block (None for top-level
    /// container blocks addressed without a column, use
    /// `block_at_path` for those).
    pub fn block_at_cursor_path(&self, cursor: &Cursor) -> Option<&Block> {
        let (top, col) = match cursor.column {
            Some(v) => v,
            None => return self.blocks.get(cursor.block_index),
        };
        self.list_at(top, Some(col))?.get(cursor.block_index)
    }

    pub fn block_at_cursor_path_mut(&mut self, cursor: &Cursor) -> Option<&mut Block> {
        let (top, col) = match cursor.column {
            Some(v) => v,
            None => return self.blocks.get_mut(cursor.block_index),
        };
        self.list_at_mut(top, Some(col))?
            .get_mut(cursor.block_index)
    }

    /// Block by explicit path parts (top-level index, optional
    /// column index, index within the list). `column: None` with
    /// any index addresses the top-level list (containers
    /// included) — used by the renderer/GUI/menu layer.
    pub fn block_at_path(&self, top: usize, column: Option<usize>, index: usize) -> Option<&Block> {
        match column {
            None => self.blocks.get(index),
            Some(col) => self.list_at(top, Some(col))?.get(index),
        }
    }

    pub fn block_at_path_mut(
        &mut self,
        top: usize,
        column: Option<usize>,
        index: usize,
    ) -> Option<&mut Block> {
        match column {
            None => self.blocks.get_mut(index),
            Some(col) => self.list_at_mut(top, Some(col))?.get_mut(index),
        }
    }

    /// New cursor in the same list as `like`.
    fn same_list_cursor(&self, like: &Cursor, index: usize, byte_offset: usize) -> Cursor {
        Cursor {
            block_index: index,
            byte_offset,
            column: like.column,
        }
    }

    /// Every text-addressable block in reading order as path
    /// cursors (byte_offset 0): top-level blocks, with a Columns
    /// container expanded to its columns' blocks (column-major).
    /// The container itself has no path (it is not typeable).
    pub fn flat_paths(&self) -> Vec<Cursor> {
        let mut out = Vec::new();
        for (top, block) in self.blocks.iter().enumerate() {
            if block.kind == BlockKind::Columns {
                if let Some(cols) = &block.columns {
                    for (col, doc) in cols.iter().enumerate() {
                        for idx in 0..doc.blocks.len() {
                            out.push(Cursor {
                                block_index: idx,
                                byte_offset: 0,
                                column: Some((top, col)),
                            });
                        }
                    }
                }
            } else {
                out.push(Cursor {
                    block_index: top,
                    byte_offset: 0,
                    column: None,
                });
            }
        }
        out
    }

    /// All blocks in reading order (containers expanded).
    pub fn flat_blocks(&self) -> Vec<&Block> {
        self.flat_paths()
            .iter()
            .filter_map(|p| self.block_at_cursor_path(p))
            .collect()
    }

    /// Position of a cursor's block in reading order.
    fn flat_pos_of(&self, cursor: &Cursor) -> Option<usize> {
        Self::flat_pos_in(&self.flat_paths(), cursor)
    }

    fn flat_pos_in(paths: &[Cursor], cursor: &Cursor) -> Option<usize> {
        paths
            .iter()
            .position(|p| p.block_index == cursor.block_index && p.column == cursor.column)
    }

    /// Prunes empty columns from every container and dissolves
    /// containers left with fewer than two columns (splicing the
    /// surviving column's blocks into the top level). Called at
    /// the end of structural operations that can empty a column.
    /// Sanitizes a container's weights to its column count:
    /// finite positive values kept, others replaced with 1.0.
    fn sanitize_weights(block: &mut Block) {
        let Some(cols) = &block.columns else {
            block.column_weights.clear();
            return;
        };
        let n = cols.len();
        let mut w: Vec<f32> = block
            .column_weights
            .iter()
            .map(|x| if x.is_finite() && *x > 0.0 { *x } else { 1.0 })
            .collect();
        w.truncate(n);
        while w.len() < n {
            w.push(1.0);
        }
        block.column_weights = w;
    }

    fn normalize_columns(&mut self) {
        // Flatten containers nested inside columns (crafted
        // documents only — ops forbid creating them): splice a
        // nested container's columns into its parent column,
        // column-major. Bounded passes keep clone/layout
        // recursion shallow even for adversarial nesting.
        fn splice_deep(blocks: &mut Vec<Block>) -> bool {
            let mut changed = false;
            let mut out: Vec<Block> = Vec::with_capacity(blocks.len());
            for mut b in blocks.drain(..) {
                if b.kind == BlockKind::Columns
                    && let Some(cols) = b.columns.take()
                {
                    changed = true;
                    for doc in cols {
                        out.extend(doc.blocks);
                    }
                } else {
                    out.push(b);
                }
            }
            *blocks = out;
            changed
        }
        for _ in 0..8 {
            let mut changed = false;
            for block in self.blocks.iter_mut() {
                if let Some(cols) = &mut block.columns {
                    for doc in cols.iter_mut() {
                        changed |= splice_deep(&mut doc.blocks);
                    }
                }
            }
            if !changed {
                break;
            }
        }
        let mut i = 0;
        while i < self.blocks.len() {
            if self.blocks[i].kind != BlockKind::Columns {
                i += 1;
                continue;
            }
            let mut cols = self.blocks[i].columns.take().unwrap_or_default();
            // Cap at the product maximum (5): fold excess columns'
            // blocks into the last kept column instead of dropping.
            while cols.len() > 5 {
                let extra = cols.pop().unwrap();
                cols.last_mut().unwrap().blocks.extend(extra.blocks);
            }
            cols.retain(|d| !d.blocks.is_empty());
            if cols.len() >= 2 {
                let block = &mut self.blocks[i];
                block.columns = Some(cols);
                Self::sanitize_weights(block);
                i += 1;
            } else {
                let remaining: Vec<Block> = cols
                    .into_iter()
                    .next()
                    .map(|d| d.blocks)
                    .unwrap_or_else(|| vec![Block::new(BlockKind::Paragraph, "")]);
                let rest = self.blocks.split_off(i + 1);
                self.blocks.truncate(i);
                self.blocks.extend(remaining);
                self.blocks.extend(rest);
            }
        }
    }

    /// Deep clone with fresh ids everywhere (duplicate support).
    fn clone_fresh(block: &Block) -> Block {
        fn fresh(block: &mut Block) {
            block.id = generate_id();
            if let Some(cols) = &mut block.columns {
                for doc in cols.iter_mut() {
                    for child in doc.blocks.iter_mut() {
                        fresh(child);
                    }
                }
            }
        }
        let mut copy = block.clone();
        fresh(&mut copy);
        copy
    }

    pub fn cursor(&self) -> Cursor {
        self.cursor
    }

    /// Monotonic mutation counter (incremented by edits, undo and redo).
    pub fn revision(&self) -> u64 {
        self.revision
    }

    // ----- selection -----------------------------------------------------

    pub fn selection_anchor(&self) -> Option<Cursor> {
        self.selection_anchor
    }

    pub fn selection_range(&self) -> Option<(Cursor, Cursor)> {
        let anchor = self.selection_anchor?;
        if anchor == self.cursor {
            return None;
        }
        Some(if anchor < self.cursor {
            (anchor, self.cursor)
        } else {
            (self.cursor, anchor)
        })
    }

    pub fn has_selection(&self) -> bool {
        self.selection_range().is_some()
    }

    pub fn selected_text(&self) -> String {
        let Some((start, end)) = self.selection_range() else {
            return String::new();
        };
        let paths = self.flat_paths();
        let (Some(sp), Some(ep)) = (self.flat_pos_of(&start), self.flat_pos_of(&end)) else {
            return String::new();
        };
        if sp == ep {
            return self
                .block_at_cursor_path(&start)
                .map(|b| b.text_range(start.byte_offset, end.byte_offset))
                .unwrap_or_default();
        }
        let mut out = String::new();
        if let Some(first) = self.block_at_cursor_path(&start) {
            out.push_str(&first.text_range(start.byte_offset, first.byte_len()));
        }
        for path in &paths[sp + 1..ep] {
            out.push('\n');
            if let Some(block) = self.block_at_cursor_path(path) {
                out.push_str(&block.plain_text());
            }
        }
        out.push('\n');
        if let Some(last) = self.block_at_cursor_path(&end) {
            out.push_str(&last.text_range(0, end.byte_offset));
        }
        out
    }

    pub fn clear_selection(&mut self) {
        self.selection_anchor = None;
        self.selected_blocks.clear();
        self.break_undo_group();
    }

    pub fn select_all(&mut self) {
        self.selected_blocks.clear();
        let paths = self.flat_paths();
        let (Some(first), Some(last)) = (paths.first(), paths.last()) else {
            return;
        };
        self.selection_anchor = Some(Cursor {
            block_index: first.block_index,
            byte_offset: 0,
            column: first.column,
        });
        let last_len = self
            .block_at_cursor_path(last)
            .map(|b| b.byte_len())
            .unwrap_or(0);
        self.cursor = Cursor {
            block_index: last.block_index,
            byte_offset: last_len,
            column: last.column,
        };
        self.break_undo_group();
    }

    pub fn select_word_at_cursor(&mut self) {
        self.selected_blocks.clear();
        let text = self.block_at_cursor().plain_text();
        let offset = self.cursor.byte_offset.min(text.len());
        if text.is_empty() {
            self.selection_anchor = Some(self.cursor);
            return;
        }
        let probe = if offset < text.len() {
            offset
        } else {
            prev_char_boundary(&text, offset)
        };
        let probe_class = char_class(text[probe..].chars().next().unwrap());
        let mut start = offset;
        while start > 0 {
            let prev = prev_char_boundary(&text, start);
            if char_class(text[prev..].chars().next().unwrap()) != probe_class {
                break;
            }
            start = prev;
        }
        let mut end = offset;
        while end < text.len() {
            if char_class(text[end..].chars().next().unwrap()) != probe_class {
                break;
            }
            end = next_char_boundary(&text, end);
        }
        self.selection_anchor =
            Some(self.same_list_cursor(&self.cursor, self.cursor.block_index, start));
        self.cursor = self.same_list_cursor(&self.cursor, self.cursor.block_index, end);
        self.break_undo_group();
    }

    pub fn place_cursor(&mut self, cursor: Cursor, extend: bool) {
        let mut clamped = self.clamp_cursor(cursor);
        // Jumping to a block hidden inside a collapsed toggle
        // expands the toggle(s) so the caret stays visible.
        let mut expanded_any = false;
        while let Some(toggle_path) = self.hidden_toggle_ancestor_path(&clamped) {
            if let Some(block) = self.block_at_cursor_path_mut(&toggle_path) {
                block.collapsed = false;
            }
            expanded_any = true;
        }
        if expanded_any {
            // Direct mutation bypasses begin_edit/revision, so
            // drop the cached hidden flags explicitly.
            self.hidden_cache.borrow_mut().clear();
        }
        if let Some(block) = self.block_at_cursor_path(&clamped) {
            clamped.byte_offset = clamp_offset_to_boundary(block, clamped.byte_offset);
        }
        self.prepare_move(extend);
        self.cursor = clamped;
    }

    /// Index of the innermost collapsed Toggle hiding `idx`, if any.
    /// Toggle children are the following blocks with greater level.
    /// Path of the innermost collapsed Toggle hiding the cursor's
    /// block (searches within the cursor's own list).
    pub fn hidden_toggle_ancestor_path(&self, cursor: &Cursor) -> Option<Cursor> {
        let (top, col) = match cursor.column {
            Some(v) => v,
            None => (cursor.block_index, 0),
        };
        let list = self.list_at(top, cursor.column.map(|(_, c)| c))?;
        let idx = cursor.block_index.min(list.len().saturating_sub(1));
        let mut stack: Vec<(u32, bool, usize)> = Vec::new();
        for (i, block) in list.iter().enumerate().take(idx + 1) {
            while matches!(stack.last(), Some(&(lvl, _, _)) if lvl >= block.level) {
                stack.pop();
            }
            if i == idx {
                return stack
                    .iter()
                    .rev()
                    .find(|(_, collapsed, _)| *collapsed)
                    .map(|(_, _, ti)| self.same_list_cursor(cursor, *ti, 0));
            }
            if block.kind == BlockKind::Toggle {
                stack.push((block.level, block.collapsed, i));
            }
        }
        let _ = col;
        None
    }

    /// Single-pass hidden flags for a block list (stack of toggle
    /// ancestors by level — same semantics as
    /// `hidden_toggle_ancestor_path`, computed for all at once).
    fn compute_hidden_flags(list: &[Block]) -> Vec<bool> {
        let mut flags = vec![false; list.len()];
        let mut stack: Vec<(u32, bool)> = Vec::new();
        for (i, block) in list.iter().enumerate() {
            while matches!(stack.last(), Some(&(lvl, _)) if lvl >= block.level) {
                stack.pop();
            }
            flags[i] = stack.iter().any(|&(_, collapsed)| collapsed);
            if block.kind == BlockKind::Toggle {
                stack.push((block.level, block.collapsed));
            }
        }
        flags
    }

    pub fn is_block_hidden(&self, idx: usize) -> bool {
        self.is_block_hidden_path(&Cursor::new(idx, 0))
    }

    /// Whether the cursor's block is hidden inside a collapsed
    /// Toggle (top-level uses the revision cache; column lists
    /// compute directly — they are small).
    pub fn is_block_hidden_path(&self, cursor: &Cursor) -> bool {
        // Cached per list (top-level or a specific column) keyed
        // by revision: scanning across many hidden blocks in a
        // column must not recompute flags per candidate.
        let list: &[Block] = match cursor.column {
            Some((top, col)) => match self.list_at(top, Some(col)) {
                Some(list) => list,
                None => return false,
            },
            None => &self.blocks,
        };
        let revision = self.revision;
        {
            let cache = self.hidden_cache.borrow();
            if let Some((rev, flags)) = cache.get(&cursor.column)
                && *rev == revision
            {
                return flags.get(cursor.block_index).copied().unwrap_or(false);
            }
        }
        let flags = Self::compute_hidden_flags(list);
        let hidden = flags.get(cursor.block_index).copied().unwrap_or(false);
        self.hidden_cache
            .borrow_mut()
            .insert(cursor.column, (revision, flags));
        hidden
    }

    pub fn set_cursor(&mut self, block_index: usize, byte_offset: usize) {
        self.place_cursor(Cursor::new(block_index, byte_offset), false);
    }

    fn clamp_cursor(&self, cursor: Cursor) -> Cursor {
        let clamped = self.clamp_cursor_raw(cursor);
        if self
            .block_at_cursor_path(&clamped)
            .is_some_and(|b| b.is_non_editable_link())
            && let Some(alt) = self.nearest_editable_cursor(&clamped)
        {
            return alt;
        }
        clamped
    }

    fn clamp_cursor_raw(&self, cursor: Cursor) -> Cursor {
        if let Some((top, col)) = cursor.column {
            let container_ok = self
                .blocks
                .get(top)
                .is_some_and(|b| b.kind == BlockKind::Columns && b.columns.is_some());
            if !container_ok {
                return self.clamp_cursor(Cursor {
                    block_index: top,
                    byte_offset: cursor.byte_offset,
                    column: None,
                });
            }
            let cols = self.blocks[top].columns.as_ref().unwrap();
            let col = col.min(cols.len().saturating_sub(1));
            if let Some(list) = self.list_at(top, Some(col))
                && !list.is_empty()
            {
                let idx = cursor.block_index.min(list.len() - 1);
                let byte = clamp_offset_to_boundary(&list[idx], cursor.byte_offset);
                return Cursor {
                    block_index: idx,
                    byte_offset: byte,
                    column: Some((top, col)),
                };
            }
            // Empty column slot: fall back to the first flat block.
            let paths = self.flat_paths();
            return paths.first().copied().unwrap_or(Cursor::new(0, 0));
        }
        let block_index = cursor.block_index.min(self.blocks.len() - 1);
        if self.blocks[block_index].kind == BlockKind::Columns {
            // Containers are not typeable: redirect into their
            // first non-empty column's first block (or the nearest
            // flat block when the container is degenerate).
            if let Some(cols) = &self.blocks[block_index].columns {
                for (c, doc) in cols.iter().enumerate() {
                    if !doc.blocks.is_empty() {
                        return Cursor {
                            block_index: 0,
                            byte_offset: 0,
                            column: Some((block_index, c)),
                        };
                    }
                }
            }
            let paths = self.flat_paths();
            if let Some(p) = paths.first() {
                let mut c = *p;
                c.byte_offset = 0;
                return c;
            }
        }
        Cursor {
            block_index,
            byte_offset: clamp_offset_to_boundary(&self.blocks[block_index], cursor.byte_offset),
            column: None,
        }
    }

    fn prepare_move(&mut self, extend: bool) {
        // Any caret move (click, arrow, drag-select) leaves
        // multi-block mode: the text caret/range owns the UI again.
        self.selected_blocks.clear();
        if extend {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.cursor);
            }
        } else {
            self.selection_anchor = None;
        }
        self.break_undo_group();
    }

    // ----- undo / redo -----------------------------------------------------

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            blocks: self.blocks.clone(),
            cursor: self.cursor,
            selection_anchor: self.selection_anchor,
            selected_blocks: self.selected_blocks.clone(),
            bytes: 0,
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.blocks = snapshot.blocks;
        self.cursor = self.clamp_cursor(snapshot.cursor);
        self.selection_anchor = snapshot.selection_anchor;
        self.selected_blocks = snapshot.selected_blocks;
        self.last_edit_kind = None;
    }

    fn break_undo_group(&mut self) {
        self.last_edit_kind = None;
    }

    fn push_snapshot(stack: &mut VecDeque<Snapshot>, mut snapshot: Snapshot) {
        // Count *all* owned strings — inline content, table cell
        // contents (table blocks have empty `content`, so the old
        // estimator reported ~96 bytes for megabyte tables and
        // the byte cap never engaged), footnotes, links, ids and
        // optional fields. Computed once here and cached on the
        // snapshot, so stack totals stay O(steps) per push.
        fn span_bytes(span: &InlineSpan) -> usize {
            48 + span.text.len()
                + span.link.as_deref().map_or(0, str::len)
                + span.footnote.as_deref().map_or(0, str::len)
        }
        fn block_bytes(block: &Block) -> usize {
            let mut bytes = 96
                + block.id.len()
                + block.language.as_deref().map_or(0, str::len)
                + block.attachment_id.as_deref().map_or(0, str::len)
                + block.font.as_deref().map_or(0, str::len)
                + block.column_weights.len() * 4
                + block.content.iter().map(span_bytes).sum::<usize>();
            if let Some(table) = &block.table {
                bytes += table.align.len() * 8;
                bytes += table
                    .rows
                    .iter()
                    .flat_map(|row| row.iter())
                    .map(|cell| cell.iter().map(span_bytes).sum::<usize>())
                    .sum::<usize>();
            }
            if let Some(cols) = &block.columns {
                for doc in cols {
                    bytes += doc.blocks().iter().map(block_bytes).sum::<usize>();
                }
            }
            bytes
        }
        fn snapshot_bytes(snapshot: &Snapshot) -> usize {
            snapshot.blocks.iter().map(block_bytes).sum()
        }
        snapshot.bytes = snapshot_bytes(&snapshot);
        stack.push_back(snapshot);
        while stack.len() > MAX_UNDO_STEPS {
            stack.pop_front();
        }
        let mut total: usize = stack.iter().map(|s| s.bytes).sum();
        while total > MAX_UNDO_BYTES && stack.len() > 1 {
            let old = stack.pop_front().expect("len > 1 checked");
            total -= old.bytes;
        }
    }

    fn begin_edit(&mut self, kind: EditKind) {
        let coalesce = self.last_edit_kind == Some(kind)
            && matches!(
                kind,
                EditKind::Typing | EditKind::Deleting | EditKind::BlockMove
            )
            && !self.has_selection();
        if !coalesce {
            let snapshot = self.snapshot();
            Self::push_snapshot(&mut self.undo_stack, snapshot);
            self.redo_stack.clear();
        }
        self.last_edit_kind = Some(kind);
        self.revision += 1;
    }

    pub fn undo(&mut self) -> bool {
        let Some(snapshot) = self.undo_stack.pop_back() else {
            return false;
        };
        let current = self.snapshot();
        Self::push_snapshot(&mut self.redo_stack, current);
        self.restore(snapshot);
        self.revision += 1;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(snapshot) = self.redo_stack.pop_back() else {
            return false;
        };
        let current = self.snapshot();
        Self::push_snapshot(&mut self.undo_stack, current);
        self.restore(snapshot);
        self.revision += 1;
        true
    }

    // ----- editing ---------------------------------------------------------

    pub fn insert_char(&mut self, ch: char) {
        if self.block_at_cursor().is_non_editable_link() {
            if ch == '\n' {
                self.press_enter();
            }
            return;
        }
        match ch {
            '\n' => self.press_enter(),
            '\r' => {}
            _ => {
                let mut buf = [0u8; 4];
                let s = ch.encode_utf8(&mut buf).to_owned();
                self.insert_segment(&s, EditKind::Typing);
                // Markdown block shortcuts trigger on the completing char.
                if matches!(ch, ' ' | '-' | '`') && self.try_block_markdown_shortcut() {
                    // Block converted; no inline transform applies.
                } else if matches!(ch, '*' | '`' | '~' | '=' | '}' | ')') {
                    self.try_inline_markdown_transform();
                }
            }
        }
    }

    pub fn insert_str(&mut self, s: &str) {
        if self.block_at_cursor().is_non_editable_link() {
            return;
        }
        if s.contains('\n') || s.contains('\r') {
            self.insert_text(s);
        } else {
            self.insert_segment(s, EditKind::Typing);
        }
    }

    /// Inserts spaces to the next multiple-of-4 tab stop (its own undo
    /// step; mid-text Tab behaviour).
    pub fn insert_tab(&mut self) {
        let block = self.block_at_cursor();
        let before = block.text_range(0, self.cursor.byte_offset);
        let column = before
            .rsplit('\n')
            .next()
            .unwrap_or_default()
            .graphemes(true)
            .count();
        let spaces = 4 - (column % 4);
        let padding = " ".repeat(spaces);
        self.insert_segment(&padding, EditKind::Other);
    }

    /// Tab: indents the touched blocks, or inserts spaces mid-text/code.
    pub fn press_tab(&mut self) {
        let (kind, offset) = {
            let block = self.block_at_cursor();
            (block.kind, self.cursor.byte_offset)
        };
        let indentable = matches!(
            kind,
            BlockKind::Paragraph
                | BlockKind::BulletList
                | BlockKind::NumberedList
                | BlockKind::Todo
                | BlockKind::Quote
                | BlockKind::Callout
        );
        if indentable && (offset == 0 || !matches!(kind, BlockKind::Paragraph)) {
            self.indent();
        } else {
            self.insert_tab();
        }
    }

    pub fn indent(&mut self) {
        let range = self.touched_block_paths();
        if range
            .iter()
            .filter(|p| {
                self.block_at_cursor_path(p)
                    .is_some_and(|b| is_indentable(b.kind))
            })
            .all(|p| self.block_at_cursor_path(p).unwrap().level >= MAX_INDENT_LEVEL)
        {
            return;
        }
        self.begin_edit(EditKind::Other);
        for p in range {
            let block = self.block_at_cursor_path_mut(&p).unwrap();
            if is_indentable(block.kind) {
                block.level = (block.level + 1).min(MAX_INDENT_LEVEL);
            }
        }
    }

    /// Replaces the inline content of multiple blocks as a single undoable edit.
    pub fn replace_blocks_content(&mut self, updates: Vec<(Cursor, Vec<InlineSpan>)>) {
        if updates.is_empty() {
            return;
        }
        self.begin_edit(EditKind::Other);
        for (path, content) in updates {
            if let Some(block) = self.block_at_cursor_path_mut(&path) {
                block.content = content;
            }
        }
        self.cursor = self.clamp_cursor(self.cursor);
    }

    pub fn outdent(&mut self) {
        let range: Vec<Cursor> = self
            .touched_block_paths()
            .into_iter()
            .filter(|p| {
                self.block_at_cursor_path(p)
                    .is_some_and(|b| is_indentable(b.kind))
            })
            .collect();
        if range
            .iter()
            .all(|p| self.block_at_cursor_path(p).unwrap().level == 0)
        {
            return;
        }
        self.begin_edit(EditKind::Other);
        for p in range {
            let block = self.block_at_cursor_path_mut(&p).unwrap();
            block.level = block.level.saturating_sub(1);
        }
    }

    fn touched_block_paths(&self) -> Vec<Cursor> {
        let paths = self.flat_paths();
        match self.selection_range() {
            Some((start, end)) => {
                let (Some(sp), Some(ep)) = (self.flat_pos_of(&start), self.flat_pos_of(&end))
                else {
                    return vec![self.cursor];
                };
                paths[sp..=ep].to_vec()
            }
            None => vec![self.cursor],
        }
    }

    /// Pastes possibly multi-line text. Inline Markdown in the pasted text
    /// is parsed into formatted segments.
    pub fn insert_text(&mut self, text: &str) {
        self.cursor = self.clamp_cursor(self.cursor);
        if self.block_at_cursor().is_non_editable_link() {
            return;
        }
        let normalized: String = text.replace("\r\n", "\n").replace('\r', "\n");
        if normalized.is_empty() {
            return;
        }
        // Typing/pasting exits multi-block mode (snapshot taken
        // by begin_edit still holds the old selection for undo).
        self.selected_blocks.clear();
        self.begin_edit(EditKind::Other);
        if let Some(range) = self.selection_range() {
            self.delete_range_internal(range);
        }
        self.convert_current_nontextual();
        // Source blocks (Code/Math/Diagram) take the whole text
        // verbatim as embedded newlines in the current block —
        // Markdown-parsing or splitting per line would mangle
        // source (and contradicts Enter, which inserts in-block
        // newlines for these kinds).
        if matches!(
            self.block_at_cursor().kind,
            BlockKind::Code | BlockKind::Math | BlockKind::Diagram
        ) {
            let cursor = self.cursor;
            let block = self.block_at_cursor_mut();
            insert_spans_into_content(
                &mut block.content,
                cursor.byte_offset,
                vec![InlineSpan::new(&normalized)],
            );
            self.cursor.byte_offset += normalized.len();
            self.selection_anchor = None;
            return;
        }
        let mut parts = normalized.split('\n');
        let first = parts.next().unwrap_or_default();
        let first_spans = parse_inline_markdown(first);
        let first_len: usize = first_spans.iter().map(|s| s.text.len()).sum();
        {
            let cursor = self.cursor;
            let block = self.block_at_cursor_mut();
            insert_spans_into_content(&mut block.content, cursor.byte_offset, first_spans);
            self.cursor.byte_offset += first_len;
        }
        for part in parts {
            let part_spans = parse_inline_markdown(part);
            let part_len: usize = part_spans.iter().map(|s| s.text.len()).sum();
            // Split at the cursor and prepend this line to the remainder.
            // Subsequent blocks follow Enter semantics: headings
            // and toggles continue as paragraphs (level 0 for
            // headings, whose level lives in the kind).
            let (kind, level, language) = {
                let b = self.block_at_cursor();
                match b.kind {
                    BlockKind::Heading1
                    | BlockKind::Heading2
                    | BlockKind::Heading3
                    | BlockKind::Heading4
                    | BlockKind::Heading5
                    | BlockKind::Heading6 => (BlockKind::Paragraph, 0, None),
                    BlockKind::Toggle => (BlockKind::Paragraph, b.level, None),
                    k => (k, b.level, b.language.clone()),
                }
            };
            let idx = self.cursor.block_index;
            let (left, right) =
                split_content(&self.cursor_list()[idx].content, self.cursor.byte_offset);
            self.cursor_list_mut()[idx].content = left;
            let mut new_content = part_spans;
            new_content.extend(right);
            // Paste-created blocks start from defaults, like Enter.
            let mut new_block = Block::blank(kind, level, new_content);
            new_block.language = language;
            self.cursor.block_index += 1;
            self.cursor.byte_offset = part_len;
            let at = self.cursor.block_index;
            self.cursor_list_mut().insert(at, new_block);
        }
        self.selection_anchor = None;
    }

    /// Typing/pasting into a non-textual block (divider/media) converts
    /// it to a paragraph first, so the text goes somewhere visible
    /// instead of into a block that never renders its content.
    fn convert_current_nontextual(&mut self) {
        if is_nontextual(self.block_at_cursor().kind) {
            let block = self.block_at_cursor_mut();
            block.kind = BlockKind::Paragraph;
            block.level = 0;
            block.checked = false;
            block.language = None;
            block.attachment_id = None;
            self.cursor.byte_offset = 0;
        }
    }

    fn insert_segment(&mut self, s: &str, kind: EditKind) {
        if self.block_at_cursor().is_non_editable_link() {
            return;
        }
        self.cursor = self.clamp_cursor(self.cursor);
        if s.is_empty() {
            return;
        }
        self.selected_blocks.clear();
        self.begin_edit(kind);
        if let Some(range) = self.selection_range() {
            self.delete_range_internal(range);
        }
        self.convert_current_nontextual();
        let cursor = self.cursor;
        let block = self.block_at_cursor_mut();
        insert_into_content(&mut block.content, cursor.byte_offset, s);
        self.cursor.byte_offset += s.len();
        self.selection_anchor = None;
    }

    /// Enter key. Splits the block at the caret (the caret lands in the
    /// new block below), with two exceptions: in a code block mid-text
    /// Enter inserts an in-block newline, and at the very end of a code
    /// block it exits the block (moving into the existing next block, or
    /// creating a paragraph below when the code block is last).
    pub fn press_enter(&mut self) {
        self.press_enter_inner(false);
    }

    /// Shift+Enter key. In the multi-line-capable kinds (paragraph,
    /// quote, code) this inserts a newline inside the block instead of
    /// splitting it; in all other kinds it behaves exactly like Enter.
    pub fn press_shift_enter(&mut self) {
        self.press_enter_inner(true);
    }

    fn insert_in_block_newline(&mut self) {
        let cursor = self.cursor;
        let block = self.block_at_cursor_mut();
        insert_into_content(&mut block.content, cursor.byte_offset, "\n");
        self.cursor.byte_offset += 1;
        self.selection_anchor = None;
    }

    fn press_enter_inner(&mut self, soft: bool) {
        self.selected_blocks.clear();
        self.begin_edit(EditKind::Other);
        if let Some(range) = self.selection_range() {
            self.delete_range_internal(range);
        }
        let idx = self.cursor.block_index;
        let (kind, level) = {
            let block = self.block_at_cursor();
            (block.kind, block.level)
        };
        if self.block_at_cursor().is_non_editable_link() {
            // Link blocks are non-editable: Enter writes into a
            // fresh paragraph below instead of splitting the block.
            self.cursor_list_mut()
                .insert(idx + 1, Block::new(BlockKind::Paragraph, ""));
            self.cursor = self.same_list_cursor(&self.cursor, idx + 1, 0);
            self.selection_anchor = None;
            return;
        }
        match kind {
            // Shift+Enter: soft newline inside multi-line-capable blocks.
            _ if soft
                && matches!(
                    kind,
                    BlockKind::Paragraph
                        | BlockKind::Quote
                        | BlockKind::Callout
                        | BlockKind::Code
                        | BlockKind::Math
                        | BlockKind::Diagram
                ) =>
            {
                self.insert_in_block_newline();
            }
            BlockKind::Code => {
                let at_end = self.cursor.byte_offset >= self.block_at_cursor().byte_len();
                if at_end {
                    // Exit the code block: into the next block in the
                    // same list (column), or a fresh paragraph there
                    // when the code block is last in its list.
                    if idx + 1 < self.cursor_list().len() {
                        self.cursor = self.same_list_cursor(&self.cursor, idx + 1, 0);
                    } else {
                        self.cursor_list_mut()
                            .insert(idx + 1, Block::new(BlockKind::Paragraph, ""));
                        self.cursor = self.same_list_cursor(&self.cursor, idx + 1, 0);
                    }
                    self.selection_anchor = None;
                } else {
                    self.insert_in_block_newline();
                }
            }
            BlockKind::Divider => {
                let new_block = Block::new(BlockKind::Paragraph, "");
                self.cursor_list_mut().insert(idx + 1, new_block);
                self.cursor = self.same_list_cursor(&self.cursor, idx + 1, 0);
                self.selection_anchor = None;
            }
            BlockKind::BulletList
            | BlockKind::NumberedList
            | BlockKind::Todo
            | BlockKind::Quote
            | BlockKind::Callout
                if self.block_at_cursor().is_text_empty() =>
            {
                let block = &mut self.cursor_list_mut()[idx];
                block.kind = BlockKind::Paragraph;
                block.level = 0;
                block.checked = false;
                block.language = None;
                // Empty block converting out of a list/quote kind
                // also drops its block-level formatting.
                block.align = BlockAlign::Left;
                block.font = None;
                self.cursor.byte_offset = 0;
                self.selection_anchor = None;
            }
            BlockKind::Heading1
            | BlockKind::Heading2
            | BlockKind::Heading3
            | BlockKind::Heading4
            | BlockKind::Heading5
            | BlockKind::Heading6 => {
                self.split_block_inner(BlockKind::Paragraph, 0, false, None);
            }
            BlockKind::BulletList | BlockKind::NumberedList => {
                self.split_block_inner(kind, level, false, None);
            }
            BlockKind::Todo => {
                self.split_block_inner(BlockKind::Todo, level, false, None);
            }
            BlockKind::Toggle => {
                self.split_block_inner(BlockKind::Paragraph, level + 1, false, None);
            }
            BlockKind::Quote | BlockKind::Callout => {
                self.split_block_inner(kind, level, false, None);
            }
            BlockKind::Image
            | BlockKind::Audio
            | BlockKind::Video
            | BlockKind::File
            | BlockKind::Table
            | BlockKind::Math
            | BlockKind::Diagram
            | BlockKind::Footnote
            | BlockKind::Columns
            | BlockKind::DatabaseView
            | BlockKind::Paragraph => {
                self.split_block_inner(BlockKind::Paragraph, level, false, None);
            }
        }
    }

    /// Physical split at the cursor (the new block inherits the kind).
    pub fn split_block(&mut self) {
        self.begin_edit(EditKind::Other);
        if let Some(range) = self.selection_range() {
            self.delete_range_internal(range);
        }
        if self.block_at_cursor().is_non_editable_link() {
            let idx = self.cursor.block_index;
            self.cursor_list_mut()
                .insert(idx + 1, Block::new(BlockKind::Paragraph, ""));
            self.cursor = self.same_list_cursor(&self.cursor, idx + 1, 0);
            self.selection_anchor = None;
            return;
        }
        let (kind, level, checked, language) = {
            let block = self.block_at_cursor();
            (
                block.kind,
                block.level,
                if block.kind == BlockKind::Todo {
                    false
                } else {
                    block.checked
                },
                block.language.clone(),
            )
        };
        self.split_block_inner(kind, level, checked, language);
    }

    fn split_block_inner(
        &mut self,
        new_kind: BlockKind,
        new_level: u32,
        new_checked: bool,
        new_language: Option<String>,
    ) {
        self.cursor = self.clamp_cursor(self.cursor);
        let idx = self.cursor.block_index;
        let offset = self.cursor.byte_offset;
        let (left, right) = split_content(&self.cursor_list()[idx].content, offset);
        self.cursor_list_mut()[idx].content = left;
        // The new block starts from defaults (Left + global font);
        // the original block keeps its formatting, and text moved
        // into the new block keeps its inline span styles.
        let mut new_block = Block::blank(new_kind, new_level, right);
        new_block.checked = new_checked;
        new_block.language = new_language;
        self.cursor_list_mut().insert(idx + 1, new_block);
        self.cursor = self.same_list_cursor(&self.cursor, idx + 1, 0);
        self.selection_anchor = None;
    }

    pub fn backspace(&mut self) {
        self.selected_blocks.clear();
        if self.block_at_cursor().is_non_editable_link() {
            return;
        }
        if let Some(range) = self.selection_range() {
            self.begin_edit(EditKind::Deleting);
            self.delete_range_internal(range);
            return;
        }
        if self.cursor.byte_offset == 0 {
            if self.block_at_cursor().is_non_editable_link() {
                return;
            }
            match self.block_at_cursor().kind {
                // Indented list/quote: outdent one level first.
                BlockKind::BulletList
                | BlockKind::NumberedList
                | BlockKind::Todo
                | BlockKind::Quote
                | BlockKind::Callout
                    if self.block_at_cursor().level > 0 =>
                {
                    self.begin_edit(EditKind::Other);
                    self.block_at_cursor_mut().level -= 1;
                    return;
                }
                // Typed blocks convert back to a paragraph in place.
                BlockKind::Heading1
                | BlockKind::Heading6
                | BlockKind::Heading2
                | BlockKind::Heading3
                | BlockKind::Heading4
                | BlockKind::Heading5
                | BlockKind::BulletList
                | BlockKind::NumberedList
                | BlockKind::Todo
                | BlockKind::Quote
                | BlockKind::Callout
                | BlockKind::Code
                | BlockKind::Divider
                | BlockKind::Table
                | BlockKind::Math
                | BlockKind::Diagram
                | BlockKind::Footnote
                | BlockKind::Toggle
                | BlockKind::Columns
                | BlockKind::DatabaseView => {
                    self.begin_edit(EditKind::Other);
                    let block = self.block_at_cursor_mut();
                    block.kind = BlockKind::Paragraph;
                    block.level = 0;
                    block.checked = false;
                    block.language = None;
                    block.attachment_id = None;
                    block.table = None;
                    block.columns = None;
                    block.column_weights.clear();
                    block.database_ref = None;
                    block.collapsed = false;
                    // Converting back to a plain paragraph also
                    // drops block-level formatting.
                    block.align = BlockAlign::Left;
                    block.font = None;
                    self.selection_anchor = None;
                    return;
                }
                // Media blocks are deleted outright (a sole block
                // converts instead, keeping the document non-empty).
                BlockKind::Image | BlockKind::Audio | BlockKind::Video | BlockKind::File => {
                    self.begin_edit(EditKind::Other);
                    self.delete_media_block_at_cursor();
                    return;
                }
                BlockKind::Paragraph => {
                    if self.flat_pos_of(&self.cursor) == Some(0) {
                        return;
                    }
                }
            }
        }
        self.begin_edit(EditKind::Deleting);
        self.backspace_inner();
    }

    /// Deletes the media block at the cursor (or converts it to a
    /// paragraph when it is the document's only block). Caller
    /// handles undo/edit bookkeeping.
    fn delete_media_block_at_cursor(&mut self) {
        let paths = self.flat_paths();
        let Some(pos) = self.flat_pos_of(&self.cursor) else {
            return;
        };
        if paths.len() == 1 {
            let block = self.block_at_cursor_mut();
            block.kind = BlockKind::Paragraph;
            block.attachment_id = None;
        } else {
            let target = self.cursor;
            self.remove_block_at_path(&target);
            self.normalize_columns();
            let paths2 = self.flat_paths();
            if paths2.is_empty() {
                self.blocks.push(Block::new(BlockKind::Paragraph, ""));
            } else {
                let pick = if pos > 0 { pos - 1 } else { 0 };
                let pick = pick.min(paths2.len() - 1);
                let mut c = paths2[pick];
                c.byte_offset = if pos > 0 {
                    self.block_at_cursor_path(&c)
                        .map(|b| b.byte_len())
                        .unwrap_or(0)
                } else {
                    0
                };
                self.cursor = c;
            }
        }
        self.selection_anchor = None;
    }

    /// Removes the block at a path cursor from its list.
    fn remove_block_at_path(&mut self, path: &Cursor) {
        match path.column {
            None => {
                if path.block_index < self.blocks.len() {
                    self.blocks.remove(path.block_index);
                }
            }
            Some((top, col)) => {
                if let Some(list) = self.list_at_mut(top, Some(col))
                    && path.block_index < list.len()
                {
                    list.remove(path.block_index);
                }
            }
        }
    }

    /// When a block's content has been fully deleted, its
    /// block-level formatting resets to defaults (Left + global
    /// font) — mirroring span colors/highlight, which vanish with
    /// the text. Callers must have begun an edit, so undo restores
    /// text and formatting together. Table blocks keep their data
    /// outside `content`, so they are exempt.
    fn reset_format_if_empty_path(&mut self, path: &Cursor) {
        let Some(block) = self.block_at_cursor_path_mut(path) else {
            return;
        };
        if block.table.is_some() || block.byte_len() > 0 {
            return;
        }
        block.align = BlockAlign::Left;
        block.font = None;
    }

    fn backspace_inner(&mut self) {
        self.cursor = self.clamp_cursor(self.cursor);
        let cursor = self.cursor;
        let idx = cursor.block_index;
        let offset = cursor.byte_offset;
        if offset > 0 {
            let prev = prev_offset_in_block(self.block_at_cursor(), offset);
            delete_content_range(&mut self.block_at_cursor_mut().content, prev..offset);
            self.cursor.byte_offset = prev;
            let now = self.cursor;
            self.reset_format_if_empty_path(&now);
            self.selection_anchor = None;
            return;
        }
        // At a block start: merge within the same list; across
        // lists jump (or merge up out of column 0, see below).
        let paths = self.flat_paths();
        let Some(pos) = self.flat_pos_of(&cursor) else {
            return;
        };
        if pos == 0 {
            self.selection_anchor = None;
            return;
        }
        let prev_path = paths[pos - 1];
        // A database button is never merged into or removed by
        // backspacing from the following block.
        if self
            .block_at_cursor_path(&prev_path)
            .is_some_and(|b| b.is_non_editable_link())
        {
            return;
        }
        if prev_path.column == cursor.column {
            // Same list: merge into the previous block (or remove
            // a nontextual previous block, as before).
            let mut join_offset = 0usize;
            let mut removed_prev = false;
            {
                let list = self.cursor_list_mut();
                if is_nontextual(list[idx - 1].kind) {
                    list.remove(idx - 1);
                    removed_prev = true;
                } else {
                    let current = list.remove(idx);
                    join_offset = list[idx - 1].byte_len();
                    let mut merged = std::mem::take(&mut list[idx - 1].content);
                    merged.extend(current.content);
                    normalize_spans(&mut merged);
                    list[idx - 1].content = merged;
                }
            }
            self.cursor =
                self.same_list_cursor(&cursor, idx - 1, if removed_prev { 0 } else { join_offset });
            let now = self.cursor;
            self.reset_format_if_empty_path(&now);
            self.selection_anchor = None;
            return;
        }
        match cursor.column {
            // Start of a right-hand column: jump to the end of the
            // previous column's last block (no cross-column merge).
            Some((_, col)) if col > 0 => {
                let end = self
                    .block_at_cursor_path(&prev_path)
                    .map(|b| b.byte_len())
                    .unwrap_or(0);
                self.cursor = Cursor {
                    block_index: prev_path.block_index,
                    byte_offset: end,
                    column: prev_path.column,
                };
            }
            // Start of column 0: merge up into the block above the
            // container when that block is a plain top-level block;
            // otherwise (previous container) jump to its end.
            Some((top, 0)) => {
                if prev_path.column.is_none()
                    && self.blocks[prev_path.block_index].is_non_editable_link()
                {
                    self.cursor = Cursor {
                        block_index: prev_path.block_index,
                        byte_offset: 0,
                        column: None,
                    };
                    return;
                }
                if prev_path.column.is_none() {
                    let current = {
                        let list = self.cursor_list_mut();
                        let cur = list.remove(idx);
                        // Keep the column alive with a placeholder
                        // block: only explicit Remove-column (or
                        // normalize after structural deletes) may
                        // delete a column's structure.
                        if list.is_empty() {
                            list.push(Block::new(BlockKind::Paragraph, ""));
                        }
                        cur
                    };
                    let join_offset = self.blocks[prev_path.block_index].byte_len();
                    let mut merged =
                        std::mem::take(&mut self.blocks[prev_path.block_index].content);
                    merged.extend(current.content);
                    normalize_spans(&mut merged);
                    self.blocks[prev_path.block_index].content = merged;
                    self.cursor = Cursor {
                        block_index: prev_path.block_index,
                        byte_offset: join_offset,
                        column: None,
                    };
                    let now = self.cursor;
                    self.reset_format_if_empty_path(&now);
                    let _ = top;
                    self.normalize_columns();
                    self.cursor = self.clamp_cursor(self.cursor);
                } else {
                    let end = self
                        .block_at_cursor_path(&prev_path)
                        .map(|b| b.byte_len())
                        .unwrap_or(0);
                    self.cursor = Cursor {
                        block_index: prev_path.block_index,
                        byte_offset: end,
                        column: prev_path.column,
                    };
                }
            }
            // Top-level block right below a container: jump into
            // the container's last block end (no merge down).
            _ => {
                let end = self
                    .block_at_cursor_path(&prev_path)
                    .map(|b| b.byte_len())
                    .unwrap_or(0);
                self.cursor = Cursor {
                    block_index: prev_path.block_index,
                    byte_offset: end,
                    column: prev_path.column,
                };
            }
        }
        self.selection_anchor = None;
    }

    pub fn delete_forward(&mut self) {
        self.selected_blocks.clear();
        if let Some(range) = self.selection_range() {
            self.begin_edit(EditKind::Deleting);
            self.delete_range_internal(range);
            return;
        }
        if self.block_at_cursor().is_non_editable_link() {
            return;
        }
        match self.block_at_cursor().kind {
            BlockKind::Divider => {
                self.begin_edit(EditKind::Other);
                self.block_at_cursor_mut().kind = BlockKind::Paragraph;
                return;
            }
            BlockKind::Image | BlockKind::Audio | BlockKind::Video | BlockKind::File => {
                // Delete on a media block deletes it outright (mirrors
                // Backspace); a sole block converts instead.
                self.begin_edit(EditKind::Other);
                self.delete_media_block_at_cursor();
                return;
            }
            _ => {}
        }
        let paths = self.flat_paths();
        let at_end = self
            .flat_pos_of(&self.cursor)
            .is_some_and(|p| p + 1 >= paths.len())
            && self.cursor.byte_offset >= self.block_at_cursor().byte_len();
        if at_end {
            return;
        }
        self.begin_edit(EditKind::Deleting);
        self.delete_forward_inner();
    }

    fn delete_forward_inner(&mut self) {
        self.cursor = self.clamp_cursor(self.cursor);
        let cursor = self.cursor;
        let idx = cursor.block_index;
        let offset = cursor.byte_offset;
        if offset < self.block_at_cursor().byte_len() {
            let next = next_offset_in_block(self.block_at_cursor(), offset);
            delete_content_range(&mut self.block_at_cursor_mut().content, offset..next);
            let now = self.cursor;
            self.reset_format_if_empty_path(&now);
        } else {
            let paths = self.flat_paths();
            let Some(pos) = self.flat_pos_of(&cursor) else {
                self.selection_anchor = None;
                return;
            };
            if pos + 1 >= paths.len() {
                self.selection_anchor = None;
                return;
            }
            let next_path = paths[pos + 1];
            if next_path.column == cursor.column {
                if self
                    .block_at_cursor_path(&next_path)
                    .is_some_and(|b| b.is_non_editable_link())
                {
                    return;
                }
                // Same list: remove a nontextual next block, else merge.
                {
                    let list = self.cursor_list_mut();
                    if is_nontextual(list[idx + 1].kind) {
                        list.remove(idx + 1);
                    } else {
                        let next_block = list.remove(idx + 1);
                        let mut merged = std::mem::take(&mut list[idx].content);
                        merged.extend(next_block.content);
                        normalize_spans(&mut merged);
                        list[idx].content = merged;
                    }
                }
                let now = self.cursor;
                self.reset_format_if_empty_path(&now);
            } else if cursor.column.is_none()
                && next_path.column == Some((cursor.block_index + 1, 0))
                && next_path.block_index == 0
            {
                // Merge-down (symmetric with Backspace's merge-up):
                // pull column 0's first block up into this block,
                // leaving a placeholder so the column survives.
                let next_content = {
                    let (next_top, _) = next_path.column.unwrap();
                    let list = self.list_at_mut(next_top, Some(0)).unwrap();
                    if list.first().is_some_and(|b| b.is_non_editable_link()) {
                        return;
                    }
                    let nb = list.remove(0);
                    if list.is_empty() {
                        list.push(Block::new(BlockKind::Paragraph, ""));
                    }
                    nb.content
                };
                let block = self.block_at_cursor_mut();
                let mut merged = std::mem::take(&mut block.content);
                merged.extend(next_content);
                normalize_spans(&mut merged);
                block.content = merged;
                let now = self.cursor;
                self.reset_format_if_empty_path(&now);
            } else {
                // Across lists: jump to the next block's start.
                self.cursor = Cursor {
                    block_index: next_path.block_index,
                    byte_offset: 0,
                    column: next_path.column,
                };
            }
        }
        self.selection_anchor = None;
    }

    /// Moves the caret's block one position up, swapping it with the
    /// block above *in the same list* (column); the caret follows
    /// the block. Returns false at the top of its list.
    pub fn reorder_block_up(&mut self) -> bool {
        self.reorder_block(-1)
    }

    /// Moves the caret's block one position down (see `reorder_block_up`).
    pub fn reorder_block_down(&mut self) -> bool {
        self.reorder_block(1)
    }

    fn reorder_block(&mut self, delta: i32) -> bool {
        let idx = self.cursor.block_index;
        let target = idx as i32 + delta;
        if target < 0 || target as usize >= self.cursor_list().len() {
            return false;
        }
        self.begin_edit(EditKind::Other);
        let list = self.cursor_list_mut();
        list.swap(idx, target as usize);
        self.cursor.block_index = target as usize;
        self.selection_anchor = None;
        true
    }

    /// Duplicates the caret's block directly below it (new block ids
    /// throughout the copy; todos are copied unchecked) and moves
    /// the caret into the copy.
    pub fn duplicate_block(&mut self) -> bool {
        let path = self.cursor;
        self.duplicate_at(&path)
    }

    /// Duplicates the block at `path` directly below it in its list.
    pub fn duplicate_at(&mut self, path: &Cursor) -> bool {
        let (offset, mut clone) = {
            let Some(block) = self.block_at_cursor_path(path) else {
                return false;
            };
            let offset = if *path == self.cursor {
                self.cursor.byte_offset.min(block.byte_len())
            } else {
                0
            };
            (offset, Self::clone_fresh(block))
        };
        self.begin_edit(EditKind::Other);
        if clone.kind == BlockKind::Todo {
            clone.checked = false;
        }
        let idx = path.block_index;
        match path.column {
            None => self.blocks.insert(idx + 1, clone),
            Some((top, col)) => self
                .list_at_mut(top, Some(col))
                .unwrap()
                .insert(idx + 1, clone),
        }
        self.cursor = self.same_list_cursor(path, idx + 1, offset);
        self.selection_anchor = None;
        true
    }

    /// Deletes the caret's block outright (unlike Backspace at a block
    /// start, which converts/merges). The caret lands at the end of the
    /// previous block in reading order, or at the start of the next
    /// when deleting the first. A sole block is reset to an empty
    /// paragraph so the document is never empty.
    pub fn delete_block(&mut self) -> bool {
        let path = self.cursor;
        self.delete_at(&path)
    }

    /// Deletes the block at `path` outright (see `delete_block`).
    pub fn delete_at(&mut self, path: &Cursor) -> bool {
        if self.block_at_cursor_path(path).is_none() {
            return false;
        }
        self.begin_edit(EditKind::Other);
        let paths = self.flat_paths();
        if paths.len() == 1 {
            // Sole block document-wide: reset it in place.
            let fresh = Block::new(BlockKind::Paragraph, "");
            match path.column {
                None => self.blocks[path.block_index] = fresh,
                Some((top, col)) => {
                    self.list_at_mut(top, Some(col)).unwrap()[path.block_index] = fresh
                }
            }
            self.cursor = Cursor {
                block_index: path.block_index,
                byte_offset: 0,
                column: path.column,
            };
        } else {
            let pos = self.flat_pos_of(path).unwrap_or(0);
            self.remove_block_at_path(path);
            self.normalize_columns();
            let paths2 = self.flat_paths();
            if paths2.is_empty() {
                self.blocks.push(Block::new(BlockKind::Paragraph, ""));
                self.cursor = Cursor::new(0, 0);
            } else {
                let pick = if pos > 0 { pos - 1 } else { 0 }.min(paths2.len() - 1);
                let mut c = paths2[pick];
                c.byte_offset = if pos > 0 {
                    self.block_at_cursor_path(&c)
                        .map(|b| b.byte_len())
                        .unwrap_or(0)
                } else {
                    0
                };
                self.cursor = c;
            }
        }
        self.selection_anchor = None;
        true
    }

    /// End index (exclusive, within the path's list) of the subtree
    /// rooted at `path`: the block plus, for toggles, its indented
    /// children. Other kinds move as a single block.
    pub fn block_subtree_end(&self, path: &Cursor) -> usize {
        let (top, col) = match path.column {
            Some(v) => v,
            None => (path.block_index, 0),
        };
        let Some(list) = self.list_at(top, path.column.map(|(_, c)| c)) else {
            return 0;
        };
        let idx = path.block_index;
        let Some(block) = list.get(idx) else {
            return list.len();
        };
        if block.kind != BlockKind::Toggle {
            return idx + 1;
        }
        let mut end = idx + 1;
        while end < list.len() && list[end].level > block.level {
            end += 1;
        }
        let _ = col;
        end
    }

    /// Moves the subtree rooted at `from` so it lands at
    /// `insert_before` (a path whose list/index receives it;
    /// index == list length appends). Works within a list and
    /// across lists (into/out of columns); a Columns container
    /// itself can never move into a column. Consecutive calls
    /// coalesce into one undo step, so live drag-reorder is a
    /// single undo. The caret follows its block (remapped by id
    /// after column normalization). Returns false for no-ops.
    pub fn move_block_to(&mut self, from: &Cursor, insert_before: &Cursor) -> bool {
        let Some(from_block) = self.block_at_cursor_path(from) else {
            return false;
        };
        if from_block.kind == BlockKind::Columns && insert_before.column.is_some() {
            return false;
        }
        let end = self.block_subtree_end(from);
        self.move_block_segment(from, end, insert_before)
    }

    /// Shared segment move behind `move_block_to` (subtree of one
    /// block) and multi-block drags (a contiguous selected run):
    /// drains `[from.block_index..seg_end)` of `from`'s list and
    /// inserts it at `insert_before`, preserving order. The
    /// segment's block ids are unchanged, so id-based selection
    /// and the caret (remapped by id) follow automatically.
    fn move_block_segment(&mut self, from: &Cursor, end: usize, insert_before: &Cursor) -> bool {
        if self.block_at_cursor_path(from).is_none() {
            return false;
        }
        let seg_len = end.saturating_sub(from.block_index);
        if seg_len == 0 {
            return false;
        }
        let same_list = from.column == insert_before.column;
        if same_list
            && insert_before.block_index >= from.block_index
            && insert_before.block_index <= end
        {
            return false; // dropped onto itself / its own subtree
        }
        // Validate destination list exists.
        let dst_len = match insert_before.column {
            None => self.blocks.len(),
            Some((top, col)) => {
                let Some(list) = self.list_at(top, Some(col)) else {
                    return false;
                };
                list.len()
            }
        };
        if insert_before.block_index > dst_len {
            return false;
        }
        // A segment containing a Columns block can never land
        // inside a column (that would nest containers).
        if insert_before.column.is_some() {
            let seg_has_container = match from.column {
                None => self.blocks[from.block_index..end]
                    .iter()
                    .any(|b| b.kind == BlockKind::Columns),
                Some((top, col)) => self.list_at(top, Some(col)).unwrap()[from.block_index..end]
                    .iter()
                    .any(|b| b.kind == BlockKind::Columns),
            };
            if seg_has_container {
                return false;
            }
        }
        // Capture the destination container's id BEFORE draining:
        // removing the segment can shift its top-level index.
        let dst_container_id: Option<String> = match insert_before.column {
            Some((top, _)) => Some(self.blocks[top].id.clone()),
            None => None,
        };
        let caret_id = self.block_at_cursor().id.clone();
        let caret_byte = self.cursor.byte_offset;
        self.begin_edit(EditKind::BlockMove);
        // Drain the segment from its list.
        let segment: Vec<Block> = match from.column {
            None => self.blocks.drain(from.block_index..end).collect(),
            Some((top, col)) => self
                .list_at_mut(top, Some(col))
                .unwrap()
                .drain(from.block_index..end)
                .collect(),
        };
        // Insertion index in the destination list (post-removal
        // adjustment when moving down within the same list).
        let ins = if same_list && insert_before.block_index > from.block_index {
            insert_before.block_index - seg_len
        } else {
            insert_before.block_index
        };
        match insert_before.column {
            None => {
                for (i, block) in segment.into_iter().enumerate() {
                    self.blocks.insert(ins + i, block);
                }
            }
            Some((_, col)) => {
                // Re-resolve the container by id (top index may
                // have shifted when the segment came from above).
                let top_now = self
                    .blocks
                    .iter()
                    .position(|b| Some(&b.id) == dst_container_id.as_ref());
                match top_now {
                    Some(top_now) => {
                        let list = self.list_at_mut(top_now, Some(col)).unwrap();
                        let ins = ins.min(list.len());
                        for (i, block) in segment.into_iter().enumerate() {
                            list.insert(ins + i, block);
                        }
                    }
                    None => {
                        // Container vanished with the segment
                        // (guarded above; belt-and-braces): never
                        // lose the moved blocks.
                        for block in segment {
                            self.blocks.push(block);
                        }
                    }
                }
            }
        }
        self.normalize_columns();
        if let Some(p) = self.flat_paths().into_iter().find(|p| {
            self.block_at_cursor_path(p)
                .is_some_and(|b| b.id == caret_id)
        }) {
            self.cursor = Cursor {
                block_index: p.block_index,
                byte_offset: caret_byte,
                column: p.column,
            };
            self.cursor = self.clamp_cursor(self.cursor);
        }
        self.selection_anchor = None;
        true
    }

    /// Restores block order to the given id sequence (drag-cancel:
    /// only reorders, never edits content), applied per list
    /// (top level and each column). No-op unless `ids` lists
    /// exactly the document's flat block ids.
    pub fn restore_block_order(&mut self, ids: &[String]) {
        if ids.is_empty() || ids.len() != self.flat_paths().len() {
            return;
        }
        let caret_id = self.block_at_cursor().id.clone();
        let caret_byte = self.cursor.byte_offset;
        let pos: std::collections::HashMap<&str, usize> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| (id.as_str(), i))
            .collect();
        if self
            .flat_blocks()
            .iter()
            .any(|b| !pos.contains_key(b.id.as_str()))
        {
            return;
        }
        self.begin_edit(EditKind::BlockMove);
        self.blocks.sort_by_key(|b| {
            // Containers have no flat entry of their own: key
            // them by their first descendant so they keep their
            // slot instead of sinking to the document end.
            if b.kind == BlockKind::Columns {
                b.columns
                    .as_ref()
                    .map(|cols| {
                        cols.iter()
                            .flat_map(|d| d.blocks.iter())
                            .map(|c| pos.get(c.id.as_str()).copied().unwrap_or(usize::MAX))
                            .min()
                            .unwrap_or(usize::MAX)
                    })
                    .unwrap_or(usize::MAX)
            } else {
                pos.get(b.id.as_str()).copied().unwrap_or(usize::MAX)
            }
        });
        for block in self.blocks.iter_mut() {
            if let Some(cols) = &mut block.columns {
                for doc in cols.iter_mut() {
                    doc.blocks
                        .sort_by_key(|b| pos.get(b.id.as_str()).copied().unwrap_or(usize::MAX));
                }
            }
        }
        if let Some(p) = self.flat_paths().into_iter().find(|p| {
            self.block_at_cursor_path(p)
                .is_some_and(|b| b.id == caret_id)
        }) {
            self.cursor = Cursor {
                block_index: p.block_index,
                byte_offset: caret_byte,
                column: p.column,
            };
            self.cursor = self.clamp_cursor(self.cursor);
        }
        self.selection_anchor = None;
    }

    /// Converts the block at `path` to `kind`, mirroring slash-menu
    /// conversion resets (level/checked/language/attachment cleared,
    /// fresh table grid, divider clears content + gains a following
    /// paragraph). Converting to Columns wraps the block as column
    /// 0 beside a new empty column (not offered inside a column).
    /// The caret stays on the block (or follows it into the new
    /// paragraph after a divider conversion).
    pub fn set_block_kind_at(&mut self, path: &Cursor, kind: BlockKind) -> bool {
        let Some(existing_kind) = self.block_at_cursor_path(path).map(|b| b.kind) else {
            return false;
        };
        if kind == BlockKind::Columns
            && (existing_kind == BlockKind::Columns || path.column.is_some())
        {
            return false;
        }
        // Same-kind conversion is a no-op: the generic reset below
        // would otherwise wipe the block (fresh table grid, cleared
        // attachment/language/level) when the user picks the kind
        // the block already has.
        if kind == existing_kind
            || self
                .block_at_cursor_path(path)
                .is_some_and(|b| b.is_non_editable_link())
        {
            return false;
        }
        self.begin_edit(EditKind::Other);
        self.set_block_kind_inner(path, kind)
    }

    /// Kind conversion without its own undo step (the caller has
    /// begun the edit): shared by `set_block_kind_at` and the
    /// multi-block bulk conversion, which resolves each block
    /// afresh by id since conversions can shift indexes.
    fn set_block_kind_inner(&mut self, path: &Cursor, kind: BlockKind) -> bool {
        let Some(existing_kind) = self.block_at_cursor_path(path).map(|b| b.kind) else {
            return false;
        };
        if kind == BlockKind::Columns
            && (existing_kind == BlockKind::Columns || path.column.is_some())
        {
            return false;
        }
        // Database buttons are fixed reference blocks, never
        // converted into editable text by a block-kind change.
        if kind == existing_kind
            || self
                .block_at_cursor_path(path)
                .is_some_and(|b| b.is_non_editable_link())
        {
            return false;
        }
        if kind == BlockKind::Columns {
            let idx = path.block_index;
            self.wrap_block_into_columns(idx, 2);
            if self.cursor.column.is_none() && self.cursor.block_index == idx {
                self.cursor = Cursor {
                    block_index: 0,
                    byte_offset: self.cursor.byte_offset,
                    column: Some((idx, 0)),
                };
                self.cursor = self.clamp_cursor(self.cursor);
            }
            return true;
        }
        // Converting a container to a plain kind splices its
        // children back into the parent list (column-major) instead
        // of dropping them; the first child then takes the new kind.
        let mut target = *path;
        if existing_kind == BlockKind::Columns {
            let idx = path.block_index;
            let mut children: Vec<Block> = Vec::new();
            if let Some(cols) = self.blocks[idx].columns.take() {
                for col_doc in cols {
                    children.extend(col_doc.blocks);
                }
            }
            if children.is_empty() {
                children.push(Block::new(BlockKind::Paragraph, ""));
            }
            self.blocks[idx] = children.remove(0);
            for (off, child) in children.into_iter().enumerate() {
                self.blocks.insert(idx + 1 + off, child);
            }
            target = Cursor {
                block_index: idx,
                byte_offset: 0,
                column: path.column,
            };
            self.selection_anchor = None;
            self.cursor = self.clamp_cursor(self.cursor);
        }
        {
            let block = self.block_at_cursor_path_mut(&target).unwrap();
            block.kind = kind;
            block.level = 0;
            block.checked = false;
            block.language = None;
            block.attachment_id = None;
            block.table = None;
            block.columns = None;
            block.column_weights.clear();
            block.callout_kind = CalloutKind::Note;
            block.collapsed = false;
            block.database_ref = None;
            if kind == BlockKind::Divider {
                block.content = Vec::new();
            }
            if kind == BlockKind::Table {
                block.table = Some(TableData::default_grid());
                block.content = Vec::new();
            }
        }
        if kind == BlockKind::Divider {
            let new_block = Block::new(BlockKind::Paragraph, "");
            let idx = path.block_index;
            match path.column {
                None => self.blocks.insert(idx + 1, new_block),
                Some((top, col)) => self
                    .list_at_mut(top, Some(col))
                    .unwrap()
                    .insert(idx + 1, new_block),
            }
            if self.cursor.column == path.column && self.cursor.block_index == idx {
                self.cursor = self.same_list_cursor(&self.cursor, idx + 1, 0);
            } else if self.cursor.column == path.column && self.cursor.block_index > idx {
                self.cursor.block_index += 1;
            }
        }
        true
    }

    /// Selects exactly the block at `path` (anchor at its start,
    /// caret at its end). This is the *text-range* single-block
    /// selection; whole-block multi-selection lives below.
    pub fn select_block_at(&mut self, path: &Cursor) {
        let Some(block) = self.block_at_cursor_path(path) else {
            return;
        };
        let len = block.byte_len();
        self.selected_blocks.clear();
        self.selection_anchor = Some(self.same_list_cursor(path, path.block_index, 0));
        self.cursor = self.same_list_cursor(path, path.block_index, len);
        self.break_undo_group();
    }

    // ----- multi-block selection -------------------------------------
    //
    // Whole blocks selected as units (by id), independent of the
    // text caret/range above. Entering this mode clears the text
    // range; entering a text range (clicks, arrows, select-all/
    // word/block, typing) clears this set. Bulk operations on
    // the selection each run as a single undo step.

    /// Every selectable block path in reading order, Columns
    /// containers included (a container sorts before its
    /// children). Unlike `flat_paths`, containers appear too.
    fn ordered_block_paths(&self) -> Vec<Cursor> {
        let mut out = Vec::new();
        for (top, block) in self.blocks.iter().enumerate() {
            if block.kind == BlockKind::Columns {
                out.push(Cursor {
                    block_index: top,
                    byte_offset: 0,
                    column: None,
                });
                if let Some(cols) = &block.columns {
                    for (col, doc) in cols.iter().enumerate() {
                        for idx in 0..doc.blocks.len() {
                            out.push(Cursor {
                                block_index: idx,
                                byte_offset: 0,
                                column: Some((top, col)),
                            });
                        }
                    }
                }
            } else {
                out.push(Cursor {
                    block_index: top,
                    byte_offset: 0,
                    column: None,
                });
            }
        }
        out
    }

    /// Path of the block with this id (container or child), if any.
    fn path_for_block_id(&self, id: &str) -> Option<Cursor> {
        self.ordered_block_paths()
            .into_iter()
            .find(|p| self.block_at_cursor_path(p).is_some_and(|b| b.id == id))
    }

    /// Drops selected ids that no longer resolve (deleted blocks).
    fn prune_selected_blocks(&mut self) {
        if self.selected_blocks.is_empty() {
            return;
        }
        let alive: HashSet<String> = self
            .ordered_block_paths()
            .iter()
            .filter_map(|p| self.block_at_cursor_path(p).map(|b| b.id.clone()))
            .collect();
        self.selected_blocks.retain(|id| alive.contains(id));
    }

    /// Selected block paths in reading order (containers
    /// included). Ids that no longer resolve are skipped.
    pub fn selected_block_paths(&self) -> Vec<Cursor> {
        self.ordered_block_paths()
            .into_iter()
            .filter(|p| {
                self.block_at_cursor_path(p)
                    .is_some_and(|b| self.selected_blocks.contains(&b.id))
            })
            .collect()
    }

    /// The live selected block ids (for rendering/fingerprints).
    pub fn selected_block_ids(&self) -> &HashSet<String> {
        &self.selected_blocks
    }

    pub fn has_block_selection(&self) -> bool {
        !self.selected_blocks.is_empty()
    }

    pub fn selected_block_count(&self) -> usize {
        self.selected_block_paths().len()
    }

    pub fn is_block_selected(&self, path: &Cursor) -> bool {
        self.block_at_cursor_path(path)
            .is_some_and(|b| self.selected_blocks.contains(&b.id))
    }

    /// Leaves multi-block mode without touching the caret.
    pub fn clear_block_selection(&mut self) {
        self.selected_blocks.clear();
        self.break_undo_group();
    }

    /// Replaces the multi-selection with exactly `paths`
    /// (unresolvable paths are ignored; empty clears the mode).
    pub fn set_selected_blocks(&mut self, paths: &[Cursor]) {
        self.selected_blocks = paths
            .iter()
            .filter_map(|p| self.block_at_cursor_path(p).map(|b| b.id.clone()))
            .collect();
        self.selection_anchor = None;
        self.break_undo_group();
    }

    /// Toggles one block in the multi-selection; returns whether
    /// it is selected afterwards.
    pub fn toggle_block_selected(&mut self, path: &Cursor) -> bool {
        let Some(id) = self.block_at_cursor_path(path).map(|b| b.id.clone()) else {
            return false;
        };
        self.selection_anchor = None;
        self.break_undo_group();
        if self.selected_blocks.remove(&id) {
            false
        } else {
            self.selected_blocks.insert(id);
            true
        }
    }

    /// Selects the inclusive reading-order range between two
    /// blocks (container paths included). Replaces any previous
    /// multi-selection; unresolvable endpoints fall back to
    /// selecting whichever endpoint resolves.
    pub fn select_blocks_between(&mut self, from: &Cursor, to: &Cursor) {
        let paths = self.ordered_block_paths();
        let pos_of = |p: &Cursor| {
            paths
                .iter()
                .position(|q| q.block_index == p.block_index && q.column == p.column)
        };
        let ids: HashSet<String> = match (pos_of(from), pos_of(to)) {
            (Some(a), Some(b)) => {
                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                paths[lo..=hi]
                    .iter()
                    .filter_map(|p| self.block_at_cursor_path(p).map(|b| b.id.clone()))
                    .collect()
            }
            _ => [from, to]
                .iter()
                .filter_map(|p| self.block_at_cursor_path(p).map(|b| b.id.clone()))
                .collect(),
        };
        self.selected_blocks = ids;
        self.selection_anchor = None;
        self.break_undo_group();
    }

    /// Selects every block (containers included) as units.
    pub fn select_all_blocks(&mut self) {
        self.selected_blocks = self
            .ordered_block_paths()
            .iter()
            .filter_map(|p| self.block_at_cursor_path(p).map(|b| b.id.clone()))
            .collect();
        self.selection_anchor = None;
        self.break_undo_group();
    }

    /// Contiguous run `(start, end)` (end exclusive, within the
    /// path's own list) of selected blocks containing `path`:
    /// the unit a group drag / Move up / Move down acts on.
    /// `None` when `path` is not selected.
    pub fn selected_block_run(&self, path: &Cursor) -> Option<(usize, usize)> {
        if !self.is_block_selected(path) {
            return None;
        }
        let (top, col) = match path.column {
            Some(v) => v,
            None => (path.block_index, 0),
        };
        let list = self.list_at(top, path.column.map(|(_, c)| c))?;
        let selected_at = |i: usize| {
            list.get(i)
                .is_some_and(|b| self.selected_blocks.contains(&b.id))
        };
        let mut start = path.block_index;
        while start > 0 && selected_at(start - 1) {
            start -= 1;
        }
        let mut end = path.block_index + 1;
        while end < list.len() && selected_at(end) {
            end += 1;
        }
        let _ = col;
        Some((start, end))
    }

    /// Clones of the selected blocks in reading order (rich
    /// clipboard payload; ids are the live ones).
    pub fn selected_block_clones(&self) -> Vec<Block> {
        self.selected_block_paths()
            .iter()
            .filter_map(|p| self.block_at_cursor_path(p).cloned())
            .collect()
    }

    /// Plain text of the whole selection (one block per line;
    /// a Columns container contributes its children's texts).
    pub fn selected_blocks_text(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        for block in self.selected_block_clones() {
            if block.kind == BlockKind::Columns
                && let Some(cols) = &block.columns
            {
                for col in cols {
                    for child in col.blocks() {
                        parts.push(child.plain_text());
                    }
                }
            } else {
                parts.push(block.plain_text());
            }
        }
        parts.join("\n")
    }

    /// Extended Markdown of the whole selection (blocks joined
    /// by a blank-ish single newline, matching multi-line paste).
    pub fn selected_blocks_markdown(&self) -> String {
        self.selected_block_clones()
            .iter()
            .map(block_to_markdown)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Deletes every selected block as one undo step (removal by
    /// id, so non-contiguous selections and columns need no
    /// index bookkeeping). A sole surviving paragraph is left
    /// behind when everything was selected. The caret lands at
    /// the end of the surviving block before the first deleted
    /// one (or the start of the next survivor). Returns false
    /// when nothing is selected.
    pub fn delete_selected_blocks(&mut self) -> bool {
        self.prune_selected_blocks();
        // Bulk block deletion never removes a database button:
        // that must go through the database delete dialog.
        let protected: HashSet<String> = self
            .flat_blocks()
            .into_iter()
            .filter(|b| b.is_non_editable_link())
            .map(|b| b.id.clone())
            .collect();
        self.selected_blocks.retain(|id| !protected.contains(id));
        if self.selected_blocks.is_empty() {
            return false;
        }
        // Caret landing spot, resolved by id after the removal.
        let ordered = self.ordered_block_paths();
        let first_sel = ordered
            .iter()
            .position(|p| self.is_block_selected(p))
            .unwrap_or(0);
        let id_of = |p: &Cursor| self.block_at_cursor_path(p).map(|b| b.id.clone());
        let prev_survivor = ordered[..first_sel]
            .iter()
            .rev()
            .find(|p| !self.is_block_selected(p))
            .and_then(id_of);
        let next_survivor = ordered[first_sel..]
            .iter()
            .find(|p| !self.is_block_selected(p))
            .and_then(id_of);
        let doomed: HashSet<String> = self.selected_blocks.clone();
        self.begin_edit(EditKind::Other);
        self.blocks.retain(|b| !doomed.contains(&b.id));
        for block in &mut self.blocks {
            if let Some(cols) = &mut block.columns {
                for doc in cols.iter_mut() {
                    doc.blocks.retain(|b| !doomed.contains(&b.id));
                }
            }
        }
        if self.blocks.is_empty() {
            self.blocks.push(Block::new(BlockKind::Paragraph, ""));
        }
        self.normalize_columns();
        self.selected_blocks.clear();
        self.selection_anchor = None;
        let landing = prev_survivor
            .as_deref()
            .and_then(|id| self.path_for_block_id(id))
            .map(|mut p| {
                p.byte_offset = self
                    .block_at_cursor_path(&p)
                    .map(|b| b.byte_len())
                    .unwrap_or(0);
                p
            })
            .or_else(|| {
                next_survivor
                    .as_deref()
                    .and_then(|id| self.path_for_block_id(id))
            });
        self.cursor = self.clamp_cursor(landing.unwrap_or(Cursor::new(0, 0)));
        true
    }

    /// Duplicates every selected block directly below itself
    /// (fresh ids, to-dos unchecked — like `duplicate_at`) as
    /// one undo step. A selected Columns container is duplicated
    /// whole; its individually-selected children are not copied
    /// twice. The selection follows the copies; the caret stays
    /// with its original block (remapped by id).
    pub fn duplicate_selected_blocks(&mut self) -> bool {
        self.prune_selected_blocks();
        if self.selected_blocks.is_empty() {
            return false;
        }
        let container_ids: HashSet<String> = self
            .selected_block_paths()
            .iter()
            .filter_map(|p| self.block_at_cursor_path(p))
            .filter(|b| b.kind == BlockKind::Columns)
            .map(|b| b.id.clone())
            .collect();
        let effective: Vec<Cursor> = self
            .selected_block_paths()
            .into_iter()
            .filter(|p| match p.column {
                Some((top, _)) => !self
                    .blocks
                    .get(top)
                    .is_some_and(|b| container_ids.contains(&b.id)),
                None => true,
            })
            .collect();
        if effective.is_empty() {
            return false;
        }
        let mut clones: Vec<Block> = effective
            .iter()
            .filter_map(|p| {
                self.block_at_cursor_path(p).map(|b| {
                    let mut c = Self::clone_fresh(b);
                    if c.kind == BlockKind::Todo {
                        c.checked = false;
                    }
                    c
                })
            })
            .collect();
        if clones.is_empty() {
            return false;
        }
        let caret_id = self.block_at_cursor().id.clone();
        let caret_byte = self.cursor.byte_offset;
        self.begin_edit(EditKind::Other);
        // Insert in reverse reading order so earlier paths stay
        // valid; record new ids per effective index.
        let mut new_ids: Vec<Option<String>> = vec![None; effective.len()];
        for (i, path) in effective.iter().enumerate().rev() {
            let Some(clone) = clones.pop() else {
                continue;
            };
            new_ids[i] = Some(clone.id.clone());
            match path.column {
                None => self.blocks.insert(path.block_index + 1, clone),
                Some((top, col)) => {
                    if let Some(list) = self.list_at_mut(top, Some(col)) {
                        let at = (path.block_index + 1).min(list.len());
                        list.insert(at, clone);
                    }
                }
            }
        }
        self.selected_blocks = new_ids.into_iter().flatten().collect();
        self.selection_anchor = None;
        if let Some(p) = self.path_for_block_id(&caret_id) {
            self.cursor = Cursor {
                block_index: p.block_index,
                byte_offset: caret_byte,
                column: p.column,
            };
            self.cursor = self.clamp_cursor(self.cursor);
        }
        true
    }

    /// Moves the contiguous selected run containing `from`
    /// (within `from`'s list) so it lands at `insert_before` —
    /// the group-drag operation. The run's last block, when a
    /// Toggle, takes its indented children along (as a single
    /// block move would). Non-contiguous selections outside the
    /// run stay put. Selection ids are unchanged, so the whole
    /// multi-selection follows its blocks. Returns false for
    /// no-ops (unselected `from`, drop onto the run itself).
    pub fn move_selected_blocks_to(&mut self, from: &Cursor, insert_before: &Cursor) -> bool {
        let Some((start, run_end)) = self.selected_block_run(from) else {
            return false;
        };
        let mut seg_from = *from;
        seg_from.block_index = start;
        // A trailing Toggle drags its subtree along even when
        // the children themselves are not selected.
        let last = Cursor {
            block_index: run_end - 1,
            byte_offset: 0,
            column: from.column,
        };
        let end = self.block_subtree_end(&last).max(run_end);
        self.move_block_segment(&seg_from, end, insert_before)
    }

    /// Inserts `blocks` (rich clipboard payloads) directly after
    /// the block at `path`, in order, with fresh ids — one undo
    /// step, caret at the first inserted block. Used by paste
    /// when the internal clipboard holds whole blocks. Returns
    /// false when `path` does not resolve or `blocks` is empty.
    pub fn insert_blocks_after(&mut self, path: &Cursor, blocks: Vec<Block>) -> bool {
        if blocks.is_empty() || self.block_at_cursor_path(path).is_none() {
            return false;
        }
        let fresh: Vec<Block> = blocks.iter().map(Self::clone_fresh).collect();
        self.begin_edit(EditKind::Other);
        let first_index = path.block_index + 1;
        match path.column {
            None => {
                for (i, block) in fresh.into_iter().enumerate() {
                    self.blocks.insert(first_index + i, block);
                }
            }
            Some((top, col)) => {
                let Some(list) = self.list_at_mut(top, Some(col)) else {
                    return false;
                };
                for (i, block) in fresh.into_iter().enumerate() {
                    let at = (first_index + i).min(list.len());
                    list.insert(at, block);
                }
            }
        }
        self.cursor = self.same_list_cursor(path, first_index, 0);
        self.cursor = self.clamp_cursor(self.cursor);
        self.selection_anchor = None;
        self.selected_blocks.clear();
        true
    }

    pub fn delete_selection(&mut self) -> bool {
        let Some(range) = self.selection_range() else {
            return false;
        };
        self.begin_edit(EditKind::Deleting);
        self.delete_range_internal(range);
        true
    }

    /// Inserts a media block (image/audio/video/file) referencing an
    /// attachment, at the cursor (in the cursor's list). An empty
    /// paragraph at the cursor is converted in place. Returns the
    /// new block's path.
    pub fn insert_media_block(&mut self, kind: BlockKind, attachment_id: String) -> Cursor {
        self.begin_edit(EditKind::Other);
        if let Some(range) = self.selection_range() {
            self.delete_range_internal(range);
        }
        let idx = self.cursor.block_index;
        let current_is_empty_paragraph = {
            let block = self.block_at_cursor();
            block.kind == BlockKind::Paragraph && block.is_text_empty()
        };
        if current_is_empty_paragraph {
            let block = self.block_at_cursor_mut();
            block.kind = kind;
            block.attachment_id = Some(attachment_id);
            self.cursor.byte_offset = 0;
            self.cursor
        } else {
            let mut new_block = Block::blank(kind, 0, Vec::new());
            new_block.attachment_id = Some(attachment_id);
            match self.cursor.column {
                None => self.blocks.insert(idx + 1, new_block),
                Some((top, col)) => self
                    .list_at_mut(top, Some(col))
                    .unwrap()
                    .insert(idx + 1, new_block),
            }
            self.cursor = self.same_list_cursor(&self.cursor, idx + 1, 0);
            self.cursor
        }
    }

    /// Creates a column group at the cursor (slash "Columns · N"):
    /// the cursor block becomes column 0's first block and empty
    /// columns follow. Inside an existing column this appends one
    /// column to that group instead. Returns false when already at
    /// the 5-column maximum or the cursor block is a container.
    /// Wraps the top-level block at `top` into a Columns container
    /// (its content becomes column 0's first block). Caller must
    /// have begun an edit. Assumes the block is not already a
    /// container.
    fn wrap_block_into_columns(&mut self, top: usize, count: usize) {
        let count = count.clamp(2, 5);
        let block = &mut self.blocks[top];
        let content = std::mem::take(&mut block.content);
        let align = block.align;
        let font = block.font.take();
        let mut first = Block::new(BlockKind::Paragraph, "");
        first.content = content;
        first.align = align;
        first.font = font;
        let mut cols = vec![Document::from_blocks(vec![first])];
        for _ in 1..count {
            cols.push(Document::from_blocks(vec![Block::new(
                BlockKind::Paragraph,
                "",
            )]));
        }
        block.kind = BlockKind::Columns;
        block.level = 0;
        block.checked = false;
        block.language = None;
        block.attachment_id = None;
        block.table = None;
        block.callout_kind = CalloutKind::Note;
        block.collapsed = false;
        block.align = BlockAlign::Left;
        block.columns = Some(cols);
        block.column_weights = vec![1.0; count];
    }

    /// Remaps the cursor to the block with `id` (byte offset
    /// preserved, clamped), if it still exists.
    fn remap_cursor_by_id(&mut self, id: &str, byte: usize) {
        if let Some(p) = self
            .flat_paths()
            .into_iter()
            .find(|p| self.block_at_cursor_path(p).is_some_and(|b| b.id == id))
        {
            self.cursor = Cursor {
                block_index: p.block_index,
                byte_offset: byte,
                column: p.column,
            };
            self.cursor = self.clamp_cursor(self.cursor);
        }
    }

    /// Creates a column group at the cursor (slash "Columns · N"):
    /// the cursor block becomes column 0's first block and empty
    /// columns follow. Inside an existing column this appends one
    /// column to that group instead. Returns false when already at
    /// the 5-column maximum or the cursor block is a container.
    pub fn create_columns(&mut self, count: usize) -> bool {
        let path = self.cursor;
        self.create_columns_at(&path, count)
    }

    /// Path-based `create_columns` (block-menu/gutter entry points
    /// act on blocks other than the caret's).
    pub fn create_columns_at(&mut self, path: &Cursor, count: usize) -> bool {
        let count = count.clamp(2, 5);
        match path.column {
            Some((top, _)) => {
                let Some(container) = self.blocks.get(top) else {
                    return false;
                };
                if container.kind != BlockKind::Columns {
                    return false;
                }
                let cur = container.columns.as_ref().map(|c| c.len()).unwrap_or(0);
                if cur == 0 || cur >= 5 {
                    return false;
                }
                self.begin_edit(EditKind::Other);
                let block = &mut self.blocks[top];
                Self::sanitize_weights(block);
                block
                    .columns
                    .as_mut()
                    .unwrap()
                    .push(Document::from_blocks(vec![Block::new(
                        BlockKind::Paragraph,
                        "",
                    )]));
                block.column_weights.push(1.0);
                true
            }
            None => {
                let idx = path.block_index;
                if !self
                    .blocks
                    .get(idx)
                    .is_some_and(|b| b.kind != BlockKind::Columns)
                {
                    return false;
                }
                let caret_id = self.block_at_cursor().id.clone();
                let caret_byte = self.cursor.byte_offset;
                let on_block = self.cursor.column.is_none() && self.cursor.block_index == idx;
                self.begin_edit(EditKind::Other);
                self.wrap_block_into_columns(idx, count);
                if on_block {
                    self.cursor = Cursor {
                        block_index: 0,
                        byte_offset: caret_byte,
                        column: Some((idx, 0)),
                    };
                    self.cursor = self.clamp_cursor(self.cursor);
                } else {
                    self.remap_cursor_by_id(&caret_id, caret_byte);
                }
                true
            }
        }
    }

    /// Adds one empty column next to `path`'s column (inside a
    /// group), or pairs `path`'s block into a fresh 2-column group
    /// (ungrouped; `side` < 0 puts the block in the left column).
    pub fn add_column_at(&mut self, path: &Cursor, side: i32) -> bool {
        match path.column {
            Some((top, col)) => {
                let Some(container) = self.blocks.get(top) else {
                    return false;
                };
                if container.kind != BlockKind::Columns {
                    return false;
                }
                let cur = container.columns.as_ref().map(|c| c.len()).unwrap_or(0);
                if cur == 0 || cur >= 5 || col >= cur {
                    return false;
                }
                let insert_at = if side < 0 { col } else { col + 1 }.min(cur);
                let caret_id = self.block_at_cursor().id.clone();
                let caret_byte = self.cursor.byte_offset;
                self.begin_edit(EditKind::Other);
                let block = &mut self.blocks[top];
                Self::sanitize_weights(block);
                block.columns.as_mut().unwrap().insert(
                    insert_at,
                    Document::from_blocks(vec![Block::new(BlockKind::Paragraph, "")]),
                );
                block.column_weights.insert(insert_at, 1.0);
                self.remap_cursor_by_id(&caret_id, caret_byte);
                true
            }
            None => {
                let idx = path.block_index;
                if !self
                    .blocks
                    .get(idx)
                    .is_some_and(|b| b.kind != BlockKind::Columns)
                {
                    return false;
                }
                let caret_id = self.block_at_cursor().id.clone();
                let caret_byte = self.cursor.byte_offset;
                let on_block = self.cursor.column.is_none() && self.cursor.block_index == idx;
                self.begin_edit(EditKind::Other);
                self.wrap_block_into_columns(idx, 2);
                if side < 0 {
                    let cols = self.blocks[idx].columns.as_mut().unwrap();
                    cols.swap(0, 1);
                }
                if on_block {
                    let col = if side < 0 { 1 } else { 0 };
                    self.cursor = Cursor {
                        block_index: 0,
                        byte_offset: caret_byte,
                        column: Some((idx, col)),
                    };
                    self.cursor = self.clamp_cursor(self.cursor);
                } else {
                    self.remap_cursor_by_id(&caret_id, caret_byte);
                }
                true
            }
        }
    }

    /// Pairs the dragged block with a top-level target block into
    /// a fresh 2-column group (gutter drag to a block's edge):
    /// `side` < 0 puts the dragged block left of the target.
    pub fn pair_columns(&mut self, dragged: &Cursor, target: &Cursor, side: i32) -> bool {
        if target.column.is_some() || *dragged == *target {
            return false;
        }
        let Some(dragged_block) = self.block_at_cursor_path(dragged) else {
            return false;
        };
        if dragged_block.kind == BlockKind::Columns {
            return false;
        }
        let target_id = match self.blocks.get(target.block_index) {
            Some(b) if b.kind != BlockKind::Columns => b.id.clone(),
            _ => return false,
        };
        // Segment ids (subtree within the dragged list) in order.
        let seg_end = self.block_subtree_end(dragged);
        let seg_ids: Vec<String> = match dragged.column {
            None => self.blocks[dragged.block_index..seg_end]
                .iter()
                .map(|b| b.id.clone())
                .collect(),
            Some((top, col)) => self.list_at(top, Some(col)).unwrap()[dragged.block_index..seg_end]
                .iter()
                .map(|b| b.id.clone())
                .collect(),
        };
        let caret_id = self.block_at_cursor().id.clone();
        let caret_byte = self.cursor.byte_offset;
        let insert_before = if side < 0 {
            *target
        } else {
            Cursor {
                block_index: self.block_subtree_end(target),
                byte_offset: 0,
                column: None,
            }
        };
        if !self.move_block_to(dragged, &insert_before) {
            return false;
        }
        let Some(tidx) = self.blocks.iter().position(|b| b.id == target_id) else {
            return false;
        };
        self.begin_edit(EditKind::BlockMove);
        self.wrap_block_into_columns(tidx, 2);
        if side < 0 {
            let tpath = Cursor {
                block_index: 0,
                byte_offset: 0,
                column: Some((tidx, 0)),
            };
            if !self.move_block_to_column(&tpath, 1) {
                return false;
            }
        }
        let dest_col = if side < 0 { 0 } else { 1 };
        for id in &seg_ids {
            if let Some(p) = self
                .flat_paths()
                .into_iter()
                .find(|p| self.block_at_cursor_path(p).is_some_and(|b| b.id == *id))
                .filter(|p| p.column.is_none())
            {
                self.move_block_to_column(&p, dest_col);
            }
        }
        self.remap_cursor_by_id(&caret_id, caret_byte);
        true
    }

    /// Appends the block at `path` to the neighbouring column
    /// (left if any, else right) and removes its column — the
    /// "remove column" operation preserves content by appending.
    /// Actually removes the whole column at `path.column`.
    pub fn remove_column(&mut self, path: &Cursor) -> bool {
        let Some((top, col)) = path.column else {
            return false;
        };
        let Some(block) = self.blocks.get(top) else {
            return false;
        };
        let Some(cols) = &block.columns else {
            return false;
        };
        if col >= cols.len() || cols.len() < 2 {
            return false;
        }
        // After removal, the neighbour that receives the content
        // sits at col-1 (or 0 when removing the first column).
        let target = if col > 0 { col - 1 } else { 0 };
        self.begin_edit(EditKind::Other);
        Self::sanitize_weights(&mut self.blocks[top]);
        let caret_id = self.block_at_cursor().id.clone();
        let caret_byte = self.cursor.byte_offset;
        let block = &mut self.blocks[top];
        let cols = block.columns.as_mut().unwrap();
        let removed = cols.remove(col);
        cols[target].blocks.extend(removed.blocks);
        block.column_weights.remove(col);
        self.normalize_columns();
        if let Some(p) = self.flat_paths().into_iter().find(|p| {
            self.block_at_cursor_path(p)
                .is_some_and(|b| b.id == caret_id)
        }) {
            self.cursor = Cursor {
                block_index: p.block_index,
                byte_offset: caret_byte,
                column: p.column,
            };
            self.cursor = self.clamp_cursor(self.cursor);
        }
        true
    }

    /// Moves the block at `path` to the end of column `target`
    /// in the same container. Returns false if already there.
    pub fn move_block_to_column(&mut self, path: &Cursor, target: usize) -> bool {
        let Some((top, src_col)) = path.column else {
            return false;
        };
        if src_col == target {
            return false;
        }
        // Append sentinel: block_index == dst list len.
        let dst_len = self
            .list_at(top, Some(target))
            .map(|l| l.len())
            .unwrap_or(0);
        let insert_before = Cursor {
            block_index: dst_len,
            byte_offset: 0,
            column: Some((top, target)),
        };
        self.move_block_to(path, &insert_before)
    }

    /// Dissolves the container at `path`'s top index (all columns'
    /// blocks splice into the top level in reading order).
    pub fn ungroup_columns(&mut self, path: &Cursor) -> bool {
        let top = match path.column {
            Some((top, _)) => top,
            None => path.block_index,
        };
        if !self
            .blocks
            .get(top)
            .is_some_and(|b| b.kind == BlockKind::Columns)
        {
            return false;
        }
        let caret_id = self.block_at_cursor().id.clone();
        let caret_byte = self.cursor.byte_offset;
        self.begin_edit(EditKind::Other);
        let container = self.blocks.remove(top);
        let mut blocks: Vec<Block> = Vec::new();
        if let Some(cols) = container.columns {
            for doc in cols {
                blocks.extend(doc.blocks);
            }
        }
        if blocks.is_empty() {
            blocks.push(Block::new(BlockKind::Paragraph, ""));
        }
        for (i, b) in blocks.into_iter().enumerate() {
            self.blocks.insert(top + i, b);
        }
        if let Some(p) = self.flat_paths().into_iter().find(|p| {
            self.block_at_cursor_path(p)
                .is_some_and(|b| b.id == caret_id)
        }) {
            self.cursor = Cursor {
                block_index: p.block_index,
                byte_offset: caret_byte,
                column: p.column,
            };
            self.cursor = self.clamp_cursor(self.cursor);
        }
        self.selection_anchor = None;
        true
    }

    /// Adjusts the two weights adjacent to `boundary` by `delta`
    /// (keeping their sum), clamped so neither drops below
    /// `min_weight`. Pure helper for separator drags.
    pub fn resized_weights(
        weights: &[f32],
        boundary: usize,
        delta: f32,
        min_weight: f32,
    ) -> Vec<f32> {
        let mut out = weights.to_vec();
        if boundary + 1 >= out.len() {
            return out;
        }
        let pair = out[boundary] + out[boundary + 1];
        if pair <= min_weight * 2.0 {
            return out;
        }
        let new_left = (out[boundary] + delta).clamp(min_weight, pair - min_weight);
        out[boundary + 1] = pair - new_left;
        out[boundary] = new_left;
        out
    }

    /// Sets the container's exact column count (2..=5): grows with
    /// empty columns, shrinks by appending trailing columns' blocks
    /// to the new last column. Works from any member path or the
    /// container path itself.
    pub fn set_column_count(&mut self, path: &Cursor, count: usize) -> bool {
        let top = match path.column {
            Some((top, _)) => top,
            None => path.block_index,
        };
        let Some(block) = self.blocks.get(top) else {
            return false;
        };
        if block.kind != BlockKind::Columns {
            return false;
        }
        let count = count.clamp(2, 5);
        let cur = block.columns.as_ref().map(|c| c.len()).unwrap_or(0);
        if cur == count {
            return false;
        }
        let caret_id = self.block_at_cursor().id.clone();
        let caret_byte = self.cursor.byte_offset;
        self.begin_edit(EditKind::Other);
        let block = &mut self.blocks[top];
        if count > cur {
            for _ in cur..count {
                block
                    .columns
                    .as_mut()
                    .unwrap()
                    .push(Document::from_blocks(vec![Block::new(
                        BlockKind::Paragraph,
                        "",
                    )]));
                block.column_weights.push(1.0);
            }
        } else {
            while block.columns.as_ref().unwrap().len() > count {
                let removed = block.columns.as_mut().unwrap().pop().unwrap();
                let last = block.columns.as_mut().unwrap().last_mut().unwrap();
                last.blocks.extend(removed.blocks);
                block.column_weights.pop();
            }
        }
        self.normalize_columns();
        self.remap_cursor_by_id(&caret_id, caret_byte);
        true
    }

    /// Starts a column-resize drag (one undo step for the drag).
    pub fn begin_column_resize(&mut self) {
        self.begin_edit(EditKind::Other);
    }

    /// Sets a container's column weights without its own undo step
    /// (live resize drags call `begin_column_resize` first).
    pub fn set_column_weights(&mut self, top: usize, weights: Vec<f32>) {
        if let Some(block) = self.blocks.get_mut(top)
            && block.kind == BlockKind::Columns
        {
            block.column_weights = weights;
            Self::sanitize_weights(block);
            self.revision += 1;
        }
    }

    /// Toggles bold on the selection (adds it unless every selected
    /// character already has it). No-op without a selection.
    pub fn toggle_bold(&mut self) {
        self.toggle_mark_selection(MarkToggle::Bold);
    }

    pub fn toggle_italic(&mut self) {
        self.toggle_mark_selection(MarkToggle::Italic);
    }

    pub fn toggle_underline(&mut self) {
        self.toggle_mark_selection(MarkToggle::Underline);
    }

    fn toggle_mark_selection(&mut self, which: MarkToggle) {
        let Some((start, end)) = self.selection_range() else {
            return;
        };
        let paths = self.flat_paths();
        let (Some(sp), Some(ep)) = (self.flat_pos_of(&start), self.flat_pos_of(&end)) else {
            return;
        };
        self.begin_edit(EditKind::Other);
        for (i, path) in paths[sp..=ep].iter().enumerate() {
            let block_len = self
                .block_at_cursor_path(path)
                .map(|b| b.byte_len())
                .unwrap_or(0);
            let seg_start = if i == 0 { start.byte_offset } else { 0 };
            let seg_end = if i == ep - sp {
                end.byte_offset
            } else {
                block_len
            };
            if seg_start >= seg_end {
                continue;
            }
            let Some(block) = self.block_at_cursor_path_mut(path) else {
                continue;
            };
            // Does every character in range already carry the mark?
            let mut all_have = true;
            {
                let mut pos = 0usize;
                for span in &block.content {
                    let span_end = pos + span.text.len();
                    if span_end > seg_start && pos < seg_end {
                        let has = match which {
                            MarkToggle::Bold => span.bold,
                            MarkToggle::Italic => span.italic,
                            MarkToggle::Underline => span.underline,
                        };
                        if !has {
                            all_have = false;
                            break;
                        }
                    }
                    pos = span_end;
                }
            }
            let (left, rest) = split_content(&block.content, seg_start);
            let (mut mid, right) = split_content(&rest, seg_end - seg_start);
            for span in &mut mid {
                let value = !all_have;
                match which {
                    MarkToggle::Bold => span.bold = value,
                    MarkToggle::Italic => span.italic = value,
                    MarkToggle::Underline => span.underline = value,
                }
            }
            let mut merged = left;
            merged.extend(mid);
            merged.extend(right);
            normalize_spans(&mut merged);
            block.content = merged;
        }
    }

    /// Applies a link to the current selection. Returns whether it applied.
    pub fn set_link_on_selection(&mut self, url: String) -> bool {
        let Some((start, end)) = self.selection_range() else {
            return false;
        };
        let paths = self.flat_paths();
        let (Some(sp), Some(ep)) = (self.flat_pos_of(&start), self.flat_pos_of(&end)) else {
            return false;
        };
        self.begin_edit(EditKind::Other);
        for (i, path) in paths[sp..=ep].iter().enumerate() {
            let block_len = self
                .block_at_cursor_path(path)
                .map(|b| b.byte_len())
                .unwrap_or(0);
            let seg_start = if i == 0 { start.byte_offset } else { 0 };
            let seg_end = if i == ep - sp {
                end.byte_offset
            } else {
                block_len
            };
            if seg_start < seg_end
                && let Some(block) = self.block_at_cursor_path_mut(path)
            {
                apply_op_to_range(
                    &mut block.content,
                    seg_start..seg_end,
                    MarkOp::Link(url.clone()),
                );
            }
        }
        true
    }

    /// Applies a typed link target to the current selection.
    pub fn set_link_target_on_selection(&mut self, target: LinkTarget) -> bool {
        self.set_link_on_selection(target.href())
    }

    /// Replaces the plain-text byte range `[start, end)` of one
    /// block with a single span (used by the `[[` link completion:
    /// the typed `[[query` becomes a linked title span). The caret
    /// lands just after the inserted span. One undo step.
    pub fn replace_block_range_with_span(
        &mut self,
        path: &Cursor,
        start: usize,
        end: usize,
        span: InlineSpan,
    ) -> bool {
        let Some(block) = self.block_at_cursor_path(path) else {
            return false;
        };
        let len = block.byte_len();
        let start = start.min(len);
        let end = end.clamp(start, len);
        self.begin_edit(EditKind::Other);
        let block = self.block_at_cursor_path_mut(path).unwrap();
        delete_content_range(&mut block.content, start..end);
        let inserted_len = span.text.len();
        insert_spans_into_content(&mut block.content, start, vec![span]);
        self.cursor = self.same_list_cursor(path, path.block_index, start + inserted_len);
        self.selection_anchor = None;
        true
    }

    /// Converts `$…$` pairs in one block to inline-math spans
    /// (delimiters removed, inner range marked). Called after
    /// typing/pasting so typed math becomes math while typing.
    /// Guards against currency text (`$5 and $10`): the inner text
    /// must not start/end with whitespace, must be single-line,
    /// and must look math-ish (a command/script char, or a short
    /// whitespace-free token). Returns whether anything converted.
    pub fn convert_inline_math_in_block(&mut self, path: &Cursor) -> bool {
        let Some(block) = self.block_at_cursor_path(path) else {
            return false;
        };
        if matches!(
            block.kind,
            BlockKind::Code | BlockKind::Math | BlockKind::Diagram | BlockKind::Divider
        ) {
            return false;
        }
        // Cheap early-out on the spans themselves (this runs on
        // every keystroke): no concatenation unless a `$` exists.
        if !block
            .content
            .iter()
            .any(|s| s.text.as_bytes().contains(&b'$'))
        {
            return false;
        }
        // Ranges already math/code: a `$` inside them is literal.
        // Built in span order, hence sorted and non-overlapping.
        let mut guarded: Vec<(usize, usize)> = Vec::new();
        {
            let mut pos = 0usize;
            for span in &block.content {
                if span.math || span.code {
                    guarded.push((pos, pos + span.text.len()));
                }
                pos += span.text.len();
            }
        }
        let owned_text: String;
        let text: &str = if block.content.len() == 1 {
            &block.content[0].text
        } else {
            owned_text = block.plain_text();
            &owned_text
        };
        let bytes = text.as_bytes();
        let mut pairs: Vec<(usize, usize)> = Vec::new();
        let mut i = 0usize;
        let mut gi = 0usize;
        while i < bytes.len() {
            while gi < guarded.len() && guarded[gi].1 <= i {
                gi += 1;
            }
            let in_guarded = gi < guarded.len() && guarded[gi].0 <= i && i < guarded[gi].1;
            if bytes[i] == b'$'
                && !in_guarded
                && let Some(rel_close) = text[i + 1..].find('$')
            {
                let close = i + 1 + rel_close;
                let mut gj = gi;
                while gj < guarded.len() && guarded[gj].1 <= close {
                    gj += 1;
                }
                let close_guarded =
                    gj < guarded.len() && guarded[gj].0 <= close && close < guarded[gj].1;
                let inner = &text[i + 1..close];
                let mathish = inner.contains(['\\', '^', '_', '{', '}'])
                    || (!inner.contains(char::is_whitespace)
                        && inner.chars().count() <= 24
                        && inner
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_alphabetic() || c == '\\'));
                if !inner.is_empty()
                    && !inner.contains('\n')
                    && !inner.starts_with(char::is_whitespace)
                    && !inner.ends_with(char::is_whitespace)
                    && mathish
                    && !close_guarded
                {
                    pairs.push((i, close));
                    i = close + 1;
                    continue;
                }
            }
            i += 1;
        }
        if pairs.is_empty() {
            return false;
        }
        self.begin_edit(EditKind::Other);
        // Right-to-left so earlier offsets stay valid.
        for &(open, close) in pairs.iter().rev() {
            let content = &mut self.block_at_cursor_path_mut(path).unwrap().content;
            delete_content_range(content, close..close + 1);
            delete_content_range(content, open..open + 1);
            apply_mark_to_range(content, open..close - 1, InlineMark::Math);
            if self.cursor.block_index == path.block_index && self.cursor.column == path.column {
                if self.cursor.byte_offset > close {
                    self.cursor.byte_offset -= 2;
                } else if self.cursor.byte_offset > open {
                    self.cursor.byte_offset -= 1;
                }
            }
        }
        true
    }

    /// Equation numbers by block id, in document order (Math
    /// blocks only): the first Math block is `(1)`, and so on.
    pub fn equation_numbers(&self) -> std::collections::HashMap<String, usize> {
        let mut out = std::collections::HashMap::new();
        let mut next = 0usize;
        fn count(
            blocks: &[Block],
            out: &mut std::collections::HashMap<String, usize>,
            next: &mut usize,
        ) {
            for block in blocks {
                if block.kind == BlockKind::Math {
                    *next += 1;
                    out.insert(block.id.clone(), *next);
                } else if block.kind == BlockKind::Columns
                    && let Some(cols) = &block.columns
                {
                    for col in cols {
                        count(&col.blocks, out, next);
                    }
                }
            }
        }
        count(&self.blocks, &mut out, &mut next);
        out
    }

    /// Executes a slash command on the current block: consumes the
    /// leading `/` (typed into an empty block to open the menu) and
    /// transforms the block to `kind`. A divider transform also inserts
    /// a fresh paragraph below it. One undo step.
    pub fn execute_slash_command(&mut self, kind: BlockKind) -> bool {
        let plain = self.block_at_cursor().plain_text();
        if !plain.starts_with('/') {
            return false;
        }
        self.begin_edit(EditKind::Other);
        if let Some(range) = self.selection_range() {
            self.delete_range_internal(range);
        }
        delete_content_range(&mut self.block_at_cursor_mut().content, 0..1);
        self.cursor.byte_offset = 0;
        let idx = self.cursor.block_index;
        {
            let block = self.block_at_cursor_mut();
            block.kind = kind;
            block.level = 0;
            block.checked = false;
            block.language = None;
            block.attachment_id = None;
            block.table = None;
            block.columns = None;
            block.column_weights.clear();
            block.callout_kind = CalloutKind::Note;
            block.collapsed = false;
            block.database_ref = None;
            if kind == BlockKind::Divider {
                block.content = Vec::new();
            }
            if kind == BlockKind::Table {
                block.table = Some(TableData::default_grid());
                block.content = Vec::new();
            }
        }
        self.selection_anchor = None;
        if kind == BlockKind::Divider {
            let new_block = Block::new(BlockKind::Paragraph, "");
            self.cursor_list_mut().insert(idx + 1, new_block);
            self.cursor = self.same_list_cursor(&self.cursor, idx + 1, 0);
        }
        true
    }

    /// Attaches media bytes (by attachment ID) to a block.
    pub fn set_block_attachment(&mut self, path: &Cursor, attachment_id: String) -> bool {
        if self.block_at_cursor_path(path).is_none() {
            return false;
        }
        self.begin_edit(EditKind::Other);
        self.block_at_cursor_path_mut(path).unwrap().attachment_id = Some(attachment_id);
        true
    }

    /// Collects all `page:<id>` link target IDs referenced in this document.
    pub fn linked_page_ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        for block in &self.blocks {
            for span in &block.content {
                if let Some(LinkTarget::Page(id)) = span.link_target() {
                    ids.push(id);
                }
            }
            if let Some(cols) = &block.columns {
                for col in cols {
                    ids.extend(col.linked_page_ids());
                }
            }
        }
        ids.sort();
        ids.dedup();
        ids
    }

    /// Updates display text of any `page:<id>` link span whose target ID
    /// is present in `titles`. Returns `true` if any span was updated.
    pub fn sync_page_link_labels(
        &mut self,
        titles: &std::collections::HashMap<String, String>,
    ) -> bool {
        fn sync_blocks(
            blocks: &mut [Block],
            titles: &std::collections::HashMap<String, String>,
        ) -> bool {
            let mut changed = false;
            for block in blocks {
                for span in &mut block.content {
                    if let Some(LinkTarget::Page(id)) = span.link_target()
                        && let Some(title) = titles.get(&id)
                        && !title.is_empty()
                        && span.text != *title
                    {
                        span.text = title.clone();
                        changed = true;
                    }
                }
                if let Some(cols) = &mut block.columns {
                    for col in cols {
                        changed |= sync_blocks(&mut col.blocks, titles);
                    }
                }
            }
            changed
        }
        let changed = sync_blocks(&mut self.blocks, titles);
        if changed {
            self.revision = self.revision.wrapping_add(1);
        }
        changed
    }

    /// Sets the target database reference on a `DatabaseView` block.
    pub fn set_block_database_ref(
        &mut self,
        path: &Cursor,
        database_ref: Option<DatabaseRef>,
    ) -> bool {
        if self.block_at_cursor_path(path).is_none() {
            return false;
        }
        self.begin_edit(EditKind::Other);
        let block = self.block_at_cursor_path_mut(path).unwrap();
        block.database_ref = database_ref;
        true
    }

    /// Sets the display label of a `DatabaseView` block directly (bypassing
    /// interactive text-edit guards).
    pub fn set_database_view_label(&mut self, path: &Cursor, label: &str) -> bool {
        let Some(block) = self.block_at_cursor_path_mut(path) else {
            return false;
        };
        if block.kind != BlockKind::DatabaseView {
            return false;
        }
        block.content = if label.is_empty() {
            Vec::new()
        } else {
            vec![InlineSpan::new(label)]
        };
        self.revision = self.revision.wrapping_add(1);
        true
    }

    /// Upgrades database references on a loaded document:
    /// - Paragraphs consisting solely of a `page:<id>` link to a database
    ///   page become non-editable `DatabaseView` button blocks.
    /// - Existing `DatabaseView` buttons refresh their display label from
    ///   the current database title (markdown only stores the db id).
    ///
    /// `db_by_page` maps database page id -> (database id, title);
    /// `title_by_db` maps database id -> title. Returns true on a change.
    pub fn upgrade_database_buttons(
        &mut self,
        db_by_page: &HashMap<String, (String, String)>,
        title_by_db: &HashMap<String, String>,
    ) -> bool {
        fn upgrade_list(
            blocks: &mut [Block],
            db_by_page: &HashMap<String, (String, String)>,
            title_by_db: &HashMap<String, String>,
        ) -> bool {
            let mut changed = false;
            for block in blocks.iter_mut() {
                if let Some(cols) = block.columns.as_mut() {
                    for col in cols.iter_mut() {
                        changed |= upgrade_list(&mut col.blocks, db_by_page, title_by_db);
                    }
                }
                match block.kind {
                    BlockKind::DatabaseView => {
                        let title = block
                            .database_ref
                            .as_ref()
                            .and_then(|r| title_by_db.get(&r.database_id))
                            .cloned();
                        if let Some(title) = title
                            && !title.is_empty()
                            && block.plain_text() != title
                        {
                            block.content = vec![InlineSpan::new(title)];
                            changed = true;
                        }
                    }
                    BlockKind::Paragraph if block.content.len() == 1 => {
                        let target = block.content[0]
                            .link
                            .as_deref()
                            .and_then(|href| match LinkTarget::parse(href) {
                                LinkTarget::Page(id) => Some(id),
                                _ => None,
                            });
                        if let Some((db_id, title)) = target.and_then(|id| db_by_page.get(&id)) {
                            block.kind = BlockKind::DatabaseView;
                            block.database_ref = Some(DatabaseRef {
                                database_id: db_id.clone(),
                                view_id: None,
                            });
                            block.content = vec![InlineSpan::new(title.clone())];
                            block.level = 0;
                            changed = true;
                        }
                    }
                    _ => {}
                }
            }
            changed
        }
        if upgrade_list(&mut self.blocks, db_by_page, title_by_db) {
            self.revision = self.revision.wrapping_add(1);
            true
        } else {
            false
        }
    }

    /// Removes the block at the current cursor (leaving at least one empty
    /// paragraph in the document).
    pub fn remove_block_at_cursor(&mut self) -> bool {
        self.cursor = self.clamp_cursor(self.cursor);
        let idx = self.cursor.block_index;
        self.begin_edit(EditKind::Other);
        let list = self.cursor_list_mut();
        if idx >= list.len() {
            return false;
        }
        list.remove(idx);
        if list.is_empty() {
            list.push(Block::new(BlockKind::Paragraph, ""));
        }
        let next_idx = idx.min(list.len() - 1);
        self.cursor = self.same_list_cursor(&self.cursor, next_idx, 0);
        self.selection_anchor = None;
        true
    }

    /// Flips a todo block's checked state. Returns whether it applied.
    pub fn toggle_checked(&mut self, path: &Cursor) -> bool {
        let Some(block) = self.block_at_cursor_path(path) else {
            return false;
        };
        if block.kind != BlockKind::Todo {
            return false;
        }
        self.begin_edit(EditKind::Other);
        let block = self.block_at_cursor_path_mut(path).unwrap();
        block.checked = !block.checked;
        true
    }

    /// Replaces one cell of a Table block (creating rows/columns
    /// as needed). Used by the grid cell editor.
    pub fn set_table_cell(
        &mut self,
        path: &Cursor,
        row: usize,
        col: usize,
        spans: Vec<InlineSpan>,
    ) -> bool {
        let Some(block) = self.block_at_cursor_path(path) else {
            return false;
        };
        if block.kind != BlockKind::Table {
            return false;
        }
        // ensure_shape caps growth (4096 cols / 262k cells); edits
        // beyond the ensured shape are refused, never indexed blind.
        if row >= 4096 || col >= 4096 {
            return false;
        }
        self.begin_edit(EditKind::Other);
        let table = self
            .block_at_cursor_path_mut(path)
            .unwrap()
            .table
            .get_or_insert_with(TableData::default_grid);
        table.ensure_shape(row, col);
        let Some(row_cells) = table.rows.get_mut(row) else {
            return false;
        };
        let Some(cell) = row_cells.get_mut(col) else {
            return false;
        };
        *cell = spans;
        true
    }

    /// Appends an empty row to a Table block.
    pub fn push_table_row(&mut self, path: &Cursor) -> bool {
        let Some(block) = self.block_at_cursor_path(path) else {
            return false;
        };
        if block.kind != BlockKind::Table {
            return false;
        }
        // Refuse growth past the total-cell cap (rows would
        // otherwise grow unbounded via repeated appends).
        let cur_cols = block.table.as_ref().map(|t| t.cols().max(1)).unwrap_or(2);
        if block
            .table
            .as_ref()
            .is_some_and(|t| t.rows.len() >= MAX_TABLE_CELLS / cur_cols)
        {
            return false;
        }
        self.begin_edit(EditKind::Other);
        let table = self
            .block_at_cursor_path_mut(path)
            .unwrap()
            .table
            .get_or_insert_with(TableData::default_grid);
        let cols = table.cols().max(1);
        table.align.resize(cols, CellAlign::Left);
        table.rows.push(vec![Vec::new(); cols]);
        true
    }

    /// Sets the alert variant of a Callout block.
    /// Sets a block's paragraph alignment. One undo step.
    pub fn set_block_align_at(&mut self, path: &Cursor, align: BlockAlign) -> bool {
        let Some(block) = self.block_at_cursor_path(path) else {
            return false;
        };
        if block.align == align {
            return false;
        }
        self.begin_edit(EditKind::Other);
        self.block_at_cursor_path_mut(path).unwrap().align = align;
        true
    }

    /// Sets (or clears) a block's font-family override.
    pub fn set_block_font_at(&mut self, path: &Cursor, font: Option<String>) -> bool {
        let Some(block) = self.block_at_cursor_path(path) else {
            return false;
        };
        let font = font
            .map(|f| f.trim().to_string())
            .filter(|f| !f.is_empty() && f.chars().count() <= 128);
        if block.font == font {
            return false;
        }
        self.begin_edit(EditKind::Other);
        self.block_at_cursor_path_mut(path).unwrap().font = font;
        true
    }

    /// Applies a text color to every span in a block (table cells
    /// included). `None` clears it. Returns whether anything changed.
    pub fn set_block_text_color(&mut self, path: &Cursor, color: Option<NamedColor>) -> bool {
        self.apply_block_span_color(path, color, false)
    }

    /// Applies a highlight color to every span in a block.
    pub fn set_block_highlight(&mut self, path: &Cursor, color: Option<NamedColor>) -> bool {
        self.apply_block_span_color(path, color, true)
    }

    fn apply_block_span_color(
        &mut self,
        path: &Cursor,
        color: Option<NamedColor>,
        highlight: bool,
    ) -> bool {
        let Some(block) = self.block_at_cursor_path(path) else {
            return false;
        };
        let changed = block.all_spans().iter().any(|s| {
            if highlight {
                s.highlight != color
            } else {
                s.color != color
            }
        });
        if !changed {
            return false;
        }
        self.begin_edit(EditKind::Other);
        self.apply_span_color_to_block(path, color, highlight);
        true
    }

    /// Color application without its own undo step (caller has
    /// begun the edit and checked something actually changes).
    fn apply_span_color_to_block(
        &mut self,
        path: &Cursor,
        color: Option<NamedColor>,
        highlight: bool,
    ) {
        let Some(block) = self.block_at_cursor_path_mut(path) else {
            return;
        };
        let apply = |span: &mut InlineSpan| {
            if highlight {
                span.highlight = color;
            } else {
                span.color = color;
            }
        };
        for span in &mut block.content {
            apply(span);
        }
        if let Some(table) = &mut block.table {
            for row in &mut table.rows {
                for cell in row.iter_mut() {
                    for span in cell.iter_mut() {
                        apply(span);
                    }
                }
            }
        }
    }

    /// Converts every selected block to `kind` as one undo step
    /// (blocks already of that kind, and Columns conversions
    /// inside a column, are skipped). Paths are re-resolved by
    /// id per block since conversions can shift indexes (a
    /// divider gains a paragraph below; a container splices).
    pub fn set_selected_blocks_kind(&mut self, kind: BlockKind) -> bool {
        self.prune_selected_blocks();
        if self.selected_blocks.is_empty() {
            return false;
        }
        let ids: Vec<String> = self.selected_blocks.iter().cloned().collect();
        let any_applicable = ids
            .iter()
            .filter_map(|id| self.path_for_block_id(id))
            .any(|p| {
                self.block_at_cursor_path(&p).is_some_and(|b| {
                    b.kind != kind
                        && !(kind == BlockKind::Columns
                            && (b.kind == BlockKind::Columns || p.column.is_some()))
                })
            });
        if !any_applicable {
            return false;
        }
        self.begin_edit(EditKind::Other);
        let mut changed = false;
        for id in &ids {
            let Some(path) = self.path_for_block_id(id) else {
                continue;
            };
            changed |= self.set_block_kind_inner(&path, kind);
        }
        if changed {
            self.cursor = self.clamp_cursor(self.cursor);
        }
        changed
    }

    /// Sets paragraph alignment on every selected block as one
    /// undo step. Returns whether anything changed.
    pub fn set_selected_blocks_align(&mut self, align: BlockAlign) -> bool {
        self.prune_selected_blocks();
        let paths = self.selected_block_paths();
        if !paths
            .iter()
            .filter_map(|p| self.block_at_cursor_path(p))
            .any(|b| b.align != align)
        {
            return false;
        }
        self.begin_edit(EditKind::Other);
        for path in &paths {
            if let Some(block) = self.block_at_cursor_path_mut(path) {
                block.align = align;
            }
        }
        true
    }

    /// Sets (or clears) the font override on every selected
    /// block as one undo step. Returns whether anything changed.
    pub fn set_selected_blocks_font(&mut self, font: Option<String>) -> bool {
        self.prune_selected_blocks();
        let font = font
            .map(|f| f.trim().to_string())
            .filter(|f| !f.is_empty() && f.chars().count() <= 128);
        let paths = self.selected_block_paths();
        if !paths
            .iter()
            .filter_map(|p| self.block_at_cursor_path(p))
            .any(|b| b.font != font)
        {
            return false;
        }
        self.begin_edit(EditKind::Other);
        for path in &paths {
            if let Some(block) = self.block_at_cursor_path_mut(path) {
                block.font = font.clone();
            }
        }
        true
    }

    /// Applies a text color (`highlight=false`) or highlight
    /// color to every span of every selected block as one undo
    /// step. Returns whether anything changed.
    fn set_selected_blocks_span_color(
        &mut self,
        color: Option<NamedColor>,
        highlight: bool,
    ) -> bool {
        self.prune_selected_blocks();
        let paths = self.selected_block_paths();
        let any_changed = paths
            .iter()
            .filter_map(|p| self.block_at_cursor_path(p))
            .any(|b| {
                b.all_spans().iter().any(|s| {
                    if highlight {
                        s.highlight != color
                    } else {
                        s.color != color
                    }
                })
            });
        if !any_changed {
            return false;
        }
        self.begin_edit(EditKind::Other);
        for path in &paths {
            self.apply_span_color_to_block(path, color, highlight);
        }
        true
    }

    pub fn set_selected_blocks_text_color(&mut self, color: Option<NamedColor>) -> bool {
        self.set_selected_blocks_span_color(color, false)
    }

    pub fn set_selected_blocks_highlight(&mut self, color: Option<NamedColor>) -> bool {
        self.set_selected_blocks_span_color(color, true)
    }

    pub fn set_callout_kind(&mut self, path: &Cursor, kind: CalloutKind) -> bool {
        let Some(block) = self.block_at_cursor_path(path) else {
            return false;
        };
        if block.kind != BlockKind::Callout {
            return false;
        }
        self.begin_edit(EditKind::Other);
        self.block_at_cursor_path_mut(path).unwrap().callout_kind = kind;
        true
    }

    /// Flips a Toggle block's collapsed state.
    pub fn toggle_collapsed(&mut self, path: &Cursor) -> bool {
        let Some(block) = self.block_at_cursor_path(path) else {
            return false;
        };
        if block.kind != BlockKind::Toggle {
            return false;
        }
        self.begin_edit(EditKind::Other);
        let now_collapsed = {
            let block = self.block_at_cursor_path_mut(path).unwrap();
            block.collapsed = !block.collapsed;
            block.collapsed
        };
        if now_collapsed && self.is_block_hidden_path(&self.cursor) {
            self.cursor = Cursor {
                block_index: path.block_index,
                byte_offset: 0,
                column: path.column,
            };
            self.selection_anchor = None;
        }
        true
    }

    pub fn delete_word_left(&mut self) {
        if self.has_selection() {
            self.delete_selection();
            return;
        }
        if self.flat_pos_of(&self.cursor) == Some(0) && self.cursor.byte_offset == 0 {
            return;
        }
        self.begin_edit(EditKind::Deleting);
        let end = self.cursor;
        self.move_word_left_inner();
        let start = self.cursor;
        self.delete_range_internal((start, end));
    }

    pub fn delete_word_right(&mut self) {
        if self.has_selection() {
            self.delete_selection();
            return;
        }
        let paths = self.flat_paths();
        let at_last = self
            .flat_pos_of(&self.cursor)
            .is_some_and(|p| p + 1 >= paths.len());
        if at_last && self.cursor.byte_offset >= self.block_at_cursor().byte_len() {
            return;
        }
        self.begin_edit(EditKind::Deleting);
        let start = self.cursor;
        self.move_word_right_inner();
        let end = self.cursor;
        self.delete_range_internal((start, end));
    }

    fn delete_range_internal(&mut self, (start, end): (Cursor, Cursor)) {
        let paths = self.flat_paths();
        let (Some(sp), Some(ep)) = (self.flat_pos_of(&start), self.flat_pos_of(&end)) else {
            self.cursor = start;
            self.selection_anchor = None;
            return;
        };
        // Database buttons are non-editable and are only removed
        // through the database deletion confirmation dialog.
        if paths[sp..=ep].iter().any(|p| {
            self.block_at_cursor_path(p)
                .is_some_and(|b| b.is_non_editable_link())
        }) {
            self.cursor = start;
            self.selection_anchor = None;
            return;
        }
        // Remember the start block's id so the cursor can be
        // remapped after column normalization (dissolving a
        // container shifts top-level indices at/after it).
        let start_id = self
            .block_at_cursor_path(&start)
            .map(|b| b.id.clone())
            .unwrap_or_default();
        if sp == ep {
            if let Some(block) = self.block_at_cursor_path_mut(&start) {
                delete_content_range(&mut block.content, start.byte_offset..end.byte_offset);
            }
        } else {
            let (_, tail) = split_content(
                &self.block_at_cursor_path(&end).unwrap().content,
                end.byte_offset,
            );
            let (head, _) = split_content(
                &self.block_at_cursor_path(&start).unwrap().content,
                start.byte_offset,
            );
            let mut merged = head;
            merged.extend(tail);
            normalize_spans(&mut merged);
            self.block_at_cursor_path_mut(&start).unwrap().content = merged;
            // Remove fully covered blocks back-to-front so earlier
            // flat paths stay valid while deleting.
            for fp in (sp + 1..=ep).rev() {
                self.remove_block_at_path(&paths[fp]);
            }
        }
        self.reset_format_if_empty_path(&start);
        self.normalize_columns();
        // Remap the cursor by block id (normalization may have
        // spliced/dissolved containers around it).
        let remapped = self
            .flat_paths()
            .into_iter()
            .find(|p| {
                self.block_at_cursor_path(p)
                    .is_some_and(|b| b.id == start_id)
            })
            .map(|p| Cursor {
                block_index: p.block_index,
                byte_offset: start.byte_offset,
                column: p.column,
            });
        self.cursor = remapped.map(|c| self.clamp_cursor(c)).unwrap_or(start);
        self.selection_anchor = None;
    }

    // ----- markdown shortcuts ---------------------------------------------

    /// If the text before the cursor completes a block shortcut pattern
    /// (`# `, `- [ ] `, `---`, ...), convert the block. Returns whether a
    /// conversion happened. Part of the current typing undo step.
    fn try_block_markdown_shortcut(&mut self) -> bool {
        self.cursor = self.clamp_cursor(self.cursor);
        let idx = self.cursor.block_index;
        let current_kind = self.cursor_list()[idx].kind;
        // ```rust<space>: a freshly-created code block whose entire
        // content is one bare word plus the triggering space captures
        // that word as its syntax-highlighting language.
        if current_kind == BlockKind::Code {
            let cursor = self.cursor.byte_offset;
            let whole = self.cursor_list()[idx].byte_len() == cursor
                && self.cursor_list()[idx].language.is_none();
            if whole && cursor > 1 && cursor <= 32 {
                let before = self.cursor_list()[idx].text_range(0, cursor);
                if let Some(word) = before.strip_suffix(' ')
                    && !word.is_empty()
                    && word.len() <= 20
                    && !word.contains('\n')
                    && word
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "+#_-".contains(c))
                {
                    delete_content_range(&mut self.cursor_list_mut()[idx].content, 0..cursor);
                    self.cursor_list_mut()[idx].language = Some(word.to_owned());
                    self.cursor.byte_offset = 0;
                    self.selection_anchor = None;
                    return true;
                }
            }
            return false;
        }
        // `> ` already converted the block to a quote; completing
        // `[!note] ` inside it turns it into a callout instead.
        if current_kind == BlockKind::Quote {
            let cursor = self.cursor.byte_offset;
            if self.cursor_list()[idx].byte_len() == cursor && cursor <= 32 {
                let before = self.cursor_list()[idx].text_range(0, cursor);
                if let Some(inner) = before
                    .strip_prefix("[!")
                    .and_then(|s| s.strip_suffix("] "))
                    .filter(|inner| {
                        !inner.is_empty() && inner.chars().all(|c| c.is_ascii_alphabetic())
                    })
                {
                    let callout_kind = CalloutKind::from_name(inner).unwrap_or_default();
                    delete_content_range(&mut self.cursor_list_mut()[idx].content, 0..cursor);
                    let block = &mut self.cursor_list_mut()[idx];
                    block.kind = BlockKind::Callout;
                    block.callout_kind = callout_kind;
                    self.cursor.byte_offset = 0;
                    self.selection_anchor = None;
                    return true;
                }
            }
            return false;
        }
        if current_kind != BlockKind::Paragraph && current_kind != BlockKind::BulletList {
            return false;
        }
        // All patterns are short prefixes at the block start; only the
        // first `cursor` bytes are needed, and only when the cursor is
        // still within pattern reach.
        let cursor = self.cursor.byte_offset;
        if cursor > 64 {
            return false;
        }
        let plain_prefix = self.cursor_list()[idx].text_range(0, cursor);
        let prefix = plain_prefix.as_str();

        // "- [ ] " first becomes a bullet at "- "; completing "[ ] " in a
        // bullet block then converts it to a todo.
        if current_kind == BlockKind::BulletList && prefix == "[ ] " {
            delete_content_range(&mut self.cursor_list_mut()[idx].content, 0..4);
            self.cursor_list_mut()[idx].kind = BlockKind::Todo;
            self.cursor_list_mut()[idx].checked = false;
            self.cursor.byte_offset = 0;
            self.selection_anchor = None;
            return true;
        }
        if current_kind != BlockKind::Paragraph {
            return false;
        }

        let (kind, pattern_len, new_level): (BlockKind, usize, u32) = if prefix == "---" {
            (BlockKind::Divider, 3, 0)
        } else if prefix == "```" {
            (BlockKind::Code, 3, 0)
        } else if prefix == "- [ ] " || prefix == "* [ ] " {
            (BlockKind::Todo, 6, self.cursor_list()[idx].level)
        } else if prefix == "###### " {
            (BlockKind::Heading6, 7, 0)
        } else if prefix == "##### " {
            (BlockKind::Heading5, 6, 0)
        } else if prefix == "#### " {
            (BlockKind::Heading4, 5, 0)
        } else if prefix == "### " {
            (BlockKind::Heading3, 4, 0)
        } else if prefix == "## " {
            (BlockKind::Heading2, 3, 0)
        } else if prefix == "# " {
            (BlockKind::Heading1, 2, 0)
        } else if prefix == "- " || prefix == "* " {
            (BlockKind::BulletList, 2, self.cursor_list()[idx].level)
        } else if callout_pattern_len(prefix).is_some() {
            (
                BlockKind::Callout,
                prefix.len(),
                self.cursor_list()[idx].level,
            )
        } else if prefix == "> " {
            (BlockKind::Quote, 2, self.cursor_list()[idx].level)
        } else if let Some(digits) = prefix.strip_suffix(". ")
            && !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
        {
            (
                BlockKind::NumberedList,
                prefix.len(),
                self.cursor_list()[idx].level,
            )
        } else {
            return false;
        };

        delete_content_range(&mut self.cursor_list_mut()[idx].content, 0..pattern_len);
        if kind == BlockKind::Divider {
            // Remaining text after the cursor becomes a new paragraph below.
            let remaining = std::mem::take(&mut self.cursor_list_mut()[idx].content);
            self.cursor_list_mut()[idx].kind = BlockKind::Divider;
            self.cursor_list_mut()[idx].level = 0;
            self.cursor_list_mut()[idx].language = None;
            self.cursor_list_mut()
                .insert(idx + 1, Block::blank(BlockKind::Paragraph, 0, remaining));
            self.cursor = self.same_list_cursor(&self.cursor, idx + 1, 0);
        } else {
            let block = &mut self.cursor_list_mut()[idx];
            block.kind = kind;
            block.level = new_level;
            block.checked = false;
            block.language = None;
            if kind == BlockKind::Callout
                && let Some(name) = prefix
                    .strip_prefix("> [!")
                    .and_then(|r| r.strip_suffix("] "))
            {
                block.callout_kind = CalloutKind::from_name(name).unwrap_or_default();
            }
            self.cursor.byte_offset = 0;
        }
        self.selection_anchor = None;
        true
    }

    /// If the text before the cursor just completed an inline Markdown
    /// construct (`**bold**`, `==hi==`, `[x]{color=red}`, `[x](url)`),
    /// strip the syntax and apply the marks to the inner text.
    fn try_inline_markdown_transform(&mut self) -> bool {
        let idx = self.cursor.block_index;
        if matches!(
            self.cursor_list()[idx].kind,
            BlockKind::Code | BlockKind::Math | BlockKind::Diagram | BlockKind::Divider
        ) {
            return false;
        }
        // Only a window before the cursor is examined (indices below are
        // window-relative; `base` converts them to block offsets), so
        // trigger keystrokes in huge blocks stay cheap. Constructs longer
        // than the window simply don't transform while typing.
        const WINDOW: usize = 8192;
        let end = self
            .cursor
            .byte_offset
            .min(self.cursor_list()[idx].byte_len());
        let base = clamp_offset_to_boundary(&self.cursor_list()[idx], end.saturating_sub(WINDOW));
        let plain = self.cursor_list()[idx].text_range(base, end);
        let prefix = plain.as_str();

        // Delimiter pairs, longest first.
        const DELIMS: &[(&str, InlineMark)] = &[
            ("***", InlineMark::BoldItalic),
            ("**", InlineMark::Bold),
            ("~~", InlineMark::Strike),
            ("==", InlineMark::Highlight),
            ("*", InlineMark::Italic),
            ("`", InlineMark::Code),
        ];
        for &(delim, mark) in DELIMS {
            if !prefix.ends_with(delim) {
                continue;
            }
            let close_start = prefix.len() - delim.len();
            // The opening delimiter must not be part of a longer run of
            // the same character (so the first `*` of a closing `**` does
            // not prematurely trigger the single-`*` italic transform).
            let delim_byte = delim.as_bytes()[0];
            let open = prefix[..close_start]
                .rmatch_indices(delim)
                .map(|(i, _)| i)
                .find(|&open| {
                    let before_ok = open == 0 || prefix.as_bytes()[open - 1] != delim_byte;
                    let after_ok = open + delim.len() >= close_start
                        || prefix.as_bytes()[open + delim.len()] != delim_byte;
                    before_ok && after_ok
                });
            let Some(open) = open else {
                continue;
            };
            let inner_start = open + delim.len();
            if inner_start >= close_start {
                continue;
            }
            let inner = &prefix[inner_start..close_start];
            if inner.contains('\n') || inner.contains(delim) {
                continue;
            }
            apply_mark_to_range(
                &mut self.cursor_list_mut()[idx].content,
                base + inner_start..base + close_start,
                mark,
            );
            delete_content_range(
                &mut self.cursor_list_mut()[idx].content,
                base + close_start..end,
            );
            delete_content_range(
                &mut self.cursor_list_mut()[idx].content,
                base + open..base + inner_start,
            );
            self.cursor.byte_offset = base + open + inner.len();
            self.selection_anchor = None;
            return true;
        }

        // [label]{attrs}
        if prefix.ends_with('}')
            && let Some(attr_brace) = prefix.rfind("]{")
        {
            let attrs_str = &prefix[attr_brace + 2..prefix.len() - 1];
            if let Some(marks) = parse_span_attrs(attrs_str)
                && let Some(open) = prefix[..attr_brace].rfind('[')
            {
                let inner_start = open + 1;
                let inner_end = attr_brace;
                if inner_start < inner_end {
                    let inner_len = inner_end - inner_start;
                    apply_attrs_to_range(
                        &mut self.cursor_list_mut()[idx].content,
                        base + inner_start..base + inner_end,
                        &marks,
                    );
                    delete_content_range(
                        &mut self.cursor_list_mut()[idx].content,
                        base + attr_brace..end,
                    );
                    delete_content_range(
                        &mut self.cursor_list_mut()[idx].content,
                        base + open..base + inner_start,
                    );
                    self.cursor.byte_offset = base + open + inner_len;
                    self.selection_anchor = None;
                    return true;
                }
            }
        }

        // [label](url)
        if prefix.ends_with(')')
            && let Some(mid) = prefix.rfind("](")
        {
            let url = &prefix[mid + 2..prefix.len() - 1];
            if !url.is_empty()
                && !url.contains(char::is_whitespace)
                && let Some(open) = prefix[..mid].rfind('[')
            {
                let inner_start = open + 1;
                let inner_end = mid;
                if inner_start < inner_end {
                    let inner_len = inner_end - inner_start;
                    let url = url.to_owned();
                    apply_op_to_range(
                        &mut self.cursor_list_mut()[idx].content,
                        base + inner_start..base + inner_end,
                        MarkOp::Link(url),
                    );
                    delete_content_range(&mut self.cursor_list_mut()[idx].content, base + mid..end);
                    delete_content_range(
                        &mut self.cursor_list_mut()[idx].content,
                        base + open..base + inner_start,
                    );
                    self.cursor.byte_offset = base + open + inner_len;
                    self.selection_anchor = None;
                    return true;
                }
            }
        }
        false
    }

    // ----- movement ----------------------------------------------------------

    pub fn move_left(&mut self, extend: bool) {
        if !extend && let Some((start, _end)) = self.selection_range() {
            self.cursor = start;
            self.selection_anchor = None;
            self.break_undo_group();
            return;
        }
        self.prepare_move(extend);
        self.move_left_inner();
    }

    pub fn move_right(&mut self, extend: bool) {
        if !extend && let Some((_start, end)) = self.selection_range() {
            self.cursor = end;
            self.selection_anchor = None;
            self.break_undo_group();
            return;
        }
        self.prepare_move(extend);
        self.move_right_inner();
    }

    pub fn move_up(&mut self, extend: bool) {
        self.prepare_move(extend);
        self.move_up_inner();
    }

    pub fn move_down(&mut self, extend: bool) {
        self.prepare_move(extend);
        self.move_down_inner();
    }

    pub fn move_home(&mut self, extend: bool) {
        self.prepare_move(extend);
        self.cursor.byte_offset = 0;
    }

    pub fn move_end(&mut self, extend: bool) {
        self.prepare_move(extend);
        self.cursor.byte_offset = self.block_at_cursor().byte_len();
    }

    pub fn move_word_left(&mut self, extend: bool) {
        self.prepare_move(extend);
        self.move_word_left_inner();
    }

    pub fn move_word_right(&mut self, extend: bool) {
        self.prepare_move(extend);
        self.move_word_right_inner();
    }

    /// Ctrl+Up: jump to the current block's start, or to the previous
    /// visible block's start when already there.
    pub fn move_block_up(&mut self, extend: bool) {
        self.prepare_move(extend);
        if self.cursor.byte_offset > 0 {
            self.cursor.byte_offset = 0;
        } else if let Some(prev) = self.prev_visible_flat() {
            self.cursor = prev;
            self.cursor.byte_offset = 0;
        }
    }

    /// Ctrl+Down: jump to the current block's end, or to the next
    /// visible block's end when already there.
    pub fn move_block_down(&mut self, extend: bool) {
        self.prepare_move(extend);
        if self.cursor.byte_offset < self.block_at_cursor().byte_len() {
            self.cursor.byte_offset = self.block_at_cursor().byte_len();
        } else if let Some(next) = self.next_visible_flat() {
            self.cursor = next;
            self.cursor.byte_offset = self.block_at_cursor().byte_len();
        }
    }

    /// Previous visible block in reading order as a caret at its
    /// start (byte 0 kept by caller adjustments where needed).
    fn prev_visible_flat(&self) -> Option<Cursor> {
        let paths = self.flat_paths();
        let pos = Self::flat_pos_in(&paths, &self.cursor)?;
        let mut i = pos;
        while i > 0 {
            i -= 1;
            if !self.is_block_hidden_path(&paths[i])
                && !self
                    .block_at_cursor_path(&paths[i])
                    .is_some_and(|b| b.is_non_editable_link())
            {
                return Some(paths[i]);
            }
        }
        None
    }

    fn next_visible_flat(&self) -> Option<Cursor> {
        let paths = self.flat_paths();
        let pos = Self::flat_pos_in(&paths, &self.cursor)?;
        let mut i = pos;
        while i + 1 < paths.len() {
            i += 1;
            if !self.is_block_hidden_path(&paths[i])
                && !self
                    .block_at_cursor_path(&paths[i])
                    .is_some_and(|b| b.is_non_editable_link())
            {
                return Some(paths[i]);
            }
        }
        None
    }

    /// Nearest editable cursor when a placement would land on a
    /// non-editable link block. Follows the direction of travel from
    /// the current caret so ArrowUp/ArrowDown skip cleanly.
    fn nearest_editable_cursor(&self, target: &Cursor) -> Option<Cursor> {
        let paths = self.flat_paths();
        let pos = Self::flat_pos_in(&paths, target)?;
        let anchor = Self::flat_pos_in(&paths, &self.cursor).unwrap_or(pos);
        let make_cursor = |i: usize| {
            let p = paths[i];
            let byte_offset = if i < anchor {
                self.block_at_cursor_path(&p)
                    .map(|b| b.byte_len())
                    .unwrap_or(0)
            } else {
                0
            };
            Cursor {
                block_index: p.block_index,
                byte_offset,
                column: p.column,
            }
        };
        let editable = |i: usize| {
            paths.get(i).is_some_and(|p| {
                !self.is_block_hidden_path(p)
                    && !self
                        .block_at_cursor_path(p)
                        .is_some_and(|b| b.is_non_editable_link())
            })
        };
        if pos > anchor {
            for i in pos..paths.len() {
                if editable(i) {
                    return Some(make_cursor(i));
                }
            }
        } else if pos < anchor {
            for i in (0..=pos).rev() {
                if editable(i) {
                    return Some(make_cursor(i));
                }
            }
        }
        for i in 0..paths.len() {
            if editable(i) {
                return Some(make_cursor(i));
            }
        }
        None
    }

    fn move_left_inner(&mut self) {
        if self.cursor.byte_offset > 0 {
            self.cursor.byte_offset =
                prev_offset_in_block(self.block_at_cursor(), self.cursor.byte_offset);
        } else if let Some(prev) = self.prev_visible_flat() {
            let end = self
                .block_at_cursor_path(&prev)
                .map(|b| b.byte_len())
                .unwrap_or(0);
            self.cursor = Cursor {
                block_index: prev.block_index,
                byte_offset: end,
                column: prev.column,
            };
        }
    }

    fn move_right_inner(&mut self) {
        if self.cursor.byte_offset < self.block_at_cursor().byte_len() {
            self.cursor.byte_offset =
                next_offset_in_block(self.block_at_cursor(), self.cursor.byte_offset);
        } else if let Some(next) = self.next_visible_flat() {
            self.cursor = Cursor {
                block_index: next.block_index,
                byte_offset: 0,
                column: next.column,
            };
        }
    }

    fn move_up_inner(&mut self) {
        if let Some(prev) = self.prev_visible_flat() {
            let byte = self.cursor.byte_offset;
            self.cursor = Cursor {
                block_index: prev.block_index,
                byte_offset: 0,
                column: prev.column,
            };
            self.cursor.byte_offset = clamp_offset_to_boundary(self.block_at_cursor(), byte);
        }
    }

    fn move_down_inner(&mut self) {
        if let Some(next) = self.next_visible_flat() {
            let byte = self.cursor.byte_offset;
            self.cursor = Cursor {
                block_index: next.block_index,
                byte_offset: 0,
                column: next.column,
            };
            self.cursor.byte_offset = clamp_offset_to_boundary(self.block_at_cursor(), byte);
        }
    }

    fn move_word_left_inner(&mut self) {
        if self.cursor.byte_offset == 0 {
            // Cross into the previous visible block and keep
            // scanning there, so one press lands at the start of
            // its last word.
            let Some(prev) = self.prev_visible_flat() else {
                return;
            };
            let end = self
                .block_at_cursor_path(&prev)
                .map(|b| b.byte_len())
                .unwrap_or(0);
            self.cursor = Cursor {
                block_index: prev.block_index,
                byte_offset: end,
                column: prev.column,
            };
            if end == 0 {
                return;
            }
        }
        // Single-span blocks (the common case) scan the span in
        // place; only multi-span blocks pay for a concatenated
        // copy. The offset is computed inside the borrow scope
        // and assigned afterwards.
        let target = {
            let block = self.block_at_cursor();
            let owned_text: String;
            let text: &str = if block.content.len() == 1 {
                &block.content[0].text
            } else {
                owned_text = block.plain_text();
                &owned_text
            };
            let mut offset = self.cursor.byte_offset.min(text.len());
            while offset > 0 {
                let prev = prev_char_boundary(text, offset);
                if is_word_char(text[prev..].chars().next().unwrap()) {
                    break;
                }
                offset = prev;
            }
            while offset > 0 {
                let prev = prev_char_boundary(text, offset);
                if !is_word_char(text[prev..].chars().next().unwrap()) {
                    break;
                }
                offset = prev;
            }
            offset
        };
        self.cursor.byte_offset = target;
    }

    fn move_word_right_inner(&mut self) {
        if self.cursor.byte_offset >= self.block_at_cursor().byte_len() {
            // Cross into the next visible block and keep scanning
            // there, so one press lands at the end of its first word.
            let Some(next) = self.next_visible_flat() else {
                return;
            };
            self.cursor = Cursor {
                block_index: next.block_index,
                byte_offset: 0,
                column: next.column,
            };
            if self.block_at_cursor().byte_len() == 0 {
                return;
            }
        }
        let target = {
            let block = self.block_at_cursor();
            let owned_text: String;
            let text: &str = if block.content.len() == 1 {
                &block.content[0].text
            } else {
                owned_text = block.plain_text();
                &owned_text
            };
            let mut offset = self.cursor.byte_offset.min(text.len());
            while offset < text.len() {
                if is_word_char(text[offset..].chars().next().unwrap()) {
                    break;
                }
                offset = next_char_boundary(text, offset);
            }
            while offset < text.len() {
                if !is_word_char(text[offset..].chars().next().unwrap()) {
                    break;
                }
                offset = next_char_boundary(text, offset);
            }
            offset
        };
        self.cursor.byte_offset = target;
    }
}

#[cfg(test)]
mod tests;
