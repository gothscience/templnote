//! Shared Vim host adapter for every modal text field.
//!
//! The palette switcher/emoji query, the page title, inspector
//! properties, sidebar rename, table cells and database cells all
//! expose their editable buffer through [`FieldBuffer`]. The same
//! reusable [`vim::VimEngine`] drives each of them, so Normal/Insert/
//! Visual, registers, operators, undo/redo and `.` behave the same
//! everywhere without duplicating the parser.

use super::*;
use crate::app_vim::vim_input_from_key;
use crate::renderer::CaretStyle;
use crate::vim::{
    InsertMove, InsertPosition, VimCommand, VimEngine, VimInput, VimKey, VimMode, VimMotion,
    VimOperator, VimOutput, VimTarget, VimTextObjectKind,
};

/// Per-field Vim engine + host-side transient state (visual anchor,
/// last find) kept separately from the field's text/selection.
#[derive(Debug, Clone)]
pub(crate) struct FieldVim {
    pub engine: VimEngine,
    pub visual_anchor: Option<usize>,
    pub visual_linewise: bool,
    pub last_find: Option<(char, bool, bool)>,
}

impl FieldVim {
    /// Form fields start in Normal; palettes start in Insert.
    pub(crate) fn new(palette: bool) -> Self {
        Self {
            engine: if palette {
                VimEngine::new_insert()
            } else {
                VimEngine::new()
            },
            visual_anchor: None,
            visual_linewise: false,
            last_find: None,
        }
    }

    /// Re-arms a reused popup field (switcher/emoji reopen) in its
    /// opening mode while keeping registers/dot history.
    pub(crate) fn reset(&mut self, palette: bool) {
        self.engine.reset_transient();
        self.engine.set_mode(if palette {
            VimMode::Insert
        } else {
            VimMode::Normal
        });
        self.visual_anchor = None;
        self.visual_linewise = false;
    }

    pub(crate) fn mode(&self) -> VimMode {
        self.engine.mode()
    }

    pub(crate) fn caret_style(&self) -> CaretStyle {
        match self.engine.mode() {
            VimMode::Insert | VimMode::Replace | VimMode::CommandLine => CaretStyle::Line,
            _ => CaretStyle::Block,
        }
    }

    pub(crate) fn clear_visual(&mut self) {
        self.visual_anchor = None;
        self.visual_linewise = false;
    }
}

/// Shared editable-buffer interface implemented by every modal text
/// field state. `anchor` is the opposite end of an active selection
/// (or Visual endpoint); `sel` is the sorted `[start, end)` span the
/// renderer paints.
pub(crate) trait FieldBuffer {
    fn f_text(&self) -> &str;
    fn f_caret(&self) -> usize;
    fn f_anchor(&self) -> Option<usize>;
    fn f_sel(&self) -> Option<(usize, usize)>;
    fn f_set_state(&mut self, caret: usize, anchor: Option<usize>);
    fn f_edit(
        &mut self,
        new_text: String,
        caret: usize,
        anchor: Option<usize>,
        kind: FieldEditKind,
    );
    fn f_undo(&mut self) -> bool;
    fn f_redo(&mut self) -> bool;
    fn f_break(&mut self);
    fn f_vim(&self) -> &FieldVim;
    fn f_vim_mut(&mut self) -> &mut FieldVim;
}

impl FieldBuffer for TitleEditState {
    fn f_text(&self) -> &str {
        &self.buffer
    }
    fn f_caret(&self) -> usize {
        self.caret
    }
    fn f_anchor(&self) -> Option<usize> {
        self.anchor
    }
    fn f_sel(&self) -> Option<(usize, usize)> {
        sel_range(self.caret, self.anchor)
    }
    fn f_set_state(&mut self, caret: usize, anchor: Option<usize>) {
        self.caret = caret.min(self.buffer.len());
        self.anchor = anchor.map(|a| a.min(self.buffer.len()));
    }
    fn f_edit(
        &mut self,
        new_text: String,
        caret: usize,
        anchor: Option<usize>,
        kind: FieldEditKind,
    ) {
        if new_text != self.buffer {
            self.history
                .record(&self.buffer, self.caret, self.anchor, kind);
            self.buffer = new_text;
        }
        self.f_set_state(caret, anchor);
    }
    fn f_undo(&mut self) -> bool {
        let mut c = self.caret;
        let mut a = self.anchor;
        let ok = self.history.undo(&mut self.buffer, &mut c, &mut a);
        self.caret = c;
        self.anchor = a;
        ok
    }
    fn f_redo(&mut self) -> bool {
        let mut c = self.caret;
        let mut a = self.anchor;
        let ok = self.history.redo(&mut self.buffer, &mut c, &mut a);
        self.caret = c;
        self.anchor = a;
        ok
    }
    fn f_break(&mut self) {
        self.history.break_coalescing();
    }
    fn f_vim(&self) -> &FieldVim {
        &self.vim
    }
    fn f_vim_mut(&mut self) -> &mut FieldVim {
        &mut self.vim
    }
}

impl FieldBuffer for TableEditState {
    fn f_text(&self) -> &str {
        &self.text
    }
    fn f_caret(&self) -> usize {
        self.caret
    }
    fn f_anchor(&self) -> Option<usize> {
        self.anchor
    }
    fn f_sel(&self) -> Option<(usize, usize)> {
        sel_range(self.caret, self.anchor)
    }
    fn f_set_state(&mut self, caret: usize, anchor: Option<usize>) {
        self.caret = caret.min(self.text.len());
        self.anchor = anchor.map(|a| a.min(self.text.len()));
    }
    fn f_edit(
        &mut self,
        new_text: String,
        caret: usize,
        anchor: Option<usize>,
        kind: FieldEditKind,
    ) {
        if new_text != self.text {
            self.history
                .record(&self.text, self.caret, self.anchor, kind);
            self.text = new_text;
        }
        self.f_set_state(caret, anchor);
    }
    fn f_undo(&mut self) -> bool {
        let mut c = self.caret;
        let mut a = self.anchor;
        let ok = self.history.undo(&mut self.text, &mut c, &mut a);
        self.caret = c;
        self.anchor = a;
        ok
    }
    fn f_redo(&mut self) -> bool {
        let mut c = self.caret;
        let mut a = self.anchor;
        let ok = self.history.redo(&mut self.text, &mut c, &mut a);
        self.caret = c;
        self.anchor = a;
        ok
    }
    fn f_break(&mut self) {
        self.history.break_coalescing();
    }
    fn f_vim(&self) -> &FieldVim {
        &self.vim
    }
    fn f_vim_mut(&mut self) -> &mut FieldVim {
        &mut self.vim
    }
}

macro_rules! impl_range_field {
    ($ty:ty, $text:ident, $caret:ident, $sel:ident, $hist:ident, $vim:ident) => {
        impl FieldBuffer for $ty {
            fn f_text(&self) -> &str {
                &self.$text
            }
            fn f_caret(&self) -> usize {
                self.$caret
            }
            fn f_anchor(&self) -> Option<usize> {
                let len = self.$text.len();
                let caret = self.$caret.min(len);
                self.$sel.and_then(|(s, e)| {
                    let s = s.min(len);
                    let e = e.min(len);
                    if s >= e {
                        None
                    } else if caret <= s {
                        Some(e)
                    } else {
                        Some(s)
                    }
                })
            }
            fn f_sel(&self) -> Option<(usize, usize)> {
                let len = self.$text.len();
                self.$sel.and_then(|(s, e)| {
                    let s = s.min(len);
                    let e = e.min(len);
                    (s < e).then_some((s, e))
                })
            }
            fn f_set_state(&mut self, caret: usize, anchor: Option<usize>) {
                let len = self.$text.len();
                let caret = caret.min(len);
                self.$caret = caret;
                self.$sel = anchor.and_then(|a| {
                    let a = a.min(len);
                    (a != caret).then_some((a.min(caret), a.max(caret)))
                });
            }
            fn f_edit(
                &mut self,
                new_text: String,
                caret: usize,
                anchor: Option<usize>,
                kind: FieldEditKind,
            ) {
                if new_text != self.$text {
                    let prev_caret = self.$caret;
                    let prev_anchor = self.f_anchor();
                    self.$hist
                        .record(&self.$text, prev_caret, prev_anchor, kind);
                    self.$text = new_text;
                }
                self.f_set_state(caret, anchor);
            }
            fn f_undo(&mut self) -> bool {
                let mut caret = self.$caret;
                let mut anchor = self.f_anchor();
                let ok = self.$hist.undo(&mut self.$text, &mut caret, &mut anchor);
                self.f_set_state(caret, anchor);
                ok
            }
            fn f_redo(&mut self) -> bool {
                let mut caret = self.$caret;
                let mut anchor = self.f_anchor();
                let ok = self.$hist.redo(&mut self.$text, &mut caret, &mut anchor);
                self.f_set_state(caret, anchor);
                ok
            }
            fn f_break(&mut self) {
                self.$hist.break_coalescing();
            }
            fn f_vim(&self) -> &FieldVim {
                &self.$vim
            }
            fn f_vim_mut(&mut self) -> &mut FieldVim {
                &mut self.$vim
            }
        }
    };
}

impl_range_field!(MetaEditState, buffer, caret, sel, history, vim);
impl_range_field!(SidebarEditState, buffer, caret, sel, history, vim);
impl_range_field!(SwitcherState, query, caret, sel, history, vim);
impl_range_field!(EmojiPickerState, query, caret, sel, history, vim);

impl FieldBuffer for DatabaseState {
    fn f_text(&self) -> &str {
        self.editing.as_deref().unwrap_or("")
    }
    fn f_caret(&self) -> usize {
        self.edit_caret
    }
    fn f_anchor(&self) -> Option<usize> {
        let len = self.f_text().len();
        let caret = self.edit_caret.min(len);
        self.edit_sel.and_then(|(s, e)| {
            let s = s.min(len);
            let e = e.min(len);
            if s >= e {
                None
            } else if caret <= s {
                Some(e)
            } else {
                Some(s)
            }
        })
    }
    fn f_sel(&self) -> Option<(usize, usize)> {
        let len = self.f_text().len();
        self.edit_sel.and_then(|(s, e)| {
            let s = s.min(len);
            let e = e.min(len);
            (s < e).then_some((s, e))
        })
    }
    fn f_set_state(&mut self, caret: usize, anchor: Option<usize>) {
        let len = self.f_text().len();
        let caret = caret.min(len);
        self.edit_caret = caret;
        self.edit_sel = anchor.and_then(|a| {
            let a = a.min(len);
            (a != caret).then_some((a.min(caret), a.max(caret)))
        });
    }
    fn f_edit(
        &mut self,
        new_text: String,
        caret: usize,
        anchor: Option<usize>,
        kind: FieldEditKind,
    ) {
        if self.editing.is_none() {
            return;
        }
        let prev_caret = self.edit_caret;
        let prev_anchor = self.f_anchor();
        let Some(editing) = self.editing.as_mut() else {
            return;
        };
        if new_text != *editing {
            self.edit_history
                .record(editing, prev_caret, prev_anchor, kind);
            *editing = new_text;
        }
        let len = editing.len();
        let caret = caret.min(len);
        self.edit_caret = caret;
        self.edit_sel = anchor.and_then(|a| {
            let a = a.min(len);
            (a != caret).then_some((a.min(caret), a.max(caret)))
        });
    }
    fn f_undo(&mut self) -> bool {
        let prev_anchor = self.f_anchor();
        let mut caret = self.edit_caret;
        let mut anchor = prev_anchor;
        let Some(editing) = self.editing.as_mut() else {
            return false;
        };
        let ok = self.edit_history.undo(editing, &mut caret, &mut anchor);
        let len = editing.len();
        self.edit_caret = caret.min(len);
        self.edit_sel = anchor.and_then(|a| {
            let a = a.min(len);
            let c = self.edit_caret;
            (a != c).then_some((a.min(c), a.max(c)))
        });
        ok
    }
    fn f_redo(&mut self) -> bool {
        let prev_anchor = self.f_anchor();
        let mut caret = self.edit_caret;
        let mut anchor = prev_anchor;
        let Some(editing) = self.editing.as_mut() else {
            return false;
        };
        let ok = self.edit_history.redo(editing, &mut caret, &mut anchor);
        let len = editing.len();
        self.edit_caret = caret.min(len);
        self.edit_sel = anchor.and_then(|a| {
            let a = a.min(len);
            let c = self.edit_caret;
            (a != c).then_some((a.min(c), a.max(c)))
        });
        ok
    }
    fn f_break(&mut self) {
        self.edit_history.break_coalescing();
    }
    fn f_vim(&self) -> &FieldVim {
        &self.vim
    }
    fn f_vim_mut(&mut self) -> &mut FieldVim {
        &mut self.vim
    }
}

/// True when Escape in the field's current mode should close the
/// field/popup (i.e. the engine is already in Normal). Otherwise Esc
/// is fed to the engine (leaving Insert/Visual / cancelling pending)
/// and the field stays open.
pub(crate) fn field_escape<F: FieldBuffer>(field: &mut F) -> bool {
    match field.f_vim().engine.mode() {
        VimMode::Normal => true,
        _ => {
            feed_field_input(field, VimInput::key(VimKey::Esc));
            false
        }
    }
}

/// Result of feeding one key to a field: whether the editable state
/// changed and whether the Vim mode changed (so hosts can refresh
/// derived views / caret style).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FieldFeed {
    pub changed: bool,
    /// True when the buffer text changed (not just caret/anchor).
    pub text_changed: bool,
    pub mode_changed: bool,
}

/// Translate and feed a raw winit key into a field's Vim engine.
pub(crate) fn feed_field_key<F: FieldBuffer>(
    field: &mut F,
    logical_key: &Key,
    modifiers: ModifiersState,
) -> FieldFeed {
    let Some(input) = vim_input_from_key(logical_key, modifiers) else {
        return FieldFeed::default();
    };
    feed_field_input(field, input)
}

/// Feed one translated input.
pub(crate) fn feed_field_input<F: FieldBuffer>(field: &mut F, input: VimInput) -> FieldFeed {
    let before = (
        field.f_text().to_owned(),
        field.f_caret(),
        field.f_anchor(),
        field.f_vim().mode(),
    );
    let out = field.f_vim_mut().engine.feed(input);
    execute_field_commands(field, out.commands);
    if let Some(replay) = out.replay {
        let mut replay_out = VimOutput::default();
        field
            .f_vim_mut()
            .engine
            .feed_replay(&replay, &mut replay_out);
        execute_field_commands(field, replay_out.commands);
    }
    let after = (
        field.f_text().to_owned(),
        field.f_caret(),
        field.f_anchor(),
        field.f_vim().mode(),
    );
    let text_changed = before.0 != after.0;
    FieldFeed {
        changed: before.0 != after.0 || before.1 != after.1 || before.2 != after.2,
        text_changed,
        mode_changed: before.3 != after.3,
    }
}

/// Commit IME text into a field. Only modal text-entry modes accept
/// composition text; Normal/Visual ignore commits (they are command
/// keystrokes, not text).
pub(crate) fn field_ime_commit<F: FieldBuffer>(field: &mut F, text: &str) -> bool {
    if !matches!(field.f_vim().mode(), VimMode::Insert | VimMode::Replace) {
        return false;
    }
    let mut changed = false;
    for ch in text.chars() {
        if ch == '\n' || ch == '\r' {
            continue;
        }
        let key = if ch == ' ' {
            VimKey::Space
        } else {
            VimKey::Char(ch)
        };
        let feed = feed_field_input(
            field,
            VimInput {
                key,
                ctrl: false,
                alt: false,
                shift: false,
            },
        );
        changed |= feed.changed;
    }
    changed
}

/// Common Ctrl/Command chords shared by every field handler. Returns
/// true when the chord was consumed. `clipboard` is read/passed by
/// the caller to avoid borrowing App while a field is mutably
/// borrowed.
pub(crate) fn field_ctrl_chord<F: FieldBuffer>(
    field: &mut F,
    key: Key,
    modifiers: ModifiersState,
    paste_text: &str,
    copied: &mut Option<String>,
) -> bool {
    if !(modifiers.control_key() || modifiers.super_key()) {
        return false;
    }
    match key {
        Key::Character(s) => {
            let shift = modifiers.shift_key();
            match s.to_lowercase().as_str() {
                "a" => {
                    let len = field.f_text().len();
                    field.f_set_state(len, Some(0));
                    field.f_break();
                    true
                }
                "c" => {
                    if let Some((s, e)) = field.f_sel() {
                        let text = field.f_text()[s..e].to_owned();
                        if !text.is_empty() {
                            *copied = Some(text);
                        }
                    }
                    true
                }
                "x" => {
                    if let Some((s, e)) = field.f_sel() {
                        let text = field.f_text()[s..e].to_owned();
                        if !text.is_empty() {
                            *copied = Some(text);
                            delete_field_range(field, s, e);
                        }
                    }
                    true
                }
                "v" => {
                    if !paste_text.is_empty() {
                        insert_field_text(field, paste_text);
                    }
                    true
                }
                "z" if shift => {
                    field_redo(field);
                    true
                }
                "z" => {
                    field_undo(field);
                    true
                }
                "y" => {
                    field_redo(field);
                    true
                }
                _ => false,
            }
        }
        Key::Named(NamedKey::Backspace) => {
            let caret = field.f_caret().min(field.f_text().len());
            if let Some((s, e)) = field.f_sel() {
                delete_field_range(field, s, e);
            } else {
                let from = word_left_offset(field.f_text(), caret);
                if from < caret {
                    delete_field_range(field, from, caret);
                }
            }
            true
        }
        Key::Named(NamedKey::Delete) => {
            if let Some((s, e)) = field.f_sel() {
                delete_field_range(field, s, e);
            }
            true
        }
        Key::Named(NamedKey::ArrowLeft) => {
            let caret = field.f_caret().min(field.f_text().len());
            let to = word_left_offset(field.f_text(), caret);
            field.f_set_state(to, None);
            field.f_break();
            true
        }
        Key::Named(NamedKey::ArrowRight) => {
            let caret = field.f_caret().min(field.f_text().len());
            let to = word_right_offset(field.f_text(), caret);
            field.f_set_state(to, None);
            field.f_break();
            true
        }
        _ => false,
    }
}

fn field_undo<F: FieldBuffer>(field: &mut F) {
    if field.f_undo() {
        let mode = field.f_vim().engine.mode();
        if mode == VimMode::Normal {
            let text = field.f_text().to_owned();
            let caret = clamp_normal_field(&text, field.f_caret());
            field.f_set_state(caret, None);
        }
        field.f_vim_mut().clear_visual();
        field.f_break();
    }
}

fn field_redo<F: FieldBuffer>(field: &mut F) {
    if field.f_redo() {
        let mode = field.f_vim().engine.mode();
        if mode == VimMode::Normal {
            let text = field.f_text().to_owned();
            let caret = clamp_normal_field(&text, field.f_caret());
            field.f_set_state(caret, None);
        }
        field.f_vim_mut().clear_visual();
        field.f_break();
    }
}

fn clamp_normal_field(text: &str, pos: usize) -> usize {
    if text.is_empty() {
        return 0;
    }
    let pos = grapheme_floor(text, pos.min(text.len()));
    if pos >= text.len() {
        grapheme_floor(text, prev_char_boundary(text, text.len()))
    } else {
        pos
    }
}

fn clamp_boundary(text: &str, pos: usize) -> usize {
    grapheme_floor(text, pos.min(text.len()))
}

pub(crate) fn insert_field_text<F: FieldBuffer>(field: &mut F, text: &str) {
    let clean = single_line(text);
    let cur = field.f_text().to_owned();
    let (start, end) = field.f_sel().unwrap_or_else(|| {
        let c = clamp_boundary(&cur, field.f_caret());
        (c, c)
    });
    if clean.is_empty() && start == end {
        return;
    }
    let mut new = cur.clone();
    new.replace_range(start..end, &clean);
    let caret = start + clean.len();
    field.f_edit(new, caret, None, FieldEditKind::Insert);
}

fn delete_field_range<F: FieldBuffer>(field: &mut F, start: usize, end: usize) -> bool {
    let cur = field.f_text().to_owned();
    let start = clamp_boundary(&cur, start);
    let end = clamp_boundary(&cur, end);
    if start >= end {
        return false;
    }
    let mut new = cur.clone();
    new.replace_range(start..end, "");
    let caret = start.min(new.len());
    field.f_edit(new, caret, None, FieldEditKind::Delete);
    true
}

fn first_nonblank_field(text: &str) -> usize {
    text.len() - text.trim_start_matches([' ', '\t']).len()
}

fn word_class(ch: char, big: bool) -> u8 {
    if ch.is_whitespace() {
        0
    } else if big || is_word_char(ch) {
        1
    } else {
        2
    }
}

fn class_at_field(text: &str, pos: usize, big: bool) -> u8 {
    text.get(pos..)
        .and_then(|s| s.chars().next())
        .map_or(0, |c| word_class(c, big))
}

fn word_forward_field(text: &str, mut pos: usize, count: usize, big: bool) -> usize {
    let len = text.len();
    for _ in 0..count.max(1) {
        if pos >= len {
            return len;
        }
        let cls = class_at_field(text, pos, big);
        if cls != 0 {
            while pos < len && class_at_field(text, pos, big) == cls {
                pos = next_char_boundary(text, pos);
            }
        }
        while pos < len && class_at_field(text, pos, big) == 0 {
            pos = next_char_boundary(text, pos);
        }
    }
    pos
}

fn word_backward_field(text: &str, mut pos: usize, count: usize, big: bool) -> usize {
    for _ in 0..count.max(1) {
        if pos == 0 {
            return 0;
        }
        pos = prev_char_boundary(text, pos);
        while pos > 0 && class_at_field(text, pos, big) == 0 {
            pos = prev_char_boundary(text, pos);
        }
        let cls = class_at_field(text, pos, big);
        if cls != 0 {
            while pos > 0 {
                let prev = prev_char_boundary(text, pos);
                if class_at_field(text, prev, big) != cls {
                    break;
                }
                pos = prev;
            }
        }
    }
    pos
}

fn word_end_field(text: &str, mut pos: usize, count: usize, big: bool) -> usize {
    let len = text.len();
    for _ in 0..count.max(1) {
        if pos >= len {
            return len;
        }
        let mut next = next_char_boundary(text, pos);
        while next < len && class_at_field(text, next, big) == 0 {
            next = next_char_boundary(text, next);
        }
        pos = next;
        if pos >= len {
            return len;
        }
        let cls = class_at_field(text, pos, big);
        while pos < len {
            let n = next_char_boundary(text, pos);
            if n >= len || class_at_field(text, n, big) != cls {
                break;
            }
            pos = n;
        }
    }
    pos
}

fn find_char_field(
    text: &str,
    from: usize,
    ch: char,
    forward: bool,
    till: bool,
    count: usize,
) -> usize {
    let mut cur = from.min(text.len());
    let n = count.max(1);
    if forward {
        for step in 0..n {
            let mut found = None;
            let mut p = cur;
            if p < text.len() {
                p = next_char_boundary(text, p);
            }
            while p < text.len() {
                if text[p..].chars().next() == Some(ch) {
                    found = Some(p);
                    break;
                }
                p = next_char_boundary(text, p);
            }
            let Some(f) = found else {
                return from;
            };
            cur = f;
            if till && step + 1 == n {
                return if cur == from {
                    from
                } else {
                    prev_char_boundary(text, cur)
                };
            }
        }
        cur
    } else {
        for step in 0..n {
            let mut found = None;
            let mut p = cur;
            while p > 0 {
                p = prev_char_boundary(text, p);
                if text[p..].chars().next() == Some(ch) {
                    found = Some(p);
                    break;
                }
            }
            let Some(f) = found else {
                return from;
            };
            cur = f;
            if till && step + 1 == n {
                let next = next_char_boundary(text, cur);
                return next.min(from);
            }
        }
        cur
    }
}

fn field_motion_target(
    text: &str,
    from: usize,
    motion: VimMotion,
    count: usize,
    last_find: Option<(char, bool, bool)>,
    visual: bool,
) -> (usize, Option<(char, bool, bool)>) {
    let len = text.len();
    let from = from.min(len);
    let count = count.max(1);
    match motion {
        VimMotion::Left => {
            let mut p = from;
            for _ in 0..count {
                p = prev_char_boundary(text, p);
            }
            (p, None)
        }
        VimMotion::Right => {
            let mut p = from;
            for _ in 0..count {
                if p >= len {
                    break;
                }
                p = next_char_boundary(text, p);
            }
            (p, None)
        }
        VimMotion::WordForward => (word_forward_field(text, from, count, false), None),
        VimMotion::BigWordForward => (word_forward_field(text, from, count, true), None),
        VimMotion::WordBackward => (word_backward_field(text, from, count, false), None),
        VimMotion::BigWordBackward => (word_backward_field(text, from, count, true), None),
        VimMotion::WordEnd => (word_end_field(text, from, count, false), None),
        VimMotion::BigWordEnd => (word_end_field(text, from, count, true), None),
        VimMotion::LineStart | VimMotion::DocStart => (0, None),
        VimMotion::FirstNonBlank => (first_nonblank_field(text), None),
        VimMotion::LineEnd | VimMotion::DocEnd => {
            if visual {
                (len, None)
            } else {
                (
                    if len == 0 {
                        0
                    } else {
                        prev_char_boundary(text, len)
                    },
                    None,
                )
            }
        }
        VimMotion::FindChar { ch, forward, till } => {
            let next = Some((ch, forward, till));
            (find_char_field(text, from, ch, forward, till, count), next)
        }
        VimMotion::RepeatFind { reverse } => {
            if let Some((ch, forward, till)) = last_find {
                (
                    find_char_field(
                        text,
                        from,
                        ch,
                        if reverse { !forward } else { forward },
                        till,
                        count,
                    ),
                    None,
                )
            } else {
                (from, None)
            }
        }
        VimMotion::NextLine | VimMotion::PrevLine => (
            if matches!(motion, VimMotion::NextLine) {
                len
            } else {
                0
            },
            None,
        ),
        VimMotion::Down | VimMotion::Up | VimMotion::PageDown | VimMotion::PageUp => (from, None),
    }
}

fn field_word_text_object(text: &str, g: usize, around: bool, big: bool) -> (usize, usize) {
    if text.is_empty() {
        return (0, 0);
    }
    let len = text.len();
    let mut pos = g.min(prev_char_boundary(text, len));
    let cls = class_at_field(text, pos, big);
    let mut start = pos;
    let mut end = pos;
    if cls == 0 {
        while start > 0 && class_at_field(text, prev_char_boundary(text, start), big) == 0 {
            start = prev_char_boundary(text, start);
        }
        while end < len && class_at_field(text, end, big) == 0 {
            end = next_char_boundary(text, end);
        }
    } else {
        while start > 0 && class_at_field(text, prev_char_boundary(text, start), big) == cls {
            start = prev_char_boundary(text, start);
        }
        while end < len && class_at_field(text, end, big) == cls {
            end = next_char_boundary(text, end);
        }
    }
    if around {
        if cls == 0 {
            while end < len && class_at_field(text, end, big) != 0 {
                end = next_char_boundary(text, end);
            }
        } else {
            while end < len && class_at_field(text, end, big) == 0 {
                end = next_char_boundary(text, end);
            }
        }
    }
    pos = start;
    let _ = pos;
    (start, end)
}

fn field_text_object_range(
    text: &str,
    from: usize,
    around: bool,
    kind: VimTextObjectKind,
    count: usize,
) -> (usize, usize) {
    let len = text.len();
    let g = from.min(len);
    match kind {
        VimTextObjectKind::Word | VimTextObjectKind::BigWord => {
            let big = matches!(kind, VimTextObjectKind::BigWord);
            let (start, mut end) = field_word_text_object(text, g, around, big);
            for _ in 1..count.max(1) {
                if end >= len {
                    break;
                }
                let next = word_forward_field(text, end, 1, big);
                let (_, e2) = field_word_text_object(text, next, around, big);
                end = e2;
            }
            (start, end)
        }
        VimTextObjectKind::Quote(q) => {
            let mut open = None;
            let mut close = None;
            let mut pos = 0usize;
            while pos < len {
                if text[pos..].starts_with(q) {
                    if open.is_some() {
                        if pos >= g {
                            close = Some(pos);
                            break;
                        }
                        open = Some(pos);
                    } else if pos <= g {
                        open = Some(pos);
                    } else {
                        close = Some(pos);
                        break;
                    }
                }
                pos = next_char_boundary(text, pos);
            }
            match (open, close) {
                (Some(a), Some(b)) if a < b => {
                    if around {
                        (a, next_char_boundary(text, b))
                    } else {
                        (next_char_boundary(text, a).min(b), b)
                    }
                }
                _ => (g, g),
            }
        }
        VimTextObjectKind::Bracket(open_ch) => {
            let (open_ch, close_ch) = match open_ch {
                '(' => ('(', ')'),
                '{' => ('{', '}'),
                '[' => ('[', ']'),
                '<' => ('<', '>'),
                _ => ('(', ')'),
            };
            let mut depth = 0i32;
            let mut left = None;
            let mut p = if g >= len && len > 0 {
                prev_char_boundary(text, len)
            } else {
                g
            };
            loop {
                if let Some(ch) = text.get(p..).and_then(|s| s.chars().next()) {
                    if ch == close_ch {
                        depth += 1;
                    } else if ch == open_ch {
                        if depth == 0 {
                            left = Some(p);
                            break;
                        }
                        depth -= 1;
                    }
                }
                if p == 0 {
                    break;
                }
                p = prev_char_boundary(text, p);
            }
            let mut right = None;
            depth = 0;
            let mut p2 = g;
            while p2 < len {
                if let Some(ch) = text.get(p2..).and_then(|s| s.chars().next()) {
                    if ch == open_ch {
                        depth += 1;
                    } else if ch == close_ch {
                        if depth == 0 {
                            right = Some(p2);
                            break;
                        }
                        depth -= 1;
                    }
                }
                p2 = next_char_boundary(text, p2);
            }
            match (left, right) {
                (Some(a), Some(b)) if a < b => {
                    if around {
                        (a, next_char_boundary(text, b))
                    } else {
                        (next_char_boundary(text, a).min(b), b)
                    }
                }
                _ => (g, g),
            }
        }
        VimTextObjectKind::Tag => {
            let (a, b) =
                field_text_object_range(text, g, around, VimTextObjectKind::Bracket('<'), 1);
            if a < b { (a, b) } else { (0, len) }
        }
        VimTextObjectKind::Paragraph => (0, len),
    }
}

fn field_search(
    field_text: &str,
    from: usize,
    query: &str,
    forward: bool,
    count: usize,
) -> Option<usize> {
    if query.is_empty() || field_text.is_empty() {
        return None;
    }
    let len = field_text.len();
    let mut pos = from.min(len);
    let mut found = None;
    for _ in 0..count.max(1) {
        let hit = if forward {
            let start = next_char_boundary(field_text, pos.min(len.saturating_sub(1)));
            let start = start.min(len);
            field_text[start..]
                .find(query)
                .map(|i| start + i)
                .or_else(|| field_text.find(query))
        } else {
            let end = if pos > 0 {
                prev_char_boundary(field_text, pos.min(len))
            } else {
                0
            };
            field_text[..end]
                .rfind(query)
                .or_else(|| field_text.rfind(query))
        };
        match hit {
            Some(h) => {
                found = Some(h);
                pos = h;
            }
            None => return None,
        }
    }
    found
}

fn resolve_field_operator<F: FieldBuffer>(
    field: &F,
    target: VimTarget,
    count: usize,
    linewise_hint: bool,
) -> Option<(usize, usize, bool)> {
    let text = field.f_text();
    let len = text.len();
    let caret = clamp_boundary(text, field.f_caret());
    let visual = field.f_vim().engine.mode().is_visual();
    match target {
        VimTarget::Line => Some((0, len, true)),
        VimTarget::ToBlockEnd => Some((caret, len, false)),
        VimTarget::Selection => {
            let linewise = field.f_vim().visual_linewise;
            if linewise {
                Some((0, len, true))
            } else {
                let anchor = field
                    .f_vim()
                    .visual_anchor
                    .or_else(|| field.f_anchor())
                    .unwrap_or(caret);
                let lo = anchor.min(caret);
                let hi = anchor.max(caret);
                let end = if hi >= len {
                    len
                } else {
                    next_char_boundary(text, hi)
                };
                Some((lo.min(len), end, false))
            }
        }
        VimTarget::TextObject { around, kind } => {
            let (s, e) = field_text_object_range(text, caret, around, kind, count);
            if s < e { Some((s, e, false)) } else { None }
        }
        VimTarget::Motion(motion) => {
            if linewise_hint {
                return Some((0, len, true));
            }
            let last_find = field.f_vim().last_find;
            let (dst, _) = field_motion_target(text, caret, motion, count, last_find, visual);
            let range = match motion {
                VimMotion::Right | VimMotion::WordForward | VimMotion::BigWordForward => {
                    (caret, dst.max(caret))
                }
                VimMotion::WordEnd | VimMotion::BigWordEnd => {
                    let hi = dst.max(caret);
                    let end = if hi >= len {
                        len
                    } else {
                        next_char_boundary(text, hi)
                    };
                    (caret, end)
                }
                VimMotion::LineEnd | VimMotion::DocEnd => (caret, len),
                VimMotion::Left
                | VimMotion::WordBackward
                | VimMotion::BigWordBackward
                | VimMotion::LineStart
                | VimMotion::FirstNonBlank
                | VimMotion::DocStart => (dst.min(caret), caret),
                VimMotion::FindChar { forward, .. } => {
                    if forward {
                        let hi = dst.max(caret);
                        let end = if hi >= len {
                            len
                        } else {
                            next_char_boundary(text, hi)
                        };
                        (caret, end)
                    } else {
                        (dst.min(caret), caret)
                    }
                }
                VimMotion::RepeatFind { .. } => (dst.min(caret), dst.max(caret)),
                VimMotion::Down
                | VimMotion::Up
                | VimMotion::NextLine
                | VimMotion::PrevLine
                | VimMotion::PageDown
                | VimMotion::PageUp => (0, len),
            };
            Some((range.0.min(len), range.1.min(len), false))
        }
    }
}

fn field_set_visual_selection<F: FieldBuffer>(field: &mut F, anchor: usize, caret: usize) {
    if field.f_vim().visual_linewise {
        let len = field.f_text().len();
        field.f_set_state(len, Some(0));
    } else {
        field.f_set_state(caret, (anchor != caret).then_some(anchor));
    }
    field.f_break();
}

fn field_execute_command<F: FieldBuffer>(field: &mut F, cmd: VimCommand) {
    match cmd {
        VimCommand::Move {
            motion,
            count,
            extend: _,
        } => {
            let text = field.f_text().to_owned();
            let caret = clamp_boundary(&text, field.f_caret());
            let visual = field.f_vim().engine.mode().is_visual();
            let linewise_visual = field.f_vim().visual_linewise;
            if visual && linewise_visual {
                let len = text.len();
                let anchor = field.f_vim().visual_anchor.unwrap_or(0);
                field.f_set_state(len, Some(0).filter(|_| anchor != usize::MAX));
                field.f_break();
                return;
            }
            let last_find = field.f_vim().last_find;
            let (target, new_find) =
                field_motion_target(&text, caret, motion, count, last_find, visual);
            if let Some(f) = new_find {
                field.f_vim_mut().last_find = Some(f);
            }
            if visual {
                let anchor = field.f_vim().visual_anchor.unwrap_or(caret);
                field_set_visual_selection(field, anchor, target);
            } else {
                let target = clamp_normal_field(&text, target);
                field.f_set_state(target, None);
                field.f_break();
            }
        }
        VimCommand::Operator {
            operator,
            target,
            count,
            register,
            linewise,
        } => {
            field_operator(field, operator, target, count, register, linewise);
        }
        VimCommand::DeleteChars {
            count,
            backward,
            register,
        } => {
            let text = field.f_text().to_owned();
            let caret = clamp_boundary(&text, field.f_caret());
            let (start, end) = if backward {
                let mut s = caret;
                for _ in 0..count.max(1) {
                    s = prev_char_boundary(&text, s);
                }
                (s, caret)
            } else {
                let mut e = caret;
                for _ in 0..count.max(1) {
                    if e >= text.len() {
                        break;
                    }
                    e = next_char_boundary(&text, e);
                }
                (caret, e)
            };
            if start < end {
                let deleted = text[start..end].to_owned();
                field
                    .f_vim_mut()
                    .engine
                    .store_register(register, deleted, false);
                delete_field_range(field, start, end);
                let text = field.f_text().to_owned();
                let c = clamp_normal_field(&text, field.f_caret());
                field.f_set_state(c, None);
                field.f_vim_mut().clear_visual();
                field.f_break();
            }
        }
        VimCommand::ReplaceChar { ch, count } => {
            let text = field.f_text().to_owned();
            let caret = clamp_boundary(&text, field.f_caret());
            if caret >= text.len() {
                return;
            }
            let mut end = caret;
            for _ in 0..count.max(1) {
                if end >= text.len() {
                    break;
                }
                end = next_char_boundary(&text, end);
            }
            if start_cmp(end, caret) {
                let n = text[caret..end].chars().count();
                let replacement: String = std::iter::repeat_n(ch, n).collect();
                let mut new = text.clone();
                new.replace_range(caret..end, &replacement);
                let c = clamp_normal_field(&new, caret);
                field.f_edit(new, c, None, FieldEditKind::Delete);
                field.f_vim_mut().clear_visual();
                field.f_break();
            }
        }
        VimCommand::EnterInsert(position) => {
            let text = field.f_text().to_owned();
            let caret = clamp_boundary(&text, field.f_caret());
            let target = match position {
                InsertPosition::Before => caret,
                InsertPosition::After => {
                    if text.is_empty() || caret >= text.len() {
                        text.len()
                    } else {
                        next_char_boundary(&text, caret)
                    }
                }
                InsertPosition::LineStart => first_nonblank_field(&text),
                InsertPosition::LineEnd | InsertPosition::OpenBelow | InsertPosition::OpenAbove => {
                    text.len()
                }
            };
            field.f_set_state(target, None);
            field.f_break();
        }
        VimCommand::EnterReplaceMode => {
            let text = field.f_text().to_owned();
            let caret = clamp_boundary(&text, field.f_caret());
            field.f_set_state(caret, None);
        }
        VimCommand::InsertText(s) => insert_field_text(field, &s),
        VimCommand::InsertNewline => insert_field_text(field, " "),
        VimCommand::InsertTab => insert_field_text(field, "\t"),
        VimCommand::InsertOutdent => {}
        VimCommand::InsertBackspace => {
            if let Some((s, e)) = field.f_sel() {
                delete_field_range(field, s, e);
            } else {
                let text = field.f_text().to_owned();
                let caret = clamp_boundary(&text, field.f_caret());
                if caret > 0 {
                    let prev = prev_char_boundary(&text, caret);
                    delete_field_range(field, prev, caret);
                }
            }
            field.f_break();
        }
        VimCommand::InsertDelete => {
            if let Some((s, e)) = field.f_sel() {
                delete_field_range(field, s, e);
            } else {
                let text = field.f_text().to_owned();
                let caret = clamp_boundary(&text, field.f_caret());
                if caret < text.len() {
                    let next = next_char_boundary(&text, caret);
                    delete_field_range(field, caret, next);
                }
            }
            field.f_break();
        }
        VimCommand::InsertDeleteWord => {
            if let Some((s, e)) = field.f_sel() {
                delete_field_range(field, s, e);
            } else {
                let text = field.f_text().to_owned();
                let caret = clamp_boundary(&text, field.f_caret());
                let from = word_left_offset(&text, caret);
                if from < caret {
                    delete_field_range(field, from, caret);
                }
            }
            field.f_break();
        }
        VimCommand::InsertMove(mv) => {
            let text = field.f_text().to_owned();
            let caret = clamp_boundary(&text, field.f_caret());
            let target = match mv {
                InsertMove::Left => prev_char_boundary(&text, caret),
                InsertMove::Right => next_char_boundary(&text, caret),
                InsertMove::Home => 0,
                InsertMove::End => text.len(),
                InsertMove::Up | InsertMove::Down => caret,
            };
            field.f_set_state(target, None);
            field.f_break();
        }
        VimCommand::LeaveInsert => {
            let text = field.f_text().to_owned();
            let caret = clamp_boundary(&text, field.f_caret());
            let target = if caret > 0 {
                prev_char_boundary(&text, caret)
            } else {
                0
            };
            let c = clamp_normal_field(&text, target);
            field.f_set_state(c, None);
            field.f_vim_mut().clear_visual();
            field.f_break();
        }
        VimCommand::ReplaceText(ch) => {
            let text = field.f_text().to_owned();
            let caret = clamp_boundary(&text, field.f_caret());
            let s = ch.to_string();
            let new_text;
            let new_caret;
            if caret < text.len() {
                let next = next_char_boundary(&text, caret);
                let mut new = text.clone();
                new.replace_range(caret..next, &s);
                new_text = new;
                new_caret = caret + s.len();
            } else {
                let mut new = text.clone();
                new.push_str(&s);
                new_text = new;
                new_caret = new_text.len();
            }
            field.f_edit(new_text, new_caret, None, FieldEditKind::Insert);
        }
        VimCommand::Paste {
            before,
            count,
            register,
            replace_selection,
        } => {
            let Some(val) = field.f_vim().engine.register(register).cloned() else {
                return;
            };
            let pasted = single_line(&val.text.repeat(count.max(1)));
            if pasted.is_empty() {
                return;
            }
            if replace_selection && field.f_sel().is_some() {
                insert_field_text(field, &pasted);
                let text = field.f_text().to_owned();
                let c = clamp_normal_field(&text, field.f_caret());
                field.f_set_state(c, None);
            } else {
                let text = field.f_text().to_owned();
                let caret = clamp_boundary(&text, field.f_caret());
                let pos = if val.linewise {
                    if before { 0 } else { text.len() }
                } else if before {
                    caret
                } else if text.is_empty() || caret >= text.len() {
                    text.len()
                } else {
                    next_char_boundary(&text, caret)
                };
                let mut new = text.clone();
                new.insert_str(pos, &pasted);
                let end = pos + pasted.len();
                let c = clamp_normal_field(&new, end);
                field.f_edit(new, c, None, FieldEditKind::Insert);
            }
            field.f_vim_mut().clear_visual();
            field.f_break();
        }
        VimCommand::Undo => field_undo(field),
        VimCommand::Redo => field_redo(field),
        VimCommand::Join { .. } => {}
        VimCommand::ToggleCase { count } => {
            let text = field.f_text().to_owned();
            let caret = clamp_boundary(&text, field.f_caret());
            let mut end = caret;
            for _ in 0..count.max(1) {
                if end >= text.len() {
                    break;
                }
                end = next_char_boundary(&text, end);
            }
            if end > caret {
                let toggled: String = text[caret..end]
                    .chars()
                    .flat_map(|c| {
                        if c.is_uppercase() {
                            c.to_lowercase().collect::<Vec<_>>()
                        } else {
                            c.to_uppercase().collect::<Vec<_>>()
                        }
                    })
                    .collect();
                let mut new = text.clone();
                new.replace_range(caret..end, &toggled);
                let c = clamp_normal_field(&new, end);
                field.f_edit(new, c, None, FieldEditKind::Delete);
                field.f_vim_mut().clear_visual();
                field.f_break();
            }
        }
        VimCommand::EnterVisual { linewise } => {
            let text = field.f_text().to_owned();
            let caret = clamp_boundary(&text, field.f_caret());
            field.f_vim_mut().visual_anchor = Some(caret);
            field.f_vim_mut().visual_linewise = linewise;
            if linewise {
                let len = text.len();
                field.f_set_state(len, Some(0));
            } else {
                field.f_set_state(caret, None);
            }
            field.f_break();
        }
        VimCommand::ExitVisual => {
            let text = field.f_text().to_owned();
            let caret = clamp_normal_field(&text, field.f_caret());
            field.f_vim_mut().clear_visual();
            field.f_set_state(caret, None);
            field.f_break();
        }
        VimCommand::SwapVisualEnds => {
            let text = field.f_text().to_owned();
            let caret = clamp_boundary(&text, field.f_caret());
            let anchor = field.f_vim().visual_anchor.unwrap_or(caret);
            field.f_vim_mut().visual_anchor = Some(caret);
            field_set_visual_selection(field, caret, anchor);
        }
        VimCommand::VisualTextObject {
            around,
            kind,
            count,
            linewise,
        } => {
            let text = field.f_text().to_owned();
            let caret = clamp_boundary(&text, field.f_caret());
            let (s, e) = field_text_object_range(&text, caret, around, kind, count);
            if s < e {
                field.f_vim_mut().visual_linewise = linewise;
                field.f_vim_mut().visual_anchor = Some(s);
                field.f_set_state(e, Some(s));
                field.f_break();
            }
        }
        VimCommand::Search {
            query,
            direction,
            count,
        } => {
            let text = field.f_text().to_owned();
            let caret = clamp_boundary(&text, field.f_caret());
            let forward = matches!(direction, crate::vim::SearchDirection::Forward);
            if let Some(hit) = field_search(&text, caret, &query, forward, count) {
                let c = clamp_normal_field(&text, hit);
                field.f_set_state(c, None);
            }
            field.f_break();
        }
        VimCommand::SearchRepeat { reverse, count } => {
            if let Some((query, direction)) = field.f_vim().engine.last_search().cloned() {
                let forward = if reverse {
                    matches!(direction, crate::vim::SearchDirection::Backward)
                } else {
                    matches!(direction, crate::vim::SearchDirection::Forward)
                };
                let text = field.f_text().to_owned();
                let caret = clamp_boundary(&text, field.f_caret());
                if let Some(hit) = field_search(&text, caret, &query, forward, count) {
                    let c = clamp_normal_field(&text, hit);
                    field.f_set_state(c, None);
                }
                field.f_break();
            }
        }
        VimCommand::SearchWord { forward, count } => {
            let text = field.f_text().to_owned();
            let caret = clamp_boundary(&text, field.f_caret());
            let (s, e) = field_word_text_object(&text, caret, false, false);
            if e > s {
                let word = text[s..e].to_owned();
                field.f_vim_mut().engine.set_last_search(
                    word.clone(),
                    if forward {
                        crate::vim::SearchDirection::Forward
                    } else {
                        crate::vim::SearchDirection::Backward
                    },
                );
                if let Some(hit) = field_search(&text, caret, &word, forward, count) {
                    let c = clamp_normal_field(&text, hit);
                    field.f_set_state(c, None);
                }
            }
            field.f_break();
        }
        VimCommand::Ex(_) | VimCommand::Scroll(_) | VimCommand::Beep => {}
    }
}

fn start_cmp(a: usize, b: usize) -> bool {
    a > b
}

fn field_operator<F: FieldBuffer>(
    field: &mut F,
    operator: VimOperator,
    target: VimTarget,
    count: usize,
    register: Option<char>,
    linewise: bool,
) {
    let Some((mut start, mut end, resolved_linewise)) =
        resolve_field_operator(field, target, count, linewise)
    else {
        field.f_vim_mut().clear_visual();
        return;
    };
    let text = field.f_text().to_owned();
    start = clamp_boundary(&text, start);
    end = clamp_boundary(&text, end);
    if start > end {
        std::mem::swap(&mut start, &mut end);
    }
    let piece = text[start..end].to_owned();
    match operator {
        VimOperator::Yank => {
            field
                .f_vim_mut()
                .engine
                .store_register(register, piece, resolved_linewise);
            let c = clamp_normal_field(&text, start);
            field.f_set_state(c, None);
        }
        VimOperator::Delete => {
            field
                .f_vim_mut()
                .engine
                .store_register(register, piece, resolved_linewise);
            if start < end {
                let mut new = text.clone();
                new.replace_range(start..end, "");
                let c = clamp_normal_field(&new, start);
                field.f_edit(new, c, None, FieldEditKind::Delete);
            }
        }
        VimOperator::Change => {
            field
                .f_vim_mut()
                .engine
                .store_register(register, piece, resolved_linewise);
            if start < end {
                let mut new = text.clone();
                new.replace_range(start..end, "");
                let c = start.min(new.len());
                field.f_edit(new, c, None, FieldEditKind::Delete);
            } else {
                field.f_set_state(start, None);
            }
        }
        VimOperator::Upper | VimOperator::Lower => {
            if start < end {
                let transformed: String = match operator {
                    VimOperator::Upper => piece.to_uppercase(),
                    VimOperator::Lower => piece.to_lowercase(),
                    _ => unreachable!(),
                };
                let mut new = text.clone();
                new.replace_range(start..end, &transformed);
                let c = clamp_normal_field(&new, start);
                field.f_edit(new, c, None, FieldEditKind::Delete);
            }
        }
        VimOperator::Indent | VimOperator::Outdent => {
            // Single-line fields have nothing to indent; consume the
            // operator like Vim does without altering the value.
        }
    }
    field.f_vim_mut().clear_visual();
    field.f_break();
}

fn execute_field_commands<F: FieldBuffer>(field: &mut F, commands: Vec<VimCommand>) {
    for cmd in commands {
        field_execute_command(field, cmd);
    }
}
