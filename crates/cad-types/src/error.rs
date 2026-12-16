use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{FeatureId, TopoRef, TopoRefCandidate};

/// Structured error categories returned across the C++ OCCT FFI boundary and Rust kernel layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum KernelErrorCode {
    InvalidInput,
    OcctFailure,
    StdException,
    UnknownCppException,
    IoError,
    EmptyShape,
    NotFound,
    ValidationFailed,
}

impl fmt::Display for KernelErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

/// Structured error type returned by kernel and geometry operations.
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize, JsonSchema)]
#[error("{code}: {message}")]
pub struct KernelError {
    pub code: KernelErrorCode,
    pub message: String,
}

impl KernelError {
    /// Constructs a new `KernelError` with the given error code and message.
    pub fn new(code: KernelErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Diagnostic payload emitted when a feature's persistent topological reference breaks during rebuild.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BrokenReferenceDiagnostic {
    pub feature_id: FeatureId,
    pub param_name: String,
    pub missing_ref: TopoRef,
    pub reason: String,
    pub candidate_alternatives: Vec<TopoRefCandidate>,
}

/// Structured error returned by document, parametric feature, sketch, and transaction operations.
#[derive(Debug, Clone, PartialEq, Error, Serialize, Deserialize, JsonSchema)]
#[allow(clippy::large_enum_variant)]
pub enum DocError {
    #[error("kernel error: {0}")]
    Kernel(#[from] KernelError),
    #[error("document not found: {0}")]
    DocNotFound(String),
    #[error("document already exists: {0}")]
    DocAlreadyExists(String),
    #[error("feature not found: {0}")]
    FeatureNotFound(String),
    #[error("parameter not found: {0}")]
    ParamNotFound(String),
    #[error("invalid expression: {0}")]
    InvalidExpression(String),
    #[error("cyclic dependency: {0}")]
    CyclicDependency(String),
    #[error("sketch solve failed for {feature_id}: {status} (dof={dof})")]
    SketchSolveFailed {
        feature_id: FeatureId,
        status: String,
        dof: i32,
        conflicting_constraints: Vec<u32>,
    },
    #[error("profile extraction failed for {feature_id}: {reason}")]
    ProfileExtractionFailed {
        feature_id: FeatureId,
        reason: String,
    },
    #[error("broken topological reference on feature {}: {}", .0.feature_id, .0.reason)]
    BrokenReference(BrokenReferenceDiagnostic),
    #[error("transaction failed at step {step_index}: {cause} (suggestion: {suggestion})")]
    TransactionFailed {
        step_index: usize,
        cause: Box<DocError>,
        suggestion: String,
    },
    #[error("nothing to undo")]
    NothingToUndo,
    #[error("nothing to redo")]
    NothingToRedo,
    #[error("I/O error: {0}")]
    IoError(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
}
