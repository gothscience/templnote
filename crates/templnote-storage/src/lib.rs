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
mod db_query;
mod dto;
mod import;
mod index;

pub use db_query::{QueryResult, RowGroup, effective_value, query_rows};
pub use dto::{
    AttachmentData, AttachmentSummary, BlockDto, BlockUpsert, DatabaseDto, DatabaseRefDto,
    DatabaseViewConfig, DatabaseViewDto, DatabaseViewKind, FilterOp, PageData, PageSummary,
    PropertyDef, PropertyFilter, PropertySort, RowDto, SegmentDto, TableDataDto,
    VALID_PROPERTY_KINDS, block_to_dto,
};
pub use import::{import_markdown_file, parse_markdown_document};
pub use index::{
    GlobalHit, GlobalHitKind, IndexedPage, LibraryIndex, LinkRef, SearchHit, scan_all_files,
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

/// The user's system trash directory (`$XDG_DATA_HOME/Trash` or
/// `~/.local/share/Trash`), per the freedesktop trash spec.
pub fn system_trash_dir() -> Option<PathBuf> {
    if let Ok(data) = std::env::var("XDG_DATA_HOME")
        && !data.trim().is_empty()
    {
        return Some(PathBuf::from(data).join("Trash"));
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
    {
        return Some(PathBuf::from(home).join(".local/share/Trash"));
    }
    None
}

/// Moves `path` (file or directory) into the system trash and
/// returns the destination. This is the ONLY deletion mechanism
/// for filesystem items: there is no app-private trash folder.
pub fn move_to_system_trash(path: &Path) -> Result<PathBuf> {
    let trash_dir = system_trash_dir().ok_or_else(|| {
        StorageError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no XDG_DATA_HOME or HOME to locate the system trash",
        ))
    })?;
    move_to_system_trash_at(path, &trash_dir)
}

/// `move_to_system_trash` with an explicit trash directory
/// (`<trash_dir>/files` + `<trash_dir>/info`, created as needed).
pub fn move_to_system_trash_at(path: &Path, trash_dir: &Path) -> Result<PathBuf> {
    let files_dir = trash_dir.join("files");
    let info_dir = trash_dir.join("info");
    std::fs::create_dir_all(&files_dir)?;
    std::fs::create_dir_all(&info_dir)?;
    let absolute: PathBuf = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "item".to_owned());
    // First free slot: name, name.1, name.2, ...
    let mut dest_name = name.clone();
    let mut counter = 0u32;
    while files_dir.join(&dest_name).symlink_metadata().is_ok()
        || info_dir
            .join(format!("{dest_name}.trashinfo"))
            .symlink_metadata()
            .is_ok()
    {
        counter += 1;
        dest_name = format!("{name}.{counter}");
    }
    let dest = files_dir.join(&dest_name);
    let info_path = info_dir.join(format!("{dest_name}.trashinfo"));
    let info_text = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        percent_encode_path(&absolute),
        deletion_date_now()
    );
    std::fs::write(&info_path, info_text)?;
    match move_path(path, &dest) {
        Ok(()) => Ok(dest),
        Err(e) => {
            let _ = std::fs::remove_file(&info_path);
            Err(e)
        }
    }
}

/// Freedesktop-spec percent-encoding for `.trashinfo` paths:
/// unreserved bytes and `/` pass through, everything else `%XX`.
fn percent_encode_path(path: &Path) -> String {
    let mut out = String::with_capacity(path.as_os_str().len() * 2);
    for byte in path.as_os_str().as_encoded_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'.' | b'_' | b'~' | b'-' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Rename, falling back to copy+delete across filesystems.
fn move_path(src: &Path, dest: &Path) -> Result<()> {
    match std::fs::rename(src, dest) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {
            copy_recursive(src, dest)?;
            let meta = std::fs::symlink_metadata(src)?;
            if meta.is_dir() && !meta.file_type().is_symlink() {
                std::fs::remove_dir_all(src)?;
            } else {
                std::fs::remove_file(src)?;
            }
            Ok(())
        }
        Err(e) => Err(StorageError::Io(e)),
    }
}

fn copy_recursive(src: &Path, dest: &Path) -> Result<()> {
    let meta = std::fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(src)?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, dest)?;
        #[cfg(not(unix))]
        return Err(StorageError::Io(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            format!("cannot copy symlink across devices: {}", src.display()),
        )));
        return Ok(());
    }
    if meta.is_dir() {
        std::fs::create_dir_all(dest)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &dest.join(entry.file_name()))?;
        }
        return Ok(());
    }
    std::fs::copy(src, dest)?;
    Ok(())
}

/// Unix seconds → (year, month, day, hour, minute, second) UTC,
/// proleptic Gregorian (Howard Hinnant's civil-from-days
/// algorithm). Single implementation shared by `.trashinfo`
/// timestamps here and the GUI's daily-note dates.
pub fn civil_from_unix(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = if month <= 2 { y + 1 } else { y };
    (
        year,
        month,
        day,
        (tod / 3600) as u32,
        ((tod % 3600) / 60) as u32,
        (tod % 60) as u32,
    )
}

/// `YYYY-MM-DDTHH:MM:SS` in UTC now (the `.trashinfo` date is
/// display metadata for trash/restore tools).
fn deletion_date_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (y, mo, d, h, mi, s) = civil_from_unix(secs);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}")
}

/// Resolves a user-supplied location to a database file: paths
/// ending in `.db`/`.templ` are taken as the file itself,
/// anything else is treated as a directory containing
/// `Untitled.templ`.
/// Default app-managed data directory: `$XDG_DATA_HOME/templnote` if set
/// and absolute, otherwise `~/.local/share/templnote`.
pub fn default_data_dir() -> PathBuf {
    let data_home = std::env::var("XDG_DATA_HOME")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|home| Path::new(&home).join(".local").join("share"))
        })
        .unwrap_or_else(|| PathBuf::from("."));
    data_home.join("templnote")
}

/// Default single workspace database path:
/// `$TEMPLNOTE_WORKSPACE` if set, otherwise `~/.local/share/templnote/workspace.db`.
pub fn default_workspace_db_path() -> PathBuf {
    if let Ok(value) = std::env::var("TEMPLNOTE_WORKSPACE")
        && !value.is_empty()
    {
        return resolve_workspace_db(Path::new(&value));
    }
    default_data_dir().join("workspace.db")
}

fn attachment_ext(filename: &str, mime: &str) -> String {
    if let Some(ext) = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .filter(|e| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric()))
    {
        return ext;
    }
    match mime {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "application/pdf" => "pdf",
        _ => "bin",
    }
    .to_owned()
}

pub fn resolve_workspace_db(path: &Path) -> PathBuf {
    if path
        .extension()
        .is_some_and(|ext| ext == "db" || ext == "templ")
    {
        path.to_path_buf()
    } else {
        path.join("workspace.db")
    }
}

/// Default library directory: `$TEMPLNOTE_WORKSPACE` if set (a file
/// path resolves to its parent directory), otherwise
/// `~/Documents/templnote` (honouring `XDG_DOCUMENTS_DIR` when absolute).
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
    let current_name = documents.join("templnote");
    let legacy_name = documents.join("Templnote");
    if current_name.exists() || !legacy_name.exists() {
        current_name
    } else {
        legacy_name
    }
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

/// Unlinks symlinked SQLite sidecars (-wal/-shm/-journal) next
/// to `db_path` so WAL writes cannot escape through a planted
/// link; SQLite recreates them. The link itself is removed,
/// never its target. Shared by workspace and library-index opens.
pub(crate) fn unlink_symlinked_sidecars(db_path: &Path) {
    for suffix in ["-wal", "-shm", "-journal"] {
        let side = PathBuf::from(format!("{}{suffix}", db_path.to_string_lossy()));
        if side
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            let _ = std::fs::remove_file(&side);
        }
    }
}

impl Workspace {
    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// Directory where file-backed attachment originals are stored
    /// (`<db_parent>/attachments`).
    pub fn attachments_dir(&self) -> PathBuf {
        self.db_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("attachments")
    }

    /// Resolves the full on-disk path for a stored relative attachment path,
    /// rejecting absolute paths, parent traversal (`..`), and symlinks outside
    /// `attachments_dir()`.
    pub fn attachment_file_path(&self, rel_path: &str) -> Result<PathBuf> {
        let rel = Path::new(rel_path);
        if rel.is_absolute()
            || rel.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir
                        | std::path::Component::RootDir
                        | std::path::Component::Prefix(_)
                )
            })
        {
            return Err(StorageError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("invalid attachment rel_path: {rel_path}"),
            )));
        }
        let base = self.db_path.parent().unwrap_or_else(|| Path::new("."));
        let full = base.join(rel);
        let att_dir = self.attachments_dir();
        if !full.starts_with(&att_dir) {
            return Err(StorageError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("attachment path escapes attachments dir: {rel_path}"),
            )));
        }
        if full
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err(StorageError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("refusing symlinked attachment: {rel_path}"),
            )));
        }
        Ok(full)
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
    align TEXT NOT NULL DEFAULT 'left',
    font TEXT,
    column_idx INTEGER NOT NULL DEFAULT 0,
    column_weights TEXT,
    database_ref TEXT,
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
    rel_path TEXT,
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
CREATE TABLE database_views (
    id TEXT PRIMARY KEY,
    database_id TEXT NOT NULL REFERENCES databases(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    config_json TEXT NOT NULL,
    pos REAL NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX idx_database_views_db ON database_views(database_id, pos);
CREATE TABLE page_properties (
    page_id TEXT NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    database_id TEXT NOT NULL REFERENCES databases(id) ON DELETE CASCADE,
    property_id TEXT NOT NULL,
    value_json TEXT NOT NULL,
    PRIMARY KEY (page_id, database_id, property_id)
);
CREATE TABLE page_meta (
    page_id TEXT NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    property_id TEXT NOT NULL,
    value_json TEXT NOT NULL,
    PRIMARY KEY (page_id, property_id)
);
CREATE TABLE page_tags (
    page_id TEXT NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    tag TEXT NOT NULL,
    PRIMARY KEY (page_id, tag)
);
CREATE INDEX idx_page_tags_tag ON page_tags(tag);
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
CREATE TABLE database_views (
    id TEXT PRIMARY KEY,
    database_id TEXT NOT NULL REFERENCES databases(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    config_json TEXT NOT NULL,
    pos REAL NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX idx_database_views_db ON database_views(database_id, pos);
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

const MIGRATION_V5_TO_V6: &str = "
ALTER TABLE blocks ADD COLUMN align TEXT NOT NULL DEFAULT 'left';
ALTER TABLE blocks ADD COLUMN font TEXT;
";

const MIGRATION_V6_TO_V7: &str = "
ALTER TABLE blocks ADD COLUMN column_idx INTEGER NOT NULL DEFAULT 0;
ALTER TABLE blocks ADD COLUMN column_weights TEXT;
";

const MIGRATION_V7_TO_V8: &str = "
ALTER TABLE blocks ADD COLUMN database_ref TEXT;
CREATE TABLE IF NOT EXISTS database_views (
    id TEXT PRIMARY KEY,
    database_id TEXT NOT NULL REFERENCES databases(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    config_json TEXT NOT NULL,
    pos REAL NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_database_views_db ON database_views(database_id, pos);
";

const MIGRATION_V4_TO_V5: &str = "
CREATE TABLE IF NOT EXISTS page_meta (
    page_id TEXT NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    property_id TEXT NOT NULL,
    value_json TEXT NOT NULL,
    PRIMARY KEY (page_id, property_id)
);
CREATE TABLE IF NOT EXISTS page_tags (
    page_id TEXT NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    tag TEXT NOT NULL,
    PRIMARY KEY (page_id, tag)
);
CREATE INDEX IF NOT EXISTS idx_page_tags_tag ON page_tags(tag);
";

const MIGRATION_V1_TO_V2: &str = "
ALTER TABLE blocks ADD COLUMN attachment_id TEXT;
CREATE TABLE attachments (
    id TEXT PRIMARY KEY,
    filename TEXT NOT NULL,
    mime TEXT NOT NULL,
    size INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    rel_path TEXT,
    data BLOB NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX idx_attachments_sha256 ON attachments(sha256);
";

impl Workspace {
    pub fn open(path: &Path) -> Result<Self> {
        let db_path = resolve_workspace_db(path);
        // Refuse a symlinked database file: opening it read-write
        // would run migrations/WAL writes into the link target
        // outside the library (crafted extracts). The scanner
        // skips symlinks, so legitimate libraries never need this.
        if db_path
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err(StorageError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("refusing symlinked workspace file: {}", db_path.display()),
            )));
        }
        unlink_symlinked_sidecars(&db_path);
        if let Some(parent) = db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(&db_path)?;
        conn.execute_batch(
            "PRAGMA busy_timeout=5000;
             PRAGMA journal_mode=WAL;
             PRAGMA foreign_keys=ON;
             PRAGMA synchronous=NORMAL;",
        )?;
        let mut workspace = Self { conn, db_path };
        workspace.migrate()?;
        Ok(workspace)
    }

    /// Opens an existing workspace read-only: no migrations, no WAL
    /// writes (used for link hover previews of other files, which
    /// must never mutate the target — the file may be foreign or
    /// read-only media). Fails when the file does not exist.
    pub fn open_read_only(path: &Path) -> Result<Self> {
        let db_path = resolve_workspace_db(path);
        if db_path
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err(StorageError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("refusing symlinked workspace file: {}", db_path.display()),
            )));
        }
        unlink_symlinked_sidecars(&db_path);
        let conn =
            Connection::open_with_flags(&db_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.execute_batch("PRAGMA foreign_keys=ON; PRAGMA query_only=ON;")?;
        Ok(Self { conn, db_path })
    }

    fn migrate(&mut self) -> Result<()> {
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        let res = match version {
            0 => {
                let tx = self.conn.transaction()?;
                tx.execute_batch(SCHEMA_V3)?;
                tx.pragma_update(None, "user_version", 8)?;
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
                tx.execute_batch(MIGRATION_V4_TO_V5)?;
                tx.execute_batch(MIGRATION_V5_TO_V6)?;
                tx.execute_batch(MIGRATION_V6_TO_V7)?;
                tx.execute_batch(MIGRATION_V7_TO_V8)?;
                tx.pragma_update(None, "user_version", 8)?;
                tx.commit()?;
                Ok(())
            }
            2 => {
                let tx = self.conn.transaction()?;
                tx.execute_batch(MIGRATION_V2_TO_V3)?;
                tx.execute_batch(MIGRATION_V3_TO_V4)?;
                tx.execute_batch(MIGRATION_V4_TO_V5)?;
                tx.execute_batch(MIGRATION_V5_TO_V6)?;
                tx.execute_batch(MIGRATION_V6_TO_V7)?;
                tx.execute_batch(MIGRATION_V7_TO_V8)?;
                tx.pragma_update(None, "user_version", 8)?;
                tx.commit()?;
                Ok(())
            }
            3 => {
                let tx = self.conn.transaction()?;
                tx.execute_batch(MIGRATION_V3_TO_V4)?;
                tx.execute_batch(MIGRATION_V4_TO_V5)?;
                tx.execute_batch(MIGRATION_V5_TO_V6)?;
                tx.execute_batch(MIGRATION_V6_TO_V7)?;
                tx.execute_batch(MIGRATION_V7_TO_V8)?;
                tx.pragma_update(None, "user_version", 8)?;
                tx.commit()?;
                Ok(())
            }
            4 => {
                let tx = self.conn.transaction()?;
                tx.execute_batch(MIGRATION_V4_TO_V5)?;
                tx.execute_batch(MIGRATION_V5_TO_V6)?;
                tx.execute_batch(MIGRATION_V6_TO_V7)?;
                tx.execute_batch(MIGRATION_V7_TO_V8)?;
                tx.pragma_update(None, "user_version", 8)?;
                tx.commit()?;
                Ok(())
            }
            5 => {
                let tx = self.conn.transaction()?;
                tx.execute_batch(MIGRATION_V5_TO_V6)?;
                tx.execute_batch(MIGRATION_V6_TO_V7)?;
                tx.execute_batch(MIGRATION_V7_TO_V8)?;
                tx.pragma_update(None, "user_version", 8)?;
                tx.commit()?;
                Ok(())
            }
            6 => {
                let tx = self.conn.transaction()?;
                tx.execute_batch(MIGRATION_V6_TO_V7)?;
                tx.execute_batch(MIGRATION_V7_TO_V8)?;
                tx.pragma_update(None, "user_version", 8)?;
                tx.commit()?;
                Ok(())
            }
            7 => {
                let tx = self.conn.transaction()?;
                tx.execute_batch(MIGRATION_V7_TO_V8)?;
                tx.pragma_update(None, "user_version", 8)?;
                tx.commit()?;
                Ok(())
            }
            8 => Ok(()),
            other => Err(StorageError::UnsupportedSchema(other)),
        };
        res?;
        // Ensure file-backed attachment rel_path column exists on legacy v7 DBs.
        let has_rel_path: bool = self
            .conn
            .prepare("PRAGMA table_info(attachments)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .flatten()
            .any(|name| name == "rel_path");
        if !has_rel_path {
            let _ = self
                .conn
                .execute("ALTER TABLE attachments ADD COLUMN rel_path TEXT", []);
        }
        Ok(())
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
        self.list_pages_limited(None)
    }

    /// Like `list_pages`, capped at `limit` rows via SQL LIMIT
    /// when given (MCP read-side output bound).
    pub fn list_pages_limited(&self, limit: Option<usize>) -> Result<Vec<PageSummary>> {
        let sql = if limit.is_some() {
            "SELECT p.id, p.parent_id, p.title, p.archived, p.favorite, p.revision, p.updated_at,
                    (SELECT COUNT(*) FROM blocks b WHERE b.page_id = p.id)
             FROM pages p
             ORDER BY p.updated_at DESC, p.created_at DESC LIMIT ?1"
        } else {
            "SELECT p.id, p.parent_id, p.title, p.archived, p.favorite, p.revision, p.updated_at,
                    (SELECT COUNT(*) FROM blocks b WHERE b.page_id = p.id)
             FROM pages p
             ORDER BY p.updated_at DESC, p.created_at DESC"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let mut qparams: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(n) = limit {
            qparams.push(rusqlite::types::Value::Integer(n as i64));
        }
        let rows = stmt.query_map(rusqlite::params_from_iter(qparams.iter()), |row| {
            Ok(PageSummary {
                id: row.get(0)?,
                parent_id: row.get(1)?,
                title: row.get(2)?,
                archived: row.get::<_, i64>(3)? != 0,
                favorite: row.get::<_, i64>(4)? != 0,
                revision: row.get::<_, i64>(5)?.max(0) as u64,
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
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get::<_, i64>(2)?.max(0) as u64,
                    ))
                },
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
                    table_data, callout_kind, collapsed, align, font,
                    parent_block_id, column_idx, column_weights, database_ref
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
                row.get::<_, Option<String>>(10)?,
                row.get::<_, Option<String>>(11)?,
                row.get::<_, Option<String>>(12)?,
                row.get::<_, i64>(13)?,
                row.get::<_, Option<String>>(14)?,
                row.get::<_, Option<String>>(15)?,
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
                align,
                font,
                parent_id,
                column_idx,
                column_weights_json,
                database_ref_json,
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
            let column_weights: Vec<f32> = column_weights_json
                .as_deref()
                .and_then(|j| serde_json::from_str(j).ok())
                .unwrap_or_default();
            let database_ref: Option<DatabaseRefDto> = database_ref_json
                .as_deref()
                .and_then(|j| serde_json::from_str(j).ok());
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
                align,
                font,
                parent_id,
                column: column_idx.max(0) as u32,
                columns: None,
                column_weights,
                database_ref,
                content,
            });
        }
        // Assemble Columns containers: children (rows with
        // parent_block_id set) group by column_idx under their
        // container, preserving pos order within each column.
        let mut tops: Vec<BlockDto> = Vec::new();
        let mut children: std::collections::HashMap<String, Vec<BlockDto>> =
            std::collections::HashMap::new();
        for dto in blocks {
            match &dto.parent_id {
                Some(parent) => children.entry(parent.clone()).or_default().push(dto),
                None => tops.push(dto),
            }
        }
        for top in &mut tops {
            if top.kind == "columns" {
                let kids = children.remove(&top.id).unwrap_or_default();
                let mut by_col: std::collections::BTreeMap<u32, Vec<BlockDto>> =
                    std::collections::BTreeMap::new();
                let mut max_col = top.column_weights.len();
                for kid in kids {
                    max_col = max_col.max(kid.column as usize + 1);
                    by_col.entry(kid.column).or_default().push(kid);
                }
                let mut cols: Vec<Vec<BlockDto>> = vec![Vec::new(); max_col];
                for (c, col_kids) in by_col {
                    if let Some(slot) = cols.get_mut(c as usize) {
                        *slot = col_kids;
                    }
                }
                top.columns = Some(cols);
            }
        }
        // Anything left in the children map never found its
        // container (missing row, or parent is not a Columns
        // block) — those rows are dropped from the tree.
        let orphan_count: usize = children.values().map(|v| v.len()).sum();
        if orphan_count > 0 {
            eprintln!(
                "Skipping {orphan_count} orphaned column child row(s) on page {page_id} (parent container missing)"
            );
        }
        Ok(tops)
    }

    pub fn get_block(&self, page_id: &str, block_id: &str) -> Result<Option<BlockDto>> {
        fn find(dtos: &[BlockDto], id: &str) -> Option<BlockDto> {
            for dto in dtos {
                if dto.id == id {
                    return Some(dto.clone());
                }
                if let Some(cols) = &dto.columns {
                    for col in cols {
                        if let Some(found) = find(col, id) {
                            return Some(found);
                        }
                    }
                }
            }
            None
        }
        Ok(find(&self.get_blocks(page_id)?, block_id))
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
        Ok(revision.map(|v| v.max(0) as u64))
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
        let actual = actual.max(0) as u64;
        if let Some(expected) = expected_revision
            && expected != actual
        {
            return Err(StorageError::RevisionConflict { expected, actual });
        }
        // Flatten the DTO tree: top-level rows (parent NULL,
        // pos = top index * 1024) plus Columns children
        // (parent = container id, column = column index,
        // pos = index within the column * 1024).
        let mut flat: Vec<(&BlockDto, Option<String>, u32, f64)> = Vec::new();
        for (i, top) in blocks.iter().enumerate() {
            flat.push((top, None, 0, i as f64 * 1024.0));
            if let Some(cols) = &top.columns {
                for (c, col) in cols.iter().enumerate() {
                    for (j, child) in col.iter().enumerate() {
                        // Depth is capped at one container level:
                        // deeper DTO nesting would silently lose
                        // its grandchildren on the next load.
                        if child.columns.is_some() {
                            return Err(StorageError::InvalidBlockType(
                                "nested columns".to_owned(),
                            ));
                        }
                        flat.push((child, Some(top.id.clone()), c as u32, j as f64 * 1024.0));
                    }
                }
            }
        }
        // Persist the SANITIZED form (level clamps, kind-gated
        // fields, table normalization), not the raw input DTOs.
        let flat: Vec<(BlockDto, Option<String>, u32, f64)> = flat
            .iter()
            .map(|(dto, parent_id, column, pos)| {
                Ok((
                    crate::block_to_dto(&dto.to_block()?),
                    parent_id.clone(),
                    *column,
                    *pos,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        for (block, _, _, _) in &flat {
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
                                     callout_kind, collapsed, align, font, column_idx, column_weights, database_ref, content_json, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?19)",
            )?;
            for (block, parent_id, column, pos) in &flat {
                let weights_json = if block.column_weights.is_empty() {
                    None
                } else {
                    Some(serde_json::to_string(&block.column_weights)?)
                };
                let db_ref_json = block
                    .database_ref
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?;
                stmt.execute(params![
                    block.id,
                    page_id,
                    parent_id,
                    pos,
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
                    block.align.as_deref().unwrap_or("left"),
                    block.font,
                    *column as i64,
                    weights_json,
                    db_ref_json,
                    serde_json::to_string(&block.content)?,
                    now,
                ])?;
            }
        }
        let new_revision = actual.saturating_add(1).min(i64::MAX as u64);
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
        let actual = actual.max(0) as u64;
        if let Some(expected) = expected_revision
            && expected != actual
        {
            return Err(StorageError::RevisionConflict { expected, actual });
        }
        if upserts.is_empty() && deleted_ids.is_empty() {
            return Ok(actual);
        }
        // Sanitize once (to_block validation + normalization);
        // attachment existence is checked on the sanitized form
        // (matching save_blocks), not the raw input DTO — and
        // the sanitized DTOs are reused for insertion below.
        let mut sanitized: Vec<BlockDto> = Vec::with_capacity(upserts.len());
        for upsert in upserts {
            if !upsert.pos.is_finite() {
                return Err(StorageError::InvalidBlockType(
                    "block position must be finite".to_owned(),
                ));
            }
            let mut dto = crate::block_to_dto(&upsert.block.to_block()?);
            dto.parent_id = upsert.block.parent_id.clone();
            dto.column = upsert.block.column;
            sanitized.push(dto);
        }
        for block in &sanitized {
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
                                     callout_kind, collapsed, align, font, column_idx, column_weights, database_ref, content_json, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?19)
                 ON CONFLICT(id) DO UPDATE SET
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
                   align = excluded.align,
                   font = excluded.font,
                   column_idx = excluded.column_idx,
                   column_weights = excluded.column_weights,
                   database_ref = excluded.database_ref,
                   content_json = excluded.content_json,
                   updated_at = excluded.updated_at
                 WHERE blocks.page_id = excluded.page_id",
            )?;
            for (upsert, block) in upserts.iter().zip(&sanitized) {
                let weights_json = if block.column_weights.is_empty() {
                    None
                } else {
                    Some(serde_json::to_string(&block.column_weights)?)
                };
                let db_ref_json = block
                    .database_ref
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?;
                stmt.execute(params![
                    block.id,
                    page_id,
                    block.parent_id,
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
                    block.align.as_deref().unwrap_or("left"),
                    block.font,
                    block.column as i64,
                    weights_json,
                    db_ref_json,
                    serde_json::to_string(&block.content)?,
                    now,
                ])?;
            }
        }
        let new_revision = actual.saturating_add(1).min(i64::MAX as u64);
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
        self.list_rows_limited(database_page_id, None)
    }

    /// Like `list_rows`, capped at `limit` rows via SQL LIMIT
    /// when given (MCP read-side output bound).
    pub fn list_rows_limited(
        &self,
        database_page_id: &str,
        limit: Option<usize>,
    ) -> Result<Vec<RowDto>> {
        let Some(database) = self.get_database_for_page(database_page_id)? else {
            return Ok(Vec::new());
        };
        let sql = if limit.is_some() {
            "SELECT id, title, created_at, updated_at FROM pages WHERE parent_id = ?1 ORDER BY created_at ASC, id ASC LIMIT ?2"
        } else {
            "SELECT id, title, created_at, updated_at FROM pages WHERE parent_id = ?1 ORDER BY created_at ASC, id ASC"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let mut qparams: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Text(database_page_id.to_owned())];
        if let Some(n) = limit {
            qparams.push(rusqlite::types::Value::Integer(n as i64));
        }
        let rows = stmt.query_map(rusqlite::params_from_iter(qparams.iter()), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        let mut pages: Vec<(String, String, i64, i64)> = Vec::new();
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
        for (page_id, title, created_at, updated_at) in pages {
            let mut properties = props_by_page.remove(&page_id).unwrap_or_default();
            if let Some(title_id) = &title_property_id {
                properties.insert(title_id.clone(), serde_json::Value::String(title.clone()));
            }
            out.push(RowDto {
                page_id: page_id.clone(),
                parent_id: Some(database_page_id.to_owned()),
                title,
                properties,
                created_at,
                updated_at,
            });
        }
        Ok(out)
    }

    pub fn create_row(&mut self, database_page_id: &str, title: &str) -> Result<RowDto> {
        let page = self.create_child_page(title, database_page_id)?;
        let now = now_ms();
        Ok(RowDto {
            page_id: page.id.clone(),
            parent_id: Some(database_page_id.to_owned()),
            title: page.title,
            properties: Default::default(),
            created_at: now,
            updated_at: now,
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
        let parent_id: Option<String> = self
            .conn
            .query_row(
                "SELECT parent_id FROM pages WHERE id = ?1",
                params![page_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        if parent_id.as_deref() != Some(database.page_id.as_str()) {
            return Err(StorageError::InvalidBlockType(format!(
                "page {page_id} does not belong to database {database_id}"
            )));
        }
        if property.kind == "title" {
            let title = value.as_str().ok_or_else(|| {
                StorageError::InvalidBlockType("title property must be a string".into())
            })?;
            self.rename_page(page_id, title)?;
            return Ok(());
        }
        match property.kind.as_str() {
            "created_time" | "updated_time" => {
                return Err(StorageError::InvalidBlockType(format!(
                    "property '{}' is read-only",
                    property.kind
                )));
            }
            "multi_select" | "relation" => {
                if !value.is_array()
                    || value
                        .as_array()
                        .is_some_and(|arr| arr.iter().any(|v| !v.is_string()))
                {
                    return Err(StorageError::InvalidBlockType(format!(
                        "{} property must be an array of strings",
                        property.kind
                    )));
                }
            }
            "url" => {
                if !value.is_string() && !value.is_null() {
                    return Err(StorageError::InvalidBlockType(
                        "url property must be a string".into(),
                    ));
                }
            }
            _ => {}
        }
        let now = now_ms();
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
        self.conn.execute(
            "UPDATE pages SET updated_at = ?1 WHERE id = ?2",
            params![now, page_id],
        )?;
        Ok(())
    }

    /// Lists all databases in this workspace file.
    pub fn list_databases(&self) -> Result<Vec<DatabaseDto>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, page_id, title, schema_json, created_at, updated_at
             FROM databases ORDER BY updated_at DESC, created_at DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(DatabaseDto {
                id: row.get(0)?,
                page_id: row.get(1)?,
                title: row.get(2)?,
                schema: serde_json::from_str(&row.get::<_, String>(3)?).unwrap_or_default(),
                created_at: row.get(4)?,
                updated_at: row.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Replaces the schema of an existing database.
    pub fn update_database_schema(
        &mut self,
        database_id: &str,
        schema: Vec<PropertyDef>,
    ) -> Result<DatabaseDto> {
        for prop in &schema {
            if !VALID_PROPERTY_KINDS.contains(&prop.kind.as_str()) {
                return Err(StorageError::InvalidBlockType(format!(
                    "invalid property kind: {}",
                    prop.kind
                )));
            }
        }
        let now = now_ms();
        let changed = self.conn.execute(
            "UPDATE databases SET schema_json = ?1, updated_at = ?2 WHERE id = ?3",
            params![serde_json::to_string(&schema)?, now, database_id],
        )?;
        if changed == 0 {
            return Err(StorageError::DatabaseNotFound(database_id.to_owned()));
        }
        self.get_database(database_id)?
            .ok_or_else(|| StorageError::DatabaseNotFound(database_id.to_owned()))
    }

    /// Resolves page IDs to their titles in one query (for `relation` cells).
    pub fn resolve_page_titles(
        &self,
        page_ids: &[String],
    ) -> Result<std::collections::HashMap<String, String>> {
        let mut out = std::collections::HashMap::new();
        if page_ids.is_empty() {
            return Ok(out);
        }
        let placeholders = std::iter::repeat_n("?", page_ids.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!("SELECT id, title FROM pages WHERE id IN ({placeholders})");
        let mut stmt = self.conn.prepare(&sql)?;
        let params: Vec<&dyn rusqlite::ToSql> =
            page_ids.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
        let rows = stmt.query_map(params.as_slice(), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (id, title) = row?;
            out.insert(id, title);
        }
        Ok(out)
    }

    // ----- Saved database views (schema v8) -----

    pub fn list_database_views(&self, database_id: &str) -> Result<Vec<DatabaseViewDto>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, database_id, name, kind, config_json, pos, created_at, updated_at
             FROM database_views WHERE database_id = ?1 ORDER BY pos ASC, created_at ASC",
        )?;
        let rows = stmt.query_map(params![database_id], |row| {
            let kind_str: String = row.get(3)?;
            let cfg_json: String = row.get(4)?;
            Ok(DatabaseViewDto {
                id: row.get(0)?,
                database_id: row.get(1)?,
                name: row.get(2)?,
                kind: DatabaseViewKind::from_name(&kind_str).unwrap_or_default(),
                config: serde_json::from_str(&cfg_json).unwrap_or_default(),
                pos: row.get(5)?,
                created_at: row.get(6)?,
                updated_at: row.get(7)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn create_database_view(
        &mut self,
        database_id: &str,
        name: &str,
        kind: DatabaseViewKind,
        config: DatabaseViewConfig,
    ) -> Result<DatabaseViewDto> {
        if self.get_database(database_id)?.is_none() {
            return Err(StorageError::DatabaseNotFound(database_id.to_owned()));
        }
        let max_pos: f64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(pos), 0.0) FROM database_views WHERE database_id = ?1",
                params![database_id],
                |row| row.get(0),
            )
            .unwrap_or(0.0);
        let pos = max_pos + 1.0;
        let id = generate_id();
        let now = now_ms();
        self.conn.execute(
            "INSERT INTO database_views (id, database_id, name, kind, config_json, pos, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![
                id,
                database_id,
                name,
                kind.name(),
                serde_json::to_string(&config)?,
                pos,
                now
            ],
        )?;
        Ok(DatabaseViewDto {
            id,
            database_id: database_id.to_owned(),
            name: name.to_owned(),
            kind,
            config,
            pos,
            created_at: now,
            updated_at: now,
        })
    }

    pub fn update_database_view(
        &mut self,
        view_id: &str,
        name: &str,
        kind: DatabaseViewKind,
        config: &DatabaseViewConfig,
    ) -> Result<bool> {
        let now = now_ms();
        let changed = self.conn.execute(
            "UPDATE database_views SET name = ?1, kind = ?2, config_json = ?3, updated_at = ?4
             WHERE id = ?5",
            params![
                name,
                kind.name(),
                serde_json::to_string(config)?,
                now,
                view_id
            ],
        )?;
        Ok(changed > 0)
    }

    pub fn delete_database_view(&mut self, view_id: &str) -> Result<bool> {
        let changed = self
            .conn
            .execute("DELETE FROM database_views WHERE id = ?1", params![view_id])?;
        Ok(changed > 0)
    }

    // ----- Standalone page properties & tags (schema v5) -----
    //
    // Unlike `page_properties` (database-row values keyed by a
    // database), `page_meta` attaches free-form properties to ANY
    // page: status, aliases, source URL, word-goal, … Tags live in
    // their own table so the library index can facet by them.

    // ----- Reusable page & database row templates -----
    //
    // Stored in `page_meta` under key `"is_template"` = `true` so
    // any page (or database row) can act as a template without
    // changing the database schema.

    pub fn set_page_template(&mut self, page_id: &str, is_template: bool) -> Result<()> {
        if is_template {
            self.set_page_meta(page_id, "is_template", &serde_json::Value::Bool(true))
        } else {
            self.delete_page_meta(page_id, "is_template")
        }
    }

    pub fn is_page_template(&self, page_id: &str) -> Result<bool> {
        let meta = self.get_page_meta(page_id)?;
        Ok(meta
            .get("is_template")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false))
    }

    pub fn list_templates(&self) -> Result<Vec<PageSummary>> {
        let mut stmt = self.conn.prepare(
            "SELECT p.id, p.parent_id, p.title, p.archived, p.favorite, p.revision, p.updated_at,
                    (SELECT COUNT(*) FROM blocks b WHERE b.page_id = p.id)
             FROM pages p
             INNER JOIN page_meta m ON m.page_id = p.id AND m.property_id = 'is_template'
             WHERE m.value_json = 'true'
             ORDER BY p.updated_at DESC, p.created_at DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(PageSummary {
                id: row.get(0)?,
                parent_id: row.get(1)?,
                title: row.get(2)?,
                archived: row.get::<_, i64>(3)? != 0,
                favorite: row.get::<_, i64>(4)? != 0,
                revision: row.get::<_, i64>(5)?.max(0) as u64,
                updated_at: row.get(6)?,
                block_count: row.get::<_, i64>(7)?.max(0) as usize,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Instantiates a new page (optionally a child/row under `parent_id`)
    /// from an existing template page, generating fresh block IDs and
    /// substituting `{{date}}`, `{{datetime}}`, and `{{title}}`.
    pub fn create_page_from_template(
        &mut self,
        template_id: &str,
        title: &str,
        parent_id: Option<&str>,
    ) -> Result<PageData> {
        let template = self
            .get_page(template_id)?
            .ok_or_else(|| StorageError::PageNotFound(template_id.to_owned()))?;
        let now_secs = now_ms().div_euclid(1000);
        let (y, mo, d, h, mi, _) = civil_from_unix(now_secs);
        let date_str = format!("{y:04}-{mo:02}-{d:02}");
        let datetime_str = format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}");
        let resolved_title = title
            .replace("{{date}}", &date_str)
            .replace("{{datetime}}", &datetime_str);

        fn clone_blocks(
            blocks: &[BlockDto],
            date_str: &str,
            datetime_str: &str,
            title_str: &str,
        ) -> Vec<BlockDto> {
            blocks
                .iter()
                .map(|b| {
                    let mut cloned = b.clone();
                    cloned.id = generate_id();
                    for seg in &mut cloned.content {
                        seg.text = seg
                            .text
                            .replace("{{date}}", date_str)
                            .replace("{{datetime}}", datetime_str)
                            .replace("{{title}}", title_str);
                    }
                    if let Some(cols) = &mut cloned.columns {
                        for col in cols {
                            *col = clone_blocks(col, date_str, datetime_str, title_str);
                        }
                    }
                    cloned
                })
                .collect()
        }

        let new_blocks = clone_blocks(&template.blocks, &date_str, &datetime_str, &resolved_title);
        let created = self.create_page_with_parent(&resolved_title, parent_id)?;
        let rev = self.save_blocks(&created.id, &new_blocks, None)?;
        Ok(PageData {
            id: created.id,
            parent_id: created.parent_id,
            title: created.title,
            revision: rev,
            blocks: new_blocks,
        })
    }

    pub fn get_page_meta(
        &self,
        page_id: &str,
    ) -> Result<std::collections::BTreeMap<String, serde_json::Value>> {
        let mut stmt = self.conn.prepare(
            "SELECT property_id, value_json FROM page_meta WHERE page_id = ?1 ORDER BY property_id",
        )?;
        let rows = stmt.query_map(params![page_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut out = std::collections::BTreeMap::new();
        for row in rows {
            let (key, json) = row?;
            if let Ok(value) = serde_json::from_str(&json) {
                out.insert(key, value);
            }
        }
        Ok(out)
    }

    pub fn set_page_meta(
        &mut self,
        page_id: &str,
        key: &str,
        value: &serde_json::Value,
    ) -> Result<()> {
        let key = key.trim();
        if key.is_empty() {
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO page_meta (page_id, property_id, value_json)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(page_id, property_id)
             DO UPDATE SET value_json = excluded.value_json",
            params![page_id, key, serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    pub fn delete_page_meta(&mut self, page_id: &str, key: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM page_meta WHERE page_id = ?1 AND property_id = ?2",
            params![page_id, key],
        )?;
        Ok(())
    }

    /// Writes several meta keys in a single transaction (cover
    /// state persists on every wheel tick while zooming; one
    /// commit per batch instead of one per key).
    pub fn set_page_meta_batch(
        &mut self,
        page_id: &str,
        entries: &[(String, serde_json::Value)],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO page_meta (page_id, property_id, value_json)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(page_id, property_id)
                 DO UPDATE SET value_json = excluded.value_json",
            )?;
            for (key, value) in entries {
                let key = key.trim();
                if key.is_empty() {
                    continue;
                }
                stmt.execute(params![page_id, key, serde_json::to_string(value)?])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Deletes several meta keys in a single transaction.
    pub fn delete_page_meta_batch(&mut self, page_id: &str, keys: &[&str]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt =
                tx.prepare("DELETE FROM page_meta WHERE page_id = ?1 AND property_id = ?2")?;
            for key in keys {
                stmt.execute(params![page_id, key])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list_page_tags(&self, page_id: &str) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT tag FROM page_tags WHERE page_id = ?1 ORDER BY tag COLLATE NOCASE")?;
        let rows = stmt.query_map(params![page_id], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Replaces a page's tag set (normalized: trimmed, de-duplicated
    /// case-insensitively, empties dropped, capped).
    pub fn set_page_tags(&mut self, page_id: &str, tags: &[String]) -> Result<Vec<String>> {
        let mut seen = std::collections::HashSet::new();
        let mut normalized: Vec<String> = Vec::new();
        for tag in tags {
            let tag = tag.trim().trim_start_matches('#');
            if tag.is_empty() || tag.chars().count() > 128 {
                continue;
            }
            if seen.insert(tag.to_ascii_lowercase()) {
                normalized.push(tag.to_owned());
            }
            if normalized.len() >= 64 {
                break;
            }
        }
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM page_tags WHERE page_id = ?1", params![page_id])?;
        for tag in &normalized {
            tx.execute(
                "INSERT OR IGNORE INTO page_tags (page_id, tag) VALUES (?1, ?2)",
                params![page_id, tag],
            )?;
        }
        tx.commit()?;
        Ok(normalized)
    }

    /// Every tag in this file, most-used first (autocomplete source).
    pub fn all_page_tags(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT tag FROM page_tags GROUP BY tag ORDER BY COUNT(*) DESC, tag COLLATE NOCASE",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn set_page_favorite(&mut self, page_id: &str, favorite: bool) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE pages SET favorite = ?1, updated_at = ?2 WHERE id = ?3",
            params![i64::from(favorite), now_ms(), page_id],
        )?;
        Ok(changed > 0)
    }

    pub fn set_page_archived(&mut self, page_id: &str, archived: bool) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE pages SET archived = ?1, updated_at = ?2 WHERE id = ?3",
            params![i64::from(archived), now_ms(), page_id],
        )?;
        Ok(changed > 0)
    }

    /// (favorite, archived) for one page, when it exists.
    pub fn page_flags(&self, page_id: &str) -> Result<Option<(bool, bool)>> {
        let flags = self
            .conn
            .query_row(
                "SELECT favorite, archived FROM pages WHERE id = ?1",
                params![page_id],
                |row| Ok((row.get::<_, i64>(0)? != 0, row.get::<_, i64>(1)? != 0)),
            )
            .optional()?;
        Ok(flags)
    }

    /// Renames a page and bumps its revision so external-change
    /// detection (GUI watcher, MCP optimistic concurrency)
    /// sees the rename.
    pub fn rename_page(&mut self, page_id: &str, title: &str) -> Result<bool> {
        // Bump the revision so external-change detection (GUI
        // watcher, MCP optimistic concurrency) sees the rename.
        let now = now_ms();
        let changed = self.conn.execute(
            "UPDATE pages SET title = ?1, updated_at = ?2, revision = MIN(revision + 1, ?4) WHERE id = ?3",
            params![title, now, page_id, i64::MAX],
        )?;
        if changed > 0 {
            let _ = self.conn.execute(
                "UPDATE databases SET title = ?1, updated_at = ?2 WHERE page_id = ?3",
                params![title, now, page_id],
            );
            let _ = self.sync_page_link_labels(page_id, title);
        }
        Ok(changed > 0)
    }

    /// Updates the display text of internal `page:<page_id>` links across
    /// all pages in this workspace when the target page is renamed.
    pub fn sync_page_link_labels(&mut self, target_page_id: &str, new_title: &str) -> Result<()> {
        let href = format!("page:{target_page_id}");
        let like_pattern = format!("%{href}%");
        let mut stmt = self
            .conn
            .prepare("SELECT id, content_json FROM blocks WHERE content_json LIKE ?1")?;
        let rows: Vec<(String, String)> = stmt
            .query_map(params![like_pattern], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .flatten()
            .collect();
        drop(stmt);
        for (block_id, content_json) in rows {
            let Ok(mut segments) = serde_json::from_str::<Vec<SegmentDto>>(&content_json) else {
                continue;
            };
            let mut modified = false;
            for seg in &mut segments {
                if seg.link.as_deref() == Some(href.as_str()) && seg.text != new_title {
                    seg.text = new_title.to_owned();
                    modified = true;
                }
            }
            if modified {
                let updated = serde_json::to_string(&segments)?;
                self.conn.execute(
                    "UPDATE blocks SET content_json = ?1 WHERE id = ?2",
                    params![updated, block_id],
                )?;
            }
        }
        Ok(())
    }

    pub fn delete_page(&mut self, page_id: &str) -> Result<bool> {
        // Collect this page and all descendants (plus any databases
        // they host) so inline `database_view` blocks referencing them
        // are removed cleanly too.
        let mut to_visit = vec![page_id.to_owned()];
        let mut all_ids = Vec::new();
        while let Some(pid) = to_visit.pop() {
            if all_ids.contains(&pid) {
                continue;
            }
            all_ids.push(pid.clone());
            if let Ok(mut stmt) = self
                .conn
                .prepare("SELECT id FROM pages WHERE parent_id = ?1")
            {
                let children: Vec<String> = stmt
                    .query_map(params![pid], |row| row.get::<_, String>(0))
                    .ok()
                    .into_iter()
                    .flatten()
                    .flatten()
                    .collect();
                to_visit.extend(children);
            }
        }
        let mut db_ids = Vec::new();
        for pid in &all_ids {
            if let Ok(Some(db_id)) = self
                .conn
                .query_row(
                    "SELECT id FROM databases WHERE page_id = ?1",
                    params![pid],
                    |row| row.get::<_, String>(0),
                )
                .optional()
            {
                db_ids.push(db_id);
            }
        }
        // Delete any inline `database_view` blocks referencing deleted databases.
        for db_id in &db_ids {
            let pattern = format!("%\"{db_id}\"%");
            let _ = self.conn.execute(
                "DELETE FROM blocks WHERE kind = 'database_view' AND database_ref LIKE ?1",
                params![pattern],
            );
        }
        // ON DELETE CASCADE removes child pages, blocks, databases,
        // database_views, page_properties, page_meta, and page_tags.
        let changed = self
            .conn
            .execute("DELETE FROM pages WHERE id = ?1", params![page_id])?;
        Ok(changed > 0)
    }

    /// Stores an attachment on disk under `<db_parent>/attachments/<sha256>.<ext>`
    /// (deduplicated by SHA-256), keeping only metadata + `rel_path` in SQLite.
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
        let existing = self
            .conn
            .query_row(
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
            )
            .optional()?;
        if let Some(summary) = existing {
            return Ok(summary);
        }
        let ext = attachment_ext(filename, mime);
        let rel_path = format!("attachments/{sha256}.{ext}");
        let dest = self.attachment_file_path(&rel_path)?;
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let id = generate_id();
        let wrote_new_file = if !dest.exists() {
            let tmp = dest.with_extension(format!("{ext}.{id}.tmp"));
            std::fs::write(&tmp, data)?;
            std::fs::rename(&tmp, &dest)?;
            true
        } else {
            false
        };
        let insert_res = self.conn.execute(
            "INSERT INTO attachments (id, filename, mime, size, sha256, rel_path, data, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, X'', ?7)",
            params![
                id,
                filename,
                mime,
                data.len() as i64,
                sha256,
                rel_path,
                now_ms()
            ],
        );
        if let Err(e) = insert_res {
            if wrote_new_file {
                let _ = std::fs::remove_file(&dest);
            }
            return Err(e.into());
        }
        Ok(AttachmentSummary {
            id,
            filename: filename.to_owned(),
            mime: mime.to_owned(),
            size: data.len() as i64,
            sha256,
        })
    }

    /// Filename/mime for an attachment without loading its bytes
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
        let row: Option<(String, String, String, i64, Option<String>, Vec<u8>)> = self
            .conn
            .query_row(
                "SELECT id, filename, mime, size, rel_path, data FROM attachments WHERE id = ?1",
                params![id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((id, filename, mime, size, rel_path, blob)) = row else {
            return Ok(None);
        };
        let data = if let Some(rel) = rel_path.filter(|s| !s.is_empty()) {
            let path = self.attachment_file_path(&rel)?;
            match std::fs::read(&path) {
                Ok(bytes) => bytes,
                Err(_) if !blob.is_empty() => blob,
                Err(e) => return Err(StorageError::Io(e)),
            }
        } else {
            blob
        };
        Ok(Some(AttachmentData {
            id,
            filename,
            mime,
            size,
            data,
        }))
    }

    /// Deletes an attachment row and unlinks its backing file on disk
    /// if no other attachment row still references that `rel_path`.
    pub fn delete_attachment(&mut self, id: &str) -> Result<bool> {
        let tx = self.conn.transaction()?;
        let rel_path: Option<String> = tx
            .query_row(
                "SELECT rel_path FROM attachments WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        let changed = tx.execute("DELETE FROM attachments WHERE id = ?1", params![id])?;
        if changed == 0 {
            return Ok(false);
        }
        let unlink_rel = if let Some(rel) = rel_path.filter(|s| !s.is_empty()) {
            let refs: i64 = tx.query_row(
                "SELECT COUNT(*) FROM attachments WHERE rel_path = ?1",
                params![rel],
                |row| row.get(0),
            )?;
            if refs == 0 { Some(rel) } else { None }
        } else {
            None
        };
        tx.commit()?;
        if let Some(rel) = unlink_rel
            && let Ok(path) = self.attachment_file_path(&rel)
            && path.exists()
        {
            let _ = std::fs::remove_file(&path);
        }
        Ok(true)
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
    let mut created_files: Vec<PathBuf> = Vec::new();
    match migrate_legacy_workspace_inner(db_path, dest_dir, &mut created_files) {
        Ok(n) => Ok(n),
        Err(e) => {
            // Remove partial destination files so a failed
            // migration doesn't leave duplicate libraries for
            // the scanner/indexer to pick up.
            for f in &created_files {
                let _ = std::fs::remove_file(f);
                for suffix in ["-wal", "-shm", "-journal"] {
                    let _ = std::fs::remove_file(PathBuf::from(format!(
                        "{}{suffix}",
                        f.to_string_lossy()
                    )));
                }
            }
            Err(e)
        }
    }
}

fn migrate_legacy_workspace_inner(
    db_path: &Path,
    dest_dir: &Path,
    created_files: &mut Vec<PathBuf>,
) -> Result<usize> {
    if !db_path.exists() {
        return Ok(0);
    }
    let src = Workspace::open(db_path)?;
    let summaries = src.list_pages()?;
    if summaries.is_empty() {
        return Ok(0);
    }
    // Resource caps: a crafted legacy DB must not be able to
    // force unbounded memory/disk use during migration.
    const MAX_LEGACY_PAGES: usize = 100_000;
    const MAX_LEGACY_ATTACHMENT_BYTES: u64 = 2 * 1024 * 1024 * 1024;
    if summaries.len() > MAX_LEGACY_PAGES {
        return Err(StorageError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "legacy workspace has {} pages (cap {MAX_LEGACY_PAGES})",
                summaries.len()
            ),
        )));
    }
    let mut all_pages: std::collections::HashMap<String, PageData> =
        std::collections::HashMap::new();
    for summary in &summaries {
        if let Some(page) = src.get_page(&summary.id)? {
            all_pages.insert(page.id.clone(), page);
        }
    }
    // Attachments stream on demand below (per referenced id),
    // never preloaded whole — a crafted legacy DB could otherwise
    // force every blob into memory at once.
    let mut attachment_bytes: u64 = 0;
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
            children_of
                .entry(parent.clone())
                .or_default()
                .push(page.id.clone());
        }
    }
    let mut created = 0usize;
    let mut written_pages = 0usize;
    for root_id in &roots {
        let root = &all_pages[root_id];
        let stem = slug(&root.title);
        let mut dest = dest_dir.join(format!("{stem}.templ"));
        let mut counter = 2u32;
        while dest.symlink_metadata().is_ok() {
            dest = dest_dir.join(format!("{stem}-{counter}.templ"));
            counter += 1;
        }
        created_files.push(dest.clone());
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
        written_pages += order.len();
        for old_id in &order {
            let old_page = &all_pages[old_id];
            let new_parent = old_page.parent_id.as_ref().and_then(|p| id_map.get(p));
            let new_page = match new_parent {
                Some(parent) => dst.create_child_page(&old_page.title.clone(), &parent.clone())?,
                None => dst.create_page(&old_page.title.clone())?,
            };
            id_map.insert(old_id.clone(), new_page.id.clone());
            let mut blocks = old_page.blocks.clone();
            fn remap_block_attachments(
                blocks: &mut [BlockDto],
                src: &Workspace,
                dst: &mut Workspace,
                att_map: &mut std::collections::HashMap<String, String>,
                attachment_bytes: &mut u64,
            ) -> Result<()> {
                for block in blocks {
                    if let Some(old_att) = &block.attachment_id {
                        if let Some(new_att) = att_map.get(old_att) {
                            block.attachment_id = Some(new_att.clone());
                        } else if let Some(data) = src.get_attachment(old_att)? {
                            *attachment_bytes =
                                attachment_bytes.saturating_add(data.data.len() as u64);
                            if *attachment_bytes > MAX_LEGACY_ATTACHMENT_BYTES {
                                return Err(StorageError::Io(std::io::Error::new(
                                    std::io::ErrorKind::InvalidData,
                                    "legacy workspace attachments exceed migration byte cap",
                                )));
                            }
                            let summary =
                                dst.add_attachment(&data.filename, &data.mime, &data.data)?;
                            att_map.insert(old_att.clone(), summary.id.clone());
                            block.attachment_id = Some(summary.id);
                        }
                    }
                    if let Some(cols) = &mut block.columns {
                        for col in cols {
                            remap_block_attachments(col, src, dst, att_map, attachment_bytes)?;
                        }
                    }
                }
                Ok(())
            }
            remap_block_attachments(
                &mut blocks,
                &src,
                &mut dst,
                &mut att_map,
                &mut attachment_bytes,
            )?;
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
                dst.set_property(new_row, new_db, &property_id, &value)?;
            }
        }
        created += 1;
    }
    // Verify before the caller deletes the legacy source: every
    // source page must have been written exactly once.
    if written_pages != all_pages.len() {
        return Err(StorageError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "legacy migration wrote {written_pages} of {} pages; refusing to delete source",
                all_pages.len()
            ),
        )));
    }
    Ok(created)
}

#[cfg(test)]
mod tests;
