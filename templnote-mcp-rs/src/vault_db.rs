use rusqlite::{Connection, OpenFlags, params};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
pub struct VaultItem {
    pub id: i64,
    pub kind: String,
    pub path: String,
    pub rel_path: String,
    pub name: String,
    pub parent_folder: String,
    pub ext: String,
    pub size_bytes: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct VaultBlock {
    pub item_id: i64,
    pub path: String,
    pub title: String,
    pub block_id: String,
    pub body: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchHit {
    pub item_id: i64,
    pub kind: String,
    pub path: String,
    pub block_id: String,
    pub title: String,
    pub snippet: String,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RelatedLink {
    pub direction: String,
    pub path_or_target: String,
    pub link_type: String,
}

pub struct VaultDb {
    conn: Connection,
}

impl VaultDb {
    pub fn open_default(documents_root: &Path) -> Result<Self, rusqlite::Error> {
        let db_path = default_db_path(documents_root);
        Self::open_read_only(&db_path)
    }

    pub fn open_read_only(db_path: &Path) -> Result<Self, rusqlite::Error> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
        let conn = Connection::open_with_flags(db_path, flags)?;
        conn.busy_timeout(std::time::Duration::from_millis(2000))?;
        Ok(Self { conn })
    }

    /// Lexical search across the current (trigram-only) index schema.
    ///
    /// The desktop app no longer maintains a `search_bm25` table: it matches
    /// item metadata in memory and arbitrary substrings through the FTS5
    /// `search_trigram` table. Mirror that here so the MCP keeps working after
    /// the app rebuilds the index.
    pub fn search_lexical(
        &self,
        query: &str,
        kind: Option<&str>,
        folder: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SearchHit>, rusqlite::Error> {
        let terms: Vec<String> = query
            .split_whitespace()
            .map(|t| t.to_lowercase())
            .filter(|t| !t.is_empty())
            .collect();
        if terms.is_empty() {
            return Ok(Vec::new());
        }

        let mut hits = self.search_metadata(&terms, kind, folder, limit)?;
        for hit in self.search_trigram(query, kind, folder, limit)? {
            // One result per document, like the desktop index: a metadata hit
            // already represents the whole file.
            if !hits.iter().any(|h| h.path.eq_ignore_ascii_case(&hit.path)) {
                hits.push(hit);
            }
            if hits.len() >= limit {
                break;
            }
        }
        hits.truncate(limit);
        Ok(hits)
    }

    /// Match document titles and relative paths, covering queries shorter than
    /// the three characters required by the trigram tokenizer.
    fn search_metadata(
        &self,
        terms: &[String],
        kind: Option<&str>,
        folder: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SearchHit>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT id, kind, path, rel_path, name
             FROM items",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;

        let mut hits = Vec::new();
        for row in rows {
            let (item_id, item_kind, path, rel_path, name) = row?;
            if kind.is_some_and(|k| k != item_kind) {
                continue;
            }
            if folder.is_some_and(|f| !path.contains(f)) {
                continue;
            }

            let name_lower = name.to_lowercase();
            let rel_lower = rel_path.to_lowercase();
            if !terms
                .iter()
                .all(|term| name_lower.contains(term) || rel_lower.contains(term))
            {
                continue;
            }

            let score = if name_lower == terms[0] {
                100.0
            } else if name_lower.contains(&terms[0]) {
                60.0
            } else {
                40.0
            };
            hits.push(SearchHit {
                item_id,
                kind: item_kind,
                path,
                block_id: String::new(),
                title: name,
                snippet: rel_path,
                score,
            });
            if hits.len() >= limit {
                break;
            }
        }
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.title.cmp(&b.title))
        });
        Ok(hits)
    }

    pub fn search_trigram(
        &self,
        query: &str,
        kind: Option<&str>,
        folder: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SearchHit>, rusqlite::Error> {
        let all_terms: Vec<String> = query
            .split_whitespace()
            .map(|t| t.to_lowercase())
            .filter(|t| !t.is_empty())
            .collect();
        let fts_terms: Vec<String> = all_terms
            .iter()
            .filter(|t| t.chars().count() >= 3)
            .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
            .collect();
        if fts_terms.is_empty() {
            return Ok(Vec::new());
        }
        let fts_query = fts_terms.join(" AND ");

        let mut sql = String::from(
            "SELECT item_id, kind, path, block_id, title, body
             FROM search_trigram
             WHERE search_trigram MATCH ?1",
        );
        if kind.is_some() {
            sql.push_str(" AND kind = ?2");
        }
        if folder.is_some() {
            sql.push_str(" AND path LIKE ?3");
        }
        sql.push_str(" ORDER BY bm25(search_trigram) ASC LIMIT ?4");

        let folder_pattern = folder.map(|f| format!("%{}%", f));
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![
                fts_query,
                kind.unwrap_or(""),
                folder_pattern.as_deref().unwrap_or(""),
                (limit.saturating_mul(4)) as i64
            ],
            |row| {
                Ok((
                    SearchHit {
                        item_id: row.get(0)?,
                        kind: row.get(1)?,
                        path: row.get(2)?,
                        block_id: row.get(3)?,
                        title: row.get(4)?,
                        snippet: String::new(),
                        score: 1.0,
                    },
                    row.get::<_, String>(5)?,
                ))
            },
        )?;

        let mut hits = Vec::new();
        for row in rows {
            let (mut hit, body) = row?;
            // Short terms are not part of the FTS query, so still require
            // every query term to appear in the block or its title.
            let title_lower = hit.title.to_lowercase();
            let body_lower = body.to_lowercase();
            if all_terms
                .iter()
                .all(|term| body_lower.contains(term) || title_lower.contains(term))
            {
                hit.snippet = truncate_with_ellipsis(&body, 160);
                hits.push(hit);
            }
            if hits.len() >= limit {
                break;
            }
        }
        Ok(hits)
    }

    pub fn get_outline(&self, path: &str) -> Result<Vec<VaultBlock>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT i.id, i.path, i.name, b.block_id, b.body
             FROM blocks b
             JOIN items i ON i.id = b.item_id
             WHERE i.path = ?1 OR i.rel_path = ?1
             ORDER BY b.id ASC",
        )?;
        let rows = stmt.query_map(params![path], |row| {
            Ok(VaultBlock {
                item_id: row.get(0)?,
                path: row.get(1)?,
                title: row.get(2)?,
                block_id: row.get(3)?,
                body: row.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for b in rows {
            let block = b?;
            let trimmed = block.body.trim_start();
            if trimmed.starts_with('#')
                || trimmed.starts_with("INT.")
                || trimmed.starts_with("EXT.")
                || trimmed.starts_with("ACT ")
                || trimmed.starts_with("SCENE ")
            {
                out.push(block);
            }
        }
        Ok(out)
    }

    pub fn read_blocks(
        &self,
        path: &str,
        block_id: Option<&str>,
        before: usize,
        after: usize,
    ) -> Result<Vec<VaultBlock>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT i.id, i.path, i.name, b.block_id, b.body
             FROM blocks b
             JOIN items i ON i.id = b.item_id
             WHERE i.path = ?1 OR i.rel_path = ?1
             ORDER BY b.id ASC",
        )?;
        let all: Vec<VaultBlock> = stmt
            .query_map(params![path], |row| {
                Ok(VaultBlock {
                    item_id: row.get(0)?,
                    path: row.get(1)?,
                    title: row.get(2)?,
                    block_id: row.get(3)?,
                    body: row.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;

        if let Some(target) = block_id
            && let Some(idx) = all.iter().position(|b| b.block_id == target)
        {
            let start = idx.saturating_sub(before);
            let end = (idx + after + 1).min(all.len());
            return Ok(all[start..end].to_vec());
        }
        let end = (before + after + 1).min(all.len());
        Ok(all[..end].to_vec())
    }

    pub fn list_items(
        &self,
        folder: Option<&str>,
        kind: Option<&str>,
        sort: &str,
        limit: usize,
    ) -> Result<Vec<VaultItem>, rusqlite::Error> {
        let order = match sort {
            "name_asc" => "name ASC",
            _ => "updated_at DESC",
        };
        let sql = format!(
            "SELECT id, kind, path, rel_path, name, parent_folder, ext, size_bytes, updated_at
             FROM items
             WHERE (?1 = '' OR parent_folder = ?1)
               AND (?2 = '' OR kind = ?2)
             ORDER BY {order}
             LIMIT ?3"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![folder.unwrap_or(""), kind.unwrap_or(""), limit as i64],
            |row| {
                Ok(VaultItem {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    path: row.get(2)?,
                    rel_path: row.get(3)?,
                    name: row.get(4)?,
                    parent_folder: row.get(5)?,
                    ext: row.get(6)?,
                    size_bytes: row.get(7)?,
                    updated_at: row.get(8)?,
                })
            },
        )?;
        rows.collect()
    }

    /// Outgoing and incoming links for a document.
    ///
    /// The app parses `[[wiki]]` and `[text](file.md)` links from block text on
    /// demand (see `GraphView`) instead of persisting a `links` table, so do the
    /// same against the indexed blocks.
    pub fn get_related(&self, path: &str) -> Result<Vec<RelatedLink>, rusqlite::Error> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, path, rel_path, name FROM items")?;
        let items: Vec<ItemRef> = stmt
            .query_map([], |row| {
                let path: String = row.get(1)?;
                Ok(ItemRef {
                    id: row.get(0)?,
                    file_name: Path::new(&path)
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or_default()
                        .to_string(),
                    path,
                    rel_path: row.get(2)?,
                    name: row.get(3)?,
                })
            })?
            .collect::<Result<_, _>>()?;

        let Some(target) = items.iter().find(|item| {
            item.path.eq_ignore_ascii_case(path) || item.rel_path.eq_ignore_ascii_case(path)
        }) else {
            return Ok(Vec::new());
        };

        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();

        // Outgoing links from the target document's blocks.
        let mut stmt = self
            .conn
            .prepare("SELECT body FROM blocks WHERE item_id = ?1")?;
        let bodies = stmt
            .query_map(params![target.id], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        for body in bodies {
            for (raw_target, link_type) in extract_link_targets(&body) {
                let resolved = resolve_link(&items, &raw_target);
                let (path_or_target, resolved_id) = match resolved {
                    Some(item) => (item.rel_path.clone(), Some(item.id)),
                    None => (raw_target, None),
                };
                if resolved_id == Some(target.id) {
                    continue;
                }
                if seen.insert(format!("outgoing:{path_or_target}:{link_type}")) {
                    out.push(RelatedLink {
                        direction: "outgoing".to_string(),
                        path_or_target,
                        link_type: link_type.to_string(),
                    });
                }
            }
        }

        // Incoming links: scan every indexed block and resolve its targets.
        let mut stmt = self.conn.prepare(
            "SELECT i.rel_path, b.body
             FROM blocks b
             JOIN items i ON i.id = b.item_id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (source_path, body) = row?;
            for (raw_target, link_type) in extract_link_targets(&body) {
                if resolve_link(&items, &raw_target).is_some_and(|item| item.id == target.id)
                    && seen.insert(format!("incoming:{source_path}:{link_type}"))
                {
                    out.push(RelatedLink {
                        direction: "incoming".to_string(),
                        path_or_target: source_path.clone(),
                        link_type: link_type.to_string(),
                    });
                }
            }
        }

        Ok(out)
    }

    pub fn load_all_blocks(&self) -> Result<Vec<VaultBlock>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT i.id, i.path, i.name, b.block_id, b.body
             FROM blocks b
             JOIN items i ON i.id = b.item_id
             ORDER BY i.id ASC, b.id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(VaultBlock {
                item_id: row.get(0)?,
                path: row.get(1)?,
                title: row.get(2)?,
                block_id: row.get(3)?,
                body: row.get(4)?,
            })
        })?;
        rows.collect()
    }
}

struct ItemRef {
    id: i64,
    path: String,
    rel_path: String,
    name: String,
    file_name: String,
}

/// Resolve a link target the same way `GraphView` does: full path, document
/// title, or file name.
fn resolve_link<'a>(items: &'a [ItemRef], target: &str) -> Option<&'a ItemRef> {
    let target = target.trim();
    if target.is_empty() {
        return None;
    }
    if let Some(item) = items.iter().find(|item| {
        item.path.eq_ignore_ascii_case(target) || item.rel_path.eq_ignore_ascii_case(target)
    }) {
        return Some(item);
    }

    let base = Path::new(target)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(target);
    items.iter().find(|item| {
        item.name.eq_ignore_ascii_case(target) || item.file_name.eq_ignore_ascii_case(base)
    })
}

/// Extract `[[wiki]]` and markdown `.md` link targets from block text.
fn extract_link_targets(text: &str) -> Vec<(String, &'static str)> {
    let chars: Vec<char> = text.chars().collect();
    let mut links = Vec::new();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '['
            && i + 1 < chars.len()
            && chars[i + 1] == '['
            && let Some(close) = find_pair(&chars, i + 2, ']', ']')
        {
            let inner: String = chars[i + 2..close].iter().collect();
            let target = inner
                .split(['|', '#'])
                .next()
                .unwrap_or_default()
                .trim()
                .to_string();
            if !target.is_empty() {
                links.push((target, "wiki"));
            }
            i = close + 2;
            continue;
        }

        if chars[i] == ']'
            && i + 1 < chars.len()
            && chars[i + 1] == '('
            && let Some(offset) = chars[i + 2..].iter().position(|&c| c == ')')
        {
            let close = i + 2 + offset;
            let inner: String = chars[i + 2..close].iter().collect();
            let target = inner
                .split('#')
                .next()
                .unwrap_or_default()
                .trim()
                .to_string();
            if !target.is_empty() && target.to_lowercase().ends_with(".md") {
                links.push((target, "markdown"));
            }
            i = close + 1;
            continue;
        }

        i += 1;
    }

    links
}

fn find_pair(chars: &[char], start: usize, first: char, second: char) -> Option<usize> {
    let mut i = start;
    while i + 1 < chars.len() {
        if chars[i] == first && chars[i + 1] == second {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Truncate a UTF-8 string to at most `max_bytes` bytes without splitting a
/// multi-byte character, appending an ellipsis when truncation happens.
pub fn truncate_with_ellipsis(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut truncated = String::with_capacity(end + '…'.len_utf8());
    truncated.push_str(&text[..end]);
    truncated.push('…');
    truncated
}

/// Resolve the Templnote documents directory the same way the desktop app does.
///
/// `TEMPLNOTE_DOCUMENTS_DIR` is an explicit override (point it at the Templnote
/// folder itself, not at the user's Documents folder). Otherwise use the Windows
/// known-folder API so OneDrive-redirected Documents folders resolve correctly.
pub fn default_documents_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("TEMPLNOTE_DOCUMENTS_DIR")
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }

    #[cfg(windows)]
    if let Some(dir) = windows_documents_dir() {
        return dir.join("Templnote");
    }

    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("Documents").join("Templnote")
}

#[cfg(windows)]
fn windows_documents_dir() -> Option<PathBuf> {
    use std::ffi::c_void;
    use std::ptr;
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::{FOLDERID_Documents, SHGetKnownFolderPath};

    unsafe {
        // SHGetKnownFolderPath requires COM to be initialized on the calling
        // thread. `>= 0` covers both S_OK and S_FALSE (already initialized);
        // only those calls need a matching CoUninitialize.
        let com_initialized = CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32) >= 0;

        let mut raw: *mut u16 = ptr::null_mut();
        let hr = SHGetKnownFolderPath(&FOLDERID_Documents, 0, ptr::null_mut(), &mut raw);
        let value = if hr < 0 || raw.is_null() {
            None
        } else {
            let len = (0..).take_while(|&i| *raw.add(i) != 0).count();
            let value = String::from_utf16_lossy(std::slice::from_raw_parts(raw, len));
            if value.is_empty() {
                None
            } else {
                Some(PathBuf::from(value))
            }
        };
        if !raw.is_null() {
            CoTaskMemFree(raw as *const c_void);
        }
        if com_initialized {
            CoUninitialize();
        }
        value
    }
}

pub fn default_cache_dir() -> PathBuf {
    let local_app_data = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    local_app_data.join("Templnote").join("cache")
}

pub fn default_db_path(documents_root: &Path) -> PathBuf {
    let norm = documents_root.to_string_lossy().to_lowercase();
    let mut hasher = Sha256::new();
    hasher.update(norm.as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest
        .iter()
        .take(8)
        .map(|b| format!("{:02x}", b))
        .collect();
    default_cache_dir().join("index").join(format!("{hex}.db"))
}

#[cfg(test)]
mod tests {
    use super::{VaultDb, truncate_with_ellipsis};
    use rusqlite::Connection;

    fn test_db() -> VaultDb {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE items (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                kind TEXT NOT NULL,
                path TEXT NOT NULL UNIQUE COLLATE NOCASE,
                rel_path TEXT NOT NULL,
                name TEXT NOT NULL,
                parent_folder TEXT NOT NULL,
                ext TEXT NOT NULL,
                size_bytes INTEGER NOT NULL,
                mtime_ticks INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE TABLE blocks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                item_id INTEGER NOT NULL,
                block_id TEXT NOT NULL,
                body TEXT NOT NULL
            );
            CREATE VIRTUAL TABLE search_trigram USING fts5(
                item_id UNINDEXED, kind UNINDEXED, path UNINDEXED,
                block_id UNINDEXED, title, body, tokenize = 'trigram'
            );

            INSERT INTO items(id, kind, path, rel_path, name, parent_folder, ext, size_bytes, mtime_ticks, updated_at)
                VALUES
                (1, 'note', 'Work/alpha.templnote', 'Work/alpha.templnote', 'Alpha', 'Work', '.templnote', 0, 0, 0),
                (2, 'text', 'Work/beta.txt', 'Work/beta.txt', 'Beta', 'Work', '.txt', 0, 0, 0),
                (3, 'note', 'Work/gamma.templnote', 'Work/gamma.templnote', 'Gamma', 'Work', '.templnote', 0, 0, 0),
                (4, 'text', 'Work/beta.md', 'Work/beta.md', 'Beta', 'Work', '.md', 0, 0, 0);

            INSERT INTO blocks(item_id, block_id, body) VALUES
                (1, 'b1', 'hello world'),
                (2, 'b2', 'hello again'),
                (3, 'b3', 'See [[Alpha]] and [Beta](Work/beta.md)');

            INSERT INTO search_trigram(item_id, kind, path, block_id, title, body) VALUES
                (1, 'note', 'Work/alpha.templnote', 'b1', 'Alpha', 'hello world'),
                (2, 'text', 'Work/beta.txt', 'b2', 'Beta', 'hello again'),
                (3, 'note', 'Work/gamma.templnote', 'b3', 'Gamma', 'See [[Alpha]] and [Beta](Work/beta.md)');
            "#,
        )
        .unwrap();
        VaultDb { conn }
    }

    #[test]
    fn lexical_search_finds_metadata_and_block_text() {
        let db = test_db();
        let hits = db.search_lexical("alpha", None, None, 10).unwrap();
        assert_eq!(hits.len(), 2);
        // The title match has no block, the body match carries block b3.
        assert!(
            hits.iter()
                .any(|h| h.title == "Alpha" && h.block_id.is_empty())
        );
        assert!(hits.iter().any(|h| h.block_id == "b3"));
    }

    #[test]
    fn lexical_search_matches_short_metadata_terms() {
        let db = test_db();
        // Two characters: too short for the trigram tokenizer, but the title
        // and relative path still match.
        let hits = db.search_lexical("al", None, None, 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "Alpha");
    }

    #[test]
    fn lexical_search_honors_kind_and_folder_filters() {
        let db = test_db();
        let notes = db.search_lexical("hello", Some("note"), None, 10).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].path, "Work/alpha.templnote");
        assert!(
            db.search_lexical("hello", Some("media"), None, 10)
                .unwrap()
                .is_empty()
        );
        assert!(
            db.search_lexical("hello", None, Some("Elsewhere/"), 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn trigram_search_requires_every_term() {
        let db = test_db();
        assert_eq!(db.search_trigram("hello", None, None, 10).unwrap().len(), 2);
        assert!(
            db.search_trigram("hello missing", None, None, 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn related_returns_outgoing_wiki_and_markdown_links() {
        let db = test_db();
        let links = db.get_related("Work/gamma.templnote").unwrap();
        assert!(links.iter().any(|l| l.direction == "outgoing"
            && l.path_or_target == "Work/alpha.templnote"
            && l.link_type == "wiki"));
        assert!(links.iter().any(|l| l.direction == "outgoing"
            && l.path_or_target == "Work/beta.md"
            && l.link_type == "markdown"));
    }

    #[test]
    fn related_returns_incoming_links() {
        let db = test_db();
        let links = db.get_related("Work/alpha.templnote").unwrap();
        assert!(
            links
                .iter()
                .any(|l| l.direction == "incoming" && l.path_or_target == "Work/gamma.templnote")
        );
    }

    #[test]
    fn keeps_text_that_fits() {
        assert_eq!(truncate_with_ellipsis("hello", 5), "hello");
        assert_eq!(truncate_with_ellipsis("hello", 10), "hello");
    }

    #[test]
    fn truncates_ascii_at_exact_limit() {
        assert_eq!(truncate_with_ellipsis("abcdef", 3), "abc…");
    }

    #[test]
    fn never_splits_multibyte_characters() {
        // 你 = 3 UTF-8 bytes. A 4-byte budget lands inside the second character.
        assert_eq!(truncate_with_ellipsis("你好世界", 4), "你…");
        assert_eq!(truncate_with_ellipsis("你好世界", 5), "你…");
        assert_eq!(truncate_with_ellipsis("你好世界", 6), "你好…");
        // Budget smaller than the first character.
        assert_eq!(truncate_with_ellipsis("你好", 2), "…");
    }

    #[test]
    fn never_splits_four_byte_emoji() {
        assert_eq!(truncate_with_ellipsis("a😀b", 2), "a…");
        assert_eq!(truncate_with_ellipsis("a😀b", 5), "a😀…");
    }
}
