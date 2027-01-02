# Starbitrage

**Decentralized space trading where the network IS the galaxy.**

> *Lawful chartered economic entities — traders, corporations, syndicates, and
> privateer houses — compete through trade, arbitrage, and rivalry across a
> fully decentralized peer-to-peer network whose topology defines the game
> universe.  Piracy exists as a world event, not a playstyle: charter
> conventions keep commerce lawful while leaving room for ambush, embargo,
> and blockaded trade lanes as emergent system history.*

Every player runs a game node.  Every node IS a star system.  The network between
players IS interstellar space.  There is no central server — the galaxy emerges from
the players who inhabit it.

---

## Key Principles

- **Decentralized** — No central server.  Each player's app is a sovereign game node.
- **Emergent Universe** — Galaxy topology is defined by actual network connectivity between nodes.
- **Cryptographically Fair** — Planet resources are generated from verifiable random functions — provably fair, not manipulable.
- **Tokenized Economy** — In-game assets (ships, cargo, equipment, territory) are cryptographic tokens.
- **Distance = Latency** — Network hops between nodes define interstellar distance, creating natural trade routes and strategic geography.

---

## Requirements

| Requirement | Notes |
|-------------|-------|
| **Rust ≥ 1.85** | [Install via rustup](https://rustup.rs) |
| **`make`** | Required by the installer and the build targets (#103) |
| **Linux or macOS** | Windows is untested |
| **A network connection** | Outbound TCP only — **no router port forwarding required** for player nodes (NAT/CGNAT works automatically via Circuit Relay v2 + DCUtR) |

---

## Installation

<!-- install-start -->

### Option A — Build from Source (all platforms)

```bash
# Clone under the Starbitrage name (the public repository lives at
# RogueSignalio/starbitrage):
git clone https://github.com/RogueSignalio/starbitrage.git
cd starbitrage
make build          # or: cargo build --release --workspace
```

Binaries are placed at `target/release/sb`, `target/release/sbd`, and
`target/release/sbadmin`. (The workspace's `default-members` includes `sb`,
so a plain `cargo build --release` with no flags also builds all three —
`--workspace` is shown here to be explicit and to match `make`.)

### Option B — Interactive Installer (Linux/macOS)

The installer builds from source, places binaries in `~/starbitrage/bin`
(default; recorded in `~/.starbitrage/install-prefix` for upgrades, #109), and
optionally sets up a systemd user service so `sbd` starts automatically.

```bash
./install.sh                   # interactive (prompts for all options)
./install.sh -y                # non-interactive; auto-installs systemd service if the user bus is available
./install.sh -y --no-systemd   # non-interactive; skip systemd service setup
./install.sh --help            # see all options
```

The installer checks for `make` (#103) and a Rust toolchain, offering to
install one via `rustup` if missing (and recovering automatically when a
rustup shim has no default toolchain, #105).  When the user systemd bus is
usable, it provisions a 256-bit `/dev/urandom` CSPRNG keystore passphrase at
`~/.config/starbitrage/keystore.pass` (mode `0600`, preserving any existing
`STARBITRAGE_*` / credential source) and wires
`~/.config/systemd/user/sbd.service.d/passphrase.conf` (mode `0600`,
`STARBITRAGE_KEYSTORE_PASSPHRASE_FILE`).  On hosts without a usable user
systemd bus (or with `--no-systemd`), it warns, writes the same 256-bit
`keystore.pass` file, prints `STARBITRAGE_KEYSTORE_PASSPHRASE_FILE` plus manual
start instructions, and completes successfully (#104/#106).  To install
system-wide (to `/usr/local/bin/`):

```bash
./install.sh -y --system
```

To uninstall (binaries and game dirs are removed; `~/.starbitrage` data —
config, keyfile, peers, database — is preserved):

```bash
./install.sh -y --uninstall
```

### Option C — Git-Free Release Tarball (hosts with Git < 2.42)

The repository uses Git `object-format=sha256`, which Git < 2.42 cannot
clone.  For those hosts, install straight from the signed release tarball:

```bash
curl -fsSL https://github.com/RogueSignalio/starbitrage/archive/refs/tags/v0.10.1.tar.gz | tar -xz
cd starbitrage-0.10.1
./install.sh -y
```

<!-- install-end -->

---

## First Run

### 1. Start the Daemon

```bash
# From source build:
./target/release/sbd

# From installed binaries:
sbd
```

`sbd` creates a default configuration file at `~/.starbitrage/config.toml` on
its first run.  On a first-ever start (`peers.json` absent or empty) it dials
the compiled-in bootstrap list (Galactic Center at
`starbitrage.roguesignal.io:4001`, PeerId
`12D3KooWMP9JJjmr3ibHVKVtekpdCqD7xtk7JtsoPJuViTzJ6u5V`) and any configured
`favored_peers` to discover the network.  On later starts it dials routable peers restored from
`peers.json`, falling back to the bootstrap list immediately if all retained
known peers are address-less (#108) or within `bootstrap_fallback_secs`
(default 30 s) if every known peer fails.

> **Running an isolated/offline test node?** An empty `bootstrap_nodes` list
> does **not** mean "no bootstrap" — it means "use the compiled-in Galactic
> Center default," so a node with no other peers will still try to reach
> production. To keep a test node fully offline, give it a dead loopback
> bootstrap address instead, e.g.
> `bootstrap_nodes = ["/ip4/127.0.0.1/tcp/1/p2p/12D3KooW..."]` (any syntactically
> valid, unreachable peer ID works). A proper opt-out flag is tracked as
> issue #97.

You should see log output like:

```
INFO sbd: Starbitrage Daemon (sbd) starting version=0.10.1
INFO sbd: Node identity ready peer_id=12D3KooW...
INFO sbd: P2P listening addr=/ip4/0.0.0.0/tcp/4001
INFO sbd: Known-peer dial started
```

### 2. Verify Network Connectivity

In a separate terminal, check node status with `sb` (human-readable) or `sbadmin` (raw JSON):

```bash
sb node status
```

Expected output (example for a node behind home NAT):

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

```bash
sb node peers             # formatted peer table (connection/last-connection, reachability, favored)
sbadmin network status    # JSON-RPC node.status output
sbadmin network peers     # JSON-RPC node.peers output (active connection_type + last_connection_type)
```

Example `sb node peers` output (relayed `/p2p-circuit` links close after 5 s
idle while retaining `last_connection_type`, #125):

```
Peer ID                                               Connection                          Reachability  Favored
---------------------------------------------------------------------------------------------------------------
12D3KooWA1b2C3d4E5f6G7h8J9k0L1m2N3p4Q5r6S7t8U9v0W1x2  direct (connected)                  direct        favored
12D3KooWZ9y8X7w6V5u4T3s2R1q0P9n8M7k6J5h4G3f2E1d0C9b8  disconnected (last: relayed)        relay-only
Total known peers: 2 (1 connected)
```

### 3. Your First Star System

Once `sbd` is connected, you can interact with the galaxy:

```bash
sb system candidates    # view star system generation candidates
sb --help               # full command reference
```

---

## Configuration

The daemon reads `~/.starbitrage/config.toml`.  A commented default is written
on first run (`sbd --init-config` writes it explicitly).  Key settings:

```toml
[daemon]
data_dir = "~/.starbitrage"    # where keys, DB, and peers are stored
log_level = "info"              # trace | debug | info | warn | error
pid_file = "sbd.pid"           # resolved inside the data dir (#119); system installs use /run/starbitrage/sbd.pid

[node]
node_type = "homestar"          # "homestar" (active) or "fallow" (observer)
# bootstrap = false             # DEPRECATED since 0.7.0 — ignored if present

[api]
unix_socket = "~/.starbitrage/sbd.sock"

[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"] # or [] for pure outbound-only NAT nodes (no inbound listener)
bootstrap_nodes = []            # empty = use compiled-in bootstrap list on first start / fallback
max_peers = 50                  # static ceiling; the live cap is bandwidth-derived and floored at
                                 # min(max_peers, max(10, rotating_slots+1)) (issues #82, #96)
peer_store_file = "peers.json"
dht_refresh_interval_secs = 300 # stable public nodes often set this to 60
kad_mode = "auto"               # "auto" | "server" | "client" (auto stays client until a direct external addr is confirmed)
relay_max_reservations = 128    # relay *server* reservation limit (0 disables relay serving)
relay_max_circuits = 16         # relay *server* concurrent circuit limit
reconnect_initial_delay_secs = 5
reconnect_max_delay_secs = 300
reconnect_interval_secs = 5
relay_enabled = true            # relay traffic for other peers when directly reachable (Circuit Relay v2)
max_relay_reservations = 3      # outbound relay *client* reservations held when behind NAT (0 disables; issue #111)
external_addrs = []             # concrete public multiaddrs (host + /tcp/<port>) for static port-forward / DNS relays (issue #111)
relayed_circuit_idle_secs = 5   # idle timeout before closing an on-demand /p2p-circuit connection (issue #111)
inbound_handshake_timeout_secs = 10 # pre-handshake deadline before disconnecting scanners/crawlers (issue #102)
max_pending_pre_handshake = 32  # max simultaneous pre-handshake inbound connections (issue #102)
favored_peers = []              # multiaddrs that get persistent reconnection
re_attest_timeout_secs = 604800 # 7 days; genesis-certificate re-attestation deadline (issue #80)
# budget_mbps = 100             # optional bandwidth budget in Mbps; unset = capacity probing (issue #89)
available_default_mbps = 1.0
cap_recompute_window_secs = 30
min_settling_interval_secs = 5
active_defer_secs = 5
reserved_floor = 0
bootstrap_fallback_secs = 30
peer_save_interval_secs = 300
auto_favored_max_share = 0.5    # max share of live cap for auto-favored peers
capacity_probe_interval_secs = 600
capacity_probe_hold_secs = 300
capacity_probe_step = 1.25
capacity_health_window_secs = 30 # congestion-detection window, seconds (issue #96)
# capacity_min_peers = 10        # optional override of the peer-cap floor (issue #96)
rotating_slots = 3              # slots reserved for short-lived/new peers (min 1)
rotation_settle_secs = 600
long_held_min_secs = 3600
disproportionate_share_threshold = 0.5
keepalive_interval_secs = 20    # NAT-safe 20 s app keep-alive Ping on standing links (issue #111)
idle_close_threshold_secs = 100 # 5 missed 20 s Pongs = 100 s before closing a stuck standing link (issue #111)

[reputation]                    # peer reputation/promotion tunables (issue #79); all optional, shown with defaults
alpha = 0.3                     # EWMA smoothing factor
theta_promote = 0.7             # score threshold to promote a peer to auto-favored
theta_demote = 0.5              # score threshold to demote (must be < theta_promote)
```

`sbd` writes a complete commented default with all 17 `[reputation]` tunables
on first run. Partial TOML sections (for example, a `[daemon]` block setting
only `data_dir`) inherit defaults for any omitted keys (#119). See
[`ARCH_DAEMON.md`](ARCH_DAEMON.md#23-configuration-system-srcdaemonconfigrs)
for the full field reference and defaults.

### Custom Data Directory

To use a non-default data directory, either:

1. Set the `data_dir` field in `config.toml`, or
2. Set the environment variable at runtime:
   ```bash
   export STARBITRAGE_DATA_DIR=/path/to/your/data
   sbd
   ```

`STARBITRAGE_DATA_DIR` is the only recognized spelling of this variable.

### Running Behind NAT / Outbound-Only (No Port Forwarding Required)

Player nodes behind home routers, firewalls, or CGNAT work out of the box with **zero port forwarding**:
- With the default `listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]`, peers automatically verify reachability during the protocol `1.1.0` handshake (floor `1.0.0`) (recording `direct` reachability on outbound direct-TCP dials, #117), classify an unreachable NAT'd node without any reputation or capacity penalty, and prompt `sbd` to reserve up to `max_relay_reservations = 3` Circuit Relay v2 `/p2p-circuit` slots across single-IP, multi-IP, or DNS relays (#116; opening relayed circuits on demand for genesis/unicast and closing them after `relayed_circuit_idle_secs = 5`).
- If you know your node will never accept inbound TCP connections, you can skip binding a local listen port and settle outbound-only status in a single handshake RTT:
  ```toml
  [network]
  listen_addrs = []
  ```
- Conversely, if you operate a **publicly reachable node behind a static port forward or DNS hostname** (so you want to serve Circuit Relay v2 reservations for NAT'd players), declare your concrete public multiaddress in `external_addrs`:
  ```toml
  [network]
  listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
  external_addrs = ["/ip4/203.0.113.10/tcp/4001"]   # or "/dns4/node.example.org/tcp/4001"
  ```

### Connecting to a Different Bootstrap Node

Edit `bootstrap_nodes` in `config.toml`:

```toml
[network]
bootstrap_nodes = [
    "/dnsaddr/your.bootstrap.host/p2p/12D3KooW..."
]
```

### Master Secret (Identity Recovery)

To use a deterministic node identity (e.g. for recovery or multi-node setups):

```bash
sbd --master-secret <64-hex-char-secret>
# or: export STARBITRAGE_MASTER_SECRET=<64-hex-char-secret>
```

If `STARBITRAGE_MASTER_SECRET` is unset, `sbd` generates a fresh random
identity on first start (#124; #120 3A: legacy spellings are never
consulted).

### Keystore Passphrase (Encrypted Node Identity)

Since issue #84, `sbd` always encrypts `node_keyfile.json` (Argon2id + XChaCha20-Poly1305)
and needs a passphrase to load or generate it — unless you pass `--master-secret`.
Running `./install.sh` automatically provisions a 256-bit `/dev/urandom` CSPRNG
passphrase at `~/.config/starbitrage/keystore.pass` (mode `0600`, never
overwriting an existing file) and, for systemd user installs, configures
`~/.config/systemd/user/sbd.service.d/passphrase.conf`.
On first manual run with no passphrase source configured, `sbd` prompts
interactively on a TTY. For unattended/service use, `sbd` checks `STARBITRAGE_*`
sources exclusively in this order (legacy variable names are never consulted):

```bash
# systemd LoadCredential/SetCredential, read from $CREDENTIALS_DIRECTORY/keystore-passphrase
# — or —
export STARBITRAGE_KEYSTORE_PASSPHRASE_FILE=~/.config/starbitrage/keystore.pass   # (or /etc/starbitrage/keystore.pass)
# — or —
export STARBITRAGE_KEYSTORE_PASSPHRASE="correct horse battery staple"
sbd
```

An empty env var or file is treated as unset, and `sbd` fails closed (refuses
to start) if no passphrase can be obtained and stdin is not a TTY.

---

### Observatory Web UI (`[web]`, `sbd --web`, `--web-listen`)

The daemon ships a built-in, strictly read-only HTTP + WebSocket observatory
(Deep-Space Observatory design system — see `DESIGN.md`):

```toml
[web]
enabled = false                  # opt-in: zero HTTP sockets unless enabled
listen_addr = "127.0.0.1:8080"  # bind address (port 0 = OS-assigned)
cors_origins = []                # [] = same-origin; ["*"]; or explicit origins
```

```bash
sbd --web                        # enable with the configured address
sbd --web-listen 127.0.0.1:8080  # override the bind address (implies --web)
```

Endpoints: `GET /` — the Deep-Space Observatory landing page (live galaxy
status pill, observatory pillars, copyable quick-start strip) — and
`GET /galaxy` — the 4-tier Star System Visualizer / Galactic Map
(`#system=<32-hex>` deep links are shareable and restore on cold boot),
plus `/index.html` and `/galaxy.html` aliases, static assets
(`/landing.js`, `/styles.css`, `/app.js`, `/math.js`, `/favicon.svg`, and
`/assets/{file}`), and the JSON surface `/api/v1/meta`, `/api/v1/galaxy`,
`/api/v1/systems/{system_id}` (with the 3-state `liveness` object:
`online` is `true`, `false`, or `null` for never-probed systems),
`/api/v1/systems/{system_id}/clock`, and `/ws/v1/events`.  Only `GET`
exists (mutations answer `405`); no admin RPCs, key material, or network
plumbing are ever exposed through it.

For a standalone `web/` deployment (UI served from a different origin),
set `cors_origins` to the viewer origin and point the UI at the daemon with
`?backend=https://<daemon-host>` — only `http`/`https` backend schemes are
accepted (anything else falls back to same-origin).

## CLI Quick Reference

### `sbd` — Daemon

| Command | Description |
|---------|-------------|
| `sbd` | Start the daemon with default config |
| `sbd --config /path/to/config.toml` | Use a custom config file |
| `sbd --init-config` | Write a complete default `config.toml` and exit |
| `sbd --init-config --budget-mbps 100` | Write a config with a bandwidth budget |
| `sbd --log-level debug` | Override log level |
| `sbd --web` | Enable the built-in read-only Star System Visualizer web server |
| `sbd --web-listen <ADDR:PORT>` | Bind address for the visualizer web server (implies `--web`) |
| `sbd --help` | Full option reference |

### `sbadmin` — Admin CLI

| Command | Description |
|---------|-------------|
| `sbadmin network status` | Pretty-printed JSON `node.status`: peer ID, version (`0.10.1`), protocol (`1.1.0`), reachability, NAT status, relay reservations/circuits, pre-handshake depth, peer count |
| `sbadmin network peers` | Pretty-printed JSON `node.peers`: all known peers with `state`, active `connection_type` (`null` when disconnected), persisted `last_connection_type`, `reachability`, and favored flags (#125) |
| `sbadmin --version` | Print `sbadmin` version |
| `sbadmin --help` | Full command reference |

### `sb` — Game CLI

| Command | Description |
|---------|-------------|
| `sb init --data-dir <PATH>` | Create and initialise a data directory (offline, no daemon required) |
| `sb init --db <PATH>` | Initialise a specific database file path (offline, no daemon required) |
| `sb node status` | Version, protocol (`1.1.0`), reachability, NAT status, relay reservations (`active/max`) + circuit addresses, pending pre-handshake count, and connected peer count |
| `sb node peers` | List known peers (including idle `relay-only` and address-less peers) with `<type> (connected)` / `disconnected (last: <type>)` / `disconnected` status, reachability (`direct`, `relay-only`, ...), and favored flag (#125) |
| `sb system candidates` | View star system generation candidates |
| `sb system generate` | Request a new candidate star system from the network |
| `sb system show <name>` | Show full details for a system |
| `sb system keep <id>` | Commit a candidate system as your star |
| `sb system discard <id>` | Discard a candidate system |
| `sb --help` | Full command reference |

---

## Troubleshooting

### `sbd` or `sb` not found after install

The installer adds the binary directory to your shell rc file.  Open a new
terminal, or source it manually:

```bash
source ~/.bashrc    # bash
source ~/.zshrc     # zsh
```

Or use the full path immediately:

```bash
~/starbitrage/bin/sbd
```

### `sbd` fails to connect to the network

Check the daemon log for connection errors:

```bash
sbd --log-level debug
```

Common causes:
- **Outbound TCP blocked by firewall** — player nodes do **not** need inbound TCP 4001 open (outbound-only NAT works automatically), but outbound TCP to bootstrap/relay peers (default port 4001) must be allowed
- **Version mismatch (`UPGRADE_REQUIRED`)** — `v0.10.1` uses wire protocol `1.1.0` (`MIN_PROTOCOL_VERSION = 1.0.0`, so `v0.10.x` and `v0.9.x` interoperate) over versionless `/starbitrage/*` streams and rejects `0.8.0` (`3.0.0`), `0.7.1` (`2.0.0`), or older peers; ensure your binary is `0.10.1` (`sbd --version`)
- **No internet access** — `sbd` needs to reach `starbitrage.roguesignal.io` (or your configured `bootstrap_nodes`) on first start
- **Another `sbd` already running** — check with `ps aux | grep sbd`; use `sbadmin network status` to verify

### Port conflict on 4001

Edit `~/.starbitrage/config.toml`:

```toml
[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/14001"]   # use a different port
```

### `sbd` stops when you log out

Set up the systemd user service:

```bash
./install.sh -y --systemd
```

Or run `loginctl enable-linger $USER` if the service is already installed.

### Raising capacity to serve more peers

A node that wants to accept many peers (the equivalent of the old Galactic
Center bootstrap role) differs from an ordinary node only in configuration:

```toml
[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
external_addrs = ["/ip4/203.0.113.10/tcp/4001"]   # concrete public IP or /dns4/<hostname>/tcp/4001 (required behind static NAT/DNS for relay serving)
max_peers = 500
budget_mbps = 100
kad_mode = "server"
relay_enabled = true
relay_max_reservations = 1024
relay_max_circuits = 512
rotating_slots = 50
dht_refresh_interval_secs = 60
```

The live connection cap is derived from the bandwidth budget (B path) or from
probing (C path) and is clamped to `max_peers`.  Favorites never occupy the
`rotating_slots` slots; user favorites may fill the remaining slots, while
auto-favored peers are capped at `auto_favored_max_share` of the live cap.

The cap can never fall below the floor
`min(max_peers, max(10, rotating_slots + 1))`, and a node with no persisted
`capacity.json` cold-starts at `max(min(max_peers, 50), floor)`. With the
`rotating_slots = 50` recipe above, both the floor and the cold start are
**51**, not 10 — a deliberate consequence of the floor formula, not a
regression. Congestion (and the resulting cap reduction) is now only
signaled by timeouts or keep-alive RTT inflation, evaluated once per
`capacity_health_window_secs` (default 30s); ordinary dial failures and
self-inflicted handshake/Announce/keep-alive `ResponseOmission`s (#93, #96, #122) never lower the cap.
See `ARCH_DAEMON.md` §5.5 for the full classification and recovery rules.

`sbadmin network status` and `sb node status` do not yet report the derived
cap, learned level, or ceiling — the only place this is currently visible is
the `Loaded capacity snapshot` INFO log line at startup (tracked as issue
#98).

### Checking daemon status when it's a service

```bash
systemctl --user status sbd.service
journalctl --user -u sbd.service -f    # follow logs
```

---

## License

**PolyForm Noncommercial License 1.0.0** — see [LICENSE](LICENSE)
(`Required Notice: Copyright (c) 2026 Rogue Signal`).  Commercial licensing is
available separately from Rogue Signal.  Contributions are governed by
[CONTRIBUTING.md](CONTRIBUTING.md): you retain your work under
`MIT OR Apache-2.0`, and Rogue Signal may distribute it under both the
noncommercial license and separate commercial terms.

> *The classic space trading game lineage is referenced as inspiration only.
> This project is an independent decentralized reimagining and is not
> affiliated with or endorsed by any prior game's rights holder.*

## Origin

Inspired by [Trade Wars 2002](https://wiki.classictw.com/) (1991), the legendary
BBS door game that influenced EVE Online, Star Citizen, the X series, and an entire
generation of space trading games.

---

## For Contributors & Developers

See [DEVELOPMENT.md](DEVELOPMENT.md) for:
- Phase roadmap and project status
- Architecture overview (P2P stack, protocols, peer management)
- Build and test instructions
- Contribution guidelines and PR process
- Source layout and design spec references
