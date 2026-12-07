//! Canonical DTOs exchanged between storage and callers (GUI/MCP),
//! plus their conversions to/from the editor-core model.

use super::{Result, StorageError};
use editor_core::{Block, BlockKind, Document, InlineSpan, NamedColor};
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
                self.level,
                self.checked && kind == BlockKind::Todo,
                if kind == BlockKind::Code {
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
        Ok(Block {
            id: self.id.clone(),
            kind,
            level,
            checked,
            language,
            attachment_id,
            content,
        })
    }

    pub fn plain_text(&self) -> String {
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
        language: if block.kind == BlockKind::Code {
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
        content: block.content.iter().map(SegmentDto::from).collect(),
    }
}

pub fn document_to_block_dtos(doc: &Document) -> Vec<BlockDto> {
    doc.blocks().iter().map(block_to_dto).collect()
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
    pub sha256: String,
    pub data: Vec<u8>,
}
