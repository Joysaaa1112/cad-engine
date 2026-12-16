use std::collections::{HashMap, HashSet};

use cad_types::LINEAR_TOLERANCE_MM;
use slvs::constraint::{
    Diameter, Horizontal, PointsCoincident, PtPtDistance, Vertical, WhereDragged,
};
use slvs::entity::{Circle, Distance, EntityHandle, LineSegment, Normal, Point, Workplane};
use slvs::group::Group;
use slvs::system::{FailReason, SolveResult};
use slvs::utils::make_quaternion;
use slvs::System;

use crate::model::{ConstraintId, EntityId, SketchConstraint, SketchDoc, SketchEntity};
use crate::solver::{SketchSolveReport, SketchSolveStatus, SketchSolver};

/// 2D parametric sketch constraint solver backed by `libslvs` (SolveSpace).
#[derive(Debug, Clone, Copy, Default)]
pub struct SlvsSketchSolver;

impl SketchSolver for SlvsSketchSolver {
    fn solve(&self, sketch: &SketchDoc) -> SketchSolveReport {
        match solve_with_slvs(sketch) {
            Ok(report) => report,
            Err(conflicting_constraints) => SketchSolveReport {
                status: SketchSolveStatus::Failed,
                dof: 0,
                conflicting_constraints,
                solved_points: HashMap::new(),
            },
        }
    }
}

fn solve_with_slvs(sketch: &SketchDoc) -> Result<SketchSolveReport, Vec<ConstraintId>> {
    let mut sys = System::new();
    let (workplane, g2) = init_xy_workplane(&mut sys)?;

    let mut seen_entities = HashSet::new();
    let mut points = HashMap::new();
    let mut circles = HashMap::new();

    for entity in &sketch.entities {
        if let SketchEntity::Point { id, x, y } = *entity {
            if !seen_entities.insert(id) || !x.is_finite() || !y.is_finite() {
                return Err(Vec::new());
            }
            let handle = sys
                .sketch(Point::new_on_workplane(g2, workplane, [x, y]))
                .map_err(|_| Vec::new())?;
            points.insert(id, handle);
        }
    }

    let mut workplane_normal: Option<EntityHandle<Normal>> = None;

    for entity in &sketch.entities {
        match *entity {
            SketchEntity::Point { .. } => {}
            SketchEntity::Line { id, start, end } => {
                if !seen_entities.insert(id) {
                    return Err(Vec::new());
                }
                let p_start = points.get(&start).copied().ok_or_else(Vec::new)?;
                let p_end = points.get(&end).copied().ok_or_else(Vec::new)?;
                sys.sketch(LineSegment::new(g2, p_start, p_end))
                    .map_err(|_| Vec::new())?;
            }
            SketchEntity::Circle { id, center, radius } => {
                if !seen_entities.insert(id) || !is_valid_positive_dim(radius) {
                    return Err(Vec::new());
                }
                let center_handle = points.get(&center).copied().ok_or_else(Vec::new)?;
                let normal_handle = match workplane_normal {
                    Some(n) => n,
                    None => {
                        let n = sys
                            .sketch(Normal::new_on_workplane(g2, workplane))
                            .map_err(|_| Vec::new())?;
                        workplane_normal = Some(n);
                        n
                    }
                };
                let radius_handle = sys
                    .sketch(Distance::new(g2, radius))
                    .map_err(|_| Vec::new())?;
                let circle_handle = sys
                    .sketch(Circle::new(g2, normal_handle, center_handle, radius_handle))
                    .map_err(|_| Vec::new())?;
                circles.insert(id, circle_handle);
            }
        }
    }

    let mut seen_constraints = HashSet::new();
    let mut constraint_ids_by_handle = HashMap::new();

    for constraint in &sketch.constraints {
        let cid = constraint_id(constraint);
        if !seen_constraints.insert(cid) {
            return Err(vec![cid]);
        }

        let slvs_h = add_constraint(&mut sys, g2, workplane, &points, &circles, constraint)
            .map_err(|()| vec![cid])?;
        constraint_ids_by_handle.insert(slvs_h, cid);
    }

    let result = sys.solve(&g2);
    let solved_points = collect_solved_points(&sys, &points);

    match result {
        SolveResult::Ok { dof } => {
            let status = if dof == 0 {
                SketchSolveStatus::FullyConstrained
            } else if dof > 0 {
                SketchSolveStatus::UnderConstrained
            } else {
                SketchSolveStatus::OverConstrained
            };
            Ok(SketchSolveReport {
                status,
                dof,
                conflicting_constraints: Vec::new(),
                solved_points,
            })
        }
        SolveResult::Fail {
            dof,
            reason,
            failed_constraints,
        } => {
            let mut seen_failed = HashSet::new();
            let mut conflicting = Vec::new();
            for handle in failed_constraints {
                if let Some(&cid) = constraint_ids_by_handle.get(&handle.handle()) {
                    if seen_failed.insert(cid) {
                        conflicting.push(cid);
                    }
                }
            }

            let status = match reason {
                FailReason::Inconsistent => SketchSolveStatus::Inconsistent,
                FailReason::DidntConverge | FailReason::TooManyUnknowns => {
                    SketchSolveStatus::Failed
                }
            };

            Ok(SketchSolveReport {
                status,
                dof,
                conflicting_constraints: conflicting,
                solved_points,
            })
        }
    }
}

fn init_xy_workplane(
    sys: &mut System,
) -> Result<(EntityHandle<Workplane>, Group), Vec<ConstraintId>> {
    let g1 = sys.add_group();
    let origin = sys
        .sketch(Point::new_in_3d(g1, [0.0, 0.0, 0.0]))
        .map_err(|_| Vec::new())?;
    let normal = sys
        .sketch(Normal::new_in_3d(
            g1,
            make_quaternion([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ))
        .map_err(|_| Vec::new())?;
    let workplane = sys
        .sketch(Workplane::new(g1, origin, normal))
        .map_err(|_| Vec::new())?;
    let g2 = sys.add_group();
    Ok((workplane, g2))
}

fn add_constraint(
    sys: &mut System,
    g2: Group,
    workplane: EntityHandle<Workplane>,
    points: &HashMap<EntityId, EntityHandle<Point>>,
    circles: &HashMap<EntityId, EntityHandle<Circle>>,
    constraint: &SketchConstraint,
) -> Result<u32, ()> {
    let get_pt = |id: EntityId| points.get(&id).copied().ok_or(());

    match *constraint {
        SketchConstraint::FixPoint { point, .. } => {
            let pt = get_pt(point)?;
            let h = sys
                .constrain(WhereDragged::new(g2, pt, Some(workplane)))
                .map_err(|_| ())?;
            Ok(h.handle)
        }
        SketchConstraint::Coincident { p1, p2, .. } => {
            let pt1 = get_pt(p1)?;
            let pt2 = get_pt(p2)?;
            let h = sys
                .constrain(PointsCoincident::new(g2, pt1, pt2, Some(workplane)))
                .map_err(|_| ())?;
            Ok(h.handle)
        }
        SketchConstraint::Horizontal { p1, p2, .. } => {
            let pt1 = get_pt(p1)?;
            let pt2 = get_pt(p2)?;
            let h = sys
                .constrain(Horizontal::from_points(g2, workplane, pt1, pt2))
                .map_err(|_| ())?;
            Ok(h.handle)
        }
        SketchConstraint::Vertical { p1, p2, .. } => {
            let pt1 = get_pt(p1)?;
            let pt2 = get_pt(p2)?;
            let h = sys
                .constrain(Vertical::from_points(g2, workplane, pt1, pt2))
                .map_err(|_| ())?;
            Ok(h.handle)
        }
        SketchConstraint::Distance { p1, p2, value, .. } => {
            if !is_valid_positive_dim(value) {
                return Err(());
            }
            let pt1 = get_pt(p1)?;
            let pt2 = get_pt(p2)?;
            let h = sys
                .constrain(PtPtDistance::new(g2, pt1, pt2, value, Some(workplane)))
                .map_err(|_| ())?;
            Ok(h.handle)
        }
        SketchConstraint::Radius { circle, value, .. } => {
            if !is_valid_positive_dim(value) {
                return Err(());
            }
            let c = circles.get(&circle).copied().ok_or(())?;
            let h = sys
                .constrain(Diameter::new(g2, c, value * 2.0))
                .map_err(|_| ())?;
            Ok(h.handle)
        }
    }
}

fn collect_solved_points(
    sys: &System,
    points: &HashMap<EntityId, EntityHandle<Point>>,
) -> HashMap<EntityId, [f64; 2]> {
    let mut solved = HashMap::with_capacity(points.len());
    for (&entity_id, handle) in points {
        if let Ok(Point::OnWorkplane { coords, .. }) = sys.entity_data(handle) {
            solved.insert(entity_id, coords);
        }
    }
    solved
}

#[inline]
fn is_valid_positive_dim(value: f64) -> bool {
    value.is_finite() && value >= LINEAR_TOLERANCE_MM
}

#[inline]
fn constraint_id(constraint: &SketchConstraint) -> ConstraintId {
    match *constraint {
        SketchConstraint::FixPoint { id, .. }
        | SketchConstraint::Coincident { id, .. }
        | SketchConstraint::Horizontal { id, .. }
        | SketchConstraint::Vertical { id, .. }
        | SketchConstraint::Distance { id, .. }
        | SketchConstraint::Radius { id, .. } => id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circle_radius_and_coincident_solve_to_zero_dof() {
        let doc = SketchDoc {
            entities: vec![
                SketchEntity::Point {
                    id: EntityId(1),
                    x: 0.0,
                    y: 0.0,
                },
                SketchEntity::Point {
                    id: EntityId(2),
                    x: 3.0,
                    y: -2.0,
                },
                SketchEntity::Circle {
                    id: EntityId(3),
                    center: EntityId(2),
                    radius: 5.0,
                },
            ],
            constraints: vec![
                SketchConstraint::FixPoint {
                    id: ConstraintId(1),
                    point: EntityId(1),
                },
                SketchConstraint::Coincident {
                    id: ConstraintId(2),
                    p1: EntityId(1),
                    p2: EntityId(2),
                },
                SketchConstraint::Radius {
                    id: ConstraintId(3),
                    circle: EntityId(3),
                    value: 12.5,
                },
            ],
        };

        let report = SlvsSketchSolver.solve(&doc);
        assert_eq!(report.status, SketchSolveStatus::FullyConstrained);
        assert_eq!(report.dof, 0);
        let center = report.solved_points[&EntityId(2)];
        assert!(center[0].abs() < 1e-5 && center[1].abs() < 1e-5);
    }

    #[test]
    fn invalid_reference_or_non_positive_dimension_returns_failed_without_panic() {
        let missing_entity_doc = SketchDoc {
            entities: vec![SketchEntity::Point {
                id: EntityId(1),
                x: 0.0,
                y: 0.0,
            }],
            constraints: vec![SketchConstraint::FixPoint {
                id: ConstraintId(9),
                point: EntityId(99),
            }],
        };
        let report = SlvsSketchSolver.solve(&missing_entity_doc);
        assert_eq!(report.status, SketchSolveStatus::Failed);
        assert_eq!(report.conflicting_constraints, vec![ConstraintId(9)]);

        let zero_distance_doc = SketchDoc {
            entities: vec![
                SketchEntity::Point {
                    id: EntityId(1),
                    x: 0.0,
                    y: 0.0,
                },
                SketchEntity::Point {
                    id: EntityId(2),
                    x: 10.0,
                    y: 0.0,
                },
            ],
            constraints: vec![SketchConstraint::Distance {
                id: ConstraintId(5),
                p1: EntityId(1),
                p2: EntityId(2),
                value: 0.0,
            }],
        };
        let report = SlvsSketchSolver.solve(&zero_distance_doc);
        assert_eq!(report.status, SketchSolveStatus::Failed);
        assert_eq!(report.conflicting_constraints, vec![ConstraintId(5)]);
    }

    #[test]
    fn trait_object_boundary_is_send_and_sync() {
        let solver: Box<dyn SketchSolver> = Box::new(SlvsSketchSolver);
        let report = solver.solve(&SketchDoc::default());
        assert_eq!(report.status, SketchSolveStatus::FullyConstrained);
        assert_eq!(report.dof, 0);
    }
}
