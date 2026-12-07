//! Extended-Markdown inline parsing: turns text like `**bold**`,
//! `==highlight==`, `[span]{color=red,bold}` and `[text](url)` into
//! canonical inline spans.

use super::spans::*;
use super::{InlineSpan, NamedColor};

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
            if !tag.is_empty()
                && let Some(rel_end) = text[i + tag.len()..].find(closing)
            {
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
                parse_into(&text[inner_start..inner_end], &inner_base, out);
                i = inner_end + closing.len();
                continue;
            }
        }
        // [^label] footnote reference
        if text[i..].starts_with("[^")
            && let Some(close) = text[i + 2..].find(']')
        {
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
        // [label]{attrs}
        if text[i..].starts_with('[')
            && let Some(b) = text[i..].find("]{")
        {
            let label_start = i + 1;
            let label_end = i + b;
            let attrs_start = label_end + 2;
            if let Some(close) = text[attrs_start..].find('}') {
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
                    parse_into(&text[label_start..label_end], &inner_base, out);
                    i = attrs_end + 1;
                    continue;
                }
            }
        }
        // [label](url)
        if text[i..].starts_with('[')
            && let Some(b) = text[i..].find("](")
        {
            let label_start = i + 1;
            let label_end = i + b;
            let url_start = label_end + 2;
            if let Some(close) = text[url_start..].find(')') {
                let url = &text[url_start..url_start + close];
                if !url.is_empty() && !url.contains(char::is_whitespace) {
                    let mut inner_base = base.clone();
                    inner_base.link = Some(url.to_owned());
                    parse_into(&text[label_start..label_end], &inner_base, out);
                    i = url_start + close + 1;
                    continue;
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
            if !text[i..].starts_with(delim) {
                continue;
            }
            let inner_start = i + delim.len();
            let Some(close) = text[inner_start..].find(delim) else {
                continue;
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
                parse_into(&text[inner_start..inner_end], &inner_base, out);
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
