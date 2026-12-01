use crate::control::call_control;
use crate::embedder::Embedder;
use crate::vault_db::{SearchHit, VaultDb, default_documents_root};
use crate::zvec_store::ZvecStore;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

pub struct AppState {
    pub zvec: Mutex<Option<ZvecStore>>,
    pub embedder: Mutex<Option<Embedder>>,
    db: Mutex<Option<VaultDb>>,
    documents_root: PathBuf,
}

impl AppState {
    pub fn new() -> Self {
        let documents_root = default_documents_root();
        let zvec = ZvecStore::open_default(&documents_root).ok();
        let embedder = Embedder::try_load_default().ok();
        let db = VaultDb::open_default(&documents_root).ok();
        Self {
            zvec: Mutex::new(zvec),
            embedder: Mutex::new(embedder),
            db: Mutex::new(db),
            documents_root,
        }
    }

    /// Run `f` with a live read-only vault connection.
    ///
    /// The connection is cached so repeated tool calls avoid reopening SQLite.
    /// It is opened lazily (the desktop app may create the index after the MCP
    /// server starts) and reopened after an error so a rebuilt index recovers
    /// on the next call instead of failing forever.
    fn with_db<T>(
        &self,
        f: impl FnOnce(&VaultDb) -> Result<T, rusqlite::Error>,
    ) -> Result<T, String> {
        let mut guard = self
            .db
            .lock()
            .map_err(|_| "Vault database lock was poisoned.".to_string())?;

        if guard.is_none() {
            *guard = Some(
                VaultDb::open_default(&self.documents_root)
                    .map_err(|e| format!("Unable to open the Templnote search index: {e}"))?,
            );
        }

        let result = f(guard.as_ref().expect("connection was just opened"));
        match result {
            Ok(value) => Ok(value),
            Err(e) => {
                // Drop the handle so the next call retries a clean open.
                *guard = None;
                Err(e.to_string())
            }
        }
    }
}

pub fn list_tools_json() -> Value {
    json!([
        {
            "name": "templnote_search",
            "description": "Search the entire Templnote vault (notes, scripts, folders, media) using hybrid metadata + substring trigram + Zvec HNSW semantic search.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "mode": { "type": "string", "enum": ["hybrid", "exact", "semantic"] },
                    "kind": { "type": "string", "enum": ["note", "text", "folder", "media"] },
                    "folder": { "type": "string" },
                    "limit": { "type": "integer" }
                },
                "required": ["query"]
            }
        },
        {
            "name": "templnote_outline",
            "description": "Get headings/scenes/sections and block IDs for a document without reading the full file.",
            "inputSchema": {
                "type": "object",
                "properties": { "path": { "type": "string" } },
                "required": ["path"]
            }
        },
        {
            "name": "templnote_read_blocks",
            "description": "Read a small window of blocks around a target block_id in a document.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "block_id": { "type": "string" },
                    "before": { "type": "integer" },
                    "after": { "type": "integer" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "templnote_list_items",
            "description": "List files, folders, or media in the vault sorted by updated_at or name.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder": { "type": "string" },
                    "kind": { "type": "string", "enum": ["note", "text", "folder", "media"] },
                    "sort": { "type": "string", "enum": ["updated_desc", "name_asc"] },
                    "limit": { "type": "integer" }
                }
            }
        },
        {
            "name": "templnote_related",
            "description": "Get 1-hop outgoing and incoming links, tags, and media references for a document.",
            "inputSchema": {
                "type": "object",
                "properties": { "path": { "type": "string" } },
                "required": ["path"]
            }
        },
        {
            "name": "templnote_sync_vectors",
            "description": "Incrementally embed and sync changed vault chunks into Zvec HNSW using DirectML GPU.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "templnote_context",
            "description": "Get the open Templnote document path, revision and blocks.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "templnote_create_document",
            "description": "Create a new .templnote document in Templnote's documents folder and open it.",
            "inputSchema": {
                "type": "object",
                "properties": { "title": { "type": "string" } }
            }
        },
        {
            "name": "templnote_apply",
            "description": "Apply a batch of Templnote Command JSON objects in one transaction.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "commands": { "type": "array", "items": { "type": "object" } }
                },
                "required": ["commands"]
            }
        },
        {
            "name": "templnote_stream_start",
            "description": "Start a live writing stream into the open document.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "templnote_stream_delta",
            "description": "Append one text chunk to the active stream.",
            "inputSchema": {
                "type": "object",
                "properties": { "text": { "type": "string" } },
                "required": ["text"]
            }
        },
        {
            "name": "templnote_stream_end",
            "description": "Finish the stream and commit it as one revision.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "templnote_cancel",
            "description": "Cancel the active stream and revert to the last committed state.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "templnote_write_markdown",
            "description": "Write Markdown into Templnote (mode=replace or mode=append).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "markdown": { "type": "string" },
                    "mode": { "type": "string", "enum": ["replace", "append"] }
                },
                "required": ["markdown"]
            }
        },
        {
            "name": "templnote_subscribe",
            "description": "Wait for the next patch event from Templnote.",
            "inputSchema": { "type": "object", "properties": {} }
        }
    ])
}

pub async fn dispatch_tool(state: &AppState, name: &str, args: Value) -> Result<Value, String> {
    match name {
        "templnote_search" => {
            let query = args["query"].as_str().unwrap_or("");
            let mode = args["mode"].as_str().unwrap_or("hybrid");
            let kind = args["kind"].as_str();
            let folder = args["folder"].as_str();
            let limit = args["limit"].as_u64().unwrap_or(20).min(100) as usize;

            let lexical_hits = state.with_db(|db| {
                if mode != "semantic" {
                    db.search_lexical(query, kind, folder, limit * 2)
                } else {
                    Ok(Vec::new())
                }
            })?;

            // Embed without holding either state lock, then query the vector
            // store separately so concurrent searches do not serialize behind
            // model inference.
            let query_vec = if mode != "exact" {
                let mut emb_guard = state
                    .embedder
                    .lock()
                    .map_err(|_| "Embedder lock was poisoned.".to_string())?;
                emb_guard
                    .as_mut()
                    .and_then(|emb| emb.embed_fp16(&[query]).ok())
            } else {
                None
            };

            let vec_hits = match query_vec {
                Some(vecs) if !vecs.is_empty() => {
                    let zvec_guard = state
                        .zvec
                        .lock()
                        .map_err(|_| "Vector store lock was poisoned.".to_string())?;
                    match zvec_guard.as_ref() {
                        Some(zv) => zv.query_fp16(&vecs[0], limit * 2)?,
                        None => Vec::new(),
                    }
                }
                _ => Vec::new(),
            };

            let merged = rrf_merge(lexical_hits, Vec::new(), vec_hits, limit);
            Ok(json!({ "results": merged }))
        }
        "templnote_outline" => {
            let path = args["path"].as_str().ok_or("Missing path")?;
            let outline = state.with_db(|db| db.get_outline(path))?;
            Ok(json!({ "outline": outline }))
        }
        "templnote_read_blocks" => {
            let path = args["path"].as_str().ok_or("Missing path")?;
            let block_id = args["block_id"].as_str();
            let before = args["before"].as_u64().unwrap_or(3) as usize;
            let after = args["after"].as_u64().unwrap_or(5) as usize;
            let blocks = state.with_db(|db| db.read_blocks(path, block_id, before, after))?;
            Ok(json!({ "blocks": blocks }))
        }
        "templnote_list_items" => {
            let folder = args["folder"].as_str();
            let kind = args["kind"].as_str();
            let sort = args["sort"].as_str().unwrap_or("updated_desc");
            let limit = args["limit"].as_u64().unwrap_or(50).min(200) as usize;
            let items = state.with_db(|db| db.list_items(folder, kind, sort, limit))?;
            Ok(json!({ "items": items }))
        }
        "templnote_related" => {
            let path = args["path"].as_str().ok_or("Missing path")?;
            let links = state.with_db(|db| db.get_related(path))?;
            Ok(json!({ "links": links }))
        }
        "templnote_sync_vectors" => {
            let blocks = state.with_db(|db| db.load_all_blocks())?;
            let mut emb_guard = state
                .embedder
                .lock()
                .map_err(|_| "Embedder lock was poisoned.".to_string())?;
            let mut zvec_guard = state
                .zvec
                .lock()
                .map_err(|_| "Vector store lock was poisoned.".to_string())?;
            let emb = emb_guard
                .as_mut()
                .ok_or("ONNX DirectML embedder not loaded (check model.onnx)")?;
            let zv = zvec_guard.as_mut().ok_or("Zvec store not initialized")?;
            let count = zv.sync_blocks(&blocks, emb)?;
            Ok(json!({ "upserted_chunks": count }))
        }
        "templnote_context" => call_control("context", args, false).await,
        "templnote_create_document" => call_control("create", args, false).await,
        "templnote_apply" => call_control("apply", args, false).await,
        "templnote_stream_start" => call_control("stream_start", args, false).await,
        "templnote_stream_delta" => call_control("stream_delta", args, false).await,
        "templnote_stream_end" => call_control("stream_end", args, false).await,
        "templnote_cancel" => call_control("cancel", args, false).await,
        "templnote_write_markdown" => call_control("import_markdown", args, false).await,
        "templnote_subscribe" => call_control("subscribe", args, true).await,
        _ => Err(format!("Unknown tool: {name}")),
    }
}

fn rrf_merge(
    lexical: Vec<SearchHit>,
    trigram: Vec<SearchHit>,
    vec_hits: Vec<SearchHit>,
    limit: usize,
) -> Vec<SearchHit> {
    const K: f64 = 60.0;
    let mut scores: HashMap<String, (f64, SearchHit)> = HashMap::new();

    // Reciprocal-rank fusion requires each list to have its own 1-based rank.
    // Chaining the iterators (as the old code did) made every later match start
    // after the whole first list, so its hits were always under-scored.
    for list in [lexical, trigram, vec_hits] {
        for (rank, hit) in list.into_iter().enumerate() {
            let key = format!("{}:{}", hit.path, hit.block_id);
            let rrf = 1.0 / (K + rank as f64 + 1.0);
            scores
                .entry(key)
                .and_modify(|(s, _)| *s += rrf)
                .or_insert((rrf, hit));
        }
    }

    let mut out: Vec<SearchHit> = scores
        .into_values()
        .map(|(s, mut h)| {
            h.score = s;
            h
        })
        .collect();
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out.truncate(limit);
    out
}

#[cfg(test)]
mod tests {
    use super::{SearchHit, rrf_merge};

    fn hit(path: &str, block: &str) -> SearchHit {
        SearchHit {
            item_id: 0,
            kind: "note".to_string(),
            path: path.to_string(),
            block_id: block.to_string(),
            title: String::new(),
            snippet: String::new(),
            score: 0.0,
        }
    }

    #[test]
    fn each_list_uses_its_own_rank() {
        // A top lexical hit and a top trigram hit must score the same. The old
        // chained iterator gave the trigram hit rank 1 instead of rank 0.
        let merged = rrf_merge(vec![hit("a", "1")], vec![hit("b", "1")], Vec::new(), 10);
        assert_eq!(merged.len(), 2);
        let a = merged.iter().find(|h| h.path == "a").unwrap();
        let b = merged.iter().find(|h| h.path == "b").unwrap();
        assert!(
            (a.score - b.score).abs() < 1e-12,
            "{} vs {}",
            a.score,
            b.score
        );
    }

    #[test]
    fn duplicate_hits_accumulate_score() {
        let merged = rrf_merge(vec![hit("a", "1")], vec![hit("a", "1")], Vec::new(), 10);
        assert_eq!(merged.len(), 1);
        assert!((merged[0].score - 2.0 / 61.0).abs() < 1e-12);
    }

    #[test]
    fn respects_limit() {
        let bm25 = (0..10).map(|i| hit("a", &i.to_string())).collect();
        let merged = rrf_merge(bm25, Vec::new(), Vec::new(), 3);
        assert_eq!(merged.len(), 3);
    }
}
