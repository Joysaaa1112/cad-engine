use cad_types::{
    AxisDirection, BrokenReferenceDiagnostic, FeatureId, GeomSignature, PartId, RankOrder,
    SemanticSelector, TopoKind, TopoName, TopoRef, TopoRefCandidate, TopoRole, TopoSelector,
};

use crate::topo_map::TopoMap;

const SPATIAL_RANGE_TOL_MM: f64 = 1e-4;
const NORMAL_DOT_THRESHOLD: f64 = 0.99;

#[inline]
fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn normalize3(v: [f64; 3]) -> Option<[f64; 3]> {
    if !v[0].is_finite() || !v[1].is_finite() || !v[2].is_finite() {
        return None;
    }
    let mag = dot3(v, v).sqrt();
    if mag <= 1e-12 {
        None
    } else {
        Some([v[0] / mag, v[1] / mag, v[2] / mag])
    }
}

fn axis_direction_to_unit(axis: AxisDirection) -> Option<[f64; 3]> {
    match axis {
        AxisDirection::PosX => Some([1.0, 0.0, 0.0]),
        AxisDirection::NegX => Some([-1.0, 0.0, 0.0]),
        AxisDirection::PosY => Some([0.0, 1.0, 0.0]),
        AxisDirection::NegY => Some([0.0, -1.0, 0.0]),
        AxisDirection::PosZ => Some([0.0, 0.0, 1.0]),
        AxisDirection::NegZ => Some([0.0, 0.0, -1.0]),
        AxisDirection::Custom(v) => normalize3(v),
    }
}

#[inline]
fn euclidean_dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

fn infer_topo_kind(topo_ref: &TopoRef) -> TopoKind {
    match topo_ref.stable_id.role {
        TopoRole::DerivedEdge { .. } | TopoRole::BoundaryEdge { .. } => TopoKind::Edge,
        TopoRole::Imported(_) => topo_ref
            .fallback_hint
            .as_ref()
            .map_or(TopoKind::Face, |h| h.kind),
        _ => TopoKind::Face,
    }
}

fn topo_name_matches(candidate: &TopoName, target: &TopoName, target_hash: u64) -> bool {
    candidate == target || candidate.stable_hash() == target_hash
}

fn score_candidate(
    kind: TopoKind,
    candidate_name: &TopoName,
    candidate_sig: &GeomSignature,
    target_name: &TopoName,
    hint: Option<&GeomSignature>,
) -> f64 {
    let Some(hint) = hint else {
        let feat_score: f64 = if candidate_name.origin_feature == target_name.origin_feature {
            0.5
        } else {
            0.0
        };
        let role_score: f64 = if std::mem::discriminant(&candidate_name.role)
            == std::mem::discriminant(&target_name.role)
        {
            0.3
        } else {
            0.0
        };
        return (feat_score + role_score).clamp(0.0, 1.0);
    };

    let normal_alignment = match (
        hint.normal_or_axis.and_then(normalize3),
        candidate_sig.normal_or_axis.and_then(normalize3),
    ) {
        (Some(a), Some(b)) => {
            let d = dot3(a, b);
            match kind {
                TopoKind::Edge => d.abs().clamp(0.0, 1.0),
                TopoKind::Face | TopoKind::Vertex => d.clamp(0.0, 1.0),
            }
        }
        (None, None) => 0.5,
        _ => 0.0,
    };

    let dist = euclidean_dist(hint.centroid, candidate_sig.centroid);
    let dist_score = if dist.is_finite() {
        1.0 / (1.0 + dist / 10.0)
    } else {
        0.0
    };

    let surface_or_curve_match = match kind {
        TopoKind::Face => {
            if hint.surface_kind.is_some() && hint.surface_kind == candidate_sig.surface_kind {
                1.0
            } else {
                0.0
            }
        }
        TopoKind::Edge => {
            if hint.curve_kind.is_some() && hint.curve_kind == candidate_sig.curve_kind {
                1.0
            } else {
                0.0
            }
        }
        TopoKind::Vertex => 0.0,
    };

    (0.5 * normal_alignment + 0.3 * dist_score + 0.2 * surface_or_curve_match).clamp(0.0, 1.0)
}

fn collect_top_candidates(
    kind: TopoKind,
    topo_map: &TopoMap,
    part_id: &PartId,
    target_name: &TopoName,
    hint: Option<&GeomSignature>,
    selector_origin: Option<&str>,
) -> Vec<TopoRefCandidate> {
    let entries: Vec<(u32, &TopoName, &GeomSignature)> = match kind {
        TopoKind::Face => topo_map.face_entries().collect(),
        TopoKind::Edge => topo_map.edge_entries().collect(),
        TopoKind::Vertex => Vec::new(),
    };

    let mut scored: Vec<(f64, u32, TopoRefCandidate)> = entries
        .into_iter()
        .map(|(idx, name, sig)| {
            let score = score_candidate(kind, name, sig, target_name, hint);
            let candidate = TopoRefCandidate {
                topo_ref: TopoRef {
                    part_id: part_id.clone(),
                    stable_id: name.clone(),
                    fallback_hint: Some(sig.clone()),
                    selector_origin: selector_origin.map(str::to_owned),
                },
                signature: sig.clone(),
                score,
            };
            (score, idx, candidate)
        })
        .collect();

    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(3)
        .map(|(_, _, cand)| cand)
        .collect()
}

/// Resolves a persistent `TopoRef` to a 0-based index in `topo_map`, failing loud with ranked
/// candidate alternatives when the referenced topology entity was deleted or is absent.
#[allow(clippy::result_large_err)]
pub fn resolve_ref(
    topo_ref: &TopoRef,
    topo_map: &TopoMap,
    feature_id: &FeatureId,
    param_name: &str,
) -> Result<u32, BrokenReferenceDiagnostic> {
    let target_kind = infer_topo_kind(topo_ref);
    let target_hash = topo_ref.stable_id.stable_hash();

    let found_idx = match target_kind {
        TopoKind::Face => topo_map
            .face_entries()
            .find(|(_, name, _)| topo_name_matches(name, &topo_ref.stable_id, target_hash))
            .map(|(idx, _, _)| idx)
            .or_else(|| {
                if matches!(topo_ref.stable_id.role, TopoRole::Imported(_))
                    && topo_ref.fallback_hint.is_none()
                {
                    topo_map
                        .edge_entries()
                        .find(|(_, name, _)| {
                            topo_name_matches(name, &topo_ref.stable_id, target_hash)
                        })
                        .map(|(idx, _, _)| idx)
                } else {
                    None
                }
            }),
        TopoKind::Edge => topo_map
            .edge_entries()
            .find(|(_, name, _)| topo_name_matches(name, &topo_ref.stable_id, target_hash))
            .map(|(idx, _, _)| idx),
        TopoKind::Vertex => None,
    };

    if let Some(idx) = found_idx {
        return Ok(idx);
    }

    let candidate_alternatives = collect_top_candidates(
        target_kind,
        topo_map,
        &topo_ref.part_id,
        &topo_ref.stable_id,
        topo_ref.fallback_hint.as_ref(),
        topo_ref.selector_origin.as_deref(),
    );

    Err(BrokenReferenceDiagnostic {
        feature_id: feature_id.clone(),
        param_name: param_name.to_string(),
        missing_ref: topo_ref.clone(),
        reason: format!(
            "topological {:?} '{}' (hash {:016x}) was not found in current topology for feature '{}' parameter '{}'",
            target_kind,
            topo_ref.stable_id.short_label(),
            target_hash,
            feature_id,
            param_name
        ),
        candidate_alternatives,
    })
}

#[inline]
fn in_range_tol(value: f64, range: [f64; 2]) -> bool {
    value.is_finite()
        && value >= range[0] - SPATIAL_RANGE_TOL_MM
        && value <= range[1] + SPATIAL_RANGE_TOL_MM
}

fn matches_semantic_selector(
    idx: u32,
    name: &TopoName,
    sig: &GeomSignature,
    sel: &SemanticSelector,
    normal_axis: Option<Option<[f64; 3]>>,
    topo_map: &TopoMap,
) -> bool {
    if let Some(ref fid) = sel.feature_id {
        let matches_feat = name.origin_feature == *fid
            || name.history_ops.iter().any(|step| step.feature_id == *fid);
        if !matches_feat {
            return false;
        }
    }

    if let Some(axis_opt) = normal_axis {
        let Some(axis) = axis_opt else {
            return false;
        };
        let Some(entity_dir) = sig.normal_or_axis.and_then(normalize3) else {
            return false;
        };
        if dot3(entity_dir, axis) < NORMAL_DOT_THRESHOLD {
            return false;
        }
    }

    if let Some(sk) = sel.surface_kind {
        if sig.surface_kind != Some(sk) {
            return false;
        }
    }
    if let Some(ck) = sel.curve_kind {
        if sig.curve_kind != Some(ck) {
            return false;
        }
    }
    if let Some(dh) = sel.dihedral {
        if sig.dihedral != Some(dh) {
            return false;
        }
    }
    if let Some(xr) = sel.x_range {
        if !in_range_tol(sig.centroid[0], xr) {
            return false;
        }
    }
    if let Some(yr) = sel.y_range {
        if !in_range_tol(sig.centroid[1], yr) {
            return false;
        }
    }
    if let Some(zr) = sel.z_range {
        if !in_range_tol(sig.centroid[2], zr) {
            return false;
        }
    }
    if let Some(rr) = sel.radius_range {
        let Some(r) = sig.radius else {
            return false;
        };
        if !in_range_tol(r, rr) {
            return false;
        }
    }

    if sel.kind == TopoKind::Edge {
        if let Some(ref req_faces) = sel.adjacent_faces {
            let Some(adj_face_indices) = topo_map.edge_adjacent_faces(idx) else {
                return false;
            };
            let all_present = req_faces.iter().all(|req_ref| {
                let req_hash = req_ref.stable_id.stable_hash();
                adj_face_indices.iter().any(|&adj_idx| {
                    topo_map
                        .face_name(adj_idx)
                        .is_some_and(|fnm| topo_name_matches(fnm, &req_ref.stable_id, req_hash))
                })
            });
            if !all_present {
                return false;
            }
        }
    }

    true
}

fn score_selector_candidate(
    sel: &SemanticSelector,
    sig: &GeomSignature,
    normal_axis: Option<[f64; 3]>,
) -> f64 {
    let mut total_weight = 0.0;
    let mut total_score = 0.0;

    if let Some(axis) = normal_axis {
        total_weight += 0.5;
        if let Some(dir) = sig.normal_or_axis.and_then(normalize3) {
            total_score += 0.5 * dot3(dir, axis).clamp(0.0, 1.0);
        }
    }
    if let Some(sk) = sel.surface_kind {
        total_weight += 0.25;
        if sig.surface_kind == Some(sk) {
            total_score += 0.25;
        }
    }
    if let Some(ck) = sel.curve_kind {
        total_weight += 0.25;
        if sig.curve_kind == Some(ck) {
            total_score += 0.25;
        }
    }
    if let Some(dh) = sel.dihedral {
        total_weight += 0.15;
        if sig.dihedral == Some(dh) {
            total_score += 0.15;
        }
    }

    for (coord, range_opt) in [
        (sig.centroid[0], sel.x_range),
        (sig.centroid[1], sel.y_range),
        (sig.centroid[2], sel.z_range),
    ] {
        if let Some([lo, hi]) = range_opt {
            total_weight += 0.2;
            let dist = if coord < lo {
                lo - coord
            } else if coord > hi {
                coord - hi
            } else {
                0.0
            };
            if dist.is_finite() {
                total_score += 0.2 * (1.0 / (1.0 + dist / 10.0));
            }
        }
    }

    if total_weight <= 0.0 {
        0.0
    } else {
        (total_score / total_weight).clamp(0.0, 1.0)
    }
}

/// Resolves a `TopoSelector` (`ByRef` or `Semantic`) against `topo_map` and pins every matched
/// entity to a persistent `TopoRef` carrying `selector_origin` and `fallback_hint`.
#[allow(clippy::result_large_err)]
pub fn resolve_and_pin_selector(
    part_id: &PartId,
    selector: &TopoSelector,
    topo_map: &TopoMap,
    feature_id: &FeatureId,
    param_name: &str,
) -> Result<Vec<(u32, TopoRef)>, BrokenReferenceDiagnostic> {
    match selector {
        TopoSelector::ByRef(r) => {
            let idx = resolve_ref(r, topo_map, feature_id, param_name)?;
            Ok(vec![(idx, r.clone())])
        }
        TopoSelector::Semantic(sel) => {
            let normal_axis = sel.normal.map(axis_direction_to_unit);
            let all_items = match sel.kind {
                TopoKind::Face => topo_map.all_faces(part_id),
                TopoKind::Edge => topo_map.all_edges(part_id),
                TopoKind::Vertex => Vec::new(),
            };

            let mut matched: Vec<(u32, TopoRef, GeomSignature)> = all_items
                .iter()
                .filter(|(idx, r, sig)| {
                    matches_semantic_selector(*idx, &r.stable_id, sig, sel, normal_axis, topo_map)
                })
                .cloned()
                .collect();

            if let Some(rank) = sel.rank {
                if !matched.is_empty() {
                    let rank_axis = normal_axis.flatten().unwrap_or([0.0, 0.0, 1.0]);
                    let projections: Vec<f64> = matched
                        .iter()
                        .map(|(_, _, sig)| dot3(sig.centroid, rank_axis))
                        .collect();
                    let extremum = match rank {
                        RankOrder::Max => projections
                            .iter()
                            .copied()
                            .filter(|v| v.is_finite())
                            .fold(f64::NEG_INFINITY, f64::max),
                        RankOrder::Min => projections
                            .iter()
                            .copied()
                            .filter(|v| v.is_finite())
                            .fold(f64::INFINITY, f64::min),
                    };
                    if extremum.is_finite() {
                        let mut filtered = Vec::new();
                        for (item, proj) in matched.into_iter().zip(projections) {
                            if (proj - extremum).abs() <= SPATIAL_RANGE_TOL_MM {
                                filtered.push(item);
                            }
                        }
                        matched = filtered;
                    }
                }
            }

            let sel_json = serde_json::to_string(sel).ok();

            if matched.is_empty() {
                let valid_axis = normal_axis.flatten();
                let mut scored: Vec<(f64, u32, TopoRefCandidate)> = all_items
                    .into_iter()
                    .map(|(idx, mut r, sig)| {
                        let score = score_selector_candidate(sel, &sig, valid_axis);
                        r.selector_origin = sel_json.clone();
                        r.fallback_hint = Some(sig.clone());
                        (
                            score,
                            idx,
                            TopoRefCandidate {
                                topo_ref: r,
                                signature: sig,
                                score,
                            },
                        )
                    })
                    .collect();
                scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
                let candidate_alternatives = scored
                    .into_iter()
                    .take(3)
                    .map(|(_, _, cand)| cand)
                    .collect();

                let missing_ref = TopoRef {
                    part_id: part_id.clone(),
                    stable_id: TopoName {
                        origin_feature: sel
                            .feature_id
                            .clone()
                            .unwrap_or_else(|| feature_id.clone()),
                        role: match sel.kind {
                            TopoKind::Edge => TopoRole::BoundaryEdge { face_hash: 0 },
                            TopoKind::Face | TopoKind::Vertex => TopoRole::Imported(0),
                        },
                        history_ops: Vec::new(),
                        disambiguator: 0,
                    },
                    fallback_hint: None,
                    selector_origin: sel_json,
                };

                return Err(BrokenReferenceDiagnostic {
                    feature_id: feature_id.clone(),
                    param_name: param_name.to_string(),
                    missing_ref,
                    reason: format!(
                        "semantic selector for {:?} matched 0 entities on feature '{}' parameter '{}'",
                        sel.kind, feature_id, param_name
                    ),
                    candidate_alternatives,
                });
            }

            let pinned = matched
                .into_iter()
                .map(|(idx, mut r, sig)| {
                    r.selector_origin = sel_json.clone();
                    r.fallback_hint = Some(sig);
                    (idx, r)
                })
                .collect();
            Ok(pinned)
        }
    }
}
