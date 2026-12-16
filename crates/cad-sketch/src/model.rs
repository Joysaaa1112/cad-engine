use std::collections::HashMap;

use cad_types::{deg_to_rad, LINEAR_TOLERANCE_MM};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Unique identifier for a 2D sketch entity within a [`SketchDoc`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub struct EntityId(pub u32);

/// Unique identifier for a 2D geometric or dimensional constraint within a [`SketchDoc`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub struct ConstraintId(pub u32);

/// Dimensional constraint value that can either be a literal number or reference a parameter name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum DimValue {
    Literal(f64),
    Param(String),
}

impl DimValue {
    /// Resolves this dimensional value using the supplied parameter map.
    pub fn resolve(&self, params: &HashMap<String, f64>) -> Result<f64, String> {
        match self {
            Self::Literal(v) => {
                if v.is_finite() {
                    Ok(*v)
                } else {
                    Err(format!("dimension literal must be finite, got {v}"))
                }
            }
            Self::Param(name) => {
                let v = params
                    .get(name)
                    .copied()
                    .ok_or_else(|| format!("missing sketch parameter '{name}'"))?;
                if v.is_finite() {
                    Ok(v)
                } else {
                    Err(format!("sketch parameter '{name}' must be finite, got {v}"))
                }
            }
        }
    }

    fn initial_guess(&self, fallback: f64) -> f64 {
        match self {
            Self::Literal(v) if v.is_finite() && *v > LINEAR_TOLERANCE_MM => *v,
            _ => fallback,
        }
    }
}

/// Parametric 2D sketch geometry primitives in canonical millimeters (`mm`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum SketchEntity {
    /// A 2D point in the sketch plane with initial `(x, y)` coordinates in `mm`.
    Point {
        id: EntityId,
        x: f64,
        y: f64,
        #[serde(default)]
        construction: bool,
    },
    /// A line segment connecting two `Point` entities.
    Line {
        id: EntityId,
        start: EntityId,
        end: EntityId,
        #[serde(default)]
        construction: bool,
    },
    /// A circle centered on a `Point` entity with initial `radius` in `mm`.
    Circle {
        id: EntityId,
        center: EntityId,
        radius: f64,
        #[serde(default)]
        construction: bool,
    },
    /// A circular arc connecting `start` and `end` points around `center`.
    Arc {
        id: EntityId,
        center: EntityId,
        start: EntityId,
        end: EntityId,
        ccw: bool,
        #[serde(default)]
        construction: bool,
    },
}

impl SketchEntity {
    /// Returns the entity identifier.
    pub fn id(&self) -> EntityId {
        match *self {
            Self::Point { id, .. }
            | Self::Line { id, .. }
            | Self::Circle { id, .. }
            | Self::Arc { id, .. } => id,
        }
    }

    /// Returns whether this entity is marked as construction geometry.
    pub fn is_construction(&self) -> bool {
        match *self {
            Self::Point { construction, .. }
            | Self::Line { construction, .. }
            | Self::Circle { construction, .. }
            | Self::Arc { construction, .. } => construction,
        }
    }
}

/// Parametric 2D sketch constraints referencing [`SketchEntity`] items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum SketchConstraint {
    /// Fixes a `Point` entity at its input `(x, y)` coordinates.
    FixPoint { id: ConstraintId, point: EntityId },
    /// Constrains two `Point` entities to be coincident.
    Coincident {
        id: ConstraintId,
        p1: EntityId,
        p2: EntityId,
    },
    /// Constrains two `Point` entities to share the same Y coordinate.
    Horizontal {
        id: ConstraintId,
        p1: EntityId,
        p2: EntityId,
    },
    /// Constrains two `Point` entities to share the same X coordinate.
    Vertical {
        id: ConstraintId,
        p1: EntityId,
        p2: EntityId,
    },
    /// Constrains two `Line` entities to be parallel.
    Parallel {
        id: ConstraintId,
        line1: EntityId,
        line2: EntityId,
    },
    /// Constrains two `Line` entities to be perpendicular.
    Perpendicular {
        id: ConstraintId,
        line1: EntityId,
        line2: EntityId,
    },
    /// Constrains two entities (line-arc, line-circle, arc-arc, circle-circle, arc-circle) to be tangent.
    Tangent {
        id: ConstraintId,
        e1: EntityId,
        e2: EntityId,
    },
    /// Constrains the centers of two `Circle`/`Arc` entities to be coincident.
    Concentric {
        id: ConstraintId,
        c1: EntityId,
        c2: EntityId,
    },
    /// Constrains two `Line` lengths or two `Circle`/`Arc` radii to be equal.
    Equal {
        id: ConstraintId,
        e1: EntityId,
        e2: EntityId,
    },
    /// Constrains a `Point` entity to lie at the midpoint of a `Line`.
    Midpoint {
        id: ConstraintId,
        point: EntityId,
        line: EntityId,
    },
    /// Constrains two `Point` entities to be symmetric about a `Line`.
    Symmetric {
        id: ConstraintId,
        p1: EntityId,
        p2: EntityId,
        axis_line: EntityId,
    },
    /// Constrains a `Point` entity to lie on a `Line`, `Circle`, or `Arc`.
    PointOnEntity {
        id: ConstraintId,
        point: EntityId,
        entity: EntityId,
    },
    /// Constrains the Euclidean distance between two `Point` entities in `mm`.
    Distance {
        id: ConstraintId,
        p1: EntityId,
        p2: EntityId,
        value: DimValue,
    },
    /// Constrains the signed horizontal X distance from `p1` to `p2` in `mm`.
    DistanceX {
        id: ConstraintId,
        p1: EntityId,
        p2: EntityId,
        value: DimValue,
    },
    /// Constrains the signed vertical Y distance from `p1` to `p2` in `mm`.
    DistanceY {
        id: ConstraintId,
        p1: EntityId,
        p2: EntityId,
        value: DimValue,
    },
    /// Constrains the perpendicular distance from a `Point` to a `Line` in `mm`.
    PointLineDistance {
        id: ConstraintId,
        point: EntityId,
        line: EntityId,
        value: DimValue,
    },
    /// Constrains the angle between two `Line` entities in degrees.
    Angle {
        id: ConstraintId,
        line1: EntityId,
        line2: EntityId,
        value_deg: DimValue,
    },
    /// Constrains the radius of a `Circle` or `Arc` entity in `mm`.
    Radius {
        id: ConstraintId,
        circle: EntityId,
        value: DimValue,
    },
    /// Constrains the diameter of a `Circle` or `Arc` entity in `mm`.
    Diameter {
        id: ConstraintId,
        circle: EntityId,
        value: DimValue,
    },
}

impl SketchConstraint {
    /// Returns the constraint identifier.
    pub fn id(&self) -> ConstraintId {
        match *self {
            Self::FixPoint { id, .. }
            | Self::Coincident { id, .. }
            | Self::Horizontal { id, .. }
            | Self::Vertical { id, .. }
            | Self::Parallel { id, .. }
            | Self::Perpendicular { id, .. }
            | Self::Tangent { id, .. }
            | Self::Concentric { id, .. }
            | Self::Equal { id, .. }
            | Self::Midpoint { id, .. }
            | Self::Symmetric { id, .. }
            | Self::PointOnEntity { id, .. }
            | Self::Distance { id, .. }
            | Self::DistanceX { id, .. }
            | Self::DistanceY { id, .. }
            | Self::PointLineDistance { id, .. }
            | Self::Angle { id, .. }
            | Self::Radius { id, .. }
            | Self::Diameter { id, .. } => id,
        }
    }
}

/// High-level parametric 2D sketch macro templates expanded into entities and constraints.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum SketchMacro {
    RectangleCorner {
        x0: f64,
        y0: f64,
        width: DimValue,
        height: DimValue,
        #[serde(default)]
        construction: bool,
    },
    RectangleCenter {
        cx: f64,
        cy: f64,
        width: DimValue,
        height: DimValue,
        #[serde(default)]
        construction: bool,
    },
    SlotStraight {
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
        radius: DimValue,
        #[serde(default)]
        construction: bool,
    },
    Polygon {
        cx: f64,
        cy: f64,
        radius: DimValue,
        sides: u32,
        rotation_deg: f64,
        #[serde(default)]
        construction: bool,
    },
}

/// Self-contained 2D parametric sketch specification passed to a [`crate::SketchSolver`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SketchDoc {
    pub entities: Vec<SketchEntity>,
    pub constraints: Vec<SketchConstraint>,
}

struct IdAllocator {
    next_eid: u32,
    next_cid: u32,
}

impl IdAllocator {
    fn from_doc(doc: &SketchDoc) -> Self {
        let max_eid = doc.entities.iter().map(|e| e.id().0).max().unwrap_or(0);
        let max_cid = doc.constraints.iter().map(|c| c.id().0).max().unwrap_or(0);
        Self {
            next_eid: max_eid.saturating_add(1),
            next_cid: max_cid.saturating_add(1),
        }
    }

    fn alloc_entity(&mut self) -> EntityId {
        let id = EntityId(self.next_eid);
        self.next_eid = self.next_eid.saturating_add(1);
        id
    }

    fn alloc_constraint(&mut self) -> ConstraintId {
        let id = ConstraintId(self.next_cid);
        self.next_cid = self.next_cid.saturating_add(1);
        id
    }
}

impl SketchDoc {
    /// Expands a high-level [`SketchMacro`] into fully constrained entities and constraints.
    ///
    /// Returns the newly created [`EntityId`]s in creation order.
    pub fn expand_macro(&mut self, m: &SketchMacro) -> Vec<EntityId> {
        let mut alloc = IdAllocator::from_doc(self);
        let mut created = Vec::new();

        match m {
            SketchMacro::RectangleCorner {
                x0,
                y0,
                width,
                height,
                construction,
            } => {
                let w = width.initial_guess(10.0);
                let h = height.initial_guess(10.0);
                let p0 = alloc.alloc_entity();
                let p1 = alloc.alloc_entity();
                let p2 = alloc.alloc_entity();
                let p3 = alloc.alloc_entity();
                let l0 = alloc.alloc_entity();
                let l1 = alloc.alloc_entity();
                let l2 = alloc.alloc_entity();
                let l3 = alloc.alloc_entity();

                let new_entities = [
                    SketchEntity::Point {
                        id: p0,
                        x: *x0,
                        y: *y0,
                        construction: *construction,
                    },
                    SketchEntity::Point {
                        id: p1,
                        x: *x0 + w,
                        y: *y0,
                        construction: *construction,
                    },
                    SketchEntity::Point {
                        id: p2,
                        x: *x0 + w,
                        y: *y0 + h,
                        construction: *construction,
                    },
                    SketchEntity::Point {
                        id: p3,
                        x: *x0,
                        y: *y0 + h,
                        construction: *construction,
                    },
                    SketchEntity::Line {
                        id: l0,
                        start: p0,
                        end: p1,
                        construction: *construction,
                    },
                    SketchEntity::Line {
                        id: l1,
                        start: p1,
                        end: p2,
                        construction: *construction,
                    },
                    SketchEntity::Line {
                        id: l2,
                        start: p2,
                        end: p3,
                        construction: *construction,
                    },
                    SketchEntity::Line {
                        id: l3,
                        start: p3,
                        end: p0,
                        construction: *construction,
                    },
                ];
                created.extend(new_entities.iter().map(SketchEntity::id));
                self.entities.extend(new_entities);

                self.push_rect_constraints(&mut alloc, [p0, p1, p2, p3], width, height);
                self.constraints.push(SketchConstraint::FixPoint {
                    id: alloc.alloc_constraint(),
                    point: p0,
                });
            }
            SketchMacro::RectangleCenter {
                cx,
                cy,
                width,
                height,
                construction,
            } => {
                let w = width.initial_guess(10.0);
                let h = height.initial_guess(10.0);
                let hw = 0.5 * w;
                let hh = 0.5 * h;

                let pc = alloc.alloc_entity();
                let p0 = alloc.alloc_entity();
                let p1 = alloc.alloc_entity();
                let p2 = alloc.alloc_entity();
                let p3 = alloc.alloc_entity();
                let l0 = alloc.alloc_entity();
                let l1 = alloc.alloc_entity();
                let l2 = alloc.alloc_entity();
                let l3 = alloc.alloc_entity();
                let diag = alloc.alloc_entity();

                let new_entities = [
                    SketchEntity::Point {
                        id: pc,
                        x: *cx,
                        y: *cy,
                        construction: true,
                    },
                    SketchEntity::Point {
                        id: p0,
                        x: *cx - hw,
                        y: *cy - hh,
                        construction: *construction,
                    },
                    SketchEntity::Point {
                        id: p1,
                        x: *cx + hw,
                        y: *cy - hh,
                        construction: *construction,
                    },
                    SketchEntity::Point {
                        id: p2,
                        x: *cx + hw,
                        y: *cy + hh,
                        construction: *construction,
                    },
                    SketchEntity::Point {
                        id: p3,
                        x: *cx - hw,
                        y: *cy + hh,
                        construction: *construction,
                    },
                    SketchEntity::Line {
                        id: l0,
                        start: p0,
                        end: p1,
                        construction: *construction,
                    },
                    SketchEntity::Line {
                        id: l1,
                        start: p1,
                        end: p2,
                        construction: *construction,
                    },
                    SketchEntity::Line {
                        id: l2,
                        start: p2,
                        end: p3,
                        construction: *construction,
                    },
                    SketchEntity::Line {
                        id: l3,
                        start: p3,
                        end: p0,
                        construction: *construction,
                    },
                    SketchEntity::Line {
                        id: diag,
                        start: p0,
                        end: p2,
                        construction: true,
                    },
                ];
                created.extend(new_entities.iter().map(SketchEntity::id));
                self.entities.extend(new_entities);

                self.push_rect_constraints(&mut alloc, [p0, p1, p2, p3], width, height);
                self.constraints.extend([
                    SketchConstraint::FixPoint {
                        id: alloc.alloc_constraint(),
                        point: pc,
                    },
                    SketchConstraint::Midpoint {
                        id: alloc.alloc_constraint(),
                        point: pc,
                        line: diag,
                    },
                ]);
            }
            SketchMacro::SlotStraight {
                x0,
                y0,
                x1,
                y1,
                radius,
                construction,
            } => {
                let dx = *x1 - *x0;
                let dy = *y1 - *y0;
                let len = dx.hypot(dy);
                if len < LINEAR_TOLERANCE_MM {
                    return created;
                }
                let ux = dx / len;
                let uy = dy / len;
                // Right-hand unit normal so p0->p1->p2->p3 is CCW
                let nx = uy;
                let ny = -ux;
                let r = radius.initial_guess(5.0);

                let c0 = alloc.alloc_entity();
                let c1 = alloc.alloc_entity();
                let p0 = alloc.alloc_entity();
                let p1 = alloc.alloc_entity();
                let p2 = alloc.alloc_entity();
                let p3 = alloc.alloc_entity();
                let l0 = alloc.alloc_entity();
                let arc1 = alloc.alloc_entity();
                let l1 = alloc.alloc_entity();
                let arc0 = alloc.alloc_entity();

                let new_entities = [
                    SketchEntity::Point {
                        id: c0,
                        x: *x0,
                        y: *y0,
                        construction: true,
                    },
                    SketchEntity::Point {
                        id: c1,
                        x: *x1,
                        y: *y1,
                        construction: true,
                    },
                    SketchEntity::Point {
                        id: p0,
                        x: *x0 + r * nx,
                        y: *y0 + r * ny,
                        construction: *construction,
                    },
                    SketchEntity::Point {
                        id: p1,
                        x: *x1 + r * nx,
                        y: *y1 + r * ny,
                        construction: *construction,
                    },
                    SketchEntity::Point {
                        id: p2,
                        x: *x1 - r * nx,
                        y: *y1 - r * ny,
                        construction: *construction,
                    },
                    SketchEntity::Point {
                        id: p3,
                        x: *x0 - r * nx,
                        y: *y0 - r * ny,
                        construction: *construction,
                    },
                    SketchEntity::Line {
                        id: l0,
                        start: p0,
                        end: p1,
                        construction: *construction,
                    },
                    SketchEntity::Arc {
                        id: arc1,
                        center: c1,
                        start: p1,
                        end: p2,
                        ccw: true,
                        construction: *construction,
                    },
                    SketchEntity::Line {
                        id: l1,
                        start: p2,
                        end: p3,
                        construction: *construction,
                    },
                    SketchEntity::Arc {
                        id: arc0,
                        center: c0,
                        start: p3,
                        end: p0,
                        ccw: true,
                        construction: *construction,
                    },
                ];
                created.extend(new_entities.iter().map(SketchEntity::id));
                self.entities.extend(new_entities);

                self.constraints.extend([
                    SketchConstraint::FixPoint {
                        id: alloc.alloc_constraint(),
                        point: c0,
                    },
                    SketchConstraint::FixPoint {
                        id: alloc.alloc_constraint(),
                        point: c1,
                    },
                    SketchConstraint::Radius {
                        id: alloc.alloc_constraint(),
                        circle: arc0,
                        value: radius.clone(),
                    },
                    SketchConstraint::Equal {
                        id: alloc.alloc_constraint(),
                        e1: arc0,
                        e2: arc1,
                    },
                    SketchConstraint::Tangent {
                        id: alloc.alloc_constraint(),
                        e1: arc0,
                        e2: l0,
                    },
                    SketchConstraint::Tangent {
                        id: alloc.alloc_constraint(),
                        e1: arc1,
                        e2: l0,
                    },
                    SketchConstraint::Tangent {
                        id: alloc.alloc_constraint(),
                        e1: arc1,
                        e2: l1,
                    },
                    SketchConstraint::Tangent {
                        id: alloc.alloc_constraint(),
                        e1: arc0,
                        e2: l1,
                    },
                ]);
            }
            SketchMacro::Polygon {
                cx,
                cy,
                radius,
                sides,
                rotation_deg,
                construction,
            } => {
                if *sides < 3 {
                    return created;
                }
                let n = *sides as usize;
                let r = radius.initial_guess(10.0);
                let rot_rad = deg_to_rad(*rotation_deg);

                let center = alloc.alloc_entity();
                let dir_pt = alloc.alloc_entity();
                let dir_line = alloc.alloc_entity();
                let circ = alloc.alloc_entity();

                let mut verts = Vec::with_capacity(n);
                let mut edges = Vec::with_capacity(n);
                for _ in 0..n {
                    verts.push(alloc.alloc_entity());
                }
                for _ in 0..n {
                    edges.push(alloc.alloc_entity());
                }

                let mut new_entities = Vec::with_capacity(4 + 2 * n);
                new_entities.push(SketchEntity::Point {
                    id: center,
                    x: *cx,
                    y: *cy,
                    construction: true,
                });
                new_entities.push(SketchEntity::Point {
                    id: dir_pt,
                    x: *cx + r * rot_rad.cos(),
                    y: *cy + r * rot_rad.sin(),
                    construction: true,
                });
                new_entities.push(SketchEntity::Line {
                    id: dir_line,
                    start: center,
                    end: dir_pt,
                    construction: true,
                });
                new_entities.push(SketchEntity::Circle {
                    id: circ,
                    center,
                    radius: r,
                    construction: true,
                });

                for (i, &vid) in verts.iter().enumerate() {
                    let theta = rot_rad + (std::f64::consts::TAU * i as f64) / (n as f64);
                    new_entities.push(SketchEntity::Point {
                        id: vid,
                        x: *cx + r * theta.cos(),
                        y: *cy + r * theta.sin(),
                        construction: *construction,
                    });
                }
                for (i, &eid) in edges.iter().enumerate() {
                    new_entities.push(SketchEntity::Line {
                        id: eid,
                        start: verts[i],
                        end: verts[(i + 1) % n],
                        construction: *construction,
                    });
                }

                created.extend(new_entities.iter().map(SketchEntity::id));
                self.entities.extend(new_entities);

                self.constraints.extend([
                    SketchConstraint::FixPoint {
                        id: alloc.alloc_constraint(),
                        point: center,
                    },
                    SketchConstraint::FixPoint {
                        id: alloc.alloc_constraint(),
                        point: dir_pt,
                    },
                    SketchConstraint::Radius {
                        id: alloc.alloc_constraint(),
                        circle: circ,
                        value: radius.clone(),
                    },
                    SketchConstraint::PointOnEntity {
                        id: alloc.alloc_constraint(),
                        point: verts[0],
                        entity: dir_line,
                    },
                ]);
                for &vid in &verts {
                    self.constraints.push(SketchConstraint::PointOnEntity {
                        id: alloc.alloc_constraint(),
                        point: vid,
                        entity: circ,
                    });
                }
                for &eid in edges.iter().skip(1) {
                    self.constraints.push(SketchConstraint::Equal {
                        id: alloc.alloc_constraint(),
                        e1: edges[0],
                        e2: eid,
                    });
                }
            }
        }

        created
    }

    fn push_rect_constraints(
        &mut self,
        alloc: &mut IdAllocator,
        corners: [EntityId; 4],
        width: &DimValue,
        height: &DimValue,
    ) {
        let [p0, p1, p2, p3] = corners;
        self.constraints.extend([
            SketchConstraint::Horizontal {
                id: alloc.alloc_constraint(),
                p1: p0,
                p2: p1,
            },
            SketchConstraint::Vertical {
                id: alloc.alloc_constraint(),
                p1,
                p2,
            },
            SketchConstraint::Horizontal {
                id: alloc.alloc_constraint(),
                p1: p2,
                p2: p3,
            },
            SketchConstraint::Vertical {
                id: alloc.alloc_constraint(),
                p1: p3,
                p2: p0,
            },
            SketchConstraint::DistanceX {
                id: alloc.alloc_constraint(),
                p1: p0,
                p2: p1,
                value: width.clone(),
            },
            SketchConstraint::DistanceY {
                id: alloc.alloc_constraint(),
                p1,
                p2,
                value: height.clone(),
            },
        ]);
    }
}
