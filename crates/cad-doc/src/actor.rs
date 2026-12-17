use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use cad_feature::{
    rebuild_part, EvaluatedBody, EvaluatedPart, FeatureEvalStatus, FeatureKind, FeatureNode,
    FeatureSnapshotCache, PlaneRef, RebuildReport, SketchSupport,
};
use cad_sketch::{SketchConstraint, SketchDoc, SketchEntity, SketchMacro, SlvsSketchSolver};
use cad_tnp::resolve_ref;
use cad_types::{DocError, DocId, FeatureId, PartId, TopoKind, TopoRef, TopoRole};
use tokio::sync::{broadcast, Mutex};

use crate::commands::{
    feature_kind_name, CommandOutcome, DocCommand, DocQuery, DocSummary, EvaluatedDocSnapshot,
    MeasureQuery, QueryResult, TopoInspectItem, TreeSummaryFeature, TxOutcome,
};
use crate::events::{diff_evaluated_bodies, DocEvent};
use crate::project::ProjectFile;

#[derive(Debug)]
struct DocActorState {
    version: u64,
    project: ProjectFile,
    evaluated: EvaluatedPart,
    active_selection: Vec<TopoRef>,
    undo_stack: Vec<ProjectFile>,
    redo_stack: Vec<ProjectFile>,
    cache: FeatureSnapshotCache,
}

/// Isolated per-document aggregate root serializing writes while serving lock-free snapshots.
#[derive(Debug)]
pub struct DocActor {
    doc_id: DocId,
    write_lock: Mutex<DocActorState>,
    snapshot: RwLock<Arc<EvaluatedDocSnapshot>>,
    events: broadcast::Sender<DocEvent>,
}

impl DocActor {
    /// Creates a new `DocActor` initialized with `project`, `evaluated`, and `cache` at `version = 1`.
    pub fn new(
        doc_id: DocId,
        project: ProjectFile,
        evaluated: EvaluatedPart,
        cache: FeatureSnapshotCache,
    ) -> Self {
        let (events, _) = broadcast::channel(16);
        Self::with_events(doc_id, project, evaluated, cache, events)
    }

    pub(crate) fn with_events(
        doc_id: DocId,
        project: ProjectFile,
        evaluated: EvaluatedPart,
        cache: FeatureSnapshotCache,
        events: broadcast::Sender<DocEvent>,
    ) -> Self {
        let initial_version = 1;
        let initial_snapshot = Arc::new(EvaluatedDocSnapshot {
            version: initial_version,
            doc_id: doc_id.clone(),
            project: project.clone(),
            evaluated: evaluated.clone(),
            active_selection: Vec::new(),
        });
        let state = DocActorState {
            version: initial_version,
            project,
            evaluated,
            active_selection: Vec::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            cache,
        };
        Self {
            doc_id,
            write_lock: Mutex::new(state),
            snapshot: RwLock::new(initial_snapshot),
            events,
        }
    }

    /// Returns the immutable snapshot `Arc` without acquiring the document write lock.
    pub fn snapshot(&self) -> Arc<EvaluatedDocSnapshot> {
        self.snapshot
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Returns a lightweight summary read lock-free from the current snapshot.
    pub fn summary(&self) -> DocSummary {
        let snap = self.snapshot();
        DocSummary {
            doc_id: snap.doc_id.clone(),
            name: snap.project.doc_name.clone(),
            version: snap.version,
            feature_count: snap.project.part.features.len(),
        }
    }

    /// Executes a single command serialized on this document's write lock.
    pub async fn execute(&self, cmd: DocCommand) -> Result<CommandOutcome, DocError> {
        self.run_batch(vec![cmd], false)
            .await
            .map(|tx| tx.last_outcome)
    }

    /// Executes a batch of commands atomically, rolling back all state on any step failure.
    pub async fn execute_tx(&self, cmds: Vec<DocCommand>) -> Result<TxOutcome, DocError> {
        self.run_batch(cmds, true).await
    }

    /// Executes a read-only query against the current lock-free [`EvaluatedDocSnapshot`].
    pub async fn query(&self, query: DocQuery) -> Result<QueryResult, DocError> {
        let snap = self.snapshot();
        match query {
            DocQuery::InspectTree => {
                let status_map: HashMap<&FeatureId, &FeatureEvalStatus> = snap
                    .evaluated
                    .feature_statuses
                    .iter()
                    .map(|(id, st)| (id, st))
                    .collect();

                let features = snap
                    .project
                    .part
                    .features
                    .iter()
                    .map(|node| TreeSummaryFeature {
                        id: node.id.clone(),
                        name: node.name.clone(),
                        kind_name: feature_kind_name(&node.kind).to_string(),
                        suppressed: node.suppressed,
                        status: status_map
                            .get(&node.id)
                            .copied()
                            .cloned()
                            .unwrap_or(FeatureEvalStatus::Ok),
                    })
                    .collect();

                let bodies = snap.evaluated.bodies.keys().cloned().collect();

                Ok(QueryResult::Tree {
                    doc_id: snap.doc_id.clone(),
                    doc_name: snap.project.doc_name.clone(),
                    version: snap.version,
                    rollback_cursor: snap.project.part.rollback_cursor.clone(),
                    params: snap.project.params.clone(),
                    features,
                    bodies,
                })
            }
            DocQuery::InspectTopology {
                body,
                feature_id,
                kind,
            } => {
                let (body_name, eval_body) = resolve_body(&snap, body.as_deref())?;
                let part_id = &snap.project.part.part_id;

                let include_faces = kind.is_none() || kind == Some(TopoKind::Face);
                let include_edges = kind.is_none() || kind == Some(TopoKind::Edge);

                let faces = if include_faces {
                    filter_topo_items(eval_body.topo_map.all_faces(part_id), feature_id.as_ref())
                } else {
                    Vec::new()
                };

                let edges = if include_edges {
                    filter_topo_items(eval_body.topo_map.all_edges(part_id), feature_id.as_ref())
                } else {
                    Vec::new()
                };

                Ok(QueryResult::Topology {
                    body: body_name.to_string(),
                    faces,
                    edges,
                })
            }
            DocQuery::Measure(MeasureQuery::MassProperties { body }) => {
                let (_, eval_body) = resolve_body(&snap, body.as_deref())?;
                Ok(QueryResult::Mass(eval_body.mass_properties))
            }
            DocQuery::Measure(MeasureQuery::Distance {
                body,
                kind_a,
                ref_a,
                kind_b,
                ref_b,
            }) => {
                let (_, eval_body) = resolve_body(&snap, body.as_deref())?;
                let idx_a = resolve_measure_ref(kind_a, &ref_a, eval_body, "ref_a")?;
                let idx_b = resolve_measure_ref(kind_b, &ref_b, eval_body, "ref_b")?;
                let shape_arc = Arc::clone(&eval_body.shape);

                let dist = tokio::task::spawn_blocking(move || {
                    let guard = shape_arc.lock().map_err(|_| {
                        DocError::InvalidInput("internal shape mutex poisoned".to_string())
                    })?;
                    guard
                        .measure_distance(kind_a, idx_a, kind_b, idx_b)
                        .map_err(DocError::Kernel)
                })
                .await
                .map_err(|e| {
                    DocError::InvalidInput(format!("distance measurement worker panicked: {e}"))
                })??;

                Ok(QueryResult::Distance(dist))
            }
            DocQuery::GetSelection => Ok(QueryResult::Selection(snap.active_selection.clone())),
            DocQuery::PickTopo { body, kind, index } => {
                let (body_name, eval_body) = resolve_body(&snap, body.as_deref())?;
                let item = lookup_topo_item(&snap.project.part.part_id, eval_body, kind, index);
                Ok(QueryResult::Pick {
                    body: body_name.to_string(),
                    item,
                })
            }
            DocQuery::GetMesh { body } => {
                let (body_name, eval_body) = resolve_body(&snap, body.as_deref())?;
                Ok(QueryResult::Mesh {
                    body: body_name.to_string(),
                    mesh: eval_body.mesh.clone(),
                })
            }
        }
    }

    async fn run_batch(
        &self,
        cmds: Vec<DocCommand>,
        wrap_tx_error: bool,
    ) -> Result<TxOutcome, DocError> {
        let mut state = self.write_lock.lock().await;

        if cmds.is_empty() {
            return Ok(TxOutcome {
                doc_id: self.doc_id.clone(),
                version: state.version,
                steps_applied: 0,
                last_outcome: outcome_from_parts(
                    &self.doc_id,
                    state.version,
                    &state.evaluated,
                    RebuildReport::default(),
                ),
            });
        }

        let has_history_cmd = cmds.iter().any(is_history_cmd);
        let has_model_cmd = cmds
            .iter()
            .any(|c| !is_history_cmd(c) && !is_selection_cmd(c));
        if has_history_cmd && has_model_cmd {
            let first_hist = cmds.iter().position(is_history_cmd).unwrap_or(0);
            let first_model = cmds
                .iter()
                .position(|c| !is_history_cmd(c) && !is_selection_cmd(c))
                .unwrap_or(0);
            let mix_idx = first_hist.max(first_model);
            return Err(format_step_error(
                mix_idx,
                DocError::InvalidInput(
                    "Undo and Redo cannot be mixed with model mutations in a single transaction"
                        .to_string(),
                ),
                wrap_tx_error,
            ));
        }

        let prev_project = state.project.clone();
        let mut draft_project = state.project.clone();
        let mut draft_selection = state.active_selection.clone();
        let mut draft_undo_stack = state.undo_stack.clone();
        let mut draft_redo_stack = state.redo_stack.clone();
        let mut latest_evaluated: Option<EvaluatedPart> = None;
        let mut combined_report = RebuildReport::default();
        let mut project_mutated_by_model_cmd = false;
        let mut history_mutated = false;
        let mut selection_mutated = false;

        let steps_applied = cmds.len();
        let mut cache = std::mem::take(&mut state.cache);

        for (step_index, cmd) in cmds.into_iter().enumerate() {
            let needs_rebuild = match cmd {
                DocCommand::SetSelection { selection } => {
                    draft_selection = selection;
                    selection_mutated = true;
                    false
                }
                DocCommand::PickAndSelect {
                    body,
                    kind,
                    index,
                    append,
                } => {
                    let current_eval = latest_evaluated.as_ref().unwrap_or(&state.evaluated);
                    if let Err(err) = apply_pick_and_select(
                        &draft_project.part.part_id,
                        current_eval,
                        body.as_deref(),
                        kind,
                        index,
                        append,
                        &mut draft_selection,
                    ) {
                        state.cache = cache;
                        return Err(format_step_error(step_index, err, wrap_tx_error));
                    }
                    selection_mutated = true;
                    false
                }
                DocCommand::Undo => {
                    let Some(prev) = draft_undo_stack.pop() else {
                        state.cache = cache;
                        return Err(format_step_error(
                            step_index,
                            DocError::NothingToUndo,
                            wrap_tx_error,
                        ));
                    };
                    draft_redo_stack.push(draft_project);
                    draft_project = prev;
                    history_mutated = true;
                    true
                }
                DocCommand::Redo => {
                    let Some(next) = draft_redo_stack.pop() else {
                        state.cache = cache;
                        return Err(format_step_error(
                            step_index,
                            DocError::NothingToRedo,
                            wrap_tx_error,
                        ));
                    };
                    draft_undo_stack.push(draft_project);
                    draft_project = next;
                    history_mutated = true;
                    true
                }
                other_cmd => {
                    if let Err(err) = apply_model_command(&mut draft_project, other_cmd) {
                        state.cache = cache;
                        return Err(format_step_error(step_index, err, wrap_tx_error));
                    }
                    project_mutated_by_model_cmd = true;
                    true
                }
            };

            if needs_rebuild {
                match run_rebuild_blocking(draft_project, cache).await {
                    Ok((rebuilt_proj, evaluated, returned_cache)) => {
                        draft_project = rebuilt_proj;
                        cache = returned_cache;
                        merge_rebuild_report(&mut combined_report, &evaluated.rebuild_report);
                        latest_evaluated = Some(evaluated);
                    }
                    Err((err, returned_cache)) => {
                        state.cache = returned_cache;
                        return Err(format_step_error(step_index, err, wrap_tx_error));
                    }
                }
            }
        }

        state.cache = cache;

        if project_mutated_by_model_cmd {
            draft_undo_stack.push(prev_project);
            draft_redo_stack.clear();
        }

        let model_or_history_mutated = project_mutated_by_model_cmd || history_mutated;
        if model_or_history_mutated || selection_mutated {
            state.version += 1;
        }

        let mut pending_events = Vec::new();
        let selection_changed = draft_selection != state.active_selection;

        state.project = draft_project;
        if let Some(evaluated) = latest_evaluated {
            if model_or_history_mutated {
                let (dirty_bodies, removed_bodies) =
                    diff_evaluated_bodies(&state.evaluated, &evaluated);
                pending_events.push(DocEvent::DocUpdated {
                    doc_id: self.doc_id.clone(),
                    version: state.version,
                    dirty_bodies,
                    removed_bodies,
                });
            }
            state.evaluated = evaluated;
        } else if model_or_history_mutated {
            pending_events.push(DocEvent::DocUpdated {
                doc_id: self.doc_id.clone(),
                version: state.version,
                dirty_bodies: Vec::new(),
                removed_bodies: Vec::new(),
            });
        }

        state.active_selection = draft_selection;
        state.undo_stack = draft_undo_stack;
        state.redo_stack = draft_redo_stack;

        if (!model_or_history_mutated && selection_mutated)
            || (model_or_history_mutated && selection_changed)
        {
            pending_events.push(DocEvent::SelectionChanged {
                doc_id: self.doc_id.clone(),
                selection: state.active_selection.clone(),
            });
        }

        let new_snapshot = Arc::new(EvaluatedDocSnapshot {
            version: state.version,
            doc_id: self.doc_id.clone(),
            project: state.project.clone(),
            evaluated: state.evaluated.clone(),
            active_selection: state.active_selection.clone(),
        });
        {
            let mut guard = self
                .snapshot
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *guard = new_snapshot;
        }

        for event in pending_events {
            let _ = self.events.send(event);
        }

        let last_outcome = outcome_from_parts(
            &self.doc_id,
            state.version,
            &state.evaluated,
            combined_report,
        );
        Ok(TxOutcome {
            doc_id: self.doc_id.clone(),
            version: state.version,
            steps_applied,
            last_outcome,
        })
    }
}

async fn run_rebuild_blocking(
    mut project: ProjectFile,
    mut cache: FeatureSnapshotCache,
) -> Result<(ProjectFile, EvaluatedPart, FeatureSnapshotCache), (DocError, FeatureSnapshotCache)> {
    let join_res = tokio::task::spawn_blocking(move || {
        let eval_res = rebuild_part(
            &mut project.part,
            &project.params,
            &SlvsSketchSolver,
            &mut cache,
        );
        match eval_res {
            Ok(evaluated) => Ok((project, evaluated, cache)),
            Err(err) => Err((err, cache)),
        }
    })
    .await;

    match join_res {
        Ok(inner) => inner,
        Err(join_err) => Err((
            DocError::InvalidInput(format!("rebuild worker task panicked: {join_err}")),
            FeatureSnapshotCache::default(),
        )),
    }
}

fn apply_model_command(project: &mut ProjectFile, cmd: DocCommand) -> Result<(), DocError> {
    match cmd {
        DocCommand::SetParams { params } => {
            for (name, def) in params {
                if name.trim().is_empty() {
                    return Err(DocError::InvalidExpression(
                        "parameter name cannot be empty".to_string(),
                    ));
                }
                project.params.params.insert(name, def);
            }
            Ok(())
        }
        DocCommand::DeleteParams { names } => {
            for name in names {
                if project.params.params.remove(&name).is_none() {
                    return Err(DocError::ParamNotFound(name));
                }
            }
            Ok(())
        }
        DocCommand::AddFeature { node, after } => {
            if node.id.0.trim().is_empty() {
                return Err(DocError::InvalidInput(
                    "feature id cannot be empty".to_string(),
                ));
            }
            if project.part.features.iter().any(|f| f.id == node.id) {
                return Err(DocError::InvalidInput(format!(
                    "duplicate feature id '{}'",
                    node.id
                )));
            }
            match after {
                Some(after_id) => {
                    let pos = project
                        .part
                        .features
                        .iter()
                        .position(|f| f.id == after_id)
                        .ok_or_else(|| DocError::FeatureNotFound(after_id.0.clone()))?;
                    project.part.features.insert(pos + 1, node);
                }
                None => project.part.features.push(node),
            }
            Ok(())
        }
        DocCommand::UpsertSketch {
            feature_id,
            name,
            support,
            entities,
            constraints,
            macros,
            replace,
        } => upsert_sketch_feature(
            project,
            UpsertSketchInput {
                feature_id,
                name,
                support,
                entities,
                constraints,
                macros,
                replace,
            },
        ),
        DocCommand::EditFeature { id, name, kind } => {
            let node = project
                .part
                .features
                .iter_mut()
                .find(|f| f.id == id)
                .ok_or_else(|| DocError::FeatureNotFound(id.0.clone()))?;
            if let Some(new_name) = name {
                node.name = new_name;
            }
            node.kind = kind;
            Ok(())
        }
        DocCommand::DeleteFeature { id } => {
            let pos = project
                .part
                .features
                .iter()
                .position(|f| f.id == id)
                .ok_or_else(|| DocError::FeatureNotFound(id.0.clone()))?;
            project.part.features.remove(pos);
            if project.part.rollback_cursor.as_ref() == Some(&id) {
                project.part.rollback_cursor = if pos > 0 {
                    Some(project.part.features[pos - 1].id.clone())
                } else {
                    None
                };
            }
            Ok(())
        }
        DocCommand::SuppressFeature { id, suppressed } => {
            let node = project
                .part
                .features
                .iter_mut()
                .find(|f| f.id == id)
                .ok_or_else(|| DocError::FeatureNotFound(id.0.clone()))?;
            node.suppressed = suppressed;
            Ok(())
        }
        DocCommand::ReorderFeature { id, new_index } => {
            let old_index = project
                .part
                .features
                .iter()
                .position(|f| f.id == id)
                .ok_or_else(|| DocError::FeatureNotFound(id.0.clone()))?;
            let len = project.part.features.len();
            if new_index >= len {
                return Err(DocError::InvalidInput(format!(
                    "reorder index {new_index} out of bounds for {len} features"
                )));
            }
            let node = project.part.features.remove(old_index);
            project.part.features.insert(new_index, node);
            Ok(())
        }
        DocCommand::SetRollback { cursor } => {
            if let Some(ref cid) = cursor {
                if !project.part.features.iter().any(|f| &f.id == cid) {
                    return Err(DocError::FeatureNotFound(cid.0.clone()));
                }
            }
            project.part.rollback_cursor = cursor;
            Ok(())
        }
        DocCommand::SetSelection { .. }
        | DocCommand::PickAndSelect { .. }
        | DocCommand::Undo
        | DocCommand::Redo => Ok(()),
    }
}

struct UpsertSketchInput {
    feature_id: Option<FeatureId>,
    name: Option<String>,
    support: Option<SketchSupport>,
    entities: Vec<SketchEntity>,
    constraints: Vec<SketchConstraint>,
    macros: Vec<SketchMacro>,
    replace: bool,
}

fn upsert_sketch_feature(
    project: &mut ProjectFile,
    input: UpsertSketchInput,
) -> Result<(), DocError> {
    if let Some(ref fid) = input.feature_id {
        if fid.0.trim().is_empty() {
            return Err(DocError::InvalidInput(
                "feature id cannot be empty".to_string(),
            ));
        }
    }

    let existing_pos = input
        .feature_id
        .as_ref()
        .and_then(|fid| project.part.features.iter().position(|f| &f.id == fid));

    match existing_pos {
        Some(pos) => {
            let node = &mut project.part.features[pos];
            let FeatureKind::Sketch {
                support: existing_support,
                doc: existing_doc,
            } = &mut node.kind
            else {
                return Err(DocError::InvalidInput(format!(
                    "feature '{}' already exists and is not a Sketch",
                    node.id
                )));
            };
            if let Some(new_name) = input.name {
                node.name = new_name;
            }
            if let Some(new_support) = input.support {
                *existing_support = new_support;
            }
            if input.replace {
                *existing_doc = SketchDoc::default();
            }
            merge_sketch_inputs(
                existing_doc,
                input.entities,
                input.constraints,
                &input.macros,
            );
        }
        None => {
            let fid = input.feature_id.unwrap_or_else(|| {
                FeatureId(format!("sketch_{}", FeatureId::new_v4().0.replace('-', "")))
            });
            let support = input
                .support
                .unwrap_or(SketchSupport::Plane(PlaneRef::StandardXY));
            let name = input.name.unwrap_or_else(|| "Sketch".to_string());
            let mut doc = SketchDoc::default();
            merge_sketch_inputs(&mut doc, input.entities, input.constraints, &input.macros);
            project.part.features.push(FeatureNode {
                id: fid,
                name,
                kind: FeatureKind::Sketch { support, doc },
                suppressed: false,
            });
        }
    }

    Ok(())
}

fn merge_sketch_inputs(
    doc: &mut SketchDoc,
    entities: Vec<SketchEntity>,
    constraints: Vec<SketchConstraint>,
    macros: &[SketchMacro],
) {
    for ent in entities {
        if let Some(slot) = doc.entities.iter_mut().find(|e| e.id() == ent.id()) {
            *slot = ent;
        } else {
            doc.entities.push(ent);
        }
    }
    for con in constraints {
        if let Some(slot) = doc.constraints.iter_mut().find(|c| c.id() == con.id()) {
            *slot = con;
        } else {
            doc.constraints.push(con);
        }
    }
    for m in macros {
        doc.expand_macro(m);
    }
}

fn outcome_from_parts(
    doc_id: &DocId,
    version: u64,
    evaluated: &EvaluatedPart,
    rebuild_report: RebuildReport,
) -> CommandOutcome {
    CommandOutcome {
        doc_id: doc_id.clone(),
        version,
        feature_statuses: evaluated.feature_statuses.clone(),
        rebuild_report,
        primary_body: evaluated.primary_body.clone(),
        solved_sketches: evaluated.solved_sketches.clone(),
    }
}

fn merge_rebuild_report(acc: &mut RebuildReport, step: &RebuildReport) {
    for id in &step.rebuilt_features {
        if !acc.rebuilt_features.contains(id) {
            acc.rebuilt_features.push(id.clone());
        }
    }
    for id in &step.cache_hits {
        if !acc.rebuilt_features.contains(id) && !acc.cache_hits.contains(id) {
            acc.cache_hits.push(id.clone());
        }
    }
    acc.pinned_selectors += step.pinned_selectors;
}

fn apply_pick_and_select(
    part_id: &PartId,
    evaluated: &EvaluatedPart,
    body: Option<&str>,
    kind: TopoKind,
    index: u32,
    append: bool,
    draft_selection: &mut Vec<TopoRef>,
) -> Result<(), DocError> {
    if kind == TopoKind::Vertex {
        return Err(DocError::InvalidInput(
            "vertex picking is not supported for selection".to_string(),
        ));
    }
    let (body_name, eval_body) = resolve_body_in_evaluated(evaluated, body)?;
    let item = lookup_topo_item(part_id, eval_body, kind, index).ok_or_else(|| {
        DocError::InvalidInput(format!(
            "{kind:?} index {index} not found on body '{body_name}'"
        ))
    })?;
    if append {
        let already_present = draft_selection.iter().any(|existing| {
            existing.part_id == item.topo_ref.part_id
                && (existing.stable_id == item.topo_ref.stable_id
                    || existing.stable_id.stable_hash() == item.topo_ref.stable_id.stable_hash())
        });
        if !already_present {
            draft_selection.push(item.topo_ref);
        }
    } else {
        *draft_selection = vec![item.topo_ref];
    }
    Ok(())
}

fn is_selection_cmd(cmd: &DocCommand) -> bool {
    matches!(
        cmd,
        DocCommand::SetSelection { .. } | DocCommand::PickAndSelect { .. }
    )
}

fn is_history_cmd(cmd: &DocCommand) -> bool {
    matches!(cmd, DocCommand::Undo | DocCommand::Redo)
}

fn resolve_body<'a>(
    snap: &'a EvaluatedDocSnapshot,
    body: Option<&str>,
) -> Result<(&'a str, &'a EvaluatedBody), DocError> {
    resolve_body_in_evaluated(&snap.evaluated, body)
}

fn resolve_body_in_evaluated<'a>(
    evaluated: &'a EvaluatedPart,
    body: Option<&str>,
) -> Result<(&'a str, &'a EvaluatedBody), DocError> {
    let target_name = match body {
        Some(name) => name,
        None => evaluated
            .primary_body
            .as_deref()
            .ok_or_else(|| DocError::InvalidInput("document has no active body".to_string()))?,
    };
    let eval_body = evaluated
        .bodies
        .get(target_name)
        .ok_or_else(|| DocError::InvalidInput(format!("body '{target_name}' not found")))?;
    Ok((eval_body.name.as_str(), eval_body))
}

fn lookup_topo_item(
    part_id: &PartId,
    eval_body: &EvaluatedBody,
    kind: TopoKind,
    index: u32,
) -> Option<TopoInspectItem> {
    let (name, sig) = match kind {
        TopoKind::Face => (
            eval_body.topo_map.face_name(index)?,
            eval_body.topo_map.face_signature(index)?,
        ),
        TopoKind::Edge => (
            eval_body.topo_map.edge_name(index)?,
            eval_body.topo_map.edge_signature(index)?,
        ),
        TopoKind::Vertex => return None,
    };
    let topo_ref = TopoRef {
        part_id: part_id.clone(),
        stable_id: name.clone(),
        fallback_hint: Some(sig.clone()),
        selector_origin: None,
    };
    Some(TopoInspectItem {
        index,
        short_label: name.short_label(),
        topo_ref,
        signature: sig.clone(),
    })
}

fn filter_topo_items(
    items: Vec<(u32, TopoRef, cad_types::GeomSignature)>,
    feature_id: Option<&FeatureId>,
) -> Vec<TopoInspectItem> {
    items
        .into_iter()
        .filter(|(_, topo_ref, _)| match feature_id {
            Some(fid) => {
                topo_ref.stable_id.origin_feature == *fid
                    || topo_ref
                        .stable_id
                        .history_ops
                        .iter()
                        .any(|step| step.feature_id == *fid)
            }
            None => true,
        })
        .map(|(index, topo_ref, signature)| TopoInspectItem {
            index,
            short_label: topo_ref.stable_id.short_label(),
            topo_ref,
            signature,
        })
        .collect()
}

fn resolve_measure_ref(
    kind: TopoKind,
    topo_ref: &TopoRef,
    eval_body: &EvaluatedBody,
    param_name: &str,
) -> Result<u32, DocError> {
    if kind == TopoKind::Vertex {
        return Err(DocError::InvalidInput(format!(
            "distance measurement parameter '{param_name}' does not support TopoKind::Vertex"
        )));
    }
    let role_matches = match (&topo_ref.stable_id.role, kind) {
        (TopoRole::DerivedEdge { .. } | TopoRole::BoundaryEdge { .. }, TopoKind::Edge) => true,
        (TopoRole::DerivedEdge { .. } | TopoRole::BoundaryEdge { .. }, TopoKind::Face) => false,
        (TopoRole::Imported(_), TopoKind::Face | TopoKind::Edge) => true,
        (_, TopoKind::Face) => true,
        (_, TopoKind::Edge) => false,
        (_, TopoKind::Vertex) => false,
    };
    let hint_matches = topo_ref
        .fallback_hint
        .as_ref()
        .is_none_or(|h| h.kind == kind);
    if !role_matches || !hint_matches {
        return Err(DocError::InvalidInput(format!(
            "distance measurement '{param_name}' reference does not match {kind:?}"
        )));
    }

    let measure_fid = FeatureId("measure".to_string());
    let idx = resolve_ref(topo_ref, &eval_body.topo_map, &measure_fid, param_name)
        .map_err(DocError::BrokenReference)?;

    let name_matches = match kind {
        TopoKind::Face => eval_body.topo_map.face_name(idx).is_some_and(|n| {
            *n == topo_ref.stable_id || n.stable_hash() == topo_ref.stable_id.stable_hash()
        }),
        TopoKind::Edge => eval_body.topo_map.edge_name(idx).is_some_and(|n| {
            *n == topo_ref.stable_id || n.stable_hash() == topo_ref.stable_id.stable_hash()
        }),
        TopoKind::Vertex => false,
    };
    if !name_matches {
        return Err(DocError::InvalidInput(format!(
            "distance measurement '{param_name}' resolved to incompatible topology entity {idx}"
        )));
    }

    Ok(idx)
}

fn format_step_error(step_index: usize, err: DocError, wrap_tx_error: bool) -> DocError {
    if !wrap_tx_error {
        return err;
    }
    let suggestion = build_tx_suggestion(&err);
    DocError::TransactionFailed {
        step_index,
        cause: Box::new(err),
        suggestion,
    }
}

fn build_tx_suggestion(err: &DocError) -> String {
    match err {
        DocError::BrokenReference(diag) => {
            if diag.candidate_alternatives.is_empty() {
                format!(
                    "Re-select broken reference '{}' on feature '{}' or replace it with a SemanticSelector; no candidate alternatives matched.",
                    diag.param_name, diag.feature_id
                )
            } else {
                let candidates: Vec<String> = diag
                    .candidate_alternatives
                    .iter()
                    .map(|c| format!("{} (score {:.2})", c.topo_ref.stable_id.short_label(), c.score))
                    .collect();
                format!(
                    "Replace broken reference '{}' on feature '{}' with one of the candidate alternatives: {}.",
                    diag.param_name,
                    diag.feature_id,
                    candidates.join(", ")
                )
            }
        }
        DocError::SketchSolveFailed {
            feature_id,
            status,
            dof,
            conflicting_constraints,
        } => format!(
            "Repair sketch '{feature_id}' ({status}, dof={dof}) by adjusting or removing conflicting constraints: {conflicting_constraints:?}."
        ),
        DocError::ProfileExtractionFailed { feature_id, reason } => format!(
            "Ensure sketch '{feature_id}' defines closed non-self-intersecting loops ({reason})."
        ),
        DocError::Kernel(kerr) => format!(
            "Kernel operation failed ({}): check dimensions, fillet/chamfer radius bounds, and edge/face selections.",
            kerr.code
        ),
        DocError::CyclicDependency(_) => {
            "Break the cyclic parameter reference in ParamTable so parameter expressions form an acyclic DAG.".to_string()
        }
        DocError::InvalidExpression(_) => {
            "Fix the expression syntax or define all referenced parameters in ParamTable."
                .to_string()
        }
        DocError::ParamNotFound(name) => {
            format!("Define parameter '{name}' before referencing or deleting it.")
        }
        DocError::FeatureNotFound(id) => {
            format!("Ensure feature '{id}' exists in PartTree and appears before dependent features.")
        }
        DocError::NothingToUndo => "No earlier document state is available on the undo stack.".to_string(),
        DocError::NothingToRedo => "No undone document state is available on the redo stack.".to_string(),
        DocError::InvalidInput(msg) => {
            format!("Review transaction command inputs and feature order ({msg}).")
        }
        DocError::IoError(msg) => format!("Check file path and filesystem permissions ({msg})."),
        DocError::DocNotFound(id) | DocError::DocAlreadyExists(id) => {
            format!("Verify document id '{id}' in DocRegistry.")
        }
        DocError::TransactionFailed { suggestion, .. } => suggestion.clone(),
    }
}
