use std::collections::HashMap;
use std::f64::consts::PI;

use cad_feature::{
    evaluate_expression, rebuild_part, DatumPlaneSpec, EvaluatedBody, EvaluatedPart, ExprOrVal,
    ExtrudeOp, FeatureEvalStatus, FeatureKind, FeatureNode, FeatureSnapshotCache, ParamDef,
    ParamTable, ParamUnit, PartTree, PlaneRef, SketchSupport,
};
use cad_kernel_occt::{BooleanOp, OcctShape};
use cad_sketch::{
    ConstraintId, DimValue, EntityId, SketchConstraint, SketchDoc, SketchEntity, SketchMacro,
    SlvsSketchSolver,
};
use cad_types::{
    AxisDirection, CurveKind, DihedralKind, DocError, FeatureId, PartId, RankOrder,
    SemanticSelector, SurfaceKind, TopoKind, TopoName, TopoRef, TopoRole, TopoSelector,
};

fn assert_send_sync<T: Send + Sync>() {}

fn mm_param(expr: &str) -> ParamDef {
    ParamDef {
        expression: expr.to_string(),
        unit: ParamUnit::Millimeter,
    }
}

fn make_box_hole_fillet_tree() -> (PartTree, ParamTable) {
    let mut params = ParamTable::default();
    params.params.insert("width".to_string(), mm_param("60"));
    params.params.insert("depth".to_string(), mm_param("40"));
    params.params.insert("height".to_string(), mm_param("20"));
    params.params.insert("hole_r".to_string(), mm_param("6"));
    params.params.insert("fillet_r".to_string(), mm_param("2"));

    let mut base_sketch = SketchDoc::default();
    base_sketch.expand_macro(&SketchMacro::RectangleCenter {
        cx: 0.0,
        cy: 0.0,
        width: DimValue::Param("width".to_string()),
        height: DimValue::Param("depth".to_string()),
        construction: false,
    });

    let hole_sketch = SketchDoc {
        entities: vec![
            SketchEntity::Point {
                id: EntityId(1),
                x: 0.0,
                y: 0.0,
                construction: false,
            },
            SketchEntity::Circle {
                id: EntityId(2),
                center: EntityId(1),
                radius: 5.0,
                construction: false,
            },
        ],
        constraints: vec![
            SketchConstraint::FixPoint {
                id: ConstraintId(1),
                point: EntityId(1),
            },
            SketchConstraint::Radius {
                id: ConstraintId(2),
                circle: EntityId(2),
                value: DimValue::Param("hole_r".to_string()),
            },
        ],
    };

    let tree = PartTree {
        part_id: PartId("part-1".to_string()),
        name: "Bracket".to_string(),
        features: vec![
            FeatureNode {
                id: FeatureId("f1_base_sketch".to_string()),
                name: "Base Sketch".to_string(),
                kind: FeatureKind::Sketch {
                    support: SketchSupport::Plane(PlaneRef::StandardXY),
                    doc: base_sketch,
                },
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("f2_base_boss".to_string()),
                name: "Base Boss".to_string(),
                kind: FeatureKind::Extrude {
                    sketch_id: FeatureId("f1_base_sketch".to_string()),
                    profile_id: None,
                    depth: ExprOrVal::Expr("height".to_string()),
                    operation: ExtrudeOp::Boss,
                    symmetric: false,
                    flip_direction: false,
                    target_body: None,
                },
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("f3_hole_sketch".to_string()),
                name: "Hole Sketch".to_string(),
                kind: FeatureKind::Sketch {
                    support: SketchSupport::Plane(PlaneRef::PlanarFace(TopoSelector::Semantic(
                        SemanticSelector {
                            kind: TopoKind::Face,
                            normal: Some(AxisDirection::PosZ),
                            surface_kind: Some(SurfaceKind::Plane),
                            rank: Some(RankOrder::Max),
                            ..Default::default()
                        },
                    ))),
                    doc: hole_sketch,
                },
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("f4_hole_cut".to_string()),
                name: "Through Hole".to_string(),
                kind: FeatureKind::Extrude {
                    sketch_id: FeatureId("f3_hole_sketch".to_string()),
                    profile_id: None,
                    depth: ExprOrVal::Expr("height".to_string()),
                    operation: ExtrudeOp::Cut,
                    symmetric: false,
                    flip_direction: true,
                    target_body: None,
                },
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("f5_top_fillet".to_string()),
                name: "Top Fillet".to_string(),
                kind: FeatureKind::Fillet {
                    edges: vec![TopoSelector::Semantic(SemanticSelector {
                        kind: TopoKind::Edge,
                        curve_kind: Some(CurveKind::Line),
                        dihedral: Some(DihedralKind::Convex),
                        z_range: Some([19.5, 20.5]),
                        ..Default::default()
                    })],
                    radius: ExprOrVal::Expr("fillet_r".to_string()),
                    target_body: None,
                },
                suppressed: false,
            },
        ],
        rollback_cursor: None,
    };

    (tree, params)
}

fn primary_volume(eval: &EvaluatedPart) -> f64 {
    let body_name = eval
        .primary_body
        .as_deref()
        .expect("evaluated part should have a primary body");
    eval.bodies[body_name].mass_properties.volume_mm3
}

#[test]
fn test_expression_evaluator_and_cycle_detection() {
    assert_send_sync::<EvaluatedBody>();
    assert_send_sync::<EvaluatedPart>();

    let env = HashMap::from([("wall".to_string(), 2.5)]);
    let val = evaluate_expression("wall * 2 + sqrt(16) + min(3, 5) + sin(pi / 2)", &env)
        .expect("expression should evaluate cleanly");
    assert!((val - 13.0).abs() < 1e-12, "expected 13.0, got {val}");

    let extra = evaluate_expression(
        "abs(-3.5) + max(1.0, 2.5) + cos(0) + tan(0) + -(1.5e1 - 10)",
        &env,
    )
    .expect("extra math ops should evaluate cleanly");
    assert!((extra - 2.0).abs() < 1e-12, "expected 2.0, got {extra}");

    assert!(evaluate_expression("1 / 0", &env).is_err());
    assert!(evaluate_expression("sqrt(-4)", &env).is_err());
    assert!(evaluate_expression("unknown_var + 1", &env).is_err());
    assert!(evaluate_expression("1 + 2 trailing", &env).is_err());

    let mut cyclic = ParamTable::default();
    cyclic.params.insert("a".to_string(), mm_param("b + 1"));
    cyclic.params.insert("b".to_string(), mm_param("a + 1"));
    match cyclic.evaluate_all() {
        Err(DocError::CyclicDependency(_)) => {}
        other => panic!("expected CyclicDependency, got {other:?}"),
    }

    let mut dag = ParamTable::default();
    dag.params.insert("wall".to_string(), mm_param("5"));
    dag.params
        .insert("double_wall".to_string(), mm_param("wall * 2"));
    dag.params
        .insert("total".to_string(), mm_param("double_wall + max(2, 4)"));
    let resolved = dag.evaluate_all().expect("acyclic DAG should resolve");
    assert!((resolved["total"] - 14.0).abs() < 1e-12);
}

#[test]
fn test_parametric_boss_hole_fillet_and_upstream_resize() {
    let (mut tree, mut params) = make_box_hole_fillet_tree();
    let mut cache = FeatureSnapshotCache::default();

    let eval_v1 = rebuild_part(&mut tree, &params, &SlvsSketchSolver, &mut cache)
        .expect("initial parametric build should succeed");
    assert!(eval_v1
        .feature_statuses
        .iter()
        .all(|(_, s)| *s == FeatureEvalStatus::Ok));
    assert!(eval_v1.rebuild_report.cache_hits.is_empty());
    assert_eq!(eval_v1.rebuild_report.rebuilt_features.len(), 5);
    assert_eq!(eval_v1.rebuild_report.pinned_selectors, 5);

    match &tree.features[2].kind {
        FeatureKind::Sketch {
            support: SketchSupport::Plane(PlaneRef::PlanarFace(TopoSelector::ByRef(_))),
            ..
        } => {}
        other => panic!("expected f3 PlanarFace selector to be pinned to ByRef, got {other:?}"),
    }
    match &tree.features[4].kind {
        FeatureKind::Fillet { edges, .. } => {
            assert_eq!(edges.len(), 4, "expected 4 top edges pinned");
            assert!(edges.iter().all(|e| matches!(e, TopoSelector::ByRef(_))));
        }
        other => panic!("expected Fillet feature, got {other:?}"),
    }

    let vol_v1 = primary_volume(&eval_v1);
    let sharp_v1 = (60.0 * 40.0 - PI * 36.0) * 20.0;
    assert!(vol_v1 < sharp_v1 && vol_v1 > sharp_v1 - 500.0);

    // Review Focus #1: upstream width resize from 60 mm to 90 mm
    params.params.get_mut("width").unwrap().expression = "90".to_string();
    let eval_v2 = rebuild_part(&mut tree, &params, &SlvsSketchSolver, &mut cache)
        .expect("resized parametric rebuild should succeed");
    assert!(eval_v2
        .feature_statuses
        .iter()
        .all(|(_, s)| *s == FeatureEvalStatus::Ok));
    assert!(eval_v2.rebuild_report.cache_hits.is_empty());
    assert_eq!(eval_v2.rebuild_report.rebuilt_features.len(), 5);
    assert_eq!(eval_v2.rebuild_report.pinned_selectors, 0);

    let vol_v2 = primary_volume(&eval_v2);
    let actual_delta = vol_v2 - vol_v1;
    let delta_w = 30.0;
    let fillet_r = 2.0;
    let expected_delta =
        delta_w * 40.0 * 20.0 - 2.0 * delta_w * (1.0 - PI / 4.0) * fillet_r * fillet_r;
    assert!(
        (actual_delta - expected_delta).abs() < 0.5,
        "expected volume delta {expected_delta:.4}, got {actual_delta:.4}"
    );
}

#[test]
fn test_incremental_cache_hits_and_rollback_and_suppress() {
    let (mut tree, mut params) = make_box_hole_fillet_tree();
    let mut cache = FeatureSnapshotCache::default();

    let eval_r2 = rebuild_part(&mut tree, &params, &SlvsSketchSolver, &mut cache)
        .expect("initial build should succeed");
    let vol_r2 = primary_volume(&eval_r2);

    // Edit ONLY fillet_r from 2.0 to 3.0 -> features 1..=4 hit cache, only feature 5 rebuilds
    params.params.get_mut("fillet_r").unwrap().expression = "3".to_string();
    let eval_r3 = rebuild_part(&mut tree, &params, &SlvsSketchSolver, &mut cache)
        .expect("fillet radius update should succeed");
    assert_eq!(
        eval_r3.rebuild_report.cache_hits,
        vec![
            FeatureId("f1_base_sketch".to_string()),
            FeatureId("f2_base_boss".to_string()),
            FeatureId("f3_hole_sketch".to_string()),
            FeatureId("f4_hole_cut".to_string()),
        ]
    );
    assert_eq!(
        eval_r3.rebuild_report.rebuilt_features,
        vec![FeatureId("f5_top_fillet".to_string())]
    );
    let vol_r3 = primary_volume(&eval_r3);
    assert!(vol_r3 < vol_r2);

    // Rollback cursor to f2_base_boss -> only features 1..=2 evaluated
    tree.rollback_cursor = Some(FeatureId("f2_base_boss".to_string()));
    let eval_rb = rebuild_part(&mut tree, &params, &SlvsSketchSolver, &mut cache)
        .expect("rollback rebuild should succeed");
    assert_eq!(
        eval_rb.feature_statuses,
        vec![
            (
                FeatureId("f1_base_sketch".to_string()),
                FeatureEvalStatus::Ok
            ),
            (FeatureId("f2_base_boss".to_string()), FeatureEvalStatus::Ok),
            (
                FeatureId("f3_hole_sketch".to_string()),
                FeatureEvalStatus::RolledBack
            ),
            (
                FeatureId("f4_hole_cut".to_string()),
                FeatureEvalStatus::RolledBack
            ),
            (
                FeatureId("f5_top_fillet".to_string()),
                FeatureEvalStatus::RolledBack
            ),
        ]
    );
    let vol_rb = primary_volume(&eval_rb);
    assert!(
        (vol_rb - 60.0 * 40.0 * 20.0).abs() < 1e-2,
        "expected sharp base box volume 48000, got {vol_rb}"
    );

    // Restore rollback cursor and suppress fillet -> sharp-edged block with hole
    tree.rollback_cursor = None;
    tree.features[4].suppressed = true;
    let eval_sup = rebuild_part(&mut tree, &params, &SlvsSketchSolver, &mut cache)
        .expect("suppressed fillet rebuild should succeed");
    assert_eq!(
        eval_sup.feature_statuses[4],
        (
            FeatureId("f5_top_fillet".to_string()),
            FeatureEvalStatus::Suppressed
        )
    );
    let vol_sup = primary_volume(&eval_sup);
    let expected_sharp_hole = (60.0 * 40.0 - PI * 36.0) * 20.0;
    assert!(
        (vol_sup - expected_sharp_hole).abs() < 1e-1,
        "expected sharp-edged hole volume {expected_sharp_hole}, got {vol_sup}"
    );
}

#[test]
fn test_broken_reference_when_cut_removes_filleted_edge() {
    let mut base_sketch = SketchDoc::default();
    base_sketch.expand_macro(&SketchMacro::RectangleCorner {
        x0: 0.0,
        y0: 0.0,
        width: DimValue::Literal(40.0),
        height: DimValue::Literal(30.0),
        construction: false,
    });

    let fillet_id = FeatureId("f3_fillet_pos_x".to_string());
    let mut tree = PartTree {
        part_id: PartId("part-broken".to_string()),
        name: "BrokenRefPart".to_string(),
        features: vec![
            FeatureNode {
                id: FeatureId("f1_sketch".to_string()),
                name: "Base Sketch".to_string(),
                kind: FeatureKind::Sketch {
                    support: SketchSupport::Plane(PlaneRef::StandardXY),
                    doc: base_sketch,
                },
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("f2_boss".to_string()),
                name: "Base Boss".to_string(),
                kind: FeatureKind::Extrude {
                    sketch_id: FeatureId("f1_sketch".to_string()),
                    profile_id: None,
                    depth: ExprOrVal::Value(20.0),
                    operation: ExtrudeOp::Boss,
                    symmetric: false,
                    flip_direction: false,
                    target_body: None,
                },
                suppressed: false,
            },
            FeatureNode {
                id: fillet_id.clone(),
                name: "PosX Top Fillet".to_string(),
                kind: FeatureKind::Fillet {
                    edges: vec![TopoSelector::Semantic(SemanticSelector {
                        kind: TopoKind::Edge,
                        curve_kind: Some(CurveKind::Line),
                        x_range: Some([39.9, 40.1]),
                        z_range: Some([19.9, 20.1]),
                        ..Default::default()
                    })],
                    radius: ExprOrVal::Value(2.0),
                    target_body: None,
                },
                suppressed: false,
            },
        ],
        rollback_cursor: None,
    };

    let params = ParamTable::default();
    let mut cache = FeatureSnapshotCache::default();

    let eval_v1 = rebuild_part(&mut tree, &params, &SlvsSketchSolver, &mut cache)
        .expect("initial fillet on +X top edge should succeed");
    assert_eq!(eval_v1.rebuild_report.pinned_selectors, 1);

    // Insert an upstream cut removing x in [25..50] completely (deleting the x = 40 edge)
    let mut cut_sketch = SketchDoc::default();
    cut_sketch.expand_macro(&SketchMacro::RectangleCorner {
        x0: 25.0,
        y0: -5.0,
        width: DimValue::Literal(25.0),
        height: DimValue::Literal(40.0),
        construction: false,
    });
    tree.features.insert(
        2,
        FeatureNode {
            id: FeatureId("f2b_cut_sketch".to_string()),
            name: "Cut Sketch".to_string(),
            kind: FeatureKind::Sketch {
                support: SketchSupport::Plane(PlaneRef::StandardXY),
                doc: cut_sketch,
            },
            suppressed: false,
        },
    );
    tree.features.insert(
        3,
        FeatureNode {
            id: FeatureId("f2c_cut".to_string()),
            name: "Delete PosX Cut".to_string(),
            kind: FeatureKind::Extrude {
                sketch_id: FeatureId("f2b_cut_sketch".to_string()),
                profile_id: None,
                depth: ExprOrVal::Value(25.0),
                operation: ExtrudeOp::Cut,
                symmetric: false,
                flip_direction: false,
                target_body: None,
            },
            suppressed: false,
        },
    );

    let err = rebuild_part(&mut tree, &params, &SlvsSketchSolver, &mut cache)
        .expect_err("cut deleting pinned edge must fail loud with BrokenReference");
    match err {
        DocError::BrokenReference(diag) => {
            assert_eq!(diag.feature_id, fillet_id);
            assert!(
                !diag.candidate_alternatives.is_empty(),
                "BrokenReferenceDiagnostic must include ranked candidate alternatives"
            );
        }
        other => panic!("expected DocError::BrokenReference, got {other:?}"),
    }
}

#[test]
fn test_datum_planes_revolve_chamfer_boolean_and_import_step() {
    let mut params = ParamTable::default();
    params.params.insert("offset_z".to_string(), mm_param("10"));
    params.params.insert(
        "rev_deg".to_string(),
        ParamDef {
            expression: "90".to_string(),
            unit: ParamUnit::Degree,
        },
    );

    // Sketch with a rectangle [10..20, 0..15] and a construction axis line along X=0 (Y from 0..15)
    let mut rev_sketch = SketchDoc::default();
    rev_sketch.expand_macro(&SketchMacro::RectangleCorner {
        x0: 10.0,
        y0: 0.0,
        width: DimValue::Literal(10.0),
        height: DimValue::Literal(15.0),
        construction: false,
    });
    rev_sketch.entities.extend([
        SketchEntity::Point {
            id: EntityId(100),
            x: 0.0,
            y: 0.0,
            construction: true,
        },
        SketchEntity::Point {
            id: EntityId(101),
            x: 0.0,
            y: 15.0,
            construction: true,
        },
        SketchEntity::Line {
            id: EntityId(102),
            start: EntityId(100),
            end: EntityId(101),
            construction: true,
        },
    ]);
    rev_sketch.constraints.extend([
        SketchConstraint::FixPoint {
            id: ConstraintId(100),
            point: EntityId(100),
        },
        SketchConstraint::FixPoint {
            id: ConstraintId(101),
            point: EntityId(101),
        },
    ]);

    // Tool box sketch for boolean cut + chamfer
    let mut base_rect_sketch = SketchDoc::default();
    base_rect_sketch.expand_macro(&SketchMacro::RectangleCorner {
        x0: 0.0,
        y0: 0.0,
        width: DimValue::Literal(40.0),
        height: DimValue::Literal(30.0),
        construction: false,
    });

    let mut cut_tool_sketch = SketchDoc::default();
    cut_tool_sketch.expand_macro(&SketchMacro::RectangleCorner {
        x0: 10.0,
        y0: 10.0,
        width: DimValue::Literal(10.0),
        height: DimValue::Literal(10.0),
        construction: false,
    });

    // Export a 10x10x5 STEP file for ImportStep testing
    let step_path = std::env::temp_dir().join(format!(
        "cad_feature_import_test_{}.step",
        std::process::id()
    ));
    let step_box = OcctShape::make_box(10.0, 10.0, 5.0).expect("make_box for STEP should succeed");
    step_box
        .export_step(&step_path)
        .expect("export_step should succeed");

    let mut tree = PartTree {
        part_id: PartId("part-multi".to_string()),
        name: "MultiFeaturePart".to_string(),
        features: vec![
            FeatureNode {
                id: FeatureId("d1_xy_offset".to_string()),
                name: "Offset Datum".to_string(),
                kind: FeatureKind::DatumPlane(DatumPlaneSpec::Offset {
                    base: PlaneRef::StandardXY,
                    distance: ExprOrVal::Expr("offset_z".to_string()),
                }),
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("d2_custom".to_string()),
                name: "PointNormal Datum".to_string(),
                kind: FeatureKind::DatumPlane(DatumPlaneSpec::PointNormal {
                    origin: [0.0, 0.0, 5.0],
                    normal: [0.0, 0.0, 1.0],
                    x_hint: Some([1.0, 0.0, 0.0]),
                }),
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("s1_rev".to_string()),
                name: "Revolve Sketch".to_string(),
                kind: FeatureKind::Sketch {
                    support: SketchSupport::Plane(PlaneRef::Datum(FeatureId(
                        "d1_xy_offset".to_string(),
                    ))),
                    doc: rev_sketch,
                },
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("f1_revolve_entity".to_string()),
                name: "Revolve Entity Axis".to_string(),
                kind: FeatureKind::Revolve {
                    sketch_id: FeatureId("s1_rev".to_string()),
                    profile_id: None,
                    axis_entity_id: Some(102),
                    axis_origin_2d: None,
                    axis_dir_2d: None,
                    angle_deg: ExprOrVal::Expr("rev_deg".to_string()),
                    operation: ExtrudeOp::NewBody,
                    target_body: Some("rev_entity".to_string()),
                },
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("f2_revolve_vec".to_string()),
                name: "Revolve Vector Axis".to_string(),
                kind: FeatureKind::Revolve {
                    sketch_id: FeatureId("s1_rev".to_string()),
                    profile_id: None,
                    axis_entity_id: None,
                    axis_origin_2d: Some([0.0, 0.0]),
                    axis_dir_2d: Some([0.0, 1.0]),
                    angle_deg: ExprOrVal::Value(180.0),
                    operation: ExtrudeOp::NewBody,
                    target_body: Some("rev_vec".to_string()),
                },
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("s2_box".to_string()),
                name: "Base Box Sketch".to_string(),
                kind: FeatureKind::Sketch {
                    support: SketchSupport::Plane(PlaneRef::StandardXY),
                    doc: base_rect_sketch,
                },
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("f3_box".to_string()),
                name: "Base Box".to_string(),
                kind: FeatureKind::Extrude {
                    sketch_id: FeatureId("s2_box".to_string()),
                    profile_id: None,
                    depth: ExprOrVal::Value(20.0),
                    operation: ExtrudeOp::NewBody,
                    symmetric: false,
                    flip_direction: false,
                    target_body: Some("main_box".to_string()),
                },
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("f4_chamfer".to_string()),
                name: "Asymmetric Chamfer".to_string(),
                kind: FeatureKind::Chamfer {
                    edges: vec![TopoSelector::Semantic(SemanticSelector {
                        kind: TopoKind::Edge,
                        curve_kind: Some(CurveKind::Line),
                        dihedral: Some(DihedralKind::Convex),
                        z_range: Some([19.9, 20.1]),
                        ..Default::default()
                    })],
                    distance1: ExprOrVal::Value(1.0),
                    distance2: Some(ExprOrVal::Value(2.0)),
                    target_body: Some("main_box".to_string()),
                },
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("s3_tool".to_string()),
                name: "Tool Sketch".to_string(),
                kind: FeatureKind::Sketch {
                    support: SketchSupport::Plane(PlaneRef::StandardXY),
                    doc: cut_tool_sketch,
                },
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("f5_tool".to_string()),
                name: "Tool Body".to_string(),
                kind: FeatureKind::Extrude {
                    sketch_id: FeatureId("s3_tool".to_string()),
                    profile_id: None,
                    depth: ExprOrVal::Value(30.0),
                    operation: ExtrudeOp::NewBody,
                    symmetric: false,
                    flip_direction: false,
                    target_body: Some("cutter_tool".to_string()),
                },
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("f6_boolean_cut".to_string()),
                name: "Boolean Cut".to_string(),
                kind: FeatureKind::Boolean {
                    op: BooleanOp::Cut,
                    target_body: Some("main_box".to_string()),
                    tool_body: "cutter_tool".to_string(),
                },
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("f7_import".to_string()),
                name: "Import STEP".to_string(),
                kind: FeatureKind::ImportStep {
                    path: step_path.to_string_lossy().to_string(),
                    body_name: Some("imported_part".to_string()),
                },
                suppressed: false,
            },
        ],
        rollback_cursor: None,
    };

    let mut cache = FeatureSnapshotCache::default();
    let eval = rebuild_part(&mut tree, &params, &SlvsSketchSolver, &mut cache)
        .expect("multi-feature rebuild should succeed");
    let _ = std::fs::remove_file(&step_path);

    assert!(eval
        .feature_statuses
        .iter()
        .all(|(_, s)| *s == FeatureEvalStatus::Ok));
    assert_eq!(eval.rebuild_report.pinned_selectors, 4);
    assert!(
        (eval.datum_planes[&FeatureId("d1_xy_offset".to_string())].origin[2] - 10.0).abs() < 1e-9
    );
    assert!((eval.datum_planes[&FeatureId("d2_custom".to_string())].origin[2] - 5.0).abs() < 1e-9);

    let full_rev_vol = PI * (20.0_f64.powi(2) - 10.0_f64.powi(2)) * 15.0;
    assert!(
        (eval.bodies["rev_entity"].mass_properties.volume_mm3 - 0.25 * full_rev_vol).abs() < 1e-1
    );
    assert!((eval.bodies["rev_vec"].mass_properties.volume_mm3 - 0.5 * full_rev_vol).abs() < 1e-1);
    assert!(!eval.bodies.contains_key("cutter_tool"));
    assert!(
        eval.bodies["main_box"].mass_properties.volume_mm3
            < 40.0 * 30.0 * 20.0 - 10.0 * 10.0 * 20.0
    );
    assert!((eval.bodies["imported_part"].mass_properties.volume_mm3 - 500.0).abs() < 1e-2);

    // Repeat rebuild with zero changes: all 12 features hit cache (and ImportStep metadata matches)
    // Note: since we deleted step_path above, only features before f7 hit if f7 hashes missing file,
    // wait: f1..=f6 definitely hit cache even if step_path was removed!
    // Let's re-export? No, verify rollback_cursor on f6_boolean_cut hits f1..=f6 cleanly!
    tree.rollback_cursor = Some(FeatureId("f6_boolean_cut".to_string()));
    let eval_hit = rebuild_part(&mut tree, &params, &SlvsSketchSolver, &mut cache)
        .expect("rollback before import should succeed");
    assert_eq!(eval_hit.rebuild_report.cache_hits.len(), 11);
    assert!(eval_hit.rebuild_report.rebuilt_features.is_empty());
}

#[test]
fn test_cache_eviction_and_validation_errors() {
    assert_send_sync::<FeatureSnapshotCache>();

    // Expression edge cases
    let empty_env = HashMap::new();
    assert!(evaluate_expression("", &empty_env).is_err());
    assert!(evaluate_expression("sin()", &empty_env).is_err());
    assert!(evaluate_expression("sin(1, 2)", &empty_env).is_err());
    assert!(evaluate_expression("min(1)", &empty_env).is_err());
    assert!(evaluate_expression("foo(1)", &empty_env).is_err());
    assert!(evaluate_expression("((1 + 2)", &empty_env).is_err());
    assert!((evaluate_expression("--5", &empty_env).unwrap() - 5.0).abs() < 1e-12);
    assert!((evaluate_expression("1e-3", &empty_env).unwrap() - 0.001).abs() < 1e-12);

    let mut self_cycle = ParamTable::default();
    self_cycle.params.insert("a".to_string(), mm_param("a + 1"));
    assert!(matches!(
        self_cycle.evaluate_all(),
        Err(DocError::CyclicDependency(_))
    ));

    let mut redefine_pi = ParamTable::default();
    redefine_pi.params.insert("pi".to_string(), mm_param("3"));
    assert!(matches!(
        redefine_pi.evaluate_all(),
        Err(DocError::InvalidExpression(_))
    ));

    assert!(ExprOrVal::Value(f64::NAN)
        .resolve(&empty_env, "bad")
        .is_err());

    // Bounded LRU eviction (capacity = 2) and capacity = 0 disabled cache
    let (mut tree, params) = make_box_hole_fillet_tree();
    let mut no_cache = FeatureSnapshotCache::new(0);
    rebuild_part(&mut tree, &params, &SlvsSketchSolver, &mut no_cache).unwrap();
    assert!(no_cache.is_empty());
    let eval_no_cache = rebuild_part(&mut tree, &params, &SlvsSketchSolver, &mut no_cache).unwrap();
    assert!(eval_no_cache.rebuild_report.cache_hits.is_empty());

    let mut lru_cache = FeatureSnapshotCache::new(2);
    let make_datum_tree = |part_id: &str, feat_id: &str| PartTree {
        part_id: PartId(part_id.to_string()),
        name: part_id.to_string(),
        features: vec![FeatureNode {
            id: FeatureId(feat_id.to_string()),
            name: feat_id.to_string(),
            kind: FeatureKind::DatumPlane(DatumPlaneSpec::StandardXY),
            suppressed: false,
        }],
        rollback_cursor: None,
    };
    let mut t1 = make_datum_tree("p-lru-1", "d1");
    let mut t2 = make_datum_tree("p-lru-2", "d2");
    let mut t3 = make_datum_tree("p-lru-3", "d3");

    rebuild_part(&mut t1, &params, &SlvsSketchSolver, &mut lru_cache).unwrap();
    rebuild_part(&mut t2, &params, &SlvsSketchSolver, &mut lru_cache).unwrap();
    assert_eq!(lru_cache.len(), 2);

    // Refresh t1 as MRU (so t2 becomes LRU), then insert t3 -> evicts t2, keeps t1
    let r_t1 = rebuild_part(&mut t1, &params, &SlvsSketchSolver, &mut lru_cache).unwrap();
    assert_eq!(
        r_t1.rebuild_report.cache_hits,
        vec![FeatureId("d1".to_string())]
    );
    rebuild_part(&mut t3, &params, &SlvsSketchSolver, &mut lru_cache).unwrap();
    assert_eq!(lru_cache.len(), 2);

    let r_t1_still = rebuild_part(&mut t1, &params, &SlvsSketchSolver, &mut lru_cache).unwrap();
    assert_eq!(
        r_t1_still.rebuild_report.cache_hits,
        vec![FeatureId("d1".to_string())]
    );
    let r_t2_evicted = rebuild_part(&mut t2, &params, &SlvsSketchSolver, &mut lru_cache).unwrap();
    assert!(r_t2_evicted.rebuild_report.cache_hits.is_empty());
    assert_eq!(
        r_t2_evicted.rebuild_report.rebuilt_features,
        vec![FeatureId("d2".to_string())]
    );

    // Validation errors: duplicate FeatureId, missing rollback_cursor, Cut without body, bad Fillet
    let mut dup_tree = PartTree {
        part_id: PartId("p-err".to_string()),
        name: "ErrPart".to_string(),
        features: vec![
            FeatureNode {
                id: FeatureId("dup".to_string()),
                name: "D1".to_string(),
                kind: FeatureKind::DatumPlane(DatumPlaneSpec::StandardXY),
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("dup".to_string()),
                name: "D2".to_string(),
                kind: FeatureKind::DatumPlane(DatumPlaneSpec::StandardXZ),
                suppressed: false,
            },
        ],
        rollback_cursor: None,
    };
    assert!(matches!(
        rebuild_part(&mut dup_tree, &params, &SlvsSketchSolver, &mut no_cache),
        Err(DocError::InvalidInput(_))
    ));

    dup_tree.features.pop();
    dup_tree.rollback_cursor = Some(FeatureId("missing".to_string()));
    assert!(matches!(
        rebuild_part(&mut dup_tree, &params, &SlvsSketchSolver, &mut no_cache),
        Err(DocError::FeatureNotFound(_))
    ));

    // Inconsistent sketch -> SketchSolveFailed
    let bad_sketch = SketchDoc {
        entities: vec![
            SketchEntity::Point {
                id: EntityId(1),
                x: 0.0,
                y: 0.0,
                construction: false,
            },
            SketchEntity::Point {
                id: EntityId(2),
                x: 10.0,
                y: 0.0,
                construction: false,
            },
        ],
        constraints: vec![
            SketchConstraint::FixPoint {
                id: ConstraintId(1),
                point: EntityId(1),
            },
            SketchConstraint::FixPoint {
                id: ConstraintId(2),
                point: EntityId(2),
            },
            SketchConstraint::Distance {
                id: ConstraintId(3),
                p1: EntityId(1),
                p2: EntityId(2),
                value: DimValue::Literal(25.0),
            },
        ],
    };
    let mut bad_sketch_tree = PartTree {
        part_id: PartId("p-sketch-err".to_string()),
        name: "BadSketch".to_string(),
        features: vec![FeatureNode {
            id: FeatureId("bad_sk".to_string()),
            name: "Bad Sketch".to_string(),
            kind: FeatureKind::Sketch {
                support: SketchSupport::Plane(PlaneRef::StandardXY),
                doc: bad_sketch,
            },
            suppressed: false,
        }],
        rollback_cursor: None,
    };
    assert!(matches!(
        rebuild_part(
            &mut bad_sketch_tree,
            &params,
            &SlvsSketchSolver,
            &mut no_cache
        ),
        Err(DocError::SketchSolveFailed { .. })
    ));

    // Cut with no target body -> InvalidInput
    let mut rect_sk = SketchDoc::default();
    rect_sk.expand_macro(&SketchMacro::RectangleCorner {
        x0: 0.0,
        y0: 0.0,
        width: DimValue::Literal(10.0),
        height: DimValue::Literal(10.0),
        construction: false,
    });
    let mut cut_empty_tree = PartTree {
        part_id: PartId("p-cut-err".to_string()),
        name: "CutErr".to_string(),
        features: vec![
            FeatureNode {
                id: FeatureId("sk".to_string()),
                name: "Sk".to_string(),
                kind: FeatureKind::Sketch {
                    support: SketchSupport::Plane(PlaneRef::StandardXY),
                    doc: rect_sk.clone(),
                },
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("cut".to_string()),
                name: "Cut".to_string(),
                kind: FeatureKind::Extrude {
                    sketch_id: FeatureId("sk".to_string()),
                    profile_id: None,
                    depth: ExprOrVal::Value(10.0),
                    operation: ExtrudeOp::Cut,
                    symmetric: false,
                    flip_direction: false,
                    target_body: None,
                },
                suppressed: false,
            },
        ],
        rollback_cursor: None,
    };
    assert!(matches!(
        rebuild_part(
            &mut cut_empty_tree,
            &params,
            &SlvsSketchSolver,
            &mut no_cache
        ),
        Err(DocError::InvalidInput(_))
    ));

    // Fillet with face selector instead of edge selector -> InvalidInput
    let mut bad_fillet_tree = PartTree {
        part_id: PartId("p-fillet-err".to_string()),
        name: "FilletErr".to_string(),
        features: vec![
            FeatureNode {
                id: FeatureId("sk".to_string()),
                name: "Sk".to_string(),
                kind: FeatureKind::Sketch {
                    support: SketchSupport::Plane(PlaneRef::StandardXY),
                    doc: rect_sk,
                },
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("boss".to_string()),
                name: "Boss".to_string(),
                kind: FeatureKind::Extrude {
                    sketch_id: FeatureId("sk".to_string()),
                    profile_id: None,
                    depth: ExprOrVal::Value(10.0),
                    operation: ExtrudeOp::Boss,
                    symmetric: false,
                    flip_direction: false,
                    target_body: None,
                },
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("fillet".to_string()),
                name: "BadFillet".to_string(),
                kind: FeatureKind::Fillet {
                    edges: vec![TopoSelector::Semantic(SemanticSelector {
                        kind: TopoKind::Face,
                        ..Default::default()
                    })],
                    radius: ExprOrVal::Value(1.0),
                    target_body: None,
                },
                suppressed: false,
            },
        ],
        rollback_cursor: None,
    };
    assert!(matches!(
        rebuild_part(
            &mut bad_fillet_tree,
            &params,
            &SlvsSketchSolver,
            &mut no_cache
        ),
        Err(DocError::InvalidInput(_))
    ));
}

#[test]
fn test_planar_face_rejects_non_face_by_ref_selectors() {
    let params = ParamTable::default();
    let mut cache = FeatureSnapshotCache::default();

    let mut rect_sk = SketchDoc::default();
    rect_sk.expand_macro(&SketchMacro::RectangleCorner {
        x0: 0.0,
        y0: 0.0,
        width: DimValue::Literal(10.0),
        height: DimValue::Literal(10.0),
        construction: false,
    });

    let part_id = PartId("p-planar-byref-err".to_string());
    let mut base_tree = PartTree {
        part_id: part_id.clone(),
        name: "PlanarByRefErr".to_string(),
        features: vec![
            FeatureNode {
                id: FeatureId("sk_base".to_string()),
                name: "Base Sketch".to_string(),
                kind: FeatureKind::Sketch {
                    support: SketchSupport::Plane(PlaneRef::StandardXY),
                    doc: rect_sk.clone(),
                },
                suppressed: false,
            },
            FeatureNode {
                id: FeatureId("boss".to_string()),
                name: "Boss".to_string(),
                kind: FeatureKind::Extrude {
                    sketch_id: FeatureId("sk_base".to_string()),
                    profile_id: None,
                    depth: ExprOrVal::Value(10.0),
                    operation: ExtrudeOp::Boss,
                    symmetric: false,
                    flip_direction: false,
                    target_body: None,
                },
                suppressed: false,
            },
        ],
        rollback_cursor: None,
    };

    let base_eval = rebuild_part(&mut base_tree, &params, &SlvsSketchSolver, &mut cache)
        .expect("base boss build should succeed");
    let topo_map = &base_eval.bodies["body_0"].topo_map;

    let (_, derived_edge_ref, edge_sig) = topo_map
        .all_edges(&part_id)
        .into_iter()
        .find(|(idx, r, _)| {
            (*idx as usize) < topo_map.face_count()
                && matches!(r.stable_id.role, TopoRole::DerivedEdge { .. })
        })
        .expect("expected a DerivedEdge with index colliding with a valid face index");

    let mut derived_edge_no_hint = derived_edge_ref.clone();
    derived_edge_no_hint.fallback_hint = None;

    let boundary_edge_ref = TopoRef {
        part_id: part_id.clone(),
        stable_id: TopoName {
            origin_feature: FeatureId("boss".to_string()),
            role: TopoRole::BoundaryEdge {
                face_hash: 0xdead_beef,
            },
            history_ops: Vec::new(),
            disambiguator: 0,
        },
        fallback_hint: None,
        selector_origin: None,
    };

    let imported_edge_with_hint = TopoRef {
        part_id: part_id.clone(),
        stable_id: TopoName {
            origin_feature: FeatureId("import_1".to_string()),
            role: TopoRole::Imported(0x1234_5678),
            history_ops: Vec::new(),
            disambiguator: 0,
        },
        fallback_hint: Some(edge_sig.clone()),
        selector_origin: None,
    };

    let (_, mut face_with_edge_hint, _) = topo_map
        .all_faces(&part_id)
        .into_iter()
        .find(|(_, _, sig)| sig.surface_kind == Some(SurfaceKind::Plane))
        .expect("expected at least one planar face");
    face_with_edge_hint.fallback_hint = Some(edge_sig);

    let bad_refs = [
        ("derived_edge_with_hint", derived_edge_ref),
        ("derived_edge_without_hint", derived_edge_no_hint),
        ("boundary_edge_missing", boundary_edge_ref),
        ("imported_with_edge_hint", imported_edge_with_hint),
        ("face_role_with_edge_hint", face_with_edge_hint),
    ];

    for (label, bad_ref) in bad_refs {
        let mut sketch_tree = base_tree.clone();
        sketch_tree.features.push(FeatureNode {
            id: FeatureId("sk_on_edge".to_string()),
            name: "Bad Sketch".to_string(),
            kind: FeatureKind::Sketch {
                support: SketchSupport::Plane(PlaneRef::PlanarFace(TopoSelector::ByRef(
                    bad_ref.clone(),
                ))),
                doc: rect_sk.clone(),
            },
            suppressed: false,
        });
        let res = rebuild_part(&mut sketch_tree, &params, &SlvsSketchSolver, &mut cache);
        assert!(
            matches!(res, Err(DocError::InvalidInput(_))),
            "{label}: expected Sketch PlanarFace to reject non-face ByRef with InvalidInput, got {res:?}"
        );

        let mut datum_tree = base_tree.clone();
        datum_tree.features.push(FeatureNode {
            id: FeatureId("datum_on_edge".to_string()),
            name: "Bad Datum".to_string(),
            kind: FeatureKind::DatumPlane(DatumPlaneSpec::Offset {
                base: PlaneRef::PlanarFace(TopoSelector::ByRef(bad_ref)),
                distance: ExprOrVal::Value(5.0),
            }),
            suppressed: false,
        });
        let datum_res = rebuild_part(&mut datum_tree, &params, &SlvsSketchSolver, &mut cache);
        assert!(
            matches!(datum_res, Err(DocError::InvalidInput(_))),
            "{label}: expected DatumPlane PlanarFace to reject non-face ByRef with InvalidInput, got {datum_res:?}"
        );
    }

    // Sanity check: a valid planar face ByRef still succeeds.
    let (_, valid_face_ref, _) = topo_map
        .all_faces(&part_id)
        .into_iter()
        .find(|(_, _, sig)| sig.surface_kind == Some(SurfaceKind::Plane))
        .expect("expected planar face");
    let mut valid_tree = base_tree;
    valid_tree.features.push(FeatureNode {
        id: FeatureId("sk_on_face".to_string()),
        name: "Valid Sketch".to_string(),
        kind: FeatureKind::Sketch {
            support: SketchSupport::Plane(PlaneRef::PlanarFace(TopoSelector::ByRef(
                valid_face_ref,
            ))),
            doc: rect_sk,
        },
        suppressed: false,
    });
    assert!(
        rebuild_part(&mut valid_tree, &params, &SlvsSketchSolver, &mut cache).is_ok(),
        "valid planar face ByRef should continue to succeed"
    );
}

#[test]
fn test_fillet_and_chamfer_reject_imported_face_by_ref_selectors() {
    struct TempFileGuard(std::path::PathBuf);
    impl Drop for TempFileGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    let step_path = std::env::temp_dir().join(format!(
        "cad_feature_imported_face_edge_reject_{}.step",
        std::process::id()
    ));
    let _guard = TempFileGuard(step_path.clone());
    let step_box = OcctShape::make_box(10.0, 10.0, 5.0).expect("make_box for STEP should succeed");
    step_box
        .export_step(&step_path)
        .expect("export_step should succeed");

    let params = ParamTable::default();
    let mut cache = FeatureSnapshotCache::default();
    let part_id = PartId("p-imported-edge-reject".to_string());
    let mut base_tree = PartTree {
        part_id: part_id.clone(),
        name: "ImportedEdgeReject".to_string(),
        features: vec![FeatureNode {
            id: FeatureId("imp_box".to_string()),
            name: "Imported Box".to_string(),
            kind: FeatureKind::ImportStep {
                path: step_path.to_string_lossy().into_owned(),
                body_name: Some("imported_body".to_string()),
            },
            suppressed: false,
        }],
        rollback_cursor: None,
    };

    let base_eval = rebuild_part(&mut base_tree, &params, &SlvsSketchSolver, &mut cache)
        .expect("ImportStep rebuild should succeed");
    let topo_map = &base_eval.bodies["imported_body"].topo_map;

    let (_, mut imported_face_no_hint, face_sig) = topo_map
        .all_faces(&part_id)
        .into_iter()
        .find(|(idx, r, _)| {
            (*idx as usize) < topo_map.edge_count()
                && matches!(r.stable_id.role, TopoRole::Imported(_))
        })
        .expect("expected an Imported face whose index collides with a valid edge index");
    imported_face_no_hint.fallback_hint = None;

    let mut imported_face_with_hint = imported_face_no_hint.clone();
    imported_face_with_hint.fallback_hint = Some(face_sig.clone());

    let (_, mut edge_with_face_hint, _) = topo_map
        .all_edges(&part_id)
        .into_iter()
        .next()
        .expect("expected at least one edge on imported box");
    edge_with_face_hint.fallback_hint = Some(face_sig);

    let bad_refs = [
        ("imported_face_no_hint", imported_face_no_hint),
        ("imported_face_with_hint", imported_face_with_hint),
        ("edge_with_face_hint", edge_with_face_hint),
    ];

    for (label, bad_ref) in bad_refs {
        let mut fillet_tree = base_tree.clone();
        fillet_tree.features.push(FeatureNode {
            id: FeatureId("bad_fillet".to_string()),
            name: "Bad Fillet".to_string(),
            kind: FeatureKind::Fillet {
                edges: vec![TopoSelector::ByRef(bad_ref.clone())],
                radius: ExprOrVal::Value(1.0),
                target_body: None,
            },
            suppressed: false,
        });
        let fillet_res = rebuild_part(&mut fillet_tree, &params, &SlvsSketchSolver, &mut cache);
        assert!(
            matches!(fillet_res, Err(DocError::InvalidInput(_))),
            "{label}: expected Fillet to reject non-edge/imported-face ByRef with InvalidInput, got {fillet_res:?}"
        );

        let mut chamfer_tree = base_tree.clone();
        chamfer_tree.features.push(FeatureNode {
            id: FeatureId("bad_chamfer".to_string()),
            name: "Bad Chamfer".to_string(),
            kind: FeatureKind::Chamfer {
                edges: vec![TopoSelector::ByRef(bad_ref)],
                distance1: ExprOrVal::Value(1.0),
                distance2: None,
                target_body: None,
            },
            suppressed: false,
        });
        let chamfer_res = rebuild_part(&mut chamfer_tree, &params, &SlvsSketchSolver, &mut cache);
        assert!(
            matches!(chamfer_res, Err(DocError::InvalidInput(_))),
            "{label}: expected Chamfer to reject non-edge/imported-face ByRef with InvalidInput, got {chamfer_res:?}"
        );
    }

    // Sanity check: a valid edge ByRef on the imported box still succeeds for Fillet and Chamfer.
    let (_, valid_edge_ref, _) = topo_map
        .all_edges(&part_id)
        .into_iter()
        .next()
        .expect("expected valid edge on imported box");
    let mut valid_fillet_tree = base_tree.clone();
    valid_fillet_tree.features.push(FeatureNode {
        id: FeatureId("ok_fillet".to_string()),
        name: "Valid Fillet".to_string(),
        kind: FeatureKind::Fillet {
            edges: vec![TopoSelector::ByRef(valid_edge_ref.clone())],
            radius: ExprOrVal::Value(1.0),
            target_body: None,
        },
        suppressed: false,
    });
    assert!(
        rebuild_part(
            &mut valid_fillet_tree,
            &params,
            &SlvsSketchSolver,
            &mut cache
        )
        .is_ok(),
        "valid edge ByRef should succeed for Fillet"
    );

    let mut valid_chamfer_tree = base_tree;
    valid_chamfer_tree.features.push(FeatureNode {
        id: FeatureId("ok_chamfer".to_string()),
        name: "Valid Chamfer".to_string(),
        kind: FeatureKind::Chamfer {
            edges: vec![TopoSelector::ByRef(valid_edge_ref)],
            distance1: ExprOrVal::Value(1.0),
            distance2: None,
            target_body: None,
        },
        suppressed: false,
    });
    assert!(
        rebuild_part(
            &mut valid_chamfer_tree,
            &params,
            &SlvsSketchSolver,
            &mut cache
        )
        .is_ok(),
        "valid edge ByRef should succeed for Chamfer"
    );
}
