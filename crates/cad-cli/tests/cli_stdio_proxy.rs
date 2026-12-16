use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "cad_cli_m1_test_{prefix}_{}_{}",
            std::process::id(),
            seq
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn free_loopback_addr() -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().expect("local_addr")
}

fn send_line(stdin: &mut ChildStdin, msg: &Value) {
    let line = serde_json::to_string(msg).expect("serialize JSON-RPC message");
    writeln!(stdin, "{line}").expect("write line to child stdin");
    stdin.flush().expect("flush child stdin");
}

fn read_response_for_id(
    stdout: &mut BufReader<ChildStdout>,
    expected_id: u64,
    all_stdout_lines: &mut Vec<String>,
) -> Value {
    let mut buf = String::new();
    loop {
        buf.clear();
        let n = stdout
            .read_line(&mut buf)
            .expect("read line from child stdout");
        assert!(
            n > 0,
            "unexpected EOF waiting for JSON-RPC id {expected_id}"
        );
        let trimmed = buf.trim();
        if trimmed.is_empty() {
            continue;
        }
        all_stdout_lines.push(trimmed.to_owned());
        let parsed: Value = serde_json::from_str(trimmed)
            .unwrap_or_else(|e| panic!("non-JSON noise detected on stdout ({e}): {trimmed:?}"));
        if parsed.get("id").and_then(Value::as_u64) == Some(expected_id) {
            return parsed;
        }
    }
}

fn extract_tool_payload(rpc_response: &Value) -> Value {
    let result = rpc_response
        .get("result")
        .unwrap_or_else(|| panic!("expected JSON-RPC result, got: {rpc_response}"));
    if let Some(structured) = result.get("structuredContent") {
        return structured.clone();
    }
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("expected text content in tool result: {rpc_response}"));
    serde_json::from_str(text).unwrap_or_else(|e| panic!("tool text was not JSON ({e}): {text}"))
}

struct StdioSession {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    stderr_thread: Option<std::thread::JoinHandle<String>>,
    stdout_lines: Vec<String>,
    next_id: u64,
}

impl StdioSession {
    fn spawn(args: &[&str], client_name: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_cad-cli"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn cad-cli serve --stdio");

        let stdin = child.stdin.take().expect("child stdin");
        let stdout = BufReader::new(child.stdout.take().expect("child stdout"));
        let stderr = child.stderr.take().expect("child stderr");
        let stderr_thread = std::thread::spawn(move || {
            let mut reader = BufReader::new(stderr);
            let mut captured = String::new();
            let _ = std::io::Read::read_to_string(&mut reader, &mut captured);
            captured
        });

        let mut sess = Self {
            child,
            stdin: Some(stdin),
            stdout,
            stderr_thread: Some(stderr_thread),
            stdout_lines: Vec::new(),
            next_id: 1,
        };
        sess.initialize(client_name);
        sess
    }

    fn initialize(&mut self, client_name: &str) {
        let id = self.alloc_id();
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": client_name, "version": "0.1.0" }
            }
        }));
        let init_resp = read_response_for_id(&mut self.stdout, id, &mut self.stdout_lines);
        assert!(
            init_resp["result"]["capabilities"]["tools"].is_object(),
            "expected tools capability in initialize response: {init_resp}"
        );
        self.send(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }));
    }

    fn call_tool_ok(&mut self, name: &str, arguments: Value) -> Value {
        let id = self.alloc_id();
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": name,
                "arguments": arguments
            }
        }));
        let resp = read_response_for_id(&mut self.stdout, id, &mut self.stdout_lines);
        assert_ne!(
            resp["result"]["isError"],
            json!(true),
            "tool {name} returned error: {resp}"
        );
        extract_tool_payload(&resp)
    }

    fn list_tools(&mut self) -> Vec<String> {
        let id = self.alloc_id();
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/list",
            "params": {}
        }));
        let resp = read_response_for_id(&mut self.stdout, id, &mut self.stdout_lines);
        resp["result"]["tools"]
            .as_array()
            .expect("tools array")
            .iter()
            .filter_map(|t| t["name"].as_str().map(ToOwned::to_owned))
            .collect()
    }

    fn finish(mut self) -> (Vec<String>, String) {
        drop(self.stdin.take());
        let mut tail = String::new();
        loop {
            tail.clear();
            let n = self
                .stdout
                .read_line(&mut tail)
                .expect("drain remaining stdout");
            if n == 0 {
                break;
            }
            let trimmed = tail.trim();
            if !trimmed.is_empty() {
                self.stdout_lines.push(trimmed.to_owned());
                let _: Value = serde_json::from_str(trimmed).unwrap_or_else(|e| {
                    panic!("non-JSON trailing noise on stdout ({e}): {trimmed:?}")
                });
            }
        }
        let status = self.child.wait().expect("wait for cad-cli exit");
        let stderr = self
            .stderr_thread
            .take()
            .unwrap()
            .join()
            .expect("stderr thread");
        assert!(
            status.success(),
            "cad-cli exited with {status}; stderr:\n{stderr}"
        );
        (self.stdout_lines, stderr)
    }

    fn send(&mut self, msg: &Value) {
        send_line(self.stdin.as_mut().expect("stdin open"), msg);
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

async fn wait_for_daemon_health(addr: std::net::SocketAddr) {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(250))
        .build()
        .unwrap();
    let url = format!("http://{addr}/health");
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(resp) = client.get(&url).send().await {
            if resp.status().is_success() {
                let body: Value = resp.json().await.unwrap_or(Value::Null);
                if body == json!({ "status": "ok" }) {
                    return;
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("daemon at {url} did not become healthy within 10s");
}

#[tokio::test]
async fn stdio_proxy_reuses_daemon_with_clean_stdout_and_isolated_mode() {
    let tmp = TempDirGuard::new("proxy");
    let addr = free_loopback_addr();
    let addr_str = addr.to_string();

    // 1. Launch shared Engine Daemon (`cad-cli daemon --addr <free_addr>`)
    let daemon = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_cad-cli"))
            .args(["daemon", "--addr", &addr_str])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn cad-cli daemon"),
    );
    wait_for_daemon_health(addr).await;

    // 2. Run two concurrent `cad-cli serve --stdio --addr <addr>` proxy subprocesses
    let scadproj_a = tmp.path().join("proxy_part_a.scadproj");
    let scadproj_b = tmp.path().join("proxy_part_b.scadproj");

    let run_proxy = |addr_s: String, name: &'static str, w: &'static str, save_path: PathBuf| {
        tokio::task::spawn_blocking(move || {
            let mut sess = StdioSession::spawn(&["serve", "--stdio", "--addr", &addr_s], name);
            let tools = sess.list_tools();
            assert_eq!(tools.len(), 21);

            let created = sess.call_tool_ok("doc_create", json!({ "name": name }));
            let doc_id = created["doc_id"].as_str().unwrap().to_owned();

            sess.call_tool_ok(
                "param_set",
                json!({
                    "params": {
                        "w": { "expression": w, "unit": "Millimeter" }
                    }
                }),
            );
            sess.call_tool_ok(
                "sketch_upsert",
                json!({
                    "feature_id": "sk1",
                    "support": { "Plane": "StandardXY" },
                    "macros": [{
                        "RectangleCenter": {
                            "cx": 0.0,
                            "cy": 0.0,
                            "width": { "Param": "w" },
                            "height": { "Literal": 10.0 },
                            "construction": false
                        }
                    }]
                }),
            );
            sess.call_tool_ok(
                "feature_add",
                json!({
                    "node": {
                        "id": "ex1",
                        "name": "Extrude",
                        "kind": {
                            "Extrude": {
                                "sketch_id": "sk1",
                                "depth": { "Value": 10.0 },
                                "operation": "Boss",
                                "symmetric": false,
                                "flip_direction": false
                            }
                        },
                        "suppressed": false
                    }
                }),
            );

            // Omit doc_id -> must route strictly to this proxy's session_doc_id
            let mass = sess.call_tool_ok("measure", json!({ "query": { "MassProperties": {} } }));
            let vol = mass["Mass"]["volume_mm3"].as_f64().unwrap();
            let listed = sess.call_tool_ok("doc_list", json!({}));
            sess.call_tool_ok("doc_save", json!({ "path": save_path.to_string_lossy() }));

            let (lines, _stderr) = sess.finish();
            assert!(lines.len() >= 8);
            (doc_id, vol, listed)
        })
    };

    let (res_a, res_b) = tokio::join!(
        run_proxy(addr_str.clone(), "PartA", "20", scadproj_a.clone()),
        run_proxy(addr_str.clone(), "PartB", "35", scadproj_b.clone()),
    );
    let (doc_id_a, vol_a, _listed_a) = res_a.expect("proxy A");
    let (doc_id_b, vol_b, _listed_b) = res_b.expect("proxy B");

    assert_ne!(doc_id_a, doc_id_b);
    assert!((vol_a - 2000.0).abs() < 1e-2, "proxy A vol={vol_a}");
    assert!((vol_b - 3500.0).abs() < 1e-2, "proxy B vol={vol_b}");

    // Verify a third proxy session queries the shared daemon and sees BOTH docs!
    let shared_listed = tokio::task::spawn_blocking(move || {
        let mut sess =
            StdioSession::spawn(&["serve", "--stdio", "--addr", &addr_str], "InspectorProxy");
        let listed = sess.call_tool_ok("doc_list", json!({}));
        let _ = sess.finish();
        listed
    })
    .await
    .unwrap();
    let shared_ids: Vec<&str> = shared_listed["docs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["doc_id"].as_str())
        .collect();
    assert!(shared_ids.contains(&doc_id_a.as_str()));
    assert!(shared_ids.contains(&doc_id_b.as_str()));
    assert!(shared_listed["session_doc_id"].is_null());

    // 3. Test malformed JSON on stdin against proxy mode -> emits valid JSON-RPC -32700 error
    let proxy_malformed_ok = tokio::task::spawn_blocking({
        let addr_s = addr.to_string();
        move || {
            let mut child = Command::new(env!("CARGO_BIN_EXE_cad-cli"))
                .args(["serve", "--stdio", "--addr", &addr_s])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn proxy for malformed json test");
            let mut stdin = child.stdin.take().unwrap();
            writeln!(stdin, "{{not valid json").unwrap();
            stdin.flush().unwrap();
            drop(stdin);

            let mut stdout_reader = BufReader::new(child.stdout.take().unwrap());
            let mut line = String::new();
            let n = stdout_reader.read_line(&mut line).unwrap();
            assert!(n > 0);
            let parsed: Value = serde_json::from_str(line.trim()).unwrap();
            assert_eq!(parsed["error"]["code"], -32700);
            let status = child.wait().unwrap();
            assert!(status.success());
        }
    })
    .await;
    proxy_malformed_ok.unwrap();

    drop(daemon);

    // 4. Test `--isolated` stdio mode (does not connect to daemon, keeps isolated registry)
    let isolated_listed = tokio::task::spawn_blocking(|| {
        let mut sess = StdioSession::spawn(&["serve", "--stdio", "--isolated"], "IsolatedClient");
        let created = sess.call_tool_ok("doc_create", json!({ "name": "IsolatedDoc" }));
        let listed = sess.call_tool_ok("doc_list", json!({}));
        let (_lines, stderr) = sess.finish();
        assert!(!stderr.trim().is_empty());
        (created, listed)
    })
    .await
    .unwrap();
    assert_eq!(isolated_listed.1["docs"].as_array().unwrap().len(), 1);
    assert_eq!(
        isolated_listed.1["session_doc_id"],
        isolated_listed.0["doc_id"]
    );

    // Verify `cad-cli serve --http` also serves `/health` and `/mcp`
    let http_addr = free_loopback_addr();
    let http_addr_str = http_addr.to_string();
    let http_srv = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_cad-cli"))
            .args(["serve", "--http", "--addr", &http_addr_str])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn cad-cli serve --http"),
    );
    wait_for_daemon_health(http_addr).await;
    drop(http_srv);

    // 4. Test CLI offline subcommands: `inspect`, `export`, and `render`
    let inspect_out = Command::new(env!("CARGO_BIN_EXE_cad-cli"))
        .arg("inspect")
        .arg(&scadproj_a)
        .output()
        .expect("run cad-cli inspect");
    assert!(
        inspect_out.status.success(),
        "inspect failed: {}",
        String::from_utf8_lossy(&inspect_out.stderr)
    );
    let inspect_json: Value =
        serde_json::from_slice(&inspect_out.stdout).expect("inspect stdout must be JSON");
    assert_eq!(inspect_json["doc_name"], "PartA");
    assert!(
        (inspect_json["mass_properties"]["volume_mm3"]
            .as_f64()
            .unwrap()
            - 2000.0)
            .abs()
            < 1e-2
    );

    let step_out = tmp.path().join("cli_export.step");
    let glb_out = tmp.path().join("cli_export.glb");
    let stl_out = tmp.path().join("cli_export.stl");
    let stl_ascii_out = tmp.path().join("cli_export_ascii.stl");

    for (fmt, out_path) in [
        ("step", &step_out),
        ("glb", &glb_out),
        ("stl", &stl_out),
        ("stl-ascii", &stl_ascii_out),
    ] {
        let exp = Command::new(env!("CARGO_BIN_EXE_cad-cli"))
            .arg("export")
            .arg(&scadproj_a)
            .args(["--format", fmt, "--out"])
            .arg(out_path)
            .output()
            .expect("run cad-cli export");
        assert!(
            exp.status.success(),
            "export {fmt} failed: {}",
            String::from_utf8_lossy(&exp.stderr)
        );
        assert!(out_path.is_file(), "missing export output for {fmt}");
    }
    assert!(std::fs::read_to_string(&step_out)
        .unwrap()
        .contains("ISO-10303-21"));
    assert_eq!(&std::fs::read(&glb_out).unwrap()[..4], b"glTF");

    let render_out = tmp.path().join("cli_render.png");
    let render_cmd = Command::new(env!("CARGO_BIN_EXE_cad-cli"))
        .arg("render")
        .arg(&scadproj_a)
        .args([
            "--preset",
            "iso",
            "--overlay-labels",
            "--width",
            "256",
            "--height",
            "192",
            "--out",
        ])
        .arg(&render_out)
        .output()
        .expect("run cad-cli render");
    assert!(
        render_cmd.status.success(),
        "render failed: {}",
        String::from_utf8_lossy(&render_cmd.stderr)
    );
    let png_bytes = std::fs::read(&render_out).expect("cli render PNG exists");
    assert_eq!(&png_bytes[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    let w = u32::from_be_bytes(png_bytes[16..20].try_into().unwrap());
    let h = u32::from_be_bytes(png_bytes[20..24].try_into().unwrap());
    assert_eq!((w, h), (256, 192));
}
