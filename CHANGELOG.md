# CHANGELOG

## [0.10.1] — 2027-01-02

Landing page, mobile observatory & trust-sync patch release (issues #29,
#30, #31, #32, #33). Wire protocol stays `1.1.0` (`MIN_PROTOCOL_VERSION`
stays `1.0.0`) — `v0.10.1` peers interoperate with `v0.10.x` and `v0.9.x`
seamlessly.

### Observatory landing page & Galactic Map routes (#29)

- `GET /` — Deep-Space Observatory landing page shell (embedded `web/index.html`
  + `web/landing.js`): live galaxy status pill (`/api/v1/meta`), three
  observatory pillar cards, copyable release-tarball quick-start strip, and
  `>= 44px` primary CTAs; `GET /galaxy` — the 4-tier Star System Visualizer
  on its own route (embedded `web/galaxy.html`), with `/index.html` and
  `/galaxy.html` aliases, `/assets/{file}` for every shared asset, and
  `Cache-Control: no-cache` on all HTML routes (read-only: mutations get
  `405`).
- Shareable deep links: `#system=<32-hex>[&planet=<idx>][&sub=<idx>]
  [&leaf=star|planet]` URL hashes with pure parse/format helpers in
  `web/math.js`, cold-boot restoration, `hashchange` handling, graceful
  fallback to the deepest valid ancestor tier, and `?backend=<origin>`
  portability preserved across `/` <-> `/galaxy` navigation.
- Unified Tiers 0–2 camera: pan, cursor-anchored wheel zoom, two-finger
  pinch-zoom around the live midpoint, `+`/`−`/`⟲`/`3D-2D` on-screen
  controls, and input-safe keyboard shortcuts; Tiers 1–2 no longer hardcode
  the viewport center (at default zoom the projection is bit-identical to
  `v0.10.0`).
- Input modality parity: desktop hover tooltips vs. touch short-tap
  drill-down, `420 ms` stationary long-press tooltips (pan or second finger
  cancels), `>= 22 px` touch hit halos, `2 -> 1` finger-lift zero-jump
  re-anchoring, and `contextmenu` suppression on the canvas.
- Mobile-first anti-collision HUD: single-owner `#hud-header` (home,
  breadcrumb, search/filter drawer toggle) and `#hud-bottom` (event-log pill,
  back + camera cluster, every control `>= 40x40 px`) across `375x812`,
  `768x1024`, and `1440x900`; the Tier-3 survey card docks as a `45dvh`
  bottom sheet on `<= 720 px` viewports with the close-up centered in the
  unobstructed upper stage.

### SQLite schema `v8` — signed `SyncCatalog` payload preservation (#30)

- Additive `v7 -> v8` migration of `discovered_systems`: new columns
  `origin_created_at`, `origin_is_live_ceremony` (signed-payload fields
  preserved verbatim so `SyncCatalog` round-trips re-verify against
  `host_signature`), and `last_probed_at` (3-state liveness timestamp),
  with an automatic pre-migration online backup.
- Startup self-heal: local committed systems are re-announced with strictly
  monotonic timestamps sourced from the authoritative certificate commit
  time, overwriting stale or unverifiable pre-`v8` rows on first boot; bulk
  `SyncCatalog` catch-up and startup local sync no longer fire genesis
  ceremony beams (live gossip and `genesis.keep` still do).

### `sb` CLI hint hygiene (#31)

- All six stale pre-0.9 CLI subcommand hints in `sb` (plus stale comments
  and temp-dir prefixes across `sb/` and the QA scripts) now reference the
  `sb` binary; a repo-wide word-boundary regression guard
  (`tc_031_zero_legacy_tw_cli_subcommand_hints`, zero new crate
  dependencies) keeps them from returning.

### On-demand 3-state liveness (#32, #33)

- Newly committed local systems report `online: true` immediately (stamped
  on commit and startup; `WebState` defense-in-depth resolves local rows
  online regardless of probe state).
- 3-state epistemic REST contract: `online` is `true` (known online),
  `false` (probed offline), or `null` (never probed) — serialized as an
  explicit JSON `null`, never conflated. `/api/v1/systems/{id}` gains a
  `liveness` object (`online`, `probed`, `last_seen_online_at`,
  `last_probed_at`) and `genesis_lineage.created_at` now reads the signed
  `origin_created_at`.
- Zero background remote sweeps: remote probes fire only on demand
  (`GET /api/v1/systems/{id}/clock`, 5 s single-flight coalescing, always
  `200 OK`) and via the refcounted per-watch probe while a WebSocket client
  is watching a system; the galaxy UI strictly separates `LOCKED` /
  `UNPROBED` / `OFFLINE (ANOMALY)` — unprobed stars render in their normal
  spectral palette, only probed-offline stars take the dimmed anomaly halo,
  and deterministic Keplerian motion never freezes.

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