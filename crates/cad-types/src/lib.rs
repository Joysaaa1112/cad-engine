use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub mod error;
pub mod history;
pub mod mesh;
pub mod units;

pub use error::{KernelError, KernelErrorCode};
pub use history::{HistoryEntry, HistoryKind, HistoryReport};
pub use mesh::{EdgePolyline, FaceMeshRange, TessellatedMesh};
pub use units::{deg_to_rad, rad_to_deg, ANGULAR_TOLERANCE_RAD, LINEAR_TOLERANCE_MM};

/// Unique identifier for an isolated CAD document session.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct DocId(pub String);

impl DocId {
    /// Generates a new random UUIDv4 document identifier.
    pub fn new_v4() -> Self {
        Self(Uuid::new_v4().to_string())
    }
}

impl fmt::Display for DocId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for DocId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}
