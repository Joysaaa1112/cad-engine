use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use cad_doc::{
    load_project, save_project, CommandOutcome, DocCommand, DocEvent, DocQuery, DocRegistry,
    DocSummary, EvaluatedDocSnapshot, ExportFormat, MeasureQuery, ProjectFile, QueryResult,
    TxOutcome,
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
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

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
    let mut rollback_rx = registry.subscribe_events();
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
    assert!(
        matches!(rollback_rx.try_recv(), Err(TryRecvError::Empty)),
        "failed execute_tx rollbacks must emit zero DocEvents"
    );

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

#[tokio::test]
async fn test_upsert_sketch_create_incremental_replace_and_errors() {
    let registry = DocRegistry::new();
    let doc_id = DocId("doc-upsert-sketch".to_string());
    registry
        .create_doc(Some(doc_id.clone()), Some("UpsertSketchDoc".to_string()))
        .await
        .unwrap();

    let mut params = BTreeMap::new();
    params.insert("w".to_string(), mm_param("40"));
    params.insert("h".to_string(), mm_param("20"));
    params.insert("r".to_string(), mm_param("8"));
    registry
        .execute(&doc_id, DocCommand::SetParams { params })
        .await
        .unwrap();

    // 1. Create with macros (feature_id = Some("sk1"), default name & StandardXY support)
    let create_out = registry
        .execute(
            &doc_id,
            DocCommand::UpsertSketch {
                feature_id: Some(FeatureId("sk1".to_string())),
                name: None,
                support: None,
                entities: Vec::new(),
                constraints: Vec::new(),
                macros: vec![SketchMacro::RectangleCenter {
                    cx: 0.0,
                    cy: 0.0,
                    width: DimValue::Param("w".to_string()),
                    height: DimValue::Param("h".to_string()),
                    construction: false,
                }],
                replace: false,
            },
        )
        .await
        .expect("UpsertSketch create with macros should succeed");
    assert_eq!(
        create_out.solved_sketches[&FeatureId("sk1".to_string())]
            .profiles
            .len(),
        1
    );
    assert_eq!(
        create_out.solved_sketches[&FeatureId("sk1".to_string())]
            .report
            .dof,
        0
    );

    let snap1 = registry.snapshot(&doc_id).await.unwrap();
    let sk1_node = &snap1.project.part.features[0];
    assert_eq!(sk1_node.name, "Sketch");
    let initial_entity_count = match &sk1_node.kind {
        FeatureKind::Sketch { doc, .. } => doc.entities.len(),
        other => panic!("expected Sketch feature, got {other:?}"),
    };
    assert!(initial_entity_count >= 9);

    // 2. Create with auto-generated feature_id (None)
    let auto_out = registry
        .execute(
            &doc_id,
            DocCommand::UpsertSketch {
                feature_id: None,
                name: Some("Auto Sketch".to_string()),
                support: None,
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
                        radius: 4.0,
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
                        value: DimValue::Literal(4.0),
                    },
                ],
                macros: Vec::new(),
                replace: false,
            },
        )
        .await
        .expect("UpsertSketch with feature_id=None should generate a fresh feature id");
    let snap_auto = registry.snapshot(&doc_id).await.unwrap();
    assert_eq!(snap_auto.project.part.features.len(), 2);
    let auto_fid = snap_auto.project.part.features[1].id.clone();
    assert!(auto_fid.0.starts_with("sketch_"));
    assert_eq!(auto_out.solved_sketches[&auto_fid].profiles.len(), 1);
    registry
        .execute(&doc_id, DocCommand::DeleteFeature { id: auto_fid })
        .await
        .unwrap();

    // 3. Incremental update without `replace` adds construction point and preserves rectangle
    let inc_out = registry
        .execute(
            &doc_id,
            DocCommand::UpsertSketch {
                feature_id: Some(FeatureId("sk1".to_string())),
                name: Some("Updated Rect".to_string()),
                support: None,
                entities: vec![SketchEntity::Point {
                    id: EntityId(100),
                    x: 5.0,
                    y: 5.0,
                    construction: true,
                }],
                constraints: vec![SketchConstraint::FixPoint {
                    id: ConstraintId(100),
                    point: EntityId(100),
                }],
                macros: Vec::new(),
                replace: false,
            },
        )
        .await
        .expect("incremental UpsertSketch should succeed");
    assert_eq!(
        inc_out.solved_sketches[&FeatureId("sk1".to_string())]
            .profiles
            .len(),
        1
    );
    let snap2 = registry.snapshot(&doc_id).await.unwrap();
    assert_eq!(snap2.project.part.features[0].name, "Updated Rect");
    match &snap2.project.part.features[0].kind {
        FeatureKind::Sketch { support, doc } => {
            assert_eq!(*support, SketchSupport::Plane(PlaneRef::StandardXY));
            assert_eq!(doc.entities.len(), initial_entity_count + 1);
        }
        other => panic!("expected Sketch feature, got {other:?}"),
    }

    // 4. Incremental upsert-by-ID updates EntityId(100) in place without duplicating
    registry
        .execute(
            &doc_id,
            DocCommand::UpsertSketch {
                feature_id: Some(FeatureId("sk1".to_string())),
                name: None,
                support: None,
                entities: vec![SketchEntity::Point {
                    id: EntityId(100),
                    x: 7.5,
                    y: 2.5,
                    construction: true,
                }],
                constraints: Vec::new(),
                macros: Vec::new(),
                replace: false,
            },
        )
        .await
        .expect("incremental entity upsert-by-ID should succeed");
    let snap3 = registry.snapshot(&doc_id).await.unwrap();
    assert_eq!(snap3.project.part.features[0].name, "Updated Rect");
    match &snap3.project.part.features[0].kind {
        FeatureKind::Sketch { doc, .. } => {
            assert_eq!(doc.entities.len(), initial_entity_count + 1);
            let p100 = doc
                .entities
                .iter()
                .find(|e| e.id() == EntityId(100))
                .expect("EntityId(100) should exist");
            assert_eq!(
                *p100,
                SketchEntity::Point {
                    id: EntityId(100),
                    x: 7.5,
                    y: 2.5,
                    construction: true,
                }
            );
        }
        other => panic!("expected Sketch feature, got {other:?}"),
    }

    // 5. Full `replace: true` wipes previous entities/constraints and replaces with a circle
    let replace_out = registry
        .execute(
            &doc_id,
            DocCommand::UpsertSketch {
                feature_id: Some(FeatureId("sk1".to_string())),
                name: None,
                support: None,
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
                        radius: 8.0,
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
                        value: DimValue::Param("r".to_string()),
                    },
                ],
                macros: Vec::new(),
                replace: true,
            },
        )
        .await
        .expect("UpsertSketch with replace=true should succeed");
    assert_eq!(
        replace_out.solved_sketches[&FeatureId("sk1".to_string())]
            .profiles
            .len(),
        1
    );
    let snap4 = registry.snapshot(&doc_id).await.unwrap();
    match &snap4.project.part.features[0].kind {
        FeatureKind::Sketch { doc, .. } => {
            assert_eq!(doc.entities.len(), 2);
            assert_eq!(doc.constraints.len(), 2);
        }
        other => panic!("expected Sketch feature, got {other:?}"),
    }

    // 6. Error on non-sketch target feature_id
    registry
        .execute(
            &doc_id,
            DocCommand::AddFeature {
                node: base_boss_node("ex1", "sk1", "h"),
                after: None,
            },
        )
        .await
        .unwrap();

    let non_sketch_err = registry
        .execute(
            &doc_id,
            DocCommand::UpsertSketch {
                feature_id: Some(FeatureId("ex1".to_string())),
                name: Some("Should Fail".to_string()),
                support: None,
                entities: Vec::new(),
                constraints: Vec::new(),
                macros: Vec::new(),
                replace: true,
            },
        )
        .await
        .expect_err("UpsertSketch on non-Sketch feature_id must fail");
    assert!(
        matches!(non_sketch_err, DocError::InvalidInput(ref msg) if msg.contains("not a Sketch")),
        "expected InvalidInput mentioning 'not a Sketch', got {non_sketch_err:?}"
    );
    let snap5 = registry.snapshot(&doc_id).await.unwrap();
    assert_eq!(snap5.project.part.features[1].name, "Base Boss");

    // 7. Error on empty/whitespace feature_id
    let empty_id_err = registry
        .execute(
            &doc_id,
            DocCommand::UpsertSketch {
                feature_id: Some(FeatureId("   ".to_string())),
                name: None,
                support: None,
                entities: Vec::new(),
                constraints: Vec::new(),
                macros: Vec::new(),
                replace: false,
            },
        )
        .await
        .expect_err("UpsertSketch with empty feature_id must fail");
    assert!(matches!(empty_id_err, DocError::InvalidInput(_)));
}

#[tokio::test]
async fn test_upsert_sketch_atomic_rollback_and_multi_step_in_execute_tx() {
    let registry = DocRegistry::new();
    let doc_id = DocId("doc-upsert-tx".to_string());
    setup_box_doc(&registry, &doc_id, "UpsertTx", "60", "40", "20").await;

    // Positive multi-step execute_tx: create hole sketch, incrementally update it in the same tx,
    // and cut-extrude it.
    registry
        .execute_tx(
            &doc_id,
            vec![
                DocCommand::UpsertSketch {
                    feature_id: Some(FeatureId("f3_hole_sketch".to_string())),
                    name: Some("Hole Sketch".to_string()),
                    support: Some(SketchSupport::Plane(PlaneRef::PlanarFace(
                        TopoSelector::Semantic(SemanticSelector {
                            kind: TopoKind::Face,
                            normal: Some(AxisDirection::PosZ),
                            surface_kind: Some(SurfaceKind::Plane),
                            rank: Some(RankOrder::Max),
                            ..Default::default()
                        }),
                    ))),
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
                    macros: Vec::new(),
                    replace: false,
                },
                DocCommand::UpsertSketch {
                    feature_id: Some(FeatureId("f3_hole_sketch".to_string())),
                    name: None,
                    support: None,
                    entities: vec![SketchEntity::Point {
                        id: EntityId(100),
                        x: 2.0,
                        y: 2.0,
                        construction: true,
                    }],
                    constraints: vec![SketchConstraint::FixPoint {
                        id: ConstraintId(100),
                        point: EntityId(100),
                    }],
                    macros: Vec::new(),
                    replace: false,
                },
                DocCommand::AddFeature {
                    node: hole_cut_node("f4_hole_cut", "f3_hole_sketch", "height"),
                    after: None,
                },
            ],
        )
        .await
        .expect("multi-step UpsertSketch + AddFeature tx should succeed");

    let pre_fail_snap = registry.snapshot(&doc_id).await.unwrap();
    assert_eq!(pre_fail_snap.project.part.features.len(), 4);
    let cut_vol = match registry
        .query(
            &doc_id,
            DocQuery::Measure(MeasureQuery::MassProperties { body: None }),
        )
        .await
        .unwrap()
    {
        QueryResult::Mass(m) => m.volume_mm3,
        other => panic!("expected Mass, got {other:?}"),
    };
    let expected_vol = (60.0 * 40.0 - std::f64::consts::PI * 36.0) * 20.0;
    assert!(
        (cut_vol - expected_vol).abs() < 1e-1,
        "expected hole-cut volume {expected_vol}, got {cut_vol}"
    );

    // Atomic rollback Case A: step 0 mutates f1_base_sketch via UpsertSketch(replace=true),
    // step 1 targets non-sketch f2_base_boss -> must fail at step_index 1 and roll back step 0.
    let mut wide_params = BTreeMap::new();
    wide_params.insert("width".to_string(), mm_param("120"));
    let err_a = registry
        .execute_tx(
            &doc_id,
            vec![
                DocCommand::SetParams {
                    params: wide_params,
                },
                DocCommand::UpsertSketch {
                    feature_id: Some(FeatureId("f1_base_sketch".to_string())),
                    name: Some("Replaced Sketch".to_string()),
                    support: None,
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
                            radius: 15.0,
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
                            value: DimValue::Literal(15.0),
                        },
                    ],
                    macros: Vec::new(),
                    replace: true,
                },
                DocCommand::UpsertSketch {
                    feature_id: Some(FeatureId("f2_base_boss".to_string())),
                    name: None,
                    support: None,
                    entities: Vec::new(),
                    constraints: Vec::new(),
                    macros: Vec::new(),
                    replace: false,
                },
            ],
        )
        .await
        .expect_err("mid-batch UpsertSketch on non-sketch must fail atomically");
    assert!(
        matches!(
            err_a,
            DocError::TransactionFailed {
                step_index: 2,
                ref cause,
                ..
            } if matches!(**cause, DocError::InvalidInput(_))
        ),
        "expected TransactionFailed at step 2 with InvalidInput cause, got {err_a:?}"
    );
    let post_fail_a = registry.snapshot(&doc_id).await.unwrap();
    assert_eq!(post_fail_a.version, pre_fail_snap.version);
    assert_eq!(post_fail_a.project, pre_fail_snap.project);

    // Atomic rollback Case B: step 0 creates valid UpsertSketch, step 1 UpsertSketch fails during
    // rebuild (missing parameter) -> must fail at step_index 1 and roll back step 0 completely.
    let err_b = registry
        .execute_tx(
            &doc_id,
            vec![
                DocCommand::UpsertSketch {
                    feature_id: Some(FeatureId("f5_temp_ok".to_string())),
                    name: Some("Temp Ok".to_string()),
                    support: None,
                    entities: Vec::new(),
                    constraints: Vec::new(),
                    macros: vec![SketchMacro::RectangleCenter {
                        cx: 0.0,
                        cy: 0.0,
                        width: DimValue::Literal(10.0),
                        height: DimValue::Literal(10.0),
                        construction: false,
                    }],
                    replace: false,
                },
                DocCommand::UpsertSketch {
                    feature_id: Some(FeatureId("f6_bad_param".to_string())),
                    name: Some("Missing Param Sketch".to_string()),
                    support: None,
                    entities: Vec::new(),
                    constraints: Vec::new(),
                    macros: vec![SketchMacro::RectangleCenter {
                        cx: 0.0,
                        cy: 0.0,
                        width: DimValue::Param("nonexistent_param".to_string()),
                        height: DimValue::Literal(10.0),
                        construction: false,
                    }],
                    replace: false,
                },
            ],
        )
        .await
        .expect_err("mid-batch UpsertSketch rebuild failure must roll back atomically");
    assert!(
        matches!(err_b, DocError::TransactionFailed { step_index: 1, .. }),
        "expected TransactionFailed at step 1, got {err_b:?}"
    );
    let post_fail_b = registry.snapshot(&doc_id).await.unwrap();
    assert_eq!(post_fail_b.version, pre_fail_snap.version);
    assert_eq!(post_fail_b.project, pre_fail_snap.project);
}

#[tokio::test]
async fn test_doc_events_emit_lifecycle_dirty_bodies_and_selection() {
    let _ = schemars::schema_for!(DocEvent);
    let tmp = TempDirGuard::new("doc_events");
    let registry = DocRegistry::new();
    let mut rx = registry.subscribe_events();
    let doc_id = DocId("doc-events-lifecycle".to_string());

    // 1. DocCreated
    registry
        .create_doc(Some(doc_id.clone()), Some("EventPart".to_string()))
        .await
        .unwrap();
    assert_eq!(
        rx.recv().await.unwrap(),
        DocEvent::DocCreated {
            doc_id: doc_id.clone(),
            name: "EventPart".to_string(),
        }
    );

    // 2. Build body_0 -> dirty_bodies == ["body_0"], removed_bodies == []
    let mut params = BTreeMap::new();
    params.insert("w0".to_string(), mm_param("40"));
    params.insert("d0".to_string(), mm_param("30"));
    params.insert("h0".to_string(), mm_param("10"));
    params.insert("w1".to_string(), mm_param("20"));
    params.insert("d1".to_string(), mm_param("20"));
    params.insert("h1".to_string(), mm_param("15"));
    let out_body0 = registry
        .execute_tx(
            &doc_id,
            vec![
                DocCommand::SetParams { params },
                DocCommand::AddFeature {
                    node: base_sketch_node("sk0", "w0", "d0"),
                    after: None,
                },
                DocCommand::AddFeature {
                    node: base_boss_node("ex0", "sk0", "h0"),
                    after: None,
                },
            ],
        )
        .await
        .unwrap();
    assert_eq!(
        rx.recv().await.unwrap(),
        DocEvent::DocUpdated {
            doc_id: doc_id.clone(),
            version: out_body0.version,
            dirty_bodies: vec!["body_0".to_string()],
            removed_bodies: Vec::new(),
        }
    );

    // 3. Add an independent second body ("body_1") via NewBody -> ONLY "body_1" is dirty!
    let mut sk1_doc = SketchDoc::default();
    sk1_doc.expand_macro(&SketchMacro::RectangleCenter {
        cx: 100.0,
        cy: 0.0,
        width: DimValue::Param("w1".to_string()),
        height: DimValue::Param("d1".to_string()),
        construction: false,
    });
    let out_body1 = registry
        .execute_tx(
            &doc_id,
            vec![
                DocCommand::AddFeature {
                    node: FeatureNode {
                        id: FeatureId("sk1".to_string()),
                        name: "Second Sketch".to_string(),
                        kind: FeatureKind::Sketch {
                            support: SketchSupport::Plane(PlaneRef::StandardXY),
                            doc: sk1_doc,
                        },
                        suppressed: false,
                    },
                    after: None,
                },
                DocCommand::AddFeature {
                    node: FeatureNode {
                        id: FeatureId("ex1".to_string()),
                        name: "Second Body".to_string(),
                        kind: FeatureKind::Extrude {
                            sketch_id: FeatureId("sk1".to_string()),
                            profile_id: None,
                            depth: ExprOrVal::Expr("h1".to_string()),
                            operation: ExtrudeOp::NewBody,
                            symmetric: false,
                            flip_direction: false,
                            target_body: None,
                        },
                        suppressed: false,
                    },
                    after: None,
                },
            ],
        )
        .await
        .unwrap();
    assert_eq!(
        rx.recv().await.unwrap(),
        DocEvent::DocUpdated {
            doc_id: doc_id.clone(),
            version: out_body1.version,
            dirty_bodies: vec!["body_1".to_string()],
            removed_bodies: Vec::new(),
        }
    );

    // 4. Mutate only h1 -> body_0 hits cache and remains clean; only body_1 is dirty.
    let mut resize_b1 = BTreeMap::new();
    resize_b1.insert("h1".to_string(), mm_param("25"));
    let out_resize = registry
        .execute(&doc_id, DocCommand::SetParams { params: resize_b1 })
        .await
        .unwrap();
    assert_eq!(
        rx.recv().await.unwrap(),
        DocEvent::DocUpdated {
            doc_id: doc_id.clone(),
            version: out_resize.version,
            dirty_bodies: vec!["body_1".to_string()],
            removed_bodies: Vec::new(),
        }
    );

    // 5. Mutate an unused parameter -> dirty_bodies is empty and removed_bodies is empty.
    let mut unused_param = BTreeMap::new();
    unused_param.insert("unused_note".to_string(), mm_param("42"));
    let out_unused = registry
        .execute(
            &doc_id,
            DocCommand::SetParams {
                params: unused_param,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        rx.recv().await.unwrap(),
        DocEvent::DocUpdated {
            doc_id: doc_id.clone(),
            version: out_unused.version,
            dirty_bodies: Vec::new(),
            removed_bodies: Vec::new(),
        }
    );

    // 6. Suppress ex1 -> removed_bodies == ["body_1"], dirty_bodies == []
    let out_sup = registry
        .execute(
            &doc_id,
            DocCommand::SuppressFeature {
                id: FeatureId("ex1".to_string()),
                suppressed: true,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        rx.recv().await.unwrap(),
        DocEvent::DocUpdated {
            doc_id: doc_id.clone(),
            version: out_sup.version,
            dirty_bodies: Vec::new(),
            removed_bodies: vec!["body_1".to_string()],
        }
    );

    // 7. Selection-only command emits SelectionChanged (no DocUpdated)
    let faces = match registry
        .query(
            &doc_id,
            DocQuery::InspectTopology {
                body: Some("body_0".to_string()),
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
    let sel = vec![faces[0].topo_ref.clone()];
    registry
        .execute(
            &doc_id,
            DocCommand::SetSelection {
                selection: sel.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        rx.recv().await.unwrap(),
        DocEvent::SelectionChanged {
            doc_id: doc_id.clone(),
            selection: sel,
        }
    );

    // 8. Mixed model + selection tx emits DocUpdated + SelectionChanged
    let sel2 = vec![faces[1].topo_ref.clone()];
    let mut widen = BTreeMap::new();
    widen.insert("w0".to_string(), mm_param("45"));
    let out_mixed = registry
        .execute_tx(
            &doc_id,
            vec![
                DocCommand::SetParams { params: widen },
                DocCommand::SetSelection {
                    selection: sel2.clone(),
                },
            ],
        )
        .await
        .unwrap();
    assert_eq!(
        rx.recv().await.unwrap(),
        DocEvent::DocUpdated {
            doc_id: doc_id.clone(),
            version: out_mixed.version,
            dirty_bodies: vec!["body_0".to_string()],
            removed_bodies: Vec::new(),
        }
    );
    assert_eq!(
        rx.recv().await.unwrap(),
        DocEvent::SelectionChanged {
            doc_id: doc_id.clone(),
            selection: sel2,
        }
    );

    // 9. Save, close (DocClosed), failing close emits nothing, reopen (DocOpened)
    let save_path = tmp.path().join("event_part.scadproj");
    registry.save_doc(&doc_id, &save_path).await.unwrap();
    registry.close_doc(&doc_id).await.unwrap();
    assert_eq!(
        rx.recv().await.unwrap(),
        DocEvent::DocClosed {
            doc_id: doc_id.clone(),
        }
    );
    assert!(matches!(
        registry.close_doc(&doc_id).await,
        Err(DocError::DocNotFound(_))
    ));
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));

    let reopened_id = DocId("doc-events-reopened".to_string());
    registry
        .open_doc(&save_path, Some(reopened_id.clone()))
        .await
        .unwrap();
    assert_eq!(
        rx.recv().await.unwrap(),
        DocEvent::DocOpened {
            doc_id: reopened_id,
            name: "EventPart".to_string(),
        }
    );
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
}

#[tokio::test]
async fn test_pick_topo_and_pick_and_select_resolve_persistent_refs() {
    let registry = DocRegistry::new();
    let doc_id = DocId("doc-pick-topo".to_string());

    // Empty doc with no active body matches InspectTopology error semantics
    registry
        .create_doc(Some(doc_id.clone()), Some("PickPart".to_string()))
        .await
        .unwrap();
    assert!(matches!(
        registry
            .query(
                &doc_id,
                DocQuery::PickTopo {
                    body: None,
                    kind: TopoKind::Face,
                    index: 0,
                },
            )
            .await,
        Err(DocError::InvalidInput(_))
    ));
    assert!(matches!(
        registry
            .execute(
                &doc_id,
                DocCommand::PickAndSelect {
                    body: None,
                    kind: TopoKind::Face,
                    index: 0,
                    append: false,
                },
            )
            .await,
        Err(DocError::InvalidInput(_))
    ));

    populate_box_doc(&registry, &doc_id, "60", "40", "20").await;
    let snap = registry.snapshot(&doc_id).await.unwrap();
    let (expected_faces, expected_edges) = match registry
        .query(
            &doc_id,
            DocQuery::InspectTopology {
                body: None,
                feature_id: None,
                kind: None,
            },
        )
        .await
        .unwrap()
    {
        QueryResult::Topology { faces, edges, .. } => (faces, edges),
        other => panic!("expected Topology, got {other:?}"),
    };
    assert_eq!(expected_faces.len(), 6);
    assert_eq!(expected_edges.len(), 12);

    // 1. Lock-free PickTopo resolves Face and Edge items matching InspectTopology
    let pick_face_0 = registry
        .query(
            &doc_id,
            DocQuery::PickTopo {
                body: None,
                kind: TopoKind::Face,
                index: 0,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        pick_face_0,
        QueryResult::Pick {
            body: "body_0".to_string(),
            item: Some(expected_faces[0].clone()),
        }
    );

    let pick_edge_3 = registry
        .query(
            &doc_id,
            DocQuery::PickTopo {
                body: Some("body_0".to_string()),
                kind: TopoKind::Edge,
                index: 3,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        pick_edge_3,
        QueryResult::Pick {
            body: "body_0".to_string(),
            item: Some(expected_edges[3].clone()),
        }
    );

    // Out-of-range index & Vertex return item: None on PickTopo
    assert_eq!(
        registry
            .query(
                &doc_id,
                DocQuery::PickTopo {
                    body: None,
                    kind: TopoKind::Face,
                    index: 999,
                },
            )
            .await
            .unwrap(),
        QueryResult::Pick {
            body: "body_0".to_string(),
            item: None,
        }
    );
    assert_eq!(
        registry
            .query(
                &doc_id,
                DocQuery::PickTopo {
                    body: None,
                    kind: TopoKind::Vertex,
                    index: 0,
                },
            )
            .await
            .unwrap(),
        QueryResult::Pick {
            body: "body_0".to_string(),
            item: None,
        }
    );
    assert!(matches!(
        registry
            .query(
                &doc_id,
                DocQuery::PickTopo {
                    body: Some("missing_body".to_string()),
                    kind: TopoKind::Face,
                    index: 0,
                },
            )
            .await,
        Err(DocError::InvalidInput(_))
    ));

    // 2. PickAndSelect mutates active_selection atomically, emits SelectionChanged, and skips undo stack
    let mut rx = registry.subscribe_events();
    let pre_ver = snap.version;

    let out1 = registry
        .execute(
            &doc_id,
            DocCommand::PickAndSelect {
                body: None,
                kind: TopoKind::Face,
                index: 0,
                append: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(out1.version, pre_ver + 1);
    assert_eq!(
        rx.recv().await.unwrap(),
        DocEvent::SelectionChanged {
            doc_id: doc_id.clone(),
            selection: vec![expected_faces[0].topo_ref.clone()],
        }
    );

    // Append a second face
    let out2 = registry
        .execute(
            &doc_id,
            DocCommand::PickAndSelect {
                body: None,
                kind: TopoKind::Face,
                index: 1,
                append: true,
            },
        )
        .await
        .unwrap();
    assert_eq!(out2.version, pre_ver + 2);
    assert_eq!(
        rx.recv().await.unwrap(),
        DocEvent::SelectionChanged {
            doc_id: doc_id.clone(),
            selection: vec![
                expected_faces[0].topo_ref.clone(),
                expected_faces[1].topo_ref.clone(),
            ],
        }
    );

    // Appending an already-selected face must deduplicate
    registry
        .execute(
            &doc_id,
            DocCommand::PickAndSelect {
                body: None,
                kind: TopoKind::Face,
                index: 1,
                append: true,
            },
        )
        .await
        .unwrap();
    let sel_after_dup = match registry
        .query(&doc_id, DocQuery::GetSelection)
        .await
        .unwrap()
    {
        QueryResult::Selection(s) => s,
        other => panic!("expected Selection, got {other:?}"),
    };
    assert_eq!(
        sel_after_dup,
        vec![
            expected_faces[0].topo_ref.clone(),
            expected_faces[1].topo_ref.clone(),
        ]
    );
    let _ = rx.recv().await.unwrap();

    // Non-append replaces selection with edge 3
    registry
        .execute(
            &doc_id,
            DocCommand::PickAndSelect {
                body: None,
                kind: TopoKind::Edge,
                index: 3,
                append: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        rx.recv().await.unwrap(),
        DocEvent::SelectionChanged {
            doc_id: doc_id.clone(),
            selection: vec![expected_edges[3].topo_ref.clone()],
        }
    );

    // Out-of-range & Vertex PickAndSelect return InvalidInput, preserve selection, emit 0 events
    assert!(matches!(
        registry
            .execute(
                &doc_id,
                DocCommand::PickAndSelect {
                    body: None,
                    kind: TopoKind::Face,
                    index: 999,
                    append: false,
                },
            )
            .await,
        Err(DocError::InvalidInput(_))
    ));
    assert!(matches!(
        registry
            .execute(
                &doc_id,
                DocCommand::PickAndSelect {
                    body: None,
                    kind: TopoKind::Vertex,
                    index: 0,
                    append: false,
                },
            )
            .await,
        Err(DocError::InvalidInput(_))
    ));
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    assert_eq!(
        registry.snapshot(&doc_id).await.unwrap().active_selection,
        vec![expected_edges[3].topo_ref.clone()]
    );

    // Failing batch with PickAndSelect rolls back selection and emits 0 events
    assert!(matches!(
        registry
            .execute_tx(
                &doc_id,
                vec![
                    DocCommand::PickAndSelect {
                        body: None,
                        kind: TopoKind::Face,
                        index: 0,
                        append: false,
                    },
                    DocCommand::PickAndSelect {
                        body: None,
                        kind: TopoKind::Face,
                        index: 999,
                        append: true,
                    },
                ],
            )
            .await,
        Err(DocError::TransactionFailed { step_index: 1, .. })
    ));
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    assert_eq!(
        registry.snapshot(&doc_id).await.unwrap().active_selection,
        vec![expected_edges[3].topo_ref.clone()]
    );

    // Multi-step execute_tx building a second body and picking its face in the same tx
    let mut sk_b1 = SketchDoc::default();
    sk_b1.expand_macro(&SketchMacro::RectangleCenter {
        cx: 100.0,
        cy: 0.0,
        width: DimValue::Literal(12.0),
        height: DimValue::Literal(12.0),
        construction: false,
    });
    let tx_b1 = registry
        .execute_tx(
            &doc_id,
            vec![
                DocCommand::AddFeature {
                    node: FeatureNode {
                        id: FeatureId("f3_b1_sk".to_string()),
                        name: "B1 Sketch".to_string(),
                        kind: FeatureKind::Sketch {
                            support: SketchSupport::Plane(PlaneRef::StandardXY),
                            doc: sk_b1,
                        },
                        suppressed: false,
                    },
                    after: None,
                },
                DocCommand::AddFeature {
                    node: FeatureNode {
                        id: FeatureId("f4_b1_ex".to_string()),
                        name: "B1 Extrude".to_string(),
                        kind: FeatureKind::Extrude {
                            sketch_id: FeatureId("f3_b1_sk".to_string()),
                            profile_id: None,
                            depth: ExprOrVal::Value(10.0),
                            operation: ExtrudeOp::NewBody,
                            symmetric: false,
                            flip_direction: false,
                            target_body: None,
                        },
                        suppressed: false,
                    },
                    after: None,
                },
                DocCommand::PickAndSelect {
                    body: Some("body_1".to_string()),
                    kind: TopoKind::Face,
                    index: 0,
                    append: false,
                },
            ],
        )
        .await
        .unwrap();
    let pick_b1 = match registry
        .query(
            &doc_id,
            DocQuery::PickTopo {
                body: Some("body_1".to_string()),
                kind: TopoKind::Face,
                index: 0,
            },
        )
        .await
        .unwrap()
    {
        QueryResult::Pick { body, item } => {
            assert_eq!(body, "body_1");
            item.expect("body_1 face 0 should exist")
        }
        other => panic!("expected Pick, got {other:?}"),
    };
    assert_eq!(
        rx.recv().await.unwrap(),
        DocEvent::DocUpdated {
            doc_id: doc_id.clone(),
            version: tx_b1.version,
            dirty_bodies: vec!["body_1".to_string()],
            removed_bodies: Vec::new(),
        }
    );
    assert_eq!(
        rx.recv().await.unwrap(),
        DocEvent::SelectionChanged {
            doc_id: doc_id.clone(),
            selection: vec![pick_b1.topo_ref.clone()],
        }
    );

    // Undo pops f4_b1_ex + f3_b1_sk (the NewBody tx), NOT PickAndSelect
    let undo_out = registry.execute(&doc_id, DocCommand::Undo).await.unwrap();
    assert_eq!(undo_out.primary_body.as_deref(), Some("body_0"));
    assert_eq!(
        rx.recv().await.unwrap(),
        DocEvent::DocUpdated {
            doc_id: doc_id.clone(),
            version: undo_out.version,
            dirty_bodies: Vec::new(),
            removed_bodies: vec!["body_1".to_string()],
        }
    );
    let undo_out_2 = registry.execute(&doc_id, DocCommand::Undo).await.unwrap();
    assert!(undo_out_2.primary_body.is_none());
}

#[tokio::test]
async fn test_broadcast_does_not_block_when_subscriber_lags() {
    let registry = DocRegistry::new();
    let doc_id = DocId("doc-lag-test".to_string());
    let mut slow_rx = registry.subscribe_events();

    registry
        .create_doc(Some(doc_id.clone()), Some("LagPart".to_string()))
        .await
        .unwrap();
    populate_box_doc(&registry, &doc_id, "40", "30", "20").await;

    // Fire 320 mutations while `slow_rx` sits completely unread (broadcast capacity = 256).
    let mut final_version = 0;
    for i in 1..=320_u32 {
        let mut params = BTreeMap::new();
        params.insert("width".to_string(), mm_param(&format!("{}", 40 + (i % 10))));
        let out = registry
            .execute(&doc_id, DocCommand::SetParams { params })
            .await
            .expect("lagged subscriber must never block or fail DocRegistry::execute");
        final_version = out.version;
    }

    // Slow receiver observes RecvError::Lagged and can still catch up to the latest retained events.
    match slow_rx.recv().await {
        Err(RecvError::Lagged(skipped)) => assert!(skipped > 0),
        other => panic!("expected RecvError::Lagged, got {other:?}"),
    }

    let mut latest_version = 0;
    while let Ok(ev) = slow_rx.try_recv() {
        if let DocEvent::DocUpdated { version, .. } = ev {
            latest_version = version;
        }
    }
    assert_eq!(latest_version, final_version);
}
