//! The library search index: a regenerable SQLite FTS5 database
//! (`.templnote-index.db`) mirroring page titles and block text for
//! fast library-wide search and sidebar tree building.

use super::{Result, SegmentDto, now_ms};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::path::{Path, PathBuf};

pub struct IndexedPage {
    pub file_path: String,
    pub page_id: String,
    pub parent_id: Option<String>,
    pub title: String,
    pub updated_at: i64,
    pub revision: u64,
    pub favorite: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchHit {
    pub file_path: String,
    pub page_id: String,
    pub title: String,
    pub snippet: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum GlobalHitKind {
    Page,
    Block,
    DatabaseItem,
    File,
    Folder,
}

#[derive(Debug, Clone, Serialize)]
pub struct GlobalHit {
    pub kind: GlobalHitKind,
    pub title: String,
    pub context: String,
    pub snippet: String,
    pub file_path: String,
    pub page_id: String,
    pub block_id: String,
    pub favorite: bool,
    /// Byte range of the matched term within the block's plain text
    /// (occurrence hits only; 0..0 otherwise).
    pub match_start: usize,
    pub match_end: usize,
}

fn escape_like(term: &str) -> String {
    term.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// Scratch row gathered while reindexing one file:
/// (page_id, parent_id, title, updated_at, revision, favorite, body, blocks).
type IndexedPageRow = (
    String,
    Option<String>,
    String,
    i64,
    u64,
    bool,
    String,
    Vec<(String, String)>,
);

/// Whether any query term prefix-matches a word in the title
/// (mirrors the FTS `"term"*` token-prefix semantics). Used to show
/// the Pages/Database-items groups only for title matches.
fn title_matches(title: &str, terms: &[String]) -> bool {
    let lower = title.to_lowercase();
    terms.iter().any(|term| {
        let term = term.to_lowercase();
        !term.is_empty()
            && lower
                .split(|c: char| !c.is_alphanumeric())
                .any(|word| word.starts_with(&term))
    })
}

fn folder_name_of(path: &str) -> String {
    Path::new(path)
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Recursively finds `*.templ` files under `dir` (sorted).
pub fn scan_templ_files(dir: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>, visited: &mut std::collections::HashSet<PathBuf>) {
        // Guard against symlink cycles (and duplicate visits via
        // linked dirs) with canonical-path tracking.
        if let Ok(canon) = dir.canonicalize()
            && !visited.insert(canon)
        {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            // Never follow symlinks: a planted link to an outside
            // directory would pull foreign .templ content into
            // the library index. DirEntry::file_type does not
            // follow links (unlike Path::is_dir).
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let path = entry.path();
            if ft.is_dir() {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if name.starts_with('.') || name == "attachments" {
                    continue;
                }
                walk(&path, out, visited);
            } else if path.extension().is_some_and(|ext| ext == "templ") {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    let mut visited = std::collections::HashSet::new();
    walk(dir, &mut out, &mut visited);
    out.sort();
    out
}

/// Recursively finds every regular file under `dir` (sorted).
/// Used for the global-search file/folder indexes.
pub fn scan_all_files(dir: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>, visited: &mut std::collections::HashSet<PathBuf>) {
        if let Ok(canon) = dir.canonicalize()
            && !visited.insert(canon)
        {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            // Never follow symlinks out of the library (see
            // scan_templ_files).
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let path = entry.path();
            if ft.is_dir() {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if name.starts_with('.') || name == "attachments" {
                    continue;
                }
                walk(&path, out, visited);
            } else {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if name.starts_with('.')
                    || name.starts_with(".templnote-index.db")
                    || name.ends_with("-shm")
                    || name.ends_with("-wal")
                    || name.ends_with("-journal")
                {
                    continue;
                }
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    let mut visited = std::collections::HashSet::new();
    walk(dir, &mut out, &mut visited);
    out.sort();
    out
}

fn file_signature(path: &Path) -> Option<(i64, u64)> {
    let metadata = std::fs::metadata(path).ok()?;
    let modified = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)?;
    Some((modified, metadata.len()))
}

/// Generated full-text index over a library folder's `.templ` files.
/// Safe to delete; it regenerates by scanning.
pub struct LibraryIndex {
    conn: Connection,
}

impl LibraryIndex {
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(".templnote-index.db");
        // A pre-planted symlink at the index path would redirect
        // all index writes into its target; remove the link
        // itself (never its target) and recreate a fresh index.
        if path
            .symlink_metadata()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            let _ = std::fs::remove_file(&path);
        }
        let conn = Connection::open(&path)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA busy_timeout=5000;
             CREATE TABLE IF NOT EXISTS indexed_files (
                 path TEXT PRIMARY KEY, mtime_ms INTEGER NOT NULL,
                 size INTEGER NOT NULL, indexed_at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS indexed_pages (
                 file_path TEXT NOT NULL, page_id TEXT NOT NULL,
                 parent_id TEXT, title TEXT NOT NULL,
                 updated_at INTEGER NOT NULL, revision INTEGER NOT NULL,
                 PRIMARY KEY (file_path, page_id));
             CREATE TABLE IF NOT EXISTS indexed_databases (
                 file_path TEXT NOT NULL, page_id TEXT NOT NULL,
                 title TEXT NOT NULL, PRIMARY KEY (file_path, page_id));
             CREATE VIRTUAL TABLE IF NOT EXISTS pages_fts
                 USING fts5(page_id UNINDEXED, title, body);
             CREATE VIRTUAL TABLE IF NOT EXISTS blocks_fts
                 USING fts5(page_id UNINDEXED, block_id UNINDEXED,
                            file_path UNINDEXED, title, body);
             CREATE TABLE IF NOT EXISTS library_files (
                 path TEXT PRIMARY KEY, name TEXT NOT NULL, dir TEXT NOT NULL,
                 size INTEGER NOT NULL, mtime_ms INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS index_meta (
                 key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )?;
        // Schema v2 adds blocks_fts/library_files/favorite; force a
        // full reindex once (the index is regenerable by design).
        let version: Option<String> = conn
            .query_row(
                "SELECT value FROM index_meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if version.as_deref() != Some("2") {
            let _ = conn.execute(
                "ALTER TABLE indexed_pages ADD COLUMN favorite INTEGER NOT NULL DEFAULT 0",
                [],
            );
            conn.execute("DELETE FROM indexed_files", [])?;
            conn.execute(
                "INSERT OR REPLACE INTO index_meta (key, value) VALUES ('schema_version', '2')",
                [],
            )?;
        }
        Ok(Self { conn })
    }

    fn delete_file_rows(tx: &rusqlite::Transaction, path_str: &str) -> Result<()> {
        let mut stmt = tx.prepare("SELECT page_id FROM indexed_pages WHERE file_path = ?1")?;
        let old_ids: Vec<String> = stmt
            .query_map(params![path_str], |row| row.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);
        for page_id in &old_ids {
            tx.execute("DELETE FROM pages_fts WHERE page_id = ?1", params![page_id])?;
        }
        tx.execute(
            "DELETE FROM indexed_pages WHERE file_path = ?1",
            params![path_str],
        )?;
        tx.execute(
            "DELETE FROM indexed_databases WHERE file_path = ?1",
            params![path_str],
        )?;
        tx.execute(
            "DELETE FROM blocks_fts WHERE file_path = ?1",
            params![path_str],
        )?;
        tx.execute(
            "DELETE FROM indexed_files WHERE path = ?1",
            params![path_str],
        )?;
        Ok(())
    }

    pub fn reindex_file(&mut self, path: &Path) -> Result<()> {
        let path_str = path.to_string_lossy().into_owned();
        let Some((mtime_ms, size)) = file_signature(path) else {
            let tx = self.conn.transaction()?;
            Self::delete_file_rows(&tx, &path_str)?;
            tx.commit()?;
            return Ok(());
        };
        let existing: Option<(i64, i64)> = self
            .conn
            .query_row(
                "SELECT mtime_ms, size FROM indexed_files WHERE path = ?1",
                params![path_str],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if existing == Some((mtime_ms, size as i64)) {
            return Ok(());
        }

        // Read the document (read-only) outside the index transaction.
        // (page_id, parent_id, title, updated_at, revision, favorite, body, block_rows)
        let mut pages: Vec<IndexedPageRow> = Vec::new();
        let mut databases: Vec<(String, String)> = Vec::new();
        if let Ok(conn) =
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        {
            // Property values per row page (appended to indexed text
            // so database-item search finds property matches).
            let mut props_by_page: std::collections::HashMap<String, Vec<String>> =
                std::collections::HashMap::new();
            if let Ok(mut stmt) = conn.prepare("SELECT page_id, value_json FROM page_properties")
                && let Ok(rows) = stmt.query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
            {
                for row in rows.flatten() {
                    let text = match serde_json::from_str::<serde_json::Value>(&row.1) {
                        Ok(serde_json::Value::String(v)) => v,
                        Ok(serde_json::Value::Number(n)) => n.to_string(),
                        Ok(serde_json::Value::Bool(b)) => b.to_string(),
                        Ok(other) => other.to_string(),
                        Err(_) => continue,
                    };
                    props_by_page.entry(row.0).or_default().push(text);
                }
            }
            if let Ok(mut stmt) = conn.prepare(
                "SELECT id, parent_id, title, updated_at, revision, favorite
                 FROM pages ORDER BY created_at ASC",
            ) {
                let rows = stmt.query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)? as u64,
                        row.get::<_, i64>(5)? != 0,
                    ))
                });
                if let Ok(rows) = rows {
                    for row in rows.flatten() {
                        let (page_id, parent_id, title, updated_at, revision, favorite) = row;
                        let mut body = String::new();
                        let mut block_rows: Vec<(String, String)> = Vec::new();
                        if let Ok(mut block_stmt) = conn.prepare(
                            "SELECT id, content_json, table_data FROM blocks
                             WHERE page_id = ?1 ORDER BY pos ASC",
                        ) && let Ok(block_rows_q) =
                            block_stmt.query_map(params![page_id], |brow| {
                                Ok((
                                    brow.get::<_, String>(0)?,
                                    brow.get::<_, String>(1)?,
                                    brow.get::<_, Option<String>>(2)?,
                                ))
                            })
                        {
                            for brow in block_rows_q.flatten() {
                                let (block_id, content_json, table_data) = brow;
                                let mut text = String::new();
                                if let Ok(segments) =
                                    serde_json::from_str::<Vec<SegmentDto>>(&content_json)
                                {
                                    for segment in &segments {
                                        text.push_str(&segment.text);
                                    }
                                }
                                if let Some(json) = &table_data
                                    && let Ok(dto) =
                                        serde_json::from_str::<crate::TableDataDto>(json)
                                {
                                    for row in &dto.rows {
                                        for cell in row {
                                            let cell_text: String =
                                                cell.iter().map(|s| s.text.as_str()).collect();
                                            if !text.is_empty() {
                                                text.push(' ');
                                            }
                                            text.push_str(&cell_text);
                                        }
                                    }
                                }
                                if !text.is_empty() {
                                    body.push_str(&text);
                                    body.push('\n');
                                    block_rows.push((block_id, text));
                                }
                            }
                        }
                        if let Some(props) = props_by_page.get(&page_id)
                            && !props.is_empty()
                        {
                            let joined = props.join(" ");
                            body.push_str(&joined);
                            body.push('\n');
                            // Synthetic row: property-text hit opens the page.
                            block_rows.push((String::new(), joined));
                        }
                        pages.push((
                            page_id, parent_id, title, updated_at, revision, favorite, body,
                            block_rows,
                        ));
                    }
                }
            }
            if let Ok(mut stmt) = conn.prepare("SELECT page_id, title FROM databases")
                && let Ok(rows) = stmt.query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
            {
                for row in rows.flatten() {
                    databases.push(row);
                }
            }
        }

        let tx = self.conn.transaction()?;
        Self::delete_file_rows(&tx, &path_str)?;
        tx.execute(
            "INSERT INTO indexed_files (path, mtime_ms, size, indexed_at) VALUES (?1, ?2, ?3, ?4)",
            params![path_str, mtime_ms, size as i64, now_ms()],
        )?;
        for (page_id, parent_id, title, updated_at, revision, favorite, body, block_rows) in &pages
        {
            tx.execute(
                "INSERT INTO indexed_pages (file_path, page_id, parent_id, title, updated_at, revision, favorite)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    path_str,
                    page_id,
                    parent_id,
                    title,
                    updated_at,
                    *revision as i64,
                    i64::from(*favorite)
                ],
            )?;
            tx.execute(
                "INSERT INTO pages_fts (page_id, title, body) VALUES (?1, ?2, ?3)",
                params![page_id, title, body],
            )?;
            for (block_id, text) in block_rows {
                tx.execute(
                    "INSERT INTO blocks_fts (page_id, block_id, file_path, title, body)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![page_id, block_id, path_str, title, text],
                )?;
            }
        }
        for (page_id, title) in &databases {
            tx.execute(
                "INSERT OR REPLACE INTO indexed_databases (file_path, page_id, title)
                 VALUES (?1, ?2, ?3)",
                params![path_str, page_id, title],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn reindex_all(&mut self, dir: &Path) -> Result<usize> {
        let files = scan_templ_files(dir);
        let mut indexed: Vec<String> = Vec::new();
        {
            let mut stmt = self.conn.prepare("SELECT path FROM indexed_files")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for row in rows.flatten() {
                indexed.push(row);
            }
        }
        for path in &files {
            self.reindex_file(path)?;
        }
        let current: std::collections::HashSet<String> = files
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        for stale in indexed {
            if !current.contains(&stale) {
                self.reindex_file(Path::new(&stale))?;
            }
        }
        // Sync the all-files table used by global search.
        let all_files = scan_all_files(dir);
        {
            let tx = self.conn.transaction()?;
            let mut stmt = tx.prepare(
                "INSERT OR REPLACE INTO library_files (path, name, dir, size, mtime_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
            for path in &all_files {
                let Some((mtime_ms, size)) = file_signature(path) else {
                    continue;
                };
                let path_str = path.to_string_lossy().into_owned();
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_owned();
                let dir_str = path
                    .parent()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                stmt.execute(params![path_str, name, dir_str, size as i64, mtime_ms])?;
                seen.insert(path_str);
            }
            drop(stmt);
            let existing: Vec<String> = {
                let mut stmt = tx.prepare("SELECT path FROM library_files")?;
                let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
                rows.flatten().collect()
            };
            for stale in existing {
                if !seen.contains(&stale) {
                    tx.execute("DELETE FROM library_files WHERE path = ?1", params![stale])?;
                }
            }
            tx.commit()?;
        }
        Ok(files.len())
    }

    pub fn list_pages(&self) -> Result<Vec<IndexedPage>> {
        let mut stmt = self.conn.prepare(
            "SELECT file_path, page_id, parent_id, title, updated_at, revision, favorite
             FROM indexed_pages ORDER BY updated_at DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(IndexedPage {
                file_path: row.get(0)?,
                page_id: row.get(1)?,
                parent_id: row.get(2)?,
                title: row.get(3)?,
                updated_at: row.get(4)?,
                revision: row.get::<_, i64>(5)? as u64,
                favorite: row.get::<_, i64>(6)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn database_page_ids(&self) -> Result<std::collections::HashSet<String>> {
        let mut stmt = self.conn.prepare("SELECT page_id FROM indexed_databases")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = std::collections::HashSet::new();
        for row in rows {
            out.insert(row?);
        }
        Ok(out)
    }

    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let terms: Vec<String> = query
            .split_whitespace()
            .map(|term| term.replace('"', ""))
            .filter(|term| !term.is_empty())
            .map(|term| format!("\"{term}\"*"))
            .collect();
        if terms.is_empty() {
            return Ok(self
                .list_pages()?
                .into_iter()
                .take(limit)
                .map(|page| SearchHit {
                    file_path: page.file_path,
                    page_id: page.page_id,
                    title: page.title,
                    snippet: String::new(),
                })
                .collect());
        }
        let expression = terms.join(" OR ");
        let mut stmt = self.conn.prepare(
            "SELECT p.file_path, p.page_id, p.title,
                    snippet(pages_fts, 2, '[', ']', '...', 10)
             FROM indexed_pages p
             JOIN pages_fts f ON f.page_id = p.page_id
             WHERE pages_fts MATCH ?1
             ORDER BY rank
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![expression, limit as i64], |row| {
            Ok(SearchHit {
                file_path: row.get(0)?,
                page_id: row.get(1)?,
                title: row.get(2)?,
                snippet: row.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Global search across pages, blocks, database items, file
    /// names, and folder names. `limit` applies per group.
    /// An empty query returns favorites first, then recent pages.
    pub fn search_global(&self, query: &str, limit: usize) -> Result<Vec<GlobalHit>> {
        let terms: Vec<String> = query
            .split_whitespace()
            .map(|term| term.trim_matches('"').to_owned())
            .filter(|term| !term.is_empty())
            .collect();
        let mut out: Vec<GlobalHit> = Vec::new();
        if terms.is_empty() {
            // Favorites first, then most recent (non-row pages).
            let mut stmt = self.conn.prepare(
                "SELECT file_path, page_id, title, favorite FROM indexed_pages
                 WHERE NOT EXISTS (SELECT 1 FROM indexed_databases d WHERE d.page_id = indexed_pages.parent_id)
                 ORDER BY favorite DESC, updated_at DESC LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![limit as i64], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)? != 0,
                ))
            })?;
            for row in rows {
                let (file_path, page_id, title, favorite) = row?;
                let context = folder_name_of(&file_path);
                out.push(GlobalHit {
                    kind: GlobalHitKind::Page,
                    title,
                    context,
                    snippet: String::new(),
                    file_path,
                    page_id,
                    block_id: String::new(),
                    favorite,
                    match_start: 0,
                    match_end: 0,
                });
            }
            return Ok(out);
        }
        let expression = terms
            .iter()
            .map(|term| format!("\"{}\"*", term.replace('"', "")))
            .collect::<Vec<_>>()
            .join(" OR ");

        // Pages (non-database-row pages), title-weighted bm25.
        {
            let mut stmt = self.conn.prepare(
                "SELECT p.file_path, p.page_id, p.title,
                        snippet(pages_fts, 2, '[', ']', '...', 10), p.favorite
                 FROM indexed_pages p
                 JOIN pages_fts f ON f.page_id = p.page_id
                 WHERE pages_fts MATCH ?1
                   AND NOT EXISTS (SELECT 1 FROM indexed_databases d WHERE d.page_id = p.parent_id)
                 ORDER BY bm25(pages_fts, 0.0, 10.0, 1.0)
                 LIMIT ?2",
            )?;
            let rows =
                stmt.query_map(params![expression, (limit * 6).max(limit) as i64], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, i64>(4)? != 0,
                    ))
                })?;
            let mut taken = 0usize;
            for row in rows {
                if taken >= limit {
                    break;
                }
                let (file_path, page_id, title, snippet, favorite) = row?;
                // Pages group only for title matches; body-only
                // matches surface as block occurrences below.
                if !title_matches(&title, &terms) {
                    continue;
                }
                taken += 1;
                let context = folder_name_of(&file_path);
                out.push(GlobalHit {
                    kind: GlobalHitKind::Page,
                    title,
                    context,
                    snippet,
                    file_path,
                    page_id,
                    block_id: String::new(),
                    favorite,
                    match_start: 0,
                    match_end: 0,
                });
            }
        }

        // Database items: row pages whose parent is a database page.
        {
            let mut stmt = self.conn.prepare(
                "SELECT p.file_path, p.page_id, p.title,
                        snippet(pages_fts, 2, '[', ']', '...', 10), d.title, p.favorite
                 FROM indexed_pages p
                 JOIN pages_fts f ON f.page_id = p.page_id
                 JOIN indexed_databases d ON d.page_id = p.parent_id
                 WHERE pages_fts MATCH ?1
                 ORDER BY bm25(pages_fts, 0.0, 10.0, 1.0)
                 LIMIT ?2",
            )?;
            let rows =
                stmt.query_map(params![expression, (limit * 6).max(limit) as i64], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)? != 0,
                    ))
                })?;
            let mut taken = 0usize;
            for row in rows {
                if taken >= limit {
                    break;
                }
                let (file_path, page_id, title, snippet, context, favorite) = row?;
                if !title_matches(&title, &terms) {
                    continue;
                }
                taken += 1;
                out.push(GlobalHit {
                    kind: GlobalHitKind::DatabaseItem,
                    title,
                    context,
                    snippet,
                    file_path,
                    page_id,
                    block_id: String::new(),
                    favorite,
                    match_start: 0,
                    match_end: 0,
                });
            }
        }

        // Occurrences: every matched term occurrence in matching
        // blocks, one hit per occurrence. The title is the exact
        // matched line (windowed around the match for long lines);
        // match_start/end give the byte range within the block's
        // plain text so activation can select the matched word.
        {
            let cap = (limit * 4).max(limit);
            let mut stmt = self.conn.prepare(
                "SELECT page_id, block_id, file_path, title, body
                 FROM blocks_fts
                 WHERE blocks_fts MATCH ?1 AND block_id != ''
                 ORDER BY bm25(blocks_fts, 0.0, 0.0, 0.0, 2.0, 1.0)
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![expression, cap as i64], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })?;
            let mut taken = 0usize;
            for row in rows {
                if taken >= cap {
                    break;
                }
                let (page_id, block_id, file_path, page_title, body) = row?;
                let lower_body = body.to_lowercase();
                let mut ranges: Vec<(usize, usize)> = Vec::new();
                for term in &terms {
                    let needle = term.to_lowercase();
                    if needle.is_empty() {
                        continue;
                    }
                    let mut from = 0;
                    while from < lower_body.len() {
                        match lower_body[from..].find(&needle) {
                            Some(pos) => {
                                ranges.push((from + pos, from + pos + needle.len()));
                                from += pos + needle.len().max(1);
                            }
                            None => break,
                        }
                    }
                }
                ranges.sort_unstable();
                ranges.dedup_by_key(|r| r.0);
                for (mstart, mend) in ranges {
                    if taken >= cap {
                        break;
                    }
                    if mstart >= body.len() || !body.is_char_boundary(mstart) {
                        continue;
                    }
                    let line_start = body[..mstart].rfind('\n').map(|i| i + 1).unwrap_or(0);
                    let line_end = body[mstart..]
                        .find('\n')
                        .map(|i| mstart + i)
                        .unwrap_or(body.len());
                    let line = &body[line_start..line_end];
                    let clean = line.trim();
                    let prefix = &line[..(mstart - line_start).min(line.len())];
                    let match_char = prefix.trim_start().chars().count();
                    let total = clean.chars().count();
                    let title: String = if total <= 110 {
                        clean.to_owned()
                    } else {
                        let start = match_char.saturating_sub(40);
                        let window: String = clean.chars().skip(start).take(110).collect();
                        format!(
                            "{}{}{}",
                            if start > 0 { "\u{2026}" } else { "" },
                            window,
                            if start + 110 < total { "\u{2026}" } else { "" }
                        )
                    };
                    out.push(GlobalHit {
                        kind: GlobalHitKind::Block,
                        snippet: title.clone(),
                        title,
                        context: page_title.clone(),
                        file_path: file_path.clone(),
                        page_id: page_id.clone(),
                        block_id: block_id.clone(),
                        favorite: false,
                        match_start: mstart,
                        match_end: mend.min(body.len()),
                    });
                    taken += 1;
                }
            }
        }

        // Files: every term must appear in the name or its directory.
        {
            let mut sql = String::from("SELECT path, name, dir FROM library_files WHERE 1=1");
            for _ in &terms {
                sql.push_str(" AND (name LIKE ? ESCAPE '\\' OR dir LIKE ? ESCAPE '\\')");
            }
            sql.push_str(" ORDER BY name LIMIT ?");
            let mut stmt = self.conn.prepare(&sql)?;
            let pattern: Vec<String> = terms
                .iter()
                .map(|t| format!("%{}%", escape_like(t)))
                .collect();
            // rusqlite positional params: build a slice of Values.
            let mut params_vec: Vec<rusqlite::types::Value> = Vec::new();
            for p in &pattern {
                params_vec.push(rusqlite::types::Value::Text(p.clone()));
                params_vec.push(rusqlite::types::Value::Text(p.clone()));
            }
            params_vec.push(rusqlite::types::Value::Integer(limit as i64));
            let param_refs: Vec<&dyn rusqlite::ToSql> = params_vec
                .iter()
                .map(|v| v as &dyn rusqlite::ToSql)
                .collect();
            let rows = stmt.query_map(rusqlite::params_from_iter(param_refs.iter()), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (path, name, dir) = row?;
                out.push(GlobalHit {
                    kind: GlobalHitKind::File,
                    title: name,
                    context: dir,
                    snippet: String::new(),
                    file_path: path,
                    page_id: String::new(),
                    block_id: String::new(),
                    favorite: false,
                    match_start: 0,
                    match_end: 0,
                });
            }
        }

        // Folders: distinct directories of indexed files (plus
        // directories of .templ pages) whose full path matches.
        {
            let needle = terms.join(" ");
            let like = format!("%{}%", escape_like(&needle));
            let mut dirs: std::collections::HashSet<String> = std::collections::HashSet::new();
            {
                let mut stmt = self.conn.prepare(
                    "SELECT DISTINCT dir FROM library_files WHERE dir LIKE ?1 ESCAPE '\\'",
                )?;
                let rows = stmt.query_map(params![like], |row| row.get::<_, String>(0))?;
                for row in rows.flatten() {
                    // Every term should appear somewhere in the path.
                    if terms
                        .iter()
                        .all(|t| row.to_lowercase().contains(&t.to_lowercase()))
                    {
                        dirs.insert(row);
                    }
                }
            }
            {
                let mut stmt = self.conn.prepare(
                    "SELECT DISTINCT file_path FROM indexed_pages WHERE file_path LIKE ?1 ESCAPE '\\'",
                )?;
                let rows = stmt.query_map(params![like], |row| row.get::<_, String>(0))?;
                for row in rows.flatten() {
                    if let Some(parent) = Path::new(&row).parent() {
                        let dir = parent.to_string_lossy().into_owned();
                        if terms
                            .iter()
                            .all(|t| dir.to_lowercase().contains(&t.to_lowercase()))
                        {
                            dirs.insert(dir);
                        }
                    }
                }
            }
            let mut sorted: Vec<String> = dirs.into_iter().collect();
            sorted.sort();
            for dir in sorted.into_iter().take(limit) {
                let name = Path::new(&dir)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| dir.clone());
                let parent = Path::new(&dir)
                    .parent()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                out.push(GlobalHit {
                    kind: GlobalHitKind::Folder,
                    title: name,
                    context: parent,
                    snippet: String::new(),
                    file_path: dir,
                    page_id: String::new(),
                    block_id: String::new(),
                    favorite: false,
                    match_start: 0,
                    match_end: 0,
                });
            }
        }
        Ok(out)
    }
}
