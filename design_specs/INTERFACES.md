# Interfaces — Daemon, API, P2P & Client UIs

*Design document for all interfaces in the Starbitrage game system*

**Version:** 0.10 (updated for implemented v0.10.1 — Issues #29/#32/#33 observatory landing page at `GET /`, dedicated `GET /galaxy` visualizer route with `#system=` deep links and mobile-first touch/camera HUD, 3-state `online: true|false|null` on-demand liveness REST contract, SQLite schema v8 signed-payload preservation columns; v0.10.0 — Issue #16 Star System Visualizer: read-only [web] HTTP+WS server, wire 1.1.0 minor bump with 1.0.0 floor, SQLite schema v7 discovered_systems; prior: v0.9.2 — Issue #120 clean-slate public cutover: Galactic Center `starbitrage.roguesignal.io` (same PeerId) + public repo `RogueSignalio/starbitrage`, #128 deterministic keepalive re-seed; v0.9.1 polish: #125 last_connection_type & null disconnected connection_type, #108 startup prune peer retention; #112 Starbitrage rebrand & unified protocol 1.0.0, #119 data-dir PID default, #116/#117 NAT & relay fixes)
**Last Updated:** 2027-01-02

---

## 1. Overview

The game daemon (`sbd`) exposes two core interfaces plus an opt-in read-only visualizer surface (added in v0.10.0, Issue #16):

| Interface | Audience | Purpose |
|---|---|---|
| **JSON-RPC API** | Local Admin (`sbadmin`) / Game Clients (`sb`) | Node management and game actions via Unix socket |
| **P2P Network** | Other game nodes | Inter-system communication, galaxy state propagation |
| **Visualizer HTTP + WS (`[web]`, opt-in)** | Read-only browser observatory | Built-in Star System Visualizer (`GET /`, `/api/v1/*`, `/ws/v1/events`); disabled by default |

The daemon is headless by default — node-level setup and gameplay are performed by the `sb` CLI client (via the Unix-socket API), and node administration is handled by `sbadmin` (via the same Unix socket). When `[web] enabled = true` (or `sbd --web` / `--web-listen <ADDR:PORT>`), `sbd` also serves the strictly read-only Star System Visualizer (see §5.6 and `DESIGN.md`).

**API protocol:** JSON-RPC 2.0, version-prefixed paths (`/v1.0/`). No REST, no GraphQL.

```
┌─────────────────────────────────────────────────────────────────┐
│                     GAME DAEMON (sbd)                           │
│                           (headless)                            │
│  ┌──────────────────────────────────────────────────────────┐   │
│  │                      GAME ENGINE                         │   │
│  │       Genesis │ Economy │ Combat │ State Mgmt            │   │
│  └──────────────────────────────────────────────────────────┘   │
│           │                                    │                │
│           ▼                                    ▼                │
│  ┌─────────────────────┐          ┌─────────────────────────┐   │
│  │        API          │          │      P2P Network        │   │
│  │  Unix Socket │ TCP  │          │   libp2p (Noise/QUIC)   │   │
│  │    WebSocket        │          │   Node key transport     │   │
│  └─────────────────────┘          └─────────────────────────┘   │
│       │          │                         │                    │
└───────│──────────│─────────────────────────│────────────────────┘
        │          │                         │
        ▼          ▼                         ▼
  ┌──────────┐  ┌──────────┐  ┌──────────────┐  ┌──────────────┐
  │ sbadmin  │  │ sb (CLI) │  │ Third-party  │  │ Other Nodes  │
  │ (sysadm) │  │ (setup+  │  │   Clients    │  │ (peer nodes) │
  └──────────┘  │  play)   │  └──────────────┘  └──────────────┘
                └──────────┘         │
                                     │
                         ┌───────────┼───────────┐
                         ▼           ▼           ▼
                    Web App     Mobile App    Bots/Tools
```

---

## 2. Node Types

Every node runs the same daemon binary. The node type is set during initial setup and determines what the API serves.

### 2.1 Homestar

A star system with a native species. The player who created the species plays the game through this node.

| Property | Value |
|---|---|
| **API** | Player-authenticated endpoints + read-only endpoints |
| **Species** | Created during setup — one species per node |
| **P2P** | Full participation — sends and receives game actions |
| **Operator** | Typically the player themselves |

### 2.2 Fallow

A star system with no native species. The star and its planets exist — they went through genesis and have a genome — but no intelligent life originated there. Fallow nodes participate in the galaxy as infrastructure: entropy providers, trade relays, NPC systems.

Players may eventually build outposts or colonies in fallow systems, but the system has no *native* species.

| Property | Value |
|---|---|
| **API** | Read-only endpoints only — rejects player authentication |
| **Species** | None — no species key is ever derived |
| **P2P** | Full participation — NPC behavior, entropy provision, trade routing |
| **Operator** | Sysadmin running infrastructure for the galaxy |

### 2.3 Configuration

```toml
[node]
node_type = "homestar"      # "homestar" or "fallow"
```

---

## 3. Setup (Local CLI Only)

The daemon is fully headless. All setup — node type selection, genesis, species creation — is performed by the `sb` CLI client running locally on the same machine.

**The daemon does not open its network API until setup is complete.** During setup, only the Unix socket is active for the local `sb` client.

### 3.1 Setup Flow

```bash
# 1. Install and start the daemon
systemctl --user start sbd.service

# 2. Run the client locally to perform setup
sb --setup
```

The `sb --setup` flow connects to the daemon via Unix socket and drives the entire configuration interactively:

```
┌──────────────────────────────────────────────────────────────┐
│                    ★ STARBITRAGE NODE SETUP ★                  │
│                                                              │
│  Node key generated: 12D3KooWRk...                           │
│                                                              │
│  What kind of star system is this?                           │
│                                                              │
│  [H] Homestar  - You will play from this node                │
│  [F] Fallow    - Infrastructure only (no native species)     │
│                                                              │
└──────────────────────────────────────────────────────────────┘
```

### 3.2 Genesis (Both Types)

Regardless of node type, every node goes through genesis:

1. Daemon joins P2P mesh, collects entropy from 10 established nodes
2. VRF computation produces candidate star systems
3. `sb` presents habitable options — operator selects one
4. Genesis certificate is issued and signed

### 3.3 Species Creation (Homestar Only)

Immediately after genesis, homestar nodes continue into species creation:

1. `sb` presents virtue questions (see SPECIES_CREATION.md)
2. Operator names star, homeworld, species
3. Daemon derives species key: `species_seed = HKDF(star_genome, system_pubkey, virtue_vector)`
4. Daemon returns to `sb`:
   - Node public key (for reference/verification)
   - Species key (public + private — client stores for future auth)
   - 24-word species mnemonic (for backup)
5. `sb` prompts operator to verify mnemonic (enter words 3, 7, 12)
6. Setup complete — daemon opens network API, node is live

Since setup runs locally via Unix socket, the species private key never crosses the network.

### 3.4 Fallow Setup

After genesis, fallow nodes are done. No species creation, no keys to distribute. The daemon opens the read-only network API and begins participating in the galaxy via P2P.

### 3.5 Post-Setup

Once setup is complete:
- The daemon opens TCP/WebSocket API endpoints (previously closed)
- P2P is already active (needed for genesis entropy)
- The node is fully operational
- Subsequent `sb` connections authenticate normally (species key for homestar, read-only for fallow)

---

## 4. Game Daemon (`sbd`)

The core application. Fully headless. Runs as a system service (systemd) or foreground process.

### 4.1 Responsibilities

| Function | Description |
|---|---|
| **P2P Networking** | libp2p mesh, peer discovery, inter-node messaging |
| **NTP Sync** | Built-in NTP client/server for decentralized time (see TIMEKEEPING.md) |
| **Genesis** | Entropy collection, VRF computation, certificate validation |
| **Game State** | Star system genome, planet development, inventory, ships |
| **Economy** | Trade offers, atomic swaps, resource tracking |
| **Combat** | Commit-reveal protocol, outcome calculation |
| **API Server** | Expose game functions to player clients and read-only consumers |

### 4.2 Startup

```bash
# As systemd service (production)
systemctl --user start sbd.service

# Foreground (development/debugging) — sbd always runs in the foreground;
# there is no --foreground flag. Backgrounding is handled by systemd/a service
# manager, not the binary itself.
sbd --log-level debug

# With custom config
sbd --config /path/to/config.toml
```

### 4.3 Configuration

```toml
# /etc/starbitrage/config.toml or ~/.starbitrage/config.toml

[daemon]
data_dir = "~/.starbitrage"           # State, keyfile, sqlite
log_level = "info"                  # debug, info, warn, error
pid_file = "sbd.pid"                  # Resolved inside data_dir (#119); --system uses /run/starbitrage/sbd.pid; "" disables

[node]
node_type = "homestar"              # "homestar" or "fallow" (set during setup)
                                    # Note: field is `node_type` in config (not `type`)
# bootstrap = false                 # DEPRECATED since 0.7.0 — ignored if present; GC-style capacity is now configured via [network]

[api]
unix_socket = "~/.starbitrage/sbd.sock"     # Always active (local client/admin)
tcp_bind = "127.0.0.1:7777"               # Planned: opened after setup complete (not yet implemented)
websocket_bind = "0.0.0.0:7778"           # Planned: opened after setup complete (not yet implemented)
expose_internet = false                    # Set true to accept remote player connections
tls_cert = ""                              # Required if expose_internet = true
tls_key = ""                               # Required if expose_internet = true
version_prefix = "/v1.0"                   # API version prefix

[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]  # TCP only (or [] for pure outbound-only NAT nodes, issue #111); QUIC planned
bootstrap_nodes = []                # Empty → uses hardcoded Galactic Center list on first start / fallback only (issue #89)
                                    # Override: ["/dns4/custom.host/tcp/4001/p2p/<peer_id>"]
                                    # NOT an isolation switch: a dead loopback entry, not an empty list, keeps a
                                    # test node off production (issue #97)
max_peers = 50                      # Static ceiling; live cap is derived by the capacity controller, clamped to
                                    # [floor, max_peers] where floor = min(max_peers, max(10, rotating_slots+1))
                                    # (issues #82, #89, #96)
peer_store_file = "peers.json"      # Persisted peer list (relative to data_dir if not absolute); saved on shutdown and every peer_save_interval_secs
dht_refresh_interval_secs = 300    # DHT routing table refresh interval (stable public nodes often set 60)
kad_mode = "auto"                  # "auto" | "server" | "client" (issue #89)
relay_max_reservations = 128       # Circuit Relay v2 reservation limit; 0 disables relay serving (issue #89)
relay_max_circuits = 16            # Circuit Relay v2 concurrent-circuit limit (issue #89)
reconnect_initial_delay_secs = 5   # Initial backoff before first favored-peer reconnect
reconnect_max_delay_secs = 300     # Maximum backoff between reconnect attempts
reconnect_interval_secs = 5        # How often the reconnect scheduler checks for pending reconnects
bootstrap_fallback_secs = 30       # Known-peer startup dial deadline before falling back to bootstrap_nodes (issue #89)
peer_save_interval_secs = 300      # Periodic peers.json save interval (issue #89)
auto_favored_max_share = 0.5       # Max share of the live cap auto-favored peers may hold (issue #89)
rotating_slots = 3                 # Slots reserved for short-lived/new connections, min 1 (issue #89)
rotation_settle_secs = 600         # Seconds before a peer matures out of its rotating slot (issue #89)
long_held_min_secs = 3600          # Minimum tenure before an ordinary peer can free a rotating slot (issue #89)
capacity_probe_interval_secs = 600 # Capacity probe cadence when budget_mbps is unset (issue #89)
capacity_probe_hold_secs = 300     # How long a capacity probe is held before being kept/reverted (issue #89)
capacity_probe_step = 1.25         # Multiplicative probe step, must be > 1.0 (issue #89)
capacity_health_window_secs = 30    # Congestion-detection window; at most one ceiling-lowering step per window (issue #96)
# capacity_min_peers = 10           # Optional override of the peer-cap floor (issue #96)
relay_enabled = true               # Enable Circuit Relay v2 server when reachable (issues #47, #111)
max_relay_reservations = 3         # Outbound Circuit Relay v2 client reservations held behind NAT; 0 disables (issue #111)
external_addrs = []                # Concrete public multiaddrs (host + /tcp/<port>) for static port-forward/DNS relays (issue #111)
relayed_circuit_idle_secs = 5      # Idle timeout before closing an on-demand /p2p-circuit connection (issue #111)
inbound_handshake_timeout_secs = 10 # Pre-handshake deadline before disconnecting scanners/crawlers (issue #102)
max_pending_pre_handshake = 32     # Max simultaneous pre-handshake inbound connections (issue #102)
keepalive_interval_secs = 20       # NAT-safe 20 s app keep-alive Ping on standing links (issue #111; was 60 before 0.8.0)
idle_close_threshold_secs = 100    # 5 missed 20 s Pongs = 100 s before closing stuck standing links (issue #111; was 300)

[web]                              # Opt-in read-only Star System Visualizer (implemented in v0.10.0, issue #16)
enabled = false                    # Zero HTTP listener sockets unless enabled (or --web / --web-listen)
listen_addr = "127.0.0.1:8080"     # TCP ip:port bind address (port 0 = OS-assigned ephemeral)
cors_origins = []                  # [] = same-origin only; ["*"] or explicit http(s):// origins

[ntp]
external_servers = ["pool.ntp.org"]
serve_to_peers = true
```

---

## 5. API

The interface between the daemon and all external client software. Serves game data and player actions — not administration.

### 5.1 Transport Options

| Transport | Availability | Use Case |
|---|---|---|
| **Unix Socket** | Always (even during setup) | Local `sb` client, local tools |
| **TCP** | After setup complete | LAN tools, local network clients |
| **WebSocket** | After setup complete | Web/mobile UIs, real-time updates |
| **WebSocket + TLS** | After setup, if `expose_internet = true` | Remote play over the internet |

All transports speak the same JSON-RPC 2.0 protocol — transport is just a delivery mechanism.

**Internet access:** By default, TCP/WebSocket binds to localhost only. Setting `expose_internet = true` in config enables internet-facing WebSocket with mandatory TLS. This allows a player to connect to their homestar node remotely from any device. TLS certificates (Let's Encrypt or self-signed) must be configured.

### 5.2 Protocol

JSON-RPC 2.0 over the chosen transport. **No REST, no GraphQL** — one protocol, one contract.

**API Versioning:** All endpoints are prefixed with `/vX.Y/` (semver). Minor version bumps for additive changes (new methods, new optional fields). Major version bumps for breaking changes (removed methods, changed semantics). Clients specify the version in the connection path:

```
Unix socket: ~/.starbitrage/sbd.sock  (version in first message)
TCP:         127.0.0.1:7777/v1.0/
WebSocket:   wss://play.example.com:7778/v1.0/
```

**Request:**
```json
{
    "jsonrpc": "2.0",
    "id": 1,
    "method": "system.status",
    "params": {}
}
```

**Response:**
```json
{
    "jsonrpc": "2.0",
    "id": 1,
    "result": {
        "node_type": "homestar",
        "setup_complete": true,
        "uptime_seconds": 86400,
        "peer_count": 23,
        "current_tick": 7891234,
        "stratum": 2,
        "genesis_verified": true
    }
}
```

**Subscriptions (WebSocket only):**
```json
{
    "jsonrpc": "2.0",
    "id": 2,
    "method": "subscribe",
    "params": {
        "event": "trade.offer_received",
        "filter": { "system": "*" }
    }
}
```

### 5.3 Authentication

The API has two access levels. There are no API keys — authentication is purely species-key-based.

| Level | Auth | Available On | Access |
|---|---|---|---|
| **Player** | Species key (challenge-response) | Homestar nodes only | All game actions + read-only |
| **Read-only** | None | All nodes | `*.list`, `*.get`, `*.status` methods |

**Player authentication (homestar nodes):**
```json
{
    "jsonrpc": "2.0",
    "id": 0,
    "method": "auth.player",
    "params": {
        "species_pubkey": "ed25519:abc123...",
        "nonce_signature": "sig:def456..."
    }
}
```

The daemon validates that the species pubkey was derived from this node's key. Foreign species keys are rejected — there is no cross-node player authentication.

**Fallow nodes:** The `auth.player` method returns 403. Only read-only access is available.

**Setup mode:** Before setup is complete, the API responds to all methods with `{"error": "setup_required"}` except on the Unix socket, where the `setup.*` namespace is available for the local `sb` client.

### 5.4 API Namespaces

| Namespace | Auth Required | Description | Example Methods |
|---|---|---|---|
| `system` | Read-only | Node status, health | `status`, `info`, `tick` |
| `network` | Read-only | P2P peer count, connectivity summary | `peers.count`, `peers.health` |
| `ntp` | Read-only | Time sync status | `ntp.status`, `ntp.offset` |
| `genesis` | Read-only | Genesis certificate data | `genesis.status`, `genesis.verify`, `genesis.certificate` |
| `star` | Read-only | Star system data | `star.genome`, `star.planets`, `star.coordinates` |
| `planet` | Player | Planet management | `planet.survey`, `planet.develop`, `planet.rename` |
| `ship` | Player | Ship operations | `ship.list`, `ship.build`, `ship.travel`, `ship.dock` |
| `trade` | Player | Economic operations | `trade.offer`, `trade.accept`, `trade.history` |
| `combat` | Player | Combat system | `combat.engage`, `combat.commit`, `combat.reveal` |
| `alliance` | Player | Corp/alliance management | `alliance.create`, `alliance.invite`, `alliance.vote` |
| `map` | Player | Galaxy navigation | `map.nearby`, `map.route`, `map.explored` |
| `message` | Player | Player messaging | `message.send`, `message.inbox`, `message.broadcast` |
| `setup` | Local only | Initial configuration (Unix socket, pre-setup) | `setup.status`, `setup.configure`, `setup.genesis`, `setup.species` |

### 5.5 Rate Limiting

| Access Level | Limit | Scope |
|---|---|---|
| Player (Unix socket) | Unlimited | Trusted local |
| Player (TCP/WS) | 50 req/sec | Per connection |
| Read-only | 20 req/sec | Per connection |

### 5.6 Read-Only Observatory: Landing Page & Star System Visualizer (HTTP + WebSocket, Implemented in v0.10.0 / v0.10.1 — Issues #16, #29, #32, #33)

Alongside the planned JSON-RPC 2.0 gameplay API above, `v0.10.0` ships a built-in, strictly read-only `axum 0.8` HTTP + WebSocket visualizer (`src/daemon/web.rs`), extended in `v0.10.1` with the observatory landing page, the dedicated `/galaxy` route, and the 3-state on-demand liveness contract. It is **disabled by default** (`[web] enabled = false`) and enabled via config or `sbd --web` / `sbd --web-listen <ADDR:PORT>`.

- **Methods:** `GET` only (`OPTIONS` preflight routes are registered only when `cors_origins` is non-empty); all mutating methods return `405 Method Not Allowed`. All HTML routes carry `Cache-Control: no-cache`.
- **Routes:**
  - `GET /` / `GET /index.html` — Deep-Space Observatory landing page (`web/index.html` + `web/landing.js`: live status pill, observatory pillars, copyable quick-start strip)
  - `GET /galaxy` / `GET /galaxy.html` — the 4-tier Star System Visualizer on its own route, with shareable `#system=<32-hex>[&planet=<idx>][&sub=<idx>][&leaf=star|planet]` deep links and the mobile-first touch/camera HUD
  - Static assets: `/landing.js`, `/styles.css`, `/app.js`, `/math.js`, `/favicon.svg`, `/assets/{file}` — embedded zero-bundler `web/` assets (`include_bytes!`, Deep-Space Observatory design system in `DESIGN.md`)
  - `GET /api/v1/meta` — daemon version and galaxy geometry constants
  - `GET /api/v1/galaxy` — `{ server_unix_ms, systems: [...] }` galaxy catalog projection; each row's `online` is a 3-state value: `true` (probed or locally hosted — known online), `false` (probed offline), or an explicit JSON `null` (never probed — strictly never conflated with offline)
  - `GET /api/v1/systems/{system_id}` — strict 32-hex system lookup; `v0.10.1` adds the `liveness` object: `{ "online": true|false|null, "probed": bool, "last_seen_online_at": ms|null, "last_probed_at": ms|null }` (a locally hosted system always resolves `online: true` / `probed: true`), and `genesis_lineage.created_at` reads the signed `origin_created_at` (SQLite schema `v8`) rather than the local discovery time
  - `GET /api/v1/systems/{system_id}/clock` — on-demand signed clock & liveness probe over `/starbitrage/system` (5 s per-system single-flight coalescing window; always `200 OK` — a stalled or unanswerable probe synthesizes `online: false` and never a `504`)
  - `GET /ws/v1/events` — WebSocket event stream (`welcome` frame, coalesced `watch_system` subscriptions with refcounted shared 30 s periodic probes of exactly the one watched system — zero background galaxy sweeps, 16 KiB inbound frame cap; `genesis_ceremony` beams are suppressed on bulk `SyncCatalog` catch-up and startup local sync while live gossip and `genesis.keep` still fire them)
- **Security boundary:** Zero access to node keys, keystore passphrases, or admin RPCs. Peer IDs, IP multiaddrs, relay counts, and peer-capacity metrics are never serialized in `/api/v1/*` or `/ws/v1/events` payloads.
- **Standalone `web/` portability:** When hosted from a separate origin, add that origin to `[web] cors_origins` and open the UI with `?backend=https://<daemon-host>` (only `http`/`https` schemes are accepted; otherwise it falls back to same-origin; the parameter is preserved across every `/` ↔ `/galaxy` navigation).

---

## 6. P2P Network (Node-to-Node)

The P2P layer is how nodes communicate with each other. Players never interact with it directly — it is exclusively node-to-node.

### 6.1 Transport

libp2p with Noise encryption over TCP (QUIC transport planned for a future phase — see §4.3). All messages are signed with the sending node's **node key**. Standing direct and DCUtR hole-punched connections are pinned open at the swarm level and checked via 20 s / 100 s application `Ping`/`Pong` keep-alives, while on-demand `/p2p-circuit` relayed connections are left unpinned and actively reaped after `relayed_circuit_idle_secs = 5` (Issues #69, #79, #111); see `ARCH_DAEMON.md` §2.2a.

### 6.2 Message Routing

| Scope | Routing | Example |
|---|---|---|
| **Targeted** | Direct P2P message to specific node(s) | Trade offers, diplomatic messages, fleet movements |
| **Galactic** | Broadcast to all connected nodes | Major discoveries, alliance announcements, galaxy-wide events |

### 6.3 Flow Example — Inter-System Trade

1. Player A submits a trade offer via their homestar's API (signed with species key)
2. Homestar A validates the species key, verifies the player's authority
3. Homestar A wraps the offer in a P2P message and signs it with the **node key**
4. Homestar B receives the message, validates Node A's node key signature
5. Homestar B presents the offer to Player B through the local API (player's client displays it)
6. Player B accepts via their client (signed with their species key, validated by Homestar B)
7. Homestar B sends the acceptance back to Homestar A via P2P (signed with node key)
8. Both nodes execute the trade atomically

### 6.4 Key Separation

| Key | Scope | Used For |
|---|---|---|
| **Species key** | Player ↔ Homestar | Player auth, signing game actions locally |
| **Node key** | Node ↔ Node (P2P) | P2P identity, inter-system message signing, Noise transport |

Players never see other nodes. Nodes never accept foreign species keys. The P2P network is the inter-node interface; the API is the player-to-node interface.

---

## 7. Node Admin CLI: `sbadmin`

System administration tool for node operators. Ships with the daemon. Operates at the OS level — not through the game API.

### 7.1 Purpose

- Manage the `sbd` daemon lifecycle (systemd wrapper)
- View and edit daemon configuration
- Inspect peer connections and network health
- Inspect genesis certificates
- Backup and restore node state
- View and filter daemon logs

### 7.2 Audience

Node operators (sysadmins). Not players. A player never needs to run `sbadmin` to play the game.

### 7.3 Command Structure

```
sbadmin <category> <command> [options]
```

**Categories:**

```
sbadmin daemon        # Daemon lifecycle management
sbadmin config        # Configuration viewing/editing
sbadmin network       # Peer and network status
sbadmin ntp           # Time synchronization status
sbadmin genesis       # Genesis certificate inspection
sbadmin backup        # State backup/restore
sbadmin logs          # Log viewing and filtering
```

### 7.4 Command Reference

#### Daemon Management
```bash
sbadmin daemon status          # Show daemon status, uptime, health
sbadmin daemon start           # Start the daemon (systemd)
sbadmin daemon stop            # Graceful shutdown
sbadmin daemon restart         # Restart
```

#### Configuration
```bash
sbadmin config show            # Print current config (redacted secrets)
sbadmin config get network.max_peers
sbadmin config set network.max_peers 100
sbadmin config validate        # Check config syntax
sbadmin config edit            # Open config in $EDITOR
```

#### Network
```bash
sbadmin network status         # Peer count, connection health
sbadmin network peers          # List connected peers with latency
sbadmin network peer <peer_id> # Detailed info on specific peer
sbadmin network ban <peer_id>  # Ban a peer
sbadmin network unban <peer_id>
sbadmin network connect <multiaddr>  # Manually connect to a peer
sbadmin network bootstrap      # Re-run bootstrap node discovery
```

#### NTP
```bash
sbadmin ntp status             # Sync status, stratum, offset
sbadmin ntp peers              # NTP sources (external + game peers)
sbadmin ntp force-sync         # Force immediate re-sync
```

#### Genesis Inspection
```bash
sbadmin genesis show           # Display this node's genesis certificate
sbadmin genesis verify         # Verify certificate validity
sbadmin genesis verify <pubkey> # Verify another node's certificate
sbadmin genesis providers      # List entropy providers for this node
sbadmin genesis export         # Export certificate as JSON
```

#### Backup
```bash
sbadmin backup create          # Create backup archive
sbadmin backup create --output /path/to/backup.tar.gz
sbadmin backup restore /path/to/backup.tar.gz
sbadmin backup list            # List available backups
```

### 7.5 Output Formats

```bash
sbadmin network peers                    # Human-readable table (default)
sbadmin network peers --json             # JSON output
sbadmin network peers --json --pretty    # Pretty-printed JSON
```

### 7.6 How `sbadmin` Works

`sbadmin` communicates with the daemon via the **Unix socket API** using JSON-RPC 2.0. The `node.status` and `node.peers` methods are fully functional as of Phase 2.

| Function | Mechanism |
|---|---|
| Daemon lifecycle | `systemctl` wrapper |
| Configuration | Direct file I/O on `config.toml` |
| Network status | JSON-RPC `node.status` via Unix socket |
| Peer list | JSON-RPC `node.peers` via Unix socket |
| Backup | Archives `~/.starbitrage/` data directory |
| Logs | `journalctl` wrapper |

**`node.status` response schema (implemented as of v0.10.1):**
```json
{
  "peer_id": "12D3KooW...",
  "peer_count": 3,
  "version": "0.10.1",
  "protocol_version": "1.1.0",
  "nat_status": "Private",
  "reachability": "outbound-only",
  "relay_reservations": 1,
  "relay_reservations_max": 3,
  "active_relay_addrs": [
    "/dns4/starbitrage.roguesignal.io/tcp/4001/p2p/12D3KooW.../p2p-circuit/p2p/12D3KooW..."
  ],
  "pending_pre_handshake": 0
}
```
`mode` was removed in issue #89 (U2). `nat_status` is `"unknown"`, `"Public(<addr>)"`, or `"Private"` (Issue #47). `reachability` (`"unknown"` | `"direct"` | `"hole-punched"` | `"outbound-only"`), `relay_reservations_max`, `active_relay_addrs` (maintaining parity across multi-IP/DNS relays, #116), and `pending_pre_handshake` (#102 pre-handshake staging depth) were added in Issues #111 and #102; `protocol_version` moved to the unified `"1.0.0"` `/starbitrage/*` suite in v0.9.0 (#112 A4) and minor-bumped to `"1.1.0"` in v0.10.0 (#16, `MIN_PROTOCOL_VERSION = "1.0.0"`, adding `/starbitrage/galaxy` and `/starbitrage/system`).

**`node.peers` response schema (implemented as of v0.10.1; schema unchanged since v0.9.1):**
```json
[
  {
    "peer_id": "12D3KooW...",
    "state": "Connected",
    "is_favored": false,
    "is_auto_favored": false,
    "connection_type": "direct",
    "last_connection_type": "direct",
    "reachability": "direct",
    "connected_at_secs_ago": 120
  },
  {
    "peer_id": "12D3KooW...",
    "state": "Disconnected",
    "is_favored": false,
    "is_auto_favored": false,
    "connection_type": null,
    "last_connection_type": "relayed",
    "reachability": "relay-only",
    "connected_at_secs_ago": null
  }
]
```
`is_bootstrap` was removed in issue #89 (U1); `is_auto_favored` was added in issue #89 (U4). `state` is `"Connected"`, `"Disconnecting"`, or `"Disconnected"`. `connection_type` (`"direct"` | `"relayed"` | `"hole-punched"` when `state == "Connected"`, or `null` when `Disconnected`/`Disconnecting`, Issue #47 / #125) reports the active transport; `last_connection_type` (`"direct"` | `"relayed"` | `"hole-punched"` | `null`, Issue #125) retains the last established transport across on-demand `/p2p-circuit` idle closes and daemon restarts (persisted in `peers.json`). `reachability` (`"direct"` | `"hole-punched"` | `"relay-only"` | `"unknown"`) was added in Issue #111 (with outbound direct-TCP dials recording `"direct"` in #117), known `relay-only` and address-less peers (#108) remain listed while `Disconnected`, and `sb node peers` renders `<type> (connected)` / `disconnected (last: <type>)` / `disconnected` in a 34-char `Connection` column (`111`-char separator, #125).

Administration is unified under the JSON-RPC interface for runtime state, while lifecycle and persistence remain at the OS/filesystem level.

---

## 8. Player Clients

### 8.1 Reference CLI: `sb` (Ships With Daemon)

The official gameplay CLI. Ships with the daemon because it is required for initial node setup. Spiritual successor to dialing into a BBS.

`sb` is an API client — despite shipping with the daemon, it connects through the same API as any third-party client. It has no special access or internal protocol. This means any client that implements the API contract can fully replace `sb` for gameplay (but not for setup, which requires local Unix socket access).

```bash
sb                              # Connect to local daemon (Unix socket)
sb --host 192.168.1.100:7777    # Connect to remote daemon (TCP)
sb --host wss://play.example.com:7778  # Connect via WebSocket
sb --setup                      # First-time node setup (local only, Unix socket)
```

#### Setup Mode

`sb --setup` is the only way to configure a new node. It must run locally (Unix socket):

```
┌──────────────────────────────────────────────────────────────┐
│                    ★ STARBITRAGE NODE SETUP ★                  │
│                                                              │
│  Node key generated: 12D3KooWRk...                           │
│                                                              │
│  What kind of star system is this?                           │
│                                                              │
│  [H] Homestar  - You will play from this node                │
│  [F] Fallow    - Infrastructure only (no native species)     │
│                                                              │
└──────────────────────────────────────────────────────────────┘
```

After type selection and genesis, homestar nodes continue into species creation. The daemon sends the species key and mnemonic back to the client for local storage and backup.

#### Normal Gameplay

After setup, connecting to a homestar node:

```
┌──────────────────────────────────────────────────────────────┐
│ ★ ARCTURUS SYSTEM                    Tick: 7,891,234         │
│ Location: Sector 7G (-12,847 / 3,291 / 412 LY)              │
│ Ship: Merchant Cruiser "Void Dancer"  Fuel: 847/1000         │
├──────────────────────────────────────────────────────────────┤
│                                                              │
│  [S] Star Map        [T] Trade Terminal    [P] Planets       │
│  [D] Dock            [N] Navigation        [C] Communications│
│  [I] Inventory       [H] Ship Status       [A] Alliances     │
│  [R] Research        [X] System Admin      [?] Help          │
│                                                              │
│  [Q] Quit to Main Menu                                       │
│                                                              │
├──────────────────────────────────────────────────────────────┤
│ > Incoming trade offer from Zephyrian Collective:            │
│   "500 Dilithium for 2000 Credits" [Y/N]                     │
└──────────────────────────────────────────────────────────────┘
```

#### ANSI Art & Theming

```bash
sb --theme retro      # Amber-on-black, minimal color
sb --theme modern     # Full 256-color palette
sb --theme accessible # High contrast, screen-reader hints
```

#### Input Model

```
Navigation: Single keypress (no Enter required)
  S → Star Map, T → Trade Terminal, ↑/↓ → Scroll, Esc/Q → Back

Text Input: Full readline with history
  > Enter destination: [autocomplete available]
  > Trade offer amount: 500
```

### 8.2 Third-Party Player Clients

Any application that speaks the JSON-RPC API can be a player client:

| Client | Description | Transport |
|---|---|---|
| **`sb` CLI** | Official terminal client (reference implementation) | Unix socket / TCP / WebSocket |
| **Web App** | Browser-based galaxy map, trading, management | WebSocket |
| **Mobile App** | iOS/Android companion for notifications, quick trades | WebSocket |
| **Desktop App** | Electron/Tauri GUI with rich graphics | WebSocket |
| **Discord Bot** | Trade alerts, alliance coordination | TCP |
| **Automation Tools** | Trade bots, route optimizers | TCP |

### 8.3 Building a Player Client

1. Connect to the daemon API (TCP or WebSocket, versioned path `/v1.0/`)
2. Authenticate with species key via `auth.player` (challenge-response)
3. Call API methods per the JSON-RPC 2.0 protocol
4. Subscribe to events for real-time updates (WebSocket)

The API is the contract. All clients — including the official `sb` CLI — use the same API with no special access.

### 8.4 Read-Only Clients (Dashboards)

For fallow nodes or public analytics, clients connect without authentication:

```json
{
    "jsonrpc": "2.0",
    "id": 1,
    "method": "star.genome",
    "params": {}
}
```

No authentication needed for read-only methods. Fallow nodes serve only these endpoints. Homestar nodes also serve read-only data to unauthenticated clients.

---

## 9. Implementation Notes

### 9.1 Recommended Libraries

**Rust (primary target):**
```toml
[dependencies]
# Daemon
jsonrpc-core = "18"           # JSON-RPC 2.0 protocol
tokio = { version = "1", features = ["full"] }
axum = "0.8"                  # HTTP/WebSocket server (Cargo.toml authoritative)
libp2p = "0.56"               # P2P networking (Cargo.toml authoritative)
rustls = "0.23"               # TLS for internet-exposed API

# CLIs (sbadmin + sb, ship with daemon)
clap = { version = "4", features = ["derive"] }
ratatui = "0.26"              # sb TUI framework
crossterm = "0.27"            # Terminal I/O
```

### 9.2 File Layout

```
# Ships together (user prefix ~/starbitrage/bin/ by default, #109; /usr/local/bin/ for --system)
~/starbitrage/bin/
├── sbd                  # Daemon binary (headless)
├── sbadmin              # Admin CLI binary (systemd/config/state)
└── sb                   # Player CLI binary (API client, required for setup)

/etc/starbitrage/
├── config.toml          # System-wide daemon configuration (optional)
└── keystore.pass        # System-wide keystore passphrase file (optional, mode 0600)

~/.config/starbitrage/
└── keystore.pass        # User keystore passphrase (256-bit /dev/urandom CSPRNG, mode 0600; provisioned by install.sh)

~/.config/systemd/user/
├── sbd.service          # User systemd service unit (provisioned by install.sh)
└── sbd.service.d/
    └── passphrase.conf  # Drop-in setting STARBITRAGE_KEYSTORE_PASSPHRASE_FILE (mode 0600)

~/.starbitrage/
├── config.toml          # User daemon configuration
├── install-prefix       # Persisted user-scope installation prefix (#109)
├── sbd.pid              # Default user-scope PID file (#119)
├── sbd.sock             # Unix JSON-RPC socket
├── peers.json           # Persisted peer store (reachability, last_connection_type, retained metadata; #108, #125)
├── node_keyfile.json    # Encrypted node key (infrastructure/P2P)
├── species_keyfile.json # Encrypted species key (homestar only)
├── genesis_cert.json    # Genesis certificate
├── key_rotations.json   # Node key rotation chain (if rotated)
├── starbitrage.db       # Local game state (SQLite database)
├── tls/                 # TLS certificates (if expose_internet = true)
└── logs/                # Log files

~/.starbitrage-client/
├── species_keyfile.json # Player's species key (copy for remote connections)
├── known_nodes.json     # Saved node connections
└── preferences.toml     # Theme, keybindings, etc.
```

For local play (operator is the player), `sb` reads the species key from `~/.starbitrage/species_keyfile.json` via Unix socket. For remote connections from another machine, the player needs their species key in `~/.starbitrage-client/` on that machine.

---

## 10. Security Considerations

### 10.1 API Security

| Concern | Mitigation |
|---|---|
| Unauthorized gameplay | Species key challenge-response with derivation validation |
| Fallow data exposure | Read-only endpoints only — no state-modifying methods |
| Setup-phase exposure | Network API closed until setup complete; setup via Unix socket only |
| Internet exposure | TLS mandatory when `expose_internet = true`; off by default |
| DoS | Rate limiting per access level and connection |
| Replay attacks | Nonce in auth, tick-based request expiry |
| API version mismatch | Version-prefixed paths; server rejects unsupported versions |

### 10.2 P2P Security

| Concern | Mitigation |
|---|---|
| Message forgery | All P2P messages signed with node key |
| Eavesdropping | Noise protocol encryption on all connections |
| Sybil attacks | Genesis rate limiting, entropy provider reputation |
| Eclipse attacks | Bootstrap nodes, peer diversity requirements |

### 10.3 Species Key Security

- Derived from node key + genesis certificate — cryptographically bound to originating node
- Only the originating node can validate a species key
- 24-word mnemonic backup — player's responsibility to secure
- Key delivered to client via Unix socket during setup — never crosses the network
- Species key never transmitted over P2P — only used for local API auth

### 10.4 Local Socket Security

- Unix socket permissions: owner read/write only (0600)
- Group access optional for multi-user setups (0660 with starbitrage group)

---

## 11. Resolved Questions

| Question | Resolution |
|---|---|
| REST vs JSON-RPC | **JSON-RPC 2.0 only.** One protocol, one contract. No REST, no GraphQL. |
| API versioning | **Path-prefixed `/vX.Y/`** — minor bumps for additive, major for breaking. |
| Remote player access | **Yes, opt-in.** `expose_internet = true` enables internet-facing WebSocket+TLS. Default: local only. |
| `sb` ships with daemon? | **Yes.** Required for local setup. Still connects via API with no special privileges. |

## 12. Open Questions

1. **Spectator mode:** Should clients be able to "watch" a player's session (with permission) for streaming/coaching?

2. **Client plugin system:** Should `sb` support plugins/scripts for automation (like TWX Proxy for TW2002)?

---

## 13. Summary

| Component | Ships With Daemon | Access Method |
|---|---|---|
| Game Daemon (`sbd`) | ✓ | N/A (headless service) |
| API (JSON-RPC 2.0) | ✓ | Unix socket (always), TCP/WebSocket (after setup), internet (opt-in TLS) |
| P2P Network | ✓ | libp2p (node-to-node only) |
| `sbadmin` CLI | ✓ | OS-level (systemd, config files, state) |
| `sb` Gameplay CLI | ✓ | API client (required for setup, same API as third-party clients) |
| Star System Visualizer (`web/`) | ✓ (opt-in, read-only) | `[web]` HTTP + WS (`GET /api/v1/*`, `/ws/v1/events`) or standalone `?backend=` |
| Interactive Gameplay Web UI | ✗ (third-party) | → API (WebSocket) |
| Mobile App | ✗ (third-party) | → API (WebSocket) |
| Desktop GUI | ✗ (third-party) | → API (WebSocket) |
| Bots/Tools | ✗ (third-party) | → API (TCP) |

**The daemon ships with: the game engine, the API, the P2P layer, `sbadmin`, and `sb`.**

The daemon is headless by default; the optional built-in Star System Visualizer (`[web]`, `sbd --web` / `--web-listen`) provides a strictly read-only browser observatory without exposing any admin or key surfaces. `sb` provides the player-facing CLI interface and is the only way to perform initial node setup (requires local Unix socket access). After setup, any API client can be used for gameplay.

- **Homestar nodes** host a native species that plays the game through the API.
- **Fallow nodes** have no native species and serve read-only data for the galaxy.
- **Node administration** is handled by `sbadmin` at the OS level, completely separate from the game API.
- **The P2P network** handles all node-to-node communication. Players never interact with it directly.
- **Internet access** is opt-in (`expose_internet = true`) for remote play via WebSocket+TLS.
