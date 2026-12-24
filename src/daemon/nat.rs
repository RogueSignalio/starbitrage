//! Pure NAT-traversal state machines for `sbd` (issues #111, #102, #110, #116).
//!
//! Everything in this module is a **pure, `Instant`-parameterized state
//! machine**: no I/O, no swarm calls, no clocks.  The `sbd` event loop
//! drives them and executes the returned actions against the real `Swarm`,
//! which keeps every decision unit-testable with synthetic timestamps.
//!
//! Three machines live here:
//! - [`ReservationManager`] — outbound Circuit Relay v2 client reservation
//!   slots, per-relay denial backoff, and cleanup actions (#111 A1/A2).
//! - [`PreHandshakePeers`] — inbound connections staged before the Starbitrage
//!   handshake completes, with a deadline and scope-filtered `Identify`
//!   addresses (#102).
//! - [`InboundErrorRateLimiter`] — per-IP token-bucket limiter for
//!   `SwarmEvent::IncomingConnectionError` WARN logging (#110).

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use libp2p::{
    core::transport::ListenerId, multiaddr::Protocol, swarm::ConnectionId, Multiaddr, PeerId,
};

use crate::daemon::addr_filter::is_storable_for_connection;
use crate::daemon::peers::PeerReachability;

// =============================================================================
// ReservationManager (#111 A1/A2)
// =============================================================================

/// Per-relay denial backoff: a relay that refused a reservation (or whose
/// reservation listener closed with an error) is skipped for this long
/// before it is retried (TC-111-031/038).  Derivation: long enough to stop a
/// busy retry loop against a refusing relay, short enough that a transient
/// denial recovers quickly.
pub const RELAY_DENIAL_BACKOFF: Duration = Duration::from_secs(30);

/// Maximum `Identify` addresses staged per pre-handshake connection (#102).
/// Derivation: bounds the memory a hostile peer can burn by sending huge
/// Identify payloads before it has even handshaked; 16 is far above the
/// realistic listen-addr count of a Starbitrage node.
pub const MAX_STAGED_IDENTIFY_ADDRS: usize = 16;

/// State of one outbound relay-reservation slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotState {
    /// `listen_on(<relay>/p2p/<R>/p2p-circuit)` issued; the reservation
    /// request is in flight.
    Pending,
    /// `RelayClient::Event::ReservationReqAccepted` received.
    Active,
}

/// Bookkeeping for one reservation slot.
#[derive(Debug, Clone)]
pub struct ReservationSlot {
    /// Swarm listener id returned by `listen_on` for the circuit address.
    /// `None` until the caller confirms the listener started; the slot is
    /// tracked from request issuance so the cap counts in-flight requests.
    pub listener_id: Option<ListenerId>,
    /// The relay this reservation is held on.
    pub relay_peer_id: PeerId,
    /// The `<relay_base>/p2p/<R>/p2p-circuit` address being listened on.
    pub circuit_listen_addr: Multiaddr,
    /// The `/p2p-circuit/p2p/<self>` external address the swarm confirmed
    /// (via `NewListenAddr`) once the reservation was accepted.
    pub confirmed_external_addr: Option<Multiaddr>,
    /// Pending until the relay accepts the reservation.
    pub state: SlotState,
}

/// A request to open one reservation slot.  The caller executes
/// `swarm.listen_on(circuit_listen_addr)` and reports back via
/// [`ReservationManager::on_listen_issued`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReservationRequest {
    pub relay_peer_id: PeerId,
    pub circuit_listen_addr: Multiaddr,
}

/// Cleanup action the caller must execute against the `Swarm` when a
/// reservation slot goes away.  Both halves are required: `remove_listener`
/// alone does NOT emit `ExternalAddrExpired`, so the external address must be
/// removed explicitly too (0.7.1 leaked the counter and the address this way).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReservationCleanup {
    /// Call `swarm.remove_listener(listener_id)`.
    RemoveListener { listener_id: ListenerId },
    /// Call `swarm.remove_external_address(&addr)`.
    RemoveExternalAddress { addr: Multiaddr },
}

/// One connected peer evaluated as a relay candidate.
#[derive(Debug, Clone)]
pub struct RelayCandidate {
    /// PeerId of the candidate.
    pub peer_id: PeerId,
    /// Relay base transport address, e.g. `/ip4/203.0.113.10/tcp/4001`
    /// (with or without a trailing `/p2p/<R>`).
    pub base_addr: Multiaddr,
    /// Whether the peer advertised `relay_capable = true` in its handshake.
    pub relay_capable: bool,
    /// The peer's reachability as seen from this node.
    pub reachability: PeerReachability,
    /// Whether the peer is a configured bootstrap node (e.g. Galactic
    /// Center).  Non-bootstrap relays are preferred when alternatives exist
    /// so GC is never the sole required relay (#111 A1).
    pub is_bootstrap: bool,
}

/// Outbound Circuit Relay v2 client reservation bookkeeping (#111 A1/A2).
///
/// Tracks `active + pending` slots against `max_relay_reservations` across
/// diverse `relay_capable` connected peers.  Pure state machine: it never
/// touches the swarm; it returns [`ReservationRequest`]s to issue and
/// [`ReservationCleanup`]s to execute.
///
/// Invariants:
/// - `0` cap disables outbound reservations entirely (TC-111-028).
/// - At most one slot per relay `PeerId` (TC-111-027).
/// - Peers that are not `relay_capable` or are themselves `RelayOnly` are
///   never selected (TC-111-029).
/// - Non-bootstrap relays are preferred over bootstrap/GC relays whenever
///   alternatives exist (TC-111-029).
/// - A relay that denied a reservation is backed off for
///   [`RELAY_DENIAL_BACKOFF`] (TC-111-031/038).
#[derive(Debug)]
pub struct ReservationManager {
    /// This node's own PeerId (used to compute the expected confirmed
    /// external `/p2p-circuit/p2p/<self>` address).
    local_peer_id: PeerId,
    /// Maximum simultaneous outbound reservations (`active + pending`).
    max_relay_reservations: usize,
    /// Live + in-flight slots, keyed by relay PeerId.
    slots: HashMap<PeerId, ReservationSlot>,
    /// Relay PeerId -> instant until which the relay is ineligible after a
    /// denial/listener-error (TC-111-031).
    backoff_until: HashMap<PeerId, Instant>,
}

/// Extract the relay `PeerId` embedded in a circuit multiaddr — the
/// `/p2p/<relay_id>` component that precedes `/p2p-circuit` (#116).
///
/// `/ip4/1.2.3.4/tcp/4001/p2p/<R>/p2p-circuit/p2p/<self>` -> `Some(R)`.
/// Returns `None` for malformed circuit addresses with no relay `PeerId`
/// before `/p2p-circuit` (TC-116-006) and for non-circuit addresses.
pub fn relay_peer_before_circuit(addr: &Multiaddr) -> Option<PeerId> {
    for proto in addr.iter() {
        match proto {
            // The first /p2p/<id> before the /p2p-circuit marker IS the
            // relay; any /p2p/<self> suffix comes after the marker and is
            // never reached.
            Protocol::P2p(id) => return Some(id),
            // A /p2p-circuit with no preceding /p2p/<relay> is malformed
            // (TC-116-006) -> None.
            Protocol::P2pCircuit => return None,
            _ => {}
        }
    }
    None
}

impl ReservationManager {
    /// Create a manager with the given cap.  `max_relay_reservations == 0`
    /// disables outbound reservations (valid configuration).
    pub fn new(local_peer_id: PeerId, max_relay_reservations: usize) -> Self {
        Self {
            local_peer_id,
            max_relay_reservations,
            slots: HashMap::new(),
            backoff_until: HashMap::new(),
        }
    }

    /// Build the circuit listen multiaddr for a relay: `<base>/p2p/<R>/p2p-circuit`,
    /// normalizing a trailing `/p2p/<R>` on the base so it is never duplicated
    /// (TC-111-026; fixes the 0.7.1 bug where an external address was
    /// registered directly instead of going through `listen_on`).
    pub fn build_circuit_listen_addr(
        relay_base_addr: &Multiaddr,
        relay_peer_id: PeerId,
    ) -> Multiaddr {
        // True iff the base already ends with /p2p/<relay_peer_id>.
        let already_suffixed = relay_base_addr
            .iter()
            .last()
            .is_some_and(|p| matches!(p, Protocol::P2p(id) if id == relay_peer_id));
        let mut addr = relay_base_addr.clone();
        if !already_suffixed {
            addr.push(Protocol::P2p(relay_peer_id));
        }
        addr.push(Protocol::P2pCircuit);
        addr
    }

    /// The external address the swarm is expected to confirm for a circuit
    /// listener: `<circuit_listen_addr>/p2p/<local_peer_id>`.
    pub fn expected_external_addr(&self, circuit_listen_addr: &Multiaddr) -> Multiaddr {
        let mut addr = circuit_listen_addr.clone();
        addr.push(Protocol::P2p(self.local_peer_id));
        addr
    }

    /// Number of reservations in the `Active` state.
    pub fn active_reservations(&self) -> usize {
        self.slots
            .values()
            .filter(|s| s.state == SlotState::Active)
            .count()
    }

    /// Number of reservations in the `Pending` state (request in flight).
    pub fn pending_reservations(&self) -> usize {
        self.slots
            .values()
            .filter(|s| s.state == SlotState::Pending)
            .count()
    }

    /// Configured reservation cap.
    pub fn max_relay_reservations(&self) -> usize {
        self.max_relay_reservations
    }

    /// Whether `relay_peer_id` is currently eligible for a reservation:
    /// not already slotted and not inside its denial backoff window
    /// (inclusive boundary: eligible again exactly at `backoff_until`).
    pub fn is_relay_eligible(&self, relay_peer_id: &PeerId, now: Instant) -> bool {
        if self.slots.contains_key(relay_peer_id) {
            return false;
        }
        match self.backoff_until.get(relay_peer_id) {
            Some(until) => now >= *until,
            None => true,
        }
    }

    /// Compute the reservation requests the caller should issue now.
    ///
    /// Selection rules (TC-111-027..029, TC-111-038):
    /// - Skip peers that are not `relay_capable`, are `RelayOnly`, already
    ///   hold a slot, or are inside their denial backoff.
    /// - At most one slot per relay `PeerId`.
    /// - Prefer non-bootstrap relays when alternatives exist, but bootstrap
    ///   relays (e.g. Galactic Center) are used cleanly when needed.
    /// - Never exceed the `active + pending` cap; a cap of `0` yields no
    ///   requests ever.
    pub fn next_reservations(
        &self,
        candidates: &[RelayCandidate],
        now: Instant,
    ) -> Vec<ReservationRequest> {
        let used = self.slots.len();
        let free = self.max_relay_reservations.saturating_sub(used);
        if free == 0 {
            return Vec::new();
        }

        let eligible: Vec<&RelayCandidate> = candidates
            .iter()
            .filter(|c| {
                c.relay_capable
                    && c.reachability != PeerReachability::RelayOnly
                    && self.is_relay_eligible(&c.peer_id, now)
            })
            .collect();

        // Prefer non-bootstrap relays first (stable order within each group so
        // candidate order is deterministic), but fall back to bootstrap relays
        // when there are not enough alternatives — GC is one relay among
        // others, never the sole required one *when alternatives exist*.
        let mut ordered: Vec<&RelayCandidate> = Vec::with_capacity(eligible.len());
        ordered.extend(eligible.iter().copied().filter(|c| !c.is_bootstrap));
        ordered.extend(eligible.iter().copied().filter(|c| c.is_bootstrap));

        ordered
            .into_iter()
            .take(free)
            .map(|c| ReservationRequest {
                relay_peer_id: c.peer_id,
                circuit_listen_addr: Self::build_circuit_listen_addr(&c.base_addr, c.peer_id),
            })
            .collect()
    }

    /// Record that `swarm.listen_on(circuit_listen_addr)` succeeded for
    /// `relay_peer_id` (returned `listener_id`); the slot is now `Pending`
    /// until the relay accepts the reservation.
    pub fn on_listen_issued(
        &mut self,
        relay_peer_id: PeerId,
        listener_id: ListenerId,
        circuit_listen_addr: Multiaddr,
    ) {
        self.slots.insert(
            relay_peer_id,
            ReservationSlot {
                listener_id: Some(listener_id),
                relay_peer_id,
                circuit_listen_addr,
                confirmed_external_addr: None,
                state: SlotState::Pending,
            },
        );
    }

    /// Relay accepted (or renewed) the reservation
    /// (`RelayClient::Event::ReservationReqAccepted`).
    ///
    /// Returns `true` iff this transition newly promoted the slot to
    /// `Active`.  A renewal (`renewal == true`, libp2p fires it at 3/4 TTL)
    /// on an already-`Active` slot keeps `active_reservations()` unchanged —
    /// no double-count (TC-111-030).
    pub fn on_reservation_accepted(&mut self, relay_peer_id: &PeerId, renewal: bool) -> bool {
        match self.slots.get_mut(relay_peer_id) {
            Some(slot) => {
                let newly_active = slot.state != SlotState::Active;
                slot.state = SlotState::Active;
                // Renewals of active slots are a no-op beyond the state write;
                // pending slots accepting are the only "new" reservations.
                newly_active || !renewal
            }
            None => false,
        }
    }

    /// Record the external `/p2p-circuit/p2p/<self>` address the swarm
    /// confirmed for a reservation listener (delivered as `NewListenAddr`).
    pub fn on_external_addr_confirmed(&mut self, relay_peer_id: &PeerId, addr: Multiaddr) {
        if let Some(slot) = self.slots.get_mut(relay_peer_id) {
            slot.confirmed_external_addr = Some(addr);
        }
    }

    /// Match a swarm-reported circuit address to a reservation slot (#116)
    /// WITHOUT recording it — the caller applies the relay-connection scope
    /// gate first and records via [`Self::on_external_addr_confirmed`] only
    /// when the address is storable for that relay connection (TC-116-003).
    ///
    /// Matching precedence (fixes the multi-IP and DNS relay bugs, where the
    /// reported circuit base IP differs from the dialed base and the old
    /// string-prefix match never fired):
    /// 1. `listener_id == Some(lid)` when the event carries one
    ///    (`SwarmEvent::NewListenAddr`).
    /// 2. The relay `PeerId` embedded before `/p2p-circuit`
    ///    ([`relay_peer_before_circuit`]) present in `self.slots` — this is
    ///    what makes the DNS-dialed Galactic Center slot match an
    ///    IP-prefixed report (TC-116-001/002).
    /// 3. Legacy string-prefix fallback against each slot's
    ///    `circuit_listen_addr` (the 0.8.0 behavior).
    ///
    /// Returns the matched relay, if any.  Never mutates state.
    pub fn on_circuit_listen_addr(
        &mut self,
        listener_id: Option<ListenerId>,
        addr: &Multiaddr,
    ) -> Option<PeerId> {
        // 1. Exact listener match.
        if let Some(lid) = listener_id {
            if let Some(slot) = self
                .slots
                .values()
                .find(|s| s.listener_id == Some(lid))
            {
                return Some(slot.relay_peer_id);
            }
        }
        // 2. Relay PeerId embedded before /p2p-circuit.
        if let Some(relay) = relay_peer_before_circuit(addr) {
            if self.slots.contains_key(&relay) {
                return Some(relay);
            }
        }
        // 3. Legacy string-prefix fallback.
        let reported = addr.to_string();
        self.slots
            .values()
            .find(|slot| reported.starts_with(&slot.circuit_listen_addr.to_string()))
            .map(|slot| slot.relay_peer_id)
    }

    /// Record a swarm-reported circuit external address when only the address
    /// (not the relay PeerId) is known: matches via
    /// [`Self::on_circuit_listen_addr`] (listener_id unknown) and RECORDS
    /// the confirmation.
    ///
    /// Kept for the pre-#116 unit call sites; the production
    /// `SwarmEvent::NewListenAddr` path now uses the match-only
    /// `on_circuit_listen_addr` so the #116 scope gate can reject
    /// non-storable circuit addresses BEFORE they are recorded.
    pub fn on_circuit_external_addr(&mut self, addr: &Multiaddr) -> Option<PeerId> {
        let relay = self.on_circuit_listen_addr(None, addr)?;
        self.on_external_addr_confirmed(&relay, addr.clone());
        Some(relay)
    }

    /// Live slots, for maintenance sweeps and candidate exclusion.
    pub fn slots(&self) -> impl Iterator<Item = &ReservationSlot> {
        self.slots.values()
    }

    /// Whether `listener_id` belongs to one of our reservation circuit
    /// listeners (used to classify `ListenerClosed` events).
    pub fn is_reservation_listener(&self, listener_id: ListenerId) -> bool {
        self.slots
            .values()
            .any(|s| s.listener_id == Some(listener_id))
    }

    /// The reservation listener for `relay_peer_id` closed
    /// (`SwarmEvent::ListenerClosed`).
    ///
    /// * Frees the slot so the cap immediately rotates to another relay.
    /// * `is_err == true` means the relay denied the reservation (or the
    ///   reservation died): back the relay off for [`RELAY_DENIAL_BACKOFF`].
    ///
    /// Returns the cleanups the caller must execute (the listener is already
    /// closed, so its external address is the only thing left to remove).
    pub fn on_listener_closed(
        &mut self,
        listener_id: ListenerId,
        is_err: bool,
        now: Instant,
    ) -> Vec<ReservationCleanup> {
        let Some(slot) = self
            .slots
            .values()
            .find(|s| s.listener_id == Some(listener_id))
            .cloned()
        else {
            return Vec::new();
        };
        self.slots.remove(&slot.relay_peer_id);
        if is_err {
            self.backoff_until
                .insert(slot.relay_peer_id, now + RELAY_DENIAL_BACKOFF);
        }
        self.cleanup_for_slot(&slot)
    }

    /// The relay peer disconnected (`ConnectionClosed { num_established: 0 }`):
    /// drop its slot and return the cleanup actions — BOTH `remove_listener`
    /// and `remove_external_address` (TC-111-032: the 0.7.1 counter leak and
    /// address leak are fixed by removing both).
    pub fn on_relay_disconnected(&mut self, relay_peer_id: &PeerId) -> Vec<ReservationCleanup> {
        match self.slots.remove(relay_peer_id) {
            Some(slot) => self.cleanup_for_slot(&slot),
            None => Vec::new(),
        }
    }

    /// Build the cleanup list for a removed slot.  A slot whose listener was
    /// never issued has nothing to remove.  #116: BOTH address forms are
    /// cleaned from the swarm — the confirmed external address (what the
    /// swarm actually registered) AND the expected
    /// `<circuit_listen_addr>/p2p/<self>` form — because the multi-IP/DNS
    /// fix means the two may differ; remove_external_address on an
    /// unregistered address is a no-op, so pushing both is always safe.
    fn cleanup_for_slot(&self, slot: &ReservationSlot) -> Vec<ReservationCleanup> {
        let mut cleanups = Vec::new();
        if let Some(listener_id) = slot.listener_id {
            cleanups.push(ReservationCleanup::RemoveListener { listener_id });
        }
        let mut addrs: Vec<Multiaddr> = Vec::new();
        if let Some(confirmed) = &slot.confirmed_external_addr {
            addrs.push(confirmed.clone());
        }
        let expected = self.expected_external_addr(&slot.circuit_listen_addr);
        if !addrs.contains(&expected) {
            addrs.push(expected);
        }
        for addr in addrs {
            cleanups.push(ReservationCleanup::RemoveExternalAddress { addr });
        }
        cleanups
    }

    /// Reduce the reservation cap and return cleanups for the excess slots
    /// (TC-111-039).  Slots are dropped in arbitrary map order — any excess
    /// slot is as good as another because all reservations are equivalent
    /// inbound-reachability paths.
    pub fn set_max_relay_reservations(&mut self, new_cap: usize) -> Vec<ReservationCleanup> {
        self.max_relay_reservations = new_cap;
        let excess = self
            .slots
            .len()
            .saturating_sub(self.max_relay_reservations);
        let mut cleanups = Vec::new();
        let mut removed: Vec<PeerId> = Vec::new();
        for slot in self.slots.values() {
            if removed.len() >= excess {
                break;
            }
            cleanups.extend(self.cleanup_for_slot(slot));
            removed.push(slot.relay_peer_id);
        }
        for pid in removed {
            self.slots.remove(&pid);
        }
        cleanups
    }

    /// This node confirmed `DirectReachable` for itself: reservations are no
    /// longer needed, so drop every slot and return the cleanups
    /// (TC-111-039's second trigger).
    pub fn reconcile_on_direct_reachable(&mut self) -> Vec<ReservationCleanup> {
        let mut cleanups = Vec::new();
        for slot in self.slots.values() {
            cleanups.extend(self.cleanup_for_slot(slot));
        }
        self.slots.clear();
        cleanups
    }
}

// =============================================================================
// PreHandshakePeers (#102)
// =============================================================================

/// One established connection staged before its Starbitrage handshake
/// completed (#102).  Non-Starbitrage crawlers idle here for at most
/// `inbound_handshake_timeout_secs` before being disconnected, taking zero
/// `max_peers` slots and leaving zero `peers.json` entries.
#[derive(Debug, Clone)]
pub struct PreHandshakeEntry {
    /// The staged connection.
    pub connection_id: ConnectionId,
    /// Remote peer.
    pub peer_id: PeerId,
    /// Whether the connection was inbound (`true`) or dialed by us.
    pub is_inbound: bool,
    /// The connection's remote endpoint multiaddress (scope source for
    /// staged `Identify` addresses).
    pub remote_addr: Multiaddr,
    /// When the connection was established.
    pub connected_at: Instant,
    /// When the handshake deadline expires (connected_at + timeout).
    pub deadline: Instant,
    /// Scope-filtered `Identify` listen addresses received before the
    /// handshake; merged into `PeerManager` on promotion.  Capped at
    /// [`MAX_STAGED_IDENTIFY_ADDRS`].
    pub staged_listen_addrs: Vec<Multiaddr>,
}

/// Staging table for connections that have not yet completed the Starbitrage
/// handshake (#102).
///
/// Pure state machine: the `sbd` event loop feeds connection events in and
/// executes the returned decisions (disconnect on deadline/cap overflow).
/// Peers enter `PeerManager` (and take `max_peers` slots, and become
/// `peers.json`-eligible) ONLY after handshake promotion — never from here.
#[derive(Debug)]
pub struct PreHandshakePeers {
    /// Maximum simultaneously staged inbound non-favored connections
    /// (`cfg.network.max_pending_pre_handshake`).
    max_pending_pre_handshake: usize,
    /// Handshake deadline (`cfg.network.inbound_handshake_timeout_secs`).
    handshake_timeout: Duration,
    /// Staged connections keyed by `ConnectionId` (a peer that reconnects
    /// gets a NEW id, so an early `ConnectionClosed` purge never kills the
    /// later session — TC-102-011).
    entries: HashMap<ConnectionId, PreHandshakeEntry>,
}

impl PreHandshakePeers {
    /// Create a staging table with the given cap and deadline duration.
    pub fn new(max_pending_pre_handshake: usize, handshake_timeout: Duration) -> Self {
        Self {
            max_pending_pre_handshake,
            handshake_timeout,
            entries: HashMap::new(),
        }
    }

    /// Record `SwarmEvent::ConnectionEstablished`.
    ///
    /// Returns `false` when the connection must be refused/disconnected
    /// because the inbound non-favored cap is full.  Outbound connections
    /// (self-initiated) and favored peers always stage successfully.
    ///
    /// The entry carries `deadline = now + handshake_timeout`; the caller
    /// sweeps with [`Self::collect_expired`] (TC-102-002/005).
    pub fn on_connection_established(
        &mut self,
        connection_id: ConnectionId,
        peer_id: PeerId,
        is_inbound: bool,
        remote_addr: Multiaddr,
        is_favored: bool,
        now: Instant,
    ) -> bool {
        if is_inbound && !is_favored && self.entries.len() >= self.max_pending_pre_handshake {
            return false;
        }
        self.entries.insert(
            connection_id,
            PreHandshakeEntry {
                connection_id,
                peer_id,
                is_inbound,
                remote_addr,
                connected_at: now,
                deadline: now + self.handshake_timeout,
                staged_listen_addrs: Vec::new(),
            },
        );
        true
    }

    /// Stage `Identify` listen addresses received before the handshake
    /// (TC-102-003).  Each address is scope-filtered against the
    /// connection's own remote endpoint: an unroutable or wrong-scope
    /// address (e.g. a Docker `172.17.0.2` seen over a public connection) is
    /// dropped here, never reaching `PeerManager`.  Capped at
    /// [`MAX_STAGED_IDENTIFY_ADDRS`].
    pub fn stage_identify_addrs(&mut self, connection_id: ConnectionId, addrs: &[Multiaddr]) {
        let Some(entry) = self.entries.get_mut(&connection_id) else {
            return;
        };
        for addr in addrs {
            if entry.staged_listen_addrs.len() >= MAX_STAGED_IDENTIFY_ADDRS {
                break;
            }
            if is_storable_for_connection(addr, Some(&entry.remote_addr))
                && !entry.staged_listen_addrs.contains(addr)
            {
                entry.staged_listen_addrs.push(addr.clone());
            }
        }
    }

    /// Connections whose handshake deadline has passed; the caller disconnects
    /// them and discards their staged state (TC-102-005).
    pub fn collect_expired(&mut self, now: Instant) -> Vec<ConnectionId> {
        let expired: Vec<ConnectionId> = self
            .entries
            .iter()
            .filter(|(_, e)| now >= e.deadline)
            .map(|(cid, _)| *cid)
            .collect();
        for cid in &expired {
            self.entries.remove(cid);
        }
        expired
    }

    /// Purge one connection (early `ConnectionClosed` or handshake
    /// promotion) and return the staged entry so the caller can merge its
    /// addresses into `PeerManager` on the promotion path (TC-102-004/011).
    pub fn purge(&mut self, connection_id: &ConnectionId) -> Option<PreHandshakeEntry> {
        self.entries.remove(connection_id)
    }

    /// Look up one staged entry.
    pub fn get(&self, connection_id: &ConnectionId) -> Option<&PreHandshakeEntry> {
        self.entries.get(connection_id)
    }

    /// Whether any staged connection belongs to `peer` (Identify events
    /// arrive with a peer id but not a connection id, so the `sbd` event loop
    /// needs a peer-keyed probe).
    pub fn has_peer(&self, peer_id: &PeerId) -> bool {
        self.entries.values().any(|e| e.peer_id == *peer_id)
    }

    /// Number of currently staged connections.
    pub fn pending_pre_handshake(&self) -> usize {
        self.entries.len()
    }
}

// =============================================================================
// InboundErrorRateLimiter (#110)
// =============================================================================

/// Decision returned by [`InboundErrorRateLimiter::allow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllowDecision {
    /// `true` when the event should be logged at `WARN`.
    pub allowed: bool,
    /// How many events from this IP were suppressed since the last allowed
    /// one; the WARN line reports it as `suppressed_since_last` and the
    /// counter resets to 0 whenever an event is allowed (TC-110-005).
    pub suppressed_since_last: u64,
}

/// Per-IP token bucket state.
#[derive(Debug, Clone)]
struct RateBucket {
    /// Remaining tokens; starts full at `burst`.
    tokens: u32,
    /// Last refill instant; refills accrue from here.
    last_refill: Instant,
    /// Suppressed events since the last allowed event.
    suppressed_since_last: u64,
    /// Most recent activity; drives LRU eviction at the IP cap.
    last_seen: Instant,
}

/// Token-bucket rate limiter for `SwarmEvent::IncomingConnectionError` WARN
/// logging (#110).
///
/// - Keyed by remote **IP address only** — never the ephemeral source port
///   (TC-110-003/004: five rapid failures from five distinct ports of the
///   same IP share one bucket).
/// - Non-IP `send_back_addr` multiaddrs share a single fallback bucket.
/// - `burst = 3` tokens, refill `1 token / 30 s` (TC-110-003/005).
/// - Bounded to `MAX_TRACKED_IPS` (1024) entries: when full, the
///   least-recently-seen bucket is evicted so a spoofed-source flood cannot
///   grow the table unboundedly (TC-110-006).
#[derive(Debug)]
pub struct InboundErrorRateLimiter {
    burst: u32,
    refill_every: Duration,
    buckets: HashMap<Option<IpAddr>, RateBucket>,
}

/// Maximum tracked source IPs (memory-bound DoS guard, TC-110-006).
/// Derivation: 1024 entries × ~50 bytes keeps the limiter table trivially
/// small while covering every plausible concurrent scanner population.
pub const MAX_TRACKED_IPS: usize = 1024;

/// Token-bucket burst size (TC-110-003).
pub const INBOUND_ERROR_BURST: u32 = 3;

impl Default for InboundErrorRateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl InboundErrorRateLimiter {
    /// Create a limiter with the #110 parameters: burst 3, refill 1/30 s,
    /// 1024-IP cap.
    pub fn new() -> Self {
        Self {
            burst: INBOUND_ERROR_BURST,
            refill_every: Duration::from_secs(30),
            buckets: HashMap::new(),
        }
    }

    /// Extract the `IpAddr` from a `send_back_addr` multiaddress (the first
    /// `Ip4`/`Ip6` component).  Returns `None` for non-IP addresses, which
    /// share the fallback bucket.
    pub fn ip_from_send_back_addr(addr: &Multiaddr) -> Option<IpAddr> {
        addr.iter().find_map(|p| match p {
            Protocol::Ip4(ip) => Some(IpAddr::V4(ip)),
            Protocol::Ip6(ip) => Some(IpAddr::V6(ip)),
            _ => None,
        })
    }

    /// Number of tracked buckets (for the 1024-IP cap assertions).
    pub fn len(&self) -> usize {
        self.buckets.len()
    }

    /// True when no bucket is tracked.
    pub fn is_empty(&self) -> bool {
        self.buckets.is_empty()
    }

    /// Decide whether an `IncomingConnectionError` from `send_back_addr`
    /// should be logged at `WARN`.
    ///
    /// Token-bucket semantics (TC-110-003/005):
    /// - A new bucket starts full (`burst` tokens).
    /// - An allowed event consumes one token and reports/resets
    ///   `suppressed_since_last`.
    /// - A suppressed event increments `suppressed_since_last`.
    /// - Tokens refill at 1 per `refill_every` (accrued lazily from
    ///   `last_refill`, capped at `burst` — a long-idle IP never accumulates
    ///   more than the burst).
    pub fn allow(&mut self, send_back_addr: &Multiaddr, now: Instant) -> AllowDecision {
        let key = Self::ip_from_send_back_addr(send_back_addr);
        // Copy the parameters first: the bucket path below mutably borrows
        // `self.buckets`, and locals keep the closures/conflict-free.
        let burst = self.burst;
        let refill_every = self.refill_every;

        if let Some(bucket) = self.buckets.get_mut(&key) {
            // Lazy refill: accrue whole refill periods elapsed since the last
            // refill, consuming them from the remainder so sub-period time is
            // never double-counted.
            let elapsed = now.saturating_duration_since(bucket.last_refill);
            let refills = (elapsed.as_nanos() / refill_every.as_nanos()) as u32;
            if refills > 0 {
                bucket.tokens = burst.min(bucket.tokens + refills);
                bucket.last_refill += refill_every * refills;
            }
        } else {
            // New IP: evict the least-recently-seen bucket at the cap BEFORE
            // inserting, so `len()` never exceeds MAX_TRACKED_IPS.
            if self.buckets.len() >= MAX_TRACKED_IPS {
                self.evict_lru();
            }
            self.buckets.insert(
                key,
                RateBucket {
                    tokens: burst,
                    last_refill: now,
                    suppressed_since_last: 0,
                    last_seen: now,
                },
            );
        }

        let bucket = self.buckets.get_mut(&key).expect("bucket present");
        bucket.last_seen = now;
        if bucket.tokens > 0 {
            bucket.tokens -= 1;
            let suppressed = bucket.suppressed_since_last;
            bucket.suppressed_since_last = 0;
            AllowDecision {
                allowed: true,
                suppressed_since_last: suppressed,
            }
        } else {
            bucket.suppressed_since_last += 1;
            AllowDecision {
                allowed: false,
                suppressed_since_last: bucket.suppressed_since_last,
            }
        }
    }

    /// Evict the least-recently-seen bucket (TC-110-006).  Uses linear scan:
    /// 1024 entries max keeps this trivially cheap even on every insert.
    fn evict_lru(&mut self) {
        if let Some(oldest_key) = self
            .buckets
            .iter()
            .min_by_key(|(_, b)| b.last_seen)
            .map(|(k, _)| *k)
        {
            self.buckets.remove(&oldest_key);
        }
    }
}

/// Render a full `std::error::Error` source chain on one line for WARN logs
/// (`err: cause: root cause`), so `IncomingConnectionError` upgrade failures
/// are never reduced to just the top-level message (#110: the 2026-12-10 GC
/// silent-EOF failure hid the EOF detail).
pub fn format_error_chain(err: &dyn std::error::Error) -> String {
    let mut parts = vec![err.to_string()];
    let mut source = err.source();
    while let Some(e) = source {
        parts.push(e.to_string());
        source = e.source();
    }
    parts.join(": ")
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn make_peer() -> PeerId {
        PeerId::random()
    }

    fn m(addr: &str) -> Multiaddr {
        addr.parse().expect("valid multiaddr")
    }

    // -------------------------------------------------------------------------
    // ReservationManager — TC-111-026 .. TC-111-032, TC-111-038/039
    // -------------------------------------------------------------------------

    fn candidate(peer: PeerId, ip: &str, relay_capable: bool) -> RelayCandidate {
        RelayCandidate {
            peer_id: peer,
            base_addr: m(&format!("/ip4/{ip}/tcp/4001")),
            relay_capable,
            reachability: if relay_capable {
                PeerReachability::Direct
            } else {
                PeerReachability::RelayOnly
            },
            is_bootstrap: false,
        }
    }

    // TC-111-026 [ANTI-REGR]: circuit listen addrs normalize the trailing
    // /p2p/<R> so it is never duplicated, and reservations always go through
    // listen_on(<base>/p2p/<R>/p2p-circuit) — never the 0.7.1
    // add_external_address("/p2p/<R>") path.
    #[test]
    fn tc_111_026_build_circuit_listen_addr_normalizes_p2p_suffix() {
        let relay = make_peer();
        // (a) base without /p2p/ — the suffix is appended exactly once.
        let base = m("/ip4/203.0.113.10/tcp/4001");
        let addr = ReservationManager::build_circuit_listen_addr(&base, relay);
        assert_eq!(
            addr,
            m(&format!("/ip4/203.0.113.10/tcp/4001/p2p/{relay}/p2p-circuit"))
        );

        // (b) base already carrying /p2p/<R> — zero duplicate /p2p/<R>.
        // Derivation (#120): the DNS base fixture follows the Galactic
        // Center hostname cutover (starbitrage.roguesignal.io).
        let based = m(&format!(
            "/dns4/starbitrage.roguesignal.io/tcp/4001/p2p/{relay}"
        ));
        let addr = ReservationManager::build_circuit_listen_addr(&based, relay);
        assert_eq!(
            addr,
            m(&format!(
                "/dns4/starbitrage.roguesignal.io/tcp/4001/p2p/{relay}/p2p-circuit"
            ))
        );

        // Structural guard: the manager API only ever issues listen_on-shaped
        // circuit addrs; there is no direct external-address registration path
        // in nat.rs (the guard string checks for the 0.7.1 API name).
        let src = include_str!("nat.rs");
        let (prod, _tests) = src.split_once("#[cfg(test)]").expect("test marker");
        assert!(
            !prod.contains("add_external_address("),
            "nat.rs must never register external addresses directly (0.7.1 bug regression)"
        );
    }

    // TC-111-027 [BVA]: non-identity cap 2 with 4 relay-capable candidates —
    // exactly 2 listen_on calls (active + pending == 2), later candidates
    // held as standby.
    #[test]
    fn tc_111_027_cap_two_one_slot_per_relay_standby() {
        let self_id = make_peer();
        let mut mgr = ReservationManager::new(self_id, 2);
        let now = Instant::now();

        let r1 = make_peer();
        let r2 = make_peer();
        let r3 = make_peer();
        let r4 = make_peer();
        let candidates = vec![
            candidate(r1, "203.0.113.101", true),
            candidate(r2, "203.0.113.102", true),
            candidate(r3, "203.0.113.103", true),
            candidate(r4, "203.0.113.104", true),
        ];

        // First maintenance round: exactly cap 2 requests.
        let requests = mgr.next_reservations(&candidates, now);
        assert_eq!(requests.len(), 2, "cap 2 -> exactly 2 listen_on calls");
        assert_eq!(requests[0].relay_peer_id, r1);
        assert_eq!(requests[1].relay_peer_id, r2);

        // Caller issues both listen_ons; R1 accepted (active), R2 in flight.
        mgr.on_listen_issued(r1, ListenerId::next(), requests[0].circuit_listen_addr.clone());
        mgr.on_listen_issued(r2, ListenerId::next(), requests[1].circuit_listen_addr.clone());
        assert!(mgr.on_reservation_accepted(&r1, false));
        assert_eq!(mgr.active_reservations(), 1);
        assert_eq!(mgr.pending_reservations(), 1);

        // R5 connects: active + pending == 2 == cap, so zero further requests.
        let r5 = make_peer();
        let mut with_r5 = candidates.clone();
        with_r5.push(candidate(r5, "203.0.113.105", true));
        let round2 = mgr.next_reservations(&with_r5, now);
        assert!(
            round2.is_empty(),
            "R3, R4, R5 must be held as standby without exceeding cap 2; got {round2:?}"
        );
        // Derivation: active (1) + pending (1) == cap (2) == total listen_ons.
        assert_eq!(mgr.active_reservations() + mgr.pending_reservations(), 2);
    }

    // TC-111-028 [BVA]: cap 0 disables outbound reservations entirely; cap 1
    // with 3 relays acquires exactly one.
    #[test]
    fn tc_111_028_cap_zero_disables_cap_one_limits() {
        let self_id = make_peer();
        let now = Instant::now();

        // Cap 0: zero listen_on calls ever.
        let mgr0 = ReservationManager::new(self_id, 0);
        let candidates = vec![
            candidate(make_peer(), "203.0.113.201", true),
            candidate(make_peer(), "203.0.113.202", true),
            candidate(make_peer(), "203.0.113.203", true),
        ];
        assert!(
            mgr0.next_reservations(&candidates, now).is_empty(),
            "cap 0 must issue zero reservation requests"
        );

        // Cap 1: exactly one reservation across 3 relays.
        let mut mgr1 = ReservationManager::new(self_id, 1);
        let requests = mgr1.next_reservations(&candidates, now);
        assert_eq!(requests.len(), 1, "cap 1 -> exactly 1 reservation");
        let relay = requests[0].relay_peer_id;
        mgr1.on_listen_issued(relay, ListenerId::next(), requests[0].circuit_listen_addr.clone());
        assert!(mgr1.on_reservation_accepted(&relay, false));
        assert_eq!(mgr1.active_reservations(), 1);
        // Further maintenance adds nothing.
        assert!(mgr1.next_reservations(&candidates, now).is_empty());
    }

    // TC-111-029: candidate selection skips non-relay-capable and RelayOnly
    // peers, works with zero GC dependency when alternative relays exist,
    // and prefers non-bootstrap relays.
    #[test]
    fn tc_111_029_candidate_selection_skips_ineligible_and_prefers_non_bootstrap() {
        let self_id = make_peer();
        let now = Instant::now();

        let p_norelay = make_peer();
        let p_nat = make_peer();
        let r1 = make_peer();
        let r2 = make_peer();

        let cands = vec![
            RelayCandidate {
                peer_id: p_norelay,
                base_addr: m("/ip4/203.0.113.9/tcp/4001"),
                relay_capable: false, // P_norelay
                reachability: PeerReachability::Direct,
                is_bootstrap: false,
            },
            RelayCandidate {
                peer_id: p_nat,
                base_addr: m("/ip4/203.0.113.10/tcp/4001"),
                relay_capable: true,
                reachability: PeerReachability::RelayOnly, // P_nat
                is_bootstrap: false,
            },
            RelayCandidate {
                peer_id: r1,
                base_addr: m("/ip4/203.0.113.11/tcp/4001"),
                relay_capable: true,
                reachability: PeerReachability::Direct,
                is_bootstrap: false, // R_non_gc
            },
            RelayCandidate {
                peer_id: r2,
                base_addr: m("/ip4/203.0.113.12/tcp/4001"),
                relay_capable: true,
                reachability: PeerReachability::Direct,
                is_bootstrap: false, // R_non_gc_2
            },
        ];
        // GC is NOT connected: absent from the candidate list entirely.

        let mgr = ReservationManager::new(self_id, 2);
        let selected = mgr.next_reservations(&cands, now);
        assert_eq!(selected.len(), 2, "cap 2 with two eligible relays");
        assert_eq!(selected[0].relay_peer_id, r1);
        assert_eq!(selected[1].relay_peer_id, r2);

        // Bootstrap preference: with a bootstrap (GC) relay listed BEFORE a
        // non-bootstrap relay, the non-bootstrap relay is still selected first.
        let mut with_gc = cands.clone();
        let gc = make_peer();
        with_gc.insert(
            0,
            RelayCandidate {
                // Derivation (#120): GC relay base follows the domain cutover.
                peer_id: gc,
                base_addr: m("/dns4/starbitrage.roguesignal.io/tcp/4001"),
                relay_capable: true,
                reachability: PeerReachability::Direct,
                is_bootstrap: true,
            },
        );
        let mgr_b = ReservationManager::new(self_id, 2);
        let selected = mgr_b.next_reservations(&with_gc, now);
        assert_eq!(selected.len(), 2);
        assert_eq!(
            selected[0].relay_peer_id, r1,
            "non-bootstrap relays must be preferred over the GC relay when both exist"
        );

        // But when the GC relay is the ONLY relay, it is used cleanly.
        let only_gc = vec![with_gc[0].clone()];
        let mgr_gc = ReservationManager::new(self_id, 2);
        let selected = mgr_gc.next_reservations(&only_gc, now);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].relay_peer_id, gc);
    }

    // TC-111-030 [ANTI-REGR]: initial reservation acceptance transitions the
    // slot to Active; a 3/4-TTL renewal does NOT double-count.
    #[test]
    fn tc_111_030_renewal_does_not_double_count() {
        let self_id = make_peer();
        let mut mgr = ReservationManager::new(self_id, 3);
        let now = Instant::now();
        let r1 = make_peer();

        let req = mgr
            .next_reservations(&[candidate(r1, "203.0.113.10", true)], now)
            .pop()
            .expect("one request");
        mgr.on_listen_issued(r1, ListenerId::next(), req.circuit_listen_addr.clone());

        // Initial acceptance (renewal = false) -> active.
        assert!(
            mgr.on_reservation_accepted(&r1, false),
            "initial acceptance must newly activate the slot"
        );
        assert_eq!(mgr.active_reservations(), 1);

        // Confirm the external /p2p-circuit addr (swarm NewListenAddr path).
        let expected = mgr.expected_external_addr(&req.circuit_listen_addr);
        mgr.on_external_addr_confirmed(&r1, expected.clone());

        // Renewal (renewal = true) keeps active_reservations == 1.
        assert!(
            !mgr.on_reservation_accepted(&r1, true),
            "renewal of an active slot is not a new activation"
        );
        assert_eq!(mgr.active_reservations(), 1, "no double-increment on renewal");

        // External address was recorded exactly once (no duplicates possible:
        // the slot stores an Option, and cleanup removes it).
        let slot = mgr
            .slots
            .get(&r1)
            .expect("slot retained after renewal");
        assert_eq!(slot.confirmed_external_addr.as_ref(), Some(&expected));
    }

    // TC-111-031 [BVA]: denial frees the pending slot, backs the relay off
    // for exactly 30 s, and immediately rotates to the standby relay.
    #[test]
    fn tc_111_031_denial_backoff_thirty_secs_and_rotation() {
        let self_id = make_peer();
        let mut mgr = ReservationManager::new(self_id, 2);
        let t0 = Instant::now();

        let r1 = make_peer();
        let r2 = make_peer();
        let r3 = make_peer();
        let candidates = vec![
            candidate(r1, "203.0.113.10", true),
            candidate(r2, "203.0.113.11", true),
            candidate(r3, "203.0.113.12", true),
        ];

        // R1 active, R2 pending, R3 available.  Keep the issued listener ids
        // so the ListenerClosed event can name R2's listener exactly.
        let reqs = mgr.next_reservations(&candidates, t0);
        assert_eq!(reqs.len(), 2);
        let l1 = ListenerId::next();
        mgr.on_listen_issued(r1, l1, reqs[0].circuit_listen_addr.clone());
        let l2 = ListenerId::next();
        mgr.on_listen_issued(r2, l2, reqs[1].circuit_listen_addr.clone());
        assert!(mgr.on_reservation_accepted(&r1, false));

        // R2 denies at t = 0 (ListenerClosed with error).
        let cleanups = mgr.on_listener_closed(l2, true, t0);
        assert_eq!(mgr.pending_reservations(), 0, "R2 pending slot freed");
        assert_eq!(mgr.active_reservations(), 1);

        // Immediate rotation to R3.
        let rotation = mgr.next_reservations(&candidates, t0);
        assert_eq!(rotation.len(), 1, "manager rotates to R3 immediately");
        assert_eq!(rotation[0].relay_peer_id, r3);

        // Cleanups: listener closed already, external addr for R2 removed.
        assert!(
            cleanups
                .iter()
                .any(|c| matches!(c, ReservationCleanup::RemoveExternalAddress { .. })),
            "denial must still remove the pending slot's external address"
        );

        // Backoff boundaries: ineligible at t = 29 s, eligible at t = 30 s.
        assert!(!mgr.is_relay_eligible(&r2, t0 + Duration::from_secs(29)));
        assert!(mgr.is_relay_eligible(&r2, t0 + Duration::from_secs(30)));
    }

    // TC-111-032 [ANTI-REGR] (unit leg): relay disconnect removes the slot,
    // returns BOTH remove_listener and remove_external_address, decrements
    // active 1 -> 0, and the freed cap immediately serves R2.
    #[test]
    fn tc_111_032_relay_disconnect_cleans_both_listener_and_external_addr() {
        let self_id = make_peer();
        let mut mgr = ReservationManager::new(self_id, 1);
        let now = Instant::now();

        let r1 = make_peer();
        let r2 = make_peer();
        let req = mgr
            .next_reservations(&[candidate(r1, "203.0.113.10", true)], now)
            .pop()
            .expect("request for R1");
        let l1 = ListenerId::next();
        mgr.on_listen_issued(r1, l1, req.circuit_listen_addr.clone());
        assert!(mgr.on_reservation_accepted(&r1, false));
        let a1 = mgr.expected_external_addr(&req.circuit_listen_addr);
        mgr.on_external_addr_confirmed(&r1, a1.clone());
        assert_eq!(mgr.active_reservations(), 1);

        // R1 disconnects (ConnectionClosed { num_established: 0 }).
        let cleanups = mgr.on_relay_disconnected(&r1);
        assert_eq!(mgr.active_reservations(), 0, "counter must not leak");
        assert!(cleanups.contains(&ReservationCleanup::RemoveListener { listener_id: l1 }));
        assert!(cleanups.contains(&ReservationCleanup::RemoveExternalAddress { addr: a1 }));

        // The freed slot immediately serves R2 (0 -> 1).
        let rotation = mgr.next_reservations(&[candidate(r2, "203.0.113.11", true)], now);
        assert_eq!(rotation.len(), 1);
        assert_eq!(rotation[0].relay_peer_id, r2);
    }

    // TC-111-038: all relays in 30 s backoff -> zero busy-loop retries; a
    // fresh relay completing handshake is reserved on immediately.
    #[test]
    fn tc_111_038_backed_off_relays_not_retried_fresh_relay_used() {
        let self_id = make_peer();
        let mut mgr = ReservationManager::new(self_id, 2);
        let t0 = Instant::now();

        let r1 = make_peer();
        let r2 = make_peer();
        // Both relays deny at t = 0.
        for relay in [r1, r2].iter() {
            let req = mgr
                .next_reservations(&[candidate(*relay, "203.0.113.10", true)], t0)
                .pop()
                .expect("request issued");
            let lid = ListenerId::next();
            mgr.on_listen_issued(*relay, lid, req.circuit_listen_addr.clone());
            mgr.on_listener_closed(lid, true, t0);
        }

        // Tick maintenance at t = 1..4 s against the backed-off relays:
        // zero re-requests (no busy loop).
        for t in 1..4 {
            let requests =
                mgr.next_reservations(&[candidate(r1, "203.0.113.10", true)], t0 + Duration::from_secs(t));
            assert!(
                requests.is_empty(),
                "t={t}s: backed-off relay must not be retried (got {requests:?})"
            );
        }

        // R_fresh completes handshake at t = 5 s -> reserved immediately.
        let r_fresh = make_peer();
        let requests = mgr.next_reservations(
            &[
                candidate(r1, "203.0.113.10", true),
                candidate(r_fresh, "203.0.113.99", true),
            ],
            t0 + Duration::from_secs(5),
        );
        assert_eq!(requests.len(), 1, "fresh relay reserved immediately");
        assert_eq!(requests[0].relay_peer_id, r_fresh);
    }

    // TC-111-039: cap reduction (or confirmed DirectReachable) removes the
    // excess circuit listeners via BOTH remove_listener and
    // remove_external_address, leaving active_reservations consistent.
    #[test]
    fn tc_111_039_cap_reduction_and_direct_reachable_reconcile() {
        let self_id = make_peer();
        let mut mgr = ReservationManager::new(self_id, 2);
        let now = Instant::now();

        let mut listener_ids = Vec::new();
        let relays = [make_peer(), make_peer()];
        let reqs = mgr.next_reservations(
            &[
                candidate(relays[0], "203.0.113.10", true),
                candidate(relays[1], "203.0.113.11", true),
            ],
            now,
        );
        assert_eq!(reqs.len(), 2);
        for req in reqs.iter() {
            let lid = ListenerId::next();
            mgr.on_listen_issued(req.relay_peer_id, lid, req.circuit_listen_addr.clone());
            assert!(mgr.on_reservation_accepted(&req.relay_peer_id, false));
            let addr = mgr.expected_external_addr(&req.circuit_listen_addr);
            mgr.on_external_addr_confirmed(&req.relay_peer_id, addr);
            listener_ids.push(lid);
        }
        assert_eq!(mgr.active_reservations(), 2);

        // Cap 2 -> 1: exactly one slot's cleanups returned, both halves
        // present; remaining actives match.
        let cleanups = mgr.set_max_relay_reservations(1);
        assert_eq!(mgr.active_reservations(), 1, "active matches remaining listeners");
        assert_eq!(
            cleanups
                .iter()
                .filter(|c| matches!(c, ReservationCleanup::RemoveListener { .. }))
                .count(),
            1
        );
        assert_eq!(
            cleanups
                .iter()
                .filter(|c| matches!(c, ReservationCleanup::RemoveExternalAddress { .. }))
                .count(),
            1
        );

        // Confirmed DirectReachable: all remaining slots dropped, both halves.
        let cleanups = mgr.reconcile_on_direct_reachable();
        assert_eq!(mgr.active_reservations(), 0);
        assert!(cleanups.len() >= 2, "listener + external address both removed");
    }

    // -------------------------------------------------------------------------
    // PreHandshakePeers — TC-102-002, TC-102-003, TC-102-011
    // -------------------------------------------------------------------------

    // TC-102-002: ConnectionEstablished without a handshake stages the peer
    // in PreHandshakePeers (never in PeerManager — the caller owns that
    // promotion) for both dialer and listener roles.
    #[test]
    fn tc_102_002_connection_established_stages_pre_handshake() {
        let mut pre = PreHandshakePeers::new(10, Duration::from_secs(10));
        let now = Instant::now();
        let peer = make_peer();
        let remote = m("/ip4/203.0.113.20/tcp/51111");

        // Dialer role.
        assert!(pre.on_connection_established(
            ConnectionId::new_unchecked(1),
            peer,
            false,
            remote.clone(),
            false,
            now
        ));
        // Listener role.
        assert!(pre.on_connection_established(
            ConnectionId::new_unchecked(2),
            make_peer(),
            true,
            m("/ip4/203.0.113.21/tcp/51112"),
            false,
            now
        ));
        assert_eq!(pre.pending_pre_handshake(), 2);
        assert!(pre.get(&ConnectionId::new_unchecked(1)).is_some());
        assert_eq!(pre.get(&ConnectionId::new_unchecked(1)).unwrap().peer_id, peer);

        // Inbound non-favored cap: a table at its limit refuses the next one.
        let mut capped = PreHandshakePeers::new(1, Duration::from_secs(10));
        assert!(capped.on_connection_established(
            ConnectionId::new_unchecked(10),
            make_peer(),
            true,
            remote.clone(),
            false,
            now
        ));
        assert!(
            !capped.on_connection_established(
                ConnectionId::new_unchecked(11),
                make_peer(),
                true,
                remote.clone(),
                false,
                now
            ),
            "inbound non-favored connection beyond the cap must be refused"
        );
        // Favored peers bypass the cap (operator-configured trust).
        assert!(capped.on_connection_established(
            ConnectionId::new_unchecked(12),
            make_peer(),
            true,
            remote,
            true,
            now
        ));
    }

    // TC-102-003: Identify addresses arriving before the handshake are staged
    // scope-filtered — the public addr is staged, the Docker 172.17.0.2 addr
    // is dropped by the A4 filter, and nothing touches PeerManager.
    #[test]
    fn tc_102_003_identify_addrs_staged_scope_filtered() {
        let mut pre = PreHandshakePeers::new(10, Duration::from_secs(10));
        let now = Instant::now();
        let peer = make_peer();
        let cid = ConnectionId::new_unchecked(7);
        pre.on_connection_established(
            cid,
            peer,
            true,
            m("/ip4/203.0.113.20/tcp/51111"), // public connection
            false,
            now,
        );

        pre.stage_identify_addrs(
            cid,
            &[
                m("/ip4/203.0.113.20/tcp/4001"),
                m("/ip4/172.17.0.2/tcp/4001"), // private over public conn: dropped
            ],
        );
        let entry = pre.get(&cid).expect("entry staged");
        assert_eq!(
            entry.staged_listen_addrs,
            vec![m("/ip4/203.0.113.20/tcp/4001")],
            "scope-valid addr staged, 172.17.0.2 dropped by the A4 filter"
        );

        // Staged list is capped at MAX_STAGED_IDENTIFY_ADDRS.
        let bulk: Vec<Multiaddr> = (0..40)
            .map(|i| m(&format!("/ip4/203.0.113.30/tcp/{}000", i + 1)))
            .collect();
        pre.stage_identify_addrs(cid, &bulk);
        let staged = pre.get(&cid).unwrap().staged_listen_addrs.len();
        assert!(
            staged <= MAX_STAGED_IDENTIFY_ADDRS,
            "staged addr count {staged} must be capped at {MAX_STAGED_IDENTIFY_ADDRS}"
        );
    }

    // TC-102-011 [ADV]: an early ConnectionClosed purges the stale entry, and
    // the later handshaked session (new ConnectionId, fresh deadline) is not
    // killed by the expired deadline of the first attempt.
    #[test]
    fn tc_102_011_early_close_purge_does_not_kill_later_session() {
        let mut pre = PreHandshakePeers::new(10, Duration::from_secs(5));
        let t0 = Instant::now();
        let peer = make_peer();

        // First attempt: enters at t = 0 with a 5 s deadline.
        let cid1 = ConnectionId::new_unchecked(100);
        pre.on_connection_established(
            cid1,
            peer,
            true,
            m("/ip4/203.0.113.20/tcp/40000"),
            false,
            t0,
        );
        // Early disconnect at t = 1 s purges the stale timer immediately.
        let purged = pre.purge(&cid1);
        assert!(purged.is_some(), "early ConnectionClosed purges the entry");
        assert_eq!(pre.pending_pre_handshake(), 0);

        // Reconnect at t = 4 s with a NEW ConnectionId and fresh deadline.
        let cid2 = ConnectionId::new_unchecked(101);
        pre.on_connection_established(
            cid2,
            peer,
            true,
            m("/ip4/203.0.113.20/tcp/40001"),
            false,
            t0 + Duration::from_secs(4),
        );

        // Sweeping past the FIRST attempt's t = 5 s deadline (e.g. at 6 s)
        // must not touch the second session, whose own deadline is 4 + 5 = 9 s.
        let expired = pre.collect_expired(t0 + Duration::from_secs(6));
        assert!(expired.is_empty(), "later session must survive the stale deadline");
        assert!(pre.get(&cid2).is_some());

        // Its own deadline still fires at 9 s.
        let expired = pre.collect_expired(t0 + Duration::from_secs(9));
        assert_eq!(expired, vec![cid2]);
        assert_eq!(pre.pending_pre_handshake(), 0);
    }

    // -------------------------------------------------------------------------
    // InboundErrorRateLimiter — TC-110-003 .. TC-110-006
    // -------------------------------------------------------------------------

    fn sb(ip: &str, port: u16) -> Multiaddr {
        m(&format!("/ip4/{ip}/tcp/{port}"))
    }

    // TC-110-003 [BVA]: burst 3, refill 1/30 s, keyed by IP — five rapid
    // failures from five distinct ephemeral ports of one IP: the first three
    // allowed, the fourth and fifth suppressed.
    #[test]
    fn tc_110_003_token_bucket_keys_on_ip_not_port() {
        let mut limiter = InboundErrorRateLimiter::new();
        let t0 = Instant::now();
        let ip = "198.51.100.7";

        // Events 1-3 at t=0.0/0.2/0.4 s from ports 50001..50003: allowed.
        for (i, t_off) in [(1u16, 0u64), (2, 200), (3, 400)] {
            let d = limiter.allow(&sb(ip, 50000 + i), t0 + Duration::from_millis(t_off));
            assert!(d.allowed, "event {i} must be allowed (burst = 3)");
            assert_eq!(d.suppressed_since_last, 0, "event {i}: nothing suppressed yet");
        }

        // Event 4 at t = 1.0 s: suppressed (0 tokens, 0 refills).
        let d = limiter.allow(&sb(ip, 50004), t0 + Duration::from_secs(1));
        assert!(!d.allowed, "event 4 (< 30 s) must be suppressed");
        // Event 5 at t = 29 s: still no refill -> suppressed.
        let d = limiter.allow(&sb(ip, 50005), t0 + Duration::from_secs(29));
        assert!(!d.allowed, "event 5 (< 30 s) must be suppressed");
        // Derivation: 2 events (4 and 5) were suppressed since the last
        // allowed event, which TC-110-005 reads back on the next allow.
    }

    // TC-110-004: distinct IPs never cross-suppress — first failure from a
    // brand-new IPv4 and IPv6 source logs immediately with suppressed = 0.
    #[test]
    fn tc_110_004_no_cross_ip_suppression() {
        let mut limiter = InboundErrorRateLimiter::new();
        let t0 = Instant::now();

        // Drain the 198.51.100.7 bucket first (continuing TC-110-003's state).
        for _ in 0..3 {
            limiter.allow(&sb("198.51.100.7", 50001), t0);
        }
        let _ = limiter.allow(&sb("198.51.100.7", 50002), t0);
        let _ = limiter.allow(&sb("198.51.100.7", 50003), t0);

        // Distinct IPv4 and IPv6 sources log immediately with 0 suppressed.
        let d = limiter.allow(&sb("203.0.113.88", 60001), t0 + Duration::from_secs(2));
        assert!(d.allowed, "first failure from a distinct IPv4 must log");
        assert_eq!(d.suppressed_since_last, 0);

        let d = limiter.allow(
            &m("/ip6/2001:db8::9/tcp/44100"),
            t0 + Duration::from_secs(2),
        );
        assert!(d.allowed, "first failure from a distinct IPv6 must log");
        assert_eq!(d.suppressed_since_last, 0);
    }

    // TC-110-005 [BVA]: refill boundary and suppressed counter semantics.
    #[test]
    fn tc_110_005_refill_boundary_and_suppressed_reset() {
        let mut limiter = InboundErrorRateLimiter::new();
        let t0 = Instant::now();
        let ip = "198.51.100.7";

        // Burst consumed at t = 0 (3 events).
        for i in 1..=3u16 {
            assert!(limiter.allow(&sb(ip, 50000 + i), t0).allowed);
        }
        // Two suppressed events during t = 1..29 s.
        assert!(!limiter.allow(&sb(ip, 50010), t0 + Duration::from_secs(1)).allowed);
        assert!(!limiter.allow(&sb(ip, 50011), t0 + Duration::from_secs(29)).allowed);

        // Step 1: 6th failure at the exact refill boundary t = 30.0 s is
        // ALLOWED and reports suppressed_since_last = 2, resetting the count.
        let d = limiter.allow(&sb(ip, 50012), t0 + Duration::from_secs(30));
        assert!(d.allowed, "exact refill boundary t = 30 s must allow (elapsed >= 30 s)");
        assert_eq!(
            d.suppressed_since_last, 2,
            "the two suppressed events must be reported on the next allowed one"
        );

        // 7th failure at t = 30.1 s: the refilled token was consumed, and
        // 0.1 s accrues no new refill -> suppressed.
        let d = limiter.allow(&sb(ip, 50013), t0 + Duration::from_millis(30_100));
        assert!(!d.allowed, "event 7 at t = 30.1 s must be suppressed");

        // Step 2: after +120 s idle (t = 150.1 s), tokens cap at burst 3:
        // three rapid failures log, the fourth is suppressed — the bucket
        // never accumulates more than the burst across idle time.
        let t_idle = t0 + Duration::from_millis(150_100);
        // Derivation: idle 120 s / 30 s per token = 4 accrued, capped at 3.
        // The FIRST post-idle allow reports the event-7 suppression (1);
        // after that the counter is 0 for each subsequent allow.
        for (i, expected_suppressed) in [(1u16, 1u64), (2, 0), (3, 0)] {
            let d = limiter.allow(&sb(ip, 50020 + i), t_idle);
            assert!(d.allowed, "post-idle event {i} must be allowed (capped burst 3)");
            assert_eq!(
                d.suppressed_since_last, expected_suppressed,
                "post-idle event {i} suppression count"
            );
        }
        let d = limiter.allow(&sb(ip, 50024), t_idle);
        assert!(!d.allowed, "4th rapid post-idle failure must be suppressed (burst cap 3)");
    }

    // TC-110-006 [ADV]: 1500 distinct spoofed source IPs never grow the
    // table past 1024 entries (LRU eviction), with zero panic.
    #[test]
    fn tc_110_006_bounded_ip_table_lru_eviction() {
        let mut limiter = InboundErrorRateLimiter::new();
        let t0 = Instant::now();

        for i in 0..1500u32 {
            // 10.0.0.1 .. 10.0.5.220: 1500 distinct source IPs, one failure each.
            let ip = format!("10.0.{}.{}", i / 254, (i % 254) + 1);
            // Monotonic-ish timestamps keep LRU order deterministic: each
            // new IP is more recent than every earlier one.
            let now = t0 + Duration::from_millis(i as u64);
            let d = limiter.allow(&sb(&ip, 40000), now);
            assert!(d.allowed, "first failure from a fresh IP must log");
            assert!(limiter.len() <= MAX_TRACKED_IPS, "table must never exceed 1024");
        }

        assert_eq!(
            limiter.len(),
            MAX_TRACKED_IPS,
            "LRU eviction must cap the table at exactly 1024 entries"
        );

        // The oldest IPs (10.0.0.x) were evicted; the newest (10.0.5.x)
        // remain tracked.  A fresh event from an evicted IP logs immediately
        // (it gets a brand-new bucket).
        let d = limiter.allow(&sb("10.0.0.1", 40001), t0 + Duration::from_secs(10));
        assert!(d.allowed, "evicted LRU IP re-enters with a fresh full bucket");
    }

    // format_error_chain renders the full source chain on one line.
    #[test]
    fn tc_110_format_error_chain_full_chain() {
        use std::fmt;
        #[derive(Debug)]
        struct Root;
        impl fmt::Display for Root {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "unexpected end of file")
            }
        }
        impl std::error::Error for Root {}

        #[derive(Debug)]
        struct Middle;
        impl fmt::Display for Middle {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "multistream select failed")
            }
        }
        impl std::error::Error for Middle {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&Root)
            }
        }

        #[derive(Debug)]
        struct Top;
        impl fmt::Display for Top {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "connection upgrade failed")
            }
        }
        impl std::error::Error for Top {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&Middle)
            }
        }

        let chain = format_error_chain(&Top);
        assert_eq!(
            chain,
            "connection upgrade failed: multistream select failed: unexpected end of file",
            "the full chain (top: middle: root) must be rendered"
        );
    }

    // =====================================================================
    // #116 (SE run #1662, Chunk 4): multi-address & DNS relay slot matching
    // and malformed-circuit robustness — TC-116-001/002/006.
    // =====================================================================

    // TC-116-001 [ANTI-REGR]: a multi-IP relay's slot (dialed on one public
    // IP, listener issued) matches a circuit report carrying the relay's
    // OTHER public IP — by listener_id first, and by the embedded relay
    // PeerId before /p2p-circuit as the fallback.
    #[test]
    fn tc_116_001_multi_ip_relay_slot_matches_by_listener_and_peer_id() {
        let self_id = make_peer();
        let relay = make_peer();
        let mut mgr = ReservationManager::new(self_id, 2);

        // The relay was dialed on 54.237.189.218; the slot's circuit listen
        // addr is built from that base.
        let dialed_base = m("/ip4/54.237.189.218/tcp/4001");
        let circuit_listen = ReservationManager::build_circuit_listen_addr(&dialed_base, relay);
        let l1 = ListenerId::next();
        mgr.on_listen_issued(relay, l1, circuit_listen.clone());
        assert!(mgr.on_reservation_accepted(&relay, false));

        // The relay's OTHER public IP reports the confirmed circuit address
        // (multi-homed): the string prefix would NOT match the dialed base.
        let reported = m(&format!(
            "/ip4/54.237.189.219/tcp/4001/p2p/{relay}/p2p-circuit/p2p/{}",
            self_id
        ));
        // Leg 1: listener_id match.
        assert_eq!(
            mgr.on_circuit_listen_addr(Some(l1), &reported),
            Some(relay),
            "listener_id must match the slot even across relay IPs"
        );
        // Leg 2 (fallback): the relay PeerId embedded before /p2p-circuit.
        assert_eq!(
            mgr.on_circuit_listen_addr(None, &reported),
            Some(relay),
            "the embedded relay PeerId must match the slot"
        );
        // Recording the confirmation (production gate accepted) populates
        // the slot.
        mgr.on_external_addr_confirmed(&relay, reported.clone());
        assert_eq!(
            mgr.slots().next().unwrap().confirmed_external_addr,
            Some(reported),
            "the slot carries the multi-IP confirmed external address"
        );
    }

    // TC-116-002 [ANTI-REGR]: a bootstrap relay dialed via DNS matches an
    // IP-prefixed circuit report (DNS-vs-IP prefix difference).
    #[test]
    fn tc_116_002_dns_dialed_relay_matches_ip_report() {
        let self_id = make_peer();
        let gc = make_peer();
        let mut mgr = ReservationManager::new(self_id, 2);

        // Dialed via /dns4/... (the production Galactic Center shape;
        // #120 domain cutover: starbitrage.roguesignal.io).
        let dns_base = m(&format!(
            "/dns4/starbitrage.roguesignal.io/tcp/4001/p2p/{gc}"
        ));
        let circuit_listen = ReservationManager::build_circuit_listen_addr(&dns_base, gc);
        let l1 = ListenerId::next();
        mgr.on_listen_issued(gc, l1, circuit_listen.clone());
        assert!(mgr.on_reservation_accepted(&gc, false));

        // The report carries the resolved IP prefix — the legacy string
        // match could never fire (dns4 vs ip4 prefix).
        let ip_report = m(&format!(
            "/ip4/54.172.198.142/tcp/4001/p2p/{gc}/p2p-circuit/p2p/{}",
            self_id
        ));
        assert_eq!(
            mgr.on_circuit_listen_addr(Some(l1), &ip_report),
            Some(gc),
            "listener_id matches the DNS-dialed slot"
        );
        assert_eq!(
            mgr.on_circuit_listen_addr(None, &ip_report),
            Some(gc),
            "the embedded relay PeerId matches despite the DNS-vs-IP prefix"
        );
        mgr.on_external_addr_confirmed(&gc, ip_report.clone());
        assert_eq!(
            mgr.slots().next().unwrap().confirmed_external_addr,
            Some(ip_report),
            "the GC slot records the IP-prefixed confirmation"
        );
    }

    // TC-116-006 [ADV]: a malformed circuit address (no relay PeerId before
    // /p2p-circuit) with an unknown ListenerId is a no-op — no panic, and an
    // existing slot's confirmed_external_addr is untouched.
    #[test]
    fn tc_116_006_malformed_circuit_noop_preserves_slots() {
        let self_id = make_peer();
        let r1 = make_peer();
        let mut mgr = ReservationManager::new(self_id, 2);

        let base = m("/ip4/203.0.113.5/tcp/4001");
        let circuit_listen = ReservationManager::build_circuit_listen_addr(&base, r1);
        let l1 = ListenerId::next();
        mgr.on_listen_issued(r1, l1, circuit_listen.clone());
        assert!(mgr.on_reservation_accepted(&r1, false));
        let confirmed = m(&format!(
            "/ip4/203.0.113.5/tcp/4001/p2p/{r1}/p2p-circuit/p2p/{}",
            self_id
        ));
        mgr.on_external_addr_confirmed(&r1, confirmed.clone());

        // Malformed: /p2p-circuit with NO relay PeerId before it, under an
        // unknown listener id.
        let malformed = m(&format!(
            "/ip4/203.0.113.5/tcp/4001/p2p-circuit/p2p/{}",
            self_id
        ));
        let unknown_listener = ListenerId::next();
        assert_eq!(
            mgr.on_circuit_listen_addr(Some(unknown_listener), &malformed),
            None,
            "the malformed circuit address matches nothing"
        );
        assert_eq!(
            mgr.on_circuit_listen_addr(None, &malformed),
            None,
            "the PeerId fallback also finds nothing"
        );
        // No panic; R1's confirmation is untouched.
        assert_eq!(mgr.active_reservations(), 1);
        assert_eq!(
            mgr.slots().next().unwrap().confirmed_external_addr,
            Some(confirmed),
            "R1's confirmed address is preserved"
        );
    }
}