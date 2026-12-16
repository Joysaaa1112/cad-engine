use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use cad_doc::DocRegistry;
use cad_mcp::serve_http;
use cad_render::HeadlessRenderer;
use serde_json::{json, Value};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "cad_mcp_m1_e2e_{prefix}_{}_{}",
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
                    "name": "m1-e2e-acceptance",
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
        assert!(notify_resp.status().is_success());
    }

    async fn list_tools(&mut self) -> Vec<Value> {
        let id = self.alloc_id();
        let resp = self
            .post_rpc(
                id,
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "tools/list",
                    "params": {}
                }),
            )
            .await;
        resp["result"]["tools"]
            .as_array()
            .expect("tools/list must return tools array")
            .clone()
    }

    async fn call_tool(&mut self, name: &str, arguments: Value) -> Value {
        let id = self.alloc_id();
        self.post_rpc(
            id,
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {
                    "name": name,
                    "arguments": arguments
                }
            }),
        )
        .await
    }

    async fn call_tool_ok(&mut self, name: &str, arguments: Value) -> Value {
        let resp = self.call_tool(name, arguments).await;
        assert_ne!(
            resp["result"]["isError"],
            json!(true),
            "tool {name} returned error: {resp}"
        );
        extract_tool_payload(&resp)
    }

    async fn post_rpc(&mut self, id: u64, body: Value) -> Value {
        let mut req = self
            .client
            .post(&self.url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .json(&body);
        if let Some(ref sid) = self.session_id {
            req = req.header("Mcp-Session-Id", sid);
        }
        let resp = req.send().await.expect("MCP POST should succeed");
        assert_eq!(resp.status(), 200, "MCP POST returned non-200");
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let text = resp.text().await.expect("MCP response body should read");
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

fn assert_valid_png_with_dims(bytes: &[u8], expected_w: u32, expected_h: u32) {
    assert!(bytes.len() > 256, "PNG too small ({} bytes)", bytes.len());
    assert_eq!(
        &bytes[..8],
        &[137, 80, 78, 71, 13, 10, 26, 10],
        "PNG signature mismatch"
    );
    assert_eq!(&bytes[12..16], b"IHDR", "missing IHDR chunk");
    let w = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let h = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    assert_eq!((w, h), (expected_w, expected_h), "PNG dimensions mismatch");
}

#[tokio::test]
async fn two_concurrent_sessions_build_resize_rollback_render_and_export() {
    let tmp = TempDirGuard::new("acceptance");
    let registry = Arc::new(DocRegistry::new());
    let renderer = Arc::new(HeadlessRenderer::new().expect("HeadlessRenderer::new should succeed"));

    let (addr, shutdown_tx) = serve_http(
        "127.0.0.1:0".parse().unwrap(),
        Arc::clone(&registry),
        Arc::clone(&renderer),
    )
    .await
    .expect("serve_http should bind");

    // Verify GET /health returns 200 OK {"status":"ok"}
    let health_resp = reqwest::get(format!("http://{addr}/health"))
        .await
        .expect("GET /health should succeed");
    assert_eq!(health_resp.status(), 200);
    let health_json: Value = health_resp.json().await.expect("health JSON");
    assert_eq!(health_json, json!({ "status": "ok" }));

    let url = format!("http://{addr}/mcp");

    // Verify all 21 M1 MCP tools are exposed with schemas
    let mut probe = HttpMcpClient::connect(url.clone()).await;
    let tools = probe.list_tools().await;
    let tool_names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    let expected_tools = [
        "doc_list",
        "doc_create",
        "doc_open",
        "doc_save",
        "doc_close",
        "doc_export",
        "doc_import_step",
        "tx_apply",
        "param_set",
        "rollback_set",
        "sketch_upsert",
        "feature_add",
        "feature_edit",
        "feature_delete",
        "feature_suppress",
        "feature_reorder",
        "inspect_tree",
        "inspect_topology",
        "measure",
        "render_view",
        "viewport_get_selection",
    ];
    for expected in expected_tools {
        assert!(
            tool_names.contains(&expected),
            "missing expected MCP tool '{expected}' in {tool_names:?}"
        );
    }
    assert_eq!(tool_names.len(), 21, "expected exactly 21 M1 tools");

    // Calling inspect_tree without doc_id and without a bound session doc must fail clearly
    let unbound_err = probe.call_tool("inspect_tree", json!({})).await;
    assert_eq!(unbound_err["result"]["isError"], json!(true));

    // Concurrent Session A (Boss + Hole + Fillet, resize, tx rollback, render, save/open, export)
    // and Session B (Revolve + Chamfer, tree mutations, close)
    let tmp_a = tmp.path().to_path_buf();
    let session_a = tokio::spawn({
        let url = url.clone();
        async move {
            let mut client = HttpMcpClient::connect(url).await;

            // Bind session A via doc_create (no explicit doc_id)
            let created = client
                .call_tool_ok("doc_create", json!({ "name": "BracketA" }))
                .await;
            let doc_id_a = created["doc_id"].as_str().expect("doc_id A").to_owned();
            assert_eq!(created["name"], "BracketA");

            // All subsequent calls omit `doc_id` and route via session_doc_id!
            client
                .call_tool_ok(
                    "param_set",
                    json!({
                        "params": {
                            "width": { "expression": "60", "unit": "Millimeter" },
                            "depth": { "expression": "40", "unit": "Millimeter" },
                            "height": { "expression": "20", "unit": "Millimeter" },
                            "hole_r": { "expression": "6", "unit": "Millimeter" },
                            "fillet_r": { "expression": "2", "unit": "Millimeter" }
                        }
                    }),
                )
                .await;

            let sk1_out = client
                .call_tool_ok(
                    "sketch_upsert",
                    json!({
                        "feature_id": "f1_base_sketch",
                        "name": "Base Sketch",
                        "support": { "Plane": "StandardXY" },
                        "macros": [{
                            "RectangleCenter": {
                                "cx": 0.0,
                                "cy": 0.0,
                                "width": { "Param": "width" },
                                "height": { "Param": "depth" },
                                "construction": false
                            }
                        }]
                    }),
                )
                .await;
            assert_eq!(
                sk1_out["solved_sketches"]["f1_base_sketch"]["report"]["status"],
                "FullyConstrained"
            );
            assert_eq!(
                sk1_out["solved_sketches"]["f1_base_sketch"]["report"]["dof"],
                0
            );
            let profiles = sk1_out["solved_sketches"]["f1_base_sketch"]["profiles"]
                .as_array()
                .expect("profiles array");
            assert_eq!(profiles.len(), 1);
            let profile_id = profiles[0]["id"].as_str().expect("profile_id").to_owned();

            client
                .call_tool_ok(
                    "feature_add",
                    json!({
                        "node": {
                            "id": "f2_base_boss",
                            "name": "Base Boss",
                            "kind": {
                                "Extrude": {
                                    "sketch_id": "f1_base_sketch",
                                    "profile_id": profile_id,
                                    "depth": { "Expr": "height" },
                                    "operation": "Boss",
                                    "symmetric": false,
                                    "flip_direction": false
                                }
                            },
                            "suppressed": false
                        }
                    }),
                )
                .await;

            client
                .call_tool_ok(
                    "sketch_upsert",
                    json!({
                        "feature_id": "f3_hole_sketch",
                        "name": "Hole Sketch",
                        "support": {
                            "Plane": {
                                "PlanarFace": {
                                    "Semantic": {
                                        "kind": "Face",
                                        "normal": "PosZ",
                                        "surface_kind": "Plane",
                                        "rank": "Max"
                                    }
                                }
                            }
                        },
                        "entities": [
                            { "Point": { "id": 1, "x": 0.0, "y": 0.0, "construction": false } },
                            { "Circle": { "id": 2, "center": 1, "radius": 5.0, "construction": false } }
                        ],
                        "constraints": [
                            { "FixPoint": { "id": 1, "point": 1 } },
                            { "Radius": { "id": 2, "circle": 2, "value": { "Param": "hole_r" } } }
                        ]
                    }),
                )
                .await;

            client
                .call_tool_ok(
                    "tx_apply",
                    json!({
                        "commands": [
                            {
                                "AddFeature": {
                                    "node": {
                                        "id": "f4_hole_cut",
                                        "name": "Through Hole",
                                        "kind": {
                                            "Extrude": {
                                                "sketch_id": "f3_hole_sketch",
                                                "depth": { "Expr": "height" },
                                                "operation": "Cut",
                                                "symmetric": false,
                                                "flip_direction": true
                                            }
                                        },
                                        "suppressed": false
                                    },
                                    "after": null
                                }
                            },
                            {
                                "AddFeature": {
                                    "node": {
                                        "id": "f5_top_fillet",
                                        "name": "Top Fillet",
                                        "kind": {
                                            "Fillet": {
                                                "edges": [{
                                                    "Semantic": {
                                                        "kind": "Edge",
                                                        "curve_kind": "Line",
                                                        "dihedral": "Convex",
                                                        "z_range": [19.5, 20.5]
                                                    }
                                                }],
                                                "radius": { "Expr": "fillet_r" }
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

            let mass_v1 = client
                .call_tool_ok("measure", json!({ "query": { "MassProperties": {} } }))
                .await;
            let vol_v1 = mass_v1["Mass"]["volume_mm3"]
                .as_f64()
                .expect("volume_mm3 v1");
            let sharp_v1 = (60.0 * 40.0 - PI * 36.0) * 20.0;
            assert!(
                vol_v1 < sharp_v1 && vol_v1 > sharp_v1 - 500.0,
                "unexpected vol_v1={vol_v1} vs sharp={sharp_v1}"
            );

            // Review Focus #1: Upstream width resize 60 -> 90 preserves exact fillet volume delta
            client
                .call_tool_ok(
                    "param_set",
                    json!({
                        "params": {
                            "width": { "expression": "90", "unit": "Millimeter" }
                        }
                    }),
                )
                .await;

            let mass_v2 = client
                .call_tool_ok("measure", json!({ "query": { "MassProperties": {} } }))
                .await;
            let vol_v2 = mass_v2["Mass"]["volume_mm3"]
                .as_f64()
                .expect("volume_mm3 v2");
            let delta_w = 30.0;
            let fillet_r = 2.0;
            let expected_delta =
                delta_w * 40.0 * 20.0 - 2.0 * delta_w * (1.0 - PI / 4.0) * fillet_r * fillet_r;
            let actual_delta = vol_v2 - vol_v1;
            assert!(
                (actual_delta - expected_delta).abs() < 0.5,
                "Review Focus #1 failed: expected delta {expected_delta:.4}, got {actual_delta:.4}"
            );

            // Review Focus #2: Atomic tx_apply fails mid-batch at step_index=1, rolls back completely
            let bad_tx = client
                .call_tool(
                    "tx_apply",
                    json!({
                        "commands": [
                            {
                                "SetParams": {
                                    "params": {
                                        "width": { "expression": "150", "unit": "Millimeter" }
                                    }
                                }
                            },
                            {
                                "AddFeature": {
                                    "node": {
                                        "id": "f6_impossible_fillet",
                                        "name": "Impossible Fillet",
                                        "kind": {
                                            "Fillet": {
                                                "edges": [{
                                                    "Semantic": {
                                                        "kind": "Edge",
                                                        "dihedral": "Convex",
                                                        "z_range": [-0.5, 0.5]
                                                    }
                                                }],
                                                "radius": { "Value": 500.0 }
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
            assert_eq!(
                bad_tx["result"]["isError"],
                json!(true),
                "mid-batch invalid fillet must return isError=true: {bad_tx}"
            );
            let err_payload = extract_tool_payload(&bad_tx);
            assert_eq!(err_payload["code"], "TransactionFailed");
            assert_eq!(
                err_payload["error"]["TransactionFailed"]["step_index"],
                json!(1)
            );
            assert!(!err_payload["error"]["TransactionFailed"]["suggestion"]
                .as_str()
                .unwrap_or("")
                .is_empty());

            // Verify atomic rollback left width=90 and vol_v2 unchanged
            let tree_after_tx = client.call_tool_ok("inspect_tree", json!({})).await;
            assert_eq!(
                tree_after_tx["Tree"]["params"]["params"]["width"]["expression"],
                "90"
            );
            assert_eq!(
                tree_after_tx["Tree"]["features"].as_array().unwrap().len(),
                5
            );
            let mass_after_tx = client
                .call_tool_ok("measure", json!({ "query": { "MassProperties": {} } }))
                .await;
            assert!(
                (mass_after_tx["Mass"]["volume_mm3"].as_f64().unwrap() - vol_v2).abs() < 1e-4,
                "volume changed after rolled-back tx"
            );

            // Also test BrokenReference mid-batch rollback at step_index=1
            let broken_tx = client
                .call_tool(
                    "tx_apply",
                    json!({
                        "commands": [
                            {
                                "SetParams": {
                                    "params": {
                                        "width": { "expression": "130", "unit": "Millimeter" }
                                    }
                                }
                            },
                            {
                                "AddFeature": {
                                    "node": {
                                        "id": "f6_broken_ref_fillet",
                                        "name": "Broken Ref Fillet",
                                        "kind": {
                                            "Fillet": {
                                                "edges": [{
                                                    "ByRef": {
                                                        "part_id": "nonexistent-part",
                                                        "stable_id": {
                                                            "origin_feature": "deleted_feat",
                                                            "role": { "DerivedEdge": { "face_a_hash": 123, "face_b_hash": 456 } },
                                                            "history_ops": [],
                                                            "disambiguator": 0
                                                        },
                                                        "fallback_hint": null,
                                                        "selector_origin": null
                                                    }
                                                }],
                                                "radius": { "Value": 1.0 }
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
            assert_eq!(broken_tx["result"]["isError"], json!(true));
            let broken_payload = extract_tool_payload(&broken_tx);
            assert_eq!(broken_payload["code"], "TransactionFailed");
            assert_eq!(
                broken_payload["error"]["TransactionFailed"]["step_index"],
                json!(1)
            );
            assert!(
                broken_payload["error"]["TransactionFailed"]["cause"]["BrokenReference"]
                    .is_object(),
                "expected BrokenReference cause in {broken_payload}"
            );
            let tree_after_broken = client.call_tool_ok("inspect_tree", json!({})).await;
            assert_eq!(
                tree_after_broken["Tree"]["params"]["params"]["width"]["expression"],
                "90"
            );

            // Inspect topology + SetSelection (via tx_apply) + viewport_get_selection + measure Distance
            let topo = client
                .call_tool_ok("inspect_topology", json!({ "kind": "Face" }))
                .await;
            let faces = topo["Topology"]["faces"].as_array().expect("faces array");
            let top_face = faces
                .iter()
                .find(|f| f["signature"]["normal_or_axis"] == json!([0.0, 0.0, 1.0]))
                .expect("top face");
            let bot_face = faces
                .iter()
                .find(|f| f["signature"]["normal_or_axis"] == json!([0.0, 0.0, -1.0]))
                .expect("bottom face");

            let dist = client
                .call_tool_ok(
                    "measure",
                    json!({
                        "query": {
                            "Distance": {
                                "kind_a": "Face",
                                "ref_a": top_face["topo_ref"],
                                "kind_b": "Face",
                                "ref_b": bot_face["topo_ref"]
                            }
                        }
                    }),
                )
                .await;
            assert!((dist["Distance"]["distance_mm"].as_f64().unwrap() - 20.0).abs() < 1e-4);

            client
                .call_tool_ok(
                    "tx_apply",
                    json!({
                        "commands": [{
                            "SetSelection": {
                                "selection": [top_face["topo_ref"].clone()]
                            }
                        }]
                    }),
                )
                .await;
            let sel = client
                .call_tool_ok("viewport_get_selection", json!({}))
                .await;
            assert_eq!(sel["Selection"].as_array().unwrap().len(), 1);

            // Rollback + Suppress check
            let rb = client
                .call_tool_ok("rollback_set", json!({ "cursor": "f2_base_boss" }))
                .await;
            assert_eq!(rb["feature_statuses"][2][1], "RolledBack");
            client
                .call_tool_ok("rollback_set", json!({ "cursor": null }))
                .await;

            // render_view with TNP overlays -> returns BOTH JSON metadata + image/png base64 + out_path
            let png_path = tmp_a.join("bracket_iso.png");
            let render_rpc = client
                .call_tool(
                    "render_view",
                    json!({
                        "preset": "Iso",
                        "width": 320,
                        "height": 240,
                        "overlay_tnp_labels": true,
                        "out_path": png_path.to_string_lossy()
                    }),
                )
                .await;
            assert_ne!(render_rpc["result"]["isError"], json!(true));
            let content = render_rpc["result"]["content"]
                .as_array()
                .expect("render_view content array");
            assert_eq!(
                content.len(),
                2,
                "render_view must return JSON + Image blocks"
            );
            let meta: Value =
                serde_json::from_str(content[0]["text"].as_str().expect("render metadata JSON"))
                    .expect("valid render metadata JSON");
            assert_eq!(meta["doc_id"], doc_id_a);
            assert_eq!(meta["width"], 320);
            assert_eq!(meta["height"], 240);
            assert!(!meta["backend"].as_str().unwrap_or("").is_empty());
            assert!(
                !meta["visible_labels"].as_array().unwrap().is_empty(),
                "expected visible TNP overlay labels"
            );
            assert!(
                !meta["label_legend"].as_array().unwrap().is_empty(),
                "expected non-empty label_legend"
            );
            assert_eq!(content[1]["type"], "image");
            assert_eq!(content[1]["mimeType"], "image/png");
            let b64_png = content[1]["data"].as_str().expect("base64 PNG");
            let decoded_png = base64::engine::general_purpose::STANDARD
                .decode(b64_png)
                .expect("valid base64 PNG");
            assert_valid_png_with_dims(&decoded_png, 320, 240);
            assert_eq!(
                std::fs::read(&png_path).expect("out_path PNG written"),
                decoded_png
            );

            // Also verify render_view with section_plane, highlights, and overlay_tnp_labels=false
            let section_rpc = client
                .call_tool(
                    "render_view",
                    json!({
                        "preset": "Front",
                        "width": 200,
                        "height": 150,
                        "overlay_tnp_labels": false,
                        "section_plane": { "origin": [0.0, 0.0, 10.0], "normal": [0.0, 0.0, -1.0] },
                        "highlight_face_indices": [0]
                    }),
                )
                .await;
            assert_ne!(section_rpc["result"]["isError"], json!(true));
            let sec_meta: Value = serde_json::from_str(
                section_rpc["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
            assert!(sec_meta["visible_labels"].as_array().unwrap().is_empty());
            assert!(sec_meta["label_legend"].as_array().unwrap().is_empty());
            let sec_png = base64::engine::general_purpose::STANDARD
                .decode(
                    section_rpc["result"]["content"][1]["data"]
                        .as_str()
                        .unwrap(),
                )
                .unwrap();
            assert_valid_png_with_dims(&sec_png, 200, 150);

            // Save .scadproj and export STEP, Binary STL, ASCII STL, GLB
            let scadproj = tmp_a.join("bracket.scadproj");
            client
                .call_tool_ok("doc_save", json!({ "path": scadproj.to_string_lossy() }))
                .await;
            assert!(scadproj.join("project.json").is_file());

            let step_path = tmp_a.join("bracket.step");
            let stl_bin_path = tmp_a.join("bracket_bin.stl");
            let stl_ascii_path = tmp_a.join("bracket_ascii.stl");
            let glb_path = tmp_a.join("bracket.glb");

            let step_out = client
                .call_tool_ok(
                    "doc_export",
                    json!({ "path": step_path.to_string_lossy(), "format": "Step" }),
                )
                .await;
            assert!(step_out["bytes"].as_u64().unwrap() > 100);
            assert!(std::fs::read_to_string(&step_path)
                .unwrap()
                .contains("ISO-10303-21"));

            let stl_bin_out = client
                .call_tool_ok(
                    "doc_export",
                    json!({ "path": stl_bin_path.to_string_lossy(), "format": "StlBinary" }),
                )
                .await;
            assert!(stl_bin_out["bytes"].as_u64().unwrap() > 84);

            let stl_ascii_out = client
                .call_tool_ok(
                    "doc_export",
                    json!({ "path": stl_ascii_path.to_string_lossy(), "format": "StlAscii" }),
                )
                .await;
            assert!(stl_ascii_out["bytes"].as_u64().unwrap() > 40);
            assert!(std::fs::read_to_string(&stl_ascii_path)
                .unwrap()
                .starts_with("solid cad_engine"));

            let glb_out = client
                .call_tool_ok(
                    "doc_export",
                    json!({ "path": glb_path.to_string_lossy(), "format": "Glb" }),
                )
                .await;
            assert!(glb_out["bytes"].as_u64().unwrap() > 28);
            assert_eq!(&std::fs::read(&glb_path).unwrap()[..4], b"glTF");

            (doc_id_a, vol_v2, scadproj, step_path)
        }
    });

    let session_b = tokio::spawn({
        let url = url.clone();
        async move {
            let mut client = HttpMcpClient::connect(url).await;

            // Bind session B via doc_create (no explicit doc_id)
            let created = client
                .call_tool_ok("doc_create", json!({ "name": "SleeveB" }))
                .await;
            let doc_id_b = created["doc_id"].as_str().expect("doc_id B").to_owned();

            client
                .call_tool_ok(
                    "param_set",
                    json!({
                        "params": {
                            "rev_angle": { "expression": "180", "unit": "Degree" },
                            "chamfer_d": { "expression": "1.5", "unit": "Millimeter" }
                        }
                    }),
                )
                .await;

            client
                .call_tool_ok(
                    "sketch_upsert",
                    json!({
                        "feature_id": "b_rev_sketch",
                        "name": "Revolve Profile",
                        "support": { "Plane": "StandardXY" },
                        "entities": [
                            { "Point": { "id": 100, "x": 0.0, "y": 0.0, "construction": true } },
                            { "Point": { "id": 101, "x": 0.0, "y": 15.0, "construction": true } },
                            { "Line": { "id": 102, "start": 100, "end": 101, "construction": true } }
                        ],
                        "constraints": [
                            { "FixPoint": { "id": 100, "point": 100 } },
                            { "FixPoint": { "id": 101, "point": 101 } }
                        ],
                        "macros": [{
                            "RectangleCorner": {
                                "x0": 10.0,
                                "y0": 0.0,
                                "width": { "Literal": 10.0 },
                                "height": { "Literal": 15.0 },
                                "construction": false
                            }
                        }]
                    }),
                )
                .await;

            client
                .call_tool_ok(
                    "feature_add",
                    json!({
                        "node": {
                            "id": "b_revolve",
                            "name": "Half Sleeve Revolve",
                            "kind": {
                                "Revolve": {
                                    "sketch_id": "b_rev_sketch",
                                    "axis_entity_id": 102,
                                    "angle_deg": { "Expr": "rev_angle" },
                                    "operation": "NewBody"
                                }
                            },
                            "suppressed": false
                        }
                    }),
                )
                .await;

            let rev_mass = client
                .call_tool_ok("measure", json!({ "query": { "MassProperties": {} } }))
                .await;
            let rev_vol = rev_mass["Mass"]["volume_mm3"].as_f64().unwrap();
            let expected_half_annulus = 0.5 * PI * (20.0_f64.powi(2) - 10.0_f64.powi(2)) * 15.0;
            assert!(
                (rev_vol - expected_half_annulus).abs() < 1e-1,
                "expected half-annulus {expected_half_annulus}, got {rev_vol}"
            );

            client
                .call_tool_ok(
                    "feature_add",
                    json!({
                        "node": {
                            "id": "b_chamfer",
                            "name": "Outer Rim Chamfer",
                            "kind": {
                                "Chamfer": {
                                    "edges": [{
                                        "Semantic": {
                                            "kind": "Edge",
                                            "curve_kind": "Circle",
                                            "y_range": [14.9, 15.1],
                                            "radius_range": [19.5, 20.5]
                                        }
                                    }],
                                    "distance1": { "Expr": "chamfer_d" }
                                }
                            },
                            "suppressed": false
                        }
                    }),
                )
                .await;

            let chamfer_mass = client
                .call_tool_ok("measure", json!({ "query": { "MassProperties": {} } }))
                .await;
            let chamfer_vol = chamfer_mass["Mass"]["volume_mm3"].as_f64().unwrap();
            assert!(chamfer_vol < rev_vol && chamfer_vol > rev_vol - 500.0);

            // Verify feature_suppress, feature_edit, feature_reorder, feature_delete
            client
                .call_tool_ok(
                    "feature_suppress",
                    json!({ "id": "b_chamfer", "suppressed": true }),
                )
                .await;
            let unsup_vol = client
                .call_tool_ok("measure", json!({ "query": { "MassProperties": {} } }))
                .await["Mass"]["volume_mm3"]
                .as_f64()
                .unwrap();
            assert!((unsup_vol - rev_vol).abs() < 1e-1);

            client
                .call_tool_ok(
                    "feature_edit",
                    json!({
                        "id": "b_chamfer",
                        "name": "Edited Chamfer",
                        "kind": {
                            "Chamfer": {
                                "edges": [{
                                    "Semantic": {
                                        "kind": "Edge",
                                        "curve_kind": "Circle",
                                        "y_range": [14.9, 15.1],
                                        "radius_range": [19.5, 20.5]
                                    }
                                }],
                                "distance1": { "Value": 1.0 }
                            }
                        }
                    }),
                )
                .await;
            client
                .call_tool_ok(
                    "feature_suppress",
                    json!({ "id": "b_chamfer", "suppressed": false }),
                )
                .await;

            // Add datum plane and reorder it to index 0, then delete it
            client
                .call_tool_ok(
                    "feature_add",
                    json!({
                        "node": {
                            "id": "b_temp_datum",
                            "name": "Temp Datum",
                            "kind": { "DatumPlane": "StandardXY" },
                            "suppressed": false
                        }
                    }),
                )
                .await;
            client
                .call_tool_ok(
                    "feature_reorder",
                    json!({ "id": "b_temp_datum", "new_index": 0 }),
                )
                .await;
            client
                .call_tool_ok("feature_delete", json!({ "id": "b_temp_datum" }))
                .await;

            // doc_list from session B shows session_doc_id == doc_id_b
            let listed = client.call_tool_ok("doc_list", json!({})).await;
            assert_eq!(listed["session_doc_id"], doc_id_b);

            (doc_id_b, client)
        }
    });

    let (res_a, res_b) = tokio::join!(session_a, session_b);
    let (doc_id_a, vol_v2, scadproj_path, step_path) = res_a.expect("session A task");
    let (doc_id_b, mut client_b) = res_b.expect("session B task");
    assert_ne!(doc_id_a, doc_id_b);

    // doc_list on session B sees both open documents
    let listed = client_b.call_tool_ok("doc_list", json!({})).await;
    let listed_ids: Vec<&str> = listed["docs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["doc_id"].as_str())
        .collect();
    assert!(listed_ids.contains(&doc_id_a.as_str()));
    assert!(listed_ids.contains(&doc_id_b.as_str()));

    // doc_close on session B clears its session_doc_id
    let closed = client_b.call_tool_ok("doc_close", json!({})).await;
    assert_eq!(closed["doc_id"], doc_id_b);
    assert_eq!(closed["closed"], true);
    let after_close = client_b.call_tool("inspect_tree", json!({})).await;
    assert_eq!(after_close["result"]["isError"], json!(true));

    // Fresh session opens saved .scadproj and also tests doc_import_step round-trip
    let mut reopen_client = HttpMcpClient::connect(url).await;
    let opened = reopen_client
        .call_tool_ok(
            "doc_open",
            json!({ "path": scadproj_path.to_string_lossy() }),
        )
        .await;
    let opened_id = opened["doc_id"].as_str().unwrap().to_owned();
    assert_ne!(opened_id, doc_id_a);
    let reopened_mass = reopen_client
        .call_tool_ok("measure", json!({ "query": { "MassProperties": {} } }))
        .await;
    assert!(
        (reopened_mass["Mass"]["volume_mm3"].as_f64().unwrap() - vol_v2).abs() < 1e-2,
        "reopened .scadproj volume mismatch"
    );

    let import_doc = reopen_client
        .call_tool_ok("doc_create", json!({ "name": "ImportedCheck" }))
        .await;
    let import_doc_id = import_doc["doc_id"].as_str().unwrap().to_owned();
    assert_ne!(import_doc_id, opened_id);
    reopen_client
        .call_tool_ok(
            "doc_import_step",
            json!({
                "path": step_path.to_string_lossy(),
                "body_name": "imported_bracket"
            }),
        )
        .await;
    let imported_mass = reopen_client
        .call_tool_ok("measure", json!({ "query": { "MassProperties": {} } }))
        .await;
    assert!(
        (imported_mass["Mass"]["volume_mm3"].as_f64().unwrap() - vol_v2).abs() < 1e-1,
        "imported STEP volume mismatch"
    );

    let _ = shutdown_tx.send(());
}
