#![allow(clippy::result_large_err)]

use std::sync::Arc;

use cad_doc::DocRegistry;
use cad_render::HeadlessRenderer;
use rmcp::service::QuitReason;
use rmcp::ServiceExt;

pub mod http;
pub mod proxy;
pub mod tools;
pub mod ws;
pub mod ws_protocol;

pub use http::serve_http;
pub use proxy::serve_stdio_proxy;
pub use tools::{
    render_doc_snapshot, CadMcpServer, DocCloseOutput, DocCreateOutput, DocCreateParams,
    DocExportOutput, DocExportParams, DocImportStepParams, DocListOutput, DocOpenOutput,
    DocOpenParams, DocSaveOutput, DocSaveParams, FeatureAddParams, FeatureDeleteParams,
    FeatureEditParams, FeatureReorderParams, FeatureSuppressParams, InspectTopologyParams,
    LabelLegendEntry, McpErrorPayload, MeasureParams, OptionalDocParams, ParamSetParams,
    RenderViewMetadata, RenderViewParams, RollbackSetParams, SketchUpsertParams, TxApplyParams,
};
pub use ws::{build_selection_items, build_selection_items_with_bodies};
pub use ws_protocol::{
    decode_mesh_frame, encode_mesh_frame, DecodedMeshFrame, WsClientMessage, WsServerMessage,
    CMESH_MAGIC, CMESH_VERSION,
};

/// Serves an isolated `CadMcpServer` directly over newline-delimited JSON-RPC on `stdin`/`stdout`.
///
/// Callers must direct all logging and diagnostics to `stderr` so `stdout`
/// emits strictly valid JSON-RPC frames.
pub async fn serve_stdio_isolated(
    registry: Arc<DocRegistry>,
    renderer: Arc<HeadlessRenderer>,
) -> anyhow::Result<()> {
    let running = CadMcpServer::new(registry, renderer)
        .serve(rmcp::transport::stdio())
        .await?;
    match running.waiting().await? {
        QuitReason::JoinError(err) => Err(anyhow::anyhow!("stdio MCP service failed: {err}")),
        QuitReason::Closed | QuitReason::Cancelled => Ok(()),
        _ => Ok(()),
    }
}
