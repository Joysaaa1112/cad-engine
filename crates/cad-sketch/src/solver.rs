use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::model::{ConstraintId, EntityId, SketchDoc};

/// Classification of the constraint system after running a [`SketchSolver`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SketchSolveStatus {
    /// System converged with zero remaining degrees of freedom (`dof == 0`).
    FullyConstrained,
    /// System converged with remaining degrees of freedom (`dof > 0`).
    UnderConstrained,
    /// System contains redundant or over-constraining constraints.
    OverConstrained,
    /// System contains conflicting constraints with no valid solution.
    Inconsistent,
    /// Solver failed due to invalid input references or numerical failure.
    Failed,
}

/// Output of solving a [`SketchDoc`], independent of the underlying solver backend.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SketchSolveReport {
    pub status: SketchSolveStatus,
    pub dof: i32,
    pub conflicting_constraints: Vec<ConstraintId>,
    pub solved_points: HashMap<EntityId, [f64; 2]>,
}

/// Backend-agnostic 2D sketch constraint solver boundary.
pub trait SketchSolver: Send + Sync {
    /// Solves the given 2D [`SketchDoc`] and returns the solved point positions and diagnostics.
    fn solve(&self, sketch: &SketchDoc) -> SketchSolveReport;
}
