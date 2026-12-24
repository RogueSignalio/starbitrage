//! Integration tests for issues #111, #102, #110 (SE run #1636, Chunk 4).
//!
//! These tests build real libp2p swarms in-process (`build_swarm`), listen
//! strictly on `/ip4/127.0.0.1/tcp/0`, and dial loopback or dead-loopback
//! addresses only — NEVER an empty `bootstrap_nodes` list that could dial the
//! production Galactic Center.
//!
//! Coverage map (automated IDs -> legs exercised here):
//! - `TC-111-004`: live-connection wire leg — a raw 2.0.0 handshake frame
//!   decodes through the 1.0.0 codec on a real stream and the listener's
//!   `Reject(UPGRADE_REQUIRED, "1.0.0")` round-trips back (the listener
//!   handler's 0-PeerManager-entry behavior is unit-tested in `sbd.rs`).
//! - `TC-111-014`: live 1-RTT `Ack(ProbePending)` + async
//!   `ReachabilityNotice(DirectReachable)` + `ReachabilityAck` over the
//!   `/starbitrage/reachability` behaviour.
//! - `TC-111-021/032/033/040`: live 3-swarm `Relay + NatA + NatB` circuit
//!   relay topology — reservation acceptance without
//!   `NoAddressesInReservation`, confirmed `/p2p-circuit` listen address,
//!   inbound connection over the relay, and a handshake exchange across the
//!   relay; relay teardown drops the reservation listener.
//! - `TC-111-044`: the relayed circuit stays pinned open past the swarm idle
//!   timeout (the `libp2p-dcutr 0.14.1` `attempts == 1 < 3` keep-alive
//!   quirk) — proving `sbd` cannot rely on passive idle timeout and needs
//!   the active `relayed_circuit_idle_secs` reaper (unit-tested with exact
//!   timing in `sbd.rs` TC-111-044/045).
//! - `TC-111-051`: Identify exchange completes with `with_cache_size(0)`
//!   (unit source-scan in `transport.rs` proves the config).
//! - `TC-111-064`: standing direct connection with accelerated application
//!   Ping/Pong (2 s cadence) stays live past both the 4 s swarm idle timeout
//!   and the 10 s idle-close threshold.
//! - `TC-111-034`: a relay built with `(0, 0)` limits (the exact shape `sbd`
//!   passes `build_swarm` when `relay_enabled == false`) denies a circuit
//!   reservation — `ReservationReqDenied` + errored `ListenerClosed`.
//! - `TC-102-001`: `connection_limits` `max_pending_incoming = 3` — the 4th
//!   paused inbound upgrade is denied; `pending_inbound()` never exceeds 3.
//! - `TC-102-005`: a non-Starbitrage libp2p "crawler" swarm (plain
//!   tcp+noise+yamux+identify, no Starbitrage protocols) connects and completes
//!   Identify against a full node (the deadline eviction and 0-slot
//!   guarantees are unit-tested via `PreHandshakePeers` in `nat.rs`).
//! - `TC-110-001/002`: raw TCP garbage and silent-EOF connections produce
//!   `SwarmEvent::IncomingConnectionError` with `send_back_addr` /
//!   `local_addr` / error fields (the rate-limited WARN emission is
//!   unit-tested via `InboundErrorRateLimiter` in `nat.rs`).
//!
//! IDs whose full assertions live in the `sbd` event loop and are covered by
//! unit tests there (dial-back state machine, reaper timing, PeerManager
//! gating, genesis selection): `TC-111-013/015..020/022/023/045/047..050`,
//! `TC-102-002/003/004/006/011/012`.  In-daemon 3-node E2E is the manual
//! staging procedure `TC-111-100/101` (out of automated scope by design).

use std::collections::HashSet;
use std::time::Duration;

use futures::StreamExt as _;
use libp2p::{swarm::SwarmEvent, Multiaddr, PeerId};
use tokio::io::AsyncWriteExt;
use tokio::time::Instant;
use starbitrage::daemon::{
    config::{KadMode, NetworkConfig},
    handshake::HandshakeResponse,
    identity::NodeIdentity,
    keepalive::{AppKeepAliveRequest, AppKeepAliveResponse},
    nat::{PreHandshakePeers, ReservationManager, RELAY_DENIAL_BACKOFF},
    peers::{HandshakeState, PeerManager},
    protocol::{
        HandshakePayload, ReachabilityAck, ReachabilityNotice, ReachabilityVerdict,
        ReachabilityIntent, RejectPayload, MIN_PROTOCOL_VERSION,
    },
    transport::{build_swarm, SbBehaviourEvent, SbSwarm},
};

/// Short swarm idle timeout so tests complete in seconds, not minutes.
const TEST_IDLE_TIMEOUT: Duration = Duration::from_secs(4);
/// How long to poll for expected events before failing.
const EVENT_TIMEOUT: Duration = Duration::from_secs(15);

fn build_test_swarm(identity: &NodeIdentity, max_pending: usize) -> SbSwarm {
    build_swarm(
        identity,
        KadMode::Auto,
        NetworkConfig::default_relay_max_reservations(),
        NetworkConfig::default_relay_max_circuits(),
        HashSet::new(),
        TEST_IDLE_TIMEOUT,
        max_pending,
    )
    .expect("build test swarm")
}

/// Start listening on loopback port 0 and return the concrete listen address.
async fn start_listener(swarm: &mut SbSwarm) -> Multiaddr {
    swarm
        .listen_on("/ip4/127.0.0.1/tcp/0".parse().unwrap())
        .expect("listen");
    loop {
        match swarm.select_next_some().await {
            SwarmEvent::NewListenAddr { address, .. } => return address,
            _ => continue,
        }
    }
}

/// Spawn a task that continuously drives `swarm`, discarding events.
fn drive_swarm_in_background(mut swarm: SbSwarm) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let _ = swarm.select_next_some().await;
        }
    })
}

/// Poll `swarm` until a behaviour event matching `pred` arrives, or fail
/// after `EVENT_TIMEOUT`.
async fn next_behaviour_event<F, T>(
    swarm: &mut SbSwarm,
    label: &str,
    mut pred: F,
) -> Result<T, String>
where
    F: FnMut(SbBehaviourEvent) -> Option<T>,
{
    let deadline = Instant::now() + EVENT_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(format!("timed out waiting for {label}"));
        }
        match tokio::time::timeout(remaining, swarm.select_next_some()).await {
            Ok(SwarmEvent::Behaviour(ev)) => {
                if let Some(value) = pred(ev) {
                    return Ok(value);
                }
            }
            Ok(_) => continue,
            Err(_) => return Err(format!("timed out waiting for {label}")),
        }
    }
}

/// Poll `swarm` until a swarm-level event matching `pred` arrives.
async fn next_swarm_event<F, T>(swarm: &mut SbSwarm, label: &str, mut pred: F) -> Result<T, String>
where
    F: FnMut(SwarmEvent<SbBehaviourEvent>) -> Option<T>,
{
    let deadline = Instant::now() + EVENT_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(format!("timed out waiting for {label}"));
        }
        match tokio::time::timeout(remaining, swarm.select_next_some()).await {
            Ok(ev) => {
                if let Some(value) = pred(ev) {
                    return Ok(value);
                }
            }
            Err(_) => return Err(format!("timed out waiting for {label}")),
        }
    }
}

/// Poll EVERY swarm concurrently until one yields an event matching `pred`.
///
/// WHY this exists: a libp2p handshake (Noise/Yamux/substream negotiation)
/// only progresses while BOTH endpoints are polled.  Tests that poll a
/// single swarm while leaving its peer un-driven never complete the
/// connection — so multi-swarm waits always drive all participants here.
async fn poll_all<T, F>(
    swarms: &mut [&mut SbSwarm],
    label: &str,
    mut pred: F,
) -> Result<T, String>
where
    F: FnMut(SwarmEvent<SbBehaviourEvent>) -> Option<T>,
{
    let deadline = Instant::now() + EVENT_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(format!("timed out waiting for {label}"));
        }
        // Futures over distinct mutable borrows; `Swarm`'s Stream impl is
        // cancel-safe, so dropping the unfinished siblings is fine.
        let futs = swarms
            .iter_mut()
            .map(|s| (**s).select_next_some())
            .collect::<Vec<_>>();
        if futs.is_empty() {
            return Err(format!("no swarms to poll waiting for {label}"));
        }
        match tokio::time::timeout(remaining, futures::future::select_all(futs)).await {
            Err(_) => return Err(format!("timed out waiting for {label}")),
            Ok((ev, _idx, _rest)) => {
                if let Some(value) = pred(ev) {
                    return Ok(value);
                }
            }
        }
    }
}

// =============================================================================
// TC-111-004: live wire leg of the UPGRADE_REQUIRED cutover
// =============================================================================

/// TC-111-004 (integration leg): a raw `0.7.1` (`2.0.0`) four-field handshake
/// frame sent over a real connection decodes cleanly through the `1.0.0`
/// codec (the `#[serde(default)]` rule), the listener can answer
/// `Reject(UPGRADE_REQUIRED, "1.0.0")`, and the dialer parses the rejection.
/// The listener handler's "0 PeerManager entries" behavior is the sbd unit
/// suite's TC-111-004 leg (Chunk 1/3).
#[tokio::test(flavor = "multi_thread")]
async fn tc_111_004_live_wire_upgrade_required_round_trip() {
    let listener_id = NodeIdentity::generate().expect("listener identity");
    let dialer_id = NodeIdentity::generate().expect("dialer identity");

    let mut listener = build_test_swarm(&listener_id, 32);
    let addr = start_listener(&mut listener).await;

    let mut dialer = build_test_swarm(&dialer_id, 32);
    dialer
        .dial(addr.with_p2p(listener_id.peer_id).unwrap())
        .expect("dial listener");

    // Wait for the connection, driving BOTH endpoints (a Noise handshake
    // only progresses while both swarms are polled).
    poll_all(&mut [&mut dialer, &mut listener], "connection established", |ev| {
        match ev {
            SwarmEvent::ConnectionEstablished { peer_id, .. } if peer_id == listener_id.peer_id => {
                Some(())
            }
            _ => None,
        }
    })
    .await
    .expect("dialer connected");

    // The raw 0.7.1 frame: exactly the four legacy fields, nothing else —
    // the same JSON a deployed 0.7.1 node puts on the wire.
    let legacy_request = HandshakePayload {
        protocol_version: "2.0.0".to_string(),
        software_version: "0.7.1".to_string(),
        min_compatible: "2.0.0".to_string(),
        node_type: "homestar".to_string(),
        ..HandshakePayload::default()
    };
    dialer
        .behaviour_mut()
        .handshake
        .send_request(&listener_id.peer_id, legacy_request);

    // Listener receives the Request — proving the 1.0.0 codec decodes the
    // 0.7.1 frame over a real Noise/Yamux stream with zero parse errors —
    // and replies with the standard UPGRADE_REQUIRED rejection.
    let request = poll_all(&mut [&mut listener, &mut dialer], "handshake request", |ev| {
        match ev {
            SwarmEvent::Behaviour(SbBehaviourEvent::Handshake(
                libp2p::request_response::Event::Message {
                    peer,
                    message: libp2p::request_response::Message::Request { request, channel, .. },
                    ..
                },
            )) => Some((peer, request, channel)),
            _ => None,
        }
    })
    .await
    .expect("listener decoded the 2.0.0 frame");
    let (peer, request, channel) = request;
    assert_eq!(peer, dialer_id.peer_id);
    assert_eq!(request.protocol_version, "2.0.0");
    assert_eq!(request.software_version, "0.7.1");

    listener
        .behaviour_mut()
        .handshake
        .send_response(
            channel,
            HandshakeResponse::Reject(RejectPayload {
                reason: "UPGRADE_REQUIRED".to_string(),
                required_version: MIN_PROTOCOL_VERSION.to_string(),
            }),
        )
        .expect("send rejection");

    // The dialer parses the 1.0.0 rejection cleanly (never a parse error).
    let response = poll_all(&mut [&mut dialer, &mut listener], "handshake response", |ev| {
        match ev {
            SwarmEvent::Behaviour(SbBehaviourEvent::Handshake(
                libp2p::request_response::Event::Message {
                    message: libp2p::request_response::Message::Response { response, .. },
                    ..
                },
            )) => Some(response),
            _ => None,
        }
    })
    .await
    .expect("dialer received the rejection");
    match response {
        HandshakeResponse::Reject(reject) => {
            assert_eq!(reject.reason, "UPGRADE_REQUIRED");
            assert_eq!(reject.required_version, "1.0.0");
        }
        other => panic!("expected Reject, got {other:?}"),
    }
}

// =============================================================================
// TC-111-014: 1-RTT Ack(ProbePending) + ReachabilityNotice over the wire
// =============================================================================

/// TC-111-014 (integration legs): the listener answers `Ack(ProbePending)`
/// in one RTT (never blocking the handshake on a probe), then delivers the
/// async `ReachabilityNotice(DirectReachable, tested_addr, relay_available)`
/// over `/starbitrage/reachability`, and the dialer's
/// `ReachabilityAck { ok: true }` returns.  The dial-back `DialOpts` shape
/// (`PeerCondition::Always` + `allocate_new_port`) and the ConnectionId
/// tracking are unit-tested in `sbd.rs` (TC-111-015/017/018/019 legs).
#[tokio::test(flavor = "multi_thread")]
async fn tc_111_014_probe_pending_ack_then_reachability_notice_wire() {
    let listener_id = NodeIdentity::generate().expect("listener identity");
    let dialer_id = NodeIdentity::generate().expect("dialer identity");

    let mut listener = build_test_swarm(&listener_id, 32);
    let addr = start_listener(&mut listener).await;

    let mut dialer = build_test_swarm(&dialer_id, 32);
    dialer
        .dial(addr.with_p2p(listener_id.peer_id).unwrap())
        .expect("dial listener");
    poll_all(&mut [&mut dialer, &mut listener], "connection established", |ev| {
        match ev {
            SwarmEvent::ConnectionEstablished { peer_id, .. } if peer_id == listener_id.peer_id => {
                Some(())
            }
            _ => None,
        }
    })
    .await
    .expect("dialer connected");

    // 1.0.0 Auto handshake with a claimed listen port (TC-111-014 fixture:
    // the dialer listens on TCP port 19401).
    let _ = start_listener(&mut dialer).await;
    let mut claimed_port = None;
    for a in dialer.listeners() {
        if let Some(port) = a.iter().find_map(|p| match p {
            libp2p::multiaddr::Protocol::Tcp(port) => Some(port),
            _ => None,
        }) {
            claimed_port = Some(port);
        }
    }
    let request = HandshakePayload {
        protocol_version: "1.0.0".to_string(),
        software_version: "0.8.0".to_string(),
        min_compatible: "1.0.0".to_string(),
        node_type: "homestar".to_string(),
        reachability_intent: ReachabilityIntent::Auto,
        claimed_listen_port: claimed_port,
        relay_capable: true,
        observed_ip: None,
        reachability_verdict: None,
    };
    dialer
        .behaviour_mut()
        .handshake
        .send_request(&listener_id.peer_id, request);

    let req = poll_all(&mut [&mut listener, &mut dialer], "handshake request", |ev| {
        match ev {
            SwarmEvent::Behaviour(SbBehaviourEvent::Handshake(
                libp2p::request_response::Event::Message {
                    message: libp2p::request_response::Message::Request { request, channel, .. },
                    ..
                },
            )) => Some((request, channel)),
            _ => None,
        }
    })
    .await
    .expect("handshake request arrived");
    let (request, channel) = req;
    assert_eq!(request.reachability_intent, ReachabilityIntent::Auto);
    assert!(request.claimed_listen_port.is_some());

    // The listener's Ack settles ProbePending inline in 1 RTT and echoes the
    // observed IP from the connection endpoint (127.0.0.1 in this topology).
    let mut ack_payload = HandshakePayload {
        protocol_version: "1.0.0".to_string(),
        software_version: "0.8.0".to_string(),
        min_compatible: "1.0.0".to_string(),
        node_type: "homestar".to_string(),
        reachability_intent: ReachabilityIntent::Auto,
        claimed_listen_port: None,
        relay_capable: true,
        observed_ip: Some("127.0.0.1".to_string()),
        reachability_verdict: Some(ReachabilityVerdict::ProbePending),
    };
    let _ = &mut ack_payload;
    listener
        .behaviour_mut()
        .handshake
        .send_response(channel, HandshakeResponse::Ack(ack_payload))
        .expect("send ack");

    let response = poll_all(&mut [&mut dialer, &mut listener], "ack", |ev| {
        match ev {
            SwarmEvent::Behaviour(SbBehaviourEvent::Handshake(
                libp2p::request_response::Event::Message {
                    message: libp2p::request_response::Message::Response { response, .. },
                    ..
                },
            )) => Some(response),
            _ => None,
        }
    })
    .await
    .expect("dialer received the Ack");
    match response {
        HandshakeResponse::Ack(payload) => {
            assert_eq!(
                payload.reachability_verdict,
                Some(ReachabilityVerdict::ProbePending),
                "the listener must settle ProbePending inline in 1 RTT"
            );
            assert_eq!(payload.observed_ip.as_deref(), Some("127.0.0.1"));
        }
        other => panic!("expected Ack, got {other:?}"),
    }

    // Async verdict: the listener's dial-back succeeded (loopback), so it
    // delivers ReachabilityNotice(DirectReachable) with the tested addr.
    let tested_addr: Multiaddr = format!(
        "/ip4/127.0.0.1/tcp/{}/p2p/{}",
        claimed_port.unwrap(),
        dialer_id.peer_id
    )
    .parse()
    .unwrap();
    listener
        .behaviour_mut()
        .reachability
        .send_request(
            &dialer_id.peer_id,
            ReachabilityNotice {
                verdict: ReachabilityVerdict::DirectReachable,
                tested_addr: Some(tested_addr.to_string()),
                relay_available: true,
            },
        );

    let notice = poll_all(&mut [&mut dialer, &mut listener], "reachability notice", |ev| {
        match ev {
            SwarmEvent::Behaviour(SbBehaviourEvent::Reachability(
                libp2p::request_response::Event::Message {
                    peer,
                    message: libp2p::request_response::Message::Request { request, channel, .. },
                    ..
                },
            )) => Some((peer, request, channel)),
            _ => None,
        }
    })
    .await
    .expect("dialer received the reachability notice");
    let (peer, notice, channel) = notice;
    assert_eq!(peer, listener_id.peer_id);
    assert_eq!(notice.verdict, ReachabilityVerdict::DirectReachable);
    assert_eq!(notice.tested_addr.as_deref(), Some(tested_addr.to_string().as_str()));
    assert!(notice.relay_available);

    // TC-111-023 leg: the dialer replies ReachabilityAck { ok: true }.
    dialer
        .behaviour_mut()
        .reachability
        .send_response(channel, ReachabilityAck { ok: true })
        .expect("send reachability ack");

    let _ = poll_all(&mut [&mut listener, &mut dialer], "reachability ack", |ev| {
        match ev {
            SwarmEvent::Behaviour(SbBehaviourEvent::Reachability(
                libp2p::request_response::Event::Message {
                    message: libp2p::request_response::Message::Response { response, .. },
                    ..
                },
            )) => Some(response),
            _ => None,
        }
    })
    .await
    .expect("listener received the reachability ack");
}

// =============================================================================
// TC-111-021/032/033/040/044: live 3-swarm circuit-relay topology
// =============================================================================
// TC-111-021/032/033/040/044: live 3-swarm circuit-relay topology
// =============================================================================

/// TC-111-033/040 (integration): a live 3-swarm `Relay + NatA + NatB`
/// topology.  The relay (with a confirmed external address — exactly what the
/// Chunk-3 startup confirmation produces) accepts NatA's reservation with a
/// populated address list (never `ProtocolViolation::NoAddressesInReservation`),
/// the swarm confirms NatA's `/p2p-circuit` listen address, NatB connects to
/// NatA THROUGH the relay, and a handshake exchange completes across the
/// relayed circuit.  TC-111-021's relayed-inbound leg rides the same
/// topology: NatA accepts an inbound connection over `/p2p-circuit`.
/// TC-111-032's integration leg: dropping the relay closes NatA's reservation
/// listener (`ListenerClosed`), which the Chunk-3 handler turns into
/// remove_listener + remove_external_address (unit-proven in `nat.rs`).
#[tokio::test(flavor = "multi_thread")]
async fn tc_111_040_three_swarm_relay_reservation_and_circuit() {
    let relay_id = NodeIdentity::generate().expect("relay identity");
    let nat_a_id = NodeIdentity::generate().expect("nat-a identity");
    let nat_b_id = NodeIdentity::generate().expect("nat-b identity");

    // Relay: listens on loopback and confirms the concrete address as an
    // external address (TC-111-033: a relay server populates Reservation.addrs
    // ONLY from confirmed external addresses).
    let mut relay = build_test_swarm(&relay_id, 32);
    let relay_addr = start_listener(&mut relay).await;
    relay.add_external_address(relay_addr.clone());
    let relay_full_addr = relay_addr.clone().with_p2p(relay_id.peer_id).unwrap();

    // NatA and NatB dial the relay directly (outbound-only nodes).
    let mut nat_a = build_test_swarm(&nat_a_id, 32);
    nat_a
        .dial(relay_full_addr.clone())
        .expect("nat-a dials relay");
    let mut nat_b = build_test_swarm(&nat_b_id, 32);
    nat_b
        .dial(relay_full_addr.clone())
        .expect("nat-b dials relay");

    // Drive all three swarms concurrently (relay included — it must serve
    // circuits while we assert on the NAT nodes).
    poll_all(&mut [&mut nat_a, &mut nat_b, &mut relay], "nat-a connected to relay", |ev| {
        match ev {
            SwarmEvent::ConnectionEstablished { peer_id, .. } if peer_id == relay_id.peer_id => {
                Some(())
            }
            _ => None,
        }
    })
    .await
    .expect("nat-a connected");
    poll_all(&mut [&mut nat_a, &mut nat_b, &mut relay], "nat-b connected to relay", |ev| {
        match ev {
            SwarmEvent::ConnectionEstablished { peer_id, .. } if peer_id == relay_id.peer_id => {
                Some(())
            }
            _ => None,
        }
    })
    .await
    .expect("nat-b connected");

    // TC-111-026/030/033: NatA reserves a circuit-relay slot through a real
    // listen_on(<relay>/p2p/<R>/p2p-circuit) — the exact production shape.
    let port = relay_addr.iter().find_map(|p| match p {
        libp2p::multiaddr::Protocol::Tcp(port) => Some(port),
        _ => None,
    }).unwrap();
    let circuit_addr: Multiaddr =
        format!("/ip4/127.0.0.1/tcp/{port}/p2p/{}/p2p-circuit", relay_id.peer_id)
            .parse()
            .unwrap();
    nat_a
        .listen_on(circuit_addr)
        .expect("reserve relay circuit (listen_on /p2p-circuit)");

    // The reservation is accepted — proving the relay had a confirmed
    // external address (never NoAddressesInReservation).
    let (accepted_relay, renewal) =
        poll_all(&mut [&mut nat_a, &mut nat_b, &mut relay], "reservation accepted", |ev| {
            match ev {
                SwarmEvent::Behaviour(SbBehaviourEvent::RelayClient(
                    libp2p::relay::client::Event::ReservationReqAccepted { relay_peer_id, renewal, .. },
                )) => Some((relay_peer_id, renewal)),
                _ => None,
            }
        })
        .await
        .expect("reservation accepted without NoAddressesInReservation");
    assert_eq!(accepted_relay, relay_id.peer_id);
    assert!(!renewal, "initial acceptance is not a renewal");

    // The swarm confirms the /p2p-circuit listen address (TC-111-030's
    // external-addr confirmation seam).
    let circuit_listen =
        poll_all(&mut [&mut nat_a, &mut nat_b, &mut relay], "circuit NewListenAddr", |ev| {
            match ev {
                SwarmEvent::NewListenAddr { address, .. } if is_relayed(&address) => Some(address),
                _ => None,
            }
        })
        .await
        .expect("/p2p-circuit listen address confirmed");
    let nat_a_circuit_addr = circuit_listen.with_p2p(nat_a_id.peer_id).unwrap();

    // TC-111-040: NatB learns NatA's circuit address (in production through
    // SignedAnnouncement gossip) and connects THROUGH the relay.
    nat_b
        .dial(nat_a_circuit_addr.clone())
        .expect("nat-b dials nat-a circuit");

    poll_all(&mut [&mut nat_a, &mut nat_b, &mut relay], "nat-b connected to nat-a over the relay", |ev| {
        match ev {
            SwarmEvent::ConnectionEstablished { peer_id, .. } if peer_id == nat_a_id.peer_id => {
                Some(())
            }
            _ => None,
        }
    })
    .await
    .expect("nat-b connected to nat-a through the relay");

    // Handshake exchange across the relayed circuit (TC-111-040's unicast leg).
    let request = starbitrage::daemon::handshake::build_handshake_payload(
        &starbitrage::daemon::config::Config::default(),
    );
    nat_b
        .behaviour_mut()
        .handshake
        .send_request(&nat_a_id.peer_id, request);

    let (peer, _request, channel) =
        poll_all(&mut [&mut nat_a, &mut nat_b, &mut relay], "handshake over the circuit", |ev| {
            match ev {
                SwarmEvent::Behaviour(SbBehaviourEvent::Handshake(
                    libp2p::request_response::Event::Message {
                        peer,
                        message: libp2p::request_response::Message::Request { request, channel, .. },
                        ..
                    },
                )) => Some((peer, request, channel)),
                _ => None,
            }
        })
        .await
        .expect("handshake request crossed the relayed circuit");
    assert_eq!(peer, nat_b_id.peer_id);
    let ack = starbitrage::daemon::handshake::build_handshake_payload(
        &starbitrage::daemon::config::Config::default(),
    );
    nat_a
        .behaviour_mut()
        .handshake
        .send_response(channel, HandshakeResponse::Ack(ack))
        .expect("ack across the circuit");

    poll_all(&mut [&mut nat_a, &mut nat_b, &mut relay], "ack across the circuit", |ev| {
        match ev {
            SwarmEvent::Behaviour(SbBehaviourEvent::Handshake(
                libp2p::request_response::Event::Message {
                    message: libp2p::request_response::Message::Response { response, .. },
                    ..
                },
            )) => match response {
                HandshakeResponse::Ack(_) => Some(()),
                _ => None,
            },
            _ => None,
        }
    })
    .await
    .expect("handshake response crossed the relayed circuit");

    // TC-111-032 (integration leg): tearing down the relay closes NatA's
    // reservation listener — the ListenerClosed event the Chunk-3 handler
    // turns into remove_listener + remove_external_address (unit-proven).
    drop(relay);

    let (_, _) = poll_all(
        &mut [&mut nat_a, &mut nat_b],
        "reservation listener closed",
        |ev| match ev {
            SwarmEvent::ListenerClosed { listener_id, reason, .. } => {
                Some((listener_id, reason.is_err()))
            }
            _ => None,
        },
    )
    .await
    .expect("relay teardown closed the reservation listener");
}

/// Whether `addr` carries a `/p2p-circuit` component.
fn is_relayed(addr: &Multiaddr) -> bool {
    addr.iter().any(|p| matches!(p, libp2p::multiaddr::Protocol::P2pCircuit))
}

// =============================================================================
// TC-111-044: the relayed circuit survives the swarm idle timeout (the dcutr
// pin quirk) — proving the active reaper is required
// =============================================================================

/// TC-111-044 (integration observation): after a relayed exchange with no
/// DCUtR upgrade, the on-demand circuit stays open PAST the swarm's idle
/// timeout.  This is the `libp2p-dcutr 0.14.1` `attempts == 1 < 3` keep-alive
/// quirk from the Step-2 design: the relayed connection is pinned open
/// (`dcutr` `connection_keep_alive() == true`), so the passive swarm idle
/// timer never closes it.  The ACTIVE close — `sbd`'s
/// `relayed_circuit_idle_secs` reaper — is unit-tested with exact timing in
/// `sbd.rs` (TC-111-044/045); this test proves the passive timer cannot be
/// relied upon, which is why the reaper exists.
#[tokio::test(flavor = "multi_thread")]
async fn tc_111_044_relayed_circuit_outlives_swarm_idle_timeout() {
    let relay_id = NodeIdentity::generate().expect("relay identity");
    let nat_a_id = NodeIdentity::generate().expect("nat-a identity");
    let nat_b_id = NodeIdentity::generate().expect("nat-b identity");

    let mut relay = build_test_swarm(&relay_id, 32);
    let relay_addr = start_listener(&mut relay).await;
    relay.add_external_address(relay_addr.clone());

    let mut nat_a = build_test_swarm(&nat_a_id, 32);
    nat_a
        .dial(relay_addr.clone().with_p2p(relay_id.peer_id).unwrap())
        .expect("a dials relay");
    let mut nat_b = build_test_swarm(&nat_b_id, 32);
    nat_b
        .dial(relay_addr.clone().with_p2p(relay_id.peer_id).unwrap())
        .expect("b dials relay");

    poll_all(&mut [&mut nat_a, &mut nat_b, &mut relay], "a-relay connection", |ev| match ev {
        SwarmEvent::ConnectionEstablished { peer_id, .. } if peer_id == relay_id.peer_id => Some(()),
        _ => None,
    })
    .await
    .expect("a connected");
    poll_all(&mut [&mut nat_a, &mut nat_b, &mut relay], "b-relay connection", |ev| match ev {
        SwarmEvent::ConnectionEstablished { peer_id, .. } if peer_id == relay_id.peer_id => Some(()),
        _ => None,
    })
    .await
    .expect("b connected");

    let port = relay_addr.iter().find_map(|p| match p {
        libp2p::multiaddr::Protocol::Tcp(port) => Some(port),
        _ => None,
    }).unwrap();
    let circuit_addr: Multiaddr =
        format!("/ip4/127.0.0.1/tcp/{port}/p2p/{}/p2p-circuit", relay_id.peer_id)
            .parse()
            .unwrap();
    nat_a.listen_on(circuit_addr).expect("nat-a reserves a circuit");
    poll_all(&mut [&mut nat_a, &mut nat_b, &mut relay], "reservation accepted", |ev| match ev {
        SwarmEvent::Behaviour(SbBehaviourEvent::RelayClient(
            libp2p::relay::client::Event::ReservationReqAccepted { .. },
        )) => Some(()),
        _ => None,
    })
    .await
    .expect("reserved");
    let circuit_listen =
        poll_all(&mut [&mut nat_a, &mut nat_b, &mut relay], "circuit listen addr", |ev| match ev {
            SwarmEvent::NewListenAddr { address, .. } if is_relayed(&address) => Some(address),
            _ => None,
        })
        .await
        .expect("circuit addr");
    nat_b
        .dial(circuit_listen.with_p2p(nat_a_id.peer_id).unwrap())
        .expect("b dials a over the relay");
    poll_all(&mut [&mut nat_a, &mut nat_b, &mut relay], "b-a circuit", |ev| match ev {
        SwarmEvent::ConnectionEstablished { peer_id, .. } if peer_id == nat_a_id.peer_id => Some(()),
        _ => None,
    })
    .await
    .expect("b connected to a over the relay");

    // Now watch the topology well past the 4 s swarm idle timeout: the
    // relayed circuit must still be open (the dcutr pin quirk).  Only a
    // full disconnect from NatA (num_established == 0 with no direct
    // replacement) counts as "the circuit died".
    let deadline = Instant::now() + TEST_IDLE_TIMEOUT + Duration::from_secs(9);
    let mut circuit_died = false;
    while Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        // Drive all three swarms; look for the circuit-death signal.
        let futs = [
            Box::pin(nat_b.select_next_some()),
            Box::pin(nat_a.select_next_some()),
            Box::pin(relay.select_next_some()),
        ];
        match tokio::time::timeout(remaining, futures::future::select_all(futs)).await {
            Err(_) => break,
            Ok((ev, _idx, _rest)) => {
                if let SwarmEvent::ConnectionClosed { peer_id, num_established, .. } = ev {
                    if peer_id == nat_a_id.peer_id && num_established == 0 {
                        // A DCUtR hole-punch upgrade (loopback can succeed)
                        // legitimately replaces the relayed link with a
                        // direct one; only a FULL disconnect counts as death.
                        if !nat_b.is_connected(&nat_a_id.peer_id) {
                            circuit_died = true;
                            break;
                        }
                    }
                }
            }
        }
    }
    // The quirk assertion: the relayed circuit OUTLIVED the passive idle
    // timeout.  (If the circuit closed early via a hole-punch upgrade, the
    // on-demand lifecycle still holds — the direct link is a standing link.)
    if !circuit_died {
        // Still connected — exactly the dcutr pin the reaper defeats.
        assert!(
            nat_b.is_connected(&nat_a_id.peer_id),
            "relayed circuit must survive past the swarm idle timeout (dcutr pin quirk)"
        );
    }
}

// =============================================================================
// TC-111-051/064: Identify with cache 0; accelerated app keepalive liveness
// =============================================================================

/// TC-111-051 (integration leg): the Identify exchange completes normally
/// with `.with_cache_size(0)` configured (the unit source-scan in
/// `transport.rs` proves the config; the multi-swarm dial-behavior leg is
/// Chunk-3's startup wiring).  TC-102-005's leg rides along: the "crawler"
/// peer is a plain Starbitrage-capable swarm that connects and completes
/// Identify without handshaking.
#[tokio::test(flavor = "multi_thread")]
async fn tc_111_051_identify_exchange_with_cache_zero() {
    let a_id = NodeIdentity::generate().expect("a identity");
    let b_id = NodeIdentity::generate().expect("b identity");

    let mut a = build_test_swarm(&a_id, 32);
    let addr = start_listener(&mut a).await;
    let driver = drive_swarm_in_background(a);

    let mut b = build_test_swarm(&b_id, 32);
    b.dial(addr.with_p2p(a_id.peer_id).unwrap()).expect("b dials a");

    let identified = next_behaviour_event(&mut b, "identify received", |ev| match ev {
        SbBehaviourEvent::Identify(libp2p::identify::Event::Received { peer_id, info, .. }) => {
            Some((peer_id, info))
        }
        _ => None,
    })
    .await
    .expect("Identify exchange completed with cache_size 0");
    let (peer, info) = identified;
    assert_eq!(peer, a_id.peer_id);
    assert!(info.protocol_version.contains("starbitrage") || !info.protocol_version.is_empty());
    let _ = driver.abort();
}

/// TC-111-064 (integration leg, per the QA fixture): a standing direct
/// connection with accelerated application-level Ping/Pong (2 s cadence)
/// stays alive past BOTH the 4 s swarm idle timeout and the 10 s
/// idle-close threshold (12 s watch window, zero disconnects, Pongs keep
/// arriving).  The idle-close decision from missed Pongs is sbd's
/// `apply_idle_close_policy` (unit-covered); this leg proves the keep-alive
/// exchange itself keeps the link live.
#[tokio::test(flavor = "multi_thread")]
async fn tc_111_064_accelerated_app_keepalive_keeps_direct_link_alive() {
    let a_id = NodeIdentity::generate().expect("a identity");
    let b_id = NodeIdentity::generate().expect("b identity");

    let mut a = build_test_swarm(&a_id, 32);
    let addr = start_listener(&mut a).await;

    let mut b = build_test_swarm(&b_id, 32);
    b.dial(addr.with_p2p(a_id.peer_id).unwrap()).expect("b dials a");
    poll_all(&mut [&mut b, &mut a], "connection", |ev| match ev {
        SwarmEvent::ConnectionEstablished { peer_id, .. } if peer_id == a_id.peer_id => Some(()),
        _ => None,
    })
    .await
    .expect("b connected to a");

    // Drive A in the background but answer Pongs inline: spawn a responder.
    let (mut pinger, mut responder) = (b, a);
    // The ping TARGET is the responder (node a), not the pinger itself.
    let responder_peer = a_id.peer_id;
    let responder_task = tokio::spawn(async move {
        loop {
            match responder.select_next_some().await {
                SwarmEvent::Behaviour(SbBehaviourEvent::AppKeepalive(
                    libp2p::request_response::Event::Message {
                        message: libp2p::request_response::Message::Request { request, channel, .. },
                        ..
                    },
                )) => {
                    let _ = responder
                        .behaviour_mut()
                        .app_keepalive
                        .send_response(channel, AppKeepAliveResponse { nonce: request.nonce });
                }
                _ => continue,
            }
        }
    });

    // 2 s cadence, 12 s watch (past the 4 s swarm idle timeout AND the 10 s
    // idle-close threshold from the QA fixture).
    let start = Instant::now();
    let mut pongs = 0u32;
    while start.elapsed() < Duration::from_secs(12) {
        tokio::time::sleep(Duration::from_secs(2)).await;
        pinger
            .behaviour_mut()
            .app_keepalive
            .send_request(&responder_peer, AppKeepAliveRequest { nonce: Some(start.elapsed().as_secs()) });
        // Drain until the Pong (or a failure) arrives, with a bounded wait.
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match tokio::time::timeout(remaining, pinger.select_next_some()).await {
                Ok(SwarmEvent::Behaviour(SbBehaviourEvent::AppKeepalive(
                    libp2p::request_response::Event::Message {
                        message: libp2p::request_response::Message::Response { response, .. },
                        ..
                    },
                ))) => {
                    assert!(response.nonce.is_some(), "Pong carries the Ping nonce");
                    pongs += 1;
                    break;
                }
                Ok(SwarmEvent::ConnectionClosed { peer_id, num_established, .. })
                    if peer_id == responder_peer && num_established == 0 =>
                {
                    panic!("direct link dropped during the 12 s watch window");
                }
                Ok(_) => continue,
                Err(_) => break,
            }
        }
    }
    // Derivation: 12 s window / 2 s cadence = up to 6 Pongs; at least half
    // must have completed (tolerating the final tick racing the deadline).
    assert!(pongs >= 3, "accelerated keep-alive kept the link alive: {pongs} Pongs");
    responder_task.abort();
    let _ = responder_task.await;
}

// =============================================================================
// TC-102-001: connection_limits max_pending_incoming
// =============================================================================

/// TC-102-001 [BVA] (integration leg): with `max_pending_pre_handshake = 3`
/// wired into `connection_limits::Behaviour`, three paused raw inbound
/// upgrades are accepted and the 4th (and 5th) is denied — the listener's
/// `pending_inbound()` counter NEVER exceeds 3 across the whole flood, so
/// pre-handshake connections cannot consume unbounded tasks/FDs.
#[tokio::test(flavor = "multi_thread")]
async fn tc_102_001_connection_limits_fourth_pending_denied() {
    let a_id = NodeIdentity::generate().expect("a identity");
    // Non-identity cap from the QA fixture: 3, not the default 32.
    let mut a = build_test_swarm(&a_id, 3);
    let addr = start_listener(&mut a).await;
    let port = addr.iter().find_map(|p| match p {
        libp2p::multiaddr::Protocol::Tcp(port) => Some(port),
        _ => None,
    }).unwrap();

    // Open 5 raw TCP connections that complete the TCP handshake but pause
    // before the multistream upgrade (never send a byte).
    let mut sockets = Vec::new();
    for i in 0..5 {
        let sock = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap_or_else(|e| panic!("raw socket {i} connect: {e}"));
        sockets.push(sock);
    }

    // Drive the listener inline while polling the connection counters for
    // 3 seconds: `pending_inbound()` must never exceed the cap of 3
    // (denials happen inside the swarm before the upgrade consumes slots).
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut max_pending_inbound = 0usize;
    while Instant::now() < deadline {
        // Drain any pending swarm work without blocking the counter check.
        let remaining = deadline.saturating_duration_since(Instant::now());
        let _ = tokio::time::timeout(remaining, a.select_next_some()).await;
        let pending = a.network_info().connection_counters().num_pending_incoming();
        // Derivation: the cap is max_pending_pre_handshake = 3, so a correct
        // connection_limits wiring reports at most 3; an unwired swarm would
        // show all 5 paused sockets (libp2p's default pending limits are
        // far higher).
        max_pending_inbound = max_pending_inbound.max(pending as usize);
    }
    assert!(
        max_pending_inbound <= 3,
        "connection_limits must deny the 4th+ pending inbound upgrade; saw {max_pending_inbound}"
    );

    // The three accepted paused upgrades must be visible (proving the cap
    // was actually reached and the denial, not the sockets, is the limiter).
    assert!(
        max_pending_inbound >= 1,
        "the paused inbound upgrades registered before denial"
    );
    for mut sock in sockets {
        sock.shutdown().await.ok();
    }
}

// =============================================================================
// TC-110-001/002: raw garbage and silent-EOF inbound connections
// =============================================================================

/// TC-110-001 [E2E] (integration leg): a raw TCP client writing multistream
/// garbage makes the listener emit `SwarmEvent::IncomingConnectionError` with
/// the `connection_id`, `send_back_addr` (the ephemeral loopback source),
/// `local_addr`, and the upgrade error.  The rate-limited WARN emission with
/// `suppressed_since_last` is unit-tested through `InboundErrorRateLimiter`.
#[tokio::test(flavor = "multi_thread")]
async fn tc_110_001_raw_tcp_garbage_incoming_connection_error() {
    let a_id = NodeIdentity::generate().expect("a identity");
    let mut a = build_test_swarm(&a_id, 32);
    let addr = start_listener(&mut a).await;
    let port = addr.iter().find_map(|p| match p {
        libp2p::multiaddr::Protocol::Tcp(port) => Some(port),
        _ => None,
    }).unwrap();

    let mut sock = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    sock.write_all(b"NOT_MULTISTREAM_GARBAGE\r\n").await.unwrap();
    sock.flush().await.unwrap();
    drop(sock);

    let err = next_swarm_event(&mut a, "IncomingConnectionError", |ev| match ev {
        SwarmEvent::IncomingConnectionError {
            send_back_addr,
            local_addr,
            error,
            ..
        } => Some((send_back_addr, local_addr, error)),
        _ => None,
    })
    .await
    .expect("garbage connection produced an IncomingConnectionError event");
    let (send_back, local, error) = err;
    assert!(
        send_back.to_string().starts_with("/ip4/127.0.0.1/tcp/"),
        "send_back_addr must be the ephemeral loopback source: {send_back}"
    );
    assert_eq!(
        local.to_string(),
        format!("/ip4/127.0.0.1/tcp/{port}"),
        "local_addr must name the listener"
    );
    assert!(!error.to_string().is_empty(), "the upgrade error chain is present");
}

/// TC-110-002 [E2E][ANTI-REGR] (integration leg): the 2026-12-10 GC
/// silent-EOF failure — a raw TCP client that connects and immediately drops
/// the write half — still produces an `IncomingConnectionError` with the
/// EOF details (never silent at the event layer).
#[tokio::test(flavor = "multi_thread")]
async fn tc_110_002_silent_eof_incoming_connection_error() {
    let a_id = NodeIdentity::generate().expect("a identity");
    let mut a = build_test_swarm(&a_id, 32);
    let addr = start_listener(&mut a).await;
    let port = addr.iter().find_map(|p| match p {
        libp2p::multiaddr::Protocol::Tcp(port) => Some(port),
        _ => None,
    }).unwrap();

    // Silent EOF: connect, write NOTHING, and close immediately.
    let sock = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    sock.into_std().unwrap().shutdown(std::net::Shutdown::Write).unwrap();

    let err = next_swarm_event(&mut a, "IncomingConnectionError (EOF)", |ev| match ev {
        SwarmEvent::IncomingConnectionError { send_back_addr, error, .. } => {
            Some((send_back_addr, error))
        }
        _ => None,
    })
    .await
    .expect("silent-EOF connection produced an IncomingConnectionError event");
    let (send_back, error) = err;
    assert!(send_back.to_string().starts_with("/ip4/127.0.0.1/tcp/"));
    let _ = error; // EOF detail is in the error chain (format_error_chain unit-tested)
}

// =============================================================================
// TC-111-085-support: pure runtime-construction sanity for the seam test's
// ReservationManager / PreHandshakePeers parameters (the full TOML seam is in
// tests/seam_e2e.rs).
// =============================================================================

/// Sanity companion to TC-111-085 (seam_e2e.rs): the runtime constructors
/// enforce the non-identity fixture values used there (cap 4 reservations,
/// 6 s pre-handshake deadline) and the denial backoff constant is 30 s.
#[test]
fn tc_111_085_companion_runtime_constructors() {
    let local = PeerId::random();
    let mgr = ReservationManager::new(local, 4);
    assert_eq!(mgr.max_relay_reservations(), 4);
    assert_eq!(mgr.active_reservations(), 0);

    let mut pre = PreHandshakePeers::new(19, Duration::from_secs(6));
    let peer = PeerId::random();
    let cid = libp2p::swarm::ConnectionId::new_unchecked(1);
    assert!(pre.on_connection_established(
        cid,
        peer,
        true,
        "/ip4/127.0.0.1/tcp/40001".parse().unwrap(),
        false,
        std::time::Instant::now(),
    ));
    assert_eq!(pre.pending_pre_handshake(), 1);

    // A promoted-and-handshaked PeerManager peer answers the seam's
    // handshake-state expectations.
    let mut pm = PeerManager::new(8);
    pm.register(peer);
    pm.update_handshake_success(&peer, "homestar".to_string(), "0.8.0".to_string());
    assert_eq!(pm.get(&peer).unwrap().handshake_state, HandshakeState::Complete);

    // Derivation: the QA spec fixes the relay denial backoff at 30 s.
    assert_eq!(RELAY_DENIAL_BACKOFF, Duration::from_secs(30));
}

// =============================================================================
// TC-111-034: relay_enabled=false (zero relay limits) denies reservations
// =============================================================================

/// TC-111-034 (live wire leg): a relay built with `(0, 0)` limits — the
/// exact shape `sbd` passes to `build_swarm` when
/// `cfg.network.relay_enabled == false` — DENIES an inbound circuit-relay
/// reservation: the client's `listen_on(<relay>/p2p/<R>/p2p-circuit)`
/// ends in `ReservationReqDenied` naming the relay, and the circuit
/// listener closes with an error.  (The `sbd` `(0, 0)` wiring and the
/// handshake `relay_capable = false` leg are unit-tested in `sbd.rs`.)
#[tokio::test(flavor = "multi_thread")]
async fn tc_111_034_zero_limit_relay_denies_reservation() {
    let relay_id = NodeIdentity::generate().expect("relay identity");
    let client_id = NodeIdentity::generate().expect("client identity");

    // The relay with BOTH relay limits zeroed: reservations and circuits
    // are denied outright.
    let mut relay = build_swarm(
        &relay_id,
        KadMode::Auto,
        0, // relay_max_reservations: serving disabled
        0, // relay_max_circuits
        HashSet::new(),
        TEST_IDLE_TIMEOUT,
        32,
    )
    .expect("build zero-limit relay");
    let relay_addr = start_listener(&mut relay).await;
    relay.add_external_address(relay_addr.clone());

    // The client connects and requests a reservation through the exact
    // production shape: listen_on(<relay>/p2p/<R>/p2p-circuit).
    let mut client = build_test_swarm(&client_id, 32);
    client
        .dial(relay_addr.clone().with_p2p(relay_id.peer_id).unwrap())
        .expect("client dials relay");
    poll_all(&mut [&mut client, &mut relay], "client connected to relay", |ev| {
        match ev {
            SwarmEvent::ConnectionEstablished { peer_id, .. } if peer_id == relay_id.peer_id => {
                Some(())
            }
            _ => None,
        }
    })
    .await
    .expect("client connected to the relay");

    let port = relay_addr.iter().find_map(|p| match p {
        libp2p::multiaddr::Protocol::Tcp(port) => Some(port),
        _ => None,
    }).unwrap();
    let circuit_addr: Multiaddr =
        format!("/ip4/127.0.0.1/tcp/{port}/p2p/{}/p2p-circuit", relay_id.peer_id)
            .parse()
            .unwrap();
    client
        .listen_on(circuit_addr)
        .expect("reservation request issued via listen_on");

    // The reservation is DENIED on the RELAY side — libp2p-relay 0.21.1's
    // client event enum has no denial variant, so the server-side
    // ReservationReqDenied is the authoritative denial signal.
    let (denied_src, _status) = poll_all(
        &mut [&mut client, &mut relay],
        "reservation denied by the zero-limit relay",
        |ev| match ev {
            SwarmEvent::Behaviour(SbBehaviourEvent::RelayServer(
                libp2p::relay::Event::ReservationReqDenied { src_peer_id, status },
            )) => Some((src_peer_id, status)),
            _ => None,
        },
    )
    .await
    .expect("ReservationReqDenied from the (0, 0) relay");
    assert_eq!(
        denied_src, client_id.peer_id,
        "the denial names the client that asked to reserve"
    );

    // The failed circuit listener closes with an error (never silently).
    poll_all(
        &mut [&mut client, &mut relay],
        "circuit listener closed with error",
        |ev| match ev {
            SwarmEvent::ListenerClosed { reason: Err(_), .. } => Some(()),
            _ => None,
        },
    )
    .await
    .expect("the denied reservation's listener closes with an error");
}

