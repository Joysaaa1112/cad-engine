use std::net::SocketAddr;
use std::sync::Arc;

use axum::{routing::get, Json, Router};
use cad_doc::DocRegistry;
use cad_render::HeadlessRenderer;
use rmcp::transport::streamable_http_server::{
    session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::tools::CadMcpServer;
use crate::ws::ws_upgrade_handler;

async fn health_handler() -> Json<Value> {
    Json(json!({ "status": "ok" }))
}

/// Serves `CadMcpServer` over MCP Streamable HTTP at `/mcp`, `GET /ws` WebSocket sync, and `GET /health` on `addr`.
///
/// Returns the bound local socket address and a oneshot sender that triggers
/// graceful HTTP and session shutdown when signaled or dropped.
pub async fn serve_http(
    addr: SocketAddr,
    registry: Arc<DocRegistry>,
    renderer: Arc<HeadlessRenderer>,
) -> anyhow::Result<(SocketAddr, oneshot::Sender<()>)> {
    let ct = CancellationToken::new();
    let config = StreamableHttpServerConfig::default().with_cancellation_token(ct.clone());
    let mcp_registry = Arc::clone(&registry);
    let service = StreamableHttpService::new(
        move || {
            Ok(CadMcpServer::new(
                Arc::clone(&mcp_registry),
                Arc::clone(&renderer),
            ))
        },
        Arc::new(LocalSessionManager::default()),
        config,
    );

    let router = Router::new()
        .route("/health", get(health_handler))
        .route("/ws", get(ws_upgrade_handler))
        .route_service("/mcp", service)
        .with_state(registry);
    let listener = TcpListener::bind(addr).await?;
    let local_addr = listener.local_addr()?;
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

    tokio::spawn(async move {
        let server_ct = ct.clone();
        let server = axum::serve(listener, router).with_graceful_shutdown(async move {
            let _ = shutdown_rx.await;
            server_ct.cancel();
        });
        if let Err(err) = server.await {
            tracing::error!(error = %err, "Streamable HTTP MCP server exited with error");
        }
        ct.cancel();
    });

    Ok((local_addr, shutdown_tx))
}
