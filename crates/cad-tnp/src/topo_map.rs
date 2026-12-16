use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use cad_kernel_occt::{
    EdgeGeomInfo, FaceGeomInfo, FaceOriginTag, OriginFaceEntry, ShapeTopologyInfo,
};
use cad_types::{
    FeatureId, GeomSignature, HistoryStep, PartId, Plane3D, TopoKind, TopoName, TopoRef, TopoRole,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
struct FaceRecord {
    name: TopoName,
    signature: GeomSignature,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
struct EdgeRecord {
    name: TopoName,
    signature: GeomSignature,
    #[serde(default)]
    adjacent_faces: Vec<u32>,
}

/// Persistent topological mapping from 0-based OCCT face/edge indices to `TopoName`s and `GeomSignature`s.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TopoMap {
    faces: BTreeMap<u32, FaceRecord>,
    edges: BTreeMap<u32, EdgeRecord>,
}

impl TopoMap {
    /// Returns the persistent `TopoName` assigned to face `idx`, if present.
    pub fn face_name(&self, idx: u32) -> Option<&TopoName> {
        self.faces.get(&idx).map(|r| &r.name)
    }

    /// Returns the persistent `TopoName` assigned to edge `idx`, if present.
    pub fn edge_name(&self, idx: u32) -> Option<&TopoName> {
        self.edges.get(&idx).map(|r| &r.name)
    }

    /// Returns the `GeomSignature` captured for face `idx`, if present.
    pub fn face_signature(&self, idx: u32) -> Option<&GeomSignature> {
        self.faces.get(&idx).map(|r| &r.signature)
    }

    /// Returns the `GeomSignature` captured for edge `idx`, if present.
    pub fn edge_signature(&self, idx: u32) -> Option<&GeomSignature> {
        self.edges.get(&idx).map(|r| &r.signature)
    }

    /// Returns the number of tracked faces in this map.
    pub fn face_count(&self) -> usize {
        self.faces.len()
    }

    /// Returns the number of tracked edges in this map.
    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    /// Returns all tracked faces as `(face_index, TopoRef, GeomSignature)` tuples ordered by index.
    pub fn all_faces(&self, part_id: &PartId) -> Vec<(u32, TopoRef, GeomSignature)> {
        self.faces
            .iter()
            .map(|(&idx, rec)| {
                (
                    idx,
                    TopoRef {
                        part_id: part_id.clone(),
                        stable_id: rec.name.clone(),
                        fallback_hint: Some(rec.signature.clone()),
                        selector_origin: None,
                    },
                    rec.signature.clone(),
                )
            })
            .collect()
    }

    /// Returns all tracked edges as `(edge_index, TopoRef, GeomSignature)` tuples ordered by index.
    pub fn all_edges(&self, part_id: &PartId) -> Vec<(u32, TopoRef, GeomSignature)> {
        self.edges
            .iter()
            .map(|(&idx, rec)| {
                (
                    idx,
                    TopoRef {
                        part_id: part_id.clone(),
                        stable_id: rec.name.clone(),
                        fallback_hint: Some(rec.signature.clone()),
                        selector_origin: None,
                    },
                    rec.signature.clone(),
                )
            })
            .collect()
    }

    pub(crate) fn insert_face(&mut self, idx: u32, name: TopoName, signature: GeomSignature) {
        self.faces.insert(idx, FaceRecord { name, signature });
    }

    pub(crate) fn insert_edge(
        &mut self,
        idx: u32,
        name: TopoName,
        signature: GeomSignature,
        adjacent_faces: Vec<u32>,
    ) {
        self.edges.insert(
            idx,
            EdgeRecord {
                name,
                signature,
                adjacent_faces,
            },
        );
    }

    pub(crate) fn face_entries(&self) -> impl Iterator<Item = (u32, &TopoName, &GeomSignature)> {
        self.faces
            .iter()
            .map(|(&idx, rec)| (idx, &rec.name, &rec.signature))
    }

    pub(crate) fn edge_entries(&self) -> impl Iterator<Item = (u32, &TopoName, &GeomSignature)> {
        self.edges
            .iter()
            .map(|(&idx, rec)| (idx, &rec.name, &rec.signature))
    }

    pub(crate) fn edge_adjacent_faces(&self, idx: u32) -> Option<&[u32]> {
        self.edges.get(&idx).map(|r| r.adjacent_faces.as_slice())
    }
}

/// Converts a kernel `FaceGeomInfo` snapshot into a `GeomSignature`.
pub(crate) fn face_geom_signature(f: &FaceGeomInfo) -> GeomSignature {
    GeomSignature {
        kind: TopoKind::Face,
        surface_kind: Some(f.surface_kind),
        curve_kind: None,
        dihedral: None,
        normal_or_axis: f.has_normal_or_axis.then_some(f.normal_or_axis),
        centroid: f.centroid,
        measure: f.area,
        radius: f.radius,
        bbox_min: f.bbox_min,
        bbox_max: f.bbox_max,
    }
}

/// Converts a kernel `EdgeGeomInfo` snapshot into a `GeomSignature`.
pub(crate) fn edge_geom_signature(e: &EdgeGeomInfo) -> GeomSignature {
    GeomSignature {
        kind: TopoKind::Edge,
        surface_kind: None,
        curve_kind: Some(e.curve_kind),
        dihedral: Some(e.dihedral),
        normal_or_axis: e.has_direction.then_some(e.direction_or_axis),
        centroid: e.midpoint,
        measure: e.length,
        radius: e.radius,
        bbox_min: e.bbox_min,
        bbox_max: e.bbox_max,
    }
}

#[inline]
pub(crate) fn quantize_mm(val: f64) -> i64 {
    if val.is_finite() {
        (val * 1000.0).round() as i64
    } else {
        i64::MIN
    }
}

#[inline]
fn quantize_vec3(v: [f64; 3]) -> [i64; 3] {
    [quantize_mm(v[0]), quantize_mm(v[1]), quantize_mm(v[2])]
}

pub(crate) type SpatialSortKey = ((i64, i64, i64), [i64; 3], [i64; 3], i64, u32);

/// Builds a deterministic spatial sort key from `(u, v, w)` coordinates projected into `frame`
/// quantized to `1e-3 mm`, with bounding box, measure, and index as secondary tie-breakers.
pub(crate) fn frame_spatial_key(
    pt: [f64; 3],
    sig: &GeomSignature,
    frame: &Plane3D,
    idx: u32,
) -> SpatialSortKey {
    let [u, v] = frame.project_to_2d(pt);
    let delta = [
        pt[0] - frame.origin[0],
        pt[1] - frame.origin[1],
        pt[2] - frame.origin[2],
    ];
    let w = delta[0] * frame.normal[0] + delta[1] * frame.normal[1] + delta[2] * frame.normal[2];
    (
        (quantize_mm(u), quantize_mm(v), quantize_mm(w)),
        quantize_vec3(sig.bbox_min),
        quantize_vec3(sig.bbox_max),
        quantize_mm(sig.measure),
        idx,
    )
}

#[derive(Hash, PartialEq, Eq)]
struct NameGroupKey<'a> {
    origin_feature: &'a FeatureId,
    role: &'a TopoRole,
    history_ops: &'a [HistoryStep],
}

/// Ensures every face in `map` has a unique `TopoName` while preserving non-colliding disambiguators.
pub(crate) fn resolve_face_collisions(map: &mut TopoMap, frame: &Plane3D) {
    let snapshot: Vec<(u32, TopoName, GeomSignature)> = map
        .faces
        .iter()
        .map(|(&idx, rec)| (idx, rec.name.clone(), rec.signature.clone()))
        .collect();

    let mut groups: HashMap<NameGroupKey<'_>, Vec<usize>> = HashMap::new();
    for (pos, (_, name, _)) in snapshot.iter().enumerate() {
        let key = NameGroupKey {
            origin_feature: &name.origin_feature,
            role: &name.role,
            history_ops: &name.history_ops,
        };
        groups.entry(key).or_default().push(pos);
    }

    let mut updates: Vec<(u32, u32)> = Vec::new();
    for positions in groups.values() {
        if positions.len() <= 1 {
            continue;
        }
        let mut counts: HashMap<u32, usize> = HashMap::new();
        for &pos in positions {
            *counts.entry(snapshot[pos].1.disambiguator).or_default() += 1;
        }
        if counts.values().all(|&c| c == 1) {
            continue;
        }

        let mut used: HashSet<u32> = counts
            .iter()
            .filter_map(|(&d, &c)| (c == 1).then_some(d))
            .collect();

        let mut colliding: Vec<(SpatialSortKey, u32)> = positions
            .iter()
            .filter_map(|&pos| {
                let (idx, ref name, ref sig) = snapshot[pos];
                (counts[&name.disambiguator] > 1)
                    .then(|| (frame_spatial_key(sig.centroid, sig, frame, idx), idx))
            })
            .collect();
        colliding.sort_by_key(|a| a.0);

        let mut next_disambig = 0_u32;
        for (_, idx) in colliding {
            while used.contains(&next_disambig) {
                next_disambig += 1;
            }
            used.insert(next_disambig);
            updates.push((idx, next_disambig));
        }
    }

    for (idx, disambig) in updates {
        if let Some(rec) = map.faces.get_mut(&idx) {
            rec.name.disambiguator = disambig;
        }
    }
}

/// Derives canonical edge `TopoName`s from adjacent face hashes and spatial disambiguation.
pub(crate) fn derive_edge_names(
    map: &mut TopoMap,
    edges: &[EdgeGeomInfo],
    frame: &Plane3D,
    fallback_feature: &FeatureId,
) {
    struct PendingEdge {
        edge_index: u32,
        origin_feature: FeatureId,
        role: TopoRole,
        sig: GeomSignature,
        adjacent_faces: Vec<u32>,
    }

    let mut pending = Vec::with_capacity(edges.len());
    for e in edges {
        let sig = edge_geom_signature(e);
        let unique_faces: BTreeSet<u32> = e.adjacent_faces.iter().copied().collect();

        let mut adj_info: Vec<(u64, &FeatureId)> = Vec::with_capacity(unique_faces.len());
        for face_idx in unique_faces {
            if let Some(face_name) = map.face_name(face_idx) {
                adj_info.push((face_name.stable_hash(), &face_name.origin_feature));
            }
        }

        let origin_feature = adj_info
            .iter()
            .map(|(_, feat)| (*feat).clone())
            .max()
            .unwrap_or_else(|| fallback_feature.clone());

        let mut hashes: Vec<u64> = adj_info.iter().map(|(h, _)| *h).collect();
        hashes.sort_unstable();
        hashes.dedup();

        let role = match hashes.as_slice() {
            [] => TopoRole::Imported(sig.to_quantized_hash()),
            [face_hash] => TopoRole::BoundaryEdge {
                face_hash: *face_hash,
            },
            [ha, hb, ..] => TopoRole::DerivedEdge {
                face_a_hash: *ha,
                face_b_hash: *hb,
            },
        };

        pending.push(PendingEdge {
            edge_index: e.edge_index,
            origin_feature,
            role,
            sig,
            adjacent_faces: e.adjacent_faces.clone(),
        });
    }

    let mut groups: HashMap<(FeatureId, TopoRole), Vec<usize>> = HashMap::new();
    for (pos, edge) in pending.iter().enumerate() {
        groups
            .entry((edge.origin_feature.clone(), edge.role.clone()))
            .or_default()
            .push(pos);
    }

    let mut disambiguators = vec![0_u32; pending.len()];
    for positions in groups.values() {
        if positions.len() <= 1 {
            continue;
        }
        let mut sorted: Vec<(SpatialSortKey, usize)> = positions
            .iter()
            .map(|&pos| {
                let p = &pending[pos];
                (
                    frame_spatial_key(p.sig.centroid, &p.sig, frame, p.edge_index),
                    pos,
                )
            })
            .collect();
        sorted.sort_by_key(|a| a.0);
        for (disambig, (_, pos)) in sorted.into_iter().enumerate() {
            disambiguators[pos] = disambig as u32;
        }
    }

    map.edges.clear();
    for (pos, edge) in pending.into_iter().enumerate() {
        let name = TopoName {
            origin_feature: edge.origin_feature,
            role: edge.role,
            history_ops: Vec::new(),
            disambiguator: disambiguators[pos],
        };
        map.insert_edge(edge.edge_index, name, edge.sig, edge.adjacent_faces);
    }
}

fn origin_tag_to_role(tag: &FaceOriginTag) -> TopoRole {
    match tag {
        FaceOriginTag::TopCap => TopoRole::TopCap,
        FaceOriginTag::BottomCap => TopoRole::BottomCap,
        FaceOriginTag::Side { entity_id, seg_idx } => TopoRole::SideFace {
            entity_id: *entity_id,
            seg_idx: *seg_idx,
        },
        FaceOriginTag::RevolveStartCap => TopoRole::RevolveStartCap,
        FaceOriginTag::RevolveEndCap => TopoRole::RevolveEndCap,
        FaceOriginTag::RevolveSide { entity_id, seg_idx } => TopoRole::RevolveSideFace {
            entity_id: *entity_id,
            seg_idx: *seg_idx,
        },
    }
}

fn build_sweep_topo_map(
    feature_id: &FeatureId,
    origins: &[OriginFaceEntry],
    geom: &ShapeTopologyInfo,
    frame: &Plane3D,
) -> TopoMap {
    let mut origin_roles: BTreeMap<u32, TopoRole> = BTreeMap::new();
    for entry in origins {
        origin_roles
            .entry(entry.face_index)
            .or_insert_with(|| origin_tag_to_role(&entry.tag));
    }

    let mut map = TopoMap::default();
    for face in &geom.faces {
        let sig = face_geom_signature(face);
        let role = origin_roles
            .get(&face.face_index)
            .cloned()
            .unwrap_or_else(|| TopoRole::Imported(sig.to_quantized_hash()));
        let name = TopoName {
            origin_feature: feature_id.clone(),
            role,
            history_ops: Vec::new(),
            disambiguator: 0,
        };
        map.insert_face(face.face_index, name, sig);
    }

    resolve_face_collisions(&mut map, frame);
    derive_edge_names(&mut map, &geom.edges, frame, feature_id);
    map
}

/// Builds an initial `TopoMap` from an OCCT extrude feature's face origin tags and inspected topology.
pub fn build_extrude_topo_map(
    feature_id: &FeatureId,
    origins: &[OriginFaceEntry],
    geom: &ShapeTopologyInfo,
    frame: &Plane3D,
) -> TopoMap {
    build_sweep_topo_map(feature_id, origins, geom, frame)
}

/// Builds an initial `TopoMap` from an OCCT revolve feature's face origin tags and inspected topology.
pub fn build_revolve_topo_map(
    feature_id: &FeatureId,
    origins: &[OriginFaceEntry],
    geom: &ShapeTopologyInfo,
    frame: &Plane3D,
) -> TopoMap {
    build_sweep_topo_map(feature_id, origins, geom, frame)
}

/// Builds an initial `TopoMap` for an imported shape without parametric sweep origin tags.
pub fn build_imported_topo_map(feature_id: &FeatureId, geom: &ShapeTopologyInfo) -> TopoMap {
    build_sweep_topo_map(feature_id, &[], geom, &Plane3D::xy())
}
