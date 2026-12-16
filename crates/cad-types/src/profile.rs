use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Closed-loop 2D curve segment in a sketch plane, tagged with source sketch provenance.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum ProfileCurve2D {
    Line {
        p0: [f64; 2],
        p1: [f64; 2],
        entity_id: u32,
        seg_idx: u32,
    },
    Circle {
        center: [f64; 2],
        radius: f64,
        entity_id: u32,
        seg_idx: u32,
    },
    Arc {
        center: [f64; 2],
        radius: f64,
        start_angle: f64,
        end_angle: f64,
        ccw: bool,
        entity_id: u32,
        seg_idx: u32,
    },
}

/// Ordered closed loop of 2D curves forming a boundary or hole wire.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProfileLoop2D {
    pub curves: Vec<ProfileCurve2D>,
}

/// Planar 2D face profile consisting of an outer boundary loop and optional inner holes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Profile2D {
    pub outer: ProfileLoop2D,
    pub holes: Vec<ProfileLoop2D>,
}
