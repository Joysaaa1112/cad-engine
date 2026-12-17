use std::sync::Arc;

use cad_feature::EvaluatedPart;
use cad_types::{DocId, TopoRef};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Lifecycle, geometry-rebuild, and selection change events broadcast by [`crate::DocRegistry`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum DocEvent {
    DocCreated {
        doc_id: DocId,
        name: String,
    },
    DocOpened {
        doc_id: DocId,
        name: String,
    },
    DocClosed {
        doc_id: DocId,
    },
    DocUpdated {
        doc_id: DocId,
        version: u64,
        dirty_bodies: Vec<String>,
        removed_bodies: Vec<String>,
    },
    SelectionChanged {
        doc_id: DocId,
        selection: Vec<TopoRef>,
    },
}

/// Computes sorted `(dirty_bodies, removed_bodies)` between two evaluated part snapshots.
///
/// Unchanged bodies reuse the exact same `Arc<Mutex<OcctShape>>` pointer from `rebuild_part`'s
/// snapshot cache, so pointer equality reliably identifies unmodified bodies.
pub fn diff_evaluated_bodies(
    prev: &EvaluatedPart,
    next: &EvaluatedPart,
) -> (Vec<String>, Vec<String>) {
    let mut dirty_bodies = Vec::new();
    for (name, next_body) in &next.bodies {
        let is_unchanged = prev
            .bodies
            .get(name)
            .is_some_and(|prev_body| Arc::ptr_eq(&prev_body.shape, &next_body.shape));
        if !is_unchanged {
            dirty_bodies.push(name.clone());
        }
    }
    dirty_bodies.sort();

    let mut removed_bodies: Vec<String> = prev
        .bodies
        .keys()
        .filter(|name| !next.bodies.contains_key(name.as_str()))
        .cloned()
        .collect();
    removed_bodies.sort();

    (dirty_bodies, removed_bodies)
}
