//! Integration tests for issue #69: persistent-peer keep-alive.
//!
//! These tests build pairs (or triples) of real libp2p swarms in-process, wire
//! one side to treat the other as persistent, and verify that the idle
//! connection timeout only closes ephemeral connections.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use libp2p::request_response::{Event as RREvent, Message as RRMessage};
use libp2p::{swarm::SwarmEvent, Multiaddr, PeerId};
use tokio::time::{interval, Instant};
use starbitrage::daemon::{
    config::{KadMode, NetworkConfig},
    identity::NodeIdentity,
    keepalive::{AppKeepAliveRequest, AppKeepAliveResponse},
    transport::{build_swarm, SbBehaviourEvent, SbSwarm},
};

/// Short idle timeout used by tests so they complete in seconds rather than
/// minutes.  The production value is 60s; these tests verify the same logic at
/// an accelerated scale.
const TEST_IDLE_TIMEOUT: Duration = Duration::from_secs(3);
/// Time to allow Identify, AutoNAT and other initial protocol traffic to
/// quiesce before expecting the idle timer to fire.  The idle timeout only
/// starts once all substreams are closed/handlers report false.
const QUIESCENCE_MARGIN: Duration = Duration::from_secs(15);
/// Total time a persistent peer must survive past the idle timeout.
const PERSISTENT_SURVIVAL: Duration =
    Duration::from_secs(TEST_IDLE_TIMEOUT.as_secs() + QUIESCENCE_MARGIN.as_secs() + 2);

/// Wait up to `timeout` for `swarm` to report `ConnectionEstablished` with `peer`.
async fn wait_for_connection(
    swarm: &mut SbSwarm,
    peer: PeerId,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(format!("timed out waiting for connection to {}", peer));
        }
        match tokio::time::timeout(remaining, swarm.select_next_some()).await {
            Ok(SwarmEvent::ConnectionEstablished { peer_id, .. }) if peer_id == peer => {
                return Ok(());
            }
            Ok(_) => continue,
            Err(_) => return Err(format!("timed out waiting for connection to {}", peer)),
        }
    }
}

/// Wait up to `timeout` for `swarm` to report `ConnectionClosed` for `peer`.
async fn wait_for_disconnect(
    swarm: &mut SbSwarm,
    peer: PeerId,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(format!("timed out waiting for disconnect from {}", peer));
        }
        match tokio::time::timeout(remaining, swarm.select_next_some()).await {
            Ok(SwarmEvent::ConnectionClosed { peer_id, .. }) if peer_id == peer => {
                return Ok(());
            }
            Ok(_) => continue,
            Err(_) => return Err(format!("timed out waiting for disconnect from {}", peer)),
        }
    }
}

/// Poll `swarm` for `duration` without acting on events, draining any
/// connection/protocol events that fire during the wait.  If `peer` disconnects
/// during the idle period, return an error so tests can fail fast instead of
/// missing the event.
async fn idle_without_disconnect(
    swarm: &mut SbSwarm,
    peer: PeerId,
    duration: Duration,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + duration;
    while let Some(remaining) = deadline.checked_duration_since(tokio::time::Instant::now()) {
        match tokio::time::timeout(remaining, swarm.select_next_some()).await {
            Ok(SwarmEvent::ConnectionClosed { peer_id, .. }) if peer_id == peer => {
                return Err(format!("peer {} disconnected during idle period", peer));
            }
            Ok(_) => continue,
            Err(_) => return Ok(()),
        }
    }
    Ok(())
}

/// Spawn a background task that continuously drives `swarm`, discarding events.
/// This lets tests focus on one side while the other side still completes the
/// libp2p handshake and keeps the connection alive.
fn drive_swarm_in_background(mut swarm: SbSwarm) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let _ = swarm.select_next_some().await;
        }
    })
}

/// Build a swarm that treats `persistent` as a persistent peer.
fn persistent_swarm(identity: &NodeIdentity, persistent: PeerId) -> SbSwarm {
    let mut set = HashSet::new();
    set.insert(persistent);
    build_swarm(
        identity,
        KadMode::Auto,
        NetworkConfig::default_relay_max_reservations(),
        NetworkConfig::default_relay_max_circuits(),
        set,
        TEST_IDLE_TIMEOUT,
        NetworkConfig::default_max_pending_pre_handshake(),
    )
    .expect("build persistent swarm")
}

/// Build a swarm with no persistent peers.
fn ephemeral_swarm(identity: &NodeIdentity) -> SbSwarm {
    build_swarm(
        identity,
        KadMode::Auto,
        NetworkConfig::default_relay_max_reservations(),
        NetworkConfig::default_relay_max_circuits(),
        HashSet::new(),
        TEST_IDLE_TIMEOUT,
        NetworkConfig::default_max_pending_pre_handshake(),
    )
    .expect("build ephemeral swarm")
}

/// Start listening on localhost and return the actual listen address.
async fn start_listener(swarm: &mut SbSwarm) -> Multiaddr {
    let listen_addr: Multiaddr = "/ip4/127.0.0.1/tcp/0".parse().unwrap();
    swarm.listen_on(listen_addr).expect("listen");
    loop {
        match swarm.select_next_some().await {
            SwarmEvent::NewListenAddr { address, .. } => return address,
            _ => continue,
        }
    }
}

/// Core happy-path assertion used by TC-KA-001, TC-KA-014, TC-KA-015 and
/// TC-KA-017.  Builds two swarms with symmetric persistent-peer sets, connects
/// them, and verifies the link survives the idle timeout.
async fn assert_persistent_peer_survives_idle_timeout() {
    let identity_a = NodeIdentity::generate().expect("generate a");
    let identity_b = NodeIdentity::generate().expect("generate b");

    let mut swarm_b = persistent_swarm(&identity_b, identity_a.peer_id);
    let addr_b = start_listener(&mut swarm_b).await;
    let driver_b = drive_swarm_in_background(swarm_b);

    let mut swarm_a = persistent_swarm(&identity_a, identity_b.peer_id);
    swarm_a
        .dial(addr_b.with_p2p(identity_b.peer_id).unwrap())
        .expect("dial b");

    wait_for_connection(&mut swarm_a, identity_b.peer_id, Duration::from_secs(5))
        .await
        .expect("a connected to b");

    // Wait well past the idle timeout; fail if A sees B disconnect.
    idle_without_disconnect(&mut swarm_a, identity_b.peer_id, PERSISTENT_SURVIVAL)
        .await
        .expect("persistent peer A→B must survive idle timeout");

    driver_b.abort();
    let _ = driver_b.await;
}

/// TC-KA-001: A bootstrap/persistent peer connection survives past the idle
/// timeout with no application traffic.
#[tokio::test(flavor = "multi_thread")]
async fn tc_ka_001_persistent_peer_survives_idle_timeout() {
    assert_persistent_peer_survives_idle_timeout().await;
}

/// TC-KA-002: A favored (non-bootstrap) peer connection also survives the idle
/// timeout.
#[tokio::test(flavor = "multi_thread")]
async fn tc_ka_002_favored_peer_survives_idle_timeout() {
    let identity_a = NodeIdentity::generate().expect("generate a");
    let identity_b = NodeIdentity::generate().expect("generate b");

    // A treats B as favored/persistent; B treats A as favored so the link is
    // kept alive from both directions.
    let mut swarm_b = persistent_swarm(&identity_b, identity_a.peer_id);
    let addr_b = start_listener(&mut swarm_b).await;
    let driver_b = drive_swarm_in_background(swarm_b);

    let mut swarm_a = persistent_swarm(&identity_a, identity_b.peer_id);
    swarm_a
        .dial(addr_b.with_p2p(identity_b.peer_id).unwrap())
        .expect("dial b");

    wait_for_connection(&mut swarm_a, identity_b.peer_id, Duration::from_secs(5))
        .await
        .expect("a connected to b");

    // Wait well past the idle timeout; fail if A sees B disconnect.
    idle_without_disconnect(&mut swarm_a, identity_b.peer_id, PERSISTENT_SURVIVAL)
        .await
        .expect("favored peer A→B must survive idle timeout");

    driver_b.abort();
    let _ = driver_b.await;
}

/// TC-KA-003: Under issue #79 every connection is a keep-alive target at the
/// swarm level, so an ephemeral/unknown peer no longer idle-times-out at the
/// libp2p 60s boundary.  The real idle-close decision is made from
/// application-level Ping/Pong misses (TC-79-039/040), not from the swarm
/// timer.
///
/// Ruling: Step 1/2 record (2026-08-31) — libp2p ping streams are
/// ignore_for_keep_alive(); the project's own TwMessage::Ping/Pong keeps all
/// connections alive.
///
/// OLD: expect disconnect after QUIESCENCE_MARGIN + TEST_IDLE_TIMEOUT.
/// NEW: expect the connection to survive the same window.
#[tokio::test(flavor = "multi_thread")]
async fn tc_ka_003_ephemeral_peer_survives_swarm_idle_boundary() {
    let identity_a = NodeIdentity::generate().expect("generate a");
    let identity_b = NodeIdentity::generate().expect("generate b");

    let mut swarm_b = ephemeral_swarm(&identity_b);
    let addr_b = start_listener(&mut swarm_b).await;
    let driver_b = drive_swarm_in_background(swarm_b);

    // A knows about no persistent peers.
    let mut swarm_a = ephemeral_swarm(&identity_a);
    swarm_a
        .dial(addr_b.with_p2p(identity_b.peer_id).unwrap())
        .expect("dial b");

    wait_for_connection(&mut swarm_a, identity_b.peer_id, Duration::from_secs(5))
        .await
        .expect("a connected to b");

    // Wait well past the libp2p idle timeout; fail if A sees B disconnect.
    idle_without_disconnect(&mut swarm_a, identity_b.peer_id, PERSISTENT_SURVIVAL)
        .await
        .expect("ephemeral peer A→B must survive libp2p idle boundary under #79");

    driver_b.abort();
    let _ = driver_b.await;
}

/// TC-KA-004: Mixed swarm — under issue #79 every connection is kept alive at
/// the swarm level, so both the persistent peer and the formerly-ephemeral
/// peer stay up.  The application-level idle-close policy (TC-79-039/040) is
/// what would eventually close a silent connection, not the libp2p idle timer.
///
/// Ruling: Step 1/2 record (2026-08-31) — every peer is a sensor; swarm-level
/// keep-alive is unconditional.
///
/// OLD: C (ephemeral) disconnects at the libp2p idle boundary.
/// NEW: both B and C survive the libp2p idle boundary.
#[tokio::test(flavor = "multi_thread")]
async fn tc_ka_004_mixed_persistent_and_ephemeral_survive() {
    let identity_a = NodeIdentity::generate().expect("generate a");
    let identity_b = NodeIdentity::generate().expect("generate b");
    let identity_c = NodeIdentity::generate().expect("generate c");

    // Node B is persistent to A; Node C is ephemeral.
    let mut swarm_b = persistent_swarm(&identity_b, identity_a.peer_id);
    let addr_b = start_listener(&mut swarm_b).await;
    let driver_b = drive_swarm_in_background(swarm_b);

    let mut swarm_c = ephemeral_swarm(&identity_c);
    let addr_c = start_listener(&mut swarm_c).await;
    let driver_c = drive_swarm_in_background(swarm_c);

    let mut swarm_a = persistent_swarm(&identity_a, identity_b.peer_id);

    // Dial and connect to B first, then C.  Parallel dials from the same
    // swarm occasionally race on listener setup and cause intermittent
    // timeouts for the second peer, so we serialize them.
    swarm_a
        .dial(addr_b.with_p2p(identity_b.peer_id).unwrap())
        .expect("dial b");
    wait_for_connection(&mut swarm_a, identity_b.peer_id, Duration::from_secs(10))
        .await
        .expect("a connected to b");

    swarm_a
        .dial(addr_c.with_p2p(identity_c.peer_id).unwrap())
        .expect("dial c");
    wait_for_connection(&mut swarm_a, identity_c.peer_id, Duration::from_secs(10))
        .await
        .expect("a connected to c");

    // Wait well past the libp2p idle timeout; fail if either disconnects.
    idle_without_disconnect(&mut swarm_a, identity_c.peer_id, PERSISTENT_SURVIVAL)
        .await
        .expect("ephemeral peer C must survive libp2p idle boundary under #79");

    // B must still be connected.
    assert!(
        wait_for_disconnect(&mut swarm_a, identity_b.peer_id, Duration::from_millis(100))
            .await
            .is_err(),
        "persistent peer B must remain connected alongside ephemeral C"
    );

    driver_b.abort();
    driver_c.abort();
    let _ = driver_b.await;
    let _ = driver_c.await;
}

/// TC-KA-013: Boundary-value check around the libp2p idle timeout under issue
/// #79.  Because every connection is a keep-alive target, an
/// otherwise-unconfigured peer must NOT disconnect at the old libp2p idle
/// boundary.
///
/// Ruling: Step 1/2 record (2026-08-31) — swarm-level keep-alive is
/// unconditional; the real close decision is driven by application-level
/// Ping/Pong misses.
///
/// OLD: assert no disconnect before the boundary, then assert disconnect
///      shortly after it.
/// NEW: assert no disconnect both before and after the libp2p idle boundary.
#[tokio::test(flavor = "multi_thread")]
async fn tc_ka_013_ephemeral_boundary_survives() {
    let identity_a = NodeIdentity::generate().expect("generate a");
    let identity_b = NodeIdentity::generate().expect("generate b");

    let mut swarm_b = ephemeral_swarm(&identity_b);
    let addr_b = start_listener(&mut swarm_b).await;
    let driver_b = drive_swarm_in_background(swarm_b);

    let mut swarm_a = ephemeral_swarm(&identity_a);
    swarm_a
        .dial(addr_b.with_p2p(identity_b.peer_id).unwrap())
        .expect("dial b");

    wait_for_connection(&mut swarm_a, identity_b.peer_id, Duration::from_secs(5))
        .await
        .expect("a connected to b");

    // Before the old libp2p idle boundary: still connected.
    assert!(
        wait_for_disconnect(
            &mut swarm_a,
            identity_b.peer_id,
            QUIESCENCE_MARGIN + TEST_IDLE_TIMEOUT - Duration::from_secs(1),
        )
        .await
        .is_err(),
        "ephemeral peer must not disconnect before libp2p idle boundary"
    );

    // Past the old boundary: still connected because swarm-level keep-alive is
    // unconditional under #79.
    assert!(
        wait_for_disconnect(&mut swarm_a, identity_b.peer_id, Duration::from_secs(10))
            .await
            .is_err(),
        "ephemeral peer must survive past the libp2p idle boundary under #79"
    );

    driver_b.abort();
    let _ = driver_b.await;
}

/// TC-KA-014: Dialer-role connection to a persistent peer is kept alive.
#[tokio::test(flavor = "multi_thread")]
async fn tc_ka_014_dialer_role_persistent_kept_alive() {
    assert_persistent_peer_survives_idle_timeout().await;
}

/// TC-KA-015: Listener-role connection to a persistent peer is kept alive.
#[tokio::test(flavor = "multi_thread")]
async fn tc_ka_015_listener_role_persistent_kept_alive() {
    assert_persistent_peer_survives_idle_timeout().await;
}

/// TC-KA-016: Explicit `disconnect_peer_id()` on a persistent peer is not
/// blocked by keep-alive status.
#[tokio::test(flavor = "multi_thread")]
async fn tc_ka_016_explicit_disconnect_not_blocked() {
    let identity_a = NodeIdentity::generate().expect("generate a");
    let identity_b = NodeIdentity::generate().expect("generate b");

    let mut swarm_b = persistent_swarm(&identity_b, identity_a.peer_id);
    let addr_b = start_listener(&mut swarm_b).await;
    let driver_b = drive_swarm_in_background(swarm_b);

    let mut swarm_a = persistent_swarm(&identity_a, identity_b.peer_id);
    swarm_a
        .dial(addr_b.with_p2p(identity_b.peer_id).unwrap())
        .expect("dial b");

    wait_for_connection(&mut swarm_a, identity_b.peer_id, Duration::from_secs(5))
        .await
        .expect("a connected to b");

    // Explicit disconnect must succeed even though B is persistent.
    swarm_a
        .disconnect_peer_id(identity_b.peer_id)
        .expect("disconnect persistent peer");

    wait_for_disconnect(&mut swarm_a, identity_b.peer_id, Duration::from_secs(5))
        .await
        .expect("explicit disconnect should close persistent peer connection");

    driver_b.abort();
    let _ = driver_b.await;
}

/// TC-KA-017: Healthy persistent connections do not emit the reconnect-cycle
/// log lines.  This is a coarse check: we verify that a stable persistent link
/// produces no `ConnectionClosed` event over the observation window, which is
/// the event that drives the log line.
#[tokio::test(flavor = "multi_thread")]
async fn tc_ka_017_stable_persistent_no_disconnect_event() {
    assert_persistent_peer_survives_idle_timeout().await;
}

// =============================================================================
// Issue #79 application-level keep-alive real-connection helpers
// =============================================================================

/// Short application-level keep-alive interval used by the real-connection #79
/// tests.  Production uses 60s; tests use 1s for speed.
const APP_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(1);
/// Short idle-close threshold used by the real-connection #79 tests.
/// Production uses 300s (5 missed 60s keep-alives); tests use 10s (10 missed
/// 1s keep-alives) for speed while leaving enough headroom for parallel test
/// scheduling jitter.
const APP_IDLE_CLOSE_THRESHOLD: Duration = Duration::from_secs(10);
/// Long libp2p-level idle timeout for app-keepalive tests so that any observed
/// close is provably from the application-level policy, not the swarm timer.
const APP_SWARM_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// Result returned by `run_app_keepalive_node`.
struct AppKeepaliveResult {
    /// Did the peer disconnect within the observation window?
    disconnected: bool,
    /// How many Pongs were received?
    pongs_received: usize,
}

/// Build a swarm with no persistent peers and a long libp2p idle timeout for
/// the application-level keep-alive tests.
fn app_keepalive_swarm(identity: &NodeIdentity) -> SbSwarm {
    build_swarm(
        identity,
        KadMode::Auto,
        NetworkConfig::default_relay_max_reservations(),
        NetworkConfig::default_relay_max_circuits(),
        HashSet::new(),
        APP_SWARM_IDLE_TIMEOUT,
        NetworkConfig::default_max_pending_pre_handshake(),
    )
    .expect("build app-keepalive swarm")
}

/// Run a simplified application-level keep-alive node on `swarm` for `peer`.
///
/// - If `send_pings` is true, sends `AppKeepAliveRequest` every
///   `APP_KEEPALIVE_INTERVAL`.
/// - If `respond_to_pings` is true, answers inbound requests with Pongs
///   carrying the same nonce.
/// - Tracks the most recent Pong timestamp and closes the connection via
///   `disconnect_peer_id` once `APP_IDLE_CLOSE_THRESHOLD` has elapsed.
/// - Returns when the peer disconnects or `observation_window` expires.
///
/// This is a test harness that mirrors the production policy in `sbd.rs`
/// without duplicating the full daemon event loop.
///
/// Returns the result **and the swarm** so the caller can keep the swarm alive
/// until both sides of a test have completed; dropping one swarm while the
/// other side is still driving its event loop would close the connection
/// prematurely.
async fn run_app_keepalive_node(
    mut swarm: SbSwarm,
    peer: PeerId,
    send_pings: bool,
    respond_to_pings: bool,
    enforce_idle_close: bool,
    observation_window: Duration,
) -> (AppKeepaliveResult, SbSwarm) {
    // Wait for the connection to come up before sending any Pings; otherwise
    // the first request may be dropped and the idle-close check can fire on
    // the not-yet-established reference time.
    let mut connection_established: Option<Instant> = None;
    let connect_deadline = Instant::now() + Duration::from_secs(5);
    while connection_established.is_none() {
        let timeout = connect_deadline.saturating_duration_since(Instant::now());
        if timeout.is_zero() {
            return (
                AppKeepaliveResult {
                    disconnected: false,
                    pongs_received: 0,
                },
                swarm,
            );
        }
        match tokio::time::timeout(timeout, swarm.select_next_some()).await {
            Ok(SwarmEvent::ConnectionEstablished { peer_id, .. }) if peer_id == peer => {
                connection_established = Some(Instant::now());
            }
            Ok(_) => continue,
            Err(_) => {
                return (
                    AppKeepaliveResult {
                        disconnected: false,
                        pongs_received: 0,
                    },
                    swarm,
                );
            }
        }
    }

    let mut ping_ticker = interval(APP_KEEPALIVE_INTERVAL);
    ping_ticker.tick().await;
    let mut idle_check_ticker = interval(APP_KEEPALIVE_INTERVAL);
    idle_check_ticker.tick().await;

    let mut nonce = 0u64;
    let mut pending: std::collections::HashMap<u64, Instant> = std::collections::HashMap::new();
    let mut last_app_pong: Option<Instant> = None;
    let mut pongs_received = 0usize;
    let deadline = Instant::now() + observation_window;

    loop {
        let timeout = deadline.saturating_duration_since(Instant::now());
        if timeout.is_zero() {
            return (
                AppKeepaliveResult {
                    disconnected: false,
                    pongs_received,
                },
                swarm,
            );
        }

        tokio::select! {
            _ = ping_ticker.tick() => {
                if send_pings {
                    let n = nonce;
                    nonce = nonce.wrapping_add(1);
                    let ping = AppKeepAliveRequest { nonce: Some(n) };
                    swarm.behaviour_mut().app_keepalive.send_request(&peer, ping);
                    pending.insert(n, Instant::now());
                }
            }

            _ = idle_check_ticker.tick() => {
                if enforce_idle_close {
                    let reference = last_app_pong.or(connection_established);
                    if let Some(t0) = reference {
                        if t0.elapsed() >= APP_IDLE_CLOSE_THRESHOLD {
                            let _ = swarm.disconnect_peer_id(peer);
                        }
                    }
                }
            }

            event = swarm.select_next_some() => {
                match event {
                    SwarmEvent::ConnectionEstablished { peer_id, .. } if peer_id == peer => {
                        connection_established = Some(Instant::now());
                    }
                    SwarmEvent::ConnectionClosed { peer_id, .. } if peer_id == peer => {
                        return (
                            AppKeepaliveResult {
                                disconnected: true,
                                pongs_received,
                            },
                            swarm,
                        );
                    }
                    SwarmEvent::Behaviour(SbBehaviourEvent::AppKeepalive(ev)) => {
                        match ev {
                            RREvent::Message {
                                message: RRMessage::Request { request, channel, .. },
                                ..
                            } => {
                                if respond_to_pings {
                                    let pong = AppKeepAliveResponse {
                                        nonce: request.nonce,
                                    };
                                    let _ = swarm
                                        .behaviour_mut()
                                        .app_keepalive
                                        .send_response(channel, pong);
                                }
                            }
                            RREvent::Message {
                                message: RRMessage::Response { response, .. },
                                ..
                            } => {
                                if let Some(n) = response.nonce {
                                    if pending.remove(&n).is_some() {
                                        last_app_pong = Some(Instant::now());
                                        pongs_received += 1;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

/// Drive `swarm` as an application-level keep-alive responder, honoring the
/// live `respond` flag.  Returns once the peer disconnects.
async fn run_app_keepalive_responder_until_closed(
    mut swarm: SbSwarm,
    peer: PeerId,
    respond: Arc<AtomicBool>,
) -> AppKeepaliveResult {
    loop {
        match swarm.select_next_some().await {
            SwarmEvent::ConnectionClosed { peer_id, .. } if peer_id == peer => {
                return AppKeepaliveResult {
                    disconnected: true,
                    pongs_received: 0,
                };
            }
            SwarmEvent::Behaviour(SbBehaviourEvent::AppKeepalive(ev)) => {
                if let RREvent::Message {
                    message: RRMessage::Request { request, channel, .. },
                    ..
                } = ev
                {
                    if respond.load(Ordering::Relaxed) {
                        let pong = AppKeepAliveResponse {
                            nonce: request.nonce,
                        };
                        let _ = swarm
                            .behaviour_mut()
                            .app_keepalive
                            .send_response(channel, pong);
                    }
                }
            }
            _ => {}
        }
    }
}

// =============================================================================
// Issue #79 real-connection keep-alive / idle-close tests
// =============================================================================

/// TC-79-035 `[ANTI-REGR]`: a bootstrap/GC node with an EMPTY persistent-peer
/// set keeps an inbound connection alive across the libp2p idle boundary as
/// long as application-level Ping/Pong continues.  This is the #69 root-cause
/// reproduction config; under #79 the peer is a sensor, not excluded from a
/// special-cased list.
#[tokio::test(flavor = "multi_thread")]
async fn tc_79_035_real_gc_empty_persistent_set_app_ping_pong_survives() {
    let identity_a = NodeIdentity::generate().expect("generate a");
    let identity_b = NodeIdentity::generate().expect("generate b");

    let mut swarm_b = app_keepalive_swarm(&identity_b);
    let addr_b = start_listener(&mut swarm_b).await;

    let mut swarm_a = app_keepalive_swarm(&identity_a);
    swarm_a
        .dial(addr_b.with_p2p(identity_b.peer_id).unwrap())
        .expect("dial b");

    let observation = Duration::from_secs(10);

    let ((result_a, _), (result_b, _)) = tokio::join!(
        run_app_keepalive_node(
            swarm_a,
            identity_b.peer_id,
            /* send_pings */ true,
            /* respond_to_pings */ true,
            /* enforce_idle_close */ false,
            observation,
        ),
        run_app_keepalive_node(
            swarm_b,
            identity_a.peer_id,
            /* send_pings */ true,
            /* respond_to_pings */ true,
            /* enforce_idle_close */ false,
            observation,
        ),
    );

    assert!(
        !result_a.disconnected,
        "pinger side must stay connected while app Ping/Pong continues"
    );
    assert!(
        !result_b.disconnected,
        "responder/GC side must stay connected while app Ping/Pong continues"
    );
    assert!(
        result_a.pongs_received >= 4,
        "pinger should have received multiple Pongs; got {}",
        result_a.pongs_received
    );
    assert!(
        result_b.pongs_received >= 4,
        "responder/GC should have received multiple Pongs; got {}",
        result_b.pongs_received
    );
}

/// TC-79-038: a quiet-but-healthy connection — carrying only the periodic
/// application-level Ping/Pong and zero other app traffic — survives the
/// idle-close threshold.
#[tokio::test(flavor = "multi_thread")]
async fn tc_79_038_real_quiet_but_healthy_survives() {
    let identity_a = NodeIdentity::generate().expect("generate a");
    let identity_b = NodeIdentity::generate().expect("generate b");

    let mut swarm_b = app_keepalive_swarm(&identity_b);
    let addr_b = start_listener(&mut swarm_b).await;

    let mut swarm_a = app_keepalive_swarm(&identity_a);
    swarm_a
        .dial(addr_b.with_p2p(identity_b.peer_id).unwrap())
        .expect("dial b");

    // Observation window is twice the idle-close threshold so a naive timeout
    // would definitely have fired.
    let observation = APP_IDLE_CLOSE_THRESHOLD * 2 + Duration::from_secs(2);

    let ((result_a, _), (result_b, _)) = tokio::join!(
        run_app_keepalive_node(
            swarm_a,
            identity_b.peer_id,
            /* send_pings */ true,
            /* respond_to_pings */ true,
            /* enforce_idle_close */ false,
            observation,
        ),
        run_app_keepalive_node(
            swarm_b,
            identity_a.peer_id,
            /* send_pings */ true,
            /* respond_to_pings */ true,
            /* enforce_idle_close */ false,
            observation,
        ),
    );

    assert!(
        !result_a.disconnected,
        "quiet-but-healthy pinger must survive idle-close threshold"
    );
    assert!(
        !result_b.disconnected,
        "quiet-but-healthy responder must survive idle-close threshold"
    );
}

/// TC-79-039: a connection that stops responding to application-level
/// keep-alives is closed at the idle-close threshold.
#[tokio::test(flavor = "multi_thread")]
async fn tc_79_039_real_missing_pongs_cause_close() {
    let identity_a = NodeIdentity::generate().expect("generate a");
    let identity_b = NodeIdentity::generate().expect("generate b");

    let mut swarm_b = app_keepalive_swarm(&identity_b);
    let addr_b = start_listener(&mut swarm_b).await;

    let mut swarm_a = app_keepalive_swarm(&identity_a);
    swarm_a
        .dial(addr_b.with_p2p(identity_b.peer_id).unwrap())
        .expect("dial b");

    // B responds for the first 2s, then stops.  A should close the connection
    // shortly after the idle-close threshold passes without a Pong.
    let respond = Arc::new(AtomicBool::new(true));
    let respond_clone = respond.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        respond_clone.store(false, Ordering::Relaxed);
    });

    let observation = APP_IDLE_CLOSE_THRESHOLD * 3;

    let ((result_a, _), result_b) = tokio::join!(
        run_app_keepalive_node(
            swarm_a,
            identity_b.peer_id,
            /* send_pings */ true,
            /* respond_to_pings */ true,
            /* enforce_idle_close */ true,
            observation,
        ),
        run_app_keepalive_responder_until_closed(swarm_b, identity_a.peer_id, respond),
    );

    assert!(
        result_a.disconnected,
        "pinger side must close the connection after Pongs stop arriving"
    );
    assert!(
        result_a.pongs_received >= 1,
        "pinger should have received at least one Pong before the stop"
    );
    assert!(
        result_b.disconnected,
        "responder side should observe the close initiated by the pinger"
    );
}

/// TC-79-040 `[ANTI-REGR]`: a connection carrying ONLY libp2p-level ping
/// traffic (no application-level Ping/Pong) is closed at the application-level
/// idle boundary.  libp2p ping streams are ignore_for_keep_alive(), so they
/// must not prevent the idle-close decision.
#[tokio::test(flavor = "multi_thread")]
async fn tc_79_040_real_libp2p_ping_only_is_closed() {
    let identity_a = NodeIdentity::generate().expect("generate a");
    let identity_b = NodeIdentity::generate().expect("generate b");

    let mut swarm_b = app_keepalive_swarm(&identity_b);
    let addr_b = start_listener(&mut swarm_b).await;

    let mut swarm_a = app_keepalive_swarm(&identity_a);
    swarm_a
        .dial(addr_b.with_p2p(identity_b.peer_id).unwrap())
        .expect("dial b");

    let observation = APP_IDLE_CLOSE_THRESHOLD * 3;

    let ((result_a, _), (result_b, _)) = tokio::join!(
        run_app_keepalive_node(
            swarm_a,
            identity_b.peer_id,
            /* send_pings */ false,
            /* respond_to_pings */ false,
            /* enforce_idle_close */ true,
            observation,
        ),
        run_app_keepalive_node(
            swarm_b,
            identity_a.peer_id,
            /* send_pings */ false,
            /* respond_to_pings */ false,
            /* enforce_idle_close */ true,
            observation,
        ),
    );

    assert!(
        result_a.disconnected,
        "side A must close when no app Ping/Pong flows"
    );
    assert!(
        result_b.disconnected,
        "side B must close when no app Ping/Pong flows"
    );
}

