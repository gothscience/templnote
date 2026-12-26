//! Vim engine host adapter for the document editor.
//!
//! Translates winit key events into `VimInput`s, feeds the reusable
//! engine in `vim.rs`, and executes the resulting `VimCommand`s
//! against `editor_core::Document`. The same engine also drives the
//! modal text fields (see `app_fields.rs`); this file owns the
//! document-specific target adapter.

use super::*;
use crate::vim::{
    InsertMove, InsertPosition, ScrollKind, SearchDirection, VimCommand, VimInput, VimKey,
    VimMotion, VimOperator, VimOutput, VimTarget, VimTextObjectKind,
};

/// Active Visual-mode anchor/active character positions. The document
/// selection is mirrored for rendering/copy, but the Vim endpoint is
/// kept separately because characterwise visual selections include
/// the character under the active end (Document's selection end is
/// exclusive).
#[derive(Debug, Clone, Copy)]
pub(crate) struct VimVisualState {
    pub anchor: Cursor,
    pub active: Cursor,
    pub linewise: bool,
}

/// Translate a winit logical key + modifiers into an engine input.
pub(crate) fn vim_input_from_key(key: &Key, modifiers: ModifiersState) -> Option<VimInput> {
    let ctrl = modifiers.control_key() || modifiers.super_key();
    let alt = modifiers.alt_key();
    let shift = modifiers.shift_key();
    let key = match key {
        Key::Character(s) => {
            let mut chars = s.chars().filter(|c| !c.is_control());
            let c = chars.next()?;
            VimKey::Char(if ctrl { c.to_ascii_lowercase() } else { c })
        }
        Key::Named(named) => match named {
            NamedKey::Space => VimKey::Space,
            NamedKey::Enter => VimKey::Enter,
            NamedKey::Escape => VimKey::Esc,
            NamedKey::Backspace => VimKey::Backspace,
            NamedKey::Delete => VimKey::Delete,
            NamedKey::ArrowLeft => VimKey::Left,
            NamedKey::ArrowRight => VimKey::Right,
            NamedKey::ArrowUp => VimKey::Up,
            NamedKey::ArrowDown => VimKey::Down,
            NamedKey::Home => VimKey::Home,
            NamedKey::End => VimKey::End,
            NamedKey::PageUp => VimKey::PageUp,
            NamedKey::PageDown => VimKey::PageDown,
            NamedKey::Tab => {
                if shift {
                    VimKey::BackTab
                } else {
                    VimKey::Tab
                }
            }
            _ => return None,
        },
        _ => return None,
    };
    Some(VimInput {
        key,
        ctrl,
        alt,
        shift,
    })
}

/// A snapshot of the document as one global text buffer with each
/// block's byte range. Block separators are single `\n` bytes.
pub(crate) struct GlobalDoc {
    pub text: String,
    pub spans: Vec<(Cursor, usize, usize)>,
}

impl GlobalDoc {
    pub(crate) fn new(doc: &Document) -> Self {
        let paths = doc.flat_paths();
        let mut text = String::new();
        let mut spans = Vec::with_capacity(paths.len());
        for (i, path) in paths.iter().enumerate() {
            if i > 0 {
                text.push('\n');
            }
            let start = text.len();
            if let Some(block) = doc.block_at_cursor_path(path) {
                text.push_str(&block.plain_text());
            }
            let end = text.len();
            spans.push((*path, start, end));
        }
        Self { text, spans }
    }

    pub(crate) fn cursor_to_g(&self, cursor: &Cursor) -> usize {
        for (path, start, end) in &self.spans {
            if path.block_index == cursor.block_index && path.column == cursor.column {
                return *start + cursor.byte_offset.min(end - start);
            }
        }
        if let Some((_, start, _)) = self.spans.last() {
            *start
        } else {
            0
        }
    }

    pub(crate) fn g_to_cursor(&self, g: usize, prefer_next: bool) -> Option<Cursor> {
        if self.spans.is_empty() {
            return None;
        }
        let g = g.min(self.text.len());
        for (i, (path, start, end)) in self.spans.iter().enumerate() {
            if g < *start {
                return Some(Cursor {
                    block_index: path.block_index,
                    byte_offset: 0,
                    column: path.column,
                });
            }
            if g < *end || (g == *end && !prefer_next) {
                return Some(Cursor {
                    block_index: path.block_index,
                    byte_offset: g - start,
                    column: path.column,
                });
            }
            // Exactly at a block's end. If the next byte is the
            // separator newline, `prefer_next` maps to the next
            // block's start; otherwise stay at this block's end.
            if g == *end {
                if prefer_next && i + 1 < self.spans.len() {
                    let next = &self.spans[i + 1].0;
                    return Some(Cursor {
                        block_index: next.block_index,
                        byte_offset: 0,
                        column: next.column,
                    });
                }
                return Some(Cursor {
                    block_index: path.block_index,
                    byte_offset: g - start,
                    column: path.column,
                });
            }
        }
        let (path, start, end) = &self.spans[self.spans.len() - 1];
        Some(Cursor {
            block_index: path.block_index,
            byte_offset: end.saturating_sub(*start),
            column: path.column,
        })
    }

    /// Cursor for a character position; block separators resolve to
    /// the next block's start.
    pub(crate) fn g_to_char(&self, g: usize) -> Option<Cursor> {
        self.g_to_cursor(g, true)
    }

    pub(crate) fn next_char(&self, g: usize) -> usize {
        if g >= self.text.len() {
            return self.text.len();
        }
        next_char_boundary(&self.text, g)
    }

    pub(crate) fn prev_char(&self, g: usize) -> usize {
        if g == 0 {
            return 0;
        }
        prev_char_boundary(&self.text, g)
    }

    pub(crate) fn class_at(&self, g: usize, big: bool) -> u8 {
        let Some(ch) = self.text.get(g..).and_then(|s| s.chars().next()) else {
            return 0;
        };
        if ch.is_whitespace() {
            0
        } else if big || is_word_char(ch) {
            1
        } else {
            2
        }
    }
}

fn is_separator_g(gt: &GlobalDoc, g: usize) -> bool {
    gt.text.as_bytes().get(g) == Some(&b'\n')
}

/// Normal-mode cursor elision: the caret rests on a character (or at
/// offset 0 in an empty block), never past the last grapheme.
pub(crate) fn clamp_normal_cursor(doc: &Document, cursor: Cursor) -> Cursor {
    let mut c = cursor;
    let Some(block) = doc.block_at_cursor_path(&c) else {
        return Cursor::new(0, 0);
    };
    let text = block.plain_text();
    if text.is_empty() {
        c.byte_offset = 0;
        return c;
    }
    let off = grapheme_floor(&text, c.byte_offset.min(text.len()));
    c.byte_offset = if off >= text.len() {
        let prev = prev_char_boundary(&text, text.len());
        grapheme_floor(&text, prev)
    } else {
        off
    };
    c
}

fn cursor_after_char(doc: &Document, cursor: Cursor) -> Cursor {
    let Some(block) = doc.block_at_cursor_path(&cursor) else {
        return cursor;
    };
    let text = block.plain_text();
    let mut c = cursor;
    c.byte_offset = grapheme_floor(&text, c.byte_offset.min(text.len()));
    if c.byte_offset >= text.len() {
        return c;
    }
    let next = next_char_boundary(&text, c.byte_offset);
    c.byte_offset = next;
    c
}

fn cursor_before_char(doc: &Document, cursor: Cursor) -> Cursor {
    let Some(block) = doc.block_at_cursor_path(&cursor) else {
        return cursor;
    };
    let text = block.plain_text();
    let mut c = cursor;
    let off = grapheme_floor(&text, c.byte_offset.min(text.len()));
    c.byte_offset = if off > 0 {
        prev_char_boundary(&text, off)
    } else {
        0
    };
    c
}

fn flat_pos(doc: &Document, path: &Cursor) -> Option<usize> {
    doc.flat_paths()
        .iter()
        .position(|p| p.block_index == path.block_index && p.column == path.column)
}

fn first_nonblank_offset(doc: &Document, path: &Cursor) -> usize {
    let Some(block) = doc.block_at_cursor_path(path) else {
        return 0;
    };
    let text = block.plain_text();
    for (idx, ch) in text.char_indices() {
        if !matches!(ch, ' ' | '\t') {
            return idx;
        }
    }
    text.len()
}

fn last_line_first_nonblank_offset(doc: &Document, path: &Cursor) -> usize {
    let Some(block) = doc.block_at_cursor_path(path) else {
        return 0;
    };
    let text = block.plain_text();
    let line_start = text.rfind('\n').map_or(0, |idx| idx + 1);
    text[line_start..]
        .char_indices()
        .find_map(|(idx, ch)| (!matches!(ch, ' ' | '\t')).then_some(line_start + idx))
        .unwrap_or(text.len())
}

fn last_char_offset(doc: &Document, path: &Cursor) -> usize {
    let Some(block) = doc.block_at_cursor_path(path) else {
        return 0;
    };
    let text = block.plain_text();
    if text.is_empty() {
        0
    } else {
        grapheme_floor(&text, prev_char_boundary(&text, text.len()))
    }
}

fn block_range_paths(doc: &Document, from: Cursor, to: Cursor) -> Vec<Cursor> {
    let paths = doc.flat_paths();
    let Some(a) = paths
        .iter()
        .position(|p| p.block_index == from.block_index && p.column == from.column)
    else {
        return Vec::new();
    };
    let Some(b) = paths
        .iter()
        .position(|p| p.block_index == to.block_index && p.column == to.column)
    else {
        return Vec::new();
    };
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    paths[lo..=hi].to_vec()
}

fn count_line_range(doc: &Document, from: Cursor, count: usize, forward: bool) -> Vec<Cursor> {
    let paths = doc.flat_paths();
    let Some(pos) = paths
        .iter()
        .position(|p| p.block_index == from.block_index && p.column == from.column)
    else {
        return Vec::new();
    };
    let n = count.max(1);
    if forward {
        paths[pos..(pos + n).min(paths.len())].to_vec()
    } else {
        let lo = pos.saturating_sub(n - 1);
        paths[lo..=pos].to_vec()
    }
}

fn move_vertical_fallback(doc: &Document, from: Cursor, delta: i32, count: usize) -> Cursor {
    let paths = doc.flat_paths();
    let Some(pos) = paths
        .iter()
        .position(|p| p.block_index == from.block_index && p.column == from.column)
    else {
        return from;
    };
    let delta = delta * count as i32;
    let target = (pos as i32 + delta).clamp(0, paths.len().saturating_sub(1) as i32) as usize;
    let mut c = paths[target];
    let block_off = doc
        .block_at_cursor_path(&from)
        .map(|b| b.byte_len())
        .unwrap_or(0);
    let target_block = doc.block_at_cursor_path(&c);
    let max = target_block.map(|b| b.byte_len()).unwrap_or(0);
    let text = target_block.map(|b| b.plain_text()).unwrap_or_default();
    c.byte_offset = if text.is_empty() {
        0
    } else {
        grapheme_floor(&text, block_off.min(max))
    };
    c
}

fn move_vertical(
    doc: &Document,
    renderer: Option<&Renderer>,
    from: Cursor,
    delta: i32,
    count: usize,
    desired: Option<f32>,
) -> (Cursor, Option<f32>) {
    if let Some(renderer) = renderer
        && let Some((new_cursor, used_x)) =
            renderer.visual_move_cursor(from, delta * count as i32, desired)
    {
        return (clamp_normal_cursor(doc, new_cursor), Some(used_x));
    }
    (
        clamp_normal_cursor(doc, move_vertical_fallback(doc, from, delta, count)),
        None,
    )
}

fn word_forward_g(gt: &GlobalDoc, mut g: usize, count: usize, big: bool) -> usize {
    let len = gt.text.len();
    for _ in 0..count.max(1) {
        if g >= len {
            return len;
        }
        let cls = gt.class_at(g, big);
        if cls != 0 {
            while g < len && !is_separator_g(gt, g) && gt.class_at(g, big) == cls {
                g = gt.next_char(g);
            }
        }
        while g < len && gt.class_at(g, big) == 0 {
            g = gt.next_char(g);
        }
    }
    g
}

fn word_backward_g(gt: &GlobalDoc, mut g: usize, count: usize, big: bool) -> usize {
    for _ in 0..count.max(1) {
        if g == 0 {
            return 0;
        }
        g = gt.prev_char(g);
        while g > 0 && gt.class_at(g, big) == 0 {
            g = gt.prev_char(g);
        }
        let cls = gt.class_at(g, big);
        if cls != 0 {
            while g > 0 {
                let prev = gt.prev_char(g);
                if gt.class_at(prev, big) != cls {
                    break;
                }
                g = prev;
            }
        }
    }
    g
}

fn word_end_g(gt: &GlobalDoc, mut g: usize, count: usize, big: bool) -> usize {
    let len = gt.text.len();
    for _ in 0..count.max(1) {
        if g >= len {
            return len.saturating_sub(0);
        }
        let mut next = gt.next_char(g);
        while next < len && gt.class_at(next, big) == 0 {
            next = gt.next_char(next);
        }
        g = next;
        if g >= len {
            return len;
        }
        let cls = gt.class_at(g, big);
        while g < len {
            let n = gt.next_char(g);
            if n >= len || gt.class_at(n, big) != cls {
                break;
            }
            g = n;
        }
    }
    g
}

fn find_char_in_block(
    doc: &Document,
    from: Cursor,
    ch: char,
    forward: bool,
    till: bool,
    count: usize,
) -> Cursor {
    let Some(block) = doc.block_at_cursor_path(&from) else {
        return from;
    };
    let text = block.plain_text();
    let mut c = from;
    let start = grapheme_floor(&text, from.byte_offset.min(text.len()));
    if forward {
        let mut cur = start;
        for _ in 0..count.max(1) {
            let mut found = None;
            let mut p = cur;
            while p < text.len() {
                let n = next_char_boundary(&text, p);
                if text[p..].chars().next() == Some(ch) {
                    found = Some(p);
                    break;
                }
                p = n;
            }
            let Some(f) = found else {
                return from;
            };
            if till {
                cur = f;
                if count == 1 {
                    c.byte_offset = prev_char_boundary(&text, f);
                    return c;
                }
            } else {
                cur = f;
                if count == 1 {
                    c.byte_offset = f;
                    return c;
                }
                if cur < text.len() {
                    cur = next_char_boundary(&text, cur);
                }
            }
        }
        c.byte_offset = if till {
            prev_char_boundary(&text, cur)
        } else {
            cur
        };
        c
    } else {
        let mut cur = start;
        for idx in 0..count.max(1) {
            let mut found = None;
            let mut p = cur;
            while p > 0 {
                let prev = prev_char_boundary(&text, p);
                if text[prev..].chars().next() == Some(ch) {
                    found = Some(prev);
                    break;
                }
                p = prev;
            }
            let Some(f) = found else {
                return from;
            };
            cur = f;
            if till && idx + 1 == count.max(1) {
                let next = next_char_boundary(&text, f);
                c.byte_offset = if next >= start { start } else { next };
                return c;
            }
            if idx + 1 < count.max(1) {
                if cur > 0 {
                    cur = prev_char_boundary(&text, cur);
                }
            }
        }
        c.byte_offset = if till {
            next_char_boundary(&text, cur).min(start)
        } else {
            cur
        };
        c
    }
}

/// Compute a motion target cursor from `from`, without mutating the
/// document.
pub(crate) fn vim_motion_target(
    doc: &Document,
    renderer: Option<&Renderer>,
    motion: VimMotion,
    count: usize,
    from: Cursor,
    desired: Option<f32>,
    last_find: Option<(char, bool, bool)>,
) -> (Cursor, Option<f32>) {
    let count = count.max(1);
    let gt = GlobalDoc::new(doc);
    let g = gt.cursor_to_g(&from);
    let (target, used_x) = match motion {
        VimMotion::Left => {
            let mut c = from;
            for _ in 0..count {
                c = cursor_before_char(doc, c);
            }
            (c, None)
        }
        VimMotion::Right => {
            let mut c = from;
            for _ in 0..count {
                let n = cursor_after_char(doc, c);
                if n == c {
                    break;
                }
                c = n;
            }
            (c, None)
        }
        VimMotion::Down => return move_vertical(doc, renderer, from, 1, count, desired),
        VimMotion::Up => return move_vertical(doc, renderer, from, -1, count, desired),
        VimMotion::WordForward => {
            let ng = word_forward_g(&gt, g, count, false);
            (gt.g_to_char(ng).unwrap_or(from), None)
        }
        VimMotion::BigWordForward => {
            let ng = word_forward_g(&gt, g, count, true);
            (gt.g_to_char(ng).unwrap_or(from), None)
        }
        VimMotion::WordBackward => {
            let ng = word_backward_g(&gt, g, count, false);
            (gt.g_to_char(ng).unwrap_or(from), None)
        }
        VimMotion::BigWordBackward => {
            let ng = word_backward_g(&gt, g, count, true);
            (gt.g_to_char(ng).unwrap_or(from), None)
        }
        VimMotion::WordEnd => {
            let ng = word_end_g(&gt, g, count, false);
            (gt.g_to_char(ng).unwrap_or(from), None)
        }
        VimMotion::BigWordEnd => {
            let ng = word_end_g(&gt, g, count, true);
            (gt.g_to_char(ng).unwrap_or(from), None)
        }
        VimMotion::LineStart => {
            let mut c = from;
            c.byte_offset = 0;
            (c, None)
        }
        VimMotion::FirstNonBlank => {
            let mut c = from;
            c.byte_offset = first_nonblank_offset(doc, &from);
            (c, None)
        }
        VimMotion::LineEnd => {
            let mut c = from;
            c.byte_offset = last_char_offset(doc, &from);
            (c, None)
        }
        VimMotion::DocStart => {
            let paths = doc.flat_paths();
            let idx = if count > 1 {
                (count - 1).min(paths.len().saturating_sub(1))
            } else {
                0
            };
            let mut c = paths.get(idx).copied().unwrap_or(from);
            c.byte_offset = first_nonblank_offset(doc, &c);
            (c, None)
        }
        VimMotion::DocEnd => {
            let paths = doc.flat_paths();
            let idx = if count > 1 {
                (count - 1).min(paths.len().saturating_sub(1))
            } else {
                paths.len().saturating_sub(1)
            };
            let mut c = paths.get(idx).copied().unwrap_or(from);
            if count == 1
                && let Some(visual_start) = renderer.and_then(|r| r.last_visual_line_start(c))
            {
                c = visual_start;
            } else {
                c.byte_offset = if count > 1 {
                    first_nonblank_offset(doc, &c)
                } else {
                    last_line_first_nonblank_offset(doc, &c)
                };
            }
            (c, None)
        }
        VimMotion::FindChar { ch, forward, till } => (
            find_char_in_block(doc, from, ch, forward, till, count),
            None,
        ),
        VimMotion::RepeatFind { reverse } => {
            if let Some((ch, forward, till)) = last_find {
                (
                    find_char_in_block(
                        doc,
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
        VimMotion::NextLine | VimMotion::PrevLine => {
            let forward = matches!(motion, VimMotion::NextLine);
            let mut c = count_line_range(doc, from, count, forward)
                .into_iter()
                .rev()
                .find(|p| !doc.is_block_hidden_path(p))
                .unwrap_or(from);
            c.byte_offset = first_nonblank_offset(doc, &c);
            (c, None)
        }
        VimMotion::PageDown => {
            let lines = renderer.map_or(10, |r| r.page_lines()).max(1) as usize;
            move_vertical(doc, renderer, from, 1, lines * count, desired)
        }
        VimMotion::PageUp => {
            let lines = renderer.map_or(10, |r| r.page_lines()).max(1) as usize;
            move_vertical(doc, renderer, from, -1, lines * count, desired)
        }
    };
    (target, used_x)
}

/// Block range for a linewise motion target.
fn linewise_target_blocks(
    doc: &Document,
    from: Cursor,
    motion: VimMotion,
    count: usize,
) -> Vec<Cursor> {
    let gt = GlobalDoc::new(doc);
    let target = match motion {
        VimMotion::DocStart => {
            let paths = doc.flat_paths();
            paths.first().copied().unwrap_or(from)
        }
        VimMotion::DocEnd => {
            let paths = doc.flat_paths();
            paths.last().copied().unwrap_or(from)
        }
        VimMotion::NextLine => {
            let paths = doc.flat_paths();
            let pos = flat_pos(doc, &from).unwrap_or(0);
            paths
                .get((pos + count).min(paths.len().saturating_sub(1)))
                .copied()
                .unwrap_or(from)
        }
        VimMotion::PrevLine => {
            let paths = doc.flat_paths();
            let pos = flat_pos(doc, &from).unwrap_or(0);
            paths
                .get(pos.saturating_sub(count))
                .copied()
                .unwrap_or(from)
        }
        _ => {
            let _ = gt;
            vim_motion_target(doc, None, motion, count, from, None, None).0
        }
    };
    block_range_paths(doc, from, target)
}

fn word_text_object(gt: &GlobalDoc, g: usize, around: bool, big: bool) -> (usize, usize) {
    if gt.text.is_empty() {
        return (0, 0);
    }
    let len = gt.text.len();
    let g = g.min(len.saturating_sub(1));
    let cls = gt.class_at(g, big);
    let mut start = g;
    let mut end = g;
    let is_boundary = |p: usize| is_separator_g(gt, p);
    if cls == 0 && !is_boundary(g) {
        while start > 0 && gt.class_at(start, big) == 0 && !is_boundary(start) {
            start = gt.prev_char(start);
        }
        if gt.class_at(start, big) != 0 {
            start = gt.next_char(start);
        }
        while end < len && gt.class_at(end, big) == 0 {
            end = gt.next_char(end);
        }
    } else {
        while start > 0 {
            let p = gt.prev_char(start);
            if gt.class_at(p, big) != cls || is_separator_g(gt, p) {
                break;
            }
            start = p;
        }
        if start < len {
            while end < len && gt.class_at(end, big) == cls && !is_separator_g(gt, end) {
                end = gt.next_char(end);
            }
        } else {
            end = start;
        }
    }
    if around {
        if cls == 0 {
            // Include the following word.
            let mut e = end;
            while e < len && gt.class_at(e, big) == 0 {
                e = gt.next_char(e);
            }
            while e < len && gt.class_at(e, big) != 0 {
                e = gt.next_char(e);
            }
            end = e;
        } else {
            while end < len && gt.class_at(end, big) == 0 {
                end = gt.next_char(end);
            }
        }
    }
    (start, end.min(len))
}

fn paragraph_text_object(
    gt: &GlobalDoc,
    spans: &[(Cursor, usize, usize)],
    g: usize,
    around: bool,
) -> (usize, usize) {
    if spans.is_empty() {
        return (0, 0);
    }
    let mut idx = 0;
    for (i, (_, start, end)) in spans.iter().enumerate() {
        if g >= *start && g <= *end {
            idx = i;
            break;
        }
    }
    let text = &gt.text;
    let is_empty_block = |i: usize| {
        let (_, start, end) = spans[i];
        text[start..end].trim().is_empty()
    };
    if is_empty_block(idx) {
        let (_, start, end) = spans[idx];
        let blank_end = if idx + 1 < spans.len() {
            spans[idx + 1].1.saturating_sub(1)
        } else {
            end
        };
        return (start, blank_end);
    }
    let mut lo = idx;
    while lo > 0 && !is_empty_block(lo - 1) {
        lo -= 1;
    }
    let mut hi = idx;
    while hi + 1 < spans.len() && !is_empty_block(hi + 1) {
        hi += 1;
    }
    let start = spans[lo].1;
    let mut end = spans[hi].2;
    if around && hi + 1 < spans.len() && is_empty_block(hi + 1) {
        end = spans[hi + 1].2;
    }
    (start, end)
}

/// Select an exclusive document text range (global offsets).
pub(crate) fn select_global_range(
    doc: &mut Document,
    gt: &GlobalDoc,
    start_g: usize,
    end_g: usize,
) {
    let (Some(start), Some(end)) = (gt.g_to_char(start_g), gt.g_to_cursor(end_g, false)) else {
        return;
    };
    doc.clear_selection();
    doc.clear_block_selection();
    doc.place_cursor(start, false);
    if end != start {
        doc.place_cursor(end, true);
    }
}

/// Translate a global range to a document selection and inspect the
/// text without modifying it.
fn global_range_text(gt: &GlobalDoc, start_g: usize, end_g: usize) -> String {
    let (lo, hi) = if start_g <= end_g {
        (start_g, end_g)
    } else {
        (end_g, start_g)
    };
    let lo = lo.min(gt.text.len());
    let hi = hi.min(gt.text.len());
    let mut s = String::new();
    let mut pos = lo;
    while pos < hi {
        let n = gt.next_char(pos).min(hi);
        s.push_str(&gt.text[pos..n]);
        pos = n;
    }
    s
}

fn global_after_char(gt: &GlobalDoc, g: usize) -> usize {
    if g >= gt.text.len() {
        return gt.text.len();
    }
    gt.next_char(g)
}

fn g_on_separator(gt: &GlobalDoc, g: usize) -> bool {
    gt.text.as_bytes().get(g) == Some(&b'\n')
}

/// Character position helper used by motion/operator ranges: keeps
/// char endpoints off separator bytes.
fn g_char_pos(gt: &GlobalDoc, mut g: usize) -> usize {
    if g >= gt.text.len() {
        return gt.text.len();
    }
    while g_on_separator(gt, g) {
        g = gt.next_char(g);
    }
    g
}

fn is_word_g(gt: &GlobalDoc, g: usize) -> bool {
    gt.text
        .get(g..)
        .and_then(|s| s.chars().next())
        .is_some_and(is_word_char)
}

/// Smart-case substring search in global text.
fn find_ci(text: &str, needle: &str, from: usize, forward: bool) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let hay = text.as_bytes();
    let pat = needle.as_bytes();
    let n = hay.len();
    let m = pat.len();
    if m > n {
        return None;
    }
    let eq = |a: u8, b: u8| -> bool {
        if a.is_ascii() && b.is_ascii() {
            a.eq_ignore_ascii_case(&b)
        } else {
            a == b
        }
    };
    if forward {
        let start = from.min(n);
        for i in start..=n.saturating_sub(m) {
            if !text.is_char_boundary(i) {
                continue;
            }
            if (0..m).all(|j| eq(hay[i + j], pat[j])) {
                return Some(i);
            }
        }
    } else {
        let end = from.min(n.saturating_sub(m));
        for i in (0..=end).rev() {
            if !text.is_char_boundary(i) || i + m > n {
                continue;
            }
            if (0..m).all(|j| eq(hay[i + j], pat[j])) {
                return Some(i);
            }
        }
    }
    None
}

fn vim_search(doc: &mut Document, query: &str, direction: SearchDirection, count: usize) -> bool {
    if query.is_empty() {
        return false;
    }
    let gt = GlobalDoc::new(doc);
    let g = gt.cursor_to_g(&doc.cursor());
    let forward = matches!(direction, SearchDirection::Forward);
    let mut pos = g;
    let mut found = None;
    for _ in 0..count.max(1) {
        let hit = if forward {
            let from = gt.next_char(g_char_pos(&gt, pos)).min(gt.text.len());
            find_ci(&gt.text, query, from, true).or_else(|| find_ci(&gt.text, query, 0, true))
        } else {
            let from = if pos > 0 { gt.prev_char(pos) } else { 0 };
            find_ci(&gt.text, query, from, false)
                .or_else(|| find_ci(&gt.text, query, gt.text.len(), false))
        };
        match hit {
            Some(h) => {
                found = Some(h);
                pos = h;
            }
            None => return false,
        }
    }
    let Some(h) = found else {
        return false;
    };
    if let Some(c) = gt.g_to_char(h) {
        let c = clamp_normal_cursor(doc, c);
        doc.clear_selection();
        doc.clear_block_selection();
        doc.place_cursor(c, false);
        true
    } else {
        false
    }
}

impl App {
    /// Feed one raw key through the document Vim engine (caller has
    /// already checked modal precedence). Returns true when the key
    /// was consumed by the editor Vim engine.
    pub(crate) fn editor_vim_key(&mut self, logical_key: Key) -> bool {
        let Some(input) = vim_input_from_key(&logical_key, self.modifiers) else {
            return false;
        };
        self.feed_document_vim(input);
        true
    }

    pub(crate) fn feed_document_vim(&mut self, input: VimInput) {
        let out = self.doc_vim.feed(input);
        self.execute_vim_output(out);
    }

    fn execute_vim_output(&mut self, out: VimOutput) {
        let VimOutput { commands, replay } = out;
        self.execute_vim_commands(commands);
        if let Some(replay) = replay {
            let mut replay_out = VimOutput::default();
            self.doc_vim.feed_replay(&replay, &mut replay_out);
            self.execute_vim_commands(replay_out.commands);
        }
    }

    pub(crate) fn execute_vim_commands(&mut self, commands: Vec<VimCommand>) {
        for cmd in commands {
            self.execute_vim_command(cmd);
        }
    }

    fn execute_vim_command(&mut self, cmd: VimCommand) {
        match cmd {
            VimCommand::Move {
                motion,
                count,
                extend,
            } => self.vim_move(motion, count, extend),
            VimCommand::Operator {
                operator,
                target,
                count,
                register,
                linewise,
            } => self.vim_operator(operator, target, count, register, linewise),
            VimCommand::DeleteChars {
                count,
                backward,
                register,
            } => self.vim_delete_chars(count, backward, register),
            VimCommand::ReplaceChar { ch, count } => self.vim_replace_char(ch, count),
            VimCommand::EnterInsert(position) => self.vim_enter_insert(position),
            VimCommand::EnterReplaceMode => {
                self.caret_after = false;
            }
            VimCommand::InsertText(text) => {
                for ch in text.chars() {
                    self.doc.insert_char(ch);
                    self.after_text_insert();
                }
                self.caret_after = true;
                self.desired_column = None;
            }
            VimCommand::InsertNewline => {
                self.doc.press_enter();
                self.after_text_insert();
                self.caret_after = true;
            }
            VimCommand::InsertTab => {
                self.doc.insert_tab();
                self.caret_after = true;
            }
            VimCommand::InsertOutdent => {
                self.doc.outdent();
                self.caret_after = true;
            }
            VimCommand::InsertBackspace => {
                if self.doc.has_block_selection() {
                    self.doc.delete_selected_blocks();
                } else {
                    self.doc.backspace();
                }
                self.after_text_insert();
                self.caret_after = true;
            }
            VimCommand::InsertDelete => {
                if self.doc.has_block_selection() {
                    self.doc.delete_selected_blocks();
                } else {
                    self.doc.delete_forward();
                }
                self.after_text_insert();
            }
            VimCommand::InsertDeleteWord => {
                if self.doc.has_block_selection() {
                    self.doc.delete_selected_blocks();
                } else {
                    self.doc.delete_word_left();
                }
                self.after_text_insert();
            }
            VimCommand::InsertMove(mv) => self.vim_insert_move(mv),
            VimCommand::LeaveInsert => self.vim_leave_insert(),
            VimCommand::ReplaceText(ch) => self.vim_replace_text(ch),
            VimCommand::Paste {
                before,
                count,
                register,
                replace_selection,
            } => self.vim_paste(before, count, register, replace_selection),
            VimCommand::Undo => {
                if self.doc.has_block_selection() {
                    self.doc.clear_block_selection();
                }
                self.doc.undo();
                self.vim_after_document_change();
            }
            VimCommand::Redo => {
                if self.doc.has_block_selection() {
                    self.doc.clear_block_selection();
                }
                self.doc.redo();
                self.vim_after_document_change();
            }
            VimCommand::Join { count, with_space } => self.vim_join(count, with_space),
            VimCommand::ToggleCase { count } => self.vim_toggle_case(count),
            VimCommand::EnterVisual { linewise } => self.vim_enter_visual(linewise),
            VimCommand::ExitVisual => {
                self.vim_visual = None;
                self.doc.clear_selection();
                self.doc.clear_block_selection();
                let c = clamp_normal_cursor(&self.doc, self.doc.cursor());
                self.doc.place_cursor(c, false);
            }
            VimCommand::SwapVisualEnds => self.vim_swap_visual_ends(),
            VimCommand::VisualTextObject {
                around,
                kind,
                count,
                linewise,
            } => self.vim_visual_text_object(around, kind, count, linewise),
            VimCommand::Search {
                query,
                direction,
                count,
            } => {
                vim_search(&mut self.doc, &query, direction, count);
                self.desired_column = None;
            }
            VimCommand::SearchRepeat { reverse, count } => {
                if let Some((query, direction)) = self.doc_vim.last_search().cloned() {
                    let dir = if reverse {
                        match direction {
                            SearchDirection::Forward => SearchDirection::Backward,
                            SearchDirection::Backward => SearchDirection::Forward,
                        }
                    } else {
                        direction
                    };
                    vim_search(&mut self.doc, &query, dir, count);
                    self.desired_column = None;
                }
            }
            VimCommand::SearchWord { forward, count } => self.vim_search_word(forward, count),
            VimCommand::Ex(cmd) => self.vim_ex_command(&cmd),
            VimCommand::Scroll(kind) => self.vim_scroll(kind),
            VimCommand::Beep => {}
        }
    }

    fn vim_after_document_change(&mut self) {
        self.desired_column = None;
        let c = clamp_normal_cursor(&self.doc, self.doc.cursor());
        self.doc.place_cursor(c, false);
        self.after_text_insert();
    }

    fn vim_enter_visual(&mut self, linewise: bool) {
        let c = clamp_normal_cursor(&self.doc, self.doc.cursor());
        self.doc.place_cursor(c, false);
        self.vim_visual = Some(VimVisualState {
            anchor: c,
            active: c,
            linewise,
        });
        self.sync_visual_selection();
    }

    fn sync_visual_selection(&mut self) {
        let Some(vis) = self.vim_visual else {
            return;
        };
        if vis.linewise {
            let paths = block_range_paths(&self.doc, vis.anchor, vis.active);
            self.doc.clear_selection();
            // Keep caret on the active line for display.
            self.doc.place_cursor(vis.active, false);
            self.doc.set_selected_blocks(&paths);
        } else {
            let gt = GlobalDoc::new(&self.doc);
            let ag = gt.cursor_to_g(&vis.anchor);
            let bg = gt.cursor_to_g(&vis.active);
            let (lo_c, hi_c, lo_g, hi_g) = if ag <= bg {
                (vis.anchor, vis.active, ag, bg)
            } else {
                (vis.active, vis.anchor, bg, ag)
            };
            let start = g_char_pos(&gt, lo_g);
            let end = global_after_char(&gt, g_char_pos(&gt, hi_g));
            let _ = lo_c;
            let _ = hi_c;
            self.doc.clear_block_selection();
            self.doc.clear_selection();
            self.doc
                .place_cursor(gt.g_to_char(start).unwrap_or(vis.anchor), false);
            if let Some(end_c) = gt.g_to_cursor(end, false) {
                self.doc.place_cursor(end_c, true);
            }
        }
    }

    fn vim_swap_visual_ends(&mut self) {
        if let Some(vis) = &mut self.vim_visual {
            std::mem::swap(&mut vis.anchor, &mut vis.active);
            self.sync_visual_selection();
        }
    }

    fn vim_move(&mut self, motion: VimMotion, count: usize, extend: bool) {
        let engine_visual = self.doc_vim.mode().is_visual();
        if extend && let Some(vis) = self.vim_visual {
            let from = vis.active;
            let last_find = self.vim_last_find;
            if let VimMotion::FindChar { ch, forward, till } = motion {
                self.vim_last_find = Some((ch, forward, till));
            }
            let (target, used_x) = vim_motion_target(
                &self.doc,
                self.renderer.as_ref(),
                motion,
                count,
                from,
                self.desired_column,
                last_find,
            );
            self.desired_column = used_x;
            let target = if is_linewise_motion(motion) {
                // Linewise visual motion lands on target line; put
                // active at first nonblank if vertical jump.
                target
            } else {
                clamp_normal_cursor(&self.doc, target)
            };
            if let Some(vis) = &mut self.vim_visual {
                vis.active = target;
            }
            self.sync_visual_selection();
            return;
        }
        let from = self.doc.cursor();
        if let VimMotion::FindChar { ch, forward, till } = motion {
            self.vim_last_find = Some((ch, forward, till));
        }
        let last_find = self.vim_last_find;
        let (target, used_x) = vim_motion_target(
            &self.doc,
            self.renderer.as_ref(),
            motion,
            count,
            from,
            self.desired_column,
            last_find,
        );
        self.desired_column = if matches!(
            motion,
            VimMotion::Down | VimMotion::Up | VimMotion::PageDown | VimMotion::PageUp
        ) {
            used_x
        } else {
            None
        };
        self.doc.clear_selection();
        self.doc.clear_block_selection();
        let target = clamp_normal_cursor(&self.doc, target);
        self.doc.place_cursor(target, false);
        let _ = engine_visual;
    }

    fn vim_enter_insert(&mut self, position: InsertPosition) {
        self.vim_visual = None;
        self.doc.clear_selection();
        self.doc.clear_block_selection();
        let cursor = clamp_normal_cursor(&self.doc, self.doc.cursor());
        match position {
            InsertPosition::Before => {
                self.doc.place_cursor(cursor, false);
            }
            InsertPosition::After => {
                let next = cursor_after_char(&self.doc, cursor);
                let block_len = self
                    .doc
                    .block_at_cursor_path(&cursor)
                    .map(|b| b.byte_len())
                    .unwrap_or(0);
                let mut c = cursor;
                c.byte_offset = next.byte_offset.min(block_len);
                self.doc.place_cursor(c, false);
            }
            InsertPosition::LineStart => {
                let mut c = cursor;
                c.byte_offset = first_nonblank_offset(&self.doc, &cursor);
                self.doc.place_cursor(c, false);
            }
            InsertPosition::LineEnd => {
                let mut c = cursor;
                c.byte_offset = self
                    .doc
                    .block_at_cursor_path(&cursor)
                    .map(|b| b.byte_len())
                    .unwrap_or(0);
                self.doc.place_cursor(c, false);
            }
            InsertPosition::OpenBelow => {
                self.insert_blank_block_relative(&cursor, false);
            }
            InsertPosition::OpenAbove => {
                self.insert_blank_block_relative(&cursor, true);
            }
        }
        self.caret_after = true;
        self.desired_column = None;
    }

    fn insert_blank_block_relative(&mut self, cursor: &Cursor, above: bool) {
        let blank = vec![Block::new(BlockKind::Paragraph, "")];
        if above {
            let paths = self.doc.flat_paths();
            let pos = paths
                .iter()
                .position(|p| p.block_index == cursor.block_index && p.column == cursor.column)
                .unwrap_or(0);
            if pos > 0 && paths[pos - 1].column == cursor.column {
                let prev = paths[pos - 1];
                self.doc.insert_blocks_after(&prev, blank);
            } else {
                let path = *cursor;
                let old_len = self
                    .doc
                    .flat_paths()
                    .iter()
                    .filter(|p| p.column == path.column)
                    .count();
                self.doc.insert_blocks_after(&path, blank);
                let new_paths: Vec<Cursor> = self
                    .doc
                    .flat_paths()
                    .into_iter()
                    .filter(|p| p.column == path.column)
                    .collect();
                if new_paths.len() > old_len {
                    // The inserted block sits right after `path`.
                    let inserted: Vec<Cursor> = new_paths
                        .iter()
                        .filter(|p| {
                            p.block_index > path.block_index
                                && p.block_index <= path.block_index + (new_paths.len() - old_len)
                        })
                        .copied()
                        .collect();
                    if !inserted.is_empty() {
                        self.doc.set_selected_blocks(&inserted);
                        self.doc.move_selected_blocks_to(&inserted[0], &path);
                        // remap: now the inserted block is at the old index
                        let landed = self
                            .doc
                            .flat_paths()
                            .into_iter()
                            .find(|p| p.column == path.column && p.block_index == path.block_index)
                            .unwrap_or(path);
                        self.doc.clear_selection();
                        self.doc.clear_block_selection();
                        self.doc.place_cursor(
                            Cursor {
                                block_index: landed.block_index,
                                byte_offset: 0,
                                column: landed.column,
                            },
                            false,
                        );
                        return;
                    }
                }
            }
            self.doc.place_cursor(
                Cursor {
                    block_index: cursor.block_index,
                    byte_offset: 0,
                    column: cursor.column,
                },
                false,
            );
        } else {
            self.doc.insert_blocks_after(cursor, blank);
        }
    }

    fn vim_leave_insert(&mut self) {
        // Vim Esc moves the caret back onto the previous character
        // when there is one; an empty block stays at 0.
        let c = self.doc.cursor();
        let next = cursor_before_char(&self.doc, c);
        let target = clamp_normal_cursor(&self.doc, next);
        self.doc.clear_selection();
        self.doc.clear_block_selection();
        self.doc.place_cursor(target, false);
        self.desired_column = None;
        self.caret_after = false;
        self.after_text_insert();
    }

    fn vim_insert_move(&mut self, mv: InsertMove) {
        match mv {
            InsertMove::Left => self.doc.move_left(false),
            InsertMove::Right => self.doc.move_right(false),
            InsertMove::Up => self.apply_visual_move(-1, false),
            InsertMove::Down => self.apply_visual_move(1, false),
            InsertMove::Home => self.apply_visual_boundary(false, false),
            InsertMove::End => self.apply_visual_boundary(true, false),
        }
        self.caret_after = !matches!(mv, InsertMove::Left | InsertMove::Up | InsertMove::Home);
    }

    fn vim_replace_text(&mut self, ch: char) {
        // Replace the character under the caret and advance.
        let c = self.doc.cursor();
        let Some(block) = self.doc.block_at_cursor_path(&c) else {
            return;
        };
        let text = block.plain_text();
        let off = grapheme_floor(&text, c.byte_offset.min(text.len()));
        if off < text.len() {
            let end = next_char_boundary(&text, off);
            let start_c = Cursor {
                byte_offset: off,
                ..c
            };
            let end_c = Cursor {
                byte_offset: end,
                ..c
            };
            self.doc.clear_selection();
            self.doc.place_cursor(start_c, false);
            self.doc.place_cursor(end_c, true);
            self.doc.insert_str(&ch.to_string());
            // Leave the caret after the replacement so subsequent
            // Replace-mode input advances along the line.
        } else {
            self.doc.place_cursor(c, false);
            self.doc.insert_char(ch);
        }
        self.caret_after = true;
        self.desired_column = None;
        self.after_text_insert();
    }

    fn vim_replace_char(&mut self, ch: char, count: usize) {
        let from = clamp_normal_cursor(&self.doc, self.doc.cursor());
        let gt = GlobalDoc::new(&self.doc);
        let g = gt.cursor_to_g(&from);
        let mut end_g = g;
        let mut available = 0usize;
        // Stay within the current block.
        let block_end = gt
            .spans
            .iter()
            .find(|(p, _, _)| p.block_index == from.block_index && p.column == from.column)
            .map(|(_, _, e)| *e)
            .unwrap_or(g);
        while available < count.max(1) && end_g < block_end {
            let n = global_after_char(&gt, end_g);
            if n <= end_g {
                break;
            }
            end_g = n;
            available += 1;
        }
        if available == 0 {
            return;
        }
        select_global_range(&mut self.doc, &gt, g, end_g);
        let replacement: String = std::iter::repeat_n(ch, available).collect();
        self.doc.insert_str(&replacement);
        let end_c = self.doc.cursor();
        let target = clamp_normal_cursor(&self.doc, cursor_before_char(&self.doc, end_c));
        self.doc.place_cursor(target, false);
        self.desired_column = None;
        self.after_text_insert();
    }

    fn vim_delete_chars(&mut self, count: usize, backward: bool, register: Option<char>) {
        let from = clamp_normal_cursor(&self.doc, self.doc.cursor());
        let gt = GlobalDoc::new(&self.doc);
        let g = gt.cursor_to_g(&from);
        let block_end = gt
            .spans
            .iter()
            .find(|(p, _, _)| p.block_index == from.block_index && p.column == from.column)
            .map(|(_, _, e)| *e)
            .unwrap_or(g);
        let mut start_g = g;
        let mut end_g = g;
        if backward {
            for _ in 0..count.max(1) {
                if start_g == 0 {
                    break;
                }
                start_g = gt.prev_char(start_g);
            }
        } else {
            for _ in 0..count.max(1) {
                if end_g >= block_end {
                    break;
                }
                end_g = global_after_char(&gt, end_g);
            }
            if end_g > block_end {
                end_g = block_end;
            }
        }
        if start_g == end_g {
            return;
        }
        let text = global_range_text(&gt, start_g, end_g);
        self.doc_vim.store_register(register, text, false);
        select_global_range(&mut self.doc, &gt, start_g, end_g);
        self.doc.delete_selection();
        self.doc.clear_selection();
        let target = clamp_normal_cursor(&self.doc, self.doc.cursor());
        self.doc.place_cursor(target, false);
        self.desired_column = None;
        self.after_text_insert();
    }

    fn vim_toggle_case(&mut self, count: usize) {
        let from = clamp_normal_cursor(&self.doc, self.doc.cursor());
        let gt = GlobalDoc::new(&self.doc);
        let start_g = gt.cursor_to_g(&from);
        let block_end = gt
            .spans
            .iter()
            .find(|(p, _, _)| p.block_index == from.block_index && p.column == from.column)
            .map(|(_, _, e)| *e)
            .unwrap_or(start_g);
        let mut end_g = start_g;
        for _ in 0..count.max(1) {
            if end_g >= block_end {
                break;
            }
            end_g = gt.next_char(end_g);
        }
        if end_g <= start_g {
            return;
        }
        let toggled: String = gt.text[start_g..end_g]
            .chars()
            .flat_map(|c| {
                if c.is_uppercase() {
                    c.to_lowercase().collect::<Vec<_>>()
                } else {
                    c.to_uppercase().collect::<Vec<_>>()
                }
            })
            .collect();
        select_global_range(&mut self.doc, &gt, start_g, end_g);
        self.doc.insert_str(&toggled);
        self.desired_column = None;
        self.after_text_insert();
    }

    fn vim_join(&mut self, count: usize, with_space: bool) {
        let lines = if count <= 1 { 2 } else { count };
        let start = clamp_normal_cursor(&self.doc, self.doc.cursor());
        for _ in 0..lines.saturating_sub(1) {
            let paths = self.doc.flat_paths();
            let Some(pos) = paths
                .iter()
                .position(|p| p.block_index == start.block_index && p.column == start.column)
            else {
                break;
            };
            let Some(next) = paths.get(pos + 1).copied() else {
                break;
            };
            let same_list = next.column == start.column;
            let end_cur = self
                .doc
                .block_at_cursor_path(&start)
                .map(|b| b.byte_len())
                .unwrap_or(0);
            let mut c = start;
            c.byte_offset = end_cur;
            self.doc.place_cursor(c, false);
            if with_space {
                let cur_text = self
                    .doc
                    .block_at_cursor_path(&start)
                    .map(|b| b.plain_text())
                    .unwrap_or_default();
                let next_text = self
                    .doc
                    .block_at_cursor_path(&next)
                    .map(|b| b.plain_text())
                    .unwrap_or_default();
                let need_space = !cur_text.is_empty()
                    && !cur_text.ends_with(char::is_whitespace)
                    && !next_text.starts_with(char::is_whitespace)
                    && !next_text.is_empty();
                if need_space {
                    self.doc.insert_char(' ');
                }
            }
            if same_list {
                // Merge next into current via selection delete.
                self.doc.clear_selection();
                let after_ins = self.doc.cursor();
                let mut nb = next;
                // Delete leading whitespace from the next block.
                if let Some(block) = self.doc.block_at_cursor_path(&next) {
                    let t = block.plain_text();
                    let trimmed = t.len() - t.trim_start_matches([' ', '\t']).len();
                    nb.byte_offset = trimmed;
                }
                self.doc.place_cursor(after_ins, false);
                self.doc.place_cursor(nb, true);
                self.doc.delete_selection();
            } else {
                break;
            }
        }
        let c = clamp_normal_cursor(&self.doc, self.doc.cursor());
        self.doc.place_cursor(c, false);
        self.desired_column = None;
        self.after_text_insert();
    }

    fn vim_scroll(&mut self, kind: ScrollKind) {
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        let Some((_cx, cy, ch)) = renderer.caret_screen_pos(self.doc.cursor()) else {
            return;
        };
        let view_h = renderer.logical_height() - renderer::TOOLBAR_H - renderer::STATUS_H;
        let current = renderer.scroll_offset();
        let target = match kind {
            ScrollKind::Center => current + cy - view_h / 2.0 + ch / 2.0,
            ScrollKind::Top => current + cy - 8.0,
            ScrollKind::Bottom => current + cy + ch - view_h + 8.0,
        };
        let target = target.clamp(0.0, renderer.max_scroll());
        renderer.set_scroll(target);
        self.scroll_spring = None;
    }

    fn vim_search_word(&mut self, forward: bool, count: usize) {
        let gt = GlobalDoc::new(&self.doc);
        let g = gt.cursor_to_g(&self.doc.cursor());
        let mut start = g.min(gt.text.len().saturating_sub(1));
        // Move to a word character if currently on punctuation/space.
        if !is_word_g(&gt, start) {
            let mut p = start;
            while p < gt.text.len() && !is_word_g(&gt, p) {
                p = gt.next_char(p);
            }
            if p < gt.text.len() {
                start = p;
            }
        }
        if !is_word_g(&gt, start) {
            return;
        }
        let mut end = start;
        while end < gt.text.len() && is_word_g(&gt, end) {
            end = gt.next_char(end);
        }
        let word = gt.text[start..end].to_string();
        let dir = if forward {
            SearchDirection::Forward
        } else {
            SearchDirection::Backward
        };
        self.doc_vim.set_last_search(word.clone(), dir);
        vim_search(&mut self.doc, &word, dir, count);
        self.desired_column = None;
    }

    fn vim_ex_command(&mut self, cmd: &str) {
        let cmd = cmd.trim();
        if cmd.is_empty() {
            return;
        }
        let (name, rest) = match cmd.find(char::is_whitespace) {
            Some(i) => (&cmd[..i], cmd[i..].trim()),
            None => (cmd, ""),
        };
        match name {
            "w" | "write" => {
                self.sync_storage(true);
            }
            "wa" | "wall" | "writeall" => {
                let _ = self.save_all_open_panes();
            }
            "qa" | "qall" | "quitall" => {
                if self.has_unsaved_page_changes() {
                    self.close_warning = true;
                    if let Some(window) = &self.window {
                        window.set_title(
                            "templnote — unsaved changes; use :writeall before quitting",
                        );
                    }
                } else {
                    self.quit_requested = true;
                }
            }
            "wq" | "x" | "xit" => {
                self.sync_storage(true);
                self.vim_close_pane_or_quit(false);
            }
            "q" | "quit" => {
                self.vim_close_pane_or_quit(false);
            }
            "q!" | "quit!" => {
                self.vim_close_pane_or_quit(true);
            }
            "e" | "edit" if !rest.is_empty() => {
                self.vim_open_path(rest);
            }
            "bn" | "bnext" => self.cycle_buffer(true),
            "bp" | "bprev" | "bprevious" => self.cycle_buffer(false),
            // Keep Vim's page navigation aliases; buffer navigation
            // is deliberately explicit so `:next` keeps its old meaning.
            "next" => self.cycle_page(true),
            "prev" => self.cycle_page(false),
            "bd" | "bdelete" => {
                if let Some(index) = self.current_buffer_index() {
                    self.close_buffer(index);
                }
            }
            "sp" | "split" => {
                self.vim_split_pane(false, if rest.is_empty() { None } else { Some(rest) })
            }
            "vs" | "vsp" | "vsplit" => {
                self.vim_split_pane(true, if rest.is_empty() { None } else { Some(rest) })
            }
            "only" => self.vim_only_pane(),
            "home" => self.enter_home(),
            "close" => self.vim_close_pane_or_quit(false),
            _ => {}
        }
    }

    pub(crate) fn vim_split_pane(&mut self, vertical: bool, path: Option<&str>) {
        self.pane_split(if vertical {
            app_panes::SplitOrientation::Vertical
        } else {
            app_panes::SplitOrientation::Horizontal
        });
        if let Some(path) = path {
            let _ = self.pane_open_path(path);
        }
    }

    pub(crate) fn vim_only_pane(&mut self) {
        self.pane_only_active();
    }

    pub(crate) fn vim_close_pane_or_quit(&mut self, force: bool) {
        if !self.pane_close_active() {
            if !force && self.has_unsaved_page_changes() {
                self.close_warning = true;
                if let Some(window) = &self.window {
                    window.set_title("templnote — unsaved changes; use :write before quitting");
                }
            } else {
                self.quit_requested = true;
            }
        }
    }

    fn vim_open_path(&mut self, path: &str) {
        let p = PathBuf::from(path);
        let p = if p.is_absolute() {
            p
        } else {
            self.library_dir
                .clone()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(p)
        };
        if p.exists() {
            self.open_storage_at(p);
        } else {
            eprintln!("No such file: {}", p.display());
        }
    }

    fn vim_visual_text_object(
        &mut self,
        around: bool,
        kind: VimTextObjectKind,
        count: usize,
        linewise: bool,
    ) {
        let Some(vis) = self.vim_visual else {
            return;
        };
        let (start_c, end_c, block_mode) =
            self.vim_text_object_range(vis.active, around, kind, count);
        if block_mode {
            if let Some(vis) = &mut self.vim_visual {
                vis.anchor = start_c;
                vis.active = end_c;
                vis.linewise = true;
            }
            self.sync_visual_selection();
        } else {
            if let Some(vis) = &mut self.vim_visual {
                vis.anchor = start_c;
                vis.active = end_c;
                vis.linewise = linewise && matches!(kind, VimTextObjectKind::Paragraph);
            }
            self.sync_visual_selection();
        }
    }

    /// Resolve an operator target to either block paths or a global
    /// text range. Returns (blocks, text_range, linewise).
    fn vim_resolve_operator_range(
        &mut self,
        target: VimTarget,
        count: usize,
        linewise_hint: bool,
        from: Cursor,
    ) -> (Vec<Cursor>, Option<(usize, usize)>, bool) {
        let gt = GlobalDoc::new(&self.doc);
        match target {
            VimTarget::Line => {
                let _ = linewise_hint;
                let blocks = count_line_range(&self.doc, from, count, true);
                (blocks, None, true)
            }
            VimTarget::ToBlockEnd => {
                let g = gt.cursor_to_g(&from);
                let end_g = gt
                    .spans
                    .iter()
                    .find(|(p, _, _)| p.block_index == from.block_index && p.column == from.column)
                    .map(|(_, _, e)| *e)
                    .unwrap_or(g);
                (Vec::new(), Some((g, end_g)), false)
            }
            VimTarget::Selection => {
                let Some(vis) = self.vim_visual else {
                    return (Vec::new(), None, false);
                };
                if vis.linewise {
                    let blocks = block_range_paths(&self.doc, vis.anchor, vis.active);
                    (blocks, None, true)
                } else {
                    let ag = gt.cursor_to_g(&vis.anchor);
                    let bg = gt.cursor_to_g(&vis.active);
                    let lo = g_char_pos(&gt, ag.min(bg));
                    let hi = g_char_pos(&gt, ag.max(bg));
                    let end = global_after_char(&gt, hi);
                    (Vec::new(), Some((lo, end)), false)
                }
            }
            VimTarget::TextObject { around, kind } => {
                let (start, end, blocks) = self.vim_text_object_range(from, around, kind, count);
                if blocks {
                    let paths = block_range_paths(&self.doc, start, end);
                    (paths, None, true)
                } else {
                    let sg = gt.cursor_to_g(&start);
                    let eg = gt.cursor_to_g(&end);
                    // If end has byte_offset == block len, map correctly.
                    let (lo, hi) = if sg <= eg { (sg, eg) } else { (eg, sg) };
                    (Vec::new(), Some((lo, hi)), false)
                }
            }
            VimTarget::Motion(motion) => {
                if linewise_hint || is_linewise_motion(motion) {
                    let blocks = linewise_target_blocks(&self.doc, from, motion, count);
                    return (blocks, None, true);
                }
                let last_find = self.vim_last_find;
                let (dest, _) = vim_motion_target(
                    &self.doc,
                    self.renderer.as_ref(),
                    motion,
                    count,
                    from,
                    None,
                    last_find,
                );
                let fg = gt.cursor_to_g(&from);
                let dg = gt.cursor_to_g(&dest);
                let (lo, hi, inclusive) = match motion {
                    VimMotion::Left
                    | VimMotion::WordBackward
                    | VimMotion::BigWordBackward
                    | VimMotion::LineStart
                    | VimMotion::FirstNonBlank => {
                        let d = g_char_pos(&gt, dg.min(fg));
                        (d, fg.max(d), false)
                    }
                    VimMotion::Right | VimMotion::WordForward | VimMotion::BigWordForward => {
                        (fg, dg.max(fg), false)
                    }
                    VimMotion::WordEnd | VimMotion::BigWordEnd => (
                        fg,
                        global_after_char(&gt, g_char_pos(&gt, dg.max(fg))),
                        false,
                    ),
                    VimMotion::LineEnd => {
                        let end = gt
                            .spans
                            .iter()
                            .find(|(p, _, _)| {
                                p.block_index == from.block_index && p.column == from.column
                            })
                            .map(|(_, _, e)| *e)
                            .unwrap_or(fg);
                        (fg, end, false)
                    }
                    VimMotion::FindChar { forward, .. } => {
                        if dg == fg {
                            // Character not found: abort operator cleanly.
                            return (Vec::new(), None, false);
                        }
                        if forward {
                            (fg, global_after_char(&gt, dg.max(fg)), false)
                        } else {
                            (g_char_pos(&gt, dg.min(fg)), fg, false)
                        }
                    }
                    VimMotion::RepeatFind { .. } => (fg.min(dg), fg.max(dg), false),
                    VimMotion::DocStart => {
                        let paths = self.doc.flat_paths();
                        let blocks = block_range_paths(
                            &self.doc,
                            from,
                            paths.first().copied().unwrap_or(from),
                        );
                        return (blocks, None, true);
                    }
                    VimMotion::DocEnd => {
                        let paths = self.doc.flat_paths();
                        let blocks = block_range_paths(
                            &self.doc,
                            from,
                            paths.last().copied().unwrap_or(from),
                        );
                        return (blocks, None, true);
                    }
                    VimMotion::Down
                    | VimMotion::Up
                    | VimMotion::NextLine
                    | VimMotion::PrevLine
                    | VimMotion::PageDown
                    | VimMotion::PageUp => {
                        let blocks = linewise_target_blocks(&self.doc, from, motion, count);
                        return (blocks, None, true);
                    }
                };
                let (lo, hi) = if lo <= hi { (lo, hi) } else { (hi, lo) };
                let _ = inclusive;
                (Vec::new(), Some((lo, hi)), false)
            }
        }
    }

    fn vim_text_object_range(
        &self,
        from: Cursor,
        around: bool,
        kind: VimTextObjectKind,
        count: usize,
    ) -> (Cursor, Cursor, bool) {
        let gt = GlobalDoc::new(&self.doc);
        let g = gt.cursor_to_g(&from);
        match kind {
            VimTextObjectKind::Word | VimTextObjectKind::BigWord => {
                let big = matches!(kind, VimTextObjectKind::BigWord);
                let (start, mut end) = word_text_object(&gt, g, around, big);
                for _ in 1..count.max(1) {
                    let next = word_forward_g(&gt, end, 1, big);
                    let (s2, e2) = word_text_object(&gt, next, around, big);
                    end = e2;
                    let _ = s2;
                }
                (
                    gt.g_to_char(start).unwrap_or(from),
                    gt.g_to_cursor(end, false).unwrap_or(from),
                    false,
                )
            }
            VimTextObjectKind::Quote(q) => {
                let span = gt
                    .spans
                    .iter()
                    .find(|(p, _, _)| p.block_index == from.block_index && p.column == from.column);
                let (start, end) = span.map(|(_, s, e)| (*s, *e)).unwrap_or((0, 0));
                let mut open = None;
                let mut close = None;
                let mut pos = start;
                while pos < end {
                    if gt.text.as_bytes()[pos] == q as u8 {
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
                    pos = gt.next_char(pos);
                }
                if let (Some(a), Some(b)) = (open, close) {
                    let (s, e) = if around {
                        (a, gt.next_char(b))
                    } else {
                        (gt.next_char(a), b)
                    };
                    (
                        gt.g_to_char(s).unwrap_or(from),
                        gt.g_to_cursor(e, false).unwrap_or(from),
                        false,
                    )
                } else {
                    (from, from, false)
                }
            }
            VimTextObjectKind::Bracket(open) => {
                let pair = match open {
                    '(' => ('(', ')'),
                    '{' => ('{', '}'),
                    '[' => ('[', ']'),
                    '<' => ('<', '>'),
                    _ => ('(', ')'),
                };
                let mut depth = 0i32;
                let mut left = None;
                let mut p = g;
                loop {
                    if p >= gt.text.len() {
                        break;
                    }
                    let ch = gt.text[p..].chars().next().unwrap();
                    if ch == pair.1 && p != g {
                        depth += 1;
                    } else if ch == pair.0 {
                        if depth == 0 {
                            left = Some(p);
                            break;
                        }
                        depth -= 1;
                    }
                    if p == 0 {
                        break;
                    }
                    p = gt.prev_char(p);
                }
                let mut right = None;
                depth = 0i32;
                let mut p2 = g;
                while p2 < gt.text.len() {
                    let ch = gt.text[p2..].chars().next().unwrap();
                    if ch == pair.0 && p2 != g {
                        depth += 1;
                    } else if ch == pair.1 {
                        if depth == 0 {
                            right = Some(p2);
                            break;
                        }
                        depth -= 1;
                    }
                    p2 = gt.next_char(p2);
                }
                if let (Some(a), Some(b)) = (left, right) {
                    let (s, e) = if around {
                        (a, gt.next_char(b))
                    } else {
                        (gt.next_char(a).min(b), b)
                    };
                    (
                        gt.g_to_char(s).unwrap_or(from),
                        gt.g_to_cursor(e, false).unwrap_or(from),
                        false,
                    )
                } else {
                    (from, from, false)
                }
            }
            VimTextObjectKind::Paragraph => {
                let (s, e) = paragraph_text_object(&gt, &gt.spans, g, around);
                (
                    gt.g_to_char(s).unwrap_or(from),
                    gt.g_to_cursor(e, false).unwrap_or(from),
                    true,
                )
            }
            VimTextObjectKind::Tag => {
                // Basic <tag>...</tag> or matching angle pair.
                let mut left = None;
                let mut p = g;
                while p > 0 {
                    p = gt.prev_char(p);
                    if gt.text.as_bytes()[p] == b'<' {
                        left = Some(p);
                        break;
                    }
                }
                let mut right = None;
                let mut p2 = g;
                while p2 < gt.text.len() {
                    if gt.text.as_bytes()[p2] == b'>' {
                        right = Some(p2);
                        break;
                    }
                    p2 = gt.next_char(p2);
                }
                if let (Some(a), Some(b)) = (left, right) {
                    (
                        gt.g_to_char(a).unwrap_or(from),
                        gt.g_to_cursor(gt.next_char(b), false).unwrap_or(from),
                        false,
                    )
                } else {
                    (from, from, false)
                }
            }
        }
    }

    fn vim_operator(
        &mut self,
        operator: VimOperator,
        target: VimTarget,
        count: usize,
        register: Option<char>,
        linewise: bool,
    ) {
        let from = clamp_normal_cursor(&self.doc, self.doc.cursor());
        self.doc.place_cursor(from, false);
        let (blocks, text_range, resolved_linewise) =
            self.vim_resolve_operator_range(target, count, linewise, from);
        if resolved_linewise && !blocks.is_empty() {
            self.vim_linewise_operator(operator, &blocks, register);
        } else if let Some((start_g, end_g)) = text_range {
            // Refresh global text after resolution (no mutations yet).
            let gt = GlobalDoc::new(&self.doc);
            self.vim_charwise_operator(operator, &gt, start_g, end_g, register);
        }
        // Any operator (including visual yank) leaves Visual mode;
        // drop the host-side anchor alongside the engine's switch.
        self.vim_visual = None;
        self.desired_column = None;
    }

    fn vim_linewise_operator(
        &mut self,
        operator: VimOperator,
        blocks: &[Cursor],
        register: Option<char>,
    ) {
        let mut texts = Vec::new();
        for p in blocks {
            if let Some(b) = self.doc.block_at_cursor_path(p) {
                texts.push(b.plain_text());
            }
        }
        let text = texts.join("\n");
        match operator {
            VimOperator::Yank => {
                self.doc_vim.store_register(register, text, true);
                self.doc.clear_selection();
                self.doc.clear_block_selection();
            }
            VimOperator::Delete => {
                self.doc_vim.store_register(register, text, true);
                self.doc.set_selected_blocks(blocks);
                self.doc.delete_selected_blocks();
                self.doc.clear_block_selection();
                let mut c = clamp_normal_cursor(&self.doc, self.doc.cursor());
                if self
                    .doc
                    .flat_paths()
                    .iter()
                    .any(|p| p.block_index == c.block_index && p.column == c.column)
                {
                    c.byte_offset = first_nonblank_offset(&self.doc, &c);
                    c = clamp_normal_cursor(&self.doc, c);
                }
                self.doc.place_cursor(c, false);
                self.vim_after_document_change();
            }
            VimOperator::Change => {
                self.doc_vim.store_register(register, text, true);
                let first = blocks[0];
                // Clear the first block's text in place via a
                // single-block selection, then delete any extra
                // blocks from the range.
                if self.doc.block_at_cursor_path(&first).is_some() {
                    self.doc.clear_selection();
                    self.doc.clear_block_selection();
                    self.doc.select_block_at(&first);
                    self.doc.delete_selection();
                    self.doc.clear_selection();
                    let extra: Vec<Cursor> = blocks.iter().skip(1).copied().collect();
                    if !extra.is_empty() {
                        self.doc.set_selected_blocks(&extra);
                        self.doc.delete_selected_blocks();
                        self.doc.clear_block_selection();
                    }
                    // Re-place on the cleared block (by id would be
                    // safest; the first path normally survives).
                    let target = if self.doc.block_at_cursor_path(&first).is_some() {
                        Cursor {
                            byte_offset: 0,
                            ..first
                        }
                    } else {
                        let c = clamp_normal_cursor(&self.doc, self.doc.cursor());
                        Cursor {
                            byte_offset: 0,
                            ..c
                        }
                    };
                    self.doc.place_cursor(target, false);
                }
                self.caret_after = true;
                self.after_text_insert();
            }
            VimOperator::Upper
            | VimOperator::Lower
            | VimOperator::Indent
            | VimOperator::Outdent => {
                self.doc.set_selected_blocks(blocks);
                match operator {
                    VimOperator::Indent => self.doc.indent(),
                    VimOperator::Outdent => self.doc.outdent(),
                    VimOperator::Upper | VimOperator::Lower => {
                        let mut new_blocks = Vec::new();
                        for block in self.doc.selected_block_clones() {
                            let mut b = block;
                            for span in &mut b.content {
                                span.text = match operator {
                                    VimOperator::Upper => span.text.to_uppercase(),
                                    VimOperator::Lower => span.text.to_lowercase(),
                                    _ => span
                                        .text
                                        .chars()
                                        .flat_map(|c| {
                                            if c.is_uppercase() {
                                                c.to_lowercase().collect::<Vec<_>>()
                                            } else {
                                                c.to_uppercase().collect::<Vec<_>>()
                                            }
                                        })
                                        .collect(),
                                };
                            }
                            new_blocks.push(b);
                        }
                        // Replace selected blocks via delete+insert
                        // is destructive to ids; apply in place by
                        // rewriting content on live selected paths.
                        let selected = self.doc.selected_block_paths();
                        let updates: Vec<(Cursor, Vec<editor_core::InlineSpan>)> = selected
                            .into_iter()
                            .zip(new_blocks)
                            .map(|(path, newb)| (path, newb.content))
                            .collect();
                        self.doc.replace_blocks_content(updates);
                    }
                    _ => {}
                }
                self.doc.clear_block_selection();
            }
        }
    }

    fn vim_charwise_operator(
        &mut self,
        operator: VimOperator,
        gt: &GlobalDoc,
        start_g: usize,
        end_g: usize,
        register: Option<char>,
    ) {
        let (lo, hi) = if start_g <= end_g {
            (start_g, end_g)
        } else {
            (end_g, start_g)
        };
        if lo >= hi {
            return;
        }
        let text = global_range_text(gt, lo, hi);
        match operator {
            VimOperator::Yank => {
                self.doc_vim.store_register(register, text, false);
                self.doc.clear_selection();
                self.doc.clear_block_selection();
            }
            VimOperator::Delete | VimOperator::Change => {
                self.doc_vim.store_register(register, text, false);
                select_global_range(&mut self.doc, gt, lo, hi);
                if operator == VimOperator::Delete {
                    if self.doc.has_block_selection() {
                        self.doc.delete_selected_blocks();
                    } else {
                        self.doc.delete_selection();
                    }
                    self.doc.clear_selection();
                    let c = clamp_normal_cursor(&self.doc, self.doc.cursor());
                    self.doc.place_cursor(c, false);
                    self.vim_after_document_change();
                } else {
                    // Change deletes the selected range and stays in
                    // Insert mode (engine switched mode).
                    if self.doc.has_block_selection() {
                        self.doc.delete_selected_blocks();
                    } else {
                        self.doc.delete_selection();
                    }
                    self.doc.clear_selection();
                    self.caret_after = true;
                    self.after_text_insert();
                }
            }
            VimOperator::Upper | VimOperator::Lower => {
                let transformed: String = match operator {
                    VimOperator::Upper => text.to_uppercase(),
                    VimOperator::Lower => text.to_lowercase(),
                    _ => text
                        .chars()
                        .flat_map(|c| {
                            if c.is_uppercase() {
                                c.to_lowercase().collect::<Vec<_>>()
                            } else {
                                c.to_uppercase().collect::<Vec<_>>()
                            }
                        })
                        .collect(),
                };
                select_global_range(&mut self.doc, gt, lo, hi);
                self.doc.insert_str(&transformed);
                self.doc.clear_selection();
                let start_c = clamp_normal_cursor(
                    &self.doc,
                    gt.g_to_char(lo).unwrap_or_else(|| self.doc.cursor()),
                );
                self.doc.place_cursor(start_c, false);
            }
            VimOperator::Indent | VimOperator::Outdent => {
                select_global_range(&mut self.doc, gt, lo, hi);
                if operator == VimOperator::Indent {
                    self.doc.indent();
                } else {
                    self.doc.outdent();
                }
                self.doc.clear_selection();
            }
        }
    }

    fn vim_paste(
        &mut self,
        before: bool,
        count: usize,
        register: Option<char>,
        replace_selection: bool,
    ) {
        let Some(val) = self.doc_vim.register(register).cloned() else {
            return;
        };
        let count = count.max(1);
        let text = val.text.repeat(count);
        if text.is_empty() {
            return;
        }
        if val.linewise {
            let lines: Vec<&str> = val.text.split('\n').collect();
            let mut blocks = Vec::new();
            for _ in 0..count {
                for line in &lines {
                    blocks.push(Block::new(BlockKind::Paragraph, line));
                }
            }
            let cursor = clamp_normal_cursor(&self.doc, self.doc.cursor());
            self.doc.clear_selection();
            self.doc.clear_block_selection();
            let inserted_first = if before {
                self.insert_blocks_before(&cursor, blocks)
            } else {
                self.doc.insert_blocks_after(&cursor, blocks);
                Some(self.doc.cursor())
            };
            if let Some(first) = inserted_first {
                let off = first_nonblank_offset(&self.doc, &first);
                let mut target = first;
                target.byte_offset = off;
                let target = clamp_normal_cursor(&self.doc, target);
                self.doc.place_cursor(target, false);
            }
            self.desired_column = None;
            self.after_text_insert();
            return;
        }
        // Characterwise paste.
        let mut cursor = clamp_normal_cursor(&self.doc, self.doc.cursor());
        if replace_selection || self.doc.has_selection() {
            if !self.doc.has_selection()
                && let Some(vis) = self.vim_visual
            {
                let gt = GlobalDoc::new(&self.doc);
                let ag = gt.cursor_to_g(&vis.anchor);
                let bg = gt.cursor_to_g(&vis.active);
                let lo = g_char_pos(&gt, ag.min(bg));
                let end = global_after_char(&gt, g_char_pos(&gt, ag.max(bg)));
                select_global_range(&mut self.doc, &gt, lo, end);
            }
            self.doc.insert_text(&text);
            self.doc.clear_selection();
            let c = self.doc.cursor();
            let target = if let Some(prev) = Some(cursor_before_char(&self.doc, c)) {
                // Keep the caret at the last inserted char.
                prev
            } else {
                c
            };
            let target = clamp_normal_cursor(&self.doc, target);
            self.doc.place_cursor(target, false);
        } else {
            if !before {
                cursor = cursor_after_char(&self.doc, cursor);
                let block_len = self
                    .doc
                    .block_at_cursor_path(&cursor)
                    .map(|b| b.byte_len())
                    .unwrap_or(0);
                cursor.byte_offset = cursor.byte_offset.min(block_len);
            }
            self.doc.clear_selection();
            self.doc.place_cursor(cursor, false);
            if text.contains('\n') {
                self.doc.insert_text(&text);
            } else {
                self.doc.insert_str(&text);
            }
            let end_c = self.doc.cursor();
            let last = clamp_normal_cursor(&self.doc, cursor_before_char(&self.doc, end_c));
            self.doc.place_cursor(last, false);
        }
        self.desired_column = None;
        self.after_text_insert();
    }

    fn insert_blocks_before(&mut self, cursor: &Cursor, blocks: Vec<Block>) -> Option<Cursor> {
        let paths = self.doc.flat_paths();
        let Some(pos) = paths
            .iter()
            .position(|p| p.block_index == cursor.block_index && p.column == cursor.column)
        else {
            return None;
        };
        let first_block_id_before = self.doc.block_at_cursor_path(cursor).map(|b| b.id.clone());
        if pos > 0 && paths[pos - 1].column == cursor.column {
            let prev = paths[pos - 1];
            self.doc.insert_blocks_after(&prev, blocks);
            // Cursor is on the first inserted block.
            return Some(self.doc.cursor());
        }
        // First in its list: insert after, then move selected inserted
        // blocks above `cursor`.
        let n = blocks.len();
        self.doc.insert_blocks_after(cursor, blocks);
        let same: Vec<Cursor> = self
            .doc
            .flat_paths()
            .into_iter()
            .filter(|p| p.column == cursor.column)
            .collect();
        let inserted: Vec<Cursor> = (cursor.block_index + 1..cursor.block_index + 1 + n)
            .filter_map(|idx| same.iter().find(|p| p.block_index == idx).copied())
            .collect();
        if inserted.is_empty() {
            return None;
        }
        self.doc.set_selected_blocks(&inserted);
        self.doc.move_selected_blocks_to(&inserted[0], cursor);
        self.doc.clear_selection();
        self.doc.clear_block_selection();
        let _ = first_block_id_before;
        // The inserted block now occupies cursor.block_index.
        Some(Cursor {
            block_index: cursor.block_index,
            byte_offset: 0,
            column: cursor.column,
        })
    }
}

fn is_linewise_motion(motion: VimMotion) -> bool {
    matches!(
        motion,
        VimMotion::Down
            | VimMotion::Up
            | VimMotion::DocStart
            | VimMotion::DocEnd
            | VimMotion::NextLine
            | VimMotion::PrevLine
            | VimMotion::PageDown
            | VimMotion::PageUp
    )
}

#[cfg(test)]
mod vim_motion_tests {
    use editor_core::{Block, BlockKind, Cursor, Document};

    use super::vim_motion_target;
    use crate::vim::VimMotion;

    #[test]
    fn doc_end_moves_to_last_line_in_final_block() {
        let doc = Document::from_blocks(vec![
            Block::new(BlockKind::Paragraph, "first block"),
            Block::new(BlockKind::Paragraph, "first line\n  final line"),
        ]);
        let from = Cursor::new(0, 0);

        let target = vim_motion_target(&doc, None, VimMotion::DocEnd, 1, from, None, None).0;

        assert_eq!(target.block_index, 1);
        assert_eq!(target.byte_offset, "first line\n  ".len());
    }

    #[test]
    fn doc_end_handles_trailing_empty_line() {
        let doc = Document::from_blocks(vec![Block::new(BlockKind::Paragraph, "first line\n")]);

        let target = vim_motion_target(
            &doc,
            None,
            VimMotion::DocEnd,
            1,
            Cursor::new(0, 0),
            None,
            None,
        )
        .0;

        assert_eq!(target.block_index, 0);
        assert_eq!(target.byte_offset, "first line\n".len());
    }
}
