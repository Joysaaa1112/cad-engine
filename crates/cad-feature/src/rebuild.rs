use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use cad_kernel_occt::{BooleanOp, OcctShape};
use cad_sketch::{
    extract_profiles, DimValue, EntityId, ExtractedProfile, SketchConstraint, SketchDoc,
    SketchEntity, SketchSolveReport, SketchSolveStatus, SketchSolver,
};
use cad_tnp::{
    build_extrude_topo_map, build_imported_topo_map, build_revolve_topo_map, propagate_history,
    resolve_and_pin_selector, GeneratedRoleHint, TopoMap,
};
use cad_types::{
    deg_to_rad, DocError, FeatureId, MassProperties, PartId, Plane3D, ProfileId, SurfaceKind,
    TessellatedMesh, TopoKind, TopoRole, TopoSelector, LINEAR_TOLERANCE_MM,
};
use lru::LruCache;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::expr::ParamTable;
use crate::model::{
    DatumPlaneSpec, ExtrudeOp, FeatureKind, FeatureNode, PartTree, PlaneRef, SketchSupport,
};

const FNV1A_64_OFFSET_BASIS: u64 = 0xcbf29ce484222325;
const FNV1A_64_PRIME: u64 = 0x100000001b3;

struct Fnv1a64(u64);

impl Fnv1a64 {
    fn new() -> Self {
        Self(FNV1A_64_OFFSET_BASIS)
    }

    fn from_seed(seed: u64) -> Self {
        Self(seed)
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(FNV1A_64_PRIME);
        }
    }

    fn write_u8(&mut self, v: u8) {
        self.write_bytes(&[v]);
    }

    fn write_u64(&mut self, v: u64) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_u128(&mut self, v: u128) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_str(&mut self, s: &str) {
        self.write_u64(s.len() as u64);
        self.write_bytes(s.as_bytes());
    }

    fn write_f64(&mut self, val: f64) {
        let norm = if val == 0.0 { 0.0 } else { val };
        self.write_u64(norm.to_bits());
    }

    fn finish(self) -> u64 {
        self.0
    }
}

/// Evaluation status recorded for each feature node during a [`rebuild_part`] pass.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[allow(clippy::large_enum_variant)]
pub enum FeatureEvalStatus {
    Ok,
    Suppressed,
    RolledBack,
    Error(DocError),
}

/// Cache-hit, rebuild, and selector-pinning telemetry for a [`rebuild_part`] pass.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RebuildReport {
    pub cache_hits: Vec<FeatureId>,
    pub rebuilt_features: Vec<FeatureId>,
    pub pinned_selectors: usize,
}

/// Solved 2D sketch output paired with its 3D support plane and extracted closed profiles.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SolvedSketchOutput {
    pub plane: Plane3D,
    pub report: SketchSolveReport,
    pub profiles: Vec<ExtractedProfile>,
}

/// Fully evaluated solid body produced by [`rebuild_part`].
#[derive(Debug, Clone)]
pub struct EvaluatedBody {
    pub name: String,
    pub shape: Arc<Mutex<OcctShape>>,
    pub topo_map: TopoMap,
    pub mesh: TessellatedMesh,
    pub mass_properties: MassProperties,
}

/// Complete evaluated state of a parametric [`PartTree`].
#[derive(Debug, Clone)]
pub struct EvaluatedPart {
    pub part_id: PartId,
    pub bodies: BTreeMap<String, EvaluatedBody>,
    pub primary_body: Option<String>,
    pub datum_planes: HashMap<FeatureId, Plane3D>,
    pub solved_sketches: HashMap<FeatureId, SolvedSketchOutput>,
    pub feature_statuses: Vec<(FeatureId, FeatureEvalStatus)>,
    pub rebuild_report: RebuildReport,
}

type EvalCacheValue = Option<(MassProperties, TessellatedMesh)>;

#[derive(Debug, Clone)]
struct CachedBody {
    shape: Arc<Mutex<OcctShape>>,
    topo_map: TopoMap,
    frame: Plane3D,
    eval_cache: Arc<Mutex<EvalCacheValue>>,
}

impl CachedBody {
    fn new(shape: OcctShape, topo_map: TopoMap, frame: Plane3D) -> Self {
        Self {
            shape: Arc::new(Mutex::new(shape)),
            topo_map,
            frame,
            eval_cache: Arc::new(Mutex::new(None)),
        }
    }

    fn evaluate_outputs(&self) -> Result<(MassProperties, TessellatedMesh), DocError> {
        {
            let guard = self.eval_cache.lock().map_err(|_| {
                DocError::InvalidInput("body eval cache mutex poisoned".to_string())
            })?;
            if let Some(ref cached) = *guard {
                return Ok(cached.clone());
            }
        }

        let (mass_properties, mesh) = {
            let shape = lock_shape(&self.shape)?;
            let mp = shape.mass_properties()?;
            let dx = mp.bbox_max[0] - mp.bbox_min[0];
            let dy = mp.bbox_max[1] - mp.bbox_min[1];
            let dz = mp.bbox_max[2] - mp.bbox_min[2];
            let bbox_diag = (dx * dx + dy * dy + dz * dz).sqrt();
            let linear_deflection = if bbox_diag.is_finite() {
                (bbox_diag * 0.002).clamp(0.02, 0.5)
            } else {
                0.05
            };
            let angular_deflection = 0.25;
            let mesh = shape.tessellate(linear_deflection, angular_deflection)?;
            (mp, mesh)
        };

        let mut guard = self
            .eval_cache
            .lock()
            .map_err(|_| DocError::InvalidInput("body eval cache mutex poisoned".to_string()))?;
        *guard = Some((mass_properties, mesh.clone()));
        Ok((mass_properties, mesh))
    }
}

#[derive(Debug, Clone, Default)]
struct EvalState {
    bodies: BTreeMap<String, CachedBody>,
    primary_body: Option<String>,
    datum_planes: HashMap<FeatureId, Plane3D>,
    solved_sketches: HashMap<FeatureId, SolvedSketchOutput>,
}

impl EvalState {
    fn next_body_name(&self) -> String {
        let mut idx = 0usize;
        loop {
            let candidate = format!("body_{idx}");
            if !self.bodies.contains_key(&candidate) {
                return candidate;
            }
            idx += 1;
        }
    }

    fn resolve_target_name(
        &self,
        target_body: &Option<String>,
        op_name: &str,
    ) -> Result<String, DocError> {
        let name = target_body
            .as_ref()
            .or(self.primary_body.as_ref())
            .cloned()
            .ok_or_else(|| DocError::InvalidInput(format!("{op_name} requires an active body")))?;
        if !self.bodies.contains_key(&name) {
            return Err(DocError::InvalidInput(format!(
                "target body '{name}' not found for {op_name}"
            )));
        }
        Ok(name)
    }

    fn primary_or_active_body(&self, feature_id: &FeatureId) -> Result<&CachedBody, DocError> {
        let name = self.primary_body.as_ref().ok_or_else(|| {
            DocError::InvalidInput(format!(
                "cannot resolve PlanarFace selector on feature '{feature_id}': no active body"
            ))
        })?;
        self.bodies.get(name).ok_or_else(|| {
            DocError::InvalidInput(format!(
                "active primary body '{name}' missing for feature '{feature_id}'"
            ))
        })
    }
}

/// Bounded LRU snapshot cache storing intermediate feature-tree geometry states across incremental rebuilds.
#[derive(Debug)]
pub struct FeatureSnapshotCache {
    lru: Option<LruCache<u64, EvalState>>,
}

impl Default for FeatureSnapshotCache {
    fn default() -> Self {
        Self::new(64)
    }
}

impl FeatureSnapshotCache {
    /// Creates a new bounded LRU snapshot cache with the specified entry capacity (`0` disables caching).
    pub fn new(capacity: usize) -> Self {
        Self {
            lru: NonZeroUsize::new(capacity).map(LruCache::new),
        }
    }

    /// Returns the number of cached intermediate feature snapshots currently stored.
    pub fn len(&self) -> usize {
        self.lru.as_ref().map_or(0, LruCache::len)
    }

    /// Returns `true` if the cache contains no snapshots.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Clears all cached snapshots.
    pub fn clear(&mut self) {
        if let Some(ref mut lru) = self.lru {
            lru.clear();
        }
    }

    fn get_cloned(&mut self, key: u64) -> Option<EvalState> {
        self.lru.as_mut().and_then(|lru| lru.get(&key).cloned())
    }

    fn put(&mut self, key: u64, state: EvalState) {
        if let Some(ref mut lru) = self.lru {
            lru.put(key, state);
        }
    }
}

/// Rebuilds `tree` incrementally against `params` and `solver`, pinning semantic selectors in place.
pub fn rebuild_part(
    tree: &mut PartTree,
    params: &ParamTable,
    solver: &dyn SketchSolver,
    cache: &mut FeatureSnapshotCache,
) -> Result<EvaluatedPart, DocError> {
    let mut seen_ids = HashSet::with_capacity(tree.features.len());
    for node in &tree.features {
        if !seen_ids.insert(node.id.clone()) {
            return Err(DocError::InvalidInput(format!(
                "duplicate feature id '{}' in part '{}'",
                node.id, tree.part_id
            )));
        }
    }

    if let Some(ref cursor) = tree.rollback_cursor {
        if !seen_ids.contains(cursor) {
            return Err(DocError::FeatureNotFound(format!(
                "rollback_cursor '{}' not found in part '{}'",
                cursor, tree.part_id
            )));
        }
    }

    let env = params.evaluate_all()?;
    let part_id = tree.part_id.clone();
    let rollback_cursor = tree.rollback_cursor.clone();

    let mut state_hash = initial_part_hash(&part_id);
    let mut state = EvalState::default();
    let mut feature_statuses = Vec::with_capacity(tree.features.len());
    let mut report = RebuildReport::default();
    let mut rolled_back = false;

    // Keep immutable snapshots of SketchDocs seen up to each step for Revolve axis lookup
    // even when the referenced Sketch feature was a cache hit.
    let sketch_docs: HashMap<FeatureId, SketchDoc> = tree
        .features
        .iter()
        .filter_map(|f| match &f.kind {
            FeatureKind::Sketch { doc, .. } => Some((f.id.clone(), doc.clone())),
            _ => None,
        })
        .collect();

    for node in &mut tree.features {
        if rolled_back {
            feature_statuses.push((node.id.clone(), FeatureEvalStatus::RolledBack));
            continue;
        }

        if node.suppressed {
            state_hash = compute_suppressed_step_hash(state_hash, &node.id);
            feature_statuses.push((node.id.clone(), FeatureEvalStatus::Suppressed));
            if rollback_cursor.as_ref() == Some(&node.id) {
                rolled_back = true;
            }
            continue;
        }

        let pre_pin_hash = compute_step_hash(state_hash, node, &env)?;
        if let Some(cached_state) = cache.get_cloned(pre_pin_hash) {
            state = cached_state;
            state_hash = pre_pin_hash;
            report.cache_hits.push(node.id.clone());
            feature_statuses.push((node.id.clone(), FeatureEvalStatus::Ok));
            if rollback_cursor.as_ref() == Some(&node.id) {
                rolled_back = true;
            }
            continue;
        }

        let newly_pinned =
            evaluate_feature(&part_id, node, &env, solver, &sketch_docs, &mut state)?;
        report.pinned_selectors += newly_pinned;

        let post_pin_hash = compute_step_hash(state_hash, node, &env)?;
        cache.put(post_pin_hash, state.clone());
        state_hash = post_pin_hash;

        report.rebuilt_features.push(node.id.clone());
        feature_statuses.push((node.id.clone(), FeatureEvalStatus::Ok));

        if rollback_cursor.as_ref() == Some(&node.id) {
            rolled_back = true;
        }
    }

    let mut bodies = BTreeMap::new();
    for (name, cached_body) in state.bodies {
        let (mass_properties, mesh) = cached_body.evaluate_outputs()?;
        bodies.insert(
            name.clone(),
            EvaluatedBody {
                name,
                shape: cached_body.shape,
                topo_map: cached_body.topo_map,
                mesh,
                mass_properties,
            },
        );
    }

    Ok(EvaluatedPart {
        part_id,
        bodies,
        primary_body: state.primary_body,
        datum_planes: state.datum_planes,
        solved_sketches: state.solved_sketches,
        feature_statuses,
        rebuild_report: report,
    })
}

fn evaluate_feature(
    part_id: &PartId,
    node: &mut FeatureNode,
    env: &HashMap<String, f64>,
    solver: &dyn SketchSolver,
    sketch_docs: &HashMap<FeatureId, SketchDoc>,
    state: &mut EvalState,
) -> Result<usize, DocError> {
    let feature_id = &node.id;
    let mut pinned_count = 0usize;

    match &mut node.kind {
        FeatureKind::DatumPlane(spec) => {
            let plane = match spec {
                DatumPlaneSpec::StandardXY => Plane3D::xy(),
                DatumPlaneSpec::StandardXZ => Plane3D::xz(),
                DatumPlaneSpec::StandardYZ => Plane3D::yz(),
                DatumPlaneSpec::Offset { base, distance } => {
                    let dist = distance.resolve(env, "distance")?;
                    let (base_plane, pinned) =
                        resolve_plane_ref(part_id, base, feature_id, "base", state)?;
                    pinned_count += pinned;
                    base_plane.offset(dist)
                }
                DatumPlaneSpec::PointNormal {
                    origin,
                    normal,
                    x_hint,
                } => Plane3D::from_origin_normal(*origin, *normal, *x_hint)?,
            };
            state.datum_planes.insert(feature_id.clone(), plane);
        }
        FeatureKind::Sketch { support, doc } => {
            let SketchSupport::Plane(plane_ref) = support;
            let (plane, pending_pin) =
                resolve_plane_ref_preview(part_id, plane_ref, feature_id, "support", state)?;

            let solve_report = solver.solve(doc, env);
            if matches!(
                solve_report.status,
                SketchSolveStatus::Failed | SketchSolveStatus::Inconsistent
            ) {
                return Err(DocError::SketchSolveFailed {
                    feature_id: feature_id.clone(),
                    status: format!("{:?}", solve_report.status),
                    dof: solve_report.dof,
                    conflicting_constraints: solve_report
                        .conflicting_constraints
                        .iter()
                        .map(|c| c.0)
                        .collect(),
                });
            }

            let profiles = extract_profiles(doc, &solve_report).map_err(|reason| {
                DocError::ProfileExtractionFailed {
                    feature_id: feature_id.clone(),
                    reason,
                }
            })?;

            if let Some(pinned_ref) = pending_pin {
                *plane_ref = PlaneRef::PlanarFace(TopoSelector::ByRef(pinned_ref));
                pinned_count += 1;
            }

            state.solved_sketches.insert(
                feature_id.clone(),
                SolvedSketchOutput {
                    plane,
                    report: solve_report,
                    profiles,
                },
            );
        }
        FeatureKind::Extrude {
            sketch_id,
            profile_id,
            depth,
            operation,
            symmetric,
            flip_direction,
            target_body,
        } => {
            let sketch_out = state.solved_sketches.get(sketch_id).ok_or_else(|| {
                DocError::FeatureNotFound(format!(
                    "sketch feature '{sketch_id}' not found or not evaluated for extrude '{feature_id}'"
                ))
            })?;
            let profile = select_profile(feature_id, sketch_id, sketch_out, profile_id.as_ref())?;
            let depth_val = depth.resolve(env, "depth")?;
            let sketch_plane = sketch_out.plane;

            let (tool_shape, tool_origins) = OcctShape::extrude_profile(
                &sketch_plane,
                &profile.profile,
                depth_val,
                *symmetric,
                *flip_direction,
            )?;
            let tool_geom = tool_shape.inspect_topology()?;
            let tool_map =
                build_extrude_topo_map(feature_id, &tool_origins, &tool_geom, &sketch_plane);

            apply_sweep_op(
                feature_id,
                *operation,
                target_body,
                tool_shape,
                tool_map,
                sketch_plane,
                state,
            )?;
        }
        FeatureKind::Revolve {
            sketch_id,
            profile_id,
            axis_entity_id,
            axis_origin_2d,
            axis_dir_2d,
            angle_deg,
            operation,
            target_body,
        } => {
            let sketch_out = state.solved_sketches.get(sketch_id).ok_or_else(|| {
                DocError::FeatureNotFound(format!(
                    "sketch feature '{sketch_id}' not found or not evaluated for revolve '{feature_id}'"
                ))
            })?;
            let profile = select_profile(feature_id, sketch_id, sketch_out, profile_id.as_ref())?;
            let sketch_plane = sketch_out.plane;

            let (axis_origin_3d, axis_dir_3d) = resolve_revolve_axis(
                feature_id,
                sketch_id,
                sketch_docs.get(sketch_id),
                sketch_out,
                *axis_entity_id,
                *axis_origin_2d,
                *axis_dir_2d,
            )?;
            let angle_val_deg = angle_deg.resolve(env, "angle_deg")?;
            let angle_rad = deg_to_rad(angle_val_deg);

            let (tool_shape, tool_origins) = OcctShape::revolve_profile(
                &sketch_plane,
                &profile.profile,
                axis_origin_3d,
                axis_dir_3d,
                angle_rad,
            )?;
            let tool_geom = tool_shape.inspect_topology()?;
            let tool_map =
                build_revolve_topo_map(feature_id, &tool_origins, &tool_geom, &sketch_plane);

            apply_sweep_op(
                feature_id,
                *operation,
                target_body,
                tool_shape,
                tool_map,
                sketch_plane,
                state,
            )?;
        }
        FeatureKind::Fillet {
            edges,
            radius,
            target_body,
        } => {
            let target_name = state.resolve_target_name(target_body, "fillet")?;
            let r = radius.resolve(env, "radius")?;
            let (edge_indices, new_selectors, pinned) = {
                let target = &state.bodies[&target_name];
                resolve_edges_preview(part_id, edges, &target.topo_map, feature_id)?
            };

            let (filleted_shape, new_map, frame) = {
                let target = &state.bodies[&target_name];
                let guard = lock_shape(&target.shape)?;
                let (filleted, hist) = guard.fillet_edges(&edge_indices, r)?;
                let new_geom = filleted.inspect_topology()?;
                let new_map = propagate_history(
                    feature_id,
                    &target.topo_map,
                    None,
                    &hist,
                    None,
                    GeneratedRoleHint::Fillet,
                    &new_geom,
                    &target.frame,
                );
                (filleted, new_map, target.frame)
            };

            *edges = new_selectors;
            pinned_count += pinned;
            state
                .bodies
                .insert(target_name, CachedBody::new(filleted_shape, new_map, frame));
        }
        FeatureKind::Chamfer {
            edges,
            distance1,
            distance2,
            target_body,
        } => {
            let target_name = state.resolve_target_name(target_body, "chamfer")?;
            let d1 = distance1.resolve(env, "distance1")?;
            let d2 = match distance2 {
                Some(expr) => expr.resolve(env, "distance2")?,
                None => d1,
            };
            let (edge_indices, new_selectors, pinned) = {
                let target = &state.bodies[&target_name];
                resolve_edges_preview(part_id, edges, &target.topo_map, feature_id)?
            };

            let (chamfered_shape, new_map, frame) = {
                let target = &state.bodies[&target_name];
                let guard = lock_shape(&target.shape)?;
                let (chamfered, hist) = guard.chamfer_edges(&edge_indices, d1, d2)?;
                let new_geom = chamfered.inspect_topology()?;
                let new_map = propagate_history(
                    feature_id,
                    &target.topo_map,
                    None,
                    &hist,
                    None,
                    GeneratedRoleHint::Chamfer,
                    &new_geom,
                    &target.frame,
                );
                (chamfered, new_map, target.frame)
            };

            *edges = new_selectors;
            pinned_count += pinned;
            state.bodies.insert(
                target_name,
                CachedBody::new(chamfered_shape, new_map, frame),
            );
        }
        FeatureKind::Boolean {
            op,
            target_body,
            tool_body,
        } => {
            let target_name = state.resolve_target_name(target_body, "boolean")?;
            if target_name == *tool_body {
                return Err(DocError::InvalidInput(format!(
                    "boolean feature '{feature_id}' cannot use '{target_name}' as both target and tool body"
                )));
            }
            if !state.bodies.contains_key(tool_body.as_str()) {
                return Err(DocError::InvalidInput(format!(
                    "tool body '{tool_body}' not found for boolean '{feature_id}'"
                )));
            }

            let (result_shape, new_map, frame) = {
                let target = &state.bodies[&target_name];
                let tool = &state.bodies[tool_body.as_str()];
                let target_guard = lock_shape(&target.shape)?;
                let tool_guard = lock_shape(&tool.shape)?;
                let (res, base_hist, tool_hist) = target_guard.boolean_op(&tool_guard, *op)?;
                let new_geom = res.inspect_topology()?;
                let new_map = propagate_history(
                    feature_id,
                    &target.topo_map,
                    Some(&tool.topo_map),
                    &base_hist,
                    Some(&tool_hist),
                    GeneratedRoleHint::Boolean,
                    &new_geom,
                    &target.frame,
                );
                (res, new_map, target.frame)
            };

            state.bodies.remove(tool_body.as_str());
            state.bodies.insert(
                target_name.clone(),
                CachedBody::new(result_shape, new_map, frame),
            );
            if state.primary_body.as_deref() == Some(tool_body.as_str()) {
                state.primary_body = Some(target_name);
            }
        }
        FeatureKind::ImportStep { path, body_name } => {
            let name = body_name.clone().unwrap_or_else(|| state.next_body_name());
            if state.bodies.contains_key(&name) {
                return Err(DocError::InvalidInput(format!(
                    "body '{name}' already exists for ImportStep '{feature_id}'"
                )));
            }
            let shape = OcctShape::import_step(Path::new(path))?;
            let geom = shape.inspect_topology()?;
            let topo_map = build_imported_topo_map(feature_id, &geom);
            state.bodies.insert(
                name.clone(),
                CachedBody::new(shape, topo_map, Plane3D::xy()),
            );
            if state.primary_body.is_none() {
                state.primary_body = Some(name);
            }
        }
    }

    Ok(pinned_count)
}

fn lock_shape(
    shape: &Arc<Mutex<OcctShape>>,
) -> Result<std::sync::MutexGuard<'_, OcctShape>, DocError> {
    shape
        .lock()
        .map_err(|_| DocError::InvalidInput("internal shape mutex poisoned".to_string()))
}

fn resolve_plane_ref(
    part_id: &PartId,
    plane_ref: &mut PlaneRef,
    feature_id: &FeatureId,
    param_name: &str,
    state: &EvalState,
) -> Result<(Plane3D, usize), DocError> {
    let (plane, pending_pin) =
        resolve_plane_ref_preview(part_id, plane_ref, feature_id, param_name, state)?;
    if let Some(pinned_ref) = pending_pin {
        *plane_ref = PlaneRef::PlanarFace(TopoSelector::ByRef(pinned_ref));
        Ok((plane, 1))
    } else {
        Ok((plane, 0))
    }
}

fn resolve_plane_ref_preview(
    part_id: &PartId,
    plane_ref: &PlaneRef,
    feature_id: &FeatureId,
    param_name: &str,
    state: &EvalState,
) -> Result<(Plane3D, Option<cad_types::TopoRef>), DocError> {
    match plane_ref {
        PlaneRef::StandardXY => Ok((Plane3D::xy(), None)),
        PlaneRef::StandardXZ => Ok((Plane3D::xz(), None)),
        PlaneRef::StandardYZ => Ok((Plane3D::yz(), None)),
        PlaneRef::Datum(datum_id) => {
            let plane = state.datum_planes.get(datum_id).copied().ok_or_else(|| {
                DocError::FeatureNotFound(format!(
                    "datum plane feature '{datum_id}' not found or not yet evaluated for '{feature_id}'"
                ))
            })?;
            Ok((plane, None))
        }
        PlaneRef::PlanarFace(selector) => {
            validate_face_selector(selector, feature_id)?;
            let body = state.primary_or_active_body(feature_id)?;
            let was_semantic = matches!(selector, TopoSelector::Semantic(_));
            let resolved =
                resolve_and_pin_selector(part_id, selector, &body.topo_map, feature_id, param_name)
                    .map_err(DocError::BrokenReference)?;
            let (face_idx, pinned_ref) = resolved.into_iter().next().ok_or_else(|| {
                DocError::InvalidInput(format!(
                    "PlanarFace selector matched zero faces on feature '{feature_id}'"
                ))
            })?;
            if let TopoSelector::ByRef(r) = selector {
                let matches_face_name = body.topo_map.face_name(face_idx).is_some_and(|name| {
                    *name == r.stable_id || name.stable_hash() == r.stable_id.stable_hash()
                });
                if !matches_face_name {
                    return Err(DocError::InvalidInput(format!(
                        "PlanarFace ByRef selector on feature '{feature_id}' resolved to non-face entity {face_idx}"
                    )));
                }
            }
            let sig = body.topo_map.face_signature(face_idx).ok_or_else(|| {
                DocError::InvalidInput(format!(
                    "selected face {face_idx} missing from TopoMap on feature '{feature_id}'"
                ))
            })?;
            if sig.kind != TopoKind::Face {
                return Err(DocError::InvalidInput(format!(
                    "selected topology entity {face_idx} on feature '{feature_id}' is not a face"
                )));
            }
            if sig.surface_kind != Some(SurfaceKind::Plane) {
                return Err(DocError::InvalidInput(format!(
                    "selected face {face_idx} on feature '{feature_id}' is not planar (surface={:?})",
                    sig.surface_kind
                )));
            }
            let plane = Plane3D::from_origin_normal(
                sig.centroid,
                sig.normal_or_axis.unwrap_or([0.0, 0.0, 1.0]),
                None,
            )?;
            Ok((plane, was_semantic.then_some(pinned_ref)))
        }
    }
}

fn resolve_edges_preview(
    part_id: &PartId,
    edges: &[TopoSelector],
    topo_map: &TopoMap,
    feature_id: &FeatureId,
) -> Result<(Vec<u32>, Vec<TopoSelector>, usize), DocError> {
    if edges.is_empty() {
        return Err(DocError::InvalidInput(format!(
            "feature '{feature_id}' requires at least one edge selector"
        )));
    }

    let mut edge_indices = Vec::new();
    let mut new_selectors = Vec::new();
    let mut seen_indices = HashSet::new();
    let mut pinned_count = 0usize;

    for sel in edges {
        validate_edge_selector(sel, feature_id)?;
        let was_semantic = matches!(sel, TopoSelector::Semantic(_));
        let resolved = resolve_and_pin_selector(part_id, sel, topo_map, feature_id, "edges")
            .map_err(DocError::BrokenReference)?;

        for (idx, pinned_ref) in resolved {
            if let TopoSelector::ByRef(r) = sel {
                let matches_edge_name = topo_map.edge_name(idx).is_some_and(|name| {
                    *name == r.stable_id || name.stable_hash() == r.stable_id.stable_hash()
                });
                if !matches_edge_name {
                    return Err(DocError::InvalidInput(format!(
                        "edge ByRef selector on feature '{feature_id}' resolved to non-edge entity {idx}"
                    )));
                }
            }
            if topo_map
                .edge_signature(idx)
                .is_none_or(|sig| sig.kind != TopoKind::Edge)
            {
                return Err(DocError::InvalidInput(format!(
                    "resolved topology entity {idx} on feature '{feature_id}' is not an edge"
                )));
            }
            if seen_indices.insert(idx) {
                edge_indices.push(idx);
                new_selectors.push(TopoSelector::ByRef(pinned_ref));
                if was_semantic {
                    pinned_count += 1;
                }
            }
        }
    }

    Ok((edge_indices, new_selectors, pinned_count))
}

fn validate_face_selector(sel: &TopoSelector, feature_id: &FeatureId) -> Result<(), DocError> {
    validate_selector_kind(sel, TopoKind::Face, feature_id, "PlanarFace")
}

fn validate_edge_selector(sel: &TopoSelector, feature_id: &FeatureId) -> Result<(), DocError> {
    validate_selector_kind(sel, TopoKind::Edge, feature_id, "edge")
}

fn validate_selector_kind(
    sel: &TopoSelector,
    expected: TopoKind,
    feature_id: &FeatureId,
    label: &str,
) -> Result<(), DocError> {
    match sel {
        TopoSelector::Semantic(s) => {
            if s.kind != expected {
                return Err(DocError::InvalidInput(format!(
                    "{label} selector on feature '{feature_id}' must query {expected:?}, got {:?}",
                    s.kind
                )));
            }
        }
        TopoSelector::ByRef(r) => {
            let role_matches = matches!(
                (&r.stable_id.role, expected),
                (
                    TopoRole::TopCap
                        | TopoRole::BottomCap
                        | TopoRole::SideFace { .. }
                        | TopoRole::RevolveStartCap
                        | TopoRole::RevolveEndCap
                        | TopoRole::RevolveSideFace { .. }
                        | TopoRole::FilletFace { .. }
                        | TopoRole::ChamferFace { .. }
                        | TopoRole::BooleanFace { .. },
                    TopoKind::Face,
                ) | (
                    TopoRole::DerivedEdge { .. } | TopoRole::BoundaryEdge { .. },
                    TopoKind::Edge,
                ) | (TopoRole::Imported(_), TopoKind::Face | TopoKind::Edge)
            );
            let hint_matches = r.fallback_hint.as_ref().is_none_or(|h| h.kind == expected);
            if !role_matches || !hint_matches {
                return Err(DocError::InvalidInput(format!(
                    "{label} ByRef selector on feature '{feature_id}' does not match {expected:?}"
                )));
            }
        }
    }
    Ok(())
}

fn select_profile<'a>(
    feature_id: &FeatureId,
    sketch_id: &FeatureId,
    sketch_out: &'a SolvedSketchOutput,
    profile_id: Option<&ProfileId>,
) -> Result<&'a ExtractedProfile, DocError> {
    match profile_id {
        Some(pid) => sketch_out
            .profiles
            .iter()
            .find(|p| p.id == *pid)
            .ok_or_else(|| DocError::ProfileExtractionFailed {
                feature_id: feature_id.clone(),
                reason: format!("profile '{pid}' not found in sketch '{sketch_id}'"),
            }),
        None => sketch_out
            .profiles
            .first()
            .ok_or_else(|| DocError::ProfileExtractionFailed {
                feature_id: feature_id.clone(),
                reason: format!("sketch '{sketch_id}' produced no closed profiles"),
            }),
    }
}

fn resolve_revolve_axis(
    feature_id: &FeatureId,
    sketch_id: &FeatureId,
    sketch_doc: Option<&SketchDoc>,
    sketch_out: &SolvedSketchOutput,
    axis_entity_id: Option<u32>,
    axis_origin_2d: Option<[f64; 2]>,
    axis_dir_2d: Option<[f64; 2]>,
) -> Result<([f64; 3], [f64; 3]), DocError> {
    let plane = &sketch_out.plane;
    if let Some(eid) = axis_entity_id {
        let doc = sketch_doc.ok_or_else(|| {
            DocError::FeatureNotFound(format!(
                "sketch document '{sketch_id}' missing for revolve '{feature_id}'"
            ))
        })?;
        let line = doc
            .entities
            .iter()
            .find_map(|e| match *e {
                SketchEntity::Line { id, start, end, .. } if id == EntityId(eid) => {
                    Some((start, end))
                }
                _ => None,
            })
            .ok_or_else(|| {
                DocError::InvalidInput(format!(
                    "revolve '{feature_id}': axis_entity_id {eid} is not a Line in sketch '{sketch_id}'"
                ))
            })?;
        let p0 = sketch_out
            .report
            .solved_points
            .get(&line.0)
            .copied()
            .ok_or_else(|| {
                DocError::InvalidInput(format!(
                    "revolve '{feature_id}': missing solved start point for axis line {eid}"
                ))
            })?;
        let p1 = sketch_out
            .report
            .solved_points
            .get(&line.1)
            .copied()
            .ok_or_else(|| {
                DocError::InvalidInput(format!(
                    "revolve '{feature_id}': missing solved end point for axis line {eid}"
                ))
            })?;
        let o3 = plane.to_world_2d(p0[0], p0[1]);
        let e3 = plane.to_world_2d(p1[0], p1[1]);
        let dir = normalize_axis3([e3[0] - o3[0], e3[1] - o3[1], e3[2] - o3[2]], feature_id)?;
        return Ok((o3, dir));
    }

    let dir2 = axis_dir_2d.ok_or_else(|| {
        DocError::InvalidInput(format!(
            "revolve '{feature_id}' requires either axis_entity_id or axis_dir_2d"
        ))
    })?;
    let orig2 = axis_origin_2d.unwrap_or([0.0, 0.0]);
    if !orig2[0].is_finite()
        || !orig2[1].is_finite()
        || !dir2[0].is_finite()
        || !dir2[1].is_finite()
    {
        return Err(DocError::InvalidInput(format!(
            "revolve '{feature_id}' axis coordinates must be finite"
        )));
    }
    let o3 = plane.to_world_2d(orig2[0], orig2[1]);
    let dir3 = normalize_axis3(
        [
            dir2[0] * plane.x_axis[0] + dir2[1] * plane.y_axis[0],
            dir2[0] * plane.x_axis[1] + dir2[1] * plane.y_axis[1],
            dir2[0] * plane.x_axis[2] + dir2[1] * plane.y_axis[2],
        ],
        feature_id,
    )?;
    Ok((o3, dir3))
}

fn normalize_axis3(v: [f64; 3], feature_id: &FeatureId) -> Result<[f64; 3], DocError> {
    if !v[0].is_finite() || !v[1].is_finite() || !v[2].is_finite() {
        return Err(DocError::InvalidInput(format!(
            "revolve '{feature_id}' axis vector contains non-finite coordinates"
        )));
    }
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len <= LINEAR_TOLERANCE_MM {
        return Err(DocError::InvalidInput(format!(
            "revolve '{feature_id}' axis direction has zero length"
        )));
    }
    Ok([v[0] / len, v[1] / len, v[2] / len])
}

fn apply_sweep_op(
    feature_id: &FeatureId,
    operation: ExtrudeOp,
    target_body: &Option<String>,
    tool_shape: OcctShape,
    tool_map: TopoMap,
    sketch_plane: Plane3D,
    state: &mut EvalState,
) -> Result<(), DocError> {
    match operation {
        ExtrudeOp::NewBody => {
            let name = target_body
                .clone()
                .unwrap_or_else(|| state.next_body_name());
            if state.bodies.contains_key(&name) {
                return Err(DocError::InvalidInput(format!(
                    "body '{name}' already exists for NewBody feature '{feature_id}'"
                )));
            }
            state.bodies.insert(
                name.clone(),
                CachedBody::new(tool_shape, tool_map, sketch_plane),
            );
            if state.primary_body.is_none() {
                state.primary_body = Some(name);
            }
        }
        ExtrudeOp::Boss => {
            if target_body.is_none() && state.primary_body.is_none() {
                let name = state.next_body_name();
                state.bodies.insert(
                    name.clone(),
                    CachedBody::new(tool_shape, tool_map, sketch_plane),
                );
                state.primary_body = Some(name);
            } else {
                apply_sweep_boolean(
                    feature_id,
                    BooleanOp::Fuse,
                    target_body,
                    &tool_shape,
                    &tool_map,
                    state,
                )?;
            }
        }
        ExtrudeOp::Cut => {
            apply_sweep_boolean(
                feature_id,
                BooleanOp::Cut,
                target_body,
                &tool_shape,
                &tool_map,
                state,
            )?;
        }
    }
    Ok(())
}

fn apply_sweep_boolean(
    feature_id: &FeatureId,
    op: BooleanOp,
    target_body: &Option<String>,
    tool_shape: &OcctShape,
    tool_map: &TopoMap,
    state: &mut EvalState,
) -> Result<(), DocError> {
    let op_label = match op {
        BooleanOp::Fuse => "boss",
        BooleanOp::Cut => "cut",
        BooleanOp::Common => "common",
    };
    let target_name = state.resolve_target_name(target_body, op_label)?;
    let (res_shape, new_map, frame) = {
        let target = &state.bodies[&target_name];
        let guard = lock_shape(&target.shape)?;
        let (res, base_hist, tool_hist) = guard.boolean_op(tool_shape, op)?;
        let new_geom = res.inspect_topology()?;
        let new_map = propagate_history(
            feature_id,
            &target.topo_map,
            Some(tool_map),
            &base_hist,
            Some(&tool_hist),
            GeneratedRoleHint::Boolean,
            &new_geom,
            &target.frame,
        );
        (res, new_map, target.frame)
    };
    state
        .bodies
        .insert(target_name, CachedBody::new(res_shape, new_map, frame));
    Ok(())
}

fn initial_part_hash(part_id: &PartId) -> u64 {
    let mut h = Fnv1a64::new();
    h.write_str(&part_id.0);
    h.finish()
}

fn compute_suppressed_step_hash(prev_state_hash: u64, feature_id: &FeatureId) -> u64 {
    let mut h = Fnv1a64::from_seed(prev_state_hash);
    h.write_str(&feature_id.0);
    h.write_u8(1); // suppressed = true
    h.finish()
}

fn compute_step_hash(
    prev_state_hash: u64,
    node: &FeatureNode,
    env: &HashMap<String, f64>,
) -> Result<u64, DocError> {
    let mut h = Fnv1a64::from_seed(prev_state_hash);
    h.write_str(&node.id.0);
    h.write_u8(0); // suppressed = false

    let kind_json = serde_json::to_vec(&node.kind).map_err(|e| {
        DocError::InvalidInput(format!("failed to serialize feature '{}': {e}", node.id))
    })?;
    h.write_u64(kind_json.len() as u64);
    h.write_bytes(&kind_json);

    match &node.kind {
        FeatureKind::DatumPlane(DatumPlaneSpec::Offset { distance, .. }) => {
            h.write_f64(distance.resolve(env, "distance")?);
        }
        FeatureKind::DatumPlane(_) => {}
        FeatureKind::Sketch { doc, .. } => {
            for name in sketch_doc_param_names(doc) {
                h.write_str(&name);
                match env.get(&name).copied() {
                    Some(v) => {
                        h.write_u8(1);
                        h.write_f64(v);
                    }
                    None => h.write_u8(0),
                }
            }
        }
        FeatureKind::Extrude { depth, .. } => {
            h.write_f64(depth.resolve(env, "depth")?);
        }
        FeatureKind::Revolve { angle_deg, .. } => {
            h.write_f64(angle_deg.resolve(env, "angle_deg")?);
        }
        FeatureKind::Fillet { radius, .. } => {
            h.write_f64(radius.resolve(env, "radius")?);
        }
        FeatureKind::Chamfer {
            distance1,
            distance2,
            ..
        } => {
            h.write_f64(distance1.resolve(env, "distance1")?);
            match distance2 {
                Some(expr) => {
                    h.write_u8(1);
                    h.write_f64(expr.resolve(env, "distance2")?);
                }
                None => h.write_u8(0),
            }
        }
        FeatureKind::Boolean { .. } => {}
        FeatureKind::ImportStep { path, .. } => match std::fs::metadata(path) {
            Ok(meta) => {
                h.write_u8(1);
                h.write_u64(meta.len());
                if let Ok(mtime) = meta.modified() {
                    if let Ok(dur) = mtime.duration_since(UNIX_EPOCH) {
                        h.write_u128(dur.as_nanos());
                    }
                }
            }
            Err(_) => h.write_u8(0),
        },
    }

    Ok(h.finish())
}

fn sketch_doc_param_names(doc: &SketchDoc) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut record = |dv: &DimValue| {
        if let DimValue::Param(name) = dv {
            names.insert(name.clone());
        }
    };

    for constraint in &doc.constraints {
        match constraint {
            SketchConstraint::FixPoint { .. }
            | SketchConstraint::Coincident { .. }
            | SketchConstraint::Horizontal { .. }
            | SketchConstraint::Vertical { .. }
            | SketchConstraint::Parallel { .. }
            | SketchConstraint::Perpendicular { .. }
            | SketchConstraint::Tangent { .. }
            | SketchConstraint::Concentric { .. }
            | SketchConstraint::Equal { .. }
            | SketchConstraint::Midpoint { .. }
            | SketchConstraint::Symmetric { .. }
            | SketchConstraint::PointOnEntity { .. } => {}
            SketchConstraint::Distance { value, .. }
            | SketchConstraint::DistanceX { value, .. }
            | SketchConstraint::DistanceY { value, .. }
            | SketchConstraint::PointLineDistance { value, .. }
            | SketchConstraint::Radius { value, .. }
            | SketchConstraint::Diameter { value, .. } => record(value),
            SketchConstraint::Angle { value_deg, .. } => record(value_deg),
        }
    }

    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_types::{CurveKind, GeomSignature, TopoName, TopoRef};

    #[test]
    fn planar_face_rejects_imported_edge_via_resolve_ref_fallback() {
        let part_id = PartId("p-imported-fallback".to_string());
        let feature_id = FeatureId("sk_imported".to_string());

        let face_sig = GeomSignature {
            kind: TopoKind::Face,
            surface_kind: Some(SurfaceKind::Plane),
            curve_kind: None,
            dihedral: None,
            normal_or_axis: Some([0.0, 0.0, 1.0]),
            centroid: [0.0, 0.0, 10.0],
            measure: 100.0,
            radius: None,
            bbox_min: [0.0, 0.0, 10.0],
            bbox_max: [10.0, 10.0, 10.0],
        };
        let edge_sig = GeomSignature {
            kind: TopoKind::Edge,
            surface_kind: None,
            curve_kind: Some(CurveKind::Line),
            dihedral: Some(cad_types::DihedralKind::Convex),
            normal_or_axis: Some([1.0, 0.0, 0.0]),
            centroid: [5.0, 0.0, 10.0],
            measure: 10.0,
            radius: None,
            bbox_min: [0.0, 0.0, 10.0],
            bbox_max: [10.0, 0.0, 10.0],
        };

        let face_name = TopoName {
            origin_feature: FeatureId("import_1".to_string()),
            role: TopoRole::Imported(111),
            history_ops: Vec::new(),
            disambiguator: 0,
        };
        let edge_name = TopoName {
            origin_feature: FeatureId("import_1".to_string()),
            role: TopoRole::Imported(222),
            history_ops: Vec::new(),
            disambiguator: 0,
        };

        let topo_json = serde_json::json!({
            "faces": {
                "0": {
                    "name": face_name,
                    "signature": face_sig,
                }
            },
            "edges": {
                "0": {
                    "name": edge_name,
                    "signature": edge_sig,
                    "adjacent_faces": [],
                }
            }
        });
        let topo_map: TopoMap =
            serde_json::from_value(topo_json).expect("TopoMap JSON fixture should deserialize");

        let shape = OcctShape::make_box(10.0, 10.0, 10.0).expect("make_box should succeed");
        let mut state = EvalState::default();
        state.bodies.insert(
            "body_0".to_string(),
            CachedBody::new(shape, topo_map, Plane3D::xy()),
        );
        state.primary_body = Some("body_0".to_string());

        let imported_edge_ref_without_hint = TopoRef {
            part_id: part_id.clone(),
            stable_id: edge_name,
            fallback_hint: None,
            selector_origin: None,
        };
        let plane_ref = PlaneRef::PlanarFace(TopoSelector::ByRef(imported_edge_ref_without_hint));

        let res = resolve_plane_ref_preview(&part_id, &plane_ref, &feature_id, "support", &state);
        assert!(
            matches!(res, Err(DocError::InvalidInput(_))),
            "expected Imported edge resolved via resolve_ref fallback to fail with InvalidInput, got {res:?}"
        );
    }

    #[test]
    fn edges_reject_imported_face_via_resolve_ref_fallback() {
        let part_id = PartId("p-imported-edge-fallback".to_string());
        let feature_id = FeatureId("fillet_imported".to_string());

        let face_sig = GeomSignature {
            kind: TopoKind::Face,
            surface_kind: Some(SurfaceKind::Plane),
            curve_kind: None,
            dihedral: None,
            normal_or_axis: Some([0.0, 0.0, 1.0]),
            centroid: [0.0, 0.0, 10.0],
            measure: 100.0,
            radius: None,
            bbox_min: [0.0, 0.0, 10.0],
            bbox_max: [10.0, 10.0, 10.0],
        };
        let edge_sig = GeomSignature {
            kind: TopoKind::Edge,
            surface_kind: None,
            curve_kind: Some(CurveKind::Line),
            dihedral: Some(cad_types::DihedralKind::Convex),
            normal_or_axis: Some([1.0, 0.0, 0.0]),
            centroid: [5.0, 0.0, 10.0],
            measure: 10.0,
            radius: None,
            bbox_min: [0.0, 0.0, 10.0],
            bbox_max: [10.0, 0.0, 10.0],
        };

        let face_name = TopoName {
            origin_feature: FeatureId("import_1".to_string()),
            role: TopoRole::Imported(111),
            history_ops: Vec::new(),
            disambiguator: 0,
        };
        let edge_name = TopoName {
            origin_feature: FeatureId("import_1".to_string()),
            role: TopoRole::Imported(222),
            history_ops: Vec::new(),
            disambiguator: 0,
        };

        let topo_json = serde_json::json!({
            "faces": {
                "0": {
                    "name": face_name,
                    "signature": face_sig,
                }
            },
            "edges": {
                "0": {
                    "name": edge_name,
                    "signature": edge_sig,
                    "adjacent_faces": [],
                }
            }
        });
        let topo_map: TopoMap =
            serde_json::from_value(topo_json).expect("TopoMap JSON fixture should deserialize");

        let imported_face_ref_without_hint = TopoRef {
            part_id: part_id.clone(),
            stable_id: face_name,
            fallback_hint: None,
            selector_origin: None,
        };
        let res = resolve_edges_preview(
            &part_id,
            &[TopoSelector::ByRef(imported_face_ref_without_hint)],
            &topo_map,
            &feature_id,
        );
        assert!(
            matches!(res, Err(DocError::InvalidInput(_))),
            "expected Imported face resolved via resolve_ref face-first default to fail with InvalidInput, got {res:?}"
        );

        let imported_edge_ref_without_hint = TopoRef {
            part_id: part_id.clone(),
            stable_id: edge_name,
            fallback_hint: None,
            selector_origin: None,
        };
        let valid = resolve_edges_preview(
            &part_id,
            &[TopoSelector::ByRef(imported_edge_ref_without_hint)],
            &topo_map,
            &feature_id,
        )
        .expect("valid hintless Imported edge TopoRef should still resolve via edge fallback");
        assert_eq!(valid.0, vec![0]);
    }
}
