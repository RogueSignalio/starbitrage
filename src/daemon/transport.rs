/// P2P transport layer for the Starbitrage daemon.
///
/// Builds a libp2p Swarm with:
/// - TCP transport with Noise encryption and Yamux multiplexing
/// - DNS resolution for bootstrap node multiaddresses
/// - Identify protocol (announces protocol version and listen addresses)
/// - Kademlia DHT (peer discovery and routing) — custom `/starbitrage/kad` protocol
///
/// Issue #89 U2: bootstrap mode is removed.  Kademlia mode and relay limits
/// are now driven by `[network] kad_mode`, `relay_max_reservations` and
/// `relay_max_circuits` in the config file.
use anyhow::Result;
use libp2p::{
    autonat, connection_limits, dcutr, identify, kad, ping, relay, request_response,
    swarm::{NetworkBehaviour, Swarm},
    Multiaddr, PeerId, StreamProtocol,
};
use std::collections::HashSet;
use std::time::Duration;

use super::addr_filter::{is_gossipable, is_relayed_addr};
use super::config::{KadMode, NetworkConfig};
use super::entropy::{entropy_behaviour, EntropyCodec};
use super::galaxy::{galaxy_behaviour, system_probe_behaviour, GalaxyCodec, SystemProbeCodec};
use super::handshake::{
    announce_behaviour, handshake_behaviour, reachability_behaviour, AnnounceCodec, HandshakeCodec,
    ReachabilityCodec,
};
use super::identity::NodeIdentity;
use super::keepalive::{
    app_keepalive_behaviour, disconnect_behaviour, AppKeepAliveCodec, DisconnectCodec,
    PersistentKeepAlive,
};

// =============================================================================
// Constants
// =============================================================================

/// Starbitrage Kademlia DHT protocol identifier.
/// Using a custom protocol name keeps our DHT island separate from the
/// public IPFS DHT, preventing cross-network pollution.
pub const KAD_PROTOCOL: &str = "/starbitrage/kad";

/// Default Galactic Center (bootstrap) node multiaddress.
/// This is the production Galactic Center identity running at
/// `starbitrage.roguesignal.io`.
/// WHY the hostname-only swap (#120 public cutover): the Galactic Center DNS
/// name moves with the public repo; the PeerId suffix is UNCHANGED (no key
/// rotation), so the anti-regression pins below assert the new hostname with
/// the identical `/p2p/` suffix.
pub const DEFAULT_GALACTIC_CENTER_ADDR: &str =
    "/dns4/starbitrage.roguesignal.io/tcp/4001/p2p/12D3KooWMP9JJjmr3ibHVKVtekpdCqD7xtk7JtsoPJuViTzJ6u5V";

/// Default idle-connection timeout for production.
pub const DEFAULT_IDLE_CONNECTION_TIMEOUT: Duration = Duration::from_secs(60);

/// Returns the default bootstrap node list (the Galactic Center).
/// Injected when `bootstrap_nodes` is empty.  See `sbd.rs` bootstrap-injection
/// logic (used on first-startup or known-peer fallback, issue #89 U3).
pub fn default_bootstrap_nodes() -> Vec<String> {
    vec![DEFAULT_GALACTIC_CENTER_ADDR.to_string()]
}

/// Build the Identify `agent_version` string.
///
/// Issue #89 U2: the version string is plain; there is no `/bootstrap` suffix
/// for any node type.
fn build_agent_version() -> String {
    format!("starbitrage/{}", env!("CARGO_PKG_VERSION"))
}

// =============================================================================
// Network behaviour
// =============================================================================

/// Combined libp2p network behaviour for a Starbitrage node.
///
/// Composed of:
/// - `identify`: announces this node's protocol version and listen addrs to peers
/// - `kad`: Kademlia DHT for peer discovery and routing
/// - `handshake`: custom Starbitrage version negotiation protocol
/// - `announce`: post-handshake peer presence broadcast
/// - `entropy`: genesis entropy exchange protocol (commit-reveal + verification)
/// - `ping`: RTT measurement (does NOT keep connections alive — see issue #69)
/// - `keepalive`: per-connection keep-alive (direct pinned, relayed not — #111 A5)
/// - `app_keepalive`: application-level Ping/Pong exchange
/// - `disconnect`: explicit disconnect notices
/// - `relay_server`: Circuit Relay v2 server (all nodes relay by default)
/// - `relay_client`: Circuit Relay v2 client (for NAT traversal)
/// - `dcutr`: DCUtR hole-punching (upgrades relayed connections to direct)
/// - `autonat`: AutoNAT (auto-detects public vs. private reachability)
/// - `reachability`: `/starbitrage/reachability` dial-back verdicts (#111)
/// - `connection_limits`: bounded pre-handshake inbound pending (#102)
// #107: `libp2p-swarm-derive 0.35.1` does NOT copy struct attributes onto
// the `impl NetworkBehaviour` / event-enum code it generates, so a
// struct-level allow attribute never reaches the generated `unreachable!`
// tails that rustc >= 1.100 flags.  Wrapping the derive in this private
// module and gating the MODULE with the outer allow attribute below
// suppresses the lint exactly where the macro emits it; the `pub use` below
// keeps the public paths `transport::SbBehaviour` / `transport::SbBehaviourEvent`
// identical for callers, so nothing else changes.  (TC-107-003: strictly NOT
// a file-wide inner allow attribute — the module-scoped wrap below is the
// narrowest scope that reaches the derive-generated code.)
#[allow(unreachable_code)]
mod behaviour {
    use super::*;

    #[derive(NetworkBehaviour)]
    pub struct SbBehaviour {
        pub identify: identify::Behaviour,
        pub kad: kad::Behaviour<kad::store::MemoryStore>,
        pub handshake: request_response::Behaviour<HandshakeCodec>,
        pub announce: request_response::Behaviour<AnnounceCodec>,
        pub entropy: request_response::Behaviour<EntropyCodec>,
        pub galaxy: request_response::Behaviour<GalaxyCodec>,
        pub system_probe: request_response::Behaviour<SystemProbeCodec>,
        pub ping: ping::Behaviour,
        pub keepalive: PersistentKeepAlive,
        pub app_keepalive: request_response::Behaviour<AppKeepAliveCodec>,
        pub disconnect: request_response::Behaviour<DisconnectCodec>,
        pub relay_server: relay::Behaviour,
        pub relay_client: relay::client::Behaviour,
        pub dcutr: dcutr::Behaviour,
        pub autonat: autonat::Behaviour,
        pub reachability: request_response::Behaviour<ReachabilityCodec>,
        pub connection_limits: connection_limits::Behaviour,
    }
}

// Re-export so external callers resolve the same paths as before the #107
// wrap: `starbitrage::daemon::transport::{SbBehaviour, SbBehaviourEvent}`.
pub use behaviour::{SbBehaviour, SbBehaviourEvent};

/// A fully-configured libp2p Swarm using [`SbBehaviour`].
pub type SbSwarm = Swarm<SbBehaviour>;

// =============================================================================
// Swarm builder
// =============================================================================

/// Build and return a configured [`SbSwarm`].
///
/// Transport stack: TCP → Noise (XX handshake) → Yamux
/// DNS transport wrapping is applied for multiaddr hostname resolution.
///
/// `kad_mode` selects Kademlia auto/server/client mode.  `relay_max_*`
/// configure the Circuit Relay v2 server limits (0 disables relay serving).
///
/// `persistent_peer_ids` is the favored-peer set used by the `keepalive`
/// behaviour.  Pass an empty set if no peers should be kept alive.
/// `max_pending_pre_handshake` bounds simultaneous inbound connections that
/// are still awaiting the Starbitrage handshake (#102 / TC-102-001), wired into
/// `libp2p::connection_limits::Behaviour` as `max_pending_incoming`.
pub fn build_swarm(
    identity: &NodeIdentity,
    kad_mode: KadMode,
    relay_max_reservations: usize,
    relay_max_circuits: usize,
    persistent_peer_ids: HashSet<PeerId>,
    idle_timeout: Duration,
    max_pending_pre_handshake: usize,
) -> Result<SbSwarm> {
    use libp2p::{noise, tcp, yamux};

    let keypair = identity.keypair.clone();

    let swarm = libp2p::SwarmBuilder::with_existing_identity(keypair)
        .with_tokio()
        .with_tcp(
            tcp::Config::default(),
            noise::Config::new,
            yamux::Config::default,
        )?
        .with_dns()?
        .with_relay_client(noise::Config::new, yamux::Config::default)?
        .with_behaviour(|key, relay_client| {
            let peer_id = key.public().to_peer_id();

            // Kademlia DHT — custom Starbitrage protocol to avoid IPFS DHT pollution.
            let kad_protocol = StreamProtocol::try_from_owned(KAD_PROTOCOL.to_owned())
                .expect("KAD_PROTOCOL is a valid StreamProtocol");
            let store = kad::store::MemoryStore::new(peer_id);
            let mut kad =
                kad::Behaviour::with_config(peer_id, store, kad::Config::new(kad_protocol));

            // Kademlia mode is configured via `[network] kad_mode`.
            // `auto` lets libp2p-kad switch to Server once an external address
            // is confirmed; `server`/`client` pin the mode unconditionally.
            match kad_mode {
                KadMode::Auto => {
                    // Defect fix (QA Step 6, F2b — TC-111-035): libp2p-kad's
                    // INTERNAL auto mode self-promotes to Server on ANY
                    // confirmed external address — including loopback and
                    // /p2p-circuit — bypassing sbd's promotion guards (a
                    // NAT'd node holding ONLY a relay circuit address must
                    // NEVER become a DHT server).  Pin Client at
                    // construction; `sbd::maybe_promote_kad_server` (guarded
                    // by TC-111-035/036) is the ONLY promotion path.
                    kad.set_mode(Some(kad::Mode::Client));
                }
                KadMode::Server => {
                    kad.set_mode(Some(kad::Mode::Server));
                }
                KadMode::Client => {
                    kad.set_mode(Some(kad::Mode::Client));
                }
            }

            // Identify — announces our protocol version and listen addrs to peers.
            // #111 (#100 root cause): libp2p-identify 0.47.0 defaults to a
            // 100-peer internal cache that feeds UNFILTERED listen addrs
            // (loopback, Docker bridge IPs) straight into Swarm::dial and
            // NewExternalAddrOfPeer, bypassing PeerManager.  Cache size 0
            // closes the backdoor; push updates keep address propagation live.
            let agent_version = build_agent_version();
            let identify = identify::Behaviour::new(
                identify::Config::new("/starbitrage/identify".to_string(), key.public())
                    .with_agent_version(agent_version)
                    .with_cache_size(0)
                    .with_push_listen_addr_updates(true),
            );

            let hs = handshake_behaviour();
            let ann = announce_behaviour();
            let ent = entropy_behaviour();
            // #16 (SE Run #1692): galaxy catalog sync + ceremony gossip, and
            // the peer-routed signed clock/liveness probe.  Both behaviours
            // live INSIDE the existing `mod behaviour` wrap — no new
            // `#[allow(unreachable_code)]` attributes (TC-107-003 counts).
            let gal = galaxy_behaviour();
            let sys_probe = system_probe_behaviour();
            let ping = ping::Behaviour::new(ping::Config::new());
            let keepalive = PersistentKeepAlive::new(persistent_peer_ids);
            let app_keepalive = app_keepalive_behaviour();
            let disconnect = disconnect_behaviour();
            // #111: post-handshake dial-back verdict delivery channel.
            let reachability = reachability_behaviour();
            // #102: bounded pre-handshake inbound connections.  The swarm-level
            // limit denies the (N+1)-th pending inbound upgrade BEFORE it can
            // consume tasks/FDs, complementing the PreHandshakePeers table.
            let connection_limits = connection_limits::Behaviour::new(
                connection_limits::ConnectionLimits::default()
                    .with_max_pending_incoming(Some(max_pending_pre_handshake as u32)),
            );

            // Circuit Relay v2 server — ALL nodes relay by default.
            // Limits are configured via `[network] relay_max_*`; 0 disables
            // relay serving for that direction.
            let relay_server_config = relay::Config {
                max_reservations: relay_max_reservations,
                max_circuits: relay_max_circuits,
                ..relay::Config::default()
            };
            let relay_server = relay::Behaviour::new(peer_id, relay_server_config);

            // DCUtR — upgrades relay-mediated connections to direct (hole-punching).
            let dcutr = dcutr::Behaviour::new(peer_id);

            // AutoNAT — auto-detects whether this node is publicly reachable.
            let autonat = autonat::Behaviour::new(peer_id, autonat::Config::default());

            Ok(SbBehaviour {
                identify,
                kad,
                handshake: hs,
                announce: ann,
                entropy: ent,
                galaxy: gal,
                system_probe: sys_probe,
                ping,
                keepalive,
                app_keepalive,
                disconnect,
                relay_server,
                relay_client,
                dcutr,
                autonat,
                reachability,
                connection_limits,
            })
        })?
        .with_swarm_config(|c| c.with_idle_connection_timeout(idle_timeout))
        .build();

    Ok(swarm)
}

/// Convenience wrapper for callers that do not need persistent-peer keep-alive
/// or a custom idle timeout (primarily existing tests).
///
/// Uses default relay limits, auto Kademlia mode, an empty persistent-peer set
/// and [`DEFAULT_IDLE_CONNECTION_TIMEOUT`].
pub fn build_swarm_test(identity: &NodeIdentity) -> Result<SbSwarm> {
    build_swarm(
        identity,
        KadMode::Auto,
        NetworkConfig::default_relay_max_reservations(),
        NetworkConfig::default_relay_max_circuits(),
        HashSet::new(),
        DEFAULT_IDLE_CONNECTION_TIMEOUT,
        NetworkConfig::default_max_pending_pre_handshake(),
    )
}

// =============================================================================
// Bootstrap helpers
// =============================================================================

/// Parse and add bootstrap node multiaddresses to the Kademlia routing table.
///
/// Each entry must be a full `/p2p/<peer_id>` multiaddr. Entries missing the
/// `/p2p/` component are logged as warnings and skipped.
pub fn add_bootstrap_nodes(swarm: &mut SbSwarm, bootstrap_nodes: &[String]) {
    for addr_str in bootstrap_nodes {
        match addr_str.parse::<Multiaddr>() {
            Ok(addr) => {
                if let Some(peer_id) = peer_id_from_multiaddr(&addr) {
                    swarm
                        .behaviour_mut()
                        .kad
                        .add_address(&peer_id, addr.clone());
                    tracing::info!(%peer_id, %addr, "Added bootstrap node");
                } else {
                    tracing::warn!(
                        addr = %addr_str,
                        "Bootstrap multiaddr missing /p2p/ component — skipping"
                    );
                }
            }
            Err(e) => {
                tracing::warn!(addr = %addr_str, err = %e, "Invalid bootstrap multiaddr — skipping");
            }
        }
    }
}

/// Extract the `PeerId` from the `/p2p/<peer_id>` component of a `Multiaddr`.
pub fn peer_id_from_multiaddr(addr: &Multiaddr) -> Option<PeerId> {
    use libp2p::multiaddr::Protocol;
    addr.iter().find_map(|p| {
        if let Protocol::P2p(peer_id) = p {
            Some(peer_id)
        } else {
            None
        }
    })
}

// =============================================================================
// Known-peer / bootstrap dial helpers (Issue #89 U3)
// =============================================================================

/// Parse a list of raw multiaddr strings into a dial-ready map of
/// `PeerId -> Vec<Multiaddr>`.
///
/// Behaviour:
/// * Entries that fail multiaddr parsing are logged and skipped.
/// * Entries missing the `/p2p/<peer_id>` suffix are logged and skipped
///   (no panic).
/// * The node's own `PeerId` is filtered out of the result.
/// * DNS and IP-literal multiaddrs are treated identically.
/// * Exact duplicate strings for the same peer are deduplicated.
pub fn parse_dial_candidates(
    addrs: &[String],
    self_id: PeerId,
) -> std::collections::HashMap<PeerId, Vec<Multiaddr>> {
    use std::collections::HashMap;

    let mut candidates: HashMap<PeerId, Vec<Multiaddr>> = HashMap::new();
    let mut seen: HashSet<(PeerId, String)> = HashSet::new();

    for addr_str in addrs {
        match addr_str.parse::<Multiaddr>() {
            Ok(addr) => {
                if let Some(peer_id) = peer_id_from_multiaddr(&addr) {
                    if peer_id == self_id {
                        tracing::debug!(
                            addr = %addr_str,
                            "Skipping self-referential dial candidate"
                        );
                        continue;
                    }
                    if seen.insert((peer_id, addr_str.clone())) {
                        candidates.entry(peer_id).or_default().push(addr);
                    }
                } else {
                    tracing::warn!(
                        addr = %addr_str,
                        "Dial candidate missing /p2p/ component — skipping"
                    );
                }
            }
            Err(e) => {
                tracing::warn!(
                    addr = %addr_str,
                    err = %e,
                    "Invalid dial candidate multiaddr — skipping"
                );
            }
        }
    }

    candidates
}

/// Add a set of dial candidates to the Kademlia routing table and initiate
/// dials for each peer.
///
/// Returns the set of `PeerId`s that were actually submitted to `swarm.dial`.
/// The dial uses all known addresses for a peer in a single `DialOpts` so a
/// failure is reported as one `OutgoingConnectionError` for that peer.
pub fn dial_candidates(
    swarm: &mut SbSwarm,
    candidates: &std::collections::HashMap<PeerId, Vec<Multiaddr>>,
    purpose: &str,
) -> std::collections::HashSet<PeerId> {
    use libp2p::swarm::dial_opts::DialOpts;
    use std::collections::HashSet;

    let mut submitted = HashSet::new();
    for (peer_id, addrs) in candidates {
        if addrs.is_empty() {
            continue;
        }
        // Issue #96: add only gossipable addresses to Kademlia so loopback
        // and other unroutable addresses are not served in FIND_NODE replies.
        // Issue #111 (constraint 6): /p2p-circuit addresses are NEVER fed to
        // kad.add_address even when their relay prefix is public — a circuit
        // address in the routing table auto-promotes NAT'd nodes to DHT
        // server mode (TC-111-037/059).  All addresses are still dialed so
        // local config loopback dials and on-demand circuit dials work.
        for addr in addrs {
            if is_gossipable(addr) && !is_relayed_addr(addr) {
                swarm.behaviour_mut().kad.add_address(peer_id, addr.clone());
            }
        }
        let opts = DialOpts::peer_id(*peer_id)
            .addresses(addrs.clone())
            .build();
        match swarm.dial(opts) {
            Ok(()) => {
                submitted.insert(*peer_id);
                tracing::info!(%peer_id, purpose, "Dialing peer");
            }
            Err(e) => {
                tracing::warn!(%peer_id, purpose, err = %e, "Dial submission failed");
            }
        }
    }
    submitted
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::identity::NodeIdentity;

    // -------------------------------------------------------------------------
    // Issue #47: NAT traversal — swarm construction tests
    // -------------------------------------------------------------------------

    // TC-NAT-001: build_swarm succeeds with all NAT behaviours in normal mode.
    #[tokio::test]
    async fn tc_nat_001_build_swarm_succeeds_with_nat_behaviours() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let result = build_swarm_test(&identity);
        assert!(
            result.is_ok(),
            "build_swarm should succeed: {:?}",
            result.err()
        );
    }

    // TC-NAT-002: build_swarm succeeds with kad_mode=server and NAT behaviours.
    #[tokio::test]
    async fn tc_nat_002_build_swarm_kad_server_mode_with_nat_behaviours() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let result = build_swarm(
            &identity,
            KadMode::Server,
            NetworkConfig::default_relay_max_reservations(),
            NetworkConfig::default_relay_max_circuits(),
            HashSet::new(),
            DEFAULT_IDLE_CONNECTION_TIMEOUT,
            NetworkConfig::default_max_pending_pre_handshake(),
        );
        assert!(
            result.is_ok(),
            "build_swarm should succeed in server mode: {:?}",
            result.err()
        );
    }

    // TC-NAT-003: SbBehaviour contains all four new NAT fields.
    #[tokio::test]
    async fn tc_nat_003_tw_behaviour_has_all_nat_fields() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let swarm = build_swarm_test(&identity).expect("build swarm");
        // Access behaviour fields to confirm they exist (compile-time + runtime)
        let _relay_server = &swarm.behaviour().relay_server;
        let _relay_client = &swarm.behaviour().relay_client;
        let _dcutr = &swarm.behaviour().dcutr;
        let _autonat = &swarm.behaviour().autonat;
        // Swarm local peer ID matches the identity used to build it
        assert_eq!(*swarm.local_peer_id(), identity.peer_id);
    }

    // TC-NAT-004: relay_client is passed correctly to with_behaviour closure.
    // Verifies at compile time that the builder pattern compiles correctly
    // (if relay_client weren't consumed, we'd get a compile error).
    #[tokio::test]
    async fn tc_nat_004_relay_client_wired_correctly() {
        let identity = NodeIdentity::generate().expect("generate identity");
        // If relay_client parameter were unused or improperly wired, the compiler
        // would emit an "unused variable" warning and/or build would fail.
        let swarm = build_swarm_test(&identity).expect("build swarm");
        // The relay_client field on SbBehaviour must be accessible
        let _relay_client = &swarm.behaviour().relay_client;
    }

    // TC-NAT-005: build_swarm with relay_enabled=false still constructs the swarm.
    // relay_enabled is a runtime config flag, not a construction flag —
    // swarm always includes relay_server in the struct; opt-out is event-loop enforcement.
    #[tokio::test]
    async fn tc_nat_005_build_swarm_succeeds_regardless_of_relay_config() {
        let identity = NodeIdentity::generate().expect("generate identity");
        // relay_enabled=false is handled at the event-loop level; build_swarm always
        // includes relay_server in SbBehaviour.
        let result = build_swarm_test(&identity);
        assert!(
            result.is_ok(),
            "build_swarm must still succeed when relay is disabled via config"
        );
    }

    // -------------------------------------------------------------------------
    // Issue #69: Persistent-peer keep-alive construction tests
    // -------------------------------------------------------------------------

    // TC-KA-009: SbBehaviour contains the new keepalive field and it is wired
    // into the derive struct.
    #[tokio::test]
    async fn tc_ka_009_tw_behaviour_has_keepalive_field() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let swarm = build_swarm_test(&identity).expect("build swarm");
        let _keepalive = &swarm.behaviour().keepalive;
        // The field is public and accessible — the derive macro accepted it.
        assert!(swarm.behaviour().keepalive.persistent_peers().is_empty());
    }

    // TC-KA-010/012: build_swarm accepts a non-empty persistent-peer set and
    // the resulting behaviour reports the peer as persistent.
    #[tokio::test]
    async fn tc_ka_010_persistent_peer_set_wired_to_behaviour() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let peer = identity.peer_id;
        let mut persistent = HashSet::new();
        persistent.insert(peer);
        let swarm = build_swarm(
            &identity,
            KadMode::Auto,
            NetworkConfig::default_relay_max_reservations(),
            NetworkConfig::default_relay_max_circuits(),
            persistent,
            DEFAULT_IDLE_CONNECTION_TIMEOUT,
            NetworkConfig::default_max_pending_pre_handshake(),
        )
        .expect("build swarm with persistent peer");
        assert!(swarm.behaviour().keepalive.is_persistent(&peer));
    }

    // P2 advisory #1: The default-injected Galactic Center PeerId must land in
    // the persistent-peer set — this is the exact production path the live bug
    // lives on.
    #[test]
    fn tc_ka_012_default_gc_peer_id_is_persistent() {
        let gc_addr = default_bootstrap_nodes()
            .into_iter()
            .next()
            .expect("default bootstrap list is not empty");
        let gc_multiaddr: Multiaddr = gc_addr.parse().expect("GC addr is valid multiaddr");
        let gc_peer_id = peer_id_from_multiaddr(&gc_multiaddr).expect("GC addr contains a PeerId");

        let identity = NodeIdentity::generate().expect("generate identity");
        let mut persistent = HashSet::new();
        persistent.insert(gc_peer_id);
        let swarm = build_swarm(
            &identity,
            KadMode::Auto,
            NetworkConfig::default_relay_max_reservations(),
            NetworkConfig::default_relay_max_circuits(),
            persistent,
            DEFAULT_IDLE_CONNECTION_TIMEOUT,
            NetworkConfig::default_max_pending_pre_handshake(),
        )
        .expect("build swarm with GC as persistent peer");

        assert!(
            swarm.behaviour().keepalive.is_persistent(&gc_peer_id),
            "default Galactic Center PeerId must be accepted by the keepalive behaviour"
        );
    }

    // TC-KA-001/013 (short-timeout construction variant): build_swarm accepts a
    // shortened idle timeout for tests.
    #[tokio::test]
    async fn tc_ka_001_short_idle_timeout_accepted() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let swarm = build_swarm(
            &identity,
            KadMode::Auto,
            NetworkConfig::default_relay_max_reservations(),
            NetworkConfig::default_relay_max_circuits(),
            HashSet::new(),
            Duration::from_secs(2),
            NetworkConfig::default_max_pending_pre_handshake(),
        )
        .expect("build swarm with short idle timeout");
        // Successful construction is the assertion; runtime timeout behaviour is
        // covered by integration tests below.
        let _ = swarm;
    }

    // -------------------------------------------------------------------------
    // Existing transport tests
    // -------------------------------------------------------------------------

    // TC-TRP-001: build_swarm succeeds with a freshly generated identity.
    #[tokio::test]
    async fn tc_trp_001_build_swarm_succeeds() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let swarm = build_swarm_test(&identity);
        assert!(
            swarm.is_ok(),
            "build_swarm should succeed: {:?}",
            swarm.err()
        );
    }

    // TC-TRP-002: build_swarm produces a swarm with the correct local peer ID.
    #[tokio::test]
    async fn tc_trp_002_swarm_peer_id() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let expected_peer_id = identity.peer_id;
        let swarm = build_swarm_test(&identity).expect("build swarm");
        assert_eq!(
            *swarm.local_peer_id(),
            expected_peer_id,
            "swarm local peer ID must match identity"
        );
    }

    // TC-TRP-003: Valid multiaddr with /p2p/ component is accepted as bootstrap node.
    #[test]
    fn tc_trp_003_bootstrap_valid_multiaddr() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let mut swarm = build_swarm_test(&identity).expect("build swarm");

        // Use our own peer ID to construct a plausible bootstrap multiaddr
        let peer_id = identity.peer_id;
        let addr_str = format!("/ip4/127.0.0.1/tcp/4001/p2p/{}", peer_id);
        add_bootstrap_nodes(&mut swarm, &[addr_str]);
        // No panic = success (we can't easily assert on internal DHT state here)
    }

    // TC-TRP-004: Bootstrap node missing /p2p/ is skipped without panic.
    #[test]
    fn tc_trp_004_bootstrap_missing_peer_id_skipped() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let mut swarm = build_swarm_test(&identity).expect("build swarm");
        let _ = tracing_subscriber::fmt::try_init();
        // Missing /p2p/ component — should warn and skip
        add_bootstrap_nodes(&mut swarm, &["/ip4/127.0.0.1/tcp/4001".to_string()]);
    }

    // TC-TRP-005: Malformed bootstrap multiaddr is skipped without panic.
    #[test]
    fn tc_trp_005_bootstrap_invalid_multiaddr_skipped() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let mut swarm = build_swarm_test(&identity).expect("build swarm");
        let _ = tracing_subscriber::fmt::try_init();
        add_bootstrap_nodes(&mut swarm, &["not-a-multiaddr".to_string()]);
    }

    // TC-TRP-006: peer_id_from_multiaddr extracts PeerId from a valid multiaddr.
    #[test]
    fn tc_trp_006_extract_peer_id() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let peer_id = identity.peer_id;
        let addr: Multiaddr = format!("/ip4/127.0.0.1/tcp/4001/p2p/{}", peer_id)
            .parse()
            .expect("parse multiaddr");
        let extracted = peer_id_from_multiaddr(&addr);
        assert_eq!(
            extracted,
            Some(peer_id),
            "should extract peer ID from multiaddr"
        );
    }

    // TC-TRP-007: peer_id_from_multiaddr returns None when /p2p/ is absent.
    #[test]
    fn tc_trp_007_extract_peer_id_absent() {
        let addr: Multiaddr = "/ip4/127.0.0.1/tcp/4001".parse().expect("parse");
        assert_eq!(peer_id_from_multiaddr(&addr), None);
    }

    // TC-BST-004: build_swarm with kad_mode=server succeeds (Server-mode Kademlia).
    #[tokio::test]
    async fn tc_bst_004_kad_server_mode_build_succeeds() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let swarm = build_swarm(
            &identity,
            KadMode::Server,
            NetworkConfig::default_relay_max_reservations(),
            NetworkConfig::default_relay_max_circuits(),
            HashSet::new(),
            DEFAULT_IDLE_CONNECTION_TIMEOUT,
            NetworkConfig::default_max_pending_pre_handshake(),
        );
        assert!(
            swarm.is_ok(),
            "build_swarm in server mode should succeed: {:?}",
            swarm.err()
        );
    }

    // TC-DSC-003: default_bootstrap_nodes() contains the Galactic Center address.
    #[test]
    fn tc_dsc_003_default_galactic_center() {
        let defaults = default_bootstrap_nodes();
        assert!(
            !defaults.is_empty(),
            "default bootstrap list must not be empty"
        );
        let gc = &defaults[0];
        // Derivation (#120): the Galactic Center hostname re-baselined to
        // starbitrage.roguesignal.io at v0.9.2 (PeerId unchanged).
        assert!(
            gc.contains("starbitrage.roguesignal.io"),
            "first entry must contain Galactic Center hostname; got: {gc}"
        );
        assert!(
            gc.contains("/p2p/"),
            "Galactic Center address must include /p2p/<peer_id>; got: {gc}"
        );
    }

    // TC-DHT-007: Custom Kademlia protocol constant has the expected value.
    #[test]
    fn tc_dht_007_custom_kad_protocol_constant() {
        assert_eq!(
            KAD_PROTOCOL, "/starbitrage/kad",
            "Kademlia protocol must be the Starbitrage-specific identifier"
        );
        // Confirm it is a valid StreamProtocol (would panic if invalid)
        let proto = StreamProtocol::try_from_owned(KAD_PROTOCOL.to_owned());
        assert!(proto.is_ok(), "KAD_PROTOCOL must be a valid StreamProtocol");
    }

    // TC-BST-006: Server Kademlia mode builds successfully (no special agent_version marker).
    #[tokio::test]
    async fn tc_bst_006_kad_server_build() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let server_swarm = build_swarm(
            &identity,
            KadMode::Server,
            NetworkConfig::default_relay_max_reservations(),
            NetworkConfig::default_relay_max_circuits(),
            HashSet::new(),
            DEFAULT_IDLE_CONNECTION_TIMEOUT,
            NetworkConfig::default_max_pending_pre_handshake(),
        )
        .expect("build server-mode swarm");
        let normal_swarm = build_swarm_test(&identity).expect("build normal swarm");
        // Both must produce valid swarms with the same local peer ID
        assert_eq!(
            *server_swarm.local_peer_id(),
            *normal_swarm.local_peer_id()
        );
    }

    // -------------------------------------------------------------------------
    // Issue #89 U2: kad_mode, relay limits, and agent_version
    // -------------------------------------------------------------------------

    /// TC-89-068: `kad_mode = "auto"` starts Kademlia as Client (auto-upgrade
    /// to Server happens later on `ExternalAddrConfirmed`).
    #[tokio::test]
    async fn tc_89_068_kad_mode_auto_starts_client() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let swarm = build_swarm_test(&identity).expect("build auto-mode swarm");
        assert_eq!(
            swarm.behaviour().kad.mode(),
            kad::Mode::Client,
            "auto mode must start as Client"
        );
    }

    /// TC-89-069: `kad_mode = "server"` forces Server mode unconditionally.
    #[tokio::test]
    async fn tc_89_069_kad_mode_server_pins_server() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let swarm = build_swarm(
            &identity,
            KadMode::Server,
            NetworkConfig::default_relay_max_reservations(),
            NetworkConfig::default_relay_max_circuits(),
            HashSet::new(),
            DEFAULT_IDLE_CONNECTION_TIMEOUT,
            NetworkConfig::default_max_pending_pre_handshake(),
        )
        .expect("build server-mode swarm");
        assert_eq!(
            swarm.behaviour().kad.mode(),
            kad::Mode::Server,
            "server mode must pin Kademlia to Server"
        );
    }

    /// TC-89-070: `kad_mode = "client"` forces Client mode and suppresses
    /// auto-upgrade.
    #[tokio::test]
    async fn tc_89_070_kad_mode_client_pins_client() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let swarm = build_swarm(
            &identity,
            KadMode::Client,
            NetworkConfig::default_relay_max_reservations(),
            NetworkConfig::default_relay_max_circuits(),
            HashSet::new(),
            DEFAULT_IDLE_CONNECTION_TIMEOUT,
            NetworkConfig::default_max_pending_pre_handshake(),
        )
        .expect("build client-mode swarm");
        assert_eq!(
            swarm.behaviour().kad.mode(),
            kad::Mode::Client,
            "client mode must pin Kademlia to Client"
        );
    }

    /// TC-89-073/074: Non-default relay limits are accepted by `build_swarm`.
    /// The relay behaviour's config is not publicly exposed by libp2p-relay, so
    /// this test verifies the wiring at the type/API level (the values are
    /// passed into `relay::Behaviour::new` with no override).
    #[tokio::test]
    async fn tc_89_073_relay_limits_wired_to_live_config() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let swarm = build_swarm(
            &identity,
            KadMode::Auto,
            777,
            333,
            HashSet::new(),
            DEFAULT_IDLE_CONNECTION_TIMEOUT,
            NetworkConfig::default_max_pending_pre_handshake(),
        )
        .expect("build swarm with custom relay limits");
        // Behaviour exists and the swarm built successfully with the custom
        // limits supplied; the actual config is held privately by libp2p-relay.
        let _ = &swarm.behaviour().relay_server;
    }

    /// TC-89-080: No `/bootstrap` suffix is appended to the Identify
    /// `agent_version`.
    #[test]
    fn tc_89_080_agent_version_no_bootstrap_suffix() {
        let agent_version = build_agent_version();
        assert!(
            !agent_version.contains("/bootstrap"),
            "agent_version must not contain /bootstrap suffix; got: {agent_version}"
        );
    }

    // -------------------------------------------------------------------------
    // Issue #89 U3: known-peer / bootstrap dial candidate parsing
    // -------------------------------------------------------------------------

    /// TC-89-010: IP-literal bootstrap/known-peer entry is accepted.
    #[test]
    fn tc_89_010_ip_literal_candidate_accepted() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let other = NodeIdentity::generate().expect("generate identity");
        let addr = format!("/ip4/203.0.113.9/tcp/4001/p2p/{}", other.peer_id);
        let candidates = parse_dial_candidates(&[addr.clone()], identity.peer_id);
        assert_eq!(candidates.len(), 1, "IP-literal candidate should parse");
        assert!(candidates.contains_key(&other.peer_id));
        assert_eq!(candidates[&other.peer_id].len(), 1);
        assert_eq!(candidates[&other.peer_id][0].to_string(), addr);
    }

    /// TC-89-009: DNS-name bootstrap/known-peer entry is accepted identically.
    #[test]
    fn tc_89_009_dns_candidate_accepted() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let other = NodeIdentity::generate().expect("generate identity");
        let addr = format!(
            "/dns4/starbitrage.roguesignal.io/tcp/4001/p2p/{}",
            other.peer_id
        );
        let candidates = parse_dial_candidates(&[addr.clone()], identity.peer_id);
        assert_eq!(candidates.len(), 1, "DNS candidate should parse");
        assert!(candidates.contains_key(&other.peer_id));
        assert_eq!(candidates[&other.peer_id][0].to_string(), addr);
    }

    /// TC-89-011: entry missing `/p2p/<id>` is skipped without panic.
    #[test]
    fn tc_89_011_missing_peer_id_skipped() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let _ = tracing_subscriber::fmt::try_init();
        let candidates = parse_dial_candidates(
            &["/dns4/example.org/tcp/4001".to_string()],
            identity.peer_id,
        );
        assert!(candidates.is_empty(), "missing /p2p/ entry must be skipped");
    }

    /// TC-89-012: garbage multiaddr is skipped without panic.
    #[test]
    fn tc_89_012_garbage_multiaddr_skipped() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let _ = tracing_subscriber::fmt::try_init();
        let candidates = parse_dial_candidates(
            &["not a multiaddr at all".to_string()],
            identity.peer_id,
        );
        assert!(candidates.is_empty(), "garbage multiaddr must be skipped");
    }

    /// TC-89-007/008: own PeerId is filtered from both bootstrap and known-peer lists.
    #[test]
    fn tc_89_007_008_self_peer_id_filtered() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let self_addr = format!("/ip4/127.0.0.1/tcp/4001/p2p/{}", identity.peer_id);
        let candidates = parse_dial_candidates(&[self_addr], identity.peer_id);
        assert!(
            candidates.is_empty(),
            "self-referential candidate must be filtered"
        );
    }

    /// TC-89-014: existing test convention `bootstrap_nodes = [""]` still
    /// suppresses all bootstrap dialing.
    #[test]
    fn tc_89_014_empty_string_bootstrap_suppresses_dial() {
        let identity = NodeIdentity::generate().expect("generate identity");
        let _ = tracing_subscriber::fmt::try_init();
        let candidates = parse_dial_candidates(&["".to_string()], identity.peer_id);
        assert!(
            candidates.is_empty(),
            "empty string bootstrap entry must produce zero candidates"
        );
    }

    // -----------------------------------------------------------------
    // Issue #96 U4: Kademlia gossip filter
    // -----------------------------------------------------------------

    fn production_function_body<'a>(src: &'a str, name: &str) -> &'a str {
        let (prod, _tests) = src.split_once("#[cfg(test)]").expect("test marker exists");
        let sig = prod.find(&format!("pub fn {name}")).expect("function exists");
        let after_sig = &prod[sig..];
        let open = after_sig.find('{').expect("function body opens");
        let mut depth = 0i32;
        let mut end = None;
        for (i, ch) in after_sig[open..].char_indices() {
            if ch == '{' {
                depth += 1;
            } else if ch == '}' {
                depth -= 1;
                if depth == 0 {
                    end = Some(open + i + 1);
                    break;
                }
            }
        }
        let end = end.expect("function body closes");
        &after_sig[..end]
    }

    /// TC-96-079: `dial_candidates` still dials all addresses but only adds
    /// gossipable ones to the Kademlia routing table.
    #[test]
    fn tc_96_079_dial_candidates_skips_non_gossipable_for_kad() {
        let src = include_str!("transport.rs");
        let body = production_function_body(src, "dial_candidates");
        assert!(
            body.contains("is_gossipable(addr)"),
            "dial_candidates must guard kad.add_address with is_gossipable"
        );
        assert!(
            body.contains("swarm.dial(opts)"),
            "dial_candidates must still call swarm.dial"
        );
        // #111 constraint 6 (Chunk 2): the guard also excludes /p2p-circuit
        // addresses from kad.add_address (TC-111-037/059).
        assert!(
            body.contains("!is_relayed_addr(addr)"),
            "dial_candidates must exclude /p2p-circuit addresses from Kademlia"
        );
    }

    /// TC-111-037 & TC-111-059 [ANTI-REGR] (behavioral): `dial_candidates`
    /// submits the peer to the swarm dialer but feeds Kademlia ONLY the
    /// public direct address — loopback, private-LAN, and `/p2p-circuit`
    /// addresses never enter the routing table (preserving TC-96-079 and
    /// TC-96-080 semantics against a live `kad` behaviour).
    #[tokio::test]
    async fn tc_111_037_059_dial_candidates_kad_receives_only_public_direct() {
        use std::collections::HashMap;

        let identity = NodeIdentity::generate().expect("generate identity");
        let mut swarm = build_swarm_test(&identity).expect("build swarm");
        let peer_x = PeerId::random();
        let relay = PeerId::random();

        let loopback: Multiaddr = format!("/ip4/127.0.0.1/tcp/4001/p2p/{peer_x}")
            .parse()
            .unwrap();
        let lan: Multiaddr = format!("/ip4/192.168.1.9/tcp/4001/p2p/{peer_x}")
            .parse()
            .unwrap();
        let circuit: Multiaddr = format!(
            "/ip4/203.0.113.10/tcp/4001/p2p/{relay}/p2p-circuit/p2p/{peer_x}"
        )
        .parse()
        .unwrap();
        let public: Multiaddr = format!("/ip4/198.51.100.22/tcp/4001/p2p/{peer_x}")
            .parse()
            .unwrap();

        let mut candidates = HashMap::new();
        candidates.insert(
            peer_x,
            vec![
                loopback.clone(),
                lan.clone(),
                circuit.clone(),
                public.clone(),
            ],
        );

        let submitted = dial_candidates(&mut swarm, &candidates, "test");
        assert!(
            submitted.contains(&peer_x),
            "the peer is submitted to the live swarm dialer"
        );

        // Kademlia's routing table: ONLY the public direct address.
        let mut kad_addrs: Vec<Multiaddr> = Vec::new();
        for bucket in swarm.behaviour_mut().kad.kbuckets() {
            for entry in bucket.iter() {
                kad_addrs.extend(entry.node.value.iter().cloned());
            }
        }
        assert!(
            kad_addrs.contains(&public),
            "the public direct addr IS in the routing table: {kad_addrs:?}"
        );
        assert!(
            !kad_addrs.contains(&loopback),
            "loopback must never reach Kademlia: {kad_addrs:?}"
        );
        assert!(
            !kad_addrs.contains(&lan),
            "private LAN addrs must never reach Kademlia: {kad_addrs:?}"
        );
        assert!(
            !kad_addrs.contains(&circuit),
            "/p2p-circuit addrs must never reach Kademlia (TC-111-037): {kad_addrs:?}"
        );
        assert_eq!(
            kad_addrs.len(),
            1,
            "exactly ONE address (the public direct one) is stored"
        );
    }

    /// TC-111-051 (unit leg, Chunk 2): `build_swarm`'s `identify::Config`
    /// explicitly closes the libp2p-identify 0.47.0 cache backdoor —
    /// `.with_cache_size(0)` (default 100 feeds unfiltered loopback/private
    /// IPs straight into `Swarm::dial` / `NewExternalAddrOfPeer`, the #100
    /// root cause) — and keeps `.with_push_listen_addr_updates(true)` so
    /// address propagation stays live.  The multi-swarm dial-behavior leg
    /// lands with the Chunk 4 integration tests.
    #[test]
    fn tc_111_051_identify_cache_disabled() {
        let src = include_str!("transport.rs");
        let body = production_function_body(src, "build_swarm");
        assert!(
            body.contains(".with_cache_size(0)"),
            "identify::Config must set .with_cache_size(0); got:\n{body}"
        );
        assert!(
            body.contains(".with_push_listen_addr_updates(true)"),
            "identify::Config must set .with_push_listen_addr_updates(true); got:\n{body}"
        );
    }

    /// TC-96-080: `add_bootstrap_nodes` is a trusted config path and is NOT
    /// filtered — loopback bootstrap addresses are still added to Kademlia.
    #[test]
    fn tc_96_080_bootstrap_nodes_unfiltered_for_loopback() {
        let src = include_str!("transport.rs");
        let body = production_function_body(src, "add_bootstrap_nodes");
        assert!(
            body.contains(".add_address"),
            "add_bootstrap_nodes must add addresses to Kademlia"
        );
        assert!(
            !body.contains("is_gossipable"),
            "add_bootstrap_nodes must NOT filter through is_gossipable"
        );
    }

    // =========================================================================
    // #112 A4 transport tests (SE run #1662, Chunk 2) — TC-112-021
    // (versionless protocol suite constants, agent version, build_swarm).
    // =========================================================================

    // TC-112-021 (#112 A4): all transport-level protocol constants are the
    // versionless /starbitrage/* values, the Identify agent version is
    // "starbitrage/0.9.2", and build_swarm constructs an SbSwarm with zero
    // panic.
    #[test]
    fn tc_112_021_transport_protocol_constants_and_build_swarm() {
        // Derivation (A4): the Kademlia protocol is versionless.
        assert_eq!(KAD_PROTOCOL, "/starbitrage/kad");
        // Derivation (A4): the Identify protocol_version is the versionless
        // /starbitrage/identify label (asserted via the source because the
        // string is inlined into identify::Config::new).
        let src = include_str!("transport.rs");
        assert!(
            src.contains("identify::Config::new(\"/starbitrage/identify\".to_string(), key.public())"),
            "Identify protocol_version must be /starbitrage/identify"
        );
        // Derivation (A4): the agent version string is "starbitrage/<pkg>",
        // which for 0.9.2 renders as "starbitrage/0.9.2".
        assert_eq!(
            build_agent_version(),
            format!("starbitrage/{}", env!("CARGO_PKG_VERSION")),
            "agent_version must be starbitrage/<CARGO_PKG_VERSION>"
        );
        // Derivation (#120, re-baselined at v0.9.2; #16 Chunk 5; #29
        // Chunk 4 / SE #1715): the literal pin follows the workspace
        // version bump to 0.10.1.
        assert_eq!(
            build_agent_version(),
            "starbitrage/0.10.1",
            "agent_version must literally be starbitrage/0.10.1 at this release"
        );
        // Derivation (A4 / TC-112-021): build_swarm constructs the SbSwarm
        // with the versionless protocol suite with zero panic.
        let identity = NodeIdentity::generate().expect("generate identity");
        let swarm = build_swarm_test(&identity).expect("build_swarm must succeed");
        // The Kademlia behaviour exists on the constructed swarm (compile-
        // time field access doubles as the structural assertion).
        let _kad = &swarm.behaviour().kad;
        // Derivation (#120 public cutover, re-baselined at v0.9.2): the
        // Galactic Center hostname moved to starbitrage.roguesignal.io
        // (PeerId unchanged).
        assert!(
            DEFAULT_GALACTIC_CENTER_ADDR.contains("starbitrage.roguesignal.io"),
            "DEFAULT_GALACTIC_CENTER_ADDR must stay at starbitrage.roguesignal.io"
        );
    }
}
