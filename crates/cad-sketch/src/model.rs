use serde::{Deserialize, Serialize};

/// Unique identifier for a 2D sketch entity within a [`SketchDoc`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct EntityId(pub u32);

/// Unique identifier for a 2D geometric or dimensional constraint within a [`SketchDoc`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ConstraintId(pub u32);

/// Parametric 2D sketch geometry primitives in canonical millimeters (`mm`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SketchEntity {
    /// A 2D point in the sketch plane with initial `(x, y)` coordinates in `mm`.
    Point { id: EntityId, x: f64, y: f64 },
    /// A line segment connecting two `Point` entities.
    Line {
        id: EntityId,
        start: EntityId,
        end: EntityId,
    },
    /// A circle centered on a `Point` entity with initial `radius` in `mm`.
    Circle {
        id: EntityId,
        center: EntityId,
        radius: f64,
    },
}

/// Parametric 2D sketch constraints referencing [`SketchEntity`] items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// Constrains the Euclidean distance between two `Point` entities in `mm`.
    Distance {
        id: ConstraintId,
        p1: EntityId,
        p2: EntityId,
        value: f64,
    },
    /// Constrains the radius of a `Circle` entity in `mm`.
    Radius {
        id: ConstraintId,
        circle: EntityId,
        value: f64,
    },
}

/// Self-contained 2D parametric sketch specification passed to a [`crate::SketchSolver`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SketchDoc {
    pub entities: Vec<SketchEntity>,
    pub constraints: Vec<SketchConstraint>,
}
