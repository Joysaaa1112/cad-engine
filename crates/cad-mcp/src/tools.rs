use std::path::PathBuf;

use cad_kernel_occt::OcctShape;
use cad_types::{DocId, HistoryEntry, KernelError, KernelErrorCode};
use rmcp::{
    handler::server::wrapper::{Json, Parameters},
    schemars::{self, JsonSchema},
    tool, tool_router,
};
use serde::{Deserialize, Serialize};

use crate::registry::{SpikeDocEntry, SpikeDocRegistry};

/// Parameters for `spike_create_filleted_box`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateFilletedBoxParams {
    /// Optional document ID; when omitted a new UUIDv4 document ID is generated.
    #[serde(default)]
    pub doc_id: Option<String>,
    /// Box X extent in millimeters.
    pub dx: f64,
    /// Box Y extent in millimeters.
    pub dy: f64,
    /// Box Z extent in millimeters.
    pub dz: f64,
    /// Constant fillet radius in millimeters applied to every box edge.
    pub fillet_radius: f64,
}

/// Structured output returned by `spike_create_filleted_box`.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct CreateFilletedBoxOutput {
    pub doc_id: String,
    pub face_count: usize,
    pub edge_count: usize,
    pub volume_mm3: f64,
    pub history_entries: Vec<HistoryEntry>,
}

/// Parameters for `spike_export_step`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ExportStepParams {
    /// Document identifier returned by `spike_create_filleted_box`.
    pub doc_id: String,
    /// Output STEP file path.
    pub path: String,
}

/// Structured output returned by `spike_export_step`.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ExportStepOutput {
    pub doc_id: String,
    pub path: String,
    pub bytes: u64,
}

/// Structured output returned by `spike_doc_list`.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct DocListOutput {
    pub doc_ids: Vec<String>,
}

/// MCP server exposing M0 CAD spike tools backed by a shared `SpikeDocRegistry`.
#[derive(Debug, Clone)]
pub struct CadMcpServer {
    registry: SpikeDocRegistry,
}

impl CadMcpServer {
    /// Constructs a `CadMcpServer` bound to `registry`.
    pub fn new(registry: SpikeDocRegistry) -> Self {
        Self { registry }
    }
}

#[tool_router(server_handler)]
impl CadMcpServer {
    /// Creates an axis-aligned box `(dx, dy, dz)` in mm, fillets all edges by `fillet_radius`,
    /// and stores the resulting B-Rep shape under `doc_id`.
    #[tool(
        name = "spike_create_filleted_box",
        description = "Create a box (mm), fillet all edges, and store it in an isolated CAD document."
    )]
    pub async fn spike_create_filleted_box(
        &self,
        Parameters(params): Parameters<CreateFilletedBoxParams>,
    ) -> Result<Json<CreateFilletedBoxOutput>, Json<KernelError>> {
        let doc_id = resolve_doc_id(params.doc_id)?;
        let dx = params.dx;
        let dy = params.dy;
        let dz = params.dz;
        let fillet_radius = params.fillet_radius;

        let (shape, volume_mm3, face_count, edge_count, history_entries) =
            run_blocking_kernel(move || {
                let box_shape = OcctShape::make_box(dx, dy, dz)?;
                let (filleted, history) = box_shape.fillet_all_edges(fillet_radius)?;
                let volume_mm3 = filleted.volume()?;
                let face_count = filleted.face_count();
                let edge_count = filleted.edge_count();
                Ok((
                    filleted,
                    volume_mm3,
                    face_count,
                    edge_count,
                    history.entries,
                ))
            })
            .await?;

        self.registry.upsert(
            doc_id.clone(),
            SpikeDocEntry {
                shape,
                dx,
                dy,
                dz,
                fillet_radius,
            },
        );

        Ok(Json(CreateFilletedBoxOutput {
            doc_id: doc_id.0,
            face_count,
            edge_count,
            volume_mm3,
            history_entries,
        }))
    }

    /// Exports the B-Rep shape stored under `doc_id` to a STEP file at `path`.
    #[tool(
        name = "spike_export_step",
        description = "Export an existing CAD document's B-Rep shape to a STEP file."
    )]
    pub async fn spike_export_step(
        &self,
        Parameters(params): Parameters<ExportStepParams>,
    ) -> Result<Json<ExportStepOutput>, Json<KernelError>> {
        let doc_id = require_non_empty(params.doc_id, "doc_id")?;
        let path = require_non_empty(params.path, "path")?;

        let entry_lock = self.registry.get(&DocId(doc_id.clone())).ok_or_else(|| {
            Json(KernelError::new(
                KernelErrorCode::InvalidInput,
                format!("unknown doc_id: {doc_id}"),
            ))
        })?;

        let guard = entry_lock.lock_owned().await;
        let export_path = PathBuf::from(&path);

        let bytes = run_blocking_kernel(move || {
            if let Some(parent) = export_path.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent).map_err(|e| {
                    KernelError::new(
                        KernelErrorCode::IoError,
                        format!(
                            "failed to create output directory '{}': {e}",
                            parent.display()
                        ),
                    )
                })?;
            }
            guard.shape.export_step(&export_path)?;
            let meta = std::fs::metadata(&export_path).map_err(|e| {
                KernelError::new(
                    KernelErrorCode::IoError,
                    format!(
                        "failed to stat exported STEP file '{}': {e}",
                        export_path.display()
                    ),
                )
            })?;
            Ok(meta.len())
        })
        .await?;

        Ok(Json(ExportStepOutput {
            doc_id,
            path,
            bytes,
        }))
    }

    /// Lists all active `doc_id` values currently held in memory.
    #[tool(
        name = "spike_doc_list",
        description = "List active CAD document identifiers in the server registry."
    )]
    pub async fn spike_doc_list(&self) -> Result<Json<DocListOutput>, Json<KernelError>> {
        Ok(Json(DocListOutput {
            doc_ids: self.registry.list_doc_ids(),
        }))
    }
}

fn resolve_doc_id(raw: Option<String>) -> Result<DocId, Json<KernelError>> {
    match raw {
        Some(id) => Ok(DocId(require_non_empty(id, "doc_id")?)),
        None => Ok(DocId::new_v4()),
    }
}

fn require_non_empty(value: String, field: &str) -> Result<String, Json<KernelError>> {
    if value.trim().is_empty() {
        return Err(Json(KernelError::new(
            KernelErrorCode::InvalidInput,
            format!("{field} must not be empty"),
        )));
    }
    Ok(value)
}

async fn run_blocking_kernel<F, T>(op: F) -> Result<T, Json<KernelError>>
where
    F: FnOnce() -> Result<T, KernelError> + Send + 'static,
    T: Send + 'static,
{
    match tokio::task::spawn_blocking(op).await {
        Ok(Ok(val)) => Ok(val),
        Ok(Err(err)) => {
            tracing::warn!(code = %err.code, message = %err.message, "kernel operation failed");
            Err(Json(err))
        }
        Err(join_err) => {
            tracing::error!(error = %join_err, "blocking kernel task failed");
            Err(Json(KernelError::new(
                KernelErrorCode::OcctFailure,
                format!("kernel worker task failed: {join_err}"),
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use rmcp::ServerHandler;

    use super::*;

    #[test]
    fn server_exposes_three_spike_tools_with_schemas() {
        let server = CadMcpServer::new(SpikeDocRegistry::new());
        let info = server.get_info();
        assert!(info.capabilities.tools.is_some());

        let tools = CadMcpServer::tool_router().list_all();
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
        assert_eq!(
            names,
            vec![
                "spike_create_filleted_box",
                "spike_doc_list",
                "spike_export_step",
            ]
        );
        for tool in tools {
            assert!(
                tool.output_schema.is_some(),
                "tool '{}' missing outputSchema",
                tool.name
            );
        }
    }

    #[tokio::test]
    async fn explicit_and_empty_doc_id_handling() {
        let registry = SpikeDocRegistry::new();
        let server = CadMcpServer::new(registry.clone());

        let err = server
            .spike_create_filleted_box(Parameters(CreateFilletedBoxParams {
                doc_id: Some("   ".to_owned()),
                dx: 10.0,
                dy: 10.0,
                dz: 10.0,
                fillet_radius: 1.0,
            }))
            .await
            .map(|j| j.0)
            .map_err(|j| j.0)
            .unwrap_err();
        assert_eq!(err.code, KernelErrorCode::InvalidInput);
        assert!(registry.list_doc_ids().is_empty());

        let ok = server
            .spike_create_filleted_box(Parameters(CreateFilletedBoxParams {
                doc_id: Some("custom-doc".to_owned()),
                dx: 10.0,
                dy: 10.0,
                dz: 10.0,
                fillet_radius: 1.0,
            }))
            .await
            .map(|j| j.0)
            .map_err(|j| j.0)
            .unwrap();
        assert_eq!(ok.doc_id, "custom-doc");
        assert_eq!(registry.list_doc_ids(), vec!["custom-doc"]);

        let missing_err = server
            .spike_export_step(Parameters(ExportStepParams {
                doc_id: "does-not-exist".to_owned(),
                path: "unused.step".to_owned(),
            }))
            .await
            .map(|j| j.0)
            .map_err(|j| j.0)
            .unwrap_err();
        assert_eq!(missing_err.code, KernelErrorCode::InvalidInput);
    }
}
