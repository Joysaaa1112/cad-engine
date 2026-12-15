# M0: Toolchain & Vertical Spike Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build and verify the Windows native toolchain (Rust MSVC + prebuilt OCCT 7.8+ + `libslvs`) and prove the full vertical slice: Rust workspace → C++20 `cxx` `occt-shim` (filleted box + `HistoryReport` + `TessellatedMesh` + STEP roundtrip) → `cad-sketch` `libslvs` smoke solver → `rmcp` MCP server (`stdio` + Streamable HTTP) with multi-doc `doc_id` isolation.

**Architecture:** A Rust Cargo workspace (`cad-types`, `cad-kernel-occt`, `cad-sketch`, `cad-mcp`, `cad-cli`) bridges to a thin C++20 `cxx` shim (`cpp/occt-shim`) dynamically linked against prebuilt conda-forge OCCT 7.8+ DLLs, wraps `libslvs` behind a `SketchSolver` trait, and exposes a dual-transport `rmcp` MCP server (`stdio` + Streamable HTTP via `axum`). Per the `writing-plans` Scope Check, this plan covers Milestone M0 independently; M1–M4 each receive their own plan after M0 proves the native FFI stack on Windows.

**Tech Stack:** Rust (`x86_64-pc-windows-msvc`), MSVC 14.52 + CMake/Ninja (`C:\Program Files\Microsoft Visual Studio\18\Community`), `cxx` / `cxx-build`, conda-forge `occt` + `libclang`, `slvs`, `rmcp` 3.x, `axum`, `tokio`, `serde`, `schemars`, `dashmap`, `tracing`.

**Spec:** [docs/superpowers/specs/2026-12-15-cad-engine-design.md](file:///C:/Users/joysa/.gemini/antigravity/scratch/cad-engine/docs/superpowers/specs/2026-12-15-cad-engine-design.md)

## Global Constraints

- **Target OS:** Windows 10/11 x86_64 primary; Rust/C++ core code kept cross-platform (no Win32 APIs in core logic).
- **Units:** Internal canonical units `mm` and `rad`; MCP boundary defaults to `mm` and `deg` with explicit helpers (`deg_to_rad` / `rad_to_deg`).
- **Geometric tolerance:** Default linear `1e-6 mm`, angular `1e-9 rad`.
- **OCCT linking:** Dynamic linking (`.dll`) against prebuilt OCCT 7.8+ via `OCCT_DIR` / `OCCT_PREFIX` (never compile OCCT from source).
- **FFI exception isolation redline:** Every C++ shim function MUST catch `Standard_Failure`, `std::exception`, and `...` (with `OCC_CATCH_SIGNALS`) and return a structured `KernelError`; C++ exceptions MUST NEVER unwind across FFI or crash Rust.
- **`libslvs` licensing & abstraction:** Approved for internal team use (`GPL-3.0`); MUST stay behind the `SketchSolver` trait boundary.
- **`stdio` MCP hygiene:** NEVER write logs or debug prints to `stdout` in `stdio` mode; route all `tracing` output strictly to `stderr`.
- **Multi-document isolation:** MCP tools accept `doc_id` and isolate state per `doc_id` from M0 onward.

## Review Focus

1. **Invalid geometry or excessive fillet radius crossing C++ FFI** (`dx <= 0` or `fillet_radius >= min(dx,dy,dz)/2`) → must return `Err(KernelError)` cleanly without process abort or SEH crash (**pinned in Task 2 & Task 4 tests**).
2. **Missing OCCT runtime DLLs in Windows `PATH`** → environment/verification script must fail fast with an explicit missing-DLL error instead of opaque Windows exit code `0xC0000135` (**pinned in Task 1 verification script**).
3. **Out-of-bounds or empty topology history / tessellation mapping after fillet** → `HistoryReport` face indices and `TessellatedMesh.face_ranges` triangle ranges must be strictly in-bounds and cover all 26 faces of a filleted box (**pinned in Task 2 test**).
4. **Corrupt `stdout` framing in `stdio` MCP server** → logging/diagnostics in `cad-cli serve --stdio` must never emit non-JSON-RPC bytes to `stdout` (**pinned in Task 4 test**).
5. **Over-constrained / inconsistent 2D sketch constraints in `libslvs`** → solver must return `SketchSolveStatus::Inconsistent` or `OverConstrained` with non-empty `conflicting_constraints`, never panic or hang (**pinned in Task 3 test**).

---

## File Structure

| Path | Responsibility | Task |
| :--- | :--- | :--- |
| `.gitignore` | Ignore Rust `target/`, `.cache/`, temporary `.step`, editor files | Task 1 |
| `scripts/env.ps1` | Load MSVC 14.52 + CMake/Ninja + conda `cad-engine-deps` (`OCCT_PREFIX`, `OCCT_DIR`, `LIBCLANG_PATH`, `PATH`) & check required DLLs | Task 1 |
| `scripts/verify-toolchain.ps1` | Fast smoke check asserting `rustc`, `cargo`, `cl`, `cmake`, `TKernel.dll`, `libclang.dll` are ready | Task 1 |
| `Cargo.toml` | Workspace manifest (`cad-types`, `cad-kernel-occt`, `cad-sketch`, `cad-mcp`, `cad-cli`) | Task 1 |
| `crates/cad-types/Cargo.toml` | Shared types crate manifest (`serde`, `schemars`, `thiserror`, `uuid`) | Task 1 |
| `crates/cad-types/src/lib.rs` | Re-export `DocId`, units, errors, history, and mesh types | Task 1 |
| `crates/cad-types/src/units.rs` | `LINEAR_TOLERANCE_MM`, `ANGULAR_TOLERANCE_RAD`, `deg_to_rad`, `rad_to_deg` | Task 1 |
| `crates/cad-types/src/error.rs` | `KernelErrorCode`, `KernelError` | Task 1 |
| `crates/cad-types/src/history.rs` | `HistoryKind`, `HistoryEntry`, `HistoryReport` | Task 1 |
| `crates/cad-types/src/mesh.rs` | `FaceMeshRange`, `EdgePolyline`, `TessellatedMesh::validate_invariants()` | Task 1 |
| `crates/cad-types/tests/types_tests.rs` | Unit/mesh invariant & unit conversion tests | Task 1 |
| `cpp/occt-shim/include/shim_common.hpp` | `OCC_CATCH_SIGNALS` try/catch macro & `ShimStatus` mapping to `KernelErrorCode` | Task 2 |
| `cpp/occt-shim/include/shim_brep.hpp` | `cxx`-compatible structs & C++ declarations for `OcctShapeWrap`, box, fillet, mesh, STEP | Task 2 |
| `cpp/occt-shim/src/shim_brep.cpp` | OCCT implementation (`BRepPrimAPI_MakeBox`, `BRepFilletAPI_MakeFillet`, `HistoryReport`, `BRepMesh_IncrementalMesh`, `STEPControl_Writer/Reader`) | Task 2 |
| `crates/cad-kernel-occt/Cargo.toml` | `cxx` + `cxx-build` + `cad-types` manifest | Task 2 |
| `crates/cad-kernel-occt/build.rs` | `cxx_build::bridge` compiling `shim_brep.cpp` (`/std:c++20 /EHsc`) & auto-detecting OCCT 7.7/7.8 `.lib` names under `OCCT_PREFIX` | Task 2 |
| `crates/cad-kernel-occt/src/ffi.rs` | `#[cxx::bridge]` module declarations | Task 2 |
| `crates/cad-kernel-occt/src/lib.rs` | Safe `OcctShape` wrapper (`Send`, `Drop` via `UniquePtr`) & Rust API converting `ShimStatus` → `Result<_, KernelError>` | Task 2 |
| `crates/cad-kernel-occt/tests/brep_vertical_spike.rs` | Box, fillet history & mesh invariants, STEP roundtrip, and FFI error isolation tests | Task 2 |
| `crates/cad-sketch/Cargo.toml` | `slvs`, `cad-types`, `thiserror`, `serde` manifest | Task 3 |
| `crates/cad-sketch/src/model.rs` | `EntityId`, `ConstraintId`, `SketchEntity`, `SketchConstraint`, `SketchDoc` | Task 3 |
| `crates/cad-sketch/src/solver.rs` | `SketchSolveStatus`, `SketchSolveReport`, `pub trait SketchSolver: Send + Sync` | Task 3 |
| `crates/cad-sketch/src/slvs_backend.rs` | `SlvsSketchSolver` translating `SketchDoc` to `slvs::System` and mapping conflict IDs | Task 3 |
| `crates/cad-sketch/src/lib.rs` | Public module exports | Task 3 |
| `crates/cad-sketch/tests/slvs_smoke.rs` | Constrained rectangle, underconstrained DOF, and conflicting constraint tests | Task 3 |
| `crates/cad-mcp/Cargo.toml` | `rmcp`, `axum`, `tokio`, `dashmap`, `schemars`, `tracing`, `cad-types`, `cad-kernel-occt` | Task 4 |
| `crates/cad-mcp/src/registry.rs` | Thread-safe `SpikeDocRegistry` (`Arc<DashMap<DocId, Arc<tokio::sync::Mutex<SpikeDocEntry>>>>`) | Task 4 |
| `crates/cad-mcp/src/tools.rs` | `CadMcpServer` (`#[tool_router(server_handler)]`) with `spike_create_filleted_box`, `spike_export_step`, `spike_doc_list` | Task 4 |
| `crates/cad-mcp/src/http.rs` | `serve_http(addr, registry)` returning bound `SocketAddr` + shutdown handle | Task 4 |
| `crates/cad-mcp/src/lib.rs` | `serve_stdio(registry)` & `serve_http` exports | Task 4 |
| `crates/cad-mcp/tests/mcp_vertical_spike.rs` | Concurrent Streamable HTTP `doc_id` isolation test & FFI error recovery test | Task 4 |
| `crates/cad-cli/Cargo.toml` | Binary crate manifest (`clap`, `tokio`, `tracing-subscriber`, `cad-mcp`, `cad-kernel-occt`) | Task 4 |
| `crates/cad-cli/src/main.rs` | CLI subcommands `serve --stdio`, `serve --http --addr`, `spike-box` (`tracing` strictly to `stderr`) | Task 4 |
| `crates/cad-cli/tests/cli_stdio_spike.rs` | Subprocess `cad-cli serve --stdio` JSON-RPC framing hygiene & STEP export test (`CARGO_BIN_EXE_cad-cli`) | Task 4 |

---

### Task 1: Native Toolchain Setup, Conda OCCT/`libclang` Env & Workspace `cad-types` Bootstrap

**Files:**
- Create: `.gitignore`, `scripts/env.ps1`, `scripts/verify-toolchain.ps1`, `Cargo.toml`
- Create: `crates/cad-types/Cargo.toml`, `crates/cad-types/src/lib.rs`, `crates/cad-types/src/units.rs`, `crates/cad-types/src/error.rs`, `crates/cad-types/src/history.rs`, `crates/cad-types/src/mesh.rs`
- Test: `crates/cad-types/tests/types_tests.rs`

**Interfaces:**
- Consumes: Windows MSVC 14.52 (`C:\Program Files\Microsoft Visual Studio\18\Community`), `conda` (`D:\Apps\miniconda`), `winget`.
- Produces:
  - `scripts/env.ps1` (dot-sourced in every build/test shell to expose MSVC `cl.exe`, `cmake.exe`, `cargo.exe`, `OCCT_PREFIX`, `OCCT_DIR`, `LIBCLANG_PATH`, and OCCT DLLs on `PATH`).
  - `cad_types::{DocId, LINEAR_TOLERANCE_MM, ANGULAR_TOLERANCE_RAD, deg_to_rad, rad_to_deg, KernelErrorCode, KernelError, HistoryKind, HistoryEntry, HistoryReport, FaceMeshRange, EdgePolyline, TessellatedMesh}`.

- [ ] **Step 1: Initialize git repo and install native dependencies**

Run in `C:\Users\joysa\.gemini\antigravity\scratch\cad-engine` (create directory if needed):
```powershell
git init
winget install --id Rustlang.Rustup -e --accept-source-agreements --accept-package-agreements
# After reopening or updating PATH with $env:USERPROFILE\.cargo\bin:
rustup default stable-x86_64-pc-windows-msvc
conda create -y -n cad-engine-deps -c conda-forge occt libclang
```
Expected: `rustc --version` prints `x86_64-pc-windows-msvc` target toolchain and `D:\Apps\miniconda\envs\cad-engine-deps\Library\bin\TKernel.dll` + `libclang.dll` exist.

- [ ] **Step 2: Create `.gitignore`, `scripts/env.ps1`, and `scripts/verify-toolchain.ps1`**

`scripts/env.ps1` must:
1. Locate VS 18 Community (`C:\Program Files\Microsoft Visual Studio\18\Community\Common7\Tools\VsDevCmd.bat`) and import x64 MSVC environment variables if `cl.exe` is not already in `PATH`.
2. Add `$env:USERPROFILE\.cargo\bin` and `C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin` to `PATH`.
3. Resolve conda environment prefix dynamically via `conda info --base` (fallback `D:\Apps\miniconda`) → `<base>\envs\cad-engine-deps\Library` (overridable via `$env:CONDA_OCCT_LIBRARY`), set `OCCT_PREFIX`, `OCCT_DIR` (`$OCCT_PREFIX\cmake` or `$OCCT_PREFIX\lib\cmake\opencascade`), `LIBCLANG_PATH` (`$OCCT_PREFIX\bin`), and prepend `$OCCT_PREFIX\bin` to `PATH`.
4. **Fail fast (Review Focus #2):** Throw an explicit error naming the missing file if `TKernel.dll`, `TKFillet.dll`, or `libclang.dll` is absent in `$OCCT_PREFIX\bin`.

`scripts/verify-toolchain.ps1` dot-sources `scripts/env.ps1` and verifies `rustc`, `cargo`, `cl`, `cmake` exit 0.

- [ ] **Step 3: Run toolchain verification script**

Run: `powershell -ExecutionPolicy Bypass -File scripts/verify-toolchain.ps1`
Expected: `TOOLCHAIN OK` with exit code `0`.

- [ ] **Step 4: Write failing tests for `cad-types` (`crates/cad-types/tests/types_tests.rs`)**

```rust
use cad_types::{
    deg_to_rad, rad_to_deg, EdgePolyline, FaceMeshRange, KernelError, KernelErrorCode,
    TessellatedMesh, ANGULAR_TOLERANCE_RAD, LINEAR_TOLERANCE_MM,
};

#[test]
fn test_unit_conversions_and_tolerances() {
    assert!((LINEAR_TOLERANCE_MM - 1e-6).abs() < 1e-12);
    assert!((ANGULAR_TOLERANCE_RAD - 1e-9).abs() < 1e-15);
    assert!((deg_to_rad(180.0) - std::f64::consts::PI).abs() < 1e-12);
    assert!((rad_to_deg(std::f64::consts::PI) - 180.0).abs() < 1e-9);
}

#[test]
fn test_tessellated_mesh_validate_invariants_rejects_bad_ranges() {
    let valid = TessellatedMesh {
        positions: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        normals: vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0],
        indices: vec![0, 1, 2],
        face_ranges: vec![FaceMeshRange { face_index: 0, start_tri: 0, tri_count: 1 }],
        edge_polylines: vec![EdgePolyline { edge_index: 0, points: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0] }],
    };
    assert!(valid.validate_invariants().is_ok());

    let mut bad = valid.clone();
    bad.face_ranges[0].tri_count = 2; // out-of-bounds triangle index
    assert!(bad.validate_invariants().is_err());
}

#[test]
fn test_kernel_error_display_contains_code_and_message() {
    let err = KernelError::new(KernelErrorCode::InvalidInput, "dx must be positive");
    assert!(err.to_string().contains("dx must be positive"));
}
```

- [ ] **Step 5: Run test to verify it fails**

Run: `. .\scripts\env.ps1; cargo test -p cad-types`
Expected: FAIL because `Cargo.toml` and `crates/cad-types` do not exist yet.

- [ ] **Step 6: Create workspace `Cargo.toml` and `crates/cad-types`**

Implement in `crates/cad-types/src/`:
- `units.rs`: `pub const LINEAR_TOLERANCE_MM: f64 = 1e-6;`, `pub const ANGULAR_TOLERANCE_RAD: f64 = 1e-9;`, `pub fn deg_to_rad(deg: f64) -> f64`, `pub fn rad_to_deg(rad: f64) -> f64`.
- `error.rs`: `#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)] pub enum KernelErrorCode { InvalidInput, OcctFailure, StdException, UnknownCppException, IoError, EmptyShape }`, `#[derive(Debug, Clone, Error, Serialize, Deserialize, JsonSchema)] pub struct KernelError { pub code: KernelErrorCode, pub message: String }` with `KernelError::new(code, msg)`.
- `history.rs`: `HistoryKind { Modified, Generated, Deleted }`, `HistoryEntry { pub kind: HistoryKind, pub source_face_index: u32, pub target_face_indices: Vec<u32> }`, `HistoryReport { pub entries: Vec<HistoryEntry> }`.
- `mesh.rs`: `FaceMeshRange { pub face_index: u32, pub start_tri: u32, pub tri_count: u32 }`, `EdgePolyline { pub edge_index: u32, pub points: Vec<f32> }`, `TessellatedMesh` with `pub fn validate_invariants(&self) -> Result<(), String>` checking `positions.len() == normals.len()`, multiples of 3, `indices.len() % 3 == 0`, every index `< vertex_count`, and every `face_range` within `indices.len() / 3`.
- `lib.rs`: `#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)] pub struct DocId(pub String);` + `DocId::new_v4()` + module re-exports.

- [ ] **Step 7: Run `cad-types` tests to verify pass**

Run: `. .\scripts\env.ps1; cargo test -p cad-types`
Expected: PASS (3 passed, 0 failed).

- [ ] **Step 8: Commit Task 1**

```powershell
git add .gitignore scripts/ Cargo.toml crates/cad-types/
git commit -m "chore(m0): bootstrap toolchain env scripts and cad-types crate"
```

---

### Task 2: C++20 `occt-shim` & `cad-kernel-occt` `cxx` Bridge (Box, Fillet, History, Mesh, STEP)

**Files:**
- Create: `cpp/occt-shim/include/shim_common.hpp`, `cpp/occt-shim/include/shim_brep.hpp`, `cpp/occt-shim/src/shim_brep.cpp`
- Create: `crates/cad-kernel-occt/Cargo.toml`, `crates/cad-kernel-occt/build.rs`, `crates/cad-kernel-occt/src/ffi.rs`, `crates/cad-kernel-occt/src/lib.rs`
- Test: `crates/cad-kernel-occt/tests/brep_vertical_spike.rs`
- Modify: `Cargo.toml` (add `"crates/cad-kernel-occt"` to workspace `members`)

**Interfaces:**
- Consumes: `cad_types::{KernelError, KernelErrorCode, HistoryKind, HistoryEntry, HistoryReport, FaceMeshRange, EdgePolyline, TessellatedMesh}`.
- Produces:
  - `pub struct OcctShape` (`Send`, wraps `cxx::UniquePtr<ffi::OcctShapeWrap>`)
  - `OcctShape::make_box(dx: f64, dy: f64, dz: f64) -> Result<Self, KernelError>`
  - `OcctShape::fillet_all_edges(&self, radius: f64) -> Result<(Self, HistoryReport), KernelError>`
  - `OcctShape::tessellate(&self, linear_deflection: f64, angular_deflection_rad: f64) -> Result<TessellatedMesh, KernelError>`
  - `OcctShape::export_step(&self, path: &Path) -> Result<(), KernelError>`
  - `OcctShape::import_step(path: &Path) -> Result<Self, KernelError>`
  - `OcctShape::volume(&self) -> Result<f64, KernelError>`
  - `OcctShape::face_count(&self) -> usize`, `OcctShape::edge_count(&self) -> usize`

- [ ] **Step 1: Write failing integration tests (`crates/cad-kernel-occt/tests/brep_vertical_spike.rs`)**

```rust
use cad_kernel_occt::OcctShape;
use cad_types::HistoryKind;

#[test]
fn test_box_volume_and_topology_counts() {
    let shape = OcctShape::make_box(10.0, 20.0, 30.0).expect("box should succeed");
    assert_eq!(shape.face_count(), 6);
    assert_eq!(shape.edge_count(), 12);
    let vol = shape.volume().expect("volume should succeed");
    assert!((vol - 6000.0).abs() < 1e-3);
}

#[test]
fn test_fillet_box_history_and_mesh_invariants() {
    let box_shape = OcctShape::make_box(10.0, 20.0, 30.0).unwrap();
    let (filleted, history) = box_shape.fillet_all_edges(2.0).expect("fillet should succeed");
    assert_eq!(filleted.face_count(), 26); // 6 box faces + 12 edge fillets + 8 corner blends

    let modified_count = history.entries.iter().filter(|e| e.kind == HistoryKind::Modified).count();
    let generated_count = history.entries.iter().filter(|e| e.kind == HistoryKind::Generated).count();
    assert_eq!(modified_count, 6);
    assert!(generated_count >= 12);
    for entry in &history.entries {
        assert!((entry.source_face_index as usize) < 6);
        for &target in &entry.target_face_indices {
            assert!((target as usize) < 26);
        }
    }

    let mesh = filleted.tessellate(0.05, 0.25).expect("tessellate should succeed");
    assert!(mesh.validate_invariants().is_ok());
    assert_eq!(mesh.face_ranges.len(), 26);
    assert!(!mesh.edge_polylines.is_empty());
}

#[test]
fn test_step_export_and_reimport_roundtrip() {
    let (filleted, _) = OcctShape::make_box(10.0, 20.0, 30.0).unwrap().fillet_all_edges(1.5).unwrap();
    let tmp = std::env::temp_dir().join("cad_engine_m0_spike.step");
    filleted.export_step(&tmp).expect("export step should succeed");
    let text = std::fs::read_to_string(&tmp).unwrap();
    assert!(text.contains("ISO-10303-21"));

    let reimported = OcctShape::import_step(&tmp).expect("import step should succeed");
    assert_eq!(reimported.face_count(), 26);
    assert!((reimported.volume().unwrap() - filleted.volume().unwrap()).abs() < 1e-2);
    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn test_invalid_geometry_returns_err_never_aborts() {
    let err_box = OcctShape::make_box(-5.0, 20.0, 30.0);
    assert!(err_box.is_err());

    let box_shape = OcctShape::make_box(10.0, 10.0, 10.0).unwrap();
    let err_fillet = box_shape.fillet_all_edges(100.0);
    assert!(err_fillet.is_err());
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `. .\scripts\env.ps1; cargo test -p cad-kernel-occt`
Expected: FAIL because `cad-kernel-occt` crate does not exist yet.

- [ ] **Step 3: Implement C++20 `cpp/occt-shim` (`shim_common.hpp`, `shim_brep.hpp`, `shim_brep.cpp`)**

Key implementation requirements:
- `shim_common.hpp`: define `ShimErrorCode` enum matching `KernelErrorCode` and `SHIM_TRY_BEGIN` / `SHIM_TRY_END(status)` wrapping `OCC_CATCH_SIGNALS` + `Standard_Failure` + `std::exception` + `...`.
- `shim_brep.hpp` & `shim_brep.cpp`:
  - `OcctShapeWrap` holds `TopoDS_Shape shape;`;
  - `make_box`: validate `dx > 0 && dy > 0 && dz > 0` before calling `BRepPrimAPI_MakeBox`, verify `builder.IsDone()`, wrap in `std::unique_ptr<OcctShapeWrap>`;
  - `fillet_all_edges`: validate `radius > 0`, add all `TopAbs_EDGE` edges to `BRepFilletAPI_MakeFillet`, check `builder.IsDone()`, build `TopTools_IndexedMapOfShape` for input faces and output faces (`TopExp::MapShapes`), extract `Modified` and `Generated` face index transitions; **note OCCT behavior**: `BRepFilletAPI_MakeFillet` generates fillet faces from edges (`Generated(edge)`), so record `Generated` entries keyed by both input face adjacency (e.g., first adjacent face index of that edge) or edge-adjacent face indices so every `HistoryEntry.source_face_index < 6` and `target_face_indices < 26`;
  - `tessellate`: run `BRepMesh_IncrementalMesh(shape, linear_deflection, Standard_False, angular_deflection_rad, Standard_True)`, iterate `TopExp::MapShapes(shape, TopAbs_FACE, faces)` to collect per-face triangles (`BRep_Tool::Triangulation`) with face orientation respected, and `TopExp::MapShapes(shape, TopAbs_EDGE, edges)` with `BRepAdaptor_Curve` + `GCPnts_UniformDeflection` to extract `EdgePolyline` points;
  - `export_step` / `import_step`: use `STEPControl_Writer` (`STEPControl_AsIs`, `Interface_Static::SetCVal("write.step.unit", "MM")`) and `STEPControl_Reader`;
  - `volume`: `GProp_GProps` + `BRepGProp::VolumeProperties`.

- [ ] **Step 4: Implement `crates/cad-kernel-occt` (`build.rs`, `src/ffi.rs`, `src/lib.rs`)**

- `build.rs`: read `OCCT_PREFIX` (fallback `OCCT_DIR`), configure `cxx_build::bridge("src/ffi.rs")` with `.file("../../cpp/occt-shim/src/shim_brep.cpp")`, `.include("../../cpp/occt-shim/include")`, `.include(occt_include)`, `.flag_if_supported("/std:c++20")`, `.flag_if_supported("/EHsc")`, add `cargo:rustc-link-search=native=<occt_lib>`, and dynamically link the OCCT libraries that exist in `<occt_lib>` (checking `TKDESTEP` vs `TKSTEP` for OCCT 7.8 vs 7.7 compatibility).
- `src/ffi.rs`: `#[cxx::bridge]` exposing `ShimStatus`, `ShimHistoryEntry`, `ShimFaceRange`, `ShimEdgePolyline`, `ShimMeshData`, and opaque `OcctShapeWrap`.
- `src/lib.rs`: safe `OcctShape` implementing `Send` (safe because no mutable OCCT builder escapes FFI and each `UniquePtr<OcctShapeWrap>` is exclusively owned), mapping `ShimStatus` errors to `KernelError`.

- [ ] **Step 5: Run `cad-kernel-occt` tests to verify pass**

Run: `. .\scripts\env.ps1; cargo test -p cad-kernel-occt -- --nocapture`
Expected: PASS (all 4 tests green, zero SEH aborts).

- [ ] **Step 6: Commit Task 2**

```powershell
git add Cargo.toml cpp/occt-shim/ crates/cad-kernel-occt/
git commit -m "feat(m0): add cxx occt-shim and cad-kernel-occt vertical slice"
```

---

### Task 3: `cad-sketch` `SketchSolver` Trait & `libslvs` Smoke Backend

**Files:**
- Create: `crates/cad-sketch/Cargo.toml`, `crates/cad-sketch/src/model.rs`, `crates/cad-sketch/src/solver.rs`, `crates/cad-sketch/src/slvs_backend.rs`, `crates/cad-sketch/src/lib.rs`
- Test: `crates/cad-sketch/tests/slvs_smoke.rs`
- Modify: `Cargo.toml` (add `"crates/cad-sketch"` to workspace `members`)

**Interfaces:**
- Consumes: `cad_types::LINEAR_TOLERANCE_MM`.
- Produces:
  - `EntityId(pub u32)`, `ConstraintId(pub u32)`
  - `SketchEntity::{Point, Line, Circle}`, `SketchConstraint::{FixPoint, Coincident, Horizontal, Vertical, Distance, Radius}`
  - `SketchDoc { pub entities: Vec<SketchEntity>, pub constraints: Vec<SketchConstraint> }`
  - `SketchSolveStatus::{FullyConstrained, UnderConstrained, OverConstrained, Inconsistent, Failed}`
  - `SketchSolveReport { pub status: SketchSolveStatus, pub dof: i32, pub conflicting_constraints: Vec<ConstraintId>, pub solved_points: HashMap<EntityId, [f64; 2]> }`
  - `pub trait SketchSolver: Send + Sync { fn solve(&self, sketch: &SketchDoc) -> SketchSolveReport; }`
  - `pub struct SlvsSketchSolver;`

- [ ] **Step 1: Write failing solver tests (`crates/cad-sketch/tests/slvs_smoke.rs`)**

```rust
use cad_sketch::{
    ConstraintId, EntityId, SketchConstraint, SketchDoc, SketchEntity, SketchSolveStatus,
    SketchSolver, SlvsSketchSolver,
};

#[test]
fn test_constrained_rectangle_solves_to_zero_dof() {
    // Helper `build_rect_doc(w, h)` creates EntityId(1..=4) in CCW order starting at (0,0),
    // fixes EntityId(1) at (0,0), constrains bottom/top Horizontal, left/right Vertical,
    // Distance(p1=1, p2=2, w), Distance(p1=2, p2=3, h) -> EntityId(3) is top-right (w, h).
    let doc = build_rect_doc(40.0, 25.0);
    let report = SlvsSketchSolver.solve(&doc);
    assert_eq!(report.status, SketchSolveStatus::FullyConstrained);
    assert_eq!(report.dof, 0);
    let p2 = report.solved_points[&EntityId(3)];
    assert!((p2[0] - 40.0).abs() < 1e-5 && (p2[1] - 25.0).abs() < 1e-5);
}

#[test]
fn test_underconstrained_line_reports_positive_dof() {
    let doc = SketchDoc {
        entities: vec![
            SketchEntity::Point { id: EntityId(1), x: 0.0, y: 0.0 },
            SketchEntity::Point { id: EntityId(2), x: 10.0, y: 5.0 },
            SketchEntity::Line { id: EntityId(3), start: EntityId(1), end: EntityId(2) },
        ],
        constraints: vec![SketchConstraint::FixPoint { id: ConstraintId(1), point: EntityId(1) }],
    };
    let report = SlvsSketchSolver.solve(&doc);
    assert_eq!(report.status, SketchSolveStatus::UnderConstrained);
    assert_eq!(report.dof, 2);
}

#[test]
fn test_conflicting_constraints_return_inconsistent_with_ids() {
    let doc = SketchDoc {
        entities: vec![
            SketchEntity::Point { id: EntityId(1), x: 0.0, y: 0.0 },
            SketchEntity::Point { id: EntityId(2), x: 10.0, y: 0.0 },
        ],
        constraints: vec![
            SketchConstraint::FixPoint { id: ConstraintId(1), point: EntityId(1) },
            SketchConstraint::Horizontal { id: ConstraintId(2), p1: EntityId(1), p2: EntityId(2) },
            SketchConstraint::Distance { id: ConstraintId(3), p1: EntityId(1), p2: EntityId(2), value: 10.0 },
            SketchConstraint::Distance { id: ConstraintId(4), p1: EntityId(1), p2: EntityId(2), value: 25.0 },
        ],
    };
    let report = SlvsSketchSolver.solve(&doc);
    assert!(matches!(
        report.status,
        SketchSolveStatus::Inconsistent | SketchSolveStatus::OverConstrained
    ));
    assert!(!report.conflicting_constraints.is_empty());
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `. .\scripts\env.ps1; cargo test -p cad-sketch`
Expected: FAIL because `cad-sketch` crate does not exist yet.

- [ ] **Step 3: Implement `cad-sketch` (`model.rs`, `solver.rs`, `slvs_backend.rs`, `lib.rs`)**

Approach in `slvs_backend.rs`:
- Create a `slvs::System::new()` with group `g1` (2D workplane at origin with identity XY quaternion) and group `g2` (sketch entities);
- Map `EntityId` → `slvs` entity handle, and track `slvs` constraint handle → `ConstraintId`;
- Call `sys.solve(&g2)` with `find_redundant = true` (or `calculate_dof` / `SolveResult::Fail` failed-constraints list) to populate `dof`, `SketchSolveStatus`, `conflicting_constraints`, and updated `solved_points`.
- Keep all `slvs` types private inside `slvs_backend.rs` so `SketchSolver` trait remains completely decoupled.

- [ ] **Step 4: Run `cad-sketch` tests to verify pass**

Run: `. .\scripts\env.ps1; cargo test -p cad-sketch`
Expected: PASS (3 passed, 0 failed).

- [ ] **Step 5: Commit Task 3**

```powershell
git add Cargo.toml crates/cad-sketch/
git commit -m "feat(m0): add cad-sketch SketchSolver trait and libslvs smoke backend"
```

---

### Task 4: `cad-mcp` (`rmcp` `stdio` + Streamable HTTP) & `cad-cli` End-to-End Spike

**Files:**
- Create: `crates/cad-mcp/Cargo.toml`, `crates/cad-mcp/src/registry.rs`, `crates/cad-mcp/src/tools.rs`, `crates/cad-mcp/src/http.rs`, `crates/cad-mcp/src/lib.rs`
- Create: `crates/cad-cli/Cargo.toml`, `crates/cad-cli/src/main.rs`
- Test: `crates/cad-mcp/tests/mcp_vertical_spike.rs`, `crates/cad-cli/tests/cli_stdio_spike.rs`
- Modify: `Cargo.toml` (add `"crates/cad-mcp"`, `"crates/cad-cli"` to workspace `members`)

**Interfaces:**
- Consumes: `cad_types::{DocId, KernelError}`, `cad_kernel_occt::OcctShape`.
- Produces:
  - `SpikeDocEntry { pub shape: OcctShape, pub dx: f64, pub dy: f64, pub dz: f64, pub fillet_radius: f64 }`
  - `SpikeDocRegistry` (thread-safe `Arc<DashMap<DocId, Arc<tokio::sync::Mutex<SpikeDocEntry>>>>`)
  - `CadMcpServer` (`rmcp` `#[tool_router(server_handler)]`) exposing:
    - `spike_create_filleted_box { doc_id?: String, dx: f64, dy: f64, dz: f64, fillet_radius: f64 } -> { doc_id, face_count, edge_count, volume_mm3, history_entries }`
    - `spike_export_step { doc_id: String, path: String } -> { doc_id, path, bytes }`
    - `spike_doc_list {} -> { doc_ids: Vec<String> }`
  - `serve_stdio(registry: SpikeDocRegistry) -> anyhow::Result<()>`
  - `serve_http(addr: SocketAddr, registry: SpikeDocRegistry) -> anyhow::Result<(SocketAddr, oneshot::Sender<()>)>`
  - `cad-cli` commands: `serve --stdio`, `serve --http --addr 127.0.0.1:8765`, `spike-box --dx <f64> --dy <f64> --dz <f64> --fillet <f64> --out <path>`

- [ ] **Step 1: Write failing integration tests (`crates/cad-mcp/tests/mcp_vertical_spike.rs` & `crates/cad-cli/tests/cli_stdio_spike.rs`)**

Write three tests across the two crates:
1. In `crates/cad-cli/tests/cli_stdio_spike.rs` (`test_stdio_mcp_framing_has_zero_stdout_noise_and_exports_step`):
   - Spawns `env!("CARGO_BIN_EXE_cad-cli")` with `serve --stdio`;
   - Writes JSON-RPC `initialize`, `notifications/initialized`, `tools/list`, `tools/call(spike_create_filleted_box)`, `tools/call(spike_export_step)` to child `stdin`;
   - Asserts every single non-empty line read from child `stdout` parses cleanly as JSON (`serde_json::Value`) — pinning Review Focus #4;
   - Asserts `.step` file exists, contains `"ISO-10303-21"`, and tool call completes in `< 2000ms`.
2. In `crates/cad-mcp/tests/mcp_vertical_spike.rs` (`test_streamable_http_mcp_two_parallel_docs_isolated`):
   - Starts `serve_http("127.0.0.1:0".parse().unwrap(), SpikeDocRegistry::new())`;
   - Sends two concurrent Streamable HTTP `tools/call` sequences creating `10x10x10 (r=1)` and `30x20x10 (r=2)`;
   - Asserts two distinct `doc_id`s are returned, `spike_doc_list` contains both, and their volumes match `10^3` vs `30*20*10` minus fillet adjustments independently.
3. In `crates/cad-mcp/tests/mcp_vertical_spike.rs` (`test_mcp_invalid_fillet_returns_error_and_server_stays_healthy`):
   - Calls `spike_create_filleted_box` with `fillet_radius: 999.0`;
   - Asserts MCP response returns `isError: true` (or JSON-RPC/tool error string) without killing the server, then immediately calls a valid `10x10x10 (r=1)` on the same server and asserts success (Review Focus #1).

- [ ] **Step 2: Run tests to verify they fail**

Run: `. .\scripts\env.ps1; cargo test -p cad-mcp; cargo test -p cad-cli`
Expected: FAIL because `cad-mcp` and `cad-cli` crates do not exist yet.

- [ ] **Step 3: Implement `crates/cad-mcp` (`registry.rs`, `tools.rs`, `http.rs`, `lib.rs`)**

Key implementation notes:
- Use `rmcp` 3.x with features `["server", "macros", "transport-io", "transport-streamable-http-server"]`.
- `registry.rs`: `SpikeDocRegistry` wraps `Arc<DashMap<DocId, Arc<tokio::sync::Mutex<SpikeDocEntry>>>>` (`OcctShape` is `Send`, so `tokio::sync::Mutex<SpikeDocEntry>` makes it `Sync`-safe across async handlers).
- `tools.rs`: wrap blocking OCCT `make_box` + `fillet_all_edges` + `export_step` inside `tokio::task::spawn_blocking` so async MCP runtime never blocks; convert `KernelError` into `rmcp::ErrorData` / `CallToolResult::error(...)`.
- `http.rs`: mount `rmcp` Streamable HTTP service onto `axum::Router` at `/mcp`, bind `TcpListener::bind(addr)`, return `(local_addr, shutdown_tx)`.

- [ ] **Step 4: Implement `crates/cad-cli` (`Cargo.toml`, `src/main.rs`)**

- Parse CLI with `clap` (`serve --stdio`, `serve --http --addr`, `spike-box`).
- Initialize `tracing_subscriber` writing exclusively to `std::io::stderr` (`with_writer(std::io::stderr)`), never `stdout`.
- `spike-box` runs `OcctShape::make_box` → `fillet_all_edges` → `export_step`, printing elapsed milliseconds and volume/face count.

- [ ] **Step 5: Run full workspace tests & CLI smoke check**

Run:
```powershell
. .\scripts\env.ps1
cargo test --workspace -- --nocapture
cargo run -p cad-cli -- spike-box --dx 30 --dy 20 --dz 10 --fillet 2 --out target/spike_cli.step
```
Expected: All tests across `cad-types`, `cad-kernel-occt`, `cad-sketch`, `cad-mcp` PASS; `target/spike_cli.step` is created and `spike-box` exits `0` in tens of milliseconds.

- [ ] **Step 6: Commit Task 4**

```powershell
git add Cargo.toml crates/cad-mcp/ crates/cad-cli/
git commit -m "feat(m0): add rmcp dual-transport MCP server and cad-cli spike"
```

---

## M0 Acceptance Checklist
- [ ] `scripts/verify-toolchain.ps1` passes cleanly on Windows MSVC + prebuilt OCCT + `libclang`.
- [ ] `cargo test --workspace` passes all unit & integration tests (box/fillet/history/mesh/STEP, `libslvs` 2D constraints, `stdio` & Streamable HTTP MCP isolation, FFI error recovery).
- [ ] `cad-cli spike-box` exports a valid `.step` file verifiable in external CAD viewers (SolidWorks / FreeCAD).
