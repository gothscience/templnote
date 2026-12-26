//! Markdown (.md/.txt) import into canonical `.templ` documents.

use super::{BlockDto, Result, SegmentDto, StorageError, TableDataDto, Workspace};
use editor_core::generate_id;
use std::path::{Path, PathBuf};

/// Parses Markdown into canonical DTOs, expanding `<!-- columns:N
/// -->` marker groups (from column export) into Columns blocks
/// with one child list per column.
pub fn parse_markdown_document(text: &str) -> Vec<BlockDto> {
    let mut out: Vec<BlockDto> = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("<!-- columns:") {
        out.extend(parse_markdown_inner(&rest[..start]));
        let after = &rest[start + "<!-- columns:".len()..];
        let Some(gt) = after.find("-->") else {
            out.extend(parse_markdown_inner(&rest[start..]));
            return out;
        };
        let count: usize = after[..gt]
            .trim()
            .trim_end_matches(':')
            .parse()
            .unwrap_or(2);
        let body_and_rest = &after[gt + 3..];
        let Some(end) = body_and_rest.find("<!-- /columns -->") else {
            out.extend(parse_markdown_inner(&rest[start..]));
            return out;
        };
        let body = &body_and_rest[..end];
        let count = count.clamp(2, 5);
        let mut cols: Vec<Vec<BlockDto>> = body
            .split("<!-- column -->")
            .map(parse_markdown_inner)
            .collect();
        while cols.len() < count {
            cols.push(Vec::new());
        }
        cols.truncate(count);
        out.push(BlockDto {
            id: generate_id(),
            kind: "columns".into(),
            level: 0,
            checked: false,
            language: None,
            attachment_id: None,
            table: None,
            callout: None,
            collapsed: false,
            align: None,
            font: None,
            parent_id: None,
            column: 0,
            columns: Some(cols),
            column_weights: vec![1.0; count],
            database_ref: None,
            content: Vec::new(),
        });
        rest = &body_and_rest[end + "<!-- /columns -->".len()..];
    }
    out.extend(parse_markdown_inner(rest));
    out
}

fn parse_markdown_inner(text: &str) -> Vec<BlockDto> {
    fn make(
        kind: &str,
        level: u32,
        checked: bool,
        language: Option<String>,
        content: Option<&str>,
    ) -> BlockDto {
        BlockDto {
            id: generate_id(),
            kind: kind.to_owned(),
            level,
            checked,
            language,
            attachment_id: None,
            table: None,
            callout: None,
            collapsed: false,
            align: None,
            font: None,
            parent_id: None,
            column: 0,
            columns: None,
            column_weights: Vec::new(),
            database_ref: None,
            content: match content {
                Some(text) => editor_core::parse_inline_markdown(text)
                    .iter()
                    .map(SegmentDto::from)
                    .collect(),
                None => Vec::new(),
            },
        }
    }

    fn math_block(body: Vec<String>) -> BlockDto {
        let text = body.join("\n");
        let language = editor_core::math_label(&text).map(|label| format!("eq:{label}"));
        BlockDto {
            id: generate_id(),
            kind: "math".into(),
            level: 0,
            checked: false,
            language,
            attachment_id: None,
            table: None,
            callout: None,
            collapsed: false,
            align: None,
            font: None,
            parent_id: None,
            column: 0,
            columns: None,
            column_weights: Vec::new(),
            database_ref: None,
            content: if text.is_empty() {
                Vec::new()
            } else {
                vec![SegmentDto {
                    text,
                    ..Default::default()
                }]
            },
        }
    }

    let mut blocks = Vec::new();
    let mut code: Option<(Option<String>, Vec<String>)> = None;
    let mut math: Option<Vec<String>> = None;
    let mut toggle_depth: u32 = 0;
    let mut lines_iter = text.lines().peekable();
    while let Some(line) = lines_iter.next() {
        if let Some(lines) = &mut math {
            if line.trim() == "$$" {
                blocks.push(math_block(std::mem::take(lines)));
                math = None;
            } else {
                lines.push(line.to_owned());
            }
            continue;
        }
        if let Some((language, lines)) = &mut code {
            if line.trim_start().starts_with("```") {
                let language = language.take();
                let body = std::mem::take(lines);
                let is_mermaid = language.as_deref() == Some("mermaid");
                blocks.push(BlockDto {
                    id: generate_id(),
                    kind: if is_mermaid {
                        "diagram".into()
                    } else {
                        "code".into()
                    },
                    level: 0,
                    checked: false,
                    language,
                    attachment_id: None,
                    table: None,
                    callout: None,
                    collapsed: false,
                    align: None,
                    font: None,
                    parent_id: None,
                    column: 0,
                    columns: None,
                    column_weights: Vec::new(),
            database_ref: None,
                    content: if body.is_empty() {
                        Vec::new()
                    } else {
                        vec![SegmentDto {
                            text: body.join("\n"),
                            ..Default::default()
                        }]
                    },
                });
                code = None;
            } else {
                lines.push(line.to_owned());
            }
            continue;
        }
        let indent_spaces = line.len() - line.trim_start().len();
        let level = (indent_spaces / 4) as u32 + toggle_depth;
        let content = line.trim_start();
        if content.starts_with("<details") {
            continue;
        }
        if content.trim() == "</details>" {
            toggle_depth = 0;
            continue;
        }
        if let Some(title) = content
            .strip_prefix("<summary>")
            .and_then(|r| r.strip_suffix("</summary>"))
        {
            blocks.push(make("toggle", level, false, None, Some(title.trim())));
            toggle_depth = 1;
            continue;
        }
        if content.trim() == "$$" {
            math = Some(Vec::new());
            continue;
        }
        if content.trim().starts_with("$$")
            && content.trim().ends_with("$$")
            && content.trim().len() > 4
        {
            let inner = content.trim()[2..content.trim().len() - 2].trim();
            blocks.push(math_block(vec![inner.to_owned()]));
            continue;
        }
        if let Some(rest) = content.strip_prefix("```") {
            let language = rest.trim();
            code = Some((
                if language.is_empty() {
                    None
                } else {
                    Some(language.to_owned())
                },
                Vec::new(),
            ));
            continue;
        }
        if content.trim().is_empty() {
            continue;
        }
        let trimmed = content.trim();
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            blocks.push(make("divider", 0, false, None, None));
        } else if let Some(rest) = content.strip_prefix("###### ") {
            blocks.push(make("heading", 6, false, None, Some(rest)));
        } else if let Some(rest) = content.strip_prefix("##### ") {
            blocks.push(make("heading", 5, false, None, Some(rest)));
        } else if let Some(rest) = content.strip_prefix("#### ") {
            blocks.push(make("heading", 4, false, None, Some(rest)));
        } else if let Some(rest) = content.strip_prefix("### ") {
            blocks.push(make("heading", 3, false, None, Some(rest)));
        } else if let Some(rest) = content.strip_prefix("## ") {
            blocks.push(make("heading", 2, false, None, Some(rest)));
        } else if let Some(rest) = content.strip_prefix("# ") {
            blocks.push(make("heading", 1, false, None, Some(rest)));
        } else if let Some(rest) = content
            .strip_prefix("- [ ] ")
            .or_else(|| content.strip_prefix("* [ ] "))
        {
            blocks.push(make("todo", level, false, None, Some(rest)));
        } else if let Some(rest) = content
            .strip_prefix("- [x] ")
            .or_else(|| content.strip_prefix("- [X] "))
            .or_else(|| content.strip_prefix("* [x] "))
            .or_else(|| content.strip_prefix("* [X] "))
        {
            blocks.push(make("todo", level, true, None, Some(rest)));
        } else if let Some(rest) = content
            .strip_prefix("- ")
            .or_else(|| content.strip_prefix("* "))
        {
            blocks.push(make("bulleted_list_item", level, false, None, Some(rest)));
        } else if let Some((variant, rest)) = callout_variant(content) {
            let mut dto = make("callout", level, false, None, Some(rest));
            dto.callout = Some(variant.to_string());
            blocks.push(dto);
        } else if let Some(rest) = content.strip_prefix("> ") {
            blocks.push(make("quote", level, false, None, Some(rest)));
        } else if let Some((label, rest)) = footnote_def(content) {
            blocks.push(make("footnote", 0, false, Some(label), Some(rest)));
        } else if let Some(rest) = numbered_rest(content) {
            blocks.push(make("numbered_list_item", level, false, None, Some(rest)));
        } else if content.contains('|')
            && content.matches('|').count() <= 66
            && lines_iter
                .peek()
                .and_then(|n| delimiter_alignments(n))
                .is_some_and(|a| {
                    !a.is_empty() && a.len() <= 64 && split_pipe_row(content).len() == a.len()
                })
        {
            let align = delimiter_alignments(lines_iter.peek().unwrap()).unwrap();
            lines_iter.next(); // consume delimiter row
            let cols = align.len();
            let mut rows: Vec<Vec<String>> = vec![split_pipe_row(content)];
            while let Some(nl) = lines_iter.peek() {
                if rows.len() >= 512 {
                    break;
                }
                let t = nl.trim();
                if t.is_empty() || !t.contains('|') {
                    break;
                }
                let mut cells = split_pipe_row(t);
                cells.resize(cols, String::new());
                cells.truncate(cols);
                rows.push(cells);
                lines_iter.next();
            }
            blocks.push(BlockDto {
                id: generate_id(),
                kind: "table".into(),
                level: 0,
                checked: false,
                language: None,
                attachment_id: None,
                table: Some(TableDataDto {
                    align,
                    rows: rows
                        .into_iter()
                        .map(|row| {
                            row.into_iter()
                                .map(|cell| {
                                    editor_core::parse_inline_markdown(cell.trim())
                                        .iter()
                                        .map(SegmentDto::from)
                                        .collect()
                                })
                                .collect()
                        })
                        .collect(),
                }),
                callout: None,
                collapsed: false,
                align: None,
                font: None,
                parent_id: None,
                column: 0,
                columns: None,
                column_weights: Vec::new(),
            database_ref: None,
                content: Vec::new(),
            });
        } else {
            blocks.push(make("paragraph", level, false, None, Some(content)));
        }
    }
    if let Some(lines) = math {
        blocks.push(math_block(lines));
    }
    if let Some((language, lines)) = code {
        let is_mermaid = language.as_deref() == Some("mermaid");
        blocks.push(BlockDto {
            id: generate_id(),
            kind: if is_mermaid {
                "diagram".into()
            } else {
                "code".into()
            },
            level: 0,
            checked: false,
            language,
            attachment_id: None,
            table: None,
            callout: None,
            collapsed: false,
            align: None,
            font: None,
            parent_id: None,
            column: 0,
            columns: None,
            column_weights: Vec::new(),
            database_ref: None,
            content: if lines.is_empty() {
                Vec::new()
            } else {
                vec![SegmentDto {
                    text: lines.join("\n"),
                    ..Default::default()
                }]
            },
        });
    }
    blocks
}

/// Splits a pipe-table row into cells, honouring `\|` escapes and
/// optional leading/trailing pipes.
fn split_pipe_row(line: &str) -> Vec<String> {
    let mut cells: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek() == Some(&'|') {
            chars.next();
            cur.push('|');
        } else if ch == '|' {
            cells.push(std::mem::take(&mut cur));
        } else {
            cur.push(ch);
        }
    }
    cells.push(cur);
    let trimmed = line.trim();
    if trimmed.starts_with('|') && cells.first().is_some_and(|c| c.trim().is_empty()) {
        cells.remove(0);
    }
    if trimmed.ends_with('|') && cells.last().is_some_and(|c| c.trim().is_empty()) {
        cells.pop();
    }
    cells
}

/// Parses a table delimiter row (`| :--- | ---: |`) into alignment
/// names, or None when the line is not a valid delimiter row.
fn delimiter_alignments(line: &str) -> Option<Vec<String>> {
    if line.matches('|').count() > 66 {
        return None;
    }
    if !line.contains('-') {
        return None;
    }
    let cells = split_pipe_row(line);
    if cells.is_empty() {
        return None;
    }
    let mut align = Vec::with_capacity(cells.len());
    for cell in &cells {
        let t = cell.trim();
        if t.is_empty() || !t.chars().all(|c| c == '-' || c == ':') || !t.contains('-') {
            return None;
        }
        align.push(
            if t.starts_with(':') && t.ends_with(':') && t.len() > 1 {
                "center"
            } else if t.ends_with(':') {
                "right"
            } else {
                "left"
            }
            .to_string(),
        );
    }
    Some(align)
}

/// GitHub alert prefix (`> [!warning] `) -> (variant, rest).
fn callout_variant(content: &str) -> Option<(&'static str, &str)> {
    for variant in ["note", "warning", "tip", "important", "caution"] {
        let prefix = format!("> [!{variant}] ");
        if let Some(rest) = content.strip_prefix(&prefix) {
            // `variant` is already a &'static str literal — return
            // it directly instead of leaking a boxed copy per call.
            return Some((variant, rest));
        }
    }
    None
}

/// Footnote definition (`[^label]: text`) -> (label, rest).
fn footnote_def(content: &str) -> Option<(String, &str)> {
    let rest = content.strip_prefix("[^")?;
    let close = rest.find("]:")?;
    let label = &rest[..close];
    if label.is_empty() || label.chars().any(|c| c.is_whitespace()) {
        return None;
    }
    Some((label.to_owned(), rest[close + 2..].trim_start()))
}

fn numbered_rest(content: &str) -> Option<&str> {
    let digits_end = content.find(|c: char| !c.is_ascii_digit())?;
    if digits_end == 0 {
        return None;
    }
    let rest = &content[digits_end..];
    rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") "))
}

/// Imports a `.md`/`.txt` file: parses it and creates a new `.templ`
/// document (SQLite workspace with one page) in `dest_dir`, leaving the
/// source file untouched. Returns the `.templ` path.
pub fn import_markdown_file(src: &Path, dest_dir: &Path) -> Result<PathBuf> {
    // Bounded read: an unbounded fs::read on a FIFO/device or a
    // multi-GB file would allocate until OOM.
    const MAX_IMPORT_BYTES: u64 = 64 * 1024 * 1024;
    let mut bytes = Vec::new();
    {
        use std::io::Read;
        let mut file = std::fs::File::open(src)?;
        file.by_ref()
            .take(MAX_IMPORT_BYTES + 1)
            .read_to_end(&mut bytes)?;
    }
    if bytes.len() as u64 > MAX_IMPORT_BYTES {
        return Err(StorageError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "markdown import exceeds 64 MiB limit",
        )));
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let blocks = parse_markdown_document(&text);
    let stem = src
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("document")
        .to_owned();
    std::fs::create_dir_all(dest_dir)?;
    let mut dest = dest_dir.join(format!("{stem}.templ"));
    let mut counter = 2u32;
    while dest.symlink_metadata().is_ok() {
        dest = dest_dir.join(format!("{stem}-{counter}.templ"));
        counter += 1;
    }
    let mut workspace = Workspace::open(&dest)?;
    let page = workspace.create_page(&stem)?;
    workspace.save_blocks(&page.id, &blocks, Some(1))?;
    Ok(dest)
}
