use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use reqwest::StatusCode;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const HEALTH_PROBE_TIMEOUT: Duration = Duration::from_millis(300);
const DAEMON_WAIT_TIMEOUT: Duration = Duration::from_secs(5);
const DAEMON_POLL_INTERVAL: Duration = Duration::from_millis(100);
const MCP_REQUEST_TIMEOUT: Duration = Duration::from_secs(300);

/// Bridges newline-delimited JSON-RPC 2.0 on `stdin`/`stdout` to a shared HTTP Engine Daemon.
///
/// If the daemon at `daemon_addr` is unreachable and `daemon_exe` is `Some`, spawns
/// `<daemon_exe> daemon --addr <daemon_addr>` detached with null stdio handles and polls
/// `/health` until ready. Never writes non-JSON-RPC bytes to `stdout`.
pub async fn serve_stdio_proxy(
    daemon_addr: SocketAddr,
    daemon_exe: Option<PathBuf>,
) -> anyhow::Result<()> {
    if daemon_addr.port() == 0 {
        anyhow::bail!("stdio proxy requires a non-zero daemon port, got {daemon_addr}");
    }

    let probe_client = reqwest::Client::builder()
        .timeout(HEALTH_PROBE_TIMEOUT)
        .build()?;
    let mcp_client = reqwest::Client::builder()
        .timeout(MCP_REQUEST_TIMEOUT)
        .build()?;

    ensure_daemon_running(&probe_client, daemon_addr, daemon_exe.as_deref()).await?;

    let mcp_url = format!("http://{daemon_addr}/mcp");
    let mut stdin_lines = BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    let mut session_id: Option<String> = None;

    while let Some(line) = stdin_lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let parsed: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                tracing::warn!(error = %err, "invalid JSON-RPC input on stdin");
                write_json_line(
                    &mut stdout,
                    &json_rpc_error(Value::Null, -32700, format!("Parse error: {err}")),
                )
                .await?;
                continue;
            }
        };

        let has_id = parsed.get("id").is_some();
        let req_id = parsed.get("id").cloned().unwrap_or(Value::Null);

        let mut req = mcp_client
            .post(&mcp_url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .body(trimmed.to_owned());
        if let Some(ref sid) = session_id {
            req = req.header("Mcp-Session-Id", sid);
        }

        let mut resp = match req.send().await {
            Ok(r) => r,
            Err(err) => {
                tracing::error!(error = %err, url = %mcp_url, "MCP proxy HTTP POST failed");
                if has_id {
                    write_json_line(
                        &mut stdout,
                        &json_rpc_error(req_id, -32603, format!("daemon request failed: {err}")),
                    )
                    .await?;
                }
                continue;
            }
        };

        if let Some(sid) = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.trim().is_empty())
        {
            session_id = Some(sid.to_owned());
        }

        let status = resp.status();
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();

        if status == StatusCode::ACCEPTED {
            let _ = resp.bytes().await;
            continue;
        }

        if !status.is_success() {
            let detail = resp.text().await.unwrap_or_default();
            tracing::warn!(status = %status, detail = %detail, "daemon returned HTTP error");
            if has_id {
                write_json_line(
                    &mut stdout,
                    &json_rpc_error(
                        req_id,
                        -32603,
                        format!("daemon HTTP {}: {}", status.as_u16(), detail.trim()),
                    ),
                )
                .await?;
            }
            continue;
        }

        if content_type.contains("text/event-stream") {
            let mut parser = SseJsonParser::default();
            while let Some(chunk) = resp.chunk().await? {
                for val in parser.push_bytes(&chunk) {
                    write_json_line(&mut stdout, &val).await?;
                }
            }
            if let Some(val) = parser.finish() {
                write_json_line(&mut stdout, &val).await?;
            }
        } else {
            let body = resp.text().await?;
            let body_trimmed = body.trim();
            if body_trimmed.is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(body_trimmed) {
                Ok(val) => write_json_line(&mut stdout, &val).await?,
                Err(err) => {
                    tracing::warn!(error = %err, "daemon returned non-JSON response body");
                    if has_id {
                        write_json_line(
                            &mut stdout,
                            &json_rpc_error(
                                req_id,
                                -32603,
                                format!("invalid JSON response from daemon: {err}"),
                            ),
                        )
                        .await?;
                    }
                }
            }
        }
    }

    Ok(())
}

async fn ensure_daemon_running(
    probe_client: &reqwest::Client,
    daemon_addr: SocketAddr,
    daemon_exe: Option<&Path>,
) -> anyhow::Result<()> {
    let health_url = format!("http://{daemon_addr}/health");
    if probe_health(probe_client, &health_url).await {
        return Ok(());
    }

    let exe = daemon_exe.ok_or_else(|| {
        anyhow::anyhow!(
            "CAD Engine Daemon at {health_url} is unreachable and auto-spawn is disabled"
        )
    })?;

    tracing::info!(addr = %daemon_addr, exe = %exe.display(), "spawning detached CAD Engine Daemon");
    let _child = build_daemon_command(exe, daemon_addr)
        .spawn()
        .map_err(|e| {
            anyhow::anyhow!(
                "failed to spawn CAD Engine Daemon '{}' at {daemon_addr}: {e}",
                exe.display()
            )
        })?;

    let deadline = Instant::now() + DAEMON_WAIT_TIMEOUT;
    while Instant::now() < deadline {
        if probe_health(probe_client, &health_url).await {
            return Ok(());
        }
        tokio::time::sleep(DAEMON_POLL_INTERVAL).await;
    }

    anyhow::bail!(
        "CAD Engine Daemon at {health_url} did not become healthy within {}s",
        DAEMON_WAIT_TIMEOUT.as_secs()
    )
}

fn build_daemon_command(exe: &Path, daemon_addr: SocketAddr) -> Command {
    let mut cmd = Command::new(exe);
    cmd.args(["daemon", "--addr", &daemon_addr.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

async fn probe_health(client: &reqwest::Client, health_url: &str) -> bool {
    match client.get(health_url).send().await {
        Ok(resp) => resp.status().is_success(),
        Err(_) => false,
    }
}

async fn write_json_line<W: AsyncWriteExt + Unpin>(
    stdout: &mut W,
    val: &Value,
) -> anyhow::Result<()> {
    let serialized = serde_json::to_string(val)?;
    stdout.write_all(serialized.as_bytes()).await?;
    stdout.write_all(b"\n").await?;
    stdout.flush().await?;
    Ok(())
}

fn json_rpc_error(id: Value, code: i64, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

#[derive(Default)]
struct SseJsonParser {
    line_buf: Vec<u8>,
    data_lines: Vec<String>,
}

impl SseJsonParser {
    fn push_bytes(&mut self, bytes: &[u8]) -> Vec<Value> {
        let mut out = Vec::new();
        for &b in bytes {
            if b == b'\n' {
                if let Some(val) = self.process_complete_line() {
                    out.push(val);
                }
            } else {
                self.line_buf.push(b);
            }
        }
        out
    }

    fn finish(&mut self) -> Option<Value> {
        if !self.line_buf.is_empty() {
            if let Some(val) = self.process_complete_line() {
                return Some(val);
            }
        }
        self.flush_event()
    }

    fn process_complete_line(&mut self) -> Option<Value> {
        if self.line_buf.last() == Some(&b'\r') {
            self.line_buf.pop();
        }
        let line = String::from_utf8_lossy(&self.line_buf).into_owned();
        self.line_buf.clear();

        if line.is_empty() {
            return self.flush_event();
        }
        if let Some(rest) = line.strip_prefix("data:") {
            let payload = rest.strip_prefix(' ').unwrap_or(rest);
            self.data_lines.push(payload.to_owned());
        }
        None
    }

    fn flush_event(&mut self) -> Option<Value> {
        if self.data_lines.is_empty() {
            return None;
        }
        let joined = self.data_lines.join("\n");
        self.data_lines.clear();
        let trimmed = joined.trim();
        if trimmed.is_empty() {
            return None;
        }
        match serde_json::from_str::<Value>(trimmed) {
            Ok(val) => Some(val),
            Err(err) => {
                tracing::warn!(error = %err, "ignoring non-JSON SSE data payload from daemon");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn sse_parser_handles_multiline_and_chunked_utf8() {
        let mut parser = SseJsonParser::default();
        let sse = concat!(
            "event: message\r\n",
            "data: {\"jsonrpc\":\"2.0\",\r\n",
            "data: \"id\":1,\"result\":{\"ok\":true}}\r\n",
            "\r\n",
            ": heartbeat\n\n",
            "data: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"msg\":\"héllo\"}}\n\n"
        )
        .as_bytes();

        let mut parsed = Vec::new();
        for chunk in sse.chunks(5) {
            parsed.extend(parser.push_bytes(chunk));
        }
        if let Some(last) = parser.finish() {
            parsed.push(last);
        }

        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0]["id"], 1);
        assert_eq!(parsed[0]["result"]["ok"], true);
        assert_eq!(parsed[1]["id"], 2);
        assert_eq!(parsed[1]["result"]["msg"], "héllo");
    }

    #[tokio::test]
    async fn proxy_rejects_zero_port_and_unreachable_without_exe() {
        let err_zero = serve_stdio_proxy("127.0.0.1:0".parse().unwrap(), None)
            .await
            .unwrap_err();
        assert!(err_zero.to_string().contains("non-zero"));

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let dead_addr = listener.local_addr().unwrap();
        drop(listener);

        let err_unreachable = serve_stdio_proxy(dead_addr, None).await.unwrap_err();
        assert!(err_unreachable.to_string().contains("unreachable"));
    }

    #[test]
    fn daemon_command_detaches_stdio_and_passes_addr() {
        let addr: SocketAddr = "127.0.0.1:8765".parse().unwrap();
        let cmd = build_daemon_command(Path::new("cad-cli.exe"), addr);
        let args: Vec<&std::ffi::OsStr> = cmd.get_args().collect();
        assert_eq!(args, ["daemon", "--addr", "127.0.0.1:8765"]);
    }
}
