//! Block-based document model with inline formatting segments.
//!
//! A `Document` is a list of `Block`s. Each block has a kind (paragraph,
//! heading, list item, ...), an indent level, and content made of
//! `InlineSpan` segments. The plain text of a block is the concatenation
//! of its segment texts; cursor byte offsets always refer to that plain
//! text. This is the canonical model that storage and MCP serialize.

use std::collections::VecDeque;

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
    SpanAttrs, grapheme_floor, next_char_boundary, parse_span_attrs, prev_char_boundary,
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
        // Belt-and-braces cap: a pathological `align` vector must
        // not force every row to pad to its length (see storage
        // DTO truncation, which is the primary guard).
        let cols = self.cols().max(col + 1).clamp(1, 4096);
        self.align.resize(cols, CellAlign::Left);
        while self.rows.len() <= row {
            self.rows.push(vec![Vec::new(); cols]);
        }
        for r in &mut self.rows {
            r.resize(cols, Vec::new());
        }
    }

    pub fn normalized(mut self) -> Self {
        let cols = self.cols().max(1);
        self.ensure_shape(0, cols - 1);
        self
    }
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
            content: if text.is_empty() {
                Vec::new()
            } else {
                vec![InlineSpan::new(text)]
            },
        }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Cursor {
    pub block_index: usize,
    pub byte_offset: usize,
}

#[derive(Debug, Clone)]
struct Snapshot {
    blocks: Vec<Block>,
    cursor: Cursor,
    selection_anchor: Option<Cursor>,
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

pub struct Document {
    blocks: Vec<Block>,
    cursor: Cursor,
    selection_anchor: Option<Cursor>,
    undo_stack: VecDeque<Snapshot>,
    redo_stack: VecDeque<Snapshot>,
    last_edit_kind: Option<EditKind>,
    revision: u64,
    /// Lazily computed hidden-by-collapsed-toggle flags keyed
    /// by revision (see `is_block_hidden`): navigation queries
    /// this per candidate block, so the ancestor scan runs once
    /// per revision instead of once per query.
    hidden_cache: std::cell::RefCell<Option<(u64, Vec<bool>)>>,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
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
        Self {
            blocks,
            cursor: Cursor {
                block_index: 0,
                byte_offset: 0,
            },
            selection_anchor: None,
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            last_edit_kind: None,
            revision,
            hidden_cache: std::cell::RefCell::new(None),
        }
    }

    pub fn blocks(&self) -> &[Block] {
        &self.blocks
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
        if start.block_index == end.block_index {
            return self.blocks[start.block_index].text_range(start.byte_offset, end.byte_offset);
        }
        let mut out = String::new();
        let first = &self.blocks[start.block_index];
        out.push_str(&first.text_range(start.byte_offset, first.byte_len()));
        for block in &self.blocks[start.block_index + 1..end.block_index] {
            out.push('\n');
            out.push_str(&block.plain_text());
        }
        out.push('\n');
        out.push_str(&self.blocks[end.block_index].text_range(0, end.byte_offset));
        out
    }

    pub fn clear_selection(&mut self) {
        self.selection_anchor = None;
        self.break_undo_group();
    }

    pub fn select_all(&mut self) {
        let last = self.blocks.len() - 1;
        self.selection_anchor = Some(Cursor {
            block_index: 0,
            byte_offset: 0,
        });
        self.cursor = Cursor {
            block_index: last,
            byte_offset: self.blocks[last].byte_len(),
        };
        self.break_undo_group();
    }

    pub fn select_word_at_cursor(&mut self) {
        let block_idx = self.cursor.block_index;
        let text = self.blocks[block_idx].plain_text();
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
        self.selection_anchor = Some(Cursor {
            block_index: block_idx,
            byte_offset: start,
        });
        self.cursor = Cursor {
            block_index: block_idx,
            byte_offset: end,
        };
        self.break_undo_group();
    }

    pub fn place_cursor(&mut self, cursor: Cursor, extend: bool) {
        let mut clamped = self.clamp_cursor(cursor);
        // Jumping to a block hidden inside a collapsed toggle
        // expands the toggle(s) so the caret stays visible.
        let mut expanded_any = false;
        while let Some(toggle_idx) = self.hidden_toggle_ancestor(clamped.block_index) {
            self.blocks[toggle_idx].collapsed = false;
            expanded_any = true;
        }
        if expanded_any {
            // Direct mutation bypasses begin_edit/revision, so
            // drop the cached hidden flags explicitly.
            *self.hidden_cache.borrow_mut() = None;
        }
        clamped.byte_offset =
            clamp_offset_to_boundary(&self.blocks[clamped.block_index], clamped.byte_offset);
        self.prepare_move(extend);
        self.cursor = clamped;
    }

    /// Index of the innermost collapsed Toggle hiding `idx`, if any.
    /// Toggle children are the following blocks with greater level.
    pub fn hidden_toggle_ancestor(&self, idx: usize) -> Option<usize> {
        let mut stack: Vec<(u32, bool, usize)> = Vec::new();
        for (i, block) in self.blocks.iter().enumerate().take(idx + 1) {
            while matches!(stack.last(), Some(&(lvl, _, _)) if lvl >= block.level) {
                stack.pop();
            }
            if i == idx {
                return stack
                    .iter()
                    .rev()
                    .find(|(_, collapsed, _)| *collapsed)
                    .map(|(_, _, ti)| *ti);
            }
            if block.kind == BlockKind::Toggle {
                stack.push((block.level, block.collapsed, i));
            }
        }
        None
    }

    /// Single-pass hidden flags for every block (stack of toggle
    /// ancestors by level — same semantics as
    /// `hidden_toggle_ancestor`, computed for all blocks at once).
    fn compute_hidden_flags(&self) -> Vec<bool> {
        let mut flags = vec![false; self.blocks.len()];
        let mut stack: Vec<(u32, bool)> = Vec::new();
        for (i, block) in self.blocks.iter().enumerate() {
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
        let revision = self.revision;
        {
            let cache = self.hidden_cache.borrow();
            if let Some((rev, flags)) = &*cache
                && *rev == revision
            {
                return flags.get(idx).copied().unwrap_or(false);
            }
        }
        let flags = self.compute_hidden_flags();
        let hidden = flags.get(idx).copied().unwrap_or(false);
        *self.hidden_cache.borrow_mut() = Some((revision, flags));
        hidden
    }

    pub fn set_cursor(&mut self, block_index: usize, byte_offset: usize) {
        self.place_cursor(
            Cursor {
                block_index,
                byte_offset,
            },
            false,
        );
    }

    fn clamp_cursor(&self, cursor: Cursor) -> Cursor {
        let block_index = cursor.block_index.min(self.blocks.len() - 1);
        Cursor {
            block_index,
            byte_offset: clamp_offset_to_boundary(&self.blocks[block_index], cursor.byte_offset),
        }
    }

    fn prepare_move(&mut self, extend: bool) {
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
            bytes: 0,
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.blocks = snapshot.blocks;
        self.cursor = snapshot.cursor;
        self.selection_anchor = snapshot.selection_anchor;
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
        fn snapshot_bytes(snapshot: &Snapshot) -> usize {
            snapshot
                .blocks
                .iter()
                .map(|block| {
                    let mut bytes = 96 + block.id.len()
                        + block.language.as_deref().map_or(0, str::len)
                        + block.attachment_id.as_deref().map_or(0, str::len)
                        + block.content.iter().map(span_bytes).sum::<usize>();
                    if let Some(table) = &block.table {
                        bytes += table
                            .rows
                            .iter()
                            .flat_map(|row| row.iter())
                            .map(|cell| cell.iter().map(span_bytes).sum::<usize>())
                            .sum::<usize>();
                    }
                    bytes
                })
                .sum()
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
        match ch {
            '\n' => self.press_enter(),
            '\r' => {}
            _ => {
                let mut buf = [0u8; 4];
                let s = ch.encode_utf8(&mut buf).to_owned();
                self.insert_segment(&s, EditKind::Typing, InsertStyle::Inherit);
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
        if s.contains('\n') || s.contains('\r') {
            self.insert_text(s);
        } else {
            self.insert_segment(s, EditKind::Typing, InsertStyle::Inherit);
        }
    }

    /// Inserts spaces to the next multiple-of-4 tab stop (its own undo
    /// step; mid-text Tab behaviour).
    pub fn insert_tab(&mut self) {
        let block = &self.blocks[self.cursor.block_index];
        let before = block.text_range(0, self.cursor.byte_offset);
        let column = before
            .rsplit('\n')
            .next()
            .unwrap_or_default()
            .graphemes(true)
            .count();
        let spaces = 4 - (column % 4);
        let padding = " ".repeat(spaces);
        self.insert_segment(&padding, EditKind::Other, InsertStyle::Inherit);
    }

    /// Tab: indents the touched blocks, or inserts spaces mid-text/code.
    pub fn press_tab(&mut self) {
        let (kind, offset) = {
            let block = &self.blocks[self.cursor.block_index];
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
        let range = self.touched_block_range();
        if range
            .iter()
            .filter(|&&i| is_indentable(self.blocks[i].kind))
            .all(|&i| self.blocks[i].level >= MAX_INDENT_LEVEL)
        {
            return;
        }
        self.begin_edit(EditKind::Other);
        for i in range {
            if is_indentable(self.blocks[i].kind) {
                self.blocks[i].level = (self.blocks[i].level + 1).min(MAX_INDENT_LEVEL);
            }
        }
    }

    pub fn outdent(&mut self) {
        let range = self.touched_block_range();
        if range.iter().all(|&i| self.blocks[i].level == 0) {
            return;
        }
        self.begin_edit(EditKind::Other);
        for i in range {
            self.blocks[i].level = self.blocks[i].level.saturating_sub(1);
        }
    }

    fn touched_block_range(&self) -> Vec<usize> {
        match self.selection_range() {
            Some((start, end)) => (start.block_index..=end.block_index).collect(),
            None => vec![self.cursor.block_index],
        }
    }

    /// Pastes possibly multi-line text. Inline Markdown in the pasted text
    /// is parsed into formatted segments.
    pub fn insert_text(&mut self, text: &str) {
        let normalized: String = text.replace("\r\n", "\n").replace('\r', "\n");
        if normalized.is_empty() {
            return;
        }
        self.begin_edit(EditKind::Other);
        if let Some(range) = self.selection_range() {
            self.delete_range_internal(range);
        }
        self.convert_current_nontextual();
        let mut parts = normalized.split('\n');
        let first = parts.next().unwrap_or_default();
        let first_spans = parse_inline_markdown(first);
        let first_len: usize = first_spans.iter().map(|s| s.text.len()).sum();
        {
            let cursor = self.cursor;
            insert_spans_into_content(
                &mut self.blocks[cursor.block_index].content,
                cursor.byte_offset,
                first_spans,
            );
            self.cursor.byte_offset += first_len;
        }
        for part in parts {
            let part_spans = parse_inline_markdown(part);
            let part_len: usize = part_spans.iter().map(|s| s.text.len()).sum();
            // Split at the cursor and prepend this line to the remainder.
            let kind = self.blocks[self.cursor.block_index].kind;
            let level = self.blocks[self.cursor.block_index].level;
            let language = self.blocks[self.cursor.block_index].language.clone();
            let (left, right) = split_content(
                &self.blocks[self.cursor.block_index].content,
                self.cursor.byte_offset,
            );
            self.blocks[self.cursor.block_index].content = left;
            let mut new_content = part_spans;
            new_content.extend(right);
            let new_block = Block {
                table: None,
                callout_kind: CalloutKind::Note,
                collapsed: false,
                id: generate_id(),
                kind,
                level,
                checked: false,
                language,
                attachment_id: None,
                content: new_content,
            };
            self.cursor.block_index += 1;
            self.cursor.byte_offset = part_len;
            self.blocks.insert(self.cursor.block_index, new_block);
        }
        self.selection_anchor = None;
    }

    /// Typing/pasting into a non-textual block (divider/media) converts
    /// it to a paragraph first, so the text goes somewhere visible
    /// instead of into a block that never renders its content.
    fn convert_current_nontextual(&mut self) {
        let idx = self.cursor.block_index;
        if is_nontextual(self.blocks[idx].kind) {
            let block = &mut self.blocks[idx];
            block.kind = BlockKind::Paragraph;
            block.level = 0;
            block.checked = false;
            block.language = None;
            block.attachment_id = None;
            self.cursor.byte_offset = 0;
        }
    }

    fn insert_segment(&mut self, s: &str, kind: EditKind, style: InsertStyle) {
        if s.is_empty() {
            return;
        }
        self.begin_edit(kind);
        if let Some(range) = self.selection_range() {
            self.delete_range_internal(range);
        }
        self.convert_current_nontextual();
        let cursor = self.cursor;
        insert_into_content(
            &mut self.blocks[cursor.block_index].content,
            cursor.byte_offset,
            s,
            style,
        );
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
        insert_into_content(
            &mut self.blocks[cursor.block_index].content,
            cursor.byte_offset,
            "\n",
            InsertStyle::Inherit,
        );
        self.cursor.byte_offset += 1;
        self.selection_anchor = None;
    }

    fn press_enter_inner(&mut self, soft: bool) {
        self.begin_edit(EditKind::Other);
        if let Some(range) = self.selection_range() {
            self.delete_range_internal(range);
        }
        let idx = self.cursor.block_index;
        let (kind, level) = {
            let block = &self.blocks[idx];
            (block.kind, block.level)
        };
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
                let at_end = self.cursor.byte_offset >= self.blocks[idx].byte_len();
                if at_end {
                    // Exit the code block: into the existing next block,
                    // or a fresh paragraph when the code block is last.
                    if idx + 1 < self.blocks.len() {
                        self.cursor = Cursor {
                            block_index: idx + 1,
                            byte_offset: 0,
                        };
                    } else {
                        self.blocks.insert(
                            idx + 1,
                            Block {
                                table: None,
                                callout_kind: CalloutKind::Note,
                                collapsed: false,
                                id: generate_id(),
                                kind: BlockKind::Paragraph,
                                level: 0,
                                checked: false,
                                language: None,
                                attachment_id: None,
                                content: Vec::new(),
                            },
                        );
                        self.cursor = Cursor {
                            block_index: idx + 1,
                            byte_offset: 0,
                        };
                    }
                    self.selection_anchor = None;
                } else {
                    self.insert_in_block_newline();
                }
            }
            BlockKind::Divider => {
                let new_block = Block {
                    table: None,
                    callout_kind: CalloutKind::Note,
                    collapsed: false,
                    id: generate_id(),
                    kind: BlockKind::Paragraph,
                    level: 0,
                    checked: false,
                    language: None,
                    attachment_id: None,
                    content: Vec::new(),
                };
                self.blocks.insert(idx + 1, new_block);
                self.cursor = Cursor {
                    block_index: idx + 1,
                    byte_offset: 0,
                };
                self.selection_anchor = None;
            }
            BlockKind::BulletList
            | BlockKind::NumberedList
            | BlockKind::Todo
            | BlockKind::Quote
            | BlockKind::Callout
                if self.blocks[idx].is_text_empty() =>
            {
                let block = &mut self.blocks[idx];
                block.kind = BlockKind::Paragraph;
                block.level = 0;
                block.checked = false;
                block.language = None;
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
        let idx = self.cursor.block_index;
        let (kind, level, checked, language) = {
            let block = &self.blocks[idx];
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
        let idx = self.cursor.block_index;
        let offset = self.cursor.byte_offset;
        let (left, right) = split_content(&self.blocks[idx].content, offset);
        self.blocks[idx].content = left;
        let new_block = Block {
            table: None,
            callout_kind: CalloutKind::Note,
            collapsed: false,
            id: generate_id(),
            kind: new_kind,
            level: new_level,
            checked: new_checked,
            language: new_language,
            attachment_id: None,
            content: right,
        };
        self.blocks.insert(idx + 1, new_block);
        self.cursor = Cursor {
            block_index: idx + 1,
            byte_offset: 0,
        };
        self.selection_anchor = None;
    }

    pub fn backspace(&mut self) {
        if let Some(range) = self.selection_range() {
            self.begin_edit(EditKind::Deleting);
            self.delete_range_internal(range);
            return;
        }
        let idx = self.cursor.block_index;
        if self.cursor.byte_offset == 0 {
            match self.blocks[idx].kind {
                // Indented list/quote: outdent one level first.
                BlockKind::BulletList
                | BlockKind::NumberedList
                | BlockKind::Todo
                | BlockKind::Quote
                | BlockKind::Callout
                    if self.blocks[idx].level > 0 =>
                {
                    self.begin_edit(EditKind::Other);
                    self.blocks[idx].level -= 1;
                    return;
                }
                // Typed blocks convert back to a paragraph in place.
                BlockKind::Heading1
                | BlockKind::Heading2
                | BlockKind::Heading3
                | BlockKind::Heading4
                | BlockKind::Heading5
                | BlockKind::Heading6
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
                | BlockKind::Toggle => {
                    self.begin_edit(EditKind::Other);
                    let block = &mut self.blocks[idx];
                    block.kind = BlockKind::Paragraph;
                    block.level = 0;
                    block.checked = false;
                    block.language = None;
                    block.attachment_id = None;
                    block.table = None;
                    block.collapsed = false;
                    self.selection_anchor = None;
                    return;
                }
                // Media blocks are deleted outright (a sole block
                // converts instead, keeping the document non-empty).
                BlockKind::Image | BlockKind::Audio | BlockKind::Video | BlockKind::File => {
                    self.begin_edit(EditKind::Other);
                    self.delete_media_block(idx);
                    return;
                }
                BlockKind::Paragraph => {
                    if idx == 0 {
                        return;
                    }
                }
            }
        }
        self.begin_edit(EditKind::Deleting);
        self.backspace_inner();
    }

    /// Deletes the media block at `idx` (or converts it to a paragraph
    /// when it is the document's only block). Caller handles undo/edit
    /// bookkeeping.
    fn delete_media_block(&mut self, idx: usize) {
        if self.blocks.len() == 1 {
            let block = &mut self.blocks[idx];
            block.kind = BlockKind::Paragraph;
            block.attachment_id = None;
        } else {
            self.blocks.remove(idx);
            self.cursor = if idx > 0 {
                let prev_len = self.blocks[idx - 1].byte_len();
                Cursor {
                    block_index: idx - 1,
                    byte_offset: prev_len,
                }
            } else {
                Cursor {
                    block_index: 0,
                    byte_offset: 0,
                }
            };
        }
        self.selection_anchor = None;
    }

    fn backspace_inner(&mut self) {
        let idx = self.cursor.block_index;
        let offset = self.cursor.byte_offset;
        if offset > 0 {
            let prev = prev_offset_in_block(&self.blocks[idx], offset);
            delete_content_range(&mut self.blocks[idx].content, prev..offset);
            self.cursor.byte_offset = prev;
        } else if idx > 0 {
            if is_nontextual(self.blocks[idx - 1].kind) {
                // Backspace at the start of the block after a divider /
                // media block removes that block instead of merging
                // this block's text into it.
                self.blocks.remove(idx - 1);
                self.cursor = Cursor {
                    block_index: idx - 1,
                    byte_offset: 0,
                };
                self.selection_anchor = None;
                return;
            }
            let current = self.blocks.remove(idx);
            let prev_idx = idx - 1;
            let join_offset = self.blocks[prev_idx].byte_len();
            let mut merged = std::mem::take(&mut self.blocks[prev_idx].content);
            merged.extend(current.content);
            normalize_spans(&mut merged);
            self.blocks[prev_idx].content = merged;
            self.cursor = Cursor {
                block_index: prev_idx,
                byte_offset: join_offset,
            };
        }
        self.selection_anchor = None;
    }

    pub fn delete_forward(&mut self) {
        if let Some(range) = self.selection_range() {
            self.begin_edit(EditKind::Deleting);
            self.delete_range_internal(range);
            return;
        }
        let idx = self.cursor.block_index;
        if self.blocks[idx].kind == BlockKind::Divider {
            self.begin_edit(EditKind::Other);
            self.blocks[idx].kind = BlockKind::Paragraph;
            return;
        }
        if matches!(
            self.blocks[idx].kind,
            BlockKind::Image | BlockKind::Audio | BlockKind::Video | BlockKind::File
        ) {
            // Delete on a media block deletes it outright (mirrors
            // Backspace); a sole block converts instead.
            self.begin_edit(EditKind::Other);
            self.delete_media_block(idx);
            return;
        }
        let at_end =
            idx + 1 >= self.blocks.len() && self.cursor.byte_offset >= self.blocks[idx].byte_len();
        if at_end {
            return;
        }
        self.begin_edit(EditKind::Deleting);
        self.delete_forward_inner();
    }

    fn delete_forward_inner(&mut self) {
        let idx = self.cursor.block_index;
        let offset = self.cursor.byte_offset;
        if offset < self.blocks[idx].byte_len() {
            let next = next_offset_in_block(&self.blocks[idx], offset);
            delete_content_range(&mut self.blocks[idx].content, offset..next);
        } else if idx + 1 < self.blocks.len() {
            if is_nontextual(self.blocks[idx + 1].kind) {
                // Forward-deleting into a divider/media block removes
                // just that block; merging would silently swallow it
                // (and its attachment reference).
                self.blocks.remove(idx + 1);
            } else {
                let next_block = self.blocks.remove(idx + 1);
                let mut merged = std::mem::take(&mut self.blocks[idx].content);
                merged.extend(next_block.content);
                normalize_spans(&mut merged);
                self.blocks[idx].content = merged;
            }
        }
        self.selection_anchor = None;
    }

    /// Moves the caret's block one position up, swapping it with the
    /// block above; the caret follows the block. Returns false at the
    /// top of the document.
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
        if target < 0 || target as usize >= self.blocks.len() {
            return false;
        }
        self.begin_edit(EditKind::Other);
        self.blocks.swap(idx, target as usize);
        self.cursor.block_index = target as usize;
        self.selection_anchor = None;
        true
    }

    /// Duplicates the caret's block directly below it (new block id;
    /// todos are copied unchecked) and moves the caret into the copy.
    pub fn duplicate_block(&mut self) -> bool {
        let idx = self.cursor.block_index;
        self.duplicate_at(idx)
    }

    /// Duplicates the block at `idx` directly below it (new block id;
    /// todos are copied unchecked) and moves the caret into the copy.
    pub fn duplicate_at(&mut self, idx: usize) -> bool {
        if idx >= self.blocks.len() {
            return false;
        }
        let offset = self.cursor.byte_offset.min(self.blocks[idx].byte_len());
        self.begin_edit(EditKind::Other);
        let mut clone = self.blocks[idx].clone();
        clone.id = generate_id();
        if clone.kind == BlockKind::Todo {
            clone.checked = false;
        }
        self.blocks.insert(idx + 1, clone);
        self.cursor = Cursor {
            block_index: idx + 1,
            byte_offset: offset,
        };
        self.selection_anchor = None;
        true
    }

    /// Deletes the caret's block outright (unlike Backspace at a block
    /// start, which converts/merges). The caret lands at the end of the
    /// previous block, or at the start of the next when deleting the
    /// first block. A sole block is reset to an empty paragraph so the
    /// document is never empty.
    pub fn delete_block(&mut self) -> bool {
        let idx = self.cursor.block_index;
        self.delete_at(idx)
    }

    /// Deletes the block at `idx` outright (see `delete_block` for
    /// caret placement, relative to `idx`).
    pub fn delete_at(&mut self, idx: usize) -> bool {
        if idx >= self.blocks.len() {
            return false;
        }
        self.begin_edit(EditKind::Other);
        if self.blocks.len() == 1 {
            self.blocks[idx] = Block::new(BlockKind::Paragraph, "");
            self.cursor = Cursor {
                block_index: 0,
                byte_offset: 0,
            };
        } else {
            self.blocks.remove(idx);
            self.cursor = if idx > 0 {
                let prev_len = self.blocks[idx - 1].byte_len();
                Cursor {
                    block_index: idx - 1,
                    byte_offset: prev_len,
                }
            } else {
                Cursor {
                    block_index: 0,
                    byte_offset: 0,
                }
            };
        }
        self.selection_anchor = None;
        true
    }

    /// End index (exclusive) of the subtree rooted at `idx`: the
    /// block plus, for toggles, its indented children. Other kinds
    /// move as a single block.
    pub fn block_subtree_end(&self, idx: usize) -> usize {
        let Some(block) = self.blocks.get(idx) else {
            return self.blocks.len();
        };
        if block.kind != BlockKind::Toggle {
            return idx + 1;
        }
        let mut end = idx + 1;
        while end < self.blocks.len() && self.blocks[end].level > block.level {
            end += 1;
        }
        end
    }

    /// Moves the subtree rooted at `from` so it lands at
    /// `insert_before` (an index into the pre-move block list;
    /// `blocks.len()` moves to the end). Consecutive calls coalesce
    /// into one undo step, so live drag-reorder is a single undo.
    /// The caret follows its block. Returns false for no-ops.
    pub fn move_block_to(&mut self, from: usize, insert_before: usize) -> bool {
        let end = self.block_subtree_end(from);
        if from >= self.blocks.len() || end <= from {
            return false;
        }
        let insert_before = insert_before.min(self.blocks.len());
        if insert_before >= from && insert_before <= end {
            return false; // dropped onto itself / its own subtree
        }
        let len = end - from;
        let ins = if insert_before > from {
            insert_before - len
        } else {
            insert_before
        };
        if ins == from {
            return false;
        }
        let c = self.cursor.block_index;
        let new_caret = if c >= from && c < end {
            ins + (c - from)
        } else {
            let c1 = if c >= end { c - len } else { c };
            if c1 >= ins { c1 + len } else { c1 }
        };
        self.begin_edit(EditKind::BlockMove);
        let segment: Vec<Block> = self.blocks.drain(from..end).collect();
        for (i, block) in segment.into_iter().enumerate() {
            self.blocks.insert(ins + i, block);
        }
        self.cursor.block_index = new_caret.min(self.blocks.len() - 1);
        self.selection_anchor = None;
        true
    }

    /// Restores block order to the given id sequence (drag-cancel:
    /// only reorders, never edits content). No-op unless `ids` is a
    /// permutation of the current block ids.
    pub fn restore_block_order(&mut self, ids: &[String]) {
        if self.blocks.is_empty() || ids.len() != self.blocks.len() {
            return;
        }
        let caret_id = self.blocks[self.cursor.block_index].id.clone();
        let pos: std::collections::HashMap<&str, usize> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| (id.as_str(), i))
            .collect();
        if self.blocks.iter().any(|b| !pos.contains_key(b.id.as_str())) {
            return;
        }
        self.begin_edit(EditKind::BlockMove);
        self.blocks
            .sort_by_key(|b| pos.get(b.id.as_str()).copied().unwrap_or(usize::MAX));
        if let Some(idx) = self.blocks.iter().position(|b| b.id == caret_id) {
            self.cursor.block_index = idx;
            self.cursor.byte_offset = self.cursor.byte_offset.min(self.blocks[idx].byte_len());
        }
        self.selection_anchor = None;
    }

    /// Converts the block at `idx` to `kind`, mirroring slash-menu
    /// conversion resets (level/checked/language/attachment cleared,
    /// fresh table grid, divider clears content + gains a following
    /// paragraph). The caret stays on the block (or follows it into
    /// the new paragraph after a divider conversion).
    pub fn set_block_kind_at(&mut self, idx: usize, kind: BlockKind) -> bool {
        if idx >= self.blocks.len() {
            return false;
        }
        self.begin_edit(EditKind::Other);
        {
            let block = &mut self.blocks[idx];
            block.kind = kind;
            block.level = 0;
            block.checked = false;
            block.language = None;
            block.attachment_id = None;
            block.table = None;
            block.callout_kind = CalloutKind::Note;
            block.collapsed = false;
            if kind == BlockKind::Divider {
                block.content = Vec::new();
            }
            if kind == BlockKind::Table {
                block.table = Some(TableData::default_grid());
                block.content = Vec::new();
            }
        }
        if kind == BlockKind::Divider {
            self.blocks.insert(
                idx + 1,
                Block {
                    table: None,
                    callout_kind: CalloutKind::Note,
                    collapsed: false,
                    id: generate_id(),
                    kind: BlockKind::Paragraph,
                    level: 0,
                    checked: false,
                    language: None,
                    attachment_id: None,
                    content: Vec::new(),
                },
            );
            if self.cursor.block_index == idx {
                self.cursor = Cursor {
                    block_index: idx + 1,
                    byte_offset: 0,
                };
            } else if self.cursor.block_index > idx {
                self.cursor.block_index += 1;
            }
        }
        true
    }

    /// Selects exactly the block at `idx` (anchor at its start,
    /// caret at its end).
    pub fn select_block_at(&mut self, idx: usize) {
        if idx >= self.blocks.len() {
            return;
        }
        self.selection_anchor = Some(Cursor {
            block_index: idx,
            byte_offset: 0,
        });
        self.cursor = Cursor {
            block_index: idx,
            byte_offset: self.blocks[idx].byte_len(),
        };
        self.break_undo_group();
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
    /// attachment, at the cursor. An empty paragraph at the cursor is
    /// converted in place. Returns the new block's index.
    pub fn insert_media_block(&mut self, kind: BlockKind, attachment_id: String) -> usize {
        self.begin_edit(EditKind::Other);
        if let Some(range) = self.selection_range() {
            self.delete_range_internal(range);
        }
        let idx = self.cursor.block_index;
        let current_is_empty_paragraph = {
            let block = &self.blocks[idx];
            block.kind == BlockKind::Paragraph && block.is_text_empty()
        };
        if current_is_empty_paragraph {
            let block = &mut self.blocks[idx];
            block.kind = kind;
            block.attachment_id = Some(attachment_id);
            self.cursor.byte_offset = 0;
            idx
        } else {
            self.blocks.insert(
                idx + 1,
                Block {
                    table: None,
                    callout_kind: CalloutKind::Note,
                    collapsed: false,
                    id: generate_id(),
                    kind,
                    level: 0,
                    checked: false,
                    language: None,
                    attachment_id: Some(attachment_id),
                    content: Vec::new(),
                },
            );
            self.cursor = Cursor {
                block_index: idx + 1,
                byte_offset: 0,
            };
            idx + 1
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
        self.begin_edit(EditKind::Other);
        for (block_idx, block) in self
            .blocks
            .iter_mut()
            .enumerate()
            .skip(start.block_index)
            .take(end.block_index - start.block_index + 1)
        {
            let seg_start = if block_idx == start.block_index {
                start.byte_offset
            } else {
                0
            };
            let seg_end = if block_idx == end.block_index {
                end.byte_offset
            } else {
                block.byte_len()
            };
            if seg_start >= seg_end {
                continue;
            }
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
        self.begin_edit(EditKind::Other);
        for (block_idx, block) in self
            .blocks
            .iter_mut()
            .enumerate()
            .skip(start.block_index)
            .take(end.block_index - start.block_index + 1)
        {
            let seg_start = if block_idx == start.block_index {
                start.byte_offset
            } else {
                0
            };
            let seg_end = if block_idx == end.block_index {
                end.byte_offset
            } else {
                block.byte_len()
            };
            if seg_start < seg_end {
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
        block_index: usize,
        start: usize,
        end: usize,
        span: InlineSpan,
    ) -> bool {
        let Some(block) = self.blocks.get(block_index) else {
            return false;
        };
        let len = block.byte_len();
        let start = start.min(len);
        let end = end.clamp(start, len);
        self.begin_edit(EditKind::Other);
        delete_content_range(&mut self.blocks[block_index].content, start..end);
        let inserted_len = span.text.len();
        insert_spans_into_content(
            &mut self.blocks[block_index].content,
            start,
            vec![span],
        );
        self.cursor = Cursor {
            block_index,
            byte_offset: start + inserted_len,
        };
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
    pub fn convert_inline_math_in_block(&mut self, block_index: usize) -> bool {
        let Some(block) = self.blocks.get(block_index) else {
            return false;
        };
        if matches!(
            block.kind,
            BlockKind::Code | BlockKind::Math | BlockKind::Diagram | BlockKind::Divider
        ) {
            return false;
        }
        let text = block.plain_text();
        if !text.contains('$') {
            return false;
        }
        // Ranges already math/code: a `$` inside them is literal.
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
        let bytes = text.as_bytes();
        let mut pairs: Vec<(usize, usize)> = Vec::new();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'$'
                && !guarded.iter().any(|&(s, e)| i >= s && i < e)
                && let Some(rel_close) = text[i + 1..].find('$')
            {
                let close = i + 1 + rel_close;
                let inner = &text[i + 1..close];
                let mathish = inner.contains(['\\', '^', '_', '{', '}'])
                    || (!inner.contains(char::is_whitespace)
                        && inner.chars().count() <= 24
                        && inner.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '\\'));
                if !inner.is_empty()
                    && !inner.contains('\n')
                    && !inner.starts_with(char::is_whitespace)
                    && !inner.ends_with(char::is_whitespace)
                    && mathish
                    && !guarded.iter().any(|&(s, e)| close >= s && close < e)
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
            let content = &mut self.blocks[block_index].content;
            delete_content_range(content, close..close + 1);
            delete_content_range(content, open..open + 1);
            apply_mark_to_range(content, open..close - 1, InlineMark::Math);
            if self.cursor.block_index == block_index {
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
        for block in &self.blocks {
            if block.kind == BlockKind::Math {
                next += 1;
                out.insert(block.id.clone(), next);
            }
        }
        out
    }

    /// Executes a slash command on the current block: consumes the
    /// leading `/` (typed into an empty block to open the menu) and
    /// transforms the block to `kind`. A divider transform also inserts
    /// a fresh paragraph below it. One undo step.
    pub fn execute_slash_command(&mut self, kind: BlockKind) -> bool {
        let idx = self.cursor.block_index;
        let plain = self.blocks[idx].plain_text();
        if !plain.starts_with('/') {
            return false;
        }
        self.begin_edit(EditKind::Other);
        if let Some(range) = self.selection_range() {
            self.delete_range_internal(range);
        }
        delete_content_range(&mut self.blocks[self.cursor.block_index].content, 0..1);
        self.cursor.byte_offset = 0;
        let idx = self.cursor.block_index;
        {
            let block = &mut self.blocks[idx];
            block.kind = kind;
            block.level = 0;
            block.checked = false;
            block.language = None;
            block.attachment_id = None;
            block.table = None;
            block.callout_kind = CalloutKind::Note;
            block.collapsed = false;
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
            self.blocks.insert(
                idx + 1,
                Block {
                    table: None,
                    callout_kind: CalloutKind::Note,
                    collapsed: false,
                    id: generate_id(),
                    kind: BlockKind::Paragraph,
                    level: 0,
                    checked: false,
                    language: None,
                    attachment_id: None,
                    content: Vec::new(),
                },
            );
            self.cursor = Cursor {
                block_index: idx + 1,
                byte_offset: 0,
            };
        }
        true
    }

    /// Attaches media bytes (by attachment ID) to a block.
    pub fn set_block_attachment(&mut self, block_index: usize, attachment_id: String) -> bool {
        let Some(_block) = self.blocks.get_mut(block_index) else {
            return false;
        };
        self.begin_edit(EditKind::Other);
        self.blocks[block_index].attachment_id = Some(attachment_id);
        true
    }

    /// Flips a todo block's checked state. Returns whether it applied.
    pub fn toggle_checked(&mut self, block_index: usize) -> bool {
        let Some(block) = self.blocks.get_mut(block_index) else {
            return false;
        };
        if block.kind != BlockKind::Todo {
            return false;
        }
        self.begin_edit(EditKind::Other);
        self.blocks[block_index].checked = !self.blocks[block_index].checked;
        true
    }

    /// Replaces one cell of a Table block (creating rows/columns
    /// as needed). Used by the grid cell editor.
    pub fn set_table_cell(
        &mut self,
        block_index: usize,
        row: usize,
        col: usize,
        spans: Vec<InlineSpan>,
    ) -> bool {
        let Some(block) = self.blocks.get(block_index) else {
            return false;
        };
        if block.kind != BlockKind::Table {
            return false;
        }
        self.begin_edit(EditKind::Other);
        let table = self.blocks[block_index]
            .table
            .get_or_insert_with(TableData::default_grid);
        table.ensure_shape(row, col);
        table.rows[row][col] = spans;
        true
    }

    /// Appends an empty row to a Table block.
    pub fn push_table_row(&mut self, block_index: usize) -> bool {
        let Some(block) = self.blocks.get(block_index) else {
            return false;
        };
        if block.kind != BlockKind::Table {
            return false;
        }
        self.begin_edit(EditKind::Other);
        let table = self.blocks[block_index]
            .table
            .get_or_insert_with(TableData::default_grid);
        let cols = table.cols().max(1);
        table.align.resize(cols, CellAlign::Left);
        table.rows.push(vec![Vec::new(); cols]);
        true
    }

    /// Sets the alert variant of a Callout block.
    pub fn set_callout_kind(&mut self, block_index: usize, kind: CalloutKind) -> bool {
        let Some(block) = self.blocks.get(block_index) else {
            return false;
        };
        if block.kind != BlockKind::Callout {
            return false;
        }
        self.begin_edit(EditKind::Other);
        self.blocks[block_index].callout_kind = kind;
        true
    }

    /// Flips a Toggle block's collapsed state.
    pub fn toggle_collapsed(&mut self, block_index: usize) -> bool {
        let Some(block) = self.blocks.get(block_index) else {
            return false;
        };
        if block.kind != BlockKind::Toggle {
            return false;
        }
        self.begin_edit(EditKind::Other);
        self.blocks[block_index].collapsed = !self.blocks[block_index].collapsed;
        if self.blocks[block_index].collapsed && self.is_block_hidden(self.cursor.block_index) {
            self.cursor = Cursor {
                block_index,
                byte_offset: 0,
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
        if self.cursor.block_index == 0 && self.cursor.byte_offset == 0 {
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
        let last = self.blocks.len() - 1;
        if self.cursor.block_index == last
            && self.cursor.byte_offset >= self.blocks[last].byte_len()
        {
            return;
        }
        self.begin_edit(EditKind::Deleting);
        let start = self.cursor;
        self.move_word_right_inner();
        let end = self.cursor;
        self.delete_range_internal((start, end));
    }

    fn delete_range_internal(&mut self, (start, end): (Cursor, Cursor)) {
        if start.block_index == end.block_index {
            delete_content_range(
                &mut self.blocks[start.block_index].content,
                start.byte_offset..end.byte_offset,
            );
        } else {
            let (_, tail) = split_content(&self.blocks[end.block_index].content, end.byte_offset);
            let (head, _) =
                split_content(&self.blocks[start.block_index].content, start.byte_offset);
            self.blocks[start.block_index].content = head;
            self.blocks.drain(start.block_index + 1..=end.block_index);
            let mut merged = std::mem::take(&mut self.blocks[start.block_index].content);
            merged.extend(tail);
            normalize_spans(&mut merged);
            self.blocks[start.block_index].content = merged;
        }
        self.cursor = start;
        self.selection_anchor = None;
    }

    // ----- markdown shortcuts ---------------------------------------------

    /// If the text before the cursor completes a block shortcut pattern
    /// (`# `, `- [ ] `, `---`, ...), convert the block. Returns whether a
    /// conversion happened. Part of the current typing undo step.
    fn try_block_markdown_shortcut(&mut self) -> bool {
        let idx = self.cursor.block_index;
        let current_kind = self.blocks[idx].kind;
        // ```rust<space>: a freshly-created code block whose entire
        // content is one bare word plus the triggering space captures
        // that word as its syntax-highlighting language.
        if current_kind == BlockKind::Code {
            let cursor = self.cursor.byte_offset;
            let whole =
                self.blocks[idx].byte_len() == cursor && self.blocks[idx].language.is_none();
            if whole && cursor > 1 && cursor <= 32 {
                let before = self.blocks[idx].text_range(0, cursor);
                if let Some(word) = before.strip_suffix(' ')
                    && !word.is_empty()
                    && word.len() <= 20
                    && !word.contains('\n')
                    && word
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "+#_-".contains(c))
                {
                    delete_content_range(&mut self.blocks[idx].content, 0..cursor);
                    self.blocks[idx].language = Some(word.to_owned());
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
            if self.blocks[idx].byte_len() == cursor && cursor <= 32 {
                let before = self.blocks[idx].text_range(0, cursor);
                let valid = before
                    .strip_prefix("[!")
                    .and_then(|s| s.strip_suffix("] "))
                    .is_some_and(|inner| {
                        !inner.is_empty() && inner.chars().all(|c| c.is_ascii_alphabetic())
                    });
                if valid {
                    delete_content_range(&mut self.blocks[idx].content, 0..cursor);
                    self.blocks[idx].kind = BlockKind::Callout;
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
        let plain_prefix = self.blocks[idx].text_range(0, cursor);
        let prefix = plain_prefix.as_str();

        // "- [ ] " first becomes a bullet at "- "; completing "[ ] " in a
        // bullet block then converts it to a todo.
        if current_kind == BlockKind::BulletList && prefix == "[ ] " {
            delete_content_range(&mut self.blocks[idx].content, 0..4);
            self.blocks[idx].kind = BlockKind::Todo;
            self.blocks[idx].checked = false;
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
            (BlockKind::Todo, 6, self.blocks[idx].level)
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
            (BlockKind::BulletList, 2, self.blocks[idx].level)
        } else if callout_pattern_len(prefix).is_some() {
            (BlockKind::Callout, prefix.len(), self.blocks[idx].level)
        } else if prefix == "> " {
            (BlockKind::Quote, 2, self.blocks[idx].level)
        } else if let Some(digits) = prefix.strip_suffix(". ")
            && !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
        {
            (
                BlockKind::NumberedList,
                prefix.len(),
                self.blocks[idx].level,
            )
        } else {
            return false;
        };

        delete_content_range(&mut self.blocks[idx].content, 0..pattern_len);
        if kind == BlockKind::Divider {
            // Remaining text after the cursor becomes a new paragraph below.
            let remaining = std::mem::take(&mut self.blocks[idx].content);
            self.blocks[idx].kind = BlockKind::Divider;
            self.blocks[idx].level = 0;
            self.blocks[idx].language = None;
            self.blocks.insert(
                idx + 1,
                Block {
                    table: None,
                    callout_kind: CalloutKind::Note,
                    collapsed: false,
                    id: generate_id(),
                    kind: BlockKind::Paragraph,
                    level: 0,
                    checked: false,
                    language: None,
                    attachment_id: None,
                    content: remaining,
                },
            );
            self.cursor = Cursor {
                block_index: idx + 1,
                byte_offset: 0,
            };
        } else {
            let block = &mut self.blocks[idx];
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
        // Only a window before the cursor is examined (indices below are
        // window-relative; `base` converts them to block offsets), so
        // trigger keystrokes in huge blocks stay cheap. Constructs longer
        // than the window simply don't transform while typing.
        const WINDOW: usize = 8192;
        let end = self.cursor.byte_offset.min(self.blocks[idx].byte_len());
        let base = clamp_offset_to_boundary(&self.blocks[idx], end.saturating_sub(WINDOW));
        let plain = self.blocks[idx].text_range(base, end);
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
                .match_indices(delim)
                .map(|(i, _)| i)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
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
                &mut self.blocks[idx].content,
                base + inner_start..base + close_start,
                mark,
            );
            delete_content_range(&mut self.blocks[idx].content, base + close_start..end);
            delete_content_range(
                &mut self.blocks[idx].content,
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
                        &mut self.blocks[idx].content,
                        base + inner_start..base + inner_end,
                        &marks,
                    );
                    delete_content_range(&mut self.blocks[idx].content, base + attr_brace..end);
                    delete_content_range(
                        &mut self.blocks[idx].content,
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
                        &mut self.blocks[idx].content,
                        base + inner_start..base + inner_end,
                        MarkOp::Link(url),
                    );
                    delete_content_range(&mut self.blocks[idx].content, base + mid..end);
                    delete_content_range(
                        &mut self.blocks[idx].content,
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
        let idx = self.cursor.block_index;
        self.cursor.byte_offset = self.blocks[idx].byte_len();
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
    /// block's start when already there.
    pub fn move_block_up(&mut self, extend: bool) {
        self.prepare_move(extend);
        if self.cursor.byte_offset > 0 {
            self.cursor.byte_offset = 0;
        } else if self.cursor.block_index > 0 {
            self.cursor.block_index -= 1;
            self.cursor.byte_offset = 0;
        }
    }

    /// Ctrl+Down: jump to the current block's end, or to the next
    /// block's end when already there.
    pub fn move_block_down(&mut self, extend: bool) {
        self.prepare_move(extend);
        let idx = self.cursor.block_index;
        if self.cursor.byte_offset < self.blocks[idx].byte_len() {
            self.cursor.byte_offset = self.blocks[idx].byte_len();
        } else if idx + 1 < self.blocks.len() {
            self.cursor.block_index += 1;
            let next = self.cursor.block_index;
            self.cursor.byte_offset = self.blocks[next].byte_len();
        }
    }

    fn move_left_inner(&mut self) {
        if self.cursor.byte_offset > 0 {
            self.cursor.byte_offset = prev_offset_in_block(
                &self.blocks[self.cursor.block_index],
                self.cursor.byte_offset,
            );
        } else if self.cursor.block_index > 0 {
            self.cursor.block_index -= 1;
            self.cursor.byte_offset = self.blocks[self.cursor.block_index].byte_len();
        }
    }

    fn move_right_inner(&mut self) {
        let idx = self.cursor.block_index;
        if self.cursor.byte_offset < self.blocks[idx].byte_len() {
            self.cursor.byte_offset =
                next_offset_in_block(&self.blocks[idx], self.cursor.byte_offset);
        } else if idx + 1 < self.blocks.len() {
            self.cursor.block_index += 1;
            self.cursor.byte_offset = 0;
        }
    }

    fn move_up_inner(&mut self) {
        let mut idx = self.cursor.block_index;
        while idx > 0 {
            idx -= 1;
            if !self.is_block_hidden(idx) {
                self.cursor.block_index = idx;
                self.cursor.byte_offset =
                    clamp_offset_to_boundary(&self.blocks[idx], self.cursor.byte_offset);
                return;
            }
        }
    }

    fn move_down_inner(&mut self) {
        let mut idx = self.cursor.block_index;
        while idx + 1 < self.blocks.len() {
            idx += 1;
            if !self.is_block_hidden(idx) {
                self.cursor.block_index = idx;
                self.cursor.byte_offset =
                    clamp_offset_to_boundary(&self.blocks[idx], self.cursor.byte_offset);
                return;
            }
        }
    }

    fn move_word_left_inner(&mut self) {
        if self.cursor.byte_offset == 0 {
            if self.cursor.block_index == 0 {
                return;
            }
            // Cross into the previous visible block and keep
            // scanning there, so one press lands at the start of
            // its last word.
            let mut target = self.cursor.block_index;
            while target > 0 {
                target -= 1;
                if !self.is_block_hidden(target) {
                    break;
                }
            }
            if target == self.cursor.block_index {
                return;
            }
            self.cursor.block_index = target;
            self.cursor.byte_offset = self.blocks[self.cursor.block_index].byte_len();
            if self.cursor.byte_offset == 0 {
                return;
            }
        }
        let idx = self.cursor.block_index;
        // Single-span blocks (the common case) scan in place without
        // allocating a concatenated copy of the block text.
        let owned_text: String;
        let text: &str = if self.blocks[idx].content.len() == 1 {
            &self.blocks[idx].content[0].text
        } else {
            owned_text = self.blocks[idx].plain_text();
            &owned_text
        };
        let mut offset = self.cursor.byte_offset;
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
        self.cursor.byte_offset = offset;
    }

    fn move_word_right_inner(&mut self) {
        let idx = self.cursor.block_index;
        if self.cursor.byte_offset >= self.blocks[idx].byte_len() {
            if idx + 1 >= self.blocks.len() {
                return;
            }
            // Cross into the next visible block and keep scanning
            // there, so one press lands at the end of its first word.
            let mut target = idx;
            while target + 1 < self.blocks.len() {
                target += 1;
                if !self.is_block_hidden(target) {
                    break;
                }
            }
            if self.is_block_hidden(target) {
                return;
            }
            self.cursor.block_index = target;
            self.cursor.byte_offset = 0;
            if self.blocks[self.cursor.block_index].byte_len() == 0 {
                return;
            }
        }
        let idx = self.cursor.block_index;
        // Single-span blocks (the common case) scan in place without
        // allocating a concatenated copy of the block text.
        let owned_text: String;
        let text: &str = if self.blocks[idx].content.len() == 1 {
            &self.blocks[idx].content[0].text
        } else {
            owned_text = self.blocks[idx].plain_text();
            &owned_text
        };
        let mut offset = self.cursor.byte_offset;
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
        self.cursor.byte_offset = offset;
    }
}

#[cfg(test)]
mod tests;
