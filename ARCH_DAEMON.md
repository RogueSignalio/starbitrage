# ARCHITECTURE: P2P Daemon (`sbd`)

*Internal architecture and design of the Starbitrage P2P daemon.*

**Version:** 0.10.1 (Landing Page, Mobile Observatory & Sync-Trust Patch [Issues #29, #30, #31, #32, #33] + Star System Visualizer [Issue #16] + 0.9.2 Clean-Slate Public Cutover [Issues #120, #128] + Phase 4–5 + v0.9.1 Polish [Issues #108, #118, #122, #123, #124, #125, #126] + Issue #112 Starbitrage rebrand & unified 1.0.0 `/starbitrage/*` wire suite + Issue #119 data-dir PID default & S1A partial-section defaults + Issue #113 RFC 2544 `198.18.0.0/15` private filtering + Issue #116 multi-IP/DNS relay circuit matching + Issue #117 outbound direct reachability + Issues #111, #102, #110)
**Status:** Implemented
**Protocol:** `1.1.0` (unified wire suite over versionless `/starbitrage/*` streams, minor-bumped at v0.10.0 with `/starbitrage/galaxy` + `/starbitrage/system` [issue #16]; unchanged at v0.10.1 [issues #29–#33 are a wire-compatible patch]; `MIN_PROTOCOL_VERSION` stays `1.0.0` so v0.9.2 peers remain compatible — see §2.7 and §5.7; `UPGRADE_REQUIRED` rejection for pre-0.9.0 peers)

---

## 1. Overview

The `sbd` daemon is the backbone of the Starbitrage network. It is an asynchronous background service written in Rust using `tokio` and `libp2p` — headless by default, with an opt-in read-only HTTP + WebSocket Star System Visualizer (`[web]`, `--web` / `--web-listen`; see §2.10). Its primary responsibility is maintaining the node's identity, securing the peer-to-peer transport layer, participating in the decentralized galaxy mesh, and managing peer connections.

---

## 2. Core Components

### 2.1 Identity Management (`src/daemon/identity.rs`)
The daemon uses Ed25519 keypairs for its cryptographic identity.
- **NodeIdentity**: Encapsulates the `libp2p` Keypair and the derived `PeerId`.
- **Derivation**: Supports random generation or deterministic derivation from a 32-byte Master Secret (`--master-secret` / `STARBITRAGE_MASTER_SECRET`, #124; #120 3A: legacy spellings are never consulted) via **HKDF-SHA256** (info: `starbitrage/node/ed25519`).
- **Persistence**: Identity is stored in JSON format at `~/.starbitrage/node_keyfile.json` with restricted filesystem permissions (0600).

### 2.2 P2P Transport Layer (`src/daemon/transport.rs`)
The network stack is built on `libp2p`:
- **Transport**: TCP as the base protocol, wrapped with DNS support for multiaddress resolution.
- **Security**: **Noise (XX handshake)** for end-to-end encryption.
- **Multiplexing**: **Yamux** for efficient stream multiplexing over a single connection.
- **Protocols** (`SbBehaviour`, wrapped in a private `#[allow(unreachable_code)] mod behaviour` and re-exported as `SbBehaviour` / `SbBehaviourEvent` for zero-warning compilation under `rustc >= 1.100`, issue #107):
    - **Identify** (`/starbitrage/identify`): Announces the agent version (`starbitrage/0.10.1`, no bootstrap suffix) and listen addresses to peers. Configured with `.with_cache_size(0)` and `.with_push_listen_addr_updates(true)` (issue #111 / #100 root-cause fix) so `libp2p-identify`'s default 100-peer internal cache cannot feed unfiltered loopback or Docker bridge IPs directly into `Swarm::dial`.
    - **Kademlia (DHT)** (`/starbitrage/kad`): Manages peer discovery and routing. Custom versionless protocol identifier isolates the Starbitrage DHT from the public IPFS DHT. In-memory store. Mode is configured via `[network] kad_mode`: `"auto"` (default), `"server"`, or `"client"`. Under `KadMode::Auto`, `sbd` pins Kademlia to `kad::Mode::Client` at construction and promotes to `kad::Mode::Server` **only** when a non-relayed external address is confirmed (`maybe_promote_kad_server`) — `/p2p-circuit` external addresses and `RelayOnly` peers are strictly excluded from Kademlia routing tables and never trigger DHT server promotion (issue #111).
    - **DHT Refresh**: Periodic random-walk queries keep the routing table healthy. Configurable via `dht_refresh_interval_secs` (default: 300 s). Publicly reachable stable nodes such as Galactic Center typically set this to 60 s in their config.
    - **Handshake** (`/starbitrage/handshake`, Unified Wire Protocol `1.1.0`, floor `1.0.0`): Version and reachability negotiation request/response. See §2.7.
    - **Reachability Notice** (`/starbitrage/reachability`, Issue #111): Post-handshake request/response delivering the listener's async dial-back verdict (`ReachabilityNotice` → `ReachabilityAck`, 10 s timeout). See §2.7 and §6.1.
    - **Announce** (`/starbitrage/announce`, Phase 3 / Issue #80 / Issue #111): Post-handshake signed peer presence gossip, paced with ≥ 45 ms per-target spacing and per-recipient address scoping. See §2.8.
    - **Entropy** (`/starbitrage/genesis/entropy`, Phase 4 / Issue #111): Commit-reveal-verify star-system genesis entropy exchange, supporting on-demand `/p2p-circuit` dials to `RelayOnly` providers, ≥ 45 ms per-target pacing, `RATE_LIMITED` nack retry, bidirectional active-ceremony circuit pinning, and 1-attempt stale-circuit re-dial.
    - **Galaxy** (`/starbitrage/galaxy`, v0.10.0 / Issue #16): Paginated galaxy-map catalog sync (12 systems/page, < 64 KiB frames) and 1-hop monotonic-timestamp verified ceremony gossip (`supports_galaxy_v1_1` capability-gated).
    - **System Probe** (`/starbitrage/system`, v0.10.0 / Issue #16): Peer-routed signed clock & liveness probe (`starbitrage/system_clock` Ed25519 domain) with local fast-path, direct `>= 1.1.0` requests, and bounded 1-hop mutual-peer forwarding.
    - **Ping** (`libp2p::ping`): Transport-level RTT check and half-open socket detector. **Does not keep connections alive** (`ignore_for_keep_alive()`) and does **not** feed the reputation RTT term. Issue #111 tracks consecutive `Timeout`/`Other` failures per `ConnectionId` and actively closes a half-open connection on the **3rd consecutive failure** with a single `WARN` (eliminating `libp2p-ping`'s 84-warning half-open timer-reset spam).
    - **Standing vs. On-Demand Keep-Alive** (`src/daemon/keepalive.rs`, Issues #69, #79, #111): `PersistentKeepAlive` pins **standing** direct and hole-punched connections open at the swarm level (`connection_keep_alive() == true`) while returning `false` for on-demand `/p2p-circuit` relayed connections, complemented by `/starbitrage/keepalive` application `Ping`/`Pong` (default 20 s / 100 s) on standing links and an active idle reaper (`relayed_circuit_idle_secs`, default 5 s) on relayed circuits. See §2.2a.
    - **Disconnect** (`/starbitrage/disconnect`, Issue #89 U1): Best-effort explicit disconnect notices (`CAP_PRUNED`, `ROTATION_EVICTED`, 10 s timeout).
    - **Connection Limits** (`libp2p::connection_limits`, Issue #102): Enforces `max_pending_incoming = Some(max_pending_pre_handshake)` (default 32) at the swarm layer before unbounded tasks or file descriptors are allocated.
    - **Circuit Relay v2 Server** (Issues #47, #89, #111): All reachable listening nodes run as relay servers by default (`relay_enabled = true`). Relay limits are configured via `[network] relay_max_reservations` (default 128) and `relay_max_circuits` (default 16); setting `relay_enabled = false` passes `(0, 0)` limits to `build_swarm` and advertises `relay_capable = false` in the handshake (issue #111 fix). Public relay servers behind static NAT/DNS should set `[network] external_addrs` so `Reservation.addrs` is non-empty.
    - **Circuit Relay v2 Client & `ReservationManager`** (Issues #47, #111, #116): Driven by protocol `1.1.0` (floor `1.0.0`) handshake `UnreachablePromptRelay` verdicts (not AutoNAT pseudo-addresses). Issues real `swarm.listen_on(<relay>/p2p/<R>/p2p-circuit)` reservations up to `max_relay_reservations` (default 3; 0 disables), matching circuit listeners across multi-IP and DNS relays by `listener_id` and relay `PeerId` (#116). See §6.2.
    - **DCUtR** (Issues #47, #111): Direct Connection Upgrade through Relay. Upgrades relay-mediated connections to standing `ConnKind::HolePunched` direct connections when hole-punching succeeds; on failure, marks the relayed circuit `dcutr_done` so the idle reaper closes it after `relayed_circuit_idle_secs`.
    - **AutoNAT** (Issues #47, #111): Tracks ambient NAT reachability observations in `nat_status` (`"unknown"` | `"Public(<addr>)"` | `"Private"`); relay reservation acquisition itself is driven by `1.1.0` (floor `1.0.0`) handshake verdicts.
- **Default Galactic Center**: The constant `DEFAULT_GALACTIC_CENTER_ADDR` (`"/dns4/starbitrage.roguesignal.io/tcp/4001/p2p/12D3KooWMP9JJjmr3ibHVKVtekpdCqD7xtk7JtsoPJuViTzJ6u5V"`) is resolved whenever the bootstrap list is used. The bootstrap list is dialed on a first-ever start (`first_ever_start == true`, captured strictly from `PeerManager::load` before config merges when `peers.json` is absent or holds 0 records, alongside any configured `favored_peers`), immediately on restart when `!first_ever_start` but every known peer in `peers.json` is address-less (`known_peer_candidates.is_empty()`, issue #108 Ruling 3A), or when every dialable known peer restored from `peers.json` has failed within `bootstrap_fallback_secs` (issue #89 U3).
- **Idle-connection timeout**: The swarm config sets `with_idle_connection_timeout(DEFAULT_IDLE_CONNECTION_TIMEOUT)`, currently a hardcoded **60 seconds** (`src/daemon/transport.rs`). This value is not yet exposed via `config.toml` — see §2.2a for why 60s otherwise caused a regular node↔bootstrap peer link to cycle disconnect/reconnect roughly every 60–90 seconds prior to Issue #69.

### 2.2a Per-Connection Keep-Alive & Connection-Class Split (`src/daemon/keepalive.rs`, Issues #69, #79, #111)

Keep-alive evolved across three stages — targeted favored-peer pinning (#69), generalized application-level liveness for all connections (#79), and the v0.8.0 standing-direct vs. on-demand-relayed connection-class split (#111 A5):

1. **Swarm-level `PersistentKeepAlive` per-`ConnectionId` split (#111 A5):**
   - For **standing direct and DCUtR hole-punched** connections (neither local nor remote endpoint contains `Protocol::P2pCircuit`), `PersistentKeepAliveHandler::connection_keep_alive()` returns `true` for **every** peer (not only favored peers; the constructor's `persistent_peers` set is retained solely for API compatibility). This prevents libp2p's 60 s swarm idle timeout from dropping quiet standing TCP links.
   - For **on-demand `/p2p-circuit` relayed** connections (either local or remote endpoint contains `/p2p-circuit`), `connection_keep_alive()` returns `false`. Discrimination is strictly **per-`ConnectionId`**, so a peer holding both a direct link and a transient relayed circuit gets `true` on the direct handler and `false` on the relayed handler.
2. **NAT-safe application-level `Ping`/`Pong` on standing links (`/starbitrage/keepalive`, #79 + #111 + #122):**
   - Every `keepalive_interval_secs` (default **20 s** in v0.8.0, lowered from 60 s to sit safely below typical 30–60 s consumer/cloud NAT state timeouts), `sbd` sends an application `Ping` (with correlation nonce) **only** to connected peers holding at least one standing (`ConnKind::Direct` or `ConnKind::HolePunched`) connection.
   - Returning `Pong` responses settle `nat.note_outbound_settled` unconditionally before any rate-limit check (preventing wedged relayed-circuit idle timers), exempt solicited `Pong`s matching `pop_pending_ping(peer, nonce)` from consuming an inbound rate-limit token (while still rate-limiting unmatched/replayed `Pong`s, #122 Ruling 4A), update `last_app_pong`, and feed RTT samples into both `ReputationEngine` and `CapacityController`. Likewise, an inbound `AppKeepalive` `Ping` dropped by `sbd`'s own rate limiter is recorded under `RateLimitedProtocol::AppKeepalive` so the resulting self-inflicted `InboundFailure::ResponseOmission` never penalizes or disconnects the peer (#122).
   - Connections with no application `Pong` for `idle_close_threshold_secs` (default **100 s** = 5 missed 20 s keep-alives) are explicitly disconnected by `apply_idle_close_policy`. On-demand relayed circuits never receive application keep-alive pings (which would otherwise refresh their idle timer forever).
3. **Active relayed-circuit idle reaper & DCUtR quirk mitigation (#111 A5 + S5):**
   - `libp2p-dcutr 0.14.1` leaves failed hole-punch circuits pinned open (`attempts == 1 < 3` keeps its handler returning `KeepAlive::Yes`), which previously left idle circuits open until the relay server's 120 s `max_circuit_duration` hard-killed them.
   - `sbd` actively reaps `ConnKind::Relayed` connections via `swarm.close_connection(cid)` once DCUtR has settled (or immediately for `OutboundOnly`/`RelayOnly` endpoints, or via a 10 s open-age fallback) and `last_activity` has been idle for `relayed_circuit_idle_secs` (default **5 s**).
   - **In-flight & ceremony guards:** A relayed circuit is never reaped while the peer has pending application pings, any unsettled outbound `request_response` request (`NatState::in_flight_requests`), or an active genesis entropy ceremony pin (`genesis_pinned_peers` on both requester and provider sides, with a 30 s `GENESIS_PROVIDER_PIN_WINDOW` refreshed on `Reveal` and cleared on `Verify`).
4. **3-strike `libp2p::ping` half-open cleanup & multi-connection deregistration fix (#111 C8):**
   - `NatState::ping_failures` counts consecutive `ping::Failure::Timeout` / `Other` events per `ConnectionId` (resetting on `Ok(rtt)` and ignoring `Unsupported`). On the **3rd consecutive failure**, `sbd` logs one `WARN` and calls `swarm.close_connection(cid)`.
   - `SwarmEvent::ConnectionClosed` now cleans up per-`ConnectionId` state unconditionally, but calls `peer_manager.deregister`, clears `last_app_pong`, and schedules favored-peer reconnects **only when `num_established == 0`** — closing the Issue #69 multi-connection limitation so DCUtR closing a redundant relayed circuit never drops the upgraded direct peer.

### 2.3 Configuration System (`src/daemon/config.rs`)
- **TOML-based**: Settings stored in `~/.starbitrage/config.toml`.
- **Sensible & Partial-Section Defaults (Fix S1A, #119)**: The daemon runs with safe defaults if no config is present, and struct-level `#[serde(default)]` on `Config`, `DaemonConfig`, `NodeConfig`, `ApiConfig`, `NetworkConfig`, `ReputationTunables`, and `WebConfig` (six top-level TOML sections; `[web]` added in v0.10.0 / #16) ensures that partial TOML sections (for example, `[daemon]` setting only `data_dir`) inherit `Default` per omitted key.
- **Hierarchy**: CLI flags > Config file > Defaults.
- **Forward migration**: On every startup, after `Config::load()` succeeds, `apply_config_migration()` (`src/daemon/migration.rs`) backfills any keys present in the defaults but absent from the user's file. Comments, existing values, and key ordering are preserved. A backup (`config.toml.pre-<version>`) is created before any modification. See §2.3a.

#### Config Fields (all phases)

| Section | Field | Default | Description |
|---|---|---|---|
| `[daemon]` | `data_dir` | `~/.starbitrage` | Data directory for keys, peer store, database, etc. |
| `[daemon]` | `log_level` | `"info"` | Tracing log level (`trace`/`debug`/`info`/`warn`/`error`) |
| `[daemon]` | `pid_file` | `"sbd.pid"` | Path to write the daemon PID (`Config::pid_file_path()`): relative paths resolve inside `data_dir` (`{data_dir}/sbd.pid`), tilde/absolute paths resolve as written (`--system` sets `"/run/starbitrage/sbd.pid"`), and an empty or whitespace-only string disables PID writing with zero warnings. Issues #38, #119. |
| `[daemon]` | `database_path` | *(absent)* | Optional explicit SQLite database path. If absent, defaults to `{data_dir}/starbitrage.db`. Relative paths resolved relative to `data_dir`; tilde expansion supported. Phase 4. |
| `[node]` | `node_type` | `"homestar"` | `"homestar"` or `"fallow"` |
| `[node]` | `bootstrap` | *(deprecated)* | **Deprecated and ignored since 0.7.0.** Legacy configs that still set it load successfully and emit a deprecation warning after logging is initialized. GC-style capacity is configured through `[network]` keys. |
| `[network]` | `listen_addrs` | `["/ip4/0.0.0.0/tcp/4001"]` | libp2p listen multiaddresses |
| `[network]` | `bootstrap_nodes` | `[]` | Bootstrap node multiaddresses; empty → hardcoded Galactic Center list used only on first start or fallback. An empty list is **not** an offline/isolation switch — to keep a test node from ever reaching production, point it at a dead loopback address instead (see README.md). A dedicated opt-out is tracked as issue #97. |
| `[network]` | `max_peers` | `50` | Static ceiling on simultaneous peer connections. The live enforced cap is bandwidth-derived and clamped to `[floor, max_peers]`, where `floor = min(max_peers, max(10, rotating_slots + 1))`; see §5.5. |
| `[network]` | `peer_store_file` | `"peers.json"` | Peer persistence file (relative to `data_dir` if not absolute) |
| `[network]` | `dht_refresh_interval_secs` | `300` | Seconds between periodic DHT random-walk refreshes. Publicly reachable stable nodes often set this to 60. |
| `[network]` | `reconnect_initial_delay_secs` | `5` | Initial backoff before first favored-peer reconnect attempt |
| `[network]` | `reconnect_max_delay_secs` | `300` | Maximum backoff cap between reconnect attempts |
| `[network]` | `reconnect_interval_secs` | `5` | Interval for the reconnect scheduler to check pending reconnects |
| `[network]` | `relay_enabled` | `true` | Enable Circuit Relay v2 server (all nodes relay by default). Issue #47. |
| `[network]` | `favored_peers` | `[]` | Favored peer multiaddresses with persistent reconnect. Favorites never occupy rotating slots. Issue #47. |
| `[network]` | `re_attest_timeout_secs` | `604800` (7 days) | Max time an unreachable genesis-certificate owner has to re-attest before the certificate is marked `unverified-stale`. Issue #80. |
| `[network]` | `budget_mbps` | *(absent / unset)* | Optional user-configured bandwidth budget in Mbps; unset = capacity probing. Measurement can only lower the effective cap, never raise it above the budget. Issue #89 U6. |
| `[network]` | `available_default_mbps` | `1.0` | Conservative default for measured link capacity before any observations exist. Issue #85. |
| `[network]` | `cap_recompute_window_secs` | `30` | Window over which observed throughput is averaged for cap derivation; also the disproportionate-share measurement window (no separate key exists for the latter). Issue #85. |
| `[network]` | `min_settling_interval_secs` | `5` | Minimum seconds between cap recomputations, to dampen oscillation. Issue #85. |
| `[network]` | `active_defer_secs` | `5` | Seconds a connection must be idle before it is prune-eligible. Issue #82. |
| `[network]` | `reserved_floor` | `0` | Target reserved slots for favored peers; clamped to `cap − rotating_slots`. Issue #82. |
| `[network]` | `disproportionate_share_threshold` | `0.5` | Fraction of the effective budget that triggers a disproportionate-share anomaly log. Issue #85. |
| `[network]` | `keepalive_interval_secs` | `20` | Seconds between periodic application-level keep-alive `Ping` messages on standing connections (must be > 0). Lowered from `60` in 0.8.0 to keep consumer/cloud NAT mappings alive. Issues #79, #111. |
| `[network]` | `idle_close_threshold_secs` | `100` | Seconds without an application-level `Pong` on a standing connection before it is explicitly closed (5 × 20 s missed keep-alives; must be > 0; was `300` before 0.8.0). libp2p-level ping traffic does not count. Issues #79, #111. |
| `[network]` | `max_relay_reservations` | `3` | Maximum simultaneous outbound Circuit Relay v2 **client** reservations (`active + pending`) held on `relay_capable` peers for inbound NAT reachability. `0` is valid and disables outbound client reservations (independent of `relay_max_*` server limits). Issue #111. |
| `[network]` | `external_addrs` | `[]` | Operator-declared concrete external multiaddresses (`host + /tcp/<port>`, IPv4/IPv6/DNS, non-unspecified, port > 0). Confirmed on `Swarm` at startup so public relay servers behind static NAT/DNS populate `Reservation.addrs` and promote `KadMode::Auto` to `Server`. Issue #111. |
| `[network]` | `relayed_circuit_idle_secs` | `5` | Seconds an idle on-demand `/p2p-circuit` relayed connection stays open before `sbd` actively closes it (must be > 0). Issue #111. |
| `[network]` | `inbound_handshake_timeout_secs` | `10` | Deadline in seconds for a staged connection in `PreHandshakePeers` to complete the Starbitrage handshake before `sbd` disconnects it (must be > 0). Issue #102. |
| `[network]` | `max_pending_pre_handshake` | `32` | Maximum simultaneous pre-handshake inbound non-favored connections, enforced in both `libp2p::connection_limits` (`max_pending_incoming`) and `PreHandshakePeers` (must be > 0). Issue #102. |
| `[network]` | `bootstrap_fallback_secs` | `30` | Deadline for the known-peer startup dial round before falling back to the bootstrap list; also the runtime-recovery threshold when disconnected. Issue #89 U3. |
| `[network]` | `peer_save_interval_secs` | `300` | Seconds between periodic writes of `peers.json`. In addition to the save at clean shutdown. Issue #89 U3. |
| `[network]` | `kad_mode` | `"auto"` | Kademlia mode: `"auto"`, `"server"`, or `"client"`. Issue #89 U2. |
| `[network]` | `relay_max_reservations` | `128` | Maximum relay reservations this node will hold simultaneously. Set to 0 to disable relay serving. Issue #89 U2. |
| `[network]` | `relay_max_circuits` | `16` | Maximum relay circuits this node will serve simultaneously. Set to 0 to disable relay serving. Issue #89 U2. |
| `[network]` | `auto_favored_max_share` | `0.5` | Maximum share (0.0–1.0) of the live cap that may be held by auto-favored peers. Issue #89 U4. |
| `[network]` | `capacity_probe_interval_secs` | `600` | Seconds between capacity probe attempts when no budget is configured. Issue #89 U6. |
| `[network]` | `capacity_probe_hold_secs` | `300` | Seconds to hold a raised capacity probe before evaluating it. Issue #89 U6. |
| `[network]` | `capacity_probe_step` | `1.25` | Multiplicative step for capacity probes; must be > 1.0. Issue #89 U6. |
| `[network]` | `capacity_health_window_secs` | `30` | Duration of the health window used to detect congestion (timeouts, RTT inflation). At most one ceiling-lowering step is taken per window. Issue #96. |
| `[network]` | `capacity_min_peers` | *(absent / unset)* | Optional override raising the peer-cap floor above `min(max_peers, max(10, rotating_slots + 1))`. Issue #96. |
| `[network]` | `rotating_slots` | `3` | Slots reserved for short-lived connections and new peers; favorites never occupy them. Issue #89 U5. |
| `[network]` | `rotation_settle_secs` | `600` | Seconds before a peer matures out of its rotating slot. Issue #89 U5. |
| `[network]` | `long_held_min_secs` | `3600` | Minimum tenure before an ordinary peer can be evicted to free a rotating slot. Issue #89 U5. |
| `[reputation]` | *(17 fields)* | see §5.1 | Peer reputation/promotion engine tunables. Issue #79. |
| `[api]` | `unix_socket` | `~/.starbitrage/sbd.sock` | Unix socket path for JSON-RPC API |
| `[web]` | `enabled` | `false` | Opt-in built-in read-only HTTP + WebSocket Star System Visualizer (`sbd --web` overrides to `true`). Issue #16. |
| `[web]` | `listen_addr` | `"127.0.0.1:8080"` | TCP `ip:port` bind address when enabled (`0` = OS-assigned ephemeral; `--web-listen <ADDR:PORT>` overrides and implies `--web`). Issue #16. |
| `[web]` | `cors_origins` | `[]` | Allowed cross-origin `Origin` headers for standalone `web/` deployments (`[]` = same-origin only; `["*"]` or explicit `http(s)://` origins without trailing slash). Issue #16. |

**Example `~/.starbitrage/config.toml`:**
```toml
[daemon]
data_dir = "~/.starbitrage"
log_level = "info"
pid_file = "sbd.pid"          # #119: resolved inside data_dir; "" disables; --system uses /run/starbitrage/sbd.pid
# database_path = "/path/to/starbitrage.db"  # Phase 4: optional; defaults to {data_dir}/starbitrage.db

[node]
node_type = "homestar"
# bootstrap = false           # DEPRECATED since 0.7.0 — ignored if present

[api]
unix_socket = "~/.starbitrage/sbd.sock"

[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []          # empty → use hardcoded bootstrap list on first start / fallback
max_peers = 50
peer_store_file = "peers.json"
dht_refresh_interval_secs = 300
kad_mode = "auto"
relay_max_reservations = 128
relay_max_circuits = 16
reconnect_initial_delay_secs = 5
reconnect_max_delay_secs = 300
reconnect_interval_secs = 5
relay_enabled = true
max_relay_reservations = 3
external_addrs = []
relayed_circuit_idle_secs = 5
inbound_handshake_timeout_secs = 10
max_pending_pre_handshake = 32
keepalive_interval_secs = 20
idle_close_threshold_secs = 100

[web]
enabled = false
listen_addr = "127.0.0.1:8080"
cors_origins = []
```

#### 2.3a Config Forward Migration (`src/daemon/migration.rs`)

Runs on every daemon startup, immediately after `Config::load()` returns (before tracing is initialised). It uses `toml_edit` to compare the on-disk file against the canonical defaults and insert any missing keys without touching existing values or comments.

- **First run** (no config file): writes a complete commented default config to `~/.starbitrage/config.toml`.
- **All keys present**: file is not touched (mtime unchanged, no backup created).
- **Missing keys**: creates `config.toml.pre-<version>` backup, then appends the missing keys atomically (temp-file + rename). On a minimal config, migration backfills **53** optional keys (`33` `[network]` + `3` `[web]` + `17` `[reputation]`).

The migration report (list of inserted key paths) is logged at `INFO` level.

### 2.4 API Server (Unix Socket)
- The daemon listens on a Unix socket (`~/.starbitrage/sbd.sock`) for local administrative commands.
- **Protocol**: JSON-RPC 2.0.
- **Status**: Fully functional in Phase 2.

#### Supported Methods

**`node.status`** — Returns current daemon state.
```json
// Request
{ "jsonrpc": "2.0", "id": 1, "method": "node.status", "params": {} }

// Response (0.10.1 / Issues #16, #111, #102, #112, #116: unified protocol 1.1.0, floor 1.0.0;
// active_relay_addrs maintains exact parity with relay_reservations across multi-IP/DNS relays)
{
  "jsonrpc": "2.0", "id": 1,
  "result": {
    "peer_id": "12D3KooW...",
    "peer_count": 3,
    "version": "0.10.1",
    "protocol_version": "1.1.0",
    "nat_status": "Private",             // "unknown" | "Public(<addr>)" | "Private"
    "reachability": "outbound-only",     // "unknown" | "direct" | "hole-punched" | "outbound-only"
    "relay_reservations": 1,             // live ReservationManager active count
    "relay_reservations_max": 3,         // configured max_relay_reservations
    "active_relay_addrs": [
      "/dns4/starbitrage.roguesignal.io/tcp/4001/p2p/12D3KooW.../p2p-circuit/p2p/12D3KooW..."
    ],
    "pending_pre_handshake": 0           // live PreHandshakePeers staging depth (#102)
  }
}
```

**`node.peers`** — Returns all tracked peers in `PeerManager` (including known `relay-only` peers whose on-demand circuit is currently idle-closed and address-less retained peers; pre-handshake crawlers in `PreHandshakePeers` are structurally absent).
```json
// Request
{ "jsonrpc": "2.0", "id": 2, "method": "node.peers", "params": {} }

// Response (Issues #111, #117, #125: active connection_type is null when Disconnected;
// last_connection_type retains the last established transport across circuit idle-close & restarts)
{
  "jsonrpc": "2.0", "id": 2,
  "result": [
    {
      "peer_id": "12D3KooW...",
      "state": "Connected",                // "Connected" | "Disconnecting" | "Disconnected"
      "is_favored": false,                 // Issue #47: user-configured favored peer flag
      "is_auto_favored": false,            // Issue #89 U4: reputation-promoted favored peer flag
      "connection_type": "direct",         // Issues #47, #125: active transport ("direct" | "relayed" | "hole-punched"), or null when state != "Connected"
      "last_connection_type": "direct",    // Issue #125: persisted history ("direct" | "relayed" | "hole-punched" | null); matches connection_type while Connected
      "reachability": "direct",            // Issues #111, #117: "direct" | "hole-punched" | "relay-only" | "unknown"
      "connected_at_secs_ago": 120
    },
    {
      "peer_id": "12D3KooW...",
      "state": "Disconnected",
      "is_favored": false,
      "is_auto_favored": false,
      "connection_type": null,             // Issue #125: always null while Disconnected/Disconnecting (never a stale "direct" fallback)
      "last_connection_type": "relayed",   // Issue #125: retained from the last live /p2p-circuit connection
      "reachability": "relay-only",
      "connected_at_secs_ago": null
    }
  ]
}
```

**`sb node status`** — CLI command (Issues #47, #111, #102, #112). Calls `node.status` and renders all versioned fields (with safe default fallbacks if fields are omitted):
```
Peer ID:            12D3KooW...
Version:            0.10.1
Protocol:           1.1.0
Reachability:       outbound-only
NAT Status:         Private
Relay Reservations: 1/3
  Circuit:          /dns4/starbitrage.roguesignal.io/tcp/4001/p2p/12D3KooW.../p2p-circuit/p2p/12D3KooW...
Pending Pre-Handshake: 0
Connected Peers:    3
```

**`sb node peers`** — CLI command (Issues #47, #111, #112, #117, #125). Calls `node.peers` and formats a 4-column table (`{:<52}  {:<34}  {:<12}  {}` with a `111`-character `-` separator — widened from 14 to 34 chars in #125 so the 33-char `disconnected (last: hole-punched)` cell never mashes `Reachability`) plus `Total known peers: N (M connected)`. Renders `<type> (connected)` when `state == "Connected"`, `disconnected (last: <type>)` when disconnected with `last_connection_type` (or a legacy non-null `connection_type` fallback), and plain `disconnected` when no history exists:
```
Peer ID                                               Connection                          Reachability  Favored
---------------------------------------------------------------------------------------------------------------
12D3KooWA1b2C3d4E5f6G7h8J9k0L1m2N3p4Q5r6S7t8U9v0W1x2  direct (connected)                  direct        favored
12D3KooWZ9y8X7w6V5u4T3s2R1q0P9n8M7k6J5h4G3f2E1d0C9b8  disconnected (last: relayed)        relay-only
Total known peers: 2 (1 connected)
```

### 2.5 Peer Manager (`src/daemon/peers.rs`)
The `PeerManager` tracks all known and connected peers across the connection lifecycle.

**Responsibilities:**
- **Connection state tracking**: Maintains `PeerConnectionState` (`Connected` → `Disconnecting` → `Disconnected`) for each peer.
- **Handshake-gated admission & max-peer enforcement** (Issue #102): `ConnectionEstablished` stages connections in `PreHandshakePeers` (`src/daemon/nat.rs`, bounded by `max_pending_pre_handshake = 32` and `inbound_handshake_timeout_secs = 10`), consuming **zero** `PeerManager` slots, zero reputation entries, and zero `peers.json` eligibility before handshake completion. `is_at_limit()` and `favorites_at_capacity()` are enforced in `promote_handshaked_peer()` **at handshake-completion time**; favored peers are admitted only into non-rotating capacity (`cap − rotating_slots`).
- **Favored peer support** (Issue #47): Peers can be flagged `is_favored = true` via `register_favored()` or `mark_as_favored()`. Favored peers receive persistent exponential-backoff reconnect and are protected from eviction for rotating slots. Configured via `[network] favored_peers`.
- **Favored peer deduplication & startup config merge** (Issues #60, #108 Ruling 3A): `parse_favored_peers()` (`src/daemon/peers.rs`) processes `[network] favored_peers` at startup with exact-string deduplication (identical multiaddr strings emit `WARN "Duplicate favored_peer entry — skipping"` and are dropped; distinct multiaddrs for the same PeerId are accepted). After `PeerManager::load` and `set_config_addrs`, `PeerManager::merge_startup_config_peers(&favored_peer_addrs, &bootstrap_peer_addrs, self_id)` upserts every configured favored peer (ignoring `self_id`) in `PeerConnectionState::Disconnected` with `is_favored = true` and `is_auto_favored = false` (preserving existing `score` and metadata while never inflating `connected_count()`), and merges `bootstrap_nodes` multiaddrs **only** onto `PeerInfo` rows that already exist in `peers.json` (preserving Issue #89 U3 bootstrap deferral for unknown bootstrap nodes).
- **Address tracking**: Known multiaddresses are stored per peer for reconnection dialing.
- **Phase 3 — Handshake state**: `HandshakeState` (`Pending` → `Complete` | `Failed`) is tracked per peer. Only `Connected` + `Complete` peers are returned by `handshaked_peers()` and eligible for announcements.
- **Phase 3 — Peer metadata, reachability & connection history**: `node_type`, `peer_software_version`, `reachability` (`PeerReachability`: `Unknown` | `Direct` | `HolePunched` | `RelayOnly`, serialized kebab-case in `peers.json` and `node.peers`), and `last_connection_type: Option<String>` (`"direct"` | `"hole-punched"` | `"relayed"`, Issue #125 Ruling 2A) are tracked on `PeerInfo`. At handshake promotion, `classify_active_connection_type` inspects `nat.peer_connections` (priority `HolePunched > Direct > Relayed`) so inbound and outbound direct/relayed links record both the active `connection_types` entry and `PeerInfo::last_connection_type`; DCUtR upgrades update both to `"hole-punched"`, partial `ConnectionClosed` events (`num_established > 0`) recompute from surviving links, and secondary `Dcutr::Err` or inbound-circuit events never downgrade a peer holding a standing link (`handle_dcutr_settled_failure`). When the last connection closes (`num_established == 0`), the active `connection_types` entry is cleared (`node.peers` emits `"connection_type": null`) while `last_connection_type` persists. Outbound direct-TCP handshake completions mark the dialed peer `PeerReachability::Direct` (#117), while relayed `/p2p-circuit` completions preserve `RelayOnly`. Non-favored `RelayOnly` peers are skipped by background startup-mesh and runtime-recovery dials (`is_startup_mesh_dialable`) so on-demand circuits do not churn.
- **Peer score mirror**: `PeerScore { value: i32 }` (default `INITIAL_PEER_SCORE = 100`) mirrors the live `ReputationEngine` quality score (`[0.0, 1.0]` scaled to `[0, 100]` via `sync_peer_score`) for lowest-score-first pruning and rotating-slot eviction.

**Persistence (`peers.json`):**
- `PeerManager::save(path)` serializes durable peer attributes (`peer_id`, `addrs`, `score`, `node_type`, `peer_software_version`, `is_favored`, `is_auto_favored`, `reachability`, `last_connection_type`) to JSON, gated by Issue #102's defense-in-depth persistence filter: a peer is written **only** if `is_favored || node_type.is_some() || handshake_state == HandshakeState::Complete`, guaranteeing scanners/crawlers never persist. Saves happen on clean shutdown and periodically every `peer_save_interval_secs` (issue #89 U3).
- `PeerManager::load(path, max_peers)` restores peers on startup. Connection state and handshake state both reset on load. If a loaded (or newly announced — fix S1a) peer has `reachability == Unknown` and **all** of its stored addresses are `/p2p-circuit` addresses, `reachability` is inferred as `RelayOnly`. Legacy files that still contain `is_bootstrap` or omit `reachability` / `last_connection_type` load cleanly via `#[serde(default)]` (#125).
- Missing file → fresh start (not an error). Corrupt JSON → warning logged, empty peer list.

### 2.5a Scope-Matched Peer Address Filtering (`src/daemon/addr_filter.rs`, Issues #96, #111, #113)

Learned peer addresses are classified into an `AddrScope` — `Loopback`, `Unspecified`, `LinkLocal`, `Multicast`, `Private` (RFC1918 `10/8`, `172.16/12` incl. Docker bridges, `192.168/16`, CGNAT `100.64/10`, RFC 2544 benchmarking space `198.18.0.0/15` used by cloud NAT gateways and benchmark interfaces [#113], IPv6 ULA `fc00::/7`), `Public` (including RFC 5737 documentation blocks `192.0.2.0/24`, `198.51.100.0/24`, `203.0.113.0/24` used by unit/Docker-NAT fixtures), `Dns`, or `Unknown` — with `/p2p-circuit` addresses classified by their **relay prefix** (everything before `/p2p-circuit`):

- **Never stored or gossiped when learned remotely**: `Loopback` (`127.0.0.0/8`, `::1`, `/dns*/localhost`, loopback-relay circuits), `Unspecified` (`0.0.0.0/8`, `::`, `255.255.255.255`), `LinkLocal` (`169.254.0.0/16`, `fe80::/10`), `Multicast` (`224.0.0.0/4`, `ff00::/8`).
- **Always storable and gossipable on any connection scope**: `Public` and `Dns` addresses, including `/p2p-circuit` addresses through a `Public`/`Dns` relay (`is_globally_routable(addr) == true`).
- **Scope-matched `Private` / LAN addresses (#111 A4)**: `is_storable_for_connection(addr, conn_remote_addr)` and `is_gossipable_to_peer(addr, recipient_remote_addr)` admit `AddrScope::Private` candidates (including private-relay circuits) **only when the connection itself is `AddrScope::Private`**. Over a `Public` connection — or a circuit relayed through a `Public` relay — private/Docker/CGNAT/ULA addresses are rejected, preventing RFC1918/Docker container IPs from leaking into public `peers.json` files while preserving LAN play.
- **Global Kademlia exclusion**: `is_gossipable(addr)` was re-baselined in 0.8.0 to `is_globally_routable(addr)` (`Public`/`Dns` only), and `dial_candidates()` feeds Kademlia strictly via `is_gossipable(addr) && !is_relayed_addr(addr)` — neither private addresses nor any `/p2p-circuit` addresses ever enter `kad.add_address`.
- **Operator provenance exception**: explicit operator config addresses (`favored_peers` and effective `bootstrap_nodes`) registered via `PeerManager::set_config_addrs()` bypass storage/prune filters (so loopback test meshes work), though third-party `Announce` ingestion has no config bypass and private config addresses are never gossiped to public peers.
- **Enforcement seams**:
  1. `identify::Config::with_cache_size(0)` disables libp2p-identify's unfiltered peer-address cache (#100 root cause), and pre-handshake `Identify` listen addresses are staged via `PreHandshakePeers::stage_identify_addrs` (capped at `MAX_STAGED_IDENTIFY_ADDRS = 16`, scoped against `entry.remote_addr`); post-promotion `Identify` listen-addr pushes are ignored in favor of signed announcements.
  2. `PeerManager::update_from_announcement_scoped` filters announced addresses against the announcing sender's connection scope.
  3. Outgoing announcements (`broadcast_announcement`, `send_announce_to_target_once`, `seed_known_peers_to_new_peer`) filter addresses **per recipient** via `is_gossipable_to_peer`.
  4. Startup prune `PeerManager::prune_unroutable_scoped(has_local_lan_scope)` strips learned loopback/unroutable addresses everywhere and strips learned private/Docker/RFC 2544 `198.18.0.0/15` addresses on public nodes (`has_local_lan_scope == false`, derived from `listen_addrs`) while keeping `Private` addresses on LAN-scoped nodes. Under Issue #108 Ruling 3A, address-less `PeerInfo` records are **retained** (`addrs: []`, `removed_peers == 0`) rather than dropped so `score`, `node_type`, `peer_software_version`, `reachability`, `last_connection_type`, and favored flags survive restarts and inbound NAT reconnects (Issue #102's `save()` gate governs disk persistence).

### 2.6 High-Capacity / Galactic Center Configuration
There is no special "bootstrap mode" in code. A node that serves the same role as the old Galactic Center bootstrap node differs from an ordinary node only in its `[network]` configuration:

```toml
[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
external_addrs = ["/dns4/starbitrage.roguesignal.io/tcp/4001"]  # or concrete public /ip4/<IP>/tcp/4001
max_peers = 500
budget_mbps = 100
kad_mode = "server"
relay_enabled = true
relay_max_reservations = 1024
relay_max_circuits = 512
rotating_slots = 50
dht_refresh_interval_secs = 60
```

- `kad_mode = "server"` pins Kademlia to Server mode so the node answers DHT queries immediately.
- `relay_max_*` raise the Circuit Relay limits to serve many NATed peers.
- `max_peers`, `budget_mbps`, and `rotating_slots` give the node enough capacity to accept and rotate a large peer set.
- The live cap is still bandwidth-derived and clamped to `max_peers`; the node must be given a real `budget_mbps` (or time to probe) to use that capacity.
- With `rotating_slots = 50`, the peer-cap floor and cold start (§5.5) are both **51** (`max(10, rotating_slots + 1)`), not the default 10 — this is intentional (issue #96, ruling 3/4, step 6b PL reconciliation), not a misconfiguration.

Regular nodes with an empty `bootstrap_nodes` list use the hardcoded Galactic Center address at `starbitrage.roguesignal.io` only on first start or as a fallback when all known peers fail. An empty list is not an isolation switch for test nodes — see the `bootstrap_nodes` row in §2.3 and issue #97.

---

## 2.7 Handshake & Reachability Protocol (`src/daemon/handshake.rs`, `src/daemon/protocol.rs`)

The Starbitrage handshake is a mandatory version- and reachability-negotiation step that runs after `libp2p` Identify completes, while the connection is staged in `PreHandshakePeers` (#102). It uses `libp2p::request_response` on `/starbitrage/handshake`, paired with `/starbitrage/reachability` for async dial-back verdicts (#111).

**Ordering (HSK-002 + #102 + #111):**
```
ConnectionEstablished
  ├── staged in PreHandshakePeers (0 PeerManager slots, deadline = inbound_handshake_timeout_secs)
  └── (dialer only) peer added to pending_identify set
identify::Event::Received
  ├── stage scope-filtered listen addrs in PreHandshakePeers (up to 16 addrs)
  └── (dialer) remove from pending_identify → send HandshakeRequest (1.1.0 payload, floor 1.0.0)
HandshakeRequest received (listener)
  ├── check handshake_compatible(PROTOCOL_VERSION, MIN_PROTOCOL_VERSION, request.protocol_version, request.min_compatible)
  │     └── if incompatible: send Reject(UPGRADE_REQUIRED, MIN_PROTOCOL_VERSION), defer disconnect until ResponseSent
  ├── promote_handshaked_peer() (enforces max_peers / favorite_capacity admission gate)
  ├── settle reachability_verdict inline (OutboundOnly → UnreachablePromptRelay) or Ack(ProbePending) + async dial-back
  └── broadcast_announcement() + seed_known_peers_to_new_peer() (paced ≥ 45 ms)
HandshakeResponse::Ack received (dialer)
  ├── mutual handshake_compatible() check; promote_handshaked_peer() or disconnect
  ├── if direct non-relayed TCP dial: mark peer PeerReachability::Direct (#117)
  ├── apply reachability_verdict to self-state (UnreachablePromptRelay → pin Kad Client + drive ReservationManager)
  └── broadcast_announcement() + seed_known_peers_to_new_peer() (paced ≥ 45 ms)
```
The listener side waits for the dialer's request; it does not initiate.

**Version Compatibility Window (Unified Wire Protocol, `1.0.0` hard cutover at #112 A4; minor bump to `1.1.0` at v0.10.0 [issue #16] adds `/starbitrage/galaxy` + `/starbitrage/system`, capability-gated via `supports_galaxy_v1_1`):**
> **Updated by issue #112 (v0.9.0) and issue #16 (v0.10.0) — unified `1.1.0` versionless `/starbitrage/*` wire suite.**
> All ten libp2p stream protocol IDs (`src/daemon/protocol.rs` defines 7 constants,
> `transport.rs` registers `/starbitrage/identify` and `/starbitrage/kad`,
> `keepalive.rs` defines `/starbitrage/disconnect`) carry no per-protocol version suffix;
> compatibility is negotiated once on `HandshakePayload.protocol_version`
> (`PROTOCOL_VERSION = "1.1.0"`, `MIN_PROTOCOL_VERSION = "1.0.0"`). Outbound
> `/starbitrage/galaxy` and `/starbitrage/system` streams are capability-gated
> via `supports_galaxy_v1_1` so `v0.10.0` and `v0.9.x` peers interoperate.
- Versions are parsed strictly as canonical `major.minor.patch` triples (`strict_semver()`, rejecting leading `v` prefixes, pre-release suffixes, and build metadata) and checked bidirectionally via `protocol::handshake_compatible()`: major versions must match, `is_compatible()` enforces the 3-minor-version window (`their_minor + 2 >= my_minor`, so `1.0.0` is forward-compatible with `1.2.0`), and each peer's declared `min_compatible` floor must admit the other.
- Cross-major peers (such as `2.0.0` or `3.0.0`) fail `handshake_compatible()` and receive `HandshakeResponse::Reject(RejectPayload { reason: "UPGRADE_REQUIRED", required_version: "1.0.0" })` (waiting for `ResponseSent` before disconnecting so the rejection flushes cleanly), while legacy pre-rebrand stream paths fail multistream-select outright.
- **Serde wire compatibility:** All five reachability extension fields on `HandshakePayload` carry `#[serde(default)]` (while the four core fields do not, and `HandshakePayload` omits `deny_unknown_fields`), ensuring clean `UPGRADE_REQUIRED` decoding across minor/major handshake frames.

**Handshake Reachability Negotiation, Outbound Direct Marking & Async Dial-Back (#111 A2, #117):**
- `HandshakePayload` carries:
  - Core fields (required): `protocol_version`, `software_version`, `min_compatible`, `node_type` (`"homestar"` or `"fallow"`).
  - Dialer extension fields (`#[serde(default)]`): `reachability_intent` (`ReachabilityIntent::Auto` when `listen_addrs` is non-empty, `OutboundOnly` when `listen_addrs = []`), `claimed_listen_port: Option<u16>` (first concrete non-zero TCP listen port), and `relay_capable: bool` (`relay_enabled && relay_max_reservations > 0 && relay_max_circuits > 0 && !listen_addrs.is_empty()`).
  - Listener extension fields (`#[serde(default)]`): `observed_ip: Option<String>` (swarm-observed remote IP) and `reachability_verdict: Option<ReachabilityVerdict>`.
- **Inline 1-RTT settlement:**
  - Relayed inbound connection (`/p2p-circuit`): `reachability_verdict = None`, zero dial-backs.
  - `OutboundOnly` intent or `claimed_listen_port` absent/`0`: listener settles `Some(ReachabilityVerdict::UnreachablePromptRelay)` inline in `HandshakeResponse::Ack`, marks the peer `PeerReachability::RelayOnly`, marks any relayed circuits `dcutr_done`, and launches **zero** dial-backs.
  - Already known `Direct`/`HolePunched`: listener answers `Some(ReachabilityVerdict::DirectReachable)`.
- **Async 2-attempt observed-IP dial-back (`ProbePending` → `/starbitrage/reachability`):**
  - When a direct inbound peer sends `ReachabilityIntent::Auto` with a concrete `claimed_listen_port`, the listener replies `Ack(ProbePending)` immediately in 1 RTT (never blocking the handshake on SYN timeouts) and launches an async dial-back strictly to `<observed_connection_ip>/tcp/<claimed_listen_port>/p2p/<peer>` (`PeerCondition::Always`, `allocate_new_port()`), tracked by exact probe `ConnectionId` (anti-amplification: gossiped or peer-claimed IPs are **never** dialed).
  - Each attempt has a **4-second hard deadline** (`dial_back_timeout = 4s`). If Attempt 1 fails or times out, a **1-second backoff** schedules Attempt 2.
  - **Zero penalty:** Failed dial-back probes are intercepted in `OutgoingConnectionError` (and the 4 s timeout sweep) *before* `ReputationEngine`, `CapacityController`, and `BootstrapFallbackState`, incurring zero hard/soft errors, zero capacity congestion/failures, and zero bootstrap-fallback effects.
  - If an attempt connects, the temporary probe `ConnectionId` is queued in `probe_close_pending` (closed on the next 1 s maintenance tick after the notice flushes, taking 0 `PeerManager` slots and running 0 duplicate handshakes), the peer is marked `PeerReachability::Direct`, and `ReachabilityNotice { verdict: DirectReachable, tested_addr, relay_available }` is sent over `/starbitrage/reachability`. If both attempts fail, the peer is marked sticky `PeerReachability::RelayOnly` for the connection's lifetime and receives `ReachabilityNotice { verdict: UnreachablePromptRelay, tested_addr, relay_available }`.
  - **Anti-spoof gate:** The dialer records peers that returned `Ack(ProbePending)` in `NatState::awaiting_verdict_from` and ignores unsolicited `ReachabilityNotice` messages (`ReachabilityAck { ok: false }`).

**Wire format & timeouts:**
All frames use a 4-byte big-endian length prefix followed by a JSON payload (max 64 KiB, zero-length rejected). `HandshakeCodec` uses a 30 s request timeout; `ReachabilityCodec` (`/starbitrage/reachability`) uses a 10 s request timeout.

**HSK-003 & #102 cleanup:** Any handshake rejection or `OutboundFailure`/`InboundFailure` purges the staged `PreHandshakePeers` entry and disconnects the peer with zero `PeerManager` entries.

---

## 2.8 Node Announcement Protocol (`/starbitrage/announce`)

After any successful handshake completion, the completing node sends a **signed** announcement to every currently connected and handshaked peer. This is a "new neighbor" gossip step: peers learn about new nodes without needing a direct connection.

> **Updated by issue #80 — signed Announce / identity binding.** The wire
> payload is still `AnnouncementPayload`, but it is now wrapped in a
> `SignedAnnouncement { payload, node_pubkey: [u8; 32], signature: [u8; 64] }`
> (`src/daemon/protocol.rs`). The receiving daemon:
> 1. Verifies `signature` over the canonical encoding of `payload` with
>    `node_pubkey` (`protocol::verify_announcement_signature`).
> 2. Verifies the claimed `peer_id`↔`node_pubkey` binding (`verify_announce_binding`
>    in `sbd.rs`), including checking any supplied rotation chain against
>    previously known pubkeys for that PeerId.
> 3. On failure (bad signature, bad binding, unattested key change, replayed/
>    superseded rotation record), reports a hard-error-class `SuspicionSignal`
>    to the reputation engine (§5.2) — which lowers the sender's score — and
>    does not update `PeerManager` from the announcement.

**Payload (signed under Ed25519 domain `"starbitrage/announce"`, #112 A2):**
```json
{
  "peer_id": "12D3KooW...",
  "node_type": "homestar",
  "software_version": "0.10.1",
  "listen_addrs": ["/ip4/203.0.113.10/tcp/4001/p2p/12D3KooW.../p2p-circuit/p2p/12D3KooW..."]
}
```

**v0.8.0 Announcement Propagation, Author-Signed Forwarding & 45 ms Outbound Pacing (#111 + S1–S3):**
- **Per-recipient address scoping:** `broadcast_announcement` and `send_announce_to_target_once` filter `listen_addrs` against each recipient's connection scope via `is_gossipable_to_peer` (so private LAN addresses are announced only to private-link peers, while public direct and public-relay `/p2p-circuit` addresses go to all peers).
- **Relay reservation self-announcements:** When a NAT'd node's `/p2p-circuit` listener comes up (`SwarmEvent::NewListenAddr` for a relayed address, normalized with trailing `/p2p/<self>`), on 3/4-TTL reservation renewal, or when a relay disconnects and rotates, `sbd` broadcasts a fresh self-announcement carrying its current `/p2p-circuit/p2p/<self>` addresses.
- **1-hop re-gossip, cached author-signed forwards & late-joiner seeding (S1b):**
  - `NatState::cached_self_announcements` caches each peer's latest verified author-signed self-announcement (`sender.to_string() == payload.peer_id`).
  - When `apply_signed_announcement` adds at least one new storable address for a peer (e.g. a NAT'd peer's newly reserved `/p2p-circuit` address), the receiver re-gossips the updated peer 1 hop to other handshaked peers.
  - When a new peer completes its handshake, `seed_known_peers_to_new_peer` seeds up to `SEED_ANNOUNCEMENT_MAX_PEERS = 8` existing handshaked or `RelayOnly` peers so late joiners learn about NAT'd peers that announced earlier.
  - Both 1-hop re-gossip and late-joiner seeding prefer forwarding the **cached author-signed `SignedAnnouncement` verbatim** whenever all of its addresses satisfy `is_gossipable_to_peer` for the target (preserving the announced peer's original `PeerId ↔ node_pubkey` binding in receivers' `sighting_ledger`), falling back to a scoped re-sign only when address stripping is required or no cached self-announcement exists.
- **45 ms per-target outbound pacing & rate-limit nack retry (S2/S3):**
  - Fresh peers start with a 2.0-token admission bucket refilling at ~35.65 msg/s (~1 token / 28.1 ms) at the neutral prior (0.35). To prevent multi-peer seeding, 1-hop re-gossip, or rapid commit-reveal entropy messages from tripping the receiver's rate limiter, `NatState` queues outbound seeded/re-gossiped announcements (`pending_outbound_announces`) and outbound entropy requests (`pending_outbound_entropy`) through a shared per-target timestamp map (`last_announce_sent`) drained every 50 ms with `OUTBOUND_ANNOUNCE_MIN_GAP = 45 ms` spacing.
  - If an outbound paced announcement receives a rate-limit nack (`AnnounceAck { ok: false }`) on attempt 0, it re-enqueues **one** paced retry (attempt 1). Similarly, an inbound rate-limited entropy request never drops its `ResponseChannel` — it replies `EntropyResponse::Error { message: "RATE_LIMITED" }`, and the requester re-enqueues up to 2 paced retries instead of excluding the provider.
- **Deduplication & `RelayOnly` inference (S1a):** `PeerManager::update_from_announcement_scoped()` is idempotent and infers `PeerReachability::RelayOnly` whenever an announced peer's stored addresses are non-empty and all `/p2p-circuit`, making NAT'd peers immediately eligible for on-demand relayed genesis entropy dials.

**Timeout:** 10 seconds.

---

## 2.9 PID File (`[daemon] pid_file`)

Phase 3 adds PID file management to prevent dual-daemon collisions and simplify process supervision.

**Lifecycle:**
1. On startup, if `pid_file` is configured and non-empty, read any existing file.
2. If an existing PID is found:
   - **Stale** (process not running): log warning, overwrite.
   - **Live** (process running): log error, exit immediately with a message directing the operator to remove the file if needed.
3. Create the parent directory if it does not exist.
4. Write `<PID>\n` to the file.
5. On clean shutdown (SIGINT / SIGTERM), delete the file.
6. On write failure: log warning, continue without PID file (non-fatal).

**Platform detection:**
- Linux: checks `/proc/<pid>` existence (no subprocess).
- Other Unix: uses `kill -0 <pid>`.
- Non-Unix: always treats existing PID files as stale (safe fallback).

**Configuration (#119):**
```toml
[daemon]
pid_file = "sbd.pid"  # resolved relative to data_dir ({data_dir}/sbd.pid); "" disables; --system sets "/run/starbitrage/sbd.pid"
```

---

---

## 2.10 Built-In Observatory: Landing Page, Star System Visualizer & Galaxy Map (`src/daemon/web.rs`, `src/daemon/galaxy.rs`, Issues #16, #29, #30, #32, #33)

Added in `v0.10.0` (issue #16) and extended in `v0.10.1` (issues #29, #32, #33), `sbd` ships an opt-in, strictly read-only `axum 0.8` HTTP + WebSocket observatory server (disabled by default via `[web] enabled = false`; enabled via config or `--web` / `--web-listen <ADDR:PORT>`):

- **Embedded zero-bundler UI:** Serves `web/{index.html,galaxy.html,landing.js,styles.css,math.js,app.js,favicon.svg}` via `include_bytes!` (implementing the Deep-Space Observatory design system in `DESIGN.md`; `v0.10.1` splits the surface into the `/` landing page and the dedicated `/galaxy` visualizer route). `web/math.js` mirrors `src/physics/orbits.rs` (`f64` Kepler solver parity `< 1e-9` under `node`).
- **Read-only HTTP + WS surface (`GET` only; mutations return `405`; all HTML routes carry `Cache-Control: no-cache`):**
  - `GET /` / `GET /index.html` — the Deep-Space Observatory landing page (`web/landing.js` controller: live status pill, observatory pillars, copyable quick-start strip)
  - `GET /galaxy` / `GET /galaxy.html` — the 4-tier Star System Visualizer on its own route, with `#system=<32-hex>[&planet=<idx>][&sub=<idx>][&leaf=star|planet]` shareable deep links and mobile-first camera/touch HUD
  - Static assets `/landing.js`, `/styles.css`, `/app.js`, `/math.js`, `/favicon.svg`, `/assets/{file}`
  - `GET /api/v1/meta` — daemon version and galaxy shape constants
  - `GET /api/v1/galaxy` — `{ server_unix_ms, systems: [...] }` galaxy catalog projection; `v0.10.1` makes each row's `online` a 3-state value: `true` (probed/local, known online), `false` (probed offline), or an explicit JSON `null` (never probed — never conflated with offline)
  - `GET /api/v1/systems/{system_id}` — strict 32-hex system lookup; `v0.10.1` adds the `liveness` object (`online`, `probed`, `last_seen_online_at`, `last_probed_at`) and reads `genesis_lineage.created_at` from the signed `origin_created_at` (schema `v8`)
  - `GET /api/v1/systems/{system_id}/clock` — on-demand signed clock & liveness probe routed over `/starbitrage/system` via `ClockProbeCmd` (5 s per-system single-flight coalescing window; always `200 OK` — a stalled probe synthesizes `online: false`, never a `504`)
  - `GET /ws/v1/events` — WebSocket event stream (`welcome` frame, coalesced `watch_system` subscriptions with refcounted shared 30 s periodic probes — `v0.10.1` probes exactly the one watched system, zero background galaxy sweeps — 16 KiB inbound frame cap, `genesis_ceremony` / `system_online` / `system_offline` / `clock_sync` events; `v0.10.1` suppresses `genesis_ceremony` beams on bulk `SyncCatalog` catch-up and startup local sync while live gossip and `genesis.keep` still fire them)
- **Security & CORS boundary:** Zero access to `NodeIdentity` secrets, the keystore, or admin RPCs. `PeerId`s, IP multiaddrs, relay counts, and peer-capacity metrics are never serialized in any `/api/v1/*` or `/ws/v1/events` payload. `OPTIONS` preflight routes are registered only when `[web] cors_origins` is non-empty.
- **Standalone `web/` portability:** When hosted on another origin, configure `[web] cors_origins` and open the UI with `?backend=https://<daemon-host>` (`http`/`https` schemes only; anything else falls back to same-origin).

---

## 3. Execution Flow

1.  **`--init-config` fast path / Config load**: If `--init-config` is passed, validate and atomically write `config.toml` and exit without touching the keystore. Otherwise load `~/.starbitrage/config.toml` (or `--config`), validate all fields (including `external_addrs` multiaddrs and positive timer/cap invariants), run `apply_config_migration()`, and apply CLI overrides (`--log-level`, `--datadir`).
2.  **Tracing / logging**: Initialise `tracing_subscriber` at the configured log level and emit any collected deprecation warnings (`[node] bootstrap`).
3.  **Data dir, SQLite DB, PID file & signal handler**: Ensure `data_dir` exists, open/migrate `starbitrage.db` (v8 schema with `discovered_systems`), write `pid_file` (detecting stale vs. live PIDs), and spawn the SIGINT/SIGTERM/SIGHUP handler.
4.  **Identity**: Perform a silent permissions inspection on any observable passphrase file (`observable_passphrase_file()`) and resolve the keystore passphrase (credential → file → env → TTY prompt) unless `--master-secret` / `STARBITRAGE_MASTER_SECRET` (#124) is given, then load or generate `node_keyfile.json`.
5.  **Peer Store Load, `first_ever_start`, Config Merge & Scoped Prune (#108 Ruling 3A)**: Load `peers.json` into `PeerManager` and capture `first_ever_start = peer_manager.all_peers().is_empty()` once before any config merge (never shadowed later). Register `bootstrap_nodes` and deduplicated `favored_peers` in `config_addrs`, run `merge_startup_config_peers` (upserting `favored_peers` as `Disconnected` with `is_favored = true` and restoring `bootstrap_nodes` addrs only onto existing `PeerInfo` rows), and run `prune_unroutable_scoped(has_local_lan_scope)` (stripping learned private/Docker/RFC 2544 IPs on public nodes while retaining address-less `PeerInfo` rows with `addrs: []` and `removed_peers == 0`). Filter non-favored `RelayOnly` peers out of startup mesh dial candidates (`is_startup_mesh_dialable`).
6.  **Swarm Build & External Address Confirmation**: Construct `SbSwarm` with `identify` (`/starbitrage/identify`, `starbitrage/0.10.1`, `cache_size = 0`), `kad` (`/starbitrage/kad`, pinned to `Client` when `kad_mode = "auto"`), `handshake` (`/starbitrage/handshake`), `reachability` (`/starbitrage/reachability`), `announce` (`/starbitrage/announce`), `entropy` (`/starbitrage/genesis/entropy`), `galaxy` (`/starbitrage/galaxy`), `system_probe` (`/starbitrage/system`), `ping`, per-connection `keepalive`, `app_keepalive` (`/starbitrage/keepalive`), `disconnect` (`/starbitrage/disconnect`), `relay_server` (`(0, 0)` when `relay_enabled = false`), `relay_client`, `dcutr`, `autonat`, and `connection_limits` (`max_pending_incoming = max_pending_pre_handshake`). Initialise `NatState` and confirm any configured `[network] external_addrs` on the swarm.
7.  **Listen & 3-Branch Startup Dial (#108 Ruling 3A)**: Bind configured `listen_addrs` (`[]` is valid for pure outbound-only nodes), the Unix JSON-RPC socket, and — when `[web] enabled = true` or `--web`/`--web-listen` is passed — spawn the read-only HTTP + WS visualizer server (`src/daemon/web.rs::spawn_server`), feeding only `Public`/`Dns` non-circuit addresses into Kademlia. Branch A (`first_ever_start == true`): dial `bootstrap_nodes` immediately **and** any configured `favored_peers` not already in `bootstrap_nodes`. Branch C (`!first_ever_start && known_peer_candidates.is_empty()`, e.g. all retained peers have `addrs: []`): fall back to `bootstrap_nodes` immediately without waiting on an empty reconnect round. Branch B (dialable known peers exist): dial `known_peer_candidates` and arm `bootstrap_fallback_secs`.
8.  **Timers**:
    - **DHT refresh** (`dht_refresh_interval_secs`), **Reconnect / bootstrap fallback / runtime recovery** (`reconnect_interval_secs` / `bootstrap_fallback_secs`), **Peer-save** (`peer_save_interval_secs`), **Capacity recompute** (`min_settling_interval_secs`), **Re-attestation** (`re_attest_timeout_secs`).
    - **App keep-alive / idle-close / promotion & rotation** (`keepalive_interval_secs`, default 20 s; `idle_close_threshold_secs`, default 100 s) — standing links only.
    - **1 s NAT & pre-handshake maintenance**: disconnects expired `PreHandshakePeers` (> `inbound_handshake_timeout_secs`), reaps idle on-demand relayed circuits (> `relayed_circuit_idle_secs` when free of in-flight requests and genesis pins), expires 4 s dial-back probes, fires 1 s dial-back retries, and closes settled probe sockets.
    - **50 ms outbound pacer**: drains `pending_outbound_announces` and `pending_outbound_entropy` with ≥ 45 ms per-target spacing.
    - **1 s genesis deadline checker**: broadcasts initial entropy requests (including on-demand `/p2p-circuit` dials to disconnected `RelayOnly` providers) and enforces phase deadlines.
9.  **Event Loop**:
    - `ConnectionEstablished`: intercepts returning dial-back probe sockets (settling `DirectReachable` with 0 slots); otherwise classifies `ConnKind` (`Direct` vs. `Relayed`) and stages the connection in `PreHandshakePeers` (closing inbound non-favored connections if `PreHandshakePeers` is at `max_pending_pre_handshake`).
    - `IncomingConnectionError` / `ListenerError` / `ListenerClosed`: logs inbound upgrade errors at `WARN` via `InboundErrorRateLimiter` (burst 3, 1 token / 30 s per source IP, 1024-IP LRU cap, full error source chain) and rotates relay reservations if a circuit listener closed.
    - `identify::Event::Received`: confirms port-matched external observations, stages pre-handshake listen addresses, and triggers the dialer's post-Identify `1.1.0` (floor `1.0.0`) handshake.
    - `Handshake` & `Reachability`: negotiates unified protocol `1.1.0` (floor `1.0.0`), promotes handshaked peers into `PeerManager` at the capacity gate, records `PeerReachability::Direct` on outbound direct-TCP dials (#117), settles inbound reachability inline or via 2-attempt observed-IP dial-back, pins/promotes `KadMode::Auto`, drives `ReservationManager` (#116), broadcasts announcements, and seeds known peers to new joiners.
    - `ConnectionClosed`: purges per-`ConnectionId` state; only when `num_established == 0` releases relay reservations, deregisters the peer in `PeerManager`, and schedules reconnects for user-configured `favored_peers`.
10. **Shutdown**: Remove Unix socket and PID file, save handshaked/favored/announced peers to `peers.json`, checkpoint `reputation.json`, and exit cleanly.

---

## 4. Security Model

- **Key Separation**: The Node Identity (P2P) is distinct from the Star System Key and the Species Key (Gameplay). See `design_specs/SPEC.md` §7 for the three-key architecture (issue #81).
- **Transport Encryption**: All peer-to-peer traffic is encrypted via Noise XX.
- **Local Control**: Administration is restricted to the local Unix socket.
- **Permission Hygiene**: Sensitive key material is stored with restricted permissions (0600); the node keyfile's contents are additionally encrypted at rest (Argon2id + XChaCha20-Poly1305, issue #84 — see §5.3).
- **DHT Isolation**: Custom `/starbitrage/kad` protocol prevents the Starbitrage DHT from being polluted by or interfering with the public IPFS DHT.
- **Favored Peer Admission**: Configured favored peers are admitted into non-rotating capacity (`cap − rotating_slots`) so they are not displaced by ordinary peers, but they still obey the rotating-slot guarantee and cannot consume the slots reserved for short-lived connections and new nodes (issue #89 U5).
- **Signed Identity & Cryptographic Domain Separation (#80, #112 A2)**: All HKDF info labels (`starbitrage/node/ed25519`, `starbitrage/system/ed25519`, `starbitrage/species/ed25519`) and Ed25519 signature domains (`starbitrage/binding`, `starbitrage/rotation/{old,new,witness}`, `starbitrage/announce`, `starbitrage/genesis_certificate`) are strictly domain-separated under `starbitrage/*`. Forged, legacy-domain, or unattested identity claims are rejected and reported as hard-error-class suspicion signals that lower reputation (§5.2).
- **Protocol Hard Cutover (#112 A4, minor-bumped at #16)**: Unified wire protocol `1.1.0` (`MIN_PROTOCOL_VERSION = "1.0.0"`) over versionless `/starbitrage/*` streams rejects pre-`0.9.0` peers outright with `UPGRADE_REQUIRED` (or multistream non-negotiation for legacy stream IDs) in both directions (§2.7, §5.7).
- **Read-Only Visualizer Boundary (#16)**: The optional `[web]` server exposes `GET` routes only (plus `OPTIONS` when `cors_origins` is non-empty), answers `405` to mutations, holds zero access to key material or admin RPCs, and omits all P2P plumbing identifiers from `/api/v1/*` and `/ws/v1/events` (§2.10).
- **Anti-Amplification & Scanner Isolation**: Reachability dial-back probes dial strictly the swarm-observed connection IP + claimed listen port (never peer-claimed or gossiped IPs), and pre-handshake connections are isolated in `PreHandshakePeers` / `connection_limits` so port scanners and IPFS crawlers consume zero `max_peers` slots and never persist to `peers.json` (§6.3).

---

## 5. Peer Reputation, Signed Identity & Encrypted Keystore (Issues #79–#85)

### 5.1 Reputation Engine (`src/daemon/reputation.rs`, Issue #79)

Replaces the old bootstrap-mode special case for peer admission with a generalized, score-driven policy. Per connected peer, the engine maintains EWMA state (`PeerReputationState`): availability, RTT, valid-message rate, hard-error rate, and soft-error rate. These combine into a quality score `Q` used to promote a peer to auto-favored status (ranked below user favorites, capped at `auto_favored_max_share` of the live cap, and pruned before user favorites — issue #89 U4) or demote/prune it.

**`[reputation]` config section — 17 tunables, all validated by `ReputationTunables::validate()` at config-load time:**

| Field | Default | Meaning |
|---|---|---|
| `alpha` | `0.3` | EWMA smoothing factor (0.0–1.0) |
| `tenure_tau_secs` | `600.0` | Availability saturation time constant τ (seconds) |
| `rtt0_ms` | `150.0` | Reference latency for the RTT term |
| `w_s` | `0.5` | Weight of availability in base quality `Q` |
| `w_l` | `0.3` | Weight of latency in base quality `Q` |
| `w_u` | `0.2` | Weight of usefulness in base quality `Q` (`w_s + w_l + w_u` must sum to `1.0` within `1e-6`) |
| `k_h` | `5.0` | Hard-error penalty exponent coefficient |
| `k_s` | `0.5` | Soft-error penalty exponent coefficient |
| `theta_promote` | `0.7` | Score threshold to promote to auto-favored |
| `theta_demote` | `0.5` | Score threshold to demote (must be strictly `<` `theta_promote`) |
| `t_min_secs` | `3600.0` | Minimum tenure required before promotion |
| `margin_delta` | `0.05` | Minimum score margin over the next-best candidate required for promotion |
| `grace_period_secs` | `30` | Seconds a new connection is protected from pruning |
| `neutral_prior` | `0.35` | Score assigned to a peer with no history |
| `l_min` | `1.0` | Rate-limit floor, messages/sec |
| `l_max` | `100.0` | Rate-limit ceiling, messages/sec |
| `diversity_cap` | `1` | Max auto-favored slots per netgroup prefix |

Related `[network]` keepalive keys moved under this same policy umbrella: `keepalive_interval_secs` (default **20 s** as of v0.8.0; was 60 s in 0.6.0–0.7.1) and `idle_close_threshold_secs` (default **100 s** = 5 missed 20 s keep-alives; was 300 s in 0.6.0–0.7.1; libp2p-level ping traffic does not count).

**Admission rate limiting** (`RateLimiter`/`TokenBucket` in `src/bin/sbd.rs`): each peer gets a score-driven token-bucket limit (`rate_limit_from_score`, scaled by `Q` between `l_min` and `l_max`); favored peers bypass the limit entirely via `ReputationEngine::favored_rate_limit_bypass()`. A brand-new peer starts with a neutral-prior score (0.35) and needs to admit both the handshake *and* its first `Announce` before the leaky bucket refills meaningfully. Prior to issue #93, the bucket's initial allocation was too small for that first burst: the first `Announce` from a legitimate new peer was silently rate-limited (`check_rate_limit` sent a nack and dropped the request), and the resulting `ResponseOmission` on our own inbound-failure path was misattributed to the *remote* peer as a protocol failure — penalizing a brand-new, well-behaved peer on its very first message. The fix (1) seeds each new bucket with `max_burst.min(2.0)` tokens so the handshake and the first Announce both fit, and (2) tracks protocol-isolated `(RateLimitedProtocol, PeerId, InboundRequestId)` entries across `RateLimitedProtocol::{Announce, Handshake, AppKeepalive}` (`rate_limited_announce_requests`, bounded to `RATE_LIMITED_ANNOUNCE_MAX_ENTRIES` with FIFO eviction and `RATE_LIMITED_ANNOUNCE_TTL`, #93/#96/#122), so each inbound-failure handler recognizes a self-inflicted `InboundFailure::ResponseOmission` caused by our own rate limiter dropping a response channel and skips `record_hard_error`, capacity failure recording, and peer disconnection (clearing the marker unconditionally on any `InboundFailure`, `ResponseSent`, or final `ConnectionClosed`). For `AppKeepalive` responses (#122 Ruling 4A), `nat.note_outbound_settled` runs unconditionally before any rate-limit return, and a solicited `Pong` matching `pop_pending_ping(peer, nonce)` is exempt from consuming an inbound rate-limit token so degraded-score peers can complete keep-alive RTT recovery (unmatched or duplicate-nonce `Pong`s still charge `check_rate_limit`).

### 5.2 Signed Announce, Identity Binding & Suspicion Reporting (Issue #80)

See §2.8 for the wire-level description. `ReputationSuspicionReporter` (`reputation.rs`) is the sink for hard-error-class `SuspicionSignal`s raised by:
- Invalid Announce signature or PeerId↔pubkey binding.
- An unattested key change (a peer re-announcing a different `node_pubkey` for a known PeerId with no valid rotation record).
- A replayed or superseded rotation record (`verify_rotation_chain`).
- Protocol-version mismatch and handshake/protocol failures (also reported as hard-error-class signals, per `sbd.rs`).

**Genesis certificate re-attestation** (`src/storage/attestation.rs`): genesis certificates whose owner is unreachable get `re_attest_timeout_secs` (default **7 days**, `[network] re_attest_timeout_secs`) to re-attest before the row is marked `unverified-stale`. Stale rows are **never deleted**; the status flag clears in place on a later successful re-attestation of the same row.

### 5.3 Key Rotation & Three-Key Architecture (Issues #80, #81)

A node can rotate its P2P identity (PeerId/keypair) while proving continuity via a dual-signed rotation chain (`crypto::create_rotation_link`, `crypto::verify_rotation_chain`; optional witness co-signatures). Records persist to `<data_dir>/key_rotations.json` (`src/storage/rotation_store.rs`) and are gossiped so peers can verify lineage.

Issue #81 adds a **Star System key** between the Node key and the Species key (full design in `design_specs/SPEC.md` §7). It is derived via HKDF-SHA256 from `(star_genome, genesis_node_pubkey)` — pinned to the *original* genesis pubkey, never the live/rotated node key, so node-key rotation never cascades into the system or species keys. The system key signs deterministic system-physics events and events in fallow systems with no species.

### 5.4 Encrypted Node Keystore (Issue #84)

`src/daemon/keystore.rs` replaces the plaintext hex-encoded node keyfile with an encrypted keystore:

- **KDF**: Argon2id, memory **65536 KiB (64 MiB)**, **3** iterations, parallelism **4**, 16-byte-minimum random salt. Parameters read from a keyfile below these compiled-in floors are rejected (fail-closed) before any derivation is attempted.
- **Cipher**: XChaCha20-Poly1305, 24-byte random nonce prefixed to the ciphertext+tag.
- **Keyfile**: `node_keyfile.json`, mode `0600`, `version: 2`.
- **Passphrase resolution** (`src/daemon/passphrase.rs`, #112 A3 / #120 3A — `STARBITRAGE_*`-only; legacy variable spellings are never consulted), highest precedence first:
  1. systemd `LoadCredential`/`SetCredential`: `$CREDENTIALS_DIRECTORY/keystore-passphrase`
  2. `$STARBITRAGE_KEYSTORE_PASSPHRASE_FILE` (then the default `/etc/starbitrage/keystore.pass` if it exists)
  3. `$STARBITRAGE_KEYSTORE_PASSPHRASE` (empty value treated as unset)
  4. Interactive TTY prompt (fails closed if stdin is not a TTY and no other source is configured)
- **Installer provisioning (`install.sh`, #120 3A)**: `sb_generate_passphrase_file` reads 32 raw bytes (256 bits) from `/dev/urandom` and verifies the decoded byte length before an atomic `0600` rename to `~/.config/starbitrage/keystore.pass` (inside `0700` `~/.config/starbitrage`, failing closed with exit `2` on unreadable or `< 32`-byte reads and never overwriting an existing file). On systemd user installs without an existing `STARBITRAGE_*` / credential source, `install.sh` also writes `~/.config/systemd/user/sbd.service.d/passphrase.conf` (mode `0600`, `Environment=STARBITRAGE_KEYSTORE_PASSPHRASE_FILE=...`).
- **Keyfile continuity (#112 A2 / TC-112-020)**: Because `EncryptedKeyfile` stores the raw 32-byte Ed25519 secret key under Argon2id + XChaCha20-Poly1305 with no brand-domain label, `v0.8.0` encrypted `node_keyfile.json` files decrypt unchanged in `v0.9.x` and preserve the exact same `PeerId`.
- Passphrase buffers are `Zeroizing`; `observable_passphrase_file()` resolves via the pure inner helper, and insecure permissions on an observed passphrase file (world/group readable or writable) emit a non-blocking warning.
- `sbd` always requires a passphrase to load/generate the node identity unless `--master-secret` is supplied. SIGINT/SIGTERM/SIGHUP delivered during the passphrase prompt are handled: PID file and socket are removed and the process exits cleanly (see §2.9 and the signal-handling note below).
- **Scope**: this covers the node key only. The species keyfile format described in `design_specs/SPEC.md` §7.10 is not yet implemented in `src/` (species/genesis signing is Phase 4, in progress).

### 5.5 Dynamic `max_peers` & Capacity Controller (Issues #82, #85, #89 U6, #96)

`src/daemon/bandwidth.rs` provides a `CapacityController` that drives the live peer-connection cap. `src/bin/sbd.rs::apply_bandwidth_cap_policy()` calls it on a ticker:

- The configured `[network] max_peers` is always the **static ceiling** — the derived cap is clamped to `[floor, max_peers]` (see floor formula below) and applied via `PeerManager::set_max_peers()`.
- **Congestion classification (issue #96)**: only two signals count as congestion, evaluated once per closed `capacity_health_window_secs` window (default `30`): (a) timeouts (`OutboundFailure::Timeout`/`InboundFailure::Timeout`, routed to `record_timeout()`) reaching `max(3, ceil(0.10 * connected))`, or (b) keep-alive RTT p50 exceeding 2× the healthy EWMA baseline by more than 50 ms, with at least 5 samples in the window. The EWMA baseline is updated only from non-congested windows. Dial/connection errors (`OutgoingConnectionError`, `DialFailure`, `ConnectionClosed`, `UnsupportedProtocols`, protocol/version rejects, decode failures) and self-inflicted `ResponseOmission`s are routed to `record_failure()` for stats/debug visibility only and never count toward congestion. At most **one** ceiling-lowering step is taken per window, and health counters reset at every window close (not only when the ceiling drops), so a single stale signal cannot keep re-triggering.
- **Self-inflicted `ResponseOmission` (issue #93, extended by #96 and #122)**: when the daemon's own rate limiter drops a response channel, the resulting `InboundFailure::ResponseOmission` is recognized as self-inflicted (`RateLimitedProtocol::{Announce, Handshake, AppKeepalive}`) and is not recorded as a failure, hard error, or disconnect trigger. Originally Announce-only (#93), this marker was extended to Handshake in #96 and to `AppKeepalive` in #122.
- **B path (budget configured)**: `budget_mbps` is the hard ceiling. The controller also maintains a congestion `ceiling_mbps` that is lowered per the classification above and recovers via probes, but it never raises the effective value above `budget_mbps`.
- **C path (no budget)**: the controller probes slightly above the current level when there is demand (`connected ≥ cap−1` or admissions rejected) and the last closed window was not congested.
- **Probing/recovery (issue #96 fix)**: whenever a congestion ceiling is present, the probe targets the **ceiling** (on both the B and C paths) instead of only the learned level; with no ceiling and no budget, it targets the level. The ceiling is cleared once a kept probe reaches the applicable base (the budget on B, the learned level on C) — this is what lets a node recover from a lowered ceiling instead of staying permanently "unhealthy" (the old `ceiling >= level` gate is removed). The probe is held for `capacity_probe_hold_secs`; if it holds up, the new level/ceiling is kept, otherwise it reverts. Probing parameters are configured by `capacity_probe_interval_secs`, `capacity_probe_hold_secs`, and `capacity_probe_step`.
- **Peer-cap floor and cold start (issue #96)**: the derived cap can never fall below `floor = min(max_peers, max(10, rotating_slots + 1))` (optionally raised further by `capacity_min_peers`). A node with no persisted `capacity.json` cold-starts at `max(min(max_peers, 50), floor)` — e.g. the default `max_peers = 50` node cold-starts at its full configured cap, while a Galactic-Center-style node with `rotating_slots = 50` cold-starts (and floors) at **51**, not the old 10-peer default.
- **`capacity.json` v1 → v2 migration (issue #96)**: `CapacitySnapshot.version` is 2. On load, a v1 snapshot has its `level` kept (floored at the new cold start) and its `ceiling` discarded unconditionally, because v1 ceilings were computed by the pre-0.7.1 congestion classifier. This migration runs **in memory on every load** and is idempotent; the file is only rewritten to v2 the next time `save()` actually runs (a congestion event or a kept probe), so a quiet/low-demand node can legitimately show `"version": 1` on disk after upgrading.
- `PeerManager::prune_to_cap()` disconnects surplus peers **only when the node is over its live cap**, honoring class order (ordinary first, then auto-favored, then user favorites), `active_defer_secs`, and the rotating-slot guarantee. A cap recompute that leaves the cap unchanged, or a cap decrease while already under the new cap, prunes nothing.
- Learned capacity is persisted to `<data_dir>/capacity.json` so it survives restarts.
- `disproportionate_share_threshold` (default `0.5`) logs an anomaly when one peer's share of observed throughput over `cap_recompute_window_secs` exceeds that fraction of the effective budget. Anomalies are emitted via `tracing::warn!` and the in-memory log is bounded.
- **Observability gap (tracked as issue #98)**: neither `sbadmin network status` nor `sb node status` currently report the derived cap, learned level, or ceiling. The `Loaded capacity snapshot` INFO log line at startup is the only visible readout.

### 5.6 SQLite Schema Migrations with Online Backup (Issue #83)

`src/storage/migrate.rs` is a **separate mechanism from the config-file migration** in §2.3a (`src/daemon/migration.rs`) — one migrates `config.toml`, the other migrates the SQLite schema. Do not conflate them.

- Schema version is tracked via SQLite's `PRAGMA user_version` (current: **8**); a `schema_migrations` audit table records each applied step.
- Migrations are ordered, transactional, and contiguous (`from_version` must match the DB's current version or the migration aborts).
- **Before every migration step**, an online backup is taken via rusqlite's `backup::Backup` API, written to `{db_path}.pre-v{from_version}` (e.g. `starbitrage.db.pre-v0`) — the same `.pre-<version>` naming convention as the config migration backups. Prior backups are **never deleted**.
- A fresh (empty) database is created directly at the current schema version, without replaying historical migrations.
- **v5 → v6 (Issue #92)**: adds the `sighting_ledger` table (and its `system_id`/`peer_id` indexes). `create_sighting_ledger_schema()` uses `CREATE TABLE/INDEX IF NOT EXISTS` and is called from both the fresh-database path and `migrate_v5_to_v6()`, so it is idempotent. Before this fix the table was only ever created by the forward-migration path — a node whose DB was already at the latest `user_version` (e.g. a freshly-migrated or fresh-installed 0.6.x node) never got the table, and every signed Announce was then misreported as an `UnattestedKeyChange` suspicion signal because the sighting-ledger lookup failed as a missing-table error rather than a genuine key-change. The fix also ensures local storage errors during Announce verification are reported as storage errors rather than being folded into the attestation-failure path, so a transient local I/O problem no longer penalizes the sending peer's reputation (commits for #92, plus a related #93 fix below).

- **v6 → v7 (Issue #16)**: adds the `discovered_systems` galaxy-map catalog (with `idx_discovered_systems_{host_peer,pubkey,name}` indexes and `CHECK (status IN ('homestar','fallow','galactic_seed'))`) plus the `announce_timestamp` monotonic replay guard. Additive-only — `create_discovered_systems_schema()` uses `CREATE TABLE/INDEX IF NOT EXISTS` from both the fresh-database path and `migrate_v6_to_v7()`.
- **v7 → v8 (Issue #30, SE Run #1715)**: adds `origin_created_at INTEGER NOT NULL DEFAULT 0`, `origin_is_live_ceremony INTEGER NOT NULL DEFAULT 0 CHECK (IN (0,1))`, and `last_probed_at INTEGER` to `discovered_systems`, backfilling `origin_created_at` from `announce_timestamp` and `last_probed_at` from `last_seen_online_at`. The signed-payload fields (`created_at`, `is_live_ceremony`) are now preserved verbatim so `SyncCatalog` round-trips re-verify against `host_signature` even when store and sign timestamps differ, and the liveness timestamp powers the 3-state on-demand liveness model (#32/#33). Additive-only — the shared `apply_discovered_systems_v8_columns()` helper runs from both the fresh-database path and `migrate_v7_to_v8()`, keeping `sqlite_master.sql` bit-for-bit identical between fresh and migrated databases. On first `v0.10.1` boot the daemon self-heals stale pre-`v8` local rows by re-announcing local committed systems with strictly monotonic `announce_timestamp`s sourced from the authoritative certificate commit time. `CURRENT_SCHEMA_VERSION` is **8**.


### 5.7 Unified Wire Protocol 1.0.0 Hard Cutover & 1.1.0 Minor Bump (Issues #79, #80, #111, #112, #16)

In `v0.9.0` (issue #112 A4), per-protocol version suffixes were retired in favor of **eight versionless `/starbitrage/*` stream protocol IDs** (`/starbitrage/identify`, `/starbitrage/kad`, `/starbitrage/handshake`, `/starbitrage/reachability`, `/starbitrage/announce`, `/starbitrage/genesis/entropy`, `/starbitrage/keepalive`, `/starbitrage/disconnect`), with `PROTOCOL_VERSION` and `MIN_PROTOCOL_VERSION` (`src/daemon/protocol.rs`) both reset to `"1.0.0"` as the single unified wire-suite compatibility authority (superseding `0.8.0`'s `"3.0.0"` and `0.6.0`–`0.7.1`'s `"2.0.0"`).

In `v0.10.0` (issue #16), `PROTOCOL_VERSION` minor-bumped to `"1.1.0"` (keeping `MIN_PROTOCOL_VERSION = "1.0.0"`) and added `/starbitrage/galaxy` and `/starbitrage/system`, bringing the suite to **ten versionless `/starbitrage/*` stream protocol IDs** (7 constants in `src/daemon/protocol.rs`, 2 in `src/daemon/transport.rs`, 1 in `src/daemon/keepalive.rs`). Outbound galaxy/system streams are capability-gated per peer via `supports_galaxy_v1_1`, so `v0.10.0` and `v0.9.x` peers interoperate seamlessly. Compatibility is evaluated bidirectionally via `protocol::handshake_compatible()` (using `strict_semver()`) on `protocol_version` and `min_compatible`, not `software_version` (see §2.7): minor/patch bumps within major `1` remain forward-compatible (`1.0.0` accepts `1.2.0` when floors permit), while any cross-major peer (`2.x`, `3.x`) is rejected outright with `Reject(UPGRADE_REQUIRED, "1.0.0")`.

### 5.8 Startup Signal Handling, Revisited (Issue #84)

§2.9 and §3 already describe PID-file lifecycle and SIGINT/SIGTERM handling. Issue #84 adds a passphrase-prompt window between PID-file creation and swarm build: a SIGINT/SIGTERM/SIGHUP arriving while `sbd` is blocked on `passphrase::obtain_passphrase()` (TTY prompt) is observed via `tokio::select!` against the shutdown channel, and triggers the same cleanup (remove PID file and socket, exit) as a pre-`ready` signal elsewhere in startup — it does not leave a stale PID file or a hung process waiting on a TTY that no longer exists.

---

## 6. Outbound-Only NAT Traversal, Pre-Handshake Staging & Inbound Error Logging (v0.8.0 — Issues #111, #102, #110)

`src/daemon/nat.rs` implements three pure, `Instant`-parameterized state machines driven by the `sbd` event loop:

### 6.1 Outbound-Only Operation & On-Demand Relayed Ceremonies (Issue #111 + S1–S5)
- **Zero port-forwarding player nodes**: A player node behind consumer NAT, firewall, or CGNAT needs no inbound port forward. It may keep the default `listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]` (discovered as NAT'd after the 2-attempt observed-IP dial-back fails) or set `listen_addrs = []` to self-declare `ReachabilityIntent::OutboundOnly` and settle `UnreachablePromptRelay` in 1 RTT with zero dial-back probes.
- **Standing outbound capacity is independent of relay reservations**: Outbound direct connections to reachable peers are governed by the normal `max_peers` / `CapacityController` cap (default 50), never capped to `max_relay_reservations` (default 3).
- **On-demand relayed genesis entropy ceremonies (`/starbitrage/genesis/entropy`)**:
  - `select_entropy_providers` queries `PeerManager` rather than raw `swarm.connected_peers()`: it includes connected handshaked peers (excluding pre-handshake crawlers and temporary dial-back probe sockets) **plus** disconnected `RelayOnly` peers holding a `/p2p-circuit` multiaddr whose relay prefix `/p2p/<relay_id>` (strictly before `/p2p-circuit`, fix S4) is currently `Connected`.
  - Requests to disconnected `RelayOnly` providers use `entropy.send_request_with_addresses(peer, req, circuit_addrs)` to open a `/p2p-circuit` on demand, paced with ≥ 45 ms per-target spacing and `RATE_LIMITED` nack retry (fix S3), and refresh the 15 s phase deadline on `CollectingCommits → CollectingReveals` and `CollectingReveals → Verifying` transitions (advancing immediately if the last outstanding provider is excluded).
  - **Bidirectional active-ceremony circuit pinning & 1-attempt stale-circuit re-dial (fix S5)**: `genesis_pinned_peers` pins active non-excluded provider circuits on the requester and pins `requester_peer` circuits on the provider for `GENESIS_PROVIDER_PIN_WINDOW = 30 s` (set on `Request`, refreshed on `Reveal`, cleared on `Verify`) so the ~7.5 s synchronous star-system compute between `Reveal` and `Verify` does not let the provider's 5 s idle reaper drop the circuit mid-ceremony. As defense-in-depth, if a first-attempt outbound entropy request hits a connection-level `OutboundFailure` on a stale circuit while a routable `/p2p-circuit` path still exists for an active genesis provider, `sbd` re-enqueues **one** paced on-demand re-dial with zero reputation penalty, zero capacity failure, and zero provider exclusion.

### 6.2 `ReservationManager` (`src/daemon/nat.rs`, Issues #111 A1/A2, #116)
- Replaces the broken 0.7.1 `add_external_address("/p2p/<id>")` path with real `swarm.listen_on(<relay_base>/p2p/<R>/p2p-circuit)` circuit listeners (normalizing any trailing `/p2p/<R>` on `relay_base`).
- Tracks `SlotState::Pending` and `SlotState::Active` slots up to `max_relay_reservations` (default `3`; `0` disables outbound client reservations), at most one slot per relay `PeerId`.
- Skips peers that are `relay_capable == false` or `PeerReachability::RelayOnly`, prefers `is_globally_routable` relay base addresses over private ones (#116), and **prefers non-bootstrap relays** over configured bootstrap/Galactic Center relays whenever alternatives exist (falling back to bootstrap relays cleanly when needed).
- **Multi-IP & DNS relay circuit matching (#116)**: `on_circuit_listen_addr` matches `SwarmEvent::NewListenAddr` circuit confirmations by `listener_id` first, then by the relay `PeerId` embedded before `/p2p-circuit` (with string-prefix matching kept only as a final fallback), so DNS-dialed relays (such as Galactic Center) and multi-homed relays match reliably when the reported circuit IP differs from the dialed hostname/IP. Confirmed circuit external addresses are validated against the live relay connection via `is_storable_for_connection` (stripping private relay interface echoes on public connections while preserving LAN relays), ensuring `active_relay_addrs` maintains exact parity with `relay_reservations`.
- Handles 3/4-TTL renewals (`ReservationReqAccepted { renewal: true }`) without double-counting, places relays that deny/error a reservation into a **30-second backoff** (`RELAY_DENIAL_BACKOFF = 30 s`) while rotating immediately to a standby relay, and cleans up **both** `swarm.remove_listener(listener_id)` and `swarm.remove_external_address(&addr)` on relay disconnect, cap reduction, or transition to confirmed `DirectReachable`.

### 6.3 `PreHandshakePeers` (`src/daemon/nat.rs`, Issue #102)
- Keyed by `ConnectionId`; holds every newly established connection until `/starbitrage/handshake` completes or `inbound_handshake_timeout_secs` (default `10 s`) expires.
- Inbound non-favored connections beyond `max_pending_pre_handshake` (default `32`) are denied at the swarm upgrade layer by `libp2p::connection_limits` (`max_pending_incoming`) and refused by `PreHandshakePeers::on_connection_established`. Outbound dials and configured `favored_peers` always stage.
- Staged connections consume **0 `PeerManager` slots**, stage at most `MAX_STAGED_IDENTIFY_ADDRS = 16` scope-filtered `Identify` listen addresses, are excluded from `node.peers` and genesis provider selection (their count appears as `pending_pre_handshake` in `node.status`), and are closed on deadline expiry with zero persisted `peers.json` state.

### 6.4 `InboundErrorRateLimiter` (`src/daemon/nat.rs`, Issue #110)
- Per-IP token-bucket limiter for `SwarmEvent::IncomingConnectionError` `WARN` logging, keyed strictly by remote **`IpAddr`** (ephemeral source ports share one bucket; non-IP multiaddrs share a single `None` fallback bucket).
- Parameters: **burst = 3 tokens** (`INBOUND_ERROR_BURST = 3`), **refill = 1 token per 30 s**, bounded to **`MAX_TRACKED_IPS = 1024`** buckets with LRU eviction (`last_seen`).
- Allowed events log at `WARN` with `connection_id`, `send_back_addr`, `local_addr`, `peer`, `suppressed_since_last` (reset to 0 when allowed), and the full `std::error::Error` source chain formatted on one line via `format_error_chain()`; suppressed events log at `DEBUG`. `SwarmEvent::ListenerError` and non-reservation `SwarmEvent::ListenerClosed` events are also logged with full error chains.
