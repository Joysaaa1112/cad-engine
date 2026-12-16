# M1: Core Parametric Engine MVP + Multi-Session Headless MCP Loop Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build the M1 parametric 3D CAD engine MVP (`cad-types`, `cad-kernel-occt`, `cad-sketch`, `cad-tnp`, `cad-feature`, `cad-doc`, `cad-render`) and full multi-session headless MCP loop (`cad-mcp` Engine Daemon + `stdio` proxy + `cad-cli`), enabling concurrent AI sessions to build, edit, inspect, export, and visually self-check parametric B-Rep parts with persistent TNP references.

**Architecture:** Extends the M0 Cargo workspace along the spec's strict one-way crate DAG: `cad-types` → `cad-kernel-occt` (thin C++20 `cxx` shim over OCCT 8.0.2) → `cad-sketch` (`libslvs` 2D solver + planar arrangement profile extractor) & `cad-tnp` (4-layer OriginTag + History + Split disambiguation + GeomSignature + Semantic Selector pinning) → `cad-feature` (Datum planes, expression evaluator, DAG rebuild, LRU snapshot cache) → `cad-doc` (C→A Iron Law Command/Query boundary, per-`doc_id` `DocActor`, atomic `tx_apply` rollback, `.scadproj`, STEP/STL/GLB export) → `cad-render` (headless `wgpu` offscreen renderer with TNP label overlay) + `cad-mcp` / `cad-cli` (Engine Daemon `/mcp` + `/health`, `stdio`→HTTP auto-spawning proxy, per-session `session_doc_id`).

**Tech Stack:** Rust (`1.100+`, `x86_64-pc-windows-msvc`), MSVC + CMake, OCCT `8.0.2` dynamic DLLs (`conda-forge` `cad-engine-deps`), `cxx` / `cxx-build`, `slvs 0.6`, `wgpu 24`, `glam 0.29`, `bytemuck`, `png`, `base64`, `rmcp 3.15`, `axum 0.8`, `reqwest 0.13`, `tokio`, `dashmap`, `clap 4.6`, `serde`, `schemars`.

**Spec:** [docs/superpowers/specs/2026-12-15-cad-engine-design.md](file:///C:/Users/joysa/.gemini/antigravity/scratch/cad-engine/docs/superpowers/specs/2026-12-15-cad-engine-design.md)

## Global Constraints

- **Target OS:** Windows 10/11 x86_64 primary; all Rust and C++ core logic remains cross-platform (no Win32 APIs in core crates).
- **Units:** Canonical internal units `mm` and `rad`; MCP JSON boundary uses `mm` and `deg` with `cad_types::deg_to_rad` / `rad_to_deg` conversion at the `cad-doc` / `cad-mcp` boundary.
- **Geometric tolerance:** Linear `1e-6 mm` (`LINEAR_TOLERANCE_MM`), angular `1e-9 rad` (`ANGULAR_TOLERANCE_RAD`); OCCT boolean fuzzy tolerance `1e-5 mm`.
- **OCCT 8.0.2 compatibility & dynamic linking:** Link dynamically via `scripts/env.ps1` (`OCCT_PREFIX`). In C++20 shim code, use `opencascade::handle<T>`, `NCollection_IndexedMap<TopoDS_Shape, TopTools_ShapeMapHasher>`, and `SHIM_TRY_BEGIN` / `SHIM_TRY_END(status)` (which handles `OCC_VERSION_HEX >= 0x080000` `Standard_Failure::what()`). Never allow C++ exceptions to cross FFI.
- **C → A Decoupling Iron Law:** All document mutations, transactions, undo/redo, topology queries, and active selections MUST pass through `cad-doc`'s typed `DocCommand` / `DocQuery` API. `cad-mcp` and `cad-cli` MUST NOT contain geometry, constraint, TNP, or feature-tree logic.
- **Solver abstraction:** Keep `libslvs` isolated behind `cad_sketch::SketchSolver` trait.
- **Multi-document isolation & concurrency:** `DocRegistry` isolates state per `DocId`. Writes to the same `doc_id` serialize inside its `DocActor`; writes across distinct `doc_id`s run concurrently on blocking worker threads; read queries access immutable `Arc<EvaluatedDocSnapshot>` lock-free.
- **`stdio` MCP hygiene:** NEVER write logs, OCCT messages, or proxy diagnostics to `stdout` in `stdio` mode; route all `tracing` and OCCT `Message_PrinterOStream` strictly to `stderr`.
- **PowerShell test invocation:** Always load the toolchain via `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test ..."` because Windows PowerShell execution policy blocks direct dot-sourcing without `-ExecutionPolicy Bypass`.

## Review Focus

1. **Upstream dimension change shifts edge coordinates under a downstream fillet** → Semantic selector must pin to a persistent TNP `TopoRef` on first build; changing `width` from `60 mm` to `90 mm` must re-resolve the exact moved edge and rebuild the fillet with the exact expected volume delta (**pinned in Task 4, Task 5, and Task 8 tests**).
2. **Atomic `tx_apply` fails mid-batch** (e.g., step 3 uses an invalid fillet radius or broken reference) → Must roll back steps 1 and 2 completely so `PartTree`, `ParamTable`, `Undo` stack, and `EvaluatedDocSnapshot` remain identical to pre-transaction state, returning `DocError::TransactionFailed` with the failing `step_index` (**pinned in Task 6 and Task 8 tests**).
3. **Upstream cut deletes an entire edge referenced by a downstream fillet** → TNP must fail loud with `DocError::BrokenReference` carrying the missing `TopoRef` and ranked `candidate_alternatives`, NEVER silently filleting a random neighbor edge (**pinned in Task 4 and Task 5 tests**).
4. **Headless `wgpu` rendering without a hardware GPU** (CI, RDP, or sandboxed environments) → `HeadlessRenderer` must automatically fall back to a software adapter (`force_fallback_adapter: true` / Windows WARP) and still emit valid, non-blank PNG bytes with TNP label overlays (**pinned in Task 7 tests**).
5. **Concurrent multi-session MCP access & `stdio` proxy framing** → Two parallel MCP clients building different parts through the shared Daemon must maintain independent `session_doc_id` bindings and isolated document state, and `cad-cli serve --stdio` proxy must emit strictly valid newline-delimited JSON-RPC frames on `stdout` (**pinned in Task 8 tests**).

---

## File Structure

| Path | Responsibility | Task |
| :--- | :--- | :--- |
| `Cargo.toml` | Add workspace members `cad-tnp`, `cad-feature`, `cad-doc`, `cad-render` and shared deps | Tasks 4–7 |
| `crates/cad-types/src/lib.rs` | Export IDs (`PartId`, `FeatureId`, `ProfileId`), `Plane3D`, profile, TNP, error, history, render types | Task 1 |
| `crates/cad-types/src/geom.rs` | `Plane3D` frame math (`xy`/`xz`/`yz`/`offset`/`from_origin_normal`/`to_world_2d`/`project_to_2d`), `MassProperties`, `DistanceResult` | Task 1 |
| `crates/cad-types/src/profile.rs` | `ProfileCurve2D`, `ProfileLoop2D`, `Profile2D` shared between `cad-sketch` and `cad-kernel-occt` | Task 1 |
| `crates/cad-types/src/tnp.rs` | `TopoKind`, `SurfaceKind`, `CurveKind`, `DihedralKind`, `GeomSignature`, `TopoRole`, `HistoryStep`, `TopoName`, `TopoRef`, `TopoRefCandidate`, `SemanticSelector`, `TopoSelector` | Task 1 |
| `crates/cad-types/src/render.rs` | `ViewPreset`, `SectionPlane`, `OverlayLabel3D`, `RenderRequest` | Task 1 |
| `crates/cad-types/src/history.rs` | Extend `HistoryReport` with backward-compatible `EdgeHistoryEntry` (`#[serde(default)]`) | Task 1 |
| `crates/cad-types/src/error.rs` | Expand `KernelErrorCode`, add `BrokenReferenceDiagnostic` and `DocError` | Task 1 |
| `crates/cad-types/tests/types_tests.rs` | Frame math, `TopoName::stable_hash`, `DocError` serde, and invariant tests | Task 1 |
| `cpp/occt-shim/include/shim_ops.hpp` | C++ declarations for 2D profile extrude, revolve, boolean, selective fillet, chamfer | Task 2 |
| `cpp/occt-shim/src/shim_ops.cpp` | OCCT 8.0.2 implementation of wire/face builder, `MakePrism`, `MakeRevol`, `Fuse/Cut/Common`, selective `MakeFillet`/`MakeChamfer`, origin & edge history extraction | Task 2 |
| `cpp/occt-shim/include/shim_topology.hpp` | C++ declarations for topology inspection, mass properties, min-distance measurement | Task 2 |
| `cpp/occt-shim/src/shim_topology.cpp` | OCCT `BRepAdaptor_Surface`/`Curve`, outward normals, dihedral convexity, `BRepGProp`, `BRepExtrema_DistShapeShape` | Task 2 |
| `crates/cad-kernel-occt/build.rs` | Compile `shim_ops.cpp` and `shim_topology.cpp`, link `TKOffset`/`TKFeat` if present | Task 2 |
| `crates/cad-kernel-occt/src/ffi.rs` | `#[cxx::bridge]` structs and extern declarations for M1 operations and topology inspection | Task 2 |
| `crates/cad-kernel-occt/src/lib.rs` | Safe Rust wrappers (`extrude_profile`, `revolve_profile`, `boolean_op`, `fillet_edges`, `chamfer_edges`, `inspect_topology`, `mass_properties`, `measure_distance`) | Task 2 |
| `crates/cad-kernel-occt/tests/m1_kernel_ops.rs` | Extrude with hole, revolve, boolean cut/fuse, selective fillet/chamfer, topology inspection, FFI error isolation tests | Task 2 |
| `crates/cad-sketch/src/model.rs` | Expand `SketchEntity` (`construction`, `Arc`), `SketchConstraint` (full M1 set + `DimValue`), `SketchMacro` expansion | Task 3 |
| `crates/cad-sketch/src/solver.rs` | Update `SketchSolver::solve(&self, sketch, params)` & `SketchSolveReport` (`solved_radii`) | Task 3 |
| `crates/cad-sketch/src/slvs_backend.rs` | Full M1 `libslvs` constraint/entity translation & solved radius extraction | Task 3 |
| `crates/cad-sketch/src/profile.rs` | 2D planar arrangement (intersections + splitting + DCEL minimal loops + outer/hole nesting + stable `ProfileId`) | Task 3 |
| `crates/cad-sketch/tests/m1_sketch_profiles.rs` | Full constraint set, macros, nested hole profile extraction, stable `ProfileId` across resize, overconstrained diagnostics | Task 3 |
| `crates/cad-tnp/Cargo.toml` | Crate manifest (`cad-types`, `cad-kernel-occt`, `serde`, `serde_json`) | Task 4 |
| `crates/cad-tnp/src/topo_map.rs` | `TopoMap` face/edge bidirectional registry & canonical `DerivedEdge` naming from adjacent face hashes | Task 4 |
| `crates/cad-tnp/src/propagate.rs` | `build_extrude_topo_map`, `build_revolve_topo_map`, `build_imported_topo_map`, `propagate_history` (1→1, 1→N split, N→1 merge, generated fillet/chamfer/boolean faces) | Task 4 |
| `crates/cad-tnp/src/resolve.rs` | `resolve_ref` (strict fail-loud + candidate ranking) & `resolve_and_pin_selector` | Task 4 |
| `crates/cad-tnp/tests/tnp_resilience.rs` | Resize-preserves-fillet-edge, split-face disambiguation, fail-loud deleted-edge diagnostics, semantic selector pinning tests | Task 4 |
| `crates/cad-feature/Cargo.toml` | Crate manifest (`cad-types`, `cad-kernel-occt`, `cad-sketch`, `cad-tnp`, `serde`, `lru`) | Task 5 |
| `crates/cad-feature/src/expr.rs` | Recursive-descent math expression evaluator (`+ - * / () pi sin cos tan sqrt abs min max`) & `ParamTable` with cycle detection | Task 5 |
| `crates/cad-feature/src/model.rs` | `DatumPlaneSpec`, `SketchSupport`, `FeatureKind`, `FeatureNode`, `PartTree`, `ExprOrVal` | Task 5 |
| `crates/cad-feature/src/rebuild.rs` | Content hashing, bounded `FeatureSnapshotCache`, incremental DAG rebuild, auto-pinning of `TopoSelector`, `EvaluatedPart` | Task 5 |
| `crates/cad-feature/tests/feature_tree_tests.rs` | Expression eval & cycle error, boss+cut+fillet parametric rebuild, cache hits, rollback bar, suppress, fail-loud broken ref tests | Task 5 |
| `crates/cad-doc/Cargo.toml` | Crate manifest (`cad-types`, `cad-kernel-occt`, `cad-sketch`, `cad-tnp`, `cad-feature`, `tokio`, `dashmap`, `serde`, `serde_json`) | Task 6 |
| `crates/cad-doc/src/project.rs` | `ProjectFile` v1.0 schema, atomic `.scadproj` save/load | Task 6 |
| `crates/cad-doc/src/export.rs` | `ExportFormat`, binary/ASCII STL & glTF 2.0 `.glb` exporters from `TessellatedMesh`, STEP export bridge | Task 6 |
| `crates/cad-doc/src/commands.rs` | `DocCommand`, `DocQuery`, `MeasureQuery`, `CommandOutcome`, `TxOutcome`, `QueryResult` | Task 6 |
| `crates/cad-doc/src/actor.rs` | Per-document `DocActor`, serialized writes, atomic `execute_tx` rollback, per-doc `Undo`/`Redo`, lock-free `EvaluatedDocSnapshot` | Task 6 |
| `crates/cad-doc/src/registry.rs` | Multi-document `DocRegistry` (`create_doc`, `open_doc`, `save_doc`, `close_doc`, `list_docs`, `execute`, `execute_tx`, `query`, `export_doc`) | Task 6 |
| `crates/cad-doc/tests/doc_actor_tests.rs` | Concurrent multi-doc isolation, atomic tx rollback, undo/redo, `.scadproj` roundtrip, STEP/STL/GLB export validation tests | Task 6 |
| `crates/cad-render/Cargo.toml` | Crate manifest (`cad-types`, `wgpu 24`, `glam 0.29`, `bytemuck`, `png 0.17`, `pollster`) | Task 7 |
| `crates/cad-render/src/shaders.wgsl` | Solid Blinn-Phong + highlight + section-plane clip shader and B-Rep edge line shader | Task 7 |
| `crates/cad-render/src/overlay.rs` | Camera projection, screen-space label de-overlap, 5×7 bitmap ASCII badge rasterizer | Task 7 |
| `crates/cad-render/src/renderer.rs` | `HeadlessRenderer` (GPU with automatic software WARP fallback), camera auto-framing, `render_mesh` → PNG | Task 7 |
| `crates/cad-render/tests/headless_render_tests.rs` | Iso/preset PNG render, section plane visual difference, TNP overlay badge rendering, software fallback test | Task 7 |
| `crates/cad-mcp/Cargo.toml` | Replace `cad-kernel-occt` direct usage with `cad-doc`, `cad-render`, `base64`, `reqwest` | Task 8 |
| `crates/cad-mcp/src/tools.rs` | Full M1 `CadMcpServer` (`doc_*`, `tx_apply`, `param_set`, `rollback_set`, `sketch_upsert`, `feature_*`, `inspect_*`, `measure`, `render_view`, `viewport_get_selection`) + per-session `session_doc_id` | Task 8 |
| `crates/cad-mcp/src/http.rs` | Engine Daemon router (`/mcp` + `/health`) bound to shared `DocRegistry` + `HeadlessRenderer` | Task 8 |
| `crates/cad-mcp/src/proxy.rs` | Lightweight `stdio` ↔ Streamable HTTP proxy + daemon health probe & detached auto-spawn | Task 8 |
| `crates/cad-cli/src/main.rs` | Subcommands `daemon`, `serve --stdio [--isolated] [--addr]`, `serve --http [--addr]`, `export`, `render`, `inspect` | Task 8 |
| `crates/cad-mcp/tests/m1_e2e_acceptance.rs` | Full M1 acceptance suite: 2 concurrent sessions, resize TNP stability, tx rollback, `render_view` PNG, `.scadproj` + STEP/STL/GLB | Task 8 |
| `crates/cad-cli/tests/cli_stdio_proxy.rs` | Subprocess `cad-cli serve --stdio` proxy & `--isolated` JSON-RPC framing hygiene + shared daemon multi-client test | Task 8 |

---

### Task 1: Core Shared Types Expansion (`cad-types`)

**Files:**
- Modify: `crates/cad-types/src/lib.rs`, `crates/cad-types/src/history.rs`, `crates/cad-types/src/error.rs`
- Create: `crates/cad-types/src/geom.rs`, `crates/cad-types/src/profile.rs`, `crates/cad-types/src/tnp.rs`, `crates/cad-types/src/render.rs`
- Modify: `crates/cad-types/tests/types_tests.rs`

**Interfaces:**
- Consumes: Existing `cad_types::{DocId, LINEAR_TOLERANCE_MM, ANGULAR_TOLERANCE_RAD, deg_to_rad, rad_to_deg, KernelError, KernelErrorCode, HistoryKind, HistoryEntry, HistoryReport, TessellatedMesh}`.
- Produces:
  - IDs: `PartId(pub String)`, `FeatureId(pub String)`, `ProfileId(pub String)` (with `new_v4()`, `Display`, `AsRef<str>`, `PartialEq`, `Eq`, `Hash`, `PartialOrd`, `Ord`, `Serialize`, `Deserialize`, `JsonSchema`).
  - Geometry: `Plane3D { origin: [f64; 3], x_axis: [f64; 3], y_axis: [f64; 3], normal: [f64; 3] }` (`xy()`, `xz()`, `yz()`, `offset(f64)`, `from_origin_normal([f64; 3], [f64; 3], Option<[f64; 3]>) -> Result<Plane3D, KernelError>`, `to_world_2d(f64, f64) -> [f64; 3]`, `project_to_2d([f64; 3]) -> [f64; 2]`), `MassProperties { volume_mm3, surface_area_mm2, centroid: [f64; 3], bbox_min: [f64; 3], bbox_max: [f64; 3] }`, `DistanceResult { distance_mm: f64, point_a: [f64; 3], point_b: [f64; 3] }`.
  - Profiles: `ProfileCurve2D` (`Line { p0: [f64; 2], p1: [f64; 2], entity_id: u32, seg_idx: u32 }`, `Circle { center: [f64; 2], radius: f64, entity_id: u32, seg_idx: u32 }`, `Arc { center: [f64; 2], radius: f64, start_angle: f64, end_angle: f64, ccw: bool, entity_id: u32, seg_idx: u32 }`), `ProfileLoop2D { curves: Vec<ProfileCurve2D> }`, `Profile2D { outer: ProfileLoop2D, holes: Vec<ProfileLoop2D> }`.
  - TNP: `TopoKind`, `SurfaceKind`, `CurveKind`, `DihedralKind`, `GeomSignature`, `TopoRole`, `HistoryOpKind`, `HistoryStep`, `TopoName` (`stable_hash(&self) -> u64`, `short_label(&self) -> String`), `TopoRef`, `TopoRefCandidate`, `AxisDirection` (`PosX`/`NegX`/`PosY`/`NegY`/`PosZ`/`NegZ`/`Custom([f64; 3])`), `RankOrder` (`Min`/`Max`), `SemanticSelector`, `TopoSelector`.
  - History: `EdgeHistoryEntry { kind: HistoryKind, source_edge_index: u32, target_edge_indices: Vec<u32>, generated_face_indices: Vec<u32> }` added as `#[serde(default)] pub edge_entries: Vec<EdgeHistoryEntry>` on `HistoryReport`.
  - Errors: `BrokenReferenceDiagnostic`, `DocError`.
  - Render: `ViewPreset`, `SectionPlane`, `OverlayLabel3D`, `RenderRequest`.

- [ ] **Step 1: Write failing tests in `crates/cad-types/tests/types_tests.rs`**

Add tests asserting:
- `test_plane3d_frames_and_projection`: `Plane3D::xy().offset(15.0).to_world_2d(3.0, 4.0)` equals `[3.0, 4.0, 15.0]` within `1e-9`; `Plane3D::from_origin_normal([0.0, 0.0, 0.0], [0.0, 0.0, 0.0], None)` returns `Err(KernelError)` with `KernelErrorCode::InvalidInput`; `project_to_2d(plane.to_world_2d(u, v))` round-trips `[u, v]` within `1e-9` for `xy()`, `xz()`, `yz()`, and a tilted `[1.0, 1.0, 1.0]` normal plane.
- `test_topo_name_stable_hash_deterministic`: two identically constructed `TopoName` values produce identical non-zero `stable_hash()` values across calls (using FNV-1a 64-bit, NOT `DefaultHasher` which is randomized per process!), while changing `disambiguator` or `role` changes the hash.
- `test_history_report_backward_compatible_json`: deserializing an M0 JSON object `{"entries": []}` without `edge_entries` succeeds with `edge_entries.is_empty()`.
- `test_topo_selector_and_doc_error_serde_roundtrip`: `TopoSelector::Semantic(...)` and `DocError::TransactionFailed { step_index: 2, ... }` serialize and deserialize cleanly and generate valid `schemars::schema_for!` JSON schemas.

- [ ] **Step 2: Run test to verify it fails**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test -p cad-types"`
Expected: FAIL with missing modules/types (`Plane3D`, `TopoName`, `DocError`, etc.).

- [ ] **Step 3: Implement `geom.rs`, `profile.rs`, `tnp.rs`, `render.rs`, and update `history.rs`, `error.rs`, `lib.rs`**

Key implementation rules:
- `TopoName::stable_hash()` MUST use deterministic 64-bit FNV-1a (`offset_basis = 0xcbf29ce484222325`, `prime = 0x100000001b3`) over canonical fields so hashes persist identically across restarts and `.scadproj` reloads.
- `Plane3D::xy()` has `normal = [0, 0, 1], x = [1, 0, 0], y = [0, 1, 0]`; `Plane3D::xz()` (Front) has `normal = [0, -1, 0], x = [1, 0, 0], y = [0, 0, 1]`; `Plane3D::yz()` (Right) has `normal = [1, 0, 0], x = [0, 1, 0], y = [0, 0, 1]` (all right-handed: `x × y == normal`).
- `GeomSignature::to_quantized_hash()` quantizes coordinates/areas to `1e-3 mm` buckets for deterministic imported-shape identity.

- [ ] **Step 4: Run tests to verify they pass**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test -p cad-types"`
Expected: PASS (all existing M0 + new M1 `cad-types` tests pass).

- [ ] **Step 5: Commit**

```bash
git add crates/cad-types
git commit -m "feat(m1): expand cad-types with Plane3D, Profile2D, TNP, DocError, and render types"
```

---

### Task 2: OCCT 8.0.2 Modeling Operations & Topology Inspection (`cpp/occt-shim` + `cad-kernel-occt`)

**Files:**
- Create: `cpp/occt-shim/include/shim_ops.hpp`, `cpp/occt-shim/src/shim_ops.cpp`, `cpp/occt-shim/include/shim_topology.hpp`, `cpp/occt-shim/src/shim_topology.cpp`
- Modify: `crates/cad-kernel-occt/build.rs`, `crates/cad-kernel-occt/src/ffi.rs`, `crates/cad-kernel-occt/src/lib.rs`
- Create: `crates/cad-kernel-occt/tests/m1_kernel_ops.rs`

**Interfaces:**
- Consumes: `cad_types::{Plane3D, Profile2D, ProfileLoop2D, ProfileCurve2D, HistoryReport, HistoryEntry, EdgeHistoryEntry, HistoryKind, SurfaceKind, CurveKind, DihedralKind, MassProperties, DistanceResult, KernelError, KernelErrorCode, LINEAR_TOLERANCE_MM}`.
- Produces:
  - `cad_kernel_occt::BooleanOp { Fuse, Cut, Common }`
  - `cad_kernel_occt::FaceOriginTag { TopCap, BottomCap, Side { entity_id: u32, seg_idx: u32 }, RevolveStartCap, RevolveEndCap, RevolveSide { entity_id: u32, seg_idx: u32 } }`
  - `cad_kernel_occt::OriginFaceEntry { face_index: u32, tag: FaceOriginTag }`
  - `cad_kernel_occt::FaceGeomInfo { face_index: u32, surface_kind: SurfaceKind, normal_or_axis: [f64; 3], has_normal_or_axis: bool, centroid: [f64; 3], area: f64, radius: Option<f64>, bbox_min: [f64; 3], bbox_max: [f64; 3] }`
  - `cad_kernel_occt::EdgeGeomInfo { edge_index: u32, curve_kind: CurveKind, direction_or_axis: [f64; 3], has_direction: bool, midpoint: [f64; 3], length: f64, radius: Option<f64>, bbox_min: [f64; 3], bbox_max: [f64; 3], dihedral: DihedralKind, adjacent_faces: Vec<u32> }`
  - `cad_kernel_occt::ShapeTopologyInfo { faces: Vec<FaceGeomInfo>, edges: Vec<EdgeGeomInfo> }`
  - Methods on `OcctShape`:
    - `extrude_profile(plane: &Plane3D, profile: &Profile2D, depth: f64, symmetric: bool, flip_direction: bool) -> Result<(Self, Vec<OriginFaceEntry>), KernelError>`
    - `revolve_profile(plane: &Plane3D, profile: &Profile2D, axis_origin: [f64; 3], axis_dir: [f64; 3], angle_rad: f64) -> Result<(Self, Vec<OriginFaceEntry>), KernelError>`
    - `boolean_op(&self, tool: &Self, op: BooleanOp) -> Result<(Self, HistoryReport, HistoryReport), KernelError>` (returns `(result, base_history, tool_history)`)
    - `fillet_edges(&self, edge_indices: &[u32], radius: f64) -> Result<(Self, HistoryReport), KernelError>`
    - `chamfer_edges(&self, edge_indices: &[u32], dist1: f64, dist2: f64) -> Result<(Self, HistoryReport), KernelError>`
    - `inspect_topology(&self) -> Result<ShapeTopologyInfo, KernelError>`
    - `mass_properties(&self) -> Result<MassProperties, KernelError>`
    - `measure_distance(&self, kind_a: TopoKind, idx_a: u32, kind_b: TopoKind, idx_b: u32) -> Result<DistanceResult, KernelError>`

- [ ] **Step 1: Write failing tests in `crates/cad-kernel-occt/tests/m1_kernel_ops.rs`**

Write tests asserting:
- `test_extrude_profile_with_hole_and_origin_tags`: 40×30 mm outer rectangle with a Ø10 mm center circle hole extruded 20 mm along `Plane3D::xy()` → volume equals `(40*30 - pi*25) * 20` within `1e-2 mm³`, `face_count == 7`, origin tags contain `TopCap`, `BottomCap`, 4 `Side` tags, and 1 cylindrical hole `Side` tag.
- `test_revolve_profile_full_and_partial`: rectangular profile `[10..20] × [0..15]` revolved `2*pi` around Y axis produces hollow cylinder volume `pi * (20² - 10²) * 15` within `1e-1 mm³`; partial `pi/2` revolve includes `RevolveStartCap` and `RevolveEndCap`.
- `test_boolean_cut_and_fuse_histories`: fusing a boss onto a box and cutting a through-cylinder out of it produce accurate volumes and non-empty `base_history` + `tool_history` with in-bounds face indices.
- `test_selective_fillet_and_chamfer_with_edge_history`: given a `40×30×20` extruded box, inspect topology to find only the 4 top edges (`midpoint[2] > 19.9`, `dihedral == Convex`), call `fillet_edges(&top_edges, 2.0)` → only those 4 edges are filleted (`face_count == 10` for 6 original + 4 fillet faces, NOT 26), and `HistoryReport.edge_entries` records `Generated` face indices for each filleted edge; repeat with `chamfer_edges(&top_edges, 1.5, 1.5)` and verify `face_count == 10`.
- `test_inspect_topology_and_measure_distance`: on a `40×30×20` box, top face has `SurfaceKind::Plane`, outward normal `[0, 0, 1]`, area `1200.0`; `measure_distance` between bottom face and top face returns `20.0 ± 1e-4 mm`.
- `test_ffi_error_isolation_for_new_ops`: zero-depth extrude, out-of-range edge index in `fillet_edges`, and excessive chamfer distance return `Err(KernelError)` without aborting.

- [ ] **Step 2: Run test to verify it fails**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test -p cad-kernel-occt --test m1_kernel_ops"`
Expected: FAIL with missing types/methods.

- [ ] **Step 3: Implement `shim_ops.{hpp,cpp}`, `shim_topology.{hpp,cpp}`, update `build.rs`, `ffi.rs`, and `lib.rs`**

Critical OCCT 8.0.2 implementation details:
- **Profile wire & planar face builder** (`build_planar_face` helper in `shim_ops.cpp`): build `gp_Ax3(origin, normal, x_axis)`. Convert each `ProfileCurve2D` to a 3D `TopoDS_Edge` (`GC_MakeSegment` / `gp_Circ` / `GC_MakeArcOfCircle` respecting `ccw`), preserving `(edge, entity_id, seg_idx)` pairs. Assemble outer wire via `BRepBuilderAPI_MakeWire`, build `BRepBuilderAPI_MakeFace(gp_Pln(ax3), outer_wire, true)`, ensure outer face normal aligns with `+plane.normal` (`if (face.Orientation() == TopAbs_REVERSED) face.Reverse()`), then for each hole wire build a reversed inner wire and call `face_builder.Add(hole_wire)`, followed by `ShapeFix_Face` if `!BRepCheck_Analyzer(face).IsValid()`.
- **Extrude origin tracking**: If `symmetric`, translate input face by `-0.5 * depth * dir` before `BRepPrimAPI_MakePrism(face, depth * dir, true)`. Map `prism.FirstShape()` → `BottomCap`, `prism.LastShape()` → `TopCap`, and for each tagged input wire edge `E`, map every face in `prism.Generated(E)` → `Side { entity_id, seg_idx }`.
- **Revolve origin tracking**: `BRepPrimAPI_MakeRevol(face, gp_Ax1(axis_origin, axis_dir), angle_rad, true)`. For `angle_rad < 2*pi - 1e-6`, map `revol.FirstShape()` → `RevolveStartCap` and `revol.LastShape()` → `RevolveEndCap`; for each tagged wire edge `E`, map `revol.Generated(E)` → `RevolveSide`.
- **Boolean ops**: `BRepAlgoAPI_Fuse` / `BRepAlgoAPI_Cut` / `BRepAlgoAPI_Common` with `op.SetFuzzyValue(1e-5)` and `op.Build()`. Extract `base_history` against `base` face map and `tool_history` against `tool` face map.
- **Selective fillet & chamfer**: Build `TopExp::MapShapes(input, TopAbs_EDGE, edge_map)` (1-based OCCT → 0-based Rust). Validate every requested index `< edge_map.Extent()`. For chamfer: when `|dist1 - dist2| < 1e-9`, call `chamfer.Add(dist1, edge)`; otherwise find an adjacent face via `TopExp::MapShapesAndAncestors(input, TopAbs_EDGE, TopAbs_FACE, ancestors)` and call `chamfer.Add(dist1, dist2, edge, first_adj_face)`. Populate both face `Modified`/`Deleted` entries AND `edge_entries` (`Generated(edge)` → resulting fillet/chamfer face indices).
- **Outward face normal & dihedral convexity** (`shim_topology.cpp`): Evaluate surface derivatives `(D1U, D1V)` at `(u_mid, v_mid)` (inside face UV bounds via `BRepTools::UVBounds`), compute `n = D1U × D1V`, flip if `face.Orientation() == TopAbs_REVERSED`. For an edge shared by two faces `F1, F2`, take the edge tangent `t` oriented along `F1`'s wire traversal (so `n1 × t` points into `F1`'s interior); then `dot(n2, n1 × t)` determines `Convex` vs `Concave` (within angular tolerance `1e-3 rad` → `Smooth`; 1 adjacent face → `Boundary`).
- Update `crates/cad-kernel-occt/build.rs` to add `rerun-if-changed` and `.file(...)` for `shim_ops.cpp` and `shim_topology.cpp`, and include `TKOffset` and `TKFeat` in `candidate_libs`.

- [ ] **Step 4: Run all `cad-kernel-occt` tests**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test -p cad-kernel-occt"`
Expected: PASS (both M0 `brep_vertical_spike` and M1 `m1_kernel_ops` pass).

- [ ] **Step 5: Commit**

```bash
git add cpp/occt-shim crates/cad-kernel-occt
git commit -m "feat(m1): add OCCT extrude, revolve, boolean, selective fillet/chamfer, and topology inspection"
```

---

### Task 3: Full M1 2D Parametric Sketch Solver & Closed Profile Extractor (`cad-sketch`)

**Files:**
- Modify: `crates/cad-sketch/Cargo.toml`, `crates/cad-sketch/src/lib.rs`, `crates/cad-sketch/src/model.rs`, `crates/cad-sketch/src/solver.rs`, `crates/cad-sketch/src/slvs_backend.rs`
- Create: `crates/cad-sketch/src/profile.rs`
- Modify: `crates/cad-sketch/tests/slvs_smoke.rs`
- Create: `crates/cad-sketch/tests/m1_sketch_profiles.rs`

**Interfaces:**
- Consumes: `cad_types::{ProfileId, Profile2D, ProfileLoop2D, ProfileCurve2D, LINEAR_TOLERANCE_MM, deg_to_rad}`.
- Produces:
  - `DimValue`: `Literal(f64)` | `Param(String)` (resolved from `&HashMap<String, f64>`).
  - `SketchEntity`: `Point { id, x, y, #[serde(default)] construction: bool }`, `Line { id, start, end, #[serde(default)] construction: bool }`, `Circle { id, center, radius, #[serde(default)] construction: bool }`, `Arc { id, center, start, end, ccw: bool, #[serde(default)] construction: bool }`.
  - `SketchConstraint`: `FixPoint`, `Coincident`, `Horizontal`, `Vertical`, `Parallel { id, line1, line2 }`, `Perpendicular { id, line1, line2 }`, `Tangent { id, e1, e2 }`, `Concentric { id, c1, c2 }`, `Equal { id, e1, e2 }`, `Midpoint { id, point, line }`, `Symmetric { id, p1, p2, axis_line }`, `PointOnEntity { id, point, entity }`, `Distance { id, p1, p2, value: DimValue }`, `DistanceX { id, p1, p2, value: DimValue }`, `DistanceY { id, p1, p2, value: DimValue }`, `PointLineDistance { id, point, line, value: DimValue }`, `Angle { id, line1, line2, value_deg: DimValue }`, `Radius { id, circle, value: DimValue }`, `Diameter { id, circle, value: DimValue }`.
  - `SketchMacro`: `RectangleCorner { x0, y0, width: DimValue, height: DimValue, construction }`, `RectangleCenter { cx, cy, width: DimValue, height: DimValue, construction }`, `SlotStraight { x0, y0, x1, y1, radius: DimValue, construction }`, `Polygon { cx, cy, radius: DimValue, sides: u32, rotation_deg: f64, construction }`.
  - `SketchDoc::expand_macro(&mut self, m: &SketchMacro) -> Vec<EntityId>`.
  - `SketchSolveReport`: adds `pub solved_radii: HashMap<EntityId, f64>`.
  - `SketchSolver::solve(&self, sketch: &SketchDoc, params: &HashMap<String, f64>) -> SketchSolveReport` (plus convenience `solve_default(&self, sketch: &SketchDoc)`).
  - `ExtractedProfile { pub id: ProfileId, pub area_mm2: f64, pub profile: Profile2D }`.
  - `extract_profiles(sketch: &SketchDoc, report: &SketchSolveReport) -> Result<Vec<ExtractedProfile>, String>`.

- [ ] **Step 1: Write failing tests in `crates/cad-sketch/tests/m1_sketch_profiles.rs`**

Write tests asserting:
- `test_rectangle_center_macro_and_param_binding`: expanding `RectangleCenter { cx: 0, cy: 0, width: Param("W"), height: Param("H") }` with `W=60, H=40` solves to `FullyConstrained`, `dof == 0`, corners at `(±30, ±20)`, and `extract_profiles` yields 1 profile of area `2400.0 ± 1e-3 mm²`.
- `test_extended_constraints_parallel_perp_equal_midpoint_symmetric_angle_tangent`: verifies `Parallel`, `Perpendicular`, `Equal` (lines and circles), `Midpoint`, `Symmetric`, `PointOnEntity`, `Angle` (`45°`), `Tangent` (line-arc), `Concentric`, `DistanceX`, `DistanceY`, `PointLineDistance`, and `Diameter` converge to `dof == 0` with expected coordinates and `solved_radii`.
- `test_nested_hole_and_construction_filtering`: outer 40×30 rectangle + inner Ø10 circle + a `construction: true` diagonal line → `extract_profiles` ignores the construction line and produces 1 outer profile with `holes.len() == 1` and net area `40*30 - pi*25 ± 1e-2 mm²` (sorted by descending area).
- `test_intersecting_lines_planar_arrangement_and_stable_profile_id`: a rectangle split into two regions by an interior vertical line (or overlapping T-junctions) extracts two adjacent closed loops; resizing `W` from `60` to `90` preserves the EXACT same `ProfileId` strings for both regions!
- `test_arc_slot_profile_extraction`: `SlotStraight` macro solves to `FullyConstrained` and extracts a valid closed `Profile2D` containing 2 `Line` and 2 `Arc` segments with area `L*2R + pi*R² ± 1e-2`.

- [ ] **Step 2: Run test to verify it fails**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test -p cad-sketch"`
Expected: FAIL with missing types/methods.

- [ ] **Step 3: Implement `model.rs`, `solver.rs`, `slvs_backend.rs`, and `profile.rs`**

Key algorithmic details:
- In `slvs_backend.rs`, map constraints directly to verified `slvs 0.6` types: `ArcOfCircle` for `Arc`, `Parallel`, `Perpendicular`, `ArcLineTangent`/`CurveCurveTangent`, `EqualLengthLines`/`EqualRadius`, `AtMidpoint`, `SymmetricLine`, `PtOnLine`/`PtOnCircle`, `PtLineDistance`, `Angle`, `Diameter`, `Horizontal`/`Vertical` + `ProjPtDistance` (using unit X/Y reference lines on workplane) for `DistanceX`/`DistanceY`. Collect `solved_radii` from `sys.entity_data(&distance_handle)` for circles and `hypot(start - center)` for arcs.
- In `profile.rs` (2D Planar Arrangement DCEL):
  1. Filter `construction == true` entities and collect solved `Line`, `Arc`, and standalone `Circle` primitives.
  2. Compute all pairwise intersections (line-line, line-arc, arc-arc, line-circle, arc-circle, circle-circle) within tolerance `1e-5 mm`, split each primitive at interior intersection parameters into elementary sub-curves tagged with `(entity_id, seg_idx)` (ordered deterministically along curve parameter `t ∈ [0, 1]`).
  3. Snap coincident endpoints within `1e-4 mm` into graph vertices; create twin directed half-edges `(u -> v)` and `(v -> u)` with exact outgoing tangent angles; at each vertex sort outgoing half-edges CCW by tangent angle; trace minimal faces by following the next CW half-edge (`twin` → previous outgoing edge).
  4. Discard open/dangling filament edges (iteratively prune degree-1 vertices before face tracing) and discard the unbounded outer face (`signed_area <= 0`).
  5. Compute point-in-polygon nesting (sampling a curve interior point per loop) to attach direct inner holes (odd nesting depth) to their immediate enclosing outer loop (even nesting depth).
  6. Compute `ProfileId` by sorting all `(entity_id, seg_idx)` pairs in the outer loop, hashing via FNV-1a 64-bit, and formatting as `format!("prof_{hash:016x}")`.

- [ ] **Step 4: Run all `cad-sketch` tests**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test -p cad-sketch"`
Expected: PASS (including updated `slvs_smoke` and all `m1_sketch_profiles` tests).

- [ ] **Step 5: Commit**

```bash
git add crates/cad-sketch
git commit -m "feat(m1): expand cad-sketch constraints, macros, and DCEL closed profile extractor"
```

---

### Task 4: Topological Persistent Naming Engine V1 (`cad-tnp`)

**Files:**
- Modify: `Cargo.toml` (add `"crates/cad-tnp"` to `members`)
- Create: `crates/cad-tnp/Cargo.toml`, `crates/cad-tnp/src/lib.rs`, `crates/cad-tnp/src/topo_map.rs`, `crates/cad-tnp/src/propagate.rs`, `crates/cad-tnp/src/resolve.rs`
- Create: `crates/cad-tnp/tests/tnp_resilience.rs`

**Interfaces:**
- Consumes: `cad_types::{PartId, FeatureId, Plane3D, TopoKind, SurfaceKind, CurveKind, DihedralKind, GeomSignature, TopoRole, HistoryOpKind, HistoryStep, TopoName, TopoRef, TopoRefCandidate, SemanticSelector, TopoSelector, AxisDirection, RankOrder, HistoryReport, HistoryKind, BrokenReferenceDiagnostic}`, `cad_kernel_occt::{OriginFaceEntry, FaceOriginTag, ShapeTopologyInfo, FaceGeomInfo, EdgeGeomInfo}`.
- Produces:
  - `cad_tnp::TopoMap`:
    - `pub fn face_name(&self, idx: u32) -> Option<&TopoName>`
    - `pub fn edge_name(&self, idx: u32) -> Option<&TopoName>`
    - `pub fn face_signature(&self, idx: u32) -> Option<&GeomSignature>`
    - `pub fn edge_signature(&self, idx: u32) -> Option<&GeomSignature>`
    - `pub fn face_count(&self) -> usize` / `edge_count(&self) -> usize`
    - `pub fn all_faces(&self, part_id: &PartId) -> Vec<(u32, TopoRef, GeomSignature)>`
    - `pub fn all_edges(&self, part_id: &PartId) -> Vec<(u32, TopoRef, GeomSignature)>`
  - `cad_tnp::build_extrude_topo_map(feature_id: &FeatureId, origins: &[OriginFaceEntry], geom: &ShapeTopologyInfo, frame: &Plane3D) -> TopoMap`
  - `cad_tnp::build_revolve_topo_map(feature_id: &FeatureId, origins: &[OriginFaceEntry], geom: &ShapeTopologyInfo, frame: &Plane3D) -> TopoMap`
  - `cad_tnp::build_imported_topo_map(feature_id: &FeatureId, geom: &ShapeTopologyInfo) -> TopoMap`
  - `cad_tnp::propagate_history(feature_id: &FeatureId, prev_base: &TopoMap, prev_tool: Option<&TopoMap>, base_history: &HistoryReport, tool_history: Option<&HistoryReport>, generated_role_hint: GeneratedRoleHint, new_geom: &ShapeTopologyInfo, frame: &Plane3D) -> TopoMap` where `GeneratedRoleHint` is `Fillet | Chamfer | Boolean | Generic`.
  - `cad_tnp::resolve_ref(topo_ref: &TopoRef, topo_map: &TopoMap, feature_id: &FeatureId, param_name: &str) -> Result<u32, BrokenReferenceDiagnostic>`
  - `cad_tnp::resolve_and_pin_selector(part_id: &PartId, selector: &TopoSelector, topo_map: &TopoMap, feature_id: &FeatureId, param_name: &str) -> Result<Vec<(u32, TopoRef)>, BrokenReferenceDiagnostic>`

- [ ] **Step 1: Write failing tests in `crates/cad-tnp/tests/tnp_resilience.rs`**

Write tests asserting:
- `test_resize_preserves_pinned_edge_and_fillet_does_not_drift` (**Review Focus #1**): Build a `60×40×20` extruded box via `cad-kernel-occt`, construct `TopoMap`, use `resolve_and_pin_selector` with `SemanticSelector` (`kind: Edge, dihedral: Convex, z_range: [19.5, 20.5]`) to pin the 4 top edges to `TopoRef`s. Now rebuild the box at `90×55×25` (changing all dimensions so 3D coordinates move!). Re-resolve the 4 pinned `TopoRef`s on the new `TopoMap` → all 4 resolve cleanly to the new top 4 edges (verified by `midpoint[2] == 25.0`), and calling `fillet_edges` on them succeeds with `face_count == 10`.
- `test_split_face_disambiguation_stays_stable`: Extrude a `60×40×20` box, cut a `10 mm` wide slot across the middle of the top face (`BooleanOp::Cut`), propagate history → the top face splits into 2 faces with `HistoryOpKind::Split` and deterministic `disambiguator` `0` (left half) and `1` (right half). Widen the slot to `20 mm`, re-propagate → `disambiguator == 0` still resolves to the left half (`centroid[0] < 0`) and `1` still resolves to the right half (`centroid[0] > 0`).
- `test_deleted_edge_fails_loud_with_candidates` (**Review Focus #3**): Pin an edge on a box, then cut away the entire half of the box containing that edge via `BooleanOp::Cut`, propagate history, and call `resolve_ref` → MUST return `Err(BrokenReferenceDiagnostic)` with `missing_ref == pinned_ref` and `!candidate_alternatives.is_empty()` (never silently returning an unrelated surviving edge!).
- `test_semantic_selector_filters_by_normal_rank_and_surface_kind`: Selecting `kind: Face, normal: PosZ, rank: Max` pins strictly the top face and records `selector_origin.is_some()`.

- [ ] **Step 2: Run test to verify it fails**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test -p cad-tnp"`
Expected: FAIL (crate not yet created).

- [ ] **Step 3: Implement `cad-tnp` (`topo_map.rs`, `propagate.rs`, `resolve.rs`, `lib.rs`)**

Key algorithmic details:
- **Canonical Edge Derivation (`derive_edge_names`)**: After assigning all face `TopoName`s in a `TopoMap`, derive every edge's `TopoName` from its `adjacent_faces`:
  - 2 adjacent faces `(a, b)`: let `ha = face_names[a].stable_hash()`, `hb = face_names[b].stable_hash()`, `role = TopoRole::DerivedEdge { face_a_hash: ha.min(hb), face_b_hash: hb.max(ha) }`, `origin_feature` = newer/max of the two face origins (deterministic).
  - If multiple edges share the exact same `(face_a_hash, face_b_hash)` pair (e.g., two vertical seam edges or split segments), sort them deterministically by quantized midpoint `(u, v, w)` in `frame` (`1e-4 mm` rounding) to assign `disambiguator = 0, 1, ...`.
- **History Propagation (`propagate_history`)**:
  - For each `HistoryEntry` in `base_history`:
    - `Modified` with `targets.len() == 1`: copy source `TopoName` unchanged.
    - `Modified` with `targets.len() > 1` (1→N split): append `HistoryStep { feature_id, op: Split }`, sort targets by projected centroid `(u, v, w)` in `frame`, assign `disambiguator = 0..N`.
    - Multiple sources mapping to the same target face (N→1 merge): pick lexicographically smallest source `TopoName` and append `HistoryStep { feature_id, op: Merged }`.
  - For `edge_entries` with `HistoryKind::Generated`: look up source edge's `edge_hash = prev_base.edge_name(src_edge).stable_hash()`, assign `FilletFace { edge_hash }` or `ChamferFace { edge_hash }` to each generated face.
  - For `tool_history` + `prev_tool`: propagate surviving tool faces (inheriting tool `TopoName`, or `BooleanFace` if untagged).
  - Unclaimed surviving faces (OCCT sometimes leaves untouched faces absent from `Modified` lists!): match strictly against `prev_base` faces not marked `Deleted` using exact surface kind + centroid (`< 1e-4 mm`) + area (`< 1e-3 mm²`) + normal (`dot > 0.9999`) to carry forward untouched faces across booleans/fillets.
- **Candidate Scoring for `BrokenReferenceDiagnostic`**: score every surviving entity of matching `TopoKind` by `0.5 * normal_alignment + 0.3 * (1.0 / (1.0 + centroid_dist / 10.0)) + 0.2 * surface_or_curve_match`, return top 3.

- [ ] **Step 4: Run tests to verify they pass**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test -p cad-tnp"`
Expected: PASS (all 4 TNP resilience tests pass).

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml crates/cad-tnp
git commit -m "feat(m1): add cad-tnp persistent topological naming engine and semantic selector pinning"
```

---

### Task 5: Parametric Feature Tree (DAG), Expression Evaluator & Incremental Rebuild (`cad-feature`)

**Files:**
- Modify: `Cargo.toml` (add `"crates/cad-feature"` to `members`, add `lru = "0.16"` or `"0.12"` to workspace deps)
- Create: `crates/cad-feature/Cargo.toml`, `crates/cad-feature/src/lib.rs`, `crates/cad-feature/src/expr.rs`, `crates/cad-feature/src/model.rs`, `crates/cad-feature/src/rebuild.rs`
- Create: `crates/cad-feature/tests/feature_tree_tests.rs`

**Interfaces:**
- Consumes: `cad_types::*`, `cad_kernel_occt::*`, `cad_sketch::*`, `cad_tnp::*`.
- Produces:
  - `ParamUnit { Millimeter, Degree, Unitless }`, `ParamDef { expression: String, unit: ParamUnit }`, `ParamTable { params: BTreeMap<String, ParamDef> }` with `evaluate_all(&self) -> Result<HashMap<String, f64>, DocError>`.
  - `evaluate_expression(expr: &str, env: &HashMap<String, f64>) -> Result<f64, String>`.
  - `ExprOrVal`: `Value(f64)` | `Expr(String)` with `resolve(&self, env: &HashMap<String, f64>, param_name: &str) -> Result<f64, DocError>`.
  - `PlaneRef`: `StandardXY | StandardXZ | StandardYZ | Datum(FeatureId) | PlanarFace(TopoSelector)`.
  - `DatumPlaneSpec`: `StandardXY | StandardXZ | StandardYZ | Offset { base: PlaneRef, distance: ExprOrVal } | PointNormal { origin: [f64; 3], normal: [f64; 3], x_hint: Option<[f64; 3]> }`.
  - `SketchSupport`: `Plane(PlaneRef)`.
  - `ExtrudeOp { Boss, Cut, NewBody }`.
  - `FeatureKind`: `DatumPlane(DatumPlaneSpec)`, `Sketch { support: SketchSupport, doc: SketchDoc }`, `Extrude { sketch_id: FeatureId, profile_id: Option<ProfileId>, depth: ExprOrVal, operation: ExtrudeOp, symmetric: bool, flip_direction: bool, target_body: Option<String> }`, `Revolve { sketch_id: FeatureId, profile_id: Option<ProfileId>, axis_entity_id: Option<u32>, axis_origin_2d: Option<[f64; 2]>, axis_dir_2d: Option<[f64; 2]>, angle_deg: ExprOrVal, operation: ExtrudeOp, target_body: Option<String> }`, `Fillet { edges: Vec<TopoSelector>, radius: ExprOrVal, target_body: Option<String> }`, `Chamfer { edges: Vec<TopoSelector>, distance1: ExprOrVal, distance2: Option<ExprOrVal>, target_body: Option<String> }`, `Boolean { op: BooleanOp, target_body: Option<String>, tool_body: String }`, `ImportStep { path: String, body_name: Option<String> }`.
  - `FeatureNode { id: FeatureId, name: String, kind: FeatureKind, suppressed: bool }`.
  - `PartTree { part_id: PartId, name: String, features: Vec<FeatureNode>, rollback_cursor: Option<FeatureId> }`.
  - `FeatureEvalStatus { Ok, Suppressed, RolledBack, Error(DocError) }`.
  - `RebuildReport { cache_hits: Vec<FeatureId>, rebuilt_features: Vec<FeatureId>, pinned_selectors: usize }`.
  - `EvaluatedBody { name: String, shape: Arc<OcctShape>, topo_map: TopoMap, mesh: TessellatedMesh, mass_properties: MassProperties }`.
  - `EvaluatedPart { part_id: PartId, bodies: BTreeMap<String, EvaluatedBody>, primary_body: Option<String>, datum_planes: HashMap<FeatureId, Plane3D>, solved_sketches: HashMap<FeatureId, SolvedSketchOutput>, feature_statuses: Vec<(FeatureId, FeatureEvalStatus)>, rebuild_report: RebuildReport }`.
  - `FeatureSnapshotCache` (bounded LRU, default capacity 64).
  - `rebuild_part(tree: &mut PartTree, params: &ParamTable, solver: &dyn SketchSolver, cache: &mut FeatureSnapshotCache) -> Result<EvaluatedPart, DocError>` (mutates `tree` ONLY to pin resolved `TopoSelector::Semantic` → `TopoSelector::ByRef`!).

- [ ] **Step 1: Write failing tests in `crates/cad-feature/tests/feature_tree_tests.rs`**

Write tests asserting:
- `test_expression_evaluator_and_cycle_detection`: evaluates `"wall * 2 + sqrt(16) + min(3, 5) + sin(pi / 2)"` correctly; detects cyclic parameters `a = "b + 1"`, `b = "a + 1"` returning `Err(DocError::CyclicDependency(_))`.
- `test_parametric_boss_hole_fillet_and_upstream_resize` (**Review Focus #1**): builds a part with params `width="60"`, `depth="40"`, `height="20"`, `hole_r="6"`, `fillet_r="2"`:
  1. `Sketch` on `StandardXY` (`RectangleCenter(width, depth)`),
  2. `Extrude` Boss (`height`),
  3. `Sketch` on `PlanarFace(Semantic(Face, PosZ, Max))` (circle radius `hole_r` at `(0,0)`),
  4. `Extrude` Cut (`height`, `flip_direction: true`),
  5. `Fillet` (`Semantic(Edge, Convex, z_range: [19.5, 20.5])`, `radius: fillet_r`).
  Assert first rebuild pins the face selector and edge selectors into `TopoSelector::ByRef`; then update `width="90"`, rebuild again → assert cache behavior, zero errors, and exact volume increase `(90 - 60) * 40 * 20` adjusted only by the extra fillet arc length along the two `+30 mm` top edges (within `0.5 mm³`)!
- `test_incremental_cache_hits_and_rollback_and_suppress`: editing only `fillet_r` from `2.0` to `3.0` produces `cache_hits` for features 1–4 and only rebuilds feature 5; setting `rollback_cursor` to feature 2 evaluates only the base block without hole or fillet; setting `suppressed = true` on the fillet restores the sharp-edged volume.
- `test_broken_reference_when_cut_removes_filleted_edge` (**Review Focus #3**): after pinning a fillet to the `+X` top edge, adding/widening a cut that completely deletes that edge returns `Err(DocError::BrokenReference(diag))` with `diag.candidate_alternatives` non-empty.

- [ ] **Step 2: Run test to verify it fails**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test -p cad-feature"`
Expected: FAIL (crate not yet created).

- [ ] **Step 3: Implement `expr.rs`, `model.rs`, `rebuild.rs`, and `lib.rs`**

Key implementation details:
- `expr.rs`: clean recursive-descent parser (`ExprParser`) with precedence `add/sub` < `mul/div` < `unary -` < `primary` (number, identifier, `pi`, function call `sin|cos|tan|sqrt|abs|min|max`, parenthesized subexpr). Rejects unknown identifiers, division by zero, and NaN/Inf with `DocError::InvalidExpression`.
- `rebuild.rs`:
  - `active_body` defaults to `"body_0"` (or `target_body` if specified). When `ExtrudeOp::Boss` runs and `active_body` already exists, fuse the extruded prism with `active_body` via `boolean_op(Fuse)` and propagate TNP! When `ExtrudeOp::Cut` runs, cut with `boolean_op(Cut)` and propagate TNP! When `ExtrudeOp::NewBody` runs (or no body exists yet), create a fresh body with `build_extrude_topo_map`.
  - When a `Sketch` attaches to `PlanarFace(selector)`: resolve selector via `resolve_and_pin_selector`, pin it in-place on `tree`, verify `SurfaceKind::Plane`, construct `Plane3D::from_origin_normal(sig.centroid, sig.normal_or_axis, None)` (using deterministic world-axis hint so the sketch UV never flips on resize!).
  - When `Extrude` / `Revolve` omits `profile_id`, default to the largest-area extracted profile (`profiles[0]`).
  - Content hash for node `i`: FNV-1a hash of `(prev_hash, node.id, node.suppressed, serialized node.kind, resolved numeric values of referenced params)`. Wrap `OcctShape` inside `Arc<OcctShape>` in `EvaluatedBody` so snapshot caching is O(1) and completely thread-safe for read sharing.
  - Adaptive tessellation deflection on final active bodies: `linear_deflection = (bbox_diag * 0.002).clamp(0.02, 0.5)`, `angular_deflection = 0.25 rad`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test -p cad-feature"`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml crates/cad-feature
git commit -m "feat(m1): add cad-feature parametric DAG, expression evaluator, and incremental snapshot cache"
```

---

### Task 6: Multi-Document Aggregate Root, Atomic Transactions, `.scadproj` & Exporters (`cad-doc`)

**Files:**
- Modify: `Cargo.toml` (add `"crates/cad-doc"` to `members`)
- Create: `crates/cad-doc/Cargo.toml`, `crates/cad-doc/src/lib.rs`, `crates/cad-doc/src/project.rs`, `crates/cad-doc/src/export.rs`, `crates/cad-doc/src/commands.rs`, `crates/cad-doc/src/actor.rs`, `crates/cad-doc/src/registry.rs`
- Create: `crates/cad-doc/tests/doc_actor_tests.rs`

**Interfaces:**
- Consumes: `cad_types::*`, `cad_kernel_occt::*`, `cad_sketch::*`, `cad_tnp::*`, `cad_feature::*`.
- Produces:
  - `ProjectFile { version: String, doc_name: String, length_unit: String, angle_unit: String, params: ParamTable, part: PartTree }`.
  - `save_project(path: &Path, project: &ProjectFile) -> Result<PathBuf, DocError>` & `load_project(path: &Path) -> Result<ProjectFile, DocError>` (supports both `.scadproj` directory containing `project.json` and direct `.json` file; atomic write via `.tmp` + rename).
  - `ExportFormat { Step, StlBinary, StlAscii, Glb }`.
  - `export_stl_binary(mesh: &TessellatedMesh, path: &Path) -> Result<u64, DocError>`, `export_stl_ascii(mesh: &TessellatedMesh, path: &Path) -> Result<u64, DocError>`, `export_glb(mesh: &TessellatedMesh, path: &Path) -> Result<u64, DocError>`.
  - `DocCommand`, `DocQuery`, `MeasureQuery`, `CommandOutcome`, `TxOutcome`, `QueryResult`, `EvaluatedDocSnapshot { version: u64, doc_id: DocId, project: ProjectFile, evaluated: EvaluatedPart, active_selection: Vec<TopoRef> }`.
  - `DocRegistry`:
    - `pub fn new() -> Self`
    - `pub async fn create_doc(&self, doc_id: Option<DocId>, name: Option<String>) -> Result<DocId, DocError>`
    - `pub async fn open_doc(&self, path: &Path, doc_id: Option<DocId>) -> Result<DocId, DocError>`
    - `pub async fn save_doc(&self, doc_id: &DocId, path: &Path) -> Result<PathBuf, DocError>`
    - `pub async fn close_doc(&self, doc_id: &DocId) -> Result<(), DocError>`
    - `pub fn list_docs(&self) -> Vec<DocSummary>`
    - `pub async fn execute(&self, doc_id: &DocId, cmd: DocCommand) -> Result<CommandOutcome, DocError>`
    - `pub async fn execute_tx(&self, doc_id: &DocId, cmds: Vec<DocCommand>) -> Result<TxOutcome, DocError>`
    - `pub async fn query(&self, doc_id: &DocId, query: DocQuery) -> Result<QueryResult, DocError>`
    - `pub async fn snapshot(&self, doc_id: &DocId) -> Result<Arc<EvaluatedDocSnapshot>, DocError>`
    - `pub async fn export_doc(&self, doc_id: &DocId, path: &Path, format: ExportFormat) -> Result<u64, DocError>`

- [ ] **Step 1: Write failing tests in `crates/cad-doc/tests/doc_actor_tests.rs`**

Write tests asserting:
- `test_atomic_tx_rollback_on_mid_batch_failure` (**Review Focus #2**): create doc, run valid base block tx, capture snapshot `(version, feature_count, volume)`. Then run `execute_tx` with 3 commands: `[SetParams("width"="80"), AddFeature(valid_cut), AddFeature(invalid_fillet_radius_999)]`. Assert `Err(DocError::TransactionFailed { step_index: 2, .. })`, and assert subsequent `InspectTree` + `Measure` match pre-tx `width == 60`, `feature_count`, and `volume` identically, and `Undo` stack did NOT grow!
- `test_concurrent_multi_doc_isolation`: spawn two `tokio::spawn` tasks concurrently driving `doc_a` and `doc_b` through `DocRegistry` (different dimensions, parameters, undo/redo, active selection) → verify zero cross-talk and both complete concurrently with exact volumes.
- `test_undo_redo_and_scadproj_roundtrip`: execute 3 commands, `Undo`, verify previous volume, `Redo`, verify restored volume, `save_doc` to `<temp>/bracket.scadproj`, `open_doc` into a new `doc_id`, verify identical volume and face count.
- `test_export_step_stl_and_glb`: export an evaluated filleted block to `.step`, binary `.stl`, ASCII `.stl`, and `.glb`:
  - `.step` round-trips via `OcctShape::import_step` with matching volume;
  - binary `.stl` file size equals `84 + 50 * tri_count`;
  - ASCII `.stl` starts with `solid ` and ends with `endsolid`;
  - `.glb` starts with magic bytes `b"glTF"`, version `2`, valid chunk headers, and parses JSON chunk with `POSITION`, `NORMAL`, and `INDICES` accessors.

- [ ] **Step 2: Run test to verify it fails**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test -p cad-doc"`
Expected: FAIL (crate not yet created).

- [ ] **Step 3: Implement `project.rs`, `export.rs`, `commands.rs`, `actor.rs`, `registry.rs`, `lib.rs`**

Key implementation details:
- Inside `DocActor`, store `project: ProjectFile`, `undo_stack: Vec<ProjectFile>`, `redo_stack: Vec<ProjectFile>`, `cache: FeatureSnapshotCache`, `active_selection: Vec<TopoRef>`, `snapshot: Arc<RwLock<Arc<EvaluatedDocSnapshot>>>`.
- On `execute_tx(cmds)`: clone `prev_project = self.project.clone()`, apply commands sequentially onto a working `draft_project` (running `rebuild_part` on `tokio::task::spawn_blocking` so OCCT work never blocks the Tokio executor and multiple `DocActor`s run in parallel!). Only if ALL steps succeed: push `prev_project` onto `undo_stack`, clear `redo_stack`, commit `draft_project` and publish the new `Arc<EvaluatedDocSnapshot>`. If any step fails: discard `draft_project`, leave `self.project`, `undo_stack`, and `snapshot` untouched, and return `DocError::TransactionFailed { step_index, cause, suggestion }`.
- In `export.rs`, `export_glb` writes a self-contained single-mesh glTF 2.0 binary: buffer contains tightly packed `positions` (`VEC3 f32`), `normals` (`VEC3 f32`), `indices` (`SCALAR u32`), with accurate `min`/`max` bounds on `POSITION` and 4-byte padding on both JSON (space `0x20`) and BIN (`0x00`) chunks per glTF 2.0 specification.

- [ ] **Step 4: Run tests to verify they pass**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test -p cad-doc"`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml crates/cad-doc
git commit -m "feat(m1): add cad-doc multi-doc registry, atomic tx rollback, .scadproj I/O, and STEP/STL/GLB export"
```

---

### Task 7: Headless `wgpu` Offscreen Renderer with TNP Label Overlay (`cad-render`)

**Files:**
- Modify: `Cargo.toml` (add `"crates/cad-render"` to `members`)
- Create: `crates/cad-render/Cargo.toml`, `crates/cad-render/src/lib.rs`, `crates/cad-render/src/shaders.wgsl`, `crates/cad-render/src/overlay.rs`, `crates/cad-render/src/renderer.rs`
- Create: `crates/cad-render/tests/headless_render_tests.rs`

**Interfaces:**
- Consumes: `cad_types::{TessellatedMesh, ViewPreset, SectionPlane, OverlayLabel3D, RenderRequest, TopoKind, KernelError, KernelErrorCode}`.
- Produces:
  - `cad_render::HeadlessRenderer`:
    - `pub fn new() -> Result<Self, KernelError>` (tries default GPU adapter first, automatically falls back to `force_fallback_adapter: true` software rasterizer!)
    - `pub fn new_software() -> Result<Self, KernelError>` (explicit software/WARP adapter for deterministic headless testing)
    - `pub fn backend_info(&self) -> String`
    - `pub fn render_mesh(&self, mesh: &TessellatedMesh, labels: &[OverlayLabel3D], request: &RenderRequest) -> Result<RenderOutput, KernelError>`
  - `cad_render::RenderOutput { pub png_bytes: Vec<u8>, pub width: u32, pub height: u32, pub visible_labels: Vec<PlacedLabel> }` where `PlacedLabel { pub text: String, pub kind: TopoKind, pub screen_x: u32, pub screen_y: u32 }`.

- [ ] **Step 1: Write failing tests in `crates/cad-render/tests/headless_render_tests.rs`**

Write tests asserting (using a synthetic cube `TessellatedMesh` — no OCCT DLL required!):
- `test_headless_render_iso_produces_valid_non_blank_png`: renders a `20×20×20` mesh at `320×240` with `ViewPreset::Iso` → `png_bytes` starts with PNG signature `\x89PNG\r\n\x1a\n`, decodes cleanly with `png::Decoder` to `320×240` RGBA8, and contains shaded mesh pixels distinct from the background color AND dark edge pixels.
- `test_software_fallback_renderer_works` (**Review Focus #4**): `HeadlessRenderer::new_software()` succeeds on Windows (WARP) and produces a valid non-blank PNG.
- `test_section_plane_clips_geometry`: rendering with `SectionPlane { origin: [0, 0, 10], normal: [0, 0, -1] }` produces pixel buffers measurably different from the unclipped render.
- `test_tnp_overlay_labels_drawn_and_reported`: rendering with `overlay_tnp_labels: true` and 3 `OverlayLabel3D` entries produces non-empty `visible_labels` within `(0..width, 0..height)` and measurably alters pixels at the badge locations compared to `overlay_tnp_labels: false`.

- [ ] **Step 2: Run test to verify it fails**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test -p cad-render"`
Expected: FAIL (crate not yet created).

- [ ] **Step 3: Implement `shaders.wgsl`, `overlay.rs`, `renderer.rs`, and `lib.rs`**

Key implementation details:
- **Camera framing (`+Z` up)**: Compute mesh AABB center `c` and bounding radius `r`. Preset view directions: `Iso = normalize([1, -1, 0.8])`, `Front = [0, -1, 0]`, `Back = [0, 1, 0]`, `Top = [0, 0, 1]` (up `[0, 1, 0]`), `Bottom = [0, 0, -1]` (up `[0, -1, 0]`), `Right = [1, 0, 0]`, `Left = [-1, 0, 0]`. Position camera at `c + dir * (r * 2.6)` with perspective FOV `40°` and tight near/far planes `[r * 0.05, r * 20.0]`.
- **Two-pass render into `Rgba8UnormSrgb` + `Depth32Float`**:
  1. Solid triangle pass with per-vertex `highlight: f32` attribute (set to `1.0` for vertices belonging to `highlight_face_indices`), two-sided key+fill Blinn-Phong lighting, and optional `section_plane` (`vec4(normal, -dot(origin, normal))` — discard fragments with `dot(world_pos, plane.xyz) + plane.w < 0.0`, tint backfaces warm coral so cut interiors stand out).
  2. B-Rep edge `LineList` pass built from `TessellatedMesh.edge_polylines` with small clip-space depth bias (`-0.0005`), drawing charcoal `#1a1d24` edges and cyan `#00e5ff` for `highlight_edge_indices`.
- **Copy texture to staging buffer** respecting `wgpu::COPY_BYTES_PER_ROW_ALIGNMENT` (256-byte padded rows), unpad rows into tight `RGBA8` buffer.
- **2D TNP Overlay (`overlay.rs`)**: Project `OverlayLabel3D.position` through `view_proj` (skip clipped by section plane or outside NDC `[-0.95, 0.95]`). Apply greedy 2D bounding-box de-overlap (shift down if colliding, cap at 48 visible labels to keep image clean). Draw dark rounded-rect badge with bright border (blue for Face, amber for Edge) + crisp 5×7 bitmap ASCII glyphs, then encode PNG via `png::Encoder`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test -p cad-render"`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml crates/cad-render
git commit -m "feat(m1): add headless wgpu offscreen renderer with section plane and TNP label overlay"
```

---

### Task 8: Full M1 MCP Tool Surface, Engine Daemon + `stdio` Proxy & Multi-Session E2E Acceptance (`cad-mcp` + `cad-cli`)

**Files:**
- Modify: `crates/cad-mcp/Cargo.toml`, `crates/cad-mcp/src/lib.rs`, `crates/cad-mcp/src/http.rs`, `crates/cad-mcp/src/tools.rs`
- Delete or replace: `crates/cad-mcp/src/registry.rs` (replaced by `cad_doc::DocRegistry`), `crates/cad-mcp/tests/mcp_vertical_spike.rs` (superseded by `m1_e2e_acceptance.rs`)
- Create: `crates/cad-mcp/src/proxy.rs`
- Modify: `crates/cad-cli/Cargo.toml`, `crates/cad-cli/src/main.rs`
- Delete or replace: `crates/cad-cli/tests/cli_stdio_spike.rs` → `crates/cad-cli/tests/cli_stdio_proxy.rs`
- Create: `crates/cad-mcp/tests/m1_e2e_acceptance.rs`

**Interfaces:**
- Consumes: `cad_types::*`, `cad_doc::*`, `cad_render::*`, `rmcp 3.15`, `axum 0.8`, `reqwest 0.13`.
- Produces:
  - `CadMcpServer::new(registry: Arc<DocRegistry>, renderer: Arc<HeadlessRenderer>) -> Self` with per-session `session_doc_id: Arc<RwLock<Option<DocId>>>`.
  - Complete M1 MCP tool surface (every tool except `doc_list`/`doc_create`/`doc_open` accepts `#[serde(default)] doc_id: Option<String>` falling back to `session_doc_id`):
    - `doc_list`, `doc_create`, `doc_open`, `doc_save`, `doc_close`, `doc_export`, `doc_import_step`
    - `tx_apply`
    - `param_set`, `rollback_set`
    - `sketch_upsert`
    - `feature_add`, `feature_edit`, `feature_delete`, `feature_suppress`, `feature_reorder`
    - `inspect_tree`, `inspect_topology`, `measure`
    - `render_view` (returns `CallToolResult` containing BOTH `Content::json(...)` metadata + `label_legend` AND `Content::image(base64_png, "image/png")`!)
    - `viewport_get_selection`
  - `serve_http(addr: SocketAddr, registry: Arc<DocRegistry>, renderer: Arc<HeadlessRenderer>) -> anyhow::Result<(SocketAddr, oneshot::Sender<()>)>` exposing `/mcp` and `GET /health` (`{"status":"ok"}`).
  - `serve_stdio_isolated(registry, renderer) -> anyhow::Result<()>`.
  - `serve_stdio_proxy(daemon_addr: SocketAddr, daemon_exe: Option<PathBuf>) -> anyhow::Result<()>`.
  - `cad-cli` subcommands: `daemon [--addr]`, `serve --stdio [--isolated] [--addr]`, `serve --http [--addr]`, `export <project> --format <step|stl|stl-ascii|glb> --out <path>`, `render <project> --preset <iso|front|...> [--overlay-labels] --out <path.png>`, `inspect <project>`.

- [ ] **Step 1: Write failing acceptance tests in `crates/cad-mcp/tests/m1_e2e_acceptance.rs` and `crates/cad-cli/tests/cli_stdio_proxy.rs`**

Write tests asserting the exact **M1 Acceptance Criteria**:
- `m1_e2e_acceptance::two_concurrent_sessions_build_resize_rollback_render_and_export` (**Review Focus #1, #2, #5**):
  1. Start `serve_http` on `127.0.0.1:0` with shared `DocRegistry` and `HeadlessRenderer`.
  2. Open **two independent Streamable HTTP MCP sessions** (`session_a`, `session_b`) concurrently via `tokio::join!`:
     - `session_a` calls `doc_create` (binds its `session_doc_id`), uses `tx_apply` to set params (`width=60, depth=40, height=20, hole_r=6, fillet_r=2`), create base sketch + boss extrude + top-face hole sketch + cut extrude + semantic-selected top-edge fillet (omitting `doc_id` on subsequent calls to verify session binding!).
     - `session_b` calls `doc_create` (binds its own `session_doc_id`), builds a revolved flange (`360°`) + `Chamfer` on outer top edge.
  3. Verify isolation: `session_a`'s `inspect_tree` has 5 features (boss/cut/fillet); `session_b`'s has its revolve/chamfer; `doc_list` shows both `doc_id`s.
  4. **Upstream resize TNP test**: `session_a` calls `param_set({"width": "90"})` → succeeds with zero errors, fillet does not drift, `measure(MassProperties)` volume increases by the expected analytical delta.
  5. **Atomic rollback test**: `session_a` calls `tx_apply` with `[SetParams("height"="50"), AddFeature(impossible_fillet_radius_999)]` → returns error with `step_index == 1`, and `measure` proves volume and `height` are unchanged.
  6. **Visual self-check**: `session_a` calls `render_view(preset="iso", overlay_tnp_labels=true)` → response includes `image/png` base64 content that decodes to a valid non-blank PNG and a non-empty `label_legend`.
  7. **Persistence & exports**: `session_a` calls `doc_save` (`.scadproj`), `doc_open` into a third `doc_id` verifying identical volume, and `doc_export` for `step`, `stl_binary`, and `glb` verifying all files exist and pass format header checks.
- `cli_stdio_proxy::stdio_proxy_auto_spawns_or_reuses_daemon_with_clean_stdout` (**Review Focus #5**):
  1. Launch a daemon on a free local port (`127.0.0.1:<port>`), spawn TWO concurrent `cad-cli serve --stdio --addr 127.0.0.1:<port>` subprocesses.
  2. Each subprocess completes `initialize` → `doc_create` → `param_set` → `sketch_upsert` → `feature_add`, verifies every single line on `stdout` parses as valid JSON-RPC 2.0 (zero log leakage!), and verifies `doc_list` from either proxy sees BOTH documents hosted in the shared Daemon while each proxy's default `session_doc_id` stays strictly isolated!
  3. Also test `cad-cli serve --stdio --isolated` completes `initialize` + `doc_create` without needing a Daemon.

- [ ] **Step 2: Run tests to verify they fail**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test -p cad-mcp -p cad-cli"`
Expected: FAIL (new M1 tools, proxy, and CLI subcommands not yet implemented).

- [ ] **Step 3: Implement `cad-mcp` (`tools.rs`, `http.rs`, `proxy.rs`, `lib.rs`) and `cad-cli` (`main.rs`)**

Key implementation details:
- **Per-session `session_doc_id`**: `StreamableHttpService::new(move || Ok(CadMcpServer::new(reg.clone(), ren.clone())), ...)` creates a fresh `CadMcpServer` per HTTP session, so storing `session_doc_id: Arc<RwLock<Option<DocId>>>` inside `CadMcpServer` naturally isolates session bindings per MCP connection!
- **`render_view` tool**: Builds `Vec<OverlayLabel3D>` from `EvaluatedBody.topo_map` (`short_label()` + face/edge centroid) when `overlay_tnp_labels == true`, runs `renderer.render_mesh(...)` on `spawn_blocking`, optionally writes `out_path` if specified, base64-encodes PNG, and returns `CallToolResult::success(vec![Content::json(metadata)?, Content::image(b64, "image/png")])`.
- **`stdio` → HTTP Proxy (`proxy.rs`)**:
  1. Probe `GET http://<addr>/health` (timeout 300ms). If unreachable and `daemon_exe` is provided, spawn `<daemon_exe> daemon --addr <addr>` with `Stdio::null()` for stdin/stdout/stderr (detached), then poll `/health` every 100ms up to 5 seconds.
  2. Read `stdin` line by line (JSON-RPC 2.0). POST each line to `http://<addr>/mcp` with `Content-Type: application/json`, `Accept: application/json, text/event-stream`, and `Mcp-Session-Id` header once captured from the `initialize` response headers.
  3. If HTTP response is `202 Accepted` (notification), emit nothing to `stdout`. If `application/json`, write compact single-line JSON + `\n` to `stdout`. If `text/event-stream`, parse `data:` lines carrying JSON-RPC objects and write each as a single line + `\n` to `stdout`. Flush `stdout` after every frame. All proxy errors/logs go strictly to `stderr`.

- [ ] **Step 4: Run full workspace test suite**

Run: `powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test --workspace"`
Expected: PASS — every single crate (`cad-types`, `cad-kernel-occt`, `cad-sketch`, `cad-tnp`, `cad-feature`, `cad-doc`, `cad-render`, `cad-mcp`, `cad-cli`) compiles with zero warnings and passes all unit + integration + M1 E2E acceptance tests!

- [ ] **Step 5: Commit**

```bash
git add crates/cad-mcp crates/cad-cli
git commit -m "feat(m1): complete M1 MCP toolset, Engine Daemon + stdio proxy, and multi-session E2E verification"
```

---

## Verification Summary (M1 Gate)

Before declaring M1 complete, run the full workspace test suite and smoke-test the CLI end-to-end:
```powershell
powershell -ExecutionPolicy Bypass -Command ". .\scripts\env.ps1; cargo test --workspace"
```
All tests across all 9 crates (`cad-types`, `cad-kernel-occt`, `cad-sketch`, `cad-tnp`, `cad-feature`, `cad-doc`, `cad-render`, `cad-mcp`, `cad-cli`) must exit `0`.
