use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use cad_doc::{
    DimValue, DocCommand, DocQuery, DocRegistry, ExprOrVal, ExtrudeOp, FeatureKind, FeatureNode,
    ParamDef, ParamUnit, PlaneRef, QueryResult, SketchDoc, SketchMacro, SketchSupport,
};
use cad_mcp::serve_http;
use cad_mcp::ws_protocol::{
    decode_mesh_frame, encode_mesh_frame, WsClientMessage, WsServerMessage, CMESH_MAGIC,
    CMESH_VERSION,
};
use cad_render::HeadlessRenderer;
use cad_types::{
    DocId, EdgePolyline, FaceMeshRange, FeatureId, TessellatedMesh, TopoKind, TopoRef,
};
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

fn mm_param(expression: &str) -> ParamDef {
    ParamDef {
        expression: expression.to_string(),
        unit: ParamUnit::Millimeter,
    }
}

async fn populate_box_doc(
    registry: &DocRegistry,
    doc_id: &DocId,
    width: &str,
    depth: &str,
    height: &str,
) {
    let mut params = BTreeMap::new();
    params.insert("width".to_string(), mm_param(width));
    params.insert("depth".to_string(), mm_param(depth));
    params.insert("height".to_string(), mm_param(height));

    let mut sk = SketchDoc::default();
    sk.expand_macro(&SketchMacro::RectangleCenter {
        cx: 0.0,
        cy: 0.0,
        width: DimValue::Param("width".to_string()),
        height: DimValue::Param("depth".to_string()),
        construction: false,
    });

    registry
        .execute_tx(
            doc_id,
            vec![
                DocCommand::SetParams { params },
                DocCommand::AddFeature {
                    node: FeatureNode {
                        id: FeatureId("f1_sk".to_string()),
                        name: "Base Sketch".to_string(),
                        kind: FeatureKind::Sketch {
                            support: SketchSupport::Plane(PlaneRef::StandardXY),
                            doc: sk,
                        },
                        suppressed: false,
                    },
                    after: None,
                },
                DocCommand::AddFeature {
                    node: FeatureNode {
                        id: FeatureId("f2_ex".to_string()),
                        name: "Base Extrude".to_string(),
                        kind: FeatureKind::Extrude {
                            sketch_id: FeatureId("f1_sk".to_string()),
                            profile_id: None,
                            depth: ExprOrVal::Expr("height".to_string()),
                            operation: ExtrudeOp::NewBody,
                            symmetric: false,
                            flip_direction: false,
                            target_body: None,
                        },
                        suppressed: false,
                    },
                    after: None,
                },
            ],
        )
        .await
        .expect("populate_box_doc should succeed");
}

async fn add_second_box_body(
    registry: &DocRegistry,
    doc_id: &DocId,
    sk_id: &str,
    ex_id: &str,
    depth_param: &str,
    depth_val: &str,
) {
    let mut params = BTreeMap::new();
    params.insert(depth_param.to_string(), mm_param(depth_val));

    let mut sk = SketchDoc::default();
    sk.expand_macro(&SketchMacro::RectangleCenter {
        cx: 120.0,
        cy: 0.0,
        width: DimValue::Literal(15.0),
        height: DimValue::Literal(15.0),
        construction: false,
    });

    registry
        .execute_tx(
            doc_id,
            vec![
                DocCommand::SetParams { params },
                DocCommand::AddFeature {
                    node: FeatureNode {
                        id: FeatureId(sk_id.to_string()),
                        name: "Second Sketch".to_string(),
                        kind: FeatureKind::Sketch {
                            support: SketchSupport::Plane(PlaneRef::StandardXY),
                            doc: sk,
                        },
                        suppressed: false,
                    },
                    after: None,
                },
                DocCommand::AddFeature {
                    node: FeatureNode {
                        id: FeatureId(ex_id.to_string()),
                        name: "Second Extrude".to_string(),
                        kind: FeatureKind::Extrude {
                            sketch_id: FeatureId(sk_id.to_string()),
                            profile_id: None,
                            depth: ExprOrVal::Expr(depth_param.to_string()),
                            operation: ExtrudeOp::NewBody,
                            symmetric: false,
                            flip_direction: false,
                            target_body: None,
                        },
                        suppressed: false,
                    },
                    after: None,
                },
            ],
        )
        .await
        .expect("add_second_box_body should succeed");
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

async fn ws_next_json(ws: &mut WsConn) -> WsServerMessage {
    match ws_next_item(ws).await {
        WsItem::Json(msg) => msg,
        WsItem::Binary(bin) => panic!(
            "expected JSON WsServerMessage, got binary frame ({} bytes)",
            bin.len()
        ),
    }
}

async fn ws_next_binary(ws: &mut WsConn) -> Vec<u8> {
    match ws_next_item(ws).await {
        WsItem::Binary(bin) => bin,
        WsItem::Json(msg) => panic!("expected binary CMESH1 frame, got JSON: {msg:?}"),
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

struct HttpMcpClient {
    client: reqwest::Client,
    url: String,
    session_id: Option<String>,
    next_id: u64,
}

impl HttpMcpClient {
    async fn connect(url: String) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .expect("reqwest client");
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
                "clientInfo": { "name": "ws-e2e-test", "version": "0.1.0" }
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
            .expect("initialize POST");
        assert_eq!(resp.status(), 200);
        self.session_id = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned);
        let _ = resp.text().await.expect("initialize body");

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
        let notify_resp = notify.send().await.expect("notifications/initialized");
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
        let resp = req.send().await.expect("tools/call POST");
        assert_eq!(resp.status(), 200);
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
        let msg: Value = serde_json::from_str(body).expect("JSON RPC response");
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
        let msg: Value = serde_json::from_str(data).expect("SSE JSON");
        if msg.get("id").and_then(Value::as_u64) == Some(expected_id) {
            matched = Some(msg);
        }
    }
    matched.expect("SSE response for expected id")
}

#[test]
fn test_cmesh1_binary_codec_alignment_and_unicode_padding() {
    // Shared vertices 1 & 2 across two different faces (face 2 and face 7)
    // must be expanded into independent per-face vertices with sequential indices.
    let mesh = TessellatedMesh {
        positions: vec![
            0.0, 0.0, 0.0, // v0
            10.0, 0.0, 0.0, // v1 (shared)
            0.0, 10.0, 0.0, // v2 (shared)
            10.0, 10.0, 5.0, // v3
        ],
        normals: vec![
            0.0, 0.0, 1.0, // n0
            0.0, 0.0, 1.0, // n1
            0.0, 0.0, 1.0, // n2
            0.0, 1.0, 0.0, // n3
        ],
        indices: vec![
            0, 1, 2, // tri 0 -> face 2
            1, 3, 2, // tri 1 -> face 7
        ],
        face_ranges: vec![
            FaceMeshRange {
                face_index: 2,
                start_tri: 0,
                tri_count: 1,
            },
            FaceMeshRange {
                face_index: 7,
                start_tri: 1,
                tri_count: 1,
            },
        ],
        edge_polylines: vec![
            EdgePolyline {
                edge_index: 4,
                points: vec![
                    0.0, 0.0, 0.0, // p0
                    10.0, 0.0, 0.0, // p1
                    10.0, 10.0, 5.0, // p2
                ],
            },
            EdgePolyline {
                edge_index: 9,
                points: vec![0.0, 0.0, 0.0], // single point -> 0 segments
            },
        ],
    };

    // Unicode doc_id (11 UTF-8 bytes) + body_name (10 UTF-8 bytes) => 24 + 21 = 45 bytes -> 3 pad bytes to 48!
    let doc_id = "doc-αβ-12";
    let body_name = "体_body_1";
    assert_eq!(doc_id.len(), 11);
    assert_eq!(body_name.len(), 10);

    let frame = encode_mesh_frame(doc_id, body_name, 42, &mesh)
        .expect("encode_mesh_frame should succeed for unicode names");

    // Verify exact raw header and 4-byte alignment guarantees for TypeScript TypedArrays.
    assert_eq!(&frame[0..4], &CMESH_MAGIC);
    assert_eq!(
        u32::from_le_bytes(frame[4..8].try_into().unwrap()),
        CMESH_VERSION
    );
    assert_eq!(u64::from_le_bytes(frame[8..16].try_into().unwrap()), 42);
    assert_eq!(u32::from_le_bytes(frame[16..20].try_into().unwrap()), 11);
    assert_eq!(u32::from_le_bytes(frame[20..24].try_into().unwrap()), 10);
    assert_eq!(&frame[24..35], doc_id.as_bytes());
    assert_eq!(&frame[35..45], body_name.as_bytes());
    assert_eq!(
        &frame[45..48],
        &[0u8, 0u8, 0u8],
        "must zero-pad to 4-byte boundary"
    );

    let counts_off = (24 + 11 + 10 + 3) & !3;
    assert_eq!(counts_off, 48);
    assert_eq!(counts_off % 4, 0);
    let arrays_off = counts_off + 20;
    assert_eq!(arrays_off, 68);
    assert_eq!(arrays_off % 4, 0);

    let decoded = decode_mesh_frame(&frame).expect("decode_mesh_frame should roundtrip");
    assert_eq!(decoded.doc_id, doc_id);
    assert_eq!(decoded.body_name, body_name);
    assert_eq!(decoded.doc_version, 42);
    assert_eq!(decoded.vertex_count, 6);
    assert_eq!(decoded.index_count, 6);
    assert_eq!(decoded.face_range_count, 2);
    assert_eq!(decoded.edge_count, 2);
    assert_eq!(decoded.edge_vertex_count, 4);
    assert_eq!(decoded.indices, vec![0, 1, 2, 3, 4, 5]);
    assert_eq!(decoded.face_ids, vec![2, 2, 2, 7, 7, 7]);
    assert_eq!(
        decoded.positions,
        vec![
            0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 0.0, 10.0, 0.0, // tri 0
            10.0, 0.0, 0.0, 10.0, 10.0, 5.0, 0.0, 10.0, 0.0, // tri 1
        ]
    );
    assert_eq!(
        decoded.normals,
        vec![
            0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, // tri 0
            0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, // tri 1
        ]
    );
    assert_eq!(
        decoded.edge_positions,
        vec![
            0.0, 0.0, 0.0, 10.0, 0.0, 0.0, // seg 0 (p0 -> p1)
            10.0, 0.0, 0.0, 10.0, 10.0, 5.0, // seg 1 (p1 -> p2)
        ]
    );
    assert_eq!(decoded.edge_ids, vec![4, 4, 4, 4]);

    // Fallback: empty face_ranges with non-empty indices emits face_id = 0
    let fallback_mesh = TessellatedMesh {
        positions: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        normals: vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0],
        indices: vec![0, 1, 2],
        face_ranges: Vec::new(),
        edge_polylines: Vec::new(),
    };
    let fb_bytes = encode_mesh_frame("a", "b", 1, &fallback_mesh).unwrap();
    let fb_dec = decode_mesh_frame(&fb_bytes).unwrap();
    assert_eq!(fb_dec.face_range_count, 0);
    assert_eq!(fb_dec.vertex_count, 3);
    assert_eq!(fb_dec.face_ids, vec![0, 0, 0]);
    assert_eq!(fb_dec.indices, vec![0, 1, 2]);

    // Empty mesh produces valid 44-byte frame
    let empty_bytes = encode_mesh_frame("", "", 0, &TessellatedMesh::default()).unwrap();
    assert_eq!(empty_bytes.len(), 44);
    let empty_dec = decode_mesh_frame(&empty_bytes).unwrap();
    assert_eq!(empty_dec.vertex_count, 0);
    assert_eq!(empty_dec.edge_vertex_count, 0);

    // Malformed / truncated frames fail cleanly without panicking
    assert!(decode_mesh_frame(&frame[..10]).is_err());
    let mut bad_magic = frame.clone();
    bad_magic[0] = b'X';
    assert!(decode_mesh_frame(&bad_magic).is_err());
    let mut bad_ver = frame.clone();
    bad_ver[4..8].copy_from_slice(&2u32.to_le_bytes());
    assert!(decode_mesh_frame(&bad_ver).is_err());
    assert!(decode_mesh_frame(&frame[..frame.len() - 4]).is_err());
}

#[tokio::test]
async fn test_ws_subscribe_switch_and_multi_doc_isolation() {
    let registry = Arc::new(DocRegistry::new());
    let renderer = Arc::new(HeadlessRenderer::new().expect("renderer init"));

    let doc_a = DocId("doc-alpha".to_string());
    let doc_b = DocId("doc-beta".to_string());
    registry
        .create_doc(Some(doc_a.clone()), Some("Part A".to_string()))
        .await
        .unwrap();
    populate_box_doc(&registry, &doc_a, "40", "30", "20").await;

    registry
        .create_doc(Some(doc_b.clone()), Some("Part B".to_string()))
        .await
        .unwrap();
    populate_box_doc(&registry, &doc_b, "80", "50", "10").await;

    let (addr, shutdown_tx) = serve_http(
        SocketAddr::from(([127, 0, 0, 1], 0)),
        Arc::clone(&registry),
        renderer,
    )
    .await
    .expect("serve_http");

    let mut ws = ws_connect(addr).await;

    // 1. Initial connection receives DocsList containing both doc_a and doc_b
    match ws_next_json(&mut ws).await {
        WsServerMessage::DocsList { docs } => {
            let ids: Vec<&str> = docs.iter().map(|d| d.doc_id.0.as_str()).collect();
            assert_eq!(ids, vec!["doc-alpha", "doc-beta"]);
        }
        other => panic!("expected initial DocsList, got {other:?}"),
    }

    // 2. Subscribe to doc_a -> receives DocState + CMESH1 binary frame + SelectionState
    ws_send(
        &mut ws,
        &WsClientMessage::Subscribe {
            doc_id: doc_a.0.clone(),
        },
    )
    .await;

    let doc_a_ver = match ws_next_json(&mut ws).await {
        WsServerMessage::DocState {
            doc_id,
            doc_name,
            version,
            bodies,
            removed_bodies,
            ..
        } => {
            assert_eq!(doc_id, "doc-alpha");
            assert_eq!(doc_name, "Part A");
            assert_eq!(bodies, vec!["body_0".to_string()]);
            assert!(removed_bodies.is_empty());
            version
        }
        other => panic!("expected DocState for doc_a, got {other:?}"),
    };
    let bin_a = ws_next_binary(&mut ws).await;
    let dec_a = decode_mesh_frame(&bin_a).expect("valid CMESH1 frame for doc_a");
    assert_eq!(dec_a.doc_id, "doc-alpha");
    assert_eq!(dec_a.body_name, "body_0");
    assert_eq!(dec_a.doc_version, doc_a_ver);
    assert!(dec_a.vertex_count > 0);
    assert!(dec_a.edge_vertex_count > 0);

    assert_eq!(
        ws_next_json(&mut ws).await,
        WsServerMessage::SelectionState {
            doc_id: "doc-alpha".to_string(),
            items: Vec::new(),
            bodies: Vec::new(),
        }
    );

    // 3. Mutate doc_b & select on doc_b while subscribed to doc_a:
    // MUST emit ONLY DocsList (zero DocState, zero CMESH1 frames, zero SelectionState for doc_b!).
    let mut b_params = BTreeMap::new();
    b_params.insert("height".to_string(), mm_param("35"));
    registry
        .execute(&doc_b, DocCommand::SetParams { params: b_params })
        .await
        .unwrap();
    registry
        .execute(
            &doc_b,
            DocCommand::PickAndSelect {
                body: None,
                kind: TopoKind::Face,
                index: 0,
                append: false,
            },
        )
        .await
        .unwrap();

    let items = ws_drain_quiet(&mut ws, 150).await;
    assert!(
        !items.is_empty(),
        "expected DocsList update when doc_b mutated"
    );
    for item in items {
        match item {
            WsItem::Json(WsServerMessage::DocsList { docs }) => {
                assert_eq!(docs.len(), 2);
            }
            WsItem::Json(other) => {
                panic!("cross-document leakage: expected ONLY DocsList, got {other:?}")
            }
            WsItem::Binary(bin) => {
                let dec = decode_mesh_frame(&bin).unwrap();
                panic!("cross-document binary leakage for {}", dec.doc_id);
            }
        }
    }

    // 4. Incremental dirty-body sync on doc_a: add second body, then resize only second body
    add_second_box_body(&registry, &doc_a, "f3_sk2", "f4_ex2", "h2", "18").await;
    let mut received_dirty_bodies = Vec::new();
    for item in ws_drain_quiet(&mut ws, 200).await {
        match item {
            WsItem::Json(WsServerMessage::DocsList { .. }) => {}
            WsItem::Json(WsServerMessage::DocState {
                doc_id,
                bodies,
                removed_bodies,
                ..
            }) => {
                assert_eq!(doc_id, "doc-alpha");
                assert_eq!(bodies, vec!["body_0".to_string(), "body_1".to_string()]);
                assert!(removed_bodies.is_empty());
            }
            WsItem::Binary(bin) => {
                let dec = decode_mesh_frame(&bin).unwrap();
                assert_eq!(dec.doc_id, "doc-alpha");
                received_dirty_bodies.push(dec.body_name);
            }
            WsItem::Json(WsServerMessage::SelectionState { doc_id, .. }) => {
                assert_eq!(doc_id, "doc-alpha");
            }
            WsItem::Json(other) => panic!("unexpected msg: {other:?}"),
        }
    }
    assert_eq!(
        received_dirty_bodies,
        vec!["body_1".to_string()],
        "only newly added dirty body_1 should be streamed"
    );

    // Resize h2 only -> ONLY body_1 binary frame is streamed (body_0 is cached/clean)
    let mut resize_h2 = BTreeMap::new();
    resize_h2.insert("h2".to_string(), mm_param("28"));
    registry
        .execute(&doc_a, DocCommand::SetParams { params: resize_h2 })
        .await
        .unwrap();
    let mut resized_bodies = Vec::new();
    for item in ws_drain_quiet(&mut ws, 200).await {
        if let WsItem::Binary(bin) = item {
            resized_bodies.push(decode_mesh_frame(&bin).unwrap().body_name);
        }
    }
    assert_eq!(resized_bodies, vec!["body_1".to_string()]);

    // 5. Switch subscription to doc_b -> receives doc_b state, binary mesh, AND doc_b's selection!
    ws_send(
        &mut ws,
        &WsClientMessage::Subscribe {
            doc_id: doc_b.0.clone(),
        },
    )
    .await;
    match ws_next_json(&mut ws).await {
        WsServerMessage::DocState {
            doc_id, doc_name, ..
        } => {
            assert_eq!(doc_id, "doc-beta");
            assert_eq!(doc_name, "Part B");
        }
        other => panic!("expected DocState for doc_b, got {other:?}"),
    }
    let bin_b = ws_next_binary(&mut ws).await;
    let dec_b = decode_mesh_frame(&bin_b).unwrap();
    assert_eq!(dec_b.doc_id, "doc-beta");
    assert_eq!(dec_b.body_name, "body_0");
    match ws_next_json(&mut ws).await {
        WsServerMessage::SelectionState {
            doc_id,
            items,
            bodies,
        } => {
            assert_eq!(doc_id, "doc-beta");
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].index, 0);
            assert_eq!(bodies, vec!["body_0".to_string()]);
        }
        other => panic!("expected SelectionState for doc_b, got {other:?}"),
    }

    // 6. Unsubscribe -> mutating doc_b sends ONLY DocsList
    ws_send(&mut ws, &WsClientMessage::Unsubscribe).await;
    let mut b_params2 = BTreeMap::new();
    b_params2.insert("width".to_string(), mm_param("90"));
    registry
        .execute(&doc_b, DocCommand::SetParams { params: b_params2 })
        .await
        .unwrap();
    for item in ws_drain_quiet(&mut ws, 150).await {
        match item {
            WsItem::Json(WsServerMessage::DocsList { .. }) => {}
            other => panic!("after Unsubscribe expected only DocsList, got {other:?}"),
        }
    }

    // 7. Subscribe to nonexistent doc sends Error without dropping connection; ListDocs still works
    ws_send(
        &mut ws,
        &WsClientMessage::Subscribe {
            doc_id: "does-not-exist".to_string(),
        },
    )
    .await;
    match ws_next_json(&mut ws).await {
        WsServerMessage::Error { code, .. } => assert_eq!(code, "DocNotFound"),
        other => panic!("expected Error(DocNotFound), got {other:?}"),
    }
    ws_send(&mut ws, &WsClientMessage::ListDocs).await;
    match ws_next_json(&mut ws).await {
        WsServerMessage::DocsList { docs } => assert_eq!(docs.len(), 2),
        other => panic!("expected DocsList after error recovery, got {other:?}"),
    }

    let _ = shutdown_tx.send(());
}

#[tokio::test]
async fn test_ws_pick_hover_and_mcp_viewport_get_selection_roundtrip() {
    let registry = Arc::new(DocRegistry::new());
    let renderer = Arc::new(HeadlessRenderer::new().expect("renderer init"));
    let doc_id = DocId("doc-pick-ws".to_string());
    registry
        .create_doc(Some(doc_id.clone()), Some("PickPart".to_string()))
        .await
        .unwrap();
    populate_box_doc(&registry, &doc_id, "40", "30", "20").await;

    let (addr, shutdown_tx) = serve_http(
        SocketAddr::from(([127, 0, 0, 1], 0)),
        Arc::clone(&registry),
        renderer,
    )
    .await
    .expect("serve_http");

    let mut mcp = HttpMcpClient::connect(format!("http://{addr}/mcp")).await;
    let mut ws = ws_connect(addr).await;
    let _ = ws_next_json(&mut ws).await; // initial DocsList

    ws_send(
        &mut ws,
        &WsClientMessage::Subscribe {
            doc_id: doc_id.0.clone(),
        },
    )
    .await;
    let _ = ws_next_json(&mut ws).await; // DocState
    let _ = ws_next_binary(&mut ws).await; // CMESH1
    let _ = ws_next_json(&mut ws).await; // SelectionState

    // 1. Hover does NOT mutate selection
    ws_send(
        &mut ws,
        &WsClientMessage::Pick {
            doc_id: doc_id.0.clone(),
            body: None,
            kind: TopoKind::Face,
            index: 1,
            append: false,
            hover: true,
        },
    )
    .await;
    let hovered_item = match ws_next_json(&mut ws).await {
        WsServerMessage::HoverInfo {
            doc_id: d,
            body,
            item,
        } => {
            assert_eq!(d, "doc-pick-ws");
            assert_eq!(body, "body_0");
            item.expect("face 1 should resolve")
        }
        other => panic!("expected HoverInfo, got {other:?}"),
    };
    assert_eq!(hovered_item.index, 1);

    let mcp_sel_before = mcp
        .call_tool_ok("viewport_get_selection", json!({ "doc_id": "doc-pick-ws" }))
        .await;
    assert_eq!(mcp_sel_before, json!({ "Selection": [] }));

    // 2. Out-of-range hover returns item: None
    ws_send(
        &mut ws,
        &WsClientMessage::Pick {
            doc_id: doc_id.0.clone(),
            body: None,
            kind: TopoKind::Face,
            index: 999,
            append: false,
            hover: true,
        },
    )
    .await;
    match ws_next_json(&mut ws).await {
        WsServerMessage::HoverInfo { item, .. } => assert!(item.is_none()),
        other => panic!("expected HoverInfo(None), got {other:?}"),
    }

    // 3. Click pick selects face 1 -> SelectionState on WS + viewport_get_selection via MCP
    ws_send(
        &mut ws,
        &WsClientMessage::Pick {
            doc_id: doc_id.0.clone(),
            body: None,
            kind: TopoKind::Face,
            index: 1,
            append: false,
            hover: false,
        },
    )
    .await;
    match ws_next_json(&mut ws).await {
        WsServerMessage::SelectionState {
            doc_id: d,
            items,
            bodies,
        } => {
            assert_eq!(d, "doc-pick-ws");
            assert_eq!(items.len(), 1);
            assert_eq!(items[0], hovered_item);
            assert_eq!(bodies, vec!["body_0".to_string()]);
        }
        other => panic!("expected SelectionState, got {other:?}"),
    }

    let mcp_sel_1 = mcp
        .call_tool_ok("viewport_get_selection", json!({ "doc_id": "doc-pick-ws" }))
        .await;
    let parsed_sel_1: QueryResult = serde_json::from_value(mcp_sel_1).unwrap();
    assert_eq!(
        parsed_sel_1,
        QueryResult::Selection(vec![hovered_item.topo_ref.clone()])
    );

    // 4. Shift+click append selects edge 2 in addition to face 1
    let expected_edge_ref: TopoRef = match registry
        .query(
            &doc_id,
            DocQuery::PickTopo {
                body: None,
                kind: TopoKind::Edge,
                index: 2,
            },
        )
        .await
        .unwrap()
    {
        QueryResult::Pick { item: Some(it), .. } => it.topo_ref,
        other => panic!("expected Pick item, got {other:?}"),
    };
    ws_send(
        &mut ws,
        &WsClientMessage::Pick {
            doc_id: doc_id.0.clone(),
            body: Some("body_0".to_string()),
            kind: TopoKind::Edge,
            index: 2,
            append: true,
            hover: false,
        },
    )
    .await;
    match ws_next_json(&mut ws).await {
        WsServerMessage::SelectionState { items, bodies, .. } => {
            assert_eq!(items.len(), 2);
            assert_eq!(items[0].topo_ref, hovered_item.topo_ref);
            assert_eq!(items[1].topo_ref, expected_edge_ref);
            assert_eq!(bodies, vec!["body_0".to_string(), "body_0".to_string()]);
        }
        other => panic!("expected SelectionState with 2 items, got {other:?}"),
    }

    let mcp_sel_2 = mcp
        .call_tool_ok("viewport_get_selection", json!({ "doc_id": "doc-pick-ws" }))
        .await;
    let parsed_sel_2: QueryResult = serde_json::from_value(mcp_sel_2).unwrap();
    assert_eq!(
        parsed_sel_2,
        QueryResult::Selection(vec![hovered_item.topo_ref.clone(), expected_edge_ref])
    );

    // 5. Invalid pick returns Error without closing WS; ClearSelection clears selection
    ws_send(
        &mut ws,
        &WsClientMessage::Pick {
            doc_id: doc_id.0.clone(),
            body: None,
            kind: TopoKind::Face,
            index: 999,
            append: false,
            hover: false,
        },
    )
    .await;
    match ws_next_json(&mut ws).await {
        WsServerMessage::Error { code, .. } => assert_eq!(code, "InvalidInput"),
        other => panic!("expected Error(InvalidInput), got {other:?}"),
    }

    ws_send(
        &mut ws,
        &WsClientMessage::ClearSelection {
            doc_id: doc_id.0.clone(),
        },
    )
    .await;
    assert_eq!(
        ws_next_json(&mut ws).await,
        WsServerMessage::SelectionState {
            doc_id: "doc-pick-ws".to_string(),
            items: Vec::new(),
            bodies: Vec::new(),
        }
    );
    let mcp_sel_empty = mcp
        .call_tool_ok("viewport_get_selection", json!({ "doc_id": "doc-pick-ws" }))
        .await;
    assert_eq!(mcp_sel_empty, json!({ "Selection": [] }));

    let _ = shutdown_tx.send(());
}

#[tokio::test]
async fn test_ws_param_rollback_suppress_undo_redo_and_lag_recovery() {
    let registry = Arc::new(DocRegistry::new());
    let renderer = Arc::new(HeadlessRenderer::new().expect("renderer init"));
    let doc_id = DocId("doc-tree-ws".to_string());
    registry
        .create_doc(Some(doc_id.clone()), Some("TreePart".to_string()))
        .await
        .unwrap();
    populate_box_doc(&registry, &doc_id, "40", "30", "20").await;

    let (addr, shutdown_tx) = serve_http(
        SocketAddr::from(([127, 0, 0, 1], 0)),
        Arc::clone(&registry),
        renderer,
    )
    .await
    .expect("serve_http");

    let mut ws = ws_connect(addr).await;
    let _ = ws_next_json(&mut ws).await; // DocsList

    ws_send(
        &mut ws,
        &WsClientMessage::Subscribe {
            doc_id: doc_id.0.clone(),
        },
    )
    .await;
    let _ = ws_next_json(&mut ws).await; // DocState
    let _ = ws_next_binary(&mut ws).await; // CMESH1
    let _ = ws_next_json(&mut ws).await; // SelectionState

    // 1. SetParam existing ("height" -> "50") preserves unit and streams updated geometry
    ws_send(
        &mut ws,
        &WsClientMessage::SetParam {
            doc_id: doc_id.0.clone(),
            name: "height".to_string(),
            expression: "50".to_string(),
        },
    )
    .await;
    let mut got_height_50 = false;
    let mut max_z = 0.0f32;
    for item in ws_drain_quiet(&mut ws, 200).await {
        match item {
            WsItem::Json(WsServerMessage::DocState { params, .. }) => {
                let h = params.params.get("height").expect("height param");
                assert_eq!(h.expression, "50");
                assert_eq!(h.unit, ParamUnit::Millimeter);
                got_height_50 = true;
            }
            WsItem::Binary(bin) => {
                let dec = decode_mesh_frame(&bin).unwrap();
                max_z = dec
                    .positions
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|p| p[2])
                    .fold(f32::NEG_INFINITY, f32::max);
            }
            _ => {}
        }
    }
    assert!(got_height_50, "expected DocState with height=50");
    assert!(
        (max_z - 50.0).abs() < 1e-3,
        "expected extruded max Z ~ 50, got {max_z}"
    );

    // 2. SetParam invalid expression sends Error without closing socket
    ws_send(
        &mut ws,
        &WsClientMessage::SetParam {
            doc_id: doc_id.0.clone(),
            name: "height".to_string(),
            expression: "1 +".to_string(),
        },
    )
    .await;
    match ws_next_json(&mut ws).await {
        WsServerMessage::Error { code, .. } => assert_eq!(code, "InvalidExpression"),
        other => panic!("expected Error(InvalidExpression), got {other:?}"),
    }

    // 3. SetRollback to f1_sk removes body_0; clearing rollback restores body_0
    ws_send(
        &mut ws,
        &WsClientMessage::SetRollback {
            doc_id: doc_id.0.clone(),
            cursor: Some("f1_sk".to_string()),
        },
    )
    .await;
    let mut saw_removed = false;
    for item in ws_drain_quiet(&mut ws, 200).await {
        if let WsItem::Json(WsServerMessage::DocState {
            rollback_cursor,
            bodies,
            removed_bodies,
            ..
        }) = item
        {
            assert_eq!(rollback_cursor, Some(FeatureId("f1_sk".to_string())));
            assert!(bodies.is_empty());
            assert_eq!(removed_bodies, vec!["body_0".to_string()]);
            saw_removed = true;
        }
    }
    assert!(
        saw_removed,
        "expected DocState with removed body_0 on rollback"
    );

    ws_send(
        &mut ws,
        &WsClientMessage::SetRollback {
            doc_id: doc_id.0.clone(),
            cursor: None,
        },
    )
    .await;
    let mut saw_restored_bin = false;
    for item in ws_drain_quiet(&mut ws, 200).await {
        if let WsItem::Binary(bin) = item {
            let dec = decode_mesh_frame(&bin).unwrap();
            assert_eq!(dec.body_name, "body_0");
            saw_restored_bin = true;
        }
    }
    assert!(
        saw_restored_bin,
        "expected body_0 binary frame after clearing rollback"
    );

    // 4. SuppressFeature + Undo + Redo + Undo
    ws_send(
        &mut ws,
        &WsClientMessage::SuppressFeature {
            doc_id: doc_id.0.clone(),
            feature_id: "f2_ex".to_string(),
            suppressed: true,
        },
    )
    .await;
    let mut saw_suppressed = false;
    for item in ws_drain_quiet(&mut ws, 200).await {
        if let WsItem::Json(WsServerMessage::DocState {
            features,
            removed_bodies,
            ..
        }) = item
        {
            assert!(features.iter().any(|f| f.id.0 == "f2_ex" && f.suppressed));
            assert_eq!(removed_bodies, vec!["body_0".to_string()]);
            saw_suppressed = true;
        }
    }
    assert!(saw_suppressed);

    ws_send(
        &mut ws,
        &WsClientMessage::Undo {
            doc_id: doc_id.0.clone(),
        },
    )
    .await;
    let mut saw_undo_mesh = false;
    for item in ws_drain_quiet(&mut ws, 200).await {
        if let WsItem::Binary(bin) = item {
            assert_eq!(decode_mesh_frame(&bin).unwrap().body_name, "body_0");
            saw_undo_mesh = true;
        }
    }
    assert!(saw_undo_mesh, "Undo should restore body_0");

    ws_send(
        &mut ws,
        &WsClientMessage::Redo {
            doc_id: doc_id.0.clone(),
        },
    )
    .await;
    let mut saw_redo_suppressed = false;
    for item in ws_drain_quiet(&mut ws, 200).await {
        if let WsItem::Json(WsServerMessage::DocState {
            features,
            removed_bodies,
            ..
        }) = item
        {
            assert!(features.iter().any(|f| f.id.0 == "f2_ex" && f.suppressed));
            assert_eq!(removed_bodies, vec!["body_0".to_string()]);
            saw_redo_suppressed = true;
        }
    }
    assert!(saw_redo_suppressed);

    ws_send(
        &mut ws,
        &WsClientMessage::Undo {
            doc_id: doc_id.0.clone(),
        },
    )
    .await;
    let _ = ws_drain_quiet(&mut ws, 200).await;

    // 5. Lag recovery: fire > 256 mutations without draining WS, verify DocActor never stalls
    // and WS resyncs cleanly to the final version with full DocState + CMESH1 + SelectionState.
    let mut final_version = 0;
    for i in 1..=300_u32 {
        let mut p = BTreeMap::new();
        p.insert(
            "height".to_string(),
            mm_param(&format!("{}", 20 + (i % 15))),
        );
        let out = registry
            .execute(&doc_id, DocCommand::SetParams { params: p })
            .await
            .expect("SetParams must never stall when WS lags");
        final_version = out.version;
    }

    // Drain messages until we observe the resynced final_version DocState and binary frame.
    let mut saw_final_state = false;
    let mut saw_final_mesh = false;
    let mut saw_final_selection = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline
        && !(saw_final_state && saw_final_mesh && saw_final_selection)
    {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match timeout(remaining, ws.next()).await {
            Ok(Some(Ok(Message::Text(txt)))) => {
                let msg: WsServerMessage = serde_json::from_str(txt.as_ref()).unwrap();
                match msg {
                    WsServerMessage::DocState {
                        doc_id: d,
                        version,
                        bodies,
                        ..
                    } if d == "doc-tree-ws" && version == final_version => {
                        assert_eq!(bodies, vec!["body_0".to_string()]);
                        saw_final_state = true;
                    }
                    WsServerMessage::SelectionState { doc_id: d, .. }
                        if d == "doc-tree-ws" && saw_final_state && saw_final_mesh =>
                    {
                        saw_final_selection = true;
                    }
                    _ => {}
                }
            }
            Ok(Some(Ok(Message::Binary(bin)))) => {
                let dec = decode_mesh_frame(&bin).unwrap();
                if dec.doc_id == "doc-tree-ws" && dec.doc_version == final_version {
                    saw_final_mesh = true;
                }
            }
            Ok(Some(Ok(_))) => {}
            other => panic!("unexpected WS failure during lag recovery: {other:?}"),
        }
    }
    assert!(
        saw_final_state && saw_final_mesh && saw_final_selection,
        "lagged WS must auto-resync to final version {final_version} (state={saw_final_state}, mesh={saw_final_mesh}, sel={saw_final_selection})"
    );

    // Connection remains alive after lag recovery
    ws_send(&mut ws, &WsClientMessage::ListDocs).await;
    match ws_next_json(&mut ws).await {
        WsServerMessage::DocsList { docs } => {
            assert_eq!(docs[0].version, final_version);
        }
        other => panic!("expected DocsList after lag recovery, got {other:?}"),
    }

    let _ = shutdown_tx.send(());
}

#[tokio::test]
async fn test_ws_multi_body_selection_state_attributes_each_body() {
    let registry = Arc::new(DocRegistry::new());
    let renderer = Arc::new(HeadlessRenderer::new().expect("renderer init"));
    let doc_id = DocId("doc-multibody-ws".to_string());
    registry
        .create_doc(Some(doc_id.clone()), Some("MultiBodyWs".to_string()))
        .await
        .unwrap();
    populate_box_doc(&registry, &doc_id, "20", "20", "10").await;
    add_second_box_body(&registry, &doc_id, "f3_sk2", "f4_ex2", "h2", "12").await;

    let (addr, shutdown_tx) = serve_http(
        SocketAddr::from(([127, 0, 0, 1], 0)),
        Arc::clone(&registry),
        renderer,
    )
    .await
    .expect("serve_http");

    let mut ws = ws_connect(addr).await;
    let _ = ws_next_json(&mut ws).await; // initial DocsList

    ws_send(
        &mut ws,
        &WsClientMessage::Subscribe {
            doc_id: doc_id.0.clone(),
        },
    )
    .await;
    let _ = ws_next_json(&mut ws).await; // DocState
    let _ = ws_next_binary(&mut ws).await; // body_0 CMESH1
    let _ = ws_next_binary(&mut ws).await; // body_1 CMESH1
    assert_eq!(
        ws_next_json(&mut ws).await,
        WsServerMessage::SelectionState {
            doc_id: doc_id.0.clone(),
            items: Vec::new(),
            bodies: Vec::new(),
        }
    );

    // Pick face 0 on secondary body_1 -> SelectionState attributes ["body_1"]
    ws_send(
        &mut ws,
        &WsClientMessage::Pick {
            doc_id: doc_id.0.clone(),
            body: Some("body_1".to_string()),
            kind: TopoKind::Face,
            index: 0,
            append: false,
            hover: false,
        },
    )
    .await;
    match ws_next_json(&mut ws).await {
        WsServerMessage::SelectionState {
            doc_id: d,
            items,
            bodies,
        } => {
            assert_eq!(d, doc_id.0);
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].index, 0);
            assert_eq!(items[0].signature.kind, TopoKind::Face);
            assert_eq!(bodies, vec!["body_1".to_string()]);
        }
        other => panic!("expected SelectionState for body_1 face, got {other:?}"),
    }

    // Shift+pick edge 2 on body_0 -> SelectionState attributes ["body_1", "body_0"]
    ws_send(
        &mut ws,
        &WsClientMessage::Pick {
            doc_id: doc_id.0.clone(),
            body: Some("body_0".to_string()),
            kind: TopoKind::Edge,
            index: 2,
            append: true,
            hover: false,
        },
    )
    .await;
    match ws_next_json(&mut ws).await {
        WsServerMessage::SelectionState {
            doc_id: d,
            items,
            bodies,
        } => {
            assert_eq!(d, doc_id.0);
            assert_eq!(items.len(), 2);
            assert_eq!(items[0].index, 0);
            assert_eq!(items[1].index, 2);
            assert_eq!(items[1].signature.kind, TopoKind::Edge);
            assert_eq!(bodies, vec!["body_1".to_string(), "body_0".to_string()]);
        }
        other => panic!("expected SelectionState for multi-body append, got {other:?}"),
    }

    // ClearSelection empties both items and bodies
    ws_send(
        &mut ws,
        &WsClientMessage::ClearSelection {
            doc_id: doc_id.0.clone(),
        },
    )
    .await;
    assert_eq!(
        ws_next_json(&mut ws).await,
        WsServerMessage::SelectionState {
            doc_id: doc_id.0.clone(),
            items: Vec::new(),
            bodies: Vec::new(),
        }
    );

    let _ = shutdown_tx.send(());
}
