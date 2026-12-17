# M3 SolidWorks-Level Features & Direct Editing Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver SolidWorks-grade 2D sketch splines/external 3D projections, extended datum/extrude/revolve options, sweep/loft/shell/draft/rib/hole-wizard/patterns/mirror/split/variable-fillet/chamfer-variants, dependency-scoped LRU incremental rebuilds, and history-free imported STEP direct editing across C++ OCCT shim, Rust kernel/doc/MCP crates, and Tauri/Three.js viewport metadata.

**Architecture:** All geometric operations live behind exception-safe `cxx` FFI functions in `cpp/occt-shim` wrapped by safe Rust `OcctShape` methods in `cad-kernel-occt`, while topological lineage propagates deterministically through `cad-tnp` (`TopoRole` + `HistoryReport`) and parametric evaluation executes via `cad-feature` + `cad-doc`. Strict **C → A Decoupling Iron Law** guarantees `cad-doc` remains the single typed Command/Query boundary shared by `cad-mcp` and `apps/viewport`.

**Tech Stack:** C++20 / OpenCASCADE (OCCT 7.8+ dynamic DLLs: `TKPrim`, `TKBO`, `TKBool`, `TKFillet`, `TKOffset`, `TKFeat`, `TKGeomAlgo`, `TKShHealing`, `TKSTEP`), `cxx`, `slvs` (`libslvs`), Rust workspace (`cad-types`, `cad-kernel-occt`, `cad-sketch`, `cad-tnp`, `cad-feature`, `cad-doc`, `cad-mcp`), `tokio`, `rmcp`, `axum`, TypeScript/React/Vitest (`apps/viewport`).

**Spec:** [2026-12-15-cad-engine-design.md](../specs/2026-12-15-cad-engine-design.md)

---

## Global Constraints

- **Target platform & portability:** Windows 10/11 x86_64 priority; all core Rust crates and C++ shim remain cross-platform (no Win32 APIs in business logic).
- **Dynamic OCCT linking:** Dynamically link prebuilt OCCT 7.8+ DLLs (`TKernel`, `TKMath`, `TKG2d`, `TKG3d`, `TKGeomBase`, `TKBRep`, `TKGeomAlgo`, `TKTopAlgo`, `TKPrim`, `TKBO`, `TKBool`, `TKFillet`, `TKOffset`, `TKFeat`, `TKMesh`, `TKShHealing`, `TKXSBase`, `TKDE`, `TKDESTEP`, `TKSTEP*`) already wired in `crates/cad-kernel-occt/build.rs`.
- **FFI Exception Red Line:** Every `extern "C++"` / `cxx` entry in `cpp/occt-shim` MUST wrap OCCT calls in `try { OCC_CATCH_SIGNALS ... } catch (const Standard_Failure& e) ... catch (const std::exception& e) ... catch (...)` and check `.IsDone()` + `BRepCheck_Analyzer`, returning structured `ShimStatus` (`Ok` / `InvalidInput` / `OcctFailure` / `StdException` / `UnknownCppException` / `EmptyShape`) — zero C++ exceptions may cross the FFI boundary.
- **Units, Coordinates & Tolerances:** Internal canonical units `mm` and `rad`; MCP/UI external units `mm` and `deg`; right-handed `+Z` up (`XY` top, `XZ` front, `YZ` right); linear tolerance `1e-6 mm` (`LINEAR_TOLERANCE_MM`), angular tolerance `1e-9 rad` (`ANGULAR_TOLERANCE_RAD`).
- **C → A Decoupling Iron Law:** All document mutations, rebuilds, selection updates, and queries go exclusively through `cad-doc` (`DocCommand` / `DocQuery`). Neither `cad-mcp` nor `apps/viewport` performs geometry construction, constraint assembly, TNP resolution, or tree scheduling.
- **Headless Workspace Invariant:** Root `Cargo.toml` keeps `exclude = ["apps/viewport/src-tauri"]` with zero GUI crates inside the headless Rust workspace.
- **Backward Compatibility:** Every new field added to existing `FeatureKind`, `ExtrudeOp`, `SketchEntity`, `SketchMacro`, `TreeSummaryFeature`, `ProjectFile`, or WebSocket DTOs MUST carry `#[serde(default)]` (or preserve existing variants unchanged) so M1/M2 `.scadproj` files deserialize cleanly.

## Review Focus

1. **Shell wall >= half thickness / invalid Draft self-intersection:** `shell_solid` or `draft_faces` with overly thick wall or invalid neutral angle MUST return `DocError::Kernel(KernelError)` cleanly (zero C++ abort/crash), and `tx_apply` MUST roll back atomically to the pre-transaction state (pinned in Task 3 & Task 7).
2. **Broken downstream topological reference (`BrokenReference`):** Modifying an upstream dimension so an edge/face referenced by a downstream `Fillet`, `OffsetFace`, `DeleteFace`, or `ExternalRef` is deleted MUST fail loud with `DocError::BrokenReference { feature_id, param_name, missing_ref, candidate_alternatives }` rather than silently targeting an adjacent neighbor (pinned in Task 6 & Task 7 & Task 9).
3. **Dependency-scoped LRU snapshot caching:** Editing a downstream feature (e.g., `Rib` or `HoleWizard`) or an unrelated global parameter MUST hit cached upstream `FeatureSnapshotCache` entries (`RebuildReport.cache_hits` contains upstream features while `rebuilt_features` excludes them) (pinned in Task 7 & Task 9).
4. **Degenerate B-Spline or twisted multi-section Loft:** Zero-length/coincident control points in `SketchEntity::Spline` MUST return structured `InvalidInput`/`ProfileExtractionFailed`, and multi-section `loft_profiles` MUST enable `BRepOffsetAPI_ThruSections::CheckCompatibility(Standard_True)` to avoid inverted/self-twisted lofts (pinned in Task 1 & Task 4).
5. **History-free STEP Direct Editing + `.scadproj` persistence:** `DeleteFace` + `OffsetFace` on an imported STEP solid followed by sketch-on-face (`ExternalRef`) and direct chamfer/fillet MUST propagate `TopoRole::Imported(hash)` lineage through `HistoryReport` cleanly and survive `.scadproj` save/open round-trip (pinned in Task 5 & Task 6 & Task 9).

---

## File Structure Map

| Crate / Area | Files Created or Modified | Responsibility |
| :--- | :--- | :--- |
| `crates/cad-types` | `src/profile.rs`, `src/tnp.rs` | `ProfileCurve2D::BSpline`, `OpenPath2D`, M3 `TopoRole` variants & stable hashing |
| `cpp/occt-shim` | `include/shim_ops.hpp`, `src/shim_ops.cpp`, `include/shim_advanced_ops.hpp`, `src/shim_advanced_ops.cpp`, `include/shim_sweep_loft.hpp`, `src/shim_sweep_loft.cpp`, `include/shim_direct_edit.hpp`, `src/shim_direct_edit.cpp` | Spline/projection helpers; `shell_solid`, `draft_faces`, `make_rib`, `make_hole_wizard_tool`; `sweep_profile`, `loft_profiles`, variable/face/full-round fillets, angle/vertex chamfers, transform/mirror/split; `offset_faces`, `delete_faces` |
| `crates/cad-kernel-occt` | `build.rs`, `src/ffi.rs`, `src/lib.rs` | Compile new shim `.cpp` files, expose `cxx` bridge bindings & safe Rust `OcctShape` methods + `ProjectedSketchGeometry` |
| `crates/cad-sketch` | `src/model.rs`, `src/slvs_backend.rs`, `src/profile.rs` | `SketchEntity::{Spline, ExternalRef}`, `SketchMacro::SlotArc`, spline/external-ref `libslvs` handling, spline-aware closed profile & `extract_open_paths` |
| `crates/cad-tnp` | `src/lib.rs`, `src/topo_map.rs`, `src/propagate.rs`, `src/resolve.rs` | M3 `TopoRole` kind inference, `GeneratedRoleHint` extensions, sweep/loft/pattern/mirror `TopoMap` builders & lineage propagation |
| `crates/cad-feature` | `src/model.rs`, `src/expr.rs`, `src/rebuild.rs` | Extended datum system, advanced extrude/revolve conditions, all M3 `FeatureKind` variants + `ThreadSpec`, `ExternalRef` auto-reprojection, dependency-scoped `FeatureSnapshotCache` |
| `crates/cad-doc` | `src/commands.rs`, `src/actor.rs`, `src/project.rs` | `TreeSummaryFeature.kind_name`, thread metadata in `TreeSummaryFeature` & `Tree`, `.scadproj` M1/M2 backwards-compat + M3 persistence tests |
| `crates/cad-mcp` | `src/ws_protocol.rs`, `src/ws.rs`, `tests/m3_industrial_parts_e2e.rs` | Propagate `kind_name` & `hole_threads` over `/ws` `DocState`, full M3 industrial benchmark E2E acceptance suite |
| `apps/viewport` | `src/protocol/types.ts`, `src/components/FeatureTreePanel.tsx`, `src/components/InspectorPanel.tsx`, `src/components/uiHelpers.ts`, `src/components/__tests__/uiHelpers.test.ts` | M3 feature badges, `HoleWizard` thread metadata readout, structured `BrokenReference` error display |

---

### Task 1: 2D Sketch Splines, Arc Slots, Open Paths & External 3D Projections

**Files:**
- Modify: `crates/cad-types/src/profile.rs`
- Modify: `crates/cad-sketch/src/model.rs`
- Modify: `crates/cad-sketch/src/slvs_backend.rs`
- Modify: `crates/cad-sketch/src/profile.rs`
- Modify: `cpp/occt-shim/include/shim_ops.hpp`
- Modify: `cpp/occt-shim/src/shim_ops.cpp`
- Modify: `crates/cad-kernel-occt/src/ffi.rs`
- Modify: `crates/cad-kernel-occt/src/lib.rs`

**Interfaces:**
- Produces (`cad-types`):
  - `ProfileCurve2D::BSpline { control_pts: Vec<[f64; 2]>, degree: u32, closed: bool, entity_id: u32, seg_idx: u32 }` (change `ProfileCurve2D` from `Copy` to `Clone`; keep `#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]`)
  - `pub struct OpenPath2D { pub curves: Vec<ProfileCurve2D> }`
- Produces (`cad-sketch`):
  - `SketchEntity::Spline { id: EntityId, control_pts: Vec<EntityId>, degree: u32, closed: bool, #[serde(default)] interpolated: bool, #[serde(default)] construction: bool }`
  - `SketchEntity::ExternalRef { id: EntityId, target: cad_types::TopoRef, projected_kind: cad_types::CurveKind, #[serde(default)] projected_pts: Vec<[f64; 2]>, #[serde(default)] construction: bool }`
  - `SketchMacro::SlotArc { cx: f64, cy: f64, radius: DimValue, start_angle_deg: f64, sweep_angle_deg: f64, slot_radius: DimValue, #[serde(default)] construction: bool }`
  - `pub fn extract_open_paths(sketch: &SketchDoc, report: &SketchSolveReport) -> Result<Vec<OpenPath2D>, String>`
- Produces (`cad-kernel-occt`):
  - `pub enum Projected2DKind { Point([f64; 2]), Segment([f64; 2], [f64; 2]), Circle { center: [f64; 2], radius: f64 }, Spline(Vec<[f64; 2]>) }`
  - `OcctShape::project_topo_to_plane(&self, kind: TopoKind, index: u32, plane: &Plane3D) -> Result<Projected2DKind, KernelError>`

- [ ] **Step 1: Write failing tests in `cad-sketch` and `cad-kernel-occt`**

Add unit tests to `crates/cad-sketch/src/profile.rs` (`mod tests`) and `crates/cad-kernel-occt/tests/occt_spike.rs`:
1. `spline_profile_and_open_path_extract_cleanly`: builds a closed `Spline` (`degree: 3`, `closed: true`, 4 control `Point`s) + an open `Line`+`Arc` chain in a second sketch, solves via `SlvsSketchSolver`, asserts `extract_profiles` returns 1 closed `Profile2D` containing `ProfileCurve2D::BSpline` and `extract_open_paths` returns 1 open `OpenPath2D` for the open path; asserts degenerate 2-point `Spline` returns `Err`.
2. `slot_arc_macro_expands_tangent_closed_loop`: expands `SketchMacro::SlotArc` and verifies `extract_profiles` extracts 1 closed profile with positive area.
3. `project_3d_edge_onto_sketch_plane`: creates a `50x30x20` box, calls `OcctShape::project_topo_to_plane(TopoKind::Edge, ...)` on a top edge onto an offset `XY` plane, and asserts `Projected2DKind::Segment` coordinates match the 2D projection within `1e-5 mm`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p cad-sketch -p cad-kernel-occt --offline`
Expected: FAIL (missing `ProfileCurve2D::BSpline`, `OpenPath2D`, `SketchEntity::Spline`, `SlotArc`, `extract_open_paths`, `project_topo_to_plane`).

- [ ] **Step 3: Implement Task 1 changes across `cad-types`, `cad-sketch`, `cpp/occt-shim`, and `cad-kernel-occt`**

1. In `crates/cad-types/src/profile.rs`: add `ProfileCurve2D::BSpline` (derive `Clone` instead of `Copy` on `ProfileCurve2D`), export `OpenPath2D`, and re-export `OpenPath2D` from `cad-types/src/lib.rs`.
2. In `crates/cad-sketch/src/model.rs`: add `SketchEntity::Spline`, `SketchEntity::ExternalRef`, and `SketchMacro::SlotArc`; update `EntityId` / `is_construction()` match arms and macro expander (`SlotArc` expands into 2 concentric arc centerlines, 2 endpoint arcs, tangent/coincident/fix/radius constraints).
3. In `crates/cad-sketch/src/slvs_backend.rs`: register `Spline.control_pts` `Point` entities cleanly so `libslvs` solves control point constraints (plus endpoint G1 tangent constraints against `Line`/`Arc` via tangent unit directions or point-line collinearity when used) and validate minimum control point count (`>= degree + 1` or `>= 2` when `interpolated`); treat `ExternalRef` as fixed solved reference coordinates (`WhereDragged` points / fixed segment).
4. In `crates/cad-sketch/src/profile.rs`: handle `Spline` (both open & `closed: true` closed-loop profiles via `ProfileCurve2D::BSpline`) and `ExternalRef` segments when non-construction, add `extract_open_paths(sketch, report)` for sweep paths & open rib sketches, and validate degenerate splines (all coincident control points -> error).
5. In `cpp/occt-shim/src/shim_ops.cpp` (`extrude_wire` / curve builder helper): handle `ShimProfileCurveKind::BSpline` via `Geom2d_BSplineCurve` / `Geom_BSplineCurve` (`GeomAPI_PointsToBSpline` when interpolated or poles/knots uniform B-spline when control points) projected onto `gp_Pln`, and implement `project_topo_to_plane` projecting a `TopoDS_Edge` or `TopoDS_Vertex` orthogonally onto `PlaneFrame` (`HLRBRep` / `GeomProjLib::ProjectOnPlane` or `BRepAdaptor_Curve` sampling for projected line/circle/spline). Keep all C++ calls wrapped in `SHIM_TRY` / `BRepCheck_Analyzer`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p cad-types -p cad-sketch -p cad-kernel-occt --offline`
Expected: PASS (0 failures).

- [ ] **Step 5: Commit**

```powershell
git add crates/cad-types/src/ crates/cad-sketch/src/ cpp/occt-shim/ crates/cad-kernel-occt/
git commit -m "feat(m3): add 2D sketch splines, arc slots, open paths, and 3D external projections"
```

---

### Task 2: Extended Datum System & Advanced Extrude/Revolve End Conditions

**Files:**
- Modify: `cpp/occt-shim/include/shim_ops.hpp`
- Modify: `cpp/occt-shim/src/shim_ops.cpp`
- Modify: `crates/cad-kernel-occt/src/ffi.rs`
- Modify: `crates/cad-kernel-occt/src/lib.rs`
- Modify: `crates/cad-feature/src/model.rs`
- Modify: `crates/cad-feature/src/rebuild.rs`

**Interfaces:**
- Produces (`cad-types` / `cad-feature`):
  - `DatumPlaneSpec` new variants (keep M1 variants unchanged):
    - `Angle { base: PlaneRef, axis: AxisRef, angle_deg: ExprOrVal }`
    - `ThreePoints { p1: PointRef, p2: PointRef, p3: PointRef }`
    - `LinePlaneAngle { base: PlaneRef, axis: AxisRef, angle_deg: ExprOrVal }`
    - `TangentToSurface { face: TopoSelector, point_hint: [f64; 3] }`
  - `pub enum PointRef { Coords([f64; 3]), Vertex(TopoSelector), Datum(FeatureId) }`
  - `pub enum AxisRef { StandardX, StandardY, StandardZ, Datum(FeatureId), Edge(TopoSelector), TwoPoints { p1: PointRef, p2: PointRef }, PlaneNormal(PlaneRef) }`
  - `pub enum DatumAxisSpec { Edge(TopoSelector), CylinderAxis(TopoSelector), TwoPoints { p1: PointRef, p2: PointRef }, TwoPlanesIntersection { plane1: PlaneRef, plane2: PlaneRef } }`
  - `pub enum DatumPointSpec { Coords([f64; 3]), Vertex(TopoSelector), CurveMidpoint(TopoSelector), OriginOfPlane(PlaneRef) }`
  - `pub struct LocalCsysSpec { pub origin: PointRef, pub x_dir: Option<[f64; 3]>, pub z_dir: Option<[f64; 3]> }`
  - `FeatureKind::DatumAxis(DatumAxisSpec)`, `FeatureKind::DatumPoint(DatumPointSpec)`, `FeatureKind::LocalCsys(LocalCsysSpec)`
  - `pub enum ExtrudeEndCondition { Blind(ExprOrVal), ThroughAll, ThroughAllBoth, UpToNext, UpToFace(TopoSelector), UpToVertex(PointRef) }`
  - `pub struct ThinWallSpec { pub thickness: ExprOrVal, #[serde(default)] pub outward: bool, #[serde(default)] pub symmetric: bool }`
  - Extend `FeatureKind::Extrude` with `#[serde(default)]`: `end_condition: Option<ExtrudeEndCondition>`, `direction2: Option<ExtrudeEndCondition>`, `draft_deg: Option<ExprOrVal>`, `draft_outward: bool`, `thin_wall: Option<ThinWallSpec>` (when `end_condition` is `None`, preserve exact M1 `depth` + `symmetric` + `flip_direction` behavior!).
  - Extend `FeatureKind::Revolve` with `#[serde(default)]`: `axis_ref: Option<AxisRef>`, `symmetric: bool`, `angle2_deg: Option<ExprOrVal>`.
- Produces (`cad-kernel-occt`):
  - `OcctShape::extrude_profile_advanced(plane: &Plane3D, profile: &Profile2D, depth_fwd: f64, depth_rev: f64, draft_rad: f64, thin_thickness: Option<(f64, bool, bool)>) -> Result<(Self, Vec<OriginFaceEntry>), KernelError>`
  - `OcctShape::ray_hit_distance_to_body(&self, plane: &Plane3D, profile: &Profile2D, flip: bool, next_only: bool) -> Result<f64, KernelError>` (plus `measure_point_plane_distance` / face distance projection for `UpToNext`, `UpToFace`, `UpToVertex`, `ThroughAll`).

- [ ] **Step 1: Write failing tests in `cad-feature` (`crates/cad-feature/tests/` or inline `mod tests`)**

Write tests covering:
1. `datum_axis_angle_plane_three_points_and_tangent_plane`: builds a cylinder & slanted datum plane via `ThreePoints`, `Angle` about a `DatumAxis`, and `TangentToSurface` on the cylinder face; verifies resolved `Plane3D` frames are orthonormal right-handed and tangent to the cylindrical radius.
2. `extrude_through_all_up_to_face_draft_and_thin_wall`: builds an L-bracket + boss using `UpToFace`, cut using `ThroughAll`, tapered pad using `draft_deg: 5.0`, and rectangular rim using `ThinWallSpec { thickness: 2.0 }`; verifies expected volume & watertight solid validity (`BRepCheck_Analyzer`).
3. `revolve_bidirectional_about_datum_axis`: revolves a rectangle around a `DatumAxis` with `angle_deg: 90` + `angle2_deg: 45` (`135 deg` total) and checks exact volume `0.375 * full_torus_vol`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p cad-feature --offline`
Expected: FAIL (new datum/extrude/revolve variants and helpers do not exist yet).

- [ ] **Step 3: Implement Task 2 across `cpp/occt-shim`, `cad-kernel-occt`, and `cad-feature`**

1. Add `extrude_profile_advanced` and `ray_hit_distance_to_body` in `cpp/occt-shim/src/shim_ops.cpp` + `ffi.rs` + `cad-kernel-occt/src/lib.rs`:
   - Thin-wall profile offsetting (`BRepOffsetAPI_MakeOffset` on outer wire + difference) before extrusion when `thin_thickness.is_some()`.
   - Draft taper (`BRepOffsetAPI_DraftAngle` on generated side faces from `BRepPrimAPI_MakePrism` or tapered loft wire offset) when `|draft_rad| > 1e-6`.
   - Bidirectional extrusion (`depth_fwd`, `depth_rev`) preserving `OriginFaceEntry` (`TopCap` / `BottomCap` / `Side`).
   - `ThroughAll` / `ThroughAllBoth` / `UpToNext` / `UpToFace` / `UpToVertex` target depth calculation against `target_body` bounding box / face plane / `BRepIntCurveSurface_Inter` sample rays.
2. Update `crates/cad-feature/src/model.rs` & `rebuild.rs`:
   - Add `datum_axes: HashMap<FeatureId, ([f64; 3], [f64; 3])>`, `datum_points: HashMap<FeatureId, [f64; 3]>`, `local_csys: HashMap<FeatureId, Plane3D>` to `EvalState` / `EvaluatedPart`.
   - Pin all `TopoSelector`s inside `DatumPlaneSpec`, `DatumAxisSpec`, `DatumPointSpec`, `UpToFace`, `UpToVertex`.
   - Keep full M1 backward compatibility (`#[serde(default)]`).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p cad-kernel-occt -p cad-feature --offline`
Expected: PASS (0 failures).

- [ ] **Step 5: Commit**

```powershell
git add cpp/occt-shim/ crates/cad-kernel-occt/ crates/cad-feature/
git commit -m "feat(m3): add extended datum features and advanced extrude/revolve conditions"
```

---

### Task 3: OCCT Advanced Modeling Ops I — Shell, Draft, Rib & HoleWizard

**Files:**
- Create: `cpp/occt-shim/include/shim_advanced_ops.hpp`
- Create: `cpp/occt-shim/src/shim_advanced_ops.cpp`
- Modify: `crates/cad-kernel-occt/build.rs`
- Modify: `crates/cad-kernel-occt/src/ffi.rs`
- Modify: `crates/cad-kernel-occt/src/lib.rs`

**Interfaces:**
- Produces (`cad-types` / `cad-kernel-occt`):
  - `pub enum HoleKind { Simple, Counterbore { cb_diameter: f64, cb_depth: f64 }, Countersink { cs_diameter: f64, cs_angle_rad: f64 }, Tapered { tip_angle_rad: f64 } }`
  - `OcctShape::shell_solid(&self, open_face_indices: &[u32], thickness: f64, outward: bool) -> Result<(Self, HistoryReport), KernelError>` (wraps `BRepOffsetAPI_MakeThickSolid::MakeThickSolidByJoin` with signed offset `outward ? +thickness : -thickness`, `BRepCheck_Analyzer`, face + edge `HistoryReport`)
  - `OcctShape::draft_faces(&self, face_indices: &[u32], pull_dir: [f64; 3], neutral_origin: [f64; 3], neutral_normal: [f64; 3], angle_rad: f64) -> Result<(Self, HistoryReport), KernelError>` (wraps `BRepOffsetAPI_DraftAngle`)
  - `OcctShape::make_rib(base: &Self, sketch_plane: &Plane3D, open_path: &OpenPath2D, thickness: f64, symmetric: bool, flip_normal: bool, draft_rad: f64) -> Result<(Self, HistoryReport, HistoryReport), KernelError>` (constructs open wire, extends/offsets rib wall up to `base` intersection with optional draft, fuses cleanly onto `base`)
  - `OcctShape::make_hole_wizard_tool(origin: [f64; 3], normal: [f64; 3], diameter: f64, depth: f64, kind: &HoleKind) -> Result<Self, KernelError>` (revolved cylinder/stepped/cone cutter ready for `boolean_op(..., BooleanOp::Cut)`)

- [ ] **Step 1: Write failing unit tests in `crates/cad-kernel-occt/tests/m3_advanced_ops.rs`**

Write 5 tests:
1. `shell_solid_hollows_box_with_open_top_and_emits_history`: `60x40x30` box shelled by `3 mm` opening `+Z` top face -> exact volume `60*40*30 - 54*34*27`, `HistoryReport` non-empty.
2. `shell_excessive_thickness_fails_gracefully_without_abort` (**Review Focus #1**): `20x20x20` box shelled inward by `15 mm` -> returns `Err(KernelError)` cleanly (no crash).
3. `draft_faces_tapers_vertical_sides_and_tracks_history`: `40x40x20` box, draft 4 side faces by `5 deg` from `Z=0` neutral plane -> top area < bottom area, `BRepCheck` passes.
4. `make_rib_bridges_inside_shelled_box`: shelled open enclosure + diagonal line rib (`thickness=3 mm`) inside cavity -> single valid fused solid with increased volume.
5. `hole_wizard_counterbore_and_countersink_tools_cut_cleanly`: cuts Simple, Counterbore, Countersink, and Tapered blind/through holes and checks cylindrical/conical face counts & exact cut volume.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p cad-kernel-occt --test m3_advanced_ops --offline`
Expected: FAIL (missing `shim_advanced_ops.*` and `OcctShape::{shell_solid, draft_faces, make_rib, make_hole_wizard_tool}`).

- [ ] **Step 3: Implement `shim_advanced_ops.{hpp,cpp}`, `build.rs`, `ffi.rs`, and `lib.rs`**

Implement all 4 operations in C++ with `OCC_CATCH_SIGNALS` exception guards, `.IsDone()` checks, `BRepCheck_Analyzer`, and canonical `HistoryReport` extraction (`Modified`/`Generated`/`IsDeleted`); register `shim_advanced_ops.cpp` in `crates/cad-kernel-occt/build.rs`.
Note for `make_rib`: build the thickened rib profile strip (`BRepOffsetAPI_MakeOffset` or endpoint perpendicular caps) bounded by the `base` bounding box extent along `flip_normal`, intersect/trim with the `base` interior cavity (`BRepFeat_MakeRib` when available or `BRepPrimAPI_MakePrism` + `BRepAlgoAPI_Fuse` bounded to cavity/support envelope) so ribs terminate cleanly on angled/curved walls without protruding outside!

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test -p cad-kernel-occt --test m3_advanced_ops --offline`
Expected: PASS (5 passed, 0 failed).

- [ ] **Step 5: Commit**

```powershell
git add cpp/occt-shim/include/shim_advanced_ops.hpp cpp/occt-shim/src/shim_advanced_ops.cpp crates/cad-kernel-occt/
git commit -m "feat(m3): implement OCCT shell, draft, rib, and hole wizard operations"
```

---

### Task 4: OCCT Advanced Modeling Ops II — Sweep, Loft, Variable/Face/FullRound Fillet, Extended Chamfer, Transform/Mirror & Split

**Files:**
- Create: `cpp/occt-shim/include/shim_sweep_loft.hpp`
- Create: `cpp/occt-shim/src/shim_sweep_loft.cpp`
- Modify: `crates/cad-kernel-occt/build.rs`
- Modify: `crates/cad-kernel-occt/src/ffi.rs`
- Modify: `crates/cad-kernel-occt/src/lib.rs`

**Interfaces:**
- Produces (`cad-kernel-occt`):
  - `pub struct Path3D { pub curves: Vec<PathCurve3D> }` (where `PathCurve3D` converts 2D sketch `OpenPath2D` or `ProfileLoop2D` on a `Plane3D` or 3D edge polyline/spline into exact `TopoDS_Wire`)
  - `pub enum SweepOrientationMode { CorrectedFrenet, FixedNormal, AuxiliaryGuide }`
  - `OcctShape::sweep_profile(profile_plane: &Plane3D, profile: &Profile2D, spine_plane: &Plane3D, spine: &OpenPath2D, guide: Option<(&Plane3D, &OpenPath2D)>, mode: SweepOrientationMode, twist_angle_rad: f64) -> Result<(Self, Vec<OriginFaceEntry>), KernelError>` (`BRepOffsetAPI_MakePipeShell` with `SetMode(aux_spine)` / `SetLaw` when twist/guide provided)
  - `OcctShape::loft_profiles(sections: &[(&Plane3D, &Profile2D)], guides: &[(&Plane3D, &OpenPath2D)], solid: bool, ruled: bool) -> Result<(Self, Vec<OriginFaceEntry>), KernelError>` (`BRepOffsetAPI_ThruSections` with `CheckCompatibility(Standard_True)`, optional guide wires/smoothing)
  - `OcctShape::fillet_edges_variable(&self, edge_radii: &[(u32, f64, f64)]) -> Result<(Self, HistoryReport), KernelError>` (`BRepFilletAPI_MakeFillet::Add(r1, r2, edge)`)
  - `OcctShape::fillet_face_to_face(&self, faces_a: &[u32], faces_b: &[u32], radius: f64) -> Result<(Self, HistoryReport), KernelError>` (selects common/tangent edges between `faces_a` and `faces_b` or `ChFi3d_FilBuilder`)
  - `OcctShape::fillet_full_round(&self, face_side_a: u32, face_center: u32, face_side_b: u32) -> Result<(Self, HistoryReport), KernelError>` (computes inscribed fillet spanning `face_center` tangent to both side faces, or adaptive chord fillet on both boundary edge loops)
  - `OcctShape::chamfer_edges_angle(&self, edge_face_pairs: &[(u32, u32)], distance: f64, angle_rad: f64) -> Result<(Self, HistoryReport), KernelError>` (`BRepFilletAPI_MakeChamfer::AddDA(d, angle, edge, face)`)
  - `OcctShape::chamfer_vertices(&self, vertex_indices: &[u32], d1: f64, d2: f64, d3: f64) -> Result<(Self, HistoryReport), KernelError>`
  - `OcctShape::transform_shape(&self, matrix_4x4_row_major: [f64; 16]) -> Result<(Self, HistoryReport), KernelError>` (`BRepBuilderAPI_Transform` preserving face/edge 1:1 index order)
  - `OcctShape::mirror_shape(&self, plane: &Plane3D) -> Result<(Self, HistoryReport), KernelError>` (`gp_Ax2` mirror transform + orientation repair via `BRepCheck_Analyzer` / `ShapeFix_Solid`)
  - `OcctShape::split_solid(&self, cutter: &Self) -> Result<(Vec<Self>, Vec<HistoryReport>), KernelError>` (`BOPAlgo_Splitter` dividing solid into closed child solids with per-piece face history)

- [ ] **Step 1: Write failing tests in `crates/cad-kernel-occt/tests/m3_sweep_loft_ops.rs`**

Write 6 tests:
1. `sweep_spline_tube_and_guide_curve`: sweeps a circular profile along an S-curve B-Spline spine (`CorrectedFrenet` and `twist_angle_rad` variant) -> valid solid (`BRepCheck`), non-zero volume.
2. `loft_multi_section_transition_with_compatibility_check` (**Review Focus #4**): lofts 3 sections (square at `z=0` -> rotated octagon/circle at `z=30` -> circle at `z=60`) with `CheckCompatibility(true)` -> valid smooth solid, volume matches trapezoidal/frustum expectation.
3. `variable_fillet_face_fillet_and_full_round_fillet`: verifies variable `2mm -> 6mm` edge fillet, face-to-face fillet on stepped block, and full-round fillet replacing top face of a `10mm`-wide rib.
4. `chamfer_distance_angle_and_vertex_corner`: tests `chamfer_edges_angle` (`4 mm @ 30 deg`) and `chamfer_vertices` on a box corner.
5. `transform_and_mirror_preserve_valid_solid`: mirrors an asymmetric L-solid across `YZ` plane and checks identical volume + reversed X centroid.
6. `split_solid_by_cutter_plane_produces_two_halves`: splits a `40x20x20` box with a plane face sheet -> 2 valid solids whose volumes sum to `16000 mm^3`.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p cad-kernel-occt --test m3_sweep_loft_ops --offline`
Expected: FAIL.

- [ ] **Step 3: Implement `shim_sweep_loft.{hpp,cpp}`, `build.rs`, `ffi.rs`, and `lib.rs`**

Implement all 10 functions cleanly in `cpp/occt-shim/src/shim_sweep_loft.cpp`, registering it in `build.rs` and wrapping safely in `OcctShape`. Remember to validate finite non-degenerate parameters and extract full `OriginFaceEntry` / `HistoryReport` maps.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test -p cad-kernel-occt --test m3_sweep_loft_ops --offline`
Expected: PASS (6 passed, 0 failed).

- [ ] **Step 5: Commit**

```powershell
git add cpp/occt-shim/include/shim_sweep_loft.hpp cpp/occt-shim/src/shim_sweep_loft.cpp crates/cad-kernel-occt/
git commit -m "feat(m3): implement OCCT sweep, loft, fillet/chamfer variants, mirror, and split"
```

---

### Task 5: OCCT Direct Editing Ops for Imported STEP Solids

**Files:**
- Create: `cpp/occt-shim/include/shim_direct_edit.hpp`
- Create: `cpp/occt-shim/src/shim_direct_edit.cpp`
- Modify: `crates/cad-kernel-occt/build.rs`
- Modify: `crates/cad-kernel-occt/src/ffi.rs`
- Modify: `crates/cad-kernel-occt/src/lib.rs`

**Interfaces:**
- Produces (`cad-kernel-occt`):
  - `OcctShape::offset_faces(&self, face_indices: &[u32], distance: f64) -> Result<(Self, HistoryReport), KernelError>` (moves/offsets selected faces outward (`>0`) or inward (`<0`) using `BRepOffsetAPI_MakeThickSolid` / `BRepOffset_MakeOffset` partial face offset or `BRepFeat_MakePrism`/face-retrimming fallback on planar/cylindrical faces, extracting `HistoryReport` + `BRepCheck_Analyzer`)
  - `OcctShape::delete_faces(&self, face_indices: &[u32], heal_gap: bool) -> Result<(Self, HistoryReport), KernelError>` (`BRepAlgoAPI_Defeaturing` when `heal_gap == true` to remove pockets/bosses/fillets cleanly and extend adjacent faces to close the B-Rep shell; extracts `HistoryReport` + `BRepCheck_Analyzer`)

- [ ] **Step 1: Write failing tests in `crates/cad-kernel-occt/tests/m3_direct_edit.rs`**

Write 3 tests:
1. `delete_faces_removes_imported_pocket_and_heals_solid` (**Review Focus #5**): builds a box with a filleted corner / blind pocket, exports to temporary `.step`, re-imports via `OcctShape::import_step` (zero feature history), deletes the pocket/fillet faces via `delete_faces(..., true)`, and asserts valid closed solid with volume restored and `HistoryReport` listing deleted/modified faces.
2. `offset_faces_moves_planar_and_cylindrical_faces_on_imported_step`: imports STEP box/cylinder, offsets side face by `+5 mm` and hole cylinder radius by `-1 mm` (inward/outward), checks exact new bounding box & volume delta.
3. `delete_incompatible_whole_solid_faces_returns_structured_kernel_err`: passing empty or all faces fails cleanly with `Err(KernelError)` instead of aborting.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p cad-kernel-occt --test m3_direct_edit --offline`
Expected: FAIL.

- [ ] **Step 3: Implement `shim_direct_edit.{hpp,cpp}`, `build.rs`, `ffi.rs`, and `lib.rs`**

Implement `offset_faces` and `delete_faces` in `cpp/occt-shim/src/shim_direct_edit.cpp` with `OCC_CATCH_SIGNALS`, `.IsDone()`, `BRepCheck_Analyzer`, and `HistoryReport`. Notice OCCT `BRepAlgoAPI_Defeaturing` lives in `TKBO`/`TKFeat` (verify linked in `build.rs` and include `<BRepAlgoAPI_Defeaturing.hxx>`). For `offset_faces` on planar/cylindrical faces, verify `BRepOffset_MakeOffset` or `BRepOffsetAPI_MakeThickSolid` partial-face offset (or solid-boolean extrude-extend for planar face shift) keeps watertight closed `TopoDS_Solid` + accurate `Modified` history.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test -p cad-kernel-occt --test m3_direct_edit --offline`
Expected: PASS (3 passed, 0 failed).

- [ ] **Step 5: Commit**

```powershell
git add cpp/occt-shim/include/shim_direct_edit.hpp cpp/occt-shim/src/shim_direct_edit.cpp crates/cad-kernel-occt/
git commit -m "feat(m3): implement OCCT direct editing offset_faces and delete_faces"
```

---

### Task 6: TNP Lineage Extensions & Fail-Loud Diagnostics for M3

**Files:**
- Modify: `crates/cad-types/src/tnp.rs`
- Modify: `crates/cad-tnp/src/lib.rs`
- Modify: `crates/cad-tnp/src/topo_map.rs`
- Modify: `crates/cad-tnp/src/propagate.rs`
- Modify: `crates/cad-tnp/src/resolve.rs`

**Interfaces:**
- Produces (`cad-types`):
  - Extend `TopoRole` with unique `stable_hash()` discriminant tags (12..=24) keeping M1/M2 variants untouched:
    - `SweepStartCap`, `SweepEndCap`, `SweepSideFace { entity_id: u32, seg_idx: u32 }`
    - `LoftStartCap`, `LoftEndCap`, `LoftSideFace { section_idx: u32, seg_idx: u32 }`
    - `ShellOffsetFace { source_face_hash: u64 }`
    - `RibFace { entity_id: u32, seg_idx: u32 }`
    - `HoleFace { hole_part: u32 }`
    - `PatternInstance { instance_tuple: Vec<u32>, source_face_hash: u64 }`
    - `MirrorFace { source_face_hash: u64 }`
    - `SplitFace { split_piece: u32, source_face_hash: u64 }`
    - `DirectEditFace { source_face_hash: u64 }`
- Produces (`cad-tnp`):
  - Extend `GeneratedRoleHint`: add `Shell`, `Draft`, `Rib`, `Hole`, `Split`, `DirectEdit`
  - `pub fn build_pipe_sweep_topo_map(...) -> TopoMap` (renamed/distinct from existing `build_extrude_topo_map`, re-exported in `cad-tnp/src/lib.rs`)
  - `pub fn build_loft_topo_map(...) -> TopoMap`
  - `pub fn build_pattern_instance_topo_map(pattern_feature: &FeatureId, instance_tuple: &[u32], source_map: &TopoMap, instance_geom: &ShapeTopologyInfo, frame: &Plane3D) -> TopoMap`
  - `pub fn build_mirror_topo_map(mirror_feature: &FeatureId, source_map: &TopoMap, mirror_geom: &ShapeTopologyInfo, hist: &HistoryReport, frame: &Plane3D) -> TopoMap`

- [ ] **Step 1: Write failing tests in `crates/cad-tnp/tests/`**

Write tests covering:
1. `m3_topo_role_hashes_are_distinct_and_deterministic`: verifies all new `TopoRole` variants hash deterministically with zero collisions across tags 0..=24 and serialize/deserialize cleanly.
2. `pattern_and_mirror_topo_maps_preserve_distinct_instance_identities`: stamps 4 circular pattern instances `(0)`, `(1)`, `(2)`, `(3)` and checks every instance's cylinder/top face has a unique `TopoRef` resolvable independently after dimension change.
3. `deleted_face_triggers_broken_reference_with_candidates` (**Review Focus #2**): simulates upstream change deleting a face referenced by `TopoRef`, asserts `resolve_ref` returns `Err(BrokenReferenceDiagnostic { candidate_alternatives, .. })` with scored alternatives and never resolves silently to another face.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p cad-tnp -p cad-types --offline`
Expected: FAIL.

- [ ] **Step 3: Implement Task 6 across `cad-types` and `cad-tnp`**

1. Update `crates/cad-types/src/tnp.rs` with the new `TopoRole` variants and unique `h.write_u8(12..24)` tags in `TopoName::stable_hash()`.
2. Update `crates/cad-tnp/src/propagate.rs`, `topo_map.rs`, `resolve.rs`, and `lib.rs` to handle all M3 `GeneratedRoleHint`s, pattern/mirror/loft/sweep maps, `resolve_face_collisions`, and `infer_topo_kind` edge-vs-face detection.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p cad-types -p cad-tnp --offline`
Expected: PASS (0 failures).

- [ ] **Step 5: Commit**

```powershell
git add crates/cad-types/src/tnp.rs crates/cad-tnp/src/
git commit -m "feat(m3): extend TNP roles and lineage builders for M3 features and direct edits"
```

---

### Task 7: Feature Tree Integration, Thread Metadata & DAG Dependency-Scoped LRU Rebuild

**Files:**
- Modify: `crates/cad-feature/src/model.rs`
- Modify: `crates/cad-feature/src/expr.rs`
- Modify: `crates/cad-feature/src/rebuild.rs`

**Interfaces:**
- Produces (`cad-feature`):
  - `pub struct ThreadSpec { pub standard: String, pub callout: String, pub nominal_diameter_mm: f64, pub pitch_mm: f64, pub major_diameter_mm: f64, pub minor_diameter_mm: f64, pub thread_depth_mm: Option<f64> }`
  - `pub struct HoleThreadRecord { pub feature_id: FeatureId, pub body_name: String, pub face_refs: Vec<TopoRef>, pub thread: ThreadSpec }`
  - `pub enum HoleSpec { Simple { diameter: ExprOrVal, depth: ExtrudeEndCondition }, Counterbore { diameter: ExprOrVal, depth: ExtrudeEndCondition, cb_diameter: ExprOrVal, cb_depth: ExprOrVal }, Countersink { diameter: ExprOrVal, depth: ExtrudeEndCondition, cs_diameter: ExprOrVal, cs_angle_deg: ExprOrVal }, Tapered { diameter: ExprOrVal, depth: ExprOrVal, tip_angle_deg: ExprOrVal } }`
  - `pub enum PatternScope { Features(Vec<FeatureId>), Bodies(Vec<String>) }`
  - New `FeatureKind` variants (all new optional fields use `#[serde(default)]`):
    - `Shell { open_faces: Vec<TopoSelector>, thickness: ExprOrVal, #[serde(default)] outward: bool, #[serde(default)] target_body: Option<String> }`
    - `Draft { faces: Vec<TopoSelector>, neutral_plane: PlaneRef, pull_dir: Option<[f64; 3]>, angle_deg: ExprOrVal, #[serde(default)] flip_pull: bool, #[serde(default)] target_body: Option<String> }`
    - `Rib { sketch_id: FeatureId, thickness: ExprOrVal, #[serde(default)] symmetric: bool, #[serde(default)] flip_normal: bool, #[serde(default)] draft_deg: Option<ExprOrVal>, #[serde(default)] target_body: Option<String> }`
    - `HoleWizard { support: SketchSupport, position_2d: Option<[f64; 2]>, hole: HoleSpec, #[serde(default)] thread: Option<ThreadSpec>, #[serde(default)] target_body: Option<String> }`
    - `Sweep { profile_sketch_id: FeatureId, #[serde(default)] profile_id: Option<ProfileId>, path_sketch_id: FeatureId, #[serde(default)] guide_sketch_id: Option<FeatureId>, #[serde(default)] orientation: SweepOrientation, #[serde(default)] twist_deg: Option<ExprOrVal>, operation: ExtrudeOp, #[serde(default)] target_body: Option<String> }`
    - `Loft { sections: Vec<(FeatureId, Option<ProfileId>)>, #[serde(default)] guide_sketch_ids: Vec<FeatureId>, #[serde(default)] ruled: bool, operation: ExtrudeOp, #[serde(default)] target_body: Option<String> }`
    - `VariableFillet { edges: Vec<(TopoSelector, ExprOrVal, ExprOrVal)>, #[serde(default)] target_body: Option<String> }`
    - `FaceFillet { faces_a: Vec<TopoSelector>, faces_b: Vec<TopoSelector>, radius: ExprOrVal, #[serde(default)] target_body: Option<String> }`
    - `FullRoundFillet { face_side_a: TopoSelector, face_center: TopoSelector, face_side_b: TopoSelector, #[serde(default)] target_body: Option<String> }`
    - `ChamferAngle { edges: Vec<(TopoSelector, TopoSelector)>, distance: ExprOrVal, angle_deg: ExprOrVal, #[serde(default)] target_body: Option<String> }`
    - `ChamferVertex { vertices: Vec<TopoSelector>, d1: ExprOrVal, d2: ExprOrVal, d3: ExprOrVal, #[serde(default)] target_body: Option<String> }`
    - `LinearPattern { scope: PatternScope, dir1: AxisRef, count1: u32, spacing1: ExprOrVal, #[serde(default)] dir2: Option<AxisRef>, #[serde(default)] count2: u32, #[serde(default)] spacing2: Option<ExprOrVal>, #[serde(default)] skip_instances: Vec<[u32; 2]> }`
    - `CircularPattern { scope: PatternScope, axis: AxisRef, count: u32, total_angle_deg: ExprOrVal, #[serde(default)] equal_spacing: bool, #[serde(default)] skip_instances: Vec<u32> }`
    - `SketchPointPattern { scope: PatternScope, sketch_id: FeatureId }`
    - `Mirror { scope: PatternScope, plane: PlaneRef, #[serde(default)] merge_solids: bool }`
    - `Split { target_body: Option<String>, trim_tool: PlaneRef, #[serde(default)] consume_cut_bodies: Vec<u32> }`
    - `OffsetFace { faces: Vec<TopoSelector>, distance: ExprOrVal, #[serde(default)] target_body: Option<String> }`
    - `DeleteFace { faces: Vec<TopoSelector>, #[serde(default = "default_true")] heal: bool, #[serde(default)] target_body: Option<String> }`
  - `EvaluatedPart`: add `#[serde(default)] pub hole_threads: Vec<HoleThreadRecord>` (note: `EvaluatedPart` does not derive Serialize, just add `pub hole_threads: Vec<HoleThreadRecord>`).

- [ ] **Step 1: Write failing tests in `crates/cad-feature/tests/m3_feature_tree.rs`**

Write 6 tests covering:
1. `shelled_ribbed_drafted_enclosure_with_hole_wizard_and_threads`: creates rectangular enclosure, drafts walls, shells `+Z` open face, adds interior rib, adds M6 `HoleWizard` counterbore with `ThreadSpec` -> verifies `hole_threads` populated, all statuses `Ok`, valid solid.
2. `linear_circular_and_sketch_point_patterns_with_skip_instances_and_mirror`: exercises `LinearPattern` (2D with `skip_instances`), `CircularPattern` (6 instances skipping `#2`), `SketchPointPattern`, and `Mirror` (`merge_solids = true`).
3. `external_ref_sketch_updates_when_upstream_body_resizes`: creates sketch on top face with `ExternalRef` tied to upstream edge, changes upstream parameter `width` -> verifies `ExternalRef` auto re-projects and downstream boss resizes accurately.
4. `dependency_scoped_lru_cache_hits_upstream_on_downstream_or_unrelated_param_edit` (**Review Focus #3**): creates 5 features + unused param `spare = 10`, modifies `spare` -> asserts all 5 features appear in `RebuildReport.cache_hits` (`rebuilt_features` empty); then modifies feature #5 (`Fillet` / `HoleWizard`) -> asserts features #1..#4 are in `cache_hits` and only #5 is in `rebuilt_features`.
5. `invalid_shell_thickness_returns_error_without_panic` (**Review Focus #1**): verifies excessive shell thickness fails gracefully with `Err(DocError::Kernel(_))`.
6. `upstream_change_deleting_fillet_edge_returns_broken_reference` (**Review Focus #2**): verifies `BrokenReferenceDiagnostic` with `candidate_alternatives` is emitted when downstream target edge vanishes.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p cad-feature --test m3_feature_tree --offline`
Expected: FAIL.

- [ ] **Step 3: Implement Task 7 across `crates/cad-feature/src/{model,expr,rebuild}.rs`**

1. Extend `expr.rs`: add helper `referenced_identifiers(expr: &str) -> Result<BTreeSet<String>, String>` + `ParamTable::resolved_dependencies()` so `compute_step_hash` hashes *only* parameters referenced by that feature (directly or transitively via expressions + referenced upstream datum/sketch features) rather than hashing unrelated parameters.
2. Extend `model.rs` with all M3 `FeatureKind`s, `ThreadSpec`, `HoleSpec`, `PatternScope`, `SweepOrientation`.
3. Implement evaluators in `rebuild.rs`:
   - Before solving each `Sketch`, auto-reproject any `SketchEntity::ExternalRef` targets against current `state` bodies (`OcctShape::project_topo_to_plane`) via their persistent `TopoRef` (emitting `BrokenReference` if deleted!).
   - Evaluate `Shell`, `Draft`, `Rib`, `HoleWizard` (capturing `HoleThreadRecord`), `Sweep`, `Loft`, `VariableFillet`, `FaceFillet`, `FullRoundFillet`, `ChamferAngle`, `ChamferVertex`, `LinearPattern` / `CircularPattern` / `SketchPointPattern` (supporting both `Body` cloning/transforming with `build_pattern_instance_topo_map` and `Features` replay-with-transform), `Mirror`, `Split`, `OffsetFace`, `DeleteFace`.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test -p cad-feature --offline`
Expected: PASS (0 failures).

- [ ] **Step 5: Commit**

```powershell
git add crates/cad-feature/src/ crates/cad-feature/tests/
git commit -m "feat(m3): integrate M3 features, thread metadata, ExternalRef reprojection, and scoped LRU caching"
```

---

### Task 8: `cad-doc`, `cad-mcp` & `apps/viewport` Protocol/UI Support

**Files:**
- Modify: `crates/cad-doc/src/commands.rs`
- Modify: `crates/cad-doc/src/actor.rs`
- Modify: `crates/cad-doc/tests/doc_actor_tests.rs`
- Modify: `crates/cad-mcp/src/ws_protocol.rs`
- Modify: `crates/cad-mcp/src/ws.rs`
- Modify: `apps/viewport/src/protocol/types.ts`
- Modify: `apps/viewport/src/components/uiHelpers.ts`
- Modify: `apps/viewport/src/components/FeatureTreePanel.tsx`
- Modify: `apps/viewport/src/components/InspectorPanel.tsx`
- Modify: `apps/viewport/src/components/__tests__/uiHelpers.test.ts`

**Interfaces:**
- Produces (`cad-doc` / `cad-mcp` / `apps/viewport`):
  - Update `feature_kind_name` in `crates/cad-doc/src/commands.rs` to return exact names for all M3 `FeatureKind` variants (`"DatumAxis"`, `"DatumPoint"`, `"LocalCsys"`, `"Shell"`, `"Draft"`, `"Rib"`, `"HoleWizard"`, `"Sweep"`, `"Loft"`, `"VariableFillet"`, `"FaceFillet"`, `"FullRoundFillet"`, `"ChamferAngle"`, `"ChamferVertex"`, `"LinearPattern"`, `"CircularPattern"`, `"SketchPointPattern"`, `"Mirror"`, `"Split"`, `"OffsetFace"`, `"DeleteFace"`).
  - Extend `QueryResult::Tree` and `WsServerMessage::DocState` with `#[serde(default, skip_serializing_if = "Vec::is_empty")] pub hole_threads: Vec<HoleThreadRecord>`.
  - Update TypeScript `DocStatePayload`, `FeatureEvalStatus` error formatter (`formatFeatureError` extracts readable `BrokenReference` diagnostic `feature_id` + `reason` + candidate count), and `InspectorPanel` thread callout section when `hole_threads` is non-empty.

- [ ] **Step 1: Write failing tests in `cad-doc`, `cad-mcp`, and `apps/viewport`**

1. Rust (`crates/cad-doc/tests/doc_actor_tests.rs`): `m3_features_tx_rollback_scadproj_roundtrip_and_m1_compat`: applies a failing M3 `Shell` in `tx_apply` and asserts atomic rollback; saves a `.scadproj` with M3 features + `ThreadSpec` + `BrokenReference` recovery, reopens it cleanly, and deserializes an M1/M2 fixture JSON missing new optional fields.
2. TypeScript (`apps/viewport/src/components/__tests__/uiHelpers.test.ts`): tests `formatFeatureError` on `{ Error: { BrokenReference: { feature_id: "fillet_1", param_name: "edges", reason: "edge deleted", candidate_alternatives: [...] } } }` and `formatHoleThreadSummary`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p cad-doc -p cad-mcp --offline` and in `apps/viewport`: `npm.cmd test -- --run`
Expected: FAIL.

- [ ] **Step 3: Implement Task 8 across `cad-doc`, `cad-mcp`, and `apps/viewport`**

Update `commands.rs`, `actor.rs`, `ws_protocol.rs`, `ws.rs`, `types.ts`, `uiHelpers.ts`, `FeatureTreePanel.tsx`, and `InspectorPanel.tsx` keeping all new JSON fields `#[serde(default)]` / optional in TS (`hole_threads?: HoleThreadRecord[]`).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p cad-doc -p cad-mcp --offline` and in `apps/viewport`: `npm.cmd test -- --run` and `npx.cmd tsc --noEmit`
Expected: PASS (0 failures).

- [ ] **Step 5: Commit**

```powershell
git add crates/cad-doc/ crates/cad-mcp/src/ apps/viewport/src/
git commit -m "feat(m3): expose M3 feature kinds, hole thread specs, and BrokenReference UI formatting"
```

---

### Task 9: M3 Industrial Benchmark E2E Acceptance Suite

**Files:**
- Create: `crates/cad-mcp/tests/m3_industrial_parts_e2e.rs`

**Interfaces:**
- Consumes: `cad-mcp` Streamable HTTP MCP (`/mcp`), `/ws` WebSocket sync (`CMESH1`), `cad-doc`, `cad-render`, and all M3 `cad-feature` / `cad-sketch` / `cad-tnp` / `cad-kernel-occt` capabilities.

- [ ] **Step 1: Write the 4 end-to-end M3 acceptance tests in `crates/cad-mcp/tests/m3_industrial_parts_e2e.rs`**

1. `m3_benchmark_shelled_ribbed_drafted_enclosure_and_lru_cache`: via HTTP MCP (`doc_create`, `tx_apply`, `param_set`, `inspect_tree`, `render_view`), builds an enclosure with 5 deg exterior draft, `2.5 mm` shell opening top face, internal rib (`thickness=2 mm`), and 4 M4 counterbore `HoleWizard` bosses; modifies rib thickness -> verifies `RebuildReport.cache_hits` hits upstream base/draft/shell features and renders PNG (`render_view` non-empty PNG header).
2. `m3_benchmark_multi_hole_flange_pattern_and_broken_reference`: builds cylindrical flange with central bore + 6-bolt `CircularPattern` skipping instance 2; deletes/changes upstream dimension to eliminate a filleted edge -> verifies `BrokenReference` structured error with `candidate_alternatives` and atomic rollback preserving prior valid geometry.
3. `m3_benchmark_swept_spline_tube_and_lofted_adapter_step_roundtrip`: builds S-spline swept tube and 3-section lofted adapter via MCP, exports `.step`, re-imports STEP in another concurrent document, and verifies mass properties match within tolerance.
4. `m3_benchmark_imported_step_direct_edit_and_external_ref_sketch`: imports a stepped STEP solid with a pocket (`ImportStep`), runs `DeleteFace` to heal the pocket, `OffsetFace` (`+4 mm`) on one side face, creates a sketch attached to the top face using `ExternalRef` projecting the moved edge, extrudes a boss + `ChamferAngle`, and saves/re-opens `.scadproj` verifying all features evaluate `Ok`.

- [ ] **Step 2: Run the M3 E2E suite to confirm any remaining gaps and fix them**

Run: `cargo test -p cad-mcp --test m3_industrial_parts_e2e --offline`
Expected: PASS (4 passed, 0 failed). If any geometry/edge case surfaces, resolve cleanly in the owning layer before committing.

- [ ] **Step 3: Commit & Run Full Verification Gates**

```powershell
git add crates/cad-mcp/tests/m3_industrial_parts_e2e.rs
git commit -m "test(m3): add M3 industrial benchmark E2E acceptance suite"
```

---

## Final M3 Verification Gates

Before finishing M3, execute all 3 project gates cleanly (do not skip or relax assertions):

1. **Gate 1 (Headless Rust Workspace)**:
   ```powershell
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets --offline -- -D warnings
   cargo test --workspace --offline
   ```
2. **Gate 2 (`apps/viewport` Frontend)**:
   ```powershell
   Set-Location apps\viewport
   npm.cmd test -- --run
   npx.cmd tsc --noEmit
   npm.cmd run build
   ```
3. **Gate 3 (`apps/viewport/src-tauri` Tauri Shell)**:
   ```powershell
   Set-Location apps\viewport\src-tauri
   cargo fmt --check
   cargo check --offline
   cargo clippy --offline -- -D warnings
   cargo test --offline
   ```
