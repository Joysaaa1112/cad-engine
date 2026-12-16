use std::collections::HashMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::model::{ConstraintId, EntityId, SketchDoc};

/// Classification of the constraint system after running a [`SketchSolver`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SketchSolveReport {
    pub status: SketchSolveStatus,
    pub dof: i32,
    pub conflicting_constraints: Vec<ConstraintId>,
    pub solved_points: HashMap<EntityId, [f64; 2]>,
    pub solved_radii: HashMap<EntityId, f64>,
}

/// Backend-agnostic 2D sketch constraint solver boundary.
pub trait SketchSolver: Send + Sync {
    /// Solves the given 2D [`SketchDoc`] with resolved parameter bindings.
    fn solve(&self, sketch: &SketchDoc, params: &HashMap<String, f64>) -> SketchSolveReport;

    /// Solves the given 2D [`SketchDoc`] with an empty parameter map.
    fn solve_default(&self, sketch: &SketchDoc) -> SketchSolveReport {
        self.solve(sketch, &HashMap::new())
    }
}
