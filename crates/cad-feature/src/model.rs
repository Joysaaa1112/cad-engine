use std::collections::HashMap;

use cad_kernel_occt::BooleanOp;
use cad_sketch::SketchDoc;
use cad_types::{DocError, FeatureId, PartId, ProfileId, TopoSelector};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::expr::evaluate_expression;

/// Numeric parameter specification stored on a feature as either a literal or an expression string.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum ExprOrVal {
    Value(f64),
    Expr(String),
}

impl ExprOrVal {
    /// Resolves this parameter value against `env`, rejecting non-finite numbers and invalid expressions.
    pub fn resolve(&self, env: &HashMap<String, f64>, param_name: &str) -> Result<f64, DocError> {
        match self {
            Self::Value(v) => {
                if v.is_finite() {
                    Ok(*v)
                } else {
                    Err(DocError::InvalidExpression(format!(
                        "parameter '{param_name}' literal must be finite, got {v}"
                    )))
                }
            }
            Self::Expr(expr) => evaluate_expression(expr, env).map_err(|msg| {
                DocError::InvalidExpression(format!("parameter '{param_name}': {msg}"))
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[allow(clippy::large_enum_variant)]
pub enum PlaneRef {
    StandardXY,
    StandardXZ,
    StandardYZ,
    Datum(FeatureId),
    PlanarFace(TopoSelector),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[allow(clippy::large_enum_variant)]
pub enum DatumPlaneSpec {
    StandardXY,
    StandardXZ,
    StandardYZ,
    Offset {
        base: PlaneRef,
        distance: ExprOrVal,
    },
    PointNormal {
        origin: [f64; 3],
        normal: [f64; 3],
        #[serde(default)]
        x_hint: Option<[f64; 3]>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum SketchSupport {
    Plane(PlaneRef),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum ExtrudeOp {
    Boss,
    Cut,
    NewBody,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum FeatureKind {
    DatumPlane(DatumPlaneSpec),
    Sketch {
        support: SketchSupport,
        doc: SketchDoc,
    },
    Extrude {
        sketch_id: FeatureId,
        #[serde(default)]
        profile_id: Option<ProfileId>,
        depth: ExprOrVal,
        operation: ExtrudeOp,
        #[serde(default)]
        symmetric: bool,
        #[serde(default)]
        flip_direction: bool,
        #[serde(default)]
        target_body: Option<String>,
    },
    Revolve {
        sketch_id: FeatureId,
        #[serde(default)]
        profile_id: Option<ProfileId>,
        #[serde(default)]
        axis_entity_id: Option<u32>,
        #[serde(default)]
        axis_origin_2d: Option<[f64; 2]>,
        #[serde(default)]
        axis_dir_2d: Option<[f64; 2]>,
        angle_deg: ExprOrVal,
        operation: ExtrudeOp,
        #[serde(default)]
        target_body: Option<String>,
    },
    Fillet {
        edges: Vec<TopoSelector>,
        radius: ExprOrVal,
        #[serde(default)]
        target_body: Option<String>,
    },
    Chamfer {
        edges: Vec<TopoSelector>,
        distance1: ExprOrVal,
        #[serde(default)]
        distance2: Option<ExprOrVal>,
        #[serde(default)]
        target_body: Option<String>,
    },
    Boolean {
        op: BooleanOp,
        #[serde(default)]
        target_body: Option<String>,
        tool_body: String,
    },
    ImportStep {
        path: String,
        #[serde(default)]
        body_name: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FeatureNode {
    pub id: FeatureId,
    pub name: String,
    pub kind: FeatureKind,
    #[serde(default)]
    pub suppressed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PartTree {
    pub part_id: PartId,
    pub name: String,
    pub features: Vec<FeatureNode>,
    #[serde(default)]
    pub rollback_cursor: Option<FeatureId>,
}
