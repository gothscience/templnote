//! Canonical DTOs exchanged between storage and callers (GUI/MCP),
//! plus their conversions to/from the editor-core model.

use super::{Result, StorageError};
use editor_core::{
    Block, BlockAlign, BlockKind, CalloutKind, CellAlign, DatabaseRef, InlineSpan, NamedColor,
    TableData,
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
        // Truncate `align` to the header row width: entries
        // beyond it have no cells, and `normalized()` derives
        // the column count from the header — a crafted file
        // with 500k align strings must not amplify into
        // gigabytes of empty cells on load.
        let max_row_len = rows.first().map(|r| r.len()).unwrap_or(0);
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

/// Target reference stored on `database_view` blocks (JSON column).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseRefDto {
    pub database_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_id: Option<String>,
}

impl From<&DatabaseRef> for DatabaseRefDto {
    fn from(r: &DatabaseRef) -> Self {
        Self {
            database_id: r.database_id.clone(),
            view_id: r.view_id.clone(),
        }
    }
}

impl DatabaseRefDto {
    pub fn to_ref(&self) -> DatabaseRef {
        DatabaseRef {
            database_id: self.database_id.clone(),
            view_id: self.view_id.clone(),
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
    /// Paragraph alignment ("left" when absent/None).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
    /// Per-block font family override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    /// Parent Columns block id (storage flattening only; tree
    /// consumers use `columns` nesting instead).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    /// Column index within the parent Columns block (0 = first).
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub column: u32,
    /// Child documents for Columns blocks: one DTO list per column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub columns: Option<Vec<Vec<BlockDto>>>,
    /// Relative column widths for Columns blocks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub column_weights: Vec<f32>,
    /// Target database reference for `database_view` blocks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database_ref: Option<DatabaseRefDto>,
    pub content: Vec<SegmentDto>,
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

impl BlockDto {
    pub fn to_block(&self) -> Result<Block> {
        self.to_block_nested(false)
    }

    fn to_block_nested(&self, nested: bool) -> Result<Block> {
        let mut kind = BlockKind::from_name(&self.kind, self.level)
            .ok_or_else(|| StorageError::InvalidBlockType(self.kind.clone()))?;
        // Columns never nest: a Columns DTO inside a column
        // degrades to a plain paragraph of its own content.
        if nested && kind == BlockKind::Columns {
            kind = BlockKind::Paragraph;
        }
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
                    BlockKind::Code | BlockKind::Diagram | BlockKind::Footnote | BlockKind::Math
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
        let (columns, column_weights) = if kind == BlockKind::Columns {
            let cols: Vec<editor_core::Document> = self
                .columns
                .as_ref()
                .map(|columns| {
                    columns
                        .iter()
                        .map(|col| {
                            let blocks: Result<Vec<Block>> =
                                col.iter().map(|d| d.to_block_nested(true)).collect();
                            blocks.map(editor_core::Document::from_blocks)
                        })
                        .collect::<Result<Vec<_>>>()
                })
                .transpose()?
                .unwrap_or_default();
            let mut weights: Vec<f32> = self
                .column_weights
                .iter()
                .map(|w| if w.is_finite() && *w > 0.0 { *w } else { 1.0 })
                .collect();
            weights.truncate(cols.len());
            while weights.len() < cols.len() {
                weights.push(1.0);
            }
            (Some(cols), weights)
        } else {
            (None, Vec::new())
        };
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
            align: self
                .align
                .as_deref()
                .and_then(BlockAlign::from_name)
                .unwrap_or_default(),
            font: self
                .font
                .as_ref()
                .map(|f| f.trim().to_string())
                .filter(|f| !f.is_empty() && f.chars().count() <= 128),
            columns,
            column_weights,
            database_ref: if kind == BlockKind::DatabaseView {
                self.database_ref.as_ref().map(DatabaseRefDto::to_ref)
            } else {
                None
            },
            content,
        })
    }

    pub fn plain_text(&self) -> String {
        if let Some(columns) = &self.columns {
            let mut parts: Vec<String> = Vec::new();
            for col in columns {
                for child in col {
                    parts.push(child.plain_text());
                }
            }
            return parts.join("\n");
        }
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
        align: (block.align != BlockAlign::Left).then(|| block.align.name().to_owned()),
        font: block.font.clone(),
        parent_id: None,
        column: 0,
        columns: if block.kind == BlockKind::Columns {
            block.columns.as_ref().map(|cols| {
                cols.iter()
                    .map(|doc| doc.blocks().iter().map(block_to_dto).collect())
                    .collect()
            })
        } else {
            None
        },
        column_weights: if block.kind == BlockKind::Columns {
            block.column_weights.clone()
        } else {
            Vec::new()
        },
        database_ref: if block.kind == BlockKind::DatabaseView {
            block.database_ref.as_ref().map(DatabaseRefDto::from)
        } else {
            None
        },
        content: if block.kind == BlockKind::Columns {
            Vec::new()
        } else {
            block.content.iter().map(SegmentDto::from).collect()
        },
    }
}

/// Supported database property kinds.
pub const VALID_PROPERTY_KINDS: &[&str] = &[
    "title",
    "text",
    "number",
    "select",
    "multi_select",
    "status",
    "checkbox",
    "date",
    "url",
    "phone",
    "email",
    "auto_id",
    "files",
    "relation",
    "created_time",
    "updated_time",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PropertyDef {
    pub id: String,
    pub name: String,
    /// title | text | number | select | multi_select | status | checkbox | date | url | phone | email | auto_id | files | relation | created_time | updated_time
    pub kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// Optional target database id for `relation` properties.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_database_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatabaseViewKind {
    #[default]
    Table,
    Board,
    Calendar,
}

impl DatabaseViewKind {
    pub fn name(&self) -> &'static str {
        match self {
            DatabaseViewKind::Table => "table",
            DatabaseViewKind::Board => "board",
            DatabaseViewKind::Calendar => "calendar",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "table" => Some(DatabaseViewKind::Table),
            "board" | "kanban" => Some(DatabaseViewKind::Board),
            "calendar" => Some(DatabaseViewKind::Calendar),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterOp {
    Eq,
    Neq,
    Contains,
    NotContains,
    Gt,
    Gte,
    Lt,
    Lte,
    IsEmpty,
    IsNotEmpty,
    IsTrue,
    IsFalse,
    Includes,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PropertyFilter {
    pub property_id: String,
    pub op: FilterOp,
    #[serde(default)]
    pub value: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PropertySort {
    pub property_id: String,
    #[serde(default)]
    pub desc: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DatabaseViewConfig {
    #[serde(default)]
    pub filters: Vec<PropertyFilter>,
    #[serde(default)]
    pub sorts: Vec<PropertySort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_property_id: Option<String>,
    #[serde(default)]
    pub hidden_properties: Vec<String>,
    #[serde(default)]
    pub property_order: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatabaseViewDto {
    pub id: String,
    pub database_id: String,
    pub name: String,
    pub kind: DatabaseViewKind,
    pub config: DatabaseViewConfig,
    pub pos: f64,
    pub created_at: i64,
    pub updated_at: i64,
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
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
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

/// Attachment metadata summary (no bytes).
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
