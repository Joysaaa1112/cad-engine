use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use cad_doc::{DocQuery, DocRegistry, ExportFormat, MeasureQuery, QueryResult};
use cad_mcp::{render_doc_snapshot, serve_http, serve_stdio_isolated, serve_stdio_proxy};
use cad_render::HeadlessRenderer;
use cad_types::{RenderRequest, ViewPreset};
use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(
    name = "cad-cli",
    about = "Parametric CAD engine daemon, MCP server, and CLI"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the shared CAD Engine HTTP Daemon (/mcp + /health).
    Daemon(DaemonArgs),
    /// Run the cad-mcp server over stdio (proxy or --isolated) or Streamable HTTP.
    Serve(ServeArgs),
    /// Open a .scadproj/.json project and export its primary body.
    Export(ExportArgs),
    /// Open a .scadproj/.json project and render an offscreen PNG view.
    Render(RenderArgs),
    /// Open a .scadproj/.json project and print a JSON summary of tree, params, and mass properties.
    Inspect(InspectArgs),
}

#[derive(Debug, Args)]
struct DaemonArgs {
    /// Listen address for the Engine Daemon HTTP server.
    #[arg(long, default_value = "127.0.0.1:8765")]
    addr: SocketAddr,
}

#[derive(Debug, Args)]
#[command(group(
    ArgGroup::new("transport")
        .required(true)
        .multiple(false)
        .args(["stdio", "http"])
))]
struct ServeArgs {
    /// Run the MCP server over stdin/stdout (JSON-RPC 2.0).
    #[arg(long)]
    stdio: bool,
    /// Run an isolated in-process MCP server over stdio instead of proxying to the daemon.
    #[arg(long, requires = "stdio")]
    isolated: bool,
    /// Run the MCP server over Streamable HTTP (/mcp).
    #[arg(long)]
    http: bool,
    /// Daemon address (for stdio proxy) or listen address (for --http).
    #[arg(long, default_value = "127.0.0.1:8765")]
    addr: SocketAddr,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliExportFormat {
    Step,
    #[value(name = "stl", alias = "stl-binary")]
    Stl,
    #[value(name = "stl-ascii")]
    StlAscii,
    Glb,
}

impl From<CliExportFormat> for ExportFormat {
    fn from(fmt: CliExportFormat) -> Self {
        match fmt {
            CliExportFormat::Step => ExportFormat::Step,
            CliExportFormat::Stl => ExportFormat::StlBinary,
            CliExportFormat::StlAscii => ExportFormat::StlAscii,
            CliExportFormat::Glb => ExportFormat::Glb,
        }
    }
}

#[derive(Debug, Args)]
struct ExportArgs {
    /// Path to .scadproj directory or .json project file.
    project: PathBuf,
    /// Output export format.
    #[arg(long, value_enum)]
    format: CliExportFormat,
    /// Output file path.
    #[arg(long)]
    out: PathBuf,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliViewPreset {
    Iso,
    Front,
    Back,
    Top,
    Bottom,
    Right,
    Left,
}

impl From<CliViewPreset> for ViewPreset {
    fn from(preset: CliViewPreset) -> Self {
        match preset {
            CliViewPreset::Iso => ViewPreset::Iso,
            CliViewPreset::Front => ViewPreset::Front,
            CliViewPreset::Back => ViewPreset::Back,
            CliViewPreset::Top => ViewPreset::Top,
            CliViewPreset::Bottom => ViewPreset::Bottom,
            CliViewPreset::Right => ViewPreset::Right,
            CliViewPreset::Left => ViewPreset::Left,
        }
    }
}

#[derive(Debug, Args)]
struct RenderArgs {
    /// Path to .scadproj directory or .json project file.
    project: PathBuf,
    /// Camera preset orientation.
    #[arg(long, value_enum, default_value = "iso")]
    preset: CliViewPreset,
    /// Draw 2D TNP short-label badges onto the rendered PNG.
    #[arg(long)]
    overlay_labels: bool,
    /// Image width in pixels.
    #[arg(long, default_value_t = 800)]
    width: u32,
    /// Image height in pixels.
    #[arg(long, default_value_t = 600)]
    height: u32,
    /// Output PNG file path.
    #[arg(long)]
    out: PathBuf,
}

#[derive(Debug, Args)]
struct InspectArgs {
    /// Path to .scadproj directory or .json project file.
    project: PathBuf,
}

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();
}

async fn create_renderer() -> anyhow::Result<Arc<HeadlessRenderer>> {
    let renderer = tokio::task::spawn_blocking(HeadlessRenderer::new)
        .await?
        .map_err(|e| anyhow::anyhow!("failed to initialize headless renderer: {e}"))?;
    Ok(Arc::new(renderer))
}

async fn run_http_daemon(addr: SocketAddr) -> anyhow::Result<()> {
    let registry = Arc::new(DocRegistry::new());
    let renderer = create_renderer().await?;
    let (bound_addr, shutdown_tx) = serve_http(addr, registry, renderer).await?;
    tracing::info!("cad-mcp Engine Daemon listening on http://{bound_addr}/mcp");
    tokio::signal::ctrl_c().await?;
    let _ = shutdown_tx.send(());
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_tracing();
    let cli = Cli::parse();

    match cli.command {
        Command::Daemon(args) => {
            run_http_daemon(args.addr).await?;
        }
        Command::Serve(args) => {
            if args.http {
                run_http_daemon(args.addr).await?;
            } else if args.stdio {
                if args.isolated {
                    tracing::info!("starting isolated cad-mcp server on stdio");
                    let registry = Arc::new(DocRegistry::new());
                    let renderer = create_renderer().await?;
                    serve_stdio_isolated(registry, renderer).await?;
                } else {
                    tracing::info!(addr = %args.addr, "starting cad-mcp stdio proxy");
                    let exe = std::env::current_exe()?;
                    serve_stdio_proxy(args.addr, Some(exe)).await?;
                }
            }
        }
        Command::Export(args) => {
            let registry = DocRegistry::new();
            let doc_id = registry.open_doc(&args.project, None).await?;
            let format: ExportFormat = args.format.into();
            let bytes = registry.export_doc(&doc_id, &args.out, format).await?;
            println!(
                "Exported {:?} '{}' ({} bytes)",
                format,
                args.out.display(),
                bytes
            );
        }
        Command::Render(args) => {
            let registry = DocRegistry::new();
            let doc_id = registry.open_doc(&args.project, None).await?;
            let renderer = create_renderer().await?;
            let request = RenderRequest {
                preset: args.preset.into(),
                camera_eye: None,
                camera_target: None,
                width: args.width,
                height: args.height,
                overlay_tnp_labels: args.overlay_labels,
                section_plane: None,
                highlight_face_indices: Vec::new(),
                highlight_edge_indices: Vec::new(),
            };
            let (output, meta) = render_doc_snapshot(
                &registry,
                renderer,
                &doc_id,
                None,
                request,
                Some(args.out.clone()),
            )
            .await?;
            println!(
                "Rendered {}x{} PNG '{}' ({} bytes, {} visible labels, backend: {})",
                output.width,
                output.height,
                args.out.display(),
                output.png_bytes.len(),
                meta.visible_labels.len(),
                meta.backend
            );
        }
        Command::Inspect(args) => {
            let registry = DocRegistry::new();
            let doc_id = registry.open_doc(&args.project, None).await?;
            let tree = registry.query(&doc_id, DocQuery::InspectTree).await?;
            let QueryResult::Tree {
                doc_id: tid,
                doc_name,
                version,
                rollback_cursor,
                params,
                features,
                bodies,
            } = tree
            else {
                anyhow::bail!("unexpected query result for InspectTree");
            };

            let mass_properties = if bodies.is_empty() {
                None
            } else {
                match registry
                    .query(
                        &tid,
                        DocQuery::Measure(MeasureQuery::MassProperties { body: None }),
                    )
                    .await?
                {
                    QueryResult::Mass(mp) => Some(mp),
                    _ => None,
                }
            };

            let summary = serde_json::json!({
                "doc_id": tid,
                "doc_name": doc_name,
                "version": version,
                "rollback_cursor": rollback_cursor,
                "params": params,
                "features": features,
                "bodies": bodies,
                "mass_properties": mass_properties,
            });
            println!("{}", serde_json::to_string_pretty(&summary)?);
        }
    }

    Ok(())
}
