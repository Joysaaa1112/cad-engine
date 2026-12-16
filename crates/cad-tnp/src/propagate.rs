use std::collections::{BTreeMap, BTreeSet};

use cad_kernel_occt::ShapeTopologyInfo;
use cad_types::{
    FeatureId, GeomSignature, HistoryKind, HistoryOpKind, HistoryReport, HistoryStep, Plane3D,
    TopoName, TopoRole,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::topo_map::{
    derive_edge_names, face_geom_signature, frame_spatial_key, resolve_face_collisions,
    SpatialSortKey, TopoMap,
};

/// Hint guiding the `TopoRole` assigned to newly generated faces during history propagation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum GeneratedRoleHint {
    Fillet,
    Chamfer,
    Boolean,
    Generic,
}

struct PropagationState<'a> {
    feature_id: &'a FeatureId,
    new_faces: &'a BTreeMap<u32, GeomSignature>,
    frame: &'a Plane3D,
    claimed_faces: BTreeMap<u32, TopoName>,
}

fn apply_modified_face_history(
    state: &mut PropagationState<'_>,
    prev_map: &TopoMap,
    history: &HistoryReport,
    used_sources: &mut BTreeSet<u32>,
    deleted_sources: &mut BTreeSet<u32>,
) {
    let mut src_to_all_targets: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    let mut target_to_srcs: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();

    for entry in &history.entries {
        match entry.kind {
            HistoryKind::Deleted => {
                deleted_sources.insert(entry.source_face_index);
            }
            HistoryKind::Modified => {
                if prev_map.face_name(entry.source_face_index).is_none() {
                    continue;
                }
                for &target in &entry.target_face_indices {
                    if !state.new_faces.contains_key(&target) {
                        continue;
                    }
                    src_to_all_targets
                        .entry(entry.source_face_index)
                        .or_default()
                        .insert(target);
                    if !state.claimed_faces.contains_key(&target) {
                        target_to_srcs
                            .entry(target)
                            .or_default()
                            .insert(entry.source_face_index);
                    }
                }
            }
            HistoryKind::Generated => {}
        }
    }

    let mut split_groups: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (target, srcs) in target_to_srcs {
        if srcs.len() > 1 {
            let mut candidates: Vec<&TopoName> =
                srcs.iter().filter_map(|&s| prev_map.face_name(s)).collect();
            candidates.sort_by(|a, b| {
                a.stable_hash()
                    .cmp(&b.stable_hash())
                    .then_with(|| a.short_label().cmp(&b.short_label()))
            });
            if let Some(chosen) = candidates.first() {
                let mut merged = (*chosen).clone();
                merged.history_ops.push(HistoryStep {
                    feature_id: state.feature_id.clone(),
                    op: HistoryOpKind::Merged,
                });
                state.claimed_faces.insert(target, merged);
                for src in srcs {
                    used_sources.insert(src);
                }
            }
        } else if let Some(&src) = srcs.iter().next() {
            let all_count = src_to_all_targets.get(&src).map_or(0, |set| set.len());
            if all_count <= 1 {
                if let Some(prev_name) = prev_map.face_name(src) {
                    state.claimed_faces.insert(target, prev_name.clone());
                    used_sources.insert(src);
                }
            } else {
                split_groups.entry(src).or_default().push(target);
            }
        }
    }

    for (src, targets) in split_groups {
        let Some(prev_name) = prev_map.face_name(src) else {
            continue;
        };
        let mut sorted: Vec<(SpatialSortKey, u32)> = targets
            .into_iter()
            .map(|t| {
                let sig = &state.new_faces[&t];
                (frame_spatial_key(sig.centroid, sig, state.frame, t), t)
            })
            .collect();
        sorted.sort_by_key(|a| a.0);

        for (disambig, (_, target)) in sorted.into_iter().enumerate() {
            let mut split_name = prev_name.clone();
            split_name.history_ops.push(HistoryStep {
                feature_id: state.feature_id.clone(),
                op: HistoryOpKind::Split,
            });
            split_name.disambiguator = disambig as u32;
            state.claimed_faces.insert(target, split_name);
        }
        used_sources.insert(src);
    }
}

fn apply_edge_generated_faces(
    state: &mut PropagationState<'_>,
    prev_base: &TopoMap,
    base_history: &HistoryReport,
    generated_role_hint: GeneratedRoleHint,
) {
    let mut entries: Vec<(u64, u32, &[u32])> = base_history
        .edge_entries
        .iter()
        .filter(|e| e.kind == HistoryKind::Generated)
        .map(|e| {
            let edge_hash = prev_base
                .edge_name(e.source_edge_index)
                .map_or(0, TopoName::stable_hash);
            (
                edge_hash,
                e.source_edge_index,
                e.generated_face_indices.as_slice(),
            )
        })
        .collect();
    entries.sort_by_key(|(h, idx, _)| (*h, *idx));

    for (edge_hash, _, gen_faces) in entries {
        let mut unclaimed: Vec<(SpatialSortKey, u32)> = gen_faces
            .iter()
            .copied()
            .filter(|t| state.new_faces.contains_key(t) && !state.claimed_faces.contains_key(t))
            .map(|t| {
                let sig = &state.new_faces[&t];
                (frame_spatial_key(sig.centroid, sig, state.frame, t), t)
            })
            .collect();
        unclaimed.sort_by_key(|a| a.0);
        unclaimed.dedup_by_key(|item| item.1);

        let role = match generated_role_hint {
            GeneratedRoleHint::Fillet => TopoRole::FilletFace { edge_hash },
            GeneratedRoleHint::Chamfer => TopoRole::ChamferFace { edge_hash },
            GeneratedRoleHint::Boolean | GeneratedRoleHint::Generic => TopoRole::BooleanFace {
                source_feature: state.feature_id.clone(),
                source_face_hash: edge_hash,
            },
        };

        for (disambig, (_, target)) in unclaimed.into_iter().enumerate() {
            state.claimed_faces.insert(
                target,
                TopoName {
                    origin_feature: state.feature_id.clone(),
                    role: role.clone(),
                    history_ops: Vec::new(),
                    disambiguator: disambig as u32,
                },
            );
        }
    }
}

fn apply_face_generated_entries(
    state: &mut PropagationState<'_>,
    prev_map: &TopoMap,
    history: &HistoryReport,
    generated_role_hint: GeneratedRoleHint,
) {
    for entry in &history.entries {
        if entry.kind != HistoryKind::Generated {
            continue;
        }
        let mut unclaimed: Vec<(SpatialSortKey, u32)> = entry
            .target_face_indices
            .iter()
            .copied()
            .filter(|t| state.new_faces.contains_key(t) && !state.claimed_faces.contains_key(t))
            .map(|t| {
                let sig = &state.new_faces[&t];
                (frame_spatial_key(sig.centroid, sig, state.frame, t), t)
            })
            .collect();
        if unclaimed.is_empty() {
            continue;
        }
        unclaimed.sort_by_key(|a| a.0);
        unclaimed.dedup_by_key(|item| item.1);

        let src_name = prev_map.face_name(entry.source_face_index);
        let src_hash = src_name.map_or(0, TopoName::stable_hash);
        let src_feature = src_name
            .map(|n| n.origin_feature.clone())
            .unwrap_or_else(|| state.feature_id.clone());

        let role = match generated_role_hint {
            GeneratedRoleHint::Fillet => TopoRole::FilletFace {
                edge_hash: src_hash,
            },
            GeneratedRoleHint::Chamfer => TopoRole::ChamferFace {
                edge_hash: src_hash,
            },
            GeneratedRoleHint::Boolean | GeneratedRoleHint::Generic => TopoRole::BooleanFace {
                source_feature: src_feature,
                source_face_hash: src_hash,
            },
        };

        for (disambig, (_, target)) in unclaimed.into_iter().enumerate() {
            state.claimed_faces.insert(
                target,
                TopoName {
                    origin_feature: state.feature_id.clone(),
                    role: role.clone(),
                    history_ops: Vec::new(),
                    disambiguator: disambig as u32,
                },
            );
        }
    }
}

fn strict_geom_match_in_prev(
    target_sig: &GeomSignature,
    prev_map: &TopoMap,
    deleted_sources: &BTreeSet<u32>,
    used_sources: &BTreeSet<u32>,
) -> Option<(u32, TopoName)> {
    let mut best: Option<(f64, u32, TopoName)> = None;

    for (src_idx, src_name, prev_sig) in prev_map.face_entries() {
        if deleted_sources.contains(&src_idx) || used_sources.contains(&src_idx) {
            continue;
        }
        if prev_sig.surface_kind.is_none() || prev_sig.surface_kind != target_sig.surface_kind {
            continue;
        }
        if (prev_sig.measure - target_sig.measure).abs() >= 1e-3 {
            continue;
        }
        let dist = euclidean_dist(prev_sig.centroid, target_sig.centroid);
        if !dist.is_finite() || dist >= 1e-4 {
            continue;
        }
        let normals_match = match (prev_sig.normal_or_axis, target_sig.normal_or_axis) {
            (Some(a), Some(b)) => dot3(a, b) > 0.9999,
            (None, None) => true,
            _ => false,
        };
        if !normals_match {
            continue;
        }
        let replace = best.as_ref().is_none_or(|(best_dist, best_idx, _)| {
            dist < *best_dist || (dist == *best_dist && src_idx < *best_idx)
        });
        if replace {
            best = Some((dist, src_idx, src_name.clone()));
        }
    }

    best.map(|(_, idx, name)| (idx, name))
}

#[inline]
fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn euclidean_dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Propagates persistent `TopoName`s through an OCCT modeling operation (`boolean_op`, `fillet_edges`, `chamfer_edges`).
#[allow(clippy::too_many_arguments)]
pub fn propagate_history(
    feature_id: &FeatureId,
    prev_base: &TopoMap,
    prev_tool: Option<&TopoMap>,
    base_history: &HistoryReport,
    tool_history: Option<&HistoryReport>,
    generated_role_hint: GeneratedRoleHint,
    new_geom: &ShapeTopologyInfo,
    frame: &Plane3D,
) -> TopoMap {
    let mut new_faces: BTreeMap<u32, GeomSignature> = BTreeMap::new();
    for f in &new_geom.faces {
        new_faces.insert(f.face_index, face_geom_signature(f));
    }

    let mut state = PropagationState {
        feature_id,
        new_faces: &new_faces,
        frame,
        claimed_faces: BTreeMap::new(),
    };
    let mut used_base_sources: BTreeSet<u32> = BTreeSet::new();
    let mut deleted_base_sources: BTreeSet<u32> = BTreeSet::new();

    apply_modified_face_history(
        &mut state,
        prev_base,
        base_history,
        &mut used_base_sources,
        &mut deleted_base_sources,
    );

    apply_edge_generated_faces(&mut state, prev_base, base_history, generated_role_hint);

    apply_face_generated_entries(&mut state, prev_base, base_history, generated_role_hint);

    let mut used_tool_sources: BTreeSet<u32> = BTreeSet::new();
    let mut deleted_tool_sources: BTreeSet<u32> = BTreeSet::new();
    if let (Some(tool_map), Some(t_hist)) = (prev_tool, tool_history) {
        apply_modified_face_history(
            &mut state,
            tool_map,
            t_hist,
            &mut used_tool_sources,
            &mut deleted_tool_sources,
        );
        apply_face_generated_entries(&mut state, tool_map, t_hist, generated_role_hint);
    }

    let mut claimed_faces = state.claimed_faces;

    for (&target_idx, target_sig) in &new_faces {
        if claimed_faces.contains_key(&target_idx) {
            continue;
        }
        if let Some((src_idx, matched_name)) = strict_geom_match_in_prev(
            target_sig,
            prev_base,
            &deleted_base_sources,
            &used_base_sources,
        ) {
            used_base_sources.insert(src_idx);
            claimed_faces.insert(target_idx, matched_name);
            continue;
        }
        if let Some(tool_map) = prev_tool {
            if let Some((src_idx, matched_name)) = strict_geom_match_in_prev(
                target_sig,
                tool_map,
                &deleted_tool_sources,
                &used_tool_sources,
            ) {
                used_tool_sources.insert(src_idx);
                claimed_faces.insert(target_idx, matched_name);
                continue;
            }
        }
        let h = target_sig.to_quantized_hash();
        let fallback_role = match generated_role_hint {
            GeneratedRoleHint::Boolean => TopoRole::BooleanFace {
                source_feature: feature_id.clone(),
                source_face_hash: h,
            },
            GeneratedRoleHint::Fillet => TopoRole::FilletFace { edge_hash: h },
            GeneratedRoleHint::Chamfer => TopoRole::ChamferFace { edge_hash: h },
            GeneratedRoleHint::Generic => TopoRole::Imported(h),
        };
        claimed_faces.insert(
            target_idx,
            TopoName {
                origin_feature: feature_id.clone(),
                role: fallback_role,
                history_ops: Vec::new(),
                disambiguator: 0,
            },
        );
    }

    let mut new_map = TopoMap::default();
    for (idx, sig) in new_faces {
        if let Some(name) = claimed_faces.remove(&idx) {
            new_map.insert_face(idx, name, sig);
        }
    }

    resolve_face_collisions(&mut new_map, frame);
    derive_edge_names(&mut new_map, &new_geom.edges, frame, feature_id);
    new_map
}
