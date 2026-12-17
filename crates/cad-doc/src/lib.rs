#![allow(clippy::result_large_err)]

pub mod actor;
pub mod commands;
pub mod events;
pub mod export;
pub mod project;
pub mod registry;

pub use actor::DocActor;
pub use cad_feature::{
    DatumPlaneSpec, EvaluatedBody, EvaluatedPart, ExprOrVal, ExtrudeOp, FeatureEvalStatus,
    FeatureKind, FeatureNode, ParamDef, ParamTable, ParamUnit, PartTree, PlaneRef, RebuildReport,
    SketchSupport, SolvedSketchOutput,
};
pub use cad_sketch::{
    ConstraintId, DimValue, EntityId, ExtractedProfile, SketchConstraint, SketchDoc, SketchEntity,
    SketchMacro, SketchSolveReport, SketchSolveStatus,
};
pub use commands::{
    CommandOutcome, DocCommand, DocQuery, DocSummary, EvaluatedDocSnapshot, MeasureQuery,
    QueryResult, TopoInspectItem, TreeSummaryFeature, TxOutcome,
};
pub use events::{diff_evaluated_bodies, DocEvent};
pub use export::{export_glb, export_stl_ascii, export_stl_binary, ExportFormat};
pub use project::{load_project, save_project, ProjectFile};
pub use registry::DocRegistry;
