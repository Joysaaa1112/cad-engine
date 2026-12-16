use std::f64::consts::PI;

use cad_kernel_occt::{BooleanOp, OcctShape};
use cad_tnp::{
    build_extrude_topo_map, build_imported_topo_map, build_revolve_topo_map, propagate_history,
    resolve_and_pin_selector, resolve_ref, GeneratedRoleHint, TopoMap,
};
use cad_types::{
    AxisDirection, CurveKind, DihedralKind, EdgeHistoryEntry, FeatureId, HistoryEntry, HistoryKind,
    HistoryOpKind, HistoryReport, HistoryStep, PartId, Plane3D, Profile2D, ProfileCurve2D,
    ProfileLoop2D, RankOrder, SemanticSelector, SurfaceKind, TopoKind, TopoRole, TopoSelector,
};

fn rect_loop(x0: f64, y0: f64, x1: f64, y1: f64, entity_base: u32) -> ProfileLoop2D {
    ProfileLoop2D {
        curves: vec![
            ProfileCurve2D::Line {
                p0: [x0, y0],
                p1: [x1, y0],
                entity_id: entity_base,
                seg_idx: 0,
            },
            ProfileCurve2D::Line {
                p0: [x1, y0],
                p1: [x1, y1],
                entity_id: entity_base + 1,
                seg_idx: 0,
            },
            ProfileCurve2D::Line {
                p0: [x1, y1],
                p1: [x0, y1],
                entity_id: entity_base + 2,
                seg_idx: 0,
            },
            ProfileCurve2D::Line {
                p0: [x0, y1],
                p1: [x0, y0],
                entity_id: entity_base + 3,
                seg_idx: 0,
            },
        ],
    }
}

fn assert_vec3_near(actual: [f64; 3], expected: [f64; 3], tol: f64, label: &str) {
    for i in 0..3 {
        assert!(
            (actual[i] - expected[i]).abs() <= tol,
            "{label} component {i}: expected {}, got {} (actual={actual:?}, expected={expected:?})",
            expected[i],
            actual[i]
        );
    }
}

#[test]
fn test_resize_preserves_pinned_edge_and_fillet_does_not_drift() {
    let part_id = PartId("part-1".to_string());
    let extrude_id = FeatureId("feat-extrude-1".to_string());
    let fillet_id = FeatureId("feat-fillet-2".to_string());
    let downstream_id = FeatureId("feat-downstream-3".to_string());
    let frame = Plane3D::xy();

    // v1: 40x30x20 box at [0..40, 0..30, 0..20]
    let profile_v1 = Profile2D {
        outer: rect_loop(0.0, 0.0, 40.0, 30.0, 1),
        holes: Vec::new(),
    };
    let (box_v1, origins_v1) =
        OcctShape::extrude_profile(&frame, &profile_v1, 20.0, false, false).unwrap();
    let geom_v1 = box_v1.inspect_topology().unwrap();
    let map_v1 = build_extrude_topo_map(&extrude_id, &origins_v1, &geom_v1, &frame);

    assert_eq!(map_v1.face_count(), 6);
    assert_eq!(map_v1.edge_count(), 12);

    // Pin the front-top edge (y = 0, z = 20) via semantic selector.
    let selector = TopoSelector::Semantic(SemanticSelector {
        kind: TopoKind::Edge,
        feature_id: Some(extrude_id.clone()),
        curve_kind: Some(CurveKind::Line),
        dihedral: Some(DihedralKind::Convex),
        y_range: Some([-0.1, 0.1]),
        z_range: Some([19.9, 20.1]),
        ..Default::default()
    });
    let pinned = resolve_and_pin_selector(&part_id, &selector, &map_v1, &fillet_id, "edges")
        .expect("front-top edge should match semantic selector");
    assert_eq!(pinned.len(), 1);
    let (edge_idx_v1, pinned_edge_ref) = pinned[0].clone();
    assert!(pinned_edge_ref.selector_origin.is_some());
    assert!(pinned_edge_ref.fallback_hint.is_some());

    // Apply fillet on the pinned edge and pin the generated fillet face.
    let (filleted_v1, fillet_hist_v1) = box_v1.fillet_edges(&[edge_idx_v1], 2.0).unwrap();
    let filleted_geom_v1 = filleted_v1.inspect_topology().unwrap();
    let filleted_map_v1 = propagate_history(
        &fillet_id,
        &map_v1,
        None,
        &fillet_hist_v1,
        None,
        GeneratedRoleHint::Fillet,
        &filleted_geom_v1,
        &frame,
    );
    let expected_edge_hash = pinned_edge_ref.stable_id.stable_hash();
    let fillet_faces_v1: Vec<_> = filleted_map_v1
        .all_faces(&part_id)
        .into_iter()
        .filter(|(_, r, _)| {
            r.stable_id.role
                == TopoRole::FilletFace {
                    edge_hash: expected_edge_hash,
                }
        })
        .collect();
    assert_eq!(fillet_faces_v1.len(), 1);
    let pinned_fillet_face_ref = fillet_faces_v1[0].1.clone();

    // v2: Dimension change shifts coordinates completely: [10..90, 5..55, 0..35]
    // Front-top edge moves from midpoint [20, 0, 20] to [50, 5, 35].
    let profile_v2 = Profile2D {
        outer: rect_loop(10.0, 5.0, 90.0, 55.0, 1),
        holes: Vec::new(),
    };
    let (box_v2, origins_v2) =
        OcctShape::extrude_profile(&frame, &profile_v2, 35.0, false, false).unwrap();
    let geom_v2 = box_v2.inspect_topology().unwrap();
    let map_v2 = build_extrude_topo_map(&extrude_id, &origins_v2, &geom_v2, &frame);

    let edge_idx_v2 = resolve_ref(&pinned_edge_ref, &map_v2, &fillet_id, "edges")
        .expect("pinned edge ref must resolve after upstream resize");
    let resolved_edge_geom = &geom_v2.edges[edge_idx_v2 as usize];
    assert_vec3_near(
        resolved_edge_geom.midpoint,
        [50.0, 5.0, 35.0],
        1e-4,
        "moved front-top edge midpoint",
    );

    // Rebuild fillet on resized box and verify fillet face stays on the front-top edge.
    let (filleted_v2, fillet_hist_v2) = box_v2.fillet_edges(&[edge_idx_v2], 2.0).unwrap();
    let filleted_geom_v2 = filleted_v2.inspect_topology().unwrap();
    let filleted_map_v2 = propagate_history(
        &fillet_id,
        &map_v2,
        None,
        &fillet_hist_v2,
        None,
        GeneratedRoleHint::Fillet,
        &filleted_geom_v2,
        &frame,
    );
    let fillet_face_idx_v2 = resolve_ref(
        &pinned_fillet_face_ref,
        &filleted_map_v2,
        &downstream_id,
        "face",
    )
    .expect("fillet face ref must remain valid after resize");
    let fillet_face_geom_v2 = &filleted_geom_v2.faces[fillet_face_idx_v2 as usize];
    assert_eq!(fillet_face_geom_v2.surface_kind, SurfaceKind::Cylinder);
    assert!(
        (fillet_face_geom_v2.centroid[0] - 50.0).abs() < 1e-3,
        "fillet face X centroid drifted: {}",
        fillet_face_geom_v2.centroid[0]
    );
    assert!(
        fillet_face_geom_v2.centroid[1] > 4.9 && fillet_face_geom_v2.centroid[1] < 8.0,
        "fillet face Y centroid drifted: {}",
        fillet_face_geom_v2.centroid[1]
    );
    assert!(
        fillet_face_geom_v2.centroid[2] > 32.0 && fillet_face_geom_v2.centroid[2] < 35.1,
        "fillet face Z centroid drifted: {}",
        fillet_face_geom_v2.centroid[2]
    );
}

#[test]
fn test_split_face_disambiguation_stays_stable() {
    let part_id = PartId("part-1".to_string());
    let base_id = FeatureId("feat-base-1".to_string());
    let cut_id = FeatureId("feat-slot-2".to_string());
    let downstream_id = FeatureId("feat-downstream-3".to_string());
    let frame = Plane3D::xy();

    let base_profile = Profile2D {
        outer: rect_loop(0.0, 0.0, 40.0, 30.0, 1),
        holes: Vec::new(),
    };
    let (base_shape, base_origins) =
        OcctShape::extrude_profile(&frame, &base_profile, 20.0, false, false).unwrap();
    let base_geom = base_shape.inspect_topology().unwrap();
    let base_map = build_extrude_topo_map(&base_id, &base_origins, &base_geom, &frame);

    // Cut 1: through-slot x in [17, 23], splitting TopCap into left [0..17] and right [23..40].
    let cut_plane = frame.offset(10.0);
    let cutter1_profile = Profile2D {
        outer: rect_loop(17.0, -5.0, 23.0, 35.0, 100),
        holes: Vec::new(),
    };
    let (cutter1, cutter1_origins) =
        OcctShape::extrude_profile(&cut_plane, &cutter1_profile, 15.0, false, false).unwrap();
    let cutter1_geom = cutter1.inspect_topology().unwrap();
    let cutter1_map = build_extrude_topo_map(&cut_id, &cutter1_origins, &cutter1_geom, &cut_plane);

    let (cut_shape1, base_hist1, tool_hist1) =
        base_shape.boolean_op(&cutter1, BooleanOp::Cut).unwrap();
    let cut_geom1 = cut_shape1.inspect_topology().unwrap();
    let cut_map1 = propagate_history(
        &cut_id,
        &base_map,
        Some(&cutter1_map),
        &base_hist1,
        Some(&tool_hist1),
        GeneratedRoleHint::Boolean,
        &cut_geom1,
        &frame,
    );

    let mut top_split_faces: Vec<_> = cut_map1
        .all_faces(&part_id)
        .into_iter()
        .filter(|(_, r, _)| r.stable_id.role == TopoRole::TopCap)
        .collect();
    assert_eq!(
        top_split_faces.len(),
        2,
        "slot cut must split TopCap into 2 faces"
    );
    top_split_faces.sort_by_key(|(_, r, _)| r.stable_id.disambiguator);

    let (_, ref_left, sig_left) = &top_split_faces[0];
    let (_, ref_right, sig_right) = &top_split_faces[1];
    assert_eq!(ref_left.stable_id.disambiguator, 0);
    assert_eq!(ref_right.stable_id.disambiguator, 1);
    assert_eq!(
        ref_left.stable_id.history_ops,
        vec![HistoryStep {
            feature_id: cut_id.clone(),
            op: HistoryOpKind::Split
        }]
    );
    assert_eq!(
        ref_right.stable_id.history_ops,
        vec![HistoryStep {
            feature_id: cut_id.clone(),
            op: HistoryOpKind::Split
        }]
    );
    assert!(sig_left.centroid[0] < 17.0);
    assert!(sig_right.centroid[0] > 23.0);

    let ref_left = ref_left.clone();
    let ref_right = ref_right.clone();

    // Cut 2: widen slot to x in [12, 28]; split faces must retain disambiguators 0 (left) and 1 (right).
    let cutter2_profile = Profile2D {
        outer: rect_loop(12.0, -5.0, 28.0, 35.0, 100),
        holes: Vec::new(),
    };
    let (cutter2, cutter2_origins) =
        OcctShape::extrude_profile(&cut_plane, &cutter2_profile, 15.0, false, false).unwrap();
    let cutter2_geom = cutter2.inspect_topology().unwrap();
    let cutter2_map = build_extrude_topo_map(&cut_id, &cutter2_origins, &cutter2_geom, &cut_plane);

    let (cut_shape2, base_hist2, tool_hist2) =
        base_shape.boolean_op(&cutter2, BooleanOp::Cut).unwrap();
    let cut_geom2 = cut_shape2.inspect_topology().unwrap();
    let cut_map2 = propagate_history(
        &cut_id,
        &base_map,
        Some(&cutter2_map),
        &base_hist2,
        Some(&tool_hist2),
        GeneratedRoleHint::Boolean,
        &cut_geom2,
        &frame,
    );

    let idx_left = resolve_ref(&ref_left, &cut_map2, &downstream_id, "left_top")
        .expect("left split face ref must stay valid");
    let idx_right = resolve_ref(&ref_right, &cut_map2, &downstream_id, "right_top")
        .expect("right split face ref must stay valid");
    assert_ne!(idx_left, idx_right);
    assert!(
        (cut_geom2.faces[idx_left as usize].centroid[0] - 6.0).abs() < 1e-3,
        "left split face moved unexpectedly: {:?}",
        cut_geom2.faces[idx_left as usize].centroid
    );
    assert!(
        (cut_geom2.faces[idx_right as usize].centroid[0] - 34.0).abs() < 1e-3,
        "right split face moved unexpectedly: {:?}",
        cut_geom2.faces[idx_right as usize].centroid
    );
}

#[test]
fn test_deleted_edge_fails_loud_with_candidates() {
    let part_id = PartId("part-1".to_string());
    let base_id = FeatureId("feat-base-1".to_string());
    let cut_id = FeatureId("feat-cut-2".to_string());
    let fillet_id = FeatureId("feat-fillet-3".to_string());
    let frame = Plane3D::xy();

    let base_profile = Profile2D {
        outer: rect_loop(0.0, 0.0, 40.0, 30.0, 1),
        holes: Vec::new(),
    };
    let (base_shape, base_origins) =
        OcctShape::extrude_profile(&frame, &base_profile, 20.0, false, false).unwrap();
    let base_geom = base_shape.inspect_topology().unwrap();
    let base_map = build_extrude_topo_map(&base_id, &base_origins, &base_geom, &frame);

    // Pin the front-top edge (y = 0, z = 20).
    let front_top_sel = TopoSelector::Semantic(SemanticSelector {
        kind: TopoKind::Edge,
        y_range: Some([-0.1, 0.1]),
        z_range: Some([19.9, 20.1]),
        ..Default::default()
    });
    let pinned = resolve_and_pin_selector(&part_id, &front_top_sel, &base_map, &fillet_id, "edges")
        .expect("front-top edge must exist before cut");
    assert_eq!(pinned.len(), 1);
    let pinned_edge_ref = pinned[0].1.clone();

    // Upstream cut deletes the entire front-top quarter (y in [-5, 10], z in [10, 25]).
    let cut_plane = frame.offset(10.0);
    let cutter_profile = Profile2D {
        outer: rect_loop(-5.0, -5.0, 45.0, 10.0, 100),
        holes: Vec::new(),
    };
    let (cutter, cutter_origins) =
        OcctShape::extrude_profile(&cut_plane, &cutter_profile, 15.0, false, false).unwrap();
    let cutter_geom = cutter.inspect_topology().unwrap();
    let cutter_map = build_extrude_topo_map(&cut_id, &cutter_origins, &cutter_geom, &cut_plane);

    let (cut_shape, base_hist, tool_hist) = base_shape.boolean_op(&cutter, BooleanOp::Cut).unwrap();
    let cut_geom = cut_shape.inspect_topology().unwrap();
    let cut_map = propagate_history(
        &cut_id,
        &base_map,
        Some(&cutter_map),
        &base_hist,
        Some(&tool_hist),
        GeneratedRoleHint::Boolean,
        &cut_geom,
        &frame,
    );

    let err = resolve_ref(&pinned_edge_ref, &cut_map, &fillet_id, "edges")
        .expect_err("deleted edge must fail loud instead of guessing a surviving edge");
    assert_eq!(err.feature_id, fillet_id);
    assert_eq!(err.param_name, "edges");
    assert_eq!(err.missing_ref, pinned_edge_ref);
    assert!(!err.reason.is_empty());
    assert!(
        !err.candidate_alternatives.is_empty() && err.candidate_alternatives.len() <= 3,
        "expected 1..=3 ranked candidates, got {}",
        err.candidate_alternatives.len()
    );
    for window in err.candidate_alternatives.windows(2) {
        assert!(
            window[0].score >= window[1].score,
            "candidates must be sorted descending: {} < {}",
            window[0].score,
            window[1].score
        );
    }
    for cand in &err.candidate_alternatives {
        assert!((0.0..=1.0).contains(&cand.score));
        assert_eq!(cand.signature.kind, TopoKind::Edge);
        assert_ne!(
            cand.topo_ref.stable_id.stable_hash(),
            pinned_edge_ref.stable_id.stable_hash()
        );
    }
}

#[test]
fn test_semantic_selector_filters_by_normal_rank_and_surface_kind() {
    let part_id = PartId("part-1".to_string());
    let base_id = FeatureId("feat-base-1".to_string());
    let boss_id = FeatureId("feat-boss-2".to_string());
    let hole_id = FeatureId("feat-hole-3".to_string());
    let query_feat = FeatureId("feat-query-4".to_string());
    let frame = Plane3D::xy();

    // Base plate 40x30x10
    let base_profile = Profile2D {
        outer: rect_loop(0.0, 0.0, 40.0, 30.0, 1),
        holes: Vec::new(),
    };
    let (base, base_origins) =
        OcctShape::extrude_profile(&frame, &base_profile, 10.0, false, false).unwrap();
    let base_geom = base.inspect_topology().unwrap();
    let base_map = build_extrude_topo_map(&base_id, &base_origins, &base_geom, &frame);

    // Boss 20x15x10 on top at z in [10, 20], creating two distinct +Z planar levels (z=10 and z=20).
    let boss_plane = frame.offset(10.0);
    let boss_profile = Profile2D {
        outer: rect_loop(10.0, 7.5, 30.0, 22.5, 20),
        holes: Vec::new(),
    };
    let (boss, boss_origins) =
        OcctShape::extrude_profile(&boss_plane, &boss_profile, 10.0, false, false).unwrap();
    let boss_geom = boss.inspect_topology().unwrap();
    let boss_map = build_extrude_topo_map(&boss_id, &boss_origins, &boss_geom, &boss_plane);

    let (fused, fuse_base_hist, fuse_tool_hist) = base.boolean_op(&boss, BooleanOp::Fuse).unwrap();
    let fused_geom = fused.inspect_topology().unwrap();
    let fused_map = propagate_history(
        &boss_id,
        &base_map,
        Some(&boss_map),
        &fuse_base_hist,
        Some(&fuse_tool_hist),
        GeneratedRoleHint::Boolean,
        &fused_geom,
        &frame,
    );

    // Through-hole cylinder r=4 at (20, 15)
    let cyl_profile = Profile2D {
        outer: ProfileLoop2D {
            curves: vec![ProfileCurve2D::Circle {
                center: [20.0, 15.0],
                radius: 4.0,
                entity_id: 50,
                seg_idx: 0,
            }],
        },
        holes: Vec::new(),
    };
    let (cyl, cyl_origins) =
        OcctShape::extrude_profile(&frame, &cyl_profile, 25.0, false, false).unwrap();
    let cyl_geom = cyl.inspect_topology().unwrap();
    let cyl_map = build_extrude_topo_map(&hole_id, &cyl_origins, &cyl_geom, &frame);

    let (holed, cut_base_hist, cut_tool_hist) = fused.boolean_op(&cyl, BooleanOp::Cut).unwrap();
    let holed_geom = holed.inspect_topology().unwrap();
    let holed_map = propagate_history(
        &hole_id,
        &fused_map,
        Some(&cyl_map),
        &cut_base_hist,
        Some(&cut_tool_hist),
        GeneratedRoleHint::Boolean,
        &holed_geom,
        &frame,
    );

    // 1. +Z planar face with RankOrder::Max -> strictly the highest Z=20 boss top face.
    let top_plane_sel = TopoSelector::Semantic(SemanticSelector {
        kind: TopoKind::Face,
        normal: Some(AxisDirection::PosZ),
        surface_kind: Some(SurfaceKind::Plane),
        rank: Some(RankOrder::Max),
        ..Default::default()
    });
    let top_faces =
        resolve_and_pin_selector(&part_id, &top_plane_sel, &holed_map, &query_feat, "face")
            .expect("highest +Z plane face should resolve");
    assert_eq!(top_faces.len(), 1);
    let (top_face_idx, top_face_ref) = top_faces[0].clone();
    assert!((holed_geom.faces[top_face_idx as usize].centroid[2] - 20.0).abs() < 1e-4);
    let decoded_sel: TopoSelector = serde_json::from_str(&format!(
        r#"{{"Semantic":{}}}"#,
        top_face_ref.selector_origin.as_ref().unwrap()
    ))
    .expect("selector_origin should be valid SemanticSelector JSON");
    assert_eq!(decoded_sel, top_plane_sel);

    // 2. Cylindrical face filtered by SurfaceKind + radius_range + feature_id.
    let cyl_sel = TopoSelector::Semantic(SemanticSelector {
        kind: TopoKind::Face,
        feature_id: Some(hole_id.clone()),
        surface_kind: Some(SurfaceKind::Cylinder),
        radius_range: Some([3.9, 4.1]),
        ..Default::default()
    });
    let cyl_faces =
        resolve_and_pin_selector(&part_id, &cyl_sel, &holed_map, &query_feat, "cyl_face")
            .expect("cylindrical hole face should resolve");
    assert_eq!(cyl_faces.len(), 1);
    let (cyl_face_idx, cyl_face_ref) = cyl_faces[0].clone();
    assert_eq!(
        holed_geom.faces[cyl_face_idx as usize].surface_kind,
        SurfaceKind::Cylinder
    );

    // 3. Circular top edge of the hole filtered by curve_kind, dihedral, z_range, and adjacent_faces.
    let circle_edge_sel = TopoSelector::Semantic(SemanticSelector {
        kind: TopoKind::Edge,
        curve_kind: Some(CurveKind::Circle),
        dihedral: Some(DihedralKind::Convex),
        z_range: Some([19.9, 20.1]),
        adjacent_faces: Some(vec![top_face_ref.clone(), cyl_face_ref.clone()]),
        ..Default::default()
    });
    let hole_top_edges = resolve_and_pin_selector(
        &part_id,
        &circle_edge_sel,
        &holed_map,
        &query_feat,
        "hole_edge",
    )
    .expect("top circular hole edge should resolve");
    assert_eq!(hole_top_edges.len(), 1);
    let edge_geom = &holed_geom.edges[hole_top_edges[0].0 as usize];
    assert_eq!(edge_geom.curve_kind, CurveKind::Circle);
    assert!((edge_geom.midpoint[2] - 20.0).abs() < 1e-4);

    // 4. ByRef selector resolves cleanly and returns the pinned ref.
    let by_ref_res = resolve_and_pin_selector(
        &part_id,
        &TopoSelector::ByRef(top_face_ref.clone()),
        &holed_map,
        &query_feat,
        "by_ref",
    )
    .expect("ByRef selector must resolve");
    assert_eq!(by_ref_res, vec![(top_face_idx, top_face_ref)]);

    // 5. Impossible selector fails loud with BrokenReferenceDiagnostic.
    let empty_sel = TopoSelector::Semantic(SemanticSelector {
        kind: TopoKind::Face,
        surface_kind: Some(SurfaceKind::Sphere),
        ..Default::default()
    });
    let err = resolve_and_pin_selector(&part_id, &empty_sel, &holed_map, &query_feat, "sphere")
        .expect_err("unmatched selector must fail loud");
    assert_eq!(err.feature_id, query_feat);
    assert_eq!(err.param_name, "sphere");
    assert!(!err.candidate_alternatives.is_empty());
}

#[test]
fn test_revolve_imported_merge_chamfer_and_geometric_fallback() {
    let part_id = PartId("part-2".to_string());
    let rev_id = FeatureId("feat-revolve-1".to_string());
    let chamfer_id = FeatureId("feat-chamfer-2".to_string());
    let imp_id = FeatureId("feat-import-3".to_string());
    let merge_id = FeatureId("feat-merge-4".to_string());
    let frame = Plane3D::xy();

    // Partial 90-deg revolve -> has RevolveStartCap, RevolveEndCap, and 4 RevolveSideFace faces.
    let profile = Profile2D {
        outer: rect_loop(10.0, 0.0, 20.0, 15.0, 1),
        holes: Vec::new(),
    };
    let (rev_shape, rev_origins) =
        OcctShape::revolve_profile(&frame, &profile, [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], PI / 2.0)
            .unwrap();
    let rev_geom = rev_shape.inspect_topology().unwrap();
    let rev_map = build_revolve_topo_map(&rev_id, &rev_origins, &rev_geom, &frame);
    assert_eq!(rev_map.face_count(), 6);
    assert!(rev_map
        .all_faces(&part_id)
        .iter()
        .any(|(_, r, _)| r.stable_id.role == TopoRole::RevolveStartCap));
    assert!(rev_map
        .all_faces(&part_id)
        .iter()
        .any(|(_, r, _)| r.stable_id.role == TopoRole::RevolveEndCap));

    // Chamfer an edge on a box -> generates ChamferFace { edge_hash }.
    let box_profile = Profile2D {
        outer: rect_loop(0.0, 0.0, 20.0, 20.0, 1),
        holes: Vec::new(),
    };
    let (box_shape, box_origins) =
        OcctShape::extrude_profile(&frame, &box_profile, 10.0, false, false).unwrap();
    let box_geom = box_shape.inspect_topology().unwrap();
    let box_map = build_extrude_topo_map(&rev_id, &box_origins, &box_geom, &frame);

    let top_edge_idx = box_geom
        .edges
        .iter()
        .find(|e| e.midpoint[2] > 9.9 && e.midpoint[1] < 0.1)
        .unwrap()
        .edge_index;
    let edge_hash = box_map.edge_name(top_edge_idx).unwrap().stable_hash();
    let (chamfered, chamfer_hist) = box_shape.chamfer_edges(&[top_edge_idx], 1.0, 1.0).unwrap();
    let chamfer_geom = chamfered.inspect_topology().unwrap();
    let chamfer_map = propagate_history(
        &chamfer_id,
        &box_map,
        None,
        &chamfer_hist,
        None,
        GeneratedRoleHint::Chamfer,
        &chamfer_geom,
        &frame,
    );
    assert!(chamfer_map
        .all_faces(&part_id)
        .iter()
        .any(|(_, r, _)| r.stable_id.role == TopoRole::ChamferFace { edge_hash }));

    // Imported STEP-style topology map + serde roundtrip
    let imported_map = build_imported_topo_map(&imp_id, &box_geom);
    assert_eq!(imported_map.face_count(), box_geom.faces.len());
    assert_eq!(imported_map.edge_count(), box_geom.edges.len());
    let json = serde_json::to_string(&imported_map).unwrap();
    let roundtrip: TopoMap = serde_json::from_str(&json).unwrap();
    assert_eq!(roundtrip, imported_map);

    // Synthetic N->1 merge + geometric fallback (omitted untouched face)
    let mut synth_hist = HistoryReport::default();
    // Faces 0 and 1 merge into target 0; face 2 is omitted from Modified (tests geometric fallback);
    // faces 3..6 are marked Deleted.
    synth_hist.entries.push(HistoryEntry {
        kind: HistoryKind::Modified,
        source_face_index: 0,
        target_face_indices: vec![0],
    });
    synth_hist.entries.push(HistoryEntry {
        kind: HistoryKind::Modified,
        source_face_index: 1,
        target_face_indices: vec![0],
    });
    for deleted_idx in 3..box_geom.faces.len() as u32 {
        synth_hist.entries.push(HistoryEntry {
            kind: HistoryKind::Deleted,
            source_face_index: deleted_idx,
            target_face_indices: vec![],
        });
    }
    synth_hist.edge_entries = Vec::<EdgeHistoryEntry>::new();

    let merged_map = propagate_history(
        &merge_id,
        &box_map,
        None,
        &synth_hist,
        None,
        GeneratedRoleHint::Boolean,
        &box_geom,
        &frame,
    );
    let merged_name = merged_map.face_name(0).unwrap();
    assert_eq!(
        merged_name.history_ops.last().unwrap().op,
        HistoryOpKind::Merged
    );
    assert_eq!(merged_map.face_name(2), box_map.face_name(2));
}

#[test]
fn test_seam_boundary_edge_custom_axis_and_edge_disambiguation() {
    let part_id = PartId("part-3".to_string());
    let feat_id = FeatureId("feat-hole-plate-1".to_string());
    let query_id = FeatureId("feat-query-2".to_string());
    let frame = Plane3D::xy();

    // Extruded plate with circular hole -> cylinder face has a seam edge with 1 adjacent face
    let profile = Profile2D {
        outer: rect_loop(-20.0, -15.0, 20.0, 15.0, 1),
        holes: vec![ProfileLoop2D {
            curves: vec![ProfileCurve2D::Circle {
                center: [0.0, 0.0],
                radius: 5.0,
                entity_id: 10,
                seg_idx: 0,
            }],
        }],
    };
    let (shape, origins) =
        OcctShape::extrude_profile(&frame, &profile, 20.0, false, false).unwrap();
    let geom = shape.inspect_topology().unwrap();
    let map = build_extrude_topo_map(&feat_id, &origins, &geom, &frame);

    // Verify cylinder seam edge is derived as BoundaryEdge { face_hash: cyl_face_hash }
    let cyl_face_idx = geom
        .faces
        .iter()
        .find(|f| f.surface_kind == SurfaceKind::Cylinder)
        .unwrap()
        .face_index;
    let cyl_face_hash = map.face_name(cyl_face_idx).unwrap().stable_hash();
    let seam_edge_idx = geom
        .edges
        .iter()
        .find(|e| e.adjacent_faces == vec![cyl_face_idx])
        .unwrap()
        .edge_index;
    assert_eq!(
        map.edge_name(seam_edge_idx).unwrap().role,
        TopoRole::BoundaryEdge {
            face_hash: cyl_face_hash
        }
    );
    assert_eq!(map.face_signature(cyl_face_idx).unwrap().radius, Some(5.0));
    assert_eq!(
        map.edge_signature(seam_edge_idx).unwrap().dihedral,
        Some(DihedralKind::Smooth)
    );

    // Custom axis PosX + RankOrder::Min selects the leftmost planar face (x = -20, normal -X? Wait:
    // leftmost face has normal -X, rightmost face has normal +X). Test NegX + Min -> x = -20 face.
    let left_sel = TopoSelector::Semantic(SemanticSelector {
        kind: TopoKind::Face,
        normal: Some(AxisDirection::Custom([-1.0, 0.0, 0.0])),
        rank: Some(RankOrder::Min),
        ..Default::default()
    });
    let left_faces = resolve_and_pin_selector(&part_id, &left_sel, &map, &query_id, "left")
        .expect("custom -X axis selector should match left face");
    assert_eq!(left_faces.len(), 1);
    assert!((geom.faces[left_faces[0].0 as usize].centroid[0] + 20.0).abs() < 1e-4);

    // Degenerate zero custom normal must fail loud rather than matching everything
    let bad_axis_sel = TopoSelector::Semantic(SemanticSelector {
        kind: TopoKind::Face,
        normal: Some(AxisDirection::Custom([0.0, 0.0, 0.0])),
        ..Default::default()
    });
    assert!(resolve_and_pin_selector(&part_id, &bad_axis_sel, &map, &query_id, "bad").is_err());

    // Missing TopoRef without fallback_hint still fails loud with valid candidates
    let mut missing_no_hint = left_faces[0].1.clone();
    missing_no_hint.fallback_hint = None;
    missing_no_hint.stable_id.origin_feature = FeatureId("nonexistent".to_string());
    let err = resolve_ref(&missing_no_hint, &map, &query_id, "face")
        .expect_err("missing ref without fallback hint must fail loud");
    assert!(!err.candidate_alternatives.is_empty());
    assert!(err.candidate_alternatives.len() <= 3);

    // Two edges sharing the exact same two adjacent faces get disambiguators 0 and 1 by frame midpoint
    let mut split_edge_geom = geom.clone();
    let base_top_edge = split_edge_geom
        .edges
        .iter()
        .find(|e| e.adjacent_faces.len() == 2 && e.curve_kind == CurveKind::Line)
        .unwrap()
        .clone();
    let mut dup_edge = base_top_edge.clone();
    dup_edge.edge_index = split_edge_geom.edges.len() as u32;
    dup_edge.midpoint = [
        base_top_edge.midpoint[0] + 5.0,
        base_top_edge.midpoint[1],
        base_top_edge.midpoint[2],
    ];
    split_edge_geom.edges.push(dup_edge);
    let split_edge_map = build_imported_topo_map(&feat_id, &split_edge_geom);
    let orig_name = split_edge_map.edge_name(base_top_edge.edge_index).unwrap();
    let dup_name = split_edge_map
        .edge_name(split_edge_geom.edges.last().unwrap().edge_index)
        .unwrap();
    assert_eq!(orig_name.role, dup_name.role);
    assert_eq!(orig_name.disambiguator, 0);
    assert_eq!(dup_name.disambiguator, 1);
    assert_ne!(orig_name.stable_hash(), dup_name.stable_hash());
}
