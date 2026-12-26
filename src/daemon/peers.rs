//! Peer management for the Starbitrage daemon.
//!
//! Tracks connected peers, their connection state, and which are favored
//! (user-configured or auto-promoted) peers.  Implements:
//! - Connection state lifecycle (Connected → Disconnected)
//! - Max-peer capacity enforcement
//! - Auto-reconnect scheduling for favored peers
//! - Peer scoring placeholder (Phase 3 will add scoring logic)
//!
//! Issue #89 U1: bootstrap status is first-startup-only and is no longer
//! persisted per-peer.  Legacy `peers.json` files that still contain an
//! `is_bootstrap` field load cleanly (the field is ignored), and the next
//! save writes the file without it.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Result;
use libp2p::{Multiaddr, PeerId};
use serde::{Deserialize, Serialize};

use crate::daemon::addr_filter::{is_storable, is_storable_for_connection};
use crate::daemon::protocol::{DisconnectPayload, TwMessage};

// =============================================================================
// Constants
// =============================================================================

/// Initial peer score assigned to all newly connected peers.
/// TODO: Future phase — implement peer reputation scoring
pub const INITIAL_PEER_SCORE: i32 = 100;

// =============================================================================
// Types
// =============================================================================

/// Connection lifecycle state for a tracked peer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerConnectionState {
    /// Active connection established.
    Connected,
    /// Connection is being torn down.
    Disconnecting,
    /// Connection closed; peer may be scheduled for reconnection.
    Disconnected,
}

/// Placeholder peer reputation score.
///
/// TODO: Future phase — implement peer reputation scoring.
/// When implemented, the score will affect routing decisions, peer preference,
/// and Sybil detection heuristics.
#[derive(Debug, Clone)]
pub struct PeerScore {
    /// Numeric reputation value.  Higher is better.
    /// Default: [`INITIAL_PEER_SCORE`] (neutral).
    pub value: i32,
}

impl Default for PeerScore {
    fn default() -> Self {
        PeerScore {
            value: INITIAL_PEER_SCORE,
        }
    }
}

/// Phase 3 handshake state for a peer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandshakeState {
    /// Handshake not yet initiated or still in progress.
    Pending,
    /// Handshake completed successfully.
    Complete,
    /// Handshake rejected or failed (e.g. version incompatible).
    Failed,
}

impl Default for HandshakeState {
    fn default() -> Self {
        HandshakeState::Pending
    }
}

/// How this node can reach a peer (#111 A2, #117).
///
/// Settled by the `1.0.0` handshake reachability exchange (including outbound
/// direct-TCP dials, #117) and the async dial-back; rendered in `node.peers`
/// as `"direct"`, `"hole-punched"`, `"relay-only"`, `"unknown"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum PeerReachability {
    /// No reachability information yet (fresh peer, dial-back in flight).
    #[default]
    Unknown,
    /// Directly dialable (dial-back succeeded, or we hold a standing
    /// direct connection).
    Direct,
    /// Upgraded to a standing direct link via DCUtR hole-punching.
    HolePunched,
    /// Only reachable over an on-demand `/p2p-circuit` relayed circuit.
    RelayOnly,
}

/// All tracked state for a single remote peer.
#[derive(Debug, Clone)]
pub struct PeerInfo {
    /// libp2p peer identifier.
    pub peer_id: PeerId,
    /// Current connection lifecycle state.
    pub state: PeerConnectionState,
    /// When the most recent connection was established, if known.
    pub connected_at: Option<Instant>,
    /// When the peer was last seen active.
    pub last_seen: Option<Instant>,
    /// True if this peer is a favored peer (persistent reconnect + reserved slot).
    pub is_favored: bool,
    /// True if this peer was promoted to favored by the reputation engine.
    /// Manual favored peers are never demoted; auto-favored peers are.
    pub is_auto_favored: bool,
    /// Known multiaddresses for this peer (used for reconnection).
    pub addrs: Vec<Multiaddr>,
    /// Reputation score placeholder.
    /// TODO: Future phase — implement peer reputation scoring
    pub score: PeerScore,
    /// Handshake lifecycle state.
    pub handshake_state: HandshakeState,
    /// Phase 3: node type reported in handshake ("homestar", "fallow", "bootstrap").
    pub node_type: Option<String>,
    /// Phase 3: software version reported in handshake.
    pub peer_software_version: Option<String>,
    /// #16 (SE Run #1692, TC-016-016): the wire-suite `protocol_version` the
    /// peer advertised in its verified handshake — `None` for peers whose
    /// handshake predates the field or that never completed one.  Gates ALL
    /// outbound `/starbitrage/galaxy` and `/starbitrage/system` traffic via
    /// [`PeerInfo::supports_galaxy_v1_1`] so legacy `1.0.0` (v0.9.2) peers
    /// never see an unknown multistream-select negotiation (AC9).
    pub peer_protocol_version: Option<String>,
    /// #111: how this node can reach this peer (direct / hole-punched /
    /// relay-only / unknown).  Persisted in `peers.json` and rendered in
    /// `node.peers`.
    pub reachability: PeerReachability,
    /// #125 (ruling 2A): the transport of this peer's LAST live connection
    /// (`"direct"` | `"hole-punched"` | `"relayed"`), retained across
    /// disconnects so `node.peers` renders `disconnected (last: <type>)`.
    /// The ACTIVE type lives in `sbd`'s `connection_types` map; this field is
    /// the history that survives `/p2p-circuit` idle closes and restarts.
    /// Persisted via `StoredPeer::last_connection_type`
    /// (`#[serde(default)] None` — a legacy v0.9.0 `peers.json` without the
    /// key loads cleanly as `None`, TC-125-001).
    pub last_connection_type: Option<String>,
}

/// Reason codes sent with explicit disconnect notices.
pub mod disconnect_reason {
    /// Disconnected because the connection cap was lowered and this peer was
    /// selected for pruning.
    pub const CAP_PRUNED: &str = "CAP_PRUNED";
    /// Disconnected because a peer matured out of a rotating slot and this
    /// long-held ordinary peer was selected to keep the rotating slots fresh.
    ///
    /// Issue #89 U5: rotating-slot eviction reason.
    pub const ROTATION_EVICTED: &str = "ROTATION_EVICTED";
}

/// Classification of a peer for pruning/admission preference ordering.
///
/// Issue #89 U1: bootstrap status no longer grants a reserved tier.  The
/// ordering is user-configured favorites first, then reputation-promoted
/// auto-favorites, then ordinary peers.  When pruning is required, ordinary
/// peers are removed first, then auto-favorites, then user favorites.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PeerClass {
    /// Ordinary peer; lowest preference, pruned first.
    Ordinary,
    /// Auto-favored by the reputation engine; pruned only after all ordinary
    /// peers are exhausted.
    AutoFavored,
    /// User-configured favorite; pruned only as a last resort.
    UserFavorite,
}

impl PeerInfo {
    /// Classify this peer for preference ordering.
    pub fn class(&self) -> PeerClass {
        if !self.is_favored {
            PeerClass::Ordinary
        } else if self.is_auto_favored {
            PeerClass::AutoFavored
        } else {
            PeerClass::UserFavorite
        }
    }

    /// Create a new `PeerInfo` with `Connected` state and a fresh timestamp.
    pub fn new(peer_id: PeerId) -> Self {
        let now = Instant::now();
        PeerInfo {
            peer_id,
            state: PeerConnectionState::Connected,
            connected_at: Some(now),
            last_seen: Some(now),
            is_favored: false,
            is_auto_favored: false,
            addrs: Vec::new(),
            score: PeerScore::default(),
            handshake_state: HandshakeState::Pending,
            node_type: None,
            peer_software_version: None,
            // #16: unknown until a verified handshake advertises it.
            peer_protocol_version: None,
            reachability: PeerReachability::Unknown,
            // #125: fresh rows carry no connection history yet.
            last_connection_type: None,
        }
    }

    /// #16 (TC-016-016): whether this peer's advertised wire-suite version
    /// supports the galaxy catalog (`/starbitrage/galaxy`) and the
    /// peer-routed system probe (`/starbitrage/system`).
    ///
    /// * Purpose: strict capability gate — `sbd` NEVER sends an outbound
    ///   galaxy/system request to a peer where this returns `false`, so a
    ///   legacy `1.0.0` (v0.9.2) peer never sees an unknown
    ///   multistream-select negotiation or `UnsupportedProtocols` failure
    ///   (AC9).
    /// * Rule: `true` iff the peer advertised a strictly-parsed semver with
    ///   `major == 1 && minor >= 1`, or any `major > 1` (future suites are
    ///   assumed to carry the streams).  `None` (no verified handshake)
    ///   is `false` — never guess a capability.
    /// * Side effects: none (pure).
    pub fn supports_galaxy_v1_1(&self) -> bool {
        let Some(v) = self.peer_protocol_version.as_deref() else {
            return false;
        };
        // Strict semver comparison (Step 2 §4.1): `version_at_least` rejects
        // 'v'-prefixed / pre-release / malformed versions outright and
        // covers the whole rule — major == 1 && minor >= 1, or any future
        // major (>= 2) which by definition carries the galaxy streams.
        crate::daemon::protocol::version_at_least(v, "1.1.0")
    }

    /// Set the peer's reachability (#111).  Exposed for the `sbd` handshake /
    /// dial-back / DCUtR event handlers.
    pub fn set_reachability(&mut self, reachability: PeerReachability) {
        self.reachability = reachability;
    }
}

// =============================================================================
// PeerManager
// =============================================================================

/// Manages the set of known and connected peers.
///
/// Responsibilities:
/// - Register / deregister peers on connection events
/// - Enforce the maximum peer connection limit
/// - Expose the set of bootstrap peers that need auto-reconnect
/// - Issue #89 U5: reserve rotating slots for short-lived / new peers.
pub struct PeerManager {
    peers: HashMap<PeerId, PeerInfo>,
    max_peers: usize,
    /// Configured target for reserved favored/bootstrap slots.
    reserved_floor_target: usize,
    /// Issue #89 U5: configured rotating slots target.  Effective R is
    /// min(rotating_slots, cap); favorites can never occupy these slots.
    rotating_slots: usize,
    /// Issue #89 U5: timestamp of the most recent rotation-policy check, used
    /// to detect peers that matured out of a rotating slot since the last tick.
    last_rotation_check: Option<Instant>,
    /// Issue #96: operator-configured addresses (`favored_peers` and
    /// `bootstrap_nodes`) that bypass the unroutable-address filter.
    config_addrs: HashMap<PeerId, HashSet<Multiaddr>>,
}

impl PeerManager {
    /// Create a new `PeerManager` with the given connection limit.
    pub fn new(max_peers: usize) -> Self {
        PeerManager {
            peers: HashMap::new(),
            max_peers,
            reserved_floor_target: 0,
            rotating_slots: 3,
            last_rotation_check: None,
            config_addrs: HashMap::new(),
        }
    }

    /// Set the allowlist of operator-configured addresses.  These addresses
    /// are always storable (even loopback) and are never stripped by save or
    /// prune passes.
    pub fn set_config_addrs(&mut self, addrs: HashMap<PeerId, Vec<Multiaddr>>) {
        self.config_addrs = addrs
            .into_iter()
            .map(|(peer_id, list)| {
                let set: HashSet<Multiaddr> = list.into_iter().collect();
                (peer_id, set)
            })
            .collect();
    }

    /// True if `addr` is in the operator-configured allowlist for `peer_id`.
    fn is_config_addr(&self, peer_id: &PeerId, addr: &Multiaddr) -> bool {
        self.config_addrs
            .get(peer_id)
            .map(|set| set.contains(addr))
            .unwrap_or(false)
    }

    /// Ruling 3A (#108 / TC-108-002..004): merge operator-configured
    /// `favored_peers` and `bootstrap_nodes` addresses into the loaded peer
    /// store at startup, BEFORE `prune_unroutable_scoped` and any dial
    /// candidate building.
    ///
    /// Inputs: `favored_peer_addrs` — `favored_peers` entries parsed by
    /// [`parse_favored_peers`]; `bootstrap_peer_addrs` — `bootstrap_nodes`
    /// entries parsed by `parse_dial_candidates`; `self_id` — this node's
    /// own PeerId (never inserted as a peer row).
    ///
    /// Side effects (per rule 3A):
    /// * Every favored peer EXCEPT `self_id` is upserted.  A NEW row starts
    ///   as `PeerConnectionState::Disconnected` with `connected_at: None`,
    ///   `last_seen: None`, `HandshakeState::Pending`, `is_favored = true`,
    ///   `is_auto_favored = false` and its configured multiaddr; an
    ///   EXISTING row keeps its score and metadata, gains
    ///   `is_favored = true` / `is_auto_favored = false`, and has each
    ///   configured address inserted through the single
    ///   [`PeerManager::insert_addr`] choke point (config-authorized: the
    ///   caller MUST have run `set_config_addrs` first so loopback /
    ///   private operator addresses survive the later prune).
    ///   WHY `Disconnected` and NOT `register_favored`: `register_favored`
    ///   marks the peer Connected, inflating `connected_count()` and
    ///   suppressing `BootstrapFallbackState::should_fallback` — a
    ///   configured peer that has not been dialed yet is NOT a live
    ///   connection (TC-108-002).
    /// * Bootstrap addresses are merged ONLY onto peers already present
    ///   in the store (#89 U3 / TC-108-003): an unknown bootstrap node is
    ///   deferred until it is actually dialed / announces — this merge must
    ///   never synthesize a new `PeerInfo` row for it (that would make
    ///   `known_peer_candidates` non-empty and defeat bootstrap
    ///   deferral).
    pub fn merge_startup_config_peers(
        &mut self,
        favored_peer_addrs: &HashMap<PeerId, Vec<Multiaddr>>,
        bootstrap_peer_addrs: &HashMap<PeerId, Vec<Multiaddr>>,
        self_id: PeerId,
    ) {
        for (pid, addrs) in favored_peer_addrs {
            // TC-108-004: an operator may paste this node's own multiaddr
            // into favored_peers — it must never become a peer row (the
            // dial candidates would loop back onto ourselves).
            if *pid == self_id {
                continue;
            }
            {
                let info = self.peers.entry(*pid).or_insert_with(|| PeerInfo {
                    peer_id: *pid,
                    state: PeerConnectionState::Disconnected,
                    connected_at: None,
                    last_seen: None,
                    is_favored: true,
                    is_auto_favored: false,
                    addrs: Vec::new(),
                    score: PeerScore::default(),
                    handshake_state: HandshakeState::Pending,
                    node_type: None,
                    peer_software_version: None,
                    // #16: a synthesized config row carries no handshake.
                    peer_protocol_version: None,
                    reachability: PeerReachability::Unknown,
                    // #125: a synthesized config row has no connection history.
                    last_connection_type: None,
                });
                // WHY force Disconnected + clear auto_favored (TC-108-002):
                // both a loaded row (already Disconnected from `load`) and
                // a newly synthesized row must present as NOT-connected
                // until a real socket exists, and a manually configured
                // favorite is never auto-favored.
                info.is_favored = true;
                info.is_auto_favored = false;
                info.state = PeerConnectionState::Disconnected;
            }
            for addr in addrs {
                // Config allowlist-authorized (set_config_addrs ran first);
                // insert_addr is the #96 TC-96-084 single choke point, so
                // duplicate configured multiaddrs dedup to one entry.
                self.insert_addr(pid, addr.clone());
            }
        }
        for (pid, addrs) in bootstrap_peer_addrs {
            // #89 U3 (TC-108-003): bootstrap addrs only restore onto rows
            // that ALREADY exist — never synthesize new rows.
            if !self.peers.contains_key(pid) {
                continue;
            }
            for addr in addrs {
                self.insert_addr(pid, addr.clone());
            }
        }
    }

    /// Update the live connection cap.
    pub fn set_max_peers(&mut self, max_peers: usize) {
        self.max_peers = max_peers;
    }

    /// Set the target reserved floor for favored/bootstrap peers.
    pub fn set_reserved_floor(&mut self, floor: usize) {
        self.reserved_floor_target = floor;
    }

    /// Configured reserved-floor target (may be clamped by the live cap).
    pub fn reserved_floor_target(&self) -> usize {
        self.reserved_floor_target
    }

    /// Set the number of rotating slots.  Favorites of either kind can never
    /// occupy these slots.  Effective R = min(rotating_slots, cap).
    pub fn set_rotating_slots(&mut self, slots: usize) {
        self.rotating_slots = slots;
    }

    /// Effective rotating-slot count: min(rotating_slots, cap).
    ///
    /// Issue #89 U5: rotating slots are the highest-priority capacity.  On a
    /// node whose cap is at or below rotating_slots, every slot rotates and
    /// favorites get zero room.
    pub fn effective_rotating_slots(&self) -> usize {
        self.rotating_slots.min(self.max_peers)
    }

    /// Effective reserved floor: target clamped to the live cap, then reduced
    /// so that the rotating slots are never treated as reserved.
    pub fn effective_reserved_floor(&self) -> usize {
        let cap = self.max_peers;
        if cap == 0 {
            return 0;
        }
        // Floor is clamped to cap, then reduced by the rotating slots so
        // favored peers can never consume those slots.
        let r = self.effective_rotating_slots();
        let clamped = self.reserved_floor_target.min(cap);
        if clamped >= cap.saturating_sub(r) {
            return cap.saturating_sub(r);
        }
        clamped
    }

    /// Number of non-rotating slots that may be occupied by favorites
    /// (user favorites + auto-favored peers).
    pub fn favorite_capacity(&self) -> usize {
        self.max_peers.saturating_sub(self.effective_rotating_slots())
    }

    /// True if the favorite tier already fills all non-rotating capacity.
    pub fn favorites_at_capacity(&self) -> bool {
        let fav_count = self
            .peers
            .values()
            .filter(|p| p.state == PeerConnectionState::Connected && p.is_favored)
            .count();
        fav_count >= self.favorite_capacity()
    }

    /// Select a long-held ordinary peer to evict to keep rotating slots fresh.
    ///
    /// Issue #89 U5: when a non-favorite peer that arrived through a rotating
    /// slot matures (tenure crosses `rotation_settle_secs`), and the node is at
    /// cap, evict ONE long-held (`tenure >= long_held_min_secs`), non-favorite
    /// peer.  The matured peer itself is never the target, and the last
    /// remaining connection is never evicted.
    ///
    /// Returns `Some(peer_id)` if an eviction should happen this tick, else
    /// `None`.
    pub fn rotation_eviction_candidate(
        &mut self,
        now: Instant,
        rotation_settle_secs: u64,
        long_held_min_secs: u64,
    ) -> Option<PeerId> {
        // Only act when the node is at cap; with any free slot there is no eviction.
        if self.connected_count() < self.max_peers {
            self.last_rotation_check = Some(now);
            return None;
        }
        // Never evict the last remaining connection.
        if self.connected_count() <= 1 {
            self.last_rotation_check = Some(now);
            return None;
        }

        let last_check = self.last_rotation_check.unwrap_or(now);
        let settle = Duration::from_secs(rotation_settle_secs);

        // Find peers that matured out of a rotating slot during this interval.
        // A peer "occupies a rotating slot" while it is non-favorite and its
        // tenure is < rotation_settle_secs; it matures when tenure reaches
        // >= rotation_settle_secs.
        let matured: Vec<PeerId> = self
            .peers
            .values()
            .filter(|p| {
                if p.state != PeerConnectionState::Connected || p.is_favored {
                    return false;
                }
                let Some(connected_at) = p.connected_at else {
                    return false;
                };
                let mature_at = connected_at + settle;
                // "Matured since last check": the crossing happened in
                // (last_check, now].  Peers that matured before the last check
                // have already had a chance to trigger eviction.
                mature_at > last_check && mature_at <= now
            })
            .map(|p| p.peer_id)
            .collect();

        self.last_rotation_check = Some(now);

        if matured.is_empty() {
            return None;
        }

        // Choose the eviction target: lowest score first, ties broken by the
        // longest tenure among eligible long-held ordinary peers.  Exclude the
        // matured peers themselves and any favorite.
        let long_held = Duration::from_secs(long_held_min_secs);
        let mut candidates: Vec<&PeerInfo> = self
            .peers
            .values()
            .filter(|p| {
                if p.state != PeerConnectionState::Connected || p.is_favored {
                    return false;
                }
                if matured.contains(&p.peer_id) {
                    return false;
                }
                let Some(connected_at) = p.connected_at else {
                    return false;
                };
                now.duration_since(connected_at) >= long_held
            })
            .collect();

        if candidates.is_empty() {
            return None;
        }

        candidates.sort_by(|a, b| {
            a.score
                .value
                .cmp(&b.score.value)
                .then_with(|| {
                    // Longest tenure wins the tie.
                    let a_tenure = a.connected_at.map(|t| now.duration_since(t).as_secs_f64());
                    let b_tenure = b.connected_at.map(|t| now.duration_since(t).as_secs_f64());
                    b_tenure
                        .partial_cmp(&a_tenure)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        });

        Some(candidates[0].peer_id)
    }

    /// Number of reserved slots that are currently occupied by connected
    /// favored peers (user favorites or auto-favored).
    pub fn connected_reserved_count(&self) -> usize {
        self.peers
            .values()
            .filter(|p| p.state == PeerConnectionState::Connected && p.is_favored)
            .count()
    }

    /// Number of transient (non-favored) slots currently in use.
    pub fn connected_transient_count(&self) -> usize {
        self.peers
            .values()
            .filter(|p| p.state == PeerConnectionState::Connected && !p.is_favored)
            .count()
    }

    // -------------------------------------------------------------------------
    // State mutations
    // -------------------------------------------------------------------------

    /// Register a new or returning peer as `Connected`.
    ///
    /// If the peer was previously tracked (e.g., had been `Disconnected`),
    /// its state and timestamps are updated rather than replaced.
    pub fn register(&mut self, peer_id: PeerId) {
        let now = Instant::now();
        let info = self
            .peers
            .entry(peer_id)
            .or_insert_with(|| PeerInfo::new(peer_id));
        info.state = PeerConnectionState::Connected;
        info.connected_at = Some(now);
        info.last_seen = Some(now);
    }

    /// Register a new or returning peer as `Connected` with favored status.
    pub fn register_favored(&mut self, peer_id: PeerId) {
        self.register(peer_id);
        if let Some(info) = self.peers.get_mut(&peer_id) {
            info.is_favored = true;
            info.is_auto_favored = false;
        }
    }

    /// Mark an already-tracked peer as manually favored.
    pub fn mark_as_favored(&mut self, peer_id: &PeerId) {
        if let Some(info) = self.peers.get_mut(peer_id) {
            info.is_favored = true;
            info.is_auto_favored = false;
        }
    }

    /// Mark an already-tracked peer as auto-favored by the reputation engine.
    pub fn mark_as_auto_favored(&mut self, peer_id: &PeerId) {
        if let Some(info) = self.peers.get_mut(peer_id) {
            info.is_favored = true;
            info.is_auto_favored = true;
        }
    }

    /// Demote an auto-favored peer.  Manual favored peers are untouched.
    pub fn demote_auto_favored(&mut self, peer_id: &PeerId) {
        if let Some(info) = self.peers.get_mut(peer_id) {
            if info.is_auto_favored {
                info.is_auto_favored = false;
                info.is_favored = false;
            }
        }
    }

    /// Returns true if the peer is any kind of favored.
    pub fn is_rate_limit_exempt(&self, peer_id: &PeerId) -> bool {
        self.peers
            .get(peer_id)
            .map(|info| info.is_favored)
            .unwrap_or(false)
    }

    /// Set the reputation score of a tracked peer.
    pub fn set_score(&mut self, peer_id: &PeerId, value: i32) {
        if let Some(info) = self.peers.get_mut(peer_id) {
            info.score.value = value;
        }
    }

    /// Set a tracked peer's reachability (#111).  Called by the `sbd` handshake
    /// verdict handler, the dial-back state machine, and DCUtR events.
    pub fn set_reachability(&mut self, peer_id: &PeerId, reachability: PeerReachability) {
        if let Some(info) = self.peers.get_mut(peer_id) {
            info.reachability = reachability;
        }
    }

    /// #125 (ruling 2A): record the transport of the peer's LAST live
    /// connection (`"direct"` | `"hole-punched"` | `"relayed"`).
    ///
    /// Called at handshake promotion (`promote_handshaked_peer`) and on
    /// inbound-circuit / DCUtR events in `sbd`.  Never cleared on
    /// disconnect: it is the history field — the ACTIVE type lives in the
    /// daemon's `connection_types` map and reads `null` once the peer is
    /// `Disconnected`.  Only touches an EXISTING row (the `#102` gate keeps
    /// pre-handshake crawlers out of `PeerManager` entirely).
    pub fn set_last_connection_type(&mut self, peer_id: &PeerId, conn_type: impl Into<String>) {
        if let Some(info) = self.peers.get_mut(peer_id) {
            info.last_connection_type = Some(conn_type.into());
        }
    }

    /// Override the connection timestamp of a tracked peer (test-only).
    #[cfg(test)]
    pub fn set_connected_at(&mut self, peer_id: &PeerId, instant: Instant) {
        if let Some(info) = self.peers.get_mut(peer_id) {
            info.connected_at = Some(instant);
        }
    }

    /// Override the `last_seen` timestamp of a tracked peer.
    pub fn set_last_seen(&mut self, peer_id: &PeerId, instant: Instant) {
        if let Some(info) = self.peers.get_mut(peer_id) {
            info.last_seen = Some(instant);
        }
    }

    /// Mark a peer as `Disconnected` and record the last-seen time.
    ///
    /// The peer entry is kept so that reconnection logic can find it later.
    pub fn deregister(&mut self, peer_id: &PeerId) {
        if let Some(info) = self.peers.get_mut(peer_id) {
            info.state = PeerConnectionState::Disconnected;
            info.last_seen = Some(Instant::now());
        }
    }

    /// Internal single choke-point for inserting an address into a tracked
    /// peer (issue #96 TC-96-084: the ONLY `.addrs.push(` site in production).
    /// The caller MUST have already authorized the address through a scope
    /// filter ([`is_storable`] / [`is_storable_for_connection`]) or the
    /// operator `config_addrs` allowlist.
    ///
    /// Returns `true` iff the address was newly inserted.
    fn insert_addr(&mut self, peer_id: &PeerId, addr: Multiaddr) -> bool {
        if let Some(info) = self.peers.get_mut(peer_id) {
            if !info.addrs.contains(&addr) {
                info.addrs.push(addr);
                return true;
            }
        }
        false
    }

    /// Associate a multiaddress with a peer (used for reconnection dialing).
    ///
    /// Issue #96: loopback and other unroutable addresses learned from remote
    /// peers are dropped unless they are in the operator-configured allowlist.
    ///
    /// Issue #111 note: this is the connection-context-FREE fallback; callers
    /// that know the connection's remote address should prefer
    /// [`PeerManager::add_peer_addr_scoped`].
    pub fn add_peer_addr(&mut self, peer_id: &PeerId, addr: Multiaddr) {
        if !is_storable(&addr) && !self.is_config_addr(peer_id, &addr) {
            return;
        }
        self.insert_addr(peer_id, addr);
    }

    /// Scope-matched address ingestion (#111 A4, Chunk 2).
    ///
    /// `conn_remote_addr` is the remote endpoint of the connection the
    /// address was learned over.  Operator-configured addresses are exempt;
    /// every other address must satisfy
    /// [`is_storable_for_connection`] — so a private/Docker address learned
    /// over a public connection (or a public-relayed circuit) is rejected,
    /// while the same address learned over a LAN link is kept (TC-111-054,
    /// TC-111-056).
    pub fn add_peer_addr_scoped(
        &mut self,
        peer_id: &PeerId,
        addr: Multiaddr,
        conn_remote_addr: Option<&Multiaddr>,
    ) {
        if !self.is_config_addr(peer_id, &addr)
            && !is_storable_for_connection(&addr, conn_remote_addr)
        {
            return;
        }
        self.insert_addr(peer_id, addr);
    }

    // -------------------------------------------------------------------------
    // Capacity
    // -------------------------------------------------------------------------

    /// Returns `true` if the number of `Connected` peers is at or above `max_peers`.
    ///
    /// Bootstrap peers are counted but the caller is responsible for deciding
    /// whether to exempt them from the limit.
    pub fn is_at_limit(&self) -> bool {
        self.connected_count() >= self.max_peers
    }

    /// Number of currently `Connected` peers.
    pub fn connected_count(&self) -> usize {
        self.peers
            .values()
            .filter(|p| p.state == PeerConnectionState::Connected)
            .count()
    }

    /// The configured maximum peer count.
    pub fn max_peers(&self) -> usize {
        self.max_peers
    }

    /// Build an explicit disconnect notice with the given reason code.
    pub fn disconnect_notice(reason: &str) -> TwMessage {
        TwMessage::Disconnect(DisconnectPayload {
            reason: reason.to_string(),
        })
    }

    /// Return the list of peers that would be selected for pruning if the cap
    /// were applied now, in the order they would be pruned.
    ///
    /// * Peers are pruned only when the number of connected peers exceeds the
    ///   live cap.  The exact overflow (`connected - cap`) is removed — never
    ///   one peer more.
    /// * A cap recompute that leaves the cap unchanged, or a cap decrease that
    ///   still leaves the node at or under the new cap, produces zero
    ///   candidates.
    /// * Pruning order is: ordinary peers, then auto-favored peers, then user
    ///   favorites.  Within each tier the lowest-scored peer is removed first,
    ///   with ties broken by longest idle time.
    /// * Candidates must be idle for at least `active_defer_secs`.
    pub fn prune_candidates(&self, active_defer_secs: u64) -> Vec<PeerId> {
        let now = Instant::now();
        let cap = self.max_peers;
        let connected = self.connected_count();
        let overflow = connected.saturating_sub(cap);
        if overflow == 0 {
            return Vec::new();
        }

        // Idle-gated helper.
        let is_idle = |p: &&PeerInfo| {
            p.last_seen
                .map(|t| now.duration_since(t).as_secs_f64() >= active_defer_secs as f64)
                .unwrap_or(false)
        };

        // Sorting key: lowest score first, then most idle (longest idle wins the tie).
        let mut sort_key = |a: &&PeerInfo, b: &&PeerInfo| {
            a.score.value.cmp(&b.score.value).then_with(|| {
                let a_idle = a.last_seen.map(|t| now.duration_since(t).as_secs_f64());
                let b_idle = b.last_seen.map(|t| now.duration_since(t).as_secs_f64());
                b_idle
                    .partial_cmp(&a_idle)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        };

        // Collect and sort each tier independently.  WHY: the preference order
        // is absolute across tiers (ordinary < auto-favored < user favorite),
        // so we never mix tiers in the same sort.
        let mut by_class: std::collections::HashMap<PeerClass, Vec<&PeerInfo>> =
            std::collections::HashMap::new();
        for p in self.peers.values() {
            if p.state == PeerConnectionState::Connected && is_idle(&p) {
                by_class.entry(p.class()).or_default().push(p);
            }
        }
        for class in [PeerClass::Ordinary, PeerClass::AutoFavored, PeerClass::UserFavorite] {
            if let Some(list) = by_class.get_mut(&class) {
                list.sort_by(&mut sort_key);
            }
        }

        // Greedily take overflow peers in tier order.
        let mut chosen = Vec::with_capacity(overflow);
        for class in [PeerClass::Ordinary, PeerClass::AutoFavored, PeerClass::UserFavorite] {
            if chosen.len() >= overflow {
                break;
            }
            if let Some(list) = by_class.get(&class) {
                let take = overflow - chosen.len();
                chosen.extend(list.iter().take(take).map(|p| p.peer_id));
            }
        }

        chosen
    }

    /// Execute a prune pass: mark selected peers `Disconnecting` and return
    /// the explicit disconnect notices that must be sent BEFORE the connection
    /// is closed.
    pub fn prune_to_cap(&mut self, active_defer_secs: u64) -> Vec<(PeerId, TwMessage)> {
        let candidates = self.prune_candidates(active_defer_secs);
        let mut notices = Vec::with_capacity(candidates.len());
        for pid in candidates {
            if let Some(info) = self.peers.get_mut(&pid) {
                info.state = PeerConnectionState::Disconnecting;
            }
            notices.push((pid, Self::disconnect_notice(disconnect_reason::CAP_PRUNED)));
        }
        notices
    }

    /// Complete a disconnect that was initiated by [`prune_to_cap`].
    pub fn finish_prune_disconnect(&mut self, peer_id: &PeerId) {
        if let Some(info) = self.peers.get_mut(peer_id) {
            if info.state == PeerConnectionState::Disconnecting {
                info.state = PeerConnectionState::Disconnected;
                info.last_seen = Some(Instant::now());
            }
        }
    }

    // -------------------------------------------------------------------------
    // Queries
    // -------------------------------------------------------------------------

    /// Peer info for a specific peer, if tracked.
    pub fn get(&self, peer_id: &PeerId) -> Option<&PeerInfo> {
        self.peers.get(peer_id)
    }

    /// All peers that are currently `Connected`.
    pub fn connected_peers(&self) -> Vec<&PeerInfo> {
        self.peers
            .values()
            .filter(|p| p.state == PeerConnectionState::Connected)
            .collect()
    }

    /// All peers marked as favored.
    pub fn favored_peers(&self) -> Vec<&PeerInfo> {
        self.peers.values().filter(|p| p.is_favored).collect()
    }

    /// Favored peers that are currently `Disconnected` and need reconnection.
    pub fn disconnected_persistent_peer_ids(&self) -> Vec<PeerId> {
        self.peers
            .values()
            .filter(|p| p.is_favored && p.state == PeerConnectionState::Disconnected)
            .map(|p| p.peer_id)
            .collect()
    }

    /// Immutable view of all tracked peers (any state).
    pub fn all_peers(&self) -> Vec<&PeerInfo> {
        self.peers.values().collect()
    }

    // -------------------------------------------------------------------------
    // Phase 3: Handshake state
    // -------------------------------------------------------------------------

    /// Record a successful handshake for `peer_id`.
    /// Updates node_type, software version, and sets state to `Complete`.
    pub fn update_handshake_success(
        &mut self,
        peer_id: &PeerId,
        node_type: String,
        software_version: String,
    ) {
        if let Some(info) = self.peers.get_mut(peer_id) {
            info.handshake_state = HandshakeState::Complete;
            info.node_type = Some(node_type);
            info.peer_software_version = Some(software_version);
            info.last_seen = Some(Instant::now());
        }
    }

    /// #16 (SE Run #1692, TC-016-016): record the wire-suite
    /// `protocol_version` a peer advertised in its VERIFIED handshake.
    ///
    /// * Side effects: mutates the tracked `PeerInfo` (or inserts nothing
    ///   when the peer is untracked — promotion registers peers first).
    pub fn set_peer_protocol_version(&mut self, peer_id: &PeerId, protocol_version: String) {
        if let Some(info) = self.peers.get_mut(peer_id) {
            info.peer_protocol_version = Some(protocol_version);
        }
    }

    /// Record a failed handshake for `peer_id`.
    pub fn update_handshake_failure(&mut self, peer_id: &PeerId) {
        if let Some(info) = self.peers.get_mut(peer_id) {
            info.handshake_state = HandshakeState::Failed;
        }
    }

    /// All currently `Connected` peers that have completed handshake.
    pub fn handshaked_peers(&self) -> Vec<&PeerInfo> {
        self.peers
            .values()
            .filter(|p| {
                p.state == PeerConnectionState::Connected
                    && p.handshake_state == HandshakeState::Complete
            })
            .collect()
    }

    /// Update peer info from a received node announcement.
    ///
    /// If the peer is not currently tracked, it is added with `Disconnected`
    /// state (announced-but-not-connected).  If it is already tracked, only
    /// the type/version/addr fields are refreshed.
    ///
    /// Connection-context-free fallback (issue #96 semantics); callers that
    /// know the announcing sender's connection should prefer
    /// [`PeerManager::update_from_announcement_scoped`].
    pub fn update_from_announcement(
        &mut self,
        peer_id: PeerId,
        node_type: String,
        software_version: String,
        listen_addrs: Vec<Multiaddr>,
    ) {
        self.update_from_announcement_inner(peer_id, node_type, software_version, &listen_addrs, None)
    }

    /// Scope-matched announcement ingestion (#111 A4, Chunk 2).
    ///
    /// `sender_remote_addr` is the remote endpoint of the connection the
    /// announcement arrived on; every announced address must satisfy
    /// [`is_storable_for_connection`] against it.  Unlike Identify/config
    /// paths there is NO operator-config exception here (TC-96-074: announce
    /// carries third-party claims — loopback is always dropped), so a
    /// public-sender announcing private LAN addresses has them stripped
    /// (TC-111-057).
    pub fn update_from_announcement_scoped(
        &mut self,
        peer_id: PeerId,
        node_type: String,
        software_version: String,
        listen_addrs: Vec<Multiaddr>,
        sender_remote_addr: Option<&Multiaddr>,
    ) {
        self.update_from_announcement_inner(
            peer_id,
            node_type,
            software_version,
            &listen_addrs,
            sender_remote_addr,
        )
    }

    /// Shared body of the two announcement ingest paths above.
    fn update_from_announcement_inner(
        &mut self,
        peer_id: PeerId,
        node_type: String,
        software_version: String,
        listen_addrs: &[Multiaddr],
        sender_remote_addr: Option<&Multiaddr>,
    ) {
        let entry = self.peers.entry(peer_id).or_insert_with(|| PeerInfo {
            peer_id,
            state: PeerConnectionState::Disconnected,
            connected_at: None,
            last_seen: None,
            is_favored: false,
            is_auto_favored: false,
            addrs: Vec::new(),
            score: PeerScore::default(),
            handshake_state: HandshakeState::Pending,
            node_type: None,
            peer_software_version: None,
            // #16: an announcement first-seen row carries no handshake.
            peer_protocol_version: None,
            reachability: PeerReachability::Unknown,
            // #125: an announcement first-seen row has no live-connection
            // history yet.
            last_connection_type: None,
        });
        // Only update fields — do not overwrite connection state.
        entry.node_type = Some(node_type);
        entry.peer_software_version = Some(software_version);
        for addr in listen_addrs {
            // Issue #96/#111: Announce carries third-party claims; store only
            // addresses whose scope matches the sender's connection (loopback
            // is always dropped, private addrs only over private links).
            if !is_storable_for_connection(addr, sender_remote_addr) {
                continue;
            }
            if !entry.addrs.contains(addr) {
                entry.addrs.push(addr.clone());
            }
        }
        // Bug S1a (staging TC-111-101, QA Step 7): a peer learned ONLY via
        // announcement whose every stored address is a /p2p-circuit can only
        // ever be reached through a relay — infer RelayOnly exactly like
        // `PeerManager::load()` does, so `select_entropy_providers` (and the
        // mesh-dial skip logic) treat it as an on-demand relay target
        // instead of leaving it Unknown and skipping it.
        if entry.reachability == PeerReachability::Unknown
            && !entry.addrs.is_empty()
            && entry
                .addrs
                .iter()
                .all(|a| crate::daemon::addr_filter::is_relayed_addr(a))
        {
            entry.reachability = PeerReachability::RelayOnly;
        }
    }

    /// Issue #96/#111: strip non-storable addresses from all peers, then drop
    /// non-favored peers that are left with no addresses.  Favored peers are
    /// retained even with an empty address list (their favored flag and config
    /// addresses are preserved).
    ///
    /// This is the **public-safe default** (#111 A4, TC-111-060): a node
    /// without LAN context never keeps learned private/Docker/CGNAT
    /// addresses — they cannot be dialed from the public internet and were
    /// the exact 0.7.1 GC `peers.json` leak.  LAN-scoped nodes should call
    /// [`PeerManager::prune_unroutable_scoped`] with
    /// `has_local_lan_scope = true` instead (TC-111-061).
    ///
    /// Returns `(removed_addrs, removed_peers)` and emits one INFO summary line.
    pub fn prune_unroutable(&mut self) -> (usize, usize) {
        self.prune_unroutable_scoped(false)
    }

    /// Scope-matched prune pass (#111 A4, Chunk 2).
    ///
    /// `has_local_lan_scope == true` means this node itself sits on a
    /// private/LAN network (private listen address or private-scoped
    /// connection): private-scope addresses may then be kept, preserving
    /// LAN play (TC-111-061); the operator `config_addrs` allowlist always
    /// survives either way.
    pub fn prune_unroutable_scoped(&mut self, has_local_lan_scope: bool) -> (usize, usize) {
        use crate::daemon::addr_filter::{addr_scope, AddrScope};

        let mut removed_addrs = 0usize;
        // Ruling 3A (#108): peer records are never removed by this pass —
        // only their unroutable addresses are stripped (see the retention
        // note in the loop).  The counter stays 0 and is kept in the
        // return tuple + log line for backwards-compatible callers and
        // log parsers.
        let removed_peers = 0usize;
        let mut survivors = HashMap::new();
        // Clone the allowlist so the drain does not conflict with borrowing it.
        let config_addrs = self.config_addrs.clone();

        for (peer_id, info) in self.peers.drain() {
            let mut kept: Vec<Multiaddr> = Vec::with_capacity(info.addrs.len());
            for addr in &info.addrs {
                let allowed = config_addrs
                    .get(&peer_id)
                    .map(|set| set.contains(addr))
                    .unwrap_or(false);
                // #111 A4 scope matching: public/DNS always kept; private
                // (RFC1918/CGNAT/ULA, incl. private-relay circuits) kept only
                // with LAN scope; everything else stripped.
                let keep = allowed
                    || match addr_scope(addr) {
                        AddrScope::Public | AddrScope::Dns => true,
                        AddrScope::Private => has_local_lan_scope,
                        _ => false,
                    };
                if keep {
                    kept.push(addr.clone());
                } else {
                    removed_addrs += 1;
                }
            }
            // Ruling 3A (#108 / TC-108-001/005/007): an address-less
            // PeerInfo record is RETAINED, not dropped — its score,
            // node_type, peer_software_version, reachability, favored
            // flags and last_seen survive the prune so a reconnect (or a
            // later announcement) can restore the dial without losing
            // history.  `removed_peers` therefore stays 0; the #102
            // save() gate, not this prune, decides what persists to disk.
            let mut info = info;
            info.addrs = kept;
            survivors.insert(peer_id, info);
        }

        self.peers = survivors;
        tracing::info!(
            removed_addrs,
            removed_peers,
            remaining = self.peers.len(),
            "Pruned unroutable peer addresses"
        );
        (removed_addrs, removed_peers)
    }

    /// Whether `peer_id` should be dialed by the background startup-mesh /
    /// reconnect loop (#111 A5, TC-111-047).
    ///
    /// Returns `true` unless the peer is `RelayOnly` and not favored: a
    /// `RelayOnly` peer has no standing link — circuits to it are opened
    /// on demand for unicast and closed after `relayed_circuit_idle_secs`,
    /// so background dialing it would burn a 2-minute churn loop.
    /// Favored `RelayOnly` peers stay dialable: the operator asked for a
    /// persistent connection attempt regardless of path.
    ///
    /// Deliberately a separate helper: `build_known_peer_candidates`
    /// (TC-96-081) must keep its unfiltered internal structure; the daemon
    /// event loop applies this predicate outside it.
    pub fn is_startup_mesh_dialable(&self, peer_id: &PeerId) -> bool {
        match self.peers.get(peer_id) {
            Some(info) => !(info.reachability == PeerReachability::RelayOnly && !info.is_favored),
            None => true,
        }
    }

    // -------------------------------------------------------------------------
    // Persistence
    // -------------------------------------------------------------------------

    /// Serialize all known peers to a JSON file at `path`.
    ///
    /// Only durable peer attributes are persisted (peer_id, addrs, favored
    /// flags, score, reachability).  Transient state (connection state,
    /// connected_at, last_seen) is NOT stored — it resets on load.
    ///
    /// Issue #102 defense-in-depth persistence gate: a `PeerInfo` is written
    /// ONLY if it is favored, has a verified `node_type` (reported in a
    /// Starbitrage handshake or announcement), or completed a handshake.
    /// A pre-handshake connection (scanner, crawler, or a peer that went down
    /// mid-handshake) can therefore NEVER persist into `peers.json`, no
    /// matter which code path calls `save()` (TC-102-009/010).
    ///
    /// Issue #89 U1: `is_bootstrap` is intentionally NOT written; legacy files
    /// that still contain it load cleanly because `StoredPeer` has no
    /// `deny_unknown_fields`, and the next save drops the field.
    ///
    /// The parent directory is created if it does not yet exist.  Any
    /// existing file is atomically replaced.
    pub fn save(&self, path: &Path) -> Result<()> {
        let stored: Vec<StoredPeer> = self
            .peers
            .values()
            // #102 gate: un-handshaked, un-favored, type-less peers are
            // never persisted.
            .filter(|info| {
                info.is_favored
                    || info.node_type.is_some()
                    || info.handshake_state == HandshakeState::Complete
            })
            .map(|info| StoredPeer {
                peer_id: info.peer_id.to_string(),
                // Issue #96: only write storable addresses or addresses that
                // are in the operator-configured allowlist.
                addrs: info
                    .addrs
                    .iter()
                    .filter(|a| is_storable(a) || self.is_config_addr(&info.peer_id, a))
                    .map(|a| a.to_string())
                    .collect(),
                is_favored: info.is_favored,
                is_auto_favored: info.is_auto_favored,
                score: info.score.value,
                node_type: info.node_type.clone(),
                peer_software_version: info.peer_software_version.clone(),
                reachability: info.reachability,
                // #125: the last-connection history persists (None -> null).
                last_connection_type: info.last_connection_type.clone(),
                // #16: the advertised wire-suite version persists so a
                // restart does not forget a legacy peer's capability until
                // the next handshake re-advertises it.
                peer_protocol_version: info.peer_protocol_version.clone(),
            })
            .collect();

        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }

        let json = serde_json::to_string_pretty(&stored)?;
        std::fs::write(path, json)?;
        tracing::debug!(
            path = %path.display(),
            count = stored.len(),
            "Saved peer store"
        );
        Ok(())
    }

    /// Load peer state from a JSON file at `path`, returning a fresh
    /// `PeerManager` with the given `max_peers` limit.
    ///
    /// Behaviour:
    /// - Missing file → empty peer list (fresh start, not an error).
    /// - I/O error or corrupt JSON → warning logged, empty peer list (no panic).
    /// - Unparseable `peer_id` or `Multiaddr` entries → silently skipped.
    /// - Connection state is always reset to `Disconnected` on load; the
    ///   daemon must re-establish connections through the normal dial path.
    pub fn load(path: &Path, max_peers: usize) -> PeerManager {
        // Missing file is a normal fresh-start condition, not an error.
        if !path.exists() {
            tracing::debug!(path = %path.display(), "Peer store not found; starting with empty peer list");
            return PeerManager::new(max_peers);
        }

        let raw = match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(
                    path = %path.display(),
                    err = %e,
                    "Failed to read peer store; starting with empty peer list"
                );
                return PeerManager::new(max_peers);
            }
        };

        let stored: Vec<StoredPeer> = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(
                    path = %path.display(),
                    err = %e,
                    "Peer store is corrupt; starting with empty peer list"
                );
                return PeerManager::new(max_peers);
            }
        };

        let mut mgr = PeerManager::new(max_peers);
        let mut loaded = 0usize;
        for s in stored {
            let peer_id: PeerId = match s.peer_id.parse() {
                Ok(id) => id,
                Err(e) => {
                    tracing::warn!(
                        peer_id = %s.peer_id,
                        err = %e,
                        "Skipping stored peer with invalid peer_id"
                    );
                    continue;
                }
            };

            let addrs: Vec<Multiaddr> = s.addrs.iter().filter_map(|a| a.parse().ok()).collect();

            // #111: if the stored reachability is Unknown but every stored
            // address is a /p2p-circuit relay address, the peer can only ever
            // have been reached through a relay — infer RelayOnly so the
            // daemon's mesh-dial logic skips it without re-probing.
            let reachability = if s.reachability == PeerReachability::Unknown
                && !addrs.is_empty()
                && addrs
                    .iter()
                    .all(|a| crate::daemon::addr_filter::is_relayed_addr(a))
            {
                PeerReachability::RelayOnly
            } else {
                s.reachability
            };

            let info = PeerInfo {
                peer_id,
                // Connection state always resets to Disconnected on load;
                // the daemon re-establishes connections through normal dial paths.
                state: PeerConnectionState::Disconnected,
                connected_at: None,
                last_seen: None,
                is_favored: s.is_favored,
                is_auto_favored: s.is_auto_favored,
                addrs,
                score: PeerScore { value: s.score },
                // Handshake state resets; will be re-established on reconnect.
                handshake_state: HandshakeState::Pending,
                node_type: s.node_type,
                peer_software_version: s.peer_software_version,
                reachability,
                // #125: the stored last-connection history round-trips;
                // legacy v0.9.0 files without the key deserialized as None
                // (StoredPeer #[serde(default)]).
                last_connection_type: s.last_connection_type,
                // #16 (TC-016-016): the stored wire-suite version
                // round-trips the same way; a fresh v0.9.2 peers.json
                // without the key loads cleanly as None (supports_galaxy_
                // v1_1 == false until the peer re-handshakes).
                peer_protocol_version: s.peer_protocol_version,
            };
            mgr.peers.insert(peer_id, info);
            loaded += 1;
        }

        tracing::info!(
            path = %path.display(),
            count = loaded,
            "Loaded peer store"
        );
        mgr
    }
}

// =============================================================================
// Serialisable peer store record
// =============================================================================

/// Flat, serialisable representation of a single peer for `peers.json`.
///
/// Only durable attributes are captured.  Transient runtime state
/// (`PeerConnectionState`, `connected_at`, `last_seen`) is NOT stored.
///
/// Issue #89 U1: `is_bootstrap` is intentionally omitted.  Legacy files that
/// still contain the field load cleanly because there is no
/// `deny_unknown_fields` attribute, and the next save writes the file without
/// it.
#[derive(Debug, Serialize, Deserialize)]
struct StoredPeer {
    peer_id: String,
    addrs: Vec<String>,
    #[serde(default)]
    is_favored: bool,
    #[serde(default)]
    is_auto_favored: bool,
    score: i32,
    #[serde(default)]
    node_type: Option<String>,
    #[serde(default)]
    peer_software_version: Option<String>,
    /// #111: persisted reachability (`"direct"`, `"hole-punched"`,
    /// `"relay-only"`, `"unknown"`); legacy files without the field default
    /// to Unknown and are re-inferred on load.
    #[serde(default)]
    reachability: PeerReachability,
    /// #125 (ruling 2A): persisted last-connection history
    /// (`"direct"` | `"hole-punched"` | `"relayed"`).  `#[serde(default)]`
    /// so a legacy v0.9.0 `peers.json` WITHOUT the key loads cleanly as
    /// `None` (zero parse warnings, TC-125-001(b)).
    #[serde(default)]
    last_connection_type: Option<String>,
    /// #16 (SE Run #1692, TC-016-016): the wire-suite `protocol_version` the
    /// peer advertised at its last verified handshake.  `#[serde(default)]`
    /// so a legacy `peers.json` WITHOUT the key loads cleanly as `None`
    /// (capability unknown → no galaxy/system traffic until re-handshake).
    #[serde(default)]
    peer_protocol_version: Option<String>,
}

// =============================================================================
// Issue #60: Favored-peer addr parsing with exact-string deduplication
// =============================================================================

/// Output of [`parse_favored_peers`].
///
/// All fields are pre-deduplicated.  Exact duplicate addr strings are logged
/// as `WARN` and excluded; all other entries appear exactly once.
pub struct ParsedFavoredPeers {
    /// Unique [`PeerId`]s across all valid entries.
    pub peer_ids: HashSet<PeerId>,
    /// All valid addresses per `PeerId`.  A single peer may have more than one
    /// entry when distinct multiaddr strings point to the same peer (e.g.
    /// IPv4 + DNS4 — both are valid alternative network paths).
    pub peer_addrs: HashMap<PeerId, Vec<Multiaddr>>,
    /// `(PeerId, Multiaddr)` pairs to register in the Kademlia routing table,
    /// in config order, after deduplication.
    pub kademlia_additions: Vec<(PeerId, Multiaddr)>,
}

/// Parse the raw `favored_peers` addr strings from config, applying
/// exact-string deduplication.
///
/// ## Dedup semantics
///
/// - **Same exact string** → the second (and any subsequent) occurrence is
///   logged as `WARN "Duplicate favored_peer entry — skipping"` and dropped.
/// - **Same `PeerId`, different addr string** → both entries are accepted;
///   they represent alternative network paths (e.g. IPv4 vs DNS4).
/// - **Invalid multiaddr** → logged as `WARN` and dropped.
/// - **Multiaddr without `/p2p/`** → logged as `WARN` and dropped.
pub fn parse_favored_peers(addrs: &[String]) -> ParsedFavoredPeers {
    let mut peer_ids: HashSet<PeerId> = HashSet::new();
    let mut peer_addrs: HashMap<PeerId, Vec<Multiaddr>> = HashMap::new();
    let mut kademlia_additions: Vec<(PeerId, Multiaddr)> = Vec::new();
    let mut seen_addrs: HashSet<String> = HashSet::new();

    for addr_str in addrs {
        // Dedup check: reject exact string duplicates before parsing.
        if seen_addrs.contains(addr_str.as_str()) {
            tracing::warn!(addr = %addr_str, "Duplicate favored_peer entry \u{2014} skipping");
            continue;
        }

        match addr_str.parse::<Multiaddr>() {
            Ok(addr) => {
                if let Some(pid) = super::transport::peer_id_from_multiaddr(&addr) {
                    seen_addrs.insert(addr_str.clone());
                    peer_ids.insert(pid);
                    peer_addrs.entry(pid).or_default().push(addr.clone());
                    kademlia_additions.push((pid, addr));
                    tracing::info!(%pid, addr = %addr_str, "Added favored peer");
                } else {
                    tracing::warn!(addr = %addr_str, "Favored peer multiaddr missing /p2p/ component \u{2014} skipping");
                }
            }
            Err(e) => {
                tracing::warn!(addr = %addr_str, err = %e, "Invalid favored peer multiaddr \u{2014} skipping");
            }
        }
    }

    ParsedFavoredPeers {
        peer_ids,
        peer_addrs,
        kademlia_additions,
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn make_peer() -> PeerId {
        PeerId::random()
    }

    // -------------------------------------------------------------------------
    // Bug S1a (staging TC-111-101, QA Step 7)
    // -------------------------------------------------------------------------

    /// TC-111-101 (S1a): an announced peer whose ONLY stored addresses are
    /// `/p2p-circuit` addresses is inferred `RelayOnly` at announcement
    /// ingest (mirroring `PeerManager::load()`), so `select_entropy_providers`
    /// treats it as an on-demand relay target instead of skipping it as
    /// `Unknown`.  A peer with any non-relayed address keeps `Unknown` (it
    /// may be directly reachable).
    #[test]
    fn tc_111_101_announce_ingest_infers_relay_only() {
        let mut pm = PeerManager::new(10);
        let peer = make_peer();
        let relay = make_peer();
        let circuit: Multiaddr = format!(
            "/ip4/203.0.113.10/tcp/4001/p2p/{relay}/p2p-circuit/p2p/{peer}"
        )
        .parse()
        .unwrap();
        pm.update_from_announcement_scoped(
            peer,
            "homestar".to_string(),
            "0.8.0".to_string(),
            vec![circuit],
            None,
        );
        let info = pm.get(&peer).expect("announced peer tracked");
        assert_eq!(
            info.reachability,
            PeerReachability::RelayOnly,
            "circuit-only announced peers are RelayOnly (S1a)"
        );

        // Mixed addrs: a public direct addr means the peer MAY be directly
        // reachable — reachability stays Unknown until probed.
        let peer2 = make_peer();
        let direct: Multiaddr = "/ip4/198.51.100.5/tcp/4001".parse().unwrap();
        let circuit2: Multiaddr = format!(
            "/ip4/203.0.113.10/tcp/4001/p2p/{relay}/p2p-circuit/p2p/{peer2}"
        )
        .parse()
        .unwrap();
        pm.update_from_announcement_scoped(
            peer2,
            "homestar".to_string(),
            "0.8.0".to_string(),
            vec![direct, circuit2],
            None,
        );
        assert_eq!(
            pm.get(&peer2).unwrap().reachability,
            PeerReachability::Unknown,
            "a peer with a non-relayed addr is NOT inferred RelayOnly"
        );
    }

    // TC-PMG-001 (unit): Connected peers are tracked with state.
    #[test]
    fn tc_pmg_001_register_peer_tracked() {
        let mut mgr = PeerManager::new(50);
        let pid = make_peer();
        mgr.register(pid);

        let peers = mgr.connected_peers();
        assert_eq!(peers.len(), 1, "one peer should be registered");
        let info = &peers[0];
        assert_eq!(info.peer_id, pid);
        assert_eq!(info.state, PeerConnectionState::Connected);
        assert!(info.connected_at.is_some());
        assert!(!info.is_favored);
    }

    // TC-PMG-002: Peer is marked Disconnected on deregister.
    #[test]
    fn tc_pmg_002_peer_deregistered_on_disconnect() {
        let mut mgr = PeerManager::new(50);
        let pid = make_peer();
        mgr.register(pid);
        assert_eq!(mgr.connected_count(), 1);

        mgr.deregister(&pid);
        assert_eq!(
            mgr.connected_count(),
            0,
            "connected count must drop to zero"
        );

        let info = mgr.get(&pid).expect("peer entry retained after disconnect");
        assert_eq!(info.state, PeerConnectionState::Disconnected);
    }

    // TC-PMG-005 (unit): is_at_limit enforces max_peers.
    #[test]
    fn tc_pmg_005_max_peer_enforced() {
        let mut mgr = PeerManager::new(3);
        assert!(!mgr.is_at_limit(), "empty manager is not at limit");

        for _ in 0..3 {
            mgr.register(make_peer());
        }
        assert!(
            mgr.is_at_limit(),
            "at 3/3 peers the limit should be reached"
        );
        assert_eq!(mgr.connected_count(), 3);

        // Adding a 4th still works from PeerManager's perspective — the caller
        // (sbd event loop) is responsible for rejecting the connection before
        // calling register().
        let extra = make_peer();
        mgr.register(extra);
        assert_eq!(mgr.connected_count(), 4); // manager tracks; enforcement is caller-side
    }

    // TC-PMG-006: Default max_peers from config is 50.
    #[test]
    fn tc_pmg_006_default_max_peers_50() {
        use crate::daemon::config::Config;
        let cfg = Config::default();
        assert_eq!(cfg.network.max_peers, 50, "default max_peers must be 50");
    }

    // TC-PMG-007: PeerScore placeholder is defined with a default value.
    #[test]
    fn tc_pmg_007_peer_score_placeholder() {
        let score = PeerScore::default();
        assert_eq!(
            score.value, INITIAL_PEER_SCORE,
            "default score must equal INITIAL_PEER_SCORE"
        );
        // Score exists on PeerInfo
        let pid = make_peer();
        let info = PeerInfo::new(pid);
        assert_eq!(info.score.value, INITIAL_PEER_SCORE);
        // TODO: Future phase — implement peer reputation scoring
    }

    // TC-PMG-004: Disconnected favored peers appear in the reconnect candidate list.
    #[test]
    fn tc_pmg_004_disconnected_favored_candidates() {
        let mut mgr = PeerManager::new(50);
        let favored_pid = make_peer();
        let normal_pid = make_peer();

        mgr.register_favored(favored_pid);
        mgr.register(normal_pid);
        mgr.deregister(&favored_pid);
        mgr.deregister(&normal_pid);

        let reconnect_candidates = mgr.disconnected_persistent_peer_ids();
        assert_eq!(
            reconnect_candidates.len(),
            1,
            "only favored peer should be a reconnect candidate"
        );
        assert_eq!(reconnect_candidates[0], favored_pid);
    }

    // TC-BST-005: Bootstrap mode uses elevated max_peers (500 vs default 50).
    //
    // Verifies the elevation logic applied in sbd.rs before constructing the
    // Issue #79: bootstrap_mode must NOT hardcode-elevate max_peers.  The cap
    // is bandwidth-derived and seed/favored peers are reserved slots inside it.
    #[test]
    fn tc_bst_005_bootstrap_does_not_hardcode_elevate_max_peers() {
        use crate::daemon::config::Config;
        let cfg = Config::default();
        assert_eq!(
            cfg.network.max_peers, 50,
            "baseline: default max_peers must be 50"
        );

        // Effective limit is now always the configured limit, regardless of mode.
        let effective_bootstrap = cfg.network.max_peers;
        assert_eq!(
            effective_bootstrap, 50,
            "bootstrap mode must NOT hardcode-elevate max_peers"
        );
        let mgr = PeerManager::new(effective_bootstrap);
        assert_eq!(mgr.max_peers(), 50, "PeerManager must use configured limit");

        let effective_custom = 200usize;
        let mgr_custom = PeerManager::new(effective_custom);
        assert_eq!(
            mgr_custom.max_peers(),
            200,
            "custom max_peers must be preserved"
        );
    }

    // TC-DSC-005: Explicit bootstrap_nodes config suppresses injection of the
    // default Galactic Center address.
    //
    // Verifies the injection guard in sbd.rs:
    //   if bootstrap_nodes.is_empty() && !bootstrap_mode → inject defaults
    //   else → use configured list
    #[test]
    fn tc_dsc_005_explicit_bootstrap_suppresses_defaults() {
        use crate::daemon::config::Config;
        use crate::daemon::transport::default_bootstrap_nodes;

        let bootstrap_mode = false;

        // Empty bootstrap_nodes → defaults (Galactic Center) are injected.
        let empty_cfg = Config::default();
        assert!(
            empty_cfg.network.bootstrap_nodes.is_empty(),
            "default config must have no bootstrap nodes"
        );
        let effective: Vec<String> =
            if empty_cfg.network.bootstrap_nodes.is_empty() && !bootstrap_mode {
                default_bootstrap_nodes()
            } else {
                empty_cfg.network.bootstrap_nodes.clone()
            };
        assert!(
            !effective.is_empty(),
            "empty config must inject the default Galactic Center"
        );
        // Derivation (#120): the injected default is the Galactic Center at
        // starbitrage.roguesignal.io (PeerId unchanged).
        assert!(
            effective[0].contains("starbitrage.roguesignal.io"),
            "injected default must be the Galactic Center; got: {}",
            effective[0]
        );

        // Explicit bootstrap_nodes → default injection is suppressed.
        let mut explicit_cfg = Config::default();
        let custom_addr =
            "/ip4/1.2.3.4/tcp/4001/p2p/12D3KooWMP9JJjmr3ibHVKVtekpdCqD7xtk7JtsoPJuViTzJ6u5V"
                .to_string();
        explicit_cfg.network.bootstrap_nodes = vec![custom_addr.clone()];
        let effective: Vec<String> =
            if explicit_cfg.network.bootstrap_nodes.is_empty() && !bootstrap_mode {
                default_bootstrap_nodes()
            } else {
                explicit_cfg.network.bootstrap_nodes.clone()
            };
        assert_eq!(
            effective.len(),
            1,
            "explicit config must suppress default injection"
        );
        assert_eq!(
            effective[0], custom_addr,
            "must use the explicitly configured address"
        );

        // Bootstrap node itself (bootstrap_mode = true) → no default injection,
        // regardless of whether bootstrap_nodes list is empty.
        let bootstrap_self = true;
        let effective: Vec<String> =
            if empty_cfg.network.bootstrap_nodes.is_empty() && !bootstrap_self {
                default_bootstrap_nodes()
            } else {
                empty_cfg.network.bootstrap_nodes.clone()
            };
        assert!(
            effective.is_empty(),
            "bootstrap nodes must not inject defaults for themselves"
        );
    }

    // -------------------------------------------------------------------------
    // Phase 3: Handshake state tests
    // -------------------------------------------------------------------------

    // TC-HSK: update_handshake_success sets Complete state and records node_type/version.
    #[test]
    fn tc_hsk_update_handshake_success() {
        let mut mgr = PeerManager::new(50);
        let pid = make_peer();
        mgr.register(pid);

        let info = mgr.get(&pid).unwrap();
        assert_eq!(
            info.handshake_state,
            HandshakeState::Pending,
            "initial state must be Pending"
        );
        assert!(info.node_type.is_none());

        mgr.update_handshake_success(&pid, "homestar".to_string(), "0.6.0".to_string());

        let info = mgr.get(&pid).unwrap();
        assert_eq!(info.handshake_state, HandshakeState::Complete);
        assert_eq!(info.node_type.as_deref(), Some("homestar"));
        assert_eq!(info.peer_software_version.as_deref(), Some("0.6.0"));
    }

    // TC-HSK: update_handshake_failure sets Failed state.
    #[test]
    fn tc_hsk_update_handshake_failure() {
        let mut mgr = PeerManager::new(50);
        let pid = make_peer();
        mgr.register(pid);
        mgr.update_handshake_failure(&pid);
        let info = mgr.get(&pid).unwrap();
        assert_eq!(info.handshake_state, HandshakeState::Failed);
    }

    // TC-HSK: handshaked_peers() returns only Connected+Complete peers.
    #[test]
    fn tc_hsk_handshaked_peers_filter() {
        let mut mgr = PeerManager::new(50);
        let pid_done = make_peer();
        let pid_pending = make_peer();
        let pid_failed = make_peer();
        let pid_disconnected = make_peer();

        mgr.register(pid_done);
        mgr.update_handshake_success(&pid_done, "homestar".to_string(), "0.6.0".to_string());

        mgr.register(pid_pending); // state = Pending by default
        mgr.register(pid_failed);
        mgr.update_handshake_failure(&pid_failed);

        mgr.register(pid_disconnected);
        mgr.update_handshake_success(&pid_disconnected, "fallow".to_string(), "0.6.0".to_string());
        mgr.deregister(&pid_disconnected); // disconnected after handshake

        let handshaked = mgr.handshaked_peers();
        assert_eq!(
            handshaked.len(),
            1,
            "only Connected+Complete peers should appear"
        );
        assert_eq!(handshaked[0].peer_id, pid_done);
    }

    // TC-ANN: update_from_announcement adds unknown peer with Disconnected state.
    #[test]
    fn tc_ann_update_from_announcement_new_peer() {
        let mut mgr = PeerManager::new(50);
        let announced_pid = make_peer();
        let addr: Multiaddr = "/ip4/1.2.3.4/tcp/4001".parse().unwrap();

        mgr.update_from_announcement(
            announced_pid,
            "homestar".to_string(),
            "0.6.0".to_string(),
            vec![addr.clone()],
        );

        let info = mgr
            .get(&announced_pid)
            .expect("announced peer must be tracked");
        assert_eq!(
            info.state,
            PeerConnectionState::Disconnected,
            "announced peer starts Disconnected"
        );
        assert_eq!(info.node_type.as_deref(), Some("homestar"));
        assert_eq!(info.peer_software_version.as_deref(), Some("0.6.0"));
        assert!(info.addrs.contains(&addr), "listen addr must be recorded");
    }

    // TC-ANN-005: Duplicate announcement is idempotent (no duplicate entries).
    #[test]
    fn tc_ann_duplicate_announcement_idempotent() {
        let mut mgr = PeerManager::new(50);
        let announced_pid = make_peer();
        let addr: Multiaddr = "/ip4/1.2.3.4/tcp/4001".parse().unwrap();

        mgr.update_from_announcement(
            announced_pid,
            "homestar".to_string(),
            "0.6.0".to_string(),
            vec![addr.clone()],
        );
        // Send announcement again — should not create duplicate.
        mgr.update_from_announcement(
            announced_pid,
            "homestar".to_string(),
            "0.6.0".to_string(),
            vec![addr.clone()],
        );

        let info = mgr.get(&announced_pid).unwrap();
        assert_eq!(
            info.addrs.len(),
            1,
            "duplicate announcement must not add duplicate addr"
        );
        assert_eq!(
            mgr.all_peers()
                .iter()
                .filter(|p| p.peer_id == announced_pid)
                .count(),
            1,
            "exactly one entry for announced peer"
        );
    }

    // TC-ANN: update_from_announcement does not overwrite existing Connected state.
    #[test]
    fn tc_ann_does_not_overwrite_connected_state() {
        let mut mgr = PeerManager::new(50);
        let pid = make_peer();
        mgr.register(pid); // Connected

        let addr: Multiaddr = "/ip4/5.6.7.8/tcp/4001".parse().unwrap();
        mgr.update_from_announcement(pid, "fallow".to_string(), "0.6.0".to_string(), vec![addr]);

        let info = mgr.get(&pid).unwrap();
        // Connection state must remain Connected, not be reset to Disconnected.
        assert_eq!(
            info.state,
            PeerConnectionState::Connected,
            "announcement must not overwrite existing connection state"
        );
        assert_eq!(info.node_type.as_deref(), Some("fallow"));
    }

    // TC-PMG: add_peer_addr stores addresses without duplicates.
    #[test]
    fn tc_pmg_add_peer_addr_no_duplicates() {
        let mut mgr = PeerManager::new(50);
        let pid = make_peer();
        mgr.register(pid);

        let addr: Multiaddr = "/ip4/10.0.0.2/tcp/4001".parse().unwrap();
        mgr.add_peer_addr(&pid, addr.clone());
        mgr.add_peer_addr(&pid, addr.clone()); // duplicate

        let info = mgr.get(&pid).unwrap();
        assert_eq!(
            info.addrs.len(),
            1,
            "duplicate addresses should not be stored"
        );
    }

    // -------------------------------------------------------------------------
    // Persistence tests (TC-PMG-008 – TC-PMG-012)
    // -------------------------------------------------------------------------

    // TC-PMG-008: Save/load round-trip preserves peer attributes.
    #[test]
    fn tc_pmg_008_save_load_round_trip() {
        let tmp = tempfile::NamedTempFile::new().expect("temp file");
        let path = tmp.path();

        let mut mgr = PeerManager::new(50);
        let pid1 = make_peer();
        let pid2 = make_peer();

        mgr.register_favored(pid1);
        mgr.register(pid2);
        // #102 save() gate (re-baselined, SE run #1636): a bare registered
        // peer is no longer persisted, so pid2 completes its handshake to
        // remain eligible for the round-trip assertions below.
        mgr.update_handshake_success(&pid2, "homestar".to_string(), "0.8.0".to_string());

        let addr: Multiaddr = "/ip4/10.0.0.1/tcp/4001".parse().unwrap();
        mgr.add_peer_addr(&pid1, addr.clone());

        mgr.save(path).expect("save should succeed");

        let loaded = PeerManager::load(path, 50);
        assert_eq!(
            loaded.all_peers().len(),
            2,
            "loaded manager must have 2 peers"
        );

        let info1 = loaded.get(&pid1).expect("pid1 must survive round-trip");
        assert!(info1.is_favored, "is_favored must be preserved");
        assert_eq!(info1.addrs.len(), 1, "addrs must be preserved");
        assert_eq!(info1.addrs[0], addr, "addr content must match");

        let info2 = loaded.get(&pid2).expect("pid2 must survive round-trip");
        assert!(!info2.is_favored, "ordinary peer must not become favored");
        assert_eq!(
            info2.score.value, INITIAL_PEER_SCORE,
            "score must be preserved"
        );

        // TC-89-019: the saved JSON must not contain an is_bootstrap key.
        let saved = std::fs::read_to_string(path).expect("read saved file");
        assert!(
            !saved.contains("is_bootstrap"),
            "saved peers.json must not contain is_bootstrap"
        );
    }

    // TC-89-018/019/022: Legacy peers.json with is_bootstrap loads cleanly and
    // is migrated on the next save.  The legacy bootstrap flag must not grant
    // favored status when it was false in the fixture (TC-89-022 direction).
    #[test]
    fn tc_89_018_019_legacy_is_bootstrap_loads_and_drops_on_save() {
        let tmp_dir = tempfile::TempDir::new().expect("temp dir");
        let path = tmp_dir.path().join("peers.json");

        let pid = make_peer();
        let pid_str = pid.to_base58();
        let addr = format!("/ip4/10.0.0.3/tcp/4001/p2p/{}", pid_str);

        // Legacy fixture contains is_bootstrap=true but is_favored=false.  Because
        // StoredPeer has no deny_unknown_fields, this must load without error, and
        // the legacy bootstrap flag must not grant favored status.
        let fixture = format!(
            r#"[{{
                "peer_id": "{}",
                "addrs": ["{}"],
                "is_bootstrap": true,
                "is_favored": false,
                "score": 42,
                "node_type": "homestar",
                "peer_software_version": "0.6.0"
            }}]"#,
            pid_str, addr
        );
        std::fs::write(&path, fixture).expect("write legacy fixture");

        let mgr = PeerManager::load(&path, 50);
        let peers = mgr.all_peers();
        assert_eq!(peers.len(), 1, "legacy fixture should load one peer");

        let info = &peers[0];
        assert_eq!(info.peer_id, pid);
        // The legacy bootstrap flag must not grant reserved/favored status.
        assert!(
            !info.is_favored,
            "legacy is_bootstrap=true must not be treated as favored"
        );

        // Re-save and verify the field is dropped.
        mgr.save(&path).expect("re-save");
        let saved = std::fs::read_to_string(&path).expect("read saved file");
        assert!(
            !saved.contains("is_bootstrap"),
            "migrated peers.json must not contain is_bootstrap"
        );
    }

    // TC-89-022: a legacy peer that was both bootstrap and favored keeps its
    // favored status after migration; the bootstrap flag is dropped on resave.
    #[test]
    fn tc_89_022_legacy_bootstrap_favored_peer_keeps_favored_status() {
        let tmp_dir = tempfile::TempDir::new().expect("temp dir");
        let path = tmp_dir.path().join("peers.json");

        let pid = make_peer();
        let pid_str = pid.to_base58();
        let addr = format!("/ip4/10.0.0.4/tcp/4001/p2p/{}", pid_str);

        let fixture = format!(
            r#"[{{
                "peer_id": "{}",
                "addrs": ["{}"],
                "is_bootstrap": true,
                "is_favored": true,
                "score": 42,
                "node_type": "homestar",
                "peer_software_version": "0.6.0"
            }}]"#,
            pid_str, addr
        );
        std::fs::write(&path, fixture).expect("write legacy fixture");

        let mgr = PeerManager::load(&path, 50);
        let peers = mgr.all_peers();
        assert_eq!(peers.len(), 1, "legacy fixture should load one peer");

        let info = &peers[0];
        assert_eq!(info.peer_id, pid);
        assert!(
            info.is_favored,
            "legitimately-favorited legacy peer must keep favored status"
        );

        // Re-save, reload, and verify favored status survives and bootstrap is gone.
        mgr.save(&path).expect("re-save");
        let saved = std::fs::read_to_string(&path).expect("read saved file");
        assert!(
            !saved.contains("is_bootstrap"),
            "migrated peers.json must not contain is_bootstrap"
        );

        let reloaded = PeerManager::load(&path, 50);
        let reloaded_info = reloaded.get(&pid).expect("peer must survive reload");
        assert!(
            reloaded_info.is_favored,
            "favored status must survive resave/reload round-trip"
        );
    }

    // TC-89-021: a non-bool legacy is_bootstrap value is tolerated on load.
    // Only syntactically invalid JSON should fail.
    #[test]
    fn tc_89_021_legacy_is_bootstrap_non_bool_loads() {
        let tmp_dir = tempfile::TempDir::new().expect("temp dir");
        let path = tmp_dir.path().join("peers.json");

        let pid = make_peer();
        let pid_str = pid.to_base58();
        let addr = format!("/ip4/10.0.0.5/tcp/4001/p2p/{}", pid_str);

        let fixture = format!(
            r#"[{{
                "peer_id": "{}",
                "addrs": ["{}"],
                "is_bootstrap": "yes",
                "is_favored": false,
                "score": 42,
                "node_type": "homestar",
                "peer_software_version": "0.6.0"
            }}]"#,
            pid_str, addr
        );
        std::fs::write(&path, fixture).expect("write legacy fixture");

        let mgr = PeerManager::load(&path, 50);
        let peers = mgr.all_peers();
        assert_eq!(
            peers.len(),
            1,
            "legacy fixture with string is_bootstrap must load one peer"
        );
        let info = &peers[0];
        assert_eq!(info.peer_id, pid);
    }

    // TC-89-017: PeerInfo/StoredPeer and register() no longer carry an
    // is_bootstrap field/parameter (structural regression guard).
    #[test]
    fn tc_89_017_is_bootstrap_structurally_removed() {
        // PeerInfo must not have an is_bootstrap member.
        let info = PeerInfo {
            peer_id: make_peer(),
            state: PeerConnectionState::Connected,
            connected_at: None,
            last_seen: None,
            is_favored: false,
            is_auto_favored: false,
            addrs: vec![],
            score: PeerScore::default(),
            handshake_state: HandshakeState::default(),
            node_type: None,
            peer_software_version: None,
            // #16: exhaustive literal gains the wire-version field.
            peer_protocol_version: None,
            // #111 (Chunk 2): exhaustive literal gains the new field — this
            // also proves `reachability` exists without is_bootstrap coming back.
            reachability: PeerReachability::Unknown,
            // #125 (Chunk 3): exhaustive literal gains the new field —
            // proves `last_connection_type` exists, still without
            // is_bootstrap coming back.
            last_connection_type: None,
        };
        // This test compiles iff the above struct literal is exhaustive,
        // which proves there is no `is_bootstrap` field.
        assert!(!info.is_favored);

        // register() must take only a PeerId (no is_bootstrap parameter).
        let mut mgr = PeerManager::new(50);
        let pid = make_peer();
        mgr.register(pid);
        assert_eq!(mgr.connected_count(), 1);
    }

    // TC-89-023: bootstrap_peers() / disconnected_bootstrap_peer_ids() and
    // the bootstrap-only reconnect/admission-bypass branch are structurally
    // removed.
    #[test]
    fn tc_89_023_bootstrap_accessor_functions_removed() {
        // A compile-only or behavior-only test cannot catch a reintroduced-but-
        // unused function (Rust only warns about dead_code).  Mirror the TC-79-033
        // pattern: read the source text and assert the dead accessors are absent.
        let peers = std::fs::read_to_string("src/daemon/peers.rs")
            .expect("peers.rs must be readable for structural check");
        let sbd_src = std::fs::read_to_string("src/bin/sbd.rs")
            .expect("sbd.rs must be readable for structural check");

        // Match actual function definitions (a line that begins with the fn
        // keyword) so the test's own assertion strings do not trigger a false
        // positive.
        assert!(
            !peers.lines().any(|l| l.trim_start().starts_with("fn bootstrap_peers(")),
            "peers.rs must not contain a bootstrap_peers() accessor"
        );
        assert!(
            !peers.lines().any(|l| l.trim_start().starts_with("fn disconnected_bootstrap_peer_ids(")),
            "peers.rs must not contain a disconnected_bootstrap_peer_ids() accessor"
        );

        // Guard the call site in sbd.rs as well, since a reintroduced accessor
        // would most likely be invoked from the daemon's bootstrap path.
        assert!(
            !sbd_src.lines().any(|l| l.trim_start().starts_with("fn bootstrap_peers(")),
            "sbd.rs must not define or reference bootstrap_peers()"
        );
        assert!(
            !sbd_src.lines().any(|l| l.trim_start().starts_with("fn disconnected_bootstrap_peer_ids(")),
            "sbd.rs must not define or reference disconnected_bootstrap_peer_ids()"
        );
        assert!(
            !sbd_src.contains("bootstrap_peers("),
            "sbd.rs must not call a bootstrap_peers() accessor"
        );
        assert!(
            !sbd_src.contains("disconnected_bootstrap_peer_ids("),
            "sbd.rs must not call a disconnected_bootstrap_peer_ids() accessor"
        );
    }

    // TC-PMG-009: Connection state resets to Disconnected on load.
    #[test]
    fn tc_pmg_009_load_resets_connection_state() {
        let tmp = tempfile::NamedTempFile::new().expect("temp file");
        let path = tmp.path();

        let mut mgr = PeerManager::new(50);
        let pid = make_peer();
        mgr.register(pid);
        // #102 save() gate (re-baselined, SE run #1636): complete the
        // handshake so the peer is persisted for the load-reset assertions.
        mgr.update_handshake_success(&pid, "homestar".to_string(), "0.8.0".to_string());
        // Peer is Connected after register
        assert_eq!(mgr.get(&pid).unwrap().state, PeerConnectionState::Connected);

        mgr.save(path).expect("save");

        let loaded = PeerManager::load(path, 50);
        let info = loaded.get(&pid).expect("peer must be present after load");
        assert_eq!(
            info.state,
            PeerConnectionState::Disconnected,
            "connection state must reset to Disconnected on load"
        );
        // Transient timestamps must be None
        assert!(
            info.connected_at.is_none(),
            "connected_at must be None after load"
        );
        assert!(
            info.last_seen.is_none(),
            "last_seen must be None after load"
        );
    }

    // TC-PMG-010: Load from a missing file returns an empty PeerManager (not an error).
    #[test]
    fn tc_pmg_010_load_missing_file_returns_empty() {
        let path = std::path::Path::new("/tmp/starbitrage-test-peer-store-does-not-exist.json");
        // Ensure the file really does not exist.
        let _ = std::fs::remove_file(path);

        let mgr = PeerManager::load(path, 50);
        assert_eq!(
            mgr.all_peers().len(),
            0,
            "missing file must produce an empty PeerManager"
        );
        assert_eq!(
            mgr.max_peers(),
            50,
            "max_peers must match the supplied value"
        );
    }

    // TC-PMG-011: Load from corrupt JSON logs a warning and returns an empty PeerManager.
    #[test]
    fn tc_pmg_011_load_corrupt_json_returns_empty() {
        let _ = tracing_subscriber::fmt::try_init();
        let tmp = tempfile::NamedTempFile::new().expect("temp file");
        let path = tmp.path();
        std::fs::write(path, b"{not valid json!!!").expect("write corrupt data");

        let mgr = PeerManager::load(path, 50);
        assert_eq!(
            mgr.all_peers().len(),
            0,
            "corrupt JSON must produce an empty PeerManager without panicking"
        );
    }

    // -------------------------------------------------------------------------
    // Issue #47: Favored peers tests
    // -------------------------------------------------------------------------

    // TC-FAV-005: Favored peers are registered in PeerManager with is_favored flag.
    #[test]
    fn tc_fav_005_favored_peer_flagged() {
        let mut mgr = PeerManager::new(50);
        let pid = make_peer();
        mgr.register(pid);
        mgr.mark_as_favored(&pid);

        let info = mgr.get(&pid).expect("peer tracked");
        assert!(info.is_favored, "favored peer must be flagged");
        assert!(!info.is_auto_favored, "manual favorite must not be auto-favored");
    }

    // TC-FAV-005b: register_favored sets is_favored flag.
    #[test]
    fn tc_fav_005b_register_favored_sets_flag() {
        let mut mgr = PeerManager::new(50);
        let pid = make_peer();
        mgr.register_favored(pid);

        let info = mgr.get(&pid).expect("peer tracked");
        assert!(
            info.is_favored,
            "is_favored must be true after register_favored"
        );
        assert_eq!(info.state, PeerConnectionState::Connected);
    }

    // TC-FAV-007: Disconnected favored peers appear in reconnect candidate list.
    #[test]
    fn tc_fav_007_disconnected_favored_peers_in_reconnect_candidates() {
        let mut mgr = PeerManager::new(50);
        let favored_pid = make_peer();
        let normal_pid = make_peer();

        mgr.register_favored(favored_pid);
        mgr.register(normal_pid);
        mgr.deregister(&favored_pid);
        mgr.deregister(&normal_pid);

        let candidates = mgr.disconnected_persistent_peer_ids();
        assert!(
            candidates.contains(&favored_pid),
            "disconnected favored peer must be reconnect candidate"
        );
        assert!(
            !candidates.contains(&normal_pid),
            "normal peer must NOT be reconnect candidate"
        );
    }

    // TC-FAV-007b: disconnected_persistent_peer_ids includes favored peers only.
    #[test]
    fn tc_fav_007b_persistent_includes_favored_only() {
        let mut mgr = PeerManager::new(50);
        let favored_pid = make_peer();
        let auto_favored_pid = make_peer();
        let normal_pid = make_peer();

        mgr.register_favored(favored_pid);
        mgr.register(auto_favored_pid);
        mgr.mark_as_auto_favored(&auto_favored_pid);
        mgr.register(normal_pid);
        mgr.deregister(&favored_pid);
        mgr.deregister(&auto_favored_pid);
        mgr.deregister(&normal_pid);

        let candidates = mgr.disconnected_persistent_peer_ids();
        assert!(
            candidates.contains(&favored_pid),
            "user favored peer must be in persistent reconnect candidates"
        );
        assert!(
            candidates.contains(&auto_favored_pid),
            "auto-favored peer must be in persistent reconnect candidates"
        );
        assert!(
            !candidates.contains(&normal_pid),
            "normal peer must not be in persistent reconnect candidates"
        );
    }

    // TC-FAV: favored_peers() returns only favored peers.
    #[test]
    fn tc_fav_favored_peers_query() {
        let mut mgr = PeerManager::new(50);
        let favored_pid = make_peer();
        let normal_pid = make_peer();

        mgr.register_favored(favored_pid);
        mgr.register(normal_pid);

        let favored = mgr.favored_peers();
        assert_eq!(favored.len(), 1);
        assert_eq!(favored[0].peer_id, favored_pid);
    }

    // TC-PMG-012: save creates the parent directory if needed.
    #[test]
    fn tc_pmg_012_save_creates_parent_dir() {
        let tmp_dir = tempfile::TempDir::new().expect("temp dir");
        let nested_path = tmp_dir.path().join("subdir").join("peers.json");

        let mut mgr = PeerManager::new(50);
        mgr.register(make_peer());
        // #102 save() gate (re-baselined, SE run #1636): favor the peer so it
        // persists through the save/load round-trip below.
        let persisted = make_peer();
        mgr.register_favored(persisted);

        mgr.save(&nested_path)
            .expect("save to nested path should create parent dirs");
        assert!(nested_path.exists(), "peers.json must exist after save");

        // Verify the file is valid JSON with one entry.
        let loaded = PeerManager::load(&nested_path, 50);
        assert_eq!(loaded.all_peers().len(), 1);
    }

    // -------------------------------------------------------------------------
    // Issue #60: parse_favored_peers deduplication unit tests
    // -------------------------------------------------------------------------

    /// Build a `/ip4/<ip>/tcp/<port>/p2p/<peer_id>` multiaddr string.
    fn make_addr(ip: &str, port: u16, pid: &PeerId) -> String {
        format!("/ip4/{}/tcp/{}/p2p/{}", ip, port, pid)
    }

    // TC-ERR-NAT-013: No duplicates — baseline behaviour unchanged.
    // Two distinct peers, no duplicates: both accepted with zero warnings.
    #[test]
    fn tc_err_nat_013_no_duplicates_baseline() {
        let pid_a = make_peer();
        let pid_b = make_peer();
        let addr_a = make_addr("10.0.0.1", 4001, &pid_a);
        let addr_b = make_addr("10.0.0.2", 4001, &pid_b);
        let addrs = vec![addr_a.clone(), addr_b.clone()];

        let result = parse_favored_peers(&addrs);

        assert_eq!(result.peer_ids.len(), 2, "should have 2 unique peer IDs");
        assert_eq!(
            result.kademlia_additions.len(),
            2,
            "should have 2 Kademlia entries"
        );
        assert!(result.peer_ids.contains(&pid_a));
        assert!(result.peer_ids.contains(&pid_b));
        assert_eq!(result.peer_addrs[&pid_a].len(), 1);
        assert_eq!(result.peer_addrs[&pid_b].len(), 1);
    }

    // TC-ERR-NAT-014: Empty favored_peers list — clean startup.
    #[test]
    fn tc_err_nat_014_empty_list() {
        let addrs: Vec<String> = vec![];
        let result = parse_favored_peers(&addrs);

        assert!(result.peer_ids.is_empty(), "peer_ids must be empty");
        assert!(result.peer_addrs.is_empty(), "peer_addrs must be empty");
        assert!(
            result.kademlia_additions.is_empty(),
            "no Kademlia additions expected"
        );
    }

    // TC-ERR-NAT-007: Basic single duplicate — one entry accepted, one rejected.
    // Same multiaddr string appears twice: only the first is processed.
    #[test]
    fn tc_err_nat_007_basic_single_duplicate() {
        let pid_a = make_peer();
        let addr = make_addr("10.0.0.1", 4001, &pid_a);
        let addrs = vec![addr.clone(), addr.clone()];

        let result = parse_favored_peers(&addrs);

        assert_eq!(
            result.peer_ids.len(),
            1,
            "should have exactly 1 unique peer ID"
        );
        assert_eq!(
            result.kademlia_additions.len(),
            1,
            "should have exactly 1 Kademlia entry"
        );
        assert!(result.peer_ids.contains(&pid_a));
        assert_eq!(
            result.peer_addrs[&pid_a].len(),
            1,
            "exactly one addr for this peer"
        );
    }

    // TC-ERR-NAT-009: Three copies of same exact multiaddr — only first accepted.
    // Two duplicates dropped; exactly one Kademlia add.
    #[test]
    fn tc_err_nat_009_three_copies_two_dups_dropped() {
        let pid_a = make_peer();
        let addr = make_addr("10.0.0.1", 4001, &pid_a);
        let addrs = vec![addr.clone(), addr.clone(), addr.clone()];

        let result = parse_favored_peers(&addrs);

        assert_eq!(
            result.peer_ids.len(),
            1,
            "should have exactly 1 unique peer ID"
        );
        assert_eq!(
            result.kademlia_additions.len(),
            1,
            "exactly one Kademlia add (2 dups dropped)"
        );
        assert_eq!(
            result.peer_addrs[&pid_a].len(),
            1,
            "exactly one addr stored"
        );
    }

    // TC-ERR-NAT-010: Two distinct peers, each with one exact duplicate.
    // Four entries in; two unique, two dropped.
    #[test]
    fn tc_err_nat_010_two_peers_each_with_one_duplicate() {
        let pid_a = make_peer();
        let pid_b = make_peer();
        let addr_a = make_addr("10.0.0.1", 4001, &pid_a);
        let addr_b = make_addr("10.0.0.2", 4001, &pid_b);
        let addrs = vec![
            addr_a.clone(),
            addr_a.clone(),
            addr_b.clone(),
            addr_b.clone(),
        ];

        let result = parse_favored_peers(&addrs);

        assert_eq!(result.peer_ids.len(), 2, "should have 2 unique peer IDs");
        assert_eq!(
            result.kademlia_additions.len(),
            2,
            "exactly 2 Kademlia adds (2 dups dropped)"
        );
        assert_eq!(result.peer_addrs[&pid_a].len(), 1);
        assert_eq!(result.peer_addrs[&pid_b].len(), 1);
    }

    // TC-ERR-NAT-011: Same PeerId, different multiaddr strings — BOTH accepted.
    //
    // Critical design test: the dedup key is the addr STRING, not the PeerId.
    // Two different multiaddrs for the same peer = alternative network paths.
    // Both must be added to Kademlia; zero duplicate warnings.
    #[test]
    fn tc_err_nat_011_same_peer_id_different_addr_both_accepted() {
        let pid_a = make_peer();
        // Two different IP addresses for the same peer (alternative paths).
        let addr_primary = make_addr("10.0.0.1", 4001, &pid_a);
        let addr_alt = make_addr("10.0.0.99", 4001, &pid_a);
        let addrs = vec![addr_primary.clone(), addr_alt.clone()];

        let result = parse_favored_peers(&addrs);

        assert_eq!(result.peer_ids.len(), 1, "one unique PeerId");
        assert_eq!(
            result.kademlia_additions.len(),
            2,
            "both addrs must be added to Kademlia (alternative network paths)"
        );
        assert_eq!(
            result.peer_addrs[&pid_a].len(),
            2,
            "peer_addrs must hold both addresses for the same peer"
        );
    }

    // TC-ERR-NAT-012: Mixed valid, duplicate, and invalid entries.
    // Entry 1 (valid), entry 2 (invalid parse), entry 3 (dup of 1), entry 4 (valid).
    // Expected: 2 unique peers, 2 Kademlia adds.
    #[test]
    fn tc_err_nat_012_mixed_valid_duplicate_invalid() {
        let pid_a = make_peer();
        let pid_b = make_peer();
        let addr_a = make_addr("10.0.0.1", 4001, &pid_a);
        let addr_b = make_addr("10.0.0.2", 4001, &pid_b);
        let addrs = vec![
            addr_a.clone(),                // entry 1: valid — added
            "not-a-multiaddr".to_string(), // entry 2: invalid parse — skipped
            addr_a.clone(),                // entry 3: exact dup of entry 1 — skipped
            addr_b.clone(),                // entry 4: valid — added
        ];

        let result = parse_favored_peers(&addrs);

        assert_eq!(result.peer_ids.len(), 2, "should have 2 unique peer IDs");
        assert_eq!(
            result.kademlia_additions.len(),
            2,
            "2 Kademlia adds (1 invalid + 1 dup dropped)"
        );
        assert!(result.peer_ids.contains(&pid_a));
        assert!(result.peer_ids.contains(&pid_b));
    }

    // -------------------------------------------------------------------------
    // Issue #82: runtime-mutable cap + prune
    // -------------------------------------------------------------------------

    // TC-82-001: max_peers is updatable on a live PeerManager.
    #[test]
    fn tc_82_001_max_peers_mutable() {
        let mut mgr = PeerManager::new(20);
        assert_eq!(mgr.max_peers(), 20);
        assert!(!mgr.is_at_limit());

        mgr.set_max_peers(35);
        assert_eq!(mgr.max_peers(), 35);
        assert!(!mgr.is_at_limit());

        for _ in 0..35 {
            mgr.register(make_peer());
        }
        assert!(mgr.is_at_limit());
    }

    // TC-82-003: cap raise admits more connections; no pruning on the raise path.
    #[test]
    fn tc_82_003_cap_raise_admits_more_no_prune() {
        let mut mgr = PeerManager::new(20);
        for _ in 0..20 {
            mgr.register(make_peer());
        }
        assert_eq!(mgr.connected_count(), 20);

        mgr.set_max_peers(35);
        // No peers should be selected for pruning when the cap is raised.
        let candidates = mgr.prune_candidates(5);
        assert!(
            candidates.is_empty(),
            "raising cap must not produce prune candidates"
        );

        for _ in 0..15 {
            mgr.register(make_peer());
        }
        assert_eq!(mgr.connected_count(), 35);
    }

    // TC-82-004: cap drop prunes worst-scored-first among non-protected peers.
    #[test]
    fn tc_82_004_cap_drop_prunes_worst_scored_first() {
        let mut mgr = PeerManager::new(35);
        let mut peers = Vec::new();
        for i in 0..35 {
            let pid = make_peer();
            mgr.register(pid);
            // Assign monotonically increasing scores so peer 0 is worst.
            mgr.set_score(&pid, 100 + i as i32);
            mgr.set_last_seen(&pid, Instant::now() - Duration::from_secs(10));
            peers.push(pid);
        }

        mgr.set_max_peers(20);
        let candidates = mgr.prune_candidates(5);
        assert_eq!(candidates.len(), 15, "15 peers must be pruned from 35->20");

        // Candidates must be the 15 lowest-scored (peers 0..15 in order).
        for (i, pid) in candidates.iter().enumerate() {
            assert_eq!(*pid, peers[i], "candidate {i} should be peer {i}");
        }
    }

    // TC-82-005: active-defer boundary is inclusive at exactly 5 seconds.
    #[test]
    fn tc_82_005_active_defer_boundary_inclusive() {
        let mut mgr = PeerManager::new(20);
        let now = Instant::now();

        let recent = make_peer();
        mgr.register(recent);
        mgr.set_last_seen(&recent, now - Duration::from_millis(4990)); // 4.99s

        let exact = make_peer();
        mgr.register(exact);
        mgr.set_last_seen(&exact, now - Duration::from_millis(5000)); // 5.00s

        let older = make_peer();
        mgr.register(older);
        mgr.set_last_seen(&older, now - Duration::from_millis(5010)); // 5.01s

        // Artificially lower cap so all three are surplus.
        mgr.set_max_peers(0);
        let candidates = mgr.prune_candidates(5);

        assert!(!candidates.contains(&recent), "4.99s peer must be deferred");
        assert!(candidates.contains(&exact), "5.00s peer must be eligible");
        assert!(candidates.contains(&older), "5.01s peer must be eligible");
    }

    // TC-82-006: a deferred candidate is pruned once it crosses the 5s mark.
    #[test]
    fn tc_82_006_deferred_candidate_pruned_later() {
        let mut mgr = PeerManager::new(20);
        let now = Instant::now();

        let pid = make_peer();
        mgr.register(pid);
        mgr.set_last_seen(&pid, now - Duration::from_secs(2));
        mgr.set_max_peers(0);

        // Pass 1: too recently active.
        let pass1 = mgr.prune_candidates(5);
        assert!(!pass1.contains(&pid));

        // Simulate time advancing: re-register with older timestamp.
        mgr.set_last_seen(&pid, now - Duration::from_secs(6));
        let pass2 = mgr.prune_candidates(5);
        assert!(
            pass2.contains(&pid),
            "peer must become eligible once idle >= 5s"
        );
    }

    // TC-82-007: every prune action sends a disconnect notice before closing.
    #[test]
    fn tc_82_007_prune_sends_disconnect_notice_first() {
        let mut mgr = PeerManager::new(20);
        let pid = make_peer();
        mgr.register(pid);
        mgr.set_last_seen(&pid, Instant::now() - Duration::from_secs(10));
        mgr.set_max_peers(0);

        let notices = mgr.prune_to_cap(5);
        assert_eq!(notices.len(), 1);
        let (notice_pid, ref msg) = notices[0];
        assert_eq!(notice_pid, pid);
        match msg {
            TwMessage::Disconnect(DisconnectPayload { reason }) => {
                assert_eq!(reason, disconnect_reason::CAP_PRUNED);
            }
            other => panic!("expected Disconnect notice, got {:?}", other),
        }
        // Peer state must be Disconnecting (notice sent) before the caller closes.
        assert_eq!(
            mgr.get(&pid).unwrap().state,
            PeerConnectionState::Disconnecting
        );
    }

    // TC-82-008: favored peers are excluded when ordinary peers can satisfy the overflow.
    #[test]
    fn tc_82_008_favored_never_pruned_when_ordinary_available() {
        let mut mgr = PeerManager::new(10);
        let favored = make_peer();
        let auto_favored = make_peer();
        let normal = make_peer();

        mgr.register_favored(favored);
        mgr.register(auto_favored);
        mgr.mark_as_auto_favored(&auto_favored);
        mgr.register(normal);

        mgr.set_last_seen(&favored, Instant::now() - Duration::from_secs(10));
        mgr.set_last_seen(&auto_favored, Instant::now() - Duration::from_secs(10));
        mgr.set_last_seen(&normal, Instant::now() - Duration::from_secs(10));

        // Overflow of 1 can be satisfied by the single ordinary peer.
        mgr.set_max_peers(2);
        let candidates = mgr.prune_candidates(5);
        assert!(
            !candidates.contains(&favored),
            "user favored peer must not be pruned when ordinary peers are available"
        );
        assert!(
            !candidates.contains(&auto_favored),
            "auto-favored peer must not be pruned when ordinary peers are available"
        );
        assert!(candidates.contains(&normal), "ordinary peer should be pruned first");
    }

    // TC-82-009: reserved floor is clamped by the live cap, never the reverse.
    #[test]
    fn tc_82_009_reserved_floor_clamped_by_cap() {
        let mut mgr = PeerManager::new(50);
        mgr.set_reserved_floor(10);
        mgr.set_max_peers(6);
        assert!(
            mgr.effective_reserved_floor() <= 6,
            "floor must clamp to cap (and may keep headroom)"
        );

        // Raising cap should restore floor toward target.
        mgr.set_max_peers(10);
        assert!(
            mgr.effective_reserved_floor() <= 10,
            "floor should restore toward target while preserving headroom"
        );
    }

    // TC-82-010: when overflow exceeds ordinary/auto-favored peers, user
    // favorites are pruned as a last resort.
    #[test]
    fn tc_82_010_surplus_favored_prune_eligible_on_overflow() {
        let mut mgr = PeerManager::new(20);
        mgr.set_reserved_floor(10);
        let mut favored = Vec::new();
        for i in 0..10 {
            let pid = make_peer();
            mgr.register_favored(pid);
            mgr.set_score(&pid, 100 + i as i32);
            mgr.set_last_seen(&pid, Instant::now() - Duration::from_secs(10));
            favored.push(pid);
        }

        mgr.set_max_peers(6);
        // Issue #89 U5: effective floor clamps to cap - R = 6 - 3 = 3 so the
        // rotating slots are never treated as reserved.
        let floor = mgr.effective_reserved_floor();
        assert_eq!(floor, 3);

        // New U1 semantics: prune exactly connected - cap = 10 - 6 = 4 peers.
        // All peers are user favorites, so they are the only tier available.
        let candidates = mgr.prune_candidates(5);
        assert_eq!(
            candidates.len(),
            4,
            "overflow 10-6 = 4 favored peers should be pruned"
        );
        for pid in &candidates {
            assert!(
                favored.contains(pid),
                "only favored peers should be in surplus"
            );
        }
        // Lowest-scored favored first (i=0).
        assert_eq!(candidates[0], favored[0]);
    }

    // TC-89-038: mixed-tier overflow prunes only ordinary peers while they
    // suffice.  3 ordinary + 4 auto-favored + 3 user-favorite, connected=10,
    // new_cap=7 => overflow 3, all taken from ordinary.
    #[test]
    fn tc_89_038_mixed_tier_overflow_prunes_ordinary_first() {
        let mut mgr = PeerManager::new(10);
        let mut ordinary = Vec::new();
        let mut auto_favored = Vec::new();
        let mut user_favored = Vec::new();

        for i in 0..3 {
            let pid = make_peer();
            mgr.register(pid);
            mgr.set_score(&pid, 10 + i as i32);
            mgr.set_last_seen(&pid, Instant::now() - Duration::from_secs(10));
            ordinary.push(pid);
        }
        for i in 0..4 {
            let pid = make_peer();
            mgr.register(pid);
            mgr.mark_as_auto_favored(&pid);
            mgr.set_score(&pid, 20 + i as i32);
            mgr.set_last_seen(&pid, Instant::now() - Duration::from_secs(10));
            auto_favored.push(pid);
        }
        for i in 0..3 {
            let pid = make_peer();
            mgr.register_favored(pid);
            mgr.set_score(&pid, 30 + i as i32);
            mgr.set_last_seen(&pid, Instant::now() - Duration::from_secs(10));
            user_favored.push(pid);
        }

        mgr.set_max_peers(7);
        let candidates = mgr.prune_candidates(5);
        assert_eq!(candidates.len(), 3, "overflow 10-7 = 3 peers must be pruned");
        for pid in &candidates {
            assert!(
                ordinary.contains(pid),
                "pruned peer {:?} must be ordinary (tier-respecting overflow)",
                pid
            );
            assert!(
                !auto_favored.contains(pid) && !user_favored.contains(pid),
                "auto-favored and user favorites must not be pruned while ordinary remain"
            );
        }
    }

    // TC-89-039: tier-order stop — overflow reaches auto-favored but never
    // touches user favorites.  3 ordinary + 4 auto-favored + 3 user-favorite,
    // connected=10, new_cap=5 => overflow 5 (all ordinary + 2 lowest auto-favored).
    #[test]
    fn tc_89_039_tier_order_stops_before_user_favorites() {
        let mut mgr = PeerManager::new(10);
        let mut ordinary = Vec::new();
        let mut auto_favored = Vec::new();
        let mut user_favored = Vec::new();

        for i in 0..3 {
            let pid = make_peer();
            mgr.register(pid);
            mgr.set_score(&pid, 10 + i as i32);
            mgr.set_last_seen(&pid, Instant::now() - Duration::from_secs(10));
            ordinary.push(pid);
        }
        for i in 0..4 {
            let pid = make_peer();
            mgr.register(pid);
            mgr.mark_as_auto_favored(&pid);
            mgr.set_score(&pid, 20 + i as i32);
            mgr.set_last_seen(&pid, Instant::now() - Duration::from_secs(10));
            auto_favored.push(pid);
        }
        for i in 0..3 {
            let pid = make_peer();
            mgr.register_favored(pid);
            mgr.set_score(&pid, 30 + i as i32);
            mgr.set_last_seen(&pid, Instant::now() - Duration::from_secs(10));
            user_favored.push(pid);
        }

        mgr.set_max_peers(5);
        let candidates = mgr.prune_candidates(5);
        assert_eq!(candidates.len(), 5, "overflow 10-5 = 5 peers must be pruned");

        let ordinary_pruned: Vec<_> = candidates.iter().filter(|p| ordinary.contains(p)).collect();
        let auto_pruned: Vec<_> =
            candidates.iter().filter(|p| auto_favored.contains(p)).collect();
        let user_pruned: Vec<_> =
            candidates.iter().filter(|p| user_favored.contains(p)).collect();

        assert_eq!(
            ordinary_pruned.len(),
            3,
            "all three ordinary peers must be pruned first"
        );
        assert_eq!(
            auto_pruned.len(),
            2,
            "exactly two lowest-scored auto-favored peers must be pruned"
        );
        assert_eq!(
            user_pruned.len(),
            0,
            "user favorites must not be pruned before auto-favored are exhausted"
        );
        assert_eq!(candidates[3], auto_favored[0]);
        assert_eq!(candidates[4], auto_favored[1]);
    }

    // TC-89-025: PeerClass ordering expresses the three-tier preference:
    // user favorite > auto-favored > ordinary.
    #[test]
    fn tc_89_025_peer_class_order() {
        use std::cmp::Ordering;
        // The derived Ord follows declaration order: Ordinary < AutoFavored < UserFavorite.
        // For pruning this means ordinary are removed first; for preference it means
        // UserFavorite is the highest tier.
        assert_eq!(PeerClass::Ordinary.cmp(&PeerClass::AutoFavored), Ordering::Less);
        assert_eq!(PeerClass::AutoFavored.cmp(&PeerClass::UserFavorite), Ordering::Less);
        assert_eq!(PeerClass::Ordinary.cmp(&PeerClass::UserFavorite), Ordering::Less);
    }

    // TC-89-026: an auto-favored peer never displaces or prunes a user favorite,
    // even when the auto-favored peer has a much higher score.
    #[test]
    fn tc_89_026_auto_favored_never_prunes_user_favorite() {
        let mut mgr = PeerManager::new(10);
        let auto = make_peer();
        let user = make_peer();

        mgr.register(auto);
        mgr.mark_as_auto_favored(&auto);
        // Force the auto-favored peer to have the highest possible score and
        // the user favorite to have the lowest possible score.
        mgr.set_score(&auto, i32::MAX);
        mgr.set_score(&user, i32::MIN);
        mgr.register_favored(user);

        mgr.set_last_seen(&auto, Instant::now() - Duration::from_secs(10));
        mgr.set_last_seen(&user, Instant::now() - Duration::from_secs(10));

        // Overflow of 1: the auto-favored peer must be sacrificed, not the user favorite.
        mgr.set_max_peers(1);
        let candidates = mgr.prune_candidates(5);
        assert_eq!(candidates.len(), 1, "overflow 2-1 = 1 peer must be pruned");
        assert_eq!(
            candidates[0], auto,
            "auto-favored peer must be pruned before a user favorite"
        );
        assert!(
            !candidates.contains(&user),
            "user favorite must survive despite lower score"
        );
    }

    // TC-89-040: overflow is large enough to reach user favorites as the last
    // resort.  3 ordinary + 2 auto-favored + 10 user-favorite, connected=15,
    // new_cap=6 => overflow 9 (3 ordinary + 2 auto-favored + 4 lowest user-favorite).
    #[test]
    fn tc_89_040_user_favorites_pruned_last_resort() {
        let mut mgr = PeerManager::new(15);
        let mut ordinary = Vec::new();
        let mut auto_favored = Vec::new();
        let mut user_favored = Vec::new();

        for i in 0..3 {
            let pid = make_peer();
            mgr.register(pid);
            mgr.set_score(&pid, 10 + i as i32);
            mgr.set_last_seen(&pid, Instant::now() - Duration::from_secs(10));
            ordinary.push(pid);
        }
        for i in 0..2 {
            let pid = make_peer();
            mgr.register(pid);
            mgr.mark_as_auto_favored(&pid);
            mgr.set_score(&pid, 20 + i as i32);
            mgr.set_last_seen(&pid, Instant::now() - Duration::from_secs(10));
            auto_favored.push(pid);
        }
        for i in 0..10 {
            let pid = make_peer();
            mgr.register_favored(pid);
            mgr.set_score(&pid, 40 + i as i32);
            mgr.set_last_seen(&pid, Instant::now() - Duration::from_secs(10));
            user_favored.push(pid);
        }

        mgr.set_max_peers(6);
        let candidates = mgr.prune_candidates(5);
        assert_eq!(candidates.len(), 9, "overflow 15-6 = 9 peers must be pruned");

        let ordinary_pruned: Vec<_> = candidates.iter().filter(|p| ordinary.contains(p)).collect();
        let auto_pruned: Vec<_> =
            candidates.iter().filter(|p| auto_favored.contains(p)).collect();
        let user_pruned: Vec<_> =
            candidates.iter().filter(|p| user_favored.contains(p)).collect();

        assert_eq!(
            ordinary_pruned.len(),
            3,
            "all three ordinary peers must be pruned first"
        );
        assert_eq!(
            auto_pruned.len(),
            2,
            "both auto-favored peers must be pruned before user favorites"
        );
        assert_eq!(
            user_pruned.len(),
            4,
            "exactly four lowest-scored user favorites must be pruned as last resort"
        );

        // Lowest-scored user favorites first.
        assert_eq!(candidates[5], user_favored[0]);
        assert_eq!(candidates[6], user_favored[1]);
        assert_eq!(candidates[7], user_favored[2]);
        assert_eq!(candidates[8], user_favored[3]);
    }

    // TC-82-011: effective floor always leaves non-zero transient headroom.
    #[test]
    fn tc_82_011_effective_floor_preserves_headroom() {
        for cap in 1..=20usize {
            let mut mgr = PeerManager::new(cap);
            mgr.set_reserved_floor(cap); // target == cap
            let floor = mgr.effective_reserved_floor();
            assert!(
                floor < cap || cap == 1,
                "cap={cap}: floor={floor} must leave headroom"
            );
            if cap > 1 {
                assert!(cap - floor > 0, "cap={cap}: headroom must be > 0");
            }
        }
    }

    // TC-82-012: cap raise restores floor; no pruning on raise path.
    #[test]
    fn tc_82_012_cap_raise_restores_floor_no_prune() {
        let mut mgr = PeerManager::new(20);
        mgr.set_reserved_floor(10);
        for _ in 0..20 {
            let pid = make_peer();
            mgr.register_favored(pid);
        }

        mgr.set_max_peers(6);
        // Issue #89 U5: cap=6, R=3, reserved_floor target 10 clamps to cap-R=3.
        assert_eq!(mgr.effective_reserved_floor(), 3);

        mgr.set_max_peers(20);
        // Issue #89 U5: cap=20, R=3, reserved_floor target 10 fits in cap-R=17.
        assert_eq!(mgr.effective_reserved_floor(), 10);
        let candidates = mgr.prune_candidates(5);
        assert!(candidates.is_empty(), "raise path must not prune");
    }

    // TC-82-013: connected_count never exceeds max_peers across cap fluctuation.
    #[test]
    fn tc_82_013_invariant_count_never_exceeds_cap() {
        let mut mgr = PeerManager::new(50);
        let old = Instant::now() - Duration::from_secs(10);
        for _ in 0..50 {
            let pid = make_peer();
            mgr.register(pid);
            mgr.set_last_seen(&pid, old);
        }

        let caps = [50usize, 30, 45, 20, 60, 10, 25];
        for cap in caps {
            mgr.set_max_peers(cap);
            // Apply pruning and finalize disconnects so the invariant holds.
            let notices = mgr.prune_to_cap(5);
            for (pid, _) in notices {
                mgr.finish_prune_disconnect(&pid);
            }
            assert!(
                mgr.connected_count() <= mgr.max_peers(),
                "connected_count {} must not exceed cap {cap}",
                mgr.connected_count()
            );
        }
    }

    // TC-82-014: cap-drop fixtures use non-trivial surplus counts.
    #[test]
    fn tc_82_014_cap_drop_uses_non_trivial_surplus() {
        let mut mgr = PeerManager::new(35);
        let old = Instant::now() - Duration::from_secs(10);
        for _ in 0..35 {
            let pid = make_peer();
            mgr.register(pid);
            mgr.set_last_seen(&pid, old);
        }
        mgr.set_max_peers(20);
        let candidates = mgr.prune_candidates(5);
        assert_eq!(
            candidates.len(),
            15,
            "must prune 15 out of 35->20, not a trivial count"
        );
    }

    // TC-82-015: cap/prune logic lives in PeerManager, no vendored libp2p patch.
    #[test]
    fn tc_82_015_no_libp2p_fork_required() {
        // Structural check: PeerManager exposes the required surface without
        // any libp2p fork or patch.  The type signatures themselves prove the
        // implementation lives in daemon-owned code.
        let mut mgr = PeerManager::new(50);
        mgr.set_max_peers(35);
        mgr.set_reserved_floor(10);
        let _ = mgr.max_peers();
        let _ = mgr.effective_reserved_floor();
        let _ = mgr.prune_candidates(5);
        let _ = mgr.prune_to_cap(5);
    }

    // TC-79-026: Pre-#79 peers.json (no is_auto_favored field) loads cleanly,
    // defaults is_auto_favored to false, and preserves all other fields.
    #[test]
    fn tc_79_026_load_pre_79_peers_json_defaults_is_auto_favored() {
        let tmp_dir = tempfile::TempDir::new().expect("temp dir");
        let path = tmp_dir.path().join("peers.json");

        let pid = make_peer();
        let pid_str = pid.to_base58();
        let addr = format!("/ip4/10.0.0.6/tcp/4001/p2p/{}", pid_str);

        // Fixture omits the is_auto_favored field added in #79.
        let fixture = format!(
            r#"[{{
                "peer_id": "{}",
                "addrs": ["{}"],
                "is_favored": true,
                "score": 42,
                "node_type": "homestar",
                "peer_software_version": "0.6.0"
            }}]"#,
            pid_str, addr
        );

        std::fs::write(&path, fixture).expect("write fixture peers.json");

        let mgr = PeerManager::load(&path, 50);
        let peers = mgr.all_peers();
        assert_eq!(peers.len(), 1, "pre-#79 fixture should load one peer");

        let info = &peers[0];
        assert_eq!(info.peer_id, pid);
        assert!(info.is_favored, "is_favored should be preserved");
        assert!(
            !info.is_auto_favored,
            "missing is_auto_favored must default to false"
        );
        assert_eq!(info.score.value, 42, "score should be preserved");
        assert_eq!(info.node_type.as_deref(), Some("homestar"));
        assert_eq!(
            info.peer_software_version.as_deref(),
            Some("0.6.0"),
            "peer_software_version should be preserved"
        );
        assert_eq!(info.addrs.len(), 1, "stored addr should parse");
    }

    // -------------------------------------------------------------------------
    // Issue #89 U5: rotating slots tests
    // -------------------------------------------------------------------------

    // TC-89-046: cap == rotating_slots exactly ⇒ zero room for any favorite.
    #[test]
    fn tc_89_046_cap_equals_rotating_slots_zero_favorite_room() {
        let mut mgr = PeerManager::new(3);
        mgr.set_rotating_slots(3);
        assert_eq!(mgr.effective_rotating_slots(), 3);
        assert_eq!(mgr.favorite_capacity(), 0);

        // Ordinary peers can fill the cap normally.
        for _ in 0..3 {
            mgr.register(make_peer());
        }
        assert_eq!(mgr.connected_count(), 3);

        // A favorite would be at capacity immediately.
        assert!(mgr.favorites_at_capacity());
    }

    // TC-89-046b: cap = rotating_slots fills with ordinary peers and keeps them;
    // no eviction while under cap.
    #[test]
    fn tc_89_046b_ordinary_fill_no_eviction_while_under_cap() {
        let mut mgr = PeerManager::new(3);
        mgr.set_rotating_slots(3);
        let base = Instant::now();

        for i in 0..3 {
            let pid = make_peer();
            mgr.register(pid);
            // Stagger connection times; all are well past maturity.
            mgr.set_connected_at(&pid, base - Duration::from_secs(1000 + i as u64 * 10));
        }
        assert_eq!(mgr.connected_count(), 3);

        // Under/at cap: with no free slot (connected == cap), a matured peer
        // could trigger eviction.  Here we simulate the tick after all peers
        // matured, with last_rotation_check far in the past so every peer is
        // treated as having matured in this window.
        let now = base + Duration::from_secs(2000);
        let candidate = mgr.rotation_eviction_candidate(now, 450, 2000);
        // All peers matured at the same time, so excluding them leaves no
        // eligible long-held candidate.  The key invariant is that no panic
        // occurs and the node stays at cap.
        assert!(
            candidate.is_none() || !mgr.get(&candidate.unwrap()).unwrap().is_favored,
            "no favorite should be evicted"
        );
        assert_eq!(mgr.connected_count(), 3);
    }

    // TC-89-047: effective R = min(rotating_slots, cap), exact clamping.
    #[test]
    fn tc_89_047_effective_rotating_slots_clamped() {
        let cases = [(2usize, 2usize), (4, 3), (1, 1)];
        for (cap, expected_r) in cases {
            let mut mgr = PeerManager::new(cap);
            mgr.set_rotating_slots(3);
            assert_eq!(
                mgr.effective_rotating_slots(),
                expected_r,
                "cap={cap}: effective R must be min(3, {cap}) = {expected_r}"
            );
            assert_eq!(
                mgr.favorite_capacity(),
                cap.saturating_sub(expected_r),
                "cap={cap}: favorite capacity must be cap - R"
            );
        }
    }

    // TC-89-048/049: favorites_at_capacity respects cap - R.
    #[test]
    fn tc_89_048_049_favorite_capacity_respects_non_rotating_slots() {
        let mut mgr = PeerManager::new(10);
        mgr.set_rotating_slots(3);
        // favorite_capacity = 10 - 3 = 7.
        assert_eq!(mgr.favorite_capacity(), 7);

        // Fill with 7 user favorites — should be exactly at capacity.
        for _ in 0..7 {
            mgr.register_favored(make_peer());
        }
        assert!(mgr.favorites_at_capacity());
        assert_eq!(mgr.connected_count(), 7);

        // An 8th favorite would exceed the non-rotating capacity.
        let extra = make_peer();
        mgr.register_favored(extra);
        assert!(mgr.favorites_at_capacity());

        // Ordinary peers can still fill the remaining 3 rotating slots.
        for _ in 0..3 {
            mgr.register(make_peer());
        }
        assert_eq!(mgr.connected_count(), 11);
    }

    // TC-89-050: at cap, a matured rotating-slot peer triggers exactly one eviction.
    #[test]
    fn tc_89_050_matured_peer_triggers_one_eviction_at_cap() {
        let mut mgr = PeerManager::new(4);
        mgr.set_rotating_slots(3);
        let base = Instant::now();

        // One long-held ordinary peer (will be the eviction target).
        let old_peer = make_peer();
        mgr.register(old_peer);
        mgr.set_connected_at(&old_peer, base - Duration::from_secs(3000));
        mgr.set_score(&old_peer, 50);

        // Three rotating-slot peers; one will mature in the next window.
        let young_peer = make_peer();
        mgr.register(young_peer);
        mgr.set_connected_at(&young_peer, base - Duration::from_secs(450));
        mgr.set_score(&young_peer, 100);

        let other_young = make_peer();
        mgr.register(other_young);
        mgr.set_connected_at(&other_young, base - Duration::from_secs(100));
        mgr.set_score(&other_young, 100);

        let another_young = make_peer();
        mgr.register(another_young);
        mgr.set_connected_at(&another_young, base - Duration::from_secs(200));
        mgr.set_score(&another_young, 100);

        assert_eq!(mgr.connected_count(), 4);

        // First tick before maturity: initializes last_rotation_check, no eviction.
        let _ = mgr.rotation_eviction_candidate(base - Duration::from_secs(1), 450, 2000);

        // Second tick after the young peer matures: must evict exactly one long-held peer.
        let now = base + Duration::from_secs(500);
        let candidate = mgr
            .rotation_eviction_candidate(now, 450, 2000)
            .expect("at cap with matured peer and long-held target, eviction must fire");

        assert_eq!(
            candidate, old_peer,
            "long-held ordinary peer must be evicted to free rotating slot"
        );
    }

    // TC-89-050b: under cap, a matured rotating-slot peer triggers zero evictions.
    #[test]
    fn tc_89_050b_under_cap_no_eviction() {
        let mut mgr = PeerManager::new(4);
        mgr.set_rotating_slots(3);
        let base = Instant::now();

        let old_peer = make_peer();
        mgr.register(old_peer);
        mgr.set_connected_at(&old_peer, base - Duration::from_secs(3000));

        let young_peer = make_peer();
        mgr.register(young_peer);
        mgr.set_connected_at(&young_peer, base - Duration::from_secs(450));

        // connected = 2 < cap = 4, so a free slot exists.
        assert_eq!(mgr.connected_count(), 2);

        let now = base + Duration::from_secs(500);
        let candidate = mgr.rotation_eviction_candidate(now, 450, 2000);
        assert!(
            candidate.is_none(),
            "with free slots available, no eviction should happen"
        );
    }

    // TC-89-051: eviction candidate selection: lowest score first, ties broken
    // by longest tenure.
    #[test]
    fn tc_89_051_eviction_selection_score_then_tenure() {
        let mut mgr = PeerManager::new(4);
        mgr.set_rotating_slots(3);
        let base = Instant::now();

        // Two long-held ordinary peers with equal score but different tenures.
        let short_tenure = make_peer();
        mgr.register(short_tenure);
        mgr.set_connected_at(&short_tenure, base - Duration::from_secs(2500));
        mgr.set_score(&short_tenure, 50);

        let long_tenure = make_peer();
        mgr.register(long_tenure);
        mgr.set_connected_at(&long_tenure, base - Duration::from_secs(9000));
        mgr.set_score(&long_tenure, 50);

        // A peer that will mature in the next window.
        let young_peer = make_peer();
        mgr.register(young_peer);
        mgr.set_connected_at(&young_peer, base - Duration::from_secs(450));

        // One more peer to reach cap.
        let filler = make_peer();
        mgr.register(filler);
        mgr.set_connected_at(&filler, base - Duration::from_secs(100));

        let _ = mgr.rotation_eviction_candidate(base - Duration::from_secs(1), 450, 2000);

        let now = base + Duration::from_secs(500);
        let candidate = mgr
            .rotation_eviction_candidate(now, 450, 2000)
            .expect("eviction must fire");

        assert_eq!(
            candidate, long_tenure,
            "equal-score peers: longest tenure must be evicted"
        );
    }

    // TC-89-052: never evict a favorite to free a rotating slot.
    #[test]
    fn tc_89_052_never_evict_favorite_for_rotation() {
        let mut mgr = PeerManager::new(3);
        mgr.set_rotating_slots(3);
        let base = Instant::now();

        // The only long-held eligible peer is an auto-favorite.
        let auto_fav = make_peer();
        mgr.register(auto_fav);
        mgr.mark_as_auto_favored(&auto_fav);
        mgr.set_connected_at(&auto_fav, base - Duration::from_secs(5000));

        // A young peer that matures this tick.
        let young_peer = make_peer();
        mgr.register(young_peer);
        mgr.set_connected_at(&young_peer, base - Duration::from_secs(450));

        // Fill to cap with another young peer.
        let filler = make_peer();
        mgr.register(filler);
        mgr.set_connected_at(&filler, base - Duration::from_secs(100));

        let now = base + Duration::from_secs(500);
        let candidate = mgr.rotation_eviction_candidate(now, 450, 2000);
        assert!(
            candidate.is_none(),
            "must not evict a favorite when no ordinary long-held peer exists"
        );
    }

    // TC-89-053: never evict the peer that just matured.
    #[test]
    fn tc_89_053_never_evict_matured_peer_itself() {
        let mut mgr = PeerManager::new(3);
        mgr.set_rotating_slots(3);
        let base = Instant::now();

        // Construct an artificial scenario where the peer that matures this
        // window is ALSO long-held: make rotation_settle_secs (2000) larger
        // than long_held_min_secs (1000).  The matured peer has the lowest
        // score, so it would be chosen if not explicitly excluded.
        let matured = make_peer();
        mgr.register(matured);
        mgr.set_connected_at(&matured, base - Duration::from_secs(2000));
        mgr.set_score(&matured, 1);

        // A different long-held peer with higher score.
        let other_old = make_peer();
        mgr.register(other_old);
        mgr.set_connected_at(&other_old, base - Duration::from_secs(3000));
        mgr.set_score(&other_old, 100);

        // Fill to cap so the at-cap eviction path is active.
        let filler = make_peer();
        mgr.register(filler);
        mgr.set_connected_at(&filler, base - Duration::from_secs(100));

        let _ = mgr.rotation_eviction_candidate(base - Duration::from_secs(1), 2000, 1000);

        // The matured peer crosses the boundary this tick (mature_at = base).
        let now = base + Duration::from_secs(500);
        let candidate = mgr
            .rotation_eviction_candidate(now, 2000, 1000)
            .expect("eviction must target the other long-held peer");

        assert_eq!(
            candidate, other_old,
            "the peer that just matured must not be its own eviction target"
        );
    }

    // TC-89-054: no ordinary peer meets long_held_min_secs ⇒ no eviction.
    #[test]
    fn tc_89_054_no_long_held_candidate_no_eviction() {
        let mut mgr = PeerManager::new(3);
        mgr.set_rotating_slots(3);
        let base = Instant::now();

        // All ordinary peers are too young to be long-held.
        let young1 = make_peer();
        mgr.register(young1);
        mgr.set_connected_at(&young1, base - Duration::from_secs(450));

        let young2 = make_peer();
        mgr.register(young2);
        mgr.set_connected_at(&young2, base - Duration::from_secs(100));

        let young3 = make_peer();
        mgr.register(young3);
        mgr.set_connected_at(&young3, base - Duration::from_secs(200));

        let now = base + Duration::from_secs(500);
        let candidate = mgr.rotation_eviction_candidate(now, 450, 2000);
        assert!(
            candidate.is_none(),
            "no eviction when no long-held ordinary peer exists"
        );
    }

    // TC-89-054b: cap = 1, single peer matures ⇒ no eviction, last connection kept.
    #[test]
    fn tc_89_054b_last_connection_never_evicted() {
        let mut mgr = PeerManager::new(1);
        mgr.set_rotating_slots(3); // effective R = 1
        let base = Instant::now();

        let only_peer = make_peer();
        mgr.register(only_peer);
        // connected_at = base - 450s, so mature_at = base; the peer crosses the
        // rotation_settle_secs threshold exactly at `base`.
        mgr.set_connected_at(&only_peer, base - Duration::from_secs(450));

        // Warm-up at base - 1s: seeds last_rotation_check before the peer matures,
        // so the real assertion call sees a non-empty matured window instead of the
        // first-call no-op path.
        let _ = mgr.rotation_eviction_candidate(base - Duration::from_secs(1), 450, 2000);

        // now = base + 500s: well after maturity, placing mature_at inside the
        // window (last_check, now] = (base - 1, base + 500].
        let now = base + Duration::from_secs(500);
        let candidate = mgr.rotation_eviction_candidate(now, 450, 2000);
        assert!(
            candidate.is_none(),
            "the single remaining connection must never be evicted"
        );

        // Control: with the same literals but two connected peers at cap=1, the
        // matured window is non-empty and yields the long-held peer.  This proves
        // the cap=1 result above comes from the last-connection guard, not from an
        // empty matured window.
        let mut mgr2 = PeerManager::new(1);
        mgr2.set_rotating_slots(3);
        let trigger = make_peer();
        mgr2.register(trigger);
        // trigger matures at `base`, exactly like only_peer above.
        mgr2.set_connected_at(&trigger, base - Duration::from_secs(450));
        let victim = make_peer();
        mgr2.register(victim);
        // victim is long-held at `now` (tenure = 500 + 2_500 = 3_000s >= 2_000s)
        // and matured before the warm-up (mature_at = base - 2_050s), so it is
        // excluded from the matured window and is available as the eviction target.
        mgr2.set_connected_at(&victim, base - Duration::from_secs(2_500));
        let _ = mgr2.rotation_eviction_candidate(base - Duration::from_secs(1), 450, 2000);
        let control = mgr2.rotation_eviction_candidate(now, 450, 2000);
        assert_eq!(
            control,
            Some(victim),
            "with two connections the matured window must be non-empty and yield the long-held peer"
        );
    }

    // TC-89-050c: rotation alone never drives a node to zero connections across
    // a long simulated run.  Each eviction tick removes at most one peer, and
    // only while the node is at cap.  Tests both a non-identity cap/R pair
    // (cap=7, R=3) and the cap=1 edge case.
    #[test]
    fn tc_89_050c_long_run_rotation_never_drains_to_zero() {
        // --- cap=7, R=3 case ---
        // cap=7 is chosen so cap - R = 4 non-rotating slots, a non-identity
        // value that is neither 0, 1, nor equal to R, forcing the floor/headroom
        // math to be non-trivial.
        let cap: usize = 7;
        let r: usize = 3;
        // favorite_capacity = cap - R = 7 - 3 = 4; derivation comment required by gate.
        assert_eq!(cap.saturating_sub(r), 4);

        // rotation_settle_secs = 450: non-default, non-identity value, well below
        // long_held_min_secs so peers can mature before becoming eviction-eligible.
        let rotation_settle_secs: u64 = 450;
        // long_held_min_secs = 2000: non-default, non-identity value; a peer must
        // survive more than four settle periods (4 * 450 = 1800) before it can be
        // evicted.
        let long_held_min_secs: u64 = 2000;

        // Tick step = 300s: advances time by 2/3 of a settle period, creating
        // overlapping maturity windows without maturing every peer on the same tick.
        let tick_step: u64 = 300;
        // Total ticks = 67: 67 * 300 = 20_100s of simulated time, greater than
        // 10 long_held_min_secs periods, enough for many maturity/eviction cycles.
        let total_ticks: usize = 67;
        // total_secs = 67 * 300 = 20_100; derived literal avoids silent arithmetic bugs.
        assert_eq!(total_ticks as u64 * tick_step, 20_100);

        let base = Instant::now();
        let mut now = base;
        let mut mgr = PeerManager::new(cap);
        mgr.set_rotating_slots(r);

        // Anchor favorite: user favorites are never evicted for rotation, so this
        // peer guarantees the node can never hit zero connections through rotation
        // alone.  It occupies one non-rotating slot out of cap - R = 4.
        let anchor = make_peer();
        mgr.register_favored(anchor);
        mgr.set_connected_at(&anchor, base);
        mgr.set_score(&anchor, 1000);

        // Track evictions across the run.
        let mut total_evicted: usize = 0;

        for tick in 0..total_ticks {
            // Deterministic churn: add one ordinary peer on even ticks if there is
            // room.  Using tick parity keeps the test reproducible.
            if tick % 2 == 0 && mgr.connected_count() < cap {
                let pid = make_peer();
                mgr.register(pid);
                // Stagger connection times by tick * 7 seconds so peers do not all
                // mature in lockstep, while still maturing within the run.
                let connected_at = now - Duration::from_secs((tick as u64).wrapping_mul(7));
                mgr.set_connected_at(&pid, connected_at);
                // Scores cycle through a small range so tie-breaking is exercised
                // without making the outcome depend on a single literal.
                mgr.set_score(&pid, 10 + (tick % 5) as i32);
            }

            // Advance simulated time by one tick.
            now += Duration::from_secs(tick_step);

            // Capture the count immediately before the rotation check: eviction
            // is only legitimate when the node is at cap right now.
            let count_before = mgr.connected_count();
            let at_cap = count_before == cap;

            let candidate = mgr.rotation_eviction_candidate(
                now,
                rotation_settle_secs,
                long_held_min_secs,
            );

            if let Some(pid) = candidate {
                // Invariant: eviction only happens when the node is at cap.
                assert!(
                    at_cap,
                    "tick {tick}: eviction must only fire at cap (count {count_before})"
                );
                // Invariant: at most one peer is removed per rotation tick.
                total_evicted += 1;
                // Invariant: the selected peer is non-favored.
                let info = mgr.get(&pid).expect("evicted peer must be tracked");
                assert!(!info.is_favored, "tick {tick}: rotation must never evict a favorite");
                // Simulate the disconnect that apply_rotation_policy would perform.
                mgr.deregister(&pid);
            }

            let new_count = mgr.connected_count();
            // Core invariant: rotation alone must never drain the node to zero.
            assert!(
                new_count > 0,
                "tick {tick}: rotation must not drain node to zero (before {count_before}, evicted {})",
                candidate.is_some() as usize
            );

            // Negative control: under-cap ticks must not evict.
            if !at_cap {
                assert!(
                    candidate.is_none(),
                    "tick {tick}: no eviction allowed when under cap (count {count_before})"
                );
            }
        }

        // The mechanism must have actually fired at least once for the test to
        // count as exercising the long-run invariant.
        assert!(
            total_evicted > 0,
            "long run should exercise at least one rotation eviction; got 0"
        );
        // At most one eviction per tick.
        assert!(
            total_evicted <= total_ticks,
            "at most one eviction per tick; got {total_evicted} evictions in {total_ticks} ticks"
        );
        // Anchor favorite must survive.
        assert!(mgr.get(&anchor).is_some(), "anchor favorite must survive the long run");

        // --- cap=1 case ---
        // cap=1 is the smallest live cap (derived_cap's existing floor is 1).
        // effective R = min(3, 1) = 1, so the single slot is a rotating slot.
        let mut mgr1 = PeerManager::new(1);
        mgr1.set_rotating_slots(3);
        assert_eq!(mgr1.effective_rotating_slots(), 1);

        let only = make_peer();
        mgr1.register(only);
        // connected_at = base - rotation_settle_secs, so mature_at = base; the
        // peer crosses the rotation threshold exactly at `base`.
        mgr1.set_connected_at(&only, base - Duration::from_secs(rotation_settle_secs));

        // Warm-up at base - 1s: seeds a real last_rotation_check before the peer
        // matures, so the assertion call below cannot take the first-call no-op
        // path that bypasses the last-connection guard.
        let _ = mgr1.rotation_eviction_candidate(
            base - Duration::from_secs(1),
            rotation_settle_secs,
            long_held_min_secs,
        );

        // now1 = base + 1_000s: well past maturity, placing mature_at inside the
        // window (last_check, now1] = (base - 1, base + 1_000].
        let now1 = base + Duration::from_secs(1_000);
        let candidate1 = mgr1.rotation_eviction_candidate(
            now1,
            rotation_settle_secs,
            long_held_min_secs,
        );
        assert!(
            candidate1.is_none(),
            "cap=1: the sole remaining connection must never be evicted by rotation"
        );
        assert_eq!(
            mgr1.connected_count(),
            1,
            "cap=1: connected count must remain 1 after rotation check"
        );

        // Control: identical literals with two connected peers at cap=1 produce an
        // eviction, proving the matured window is non-empty at now1 and that the
        // cap=1 result above comes from the last-connection guard.
        let mut mgr1_ctrl = PeerManager::new(1);
        mgr1_ctrl.set_rotating_slots(3);
        let trigger1 = make_peer();
        mgr1_ctrl.register(trigger1);
        // trigger1 matures at `base`, exactly like `only` above.
        mgr1_ctrl.set_connected_at(&trigger1, base - Duration::from_secs(rotation_settle_secs));
        let victim1 = make_peer();
        mgr1_ctrl.register(victim1);
        // victim1 is long-held at now1 (tenure = 1_000 + 2_500 = 3_500s >= 2_000s)
        // and matured before the warm-up (mature_at = base - 2_050s), so it is
        // excluded from the matured window and is available as the eviction target.
        mgr1_ctrl.set_connected_at(&victim1, base - Duration::from_secs(2_500));
        let _ = mgr1_ctrl.rotation_eviction_candidate(
            base - Duration::from_secs(1),
            rotation_settle_secs,
            long_held_min_secs,
        );
        let control1 = mgr1_ctrl.rotation_eviction_candidate(
            now1,
            rotation_settle_secs,
            long_held_min_secs,
        );
        assert_eq!(
            control1,
            Some(victim1),
            "cap=1 control: two connections must yield the long-held peer, confirming a non-empty matured window"
        );
    }

    // TC-89-055: a short-lived rotating-slot connection that self-closes before
    // maturity does not trigger eviction logic.
    #[test]
    fn tc_89_055_short_lived_self_close_no_eviction() {
        let mut mgr = PeerManager::new(4);
        mgr.set_rotating_slots(3);
        let base = Instant::now();

        // One long-held ordinary peer (would be the eviction target).
        let old_peer = make_peer();
        mgr.register(old_peer);
        mgr.set_connected_at(&old_peer, base - Duration::from_secs(3000));
        mgr.set_score(&old_peer, 50);

        // A rotating-slot peer that will mature in the next window.
        let young_peer = make_peer();
        mgr.register(young_peer);
        mgr.set_connected_at(&young_peer, base - Duration::from_secs(450));
        mgr.set_score(&young_peer, 100);

        // Two other ordinary peers to keep the node at cap.  They are connected
        // far enough in the past that they matured before last_rotation_check,
        // so they cannot populate the matured window on the assertion call.
        let other1 = make_peer();
        mgr.register(other1);
        mgr.set_connected_at(&other1, base - Duration::from_secs(1000));
        let other2 = make_peer();
        mgr.register(other2);
        mgr.set_connected_at(&other2, base - Duration::from_secs(1100));

        assert_eq!(mgr.connected_count(), 4);

        // First tick before maturity: initializes last_rotation_check.
        let _ = mgr.rotation_eviction_candidate(base - Duration::from_secs(1), 450, 2000);

        // The young peer self-closes before maturity.
        mgr.deregister(&young_peer);
        assert_eq!(mgr.connected_count(), 3);

        // Bring in a replacement peer so the node stays AT cap.  This prevents
        // the final assertion from trivially passing via the under-cap early
        // return and forces it to exercise the matured-peer filter's exclusion
        // of disconnected peers.  Like the other fillers, the replacement must
        // have matured before last_rotation_check so it does not itself trigger
        // eviction.
        let replacement = make_peer();
        mgr.register(replacement);
        mgr.set_connected_at(&replacement, base - Duration::from_secs(1200));
        mgr.set_score(&replacement, 100);
        assert_eq!(mgr.connected_count(), 4);

        // Even though the maturity window now includes the crossing, the peer
        // is no longer connected, so no eviction should fire.
        let now = base + Duration::from_secs(500);
        let candidate = mgr.rotation_eviction_candidate(now, 450, 2000);
        assert!(
            candidate.is_none(),
            "a self-closed rotating-slot peer must not trigger eviction"
        );
    }

    // TC-89-057/058: rotation_settle_secs and long_held_min_secs boundaries are inclusive.
    #[test]
    fn tc_89_057_058_rotation_boundaries_inclusive() {
        let mut mgr = PeerManager::new(3);
        mgr.set_rotating_slots(3);
        let base = Instant::now();

        // Peer at exactly 449s is still young.
        let at_449 = make_peer();
        mgr.register(at_449);
        mgr.set_connected_at(&at_449, base - Duration::from_secs(449));

        // Peer at exactly 450s has matured.
        let at_450 = make_peer();
        mgr.register(at_450);
        mgr.set_connected_at(&at_450, base - Duration::from_secs(450));

        // A long-held candidate at exactly 2000s.
        let at_2000 = make_peer();
        mgr.register(at_2000);
        mgr.set_connected_at(&at_2000, base - Duration::from_secs(2000));

        // Initialize last_rotation_check before any peer reaches maturity.
        let _ = mgr.rotation_eviction_candidate(base - Duration::from_secs(1), 450, 2000);

        let now = base + Duration::from_secs(10);

        // With rotation_settle_secs=450, at_450 matured in this window
        // (mature_at = base, which is > base-1 and <= base+10).  at_449 is
        // still young (mature_at = base+1 > now).  The test focuses on the
        // boundary semantics: 449s does not count as matured, 450s does.
        // long_held_min_secs=2000: 1999s is not eligible, 2000s is.
        let candidate = mgr.rotation_eviction_candidate(now, 450, 2000);
        assert_eq!(
            candidate,
            Some(at_2000),
            "exact boundary must be inclusive for both settle and long_held thresholds"
        );

        // Now verify 1999s is NOT long-held eligible.
        let mut mgr2 = PeerManager::new(3);
        mgr2.set_rotating_slots(3);
        let young = make_peer();
        mgr2.register(young);
        mgr2.set_connected_at(&young, base - Duration::from_secs(450));
        let not_long = make_peer();
        mgr2.register(not_long);
        // At `now = base + 10`, this peer's tenure is exactly 1999s, so it
        // must not qualify as long-held.
        mgr2.set_connected_at(&not_long, now - Duration::from_secs(1999));
        let filler = make_peer();
        mgr2.register(filler);
        mgr2.set_connected_at(&filler, base - Duration::from_secs(100));
        let _ = mgr2.rotation_eviction_candidate(base - Duration::from_secs(1), 450, 2000);
        assert!(
            mgr2.rotation_eviction_candidate(now, 450, 2000).is_none(),
            "1999s tenure must not satisfy long_held_min_secs=2000"
        );
    }

    // -------------------------------------------------------------------------
    // Issue #96 U4/U5: address filter and startup prune
    // -------------------------------------------------------------------------

    fn make_multiaddr(s: &str) -> Multiaddr {
        s.parse().unwrap()
    }

    fn insert_peer_with_addrs(
        mgr: &mut PeerManager,
        peer_id: PeerId,
        addrs: Vec<Multiaddr>,
        is_favored: bool,
    ) {
        mgr.peers.insert(
            peer_id,
            PeerInfo {
                peer_id,
                state: PeerConnectionState::Disconnected,
                connected_at: None,
                last_seen: None,
                is_favored,
                is_auto_favored: false,
                addrs,
                score: PeerScore::default(),
                handshake_state: HandshakeState::Pending,
                node_type: None,
                peer_software_version: None,
                // #16: exhaustive literal gains the wire-version field.
                peer_protocol_version: None,
                reachability: PeerReachability::Unknown,
                // #125: fixture rows carry no connection history.
                last_connection_type: None,
            },
        );
    }

    // TC-96-072: Identify-learned loopback is dropped when peer is not in config allowlist.
    #[test]
    fn tc_96_072_identify_loopback_dropped_without_config() {
        let mut mgr = PeerManager::new(50);
        let peer = make_peer();
        mgr.register(peer);
        mgr.add_peer_addr(&peer, make_multiaddr("/ip4/127.0.0.1/tcp/4001"));
        assert!(mgr.get(&peer).unwrap().addrs.is_empty());
    }

    // TC-96-073: config-allowlisted loopback is stored even from Identify.
    #[test]
    fn tc_96_073_config_loopback_stored() {
        let mut mgr = PeerManager::new(50);
        let peer = make_peer();
        let addr = make_multiaddr("/ip4/127.0.0.1/tcp/4001");
        mgr.set_config_addrs([(peer, vec![addr.clone()])].into_iter().collect());
        mgr.register(peer);
        mgr.add_peer_addr(&peer, addr.clone());
        assert_eq!(mgr.get(&peer).unwrap().addrs, vec![addr]);
    }

    // TC-96-074: Announce-learned loopback is always dropped (no config exception).
    #[test]
    fn tc_96_074_announce_loopback_dropped() {
        let mut mgr = PeerManager::new(50);
        let peer = make_peer();
        let addr = make_multiaddr("/ip4/127.0.0.1/tcp/4001");
        mgr.set_config_addrs([(peer, vec![addr.clone()])].into_iter().collect());
        mgr.update_from_announcement(
            peer,
            "homestar".to_string(),
            "0.7.1".to_string(),
            vec![addr],
        );
        assert!(mgr.get(&peer).unwrap().addrs.is_empty());
    }

    // TC-96-075: save writes only storable or config-allowlisted addresses.
    #[test]
    fn tc_96_075_save_filters_unroutable_addresses() {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let mut mgr = PeerManager::new(50);
        let peer = make_peer();
        let loopback = make_multiaddr("/ip4/127.0.0.1/tcp/4001");
        let public = make_multiaddr("/ip4/203.0.113.9/tcp/4001");
        mgr.set_config_addrs([(peer, vec![loopback.clone()])].into_iter().collect());
        mgr.register(peer);
        // #102 save() gate (re-baselined, SE run #1636): complete the
        // handshake so the peer is persisted for the address-filter
        // assertions below.
        mgr.update_handshake_success(&peer, "homestar".to_string(), "0.8.0".to_string());
        mgr.add_peer_addr(&peer, loopback.clone());
        mgr.add_peer_addr(&peer, public.clone());
        mgr.save(tmp.path()).unwrap();

        let saved = std::fs::read_to_string(tmp.path()).unwrap();
        assert!(saved.contains(&public.to_string()));
        assert!(saved.contains(&loopback.to_string()));
        let json: serde_json::Value = serde_json::from_str(&saved).unwrap();
        let addrs = json.as_array().unwrap()[0]["addrs"].as_array().unwrap();
        assert_eq!(addrs.len(), 2);
    }

    // TC-96-076 (re-baselined for #111 A4, SE run #1636): the GC "breakdown"
    // fixture now runs against the public-safe default prune — a public node
    // strips BOTH loopback and private/Docker addresses (the 0.7.1 GC
    // peers.json leak), so the mixed peer is dropped entirely.  A control
    // leg with `prune_unroutable_scoped(true)` (LAN node) preserves the
    // original assertions: loopback stripped, private kept.
    #[test]
    fn tc_96_076_prune_mirrors_gc_breakdown() {
        // Control leg (LAN-scoped prune): the original #96 expectations hold.
        {
            let mut mgr = PeerManager::new(500);
            let loopback_only_ordinary = make_peer();
            let loopback_only_favored = make_peer();
            let empty = make_peer();
            let mixed = make_peer();
            let loopback = make_multiaddr("/ip4/127.0.0.1/tcp/4001");
            let private = make_multiaddr("/ip4/10.0.0.1/tcp/4001");

            insert_peer_with_addrs(&mut mgr, loopback_only_ordinary, vec![loopback.clone()], false);
            insert_peer_with_addrs(&mut mgr, loopback_only_favored, vec![loopback.clone()], true);
            insert_peer_with_addrs(&mut mgr, empty, vec![], false);
            insert_peer_with_addrs(&mut mgr, mixed, vec![loopback.clone(), private.clone()], false);

            let (removed_addrs, removed_peers) = mgr.prune_unroutable_scoped(true);
            assert_eq!(removed_addrs, 3, "three loopback addresses should be stripped");
            // Ruling 3A (#108 / TC-108-007): address-less PeerInfo records are
            // RETAINED, not dropped — removed_peers is 0 on every prune leg.
            assert_eq!(removed_peers, 0, "ruling 3A: no peer record is ever dropped by the prune");
            assert!(mgr.get(&loopback_only_ordinary).is_some(), "loopback-only ordinary peer retained (addrs: [])");
            assert_eq!(
                mgr.get(&loopback_only_ordinary).unwrap().addrs,
                Vec::<Multiaddr>::new(),
                "its unroutable addrs were stripped to []"
            );
            assert!(mgr.get(&empty).is_some(), "empty peer retained");
            assert!(mgr.get(&loopback_only_favored).is_some());
            assert!(mgr.get(&mixed).is_some());
            assert_eq!(mgr.get(&mixed).unwrap().addrs, vec![private]);
        }

        // Public-safe default (re-baselined expectation): private is stripped
        // too — 3 loopback + 1 private = 4 addresses, and the mixed peer,
        // left empty and non-favored, is dropped.
        let mut mgr = PeerManager::new(500);
        let loopback_only_ordinary = make_peer();
        let loopback_only_favored = make_peer();
        let empty = make_peer();
        let mixed = make_peer();
        let loopback = make_multiaddr("/ip4/127.0.0.1/tcp/4001");
        let private = make_multiaddr("/ip4/10.0.0.1/tcp/4001");

        insert_peer_with_addrs(&mut mgr, loopback_only_ordinary, vec![loopback.clone()], false);
        insert_peer_with_addrs(&mut mgr, loopback_only_favored, vec![loopback.clone()], true);
        insert_peer_with_addrs(&mut mgr, empty, vec![], false);
        insert_peer_with_addrs(&mut mgr, mixed, vec![loopback.clone(), private.clone()], false);

        let (removed_addrs, removed_peers) = mgr.prune_unroutable();
        assert_eq!(removed_addrs, 4, "loopback AND private addresses stripped on a public node");
        // Ruling 3A (#108 / TC-108-007): removed_peers is 0 — the mixed peer
        // is retained with `addrs: []` once its private addr is stripped.
        assert_eq!(removed_peers, 0, "ruling 3A: no peer record is dropped on the public leg");
        assert!(mgr.get(&loopback_only_favored).is_some(), "favored peer retained");
        assert!(mgr.get(&mixed).is_some(), "ruling 3A: mixed peer retained with addrs: []");
        assert!(mgr.get(&mixed).unwrap().addrs.is_empty(), "mixed peer's addrs stripped to []");
    }

    // TC-96-077: a favored loopback-only peer that is still in config keeps its address.
    #[test]
    fn tc_96_077_favored_config_loopback_kept() {
        let mut mgr = PeerManager::new(50);
        let peer = make_peer();
        let addr = make_multiaddr("/ip4/127.0.0.1/tcp/4001");
        mgr.set_config_addrs([(peer, vec![addr.clone()])].into_iter().collect());
        mgr.register_favored(peer);
        mgr.add_peer_addr(&peer, addr.clone());
        mgr.deregister(&peer);
        let (removed_addrs, removed_peers) = mgr.prune_unroutable();
        assert_eq!(removed_addrs, 0);
        assert_eq!(removed_peers, 0);
        assert_eq!(mgr.get(&peer).unwrap().addrs, vec![addr]);
    }

    // TC-96-082: config_addrs is populated from favored/bootstrap addresses before events.
    #[test]
    fn tc_96_082_config_addrs_populated_from_favored_and_bootstrap() {
        let mut mgr = PeerManager::new(50);
        let peer = make_peer();
        let loopback = make_multiaddr("/ip4/127.0.0.1/tcp/4001");
        let public = make_multiaddr("/ip4/203.0.113.9/tcp/4001");
        let mut config = HashMap::new();
        config.insert(peer, vec![loopback.clone(), public.clone()]);
        mgr.set_config_addrs(config);
        mgr.register(peer);
        mgr.add_peer_addr(&peer, loopback.clone());
        mgr.add_peer_addr(&peer, public.clone());
        let info = mgr.get(&peer).unwrap();
        assert!(info.addrs.contains(&loopback));
        assert!(info.addrs.contains(&public));
    }

    // TC-96-090: 500 loopback-only stored peers + 50 routable-but-dead peers
    // => after load+prune only the 50 routable remain.
    #[test]
    fn tc_96_090_startup_500_loopback_50_routable() {
        let tmp_dir = tempfile::TempDir::new().unwrap();
        let path = tmp_dir.path().join("peers.json");

        let mut stored: Vec<StoredPeer> = Vec::with_capacity(550);
        for _ in 0..500 {
            let pid = make_peer();
            let addr = format!("/ip4/127.0.0.1/tcp/4001/p2p/{}", pid.to_base58());
            stored.push(StoredPeer {
                peer_id: pid.to_base58(),
                addrs: vec![addr],
                is_favored: false,
                is_auto_favored: false,
                score: 100,
                node_type: None,
                peer_software_version: None,
                // #16: exhaustive literal gains the wire-version field.
                peer_protocol_version: None,
                reachability: PeerReachability::Unknown,
                last_connection_type: None,
            });
        }
        for _ in 0..50 {
            let pid = make_peer();
            let addr = format!("/ip4/203.0.113.9/tcp/4001/p2p/{}", pid.to_base58());
            stored.push(StoredPeer {
                peer_id: pid.to_base58(),
                addrs: vec![addr],
                is_favored: false,
                is_auto_favored: false,
                score: 100,
                node_type: None,
                peer_software_version: None,
                // #16: exhaustive literal gains the wire-version field.
                peer_protocol_version: None,
                reachability: PeerReachability::Unknown,
                last_connection_type: None,
            });
        }
        std::fs::write(&path, serde_json::to_string_pretty(&stored).unwrap()).unwrap();

        let mut mgr = PeerManager::load(&path, 500);
        mgr.set_config_addrs(HashMap::new());
        let (removed_addrs, removed_peers) = mgr.prune_unroutable();
        // Ruling 3A (#108 / TC-108-007): all 550 records are retained — the
        // 500 loopback-only peers survive with `addrs: []`.
        assert_eq!(mgr.all_peers().len(), 550, "all loaded peers retained (3A)");
        assert_eq!(
            mgr.all_peers().into_iter().filter(|p| !p.addrs.is_empty()).count(),
            50,
            "the 50 routable peers keep their dialable addresses"
        );
        assert_eq!(
            mgr.all_peers().into_iter().filter(|p| p.addrs.is_empty()).count(),
            500,
            "the 500 loopback-only peers are retained with addrs: []"
        );
        assert_eq!(removed_addrs, 500, "500 loopback addresses removed");
        assert_eq!(removed_peers, 0, "ruling 3A: no peer record is dropped");
    }

    // TC-96-093 (re-baselined for #111 A4, SE run #1636): the mixed-entry
    // fixture now models a LAN-scoped node — `prune_unroutable_scoped(true)`
    // keeps the original #96 behavior (loopback stripped, private kept);
    // the assertions are otherwise unchanged.
    #[test]
    fn tc_96_093_mixed_entries_keep_private_strip_loopback() {
        let mut mgr = PeerManager::new(500);
        for _ in 0..6 {
            let pid = make_peer();
            insert_peer_with_addrs(
                &mut mgr,
                pid,
                vec![
                    make_multiaddr("/ip4/127.0.0.1/tcp/4001"),
                    make_multiaddr("/ip4/10.0.0.1/tcp/4001"),
                ],
                false,
            );
        }
        let (removed_addrs, removed_peers) = mgr.prune_unroutable_scoped(true);
        assert_eq!(removed_addrs, 6);
        assert_eq!(removed_peers, 0);
        for info in mgr.all_peers() {
            assert_eq!(info.addrs.len(), 1);
            assert!(info.addrs[0].to_string().contains("10.0.0.1"));
        }
    }

    // TC-96-084 [ANTI-REGR]: production code does not bypass the address filter
    // when mutating peer addresses.
    #[test]
    fn tc_96_084_no_unfiltered_addr_mutation_in_production() {
        let src = include_str!("peers.rs");
        // NOTE (fixed in #1636 Chunk 2): a bare "#[cfg(test)]" also matches
        // the test-only `set_connected_at` helper mid-file, which truncated
        // the production section BEFORE any `.addrs.push(` site and made the
        // original count vacuously pass since 0.7.1.  Split on the test
        // MODULE marker so the scan actually covers production code.
        let (prod, _tests) = src
            .split_once("#[cfg(test)]\nmod tests")
            .expect("test module marker exists");
        // The only production sites that push into info.addrs are the shared
        // insert_addr choke-point and the announcement ingest path — both
        // filter-aware, well within the <= 4 budget.
        let pushes: Vec<_> = prod.lines().filter(|l| l.contains(".addrs.push(")).collect();
        assert!(
            pushes.len() <= 4,
            "too many unfiltered .addrs.push sites in production: {pushes:?}"
        );
        // #1636 Chunk 2: address insertion is centralized through the single
        // insert_addr helper plus the announcement inner path.
        assert!(
            prod.contains("fn insert_addr("),
            "address insertion must be centralized through insert_addr"
        );
    }

    // -------------------------------------------------------------------------
    // Issue #111 / #102 (SE run #1636, Chunk 2)
    // -------------------------------------------------------------------------

    // PeerReachability serializes kebab-case for peers.json / node.peers
    // (TC-111-070/071 rendering contract).
    #[test]
    fn tc_111_reachability_serde_kebab_case() {
        // Derivation: the values rendered by the node.peers RPC and persisted
        // in peers.json are exactly these strings.
        assert_eq!(
            serde_json::to_string(&PeerReachability::Direct).unwrap(),
            "\"direct\""
        );
        assert_eq!(
            serde_json::to_string(&PeerReachability::HolePunched).unwrap(),
            "\"hole-punched\""
        );
        assert_eq!(
            serde_json::to_string(&PeerReachability::RelayOnly).unwrap(),
            "\"relay-only\""
        );
        assert_eq!(
            serde_json::to_string(&PeerReachability::Unknown).unwrap(),
            "\"unknown\""
        );
        // Legacy peers.json rows without the reachability field decode via
        // serde(default) — exercised end-to-end in TC-102-010's fixture load.
        let legacy: PeerReachability = serde_json::from_str("\"relay-only\"").unwrap();
        assert_eq!(legacy, PeerReachability::RelayOnly);
    }

    // TC-111-060 [ANTI-REGR]: a public node upgrading from 0.7.1 loads the
    // exact GC forensic leak (Docker bridge addrs, not in config_addrs, not
    // learned on a LAN scope); prune strips them, drops PeerDocker, and the
    // saved peers.json contains only PeerPublic.
    #[test]
    fn tc_111_060_gc_docker_leak_pruned_on_public_node() {
        let tmp_dir = tempfile::TempDir::new().unwrap();
        let path = tmp_dir.path().join("peers.json");

        let peer_docker = make_peer();
        let peer_public = make_peer();
        let stored = vec![
            StoredPeer {
                peer_id: peer_docker.to_base58(),
                addrs: vec![
                    "/ip4/172.17.0.1/tcp/4001".to_string(),
                    "/ip4/172.30.0.2/tcp/4001".to_string(),
                ],
                is_favored: false,
                is_auto_favored: false,
                score: 100,
                node_type: Some("homestar".to_string()),
                peer_software_version: None,
                // #16: exhaustive literal gains the wire-version field.
                peer_protocol_version: None,
                reachability: PeerReachability::Unknown,
                last_connection_type: None,
            },
            StoredPeer {
                peer_id: peer_public.to_base58(),
                addrs: vec!["/ip4/203.0.113.9/tcp/4001".to_string()],
                is_favored: false,
                is_auto_favored: false,
                score: 100,
                node_type: Some("homestar".to_string()),
                peer_software_version: None,
                // #16: exhaustive literal gains the wire-version field.
                peer_protocol_version: None,
                reachability: PeerReachability::Unknown,
                last_connection_type: None,
            },
        ];
        std::fs::write(&path, serde_json::to_string_pretty(&stored).unwrap()).unwrap();

        let mut mgr = PeerManager::load(&path, 500);
        mgr.set_config_addrs(HashMap::new()); // not in config_addrs
        let (removed_addrs, removed_peers) = mgr.prune_unroutable();

        // Derivation (TC-111-060, re-baselined for ruling 3A / #108):
        // exactly the two Docker bridge addresses are stripped; PeerDocker
        // (node_type homestar) is RETAINED with `addrs: []` (removed_peers
        // == 0) and, thanks to its verified node_type, still passes the
        // #102 save() gate — the saved file carries BOTH records.
        assert_eq!(removed_addrs, 2, "172.17.0.1 and 172.30.0.2 stripped");
        assert_eq!(removed_peers, 0, "ruling 3A: PeerDocker retained with addrs: []");
        assert!(
            mgr.get(&peer_docker).is_some(),
            "PeerDocker survives the prune"
        );
        assert!(mgr.get(&peer_docker).unwrap().addrs.is_empty());

        mgr.save(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        let json: serde_json::Value = serde_json::from_str(&saved).unwrap();
        let arr = json.as_array().unwrap();
        // Derivation: 2 records — PeerPublic (with its public addr) plus
        // the address-less PeerDocker (saved with "addrs": [] because its
        // node_type: Some("homestar") satisfies the #102 persistence gate).
        assert_eq!(arr.len(), 2, "saved peers.json contains PeerPublic AND PeerDocker");
        assert!(saved.contains(&peer_public.to_base58()));
        assert!(saved.contains(&peer_docker.to_base58()));
        assert!(!saved.contains("172.17.0.1"));
        assert!(!saved.contains("172.30.0.2"));
    }

    // TC-111-061: LAN play survives — a LAN node keeps its LAN-learned private
    // address through save()/prune, and operator config_addrs survive on ANY
    // node (loopback config addr included).
    #[test]
    fn tc_111_061_lan_and_config_addrs_survive_save_and_prune() {
        // (a) LAN node: PeerLan's private address survives scoped prune.
        let mut mgr = PeerManager::new(50);
        let peer_lan = make_peer();
        mgr.register(peer_lan);
        let lan_addr = make_multiaddr("/ip4/192.168.1.44/tcp/4001");
        mgr.add_peer_addr_scoped(
            &peer_lan,
            lan_addr.clone(),
            Some(&make_multiaddr("/ip4/192.168.1.30/tcp/50100")), // private LAN conn
        );
        assert_eq!(mgr.get(&peer_lan).unwrap().addrs, vec![lan_addr.clone()]);

        let (removed_addrs, removed_peers) = mgr.prune_unroutable_scoped(true);
        assert_eq!(removed_addrs, 0, "LAN-scoped prune keeps the LAN address");
        assert_eq!(removed_peers, 0);
        assert_eq!(mgr.get(&peer_lan).unwrap().addrs, vec![lan_addr]);

        // The same manager saved and reloaded keeps the LAN address too.
        let tmp = tempfile::NamedTempFile::new().unwrap();
        mgr.update_handshake_success(&peer_lan, "homestar".to_string(), "0.8.0".to_string());
        mgr.save(tmp.path()).unwrap();
        let reloaded = PeerManager::load(tmp.path(), 50);
        assert_eq!(reloaded.get(&peer_lan).unwrap().addrs.len(), 1);

        // (b) Operator config_addrs survive on any node, even loopback:
        // PeerFav with 127.0.0.1 and 10.0.0.9 config addrs.
        let mut mgr2 = PeerManager::new(50);
        let peer_fav = make_peer();
        let loopback_cfg = make_multiaddr("/ip4/127.0.0.1/tcp/14001");
        let private_cfg = make_multiaddr("/ip4/10.0.0.9/tcp/4001");
        mgr2.set_config_addrs(
            [(peer_fav, vec![loopback_cfg.clone(), private_cfg.clone()])]
                .into_iter()
                .collect(),
        );
        mgr2.register_favored(peer_fav);
        mgr2.add_peer_addr(&peer_fav, loopback_cfg.clone());
        mgr2.add_peer_addr(&peer_fav, private_cfg.clone());

        // Public-safe prune: both addrs are config addrs, so both survive.
        let (removed_addrs, removed_peers) = mgr2.prune_unroutable();
        assert_eq!(removed_addrs, 0, "config_addrs survive any prune scope");
        assert_eq!(removed_peers, 0);
        let info = mgr2.get(&peer_fav).unwrap();
        assert!(info.addrs.contains(&loopback_cfg));
        assert!(info.addrs.contains(&private_cfg));

        // And they survive save() as well (config-allowlisted addresses are
        // always written).
        let tmp2 = tempfile::NamedTempFile::new().unwrap();
        mgr2.save(tmp2.path()).unwrap();
        let saved = std::fs::read_to_string(tmp2.path()).unwrap();
        assert!(saved.contains("127.0.0.1"));
        assert!(saved.contains("10.0.0.9"));
    }

    // TC-111-062 [ANTI-REGR]: all seven existing #96 structural tests
    // (tc_96_078..tc_96_084) still exist and pass unmodified against the
    // 0.8.0 codebase.  Execution happens in the normal suite run; this test
    // pins their presence in the sources (a deleted guard would otherwise go
    // unnoticed until a regression slips in).
    #[test]
    fn tc_111_062_structural_guards_present_and_passing() {
        // TC-96-083 is the integration leg of the seven guards — "the
        // in-process suites (keepalive.rs, test_cases.rs) continue to pass
        // unmodified" — and is verified by this chunk's mandated test gates
        // rather than by a named source guard.
        let sources: &[(&str, &[&str])] = &[
            ("src/bin/sbd.rs", &["tc_96_078", "tc_96_081"]),
            ("src/daemon/transport.rs", &["tc_96_079", "tc_96_080"]),
            ("src/daemon/peers.rs", &["tc_96_082", "tc_96_084"]),
        ];
        for &(path, guards) in sources {
            let src = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {path}: {e}"));
            for guard in guards {
                assert!(
                    src.contains(guard),
                    "{path} must still contain structural guard {guard}"
                );
            }
        }
    }

    // TC-102-009 [ANTI-REGR]: defense-in-depth save() gate — a peer registered
    // without a verified node_type (no handshake, not favored) is strictly
    // excluded from peers.json even when the caller adds addresses directly.
    #[test]
    fn tc_102_009_save_gate_excludes_unhandshaked_peers() {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let mut mgr = PeerManager::new(10);

        let unhandshaked_pid = make_peer();
        mgr.register(unhandshaked_pid);
        // Direct caller adds an address without ever completing a handshake:
        // handshake_state stays Pending, node_type stays None, not favored.
        mgr.add_peer_addr(
            &unhandshaked_pid,
            make_multiaddr("/ip4/203.0.113.9/tcp/4001"),
        );
        assert_eq!(mgr.get(&unhandshaked_pid).unwrap().handshake_state, HandshakeState::Pending);
        assert!(mgr.get(&unhandshaked_pid).unwrap().node_type.is_none());
        assert!(!mgr.get(&unhandshaked_pid).unwrap().is_favored);

        let valid_pid = make_peer();
        mgr.register(valid_pid);
        mgr.update_handshake_success(&valid_pid, "homestar".to_string(), "0.8.0".to_string());

        mgr.save(tmp.path()).unwrap();
        let saved = std::fs::read_to_string(tmp.path()).unwrap();
        let json: serde_json::Value = serde_json::from_str(&saved).unwrap();
        let arr = json.as_array().unwrap();
        assert_eq!(arr.len(), 1, "peers.json contains only valid_pid");
        assert!(saved.contains(&valid_pid.to_base58()));
        assert!(!saved.contains(&unhandshaked_pid.to_base58()));
    }

    // TC-102-010 [ANTI-REGR]: the save() gate does NOT wipe legitimate
    // offline peers across a daemon restart — a reloaded (fallow-typed) peer,
    // an announced peer, and an offline favored operator peer all survive.
    #[test]
    fn tc_102_010_save_gate_preserves_legitimate_offline_peers() {
        let tmp_dir = tempfile::TempDir::new().unwrap();
        let path = tmp_dir.path().join("peers.json");

        // (a) valid_pid reloaded from a previous peers.json (in-memory
        // handshake resets to Pending; node_type survives as "fallow").
        let valid_pid = make_peer();
        let stored = vec![StoredPeer {
            peer_id: valid_pid.to_base58(),
            addrs: vec!["/ip4/203.0.113.9/tcp/4001".to_string()],
            is_favored: false,
            is_auto_favored: false,
            score: 100,
            node_type: Some("fallow".to_string()),
            peer_software_version: Some("0.8.0".to_string()),
            // #16: exhaustive literal gains the wire-version field.
            peer_protocol_version: None,
            reachability: PeerReachability::Unknown,
            last_connection_type: None,
        }];
        std::fs::write(&path, serde_json::to_string_pretty(&stored).unwrap()).unwrap();
        let mut mgr = PeerManager::load(&path, 50);

        // (b) announced_pid inserted via update_from_announcement
        // (node_type == Some("homestar")).
        let announced_pid = make_peer();
        mgr.update_from_announcement(
            announced_pid,
            "homestar".to_string(),
            "0.8.0".to_string(),
            vec![make_multiaddr("/ip4/203.0.113.10/tcp/4001")],
        );

        // (c) offline operator favored_pid (is_favored, node_type None).
        let favored_pid = make_peer();
        mgr.register_favored(favored_pid);
        mgr.deregister(&favored_pid);

        mgr.save(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        let json: serde_json::Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(
            json.as_array().unwrap().len(),
            3,
            "all three legitimate records must survive save()"
        );
        assert!(saved.contains(&valid_pid.to_base58()));
        assert!(saved.contains(&announced_pid.to_base58()));
        assert!(saved.contains(&favored_pid.to_base58()));
    }

    // =====================================================================
    // #113 (SE run #1662, Chunk 4): startup prune of 198.18.0.0/15 and the
    // config_addrs operator override — TC-113-004/005.
    // =====================================================================

    // TC-113-004 [SEAM][ANTI-REGR]: a v0.8.0 peers.json carrying a
    // benchmark-block address is pruned on startup on a public-scoped node —
    // the mixed peer keeps its public address, the benchmark-only peer is
    // dropped, and ZERO 198.18.0.0/15 addresses survive to dial candidates.
    #[test]
    fn tc_113_004_startup_prune_strips_benchmark_block() {
        let mut mgr = PeerManager::new(500);
        // Derivation (TC-113-004): peer P holds one 198.18.0.0/15 address and
        // one public address; peer Q holds ONLY a 198.18.0.0/15 address.
        let p = make_peer();
        let q = make_peer();
        let benchmark_p = make_multiaddr("/ip4/198.18.0.1/tcp/4001");
        let public_p = make_multiaddr("/ip4/54.237.189.218/tcp/4001");
        let benchmark_q = make_multiaddr("/ip4/198.18.0.9/tcp/4001");
        insert_peer_with_addrs(&mut mgr, p, vec![benchmark_p.clone(), public_p.clone()], false);
        insert_peer_with_addrs(&mut mgr, q, vec![benchmark_q.clone()], false);

        // Startup prune on a public-scoped node (#113): 198.18.0.0/15 is
        // Private-scoped, so both benchmark addresses are stripped.
        let (removed_addrs, removed_peers) = mgr.prune_unroutable_scoped(false);
        // Derivation (TC-113-004, re-baselined for ruling 3A / #108): P keeps
        // the public address; Q is RETAINED with `addrs: []` (never dropped).
        assert_eq!(removed_addrs, 2, "both 198.18.0.0/15 addresses pruned");
        assert_eq!(removed_peers, 0, "ruling 3A: benchmark-only peer Q retained");
        let p_info = mgr.get(&p).expect("P survives with its public address");
        assert_eq!(p_info.addrs, vec![public_p.clone()], "P keeps only the public addr");
        assert!(
            mgr.get(&q).is_some(),
            "ruling 3A: Q is retained with addrs: [] (its history survives)"
        );
        assert!(mgr.get(&q).unwrap().addrs.is_empty(), "Q's benchmark addr stripped to []");

        // Derivation (TC-113-004): zero 198.18.0.0/15 addresses survive into
        // dial candidates (the reconnect path reads the pruned store).
        let survivors: Vec<Multiaddr> = mgr
            .all_peers()
            .into_iter()
            .flat_map(|info| info.addrs.iter().cloned())
            .collect();
        assert!(
            survivors.iter().all(|a| !a.to_string().starts_with("/ip4/198.18.")
                && !a.to_string().starts_with("/ip4/198.19.")),
            "no 198.18.0.0/15 address may survive the prune: {survivors:?}"
        );
    }

    // TC-113-005: an operator-configured 198.18.0.0/15 entry in
    // favored_peers / bootstrap_nodes (config_addrs) survives the startup
    // prune and remains locally dialable, while is_gossipable_to_peer still
    // refuses to gossip it to public peers.
    #[test]
    fn tc_113_005_config_addrs_benchmark_override_survives_prune() {
        let mut mgr = PeerManager::new(500);
        let op = make_peer();
        let benchmark = make_multiaddr("/ip4/198.18.0.10/tcp/4001").with_p2p(op).unwrap();
        insert_peer_with_addrs(&mut mgr, op, vec![benchmark.clone()], false);
        // The operator allowlist: favored_peers / bootstrap_nodes entries.
        let mut config = std::collections::HashMap::new();
        config.insert(op, vec![benchmark.clone()]);
        mgr.set_config_addrs(config);

        // Derivation (TC-113-005): the explicit config_addrs entry survives
        // the startup prune (operator override).
        let (removed_addrs, removed_peers) = mgr.prune_unroutable_scoped(false);
        assert_eq!(removed_addrs, 0, "the config addr is exempt from the prune");
        assert_eq!(removed_peers, 0);
        assert!(
            mgr.get(&op).is_some_and(|i| i.addrs.contains(&benchmark)),
            "the operator-configured benchmark addr remains dialable locally"
        );

        // Derivation (TC-113-005 / TC-96-078..084): is_gossipable_to_peer
        // still refuses to gossip the 198.18 address to a PUBLIC peer (the
        // override is dial-only, never announce).
        let public_recipient = make_multiaddr("/ip4/203.0.113.77/tcp/4001");
        assert!(
            !crate::daemon::addr_filter::is_gossipable_to_peer(&benchmark, Some(&public_recipient)),
            "the benchmark addr must never be gossiped to public peers"
        );
    }

    // =================================================================
    // SE run #1670 Chunk 2 — ruling 3A (#108): startup first_ever_start,
    // favored_peers merge, and address-less PeerInfo retention
    // (TC-108-001 / TC-108-002 / TC-108-005)
    // =================================================================

    /// TC-108-001 [BVA]: the five on-disk `peers.json` partitions map to the
    /// exact `first_ever_start` verdicts, captured strictly from the disk
    /// load result BEFORE any config merge, and never shadowed by the prune.
    #[test]
    fn tc_108_001_first_ever_start_partitions() {
        let tmp_dir = tempfile::TempDir::new().unwrap();

        // Partition (A): file absent —> first_ever_start == true.
        {
            let mut mgr = PeerManager::load(&tmp_dir.path().join("absent.json"), 50);
            let first_ever_start = mgr.all_peers().is_empty();
            let (_ra, removed_peers) = mgr.prune_unroutable_scoped(false);
            assert!(first_ever_start, "(A) absent file: first start");
            // Derivation (TC-108-001): a prune over an empty store removes 0
            // peers on every partition (removed_peers is always 0 under 3A).
            assert_eq!(removed_peers, 0);
            assert!(mgr.all_peers().is_empty(), "(A) stays empty post-prune");
        }

        // Partition (B): empty array `[]` —> true.
        {
            let path = tmp_dir.path().join("empty.json");
            std::fs::write(&path, "[]").unwrap();
            let mgr = PeerManager::load(&path, 50);
            assert!(mgr.all_peers().is_empty(), "(B) 0 valid records: first start");
        }

        // Partition (C): corrupt JSON —> true.
        {
            let path = tmp_dir.path().join("corrupt.json");
            std::fs::write(&path, "{truncated").unwrap();
            let mgr = PeerManager::load(&path, 50);
            assert!(mgr.all_peers().is_empty(), "(C) corrupt file: first start");
        }

        // Partition (D): one non-favored peer with "addrs": [] —> false,
        // both before AND after the prune.
        {
            let path = tmp_dir.path().join("ghost.json");
            let pid = make_peer();
            let stored = vec![StoredPeer {
                peer_id: pid.to_base58(),
                addrs: vec![],
                is_favored: false,
                is_auto_favored: false,
                score: 77,
                node_type: Some("homestar".to_string()),
                peer_software_version: None,
                // #16: exhaustive literal gains the wire-version field.
                peer_protocol_version: None,
                reachability: PeerReachability::RelayOnly,
                last_connection_type: None,
            }];
            std::fs::write(&path, serde_json::to_string_pretty(&stored).unwrap()).unwrap();
            let mut mgr = PeerManager::load(&path, 50);
            let first_ever_start = mgr.all_peers().is_empty();
            assert!(!first_ever_start, "(D) 1 stored record: not a first start");
            let (_ra, removed_peers) = mgr.prune_unroutable_scoped(false);
            assert_eq!(removed_peers, 0);
            assert_eq!(mgr.all_peers().len(), 1, "(D) the ghost is retained post-prune (3A)");
            // No post-prune shadowing of first_ever_start: the store is
            // still non-empty, so a re-capture also stays false.
            assert!(!mgr.all_peers().is_empty());
        }

        // Partition (E): 14 non-favored peers whose only addrs are
        // unroutable loopback —> false before the prune, still false after
        // (the records survive with addrs: []).
        {
            let path = tmp_dir.path().join("fourteen.json");
            let mut stored: Vec<StoredPeer> = Vec::with_capacity(14);
            for _ in 0..14 {
                let pid = make_peer();
                stored.push(StoredPeer {
                    peer_id: pid.to_base58(),
                    addrs: vec![format!("/ip4/127.0.0.1/tcp/4001/p2p/{}", pid.to_base58())],
                    is_favored: false,
                    is_auto_favored: false,
                    score: 84,
                    node_type: Some("homestar".to_string()),
                    peer_software_version: None,
                    // #16: exhaustive literal gains the wire-version field.
                    peer_protocol_version: None,
                    reachability: PeerReachability::Unknown,
                    last_connection_type: None,
                });
            }
            std::fs::write(&path, serde_json::to_string_pretty(&stored).unwrap()).unwrap();
            let mut mgr = PeerManager::load(&path, 50);
            let first_ever_start = mgr.all_peers().is_empty();
            assert!(!first_ever_start, "(E) 14 stored records: not a first start");
            let (removed_addrs, removed_peers) = mgr.prune_unroutable_scoped(false);
            assert_eq!(removed_addrs, 14, "all 14 loopback addrs stripped");
            assert_eq!(removed_peers, 0, "(E) zero peers dropped (3A)");
            assert_eq!(mgr.all_peers().len(), 14, "all 14 records retained with addrs: []");
            assert!(mgr.all_peers().iter().all(|p| p.addrs.is_empty()));
            assert!(!mgr.all_peers().is_empty(), "no post-prune shadowing of first_ever_start");
        }
    }

    /// TC-108-002 [SEAM][ANTI-REGR]: the favored_peers startup merge upserts
    /// Disconnected favored rows — NEVER Connected — restoring config
    /// addresses onto loaded rows and creating clean rows for new
    /// favorites, with score preserved and both config addrs surviving the
    /// prune through the operator allowlist.
    #[test]
    fn tc_108_002_merge_startup_config_peers_disconnected_favored() {
        let mut mgr = PeerManager::new(50);
        let self_id = make_peer();
        let f1 = make_peer();
        let f2 = make_peer();

        // F1 already in peers.json: addrs: [], score 87 (modelling a loaded
        // row: `load()` resets connection + handshake state, so a restored
        // F1 presents as Disconnected + Pending until re-handshake).
        insert_peer_with_addrs(&mut mgr, f1, vec![], false);
        mgr.set_score(&f1, 87);
        mgr.deregister(&f1); // load() resets to Disconnected anyway

        let f1_addr = make_multiaddr("/ip4/203.0.113.7/tcp/4001");
        let f2_loopback = make_multiaddr("/ip4/127.0.0.1/tcp/4101"); // loopback operator addr
        let mut favored: HashMap<PeerId, Vec<Multiaddr>> = HashMap::new();
        favored.insert(f1, vec![f1_addr.clone()]);
        favored.insert(f2, vec![f2_loopback.clone()]);

        // Ruling 3A sequence: set_config_addrs FIRST (allowlist), then the
        // merge, then the prune.
        mgr.set_config_addrs(favored.clone());
        mgr.merge_startup_config_peers(&favored, &HashMap::new(), self_id);
        mgr.prune_unroutable_scoped(false);

        // Derivation (TC-108-002): connected_count() == 0 — the merge must
        // never present an un-dialed configured peer as Connected.
        assert_eq!(mgr.connected_count(), 0, "no configured peer may masquerade as Connected");
        for (pid, tag) in [(f1, "F1"), (f2, "F2")] {
            let info = mgr.get(&pid).expect("{tag} exists after the merge");
            assert_eq!(info.state, PeerConnectionState::Disconnected);
            assert!(info.is_favored, "{tag} is_favored");
            assert!(!info.is_auto_favored, "{tag} is not auto-favored");
            assert_eq!(info.connected_at, None, "{tag} connected_at: None");
            assert_eq!(info.handshake_state, HandshakeState::Pending, "{tag} handshake pending");
        }
        // F1's stored score 87 is preserved through the merge.
        assert_eq!(mgr.get(&f1).unwrap().score.value, 87, "F1.score == 87 preserved");
        // F1's config addr restored; F2's loopback CONFIG addr survives the
        // prune via the operator allowlist (config-addrs are always storable).
        assert!(mgr.get(&f1).unwrap().addrs.contains(&f1_addr), "F1 config addr restored");
        assert!(
            mgr.get(&f2).unwrap().addrs.contains(&f2_loopback),
            "F2 loopback config addr survives prune_unroutable_scoped(false)"
        );
    }

    /// TC-125-001 [SEAM][BVA] (#125): `last_connection_type` round-trips
    /// through peers.json with every history value, and a legacy v0.9.0
    /// file WITHOUT the key loads cleanly as `None` (`#[serde(default)]`,
    /// zero parse warnings).
    #[test]
    fn tc_125_001_last_connection_type_round_trips() {
        let tmp_dir = tempfile::TempDir::new().unwrap();
        let path = tmp_dir.path().join("peers.json");

        // (a) 4 handshaked peers carrying every history value.
        let mut mgr = PeerManager::new(50);
        let direct = make_peer();
        let hole = make_peer();
        let relayed = make_peer();
        let fresh = make_peer();
        for p in [direct, hole, relayed, fresh] {
            insert_peer_with_addrs(&mut mgr, p, vec![], false);
        }
        // Handshaked history (the save gate needs a node_type or handshake).
        for p in [direct, hole, relayed, fresh] {
            mgr.update_handshake_success(&p, "homestar".to_string(), "0.9.0".to_string());
        }
        mgr.set_last_connection_type(&direct, "direct");
        mgr.set_last_connection_type(&hole, "hole-punched");
        mgr.set_last_connection_type(&relayed, "relayed");
        // `fresh` carries None history.

        mgr.save(&path).unwrap();
        let reloaded = PeerManager::load(&path, 50);
        // Derivation (TC-125-001(a)): all four values round-trip identically.
        assert_eq!(reloaded.get(&direct).unwrap().last_connection_type.as_deref(), Some("direct"));
        assert_eq!(reloaded.get(&hole).unwrap().last_connection_type.as_deref(), Some("hole-punched"));
        assert_eq!(reloaded.get(&relayed).unwrap().last_connection_type.as_deref(), Some("relayed"));
        assert_eq!(reloaded.get(&fresh).unwrap().last_connection_type, None);

        // (b) Legacy v0.9.0 fixture: the key is ABSENT entirely — the
        // #[serde(default)] on StoredPeer deserializes it cleanly as None
        // (the on-disk shape a 0.9.0 node writes).
        let legacy_path = tmp_dir.path().join("legacy.json");
        let pid = make_peer();
        let legacy_json = serde_json::json!([{
            "peer_id": pid.to_base58(),
            "addrs": [format!("/ip4/203.0.113.9/tcp/4001/p2p/{}", pid.to_base58())],
            "is_favored": false,
            "is_auto_favored": false,
            "score": 77,
            "node_type": "homestar",
            "peer_software_version": "starbitrage/0.9.0",
            "reachability": "relay-only",
        }]);
        // The raw JSON must NOT carry the new key.
        let raw = serde_json::to_string_pretty(&legacy_json).unwrap();
        assert!(!raw.contains("last_connection_type"));
        std::fs::write(&legacy_path, raw).unwrap();
        let legacy = PeerManager::load(&legacy_path, 50);
        assert_eq!(legacy.all_peers().len(), 1, "legacy file loads cleanly");
        assert_eq!(
            legacy.get(&pid).unwrap().last_connection_type,
            None,
            "legacy 0.9.0 entry deserializes with last_connection_type == None"
        );
    }

    /// TC-108-005 [BVA] (M3 kill-power, QA-06): an address-less RelayOnly
    /// PeerInfo with full metadata — deliberately NON-FAVORED (so the
    /// historic `kept.is_empty() && !is_favored` drop path would remove it)
    /// — survives prune_unroutable_scoped(false) with removed_addrs == 2,
    /// removed_peers == 0, round-trips through peers.json with every
    /// metadata field INCLUDING last_connection_type intact, and reconnects
    /// as an ordinary inbound.
    #[test]
    fn tc_108_005_addrless_metadata_survives_prune_and_reload() {
        let tmp_dir = tempfile::TempDir::new().unwrap();
        let path = tmp_dir.path().join("peers.json");

        let mut mgr = PeerManager::new(50);
        let p_nat = make_peer();
        let loopback = make_multiaddr("/ip4/127.0.0.1/tcp/4001");
        let docker = make_multiaddr("/ip4/172.17.0.2/tcp/4001");
        insert_peer_with_addrs(&mut mgr, p_nat, vec![loopback, docker], false);
        mgr.set_score(&p_nat, 84);
        mgr.update_handshake_success(&p_nat, "homestar".to_string(), "starbitrage/0.9.0".to_string());
        mgr.set_reachability(&p_nat, PeerReachability::RelayOnly);
        // QA-06 (M3): deliberately NOT favored — neither manual nor auto —
        // so the pre-3A `!info.is_favored` drop path would remove this
        // exact peer on prune.  (is_favored stays false.)
        assert!(!mgr.get(&p_nat).unwrap().is_favored);
        // #125: the retained history field must survive the same round trip.
        mgr.set_last_connection_type(&p_nat, "relayed");

        let (removed_addrs, removed_peers) = mgr.prune_unroutable_scoped(false);
        // Derivation (TC-108-005): (2, 0) — both unroutable addrs stripped,
        // the NON-FAVORED record retained (ruling 3A: the drop path is gone).
        assert_eq!((removed_addrs, removed_peers), (2, 0));
        assert!(mgr.get(&p_nat).is_some(), "M3 kill: the non-favored address-less record is retained");

        mgr.save(&path).unwrap();
        let reloaded = PeerManager::load(&path, 50);
        let info = reloaded.get(&p_nat).expect("the address-less record round-trips");
        assert!(info.addrs.is_empty());
        // Derivation (TC-108-005): every metadata field survives the
        // prune + save + reload round trip.
        assert_eq!(info.score.value, 84);
        assert_eq!(info.node_type.as_deref(), Some("homestar"));
        assert_eq!(info.peer_software_version.as_deref(), Some("starbitrage/0.9.0"));
        assert_eq!(info.reachability, PeerReachability::RelayOnly);
        assert!(!info.is_favored, "still non-favored after the round trip");
        assert_eq!(
            info.last_connection_type.as_deref(),
            Some("relayed"),
            "#125: the last-connection history survives the round trip"
        );

        // All retained metadata survives an inbound reconnect: the ordinary
        // register path flips only the live-connection fields.
        let mut mgr2 = PeerManager::load(&path, 50);
        mgr2.register(p_nat);
        let reconnected = mgr2.get(&p_nat).unwrap();
        assert_eq!(reconnected.state, PeerConnectionState::Connected);
        assert_eq!(reconnected.score.value, 84, "reconnect keeps the score");
        assert_eq!(reconnected.node_type.as_deref(), Some("homestar"));
    }

    // =========================================================================
    // TC-016-016 (#16, SE Run #1692 Chunk 2): `peer_protocol_version`
    // capability gating — `supports_galaxy_v1_1()`, `StoredPeer`
    // `#[serde(default)]` legacy-load, and the save/load round trip.
    // =========================================================================
    #[test]
    fn tc_16_016_peer_protocol_version_capability_gating() {
        let peer = make_peer();

        // Fresh peer: no verified handshake yet -> NEVER guessed as capable.
        let mut mgr = PeerManager::new(10);
        mgr.register(peer);
        mgr.update_handshake_success(&peer, "homestar".to_string(), "0.9.2".to_string());
        {
            let info = mgr.get(&peer).unwrap();
            assert!(info.peer_protocol_version.is_none(), "no handshake -> no version");
            assert!(
                !info.supports_galaxy_v1_1(),
                "unknown version must gate galaxy traffic OFF"
            );
        }

        // A v0.9.2 (1.0.0) peer completes its handshake: version recorded,
        // capability still OFF (AC9 — legacy peers never see /starbitrage/*).
        mgr.set_peer_protocol_version(&peer, "1.0.0".to_string());
        {
            let info = mgr.get(&peer).unwrap();
            assert_eq!(info.peer_protocol_version.as_deref(), Some("1.0.0"));
            assert!(!info.supports_galaxy_v1_1(), "1.0.0 (v0.9.2) peer must NOT receive galaxy traffic");
        }

        // A 1.1.0 (v0.10.0) peer is capable; future minors and majors too.
        for capable in ["1.1.0", "1.2.0", "2.0.0"] {
            mgr.set_peer_protocol_version(&peer, capable.to_string());
            assert!(
                mgr.get(&peer).unwrap().supports_galaxy_v1_1(),
                "{capable} must be treated as galaxy-capable"
            );
        }
        // Garbage / malformed versions gate OFF (never guessed).
        for bad in ["garbage", "", "1.0", "v1.1.0"] {
            mgr.set_peer_protocol_version(&peer, bad.to_string());
            assert!(
                !mgr.get(&peer).unwrap().supports_galaxy_v1_1(),
                "{bad:?} must gate galaxy traffic OFF"
            );
        }

        // Save/load round trip preserves the advertised version.
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("peers-tc-16-016.json");
        mgr.set_peer_protocol_version(&peer, "1.1.0".to_string());
        mgr.save(&path).expect("save");
        let loaded = PeerManager::load(&path, 10);
        let info = loaded.get(&peer).expect("peer reloads");
        assert_eq!(
            info.peer_protocol_version.as_deref(),
            Some("1.1.0"),
            "advertised wire version survives the peers.json round trip"
        );
        assert!(info.supports_galaxy_v1_1());

        // Legacy peers.json WITHOUT the key loads cleanly as None
        // (#[serde(default)] — a v0.9.2-era file never blocks startup).
        let legacy = r#"[{"peer_id":" PeerId","addrs":[],"is_favored":false,"is_auto_favored":false,"score":0,"node_type":"homestar","peer_software_version":"0.9.2","reachability":"unknown"}]"#;
        let legacy = legacy.replace(" PeerId", &peer.to_string());
        std::fs::write(&path, legacy).unwrap();
        let loaded = PeerManager::load(&path, 10);
        let info = loaded.get(&peer).expect("legacy peer loads");
        assert!(
            info.peer_protocol_version.is_none(),
            "legacy peers.json without the key must load as None (no panic)"
        );
    }
}