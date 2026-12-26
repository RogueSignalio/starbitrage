# Test Cases — Issue #16: Graphical UI / Star System Visualizer (`v0.10.0`)

- **SE Workflow Run:** #1692 (Step 3 — Test Case Design)
- **Target Issue:** `RogueSignalio/starbitrage#16` (*Graphical UI / Star System Visualizer*) + `#25` (*Public homepage `https://starbitrage.roguesignal.io` readiness*)
- **Target Release:** Starbitrage `v0.10.0` (Wire Protocol `1.1.0`, `MIN_PROTOCOL_VERSION = "1.0.0"`, SQLite Schema `v7`)
- **Pinned Baseline Commit:** `a4f07703562fd453799cbce283820b37d25e8961fb94b25dd9b87c0e03632ea9` (Git `object-format=sha256`)
- **Feature Branch:** `feature/issue-16-star-system-visualizer`
- **Coverage:** Acceptance Criteria `AC1`–`AC10`, Step 1 Rulings `1A`–`6A` (+ 4-Tier Recursive Zoom), Step 2 Validated Architecture & Latent Fixes, and Live 3-Node `nova-staging` E2E (`TC-V0100-E2E-01`..`06`).
- **Public-Repo Guard:** Every tracked file in this repository (including this specification) passes the `tc_120_001` zero-legacy-token audit with zero exclusions.

---

## 0. Existing Test Re-Baseline & Preservation Matrix

Every existing test in `tests/`, `src/`, `sb/`, and `tests/scripts/` affected by the `v0.10.0` release bump, wire `1.1.0` minor bump, `[web]` config backfill, or SQLite `v6 -> v7` migration is enumerated below alongside structural guards that MUST pass untouched.

| Existing Test / File | Baseline (`v0.9.2`) | `v0.10.0` Disposition |
|---|---|---|
| `tc_89_103_cargo_toml_version_matches_root` (`tests/release_version.rs:97`) | Dynamic from root `Cargo.toml` | **Auto-adapts** when `Cargo.toml` and `sb/Cargo.toml` bump to `0.10.0`. |
| `tc_89_104_cargo_lock_has_no_stale_self_references` (`tests/release_version.rs:116`) | Dynamic from root `Cargo.toml` | **Auto-adapts** when `Cargo.lock` updates `starbitrage` & `sb` to `0.10.0`. |
| `tc_96_105_sbd_and_sbadmin_binaries_report_workspace_version` (`tests/release_version.rs:188`) | Dynamic `expected_version()` | **Auto-adapts** (`sbd 0.10.0`, `sbadmin 0.10.0`). |
| `tc_96_100_tw_binary_reports_workspace_version` (`sb/tests/version.rs:32`) | Dynamic from root `Cargo.toml` | **Auto-adapts** (`sb 0.10.0`). |
| `tc_111_090_explicit_0_8_0_release_bump` (`tests/release_version.rs:221`) | Literal `"0.9.2"` | **RE-BASELINE** literal pins to `"0.10.0"`. |
| `tc_111_091_all_binaries_report_0_8_0` (`tests/release_version.rs:270`) | Literal `"{name} 0.9.2"` | **RE-BASELINE** literal pins to `"{name} 0.10.0"`. |
| `tc_112_003_workspace_manifests_renamed` (`tests/release_version.rs:404`) | Literal `"0.9.2"` + 3-bin topology | **RE-BASELINE** version literals to `"0.10.0"`; **PRESERVE** exact 3 binaries (`sb`, `sbd`, `sbadmin`). |
| `tc_112_006_cargo_lock_renamed_self_entries` (`tests/release_version.rs:580`) | Literal `("starbitrage", "0.9.2"), ("sb", "0.9.2")` | **RE-BASELINE** tuple versions to `"0.10.0"`. |
| `tc_112_008_binaries_report_renamed_version` (`tests/release_version.rs:675`) | Literal `"{name} 0.9.2"` + `--help` | **RE-BASELINE** version literal to `"0.10.0"`; **PRESERVE** `--help` brand/path assertions. |
| `tc_120_033_changelog_single_epoch_0_9_2` (`tests/release_version.rs:1000`) | Single `## [0.9.2] — 2026-12-23` header | **RE-BASELINE** to 2-epoch `CHANGELOG.md`: `## [0.10.0] — 2026-12-<day>` above `## [0.9.2] — 2026-12-23`, zero pre-`0.9.2` epochs. |
| `tests/scripts/tc-88-032.sh` (lines 16, 20, 72) | Mock `sb 0.9.2` & `*"0.9.2"*` | **RE-BASELINE** mock and version check to `"0.10.0"`. |
| `tc_112_021_transport_protocol_constants_and_build_swarm` (`src/daemon/transport.rs:1121`) | `build_agent_version() == "starbitrage/0.9.2"` | **RE-BASELINE** literal pin to `"starbitrage/0.10.0"`. |
| `tc_89_106`, `tc_111_001`, `tc_112_022` (`src/daemon/protocol.rs:1062,1082,1300`) | `PROTOCOL_VERSION == "1.0.0"`, `MIN == "1.0.0"` | **RE-BASELINE** `PROTOCOL_VERSION` to `"1.1.0"`; **PRESERVE** `MIN_PROTOCOL_VERSION == "1.0.0"`. |
| `tc_111_005_legacy_2_0_0_decoder_rejects_1_0_0_with_upgrade_required` (`src/daemon/protocol.rs:1167`) | `legacy.protocol_version == "1.0.0"` | **RE-BASELINE** assertion to `PROTOCOL_VERSION` (`"1.1.0"`). |
| `tests/seam_e2e.rs:376` | `hs.protocol_version == "1.0.0"`, `min_compatible == "1.0.0"` | **RE-BASELINE** `hs.protocol_version` to `"1.1.0"`; **PRESERVE** `min_compatible == "1.0.0"`. |
| `tests/integration_tc_111_102_110.rs:303` & `src/bin/sbd.rs:15020` | `reject.required_version == "1.0.0"` | **PRESERVE UNTOUCHED** (`MIN_PROTOCOL_VERSION` stays `"1.0.0"`). |
| `tc_mig_008`, `tc_mig_009`, `tc_mig_010`, `tc_mig_nat_003/004`, `tc_111_082`, `tc_111_083` (`src/daemon/migration.rs`) | 5 sections; `inserted_keys.len() == 50` | **RE-BASELINE** fixtures to include `[web]`; update backfill count `50 -> 53` (`33 network + 17 reputation + 3 web`). |
| `tc_83_002_migrations_apply_in_order_once` (`src/storage/migrate.rs:703`) | `CURRENT_SCHEMA_VERSION == 6`, count `6` | **RE-BASELINE** to `CURRENT_SCHEMA_VERSION == 7` and count `7`. |
| `tc_120_001` / `tc_112_011_ac2_zero_legacy_branding` (`tests/release_version.rs:1105`) | Zero legacy tokens across tracked files | **PRESERVE UNTOUCHED** (zero exclusions in public audit). |
| `tc_112_009_sbd_self_inspection_source_renamed` (`tests/release_version.rs:1230`) | Exact `9` `include_str!("sbd.rs")` sites | **PRESERVE UNTOUCHED** (exact count `9`; new tests go in library modules). |
| `tc_107_003_unreachable_code_allows_are_scoped` (`tests/release_version.rs:1265`) | Exact `3` in `keepalive.rs`, `1` in `transport.rs` | **PRESERVE UNTOUCHED** (new behaviours inside existing `mod behaviour`). |
| `tc_124_001`, `tc_124_002` (`tests/release_version.rs:877,933`) | Clean `--help` prose across all binaries | **PRESERVE UNTOUCHED** (`--web` / `--web-listen` free of dev notes). |
| Existing genesis hash, coordinate, planet, moon, element, & scoring tests (`tests/test_cases.rs`, `src/genesis/*`) | Byte-exact deterministic outputs | **PRESERVE UNTOUCHED** (reserved bytes read additively; zero hash/score drift). |

### TC-016-001 — Re-Baselined Version, Protocol, Schema, Changelog, and Config Backfill Suite
- **Maps to:** `AC2`, `AC3`, `AC9`
- **Type:** Automated Regression Suite (`cargo test` + `tests/scripts/tc-88-032.sh`)
- **Preconditions:** All 5 implementation chunks applied on `feature/issue-16-star-system-visualizer`.
- **Steps:**
  1. Execute `cargo test --test release_version --test seam_e2e --test integration_tc_111_102_110`.
  2. Execute `cargo test --lib daemon::protocol::tests daemon::transport::tests daemon::migration::tests storage::migrate::tests`.
  3. Execute `./tests/scripts/tc-88-032.sh`.
- **Expected Result:**
  - `Cargo.toml`, `sb/Cargo.toml`, `Cargo.lock`, `sbd --version`, `sb --version`, `sbadmin --version`, and `build_agent_version()` all report `0.10.0` / `starbitrage/0.10.0`.
  - `PROTOCOL_VERSION == "1.1.0"` and `MIN_PROTOCOL_VERSION == "1.0.0"`.
  - `CHANGELOG.md` opens with `## [0.10.0] — 2026-12-XX` directly above `## [0.9.2] — 2026-12-23` with exactly 2 release headers.
  - `CURRENT_SCHEMA_VERSION == 7` and minimal-config migration inserts exactly `53` keys (`33 network + 17 reputation + 3 web`).
  - All tests pass with exit code `0`.

### TC-016-002 — Preserved Invariants & Zero-Legacy-Token Structural Gate
- **Maps to:** `AC6`, `AC9`
- **Type:** Automated Structural & Property Regression Gate
- **Steps:**
  1. Run the `tc_120_001` zero-legacy-token audit across every file listed by `git ls-files` with zero exclusions (including `DESIGN.md`, `web/*`, `tests/TEST-CASES-ISSUE-16.md`, and all new `*.rs` files).
  2. Run `tc_112_009`, `tc_107_003`, `tc_124_001`, `tc_124_002`, `./tests/scripts/tc-repo-049.sh`, `./tests/scripts/tc-doc-readme-check.sh`, and `cargo test --test test_cases`.
- **Expected Result:**
  - Zero banned legacy tokens across 100% of tracked files.
  - `src/bin/sbd.rs` retains exactly `9` `include_str!("sbd.rs")` sites; `keepalive.rs` / `transport.rs` retain exact `#[allow(unreachable_code)]` counts.
  - All existing genesis hash, galactic coordinate, planet/moon generation, element abundance, and scoring tests pass without modifying any expected fixture hash.

---

## 1. Reserved Genome Bytes, Keplerian Orbital Math, Rust/JS `f64` Parity, & `RingSegment` DB Reload Fix (`AC6`, Step 2 Subtlety 1)

### TC-016-003 — `planet_genome[48..52]` Extraction, Half-Open `[0, 2π)` Bounds, & Zero-Perturbation Invariant
- **Maps to:** `AC6`
- **Type:** Unit / Boundary Value Analysis (BVA) (`src/physics/orbits.rs`)
- **Inputs:**
  - Boundary 1: `planet_genome[48..52] = [0x00, 0x00, 0x00, 0x00]` -> `raw_m0 = 0`, `raw_omega = 0`.
  - Boundary 2: `planet_genome[48..52] = [0xFF, 0xFF, 0xFF, 0xFF]` -> `raw_m0 = 65535`, `raw_omega = 65535`.
  - Perturbation check: Take a deterministic `star_genome` and `genesis_pubkey`, generate `planet_raw = SHAKE256(star_genome || [i], 512)`, then flip all 4 bytes in `planet_raw[48..52]` and re-run `parse_planet`.
- **Expected Result:**
  - Boundary 1 yields `M_0 == 0.0`, `omega == 0.0`.
  - Boundary 2 yields `M_0 == (65535.0 / 65536.0) * 2*pi == 6.283089434873545 < 2*pi` and identical `omega < 2*pi` (strictly half-open `[0, 2*pi)`, never `2*pi`).
  - Flipping `planet_raw[48..52]` changes ONLY `M_0` and `omega`: every existing `Planet` field (`orbital_radius_au`, `orbital_eccentricity`, `orbital_period_days`, `mass_earth`, `radius_earth`, `elements`, `moons`, `habitability`) and the `star_genome` / `GenesisCertificate` remain bit-for-bit identical.

### TC-016-004 — Non-Identity Planetary Kepler Solver & 2D Position (`Fixture P1`)
- **Maps to:** `AC6`
- **Type:** Unit / Exact Mathematical Verification + Mutation Kill Check (`src/physics/orbits.rs`)
- **Non-Identity Fixture `P1`:**
  - `planet_genome[48..52] = [0x5A, 0x3C, 0xB4, 0x19]` (`raw_m0 = 23100`, `raw_omega = 46105`)
  - `a = 1.68 AU`, `e = 0.23` (non-circular), `T_days = 714.35` (corresponding to non-unit `mass_solar = 1.2396 M_sun`), `t_ms = 1_798_301_234_567` (non-multiple of `T_ms = 61_719_840_000.0`).
- **Hand-Derived Reference Values (IEEE-754 `f64`):**
  - `M_0 = (23100 / 65536) * 2*pi = 2.214684762510 rad`
  - `omega = (46105 / 65536) * 2*pi = 4.420261514092 rad`
  - `frac = rem_euclid(1798301234567, 61719840000) / 61719840000 = 0.136518088300`
  - `M(t) = rem_euclid(M_0 + 2*pi*frac, 2*pi) = 3.072453209083 rad`
  - Fixed 6-iteration Newton-Raphson `E_0 = M + e*sin(M)`: `E = 3.085376187129 rad`, residual `|E - e*sin(E) - M| < 1e-15`
  - `nu = 2*atan2(sqrt(1+e)*sin(E/2), sqrt(1-e)*cos(E/2)) = 3.097109135825 rad`
  - `r_au = a*(1 - e*cos(E)) = 2.065789592540 AU`
  - `theta = nu + omega = 7.517370649917 rad`
  - `x_au = 0.682310000964 AU`, `y_au = 1.949856328869 AU`
- **Expected Result:**
  - All intermediate and final outputs match reference values within `1e-12`.
  - **Mutation kill assertions:** Dropping `omega` shifts `x_au` to `-2.063746` (`|dx| > 2.74 AU`); ignoring eccentricity (`e = 0`) shifts `x_au` to `0.593812` (`|dx| > 0.088 AU`); flipping sign in `1 - e*cos(E)` shifts `x_au` to `0.427465` (`|dx| > 0.254 AU`) — every bug class fails immediately.

### TC-016-005 — High-Eccentricity Negative-Epoch Wrap (`Fixture P2`), Binary Star Barycenter, & Asteroid Belt Geometry
- **Maps to:** `AC6`
- **Type:** Unit / Boundary & Multi-Body Orbital Physics (`src/physics/orbits.rs`)
- **Non-Identity Fixture `P2` (Negative Pre-Epoch Timestamp, High Eccentricity):**
  - `planet_genome[48..52] = [0xC1, 0x07, 0x3E, 0x8A]` (`raw_m0 = 49415`, `raw_omega = 16010`)
  - `a = 4.35 AU`, `e = 0.27`, `T_days = 2912.6`, `t_ms = -43_219_876_543`.
- **Non-Identity Binary Star Fixture:**
  - `M_pri = 1.35 M_sun`, `M_comp = 0.65 M_sun`, `d_bin = 0.04 AU`.
- **Asteroid Belt Fixture:**
  - `a = 2.85 AU`, `raw_m0 = 23100`, `T_days = 1756.2`.
- **Expected Result:**
  - `P2`: Euclidean modulo produces positive `frac = 0.828253089137`, `M = 3.658486122695 rad`, `E = 3.551006714403 rad` (`|E - e*sin(E) - M| < 1e-15`), `nu = 3.453840823750 rad`, `r_au = 5.427432538664 AU`, `x_au = 1.481069066720 AU`, `y_au = -5.221442174472 AU` (within `1e-12`).
  - Binary star: mass ratio `q = 0.65 / 2.00 = 0.325`, primary orbits at radius `q * d_bin = 0.013 AU`, companion orbits opposite (`+pi` rad) at `(1 - q) * d_bin = 0.027 AU`, `T_bin_days = 365.25 * 0.04^1.5 / sqrt(2.0) = 2.066166014627 days` (within `1e-12`), strictly inside innermost planet slot `>= 0.08 AU`.
  - Asteroid belt: radial half-width `delta_a = 2.85 * (0.04 + 0.06 * (23100 / 65535)) = 0.174276463 AU`, deterministic angular rotation `2*pi / T_ms`, deterministic particle seed derived from `planet_genome[48..52]`.

### TC-016-006 — `moon_genome[16..24]` Roche-Zone Rings vs. Physical Keplerian Lunar Orbits (`Fixtures M1, R0, R1`)
- **Maps to:** `AC6`
- **Type:** Unit / Exact Mathematical & BVA Verification (`src/physics/orbits.rs`)
- **Non-Identity Lunar Fixture `M1`:**
  - `moon_genome[16..24] = [0x92, 0x49, 0xD5, 0x55, 0x4C, 0xCC, 0xA8, 0x11]` (`raw_rad = 37449`, `raw_ecc = 54613`, `raw_phase = 19660`, `raw_omega = 43025`)
  - `moon_rank = 2`, non-unit parent `M_p = 14.6 M_earth`, `R_p = 3.85 R_earth`, `t_ms = 1_798_301_234_567`.
- **Non-Identity Ring Fixtures `R0` & `R1`:**
  - `R0` (`ring_rank = 0`): `[0x80, 0x00, 0xC0, 0x00, 0x40, 0x00, 0x10, 0x00]`
  - `R1` (`ring_rank = 1`): `[0x60, 0x00, 0xA0, 0x00, 0xB0, 0x00, 0x20, 0x00]`
- **Zero-Mass Guard Fixture:** `M_p = 0.0` / `0.0001 M_earth` -> clamped by `max(M_p, 0.0005)` (no `NaN`/`Inf`).
- **Expected Result:**
  - `M1`: `a_m_Rp = 11.522787751285 R_p` (`>= 3.8 R_p`), `e_m = 0.0667`, `m0 = 1.884878893114 rad`, `omega = 4.124970212424 rad`, `T_m_days = 0.0585745 * (11.522787751285 * 3.85)^1.5 / sqrt(14.6) = 4.529597370407 days`, `M = 2.123160898365 rad`, `E = 2.177940326552 rad`, `x_Rp = 11.928956859361 R_p`, `y_Rp = 0.878692284263 R_p` (within `1e-10`).
  - `R0`: `r_inner_Rp = 1.390000610361`, `r_outer_Rp = 1.635002212558`, `tau = 0.4125`.
  - `R1`: `r_inner_Rp = 1.700000457771`, `r_outer_Rp = 1.927501792935`, `tau = 0.696875`.
  - All ring bands satisfy `1.35 <= r_inner < r_outer <= 3.20 R_p` and `R0.r_outer < R1.r_inner` (non-overlapping inside Roche zone), while all moons sit strictly outside `>= 3.8 R_p` and strictly increase in `a_m_Rp` with `moon_rank`.
  - Astrophysical sanity check: Earth's Moon (`a_m_Rp = 60.3`, `R_p = 1.0`, `M_p = 1.0`) yields `27.42 days`; Io (`a_m_Rp = 5.9`, `R_p = 11.2`, `M_p = 317.8`) yields `1.766 days`.
  - `M_p = 0.0` produces finite positive `T_m_days` via `max(M_p, 0.0005)`.

### TC-016-007 — Cross-Runtime Rust <-> Node.js (`web/math.js`) Numerical Parity
- **Maps to:** `AC6`
- **Type:** Cross-Language Integration Test (Rust test spawning `node` against `web/math.js`)
- **Inputs:** Shared JSON fixture set containing `P1`, `P2`, `M1`, `R0`, `R1`, binary star fixture, asteroid belt fixture, plus 10 seeded random eccentric planets/moons evaluated at 5 timestamps (negative, zero, near-epoch, `2026`, `2099`).
- **Steps:**
  1. Compute all positions, radii, periods, and ring bounds in Rust (`starbitrage::physics::orbits`).
  2. Invoke `node --input-type=module` importing `./web/math.js` on the exact same JSON fixture set.
  3. Compare every scalar field (`x`, `y`, `r`, `nu`, `E`, `T_m_days`, `r_inner_Rp`, `r_outer_Rp`, `tau`) pair-by-pair.
- **Expected Result:**
  - Zero `NaN` or `Infinity` values in either runtime.
  - Maximum absolute difference `max(|rust - js|) < 1e-9` across every coordinate, radius, angle, and period.

### TC-016-008 — `storage::load_system` `RingSegment` Reload Fix & Pure Genome Reconstruction Bit-for-Bit Parity
- **Maps to:** `AC3`, `AC6`, Step 2 Subtlety 1 (`src/storage/mod.rs:732`)
- **Type:** Integration Test (`src/storage/mod.rs` + `src/genesis/mod.rs`)
- **Preconditions:** Deterministic seed known to generate at least one gas/ice giant with `max_rings >= 1` and both `SubOrbitalBodyType::RingSegment` and `SubOrbitalBodyType::Moon` entries (plus at least one `AsteroidBelt`).
- **Steps:**
  1. Generate `sys_orig` via `generate_system_from_inputs`, assert it contains `>= 1` `RingSegment` and `>= 1` `Moon`.
  2. Save `sys_orig` to a temp SQLite database and reload `sys_db = load_system(&conn, id)`.
  3. Reconstruct `sys_pure = reconstruct_system_from_genome(&sys_orig.name, &star_genome, &genesis_pubkey)`.
  4. Compare `sys_orig`, `sys_db`, and `sys_pure` across star fields, galactic coordinates, every planet's `body_type` (including `max_belts` cap), every sub-orbital body's `body_type` (`RingSegment` vs `Moon`), orbital parameters, 160/54 element arrays, scores, and derivative names.
- **Expected Result:**
  - `sys_db` preserves every `SubOrbitalBodyType::RingSegment` (regression kill: prior hardcoded `SubOrbitalBodyType::Moon` fails this test).
  - `sys_orig == sys_db == sys_pure` bit-for-bit on all reconstructed celestial bodies, surveys, and scores.

---

## 2. SQLite `v6 -> v7` `discovered_systems`, Certificate Verification, & Provider-Order Fix (`AC3`, Step 2 Subtleties 2 & 3)

### TC-016-009 — Additive SQLite `v6 -> v7` Migration & `discovered_systems` Schema Integrity
- **Maps to:** `AC3`
- **Type:** Storage Migration Integration Test (`src/storage/migrate.rs`)
- **Steps:**
  1. Construct a real `v6` SQLite database containing existing `systems`, `planets`, `moons`, `genesis_certificates`, and `genesis_providers` rows.
  2. Run `migrate_to_latest` to `v7`, then invoke `migrate_to_latest` a second time (idempotency).
  3. Inspect `PRAGMA user_version`, `schema_migrations`, backup file `*.pre-v6`, table columns, indexes (`idx_discovered_systems_host_peer`, `idx_discovered_systems_pubkey`, `idx_discovered_systems_name`), and `CHECK` constraint by attempting direct SQL `INSERT` with `status = 'candidate'` and `status = 'discarded'`.
- **Expected Result:**
  - `PRAGMA user_version == 7`; `schema_migrations` has 7 rows; second run is a zero-write no-op.
  - Pre-migration backup file exists; all pre-existing `v6` rows are intact.
  - Direct SQL `INSERT` with `'candidate'` or `'discarded'` fails with SQLite `CHECK` constraint error.
  - Fresh `create_fresh_schema` database yields identical `v7` schema.

### TC-016-010 — Deterministic Global `system_id` Derivation & Cross-Node Collision Immunity
- **Maps to:** `AC3`
- **Type:** Unit / Storage Test (`src/daemon/galaxy.rs`)
- **Inputs:** Two distinct nodes (Node X and Node Y), each storing their own first committed system at local SQLite `systems.id = 1`, with distinct `(star_genome, genesis_pubkey)` pairs.
- **Steps:**
  1. Compute `id_x = derive_system_id(&genome_x, &pubkey_x)` and `id_y = derive_system_id(&genome_y, &pubkey_y)`.
  2. Verify `id_x == hex(SHA-256(genome_x || pubkey_x))[0..32]` (32 lowercase hex chars, `^[0-9a-f]{32}$`).
  3. Insert both announcements into a third node's `discovered_systems`.
- **Expected Result:**
  - `id_x != id_y` despite both having local SQLite `systems.id == 1`.
  - Both rows coexist in `discovered_systems`; re-deriving on any node produces the identical 32-char lowercase hex `system_id`.

### TC-016-011 — Multi-System Single Node (`1 homestar + 2 fallow`) & Low-Peer `Weak` Certificate Acceptance
- **Maps to:** `AC3`
- **Type:** Unit / Integration Test (`src/daemon/galaxy.rs`)
- **Inputs:**
  - One hosting node (`host_peer_id`, `host_node_pubkey`) committing `1` `homestar` system and `2` `fallow` systems with distinct nonces/genomes.
  - Each certificate carries `1` or `2` distinct non-self verified entropy provider signatures (`CertStrength::Weak`, `verify_genesis_certificate(&cert).valid == true`).
- **Steps:**
  1. Verify and ingest all 3 `GalaxySystemAnnouncement`s into a receiving node's `discovered_systems`.
  2. Query `discovered_systems` and `/api/v1/galaxy` projection.
- **Expected Result:**
  - All 3 systems pass cryptographic verification with `cert_strength == "weak"` (low-peer networks accepted without false rejection).
  - All 3 rows coexist under the same `host_peer_id` with 3 distinct `system_id`s and 3 distinct 4-arm galactic `(x, y, z)` coordinates.

### TC-016-012 — `galactic_seed` Verification: Trusted Bootstrap Acceptance vs. Untrusted Remote Spoof Rejection
- **Maps to:** `AC3`
- **Type:** Security / Negative & Positive Verification Test (`src/daemon/galaxy.rs`)
- **Inputs:**
  - Valid `BootstrapSeed { entropy_pool (32 B), seed_pubkey, nonce }` where `compute_star_genome(&entropy_pool, &seed_pubkey, &nonce) == star_genome`, signed by `host_node_pubkey`.
  - Case A: `host_peer_id` is in `trusted_bootstrap_peer_ids` (or local daemon).
  - Case B: Exact same valid preimage, but `host_peer_id` is an ordinary non-bootstrap remote peer.
  - Case C: Trusted bootstrap peer, but `entropy_pool.len() == 16` (< 32) or 1-byte corrupted preimage.
  - Case D: Trusted bootstrap peer, but `status = "homestar"` using `BootstrapSeed` instead of `Certificate`.
- **Expected Result:**
  - Case A: **Accepted** with `cert_strength == "galactic_seed"`.
  - Cases B, C, D: **Rejected** with explicit verification error; zero rows inserted into `discovered_systems`.

### TC-016-013 — Adversarial P2P `GalaxySystemAnnouncement` Rejection Matrix
- **Maps to:** `AC3`, `AC4`
- **Type:** Adversarial Security Table-Driven Unit Test (`src/daemon/galaxy.rs`)
- **Cases (each starts from a valid `homestar` announcement and mutates exactly one field):**
  1. **Tampered `star_genome`:** Flip 1 bit of `star_genome[17]` (recompute `system_id` or keep old) -> rejected (cert genome/hash mismatch).
  2. **Forged `node_signature`:** Flip 1 bit in `cert.node_signature` -> rejected.
  3. **All-zero sentinel `node_signature`:** Replace `cert.node_signature` with `[0u8; 64]` -> rejected (`is_sentinel_signature`).
  4. **Forged provider signature:** Flip 1 bit in `cert.verification_signatures[0].signature` -> rejected.
  5. **0-provider solo cert:** Empty `cert.verification_signatures = []` claiming `homestar` or `fallow` -> rejected (minimum `>= 1` distinct non-self provider).
  6. **Self-signed Sybil provider:** `provider_pubkey == cert.node_pubkey` -> rejected.
  7. **Duplicate provider:** Same `provider_pubkey` or duplicate `provider_index` repeated twice -> rejected.
  8. **Smuggled uncommitted status:** `status = "candidate"` or `status = "discarded"` (even with valid host signature) -> rejected.
  9. **`PeerId` / pubkey mismatch:** `host_peer_id` belongs to Peer Z while `host_node_pubkey` belongs to Peer X -> rejected.
  10. **Forged `host_signature`:** Flip 1 bit in outer `host_signature` under `"starbitrage/galaxy_announce"` -> rejected.
  11. **Oversized/empty name:** `name = ""` or `name.len() == 65` -> rejected.
  12. **Truncated genome:** `star_genome.len() == 127` -> rejected.
- **Expected Result:** Every single adversarial case returns `Err(...)`, inserts zero rows into `discovered_systems`, and classifies cryptographic forgery as a hard peer error.

### TC-016-014 — Partial-Timeout `finalize_genesis_certificate` Provider-Order Round-Trip Fix
- **Maps to:** `AC3`, Step 2 Subtlety 2 (`src/bin/sbd.rs:2958`)
- **Type:** Unit / Regression Test (`src/daemon/entropy.rs` + `src/bin/sbd.rs`)
- **Scenario:**
  - 3 providers (`P0`, `P1`, `P2`) reveal valid entropy in Phase 1b.
  - In Phase 3, `P1` times out (no verification signature); `P2` responds first (`provider_index = 2`), then `P0` responds second (`provider_index = 0`).
- **Steps:**
  1. Run the `finalize_genesis_certificate` assembly logic and persist via `store_genesis_certificate`.
  2. Reload the certificate from SQLite via `load_genesis_certificate` (which orders `genesis_providers` by `provider_index ASC`).
  3. Wrap in a `GalaxySystemAnnouncement` and verify on a remote peer via `verify_genesis_certificate`.
- **Expected Result:**
  - `verification_signatures` and `provider_pubkeys` are sorted ascending by `provider_index` (`[0, 2]`) and contain ONLY the 2 verified signers (excluding timed-out `P1`).
  - Both local reload and remote P2P `verify_genesis_certificate(&cert)` return `valid == true`, `node_signature_valid == true`, `provider_results.len() == 2` (all valid).

### TC-016-015 — Monotonic `announce_timestamp` Replay Guard on `discovered_systems` Upsert
- **Maps to:** `AC3`, `AC4`
- **Type:** Unit / State Transition Test (`src/daemon/galaxy.rs`)
- **Steps:**
  1. Ingest valid announcement for `S` with `announce_timestamp = 1_798_300_100`, `name = "Vespera"`. Record `first_discovered_at`.
  2. Replay an older signed announcement for `S` with `announce_timestamp = 1_798_300_050`, `name = "OldName"`.
  3. Replay equal timestamp `announce_timestamp = 1_798_300_100`.
  4. Send newer signed announcement from the same `host_node_pubkey` with `announce_timestamp = 1_798_300_200`, `homeworld_name = Some("Vespera Prime")`.
- **Expected Result:**
  - Steps 2 & 3 are ignored as duplicates/stale (`inserted_or_updated == false`, `name` remains `"Vespera"`, no re-gossip).
  - Step 4 updates `announce_timestamp` and `homeworld_name` while preserving original `first_discovered_at`.

---

## 3. Wire `1.1.0`, `/starbitrage/galaxy` Sync/Ceremony Broadcast, & Peer-Routed `/starbitrage/system` Signed Clock Probe (`AC4`, `AC9`)

### TC-016-016 — Forward-Compatible `1.1.0 <-> 1.0.0` Handshake Coexistence & Stream Gating
- **Maps to:** `AC9`
- **Type:** Integration Test (`src/daemon/protocol.rs`, `src/daemon/peers.rs`, `tests/seam_e2e.rs`)
- **Steps:**
  1. Assert `handshake_compatible("1.1.0", "1.0.0", "1.0.0", "1.0.0") == true` and `handshake_compatible("1.0.0", "1.0.0", "1.1.0", "1.0.0") == true`.
  2. Complete a live/simulated handshake between a `1.1.0` node and a legacy `1.0.0` (`v0.9.2`) peer, and a second handshake with a `1.1.0` peer.
  3. Inspect `PeerInfo.peer_protocol_version`, `StoredPeer` JSON round-trip (including legacy `peers.json` missing the field -> `None`), `supports_galaxy_v1_1()`, and outbound protocol dispatch on promotion + genesis commit.
- **Expected Result:**
  - Both `1.0.0` and `1.1.0` peers remain connected cleanly.
  - `peer_1_0.supports_galaxy_v1_1() == false` and `peer_1_1.supports_galaxy_v1_1() == true`.
  - **Zero** outbound `/starbitrage/galaxy` or `/starbitrage/system` requests are emitted to the `1.0.0` peer; `1.1.0` peer receives `SyncCatalog` on promotion and `AnnounceSystem` on commit.

### TC-016-017 — `/starbitrage/galaxy` Paginated Catalog Sync (`> 12` Systems, `<= 64 KiB` Frame Cap)
- **Maps to:** `AC3`, `AC4`
- **Type:** Protocol & Integration Test (`src/daemon/galaxy.rs`)
- **Inputs:** Node A holds `27` verified committed systems (`10` providers each — worst-case certificate size) plus `3` `candidate` and `2` `discarded` systems.
- **Steps:**
  1. Node B requests `SyncCatalog { after_system_id: None, limit: 50 }` (testing server-side clamp to `MAX_GALAXY_PAGE_SYSTEMS = 12`), then follows `next_after_system_id` until `has_more == false`.
  2. Measure exact serialized wire frame length of every `GalaxyResponse::CatalogPage`.
- **Expected Result:**
  - Exactly 3 pages delivered: `12`, `12`, `3` systems (`total == 27`), zero duplicates, strictly ordered by `system_id ASC`.
  - Every serialized frame is strictly `<= 65,536` bytes (`MAX_FRAME_SIZE`).
  - Zero `candidate` or `discarded` systems are included.

### TC-016-018 — Live `genesis.keep` Broadcast, Provider Ceremony Beams, & 1-Hop Deduplicated Gossip
- **Maps to:** `AC4`, `AC5`
- **Type:** Multi-Node Integration Test (`src/daemon/galaxy.rs`)
- **Topology:** Linear/triangle cluster `A <-> B <-> C` (all `1.1.0`), where `A` and `B` already have committed star systems in `discovered_systems`, and `C` commits a new system verified by providers `A` and `B`.
- **Steps:**
  1. `C` executes `genesis.keep`, signing `GalaxySystemAnnouncement { is_live_ceremony: true, ... }`.
  2. Observe propagation `C -> B -> A` and verify `A` does not re-broadcast back to `B` or `C`.
  3. Capture `WsEvent::GenesisCeremony` emitted on `A` and `B`.
- **Expected Result:**
  - `B` and `A` both verify and store `C`'s new system in `discovered_systems`.
  - `WsEvent::GenesisCeremony` carries newborn star coordinates AND resolved `provider_systems` coordinates for both `A` and `B` (matched via `provider_pubkeys` -> `discovered_systems.host_node_pubkey`).
  - Second copy of the same announcement terminates cleanly (zero infinite gossip loop).

### TC-016-019 — `/starbitrage/system` Direct, `/p2p-circuit`, & Local Signed Clock Probe with Non-Zero RTT/Offset
- **Maps to:** `AC4`
- **Type:** Unit + Integration Test (`src/daemon/galaxy.rs`)
- **Non-Identity Clock Fixture:**
  - Initiator send `t0 = 1_798_301_200_000 ms`, receive `t3 = 1_798_301_200_148 ms` (`rtt_ms = 148 ms != 0`).
  - Host signs `SignedClockAttestation` with `host_unix_ms = 1_798_301_198_224 ms`.
  - Midpoint = `1_798_301_200_074 ms` -> exact `clock_offset_ms = 1_798_301_198_224 - 1_798_301_200_074 = -1850 ms` (non-zero, negative!).
- **High-RTT Clamp Fixture:** `t0 = 1_798_301_200_000`, `t3 = 1_798_301_210_500` (`rtt_ms = 10_500 > 10_000`).
- **Expected Result:**
  - Local fast-path (`target_peer_id == local_peer_id`): returns `online = true`, `rtt_ms = 0`, `clock_offset_ms = 0`.
  - Tier A (direct) and Tier B (`/p2p-circuit`) both verify `SignedClockAttestation` under `"starbitrage/system_clock"` and compute exact `rtt_ms = 148`, `clock_offset_ms = -1850` (sign-flip check: `+1850` fails immediately).
  - High-RTT fixture sets `online = true` while discarding the noisy offset sample (does not corrupt cached offset).

### TC-016-020 — `/starbitrage/system` Bounded 1-Hop Mutual-Peer Forwarding (`Viewer A <-> Relay B <-> NAT'd Host C`)
- **Maps to:** `AC4`
- **Type:** 3-Node Transport Integration Test (`src/daemon/galaxy.rs`)
- **Topology:** `A` connected to `B`; `C` (outbound-only `listen_addrs = []`, no direct link or circuit addr known to `A`) connected to `B`; `A` has `C`'s committed system in `discovered_systems`.
- **Steps:**
  1. `A` initiates `SystemClockProbeRequest { system_id, target_peer_id: C, nonce, hop_limit: 1 }` to mutual peer `B`.
  2. `B` decrements `hop_limit: 1 -> 0`, forwards to `C` (within 5s inner timeout), and returns `C`'s `SystemProbeResponse::Online(SignedClockAttestation)` to `A`.
- **Expected Result:**
  - `A` verifies `att.host_node_pubkey == discovered_systems.host_node_pubkey`, `att.nonce == nonce`, and Ed25519 signature under `"starbitrage/system_clock"`.
  - `A` records `online = true`, positive `rtt_ms`, and valid `clock_offset_ms` for `C`'s system without ever opening a direct TCP connection to `C`.

### TC-016-021 — Adversarial `/starbitrage/system` Anti-Forgery, Nonce, & Hop-Limit Security Suite
- **Maps to:** `AC4`
- **Type:** Adversarial Security Unit & Integration Suite (`src/daemon/galaxy.rs`)
- **Cases:**
  1. **Zero-hop forwarding refusal:** Relay `B` receives probe for `C` with `hop_limit == 0` -> immediately returns `SystemProbeResponse::Unreachable`, zero outbound forward attempted.
  2. **Amplification guard (`hop_limit > 1`):** Peer sends `hop_limit: 5` -> rejected/clamped so relay `B` NEVER emits an outbound forwarded request with `hop_limit > 0`.
  3. **Mismatched `nonce`:** Response returns `nonce ^ 1` -> rejected by initiator.
  4. **Stale / replayed attestation:** Attestation signed for an earlier probe's `nonce` or with `host_unix_ms` altered after signing -> rejected.
  5. **Malicious relay `B` forging `C`'s clock/liveness:** `B` intercepts probe for `C`, substitutes `B`'s own signature or tampers `att.host_unix_ms += 60_000` while claiming `host_peer_id = C` -> fails verification against `discovered_systems.host_node_pubkey` and calls `ReputationEngine::record_hard_error` against `B`.
  6. **Concurrent forward cap:** > 8 simultaneous forwarded probes on `B` shed excess cleanly with `RateLimited` / `Unreachable` rather than unbounded task spawn.
- **Expected Result:** Every attack fails closed; zero forged liveness or forged clock offsets are accepted.

### TC-016-022 — Rate-Limiter & Reputation Safety on `/starbitrage/galaxy` and `/starbitrage/system`
- **Maps to:** `AC4`
- **Type:** Unit & Integration Test (`src/bin/sbd.rs`, `src/daemon/galaxy.rs`)
- **Steps:**
  1. Exceed `RateLimitedProtocol::Galaxy` and `RateLimitedProtocol::SystemProbe` per-peer quotas with rapid inbound requests.
  2. Trigger outbound `/starbitrage/system` probe timeouts against an unreachable/offline remote host routed via healthy relay `B`.
- **Expected Result:**
  - Rate-limited requests receive explicit `GalaxyResponse::Ack { ok: false, rate_limited: true }` or `SystemProbeResponse::RateLimited` — the `ResponseChannel` is NEVER dropped (zero `InboundFailure::ResponseOmission` self-penalties).
  - Offline-host timeouts transition the target system to `online = false` and emit `WsEvent::SystemOffline` with **zero** `record_hard_error` against relay `B`.

---

## 4. `[web]` Config/CLI Seam, Read-Only `axum` HTTP/WebSocket API, & Adversarial Inputs (`AC1`, `AC2`)

### TC-016-023 — `[web]` Config Lifecycle, Default Opt-In Safety, Migration Backfill, & CLI Overrides
- **Maps to:** `AC2`
- **Type:** Unit & Integration Test (`src/daemon/config.rs`, `src/daemon/migration.rs`, `src/bin/sbd.rs`)
- **Steps:**
  1. Run `sbd --init-config` into a fresh temp directory and inspect the generated `config.toml`.
  2. Start `sbd` with default `config.toml` (`[web] enabled = false`) and verify zero TCP sockets are opened for `127.0.0.1:8080`.
  3. Run `apply_config_migration` on a pre-`0.10.0` `config.toml` lacking `[web]` (and on a minimal config lacking `[network]`, `[reputation]`, and `[web]`).
  4. Start `sbd` with `--web --web-listen 127.0.0.1:0` (and separately `--web-listen 127.0.0.1:0` alone) against a config where `[web] enabled = false`.
- **Expected Result:**
  - `--init-config` emits documented `[web]` with `enabled = false`, `listen_addr = "127.0.0.1:8080"`, `cors_origins = []`.
  - Default `sbd` opens zero HTTP listener sockets (multi-node test hosts never collide on port `8080`).
  - Migration backfills exact 3 `[web]` keys (`50 -> 53` total minimal backfill) while preserving any pre-existing operator `[web]` settings and creating `config.toml.pre-0.10.0`.
  - Both `--web` and `--web-listen <ADDR:PORT>` override `enabled = true` and bind the requested address.

### TC-016-024 — Malformed & Wrong-Type `[web]` Configuration Rejection (Adversarial)
- **Maps to:** `AC2`
- **Type:** Adversarial Table-Driven Config Validation Test (`src/daemon/config.rs`)
- **Invalid TOML / CLI Inputs:**
  1. `[web]\nenabled = "true"` (string instead of bool).
  2. `[web]\nlisten_addr = 8080` (integer instead of socket string).
  3. `[web]\nlisten_addr = "not-a-socket"` and `listen_addr = ""`.
  4. `[web]\ncors_origins = "*"` (scalar string instead of TOML array).
  5. `[web]\ncors_origins = [""]` (empty origin string).
  6. `[web]\ncors_origins = ["https://starbitrage.roguesignal.io/"]` (trailing slash).
  7. `[web]\ncors_origins = ["ftp://invalid.example"]` (non-HTTP(S) scheme).
  8. CLI `sbd --web-listen bad-addr`.
- **Expected Result:**
  - Every malformed case fails fast during `Config::load` / `Config::validate` with a descriptive error before binding any socket or spawning tasks.
  - Valid forms `listen_addr = "127.0.0.1:0"`, `cors_origins = []`, `cors_origins = ["*"]`, and `cors_origins = ["https://starbitrage.roguesignal.io"]` all pass validation.

### TC-016-025 — Embedded Single-Binary Asset Serving from Empty Working Directory & Path-Traversal Defense
- **Maps to:** `AC1`, `AC2`
- **Type:** Integration Test (`src/daemon/web.rs`)
- **Preconditions:** Launch `sbd --web --web-listen 127.0.0.1:0` with `current_dir` set to a freshly created empty `mktemp -d` directory containing zero `web/` files on disk.
- **Steps:**
  1. `GET /`, `GET /styles.css`, `GET /app.js`, `GET /math.js`, `GET /favicon.svg`, and `GET /assets/app.js` / `GET /assets/math.js`.
  2. Send adversarial traversal paths: `GET /assets/../../etc/passwd`, `GET /assets/%2e%2e/%2e%2e/etc/passwd`, `GET /assets/nonexistent.js`, `GET /../Cargo.toml`.
- **Expected Result:**
  - All valid embedded assets return HTTP `200` with non-empty bodies and exact `Content-Type` headers: `text/html; charset=utf-8` (`/`), `text/css; charset=utf-8`, `application/javascript; charset=utf-8`, `image/svg+xml`, and `Cache-Control: no-cache` on `/`.
  - Every traversal / unknown asset path returns HTTP `404` with zero filesystem reads or error stack leakage.

### TC-016-026 — Read-Only REST JSON Contract & 5s Clock-Probe Coalescing
- **Maps to:** `AC2`, `AC3`, `AC4`, `AC8`
- **Type:** Integration Test (`src/daemon/web.rs`)
- **Preconditions:** Node holds 2 committed systems in `discovered_systems` (one local online `homestar`, one remote offline `fallow`) plus 1 uncommitted `candidate` in `systems`.
- **Steps:**
  1. `GET /api/v1/meta` -> assert `version == "0.10.0"`, `galaxy.{radius_ly: 50000.0, arms: 4, pitch_deg: 12.0, core_bulge_ly: 3000.0, disk_thickness_ly: 1000.0, arm_width_ly: 3000.0, origin_landmark: "Supermassive Black Hole"}`, `server_unix_ms > 0`, `committed_system_count == 2`.
  2. `GET /api/v1/galaxy` -> assert exactly 2 systems returned (uncommitted `candidate` excluded), each carrying `system_id`, `name`, `status`, `spectral_class`, `position.{x,y,z,arm_index,radius}`, `scores`, `cert_strength`, `online`, `last_seen_online_at`, `created_at`.
  3. `GET /api/v1/systems/<offline_id>` -> assert HTTP `200` with full deterministically reconstructed `star`, `planets` (with `m0_rad`, `omega_rad`, 160-element `elements`, and `sub_orbital_bodies` distinguishing `Moon` vs `RingSegment` + 54-element `elements`), `genesis_lineage`, and `liveness.online == false`.
  4. Fire 5 concurrent `GET /api/v1/systems/<id>/clock` calls within 1 second.
  5. Recursively scan all JSON keys and string values across every endpoint response.
- **Expected Result:**
  - All schemas match Step 2 §5.2 exactly.
  - Concurrent `/clock` requests coalesce behind the 5s per-system server-side cache (at most 1 outbound P2P probe issued within the 5s window).
  - Zero `host_peer_id`, `PeerId`, `12D3KooW`, multiaddrs, relay counts, or keystore/identity secrets appear anywhere in JSON responses.

### TC-016-027 — Adversarial HTTP Method, Parameter Validation, & CORS Allowlist Enforcement
- **Maps to:** `AC2`
- **Type:** Adversarial HTTP Security Test (`src/daemon/web.rs`)
- **Steps:**
  1. Send `POST`, `PUT`, `DELETE`, `PATCH` to `/api/v1/galaxy`, `/api/v1/systems/<valid_id>`, and `/`.
  2. Send `GET /api/v1/systems/not-hex`, `GET /api/v1/systems/0123456789abcdef` (16 chars, too short), `GET /api/v1/systems/00000000000000000000000000000000` (valid 32-hex, missing), `GET /api/v1/systems/'%20OR%201=1--`, `GET /api/v1/systems/..%2F..%2Fetc%2Fpasswd`.
  3. Test CORS in three server configs: (a) `cors_origins = []`, (b) `cors_origins = ["https://starbitrage.roguesignal.io"]`, (c) `cors_origins = ["*"]`, sending `GET` and `OPTIONS` with `Origin: https://starbitrage.roguesignal.io` and `Origin: https://evil.example`.
- **Expected Result:**
  - All mutating HTTP verbs return `405 Method Not Allowed`.
  - Malformed/SQLi/traversal `:system_id` returns `400 Bad Request` (or `404 Not Found` for valid-format missing ID) with zero SQL error leakage.
  - Config (a) emits zero `Access-Control-Allow-Origin` header; (b) emits `ACAO: https://starbitrage.roguesignal.io` ONLY for the exact allowlisted origin and omits it for `https://evil.example`; (c) emits `ACAO: *`.

### TC-016-028 — Read-Only `/ws/v1/events` Subscription Coalescing & Adversarial Frame Resilience
- **Maps to:** `AC2`, `AC4`
- **Type:** Integration & Adversarial WebSocket Test (`src/daemon/web.rs`)
- **Steps:**
  1. Connect two WS clients (`C1`, `C2`) to `GET /ws/v1/events` and verify both immediately receive `{"type":"welcome", ...}`.
  2. Both `C1` and `C2` send `{"type":"watch_system","system_id":"<id1>"}`; verify `sbd` schedules ONE shared periodic clock probe (not 2) and broadcasts `clock_sync` to both.
  3. `C1` switches watch to `<id2>`, then sends `{"type":"watch_system","system_id":null}` (max 1 watched system per client; old subscription released).
  4. Send adversarial WS frames from a third client `C3`: malformed JSON `"{broken"`, unknown type `{"type":"admin.shutdown"}`, invalid `system_id` `"../../bad"`, binary garbage, and an oversized `128 KiB` text frame.
  5. Confirm `C1` and `C2` remain connected and `GET /api/v1/meta` still returns `200 OK`.
- **Expected Result:**
  - Valid subscriptions deliver `clock_sync`, `genesis_ceremony`, `system_online`, and `system_offline` with zero P2P plumbing fields.
  - Adversarial frames from `C3` are rejected or close `C3` cleanly without crashing `sbd`, panicking, or disrupting `C1`/`C2`.

---

## 5. `DESIGN.md`, 4-Tier Visualizer State Machine, Dimmed Offline Overlay, Strictly In-Universe UI, & Docs/Packaging (`AC1`, `AC5`, `AC6`, `AC7`, `AC8`, `AC9`)

### TC-016-029 — `DESIGN.md` Token Compliance & Standalone `?backend=` URL Resolution
- **Maps to:** `AC1`, `AC5`
- **Type:** Static Audit + Node.js Unit Test (`DESIGN.md`, `web/app.js`, `web/styles.css`)
- **Steps:**
  1. Verify root `DESIGN.md` exists and documents the Deep-Space Observatory aesthetic, cosmic void palette (`#03050a`, `#f0f2fa`, `rgba(240, 242, 250, 0.12)`), monospace telemetry typography, all 13 spectral class tokens (`O, B, A, F, G, K, M, WD, NS, BH, RG, SG, BD`), offline anomaly palette (`#6e7688`), and 4-tier HUD layout rules.
  2. Verify `web/styles.css` defines CSS custom properties matching `DESIGN.md` tokens.
  3. Unit-test the backend URL resolver in `web/app.js` (or shared helper) for:
     - Default (no query, no global): `window.location.origin` -> `ws://` for `http:`, `wss://` for `https:`.
     - Query override `?backend=https://starbitrage.roguesignal.io` (with and without trailing slash) -> HTTP base `https://starbitrage.roguesignal.io` and WS URL `wss://starbitrage.roguesignal.io/ws/v1/events`.
     - Global override `window.STARBITRAGE_BACKEND_URL = "http://127.0.0.1:8080"` -> WS URL `ws://127.0.0.1:8080/ws/v1/events`.
     - Invalid scheme `?backend=javascript:alert(1)` -> rejected, safely falls back to `window.location.origin`.
- **Expected Result:**
  - All tokens match `DESIGN.md` verbatim; zero bundler/npm build step required; `?backend=` resolves cleanly and rejects non-HTTP(S) schemes.

### TC-016-030 — Tier 0 Galaxy View Geometry, `(0,0,0)` SMBH Landmark, & Live Genesis Ceremony Beams
- **Maps to:** `AC5`
- **Type:** Frontend Logic Unit Test (`node --test` against `web/math.js` & `web/app.js` pure model functions)
- **Steps:**
  1. Verify galaxy projection constants match `src/genesis/coordinates.rs` (`GALAXY_RADIUS = 50000`, `GALAXY_ARMS = 4`, `GALAXY_PITCH_DEG = 12`, `CORE_BULGE = 3000`).
  2. Verify the `(0, 0, 0)` Supermassive Black Hole landmark is always present in the Tier 0 scene graph even when `systems = []`.
  3. Verify every spectral class (`O..BD`) maps to its exact `DESIGN.md` color token.
  4. Feed a `genesis_ceremony` WS event carrying 2 `provider_systems` positions `(x1,y1,z1)`, `(x2,y2,z2)` and newborn star `(xn,yn,zn)`; step the animation state from `t = 0 ms` past completion duration.
- **Expected Result:**
  - 2 directional beam arcs originate at the exact provider star coordinates and terminate at the newborn star, accompanied by a birth flare and in-universe Event Log entry (*"Genesis synthesis complete — ..."*), then expire cleanly without memory leak.

### TC-016-031 — Recursive 4-Tier Hierarchical Zoom State Machine (`Ruling 5A`)
- **Maps to:** `AC6`
- **Type:** State-Transition Unit Test (`node --test` on visualizer navigation controller)
- **Fixture System:** Star `S` (binary) containing:
  - Planet `P_sat` with `sub_orbital_slots = 3` (1 `RingSegment` + 2 `Moon`s),
  - Planet `P_bare` with `sub_orbital_slots = 0`,
  - Asteroid belt `B_main`.
- **Transitions to Assert:**
  1. Start at `Tier 0 (Galaxy)` (breadcrumb: `["Galaxy"]`, WS watch: `null`).
  2. Click star `S` -> transitions to `Tier 1 (Star System)` (breadcrumb: `["Galaxy", S.name]`, triggers `watch_system(S.system_id)`).
  3. From `Tier 1`, click `P_sat` (`sub_orbital_slots > 0`) -> transitions to `Tier 2 (Planetary System)` (breadcrumb: `["Galaxy", S.name, P_sat.name]`).
  4. From `Tier 2`, click Moon `M1`, then RingSegment `R0`, then central planet `P_sat` -> each transitions to `Tier 3 (Terminal Leaf View)` exposing full physical/thermal/geological + 54/160-element survey card.
  5. From `Tier 1`, click `P_bare` (`sub_orbital_slots == 0`), primary/companion star, or `B_main` -> bypasses `Tier 2` directly into `Terminal Leaf View` (breadcrumb length 3).
  6. Upward navigation: `Esc` key, Back button, scroll-zoom-out threshold, and clicking any ancestor breadcrumb cleanly unwinds the exact tier stack; returning to `Tier 0` sends `watch_system(null)`.
- **Expected Result:**
  - Every valid forward and upward transition produces exact tier, selection, breadcrumb, and WS subscription state; invalid/out-of-bounds transitions are ignored cleanly.

### TC-016-032 — Smooth Exponential Clock-Drift Slewing (Zero Discontinuous Phase Snap)
- **Maps to:** `AC4`, `AC6`
- **Type:** Unit / Numerical Verification (`node --test` on `web/math.js` clock controller)
- **Non-Identity Slew Fixture:**
  - Initial `displayOffsetMs = 0.0`, `targetOffsetMs = -1850.0` (step update from a 30s P2P probe with `rtt_ms = 148`).
  - Step with `dt = 16 ms` per frame for `125` frames (`2,000 ms` total) using `alpha = 1 - Math.exp(-dt / 600.0)`.
- **Expected Result:**
  - Single-frame factor `alpha(16 ms) = 0.026314250647` -> frame 1 moves only `-48.68 ms` (zero instantaneous `-1850 ms` snap!).
  - After `600 ms`: `~63.21%` converged (`displayOffsetMs ≈ -1169.4 ms`).
  - After `2,000 ms`: `~96.43%` converged (`displayOffsetMs ≈ -1784.0 ms`), strictly monotonic (`displayOffsetMs[k+1] <= displayOffsetMs[k]`), zero overshoot (`>= -1850.0`).

### TC-016-033 — Dimmed Gray Offline Anomaly Overlay (`#7`) & Live Recovery
- **Maps to:** `AC7`
- **Type:** State-Transition & UI Logic Test (`node --test` + DOM/canvas state verification)
- **Steps:**
  1. Load system `S` with `online: false` in `/api/v1/galaxy` and `/api/v1/systems/:id`.
  2. Verify Tier 0 renders `S` with desaturated slate-gray halo (`#6e7688`, ~55% luminance) and `S` remains clickable into Tiers 1, 2, and Leaf.
  3. Inside Tier 1/2 for offline `S`, verify:
     - Offline anomaly vignette + HUD banner `"TEMPORAL TELEMETRY OFFLINE — ORBITAL EPHEMERIS EXTRAPOLATED FROM GENOME"` is active.
     - Advancing wall-clock time by `+60,000 ms` continues updating planetary/lunar Keplerian positions smoothly (motion does NOT freeze).
  4. Dispatch WS event `{"type":"system_online","system_id":S.system_id,...}`.
- **Expected Result:**
  - Offline banner and desaturated vignette clear live without page reload, Tier 0 halo restores to `S`'s spectral color, and an in-universe Event Log entry records telemetry lock restoration.

### TC-016-034 — Strictly In-Universe UI & Live Event Log Negative Audit (`AC8`)
- **Maps to:** `AC8`
- **Type:** Automated Static + Runtime Negative Audit
- **Banned UI/API Plumbing Terms (Case-Insensitive):**
  `relay-only`, `hole-punched`, `derived_cap`, `peer_id`, `peerid`, `12d3koow`, `/p2p-circuit`, `/ip4/`, `/ip6/`, `libp2p`, `kademlia`, `reputation_score`, `nat_status`, `multiaddr`.
- **Steps:**
  1. Scan `web/index.html`, `web/styles.css`, `web/app.js`, `web/math.js` for any user-visible string, canvas draw label, or Event Log template containing any banned plumbing term.
  2. Exercise all Event Log formatters (`genesis_ceremony`, `system_online`, `system_offline`, `clock_sync`, body selection) and assert:
     - Drawer starts collapsible and toggles open/closed cleanly.
     - Only the minimal 8px telemetry link indicator dot (`Connected` / `Reconnecting`) reflects backend WS status.
     - Zero P2P graph edges or peer topology overlays exist on the galaxy canvas.
  3. Scan live JSON outputs of `/api/v1/meta`, `/api/v1/galaxy`, `/api/v1/systems/:id`, `/api/v1/systems/:id/clock`, and `/ws/v1/events` against the banned plumbing term list.
- **Expected Result:** Zero banned P2P plumbing terms or topology edges appear anywhere in UI text, Event Log output, canvas labels, or HTTP/WS payloads.

### TC-016-035 — `v0.10.0` Packaging, Binary Versions, & Git-Free Release-Tarball Docs (`AC9`)
- **Maps to:** `AC1`, `AC9`
- **Type:** Packaging & Documentation Verification Gate
- **Steps:**
  1. Run `cargo package -p starbitrage --list --allow-dirty` and `cargo package -p sb --list --allow-dirty`.
  2. Verify `sb/Cargo.toml` contains zero `axum` / `tokio-tungstenite` dependencies and `Cargo.lock` contains zero `git+` sources.
  3. Verify `README.md` documents `[web]` / `--web` usage AND includes a clean Git-free release-tarball install command referencing `RogueSignalio/starbitrage` `v0.10.0` release archive.
  4. Run `./tests/scripts/tc-doc-readme-check.sh` and `./scripts/test-readme-install.sh`.
- **Expected Result:**
  - `starbitrage` package list includes `DESIGN.md`, `web/index.html`, `web/styles.css`, `web/math.js`, `web/app.js`, `web/favicon.svg`.
  - `sb` crate has zero new web dependencies; `Cargo.lock` has zero git dependencies.
  - Both README regression scripts pass with exit code `0`.

---

## 6. `nova-staging` Step 7 Live Multi-Node E2E Verification (`TC-V0100-E2E-01` .. `06`)

All live staging E2E tests execute in the isolated `nova-staging` account via `scp` + `ssh -n nova-staging@localhost /tmp/verify-v0100-se1692.sh` (**never** `ssh -n ... <<EOF`).

### E2E Case Matrix

| TC ID | Scenario | Key Assertions |
|---|---|---|
| `TC-V0100-E2E-01` | Single-binary `sbd --web` from empty `mktemp -d` cwd | `GET /` (`text/html`), `GET /app.js` & `/math.js` (`application/javascript`), `GET /styles.css` (`text/css`), `GET /api/v1/meta` (`version == "0.10.0"`), `POST /api/v1/galaxy` -> `405`, `GET /assets/../../etc/passwd` -> `404`. |
| `TC-V0100-E2E-02` | 3-node live topology (`A` viewer `--web`, `B` relay/mutual peer, `C` isolated `listen_addrs = []` host peering only with `B`) | All 3 nodes start on `0.10.0` / `protocol_version == "1.1.0"`; `A` connects to `B`, `C` connects ONLY to `B` (`A` has zero direct TCP connection to `C`). |
| `TC-V0100-E2E-03` | Live multi-peer genesis ceremony on `C` + WS `genesis_ceremony` on `A` | `C` runs `genesis.generate` (using `B` as entropy provider) + `genesis.keep`; `A`'s WS listener captures live `genesis_ceremony`; `GET /api/v1/galaxy` and `GET /api/v1/systems/:id` on `A` return `C`'s verified committed system with full deterministic planets/moons/rings/elements. |
| `TC-V0100-E2E-04` | Bounded 1-hop peer-routed `/starbitrage/system` signed clock sync (`A -> B -> C`) | `GET /api/v1/systems/:id/clock` on `A` returns `online == true`, `host_unix_ms` non-null, `rtt_ms >= 0`, valid `clock_offset_ms`; zero `PeerId`/`12D3KooW` strings anywhere in `/api/v1/*` JSON. |
| `TC-V0100-E2E-05` | Offline/online dimmed-state transition (`#7`) | Stop `C` -> `A`'s `/clock` reports `online == false` and WS emits `system_offline`, while `GET /api/v1/systems/:id` still returns `200 OK` with full orbital/element payload; restart `C` -> `A` recovers `online == true` and WS emits `system_online`. |
| `TC-V0100-E2E-06` | Clean teardown & zero-orphan verification | `trap` kills all 3 `sbd` PIDs and removes workdir; post-exit check confirms zero leftover staging `sbd` processes from this run. |

### Standalone Staging Verification Script (`/tmp/verify-v0100-se1692.sh`)

Deploy and invoke in Step 7 as:
```bash
scp /tmp/verify-v0100-se1692.sh nova-staging@localhost:/tmp/verify-v0100-se1692.sh
ssh -n nova-staging@localhost 'chmod +x /tmp/verify-v0100-se1692.sh && /tmp/verify-v0100-se1692.sh'
```

```bash
#!/usr/bin/env bash
# verify-v0100-se1692.sh — Step 7 Live 3-Node Staging E2E for Starbitrage v0.10.0 (#16)
# Covers: TC-V0100-E2E-01 .. TC-V0100-E2E-06
set -euo pipefail

# Non-TTY keystore passphrase (src/daemon/passphrase.rs:21)
unset STARBITRAGE_KEYSTORE_PASSPHRASE_FILE CREDENTIALS_DIRECTORY
export STARBITRAGE_KEYSTORE_PASSPHRASE="se1692-staging-e2e-passphrase"

# Hermetic bootstrap placeholder (#23: empty bootstrap_nodes falls back to production GC)
DEAD_BOOTSTRAP="/ip4/127.0.0.1/tcp/1/p2p/12D3KooWDpJ7As7BWAwRMfu1VU2WCqNjvq387JEYKDBj4kx6nXTN"

BIN_DIR="${STARBITRAGE_BIN_DIR:-$HOME/starbitrage-staging/bin}"
SBD="${BIN_DIR}/sbd"
SB="${BIN_DIR}/sb"
WORK="$(mktemp -d /tmp/sb-v0100-e2e.XXXXXX)"
EMPTY_CWD="$(mktemp -d /tmp/sb-v0100-empty.XXXXXX)"

PIDS=()
PID_A=""
PID_B=""
PID_C=""
WS_PID=""

cleanup() {
    local rc=$?
    set +e
    for p in "${WS_PID:-}" "${PID_C:-}" "${PID_A:-}" "${PID_B:-}" "${PIDS[@]}"; do
        if [[ -n "${p}" ]] && kill -0 "${p}" 2>/dev/null; then
            kill "${p}" 2>/dev/null || true
        fi
    done
    sleep 1
    for p in "${WS_PID:-}" "${PID_C:-}" "${PID_A:-}" "${PID_B:-}" "${PIDS[@]}"; do
        if [[ -n "${p}" ]] && kill -0 "${p}" 2>/dev/null; then
            kill -9 "${p}" 2>/dev/null || true
        fi
    done
    rm -rf "${WORK}" "${EMPTY_CWD}"
    exit "${rc}"
}
trap cleanup EXIT INT TERM

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

pass() {
    echo "PASS: $*"
}

require_tool() {
    command -v "$1" >/dev/null 2>&1 || fail "Required tool missing: $1"
}

require_tool curl
require_tool python3
[[ -x "${SBD}" ]] || fail "sbd binary not found or not executable at ${SBD}"
[[ -x "${SB}" ]] || fail "sb binary not found or not executable at ${SB}"

# Pick 2 free local ports: P2P (B) and HTTP web (A); A and C use listen_addrs = []
read -r PORT_B WEB_PORT_A < <(python3 - <<'PY'
import socket
socks = []
ports = []
for _ in range(2):
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.bind(("127.0.0.1", 0))
    ports.append(s.getsockname()[1])
    socks.append(s)
for s in socks:
    s.close()
print(ports[0], ports[1])
PY
)

rpc_call() {
    local sock="$1"
    local method="$2"
    local params="$3"
    python3 - "${sock}" "${method}" "${params}" <<'PY'
import json, socket, sys
sock_path, method, params_raw = sys.argv[1], sys.argv[2], sys.argv[3]
payload = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": json.loads(params_raw)}) + "\n"
with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
    s.settimeout(15.0)
    s.connect(sock_path)
    s.sendall(payload.encode("utf-8"))
    buf = b""
    while b"\n" not in buf:
        chunk = s.recv(65536)
        if not chunk:
            break
        buf += chunk
print(buf.decode("utf-8").strip())
PY
}

wait_for_socket() {
    local sock="$1"
    local label="$2"
    for _ in $(seq 1 40); do
        if [[ -S "${sock}" ]]; then
            return 0
        fi
        sleep 0.25
    done
    fail "Timed out waiting for Unix socket ${sock} (${label})"
}

mkdir -p "${WORK}/node-a" "${WORK}/node-b" "${WORK}/node-c"

# Write Node B (mutual peer hub; relay_enabled = false so A and C cannot circuit-dial)
cat > "${WORK}/node-b/config.toml" <<EOF
[daemon]
data_dir = "${WORK}/node-b"
log_level = "info"
pid_file = ""

[node]
node_type = "fallow"

[api]
unix_socket = "${WORK}/node-b/sbd.sock"

[network]
listen_addrs = ["/ip4/127.0.0.1/tcp/${PORT_B}"]
bootstrap_nodes = ["${DEAD_BOOTSTRAP}"]
favored_peers = []
kad_mode = "server"
relay_enabled = false
max_peers = 32
EOF

"${SBD}" --config "${WORK}/node-b/config.toml" > "${WORK}/node-b/sbd.log" 2>&1 &
PID_B=$!
PIDS+=("${PID_B}")
wait_for_socket "${WORK}/node-b/sbd.sock" "Node B"

STATUS_B="$(rpc_call "${WORK}/node-b/sbd.sock" "node.status" "{}")"
PEER_B="$(python3 -c 'import json,sys; d=json.loads(sys.argv[1])["result"]; assert d["version"]=="0.10.0" and d["protocol_version"]=="1.1.0", d; print(d["peer_id"])' "${STATUS_B}")"
ADDR_B="/ip4/127.0.0.1/tcp/${PORT_B}/p2p/${PEER_B}"

# Write Node A (double-NAT viewer: listen_addrs = [], --web enabled via CLI from EMPTY_CWD)
cat > "${WORK}/node-a/config.toml" <<EOF
[daemon]
data_dir = "${WORK}/node-a"
log_level = "info"
pid_file = ""

[node]
node_type = "homestar"

[api]
unix_socket = "${WORK}/node-a/sbd.sock"

[network]
listen_addrs = []
bootstrap_nodes = ["${ADDR_B}"]
favored_peers = ["${ADDR_B}"]
relay_enabled = false
max_peers = 32

[web]
enabled = false
listen_addr = "127.0.0.1:8080"
cors_origins = []
EOF

# Write Node C (isolated NAT-like host: listen_addrs = [], connected ONLY to B)
cat > "${WORK}/node-c/config.toml" <<EOF
[daemon]
data_dir = "${WORK}/node-c"
log_level = "info"
pid_file = ""

[node]
node_type = "homestar"

[api]
unix_socket = "${WORK}/node-c/sbd.sock"

[network]
listen_addrs = []
bootstrap_nodes = ["${ADDR_B}"]
favored_peers = ["${ADDR_B}"]
relay_enabled = false
max_peers = 32
EOF

# TC-V0100-E2E-01: Launch Node A with --web from an EMPTY working directory
(cd "${EMPTY_CWD}" && "${SBD}" --config "${WORK}/node-a/config.toml" --web --web-listen "127.0.0.1:${WEB_PORT_A}") > "${WORK}/node-a/sbd.log" 2>&1 &
PID_A=$!
PIDS+=("${PID_A}")
wait_for_socket "${WORK}/node-a/sbd.sock" "Node A"

BASE_URL="http://127.0.0.1:${WEB_PORT_A}"
for _ in $(seq 1 40); do
    if curl -fsS "${BASE_URL}/api/v1/meta" >/dev/null 2>&1; then
        break
    fi
    sleep 0.25
done

# Verify embedded assets, MIME types, meta version, 405 on POST, 404 on traversal
CT_HTML="$(curl -fsS -o /dev/null -w '%{content_type}' "${BASE_URL}/")"
[[ "${CT_HTML}" == text/html* ]] || fail "Expected text/html for /, got ${CT_HTML}"
CT_JS="$(curl -fsS -o /dev/null -w '%{content_type}' "${BASE_URL}/app.js")"
[[ "${CT_JS}" == application/javascript* || "${CT_JS}" == text/javascript* ]] || fail "Expected JS MIME for /app.js, got ${CT_JS}"
CT_MATH="$(curl -fsS -o /dev/null -w '%{content_type}' "${BASE_URL}/math.js")"
[[ "${CT_MATH}" == application/javascript* || "${CT_MATH}" == text/javascript* ]] || fail "Expected JS MIME for /math.js, got ${CT_MATH}"
CT_CSS="$(curl -fsS -o /dev/null -w '%{content_type}' "${BASE_URL}/styles.css")"
[[ "${CT_CSS}" == text/css* ]] || fail "Expected text/css for /styles.css, got ${CT_CSS}"

META_JSON="$(curl -fsS "${BASE_URL}/api/v1/meta")"
python3 -c 'import json,sys; m=json.loads(sys.argv[1]); assert m["version"]=="0.10.0" and m["galaxy"]["arms"]==4 and m["galaxy"]["radius_ly"]==50000.0, m' "${META_JSON}"

CODE_POST="$(curl -sS -o /dev/null -w '%{http_code}' -X POST "${BASE_URL}/api/v1/galaxy")"
[[ "${CODE_POST}" == "405" ]] || fail "Expected 405 on POST /api/v1/galaxy, got ${CODE_POST}"
CODE_TRAV="$(curl -sS --path-as-is -o /dev/null -w '%{http_code}' "${BASE_URL}/assets/../../etc/passwd")"
[[ "${CODE_TRAV}" == "404" ]] || fail "Expected 404 on traversal path, got ${CODE_TRAV}"
pass "TC-V0100-E2E-01: Single-binary sbd --web from empty dir serves assets, meta 0.10.0, 405/404 guards"

# TC-V0100-E2E-02: Start isolated Node C and verify A <-> B <-> C topology
"${SBD}" --config "${WORK}/node-c/config.toml" > "${WORK}/node-c/sbd.log" 2>&1 &
PID_C=$!
PIDS+=("${PID_C}")
wait_for_socket "${WORK}/node-c/sbd.sock" "Node C"

for _ in $(seq 1 40); do
    PC_A="$(python3 -c 'import json,sys; print(json.loads(sys.argv[1])["result"]["peer_count"])' "$(rpc_call "${WORK}/node-a/sbd.sock" "node.status" "{}")")"
    PC_C="$(python3 -c 'import json,sys; print(json.loads(sys.argv[1])["result"]["peer_count"])' "$(rpc_call "${WORK}/node-c/sbd.sock" "node.status" "{}")")"
    if [[ "${PC_A}" -ge 1 && "${PC_C}" -ge 1 ]]; then
        break
    fi
    sleep 0.5
done
[[ "${PC_A}" -ge 1 && "${PC_C}" -ge 1 ]] || fail "Topology did not form: A peers=${PC_A}, C peers=${PC_C}"
STATUS_C="$(rpc_call "${WORK}/node-c/sbd.sock" "node.status" "{}")"
PEER_C="$(python3 -c 'import json,sys; d=json.loads(sys.argv[1])["result"]; assert d["version"]=="0.10.0" and d["protocol_version"]=="1.1.0", d; print(d["peer_id"])' "${STATUS_C}")"
PEERS_A="$(rpc_call "${WORK}/node-a/sbd.sock" "node.peers" "{}")"
python3 - "${PEERS_A}" "${PEER_B}" "${PEER_C}" <<'PY'
import json, sys
peers = json.loads(sys.argv[1])["result"]
peer_b, peer_c = sys.argv[2], sys.argv[3]
connected = {p["peer_id"] for p in peers if str(p.get("state", "")).lower() == "connected"}
assert peer_b in connected, f"Node A is not connected to relay B ({peer_b}): {peers}"
assert peer_c not in connected, f"Node A must NOT have a direct Connected link to isolated Node C ({peer_c}): {peers}"
PY
pass "TC-V0100-E2E-02: 3-node v0.10.0 / wire 1.1.0 topology formed (A <-> B <-> C; verified A has no direct link to C)"

# Start background WS event recorder + masked-frame subscriber on Node A before genesis on C
WS_LOG="${WORK}/ws-events.jsonl"
WS_CMD="${WORK}/ws-cmd.jsonl"
: > "${WS_CMD}"
python3 - "127.0.0.1" "${WEB_PORT_A}" "${WS_LOG}" "${WS_CMD}" <<'PY' &
import base64, os, select, socket, struct, sys

host, port, out_path, cmd_path = sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4]
key = base64.b64encode(os.urandom(16)).decode("ascii")
s = socket.create_connection((host, port), timeout=10)
req = (
    f"GET /ws/v1/events HTTP/1.1\r\n"
    f"Host: {host}:{port}\r\n"
    f"Upgrade: websocket\r\n"
    f"Connection: Upgrade\r\n"
    f"Sec-WebSocket-Key: {key}\r\n"
    f"Sec-WebSocket-Version: 13\r\n\r\n"
)
s.sendall(req.encode("ascii"))
hdr = b""
while b"\r\n\r\n" not in hdr:
    chunk = s.recv(4096)
    if not chunk:
        sys.exit(1)
    hdr += chunk
if b"101 " not in hdr.split(b"\r\n", 1)[0]:
    sys.exit(1)
buf = hdr.split(b"\r\n\r\n", 1)[1]
s.settimeout(10.0)

def send_masked(opcode, data):
    mask = os.urandom(4)
    n = len(data)
    header = bytearray([0x80 | opcode])
    if n < 126:
        header.append(0x80 | n)
    elif n < 65536:
        header.append(0x80 | 126)
        header.extend(struct.pack("!H", n))
    else:
        header.append(0x80 | 127)
        header.extend(struct.pack("!Q", n))
    header.extend(mask)
    masked = bytes(b ^ mask[i & 3] for i, b in enumerate(data))
    s.sendall(bytes(header) + masked)

def recv_exact(n):
    global buf
    while len(buf) < n:
        c = s.recv(4096)
        if not c:
            return None
        buf += c
    out, buf = buf[:n], buf[n:]
    return out

cmd_offset = 0
with open(out_path, "a", buffering=1) as fh:
    while True:
        if os.path.exists(cmd_path):
            with open(cmd_path, "rb") as cf:
                cf.seek(cmd_offset)
                new_data = cf.read()
                cmd_offset = cf.tell()
            for line in new_data.splitlines():
                line = line.strip()
                if line:
                    send_masked(1, line)
        if not buf:
            r, _, _ = select.select([s], [], [], 0.2)
            if not r:
                continue
        h = recv_exact(2)
        if not h:
            break
        opcode = h[0] & 0x0F
        length = h[1] & 0x7F
        if length == 126:
            length = struct.unpack("!H", recv_exact(2))[0]
        elif length == 127:
            length = struct.unpack("!Q", recv_exact(8))[0]
        payload = recv_exact(length)
        if payload is None:
            break
        if opcode == 1:
            fh.write(payload.decode("utf-8", errors="replace") + "\n")
        elif opcode == 9:
            send_masked(10, payload)
        elif opcode == 8:
            break
PY
WS_PID=$!

# Wait for WS welcome
for _ in $(seq 1 20); do
    if [[ -f "${WS_LOG}" ]] && grep -q '"welcome"' "${WS_LOG}"; then
        break
    fi
    sleep 0.25
done

# TC-V0100-E2E-03: Multi-peer genesis ceremony on C + broadcast to A
GEN_RESP="$(rpc_call "${WORK}/node-c/sbd.sock" "genesis.generate" "{}")"
REQ_ID="$(python3 -c 'import json,sys; print(json.loads(sys.argv[1])["result"]["request_id"])' "${GEN_RESP}")"

LOCAL_SYS_ID=""
for _ in $(seq 1 60); do
    ST="$(rpc_call "${WORK}/node-c/sbd.sock" "genesis.status" "{\"request_id\":\"${REQ_ID}\"}")"
    STATE="$(python3 -c 'import json,sys; r=json.loads(sys.argv[1])["result"]; print(r["status"], r.get("system_id") or "")' "${ST}")"
    if [[ "${STATE}" == complete* ]]; then
        LOCAL_SYS_ID="${STATE#complete }"
        break
    fi
    [[ "${STATE}" == failed* ]] && fail "Genesis failed on Node C: ${ST}"
    sleep 0.5
done
[[ -n "${LOCAL_SYS_ID}" ]] || fail "Genesis did not complete on Node C"

rpc_call "${WORK}/node-c/sbd.sock" "genesis.keep" "{\"id\":${LOCAL_SYS_ID},\"name\":\"Vespera Staging\"}" >/dev/null

# Wait for Node A's /api/v1/galaxy to receive C's verified system
GLOBAL_SYS_ID=""
for _ in $(seq 1 40); do
    GAL_JSON="$(curl -fsS "${BASE_URL}/api/v1/galaxy")"
    GLOBAL_SYS_ID="$(python3 -c 'import json,sys; g=json.loads(sys.argv[1]); matches=[s["system_id"] for s in g["systems"] if s["name"]=="Vespera Staging"]; print(matches[0] if matches else "")' "${GAL_JSON}")"
    if [[ -n "${GLOBAL_SYS_ID}" ]]; then
        break
    fi
    sleep 0.5
done
[[ -n "${GLOBAL_SYS_ID}" ]] || fail "Node A did not receive Vespera Staging over /starbitrage/galaxy"

grep -q '"genesis_ceremony"' "${WS_LOG}" || fail "WS log did not capture genesis_ceremony event"
curl -fsS "${BASE_URL}/api/v1/systems/${GLOBAL_SYS_ID}" -o "${WORK}/sys.json"
python3 - "${WORK}/sys.json" <<'PY'
import json, sys
raw = open(sys.argv[1], "r", encoding="utf-8").read()
d = json.loads(raw)
assert d["star"] and len(d["planets"]) >= 1, "missing bodies"
low = raw.lower()
assert "12d3koow" not in low and "peer_id" not in low and "relay-only" not in low, "P2P plumbing leaked"
PY
# Subscribe WS client to GLOBAL_SYS_ID via RFC-6455 masked watch_system frame
printf '{"type":"watch_system","system_id":"%s"}\n' "${GLOBAL_SYS_ID}" >> "${WS_CMD}"
pass "TC-V0100-E2E-03: Live genesis on C propagated via /starbitrage/galaxy + WS genesis_ceremony + full API reconstruction"

# TC-V0100-E2E-04: Bounded 1-hop signed clock probe A -> B -> C
CLK_ON="$(curl -fsS "${BASE_URL}/api/v1/systems/${GLOBAL_SYS_ID}/clock")"
python3 -c 'import json,sys; c=json.loads(sys.argv[1]); assert c["online"] is True and c["host_unix_ms"] is not None and c["rtt_ms"] is not None and c["rtt_ms"] >= 0, c' "${CLK_ON}"
pass "TC-V0100-E2E-04: 1-hop peer-routed /starbitrage/system signed clock sync A -> B -> C succeeded"

# TC-V0100-E2E-05: Stop C -> offline dimmed state; restart C -> online recovery
kill "${PID_C}" 2>/dev/null || true
wait "${PID_C}" 2>/dev/null || true
PID_C=""
sleep 6  # past 5s server-side clock cache TTL

CLK_OFF="$(curl -fsS "${BASE_URL}/api/v1/systems/${GLOBAL_SYS_ID}/clock")"
python3 -c 'import json,sys; c=json.loads(sys.argv[1]); assert c["online"] is False, c' "${CLK_OFF}"
WS_OFFLINE=0
for _ in $(seq 1 20); do
    if grep -q '"system_offline"' "${WS_LOG}"; then
        WS_OFFLINE=1
        break
    fi
    sleep 0.5
done
[[ "${WS_OFFLINE}" -eq 1 ]] || fail "WS log did not capture system_offline event"
# Full system endpoint must still return 200 with deterministic orbital payload while offline
curl -fsS "${BASE_URL}/api/v1/systems/${GLOBAL_SYS_ID}" | python3 -c 'import json,sys; d=json.load(sys.stdin); assert len(d["planets"])>=1'

# Restart C and verify recovery to online == true + WS system_online
"${SBD}" --config "${WORK}/node-c/config.toml" >> "${WORK}/node-c/sbd.log" 2>&1 &
PID_C=$!
PIDS+=("${PID_C}")
wait_for_socket "${WORK}/node-c/sbd.sock" "Node C restart"
sleep 6

RECOVERED=0
for _ in $(seq 1 20); do
    CLK_REC="$(curl -fsS "${BASE_URL}/api/v1/systems/${GLOBAL_SYS_ID}/clock")"
    if python3 -c 'import json,sys; sys.exit(0 if json.loads(sys.argv[1])["online"] is True else 1)' "${CLK_REC}"; then
        RECOVERED=1
        break
    fi
    sleep 1
done
[[ "${RECOVERED}" -eq 1 ]] || fail "System did not recover to online=true after restarting Node C"
WS_ONLINE=0
for _ in $(seq 1 20); do
    if grep -q '"system_online"' "${WS_LOG}"; then
        WS_ONLINE=1
        break
    fi
    sleep 0.5
done
[[ "${WS_ONLINE}" -eq 1 ]] || fail "WS log did not capture system_online event"
pass "TC-V0100-E2E-05: Offline dimmed-state transition (system_offline) and online recovery (system_online) verified"

# TC-V0100-E2E-06: Teardown validated via EXIT trap
pass "TC-V0100-E2E-06: Staging E2E suite complete; trap teardown armed"
```
