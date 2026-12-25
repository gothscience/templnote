//! Persistent decoded-pixel cache for attachments.
//!
//! The workspace DB stores the original compressed bytes; this cache
//! stores downscaled RGBA bitmaps in the user's local cache directory
//! so reopening a page after a restart only reads raw pixels and
//! uploads them to the GPU — no PNG/JPEG decompression.

use std::path::{Path, PathBuf};

const MAGIC: &[u8; 4] = b"TNMC";
const VERSION: u8 = 1;
const HEADER_LEN: usize = 4 + 1 + 4 + 4 + 4 * 4;
/// Upper bound on cached decoded bitmaps (separate from the original
/// compressed blobs in SQLite). Oldest entries are pruned on write.
const MAX_CACHE_BYTES: u64 = 512 * 1024 * 1024;

pub(crate) struct DecodedCache {
    pub w: u32,
    pub h: u32,
    pub trim: [f32; 4],
    pub rgba: Vec<u8>,
}

pub(crate) fn cache_dir(db_path: &Path) -> PathBuf {
    cache_dir_at(db_path, &user_cache_root())
}

fn cache_dir_at(db_path: &Path, cache_root: &Path) -> PathBuf {
    let workspace = db_path.parent().unwrap_or_else(|| Path::new("."));
    let canonical = workspace.canonicalize().unwrap_or_else(|_| {
        if workspace.is_absolute() {
            workspace.to_path_buf()
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(workspace)
        }
    });
    let key = stable_path_key(&canonical);
    cache_root
        .join("templnote")
        .join("media_cache")
        .join(format!("{key:016x}"))
}

fn user_cache_root() -> PathBuf {
    #[cfg(target_os = "windows")]
    if let Some(path) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        return path;
    }

    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        return home.join("Library").join("Caches");
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    if let Some(path) = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return path;
    }

    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        return home.join(".cache");
    }

    std::env::temp_dir().join("templnote-cache")
}

fn stable_path_key(path: &Path) -> u64 {
    // FNV-1a gives a stable workspace directory name across runs and
    // avoids relying on Rust's intentionally unspecified hashers.
    let mut hash = 0xcbf29ce484222325u64;
    for byte in path.to_string_lossy().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn migrate_legacy_cache(db_path: &Path, destination: &Path) {
    let Some(parent) = db_path.parent() else {
        return;
    };
    let legacy = parent.join("media_cache");
    if !legacy.is_dir() || std::fs::create_dir_all(destination).is_err() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(&legacy) else {
        return;
    };
    for entry in entries.flatten() {
        let source = entry.path();
        if !source
            .extension()
            .is_some_and(|extension| extension == "tnmc")
        {
            continue;
        }
        let Some(name) = source.file_name() else {
            continue;
        };
        let target = destination.join(name);
        if target.exists() {
            let _ = std::fs::remove_file(source);
            continue;
        }
        if std::fs::rename(&source, &target).is_err() && std::fs::copy(&source, &target).is_ok() {
            let _ = std::fs::remove_file(source);
        }
    }
    // Remove only if empty; leave any unrelated user files untouched.
    let _ = std::fs::remove_dir(legacy);
}

pub(crate) fn migrate_legacy_cache_for_workspace(db_path: &Path) {
    let destination = cache_dir(db_path);
    migrate_legacy_cache(db_path, &destination);
}

fn cache_file(db_path: &Path, id: &str) -> PathBuf {
    let safe: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    cache_dir(db_path).join(format!("{safe}.tnmc"))
}

pub(crate) fn load(db_path: &Path, id: &str) -> Option<DecodedCache> {
    let dir = cache_dir(db_path);
    migrate_legacy_cache(db_path, &dir);
    let bytes = std::fs::read(cache_dir(db_path).join(cache_file_name(id))).ok()?;
    if bytes.len() < HEADER_LEN || &bytes[0..4] != MAGIC || bytes[4] != VERSION {
        return None;
    }
    let w = u32::from_le_bytes(bytes[5..9].try_into().ok()?);
    let h = u32::from_le_bytes(bytes[9..13].try_into().ok()?);
    let mut trim = [0.0f32; 4];
    for (i, slot) in trim.iter_mut().enumerate() {
        let start = 13 + i * 4;
        *slot = f32::from_le_bytes(bytes[start..start + 4].try_into().ok()?);
    }
    let rgba = bytes[HEADER_LEN..].to_vec();
    if w == 0 || h == 0 || rgba.len() != (w as usize) * (h as usize) * 4 {
        return None;
    }
    Some(DecodedCache { w, h, trim, rgba })
}

pub(crate) fn store(
    db_path: &Path,
    id: &str,
    w: u32,
    h: u32,
    trim: [f32; 4],
    rgba: &[u8],
) -> std::io::Result<()> {
    let dir = cache_dir(db_path);
    migrate_legacy_cache(db_path, &dir);
    std::fs::create_dir_all(&dir)?;
    let path = cache_file(db_path, id);
    let tmp = path.with_extension("tmp");
    let mut out = Vec::with_capacity(HEADER_LEN + rgba.len());
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&h.to_le_bytes());
    for v in trim {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(rgba);
    std::fs::write(&tmp, &out)?;
    std::fs::rename(&tmp, &path)?;
    let _ = enforce_budget(&dir, &path);
    Ok(())
}

fn cache_file_name(id: &str) -> String {
    let safe: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    format!("{safe}.tnmc")
}

fn enforce_budget(dir: &Path, just_written: &Path) -> std::io::Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|ext| ext == "tnmc"))
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            Some((e.path(), meta.len(), meta.modified().ok()))
        })
        .collect();
    let total: u64 = entries.iter().map(|(_, len, _)| *len).sum();
    if total <= MAX_CACHE_BYTES {
        return Ok(());
    }
    entries.sort_by_key(|(_, _, m)| *m);
    let mut excess = total - MAX_CACHE_BYTES;
    for (path, len, _) in entries {
        if path == just_written {
            continue;
        }
        if let Err(e) = std::fs::remove_file(&path) {
            eprintln!("Failed to prune media cache {:?}: {e}", path.display());
        }
        excess = excess.saturating_sub(len);
        if excess == 0 {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoded_cache_roundtrips_and_rejects_corruption() {
        let dir = std::env::temp_dir().join(format!("templnote-cache-test-{}", std::process::id()));
        let db = dir.join("library.db");
        let _ = std::fs::remove_dir_all(&dir);
        let rgba = vec![120u8; 4 * 4 * 4];
        let trim = [0.25, 0.0, 0.75, 1.0];
        store(&db, "att-1", 4, 4, trim, &rgba).unwrap();
        let loaded = load(&db, "att-1").unwrap();
        assert_eq!((loaded.w, loaded.h), (4, 4));
        assert_eq!(loaded.trim, trim);
        assert_eq!(loaded.rgba, rgba);
        // Truncated / corrupt cache falls back to decode.
        std::fs::write(cache_file(&db, "att-2"), b"garbage").unwrap();
        assert!(load(&db, "att-2").is_none());
        assert_eq!(
            cache_file(&db, "../att-1").parent(),
            Some(cache_dir(&db).as_path())
        );
        let _ = std::fs::remove_dir_all(cache_dir(&db));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_lives_outside_workspace_and_isolated_by_parent() {
        let root =
            std::env::temp_dir().join(format!("templnote-cache-root-{}", std::process::id()));
        let first = root.join("one").join("library.db");
        let second = root.join("two").join("library.db");
        let cache_root = root.join("system-cache");
        let first_cache = cache_dir_at(&first, &cache_root);
        let second_cache = cache_dir_at(&second, &cache_root);
        assert!(first_cache.starts_with(&cache_root));
        assert_ne!(first_cache, first.parent().unwrap().join("media_cache"));
        assert_ne!(first_cache, second_cache);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn migrates_legacy_cache_entries_out_of_workspace() {
        let root =
            std::env::temp_dir().join(format!("templnote-cache-migration-{}", std::process::id()));
        let db = root.join("library.db");
        let legacy = root.join("media_cache");
        let destination = root.join("local-cache");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("asset.tnmc"), b"cached").unwrap();
        migrate_legacy_cache(&db, &destination);
        assert_eq!(
            std::fs::read(destination.join("asset.tnmc")).unwrap(),
            b"cached"
        );
        assert!(!legacy.exists());
        let _ = std::fs::remove_dir_all(root);
    }
}
