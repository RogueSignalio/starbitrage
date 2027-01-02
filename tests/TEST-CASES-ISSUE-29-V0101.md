# Test Case Specification — Starbitrage v0.10.1 (SE Run #1715)

**Release Target:** Starbitrage `v0.10.1` (`PROTOCOL_VERSION = "1.1.0"`, `MIN_PROTOCOL_VERSION = "1.0.0"`)
**Scope:** `RogueSignalio/starbitrage` issues `#29`, `#30`, `#31`, `#32`, `#33`
**Baseline Commit:** `0bf792f17e6ad36617f3912199e98dd65dd1455c5e7ee27fdbf8d459b4256d1c` (`v0.10.0`)
**Branch:** `feature/issue-29-v0101-landing-mobile-sync`
**Design & Validation Reference:** `se-runs/1715/step2-technical-validation.md`
**Standards Applied:** IEEE 829 (Test Plan & Case Anatomy), ISO/IEC 25010 (Functional Suitability, Reliability, Compatibility/Migration, Security, Maintainability), `TEST_DESIGN_PATTERNS` (BVA, Equivalence/Adversarial Partitioning, State Transitions, Decision Tables), `COVERAGE_AND_REGRESSION` (Cold Gauntlet Mutation Kill-Checks & Sandboxing), and `UX_UI_DESIGN_PRINCIPLES` (Input Modality Parity, Mobile-First HUD Spatial Budgeting, Epistemic State Separation, Multi-Viewport Playwright + `view_image` Gate).

---

## Test Plan Overview

- **Scope:**
  - `#29`: Deep-Space Observatory landing page (`/`, `/index.html`, `web/landing.js`), dedicated 4-tier visualizer route (`/galaxy`, `/galaxy.html`), `?backend=` portability, shareable deep-link URL hashes (`parseDeepLinkHash`/`formatDeepLinkHash`), unified Tiers 0–2 camera pan/focal-point zoom & multi-pointer touch/mouse/keyboard gesture parity, mobile-first anti-collision HUD across `375x812`, `768x1024`, and `1440x900`, and `v0.10.1` release version/docs re-baseline.
  - `#30`: Additive SQLite `v7 -> v8` migration preserving signed `created_at` (`origin_created_at`) and `is_live_ceremony` (`origin_is_live_ceremony`), startup local self-heal for stale `v7` rows, and ceremony-beam suppression on `SyncCatalog` / startup local sync.
  - `#31`: Replacement of all 6 stale pre-0.9 CLI `tw` subcommand hints in `sb/src/main.rs` (plus stale comments/test prefixes across `sb/` and `tests/scripts/`) and a zero-dependency repo-wide word-boundary regression guard.
  - `#32` & `#33`: 3-state on-demand liveness (`online: true | false | null`, `last_probed_at`, zero background remote sweeps), immediate local `online: true` stamping on commit/startup, and strict epistemic separation between `UNPROBED` and `OFFLINE (ANOMALY)` in the observatory UI.
- **Runners & Entry/Exit Criteria:**
  - **Rust / SQLite / HTTP / CLI:** `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `make test`.
  - **Frontend Unit & DOM Seam:** Node.js ESM harness (`tests/web_visualizer.rs`).
  - **Multi-Viewport Browser Geometry & Visual Gate:** Headless Chromium via Playwright across `375x812`, `768x1024`, and `1440x900` plus direct screenshot inspection via `view_image`.
  - **Live Multi-Node Staging E2E:** Standalone `/tmp/verify-v0101-se1715.sh` executed on `nova-staging` via `scp` + `ssh -n nova-staging@localhost /tmp/verify-v0101-se1715.sh`.
  - **Exit Gate:** 100% pass across unit, integration, Playwright geometry, visual inspection, mutation kill-checks, and `nova-staging` E2E with zero open S1/S2 defects.

---

## Section 0 — Existing Test Re-Baseline & Structural Preservation Matrix (`TC-029-001`..`TC-029-002`)

### TC-029-001 — Existing Test & Release Artifact Re-Baseline Matrix (`v0.10.0 -> v0.10.1`)
- **Layer:** Build / Unit / Integration / Release Guard
- **Preconditions:** Clean checkout of `feature/issue-29-v0101-landing-mobile-sync` after all 4 implementation chunks land.
- **Inputs & Assertions:** Verify every re-baselined assertion in the matrix below passes with zero stale `0.10.0` or `v7` expectation failures:

| Target File & Guard / Test | `v0.10.0` Baseline | Required `v0.10.1` Re-Baseline & Verification |
|---|---|---|
| `Cargo.toml:20`, `sb/Cargo.toml:3`, `Cargo.lock` | `version = "0.10.0"` | Updated to `"0.10.1"`; workspace compiles and lockfile matches crate versions. |
| `src/daemon/transport.rs:1154` (`tc_112_021`) | `build_agent_version() == "starbitrage/0.10.0"` | Re-baselined literal pin to `"starbitrage/0.10.1"`. |
| `tests/release_version.rs` (`tc_111_090/091`, `tc_112_003/006/008`) | Literal `"0.10.0"` manifest, lockfile, and `--version` pins | Re-baselined to `"0.10.1"`; `sbd --version` and `sb --version` both print `0.10.1`. |
| `tests/release_version.rs:829-896` (`tc_120_033`) | Exact 2-epoch `CHANGELOG.md` (`[0.10.0]`, `[0.9.2]`) | Re-baselined to exact **3-epoch** headers (`[0.10.1]`, `[0.10.0]`, `[0.9.2]`), keeping `[0.10.0]` and `[0.9.2]` body assertions intact. |
| `tests/release_version.rs:1185-1261` (`tc_016_035`) | 5 packaged `web/*` files + `v0.10.0.tar.gz` / `starbitrage-0.10.0` in `README.md` & `INSTALL.md` | Packaged asset list includes `web/galaxy.html` and `web/landing.js` (7 `web/*` files total); docs & assertions updated to `v0.10.1.tar.gz` / `starbitrage-0.10.1`. |
| `tests/scripts/tc-88-032.sh:20,72` | Mock `sb --version` outputs/asserts `0.10.0` | Re-baselined mock and assertion to `0.10.1`. |
| `src/storage/migrate.rs` (`CURRENT_SCHEMA_VERSION`, `tc_83_002`, `tc_16_009`) | `CURRENT_SCHEMA_VERSION = 7`; `schema_migrations` count `7`; `tc_16_009` calls `migrate_db` | `CURRENT_SCHEMA_VERSION = 8`; `tc_83_002` expects `8` rows in `schema_migrations`; `tc_16_009` step 2 scoped to `&MIGRATIONS[..7]` (preserving `v6 -> v7` test) alongside new `tc_30_additive_v7_to_v8`. |
| `tests/web_visualizer.rs:429-504` (`tc_016_034`) | Scans `DESIGN.md` + 5 `web/*` files for 12 banned plumbing tokens | Extended file list includes `web/galaxy.html` and `web/landing.js` across all 12 banned tokens (`relay-only`, `hole-punched`, `derived_cap`, `peer_id`, `peerid`, `12d3koow`, `/p2p-circuit`, `/ip4/`, `/ip6/`, `libp2p`, `kademlia`, `multiaddr`). |
| `src/daemon/web.rs:1397-1645` (`tc_016_025/026/027`) | `/` + 4 assets; `row["online"].is_boolean()` | Extended to cover `/index.html`, `/galaxy`, `/galaxy.html`, `/landing.js`, `Cache-Control: no-cache` on HTML routes, `405` on non-GET; unprobed remote row asserts `row["online"].is_null()` and probed transitions assert `true`/`false`. |
| `tests/web_visualizer.rs:510-721` (`tc_16_028_fix_api_ui_seam_end_to_end`) | Node DOM stub provides `window.location = { origin, search: "" }` (no `hash`/`history`/`getBoundingClientRect`) | `web/app.js` optional-chains `window.location?.hash`, `window.history?.replaceState`, and `canvas.getBoundingClientRect?.()`; `tc_16_028` passes unmodified with zero `TypeError`. |

- **Expected Outcome:** `cargo test --workspace` and `make test` exit `0` with every re-baselined test explicitly executed and green.

### TC-029-002 — Preserved Structural, Wire-Protocol, & Hygiene Invariants Matrix
- **Layer:** Static Audit / Integration / Release Guard
- **Preconditions:** Full worktree after implementation.
- **Inputs & Assertions:** Verify every preserved invariant remains unchanged:
  1. **Wire Compatibility:** `PROTOCOL_VERSION == "1.1.0"` and `MIN_PROTOCOL_VERSION == "1.0.0"` unchanged across `src/` and protocol handshake tests (`v0.10.0` <-> `v0.10.1` peer interoperability preserved).
  2. **`tc_112_009` (`include_str!("sbd.rs")`):** Exact count remains **9** across the workspace (zero new `include_str!("sbd.rs")` additions).
  3. **`tc_107_003` (`#[allow(unreachable_code)]`):** Exact count remains **3** in `src/daemon/keepalive.rs` and **1** in `src/daemon/transport.rs`.
  4. **`tc_112_011` (Zero-Exclusion Legacy Branding Scan):** Passes with zero matches across the entire repo (any negative test fixture referencing pre-0.9 tokens uses runtime `concat!()` construction).
  5. **`tc_120_032_gitignore_hygiene`:** `.gitignore` has zero diff relative to `0bf792f`; `tests/TEST-CASES-*` remains ignored by `.gitignore` (only force-staged when explicitly required by workflow).
  6. **Config Surface (`src/daemon/migration.rs`):** Exact **53** optional TOML config keys preserved with zero schema additions or breaking renames.
- **Expected Outcome:** All 6 preserved-invariant test suites pass without modifying their expected counts or exclusion lists.

---

## Section 1 — `#30` SQLite `v7 -> v8` Migration, `SyncCatalog` Signed-Payload Preservation, Startup `v7` Self-Heal, & Beam Suppression (`TC-030-001`..`TC-030-007`)

### TC-030-001 — Fresh `v8` vs. Migrated `v7 -> v8` Bit-for-Bit `sqlite_master.sql` Parity & `.pre-v7` Backup
- **Layer:** Storage Unit / Migration Test (`src/storage/migrate.rs`)
- **Preconditions:** Sandboxed `TempDir` containing two SQLite paths: `fresh.db` and `upgraded.db`.
- **Inputs:**
  1. Initialize `fresh.db` via `init_db` (creates fresh `v8` schema using `create_fresh_schema` + `apply_discovered_systems_v8_columns`).
  2. Create `upgraded.db` at schema `v7` using `migrate_with_migrations(..., &MIGRATIONS[..7])`, seed 2 rows into `discovered_systems`, then run `migrate_db(&upgraded_path)` to upgrade `v7 -> v8`.
- **Expected Outcome:**
  1. `{upgraded.db}.pre-v7` backup file exists on disk, is a valid readable SQLite database, and reports `MAX(version) == 7` in `schema_migrations`.
  2. `upgraded.db` reports `MAX(version) == 8` and `COUNT(*) == 8` in `schema_migrations`.
  3. Querying `SELECT type, name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name` produces **bit-for-bit identical** SQL definitions on `fresh.db` and `upgraded.db`.
  4. Running `migrate_db` a second time on `upgraded.db` is a no-op (idempotent, version stays `8`, no duplicate backup or error).
- **Cleanup:** `TempDir` auto-drop.

### TC-030-002 — `v7 -> v8` Data Backfill & Column Constraint Boundary Value Analysis (BVA)
- **Layer:** Storage Unit Test (`src/storage/migrate.rs`)
- **Preconditions:** A `v7` SQLite database containing 3 seeded `discovered_systems` rows:
  - Row A: `announce_timestamp = 1700000100`, `first_discovered_at = 1700000500`, `last_seen_online_at = 1700000600000` (previously online).
  - Row B: `announce_timestamp = 1700000200`, `first_discovered_at = 1700000550`, `last_seen_online_at = NULL` (never seen online).
  - Row C: `announce_timestamp = 0`, `first_discovered_at = 1700000600`, `last_seen_online_at = NULL` (boundary zero timestamp).
- **Inputs:**
  1. Run `migrate_v7_to_v8`.
  2. Inspect backfilled columns on Rows A, B, and C.
  3. BVA on `CHECK (origin_is_live_ceremony IN (0, 1))`: attempt INSERT/UPDATE with values `-1`, `0`, `1`, `2`.
- **Expected Outcome:**
  1. Row A: `origin_created_at == 1700000100` (from `announce_timestamp`, NOT `first_discovered_at`), `origin_is_live_ceremony == 0`, `last_probed_at == Some(1700000600000)`.
  2. Row B: `origin_created_at == 1700000200`, `origin_is_live_ceremony == 0`, `last_probed_at == None` (so unprobed `v7` remote rows cleanly become `online: null`, not `false`).
  3. Row C: `origin_created_at == 0`, `last_probed_at == None`.
  4. Constraint BVA: `0` and `1` succeed; `-1` and `2` fail with SQLite `CHECK constraint failed`.
- **Cleanup:** Rolled-back / `TempDir` drop.

### TC-030-003 — `SyncCatalog` Signed-Payload Round-Trip With Distinct Timestamps (`t_store = t_sign + 150`)
- **Layer:** Daemon Unit / Integration Test (`src/daemon/galaxy.rs`)
- **Preconditions:** Fresh `v8` SQLite DB and an Ed25519 `NodeIdentity`.
- **Inputs:**
  1. Construct two valid signed `GalaxyAnnouncement` objects at `t_sign = 1_750_000_000`:
     - `ann_false`: `created_at = t_sign`, `announce_timestamp = t_sign`, `is_live_ceremony = false`.
     - `ann_true`: `created_at = t_sign - 42`, `announce_timestamp = t_sign`, `is_live_ceremony = true`.
  2. Ingest both into `discovered_systems` via `DiscoveredSystemRecord::from_verified_announcement(&ann, "weak", t_store)` + `upsert_discovered_system` using a **strictly distinct** store timestamp `t_store = t_sign + 150` (explicitly never `t_store == t_sign`, preventing tautological pass!).
  3. Call `catalog_announcements(&conn)` and pass every returned announcement into `verify_galaxy_announcement(&reconstructed)`.
  4. Re-upsert `ann_true` with a newer `announce_timestamp = t_sign + 200` and `is_live_ceremony = false` after setting `last_probed_at = Some(1750000160000)` and `last_seen_online_at = Some(1750000160000)`.
- **Expected Outcome:**
  1. Both `ann_false` and `ann_true` round-trip through `catalog_announcements()` with exact `created_at` and `is_live_ceremony` preserved (`created_at != first_discovered_at`) and `verify_galaxy_announcement()` returning `Ok(())` (100% pass).
  2. On step 4 conflict update, `origin_created_at` and `origin_is_live_ceremony` update to match the newer verified announcement, `verify_galaxy_announcement()` still returns `Ok(())`, AND existing `first_discovered_at`, `last_seen_online_at`, and `last_probed_at` are preserved intact.
- **Cleanup:** `TempDir` drop.

### TC-030-004 — Adversarial Tamper Rejection on Reconstructed `SyncCatalog` Announcements
- **Layer:** Security / Negative Unit Test (`src/daemon/galaxy.rs`)
- **Preconditions:** Valid signed announcement stored via `TC-030-003` with `t_store = t_sign + 150`.
- **Inputs (Parameterized Adversarial Partitions):**
  1. Mutate `origin_created_at` in SQLite by `+1` second; call `catalog_announcements()` -> `verify_galaxy_announcement()`.
  2. Flip `origin_is_live_ceremony` (`0 -> 1` or `1 -> 0`) in SQLite without re-signing; call `catalog_announcements()` -> `verify_galaxy_announcement()`.
  3. Flip 1 bit in `host_signature`.
  4. Attempt to upsert a forged announcement whose `created_at` was overwritten with `first_discovered_at` (`t_sign + 150`) while keeping original `host_signature`.
- **Expected Outcome:** All 4 tampered payloads are rejected by `verify_galaxy_announcement()` with an explicit signature-verification `Err(_)`; zero tampered announcements are accepted by `ingest_galaxy_announcement`.
- **Cleanup:** `TempDir` drop.

### TC-030-005 — Startup Local Self-Heal for Pre-Existing Stale `v7` Rows
- **Layer:** Integration Test (`src/daemon/galaxy.rs` + `src/bin/sbd.rs` startup helper)
- **Preconditions:** Database migrated `v7 -> v8` containing:
  - A local `homestar` system in `systems` + matching `genesis_certificates` row with `created_at = 1_700_000_050`.
  - A local `galactic_seed` system with NO `genesis_certificates` row and an existing `discovered_systems` row with `origin_created_at = 1_700_000_010`.
  - Pre-existing stale/unverifiable `v7` rows in `discovered_systems` for both systems, including one with a **same-second** `announce_timestamp = now_unix` and one with a **future-skewed** `announce_timestamp = now_unix + 60` and corrupt/mismatched `host_signature`.
- **Inputs:** Invoke `local_committed_announcements(&conn, &identity, now_unix)` followed by startup local ingest.
- **Expected Outcome:**
  1. For the `homestar` system, reconstructed `announcement.created_at == 1_700_000_050` (sourced from `genesis_certificates.created_at`, not `now_unix` or `first_discovered_at`).
  2. For the `galactic_seed` system, `announcement.created_at == 1_700_000_010` (preserved from existing `origin_created_at`).
  3. For both systems, `announce_timestamp == now_unix.max(prev_ts + 1)` (strictly greater than both the same-second and future-skewed stale `v7` rows) and `is_live_ceremony == false`.
  4. `upsert_discovered_system` unconditionally overwrites the stale rows; subsequent `catalog_announcements(&conn)` returns valid rows that pass `verify_galaxy_announcement()` 100%.
- **Cleanup:** `TempDir` drop.

### TC-030-006 — `rpc_genesis_keep` Same-Second Monotonic `announce_timestamp` & `is_live_ceremony = true`
- **Layer:** RPC Integration Test (`src/bin/sbd.rs`)
- **Preconditions:** Running in-process RPC state with a candidate system in `systems` + `genesis_certificates`, and an existing `discovered_systems` row at the exact same second `prev_ts == now_unix` (simulating fast keep/re-commit).
- **Inputs:** Call `rpc_genesis_keep` for the candidate with star name `"Aurelia"`.
- **Expected Outcome:**
  1. Emitted outbox `GalaxyAnnouncement` has `announce_timestamp >= prev_ts + 1`, `is_live_ceremony == true`, `created_at == genesis_certificates.created_at`, and passes `verify_galaxy_announcement()`.
  2. Upserting it into `discovered_systems` succeeds without being dropped as stale (`announce_timestamp > prev_ts`).
  3. Subsequent `catalog_announcements()` preserves `is_live_ceremony == true` and verifies cleanly.
- **Cleanup:** `TempDir` drop.

### TC-030-007 — Birth-Beam (`GenesisCeremony` UI Event) Suppression Decision Table
- **Layer:** Event-Bus / Ingestion Integration Test (`src/bin/sbd.rs`)
- **Preconditions:** Broadcast receiver subscribed to `galaxy_events` channel; valid verified `GalaxyAnnouncement` fixtures for both `is_live_ceremony = true` and `is_live_ceremony = false`.
- **Inputs (Decision Table):**

| Row | Ingest Path / Source | `emit_ceremony_events` | `is_live_ceremony` | `inserted_or_updated` | Expected `GenesisCeremony` Events Emitted |
|---|---|---|---|---|---|
| 1 | `GalaxyResponse::CatalogPage` (`SyncCatalog`) | `false` | `true` | `true` | **0** (suppressed on bulk catch-up!) |
| 2 | Startup local sync (`local_committed_announcements`) | `false` | `true` | `true` | **0** (suppressed on boot!) |
| 3 | Inbound `GalaxyRequest::AnnounceSystem` (live gossip) | `true` | `true` | `true` | **1** (live birth beam fired) |
| 4 | Local `galaxy_outbox` drain (`rpc_genesis_keep`) | `true` | `true` | `true` | **1** (live birth beam fired) |
| 5 | Live gossip / outbox with `is_live_ceremony = false` | `true` | `false` | `true` | **0** |
| 6 | Duplicate / stale `AnnounceSystem` replay (`ts <= prev`) | `true` | `true` | `false` | **0** (no duplicate beam on replay) |

- **Expected Outcome:** Every row matches its exact emitted event count; Row 1 still upserts the system into `discovered_systems` with `origin_is_live_ceremony = 1` so downstream `SyncCatalog` peers also verify its signature without firing beams.
- **Cleanup:** Channel & `TempDir` drop.

---

## Section 2 — `#32` & `#33` 3-State On-Demand Liveness (`online: true | false | null`, Zero Background Remote Sweeps) (`TC-032-001`..`TC-032-006`)

### TC-032-001 — `#32` Immediate Local `online: true` Stamping on `rpc_genesis_keep` & Startup Sync
- **Layer:** Daemon + HTTP API Integration Test (`src/bin/sbd.rs`, `src/daemon/web.rs`)
- **Preconditions:** Fresh node with `WebState` bound to ephemeral port `127.0.0.1:0`; zero `/clock` probes executed.
- **Inputs:**
  1. Path A: Commit a local candidate via `rpc_genesis_keep` + drain `galaxy_outbox`. Immediately query `GET /api/v1/galaxy` and `GET /api/v1/systems/{id}`.
  2. Path B: Restart / re-run startup local sync against a DB containing a local committed system whose `last_seen_online_at` and `last_probed_at` are `NULL`. Immediately query `GET /api/v1/galaxy` and `GET /api/v1/systems/{id}`.
- **Expected Outcome:**
  1. In both paths, `discovered_systems.last_seen_online_at` and `last_probed_at` are `Some(ts_ms)` immediately.
  2. `GET /api/v1/galaxy` returns `"online": true` (JSON boolean `true`, never `false` or `null`) and numeric `last_seen_online_at`.
  3. `GET /api/v1/systems/{id}` returns `liveness.online == true`, `liveness.probed == true`, `liveness.last_seen_online_at != null`, and `genesis_lineage.created_at == origin_created_at`.
- **Cleanup:** Stop test server, drop `TempDir`.

### TC-032-002 — `#32` `WebState.local_peer_id` Defense-in-Depth & Zero-Plumbing JSON Audit
- **Layer:** HTTP API Unit / Security Test (`src/daemon/web.rs`)
- **Preconditions:** `WebState` initialized with `local_peer_id = peer_a.to_string()`; SQLite row for a system hosted by `peer_a` manually forced to `last_seen_online_at = NULL, last_probed_at = NULL` (simulating pre-stamp race).
- **Inputs:** Request `GET /api/v1/meta`, `GET /api/v1/galaxy`, and `GET /api/v1/systems/{id}`. Pass all 3 JSON responses through `src/daemon/web.rs::tests::scan_banned`.
- **Expected Outcome:**
  1. Both `/api/v1/galaxy` and `/api/v1/systems/{id}` resolve `"online": true` and `"probed": true` for the local system via the `host_peer_id == state.local_peer_id` defense-in-depth rule.
  2. `local_peer_id` and `host_peer_id` NEVER appear anywhere in any serialized JSON key or value; `scan_banned` returns zero violations.
- **Cleanup:** `TempDir` drop.

### TC-032-003 — `#33` Newly Ingested Remote Systems Report `online: null` (`probed: false`)
- **Layer:** Daemon + HTTP API Integration Test (`src/daemon/galaxy.rs`, `src/daemon/web.rs`)
- **Preconditions:** `WebState` with `local_peer_id = peer_local`; two verified announcements signed by distinct remote peers `peer_r1` (via live `AnnounceSystem`) and `peer_r2` (via `SyncCatalog` `CatalogPage`).
- **Inputs:** Ingest both remote announcements without calling `/clock`. Request `GET /api/v1/galaxy` and `GET /api/v1/systems/{id}` for each.
- **Expected Outcome:**
  1. SQLite rows have `last_seen_online_at IS NULL` and `last_probed_at IS NULL`.
  2. `GET /api/v1/galaxy` serializes `"online": null` explicitly (key MUST be present with JSON `null`, NOT omitted via `skip_serializing_if` and NOT `false`).
  3. `GET /api/v1/systems/{id}` returns `liveness: { "online": null, "probed": false, "last_seen_online_at": null, "last_probed_at": null }`.
- **Cleanup:** `TempDir` drop.

### TC-032-004 — `#33` Zero Background Remote Liveness Sweeps While Idle
- **Layer:** Daemon Integration Test (`src/daemon/web.rs`, `src/bin/sbd.rs`)
- **Preconditions:** `WebState` with 5 unprobed remote systems in `discovered_systems` and an instrumented `probe_rx: mpsc::UnboundedReceiver<ClockProbeCmd>` (or probe counter). Zero clients have called `/clock` and zero WebSocket clients hold an active `watch_system`.
- **Inputs:**
  1. Poll `GET /api/v1/galaxy` at `t = 0s`, `t = 1s`, and `t = 3s`.
  2. Open a WebSocket to `/api/v1/ws` on Tier 0 (`watch_system: null`) and hold open for `3s`.
  3. Inspect `probe_rx.try_recv()` and `discovered_systems.last_probed_at`.
- **Expected Outcome:**
  1. **Zero** `ClockProbeCmd` messages are dispatched across the entire idle window (zero background sweeps over `discovered_systems`).
  2. All 5 remote systems remain `"online": null` and `last_probed_at IS NULL`.
  3. Static code audit confirms no periodic timer task iterates `discovered_systems` to issue `/starbitrage/system` probes; only `probe_coalesced` and the single-system refcounted `spawn_watched_probe_task` invoke remote probes.
- **Cleanup:** Close WS, drop `TempDir`.

### TC-032-005 — On-Demand `/api/v1/systems/:id/clock` 3-State Transitions & 5 s Coalescing
- **Layer:** HTTP API + Storage State Transition Test (`src/daemon/web.rs`, `src/daemon/galaxy.rs`)
- **Preconditions:** Unprobed remote system `sys_r` (`last_probed_at = NULL, last_seen_online_at = NULL`) behind a controllable mock `probe_rx` responder.
- **Inputs (State Machine Sequence):**
  1. **`null -> true`:** Responder returns `online: true, rtt_ms: 18, clock_offset_ms: -42`. Fire 3 concurrent `GET /api/v1/systems/{sys_r}/clock` requests.
  2. **`true -> false`:** Advance past 5 s coalescing window (or fresh uncached test fixture); responder returns `online: false` (and separately test 5 s timeout backstop). Call `GET /api/v1/systems/{sys_r}/clock`.
  3. **`false -> true`:** After coalescing window, responder returns `online: true`. Call `GET /api/v1/systems/{sys_r}/clock`.
  4. **`null -> false`:** Fresh unprobed system `sys_r2`; responder returns `online: false` (or probe times out). Call `GET /api/v1/systems/{sys_r2}/clock`.
- **Expected Outcome:**
  1. Step 1: Exactly **1** probe issued across all 3 concurrent callers (5 s single-flight coalescing); HTTP `200 OK` with `online: true`; `/api/v1/galaxy` transitions `null -> true`; `liveness.probed == true`; exactly **1** `SystemOnline` WS event emitted.
  2. Step 2: HTTP `200 OK` (NEVER `504`, including on timeout backstop) with `online: false`; `/api/v1/galaxy` transitions `true -> false`; `last_probed_at` updated, `last_seen_online_at == null`; exactly **1** `SystemOffline` WS event emitted.
  3. Step 3: HTTP `200 OK` with `online: true`; `/api/v1/galaxy` transitions `false -> true`; exactly **1** `SystemOnline` WS event emitted.
  4. Step 4: HTTP `200 OK` with `online: false`; `/api/v1/galaxy` transitions `null -> false`; `liveness.probed == true`; exactly **1** `SystemOffline` WS event emitted.
- **Cleanup:** `TempDir` drop.

### TC-032-006 — `apply_liveness_transition` Steady-State Idempotency (Zero Duplicate WS Events)
- **Layer:** Unit Test (`src/daemon/galaxy.rs`)
- **Preconditions:** Fresh `v8` SQLite DB + event collector for `apply_liveness_transition`.
- **Inputs:**
  1. Call `apply_liveness_transition(sys_a, true, t1)` from `None` -> expect `Some(SystemOnline)`.
  2. Call `apply_liveness_transition(sys_a, true, t2)` again while already `Some(true)`.
  3. Call `apply_liveness_transition(sys_a, false, t3)` -> expect `Some(SystemOffline)`.
  4. Call `apply_liveness_transition(sys_a, false, t4)` again while already `Some(false)`.
- **Expected Outcome:**
  - Steps 1 and 3 emit their respective transition events; Steps 2 and 4 return `None` (zero duplicate WS broadcasts) while still advancing `last_probed_at` to `t2` and `t4` (and `last_seen_online_at` to `Some(t2)` on Step 2, remaining `None` on Step 4).
- **Cleanup:** `TempDir` drop.

---

## Section 3 — `#31` `sb` CLI Hint Hygiene & Word-Boundary Subcommand Guard (`TC-031-001`..`TC-031-003`)

### TC-031-001 — Live `sb` CLI User-Facing Output Hints Verification
- **Layer:** CLI Integration Test (`tests/test_cases.rs` / `sb/src/main.rs`)
- **Preconditions:** Built `sb` binary and an isolated mock or live Unix-socket JSON-RPC server in `TempDir`.
- **Inputs (All 6 Previously Stale Hint Sites):**
  1. `sb system add Sol` (exits `1`, inspects `stderr` — `sb/src/main.rs:236`).
  2. `sb --socket <sock> system generate` without `--wait` against a multi-peer mock returning `status: "collecting_entropy", request_id: "req-42"` (`sb/src/main.rs:290`).
  3. `sb --socket <sock> system candidates` when 0 candidates exist (`sb/src/main.rs:322` & helper `695`).
  4. `sb --socket <sock> system list` when 0 systems exist AND when >=1 system exists (`sb/src/main.rs:713`).
  5. `sb --socket <sock> system discard 1` when discarding the last remaining candidate (`sb/src/main.rs:404`).
- **Expected Outcome:**
  1. `system add` stderr prints `'sb system add' has been removed in Phase 4. Use 'sb system generate' ... 'sb system keep'`.
  2. `system generate` (async) stdout prints `Poll with: sb system status req-42`.
  3. `system candidates` (empty) stdout prints `Run `sb system generate` to create your first candidate.`
  4. `system list` (empty) prints `No systems found.`; `system list` (non-empty) prints `Use `sb system show <name>` for full system details.`
  5. `system discard` (last candidate) stdout prints `No candidates remain. Use `sb system generate` to create new candidates.`
  6. **Zero** outputs contain the legacy 2-letter CLI prefix `tw` followed by `system`, `node`, or `init`.
- **Cleanup:** Stop mock socket server, drop `TempDir`.

### TC-031-002 — Repo-Wide Word-Boundary Scanner `tc_031_zero_legacy_tw_cli_subcommand_hints`
- **Layer:** Static Regression Guard (`tests/release_version.rs`)
- **Preconditions:** Complete repo tree after Chunk 2 updates (`sb/src/main.rs`, `sb/tests/cli_node_render.rs`, `tests/scripts/tc-shn-005.sh`).
- **Inputs:**
  - Execute `tc_031_zero_legacy_tw_cli_subcommand_hints` walking every `.rs` file under `src/` and `sb/` AND every `.sh` file under `tests/scripts/` (scanning both code and comments!).
  - Pure Rust token-sequence matcher (zero new crate dependencies) builds the 2-letter target via `concat!("t", "w")` (preserving `tc_112_011`) and checks case-insensitively for a word boundary (non-alphanumeric/underscore before), exact 2-letter token, one or more ASCII whitespace characters, and one of `"system"`, `"node"`, or `"init"` followed by a word boundary.
- **Expected Outcome:**
  - **0** matches across all files in `src/`, `sb/`, and `tests/scripts/`.
  - Additionally verifies zero `tw-test-` temporary directory prefixes remain in `sb/src/main.rs` (replaced with `sb-test-`).

### TC-031-003 — Word-Boundary Scanner Positive Kill-Probes & Benign Negative Probes
- **Layer:** Unit Self-Test inside `tc_031_zero_legacy_tw_cli_subcommand_hints` (`tests/release_version.rs`)
- **Preconditions:** Scanner helper function `find_legacy_cli_subcommand_hints(text: &str) -> Vec<usize>`.
- **Inputs:**
  - **Positive kill-probes (MUST be detected):**
    1. `"Run `" + concat!("t","w") + " system generate` to create your first candidate."`
    2. `"Poll with: " + concat!("t","w") + " system status req-1"`
    3. `"Usage: " + concat!("t","w") + "   init --data-dir /tmp/x"` (multi-space)
    4. `"Check " + concat!("t","w") + " node status"`
  - **Benign English / identifier negative probes (MUST NOT false-positive):**
    1. `"distance between systems in light-years"` (ends in `tw`? No, substring inside `between` — tests word-boundary before!)
    2. `"local network node status"` (contains `tw` inside `network` — MUST NOT match!)
    3. `"software init sequence"` (contains `tw` inside `software` — MUST NOT match!)
    4. `"sb system generate && sb node status && sb init --data-dir ."` (canonical `sb` CLI — MUST NOT match!)
    5. `"two systems orbiting"` (word `two`, not bare 2-letter token — MUST NOT match!)
- **Expected Outcome:** All 4 positive kill-probes return non-empty line matches; all 5 benign probes return empty matches (`0` false positives).

---

## Section 4 — `#29` HTTP Routes, `/` Landing Page (`3A`), `/galaxy` Deep Links, Multi-Tier Camera/Gestures, & Playwright Multi-Viewport Geometry Gate (`TC-029-003`..`TC-029-020`)

### TC-029-003 — Empty-CWD `include_bytes!` Embedded Static Asset Serving
- **Layer:** HTTP Server Integration Test (`src/daemon/web.rs`, `tc_016_025`)
- **Preconditions:** Spawn `web::spawn_server` on `127.0.0.1:0` while process working directory (`current_dir`) is an empty `TempDir` containing **zero** `web/` files on disk (proving zero runtime filesystem reads).
- **Inputs:** Send `GET` requests to all embedded routes:
  1. `/` and `/index.html`
  2. `/galaxy` and `/galaxy.html`
  3. `/landing.js` and `/assets/landing.js`
  4. `/app.js` and `/assets/app.js`
  5. `/math.js` and `/assets/math.js`
  6. `/styles.css` and `/assets/styles.css`
  7. `/favicon.svg` and `/assets/favicon.svg`
- **Expected Outcome:**
  - Every route returns `200 OK` with non-empty byte-exact embedded payload and accurate `Content-Type` (`text/html; charset=utf-8`, `text/javascript; charset=utf-8` or `application/javascript`, `text/css; charset=utf-8`, `image/svg+xml`).
  - `/` and `/index.html` return identical landing-page HTML (`class="landing-body"`, referencing `/landing.js`, NOT `<canvas id="orrery">`).
  - `/galaxy` and `/galaxy.html` return identical visualizer HTML (`<canvas id="orrery">`, referencing `/math.js` and `/app.js`).
- **Cleanup:** Shut down server, drop `TempDir`.

### TC-029-004 — HTTP `Cache-Control: no-cache`, Path-Traversal `404`, and Non-GET `405` Guards
- **Layer:** HTTP Security & Protocol Test (`src/daemon/web.rs`, `tc_016_027`)
- **Preconditions:** Running embedded web server (tested both with `cors_origins = []` and `cors_origins = ["https://example.test"]`).
- **Inputs:**
  1. Inspect `Cache-Control` header on `GET /`, `GET /index.html`, `GET /galaxy`, `GET /galaxy.html`.
  2. Adversarial traversal & unknown paths: `GET /../Cargo.toml`, `GET /assets/..%2F..%2FCargo.toml`, `GET /assets/nonexistent.js`, `GET /galaxy/extra`.
  3. Mutation methods (`POST`, `PUT`, `DELETE`, `PATCH`) against `/`, `/index.html`, `/galaxy`, `/galaxy.html`, `/landing.js`, `/api/v1/meta`, `/api/v1/galaxy`.
- **Expected Outcome:**
  1. All 4 HTML routes include `Cache-Control: no-cache` (preventing stale cached HTML across releases).
  2. Every traversal / unknown route returns `404 Not Found` with zero file leakage.
  3. Every non-GET mutation returns `405 Method Not Allowed` (read-only invariant preserved).
- **Cleanup:** Shut down server.

### TC-029-005 — Landing Page (`3A`) Shell, OpenGraph Metadata, Semantics, & Zero Banned Plumbing Tokens
- **Layer:** Static HTML Audit + DOM/Browser Test (`tests/web_visualizer.rs`, `tc_016_034`)
- **Preconditions:** Rendered `web/index.html` and `web/landing.js`.
- **Inputs:**
  1. Parse `web/index.html` for `<body class="landing-body">`, `<header>`, `<main>`, `<footer>`, `<meta property="og:title">`, `<meta property="og:description">`, `<meta property="og:type" content="website">`.
  2. Inspect computed CSS on `.landing-body`: `min-height: 100dvh`, `overflow-x: hidden`, `overflow-y: auto` (page scrolls vertically when taller than viewport, unlike `.visualizer-body` which locks `height: 100dvh; overflow: hidden`).
  3. Run `tc_016_034_strict_in_universe_negative_plumbing_audit` across `DESIGN.md` and all 7 `web/*` files (`index.html`, `galaxy.html`, `landing.js`, `app.js`, `math.js`, `styles.css`, `favicon.svg`).
- **Expected Outcome:**
  1. All semantic landmarks and OpenGraph tags exist with non-empty Starbitrage metadata.
  2. Zero occurrences (case-insensitive) of all 12 banned plumbing tokens (`relay-only`, `hole-punched`, `derived_cap`, `peer_id`, `peerid`, `12d3koow`, `/p2p-circuit`, `/ip4/`, `/ip6/`, `libp2p`, `kademlia`, `multiaddr`).

### TC-029-006 — Landing Page Live `/api/v1/meta` Status Pill & Graceful Unreachable Fallback
- **Layer:** Browser / Playwright Test (`web/landing.js`)
- **Preconditions:** Live `sbd --web` server with `N >= 1` committed systems (Case A) and intercepted/unreachable `/api/v1/meta` returning network error / HTTP 503 (Case B).
- **Inputs:**
  1. **Case A (Reachable):** Navigate to `/` and await `/api/v1/meta` fetch completion.
  2. **Case B (Unreachable):** Route-abort `/api/v1/meta` (or pass `?backend=http://127.0.0.1:1`) and load `/`.
- **Expected Outcome:**
  1. **Case A:** Status pill updates to `● LIVE GALAXY · <N> CHARTED SYSTEM(S) · v0.10.1` with `tabular-nums` and zero console errors.
  2. **Case B:** Status pill degrades cleanly without throwing an unhandled promise rejection, displaying `● DEEP-SPACE OBSERVATORY · DECENTRALIZED GALAXY`, and the rest of the landing page remains interactive.

### TC-029-007 — Landing Page CTAs (`>= 44px`), `?backend=` Forwarding, 3 Pillars, & Copyable `v0.10.1` Quick-Start Strip
- **Layer:** Browser / Playwright Test (`web/index.html`, `web/landing.js`, `web/app.js`)
- **Preconditions:** Live server on origin `O1`, secondary test origin `O2 = http://127.0.0.1:<port>`.
- **Inputs:**
  1. Load `/?backend=<O2>` on `375x812` and `1440x900`.
  2. Measure bounding boxes of primary CTAs (**Explore the Galactic Map** -> `/galaxy` and **GitHub Repository** -> `https://github.com/RogueSignalio/starbitrage`).
  3. Verify presence of all 3 `.glass-card` pillar cards (*Multi-Peer Genesis Ceremonies*, *Living Keplerian Universe*, *Sovereign Player Nodes*).
  4. Verify quick-start install snippet references `v0.10.1.tar.gz`, `starbitrage-0.10.1`, and `./install.sh -y`; click the `COPY` button.
  5. Click **Explore the Galactic Map** CTA and inspect resulting URL; then click `#btn-home` (`⌂`) from `/galaxy` and inspect return URL.
- **Expected Outcome:**
  1. Both primary CTAs measure `height >= 44px` and `width >= 44px`.
  2. Clicking **Explore the Galactic Map** lands on `/galaxy?backend=<O2>` (preserving `?backend=`), and clicking `#btn-home` returns to `/?backend=<O2>`.
  3. Quick-start snippet matches `v0.10.1` release tarball syntax exactly; clicking `COPY` announces confirmation inside an `aria-live="polite"` region without layout shift.

### TC-029-008 — Pure `parseDeepLinkHash` & `formatDeepLinkHash` Unit Matrix (`web/math.js`)
- **Layer:** Frontend Unit Test (Node ESM via `tests/web_visualizer.rs`)
- **Preconditions:** Import `web/math.js`.
- **Inputs (Parameterized Partition & BVA Table):**

| Input / Call | Expected Output |
|---|---|
| `parseDeepLinkHash("")` / `parseDeepLinkHash("#")` | `{ systemId: null, planetIdx: null, subIdx: null, leaf: null }` |
| `parseDeepLinkHash("#system=0123456789abcdef0123456789abcdef")` | `{ systemId: "0123456789abcdef0123456789abcdef", planetIdx: null, subIdx: null, leaf: null }` |
| `parseDeepLinkHash("#system=<32hex>&planet=0")` (BVA min index `0`) | `{ systemId: "<32hex>", planetIdx: 0, subIdx: null, leaf: null }` |
| `parseDeepLinkHash("#system=<32hex>&planet=2&sub=1")` | `{ systemId: "<32hex>", planetIdx: 2, subIdx: 1, leaf: null }` |
| `parseDeepLinkHash("#system=<32hex>&leaf=star")` | `{ systemId: "<32hex>", planetIdx: null, subIdx: null, leaf: "star" }` |
| `parseDeepLinkHash("#system=<32hex>&planet=2&leaf=planet")` | `{ systemId: "<32hex>", planetIdx: 2, subIdx: null, leaf: "planet" }` |
| `parseDeepLinkHash("#system=ABCDEF0123456789abcdef0123456789")` (uppercase hex rejected) | `{ systemId: null, planetIdx: null, subIdx: null, leaf: null }` |
| `parseDeepLinkHash("#system=0123456789abcdef0123456789abcde")` (31 chars BVA `min-1`) | `{ systemId: null, planetIdx: null, subIdx: null, leaf: null }` |
| `parseDeepLinkHash("#system=0123456789abcdef0123456789abcdef0")` (33 chars BVA `max+1`) | `{ systemId: null, planetIdx: null, subIdx: null, leaf: null }` |
| `parseDeepLinkHash("#system=<32hex>&planet=-1")` (negative index) | `planetIdx: null, subIdx: null` (does not throw) |
| `parseDeepLinkHash("#system=<32hex>&planet=1.5&sub=NaN")` (non-integer) | `planetIdx: null, subIdx: null` |
| `parseDeepLinkHash("#system=<32hex>&sub=0")` (`sub` without `planet`) | `planetIdx: null, subIdx: null` |
| `parseDeepLinkHash("#system=<32hex>&leaf=xss<script>")` (invalid leaf) | `leaf: null` |
| `formatDeepLinkHash(0, ...)` | `""` |
| `formatDeepLinkHash(1, sys, null, null)` | `"#system=<id>"` |
| `formatDeepLinkHash(2, sys, 2, null)` | `"#system=<id>&planet=2"` |
| `formatDeepLinkHash(3, sys, null, null, "star")` | `"#system=<id>&leaf=star"` |
| `formatDeepLinkHash(3, sys, 2, null, "planet")` | `"#system=<id>&planet=2&leaf=planet"` |
| `formatDeepLinkHash(3, sys, 2, 1)` | `"#system=<id>&planet=2&sub=1"` |

- **Expected Outcome:** 100% round-trip parity between `formatDeepLinkHash` and `parseDeepLinkHash` for all valid states; zero exceptions on malformed or adversarial inputs.

### TC-029-009 — Live `/galaxy` Deep-Link Boot Restoration, `hashchange`, Invalid-Hash Fallback, & `tc_16_028` Stub Parity
- **Layer:** Browser / Playwright Test + Node DOM Seam Test (`tests/web_visualizer.rs`)
- **Preconditions:** Live server with a known star system `S` having a moon-bearing planet at index `P` with sub-orbital moon `M`.
- **Inputs:**
  1. Navigate directly to `/galaxy#system=<S>&planet=<P>&sub=<M>` (cold boot).
  2. Navigate directly to `/galaxy#system=ffffffffffffffffffffffffffffffff` (unknown valid-format hex).
  3. Navigate directly to `/galaxy#system=<S>&planet=999` (out-of-range planet index).
  4. From Tier 0, mutate `window.location.hash = "#system=<S>&planet=<P>"` to fire `hashchange`.
  5. Click `#btn-back` down to Tier 0 and confirm hash clears via `history.replaceState`.
  6. Execute existing `tc_16_028_fix_api_ui_seam_end_to_end` under Node DOM stub lacking `location.hash`, `history.replaceState`, and `canvas.getBoundingClientRect`.
- **Expected Outcome:**
  1. Cold boot restores Tier 3 leaf for moon `M` with 4-segment `#breadcrumb` and open `#survey` card.
  2. Unknown system falls back cleanly to Tier 0 Galaxy and clears the invalid hash.
  3. Out-of-range `planet=999` stops gracefully at Tier 1 (deepest valid ancestor) without console errors.
  4. `hashchange` drills to Tier 2 Planetary System; backing out to Tier 0 leaves `window.location.hash === ""`.
  5. `tc_16_028` passes with zero `TypeError`.

### TC-029-010 — Multi-Tier Camera Pan & Cursor-Anchored Wheel Zoom Across Tiers 0, 1, and 2
- **Layer:** Browser / Playwright Test (`web/app.js`)
- **Preconditions:** Visualizer open at `1440x900` in each of Tier 0 (Galaxy), Tier 1 (Star System), and Tier 2 (Planetary System).
- **Inputs:**
  For **each** of Tiers 0, 1, and 2:
  1. Record a known body's projected screen coordinate `(x0, y0)` before interaction.
  2. Perform a primary-button mouse drag of `(+120px, -80px)`.
  3. Dispatch a `wheel` zoom-in event (`deltaY < 0`) at an off-center cursor coordinate `(fx, fy) = (320, 260)` (NOT viewport center `(720, 450)`).
  4. Dispatch repeated zoom-in and zoom-out wheel events to test BVA clamp boundaries:
     - Tier 0: `zoom ∈ [0.2, 40.0]`
     - Tier 1: `zoom ∈ [0.35, 10.0]`
     - Tier 2: `zoom ∈ [0.4, 8.0]`
- **Expected Outcome:**
  1. In **all three tiers (0, 1, and 2)**, drag shifts rendered celestial bodies by the pan delta (proving Tiers 1 and 2 no longer hardcode `W()/2, H()/2`).
  2. Cursor-anchored wheel zoom preserves the world coordinate directly beneath `(fx, fy)` within `<= 1.0 CSS px` error (`|screenAfter(worldAt(fx,fy)) - (fx,fy)| <= 1.0`).
  3. Extreme wheel events clamp cleanly at tier min/max bounds with zero `NaN`, `Infinity`, or sign inversion.

### TC-029-011 — Two-Finger Pinch-Zoom Around Live Midpoint, `2 -> 1` Lift Zero-Jump, & `pointercancel` Cleanup
- **Layer:** Browser / Playwright Synthetic Multi-Pointer Test (`375x812`, `hasTouch: true`)
- **Preconditions:** Visualizer open at `375x812` in Tier 0, Tier 1, and Tier 2.
- **Inputs:**
  1. Dispatch two concurrent `pointerdown` events (`pointerType: "touch"`, `pointerId: 1` at `(120, 320)`, `pointerId: 2` at `(220, 320)`, initial span `100px`, midpoint `(170, 320)`).
  2. Dispatch `pointermove` expanding span to `200px` (`(70, 320)` and `(270, 320)`) — expect `~2.0x` zoom anchored at midpoint `(170, 320)`.
  3. **`2 -> 1` finger lift:** Dispatch `pointerup` for `pointerId: 2` while `pointerId: 1` stays down, then move `pointerId: 1` by `(+15px, 0)`.
  4. **Zero-span / micro-span BVA:** Pinch with `prevSpan < 8px` (e.g. `4px`) — must guard against division explosion / `NaN`.
  5. **`pointercancel` recovery:** Start a 2-finger pinch, dispatch `pointercancel` on one or both pointers, then tap a star/planet normally.
- **Expected Outcome:**
  1. Pinch scales `camera.zoom` proportionally (`~2.0x`) while keeping the world point under live midpoint `(170, 320)` stationary within `<= 2.0 CSS px`.
  2. Lifting finger 2 re-anchors finger 1's drag baseline so moving finger 1 by `+15px` shifts the camera smoothly by `~15px` with **zero** camera jump and **zero** accidental click drill-down (`wasMultiTouch` prevents click on final lift).
  3. `prevSpan < 8px` produces zero `NaN`/`Infinity`.
  4. After `pointercancel`, `activePointers.size === 0` and subsequent single-finger tap/pan works normally without stuck drag state.

### TC-029-012 — On-Screen Camera Controls (`+`, `−`, `⟲`, `3D/2D`, `◀ BACK`) & Input-Safe Keyboard Shortcuts
- **Layer:** Browser / Playwright Test (`375x812` & `1440x900`)
- **Preconditions:** Visualizer loaded across Tiers 0, 1, 2, 3.
- **Inputs:**
  1. At Tier 0: verify `#btn-back` is hidden, `3D/2D` tilt button is visible; click `3D/2D` toggle twice (`tilt: 0.45 -> 0.0 -> 0.45`).
  2. At Tier 1 on `375x812`: verify `#btn-back` is visible, `3D/2D` is hidden; pan and zoom away from center, then click `⟲` (`fitActiveTier()`). Verify outer `10 AU` orbit fits inside the `375px` viewport (`baseScale = Math.min(1.0, Math.min(W, H) / 540) ≈ 0.694`).
  3. Click `+` and `−` buttons in Tiers 0, 1, and 2 and verify viewport-center zoom step.
  4. Keyboard parity (focus on `document.body`): press `+`, `-`, `0`, `ArrowLeft`, `ArrowRight`, `ArrowUp`, `ArrowDown`, and `Escape` (verify `Escape` closes open tooltip or `#filter-drawer` first before unwinding a tier).
  5. **Input focus guard:** Focus `#star-search` input and type `"0+-"` and arrow keys.
- **Expected Outcome:**
  1. All on-screen buttons update camera/tier state predictably and meet `>= 40x40px` (`44px` desktop) hit dimensions.
  2. `⟲` resets `cx = 0, cy = 0, zoom = 1.0` and keeps `10 AU` orbital guide inside `[0, 375]` horizontally on mobile.
  3. Typing `0`, `+`, `-`, or arrow keys inside `#star-search` modifies input text ONLY and NEVER triggers camera zoom/pan/reset.

### TC-029-013 — Desktop Mouse Modality Parity (`mouseover` Tooltip, `< 6px` Click vs. `>= 6px` Pan)
- **Layer:** Browser / Playwright Test (`1440x900`, `hasTouch: false`)
- **Preconditions:** Visualizer at Tier 0 with at least one star on canvas.
- **Inputs:**
  1. Move mouse over star screen coordinates without pressing a button -> check `#tooltip`.
  2. Move mouse to empty void -> check `#tooltip` hides.
  3. Press mouse down on star, move `4px` (`< 6px` BVA), release -> check tier transition.
  4. Return to Tier 0; press mouse down on star, drag `10px` (`>= 6px` BVA), release -> check tier & camera offset.
- **Expected Outcome:**
  1. Hover shows `#tooltip` containing star name, spectral class, and `TELEMETRY` state; leaving hides it.
  2. `< 6px` movement drills down into Tier 1; `>= 6px` drag pans the camera and remains at Tier 0 (zero accidental drill-down).

### TC-029-014 — Touch Modality Parity (Short-Tap Drill-Down, `>= 22px` Halo, `420ms` Long-Press Tooltip, & `contextmenu` Suppression)
- **Layer:** Browser / Playwright Synthetic Touch Test (`375x812`, `isMobile: true, hasTouch: true`)
- **Preconditions:** Visualizer at Tier 0 and Tier 1.
- **Inputs:**
  1. **Short-tap + hit-halo:** Tap at `18px` offset from a small star/planet center (inside `>= 22px` touch halo, i.e. `>= 44x44px` effective target) with `< 12px` drift and `80ms` duration.
  2. **Stationary long-press:** `pointerdown` (`touch`) on a star, hold stationary (`<= 10px` jitter) for `460ms` (`> 420ms`), then `pointerup`.
  3. **Long-press cancellation by pan:** `pointerdown` (`touch`) on a star, move `14px` (`> 10px`) at `150ms`, hold until `500ms`.
  4. **Long-press cancellation by 2nd finger:** `pointerdown` finger 1, add finger 2 at `150ms`, hold until `500ms`.
  5. **Tooltip dismissal & `contextmenu` suppression:** Tap empty void while `#tooltip` is open; dispatch `contextmenu` event on `#orrery`.
- **Expected Outcome:**
  1. Short-tap within the `22px` halo drills down cleanly (and among closely spaced bodies, nearest center wins).
  2. `420ms` stationary long-press opens `#tooltip` clamped within `8px` viewport margins, and releasing that touch does **NOT** trigger accidental drill-down (`longPressFired === true`).
  3. Both `> 10px` pan and 2nd-finger touch cancel the pending long-press timer (zero spurious tooltip).
  4. Tapping empty void hides `#tooltip`; `contextmenu` on `#orrery` has `defaultPrevented === true`.

### TC-029-015 — Tier-0 3-State Epistemic Spectral Rendering (`LOCKED` / `UNPROBED` / `OFFLINE (ANOMALY)`)
- **Layer:** Browser / Playwright Test (`web/app.js`)
- **Preconditions:** Seeded or mocked `/api/v1/galaxy` returning 3 distinct identical-spectral-class stars:
  - Star A: `online: true`
  - Star B: `online: null`
  - Star C: `online: false`
- **Inputs:**
  1. Render Tier 0 and sample canvas pixel colors (or inspect draw state / style helper) at Star A, Star B, and Star C positions.
  2. Hover (desktop) and long-press (mobile) each of Star A, Star B, and Star C to inspect `#tooltip` text.
- **Expected Outcome:**
  1. Star A (`online: true`) and Star B (`online: null`) BOTH render in their normal spectral color palette — Star B is **NEVER** dimmed to `#6e7688`.
  2. ONLY Star C (`online: false`) renders with the desaturated `--sb-anomaly` (`#6e7688`) halo treatment.
  3. Tooltip `TELEMETRY` labels strictly separate epistemic states:
     - Star A -> `LOCKED`
     - Star B -> `UNPROBED` (never `ANOMALY` or `OFFLINE`)
     - Star C -> `OFFLINE (ANOMALY)`

### TC-029-016 — Tier 1–3 On-Demand Clock Probe, `OFFLINE` `#anomaly-banner`, & Uninterrupted Keplerian Animation
- **Layer:** Browser / Playwright Test (`web/app.js`)
- **Preconditions:** Tier 0 loaded with an unprobed remote Star B (`online: null`).
- **Inputs:**
  1. Intercept `GET /api/v1/systems/{B}/clock` with a `300ms` delayed response returning `{ online: false, ... }`.
  2. Click/tap Star B to enter Tier 1; inspect `#anomaly-banner` immediately (`t = 50ms`, while probe is in flight) AND after probe settles (`t = 400ms`).
  3. Capture planet orbital coordinates at `t = 500ms` and `t = 1200ms` while `#anomaly-banner` is visible (offline state).
  4. Re-route `/clock` to return `{ online: true, clock_offset_ms: -250, rtt_ms: 15 }` (or emit `system_online` WS frame) and verify recovery.
- **Expected Outcome:**
  1. During in-flight probe (`online: null`), `#anomaly-banner` stays hidden (no false-offline flash).
  2. Once `/clock` returns `online: false`, `sys.online` transitions to `false` and `#anomaly-banner` becomes visible with explicit offline telemetry message.
  3. Deterministic Keplerian orbital positions continue advancing smoothly between `t = 500ms` and `t = 1200ms` (canvas animation loop does NOT freeze).
  4. Recovery (`online: true`) hides `#anomaly-banner` and restores live telemetry status.

### TC-029-017 — Playwright Multi-Viewport Geometry Gate: Mobile Portrait (`375x812`, `isMobile: true, hasTouch: true`)
- **Layer:** Headless Browser E2E Geometry Gate (Playwright / Chromium)
- **Preconditions:** Live `sbd --web` server with >=1 local system (`online: true`) containing a moon-bearing planet, plus >=1 remote system with `online: false` (or mocked `/clock` offline) to trigger `#anomaly-banner`.
- **Inputs:** Capture `getBoundingClientRect()`, `document.documentElement.scrollWidth`, and computed styles at **`375x812`** across:
  1. **Landing Page (`GET /`)**
  2. **State 1:** `/galaxy` Tier 0 default (`#event-log` collapsed pill, `#filter-drawer` closed)
  3. **State 2:** `/galaxy` Tier 0 with `#btn-filter-toggle` clicked (`#filter-drawer` open)
  4. **State 3:** `/galaxy` Tier 0 with `420ms` long-press `#tooltip` open
  5. **State 4:** `/galaxy` Tier 1 with `#anomaly-banner` visible (offline system)
  6. **State 5:** `/galaxy` Tier 2 Planetary System (`#btn-back` + camera controls visible)
  7. **State 6:** `/galaxy` Tier 3 leaf view with `#survey` mobile bottom sheet open
- **Programmatic Assertions (Every State):**
  1. **Zero horizontal overflow:** `document.documentElement.scrollWidth <= window.innerWidth` (`375`).
  2. **Canvas surface lock (States 1–6):** `getComputedStyle(document.querySelector("#orrery")).touchAction === "none"`.
  3. **Zero viewport clipping:** Every visible HUD element satisfies `rect.left >= 0`, `rect.top >= 0`, `rect.right <= 375`, `rect.bottom <= 812`.
  4. **Zero pairwise HUD overlap (`overlapArea === 0`):** Compute pairwise intersection area `Math.max(0, Math.min(a.right, b.right) - Math.max(a.left, b.left)) * Math.max(0, Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top))` across all visible top-level HUD elements (`#btn-home`, `#breadcrumb`, `#btn-filter-toggle`, `#filter-drawer`, `#anomaly-banner`, `#survey`, `#event-log`, `#hud-controls`). Every pair MUST satisfy `overlapArea === 0`.
  5. **Touch hit-target floor:** Every visible `<button>` and primary CTA `<a>` satisfies `rect.width >= 40 && rect.height >= 40` (landing CTAs `>= 44px`).
  6. **Unobstructed stage budget:** On Tier 0 default (`375x812`), unobstructed canvas area is `>= 65%` of viewport.

### TC-029-018 — Playwright Multi-Viewport Geometry Gate: Tablet (`768x1024`, `hasTouch: true`) & Desktop (`1440x900`)
- **Layer:** Headless Browser E2E Geometry Gate (Playwright / Chromium)
- **Preconditions:** Same live server fixture as `TC-029-017`.
- **Inputs:** Run the full programmatic geometry gate across **`768x1024`** and **`1440x900`** covering Landing Page (`GET /`) + all 6 visualizer states (inline `#star-search` + `#spectral-filter` visible on `> 720px` instead of `#btn-filter-toggle`, desktop side `#survey` card at Tier 3, expanded `#event-log`).
- **Expected Outcome:**
  1. Zero horizontal overflow (`scrollWidth <= innerWidth`), zero viewport clipping, and **zero pairwise HUD bounding-box overlaps (`overlapArea === 0`)** across all visible HUD containers at both `768x1024` and `1440x900`.
  2. Desktop (`1440x900`) `#hud-controls` buttons measure `>= 44x44px` and unobstructed Tier 0 stage is `>= 80%`.
  3. Breakpoint transition across `720px` cleanly switches between collapsed `#btn-filter-toggle` / mobile bottom sheet (`<= 720px`) and inline filters / desktop side card (`> 720px`) without orphan overlays.

### TC-029-019 — Mobile Tier-3 `#survey` Bottom Sheet (`45dvh` + `cy = 0.28 * H`) & Wrapped `#anomaly-banner` Anti-Collision
- **Layer:** Browser / Playwright Layout & Canvas Framing Gate (`375x812`)
- **Preconditions:** Mobile viewport `375x812` on Tier 1 (offline) and Tier 3 (leaf close-up on star/planet/moon).
- **Inputs:**
  1. On Tier 1 offline: inspect `#anomaly-banner` rect relative to `#hud-header` rect and viewport width `375`.
  2. On Tier 3 leaf: inspect `#survey` bounding rect (`top`, `bottom`, `height`), internal scrollability (`overflow-y: auto`), sticky header + close button visibility, and verify `#survey.bottom <= hudBottom.top` (zero overlap with `#hud-bottom`).
  3. Inspect Tier-3 close-up draw center (`cy = 0.28 * H ≈ 227px` at `H = 812`) vs `#hud-header.bottom` (`~56px`) and `#survey.top` (`>= 384px` at `45dvh` max-height).
- **Expected Outcome:**
  1. `#anomaly-banner` wraps cleanly (`white-space: normal`), sits strictly below `#hud-header` (`banner.top >= header.bottom`), and stays within `[12, 363]` horizontally (`0` horizontal overflow).
  2. `#survey` height is `<= 0.45 * 812` (`<= 366px`), does not overlap `#hud-bottom` (`overlapArea === 0`), and scrolls internally without clipping the header/close button.
  3. The rendered celestial close-up at `cy ≈ 227px` sits cleanly centered in the unobstructed upper stage between `#hud-header` and `#survey`.

### TC-029-020 — Mandatory Visual Screenshot Inspection (`view_image`) & Cold Gauntlet Mutation Kill-Check Matrix
- **Layer:** Visual QA Gate (`UX_UI_DESIGN_PRINCIPLES.md` §4) & Mutation Testing (`COVERAGE_AND_REGRESSION.md`)
- **Visual Inspection Checklist (`view_image`):** Capture real PNG screenshots at `375x812`, `768x1024`, and `1440x900` for Landing Page (`/`), Tier 0 default, Tier 0 filter drawer open, Tier 0 tooltip, Tier 1 offline anomaly, Tier 2 planetary system, and Tier 3 leaf + `#survey` sheet, and inspect every PNG directly with `view_image` verifying:
  - Deep-Space Observatory typography, stencil display header legibility, and `>= 4.5:1` text contrast over live canvas/scrims.
  - Unambiguous visual separation between normal spectral stars (`LOCKED` / `UNPROBED`) and dimmed anomaly stars (`OFFLINE`).
  - Discoverable on-screen camera/navigation controls (`⌂`, `+`, `−`, `⟲`, `3D/2D`, `◀ BACK`) with clean alignment and breathing room.
  - Clean upper-stage framing of Tier-3 celestial close-ups above the mobile `45dvh` `#survey` bottom sheet.
- **Cold Gauntlet Mutation Kill-Checks (Scratch Worktree Verification — Each Mutation MUST Cause >=1 Test to FAIL):**

| # | Target File & Predicate / Logic Mutated | Expected Killed Test(s) |
|---|---|---|
| M1 | `src/daemon/galaxy.rs` (`catalog_announcements`): revert `created_at: origin_created_at` back to `first_discovered_at` | `TC-030-003` (`t_store = t_sign + 150` signature verification fails!) |
| M2 | `src/bin/sbd.rs` (`CatalogPage` ingest): flip `emit_ceremony_events` from `false` to `true` | `TC-030-007` (bulk catch-up emits unexpected `GenesisCeremony` beam!) |
| M3 | `src/daemon/web.rs` (`GalaxyRow.online`): coerce `None` (`last_probed_at.is_none()`) back to `Some(false)` | `TC-032-003` & `tc_016_026` (`online` returns `false` instead of `null`!) |
| M4 | `tests/release_version.rs` (`tc_031_zero_legacy_tw_cli_subcommand_hints`): drop pre-token word-boundary check | `TC-031-003` (`"network node"` / `"between systems"` false-positive fails negative probe!) |
| M5 | `web/app.js` (focal zoom): anchor wheel/pinch zoom at `(0, 0)` instead of `(fx, fy)` | `TC-029-010` / `TC-029-011` (focal-point screen-drift assertion fails!) |
| M6 | `web/styles.css` (`#anomaly-banner`): revert `white-space: normal` back to `white-space: nowrap` | `TC-029-017` / `TC-029-019` (`375x812` horizontal overflow / viewport clipping fails!) |

---

## Section 5 — `nova-staging` Step 7 Live Multi-Node E2E Specification & Script (`TC-V0101-E2E-01`..`TC-V0101-E2E-06`)

### Execution & Delivery Protocol (Mandatory)
Deliver and execute `~/verify-v0101-se1715.sh` on `nova-staging` using `scp` + `ssh -n` (avoiding same-host `/tmp` file ownership collisions between `nova` and `nova-staging`) — **NEVER** `ssh -n ... <<EOF` (because `-n` attaches `/dev/null` to stdin and silently exits `0` without running commands!):

```bash
scp /tmp/verify-v0101-se1715.sh nova-staging@localhost:~/verify-v0101-se1715.sh
ssh -n nova-staging@localhost 'chmod +x ~/verify-v0101-se1715.sh && ~/verify-v0101-se1715.sh && rm -f ~/verify-v0101-se1715.sh'
```

### Live Staging Test Case Matrix

#### TC-V0101-E2E-01 — Empty-CWD Embedded `/` Landing Page & `/galaxy` Visualizer Serving
- Starts Node A `sbd --web` (`node_type = "fallow"`, `DEAD_BOOTSTRAP` hermetic config) from an empty scratch directory (`$EMPTY_CWD`) containing zero `web/` files.
- Verifies `GET /`, `/index.html`, `/galaxy`, `/galaxy.html`, `/landing.js`, `/app.js`, `/math.js`, `/styles.css`, and `/favicon.svg` return `200 OK`, HTML routes carry `Cache-Control: no-cache`, `/` serves the landing page (`landing-body` + `/landing.js`), `/galaxy` serves the visualizer (`orrery` + `/app.js`), and `POST /galaxy` returns `405 Method Not Allowed`.

#### TC-V0101-E2E-02 — `#32` Local Commit Immediately Reports `online: true` Before Any `/clock` Probe
- Starts a lightweight outbound-only entropy-provider peer **Node P** (`node_type = "fallow"`, `web.enabled = false`, `listen_addrs = []`, `relay_enabled = false`, `bootstrap_nodes` + `favored_peers` pointing to Node A — preventing any `#111` dial-back probe-socket race, `RogueSignalio/starbitrage#34`) and waits for Node A's `Connected Peers >= 1` plus a `2s` settle window so P2P `genesis.generate` has a live entropy provider while **Node B** remains completely stopped.
- On Node A (`node_type = "fallow"` so roll #1 commits deterministically without requiring a habitable homeworld), executes `sb system generate --wait` and `sb system keep <id> --name VegaPrime`.
- Immediately queries Node A `GET /api/v1/galaxy` and `GET /api/v1/systems/<id>` with zero `/clock` calls; asserts `online === true` and `liveness.probed === true`. Also captures non-empty `sb --socket <SOCK_A> system list` output while Node A is running for `TC-V0101-E2E-06`, then stops Node P cleanly before starting Node B.

#### TC-V0101-E2E-03 — `#30` Delayed 2-Node `SyncCatalog` Catch-Up (`>= 2s` Post-Commit)
- Waits `3s` (`>= 2s`) AFTER Node A commits `VegaPrime` so Node B's `first_discovered_at` is guaranteed strictly greater than `created_at`.
- Starts outbound-only Node B (`listen_addrs = []`, `relay_enabled = false`, `bootstrap_nodes` + `favored_peers = ["/ip4/127.0.0.1/tcp/<PORT_A>/p2p/<PEER_A>"]`).
- Polls Node B `GET /api/v1/galaxy` until `VegaPrime` arrives via `SyncCatalog` and asserts **0** `"rejecting galaxy announcement"` warnings across Node A, Node P, and Node B logs.

#### TC-V0101-E2E-04 — `#33` Unprobed Remote System Enters and Stays `online: null` Across `3s` Idle Window
- Immediately checks Node B `GET /api/v1/galaxy` and `GET /api/v1/systems/<id>` for `VegaPrime`: asserts `online === null` and `liveness.probed === false`.
- Sleeps `3s` idle with no `/clock` calls and no `watch_system` subscribers, then re-queries both endpoints and asserts `online === null` and `liveness.probed === false` remain unchanged (proving zero background remote sweeps).

#### TC-V0101-E2E-05 — On-Demand `/clock` Transitions (`null -> true` -> Stop Node A -> `200 OK` `online: false`)
- Calls Node B `GET /api/v1/systems/<id>/clock`; asserts HTTP `200 OK`, `online === true`, and Node B `/api/v1/galaxy` now reflects `online === true`.
- Terminates Node A, sleeps `6s` to clear Node B's 5-second `/clock` coalescing cache, then calls Node B `GET /api/v1/systems/<id>/clock` again.
- Asserts HTTP `200 OK` (NEVER `504`), `online === false`, and Node B `/api/v1/galaxy` persists `online === false`.

#### TC-V0101-E2E-06 — `#31` Live `sb` CLI Output Hint Verification (Non-Empty + Empty Paths)
- Verifies all 4 live CLI outputs: captured non-empty `Node A` `sb system list` (`sb/src/main.rs:713` — asserts `"VegaPrime"` and `"sb system show"`), empty `Node B` `sb system list` (`"No systems found."`), empty `Node B` `sb system candidates` (`"sb system generate"`), and `sb system add LegacyCheck` (exit code `1`, stderr contains `"sb system add"` and `"sb system generate"`).
- Asserts zero legacy pre-0.9 `tw` CLI subcommand hints (`system|node|init`) appear across any of the four stdout/stderr captures.

### Standalone Verification Script (`~/verify-v0101-se1715.sh`)

```bash
#!/usr/bin/env bash
# Starbitrage v0.10.1 (SE Run #1715) — Live Multi-Node Staging Verification
# Covers TC-V0101-E2E-01 .. TC-V0101-E2E-06 on nova-staging.
# Deliver via: scp /tmp/verify-v0101-se1715.sh nova-staging@localhost:~/verify-v0101-se1715.sh
# Execute via: ssh -n nova-staging@localhost 'chmod +x ~/verify-v0101-se1715.sh && ~/verify-v0101-se1715.sh && rm -f ~/verify-v0101-se1715.sh'
set -euo pipefail

SBD_BIN="${SBD_BIN:-$(command -v sbd || echo "$HOME/.local/bin/sbd")}"
SB_BIN="${SB_BIN:-$(command -v sb || echo "$HOME/.local/bin/sb")}"
if [[ ! -x "$SBD_BIN" || ! -x "$SB_BIN" ]]; then
  echo "FAIL: missing executable sbd ($SBD_BIN) or sb ($SB_BIN)" >&2
  exit 1
fi

export STARBITRAGE_KEYSTORE_PASSPHRASE="${STARBITRAGE_KEYSTORE_PASSPHRASE:-se1715-staging-ephemeral-passphrase}"
DEAD_BOOTSTRAP="/ip4/127.0.0.1/tcp/1"

WORK_ROOT="$(mktemp -d /tmp/sb-v0101-e2e.XXXXXX)"
EMPTY_CWD="$WORK_ROOT/empty-cwd"
DIR_A="$WORK_ROOT/node-a"
DIR_P="$WORK_ROOT/node-p"
DIR_B="$WORK_ROOT/node-b"
NODE_A_LIST_FILE="$WORK_ROOT/node-a-system-list.txt"
mkdir -p "$EMPTY_CWD" "$DIR_A" "$DIR_P" "$DIR_B"

PID_A=""
PID_P=""
PID_B=""

stop_pid() {
  local pid="$1"
  if [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null; then
    kill "$pid" 2>/dev/null || true
    sleep 1
    if kill -0 "$pid" 2>/dev/null; then
      kill -9 "$pid" 2>/dev/null || true
    fi
    wait "$pid" 2>/dev/null || true
  fi
}

cleanup() {
  local rc=$?
  stop_pid "$PID_B"
  stop_pid "$PID_P"
  stop_pid "$PID_A"
  if [[ $rc -ne 0 ]]; then
    echo "=== FAILED (rc=$rc): tailing daemon logs ===" >&2
    [[ -f "$DIR_A/sbd.log" ]] && { echo "--- node-a log ---" >&2; tail -n 60 "$DIR_A/sbd.log" >&2; }
    [[ -f "$DIR_P/sbd.log" ]] && { echo "--- node-p log ---" >&2; tail -n 60 "$DIR_P/sbd.log" >&2; }
    [[ -f "$DIR_B/sbd.log" ]] && { echo "--- node-b log ---" >&2; tail -n 60 "$DIR_B/sbd.log" >&2; }
  fi
  rm -rf "$WORK_ROOT"
  exit $rc
}
trap cleanup EXIT INT TERM

read -r P2P_A WEB_A WEB_B <<EOF
$(python3 - <<'PY'
import socket
socks = []
ports = []
for _ in range(3):
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.bind(("127.0.0.1", 0))
    ports.append(str(s.getsockname()[1]))
    socks.append(s)
for s in socks:
    s.close()
print(" ".join(ports))
PY
)
EOF

SOCK_A="$DIR_A/sbd.sock"
SOCK_P="$DIR_P/sbd.sock"
SOCK_B="$DIR_B/sbd.sock"
CONF_A="$DIR_A/config.toml"
CONF_P="$DIR_P/config.toml"
CONF_B="$DIR_B/config.toml"

cat > "$CONF_A" <<EOF
[daemon]
data_dir = "$DIR_A"
log_level = "info"
pid_file = "$DIR_A/sbd.pid"

[node]
node_type = "fallow"

[api]
unix_socket = "$SOCK_A"

[network]
listen_addrs = ["/ip4/127.0.0.1/tcp/$P2P_A"]
bootstrap_nodes = ["$DEAD_BOOTSTRAP"]
max_peers = 32
peer_store_file = "peers.json"

[web]
enabled = true
listen_addr = "127.0.0.1:$WEB_A"
cors_origins = []
EOF

wait_http_ready() {
  local url="$1"
  local tries=60
  while (( tries > 0 )); do
    if curl -fsS "$url" >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.25
    tries=$((tries - 1))
  done
  echo "FAIL: timed out waiting for $url" >&2
  return 1
}

wait_peer_connected() {
  local sock="$1"
  local tries=60
  while (( tries > 0 )); do
    local cnt
    cnt="$("$SB_BIN" --socket "$sock" node status 2>/dev/null | awk '/^Connected Peers:/ {print $3}' || true)"
    if [[ "$cnt" =~ ^[0-9]+$ ]] && (( cnt >= 1 )); then
      return 0
    fi
    sleep 0.5
    tries=$((tries - 1))
  done
  echo "FAIL: timed out waiting for >= 1 connected peer on $sock" >&2
  return 1
}

echo "[1/6] Starting Node A (fallow) from empty cwd ($EMPTY_CWD) on P2P=$P2P_A WEB=$WEB_A ..."
"$SB_BIN" init --data-dir "$DIR_A" >/dev/null
(cd "$EMPTY_CWD" && exec "$SBD_BIN" --config "$CONF_A" --web >"$DIR_A/sbd.log" 2>&1) &
PID_A=$!
wait_http_ready "http://127.0.0.1:$WEB_A/api/v1/meta"

echo "[2/6] TC-V0101-E2E-01: Verifying empty-cwd embedded '/' landing & '/galaxy' routes ..."
python3 - "$WEB_A" <<'PY'
import sys, urllib.request, urllib.error

base = f"http://127.0.0.1:{sys.argv[1]}"

def fetch(path, method="GET"):
    req = urllib.request.Request(base + path, method=method)
    try:
        with urllib.request.urlopen(req, timeout=5) as r:
            return r.status, dict(r.headers.items()), r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, dict(e.headers.items()), e.read().decode("utf-8", "replace")

for html_path, marker in [("/", "landing-body"), ("/index.html", "/landing.js"), ("/galaxy", "orrery"), ("/galaxy.html", "/app.js")]:
    code, hdrs, body = fetch(html_path)
    assert code == 200, f"{html_path} expected 200, got {code}"
    cc = {k.lower(): v for k, v in hdrs.items()}.get("cache-control", "")
    assert "no-cache" in cc.lower(), f"{html_path} missing Cache-Control: no-cache (got {cc!r})"
    assert marker in body, f"{html_path} missing marker {marker!r}"

for asset in ["/landing.js", "/app.js", "/math.js", "/styles.css", "/favicon.svg"]:
    code, _, body = fetch(asset)
    assert code == 200 and len(body) > 0, f"{asset} failed: code={code} len={len(body)}"

code, _, _ = fetch("/galaxy", method="POST")
assert code == 405, f"POST /galaxy expected 405, got {code}"
print("PASS TC-V0101-E2E-01")
PY

echo "[3/6] TC-V0101-E2E-02: Starting entropy-provider Node P, running P2P genesis & fallow commit on Node A (#32 immediate online: true) ..."
NODE_A_PEER_ID="$("$SB_BIN" --socket "$SOCK_A" node status | awk '/^Peer ID:/ {print $3}')"
if [[ -z "$NODE_A_PEER_ID" ]]; then
  echo "FAIL: could not read Node A Peer ID from sb node status" >&2
  exit 1
fi

cat > "$CONF_P" <<EOF
[daemon]
data_dir = "$DIR_P"
log_level = "info"
pid_file = "$DIR_P/sbd.pid"

[node]
node_type = "fallow"

[api]
unix_socket = "$SOCK_P"

[network]
listen_addrs = []
relay_enabled = false
bootstrap_nodes = ["/ip4/127.0.0.1/tcp/$P2P_A/p2p/$NODE_A_PEER_ID"]
favored_peers = ["/ip4/127.0.0.1/tcp/$P2P_A/p2p/$NODE_A_PEER_ID"]
max_peers = 32
peer_store_file = "peers.json"

[web]
enabled = false
EOF

"$SB_BIN" init --data-dir "$DIR_P" >/dev/null
(cd "$EMPTY_CWD" && exec "$SBD_BIN" --config "$CONF_P" >"$DIR_P/sbd.log" 2>&1) &
PID_P=$!
wait_peer_connected "$SOCK_A"
sleep 2

"$SB_BIN" --socket "$SOCK_A" system generate --wait >/dev/null
CAND_ID="$("$SB_BIN" --socket "$SOCK_A" system candidates | awk '/^[0-9]+/ {print $1; exit}')"
if [[ -z "$CAND_ID" ]]; then
  echo "FAIL: no candidate ID found after sb system generate --wait" >&2
  exit 1
fi
"$SB_BIN" --socket "$SOCK_A" system keep "$CAND_ID" --name "VegaPrime" >/dev/null

# Capture non-empty Node A `sb system list` while Node A is alive (exercises sb/src/main.rs:713).
"$SB_BIN" --socket "$SOCK_A" system list >"$NODE_A_LIST_FILE" 2>&1

SYS_ID="$(python3 - "$WEB_A" <<'PY'
import json, sys, time, urllib.request

base = f"http://127.0.0.1:{sys.argv[1]}"
found = None
for _ in range(20):
    with urllib.request.urlopen(base + "/api/v1/galaxy", timeout=5) as r:
        data = json.loads(r.read().decode())
    for row in data.get("systems", []):
        if row.get("name") == "VegaPrime":
            found = row
            break
    if found is not None:
        break
    time.sleep(0.25)

assert found is not None, "VegaPrime not found in Node A /api/v1/galaxy"
assert found.get("online") is True, f"#32 FAIL: local system online expected True, got {found.get('online')!r}"
sid = found["system_id"]
with urllib.request.urlopen(f"{base}/api/v1/systems/{sid}", timeout=5) as r:
    detail = json.loads(r.read().decode())
liv = detail.get("liveness", {})
assert liv.get("online") is True, f"#32 FAIL: detail liveness.online expected True, got {liv!r}"
assert liv.get("probed") is True, f"#32 FAIL: detail liveness.probed expected True, got {liv!r}"
print(sid)
PY
)"
stop_pid "$PID_P"
PID_P=""
echo "PASS TC-V0101-E2E-02 (VegaPrime system_id=$SYS_ID)"

echo "[4/6] TC-V0101-E2E-03: Waiting 3s (>=2s) then starting Node B to verify #30 SyncCatalog catch-up ..."
sleep 3

cat > "$CONF_B" <<EOF
[daemon]
data_dir = "$DIR_B"
log_level = "info"
pid_file = "$DIR_B/sbd.pid"

[node]
node_type = "fallow"

[api]
unix_socket = "$SOCK_B"

[network]
listen_addrs = []
relay_enabled = false
bootstrap_nodes = ["/ip4/127.0.0.1/tcp/$P2P_A/p2p/$NODE_A_PEER_ID"]
favored_peers = ["/ip4/127.0.0.1/tcp/$P2P_A/p2p/$NODE_A_PEER_ID"]
max_peers = 32
peer_store_file = "peers.json"

[web]
enabled = true
listen_addr = "127.0.0.1:$WEB_B"
cors_origins = []
EOF

"$SB_BIN" init --data-dir "$DIR_B" >/dev/null
(cd "$EMPTY_CWD" && exec "$SBD_BIN" --config "$CONF_B" --web >"$DIR_B/sbd.log" 2>&1) &
PID_B=$!
wait_http_ready "http://127.0.0.1:$WEB_B/api/v1/meta"

python3 - "$WEB_B" "$SYS_ID" <<'PY'
import json, sys, time, urllib.request

base, sid = f"http://127.0.0.1:{sys.argv[1]}", sys.argv[2]
found = None
deadline = time.time() + 30.0
while time.time() < deadline:
    with urllib.request.urlopen(base + "/api/v1/galaxy", timeout=5) as r:
        data = json.loads(r.read().decode())
    for row in data.get("systems", []):
        if row.get("system_id") == sid:
            found = row
            break
    if found is not None:
        break
    time.sleep(0.5)

assert found is not None, f"#30 FAIL: Node B never synced {sid} via SyncCatalog"
assert "online" in found and found["online"] is None, (
    f"#33 FAIL: newly synced remote system expected online=None, got {found.get('online')!r}"
)
with urllib.request.urlopen(f"{base}/api/v1/systems/{sid}", timeout=5) as r:
    detail = json.loads(r.read().decode())
liv = detail.get("liveness", {})
assert liv.get("online") is None and liv.get("probed") is False, (
    f"#33 FAIL: expected unprobed detail liveness, got {liv!r}"
)
print("PASS TC-V0101-E2E-03 (SyncCatalog populated & initial online=null)")
PY

if grep -qi "rejecting galaxy announcement" "$DIR_A/sbd.log" "$DIR_P/sbd.log" "$DIR_B/sbd.log"; then
  echo "FAIL TC-V0101-E2E-03: found 'rejecting galaxy announcement' warning in daemon logs" >&2
  exit 1
fi

echo "[5/6] TC-V0101-E2E-04 & 05: Verifying 3s idle null stability, on-demand /clock true, Node A stop, and /clock false (200 OK) ..."
sleep 3

python3 - "$WEB_B" "$SYS_ID" <<'PY'
import json, sys, urllib.request

base, sid = f"http://127.0.0.1:{sys.argv[1]}", sys.argv[2]
with urllib.request.urlopen(base + "/api/v1/galaxy", timeout=5) as r:
    rows = json.loads(r.read().decode()).get("systems", [])
row = next((x for x in rows if x.get("system_id") == sid), None)
assert row is not None and row["online"] is None, f"#33 FAIL: idle system drifted from null: {row!r}"

with urllib.request.urlopen(f"{base}/api/v1/systems/{sid}/clock", timeout=10) as r:
    assert r.status == 200
    clk = json.loads(r.read().decode())
assert clk.get("online") is True, f"FAIL: expected /clock online=True while Node A up, got {clk!r}"

with urllib.request.urlopen(base + "/api/v1/galaxy", timeout=5) as r:
    rows = json.loads(r.read().decode()).get("systems", [])
row = next((x for x in rows if x.get("system_id") == sid), None)
assert row is not None and row["online"] is True, f"FAIL: /api/v1/galaxy did not update to online=True: {row!r}"
print("PASS TC-V0101-E2E-04 (idle null stable) & TC-V0101-E2E-05a (/clock null -> true)")
PY

stop_pid "$PID_A"
PID_A=""
sleep 6

python3 - "$WEB_B" "$SYS_ID" <<'PY'
import json, sys, urllib.request

base, sid = f"http://127.0.0.1:{sys.argv[1]}", sys.argv[2]
with urllib.request.urlopen(f"{base}/api/v1/systems/{sid}/clock", timeout=12) as r:
    assert r.status == 200, f"FAIL: expected HTTP 200 on offline /clock, got {r.status}"
    clk = json.loads(r.read().decode())
assert clk.get("online") is False, f"FAIL: expected /clock online=False after Node A stop, got {clk!r}"

with urllib.request.urlopen(base + "/api/v1/galaxy", timeout=5) as r:
    rows = json.loads(r.read().decode()).get("systems", [])
row = next((x for x in rows if x.get("system_id") == sid), None)
assert row is not None and row["online"] is False, f"FAIL: /api/v1/galaxy did not persist online=False: {row!r}"
print("PASS TC-V0101-E2E-05b (Node A stopped -> /clock 200 OK online=false)")
PY

echo "[6/6] TC-V0101-E2E-06: Verifying #31 live sb CLI hints (non-empty Node A list + empty Node B list/candidates + add) ..."
python3 - "$SB_BIN" "$SOCK_B" "$NODE_A_LIST_FILE" <<'PY'
import pathlib, re, subprocess, sys

sb_bin, sock_b, node_a_list_path = sys.argv[1], sys.argv[2], sys.argv[3]
legacy_pat = re.compile(r"\b" + "t" + "w" + r"\s+(system|node|init)\b", re.IGNORECASE)

node_a_list = pathlib.Path(node_a_list_path).read_text()
p_list = subprocess.run([sb_bin, "--socket", sock_b, "system", "list"], capture_output=True, text=True, check=True)
p_cand = subprocess.run([sb_bin, "--socket", sock_b, "system", "candidates"], capture_output=True, text=True, check=True)
p_add = subprocess.run([sb_bin, "system", "add", "LegacyCheck"], capture_output=True, text=True)

assert "VegaPrime" in node_a_list and "sb system show" in node_a_list, (
    f"#31 FAIL: expected non-empty Node A 'sb system show' hint (sb/src/main.rs:713), got: {node_a_list!r}"
)
assert "No systems found." in p_list.stdout, f"expected empty Node B list message, got: {p_list.stdout!r}"
assert "sb system generate" in (p_list.stdout + p_cand.stdout), (
    f"#31 FAIL: expected 'sb system generate' hint in empty Node B output, got: {p_cand.stdout!r}"
)
assert p_add.returncode != 0, "sb system add must exit non-zero"
assert "sb system add" in p_add.stderr and "sb system generate" in p_add.stderr, (
    f"expected 'sb system add' & 'sb system generate' hints, got: {p_add.stderr!r}"
)
for label, txt in [
    ("node-a-list", node_a_list),
    ("node-b-list", p_list.stdout + p_list.stderr),
    ("node-b-candidates", p_cand.stdout + p_cand.stderr),
    ("add", p_add.stdout + p_add.stderr),
]:
    m = legacy_pat.search(txt)
    assert m is None, f"#31 FAIL: legacy CLI hint {m.group(0)!r} found in {label}: {txt!r}"
print("PASS TC-V0101-E2E-06 (#31 live sb CLI hints clean across non-empty & empty paths)")
PY

echo "ALL STARBITRAGE v0.10.1 STAGING E2E CHECKS PASSED"
```
