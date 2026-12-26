//! Single-Table-block cell focus + inline cell editing.
//! Clicking a cell (or Enter on the table block) starts editing
//! that cell's plain text; Tab/Shift+Tab and arrows move between
//! cells, Enter commits, Esc cancels. Committing replaces the
//! cell's spans with one plain span (inline formatting inside a
//! cell is preserved until it is edited).

use super::*;
use crate::app_fields::{feed_field_key, field_ctrl_chord};

impl App {
    /// Mutual exclusion for text-field editors: commits any
    /// finishing cell edit, then cancels the other fields.
    /// Returns false only when a database cell commit is refused
    /// (invalid value) — the caller must not open a new field.
    pub(crate) fn begin_modal_field(&mut self) -> bool {
        if self
            .database
            .as_ref()
            .is_some_and(|db| db.editing.is_some())
        {
            self.commit_cell_edit();
            if self
                .database
                .as_ref()
                .is_some_and(|db| db.editing.is_some())
            {
                return false;
            }
        }
        if self.table_edit.is_some() {
            self.commit_table_edit();
        }
        if self.title_edit.is_some() {
            // Ending the title edit flushes its autosave and
            // syncs the filename (never silently drop the buffer).
            self.commit_title_edit();
            self.clear_title_caret_anim();
        }
        self.meta_edit = None;
        self.sidebar_edit = None;
        true
    }

    pub(crate) fn table_focus_view(&self) -> Option<TableFocusView> {
        let (b, r, c) = match (self.table_focus, &self.table_edit) {
            (Some(f), _) => f,
            (None, Some(e)) => (e.block_index, e.row, e.col),
            _ => return None,
        };
        Some(TableFocusView {
            block_index: b,
            row: r,
            col: c,
            editing: self
                .table_edit
                .as_ref()
                .filter(|e| e.block_index == b)
                .map(|e| (e.text.clone(), e.caret)),
            caret_style: self
                .table_edit
                .as_ref()
                .filter(|e| e.block_index == b)
                .map_or(CaretStyle::Block, |e| e.vim.caret_style()),
            sel: self
                .table_edit
                .as_ref()
                .filter(|e| e.block_index == b)
                .and_then(|e| sel_range(e.caret, e.anchor)),
            flash: self.field_flash(FieldKind::Table),
        })
    }

    pub(crate) fn bump_table_scene(&mut self) {
        if let Some(renderer) = &mut self.renderer {
            renderer.bump_scene_epoch();
        }
    }

    pub(crate) fn start_table_edit(&mut self, block_index: usize, row: usize, col: usize) {
        if !self.begin_modal_field() {
            return;
        }
        let (text, original_spans) = self
            .doc
            .blocks()
            .get(block_index)
            .map(|b| {
                let spans = b
                    .table
                    .as_ref()
                    .and_then(|t| t.rows.get(row))
                    .and_then(|r| r.get(col))
                    .cloned()
                    .unwrap_or_default();
                (b.table_cell_text(row, col), spans)
            })
            .unwrap_or_default();
        self.table_focus = Some((block_index, row, col));
        self.table_edit = Some(TableEditState {
            block_index,
            row,
            col,
            caret: text.len(),
            anchor: None,
            text,
            original_spans,
            history: FieldHistory::default(),
            vim: app_fields::FieldVim::new(false),
        });
        self.bump_table_scene();
        self.request_redraw();
    }

    pub(crate) fn commit_table_edit(&mut self) {
        let Some(edit) = self.table_edit.take() else {
            return;
        };
        let original_plain: String = edit
            .original_spans
            .iter()
            .map(|s| s.text.as_str())
            .collect();
        if edit.text == original_plain {
            return; // unchanged: keep original spans/formatting intact
        }
        let spans = if edit.text.is_empty() {
            Vec::new()
        } else {
            // Keep the first span's marks for the edited text.
            let mut span = edit.original_spans.first().cloned().unwrap_or_default();
            span.text = edit.text;
            span.link = None;
            span.footnote = None;
            span.subscript = false;
            span.superscript = false;
            vec![span]
        };
        self.doc.set_table_cell(
            &editor_core::Cursor::new(edit.block_index, 0),
            edit.row,
            edit.col,
            spans,
        );
    }

    fn cancel_table_edit(&mut self) {
        self.table_edit = None;
    }

    /// Moves focus by `delta` cells (row-major), starting a new row
    /// when stepping past the end while editing.
    fn table_step(&mut self, delta: i32, edit: bool) {
        let Some((b, r, c)) = self.table_focus else {
            return;
        };
        let (rows, cols) = match self.doc.blocks().get(b).and_then(|bl| bl.table.as_ref()) {
            Some(t) => (t.rows.len().max(1), t.cols().max(1)),
            None => return,
        };
        let cur = r * cols + c;
        let total = rows * cols;
        let next = cur as i32 + delta;
        let (nr, nc) = if next >= total as i32 {
            if edit {
                self.doc.push_table_row(&Cursor::new(b, 0));
                (rows, 0)
            } else {
                (rows - 1, cols - 1)
            }
        } else if next < 0 {
            (0, 0)
        } else {
            ((next as usize) / cols, (next as usize) % cols)
        };
        self.table_focus = Some((b, nr, nc));
        if edit {
            self.start_table_edit(b, nr, nc);
        } else {
            self.bump_table_scene();
            self.request_redraw();
        }
    }

    /// Keys while the document caret sits on a Table block (not
    /// editing): Enter/F2 edits the focused cell, Tab moves focus,
    /// typing or Backspace starts editing (inserting/deleting).
    pub(crate) fn handle_table_block_key(&mut self, key: Key) -> bool {
        let cursor = self.doc.cursor();
        let b = cursor.block_index;
        if self.doc.blocks().get(b).map(|bl| bl.kind) != Some(BlockKind::Table) {
            return false;
        }
        let (r, c) = self
            .table_focus
            .filter(|(fb, _, _)| *fb == b)
            .map(|(_, r, c)| (r, c))
            .unwrap_or((0, 0));
        match key {
            Key::Named(NamedKey::Enter) => {
                self.start_table_edit(b, r, c);
                true
            }
            Key::Named(NamedKey::Tab) => {
                self.table_focus = Some((b, r, c));
                let delta = if self.modifiers.shift_key() { -1 } else { 1 };
                self.table_step(delta, false);
                true
            }
            Key::Named(NamedKey::Backspace) => {
                self.start_table_edit(b, r, c);
                self.handle_table_edit_key(key)
            }
            Key::Named(NamedKey::Space) => {
                self.start_table_edit(b, r, c);
                self.handle_table_edit_key(key)
            }
            Key::Character(_) if !self.modifiers.control_key() && !self.modifiers.super_key() => {
                self.start_table_edit(b, r, c);
                self.handle_table_edit_key(key)
            }
            _ => false,
        }
    }

    /// Keys while a table cell edit is active. Returns true when
    /// the key was consumed by the cell editor.
    pub(crate) fn handle_table_edit_key(&mut self, key: Key) -> bool {
        let Some(mut edit) = self.table_edit.take() else {
            return false;
        };
        let ctrl = self.modifiers.control_key() || self.modifiers.super_key();
        if ctrl {
            let mut handled = false;
            if matches!(
                key,
                Key::Character(_)
                    | Key::Named(
                        NamedKey::Backspace
                            | NamedKey::Delete
                            | NamedKey::ArrowLeft
                            | NamedKey::ArrowRight
                    )
            ) {
                let paste_text = if matches!(&key, Key::Character(s) if s.eq_ignore_ascii_case("v"))
                {
                    single_line(&self.clipboard_text())
                } else {
                    String::new()
                };
                let mut copied: Option<String> = None;
                handled =
                    field_ctrl_chord(&mut edit, key, self.modifiers, &paste_text, &mut copied);
                if let Some(text) = copied {
                    self.set_clipboard_text(&text);
                }
            }
            self.table_edit = Some(edit);
            if handled {
                self.bump_table_scene();
                self.request_redraw();
            }
            // Consume every Ctrl/Super chord while a cell edit is
            // open: unhandled ones must never fall through to
            // document commands (undo/paste/new-page/word-delete).
            return true;
        }
        let mode = edit.vim.mode();
        match key {
            Key::Named(NamedKey::Escape) => {
                let close = app_fields::field_escape(&mut edit);
                if close {
                    self.cancel_table_edit();
                } else {
                    self.table_edit = Some(edit);
                }
                self.bump_table_scene();
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::Enter) => {
                self.table_edit = Some(edit);
                self.commit_table_edit();
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::Tab) => {
                let back = self.modifiers.shift_key();
                self.table_edit = Some(edit);
                self.commit_table_edit();
                self.table_step(if back { -1 } else { 1 }, true);
                true
            }
            Key::Named(NamedKey::ArrowUp) | Key::Named(NamedKey::ArrowDown)
                if mode == vim::VimMode::Insert =>
            {
                let up = matches!(key, Key::Named(NamedKey::ArrowUp));
                let rows = self
                    .doc
                    .blocks()
                    .get(edit.block_index)
                    .and_then(|bl| bl.table.as_ref())
                    .map(|t| t.rows.len())
                    .unwrap_or(1)
                    .max(1);
                let nr = if up {
                    edit.row.saturating_sub(1)
                } else {
                    (edit.row + 1).min(rows - 1)
                };
                let (b, col) = (edit.block_index, edit.col);
                self.table_edit = Some(edit);
                self.commit_table_edit();
                self.table_focus = Some((b, nr, col));
                self.start_table_edit(b, nr, col);
                true
            }
            Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowRight)
                if mode == vim::VimMode::Insert && !self.modifiers.shift_key() =>
            {
                let left = matches!(key, Key::Named(NamedKey::ArrowLeft));
                if left && edit.caret == 0 {
                    self.table_edit = Some(edit);
                    self.commit_table_edit();
                    self.table_step(-1, true);
                } else if !left && edit.caret >= edit.text.len() {
                    self.table_edit = Some(edit);
                    self.commit_table_edit();
                    self.table_step(1, true);
                } else {
                    let feed = feed_field_key(&mut edit, &key, self.modifiers);
                    self.table_edit = Some(edit);
                    if feed.changed || feed.mode_changed {
                        self.bump_table_scene();
                    }
                    self.request_redraw();
                }
                true
            }
            Key::Named(NamedKey::PageUp) | Key::Named(NamedKey::PageDown) => {
                // Commit the cell first, then let the document
                // page-move with the (now closed) edit.
                self.table_edit = Some(edit);
                self.commit_table_edit();
                self.request_redraw();
                false
            }
            key => {
                let feed = feed_field_key(&mut edit, &key, self.modifiers);
                self.table_edit = Some(edit);
                if feed.changed || feed.mode_changed {
                    self.bump_table_scene();
                }
                self.request_redraw();
                true
            }
        }
    }
}
