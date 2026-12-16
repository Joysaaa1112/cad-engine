use cad_sketch::{
    ConstraintId, DimValue, EntityId, SketchConstraint, SketchDoc, SketchEntity, SketchSolveStatus,
    SketchSolver, SlvsSketchSolver,
};

fn build_rect_doc(w: f64, h: f64) -> SketchDoc {
    SketchDoc {
        entities: vec![
            SketchEntity::Point {
                id: EntityId(1),
                x: 0.0,
                y: 0.0,
                construction: false,
            },
            SketchEntity::Point {
                id: EntityId(2),
                x: w * 0.8,
                y: 1.0,
                construction: false,
            },
            SketchEntity::Point {
                id: EntityId(3),
                x: w * 0.9,
                y: h * 0.8,
                construction: false,
            },
            SketchEntity::Point {
                id: EntityId(4),
                x: 1.0,
                y: h * 0.9,
                construction: false,
            },
            SketchEntity::Line {
                id: EntityId(5),
                start: EntityId(1),
                end: EntityId(2),
                construction: false,
            },
            SketchEntity::Line {
                id: EntityId(6),
                start: EntityId(2),
                end: EntityId(3),
                construction: false,
            },
            SketchEntity::Line {
                id: EntityId(7),
                start: EntityId(3),
                end: EntityId(4),
                construction: false,
            },
            SketchEntity::Line {
                id: EntityId(8),
                start: EntityId(4),
                end: EntityId(1),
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
                p1: EntityId(2),
                p2: EntityId(3),
            },
            SketchConstraint::Horizontal {
                id: ConstraintId(4),
                p1: EntityId(3),
                p2: EntityId(4),
            },
            SketchConstraint::Vertical {
                id: ConstraintId(5),
                p1: EntityId(4),
                p2: EntityId(1),
            },
            SketchConstraint::Distance {
                id: ConstraintId(6),
                p1: EntityId(1),
                p2: EntityId(2),
                value: DimValue::Literal(w),
            },
            SketchConstraint::Distance {
                id: ConstraintId(7),
                p1: EntityId(2),
                p2: EntityId(3),
                value: DimValue::Literal(h),
            },
        ],
    }
}

#[test]
fn test_constrained_rectangle_solves_to_zero_dof() {
    // Helper `build_rect_doc(w, h)` creates EntityId(1..=4) in CCW order starting at (0,0),
    // fixes EntityId(1) at (0,0), constrains bottom/top Horizontal, left/right Vertical,
    // Distance(p1=1, p2=2, w), Distance(p1=2, p2=3, h) -> EntityId(3) is top-right (w, h).
    let doc = build_rect_doc(40.0, 25.0);
    let report = SlvsSketchSolver.solve_default(&doc);
    assert_eq!(report.status, SketchSolveStatus::FullyConstrained);
    assert_eq!(report.dof, 0);
    let p2 = report.solved_points[&EntityId(3)];
    assert!((p2[0] - 40.0).abs() < 1e-5 && (p2[1] - 25.0).abs() < 1e-5);
}

#[test]
fn test_underconstrained_line_reports_positive_dof() {
    let doc = SketchDoc {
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
                y: 5.0,
                construction: false,
            },
            SketchEntity::Line {
                id: EntityId(3),
                start: EntityId(1),
                end: EntityId(2),
                construction: false,
            },
        ],
        constraints: vec![SketchConstraint::FixPoint {
            id: ConstraintId(1),
            point: EntityId(1),
        }],
    };
    let report = SlvsSketchSolver.solve_default(&doc);
    assert_eq!(report.status, SketchSolveStatus::UnderConstrained);
    assert_eq!(report.dof, 2);
}

#[test]
fn test_conflicting_constraints_return_inconsistent_with_ids() {
    let doc = SketchDoc {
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
            SketchConstraint::Horizontal {
                id: ConstraintId(2),
                p1: EntityId(1),
                p2: EntityId(2),
            },
            SketchConstraint::Distance {
                id: ConstraintId(3),
                p1: EntityId(1),
                p2: EntityId(2),
                value: DimValue::Literal(10.0),
            },
            SketchConstraint::Distance {
                id: ConstraintId(4),
                p1: EntityId(1),
                p2: EntityId(2),
                value: DimValue::Literal(25.0),
            },
        ],
    };
    let report = SlvsSketchSolver.solve_default(&doc);
    assert!(matches!(
        report.status,
        SketchSolveStatus::Inconsistent | SketchSolveStatus::OverConstrained
    ));
    assert!(!report.conflicting_constraints.is_empty());
}
