use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cad_feature::{rebuild_part, EvaluatedPart, FeatureSnapshotCache, RebuildReport};
use cad_sketch::SlvsSketchSolver;
use cad_types::{DocError, DocId};
use dashmap::mapref::entry::Entry;
use dashmap::DashMap;
use tokio::sync::broadcast;

use crate::actor::DocActor;
use crate::commands::{
    CommandOutcome, DocCommand, DocQuery, DocSummary, EvaluatedDocSnapshot, QueryResult, TxOutcome,
};
use crate::events::DocEvent;
use crate::export::{
    ensure_parent_dir, export_glb, export_stl_ascii, export_stl_binary, ExportFormat,
};
use crate::project::{load_project, save_project, ProjectFile};

const EVENT_BUS_CAPACITY: usize = 256;

/// Thread-safe multi-document aggregate root registry isolating state per [`DocId`].
#[derive(Debug, Clone)]
pub struct DocRegistry {
    docs: Arc<DashMap<DocId, Arc<DocActor>>>,
    events: broadcast::Sender<DocEvent>,
}

impl Default for DocRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl DocRegistry {
    /// Creates a new empty multi-document registry.
    pub fn new() -> Self {
        let (events, _) = broadcast::channel(EVENT_BUS_CAPACITY);
        Self {
            docs: Arc::new(DashMap::new()),
            events,
        }
    }

    /// Subscribes to non-blocking document lifecycle, rebuild, and selection events.
    pub fn subscribe_events(&self) -> broadcast::Receiver<DocEvent> {
        self.events.subscribe()
    }

    /// Creates a new empty parametric document under `doc_id` (or a generated UUIDv4 if `None`).
    pub async fn create_doc(
        &self,
        doc_id: Option<DocId>,
        name: Option<String>,
    ) -> Result<DocId, DocError> {
        let id = resolve_doc_id(doc_id)?;
        let doc_name = name.unwrap_or_else(|| "Untitled".to_string());
        let project = ProjectFile::new(doc_name.clone());
        let evaluated = EvaluatedPart {
            part_id: project.part.part_id.clone(),
            bodies: BTreeMap::new(),
            primary_body: None,
            datum_planes: HashMap::new(),
            solved_sketches: HashMap::new(),
            feature_statuses: Vec::new(),
            rebuild_report: RebuildReport::default(),
        };
        let actor = Arc::new(DocActor::with_events(
            id.clone(),
            project,
            evaluated,
            FeatureSnapshotCache::default(),
            self.events.clone(),
        ));

        match self.docs.entry(id.clone()) {
            Entry::Occupied(_) => return Err(DocError::DocAlreadyExists(id.0)),
            Entry::Vacant(slot) => {
                drop(slot.insert(actor));
            }
        }
        let _ = self.events.send(DocEvent::DocCreated {
            doc_id: id.clone(),
            name: doc_name,
        });
        Ok(id)
    }

    /// Loads a `.scadproj` or `.json` project from `path`, rebuilds it on a blocking worker,
    /// and registers it under `doc_id` (or a generated UUIDv4 if `None`).
    pub async fn open_doc(&self, path: &Path, doc_id: Option<DocId>) -> Result<DocId, DocError> {
        let id = resolve_doc_id(doc_id)?;
        if self.docs.contains_key(&id) {
            return Err(DocError::DocAlreadyExists(id.0));
        }

        let path_buf = path.to_path_buf();
        let (project, evaluated, cache) = tokio::task::spawn_blocking(move || {
            let mut project = load_project(&path_buf)?;
            let mut cache = FeatureSnapshotCache::default();
            let evaluated = rebuild_part(
                &mut project.part,
                &project.params,
                &SlvsSketchSolver,
                &mut cache,
            )?;
            Ok::<_, DocError>((project, evaluated, cache))
        })
        .await
        .map_err(|e| DocError::InvalidInput(format!("open_doc worker task panicked: {e}")))??;

        let doc_name = project.doc_name.clone();
        let actor = Arc::new(DocActor::with_events(
            id.clone(),
            project,
            evaluated,
            cache,
            self.events.clone(),
        ));
        match self.docs.entry(id.clone()) {
            Entry::Occupied(_) => return Err(DocError::DocAlreadyExists(id.0)),
            Entry::Vacant(slot) => {
                drop(slot.insert(actor));
            }
        }
        let _ = self.events.send(DocEvent::DocOpened {
            doc_id: id.clone(),
            name: doc_name,
        });
        Ok(id)
    }

    /// Saves the document's current committed [`ProjectFile`] atomically to `path`.
    pub async fn save_doc(&self, doc_id: &DocId, path: &Path) -> Result<PathBuf, DocError> {
        let actor = self.get_actor(doc_id)?;
        let snap = actor.snapshot();
        let project = snap.project.clone();
        let path_buf = path.to_path_buf();

        tokio::task::spawn_blocking(move || save_project(&path_buf, &project))
            .await
            .map_err(|e| DocError::InvalidInput(format!("save_doc worker task panicked: {e}")))?
    }

    /// Unregisters `doc_id` from the registry, returning `DocNotFound` if absent.
    pub async fn close_doc(&self, doc_id: &DocId) -> Result<(), DocError> {
        if self.docs.remove(doc_id).is_some() {
            let _ = self.events.send(DocEvent::DocClosed {
                doc_id: doc_id.clone(),
            });
            Ok(())
        } else {
            Err(DocError::DocNotFound(doc_id.0.clone()))
        }
    }

    /// Lists summaries for all open documents deterministically sorted by `doc_id`.
    pub fn list_docs(&self) -> Vec<DocSummary> {
        let mut summaries: Vec<DocSummary> = self
            .docs
            .iter()
            .map(|entry| entry.value().summary())
            .collect();
        summaries.sort_by(|a, b| a.doc_id.cmp(&b.doc_id));
        summaries
    }

    /// Executes a single [`DocCommand`] serialized inside `doc_id`'s [`DocActor`].
    pub async fn execute(
        &self,
        doc_id: &DocId,
        cmd: DocCommand,
    ) -> Result<CommandOutcome, DocError> {
        let actor = self.get_actor(doc_id)?;
        actor.execute(cmd).await
    }

    /// Executes an atomic transaction of [`DocCommand`]s inside `doc_id`'s [`DocActor`].
    pub async fn execute_tx(
        &self,
        doc_id: &DocId,
        cmds: Vec<DocCommand>,
    ) -> Result<TxOutcome, DocError> {
        let actor = self.get_actor(doc_id)?;
        actor.execute_tx(cmds).await
    }

    /// Executes a lock-free read-only [`DocQuery`] against `doc_id`'s current snapshot.
    pub async fn query(&self, doc_id: &DocId, query: DocQuery) -> Result<QueryResult, DocError> {
        let actor = self.get_actor(doc_id)?;
        actor.query(query).await
    }

    /// Returns an immutable lock-free `Arc<EvaluatedDocSnapshot>` for `doc_id`.
    pub async fn snapshot(&self, doc_id: &DocId) -> Result<Arc<EvaluatedDocSnapshot>, DocError> {
        let actor = self.get_actor(doc_id)?;
        Ok(actor.snapshot())
    }

    /// Exports `doc_id`'s primary solid body in the requested [`ExportFormat`], returning bytes written.
    pub async fn export_doc(
        &self,
        doc_id: &DocId,
        path: &Path,
        format: ExportFormat,
    ) -> Result<u64, DocError> {
        let actor = self.get_actor(doc_id)?;
        let snap = actor.snapshot();
        let primary_name = snap.evaluated.primary_body.as_deref().ok_or_else(|| {
            DocError::InvalidInput("document has no primary body to export".to_string())
        })?;
        let body = snap.evaluated.bodies.get(primary_name).ok_or_else(|| {
            DocError::InvalidInput(format!("primary body '{primary_name}' not found"))
        })?;

        let path_buf = path.to_path_buf();
        match format {
            ExportFormat::Step => {
                let shape_arc = Arc::clone(&body.shape);
                tokio::task::spawn_blocking(move || {
                    ensure_parent_dir(&path_buf)?;
                    let shape = shape_arc.lock().map_err(|_| {
                        DocError::InvalidInput("internal shape mutex poisoned".to_string())
                    })?;
                    shape.export_step(&path_buf)?;
                    let meta = std::fs::metadata(&path_buf).map_err(|e| {
                        DocError::IoError(format!(
                            "failed to stat exported STEP file '{}': {e}",
                            path_buf.display()
                        ))
                    })?;
                    Ok(meta.len())
                })
                .await
                .map_err(|e| DocError::InvalidInput(format!("export worker task panicked: {e}")))?
            }
            ExportFormat::StlBinary | ExportFormat::StlAscii | ExportFormat::Glb => {
                let mesh = body.mesh.clone();
                tokio::task::spawn_blocking(move || match format {
                    ExportFormat::StlBinary => export_stl_binary(&mesh, &path_buf),
                    ExportFormat::StlAscii => export_stl_ascii(&mesh, &path_buf),
                    ExportFormat::Glb => export_glb(&mesh, &path_buf),
                    ExportFormat::Step => unreachable!(),
                })
                .await
                .map_err(|e| DocError::InvalidInput(format!("export worker task panicked: {e}")))?
            }
        }
    }

    fn get_actor(&self, doc_id: &DocId) -> Result<Arc<DocActor>, DocError> {
        self.docs
            .get(doc_id)
            .map(|entry| Arc::clone(entry.value()))
            .ok_or_else(|| DocError::DocNotFound(doc_id.0.clone()))
    }
}

fn resolve_doc_id(doc_id: Option<DocId>) -> Result<DocId, DocError> {
    match doc_id {
        Some(id) => {
            if id.0.trim().is_empty() {
                return Err(DocError::InvalidInput(
                    "doc_id must not be empty".to_string(),
                ));
            }
            Ok(id)
        }
        None => Ok(DocId::new_v4()),
    }
}
