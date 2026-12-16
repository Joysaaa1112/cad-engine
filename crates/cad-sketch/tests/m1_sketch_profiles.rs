use std::collections::HashMap;
use std::f64::consts::{PI, TAU};

use cad_sketch::{
    extract_profiles, ConstraintId, DimValue, EntityId, ExtractedProfile, SketchConstraint,
    SketchDoc, SketchEntity, SketchMacro, SketchSolveStatus, SketchSolver, SlvsSketchSolver,
};
use cad_types::ProfileCurve2D;

fn pt(id: u32, x: f64, y: f64) -> SketchEntity {
    SketchEntity::Point {
        id: EntityId(id),
        x,
        y,
        construction: false,
    }
}

fn line(id: u32, start: u32, end: u32) -> SketchEntity {
    SketchEntity::Line {
        id: EntityId(id),
        start: EntityId(start),
        end: EntityId(end),
        construction: false,
    }
}

#[test]
fn test_rectangle_center_macro_and_param_binding() {
    let mut doc = SketchDoc::default();
    let created = doc.expand_macro(&SketchMacro::RectangleCenter {
        cx: 0.0,
        cy: 0.0,
        width: DimValue::Param("W".to_string()),
        height: DimValue::Param("H".to_string()),
        construction: false,
    });
    assert!(!created.is_empty());

    let mut params = HashMap::from([("W".to_string(), 60.0), ("H".to_string(), 40.0)]);
    let report = SlvsSketchSolver.solve(&doc, &params);
    assert_eq!(report.status, SketchSolveStatus::FullyConstrained);
    assert_eq!(report.dof, 0);

    // Non-construction points should lie at (+/-30, +/-20)
    let corner_coords: Vec<[f64; 2]> = doc
        .entities
        .iter()
        .filter_map(|e| match e {
            SketchEntity::Point {
                id,
                construction: false,
                ..
            } => Some(report.solved_points[id]),
            _ => None,
        })
        .collect();
    assert_eq!(corner_coords.len(), 4);
    for c in &corner_coords {
        assert!((c[0].abs() - 30.0).abs() < 1e-5);
        assert!((c[1].abs() - 20.0).abs() < 1e-5);
    }

    let profiles = extract_profiles(&doc, &report).expect("extract rectangle profile");
    assert_eq!(profiles.len(), 1);
    assert!(profiles[0].profile.holes.is_empty());
    assert!((profiles[0].area_mm2 - 2400.0).abs() < 1e-3);

    // Missing parameter returns Failed cleanly without panicking
    params.remove("H");
    let bad_report = SlvsSketchSolver.solve(&doc, &params);
    assert_eq!(bad_report.status, SketchSolveStatus::Failed);
    assert!(!bad_report.conflicting_constraints.is_empty());

    // RectangleCorner macro also solves to dof == 0
    let mut corner_doc = SketchDoc::default();
    corner_doc.expand_macro(&SketchMacro::RectangleCorner {
        x0: 5.0,
        y0: -10.0,
        width: DimValue::Literal(25.0),
        height: DimValue::Literal(15.0),
        construction: false,
    });
    let corner_report = SlvsSketchSolver.solve_default(&corner_doc);
    assert_eq!(corner_report.status, SketchSolveStatus::FullyConstrained);
    assert_eq!(corner_report.dof, 0);
    let corner_profiles = extract_profiles(&corner_doc, &corner_report).unwrap();
    assert_eq!(corner_profiles.len(), 1);
    assert!((corner_profiles[0].area_mm2 - 375.0).abs() < 1e-3);
}

#[test]
fn test_extended_constraints_parallel_perp_equal_midpoint_symmetric_angle_tangent() {
    // 1. Parallel, Perpendicular, Equal (lines), Midpoint, Symmetric, PointOnEntity,
    //    Angle (45 deg), DistanceX, DistanceY, PointLineDistance
    let doc1 = SketchDoc {
        entities: vec![
            pt(1, 0.0, 0.0),
            pt(2, 20.0, 0.0),
            pt(3, 22.0, 13.0),
            pt(4, 3.0, 12.0),
            pt(5, 10.0, 0.0),  // midpoint of l1 (1->2)
            pt(6, 10.0, -8.0), // symmetric of pt(7) across l1
            pt(7, 10.0, 8.0),
            pt(8, 5.0, 0.0),   // point on l1
            pt(9, 10.0, 10.0), // angled line end from pt(1)
            line(10, 1, 2),
            line(11, 2, 3),
            line(12, 4, 3), // parallel and equal to l10, perp to l13
            line(13, 1, 4),
            line(14, 1, 9),
        ],
        constraints: vec![
            SketchConstraint::FixPoint {
                id: ConstraintId(1),
                point: EntityId(1),
            },
            SketchConstraint::Horizontal {
                id: ConstraintId(2),
                p1: EntityId(1),
                p2: EntityId(2),
            },
            SketchConstraint::DistanceX {
                id: ConstraintId(3),
                p1: EntityId(1),
                p2: EntityId(2),
                value: DimValue::Literal(20.0),
            },
            // l12 parallel & equal length to l10
            SketchConstraint::Parallel {
                id: ConstraintId(4),
                line1: EntityId(10),
                line2: EntityId(12),
            },
            SketchConstraint::Equal {
                id: ConstraintId(5),
                e1: EntityId(10),
                e2: EntityId(12),
            },
            // DistanceY from pt(1) to pt(4) = 15, Perpendicular(l10, l13) -> pt(4) = (0, 15)
            SketchConstraint::Perpendicular {
                id: ConstraintId(6),
                line1: EntityId(10),
                line2: EntityId(13),
            },
            SketchConstraint::DistanceY {
                id: ConstraintId(7),
                p1: EntityId(1),
                p2: EntityId(4),
                value: DimValue::Literal(15.0),
            },
            // Midpoint pt(5) on l10 -> (10, 0)
            SketchConstraint::Midpoint {
                id: ConstraintId(9),
                point: EntityId(5),
                line: EntityId(10),
            },
            // Symmetric pt(6), pt(7) across l10, fix pt(7) via DistanceX from pt(1)=10 & PointLineDistance=8
            SketchConstraint::DistanceX {
                id: ConstraintId(10),
                p1: EntityId(1),
                p2: EntityId(7),
                value: DimValue::Literal(10.0),
            },
            SketchConstraint::PointLineDistance {
                id: ConstraintId(11),
                point: EntityId(7),
                line: EntityId(10),
                value: DimValue::Literal(8.0),
            },
            SketchConstraint::Symmetric {
                id: ConstraintId(12),
                p1: EntityId(6),
                p2: EntityId(7),
                axis_line: EntityId(10),
            },
            // PointOnEntity pt(8) on l10, DistanceX(1->8) = 6
            SketchConstraint::PointOnEntity {
                id: ConstraintId(13),
                point: EntityId(8),
                entity: EntityId(10),
            },
            SketchConstraint::DistanceX {
                id: ConstraintId(14),
                p1: EntityId(1),
                p2: EntityId(8),
                value: DimValue::Literal(6.0),
            },
            // Angle 45 deg between l10 and l14, Distance(1->9) = 10*sqrt(2)
            SketchConstraint::Angle {
                id: ConstraintId(15),
                line1: EntityId(10),
                line2: EntityId(14),
                value_deg: DimValue::Literal(45.0),
            },
            SketchConstraint::Distance {
                id: ConstraintId(16),
                p1: EntityId(1),
                p2: EntityId(9),
                value: DimValue::Literal(10.0 * 2.0_f64.sqrt()),
            },
        ],
    };

    let rep1 = SlvsSketchSolver.solve_default(&doc1);
    assert_eq!(rep1.status, SketchSolveStatus::FullyConstrained, "{rep1:?}");
    assert_eq!(rep1.dof, 0, "{rep1:?}");
    let p3 = rep1.solved_points[&EntityId(3)];
    assert!((p3[0] - 20.0).abs() < 1e-5 && (p3[1] - 15.0).abs() < 1e-5);
    let p5 = rep1.solved_points[&EntityId(5)];
    assert!((p5[0] - 10.0).abs() < 1e-5 && p5[1].abs() < 1e-5);
    let p6 = rep1.solved_points[&EntityId(6)];
    assert!((p6[0] - 10.0).abs() < 1e-5 && (p6[1] + 8.0).abs() < 1e-5);
    let p8 = rep1.solved_points[&EntityId(8)];
    assert!((p8[0] - 6.0).abs() < 1e-5 && p8[1].abs() < 1e-5);
    let p9 = rep1.solved_points[&EntityId(9)];
    assert!((p9[0] - 10.0).abs() < 1e-5 && (p9[1] - 10.0).abs() < 1e-5);

    // 2. Tangent (line-arc, line-circle, circle-circle), Concentric, Equal (circles/arcs),
    //    PointOnEntity (on circle), Diameter, Radius (on arc), solved_radii
    let doc_curves = SketchDoc {
        entities: vec![
            pt(1, 0.0, 0.0),    // arc center & c1 center
            pt(2, 10.0, 0.0),   // arc start
            pt(3, 0.0, 10.0),   // arc end
            pt(4, -12.0, 10.0), // line end
            pt(5, 2.0, -1.0),   // c2 center (concentric to c1)
            pt(6, 22.0, 0.0),   // c3 center (tangent to c2)
            pt(7, 5.0, 6.0),    // point on c1
            SketchEntity::Arc {
                id: EntityId(10),
                center: EntityId(1),
                start: EntityId(2),
                end: EntityId(3),
                ccw: true,
                construction: false,
            },
            line(11, 3, 4),
            SketchEntity::Circle {
                id: EntityId(12),
                center: EntityId(1),
                radius: 7.0,
                construction: false,
            },
            SketchEntity::Circle {
                id: EntityId(13),
                center: EntityId(5),
                radius: 11.0,
                construction: false,
            },
            SketchEntity::Circle {
                id: EntityId(14),
                center: EntityId(6),
                radius: 5.0,
                construction: false,
            },
        ],
        constraints: vec![
            SketchConstraint::FixPoint {
                id: ConstraintId(1),
                point: EntityId(1),
            },
            SketchConstraint::Horizontal {
                id: ConstraintId(2),
                p1: EntityId(1),
                p2: EntityId(2),
            },
            SketchConstraint::Radius {
                id: ConstraintId(3),
                circle: EntityId(10),
                value: DimValue::Literal(10.0),
            },
            SketchConstraint::Vertical {
                id: ConstraintId(4),
                p1: EntityId(1),
                p2: EntityId(3),
            },
            // Tangent between Arc(10) and Line(11) at shared pt(3), plus length of l11 = 15
            SketchConstraint::Tangent {
                id: ConstraintId(5),
                e1: EntityId(10),
                e2: EntityId(11),
            },
            SketchConstraint::Distance {
                id: ConstraintId(6),
                p1: EntityId(3),
                p2: EntityId(4),
                value: DimValue::Literal(15.0),
            },
            // Concentric c2(13) with c1(12), Equal radius c1(12) == Arc(10) (so r=10), Diameter(c2) = 30 (r=15)
            SketchConstraint::Concentric {
                id: ConstraintId(7),
                c1: EntityId(12),
                c2: EntityId(13),
            },
            SketchConstraint::Equal {
                id: ConstraintId(8),
                e1: EntityId(10),
                e2: EntityId(12),
            },
            SketchConstraint::Diameter {
                id: ConstraintId(9),
                circle: EntityId(13),
                value: DimValue::Literal(30.0),
            },
            // c3(14): center on y=0, radius=5, externally tangent to c2(13) -> center at (20, 0)
            SketchConstraint::Horizontal {
                id: ConstraintId(10),
                p1: EntityId(1),
                p2: EntityId(6),
            },
            SketchConstraint::Radius {
                id: ConstraintId(11),
                circle: EntityId(14),
                value: DimValue::Literal(5.0),
            },
            SketchConstraint::Tangent {
                id: ConstraintId(12),
                e1: EntityId(13),
                e2: EntityId(14),
            },
            // pt(7) on c1(12) with x = 6 -> y = 8
            SketchConstraint::PointOnEntity {
                id: ConstraintId(13),
                point: EntityId(7),
                entity: EntityId(12),
            },
            SketchConstraint::DistanceX {
                id: ConstraintId(14),
                p1: EntityId(1),
                p2: EntityId(7),
                value: DimValue::Literal(6.0),
            },
        ],
    };

    let rep2 = SlvsSketchSolver.solve_default(&doc_curves);
    assert_eq!(rep2.status, SketchSolveStatus::FullyConstrained);
    assert_eq!(rep2.dof, 0);
    // Tangent line from (0, 10) horizontal left length 15 -> pt(4) = (-15, 10)
    let p4 = rep2.solved_points[&EntityId(4)];
    assert!((p4[0] + 15.0).abs() < 1e-5 && (p4[1] - 10.0).abs() < 1e-5);
    // Concentric c2 center snapped to (0, 0)
    let p5 = rep2.solved_points[&EntityId(5)];
    assert!(p5[0].abs() < 1e-5 && p5[1].abs() < 1e-5);
    // Externally tangent c3 center at (15 + 5, 0) = (20, 0)
    let p6 = rep2.solved_points[&EntityId(6)];
    assert!((p6[0] - 20.0).abs() < 1e-5 && p6[1].abs() < 1e-5);
    // Point on c1(r=10) at x=6 -> y=8
    let p7 = rep2.solved_points[&EntityId(7)];
    assert!((p7[0] - 6.0).abs() < 1e-5 && (p7[1] - 8.0).abs() < 1e-5);
    // solved_radii populated for Arc and all Circles
    assert!((rep2.solved_radii[&EntityId(10)] - 10.0).abs() < 1e-5);
    assert!((rep2.solved_radii[&EntityId(12)] - 10.0).abs() < 1e-5);
    assert!((rep2.solved_radii[&EntityId(13)] - 15.0).abs() < 1e-5);
    assert!((rep2.solved_radii[&EntityId(14)] - 5.0).abs() < 1e-5);

    // Also test Line-Circle Tangent
    let doc_line_circ = SketchDoc {
        entities: vec![
            pt(1, 0.0, 0.0),
            pt(2, 0.0, 12.0),
            pt(3, 20.0, 9.0),
            SketchEntity::Circle {
                id: EntityId(4),
                center: EntityId(1),
                radius: 10.0,
                construction: false,
            },
            line(5, 2, 3),
        ],
        constraints: vec![
            SketchConstraint::FixPoint {
                id: ConstraintId(1),
                point: EntityId(1),
            },
            SketchConstraint::Radius {
                id: ConstraintId(2),
                circle: EntityId(4),
                value: DimValue::Literal(10.0),
            },
            SketchConstraint::Horizontal {
                id: ConstraintId(3),
                p1: EntityId(2),
                p2: EntityId(3),
            },
            SketchConstraint::DistanceX {
                id: ConstraintId(4),
                p1: EntityId(1),
                p2: EntityId(2),
                value: DimValue::Literal(0.0),
            },
            SketchConstraint::DistanceX {
                id: ConstraintId(5),
                p1: EntityId(2),
                p2: EntityId(3),
                value: DimValue::Literal(20.0),
            },
            SketchConstraint::Tangent {
                id: ConstraintId(6),
                e1: EntityId(5),
                e2: EntityId(4),
            },
        ],
    };
    let rep_lc = SlvsSketchSolver.solve_default(&doc_line_circ);
    assert_eq!(rep_lc.status, SketchSolveStatus::FullyConstrained);
    assert_eq!(rep_lc.dof, 0);
    assert!((rep_lc.solved_points[&EntityId(2)][1] - 10.0).abs() < 1e-5);
}

#[test]
fn test_nested_hole_and_construction_filtering() {
    let mut doc = SketchDoc::default();
    doc.expand_macro(&SketchMacro::RectangleCenter {
        cx: 0.0,
        cy: 0.0,
        width: DimValue::Literal(40.0),
        height: DimValue::Literal(30.0),
        construction: false,
    });
    // Add inner hole circle Ø10 at (0, 0) + a construction diagonal line + a separate 10x10 square outside
    let hole_center = EntityId(100);
    let hole_circle = EntityId(101);
    let diag_p1 = EntityId(102);
    let diag_p2 = EntityId(103);
    let diag_line = EntityId(104);
    doc.entities.extend([
        SketchEntity::Point {
            id: hole_center,
            x: 0.0,
            y: 0.0,
            construction: false,
        },
        SketchEntity::Circle {
            id: hole_circle,
            center: hole_center,
            radius: 5.0,
            construction: false,
        },
        SketchEntity::Point {
            id: diag_p1,
            x: -20.0,
            y: -15.0,
            construction: true,
        },
        SketchEntity::Point {
            id: diag_p2,
            x: 20.0,
            y: 15.0,
            construction: true,
        },
        SketchEntity::Line {
            id: diag_line,
            start: diag_p1,
            end: diag_p2,
            construction: true,
        },
    ]);
    doc.constraints.extend([
        SketchConstraint::FixPoint {
            id: ConstraintId(100),
            point: hole_center,
        },
        SketchConstraint::Diameter {
            id: ConstraintId(101),
            circle: hole_circle,
            value: DimValue::Literal(10.0),
        },
        SketchConstraint::FixPoint {
            id: ConstraintId(102),
            point: diag_p1,
        },
        SketchConstraint::FixPoint {
            id: ConstraintId(103),
            point: diag_p2,
        },
    ]);

    // Also add a disconnected smaller square (area 100) to verify descending area sort
    doc.expand_macro(&SketchMacro::RectangleCorner {
        x0: 100.0,
        y0: 0.0,
        width: DimValue::Literal(10.0),
        height: DimValue::Literal(10.0),
        construction: false,
    });

    let report = SlvsSketchSolver.solve_default(&doc);
    assert_eq!(report.status, SketchSolveStatus::FullyConstrained);
    assert_eq!(report.dof, 0);

    let profiles = extract_profiles(&doc, &report).expect("extract nested profiles");
    assert_eq!(profiles.len(), 2);

    let expected_big = 40.0 * 30.0 - PI * 25.0;
    assert_eq!(profiles[0].profile.holes.len(), 1);
    assert!((profiles[0].area_mm2 - expected_big).abs() < 1e-2);
    assert!(profiles[1].profile.holes.is_empty());
    assert!((profiles[1].area_mm2 - 100.0).abs() < 1e-3);
}

#[test]
fn test_intersecting_lines_planar_arrangement_and_stable_profile_id() {
    let mut doc = SketchDoc::default();
    let macro_ids = doc.expand_macro(&SketchMacro::RectangleCenter {
        cx: 0.0,
        cy: 0.0,
        width: DimValue::Param("W".to_string()),
        height: DimValue::Literal(40.0),
        construction: false,
    });

    // Find top and bottom lines from the rectangle
    let mut horiz_lines = Vec::new();
    for id in &macro_ids {
        if let Some(SketchEntity::Line {
            start,
            end,
            construction: false,
            ..
        }) = doc.entities.iter().find(|e| e.id() == *id)
        {
            let p_s = doc.entities.iter().find(|e| e.id() == *start).unwrap();
            let p_e = doc.entities.iter().find(|e| e.id() == *end).unwrap();
            if let (SketchEntity::Point { y: ys, .. }, SketchEntity::Point { y: ye, .. }) =
                (p_s, p_e)
            {
                if (ys - ye).abs() < 1e-6 {
                    horiz_lines.push((*id, *ys));
                }
            }
        }
    }
    assert_eq!(horiz_lines.len(), 2);
    horiz_lines.sort_by(|a, b| a.1.total_cmp(&b.1));
    let bot_line = horiz_lines[0].0;
    let top_line = horiz_lines[1].0;

    // Add a vertical divider line crossing/splitting bottom and top edges at x = 0 via Midpoint
    let mid_bot = EntityId(200);
    let mid_top = EntityId(201);
    let split_line = EntityId(202);
    doc.entities.extend([
        SketchEntity::Point {
            id: mid_bot,
            x: 0.0,
            y: -20.0,
            construction: false,
        },
        SketchEntity::Point {
            id: mid_top,
            x: 0.0,
            y: 20.0,
            construction: false,
        },
        SketchEntity::Line {
            id: split_line,
            start: mid_bot,
            end: mid_top,
            construction: false,
        },
    ]);
    doc.constraints.extend([
        SketchConstraint::Midpoint {
            id: ConstraintId(200),
            point: mid_bot,
            line: bot_line,
        },
        SketchConstraint::Midpoint {
            id: ConstraintId(201),
            point: mid_top,
            line: top_line,
        },
    ]);

    let solve_and_extract = |w: f64| -> Vec<ExtractedProfile> {
        let params = HashMap::from([("W".to_string(), w)]);
        let rep = SlvsSketchSolver.solve(&doc, &params);
        assert_eq!(rep.status, SketchSolveStatus::FullyConstrained);
        assert_eq!(rep.dof, 0);
        extract_profiles(&doc, &rep).expect("extract split profiles")
    };

    let profs_60 = solve_and_extract(60.0);
    assert_eq!(profs_60.len(), 2);
    for p in &profs_60 {
        assert!((p.area_mm2 - 1200.0).abs() < 1e-2);
    }

    let profs_90 = solve_and_extract(90.0);
    assert_eq!(profs_90.len(), 2);
    for p in &profs_90 {
        assert!((p.area_mm2 - 1800.0).abs() < 1e-2);
    }

    let ids_60: Vec<&str> = profs_60.iter().map(|p| p.id.0.as_str()).collect();
    let ids_90: Vec<&str> = profs_90.iter().map(|p| p.id.0.as_str()).collect();
    assert_eq!(ids_60, ids_90);
    assert_ne!(ids_60[0], ids_60[1]);
    assert!(ids_60[0].starts_with("prof_"));
}

#[test]
fn test_arc_slot_profile_extraction() {
    let mut doc = SketchDoc::default();
    doc.expand_macro(&SketchMacro::SlotStraight {
        x0: 0.0,
        y0: 0.0,
        x1: 30.0,
        y1: 0.0,
        radius: DimValue::Literal(10.0),
        construction: false,
    });

    let report = SlvsSketchSolver.solve_default(&doc);
    assert_eq!(report.status, SketchSolveStatus::FullyConstrained);
    assert_eq!(report.dof, 0);

    let profiles = extract_profiles(&doc, &report).expect("extract slot profile");
    assert_eq!(profiles.len(), 1);
    assert!(profiles[0].profile.holes.is_empty());
    let curves = &profiles[0].profile.outer.curves;
    assert_eq!(curves.len(), 4);
    let line_count = curves
        .iter()
        .filter(|c| matches!(c, ProfileCurve2D::Line { .. }))
        .count();
    let arc_count = curves
        .iter()
        .filter(|c| matches!(c, ProfileCurve2D::Arc { .. }))
        .count();
    assert_eq!(line_count, 2);
    assert_eq!(arc_count, 2);

    let expected_area = 30.0 * 20.0 + PI * 100.0;
    assert!((profiles[0].area_mm2 - expected_area).abs() < 1e-2);
}

#[test]
fn test_polygon_macro_and_schema() {
    let mut doc = SketchDoc::default();
    doc.expand_macro(&SketchMacro::Polygon {
        cx: 10.0,
        cy: 5.0,
        radius: DimValue::Param("R".to_string()),
        sides: 6,
        rotation_deg: 0.0,
        construction: false,
    });

    let params = HashMap::from([("R".to_string(), 20.0)]);
    let report = SlvsSketchSolver.solve(&doc, &params);
    assert_eq!(report.status, SketchSolveStatus::FullyConstrained);
    assert_eq!(report.dof, 0);

    let profiles = extract_profiles(&doc, &report).expect("extract hexagon profile");
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].profile.outer.curves.len(), 6);
    let expected_area = 3.0 * 3.0_f64.sqrt() * 0.5 * 20.0 * 20.0;
    assert!((profiles[0].area_mm2 - expected_area).abs() < 1e-2);

    let doc_schema = schemars::schema_for!(SketchDoc);
    let prof_schema = schemars::schema_for!(ExtractedProfile);
    assert!(serde_json::to_string(&doc_schema).is_ok());
    assert!(serde_json::to_string(&prof_schema).is_ok());
}

#[test]
fn test_arc_arc_and_arc_circle_tangent_and_cw_arc() {
    // Test arc-arc tangent, arc-circle tangent, PointOnEntity(on Arc), and ccw=false Arc
    let doc = SketchDoc {
        entities: vec![
            pt(1, 0.0, 0.0),   // a1 center
            pt(2, 10.0, 0.0),  // a1 start
            pt(3, 0.0, 10.0),  // a1 end / a2 start
            pt(4, 2.0, 21.0),  // a2 center (perturbed; tangent + equal -> (0, 20))
            pt(5, -8.0, 22.0), // a2 end (perturbed; horizontal + arc -> (-10, 20))
            pt(6, 20.0, 2.0),  // c1 center tangent to a1 externally (r_c1 = 8 -> (18, 0))
            pt(7, 7.0, 7.0),   // point on a1
            SketchEntity::Arc {
                id: EntityId(10),
                center: EntityId(1),
                start: EntityId(2),
                end: EntityId(3),
                ccw: true,
                construction: false,
            },
            SketchEntity::Arc {
                id: EntityId(11),
                center: EntityId(4),
                start: EntityId(3),
                end: EntityId(5),
                ccw: false, // CW from (0,10) to (-10,20) around (0,20)
                construction: false,
            },
            SketchEntity::Circle {
                id: EntityId(12),
                center: EntityId(6),
                radius: 5.0,
                construction: false,
            },
        ],
        constraints: vec![
            SketchConstraint::FixPoint {
                id: ConstraintId(1),
                point: EntityId(1),
            },
            SketchConstraint::Horizontal {
                id: ConstraintId(2),
                p1: EntityId(1),
                p2: EntityId(2),
            },
            SketchConstraint::Vertical {
                id: ConstraintId(3),
                p1: EntityId(1),
                p2: EntityId(3),
            },
            SketchConstraint::Radius {
                id: ConstraintId(4),
                circle: EntityId(10),
                value: DimValue::Literal(10.0),
            },
            // a2: tangent to a1 at pt(3), radius 10, end pt(5) horizontal to center pt(4)
            SketchConstraint::Tangent {
                id: ConstraintId(5),
                e1: EntityId(10),
                e2: EntityId(11),
            },
            SketchConstraint::Equal {
                id: ConstraintId(6),
                e1: EntityId(10),
                e2: EntityId(11),
            },
            SketchConstraint::Horizontal {
                id: ConstraintId(7),
                p1: EntityId(4),
                p2: EntityId(5),
            },
            // c1: horizontal to a1 center, radius 8, tangent to a1 -> center at (18, 0)
            SketchConstraint::Horizontal {
                id: ConstraintId(9),
                p1: EntityId(1),
                p2: EntityId(6),
            },
            SketchConstraint::Radius {
                id: ConstraintId(10),
                circle: EntityId(12),
                value: DimValue::Literal(8.0),
            },
            SketchConstraint::Tangent {
                id: ConstraintId(11),
                e1: EntityId(10),
                e2: EntityId(12),
            },
            // PointOnEntity(pt7 on a1) at x = 6 -> y = 8
            SketchConstraint::PointOnEntity {
                id: ConstraintId(12),
                point: EntityId(7),
                entity: EntityId(10),
            },
            SketchConstraint::DistanceX {
                id: ConstraintId(13),
                p1: EntityId(1),
                p2: EntityId(7),
                value: DimValue::Literal(6.0),
            },
        ],
    };

    let rep = SlvsSketchSolver.solve_default(&doc);
    assert_eq!(rep.status, SketchSolveStatus::FullyConstrained, "{rep:?}");
    assert_eq!(rep.dof, 0);
    let p4 = rep.solved_points[&EntityId(4)];
    assert!(p4[0].abs() < 1e-5 && (p4[1] - 20.0).abs() < 1e-5);
    let p5 = rep.solved_points[&EntityId(5)];
    assert!((p5[0] + 10.0).abs() < 1e-5 && (p5[1] - 20.0).abs() < 1e-5);
    let p6 = rep.solved_points[&EntityId(6)];
    assert!((p6[0] - 18.0).abs() < 1e-5 && p6[1].abs() < 1e-5);
    let p7 = rep.solved_points[&EntityId(7)];
    assert!((p7[0] - 6.0).abs() < 1e-5 && (p7[1] - 8.0).abs() < 1e-5);
    assert!((rep.solved_radii[&EntityId(11)] - 10.0).abs() < 1e-5);
}

#[test]
fn test_dcel_filaments_overhang_venn_circles_and_three_level_nesting() {
    // 1. Overhanging line dividing rectangle + dangling filament + 3-level nested island
    let mut doc = SketchDoc::default();
    doc.expand_macro(&SketchMacro::RectangleCorner {
        x0: 0.0,
        y0: 0.0,
        width: DimValue::Literal(40.0),
        height: DimValue::Literal(40.0),
        construction: false,
    });
    // Overhanging vertical line at x=20 from y=-10 to y=50 (overhangs become degree-1 filaments)
    doc.entities.extend([
        pt(100, 20.0, -10.0),
        pt(101, 20.0, 50.0),
        line(102, 100, 101),
        // Dangling filament inside right half from (30,20) to (35,25)
        pt(103, 30.0, 20.0),
        pt(104, 35.0, 25.0),
        line(105, 103, 104),
    ]);
    doc.constraints.extend([
        SketchConstraint::FixPoint {
            id: ConstraintId(100),
            point: EntityId(100),
        },
        SketchConstraint::FixPoint {
            id: ConstraintId(101),
            point: EntityId(101),
        },
        SketchConstraint::FixPoint {
            id: ConstraintId(102),
            point: EntityId(103),
        },
        SketchConstraint::FixPoint {
            id: ConstraintId(103),
            point: EntityId(104),
        },
    ]);

    // 2. Three-level nesting: outer square [100..140]x[0..40] (1600)
    //    -> hole [105..135]x[5..35] (900)
    //    -> island circle center (120, 20) radius 5 (pi*25)
    doc.expand_macro(&SketchMacro::RectangleCorner {
        x0: 100.0,
        y0: 0.0,
        width: DimValue::Literal(40.0),
        height: DimValue::Literal(40.0),
        construction: false,
    });
    doc.expand_macro(&SketchMacro::RectangleCorner {
        x0: 105.0,
        y0: 5.0,
        width: DimValue::Literal(30.0),
        height: DimValue::Literal(30.0),
        construction: false,
    });
    doc.entities.extend([
        pt(200, 120.0, 20.0),
        SketchEntity::Circle {
            id: EntityId(201),
            center: EntityId(200),
            radius: 5.0,
            construction: false,
        },
    ]);
    doc.constraints.extend([
        SketchConstraint::FixPoint {
            id: ConstraintId(200),
            point: EntityId(200),
        },
        SketchConstraint::Radius {
            id: ConstraintId(201),
            circle: EntityId(201),
            value: DimValue::Literal(5.0),
        },
    ]);

    let rep = SlvsSketchSolver.solve_default(&doc);
    assert_eq!(rep.status, SketchSolveStatus::FullyConstrained);
    let profiles = extract_profiles(&doc, &rep).expect("extract arrangement");
    // Expect 4 profiles:
    // - [0]: left half (800)
    // - [1]: right half (800)
    // - [2]: 1600 - 900 = 700 (with 1 hole)
    // - [3]: pi * 25 ~= 78.5398 (island inside hole)
    assert_eq!(profiles.len(), 4);
    assert!((profiles[0].area_mm2 - 800.0).abs() < 1e-2);
    assert!((profiles[1].area_mm2 - 800.0).abs() < 1e-2);
    assert!((profiles[2].area_mm2 - 700.0).abs() < 1e-2);
    assert_eq!(profiles[2].profile.holes.len(), 1);
    assert!((profiles[3].area_mm2 - PI * 25.0).abs() < 1e-2);
    assert!(profiles[3].profile.holes.is_empty());

    // 3. Overlapping circles (Venn diagram: two R=10 circles at (0,0) and (10,0)) -> 3 faces
    let doc_venn = SketchDoc {
        entities: vec![
            pt(1, 0.0, 0.0),
            pt(2, 10.0, 0.0),
            SketchEntity::Circle {
                id: EntityId(3),
                center: EntityId(1),
                radius: 10.0,
                construction: false,
            },
            SketchEntity::Circle {
                id: EntityId(4),
                center: EntityId(2),
                radius: 10.0,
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
            SketchConstraint::Radius {
                id: ConstraintId(3),
                circle: EntityId(3),
                value: DimValue::Literal(10.0),
            },
            SketchConstraint::Radius {
                id: ConstraintId(4),
                circle: EntityId(4),
                value: DimValue::Literal(10.0),
            },
        ],
    };
    let rep_venn = SlvsSketchSolver.solve_default(&doc_venn);
    assert_eq!(rep_venn.status, SketchSolveStatus::FullyConstrained);
    let venn_profiles = extract_profiles(&doc_venn, &rep_venn).expect("extract venn");
    assert_eq!(venn_profiles.len(), 3);
    // Exact lens area for 2 circles of R=10 separated by d=10: 2*100*(pi/3) - 100*sqrt(3)/2
    let lens_area = 2.0 * 100.0 * (PI / 3.0) - 50.0 * 3.0_f64.sqrt();
    let crescent_area = PI * 100.0 - lens_area;
    assert!((venn_profiles[0].area_mm2 - crescent_area).abs() < 1e-2);
    assert!((venn_profiles[1].area_mm2 - crescent_area).abs() < 1e-2);
    assert!((venn_profiles[2].area_mm2 - lens_area).abs() < 1e-2);
}

#[test]
fn test_angled_slot_rotated_pentagon_and_signed_distances() {
    let mut doc = SketchDoc::default();
    doc.expand_macro(&SketchMacro::SlotStraight {
        x0: 0.0,
        y0: 0.0,
        x1: 20.0,
        y1: 20.0,
        radius: DimValue::Param("R".to_string()),
        construction: false,
    });
    doc.expand_macro(&SketchMacro::Polygon {
        cx: 80.0,
        cy: 0.0,
        radius: DimValue::Literal(15.0),
        sides: 5,
        rotation_deg: 18.0,
        construction: false,
    });

    let params = HashMap::from([("R".to_string(), 6.0)]);
    let rep = SlvsSketchSolver.solve(&doc, &params);
    assert_eq!(rep.status, SketchSolveStatus::FullyConstrained);
    assert_eq!(rep.dof, 0);

    let profiles = extract_profiles(&doc, &rep).expect("extract angled slot and pentagon");
    assert_eq!(profiles.len(), 2);
    let slot_area = 20.0 * 2.0_f64.sqrt() * 12.0 + PI * 36.0;
    let pent_area = 2.5 * 15.0 * 15.0 * (2.0 * PI / 5.0).sin();
    let areas: Vec<f64> = profiles.iter().map(|p| p.area_mm2).collect();
    assert!((areas[0] - pent_area.max(slot_area)).abs() < 1e-2);
    assert!((areas[1] - pent_area.min(slot_area)).abs() < 1e-2);

    // Negative DistanceX / DistanceY
    let doc_neg = SketchDoc {
        entities: vec![pt(1, 10.0, 10.0), pt(2, 5.0, 2.0)],
        constraints: vec![
            SketchConstraint::FixPoint {
                id: ConstraintId(1),
                point: EntityId(1),
            },
            SketchConstraint::DistanceX {
                id: ConstraintId(2),
                p1: EntityId(1),
                p2: EntityId(2),
                value: DimValue::Literal(-4.0),
            },
            SketchConstraint::DistanceY {
                id: ConstraintId(3),
                p1: EntityId(1),
                p2: EntityId(2),
                value: DimValue::Literal(-7.0),
            },
        ],
    };
    let rep_neg = SlvsSketchSolver.solve_default(&doc_neg);
    assert_eq!(rep_neg.status, SketchSolveStatus::FullyConstrained);
    assert_eq!(rep_neg.dof, 0);
    let p2 = rep_neg.solved_points[&EntityId(2)];
    assert!((p2[0] - 6.0).abs() < 1e-5 && (p2[1] - 3.0).abs() < 1e-5);
}

#[test]
fn test_cw_arc_notch_and_chord_split_circle() {
    // 1. 20x20 square with a CW concave quarter-circle notch of R=5 at top-right (20, 20)
    let doc_notch = SketchDoc {
        entities: vec![
            pt(1, 0.0, 0.0),
            pt(2, 20.0, 0.0),
            pt(3, 20.0, 15.0),
            pt(4, 15.0, 20.0),
            pt(5, 0.0, 20.0),
            pt(6, 20.0, 20.0), // notch arc center
            line(10, 1, 2),
            line(11, 2, 3),
            SketchEntity::Arc {
                id: EntityId(12),
                center: EntityId(6),
                start: EntityId(3),
                end: EntityId(4),
                ccw: false,
                construction: false,
            },
            line(13, 4, 5),
            line(14, 5, 1),
        ],
        constraints: vec![
            SketchConstraint::FixPoint {
                id: ConstraintId(1),
                point: EntityId(1),
            },
            SketchConstraint::FixPoint {
                id: ConstraintId(2),
                point: EntityId(6),
            },
            SketchConstraint::Horizontal {
                id: ConstraintId(3),
                p1: EntityId(1),
                p2: EntityId(2),
            },
            SketchConstraint::Vertical {
                id: ConstraintId(4),
                p1: EntityId(2),
                p2: EntityId(3),
            },
            SketchConstraint::DistanceX {
                id: ConstraintId(5),
                p1: EntityId(1),
                p2: EntityId(2),
                value: DimValue::Literal(20.0),
            },
            SketchConstraint::Horizontal {
                id: ConstraintId(7),
                p1: EntityId(4),
                p2: EntityId(6),
            },
            SketchConstraint::Radius {
                id: ConstraintId(8),
                circle: EntityId(12),
                value: DimValue::Literal(5.0),
            },
            SketchConstraint::Horizontal {
                id: ConstraintId(9),
                p1: EntityId(4),
                p2: EntityId(5),
            },
            SketchConstraint::Vertical {
                id: ConstraintId(10),
                p1: EntityId(5),
                p2: EntityId(1),
            },
        ],
    };
    let rep_notch = SlvsSketchSolver.solve_default(&doc_notch);
    assert_eq!(rep_notch.status, SketchSolveStatus::FullyConstrained);
    assert_eq!(rep_notch.dof, 0);
    let notch_profiles = extract_profiles(&doc_notch, &rep_notch).expect("extract notch");
    assert_eq!(notch_profiles.len(), 1);
    let expected_notch_area = 400.0 - 0.25 * PI * 25.0;
    assert!((notch_profiles[0].area_mm2 - expected_notch_area).abs() < 1e-2);

    // 2. Circle R=10 at (0,0) cut in half by a horizontal chord from (-15, 0) to (15, 0)
    let doc_chord = SketchDoc {
        entities: vec![
            pt(1, 0.0, 0.0),
            pt(2, -15.0, 0.0),
            pt(3, 15.0, 0.0),
            SketchEntity::Circle {
                id: EntityId(4),
                center: EntityId(1),
                radius: 10.0,
                construction: false,
            },
            line(5, 2, 3),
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
            SketchConstraint::FixPoint {
                id: ConstraintId(3),
                point: EntityId(3),
            },
            SketchConstraint::Radius {
                id: ConstraintId(4),
                circle: EntityId(4),
                value: DimValue::Literal(10.0),
            },
        ],
    };
    let rep_chord = SlvsSketchSolver.solve_default(&doc_chord);
    assert_eq!(rep_chord.status, SketchSolveStatus::FullyConstrained);
    let chord_profiles = extract_profiles(&doc_chord, &rep_chord).expect("extract chord halves");
    assert_eq!(chord_profiles.len(), 2);
    let half_area = 0.5 * PI * 100.0;
    assert!((chord_profiles[0].area_mm2 - half_area).abs() < 1e-2);
    assert!((chord_profiles[1].area_mm2 - half_area).abs() < 1e-2);
}

#[test]
fn test_dcel_degree3_plus_x_tangent_junction_wraparound() {
    // Degree-3 tangent junction at (0, 0) along +X (0 / 2*pi):
    // - Arc 11: R=200 curving down (ccw=false, out_angle=0.0, kappa=-1/200)
    // - Line 10: (0,0) -> (200, -1e-5) (out_angle=TAU-5e-8, kappa=0.0)
    // - Arc 12: R=200 curving up (ccw=true, out_angle=0.0, kappa=+1/200)
    let doc_deg3 = SketchDoc {
        entities: vec![
            pt(1, 0.0, 0.0),
            pt(2, 200.0, -1e-5),
            pt(3, 0.0, -200.0),
            pt(4, 200.0, -200.0),
            pt(5, 0.0, 200.0),
            pt(6, 200.0, 200.0),
            line(10, 1, 2),
            SketchEntity::Arc {
                id: EntityId(11),
                center: EntityId(3),
                start: EntityId(1),
                end: EntityId(4),
                ccw: false,
                construction: false,
            },
            SketchEntity::Arc {
                id: EntityId(12),
                center: EntityId(5),
                start: EntityId(1),
                end: EntityId(6),
                ccw: true,
                construction: false,
            },
            line(13, 4, 2),
            line(14, 2, 6),
        ],
        constraints: vec![
            SketchConstraint::FixPoint {
                id: ConstraintId(1),
                point: EntityId(1),
            },
            SketchConstraint::FixPoint {
                id: ConstraintId(2),
                point: EntityId(3),
            },
            SketchConstraint::FixPoint {
                id: ConstraintId(3),
                point: EntityId(5),
            },
            SketchConstraint::DistanceX {
                id: ConstraintId(4),
                p1: EntityId(1),
                p2: EntityId(2),
                value: DimValue::Literal(200.0),
            },
            SketchConstraint::DistanceY {
                id: ConstraintId(5),
                p1: EntityId(1),
                p2: EntityId(2),
                value: DimValue::Literal(-1e-5),
            },
            SketchConstraint::Horizontal {
                id: ConstraintId(6),
                p1: EntityId(3),
                p2: EntityId(4),
            },
            SketchConstraint::Horizontal {
                id: ConstraintId(7),
                p1: EntityId(5),
                p2: EntityId(6),
            },
        ],
    };

    let rep_deg3 = SlvsSketchSolver.solve_default(&doc_deg3);
    assert_eq!(
        rep_deg3.status,
        SketchSolveStatus::FullyConstrained,
        "{rep_deg3:?}"
    );
    assert_eq!(rep_deg3.dof, 0);

    let profiles_deg3 =
        extract_profiles(&doc_deg3, &rep_deg3).expect("extract degree-3 +X tangent");
    assert_eq!(profiles_deg3.len(), 2, "expected 2 minimal spandrel faces");
    let spandrel_base = 200.0 * 200.0 - 0.25 * PI * 200.0 * 200.0;
    let delta_tri = 0.5 * 200.0 * 1e-5;
    assert!((profiles_deg3[0].area_mm2 - (spandrel_base + delta_tri)).abs() < 1e-3);
    assert!((profiles_deg3[1].area_mm2 - (spandrel_base - delta_tri)).abs() < 1e-3);
    for p in &profiles_deg3 {
        assert!(p.profile.holes.is_empty());
        assert_eq!(p.profile.outer.curves.len(), 3);
    }
}

#[test]
fn test_dcel_degree6_plus_x_tangent_junction_mixed_curvature_and_transverse() {
    // Degree-6 junction at (0, 0) combining 4 +X tangent curves across 0/2*pi
    // (kappa = -1/200, 0, +1/400, +1/200) and 2 transverse vertical edges (pi/2, 3*pi/2).
    let y_shallow = 400.0 - 200.0 * 3.0_f64.sqrt();
    let doc_deg6 = SketchDoc {
        entities: vec![
            pt(1, 0.0, 0.0),
            pt(2, 200.0, -1e-5),
            pt(3, 0.0, -200.0),
            pt(4, 200.0, -200.0),
            pt(5, 0.0, 200.0),
            pt(6, 200.0, 200.0),
            pt(7, 0.0, 400.0),
            pt(8, 200.0, y_shallow),
            line(10, 1, 2),
            SketchEntity::Arc {
                id: EntityId(11),
                center: EntityId(3),
                start: EntityId(1),
                end: EntityId(4),
                ccw: false,
                construction: false,
            },
            SketchEntity::Arc {
                id: EntityId(12),
                center: EntityId(7),
                start: EntityId(1),
                end: EntityId(8),
                ccw: true,
                construction: false,
            },
            SketchEntity::Arc {
                id: EntityId(13),
                center: EntityId(5),
                start: EntityId(1),
                end: EntityId(6),
                ccw: true,
                construction: false,
            },
            line(14, 3, 1),
            line(15, 1, 5),
            line(16, 4, 2),
            line(17, 2, 8),
            line(18, 8, 6),
            line(19, 6, 5),
            line(20, 3, 4),
        ],
        constraints: vec![
            SketchConstraint::FixPoint {
                id: ConstraintId(1),
                point: EntityId(1),
            },
            SketchConstraint::FixPoint {
                id: ConstraintId(2),
                point: EntityId(3),
            },
            SketchConstraint::FixPoint {
                id: ConstraintId(3),
                point: EntityId(5),
            },
            SketchConstraint::FixPoint {
                id: ConstraintId(4),
                point: EntityId(7),
            },
            SketchConstraint::DistanceX {
                id: ConstraintId(5),
                p1: EntityId(1),
                p2: EntityId(2),
                value: DimValue::Literal(200.0),
            },
            SketchConstraint::DistanceY {
                id: ConstraintId(6),
                p1: EntityId(1),
                p2: EntityId(2),
                value: DimValue::Literal(-1e-5),
            },
            SketchConstraint::Horizontal {
                id: ConstraintId(7),
                p1: EntityId(3),
                p2: EntityId(4),
            },
            SketchConstraint::Horizontal {
                id: ConstraintId(8),
                p1: EntityId(5),
                p2: EntityId(6),
            },
            SketchConstraint::Vertical {
                id: ConstraintId(9),
                p1: EntityId(2),
                p2: EntityId(8),
            },
        ],
    };

    let rep_deg6 = SlvsSketchSolver.solve_default(&doc_deg6);
    assert_eq!(
        rep_deg6.status,
        SketchSolveStatus::FullyConstrained,
        "{rep_deg6:?}"
    );
    assert_eq!(rep_deg6.dof, 0);

    let profiles_deg6 =
        extract_profiles(&doc_deg6, &rep_deg6).expect("extract degree-6 +X tangent");
    assert_eq!(
        profiles_deg6.len(),
        5,
        "expected 5 partitioned faces in [0,200]x[-200,200]"
    );
    let spandrel_base = 200.0 * 200.0 - 0.25 * PI * 200.0 * 200.0;
    let delta_tri = 0.5 * 200.0 * 1e-5;
    let quarter_200 = 0.25 * PI * 200.0 * 200.0;
    let shallow_area = 80_000.0 - 20_000.0 * 3.0_f64.sqrt() - (40_000.0 / 3.0) * PI;
    let expected_deg6 = [
        quarter_200,
        quarter_200,
        spandrel_base - delta_tri,
        spandrel_base - shallow_area,
        shallow_area + delta_tri,
    ];
    for (p, &exp) in profiles_deg6.iter().zip(&expected_deg6) {
        assert!(
            (p.area_mm2 - exp).abs() < 1e-2,
            "expected area {exp:.4}, got {:.4}",
            p.area_mm2
        );
    }
}

#[test]
fn test_dcel_nontransitive_7e8_spacing_tangent_junction() {
    // Degree-4 junction at (0, 0) with 3 outgoing edges spaced by 7e-8 rad (0.0, 7e-8, 1.4e-7)
    // and strictly decreasing curvatures (+1/100, +1/200, 0.0) plus a vertical edge at 3*pi/2.
    // Under naive pairwise tolerance comparison, the 3 tangent edges form a non-transitive cycle
    // and mis-order relative to the transverse 3*pi/2 edge.
    let theta_mid = 7e-8_f64;
    let cx_mid = -200.0 * theta_mid.sin();
    let cy_mid = 200.0 * theta_mid.cos();
    let y_mid_end = cy_mid - (200.0_f64 * 200.0 - (100.0 - cx_mid).powi(2)).sqrt();
    let doc_nontrans = SketchDoc {
        entities: vec![
            pt(1, 0.0, 0.0),
            pt(2, 100.0, 1.4e-5),
            pt(3, cx_mid, cy_mid),
            pt(4, 100.0, y_mid_end),
            pt(5, 0.0, 100.0),
            pt(6, 100.0, 100.0),
            pt(7, 0.0, -50.0),
            pt(8, 100.0, -50.0),
            SketchEntity::Arc {
                id: EntityId(12),
                center: EntityId(5),
                start: EntityId(1),
                end: EntityId(6),
                ccw: true,
                construction: false,
            },
            line(10, 1, 2),
            SketchEntity::Arc {
                id: EntityId(11),
                center: EntityId(3),
                start: EntityId(1),
                end: EntityId(4),
                ccw: true,
                construction: false,
            },
            line(13, 2, 4),
            line(14, 4, 6),
            line(15, 7, 1),
            line(16, 7, 8),
            line(17, 8, 2),
        ],
        constraints: vec![
            SketchConstraint::FixPoint {
                id: ConstraintId(1),
                point: EntityId(1),
            },
            SketchConstraint::FixPoint {
                id: ConstraintId(2),
                point: EntityId(3),
            },
            SketchConstraint::FixPoint {
                id: ConstraintId(3),
                point: EntityId(5),
            },
            SketchConstraint::FixPoint {
                id: ConstraintId(8),
                point: EntityId(7),
            },
            SketchConstraint::FixPoint {
                id: ConstraintId(9),
                point: EntityId(8),
            },
            SketchConstraint::DistanceX {
                id: ConstraintId(4),
                p1: EntityId(1),
                p2: EntityId(2),
                value: DimValue::Literal(100.0),
            },
            SketchConstraint::DistanceY {
                id: ConstraintId(5),
                p1: EntityId(1),
                p2: EntityId(2),
                value: DimValue::Literal(1.4e-5),
            },
            SketchConstraint::Vertical {
                id: ConstraintId(6),
                p1: EntityId(2),
                p2: EntityId(4),
            },
            SketchConstraint::Horizontal {
                id: ConstraintId(7),
                p1: EntityId(5),
                p2: EntityId(6),
            },
        ],
    };

    let rep_nontrans = SlvsSketchSolver.solve_default(&doc_nontrans);
    assert_eq!(
        rep_nontrans.status,
        SketchSolveStatus::FullyConstrained,
        "{rep_nontrans:?}"
    );
    assert_eq!(rep_nontrans.dof, 0);

    let profiles_nontrans =
        extract_profiles(&doc_nontrans, &rep_nontrans).expect("extract 7e-8 spaced junction");
    assert_eq!(profiles_nontrans.len(), 3, "expected 3 minimal faces");
    let area_under_r100 = 100.0 * 100.0 - 0.25 * PI * 100.0 * 100.0;
    let a_start = (-cy_mid).atan2(-cx_mid);
    let a_end = (y_mid_end - cy_mid).atan2(100.0 - cx_mid);
    let sweep = (a_end - a_start).rem_euclid(TAU);
    let area_under_r200 =
        0.5 * (100.0 * y_mid_end - 200.0 * 200.0 * (sweep - sweep.sin())) - 0.5 * 100.0 * 1.4e-5;
    let upper_spandrel = (area_under_r100 - 0.5 * 100.0 * 1.4e-5) - area_under_r200;
    let bottom_box = 100.0 * 50.0 + 0.5 * 100.0 * 1.4e-5;
    let expected = [bottom_box, upper_spandrel, area_under_r200];
    for (p, &exp) in profiles_nontrans.iter().zip(&expected) {
        assert!(
            (p.area_mm2 - exp).abs() < 1e-2,
            "got {:.4} vs {:.4}",
            p.area_mm2,
            exp
        );
    }
}
