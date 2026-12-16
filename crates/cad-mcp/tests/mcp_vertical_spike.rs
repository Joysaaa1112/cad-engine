use std::time::Duration;

use cad_kernel_occt::OcctShape;
use cad_mcp::{serve_http, SpikeDocRegistry};
use serde_json::{json, Value};

struct HttpMcpClient {
    client: reqwest::Client,
    url: String,
    session_id: Option<String>,
    next_id: u64,
}

impl HttpMcpClient {
    async fn connect(url: String) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .expect("reqwest client should build");

        let mut this = Self {
            client,
            url,
            session_id: None,
            next_id: 1,
        };
        this.initialize().await;
        this
    }

    async fn initialize(&mut self) {
        let id = self.alloc_id();
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": {
                    "name": "cad-mcp-vertical-spike-test",
                    "version": "0.1.0"
                }
            }
        });

        let resp = self
            .client
            .post(&self.url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .json(&req)
            .send()
            .await
            .expect("initialize POST should succeed");

        assert_eq!(resp.status(), 200, "initialize returned unexpected status");
        self.session_id = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned);

        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let body = resp.text().await.expect("initialize body should read");
        let parsed = parse_mcp_http_response(&content_type, &body, id);
        assert!(
            parsed.get("result").is_some(),
            "initialize missing result: {parsed}"
        );

        let mut notify = self
            .client
            .post(&self.url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .json(&json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized"
            }));
        if let Some(ref sid) = self.session_id {
            notify = notify.header("Mcp-Session-Id", sid);
        }
        let notify_resp = notify
            .send()
            .await
            .expect("notifications/initialized POST should succeed");
        assert!(
            notify_resp.status().is_success(),
            "notifications/initialized status was {}",
            notify_resp.status()
        );
    }

    async fn call_tool(&mut self, name: &str, arguments: Value) -> Value {
        let id = self.alloc_id();
        let body = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": name,
                "arguments": arguments
            }
        });

        let mut req = self
            .client
            .post(&self.url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .json(&body);
        if let Some(ref sid) = self.session_id {
            req = req.header("Mcp-Session-Id", sid);
        }

        let resp = req.send().await.expect("tools/call POST should succeed");
        assert_eq!(resp.status(), 200, "tools/call {name} returned non-200");
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let text = resp.text().await.expect("tools/call body should read");
        parse_mcp_http_response(&content_type, &text, id)
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

fn parse_mcp_http_response(content_type: &str, body: &str, expected_id: u64) -> Value {
    if content_type.contains("application/json") {
        let msg: Value = serde_json::from_str(body)
            .unwrap_or_else(|e| panic!("invalid JSON body ({e}): {body}"));
        assert_eq!(msg["id"], expected_id);
        return msg;
    }

    let mut matched = None;
    for line in body.lines() {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() {
            continue;
        }
        let msg: Value = serde_json::from_str(data)
            .unwrap_or_else(|e| panic!("invalid SSE data JSON ({e}): {data}"));
        if msg.get("id").and_then(Value::as_u64) == Some(expected_id) {
            matched = Some(msg);
        }
    }

    matched
        .unwrap_or_else(|| panic!("no JSON-RPC response for id {expected_id} in SSE body: {body}"))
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

#[tokio::test]
async fn test_streamable_http_mcp_two_parallel_docs_isolated() {
    let (addr, shutdown_tx) = serve_http("127.0.0.1:0".parse().unwrap(), SpikeDocRegistry::new())
        .await
        .expect("serve_http should bind");

    let url = format!("http://{addr}/mcp");

    let task_a = tokio::spawn({
        let url = url.clone();
        async move {
            let mut client = HttpMcpClient::connect(url).await;
            let resp = client
                .call_tool(
                    "spike_create_filleted_box",
                    json!({
                        "dx": 10.0,
                        "dy": 10.0,
                        "dz": 10.0,
                        "fillet_radius": 1.0
                    }),
                )
                .await;
            assert_ne!(
                resp["result"]["isError"],
                json!(true),
                "doc A failed: {resp}"
            );
            extract_tool_payload(&resp)
        }
    });

    let task_b = tokio::spawn({
        let url = url.clone();
        async move {
            let mut client = HttpMcpClient::connect(url).await;
            let resp = client
                .call_tool(
                    "spike_create_filleted_box",
                    json!({
                        "dx": 30.0,
                        "dy": 20.0,
                        "dz": 10.0,
                        "fillet_radius": 2.0
                    }),
                )
                .await;
            assert_ne!(
                resp["result"]["isError"],
                json!(true),
                "doc B failed: {resp}"
            );
            extract_tool_payload(&resp)
        }
    });

    let (payload_a, payload_b) = tokio::join!(task_a, task_b);
    let payload_a = payload_a.expect("task A should not panic");
    let payload_b = payload_b.expect("task B should not panic");

    let doc_id_a = payload_a["doc_id"].as_str().expect("doc_id A").to_owned();
    let doc_id_b = payload_b["doc_id"].as_str().expect("doc_id B").to_owned();
    assert_ne!(
        doc_id_a, doc_id_b,
        "parallel docs must have distinct doc_ids"
    );

    let vol_a = payload_a["volume_mm3"].as_f64().expect("volume A");
    let vol_b = payload_b["volume_mm3"].as_f64().expect("volume B");

    let (expected_a, expected_b) = tokio::task::spawn_blocking(|| {
        let (shape_a, _) = OcctShape::make_box(10.0, 10.0, 10.0)
            .unwrap()
            .fillet_all_edges(1.0)
            .unwrap();
        let (shape_b, _) = OcctShape::make_box(30.0, 20.0, 10.0)
            .unwrap()
            .fillet_all_edges(2.0)
            .unwrap();
        (shape_a.volume().unwrap(), shape_b.volume().unwrap())
    })
    .await
    .unwrap();

    assert!(
        vol_a > 950.0 && vol_a < 1000.0 && (vol_a - expected_a).abs() < 1e-3,
        "doc A volume mismatch: got {vol_a}, expected {expected_a}"
    );
    assert!(
        vol_b > 5700.0 && vol_b < 6000.0 && (vol_b - expected_b).abs() < 1e-3,
        "doc B volume mismatch: got {vol_b}, expected {expected_b}"
    );

    let mut list_client = HttpMcpClient::connect(url.clone()).await;
    let list_resp = list_client.call_tool("spike_doc_list", json!({})).await;
    assert_ne!(
        list_resp["result"]["isError"],
        json!(true),
        "spike_doc_list failed: {list_resp}"
    );
    let list_payload = extract_tool_payload(&list_resp);
    let doc_ids: Vec<String> = list_payload["doc_ids"]
        .as_array()
        .expect("doc_ids array")
        .iter()
        .filter_map(Value::as_str)
        .map(ToOwned::to_owned)
        .collect();
    assert!(
        doc_ids.contains(&doc_id_a) && doc_ids.contains(&doc_id_b),
        "spike_doc_list missing docs: {doc_ids:?}"
    );

    let step_a = std::env::temp_dir().join(format!("cad_mcp_doc_a_{}.step", std::process::id()));
    let step_b = std::env::temp_dir().join(format!("cad_mcp_doc_b_{}.step", std::process::id()));
    let _ = std::fs::remove_file(&step_a);
    let _ = std::fs::remove_file(&step_b);

    let export_a = tokio::spawn({
        let url = url.clone();
        let doc_id_a = doc_id_a.clone();
        let path_a = step_a.to_string_lossy().into_owned();
        async move {
            let mut client = HttpMcpClient::connect(url).await;
            client
                .call_tool(
                    "spike_export_step",
                    json!({ "doc_id": doc_id_a, "path": path_a }),
                )
                .await
        }
    });
    let export_b = tokio::spawn({
        let url = url.clone();
        let doc_id_b = doc_id_b.clone();
        let path_b = step_b.to_string_lossy().into_owned();
        async move {
            let mut client = HttpMcpClient::connect(url).await;
            client
                .call_tool(
                    "spike_export_step",
                    json!({ "doc_id": doc_id_b, "path": path_b }),
                )
                .await
        }
    });

    let (exp_resp_a, exp_resp_b) = tokio::join!(export_a, export_b);
    let exp_resp_a = exp_resp_a.expect("export A task");
    let exp_resp_b = exp_resp_b.expect("export B task");
    assert_ne!(exp_resp_a["result"]["isError"], json!(true));
    assert_ne!(exp_resp_b["result"]["isError"], json!(true));

    let (reimported_vol_a, reimported_vol_b) = tokio::task::spawn_blocking({
        let step_a = step_a.clone();
        let step_b = step_b.clone();
        move || {
            let text_a = std::fs::read_to_string(&step_a).unwrap();
            let text_b = std::fs::read_to_string(&step_b).unwrap();
            assert!(text_a.contains("ISO-10303-21"));
            assert!(text_b.contains("ISO-10303-21"));
            let sa = OcctShape::import_step(&step_a).unwrap();
            let sb = OcctShape::import_step(&step_b).unwrap();
            (sa.volume().unwrap(), sb.volume().unwrap())
        }
    })
    .await
    .unwrap();

    assert!((reimported_vol_a - expected_a).abs() < 1e-2);
    assert!((reimported_vol_b - expected_b).abs() < 1e-2);

    let _ = std::fs::remove_file(&step_a);
    let _ = std::fs::remove_file(&step_b);
    let _ = shutdown_tx.send(());
}

#[tokio::test]
async fn test_mcp_invalid_fillet_returns_error_and_server_stays_healthy() {
    let (addr, shutdown_tx) = serve_http("127.0.0.1:0".parse().unwrap(), SpikeDocRegistry::new())
        .await
        .expect("serve_http should bind");

    let url = format!("http://{addr}/mcp");
    let mut client = HttpMcpClient::connect(url).await;

    let bad_resp = client
        .call_tool(
            "spike_create_filleted_box",
            json!({
                "dx": 10.0,
                "dy": 10.0,
                "dz": 10.0,
                "fillet_radius": 999.0
            }),
        )
        .await;

    assert_eq!(
        bad_resp["result"]["isError"],
        json!(true),
        "expected isError: true for fillet_radius=999.0, got: {bad_resp}"
    );
    let err_payload = extract_tool_payload(&bad_resp);
    assert!(
        err_payload["code"].as_str().is_some()
            && !err_payload["message"].as_str().unwrap_or("").is_empty(),
        "expected structured KernelError payload, got: {err_payload}"
    );

    let empty_list = client.call_tool("spike_doc_list", json!({})).await;
    assert_eq!(
        extract_tool_payload(&empty_list)["doc_ids"],
        json!([]),
        "failed tool call must not register a document"
    );

    let ok_resp = client
        .call_tool(
            "spike_create_filleted_box",
            json!({
                "dx": 10.0,
                "dy": 10.0,
                "dz": 10.0,
                "fillet_radius": 1.0
            }),
        )
        .await;
    assert_ne!(
        ok_resp["result"]["isError"],
        json!(true),
        "server should stay healthy after FFI failure: {ok_resp}"
    );
    let payload = extract_tool_payload(&ok_resp);
    assert_eq!(payload["face_count"], 26);
    let vol = payload["volume_mm3"].as_f64().expect("volume_mm3");
    assert!(vol > 950.0 && vol < 1000.0, "unexpected volume: {vol}");

    let _ = shutdown_tx.send(());
}
