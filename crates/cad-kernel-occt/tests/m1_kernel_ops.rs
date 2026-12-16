use std::f64::consts::PI;

use cad_kernel_occt::{BooleanOp, FaceOriginTag, OcctShape};
use cad_types::{
    CurveKind, DihedralKind, HistoryKind, KernelErrorCode, Plane3D, Profile2D, ProfileCurve2D,
    ProfileLoop2D, SurfaceKind, TopoKind,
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

#[test]
fn test_extrude_profile_with_hole_and_origin_tags() {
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

    let (shape, origins) = OcctShape::extrude_profile(&Plane3D::xy(), &profile, 20.0, false, false)
        .expect("extrude with hole should succeed");

    assert_eq!(shape.face_count(), 7);
    let expected_vol = (40.0 * 30.0 - PI * 25.0) * 20.0;
    let vol = shape.volume().expect("volume should succeed");
    assert!(
        (vol - expected_vol).abs() < 1e-2,
        "expected {expected_vol}, got {vol}"
    );

    assert_eq!(origins.len(), 7);
    assert!(origins.iter().any(|o| o.tag == FaceOriginTag::TopCap));
    assert!(origins.iter().any(|o| o.tag == FaceOriginTag::BottomCap));
    for eid in 1..=4 {
        assert!(
            origins.iter().any(|o| o.tag
                == FaceOriginTag::Side {
                    entity_id: eid,
                    seg_idx: 0
                }),
            "missing Side tag for entity {eid}"
        );
    }
    assert!(origins.iter().any(|o| o.tag
        == FaceOriginTag::Side {
            entity_id: 10,
            seg_idx: 0
        }));

    let (sym_shape, _) = OcctShape::extrude_profile(&Plane3D::xy(), &profile, 20.0, true, false)
        .expect("symmetric extrude should succeed");
    let sym_props = sym_shape.mass_properties().unwrap();
    assert!((sym_props.volume_mm3 - expected_vol).abs() < 1e-2);
    assert!((sym_props.bbox_min[2] + 10.0).abs() < 1e-4);
    assert!((sym_props.bbox_max[2] - 10.0).abs() < 1e-4);

    let (flip_shape, _) = OcctShape::extrude_profile(&Plane3D::xy(), &profile, 20.0, false, true)
        .expect("flipped extrude should succeed");
    let flip_props = flip_shape.mass_properties().unwrap();
    assert!((flip_props.volume_mm3 - expected_vol).abs() < 1e-2);
    assert!((flip_props.bbox_min[2] + 20.0).abs() < 1e-4);
    assert!(flip_props.bbox_max[2].abs() < 1e-4);
}

#[test]
fn test_revolve_profile_full_and_partial() {
    let profile = Profile2D {
        outer: rect_loop(10.0, 0.0, 20.0, 15.0, 1),
        holes: Vec::new(),
    };

    let (full_shape, full_origins) = OcctShape::revolve_profile(
        &Plane3D::xy(),
        &profile,
        [0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        2.0 * PI,
    )
    .expect("full revolve should succeed");

    let expected_full_vol = PI * (20.0_f64.powi(2) - 10.0_f64.powi(2)) * 15.0;
    let full_vol = full_shape.volume().unwrap();
    assert!(
        (full_vol - expected_full_vol).abs() < 1e-1,
        "expected {expected_full_vol}, got {full_vol}"
    );
    assert_eq!(full_shape.face_count(), 4);
    assert!(!full_origins.iter().any(|o| matches!(
        o.tag,
        FaceOriginTag::RevolveStartCap | FaceOriginTag::RevolveEndCap
    )));
    for eid in 1..=4 {
        assert!(full_origins.iter().any(|o| o.tag
            == FaceOriginTag::RevolveSide {
                entity_id: eid,
                seg_idx: 0
            }));
    }

    let (partial_shape, partial_origins) = OcctShape::revolve_profile(
        &Plane3D::xy(),
        &profile,
        [0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        PI / 2.0,
    )
    .expect("partial revolve should succeed");

    let partial_vol = partial_shape.volume().unwrap();
    assert!((partial_vol - expected_full_vol * 0.25).abs() < 1e-1);
    assert_eq!(partial_shape.face_count(), 6);
    assert!(partial_origins
        .iter()
        .any(|o| o.tag == FaceOriginTag::RevolveStartCap));
    assert!(partial_origins
        .iter()
        .any(|o| o.tag == FaceOriginTag::RevolveEndCap));
}

#[test]
fn test_boolean_cut_and_fuse_histories() {
    let base_profile = Profile2D {
        outer: rect_loop(0.0, 0.0, 40.0, 30.0, 1),
        holes: Vec::new(),
    };
    let (base, _) =
        OcctShape::extrude_profile(&Plane3D::xy(), &base_profile, 20.0, false, false).unwrap();

    let boss_profile = Profile2D {
        outer: rect_loop(10.0, 10.0, 30.0, 20.0, 10),
        holes: Vec::new(),
    };
    let (boss, _) = OcctShape::extrude_profile(
        &Plane3D::xy().offset(20.0),
        &boss_profile,
        10.0,
        false,
        false,
    )
    .unwrap();

    let (fused, fuse_base_hist, fuse_tool_hist) = base
        .boolean_op(&boss, BooleanOp::Fuse)
        .expect("boolean fuse should succeed");
    let expected_fused_vol = 40.0 * 30.0 * 20.0 + 20.0 * 10.0 * 10.0;
    assert!((fused.volume().unwrap() - expected_fused_vol).abs() < 1e-2);
    assert!(!fuse_base_hist.entries.is_empty());
    assert!(!fuse_tool_hist.entries.is_empty());
    for entry in &fuse_base_hist.entries {
        assert!((entry.source_face_index as usize) < base.face_count());
        for &t in &entry.target_face_indices {
            assert!((t as usize) < fused.face_count());
        }
    }
    for entry in &fuse_tool_hist.entries {
        assert!((entry.source_face_index as usize) < boss.face_count());
        for &t in &entry.target_face_indices {
            assert!((t as usize) < fused.face_count());
        }
    }

    let cyl_profile = Profile2D {
        outer: ProfileLoop2D {
            curves: vec![ProfileCurve2D::Circle {
                center: [20.0, 15.0],
                radius: 5.0,
                entity_id: 20,
                seg_idx: 0,
            }],
        },
        holes: Vec::new(),
    };
    let (cyl, _) =
        OcctShape::extrude_profile(&Plane3D::xy(), &cyl_profile, 30.0, false, false).unwrap();

    let (cut, cut_base_hist, cut_tool_hist) = fused
        .boolean_op(&cyl, BooleanOp::Cut)
        .expect("boolean cut should succeed");
    let expected_cut_vol = expected_fused_vol - PI * 25.0 * 30.0;
    assert!((cut.volume().unwrap() - expected_cut_vol).abs() < 1e-2);
    assert!(!cut_base_hist.entries.is_empty());
    assert!(!cut_tool_hist.entries.is_empty());
    for entry in &cut_base_hist.entries {
        assert!((entry.source_face_index as usize) < fused.face_count());
        for &t in &entry.target_face_indices {
            assert!((t as usize) < cut.face_count());
        }
    }

    let (common, _, _) = base
        .boolean_op(&cyl, BooleanOp::Common)
        .expect("boolean common should succeed");
    let expected_common_vol = PI * 25.0 * 20.0;
    assert!((common.volume().unwrap() - expected_common_vol).abs() < 1e-2);
}

#[test]
fn test_selective_fillet_and_chamfer_with_edge_history() {
    let profile = Profile2D {
        outer: rect_loop(0.0, 0.0, 40.0, 30.0, 1),
        holes: Vec::new(),
    };
    let (box_shape, _) =
        OcctShape::extrude_profile(&Plane3D::xy(), &profile, 20.0, false, false).unwrap();

    let topo = box_shape
        .inspect_topology()
        .expect("inspect_topology should succeed");
    let top_edges: Vec<u32> = topo
        .edges
        .iter()
        .filter(|e| e.midpoint[2] > 19.9 && e.dihedral == DihedralKind::Convex)
        .map(|e| e.edge_index)
        .collect();
    assert_eq!(top_edges.len(), 4);

    let (filleted, fillet_hist) = box_shape
        .fillet_edges(&top_edges, 2.0)
        .expect("selective fillet should succeed");
    assert_eq!(filleted.face_count(), 10);

    let mut generated_fillet_faces = std::collections::BTreeSet::new();
    for &edge_idx in &top_edges {
        let gen_entry = fillet_hist
            .edge_entries
            .iter()
            .find(|e| e.source_edge_index == edge_idx && e.kind == HistoryKind::Generated)
            .expect("missing Generated EdgeHistoryEntry for filleted edge");
        assert!(!gen_entry.generated_face_indices.is_empty());
        for &face_idx in &gen_entry.generated_face_indices {
            assert!((face_idx as usize) < filleted.face_count());
            generated_fillet_faces.insert(face_idx);
        }
    }
    assert_eq!(generated_fillet_faces.len(), 4);

    let filleted_topo = filleted.inspect_topology().unwrap();
    let smooth_count = filleted_topo
        .edges
        .iter()
        .filter(|e| e.dihedral == DihedralKind::Smooth)
        .count();
    assert_eq!(
        smooth_count, 8,
        "4 cylindrical fillet faces have 8 smooth tangent edges"
    );

    let (chamfered, chamfer_hist) = box_shape
        .chamfer_edges(&top_edges, 1.5, 1.5)
        .expect("selective symmetric chamfer should succeed");
    assert_eq!(chamfered.face_count(), 10);
    for &edge_idx in &top_edges {
        let gen_entry = chamfer_hist
            .edge_entries
            .iter()
            .find(|e| e.source_edge_index == edge_idx && e.kind == HistoryKind::Generated)
            .expect("missing Generated EdgeHistoryEntry for chamfered edge");
        assert!(!gen_entry.generated_face_indices.is_empty());
    }

    let (asym_chamfered, _) = box_shape
        .chamfer_edges(&top_edges, 1.0, 2.5)
        .expect("selective asymmetric chamfer should succeed");
    assert_eq!(asym_chamfered.face_count(), 10);
    assert!(asym_chamfered.volume().unwrap() < box_shape.volume().unwrap());
}

#[test]
fn test_inspect_topology_and_measure_distance() {
    let profile = Profile2D {
        outer: rect_loop(0.0, 0.0, 40.0, 30.0, 1),
        holes: Vec::new(),
    };
    let (box_shape, _) =
        OcctShape::extrude_profile(&Plane3D::xy(), &profile, 20.0, false, false).unwrap();

    let topo = box_shape.inspect_topology().unwrap();
    assert_eq!(topo.faces.len(), 6);
    assert_eq!(topo.edges.len(), 12);

    let top_face = topo
        .faces
        .iter()
        .find(|f| f.centroid[2] > 19.9)
        .expect("top face must exist");
    assert_eq!(top_face.surface_kind, SurfaceKind::Plane);
    assert!(top_face.has_normal_or_axis);
    assert!((top_face.normal_or_axis[0]).abs() < 1e-9);
    assert!((top_face.normal_or_axis[1]).abs() < 1e-9);
    assert!((top_face.normal_or_axis[2] - 1.0).abs() < 1e-9);
    assert!((top_face.area - 1200.0).abs() < 1e-4);
    assert_eq!(top_face.radius, None);

    let bottom_face = topo
        .faces
        .iter()
        .find(|f| f.centroid[2] < 0.1)
        .expect("bottom face must exist");
    assert!((bottom_face.normal_or_axis[2] + 1.0).abs() < 1e-9);

    for edge in &topo.edges {
        assert_eq!(edge.curve_kind, CurveKind::Line);
        assert_eq!(edge.dihedral, DihedralKind::Convex);
        assert_eq!(edge.adjacent_faces.len(), 2);
    }

    let props = box_shape.mass_properties().unwrap();
    assert!((props.volume_mm3 - 24_000.0).abs() < 1e-2);
    assert!((props.surface_area_mm2 - 5_200.0).abs() < 1e-2);
    assert!((props.centroid[0] - 20.0).abs() < 1e-4);
    assert!((props.centroid[1] - 15.0).abs() < 1e-4);
    assert!((props.centroid[2] - 10.0).abs() < 1e-4);
    assert!((props.bbox_min[0] - 0.0).abs() < 1e-4);
    assert!((props.bbox_max[0] - 40.0).abs() < 1e-4);
    assert!((props.bbox_max[1] - 30.0).abs() < 1e-4);
    assert!((props.bbox_max[2] - 20.0).abs() < 1e-4);

    let dist = box_shape
        .measure_distance(
            TopoKind::Face,
            bottom_face.face_index,
            TopoKind::Face,
            top_face.face_index,
        )
        .expect("measure_distance should succeed");
    assert!((dist.distance_mm - 20.0).abs() < 1e-4);
    assert!(dist.point_a[2].abs() < 1e-4);
    assert!((dist.point_b[2] - 20.0).abs() < 1e-4);

    let hole_profile = Profile2D {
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
    let (holed, _) =
        OcctShape::extrude_profile(&Plane3D::xy(), &hole_profile, 20.0, false, false).unwrap();
    let holed_topo = holed.inspect_topology().unwrap();
    let cyl_face = holed_topo
        .faces
        .iter()
        .find(|f| f.surface_kind == SurfaceKind::Cylinder)
        .expect("cylindrical hole face must exist");
    assert!((cyl_face.radius.unwrap() - 5.0).abs() < 1e-4);

    let circle_edges: Vec<_> = holed_topo
        .edges
        .iter()
        .filter(|e| e.curve_kind == CurveKind::Circle)
        .collect();
    assert_eq!(circle_edges.len(), 2);
    for ce in circle_edges {
        assert_eq!(ce.dihedral, DihedralKind::Convex);
        assert!((ce.radius.unwrap() - 5.0).abs() < 1e-4);
    }

    let seam_edge = holed_topo
        .edges
        .iter()
        .find(|e| e.adjacent_faces.len() == 1 && e.adjacent_faces[0] == cyl_face.face_index)
        .expect("cylinder seam edge must exist");
    assert_eq!(seam_edge.dihedral, DihedralKind::Smooth);
}

#[test]
fn test_ffi_error_isolation_for_new_ops() {
    let profile = Profile2D {
        outer: rect_loop(0.0, 0.0, 40.0, 30.0, 1),
        holes: Vec::new(),
    };

    let err_zero_depth =
        OcctShape::extrude_profile(&Plane3D::xy(), &profile, 0.0, false, false).unwrap_err();
    assert_eq!(err_zero_depth.code, KernelErrorCode::InvalidInput);

    let err_neg_depth =
        OcctShape::extrude_profile(&Plane3D::xy(), &profile, -5.0, false, false).unwrap_err();
    assert_eq!(err_neg_depth.code, KernelErrorCode::InvalidInput);

    let err_rev_angle = OcctShape::revolve_profile(
        &Plane3D::xy(),
        &profile,
        [0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        0.0,
    )
    .unwrap_err();
    assert_eq!(err_rev_angle.code, KernelErrorCode::InvalidInput);

    let err_rev_axis = OcctShape::revolve_profile(
        &Plane3D::xy(),
        &profile,
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0],
        PI,
    )
    .unwrap_err();
    assert_eq!(err_rev_axis.code, KernelErrorCode::InvalidInput);

    let (box_shape, _) =
        OcctShape::extrude_profile(&Plane3D::xy(), &profile, 20.0, false, false).unwrap();

    let err_empty_edges = box_shape.fillet_edges(&[], 2.0).unwrap_err();
    assert_eq!(err_empty_edges.code, KernelErrorCode::InvalidInput);

    let err_oob_edge = box_shape.fillet_edges(&[999], 2.0).unwrap_err();
    assert_eq!(err_oob_edge.code, KernelErrorCode::InvalidInput);

    let err_excessive_chamfer = box_shape.chamfer_edges(&[0], 50.0, 50.0).unwrap_err();
    assert!(matches!(
        err_excessive_chamfer.code,
        KernelErrorCode::OcctFailure | KernelErrorCode::InvalidInput
    ));

    let err_oob_dist = box_shape
        .measure_distance(TopoKind::Face, 0, TopoKind::Face, 999)
        .unwrap_err();
    assert_eq!(err_oob_dist.code, KernelErrorCode::InvalidInput);
}

#[test]
fn test_extrude_arc_profile_and_concave_dihedral() {
    // D-shaped profile: line from (0, -5) to (0, 5), plus CCW arc from +pi/2 to -pi/2? No:
    // Line (0, -5) -> (10, -5), CCW arc centered at (10, 0) r=5 from -pi/2 to +pi/2 -> (10, 5),
    // Line (10, 5) -> (0, 5), Line (0, 5) -> (0, -5).
    // Area = 10*10 + 0.5*pi*25.
    let d_profile = Profile2D {
        outer: ProfileLoop2D {
            curves: vec![
                ProfileCurve2D::Line {
                    p0: [0.0, -5.0],
                    p1: [10.0, -5.0],
                    entity_id: 1,
                    seg_idx: 0,
                },
                ProfileCurve2D::Arc {
                    center: [10.0, 0.0],
                    radius: 5.0,
                    start_angle: -PI / 2.0,
                    end_angle: PI / 2.0,
                    ccw: true,
                    entity_id: 2,
                    seg_idx: 0,
                },
                ProfileCurve2D::Line {
                    p0: [10.0, 5.0],
                    p1: [0.0, 5.0],
                    entity_id: 3,
                    seg_idx: 0,
                },
                ProfileCurve2D::Line {
                    p0: [0.0, 5.0],
                    p1: [0.0, -5.0],
                    entity_id: 4,
                    seg_idx: 0,
                },
            ],
        },
        holes: Vec::new(),
    };
    let (d_shape, d_origins) =
        OcctShape::extrude_profile(&Plane3D::xz(), &d_profile, 8.0, false, false)
            .expect("arc profile on XZ plane should succeed");
    let expected_d_vol = (100.0 + 0.5 * PI * 25.0) * 8.0;
    assert!(
        (d_shape.volume().unwrap() - expected_d_vol).abs() < 1e-2,
        "unexpected arc extrude volume"
    );
    assert_eq!(d_shape.face_count(), 6);
    assert!(d_origins.iter().any(|o| o.tag
        == FaceOriginTag::Side {
            entity_id: 2,
            seg_idx: 0
        }));

    // L-shaped profile: outer boundary has 1 concave corner at (10, 10)
    let l_profile = Profile2D {
        outer: ProfileLoop2D {
            curves: vec![
                ProfileCurve2D::Line {
                    p0: [0.0, 0.0],
                    p1: [20.0, 0.0],
                    entity_id: 1,
                    seg_idx: 0,
                },
                ProfileCurve2D::Line {
                    p0: [20.0, 0.0],
                    p1: [20.0, 10.0],
                    entity_id: 2,
                    seg_idx: 0,
                },
                ProfileCurve2D::Line {
                    p0: [20.0, 10.0],
                    p1: [10.0, 10.0],
                    entity_id: 3,
                    seg_idx: 0,
                },
                ProfileCurve2D::Line {
                    p0: [10.0, 10.0],
                    p1: [10.0, 20.0],
                    entity_id: 4,
                    seg_idx: 0,
                },
                ProfileCurve2D::Line {
                    p0: [10.0, 20.0],
                    p1: [0.0, 20.0],
                    entity_id: 5,
                    seg_idx: 0,
                },
                ProfileCurve2D::Line {
                    p0: [0.0, 20.0],
                    p1: [0.0, 0.0],
                    entity_id: 6,
                    seg_idx: 0,
                },
            ],
        },
        holes: Vec::new(),
    };
    let (l_shape, _) =
        OcctShape::extrude_profile(&Plane3D::xy(), &l_profile, 10.0, false, false).unwrap();
    let l_topo = l_shape.inspect_topology().unwrap();
    let concave_edges: Vec<_> = l_topo
        .edges
        .iter()
        .filter(|e| e.dihedral == DihedralKind::Concave)
        .collect();
    assert_eq!(
        concave_edges.len(),
        1,
        "L-bracket must have exactly 1 concave vertical edge"
    );
    assert!((concave_edges[0].midpoint[0] - 10.0).abs() < 1e-4);
    assert!((concave_edges[0].midpoint[1] - 10.0).abs() < 1e-4);

    // CW arc + CW outer loop + CCW hole loop on a tilted Plane3D
    let cw_d_profile = Profile2D {
        outer: ProfileLoop2D {
            curves: vec![
                ProfileCurve2D::Line {
                    p0: [0.0, -5.0],
                    p1: [0.0, 5.0],
                    entity_id: 1,
                    seg_idx: 0,
                },
                ProfileCurve2D::Line {
                    p0: [0.0, 5.0],
                    p1: [10.0, 5.0],
                    entity_id: 2,
                    seg_idx: 0,
                },
                ProfileCurve2D::Arc {
                    center: [10.0, 0.0],
                    radius: 5.0,
                    start_angle: PI / 2.0,
                    end_angle: -PI / 2.0,
                    ccw: false,
                    entity_id: 3,
                    seg_idx: 0,
                },
                ProfileCurve2D::Line {
                    p0: [10.0, -5.0],
                    p1: [0.0, -5.0],
                    entity_id: 4,
                    seg_idx: 0,
                },
            ],
        },
        holes: vec![rect_loop(2.0, -2.0, 6.0, 2.0, 20)],
    };
    let tilted = Plane3D::from_origin_normal([5.0, -3.0, 2.0], [1.0, 1.0, 1.0], None).unwrap();
    let (tilted_shape, _) =
        OcctShape::extrude_profile(&tilted, &cw_d_profile, 6.0, false, false).unwrap();
    let expected_tilted_vol = ((100.0 + 0.5 * PI * 25.0) - 16.0) * 6.0;
    assert!((tilted_shape.volume().unwrap() - expected_tilted_vol).abs() < 1e-2);

    // Vertex-to-vertex max diagonal distance on 40x30x20 box
    let diag_box = OcctShape::make_box(40.0, 30.0, 20.0).unwrap();
    let mut max_v_dist = 0.0_f64;
    for a in 0..8 {
        for b in (a + 1)..8 {
            let res = diag_box
                .measure_distance(TopoKind::Vertex, a, TopoKind::Vertex, b)
                .unwrap();
            max_v_dist = max_v_dist.max(res.distance_mm);
        }
    }
    let expected_diag = (40.0_f64.powi(2) + 30.0_f64.powi(2) + 20.0_f64.powi(2)).sqrt();
    assert!((max_v_dist - expected_diag).abs() < 1e-4);

    // Edge-to-edge parallel distance
    let e_dist = diag_box
        .measure_distance(TopoKind::Edge, 0, TopoKind::Edge, 0)
        .unwrap();
    assert!(e_dist.distance_mm.abs() < 1e-9);

    // BooleanOp serde + JsonSchema smoke check
    let encoded = serde_json::to_string(&BooleanOp::Common).unwrap();
    let decoded: BooleanOp = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, BooleanOp::Common);
    let schema = schemars::schema_for!(BooleanOp);
    assert!(!serde_json::to_string(&schema).unwrap().is_empty());
}
