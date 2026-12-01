use crate::vault_db::VaultBlock;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone)]
pub struct TextChunk {
    pub chunk_id: String,
    pub path: String,
    pub title: String,
    pub start_block_id: String,
    pub text: String,
    pub content_hash: String,
}

/// Heading-aware ~300-word overlapping chunker.
pub fn chunk_blocks(blocks: &[VaultBlock], target_words: usize) -> Vec<TextChunk> {
    let mut chunks = Vec::new();
    let mut i = 0;

    while i < blocks.len() {
        let item_id = blocks[i].item_id;
        let path = blocks[i].path.clone();
        let title = blocks[i].title.clone();
        let start_block_id = blocks[i].block_id.clone();

        let mut buf = String::new();
        let mut words = 0usize;
        let mut j = i;

        while j < blocks.len() && blocks[j].item_id == item_id {
            let b_text = blocks[j].body.trim();
            if !b_text.is_empty() {
                if words > 0 && b_text.starts_with('#') {
                    break;
                }
                if !buf.is_empty() {
                    buf.push('\n');
                }
                buf.push_str(b_text);
                words += b_text.split_whitespace().count();
            }
            j += 1;
            if words >= target_words {
                break;
            }
        }

        if !buf.trim().is_empty() {
            let mut hasher = Sha256::new();
            hasher.update(path.as_bytes());
            hasher.update(b":");
            hasher.update(start_block_id.as_bytes());
            hasher.update(b":");
            hasher.update(buf.as_bytes());
            let hash: String = hasher
                .finalize()
                .iter()
                .take(16)
                .map(|b| format!("{:02x}", b))
                .collect();

            chunks.push(TextChunk {
                chunk_id: format!("{item_id}:{start_block_id}"),
                path,
                title,
                start_block_id,
                text: buf,
                content_hash: hash,
            });
        }

        i = if j > i + 1 { j - 1 } else { j };
        if i < blocks.len() && blocks[i].item_id != item_id {
            // Do not overlap across different documents
            continue;
        }
    }

    chunks
}
