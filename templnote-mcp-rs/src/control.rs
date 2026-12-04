use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::time::timeout;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
// Mutations commit server-side before replying. A short client timeout can
// report failure for work that actually succeeded, so give them more room.
const MUTATION_TIMEOUT: Duration = Duration::from_secs(120);
const EVENT_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

fn reply_timeout(method: &str) -> Duration {
    match method {
        "apply" | "import_markdown" | "patch_markdown" | "create" | "cancel" | "stream_start"
        | "stream_delta" | "stream_end" => MUTATION_TIMEOUT,
        _ => REPLY_TIMEOUT,
    }
}

#[derive(Debug, Clone)]
pub struct EndpointInfo {
    pub host: String,
    pub port: u16,
    pub token: String,
}

/// Resolve the control descriptor written by the desktop app.
///
/// The app names it `ai-control.json` (`Templnote.Core/ControlServer.cs`), not
/// `control.json`. `TEMPLNOTE_CONTROL_FILE` wins, then `TEMPLNOTE_CONFIG_DIR`.
pub fn default_endpoint_path() -> PathBuf {
    if let Some(path) = std::env::var_os("TEMPLNOTE_CONTROL_FILE")
        && !path.is_empty()
    {
        return PathBuf::from(path);
    }

    crate::vault_db::default_config_dir().join("ai-control.json")
}

pub fn read_endpoint() -> Result<EndpointInfo, String> {
    let path = default_endpoint_path();
    let raw = std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "Templnote is not running (cannot read {}): {e}",
            path.display()
        )
    })?;
    let v: Value =
        serde_json::from_str(&raw).map_err(|e| format!("Invalid {}: {e}", path.display()))?;
    let host = v["host"].as_str().unwrap_or("127.0.0.1").to_string();
    if !is_loopback_host(&host) {
        return Err(format!("Refusing non-loopback control host '{host}' in {}", path.display()));
    }
    let port = v["port"]
        .as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p != 0)
        .ok_or_else(|| format!("Missing or invalid port in {}", path.display()))?;
    let token = v["token"].as_str().unwrap_or("").to_string();
    if token.is_empty() {
        return Err(format!("Missing token in {}", path.display()));
    }
    Ok(EndpointInfo { host, port, token })
}

fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim();
    if trimmed.eq_ignore_ascii_case("localhost") {
        return true;
    }
    trimmed
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
}

pub async fn call_control(
    method: &str,
    params: Value,
    wait_for_event: bool,
) -> Result<Value, String> {
    let ep = read_endpoint()?;
    call_control_endpoint(&ep, method, params, wait_for_event).await
}

async fn call_control_endpoint(
    ep: &EndpointInfo,
    method: &str,
    params: Value,
    wait_for_event: bool,
) -> Result<Value, String> {
    let addr = format!("{}:{}", ep.host, ep.port);
    let stream = timeout(CONNECT_TIMEOUT, TcpStream::connect(&addr))
        .await
        .map_err(|_| format!("Timed out connecting to Templnote at {addr}"))?
        .map_err(|e| format!("Failed to connect to Templnote at {addr}: {e}"))?;
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader);

    let req = json!({
        "id": 1,
        "token": ep.token.clone(),
        "method": method,
        "params": params
    });
    let mut payload = serde_json::to_string(&req).map_err(|e| e.to_string())?;
    payload.push('\n');
    let response_timeout = reply_timeout(method);
    timeout(response_timeout, async {
        writer.write_all(payload.as_bytes()).await?;
        writer.flush().await
    })
    .await
    .map_err(|_| format!("Timed out sending the {method} request to Templnote"))?
    .map_err(|e| format!("Failed to send the {method} request to Templnote: {e}"))?;

    if wait_for_event {
        // The server queues the acknowledgement before it starts broadcasting,
        // so the first message is always the subscription reply.
        let ack = read_message(&mut lines, REPLY_TIMEOUT, "subscribe acknowledgement").await?;
        if ack.get("ok") == Some(&Value::Bool(false)) {
            return Err(control_error(&ack));
        }

        loop {
            let message = read_message(&mut lines, EVENT_TIMEOUT, "patch event").await?;
            if message.get("event").is_some() {
                return Ok(message);
            }
            if message.get("ok") == Some(&Value::Bool(false)) {
                return Err(control_error(&message));
            }
        }
    }

    loop {
        let message = read_message(&mut lines, response_timeout, "reply").await?;
        if let Some(ok) = message.get("ok") {
            if ok == &Value::Bool(true) {
                return Ok(message.get("result").cloned().unwrap_or(Value::Null));
            }
            return Err(control_error(&message));
        }
    }
}

fn control_error(message: &Value) -> String {
    message
        .get("error")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| "Templnote control error".to_string())
}

async fn read_message<R>(reader: &mut R, wait: Duration, label: &str) -> Result<Value, String>
where
    R: AsyncBufRead + Unpin,
{
    loop {
        let line = timeout(wait, async {
            let mut bytes = Vec::with_capacity(1024);
            loop {
                let (consumed, found_newline, eof) = {
                    let available = reader.fill_buf().await?;
                    if available.is_empty() {
                        (0, false, true)
                    } else if let Some(nl) = available.iter().position(|b| *b == b'\n') {
                        let take = nl + 1;
                        if bytes.len() + nl > MAX_RESPONSE_BYTES {
                            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "response too large"));
                        }
                        bytes.extend_from_slice(&available[..nl]);
                        (take, true, false)
                    } else {
                        let take = available.len();
                        if bytes.len() + take > MAX_RESPONSE_BYTES {
                            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "response too large"));
                        }
                        bytes.extend_from_slice(available);
                        (take, false, false)
                    }
                };
                reader.consume(consumed);
                if eof {
                    if bytes.is_empty() { return Ok(None); }
                    break;
                }
                if found_newline { break; }
            }
            if bytes.last() == Some(&b'\r') { bytes.pop(); }
            String::from_utf8(bytes)
                .map(Some)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
        }).await.map_err(|_| {
            format!(
                "Timed out waiting for a Templnote {label} after {} seconds",
                wait.as_secs()
            )
        })?;
        let line = line
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::InvalidData && e.to_string().contains("too large") {
                    format!("A Templnote {label} exceeded the {MAX_RESPONSE_BYTES} byte limit.")
                } else {
                    format!("Failed to read a Templnote {label}: {e}")
                }
            })?
            .ok_or_else(|| format!("Templnote closed the connection while waiting for {label}."))?;
        if line.is_empty() {
            continue;
        }
        return serde_json::from_str(&line)
            .map_err(|e| format!("Invalid JSON in a Templnote {label}: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::{EndpointInfo, call_control_endpoint, default_endpoint_path, reply_timeout};
    use serde_json::{Value, json};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    #[test]
    fn descriptor_is_named_ai_control_json() {
        // Only assert the filename; the directory is environment-dependent.
        assert_eq!(
            default_endpoint_path().file_name().and_then(|n| n.to_str()),
            Some("ai-control.json")
        );
    }

    #[test]
    fn mutations_use_a_longer_reply_timeout() {
        assert!(reply_timeout("apply") > reply_timeout("context"));
        assert!(reply_timeout("import_markdown") > reply_timeout("subscribe"));
    }

    async fn start_server(responses: Vec<&'static str>) -> (u16, tokio::task::JoinHandle<Value>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = stream.into_split();
            let mut lines = BufReader::new(reader);
            let mut line = String::new();
            lines.read_line(&mut line).await.unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            for response in responses {
                writer.write_all(response.as_bytes()).await.unwrap();
                writer.write_all(b"\n").await.unwrap();
                writer.flush().await.unwrap();
            }
            request
        });
        (port, handle)
    }

    #[tokio::test]
    async fn round_trips_a_control_reply() {
        let (port, server) =
            start_server(vec![r#"{"id":1,"ok":true,"result":{"path":"x"}}"#]).await;
        let ep = EndpointInfo {
            host: "127.0.0.1".to_string(),
            port,
            token: "secret".to_string(),
        };

        let out = call_control_endpoint(&ep, "context", json!({}), false)
            .await
            .unwrap();
        assert_eq!(out["path"], "x");

        let request = server.await.unwrap();
        assert_eq!(request["method"], "context");
        assert_eq!(request["token"], "secret");
    }

    #[tokio::test]
    async fn subscribe_reads_ack_then_returns_event() {
        let (port, server) = start_server(vec![
            r#"{"id":1,"ok":true,"result":{"subscribed":true}}"#,
            r#"{"event":"patch","patch":{"revision":7}}"#,
        ])
        .await;
        let ep = EndpointInfo {
            host: "127.0.0.1".to_string(),
            port,
            token: "secret".to_string(),
        };

        let event = call_control_endpoint(&ep, "subscribe", json!({}), true)
            .await
            .unwrap();
        assert_eq!(event["event"], "patch");
        assert_eq!(event["patch"]["revision"], 7);

        let request = server.await.unwrap();
        assert_eq!(request["method"], "subscribe");
    }

    #[tokio::test]
    async fn control_error_is_surfaced() {
        let (port, server) =
            start_server(vec![r#"{"id":1,"ok":false,"error":"no document is open"}"#]).await;
        let ep = EndpointInfo {
            host: "127.0.0.1".to_string(),
            port,
            token: "secret".to_string(),
        };

        let err = call_control_endpoint(&ep, "apply", json!({}), false)
            .await
            .unwrap_err();
        assert!(err.contains("no document is open"));
        let _ = server.await.unwrap();
    }
}
