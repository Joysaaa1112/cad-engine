use std::collections::{HashMap, HashSet};

use cad_types::LINEAR_TOLERANCE_MM;
use slvs::constraint::{
    Angle, ArcLineTangent, AtMidpoint, CurveCurveTangent, Diameter, EqLenPtLineD, EqualLengthLines,
    EqualRadius, Horizontal, Parallel, Perpendicular, PointsCoincident, ProjPtDistance,
    PtLineDistance, PtOnCircle, PtOnLine, PtPtDistance, SymmetricLine, Vertical, WhereDragged,
};
use slvs::entity::{
    ArcOfCircle, Circle, Distance, EntityHandle, LineSegment, Normal, Point, Workplane,
};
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
    fn solve(&self, sketch: &SketchDoc, params: &HashMap<String, f64>) -> SketchSolveReport {
        match solve_with_slvs(sketch, params) {
            Ok(report) => report,
            Err(conflicting_constraints) => SketchSolveReport {
                status: SketchSolveStatus::Failed,
                dof: 0,
                conflicting_constraints,
                solved_points: HashMap::new(),
                solved_radii: HashMap::new(),
            },
        }
    }
}

#[derive(Clone, Copy)]
struct LineInfo {
    handle: EntityHandle<LineSegment>,
    start: EntityId,
    end: EntityId,
}

#[derive(Clone, Copy)]
struct CircleInfo {
    handle: EntityHandle<Circle>,
    center: EntityId,
    dist: EntityHandle<Distance>,
    init_radius: f64,
}

#[derive(Clone, Copy)]
struct ArcInfo {
    handle: EntityHandle<ArcOfCircle>,
    center: EntityId,
    start: EntityId,
    end: EntityId,
    ccw: bool,
    init_radius: f64,
}

enum CurveEntity {
    Line(LineInfo),
    Circle(CircleInfo),
    Arc(ArcInfo),
}

enum ArcLike {
    Circle(CircleInfo),
    Arc(ArcInfo),
}

impl ArcLike {
    fn center(&self) -> EntityId {
        match *self {
            Self::Circle(c) => c.center,
            Self::Arc(a) => a.center,
        }
    }

    fn init_radius(&self) -> f64 {
        match *self {
            Self::Circle(c) => c.init_radius,
            Self::Arc(a) => a.init_radius,
        }
    }
}

struct SlvsContext {
    workplane: EntityHandle<Workplane>,
    g2: Group,
    x_axis: EntityHandle<LineSegment>,
    y_axis: EntityHandle<LineSegment>,
    points: HashMap<EntityId, EntityHandle<Point>>,
    point_coords: HashMap<EntityId, [f64; 2]>,
    lines: HashMap<EntityId, LineInfo>,
    circles: HashMap<EntityId, CircleInfo>,
    arcs: HashMap<EntityId, ArcInfo>,
    coincident_pairs: HashSet<(EntityId, EntityId)>,
    point_on_line_pairs: HashSet<(EntityId, EntityId)>,
}

impl SlvsContext {
    fn get_pt(&self, id: EntityId) -> Result<EntityHandle<Point>, ()> {
        self.points.get(&id).copied().ok_or(())
    }

    fn get_line(&self, id: EntityId) -> Result<LineInfo, ()> {
        self.lines.get(&id).copied().ok_or(())
    }

    fn get_arc_like(&self, id: EntityId) -> Result<ArcLike, ()> {
        if let Some(&c) = self.circles.get(&id) {
            Ok(ArcLike::Circle(c))
        } else if let Some(&a) = self.arcs.get(&id) {
            Ok(ArcLike::Arc(a))
        } else {
            Err(())
        }
    }

    fn get_curve(&self, id: EntityId) -> Result<CurveEntity, ()> {
        if let Some(&l) = self.lines.get(&id) {
            Ok(CurveEntity::Line(l))
        } else if let Some(&c) = self.circles.get(&id) {
            Ok(CurveEntity::Circle(c))
        } else if let Some(&a) = self.arcs.get(&id) {
            Ok(CurveEntity::Arc(a))
        } else {
            Err(())
        }
    }

    fn are_coincident(&self, a: EntityId, b: EntityId) -> bool {
        a == b || self.coincident_pairs.contains(&(a.min(b), a.max(b)))
    }
}

fn solve_with_slvs(
    sketch: &SketchDoc,
    params: &HashMap<String, f64>,
) -> Result<SketchSolveReport, Vec<ConstraintId>> {
    let mut sys = System::new();
    let (workplane, g2, x_axis, y_axis) = init_xy_workplane(&mut sys)?;

    let mut seen_entities = HashSet::new();
    let mut points = HashMap::new();
    let mut point_coords = HashMap::new();
    let mut lines = HashMap::new();
    let mut circles = HashMap::new();
    let mut arcs = HashMap::new();

    for entity in &sketch.entities {
        if let SketchEntity::Point { id, x, y, .. } = *entity {
            if !seen_entities.insert(id) || !x.is_finite() || !y.is_finite() {
                return Err(Vec::new());
            }
            let handle = sys
                .sketch(Point::new_on_workplane(g2, workplane, [x, y]))
                .map_err(|_| Vec::new())?;
            points.insert(id, handle);
            point_coords.insert(id, [x, y]);
        }
    }

    let mut workplane_normal: Option<EntityHandle<Normal>> = None;

    for entity in &sketch.entities {
        match *entity {
            SketchEntity::Point { .. } => {}
            SketchEntity::Line { id, start, end, .. } => {
                if !seen_entities.insert(id) || start == end {
                    return Err(Vec::new());
                }
                let p_start = points.get(&start).copied().ok_or_else(Vec::new)?;
                let p_end = points.get(&end).copied().ok_or_else(Vec::new)?;
                let handle = sys
                    .sketch(LineSegment::new(g2, p_start, p_end))
                    .map_err(|_| Vec::new())?;
                lines.insert(id, LineInfo { handle, start, end });
            }
            SketchEntity::Circle {
                id, center, radius, ..
            } => {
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
                circles.insert(
                    id,
                    CircleInfo {
                        handle: circle_handle,
                        center,
                        dist: radius_handle,
                        init_radius: radius,
                    },
                );
            }
            SketchEntity::Arc {
                id,
                center,
                start,
                end,
                ccw,
                ..
            } => {
                if !seen_entities.insert(id) {
                    return Err(Vec::new());
                }
                let c_h = points.get(&center).copied().ok_or_else(Vec::new)?;
                let s_h = points.get(&start).copied().ok_or_else(Vec::new)?;
                let e_h = points.get(&end).copied().ok_or_else(Vec::new)?;
                let c_xy = point_coords.get(&center).copied().ok_or_else(Vec::new)?;
                let s_xy = point_coords.get(&start).copied().ok_or_else(Vec::new)?;
                let init_radius = (s_xy[0] - c_xy[0]).hypot(s_xy[1] - c_xy[1]);
                if !init_radius.is_finite() || init_radius < LINEAR_TOLERANCE_MM {
                    return Err(Vec::new());
                }
                let (slvs_start, slvs_end) = if ccw { (s_h, e_h) } else { (e_h, s_h) };
                let arc_handle = sys
                    .sketch(ArcOfCircle::new(g2, workplane, c_h, slvs_start, slvs_end))
                    .map_err(|_| Vec::new())?;
                arcs.insert(
                    id,
                    ArcInfo {
                        handle: arc_handle,
                        center,
                        start,
                        end,
                        ccw,
                        init_radius,
                    },
                );
            }
        }
    }

    let mut coincident_pairs = HashSet::new();
    let mut point_on_line_pairs = HashSet::new();
    for c in &sketch.constraints {
        match *c {
            SketchConstraint::Coincident { p1, p2, .. } => {
                coincident_pairs.insert((p1.min(p2), p1.max(p2)));
            }
            SketchConstraint::PointOnEntity { point, entity, .. } => {
                point_on_line_pairs.insert((point, entity));
            }
            _ => {}
        }
    }

    let ctx = SlvsContext {
        workplane,
        g2,
        x_axis,
        y_axis,
        points,
        point_coords,
        lines,
        circles,
        arcs,
        coincident_pairs,
        point_on_line_pairs,
    };

    let mut seen_constraints = HashSet::new();
    let mut constraint_ids_by_handle = HashMap::new();

    for constraint in &sketch.constraints {
        let cid = constraint.id();
        if !seen_constraints.insert(cid) {
            return Err(vec![cid]);
        }

        let handles = add_constraint(&mut sys, &ctx, params, constraint).map_err(|()| vec![cid])?;
        for h in handles {
            constraint_ids_by_handle.insert(h, cid);
        }
    }

    let result = sys.solve(&g2);
    let solved_points = collect_solved_points(&sys, &ctx.points);
    let solved_radii = collect_solved_radii(&sys, &ctx.circles, &ctx.arcs, &solved_points);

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
                solved_radii,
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
                solved_radii,
            })
        }
    }
}

type WorkplaneSetup = (
    EntityHandle<Workplane>,
    Group,
    EntityHandle<LineSegment>,
    EntityHandle<LineSegment>,
);

fn init_xy_workplane(sys: &mut System) -> Result<WorkplaneSetup, Vec<ConstraintId>> {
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

    let p_o = sys
        .sketch(Point::new_on_workplane(g1, workplane, [0.0, 0.0]))
        .map_err(|_| Vec::new())?;
    let p_x = sys
        .sketch(Point::new_on_workplane(g1, workplane, [1.0, 0.0]))
        .map_err(|_| Vec::new())?;
    let p_y = sys
        .sketch(Point::new_on_workplane(g1, workplane, [0.0, 1.0]))
        .map_err(|_| Vec::new())?;
    let x_axis = sys
        .sketch(LineSegment::new(g1, p_o, p_x))
        .map_err(|_| Vec::new())?;
    let y_axis = sys
        .sketch(LineSegment::new(g1, p_o, p_y))
        .map_err(|_| Vec::new())?;

    let g2 = sys.add_group();
    Ok((workplane, g2, x_axis, y_axis))
}

fn add_constraint(
    sys: &mut System,
    ctx: &SlvsContext,
    params: &HashMap<String, f64>,
    constraint: &SketchConstraint,
) -> Result<Vec<u32>, ()> {
    let g2 = ctx.g2;
    let wp = ctx.workplane;

    match constraint {
        SketchConstraint::FixPoint { point, .. } => {
            let pt = ctx.get_pt(*point)?;
            let h = sys
                .constrain(WhereDragged::new(g2, pt, Some(wp)))
                .map_err(|_| ())?;
            Ok(vec![h.handle])
        }
        SketchConstraint::Coincident { p1, p2, .. } => {
            let pt1 = ctx.get_pt(*p1)?;
            let pt2 = ctx.get_pt(*p2)?;
            let h = sys
                .constrain(PointsCoincident::new(g2, pt1, pt2, Some(wp)))
                .map_err(|_| ())?;
            Ok(vec![h.handle])
        }
        SketchConstraint::Horizontal { p1, p2, .. } => {
            let pt1 = ctx.get_pt(*p1)?;
            let pt2 = ctx.get_pt(*p2)?;
            let h = sys
                .constrain(Horizontal::from_points(g2, wp, pt1, pt2))
                .map_err(|_| ())?;
            Ok(vec![h.handle])
        }
        SketchConstraint::Vertical { p1, p2, .. } => {
            let pt1 = ctx.get_pt(*p1)?;
            let pt2 = ctx.get_pt(*p2)?;
            let h = sys
                .constrain(Vertical::from_points(g2, wp, pt1, pt2))
                .map_err(|_| ())?;
            Ok(vec![h.handle])
        }
        SketchConstraint::Parallel { line1, line2, .. } => {
            let l1 = ctx.get_line(*line1)?;
            let l2 = ctx.get_line(*line2)?;
            let h = sys
                .constrain(Parallel::new(g2, l1.handle, l2.handle, Some(wp)))
                .map_err(|_| ())?;
            Ok(vec![h.handle])
        }
        SketchConstraint::Perpendicular { line1, line2, .. } => {
            let l1 = ctx.get_line(*line1)?;
            let l2 = ctx.get_line(*line2)?;
            let h = sys
                .constrain(Perpendicular::new(g2, l1.handle, l2.handle, Some(wp)))
                .map_err(|_| ())?;
            Ok(vec![h.handle])
        }
        SketchConstraint::Tangent { e1, e2, .. } => add_tangent_constraint(sys, ctx, *e1, *e2),
        SketchConstraint::Concentric { c1, c2, .. } => {
            let a1 = ctx.get_arc_like(*c1)?;
            let a2 = ctx.get_arc_like(*c2)?;
            let p1 = ctx.get_pt(a1.center())?;
            let p2 = ctx.get_pt(a2.center())?;
            let h = sys
                .constrain(PointsCoincident::new(g2, p1, p2, Some(wp)))
                .map_err(|_| ())?;
            Ok(vec![h.handle])
        }
        SketchConstraint::Equal { e1, e2, .. } => {
            let c1 = ctx.get_curve(*e1)?;
            let c2 = ctx.get_curve(*e2)?;
            match (c1, c2) {
                (CurveEntity::Line(l1), CurveEntity::Line(l2)) => {
                    let h = sys
                        .constrain(EqualLengthLines::new(g2, l1.handle, l2.handle, Some(wp)))
                        .map_err(|_| ())?;
                    Ok(vec![h.handle])
                }
                (CurveEntity::Circle(a), CurveEntity::Circle(b)) => {
                    let h = sys
                        .constrain(EqualRadius::new(g2, a.handle, b.handle))
                        .map_err(|_| ())?;
                    Ok(vec![h.handle])
                }
                (CurveEntity::Arc(a), CurveEntity::Arc(b)) => {
                    let h = sys
                        .constrain(EqualRadius::new(g2, a.handle, b.handle))
                        .map_err(|_| ())?;
                    Ok(vec![h.handle])
                }
                (CurveEntity::Circle(a), CurveEntity::Arc(b)) => {
                    let h = sys
                        .constrain(EqualRadius::new(g2, a.handle, b.handle))
                        .map_err(|_| ())?;
                    Ok(vec![h.handle])
                }
                (CurveEntity::Arc(a), CurveEntity::Circle(b)) => {
                    let h = sys
                        .constrain(EqualRadius::new(g2, a.handle, b.handle))
                        .map_err(|_| ())?;
                    Ok(vec![h.handle])
                }
                _ => Err(()),
            }
        }
        SketchConstraint::Midpoint { point, line, .. } => {
            let pt = ctx.get_pt(*point)?;
            let ln = ctx.get_line(*line)?;
            let h = sys
                .constrain(AtMidpoint::new(g2, pt, ln.handle, Some(wp)))
                .map_err(|_| ())?;
            Ok(vec![h.handle])
        }
        SketchConstraint::Symmetric {
            p1, p2, axis_line, ..
        } => {
            let pt1 = ctx.get_pt(*p1)?;
            let pt2 = ctx.get_pt(*p2)?;
            let axis = ctx.get_line(*axis_line)?;
            let h = sys
                .constrain(SymmetricLine::new(g2, wp, pt1, pt2, axis.handle))
                .map_err(|_| ())?;
            Ok(vec![h.handle])
        }
        SketchConstraint::PointOnEntity { point, entity, .. } => {
            let pt = ctx.get_pt(*point)?;
            match ctx.get_curve(*entity)? {
                CurveEntity::Line(l) => {
                    let h = sys
                        .constrain(PtOnLine::new(g2, pt, l.handle, Some(wp)))
                        .map_err(|_| ())?;
                    Ok(vec![h.handle])
                }
                CurveEntity::Circle(c) => {
                    let h = sys
                        .constrain(PtOnCircle::new(g2, pt, c.handle))
                        .map_err(|_| ())?;
                    Ok(vec![h.handle])
                }
                CurveEntity::Arc(a) => {
                    let h = sys
                        .constrain(PtOnCircle::new(g2, pt, a.handle))
                        .map_err(|_| ())?;
                    Ok(vec![h.handle])
                }
            }
        }
        SketchConstraint::Distance { p1, p2, value, .. } => {
            let val = value.resolve(params).map_err(|_| ())?;
            if !is_valid_positive_dim(val) {
                return Err(());
            }
            let pt1 = ctx.get_pt(*p1)?;
            let pt2 = ctx.get_pt(*p2)?;
            let h = sys
                .constrain(PtPtDistance::new(g2, pt1, pt2, val, Some(wp)))
                .map_err(|_| ())?;
            Ok(vec![h.handle])
        }
        SketchConstraint::DistanceX { p1, p2, value, .. } => {
            let val = value.resolve(params).map_err(|_| ())?;
            if !val.is_finite() {
                return Err(());
            }
            let pt1 = ctx.get_pt(*p1)?;
            let pt2 = ctx.get_pt(*p2)?;
            if val.abs() < LINEAR_TOLERANCE_MM {
                let h = sys
                    .constrain(Vertical::from_points(g2, wp, pt1, pt2))
                    .map_err(|_| ())?;
                Ok(vec![h.handle])
            } else {
                let h = sys
                    .constrain(ProjPtDistance::new(g2, pt2, pt1, ctx.x_axis, val))
                    .map_err(|_| ())?;
                Ok(vec![h.handle])
            }
        }
        SketchConstraint::DistanceY { p1, p2, value, .. } => {
            let val = value.resolve(params).map_err(|_| ())?;
            if !val.is_finite() {
                return Err(());
            }
            let pt1 = ctx.get_pt(*p1)?;
            let pt2 = ctx.get_pt(*p2)?;
            if val.abs() < LINEAR_TOLERANCE_MM {
                let h = sys
                    .constrain(Horizontal::from_points(g2, wp, pt1, pt2))
                    .map_err(|_| ())?;
                Ok(vec![h.handle])
            } else {
                let h = sys
                    .constrain(ProjPtDistance::new(g2, pt2, pt1, ctx.y_axis, val))
                    .map_err(|_| ())?;
                Ok(vec![h.handle])
            }
        }
        SketchConstraint::PointLineDistance {
            point, line, value, ..
        } => {
            let val = value.resolve(params).map_err(|_| ())?;
            if !val.is_finite() {
                return Err(());
            }
            let pt = ctx.get_pt(*point)?;
            let ln = ctx.get_line(*line)?;
            if val.abs() < LINEAR_TOLERANCE_MM {
                let h = sys
                    .constrain(PtOnLine::new(g2, pt, ln.handle, Some(wp)))
                    .map_err(|_| ())?;
                Ok(vec![h.handle])
            } else {
                let signed_val = oriented_pt_line_distance(ctx, *point, ln, val);
                let h = sys
                    .constrain(PtLineDistance::new(g2, pt, ln.handle, signed_val, Some(wp)))
                    .map_err(|_| ())?;
                Ok(vec![h.handle])
            }
        }
        SketchConstraint::Angle {
            line1,
            line2,
            value_deg,
            ..
        } => {
            let deg = value_deg.resolve(params).map_err(|_| ())?;
            if !deg.is_finite() {
                return Err(());
            }
            let l1 = ctx.get_line(*line1)?;
            let l2 = ctx.get_line(*line2)?;
            let norm_deg = deg.rem_euclid(360.0);
            if norm_deg < 1e-6 || (norm_deg - 180.0).abs() < 1e-6 || (norm_deg - 360.0).abs() < 1e-6
            {
                let h = sys
                    .constrain(Parallel::new(g2, l1.handle, l2.handle, Some(wp)))
                    .map_err(|_| ())?;
                Ok(vec![h.handle])
            } else {
                let h = sys
                    .constrain(Angle::new(g2, l1.handle, l2.handle, deg, Some(wp), false))
                    .map_err(|_| ())?;
                Ok(vec![h.handle])
            }
        }
        SketchConstraint::Radius { circle, value, .. } => {
            let val = value.resolve(params).map_err(|_| ())?;
            if !is_valid_positive_dim(val) {
                return Err(());
            }
            add_diameter_constraint(sys, ctx, *circle, val * 2.0)
        }
        SketchConstraint::Diameter { circle, value, .. } => {
            let val = value.resolve(params).map_err(|_| ())?;
            if !is_valid_positive_dim(val) {
                return Err(());
            }
            add_diameter_constraint(sys, ctx, *circle, val)
        }
    }
}

fn oriented_pt_line_distance(ctx: &SlvsContext, point: EntityId, ln: LineInfo, val: f64) -> f64 {
    if val <= 0.0 {
        return val;
    }
    if let (Some(p), Some(a), Some(b)) = (
        ctx.point_coords.get(&point),
        ctx.point_coords.get(&ln.start),
        ctx.point_coords.get(&ln.end),
    ) {
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len = dx.hypot(dy);
        if len > LINEAR_TOLERANCE_MM {
            // SolveSpace positive signed distance on workplane lies on (dy, -dx) side.
            let signed = ((p[0] - a[0]) * dy - (p[1] - a[1]) * dx) / len;
            if signed < -1e-4 {
                return -val;
            }
        }
    }
    val
}

fn add_diameter_constraint(
    sys: &mut System,
    ctx: &SlvsContext,
    entity_id: EntityId,
    diameter: f64,
) -> Result<Vec<u32>, ()> {
    let g2 = ctx.g2;
    match ctx.get_arc_like(entity_id)? {
        ArcLike::Circle(c) => {
            let h = sys
                .constrain(Diameter::new(g2, c.handle, diameter))
                .map_err(|_| ())?;
            Ok(vec![h.handle])
        }
        ArcLike::Arc(a) => {
            let h = sys
                .constrain(Diameter::new(g2, a.handle, diameter))
                .map_err(|_| ())?;
            Ok(vec![h.handle])
        }
    }
}

fn add_tangent_constraint(
    sys: &mut System,
    ctx: &SlvsContext,
    e1: EntityId,
    e2: EntityId,
) -> Result<Vec<u32>, ()> {
    match (ctx.get_curve(e1)?, ctx.get_curve(e2)?) {
        (CurveEntity::Arc(a), CurveEntity::Line(l)) => add_line_arc_tangent(sys, ctx, l, e2, a),
        (CurveEntity::Line(l), CurveEntity::Arc(a)) => add_line_arc_tangent(sys, ctx, l, e1, a),
        (CurveEntity::Circle(c), CurveEntity::Line(l))
        | (CurveEntity::Line(l), CurveEntity::Circle(c)) => add_line_circle_tangent(sys, ctx, l, c),
        (CurveEntity::Arc(a1), CurveEntity::Arc(a2)) => add_arc_arc_tangent(sys, ctx, a1, a2),
        (CurveEntity::Circle(c1), CurveEntity::Circle(c2)) => {
            add_as_arc_tangent(sys, ctx, ArcLike::Circle(c1), ArcLike::Circle(c2))
        }
        (CurveEntity::Arc(a), CurveEntity::Circle(c))
        | (CurveEntity::Circle(c), CurveEntity::Arc(a)) => {
            add_as_arc_tangent(sys, ctx, ArcLike::Arc(a), ArcLike::Circle(c))
        }
        (CurveEntity::Line(_), CurveEntity::Line(_)) => Err(()),
    }
}

fn add_line_arc_tangent(
    sys: &mut System,
    ctx: &SlvsContext,
    line: LineInfo,
    line_id: EntityId,
    arc: ArcInfo,
) -> Result<Vec<u32>, ()> {
    let g2 = ctx.g2;
    let wp = ctx.workplane;

    let start_connected = ctx.are_coincident(arc.start, line.start)
        || ctx.are_coincident(arc.start, line.end)
        || ctx.point_on_line_pairs.contains(&(arc.start, line_id));
    let end_connected = ctx.are_coincident(arc.end, line.start)
        || ctx.are_coincident(arc.end, line.end)
        || ctx.point_on_line_pairs.contains(&(arc.end, line_id));

    if start_connected || end_connected {
        let our_to_end = if end_connected && !start_connected {
            true
        } else if start_connected && !end_connected {
            false
        } else {
            point_to_line_dist(ctx, arc.end, line) < point_to_line_dist(ctx, arc.start, line)
        };
        let slvs_to_end = if arc.ccw { our_to_end } else { !our_to_end };
        let h = sys
            .constrain(ArcLineTangent::new(
                g2,
                wp,
                arc.handle,
                line.handle,
                slvs_to_end,
            ))
            .map_err(|_| ())?;
        return Ok(vec![h.handle]);
    }

    // Disconnected line and arc: enforce distance(arc.center, line) == arc.radius.
    let c_pt = ctx.get_pt(arc.center)?;
    let s_pt = ctx.get_pt(arc.start)?;
    let rad_line = sys
        .sketch(LineSegment::new(g2, c_pt, s_pt))
        .map_err(|_| ())?;
    let h = sys
        .constrain(EqLenPtLineD::new(g2, rad_line, c_pt, line.handle, Some(wp)))
        .map_err(|_| ())?;
    Ok(vec![h.handle])
}

fn add_line_circle_tangent(
    sys: &mut System,
    ctx: &SlvsContext,
    line: LineInfo,
    circle: CircleInfo,
) -> Result<Vec<u32>, ()> {
    let g2 = ctx.g2;
    let wp = ctx.workplane;
    let c_pt = ctx.get_pt(circle.center)?;
    let c_xy = ctx.point_coords.get(&circle.center).copied().ok_or(())?;

    // Hidden auxiliary point on the circle at (cx + r, cy) adds +2 DOFs and is locked
    // by PtOnCircle (-1) + Horizontal (-1), leaving net 0 extra DOFs.
    let p_rad = sys
        .sketch(Point::new_on_workplane(
            g2,
            wp,
            [c_xy[0] + circle.init_radius, c_xy[1]],
        ))
        .map_err(|_| ())?;
    let rad_line = sys
        .sketch(LineSegment::new(g2, c_pt, p_rad))
        .map_err(|_| ())?;

    let h1 = sys
        .constrain(PtOnCircle::new(g2, p_rad, circle.handle))
        .map_err(|_| ())?;
    let h2 = sys
        .constrain(Horizontal::from_points(g2, wp, c_pt, p_rad))
        .map_err(|_| ())?;
    let h3 = sys
        .constrain(EqLenPtLineD::new(g2, rad_line, c_pt, line.handle, Some(wp)))
        .map_err(|_| ())?;
    Ok(vec![h1.handle, h2.handle, h3.handle])
}

fn add_arc_arc_tangent(
    sys: &mut System,
    ctx: &SlvsContext,
    a1: ArcInfo,
    a2: ArcInfo,
) -> Result<Vec<u32>, ()> {
    let g2 = ctx.g2;
    let wp = ctx.workplane;

    let candidates = [
        (false, false, a1.start, a2.start),
        (false, true, a1.start, a2.end),
        (true, false, a1.end, a2.start),
        (true, true, a1.end, a2.end),
    ];

    let mut chosen = None;
    for &(e1, e2, p1, p2) in &candidates {
        if ctx.are_coincident(p1, p2) {
            chosen = Some((e1, e2));
            break;
        }
    }
    let (our_end1, our_end2) = chosen.unwrap_or_else(|| {
        candidates
            .iter()
            .copied()
            .min_by(|a, b| {
                let da = pt_dist(ctx, a.2, a.3);
                let db = pt_dist(ctx, b.2, b.3);
                da.total_cmp(&db)
            })
            .map(|c| (c.0, c.1))
            .unwrap_or((true, false))
    });

    let slvs_end1 = if a1.ccw { our_end1 } else { !our_end1 };
    let slvs_end2 = if a2.ccw { our_end2 } else { !our_end2 };
    let h = sys
        .constrain(CurveCurveTangent::new(
            g2, wp, a1.handle, a2.handle, slvs_end1, slvs_end2,
        ))
        .map_err(|_| ())?;
    Ok(vec![h.handle])
}

fn add_as_arc_tangent(
    sys: &mut System,
    ctx: &SlvsContext,
    a1: ArcLike,
    a2: ArcLike,
) -> Result<Vec<u32>, ()> {
    if a1.center() == a2.center() {
        return Err(());
    }
    let g2 = ctx.g2;
    let wp = ctx.workplane;
    let c1_pt = ctx.get_pt(a1.center())?;
    let c2_pt = ctx.get_pt(a2.center())?;
    let c1_xy = ctx.point_coords.get(&a1.center()).copied().ok_or(())?;
    let c2_xy = ctx.point_coords.get(&a2.center()).copied().ok_or(())?;
    let r1 = a1.init_radius();
    let r2 = a2.init_radius();

    let dx = c2_xy[0] - c1_xy[0];
    let dy = c2_xy[1] - c1_xy[1];
    let d = dx.hypot(dy);
    let (ux, uy) = if d >= LINEAR_TOLERANCE_MM {
        (dx / d, dy / d)
    } else {
        (1.0, 0.0)
    };

    let ext_err = (d - (r1 + r2)).abs();
    let int_err = (d - (r1 - r2).abs()).abs();
    let t_xy = if ext_err <= int_err || r1 >= r2 {
        [c1_xy[0] + r1 * ux, c1_xy[1] + r1 * uy]
    } else {
        [c1_xy[0] - r1 * ux, c1_xy[1] - r1 * uy]
    };

    let t_pt = sys
        .sketch(Point::new_on_workplane(g2, wp, t_xy))
        .map_err(|_| ())?;
    let c_line = sys
        .sketch(LineSegment::new(g2, c1_pt, c2_pt))
        .map_err(|_| ())?;

    let h1 = sys
        .constrain(PtOnLine::new(g2, t_pt, c_line, Some(wp)))
        .map_err(|_| ())?;
    let h2 = constrain_pt_on_arc_like_handle(sys, g2, t_pt, a1)?;
    let h3 = constrain_pt_on_arc_like_handle(sys, g2, t_pt, a2)?;
    Ok(vec![h1.handle, h2, h3])
}

fn constrain_pt_on_arc_like_handle(
    sys: &mut System,
    g2: Group,
    pt: EntityHandle<Point>,
    target: ArcLike,
) -> Result<u32, ()> {
    match target {
        ArcLike::Circle(c) => sys
            .constrain(PtOnCircle::new(g2, pt, c.handle))
            .map(|h| h.handle)
            .map_err(|_| ()),
        ArcLike::Arc(a) => sys
            .constrain(PtOnCircle::new(g2, pt, a.handle))
            .map(|h| h.handle)
            .map_err(|_| ()),
    }
}

fn pt_dist(ctx: &SlvsContext, a: EntityId, b: EntityId) -> f64 {
    match (ctx.point_coords.get(&a), ctx.point_coords.get(&b)) {
        (Some(pa), Some(pb)) => (pb[0] - pa[0]).hypot(pb[1] - pa[1]),
        _ => f64::INFINITY,
    }
}

fn point_to_line_dist(ctx: &SlvsContext, pt: EntityId, line: LineInfo) -> f64 {
    match (
        ctx.point_coords.get(&pt),
        ctx.point_coords.get(&line.start),
        ctx.point_coords.get(&line.end),
    ) {
        (Some(p), Some(a), Some(b)) => {
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let len = dx.hypot(dy);
            if len < LINEAR_TOLERANCE_MM {
                (p[0] - a[0]).hypot(p[1] - a[1])
            } else {
                ((p[0] - a[0]) * dy - (p[1] - a[1]) * dx).abs() / len
            }
        }
        _ => f64::INFINITY,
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

fn collect_solved_radii(
    sys: &System,
    circles: &HashMap<EntityId, CircleInfo>,
    arcs: &HashMap<EntityId, ArcInfo>,
    solved_points: &HashMap<EntityId, [f64; 2]>,
) -> HashMap<EntityId, f64> {
    let mut radii = HashMap::with_capacity(circles.len() + arcs.len());
    for (&entity_id, info) in circles {
        if let Ok(Distance { val, .. }) = sys.entity_data(&info.dist) {
            radii.insert(entity_id, val);
        }
    }
    for (&entity_id, info) in arcs {
        if let (Some(c), Some(s)) = (
            solved_points.get(&info.center),
            solved_points.get(&info.start),
        ) {
            radii.insert(entity_id, (s[0] - c[0]).hypot(s[1] - c[1]));
        }
    }
    radii
}

#[inline]
fn is_valid_positive_dim(value: f64) -> bool {
    value.is_finite() && value >= LINEAR_TOLERANCE_MM
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DimValue;

    #[test]
    fn circle_radius_and_coincident_solve_to_zero_dof() {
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
                    x: 3.0,
                    y: -2.0,
                    construction: false,
                },
                SketchEntity::Circle {
                    id: EntityId(3),
                    center: EntityId(2),
                    radius: 5.0,
                    construction: false,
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
                    value: DimValue::Literal(12.5),
                },
            ],
        };

        let report = SlvsSketchSolver.solve_default(&doc);
        assert_eq!(report.status, SketchSolveStatus::FullyConstrained);
        assert_eq!(report.dof, 0);
        let center = report.solved_points[&EntityId(2)];
        assert!(center[0].abs() < 1e-5 && center[1].abs() < 1e-5);
        assert!((report.solved_radii[&EntityId(3)] - 12.5).abs() < 1e-5);
    }

    #[test]
    fn invalid_reference_or_non_positive_dimension_returns_failed_without_panic() {
        let missing_entity_doc = SketchDoc {
            entities: vec![SketchEntity::Point {
                id: EntityId(1),
                x: 0.0,
                y: 0.0,
                construction: false,
            }],
            constraints: vec![SketchConstraint::FixPoint {
                id: ConstraintId(9),
                point: EntityId(99),
            }],
        };
        let report = SlvsSketchSolver.solve_default(&missing_entity_doc);
        assert_eq!(report.status, SketchSolveStatus::Failed);
        assert_eq!(report.conflicting_constraints, vec![ConstraintId(9)]);

        let zero_distance_doc = SketchDoc {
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
            constraints: vec![SketchConstraint::Distance {
                id: ConstraintId(5),
                p1: EntityId(1),
                p2: EntityId(2),
                value: DimValue::Literal(0.0),
            }],
        };
        let report = SlvsSketchSolver.solve_default(&zero_distance_doc);
        assert_eq!(report.status, SketchSolveStatus::Failed);
        assert_eq!(report.conflicting_constraints, vec![ConstraintId(5)]);
    }

    #[test]
    fn trait_object_boundary_is_send_and_sync() {
        let solver: Box<dyn SketchSolver> = Box::new(SlvsSketchSolver);
        let report = solver.solve_default(&SketchDoc::default());
        assert_eq!(report.status, SketchSolveStatus::FullyConstrained);
        assert_eq!(report.dof, 0);
    }
}
