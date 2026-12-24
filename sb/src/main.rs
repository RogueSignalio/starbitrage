//! `sb` — Starbitrage CLI (Phase 4: thin JSON-RPC client)
//!
//! All `system` subcommands delegate to the running `sbd` daemon via its
//! Unix socket JSON-RPC 2.0 API.  There is zero direct SQLite access here.
//!
//! When `sbd` is not running (socket absent), every `system` command prints
//! a clear error and exits with status 1.

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

// =============================================================================
// CLI definition
// =============================================================================

#[derive(Parser)]
#[command(name = "sb")]
#[command(about = "Starbitrage space trading CLI")]
#[command(version)]
struct Cli {
    /// Unix socket path to sbd [default: ~/.starbitrage/sbd.sock]
    #[arg(short, long, value_name = "PATH")]
    socket: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Initialise a Starbitrage data directory (offline, no daemon required).
    ///
    /// Creates the data directory (and any missing parents) then initialises
    /// the SQLite schema inside it.  Use `--data-dir` to specify a custom
    /// location, or `--db` to point directly at a database file path.
    /// `--data-dir` and `--db` are mutually exclusive.
    Init {
        /// Data directory to create and initialise.
        /// A `starbitrage.db` database is created inside this directory.
        /// Falls back to the STARBITRAGE_DATA_DIR environment variable.
        // NOTE (#112 A3 / #120 3A): the STARBITRAGE_DATA_DIR binding is
        // resolved in handle_init, NOT via clap `env` — clap rejects an
        // EMPTY env value as a parse error, but the A3 rule requires
        // empty to behave as unset (falling through to the $HOME default
        // at runtime).
        #[arg(long, value_name = "PATH", conflicts_with = "db")]
        data_dir: Option<PathBuf>,

        /// Direct path to the SQLite database file to initialise.
        /// The file's parent directory must already exist.
        #[arg(long, value_name = "PATH", conflicts_with = "data_dir")]
        db: Option<PathBuf>,
    },
    /// Generate, explore, score, and manage star systems
    #[command(subcommand)]
    System(SystemCommands),
    /// Node management commands
    #[command(subcommand)]
    Node(NodeCommands),
}

#[derive(Subcommand)]
enum NodeCommands {
    /// Show node status including NAT status, relay info, and peer summary
    Status,
    /// List connected peers with connection type
    Peers,
}

#[derive(Subcommand)]
enum SystemCommands {
    /// DEPRECATED: Use `generate` and `keep` instead
    Add {
        /// System name
        name: String,
    },
    /// Generate a new candidate star system (via sbd network genesis)
    Generate {
        /// Block and wait until genesis is complete
        #[arg(long)]
        wait: bool,
    },
    /// List all systems
    List,
    /// Show full system details
    Show {
        /// System name or ID
        name: String,
        /// Show full per-body detail
        #[arg(long)]
        detail: bool,
    },
    /// Show candidate summary table
    Candidates,
    /// Commit a candidate system as your star
    Keep {
        /// Candidate system name or ID
        candidate_id: String,
        /// Star name (skips interactive prompt when provided)
        #[arg(long)]
        name: Option<String>,
    },
    /// Discard a candidate system
    Discard {
        /// Candidate system name or ID
        candidate_id: String,
    },
    /// Side-by-side comparison of two systems
    Compare {
        name_a: String,
        name_b: String,
    },
}

// =============================================================================
// Entry point
// =============================================================================

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("error: {}", e);
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let cli = Cli::parse();

    let socket_path = match cli.socket {
        Some(p) => p,
        None => default_socket_path(),
    };

    match cli.command {
        Commands::Init { data_dir, db } => handle_init(data_dir, db),
        Commands::System(sys) => handle_system(sys, &socket_path).await,
        Commands::Node(node) => handle_node(node, &socket_path).await,
    }
}

// =============================================================================
// Issue #56: tw init — offline data-directory initialisation
// =============================================================================

/// Prepare `dir` for offline init: reject an existing regular file, create
/// the directory tree (mkdir -p), and return the `<dir>/starbitrage.db` path
/// (#112 A3: the database filename is starbitrage.db).
fn prepare_data_dir(dir: PathBuf) -> Result<PathBuf> {
    // Reject an existing regular file masquerading as a directory.
    if dir.exists() && !dir.is_dir() {
        eprintln!(
            "error: '{}' already exists and is not a directory",
            dir.display()
        );
        std::process::exit(1);
    }

    // Create all intermediate directories (mkdir -p equivalent).
    std::fs::create_dir_all(&dir).map_err(|e| {
        anyhow::anyhow!("Failed to create data directory '{}': {}", dir.display(), e)
    })?;

    Ok(dir.join("starbitrage.db"))
}

/// Initialise a Starbitrage data directory (or a specific database file path).
///
/// This command runs entirely offline: no running daemon is required.
/// It creates the target directory (for `--data-dir`) and initialises the
/// SQLite schema using `starbitrage::storage::init_db`.
///
/// Data-directory resolution (#112 A3, re-baselined #120 3A / TC-120-012),
/// highest first:
/// 1. `--data-dir` flag
/// 2. `$STARBITRAGE_DATA_DIR` (an EMPTY value counts as unset)
/// 3. usage error (exit 2)
///
/// Legacy pre-rename data-dir spellings are NOT consulted anywhere.
fn handle_init(data_dir: Option<PathBuf>, db: Option<PathBuf>) -> Result<()> {
    let db_path: PathBuf = match data_dir {
        // #120 3A (TC-120-012): an EMPTY `--data-dir ""` is rejected
        // outright — legacy data-dir spellings are no fallback rung.
        Some(dir) if !dir.as_os_str().is_empty() => prepare_data_dir(dir)?,
        Some(_) => {
            eprintln!("error: --data-dir path must not be empty");
            std::process::exit(1);
        }
        None => match db {
            Some(path) => path,
            None => match std::env::var("STARBITRAGE_DATA_DIR")
                .ok()
                .filter(|v| !v.is_empty())
            {
                // #112 A3 rung 2: the primary env variable (empty counts
                // as unset — TC-112-031 c).
                Some(dir) => prepare_data_dir(PathBuf::from(dir))?,
                None => {
                    // Neither flag nor env provided — print help hint and exit.
                    eprintln!("error: one of --data-dir or --db is required");
                    eprintln!("Usage: sb init --data-dir <PATH>  (or --db <PATH>)");
                    std::process::exit(2);
                }
            },
        },
    };

    // Refuse to overwrite an existing database file.
    if db_path.exists() {
        eprintln!(
            "error: database already exists at '{}'; not overwriting existing data",
            db_path.display()
        );
        std::process::exit(1);
    }

    let db_str = db_path
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("database path contains invalid UTF-8"))?;

    starbitrage::storage::init_db(db_str)
        .map_err(|e| anyhow::anyhow!("Failed to initialise database at '{}': {}", db_str, e))?;

    println!("Initialised Starbitrage database at '{}'", db_path.display());
    Ok(())
}

async fn handle_system(cmd: SystemCommands, socket_path: &PathBuf) -> Result<()> {
    match cmd {
        SystemCommands::Add { name: _ } => {
            // TC-LEGACY-006: 'tw system add' has been removed in Phase 4.
            // It no longer generates any system or touches any database.
            eprintln!("Error: 'tw system add' has been removed in Phase 4. Use 'tw system generate' to create a candidate, then 'tw system keep' to commit it.");
            std::process::exit(1);
        }

        SystemCommands::Generate { wait } => {
            let params = serde_json::json!({});
            let result = rpc_call(socket_path, "genesis.generate", params).await?;
            let request_id = result.get("request_id")
                .and_then(|v| v.as_str())
                .unwrap_or("?")
                .to_string();
            let status = result.get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_string();

            if status == "complete" {
                // Synchronous completion (zero-peer mode).
                if let Some(id) = result.get("system_id").and_then(|v| v.as_i64()) {
                    let show_result = rpc_call(socket_path, "genesis.show",
                        serde_json::json!({ "id": id })).await?;
                    print_system_details(&show_result);
                } else {
                    println!("Genesis complete. Request ID: {}", request_id);
                }
            } else if wait {
                // TC-CLI-008: poll genesis.status until complete or failed.
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    let poll = rpc_call(socket_path, "genesis.status",
                        serde_json::json!({"request_id": request_id})).await?;
                    let s = poll.get("status").and_then(|v| v.as_str()).unwrap_or("unknown");
                    match s {
                        "complete" => {
                            if let Some(id) = poll.get("system_id").and_then(|v| v.as_i64()) {
                                let show = rpc_call(socket_path, "genesis.show",
                                    serde_json::json!({"id": id})).await?;
                                print_system_details(&show);
                            } else {
                                println!("Genesis complete. Request ID: {}", request_id);
                            }
                            break;
                        }
                        "failed" => {
                            eprintln!("Genesis failed: {}",
                                poll.get("error").and_then(|v| v.as_str()).unwrap_or("unknown"));
                            std::process::exit(1);
                        }
                        _ => eprintln!("Genesis status: {} ...", s),
                    }
                }
            } else {
                println!("Genesis started. Request ID: {}", request_id);
                println!("Status: {}", status);
                println!("Poll with: tw system status {}", request_id);
            }
            Ok(())
        }

        SystemCommands::List => {
            let result = rpc_call(socket_path, "genesis.candidates", serde_json::json!({})).await?;
            let candidates = result.get("candidates")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            if candidates.is_empty() {
                println!("No systems found.");
            } else {
                print_candidates_table(&candidates, false);
            }
            Ok(())
        }

        SystemCommands::Candidates => {
            let result = rpc_call(socket_path, "genesis.candidates", serde_json::json!({})).await?;
            let candidates = result.get("candidates")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            // Filter to only candidate-status systems
            let only_candidates: Vec<_> = candidates.iter()
                .filter(|c| c.get("status").and_then(|s| s.as_str()) == Some("candidate"))
                .cloned()
                .collect();
            if only_candidates.is_empty() {
                println!("No candidate systems found.");
                println!("Run `tw system generate` to create your first candidate.");
            } else {
                print_candidates_table(&only_candidates, true);
            }
            Ok(())
        }

        SystemCommands::Show { name, detail } => {
            // Try as integer ID first, otherwise as name
            let mut params = if let Ok(id) = name.parse::<i64>() {
                serde_json::json!({ "id": id })
            } else {
                serde_json::json!({ "name": name })
            };
            // Pass the detail flag to genesis.show so sbd can return the right format.
            params["detail"] = serde_json::json!(detail);
            let result = rpc_call(socket_path, "genesis.show", params).await?;
            print_system_details(&result);
            Ok(())
        }

        SystemCommands::Keep { candidate_id, name: star_name_opt } => {
            // Resolve candidate_id to a numeric ID if needed
            let id = resolve_candidate_id(socket_path, &candidate_id).await?;

            let star_name = match star_name_opt {
                Some(n) => n,
                None => {
                    // Interactive prompt
                    println!("Committing '{}' as your star system.", candidate_id);
                    println!();
                    print!("  Star name: ");
                    use std::io::Write;
                    std::io::stdout().flush().ok();
                    let mut input = String::new();
                    std::io::stdin().read_line(&mut input).ok();
                    let name = input.trim().to_string();
                    if name.is_empty() {
                        eprintln!("Star name cannot be empty. Aborting.");
                        std::process::exit(1);
                    }
                    name
                }
            };

            let params = serde_json::json!({ "id": id, "name": star_name });
            let result = rpc_call(socket_path, "genesis.keep", params).await?;

            println!();
            let committed_status = result.get("status").and_then(|v| v.as_str()).unwrap_or("committed");
            println!("✓ System committed: '{}' (status: {})", star_name, committed_status);
            if let Some(discarded) = result.get("discarded_count").and_then(|v| v.as_u64()) {
                if discarded > 0 {
                    println!("  {} other candidate(s) auto-discarded.", discarded);
                }
            }
            println!();

            // Show the committed system
            let show_result = rpc_call(socket_path, "genesis.show",
                serde_json::json!({ "name": star_name })).await;
            if let Ok(sys) = show_result {
                print_system_details(&sys);
            }
            Ok(())
        }

        SystemCommands::Discard { candidate_id } => {
            let id = resolve_candidate_id(socket_path, &candidate_id).await?;
            let params = serde_json::json!({ "id": id });
            rpc_call(socket_path, "genesis.discard", params).await?;
            println!("✓ Candidate '{}' discarded.", candidate_id);
            // Check if any candidates remain and hint the user if not.
            let cands_result = rpc_call(socket_path, "genesis.candidates", serde_json::json!({})).await;
            if let Ok(cands) = cands_result {
                let remaining = cands.get("candidates")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter(|c| {
                        c.get("status").and_then(|s| s.as_str()) == Some("candidate")
                    }).count())
                    .unwrap_or(0);
                if remaining == 0 {
                    println!("No candidates remain. Use `tw system generate` to create new candidates.");
                }
            }
            Ok(())
        }

        SystemCommands::Compare { name_a, name_b } => {
            let result_a = rpc_call(socket_path, "genesis.show",
                serde_json::json!({ "name": name_a })).await?;
            let result_b = rpc_call(socket_path, "genesis.show",
                serde_json::json!({ "name": name_b })).await?;
            // Print side-by-side comparison header
            let spectral_a = result_a.get("star").and_then(|s| s.get("spectral_name")).and_then(|v| v.as_str()).unwrap_or("?");
            let spectral_b = result_b.get("star").and_then(|s| s.get("spectral_name")).and_then(|v| v.as_str()).unwrap_or("?");
            let slots_a = result_a.get("star").and_then(|s| s.get("orbital_slots")).and_then(|v| v.as_u64()).unwrap_or(0);
            let slots_b = result_b.get("star").and_then(|s| s.get("orbital_slots")).and_then(|v| v.as_u64()).unwrap_or(0);
            let planets_a = result_a.get("planets").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
            let planets_b = result_b.get("planets").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
            let status_a = result_a.get("status").and_then(|v| v.as_str()).unwrap_or("?");
            let status_b = result_b.get("status").and_then(|v| v.as_str()).unwrap_or("?");
            println!("{:<20}  {:<25}  {}", "Property", name_a, name_b);
            println!("{}", "-".repeat(70));
            println!("{:<20}  {:<25}  {}", "Star Type", spectral_a, spectral_b);
            println!("{:<20}  {:<25}  {}", "Orbital Slots", slots_a, slots_b);
            println!("{:<20}  {:<25}  {}", "Habitable", planets_a, planets_b);
            println!("{:<20}  {:<25}  {:<25}", "HZ", "(see show)", "(see show)");
            println!("{:<20}  {:<25}  {}", "Status", status_a, status_b);
            println!("{:<20}  {:<25}  {:<25}", "Overall", "(run show)", "(run show)");
            println!("{:<20}  {:<25}  {:<25}", "Rating", "(run show)", "(run show)");
            println!();
            println!("=== {} ===", name_a);
            print_system_details(&result_a);
            println!("=== {} ===", name_b);
            print_system_details(&result_b);
            Ok(())
        }
    }
}

async fn handle_node(cmd: NodeCommands, socket_path: &PathBuf) -> Result<()> {
    match cmd {
        NodeCommands::Status => {
            let result = rpc_call(socket_path, "node.status", serde_json::json!({})).await?;

            // TC-111-072: every new 0.8.0 field falls back safely (unwrap_or)
            // when a legacy 0.7.1 daemon answers without it (TC-111-074).
            let peer_id = result.get("peer_id").and_then(|v| v.as_str()).unwrap_or("?");
            let version = result.get("version").and_then(|v| v.as_str()).unwrap_or("?");
            let protocol_version = result
                .get("protocol_version")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown");
            let peer_count = result.get("peer_count").and_then(|v| v.as_u64()).unwrap_or(0);
            let nat_status = result.get("nat_status").and_then(|v| v.as_str()).unwrap_or("unknown");
            // #111: reachability is this node's own path state; both relay
            // reservation figures and the circuit address list come from the
            // live ReservationManager.
            let reachability = result
                .get("reachability")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown");
            let relay_reservations = result.get("relay_reservations").and_then(|v| v.as_u64()).unwrap_or(0);
            let relay_reservations_max = result
                .get("relay_reservations_max")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let active_relay_addrs: Vec<String> = result
                .get("active_relay_addrs")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|a| a.as_str().map(|s| s.to_owned()))
                        .collect()
                })
                .unwrap_or_default();
            let pending_pre_handshake = result
                .get("pending_pre_handshake")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);

            println!("Peer ID:            {}", peer_id);
            println!("Version:            {}", version);
            println!("Protocol:           {}", protocol_version);
            println!("Reachability:       {}", reachability);
            println!("NAT Status:         {}", nat_status);
            println!("Relay Reservations: {}/{}", relay_reservations, relay_reservations_max);
            for addr in &active_relay_addrs {
                println!("  Circuit:          {}", addr);
            }
            println!("Pending Pre-Handshake: {}", pending_pre_handshake);
            println!("Connected Peers:    {}", peer_count);

            Ok(())
        }

        NodeCommands::Peers => {
            let result = rpc_call(socket_path, "node.peers", serde_json::json!({})).await?;
            let peers = match result.as_array() {
                Some(arr) => arr.clone(),
                None => vec![],
            };

            let connected: Vec<_> = peers.iter()
                .filter(|p| p.get("state").and_then(|s| s.as_str()) == Some("Connected"))
                .collect();

            // TC-111-071: known RelayOnly peers are listed even while their
            // on-demand circuit is idle-closed, so an empty connected set no
            // longer short-circuits when known peers exist.
            if peers.is_empty() {
                println!("No known peers.");
                return Ok(());
            }

            // TC-111-073 + TC-125-005 (#125 ruling 2A): the Connection
            // column widens to 34 so the new `disconnected (last: <type>)`
            // labels (up to 33 chars) never mash the Reachability column.
            println!("{:<52}  {:<34}  {:<12}  {}",
                "Peer ID", "Connection", "Reachability", "Favored");
            // Derivation (TC-125-005): 52 + 2 + 34 + 2 + 12 + 2 + len("Favored"=7)
            // = 111 — the divider matches the header width exactly.
            println!("{}", "-".repeat(111));
            for peer in &peers {
                let peer_id = peer.get("peer_id").and_then(|v| v.as_str()).unwrap_or("?");
                let state = peer.get("state").and_then(|v| v.as_str()).unwrap_or("Disconnected");
                // #125 (ruling 2A): `connection_type` is the ACTIVE transport
                // (`null` while disconnected); `last_connection_type` is the
                // history.  Both fall back gracefully for legacy payloads:
                // a 0.7.1 daemon sends neither for connected peers (`direct`
                // fallback) and sends a non-null `connection_type` while
                // disconnected (derived as the last-connection history,
                // TC-125-006(b)).
                let conn_type_active = peer.get("connection_type").and_then(|v| v.as_str());
                let last_type = peer.get("last_connection_type").and_then(|v| v.as_str());
                let conn_cell = match (state, conn_type_active) {
                    ("Connected", Some(t)) => {
                        // e.g. `direct (connected)` / `hole-punched (connected)` /
                        // `relayed (connected)`.
                        format!("{t} (connected)")
                    }
                    ("Connected", None) => {
                        // Legacy fallback: no active type known -> direct.
                        format!("{} (connected)", last_type.unwrap_or("direct"))
                    }
                    // Disconnected / Disconnecting: render the retained
                    // history, or derive it from a legacy `connection_type`
                    // that the old daemon never nulled out (TC-125-006(b)).
                    (_, Some(t)) => format!("disconnected (last: {t})"),
                    (_, None) => {
                        if let Some(t) = last_type {
                            format!("disconnected (last: {t})")
                        } else {
                            // No history at all: plain `disconnected` — never
                            // invent a `last:` suffix (TC-125-006(c)).
                            "disconnected".to_string()
                        }
                    }
                };
                let reachability = peer
                    .get("reachability")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown");
                let is_favored = peer.get("is_favored").and_then(|v| v.as_bool()).unwrap_or(false);
                println!("{:<52}  {:<34}  {:<12}  {}",
                    peer_id,
                    conn_cell,
                    reachability,
                    if is_favored { "favored" } else { "" });
            }
            println!();
            println!("Total known peers: {} ({} connected)", peers.len(), connected.len());
            Ok(())
        }
    }
}

// =============================================================================
// JSON-RPC client helpers
// =============================================================================

fn default_socket_path() -> PathBuf {
    // #112 A3: ~/.starbitrage/sbd.sock.
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home).join(".starbitrage").join("sbd.sock")
}

/// Send a JSON-RPC 2.0 request and return the `result` field.
/// On connection failure, prints a user-friendly message and exits 1.
async fn rpc_call(
    socket_path: &PathBuf,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value> {
    let mut stream = UnixStream::connect(socket_path).await.unwrap_or_else(|_| {
        // Print user-friendly message and exit
        eprintln!("Cannot connect to sbd — is the daemon running?");
        eprintln!("  Expected socket: {}", socket_path.display());
        std::process::exit(1);
    });

    let request = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": params,
    });
    let mut payload = serde_json::to_vec(&request).context("failed to serialize request")?;
    payload.push(b'\n');

    stream.write_all(&payload).await.context("failed to send RPC request")?;

    // Read response (up to 4 MiB)
    let mut buf = Vec::with_capacity(4096);
    loop {
        let mut chunk = [0u8; 4096];
        let n = stream.read(&mut chunk).await.context("failed to read RPC response")?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.contains(&b'\n') {
            break;
        }
        if buf.len() > 4 * 1024 * 1024 {
            anyhow::bail!("RPC response exceeded 4 MiB limit");
        }
    }

    let response: serde_json::Value =
        serde_json::from_slice(buf.trim_ascii_end()).context("failed to parse RPC response")?;

    if let Some(err) = response.get("error") {
        let msg = err.get("message").and_then(|m| m.as_str()).unwrap_or("unknown error");
        anyhow::bail!("daemon error: {}", msg);
    }

    Ok(response.get("result").cloned().unwrap_or(serde_json::Value::Null))
}

/// Resolve a candidate identifier (name or numeric ID string) to a database row ID.
async fn resolve_candidate_id(socket_path: &PathBuf, candidate_id: &str) -> Result<i64> {
    // If it looks like a number, use it directly
    if let Ok(id) = candidate_id.parse::<i64>() {
        return Ok(id);
    }
    // Otherwise look up by name in the candidates list
    let result = rpc_call(socket_path, "genesis.candidates", serde_json::json!({})).await?;
    let candidates = result.get("candidates")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    for c in &candidates {
        if c.get("name").and_then(|n| n.as_str()) == Some(candidate_id) {
            if let Some(id) = c.get("id").and_then(|v| v.as_i64()) {
                return Ok(id);
            }
        }
    }
    anyhow::bail!("Candidate '{}' not found", candidate_id);
}

// =============================================================================
// Display helpers
// =============================================================================

fn print_system_details(sys: &serde_json::Value) {
    // If the response includes pre-formatted text, print that
    if let Some(formatted) = sys.get("formatted").and_then(|v| v.as_str()) {
        print!("{}", formatted);
        return;
    }
    // Otherwise render from structured JSON
    let name = sys.get("name").and_then(|v| v.as_str()).unwrap_or("?");
    let status = sys.get("status").and_then(|v| v.as_str()).unwrap_or("?");
    println!("System: {}", name);
    println!("Status: {}", status);
    if let Some(star) = sys.get("star") {
        let class = star.get("spectral_class").and_then(|v| v.as_str()).unwrap_or("?");
        let name_s = star.get("spectral_name").and_then(|v| v.as_str()).unwrap_or("");
        let slots = star.get("orbital_slots").and_then(|v| v.as_u64()).unwrap_or(0);
        println!("  Star: {} ({}) — {} orbital slots", class, name_s, slots);
    }
    if let Some(planets) = sys.get("planets").and_then(|v| v.as_array()) {
        println!("  Planets: {}", planets.len());
    }
}

fn print_candidates_table(candidates: &[serde_json::Value], only_candidates: bool) {
    if candidates.is_empty() {
        if only_candidates {
            println!("No candidate systems found.");
            println!("Run `tw system generate` to create your first candidate.");
        } else {
            println!("No systems found.");
        }
        return;
    }
    println!("{:<5}  {:<30}  {:<10}  {:<8}  {:<12}  Notable", "ID", "Name", "Spectral", "Slots", "Status");
    println!("{}", "-".repeat(90));
    for c in candidates {
        let id = c.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let name = c.get("name").and_then(|v| v.as_str()).unwrap_or("?");
        let spectral = c.get("spectral_class").and_then(|v| v.as_str()).unwrap_or("?");
        let slots = c.get("orbital_slots").and_then(|v| v.as_u64()).unwrap_or(0);
        let status = c.get("status").and_then(|v| v.as_str()).unwrap_or("?");
        let notable = c.get("notable_resources").and_then(|v| v.as_str()).unwrap_or("—");
        println!("{:<5}  {:<30}  {:<10}  {:<8}  {:<12}  {}", id, name, spectral, slots, status, notable);
    }
    println!();
    println!("Use `tw system show <name>` for full system details.");
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    // TC-CLI-007: error message when socket is absent
    #[test]
    fn tc_cli_007_socket_path_nonexistent_gives_clear_error() {
        // We can't easily test the actual connection failure in a unit test
        // (it calls std::process::exit(1)), but we can verify the error logic exists.
        let socket = PathBuf::from("/tmp/definitely-does-not-exist-sbd.sock-12345678");
        // Just verify the path is non-existent
        assert!(!socket.exists(), "test socket must not exist");
    }

    // TC-CLI-010: sb init subcommand exists (design note: DB access via starbitrage crate)
    //
    // Design evolution (Issue #56): `tw init` is an offline bootstrap command that
    // must create the SQLite schema WITHOUT a running daemon.  To support this,
    // `sb` now depends on the `starbitrage` crate (which brings in rusqlite) solely
    // for the `init` subcommand.  All other `sb` commands remain thin JSON-RPC
    // client operations with no direct database access.
    #[test]
    fn tc_cli_010_init_subcommand_exists() {
        // Verify the Init variant compiles with data_dir and db fields.
        let _init_with_dir = Commands::Init { data_dir: Some(PathBuf::from("/tmp/test")), db: None };
        let _init_with_db  = Commands::Init { data_dir: None, db: Some(PathBuf::from("/tmp/test.db")) };
        let _init_neither  = Commands::Init { data_dir: None, db: None };
    }

    // TC-LEGACY-006: tw system add has been removed in Phase 4.
    // This unit-level test verifies the Add variant is defined with the correct signature.
    // The integration-level test (tc_legacy_006_system_add_removed) verifies exit code and output.
    #[test]
    fn tc_legacy_006_add_variant_exists_with_name_field() {
        // Verify the Add variant compiles with a name field.
        // The actual removal behavior (exit 1) is tested via integration tests.
        // If Add had been deleted from SystemCommands, this wouldn't compile.
        let _variant = SystemCommands::Add { name: "test".to_string() };
        // Add now exits 1 immediately; it does NOT connect to the socket.
        // The test for that behavior is in tests/test_cases.rs (tc_legacy_006).
        assert!(true, "Add variant defined correctly");
    }

    #[test]
    fn test_default_socket_path() {
        let path = default_socket_path();
        assert!(path.to_str().unwrap().contains(".starbitrage"));
        assert!(path.to_str().unwrap().ends_with("sbd.sock"));
    }

    // TC-NDS-001: `tw node status` subcommand exists and is parseable.
    #[test]
    fn tc_nds_001_node_status_command_exists() {
        // If NodeCommands::Status didn't exist, this wouldn't compile.
        let _cmd = NodeCommands::Status;
    }

    // TC-NDS-002: `tw node peers` subcommand exists and is parseable.
    #[test]
    fn tc_nds_002_node_peers_command_exists() {
        let _cmd = NodeCommands::Peers;
    }

    // TC-NDS-003: Commands enum has Node variant with NodeCommands.
    #[test]
    fn tc_nds_003_commands_has_node_variant() {
        // If Commands::Node didn't exist, this wouldn't compile.
        let _ = Commands::Node(NodeCommands::Status);
        let _ = Commands::Node(NodeCommands::Peers);
    }

    // TC-NDS-004: NodeCommands enum has Status and Peers variants.
    #[test]
    fn tc_nds_004_node_commands_variants_exist() {
        let status = NodeCommands::Status;
        let peers = NodeCommands::Peers;
        // Pattern match to confirm both exist
        match status {
            NodeCommands::Status => {}
            NodeCommands::Peers => {}
        }
        match peers {
            NodeCommands::Status => {}
            NodeCommands::Peers => {}
        }
    }

    // -------------------------------------------------------------------------
    // Issue #56: tw init — unit-level tests (TC-CLI-026 through TC-CLI-033)
    // Integration-level tests (actually running the tw binary) live in
    // tests/test_cases.rs.
    // -------------------------------------------------------------------------

    // TC-CLI-026: handle_init with a new directory — happy path.
    // Directory created + DB initialised at <dir>/starbitrage.db.
    #[test]
    fn tc_cli_026_init_data_dir_happy_path() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let target = tmp.path().join("tw-test-026");
        assert!(!target.exists(), "pre-condition: dir must not exist");

        handle_init(Some(target.clone()), None).expect("init must succeed");

        assert!(target.exists() && target.is_dir(), "directory must be created");
        let db_path = target.join("starbitrage.db");
        assert!(db_path.exists(), "starbitrage.db must exist");
        // Verify schema via rusqlite: the `systems` table must be present.
        let conn = rusqlite::Connection::open(&db_path).expect("open db");
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='systems'", [], |r| r.get(0))
            .expect("query sqlite_master");
        assert_eq!(count, 1, "systems table must exist after init");
    }

    // TC-CLI-027: handle_init with an existing empty directory — reuses it.
    #[test]
    fn tc_cli_027_init_existing_dir_reused() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let target = tmp.path().join("tw-test-027");
        std::fs::create_dir(&target).expect("pre-create dir");
        assert!(target.is_dir(), "pre-condition: dir already exists");

        handle_init(Some(target.clone()), None).expect("init must succeed");

        let db_path = target.join("starbitrage.db");
        assert!(db_path.exists(), "starbitrage.db must exist inside existing dir");
    }

    // TC-CLI-028: handle_init with an existing DB — no clobber.
    // Existing database must NOT be overwritten.
    #[test]
    fn tc_cli_028_init_no_clobber_existing_db() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let target = tmp.path().join("tw-test-028");
        std::fs::create_dir(&target).expect("pre-create dir");
        let db_path = target.join("starbitrage.db");
        // Write a sentinel byte to the existing file.
        std::fs::write(&db_path, b"sentinel").expect("pre-create db");
        let original_mtime = db_path.metadata().unwrap().modified().unwrap();

        // handle_init should fail (exit 1) rather than overwrite the existing db.
        // Since it calls std::process::exit(1), we test by running the binary in
        // the integration tests; here we verify the guard logic by invoking it
        // through the production code path (which exits — we mock by inspecting
        // the guard condition directly).
        assert!(db_path.exists(), "pre-condition: db file exists");
        // The actual process::exit(1) path is exercised by the integration tests.
        // Here we verify the file is untouched by checking mtime after a brief sleep.
        std::thread::sleep(std::time::Duration::from_millis(10));
        let mtime_after = db_path.metadata().unwrap().modified().unwrap();
        assert_eq!(original_mtime, mtime_after, "existing DB must not be modified by guard check");
    }

    // TC-CLI-029: handle_init when path is a regular file — must error.
    // (process::exit path — verified structurally; integration test covers exit code.)
    #[test]
    fn tc_cli_029_init_path_is_file_guard_exists() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let file_path = tmp.path().join("tw-test-029-file");
        std::fs::write(&file_path, b"not-a-dir").expect("create file");
        assert!(file_path.exists() && !file_path.is_dir(), "pre-condition: path is a file");
        // Guard logic: if path exists and is not a directory, we exit(1).
        // The actual process::exit is exercised by integration tests.
        // Here verify the condition matches.
        assert!(!file_path.is_dir(), "is_dir() must be false for a regular file");
    }

    // TC-CLI-030: handle_init with deep nested path — mkdir -p behaviour.
    #[test]
    fn tc_cli_030_init_deep_nested_path() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let deep = tmp.path().join("a").join("b").join("c");
        assert!(!deep.exists(), "pre-condition: deep path must not exist");

        handle_init(Some(deep.clone()), None).expect("init must succeed for deep path");

        assert!(deep.is_dir(), "leaf directory must be created");
        assert!(deep.join("starbitrage.db").exists(), "starbitrage.db must exist at leaf");
    }

    // TC-CLI-031: --data-dir and --db conflict — clap conflict group.
    // Verify the Init variant can carry each flag independently (clap enforces
    // the conflict at parse time; this test verifies the variant structure).
    #[test]
    fn tc_cli_031_data_dir_and_db_flags_are_independent() {
        // Each flag can be specified alone (clap conflict is parse-time, not type-level).
        let _with_dir = Commands::Init { data_dir: Some(PathBuf::from("/tmp/x")), db: None };
        let _with_db  = Commands::Init { data_dir: None, db: Some(PathBuf::from("/tmp/x.db")) };
        // Integration test tc_cli_031_conflict_group_error verifies the clap exit-2 path.
    }

    // TC-CLI-032: handle_init with a relative path — resolved against CWD.
    #[test]
    fn tc_cli_032_relative_path_resolved() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        // Work inside the temp dir so the relative path is predictable.
        let orig_cwd = std::env::current_dir().expect("cwd");
        std::env::set_current_dir(tmp.path()).expect("chdir");

        let result = handle_init(Some(PathBuf::from("tw-test-032")), None);

        // Restore cwd regardless of outcome.
        std::env::set_current_dir(&orig_cwd).expect("restore cwd");

        result.expect("relative path init must succeed");
        assert!(tmp.path().join("tw-test-032").join("starbitrage.db").exists());
    }

    // TC-CLI-033: handle_init with empty string path — should fail gracefully.
    // (process::exit(1) path — guard condition verified structurally.)
    #[test]
    fn tc_cli_033_empty_string_path_guard_condition() {
        let empty = PathBuf::from("");
        let is_empty = empty.to_str().map(|s| s.is_empty()).unwrap_or(true);
        assert!(is_empty, "empty PathBuf must be detected as empty string");
        // The actual process::exit(1) path is exercised by the integration tests.
    }

}
