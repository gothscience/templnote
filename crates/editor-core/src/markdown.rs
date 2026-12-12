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

fn parse_into_depth(
    text: &str,
    base: &InlineSpan,
    out: &mut Vec<InlineSpan>,
    depth: u32,
) {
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
    let mut dead_brace = false;
    let mut dead_paren = false;
    let mut i = 0usize;
    while i < text.len() {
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
                        parse_into_depth(&text[inner_start..inner_end], &inner_base, out, depth + 1);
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
        if text[i..].starts_with("[[") && !dead.contains("]]") {
            match text[i + 2..].find("]]") {
                Some(rel_end) => {
                    let inner = &text[i + 2..i + 2 + rel_end];
                    let (target, label) = match inner.split_once('|') {
                        Some((t, l)) => (t.trim(), l),
                        None => (inner.trim(), inner.trim()),
                    };
                    if !target.is_empty() && !label.is_empty() {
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
                        i += 2 + rel_end + 2;
                        continue;
                    }
                }
                None => {
                    dead.insert("]]");
                }
            }
        }
        // $…$ inline math (single-line, non-empty, no edge spaces).
        if text[i..].starts_with('$') && !text[i..].starts_with("$$") && !dead.contains("$") {
            match text[i + 1..].find('$') {
                Some(rel_close) => {
                    let inner = &text[i + 1..i + 1 + rel_close];
                    if !inner.is_empty()
                        && !inner.contains('\n')
                        && !inner.starts_with(char::is_whitespace)
                        && !inner.ends_with(char::is_whitespace)
                    {
                        let mut span = base.clone();
                        span.text = inner.to_owned();
                        span.math = true;
                        span.code = false;
                        push_span(out, span);
                        i += 1 + rel_close + 1;
                        continue;
                    }
                }
                None => {
                    dead.insert("$");
                }
            }
        }
        // [^label] footnote reference
        if text[i..].starts_with("[^") && !dead.contains("]") {
            match text[i + 2..].find(']') {
                Some(close) => {
                    let label = &text[i + 2..i + 2 + close];
                    if !label.is_empty() && !label.chars().any(|c| c.is_whitespace() || c == '[') {
                        let mut span = base.clone();
                        span.text = label.to_owned();
                        span.footnote = Some(label.to_owned());
                        push_span(out, span);
                        i += 2 + close + 1;
                        continue;
                    }
                }
                None => {
                    dead.insert("]");
                }
            }
        }
        // [label]{attrs}
        if text[i..].starts_with('[') && !dead.contains("]{") {
            match text[i..].find("]{") {
                Some(b) => {
                    let label_start = i + 1;
                    let label_end = i + b;
                    let attrs_start = label_end + 2;
                    if !dead_brace {
                        match text[attrs_start..].find('}') {
                            Some(close) => {
                                let attrs_end = attrs_start + close;
                                if let Some(attrs) = parse_span_attrs(&text[attrs_start..attrs_end]) {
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
                            None => {
                                dead_brace = true;
                            }
                        }
                    }
                }
                None => {
                    dead.insert("]{");
                }
            }
        }
        // [label](url)
        if text[i..].starts_with('[') && !dead.contains("](") {
            match text[i..].find("](") {
                Some(b) => {
                    let label_start = i + 1;
                    let label_end = i + b;
                    let url_start = label_end + 2;
                    if !dead_paren {
                        match text[url_start..].find(')') {
                            Some(close) => {
                                let url = &text[url_start..url_start + close];
                                if !url.is_empty() && !url.contains(char::is_whitespace) {
                                    let mut inner_base = base.clone();
                                    inner_base.link = Some(url.to_owned());
                                    parse_into_depth(
                                        &text[label_start..label_end],
                                        &inner_base,
                                        out,
                                        depth + 1,
                                    );
                                    i = url_start + close + 1;
                                    continue;
                                }
                            }
                            None => {
                                dead_paren = true;
                            }
                        }
                    }
                }
                None => {
                    dead.insert("](");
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
        let ch = text[i..].chars().next().unwrap();
        let mut span = base.clone();
        span.text = ch.to_string();
        push_span(out, span);
        i += ch.len_utf8();
    }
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
    let indent = "  ".repeat(block.level.min(64) as usize);
    match block.kind {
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
        core.push_str(&format!("^{label}"));
        // footnote reference syntax is [^label] appended to the text
        core = core.replace(&format!("^{label}"), &format!("[^{label}]"));
    }
    if let Some(url) = &span.link {
        if let LinkTarget::Wiki(title) = LinkTarget::parse(url) {
            return if core.trim() == title {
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
