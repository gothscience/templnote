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
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchHit {
    pub file_path: String,
    pub page_id: String,
    pub title: String,
    pub snippet: String,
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
            let path = entry.path();
            if path.is_dir() {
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
                 USING fts5(page_id UNINDEXED, title, body);",
        )?;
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
        let mut pages: Vec<(String, Option<String>, String, i64, u64, String)> = Vec::new();
        let mut databases: Vec<(String, String)> = Vec::new();
        if let Ok(conn) =
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT id, parent_id, title, updated_at, revision
                 FROM pages ORDER BY created_at ASC",
            ) {
                let rows = stmt.query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)? as u64,
                    ))
                });
                if let Ok(rows) = rows {
                    for row in rows.flatten() {
                        let (page_id, parent_id, title, updated_at, revision) = row;
                        let mut body = String::new();
                        if let Ok(mut block_stmt) = conn.prepare(
                            "SELECT content_json FROM blocks WHERE page_id = ?1 ORDER BY pos ASC",
                        ) && let Ok(block_rows) =
                            block_stmt.query_map(params![page_id], |brow| brow.get::<_, String>(0))
                        {
                            for brow in block_rows.flatten() {
                                if let Ok(segments) = serde_json::from_str::<Vec<SegmentDto>>(&brow)
                                {
                                    for segment in &segments {
                                        body.push_str(&segment.text);
                                    }
                                    body.push('\n');
                                }
                            }
                        }
                        pages.push((page_id, parent_id, title, updated_at, revision, body));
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
        for (page_id, parent_id, title, updated_at, revision, body) in &pages {
            tx.execute(
                "INSERT INTO indexed_pages (file_path, page_id, parent_id, title, updated_at, revision)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![path_str, page_id, parent_id, title, updated_at, *revision as i64],
            )?;
            tx.execute(
                "INSERT INTO pages_fts (page_id, title, body) VALUES (?1, ?2, ?3)",
                params![page_id, title, body],
            )?;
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
        Ok(files.len())
    }

    pub fn list_pages(&self) -> Result<Vec<IndexedPage>> {
        let mut stmt = self.conn.prepare(
            "SELECT file_path, page_id, parent_id, title, updated_at, revision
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
}
