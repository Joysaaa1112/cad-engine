use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Instant;

use cad_kernel_occt::OcctShape;
use cad_mcp::{serve_http, serve_stdio, SpikeDocRegistry};
use clap::{ArgGroup, Args, Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(name = "cad-cli", about = "CAD engine CLI and MCP server")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the cad-mcp server over stdio or Streamable HTTP.
    Serve(ServeArgs),
    /// Build a filleted box in OCCT and export it as a STEP file.
    SpikeBox(SpikeBoxArgs),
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
    /// Run the MCP server over Streamable HTTP (/mcp).
    #[arg(long)]
    http: bool,
    /// Listen address when running with --http.
    #[arg(long, default_value = "127.0.0.1:8765")]
    addr: SocketAddr,
}

#[derive(Debug, Args)]
struct SpikeBoxArgs {
    /// Box X extent in millimeters.
    #[arg(long)]
    dx: f64,
    /// Box Y extent in millimeters.
    #[arg(long)]
    dy: f64,
    /// Box Z extent in millimeters.
    #[arg(long)]
    dz: f64,
    /// Constant fillet radius in millimeters.
    #[arg(long)]
    fillet: f64,
    /// Output STEP file path.
    #[arg(long)]
    out: PathBuf,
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

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_tracing();
    let cli = Cli::parse();

    match cli.command {
        Command::Serve(args) => {
            let registry = SpikeDocRegistry::new();
            if args.stdio {
                tracing::info!("starting cad-mcp server on stdio");
                serve_stdio(registry).await?;
            } else if args.http {
                let (bound_addr, shutdown_tx) = serve_http(args.addr, registry).await?;
                tracing::info!("cad-mcp Streamable HTTP listening on http://{bound_addr}/mcp");
                tokio::signal::ctrl_c().await?;
                let _ = shutdown_tx.send(());
            }
        }
        Command::SpikeBox(args) => {
            run_spike_box(args)?;
        }
    }

    Ok(())
}

fn run_spike_box(args: SpikeBoxArgs) -> anyhow::Result<()> {
    let started = Instant::now();
    if let Some(parent) = args.out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }

    let box_shape = OcctShape::make_box(args.dx, args.dy, args.dz)?;
    let (filleted, _history) = box_shape.fillet_all_edges(args.fillet)?;
    filleted.export_step(&args.out)?;

    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    let volume_mm3 = filleted.volume()?;
    let face_count = filleted.face_count();
    println!(
        "Exported STEP '{}' in {:.2} ms (faces: {}, volume: {:.4} mm^3)",
        args.out.display(),
        elapsed_ms,
        face_count,
        volume_mm3
    );

    Ok(())
}
