# CHANGELOG

## [0.10.0] — 2026-12-26

Star System Visualizer release (issue #16): a built-in, strictly read-only
HTTP + WebSocket observatory for the living galaxy — deterministic Keplerian
orbital physics shared bit-for-bit between the daemon and the browser.

### Star System Visualizer (`[web]`, `sbd --web`, `--web-listen`)

- Read-only `axum 0.8` server: `GET /` + embedded zero-bundler `web/`
  (index.html, styles.css, math.js, app.js, favicon.svg), `/api/v1/meta`,
  `/api/v1/galaxy`, `/api/v1/systems/{system_id}` (strict 32-hex id
  validation), `/api/v1/systems/{system_id}/clock`, and `/ws/v1/events`
  (welcome frame, coalesced `watch_system`, 16 KiB frame cap).
- `[web]` config (`enabled = false`, `listen_addr = "127.0.0.1:8080"`,
  `cors_origins = []`) with strict typing + `Config::validate()`; CLI
  `--web` / `--web-listen <ADDR:PORT>` overrides; migration backfill
  (50 -> 53 keys).
- 4-tier recursive zoom (Galaxy / Star System / Planetary System / Terminal
  Leaf) with the Deep-Space Observatory design system (`DESIGN.md`),
  4-arm logarithmic-spiral starfield, `(0,0,0)` supermassive black hole
  landmark, spectral-class star colors, animated genesis ceremony beams,
  dimmed offline space-time anomaly overlay (deterministic motion never
  freezes), and a strictly in-universe collapsible event log.
- Cross-runtime `f64` parity: `web/math.js` mirrors
  `src/physics/orbits.rs` exactly (6-iteration Kepler solver, Euclidean
  modulo for negative pre-epoch timestamps, binary star barycenters,
  Roche-zone ring bands, physical Keplerian lunar periods) — asserted
  under `node` at < 1e-9.

### Wire protocol `1.1.0` + galaxy catalog

- `/starbitrage/galaxy`: paginated catalog sync (12 systems/page, < 64 KiB
  frames), verified live ceremony broadcast on `genesis.keep`, 1-hop
  monotonic-timestamp deduplicated gossip.
- `/starbitrage/system`: peer-routed signed clock & liveness probe
  (`starbitrage/system_clock` Ed25519 domain): local fast-path, direct
  `>= 1.1.0` requests, bounded 1-hop mutual-peer forwarding, RTT-
  compensated NTP-style clock offsets (> 10 s RTT discards the sample),
  zero relay penalties for offline targets.
- `MIN_PROTOCOL_VERSION` stays `1.0.0`: `v0.10.0` and `v0.9.2` peers accept
  each other; capability-gated outbound streams (`supports_galaxy_v1_1`).

### SQLite schema `v7`

- Additive migration: `discovered_systems` galaxy-map catalog (+ 3 indexes,
  `CHECK (status IN ('homestar','fallow','galactic_seed'))`), deterministic
  global `system_id = hex(SHA-256(star_genome || genesis_pubkey))[0..32]`,
  monotonic `announce_timestamp` replay guard, cryptographic announcement
  verification (trusted-bootstrap-only `galactic_seed` preimages).

### Genesis & storage fixes

- `finalize_genesis_certificate` sorts verification signatures ascending by
  `provider_index` and derives the signed `provider_pubkeys` strictly from
  the sorted verified signers (partial Phase-3 timeout round-trip fix).
- `storage::load_system` preserves `RingSegment` vs `Moon` sub-orbital
  classifications and re-derives `GalacticPosition` (arm index + radius)
  from the genome pair on reload.

### Licensing

- Unchanged: PolyForm-Noncommercial-1.0.0 outbound; `MIT OR Apache-2.0`
  inbound (see CONTRIBUTING.md).

## [0.9.2] — 2026-12-23

Initial Public Release. Starbitrage is a decentralized peer-to-peer space
trading game: every node is a star system, the network between players is
interstellar space, and trade routes emerge from real network topology.

### Core

- `sbd` daemon, `sb` CLI, `sbadmin` admin CLI (Rust workspace, MSRV 1.85).
- libp2p networking: Identify, Kademlia (`/starbitrage/kad`),
  request-response Announce/Handshake/Reachability, Circuit Relay v2 +
  DCUtR outbound-only NAT operation, rate-limited inbound messages with
  score-driven limits.
- Unified wire protocol `1.0.0` over versionless `/starbitrage/*` stream
  protocols; bidirectional 3-minor-version compatibility window.
- Encrypted node keystore (Argon2id + XChaCha20-Poly1305), deterministic
  HKDF-SHA256 derivation from `--master-secret`, systemd credential /
  file / env passphrase provisioning (fail-closed OS CSPRNG generation).
- SQLite storage (`starbitrage.db`), verifiable randomness genesis,
  reputation, capacity-probing connection caps.
- `install.sh`: systemd user service + `sbd.service.d/passphrase.conf`
  provisioning (`STARBITRAGE_*` only), non-systemd instructions,
  `--uninstall`, `--dry-run`.
- Bootstrap: Galactic Center at `starbitrage.roguesignal.io:4001`
  (PeerId `12D3KooWMP9JJjmr3ibHVKVtekpdCqD7xtk7JtsoPJuViTzJ6u5V`),
  injected on first start / address-less restart / bootstrap fallback.

### Licensing

- Outbound: PolyForm-Noncommercial-1.0.0 (Copyright (c) 2026 Rogue Signal).
- Inbound contributions: `MIT OR Apache-2.0` grant (see CONTRIBUTING.md).