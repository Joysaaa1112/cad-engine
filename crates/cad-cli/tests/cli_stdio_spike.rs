use std::io::{BufRead, BufReader, Write};
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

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

#[test]
fn test_stdio_mcp_framing_has_zero_stdout_noise_and_exports_step() {
    let step_path = std::env::temp_dir().join(format!(
        "cad_engine_stdio_spike_{}.step",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&step_path);

    let mut child = Command::new(env!("CARGO_BIN_EXE_cad-cli"))
        .args(["serve", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn cad-cli serve --stdio");

    let mut stdin = child.stdin.take().expect("child stdin");
    let stdout = child.stdout.take().expect("child stdout");
    let stderr = child.stderr.take().expect("child stderr");

    let stderr_thread = std::thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut captured = String::new();
        let _ = std::io::Read::read_to_string(&mut reader, &mut captured);
        captured
    });

    let mut stdout_reader = BufReader::new(stdout);
    let mut stdout_lines = Vec::new();

    send_line(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": {
                    "name": "cli-stdio-spike-test",
                    "version": "0.1.0"
                }
            }
        }),
    );
    let init_resp = read_response_for_id(&mut stdout_reader, 1, &mut stdout_lines);
    assert!(
        init_resp["result"]["capabilities"]["tools"].is_object(),
        "expected tools capability in initialize response: {init_resp}"
    );

    send_line(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
    );

    send_line(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        }),
    );
    let list_resp = read_response_for_id(&mut stdout_reader, 2, &mut stdout_lines);
    let tool_names: Vec<&str> = list_resp["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(tool_names.contains(&"spike_create_filleted_box"));
    assert!(tool_names.contains(&"spike_export_step"));
    assert!(tool_names.contains(&"spike_doc_list"));

    send_line(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "spike_create_filleted_box",
                "arguments": {
                    "dx": 10.0,
                    "dy": 10.0,
                    "dz": 10.0,
                    "fillet_radius": 999.0
                }
            }
        }),
    );
    let err_resp = read_response_for_id(&mut stdout_reader, 3, &mut stdout_lines);
    assert_eq!(
        err_resp["result"]["isError"],
        json!(true),
        "expected isError=true for invalid fillet radius: {err_resp}"
    );
    let err_text = err_resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("expected error text content in tool result: {err_resp}"));
    let err_payload: Value = serde_json::from_str(err_text)
        .unwrap_or_else(|e| panic!("expected structured KernelError JSON ({e}): {err_text}"));
    assert!(
        err_payload["code"].is_string(),
        "expected KernelError code in {err_payload}"
    );
    assert!(
        !err_payload["message"]
            .as_str()
            .unwrap_or_default()
            .is_empty(),
        "expected non-empty KernelError message in {err_payload}"
    );

    let t_create = Instant::now();
    send_line(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "spike_create_filleted_box",
                "arguments": {
                    "dx": 30.0,
                    "dy": 20.0,
                    "dz": 10.0,
                    "fillet_radius": 2.0
                }
            }
        }),
    );
    let create_resp = read_response_for_id(&mut stdout_reader, 4, &mut stdout_lines);
    let create_elapsed = t_create.elapsed();
    assert!(
        create_elapsed < Duration::from_millis(2000),
        "spike_create_filleted_box took {create_elapsed:?}"
    );
    assert_ne!(create_resp["result"]["isError"], json!(true));
    let create_payload = extract_tool_payload(&create_resp);
    let doc_id = create_payload["doc_id"]
        .as_str()
        .expect("doc_id string")
        .to_owned();
    assert_eq!(create_payload["face_count"], 26);

    let t_export = Instant::now();
    send_line(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "spike_export_step",
                "arguments": {
                    "doc_id": doc_id,
                    "path": step_path.to_string_lossy()
                }
            }
        }),
    );
    let export_resp = read_response_for_id(&mut stdout_reader, 5, &mut stdout_lines);
    let export_elapsed = t_export.elapsed();
    assert!(
        export_elapsed < Duration::from_millis(2000),
        "spike_export_step took {export_elapsed:?}"
    );
    assert_ne!(export_resp["result"]["isError"], json!(true));
    let export_payload = extract_tool_payload(&export_resp);
    assert!(
        export_payload["bytes"].as_u64().unwrap_or(0) > 0,
        "exported STEP bytes must be > 0: {export_payload}"
    );

    drop(stdin);

    let mut tail = String::new();
    loop {
        tail.clear();
        let n = stdout_reader
            .read_line(&mut tail)
            .expect("drain remaining stdout");
        if n == 0 {
            break;
        }
        let trimmed = tail.trim();
        if !trimmed.is_empty() {
            stdout_lines.push(trimmed.to_owned());
            let _: Value = serde_json::from_str(trimmed)
                .unwrap_or_else(|e| panic!("non-JSON trailing noise on stdout ({e}): {trimmed:?}"));
        }
    }

    assert!(
        stdout_lines.len() >= 5,
        "expected at least 5 JSON-RPC responses on stdout, got {}",
        stdout_lines.len()
    );

    let status = child.wait().expect("wait for cad-cli exit");
    let captured_stderr = stderr_thread.join().expect("stderr thread");
    assert!(
        status.success(),
        "cad-cli serve --stdio exited with {status}; stderr:\n{captured_stderr}"
    );
    assert!(
        captured_stderr.contains("starting cad-mcp server on stdio"),
        "expected tracing info logs on stderr, got: {captured_stderr:?}"
    );

    assert!(step_path.exists(), "STEP file was not created");
    let step_text = std::fs::read_to_string(&step_path).expect("read exported STEP file");
    assert!(
        step_text.contains("ISO-10303-21"),
        "exported file missing ISO-10303-21 header"
    );
    let _ = std::fs::remove_file(&step_path);
}

#[test]
fn test_cli_spike_box_exports_valid_step() {
    let step_path =
        std::env::temp_dir().join(format!("cad_engine_cli_box_{}.step", std::process::id()));
    let _ = std::fs::remove_file(&step_path);

    let output = Command::new(env!("CARGO_BIN_EXE_cad-cli"))
        .args([
            "spike-box",
            "--dx",
            "30",
            "--dy",
            "20",
            "--dz",
            "10",
            "--fillet",
            "2",
            "--out",
        ])
        .arg(&step_path)
        .output()
        .expect("run cad-cli spike-box");

    assert!(
        output.status.success(),
        "spike-box failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("faces: 26"), "unexpected stdout: {stdout}");
    assert!(step_path.exists(), "STEP output missing");
    let step_text = std::fs::read_to_string(&step_path).unwrap();
    assert!(step_text.contains("ISO-10303-21"));
    let _ = std::fs::remove_file(&step_path);
}
