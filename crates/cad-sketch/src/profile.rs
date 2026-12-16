use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, PI, TAU};

use cad_types::{Profile2D, ProfileCurve2D, ProfileId, ProfileLoop2D, LINEAR_TOLERANCE_MM};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::model::{SketchDoc, SketchEntity};
use crate::solver::{SketchSolveReport, SketchSolveStatus};

const INTERSECTION_TOL_MM: f64 = 1e-5;
const VERTEX_SNAP_TOL_MM: f64 = 1e-4;
const SUBCURVE_MIN_LEN_MM: f64 = 5e-4;
const ANGLE_TIE_TOL_RAD: f64 = 1e-7;
const FNV_OFFSET_BASIS: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

/// Closed planar profile extracted from a solved [`SketchDoc`], sorted by descending area.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ExtractedProfile {
    pub id: ProfileId,
    pub area_mm2: f64,
    pub profile: Profile2D,
}

#[derive(Clone, Copy)]
enum Prim {
    Line {
        entity_id: u32,
        p0: [f64; 2],
        p1: [f64; 2],
    },
    Circle {
        entity_id: u32,
        center: [f64; 2],
        radius: f64,
    },
    Arc {
        entity_id: u32,
        center: [f64; 2],
        radius: f64,
        start_angle: f64,
        delta: f64,
        ccw: bool,
    },
}

#[derive(Clone, Copy)]
enum SubCurve {
    Line {
        entity_id: u32,
        seg_idx: u32,
        p0: [f64; 2],
        p1: [f64; 2],
    },
    Arc {
        entity_id: u32,
        seg_idx: u32,
        center: [f64; 2],
        radius: f64,
        start_angle: f64,
        end_angle: f64,
        ccw: bool,
    },
}

impl SubCurve {
    fn tag(&self) -> (u32, u32) {
        match *self {
            Self::Line {
                entity_id, seg_idx, ..
            }
            | Self::Arc {
                entity_id, seg_idx, ..
            } => (entity_id, seg_idx),
        }
    }

    fn endpoints(&self) -> ([f64; 2], [f64; 2]) {
        match *self {
            Self::Line { p0, p1, .. } => (p0, p1),
            Self::Arc {
                center,
                radius,
                start_angle,
                end_angle,
                ..
            } => (
                [
                    center[0] + radius * start_angle.cos(),
                    center[1] + radius * start_angle.sin(),
                ],
                [
                    center[0] + radius * end_angle.cos(),
                    center[1] + radius * end_angle.sin(),
                ],
            ),
        }
    }

    fn midpoint(&self) -> [f64; 2] {
        match *self {
            Self::Line { p0, p1, .. } => [0.5 * (p0[0] + p1[0]), 0.5 * (p0[1] + p1[1])],
            Self::Arc {
                center,
                radius,
                start_angle,
                end_angle,
                ccw,
                ..
            } => {
                let delta = arc_sweep(start_angle, end_angle, ccw);
                let sign = if ccw { 1.0 } else { -1.0 };
                let mid_ang = start_angle + sign * 0.5 * delta;
                [
                    center[0] + radius * mid_ang.cos(),
                    center[1] + radius * mid_ang.sin(),
                ]
            }
        }
    }

    fn to_profile_curve(self, snapped_u: [f64; 2], snapped_v: [f64; 2]) -> ProfileCurve2D {
        match self {
            Self::Line {
                entity_id, seg_idx, ..
            } => ProfileCurve2D::Line {
                p0: snapped_u,
                p1: snapped_v,
                entity_id,
                seg_idx,
            },
            Self::Arc {
                entity_id,
                seg_idx,
                center,
                radius,
                start_angle,
                end_angle,
                ccw,
            } => ProfileCurve2D::Arc {
                center,
                radius,
                start_angle,
                end_angle,
                ccw,
                entity_id,
                seg_idx,
            },
        }
    }

    fn outgoing_angle_and_curvature(&self, forward: bool) -> (f64, f64) {
        match *self {
            Self::Line { p0, p1, .. } => {
                let ang = if forward {
                    (p1[1] - p0[1]).atan2(p1[0] - p0[0])
                } else {
                    (p0[1] - p1[1]).atan2(p0[0] - p1[0])
                };
                (normalize_angle(ang), 0.0)
            }
            Self::Arc {
                radius,
                start_angle,
                end_angle,
                ccw,
                ..
            } => {
                let dir_ccw = if forward { ccw } else { !ccw };
                let anchor_ang = if forward { start_angle } else { end_angle };
                let tangent = anchor_ang + if dir_ccw { FRAC_PI_2 } else { -FRAC_PI_2 };
                let kappa = if dir_ccw { 1.0 / radius } else { -1.0 / radius };
                (normalize_angle(tangent), kappa)
            }
        }
    }
}

struct Edge {
    u: usize,
    v: usize,
    curve: SubCurve,
    alive: bool,
}

#[derive(Clone)]
struct HalfEdge {
    dest: usize,
    twin: usize,
    out_angle: f64,
    curvature: f64,
    curve: ProfileCurve2D,
}

struct StandaloneCircle {
    entity_id: u32,
    center: [f64; 2],
    radius: f64,
}

#[derive(Clone)]
struct CandidateLoop {
    curves: Vec<ProfileCurve2D>,
    area: f64,
    bbox: [f64; 4], // [min_x, min_y, max_x, max_y]
    poly: Vec<[f64; 2]>,
}

/// Extracts closed non-overlapping 2D profiles (with outer boundaries and direct inner holes)
/// from a solved [`SketchDoc`] using a 2D planar DCEL arrangement.
pub fn extract_profiles(
    sketch: &SketchDoc,
    report: &SketchSolveReport,
) -> Result<Vec<ExtractedProfile>, String> {
    if matches!(
        report.status,
        SketchSolveStatus::Failed | SketchSolveStatus::Inconsistent
    ) {
        return Err(format!(
            "cannot extract profiles from {:?} sketch",
            report.status
        ));
    }

    let primitives = collect_primitives(sketch, report)?;
    let (sub_curves, standalone_circles) = split_primitives(&primitives);

    let mut candidate_loops = trace_dcel_faces(&sub_curves);
    for circle in standalone_circles {
        let area = PI * circle.radius * circle.radius;
        if area > 1e-8 {
            let curve = ProfileCurve2D::Circle {
                center: circle.center,
                radius: circle.radius,
                entity_id: circle.entity_id,
                seg_idx: 0,
            };
            candidate_loops.push(CandidateLoop {
                curves: vec![curve],
                area,
                bbox: [
                    circle.center[0] - circle.radius,
                    circle.center[1] - circle.radius,
                    circle.center[0] + circle.radius,
                    circle.center[1] + circle.radius,
                ],
                poly: tessellate_loop_polygon(&[curve]),
            });
        }
    }

    if candidate_loops.is_empty() {
        return Ok(Vec::new());
    }

    let extracted = assemble_nested_profiles(candidate_loops);
    Ok(extracted)
}

fn collect_primitives(sketch: &SketchDoc, report: &SketchSolveReport) -> Result<Vec<Prim>, String> {
    let mut prims = Vec::new();
    for entity in &sketch.entities {
        if entity.is_construction() {
            continue;
        }
        match *entity {
            SketchEntity::Point { .. } => {}
            SketchEntity::Line { id, start, end, .. } => {
                let p0 = solved_pt(report, start)?;
                let p1 = solved_pt(report, end)?;
                if dist2(p0, p1) >= LINEAR_TOLERANCE_MM {
                    prims.push(Prim::Line {
                        entity_id: id.0,
                        p0,
                        p1,
                    });
                }
            }
            SketchEntity::Circle {
                id, center, radius, ..
            } => {
                let c = solved_pt(report, center)?;
                let r = report.solved_radii.get(&id).copied().unwrap_or(radius);
                if !r.is_finite() || r < LINEAR_TOLERANCE_MM {
                    return Err(format!("invalid circle radius for entity {}", id.0));
                }
                prims.push(Prim::Circle {
                    entity_id: id.0,
                    center: c,
                    radius: r,
                });
            }
            SketchEntity::Arc {
                id,
                center,
                start,
                end,
                ccw,
                ..
            } => {
                let c = solved_pt(report, center)?;
                let ps = solved_pt(report, start)?;
                let pe = solved_pt(report, end)?;
                let r_s = dist2(c, ps);
                let r = report.solved_radii.get(&id).copied().unwrap_or(r_s);
                if !r.is_finite() || r < LINEAR_TOLERANCE_MM {
                    return Err(format!("invalid arc radius for entity {}", id.0));
                }
                if dist2(ps, pe) < INTERSECTION_TOL_MM {
                    prims.push(Prim::Circle {
                        entity_id: id.0,
                        center: c,
                        radius: r,
                    });
                } else {
                    let start_angle = (ps[1] - c[1]).atan2(ps[0] - c[0]);
                    let end_angle = (pe[1] - c[1]).atan2(pe[0] - c[0]);
                    let delta = arc_sweep(start_angle, end_angle, ccw);
                    if delta >= 1e-9 && r * delta >= LINEAR_TOLERANCE_MM {
                        prims.push(Prim::Arc {
                            entity_id: id.0,
                            center: c,
                            radius: r,
                            start_angle,
                            delta,
                            ccw,
                        });
                    }
                }
            }
        }
    }
    Ok(prims)
}

fn solved_pt(report: &SketchSolveReport, id: crate::model::EntityId) -> Result<[f64; 2], String> {
    let p = report
        .solved_points
        .get(&id)
        .copied()
        .ok_or_else(|| format!("missing solved point for entity {}", id.0))?;
    if !p[0].is_finite() || !p[1].is_finite() {
        return Err(format!("non-finite solved point for entity {}", id.0));
    }
    Ok(p)
}

fn split_primitives(prims: &[Prim]) -> (Vec<SubCurve>, Vec<StandaloneCircle>) {
    let n = prims.len();
    let mut splits: Vec<Vec<f64>> = prims
        .iter()
        .map(|p| match p {
            Prim::Line { .. } | Prim::Arc { .. } => vec![0.0, 1.0],
            Prim::Circle { .. } => Vec::new(),
        })
        .collect();

    for i in 0..n {
        for j in (i + 1)..n {
            intersect_pair(prims[i], prims[j], &mut splits, i, j);
        }
    }

    let mut sub_curves = Vec::new();
    let mut standalone_circles = Vec::new();

    for (idx, prim) in prims.iter().enumerate() {
        match *prim {
            Prim::Line { entity_id, p0, p1 } => {
                let len = dist2(p0, p1);
                let ts = dedup_sorted_params(&mut splits[idx], len, false);
                let mut seg_idx = 0u32;
                for w in ts.windows(2) {
                    let a = lerp2(p0, p1, w[0]);
                    let b = lerp2(p0, p1, w[1]);
                    if dist2(a, b) >= SUBCURVE_MIN_LEN_MM {
                        sub_curves.push(SubCurve::Line {
                            entity_id,
                            seg_idx,
                            p0: a,
                            p1: b,
                        });
                        seg_idx += 1;
                    }
                }
            }
            Prim::Arc {
                entity_id,
                center,
                radius,
                start_angle,
                delta,
                ccw,
            } => {
                let arc_len = radius * delta;
                let ts = dedup_sorted_params(&mut splits[idx], arc_len, false);
                let sign = if ccw { 1.0 } else { -1.0 };
                let mut seg_idx = 0u32;
                for w in ts.windows(2) {
                    let seg_delta = (w[1] - w[0]) * delta;
                    if radius * seg_delta >= SUBCURVE_MIN_LEN_MM {
                        let a0 = start_angle + sign * w[0] * delta;
                        let a1 = start_angle + sign * w[1] * delta;
                        sub_curves.push(SubCurve::Arc {
                            entity_id,
                            seg_idx,
                            center,
                            radius,
                            start_angle: a0,
                            end_angle: a1,
                            ccw,
                        });
                        seg_idx += 1;
                    }
                }
            }
            Prim::Circle {
                entity_id,
                center,
                radius,
            } => {
                let angles = dedup_sorted_circle_angles(&mut splits[idx], radius);
                if angles.len() < 2 {
                    standalone_circles.push(StandaloneCircle {
                        entity_id,
                        center,
                        radius,
                    });
                } else {
                    let k = angles.len();
                    let mut seg_idx = 0u32;
                    for m in 0..k {
                        let a0 = angles[m];
                        let a1 = if m + 1 < k {
                            angles[m + 1]
                        } else {
                            angles[0] + TAU
                        };
                        let seg_delta = a1 - a0;
                        if radius * seg_delta >= SUBCURVE_MIN_LEN_MM {
                            sub_curves.push(SubCurve::Arc {
                                entity_id,
                                seg_idx,
                                center,
                                radius,
                                start_angle: a0,
                                end_angle: a1,
                                ccw: true,
                            });
                            seg_idx += 1;
                        }
                    }
                }
            }
        }
    }

    (sub_curves, standalone_circles)
}

fn dedup_sorted_params(raw: &mut [f64], total_len: f64, _periodic: bool) -> Vec<f64> {
    raw.sort_by(|a, b| a.total_cmp(b));
    let mut out = Vec::with_capacity(raw.len());
    for &t in raw.iter() {
        let tc = t.clamp(0.0, 1.0);
        if let Some(&last) = out.last() {
            if (tc - last) * total_len < SUBCURVE_MIN_LEN_MM {
                // Always retain 1.0 as the final endpoint
                if (tc - 1.0).abs() < 1e-12 && out.len() > 1 {
                    *out.last_mut().unwrap() = 1.0;
                }
                continue;
            }
        }
        out.push(tc);
    }
    if out.last().copied() != Some(1.0) && !out.is_empty() {
        *out.last_mut().unwrap() = 1.0;
    }
    out
}

fn dedup_sorted_circle_angles(raw: &mut [f64], radius: f64) -> Vec<f64> {
    for a in raw.iter_mut() {
        *a = normalize_angle(*a);
    }
    raw.sort_by(|a, b| a.total_cmp(b));
    let mut out: Vec<f64> = Vec::new();
    for &a in raw.iter() {
        if let Some(&last) = out.last() {
            if (a - last) * radius < SUBCURVE_MIN_LEN_MM {
                continue;
            }
        }
        out.push(a);
    }
    if out.len() >= 2 {
        let wrap_gap = (out[0] + TAU - *out.last().unwrap()) * radius;
        if wrap_gap < SUBCURVE_MIN_LEN_MM {
            out.pop();
        }
    }
    out
}

fn intersect_pair(a: Prim, b: Prim, splits: &mut [Vec<f64>], ia: usize, ib: usize) {
    let (left, right) = splits.split_at_mut(ib);
    let sa = &mut left[ia];
    let sb = &mut right[0];
    match (a, b) {
        (Prim::Line { p0: a0, p1: a1, .. }, Prim::Line { p0: b0, p1: b1, .. }) => {
            intersect_line_line(a0, a1, b0, b1, sa, sb);
        }
        (Prim::Line { p0, p1, .. }, Prim::Circle { center, radius, .. }) => {
            intersect_line_circle(p0, p1, center, radius, sa, sb);
        }
        (Prim::Circle { center, radius, .. }, Prim::Line { p0, p1, .. }) => {
            intersect_line_circle(p0, p1, center, radius, sb, sa);
        }
        (Prim::Line { .. }, Prim::Arc { .. }) => {
            intersect_line_arc(a, b, sa, sb);
        }
        (Prim::Arc { .. }, Prim::Line { .. }) => {
            intersect_line_arc(b, a, sb, sa);
        }
        (a_circ, b_circ) => {
            intersect_circular_pair(a_circ, b_circ, sa, sb);
        }
    }
}

fn intersect_line_arc(
    line: Prim,
    arc: Prim,
    line_splits: &mut Vec<f64>,
    arc_splits: &mut Vec<f64>,
) {
    let (
        Prim::Line { p0, p1, .. },
        Prim::Arc {
            center,
            radius,
            start_angle,
            delta,
            ccw,
            ..
        },
    ) = (line, arc)
    else {
        return;
    };
    let mut angles = Vec::new();
    let mut line_hits = Vec::new();
    intersect_line_circle(p0, p1, center, radius, &mut line_hits, &mut angles);
    for (t_line, theta) in line_hits.into_iter().zip(angles) {
        if let Some(u_arc) = angle_on_arc(theta, radius, start_angle, delta, ccw) {
            line_splits.push(t_line);
            arc_splits.push(u_arc);
        }
    }
}

fn intersect_line_line(
    a0: [f64; 2],
    a1: [f64; 2],
    b0: [f64; 2],
    b1: [f64; 2],
    sa: &mut Vec<f64>,
    sb: &mut Vec<f64>,
) {
    let u = [a1[0] - a0[0], a1[1] - a0[1]];
    let v = [b1[0] - b0[0], b1[1] - b0[1]];
    let len_u = u[0].hypot(u[1]);
    let len_v = v[0].hypot(v[1]);
    if len_u < LINEAR_TOLERANCE_MM || len_v < LINEAR_TOLERANCE_MM {
        return;
    }

    let cross = cross2(u, v);
    if cross.abs() > 1e-9 * len_u * len_v {
        let d = [b0[0] - a0[0], b0[1] - a0[1]];
        let t = cross2(d, v) / cross;
        let s = cross2(d, u) / cross;
        let eps_a = INTERSECTION_TOL_MM / len_u;
        let eps_b = INTERSECTION_TOL_MM / len_v;
        if t >= -eps_a && t <= 1.0 + eps_a && s >= -eps_b && s <= 1.0 + eps_b {
            let tc = t.clamp(0.0, 1.0);
            let sc = s.clamp(0.0, 1.0);
            let pa = lerp2(a0, a1, tc);
            let pb = lerp2(b0, b1, sc);
            if dist2(pa, pb) <= 2.0 * INTERSECTION_TOL_MM {
                sa.push(tc);
                sb.push(sc);
            }
        }
    } else {
        // Parallel: check collinearity and split overlapping endpoints
        let d = [b0[0] - a0[0], b0[1] - a0[1]];
        let perp_dist = cross2(d, u).abs() / len_u;
        if perp_dist <= INTERSECTION_TOL_MM {
            for pt in [b0, b1] {
                let t = dot2([pt[0] - a0[0], pt[1] - a0[1]], u) / (len_u * len_u);
                if t > INTERSECTION_TOL_MM / len_u && t < 1.0 - INTERSECTION_TOL_MM / len_u {
                    sa.push(t);
                }
            }
            for pt in [a0, a1] {
                let s = dot2([pt[0] - b0[0], pt[1] - b0[1]], v) / (len_v * len_v);
                if s > INTERSECTION_TOL_MM / len_v && s < 1.0 - INTERSECTION_TOL_MM / len_v {
                    sb.push(s);
                }
            }
        }
    }
}

fn intersect_line_circle(
    p0: [f64; 2],
    p1: [f64; 2],
    center: [f64; 2],
    radius: f64,
    out_t: &mut Vec<f64>,
    out_theta: &mut Vec<f64>,
) {
    let d = [p1[0] - p0[0], p1[1] - p0[1]];
    let len = d[0].hypot(d[1]);
    if len < LINEAR_TOLERANCE_MM {
        return;
    }
    let f = [p0[0] - center[0], p0[1] - center[1]];
    let t_closest = -dot2(f, d) / (len * len);
    let p_closest = lerp2(p0, p1, t_closest);
    let dist_c = dist2(p_closest, center);
    if dist_c > radius + INTERSECTION_TOL_MM {
        return;
    }

    let mut ts = Vec::with_capacity(2);
    if dist_c >= radius - INTERSECTION_TOL_MM {
        ts.push(t_closest);
    } else {
        let half_chord = (radius * radius - dist_c * dist_c).max(0.0).sqrt() / len;
        ts.push(t_closest - half_chord);
        ts.push(t_closest + half_chord);
    }

    let eps = INTERSECTION_TOL_MM / len;
    for t in ts {
        if t >= -eps && t <= 1.0 + eps {
            let tc = t.clamp(0.0, 1.0);
            let pt = lerp2(p0, p1, tc);
            if (dist2(pt, center) - radius).abs() <= 2.0 * INTERSECTION_TOL_MM {
                out_t.push(tc);
                out_theta.push(normalize_angle(
                    (pt[1] - center[1]).atan2(pt[0] - center[0]),
                ));
            }
        }
    }
}

fn intersect_circular_pair(a: Prim, b: Prim, sa: &mut Vec<f64>, sb: &mut Vec<f64>) {
    let (c1, r1) = match a {
        Prim::Circle { center, radius, .. } | Prim::Arc { center, radius, .. } => (center, radius),
        Prim::Line { .. } => return,
    };
    let (c2, r2) = match b {
        Prim::Circle { center, radius, .. } | Prim::Arc { center, radius, .. } => (center, radius),
        Prim::Line { .. } => return,
    };

    let dx = c2[0] - c1[0];
    let dy = c2[1] - c1[1];
    let d = dx.hypot(dy);

    if d <= INTERSECTION_TOL_MM {
        // Concentric coincident arcs: split each arc at the endpoints of the other
        if (r1 - r2).abs() <= INTERSECTION_TOL_MM {
            record_arc_endpoint_splits(a, b, sb);
            record_arc_endpoint_splits(b, a, sa);
        }
        return;
    }

    if d > r1 + r2 + INTERSECTION_TOL_MM || d < (r1 - r2).abs() - INTERSECTION_TOL_MM {
        return;
    }

    let a_dist = (r1 * r1 - r2 * r2 + d * d) / (2.0 * d);
    let h_sq = r1 * r1 - a_dist * a_dist;
    let h = if h_sq <= 0.0 { 0.0 } else { h_sq.sqrt() };
    let ux = dx / d;
    let uy = dy / d;
    let px = c1[0] + a_dist * ux;
    let py = c1[1] + a_dist * uy;

    let candidates = if h <= INTERSECTION_TOL_MM {
        vec![[px, py]]
    } else {
        vec![[px - h * uy, py + h * ux], [px + h * uy, py - h * ux]]
    };

    for pt in candidates {
        let th1 = (pt[1] - c1[1]).atan2(pt[0] - c1[0]);
        let th2 = (pt[1] - c2[1]).atan2(pt[0] - c2[0]);
        let p1 = map_angle_to_prim_param(a, th1);
        let p2 = map_angle_to_prim_param(b, th2);
        if let (Some(v1), Some(v2)) = (p1, p2) {
            sa.push(v1);
            sb.push(v2);
        }
    }
}

fn record_arc_endpoint_splits(src: Prim, target: Prim, target_splits: &mut Vec<f64>) {
    if let Prim::Arc {
        start_angle,
        delta,
        ccw,
        ..
    } = src
    {
        let sign = if ccw { 1.0 } else { -1.0 };
        for th in [start_angle, start_angle + sign * delta] {
            if let Some(u) = map_angle_to_prim_param(target, th) {
                target_splits.push(u);
            }
        }
    }
}

fn map_angle_to_prim_param(prim: Prim, theta: f64) -> Option<f64> {
    match prim {
        Prim::Circle { .. } => Some(normalize_angle(theta)),
        Prim::Arc {
            radius,
            start_angle,
            delta,
            ccw,
            ..
        } => angle_on_arc(theta, radius, start_angle, delta, ccw),
        Prim::Line { .. } => None,
    }
}

fn angle_on_arc(theta: f64, radius: f64, start_angle: f64, delta: f64, ccw: bool) -> Option<f64> {
    let tol_ang = INTERSECTION_TOL_MM / radius;
    let mut offset = if ccw {
        (theta - start_angle).rem_euclid(TAU)
    } else {
        (start_angle - theta).rem_euclid(TAU)
    };
    if offset > TAU - tol_ang {
        offset -= TAU;
    }
    if offset >= -tol_ang && offset <= delta + tol_ang {
        Some((offset / delta).clamp(0.0, 1.0))
    } else {
        None
    }
}

fn trace_dcel_faces(sub_curves: &[SubCurve]) -> Vec<CandidateLoop> {
    if sub_curves.is_empty() {
        return Vec::new();
    }

    let mut verts: Vec<[f64; 2]> = Vec::new();
    let mut edges: Vec<Edge> = Vec::with_capacity(sub_curves.len());

    for &sc in sub_curves {
        let (p0, p1) = sc.endpoints();
        let u = snap_vertex(&mut verts, p0);
        let v = snap_vertex(&mut verts, p1);
        if u == v {
            continue;
        }
        // Deduplicate overlapping identical undirected edges (keep smallest (entity_id, seg_idx))
        let mid = sc.midpoint();
        if let Some(existing) = edges.iter_mut().find(|e| {
            ((e.u == u && e.v == v) || (e.u == v && e.v == u))
                && dist2(e.curve.midpoint(), mid) <= VERTEX_SNAP_TOL_MM
        }) {
            if sc.tag() < existing.curve.tag() {
                existing.u = u;
                existing.v = v;
                existing.curve = sc;
            }
            continue;
        }
        edges.push(Edge {
            u,
            v,
            curve: sc,
            alive: true,
        });
    }

    // Iteratively prune degree-1 dangling filaments
    loop {
        let mut degree = vec![0usize; verts.len()];
        for e in &edges {
            if e.alive {
                degree[e.u] += 1;
                degree[e.v] += 1;
            }
        }
        let mut pruned_any = false;
        for e in &mut edges {
            if e.alive && (degree[e.u] <= 1 || degree[e.v] <= 1) {
                e.alive = false;
                pruned_any = true;
            }
        }
        if !pruned_any {
            break;
        }
    }

    let mut half_edges = Vec::new();
    let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); verts.len()];

    for e in &edges {
        if !e.alive {
            continue;
        }
        let fwd_idx = half_edges.len();
        let rev_idx = fwd_idx + 1;
        let (ang_f, kap_f) = e.curve.outgoing_angle_and_curvature(true);
        let (ang_r, kap_r) = e.curve.outgoing_angle_and_curvature(false);
        let fwd_curve = e.curve.to_profile_curve(verts[e.u], verts[e.v]);
        let rev_curve = reverse_profile_curve(fwd_curve);

        half_edges.push(HalfEdge {
            dest: e.v,
            twin: rev_idx,
            out_angle: ang_f,
            curvature: kap_f,
            curve: fwd_curve,
        });
        half_edges.push(HalfEdge {
            dest: e.u,
            twin: fwd_idx,
            out_angle: ang_r,
            curvature: kap_r,
            curve: rev_curve,
        });

        outgoing[e.u].push(fwd_idx);
        outgoing[e.v].push(rev_idx);
    }

    if half_edges.is_empty() {
        return Vec::new();
    }

    for list in &mut outgoing {
        sort_outgoing_half_edges_ccw(list, &half_edges);
    }

    let mut pos_in_outgoing = vec![0usize; half_edges.len()];
    for list in &outgoing {
        for (pos, &he_idx) in list.iter().enumerate() {
            pos_in_outgoing[he_idx] = pos;
        }
    }

    let mut visited = vec![false; half_edges.len()];
    let mut loops = Vec::new();

    for start_he in 0..half_edges.len() {
        if visited[start_he] {
            continue;
        }
        let mut cycle = Vec::new();
        let mut cur = start_he;
        let mut valid = true;
        while !visited[cur] {
            visited[cur] = true;
            cycle.push(cur);
            let twin = half_edges[cur].twin;
            let v = half_edges[cur].dest;
            let list = &outgoing[v];
            if list.len() < 2 {
                valid = false;
                break;
            }
            let pos = pos_in_outgoing[twin];
            let next_pos = if pos == 0 { list.len() - 1 } else { pos - 1 };
            cur = list[next_pos];
        }
        if !valid || cur != start_he || cycle.is_empty() {
            continue;
        }

        let curves: Vec<ProfileCurve2D> = cycle.iter().map(|&idx| half_edges[idx].curve).collect();
        let signed_area = loop_signed_area(&curves);
        if signed_area > 1e-8 {
            let poly = tessellate_loop_polygon(&curves);
            let bbox = compute_bbox(&poly);
            loops.push(CandidateLoop {
                curves,
                area: signed_area,
                bbox,
                poly,
            });
        }
    }

    loops
}

fn snap_vertex(verts: &mut Vec<[f64; 2]>, pt: [f64; 2]) -> usize {
    for (idx, &v) in verts.iter().enumerate() {
        if dist2(v, pt) <= VERTEX_SNAP_TOL_MM {
            return idx;
        }
    }
    let idx = verts.len();
    verts.push(pt);
    idx
}

/// Sorts outgoing half-edges at a DCEL vertex CCW by circular angle cluster, then curvature.
///
/// Pre-clustering consecutive edges within `ANGLE_TIE_TOL_RAD` (including across `TAU -> 0`)
/// before sorting each cluster by `curvature.total_cmp` preserves strict weak ordering and
/// avoids `0 / TAU` seam wraparound inversion.
fn sort_outgoing_half_edges_ccw(list: &mut [usize], half_edges: &[HalfEdge]) {
    if list.len() <= 1 {
        return;
    }

    list.sort_by(|&a, &b| half_edges[a].out_angle.total_cmp(&half_edges[b].out_angle));

    let sort_by_curvature = |slice: &mut [usize]| {
        slice.sort_by(|&a, &b| half_edges[a].curvature.total_cmp(&half_edges[b].curvature));
    };

    let n = list.len();
    let first_split = (1..n).find(|&i| {
        half_edges[list[i]].out_angle - half_edges[list[i - 1]].out_angle > ANGLE_TIE_TOL_RAD
    });

    let Some(split_idx) = first_split else {
        sort_by_curvature(list);
        return;
    };

    let wrap_gap = circular_forward_diff(
        half_edges[list[n - 1]].out_angle,
        half_edges[list[0]].out_angle,
    );
    if wrap_gap <= ANGLE_TIE_TOL_RAD {
        // Rotate so a cluster bridging the TAU -> 0 seam becomes contiguous.
        list.rotate_left(split_idx);
    }

    let mut cluster_start = 0usize;
    for i in 1..n {
        let gap = circular_forward_diff(
            half_edges[list[i - 1]].out_angle,
            half_edges[list[i]].out_angle,
        );
        if gap > ANGLE_TIE_TOL_RAD {
            sort_by_curvature(&mut list[cluster_start..i]);
            cluster_start = i;
        }
    }
    sort_by_curvature(&mut list[cluster_start..n]);
}

#[inline]
fn circular_forward_diff(prev: f64, next: f64) -> f64 {
    if next >= prev {
        next - prev
    } else {
        TAU - prev + next
    }
}

fn reverse_profile_curve(curve: ProfileCurve2D) -> ProfileCurve2D {
    match curve {
        ProfileCurve2D::Line {
            p0,
            p1,
            entity_id,
            seg_idx,
        } => ProfileCurve2D::Line {
            p0: p1,
            p1: p0,
            entity_id,
            seg_idx,
        },
        ProfileCurve2D::Arc {
            center,
            radius,
            start_angle,
            end_angle,
            ccw,
            entity_id,
            seg_idx,
        } => ProfileCurve2D::Arc {
            center,
            radius,
            start_angle: end_angle,
            end_angle: start_angle,
            ccw: !ccw,
            entity_id,
            seg_idx,
        },
        ProfileCurve2D::Circle { .. } => curve,
    }
}

fn reverse_loop_to_cw(curves: &[ProfileCurve2D]) -> Vec<ProfileCurve2D> {
    if curves.len() == 1 && matches!(curves[0], ProfileCurve2D::Circle { .. }) {
        return curves.to_vec();
    }
    curves
        .iter()
        .rev()
        .copied()
        .map(reverse_profile_curve)
        .collect()
}

fn loop_signed_area(curves: &[ProfileCurve2D]) -> f64 {
    let mut twice_area = 0.0;
    for &c in curves {
        match c {
            ProfileCurve2D::Line { p0, p1, .. } => {
                twice_area += p0[0] * p1[1] - p1[0] * p0[1];
            }
            ProfileCurve2D::Circle { radius, .. } => {
                twice_area += 2.0 * PI * radius * radius;
            }
            ProfileCurve2D::Arc {
                center,
                radius,
                start_angle,
                end_angle,
                ccw,
                ..
            } => {
                let delta = arc_sweep(start_angle, end_angle, ccw);
                let sign = if ccw { 1.0 } else { -1.0 };
                let a0 = start_angle;
                let a1 = start_angle + sign * delta;
                twice_area += center[0] * radius * (a1.sin() - a0.sin())
                    - center[1] * radius * (a1.cos() - a0.cos())
                    + radius * radius * (a1 - a0);
            }
        }
    }
    0.5 * twice_area
}

fn tessellate_loop_polygon(curves: &[ProfileCurve2D]) -> Vec<[f64; 2]> {
    let mut pts = Vec::new();
    for &c in curves {
        match c {
            ProfileCurve2D::Line { p0, .. } => {
                pts.push(p0);
            }
            ProfileCurve2D::Circle { center, radius, .. } => {
                let steps = 64usize;
                for s in 0..steps {
                    let ang = TAU * (s as f64) / (steps as f64);
                    pts.push([
                        center[0] + radius * ang.cos(),
                        center[1] + radius * ang.sin(),
                    ]);
                }
            }
            ProfileCurve2D::Arc {
                center,
                radius,
                start_angle,
                end_angle,
                ccw,
                ..
            } => {
                let delta = arc_sweep(start_angle, end_angle, ccw);
                let sign = if ccw { 1.0 } else { -1.0 };
                let steps = ((delta / 0.05).ceil() as usize).max(16);
                for s in 0..steps {
                    let ang = start_angle + sign * delta * (s as f64) / (steps as f64);
                    pts.push([
                        center[0] + radius * ang.cos(),
                        center[1] + radius * ang.sin(),
                    ]);
                }
            }
        }
    }
    pts
}

fn compute_bbox(poly: &[[f64; 2]]) -> [f64; 4] {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for &[x, y] in poly {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    [min_x, min_y, max_x, max_y]
}

fn assemble_nested_profiles(mut loops: Vec<CandidateLoop>) -> Vec<ExtractedProfile> {
    loops.sort_by(|a, b| a.area.total_cmp(&b.area));
    let n = loops.len();
    let mut parent: Vec<Option<usize>> = vec![None; n];
    let mut depth: Vec<usize> = vec![0; n];

    for i in 0..n {
        let mut enclosing_count = 0usize;
        let mut immediate_parent = None;
        for j in (i + 1)..n {
            if loops[j].area <= loops[i].area + 1e-6 {
                continue;
            }
            if !bbox_contains(loops[j].bbox, loops[i].bbox) {
                continue;
            }
            if loop_contains_loop(&loops[j], &loops[i]) {
                enclosing_count += 1;
                if immediate_parent.is_none() {
                    immediate_parent = Some(j);
                }
            }
        }
        depth[i] = enclosing_count;
        parent[i] = immediate_parent;
    }

    let mut holes_for_outer: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n {
        if !depth[i].is_multiple_of(2) {
            if let Some(p) = parent[i] {
                holes_for_outer.entry(p).or_default().push(i);
            }
        }
    }

    let mut out = Vec::new();
    for i in 0..n {
        if !depth[i].is_multiple_of(2) {
            continue;
        }
        let outer_loop = ProfileLoop2D {
            curves: loops[i].curves.clone(),
        };
        let id = compute_profile_id(&outer_loop);
        let mut net_area = loops[i].area;
        let mut hole_loops = Vec::new();
        if let Some(hole_indices) = holes_for_outer.get(&i) {
            for &h_idx in hole_indices {
                net_area -= loops[h_idx].area;
                hole_loops.push(ProfileLoop2D {
                    curves: reverse_loop_to_cw(&loops[h_idx].curves),
                });
            }
        }
        out.push(ExtractedProfile {
            id,
            area_mm2: net_area.max(0.0),
            profile: Profile2D {
                outer: outer_loop,
                holes: hole_loops,
            },
        });
    }

    out.sort_by(|a, b| {
        b.area_mm2
            .total_cmp(&a.area_mm2)
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

fn bbox_contains(outer: [f64; 4], inner: [f64; 4]) -> bool {
    inner[0] >= outer[0] - 1e-4
        && inner[1] >= outer[1] - 1e-4
        && inner[2] <= outer[2] + 1e-4
        && inner[3] <= outer[3] + 1e-4
}

fn loop_contains_loop(outer: &CandidateLoop, inner: &CandidateLoop) -> bool {
    for pt in sample_interior_candidates(inner) {
        if point_dist_to_loop(pt, outer) > 1e-5 {
            return point_in_loop(pt, outer);
        }
    }
    false
}

fn sample_interior_candidates(lp: &CandidateLoop) -> Vec<[f64; 2]> {
    let mut pts = Vec::new();
    let mut inward_pts = Vec::new();
    for &c in &lp.curves {
        match c {
            ProfileCurve2D::Line { p0, p1, .. } => {
                let mid = [0.5 * (p0[0] + p1[0]), 0.5 * (p0[1] + p1[1])];
                pts.push(mid);
                let len = dist2(p0, p1);
                if len > 1e-4 {
                    let nx = -(p1[1] - p0[1]) / len;
                    let ny = (p1[0] - p0[0]) / len;
                    inward_pts.push([mid[0] + 1e-3 * nx, mid[1] + 1e-3 * ny]);
                }
            }
            ProfileCurve2D::Circle { center, radius, .. } => {
                for ang in [0.37_f64, 1.93, 3.51, 5.12] {
                    pts.push([
                        center[0] + radius * ang.cos(),
                        center[1] + radius * ang.sin(),
                    ]);
                }
                inward_pts.push(center);
            }
            ProfileCurve2D::Arc {
                center,
                radius,
                start_angle,
                end_angle,
                ccw,
                ..
            } => {
                let delta = arc_sweep(start_angle, end_angle, ccw);
                let sign = if ccw { 1.0 } else { -1.0 };
                let mid = start_angle + sign * 0.5 * delta;
                pts.push([
                    center[0] + radius * mid.cos(),
                    center[1] + radius * mid.sin(),
                ]);
                let inward_r = (radius - 1e-3 * sign).max(1e-4);
                inward_pts.push([
                    center[0] + inward_r * mid.cos(),
                    center[1] + inward_r * mid.sin(),
                ]);
            }
        }
    }
    pts.extend(inward_pts);
    pts
}

fn point_dist_to_loop(pt: [f64; 2], lp: &CandidateLoop) -> f64 {
    if lp.curves.len() == 1 {
        if let ProfileCurve2D::Circle { center, radius, .. } = lp.curves[0] {
            return (dist2(pt, center) - radius).abs();
        }
    }
    let m = lp.poly.len();
    if m < 2 {
        return f64::INFINITY;
    }
    let mut best = f64::INFINITY;
    for i in 0..m {
        let a = lp.poly[i];
        let b = lp.poly[(i + 1) % m];
        best = best.min(point_to_segment_dist(pt, a, b));
    }
    best
}

fn point_to_segment_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let l2 = dx * dx + dy * dy;
    if l2 <= 1e-18 {
        return dist2(p, a);
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0);
    dist2(p, [a[0] + t * dx, a[1] + t * dy])
}

fn point_in_loop(pt: [f64; 2], lp: &CandidateLoop) -> bool {
    if lp.curves.len() == 1 {
        if let ProfileCurve2D::Circle { center, radius, .. } = lp.curves[0] {
            return dist2(pt, center) < radius - 1e-6;
        }
    }
    let m = lp.poly.len();
    if m < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = m - 1;
    for i in 0..m {
        let pi = lp.poly[i];
        let pj = lp.poly[j];
        let crosses_y = (pi[1] > pt[1]) != (pj[1] > pt[1]);
        if crosses_y {
            let x_intersect = (pj[0] - pi[0]) * (pt[1] - pi[1]) / (pj[1] - pi[1]) + pi[0];
            if pt[0] < x_intersect {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

fn compute_profile_id(outer: &ProfileLoop2D) -> ProfileId {
    let mut tags: Vec<(u32, u32)> = outer
        .curves
        .iter()
        .map(|c| match *c {
            ProfileCurve2D::Line {
                entity_id, seg_idx, ..
            }
            | ProfileCurve2D::Circle {
                entity_id, seg_idx, ..
            }
            | ProfileCurve2D::Arc {
                entity_id, seg_idx, ..
            } => (entity_id, seg_idx),
        })
        .collect();
    tags.sort_unstable();

    let mut hash = FNV_OFFSET_BASIS;
    for (entity_id, seg_idx) in tags {
        for byte in entity_id.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(FNV_PRIME);
        }
        for byte in seg_idx.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(FNV_PRIME);
        }
    }
    ProfileId(format!("prof_{hash:016x}"))
}

#[inline]
fn arc_sweep(start_angle: f64, end_angle: f64, ccw: bool) -> f64 {
    if ccw {
        (end_angle - start_angle).rem_euclid(TAU)
    } else {
        (start_angle - end_angle).rem_euclid(TAU)
    }
}

#[inline]
fn normalize_angle(a: f64) -> f64 {
    let r = a.rem_euclid(TAU);
    if r >= TAU - 1e-9 {
        0.0
    } else {
        r
    }
}

#[inline]
fn dist2(a: [f64; 2], b: [f64; 2]) -> f64 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

#[inline]
fn lerp2(a: [f64; 2], b: [f64; 2], t: f64) -> [f64; 2] {
    [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]
}

#[inline]
fn dot2(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

#[inline]
fn cross2(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_he(out_angle: f64, curvature: f64) -> HalfEdge {
        HalfEdge {
            dest: 0,
            twin: 0,
            out_angle,
            curvature,
            curve: ProfileCurve2D::Line {
                p0: [0.0, 0.0],
                p1: [1.0, 0.0],
                entity_id: 1,
                seg_idx: 0,
            },
        }
    }

    fn canonical_cyclic(order: &[usize], anchor: usize) -> Vec<usize> {
        let pos = order.iter().position(|&x| x == anchor).unwrap();
        let mut rotated = order.to_vec();
        rotated.rotate_left(pos);
        rotated
    }

    fn all_permutations(items: &[usize]) -> Vec<Vec<usize>> {
        if items.len() <= 1 {
            return vec![items.to_vec()];
        }
        let mut out = Vec::new();
        for i in 0..items.len() {
            let mut rest = items.to_vec();
            let head = rest.remove(i);
            for mut tail in all_permutations(&rest) {
                tail.insert(0, head);
                out.push(tail);
            }
        }
        out
    }

    #[test]
    fn sort_outgoing_merges_tau_seam_and_is_permutation_invariant() {
        // 0: downward arc at 0.0 (-0.005)
        // 1: perturbed line at TAU - 5e-8 (0.0)
        // 2: upward shallow arc at 0.0 (+0.0025)
        // 3: transverse edge at pi/2 (0.0)
        // 4: transverse edge at 3*pi/2 (0.0)
        let hes = vec![
            dummy_he(0.0, -0.005),
            dummy_he(TAU - 5e-8, 0.0),
            dummy_he(0.0, 0.0025),
            dummy_he(FRAC_PI_2, 0.0),
            dummy_he(3.0 * FRAC_PI_2, 0.0),
        ];
        for perm in all_permutations(&[0, 1, 2, 3, 4]) {
            let mut list = perm;
            sort_outgoing_half_edges_ccw(&mut list, &hes);
            assert_eq!(canonical_cyclic(&list, 0), vec![0, 1, 2, 3, 4]);
        }
    }

    #[test]
    fn sort_outgoing_handles_nontransitive_7e8_chain_both_normal_and_wrapped() {
        // Non-wrapping chain: 0.0 (+0.01), 7e-8 (+0.005), 1.4e-7 (0.0), plus pi (0.0)
        let hes_normal = vec![
            dummy_he(0.0, 0.01),
            dummy_he(7e-8, 0.005),
            dummy_he(1.4e-7, 0.0),
            dummy_he(PI, 0.0),
        ];
        for perm in all_permutations(&[0, 1, 2, 3]) {
            let mut list = perm;
            sort_outgoing_half_edges_ccw(&mut list, &hes_normal);
            assert_eq!(canonical_cyclic(&list, 2), vec![2, 1, 0, 3]);
        }

        // Wrapped chain across 0/TAU: TAU - 7e-8 (+0.01), 0.0 (+0.005), 7e-8 (0.0), plus pi (0.0)
        let hes_wrapped = vec![
            dummy_he(TAU - 7e-8, 0.01),
            dummy_he(0.0, 0.005),
            dummy_he(7e-8, 0.0),
            dummy_he(PI, 0.0),
        ];
        for perm in all_permutations(&[0, 1, 2, 3]) {
            let mut list = perm;
            sort_outgoing_half_edges_ccw(&mut list, &hes_wrapped);
            assert_eq!(canonical_cyclic(&list, 2), vec![2, 1, 0, 3]);
        }
    }

    #[test]
    fn sort_outgoing_preserves_cyclic_angle_order_on_equal_curvature_seam() {
        // Same curvature (0.0) within tolerance across TAU -> 0 seam, plus pi/2
        let hes = vec![
            dummy_he(5e-8, 0.0),
            dummy_he(TAU - 5e-8, 0.0),
            dummy_he(0.0, 0.0),
            dummy_he(FRAC_PI_2, 0.0),
        ];
        let mut list = vec![0, 1, 2, 3];
        sort_outgoing_half_edges_ccw(&mut list, &hes);
        assert_eq!(canonical_cyclic(&list, 1), vec![1, 2, 0, 3]);
    }
}
