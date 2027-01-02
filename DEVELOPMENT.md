# Starbitrage — Developer Guide

This document is for contributors, node operators, and anyone who wants to
understand the project internals.  **Players looking to install and start playing
should read [README.md](README.md) instead.**

---

## Project Status

### Phase Roadmap

| Phase | Status | Description |
|-------|--------|-------------|
| **Phase 1** | ✅ Complete | Core P2P daemon (`sbd`) and admin CLI (`sbadmin`) — libp2p swarm, Noise encryption, Yamux multiplexing, Identify, Kademlia DHT, Unix socket JSON-RPC API |
| **Phase 2** | ✅ Complete | Bootstrap node (Galactic Center) mode, peer management with connection lifecycle, DHT improvements, auto-reconnect with exponential backoff, peer store persistence |
| **Phase 3** | ✅ Complete | Handshake protocol (version negotiation, 3-minor-version compatibility window), node announcement gossip, PID file management |
| **Phase 4** | 🔄 In Progress | Network entropy exchange for star system genesis (issue #30); database-backed star system storage |
| **Phase 5** | ✅ Complete | Peer reputation/promotion policy, signed Announce + PeerId↔pubkey binding + key rotation, three-key (node/system/species) architecture, dynamic bandwidth-derived `max_peers`, SQLite schema migrations with online backup, encrypted node keystore (Argon2id + XChaCha20-Poly1305), bandwidth cap enforcement — issues #79–#85, #89, #96. |
| **v0.8.0 (NAT & Hardening)** | ✅ Complete | Outbound-only NAT traversal (handshake reachability negotiation, targeted 2-attempt dial-back, `ReservationManager` Circuit Relay v2 reservations, `KadMode::Auto` client pinning, standing-vs-on-demand keep-alive split + 5 s relayed circuit reaper, scope-matched private/LAN address filtering, `identify` `cache_size = 0`, 20 s / 100 s NAT-safe keep-alive defaults, 45 ms announce/entropy pacing + active-genesis circuit pinning), `#102` `PreHandshakePeers` staging, and `#110` per-IP rate-limited inbound error logging. |
| **v0.9.0 (Starbitrage Rebrand & Unified Wire 1.0.0)** | ✅ Complete | Full Starbitrage rebrand (`#112`: `starbitrage` + `sb` crates; `sb`, `sbd`, `sbadmin` binaries; `PolyForm-Noncommercial-1.0.0` `LICENSE` + `MIT OR Apache-2.0` inbound `CONTRIBUTING.md`; `starbitrage/*` HKDF/Ed25519 domains with `node_keyfile.json` `PeerId` continuity), unified `1.0.0` wire protocol over 8 versionless `/starbitrage/*` streams (`starbitrage/0.9.0` Identify agent), `~/starbitrage` user install prefix (`#109`), `{data_dir}/sbd.pid` non-root PID default (`#119`) + partial-section serde defaults (`S1A`), `198.18.0.0/15` RFC 2544 private filtering (`#113`), multi-IP/DNS relay circuit matching (`#116`), outbound direct-TCP `PeerReachability::Direct` (`#117`), and installer/build/test hardening (`#103`–`#107`, `#118`, `S1B`). |
| **v0.9.1 (Polish & Hardening)** | ✅ Complete | Load-derived `first_ever_start`, `merge_startup_config_peers`, address-less `PeerInfo` retention (`removed_peers == 0`), and immediate address-less bootstrap fallback (`#108`); `AppKeepalive` self-inflicted `ResponseOmission` guard and solicited `Pong` rate-limit exemption (`#122`); persisted `last_connection_type`, `null` disconnected `connection_type`, and widened 34-char `sb node peers` column (`#125`); clean `sbd --help` `--master-secret` operator prose (`#124`); `CARGO_BIN_EXE_sbd`-anchored `sb_bin_path()` and `Cargo.toml` `tempfile` dev-dependency dedup (`#123`); and 8-thread live-swarm test margins (`#118`; wire `PROTOCOL_VERSION` stays `1.0.0`, `starbitrage/0.9.1` Identify agent). |
| **v0.9.2 (Clean-Slate Public Cutover)** | ✅ Complete | Galactic Center domain cutover to `starbitrage.roguesignal.io:4001` (PeerId `12D3KooWMP9JJjmr3ibHVKVtekpdCqD7xtk7JtsoPJuViTzJ6u5V`, `#120`), public repository at `https://github.com/RogueSignalio/starbitrage`, strict `STARBITRAGE_*`-only environment variable resolution with permanent fail-closed 256-bit `/dev/urandom` CSPRNG `keystore.pass` + `sbd.service.d/passphrase.conf` installer provisioning (`#120`), `0.9.2` version bump with wire `PROTOCOL_VERSION` pinned at `1.0.0` over versionless `/starbitrage/*` streams (`#120`), and deterministic `tc_122_005` rate-limiter re-seed under CPU contention (`#128`). |
| **v0.10.0 (Star System Visualizer)** | ✅ Complete | Built-in opt-in read-only `axum 0.8` HTTP + WebSocket visualizer (`[web]`, `--web`, `--web-listen`, `GET /`, `/api/v1/{meta,galaxy,systems/:id,systems/:id/clock}`, `/ws/v1/events`), embedded zero-bundler `web/` with standalone `?backend=<url>` portability and Deep-Space Observatory `DESIGN.md`, wire `1.1.0` minor bump (`MIN_PROTOCOL_VERSION = "1.0.0"`) adding `/starbitrage/galaxy` and `/starbitrage/system` (`supports_galaxy_v1_1` capability-gated), SQLite `v7` additive `discovered_systems` catalog, Rust↔JS Keplerian `f64` parity (`src/physics/orbits.rs` ↔ `web/math.js`), `50 → 53` config migration backfill, genesis verification signature ordering fix, `storage::load_system` ring/position reload fix, and Git-free `v0.10.0.tar.gz` install documentation (`#16`). |
| **v0.10.1 (Landing Page, Mobile Observatory & Sync-Trust Patch)** | ✅ Complete | Deep-Space Observatory landing page at `GET /` (`web/index.html` + `web/landing.js`) with the 4-tier visualizer on its own `GET /galaxy` route (`web/galaxy.html`, `#system=` deep links, Tiers 0–2 pan/pinch-zoom camera, desktop hover vs. touch long-press parity, mobile-first anti-collision HUD + `45dvh` survey bottom sheet) (`#29`); SQLite `v7 → v8` additive migration preserving signed `SyncCatalog` payload fields (`origin_created_at`, `origin_is_live_ceremony`) + `last_probed_at`, with startup local self-heal re-announcing stale pre-`v8` rows over stale timestamps and ceremony-beam suppression on bulk `SyncCatalog` / startup sync (`#30`); `sb` CLI hint hygiene with a repo-wide word-boundary regression guard (`#31`); immediate local `online: true` stamping and the 3-state on-demand `online: true|false|null` liveness REST/WS contract (`LOCKED` / `UNPROBED` / `OFFLINE (ANOMALY)`, zero background remote sweeps) (`#32`, `#33`); wire `PROTOCOL_VERSION` stays `1.1.0` (`starbitrage/0.10.1` Identify agent). |

Full design documents live in [`design_specs/`](design_specs/), with the master spec at [`design_specs/SPEC.md`](design_specs/SPEC.md).

---

## Architecture Overview

### Core Components

Starbitrage is composed of three primary binaries:

- **`sbd` (Starbitrage Daemon)** — The asynchronous peer-to-peer daemon that forms the backbone of the decentralized galaxy. It handles:
  - Identity management (Ed25519 keypair + HKDF-SHA256 derivation)
  - Secure P2P transport (TCP + Noise XX + Yamux)
  - Peer discovery and routing (Identify + Kademlia DHT on `/starbitrage/kad`)
  - Peer lifecycle management (max-peer enforcement, auto-reconnect, peer store)
  - Version negotiation (Handshake protocol on `/starbitrage/handshake`)
  - Post-handshake peer presence gossip (Announce protocol)
  - Unix socket JSON-RPC listener for local administration
  - Network entropy exchange for star system genesis (Phase 4)

- **`sbadmin` (Starbitrage Admin CLI)** — The command-line tool for interacting with a running `sbd` daemon. Communicates over the local Unix socket. Provides subcommands for network status, peer listing, and system info.

- **`sb` (Starbitrage Game CLI)** — The reference gameplay interface. Currently a thin JSON-RPC client that talks to `sbd`. In future phases, `sb` will be the primary player interface for star system genesis, species creation, and trading.

### P2P Daemon Implementation

The `sbd` daemon is built on `tokio` and `libp2p`. For full implementation details, see [`ARCH_DAEMON.md`](ARCH_DAEMON.md).

**Identity & Security:**

Each node has a unique Ed25519 keypair (`NodeIdentity`) with an associated `PeerId` (derived from the public key), persisted at `~/.starbitrage/node_keyfile.json` (mode 0600). The identity can be randomly generated on first start or deterministically derived from a 32-byte Master Secret via HKDF-SHA256 (`info: starbitrage/node/ed25519`), allowing identity recovery and multi-node coordination.

All P2P communication is encrypted with the **Noise XX handshake** and multiplexed via **Yamux**.

**Network Protocols:**

| Protocol | ID | Description |
|----------|----|-------------|
| Identify | `/starbitrage/identify` | Announces `starbitrage/0.10.1` agent version and listen addresses (`cache_size = 0`, `push_listen_addr_updates = true`) |
| Kademlia | `/starbitrage/kad` | Peer routing and discovery; isolated from the public IPFS DHT (`Public`/`Dns` non-relayed addresses only) |
| Handshake | `/starbitrage/handshake` | Unified protocol `1.1.0` (floor `1.0.0`) version and reachability negotiation |
| Reachability | `/starbitrage/reachability` | Post-handshake async dial-back verdict delivery (`ReachabilityNotice` → `ReachabilityAck`) |
| Announce | `/starbitrage/announce` | Post-handshake signed peer presence gossip (per-recipient scoped, ≥ 45 ms per-target paced) |
| Entropy | `/starbitrage/genesis/entropy` | Commit-reveal-verify genesis entropy exchange (supports on-demand `/p2p-circuit` dials) |
| Galaxy | `/starbitrage/galaxy` | Paginated galaxy-map catalog sync (12 systems/page) and 1-hop verified ceremony gossip (`v0.10.0`, `#16`) |
| System Probe | `/starbitrage/system` | Peer-routed signed clock & liveness probe (`starbitrage/system_clock`, local / direct / 1-hop forwarded; `v0.10.0`, `#16`) |
| App Keep-Alive | `/starbitrage/keepalive` | Application `Ping`/`Pong` liveness & RTT sensor on standing connections (default 20 s / 100 s) |
| Disconnect | `/starbitrage/disconnect` | Explicit disconnect notices (`CAP_PRUNED`, `ROTATION_EVICTED`) |
| Ping | (libp2p built-in) | Transport RTT trace & 3-strike half-open connection closer — does **not** keep connections alive |

**Version Compatibility & Reachability (Unified Wire Protocol `1.1.0`, floor `1.0.0`):**

> **Updated for issue #16 (v0.10.0 — minor bump from `1.0.0` to `1.1.0` over 10 versionless `/starbitrage/*` streams).**
> All ten `/starbitrage/*` libp2p stream protocol IDs are versionless (`src/daemon/protocol.rs` defines 7 constants,
> `transport.rs` registers `/starbitrage/identify` and `/starbitrage/kad`, `keepalive.rs` defines `/starbitrage/disconnect`).
> Compatibility is negotiated once via `protocol::handshake_compatible()` (using `strict_semver()`) on
> `HandshakePayload.protocol_version` (`PROTOCOL_VERSION = "1.1.0"`,
> `MIN_PROTOCOL_VERSION = "1.0.0"`), not `software_version`. Outbound `/starbitrage/galaxy` and
> `/starbitrage/system` streams are capability-gated per peer (`supports_galaxy_v1_1`) so `v0.10.0` and `v0.9.x` interoperate.

Two nodes are compatible when both `protocol_version` strings parse strictly as canonical `major.minor.patch` semver, their major versions match, `is_compatible()` holds (`their_minor + 2 >= my_minor`, so `1.0.0` is forward-compatible with `1.2.0`), and each peer meets the other's declared `min_compatible` floor. Cross-major peers (`3.0.0` / `2.0.0`) receive `Reject(UPGRADE_REQUIRED, "1.0.0")` and disconnect after `ResponseSent` flushes the rejection, while pre-`0.9.0` legacy stream IDs fail multistream-select negotiation outright. Compatible peers are promoted out of `PreHandshakePeers` (#102) into `PeerManager` at the capacity gate, record `PeerReachability::Direct` on outbound direct-TCP dials (#117), and settle inbound reachability either inline (`OutboundOnly` → `UnreachablePromptRelay`) or via a 2-attempt observed-IP dial-back + `/starbitrage/reachability` notice. See `ARCH_DAEMON.md` §2.7 and §6 for details.

### Peer Management (Phase 2)

The `PeerManager` (`src/daemon/peers.rs`) tracks all peers through the full connection lifecycle:

- **Connection state**: `Connected → Disconnecting → Disconnected`
- **Handshake-gated max-peer enforcement (#102)**: Incoming and outgoing connections first stage in `PreHandshakePeers` (`inbound_handshake_timeout_secs = 10`, `max_pending_pre_handshake = 32`), taking zero `PeerManager` slots until the Starbitrage handshake completes. `max_peers` (default 50, static ceiling over the bandwidth-derived live cap) and non-rotating favorite capacity are enforced at handshake promotion.
- **Peer store persistence & startup merge**: Handshaked, favored, or announced peers are saved to `peers.json` (including per-peer `reachability` and `last_connection_type`, #125) on shutdown and every `peer_save_interval_secs`; un-handshaked scanners/crawlers never persist (#102). On startup, `merge_startup_config_peers` merges configured `favored_peers` as `Disconnected` (`is_favored = true`) and restores `bootstrap_nodes` addresses onto already-known `PeerInfo` rows without defeating bootstrap deferral, and `prune_unroutable_scoped` retains address-less `PeerInfo` records (`addrs: []`, `removed_peers == 0`) so peer metadata survives restarts and inbound NAT reconnects (#108).
- **Auto-reconnect & `RelayOnly` skip**: User-configured `favored_peers` reconnect with exponential backoff when their last connection closes (`num_established == 0`); non-favored `RelayOnly` peers are skipped by background startup/recovery mesh dials and reached on demand via `/p2p-circuit` (#111).
- **Handshake state & scoring**: `HandshakeState` (`Pending → Complete | Failed`) gates announcement and genesis targeting; `PeerScore` mirrors the live `ReputationEngine` quality score (`0..100`) for lowest-score-first pruning.

### Standing vs. On-Demand Keep-Alive (Issues #69, #79, #111)

`src/daemon/keepalive.rs` implements a **per-`ConnectionId`** keep-alive split:
- **Standing direct and DCUtR hole-punched links** return `connection_keep_alive() == true` at the swarm level for all peers and exchange periodic `/starbitrage/keepalive` application `Ping`/`Pong` frames every `keepalive_interval_secs = 20` (closing stuck links at `idle_close_threshold_secs = 100`, i.e. 5 missed Pongs, while keeping consumer/cloud NAT mappings alive).
- **On-demand `/p2p-circuit` relayed links** return `connection_keep_alive() == false`, receive no application keep-alive pings, and are actively closed by `sbd` after `relayed_circuit_idle_secs = 5` once in-flight requests and active genesis ceremony pins clear (defeating `libp2p-dcutr 0.14.1`'s failed-hole-punch circuit pinning). See [`ARCH_DAEMON.md` §2.2a](ARCH_DAEMON.md#22a-per-connection-keep-alive--connection-class-split-srcdaemonkeepalivers-issues-69-79-111).

### Peer Reputation, Signed Identity & Encrypted Keystore (Phase 5 — Issues #79–#85)

See [`ARCH_DAEMON.md` §5](ARCH_DAEMON.md#5-peer-reputation-signed-identity--encrypted-keystore-issues-7985) for the full design. Summary:

- **Reputation engine** (`src/daemon/reputation.rs`): replaces the old bootstrap-special-case peer admission logic with a scored, EWMA-based engine that promotes/demotes peers to/from auto-favored status (capped at `auto_favored_max_share` of the live cap, ranked below user favorites — issue #89) and feeds the dynamic `max_peers` cap. Configured via the new `[reputation]` TOML section (17 tunables, all validated).
- **Signed Announce + identity binding** (`src/crypto/mod.rs`, `src/daemon/protocol.rs`): `AnnouncementPayload` is wrapped in a `SignedAnnouncement`; a daemon verifies the sender's signature and PeerId↔pubkey binding, and detects/report conflicting sightings and unattested rotations as hard-error-class suspicion signals that lower reputation.
- **Key rotation** (`src/crypto/mod.rs`, `src/storage/rotation_store.rs`): dual-signed rotation chain lets a node change its PeerId/keypair while provably remaining the same logical identity. Records persist to `<data_dir>/key_rotations.json`.
- **Three-key architecture** (`design_specs/SPEC.md` §7): adds a Star System key between the Node key and Species key; see the SPEC for the full derivation chain.
- **Genesis re-attestation** (`src/storage/attestation.rs`): unreachable genesis-certificate owners get `re_attest_timeout_secs` (default 7 days) to re-attest before the certificate is marked `unverified-stale` — marked rows are never deleted and can clear back to verified in place.
- **Dynamic `max_peers` + capacity controller** (`src/daemon/bandwidth.rs`, `src/daemon/peers.rs`, issues #89 U6, #96): `max_peers` in config is now a static ceiling only; the live cap is derived by the `CapacityController` — a hard ceiling from `budget_mbps` when configured, or periodic probing (persisted to `<data_dir>/capacity.json`) when not — and `prune_to_cap()` disconnects surplus peers **only when over the live cap**, pruning ordinary peers first, then auto-favored, then user favorites, respecting `rotating_slots` and `active_defer_secs`. The derived cap can never fall below the floor `min(max_peers, max(10, rotating_slots + 1))` (new optional override: `capacity_min_peers`), and cold-starts at `max(min(max_peers, 50), floor)` when no `capacity.json` exists. Congestion is detected once per `capacity_health_window_secs` (default 30, new key) from timeouts and keep-alive RTT inflation only — ordinary dial failures and self-inflicted `ResponseOmission`s (`RateLimitedProtocol::{Announce, Handshake, AppKeepalive}` — #93, #96, #122, alongside solicited keep-alive `Pong` exemption from inbound rate limiting) never count, and at most one ceiling-lowering step happens per window. The ceiling recovers by probing upward on both the budgeted and unbudgeted paths. A persisted v1 `capacity.json` has its ceiling dropped and its level floored in memory on every load; the file is rewritten as v2 only on the controller's next save. See `ARCH_DAEMON.md` §5.5 for the full mechanism.
- **Scope-matched address filtering** (`src/daemon/addr_filter.rs`, issues #96, #111, #113): addresses learned from remote peers are classified by `AddrScope`. Loopback, unspecified, link-local, and multicast addresses are never stored or gossiped; `Private`/CGNAT/ULA/Docker addresses — including RFC 2544 benchmarking space `198.18.0.0/15` (#113) — are stored and gossiped **only** over `Private`-scoped LAN connections (stripped on public nodes and public-relayed links), while RFC 5737 documentation blocks remain `Public`, and Kademlia accepts only non-relayed `Public`/`Dns` addresses. `identify::Config` sets `with_cache_size(0)` to close libp2p-identify's unfiltered cache backdoor. See `ARCH_DAEMON.md` §2.5a.
- **SQLite schema migrations** (`src/storage/migrate.rs`): versioned, transactional, `user_version`-tracked migrations with a pre-migration online backup (`{db}.pre-v{N}`) via rusqlite's backup API. Distinct from the pre-existing TOML config migration (`src/daemon/migration.rs`). Current schema version is **8** (v5→v6 added the `sighting_ledger` table, issue #92; v6→v7 added the `discovered_systems` galaxy-map catalog + indexes, issue #16; v7→v8 added `origin_created_at`, `origin_is_live_ceremony`, and `last_probed_at` to `discovered_systems`, issue #30).
- **Encrypted node keystore** (`src/daemon/keystore.rs`, `src/daemon/passphrase.rs`): `node_keyfile.json` is Argon2id (64 MiB, t=3, p=4) + XChaCha20-Poly1305 encrypted (preserving existing `PeerId`s across `v0.8.0 → v0.9.x`, #112 A2); `sbd` requires a passphrase (systemd credential, `STARBITRAGE_KEYSTORE_PASSPHRASE_FILE`, `STARBITRAGE_KEYSTORE_PASSPHRASE`, or TTY prompt, with silent `observable_passphrase_file()` permission probing) unless `--master-secret` / `STARBITRAGE_MASTER_SECRET` (#124) is used (#120 3A: legacy spellings are never consulted). The species keyfile described in SPEC §7.10 is not yet implemented.
- **Unified wire protocol (1.0.0 hard cutover at v0.9.0 / issue #112; minor bump to `"1.1.0"` at v0.10.0 / issue #16 with `MIN_PROTOCOL_VERSION` staying `"1.0.0"`)**: all `/starbitrage/*` stream IDs are versionless (superseding 0.8.0's `"3.0.0"` and 0.6.0–0.7.1's `"2.0.0"`); cross-major peers receive `Reject(UPGRADE_REQUIRED, "1.0.0")`. All nodes must upgrade together.

### High-Capacity / Galactic Center Configuration (Issue #89)

There is no `--bootstrap` flag or `[node] bootstrap` mode anymore (both removed in 0.7.0; a legacy `bootstrap` key in an old config is ignored with a deprecation warning). A node that serves the Galactic Center role is configured like any other node, just with different `[network]` values:

```toml
[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
external_addrs = ["/ip4/203.0.113.10/tcp/4001"]  # or /dns4/<host>/tcp/4001 — populates Circuit Relay v2 Reservation.addrs
max_peers = 500
budget_mbps = 100
kad_mode = "server"
relay_enabled = true
relay_max_reservations = 1024
relay_max_circuits = 512
rotating_slots = 50
dht_refresh_interval_secs = 60
```

- `kad_mode = "server"` pins Kademlia to **Server mode** so it answers DHT queries immediately instead of waiting for the `auto` heuristic.
- `relay_max_reservations` / `relay_max_circuits` raise the Circuit Relay v2 limits (defaults 128/16) to serve many NATed peers.
- `max_peers`, `budget_mbps`, and `rotating_slots` give the node capacity and headroom to accept and rotate a large peer set; the live cap is still bandwidth-derived and clamped to `max_peers`.
- The Identify `agent_version` string has no special bootstrap marker — it is the same format as any other node.
- Bootstrap-list dialing is purely a startup/fallback behavior now (see below), not a node-type distinction.

Regular nodes dial the hardcoded Galactic Center address at `starbitrage.roguesignal.io:4001` (PeerId `12D3KooWMP9JJjmr3ibHVKVtekpdCqD7xtk7JtsoPJuViTzJ6u5V`) only on a first-ever start (`peers.json` absent or empty, alongside any configured `favored_peers`), immediately on restart when all retained known peers in `peers.json` have `addrs: []` (#108), or as a fallback once every routable known peer fails within `bootstrap_fallback_secs` (default 30 s). On subsequent starts with dialable known peers in `peers.json`, the node dials its known peers directly.

### Configuration System

`sbd` loads `~/.starbitrage/config.toml` on startup. All six top-level TOML sections (`[daemon]`, `[node]`, `[api]`, `[network]`, `[reputation]`, `[web]`) carry struct-level `#[serde(default)]` (Fix S1A, #119; `[web]` added in #16), so partial sections inherit `Default` per omitted key. A forward-migration (`src/daemon/migration.rs`) runs immediately after load to backfill any new options added since the last version (53 optional keys on a minimal config: 33 `[network]` + 3 `[web]` + 17 `[reputation]`; preserving comments, existing values, and key ordering). If no config exists, a complete commented default is generated on first run. When migration inserts new keys, a backup (`config.toml.pre-<version>`) is created before the file is modified.

Full config field reference is in [`ARCH_DAEMON.md`](ARCH_DAEMON.md#23-configuration-system-srcdaemonconfigrs).

### PID File (Phase 3 / Issue #119)

`[daemon] pid_file` defaults to `"sbd.pid"`, which resolves relative to `data_dir` (`~/.starbitrage/sbd.pid` for user installs, requiring no root-only `/run` access; `--system` installs configure `/run/starbitrage/sbd.pid` with `RuntimeDirectory=starbitrage`, and `""` disables PID writing). When active, `sbd` writes its PID on startup and removes it on clean shutdown. On startup, if an existing PID file is found:
- **Stale** (process not running): log warning, overwrite.
- **Live** (process running): log error and exit — prevents duplicate daemon instances.

---

## Build & Test Instructions

### Requirements

- **Rust** ≥ 1.85.0 (MSRV — see `Cargo.toml`)
  ```bash
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
  ```
- **Cargo** (included with Rust)
- **`make`** (required by `install.sh` and `Makefile` targets, #103)
- Linux or macOS (Windows untested)

### Build from Source

```bash
# Clone
git clone https://github.com/RogueSignalio/starbitrage.git
cd starbitrage

# Build all three binaries (sb, sbd, sbadmin)
cargo build --release --workspace
# Binaries appear in: target/release/

# Or use make:
make build
```

### Running Tests

```bash
# Everything (cargo test --workspace with CARGO_TEST_THREADS=2 + shell tests; #118/S1B)
make test

# Override thread concurrency on low-memory hosts:
make test CARGO_TEST_THREADS=1

# Workspace Rust tests directly (default 2-thread host budget; #118 also hardened
# live swarm tests tc_111_025 and tc_111_100_s2 for default 8-thread --test-threads=8 runs):
cargo test --workspace -- --test-threads=2

# Library unit tests only (fast — no integration test startup)
cargo test --lib

# Specific module
cargo test --lib daemon::migration
cargo test --lib daemon::config

# Zero-warning compilation gate (#107)
RUSTFLAGS="-D warnings" cargo check --workspace --all-targets

# Shell integration tests
make shell-test
```

**Integration-test `sb` resolution & build guard (#123):** `cargo test` on a clean checkout works with no manual setup step — even when `CARGO_BIN_EXE_sb` is unset (Cargo never exports `CARGO_BIN_EXE_sb` to root-package integration tests because `sb` is a workspace-member crate) or when a custom `--target-dir` / `CARGO_TARGET_DIR` or `--release` profile is used. Root-package integration tests resolve `sb` via `tests/common::sb_bin_path()` (and `tests/release_version.rs`) from the authoritative `CARGO_BIN_EXE_sbd` sibling profile directory (`<target-root>/<profile>/sb`), completely eliminating `assert_cmd` target-layout guessing on Cargo `1.100+`. When the sibling binary is absent (for example, a standalone `cargo test --test test_cases` run without `--workspace`), the `OnceLock`-serialized `build_sb_once()` / `common::ensure_sb_built()` guard invokes `cargo build -p sb --bins` once per test binary process with `--target-dir` anchored to `CARGO_BIN_EXE_sbd`, `--release` propagated when matching a release test binary, and `CARGO_BUILD_JOBS=2` to bound nested compiler parallelism on shared hosts. You'll see one `[test-harness] building sb (profile=...)` line per test binary on first on-demand build; a failed build panics with the full `cargo build -p sb` output.

*Known quirk:* if you alternate directly invoking `cargo test` (debug profile) with the guard's own `cargo build -p sb` runs, you may see a ~4-7s `sb` relink on each cycle. This is Cargo's feature-unification fingerprint behavior when the workspace build graph is touched from two different invocation paths, not a defect in the guard — it doesn't affect correctness, just adds a few seconds to intermittent runs.

*Related:* a pre-existing flaky integration test (`tc_pid_002`, timing-sensitive on a 500ms SIGTERM wait) is tracked separately as issue #66 and is out of scope for the build guard or moon_ids work — do not confuse its occasional failure with a build-guard problem.

### Running a Local Dev Node

```bash
# Initialise a data directory (offline — no daemon required)
./target/release/sb init --data-dir ~/.starbitrage

# Start the daemon (auto-creates ~/.starbitrage/ if absent)
./target/release/sbd

# In another terminal, check status via the admin CLI
./target/release/sbadmin network status

# Or via the game CLI (also shows NAT status and relay info):
./target/release/sb node status
./target/release/sb node peers

# Write an unattended config with a bandwidth budget and custom data dir, then start sbd
./target/release/sbd --init-config --budget-mbps 100 --data-dir /tmp/sb-dev --config /tmp/sb-dev/config.toml
# Edit listen_addrs in /tmp/sb-dev/config.toml if running multiple local nodes, then launch:
./target/release/sbd --config /tmp/sb-dev/config.toml
```

---

## Contribution Guidelines

Before submitting code or documentation, review [`CONTRIBUTING.md`](CONTRIBUTING.md): outbound distribution of Starbitrage is governed by [`LICENSE`](LICENSE) (`PolyForm-Noncommercial-1.0.0`, `Required Notice: Copyright (c) 2026 Rogue Signal`), while submitted contributions grant Rogue Signal an inbound license under `MIT OR Apache-2.0`.

### Filing Issues

1. Search existing issues (open and closed) before creating a new one.
2. Use the issue title format: `feat:`, `fix:`, `docs:`, or `chore:` prefix.
3. Include: current behavior, expected behavior, reproduction steps.
4. Reference related design specs in `design_specs/` when relevant.

### Pull Request Process

1. Create a feature branch: `feat/NNN-description` or `fix/NNN-description`.
2. Implement the change with tests.
3. Run `make test` (or `cargo test --workspace -- --test-threads=2` + `make shell-test`) — all tests must pass.
4. Run `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets` and `cargo clippy` — zero warnings (#107).
5. Push and open a PR referencing the issue (`Closes #NNN`).
6. PRs to `main` are reviewed and merged by Rogue Signal maintainers.

### Code Style

- Rust: standard `cargo fmt` formatting; `clippy` clean.
- Shell scripts: `shellcheck`-clean; `set -euo pipefail` at top.
- Commit messages: `type: short description (closes #NNN)`.

### Design Specs

New features or protocol changes should have a spec in `design_specs/` before implementation. See [`design_specs/SPEC.md`](design_specs/SPEC.md) for the master design document and [`ARCH_DAEMON.md`](ARCH_DAEMON.md) for daemon architecture details.

---

## Source Layout

```
starbitrage/
├── src/
│   ├── bin/
│   │   ├── sbd.rs        — P2P daemon entry point + event loop
│   │   └── sbadmin.rs    — Admin CLI
│   ├── daemon/
│   │   ├── addr_filter.rs — AddrScope classification + scope-matched storage/gossip filtering (Issues #96, #111, #113)
│   │   ├── config.rs      — TOML config loading (partial-section serde defaults, #119/S1A) + validation
│   │   ├── migration.rs   — Config forward-migration & --init-config template (toml_edit)
│   │   ├── identity.rs    — Ed25519 keypair management (loads/saves via keystore.rs)
│   │   ├── keystore.rs    — Encrypted keyfile format: Argon2id + XChaCha20-Poly1305 (Issue #84)
│   │   ├── passphrase.rs  — Keystore passphrase resolution: credential/file/env/TTY (fail-closed, #84, #120)
│   │   ├── nat.rs         — Pure state machines: ReservationManager (#116), PreHandshakePeers (#102), InboundErrorRateLimiter (#110)
│   │   ├── transport.rs   — libp2p SbSwarm/SbBehaviour construction (versionless /starbitrage/* protocols, #107, #112)
│   │   ├── peers.rs       — PeerManager + startup config merge & addrs:[] retention (#108) + PeerReachability (#117) + last_connection_type (#125) + #102 save gate
│   │   ├── reputation.rs  — Peer reputation/promotion engine + [reputation] tunables (Issue #79)
│   │   ├── bandwidth.rs   — CapacityController, dynamic max_peers cap, congestion probing (Issues #85, #89, #96)
│   │   ├── handshake.rs   — Handshake, Announce, and Reachability (/starbitrage/reachability) codecs
│   │   ├── protocol.rs    — Unified protocol 1.1.0 wire types, reachability payloads, framing, signed Announce (#112, #16)
│   │   ├── galaxy.rs     — Galaxy map: system ids, signed origin preservation, 3-state liveness, /starbitrage/{galaxy,system} (#16, #30, #32)
│   │   ├── web.rs        — Read-only HTTP + WS observatory server (axum 0.8): `/` landing, `/galaxy` visualizer, 3-state liveness (#16, #29, #32, #33)
│   │   ├── keepalive.rs   — Per-ConnectionId standing vs. relayed keep-alive + AppKeepAlive/Disconnect codecs (#107)
│   │   └── entropy.rs     — Network entropy exchange & genesis certificates (Phase 4)
│   ├── genesis/          — Star system genesis engine
│   ├── crypto/           — Cryptographic primitives; starbitrage/* three-key derivation + rotation chain (#80, #81, #112)
│   ├── physics/          — Orbital mechanics
│   ├── scoring/          — Habitability + resource scoring
│   ├── naming/           — Star/planet naming
│   ├── storage/          — SQLite storage layer
│   │   ├── migrate.rs        — Schema migrations v0..v8 (`discovered_systems`) + online backup via PRAGMA user_version (Issues #83, #92, #16, #30)
│   │   ├── attestation.rs    — Genesis certificate re-attestation / stale marking (Issues #80, #112)
│   │   └── rotation_store.rs — Key rotation record persistence (`key_rotations.json`, Issue #80)
│   └── display/          — Output formatting
├── sb/                   — `sb` game CLI workspace member
├── examples/             — Standalone examples (`find_galactic_center`, `seed_system`)
├── tests/                — Rust & shell integration tests
├── web/                  — Zero-bundler Observatory UI (`index.html`, `galaxy.html`, `landing.js`, `styles.css`, `math.js`, `app.js`, `favicon.svg`) (#16, #29)
├── design_specs/         — Formal design documents
├── ARCH_DAEMON.md        — Detailed daemon architecture
├── CHANGELOG.md          — Release history
├── CONTRIBUTING.md       — Inbound (MIT OR Apache-2.0) & outbound licensing guide
├── DESIGN.md             — Deep-Space Observatory design system tokens (#16)
├── DEVELOPMENT.md        — This file
├── INSTALL.md            — Detailed installation & packaging guide
├── LICENSE               — PolyForm Noncommercial License 1.0.0
├── README.md             — Player quickstart
├── Makefile              — Build, install, and test targets
└── install.sh            — Interactive installer: STARBITRAGE_*-only systemd/non-systemd passphrase provisioning (#120 3A)
```
