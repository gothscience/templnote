//! Persistent decoded-pixel cache for attachments.
//!
//! The workspace DB stores the original compressed bytes; this cache
//! stores the downscaled RGBA bitmap alongside it so reopening a page
//! after a restart only reads raw pixels and uploads them to the GPU
//! — no PNG/JPEG decompression.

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
    db_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("media_cache")
}

fn cache_file(db_path: &Path, id: &str) -> PathBuf {
    let safe: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    cache_dir(db_path).join(format!("{safe}.tnmc"))
}

pub(crate) fn load(db_path: &Path, id: &str) -> Option<DecodedCache> {
    let bytes = std::fs::read(cache_file(db_path, id)).ok()?;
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
        let _ = std::fs::remove_dir_all(&dir);
    }
}
