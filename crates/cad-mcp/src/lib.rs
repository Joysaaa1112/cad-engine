pub mod http;
pub mod registry;
pub mod tools;

pub use http::serve_http;
pub use registry::{SpikeDocEntry, SpikeDocRegistry};
pub use tools::{
    CadMcpServer, CreateFilletedBoxOutput, CreateFilletedBoxParams, DocListOutput,
    ExportStepOutput, ExportStepParams,
};

use rmcp::service::QuitReason;
use rmcp::ServiceExt;

/// Serves `CadMcpServer` over newline-delimited JSON-RPC on `stdin`/`stdout`.
///
/// Callers must direct all logging and diagnostics to `stderr` so `stdout`
/// emits strictly valid JSON-RPC frames.
pub async fn serve_stdio(registry: SpikeDocRegistry) -> anyhow::Result<()> {
    let running = CadMcpServer::new(registry)
        .serve(rmcp::transport::stdio())
        .await?;
    match running.waiting().await? {
        QuitReason::JoinError(err) => Err(anyhow::anyhow!("stdio MCP service failed: {err}")),
        QuitReason::Closed | QuitReason::Cancelled => Ok(()),
        _ => Ok(()),
    }
}
