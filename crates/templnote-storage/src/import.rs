//! Markdown (.md/.txt) import into canonical `.templ` documents.

use super::{BlockDto, Result, SegmentDto, Workspace};
use editor_core::generate_id;
use std::path::{Path, PathBuf};

pub fn parse_markdown_document(text: &str) -> Vec<BlockDto> {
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
            content: match content {
                Some(text) => editor_core::parse_inline_markdown(text)
                    .iter()
                    .map(SegmentDto::from)
                    .collect(),
                None => Vec::new(),
            },
        }
    }

    let mut blocks = Vec::new();
    let mut code: Option<(Option<String>, Vec<String>)> = None;
    for line in text.lines() {
        if let Some((language, lines)) = &mut code {
            if line.trim_start().starts_with("```") {
                let language = language.take();
                let body = std::mem::take(lines);
                blocks.push(BlockDto {
                    id: generate_id(),
                    kind: "code".into(),
                    level: 0,
                    checked: false,
                    language,
                    attachment_id: None,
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
        let level = (indent_spaces / 4) as u32;
        let content = line.trim_start();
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
        } else if let Some(rest) = content
            .strip_prefix("> [!note] ")
            .or_else(|| content.strip_prefix("> [!warning] "))
            .or_else(|| content.strip_prefix("> [!tip] "))
            .or_else(|| content.strip_prefix("> [!important] "))
            .or_else(|| content.strip_prefix("> [!caution] "))
        {
            blocks.push(make("callout", level, false, None, Some(rest)));
        } else if let Some(rest) = content.strip_prefix("> ") {
            blocks.push(make("quote", level, false, None, Some(rest)));
        } else if let Some(rest) = numbered_rest(content) {
            blocks.push(make("numbered_list_item", level, false, None, Some(rest)));
        } else {
            blocks.push(make("paragraph", level, false, None, Some(content)));
        }
    }
    if let Some((language, lines)) = code {
        blocks.push(BlockDto {
            id: generate_id(),
            kind: "code".into(),
            level: 0,
            checked: false,
            language,
            attachment_id: None,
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
    let bytes = std::fs::read(src)?;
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
    while dest.exists() {
        dest = dest_dir.join(format!("{stem}-{counter}.templ"));
        counter += 1;
    }
    let mut workspace = Workspace::open(&dest)?;
    let page = workspace.create_page(&stem)?;
    workspace.save_blocks(&page.id, &blocks, Some(1))?;
    Ok(dest)
}
