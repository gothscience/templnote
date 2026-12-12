//! Local-first SQLite storage: each `.templ` file is a standalone
//! SQLite database holding one document's pages/blocks/attachments.
//! A library is a folder of `.templ` files (plus a generated search
//! index). The canonical JSON schema (`BlockDto`/`SegmentDto`) is the
//! logical document format inside the database.

use editor_core::{Document, generate_id};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::fmt;
use std::path::{Path, PathBuf};
mod dto;
mod import;
mod index;

pub use dto::{
    AttachmentData, AttachmentSummary, BlockDto, BlockUpsert, DatabaseDto, PageData, PageSummary,
    PropertyDef, RowDto, SegmentDto, TableDataDto, block_to_dto,
};
pub use import::{import_markdown_file, parse_markdown_document};
pub use index::{
    GlobalHit, GlobalHitKind, IndexedPage, LibraryIndex, SearchHit, scan_all_files,
    scan_templ_files,
};

use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug)]
pub enum StorageError {
    Sqlite(rusqlite::Error),
    Json(serde_json::Error),
    Io(std::io::Error),
    PageNotFound(String),
    RevisionConflict { expected: u64, actual: u64 },
    InvalidBlockType(String),
    InvalidColor(String),
    InvalidAttachment(String),
    DatabaseNotFound(String),
    DatabaseExists(String),
    UnsupportedSchema(i64),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StorageError::Sqlite(e) => write!(f, "sqlite error: {e}"),
            StorageError::Json(e) => write!(f, "json error: {e}"),
            StorageError::Io(e) => write!(f, "io error: {e}"),
            StorageError::PageNotFound(id) => write!(f, "page not found: {id}"),
            StorageError::RevisionConflict { expected, actual } => {
                write!(f, "revision conflict: expected {expected}, actual {actual}")
            }
            StorageError::InvalidBlockType(t) => write!(f, "invalid block type: {t}"),
            StorageError::InvalidColor(c) => write!(f, "invalid color: {c}"),
            StorageError::InvalidAttachment(id) => {
                write!(f, "attachment not found: {id}")
            }
            StorageError::DatabaseNotFound(id) => write!(f, "database not found: {id}"),
            StorageError::DatabaseExists(page_id) => {
                write!(f, "page already is a database: {page_id}")
            }
            StorageError::UnsupportedSchema(v) => {
                write!(f, "unsupported schema version: {v}")
            }
        }
    }
}

impl std::error::Error for StorageError {}

impl From<rusqlite::Error> for StorageError {
    fn from(e: rusqlite::Error) -> Self {
        StorageError::Sqlite(e)
    }
}
impl From<serde_json::Error> for StorageError {
    fn from(e: serde_json::Error) -> Self {
        StorageError::Json(e)
    }
}
impl From<std::io::Error> for StorageError {
    fn from(e: std::io::Error) -> Self {
        StorageError::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, StorageError>;

pub fn resolve_workspace_db(path: &Path) -> PathBuf {
    if path
        .extension()
        .is_some_and(|ext| ext == "db" || ext == "templ")
    {
        path.to_path_buf()
    } else {
        path.join("Untitled.templ")
    }
}

/// Default library directory: `$TEMPLNOTE_WORKSPACE` if set (a file
/// path resolves to its parent directory), otherwise
/// `~/Documents/Templnote` (honouring `XDG_DOCUMENTS_DIR` when absolute).
pub fn default_library_dir() -> PathBuf {
    if let Ok(value) = std::env::var("TEMPLNOTE_WORKSPACE")
        && !value.is_empty()
    {
        let path = PathBuf::from(&value);
        if path
            .extension()
            .is_some_and(|ext| ext == "db" || ext == "templ")
        {
            return path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."));
        }
        return path;
    }
    let documents = std::env::var("XDG_DOCUMENTS_DIR")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|home| Path::new(&home).join("Documents"))
        })
        .unwrap_or_else(|| PathBuf::from("."));
    documents.join("Templnote")
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub struct Workspace {
    conn: Connection,
    db_path: PathBuf,
}

impl Workspace {
    pub fn db_path(&self) -> &Path {
        &self.db_path
    }
}

const SCHEMA_V3: &str = "
CREATE TABLE pages (
    id TEXT PRIMARY KEY,
    parent_id TEXT REFERENCES pages(id) ON DELETE CASCADE,
    title TEXT NOT NULL DEFAULT '',
    icon TEXT,
    archived INTEGER NOT NULL DEFAULT 0,
    favorite INTEGER NOT NULL DEFAULT 0,
    revision INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE blocks (
    id TEXT PRIMARY KEY,
    page_id TEXT NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    parent_block_id TEXT,
    pos REAL NOT NULL,
    kind TEXT NOT NULL,
    level INTEGER NOT NULL DEFAULT 0,
    checked INTEGER NOT NULL DEFAULT 0,
    language TEXT,
    attachment_id TEXT,
    table_data TEXT,
    callout_kind TEXT NOT NULL DEFAULT 'note',
    collapsed INTEGER NOT NULL DEFAULT 0,
    content_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX idx_blocks_page_pos ON blocks(page_id, pos);
CREATE TABLE attachments (
    id TEXT PRIMARY KEY,
    filename TEXT NOT NULL,
    mime TEXT NOT NULL,
    size INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    data BLOB NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX idx_attachments_sha256 ON attachments(sha256);
CREATE TABLE databases (
    id TEXT PRIMARY KEY,
    page_id TEXT NOT NULL UNIQUE REFERENCES pages(id) ON DELETE CASCADE,
    title TEXT NOT NULL DEFAULT '',
    schema_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE page_properties (
    page_id TEXT NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    database_id TEXT NOT NULL REFERENCES databases(id) ON DELETE CASCADE,
    property_id TEXT NOT NULL,
    value_json TEXT NOT NULL,
    PRIMARY KEY (page_id, database_id, property_id)
);
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
";

const MIGRATION_V2_TO_V3: &str = "
ALTER TABLE pages ADD COLUMN parent_id TEXT REFERENCES pages(id) ON DELETE CASCADE;
CREATE TABLE databases (
    id TEXT PRIMARY KEY,
    page_id TEXT NOT NULL UNIQUE REFERENCES pages(id) ON DELETE CASCADE,
    title TEXT NOT NULL DEFAULT '',
    schema_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE page_properties (
    page_id TEXT NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    database_id TEXT NOT NULL REFERENCES databases(id) ON DELETE CASCADE,
    property_id TEXT NOT NULL,
    value_json TEXT NOT NULL,
    PRIMARY KEY (page_id, database_id, property_id)
);
";

const MIGRATION_V3_TO_V4: &str = "
ALTER TABLE blocks ADD COLUMN table_data TEXT;
ALTER TABLE blocks ADD COLUMN callout_kind TEXT NOT NULL DEFAULT 'note';
ALTER TABLE blocks ADD COLUMN collapsed INTEGER NOT NULL DEFAULT 0;
";

const MIGRATION_V1_TO_V2: &str = "
ALTER TABLE blocks ADD COLUMN attachment_id TEXT;
CREATE TABLE attachments (
    id TEXT PRIMARY KEY,
    filename TEXT NOT NULL,
    mime TEXT NOT NULL,
    size INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    data BLOB NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX idx_attachments_sha256 ON attachments(sha256);
";

impl Workspace {
    pub fn open(path: &Path) -> Result<Self> {
        let db_path = resolve_workspace_db(path);
        if let Some(parent) = db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(&db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA foreign_keys=ON;
             PRAGMA synchronous=NORMAL;
             PRAGMA busy_timeout=5000;",
        )?;
        let mut workspace = Self { conn, db_path };
        workspace.migrate()?;
        Ok(workspace)
    }

    fn migrate(&mut self) -> Result<()> {
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        match version {
            0 => {
                let tx = self.conn.transaction()?;
                tx.execute_batch(SCHEMA_V3)?;
                tx.pragma_update(None, "user_version", 4)?;
                tx.execute(
                    "INSERT INTO meta (key, value) VALUES ('created_at', ?1)",
                    params![now_ms().to_string()],
                )?;
                tx.commit()?;
                Ok(())
            }
            1 => {
                let tx = self.conn.transaction()?;
                tx.execute_batch(MIGRATION_V1_TO_V2)?;
                tx.execute_batch(MIGRATION_V2_TO_V3)?;
                tx.execute_batch(MIGRATION_V3_TO_V4)?;
                tx.pragma_update(None, "user_version", 4)?;
                tx.commit()?;
                Ok(())
            }
            2 => {
                let tx = self.conn.transaction()?;
                tx.execute_batch(MIGRATION_V2_TO_V3)?;
                tx.execute_batch(MIGRATION_V3_TO_V4)?;
                tx.pragma_update(None, "user_version", 4)?;
                tx.commit()?;
                Ok(())
            }
            3 => {
                let tx = self.conn.transaction()?;
                tx.execute_batch(MIGRATION_V3_TO_V4)?;
                tx.pragma_update(None, "user_version", 4)?;
                tx.commit()?;
                Ok(())
            }
            4 => Ok(()),
            other => Err(StorageError::UnsupportedSchema(other)),
        }
    }

    pub fn create_page(&mut self, title: &str) -> Result<PageData> {
        self.create_page_with_parent(title, None)
    }

    pub fn create_child_page(&mut self, title: &str, parent_id: &str) -> Result<PageData> {
        self.create_page_with_parent(title, Some(parent_id))
    }

    pub fn create_page_with_parent(
        &mut self,
        title: &str,
        parent_id: Option<&str>,
    ) -> Result<PageData> {
        let id = generate_id();
        let now = now_ms();
        self.conn.execute(
            "INSERT INTO pages (id, parent_id, title, revision, created_at, updated_at)
             VALUES (?1, ?2, ?3, 1, ?4, ?4)",
            params![id, parent_id, title, now],
        )?;
        Ok(PageData {
            id,
            parent_id: parent_id.map(str::to_owned),
            title: title.to_owned(),
            revision: 1,
            blocks: Vec::new(),
        })
    }

    /// Returns the main (root) page — the most recently updated page with
    /// no parent — creating an "Untitled" page when the file is empty.
    pub fn ensure_default_page(&mut self) -> Result<PageData> {
        let pages = self.list_pages()?;
        let preferred = pages
            .iter()
            .find(|page| page.parent_id.is_none())
            .or_else(|| pages.first());
        if let Some(page) = preferred
            && let Some(data) = self.get_page(&page.id)?
        {
            return Ok(data);
        }
        self.create_page("Untitled")
    }

    pub fn list_pages(&self) -> Result<Vec<PageSummary>> {
        let mut stmt = self.conn.prepare(
            "SELECT p.id, p.parent_id, p.title, p.archived, p.favorite, p.revision, p.updated_at,
                    (SELECT COUNT(*) FROM blocks b WHERE b.page_id = p.id)
             FROM pages p
             ORDER BY p.updated_at DESC, p.created_at DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(PageSummary {
                id: row.get(0)?,
                parent_id: row.get(1)?,
                title: row.get(2)?,
                archived: row.get::<_, i64>(3)? != 0,
                favorite: row.get::<_, i64>(4)? != 0,
                revision: row.get::<_, i64>(5)? as u64,
                updated_at: row.get(6)?,
                block_count: row.get::<_, i64>(7)? as usize,
            })
        })?;
        let mut pages = Vec::new();
        for row in rows {
            pages.push(row?);
        }
        Ok(pages)
    }

    pub fn get_page(&self, page_id: &str) -> Result<Option<PageData>> {
        let page: Option<(Option<String>, String, u64)> = self
            .conn
            .query_row(
                "SELECT parent_id, title, revision FROM pages WHERE id = ?1",
                params![page_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, i64>(2)? as u64)),
            )
            .optional()?;
        let Some((parent_id, title, revision)) = page else {
            return Ok(None);
        };
        let blocks = self.get_blocks(page_id)?;
        Ok(Some(PageData {
            id: page_id.to_owned(),
            parent_id,
            title,
            revision,
            blocks,
        }))
    }

    pub fn get_blocks(&self, page_id: &str) -> Result<Vec<BlockDto>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, kind, level, checked, language, content_json, attachment_id,
                    table_data, callout_kind, collapsed
             FROM blocks WHERE page_id = ?1 ORDER BY pos ASC",
        )?;
        let rows = stmt.query_map(params![page_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                // Clamp untrusted level: a crafted -1 would become
                // u32::MAX via the cast and explode downstream
                // indent allocations.
                row.get::<_, i64>(2)?.clamp(0, 64) as u32,
                row.get::<_, i64>(3)? != 0,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, String>(8)?,
                row.get::<_, i64>(9)? != 0,
            ))
        })?;
        let mut blocks = Vec::new();
        for row in rows {
            // Per-block recovery: one corrupt row must not brick
            // the whole page. Skip (and log) unparseable rows.
            let (
                id,
                kind,
                level,
                checked,
                language,
                content_json,
                attachment_id,
                table_data,
                callout_kind,
                collapsed,
            ) = match row {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("Skipping corrupt block row: {e}");
                    continue;
                }
            };
            let content: Vec<SegmentDto> = match serde_json::from_str(&content_json) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("Skipping block {id} with corrupt content_json: {e}");
                    continue;
                }
            };
            let table: Option<TableDataDto> = match &table_data {
                Some(json) => match serde_json::from_str(json) {
                    Ok(t) => Some(t),
                    Err(e) => {
                        eprintln!("Skipping corrupt table_data on block {id}: {e}");
                        None
                    }
                },
                None => None,
            };
            blocks.push(BlockDto {
                id,
                kind,
                level,
                checked,
                language,
                attachment_id,
                table,
                callout: Some(callout_kind),
                collapsed,
                content,
            });
        }
        Ok(blocks)
    }

    pub fn get_block(&self, page_id: &str, block_id: &str) -> Result<Option<BlockDto>> {
        Ok(self
            .get_blocks(page_id)?
            .into_iter()
            .find(|b| b.id == block_id))
    }

    pub fn page_revision(&self, page_id: &str) -> Result<Option<u64>> {
        let revision: Option<i64> = self
            .conn
            .query_row(
                "SELECT revision FROM pages WHERE id = ?1",
                params![page_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(revision.map(|v| v as u64))
    }

    /// Replaces a page's blocks atomically. When `expected_revision` is
    /// given, fails with `RevisionConflict` if the page moved on.
    /// Returns the new revision.
    pub fn save_blocks(
        &mut self,
        page_id: &str,
        blocks: &[BlockDto],
        expected_revision: Option<u64>,
    ) -> Result<u64> {
        let tx = self.conn.transaction()?;
        let actual: Option<i64> = tx
            .query_row(
                "SELECT revision FROM pages WHERE id = ?1",
                params![page_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(actual) = actual else {
            return Err(StorageError::PageNotFound(page_id.to_owned()));
        };
        let actual = actual as u64;
        if let Some(expected) = expected_revision
            && expected != actual
        {
            return Err(StorageError::RevisionConflict { expected, actual });
        }
        for block in blocks {
            if let Some(attachment_id) = &block.attachment_id {
                let exists: Option<i64> = tx
                    .query_row(
                        "SELECT 1 FROM attachments WHERE id = ?1",
                        params![attachment_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if exists.is_none() {
                    return Err(StorageError::InvalidAttachment(attachment_id.clone()));
                }
            }
        }
        tx.execute("DELETE FROM blocks WHERE page_id = ?1", params![page_id])?;
        let now = now_ms();
        {
            let mut stmt = tx.prepare(
                "INSERT INTO blocks (id, page_id, parent_block_id, pos, kind, level,
                                     checked, language, attachment_id, table_data,
                                     callout_kind, collapsed, content_json, created_at, updated_at)
                 VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
            )?;
            for (i, block) in blocks.iter().enumerate() {
                // Validate the DTO before it reaches disk.
                let _ = block.to_block()?;
                stmt.execute(params![
                    block.id,
                    page_id,
                    i as f64 * 1024.0,
                    block.kind,
                    block.level as i64,
                    i64::from(block.checked),
                    block.language,
                    block.attachment_id,
                    block
                        .table
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()?,
                    block.callout.as_deref().unwrap_or("note"),
                    i64::from(block.collapsed),
                    serde_json::to_string(&block.content)?,
                    now,
                ])?;
            }
        }
        let new_revision = actual + 1;
        tx.execute(
            "UPDATE pages SET revision = ?1, updated_at = ?2 WHERE id = ?3",
            params![new_revision as i64, now, page_id],
        )?;
        tx.commit()?;
        Ok(new_revision)
    }

    /// Applies only the given block upserts/deletions (used by the GUI's
    /// debounced incremental autosave). Returns the new revision.
    pub fn apply_block_changes(
        &mut self,
        page_id: &str,
        upserts: &[BlockUpsert],
        deleted_ids: &[&str],
        expected_revision: Option<u64>,
    ) -> Result<u64> {
        let tx = self.conn.transaction()?;
        let actual: Option<i64> = tx
            .query_row(
                "SELECT revision FROM pages WHERE id = ?1",
                params![page_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(actual) = actual else {
            return Err(StorageError::PageNotFound(page_id.to_owned()));
        };
        let actual = actual as u64;
        if let Some(expected) = expected_revision
            && expected != actual
        {
            return Err(StorageError::RevisionConflict { expected, actual });
        }
        if upserts.is_empty() && deleted_ids.is_empty() {
            return Ok(actual);
        }
        for upsert in upserts {
            let _ = upsert.block.to_block()?;
            if let Some(attachment_id) = &upsert.block.attachment_id {
                let exists: Option<i64> = tx
                    .query_row(
                        "SELECT 1 FROM attachments WHERE id = ?1",
                        params![attachment_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if exists.is_none() {
                    return Err(StorageError::InvalidAttachment(attachment_id.clone()));
                }
            }
        }
        for id in deleted_ids {
            tx.execute(
                "DELETE FROM blocks WHERE page_id = ?1 AND id = ?2",
                params![page_id, id],
            )?;
        }
        let now = now_ms();
        {
            let mut stmt = tx.prepare(
                "INSERT INTO blocks (id, page_id, parent_block_id, pos, kind, level,
                                     checked, language, attachment_id, table_data,
                                     callout_kind, collapsed, content_json, created_at, updated_at)
                 VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)
                 ON CONFLICT(id) DO UPDATE SET
                   page_id = excluded.page_id,
                   parent_block_id = excluded.parent_block_id,
                   pos = excluded.pos,
                   kind = excluded.kind,
                   level = excluded.level,
                   checked = excluded.checked,
                   language = excluded.language,
                   attachment_id = excluded.attachment_id,
                   table_data = excluded.table_data,
                   callout_kind = excluded.callout_kind,
                   collapsed = excluded.collapsed,
                   content_json = excluded.content_json,
                   updated_at = excluded.updated_at",
            )?;
            for upsert in upserts {
                let block = &upsert.block;
                stmt.execute(params![
                    block.id,
                    page_id,
                    upsert.pos,
                    block.kind,
                    block.level as i64,
                    i64::from(block.checked),
                    block.language,
                    block.attachment_id,
                    block
                        .table
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()?,
                    block.callout.as_deref().unwrap_or("note"),
                    i64::from(block.collapsed),
                    serde_json::to_string(&block.content)?,
                    now,
                ])?;
            }
        }
        let new_revision = actual + 1;
        tx.execute(
            "UPDATE pages SET revision = ?1, updated_at = ?2 WHERE id = ?3",
            params![new_revision as i64, now, page_id],
        )?;
        tx.commit()?;
        Ok(new_revision)
    }

    /// Loads a page as `(title, Document, revision)`.
    pub fn load_document(&self, page_id: &str) -> Result<Option<(String, Document, u64)>> {
        let Some(page) = self.get_page(page_id)? else {
            return Ok(None);
        };
        let mut blocks = Vec::with_capacity(page.blocks.len());
        for dto in &page.blocks {
            // Per-block recovery (see get_blocks): an invalid
            // kind/color on one block must not brick the page.
            match dto.to_block() {
                Ok(block) => blocks.push(block),
                Err(e) => eprintln!("Skipping invalid block {}: {e}", dto.id),
            }
        }
        let doc = Document::from_blocks_with_revision(blocks, page.revision);
        Ok(Some((page.title, doc, page.revision)))
    }

    pub fn create_database(
        &mut self,
        page_id: &str,
        title: &str,
        schema: Vec<PropertyDef>,
    ) -> Result<DatabaseDto> {
        if self.get_database_for_page(page_id)?.is_some() {
            return Err(StorageError::DatabaseExists(page_id.to_owned()));
        }
        let id = generate_id();
        let now = now_ms();
        self.conn.execute(
            "INSERT INTO databases (id, page_id, title, schema_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params![id, page_id, title, serde_json::to_string(&schema)?, now],
        )?;
        Ok(DatabaseDto {
            id,
            page_id: page_id.to_owned(),
            title: title.to_owned(),
            schema,
            created_at: now,
            updated_at: now,
        })
    }

    pub fn get_database_for_page(&self, page_id: &str) -> Result<Option<DatabaseDto>> {
        self.conn
            .query_row(
                "SELECT id, page_id, title, schema_json, created_at, updated_at
                 FROM databases WHERE page_id = ?1",
                params![page_id],
                |row| {
                    Ok(DatabaseDto {
                        id: row.get(0)?,
                        page_id: row.get(1)?,
                        title: row.get(2)?,
                        schema: serde_json::from_str(&row.get::<_, String>(3)?).map_err(|e| {
                            rusqlite::Error::FromSqlConversionFailure(
                                3,
                                rusqlite::types::Type::Text,
                                Box::new(e),
                            )
                        })?,
                        created_at: row.get(4)?,
                        updated_at: row.get(5)?,
                    })
                },
            )
            .optional()
            .map_err(StorageError::from)
    }

    pub fn get_database(&self, database_id: &str) -> Result<Option<DatabaseDto>> {
        let Some(database) = self
            .conn
            .query_row(
                "SELECT page_id FROM databases WHERE id = ?1",
                params![database_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        else {
            return Ok(None);
        };
        self.get_database_for_page(&database)
    }

    /// Rows of the database hosted on `database_page_id`: its child pages
    /// with their property values (title property value = page title).
    pub fn list_rows(&self, database_page_id: &str) -> Result<Vec<RowDto>> {
        let Some(database) = self.get_database_for_page(database_page_id)? else {
            return Ok(Vec::new());
        };
        let mut stmt = self.conn.prepare(
            "SELECT id, title FROM pages WHERE parent_id = ?1 ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![database_page_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut pages: Vec<(String, String)> = Vec::new();
        for row in rows {
            pages.push(row?);
        }
        drop(stmt);
        // Batch-load all rows' properties in one query (was one
        // prepared statement per row: O(N) prepares on refresh).
        let mut props_by_page: std::collections::HashMap<
            String,
            std::collections::BTreeMap<String, serde_json::Value>,
        > = std::collections::HashMap::new();
        if !pages.is_empty() {
            let mut pstmt = self.conn.prepare(
                "SELECT page_id, property_id, value_json FROM page_properties
                 WHERE database_id = ?1
                   AND page_id IN (SELECT id FROM pages WHERE parent_id = ?2)",
            )?;
            let prows = pstmt.query_map(params![database.id, database_page_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            for prow in prows {
                let (pid, property_id, value_json) = prow?;
                if let Ok(value) = serde_json::from_str(&value_json) {
                    props_by_page
                        .entry(pid)
                        .or_default()
                        .insert(property_id, value);
                }
            }
        }
        let title_property_id = database
            .schema
            .iter()
            .find(|p| p.kind == "title")
            .map(|p| p.id.clone());
        let mut out = Vec::with_capacity(pages.len());
        for (page_id, title) in pages {
            let mut properties = props_by_page.remove(&page_id).unwrap_or_default();
            if let Some(title_id) = &title_property_id {
                properties.insert(title_id.clone(), serde_json::Value::String(title.clone()));
            }
            out.push(RowDto {
                page_id: page_id.clone(),
                parent_id: Some(database_page_id.to_owned()),
                title,
                properties,
            });
        }
        Ok(out)
    }

    pub fn create_row(&mut self, database_page_id: &str, title: &str) -> Result<RowDto> {
        let page = self.create_child_page(title, database_page_id)?;
        Ok(RowDto {
            page_id: page.id.clone(),
            parent_id: Some(database_page_id.to_owned()),
            title: page.title,
            properties: Default::default(),
        })
    }

    pub fn get_properties(
        &self,
        page_id: &str,
        database_id: &str,
    ) -> Result<std::collections::BTreeMap<String, serde_json::Value>> {
        let mut stmt = self.conn.prepare(
            "SELECT property_id, value_json FROM page_properties
             WHERE page_id = ?1 AND database_id = ?2",
        )?;
        let rows = stmt.query_map(params![page_id, database_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut out = std::collections::BTreeMap::new();
        for row in rows {
            let (property_id, value_json) = row?;
            if let Ok(value) = serde_json::from_str(&value_json) {
                out.insert(property_id, value);
            }
        }
        Ok(out)
    }

    pub fn set_property(
        &mut self,
        page_id: &str,
        database_id: &str,
        property_id: &str,
        value: &serde_json::Value,
    ) -> Result<()> {
        let Some(database) = self.get_database(database_id)? else {
            return Err(StorageError::DatabaseNotFound(database_id.to_owned()));
        };
        let Some(property) = database.schema.iter().find(|p| p.id == property_id) else {
            return Err(StorageError::InvalidBlockType(format!(
                "unknown property: {property_id}"
            )));
        };
        if property.kind == "title" {
            let title = value.as_str().ok_or_else(|| {
                StorageError::InvalidBlockType("title property must be a string".into())
            })?;
            self.rename_page(page_id, title)?;
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO page_properties (page_id, database_id, property_id, value_json)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(page_id, database_id, property_id)
             DO UPDATE SET value_json = excluded.value_json",
            params![
                page_id,
                database_id,
                property_id,
                serde_json::to_string(value)?
            ],
        )?;
        Ok(())
    }

    /// Renames a page without bumping its content revision.
    pub fn rename_page(&mut self, page_id: &str, title: &str) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE pages SET title = ?1, updated_at = ?2 WHERE id = ?3",
            params![title, now_ms(), page_id],
        )?;
        Ok(changed > 0)
    }

    pub fn delete_page(&mut self, page_id: &str) -> Result<bool> {
        let changed = self
            .conn
            .execute("DELETE FROM pages WHERE id = ?1", params![page_id])?;
        Ok(changed > 0)
    }

    /// Stores an attachment blob, deduplicated by SHA-256: storing the
    /// same bytes twice returns the existing attachment.
    pub fn add_attachment(
        &mut self,
        filename: &str,
        mime: &str,
        data: &[u8],
    ) -> Result<AttachmentSummary> {
        let sha256: String = Sha256::digest(data)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let existing = self.conn.query_row(
            "SELECT id, filename, mime, size, sha256 FROM attachments WHERE sha256 = ?1",
            params![sha256],
            |row| {
                Ok(AttachmentSummary {
                    id: row.get(0)?,
                    filename: row.get(1)?,
                    mime: row.get(2)?,
                    size: row.get(3)?,
                    sha256: row.get(4)?,
                })
            },
        );
        if let Ok(summary) = existing {
            return Ok(summary);
        }
        let id = generate_id();
        self.conn.execute(
            "INSERT INTO attachments (id, filename, mime, size, sha256, data, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                id,
                filename,
                mime,
                data.len() as i64,
                sha256,
                data,
                now_ms()
            ],
        )?;
        Ok(AttachmentSummary {
            id,
            filename: filename.to_owned(),
            mime: mime.to_owned(),
            size: data.len() as i64,
            sha256,
        })
    }

    /// Filename/mime for an attachment without loading its blob
    /// (used when only the display label is needed).
    pub fn get_attachment_info(&self, id: &str) -> Result<Option<(String, String)>> {
        let info = self
            .conn
            .query_row(
                "SELECT filename, mime FROM attachments WHERE id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(info)
    }

    pub fn get_attachment(&self, id: &str) -> Result<Option<AttachmentData>> {
        let attachment = self
            .conn
            .query_row(
                "SELECT id, filename, mime, size, data FROM attachments WHERE id = ?1",
                params![id],
                |row| {
                    Ok(AttachmentData {
                        id: row.get(0)?,
                        filename: row.get(1)?,
                        mime: row.get(2)?,
                        size: row.get(3)?,
                        data: row.get(4)?,
                    })
                },
            )
            .optional()?;
        Ok(attachment)
    }

    pub fn list_attachments(&self) -> Result<Vec<AttachmentSummary>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, filename, mime, size, sha256 FROM attachments ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(AttachmentSummary {
                id: row.get(0)?,
                filename: row.get(1)?,
                mime: row.get(2)?,
                size: row.get(3)?,
                sha256: row.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}

pub fn open_library_default(dir: &Path) -> Result<Workspace> {
    let legacy = dir.join("workspace.db");
    if legacy.exists()
        && let Err(e) = migrate_and_remove_legacy_workspace(&legacy, dir)
    {
        eprintln!("Legacy workspace migration failed ({e}); opening it directly");
        return Workspace::open(&legacy);
    }
    let recent = scan_templ_files(dir).into_iter().max_by_key(|path| {
        std::fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok()
    });
    match recent {
        Some(path) => Workspace::open(&path),
        None => Workspace::open(&dir.join("Untitled.templ")),
    }
}

/// Copies each root page of a legacy workspace database into its own
/// `.templ` file (in `dest_dir`), preserving child pages, databases and
/// attachments. Returns the number of files created.
/// Migrates a legacy `workspace.db` into per-page `.templ` files in
/// `dest_dir`, then deletes the legacy database (and its WAL sidecars).
pub fn migrate_and_remove_legacy_workspace(db_path: &Path, dest_dir: &Path) -> Result<usize> {
    let count = migrate_legacy_workspace(db_path, dest_dir)?;
    for suffix in ["", "-wal", "-shm"] {
        let candidate = PathBuf::from(format!("{}{suffix}", db_path.display()));
        let _ = std::fs::remove_file(candidate);
    }
    Ok(count)
}

pub fn migrate_legacy_workspace(db_path: &Path, dest_dir: &Path) -> Result<usize> {
    if !db_path.exists() {
        return Ok(0);
    }
    let src = Workspace::open(db_path)?;
    let summaries = src.list_pages()?;
    if summaries.is_empty() {
        return Ok(0);
    }
    let mut all_pages: std::collections::HashMap<String, PageData> =
        std::collections::HashMap::new();
    for summary in &summaries {
        if let Some(page) = src.get_page(&summary.id)? {
            all_pages.insert(page.id.clone(), page);
        }
    }
    let mut attachments: std::collections::HashMap<String, AttachmentData> =
        std::collections::HashMap::new();
    for summary in src.list_attachments()? {
        if let Some(data) = src.get_attachment(&summary.id)? {
            attachments.insert(summary.id.clone(), data);
        }
    }
    std::fs::create_dir_all(dest_dir)?;
    let slug = |title: &str| -> String {
        let slug: String = title
            .chars()
            .map(|c| {
                if c.is_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect::<String>()
            .trim_matches('-')
            .chars()
            .take(40)
            .collect::<String>()
            .trim_matches('-')
            .to_owned();
        if slug.is_empty() {
            "Untitled".to_owned()
        } else {
            slug
        }
    };
    let roots: Vec<String> = all_pages
        .values()
        .filter(|page| {
            page.parent_id
                .as_ref()
                .is_none_or(|parent| !all_pages.contains_key(parent))
        })
        .map(|page| page.id.clone())
        .collect();
    // Children adjacency built once: the BFS below used a full
    // scan per popped node plus Vec::remove(0) queue shifts,
    // making legacy migration O(P^2) on large workspaces.
    let mut children_of: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    for page in all_pages.values() {
        if let Some(parent) = &page.parent_id {
            children_of.entry(parent.clone()).or_default().push(page.id.clone());
        }
    }
    let mut created = 0usize;
    for root_id in &roots {
        let root = &all_pages[root_id];
        let stem = slug(&root.title);
        let mut dest = dest_dir.join(format!("{stem}.templ"));
        let mut counter = 2u32;
        while dest.exists() {
            dest = dest_dir.join(format!("{stem}-{counter}.templ"));
            counter += 1;
        }
        let mut dst = Workspace::open(&dest)?;
        // Breadth-first copy of the subtree rooted here.
        let mut id_map: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        let mut att_map: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        let mut db_map: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        let mut queue: std::collections::VecDeque<String> =
            std::collections::VecDeque::from([root_id.clone()]);
        let mut order: Vec<String> = Vec::new();
        while let Some(old_id) = queue.pop_front() {
            if let Some(children) = children_of.get(&old_id) {
                queue.extend(children.iter().cloned());
            }
            order.push(old_id);
        }
        for old_id in &order {
            let old_page = &all_pages[old_id];
            let new_parent = old_page.parent_id.as_ref().and_then(|p| id_map.get(p));
            let new_page = match new_parent {
                Some(parent) => dst.create_child_page(&old_page.title.clone(), &parent.clone())?,
                None => dst.create_page(&old_page.title.clone())?,
            };
            id_map.insert(old_id.clone(), new_page.id.clone());
            let mut blocks = old_page.blocks.clone();
            for block in &mut blocks {
                if let Some(old_att) = &block.attachment_id {
                    if let Some(new_att) = att_map.get(old_att) {
                        block.attachment_id = Some(new_att.clone());
                    } else if let Some(data) = attachments.get(old_att) {
                        let summary = dst.add_attachment(&data.filename, &data.mime, &data.data)?;
                        att_map.insert(old_att.clone(), summary.id.clone());
                        block.attachment_id = Some(summary.id);
                    }
                }
            }
            dst.save_blocks(&new_page.id, &blocks, Some(1))?;
            if let Some(database) = src.get_database_for_page(old_id)? {
                let new_db = dst.create_database(
                    &new_page.id.clone(),
                    &database.title.clone(),
                    database.schema.clone(),
                )?;
                db_map.insert(database.id.clone(), new_db.id);
            }
        }
        for old_id in &order {
            let Some(old_page) = all_pages.get(old_id) else {
                continue;
            };
            let Some(parent_old) = &old_page.parent_id else {
                continue;
            };
            let Some(old_db) = src.get_database_for_page(parent_old)? else {
                continue;
            };
            let (Some(new_row), Some(new_db)) = (id_map.get(old_id), db_map.get(&old_db.id)) else {
                continue;
            };
            let properties = src.get_properties(old_id, &old_db.id)?;
            for (property_id, value) in properties {
                let _ = dst.set_property(new_row, new_db, &property_id, &value);
            }
        }
        created += 1;
    }
    Ok(created)
}

#[cfg(test)]
mod tests;
