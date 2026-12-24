//! Integration tests for issues #82 and #85 — runtime-mutable peer cap,
//! bandwidth-aware pruning, and bandwidth estimation/anomaly logging.
//!
//! These tests exercise the production wiring between `PeerManager` and
//! `BandwidthEstimator` rather than testing either module in isolation.

use std::time::{Duration, Instant};

use libp2p::PeerId;
use starbitrage::daemon::bandwidth::BandwidthEstimator;
use starbitrage::daemon::config::NetworkConfig;
use starbitrage::daemon::peers::{PeerManager, disconnect_reason};

fn make_peer() -> PeerId {
    libp2p::identity::Keypair::generate_ed25519()
        .public()
        .to_peer_id()
}

// TC-82-002 `[SEAM]`: cap recomputes automatically when effective bandwidth
// changes, via the real production wiring (`BandwidthEstimator` +
// `PeerManager::set_max_peers`).
#[test]
fn tc_82_002_cap_recomputes_via_bandwidth_wiring() {
    // Build a network config with default bandwidth settings.
    let mut cfg = NetworkConfig::default();
    cfg.available_default_mbps = 1.0;
    cfg.cap_recompute_window_secs = 30;
    cfg.min_settling_interval_secs = 0; // disable damping for this seam test

    let mut est = BandwidthEstimator::from_network_config(&cfg);
    let mut mgr = PeerManager::new(est.derived_cap());
    let initial_cap = mgr.max_peers();
    assert_eq!(initial_cap, 10, "1 Mbps * 10 = 10 peer cap");

    // Simulate a sustained burst that raises measured available bandwidth.
    // 10 Mbps over the 30-second window: 10 Mbps * 30 s = 300 Mb = 37.5 MB.
    est.observe_throughput(make_peer(), 37_500_000);
    let new_cap = est.recompute_cap().expect("cap should recompute");
    mgr.set_max_peers(new_cap);

    assert!(
        mgr.max_peers() > initial_cap,
        "cap should rise after bandwidth increase: {} -> {}",
        initial_cap,
        mgr.max_peers()
    );
}

// TC-85-009 `[E2E]`: a sustained drop in effective bandwidth triggers both
// the cap recompute (#85→#82 wiring) and the idle-gated prune-to-fit pass
// (#82), with favored-floor clamping behaving per the #82 ruling.
#[test]
fn tc_85_009_sustained_drop_triggers_cap_recompute_and_prune() {
    // Start with a generous configured budget; effective bandwidth is
    // deterministic because the budget is honored for cap derivation.
    let mut est = BandwidthEstimator::new(100.0, Some(100.0), 30, 0);
    let mut mgr = PeerManager::new(est.derived_cap());
    mgr.set_reserved_floor(50);

    let old = Instant::now() - Duration::from_secs(10);

    // Fill the cap with a mix of favored and ordinary peers.
    let mut favored = Vec::new();
    for i in 0..50 {
        let pid = make_peer();
        mgr.register_favored(pid);
        mgr.set_score(&pid, 100 + i as i32);
        mgr.set_last_seen(&pid, old);
        favored.push(pid);
    }
    let mut ordinary = Vec::new();
    for i in 0..50 {
        let pid = make_peer();
        mgr.register(pid);
        mgr.set_score(&pid, 100 + i as i32);
        mgr.set_last_seen(&pid, old);
        ordinary.push(pid);
    }
    assert_eq!(mgr.connected_count(), 100);

    // Sustained effective-bandwidth drop: lower the configured budget to 60
    // Mbps.  This exercises the full #85 measurement → #82 cap/prune wiring
    // without relying on non-deterministic network observations.
    est.set_budget(Some(4.0));
    let new_cap = est.recompute_cap().expect("cap should recompute on drop");
    assert!(
        new_cap < mgr.max_peers(),
        "cap should drop after bandwidth decrease: {} -> {}",
        mgr.max_peers(),
        new_cap
    );
    mgr.set_max_peers(new_cap);

    // Floor clamps to cap-1, leaving headroom.
    let effective_floor = mgr.effective_reserved_floor();
    assert!(effective_floor < new_cap, "effective floor must leave headroom");

    // Prune to fit, including surplus favored from the floor reduction.
    let notices = mgr.prune_to_cap(5);
    assert!(
        !notices.is_empty(),
        "prune pass must select peers after a sustained drop"
    );

    // Every prune notice must be a Disconnect with CAP_PRUNED reason, and the
    // notice must precede state change (state is Disconnecting here).
    for (pid, msg) in &notices {
        match msg {
            starbitrage::daemon::protocol::TwMessage::Disconnect(payload) => {
                assert_eq!(payload.reason, disconnect_reason::CAP_PRUNED);
            }
            other => panic!("expected Disconnect notice for {pid}, got {:?}", other),
        }
        assert!(
            mgr.get(pid).unwrap().state
                == starbitrage::daemon::peers::PeerConnectionState::Disconnecting,
            "peer must be Disconnecting after notice is generated"
        );
    }

    // Finalize the disconnects.
    for (pid, _) in &notices {
        mgr.finish_prune_disconnect(pid);
    }

    assert!(
        mgr.connected_count() <= mgr.max_peers(),
        "post-prune connected_count {} must not exceed cap {}",
        mgr.connected_count(),
        mgr.max_peers()
    );
}

// TC-89-036/036b `[E2E]`: repeated unchanged-cap recomputes (≥5 ticks) must
// never emit CAP_PRUNED notices or drop then re-rise the connected count,
// whether the GC peer is a configured favorite (a) or an ordinary peer (b).
// This is the exact Home↔GC regression scenario from issue #89.
#[test]
fn tc_89_036_unchanged_cap_recompute_does_not_prune_favored_gc() {
    run_unchanged_cap_stability_test(/* gc_is_favored */ true);
}

#[test]
fn tc_89_036b_unchanged_cap_recompute_does_not_prune_ordinary_gc() {
    run_unchanged_cap_stability_test(/* gc_is_favored */ false);
}

fn run_unchanged_cap_stability_test(gc_is_favored: bool) {
    let mut cfg = NetworkConfig::default();
    cfg.available_default_mbps = 1.0;
    cfg.cap_recompute_window_secs = 30;
    cfg.min_settling_interval_secs = 0; // disable damping so every tick recomputes
    cfg.active_defer_secs = 5;

    let mut est = BandwidthEstimator::from_network_config(&cfg);
    let mut mgr = PeerManager::new(est.derived_cap());
    assert_eq!(mgr.max_peers(), 10, "1 Mbps * 10 = 10 peer cap");

    let gc_peer = make_peer();
    if gc_is_favored {
        mgr.register_favored(gc_peer);
    } else {
        mgr.register(gc_peer);
    }
    mgr.set_last_seen(
        &gc_peer,
        Instant::now() - Duration::from_secs(cfg.active_defer_secs + 10),
    );

    // Fill the remaining 9 slots with idle ordinary peers.
    let mut others = Vec::new();
    for _ in 0..9 {
        let pid = make_peer();
        mgr.register(pid);
        mgr.set_last_seen(
            &pid,
            Instant::now() - Duration::from_secs(cfg.active_defer_secs + 10),
        );
        others.push(pid);
    }

    let initial_connected = mgr.connected_count();
    assert_eq!(initial_connected, 10);

    // Run 5+ cap-recompute ticks.  Because bandwidth is unchanged, the cap
    // stays at 10 and no overflow ever exists.
    for tick in 0..5 {
        let new_cap = est.recompute_cap().expect("cap should recompute");
        assert_eq!(new_cap, 10, "tick {tick}: cap must remain unchanged at 10");
        mgr.set_max_peers(new_cap);

        let notices = mgr.prune_to_cap(cfg.active_defer_secs);
        assert!(
            notices.is_empty(),
            "tick {tick}: unchanged cap must produce zero prune notices"
        );
        assert_eq!(
            mgr.connected_count(),
            initial_connected,
            "tick {tick}: connected_count must stay stable"
        );

        // The GC peer must never appear in a prune notice and must remain connected.
        assert!(
            mgr.get(&gc_peer).unwrap().state
                == starbitrage::daemon::peers::PeerConnectionState::Connected,
            "tick {tick}: GC peer must remain connected"
        );
        for (pid, msg) in &notices {
            match msg {
                starbitrage::daemon::protocol::TwMessage::Disconnect(payload) => {
                    assert_ne!(
                        payload.reason, disconnect_reason::CAP_PRUNED,
                        "tick {tick}: GC/any peer must not be CAP_PRUNED"
                    );
                }
                _ => {}
            }
            assert_ne!(*pid, gc_peer, "tick {tick}: GC peer must never be pruned");
        }
    }
}
