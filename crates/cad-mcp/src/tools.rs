use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use cad_doc::{
    CommandOutcome, DocCommand, DocQuery, DocRegistry, DocSummary, ExportFormat, FeatureKind,
    FeatureNode, MeasureQuery, ParamDef, QueryResult, SketchConstraint, SketchEntity, SketchMacro,
    SketchSupport, TxOutcome,
};
use cad_render::{HeadlessRenderer, PlacedLabel, RenderOutput};
use cad_types::{
    DocError, DocId, FeatureId, OverlayLabel3D, RenderRequest, SectionPlane, TopoKind, TopoRef,
    ViewPreset,
};
use rmcp::{
    handler::server::wrapper::{Json, Parameters},
    model::{CallToolResult, ContentBlock},
    schemars::{self, JsonSchema},
    tool, tool_router, ErrorData,
};
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;
use uuid::Uuid;

/// Structured MCP tool error payload preserving full [`DocError`] diagnostics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpErrorPayload {
    pub code: String,
    pub message: String,
    pub error: DocError,
}

impl From<DocError> for McpErrorPayload {
    fn from(error: DocError) -> Self {
        Self {
            code: doc_error_code(&error).to_string(),
            message: error.to_string(),
            error,
        }
    }
}

pub(crate) fn doc_error_code(err: &DocError) -> &'static str {
    match err {
        DocError::Kernel(_) => "Kernel",
        DocError::DocNotFound(_) => "DocNotFound",
        DocError::DocAlreadyExists(_) => "DocAlreadyExists",
        DocError::FeatureNotFound(_) => "FeatureNotFound",
        DocError::ParamNotFound(_) => "ParamNotFound",
        DocError::InvalidExpression(_) => "InvalidExpression",
        DocError::CyclicDependency(_) => "CyclicDependency",
        DocError::SketchSolveFailed { .. } => "SketchSolveFailed",
        DocError::ProfileExtractionFailed { .. } => "ProfileExtractionFailed",
        DocError::BrokenReference(_) => "BrokenReference",
        DocError::TransactionFailed { .. } => "TransactionFailed",
        DocError::NothingToUndo => "NothingToUndo",
        DocError::NothingToRedo => "NothingToRedo",
        DocError::IoError(_) => "IoError",
        DocError::InvalidInput(_) => "InvalidInput",
    }
}

fn mcp_err(err: DocError) -> Json<McpErrorPayload> {
    Json(McpErrorPayload::from(err))
}

fn default_render_width() -> u32 {
    800
}

fn default_render_height() -> u32 {
    600
}

fn default_true() -> bool {
    true
}

/// Output returned by `doc_list`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DocListOutput {
    pub docs: Vec<DocSummary>,
    pub session_doc_id: Option<String>,
}

/// Parameters for `doc_create`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct DocCreateParams {
    #[serde(default)]
    pub doc_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

/// Output returned by `doc_create`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DocCreateOutput {
    pub doc_id: String,
    pub name: String,
}

/// Parameters for `doc_open`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct DocOpenParams {
    pub path: String,
    #[serde(default)]
    pub doc_id: Option<String>,
}

/// Output returned by `doc_open`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DocOpenOutput {
    pub doc_id: String,
}

/// Parameters for `doc_save`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct DocSaveParams {
    #[serde(default)]
    pub doc_id: Option<String>,
    pub path: String,
}

/// Output returned by `doc_save`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DocSaveOutput {
    pub doc_id: String,
    pub saved_path: String,
}

/// Parameters for `doc_close` and other doc-scoped zero-arg tools.
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct OptionalDocParams {
    #[serde(default)]
    pub doc_id: Option<String>,
}

/// Output returned by `doc_close`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DocCloseOutput {
    pub doc_id: String,
    pub closed: bool,
}

/// Parameters for `doc_export`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct DocExportParams {
    #[serde(default)]
    pub doc_id: Option<String>,
    pub path: String,
    pub format: ExportFormat,
}

/// Output returned by `doc_export`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DocExportOutput {
    pub doc_id: String,
    pub path: String,
    pub format: ExportFormat,
    pub bytes: u64,
}

/// Parameters for `doc_import_step`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct DocImportStepParams {
    #[serde(default)]
    pub doc_id: Option<String>,
    pub path: String,
    #[serde(default)]
    pub feature_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub body_name: Option<String>,
}

/// Parameters for `tx_apply`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct TxApplyParams {
    #[serde(default)]
    pub doc_id: Option<String>,
    pub commands: Vec<DocCommand>,
}

/// Parameters for `param_set`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ParamSetParams {
    #[serde(default)]
    pub doc_id: Option<String>,
    pub params: BTreeMap<String, ParamDef>,
}

/// Parameters for `rollback_set`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct RollbackSetParams {
    #[serde(default)]
    pub doc_id: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
}

/// Parameters for `sketch_upsert`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SketchUpsertParams {
    #[serde(default)]
    pub doc_id: Option<String>,
    #[serde(default)]
    pub feature_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub support: Option<SketchSupport>,
    #[serde(default)]
    pub entities: Vec<SketchEntity>,
    #[serde(default)]
    pub constraints: Vec<SketchConstraint>,
    #[serde(default)]
    pub macros: Vec<SketchMacro>,
    #[serde(default)]
    pub replace: bool,
}

/// Parameters for `feature_add`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct FeatureAddParams {
    #[serde(default)]
    pub doc_id: Option<String>,
    pub node: FeatureNode,
    #[serde(default)]
    pub after: Option<String>,
}

/// Parameters for `feature_edit`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct FeatureEditParams {
    #[serde(default)]
    pub doc_id: Option<String>,
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub kind: FeatureKind,
}

/// Parameters for `feature_delete`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct FeatureDeleteParams {
    #[serde(default)]
    pub doc_id: Option<String>,
    pub id: String,
}

/// Parameters for `feature_suppress`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct FeatureSuppressParams {
    #[serde(default)]
    pub doc_id: Option<String>,
    pub id: String,
    pub suppressed: bool,
}

/// Parameters for `feature_reorder`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct FeatureReorderParams {
    #[serde(default)]
    pub doc_id: Option<String>,
    pub id: String,
    pub new_index: usize,
}

/// Parameters for `inspect_topology`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct InspectTopologyParams {
    #[serde(default)]
    pub doc_id: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub feature_id: Option<String>,
    #[serde(default)]
    pub kind: Option<TopoKind>,
}

/// Parameters for `measure`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct MeasureParams {
    #[serde(default)]
    pub doc_id: Option<String>,
    pub query: MeasureQuery,
}

/// Parameters for `render_view`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct RenderViewParams {
    #[serde(default)]
    pub doc_id: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub preset: ViewPreset,
    #[serde(default)]
    pub camera_eye: Option<[f64; 3]>,
    #[serde(default)]
    pub camera_target: Option<[f64; 3]>,
    #[serde(default = "default_render_width")]
    pub width: u32,
    #[serde(default = "default_render_height")]
    pub height: u32,
    #[serde(default = "default_true")]
    pub overlay_tnp_labels: bool,
    #[serde(default)]
    pub section_plane: Option<SectionPlane>,
    #[serde(default)]
    pub highlight_face_indices: Vec<u32>,
    #[serde(default)]
    pub highlight_edge_indices: Vec<u32>,
    #[serde(default)]
    pub out_path: Option<String>,
}

/// Mapping from an overlaid 2D TNP short label to its underlying topology reference and 3D anchor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LabelLegendEntry {
    pub label: String,
    pub kind: TopoKind,
    pub index: u32,
    pub topo_ref: TopoRef,
    pub centroid: [f64; 3],
}

/// JSON metadata block returned alongside the rendered PNG image by `render_view`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RenderViewMetadata {
    pub doc_id: String,
    pub body: String,
    pub width: u32,
    pub height: u32,
    pub backend: String,
    pub visible_labels: Vec<PlacedLabel>,
    pub label_legend: Vec<LabelLegendEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub out_path: Option<String>,
}

/// Renders an evaluated document snapshot via `HeadlessRenderer`, optionally saving PNG bytes to `out_path`.
pub async fn render_doc_snapshot(
    registry: &DocRegistry,
    renderer: Arc<HeadlessRenderer>,
    doc_id: &DocId,
    body: Option<String>,
    request: RenderRequest,
    out_path: Option<PathBuf>,
) -> Result<(RenderOutput, RenderViewMetadata), DocError> {
    let snap = registry.snapshot(doc_id).await?;
    let body_name = match body.as_deref() {
        Some(name) => require_non_empty(name.to_string(), "body")?,
        None => snap.evaluated.primary_body.clone().ok_or_else(|| {
            DocError::InvalidInput("document has no active body to render".to_string())
        })?,
    };
    let eval_body = snap
        .evaluated
        .bodies
        .get(&body_name)
        .ok_or_else(|| DocError::InvalidInput(format!("body '{body_name}' not found")))?;

    let (labels, legend_candidates) = if request.overlay_tnp_labels {
        let part_id = &snap.project.part.part_id;
        let faces = eval_body.topo_map.all_faces(part_id);
        let edges = eval_body.topo_map.all_edges(part_id);
        let mut labels = Vec::with_capacity(faces.len() + edges.len());
        let mut candidates = Vec::with_capacity(faces.len() + edges.len());

        for (index, topo_ref, sig) in faces {
            let text = topo_ref.stable_id.short_label();
            labels.push(OverlayLabel3D {
                text: text.clone(),
                kind: TopoKind::Face,
                position: sig.centroid,
            });
            candidates.push(LabelLegendEntry {
                label: text,
                kind: TopoKind::Face,
                index,
                topo_ref,
                centroid: sig.centroid,
            });
        }
        for (index, topo_ref, sig) in edges {
            let text = topo_ref.stable_id.short_label();
            labels.push(OverlayLabel3D {
                text: text.clone(),
                kind: TopoKind::Edge,
                position: sig.centroid,
            });
            candidates.push(LabelLegendEntry {
                label: text,
                kind: TopoKind::Edge,
                index,
                topo_ref,
                centroid: sig.centroid,
            });
        }
        (labels, candidates)
    } else {
        (Vec::new(), Vec::new())
    };

    let mesh = eval_body.mesh.clone();
    let backend = renderer.backend_info();
    let out_path_clone = out_path.clone();

    let output = tokio::task::spawn_blocking(move || {
        let rendered = renderer
            .render_mesh(&mesh, &labels, &request)
            .map_err(DocError::Kernel)?;
        if let Some(ref path) = out_path_clone {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent).map_err(|e| {
                    DocError::IoError(format!(
                        "failed to create render output directory '{}': {e}",
                        parent.display()
                    ))
                })?;
            }
            std::fs::write(path, &rendered.png_bytes).map_err(|e| {
                DocError::IoError(format!(
                    "failed to write rendered PNG '{}': {e}",
                    path.display()
                ))
            })?;
        }
        Ok::<RenderOutput, DocError>(rendered)
    })
    .await
    .map_err(|e| DocError::InvalidInput(format!("render worker task failed: {e}")))??;

    let visible_keys: HashSet<(&str, TopoKind)> = output
        .visible_labels
        .iter()
        .map(|l| (l.text.as_str(), l.kind))
        .collect();
    let label_legend = legend_candidates
        .into_iter()
        .filter(|entry| visible_keys.contains(&(entry.label.as_str(), entry.kind)))
        .collect();

    let meta = RenderViewMetadata {
        doc_id: doc_id.0.clone(),
        body: body_name,
        width: output.width,
        height: output.height,
        backend,
        visible_labels: output.visible_labels.clone(),
        label_legend,
        out_path: out_path.map(|p| p.to_string_lossy().into_owned()),
    };

    Ok((output, meta))
}

/// MCP server exposing the full M1 parametric CAD tool surface backed by `DocRegistry` and `HeadlessRenderer`.
#[derive(Clone)]
pub struct CadMcpServer {
    registry: Arc<DocRegistry>,
    renderer: Arc<HeadlessRenderer>,
    session_doc_id: Arc<RwLock<Option<DocId>>>,
}

impl fmt::Debug for CadMcpServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CadMcpServer")
            .field("backend", &self.renderer.backend_info())
            .finish_non_exhaustive()
    }
}

impl CadMcpServer {
    /// Constructs a `CadMcpServer` bound to a shared `DocRegistry` and `HeadlessRenderer`.
    pub fn new(registry: Arc<DocRegistry>, renderer: Arc<HeadlessRenderer>) -> Self {
        Self {
            registry,
            renderer,
            session_doc_id: Arc::new(RwLock::new(None)),
        }
    }

    async fn resolve_target_doc(&self, doc_id: Option<String>) -> Result<DocId, DocError> {
        match doc_id {
            Some(raw) => Ok(DocId(require_non_empty(raw, "doc_id")?)),
            None => self.session_doc_id.read().await.clone().ok_or_else(|| {
                DocError::InvalidInput(
                    "no doc_id provided and no document is bound to this MCP session; call doc_create or doc_open first"
                        .to_string(),
                )
            }),
        }
    }

    async fn bind_session_doc(&self, doc_id: &DocId) {
        let mut guard = self.session_doc_id.write().await;
        *guard = Some(doc_id.clone());
    }

    async fn clear_session_doc_if_matches(&self, doc_id: &DocId) {
        let mut guard = self.session_doc_id.write().await;
        if guard.as_ref() == Some(doc_id) {
            *guard = None;
        }
    }
}

#[tool_router(server_handler)]
impl CadMcpServer {
    /// Lists all open documents in the shared daemon registry and the current session's bound `doc_id`.
    #[tool(
        name = "doc_list",
        description = "List all open CAD documents in the shared registry along with this session's bound doc_id."
    )]
    pub async fn doc_list(&self) -> Result<Json<DocListOutput>, Json<McpErrorPayload>> {
        let session_doc_id = self
            .session_doc_id
            .read()
            .await
            .as_ref()
            .map(|d| d.0.clone());
        Ok(Json(DocListOutput {
            docs: self.registry.list_docs(),
            session_doc_id,
        }))
    }

    /// Creates a new isolated parametric CAD document and binds it as this session's active document.
    #[tool(
        name = "doc_create",
        description = "Create a new empty parametric CAD document and bind it to the current MCP session."
    )]
    pub async fn doc_create(
        &self,
        Parameters(params): Parameters<DocCreateParams>,
    ) -> Result<Json<DocCreateOutput>, Json<McpErrorPayload>> {
        let doc_id = self
            .registry
            .create_doc(params.doc_id.map(DocId), params.name)
            .await
            .map_err(mcp_err)?;
        self.bind_session_doc(&doc_id).await;
        let name = self
            .registry
            .snapshot(&doc_id)
            .await
            .map(|s| s.project.doc_name.clone())
            .unwrap_or_else(|_| "Untitled".to_string());
        Ok(Json(DocCreateOutput {
            doc_id: doc_id.0,
            name,
        }))
    }

    /// Opens a `.scadproj` directory or `.json` project file, rebuilds it, and binds it to the session.
    #[tool(
        name = "doc_open",
        description = "Open and rebuild a .scadproj or .json CAD project, binding it to the current MCP session."
    )]
    pub async fn doc_open(
        &self,
        Parameters(params): Parameters<DocOpenParams>,
    ) -> Result<Json<DocOpenOutput>, Json<McpErrorPayload>> {
        let path = require_non_empty(params.path, "path").map_err(mcp_err)?;
        let doc_id = self
            .registry
            .open_doc(Path::new(&path), params.doc_id.map(DocId))
            .await
            .map_err(mcp_err)?;
        self.bind_session_doc(&doc_id).await;
        Ok(Json(DocOpenOutput { doc_id: doc_id.0 }))
    }

    /// Atomically saves the target document as a `.scadproj` bundle or `.json` project file.
    #[tool(
        name = "doc_save",
        description = "Save the target CAD document atomically to a .scadproj directory or .json file."
    )]
    pub async fn doc_save(
        &self,
        Parameters(params): Parameters<DocSaveParams>,
    ) -> Result<Json<DocSaveOutput>, Json<McpErrorPayload>> {
        let target_doc = self
            .resolve_target_doc(params.doc_id)
            .await
            .map_err(mcp_err)?;
        let path = require_non_empty(params.path, "path").map_err(mcp_err)?;
        let saved_path = self
            .registry
            .save_doc(&target_doc, Path::new(&path))
            .await
            .map_err(mcp_err)?;
        Ok(Json(DocSaveOutput {
            doc_id: target_doc.0,
            saved_path: saved_path.to_string_lossy().into_owned(),
        }))
    }

    /// Closes an open document and clears this session's binding if it pointed to the closed document.
    #[tool(
        name = "doc_close",
        description = "Close an open CAD document and clear the session binding if it matched."
    )]
    pub async fn doc_close(
        &self,
        Parameters(params): Parameters<OptionalDocParams>,
    ) -> Result<Json<DocCloseOutput>, Json<McpErrorPayload>> {
        let target_doc = self
            .resolve_target_doc(params.doc_id)
            .await
            .map_err(mcp_err)?;
        self.registry
            .close_doc(&target_doc)
            .await
            .map_err(mcp_err)?;
        self.clear_session_doc_if_matches(&target_doc).await;
        Ok(Json(DocCloseOutput {
            doc_id: target_doc.0,
            closed: true,
        }))
    }

    /// Exports the target document's primary solid body as STEP, Binary STL, ASCII STL, or GLB.
    #[tool(
        name = "doc_export",
        description = "Export the target document's primary body to Step, StlBinary, StlAscii, or Glb."
    )]
    pub async fn doc_export(
        &self,
        Parameters(params): Parameters<DocExportParams>,
    ) -> Result<Json<DocExportOutput>, Json<McpErrorPayload>> {
        let target_doc = self
            .resolve_target_doc(params.doc_id)
            .await
            .map_err(mcp_err)?;
        let path = require_non_empty(params.path, "path").map_err(mcp_err)?;
        let bytes = self
            .registry
            .export_doc(&target_doc, Path::new(&path), params.format)
            .await
            .map_err(mcp_err)?;
        Ok(Json(DocExportOutput {
            doc_id: target_doc.0,
            path,
            format: params.format,
            bytes,
        }))
    }

    /// Imports a STEP file as an `ImportStep` feature in the target document's feature tree.
    #[tool(
        name = "doc_import_step",
        description = "Import an external STEP file into the target document as an ImportStep feature."
    )]
    pub async fn doc_import_step(
        &self,
        Parameters(params): Parameters<DocImportStepParams>,
    ) -> Result<Json<CommandOutcome>, Json<McpErrorPayload>> {
        let target_doc = self
            .resolve_target_doc(params.doc_id)
            .await
            .map_err(mcp_err)?;
        let path = require_non_empty(params.path, "path").map_err(mcp_err)?;
        let fid = match params.feature_id {
            Some(raw) => FeatureId(require_non_empty(raw, "feature_id").map_err(mcp_err)?),
            None => FeatureId(format!("import_step_{}", Uuid::new_v4().simple())),
        };
        let name = params.name.unwrap_or_else(|| "Import STEP".to_string());
        let node = FeatureNode {
            id: fid,
            name,
            kind: FeatureKind::ImportStep {
                path,
                body_name: params.body_name,
            },
            suppressed: false,
        };
        let outcome = self
            .registry
            .execute(&target_doc, DocCommand::AddFeature { node, after: None })
            .await
            .map_err(mcp_err)?;
        Ok(Json(outcome))
    }

    /// Executes an atomic batch of `DocCommand`s, rolling back completely if any step fails.
    #[tool(
        name = "tx_apply",
        description = "Execute a batch of DocCommands atomically with automatic rollback and diagnostics on failure."
    )]
    pub async fn tx_apply(
        &self,
        Parameters(params): Parameters<TxApplyParams>,
    ) -> Result<Json<TxOutcome>, Json<McpErrorPayload>> {
        let target_doc = self
            .resolve_target_doc(params.doc_id)
            .await
            .map_err(mcp_err)?;
        let outcome = self
            .registry
            .execute_tx(&target_doc, params.commands)
            .await
            .map_err(mcp_err)?;
        Ok(Json(outcome))
    }

    /// Upserts named parametric expressions in the target document's `ParamTable` and rebuilds.
    #[tool(
        name = "param_set",
        description = "Create or update named parametric expressions (mm/deg/unitless) and rebuild the part."
    )]
    pub async fn param_set(
        &self,
        Parameters(params): Parameters<ParamSetParams>,
    ) -> Result<Json<CommandOutcome>, Json<McpErrorPayload>> {
        let target_doc = self
            .resolve_target_doc(params.doc_id)
            .await
            .map_err(mcp_err)?;
        let outcome = self
            .registry
            .execute(
                &target_doc,
                DocCommand::SetParams {
                    params: params.params,
                },
            )
            .await
            .map_err(mcp_err)?;
        Ok(Json(outcome))
    }

    /// Moves the feature-tree rollback cursor to a specific feature ID or clears rollback (`null`).
    #[tool(
        name = "rollback_set",
        description = "Set or clear the feature-tree rollback cursor and rebuild."
    )]
    pub async fn rollback_set(
        &self,
        Parameters(params): Parameters<RollbackSetParams>,
    ) -> Result<Json<CommandOutcome>, Json<McpErrorPayload>> {
        let target_doc = self
            .resolve_target_doc(params.doc_id)
            .await
            .map_err(mcp_err)?;
        let cursor = match params.cursor {
            Some(raw) => Some(FeatureId(
                require_non_empty(raw, "cursor").map_err(mcp_err)?,
            )),
            None => None,
        };
        let outcome = self
            .registry
            .execute(&target_doc, DocCommand::SetRollback { cursor })
            .await
            .map_err(mcp_err)?;
        Ok(Json(outcome))
    }

    /// Creates or edits a parametric 2D sketch (expanding any `SketchMacro`s), solves constraints, and extracts profiles.
    #[tool(
        name = "sketch_upsert",
        description = "Create or edit a 2D sketch feature (with optional entities, constraints, and macros), returning solve status, DOF, and extracted profiles."
    )]
    pub async fn sketch_upsert(
        &self,
        Parameters(params): Parameters<SketchUpsertParams>,
    ) -> Result<Json<CommandOutcome>, Json<McpErrorPayload>> {
        let target_doc = self
            .resolve_target_doc(params.doc_id)
            .await
            .map_err(mcp_err)?;
        let feature_id = match params.feature_id {
            Some(raw) => Some(FeatureId(
                require_non_empty(raw, "feature_id").map_err(mcp_err)?,
            )),
            None => None,
        };

        let cmd = DocCommand::UpsertSketch {
            feature_id,
            name: params.name,
            support: params.support,
            entities: params.entities,
            constraints: params.constraints,
            macros: params.macros,
            replace: params.replace,
        };

        let outcome = self
            .registry
            .execute(&target_doc, cmd)
            .await
            .map_err(mcp_err)?;
        Ok(Json(outcome))
    }

    /// Adds a feature node to the target document's feature tree (optionally after `after`) and rebuilds.
    #[tool(
        name = "feature_add",
        description = "Add a feature node (DatumPlane, Extrude, Revolve, Fillet, Chamfer, Boolean, etc.) to the part tree."
    )]
    pub async fn feature_add(
        &self,
        Parameters(params): Parameters<FeatureAddParams>,
    ) -> Result<Json<CommandOutcome>, Json<McpErrorPayload>> {
        let target_doc = self
            .resolve_target_doc(params.doc_id)
            .await
            .map_err(mcp_err)?;
        let after = match params.after {
            Some(raw) => Some(FeatureId(require_non_empty(raw, "after").map_err(mcp_err)?)),
            None => None,
        };
        let outcome = self
            .registry
            .execute(
                &target_doc,
                DocCommand::AddFeature {
                    node: params.node,
                    after,
                },
            )
            .await
            .map_err(mcp_err)?;
        Ok(Json(outcome))
    }

    /// Updates an existing feature's specification and optional display name and rebuilds.
    #[tool(
        name = "feature_edit",
        description = "Edit an existing feature's FeatureKind specification and optional display name."
    )]
    pub async fn feature_edit(
        &self,
        Parameters(params): Parameters<FeatureEditParams>,
    ) -> Result<Json<CommandOutcome>, Json<McpErrorPayload>> {
        let target_doc = self
            .resolve_target_doc(params.doc_id)
            .await
            .map_err(mcp_err)?;
        let id = FeatureId(require_non_empty(params.id, "id").map_err(mcp_err)?);
        let outcome = self
            .registry
            .execute(
                &target_doc,
                DocCommand::EditFeature {
                    id,
                    name: params.name,
                    kind: params.kind,
                },
            )
            .await
            .map_err(mcp_err)?;
        Ok(Json(outcome))
    }

    /// Deletes a feature from the target document's feature tree and rebuilds.
    #[tool(
        name = "feature_delete",
        description = "Delete a feature from the part tree and rebuild."
    )]
    pub async fn feature_delete(
        &self,
        Parameters(params): Parameters<FeatureDeleteParams>,
    ) -> Result<Json<CommandOutcome>, Json<McpErrorPayload>> {
        let target_doc = self
            .resolve_target_doc(params.doc_id)
            .await
            .map_err(mcp_err)?;
        let id = FeatureId(require_non_empty(params.id, "id").map_err(mcp_err)?);
        let outcome = self
            .registry
            .execute(&target_doc, DocCommand::DeleteFeature { id })
            .await
            .map_err(mcp_err)?;
        Ok(Json(outcome))
    }

    /// Toggles suppression on an existing feature without removing it from the tree.
    #[tool(
        name = "feature_suppress",
        description = "Suppress or unsuppress an existing feature without deleting it."
    )]
    pub async fn feature_suppress(
        &self,
        Parameters(params): Parameters<FeatureSuppressParams>,
    ) -> Result<Json<CommandOutcome>, Json<McpErrorPayload>> {
        let target_doc = self
            .resolve_target_doc(params.doc_id)
            .await
            .map_err(mcp_err)?;
        let id = FeatureId(require_non_empty(params.id, "id").map_err(mcp_err)?);
        let outcome = self
            .registry
            .execute(
                &target_doc,
                DocCommand::SuppressFeature {
                    id,
                    suppressed: params.suppressed,
                },
            )
            .await
            .map_err(mcp_err)?;
        Ok(Json(outcome))
    }

    /// Reorders an existing feature to `new_index` in the feature tree and rebuilds.
    #[tool(
        name = "feature_reorder",
        description = "Move an existing feature to a new 0-based index in the part tree and rebuild."
    )]
    pub async fn feature_reorder(
        &self,
        Parameters(params): Parameters<FeatureReorderParams>,
    ) -> Result<Json<CommandOutcome>, Json<McpErrorPayload>> {
        let target_doc = self
            .resolve_target_doc(params.doc_id)
            .await
            .map_err(mcp_err)?;
        let id = FeatureId(require_non_empty(params.id, "id").map_err(mcp_err)?);
        let outcome = self
            .registry
            .execute(
                &target_doc,
                DocCommand::ReorderFeature {
                    id,
                    new_index: params.new_index,
                },
            )
            .await
            .map_err(mcp_err)?;
        Ok(Json(outcome))
    }

    /// Returns the document's feature tree, parameters, rollback cursor, and active body names.
    #[tool(
        name = "inspect_tree",
        description = "Inspect the target document's feature tree, parameters, statuses, and active bodies."
    )]
    pub async fn inspect_tree(
        &self,
        Parameters(params): Parameters<OptionalDocParams>,
    ) -> Result<Json<QueryResult>, Json<McpErrorPayload>> {
        let target_doc = self
            .resolve_target_doc(params.doc_id)
            .await
            .map_err(mcp_err)?;
        let result = self
            .registry
            .query(&target_doc, DocQuery::InspectTree)
            .await
            .map_err(mcp_err)?;
        Ok(Json(result))
    }

    /// Returns persistent topological references, geometric signatures, and short overlay labels for faces/edges.
    #[tool(
        name = "inspect_topology",
        description = "Inspect persistent TopoRefs, GeomSignatures, and short labels for faces and edges of a body."
    )]
    pub async fn inspect_topology(
        &self,
        Parameters(params): Parameters<InspectTopologyParams>,
    ) -> Result<Json<QueryResult>, Json<McpErrorPayload>> {
        let target_doc = self
            .resolve_target_doc(params.doc_id)
            .await
            .map_err(mcp_err)?;
        let feature_id = match params.feature_id {
            Some(raw) => Some(FeatureId(
                require_non_empty(raw, "feature_id").map_err(mcp_err)?,
            )),
            None => None,
        };
        let result = self
            .registry
            .query(
                &target_doc,
                DocQuery::InspectTopology {
                    body: params.body,
                    feature_id,
                    kind: params.kind,
                },
            )
            .await
            .map_err(mcp_err)?;
        Ok(Json(result))
    }

    /// Computes mass properties or exact B-Rep closest distance between two topological sub-entities.
    #[tool(
        name = "measure",
        description = "Measure solid mass properties or exact closest distance between two topological references."
    )]
    pub async fn measure(
        &self,
        Parameters(params): Parameters<MeasureParams>,
    ) -> Result<Json<QueryResult>, Json<McpErrorPayload>> {
        let target_doc = self
            .resolve_target_doc(params.doc_id)
            .await
            .map_err(mcp_err)?;
        let result = self
            .registry
            .query(&target_doc, DocQuery::Measure(params.query))
            .await
            .map_err(mcp_err)?;
        Ok(Json(result))
    }

    /// Renders an offscreen PNG view of the target document's body with optional TNP label overlays and section cut.
    #[tool(
        name = "render_view",
        description = "Render a headless PNG image of the part with optional TNP label overlays, section plane, and highlights."
    )]
    pub async fn render_view(
        &self,
        Parameters(params): Parameters<RenderViewParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let target_doc = match self.resolve_target_doc(params.doc_id).await {
            Ok(id) => id,
            Err(err) => return error_call_tool_result(err),
        };
        let out_path = match params.out_path {
            Some(raw) => match require_non_empty(raw, "out_path") {
                Ok(valid) => Some(PathBuf::from(valid)),
                Err(err) => return error_call_tool_result(err),
            },
            None => None,
        };

        let request = RenderRequest {
            preset: params.preset,
            camera_eye: params.camera_eye,
            camera_target: params.camera_target,
            width: params.width,
            height: params.height,
            overlay_tnp_labels: params.overlay_tnp_labels,
            section_plane: params.section_plane,
            highlight_face_indices: params.highlight_face_indices,
            highlight_edge_indices: params.highlight_edge_indices,
        };

        let (output, meta) = match render_doc_snapshot(
            &self.registry,
            Arc::clone(&self.renderer),
            &target_doc,
            params.body,
            request,
            out_path,
        )
        .await
        {
            Ok(res) => res,
            Err(err) => return error_call_tool_result(err),
        };

        let b64 = base64::engine::general_purpose::STANDARD.encode(&output.png_bytes);
        let meta_content = ContentBlock::json(meta)?;
        Ok(CallToolResult::success(vec![
            meta_content,
            ContentBlock::image(b64, "image/png"),
        ]))
    }

    /// Returns the currently selected topological references on the target document.
    #[tool(
        name = "viewport_get_selection",
        description = "Get the active topological selection list for the target document."
    )]
    pub async fn viewport_get_selection(
        &self,
        Parameters(params): Parameters<OptionalDocParams>,
    ) -> Result<Json<QueryResult>, Json<McpErrorPayload>> {
        let target_doc = self
            .resolve_target_doc(params.doc_id)
            .await
            .map_err(mcp_err)?;
        let result = self
            .registry
            .query(&target_doc, DocQuery::GetSelection)
            .await
            .map_err(mcp_err)?;
        Ok(Json(result))
    }
}

fn error_call_tool_result(err: DocError) -> Result<CallToolResult, ErrorData> {
    let payload = McpErrorPayload::from(err);
    Ok(CallToolResult::error(vec![ContentBlock::json(payload)?]))
}

fn require_non_empty(value: String, field: &str) -> Result<String, DocError> {
    if value.trim().is_empty() {
        return Err(DocError::InvalidInput(format!("{field} must not be empty")));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use cad_doc::{ConstraintId, DimValue, EntityId, ExprOrVal, ExtrudeOp};
    use rmcp::ServerHandler;

    use super::*;

    fn test_server() -> CadMcpServer {
        let registry = Arc::new(DocRegistry::new());
        let renderer = Arc::new(HeadlessRenderer::new().expect("renderer init"));
        CadMcpServer::new(registry, renderer)
    }

    #[test]
    fn server_exposes_all_21_m1_tools_with_schemas() {
        let server = test_server();
        let info = server.get_info();
        assert!(info.capabilities.tools.is_some());

        let tools = CadMcpServer::tool_router().list_all();
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
        assert_eq!(names.len(), 21);
        for expected in [
            "doc_list",
            "doc_create",
            "doc_open",
            "doc_save",
            "doc_close",
            "doc_export",
            "doc_import_step",
            "tx_apply",
            "param_set",
            "rollback_set",
            "sketch_upsert",
            "feature_add",
            "feature_edit",
            "feature_delete",
            "feature_suppress",
            "feature_reorder",
            "inspect_tree",
            "inspect_topology",
            "measure",
            "render_view",
            "viewport_get_selection",
        ] {
            assert!(names.contains(&expected), "missing tool {expected}");
        }
        for tool in tools {
            assert!(
                !tool.description.as_deref().unwrap_or("").is_empty(),
                "tool '{}' missing description",
                tool.name
            );
            if tool.name != "render_view" {
                assert!(
                    tool.output_schema.is_some(),
                    "tool '{}' missing outputSchema",
                    tool.name
                );
            }
        }
    }

    #[tokio::test]
    async fn session_binding_and_sketch_upsert_behave_cleanly() {
        let server = test_server();

        // Unbound session rejects omitted doc_id
        let err = server
            .inspect_tree(Parameters(OptionalDocParams { doc_id: None }))
            .await
            .map(|j| j.0)
            .map_err(|j| j.0)
            .unwrap_err();
        assert_eq!(err.code, "InvalidInput");

        // doc_create binds session_doc_id
        let created = server
            .doc_create(Parameters(DocCreateParams {
                doc_id: None,
                name: Some("UnitPart".to_string()),
            }))
            .await
            .map(|j| j.0)
            .map_err(|j| j.0)
            .unwrap();
        let doc_id = created.doc_id.clone();

        // sketch_upsert creates with macro expansion and solves to FullyConstrained
        let sk_out = server
            .sketch_upsert(Parameters(SketchUpsertParams {
                doc_id: None,
                feature_id: Some("sk1".to_string()),
                name: None,
                support: None,
                entities: Vec::new(),
                constraints: Vec::new(),
                macros: vec![SketchMacro::RectangleCenter {
                    cx: 0.0,
                    cy: 0.0,
                    width: DimValue::Literal(20.0),
                    height: DimValue::Literal(10.0),
                    construction: false,
                }],
                replace: false,
            }))
            .await
            .map(|j| j.0)
            .map_err(|j| j.0)
            .unwrap();
        assert_eq!(
            sk_out.solved_sketches[&FeatureId("sk1".to_string())]
                .profiles
                .len(),
            1
        );

        // Incremental edit on sk1 appends extra construction entities while keeping rectangle
        let sk_edit = server
            .sketch_upsert(Parameters(SketchUpsertParams {
                doc_id: None,
                feature_id: Some("sk1".to_string()),
                name: Some("Updated Sketch".to_string()),
                support: None,
                entities: vec![SketchEntity::Point {
                    id: EntityId(100),
                    x: 5.0,
                    y: 5.0,
                    construction: true,
                }],
                constraints: vec![SketchConstraint::FixPoint {
                    id: ConstraintId(100),
                    point: EntityId(100),
                }],
                macros: Vec::new(),
                replace: false,
            }))
            .await
            .map(|j| j.0)
            .map_err(|j| j.0)
            .unwrap();
        assert_eq!(
            sk_edit.solved_sketches[&FeatureId("sk1".to_string())]
                .profiles
                .len(),
            1
        );

        // sketch_upsert with replace=true replaces entities cleanly, and tx_apply accepts UpsertSketch
        let sk_replace = server
            .sketch_upsert(Parameters(SketchUpsertParams {
                doc_id: None,
                feature_id: Some("sk1".to_string()),
                name: None,
                support: None,
                entities: vec![
                    SketchEntity::Point {
                        id: EntityId(1),
                        x: 0.0,
                        y: 0.0,
                        construction: false,
                    },
                    SketchEntity::Circle {
                        id: EntityId(2),
                        center: EntityId(1),
                        radius: 6.0,
                        construction: false,
                    },
                ],
                constraints: vec![
                    SketchConstraint::FixPoint {
                        id: ConstraintId(1),
                        point: EntityId(1),
                    },
                    SketchConstraint::Radius {
                        id: ConstraintId(2),
                        circle: EntityId(2),
                        value: DimValue::Literal(6.0),
                    },
                ],
                macros: Vec::new(),
                replace: true,
            }))
            .await
            .map(|j| j.0)
            .map_err(|j| j.0)
            .unwrap();
        assert_eq!(
            sk_replace.solved_sketches[&FeatureId("sk1".to_string())]
                .profiles
                .len(),
            1
        );

        // tx_apply with UpsertSketch + Extrude works atomically and rejects UpsertSketch on non-Sketch
        let tx_ok = server
            .tx_apply(Parameters(TxApplyParams {
                doc_id: None,
                commands: vec![
                    DocCommand::UpsertSketch {
                        feature_id: Some(FeatureId("sk_tx".to_string())),
                        name: Some("Tx Sketch".to_string()),
                        support: None,
                        entities: Vec::new(),
                        constraints: Vec::new(),
                        macros: vec![SketchMacro::RectangleCenter {
                            cx: 0.0,
                            cy: 0.0,
                            width: DimValue::Literal(12.0),
                            height: DimValue::Literal(12.0),
                            construction: false,
                        }],
                        replace: false,
                    },
                    DocCommand::AddFeature {
                        node: FeatureNode {
                            id: FeatureId("ex_tx".to_string()),
                            name: "Tx Boss".to_string(),
                            kind: FeatureKind::Extrude {
                                sketch_id: FeatureId("sk_tx".to_string()),
                                profile_id: None,
                                depth: ExprOrVal::Value(5.0),
                                operation: ExtrudeOp::NewBody,
                                symmetric: false,
                                flip_direction: false,
                                target_body: Some("tx_body".to_string()),
                            },
                            suppressed: false,
                        },
                        after: None,
                    },
                ],
            }))
            .await
            .map(|j| j.0)
            .map_err(|j| j.0)
            .unwrap();
        assert_eq!(tx_ok.steps_applied, 2);

        let non_sketch_err = server
            .sketch_upsert(Parameters(SketchUpsertParams {
                doc_id: None,
                feature_id: Some("ex_tx".to_string()),
                name: None,
                support: None,
                entities: Vec::new(),
                constraints: Vec::new(),
                macros: Vec::new(),
                replace: false,
            }))
            .await
            .map(|j| j.0)
            .map_err(|j| j.0)
            .unwrap_err();
        assert_eq!(non_sketch_err.code, "InvalidInput");

        // doc_close clears session binding
        let closed = server
            .doc_close(Parameters(OptionalDocParams { doc_id: None }))
            .await
            .map(|j| j.0)
            .map_err(|j| j.0)
            .unwrap();
        assert_eq!(closed.doc_id, doc_id);
        assert!(closed.closed);

        let err_after = server
            .inspect_tree(Parameters(OptionalDocParams { doc_id: None }))
            .await
            .map(|j| j.0)
            .map_err(|j| j.0)
            .unwrap_err();
        assert_eq!(err_after.code, "InvalidInput");

        // render_view on empty document returns CallToolResult with is_error = Some(true)
        server
            .doc_create(Parameters(DocCreateParams {
                doc_id: None,
                name: Some("EmptyRenderDoc".to_string()),
            }))
            .await
            .map(|j| j.0)
            .map_err(|j| j.0)
            .unwrap();
        let render_err = server
            .render_view(Parameters(RenderViewParams {
                doc_id: None,
                body: None,
                preset: ViewPreset::Iso,
                camera_eye: None,
                camera_target: None,
                width: 128,
                height: 128,
                overlay_tnp_labels: true,
                section_plane: None,
                highlight_face_indices: Vec::new(),
                highlight_edge_indices: Vec::new(),
                out_path: None,
            }))
            .await
            .expect("render_view returns CallToolResult::error on domain error");
        assert_eq!(render_err.is_error, Some(true));
    }
}
