use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Kind of topological evolution applied to an input face by a modeling operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum HistoryKind {
    Modified,
    Generated,
    Deleted,
}

/// Single face-history mapping record from an input face index to resulting face indices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HistoryEntry {
    pub kind: HistoryKind,
    pub source_face_index: u32,
    pub target_face_indices: Vec<u32>,
}

/// Topological face-history report produced by an OCCT modeling operation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HistoryReport {
    pub entries: Vec<HistoryEntry>,
}
