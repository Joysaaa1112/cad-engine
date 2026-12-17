# M2: Lightweight Interactive Viewport (Form C Complete Delivery) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver Form C completely by adding a multi-document incremental binary WebSocket sync channel (`/ws`) to the Engine Daemon (`cad-doc` + `cad-mcp`) and building `apps/viewport` (Tauri v2 + React + TypeScript + Three.js) with multi-doc tab switching, real B-Rep edge rendering, GPU Color-ID face/edge picking wired to MCP `viewport_get_selection`, feature tree & rollback bar, live parameter editing, and an interactive section plane.

**Architecture:** Extends `cad-doc` with a non-blocking `DocEvent` broadcast channel and atomic `PickTopo` / `PickAndSelect` operations (preserving the C → A Decoupling Iron Law); mounts `/ws` on `cad-mcp`'s existing `axum` Engine Daemon pushing compact 4-byte-aligned `CMESH1` binary frames strictly for dirty bodies of the subscribed `doc_id`; and builds `apps/viewport` as a decoupled React + Three.js frontend wrapped in a Tauri v2 desktop shell (`apps/viewport/src-tauri`, excluded from the headless root Rust workspace).

**Tech Stack:** Rust (`axum 0.8` with `ws`, `tokio::sync::broadcast`, `tokio-tungstenite`, `tauri 2`), Node.js `v26.13` (`npm.cmd 11.20`), Vite, React, TypeScript, Three.js (`WebGL2`, `OrbitControls`, `WebGLRenderTarget`), Vitest, Windows WebView2 Runtime (`159+`).

**Spec:** [docs/superpowers/specs/2026-12-15-cad-engine-design.md](file:///C:/Users/joysa/.gemini/antigravity/scratch/cad-engine/docs/superpowers/specs/2026-12-15-cad-engine-design.md) (§7.6 & §10 M2)

## Global Constraints

- **Target OS:** Windows 10/11 x86_64 primary (WebView2 preinstalled); keep Rust engine & frontend portable (no Win32 APIs in core crates).
- **C → A Decoupling Iron Law:** All viewport mutations (pick-to-selection, parameter edits, rollback cursor, feature suppress, undo/redo) MUST execute through `cad-doc`'s typed `DocCommand` / `DocQuery` API. Neither `cad-mcp` `/ws` nor `apps/viewport` may perform geometry, TNP, or feature-tree logic.
- **Coordinate System & Units:** Right-handed **`+Z` up** in Three.js (`camera.up.set(0, 0, 1)`) matching the CAD engine; UI displays `mm` and `deg`.
- **Multi-Document Isolation:** Each WebSocket connection subscribes to at most one `doc_id` at a time and receives binary mesh frames and selection updates ONLY for its subscribed `doc_id`; switching tabs sends `subscribe(new_doc_id)` without affecting other clients or MCP sessions.
- **Headless Workspace Hygiene:** Root `Cargo.toml` MUST add `exclude = ["apps/viewport/src-tauri"]` so `cargo test --workspace` stays strictly headless and GUI-free.
- **Windows PowerShell Execution Policy:** Always invoke npm via `npm.cmd` / `npx.cmd` (avoiding `npm.ps1` ExecutionPolicy failures), and load Rust/OCCT via `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test ..."`.
- **Sandbox Network Rule:** Keep builds and tests sandboxed; use `BypassSandbox: true` ONLY for isolated dependency fetches (`cargo fetch` or `npm.cmd install`).

## Review Focus

1. **Binary `CMESH1` frame 4-byte alignment & UTF-8 padding mismatch** → Non-4-byte-aligned or Unicode `doc_id`/`body_name` strings MUST pad cleanly to 4-byte boundaries so TypeScript `Float32Array`/`Uint32Array` zero-copy views never throw `RangeError` (**pinned in Task 2 Rust tests & Task 3 Vitest tests**).
2. **Cross-document mesh or selection leakage over WebSocket** → When MCP mutates `doc_b`, a viewport subscribed to `doc_a` MUST receive lightweight `docs_list` metadata ONLY and NEVER receive `doc_b` binary mesh frames or pollute `doc_a`'s selection (**pinned in Task 2 & Task 6 tests**).
3. **Orbit drag misfiring pick, 1px B-Rep edge unclickable, or picking clipped-away faces** → Drags `>= 4px` MUST NOT fire `pick`; picking samples a `7×7` (`±3px`) Color-ID window prioritizing B-Rep edges (`isEdge == 1`) over faces; and the Color-ID picking shader MUST apply the active section plane clip so hidden faces cannot be clicked (**pinned in Task 4 unit tests**).
4. **Slow or lagged WebSocket client stalling `DocActor` or MCP** → `DocRegistry` uses non-blocking `tokio::sync::broadcast`; on `RecvError::Lagged`, the WS task automatically triggers a clean full resync of the subscribed `doc_id` without ever blocking `DocActor` or MCP (**pinned in Task 1 & Task 2 tests**).
5. **Tauri GUI dependencies polluting headless Rust builds** → `apps/viewport/src-tauri` is excluded from the root Cargo workspace; `cargo test --workspace --offline` compiles zero Tauri/WebView2 crates while `src-tauri` passes `cargo check` independently (**pinned in Task 6 verification**).

---

## File Structure

| Path | Responsibility | Task |
| :--- | :--- | :--- |
| `crates/cad-doc/src/events.rs` | `DocEvent` enum (`DocCreated`, `DocOpened`, `DocClosed`, `DocUpdated`, `SelectionChanged`) & dirty-body diff helper | Task 1 |
| `crates/cad-doc/src/commands.rs` | Add `DocCommand::PickAndSelect` and `DocQuery::PickTopo` + `QueryResult::Pick` | Task 1 |
| `crates/cad-doc/src/actor.rs` | Implement `PickAndSelect`, `PickTopo`, body-change detection (`Arc::ptr_eq`), and event emission | Task 1 |
| `crates/cad-doc/src/registry.rs` | Hold `broadcast::Sender<DocEvent>`, expose `subscribe_events()`, emit lifecycle/mutation events | Task 1 |
| `crates/cad-doc/src/lib.rs` | Export `DocEvent` | Task 1 |
| `crates/cad-doc/tests/doc_actor_tests.rs` | Tests for `DocEvent` streaming, dirty-body detection, `PickTopo`, `PickAndSelect`, and non-blocking lag recovery | Task 1 |
| `crates/cad-mcp/Cargo.toml` | Enable `axum` `ws` feature; add `futures-util = "0.3"` (already in `Cargo.lock`); dev-dep `tokio-tungstenite` | Task 2 |
| `crates/cad-mcp/src/ws_protocol.rs` | `WsClientMessage`, `WsServerMessage`, and `CMESH1` binary mesh frame encoder (`encode_mesh_frame` + decoder for tests) | Task 2 |
| `crates/cad-mcp/src/ws.rs` | `/ws` WebSocket handler: per-connection subscription state, dirty-body binary push, lagged resync, pick/hover/param/rollback/suppress/undo/redo routing | Task 2 |
| `crates/cad-mcp/src/http.rs` | Mount `/ws` alongside `/mcp` and `/health` on Engine Daemon router | Task 2 |
| `crates/cad-mcp/tests/ws_viewport_sync.rs` | Live WS integration tests: binary `CMESH1` decode, multi-doc isolation, lagged resync, pick → `viewport_get_selection` MCP loop, param/rollback from WS | Task 2 |
| `apps/viewport/package.json` | Vite + React + TypeScript + Three.js + Lucide + Vitest manifest | Task 3 |
| `apps/viewport/tsconfig.json`, `vite.config.ts`, `index.html` | TypeScript strict config, Vite dev/build config, Vitest config | Task 3 |
| `apps/viewport/src/protocol/types.ts` | TypeScript protocol DTOs matching `cad-mcp` `WsClientMessage` / `WsServerMessage` | Task 3 |
| `apps/viewport/src/protocol/meshDecoder.ts` | Zero-copy `CMESH1` binary frame decoder with 4-byte padding & validation | Task 3 |
| `apps/viewport/src/protocol/wsClient.ts` | Auto-reconnecting Daemon WS client (`ws://127.0.0.1:8765/ws`) with typed dispatchers | Task 3 |
| `apps/viewport/src/store/viewportStore.ts` | Multi-doc tab, mesh, selection, hover, section-plane, and camera state store | Task 3 |
| `apps/viewport/src/protocol/__tests__/meshDecoder.test.ts` | Vitest tests for `CMESH1` alignment/UTF-8 padding & error handling | Task 3 |
| `apps/viewport/src/store/__tests__/viewportStore.test.ts` | Vitest tests for multi-doc subscription isolation, tab switching, and dirty-body replacement | Task 3 |
| `apps/viewport/src/viewport/pickId.ts` | 24-bit RGB Color-ID encoder/decoder (`bodySlot`, `isEdge`, `subIndex`) + `7×7` edge-priority window sampler | Task 4 |
| `apps/viewport/src/viewport/CadSceneController.ts` | Three.js `+Z`-up scene, `OrbitControls`, B-Rep solid + edge materials, section clipping, GPU Color-ID offscreen render target & picking | Task 4 |
| `apps/viewport/src/viewport/CadViewport.tsx` | React canvas host mounting `CadSceneController`, drag-vs-click threshold (`4px`), throttled hover pick, view preset controls | Task 4 |
| `apps/viewport/src/viewport/__tests__/pickId.test.ts` | Vitest tests for Color-ID codec, edge-priority window sampling, and drag threshold logic | Task 4 |
| `apps/viewport/src/components/DocumentTabs.tsx` | Top bar: multi-doc tabs, daemon connection badge, Undo/Redo, camera preset buttons, section toggle | Task 5 |
| `apps/viewport/src/components/FeatureTreePanel.tsx` | Left panel: feature list, eval status badges, suppress toggle, interactive rollback bar | Task 5 |
| `apps/viewport/src/components/InspectorPanel.tsx` | Right panel: global parameter expression + slider editor, section plane controls, active `TopoRef` selection card | Task 5 |
| `apps/viewport/src/components/StatusBar.tsx` | Bottom bar: hover topology readout, active `doc_id`, mesh stats, WS endpoint | Task 5 |
| `apps/viewport/src/App.tsx`, `main.tsx`, `styles.css` | Industrial dark CAD layout wiring `wsClient`, `viewportStore`, `CadViewport`, and all panels | Task 5 |
| `Cargo.toml` | Add `exclude = ["apps/viewport/src-tauri"]` to `[workspace]` | Task 6 |
| `apps/viewport/src-tauri/Cargo.toml`, `tauri.conf.json`, `build.rs`, `src/lib.rs`, `src/main.rs` | Tauri v2 native desktop wrapper probing/connecting to Engine Daemon (`CAD_DAEMON_ADDR`, default `127.0.0.1:8765`) | Task 6 |
| `crates/cad-mcp/tests/m2_viewport_e2e.rs` | Full M2 acceptance test: <100ms MCP→WS incremental mesh refresh, multi-doc isolation, viewport pick edge → MCP `viewport_get_selection` → `Chamfer` closed loop | Task 6 |
| `scripts/dev-viewport.ps1` | Convenience launcher starting Engine Daemon + Vite/Tauri viewport dev mode | Task 6 |

---

### Task 1: Document Event Bus & Atomic Topology Picking (`cad-doc`)

**Files:**
- Create: `crates/cad-doc/src/events.rs`
- Modify: `crates/cad-doc/src/commands.rs`, `crates/cad-doc/src/actor.rs`, `crates/cad-doc/src/registry.rs`, `crates/cad-doc/src/lib.rs`
- Modify: `crates/cad-doc/tests/doc_actor_tests.rs`

**Interfaces:**
- Consumes: Existing `cad_doc::{DocRegistry, DocActor, DocCommand, DocQuery, QueryResult, TopoInspectItem, EvaluatedDocSnapshot}`, `cad_types::{DocId, TopoKind, TopoRef, DocError}`.
- Produces:
  - `DocEvent`:
    - `DocCreated { doc_id: DocId, name: String }`
    - `DocOpened { doc_id: DocId, name: String }`
    - `DocClosed { doc_id: DocId }`
    - `DocUpdated { doc_id: DocId, version: u64, dirty_bodies: Vec<String>, removed_bodies: Vec<String> }`
    - `SelectionChanged { doc_id: DocId, selection: Vec<TopoRef> }`
  - `DocCommand::PickAndSelect { body: Option<String>, kind: TopoKind, index: u32, append: bool }`
  - `DocQuery::PickTopo { body: Option<String>, kind: TopoKind, index: u32 }`
  - `QueryResult::Pick { body: String, item: Option<TopoInspectItem> }`
  - `DocRegistry::subscribe_events(&self) -> tokio::sync::broadcast::Receiver<DocEvent>`

- [ ] **Step 1: Write failing tests in `crates/cad-doc/tests/doc_actor_tests.rs`**

Add tests asserting:
- `test_doc_events_emit_lifecycle_dirty_bodies_and_selection`: subscribing via `registry.subscribe_events()` receives `DocCreated`, `DocUpdated` listing only newly created/changed body names (when `body_0` and `body_1` exist and only `body_1` is filleted, `dirty_bodies == vec!["body_1"]`!), `SelectionChanged` on `SetSelection`/`PickAndSelect`, and `DocClosed`.
- `test_pick_topo_and_pick_and_select_resolve_persistent_refs`: on an extruded box, `DocQuery::PickTopo { body: None, kind: TopoKind::Edge, index: 0 }` returns `QueryResult::Pick` with valid `TopoInspectItem` without mutating `ActiveSelection`; `DocCommand::PickAndSelect { body: None, kind: TopoKind::Edge, index: 0, append: false }` sets `ActiveSelection` to that exact `TopoRef` (and `append: true` appends a second edge while deduplicating repeated picks); out-of-range `index` returns `item: None` on `PickTopo` and `Err(DocError::InvalidInput)` on `PickAndSelect`.
- `test_broadcast_does_not_block_when_subscriber_lags` (**Review Focus #4**): drop/stall a receiver while firing >300 mutations on a doc → `DocRegistry::execute` never blocks or errors, and the lagged receiver observes `RecvError::Lagged`.

- [ ] **Step 2: Run test to verify RED**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test -p cad-doc --offline"`
Expected: FAIL with missing `DocEvent`, `subscribe_events`, `PickAndSelect`, `PickTopo`.

- [ ] **Step 3: Implement `events.rs` and wire `commands.rs`, `actor.rs`, `registry.rs`, `lib.rs`**

Key implementation rules:
- Use `tokio::sync::broadcast::channel::<DocEvent>(256)` stored in `DocRegistry` (ignore `SendError` when 0 subscribers are connected).
- Compute `dirty_bodies` and `removed_bodies` by comparing `prev_evaluated.bodies` vs `new_evaluated.bodies`: a body `name` is dirty if it is new or `!Arc::ptr_eq(&prev_body.shape, &new_body.shape)` (since `FeatureSnapshotCache` reuses the exact `Arc<Mutex<OcctShape>>` for unchanged bodies!).
- `PickTopo` and `PickAndSelect` resolve `(kind, index)` against the body's `TopoMap`: `TopoKind::Face` -> `(face_name(index), face_signature(index))`, `TopoKind::Edge` -> `(edge_name(index), edge_signature(index))`; build `TopoRef { part_id, stable_id, fallback_hint: Some(sig), selector_origin: None }` and `TopoInspectItem { index, topo_ref, signature, short_label }`. `PickAndSelect` executes atomically inside `DocActor`'s `write_lock` without touching `undo_stack`.

- [ ] **Step 4: Run tests to verify GREEN**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo fmt --check; cargo clippy --workspace --all-targets --offline -- -D warnings; cargo test --workspace --offline"`
Expected: PASS (0 warnings, all tests pass).

- [ ] **Step 5: Commit**

```bash
git add crates/cad-doc
git commit -m "feat(m2): add DocEvent broadcast, dirty-body diffing, and atomic PickTopo/PickAndSelect in cad-doc"
```

---

### Task 2: Engine Daemon WebSocket `/ws` & `CMESH1` Binary Mesh Stream (`cad-mcp`)

**Files:**
- Modify: `crates/cad-mcp/Cargo.toml`, `crates/cad-mcp/src/lib.rs`, `crates/cad-mcp/src/http.rs`
- Create: `crates/cad-mcp/src/ws_protocol.rs`, `crates/cad-mcp/src/ws.rs`, `crates/cad-mcp/tests/ws_viewport_sync.rs`

**Interfaces:**
- Consumes: `cad_doc::{DocRegistry, DocEvent, DocCommand, DocQuery, QueryResult, TopoInspectItem, ParamDef, ParamUnit}`, `cad_types::{DocId, FeatureId, TopoKind, TessellatedMesh}`, `axum::extract::ws::{WebSocketUpgrade, WebSocket, Message}`.
- Produces:
  - `cad_mcp::ws_protocol::{CMESH_MAGIC, CMESH_VERSION, WsClientMessage, WsServerMessage, encode_mesh_frame, decode_mesh_frame, DecodedMeshFrame}`.
  - `GET /ws` mounted on `cad_mcp::serve_http` router alongside `/mcp` and `/health`.

- [ ] **Step 1: Add `axum` `ws` feature + `tokio-tungstenite` dev-dep and write failing tests in `crates/cad-mcp/tests/ws_viewport_sync.rs`**

(Note: if `axum`'s `ws` feature or `tokio-tungstenite` requires crates not in offline cache, run a single isolated `cargo fetch` with `BypassSandbox: true`, then run all builds/tests `--offline`.)

Write tests asserting:
- `test_cmesh1_binary_codec_alignment_and_unicode_padding` (**Review Focus #1**): encodes/decodes meshes with 1-byte, 2-byte, 3-byte, and multi-byte UTF-8 (`"零件_A"`) `doc_id`/`body_name`, verifies exact 4-byte alignment of `positions`, `normals`, `face_ids`, `indices`, `edge_positions`, `edge_ids`, and verifies per-face vertex expansion isolates `face_ids` across shared edges.
- `test_ws_subscribe_switch_and_multi_doc_isolation` (**Review Focus #2**): connect two WS clients (`ws_a` subscribed to `doc_a`, `ws_b` subscribed to `doc_b`). Mutate `doc_b` via `DocRegistry` → `ws_b` receives `doc_state` + `CMESH1` binary frame for `doc_b`, while `ws_a` receives ONLY `docs_list` and ZERO binary frames for `doc_b`! Then `ws_a` sends `subscribe(doc_b)` and immediately receives `doc_b`'s `doc_state` + binary mesh.
- `test_ws_pick_hover_and_mcp_viewport_get_selection_roundtrip`: WS client sends `pick(hover: true)` → receives `hover_info` while MCP `viewport_get_selection` remains empty; WS client sends `pick(hover: false, kind: Edge, index: k)` → receives `selection_state`, and MCP `viewport_get_selection` returns that exact `TopoRef`.
- `test_ws_param_rollback_suppress_undo_redo_and_lag_recovery` (**Review Focus #4**): WS client drives `set_param`, `set_rollback`, `suppress_feature`, `undo`, `redo` and observes matching `doc_state` + binary mesh updates; flooding >300 events causes a lagged subscriber to resync cleanly without disconnecting.

- [ ] **Step 2: Run test to verify RED**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test -p cad-mcp --test ws_viewport_sync --offline"`
Expected: FAIL with missing `ws_protocol` / `/ws` route.

- [ ] **Step 3: Implement `ws_protocol.rs`, `ws.rs`, and mount `/ws` in `http.rs`**

Key implementation details:
- **`CMESH1` binary layout (little-endian):**
  - `[0..4]`: `b"CMSH"`
  - `[4..8]`: `u32` version = `1`
  - `[8..16]`: `u64` `doc_version`
  - `[16..20]`: `u32` `doc_id_len`
  - `[20..24]`: `u32` `body_name_len`
  - `[24..24+doc_id_len+body_name_len]`: UTF-8 bytes of `doc_id` followed by `body_name`, padded with `0u8` to the next 4-byte multiple (`aligned_header_end`).
  - Next 20 bytes: `vertex_count: u32`, `index_count: u32`, `face_range_count: u32`, `edge_count: u32`, `edge_vertex_count: u32`.
  - Tightly packed LE arrays: `positions (f32 * 3 * vertex_count)`, `normals (f32 * 3 * vertex_count)`, `face_ids (u32 * vertex_count)`, `indices (u32 * index_count)`, `edge_positions (f32 * 3 * edge_vertex_count)`, `edge_ids (u32 * edge_vertex_count)`.
  - Per-face expansion: iterate `mesh.face_ranges`, for each triangle `(i0, i1, i2)` push 3 expanded vertices carrying `face_id = range.face_index` and sequential indices `0..3*tri_count`. For `mesh.edge_polylines`, expand consecutive point pairs `(p[k], p[k+1])` into `LineSegments` pairs carrying `edge_id = poly.edge_index`.
- **Per-connection WS loop (`ws.rs`):**
  - On connect, immediately send `WsServerMessage::DocsList { docs: registry.list_docs() }`.
  - `tokio::select!` over incoming client WS messages and `event_rx.recv()`:
    - On `DocEvent::DocCreated | DocOpened | DocClosed`: push `DocsList` (if `DocClosed` matches `subscribed_doc`, clear subscription).
    - On `DocEvent::DocUpdated { doc_id, dirty_bodies, removed_bodies, .. }`: push `DocsList`; IF `subscribed_doc == Some(doc_id)`, read `registry.snapshot(&doc_id)` lock-free, push `DocState` JSON + `encode_mesh_frame` binary frame ONLY for each body in `dirty_bodies`!
    - On `DocEvent::SelectionChanged { doc_id, selection }`: IF `subscribed_doc == Some(doc_id)`, resolve `TopoInspectItem`s from snapshot and push `SelectionState`.
    - On `RecvError::Lagged(_)`: push `DocsList` and if `subscribed_doc` is `Some(id)`, perform full `push_full_doc_sync` (`DocState` + all body binary frames).

- [ ] **Step 4: Run tests to verify GREEN**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo fmt --check; cargo clippy --workspace --all-targets --offline -- -D warnings; cargo test --workspace --offline"`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add Cargo.lock crates/cad-mcp
git commit -m "feat(m2): add /ws incremental CMESH1 binary mesh stream and viewport sync protocol in cad-mcp"
```

---

### Task 3: Frontend Scaffold, `CMESH1` Binary Decoder, WS Client & Multi-Doc Store (`apps/viewport`)

**Files:**
- Create: `apps/viewport/package.json`, `apps/viewport/tsconfig.json`, `apps/viewport/vite.config.ts`, `apps/viewport/index.html`
- Create: `apps/viewport/src/protocol/types.ts`, `apps/viewport/src/protocol/meshDecoder.ts`, `apps/viewport/src/protocol/wsClient.ts`
- Create: `apps/viewport/src/store/viewportStore.ts`
- Create: `apps/viewport/src/protocol/__tests__/meshDecoder.test.ts`, `apps/viewport/src/store/__tests__/viewportStore.test.ts`

**Interfaces:**
- Consumes: `cad-mcp` `/ws` JSON + `CMESH1` binary protocol from Task 2.
- Produces:
  - `DecodedBodyMesh { docId, bodyName, docVersion, vertexCount, indexCount, faceRangeCount, edgeCount, edgeVertexCount, positions: Float32Array, normals: Float32Array, faceIds: Uint32Array, indices: Uint32Array, edgePositions: Float32Array, edgeIds: Uint32Array }`
  - `decodeMeshFrame(buffer: ArrayBuffer): DecodedBodyMesh`
  - `DaemonWsClient` (`connect`, `disconnect`, `subscribe`, `unsubscribe`, `pick`, `clearSelection`, `setParam`, `setRollback`, `suppressFeature`, `undo`, `redo`, `listDocs`)
  - `ViewportStore` (pure reducer/state transitions + React hook `useViewportStore`) managing `connectionStatus`, `docs`, `activeDocId`, `docStates`, `meshes`, `selectionItems`, `hoverInfo`, `sectionPlane`, `lastError`.

- [ ] **Step 1: Initialize `apps/viewport` manifest & install npm dependencies**

Create `apps/viewport/package.json` (`react`, `react-dom`, `three`, `@types/three`, `lucide-react`, `@tauri-apps/api`; devDependencies: `vite`, `@vitejs/plugin-react`, `typescript`, `@types/react`, `@types/react-dom`, `vitest`, `@tauri-apps/cli`) plus `tsconfig.json`, `vite.config.ts`, `index.html`.
Install packages with isolated `BypassSandbox: true` (`npm.cmd install` in `apps/viewport`; add `apps/viewport/node_modules/` and `apps/viewport/dist/` to `.gitignore`).

- [ ] **Step 2: Write failing Vitest tests (`meshDecoder.test.ts` & `viewportStore.test.ts`)**

Assert:
- `decodeMeshFrame` parses synthetic `CMESH1` buffers with odd-length ASCII and multi-byte UTF-8 (`"零件_A"`) `doc_id`/`body_name` without alignment `RangeError` (**Review Focus #1**), verifies exact array contents, and rejects bad magic / unsupported version / truncated buffers cleanly.
- `viewportStore` reducer handles `docs_list`, `subscribe` tab switching (preserving per-doc cached states/meshes cleanly or dropping `removed_bodies`), ignores stale binary frames from non-active `doc_id`s, and updates `selection_state` / `hover_info` without cross-doc bleed.

- [ ] **Step 3: Run Vitest to verify RED**

Run: `Set-Location "apps/viewport"; npm.cmd test -- --run`
Expected: FAIL (modules not yet implemented).

- [ ] **Step 4: Implement `types.ts`, `meshDecoder.ts`, `wsClient.ts`, `viewportStore.ts`**

Ensure `meshDecoder.ts` reads `doc_version` via `DataView.getBigUint64(8, true)` converted safely to `number`, computes `alignedHeaderEnd = (24 + docIdLen + bodyNameLen + 3) & ~3`, and checks exact byte length before constructing `Float32Array` / `Uint32Array` views directly over `buffer` (zero-copy!).

- [ ] **Step 5: Run Vitest + TypeScript check to verify GREEN**

Run: `Set-Location "apps/viewport"; npm.cmd test -- --run; npx.cmd tsc --noEmit`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add .gitignore apps/viewport
git commit -m "feat(m2): scaffold apps/viewport with CMESH1 binary decoder, WS client, and multi-doc store"
```

---

### Task 4: Three.js `+Z`-Up Viewport, Real B-Rep Edges, GPU Color-ID Picking & Section Plane (`apps/viewport`)

**Files:**
- Create: `apps/viewport/src/viewport/pickId.ts`, `apps/viewport/src/viewport/CadSceneController.ts`, `apps/viewport/src/viewport/CadViewport.tsx`
- Create: `apps/viewport/src/viewport/__tests__/pickId.test.ts`

**Interfaces:**
- Consumes: `DecodedBodyMesh`, `SectionPlaneState`, `ViewPreset`, `TopoInspectItem` from Task 3.
- Produces:
  - `encodePickColor(bodySlot: number, isEdge: boolean, subIndex: number): [number, number, number]` (`0..255` RGB; `(0,0,0)` reserved for background) & `decodePickColor(r: number, g: number, b: number): PickHit | null`.
  - `samplePickWindow(pixels: Uint8Array, width: number, height: number, centerX: number, centerY: number, radiusPx?: number): PickHit | null` (prioritizes nearest `isEdge == true` hit within `radiusPx = 3`, falling back to center pixel face hit).
  - `isClickGesture(downX, downY, upX, upY, thresholdPx?: number): boolean` (`thresholdPx = 4`).
  - `CadViewport` React component taking `{ meshes, activeDocId, selectedFaceKeys, selectedEdgeKeys, hoverKey, sectionPlane, viewPresetTrigger, onPick, onHover, onClearSelection }`.

- [ ] **Step 1: Write failing Vitest tests in `apps/viewport/src/viewport/__tests__/pickId.test.ts`**

Assert (**Review Focus #3**):
- `encodePickColor` / `decodePickColor` round-trips `(bodySlot, isEdge, subIndex)` across boundary values (`bodySlot = 0..63`, `subIndex = 0..131071`), never collides with `(0, 0, 0)` background.
- `samplePickWindow` selects a B-Rep edge hit 2px away from cursor over a face pixel directly under the cursor, selects the closest edge when two edges are within 3px, falls back to the center face pixel when no edge is nearby, and returns `null` on background.
- `isClickGesture` returns `true` for `<= 3.9px` movement and `false` for `>= 4.0px` orbit drags.

- [ ] **Step 2: Run Vitest to verify RED**

Run: `Set-Location "apps/viewport"; npm.cmd test -- --run`
Expected: FAIL (missing `pickId.ts`).

- [ ] **Step 3: Implement `pickId.ts`, `CadSceneController.ts`, `CadViewport.tsx`**

Key Three.js engineering details:
- **Camera & Controls (`+Z` up):** `camera.up.set(0, 0, 1)`, `OrbitControls` with smooth damping; `fitToBounds()` frames the active document's combined mesh AABB automatically when switching to a newly populated doc or clicking `Fit`, while preserving user camera pose during incremental parameter slider drags!
- **Real B-Rep Solids & Edges + Highlighting:**
  - Build `THREE.BufferGeometry` directly from `DecodedBodyMesh.positions`, `normals`, `indices`, and custom `aFaceId` (`Uint32Array` -> `Float32Array` or `Int32BufferAttribute`) for face highlight/picking.
  - Build `THREE.LineSegments` from `edgePositions` + `aEdgeId` for crisp real B-Rep edges (`#1e293b` default, `#00e5ff` selected, `#fbbf24` hover) with `polygonOffset` on solid faces (`polygonOffsetFactor: 1, polygonOffsetUnits: 1`) to eliminate Z-fighting.
  - Custom `ShaderMaterial` (or `onBeforeCompile` on `MeshStandardMaterial`) for solid faces: two-sided CAD steel shading, orange tint `#ff8c2a` on selected face IDs, subtle highlight on hovered face ID, warm coral `#e07a5f` on `!gl_FrontFacing` when section plane is active!
- **GPU Color-ID Offscreen Picking Pass:**
  - Dedicated `THREE.WebGLRenderTarget` (`RGBAFormat`, `NearestFilter`, no MSAA) rendered on demand at click / throttled hover (or 1-pixel/7×7 scissor viewport around cursor for sub-millisecond performance!).
  - Dedicated picking `ShaderMaterial` for faces (`isEdge = 0`) and edges (`isEdge = 1`, slight clip-space depth bias) that **shares the exact same `uSectionPlane` / `uSectionEnabled` discard logic** so clipped-away geometry cannot be picked!
  - Read `7×7` pixel block via `renderer.readRenderTargetPixels(...)` and feed into `samplePickWindow(...)`.
- Clean disposal of replaced `BufferGeometry` / `Material` / `WebGLRenderTarget` on mesh updates and component unmount (zero WebGL memory leaks).

- [ ] **Step 4: Run Vitest + TypeScript check to verify GREEN**

Run: `Set-Location "apps/viewport"; npm.cmd test -- --run; npx.cmd tsc --noEmit`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add apps/viewport
git commit -m "feat(m2): add Three.js +Z-up viewport, B-Rep edge rendering, GPU Color-ID picking, and section clipping"
```

---

### Task 5: Multi-Doc Tabs, Feature Tree, Rollback Bar, Parameter Sliders & Inspector UI (`apps/viewport`)

**Files:**
- Create: `apps/viewport/src/components/DocumentTabs.tsx`, `apps/viewport/src/components/FeatureTreePanel.tsx`, `apps/viewport/src/components/InspectorPanel.tsx`, `apps/viewport/src/components/StatusBar.tsx`
- Create: `apps/viewport/src/App.tsx`, `apps/viewport/src/main.tsx`, `apps/viewport/src/styles.css`

**Interfaces:**
- Consumes: `useViewportStore`, `DaemonWsClient`, `CadViewport` from Tasks 3–4.
- Produces: Complete Form C interactive React application (`npm.cmd run build` outputs production bundle to `apps/viewport/dist/`).

- [ ] **Step 1: Implement UI components (`DocumentTabs`, `FeatureTreePanel`, `InspectorPanel`, `StatusBar`) and `App.tsx` / `styles.css`**

Key UX requirements:
- **`DocumentTabs.tsx`:** Lists all open `docs` from Engine Daemon as clickable tabs (highlighting active subscribed `doc_id`, showing `doc_name` and `v{version}`), daemon connection dot (`Connected` / `Reconnecting`), Undo / Redo buttons, camera preset buttons (`Iso`, `Front`, `Top`, `Right`, `Fit`), Section Plane quick toggle.
- **`FeatureTreePanel.tsx`:** Renders ordered `features` with kind badges, evaluation status (`Ok`, `Suppressed`, `RolledBack`, `Error` with tooltip message), per-feature Suppress/Unsuppress toggle button, and an interactive **Rollback Bar** (clicking a feature's "Roll here" slot moves the rollback bar immediately below that feature via `set_rollback(id)`; clicking "Roll to end" sends `set_rollback(null)`).
- **`InspectorPanel.tsx`:**
  - **Parameters section:** Lists every entry in `params` with editable expression text box (commits on Enter/blur) AND a smooth range slider for numeric expressions (debounced `50ms` `set_param` over WS so dragging updates the 3D B-Rep interactively!).
  - **Section Plane section:** Enable switch, Axis selector (`X` / `Y` / `Z`), Flip direction button, continuous offset slider auto-bounded by the active model's bounding box.
  - **Active Selection section:** Lists selected `TopoInspectItem`s (short label, `Face`/`Edge`, surface/curve kind, area/length/radius/normal, `TopoRef` origin feature) + Clear Selection button, reflecting exact state exposed to AI via `viewport_get_selection`.
- **`StatusBar.tsx`:** Displays hovered face/edge live info, active `doc_id`, triangle & B-Rep edge counts, and daemon WebSocket URL.
- **Daemon URL discovery:** Reads `?daemon=ws://...`, then checks Tauri `invoke('get_daemon_url')` if running inside Tauri, falling back to `ws://127.0.0.1:8765/ws`.

- [ ] **Step 2: Run Vitest, TypeScript strict check, and production Vite build**

Run: `Set-Location "apps/viewport"; npm.cmd test -- --run; npx.cmd tsc --noEmit; npm.cmd run build`
Expected: Exit `0`, all Vitest tests pass, zero TypeScript errors, and `apps/viewport/dist/index.html` + JS/CSS bundles are generated cleanly.

- [ ] **Step 3: Commit**

```bash
git add apps/viewport
git commit -m "feat(m2): add multi-doc tabs, feature tree, rollback bar, parameter sliders, and inspector UI"
```

---

### Task 6: Tauri v2 Desktop Shell & End-to-End M2 Acceptance Verification (`apps/viewport/src-tauri` + `cad-mcp`)

**Files:**
- Modify: `Cargo.toml` (add `exclude = ["apps/viewport/src-tauri"]` to `[workspace]`)
- Create: `apps/viewport/src-tauri/Cargo.toml`, `apps/viewport/src-tauri/build.rs`, `apps/viewport/src-tauri/tauri.conf.json`, `apps/viewport/src-tauri/capabilities/default.json`, `apps/viewport/src-tauri/src/lib.rs`, `apps/viewport/src-tauri/src/main.rs`
- Create: `crates/cad-mcp/tests/m2_viewport_e2e.rs`
- Create: `scripts/dev-viewport.ps1`

**Interfaces:**
- Consumes: `apps/viewport/dist` (Task 5), `cad_mcp::serve_http` (`/mcp` + `/ws` + `/health`, Task 2), `cad_doc::DocRegistry` (Task 1).
- Produces:
  - Standalone Tauri v2 desktop application crate `apps/viewport/src-tauri` exposing `#[tauri::command] fn get_daemon_url() -> String` (reads `CAD_DAEMON_ADDR`, default `127.0.0.1:8765`, returns `ws://<addr>/ws`).
  - `scripts/dev-viewport.ps1`: starts `cad-cli daemon` (if not already healthy) and launches `apps/viewport` in dev mode.
  - Full M2 acceptance test suite `crates/cad-mcp/tests/m2_viewport_e2e.rs`.

- [ ] **Step 1: Write failing M2 acceptance test in `crates/cad-mcp/tests/m2_viewport_e2e.rs`**

Assert the exact **M2 Acceptance Criteria**:
1. Start Engine Daemon (`serve_http` on `127.0.0.1:0` with `/mcp`, `/ws`, `/health`).
2. **Concurrent MCP + WS Viewport <100ms Refresh & Multi-Doc Tab Switching:**
   - AI MCP Session A creates `doc_a` and builds a parametric `60×40×20` block via `tx_apply`.
   - AI MCP Session B creates `doc_b` and builds a `30×30×15` block.
   - Viewport WS client connects, sees both `doc_a` and `doc_b` in `docs_list`, subscribes to `doc_a`, decodes `CMESH1` binary mesh.
   - AI MCP Session A updates `param_set("width", "90")` → measure elapsed wall-clock latency from MCP request completion to viewport receiving the updated `doc_state` + `CMESH1` binary frame: assert `< 100 ms` (after warmup) and verify updated bounding box X extent is `90 mm`!
   - Switch viewport tab (`subscribe(doc_b)` ↔ `subscribe(doc_a)`) and verify clean doc isolation.
3. **Human-in-the-Loop Pick → MCP `viewport_get_selection` → `Chamfer` Closed Loop:**
   - Viewport decodes `doc_a`'s `CMESH1` binary frame, inspects `edge_ids`, picks a top convex edge `k` via WS `{"type":"pick","doc_id":doc_a,"body":"body_0","kind":"Edge","index":k,"append":false,"hover":false}`.
   - AI MCP Session A calls `viewport_get_selection` (using its bound `session_doc_id`) → receives the exact `TopoRef` for edge `k`.
   - AI MCP Session A calls `feature_add(Chamfer { edges: [TopoSelector::ByRef(selected_ref)], distance1: 2.0 })` → succeeds, volume decreases analytically, and Viewport receives the updated chamfered `CMESH1` binary mesh (`face_count == 7`)!
4. **Viewport Parameter Edit & Rollback Reflected Back in MCP:**
   - Viewport sends `set_param("width", "100")` and `set_rollback(base_extrude_id)` → MCP `inspect_tree` immediately reflects both changes.

- [ ] **Step 2: Scaffold `apps/viewport/src-tauri` & exclude from root `Cargo.toml`**

- Add `exclude = ["apps/viewport/src-tauri"]` to root `Cargo.toml` (**Review Focus #5**).
- Create minimal, clean Tauri v2 crate (`tauri = "2"`, `tauri-build = "2"`, `serde`, `serde_json`), with `tauri.conf.json` pointing `frontendDist` to `../dist` and `devUrl` to `http://127.0.0.1:5173`, plus `capabilities/default.json` and `scripts/dev-viewport.ps1`.
- Fetch Tauri crate deps via single isolated `cargo fetch --manifest-path apps/viewport/src-tauri/Cargo.toml` (`BypassSandbox: true`), then verify `cargo check --manifest-path apps/viewport/src-tauri/Cargo.toml --offline` inside the sandbox!

- [ ] **Step 3: Run full M2 Verification Gate**

Run all checks:
1. Headless Rust workspace gate (zero Tauri crates pulled):
   `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo fmt --check; cargo clippy --workspace --all-targets --offline -- -D warnings; cargo test --workspace --offline"`
2. Frontend Vitest + TypeScript + Vite build:
   `Set-Location "apps/viewport"; npm.cmd test -- --run; npx.cmd tsc --noEmit; npm.cmd run build`
3. Tauri v2 desktop shell check:
   `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo check --manifest-path apps/viewport/src-tauri/Cargo.toml --offline"`
Expected: All exit `0` with zero warnings and zero failures!

- [ ] **Step 4: Commit**

```bash
git add Cargo.toml apps/viewport/src-tauri crates/cad-mcp/tests/m2_viewport_e2e.rs scripts/dev-viewport.ps1
git commit -m "feat(m2): add Tauri v2 desktop shell and M2 viewport-MCP closed-loop acceptance tests"
```

---

## Verification Summary (M2 Gate)

Before declaring M2 complete, all three gates must exit `0`:
1. `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo fmt --check; cargo clippy --workspace --all-targets --offline -- -D warnings; cargo test --workspace --offline"`
2. `Set-Location "apps/viewport"; npm.cmd test -- --run; npx.cmd tsc --noEmit; npm.cmd run build`
3. `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo check --manifest-path apps/viewport/src-tauri/Cargo.toml --offline"`
