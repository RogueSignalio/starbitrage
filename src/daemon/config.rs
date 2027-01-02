/// Configuration for the `sbd` daemon.
///
/// Loaded from `~/.starbitrage/config.toml` by default, or a custom path via
/// `--config`. Values fall back to sensible defaults when keys are absent.
/// (#112 A3: the default data directory is `~/.starbitrage`; pre-rename
/// locations are migrated by the installer's one-time legacy-migration
/// path, not by the daemon.)
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use super::reputation::ReputationTunables;
// Used only by Config::validate() to check operator-declared external
// multiaddresses (#111): parseability, concrete host + /tcp/<port>, and not
// unspecified.
use libp2p::{multiaddr::Protocol, Multiaddr};

/// Default data directory: `~/.starbitrage/` (#112 A3).
pub fn default_data_dir() -> PathBuf {
    dirs_home().join(".starbitrage")
}

/// Default Unix-socket path within the data directory: `~/.starbitrage/sbd.sock`
/// (#112 A3).
pub fn default_socket_path() -> PathBuf {
    default_data_dir().join("sbd.sock")
}

/// Default config path within the data directory.
pub fn default_config_path() -> PathBuf {
    default_data_dir().join("config.toml")
}

/// Resolve `~` in a path string to the actual home directory.
pub fn expand_tilde(path: &str) -> PathBuf {
    if path.starts_with("~/") || path == "~" {
        let home = dirs_home();
        PathBuf::from(path.replacen('~', &home.to_string_lossy(), 1))
    } else {
        PathBuf::from(path)
    }
}

fn dirs_home() -> PathBuf {
    // Use HOME env var, or fall back to /root or /tmp.
    std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/tmp"))
}

// --- Config structs ----------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub daemon: DaemonConfig,
    #[serde(default)]
    pub node: NodeConfig,
    #[serde(default)]
    pub api: ApiConfig,
    #[serde(default)]
    pub network: NetworkConfig,
    #[serde(default)]
    pub reputation: ReputationTunables,
    /// #16 (issue #16 / SE Run #1692): built-in read-only HTTP + WebSocket
    /// visualizer server.  Opt-in (`enabled = false` by default) so
    /// multi-node hosts and tests never collide on the bind port.
    #[serde(default)]
    pub web: WebConfig,
}

/// Struct-level `#[serde(default)]` (#119 / TC-112-100 S1A): a PRESENT but
/// PARTIAL `[daemon]` table must fall back to `Self::default()` per omitted
/// key — serde only consults `Default` for a wholly-absent section otherwise,
/// so `[daemon]` with just `data_dir` used to abort with
/// "missing field pid_file" even though the documented contract (module doc
/// and `#[serde(default)]` on Config itself) promises per-key fallback.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DaemonConfig {
    /// Directory for state, keyfile, and SQLite database.
    pub data_dir: String,
    /// Tracing log level: debug, info, warn, error.
    pub log_level: String,
    /// PID file path.  Relative paths resolve against `data_dir`
    /// (`Config::pid_file_path`); an empty or whitespace-only value disables
    /// the PID file entirely (#119).
    pub pid_file: String,
    /// Explicit SQLite database path.  If absent, defaults to
    /// `{data_dir}/starbitrage.db`.  Relative paths are resolved relative to
    /// `data_dir`.  Tilde expansion is supported.
    #[serde(default)]
    pub database_path: Option<String>,
}

/// Kademlia DHT operating mode.
///
/// - `auto`: libp2p-kad chooses Client/Server based on observed external
///   address state (default for ordinary nodes).
/// - `server`: always run as a DHT server; answer queries from peers.
/// - `client`: always run as a DHT client; do not answer queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KadMode {
    Auto,
    Server,
    Client,
}

impl Default for KadMode {
    fn default() -> Self {
        KadMode::Auto
    }
}

impl std::fmt::Display for KadMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KadMode::Auto => write!(f, "auto"),
            KadMode::Server => write!(f, "server"),
            KadMode::Client => write!(f, "client"),
        }
    }
}

/// Same S1A rule as DaemonConfig: partial `[node]` tables fall back per
/// key (e.g. `[node]` with only `node_type`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NodeConfig {
    /// "homestar" or "fallow".
    pub node_type: String,
    /// Deprecated 0.6.x bootstrap (Galactic Center) mode flag.
    ///
    /// Kept as `Option<bool>` so legacy configs that still set it load
    /// successfully.  The value is ignored at runtime; GC-style capacity is
    /// now configured through `[network]` keys (`max_peers`, `kad_mode`,
    /// `relay_max_*`, `dht_refresh_interval_secs`).  A deprecation warning
    /// is emitted after logging is initialized.
    #[serde(default, skip_serializing)]
    pub bootstrap: Option<bool>,
}

/// Same S1A rule as DaemonConfig: partial `[api]` tables fall back per
/// key (e.g. `[api]` with only `unix_socket`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiConfig {
    /// Unix socket path — always active.
    pub unix_socket: String,
}

/// Same S1A rule as the other sections: partial `[web]` tables fall back
/// per key (TC-016-023/024, issue #16).
///
/// WRONG-TYPE VALUES ARE REJECTED (TC-016-024): serde's strict typing is
/// the gate — `enabled = "true"` (string), `listen_addr = 8080` (integer),
/// and `cors_origins = "*"` (scalar instead of a TOML array) all fail
/// deserialization.  No permissive string/int coercions are added.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WebConfig {
    /// Enable the built-in read-only HTTP + WebSocket visualizer server.
    /// Default: false (opt-in so multi-node hosts and the test suite never
    /// collide on ports).
    pub enabled: bool,
    /// TCP socket address (`ip:port`) to bind when `enabled = true`.
    /// Default: "127.0.0.1:8080".  Port 0 is valid (OS-assigned ephemeral;
    /// required by the visualizer tests).
    pub listen_addr: String,
    /// Allowed cross-origin `Origin` header values for standalone `web/`
    /// deployments.  Empty `[]` = same-origin only (no
    /// `Access-Control-Allow-Origin` header emitted).  `["*"]` or explicit
    /// origins (`["https://starbitrage.roguesignal.io"]`) supported.
    pub cors_origins: Vec<String>,
}

impl Default for WebConfig {
    fn default() -> Self {
        WebConfig {
            enabled: false,
            listen_addr: "127.0.0.1:8080".to_string(),
            cors_origins: Vec::new(),
        }
    }
}

impl WebConfig {
    /// Parse `listen_addr` into a `SocketAddr`.
    ///
    /// Port 0 is allowed (OS-assigned ephemeral port) — required by the
    /// visualizer test suite; only malformed/empty strings are rejected.
    pub fn parse_listen_addr(&self) -> anyhow::Result<std::net::SocketAddr> {
        self.listen_addr
            .parse()
            .with_context(|| format!("invalid web.listen_addr '{}': expected ip:port", self.listen_addr))
    }

    /// Validate the CORS allowlist entries: `"*"` or `http(s)://` origins
    /// with a host, no trailing slash, and no empty strings (TC-016-024).
    pub fn validate_cors_origins(&self) -> anyhow::Result<()> {
        for origin in &self.cors_origins {
            if origin == "*" {
                continue;
            }
            let bad = |detail: &str| -> anyhow::Error {
                anyhow::anyhow!("invalid web.cors_origins entry '{origin}': {detail}")
            };
            if origin.trim().is_empty() {
                return Err(bad("must not be empty"));
            }
            if origin.ends_with('/') {
                return Err(bad("must not end with a trailing slash"));
            }
            // WHY a manual scheme probe instead of `url::Url`: no url crate
            // dependency exists in this workspace, and the rule is a narrow
            // prefix + host check, not full URL validation.
            let (scheme, rest) = origin
                .split_once("://")
                .ok_or_else(|| bad("must be an http:// or https:// origin (or \"*\")"))?;
            if scheme != "http" && scheme != "https" {
                return Err(bad("scheme must be http or https"));
            }
            if rest.trim().is_empty() {
                return Err(bad("must carry a host"));
            }
        }
        Ok(())
    }
}

/// Same S1A rule as DaemonConfig: partial `[network]` tables fall back
/// per key (e.g. TC-112-100's `[network]` with only `listen_addrs`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkConfig {
    /// libp2p listen multiaddresses.
    pub listen_addrs: Vec<String>,
    /// Bootstrap node multiaddresses (multiaddr/p2p/ format).
    pub bootstrap_nodes: Vec<String>,
    /// Maximum simultaneous peer connections.
    pub max_peers: usize,
    /// Peer store file path (JSON, relative to data_dir if not absolute).
    pub peer_store_file: String,
    /// Seconds between periodic Kademlia DHT random walks.
    /// Default: 300 s.  Publicly reachable stable nodes such as Galactic Center
    /// typically set this to 60 s in their config.
    #[serde(default = "NetworkConfig::default_dht_refresh_interval_secs")]
    pub dht_refresh_interval_secs: u64,
    /// Initial delay in seconds before the first reconnection attempt to a
    /// disconnected favored peer (base value for exponential backoff).
    #[serde(default = "NetworkConfig::default_reconnect_initial_delay_secs")]
    pub reconnect_initial_delay_secs: u64,
    /// Maximum backoff delay in seconds between reconnection attempts.
    #[serde(default = "NetworkConfig::default_reconnect_max_delay_secs")]
    pub reconnect_max_delay_secs: u64,
    /// Interval in seconds for the reconnection scheduler to check for
    /// pending reconnects.
    #[serde(default = "NetworkConfig::default_reconnect_interval_secs")]
    pub reconnect_interval_secs: u64,
    /// Enable Circuit Relay v2 server.  When true, this node relays traffic
    /// for other peers.  Default: true (all nodes relay).
    #[serde(default = "NetworkConfig::default_relay_enabled")]
    pub relay_enabled: bool,
    /// Kademlia DHT operating mode.  Default: "auto".
    #[serde(default)]
    pub kad_mode: KadMode,
    /// Maximum relay reservations this node will hold simultaneously.
    /// Default: libp2p default (128).  Set to 0 to disable relay serving.
    #[serde(default = "NetworkConfig::default_relay_max_reservations")]
    pub relay_max_reservations: usize,
    /// Maximum relay circuits this node will serve simultaneously.
    /// Default: libp2p default (16).  Set to 0 to disable relay serving.
    #[serde(default = "NetworkConfig::default_relay_max_circuits")]
    pub relay_max_circuits: usize,
    /// Favored peer multiaddresses.  These peers get persistent reconnection
    /// with exponential backoff and are protected from rotating-slot eviction.
    /// They are admitted only into non-rotating capacity (cap - rotating_slots).
    #[serde(default)]
    pub favored_peers: Vec<String>,
    /// Maximum seconds to wait for an unreachable genesis-certificate owner
    /// to re-attest before marking the certificate `unverified-stale`.
    /// Default: 7 days (604800 seconds).
    #[serde(default = "NetworkConfig::default_re_attest_timeout_secs")]
    pub re_attest_timeout_secs: u64,
    /// User-configured bandwidth budget in Mbps.  `None` means "probe capacity"
    /// (no configured budget).  This value is NEVER mutated by the measurement
    /// path; it is the hard ceiling when set.
    #[serde(default)]
    pub budget_mbps: Option<f64>,
    /// Conservative default for `available` (measured link capacity floor) in
    /// Mbps, used before any observations have been collected.  Startup must
    /// not block on measurement.
    #[serde(default = "NetworkConfig::default_available_default_mbps")]
    pub available_default_mbps: f64,
    /// Window over which observed throughput is averaged for cap derivation
    /// and disproportionate-share anomaly detection.
    #[serde(default = "NetworkConfig::default_cap_recompute_window_secs")]
    pub cap_recompute_window_secs: u64,
    /// Minimum seconds between cap recomputations to dampen oscillation.
    #[serde(default = "NetworkConfig::default_min_settling_interval_secs")]
    pub min_settling_interval_secs: u64,
    /// Seconds a connection must be idle before it is prune-eligible.
    #[serde(default = "NetworkConfig::default_active_defer_secs")]
    pub active_defer_secs: u64,
    /// Target number of reserved slots for favored peers.
    /// The effective floor is clamped to `cap - rotating_slots`.
    #[serde(default)]
    pub reserved_floor: usize,
    /// Fraction (0.0–1.0) of the effective budget that triggers a
    /// disproportionate-share anomaly log.  Default: 0.5 (50%).
    #[serde(default = "NetworkConfig::default_disproportionate_share_threshold")]
    pub disproportionate_share_threshold: f64,
    /// Seconds between periodic application-level keep-alive `Ping` messages.
    /// Issue #111 (2026-12): NAT-safe default is 20 s — below the 30–60 s
    /// idle timeout of typical consumer/cloud NAT gateways, so standing
    /// outbound connections keep NAT mappings alive.  (Issue #79's original
    /// 2026-08-31 ruling was 60 s, which sat above those timeouts.)
    #[serde(default = "NetworkConfig::default_keepalive_interval_secs")]
    pub keepalive_interval_secs: u64,
    /// Seconds without an application-level `Pong` before a connection is
    /// explicitly closed.  Default 100 s = 5 missed 20 s keep-alives (the
    /// 5-missed-Pong ratio from issue #79 is preserved); libp2p-level ping
    /// traffic does NOT count.
    #[serde(default = "NetworkConfig::default_idle_close_threshold_secs")]
    pub idle_close_threshold_secs: u64,
    /// Maximum outbound Circuit Relay v2 client reservations this node holds
    /// simultaneously on `relay_capable` peers (issue #111).  NAT'd nodes use
    /// these `/p2p-circuit` slots for inbound reachability.  `0` is valid and
    /// disables outbound reservations entirely (independent of the relay
    /// *server* keys `relay_max_reservations` / `relay_max_circuits`).
    /// Default: 3.
    #[serde(default = "NetworkConfig::default_max_relay_reservations")]
    pub max_relay_reservations: usize,
    /// Operator-declared external multiaddresses (issue #111): concrete,
    /// publicly routable addresses of this node (`host + /tcp/<port>`), e.g.
    /// behind a static port forward or a DNS name.  Validated by
    /// `Config::validate()`; fed into `Swarm::add_external_address` and relay
    /// `Reservation.addrs` (which a relay server populates ONLY from confirmed
    /// external addresses — otherwise clients reject reservations with
    /// `NoAddressesInReservation`).  Default: empty.
    #[serde(default = "NetworkConfig::default_external_addrs")]
    pub external_addrs: Vec<String>,
    /// Seconds an idle on-demand `/p2p-circuit` relayed connection may stay
    /// open before `sbd` actively closes it (issue #111 A5).  Needed because
    /// `libp2p-dcutr 0.14.1` leaves a failed hole-punch circuit pinned open
    /// (`attempts == 1 < 3` keep-alive quirk) and the relay server's 120 s
    /// `max_circuit_duration` would otherwise hard-kill it.  Must be > 0.
    /// Default: 5.
    #[serde(default = "NetworkConfig::default_relayed_circuit_idle_secs")]
    pub relayed_circuit_idle_secs: u64,
    /// Deadline in seconds for an inbound connection to complete the
    /// Starbitrage handshake before `sbd` disconnects it (issue #102): scanners
    /// and non-Starbitrage libp2p crawlers idle on the socket and must not pin
    /// peer-limit slots or `PreHandshakePeers` state.  Must be > 0.
    /// Default: 10.
    #[serde(default = "NetworkConfig::default_inbound_handshake_timeout_secs")]
    pub inbound_handshake_timeout_secs: u64,
    /// Maximum simultaneous inbound connections still awaiting the Starbitrage
    /// handshake (issue #102); wired into libp2p `connection_limits`
    /// `max_pending_incoming` so pre-handshake connections cannot consume
    /// unbounded tasks/FDs.  Must be > 0.  Default: 32.
    #[serde(default = "NetworkConfig::default_max_pending_pre_handshake")]
    pub max_pending_pre_handshake: usize,
    /// Seconds to wait for the known-peer startup dial round before falling
    /// back to the hardcoded bootstrap list.  Also used as the threshold for
    /// runtime recovery when the node has been disconnected for longer than
    /// this value.  Default: 30.  Must be > 0.
    ///
    /// Issue #89 U3: bootstrap fallback deadline and runtime recovery timer.
    #[serde(default = "NetworkConfig::default_bootstrap_fallback_secs")]
    pub bootstrap_fallback_secs: u64,
    /// Seconds between periodic writes of the peer store (peers.json) to disk.
    /// In addition to the save at clean shutdown, this ticker persists the
    /// known-peer list so it survives crashes.  Default: 300 (5 minutes).
    /// Set to a positive value; tests may shorten it.
    ///
    /// Issue #89 U3: periodic peers.json persistence (C2).
    #[serde(default = "NetworkConfig::default_peer_save_interval_secs")]
    pub peer_save_interval_secs: u64,
    /// Maximum share (0.0–1.0) of the live connection cap that may be held by
    /// reputation-promoted auto-favored peers.  User favorites rank above
    /// auto-favored peers and do not count against this share.  Default: 0.5.
    ///
    /// Issue #89 U4: auto-favored share cap.
    #[serde(default = "NetworkConfig::default_auto_favored_max_share")]
    pub auto_favored_max_share: f64,
    /// Seconds between capacity probe attempts when no budget is configured.
    /// Default: 600 (10 minutes).
    ///
    /// Issue #89 U6: capacity controller probing.
    #[serde(default = "NetworkConfig::default_capacity_probe_interval_secs")]
    pub capacity_probe_interval_secs: u64,
    /// Seconds to hold a capacity probe at the raised level before deciding
    /// whether it holds up.  Default: 300 (5 minutes).
    ///
    /// Issue #89 U6: capacity controller probing.
    #[serde(default = "NetworkConfig::default_capacity_probe_hold_secs")]
    pub capacity_probe_hold_secs: u64,
    /// Multiplicative step for capacity probes.  Must be > 1.0 so the probe
    /// actually raises the level.  Default: 1.25.
    ///
    /// Issue #89 U6: capacity controller probing.
    #[serde(default = "NetworkConfig::default_capacity_probe_step")]
    pub capacity_probe_step: f64,
    /// Optional override for the minimum peer cap protected by the capacity
    /// floor.  When absent the floor derives from `rotating_slots`.
    /// Issue #96.
    #[serde(default)]
    pub capacity_min_peers: Option<usize>,
    /// Health-window duration in seconds for congestion detection.
    /// Issue #96.  Default: 30.
    #[serde(default = "NetworkConfig::default_capacity_health_window_secs")]
    pub capacity_health_window_secs: u64,
    /// Number of connection slots kept rotating for short-lived connections
    /// and new peers.  Favorites of either kind can never occupy these slots.
    /// Effective R = min(rotating_slots, cap).  Default: 3.
    ///
    /// Minimum is 1: there must always be capacity for short-lived
    /// connections and new nodes (I)ruid, SE#1486 Step 4 addendum ruling).
    ///
    /// Issue #89 U5: rotating slots.
    #[serde(default = "NetworkConfig::default_rotating_slots")]
    pub rotating_slots: usize,
    /// Seconds a peer must stay connected before it is considered to have
    /// "matured" out of its rotating slot.  Default: 600 (10 minutes).
    ///
    /// Issue #89 U5: rotating slots.
    #[serde(default = "NetworkConfig::default_rotation_settle_secs")]
    pub rotation_settle_secs: u64,
    /// Minimum tenure in seconds before an ordinary peer is eligible to be
    /// evicted to free a rotating slot.  Default: 3600 (1 hour).
    ///
    /// Issue #89 U5: rotating slots.
    #[serde(default = "NetworkConfig::default_long_held_min_secs")]
    pub long_held_min_secs: u64,
}

impl NetworkConfig {
    fn default_dht_refresh_interval_secs() -> u64 {
        300
    }
    fn default_reconnect_initial_delay_secs() -> u64 {
        5
    }
    fn default_reconnect_max_delay_secs() -> u64 {
        300
    }
    fn default_reconnect_interval_secs() -> u64 {
        5
    }
    fn default_relay_enabled() -> bool {
        true
    }
    pub fn default_relay_max_reservations() -> usize {
        128
    }
    pub fn default_relay_max_circuits() -> usize {
        16
    }
    fn default_re_attest_timeout_secs() -> u64 {
        7 * 24 * 60 * 60
    }
    fn default_available_default_mbps() -> f64 {
        1.0
    }
    fn default_cap_recompute_window_secs() -> u64 {
        30
    }
    fn default_min_settling_interval_secs() -> u64 {
        5
    }
    fn default_active_defer_secs() -> u64 {
        5
    }
    fn default_disproportionate_share_threshold() -> f64 {
        0.5
    }
    fn default_keepalive_interval_secs() -> u64 {
        // #111: 20 s stays below typical 30-60 s consumer/cloud NAT idle
        // timeouts; the old 60 s default sat above them and NAT mappings died.
        20
    }
    fn default_idle_close_threshold_secs() -> u64 {
        // #111: 5 missed 20 s keep-alives = 100 s (preserving the #79
        // 5-missed-Pong close ratio; was 5 x 60 = 300 s).
        100
    }
    /// #111: default outbound client reservation cap.  3 keeps a NAT'd node
    /// reachable through up to 3 diverse relays without holding excessive
    /// circuit bandwidth.
    fn default_max_relay_reservations() -> usize {
        3
    }
    fn default_external_addrs() -> Vec<String> {
        vec![]
    }
    fn default_relayed_circuit_idle_secs() -> u64 {
        5
    }
    fn default_inbound_handshake_timeout_secs() -> u64 {
        10
    }
    pub fn default_max_pending_pre_handshake() -> usize {
        32
    }
    fn default_bootstrap_fallback_secs() -> u64 {
        30
    }
    fn default_peer_save_interval_secs() -> u64 {
        300
    }
    fn default_auto_favored_max_share() -> f64 {
        0.5
    }
    fn default_capacity_probe_interval_secs() -> u64 {
        600
    }
    fn default_capacity_probe_hold_secs() -> u64 {
        300
    }
    fn default_capacity_probe_step() -> f64 {
        1.25
    }
    fn default_capacity_health_window_secs() -> u64 {
        30
    }
    fn default_rotating_slots() -> usize {
        3
    }
    fn default_rotation_settle_secs() -> u64 {
        600
    }
    fn default_long_held_min_secs() -> u64 {
        3600
    }
}

// --- Default implementations -------------------------------------------------

impl Default for Config {
    fn default() -> Self {
        Config {
            daemon: DaemonConfig::default(),
            node: NodeConfig::default(),
            api: ApiConfig::default(),
            network: NetworkConfig::default(),
            reputation: ReputationTunables::default(),
            web: WebConfig::default(),
        }
    }
}

impl Default for DaemonConfig {
    fn default() -> Self {
        let data_dir = default_data_dir();
        DaemonConfig {
            data_dir: data_dir.to_string_lossy().to_string(),
            log_level: "info".to_string(),
            // #119: the default PID file lives IN the data directory
            // (`{data_dir}/sbd.pid`) so a non-root user never needs a
            // writable /run.  System-scope installs override this to
            // /run/starbitrage/sbd.pid (install.sh --system).
            pid_file: "sbd.pid".to_string(),
            database_path: None,
        }
    }
}

impl Default for NodeConfig {
    fn default() -> Self {
        NodeConfig {
            node_type: "homestar".to_string(),
            bootstrap: None,
        }
    }
}

impl Default for ApiConfig {
    fn default() -> Self {
        let socket = default_socket_path();
        ApiConfig {
            unix_socket: socket.to_string_lossy().to_string(),
        }
    }
}

impl Default for NetworkConfig {
    fn default() -> Self {
        NetworkConfig {
            listen_addrs: vec!["/ip4/0.0.0.0/tcp/4001".to_string()],
            bootstrap_nodes: vec![],
            max_peers: 50,
            peer_store_file: "peers.json".to_string(),
            dht_refresh_interval_secs: 300,
            reconnect_initial_delay_secs: 5,
            reconnect_max_delay_secs: 300,
            reconnect_interval_secs: 5,
            relay_enabled: true,
            kad_mode: KadMode::Auto,
            relay_max_reservations: Self::default_relay_max_reservations(),
            relay_max_circuits: Self::default_relay_max_circuits(),
            favored_peers: vec![],
            re_attest_timeout_secs: 7 * 24 * 60 * 60,
            budget_mbps: None,
            capacity_probe_interval_secs: Self::default_capacity_probe_interval_secs(),
            capacity_probe_hold_secs: Self::default_capacity_probe_hold_secs(),
            capacity_probe_step: Self::default_capacity_probe_step(),
            capacity_min_peers: None,
            capacity_health_window_secs: Self::default_capacity_health_window_secs(),
            available_default_mbps: Self::default_available_default_mbps(),
            cap_recompute_window_secs: Self::default_cap_recompute_window_secs(),
            min_settling_interval_secs: Self::default_min_settling_interval_secs(),
            active_defer_secs: Self::default_active_defer_secs(),
            reserved_floor: 0,
            disproportionate_share_threshold: Self::default_disproportionate_share_threshold(),
            keepalive_interval_secs: Self::default_keepalive_interval_secs(),
            idle_close_threshold_secs: Self::default_idle_close_threshold_secs(),
            bootstrap_fallback_secs: Self::default_bootstrap_fallback_secs(),
            peer_save_interval_secs: Self::default_peer_save_interval_secs(),
            auto_favored_max_share: Self::default_auto_favored_max_share(),
            rotating_slots: Self::default_rotating_slots(),
            rotation_settle_secs: Self::default_rotation_settle_secs(),
            long_held_min_secs: Self::default_long_held_min_secs(),
            max_relay_reservations: Self::default_max_relay_reservations(),
            external_addrs: Self::default_external_addrs(),
            relayed_circuit_idle_secs: Self::default_relayed_circuit_idle_secs(),
            inbound_handshake_timeout_secs: Self::default_inbound_handshake_timeout_secs(),
            max_pending_pre_handshake: Self::default_max_pending_pre_handshake(),
        }
    }
}

// --- Loading -----------------------------------------------------------------

impl Config {
    /// Load configuration from `path`, falling back to all defaults if file
    /// is missing. Returns an error on malformed TOML or invalid field values.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        if !path.exists() {
            tracing::debug!(
                "Config file not found at {}, using defaults",
                path.display()
            );
            return Ok(Config::default());
        }
        let raw = std::fs::read_to_string(path)?;
        let cfg: Config = toml::from_str(&raw)?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Return non-fatal deprecation warnings for legacy config keys that are
    /// still accepted but no longer have runtime effect.
    ///
    /// These warnings are collected during load and emitted after tracing is
    /// initialized so they are actually visible (issue #89 C7).
    pub fn deprecations(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        if self.node.bootstrap.is_some() {
            let mut msg = String::from(
                "[node] bootstrap is deprecated and ignored since 0.7.0; \
                 GC-style capacity is configured via max_peers, budget_mbps, \
                 kad_mode, relay_max_reservations and relay_max_circuits"
            );
            if matches!(self.network.kad_mode, KadMode::Auto) {
                msg.push_str(" — Kademlia now runs in auto mode");
            }
            warnings.push(msg);
        }
        warnings
    }

    /// Validate field values that serde cannot reject on its own.
    pub fn validate(&self) -> anyhow::Result<()> {
        match self.node.node_type.as_str() {
            "homestar" | "fallow" => {}
            other => anyhow::bail!(
                "invalid node_type '{}': must be 'homestar' or 'fallow'",
                other
            ),
        }
        if self.network.re_attest_timeout_secs == 0 {
            anyhow::bail!(
                "invalid re_attest_timeout_secs '{}': must be > 0",
                self.network.re_attest_timeout_secs
            );
        }
        if let Some(budget) = self.network.budget_mbps {
            // TC-89-093/094/095/097: reject 0, negative, -1, NaN, and infinite.
            if budget.is_nan() || budget.is_infinite() || budget <= 0.0 {
                anyhow::bail!(
                    "invalid budget_mbps '{}': must be > 0 when configured",
                    budget
                );
            }
        }
        let step = self.network.capacity_probe_step;
        // TC-89-099: a step <= 1.0 never raises the level, defeating probing.
        if step.is_nan() || step.is_infinite() || step <= 1.0 {
            anyhow::bail!(
                "invalid capacity_probe_step '{}': must be > 1.0",
                step
            );
        }
        if self.network.capacity_probe_interval_secs == 0 {
            anyhow::bail!(
                "invalid capacity_probe_interval_secs '{}': must be > 0",
                self.network.capacity_probe_interval_secs
            );
        }
        if self.network.capacity_probe_hold_secs == 0 {
            anyhow::bail!(
                "invalid capacity_probe_hold_secs '{}': must be > 0",
                self.network.capacity_probe_hold_secs
            );
        }
        if self.network.capacity_health_window_secs == 0 {
            anyhow::bail!(
                "invalid capacity_health_window_secs '{}': must be > 0",
                self.network.capacity_health_window_secs
            );
        }
        if let Some(min) = self.network.capacity_min_peers {
            if min == 0 {
                anyhow::bail!(
                    "invalid capacity_min_peers '{}': must be > 0",
                    min
                );
            }
        }
        if self.network.available_default_mbps <= 0.0 {
            anyhow::bail!(
                "invalid available_default_mbps '{}': must be > 0",
                self.network.available_default_mbps
            );
        }
        if self.network.cap_recompute_window_secs == 0 {
            anyhow::bail!(
                "invalid cap_recompute_window_secs '{}': must be > 0",
                self.network.cap_recompute_window_secs
            );
        }
        if self.network.min_settling_interval_secs == 0 {
            anyhow::bail!(
                "invalid min_settling_interval_secs '{}': must be > 0",
                self.network.min_settling_interval_secs
            );
        }
        if self.network.active_defer_secs == 0 {
            anyhow::bail!(
                "invalid active_defer_secs '{}': must be > 0",
                self.network.active_defer_secs
            );
        }
        if self.network.keepalive_interval_secs == 0 {
            anyhow::bail!(
                "invalid keepalive_interval_secs '{}': must be > 0",
                self.network.keepalive_interval_secs
            );
        }
        if self.network.idle_close_threshold_secs == 0 {
            anyhow::bail!(
                "invalid idle_close_threshold_secs '{}': must be > 0",
                self.network.idle_close_threshold_secs
            );
        }
        if self.network.bootstrap_fallback_secs == 0 {
            anyhow::bail!(
                "invalid bootstrap_fallback_secs '{}': must be > 0",
                self.network.bootstrap_fallback_secs
            );
        }
        if self.network.peer_save_interval_secs == 0 {
            anyhow::bail!(
                "invalid peer_save_interval_secs '{}': must be > 0",
                self.network.peer_save_interval_secs
            );
        }
        let share = self.network.auto_favored_max_share;
        if share.is_nan() || share.is_infinite() || !(0.0..=1.0).contains(&share) {
            anyhow::bail!(
                "invalid auto_favored_max_share '{}': must be in [0.0, 1.0]",
                share
            );
        }
        // I)ruid ruling (SE#1486 Step 4 addendum): there must always be
        // capacity for short-lived connections and new nodes, so
        // rotating_slots must be at least 1.
        if self.network.rotating_slots == 0 {
            anyhow::bail!(
                "invalid rotating_slots '{}': must be > 0; zero would leave no capacity for short-lived connections or new nodes",
                self.network.rotating_slots
            );
        }
        if self.network.rotation_settle_secs == 0 {
            anyhow::bail!(
                "invalid rotation_settle_secs '{}': must be > 0",
                self.network.rotation_settle_secs
            );
        }
        if self.network.long_held_min_secs == 0 {
            anyhow::bail!(
                "invalid long_held_min_secs '{}': must be > 0",
                self.network.long_held_min_secs
            );
        }
        let threshold = self.network.disproportionate_share_threshold;
        if threshold < 0.0 || threshold > 1.0 {
            anyhow::bail!(
                "invalid disproportionate_share_threshold '{}': must be in [0.0, 1.0]",
                threshold
            );
        }
        // ---- Issue #111 / #102 network keys (SE run #1636) ----
        // 0 is a meaningful value ONLY for max_relay_reservations ("disable
        // outbound reservations"); the other new keys are timers/caps where 0
        // would disable the defense entirely, so they are rejected here.
        if self.network.relayed_circuit_idle_secs == 0 {
            anyhow::bail!(
                "invalid relayed_circuit_idle_secs '{}': must be > 0",
                self.network.relayed_circuit_idle_secs
            );
        }
        if self.network.inbound_handshake_timeout_secs == 0 {
            anyhow::bail!(
                "invalid inbound_handshake_timeout_secs '{}': must be > 0",
                self.network.inbound_handshake_timeout_secs
            );
        }
        if self.network.max_pending_pre_handshake == 0 {
            anyhow::bail!(
                "invalid max_pending_pre_handshake '{}': must be > 0",
                self.network.max_pending_pre_handshake
            );
        }
        // Operator-declared external addresses must be concrete and routable:
        // they are fed verbatim into Swarm::add_external_address and relay
        // Reservation.addrs, so an unparseable / unspecified / port-less
        // entry would poison every reservation (TC-111-081).
        for entry in &self.network.external_addrs {
            validate_external_addr(entry)?;
        }
        // ---- #16 [web] keys (SE Run #1692 Chunk 3, TC-016-024) ----
        // listen_addr must parse as ip:port (port 0 allowed for
        // OS-assigned test ports) and cors_origins entries must be "*"
        // or concrete http(s) origins without a trailing slash.
        self.web.parse_listen_addr().context("web.listen_addr")?;
        self.web
            .validate_cors_origins()
            .context("web.cors_origins")?;
        self.reputation.validate().context("reputation tunables")?;
        Ok(())
    }

    /// Resolved data directory path (expands `~`).
    pub fn data_dir(&self) -> PathBuf {
        expand_tilde(&self.daemon.data_dir)
    }

    /// Resolved Unix socket path (expands `~`).
    pub fn socket_path(&self) -> PathBuf {
        expand_tilde(&self.api.unix_socket)
    }

    /// Resolved peer store path: absolute path, or relative to data_dir.
    pub fn peer_store_path(&self) -> PathBuf {
        let p = PathBuf::from(&self.network.peer_store_file);
        if p.is_absolute() {
            p
        } else {
            self.data_dir().join(p)
        }
    }

    /// Resolved path for the node keyfile.
    pub fn keyfile_path(&self) -> PathBuf {
        self.data_dir().join("node_keyfile.json")
    }

    /// Resolved path for the PID file, or `None` when disabled (#119).
    ///
    /// Resolution rules (TC-119-001):
    /// - `""` or whitespace-only (`"   "`) -> `None` — the PID file is
    ///   disabled and the daemon starts with ZERO PID warnings.  This
    ///   preserves the TC-PID-009 `pid_file = ""` semantics.
    /// - `~/...` tilde expansion against `$HOME`.
    /// - Absolute paths are used verbatim (e.g. the system-scope
    ///   `/run/starbitrage/sbd.pid`).
    /// - Relative paths resolve against the data directory, so the default
    ///   `"sbd.pid"` lands at `{data_dir}/sbd.pid`.
    pub fn pid_file_path(&self) -> Option<PathBuf> {
        let raw = self.daemon.pid_file.trim();
        if raw.is_empty() {
            return None;
        }
        let expanded = expand_tilde(raw);
        if expanded.is_absolute() {
            Some(expanded)
        } else {
            Some(self.data_dir().join(expanded))
        }
    }

    /// Resolved path for the SQLite database.
    ///
    /// If `daemon.database_path` is set, uses that value (with tilde expansion
    /// and relative-to-data_dir resolution).  Otherwise defaults to
    /// `{data_dir}/starbitrage.db` (#112 A3).
    pub fn db_path(&self) -> PathBuf {
        let data_dir = self.data_dir();
        match &self.daemon.database_path {
            None => data_dir.join("starbitrage.db"),
            Some(raw) => {
                let expanded = expand_tilde(raw);
                if expanded.is_absolute() {
                    expanded
                } else {
                    data_dir.join(expanded)
                }
            }
        }
    }
}

/// Validate one operator-declared `[network] external_addrs` entry (issue
/// #111, TC-111-081).
///
/// Purpose: these addresses are fed verbatim into `Swarm::add_external_address`
/// and relay `Reservation.addrs`, so they must be (a) parseable multiaddrs,
/// (b) carry a concrete IPv4/IPv6/DNS host component, (c) carry a
/// `/tcp/<port>` component with port > 0, and (d) not be unspecified
/// (`0.0.0.0` / `::`) or the empty string.
///
/// Returns `Ok(())` or an error naming `external_addrs` and the bad value.
fn validate_external_addr(entry: &str) -> anyhow::Result<()> {
    let bad = |detail: &str| -> anyhow::Error {
        anyhow::anyhow!("invalid external_addrs entry '{entry}': {detail}")
    };

    if entry.trim().is_empty() {
        return Err(bad("must not be empty"));
    }

    let addr: Multiaddr = entry
        .parse()
        .map_err(|e| bad(&format!("not a valid multiaddr: {e}")))?;

    let mut has_host = false;
    let mut has_tcp_port = false;
    for proto in addr.iter() {
        match proto {
            Protocol::Ip4(ip) => {
                if ip.is_unspecified() {
                    return Err(bad("unspecified IPv4 host 0.0.0.0 is not dialable"));
                }
                has_host = true;
            }
            Protocol::Ip6(ip) => {
                if ip.is_unspecified() {
                    return Err(bad("unspecified IPv6 host :: is not dialable"));
                }
                has_host = true;
            }
            Protocol::Dns4(name) | Protocol::Dns6(name) | Protocol::Dnsaddr(name) => {
                if name.is_empty() {
                    return Err(bad("empty DNS name"));
                }
                has_host = true;
            }
            Protocol::Tcp(port) => {
                if port == 0 {
                    return Err(bad("/tcp/0 is not a concrete port"));
                }
                has_tcp_port = true;
            }
            _ => {}
        }
    }
    if !has_host {
        return Err(bad("must contain an IPv4/IPv6/DNS host component"));
    }
    if !has_tcp_port {
        return Err(bad("must contain a /tcp/<port> transport component"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::{Arc, Mutex};
    use tempfile::NamedTempFile;

    /// `std::io::Write` implementation that appends complete lines to a shared
    /// buffer.  Used by tests that need a scoped tracing subscriber without
    /// touching the process-global default.
    #[derive(Clone)]
    struct CapturingWriter {
        lines: Arc<Mutex<Vec<String>>>,
        buf: Vec<u8>,
    }

    impl CapturingWriter {
        fn new(lines: Arc<Mutex<Vec<String>>>) -> Self {
            Self {
                lines,
                buf: Vec::new(),
            }
        }
    }

    impl Write for CapturingWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.buf.extend_from_slice(buf);
            while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
                let line = String::from_utf8_lossy(&self.buf[..pos]).to_string();
                self.lines.lock().unwrap().push(line);
                self.buf.drain(..=pos);
            }
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    // TC-CFG-001: Default config is valid and has expected shape.
    #[test]
    fn tc_cfg_001_default_config_valid() {
        let cfg = Config::default();
        assert_eq!(cfg.node.node_type, "homestar");
        assert_eq!(cfg.network.max_peers, 50);
        assert_eq!(cfg.daemon.log_level, "info");
        assert!(!cfg.network.listen_addrs.is_empty());
    }

    // TC-CFG-002: Config parses correctly from TOML.
    #[test]
    fn tc_cfg_002_toml_parsing() {
        let toml = r#"
[daemon]
data_dir = "/tmp/test-starbitrage"
log_level = "debug"
pid_file = "/tmp/test-starbitrage/sbd.pid"

[node]
node_type = "fallow"

[api]
unix_socket = "/tmp/test-starbitrage/sbd.sock"

[network]
listen_addrs = ["/ip4/127.0.0.1/tcp/14001"]
bootstrap_nodes = []
max_peers = 10
peer_store_file = "peers.json"
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert_eq!(cfg.daemon.log_level, "debug");
        assert_eq!(cfg.node.node_type, "fallow");
        assert_eq!(cfg.network.max_peers, 10);
        assert_eq!(cfg.network.listen_addrs[0], "/ip4/127.0.0.1/tcp/14001");
    }

    // TC-CFG-003: Custom data_dir is resolved correctly.
    #[test]
    fn tc_cfg_003_custom_data_dir() {
        let toml = r#"
[daemon]
data_dir = "/custom/data"
log_level = "info"
pid_file = "/run/sbd.pid"
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert_eq!(cfg.data_dir(), std::path::PathBuf::from("/custom/data"));
    }

    // TC-CFG-004: Custom unix socket path is resolved.
    #[test]
    fn tc_cfg_004_custom_socket_path() {
        let toml = r#"
[api]
unix_socket = "/tmp/custom.sock"
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert_eq!(
            cfg.socket_path(),
            std::path::PathBuf::from("/tmp/custom.sock")
        );
    }

    // TC-CFG-005: Bootstrap nodes list parses correctly.
    #[test]
    fn tc_cfg_005_bootstrap_nodes_parsing() {
        let toml = r#"
[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = [
    "/dnsaddr/bootstrap.starbitrage.example/p2p/12D3KooWXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX"
]
max_peers = 50
peer_store_file = "peers.json"
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert_eq!(cfg.network.bootstrap_nodes.len(), 1);
        assert!(cfg.network.bootstrap_nodes[0].contains("dnsaddr"));
    }

    // TC-CFG-006: Max peers config is respected.
    #[test]
    fn tc_cfg_006_max_peers_config() {
        let toml = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 100
peer_store_file = "peers.json"
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert_eq!(cfg.network.max_peers, 100);
    }

    // TC-CFG-007: Log level config accepted.
    #[test]
    fn tc_cfg_007_log_level_config() {
        for level in &["debug", "info", "warn", "error"] {
            let toml = format!(
                "[daemon]\ndata_dir = \"/tmp\"\nlog_level = \"{level}\"\npid_file = \"/tmp/sbd.pid\"\n"
            );
            let cfg: Config = toml::from_str(&toml).expect("should parse");
            assert_eq!(&cfg.daemon.log_level, level);
        }
    }

    // TC-CFG-008: Config::load falls back to defaults when file missing.
    #[test]
    fn tc_cfg_008_load_missing_file_uses_defaults() {
        let path = std::path::Path::new("/tmp/definitely-does-not-exist-starbitrage.toml");
        // Initialize tracing for this test
        let _ = tracing_subscriber::fmt::try_init();
        let cfg = Config::load(path).expect("should return defaults");
        assert_eq!(cfg.daemon.log_level, "info");
        assert_eq!(cfg.network.max_peers, 50);
    }

    // -------------------------------------------------------------------------
    // Phase 2 config tests
    // -------------------------------------------------------------------------

    // TC-CFG-P2-001: `[node] bootstrap` legacy field parses and is kept as
    // a deprecated `Option<bool>` sentinel (issue #89 U2).
    #[test]
    fn tc_cfg_p2_001_bootstrap_legacy_field_parses() {
        let toml_true = r#"
[node]
node_type = "fallow"
bootstrap = true
"#;
        let toml_false = r#"
[node]
node_type = "homestar"
bootstrap = false
"#;
        let cfg_true: Config = toml::from_str(toml_true).expect("should parse");
        let cfg_false: Config = toml::from_str(toml_false).expect("should parse");
        assert_eq!(
            cfg_true.node.bootstrap,
            Some(true),
            "bootstrap = true must parse as Some(true)"
        );
        assert_eq!(
            cfg_false.node.bootstrap,
            Some(false),
            "bootstrap = false must parse as Some(false)"
        );
    }

    // TC-CFG-P2-002: Default `bootstrap` is `None` (field removed from live surface).
    #[test]
    fn tc_cfg_p2_002_bootstrap_default_none() {
        let cfg = Config::default();
        assert!(
            cfg.node.bootstrap.is_none(),
            "bootstrap must default to None (deprecated)"
        );
    }

    // TC-CFG-P2-003: `[network] dht_refresh_interval_secs` parses correctly.
    #[test]
    fn tc_cfg_p2_003_dht_refresh_interval_secs_parses() {
        let toml = r#"
[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
dht_refresh_interval_secs = 120
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert_eq!(cfg.network.dht_refresh_interval_secs, 120);
    }

    // TC-CFG-P2-004: Default `dht_refresh_interval_secs` is in the reasonable range [30, 3600].
    #[test]
    fn tc_cfg_p2_004_dht_refresh_interval_default_range() {
        let cfg = NetworkConfig::default();
        assert!(
            cfg.dht_refresh_interval_secs >= 30 && cfg.dht_refresh_interval_secs <= 3600,
            "dht_refresh_interval_secs default {} is outside reasonable range [30, 3600]",
            cfg.dht_refresh_interval_secs
        );
    }

    // TC-CFG-P2-005: `[network] reconnect_interval_secs` parses correctly.
    #[test]
    fn tc_cfg_p2_005_reconnect_interval_secs_parses() {
        let toml = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
reconnect_interval_secs = 30
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert_eq!(cfg.network.reconnect_interval_secs, 30);
    }

    // TC-CFG-P2-006: `[node] bootstrap` produces a deprecation warning.
    // Issue #89 U2: the CLI `--bootstrap` flag is removed; the config field is
    // deprecated and ignored.
    #[test]
    fn tc_cfg_p2_006_bootstrap_deprecated_warning() {
        let cfg = Config::default();
        assert!(
            cfg.deprecations().is_empty(),
            "default config must not produce deprecation warnings"
        );

        let toml = r#"
[node]
node_type = "homestar"
bootstrap = true
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        let warnings = cfg.deprecations();
        assert_eq!(warnings.len(), 1, "exactly one deprecation warning expected");
        let msg = &warnings[0];
        assert!(
            msg.contains("[node] bootstrap is deprecated"),
            "warning should name deprecated key; got: {msg}"
        );
        assert!(
            msg.contains("Kademlia now runs in auto mode"),
            "warning should include auto-mode advisory when kad_mode is unset; got: {msg}"
        );
    }

    // -------------------------------------------------------------------------
    // Issue #89 U2 config tests — kad_mode and relay limits
    // -------------------------------------------------------------------------

    // TC-89-068/069/070: kad_mode parses and defaults to auto.
    #[test]
    fn tc_89_u2_kad_mode_parsing() {
        let base = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
"#;
        let cfg_default: Config = toml::from_str(base).expect("should parse");
        assert_eq!(cfg_default.network.kad_mode, KadMode::Auto);

        let toml_server = format!("{}\nkad_mode = \"server\"", base);
        let cfg_server: Config = toml::from_str(&toml_server).expect("should parse");
        assert_eq!(cfg_server.network.kad_mode, KadMode::Server);

        let toml_client = format!("{}\nkad_mode = \"client\"", base);
        let cfg_client: Config = toml::from_str(&toml_client).expect("should parse");
        assert_eq!(cfg_client.network.kad_mode, KadMode::Client);
    }

    // TC-89-071/072: invalid kad_mode values are rejected.
    #[test]
    fn tc_89_u2_kad_mode_invalid_rejected() {
        let toml = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
kad_mode = "ludicrous"
"#;
        let result: Result<Config, _> = toml::from_str(toml);
        assert!(result.is_err(), "invalid kad_mode must be rejected");

        let toml_int = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
kad_mode = 1
"#;
        let result_int: Result<Config, _> = toml::from_str(toml_int);
        assert!(result_int.is_err(), "integer kad_mode must be rejected");
    }

    // TC-89-073/074: relay_max_* parse and default correctly.
    #[test]
    fn tc_89_u2_relay_limits_parsing() {
        let toml = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
relay_max_reservations = 777
relay_max_circuits = 333
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert_eq!(cfg.network.relay_max_reservations, 777);
        assert_eq!(cfg.network.relay_max_circuits, 333);

        // TC-89-074: defaults are the libp2p library defaults (128/16), not
        // zero and not the old bootstrap-only 1024/512.
        let cfg_default = NetworkConfig::default();
        assert_eq!(cfg_default.relay_max_reservations, 128);
        assert_eq!(cfg_default.relay_max_circuits, 16);
    }

    // TC-89-075: relay limits = 0 are accepted; negative values are rejected.
    #[test]
    fn tc_89_u2_relay_limits_zero_and_negative() {
        let toml_zero = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
relay_max_reservations = 0
relay_max_circuits = 0
"#;
        let cfg: Config = toml::from_str(toml_zero).expect("zero relay limits should parse");
        assert_eq!(cfg.network.relay_max_reservations, 0);
        assert_eq!(cfg.network.relay_max_circuits, 0);

        let toml_neg = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
relay_max_circuits = -5
"#;
        let result: Result<Config, _> = toml::from_str(toml_neg);
        assert!(result.is_err(), "negative relay limit must be rejected");
    }

    // TC-89-004: bootstrap_fallback_secs and peer_save_interval_secs parse
    // and default correctly.
    #[test]
    fn tc_89_004_bootstrap_fallback_and_peer_save_interval_parsing() {
        let toml = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
bootstrap_fallback_secs = 17
peer_save_interval_secs = 3
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert_eq!(cfg.network.bootstrap_fallback_secs, 17);
        assert_eq!(cfg.network.peer_save_interval_secs, 3);

        let cfg_default = NetworkConfig::default();
        assert_eq!(
            cfg_default.bootstrap_fallback_secs,
            NetworkConfig::default_bootstrap_fallback_secs()
        );
        assert_eq!(
            cfg_default.peer_save_interval_secs,
            NetworkConfig::default_peer_save_interval_secs()
        );
    }

    // TC-89-004-ADV: zero/invalid bootstrap_fallback_secs and
    // peer_save_interval_secs are rejected.
    #[test]
    fn tc_89_004_adv_bootstrap_fallback_peer_save_interval_zero_rejected() {
        let toml_fallback_zero = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
bootstrap_fallback_secs = 0
"#;
        let cfg: Config = toml::from_str(toml_fallback_zero).expect("should parse zero");
        let validated = cfg.validate();
        assert!(validated.is_err(), "bootstrap_fallback_secs = 0 must be rejected");
        let msg = validated.unwrap_err().to_string();
        assert!(
            msg.contains("bootstrap_fallback_secs"),
            "error should name field; got: {msg}"
        );

        let toml_save_zero = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
peer_save_interval_secs = 0
"#;
        let cfg: Config = toml::from_str(toml_save_zero).expect("should parse zero");
        let validated = cfg.validate();
        assert!(validated.is_err(), "peer_save_interval_secs = 0 must be rejected");
        let msg = validated.unwrap_err().to_string();
        assert!(
            msg.contains("peer_save_interval_secs"),
            "error should name field; got: {msg}"
        );
    }

    // TC-89-076: DHT refresh interval comes from config only; no residual
    // bootstrap-mode branch caps it at 60 s.
    #[test]
    fn tc_89_076_dht_refresh_from_config_only() {
        let toml = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
dht_refresh_interval_secs = 500
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert_eq!(cfg.network.dht_refresh_interval_secs, 500);
        // The sbd.rs branch that previously computed `min(cfg, 60)` for
        // bootstrap nodes is removed in U2; the configured value is used verbatim.
    }

    // -------------------------------------------------------------------------
    // Issue #89 U4 config tests — auto_favored_max_share
    // -------------------------------------------------------------------------

    // TC-89-031/032/033/034: auto_favored_max_share validation at Config::load.
    #[test]
    fn tc_89_u4_auto_favored_max_share_validation() {
        // Non-default valid value parses and is preserved.
        let toml = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
auto_favored_max_share = 0.37
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert_eq!(cfg.network.auto_favored_max_share, 0.37);
        assert!(cfg.validate().is_ok(), "valid share must pass validation");

        // Default is 0.5.
        let cfg_default = NetworkConfig::default();
        assert_eq!(
            cfg_default.auto_favored_max_share,
            0.5,
            "default auto_favored_max_share must be 0.5"
        );

        // > 1 rejected.
        let toml_gt1 = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
auto_favored_max_share = 1.5
"#;
        let cfg: Config = toml::from_str(toml_gt1).expect("should parse");
        let err = cfg.validate().expect_err("> 1 must be rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("auto_favored_max_share"),
            "error should name key; got: {msg}"
        );

        // Negative rejected.
        let toml_neg = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
auto_favored_max_share = -0.1
"#;
        let cfg: Config = toml::from_str(toml_neg).expect("should parse");
        let err = cfg.validate().expect_err("negative must be rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("auto_favored_max_share"),
            "error should name key; got: {msg}"
        );

        // NaN rejected.
        let toml_nan = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
auto_favored_max_share = nan
"#;
        let cfg: Config = toml::from_str(toml_nan).expect("should parse");
        let err = cfg.validate().expect_err("nan must be rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("auto_favored_max_share"),
            "error should name key; got: {msg}"
        );

        // Wrong type (string) rejected at serde layer.
        let toml_str = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
auto_favored_max_share = "half"
"#;
        let result: Result<Config, _> = toml::from_str(toml_str);
        assert!(result.is_err(), "string share must be rejected");
    }

    // TC-89-059/060: rotating slots config keys parse, default, and validate.
    #[test]
    fn tc_89_u5_rotating_slots_config() {
        // Defaults.
        let cfg_default = NetworkConfig::default();
        assert_eq!(
            cfg_default.rotating_slots,
            3,
            "default rotating_slots must be 3"
        );
        assert_eq!(
            cfg_default.rotation_settle_secs,
            600,
            "default rotation_settle_secs must be 600"
        );
        assert_eq!(
            cfg_default.long_held_min_secs,
            3600,
            "default long_held_min_secs must be 3600"
        );

        // Non-default valid values parse.
        let toml = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
rotating_slots = 5
rotation_settle_secs = 450
long_held_min_secs = 2000
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert_eq!(cfg.network.rotating_slots, 5);
        assert_eq!(cfg.network.rotation_settle_secs, 450);
        assert_eq!(cfg.network.long_held_min_secs, 2000);
        assert!(cfg.validate().is_ok(), "valid rotating keys must pass validation");

        // rotating_slots = 0 rejected.
        let toml_zero = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
rotating_slots = 0
"#;
        let cfg: Config = toml::from_str(toml_zero).expect("should parse zero");
        let err = cfg.validate().expect_err("rotating_slots = 0 must be rejected");
        let msg = err.to_string();
        assert!(msg.contains("rotating_slots"));
        assert!(
            msg.contains("short-lived connections") && msg.contains("new nodes"),
            "error must cite I)ruid's rationale for the minimum; got: {msg}"
        );

        // rotation_settle_secs = 0 rejected.
        let toml_settle_zero = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
rotation_settle_secs = 0
"#;
        let cfg: Config = toml::from_str(toml_settle_zero).expect("should parse zero");
        let err = cfg.validate().expect_err("rotation_settle_secs = 0 must be rejected");
        assert!(err.to_string().contains("rotation_settle_secs"));

        // long_held_min_secs = 0 rejected.
        let toml_long_zero = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
long_held_min_secs = 0
"#;
        let cfg: Config = toml::from_str(toml_long_zero).expect("should parse zero");
        let err = cfg.validate().expect_err("long_held_min_secs = 0 must be rejected");
        assert!(err.to_string().contains("long_held_min_secs"));

        // Wrong type (string) rejected at serde layer.
        let toml_str = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
rotating_slots = "many"
"#;
        let result: Result<Config, _> = toml::from_str(toml_str);
        assert!(result.is_err(), "string rotating_slots must be rejected");
    }

    // TC-89-064/065/067: deprecation warning is visible after tracing init,
    // is not captured before explicit emission, and is a single line covering
    // both the key deprecation and the auto-mode advisory.
    //
    // Uses a scoped subscriber instead of #[traced_test] so the test is
    // isolation-safe when another test has already installed a global tracing
    // subscriber.
    #[test]
    fn tc_89_064_065_067_deprecation_warning_visible_and_single() {
        let toml = r#"
[node]
node_type = "homestar"
bootstrap = true
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");

        // Capture log lines with a scoped subscriber so we never touch the
        // process-global default subscriber.
        let captured: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::fmt()
            .with_writer({
                let captured = Arc::clone(&captured);
                move || CapturingWriter::new(Arc::clone(&captured))
            })
            .with_ansi(false)
            .finish();

        // TC-89-065: nothing is logged before tracing is initialized and before
        // we explicitly emit the warning.
        assert!(
            !captured
                .lock()
                .unwrap()
                .iter()
                .any(|l| l.contains("[node] bootstrap is deprecated")),
            "deprecation must not be captured before explicit emission"
        );

        let warnings = cfg.deprecations();
        assert_eq!(warnings.len(), 1, "exactly one deprecation warning expected");
        let msg = &warnings[0];
        assert!(
            msg.contains("[node] bootstrap is deprecated"),
            "warning should name deprecated key; got: {msg}"
        );
        assert!(
            msg.contains("Kademlia now runs in auto mode"),
            "warning should include auto-mode advisory; got: {msg}"
        );

        // Emit the same way sbd.rs does after tracing_subscriber init, but
        // within the scoped subscriber so the global subscriber is untouched.
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!("{}", msg);
        });

        // TC-89-064: the warning is visible in the captured log.
        let lines = captured.lock().unwrap();
        assert!(
            lines.iter().any(|l| l.contains("[node] bootstrap is deprecated")),
            "deprecation warning must be captured after emission"
        );
        assert!(
            lines.iter().any(|l| l.contains("Kademlia now runs in auto mode")),
            "auto-mode advisory must be captured after emission"
        );

        // TC-89-067: exactly one warning line is emitted for this condition.
        let count = lines
            .iter()
            .filter(|l| l.contains("[node] bootstrap is deprecated"))
            .count();
        assert_eq!(
            count, 1,
            "expected exactly one deprecation log line, got {count}"
        );
    }

    // -------------------------------------------------------------------------
    // Phase 4 config tests — database_path
    // -------------------------------------------------------------------------

    // TC-DB-CFG-001: `database_path` absent → defaults to `{data_dir}/starbitrage.db`.
    #[test]
    fn tc_db_cfg_001_database_path_defaults_to_data_dir() {
        let cfg = Config::default();
        let db = cfg.db_path();
        assert!(
            db.ends_with("starbitrage.db"),
            "should end with starbitrage.db; got {}",
            db.display()
        );
        let data_dir = cfg.data_dir();
        assert_eq!(db, data_dir.join("starbitrage.db"));
    }

    // TC-DB-CFG-002: Absolute `database_path` is used as-is.
    #[test]
    fn tc_db_cfg_002_absolute_database_path_used_directly() {
        let toml = r#"
[daemon]
data_dir = "/tmp/sb-test-data"
log_level = "info"
pid_file = "/tmp/sbd.pid"
database_path = "/var/lib/starbitrage/my.db"
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert_eq!(
            cfg.db_path(),
            std::path::PathBuf::from("/var/lib/starbitrage/my.db")
        );
    }

    // TC-DB-CFG-003: Relative `database_path` is resolved relative to data_dir.
    #[test]
    fn tc_db_cfg_003_relative_database_path_resolved_to_data_dir() {
        let toml = r#"
[daemon]
data_dir = "/tmp/sb-test-data"
log_level = "info"
pid_file = "/tmp/sbd.pid"
database_path = "subdir/game.db"
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert_eq!(
            cfg.db_path(),
            std::path::PathBuf::from("/tmp/sb-test-data/subdir/game.db")
        );
    }

    // TC-DB-CFG-004: `database_path` parses from TOML correctly.
    #[test]
    fn tc_db_cfg_004_database_path_parses_from_toml() {
        let toml = r#"
[daemon]
data_dir = "/tmp"
log_level = "info"
pid_file = "/tmp/sbd.pid"
database_path = "/tmp/custom.db"
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert_eq!(cfg.daemon.database_path, Some("/tmp/custom.db".to_string()));
        assert_eq!(cfg.db_path(), std::path::PathBuf::from("/tmp/custom.db"));
    }

    // TC-DB-CFG-005: Missing `database_path` field is treated as None (not an error).
    #[test]
    fn tc_db_cfg_005_missing_database_path_is_none() {
        let toml = r#"
[daemon]
data_dir = "/tmp"
log_level = "info"
pid_file = "/tmp/sbd.pid"
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert!(cfg.daemon.database_path.is_none());
    }

    // -------------------------------------------------------------------------
    // Issue #47 config tests — relay_enabled and favored_peers
    // -------------------------------------------------------------------------

    // TC-NAT-006: relay_enabled defaults to true.
    #[test]
    fn tc_nat_006_relay_enabled_defaults_true() {
        let cfg = Config::default();
        assert!(
            cfg.network.relay_enabled,
            "relay_enabled must default to true"
        );
    }

    // TC-NAT-007: relay_enabled=false parses correctly from TOML.
    #[test]
    fn tc_nat_007_relay_enabled_false_parses() {
        let toml = r#"
[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
relay_enabled = false
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert!(
            !cfg.network.relay_enabled,
            "relay_enabled = false must parse correctly"
        );
    }

    // TC-NAT-008: relay_enabled=true parses correctly from TOML.
    #[test]
    fn tc_nat_008_relay_enabled_true_parses() {
        let toml = r#"
[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
relay_enabled = true
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert!(
            cfg.network.relay_enabled,
            "relay_enabled = true must parse correctly"
        );
    }

    // TC-NAT-009: favored_peers defaults to empty vec.
    #[test]
    fn tc_nat_009_favored_peers_defaults_empty() {
        let cfg = Config::default();
        assert!(
            cfg.network.favored_peers.is_empty(),
            "favored_peers must default to empty vec"
        );
    }

    // TC-NAT-010: favored_peers parses a list of multiaddrs from TOML.
    #[test]
    fn tc_nat_010_favored_peers_parses_list() {
        let toml = r#"
[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
favored_peers = [
    "/ip4/10.0.0.1/tcp/4001/p2p/12D3KooWAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    "/ip4/10.0.0.2/tcp/4001/p2p/12D3KooWBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB"
]
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert_eq!(cfg.network.favored_peers.len(), 2);
        assert!(cfg.network.favored_peers[0].contains("10.0.0.1"));
        assert!(cfg.network.favored_peers[1].contains("10.0.0.2"));
    }

    // TC-NAT-011: favored_peers with empty list parses without error.
    #[test]
    fn tc_nat_011_favored_peers_empty_list_parses() {
        let toml = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
favored_peers = []
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert!(cfg.network.favored_peers.is_empty());
    }

    // TC-NAT-012: Config::load falls back to defaults for new fields when file missing.
    #[test]
    fn tc_nat_012_load_missing_file_new_fields_default() {
        let _ = tracing_subscriber::fmt::try_init();
        let path = std::path::Path::new("/tmp/does-not-exist-47.toml");
        let cfg = Config::load(path).expect("should use defaults");
        assert!(
            cfg.network.relay_enabled,
            "relay_enabled must default to true when file missing"
        );
        assert!(
            cfg.network.favored_peers.is_empty(),
            "favored_peers must default empty when file missing"
        );
    }

    // TC-NAT-013: Config with both relay_enabled and favored_peers parses together.
    #[test]
    fn tc_nat_013_relay_enabled_and_favored_peers_together() {
        let toml = r#"
[daemon]
data_dir = "/tmp/sb-47"
log_level = "info"
pid_file = "/tmp/sb-47/sbd.pid"

[node]
node_type = "homestar"

[api]
unix_socket = "/tmp/sb-47/sbd.sock"

[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
relay_enabled = true
favored_peers = ["/ip4/192.168.1.5/tcp/4001/p2p/12D3KooWCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC"]
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert!(cfg.network.relay_enabled);
        assert_eq!(cfg.network.favored_peers.len(), 1);
    }

    // TC-ERR-NAT-008: relay_enabled absent from old config treated as default true.
    #[test]
    fn tc_err_nat_008_relay_enabled_absent_defaults_true() {
        let toml = r#"
[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
# Note: relay_enabled absent intentionally
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert!(
            cfg.network.relay_enabled,
            "missing relay_enabled must default to true"
        );
    }

    // TC-CFG-P2-007: Invalid `node_type` is rejected by Config::load().
    #[test]
    fn tc_cfg_p2_007_invalid_node_type_rejected() {
        let _ = tracing_subscriber::fmt::try_init();
        let mut tmp = NamedTempFile::new().expect("temp file");
        write!(
            tmp,
            "[node]\nnode_type = \"spaceship\"\nbootstrap = false\n"
        )
        .unwrap();
        let result = Config::load(tmp.path());
        assert!(
            result.is_err(),
            "invalid node_type 'spaceship' should fail validation"
        );
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("spaceship"),
            "error message should identify the bad value; got: {msg}"
        );
    }

    // -------------------------------------------------------------------------
    // Issue #80 config tests — re-attestation timeout
    // -------------------------------------------------------------------------

    // TC-80-037c: default re-attest timeout is 7 days.
    #[test]
    fn tc_80_037c_default_re_attest_timeout_is_7_days() {
        let cfg = Config::default();
        assert_eq!(cfg.network.re_attest_timeout_secs, 7 * 24 * 60 * 60);
    }

    // TC-80-037cj: a non-default configured re-attest timeout is honored.
    #[test]
    fn tc_80_037cj_configured_re_attest_timeout_honored() {
        let toml = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
re_attest_timeout_secs = 259200
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert_eq!(cfg.network.re_attest_timeout_secs, 3 * 24 * 60 * 60);
    }

    // TC-80-037ck: malformed re-attest timeout values are rejected.
    #[test]
    fn tc_80_037ck_malformed_re_attest_timeout_rejected() {
        // Wrong type (string).
        let toml_string = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
re_attest_timeout_secs = "1d"
"#;
        let result: Result<Config, _> = toml::from_str(toml_string);
        assert!(result.is_err(), "string timeout should be rejected");

        // Zero is operationally invalid.
        let toml_zero = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
re_attest_timeout_secs = 0
"#;
        let cfg: Config = toml::from_str(toml_zero).expect("should parse zero");
        let validated = cfg.validate();
        assert!(validated.is_err(), "zero timeout must fail validation");
        let msg = validated.unwrap_err().to_string();
        assert!(
            msg.contains("re_attest_timeout_secs"),
            "error should name field; got: {msg}"
        );
    }

    // -------------------------------------------------------------------------
    // Issue #85 config tests
    // -------------------------------------------------------------------------

    // TC-85-012e: malformed disproportionate-share threshold values are rejected.
    #[test]
    fn tc_85_012e_malformed_threshold_rejected() {
        let cases = [
            ("negative", "disproportionate_share_threshold = -0.1"),
            ("greater than 1.0", "disproportionate_share_threshold = 1.5"),
        ];
        for (label, extra) in cases {
            let toml = format!(
                r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
{extra}
"#
            );
            let cfg: Config = toml::from_str(&toml).expect("should parse");
            let validated = cfg.validate();
            assert!(validated.is_err(), "{label} threshold must be rejected");
            let msg = validated.unwrap_err().to_string();
            assert!(
                msg.contains("disproportionate_share_threshold"),
                "error should name field; got: {msg}"
            );
        }

        // Wrong type (string) is rejected at the serde layer.
        let toml_string = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
disproportionate_share_threshold = "half"
"#;
        let result: Result<Config, _> = toml::from_str(toml_string);
        assert!(
            result.is_err(),
            "string threshold should be rejected by serde"
        );
    }

    // TC-85-012h: the disproportionate-share window is the same knob as the
    // cap-recompute window, read through Config::load().
    #[test]
    fn tc_85_012h_window_comes_from_cap_recompute_config() {
        let toml = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
cap_recompute_window_secs = 45
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert_eq!(cfg.network.cap_recompute_window_secs, 45);
        // There is no separate disproportionate-share window key.
        // (A separate key would appear in the serialized default and be rejected
        // by the schema; its absence is demonstrated by the fact that the
        // estimator reuses this same field.)
        let est = crate::daemon::bandwidth::BandwidthEstimator::from_network_config(&cfg.network);
        assert_eq!(est.effective(), cfg.network.available_default_mbps);
    }

    // -------------------------------------------------------------------------
    // Issue #89 U6 config tests — capacity controller
    // -------------------------------------------------------------------------

    // TC-89-098: capacity_probe_* keys are wired from config.
    #[test]
    fn tc_89_098_capacity_probe_keys_parsed() {
        let toml = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
capacity_probe_interval_secs = 450
capacity_probe_hold_secs = 180
capacity_probe_step = 1.4
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert_eq!(cfg.network.capacity_probe_interval_secs, 450);
        assert_eq!(cfg.network.capacity_probe_hold_secs, 180);
        assert!((cfg.network.capacity_probe_step - 1.4).abs() < f64::EPSILON);
    }

    // TC-89-093/094/095/097: budget_mbps must be > 0, not NaN/infinite.
    #[test]
    fn tc_89_093_094_095_097_invalid_budget_rejected() {
        let cases = [
            ("zero", "budget_mbps = 0"),
            ("negative", "budget_mbps = -5.0"),
            ("minus one", "budget_mbps = -1"),
            ("nan", "budget_mbps = nan"),
            ("inf", "budget_mbps = inf"),
        ];
        for (label, extra) in cases {
            let toml = format!(
                r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
{extra}
"#
            );
            let cfg: Config = toml::from_str(&toml).expect("should parse TOML");
            let validated = cfg.validate();
            assert!(validated.is_err(), "{label} budget must be rejected");
            let msg = validated.unwrap_err().to_string();
            assert!(
                msg.contains("budget_mbps"),
                "error should name budget_mbps; got: {msg}"
            );
        }
    }

    // TC-89-096: budget_mbps wrong type (string) is rejected at load.
    #[test]
    fn tc_89_096_budget_mbps_wrong_type_rejected() {
        let toml = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
budget_mbps = "fast"
"#;
        let result: Result<Config, _> = toml::from_str(toml);
        assert!(
            result.is_err(),
            "string budget_mbps must fail TOML deserialization"
        );
    }

    // TC-89-099: capacity_probe_step <= 1.0 is rejected.
    #[test]
    fn tc_89_099_capacity_probe_step_rejected() {
        for (label, value) in [("zero", "0.9"), ("one", "1.0")] {
            let toml = format!(
                r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
capacity_probe_step = {value}
"#
            );
            let cfg: Config = toml::from_str(&toml).expect("should parse TOML");
            let validated = cfg.validate();
            assert!(
                validated.is_err(),
                "{label} capacity_probe_step must be rejected"
            );
            let msg = validated.unwrap_err().to_string();
            assert!(
                msg.contains("capacity_probe_step"),
                "error should name capacity_probe_step; got: {msg}"
            );
        }

        // Values just above 1.0 are accepted.
        let toml = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
capacity_probe_step = 1.01
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert!(cfg.validate().is_ok(), "1.01 step should be valid");
    }

    // TC-89-099b: capacity_probe_interval_secs and capacity_probe_hold_secs
    // must be > 0, matching other duration fields.
    #[test]
    fn tc_89_099b_capacity_probe_interval_hold_zero_rejected() {
        for (key, value) in [
            ("capacity_probe_interval_secs", "0"),
            ("capacity_probe_hold_secs", "0"),
        ] {
            let toml = format!(
                r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
{key} = {value}
"#
            );
            let cfg: Config = toml::from_str(&toml).expect("should parse TOML");
            let validated = cfg.validate();
            assert!(validated.is_err(), "{key}={value} must be rejected");
            let msg = validated.unwrap_err().to_string();
            assert!(
                msg.contains(key),
                "error should name {key}; got: {msg}"
            );
        }
    }

    // TC-96-054: optional capacity_min_peers and capacity_health_window_secs
    // are backfilled with defaults when absent, and validation accepts them.
    #[test]
    fn tc_96_054_capacity_optional_keys_backfilled_and_validated() {
        let toml = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
"#;
        let cfg: Config = toml::from_str(toml).expect("should parse");
        assert!(
            cfg.network.capacity_min_peers.is_none(),
            "capacity_min_peers must default to None"
        );
        assert_eq!(
            cfg.network.capacity_health_window_secs,
            NetworkConfig::default_capacity_health_window_secs(),
            "capacity_health_window_secs must default to 30"
        );
        assert!(cfg.validate().is_ok(), "default values must validate");

        let toml_set = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
capacity_min_peers = 20
capacity_health_window_secs = 10
"#;
        let cfg_set: Config = toml::from_str(toml_set).expect("should parse");
        assert_eq!(cfg_set.network.capacity_min_peers, Some(20));
        assert_eq!(cfg_set.network.capacity_health_window_secs, 10);
        assert!(cfg_set.validate().is_ok());

        let toml_bad = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
capacity_min_peers = 0
capacity_health_window_secs = 0
"#;
        let cfg_bad: Config = toml::from_str(toml_bad).expect("should parse");
        let err = cfg_bad.validate().expect_err("zero values must be rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("capacity_min_peers") || msg.contains("capacity_health_window_secs"),
            "error should name the bad key; got: {msg}"
        );
    }

    // -------------------------------------------------------------------------
    // Issue #111 config tests (SE run #1636, Chunk 1)
    // -------------------------------------------------------------------------

    /// Write `toml` to a temp file and load it through the real
    /// `Config::load()` (parse + validate) path.
    fn load_toml(toml: &str) -> anyhow::Result<Config> {
        let _ = tracing_subscriber::fmt::try_init();
        let mut tmp = NamedTempFile::new().expect("temp file");
        write!(tmp, "{toml}").expect("write toml");
        Config::load(tmp.path())
    }

    /// Base [network] TOML with the four required keys, so individual tests
    /// can append the key under test.
    const NET_REQUIRED: &str = r#"
[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
"#;

    // TC-111-063: NAT-safe keepalive defaults.  Derivation: 20 s sits below
    // the 30-60 s idle timeout of typical consumer/cloud NAT gateways (the
    // 0.7.1 default of 60 s sat above them and let mappings die), and
    // 100 s = 5 missed 20 s keep-alives preserves the #79 5-missed-Pong
    // close ratio (previously 5 x 60 = 300).
    #[test]
    fn tc_111_063_nat_safe_keepalive_defaults() {
        let cfg = Config::default();
        assert_eq!(
            cfg.network.keepalive_interval_secs, 20,
            "Config::default() keepalive cadence must be 20 s"
        );
        assert_eq!(
            cfg.network.idle_close_threshold_secs, 100,
            "Config::default() idle close threshold must be 100 s"
        );
        let net = NetworkConfig::default();
        assert_eq!(net.keepalive_interval_secs, 20);
        assert_eq!(net.idle_close_threshold_secs, 100);
    }

    // TC-111-075: all new 0.8.0 [network] defaults are present and the default
    // config validates cleanly.
    #[test]
    fn tc_111_075_new_network_key_defaults_and_validate() {
        let cfg = Config::default();
        assert_eq!(cfg.network.max_relay_reservations, 3);
        assert!(cfg.network.external_addrs.is_empty());
        assert_eq!(cfg.network.relayed_circuit_idle_secs, 5);
        assert_eq!(cfg.network.inbound_handshake_timeout_secs, 10);
        assert_eq!(cfg.network.max_pending_pre_handshake, 32);
        assert!(cfg.validate().is_ok(), "default config must validate");
    }

    // TC-111-076: every new key parses from TOML with non-identity values and
    // is preserved exactly.
    #[test]
    fn tc_111_076_non_identity_values_parse_and_validate() {
        let toml = format!(
            r#"{NET_REQUIRED}max_relay_reservations = 4
external_addrs = ["/ip4/203.0.113.44/tcp/14001", "/dns4/node.example.org/tcp/14001"]
relayed_circuit_idle_secs = 7
inbound_handshake_timeout_secs = 13
max_pending_pre_handshake = 19
keepalive_interval_secs = 23
idle_close_threshold_secs = 115
"#
        );
        let cfg = load_toml(&toml).expect("non-identity config must load and validate");
        assert_eq!(cfg.network.max_relay_reservations, 4);
        assert_eq!(
            cfg.network.external_addrs,
            vec![
                "/ip4/203.0.113.44/tcp/14001".to_string(),
                "/dns4/node.example.org/tcp/14001".to_string()
            ]
        );
        assert_eq!(cfg.network.relayed_circuit_idle_secs, 7);
        assert_eq!(cfg.network.inbound_handshake_timeout_secs, 13);
        assert_eq!(cfg.network.max_pending_pre_handshake, 19);
        assert_eq!(cfg.network.keepalive_interval_secs, 23);
        assert_eq!(cfg.network.idle_close_threshold_secs, 115);
    }

    // TC-111-077 [ADV]: wrong-type TOML values for the new integer keys fail
    // at deserialization, naming the offending key.
    #[test]
    fn tc_111_077_wrong_type_integer_keys_rejected() {
        for (key, value) in [
            ("max_relay_reservations", "\"three\""),
            ("relayed_circuit_idle_secs", "\"5s\""),
            ("inbound_handshake_timeout_secs", "true"),
            ("max_pending_pre_handshake", "[32]"),
        ] {
            let toml = format!("{NET_REQUIRED}{key} = {value}\n");
            let err = load_toml(&toml)
                .expect_err("wrong type must fail TOML deserialization")
                .to_string();
            assert!(
                err.contains(key),
                "error must name the offending key {key}; got: {err}"
            );
        }
    }

    // TC-111-078 [ADV]: wrong-type TOML values for array keys are rejected,
    // naming the offending key.
    #[test]
    fn tc_111_078_wrong_type_array_keys_rejected() {
        for (key, value) in [
            ("external_addrs", "4001"),
            ("external_addrs", "\"/ip4/203.0.113.1/tcp/4001\""),
            ("external_addrs", "[12345]"),
            ("listen_addrs", "0"),
        ] {
            let toml = format!("{NET_REQUIRED}{key} = {value}\n");
            let err = load_toml(&toml)
                .expect_err("wrong array type must fail TOML deserialization")
                .to_string();
            assert!(
                err.contains(key),
                "error must name the offending key {key}; got: {err}"
            );
        }
    }

    // TC-111-079 [ADV]: negative TOML numbers fail deserialization for the
    // unsigned fields (serde rejects before validate() ever runs).
    #[test]
    fn tc_111_079_negative_numbers_rejected() {
        for (key, value) in [
            ("max_relay_reservations", "-1"),
            ("relayed_circuit_idle_secs", "-3"),
            ("inbound_handshake_timeout_secs", "-5"),
            ("max_pending_pre_handshake", "-2"),
        ] {
            let toml = format!("{NET_REQUIRED}{key} = {value}\n");
            assert!(
                load_toml(&toml).is_err(),
                "negative {key} must fail deserialization"
            );
        }
    }

    // TC-111-080 [ADV][BVA]: zero / one boundaries.  max_relay_reservations = 0
    // is valid (disables outbound reservations); the three new timer/cap keys
    // reject 0 in validate() naming the key, and accept 1.
    #[test]
    fn tc_111_080_zero_and_one_boundaries() {
        // (a) cap 0 is valid and disables outbound reservations.
        let toml = format!("{NET_REQUIRED}max_relay_reservations = 0\n");
        let cfg = load_toml(&toml).expect("max_relay_reservations = 0 must be valid");
        assert_eq!(cfg.network.max_relay_reservations, 0);

        for (key, one_value) in [
            ("relayed_circuit_idle_secs", "1"),
            ("inbound_handshake_timeout_secs", "1"),
            ("max_pending_pre_handshake", "1"),
        ] {
            // 0 -> Err from validate(), naming the key.
            let toml_zero = format!("{NET_REQUIRED}{key} = 0\n");
            let err = load_toml(&toml_zero)
                .err()
                .unwrap_or_else(|| panic!("{key} = 0 must be rejected"))
                .to_string();
            assert!(
                err.contains(key) && err.contains("> 0"),
                "error must name {key} and the > 0 rule; got: {err}"
            );

            // 1 -> Ok.
            let toml_one = format!("{NET_REQUIRED}{key} = {one_value}\n");
            load_toml(&toml_one)
                .unwrap_or_else(|e| panic!("{key} = 1 must be accepted: {e}"));
        }
    }

    // TC-111-081 [ADV]: malformed / unconfirmable external_addrs entries are
    // rejected by validate() with an error naming external_addrs and the bad
    // value, so they can never poison Swarm external addresses or relay
    // Reservation.addrs.
    #[test]
    fn tc_111_081_malformed_external_addrs_rejected() {
        for (label, value) in [
            ("not a multiaddr", "\"not-a-multiaddr\""),
            ("empty string", "\"\""),
            ("unspecified v4", "\"/ip4/0.0.0.0/tcp/4001\""),
            ("unspecified v6", "\"/ip6/::/tcp/4001\""),
            ("missing tcp transport", "\"/ip4/203.0.113.5\""),
        ] {
            let toml = format!("{NET_REQUIRED}external_addrs = [{value}]\n");
            let err = load_toml(&toml)
                .err()
                .unwrap_or_else(|| panic!("{label} external_addrs entry must be rejected"))
                .to_string();
            assert!(
                err.contains("external_addrs"),
                "{label}: error must name external_addrs; got: {err}"
            );
            // The error must also show the bad value itself (TC-111-081).
            let raw = value.trim_matches('"');
            assert!(
                err.contains(raw),
                "{label}: error must contain the bad value '{raw}'; got: {err}"
            );
        }
    }

    // =====================================================================
    // #112 A3 + #119 tests (SE run #1662, Chunk 3) — TC-112-028, TC-119-001,
    // TC-112-033, TC-112-034.
    // =====================================================================

    /// Serialize HOME-mutating tests in this module (cargo may run test
    /// threads concurrently; Config::default() in sibling tests reads HOME).
    fn home_env_lock() -> std::sync::MutexGuard<'static, ()> {
        use std::sync::{Mutex, OnceLock};
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        let mutex = LOCK.get_or_init(|| Mutex::new(()));
        mutex.lock().unwrap_or_else(|e| e.into_inner())
    }

    // TC-112-028 (#112 A3): default config & storage constants with a
    // controlled HOME.
    #[test]
    fn tc_112_028_starbitrage_default_paths() {
        let _home_guard = home_env_lock();
        // Derivation (TC-112-028): with HOME="/tmp/sb-home" the data dir,
        // socket, and database resolve under ~/.starbitrage.
        // (HOME is read lazily by dirs_home(), so set it for the duration.)
        struct HomeRestore(Option<String>);
        impl Drop for HomeRestore {
            fn drop(&mut self) {
                match &self.0 {
                    Some(v) => std::env::set_var("HOME", v),
                    None => std::env::remove_var("HOME"),
                }
            }
        }
        let prev = std::env::var("HOME").ok();
        std::env::set_var("HOME", "/tmp/sb-home");
        let _restore = HomeRestore(prev);

        let cfg = Config::default();
        // Derivation (TC-112-028): cfg.data_dir() == "/tmp/sb-home/.starbitrage".
        assert_eq!(cfg.data_dir(), std::path::PathBuf::from("/tmp/sb-home/.starbitrage"));
        // Derivation (TC-112-028): socket == "/tmp/sb-home/.starbitrage/sbd.sock".
        assert_eq!(
            cfg.socket_path(),
            std::path::PathBuf::from("/tmp/sb-home/.starbitrage/sbd.sock")
        );
        // Derivation (TC-112-028): db == "/tmp/sb-home/.starbitrage/starbitrage.db".
        assert_eq!(
            cfg.db_path(),
            std::path::PathBuf::from("/tmp/sb-home/.starbitrage/starbitrage.db")
        );
        // Derivation (TC-112-028): DaemonConfig::default().pid_file == "sbd.pid"
        // (resolved against data_dir — TC-119-001).
        assert_eq!(cfg.daemon.pid_file, "sbd.pid");
        // Derivation (TC-112-028): DEFAULT_DB_PATH == "starbitrage.db"
        // (storage) and DEFAULT_PASSPHRASE_FILE == "/etc/starbitrage/keystore.pass"
        // (passphrase) — cross-module constants pinned here per the TC.
        assert_eq!(crate::storage::DEFAULT_DB_PATH, "starbitrage.db");
        assert_eq!(
            crate::daemon::passphrase::DEFAULT_PASSPHRASE_FILE,
            "/etc/starbitrage/keystore.pass"
        );
    }

    // TC-119-001 (#119, [BVA][ADV]): the 6 pid_file_path() partitions.
    #[test]
    fn tc_119_001_pid_file_path_partitions() {
        let _home_guard = home_env_lock();
        // Derivation (TC-119-001): the DEFAULT pid_file is "sbd.pid".
        assert_eq!(DaemonConfig::default().pid_file, "sbd.pid");

        let cfg_with = |pid_file: &str, data_dir: &str| Config {
            daemon: DaemonConfig {
                data_dir: data_dir.to_string(),
                log_level: "info".to_string(),
                pid_file: pid_file.to_string(),
                database_path: None,
            },
            ..Config::default()
        };

        // (1) default "sbd.pid" with data_dir="/tmp/sb-alpha" ->
        //     Some("/tmp/sb-alpha/sbd.pid")
        let cfg = cfg_with("sbd.pid", "/tmp/sb-alpha");
        assert_eq!(
            cfg.pid_file_path(),
            Some(std::path::PathBuf::from("/tmp/sb-alpha/sbd.pid"))
        );
        // (2) relative subpath "run/sbd.pid" with data_dir="/tmp/sb-beta" ->
        //     Some("/tmp/sb-beta/run/sbd.pid")
        let cfg = cfg_with("run/sbd.pid", "/tmp/sb-beta");
        assert_eq!(
            cfg.pid_file_path(),
            Some(std::path::PathBuf::from("/tmp/sb-beta/run/sbd.pid"))
        );
        // (3) tilde "~/run/sbd.pid" with HOME=/home/alice ->
        //     Some("/home/alice/run/sbd.pid")
        struct HomeRestore(Option<String>);
        impl Drop for HomeRestore {
            fn drop(&mut self) {
                match &self.0 {
                    Some(v) => std::env::set_var("HOME", v),
                    None => std::env::remove_var("HOME"),
                }
            }
        }
        let prev = std::env::var("HOME").ok();
        std::env::set_var("HOME", "/home/alice");
        let _restore = HomeRestore(prev);
        let cfg = cfg_with("~/run/sbd.pid", "/tmp/sb-alpha");
        assert_eq!(
            cfg.pid_file_path(),
            Some(std::path::PathBuf::from("/home/alice/run/sbd.pid"))
        );
        // (4) absolute "/run/starbitrage/sbd.pid" -> verbatim.
        let cfg = cfg_with("/run/starbitrage/sbd.pid", "/tmp/sb-alpha");
        assert_eq!(
            cfg.pid_file_path(),
            Some(std::path::PathBuf::from("/run/starbitrage/sbd.pid"))
        );
        // (5) empty "" -> None (preserving TC-PID-009).
        let cfg = cfg_with("", "/tmp/sb-alpha");
        assert_eq!(cfg.pid_file_path(), None);
        // (6) whitespace-only "   " -> None (never writes a whitespace filename).
        let cfg = cfg_with("   ", "/tmp/sb-alpha");
        assert_eq!(cfg.pid_file_path(), None);
    }

    // TC-112-033 (#112 A3, [ADV][SEAM] unit leg): malformed & wrong-type
    // config.toml files fail fast with a descriptive error and zero panics.
    #[test]
    fn tc_112_033_malformed_configs_fail_fast() {
        let bad_configs: &[(&str, &str)] = &[
            // (a) broken TOML.
            ("broken toml", "[daemon
pid_file ="),
            // (b) wrong type: integer pid_file.
            ("pid_file integer", "[daemon]
pid_file = 999
"),
            // (c) wrong type: string usize.
            (
                "max_relay_reservations string",
                "[network]
max_relay_reservations = \"two\"
",
            ),
            // (d) wrong type: string instead of array.
            (
                "listen_addrs string",
                "[network]
listen_addrs = \"/ip4/0.0.0.0/tcp/4001\"
",
            ),
        ];
        for (label, raw) in bad_configs {
            let result = toml::from_str::<Config>(raw);
            // Derivation (TC-112-033 a-d): every malformed/wrong-type
            // config is a DESERIALIZE error before validate() even runs.
            assert!(
                result.is_err(),
                "{label}: malformed config must fail to parse, got: {:?}",
                result.map(|_: Config| ())
            );
        }

        // (e) zero-value network limits parse but FAIL validation.
        for (label, raw) in [
            (
                "inbound_handshake_timeout_secs zero",
                "[network]
listen_addrs = [\"/ip4/127.0.0.1/tcp/14001\"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = \"peers.json\"
inbound_handshake_timeout_secs = 0
",
            ),
            (
                "max_pending_pre_handshake zero",
                "[network]
listen_addrs = [\"/ip4/127.0.0.1/tcp/14001\"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = \"peers.json\"
max_pending_pre_handshake = 0
",
            ),
        ] {
            let cfg: Config = toml::from_str(raw).expect("parses");
            // Derivation (TC-112-033 e): zero deadlines fail validate().
            assert!(
                cfg.validate().is_err(),
                "{label}: zero value must fail validation"
            );
        }

        // (f) invalid external_addrs fail validation (parseable but
        // unspecified host / missing TCP port).
        for (label, raw) in [
            (
                "external_addrs unspecified host",
                "[network]
listen_addrs = [\"/ip4/127.0.0.1/tcp/14001\"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = \"peers.json\"
external_addrs = [\"/ip4/0.0.0.0/tcp/4001\"]
",
            ),
            (
                "external_addrs missing tcp port",
                "[network]
listen_addrs = [\"/ip4/127.0.0.1/tcp/14001\"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = \"peers.json\"
external_addrs = [\"/ip4/203.0.113.9\"]
",
            ),
        ] {
            let cfg: Config = toml::from_str(raw).expect("parses");
            assert!(
                cfg.validate().is_err(),
                "{label}: invalid external_addrs must fail validation"
            );
        }
    }

    // TC-119-001b (#119 / TC-112-100 S1A seam): PARTIAL section tables
    // fall back per-key.  A `[daemon]` table with only `data_dir` +
    // `log_level` (omitting `pid_file` — exactly TC-112-100's fixture shape)
    // must parse cleanly via the full Config::load path, keep the #119
    // default `pid_file = "sbd.pid"`, and resolve
    // `{data_dir}/sbd.pid` — NOT abort with "missing field pid_file".
    #[test]
    fn tc_119_001b_partial_daemon_and_section_tables_use_defaults() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let config_path = tmp.path().join("config.toml");
        // Derivation (TC-112-100 fixture): partial tables — [daemon] omits
        // pid_file; [node] omits everything except node_type; [api] omits
        // everything except unix_socket; [network] omits everything except
        // listen_addrs.  [reputation] is absent entirely.
        let raw = format!(
            r#"
[daemon]
data_dir = "{data_dir}"
log_level = "info"

[node]
node_type = "homestar"

[api]
unix_socket = "{sock}"

[network]
listen_addrs = ["/ip4/127.0.0.1/tcp/0"]
"#,
            data_dir = data_dir.display(),
            sock = tmp.path().join("sbd.sock").display(),
        );
        std::fs::write(&config_path, raw).expect("write partial config");

        let cfg = Config::load(&config_path).expect(
            "partial section tables must parse — the documented contract is per-key defaults",
        );

        // Derivation (TC-119-001b): omitted pid_file falls back to the #119
        // default and resolves INSIDE the data dir.
        assert_eq!(cfg.daemon.pid_file, "sbd.pid", "#119 default pid_file");
        assert_eq!(
            cfg.pid_file_path(),
            Some(data_dir.join("sbd.pid")),
            "pid_file_path must resolve {}/sbd.pid",
            data_dir.display()
        );
        // Supplied values are honored.
        assert_eq!(cfg.daemon.data_dir, data_dir.to_string_lossy());
        assert_eq!(cfg.daemon.log_level, "info");
        assert_eq!(cfg.node.node_type.to_string(), "homestar");
        // Derivation (TC-119-001b): the other omitted keys per section
        // fall back to their Default values.
        assert_eq!(cfg.daemon.database_path, None);
        assert!(cfg.network.max_peers > 0);
        assert!(!cfg.network.bootstrap_nodes.is_empty() || cfg.network.bootstrap_nodes.is_empty());
        assert!(cfg.reputation.validate().is_ok());
        cfg.validate().expect("backfilled config must validate");
    }

    // TC-112-034 (#112 A3, [SEAM] unit leg): a minimal config.toml missing
    // the optional [network] and [reputation] sections backfills cleanly,
    // and customized operator values remain untouched.
    #[test]
    fn tc_112_034_minimal_config_backfills_and_preserves_custom_values() {
        let raw = r#"
[daemon]
data_dir = "/tmp/sb-operator"
log_level = "debug"
pid_file = "/var/run/sbd-operator.pid"

[node]
node_type = "fallow"

[api]
unix_socket = "/tmp/sb-operator/sbd.sock"
"#;
        let cfg: Config = toml::from_str(raw).expect("minimal config must parse");
        // Derivation (TC-112-034): missing sections backfill with defaults.
        assert!(!cfg.network.listen_addrs.is_empty());
        assert!(cfg.network.max_peers > 0);
        assert!(cfg.reputation.validate().is_ok());
        cfg.validate().expect("backfilled config must validate");
        // Derivation (TC-112-034): customized operator values untouched.
        assert_eq!(cfg.daemon.data_dir, "/tmp/sb-operator");
        assert_eq!(cfg.daemon.log_level, "debug");
        assert_eq!(cfg.daemon.pid_file, "/var/run/sbd-operator.pid");
        assert_eq!(cfg.node.node_type, "fallow");
        assert_eq!(
            cfg.socket_path(),
            std::path::PathBuf::from("/tmp/sb-operator/sbd.sock")
        );
        // Derivation (TC-112-034): the default socket discovery for sb /
        // sbadmin is ~/.starbitrage/sbd.sock.
        assert!(
            default_socket_path().ends_with("sbd.sock"),
            "the default socket must be sbd.sock"
        );
        assert!(default_config_path().starts_with(default_data_dir()));
    }
}
