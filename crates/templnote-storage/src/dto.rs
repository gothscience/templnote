//! Canonical DTOs exchanged between storage and callers (GUI/MCP),
//! plus their conversions to/from the editor-core model.

use super::{Result, StorageError};
use editor_core::{
    Block, BlockKind, CalloutKind, CellAlign, InlineSpan, NamedColor, TableData,
};
use serde::{Deserialize, Serialize};

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SegmentDto {
    pub text: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub bold: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub italic: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub underline: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub strikethrough: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub code: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highlight: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footnote: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub subscript: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub superscript: bool,
    /// Inline math (`$…$`); text holds the inner source.
    #[serde(default, skip_serializing_if = "is_false")]
    pub math: bool,
}

impl SegmentDto {
    pub fn to_span(&self) -> Result<InlineSpan> {
        Ok(InlineSpan {
            text: self.text.clone(),
            bold: self.bold,
            italic: self.italic,
            underline: self.underline,
            strikethrough: self.strikethrough,
            code: self.code,
            color: match &self.color {
                Some(name) => Some(
                    NamedColor::from_name(name)
                        .ok_or_else(|| StorageError::InvalidColor(name.clone()))?,
                ),
                None => None,
            },
            highlight: match &self.highlight {
                Some(name) => Some(
                    NamedColor::from_name(name)
                        .ok_or_else(|| StorageError::InvalidColor(name.clone()))?,
                ),
                None => None,
            },
            link: self.link.clone(),
            footnote: self.footnote.clone(),
            subscript: self.subscript,
            superscript: self.superscript,
            math: self.math,
        })
    }
}

impl From<&InlineSpan> for SegmentDto {
    fn from(span: &InlineSpan) -> Self {
        Self {
            text: span.text.clone(),
            bold: span.bold,
            italic: span.italic,
            underline: span.underline,
            strikethrough: span.strikethrough,
            code: span.code,
            color: span.color.map(|c| c.name().to_owned()),
            highlight: span.highlight.map(|c| c.name().to_owned()),
            link: span.link.clone(),
            footnote: span.footnote.clone(),
            subscript: span.subscript,
            superscript: span.superscript,
            math: span.math,
        }
    }
}

/// Structured grid payload for Table blocks (stored as JSON).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TableDataDto {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub align: Vec<String>,
    pub rows: Vec<Vec<Vec<SegmentDto>>>,
}

impl TableDataDto {
    pub fn to_table(&self) -> Result<TableData> {
        let mut rows = Vec::with_capacity(self.rows.len());
        for row in &self.rows {
            let mut out_row = Vec::with_capacity(row.len());
            for cell in row {
                let mut spans = Vec::with_capacity(cell.len());
                for segment in cell {
                    spans.push(segment.to_span()?);
                }
                out_row.push(spans);
            }
            rows.push(out_row);
        }
        // Truncate `align` to the longest row: entries beyond
        // the widest row have no cells, and `normalized()` would
        // otherwise pad every row to `align.len()` — a crafted
        // file with 500k align strings amplifies ~4 MB of JSON
        // into gigabytes of empty cells on load.
        let max_row_len = rows.iter().map(|r| r.len()).max().unwrap_or(0);
        Ok(TableData {
            align: self
                .align
                .iter()
                .take(max_row_len)
                .map(|a| CellAlign::from_name(a))
                .collect(),
            rows,
        }
        .normalized())
    }

    pub fn from_table(table: &TableData) -> Self {
        Self {
            align: table.align.iter().map(|a| a.name().to_owned()).collect(),
            rows: table
                .rows
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|cell| cell.iter().map(SegmentDto::from).collect())
                        .collect()
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlockDto {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub level: u32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub checked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment_id: Option<String>,
    /// Structured grid for Table blocks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<TableDataDto>,
    /// Alert variant for Callout blocks (`note` when None).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callout: Option<String>,
    /// Collapsed state for Toggle blocks.
    #[serde(default, skip_serializing_if = "is_false")]
    pub collapsed: bool,
    pub content: Vec<SegmentDto>,
}

impl BlockDto {
    pub fn to_block(&self) -> Result<Block> {
        let kind = BlockKind::from_name(&self.kind, self.level)
            .ok_or_else(|| StorageError::InvalidBlockType(self.kind.clone()))?;
        let (level, checked, language) = if kind.heading_level().is_some() {
            (0, false, None)
        } else {
            (
                // Clamp untrusted level (crafted DB rows can carry
                // u32::MAX via a -1 cast at the storage layer):
                // interactive indent caps far below this; 64 keeps
                // markdown import compatibility.
                self.level.min(64),
                self.checked && kind == BlockKind::Todo,
                if matches!(
                    kind,
                    BlockKind::Code
                        | BlockKind::Diagram
                        | BlockKind::Footnote
                        | BlockKind::Math
                ) {
                    self.language.clone()
                } else {
                    None
                },
            )
        };
        let mut content = Vec::with_capacity(self.content.len());
        for segment in &self.content {
            content.push(segment.to_span()?);
        }
        let attachment_id = if matches!(
            kind,
            BlockKind::Image | BlockKind::Audio | BlockKind::Video | BlockKind::File
        ) {
            self.attachment_id.clone()
        } else {
            None
        };
        let table = match (&self.table, kind) {
            (Some(dto), BlockKind::Table) => Some(dto.to_table()?),
            _ => None,
        };
        let callout_kind = self
            .callout
            .as_deref()
            .and_then(CalloutKind::from_name)
            .unwrap_or_default();
        Ok(Block {
            id: self.id.clone(),
            kind,
            level,
            checked,
            language,
            attachment_id,
            table,
            callout_kind,
            collapsed: self.collapsed,
            content,
        })
    }

    pub fn plain_text(&self) -> String {
        if let Some(table) = &self.table {
            return table
                .rows
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|cell| cell.iter().map(|s| s.text.as_str()).collect::<String>())
                        .collect::<Vec<_>>()
                        .join(" | ")
                })
                .collect::<Vec<_>>()
                .join("\n");
        }
        self.content.iter().map(|s| s.text.as_str()).collect()
    }
}

/// One changed block plus its ordering position within the page.
#[derive(Debug, Clone)]
pub struct BlockUpsert {
    pub block: BlockDto,
    pub pos: f64,
}

pub fn block_to_dto(block: &Block) -> BlockDto {
    BlockDto {
        id: block.id.clone(),
        kind: block.kind.name().to_owned(),
        level: block.kind.heading_level().unwrap_or(block.level),
        checked: block.kind == BlockKind::Todo && block.checked,
        language: if matches!(
            block.kind,
            BlockKind::Code | BlockKind::Diagram | BlockKind::Footnote | BlockKind::Math
        ) {
            block.language.clone()
        } else {
            None
        },
        attachment_id: if matches!(
            block.kind,
            BlockKind::Image | BlockKind::Audio | BlockKind::Video | BlockKind::File
        ) {
            block.attachment_id.clone()
        } else {
            None
        },
        table: if block.kind == BlockKind::Table {
            block.table.as_ref().map(TableDataDto::from_table)
        } else {
            None
        },
        callout: if block.kind == BlockKind::Callout {
            Some(block.callout_kind.name().to_owned())
        } else {
            None
        },
        collapsed: block.collapsed,
        content: block.content.iter().map(SegmentDto::from).collect(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PropertyDef {
    pub id: String,
    pub name: String,
    /// title | text | number | select | checkbox | date
    pub kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DatabaseDto {
    pub id: String,
    pub page_id: String,
    pub title: String,
    pub schema: Vec<PropertyDef>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RowDto {
    pub page_id: String,
    pub parent_id: Option<String>,
    pub title: String,
    pub properties: std::collections::BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PageSummary {
    pub id: String,
    pub parent_id: Option<String>,
    pub title: String,
    pub archived: bool,
    pub favorite: bool,
    pub revision: u64,
    pub updated_at: i64,
    pub block_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct PageData {
    pub id: String,
    pub parent_id: Option<String>,
    pub title: String,
    pub revision: u64,
    pub blocks: Vec<BlockDto>,
}

/// Resolves a user-supplied location to a database file: paths ending
/// in `.db`/`.templ` are taken as the file itself, anything else is
/// treated as a directory containing `Untitled.templ`.
#[derive(Debug, Clone, Serialize)]
pub struct AttachmentSummary {
    pub id: String,
    pub filename: String,
    pub mime: String,
    pub size: i64,
    pub sha256: String,
}

#[derive(Debug, Clone)]
pub struct AttachmentData {
    pub id: String,
    pub filename: String,
    pub mime: String,
    pub size: i64,
    pub data: Vec<u8>,
}
