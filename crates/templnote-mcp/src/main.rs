//! Basic MCP server for templnote workspaces over stdio.
//!
//! Speaks JSON-RPC 2.0 (newline-delimited) as required by the Model
//! Context Protocol: `initialize`, `ping`, `tools/list`, `tools/call`.
//! All diagnostics go to stderr; stdout is protocol-only.
//!
//! Usage: templnote-mcp [--workspace <path>]
//! The workspace defaults to ~/.local/share/templnote/workspace.db.

use base64::Engine;
use editor_core::{
    BlockAlign, BlockKind, CalloutKind, NamedColor, generate_id, parse_inline_markdown,
};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::{BufRead, Read as _, Write};
use std::path::PathBuf;
use templnote_storage::{
    BlockDto, PropertyDef, SegmentDto, TableDataDto, Workspace, default_workspace_db_path,
    resolve_workspace_db,
};

fn workspace_path_from_args() -> PathBuf {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--workspace"
            && let Some(value) = args.next()
        {
            return PathBuf::from(&value);
        }
        if let Some(value) = arg.strip_prefix("--workspace=") {
            return PathBuf::from(value);
        }
    }
    default_workspace_db_path()
}

fn main() {
    let db_path = workspace_path_from_args();
    let open_result = Workspace::open(&resolve_workspace_db(&db_path));
    let mut workspace = match open_result {
        Ok(ws) => ws,
        Err(e) => {
            eprintln!(
                "templnote-mcp: failed to open workspace {}: {e}",
                db_path.display()
            );
            std::process::exit(1);
        }
    };
    if let Err(e) = workspace.ensure_default_page() {
        eprintln!("templnote-mcp: failed to ensure default page: {e}");
        std::process::exit(1);
    }
    eprintln!(
        "templnote-mcp serving workspace {} ({} tools); waiting on stdin",
        db_path.display(),
        tool_definitions().len()
    );

    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    let mut reader = std::io::BufReader::new(stdin.lock());
    // Bound per-message size so a buggy/malicious client cannot OOM
    // the server with one endless line.
    const MAX_LINE_BYTES: u64 = 256 * 1024 * 1024;
    loop {
        let mut raw_line = String::new();
        let n = match reader
            .by_ref()
            .take(MAX_LINE_BYTES)
            .read_line(&mut raw_line)
        {
            Ok(n) => n,
            Err(_) => break,
        };
        if n == 0 {
            break;
        }
        if raw_line.len() as u64 >= MAX_LINE_BYTES && !raw_line.ends_with('\n') {
            eprintln!("mcp: oversized message line; closing");
            break;
        }
        let line = raw_line.as_str();
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            let _ = write_response(
                &mut stdout,
                Value::Null,
                Err((-32700, "parse error".to_string())),
            );
            continue;
        };
        // Notifications have no id and get no response.
        let Some(id) = message.get("id").cloned().filter(|v| !v.is_null()) else {
            continue;
        };
        if let Some(idv) = message.get("id")
            && !matches!(idv, Value::Number(_) | Value::String(_) | Value::Null)
        {
            let _ = write_response(
                &mut stdout,
                Value::Null,
                Err((-32600, "invalid request: id must be a scalar".to_string())),
            );
            continue;
        }
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        let params = message.get("params").unwrap_or(&Value::Null);
        let response = handle(&mut workspace, method, params);
        if write_response(&mut stdout, id, response).is_err() {
            break;
        }
    }
}

fn write_response(
    stdout: &mut impl Write,
    id: Value,
    result: Result<Value, (i64, String)>,
) -> std::io::Result<()> {
    let payload = match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, message)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": code, "message": message},
        }),
    };
    writeln!(stdout, "{payload}")?;
    stdout.flush()
}

fn handle(workspace: &mut Workspace, method: &str, params: &Value) -> Result<Value, (i64, String)> {
    match method {
        "initialize" => {
            let protocol = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("2025-03-26");
            Ok(json!({
                "protocolVersion": protocol,
                "capabilities": {"tools": {}},
                "serverInfo": {
                    "name": "templnote-mcp",
                    "version": env!("CARGO_PKG_VERSION"),
                },
                "instructions": "templnote block editor. Read with get_document, \
                    edit with insert_blocks/update_block/delete_blocks/move_block. \
                    Block content is extended Markdown (**bold**, *italic*, `code`, \
                    ~~strike~~, ==highlight==, [span]{color=red,bold}) or a segment array. \
                    Pass the revision you read to mutating tools to avoid overwriting \
                    concurrent human edits.",
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tool_definitions()})),
        "tools/call" => Ok(call_tool(workspace, params)),
        other => Err((-32601, format!("method not found: {other}"))),
    }
}

fn tool_result(payload: Value) -> Value {
    json!({
        "content": [{"type": "text", "text": serde_json::to_string_pretty(&payload).unwrap_or_default()}],
        "isError": false,
    })
}

fn tool_error(message: String) -> Value {
    json!({
        "content": [{"type": "text", "text": message}],
        "isError": true,
    })
}

fn call_tool(workspace: &mut Workspace, params: &Value) -> Value {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return tool_error("tools/call missing string params.name".to_string());
    };
    let empty_args = json!({});
    let args = params.get("arguments").unwrap_or(&empty_args);
    if !args.is_object() {
        return tool_error("params.arguments must be an object".to_string());
    }
    match dispatch(workspace, name, args) {
        Ok(payload) => tool_result(payload),
        Err(message) => tool_error(message),
    }
}

type ToolResult<T> = Result<T, String>;

fn resolve_page_id(workspace: &mut Workspace, args: &Value) -> ToolResult<String> {
    if let Some(id) = args.get("page_id").and_then(Value::as_str)
        && !id.is_empty()
    {
        return Ok(id.to_owned());
    }
    workspace
        .ensure_default_page()
        .map(|page| page.id)
        .map_err(|e| e.to_string())
}

fn expected_revision(args: &Value) -> Result<Option<u64>, String> {
    match args.get("revision") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .map(Some)
            .ok_or_else(|| "revision must be a non-negative integer".to_string()),
    }
}

fn require_string<'a>(args: &'a Value, key: &str) -> ToolResult2<'a> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing required string argument: {key}"))
}

type ToolResult2<'a> = Result<&'a str, String>;

/// Serializes a tool result; failures surface as a logged
/// explicit null rather than being indistinguishable from a
/// legitimate null result.
fn j<T: serde::Serialize>(v: T) -> Value {
    serde_json::to_value(v).unwrap_or_else(|e| {
        eprintln!("failed to serialize tool result: {e}");
        Value::Null
    })
}

/// Optional `limit` argument clamped to `1..=max` (default when
/// absent); non-integer values are rejected.
fn capped_limit(args: &Value, default: usize, max: usize) -> Result<usize, String> {
    match args.get("limit") {
        None | Some(Value::Null) => Ok(default),
        Some(v) => {
            let n = v.as_u64().ok_or("limit must be a non-negative integer")?;
            Ok(usize::try_from(n)
                .map_err(|_| "limit out of range".to_string())?
                .clamp(1, max))
        }
    }
}

fn dispatch(workspace: &mut Workspace, name: &str, args: &Value) -> ToolResult<Value> {
    match name {
        "list_pages" => {
            let limit = capped_limit(args, 1000, 10_000)?;
            // Fetch one extra to report truncation accurately.
            let fetched = workspace
                .list_pages_limited(Some(limit + 1))
                .map_err(|e| e.to_string())?;
            let truncated = fetched.len() > limit;
            let pages: Vec<_> = fetched.into_iter().take(limit).collect();
            Ok(json!({"pages": j(pages), "truncated": truncated, "limit": limit}))
        }
        "get_document" => {
            let page_id = resolve_page_id(workspace, args)?;
            let page = workspace
                .get_page(&page_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("page not found: {page_id}"))?;
            if dto_tree_count(&page.blocks) > 50_000 {
                return Err(
                    "document exceeds 50000 blocks; use get_block for individual blocks"
                        .to_string(),
                );
            }
            Ok(j(page))
        }
        "get_block" => {
            let page_id = resolve_page_id(workspace, args)?;
            let block_id = require_string(args, "block_id")?.to_owned();
            let block = workspace
                .get_block(&page_id, &block_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("block not found: {block_id}"))?;
            Ok(j(block))
        }
        "insert_blocks" => insert_blocks(workspace, args),
        "update_block" => update_block(workspace, args),
        "delete_blocks" => delete_blocks(workspace, args),
        "move_block" => move_block(workspace, args),
        "get_database" => {
            let page_id = resolve_page_id(workspace, args)?;
            let database = workspace
                .get_database_for_page(&page_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("page is not a database: {page_id}"))?;
            let limit = capped_limit(args, 1000, 10_000)?;
            let fetched = workspace
                .list_rows_limited(&page_id, Some(limit + 1))
                .map_err(|e| e.to_string())?;
            let truncated = fetched.len() > limit;
            let rows: Vec<_> = fetched.into_iter().take(limit).collect();
            Ok(json!({
                "database": j(database),
                "rows": j(rows),
                "truncated": truncated,
                "limit": limit,
            }))
        }
        "create_database" => {
            let page_id = resolve_page_id(workspace, args)?;
            let title = args
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Database")
                .to_owned();
            let schema_input = args
                .get("schema")
                .and_then(Value::as_array)
                .ok_or("missing required array argument: schema")?;
            if schema_input.len() > 128 {
                return Err("database schema must have at most 128 properties".to_string());
            }
            let mut schema: Vec<PropertyDef> = Vec::new();
            for (i, item) in schema_input.iter().enumerate() {
                let name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or("schema property missing name")?
                    .to_owned();
                let kind = item
                    .get("kind")
                    .and_then(Value::as_str)
                    .ok_or("schema property missing kind")?
                    .to_owned();
                if !templnote_storage::VALID_PROPERTY_KINDS.contains(&kind.as_str()) {
                    return Err(format!("invalid property kind: {kind}"));
                }
                let id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        let slug: String = name
                            .to_lowercase()
                            .chars()
                            .map(|c| if c.is_alphanumeric() { c } else { '_' })
                            .collect();
                        let slug = slug.trim_matches('_');
                        if schema.iter().any(|p: &PropertyDef| p.id == slug) {
                            format!("{slug}_{i}")
                        } else {
                            slug.to_owned()
                        }
                    });
                let options = item
                    .get("options")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let target_database_id = item
                    .get("target_database_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                schema.push(PropertyDef {
                    id,
                    name,
                    kind,
                    options,
                    target_database_id,
                });
            }
            if !schema.iter().any(|p| p.kind == "title") {
                schema.insert(
                    0,
                    PropertyDef {
                        id: "title".into(),
                        name: "Name".into(),
                        kind: "title".into(),
                        options: vec![],
                        target_database_id: None,
                    },
                );
            }
            let database = workspace
                .create_database(&page_id, &title, schema)
                .map_err(|e| e.to_string())?;
            Ok(j(database))
        }
        "query_database" => {
            let page_id = resolve_page_id(workspace, args)?;
            let database = workspace
                .get_database_for_page(&page_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("page is not a database: {page_id}"))?;
            let rows = workspace.list_rows(&page_id).map_err(|e| e.to_string())?;
            let config: templnote_storage::DatabaseViewConfig = args
                .get("config")
                .map(|v| serde_json::from_value(v.clone()).map_err(|e| e.to_string()))
                .transpose()?
                .unwrap_or_default();
            let result = templnote_storage::query_rows(&database, &rows, &config);
            let matched_rows: Vec<_> = result
                .row_indices
                .iter()
                .filter_map(|&i| rows.get(i))
                .collect();
            Ok(json!({
                "database": j(database),
                "rows": j(&matched_rows),
                "total": matched_rows.len(),
            }))
        }
        "list_database_views" => {
            let database_id = require_string(args, "database_id")?.to_owned();
            let views = workspace
                .list_database_views(&database_id)
                .map_err(|e| e.to_string())?;
            Ok(json!({"views": j(views)}))
        }
        "create_database_view" => {
            let database_id = require_string(args, "database_id")?.to_owned();
            let name = require_string(args, "name")?.to_owned();
            let kind_str = require_string(args, "kind")?;
            let kind = templnote_storage::DatabaseViewKind::from_name(kind_str)
                .ok_or_else(|| format!("invalid view kind: {kind_str}"))?;
            let config: templnote_storage::DatabaseViewConfig = args
                .get("config")
                .map(|v| serde_json::from_value(v.clone()).map_err(|e| e.to_string()))
                .transpose()?
                .unwrap_or_default();
            let view = workspace
                .create_database_view(&database_id, &name, kind, config)
                .map_err(|e| e.to_string())?;
            Ok(j(view))
        }
        "list_templates" => {
            let templates = workspace.list_templates().map_err(|e| e.to_string())?;
            Ok(json!({"templates": j(templates)}))
        }
        "set_page_template" => {
            let page_id = resolve_page_id(workspace, args)?;
            let is_template = args
                .get("is_template")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            workspace
                .set_page_template(&page_id, is_template)
                .map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "page_id": page_id, "is_template": is_template}))
        }
        "create_from_template" => {
            let template_id = require_string(args, "template_id")?.to_owned();
            let title = args
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Untitled")
                .to_owned();
            let parent_id = args.get("parent_id").and_then(Value::as_str);
            let page = workspace
                .create_page_from_template(&template_id, &title, parent_id)
                .map_err(|e| e.to_string())?;
            Ok(j(page))
        }
        "add_row" => {
            let page_id = resolve_page_id(workspace, args)?;
            let title = args.get("title").and_then(Value::as_str).unwrap_or("");
            let row = workspace
                .create_row(&page_id, title)
                .map_err(|e| e.to_string())?;
            Ok(j(row))
        }
        "set_property" => {
            let page_id = require_string(args, "page_id")?.to_owned();
            let database_id = require_string(args, "database_id")?.to_owned();
            let property_id = require_string(args, "property_id")?.to_owned();
            let value = args
                .get("value")
                .ok_or("missing required argument: value")?
                .clone();
            if value.to_string().len() > 1024 * 1024 {
                return Err("property value exceeds 1 MiB limit".to_string());
            }
            workspace
                .set_property(&page_id, &database_id, &property_id, &value)
                .map_err(|e| e.to_string())?;
            Ok(json!({"ok": true}))
        }
        "list_attachments" => {
            let attachments = workspace.list_attachments().map_err(|e| e.to_string())?;
            Ok(json!({"attachments": j(attachments)}))
        }
        "add_attachment" => {
            let filename = require_string(args, "filename")?.to_owned();
            let encoded = require_string(args, "data_base64")?;
            if encoded.trim().len() > 140_000_000 {
                return Err("attachment exceeds 100 MiB limit".to_string());
            }
            let data = base64::engine::general_purpose::STANDARD
                .decode(encoded.trim())
                .map_err(|e| format!("invalid base64 data: {e}"))?;
            if data.len() > 100 * 1024 * 1024 {
                return Err("attachment exceeds 100 MiB limit".to_string());
            }
            let mime = args
                .get("mime")
                .and_then(Value::as_str)
                .unwrap_or("application/octet-stream")
                .to_owned();
            let summary = workspace
                .add_attachment(&filename, &mime, &data)
                .map_err(|e| e.to_string())?;
            Ok(j(summary))
        }
        other => Err(format!("unknown tool: {other}")),
    }
}

fn load_blocks(workspace: &Workspace, page_id: &str) -> ToolResult<Vec<BlockDto>> {
    workspace.get_blocks(page_id).map_err(|e| e.to_string())
}

/// Finds a DTO by id anywhere in the tree (top level or inside
/// any column of a Columns block).
fn find_dto_mut<'a>(dtos: &'a mut [BlockDto], id: &str) -> Option<&'a mut BlockDto> {
    for block in dtos {
        if block.id == id {
            return Some(block);
        }
        if let Some(cols) = &mut block.columns {
            for col in cols {
                if let Some(found) = find_dto_mut(col, id) {
                    return Some(found);
                }
            }
        }
    }
    None
}

/// Removes a DTO by id from wherever it lives in the tree.
fn remove_dto(dtos: &mut Vec<BlockDto>, id: &str) -> Option<BlockDto> {
    if let Some(i) = dtos.iter().position(|b| b.id == id) {
        return Some(dtos.remove(i));
    }
    for block in dtos {
        if let Some(cols) = &mut block.columns {
            for col in cols {
                if let Some(found) = remove_dto(col, id) {
                    return Some(found);
                }
            }
        }
    }
    None
}

/// Inserts `block` immediately after `after_id` in whichever list
/// (top level or a column) contains it. On failure the block is
/// handed back in `Err` (no clones are made while searching).
fn insert_after_dto(
    dtos: &mut Vec<BlockDto>,
    after_id: &str,
    block: BlockDto,
) -> Result<(), Box<BlockDto>> {
    if let Some(i) = dtos.iter().position(|b| b.id == after_id) {
        dtos.insert(i + 1, block);
        return Ok(());
    }
    let mut block = block;
    for b in dtos {
        if let Some(cols) = &mut b.columns {
            for col in cols.iter_mut() {
                match insert_after_dto(col, after_id, block) {
                    Ok(()) => return Ok(()),
                    Err(returned) => block = *returned,
                }
            }
        }
    }
    Err(Box::new(block))
}

/// Total block count of a DTO tree (columns children included).
fn dto_tree_count(dtos: &[BlockDto]) -> usize {
    dtos.iter()
        .map(|b| {
            1 + b
                .columns
                .as_ref()
                .map(|cols| cols.iter().map(|c| dto_tree_count(c)).sum::<usize>())
                .unwrap_or(0)
        })
        .sum()
}

/// Total content bytes of a DTO tree (segment + table-cell text).
fn dto_tree_bytes(dtos: &[BlockDto]) -> usize {
    dtos.iter()
        .map(|b| {
            let mut n: usize = b.content.iter().map(|s| s.text.len()).sum();
            if let Some(table) = &b.table {
                for row in &table.rows {
                    for cell in row {
                        n += cell.iter().map(|s| s.text.len()).sum::<usize>();
                    }
                }
            }
            n += b
                .columns
                .as_ref()
                .map(|cols| cols.iter().map(|c| dto_tree_bytes(c)).sum::<usize>())
                .unwrap_or(0);
            n
        })
        .sum()
}

/// Single-pass recursive removal of every id in `set`.
fn retain_dtos(dtos: &mut Vec<BlockDto>, set: &std::collections::HashSet<String>) {
    dtos.retain(|b| !set.contains(&b.id));
    for b in dtos.iter_mut() {
        if let Some(cols) = &mut b.columns {
            for col in cols.iter_mut() {
                retain_dtos(col, set);
            }
        }
    }
}

fn dto_exists(dtos: &[BlockDto], id: &str) -> bool {
    dtos.iter().any(|b| {
        b.id == id
            || b.columns
                .as_ref()
                .is_some_and(|cols| cols.iter().any(|c| dto_exists(c, id)))
    })
}

/// Parses a `columns` input value: array of per-column block-input
/// arrays. Nested Columns inside a column are rejected.
fn parse_columns_input(value: &Value) -> Result<Vec<Vec<BlockDto>>, String> {
    let cols = value
        .as_array()
        .ok_or("columns must be an array of column arrays")?;
    if cols.len() > 5 {
        return Err("at most 5 columns per group".to_string());
    }
    let mut out = Vec::with_capacity(cols.len());
    for col in cols {
        let items = col
            .as_array()
            .ok_or("each column must be an array of block inputs")?;
        if items.len() > 1000 {
            return Err("at most 1000 blocks per column".to_string());
        }
        let mut blocks = Vec::with_capacity(items.len());
        for item in items {
            blocks.push(block_dto_from_input_depth(item, 1)?);
        }
        out.push(blocks);
    }
    Ok(out)
}

fn save_blocks(
    workspace: &mut Workspace,
    page_id: &str,
    blocks: &[BlockDto],
    args: &Value,
) -> ToolResult<u64> {
    workspace
        .save_blocks(page_id, blocks, expected_revision(args)?)
        .map_err(|e| e.to_string())
}

fn insert_blocks(workspace: &mut Workspace, args: &Value) -> ToolResult<Value> {
    let page_id = resolve_page_id(workspace, args)?;
    let inputs = args
        .get("blocks")
        .and_then(Value::as_array)
        .ok_or("missing required array argument: blocks")?;
    if inputs.is_empty() {
        return Err("blocks must not be empty".to_string());
    }
    if inputs.len() > 1000 {
        return Err("at most 1000 blocks per insert_blocks call".to_string());
    }
    let mut new_blocks = Vec::with_capacity(inputs.len());
    for input in inputs {
        new_blocks.push(block_dto_from_input(input)?);
    }
    // Cumulative budgets across the whole nested tree (the
    // per-field caps alone allow ~1000 columns x 1000 children).
    if dto_tree_count(&new_blocks) > 10_000 {
        return Err("insert exceeds 10000 total blocks (including column children)".to_string());
    }
    if dto_tree_bytes(&new_blocks) > 64 * 1024 * 1024 {
        return Err("insert exceeds 64 MiB total content".to_string());
    }
    let mut blocks = load_blocks(workspace, &page_id)?;
    let mut inserted_ids: Vec<String> = Vec::new();
    fn collect_ids(dtos: &[BlockDto], out: &mut Vec<String>) {
        for b in dtos {
            out.push(b.id.clone());
            if let Some(cols) = &b.columns {
                for col in cols {
                    collect_ids(col, out);
                }
            }
        }
    }
    collect_ids(&new_blocks, &mut inserted_ids);
    match args.get("after_block_id") {
        None | Some(Value::Null) => {
            for (offset, block) in new_blocks.into_iter().enumerate() {
                blocks.insert(offset, block);
            }
        }
        Some(Value::String(after_id)) => {
            if !dto_exists(&blocks, after_id) {
                return Err(format!("after_block_id not found: {after_id}"));
            }
            let mut prev = after_id.clone();
            for block in new_blocks {
                let next_prev = block.id.clone();
                match insert_after_dto(&mut blocks, &prev, block) {
                    Ok(()) => prev = next_prev,
                    Err(_) => {
                        return Err(format!("after_block_id not found: {prev}"));
                    }
                }
            }
        }
        Some(_) => return Err("after_block_id must be a string or null".to_string()),
    }
    let revision = save_blocks(workspace, &page_id, &blocks, args)?;
    Ok(json!({
        "page_id": page_id,
        "revision": revision,
        "inserted_block_ids": inserted_ids,
    }))
}

fn update_block(workspace: &mut Workspace, args: &Value) -> ToolResult<Value> {
    let page_id = resolve_page_id(workspace, args)?;
    let block_id = require_string(args, "block_id")?.to_owned();
    let mut blocks = load_blocks(workspace, &page_id)?;
    let Some(block) = find_dto_mut(&mut blocks, &block_id) else {
        return Err(format!("block not found: {block_id}"));
    };
    // Effective kind first: source kinds (code/math/diagram)
    // must store string content verbatim, never Markdown-parsed
    // (mirrors the insert path). Type/level validation itself
    // still happens below.
    let effective_kind: String = if let Some(type_name) = args.get("type").and_then(Value::as_str) {
        let level = match args.get("level") {
            Some(v) => u32::try_from(v.as_u64().ok_or("level must be a non-negative integer")?)
                .map_err(|_| "level out of range".to_string())?,
            None => {
                if block.kind == "heading" {
                    block.level
                } else {
                    1
                }
            }
        };
        BlockKind::from_name(type_name, level)
            .ok_or_else(|| format!("invalid block type: {type_name}"))?
            .name()
            .to_owned()
    } else if args.get("columns").is_some() {
        "columns".to_string()
    } else if args.get("table").is_some() || args.get("rows").is_some() {
        "table".to_string()
    } else {
        block.kind.clone()
    };
    if let Some(content) = args.get("content") {
        block.content = if matches!(effective_kind.as_str(), "code" | "math" | "diagram")
            && let Some(text) = content.as_str()
        {
            if text.len() > 1024 * 1024 {
                return Err("source content exceeds 1 MiB limit".to_string());
            }
            vec![SegmentDto {
                text: text.to_owned(),
                ..Default::default()
            }]
        } else {
            content_from_input(content)?
        };
    }
    if let Some(type_name) = args.get("type") {
        let type_name = type_name.as_str().ok_or("type must be a string")?;
        let level = match args.get("level") {
            Some(v) => u32::try_from(v.as_u64().ok_or("level must be a non-negative integer")?)
                .map_err(|_| "level out of range".to_string())?,
            None => {
                if block.kind == "heading" {
                    block.level
                } else {
                    1
                }
            }
        };
        let kind = BlockKind::from_name(type_name, level)
            .ok_or_else(|| format!("invalid block type: {type_name}"))?;
        block.kind = kind.name().to_owned();
        if kind.heading_level().is_some() {
            block.level = kind.heading_level().unwrap();
        }
    }
    if let Some(level) = args.get("level") {
        let level = u32::try_from(
            level
                .as_u64()
                .ok_or("level must be a non-negative integer")?,
        )
        .map_err(|_| "level out of range".to_string())?;
        if block.kind == "heading" && !(1..=6).contains(&level) {
            return Err("heading level must be 1..=6".to_string());
        }
        block.level = level;
    }
    if let Some(checked) = args.get("checked") {
        block.checked = checked.as_bool().ok_or("checked must be a boolean")?;
    }
    if let Some(attachment_id) = args.get("attachment_id") {
        block.attachment_id = if attachment_id.is_null() {
            None
        } else {
            Some(
                attachment_id
                    .as_str()
                    .ok_or("attachment_id must be a string or null")?
                    .to_owned(),
            )
        };
    }
    if let Some(language) = args.get("language") {
        block.language = if language.is_null() {
            None
        } else {
            Some(
                language
                    .as_str()
                    .ok_or("language must be a string or null")?
                    .to_owned(),
            )
        };
    }
    if let Some(align) = args.get("align") {
        block.align = if align.is_null() {
            None
        } else {
            let name = align.as_str().ok_or("align must be a string or null")?;
            let parsed =
                BlockAlign::from_name(name).ok_or_else(|| format!("invalid alignment: {name}"))?;
            Some(parsed.name().to_owned())
        };
    }
    if let Some(font) = args.get("font") {
        block.font = if font.is_null() {
            None
        } else {
            Some(
                font.as_str()
                    .ok_or("font must be a string or null")?
                    .to_owned(),
            )
        };
    }
    if args.get("table").is_some() || args.get("rows").is_some() {
        block.table = Some(parse_table_input(args)?);
        if args.get("type").is_none() {
            block.kind = "table".to_string();
        }
    }
    if let Some(callout) = args.get("callout") {
        let name = callout.as_str().ok_or("callout must be a string")?;
        let kind = CalloutKind::from_name(name)
            .ok_or_else(|| format!("invalid callout variant: {name}"))?;
        block.callout = Some(kind.name().to_owned());
    }
    if let Some(collapsed) = args.get("collapsed") {
        block.collapsed = collapsed.as_bool().ok_or("collapsed must be a boolean")?;
    }
    if let Some(cols) = args.get("columns") {
        let parsed = parse_columns_input(cols)?;
        let count: usize = parsed.iter().map(|c| c.len()).sum();
        if count > 1000 {
            return Err("columns cannot contain more than 1000 blocks total".to_string());
        }
        block.columns = Some(parsed);
        block.kind = "columns".to_string();
    }
    if let Some(weights) = args.get("column_weights") {
        let arr = weights
            .as_array()
            .ok_or("column_weights must be an array of numbers")?;
        let mut parsed = Vec::with_capacity(arr.len());
        for w in arr {
            let w = w.as_f64().ok_or("column_weights must be numbers")?;
            if !w.is_finite() || w <= 0.0 {
                return Err("column_weights must be positive finite numbers".to_string());
            }
            parsed.push(w as f32);
        }
        block.column_weights = parsed;
    }
    // Normalize fields that only apply to specific kinds.
    if block.kind == "divider" {
        block.content = Vec::new();
    }
    if block.kind != "todo" {
        block.checked = false;
    }
    if !matches!(
        block.kind.as_str(),
        "code" | "math" | "diagram" | "footnote"
    ) {
        block.language = None;
    }
    if block.kind != "table" {
        block.table = None;
    }
    if block.kind != "callout" {
        block.callout = None;
    }
    if !matches!(block.kind.as_str(), "image" | "audio" | "video" | "file") {
        block.attachment_id = None;
    }
    if block.kind != "columns" {
        block.columns = None;
        block.column_weights.clear();
    }
    let updated = block.to_block().map_err(|e| e.to_string())?;
    let updated_dto = templnote_storage::block_to_dto(&updated);
    let revision = save_blocks(workspace, &page_id, &blocks, args)?;
    Ok(json!({
        "page_id": page_id,
        "revision": revision,
        "block": j(updated_dto),
    }))
}

fn delete_blocks(workspace: &mut Workspace, args: &Value) -> ToolResult<Value> {
    let page_id = resolve_page_id(workspace, args)?;
    let ids = args
        .get("block_ids")
        .and_then(Value::as_array)
        .ok_or("missing required array argument: block_ids")?;
    if ids.len() > 1000 {
        return Err("at most 1000 block_ids per delete_blocks call".to_string());
    }
    let mut to_delete: HashSet<String> = HashSet::new();
    for id in ids {
        let id = id.as_str().ok_or("block_ids must contain only strings")?;
        to_delete.insert(id.to_owned());
    }
    let mut blocks = load_blocks(workspace, &page_id)?;
    for id in &to_delete {
        if !dto_exists(&blocks, id) {
            return Err(format!("block not found: {id}"));
        }
    }
    retain_dtos(&mut blocks, &to_delete);
    let revision = save_blocks(workspace, &page_id, &blocks, args)?;
    let mut deleted: Vec<String> = to_delete.into_iter().collect();
    deleted.sort();
    Ok(json!({
        "page_id": page_id,
        "revision": revision,
        "deleted_block_ids": deleted,
    }))
}

fn move_block(workspace: &mut Workspace, args: &Value) -> ToolResult<Value> {
    let page_id = resolve_page_id(workspace, args)?;
    let block_id = require_string(args, "block_id")?.to_owned();
    let mut blocks = load_blocks(workspace, &page_id)?;
    let Some(block) = remove_dto(&mut blocks, &block_id) else {
        return Err(format!("block not found: {block_id}"));
    };
    match args.get("after_block_id") {
        None | Some(Value::Null) => {
            blocks.insert(0, block);
        }
        Some(Value::String(after_id)) => {
            if after_id == &block_id {
                return Err("cannot move a block after itself".to_string());
            }
            if insert_after_dto(&mut blocks, after_id, block).is_err() {
                return Err(format!("after_block_id not found: {after_id}"));
            }
        }
        Some(_) => return Err("after_block_id must be a string or null".to_string()),
    }
    let revision = save_blocks(workspace, &page_id, &blocks, args)?;
    Ok(json!({
        "page_id": page_id,
        "revision": revision,
        "block_id": block_id,
    }))
}

fn block_dto_from_input(input: &Value) -> Result<BlockDto, String> {
    block_dto_from_input_depth(input, 0)
}

fn block_dto_from_input_depth(input_val: &Value, depth: usize) -> Result<BlockDto, String> {
    let input = input_val.as_object().ok_or("each block must be an object")?;
    // Imply the kind from payloads when `type` is omitted
    // (mirrors update_block): a columns/table payload without
    // a matching type must not silently become a paragraph.
    let type_name = input
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            if input.get("columns").is_some_and(|v| !v.is_null()) {
                "columns"
            } else if input.get("table").is_some_and(|v| !v.is_null())
                || input.get("rows").is_some()
            {
                "table"
            } else {
                "paragraph"
            }
        });
    let level = match input.get("level") {
        Some(v) => u32::try_from(v.as_u64().ok_or("level must be a non-negative integer")?)
            .map_err(|_| "level out of range".to_string())?,
        None => {
            if type_name == "heading" {
                1
            } else {
                0
            }
        }
    };
    let kind = BlockKind::from_name(type_name, level)
        .ok_or_else(|| format!("invalid block type: {type_name}"))?;
    if kind == BlockKind::Columns && depth > 0 {
        return Err("columns cannot nest inside a column".to_string());
    }
    let (columns, column_weights) = if kind == BlockKind::Columns {
        let cols = match input.get("columns") {
            Some(v) if !v.is_null() => parse_columns_input(v)?,
            _ => Vec::new(),
        };
        if cols.is_empty() || cols.iter().any(|c| c.is_empty()) {
            return Err("columns block requires at least one non-empty column".to_string());
        }
        let weights = match input.get("column_weights") {
            Some(v) if !v.is_null() => {
                let arr = v
                    .as_array()
                    .ok_or("column_weights must be an array of numbers")?;
                let mut parsed = Vec::with_capacity(arr.len());
                for w in arr {
                    let w = w.as_f64().ok_or("column_weights must be numbers")?;
                    if !w.is_finite() || w <= 0.0 {
                        return Err("column_weights must be positive finite numbers".to_string());
                    }
                    parsed.push(w as f32);
                }
                parsed
            }
            _ => vec![1.0; cols.len()],
        };
        (Some(cols), weights)
    } else {
        (None, Vec::new())
    };
    let checked = input
        .get("checked")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let language = input
        .get("language")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let content = match input.get("content") {
        None | Some(Value::Null) => Vec::new(),
        Some(content) => {
            if matches!(kind, BlockKind::Code | BlockKind::Math | BlockKind::Diagram)
                && let Some(text) = content.as_str()
            {
                if text.len() > 1024 * 1024 {
                    return Err("source content exceeds 1 MiB limit".to_string());
                }
                // Source blocks keep their text verbatim (no Markdown
                // interpretation of e.g. TeX or diagram source).
                vec![SegmentDto {
                    text: text.to_owned(),
                    ..Default::default()
                }]
            } else {
                content_from_input(content)?
            }
        }
    };
    let canonical_level = kind.heading_level().unwrap_or(level);
    let attachment_id = input
        .get("attachment_id")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let table = if kind == BlockKind::Table {
        Some(parse_table_input(input_val)?)
    } else {
        None
    };
    let callout = if kind == BlockKind::Callout {
        Some(match input.get("callout") {
            None | Some(Value::Null) => "note".to_string(),
            Some(v) => {
                let name = v.as_str().ok_or("callout must be a string")?;
                CalloutKind::from_name(name)
                    .ok_or_else(|| format!("invalid callout variant: {name}"))?
                    .name()
                    .to_owned()
            }
        })
    } else {
        None
    };
    let collapsed = input
        .get("collapsed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let align = match input.get("align") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let name = v.as_str().ok_or("align must be a string")?;
            Some(
                BlockAlign::from_name(name)
                    .ok_or_else(|| format!("invalid alignment: {name}"))?
                    .name()
                    .to_owned(),
            )
        }
    };
    let font = match input.get("font") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_str().ok_or("font must be a string")?.to_owned()),
    };
    let database_ref = if kind == BlockKind::DatabaseView {
        input.get("database_ref").and_then(|v| {
            serde_json::from_value::<templnote_storage::DatabaseRefDto>(v.clone()).ok()
        })
    } else {
        None
    };
    Ok(BlockDto {
        id: generate_id(),
        kind: kind.name().to_owned(),
        level: canonical_level,
        checked: kind == BlockKind::Todo && checked,
        language: if matches!(
            kind,
            BlockKind::Code | BlockKind::Math | BlockKind::Diagram | BlockKind::Footnote
        ) {
            language
        } else {
            None
        },
        table,
        callout,
        collapsed,
        align,
        font,
        database_ref,
        attachment_id: if matches!(
            kind,
            BlockKind::Image | BlockKind::Audio | BlockKind::Video | BlockKind::File
        ) {
            attachment_id
        } else {
            None
        },
        parent_id: None,
        column: 0,
        columns,
        column_weights,
        content: if kind == BlockKind::Divider {
            Vec::new()
        } else {
            content
        },
    })
}

/// Parses a table payload: `{"rows": [[cell, ...], ...],
/// "align": ["left", "center", ...]}` where a cell is a Markdown
/// string or an array of segments. Also accepts the payload nested
/// under a `"table"` key on the block/object.
fn parse_table_input(input: &Value) -> Result<TableDataDto, String> {
    let source = input.get("table").filter(|v| !v.is_null()).unwrap_or(input);
    let rows_val = source
        .get("rows")
        .ok_or("table block requires a rows array")?;
    let rows_arr = rows_val
        .as_array()
        .ok_or("table rows must be an array of arrays")?;
    if rows_arr.len() > 512 {
        return Err("table must have at most 512 rows".to_string());
    }
    let mut rows = Vec::with_capacity(rows_arr.len());
    for row in rows_arr {
        let cells = row
            .as_array()
            .ok_or("each table row must be an array of cells")?;
        if cells.len() > 64 {
            return Err("table must have at most 64 columns".to_string());
        }
        let mut out_row = Vec::with_capacity(cells.len());
        for cell in cells {
            out_row.push(content_from_input(cell)?);
        }
        rows.push(out_row);
    }
    let align = match source.get("align") {
        None | Some(Value::Null) => Vec::new(),
        Some(v) => {
            let arr = v
                .as_array()
                .ok_or("table align must be an array of strings")?;
            if arr.len() > 64 {
                return Err("table align must have at most 64 entries".to_string());
            }
            let mut out = Vec::with_capacity(arr.len());
            for a in arr {
                let name = a.as_str().ok_or("table align entries must be strings")?;
                match name {
                    "left" | "center" | "right" => out.push(name.to_owned()),
                    _ => return Err(format!("invalid table alignment: {name}")),
                }
            }
            out
        }
    };
    Ok(TableDataDto { align, rows })
}

fn content_from_input(content: &Value) -> Result<Vec<SegmentDto>, String> {
    match content {
        Value::String(text) => {
            if text.len() > 1024 * 1024 {
                return Err("content string exceeds 1 MiB limit".to_string());
            }
            Ok(parse_inline_markdown(text)
                .iter()
                .map(SegmentDto::from)
                .collect())
        }
        Value::Array(segments) => {
            if segments.len() > 10_000 {
                return Err("content must have at most 10000 segments".to_string());
            }
            let mut out = Vec::with_capacity(segments.len());
            for segment in segments {
                out.push(segment_from_input(segment)?);
            }
            Ok(out)
        }
        _ => Err("content must be a string or an array of segments".to_string()),
    }
}

fn segment_from_input(segment: &Value) -> Result<SegmentDto, String> {
    let segment = segment
        .as_object()
        .ok_or("each content segment must be an object")?;
    let text = segment
        .get("text")
        .and_then(Value::as_str)
        .ok_or("segment missing required string field: text")?
        .to_owned();
    if text.len() > 1024 * 1024 {
        return Err("segment text exceeds 1 MiB limit".to_string());
    }
    let bool_field = |key: &str| -> Result<bool, String> {
        match segment.get(key) {
            None | Some(Value::Null) => Ok(false),
            Some(value) => value
                .as_bool()
                .ok_or_else(|| format!("segment field {key} must be a boolean")),
        }
    };
    let color_field = |key: &str| -> Result<Option<String>, String> {
        match segment.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => {
                let name = value
                    .as_str()
                    .ok_or_else(|| format!("segment field {key} must be a string"))?;
                NamedColor::from_name(name)
                    .map(|c| Some(c.name().to_owned()))
                    .ok_or_else(|| format!("invalid color for {key}: {name}"))
            }
        }
    };
    Ok(SegmentDto {
        text,
        bold: bool_field("bold")?,
        italic: bool_field("italic")?,
        underline: bool_field("underline")?,
        strikethrough: bool_field("strikethrough")?,
        subscript: bool_field("subscript")?,
        superscript: bool_field("superscript")?,
        math: bool_field("math")?,
        code: bool_field("code")?,
        color: color_field("color")?,
        highlight: color_field("highlight")?,
        footnote: match segment.get("footnote") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_str()
                    .ok_or("segment field footnote must be a string")?
                    .to_owned(),
            ),
        },
        link: match segment.get("link") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_str()
                    .ok_or("segment field link must be a string")?
                    .to_owned(),
            ),
        },
    })
}

fn block_input_schema() -> Value {
    let colors: Vec<&str> = NamedColor::ALL.iter().map(|c| c.name()).collect();
    let segment_schema = json!({
        "type": "object",
        "properties": {
            "text": {"type": "string"},
            "bold": {"type": "boolean"},
            "italic": {"type": "boolean"},
            "underline": {"type": "boolean"},
            "strikethrough": {"type": "boolean"},
            "code": {"type": "boolean"},
            "color": {"type": "string", "enum": colors},
            "highlight": {"type": "string", "enum": colors},
            "link": {"type": "string", "description": "Link href: URL, page:<id>, page:<id>#block:<id>, wiki:<title>, attachment:<id>, or cite:<key>."},
            "footnote": {"type": "string", "description": "Footnote reference label (renders linked to its definition block)."},
            "subscript": {"type": "boolean"},
            "superscript": {"type": "boolean"},
            "math": {"type": "boolean", "description": "Inline math ($…$): text is the inner LaTeX-ish source."},
        },
        "required": ["text"],
        "additionalProperties": false,
    });
    json!({
        "type": "object",
        "properties": {
            "type": {
                "type": "string",
                "enum": ["paragraph", "heading", "bulleted_list_item",
                         "numbered_list_item", "todo", "quote", "callout", "code", "divider",
                         "image", "audio", "video", "file", "table", "math", "diagram", "footnote",
                         "toggle", "columns"],
                "default": "paragraph",
            },
            "level": {"type": "integer", "minimum": 0,
                      "description": "Heading level 1-6 for heading blocks; indent level otherwise."},
            "table": {"type": "object",
                      "description": "Table blocks only: structured grid. rows is an array of rows; each cell is a Markdown string or segment array.",
                      "properties": {
                          "rows": {"type": "array", "items": {"type": "array"}},
                          "align": {"type": "array", "items": {"type": "string", "enum": ["left", "center", "right"]}},
                      },
                      "required": ["rows"], "additionalProperties": false},
            "callout": {"type": "string", "enum": ["note", "tip", "important", "warning", "caution"],
                        "description": "Callout blocks only: alert variant (default note)."},
            "collapsed": {"type": "boolean", "description": "Toggle blocks only."},
            "columns": {"type": "array", "description": "Columns blocks only: one array of block inputs per column (max 5, no nesting).", "items": {"type": "array"}},
            "column_weights": {"type": "array", "description": "Columns blocks only: positive relative widths per column.", "items": {"type": "number"}},
            "checked": {"type": "boolean", "description": "Todo blocks only."},
            "language": {"type": "string", "description": "Code blocks only, e.g. \"rust\"."},
            "align": {"type": "string", "enum": ["left", "center", "right", "justify"], "description": "Paragraph alignment (default left)."},
            "font": {"type": "string", "description": "Per-block font family override, e.g. \"Charter\"."},
            "attachment_id": {"type": "string", "description": "Media blocks only: attachment ID from add_attachment/list_attachments."},
            "content": {
                "description": "Extended Markdown string, or an array of formatted segments.",
                "anyOf": [{"type": "string"}, {"type": "array", "items": segment_schema}],
            },
        },
        "additionalProperties": false,
    })
}

fn page_id_property() -> Value {
    json!({"type": "string", "description": "Page ID from list_pages. Omit for the default (most recent) page."})
}

fn tool_definitions() -> Vec<Value> {
    let block_schema = block_input_schema();
    vec![
        json!({
            "name": "list_pages",
            "description": "List pages in the workspace with IDs, titles and revisions (most recently updated first).",
            "inputSchema": {"type": "object", "properties": {
                "limit": {"type": "integer", "minimum": 1, "maximum": 10000, "description": "Max pages to return (default 1000)."},
            }, "additionalProperties": false},
        }),
        json!({
            "name": "get_document",
            "description": "Get a page's full canonical blocks (id, type, level, checked, language, content segments) and its current revision. Pass revision back to mutating tools.",
            "inputSchema": {
                "type": "object",
                "properties": {"page_id": page_id_property()},
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "get_block",
            "description": "Get one canonical block by ID.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "page_id": page_id_property(),
                    "block_id": {"type": "string"},
                },
                "required": ["block_id"],
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "insert_blocks",
            "description": "Insert one or more blocks after after_block_id (or at the start when omitted/null). One call is one atomic save. Content accepts extended Markdown: **bold**, *italic*, `code`, ~~strike~~, ==highlight==, [span]{color=red,bold}.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "page_id": page_id_property(),
                    "after_block_id": {"type": ["string", "null"]},
                    "revision": {"type": "integer", "description": "Expected page revision (optimistic concurrency)."},
                    "blocks": {"type": "array", "items": block_schema, "minItems": 1},
                },
                "required": ["blocks"],
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "update_block",
            "description": "Update fields of one block: content (extended Markdown or segments), type, level, checked, language. Unspecified fields are unchanged.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "page_id": page_id_property(),
                    "block_id": {"type": "string"},
                    "revision": {"type": "integer"},
                    "type": {"type": "string", "enum": ["paragraph", "heading", "bulleted_list_item", "numbered_list_item", "todo", "quote", "callout", "code", "divider", "image", "audio", "video", "file", "table", "math", "diagram", "footnote", "toggle", "columns"]},
                    "table": block_schema["properties"]["table"].clone(),
                    "rows": {"type": "array", "description": "Table rows (alternative to the nested table object).", "items": {"type": "array"}},
                    "columns": block_schema["properties"]["columns"].clone(),
                    "column_weights": block_schema["properties"]["column_weights"].clone(),
                    "callout": block_schema["properties"]["callout"].clone(),
                    "collapsed": block_schema["properties"]["collapsed"].clone(),
                    "level": {"type": "integer", "minimum": 0},
                    "checked": {"type": "boolean"},
                    "language": {"type": ["string", "null"]},
                    "align": {"type": ["string", "null"], "enum": ["left", "center", "right", "justify", null]},
                    "font": {"type": ["string", "null"]},
                    "attachment_id": {"type": ["string", "null"]},
                    "content": block_schema["properties"]["content"].clone(),
                },
                "required": ["block_id"],
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "delete_blocks",
            "description": "Delete one or more blocks by ID (all-or-nothing).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "page_id": page_id_property(),
                    "revision": {"type": "integer"},
                    "block_ids": {"type": "array", "items": {"type": "string"}, "minItems": 1},
                },
                "required": ["block_ids"],
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "move_block",
            "description": "Move a block to after after_block_id, or to the start of the page when omitted/null.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "page_id": page_id_property(),
                    "revision": {"type": "integer"},
                    "block_id": {"type": "string"},
                    "after_block_id": {"type": ["string", "null"]},
                },
                "required": ["block_id"],
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "get_database",
            "description": "Get the database hosted on a page (schema) plus its rows (child pages with property values).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "page_id": page_id_property(),
                    "limit": {"type": "integer", "minimum": 1, "maximum": 10000, "description": "Max rows to return (default 1000)."},
                },
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "create_database",
            "description": "Turn a page into a database by attaching a property schema (kinds: title, text, number, select, checkbox, date). A title property is added if missing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "page_id": page_id_property(),
                    "title": {"type": "string"},
                    "schema": {
                        "type": "array",
                        "description": "Properties: {name, kind, options?} (options for select).",
                        "items": {"type": "object", "properties": {
                            "id": {"type": "string"},
                            "name": {"type": "string"},
                            "kind": {"type": "string", "enum": ["title", "text", "number", "select", "checkbox", "date"]},
                            "options": {"type": "array", "items": {"type": "string"}},
                        }, "required": ["name", "kind"], "additionalProperties": false},
                    },
                },
                "required": ["schema"],
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "query_database",
            "description": "Query a database with optional filters, sorts, group_by, and date_property_id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "page_id": page_id_property(),
                    "config": {"type": "object"},
                },
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "list_database_views",
            "description": "List saved views (table, board, calendar) for a database.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "database_id": {"type": "string"},
                },
                "required": ["database_id"],
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "create_database_view",
            "description": "Create a saved view (table, board, calendar) for a database.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "database_id": {"type": "string"},
                    "name": {"type": "string"},
                    "kind": {"type": "string", "enum": ["table", "board", "calendar"]},
                    "config": {"type": "object"},
                },
                "required": ["database_id", "name", "kind"],
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "list_templates",
            "description": "List reusable page and database row templates.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "set_page_template",
            "description": "Mark or unmark a page as a reusable template.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "page_id": page_id_property(),
                    "is_template": {"type": "boolean"},
                },
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "create_from_template",
            "description": "Create a new page (or database row) from a template, expanding {{date}}, {{datetime}}, and {{title}}.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "template_id": {"type": "string"},
                    "title": {"type": "string"},
                    "parent_id": {"type": "string"},
                },
                "required": ["template_id"],
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "add_row",
            "description": "Add a row (child page) to the database hosted on a page.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "page_id": page_id_property(),
                    "title": {"type": "string"},
                },
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "set_property",
            "description": "Set one property value on a row page (title property renames the page).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "page_id": {"type": "string"},
                    "database_id": {"type": "string"},
                    "property_id": {"type": "string"},
                    "value": {},
                },
                "required": ["page_id", "database_id", "property_id", "value"],
                "additionalProperties": false,
            },
        }),
        json!({
            "name": "list_attachments",
            "description": "List stored media attachments (id, filename, mime, size, sha256).",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false},
        }),
        json!({
            "name": "add_attachment",
            "description": "Store a media file (base64-encoded bytes) in the workspace; returns its attachment ID for use in image/audio/video/file blocks. Identical bytes deduplicate.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filename": {"type": "string"},
                    "mime": {"type": "string"},
                    "data_base64": {"type": "string"},
                },
                "required": ["filename", "data_base64"],
                "additionalProperties": false,
            },
        }),
    ]
}
