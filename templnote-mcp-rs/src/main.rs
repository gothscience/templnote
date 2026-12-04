mod chunker;
mod control;
mod embedder;
mod tools;
mod vault_db;
mod zvec_store;

use serde_json::{Value, json};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Semaphore, mpsc};
use tools::{AppState, dispatch_tool, list_tools_json};

#[tokio::main]
async fn main() {
    let state = Arc::new(AppState::new());
    let tool_slots = Arc::new(Semaphore::new(64));

    // All responses go through one writer task so a long-running tool (such as
    // `subscribe`) can finish on a background task without interleaving its
    // JSON with replies to other requests.
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Value>();
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(value) = out_rx.recv().await {
            if write_json(&mut stdout, &value).await.is_err() {
                break;
            }
        }
    });

    let stdin = tokio::io::stdin();
    let mut lines = BufReader::new(stdin).lines();

    loop {
        let line = match lines.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                // A non-UTF-8 line is consumed, so keep serving instead of
                // letting one malformed request terminate the whole server.
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": "Request is not valid UTF-8." }
                });
                if out_tx.send(err).is_err() {
                    break;
                }
                continue;
            }
            Err(_) => break,
        };
        if line.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": "Invalid JSON-RPC request." }
                });
                if out_tx.send(err).is_err() {
                    break;
                }
                continue;
            }
        };

        let method = req["method"].as_str().unwrap_or("");
        if method.starts_with("notifications/") {
            continue;
        }
        let id = req.get("id").cloned().unwrap_or(Value::Null);

        let resp = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": { "listChanged": true } },
                    "serverInfo": { "name": "templnote-mcp-rs", "version": "0.2.0" }
                }
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "tools": list_tools_json() }
            }),
            "tools/call" => {
                let params = &req["params"];
                let name = params["name"].as_str().unwrap_or("").to_string();
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));

                // Run all tool calls concurrently on Tokio tasks so long-running
                // calls (e.g. `templnote_subscribe`, `templnote_sync_vectors`,
                // `templnote_search`) never block the stdin JSON-RPC loop.
                let state = Arc::clone(&state);
                let out_tx = out_tx.clone();
                let permit = match Arc::clone(&tool_slots).try_acquire_owned() {
                    Ok(permit) => permit,
                    Err(_) => {
                        let _ = out_tx.send(tool_response(
                            id,
                            Err("Too many concurrent tool calls; retry shortly.".to_string()),
                        ));
                        continue;
                    }
                };
                tokio::spawn(async move {
                    let _permit = permit;
                    let result = dispatch_tool(&state, &name, args).await;
                    let _ = out_tx.send(tool_response(id, result));
                });
                continue;
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("Method not found: {method}") }
            }),
        };

        if out_tx.send(resp).is_err() {
            break;
        }
    }

    // Let queued replies flush before the runtime stops. A background
    // `subscribe` may still hold a sender, so bound the wait.
    drop(out_tx);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), writer).await;
}

fn tool_response(id: Value, result: Result<Value, String>) -> Value {
    match result {
        Ok(res) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "content": [{ "type": "text", "text": res.to_string() }]
            }
        }),
        Err(e) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "isError": true,
                "content": [{ "type": "text", "text": e }]
            }
        }),
    }
}

async fn write_json(stdout: &mut tokio::io::Stdout, v: &Value) -> std::io::Result<()> {
    let mut s = serde_json::to_string(v).unwrap_or_default();
    s.push('\n');
    stdout.write_all(s.as_bytes()).await?;
    stdout.flush().await
}
