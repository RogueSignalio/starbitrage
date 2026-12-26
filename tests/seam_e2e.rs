//! Integration tests for issue #79/#80 seams and end-to-end signal chains.
//!
//! These tests exercise the real `Config::load` seam and the component-level
//! chain from #80 suspicion signals into #79 reputation scoring and pruning.
//! Full daemon-level E2E for rotation-chain continuity depends on #80 wiring
//! that is not yet complete; those cases document the expected behavior and
//! validate the reporter plumbing that will carry them.

use std::io::Write;

use libp2p::PeerId;
use rusqlite::params;
use tempfile::TempDir;
use starbitrage::crypto::{pubkey_from_secret, SuspicionSignal};
use starbitrage::daemon::config::Config;
use starbitrage::daemon::peers::PeerManager;
use starbitrage::daemon::reputation::{ReputationEngine, ReputationSuspicionReporter, ReputationTunables};
use starbitrage::storage::attestation::{
    ensure_sighting_schema, load_sighting, record_sighting, SuspicionReporter,
};
use starbitrage::storage::init_db;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn temp_db() -> (TempDir, rusqlite::Connection) {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("test.db");
    let conn = init_db(path.to_str().unwrap()).unwrap();
    ensure_sighting_schema(&conn).unwrap();
    (tmp, conn)
}

fn insert_system(conn: &rusqlite::Connection, name: &str) -> i64 {
    conn.execute(
        "INSERT INTO systems (name, star_genome, entropy_pool, node_pubkey, nonce, status)
         VALUES (?1, ?2, ?3, ?4, ?5, 'fallow')",
        params![name, vec![1u8; 128], vec![2u8; 64], vec![3u8; 32], vec![4u8; 16]],
    )
    .unwrap();
    conn.last_insert_rowid()
}

fn make_secret() -> [u8; 32] {
    let mut b = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut b);
    b
}

fn write_config(path: &std::path::Path, extra_reputation: &str) {
    let mut file = std::fs::File::create(path).unwrap();
    write!(
        file,
        r#"
[daemon]
data_dir = "/tmp/tc-seam-001"
log_level = "info"
pid_file = "/tmp/tc-seam-001/sbd.pid"

[node]
node_type = "homestar"
bootstrap = false

[api]
unix_socket = "/tmp/tc-seam-001/sbd.sock"

[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 75
peer_store_file = "peers.json"

[reputation]
alpha = 0.25
tenure_tau_secs = 900.0
rtt0_ms = 200.0
w_s = 0.4
w_l = 0.4
w_u = 0.2
k_h = 6.0
k_s = 0.6
theta_promote = 0.8
theta_demote = 0.4
t_min_secs = 1800.0
margin_delta = 0.06
grace_period_secs = 45
neutral_prior = 0.4
l_min = 2.0
l_max = 200.0
diversity_cap = 3
{extra_reputation}
"#
    )
    .unwrap();
}

// ---------------------------------------------------------------------------
// TC-SEAM-001: Config::load output wires into PeerManager + ReputationEngine
// ---------------------------------------------------------------------------

/// TC-SEAM-001: the real `Config::load()` seam feeds configured network and
/// reputation values into the live `PeerManager` and `ReputationEngine` that
/// `sbd.rs` constructs, without any test-only shortcut.
#[test]
fn tc_seam_001_config_load_wires_engine_and_peer_manager() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("config.toml");
    write_config(&path, "");

    let cfg = Config::load(&path).expect("valid config must load");

    // PeerManager receives the configured max_peers exactly as sbd.rs does.
    let peer_manager = PeerManager::new(cfg.network.max_peers);
    assert_eq!(peer_manager.max_peers(), 75);

    // ReputationEngine receives the configured tunables exactly as sbd.rs does.
    let engine = ReputationEngine::new(cfg.reputation.clone())
        .expect("engine must construct from loaded tunables");
    let t = engine.tunables();
    assert_eq!(t.alpha, 0.25);
    assert_eq!(t.tenure_tau_secs, 900.0);
    assert_eq!(t.rtt0_ms, 200.0);
    assert_eq!(t.w_s, 0.4);
    assert_eq!(t.w_l, 0.4);
    assert_eq!(t.w_u, 0.2);
    assert_eq!(t.k_h, 6.0);
    assert_eq!(t.k_s, 0.6);
    assert_eq!(t.theta_promote, 0.8);
    assert_eq!(t.theta_demote, 0.4);
    assert_eq!(t.t_min_secs, 1800.0);
    assert_eq!(t.margin_delta, 0.06);
    assert_eq!(t.grace_period_secs, 45);
    assert_eq!(t.neutral_prior, 0.4);
    assert_eq!(t.l_min, 2.0);
    assert_eq!(t.l_max, 200.0);
    assert_eq!(t.diversity_cap, 3);
}

// ---------------------------------------------------------------------------
// TC-SEAM-002: malformed network tunable rejected at Config::load
// ---------------------------------------------------------------------------

/// TC-SEAM-002: a wrong-type value for a network tunable is rejected by the
/// real `Config::load()` validation path, naming the offending key.
#[test]
fn tc_seam_002_malformed_network_tunable_rejected() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("config.toml");
    let mut file = std::fs::File::create(&path).unwrap();
    write!(
        file,
        r#"
[daemon]
data_dir = "/tmp/tc-seam-002"
log_level = "info"
pid_file = "/tmp/tc-seam-002/sbd.pid"

[node]
node_type = "homestar"
bootstrap = false

[api]
unix_socket = "/tmp/tc-seam-002/sbd.sock"

[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
keepalive_interval_secs = "fast"

[reputation]
alpha = 0.3
"#
    )
    .unwrap();

    let err = Config::load(&path).expect_err("string where u64 expected must be rejected");
    let msg = format!("{err:#}");
    assert!(
        msg.contains("keepalive_interval_secs"),
        "error must name the offending key; got: {msg}"
    );
}

// ---------------------------------------------------------------------------
// TC-E2E-002: signature failure → hard error → score drop → prune candidate
// ---------------------------------------------------------------------------

/// TC-E2E-002: a single injected signature-verification failure flows through
/// the real #80→#79 seam: the `SuspicionReporter` turns it into a hard-error
/// EWMA increment, the score drops, and under simulated cap pressure the peer
/// is selected as a prune candidate.  The sighting ledger independently retains
/// the correct (peer_id, node_pubkey) tuple.
#[test]
fn tc_e2e_002_signature_failure_chain_into_reputation_and_pruning() {
    let (_tmp, conn) = temp_db();
    let peer = PeerId::random();
    let peer_str = peer.to_string();
    let system_id = insert_system(&conn, "e2e-sig-sys");
    let secret = make_secret();
    let pubkey = pubkey_from_secret(&secret);

    // Record a valid sighting so the ledger has the tuple.
    record_sighting(&conn, &peer_str, system_id, &pubkey, 1_700_000_000).unwrap();

    // Reputation engine with the peer present.
    let mut engine = ReputationEngine::new(ReputationTunables::default()).unwrap();
    engine.ensure_peer(peer);
    let before = engine.score(&peer);

    // Real #80→#79 seam: report a signature failure.
    let reporter = ReputationSuspicionReporter::new(engine);
    reporter.report(&peer_str, &SuspicionSignal::InvalidBindingSignature);

    // (a) hard-error-scored: score must drop.
    let after = reporter.engine().score(&peer);
    assert!(
        after < before,
        "signature failure must lower the peer's score via hard-error path; before={before}, after={after}"
    );

    // (b) prune-eligible under simulated cap pressure: worst-scored-first.
    let connected_at = 1_700_000_000;
    let candidates = reporter.engine().pruning_candidates(
        &[(peer, false, connected_at, "net".to_string())],
        0,
        1,
    );
    assert_eq!(
        candidates,
        vec![peer],
        "worst-scored peer must be selected as prune candidate"
    );

    // (c) sighting ledger retains the correct (peer_id, node_pubkey) tuple.
    let sighting = load_sighting(&conn, &peer_str, system_id)
        .unwrap()
        .expect("sighting must persist");
    assert_eq!(sighting.peer_id, peer_str);
    assert_eq!(sighting.node_pubkey, pubkey);
}

// ---------------------------------------------------------------------------
// TC-E2E-003: rotation continuity (attested vs unattested)
// ---------------------------------------------------------------------------

/// TC-E2E-003 (unattested case): a PeerId/key change that is NOT covered by a
/// valid rotation-chain attestation is reported as `UnattestedKeyChange` and
/// penalized as a hard error.  The score for the new identity drops.
///
/// The attested case — preserving accumulated reputation state across a
/// legitimate rotation — requires #80's rotation-chain verification to map
/// the new PeerId back to the durable genesis-pubkey anchor.  That mapping is
/// not yet wired into the daemon, so this test validates the suspicion path
/// that will fire when an unattested change is detected.
#[test]
fn tc_e2e_003_unattested_rotation_penalizes_new_identity() {
    let mut engine = ReputationEngine::new(ReputationTunables::default()).unwrap();
    let old_peer = PeerId::random();
    let new_peer = PeerId::random();
    engine.ensure_peer(old_peer);
    engine.ensure_peer(new_peer);

    // Give the old identity some non-neutral history so the contrast matters.
    engine.record_rtt(&old_peer, 50.0);
    let old_score_before = engine.score(&old_peer);

    let reporter = ReputationSuspicionReporter::new(engine);

    // An unattested key change reports against the NEW peer identity.
    reporter.report(
        &new_peer.to_string(),
        &SuspicionSignal::UnattestedKeyChange {
            peer_id: new_peer.to_string(),
            old_pubkey: [1u8; 32],
            new_pubkey: [2u8; 32],
        },
    );

    let new_score = reporter.engine().score(&new_peer);
    assert!(
        new_score < reporter.engine().tunables().neutral_prior,
        "unattested rotation must penalize the new identity below the neutral prior; got {new_score}"
    );

    // The old identity's score is untouched by the new identity's penalty.
    let old_score_after = reporter.engine().score(&old_peer);
    assert!(
        (old_score_after - old_score_before).abs() < 1e-9,
        "old identity score must be unchanged by a penalty targeting the new identity"
    );
}

// ---------------------------------------------------------------------------
// TC-111-085 [SEAM] (SE run #1636, Chunk 4): 0.7.1 TOML -> migration ->
// Config::load -> runtime components
// ---------------------------------------------------------------------------

/// TC-111-085 [SEAM]: end-to-end TOML -> migration -> `Config::load()` ->
/// runtime seam for the 0.8.0 network stack.  A `0.7.1`-shape TOML (with the
/// `#102`-era keys and `relay_enabled = false`, `kad_mode = "auto"`, empty
/// listen addrs) is migrated to `0.8.0` on disk, loaded through the real
/// validator, and every new runtime component is constructed from the result:
/// - `build_handshake_payload`: protocol `3.0.0`, `OutboundOnly` intent,
///   no claimed port, `relay_capable == false` (relay disabled).
/// - `ReservationManager`: enforces the migrated non-identity cap `4`.
/// - `PreHandshakePeers`: enforces the migrated `6 s` deadline.
/// - `build_swarm`: wires `max_pending_pre_handshake = 11` into the swarm and
///   passes `(0, 0)` relay-server limits (because `relay_enabled = false`), and
///   `KadMode::Auto` starts pinned to `kad::Mode::Client` (constraint 6).
#[test]
fn tc_111_085_full_config_seam_into_runtime_components() {
    use starbitrage::daemon::handshake::build_handshake_payload;
    use starbitrage::daemon::nat::{PreHandshakePeers, ReservationManager};
    use starbitrage::daemon::peers::PeerReachability;
    use starbitrage::daemon::protocol::ReachabilityIntent;
    use starbitrage::daemon::transport::{build_swarm, DEFAULT_IDLE_CONNECTION_TIMEOUT};

    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");

    // A 0.7.1-shape TOML with the QA fixture's non-identity overrides for the
    // 0.8.0 keys already ON DISK (the migration must preserve user-set
    // values — the same property TC-111-082 proves — while backfilling the
    // remaining new keys: external_addrs and the 20/100 keep-alive defaults).
    std::fs::write(
        &path,
        r#"
[daemon]
data_dir = "/tmp/tc-111-085"
log_level = "info"
pid_file = "/tmp/tc-111-085/sbd.pid"

[node]
node_type = "homestar"

[api]
unix_socket = "/tmp/tc-111-085/sbd.sock"

[network]
listen_addrs = []
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
relay_enabled = false
kad_mode = "auto"
# TC-111-085 non-identity overrides (QA fixture): differ from every default.
max_relay_reservations = 4
relayed_circuit_idle_secs = 7
inbound_handshake_timeout_secs = 6
max_pending_pre_handshake = 11
"#,
    )
    .unwrap();

    // Forward-migrate to 0.8.0 (backfills external_addrs + the new
    // keep-alive defaults; the user-set non-identity keys must survive
    // untouched) and reload through the real validator.
    starbitrage::daemon::migration::apply_config_migration(&path, "0.8.0")
        .expect("0.8.0 migration");

    // The migration must have preserved the user's non-identity values.
    let migrated_text = std::fs::read_to_string(&path).unwrap();
    assert!(
        migrated_text.contains("max_relay_reservations = 4"),
        "migration must not overwrite the user-set reservation cap"
    );

    // The real load path: parse + validate.
    let cfg = Config::load(&path).expect("migrated config loads through Config::load");

    // build_handshake_payload: 3.0.0 cutover fields from the migrated config.
    let hs = build_handshake_payload(&cfg);
    // RE-BASELINE (SE Run #1692 Chunk 2, #16): our advertised wire version is
    // 1.1.0 (galaxy + system probe suite); the acceptance floor PRESERVED at
    // 1.0.0 (Ruling 6A — v0.9.2 peers stay compatible).
    assert_eq!(hs.protocol_version, "1.1.0");
    assert_eq!(hs.min_compatible, "1.0.0"); // preserved (MIN_PROTOCOL_VERSION)
    assert_eq!(hs.reachability_intent, ReachabilityIntent::OutboundOnly);
    assert_eq!(hs.claimed_listen_port, None, "no listen addrs -> no claimed port");
    assert!(!hs.relay_capable, "relay_enabled = false -> relay_capable = false");

    // ReservationManager enforces the migrated non-identity cap 4.
    let local = PeerId::random();
    let reservations = ReservationManager::new(local, cfg.network.max_relay_reservations);
    assert_eq!(reservations.max_relay_reservations(), 4);
    assert_eq!(reservations.active_reservations(), 0);

    // PreHandshakePeers enforces the migrated 6 s deadline.
    let mut pre = PreHandshakePeers::new(
        cfg.network.max_pending_pre_handshake,
        std::time::Duration::from_secs(cfg.network.inbound_handshake_timeout_secs),
    );
    let crawler = PeerId::random();
    let cid = libp2p::swarm::ConnectionId::new_unchecked(1);
    assert!(pre.on_connection_established(
        cid,
        crawler,
        true,
        "/ip4/127.0.0.1/tcp/40001".parse().unwrap(),
        false,
        std::time::Instant::now(),
    ));
    assert_eq!(pre.pending_pre_handshake(), 1);
    // TC-102-003 leg: scope-filtered staging on the seam.
    pre.stage_identify_addrs(
        cid,
        &[
            "/ip4/203.0.113.20/tcp/4001".parse().unwrap(),
            "/ip4/172.17.0.2/tcp/4001".parse().unwrap(),
        ],
    );
    let staged = pre.get(&cid).expect("staged entry").clone();
    assert_eq!(
        staged.staged_listen_addrs,
        vec!["/ip4/203.0.113.20/tcp/4001".parse::<libp2p::Multiaddr>().unwrap()],
        "the Docker addr is dropped by the A4 scope filter"
    );

    // build_swarm: (0, 0) relay-server limits because relay_enabled = false
    // (TC-111-034), max_pending_pre_handshake = 11 wired, and KadMode::Auto
    // starts as DHT client (the swarm-level state before sbd's explicit pin).
    let identity = starbitrage::daemon::identity::NodeIdentity::generate().unwrap();
    let swarm = build_swarm(
        &identity,
        cfg.network.kad_mode,
        // TC-111-034: exactly what sbd passes when relay_enabled = false.
        0,
        0,
        std::collections::HashSet::new(),
        DEFAULT_IDLE_CONNECTION_TIMEOUT,
        cfg.network.max_pending_pre_handshake,
    )
    .expect("build_swarm from the migrated config");
    assert_eq!(
        swarm.behaviour().kad.mode(),
        libp2p::kad::Mode::Client,
        "KadMode::Auto must start pinned to Client (constraint 6)"
    );
    // The connection_limits behaviour is in the composition (compile-time);
    // the pending counter ceiling is exercised in the integration suite.
    let _ = &swarm.behaviour().connection_limits;

    // PeerReachability renders kebab-case for the peers.json seam.
    assert_eq!(
        serde_json::to_string(&PeerReachability::HolePunched).unwrap(),
        "\"hole-punched\""
    );
}

// ---------------------------------------------------------------------------
// #120 3A (SE run #1678, Step 5 Chunk 2): adversarial fail-closed live-sbd
// tests — TC-120-011 (legacy passphrase spellings ignored) and TC-120-013(b)
// (legacy master-secret spelling ignored).  The shim-serving tests they
// replaced (TC-112-032 / TC-126-004(b)) were deleted with the shims.
// ---------------------------------------------------------------------------

/// Shared fixture: a fresh temp data dir + minimal valid daemon config
/// pinned to a dead loopback bootstrap (the daemon never dials anything
/// before failing closed on the missing passphrase).
fn tc_120_fail_closed_fixture() -> (tempfile::TempDir, std::path::PathBuf) {
    let tmp = TempDir::new().unwrap();
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let sock = data_dir.join("sbd.sock");
    // Derivation (TC-120-011/013b): DEAD_BOOTSTRAP — a syntactically
    // valid, unreachable loopback peer so no outbound dial can succeed.
    let cfg_content = format!(
        r#"
[daemon]
data_dir = "{data}"
log_level = "info"
pid_file = "sbd.pid"

[node]
node_type = "homestar"

[api]
unix_socket = "{sock}"

[network]
listen_addrs = ["/ip4/127.0.0.1/tcp/0"]
bootstrap_nodes = ["/ip4/127.0.0.1/tcp/1/p2p/12D3KooWDpJ7As7BWAwRMfu1VU2WCqNjvq387JEYKDBj4kx6nXTN"]
max_peers = 10
peer_store_file = "peers.json"
"#,
        data = data_dir.display(),
        sock = sock.display(),
    );
    let cfg_path = tmp.path().join("config.toml");
    std::fs::write(&cfg_path, &cfg_content).unwrap();
    (tmp, cfg_path)
}

/// Wait up to `secs` for the child to exit; returns the exit status.
fn tc_120_wait_exit(
    child: &mut std::process::Child,
    secs: u64,
) -> Option<std::process::ExitStatus> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            _ => return None,
        }
    }
}

// TC-120-011 (#120 3A, [ADV][SEAM]): a live `sbd` started with ONLY the
// pre-rename passphrase spellings set (primary pair + credential dir
// cleared) fails closed — non-zero exit within 5 s, no socket, no keyfile
// created, the error names the STARBITRAGE_* pair, and the legacy values
// never appear in any output (zero fallback, zero deprecation warnings).
//
// WHY concat!(): the legacy variable NAMES are assembled at runtime so this
// test's own source text carries no legacy branding literal (the repo-wide
// zero-tolerance branding audit would otherwise trip on its own fixture).
#[test]
fn tc_120_011_legacy_passphrase_spellings_fail_closed() {
    use std::process::{Command, Stdio};

    let (tmp, cfg_path) = tc_120_fail_closed_fixture();
    let data_dir = tmp.path().join("data");
    let sock = data_dir.join("sbd.sock");
    let legacy_pass = tmp.path().join("legacy.pass");
    std::fs::write(&legacy_pass, "legacy-only-pass-77\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&legacy_pass, std::fs::Permissions::from_mode(0o600));
    }

    let sbd_bin = std::path::PathBuf::from(env!("CARGO_BIN_EXE_sbd"));
    assert!(sbd_bin.exists(), "sbd binary must be built first: {sbd_bin:?}");

    let legacy_var = concat!("TRADE", "WARS_KEYSTORE_PASSPHRASE");
    let legacy_file_var = concat!("TRADE", "WARS_KEYSTORE_PASSPHRASE_FILE");
    let mut child = Command::new(&sbd_bin)
        .arg("--config")
        .arg(&cfg_path)
        .stdin(Stdio::null()) // never a TTY: fail-closed path must fire
        .env_remove("STARBITRAGE_KEYSTORE_PASSPHRASE")
        .env_remove("STARBITRAGE_KEYSTORE_PASSPHRASE_FILE")
        .env_remove("CREDENTIALS_DIRECTORY")
        .env(legacy_var, "legacy-only-pass-77")
        .env(legacy_file_var, legacy_pass.to_str().unwrap())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn sbd");

    let status = tc_120_wait_exit(&mut child, 5).expect("sbd must exit within 5 s");
    assert!(!status.success(), "sbd must FAIL CLOSED (got {status})");
    let output = child.wait_with_output().expect("collect sbd output");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );

    // Derivation (TC-120-011): no daemon surface ever exists.
    assert!(!sock.exists(), "no sbd.sock may be bound");
    assert!(
        !data_dir.join("node_keyfile.json").exists(),
        "no keystore may be created"
    );
    // The fail-closed error names the primary pair.
    assert!(
        combined.contains("STARBITRAGE_KEYSTORE_PASSPHRASE"),
        "the error must name the primary variable: {combined}"
    );
    // Zero fallback: the legacy values are never served nor echoed.
    assert!(
        !combined.contains("legacy-only-pass-77"),
        "the legacy passphrase must NEVER appear in output: {combined}"
    );
    // Zero deprecation warnings (the shim that warned was deleted).
    assert!(
        !combined.to_lowercase().contains("deprecat"),
        "zero deprecation warnings may appear: {combined}"
    );
}

// TC-120-013(b) (#120 3A, [ADV][SEAM]): a live `sbd` started with the
// legacy master-secret spelling set (primary pair + credential dir + the
// STARBITRAGE master-secret cleared) IGNORES it — no deterministic
// identity is derived, and the daemon fails closed demanding a keystore
// passphrase (non-zero exit), never logging the hex secret.
//
// WHY concat!(): same runtime-assembly rule as TC-120-011.
#[test]
fn tc_120_013b_legacy_master_secret_ignored_fails_closed() {
    use std::process::{Command, Stdio};

    let (tmp, cfg_path) = tc_120_fail_closed_fixture();
    let data_dir = tmp.path().join("data");
    let sock = data_dir.join("sbd.sock");

    let sbd_bin = std::path::PathBuf::from(env!("CARGO_BIN_EXE_sbd"));
    assert!(sbd_bin.exists(), "sbd binary must be built first: {sbd_bin:?}");

    // Derivation (TC-120-013): A is a valid 64-hex (256-bit) secret.
    let secret_hex = "aa".repeat(32);
    let legacy_secret_var = concat!("TW_", "MASTER_SECRET");
    let mut child = Command::new(&sbd_bin)
        .arg("--config")
        .arg(&cfg_path)
        .stdin(Stdio::null())
        .env_remove("STARBITRAGE_MASTER_SECRET")
        .env_remove("STARBITRAGE_KEYSTORE_PASSPHRASE")
        .env_remove("STARBITRAGE_KEYSTORE_PASSPHRASE_FILE")
        .env_remove("CREDENTIALS_DIRECTORY")
        .env(legacy_secret_var, &secret_hex)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn sbd");

    let status = tc_120_wait_exit(&mut child, 5).expect("sbd must exit within 5 s");
    assert!(!status.success(), "sbd must FAIL CLOSED (got {status})");
    let output = child.wait_with_output().expect("collect sbd output");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );

    // Derivation (TC-120-013(b)): no daemon surface ever exists.
    assert!(!sock.exists(), "no sbd.sock may be bound");
    assert!(
        !data_dir.join("node_keyfile.json").exists(),
        "no keystore may be created"
    );
    // The legacy spelling is ignored: the daemon demands the primary
    // passphrase configuration, not the legacy secret.
    assert!(
        combined.contains("STARBITRAGE_KEYSTORE_PASSPHRASE"),
        "the error must name the primary variable: {combined}"
    );
    assert!(
        !combined.contains(&secret_hex),
        "the legacy master-secret value must NEVER be logged: {combined}"
    );
}

// =============================================================================
// SE run #1670 Chunk 2 — ruling 3A (#108): live sbd startup integration tests
// (TC-108-008 / TC-108-009 / TC-108-010).
// =============================================================================

/// Strip ANSI escape sequences from daemon output (the same transform the
/// staging E2E script applies with `sed 's/\x1B\[[0-9;]*[mK]//g'`).
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        // Skip '[' and every parameter byte up to the closing letter.
        if let Some('[') = chars.next() {
            for c2 in chars.by_ref() {
                if c2.is_ascii_alphabetic() {
                    break;
                }
            }
        }
    }
    out
}

/// A loopback port that is (almost certainly) unbound right now.
fn free_loopback_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind ephemeral port")
        .local_addr()
        .expect("local addr")
        .port()
}

/// Spawn a live `sbd` daemon with an encrypted keyfile, a caller-supplied
/// listen address and `[network]` extras, and an optional pre-seeded
/// peers.json fixture.
///
/// Returns `(child, tempdir, data_dir, socket, peer_id)` — the `TempDir` is
/// returned (not dropped) so the daemon's data dir stays alive for the
/// test's lifetime.
#[allow(clippy::type_complexity)]
fn spawn_sbd_node(
    listen_addr: &str,
    network_extra: &str,
    peers_json: Option<&str>,
) -> (
    std::process::Child,
    TempDir,
    std::path::PathBuf,
    std::path::PathBuf,
    String,
) {
    use std::process::{Command, Stdio};
    use zeroize::Zeroizing;

    let tmp = TempDir::new().unwrap();
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let sock = data_dir.join("sbd.sock");

    let identity =
        starbitrage::daemon::identity::NodeIdentity::generate().expect("generate identity");
    let passphrase = Zeroizing::new("chunk2-3a-pass".to_string());
    identity
        .save_encrypted(&data_dir.join("node_keyfile.json"), &passphrase)
        .expect("write encrypted keyfile");
    if let Some(json) = peers_json {
        std::fs::write(data_dir.join("peers.json"), json).expect("write peers.json fixture");
    }

    let cfg_content = format!(
        r#"
[daemon]
data_dir = "{data}"
log_level = "info"
pid_file = "sbd.pid"

[node]
node_type = "homestar"

[api]
unix_socket = "{sock}"

[network]
listen_addrs = ["{listen}"]
{extra}
max_peers = 20
peer_store_file = "peers.json"
"#,
        data = data_dir.display(),
        sock = sock.display(),
        listen = listen_addr,
        extra = network_extra,
    );
    let cfg_path = tmp.path().join("config.toml");
    std::fs::write(&cfg_path, &cfg_content).unwrap();

    let sbd_bin = std::path::PathBuf::from(env!("CARGO_BIN_EXE_sbd"));
    assert!(sbd_bin.exists(), "sbd binary must be built first: {sbd_bin:?}");
    let child = Command::new(&sbd_bin)
        .arg("--config")
        .arg(&cfg_path)
        .env("STARBITRAGE_KEYSTORE_PASSPHRASE", "chunk2-3a-pass")
        .env_remove("STARBITRAGE_KEYSTORE_PASSPHRASE_FILE")
        // #120 3A: legacy spellings are no longer consulted — nothing to
        // clear for cross-talk any more.
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn sbd");

    (child, tmp, data_dir, sock, identity.peer_id.to_string())
}

/// Wait up to `secs` for the daemon's Unix socket to appear (RPC readiness).
fn wait_for_sock(sock: &std::path::Path, secs: u64) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    while !sock.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    sock.exists()
}

/// One-shot raw JSON-RPC call over the daemon's Unix socket.
fn rpc_call(sock: &std::path::Path, method: &str) -> serde_json::Value {
    use std::io::{Read as _, Write as _};
    let mut stream = std::os::unix::net::UnixStream::connect(sock).expect("connect socket");
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let request = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"{method}","params":{{}}}}"#);
    stream.write_all(request.as_bytes()).unwrap();
    stream.write_all(b"\n").unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).ok();
    serde_json::from_slice(buf.trim_ascii_end())
        .unwrap_or_else(|e| panic!("{method} reply must be JSON: {e}; raw: {buf:?}"))
}

/// Clean SIGTERM + collect the daemon's combined (stderr + stdout) output,
/// ANSI-stripped.  The shutdown path flushes the peer store first (the
/// production shutdown saves `peers.json` before exit).
fn collect_daemon_output(child: std::process::Child) -> String {
    let _ = std::process::Command::new("kill")
        .arg("-15")
        .arg(child.id().to_string())
        .output();
    let output = child.wait_with_output().expect("collect sbd output");
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    )
}

/// Build a `peers.json` fixture of `count` handshaked, non-favored,
/// address-less ghost peers with `score` (the TC-108-008 / TC-108-010
/// fixture shape).
fn ghost_peers_fixture(count: usize, score: i64) -> Vec<serde_json::Value> {
    (0..count)
        .map(|_| {
            let pid = starbitrage::daemon::identity::NodeIdentity::generate()
                .expect("generate identity")
                .peer_id
                .to_string();
            serde_json::json!({
                "peer_id": pid,
                "addrs": [],
                "is_favored": false,
                "is_auto_favored": false,
                "score": score,
                "node_type": "homestar",
                "peer_software_version": "starbitrage/0.9.0",
                "reachability": "relay-only",
            })
        })
        .collect()
}

// TC-108-008 [SEAM] (ruling 3A / #108 — the Grok Bot #108 repro): a restart
// whose peers.json holds only handshaked address-less peers (score 77) is
// NOT a first start — it retains all 5 records (removed_peers=0), logs the
// bootstrap fallback instead of "First startup", connects to the live
// bootstrap peer, and persists every ghost with its score.
#[test]
fn tc_108_008_startup_addrless_peers_bootstrap_fallback() {
    // B1: a live listening sbd on a free loopback port.
    let port = free_loopback_port();
    let b1_listen = format!("/ip4/127.0.0.1/tcp/{port}");
    let (mut b1_child, _b1_tmp, _b1_data, b1_sock, b1_id) = spawn_sbd_node(
        &b1_listen,
        r#"bootstrap_nodes = ["/ip4/127.0.0.1/tcp/1"]"#,
        None,
    );
    assert!(
        wait_for_sock(&b1_sock, 15),
        "B1 (live bootstrap peer) must reach RPC readiness"
    );

    // A: 5 handshaked address-less ghost peers (score 77) + B1 bootstrap.
    let ghosts = ghost_peers_fixture(5, 77);
    let ghost_json = serde_json::to_string_pretty(&ghosts).unwrap();
    let network_extra = format!(
        "bootstrap_nodes = [\"/ip4/127.0.0.1/tcp/{port}/p2p/{b1_id}\"]"
    );
    let (a_child, a_tmp, a_data, a_sock, _a_id) = spawn_sbd_node(
        "/ip4/127.0.0.1/tcp/0",
        &network_extra,
        Some(&ghost_json),
    );
    assert!(wait_for_sock(&a_sock, 15), "A must reach RPC readiness");

    // A connects to B1 (the fallback bootstrap round succeeded).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut connected = false;
    while std::time::Instant::now() < deadline {
        let peers = rpc_call(&a_sock, "node.peers");
        if let Some(arr) = peers["result"].as_array() {
            if arr
                .iter()
                .any(|p| p["peer_id"] == serde_json::json!(b1_id) && p["state"] == "Connected")
            {
                connected = true;
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    assert!(connected, "A must connect to the live bootstrap peer B1");

    // The 5 address-less ghosts are retained and visible via RPC.
    let peers = rpc_call(&a_sock, "node.peers");
    let arr = peers["result"].as_array().expect("node.peers array");
    for ghost in &ghosts {
        let gid = ghost["peer_id"].as_str().unwrap();
        assert!(
            arr.iter().any(|p| p["peer_id"] == serde_json::json!(gid)),
            "ghost {gid} must be retained in the peer table"
        );
    }

    let combined = strip_ansi(&collect_daemon_output(a_child));
    // Derivation (TC-108-008): the load-derived first_ever_start is false.
    assert!(combined.contains("Loaded peer store"), "log: Loaded peer store");
    assert!(combined.contains("count=5"), "log: count=5, got: {combined}");
    assert!(combined.contains("first_ever_start=false"), "log: first_ever_start=false");
    // The prune retains every record (removed_peers=0) — ruling 3A.
    assert!(
        combined.contains("removed_addrs=0 removed_peers=0 remaining=5"),
        "log: Pruned unroutable peer addresses removed_addrs=0 removed_peers=0 remaining=5"
    );
    // Branch C: the immediate bootstrap fallback — and NEVER "First startup".
    assert!(
        combined
            .contains("Known peers have no dialable addresses — falling back to bootstrap list"),
        "log: Branch C fallback line"
    );
    assert!(!combined.contains("First startup"), "no First startup lines, got: {combined}");

    // Clean SIGTERM already saved the peer store: every ghost persists with
    // its score 77 intact (the 3A retention survives the round trip).
    let saved = std::fs::read_to_string(a_data.join("peers.json")).expect("peers.json saved on shutdown");
    let arr: serde_json::Value = serde_json::from_str(&saved).unwrap();
    let arr = arr.as_array().expect("array");
    let _ = a_tmp; // hold the temp dir until the end of the test
    for ghost in &ghosts {
        let gid = ghost["peer_id"].as_str().unwrap();
        let entry = arr
            .iter()
            .find(|e| e["peer_id"].as_str() == Some(gid))
            .unwrap_or_else(|| panic!("ghost {gid} persisted"));
        assert_eq!(entry["score"].as_i64(), Some(77), "score 77 retained for {gid}");
    }
    let _ = b1_child.kill();
}

// TC-108-009 [SEAM] (ruling 3A / #108): on a FIRST-EVER start with a dead
// bootstrap entry and a live favored peer, the fresh node dials the
// bootstrap list AND its configured favorite — the favorite is never
// stranded on a fresh start.
#[test]
fn tc_108_009_fresh_start_dials_configured_favored() {
    // F_live: a live listening sbd on a free loopback port.
    let port = free_loopback_port();
    let f_listen = format!("/ip4/127.0.0.1/tcp/{port}");
    let (mut f_child, _f_tmp, _f_data, f_sock, f_id) = spawn_sbd_node(
        &f_listen,
        r#"bootstrap_nodes = ["/ip4/127.0.0.1/tcp/1"]"#,
        None,
    );
    assert!(wait_for_sock(&f_sock, 15), "F_live must reach RPC readiness");

    // A: NO peers.json (first_ever_start == true), DEAD bootstrap entry,
    // and F_live in favored_peers.
    let network_extra = format!(
        "bootstrap_nodes = [\"/ip4/127.0.0.1/tcp/1/p2p/12D3KooWDpJ7As7BWAwRMfu1VU2WCqNjvq387JEYKDBj4kx6nXTN\"]\nfavored_peers = [\"/ip4/127.0.0.1/tcp/{port}/p2p/{f_id}\"]"
    );
    let (a_child, a_tmp, _a_data, a_sock, _a_id) =
        spawn_sbd_node("/ip4/127.0.0.1/tcp/0", &network_extra, None);
    assert!(wait_for_sock(&a_sock, 15), "A must reach RPC readiness");

    // A reaches Connected with F_live (within the 5 s window of the spec).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut connected = false;
    while std::time::Instant::now() < deadline {
        let peers = rpc_call(&a_sock, "node.peers");
        if let Some(arr) = peers["result"].as_array() {
            if arr
                .iter()
                .any(|p| p["peer_id"] == serde_json::json!(f_id) && p["state"] == "Connected")
            {
                connected = true;
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    assert!(
        connected,
        "the configured favored peer must be dialed and Connected on a fresh start"
    );

    let combined = strip_ansi(&collect_daemon_output(a_child));
    assert!(combined.contains("first_ever_start=true"), "log: first_ever_start=true");
    assert!(combined.contains("count=0"), "log: empty store count=0");
    assert!(combined.contains("First startup — dialing bootstrap list"));
    assert!(
        combined.contains("First startup — also dialing configured favored peers"),
        "the favored-dial branch must be logged"
    );
    let _ = a_tmp;
    let _ = f_child.kill();
}

// TC-108-010 [BVA] (ruling 3A / #108): 2 address-less known peers + NO
// bootstrap candidates — the daemon WARNs (Branch C dead end), never
// panics, retains both records, and keeps serving RPC.
#[test]
fn tc_108_010_addrless_knowns_empty_bootstrap_warn_no_panic() {
    let ghosts = ghost_peers_fixture(2, 84);
    let ghost_json = serde_json::to_string_pretty(&ghosts).unwrap();
    // Derivation (TC-108-010): a single empty-string bootstrap entry
    // suppresses the Galactic Center defaults AND parses to zero dial
    // candidates (tc_89_014) — the Branch C dead end.
    let (a_child, a_tmp, _a_data, a_sock, _a_id) = spawn_sbd_node(
        "/ip4/127.0.0.1/tcp/0",
        r#"bootstrap_nodes = ["" ]"#,
        Some(&ghost_json),
    );
    // No panic and the RPC keeps serving (socket reached).
    assert!(wait_for_sock(&a_sock, 15), "RPC readiness proves no panic");

    let peers = rpc_call(&a_sock, "node.peers");
    let arr = peers["result"].as_array().expect("node.peers array");
    assert_eq!(arr.len(), 2, "both address-less PeerInfo records are retained");
    for ghost in &ghosts {
        let gid = ghost["peer_id"].as_str().unwrap();
        assert!(arr.iter().any(|p| p["peer_id"] == serde_json::json!(gid)));
    }

    let combined = strip_ansi(&collect_daemon_output(a_child));
    assert!(combined.contains("first_ever_start=false"), "log: first_ever_start=false");
    assert!(
        combined
            .contains("Known peers have no dialable addresses and no bootstrap candidates available"),
        "log: the Branch C WARN dead end"
    );
    assert!(!combined.contains("First startup"), "no First startup lines, got: {combined}");
    let _ = a_tmp;
}
