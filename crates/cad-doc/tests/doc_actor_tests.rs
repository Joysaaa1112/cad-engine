use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use cad_doc::{
    load_project, save_project, CommandOutcome, DocCommand, DocQuery, DocRegistry, DocSummary,
    EvaluatedDocSnapshot, ExportFormat, MeasureQuery, ProjectFile, QueryResult, TxOutcome,
};
use cad_feature::{
    DatumPlaneSpec, ExprOrVal, ExtrudeOp, FeatureEvalStatus, FeatureKind, FeatureNode, ParamDef,
    ParamUnit, PlaneRef, SketchSupport,
};
use cad_kernel_occt::OcctShape;
use cad_sketch::{
    ConstraintId, DimValue, EntityId, SketchConstraint, SketchDoc, SketchEntity, SketchMacro,
};
use cad_types::{
    AxisDirection, CurveKind, DihedralKind, DocError, DocId, FeatureId, RankOrder,
    SemanticSelector, SurfaceKind, TopoKind, TopoName, TopoRef, TopoRole, TopoSelector,
};

fn assert_send_sync<T: Send + Sync>() {}

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("cad_doc_test_{prefix}_{pid}_{seq}"));
        std::fs::create_dir_all(&path).expect("failed to create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn mm_param(expr: &str) -> ParamDef {
    ParamDef {
        expression: expr.to_string(),
        unit: ParamUnit::Millimeter,
    }
}

fn make_rect_sketch(w_param: &str, d_param: &str) -> SketchDoc {
    let mut sk = SketchDoc::default();
    sk.expand_macro(&SketchMacro::RectangleCenter {
        cx: 0.0,
        cy: 0.0,
        width: DimValue::Param(w_param.to_string()),
        height: DimValue::Param(d_param.to_string()),
        construction: false,
    });
    sk
}

fn make_hole_sketch(radius_param: &str) -> SketchDoc {
    SketchDoc {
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
                value: DimValue::Param(radius_param.to_string()),
            },
        ],
    }
}

fn base_sketch_node(id: &str, w_param: &str, d_param: &str) -> FeatureNode {
    FeatureNode {
        id: FeatureId(id.to_string()),
        name: "Base Sketch".to_string(),
        kind: FeatureKind::Sketch {
            support: SketchSupport::Plane(PlaneRef::StandardXY),
            doc: make_rect_sketch(w_param, d_param),
        },
        suppressed: false,
    }
}

fn base_boss_node(id: &str, sketch_id: &str, depth_expr: &str) -> FeatureNode {
    FeatureNode {
        id: FeatureId(id.to_string()),
        name: "Base Boss".to_string(),
        kind: FeatureKind::Extrude {
            sketch_id: FeatureId(sketch_id.to_string()),
            profile_id: None,
            depth: ExprOrVal::Expr(depth_expr.to_string()),
            operation: ExtrudeOp::Boss,
            symmetric: false,
            flip_direction: false,
            target_body: None,
        },
        suppressed: false,
    }
}

fn top_hole_sketch_node(id: &str, radius_param: &str) -> FeatureNode {
    FeatureNode {
        id: FeatureId(id.to_string()),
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
            doc: make_hole_sketch(radius_param),
        },
        suppressed: false,
    }
}

fn hole_cut_node(id: &str, sketch_id: &str, depth_expr: &str) -> FeatureNode {
    FeatureNode {
        id: FeatureId(id.to_string()),
        name: "Through Hole".to_string(),
        kind: FeatureKind::Extrude {
            sketch_id: FeatureId(sketch_id.to_string()),
            profile_id: None,
            depth: ExprOrVal::Expr(depth_expr.to_string()),
            operation: ExtrudeOp::Cut,
            symmetric: false,
            flip_direction: true,
            target_body: None,
        },
        suppressed: false,
    }
}

fn top_fillet_node(id: &str, radius_expr: &str) -> FeatureNode {
    FeatureNode {
        id: FeatureId(id.to_string()),
        name: "Top Fillet".to_string(),
        kind: FeatureKind::Fillet {
            edges: vec![TopoSelector::Semantic(SemanticSelector {
                kind: TopoKind::Edge,
                curve_kind: Some(CurveKind::Line),
                dihedral: Some(DihedralKind::Convex),
                z_range: Some([19.5, 20.5]),
                ..Default::default()
            })],
            radius: ExprOrVal::Expr(radius_expr.to_string()),
            target_body: None,
        },
        suppressed: false,
    }
}

async fn setup_box_doc(
    registry: &DocRegistry,
    doc_id: &DocId,
    name: &str,
    w: &str,
    d: &str,
    h: &str,
) {
    registry
        .create_doc(Some(doc_id.clone()), Some(name.to_string()))
        .await
        .expect("create_doc should succeed");
    populate_box_doc(registry, doc_id, w, d, h).await;
}

async fn populate_box_doc(registry: &DocRegistry, doc_id: &DocId, w: &str, d: &str, h: &str) {
    // Step A: add params + base sketch (separate command so Undo has an intermediate state)
    let mut params = BTreeMap::new();
    params.insert("width".to_string(), mm_param(w));
    params.insert("depth".to_string(), mm_param(d));
    params.insert("height".to_string(), mm_param(h));
    params.insert("hole_r".to_string(), mm_param("6"));
    params.insert("fillet_r".to_string(), mm_param("2"));

    registry
        .execute_tx(
            doc_id,
            vec![
                DocCommand::SetParams { params },
                DocCommand::AddFeature {
                    node: base_sketch_node("f1_base_sketch", "width", "depth"),
                    after: None,
                },
            ],
        )
        .await
        .expect("setup sketch tx should succeed");

    // Step B: extrude base box (pushes pre-extrude state onto undo stack)
    registry
        .execute(
            doc_id,
            DocCommand::AddFeature {
                node: base_boss_node("f2_base_boss", "f1_base_sketch", "height"),
                after: None,
            },
        )
        .await
        .expect("setup boss extrude should succeed");
}

#[tokio::test]
async fn test_atomic_tx_rollback_on_mid_batch_failure() {
    let registry = DocRegistry::new();
    let doc_id = DocId("doc-tx-rollback".to_string());
    setup_box_doc(&registry, &doc_id, "Bracket", "60", "40", "20").await;

    // Select a valid face before the failing tx so we can prove active_selection also rolls back.
    let topo = match registry
        .query(
            &doc_id,
            DocQuery::InspectTopology {
                body: None,
                feature_id: None,
                kind: Some(TopoKind::Face),
            },
        )
        .await
        .expect("inspect topology should succeed")
    {
        QueryResult::Topology { faces, .. } => faces,
        other => panic!("expected Topology result, got {other:?}"),
    };
    assert!(!topo.is_empty());
    let initial_sel = vec![topo[0].topo_ref.clone()];
    registry
        .execute(
            &doc_id,
            DocCommand::SetSelection {
                selection: initial_sel.clone(),
            },
        )
        .await
        .expect("set selection should succeed");

    let pre_snap = registry
        .snapshot(&doc_id)
        .await
        .expect("snapshot should exist");
    assert_eq!(pre_snap.project.part.features.len(), 2);
    assert_eq!(pre_snap.project.params.params["width"].expression, "60");
    let pre_mass = match registry
        .query(
            &doc_id,
            DocQuery::Measure(MeasureQuery::MassProperties { body: None }),
        )
        .await
        .expect("mass properties should succeed")
    {
        QueryResult::Mass(mp) => mp,
        other => panic!("expected Mass, got {other:?}"),
    };
    assert!((pre_mass.volume_mm3 - 48_000.0).abs() < 1e-2);

    // Case A: step 0 mutates width=90, step 1 clears selection + adds hole sketch,
    // step 2 adds an impossible fillet radius (500 mm on 20 mm block) -> OCCT kernel failure.
    let mut bad_radius_params = BTreeMap::new();
    bad_radius_params.insert("width".to_string(), mm_param("90"));
    bad_radius_params.insert("fillet_r".to_string(), mm_param("500"));

    let err = registry
        .execute_tx(
            &doc_id,
            vec![
                DocCommand::SetParams {
                    params: bad_radius_params,
                },
                DocCommand::SetSelection { selection: vec![] },
                DocCommand::AddFeature {
                    node: top_fillet_node("f3_bad_fillet", "fillet_r"),
                    after: None,
                },
            ],
        )
        .await
        .expect_err("mid-batch invalid fillet radius must fail");

    match err {
        DocError::TransactionFailed {
            step_index,
            cause,
            suggestion,
        } => {
            assert_eq!(step_index, 2, "failure occurred at step index 2");
            assert!(
                matches!(*cause, DocError::Kernel(_)),
                "expected Kernel cause, got {cause:?}"
            );
            assert!(
                !suggestion.trim().is_empty(),
                "suggestion should be actionable and non-empty"
            );
        }
        other => panic!("expected TransactionFailed, got {other:?}"),
    }

    // Verify complete atomic rollback of snapshot, params, feature tree, selection, and volume.
    let post_snap_a = registry
        .snapshot(&doc_id)
        .await
        .expect("snapshot should exist");
    assert_eq!(post_snap_a.version, pre_snap.version);
    assert_eq!(post_snap_a.project, pre_snap.project);
    assert_eq!(post_snap_a.active_selection, initial_sel);

    // Case B: step 0 mutates depth=80, step 1 adds hole sketch, step 2 adds Fillet with BrokenReference.
    let mut valid_params = BTreeMap::new();
    valid_params.insert("depth".to_string(), mm_param("80"));
    let broken_ref = TopoRef {
        part_id: pre_snap.project.part.part_id.clone(),
        stable_id: TopoName {
            origin_feature: FeatureId("deleted_feat".to_string()),
            role: TopoRole::DerivedEdge {
                face_a_hash: 0xDEAD,
                face_b_hash: 0xBEEF,
            },
            history_ops: Vec::new(),
            disambiguator: 0,
        },
        fallback_hint: None,
        selector_origin: None,
    };

    let err_b = registry
        .execute_tx(
            &doc_id,
            vec![
                DocCommand::SetParams {
                    params: valid_params,
                },
                DocCommand::AddFeature {
                    node: top_hole_sketch_node("f3_hole_sketch", "hole_r"),
                    after: None,
                },
                DocCommand::AddFeature {
                    node: FeatureNode {
                        id: FeatureId("f4_broken_fillet".to_string()),
                        name: "Broken Fillet".to_string(),
                        kind: FeatureKind::Fillet {
                            edges: vec![TopoSelector::ByRef(broken_ref)],
                            radius: ExprOrVal::Value(2.0),
                            target_body: None,
                        },
                        suppressed: false,
                    },
                    after: None,
                },
            ],
        )
        .await
        .expect_err("mid-batch broken reference must fail");

    match err_b {
        DocError::TransactionFailed {
            step_index,
            cause,
            suggestion,
        } => {
            assert_eq!(step_index, 2);
            assert!(
                matches!(*cause, DocError::BrokenReference(_)),
                "expected BrokenReference cause, got {cause:?}"
            );
            assert!(
                suggestion.contains("candidate") || suggestion.contains("broken"),
                "unexpected suggestion: {suggestion}"
            );
        }
        other => panic!("expected TransactionFailed, got {other:?}"),
    }

    let post_snap_b = registry
        .snapshot(&doc_id)
        .await
        .expect("snapshot should exist");
    assert_eq!(post_snap_b.version, pre_snap.version);
    assert_eq!(post_snap_b.project, pre_snap.project);
    assert_eq!(post_snap_b.active_selection, initial_sel);

    // Verify Undo stack remained identical to pre-tx state (undo removes f2_base_boss, then redo restores 48000).
    let undo_out = registry
        .execute(&doc_id, DocCommand::Undo)
        .await
        .expect("pre-tx undo entry should still be intact");
    assert!(undo_out.primary_body.is_none());
    assert_eq!(undo_out.feature_statuses.len(), 1);

    let redo_out = registry
        .execute(&doc_id, DocCommand::Redo)
        .await
        .expect("redo should restore the box");
    assert!(redo_out.primary_body.is_some());
}

#[tokio::test]
async fn test_concurrent_multi_doc_isolation() {
    assert_send_sync::<DocRegistry>();
    assert_send_sync::<EvaluatedDocSnapshot>();
    assert_send_sync::<CommandOutcome>();
    assert_send_sync::<TxOutcome>();
    assert_send_sync::<DocSummary>();

    let registry = DocRegistry::new();
    let doc_c = DocId("doc-c".to_string());
    let doc_a = DocId("doc-a".to_string());
    let doc_b = DocId("doc-b".to_string());

    registry
        .create_doc(Some(doc_c.clone()), Some("Part C".to_string()))
        .await
        .unwrap();
    registry
        .create_doc(Some(doc_a.clone()), Some("Part A".to_string()))
        .await
        .unwrap();
    registry
        .create_doc(Some(doc_b.clone()), Some("Part B".to_string()))
        .await
        .unwrap();

    // Duplicate DocId rejection
    match registry
        .create_doc(Some(doc_a.clone()), None)
        .await
        .expect_err("duplicate DocId must fail")
    {
        DocError::DocAlreadyExists(id) => assert_eq!(id, "doc-a"),
        other => panic!("expected DocAlreadyExists, got {other:?}"),
    }

    let listed = registry.list_docs();
    let ids: Vec<&str> = listed.iter().map(|d| d.doc_id.0.as_str()).collect();
    assert_eq!(ids, vec!["doc-a", "doc-b", "doc-c"]);

    // Run independent builds concurrently across all 3 documents, plus concurrent queries and
    // two serialized mutations queued against doc_a.
    let reg_a1 = registry.clone();
    let reg_a2 = registry.clone();
    let reg_b = registry.clone();
    let reg_c = registry.clone();
    let reg_q = registry.clone();

    let build_doc = |reg: DocRegistry,
                     id: DocId,
                     w: &'static str,
                     d: &'static str,
                     h: &'static str| async move {
        let mut params = BTreeMap::new();
        params.insert("width".to_string(), mm_param(w));
        params.insert("depth".to_string(), mm_param(d));
        params.insert("height".to_string(), mm_param(h));
        reg.execute_tx(
            &id,
            vec![
                DocCommand::SetParams { params },
                DocCommand::AddFeature {
                    node: base_sketch_node("sk1", "width", "depth"),
                    after: None,
                },
                DocCommand::AddFeature {
                    node: base_boss_node("ex1", "sk1", "height"),
                    after: None,
                },
            ],
        )
        .await
    };

    let doc_a_2 = doc_a.clone();
    let doc_a_q = doc_a.clone();
    let (res_a1, res_b, res_c, res_a2, snap_q) = tokio::join!(
        build_doc(reg_a1, doc_a.clone(), "10", "10", "10"),
        build_doc(reg_b, doc_b.clone(), "20", "20", "20"),
        build_doc(reg_c, doc_c.clone(), "30", "40", "50"),
        async move {
            let mut p = BTreeMap::new();
            p.insert("hole_r".to_string(), mm_param("2"));
            reg_a2
                .execute(&doc_a_2, DocCommand::SetParams { params: p })
                .await
        },
        async move { reg_q.query(&doc_a_q, DocQuery::InspectTree).await }
    );

    res_a1.expect("doc-a build should succeed");
    res_b.expect("doc-b build should succeed");
    res_c.expect("doc-c build should succeed");
    res_a2.expect("serialized doc-a param write should succeed");
    snap_q.expect("lock-free query during concurrent writes should succeed");

    let mass_a = match registry
        .query(
            &doc_a,
            DocQuery::Measure(MeasureQuery::MassProperties { body: None }),
        )
        .await
        .unwrap()
    {
        QueryResult::Mass(m) => m.volume_mm3,
        other => panic!("unexpected {other:?}"),
    };
    let mass_b = match registry
        .query(
            &doc_b,
            DocQuery::Measure(MeasureQuery::MassProperties { body: None }),
        )
        .await
        .unwrap()
    {
        QueryResult::Mass(m) => m.volume_mm3,
        other => panic!("unexpected {other:?}"),
    };
    let mass_c = match registry
        .query(
            &doc_c,
            DocQuery::Measure(MeasureQuery::MassProperties { body: None }),
        )
        .await
        .unwrap()
    {
        QueryResult::Mass(m) => m.volume_mm3,
        other => panic!("unexpected {other:?}"),
    };

    assert!((mass_a - 1_000.0).abs() < 1e-2);
    assert!((mass_b - 8_000.0).abs() < 1e-2);
    assert!((mass_c - 60_000.0).abs() < 1e-2);

    // Close doc-b and verify isolation
    registry.close_doc(&doc_b).await.expect("close doc-b");
    let remaining_owned: Vec<String> = registry
        .list_docs()
        .into_iter()
        .map(|d| d.doc_id.0)
        .collect();
    assert_eq!(remaining_owned, vec!["doc-a", "doc-c"]);
    assert!(matches!(
        registry.snapshot(&doc_b).await,
        Err(DocError::DocNotFound(_))
    ));
}

#[tokio::test]
async fn test_undo_redo_and_scadproj_roundtrip() {
    let tmp = TempDirGuard::new("scadproj");
    let registry = DocRegistry::new();
    let doc_id = DocId("doc-history".to_string());

    registry
        .create_doc(Some(doc_id.clone()), Some("MountingPlate".to_string()))
        .await
        .unwrap();

    // Nothing to undo/redo initially
    assert!(matches!(
        registry.execute(&doc_id, DocCommand::Undo).await,
        Err(DocError::NothingToUndo)
    ));
    assert!(matches!(
        registry.execute(&doc_id, DocCommand::Redo).await,
        Err(DocError::NothingToRedo)
    ));

    populate_box_doc(&registry, &doc_id, "60", "40", "20").await;

    // Duplicate FeatureId must be rejected
    assert!(matches!(
        registry
            .execute(
                &doc_id,
                DocCommand::AddFeature {
                    node: base_boss_node("f2_base_boss", "f1_base_sketch", "height"),
                    after: None,
                },
            )
            .await,
        Err(DocError::InvalidInput(_))
    ));

    // Add hole + fillet
    registry
        .execute_tx(
            &doc_id,
            vec![
                DocCommand::AddFeature {
                    node: top_hole_sketch_node("f3_hole_sketch", "hole_r"),
                    after: None,
                },
                DocCommand::AddFeature {
                    node: hole_cut_node("f4_hole_cut", "f3_hole_sketch", "height"),
                    after: None,
                },
                DocCommand::AddFeature {
                    node: top_fillet_node("f5_top_fillet", "fillet_r"),
                    after: None,
                },
            ],
        )
        .await
        .expect("hole + fillet tx should succeed");

    // Measure distance between top planar face (+Z) and bottom planar face (-Z)
    let faces = match registry
        .query(
            &doc_id,
            DocQuery::InspectTopology {
                body: None,
                feature_id: None,
                kind: Some(TopoKind::Face),
            },
        )
        .await
        .unwrap()
    {
        QueryResult::Topology { faces, .. } => faces,
        other => panic!("expected Topology, got {other:?}"),
    };
    let top_face = faces
        .iter()
        .find(|f| f.signature.normal_or_axis == Some([0.0, 0.0, 1.0]))
        .expect("top face should exist")
        .topo_ref
        .clone();
    let bot_face = faces
        .iter()
        .find(|f| f.signature.normal_or_axis == Some([0.0, 0.0, -1.0]))
        .expect("bottom face should exist")
        .topo_ref
        .clone();

    let dist = match registry
        .query(
            &doc_id,
            DocQuery::Measure(MeasureQuery::Distance {
                body: None,
                kind_a: TopoKind::Face,
                ref_a: top_face,
                kind_b: TopoKind::Face,
                ref_b: bot_face,
            }),
        )
        .await
        .unwrap()
    {
        QueryResult::Distance(d) => d,
        other => panic!("expected Distance, got {other:?}"),
    };
    assert!(
        (dist.distance_mm - 20.0).abs() < 1e-4,
        "expected 20 mm height distance, got {}",
        dist.distance_mm
    );

    // Resize width=80 -> Undo -> Redo -> Suppress -> Undo
    let mut resize = BTreeMap::new();
    resize.insert("width".to_string(), mm_param("80"));
    registry
        .execute(&doc_id, DocCommand::SetParams { params: resize })
        .await
        .unwrap();

    let vol_80 = match registry
        .query(
            &doc_id,
            DocQuery::Measure(MeasureQuery::MassProperties { body: None }),
        )
        .await
        .unwrap()
    {
        QueryResult::Mass(m) => m.volume_mm3,
        _ => unreachable!(),
    };

    registry.execute(&doc_id, DocCommand::Undo).await.unwrap();
    let snap_after_undo = registry.snapshot(&doc_id).await.unwrap();
    assert_eq!(
        snap_after_undo.project.params.params["width"].expression,
        "60"
    );

    registry.execute(&doc_id, DocCommand::Redo).await.unwrap();
    let snap_after_redo = registry.snapshot(&doc_id).await.unwrap();
    assert_eq!(
        snap_after_redo.project.params.params["width"].expression,
        "80"
    );

    // Suppress fillet clears redo stack and increases volume
    registry
        .execute(
            &doc_id,
            DocCommand::SuppressFeature {
                id: FeatureId("f5_top_fillet".to_string()),
                suppressed: true,
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        registry.execute(&doc_id, DocCommand::Redo).await,
        Err(DocError::NothingToRedo)
    ));
    let vol_suppressed = match registry
        .query(
            &doc_id,
            DocQuery::Measure(MeasureQuery::MassProperties { body: None }),
        )
        .await
        .unwrap()
    {
        QueryResult::Mass(m) => m.volume_mm3,
        _ => unreachable!(),
    };
    assert!(vol_suppressed > vol_80);

    // Unsuppress before saving
    registry
        .execute(
            &doc_id,
            DocCommand::SuppressFeature {
                id: FeatureId("f5_top_fillet".to_string()),
                suppressed: false,
            },
        )
        .await
        .unwrap();

    // Save as .scadproj directory twice (testing atomic overwrite on Windows!) and also .json
    let scadproj_dir = tmp.path().join("plate.scadproj");
    let written_1 = registry
        .save_doc(&doc_id, &scadproj_dir)
        .await
        .expect("first save_doc should succeed");
    assert_eq!(written_1, scadproj_dir.join("project.json"));
    assert!(written_1.is_file());

    let written_2 = registry
        .save_doc(&doc_id, &scadproj_dir)
        .await
        .expect("overwrite save_doc should succeed");
    assert_eq!(written_2, written_1);

    let json_path = tmp.path().join("direct_project.json");
    let proj = load_project(&scadproj_dir).expect("load_project from dir");
    let saved_json = save_project(&json_path, &proj).expect("save_project to .json");
    assert_eq!(saved_json, json_path);
    let proj_from_json = load_project(&json_path).expect("load_project from .json");
    assert_eq!(proj, proj_from_json);
    assert_eq!(proj.version, "1.0");
    assert_eq!(proj.length_unit, "mm");
    assert_eq!(proj.angle_unit, "deg");

    // Reopen into a fresh DocId and verify identical geometry & tree
    let reopened_id = DocId("reopened-plate".to_string());
    registry
        .open_doc(&scadproj_dir, Some(reopened_id.clone()))
        .await
        .expect("open_doc should rebuild cleanly");

    let tree_summary = match registry
        .query(&reopened_id, DocQuery::InspectTree)
        .await
        .unwrap()
    {
        QueryResult::Tree {
            doc_id: tid,
            doc_name,
            features,
            bodies,
            ..
        } => {
            assert_eq!(tid, reopened_id);
            assert_eq!(doc_name, "MountingPlate");
            assert_eq!(bodies.len(), 1);
            features
        }
        other => panic!("expected Tree, got {other:?}"),
    };
    assert_eq!(tree_summary.len(), 5);
    assert!(tree_summary
        .iter()
        .all(|f| f.status == FeatureEvalStatus::Ok));

    let reopened_vol = match registry
        .query(
            &reopened_id,
            DocQuery::Measure(MeasureQuery::MassProperties { body: None }),
        )
        .await
        .unwrap()
    {
        QueryResult::Mass(m) => m.volume_mm3,
        _ => unreachable!(),
    };
    assert!((reopened_vol - vol_80).abs() < 1e-2);
}

#[tokio::test]
async fn test_export_step_stl_and_glb() {
    let tmp = TempDirGuard::new("exports");
    let registry = DocRegistry::new();
    let doc_id = DocId("doc-export".to_string());

    // Empty doc export must fail cleanly
    registry
        .create_doc(Some(doc_id.clone()), Some("ExportPart".to_string()))
        .await
        .unwrap();
    assert!(matches!(
        registry
            .export_doc(
                &doc_id,
                &tmp.path().join("empty.stl"),
                ExportFormat::StlBinary
            )
            .await,
        Err(DocError::InvalidInput(_))
    ));

    let mut params = BTreeMap::new();
    params.insert("width".to_string(), mm_param("40"));
    params.insert("depth".to_string(), mm_param("30"));
    params.insert("height".to_string(), mm_param("15"));
    params.insert("fillet_r".to_string(), mm_param("2"));
    registry
        .execute_tx(
            &doc_id,
            vec![
                DocCommand::SetParams { params },
                DocCommand::AddFeature {
                    node: base_sketch_node("sk1", "width", "depth"),
                    after: None,
                },
                DocCommand::AddFeature {
                    node: base_boss_node("ex1", "sk1", "height"),
                    after: None,
                },
                DocCommand::AddFeature {
                    node: FeatureNode {
                        id: FeatureId("fil1".to_string()),
                        name: "Top Fillet".to_string(),
                        kind: FeatureKind::Fillet {
                            edges: vec![TopoSelector::Semantic(SemanticSelector {
                                kind: TopoKind::Edge,
                                curve_kind: Some(CurveKind::Line),
                                dihedral: Some(DihedralKind::Convex),
                                z_range: Some([14.5, 15.5]),
                                ..Default::default()
                            })],
                            radius: ExprOrVal::Expr("fillet_r".to_string()),
                            target_body: None,
                        },
                        suppressed: false,
                    },
                    after: None,
                },
            ],
        )
        .await
        .expect("export model build should succeed");

    let mesh = match registry
        .query(&doc_id, DocQuery::GetMesh { body: None })
        .await
        .unwrap()
    {
        QueryResult::Mesh { mesh, .. } => mesh,
        other => panic!("expected Mesh, got {other:?}"),
    };
    let tri_count = mesh.indices.len() / 3;
    assert!(tri_count > 12);

    let out_dir = tmp.path().join("nested").join("artifacts");

    // 1. STEP export & re-import round-trip
    let step_path = out_dir.join("part.step");
    let step_bytes = registry
        .export_doc(&doc_id, &step_path, ExportFormat::Step)
        .await
        .expect("STEP export should succeed");
    assert!(step_bytes > 100);
    let step_text = std::fs::read_to_string(&step_path).expect("STEP should be UTF-8");
    assert!(step_text.starts_with("ISO-10303-21;"));
    let reimported = OcctShape::import_step(&step_path).expect("STEP re-import should succeed");
    let expected_vol = match registry
        .query(
            &doc_id,
            DocQuery::Measure(MeasureQuery::MassProperties { body: None }),
        )
        .await
        .unwrap()
    {
        QueryResult::Mass(m) => m.volume_mm3,
        _ => unreachable!(),
    };
    assert!((reimported.volume().unwrap() - expected_vol).abs() < 1e-1);

    // 2. Binary STL export
    let stl_bin_path = out_dir.join("part_bin.stl");
    let stl_bin_bytes = registry
        .export_doc(&doc_id, &stl_bin_path, ExportFormat::StlBinary)
        .await
        .expect("STL binary export should succeed");
    let expected_stl_bytes = 84 + 50 * (tri_count as u64);
    assert_eq!(stl_bin_bytes, expected_stl_bytes);
    let stl_raw = std::fs::read(&stl_bin_path).unwrap();
    assert_eq!(stl_raw.len() as u64, expected_stl_bytes);
    assert!(stl_raw[..80].starts_with(b"cad-engine binary STL"));
    let header_tri_count = u32::from_le_bytes(stl_raw[80..84].try_into().unwrap());
    assert_eq!(header_tri_count as usize, tri_count);

    // 3. ASCII STL export
    let stl_ascii_path = out_dir.join("part_ascii.stl");
    let stl_ascii_bytes = registry
        .export_doc(&doc_id, &stl_ascii_path, ExportFormat::StlAscii)
        .await
        .expect("STL ASCII export should succeed");
    let stl_ascii = std::fs::read_to_string(&stl_ascii_path).unwrap();
    assert_eq!(stl_ascii.len() as u64, stl_ascii_bytes);
    assert!(stl_ascii.starts_with("solid cad_engine\n"));
    assert!(stl_ascii.ends_with("endsolid cad_engine\n"));
    assert_eq!(stl_ascii.matches("facet normal ").count(), tri_count);
    assert_eq!(stl_ascii.matches("endfacet\n").count(), tri_count);

    // 4. GLB (glTF 2.0 binary) export
    let glb_path = out_dir.join("part.glb");
    let glb_bytes = registry
        .export_doc(&doc_id, &glb_path, ExportFormat::Glb)
        .await
        .expect("GLB export should succeed");
    let glb_raw = std::fs::read(&glb_path).unwrap();
    assert_eq!(glb_raw.len() as u64, glb_bytes);
    assert!(glb_raw.len() >= 28);
    assert_eq!(
        u32::from_le_bytes(glb_raw[0..4].try_into().unwrap()),
        0x4654_6C67
    );
    assert_eq!(u32::from_le_bytes(glb_raw[4..8].try_into().unwrap()), 2);
    assert_eq!(
        u32::from_le_bytes(glb_raw[8..12].try_into().unwrap()) as usize,
        glb_raw.len()
    );

    let json_len = u32::from_le_bytes(glb_raw[12..16].try_into().unwrap()) as usize;
    let json_type = u32::from_le_bytes(glb_raw[16..20].try_into().unwrap());
    assert_eq!(json_type, 0x4E4F_534A); // "JSON"
    assert_eq!(json_len % 4, 0);
    let json_slice = &glb_raw[20..20 + json_len];
    let gltf: serde_json::Value =
        serde_json::from_slice(json_slice).expect("GLB JSON chunk must parse");
    assert_eq!(gltf["asset"]["version"], "2.0");
    assert_eq!(gltf["scene"], 0);
    assert_eq!(
        gltf["meshes"][0]["primitives"][0]["attributes"]["POSITION"],
        0
    );
    assert_eq!(
        gltf["meshes"][0]["primitives"][0]["attributes"]["NORMAL"],
        1
    );
    assert_eq!(gltf["meshes"][0]["primitives"][0]["indices"], 2);
    assert_eq!(
        gltf["accessors"][0]["count"].as_u64().unwrap() as usize,
        mesh.positions.len() / 3
    );
    assert!(gltf["accessors"][0]["min"].is_array());
    assert!(gltf["accessors"][0]["max"].is_array());
    assert_eq!(
        gltf["accessors"][2]["count"].as_u64().unwrap() as usize,
        mesh.indices.len()
    );

    let bin_hdr_offset = 20 + json_len;
    let bin_len = u32::from_le_bytes(
        glb_raw[bin_hdr_offset..bin_hdr_offset + 4]
            .try_into()
            .unwrap(),
    ) as usize;
    let bin_type = u32::from_le_bytes(
        glb_raw[bin_hdr_offset + 4..bin_hdr_offset + 8]
            .try_into()
            .unwrap(),
    );
    assert_eq!(bin_type, 0x004E_4942); // "BIN\0"
    assert_eq!(bin_len % 4, 0);
    assert_eq!(bin_hdr_offset + 8 + bin_len, glb_raw.len());
    assert_eq!(
        gltf["buffers"][0]["byteLength"].as_u64().unwrap() as usize,
        bin_len
    );
}

#[tokio::test]
async fn test_tree_mutations_selection_rollback_and_schema() {
    // Verify DTO JSON schemas generate cleanly without panic
    let _ = schemars::schema_for!(ProjectFile);
    let _ = schemars::schema_for!(DocCommand);
    let _ = schemars::schema_for!(DocQuery);
    let _ = schemars::schema_for!(QueryResult);
    let _ = schemars::schema_for!(TxOutcome);
    let _ = schemars::schema_for!(ExportFormat);

    let registry = DocRegistry::new();
    let doc_id = DocId("doc-tree-ops".to_string());
    setup_box_doc(&registry, &doc_id, "TreeOps", "50", "40", "20").await;

    // AddFeature with `after: Some(...)` inserting datum plane after f1_base_sketch
    let datum = FeatureNode {
        id: FeatureId("f1b_datum".to_string()),
        name: "Offset Datum".to_string(),
        kind: FeatureKind::DatumPlane(DatumPlaneSpec::Offset {
            base: PlaneRef::StandardXY,
            distance: ExprOrVal::Value(10.0),
        }),
        suppressed: false,
    };
    registry
        .execute(
            &doc_id,
            DocCommand::AddFeature {
                node: datum,
                after: Some(FeatureId("f1_base_sketch".to_string())),
            },
        )
        .await
        .expect("AddFeature after f1_base_sketch should succeed");

    let tree_ids = |q: QueryResult| -> Vec<String> {
        match q {
            QueryResult::Tree { features, .. } => features.into_iter().map(|f| f.id.0).collect(),
            other => panic!("expected Tree, got {other:?}"),
        }
    };

    let ids = tree_ids(
        registry
            .query(&doc_id, DocQuery::InspectTree)
            .await
            .unwrap(),
    );
    assert_eq!(ids, vec!["f1_base_sketch", "f1b_datum", "f2_base_boss"]);

    // EditFeature: update f2_base_boss name & height expression
    registry
        .execute(
            &doc_id,
            DocCommand::EditFeature {
                id: FeatureId("f2_base_boss".to_string()),
                name: Some("Edited Boss".to_string()),
                kind: base_boss_node("f2_base_boss", "f1_base_sketch", "height * 2").kind,
            },
        )
        .await
        .expect("EditFeature should succeed");

    let vol_doubled = match registry
        .query(
            &doc_id,
            DocQuery::Measure(MeasureQuery::MassProperties { body: None }),
        )
        .await
        .unwrap()
    {
        QueryResult::Mass(m) => m.volume_mm3,
        _ => unreachable!(),
    };
    assert!((vol_doubled - 50.0 * 40.0 * 40.0).abs() < 1e-2);

    // ReorderFeature: moving f2_base_boss before f1_base_sketch must fail cleanly & leave tree intact
    assert!(matches!(
        registry
            .execute(
                &doc_id,
                DocCommand::ReorderFeature {
                    id: FeatureId("f2_base_boss".to_string()),
                    new_index: 0,
                },
            )
            .await,
        Err(DocError::FeatureNotFound(_))
    ));
    let ids_after_bad_reorder = tree_ids(
        registry
            .query(&doc_id, DocQuery::InspectTree)
            .await
            .unwrap(),
    );
    assert_eq!(
        ids_after_bad_reorder,
        vec!["f1_base_sketch", "f1b_datum", "f2_base_boss"]
    );

    // Valid ReorderFeature: move f1b_datum to index 0
    registry
        .execute(
            &doc_id,
            DocCommand::ReorderFeature {
                id: FeatureId("f1b_datum".to_string()),
                new_index: 0,
            },
        )
        .await
        .expect("moving independent datum to index 0 should succeed");
    assert_eq!(
        tree_ids(
            registry
                .query(&doc_id, DocQuery::InspectTree)
                .await
                .unwrap()
        ),
        vec!["f1b_datum", "f1_base_sketch", "f2_base_boss"]
    );

    // SetRollback to f1_base_sketch -> f2_base_boss becomes RolledBack and no primary body exists
    let rb_out = registry
        .execute(
            &doc_id,
            DocCommand::SetRollback {
                cursor: Some(FeatureId("f1_base_sketch".to_string())),
            },
        )
        .await
        .unwrap();
    assert!(rb_out.primary_body.is_none());
    assert_eq!(
        rb_out.feature_statuses[2],
        (
            FeatureId("f2_base_boss".to_string()),
            FeatureEvalStatus::RolledBack
        )
    );

    // Clear rollback
    registry
        .execute(&doc_id, DocCommand::SetRollback { cursor: None })
        .await
        .unwrap();

    // InspectTopology filtered by feature_id
    let boss_faces = match registry
        .query(
            &doc_id,
            DocQuery::InspectTopology {
                body: None,
                feature_id: Some(FeatureId("f2_base_boss".to_string())),
                kind: Some(TopoKind::Face),
            },
        )
        .await
        .unwrap()
    {
        QueryResult::Topology { faces, edges, .. } => {
            assert!(edges.is_empty());
            faces
        }
        other => panic!("expected Topology, got {other:?}"),
    };
    assert_eq!(boss_faces.len(), 6);

    // SetSelection & GetSelection
    let sel_ref = boss_faces[0].topo_ref.clone();
    registry
        .execute(
            &doc_id,
            DocCommand::SetSelection {
                selection: vec![sel_ref.clone()],
            },
        )
        .await
        .unwrap();
    let got_sel = match registry
        .query(&doc_id, DocQuery::GetSelection)
        .await
        .unwrap()
    {
        QueryResult::Selection(s) => s,
        other => panic!("expected Selection, got {other:?}"),
    };
    assert_eq!(got_sel, vec![sel_ref]);

    // DeleteParams: nonexistent param fails, unused param succeeds, referenced param fails
    assert!(matches!(
        registry
            .execute(
                &doc_id,
                DocCommand::DeleteParams {
                    names: vec!["no_such_param".to_string()],
                },
            )
            .await,
        Err(DocError::ParamNotFound(_))
    ));
    registry
        .execute(
            &doc_id,
            DocCommand::DeleteParams {
                names: vec!["hole_r".to_string()],
            },
        )
        .await
        .expect("deleting unused param should succeed");
    assert!(registry
        .execute(
            &doc_id,
            DocCommand::DeleteParams {
                names: vec!["width".to_string()],
            },
        )
        .await
        .is_err());

    // DeleteFeature: delete f1b_datum cleanly
    registry
        .execute(
            &doc_id,
            DocCommand::DeleteFeature {
                id: FeatureId("f1b_datum".to_string()),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        tree_ids(
            registry
                .query(&doc_id, DocQuery::InspectTree)
                .await
                .unwrap()
        ),
        vec!["f1_base_sketch", "f2_base_boss"]
    );

    // Mixing Undo with model commands in one transaction must fail atomically
    assert!(matches!(
        registry
            .execute_tx(
                &doc_id,
                vec![
                    DocCommand::Undo,
                    DocCommand::SuppressFeature {
                        id: FeatureId("f2_base_boss".to_string()),
                        suppressed: true,
                    },
                ],
            )
            .await,
        Err(DocError::TransactionFailed { step_index: 1, .. })
    ));

    // Empty transaction is a safe no-op
    let noop_tx = registry.execute_tx(&doc_id, vec![]).await.unwrap();
    assert_eq!(noop_tx.steps_applied, 0);

    // Closing nonexistent document returns DocNotFound; opening nonexistent path returns IoError
    assert!(matches!(
        registry.close_doc(&DocId("missing-doc".to_string())).await,
        Err(DocError::DocNotFound(_))
    ));
    let missing_dir = TempDirGuard::new("missing_open");
    assert!(matches!(
        registry
            .open_doc(&missing_dir.path().join("does_not_exist.scadproj"), None)
            .await,
        Err(DocError::IoError(_))
    ));
}
