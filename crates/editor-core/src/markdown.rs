//! Extended-Markdown inline parsing: turns text like `**bold**`,
//! `==highlight==`, `[span]{color=red,bold}` and `[text](url)` into
//! canonical inline spans.

use super::spans::*;
use super::{Block, BlockKind, CellAlign, InlineSpan, LinkTarget, NamedColor, TableData};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MarkKind {
    Bold,
    Italic,
    BoldItalic,
    Strike,
    Highlight,
    Code,
}

pub fn parse_inline_markdown(text: &str) -> Vec<InlineSpan> {
    let mut out = Vec::new();
    parse_into(text, &InlineSpan::new(""), &mut out);
    normalize_spans(&mut out);
    out
}

pub(crate) fn push_span(out: &mut Vec<InlineSpan>, span: InlineSpan) {
    if span.text.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.same_marks(&span)
    {
        last.text.push_str(&span.text);
        return;
    }
    out.push(span);
}

pub(crate) fn parse_into(text: &str, base: &InlineSpan, out: &mut Vec<InlineSpan>) {
    parse_into_depth(text, base, out, 0);
}

/// Maximum nesting depth for recursive inline parsing. Beyond
/// this the remaining text is emitted as a single plain span
/// instead of recursing (crafted deeply-nested input must not
/// grow the call stack without bound).
const MAX_INLINE_DEPTH: u32 = 64;

fn lower_bound(v: &[usize], x: usize) -> usize {
    v.partition_point(|&p| p < x)
}

fn next_ge(v: &[usize], from: usize) -> Option<usize> {
    v.get(lower_bound(v, from)).copied()
}

fn range_has_pos(v: &[usize], start: usize, end: usize) -> bool {
    let idx = lower_bound(v, start);
    idx < v.len() && v[idx] < end
}

/// Per-slice position index for closer lookups: binary-searchable
/// needle positions so invalid openers sharing one distant
/// closer revalidate in O(log n) instead of rescanning. Built
/// lazily on first need within a frame (plain-text frames and
/// inner slices that never look up a closer pay nothing).
struct FrameIndex {
    char_starts: Vec<usize>,
    whitespace: Vec<usize>,
    newline: Vec<usize>,
    dollars: Vec<usize>,
    open_brackets: Vec<usize>,
    close_brackets: Vec<usize>,
    pipes: Vec<usize>,
    wiki_closes: Vec<usize>,
    bracket_parens: Vec<usize>,
    bracket_braces: Vec<usize>,
    paren_closes: Vec<usize>,
    brace_closes: Vec<usize>,
}

impl FrameIndex {
    fn build(text: &str) -> Self {
        let mut index = Self {
            char_starts: Vec::new(),
            whitespace: Vec::new(),
            newline: Vec::new(),
            dollars: Vec::new(),
            open_brackets: Vec::new(),
            close_brackets: Vec::new(),
            pipes: Vec::new(),
            wiki_closes: Vec::new(),
            bracket_parens: Vec::new(),
            bracket_braces: Vec::new(),
            paren_closes: Vec::new(),
            brace_closes: Vec::new(),
        };
        for (pos, ch) in text.char_indices() {
            index.char_starts.push(pos);
            if ch.is_whitespace() {
                index.whitespace.push(pos);
            }
            match ch {
                '\n' => index.newline.push(pos),
                '$' => index.dollars.push(pos),
                '[' => index.open_brackets.push(pos),
                ']' => {
                    index.close_brackets.push(pos);
                    if text[pos..].starts_with("]]") {
                        index.wiki_closes.push(pos);
                    }
                    if text[pos..].starts_with("](") {
                        index.bracket_parens.push(pos);
                    }
                    if text[pos..].starts_with("]{") {
                        index.bracket_braces.push(pos);
                    }
                }
                '|' => index.pipes.push(pos),
                ')' => index.paren_closes.push(pos),
                '}' => index.brace_closes.push(pos),
                _ => {}
            }
        }
        index
    }

    /// True when [start, end) contains a non-whitespace character.
    fn range_has_non_ws(&self, start: usize, end: usize) -> bool {
        let chars = lower_bound(&self.char_starts, end) - lower_bound(&self.char_starts, start);
        let ws = lower_bound(&self.whitespace, end) - lower_bound(&self.whitespace, start);
        chars > ws
    }
}

fn parse_into_depth(text: &str, base: &InlineSpan, out: &mut Vec<InlineSpan>, depth: u32) {
    if depth > MAX_INLINE_DEPTH {
        if !text.is_empty() {
            let mut span = base.clone();
            span.text = text.to_owned();
            push_span(out, span);
        }
        return;
    }
    // Needles proven absent from the current scan position to
    // the end of this frame's text. Without this, every `[` or
    // delimiter opener rescans the remainder and adversarial
    // text ("[" x 200k, passed via paste/import/MCP) parses in
    // quadratic time. Within one frame a failed search from
    // position p implies failure from every later position.
    let mut dead: std::collections::HashSet<&'static str> = std::collections::HashSet::new();
    // Position index over this slice, built lazily on first
    // need (see FrameIndex). Closers are found by binary search
    // and inner-validity checks are O(log n), so a run of
    // invalid openers sharing one distant closer cannot rescan
    // the remainder per opener (previously quadratic on crafted
    // paste/import text).
    let mut frame_index: Option<FrameIndex> = None;
    // Attr-list parses are cached by range: many `[` openers can
    // share one `{...}` suffix, and re-parsing it per opener is
    // quadratic on crafted input.
    let mut attrs_cache: std::collections::HashMap<(usize, usize), Option<SpanAttrs>> =
        std::collections::HashMap::new();
    let mut i = 0usize;
    let mut plain_start: Option<usize> = None;
    let flush_plain = |plain_start: &mut Option<usize>, end: usize, out: &mut Vec<InlineSpan>| {
        if let Some(start) = plain_start.take()
            && start < end
        {
            let mut span = base.clone();
            span.text = text[start..end].to_owned();
            push_span(out, span);
        }
    };
    while i < text.len() {
        // Backtick code spans take precedence over all other inline
        // constructs (so `$x$`, `[[y]]`, `[a](b)`, `<sub>` stay literal).
        if !dead.contains("`") && text[i..].starts_with('`') {
            let inner_start = i + 1;
            match text[inner_start..].find('`') {
                Some(close) if close > 0 => {
                    flush_plain(&mut plain_start, i, out);
                    let inner_end = inner_start + close;
                    let mut span = base.clone();
                    span.code = true;
                    span.text = text[inner_start..inner_end].to_owned();
                    push_span(out, span);
                    i = inner_end + 1;
                    continue;
                }
                None => {
                    dead.insert("`");
                }
                _ => {}
            }
        }
        // <sub>..</sub> / <sup>..</sup> (GitHub HTML styling tags)
        if text[i..].starts_with('<') {
            let (tag, closing) = if text[i..].starts_with("<sub>") {
                ("<sub>", "</sub>")
            } else if text[i..].starts_with("<sup>") {
                ("<sup>", "</sup>")
            } else {
                ("", "")
            };
            if !tag.is_empty() && !dead.contains(closing) {
                match text[i + tag.len()..].find(closing) {
                    Some(rel_end) => {
                        flush_plain(&mut plain_start, i, out);
                        let inner_start = i + tag.len();
                        let inner_end = inner_start + rel_end;
                        let mut inner_base = base.clone();
                        if tag == "<sub>" {
                            inner_base.subscript = true;
                            inner_base.superscript = false;
                        } else {
                            inner_base.superscript = true;
                            inner_base.subscript = false;
                        }
                        parse_into_depth(
                            &text[inner_start..inner_end],
                            &inner_base,
                            out,
                            depth + 1,
                        );
                        i = inner_end + closing.len();
                        continue;
                    }
                    None => {
                        dead.insert(closing);
                    }
                }
            }
        }
        // [[target]] / [[target|label]] wiki link. Targets with an
        // explicit scheme (page:/attachment:/cite:) keep it; a bare
        // target is a page *title* resolved later (LinkTarget::Wiki).
        if text[i..].starts_with("[[") {
            let idx = frame_index.get_or_insert_with(|| FrameIndex::build(text));
            if let Some(close_pos) = next_ge(&idx.wiki_closes, i + 2) {
                let inner_start = i + 2;
                let inner_end = close_pos;
                let pipe_pos = next_ge(&idx.pipes, inner_start).filter(|&p| p < inner_end);
                // Validity mirrors the trim/split checks below
                // without rescanning the inner text per opener.
                let valid = match pipe_pos {
                    Some(p) => idx.range_has_non_ws(inner_start, p) && p + 1 < inner_end,
                    None => idx.range_has_non_ws(inner_start, inner_end),
                };
                if valid {
                    flush_plain(&mut plain_start, i, out);
                    let inner = &text[inner_start..inner_end];
                    let (target, label) = match inner.split_once('|') {
                        Some((t, l)) => (t.trim(), l),
                        None => (inner.trim(), inner.trim()),
                    };
                    let href = if target.starts_with("page:")
                        || target.starts_with("attachment:")
                        || target.starts_with("cite:")
                    {
                        target.to_owned()
                    } else {
                        LinkTarget::Wiki(target.to_owned()).href()
                    };
                    let mut inner_base = base.clone();
                    inner_base.link = Some(href);
                    parse_into_depth(label, &inner_base, out, depth + 1);
                    i = inner_end + 2;
                    continue;
                }
            }
        }
        // $…$ inline math (single-line, non-empty, no edge spaces).
        if text[i..].starts_with('$') && !text[i..].starts_with("$$") {
            let idx = frame_index.get_or_insert_with(|| FrameIndex::build(text));
            if let Some(close_pos) = next_ge(&idx.dollars, i + 1) {
                let inner_start = i + 1;
                let inner = &text[inner_start..close_pos];
                if !inner.is_empty()
                    && !range_has_pos(&idx.newline, inner_start, close_pos)
                    && !inner.starts_with(char::is_whitespace)
                    && !inner.ends_with(char::is_whitespace)
                {
                    flush_plain(&mut plain_start, i, out);
                    let mut span = base.clone();
                    span.text = inner.to_owned();
                    span.math = true;
                    span.code = false;
                    push_span(out, span);
                    i = close_pos + 1;
                    continue;
                }
            }
        }
        // [^label] footnote reference
        if text[i..].starts_with("[^") {
            let idx = frame_index.get_or_insert_with(|| FrameIndex::build(text));
            if let Some(close_pos) = next_ge(&idx.close_brackets, i + 2) {
                let label_start = i + 2;
                let label = &text[label_start..close_pos];
                if !label.is_empty()
                    && !range_has_pos(&idx.whitespace, label_start, close_pos)
                    && !range_has_pos(&idx.open_brackets, label_start, close_pos)
                {
                    flush_plain(&mut plain_start, i, out);
                    let mut span = base.clone();
                    span.text = label.to_owned();
                    span.footnote = Some(label.to_owned());
                    push_span(out, span);
                    i = close_pos + 1;
                    continue;
                }
            }
        }
        // [label]{attrs}
        if text[i..].starts_with('[') {
            let idx = frame_index.get_or_insert_with(|| FrameIndex::build(text));
            let first_close = next_ge(&idx.close_brackets, i + 1);
            if let Some(bpos) = next_ge(&idx.bracket_braces, i)
                && first_close == Some(bpos)
            {
                let label_start = i + 1;
                let label_end = bpos;
                let attrs_start = label_end + 2;
                if let Some(attrs_end) = next_ge(&idx.brace_closes, attrs_start) {
                    let cached = attrs_cache
                        .entry((attrs_start, attrs_end))
                        .or_insert_with(|| parse_span_attrs(&text[attrs_start..attrs_end]));
                    if let Some(attrs) = cached.clone() {
                        flush_plain(&mut plain_start, i, out);
                        let mut inner_base = base.clone();
                        if attrs.bold {
                            inner_base.bold = true;
                        }
                        if attrs.italic {
                            inner_base.italic = true;
                        }
                        if attrs.underline {
                            inner_base.underline = true;
                        }
                        if attrs.strikethrough {
                            inner_base.strikethrough = true;
                        }
                        if attrs.code {
                            inner_base.code = true;
                        }
                        if attrs.color.is_some() {
                            inner_base.color = attrs.color;
                        }
                        if attrs.highlight.is_some() {
                            inner_base.highlight = attrs.highlight;
                        }
                        if attrs.link.is_some() {
                            inner_base.link = attrs.link.clone();
                        }
                        parse_into_depth(
                            &text[label_start..label_end],
                            &inner_base,
                            out,
                            depth + 1,
                        );
                        i = attrs_end + 1;
                        continue;
                    }
                }
            }
        }
        // [label](url)
        if text[i..].starts_with('[') {
            let idx = frame_index.get_or_insert_with(|| FrameIndex::build(text));
            let first_close = next_ge(&idx.close_brackets, i + 1);
            if let Some(bpos) = next_ge(&idx.bracket_parens, i)
                && first_close == Some(bpos)
            {
                let label_start = i + 1;
                let label_end = bpos;
                let url_start = label_end + 2;
                if let Some(close_pos) = next_ge(&idx.paren_closes, url_start) {
                    let url = &text[url_start..close_pos];
                    if !url.is_empty() && !range_has_pos(&idx.whitespace, url_start, close_pos) {
                        flush_plain(&mut plain_start, i, out);
                        let mut inner_base = base.clone();
                        inner_base.link = Some(url.to_owned());
                        parse_into_depth(
                            &text[label_start..label_end],
                            &inner_base,
                            out,
                            depth + 1,
                        );
                        i = close_pos + 1;
                        continue;
                    }
                }
            }
        }
        // Delimiter pairs
        let mut matched = false;
        for (delim, mark) in [
            ("***", MarkKind::BoldItalic),
            ("**", MarkKind::Bold),
            ("~~", MarkKind::Strike),
            ("==", MarkKind::Highlight),
            ("*", MarkKind::Italic),
            ("`", MarkKind::Code),
        ] {
            if dead.contains(delim) || !text[i..].starts_with(delim) {
                continue;
            }
            let inner_start = i + delim.len();
            let close = match text[inner_start..].find(delim) {
                Some(close) => close,
                None => {
                    dead.insert(delim);
                    continue;
                }
            };
            let inner_end = inner_start + close;
            if inner_end == inner_start {
                continue;
            }
            flush_plain(&mut plain_start, i, out);
            let mut inner_base = base.clone();
            match mark {
                MarkKind::Bold => inner_base.bold = true,
                MarkKind::Italic => inner_base.italic = true,
                MarkKind::BoldItalic => {
                    inner_base.bold = true;
                    inner_base.italic = true;
                }
                MarkKind::Strike => inner_base.strikethrough = true,
                MarkKind::Highlight => inner_base.highlight = Some(NamedColor::Yellow),
                MarkKind::Code => inner_base.code = true,
            }
            if mark == MarkKind::Code {
                let mut span = inner_base.clone();
                span.text = text[inner_start..inner_end].to_owned();
                push_span(out, span);
            } else {
                parse_into_depth(&text[inner_start..inner_end], &inner_base, out, depth + 1);
            }
            i = inner_end + delim.len();
            matched = true;
            break;
        }
        if matched {
            continue;
        }
        if plain_start.is_none() {
            plain_start = Some(i);
        }
        let ch = text[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    flush_plain(&mut plain_start, text.len(), out);
}

/// Serializes one block to extended Markdown (the inverse of the
/// import parsers, for clipboard export). Colors/highlights have no
/// Markdown form and are dropped; media blocks reference their
/// attachment id (`attachment:<id>`) since the bytes live in the
/// `.templ` file, not beside the text.
pub fn block_to_markdown(block: &Block) -> String {
    let inline = spans_to_markdown(&block.content, false);
    // Clamp defensively: level from a crafted DB can be u32::MAX,
    // which would otherwise try to allocate gigabytes of indent.
    // 4 spaces per level: the importer's divisor (indent / 4),
    // so levels round-trip (2 spaces would re-import as level 0).
    let indent = "    ".repeat(block.level.min(64) as usize);
    match block.kind {
        BlockKind::Columns => {
            let cols = block.columns.as_ref().map(|v| v.len()).unwrap_or(0);
            let mut out = format!("<!-- columns:{cols} -->\n");
            if let Some(columns) = &block.columns {
                for (i, col) in columns.iter().enumerate() {
                    if i > 0 {
                        out.push_str("<!-- column -->\n");
                    }
                    for child in col.blocks() {
                        out.push_str(&block_to_markdown(child));
                        out.push('\n');
                    }
                }
            }
            out.push_str("<!-- /columns -->");
            out
        }
        BlockKind::DatabaseView => {
            let db_id = block
                .database_ref
                .as_ref()
                .map(|r| r.database_id.as_str())
                .unwrap_or("");
            format!("<!-- database:{db_id} -->")
        }
        BlockKind::Divider => "---".to_string(),
        BlockKind::Heading1
        | BlockKind::Heading2
        | BlockKind::Heading3
        | BlockKind::Heading4
        | BlockKind::Heading5
        | BlockKind::Heading6 => {
            let hashes = "#".repeat(block.kind.heading_level().unwrap_or(1) as usize);
            format!("{hashes} {inline}")
        }
        BlockKind::BulletList => format!("{indent}- {inline}"),
        BlockKind::NumberedList => format!("{indent}1. {inline}"),
        BlockKind::Todo => format!(
            "{indent}- [{}] {inline}",
            if block.checked { "x" } else { " " }
        ),
        BlockKind::Quote => inline
            .split('\n')
            .map(|line| format!("> {line}"))
            .collect::<Vec<_>>()
            .join("\n"),
        BlockKind::Callout => {
            let tag = block.callout_kind.name().to_ascii_uppercase();
            let mut out = format!("> [!{tag}]");
            for line in inline.split('\n') {
                out.push_str(&format!("\n> {line}"));
            }
            out
        }
        BlockKind::Code => {
            let lang = block.language.as_deref().unwrap_or("");
            format!("```{lang}\n{}\n```", block.plain_text())
        }
        BlockKind::Math => {
            let body = block.plain_text();
            match block.equation_label() {
                Some(label) if !body.contains("\\label{") => {
                    format!("$$\n{}\\label{{{label}}}\n$$", body.trim_end())
                }
                _ => format!("$$\n{}\n$$", body),
            }
        }
        BlockKind::Diagram => format!("```mermaid\n{}\n```", block.plain_text()),
        BlockKind::Footnote => {
            let label = block.language.as_deref().unwrap_or("?");
            format!("[^{label}]: {inline}")
        }
        BlockKind::Toggle => inline,
        BlockKind::Table => match &block.table {
            Some(table) => table_to_markdown(table),
            None => String::new(),
        },
        BlockKind::Image => {
            let alt = plain_or(&block.plain_text(), "image");
            format!(
                "![{alt}](attachment:{})",
                block.attachment_id.as_deref().unwrap_or("")
            )
        }
        BlockKind::Audio | BlockKind::Video | BlockKind::File => {
            let label = plain_or(&block.plain_text(), block.kind.name());
            format!(
                "[{label}](attachment:{})",
                block.attachment_id.as_deref().unwrap_or("")
            )
        }
        BlockKind::Paragraph => inline,
    }
}

fn plain_or(text: &str, fallback: &str) -> String {
    if text.trim().is_empty() {
        fallback.to_string()
    } else {
        text.to_string()
    }
}

fn table_to_markdown(table: &TableData) -> String {
    let mut out = String::new();
    for (r, row) in table.rows.iter().enumerate() {
        let cells: Vec<String> = row
            .iter()
            .map(|cell| spans_to_markdown(cell, true))
            .collect();
        out.push_str(&format!("| {} |\n", cells.join(" | ")));
        if r == 0 {
            let seps: Vec<&str> = (0..row.len())
                .map(|c| match table.align.get(c).copied().unwrap_or_default() {
                    CellAlign::Left => "---",
                    CellAlign::Center => ":---:",
                    CellAlign::Right => "---:",
                })
                .collect();
            out.push_str(&format!("| {} |\n", seps.join(" | ")));
        }
    }
    out.trim_end_matches('\n').to_string()
}

/// Inline spans to Markdown, applying marks outside-out
/// (link > bold/italic/strike > underline > sub/sup > code/text).
/// `escape_pipes` is for table cells. Leading/trailing whitespace
/// stays outside emphasis so `** x **` never breaks rendering.
fn spans_to_markdown(spans: &[InlineSpan], escape_pipes: bool) -> String {
    let mut out = String::new();
    for span in spans {
        out.push_str(&span_to_markdown(span, escape_pipes));
    }
    out
}

fn escape_md(text: &str, escape_pipes: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' | '`' | '*' | '_' | '[' | ']' | '~' => {
                out.push('\\');
                out.push(ch);
            }
            '|' if escape_pipes => out.push_str("\\|"),
            _ => out.push(ch),
        }
    }
    out
}

fn span_to_markdown(span: &InlineSpan, escape_pipes: bool) -> String {
    if span.text.is_empty() {
        return String::new();
    }
    // Whitespace-only spans (e.g. a bolded space from a crafted
    // file) export verbatim: the lead/trail split below would
    // underflow (`rest.len() - trail_len`) when lead+trail covers
    // the whole text.
    if span.text.trim().is_empty() {
        return span.text.clone();
    }
    // Inline math renders verbatim between $ delimiters.
    let mut core = if span.math {
        format!("${}$", span.text)
    } else if span.code {
        if span.text.contains('`') {
            format!("`` {} ``", span.text)
        } else {
            format!("`{}`", span.text)
        }
    } else {
        let lead_len = span.text.len() - span.text.trim_start().len();
        let trail_len = span.text.len() - span.text.trim_end().len();
        let lead = &span.text[..lead_len];
        let rest = &span.text[lead_len..];
        let mid = &rest[..rest.len() - trail_len];
        let trail = &rest[rest.len() - trail_len..];
        let mut wrapped = escape_md(mid, escape_pipes);
        if span.subscript {
            wrapped = format!("<sub>{wrapped}</sub>");
        }
        if span.superscript {
            wrapped = format!("<sup>{wrapped}</sup>");
        }
        if span.underline {
            wrapped = format!("<u>{wrapped}</u>");
        }
        if span.strikethrough {
            wrapped = format!("~~{wrapped}~~");
        }
        if span.italic && span.bold {
            wrapped = format!("***{wrapped}***");
        } else if span.italic {
            wrapped = format!("*{wrapped}*");
        } else if span.bold {
            wrapped = format!("**{wrapped}**");
        }
        format!("{lead}{wrapped}{trail}")
    };
    if let Some(label) = &span.footnote {
        // Canonical spans carry text == label: emit only
        // [^label]. Other text keeps its literal content —
        // never replace-all (a literal ^label in the text
        // must survive untouched).
        if core.trim() == label {
            core = format!("[^{label}]");
        } else {
            core.push_str(&format!("[^{label}]"));
        }
    }
    if let Some(url) = &span.link {
        if let LinkTarget::Wiki(title) = LinkTarget::parse(url) {
            let plain = !span.bold
                && !span.italic
                && !span.underline
                && !span.strikethrough
                && !span.subscript
                && !span.superscript
                && !span.code
                && !span.math
                && span.footnote.is_none();
            return if plain && span.text.trim() == title {
                format!("[[{title}]]")
            } else {
                format!("[[{title}|{core}]]")
            };
        }
        let text = if core.trim().is_empty() {
            url.clone()
        } else {
            core
        };
        let href = url.replace(' ', "%20").replace(')', "%29");
        return format!("[{text}]({href})");
    }
    core
}
