//! `uc-mcp` entry point.
//!
//! Parses the transport flags, initialises logging, and hands control to the
//! selected transport. Nothing else lives here: the server, its tools, and its
//! state are all in the library so they can be tested without a process.

use std::sync::Arc;

use anyhow::{bail, Context, Result};
use clap::{Parser, ValueEnum};
use tracing_subscriber::EnvFilter;

use uc_mcp::config::ServerConfig;
use uc_mcp::state::ServerState;
use uc_mcp::transport::{serve_http, serve_stdio};

/// Transport the server speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Transport {
    /// JSON-RPC over standard input and output, for child-process servers.
    Stdio,
    /// Streamable HTTP, for containerised servers.
    Http,
}

#[derive(Debug, Parser)]
#[command(
    name = "uc-mcp",
    version,
    about = "UC-2 stealth browser engine as a Model Context Protocol server",
    long_about = None
)]
struct Cli {
    /// Transport to serve.
    #[arg(long, value_enum, default_value_t = Transport::Stdio)]
    transport: Transport,

    /// Port for the HTTP transport.
    #[arg(long, default_value_t = 8790)]
    port: u16,

    /// Interface for the HTTP transport.
    #[arg(long, default_value = "127.0.0.1")]
    bind: String,

    /// UC-2 settings document.
    #[arg(long)]
    settings: Option<String>,

    /// Print the registered tool names and exit.
    #[arg(long)]
    list_tools: bool,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    init_tracing();

    if cli.list_tools {
        for name in uc_mcp::TOOL_NAMES {
            println!("{name}");
        }
        return Ok(());
    }

    let mut config = ServerConfig::from_env();
    if let Some(settings) = cli.settings.clone() {
        config.settings_path = Some(settings.into());
    }

    if let Some(path) = &config.settings_path {
        match uc_mcp::config::apply_settings_file(path) {
            Ok(applied) => tracing::info!(
                "[uc-mcp] settings document {} applied: {}",
                path.display(),
                if applied.is_empty() {
                    "no runtime fields".to_string()
                } else {
                    applied.join(", ")
                }
            ),
            Err(error) => bail!("{error}"),
        }
    }

    if let Some(home) = uc_mcp::config::ensure_writable_home(&config.profile_root) {
        tracing::warn!(
            "[uc-mcp] HOME was not writable; Chrome will use {}",
            home.display()
        );
    }

    if let Some(no_proxy) = uc_mcp::config::ensure_loopback_no_proxy() {
        tracing::info!("[uc-mcp] NO_PROXY extended to {no_proxy} for loopback DevTools traffic");
    }

    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("could not start the async runtime")?
        .block_on(serve(cli, config))
}

/// Build the shared state and serve the selected transport.
async fn serve(cli: Cli, config: ServerConfig) -> Result<()> {
    let state = ServerState::new(config)
        .await
        .context("could not initialise the MCP server state")?;
    tracing::info!(
        "[uc-mcp] {} tools registered, telemetry at {}",
        uc_mcp::TOOL_NAMES.len(),
        state.telemetry.path().display()
    );

    match cli.transport {
        Transport::Stdio => serve_stdio(Arc::clone(&state)).await,
        Transport::Http => serve_http(Arc::clone(&state), &cli.bind, cli.port).await,
    }
}

/// Install the tracing subscriber, honouring `RUST_LOG`.
fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false)
        .try_init();
}
