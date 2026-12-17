use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cad_doc::{DocRegistry, QueryResult};
use cad_mcp::serve_http;
use cad_mcp::ws_protocol::{decode_mesh_frame, DecodedMeshFrame, WsClientMessage, WsServerMessage};
use cad_render::HeadlessRenderer;
use cad_types::TopoKind;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type WsConn = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
enum WsItem {
    Json(WsServerMessage),
    Binary(Vec<u8>),
}

struct HttpMcpClient {
    client: reqwest::Client,
    url: String,
    session_id: Option<String>,
    next_id: u64,
}

impl HttpMcpClient {
    async fn connect(url: String) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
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
                    "name": "m2-viewport-e2e",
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
        assert!(
            self.session_id.is_some(),
            "Streamable HTTP initialize must assign Mcp-Session-Id"
        );
        let _ = resp.text().await.expect("initialize body should read");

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
        assert!(notify_resp.status().is_success());
    }

    async fn call_tool_ok(&mut self, name: &str, arguments: Value) -> Value {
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
        assert_eq!(resp.status(), 200, "tools/call returned non-200");
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let text = resp.text().await.expect("tools/call response body");
        let rpc = parse_mcp_http_response(&content_type, &text, id);
        assert_ne!(
            rpc["result"]["isError"],
            json!(true),
            "tool {name} returned error: {rpc}"
        );
        if let Some(structured) = rpc["result"].get("structuredContent") {
            return structured.clone();
        }
        let txt = rpc["result"]["content"][0]["text"]
            .as_str()
            .expect("tool text payload");
        serde_json::from_str(txt).expect("valid JSON tool payload")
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

    matched.expect("SSE response for expected id")
}

async fn ws_connect(addr: SocketAddr) -> WsConn {
    let url = format!("ws://{addr}/ws");
    let (stream, _resp) = connect_async(&url)
        .await
        .expect("WebSocket /ws handshake should succeed");
    stream
}

async fn ws_send(ws: &mut WsConn, msg: &WsClientMessage) {
    let text = serde_json::to_string(msg).expect("serialize WsClientMessage");
    ws.send(Message::text(text))
        .await
        .expect("send WS text message");
}

async fn ws_next_item(ws: &mut WsConn) -> WsItem {
    loop {
        let next = timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("timed out waiting for WS frame")
            .expect("WS stream closed unexpectedly")
            .expect("WS frame read error");
        match next {
            Message::Text(txt) => {
                let parsed: WsServerMessage = serde_json::from_str(txt.as_ref())
                    .unwrap_or_else(|e| panic!("invalid WsServerMessage JSON ({e}): {txt}"));
                return WsItem::Json(parsed);
            }
            Message::Binary(bin) => return WsItem::Binary(bin.to_vec()),
            Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => continue,
            Message::Close(frame) => panic!("unexpected WS close frame: {frame:?}"),
        }
    }
}

async fn ws_drain_quiet(ws: &mut WsConn, quiet_ms: u64) -> Vec<WsItem> {
    let mut items = Vec::new();
    while let Ok(Some(Ok(msg))) = timeout(Duration::from_millis(quiet_ms), ws.next()).await {
        match msg {
            Message::Text(txt) => {
                let parsed: WsServerMessage =
                    serde_json::from_str(txt.as_ref()).expect("valid WsServerMessage JSON");
                items.push(WsItem::Json(parsed));
            }
            Message::Binary(bin) => items.push(WsItem::Binary(bin.to_vec())),
            Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => continue,
            Message::Close(_) => break,
        }
    }
    items
}

struct SyncedBatch {
    doc_name: String,
    version: u64,
    rollback_cursor: Option<String>,
    params: BTreeMap<String, String>,
    feature_ids: Vec<String>,
    bodies: Vec<String>,
    mesh: DecodedMeshFrame,
    mesh_received_at: Instant,
}

struct MatchedDocState {
    doc_name: String,
    version: u64,
    rollback_cursor: Option<String>,
    params: BTreeMap<String, String>,
    feature_ids: Vec<String>,
    bodies: Vec<String>,
}

async fn wait_for_doc_sync(ws: &mut WsConn, target_doc_id: &str, min_version: u64) -> SyncedBatch {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut matched_state: Option<MatchedDocState> = None;
    let mut matched_mesh: Option<(DecodedMeshFrame, Instant)> = None;

    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for DocState+CMESH1+SelectionState for {target_doc_id} (min_version={min_version})"
        );
        let item = timeout(remaining, ws_next_item(ws))
            .await
            .expect("timed out waiting for WS sync item");

        match item {
            WsItem::Json(WsServerMessage::DocsList { .. }) => {}
            WsItem::Json(WsServerMessage::DocState {
                doc_id,
                doc_name,
                version,
                rollback_cursor,
                params,
                features,
                bodies,
                ..
            }) if doc_id == target_doc_id && version >= min_version => {
                let param_exprs = params
                    .params
                    .into_iter()
                    .map(|(k, v)| (k, v.expression))
                    .collect();
                let feature_ids = features.into_iter().map(|f| f.id.0).collect();
                matched_state = Some(MatchedDocState {
                    doc_name,
                    version,
                    rollback_cursor: rollback_cursor.map(|f| f.0),
                    params: param_exprs,
                    feature_ids,
                    bodies,
                });
            }
            WsItem::Binary(bin) => {
                let dec = decode_mesh_frame(&bin).expect("valid CMESH1 binary frame");
                if dec.doc_id == target_doc_id && dec.doc_version >= min_version {
                    matched_mesh = Some((dec, Instant::now()));
                }
            }
            WsItem::Json(WsServerMessage::SelectionState { doc_id, .. })
                if doc_id == target_doc_id =>
            {
                if let (Some(state), Some((mesh, _))) = (&matched_state, &matched_mesh) {
                    if mesh.doc_version == state.version {
                        let state = matched_state.take().unwrap();
                        let (mesh, mesh_received_at) = matched_mesh.take().unwrap();
                        return SyncedBatch {
                            doc_name: state.doc_name,
                            version: state.version,
                            rollback_cursor: state.rollback_cursor,
                            params: state.params,
                            feature_ids: state.feature_ids,
                            bodies: state.bodies,
                            mesh,
                            mesh_received_at,
                        };
                    }
                }
            }
            WsItem::Json(WsServerMessage::Error { code, message }) => {
                panic!("unexpected WS Error({code}): {message}");
            }
            WsItem::Json(other) => {
                panic!("unexpected WS JSON during sync wait for {target_doc_id}: {other:?}");
            }
        }
    }
}

async fn create_parametric_box_via_mcp(
    mcp: &mut HttpMcpClient,
    name: &str,
    width: &str,
    depth: &str,
    height: &str,
    sk_id: &str,
    ex_id: &str,
) -> (String, u64) {
    let created = mcp
        .call_tool_ok("doc_create", json!({ "name": name }))
        .await;
    let doc_id = created["doc_id"]
        .as_str()
        .expect("doc_create must return doc_id")
        .to_string();

    let tx_out = mcp
        .call_tool_ok(
            "tx_apply",
            json!({
                "commands": [
                    {
                        "SetParams": {
                            "params": {
                                "width": { "expression": width, "unit": "Millimeter" },
                                "depth": { "expression": depth, "unit": "Millimeter" },
                                "height": { "expression": height, "unit": "Millimeter" }
                            }
                        }
                    },
                    {
                        "UpsertSketch": {
                            "feature_id": sk_id,
                            "name": "Base Sketch",
                            "support": { "Plane": "StandardXY" },
                            "macros": [
                                {
                                    "RectangleCenter": {
                                        "cx": 0.0,
                                        "cy": 0.0,
                                        "width": { "Param": "width" },
                                        "height": { "Param": "depth" },
                                        "construction": false
                                    }
                                }
                            ],
                            "replace": true
                        }
                    },
                    {
                        "AddFeature": {
                            "node": {
                                "id": ex_id,
                                "name": "Base Extrude",
                                "kind": {
                                    "Extrude": {
                                        "sketch_id": sk_id,
                                        "profile_id": null,
                                        "depth": { "Expr": "height" },
                                        "operation": "NewBody",
                                        "symmetric": false,
                                        "flip_direction": false,
                                        "target_body": null
                                    }
                                },
                                "suppressed": false
                            },
                            "after": null
                        }
                    }
                ]
            }),
        )
        .await;
    let version = tx_out["version"]
        .as_u64()
        .expect("tx_apply outcome must include version");
    (doc_id, version)
}

fn mesh_extents(mesh: &DecodedMeshFrame) -> ([f32; 3], [f32; 3]) {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for pos in mesh.positions.as_chunks::<3>().0 {
        for axis in 0..3 {
            min[axis] = min[axis].min(pos[axis]);
            max[axis] = max[axis].max(pos[axis]);
        }
    }
    (min, max)
}

fn assert_box_dimensions(mesh: &DecodedMeshFrame, exp_x: f32, exp_y: f32, exp_z: f32) {
    let (min, max) = mesh_extents(mesh);
    let dx = max[0] - min[0];
    let dy = max[1] - min[1];
    let dz = max[2] - min[2];
    assert!(
        (dx - exp_x).abs() < 1e-2 && (dy - exp_y).abs() < 1e-2 && (dz - exp_z).abs() < 1e-2,
        "expected {exp_x}x{exp_y}x{exp_z}, got {dx}x{dy}x{dz}"
    );
}

fn find_top_edge_index_and_length(mesh: &DecodedMeshFrame, min_z: f32) -> (u32, f64) {
    assert_eq!(mesh.edge_ids.len() % 2, 0);
    assert_eq!(mesh.edge_positions.len(), mesh.edge_ids.len() * 3);

    let mut per_edge: BTreeMap<u32, (bool, f64)> = BTreeMap::new();
    let seg_count = mesh.edge_ids.len() / 2;
    for seg in 0..seg_count {
        let e0 = mesh.edge_ids[seg * 2];
        let e1 = mesh.edge_ids[seg * 2 + 1];
        assert_eq!(e0, e1, "segment endpoints must belong to same edge_id");
        let base = seg * 6;
        let p0 = [
            mesh.edge_positions[base],
            mesh.edge_positions[base + 1],
            mesh.edge_positions[base + 2],
        ];
        let p1 = [
            mesh.edge_positions[base + 3],
            mesh.edge_positions[base + 4],
            mesh.edge_positions[base + 5],
        ];
        let len = (((p1[0] - p0[0]) as f64).powi(2)
            + ((p1[1] - p0[1]) as f64).powi(2)
            + ((p1[2] - p0[2]) as f64).powi(2))
        .sqrt();
        let on_top = p0[2] > min_z && p1[2] > min_z;
        let entry = per_edge.entry(e0).or_insert((true, 0.0));
        entry.0 &= on_top;
        entry.1 += len;
    }

    per_edge
        .into_iter()
        .find(|(_, (all_top, len))| *all_top && *len > 1.0)
        .map(|(idx, (_, len))| (idx, len))
        .expect("expected at least one top horizontal edge with z > min_z")
}

#[tokio::test]
async fn m2_viewport_mcp_closed_loop_acceptance() {
    let registry = Arc::new(DocRegistry::new());
    let renderer = Arc::new(HeadlessRenderer::new().expect("renderer init"));
    let (addr, shutdown_tx) = serve_http(
        SocketAddr::from(([127, 0, 0, 1], 0)),
        Arc::clone(&registry),
        renderer,
    )
    .await
    .expect("serve_http should bind");

    // Verify /health endpoint is live
    let health = reqwest::get(format!("http://{addr}/health"))
        .await
        .expect("/health GET")
        .json::<Value>()
        .await
        .expect("/health JSON");
    assert_eq!(health, json!({ "status": "ok" }));

    // Open two independent Streamable HTTP MCP sessions and one WebSocket viewport client
    let mcp_url = format!("http://{addr}/mcp");
    let mut session_a = HttpMcpClient::connect(mcp_url.clone()).await;
    let mut session_b = HttpMcpClient::connect(mcp_url).await;
    let mut ws = ws_connect(addr).await;

    // Build doc_a (60x40x20) via session_a and doc_b (30x30x15) via session_b
    let (doc_a, doc_a_v0) =
        create_parametric_box_via_mcp(&mut session_a, "BlockA", "60", "40", "20", "f1_sk", "f2_ex")
            .await;
    let (doc_b, doc_b_v0) =
        create_parametric_box_via_mcp(&mut session_b, "BlockB", "30", "30", "15", "b1_sk", "b2_ex")
            .await;

    // Wait for WS DocsList containing both populated docs
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for DocsList with both docs"
        );
        match timeout(remaining, ws_next_item(&mut ws))
            .await
            .expect("WS DocsList wait")
        {
            WsItem::Json(WsServerMessage::DocsList { docs }) => {
                let has_a = docs
                    .iter()
                    .any(|d| d.doc_id.0 == doc_a && d.version >= doc_a_v0);
                let has_b = docs
                    .iter()
                    .any(|d| d.doc_id.0 == doc_b && d.version >= doc_b_v0);
                if has_a && has_b {
                    break;
                }
            }
            other => panic!("expected DocsList before subscribing, got {other:?}"),
        }
    }

    // Subscribe to doc_a and decode initial CMESH1 (60x40x20)
    ws_send(
        &mut ws,
        &WsClientMessage::Subscribe {
            doc_id: doc_a.clone(),
        },
    )
    .await;
    let sync_a0 = wait_for_doc_sync(&mut ws, &doc_a, doc_a_v0).await;
    assert_eq!(sync_a0.doc_name, "BlockA");
    assert_eq!(sync_a0.bodies, vec!["body_0".to_string()]);
    assert_box_dimensions(&sync_a0.mesh, 60.0, 40.0, 20.0);

    // <100ms Refresh Acceptance Criterion (warmup + measured param_set)
    let warmup_out = session_a
        .call_tool_ok(
            "param_set",
            json!({ "params": { "width": { "expression": "90", "unit": "Millimeter" } } }),
        )
        .await;
    let warmup_ver = warmup_out["version"].as_u64().unwrap();
    let sync_warmup = wait_for_doc_sync(&mut ws, &doc_a, warmup_ver).await;
    assert_eq!(
        sync_warmup.params.get("width").map(String::as_str),
        Some("90")
    );
    assert_box_dimensions(&sync_warmup.mesh, 90.0, 40.0, 20.0);

    let t_start = Instant::now();
    let measured_out = session_a
        .call_tool_ok(
            "param_set",
            json!({ "params": { "width": { "expression": "95", "unit": "Millimeter" } } }),
        )
        .await;
    let t_mcp_done = Instant::now();
    let measured_ver = measured_out["version"].as_u64().unwrap();
    let sync_measured = wait_for_doc_sync(&mut ws, &doc_a, measured_ver).await;
    let total_refresh_elapsed = sync_measured.mesh_received_at.duration_since(t_start);
    let ws_push_delta = sync_measured
        .mesh_received_at
        .saturating_duration_since(t_mcp_done);
    eprintln!(
        "M2 <100ms refresh measurement: total MCP->WS={:.2}ms, post-MCP WS delta={:.2}ms",
        total_refresh_elapsed.as_secs_f64() * 1000.0,
        ws_push_delta.as_secs_f64() * 1000.0
    );
    assert!(
        total_refresh_elapsed < Duration::from_millis(100),
        "expected MCP param_set -> WS CMESH1 refresh < 100 ms, took {:?}",
        total_refresh_elapsed
    );
    assert_eq!(
        sync_measured.params.get("width").map(String::as_str),
        Some("95")
    );
    assert_box_dimensions(&sync_measured.mesh, 95.0, 40.0, 20.0);

    // Multi-Doc Tab Switching & Isolation:
    // While ws is subscribed to doc_a, session_b mutates doc_b -> ws MUST receive DocsList ONLY and ZERO CMESH1 for doc_b
    let b_update = session_b
        .call_tool_ok(
            "param_set",
            json!({ "params": { "tag_mm": { "expression": "5", "unit": "Millimeter" } } }),
        )
        .await;
    let b_updated_ver = b_update["version"].as_u64().unwrap();
    let isolated_items = ws_drain_quiet(&mut ws, 150).await;
    let mut saw_doc_b_list_bump = false;
    for item in isolated_items {
        match item {
            WsItem::Json(WsServerMessage::DocsList { docs }) => {
                if docs
                    .iter()
                    .any(|d| d.doc_id.0 == doc_b && d.version >= b_updated_ver)
                {
                    saw_doc_b_list_bump = true;
                }
            }
            WsItem::Json(other) => {
                panic!("cross-document leakage while subscribed to doc_a: {other:?}");
            }
            WsItem::Binary(bin) => {
                let dec = decode_mesh_frame(&bin).unwrap();
                panic!("cross-document CMESH1 leakage for {}", dec.doc_id);
            }
        }
    }
    assert!(
        saw_doc_b_list_bump,
        "expected DocsList update reflecting doc_b v{b_updated_ver}"
    );

    // Switch tab to doc_b -> immediately receives doc_b DocState + CMESH1 (30x30x15), then switch back to doc_a
    ws_send(
        &mut ws,
        &WsClientMessage::Subscribe {
            doc_id: doc_b.clone(),
        },
    )
    .await;
    let sync_b = wait_for_doc_sync(&mut ws, &doc_b, b_updated_ver).await;
    assert_eq!(sync_b.doc_name, "BlockB");
    assert_box_dimensions(&sync_b.mesh, 30.0, 30.0, 15.0);

    ws_send(
        &mut ws,
        &WsClientMessage::Subscribe {
            doc_id: doc_a.clone(),
        },
    )
    .await;
    let sync_a_back = wait_for_doc_sync(&mut ws, &doc_a, measured_ver).await;
    assert_box_dimensions(&sync_a_back.mesh, 95.0, 40.0, 20.0);

    // Human Pick -> AI viewport_get_selection -> Chamfer Closed Loop
    let vol_before = session_a
        .call_tool_ok("measure", json!({ "query": { "MassProperties": {} } }))
        .await["Mass"]["volume_mm3"]
        .as_f64()
        .expect("volume_mm3 before chamfer");
    assert!(
        (vol_before - 95.0 * 40.0 * 20.0).abs() < 1e-2,
        "expected volume 76000, got {vol_before}"
    );

    let (top_edge_idx, top_edge_len) = find_top_edge_index_and_length(&sync_a_back.mesh, 19.5);
    ws_send(
        &mut ws,
        &WsClientMessage::Pick {
            doc_id: doc_a.clone(),
            body: Some("body_0".to_string()),
            kind: TopoKind::Edge,
            index: top_edge_idx,
            append: false,
            hover: false,
        },
    )
    .await;

    let ws_picked_ref = match timeout(Duration::from_secs(5), ws_next_item(&mut ws))
        .await
        .expect("WS SelectionState wait")
    {
        WsItem::Json(WsServerMessage::SelectionState {
            doc_id,
            items,
            bodies,
        }) => {
            assert_eq!(doc_id, doc_a);
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].index, top_edge_idx);
            assert_eq!(bodies, vec!["body_0".to_string()]);
            items[0].topo_ref.clone()
        }
        other => panic!("expected SelectionState after Pick, got {other:?}"),
    };

    // session_a reads viewport_get_selection using bound session_doc_id (no doc_id passed)
    let mcp_sel_val = session_a
        .call_tool_ok("viewport_get_selection", json!({}))
        .await;
    let parsed_sel: QueryResult =
        serde_json::from_value(mcp_sel_val).expect("valid QueryResult::Selection");
    let selected_ref = match parsed_sel {
        QueryResult::Selection(items) => {
            assert_eq!(items.len(), 1);
            assert_eq!(items[0], ws_picked_ref);
            items[0].clone()
        }
        other => panic!("expected QueryResult::Selection, got {other:?}"),
    };

    // Confirm doc_a selection did not leak to doc_b's independent MCP session
    let doc_b_sel_val = session_b
        .call_tool_ok("viewport_get_selection", json!({}))
        .await;
    match serde_json::from_value::<QueryResult>(doc_b_sel_val).expect("QueryResult::Selection") {
        QueryResult::Selection(items) => {
            assert!(
                items.is_empty(),
                "doc_b selection must remain empty, got {items:?}"
            );
        }
        other => panic!("expected QueryResult::Selection for doc_b, got {other:?}"),
    }

    // Cross-check selected_ref matches edge index k in inspect_topology via MCP
    let topo_edges = session_a
        .call_tool_ok("inspect_topology", json!({ "kind": "Edge" }))
        .await;
    match serde_json::from_value::<QueryResult>(topo_edges).expect("QueryResult::Topology") {
        QueryResult::Topology { edges, .. } => {
            let matched = edges
                .into_iter()
                .find(|e| e.index == top_edge_idx)
                .expect("edge k in inspect_topology");
            assert_eq!(matched.topo_ref, selected_ref);
        }
        other => panic!("expected QueryResult::Topology, got {other:?}"),
    }

    // session_a adds Chamfer via MCP using ByRef(selected_ref)
    let chamfer_out = session_a
        .call_tool_ok(
            "feature_add",
            json!({
                "node": {
                    "id": "f3_chamfer",
                    "name": "Top Edge Chamfer",
                    "kind": {
                        "Chamfer": {
                            "edges": [{ "ByRef": selected_ref }],
                            "distance1": { "Value": 2.0 }
                        }
                    },
                    "suppressed": false
                }
            }),
        )
        .await;
    let chamfer_ver = chamfer_out["version"].as_u64().unwrap();
    let sync_chamfer = wait_for_doc_sync(&mut ws, &doc_a, chamfer_ver).await;
    assert_eq!(
        sync_chamfer.feature_ids,
        vec![
            "f1_sk".to_string(),
            "f2_ex".to_string(),
            "f3_chamfer".to_string()
        ]
    );
    assert_eq!(
        sync_chamfer.mesh.face_range_count, 7,
        "chamfered box should have 7 faces in CMESH1"
    );

    let topo_faces = session_a
        .call_tool_ok("inspect_topology", json!({ "kind": "Face" }))
        .await;
    match serde_json::from_value::<QueryResult>(topo_faces).expect("QueryResult::Topology") {
        QueryResult::Topology { faces, .. } => {
            assert_eq!(faces.len(), 7, "chamfered box should have 7 faces");
        }
        other => panic!("expected QueryResult::Topology, got {other:?}"),
    }

    let vol_after = session_a
        .call_tool_ok("measure", json!({ "query": { "MassProperties": {} } }))
        .await["Mass"]["volume_mm3"]
        .as_f64()
        .expect("volume_mm3 after chamfer");
    let expected_delta = 2.0_f64 * 2.0_f64 * 0.5 * top_edge_len;
    let actual_delta = vol_before - vol_after;
    assert!(
        (actual_delta - expected_delta).abs() < 1e-2,
        "expected chamfer volume decrease {expected_delta:.4}, got {actual_delta:.4} (vol_before={vol_before:.4}, vol_after={vol_after:.4})"
    );

    // Viewport Edit -> MCP Reflection (set_param + set_rollback via WS, verify via MCP inspect_tree)
    ws_send(
        &mut ws,
        &WsClientMessage::SetParam {
            doc_id: doc_a.clone(),
            name: "width".to_string(),
            expression: "100".to_string(),
        },
    )
    .await;
    let sync_w100 = wait_for_doc_sync(&mut ws, &doc_a, chamfer_ver + 1).await;
    assert_eq!(
        sync_w100.params.get("width").map(String::as_str),
        Some("100")
    );
    assert_box_dimensions(&sync_w100.mesh, 100.0, 40.0, 20.0);

    ws_send(
        &mut ws,
        &WsClientMessage::SetRollback {
            doc_id: doc_a.clone(),
            cursor: Some("f2_ex".to_string()),
        },
    )
    .await;
    let sync_rb = wait_for_doc_sync(&mut ws, &doc_a, sync_w100.version + 1).await;
    assert_eq!(sync_rb.rollback_cursor.as_deref(), Some("f2_ex"));
    assert_eq!(
        sync_rb.mesh.face_range_count, 6,
        "rolling back to f2_ex should revert chamfer back to 6 faces"
    );

    let tree_val = session_a.call_tool_ok("inspect_tree", json!({})).await;
    assert_eq!(
        tree_val["Tree"]["params"]["params"]["width"]["expression"],
        json!("100")
    );
    assert_eq!(tree_val["Tree"]["rollback_cursor"], json!("f2_ex"));

    let _ = shutdown_tx.send(());
}
