/// `sbadmin` — Starbitrage Admin CLI
///
/// Communicates with a running `sbd` daemon over its Unix socket using
/// the JSON-RPC 2.0 protocol to query and administer the node.
///
/// Commands:
///   sbadmin network status   — show node identity, peer count, uptime
///   sbadmin network peers    — list connected peers with addresses

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

use starbitrage::daemon::config::{default_config_path, default_socket_path, Config};

// =============================================================================
// CLI definition
// =============================================================================

#[derive(Parser, Debug)]
#[command(name = "sbadmin")]
#[command(about = "Starbitrage Admin CLI — control a running sbd daemon")]
#[command(version)]
struct Args {
    /// Path to the Unix socket (defaults to config value or ~/.starbitrage/sbd.sock)
    #[arg(short, long, value_name = "PATH")]
    socket: Option<PathBuf>,

    /// Path to config file [default: ~/.starbitrage/config.toml]
    #[arg(short, long, value_name = "FILE")]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Network-related queries
    Network {
        #[command(subcommand)]
        sub: NetworkCommand,
    },
}

#[derive(Subcommand, Debug)]
enum NetworkCommand {
    /// Show this node's identity, peer count, and uptime
    Status,
    /// List all connected peers with their addresses and connection duration
    Peers,
}

// =============================================================================
// Entry point
// =============================================================================

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();

    // Determine socket path: CLI flag → config file → default
    let socket_path = match args.socket {
        Some(p) => p,
        None => {
            let config_path = args.config.unwrap_or_else(default_config_path);
            if config_path.exists() {
                let cfg = Config::load(&config_path)
                    .with_context(|| format!("failed to read config: {}", config_path.display()))?;
                cfg.socket_path()
            } else {
                default_socket_path()
            }
        }
    };

    match args.command {
        Command::Network { sub } => match sub {
            NetworkCommand::Status => cmd_network_status(&socket_path).await,
            NetworkCommand::Peers => cmd_network_peers(&socket_path).await,
        },
    }
}

// =============================================================================
// Commands
// =============================================================================

async fn cmd_network_status(socket_path: &PathBuf) -> Result<()> {
    let response = rpc_call(socket_path, "node.status", serde_json::Value::Null).await?;
    println!("{}", serde_json::to_string_pretty(&response)?);
    Ok(())
}

async fn cmd_network_peers(socket_path: &PathBuf) -> Result<()> {
    let response = rpc_call(socket_path, "node.peers", serde_json::Value::Null).await?;
    println!("{}", serde_json::to_string_pretty(&response)?);
    Ok(())
}

// =============================================================================
// JSON-RPC 2.0 client
// =============================================================================

/// Send a JSON-RPC 2.0 request to the daemon's Unix socket and return the result.
async fn rpc_call(
    socket_path: &PathBuf,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value> {
    let mut stream = UnixStream::connect(socket_path).await.with_context(|| {
        format!(
            "cannot connect to sbd socket at {} — is sbd running?",
            socket_path.display()
        )
    })?;

    // Compose JSON-RPC 2.0 request
    let request = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": params,
    });
    let mut payload = serde_json::to_vec(&request).context("failed to serialize request")?;
    payload.push(b'\n'); // newline-delimited

    stream
        .write_all(&payload)
        .await
        .context("failed to send RPC request")?;

    // Read response (up to 1 MiB)
    let mut buf = Vec::with_capacity(4096);
    loop {
        let mut chunk = [0u8; 4096];
        let n = stream
            .read(&mut chunk)
            .await
            .context("failed to read RPC response")?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        // Stop at newline (newline-delimited JSON)
        if buf.contains(&b'\n') {
            break;
        }
        if buf.len() > 1024 * 1024 {
            anyhow::bail!("RPC response exceeded 1 MiB limit");
        }
    }

    let response: serde_json::Value =
        serde_json::from_slice(buf.trim_ascii_end()).context("failed to parse RPC response")?;

    // Surface JSON-RPC errors
    if let Some(err) = response.get("error") {
        anyhow::bail!("daemon error: {}", err);
    }

    Ok(response
        .get("result")
        .cloned()
        .unwrap_or(serde_json::Value::Null))
}
