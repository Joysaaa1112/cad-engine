use cad_types::{
    deg_to_rad, rad_to_deg, AxisDirection, BrokenReferenceDiagnostic, CurveKind, DihedralKind,
    DocError, DocId, EdgePolyline, FaceMeshRange, FeatureId, GeomSignature, HistoryOpKind,
    HistoryReport, HistoryStep, KernelError, KernelErrorCode, PartId, Plane3D, Profile2D,
    ProfileCurve2D, ProfileId, ProfileLoop2D, RankOrder, RenderRequest, SectionPlane,
    SemanticSelector, SurfaceKind, TessellatedMesh, TopoKind, TopoName, TopoRef, TopoRole,
    TopoSelector, ViewPreset, ANGULAR_TOLERANCE_RAD, LINEAR_TOLERANCE_MM,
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
        face_ranges: vec![FaceMeshRange {
            face_index: 0,
            start_tri: 0,
            tri_count: 1,
        }],
        edge_polylines: vec![EdgePolyline {
            edge_index: 0,
            points: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        }],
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

fn assert_vec3_close(a: [f64; 3], b: [f64; 3], tol: f64) {
    for i in 0..3 {
        assert!(
            (a[i] - b[i]).abs() <= tol,
            "component {i} mismatch: {:?} vs {:?}",
            a,
            b
        );
    }
}

#[test]
fn test_plane3d_frames_and_projection() {
    let offset_xy = Plane3D::xy().offset(15.0);
    assert_vec3_close(offset_xy.to_world_2d(3.0, 4.0), [3.0, 4.0, 15.0], 1e-9);

    let err = Plane3D::from_origin_normal([0.0, 0.0, 0.0], [0.0, 0.0, 0.0], None)
        .expect_err("zero normal must fail");
    assert_eq!(err.code, KernelErrorCode::InvalidInput);

    let tilted = Plane3D::from_origin_normal([10.0, -5.0, 2.5], [1.0, 1.0, 1.0], None)
        .expect("tilted plane should succeed");

    for plane in [Plane3D::xy(), Plane3D::xz(), Plane3D::yz(), tilted] {
        let u = 12.34;
        let v = -56.78;
        let world = plane.to_world_2d(u, v);
        let proj = plane.project_to_2d(world);
        assert!(
            (proj[0] - u).abs() <= 1e-9 && (proj[1] - v).abs() <= 1e-9,
            "projection round-trip failed for plane {:?}: got {:?}, expected [{u}, {v}]",
            plane,
            proj
        );
    }
}

#[test]
fn test_topo_name_stable_hash_deterministic() {
    let feat_id = FeatureId("feat-extrude-1".to_string());
    let name_a = TopoName {
        origin_feature: feat_id.clone(),
        role: TopoRole::SideFace {
            entity_id: 4,
            seg_idx: 2,
        },
        history_ops: vec![HistoryStep {
            feature_id: FeatureId("feat-fillet-2".to_string()),
            op: HistoryOpKind::Split,
        }],
        disambiguator: 0,
    };
    let name_b = name_a.clone();

    let h_a1 = name_a.stable_hash();
    let h_a2 = name_a.stable_hash();
    let h_b = name_b.stable_hash();
    assert_ne!(h_a1, 0);
    assert_eq!(h_a1, h_a2);
    assert_eq!(h_a1, h_b);
    assert!(!name_a.short_label().is_empty());

    let mut diff_disambig = name_a.clone();
    diff_disambig.disambiguator = 1;
    assert_ne!(diff_disambig.stable_hash(), h_a1);

    let mut diff_role = name_a.clone();
    diff_role.role = TopoRole::TopCap;
    assert_ne!(diff_role.stable_hash(), h_a1);

    // Check GeomSignature quantized hash stability across sub-micron noise (< 1e-4 mm)
    let sig_a = GeomSignature {
        kind: TopoKind::Face,
        surface_kind: Some(SurfaceKind::Plane),
        curve_kind: None,
        dihedral: None,
        normal_or_axis: Some([0.0, 0.0, 1.0]),
        centroid: [10.0001, 20.0001, 5.0],
        measure: 400.0,
        radius: None,
        bbox_min: [0.0, 0.0, 5.0],
        bbox_max: [20.0, 20.0, 5.0],
    };
    let mut sig_b = sig_a.clone();
    sig_b.centroid = [10.0002, 20.0002, 5.0];
    assert_eq!(sig_a.to_quantized_hash(), sig_b.to_quantized_hash());
}

#[test]
fn test_history_report_backward_compatible_json() {
    let report: HistoryReport =
        serde_json::from_str(r#"{"entries": []}"#).expect("M0 HistoryReport JSON must deserialize");
    assert!(report.entries.is_empty());
    assert!(report.edge_entries.is_empty());
}

#[test]
fn test_topo_selector_and_doc_error_serde_roundtrip() {
    let part_id = PartId("part-main".to_string());
    let feat_id = FeatureId("feat-1".to_string());
    let doc_id = DocId::new_v4();
    let profile_id = ProfileId::new_v4();
    assert!(!doc_id.as_ref().is_empty());
    assert!(!profile_id.as_ref().is_empty());

    let selector = TopoSelector::Semantic(SemanticSelector {
        kind: TopoKind::Edge,
        feature_id: Some(feat_id.clone()),
        normal: Some(AxisDirection::PosZ),
        surface_kind: None,
        curve_kind: Some(CurveKind::Line),
        dihedral: Some(DihedralKind::Convex),
        z_range: Some([19.9, 20.1]),
        x_range: None,
        y_range: None,
        radius_range: None,
        rank: Some(RankOrder::Max),
        adjacent_faces: None,
    });
    let sel_json = serde_json::to_string(&selector).expect("serialize TopoSelector");
    let sel_back: TopoSelector = serde_json::from_str(&sel_json).expect("deserialize TopoSelector");
    assert_eq!(sel_back, selector);

    let missing_ref = TopoRef {
        part_id,
        stable_id: TopoName {
            origin_feature: feat_id.clone(),
            role: TopoRole::DerivedEdge {
                face_a_hash: 11,
                face_b_hash: 22,
            },
            history_ops: vec![],
            disambiguator: 0,
        },
        fallback_hint: None,
        selector_origin: Some("top_edges".to_string()),
    };

    let err = DocError::TransactionFailed {
        step_index: 2,
        cause: Box::new(DocError::BrokenReference(BrokenReferenceDiagnostic {
            feature_id: feat_id,
            param_name: "edges".to_string(),
            missing_ref,
            reason: "edge was deleted by upstream cut".to_string(),
            candidate_alternatives: vec![],
        })),
        suggestion: "re-select top edges or update semantic selector".to_string(),
    };
    let err_json = serde_json::to_string(&err).expect("serialize DocError");
    let err_back: DocError = serde_json::from_str(&err_json).expect("deserialize DocError");
    assert_eq!(err_back, err);

    let profile = Profile2D {
        outer: ProfileLoop2D {
            curves: vec![ProfileCurve2D::Line {
                p0: [0.0, 0.0],
                p1: [10.0, 0.0],
                entity_id: 1,
                seg_idx: 0,
            }],
        },
        holes: vec![],
    };
    let render_req = RenderRequest {
        preset: ViewPreset::Iso,
        camera_eye: None,
        camera_target: None,
        width: 800,
        height: 600,
        overlay_tnp_labels: true,
        section_plane: Some(SectionPlane {
            origin: [0.0, 0.0, 10.0],
            normal: [0.0, 0.0, 1.0],
        }),
        highlight_face_indices: vec![0],
        highlight_edge_indices: vec![1, 2],
    };
    assert_eq!(
        serde_json::from_str::<Profile2D>(&serde_json::to_string(&profile).unwrap()).unwrap(),
        profile
    );
    assert_eq!(
        serde_json::from_str::<RenderRequest>(&serde_json::to_string(&render_req).unwrap())
            .unwrap(),
        render_req
    );

    let sel_schema = schemars::schema_for!(TopoSelector);
    let err_schema = schemars::schema_for!(DocError);
    assert!(serde_json::to_string(&sel_schema)
        .unwrap()
        .contains("Semantic"));
    assert!(serde_json::to_string(&err_schema)
        .unwrap()
        .contains("TransactionFailed"));
}
