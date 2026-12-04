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
            "description": "Create a new .templnote document in Templnote's documents folder (or a subfolder). Set open=false to create in the background without opening it in the UI.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string" },
                    "folder": { "type": "string", "description": "Optional relative folder path inside the vault." },
                    "open": { "type": "boolean", "description": "Whether to open the document in the active editor (default true)." }
                }
            }
        },
        {
            "name": "templnote_create_folder",
            "description": "Create a folder (and any missing parent folders) inside the Templnote vault without touching the UI.",
            "inputSchema": {
                "type": "object",
                "properties": { "path": { "type": "string" } },
                "required": ["path"]
            }
        },
        {
            "name": "templnote_move_item",
            "description": "Move a document or folder to a new path inside the Templnote vault.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": { "type": "string" },
                    "destination": { "type": "string" }
                },
                "required": ["source", "destination"]
            }
        },
        {
            "name": "templnote_rename_item",
            "description": "Rename a document or folder inside the Templnote vault.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "new_name": { "type": "string" }
                },
                "required": ["path", "new_name"]
            }
        },
        {
            "name": "templnote_delete_item",
            "description": "Delete a document or folder inside the Templnote vault.",
            "inputSchema": {
                "type": "object",
                "properties": { "path": { "type": "string" } },
                "required": ["path"]
            }
        },
        {
            "name": "templnote_apply",
            "description": "Apply a batch of Templnote Command JSON objects in one transaction. Optionally target a background document via path without opening it in the UI.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional relative or absolute path to target a specific document." },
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
            "description": "Write Markdown or HTML into Templnote (mode=replace or mode=append). HTML is automatically converted to Markdown. Optionally target a background document via path without opening it in the UI.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional relative or absolute path to target a specific document." },
                    "markdown": { "type": "string" },
                    "html": { "type": "string", "description": "Optional HTML input (converted to Markdown automatically)." },
                    "mode": { "type": "string", "enum": ["replace", "append"] }
                }
            }
        },
        {
            "name": "templnote_read_markdown",
            "description": "Read a Templnote document (active or by path) as clean Markdown plus a compact block id/index list for surgical editing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional relative or absolute path (defaults to active open document)." }
                }
            }
        },
        {
            "name": "templnote_edit_blocks",
            "description": "Surgically edit specific blocks in a Templnote document using Markdown or HTML without rewriting the whole note.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional relative or absolute path (defaults to active open document)." },
                    "action": { "type": "string", "enum": ["replace_block", "insert_after", "insert_before", "delete_block", "replace_range"] },
                    "block_id": { "type": "string" },
                    "end_block_id": { "type": "string" },
                    "index": { "type": "integer" },
                    "markdown": { "type": "string" },
                    "html": { "type": "string" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "templnote_list_skills",
            "description": "List available Templnote workflow skills (built-in and user skills).",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "templnote_load_skill",
            "description": "Load detailed workflow instructions for a Templnote skill by name.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" }
                },
                "required": ["name"]
            }
        },
        {
            "name": "templnote_versions",
            "description": "List saved snapshot versions for a document.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Document path (defaults to active open document if omitted)." }
                }
            }
        },
        {
            "name": "templnote_restore_version",
            "description": "Restore a document to a previous snapshot version.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Document path (defaults to active open document if omitted)." },
                    "snapshot_id": { "type": "string" }
                },
                "required": ["snapshot_id"]
            }
        },
        {
            "name": "templnote_subscribe",
            "description": "Wait for the next patch event from Templnote.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "templnote_list_grids",
            "description": "List all relational grids in the Templnote vault with their schemas and views.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "templnote_query_grid",
            "description": "Query rows and typed properties from a Templnote relational grid.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "grid_id": { "type": "string", "description": "Grid ID, folder path, or title." },
                    "view_id": { "type": "string" },
                    "search": { "type": "string" }
                },
                "required": ["grid_id"]
            }
        },
        {
            "name": "templnote_create_grid_row",
            "description": "Create a new page row inside a Templnote relational grid with initial typed properties.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "grid_id": { "type": "string" },
                    "title": { "type": "string" },
                    "properties": { "type": "object" }
                },
                "required": ["grid_id", "title"]
            }
        },
        {
            "name": "templnote_update_grid_properties",
            "description": "Update typed properties on an existing grid row document.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "properties": { "type": "object" }
                },
                "required": ["path", "properties"]
            }
        },
        {
            "name": "templnote_update_grid_formula",
            "description": "Set the formula expression for a formula property in a grid.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "grid_id": { "type": "string" },
                    "property_id": { "type": "string" },
                    "formula": { "type": "string" }
                },
                "required": ["grid_id", "property_id", "formula"]
            }
        },
        {
            "name": "templnote_update_grid_ai_prompt",
            "description": "Set the manual AI autofill prompt for a grid property.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "grid_id": { "type": "string" },
                    "property_id": { "type": "string" },
                    "prompt": { "type": "string" }
                },
                "required": ["grid_id", "property_id", "prompt"]
            }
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
                match emb_guard.as_mut() {
                    Some(emb) => match emb.embed_fp16(&[query]) {
                        Ok(vecs) => Some(vecs),
                        Err(err) if mode == "semantic" => return Err(err),
                        Err(_) => None,
                    },
                    None if mode == "semantic" => {
                        return Err("Semantic search unavailable: embedder not loaded.".to_string());
                    }
                    None => None,
                }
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

            let merged = rrf_merge(lexical_hits, vec_hits, limit);
            Ok(json!({ "results": merged }))
        }
        "templnote_outline" => {
            let path = args["path"].as_str().ok_or("Missing path")?;
            let outline = state.with_db(|db| db.get_outline(path))?;
            let outline_vals: Vec<Value> = if outline.is_empty() {
                outline_from_disk(&state.documents_root, path)
            } else {
                outline.into_iter().map(|b| json!(b)).collect()
            };
            Ok(json!({ "outline": outline_vals }))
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
        "templnote_create_document" => match call_control("create", args.clone(), false).await {
            Ok(v) => Ok(v),
            Err(_) => offline_create_document(&state.documents_root, &args),
        },
        "templnote_create_folder" => {
            let rel = args["path"].as_str().ok_or("Missing path")?;
            let target = resolve_vault_path(&state.documents_root, rel)?;
            std::fs::create_dir_all(&target)
                .map_err(|e| format!("Failed to create folder {}: {e}", target.display()))?;
            Ok(json!({ "path": target.to_string_lossy(), "created": true }))
        }
        "templnote_move_item" => {
            let src_rel = args["source"].as_str().ok_or("Missing source")?;
            let dst_rel = args["destination"].as_str().ok_or("Missing destination")?;
            let src = resolve_vault_path(&state.documents_root, src_rel)?;
            let dst = resolve_vault_path(&state.documents_root, dst_rel)?;
            if src == state.documents_root {
                return Err("Cannot move the vault root".to_string());
            }
            if dst.starts_with(&src) {
                return Err("Cannot move a folder into itself or its descendants".to_string());
            }
            if !src.exists() {
                return Err(format!("Source does not exist: {}", src.display()));
            }
            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create parent folder: {e}"))?;
            }
            std::fs::rename(&src, &dst)
                .map_err(|e| format!("Failed to move item: {e}"))?;
            Ok(json!({
                "source": src.to_string_lossy(),
                "destination": dst.to_string_lossy(),
                "moved": true
            }))
        }
        "templnote_rename_item" => {
            let rel = args["path"].as_str().ok_or("Missing path")?;
            let new_name = args["new_name"].as_str().ok_or("Missing new_name")?.trim();
            if new_name.is_empty()
                || new_name == "."
                || new_name == ".."
                || new_name.contains('/')
                || new_name.contains('\\')
                || new_name.contains(':')
            {
                return Err("Invalid new_name".to_string());
            }
            let src = resolve_vault_path(&state.documents_root, rel)?;
            if !src.exists() {
                return Err(format!("Path does not exist: {}", src.display()));
            }
            let parent = src.parent().ok_or("Cannot rename vault root")?;
            let dst = resolve_vault_path(&state.documents_root, &parent.join(new_name).to_string_lossy())?;
            std::fs::rename(&src, &dst)
                .map_err(|e| format!("Failed to rename item: {e}"))?;
            Ok(json!({
                "old_path": src.to_string_lossy(),
                "new_path": dst.to_string_lossy(),
                "renamed": true
            }))
        }
        "templnote_delete_item" => {
            let rel = args["path"].as_str().ok_or("Missing path")?;
            let target = resolve_vault_path(&state.documents_root, rel)?;
            if target == state.documents_root {
                return Err("Cannot delete the vault root".to_string());
            }
            if !target.exists() {
                return Err(format!("Path does not exist: {}", target.display()));
            }
            if target.is_dir() {
                std::fs::remove_dir_all(&target)
                    .map_err(|e| format!("Failed to delete folder: {e}"))?;
            } else {
                std::fs::remove_file(&target)
                    .map_err(|e| format!("Failed to delete file: {e}"))?;
            }
            Ok(json!({ "path": target.to_string_lossy(), "deleted": true }))
        }
        "templnote_apply" => call_control("apply", args, false).await,
        "templnote_stream_start" => call_control("stream_start", args, false).await,
        "templnote_stream_delta" => call_control("stream_delta", args, false).await,
        "templnote_stream_end" => call_control("stream_end", args, false).await,
        "templnote_cancel" => call_control("cancel", args, false).await,
        "templnote_write_markdown" => match call_control("import_markdown", args.clone(), false).await {
            Ok(v) => Ok(v),
            Err(_) => offline_write_markdown(&state.documents_root, &args),
        },
        "templnote_read_markdown" => call_control("read_markdown", args, false).await,
        "templnote_edit_blocks" => call_control("patch_markdown", args, false).await,
        "templnote_list_skills" => Ok(list_skills_value()),
        "templnote_load_skill" => {
            let name = args["name"].as_str().ok_or("Missing skill name")?;
            load_skill_value(name)
        }
        "templnote_versions" => call_control("versions", args, false).await,
        "templnote_restore_version" => call_control("restore_version", args, false).await,
        "templnote_subscribe" => call_control("subscribe", args, true).await,
        "templnote_list_grids" => match call_control("grid_list", args, false).await {
            Ok(v) => Ok(v),
            Err(_) => {
                let grids = state.with_db(|db| db.list_databases())?;
                let items: Vec<Value> = grids
                    .into_iter()
                    .map(|(id, folder, title, schema_json)| {
                        let schema: Value = serde_json::from_str(&schema_json).unwrap_or(json!({}));
                        json!({ "id": id, "folder": folder, "title": title, "schema": schema })
                    })
                    .collect();
                Ok(json!({ "grids": items }))
            }
        },
        "templnote_query_grid" => match call_control("grid_query", args.clone(), false).await {
            Ok(v) => Ok(v),
            Err(_) => {
                let grid_id = args["grid_id"]
                    .as_str()
                    .ok_or("Missing grid_id")?;
                let search = args["search"].as_str();
                let res = state.with_db(|db| db.query_database_rows(grid_id, search))?;
                match res {
                    None => Err("Grid not found".to_string()),
                    Some((schema_json, rows)) => {
                        let schema: Value = serde_json::from_str(&schema_json).unwrap_or(json!({}));
                let row_vals: Vec<Value> = rows
                            .into_iter()
                            .map(|(path, title, props_json)| {
                                let props: Value = serde_json::from_str(&props_json).unwrap_or(json!({}));
                                json!({ "path": path, "title": title, "properties": props })
                            })
                            .collect();
                        Ok(json!({ "schema": schema, "rows": row_vals }))
                    }
                }
            }
        },
        "templnote_create_grid_row" => call_control("grid_create_row", args, false).await,
        "templnote_update_grid_properties" => call_control("grid_update_properties", args, false).await,
        "templnote_update_grid_formula" => call_control("grid_update_formula", args, false).await,
        "templnote_update_grid_ai_prompt" => call_control("grid_update_ai_prompt", args, false).await,
        _ => Err(format!("Unknown tool: {name}")),
    }
}

fn rrf_merge(
    lexical: Vec<SearchHit>,
    vec_hits: Vec<SearchHit>,
    limit: usize,
) -> Vec<SearchHit> {
    const K: f64 = 60.0;
    let mut scores: HashMap<String, (f64, SearchHit)> = HashMap::new();

    // Reciprocal-rank fusion requires each list to have its own 1-based rank.
    // Chaining the iterators (as the old code did) made every later match start
    // after the whole first list, so its hits were always under-scored.
    for list in [lexical, vec_hits] {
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

fn outline_from_disk(documents_root: &std::path::Path, raw_path: &str) -> Vec<Value> {
    let Ok(candidate) = resolve_vault_path(documents_root, raw_path) else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(&candidate) else {
        return Vec::new();
    };
    let Ok(doc) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let title = doc["title"]
        .as_str()
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            candidate
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Untitled")
                .to_string()
        });
    let path_str = candidate.to_string_lossy().to_string();
    let Some(blocks) = doc["blocks"].as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for b in blocks {
        let btype = b["type"].as_str().unwrap_or("");
        if btype == "heading" {
            let level = b["level"].as_u64().unwrap_or(1);
            let text = b["text"].as_str().unwrap_or("");
            let block_id = b["id"].as_str().unwrap_or("");
            out.push(json!({
                "block_id": block_id,
                "level": level,
                "body": text,
                "path": path_str,
                "title": title,
            }));
        }
    }
    out
}

fn skills_dir() -> PathBuf {
    crate::vault_db::default_config_dir().join("skills")
}

const BUILTIN_SKILLS: &[(&str, &str, &str)] = &[
    (
        "note-structuring",
        "Turn rough notes, transcripts, or HTML into clean headings, callouts, tables, and checklists.",
        "# Note Structuring Workflow\n1. Inspect the target note with `templnote_read_markdown` or `templnote_context`.\n2. Organize content into H1/H2/H3 sections, `- [ ]` task checklists, and Markdown tables.\n3. Write back with `templnote_write_markdown` or `templnote_edit_blocks` (Markdown or HTML accepted)."
    ),
    (
        "vault-research",
        "Search across the vault, cross-reference notes, and synthesize a cited summary.",
        "# Vault Research Workflow\n1. Search notes with `templnote_search` and `templnote_list_items`.\n2. Read relevant notes with `templnote_read_markdown`.\n3. Synthesize findings with explicit references to source notes."
    ),
    (
        "meeting-notes",
        "Extract decisions, owners, and action items from raw meeting notes into a structured template.",
        "# Meeting Notes Workflow\n1. Read the raw notes.\n2. Structure into Summary, Key Decisions, Action Items (`- [ ] [Owner] Task`), and Open Questions.\n3. Apply via `templnote_write_markdown` or `templnote_edit_blocks`."
    ),
    (
        "surgical-editor",
        "Make targeted, minimal edits to specific blocks without rewriting the whole document.",
        "# Surgical Editor Workflow\n1. Call `templnote_read_markdown` to get block `id` / `index` values.\n2. Use `templnote_edit_blocks` (`replace_block`, `insert_after`, `insert_before`, `delete_block`, `replace_range`) to update only the target blocks."
    ),
    (
        "vault-organizer",
        "Audit folders and notes, propose clean organization, and move or rename items safely.",
        "# Vault Organizer Workflow\n1. Inspect the vault with `templnote_list_items`.\n2. Organize using `templnote_create_folder`, `templnote_move_item`, and `templnote_rename_item`."
    ),
];

fn parse_skill_md(fallback_name: &str, raw: &str) -> (String, String, String) {
    let mut name = fallback_name.to_string();
    let mut desc = String::new();
    let mut body = raw.trim().to_string();
    if body.starts_with("---") {
        if let Some(end) = body[3..].find("\n---") {
            let rest = body[3 + end + 4..].trim().to_string();
            for line in body[3..3 + end].lines() {
                if let Some((k, v)) = line.split_once(':') {
                    let key = k.trim();
                    let val = v.trim();
                    if key.eq_ignore_ascii_case("name") && !val.is_empty() {
                        name = val.to_string();
                    } else if key.eq_ignore_ascii_case("description") {
                        desc = val.to_string();
                    }
                }
            }
            body = rest;
        }
    }
    (name, desc, body)
}

fn collect_skills() -> std::collections::BTreeMap<String, (String, String)> {
    let mut map: std::collections::BTreeMap<String, (String, String)> = std::collections::BTreeMap::new();
    for (n, d, b) in BUILTIN_SKILLS {
        map.insert((*n).to_string(), ((*d).to_string(), (*b).to_string()));
    }
    let dir = skills_dir();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let skill_file = path.join("SKILL.md");
                if let Ok(raw) = std::fs::read_to_string(&skill_file) {
                    let fallback = path.file_name().and_then(|s| s.to_str()).unwrap_or("skill");
                    let (n, d, b) = parse_skill_md(fallback, &raw);
                    map.insert(n, (d, b));
                }
            }
        }
    }
    map
}

fn list_skills_value() -> Value {
    let list: Vec<Value> = collect_skills()
        .into_iter()
        .map(|(n, (d, _))| json!({ "name": n, "description": d }))
        .collect();
    json!({ "skills": list })
}

fn load_skill_value(name: &str) -> Result<Value, String> {
    let target = name.trim();
    for (n, (d, b)) in collect_skills() {
        if n.eq_ignore_ascii_case(target) {
            return Ok(json!({ "name": n, "description": d, "instructions": b }));
        }
    }
    Err(format!("Skill '{target}' not found"))
}

fn normalize_lexical(path: &std::path::Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

fn canonicalize_with_ancestor(path: &std::path::Path) -> PathBuf {
    let norm = normalize_lexical(path);
    let mut missing = Vec::new();
    let mut cur = norm.as_path();
    loop {
        if cur.exists() {
            let mut base = std::fs::canonicalize(cur).unwrap_or_else(|_| cur.to_path_buf());
            for seg in missing.into_iter().rev() {
                base.push(seg);
            }
            return base;
        }
        let Some(name) = cur.file_name() else {
            return norm;
        };
        missing.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            return norm;
        };
        cur = parent;
    }
}

fn resolve_vault_path(root: &std::path::Path, input: &str) -> Result<PathBuf, String> {
    if input.trim().is_empty() {
        return Err("Path cannot be empty".to_string());
    }
    let norm_root = canonicalize_with_ancestor(root);
    let candidate = std::path::Path::new(input);
    let joined = if candidate.is_absolute() {
        canonicalize_with_ancestor(candidate)
    } else {
        canonicalize_with_ancestor(&norm_root.join(candidate))
    };
    if !joined.starts_with(&norm_root) {
        return Err(format!("Path escapes vault root: {input}"));
    }
    Ok(joined)
}

fn offline_create_document(root: &std::path::Path, args: &Value) -> Result<Value, String> {
    let title = args["title"].as_str().unwrap_or("Untitled").trim();
    let safe_title = if title.is_empty() { "Untitled" } else { title };
    if safe_title == "."
        || safe_title == ".."
        || safe_title.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
        || safe_title.ends_with(['.', ' '])
        || safe_title.chars().any(char::is_control)
        || matches!(
            safe_title.split('.').next().unwrap_or("").to_ascii_uppercase().as_str(),
            "CON" | "PRN" | "AUX" | "NUL" |
            "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9" |
            "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
        )
    {
        return Err("Invalid document title".to_string());
    }
    let dir = match args["folder"].as_str().filter(|s| !s.trim().is_empty()) {
        Some(f) => resolve_vault_path(root, f)?,
        None => canonicalize_with_ancestor(root),
    };
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create folder {}: {e}", dir.display()))?;

    let mut candidate = resolve_vault_path(
        root,
        &dir.join(format!("{safe_title}.templnote")).to_string_lossy(),
    )?;
    let mut n = 2usize;
    while candidate.exists() {
        candidate = resolve_vault_path(
            root,
            &dir.join(format!("{safe_title} {n}.templnote")).to_string_lossy(),
        )?;
        n += 1;
    }

    let doc = json!({
        "format": "templnote",
        "version": 1,
        "blocks": [
            { "id": "b1", "type": "paragraph", "text": "" }
        ]
    });
    std::fs::write(&candidate, serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?)
        .map_err(|e| format!("Failed to write {}: {e}", candidate.display()))?;

    Ok(json!({
        "path": candidate.to_string_lossy(),
        "revision": 1,
        "open": false,
        "offline": true
    }))
}

fn offline_write_markdown(root: &std::path::Path, args: &Value) -> Result<Value, String> {
    let rel = args["path"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or("Templnote is not running; provide 'path' to write a document offline.")?;
    let target = resolve_vault_path(root, rel)?;
    if target
        .extension()
        .and_then(|e| e.to_str())
        .is_none_or(|e| !e.eq_ignore_ascii_case("templnote"))
    {
        return Err("Refusing to write non-.templnote file offline.".to_string());
    }
    let markdown = args["markdown"].as_str().unwrap_or("");
    let mode = args["mode"].as_str().unwrap_or("replace");

    let mut blocks: Vec<Value> = if mode == "append" && target.exists() {
        let raw = std::fs::read_to_string(&target).map_err(|e| e.to_string())?;
        let parsed: Value = serde_json::from_str(&raw).unwrap_or_else(|_| json!({}));
        parsed["blocks"].as_array().cloned().unwrap_or_default()
    } else {
        Vec::new()
    };

    for (i, line) in markdown.lines().enumerate() {
        let trimmed = line.trim_end();
        let (btype, text) = if let Some(rest) = trimmed.strip_prefix("# ") {
            ("heading1", rest)
        } else if let Some(rest) = trimmed.strip_prefix("## ") {
            ("heading2", rest)
        } else if let Some(rest) = trimmed.strip_prefix("### ") {
            ("heading3", rest)
        } else if let Some(rest) = trimmed.strip_prefix("- ") {
            ("bulleted_list", rest)
        } else {
            ("paragraph", trimmed)
        };
        blocks.push(json!({
            "id": format!("off_{}_{}", blocks.len() + 1, i),
            "type": btype,
            "text": text
        }));
    }

    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let doc = json!({
        "format": "templnote",
        "version": 1,
        "blocks": blocks
    });
    std::fs::write(&target, serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?)
        .map_err(|e| format!("Failed to write {}: {e}", target.display()))?;

    Ok(json!({
        "path": target.to_string_lossy(),
        "blocks": doc["blocks"].as_array().map(|a| a.len()).unwrap_or(0),
        "offline": true
    }))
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
        // A top lexical hit and a top vector hit must score the same. The old
        // chained iterator gave the second list hit rank 1 instead of rank 0.
        let merged = rrf_merge(vec![hit("a", "1")], vec![hit("b", "1")], 10);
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
        let merged = rrf_merge(vec![hit("a", "1")], vec![hit("a", "1")], 10);
        assert_eq!(merged.len(), 1);
        assert!((merged[0].score - 2.0 / 61.0).abs() < 1e-12);
    }

    #[test]
    fn respects_limit() {
        let bm25 = (0..10).map(|i| hit("a", &i.to_string())).collect();
        let merged = rrf_merge(bm25, Vec::new(), 3);
        assert_eq!(merged.len(), 3);
    }

    #[test]
    fn grid_tools_are_registered() {
        let tools = super::list_tools_json();
        let names: Vec<&str> = tools
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(names.contains(&"templnote_list_grids"));
        assert!(names.contains(&"templnote_query_grid"));
        assert!(names.contains(&"templnote_create_grid_row"));
        assert!(names.contains(&"templnote_update_grid_properties"));
    }
}
