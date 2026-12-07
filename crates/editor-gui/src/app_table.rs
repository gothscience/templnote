//! Single-Table-block cell focus + inline cell editing.
//! Clicking a cell (or Enter on the table block) starts editing
//! that cell's plain text; Tab/Shift+Tab and arrows move between
//! cells, Enter commits, Esc cancels. Committing replaces the
//! cell's spans with one plain span (inline formatting inside a
//! cell is preserved until it is edited).

use super::*;

impl App {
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
        })
    }

    fn bump_table_scene(&mut self) {
        if let Some(renderer) = &mut self.renderer {
            renderer.bump_scene_epoch();
        }
    }

    pub(crate) fn start_table_edit(&mut self, block_index: usize, row: usize, col: usize) {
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
            text,
            original_spans,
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
        self.doc
            .set_table_cell(edit.block_index, edit.row, edit.col, spans);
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
                self.doc.push_table_row(b);
            }
            (rows, 0)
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
        if self.table_edit.is_none() {
            return false;
        }
        if self.modifiers.control_key() || self.modifiers.super_key() {
            return false;
        }
        let mut edit = self.table_edit.take().unwrap();
        let prev_boundary = |text: &str, caret: usize| -> usize {
            text[..caret]
                .char_indices()
                .next_back()
                .map(|(i, _)| i)
                .unwrap_or(0)
        };
        match key {
            Key::Named(NamedKey::Escape) => {
                self.cancel_table_edit();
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
            Key::Named(NamedKey::Backspace) => {
                if edit.caret > 0 {
                    let prev = prev_boundary(&edit.text, edit.caret);
                    edit.text.replace_range(prev..edit.caret, "");
                    edit.caret = prev;
                }
                self.table_edit = Some(edit);
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::Delete) => {
                if edit.caret < edit.text.len() {
                    let next = edit.text[edit.caret..]
                        .char_indices()
                        .nth(1)
                        .map(|(i, _)| i + edit.caret)
                        .unwrap_or(edit.text.len());
                    edit.text.replace_range(edit.caret..next, "");
                }
                self.table_edit = Some(edit);
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::ArrowLeft) => {
                if edit.caret > 0 {
                    edit.caret = prev_boundary(&edit.text, edit.caret);
                    self.table_edit = Some(edit);
                } else {
                    self.table_edit = Some(edit);
                    self.commit_table_edit();
                    self.table_step(-1, true);
                }
                true
            }
            Key::Named(NamedKey::ArrowRight) => {
                if edit.caret < edit.text.len() {
                    edit.caret = edit.text[edit.caret..]
                        .char_indices()
                        .nth(1)
                        .map(|(i, _)| i + edit.caret)
                        .unwrap_or(edit.text.len());
                    self.table_edit = Some(edit);
                } else {
                    self.table_edit = Some(edit);
                    self.commit_table_edit();
                    self.table_step(1, true);
                }
                true
            }
            Key::Named(NamedKey::ArrowUp) | Key::Named(NamedKey::ArrowDown) => {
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
            Key::Named(NamedKey::Home) => {
                edit.caret = 0;
                self.table_edit = Some(edit);
                true
            }
            Key::Named(NamedKey::End) => {
                edit.caret = edit.text.len();
                self.table_edit = Some(edit);
                true
            }
            Key::Character(s) => {
                for ch in s.chars().filter(|c| !c.is_control()) {
                    edit.text.insert(edit.caret, ch);
                    edit.caret += ch.len_utf8();
                }
                self.table_edit = Some(edit);
                self.request_redraw();
                true
            }
            _ => {
                self.table_edit = Some(edit);
                false
            }
        }
    }
}
