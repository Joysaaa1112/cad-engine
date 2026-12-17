use std::collections::{BTreeMap, HashMap};

use cad_feature::{
    EvaluatedPart, FeatureEvalStatus, FeatureKind, FeatureNode, ParamDef, ParamTable,
    RebuildReport, SketchSupport, SolvedSketchOutput,
};
use cad_sketch::{SketchConstraint, SketchEntity, SketchMacro};
use cad_types::{
    DistanceResult, DocId, FeatureId, GeomSignature, MassProperties, TessellatedMesh, TopoKind,
    TopoRef,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::project::ProjectFile;

/// Typed mutation commands routed through [`crate::DocRegistry`] and [`crate::DocActor`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[allow(clippy::large_enum_variant)]
pub enum DocCommand {
    /// Upserts named parameters into the document's `ParamTable`.
    SetParams { params: BTreeMap<String, ParamDef> },
    /// Deletes named parameters from the document's `ParamTable`.
    DeleteParams { names: Vec<String> },
    /// Inserts a feature at the end of the tree (if `after` is `None`) or immediately after `after`.
    AddFeature {
        node: FeatureNode,
        #[serde(default)]
        after: Option<FeatureId>,
    },
    /// Creates a new `Sketch` feature or updates an existing `Sketch` feature atomically.
    UpsertSketch {
        #[serde(default)]
        feature_id: Option<FeatureId>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        support: Option<SketchSupport>,
        #[serde(default)]
        entities: Vec<SketchEntity>,
        #[serde(default)]
        constraints: Vec<SketchConstraint>,
        #[serde(default)]
        macros: Vec<SketchMacro>,
        #[serde(default)]
        replace: bool,
    },
    /// Updates an existing feature's optional display name and specification.
    EditFeature {
        id: FeatureId,
        #[serde(default)]
        name: Option<String>,
        kind: FeatureKind,
    },
    /// Removes a feature from the part tree.
    DeleteFeature { id: FeatureId },
    /// Toggles feature suppression without deleting it from the tree.
    SuppressFeature { id: FeatureId, suppressed: bool },
    /// Moves an existing feature to `new_index` in the part tree.
    ReorderFeature { id: FeatureId, new_index: usize },
    /// Moves the rollback cursor to `cursor` (or clears rollback if `None`).
    SetRollback {
        #[serde(default)]
        cursor: Option<FeatureId>,
    },
    /// Updates the document's active topological selection.
    SetSelection { selection: Vec<TopoRef> },
    /// Picks a topological face or edge on a body by 0-based index and updates active selection.
    PickAndSelect {
        #[serde(default)]
        body: Option<String>,
        kind: TopoKind,
        index: u32,
        #[serde(default)]
        append: bool,
    },
    /// Restores the previous document state from the undo stack.
    Undo,
    /// Re-applies the next document state from the redo stack.
    Redo,
}

/// Read-only geometric measurement query variants.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[allow(clippy::large_enum_variant)]
pub enum MeasureQuery {
    /// Returns cached mass properties (`volume_mm3`, `surface_area_mm2`, `centroid`, bounding box).
    MassProperties {
        #[serde(default)]
        body: Option<String>,
    },
    /// Computes closest Euclidean distance and witness points between two topological sub-entities.
    Distance {
        #[serde(default)]
        body: Option<String>,
        kind_a: TopoKind,
        ref_a: TopoRef,
        kind_b: TopoKind,
        ref_b: TopoRef,
    },
}

/// Typed read-only queries executed against an immutable [`EvaluatedDocSnapshot`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[allow(clippy::large_enum_variant)]
pub enum DocQuery {
    InspectTree,
    InspectTopology {
        #[serde(default)]
        body: Option<String>,
        #[serde(default)]
        feature_id: Option<FeatureId>,
        #[serde(default)]
        kind: Option<TopoKind>,
    },
    Measure(MeasureQuery),
    GetSelection,
    PickTopo {
        #[serde(default)]
        body: Option<String>,
        kind: TopoKind,
        index: u32,
    },
    GetMesh {
        #[serde(default)]
        body: Option<String>,
    },
}

/// Result of executing a single [`DocCommand`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CommandOutcome {
    pub doc_id: DocId,
    pub version: u64,
    pub feature_statuses: Vec<(FeatureId, FeatureEvalStatus)>,
    pub rebuild_report: RebuildReport,
    pub primary_body: Option<String>,
    pub solved_sketches: HashMap<FeatureId, SolvedSketchOutput>,
}

/// Result of executing an atomic multi-command transaction via `execute_tx`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TxOutcome {
    pub doc_id: DocId,
    pub version: u64,
    pub steps_applied: usize,
    pub last_outcome: CommandOutcome,
}

/// Concise summary of a single feature node returned by [`DocQuery::InspectTree`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TreeSummaryFeature {
    pub id: FeatureId,
    pub name: String,
    pub kind_name: String,
    pub suppressed: bool,
    pub status: FeatureEvalStatus,
}

/// Inspectable topological face or edge descriptor returned by [`DocQuery::InspectTopology`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TopoInspectItem {
    pub index: u32,
    pub topo_ref: TopoRef,
    pub signature: GeomSignature,
    pub short_label: String,
}

/// Structured response variants returned by [`crate::DocRegistry::query`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[allow(clippy::large_enum_variant)]
pub enum QueryResult {
    Tree {
        doc_id: DocId,
        doc_name: String,
        version: u64,
        rollback_cursor: Option<FeatureId>,
        params: ParamTable,
        features: Vec<TreeSummaryFeature>,
        bodies: Vec<String>,
    },
    Topology {
        body: String,
        faces: Vec<TopoInspectItem>,
        edges: Vec<TopoInspectItem>,
    },
    Mass(MassProperties),
    Distance(DistanceResult),
    Selection(Vec<TopoRef>),
    Pick {
        body: String,
        item: Option<TopoInspectItem>,
    },
    Mesh {
        body: String,
        mesh: TessellatedMesh,
    },
}

/// Lightweight per-document summary returned by [`crate::DocRegistry::list_docs`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DocSummary {
    pub doc_id: DocId,
    pub name: String,
    pub version: u64,
    pub feature_count: usize,
}

/// Immutable, `Send + Sync` evaluated document snapshot published atomically on each committed write.
#[derive(Debug, Clone)]
pub struct EvaluatedDocSnapshot {
    pub version: u64,
    pub doc_id: DocId,
    pub project: ProjectFile,
    pub evaluated: EvaluatedPart,
    pub active_selection: Vec<TopoRef>,
}

pub(crate) fn feature_kind_name(kind: &FeatureKind) -> &'static str {
    match kind {
        FeatureKind::DatumPlane(_) => "DatumPlane",
        FeatureKind::Sketch { .. } => "Sketch",
        FeatureKind::Extrude { .. } => "Extrude",
        FeatureKind::Revolve { .. } => "Revolve",
        FeatureKind::Fillet { .. } => "Fillet",
        FeatureKind::Chamfer { .. } => "Chamfer",
        FeatureKind::Boolean { .. } => "Boolean",
        FeatureKind::ImportStep { .. } => "ImportStep",
    }
}
