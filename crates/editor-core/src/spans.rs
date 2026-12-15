//! Span-level operations over a block's `Vec<InlineSpan>` content:
//! splitting, inserting, deleting, mark application, and the
//! grapheme/offset boundary helpers the document editor is built on.

use super::{Block, BlockKind, InlineSpan, NamedColor};
use unicode_segmentation::UnicodeSegmentation;

/// Blocks that render no editable text of their own.
pub(crate) fn is_nontextual(kind: BlockKind) -> bool {
    matches!(
        kind,
        BlockKind::Divider
            | BlockKind::Image
            | BlockKind::Audio
            | BlockKind::Video
            | BlockKind::File
    )
}

pub(crate) fn is_indentable(kind: BlockKind) -> bool {
    matches!(
        kind,
        BlockKind::Paragraph
            | BlockKind::BulletList
            | BlockKind::NumberedList
            | BlockKind::Todo
            | BlockKind::Quote
            | BlockKind::Callout
    )
}

/// GitHub-style callout prefix (`> [!note] `): returns the pattern
/// length when `prefix` is exactly that shape.
pub(crate) fn callout_pattern_len(prefix: &str) -> Option<usize> {
    let inner = prefix.strip_prefix("> [!")?.strip_suffix("] ")?;
    (!inner.is_empty() && inner.chars().all(|c| c.is_ascii_alphabetic())).then_some(prefix.len())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InlineMark {
    Bold,
    Italic,
    BoldItalic,
    Strike,
    Highlight,
    Code,
    Math,
}

// Link marks need owned data, handled separately from the delimiter marks:
#[derive(Debug, Clone)]
pub(crate) enum MarkOp {
    Simple(InlineMark),
    Link(String),
    Attrs(SpanAttrs),
}

#[derive(Debug, Clone, Default)]
pub struct SpanAttrs {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub code: bool,
    pub color: Option<NamedColor>,
    pub highlight: Option<NamedColor>,
    pub link: Option<String>,
}

/// Parses `[span]{bold,color=red,highlight=yellow}` attribute lists.
pub fn parse_span_attrs(s: &str) -> Option<SpanAttrs> {
    let mut attrs = SpanAttrs::default();
    for token in s.split(',') {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        match token {
            "bold" => attrs.bold = true,
            "italic" => attrs.italic = true,
            "underline" => attrs.underline = true,
            "strike" | "strikethrough" => attrs.strikethrough = true,
            "code" => attrs.code = true,
            "highlight" => attrs.highlight = Some(NamedColor::Yellow),
            _ => {
                let (key, value) = token.split_once('=')?;
                match key.trim() {
                    "color" | "colour" | "fg" => attrs.color = Some(NamedColor::from_name(value)?),
                    "highlight" | "bg" | "background" => {
                        attrs.highlight = Some(NamedColor::from_name(value)?)
                    }
                    "link" | "href" => attrs.link = Some(value.trim().to_owned()),
                    _ => return None,
                }
            }
        }
    }
    Some(attrs)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MarkToggle {
    Bold,
    Italic,
    Underline,
}

pub(crate) fn normalize_spans(spans: &mut Vec<InlineSpan>) {
    let mut out: Vec<InlineSpan> = Vec::with_capacity(spans.len());
    for span in spans.drain(..) {
        if span.text.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.same_marks(&span) => last.text.push_str(&span.text),
            _ => out.push(span),
        }
    }
    *spans = out;
}

/// Splits segments at a plain-text byte offset.
pub(crate) fn split_content(
    content: &[InlineSpan],
    offset: usize,
) -> (Vec<InlineSpan>, Vec<InlineSpan>) {
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut pos = 0usize;
    for span in content {
        let span_end = pos + span.text.len();
        if span_end <= offset {
            left.push(span.clone());
        } else if pos >= offset {
            right.push(span.clone());
        } else {
            // Floor to a char boundary: stale/non-boundary offsets
            // must never panic span slicing.
            let mut local = offset - pos;
            while local > 0 && !span.text.is_char_boundary(local) {
                local -= 1;
            }
            let mut a = span.clone();
            let mut b = span.clone();
            a.text = span.text[..local].to_owned();
            b.text = span.text[local..].to_owned();
            if !a.text.is_empty() {
                left.push(a);
            }
            if !b.text.is_empty() {
                right.push(b);
            }
        }
        pos = span_end;
    }
    (left, right)
}

pub(crate) fn content_text_range(content: &[InlineSpan], start: usize, end: usize) -> String {
    if start >= end {
        return String::new();
    }
    let mut out = String::new();
    let mut pos = 0usize;
    for span in content {
        let span_end = pos + span.text.len();
        if span_end > start && pos < end {
            let mut local_start = start.saturating_sub(pos);
            let mut local_end = end.min(span_end) - pos;
            while local_start > 0 && !span.text.is_char_boundary(local_start) {
                local_start -= 1;
            }
            while local_end < span.text.len() && !span.text.is_char_boundary(local_end) {
                local_end += 1;
            }
            out.push_str(&span.text[local_start..local_end]);
        }
        pos = span_end;
        if pos >= end {
            break;
        }
    }
    out
}

pub(crate) fn delete_content_range(content: &mut Vec<InlineSpan>, range: std::ops::Range<usize>) {
    if range.start >= range.end {
        return;
    }
    // Clamp to content bounds + char boundaries (stale offsets
    // from remapped cursors must not panic the drain/split below).
    let total: usize = content.iter().map(|s| s.text.len()).sum();
    let mut range = range.start.min(total)..range.end.min(total);
    {
        let mut pos = 0usize;
        for span in content.iter() {
            let span_end = pos + span.text.len();
            if range.start > pos && range.start < span_end {
                let mut s = range.start - pos;
                while s > 0 && !span.text.is_char_boundary(s) {
                    s -= 1;
                }
                range.start = pos + s;
            }
            if range.end > pos && range.end < span_end {
                let mut e = range.end - pos;
                while e < span.text.len() && !span.text.is_char_boundary(e) {
                    e += 1;
                }
                range.end = pos + e;
            }
            pos = span_end;
        }
    }
    if range.start >= range.end {
        return;
    }
    // Fast path: the range lies within a single span (the common
    // Backspace/Delete case) — drain in place, no span clones.
    {
        let mut pos = 0usize;
        let mut target: Option<(usize, usize)> = None;
        for (i, span) in content.iter().enumerate() {
            let span_end = pos + span.text.len();
            if range.start >= pos && range.end <= span_end {
                target = Some((i, pos));
                break;
            }
            pos = span_end;
        }
        if let Some((i, pos)) = target {
            let remove = {
                let span = &mut content[i];
                span.text.drain(range.start - pos..range.end - pos);
                span.text.is_empty()
            };
            if remove {
                content.remove(i);
            }
            return;
        }
    }
    let (left, rest) = split_content(content, range.start);
    let (_, right) = split_content(&rest, range.end - range.start);
    let mut merged = left;
    merged.extend(right);
    normalize_spans(&mut merged);
    *content = merged;
}

pub(crate) fn insert_into_content(content: &mut Vec<InlineSpan>, offset: usize, text: &str) {
    if text.is_empty() {
        return;
    }
    if content.is_empty() {
        content.push(InlineSpan::new(text));
        return;
    }
    // Insert in place into the span containing the offset. At a span
    // boundary this picks the *previous* span, matching the mark
    // inheritance rule (typing continues the marks on the left).
    let mut pos = 0usize;
    for span in content.iter_mut() {
        let span_end = pos + span.text.len();
        if offset <= span_end {
            let mut local = offset - pos;
            while local > 0 && !span.text.is_char_boundary(local) {
                local -= 1;
            }
            span.text.insert_str(local, text);
            return;
        }
        pos = span_end;
    }
    content.last_mut().unwrap().text.push_str(text);
}

pub(crate) fn insert_spans_into_content(
    content: &mut Vec<InlineSpan>,
    offset: usize,
    spans: Vec<InlineSpan>,
) {
    if spans.iter().all(|s| s.text.is_empty()) {
        return;
    }
    let (left, right) = split_content(content, offset);
    let mut merged = left;
    merged.extend(spans);
    merged.extend(right);
    normalize_spans(&mut merged);
    *content = merged;
}

pub(crate) fn apply_mark_to_range(
    content: &mut Vec<InlineSpan>,
    range: std::ops::Range<usize>,
    mark: InlineMark,
) {
    apply_op_to_range(content, range, MarkOp::Simple(mark));
}

pub(crate) fn apply_attrs_to_range(
    content: &mut Vec<InlineSpan>,
    range: std::ops::Range<usize>,
    attrs: &SpanAttrs,
) {
    apply_op_to_range(content, range, MarkOp::Attrs(attrs.clone()));
}

pub(crate) fn apply_op_to_range(
    content: &mut Vec<InlineSpan>,
    range: std::ops::Range<usize>,
    op: MarkOp,
) {
    let (left, rest) = split_content(content, range.start);
    let (mut mid, right) = split_content(&rest, range.end.saturating_sub(range.start));
    for span in &mut mid {
        match &op {
            MarkOp::Simple(mark) => match mark {
                InlineMark::Bold => span.bold = true,
                InlineMark::Italic => span.italic = true,
                InlineMark::BoldItalic => {
                    span.bold = true;
                    span.italic = true;
                }
                InlineMark::Strike => span.strikethrough = true,
                InlineMark::Highlight => span.highlight = Some(NamedColor::Yellow),
                InlineMark::Code => span.code = true,
                InlineMark::Math => span.math = true,
            },
            MarkOp::Link(url) => span.link = Some(url.clone()),
            MarkOp::Attrs(attrs) => {
                span.bold |= attrs.bold;
                span.italic |= attrs.italic;
                span.underline |= attrs.underline;
                span.strikethrough |= attrs.strikethrough;
                span.code |= attrs.code;
                if attrs.color.is_some() {
                    span.color = attrs.color;
                }
                if attrs.highlight.is_some() {
                    span.highlight = attrs.highlight;
                }
                if attrs.link.is_some() {
                    span.link = attrs.link.clone();
                }
            }
        }
    }
    let mut merged = left;
    merged.extend(mid);
    merged.extend(right);
    normalize_spans(&mut merged);
    *content = merged;
}

pub(crate) fn clamp_offset_to_boundary(block: &Block, offset: usize) -> usize {
    let mut pos = 0usize;
    for span in &block.content {
        let span_end = pos + span.text.len();
        if offset < span_end {
            return pos + grapheme_floor(&span.text, offset - pos);
        }
        pos = span_end;
    }
    pos
}

pub(crate) fn prev_offset_in_block(block: &Block, offset: usize) -> usize {
    if offset == 0 {
        return 0;
    }
    let mut pos = 0usize;
    for span in &block.content {
        let span_end = pos + span.text.len();
        if offset <= span_end {
            let local = prev_char_boundary(&span.text, offset - pos);
            return pos + local;
        }
        pos = span_end;
    }
    // Past the end: step back over the last character.
    match block.content.last() {
        Some(last) => pos - last.text.len() + prev_char_boundary(&last.text, last.text.len()),
        None => 0,
    }
}

pub(crate) fn next_offset_in_block(block: &Block, offset: usize) -> usize {
    let mut pos = 0usize;
    for span in &block.content {
        let span_end = pos + span.text.len();
        if offset < span_end {
            let local = next_char_boundary(&span.text, offset - pos);
            return pos + local;
        }
        pos = span_end;
    }
    pos
}

/// Parses extended inline Markdown into formatted segments. Used for
/// pasted text and MCP string content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CharClass {
    Word,
    Space,
    Other,
}

pub(crate) fn char_class(ch: char) -> CharClass {
    if ch.is_alphanumeric() || ch == '_' {
        CharClass::Word
    } else if ch.is_whitespace() {
        CharClass::Space
    } else {
        CharClass::Other
    }
}

pub fn is_word_char(ch: char) -> bool {
    char_class(ch) == CharClass::Word
}

/// Windowed grapheme-boundary search shared by the helpers
/// below: segments only a suffix window ending at `idx`
/// (backing off at most ~256 bytes to a char boundary) instead
/// of the whole string, so caret movement in a megabyte
/// paragraph stays local. Returns the largest boundary
/// `< idx` (strict) or `<= idx` (floor) found strictly inside
/// the window — boundaries after the window's first segment
/// are true grapheme boundaries (segmentation resyncs at the
/// end of the partial first cluster). Returns None when the
/// window may start mid-cluster in a way that could shift
/// boundaries (regional-indicator parity) or when no interior
/// boundary exists; callers then fall back to a full scan.
fn windowed_boundary(s: &str, idx: usize, strict: bool) -> Option<usize> {
    let idx = idx.min(s.len());
    if idx == 0 {
        return Some(0);
    }
    let mut from = idx.saturating_sub(256).min(s.len());
    while from < s.len() && !s.is_char_boundary(from) {
        from += 1;
    }
    if from > 0 {
        // Regional-indicator parity depends on run length from
        // the true cluster start; a window starting mid-run can
        // shift every later boundary. Fall back to a full scan.
        let first = s[from..].chars().next()?;
        if ('\u{1f1e6}'..='\u{1f1ff}').contains(&first) {
            return None;
        }
    }
    let mut best = None;
    for (pos, _) in s[from..].grapheme_indices(true) {
        let abs = from + pos;
        if abs > idx || (strict && abs == idx) {
            break;
        }
        best = Some(abs);
    }
    match best {
        // A boundary strictly inside the window (or the string
        // start itself) is trustworthy; the window-start
        // boundary alone is not (may be mid-cluster).
        Some(p) if p > from || from == 0 => Some(p),
        _ => None,
    }
}

/// Previous grapheme-cluster boundary strictly before `idx`
/// (movement/deletion never land inside a cluster).
pub fn prev_char_boundary(s: &str, idx: usize) -> usize {
    if let Some(p) = windowed_boundary(s, idx, true) {
        return p;
    }
    s.grapheme_indices(true)
        .map(|(pos, _)| pos)
        .rfind(|&pos| pos < idx)
        .unwrap_or(0)
}

/// Next grapheme-cluster boundary strictly after `idx`.
/// Segments only the suffix starting at `idx` (a local scan):
/// the second cluster boundary in the suffix is the next true
/// boundary whether `idx` is at a boundary or mid-cluster.
pub fn next_char_boundary(s: &str, idx: usize) -> usize {
    // Floor to a grapheme boundary first so mid-cluster offsets
    // can't panic the slice below (prev_char_boundary and
    // grapheme_floor already tolerate any offset).
    let idx = grapheme_floor(s, idx);
    if idx >= s.len() {
        return s.len();
    }
    s[idx..]
        .grapheme_indices(true)
        .nth(1)
        .map(|(pos, _)| idx + pos)
        .unwrap_or(s.len())
}

/// Largest grapheme boundary <= `idx` (for clamping into a span).
pub fn grapheme_floor(s: &str, idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    if let Some(p) = windowed_boundary(s, idx, false) {
        return p;
    }
    s.grapheme_indices(true)
        .map(|(pos, _)| pos)
        .rfind(|&pos| pos <= idx)
        .unwrap_or(0)
}
