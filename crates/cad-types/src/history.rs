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

/// Single edge-history mapping record from an input edge index to resulting edges and faces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EdgeHistoryEntry {
    pub kind: HistoryKind,
    pub source_edge_index: u32,
    pub target_edge_indices: Vec<u32>,
    pub generated_face_indices: Vec<u32>,
}

/// Topological face- and edge-history report produced by an OCCT modeling operation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HistoryReport {
    pub entries: Vec<HistoryEntry>,
    #[serde(default)]
    pub edge_entries: Vec<EdgeHistoryEntry>,
}
