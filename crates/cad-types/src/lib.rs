use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub mod error;
pub mod geom;
pub mod history;
pub mod mesh;
pub mod profile;
pub mod render;
pub mod tnp;
pub mod units;

pub use error::{BrokenReferenceDiagnostic, DocError, KernelError, KernelErrorCode};
pub use geom::{DistanceResult, MassProperties, Plane3D};
pub use history::{EdgeHistoryEntry, HistoryEntry, HistoryKind, HistoryReport};
pub use mesh::{EdgePolyline, FaceMeshRange, TessellatedMesh};
pub use profile::{Profile2D, ProfileCurve2D, ProfileLoop2D};
pub use render::{OverlayLabel3D, RenderRequest, SectionPlane, ViewPreset};
pub use tnp::{
    AxisDirection, CurveKind, DihedralKind, GeomSignature, HistoryOpKind, HistoryStep, RankOrder,
    SemanticSelector, SurfaceKind, TopoKind, TopoName, TopoRef, TopoRefCandidate, TopoRole,
    TopoSelector,
};
pub use units::{deg_to_rad, rad_to_deg, ANGULAR_TOLERANCE_RAD, LINEAR_TOLERANCE_MM};

macro_rules! define_string_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(
            Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
        )]
        pub struct $name(pub String);

        impl $name {
            /// Generates a new random UUIDv4 identifier.
            pub fn new_v4() -> Self {
                Self(Uuid::new_v4().to_string())
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }
    };
}

define_string_id!(
    /// Unique identifier for an isolated CAD document session.
    DocId
);

define_string_id!(
    /// Unique identifier for a parametric part within a CAD document.
    PartId
);

define_string_id!(
    /// Unique identifier for a feature node in a part feature tree.
    FeatureId
);

define_string_id!(
    /// Unique identifier for an extracted 2D sketch profile.
    ProfileId
);
