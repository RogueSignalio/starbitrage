/// Config forward-migration for `sbd`.
///
/// On every startup, after `Config::load()` succeeds, this module compares
/// the on-disk TOML file against the canonical set of keys in `Config::default()`.
/// Any keys that are present in the default but absent from the user's file are
/// inserted with their default values.  The user's existing values, comments,
/// and key ordering are always preserved.
///
/// Implementation notes
/// --------------------
/// * `toml_edit` is used for its comment- and ordering-preserving parser.
/// * New keys are appended to the end of their parent section.
/// * Before modifying the file, a backup is created at
///   `<config_dir>/config.toml.pre-<version>`.
/// * The updated file is written atomically via a temp file + rename.
/// * If the config file does not exist this module writes a complete default
///   config with descriptive TOML comments (first-run case).
/// * If no keys are missing the file is left untouched (mtime unchanged).
use anyhow::{Context, Result};
use std::io::Write as _;
use std::path::Path;
use toml_edit::DocumentMut;

use super::config::Config;

/// Result of a migration run, for logging and testing.
pub struct MigrationReport {
    /// Dotted key paths that were inserted (e.g. `"network.dht_refresh_interval_secs"`).
    pub inserted_keys: Vec<String>,
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Apply forward-migration to the config file at `path`.
///
/// Equivalent to `apply_config_migration_with_report` but discards the report.
pub fn apply_config_migration(path: &Path, version: &str) -> Result<()> {
    apply_config_migration_with_report(path, version).map(|_| ())
}

/// Initialise a fresh config file at `path` from the production template.
///
/// * If `path` already exists and `force` is `false`, returns an error.
/// * If `path` already exists and `force` is `true`, it is overwritten.
/// * The generated file is a complete, commented first-run config.
/// * `budget_mbps` and `data_dir`, when provided, are injected into the
///   template (uncommenting `budget_mbps` if needed).
pub fn init_config_file(
    path: &Path,
    budget_mbps: Option<f64>,
    data_dir: Option<&Path>,
    force: bool,
) -> Result<()> {
    if path.exists() && !force {
        anyhow::bail!(
            "config file already exists: {} (use --force to overwrite)",
            path.display()
        );
    }

    // Build the complete config in memory first.  We then validate it on a
    // temporary file in the same directory before atomically renaming it into
    // place.  This guarantees that a failed `--init-config` (e.g. an invalid
    // --budget-mbps) never leaves a broken config.toml behind (issue #89 U8).
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create config directory: {}", parent.display()))?;
    }

    let mut content = default_config_with_comments();

    if let Some(budget) = budget_mbps {
        // Replace the commented template line with an active assignment.
        let old_line = "# budget_mbps = 100";
        let new_line = format!("budget_mbps = {budget}");
        if content.contains(old_line) {
            content = content.replacen(old_line, &new_line, 1);
        } else {
            // Template changed: append within [network] as a fallback.
            content = inject_network_key(&content, "budget_mbps", &new_line)?;
        }
    }

    if let Some(dir) = data_dir {
        let dir_str = dir.to_string_lossy();
        let old_line = format!("data_dir = \"{}\"", Config::default().daemon.data_dir);
        let new_line = format!("data_dir = \"{dir_str}\"");
        if content.contains(&old_line) {
            content = content.replacen(&old_line, &new_line, 1);
        } else {
            content = inject_section_key(&content, "daemon", "data_dir", &new_line)?;
        }
    }

    // Validate by loading the would-be file from a sibling temp path.
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)
        .context("failed to create temp file for config validation")?;
    tmp.write_all(content.as_bytes())
        .context("failed to write config to temp file")?;
    let tmp_path = tmp.path().to_path_buf();
    Config::load(&tmp_path)
        .with_context(|| format!("generated config failed validation at {}", path.display()))?;

    // Validation succeeded — atomically commit the file.
    tmp.persist(path)
        .map(|_| ())
        .with_context(|| format!("failed to rename temp file to {}", path.display()))?;

    tracing::info!(path = %path.display(), "Created default config");
    Ok(())
}

/// Inject `line` into the `[network]` section of `toml`, returning the updated
/// document.  Used as a fallback when the template line we expected to patch
/// is not present.
fn inject_network_key(toml: &str, key: &str, line: &str) -> Result<String> {
    inject_section_key(toml, "network", key, line)
}

/// Inject `line` into section `section` of `toml`, immediately after the
/// section header.  Preserves comments and key ordering elsewhere.
fn inject_section_key(toml: &str, section: &str, key: &str, line: &str) -> Result<String> {
    let mut doc: DocumentMut = toml
        .parse()
        .with_context(|| format!("failed to parse config TOML for {section}.{key} injection"))?;
    let table = doc
        .get_mut(section)
        .and_then(|i| i.as_table_mut())
        .with_context(|| format!("config has no [{section}] section"))?;
    if !table.contains_key(key) {
        table.insert(key, line.parse::<toml_edit::Item>()?);
    }
    Ok(doc.to_string())
}

/// Apply forward-migration to the config file at `path` and return a report.
///
/// * If `path` does not exist, writes a complete commented default config.
/// * If all keys are present, returns immediately without touching the file.
/// * Otherwise backs up the original, inserts missing keys, and writes atomically.
pub fn apply_config_migration_with_report(path: &Path, version: &str) -> Result<MigrationReport> {
    // First-run: no config file → write a complete commented default.
    if !path.exists() {
        write_first_run_config(path)
            .with_context(|| format!("failed to write first-run config at {}", path.display()))?;
        return Ok(MigrationReport {
            inserted_keys: Vec::new(),
        });
    }

    let original_content = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read config: {}", path.display()))?;

    let (updated_content, inserted_keys) =
        run_migration(&original_content, version).with_context(|| "config migration failed")?;

    // Nothing to do.
    if inserted_keys.is_empty() {
        return Ok(MigrationReport { inserted_keys });
    }

    // Backup original before modifying.
    let backup_path = backup_path_for(path, version);
    std::fs::copy(path, &backup_path)
        .with_context(|| format!("failed to create backup at {}", backup_path.display()))?;

    // Atomic write: temp file in the same directory then rename.
    atomic_write(path, updated_content.as_bytes())
        .with_context(|| format!("failed to write migrated config to {}", path.display()))?;

    tracing::info!(
        inserted = inserted_keys.len(),
        "Config migration complete: {} new option(s) added (backup at {})",
        inserted_keys.len(),
        backup_path.display(),
    );

    Ok(MigrationReport { inserted_keys })
}

/// Run migration on a TOML string.
///
/// Returns `(updated_toml, inserted_key_paths)`.  When no keys are missing the
/// returned string equals `toml_content` and the vec is empty.
///
/// This function is `pub` so unit tests can call it without touching the
/// filesystem.
pub fn run_migration(toml_content: &str, _version: &str) -> Result<(String, Vec<String>)> {
    let mut user_doc: DocumentMut = toml_content
        .parse()
        .context("failed to parse config TOML for migration")?;

    // Build the canonical default document by round-tripping through serde.
    let default_toml =
        toml::to_string_pretty(&Config::default()).context("failed to serialize default Config")?;
    let default_doc: DocumentMut = default_toml
        .parse()
        .context("failed to parse serialized default Config")?;

    let mut inserted_keys: Vec<String> = Vec::new();
    insert_missing_keys(&mut user_doc, &default_doc, &mut inserted_keys);

    for key in &inserted_keys {
        tracing::info!(
            "Config updated — added new option: {} (see config.toml for value)",
            key,
        );
    }

    Ok((user_doc.to_string(), inserted_keys))
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

/// Walk `default_doc` and insert into `user_doc` any key that is absent.
/// Whole missing sections are inserted wholesale.
fn insert_missing_keys(user: &mut DocumentMut, default: &DocumentMut, inserted: &mut Vec<String>) {
    for (section, default_item) in default.as_table().iter() {
        if let Some(default_table) = default_item.as_table() {
            if !user.contains_key(section) {
                // Entire section absent — insert it wholesale.
                user.insert(section, default_item.clone());
                for (key, _) in default_table.iter() {
                    inserted.push(format!("{}.{}", section, key));
                }
            } else {
                // Section present — insert missing individual keys.
                if let Some(user_table) = user[section].as_table_mut() {
                    for (key, value) in default_table.iter() {
                        if !user_table.contains_key(key) {
                            user_table.insert(key, value.clone());
                            inserted.push(format!("{}.{}", section, key));
                        }
                    }
                }
            }
        }
    }
}

/// Construct the backup path: `<dir>/config.toml.pre-<version>`.
fn backup_path_for(path: &Path, version: &str) -> std::path::PathBuf {
    // file_name() is "config.toml"; append ".pre-<version>" as the extension
    // so the result is "config.toml.pre-0.5.0".
    path.with_extension(format!("toml.pre-{}", version))
}

/// Write `data` to `path` atomically: write to a sibling temp file then rename.
fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut tmp =
        tempfile::NamedTempFile::new_in(dir).context("failed to create temp file for config")?;
    tmp.write_all(data)
        .context("failed to write config to temp file")?;
    tmp.persist(path)
        .map(|_| ())
        .context("failed to rename temp file to config path")
}

/// Write a complete default config with TOML comments to `path`.
/// Creates parent directories as needed.
fn write_first_run_config(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create config directory: {}", parent.display()))?;
    }
    let content = default_config_with_comments();
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    atomic_write(path, content.as_bytes())
        .with_context(|| format!("failed to write first-run config at {}", dir.display()))?;
    tracing::info!("Created default config at {}", path.display());
    Ok(())
}

/// A complete `config.toml` with descriptive comments for every option.
fn default_config_with_comments() -> String {
    let cfg = Config::default();
    format!(
        r#"# Starbitrage — Daemon Configuration
# Generated by sbd {version} on first run.
#
# Edit this file to customise your node's behaviour.
# CLI flags override values here; run `sbd --help` for the full list.
# See ARCH_DAEMON.md for detailed documentation on each option.

# ---------------------------------------------------------------------------
# [daemon] — Core daemon settings
# ---------------------------------------------------------------------------
[daemon]

# Directory where sbd stores the node keyfile, peer store, PID file,
# and SQLite database.  Tilde expansion (~) is supported.
data_dir = "{data_dir}"

# Tracing log level: trace, debug, info, warn, error.
# Use "debug" for troubleshooting; "trace" logs every P2P event.
log_level = "{log_level}"

# Path to the PID file.  sbd writes its process ID here on startup and
# removes it on clean shutdown.  Set to an empty string ("") to disable.
pid_file = "{pid_file}"

# ---------------------------------------------------------------------------
# [node] — Node identity and role
# ---------------------------------------------------------------------------
[node]

# Node type: "homestar" (active player node) or "fallow" (observer/inactive).
node_type = "{node_type}"

# ---------------------------------------------------------------------------
# [api] — Local administration API
# ---------------------------------------------------------------------------
[api]

# Unix socket path for the JSON-RPC administration API (used by sbadmin).
unix_socket = "{unix_socket}"

# ---------------------------------------------------------------------------
# [network] — Peer-to-peer networking
# ---------------------------------------------------------------------------
[network]

# libp2p listen multiaddresses.  Add entries to listen on multiple
# interfaces or ports.
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]

# Bootstrap node multiaddresses (multiaddr/p2p/ format).
# An empty list uses the hardcoded Galactic Center list on a first-ever
# start (empty peers.json) or as a fallback when every known peer fails.
bootstrap_nodes = []

# Maximum simultaneous peer connections.  The live cap is bandwidth-derived
# and clamped to [rotating_slots, max_peers].
max_peers = {max_peers}

# Peer store filename (relative to data_dir, or an absolute path).
# Connected peers are saved here on shutdown and reloaded on startup.
peer_store_file = "{peer_store_file}"

# Seconds between periodic Kademlia DHT random-walk refreshes.
# GC and other stable public nodes often set this to 60 s.
dht_refresh_interval_secs = {dht_refresh}

# Kademlia DHT mode: "auto" (default), "server", or "client".
# Use "server" for stable, publicly reachable nodes such as GC.
kad_mode = "auto"

# Maximum simultaneous relay reservations and circuits this node will serve.
# Set to 0 to disable relay serving.  Defaults match libp2p (128/16).
relay_max_reservations = 128
relay_max_circuits = 16

# Initial backoff delay in seconds before the first reconnect attempt to
# a disconnected favored peer (base for exponential backoff).
reconnect_initial_delay_secs = {reconnect_initial}

# Maximum backoff cap in seconds between reconnect attempts.
reconnect_max_delay_secs = {reconnect_max}

# How often (in seconds) the reconnect scheduler checks for pending reconnects.
reconnect_interval_secs = {reconnect_interval}

# Enable Circuit Relay v2 server.  When true, this node relays traffic for
# other peers on the network.  Default: true (all nodes relay).
relay_enabled = {relay_enabled}

# Maximum outbound Circuit Relay v2 CLIENT reservations this node holds on
# relay_capable peers (issue #111).  NAT'd nodes use these /p2p-circuit slots
# for inbound reachability.  Set to 0 to disable outbound reservations.
# This is independent of the relay *server* keys above.  Default: 3.
max_relay_reservations = {max_relay_reservations}

# Operator-declared external multiaddresses of this node (issue #111): use
# behind a static port forward or with a DNS name.  Entries must be concrete
# (host + /tcp/<port>, not 0.0.0.0/::); they feed Swarm external addresses
# and relay reservations.  Example:
# external_addrs = ["/ip4/203.0.113.10/tcp/4001"]
external_addrs = []

# Seconds an idle on-demand /p2p-circuit relayed connection stays open before
# sbd actively closes it (issue #111).  Default: 5.  Must be > 0.
relayed_circuit_idle_secs = {relayed_circuit_idle_secs}

# Deadline in seconds for an inbound connection to complete the Starbitrage
# handshake before sbd disconnects it (issue #102 scanner defense).
# Default: 10.  Must be > 0.
inbound_handshake_timeout_secs = {inbound_handshake_timeout_secs}

# Maximum simultaneous inbound connections still awaiting the Starbitrage
# handshake (issue #102).  Default: 32.  Must be > 0.
max_pending_pre_handshake = {max_pending_pre_handshake}

# Favored peer multiaddresses.  These peers get persistent reconnection
# with exponential backoff and are protected from rotating-slot eviction.
# They are admitted only into non-rotating capacity (cap - rotating_slots).
# Example: favored_peers = ["/ip4/1.2.3.4/tcp/4001/p2p/12D3KooW..."]
favored_peers = []

# Maximum seconds to wait for an unreachable genesis-certificate owner
# to re-attest before marking the certificate unverified-stale.
# Default: 7 days (604800 seconds).
re_attest_timeout_secs = {re_attest_timeout}

# Bandwidth budget in Mbps.  Omit this key entirely to let the node probe
# its own capacity.  When set, this value is the hard ceiling; measurement
# can only lower the effective cap, never raise it above the budget.
# budget_mbps = 100

# Conservative default measured link capacity in Mbps before observations exist.
available_default_mbps = {available_default}

# Window in seconds for cap recompute and disproportionate-share anomaly detection.
cap_recompute_window_secs = {cap_recompute_window}

# Minimum seconds between cap recomputations to dampen oscillation.
min_settling_interval_secs = {min_settling_interval}

# Seconds a connection must be idle before it is prune-eligible.
active_defer_secs = {active_defer}

# Target number of reserved slots for favored peers (clamped to cap).
reserved_floor = {reserved_floor}

# Seconds to wait for the known-peer startup dial round before falling back
# to the hardcoded bootstrap list.  Also used as the runtime-recovery
# threshold when the node loses every connection.  Default: 30.
bootstrap_fallback_secs = {bootstrap_fallback_secs}

# Seconds between periodic writes of the peer store (peers.json) to disk.
# In addition to the save at clean shutdown, this ticker persists the
# known-peer list so it survives crashes.  Default: 300 (5 minutes).
peer_save_interval_secs = {peer_save_interval_secs}

# Auto-favored share cap (0.0-1.0).  Maximum share of the live connection
# cap that may be held by reputation-promoted auto-favored peers.  User
# favorites rank above auto-favored peers and do not count against this share.
auto_favored_max_share = {auto_favored_max_share}

# Seconds between capacity probe attempts when no budget is configured.
# Default: 600 (10 minutes).
capacity_probe_interval_secs = {capacity_probe_interval_secs}

# Seconds to hold a capacity probe at the raised level before deciding whether
# it holds up.  Default: 300 (5 minutes).
capacity_probe_hold_secs = {capacity_probe_hold_secs}

# Multiplicative step for capacity probes.  Must be > 1.0 so the probe actually
# raises the level.  Default: 1.25.
capacity_probe_step = {capacity_probe_step}

# Health-window duration in seconds for congestion detection.
# Default: 30.
capacity_health_window_secs = {capacity_health_window_secs}

# Optional override for the minimum peer cap protected by the capacity floor.
# When absent the floor derives from rotating_slots.
# capacity_min_peers = 10

# Number of connection slots kept rotating for short-lived connections and
# new peers.  Favorites of either kind can never occupy these slots.
# Effective R = min(rotating_slots, cap).  Default: 3.  Minimum: 1.
rotating_slots = {rotating_slots}

# Seconds a peer must stay connected before it matures out of its rotating
# slot.  Default: 600 (10 minutes).
rotation_settle_secs = {rotation_settle_secs}

# Minimum tenure in seconds before an ordinary peer can be evicted to free a
# rotating slot.  Default: 3600 (1 hour).
long_held_min_secs = {long_held_min_secs}

# Fraction (0.0-1.0) of effective bandwidth that triggers a disproportionate-share log.
disproportionate_share_threshold = {disproportionate_share_threshold}

# Seconds between periodic application-level keep-alive Ping messages.
# NAT-safe default: 20 s, below the 30-60 s idle timeout of typical
# consumer/cloud NAT gateways, so standing outbound connections keep NAT
# mappings alive (issue #111; was 60 s before 0.8.0).
keepalive_interval_secs = {keepalive_interval}

# Seconds without an application-level Pong before a connection is closed.
# NAT-safe default: 100 s = 5 missed 20 s keep-alives (issue #111; was 300 s
# before 0.8.0).
idle_close_threshold_secs = {idle_close_threshold}

# ---------------------------------------------------------------------------
# [web] — Built-in Star System Visualizer (read-only HTTP + WebSocket)
# ---------------------------------------------------------------------------
[web]

# Enable the built-in read-only HTTP + WebSocket visualizer server.
# When false, sbd opens zero HTTP listener sockets. Default: false.
enabled = false

# TCP socket address (ip:port) to bind when enabled.  Port 0 asks the OS
# for an ephemeral port. Default: 127.0.0.1:8080.
listen_addr = "{web_listen_addr}"

# Allowed cross-origin Origin headers for standalone web/ deployments.
# Empty [] = same-origin only (no Access-Control-Allow-Origin emitted).
# ["*"] or explicit origins (["https://starbitrage.roguesignal.io"]).
cors_origins = []

# ---------------------------------------------------------------------------
# [reputation] — Peer reputation scoring tunables (issue #79)
# ---------------------------------------------------------------------------
[reputation]

# EWMA smoothing factor α (0.0–1.0).  Higher values weight recent samples more.
alpha = {alpha}

# Availability saturation time constant τ in seconds.
tenure_tau_secs = {tenure_tau_secs}

# Latency reference RTT rtt0 in milliseconds.
rtt0_ms = {rtt0_ms}

# Weights for the three base-quality sub-terms; must sum to 1.0.
w_s = {w_s}
w_l = {w_l}
w_u = {w_u}

# Hard- and soft-error penalty coefficients (multiplicative exponents).
k_h = {k_h}
k_s = {k_s}

# Score thresholds for auto-favored promotion / demotion hysteresis.
theta_promote = {theta_promote}
theta_demote = {theta_demote}

# Minimum tenure in seconds required for auto-favored promotion.
t_min_secs = {t_min_secs}

# Minimum margin over the next-best candidate required for promotion.
margin_delta = {margin_delta}

# Grace period in seconds during which a new connection is not prune-eligible.
grace_period_secs = {grace_period_secs}

# Score assigned to a peer with no history (new-peer prior).
neutral_prior = {neutral_prior}

# Score-derived rate-limit floor and ceiling in messages per second.
l_min = {l_min}
l_max = {l_max}

# Maximum auto-favored slots that may be held by peers from the same netgroup.
diversity_cap = {diversity_cap}
"#,
        version = env!("CARGO_PKG_VERSION"),
        data_dir = cfg.daemon.data_dir,
        log_level = cfg.daemon.log_level,
        pid_file = cfg.daemon.pid_file,
        node_type = cfg.node.node_type,
        unix_socket = cfg.api.unix_socket,
        max_peers = cfg.network.max_peers,
        peer_store_file = cfg.network.peer_store_file,
        dht_refresh = cfg.network.dht_refresh_interval_secs,
        reconnect_initial = cfg.network.reconnect_initial_delay_secs,
        reconnect_max = cfg.network.reconnect_max_delay_secs,
        reconnect_interval = cfg.network.reconnect_interval_secs,
        relay_enabled = cfg.network.relay_enabled,
        max_relay_reservations = cfg.network.max_relay_reservations,
        relayed_circuit_idle_secs = cfg.network.relayed_circuit_idle_secs,
        inbound_handshake_timeout_secs = cfg.network.inbound_handshake_timeout_secs,
        max_pending_pre_handshake = cfg.network.max_pending_pre_handshake,
        re_attest_timeout = cfg.network.re_attest_timeout_secs,
        available_default = cfg.network.available_default_mbps,
        cap_recompute_window = cfg.network.cap_recompute_window_secs,
        min_settling_interval = cfg.network.min_settling_interval_secs,
        active_defer = cfg.network.active_defer_secs,
        reserved_floor = cfg.network.reserved_floor,
        bootstrap_fallback_secs = cfg.network.bootstrap_fallback_secs,
        peer_save_interval_secs = cfg.network.peer_save_interval_secs,
        auto_favored_max_share = cfg.network.auto_favored_max_share,
        capacity_probe_interval_secs = cfg.network.capacity_probe_interval_secs,
        capacity_probe_hold_secs = cfg.network.capacity_probe_hold_secs,
        capacity_probe_step = cfg.network.capacity_probe_step,
        capacity_health_window_secs = cfg.network.capacity_health_window_secs,
        rotating_slots = cfg.network.rotating_slots,
        rotation_settle_secs = cfg.network.rotation_settle_secs,
        long_held_min_secs = cfg.network.long_held_min_secs,
        disproportionate_share_threshold = cfg.network.disproportionate_share_threshold,
        keepalive_interval = cfg.network.keepalive_interval_secs,
        idle_close_threshold = cfg.network.idle_close_threshold_secs,
        web_listen_addr = cfg.web.listen_addr,
        alpha = cfg.reputation.alpha,
        tenure_tau_secs = cfg.reputation.tenure_tau_secs,
        rtt0_ms = cfg.reputation.rtt0_ms,
        w_s = cfg.reputation.w_s,
        w_l = cfg.reputation.w_l,
        w_u = cfg.reputation.w_u,
        k_h = cfg.reputation.k_h,
        k_s = cfg.reputation.k_s,
        theta_promote = cfg.reputation.theta_promote,
        theta_demote = cfg.reputation.theta_demote,
        t_min_secs = cfg.reputation.t_min_secs,
        margin_delta = cfg.reputation.margin_delta,
        grace_period_secs = cfg.reputation.grace_period_secs,
        neutral_prior = cfg.reputation.neutral_prior,
        l_min = cfg.reputation.l_min,
        l_max = cfg.reputation.l_max,
        diversity_cap = cfg.reputation.diversity_cap,
    )
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    // ---------- helpers -------------------------------------------------------

    /// Minimal config TOML: all required keys present, all serde-default optional
    /// network keys absent.
    fn minimal_config_toml() -> &'static str {
        r#"
[daemon]
data_dir = "/tmp/mig-test"
log_level = "info"
pid_file = "/tmp/mig-test/sbd.pid"

[node]
node_type = "homestar"
bootstrap = false

[api]
unix_socket = "/tmp/mig-test/sbd.sock"

[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
"#
    }

    /// Fully current config TOML: all known keys including the optional
    /// network keys.
    fn full_current_config_toml() -> String {
        r#"
[daemon]
data_dir = "/tmp/mig-full"
log_level = "info"
pid_file = "/tmp/mig-full/sbd.pid"

[node]
node_type = "homestar"
bootstrap = false

[api]
unix_socket = "/tmp/mig-full/sbd.sock"

[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
dht_refresh_interval_secs = 300
reconnect_initial_delay_secs = 5
reconnect_max_delay_secs = 300
reconnect_interval_secs = 5
relay_enabled = true
kad_mode = "auto"
relay_max_reservations = 128
relay_max_circuits = 16
favored_peers = []
re_attest_timeout_secs = 604800
available_default_mbps = 1.0
capacity_probe_interval_secs = 600
capacity_probe_hold_secs = 300
capacity_probe_step = 1.25
capacity_health_window_secs = 30
cap_recompute_window_secs = 30
min_settling_interval_secs = 5
active_defer_secs = 5
reserved_floor = 0
bootstrap_fallback_secs = 30
peer_save_interval_secs = 300
auto_favored_max_share = 0.5
rotating_slots = 3
rotation_settle_secs = 600
long_held_min_secs = 3600
disproportionate_share_threshold = 0.5
keepalive_interval_secs = 60
idle_close_threshold_secs = 300
max_relay_reservations = 3
external_addrs = []
relayed_circuit_idle_secs = 5
inbound_handshake_timeout_secs = 10
max_pending_pre_handshake = 32

[web]
enabled = false
listen_addr = "127.0.0.1:8080"
cors_origins = []

[reputation]
alpha = 0.3
tenure_tau_secs = 600.0
rtt0_ms = 150.0
w_s = 0.5
w_l = 0.3
w_u = 0.2
k_h = 5.0
k_s = 0.5
theta_promote = 0.7
theta_demote = 0.5
t_min_secs = 3600.0
margin_delta = 0.05
grace_period_secs = 30
neutral_prior = 0.35
l_min = 1.0
l_max = 100.0
diversity_cap = 1
"#
        .to_string()
    }

    // ---------- TC-MIG-002 ---------------------------------------------------

    /// Missing key is backfilled with the correct default value.
    #[test]
    fn tc_mig_002_missing_key_backfilled() {
        let original_toml = r#"
[daemon]
data_dir = "/tmp/mig-test"
log_level = "info"
pid_file = "/tmp/mig-test/sbd.pid"

[node]
node_type = "homestar"
bootstrap = false

[api]
unix_socket = "/tmp/mig-test/sbd.sock"

[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
# Note: dht_refresh_interval_secs is absent
"#;
        let (migrated, inserted) =
            run_migration(original_toml, "0.5.0").expect("migration should succeed");

        assert!(
            migrated.contains("dht_refresh_interval_secs"),
            "dht_refresh_interval_secs should be backfilled; migrated:\n{}",
            migrated
        );
        assert!(
            inserted
                .iter()
                .any(|k| k.contains("dht_refresh_interval_secs")),
            "inserted list should include dht_refresh_interval_secs; got: {:?}",
            inserted
        );

        let doc: DocumentMut = migrated.parse().expect("migrated TOML should parse");
        let val = doc["network"]["dht_refresh_interval_secs"]
            .as_integer()
            .expect("should be integer");
        assert_eq!(val, 300, "default dht_refresh_interval_secs should be 300");
    }

    // ---------- TC-MIG-003 ---------------------------------------------------

    /// Existing user values are never overwritten.
    #[test]
    fn tc_mig_003_user_value_not_overwritten() {
        let original_toml = r#"
[daemon]
data_dir = "/my/custom/dir"
log_level = "debug"
pid_file = "/run/myapp/sbd.pid"

[node]
node_type = "fallow"
bootstrap = false

[api]
unix_socket = "/my/custom/dir/sbd.sock"

[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/9999"]
bootstrap_nodes = []
max_peers = 200
peer_store_file = "peers.json"
dht_refresh_interval_secs = 60
"#;
        let (migrated, _) =
            run_migration(original_toml, "0.5.0").expect("migration should succeed");
        let doc: DocumentMut = migrated.parse().expect("migrated TOML should parse");

        assert_eq!(
            doc["daemon"]["data_dir"].as_str().unwrap(),
            "/my/custom/dir"
        );
        assert_eq!(doc["daemon"]["log_level"].as_str().unwrap(), "debug");
        assert_eq!(doc["node"]["node_type"].as_str().unwrap(), "fallow");
        assert_eq!(doc["network"]["max_peers"].as_integer().unwrap(), 200);
        // User value 60 must not be reset to the default 300.
        assert_eq!(
            doc["network"]["dht_refresh_interval_secs"]
                .as_integer()
                .unwrap(),
            60,
            "user value should not be overwritten"
        );
    }

    // ---------- TC-MIG-004 ---------------------------------------------------

    /// TOML comments in the original file are preserved after migration.
    #[test]
    fn tc_mig_004_comments_preserved() {
        let original_toml = r#"
# This is my Starbitrage configuration
# Generated 2026-01-01

[daemon]
# My custom data directory
data_dir = "/home/player/.starbitrage-custom"
log_level = "info"  # change to debug for troubleshooting
pid_file = "/run/sbd.pid"

[node]
node_type = "homestar"
bootstrap = false

[api]
unix_socket = "/home/player/.starbitrage-custom/sbd.sock"

[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
"#;
        let (migrated, _) =
            run_migration(original_toml, "0.5.0").expect("migration should succeed");

        assert!(
            migrated.contains("# This is my Starbitrage configuration"),
            "top-level comment lost"
        );
        assert!(
            migrated.contains("# My custom data directory"),
            "inline section comment lost"
        );
        assert!(
            migrated.contains("# change to debug for troubleshooting"),
            "trailing comment lost"
        );
    }

    // ---------- TC-MIG-005 ---------------------------------------------------

    /// Backup `config.toml.pre-<version>` is created before any modification.
    #[test]
    fn tc_mig_005_backup_created_before_migration() {
        let dir = tempdir().expect("tmpdir");
        let config_path = dir.path().join("config.toml");
        let original_content = minimal_config_toml();
        std::fs::write(&config_path, original_content).expect("write config");

        apply_config_migration(&config_path, "0.5.0").expect("migration should succeed");

        let backup_path = config_path.with_extension("toml.pre-0.5.0");
        assert!(
            backup_path.exists(),
            "backup file config.toml.pre-0.5.0 should exist"
        );

        let backup_content = std::fs::read_to_string(&backup_path).expect("read backup");
        assert_eq!(
            backup_content, original_content,
            "backup should be identical to the original"
        );
    }

    // ---------- TC-MIG-006 ---------------------------------------------------

    /// Inserted keys are recorded in the migration report.
    #[test]
    fn tc_mig_006_inserted_keys_reported() {
        let dir = tempdir().expect("tmpdir");
        let config_path = dir.path().join("config.toml");
        std::fs::write(&config_path, minimal_config_toml()).expect("write");

        let report =
            apply_config_migration_with_report(&config_path, "0.5.0").expect("migration ok");

        assert!(
            report
                .inserted_keys
                .iter()
                .any(|k| k.contains("dht_refresh_interval_secs")),
            "inserted key should be in migration report; got: {:?}",
            report.inserted_keys
        );
    }

    // ---------- TC-MIG-007 ---------------------------------------------------

    /// After migration the config file is still valid TOML (atomic write check).
    #[test]
    fn tc_mig_007_atomic_write_result_is_valid_toml() {
        let dir = tempdir().expect("tmpdir");
        let config_path = dir.path().join("config.toml");
        std::fs::write(&config_path, minimal_config_toml()).expect("write");

        apply_config_migration(&config_path, "0.5.0").expect("migration should succeed");

        let after = std::fs::read_to_string(&config_path).expect("config should still exist");
        let _: DocumentMut = after.parse().expect("migrated config should be valid TOML");
    }

    // ---------- TC-MIG-008 ---------------------------------------------------

    /// First run: if no config file exists, a complete commented default is written.
    #[test]
    fn tc_mig_008_first_run_writes_complete_default_config() {
        let dir = tempdir().expect("tmpdir");
        let config_path = dir.path().join("config.toml");

        assert!(!config_path.exists(), "precondition: config must not exist");

        apply_config_migration(&config_path, "0.5.0").expect("first-run migration should succeed");

        assert!(
            config_path.exists(),
            "config file should be created on first run"
        );

        let content = std::fs::read_to_string(&config_path).expect("read created config");
        let doc: DocumentMut = content
            .parse()
            .expect("created config should be valid TOML");

        // All six sections must be present.
        assert!(doc.get("daemon").is_some(), "[daemon] section missing");
        assert!(doc.get("node").is_some(), "[node] section missing");
        assert!(doc.get("api").is_some(), "[api] section missing");
        assert!(doc.get("network").is_some(), "[network] section missing");
        // RE-BASELINED for #16 (SE Run #1692 Chunk 3): [web] joins the set.
        assert!(doc.get("web").is_some(), "[web] section missing");
        assert!(
            doc.get("reputation").is_some(),
            "[reputation] section missing"
        );

        // The budget_mbps template comment must not resurrect the rejected
        // "-1 = no limit" meaning (TC-89-095).  Other keys legitimately use
        // "0.0-1.0" ranges, so we scope the check to the budget_mbps block.
        let budget_block: String = content
            .lines()
            .skip_while(|l| !l.contains("# Bandwidth budget"))
            .take_while(|l| !l.contains("available_default_mbps"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !budget_block.contains("-1"),
            "budget_mbps comment block must not mention -1; got:\n{budget_block}"
        );

        // All optional network keys must be present (including Issue #47 additions).
        assert!(doc["network"].get("dht_refresh_interval_secs").is_some());
        assert!(doc["network"].get("reconnect_initial_delay_secs").is_some());
        assert!(doc["network"].get("reconnect_max_delay_secs").is_some());
        assert!(doc["network"].get("reconnect_interval_secs").is_some());
        assert!(
            doc["network"].get("relay_enabled").is_some(),
            "relay_enabled must be in first-run config"
        );
        assert!(
            doc["network"].get("kad_mode").is_some(),
            "kad_mode must be in first-run config"
        );
        assert!(
            doc["network"].get("relay_max_reservations").is_some(),
            "relay_max_reservations must be in first-run config"
        );
        assert!(
            doc["network"].get("relay_max_circuits").is_some(),
            "relay_max_circuits must be in first-run config"
        );
        assert!(
            doc["network"].get("favored_peers").is_some(),
            "favored_peers must be in first-run config"
        );
        assert!(
            doc["network"].get("re_attest_timeout_secs").is_some(),
            "re_attest_timeout_secs must be in first-run config"
        );
        assert!(
            doc["network"].get("auto_favored_max_share").is_some(),
            "auto_favored_max_share must be in first-run config"
        );
        assert!(
            doc["network"].get("capacity_probe_interval_secs").is_some(),
            "capacity_probe_interval_secs must be in first-run config"
        );
        assert!(
            doc["network"].get("capacity_probe_hold_secs").is_some(),
            "capacity_probe_hold_secs must be in first-run config"
        );
        assert!(
            doc["network"].get("capacity_probe_step").is_some(),
            "capacity_probe_step must be in first-run config"
        );
        assert!(
            doc["network"].get("rotating_slots").is_some(),
            "rotating_slots must be in first-run config"
        );
        assert!(
            doc["network"].get("rotation_settle_secs").is_some(),
            "rotation_settle_secs must be in first-run config"
        );
        assert!(
            doc["network"].get("long_held_min_secs").is_some(),
            "long_held_min_secs must be in first-run config"
        );

        // File must contain descriptive comments.
        assert!(
            content.contains('#'),
            "first-run config should include comment documentation"
        );
    }

    // ---------- TC-MIG-009 ---------------------------------------------------

    /// When all keys are present the file is left completely untouched (mtime preserved).
    #[test]
    fn tc_mig_009_no_changes_when_all_keys_present() {
        let dir = tempdir().expect("tmpdir");
        let config_path = dir.path().join("config.toml");
        std::fs::write(&config_path, full_current_config_toml()).expect("write");

        let mtime_before = std::fs::metadata(&config_path)
            .expect("metadata")
            .modified()
            .expect("mtime");

        // Give the filesystem a moment so a rewrite would change the mtime.
        std::thread::sleep(std::time::Duration::from_millis(50));

        apply_config_migration(&config_path, "0.5.0").expect("migration ok");

        let mtime_after = std::fs::metadata(&config_path)
            .expect("metadata")
            .modified()
            .expect("mtime");

        assert_eq!(
            mtime_before, mtime_after,
            "file should not be touched when no migration is needed"
        );
        assert!(
            !config_path.with_extension("toml.pre-0.5.0").exists(),
            "no backup should be created for an unchanged config"
        );
    }

    // ---------- TC-MIG-010 ---------------------------------------------------

    /// All missing optional network and reputation keys are backfilled in a single pass.
    #[test]
    fn tc_mig_010_multiple_missing_keys_all_backfilled() {
        let original_toml = r#"
[daemon]
data_dir = "/tmp/mig-multi"
log_level = "info"
pid_file = "/tmp/mig-multi/sbd.pid"
[node]
node_type = "homestar"
bootstrap = false
[api]
unix_socket = "/tmp/mig-multi/sbd.sock"
[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
"#;
        let dir = tempdir().expect("tmpdir");
        let config_path = dir.path().join("config.toml");
        std::fs::write(&config_path, original_toml).expect("write");

        let report =
            apply_config_migration_with_report(&config_path, "0.5.0").expect("migration ok");

        // 33 optional network keys + 17 reputation tunable keys backfilled
        // from defaults (budget_mbps and capacity_min_peers are Option::None
        // and therefore not serialized / not inserted).  Re-baselined for
        // 0.8.0 (SE run #1636): was 45 (28 network + 17 reputation) before
        // the five new issue #111 network keys.
        // RE-BASELINED for #16 (SE Run #1692 Chunk 3): 50 -> 53 — the new
        // [web] section adds its 3 keys to the default document, so a
        // minimal config now backfills 33 network + 3 web + 17 reputation.
        assert_eq!(
            report.inserted_keys.len(),
            53,
            "should insert exactly 53 missing optional keys (33 network + 3 web + 17 reputation); got: {:?}",
            report.inserted_keys
        );

        let content = std::fs::read_to_string(&config_path).expect("read");
        let doc: DocumentMut = content.parse().expect("valid TOML");
        assert!(doc["network"].get("dht_refresh_interval_secs").is_some());
        assert!(doc["network"].get("reconnect_initial_delay_secs").is_some());
        assert!(doc["network"].get("reconnect_max_delay_secs").is_some());
        assert!(doc["network"].get("reconnect_interval_secs").is_some());
        assert!(
            doc["network"].get("relay_enabled").is_some(),
            "relay_enabled must be backfilled"
        );
        assert!(
            doc["network"].get("kad_mode").is_some(),
            "kad_mode must be backfilled"
        );
        assert!(
            doc["network"].get("relay_max_reservations").is_some(),
            "relay_max_reservations must be backfilled"
        );
        assert!(
            doc["network"].get("relay_max_circuits").is_some(),
            "relay_max_circuits must be backfilled"
        );
        assert!(
            doc["network"].get("favored_peers").is_some(),
            "favored_peers must be backfilled"
        );
        assert!(
            doc["network"].get("re_attest_timeout_secs").is_some(),
            "re_attest_timeout_secs must be backfilled"
        );
        assert!(doc["network"].get("available_default_mbps").is_some());
        assert!(doc["network"].get("cap_recompute_window_secs").is_some());
        assert!(doc["network"].get("min_settling_interval_secs").is_some());
        assert!(doc["network"].get("active_defer_secs").is_some());
        assert!(doc["network"].get("reserved_floor").is_some());
        assert!(doc["network"]
            .get("disproportionate_share_threshold")
            .is_some());
        assert!(doc["network"].get("keepalive_interval_secs").is_some());
        assert!(doc["network"].get("idle_close_threshold_secs").is_some());
        assert!(
            doc["network"].get("auto_favored_max_share").is_some(),
            "auto_favored_max_share must be backfilled"
        );
        assert!(
            doc["network"].get("capacity_probe_interval_secs").is_some(),
            "capacity_probe_interval_secs must be backfilled"
        );
        assert!(
            doc["network"].get("capacity_probe_hold_secs").is_some(),
            "capacity_probe_hold_secs must be backfilled"
        );
        assert!(
            doc["network"].get("capacity_probe_step").is_some(),
            "capacity_probe_step must be backfilled"
        );
        assert!(
            doc["network"].get("rotating_slots").is_some(),
            "rotating_slots must be backfilled"
        );
        assert!(
            doc["network"].get("rotation_settle_secs").is_some(),
            "rotation_settle_secs must be backfilled"
        );
        assert!(
            doc["network"].get("long_held_min_secs").is_some(),
            "long_held_min_secs must be backfilled"
        );
        // 0.8.0 additions (SE run #1636): all five new [network] keys are
        // backfilled with their defaults.
        assert!(
            doc["network"].get("max_relay_reservations").is_some(),
            "max_relay_reservations must be backfilled"
        );
        assert!(
            doc["network"].get("external_addrs").is_some(),
            "external_addrs must be backfilled"
        );
        assert!(
            doc["network"].get("relayed_circuit_idle_secs").is_some(),
            "relayed_circuit_idle_secs must be backfilled"
        );
        assert!(
            doc["network"]
                .get("inbound_handshake_timeout_secs")
                .is_some(),
            "inbound_handshake_timeout_secs must be backfilled"
        );
        assert!(
            doc["network"].get("max_pending_pre_handshake").is_some(),
            "max_pending_pre_handshake must be backfilled"
        );
        // #16 (SE Run #1692 Chunk 3): the three [web] keys backfill too.
        assert!(doc["web"].get("enabled").is_some(), "web.enabled must be backfilled");
        assert!(
            doc["web"].get("listen_addr").is_some(),
            "web.listen_addr must be backfilled"
        );
        assert!(
            doc["web"].get("cors_origins").is_some(),
            "web.cors_origins must be backfilled"
        );
    }

    // ---------- TC-MIG-NAT-001 -----------------------------------------------

    /// relay_enabled is backfilled when missing from existing config.
    #[test]
    fn tc_mig_nat_001_relay_enabled_backfilled() {
        let original_toml = r#"
[daemon]
data_dir = "/tmp/mig-nat-01"
log_level = "info"
pid_file = "/tmp/mig-nat-01/sbd.pid"
[node]
node_type = "homestar"
bootstrap = false
[api]
unix_socket = "/tmp/mig-nat-01/sbd.sock"
[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
dht_refresh_interval_secs = 300
reconnect_initial_delay_secs = 5
reconnect_max_delay_secs = 300
reconnect_interval_secs = 5
"#;
        let (migrated, inserted) = run_migration(original_toml, "0.6.0").expect("ok");
        assert!(
            inserted.iter().any(|k| k.contains("relay_enabled")),
            "relay_enabled must be inserted; got: {:?}",
            inserted
        );
        let doc: DocumentMut = migrated.parse().expect("valid TOML");
        let val = doc["network"]["relay_enabled"]
            .as_bool()
            .expect("should be bool");
        assert!(val, "default relay_enabled must be true");
    }

    // ---------- TC-MIG-NAT-002 -----------------------------------------------

    /// favored_peers is backfilled when missing from existing config.
    #[test]
    fn tc_mig_nat_002_favored_peers_backfilled() {
        let original_toml = r#"
[daemon]
data_dir = "/tmp/mig-nat-02"
log_level = "info"
pid_file = "/tmp/mig-nat-02/sbd.pid"
[node]
node_type = "homestar"
bootstrap = false
[api]
unix_socket = "/tmp/mig-nat-02/sbd.sock"
[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
dht_refresh_interval_secs = 300
reconnect_initial_delay_secs = 5
reconnect_max_delay_secs = 300
reconnect_interval_secs = 5
"#;
        let (migrated, inserted) = run_migration(original_toml, "0.6.0").expect("ok");
        assert!(
            inserted.iter().any(|k| k.contains("favored_peers")),
            "favored_peers must be inserted; got: {:?}",
            inserted
        );
        let doc: DocumentMut = migrated.parse().expect("valid TOML");
        let arr = doc["network"]["favored_peers"]
            .as_array()
            .expect("should be array");
        assert!(arr.is_empty(), "default favored_peers must be empty array");
    }

    // ---------- TC-MIG-NAT-003 -----------------------------------------------

    /// User-set relay_enabled=false is preserved and not reset to default.
    #[test]
    fn tc_mig_nat_003_user_relay_enabled_preserved() {
        let original_toml = r#"
[daemon]
data_dir = "/tmp/mig-nat-03"
log_level = "info"
pid_file = "/tmp/mig-nat-03/sbd.pid"
[node]
node_type = "homestar"
bootstrap = false
[api]
unix_socket = "/tmp/mig-nat-03/sbd.sock"
[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
dht_refresh_interval_secs = 300
reconnect_initial_delay_secs = 5
reconnect_max_delay_secs = 300
reconnect_interval_secs = 5
relay_enabled = false
kad_mode = "auto"
relay_max_reservations = 128
relay_max_circuits = 16
favored_peers = []
re_attest_timeout_secs = 604800
available_default_mbps = 1.0
capacity_probe_interval_secs = 600
capacity_probe_hold_secs = 300
capacity_probe_step = 1.25
capacity_health_window_secs = 30
cap_recompute_window_secs = 30
min_settling_interval_secs = 5
active_defer_secs = 5
reserved_floor = 0
bootstrap_fallback_secs = 30
peer_save_interval_secs = 300
auto_favored_max_share = 0.5
disproportionate_share_threshold = 0.5
keepalive_interval_secs = 60
idle_close_threshold_secs = 300
rotating_slots = 3
rotation_settle_secs = 600
long_held_min_secs = 3600
max_relay_reservations = 3
external_addrs = []
relayed_circuit_idle_secs = 5
inbound_handshake_timeout_secs = 10
max_pending_pre_handshake = 32

[web]
enabled = false
listen_addr = "127.0.0.1:8080"
cors_origins = []

[reputation]
alpha = 0.3
tenure_tau_secs = 600.0
rtt0_ms = 150.0
w_s = 0.5
w_l = 0.3
w_u = 0.2
k_h = 5.0
k_s = 0.5
theta_promote = 0.7
theta_demote = 0.5
t_min_secs = 3600.0
margin_delta = 0.05
grace_period_secs = 30
neutral_prior = 0.35
l_min = 1.0
l_max = 100.0
diversity_cap = 1
"#;
        let (migrated, inserted) = run_migration(original_toml, "0.6.0").expect("ok");
        assert!(
            inserted.is_empty(),
            "no keys should be inserted when all present; got: {:?}",
            inserted
        );
        let doc: DocumentMut = migrated.parse().expect("valid TOML");
        let val = doc["network"]["relay_enabled"]
            .as_bool()
            .expect("should be bool");
        assert!(!val, "user-set relay_enabled=false must be preserved");
        // User-set 60/300 keepalive values must never be overwritten by the
        // new 0.8.0 defaults (20/100).
        assert_eq!(
            doc["network"]["keepalive_interval_secs"].as_integer(),
            Some(60)
        );
        assert_eq!(
            doc["network"]["idle_close_threshold_secs"].as_integer(),
            Some(300)
        );
    }

    // ---------- TC-MIG-NAT-004 -----------------------------------------------

    /// Existing favored_peers list is preserved and not reset to empty.
    #[test]
    fn tc_mig_nat_004_user_favored_peers_preserved() {
        let original_toml = r#"
[daemon]
data_dir = "/tmp/mig-nat-04"
log_level = "info"
pid_file = "/tmp/mig-nat-04/sbd.pid"
[node]
node_type = "homestar"
bootstrap = false
[api]
unix_socket = "/tmp/mig-nat-04/sbd.sock"
[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
dht_refresh_interval_secs = 300
reconnect_initial_delay_secs = 5
reconnect_max_delay_secs = 300
reconnect_interval_secs = 5
relay_enabled = true
kad_mode = "auto"
relay_max_reservations = 128
relay_max_circuits = 16
favored_peers = ["/ip4/10.0.0.1/tcp/4001/p2p/12D3KooWAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"]
re_attest_timeout_secs = 604800
available_default_mbps = 1.0
capacity_probe_interval_secs = 600
capacity_probe_hold_secs = 300
capacity_probe_step = 1.25
capacity_health_window_secs = 30
cap_recompute_window_secs = 30
min_settling_interval_secs = 5
active_defer_secs = 5
reserved_floor = 0
bootstrap_fallback_secs = 30
peer_save_interval_secs = 300
auto_favored_max_share = 0.5
disproportionate_share_threshold = 0.5
keepalive_interval_secs = 60
idle_close_threshold_secs = 300
rotating_slots = 3
rotation_settle_secs = 600
long_held_min_secs = 3600
max_relay_reservations = 3
external_addrs = []
relayed_circuit_idle_secs = 5
inbound_handshake_timeout_secs = 10
max_pending_pre_handshake = 32

[web]
enabled = false
listen_addr = "127.0.0.1:8080"
cors_origins = []

[reputation]
alpha = 0.3
tenure_tau_secs = 600.0
rtt0_ms = 150.0
w_s = 0.5
w_l = 0.3
w_u = 0.2
k_h = 5.0
k_s = 0.5
theta_promote = 0.7
theta_demote = 0.5
t_min_secs = 3600.0
margin_delta = 0.05
grace_period_secs = 30
neutral_prior = 0.35
l_min = 1.0
l_max = 100.0
diversity_cap = 1
"#;
        let (migrated, inserted) = run_migration(original_toml, "0.6.0").expect("ok");
        assert!(
            inserted.is_empty(),
            "no keys should be inserted when all present"
        );
        let doc: DocumentMut = migrated.parse().expect("valid TOML");
        let arr = doc["network"]["favored_peers"]
            .as_array()
            .expect("should be array");
        assert_eq!(
            arr.len(),
            1,
            "existing favored_peers list must be preserved"
        );
    }

    // ---------- TC-MIG-NAT-005 -----------------------------------------------

    /// Both relay_enabled and favored_peers are inserted in a single migration pass.
    #[test]
    fn tc_mig_nat_005_both_nat_fields_inserted_together() {
        let original_toml = minimal_config_toml();
        let (_, inserted) = run_migration(original_toml, "0.6.0").expect("ok");
        let has_relay = inserted.iter().any(|k| k.contains("relay_enabled"));
        let has_favored = inserted.iter().any(|k| k.contains("favored_peers"));
        assert!(has_relay, "relay_enabled must be in inserted keys");
        assert!(has_favored, "favored_peers must be in inserted keys");
    }

    // ---------- TC-MIG-NAT-006 -----------------------------------------------

    /// Migration is idempotent: running twice with NAT fields present inserts nothing.
    #[test]
    fn tc_mig_nat_006_idempotent_with_nat_fields() {
        let dir = tempdir().expect("tmpdir");
        let config_path = dir.path().join("config.toml");
        std::fs::write(&config_path, minimal_config_toml()).expect("write");

        // First pass.
        apply_config_migration(&config_path, "0.6.0").expect("first pass ok");
        // Second pass — must be a no-op.
        let report =
            apply_config_migration_with_report(&config_path, "0.6.0").expect("second pass ok");
        assert!(
            report.inserted_keys.is_empty(),
            "second migration pass must insert nothing; got: {:?}",
            report.inserted_keys
        );
    }

    // ---------- TC-MIG-012 ---------------------------------------------------

    /// Existing key ordering is preserved after migration inserts new keys.
    #[test]
    fn tc_mig_012_existing_key_order_preserved() {
        let original_toml = r#"[daemon]
data_dir = "/tmp/order-test"
log_level = "info"
pid_file = "/tmp/order-test/sbd.pid"

[node]
node_type = "homestar"
bootstrap = false

[api]
unix_socket = "/tmp/order-test/sbd.sock"

[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
max_peers = 50
bootstrap_nodes = []
peer_store_file = "peers.json"
"#;
        let dir = tempdir().expect("tmpdir");
        let config_path = dir.path().join("config.toml");
        std::fs::write(&config_path, original_toml).expect("write");
        apply_config_migration(&config_path, "0.5.0").expect("ok");
        let content = std::fs::read_to_string(&config_path).expect("read");

        // listen_addrs appears before max_peers in the original — must remain so.
        let listen_pos = content
            .find("listen_addrs")
            .expect("listen_addrs must be present");
        let max_peers_pos = content
            .find("max_peers")
            .expect("max_peers must be present");
        assert!(
            listen_pos < max_peers_pos,
            "existing key ordering should be preserved after migration"
        );
    }

    // ---------- TC-111-082 (SE run #1636, issue #111) ----------------------

    /// Legacy 0.7.1 config (all 0.7.1 keys present, user-customized keepalive
    /// 45/225 and max_peers 120, all five 0.8.0 keys absent) migrates to
    /// 0.8.0 inserting exactly the five new [network] keys with defaults,
    /// preserving user values and comments, creating a byte-identical backup,
    /// and inserting nothing on a second pass.
    #[test]
    fn tc_111_082_legacy_071_config_backfills_five_new_network_keys() {
        let original_toml = r#"
# my production node config
[daemon]
data_dir = "/tmp/mig-111-082"
log_level = "info"
pid_file = "/tmp/mig-111-082/sbd.pid"
[node]
node_type = "homestar"
bootstrap = false
[api]
unix_socket = "/tmp/mig-111-082/sbd.sock"
[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 120
peer_store_file = "peers.json"
dht_refresh_interval_secs = 60
reconnect_initial_delay_secs = 5
reconnect_max_delay_secs = 300
reconnect_interval_secs = 5
relay_enabled = true
kad_mode = "server"
relay_max_reservations = 128
relay_max_circuits = 16
favored_peers = []
re_attest_timeout_secs = 604800
available_default_mbps = 1.0
capacity_probe_interval_secs = 600
capacity_probe_hold_secs = 300
capacity_probe_step = 1.25
capacity_health_window_secs = 30
cap_recompute_window_secs = 30
min_settling_interval_secs = 5
active_defer_secs = 5
reserved_floor = 0
bootstrap_fallback_secs = 30
peer_save_interval_secs = 300
auto_favored_max_share = 0.5
disproportionate_share_threshold = 0.5
keepalive_interval_secs = 45
idle_close_threshold_secs = 225
rotating_slots = 3
rotation_settle_secs = 600
long_held_min_secs = 3600

[reputation]
alpha = 0.3
tenure_tau_secs = 600.0
rtt0_ms = 150.0
w_s = 0.5
w_l = 0.3
w_u = 0.2
k_h = 5.0
k_s = 0.5
theta_promote = 0.7
theta_demote = 0.5
t_min_secs = 3600.0
margin_delta = 0.05
grace_period_secs = 30
neutral_prior = 0.35
l_min = 1.0
l_max = 100.0
diversity_cap = 1
"#;
        let dir = tempdir().expect("tmpdir");
        let config_path = dir.path().join("config.toml");
        std::fs::write(&config_path, original_toml).expect("write");

        let report =
            apply_config_migration_with_report(&config_path, "0.8.0").expect("migration ok");

        // Derivation: the file already carries every 0.7.1 optional key, so
        // exactly the five new 0.8.0 [network] keys are inserted.
        // RE-BASELINED for #16 (SE Run #1692 Chunk 3): the new [web]
        // section joins the default document, so the legacy config now
        // backfills 5 network + 3 web = 8 keys.
        let mut sorted = report.inserted_keys.clone();
        sorted.sort();
        assert_eq!(
            sorted,
            vec![
                "network.external_addrs".to_string(),
                "network.inbound_handshake_timeout_secs".to_string(),
                "network.max_pending_pre_handshake".to_string(),
                "network.max_relay_reservations".to_string(),
                "network.relayed_circuit_idle_secs".to_string(),
                "web.cors_origins".to_string(),
                "web.enabled".to_string(),
                "web.listen_addr".to_string(),
            ],
            "the five new 0.8.0 keys plus the three [web] keys must be inserted; got: {:?}",
            report.inserted_keys
        );

        // Backup is byte-identical to the original.
        let backup_path = config_path.with_extension("toml.pre-0.8.0");
        assert!(backup_path.exists(), "backup config.toml.pre-0.8.0 must exist");
        let backup_content = std::fs::read_to_string(&backup_path).expect("read backup");
        assert_eq!(backup_content, original_toml, "backup must match the original byte-for-byte");

        // Inserted defaults are the 0.8.0 defaults.
        let migrated = std::fs::read_to_string(&config_path).expect("read migrated");
        let doc: DocumentMut = migrated.parse().expect("valid TOML");
        // Derivation: 3 / [] / 5 / 10 / 32 are the issue #111 defaults.
        assert_eq!(doc["network"]["max_relay_reservations"].as_integer(), Some(3));
        assert!(doc["network"]["external_addrs"].as_array().unwrap().is_empty());
        assert_eq!(doc["network"]["relayed_circuit_idle_secs"].as_integer(), Some(5));
        assert_eq!(
            doc["network"]["inbound_handshake_timeout_secs"].as_integer(),
            Some(10)
        );
        assert_eq!(doc["network"]["max_pending_pre_handshake"].as_integer(), Some(32));

        // User values and comments survive untouched.
        assert_eq!(doc["network"]["max_peers"].as_integer(), Some(120));
        assert_eq!(doc["network"]["keepalive_interval_secs"].as_integer(), Some(45));
        assert_eq!(doc["network"]["idle_close_threshold_secs"].as_integer(), Some(225));
        assert!(migrated.contains("# my production node config"), "comments must survive");

        // Second pass inserts nothing (idempotent).
        let second =
            apply_config_migration_with_report(&config_path, "0.8.0").expect("second pass ok");
        assert!(
            second.inserted_keys.is_empty(),
            "second pass must insert nothing; got: {:?}",
            second.inserted_keys
        );
    }

    // ---------- TC-111-083 (SE run #1636, issue #111) ----------------------

    /// Minimal config omitting keepalive_interval_secs / idle_close_threshold_secs
    /// (and every other optional key) backfills all 50 optional keys, and the
    /// backfilled keepalive values are the new 0.8.0 NAT-safe defaults
    /// (20 / 100), not the 0.7.1 ones (60 / 300).
    #[test]
    fn tc_111_083_minimal_config_backfills_50_keys_with_nat_safe_keepalive() {
        let dir = tempdir().expect("tmpdir");
        let config_path = dir.path().join("config.toml");
        std::fs::write(&config_path, minimal_config_toml()).expect("write");

        let report =
            apply_config_migration_with_report(&config_path, "0.8.0").expect("migration ok");

        // Derivation: 33 network optional keys (28 from 0.7.1 + the five new
        // issue #111 keys) + 17 reputation tunables = 50. budget_mbps and
        // capacity_min_peers are Option::None and are never serialized.
        // RE-BASELINED for #16 (SE Run #1692 Chunk 3): 50 -> 53 — the
        // [web] section's 3 keys join the backfill (network stays 33).
        assert_eq!(
            report.inserted_keys.len(),
            53,
            "exactly 53 optional keys (33 network + 3 web + 17 reputation) must be backfilled; got: {:?}",
            report.inserted_keys
        );
        let network_inserted = report
            .inserted_keys
            .iter()
            .filter(|k| k.starts_with("network."))
            .count();
        let reputation_inserted = report
            .inserted_keys
            .iter()
            .filter(|k| k.starts_with("reputation."))
            .count();
        let web_inserted = report
            .inserted_keys
            .iter()
            .filter(|k| k.starts_with("web."))
            .count();
        assert_eq!(network_inserted, 33, "33 network keys must be backfilled");
        assert_eq!(web_inserted, 3, "3 web keys must be backfilled");
        assert_eq!(reputation_inserted, 17, "17 reputation keys must be backfilled");

        let content = std::fs::read_to_string(&config_path).expect("read");
        let doc: DocumentMut = content.parse().expect("valid TOML");
        // Derivation: the 0.8.0 NAT-safe defaults — 20 s sits below typical
        // 30-60 s NAT idle timeouts, and 100 = 5 x 20 keeps the #79
        // 5-missed-Pong close ratio.
        assert_eq!(
            doc["network"]["keepalive_interval_secs"].as_integer(),
            Some(20),
            "backfilled keepalive_interval_secs must be the 0.8.0 default 20"
        );
        assert_eq!(
            doc["network"]["idle_close_threshold_secs"].as_integer(),
            Some(100),
            "backfilled idle_close_threshold_secs must be the 0.8.0 default 100"
        );
    }
}
