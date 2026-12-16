use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{FeatureId, PartId};

const FNV1A_64_OFFSET_BASIS: u64 = 0xcbf29ce484222325;
const FNV1A_64_PRIME: u64 = 0x100000001b3;

struct Fnv1a64(u64);

impl Fnv1a64 {
    fn new() -> Self {
        Self(FNV1A_64_OFFSET_BASIS)
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(FNV1A_64_PRIME);
        }
    }

    fn write_u8(&mut self, v: u8) {
        self.write_bytes(&[v]);
    }

    fn write_u32(&mut self, v: u32) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_u64(&mut self, v: u64) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_i64(&mut self, v: i64) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_str(&mut self, s: &str) {
        self.write_u64(s.len() as u64);
        self.write_bytes(s.as_bytes());
    }

    fn write_quantized_mm(&mut self, val: f64) {
        let q = if val.is_finite() {
            (val * 1000.0).round() as i64
        } else {
            i64::MIN
        };
        self.write_i64(q);
    }

    fn write_quantized_vec3(&mut self, v: [f64; 3]) {
        for c in v {
            self.write_quantized_mm(c);
        }
    }

    fn finish(self) -> u64 {
        self.0
    }
}

/// Kind of topological B-Rep entity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum TopoKind {
    #[default]
    Face,
    Edge,
    Vertex,
}

impl TopoKind {
    fn tag(self) -> u8 {
        match self {
            Self::Face => 0,
            Self::Edge => 1,
            Self::Vertex => 2,
        }
    }
}

/// Underlying analytic or freeform surface classification of a B-Rep face.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum SurfaceKind {
    Plane,
    Cylinder,
    Cone,
    Sphere,
    Torus,
    BSpline,
    Other,
}

impl SurfaceKind {
    fn tag(self) -> u8 {
        match self {
            Self::Plane => 0,
            Self::Cylinder => 1,
            Self::Cone => 2,
            Self::Sphere => 3,
            Self::Torus => 4,
            Self::BSpline => 5,
            Self::Other => 6,
        }
    }
}

/// Underlying analytic or freeform curve classification of a B-Rep edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum CurveKind {
    Line,
    Circle,
    Ellipse,
    BSpline,
    Other,
}

impl CurveKind {
    fn tag(self) -> u8 {
        match self {
            Self::Line => 0,
            Self::Circle => 1,
            Self::Ellipse => 2,
            Self::BSpline => 3,
            Self::Other => 4,
        }
    }
}

/// Dihedral convexity classification of an edge shared between adjacent faces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum DihedralKind {
    Convex,
    Concave,
    Smooth,
    Boundary,
}

impl DihedralKind {
    fn tag(self) -> u8 {
        match self {
            Self::Convex => 0,
            Self::Concave => 1,
            Self::Smooth => 2,
            Self::Boundary => 3,
        }
    }
}

/// Geometric fingerprint of a face, edge, or vertex used for TNP fallback matching and diagnostics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GeomSignature {
    pub kind: TopoKind,
    pub surface_kind: Option<SurfaceKind>,
    pub curve_kind: Option<CurveKind>,
    pub dihedral: Option<DihedralKind>,
    pub normal_or_axis: Option<[f64; 3]>,
    pub centroid: [f64; 3],
    pub measure: f64,
    pub radius: Option<f64>,
    pub bbox_min: [f64; 3],
    pub bbox_max: [f64; 3],
}

impl GeomSignature {
    /// Computes a deterministic 64-bit FNV-1a hash quantized to `1e-3 mm` spatial buckets.
    pub fn to_quantized_hash(&self) -> u64 {
        let mut h = Fnv1a64::new();
        h.write_u8(self.kind.tag());

        match self.surface_kind {
            Some(s) => {
                h.write_u8(1);
                h.write_u8(s.tag());
            }
            None => h.write_u8(0),
        }
        match self.curve_kind {
            Some(c) => {
                h.write_u8(1);
                h.write_u8(c.tag());
            }
            None => h.write_u8(0),
        }
        match self.dihedral {
            Some(d) => {
                h.write_u8(1);
                h.write_u8(d.tag());
            }
            None => h.write_u8(0),
        }
        match self.normal_or_axis {
            Some(n) => {
                h.write_u8(1);
                h.write_quantized_vec3(n);
            }
            None => h.write_u8(0),
        }

        h.write_quantized_vec3(self.centroid);
        h.write_quantized_mm(self.measure);

        match self.radius {
            Some(r) => {
                h.write_u8(1);
                h.write_quantized_mm(r);
            }
            None => h.write_u8(0),
        }

        h.write_quantized_vec3(self.bbox_min);
        h.write_quantized_vec3(self.bbox_max);
        h.finish()
    }
}

/// Origin role describing how a topological entity was created in the feature history.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum TopoRole {
    TopCap,
    BottomCap,
    SideFace {
        entity_id: u32,
        seg_idx: u32,
    },
    RevolveStartCap,
    RevolveEndCap,
    RevolveSideFace {
        entity_id: u32,
        seg_idx: u32,
    },
    FilletFace {
        edge_hash: u64,
    },
    ChamferFace {
        edge_hash: u64,
    },
    BooleanFace {
        source_feature: FeatureId,
        source_face_hash: u64,
    },
    DerivedEdge {
        face_a_hash: u64,
        face_b_hash: u64,
    },
    BoundaryEdge {
        face_hash: u64,
    },
    Imported(u64),
}

/// Kind of downstream modification step recorded on a `TopoName`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum HistoryOpKind {
    Split,
    Merged,
    Trimmed,
}

impl HistoryOpKind {
    fn tag(self) -> u8 {
        match self {
            Self::Split => 0,
            Self::Merged => 1,
            Self::Trimmed => 2,
        }
    }
}

/// Single topological lineage mutation applied by a downstream feature.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct HistoryStep {
    pub feature_id: FeatureId,
    pub op: HistoryOpKind,
}

/// Persistent topological name tracking origin, role, split/merge lineage, and disambiguator.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct TopoName {
    pub origin_feature: FeatureId,
    pub role: TopoRole,
    pub history_ops: Vec<HistoryStep>,
    pub disambiguator: u32,
}

impl TopoName {
    /// Computes a deterministic 64-bit FNV-1a hash independent of Rust `HashMap` randomization.
    pub fn stable_hash(&self) -> u64 {
        let mut h = Fnv1a64::new();
        h.write_str(&self.origin_feature.0);

        match &self.role {
            TopoRole::TopCap => h.write_u8(0),
            TopoRole::BottomCap => h.write_u8(1),
            TopoRole::SideFace { entity_id, seg_idx } => {
                h.write_u8(2);
                h.write_u32(*entity_id);
                h.write_u32(*seg_idx);
            }
            TopoRole::RevolveStartCap => h.write_u8(3),
            TopoRole::RevolveEndCap => h.write_u8(4),
            TopoRole::RevolveSideFace { entity_id, seg_idx } => {
                h.write_u8(5);
                h.write_u32(*entity_id);
                h.write_u32(*seg_idx);
            }
            TopoRole::FilletFace { edge_hash } => {
                h.write_u8(6);
                h.write_u64(*edge_hash);
            }
            TopoRole::ChamferFace { edge_hash } => {
                h.write_u8(7);
                h.write_u64(*edge_hash);
            }
            TopoRole::BooleanFace {
                source_feature,
                source_face_hash,
            } => {
                h.write_u8(8);
                h.write_str(&source_feature.0);
                h.write_u64(*source_face_hash);
            }
            TopoRole::DerivedEdge {
                face_a_hash,
                face_b_hash,
            } => {
                h.write_u8(9);
                h.write_u64(*face_a_hash);
                h.write_u64(*face_b_hash);
            }
            TopoRole::BoundaryEdge { face_hash } => {
                h.write_u8(10);
                h.write_u64(*face_hash);
            }
            TopoRole::Imported(id) => {
                h.write_u8(11);
                h.write_u64(*id);
            }
        }

        h.write_u64(self.history_ops.len() as u64);
        for step in &self.history_ops {
            h.write_str(&step.feature_id.0);
            h.write_u8(step.op.tag());
        }

        h.write_u32(self.disambiguator);
        h.finish()
    }

    /// Returns a concise deterministic ASCII label for overlay rendering and diagnostics.
    pub fn short_label(&self) -> String {
        let prefix = match self.role {
            TopoRole::DerivedEdge { .. } | TopoRole::BoundaryEdge { .. } => 'E',
            _ => 'F',
        };
        format!("{prefix}{:04X}", self.stable_hash() & 0xFFFF)
    }
}

/// Persistent topological reference stored inside feature parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TopoRef {
    pub part_id: PartId,
    pub stable_id: TopoName,
    pub fallback_hint: Option<GeomSignature>,
    pub selector_origin: Option<String>,
}

/// Candidate replacement reference suggested when a `TopoRef` breaks during rebuild.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TopoRefCandidate {
    pub topo_ref: TopoRef,
    pub signature: GeomSignature,
    pub score: f64,
}

/// Canonical or custom 3D axis direction for semantic topological queries.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum AxisDirection {
    PosX,
    NegX,
    PosY,
    NegY,
    PosZ,
    NegZ,
    Custom([f64; 3]),
}

/// Ranking tie-breaker for semantic topological queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum RankOrder {
    Min,
    Max,
}

/// Declarative query over topological entity geometry and adjacency.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SemanticSelector {
    pub kind: TopoKind,
    pub feature_id: Option<FeatureId>,
    pub normal: Option<AxisDirection>,
    pub surface_kind: Option<SurfaceKind>,
    pub curve_kind: Option<CurveKind>,
    pub dihedral: Option<DihedralKind>,
    pub z_range: Option<[f64; 2]>,
    pub x_range: Option<[f64; 2]>,
    pub y_range: Option<[f64; 2]>,
    pub radius_range: Option<[f64; 2]>,
    pub rank: Option<RankOrder>,
    pub adjacent_faces: Option<Vec<TopoRef>>,
}

/// Reference or semantic query used by downstream features to select faces or edges.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum TopoSelector {
    ByRef(TopoRef),
    Semantic(SemanticSelector),
}
