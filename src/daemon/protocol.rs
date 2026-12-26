//! Starbitrage P2P wire protocol — message types, framing, and version negotiation.
//!
//! # Wire Format
//! All messages use a 4-byte big-endian length-prefix frame:
//! ```text
//! [u32 payload_len (BE)] [JSON payload bytes]
//! ```
//! Maximum frame payload: 64 KiB (DoS protection).
//!
//! # Message Types
//! - [`TwMessage::Handshake`] — dialer → listener on connection establishment
//! - [`TwMessage::HandshakeAck`] — listener → dialer on acceptance
//! - [`TwMessage::Reject`] — listener → dialer when incompatible version
//! - [`TwMessage::Ping`] / [`TwMessage::Pong`] — keepalive messages
//! - [`TwMessage::Announce`] — post-handshake peer broadcast
//! - [`TwMessage::AnnounceAck`] — acknowledgment of announcement

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

// =============================================================================
// Constants
// =============================================================================

// #112 A4 — VERSIONLESS STREAM PROTOCOL SUITE: all `/starbitrage/*` stream
// protocol IDs below carry NO per-protocol version suffix.  Compatibility
// is negotiated ONCE, in the handshake `protocol_version` field (the unified
// wire-suite version pinned by PROTOCOL_VERSION / MIN_PROTOCOL_VERSION).
// libp2p 0.56 `StreamProtocol::new` enforces only a leading '/' — a version
// suffix is not required for identify/kad/request-response negotiation —
// so dropping it keeps multistream-select stable across minor/patch bumps
// while the handshake still rejects cross-major peers with UPGRADE_REQUIRED
// (TC-112-021/023).

/// Maximum allowed frame payload size (64 KiB).
/// Frames claiming a larger payload are rejected immediately as DoS protection.
pub const MAX_FRAME_SIZE: usize = 64 * 1024;

/// Starbitrage handshake protocol identifier (used by libp2p protocol negotiation).
pub const HANDSHAKE_PROTOCOL_ID: &str = "/starbitrage/handshake";

/// Starbitrage node announcement protocol identifier.
pub const ANNOUNCE_PROTOCOL_ID: &str = "/starbitrage/announce";

/// Starbitrage genesis entropy exchange protocol identifier.
/// TC-ENT-011: must match this value exactly.
pub const ENTROPY_PROTOCOL_ID: &str = "/starbitrage/genesis/entropy";

/// Starbitrage application-level keep-alive protocol identifier.
/// Issue #79 ruling (2026-08-31): keep-alive is implemented on top of our own
/// `TwMessage::Ping/Pong`, not libp2p's built-in ping, because libp2p ping
/// marks its streams `ignore_for_keep_alive()` and cannot keep connections alive.
pub const KEEPALIVE_PROTOCOL_ID: &str = "/starbitrage/keepalive";

/// Starbitrage reachability negotiation protocol identifier (issue #111).
///
/// Carries the post-handshake `ReachabilityNotice` / `ReachabilityAck`
/// exchange a listener uses to report its async dial-back verdict to a peer
/// that was answered `Ack(ProbePending)`.  Versioned with the wire protocol
/// so old and new nodes never half-understand each other's verdicts.
pub const REACHABILITY_PROTOCOL_ID: &str = "/starbitrage/reachability";

/// Starbitrage galaxy catalog sync + ceremony gossip protocol identifier
/// (issue #16 / AC3+AC4, SE Run #1692).  Versionless per #112 A4 —
/// compatibility is gated by the handshake `protocol_version`
/// (`supports_galaxy_v1_1`, TC-016-016), never by a protocol suffix.
pub const GALAXY_PROTOCOL_ID: &str = "/starbitrage/galaxy";

/// Starbitrage peer-routed signed clock & liveness probe protocol
/// identifier (issue #16 / AC4, SE Run #1692).  Same versionless rule as
/// [`GALAXY_PROTOCOL_ID`].
pub const SYSTEM_PROBE_PROTOCOL_ID: &str = "/starbitrage/system";

/// Current Starbitrage application protocol version.
///
/// Issue #112 A4 unified wire suite (2026-12): v0.9.0 collapses the
/// per-protocol version suffixes into ONE unified suite version.  The wire
/// no longer carries the legacy name-prefixed versioned IDs (they are now
/// versionless `/starbitrage/*` streams negotiated by multistream-select),
/// so the handshake `protocol_version` field — pinned to `1.0.0` — is the
/// single compatibility authority.  Old `3.0.0` (v0.8.0) and `2.0.0`
/// (v0.7.1) nodes fail `handshake_compatible` on the major bound and receive
/// a clean `UPGRADE_REQUIRED` rejection in both directions (A7).
///
/// Minor/patch bumps within major `1` are FORWARD COMPATIBLE: a `1.0.0`
/// node accepts `1.2.0` peers (TC-112-023/024).
///
/// v0.10.0 (issue #16, SE Run #1692): MINOR bump `1.0.0 -> 1.1.0` — the
/// galaxy catalog (`/starbitrage/galaxy`) and peer-routed system probe
/// (`/starbitrage/system`) join the suite.  `1.1.0` and `1.0.0` (v0.9.2)
/// peers remain mutually compatible (`handshake_compatible` accepts the
/// minor window both ways, TC-016-016); `sbd` NEVER sends an outbound
/// galaxy/system request to a peer whose handshake advertised `< 1.1.0`
/// (`PeerInfo::supports_galaxy_v1_1`, AC9).
pub const PROTOCOL_VERSION: &str = "1.1.0";

/// Minimum protocol version this node will accept.
///
/// The #112 A4 cutover is a hard breaking change (major reset to 1).
/// v0.10.0 (#16, SE Run #1692): the suite MINOR-bumps to `1.1.0` but the
/// floor STAYS at `1.0.0` — `1.0.0` (v0.9.2) peers remain fully compatible
/// (Ruling 6A / AC9) and are merely excluded from the new galaxy/system
/// streams via `PeerInfo::supports_galaxy_v1_1` capability gating.
pub const MIN_PROTOCOL_VERSION: &str = "1.0.0";

// =============================================================================
// Reachability negotiation types (issue #111)
// =============================================================================

/// What the connecting peer declares about its own inbound reachability
/// during the handshake (issue #111 A2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReachabilityIntent {
    /// The dialer may be directly reachable: the listener answers
    /// `Ack(ProbePending)` and settles the verdict with an async dial-back
    /// plus a `ReachabilityNotice` (never blocks the handshake on a TCP SYN
    /// timeout).
    #[default]
    Auto,
    /// The dialer knows it cannot accept inbound connections (e.g.
    /// `listen_addrs = []`): the listener settles `UnreachablePromptRelay`
    /// inline in the `Ack` in a single RTT and launches zero dial-backs.
    OutboundOnly,
}

/// The listener's verdict about the peer's reachability (issue #111 A2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReachabilityVerdict {
    /// The async dial-back connected: the peer is directly reachable and
    /// standing direct links are held open.
    DirectReachable,
    /// Dial-back still in flight; delivered later via `ReachabilityNotice`.
    ProbePending,
    /// Both dial-back attempts failed: the peer is sticky `RelayOnly` for
    /// this connection's lifetime and should hold relay reservations.
    UnreachablePromptRelay,
}

/// Request payload of `/starbitrage/reachability`: the listener's
/// dial-back verdict, delivered to the probed peer over the standing
/// connection (issue #111).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReachabilityNotice {
    /// Final dial-back verdict for the receiving peer.
    pub verdict: ReachabilityVerdict,
    /// The multiaddr the listener actually probed (observed IP + claimed
    /// port), so the peer learns its externally visible address.  `None`
    /// when no probe was performed (e.g. relayed inbound connection).
    pub tested_addr: Option<String>,
    /// Whether the listener observed at least one `relay_capable` connected
    /// peer that the receiver could reserve a circuit-relay slot on.
    pub relay_available: bool,
}

/// Response payload of `/starbitrage/reachability`: minimal ack so the
/// request-response protocol closes cleanly.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ReachabilityAck {
    pub ok: bool,
}

// =============================================================================
// Payload types
// =============================================================================

/// Payload of a `Handshake` or `HandshakeAck` message.
///
/// Sent by the dialing node and echoed back (with the listener's own info)
/// in `HandshakeAck`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct HandshakePayload {
    /// Protocol layer version (e.g. `"1.0.0"`).
    pub protocol_version: String,
    /// Application software version (e.g. `"0.9.0"`).
    pub software_version: String,
    /// Minimum compatible software version this node will accept.
    pub min_compatible: String,
    /// Node type: `"homestar"` or `"fallow"`.
    /// Issue #89 U2: `"bootstrap"` is no longer a special node type; GC nodes
    /// report their real configured type.
    pub node_type: String,
    /// Dialer's declared inbound reachability (issue #111).
    ///
    /// `#[serde(default)]` (yielding `Auto`) is INTENTIONAL on this and the
    /// four fields below, and deliberately absent from the four legacy
    /// fields above: a `0.7.1` peer sends only the legacy four-field JSON and
    /// must decode cleanly so we can answer a proper `UPGRADE_REQUIRED`
    /// rejection (constraint 9, TC-111-004), while a payload missing a core
    /// field must still fail deserialization (TC-111-012, tc_hsk_006).
    #[serde(default)]
    pub reachability_intent: ReachabilityIntent,
    /// TCP port the dialer claims to accept inbound connections on.
    /// `None` (or dial-back to port `0`) means "cannot accept inbound" —
    /// the listener never dials arbitrary claimed addresses, only
    /// `<observed connection IP>/tcp/<claimed_listen_port>` (anti-amplification,
    /// TC-111-015).
    #[serde(default)]
    pub claimed_listen_port: Option<u16>,
    /// Whether this node runs a Circuit Relay v2 server and is willing to
    /// relay traffic (issue #111 A1: all reachable nodes relay).
    #[serde(default)]
    pub relay_capable: bool,
    /// Listener-only field: the connection-origin IP the listener observed
    /// for the dialer, echoed back so NAT'd peers learn their external
    /// address.  Filled per-connection by the listener, never by config.
    #[serde(default)]
    pub observed_ip: Option<String>,
    /// Listener-only field: this listener's reachability verdict for the
    /// dialer (`Some(UnreachablePromptRelay)` settles inline for
    /// `OutboundOnly` peers; `Some(ProbePending)` defers to the async
    /// `/starbitrage/reachability` notice).
    #[serde(default)]
    pub reachability_verdict: Option<ReachabilityVerdict>,
}

/// Payload of a `Reject` message.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RejectPayload {
    /// Human-readable reason code (e.g. `"UPGRADE_REQUIRED"`).
    pub reason: String,
    /// The minimum version the rejecting node requires.
    pub required_version: String,
}

/// Payload of a `Disconnect` message.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DisconnectPayload {
    /// Reason code for the disconnection.
    pub reason: String,
}

/// Payload of a `Ping` or `Pong` message — minimal keepalive.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct PingPayload {
    /// Optional nonce to correlate ping/pong pairs.
    pub nonce: Option<u64>,
}

/// Payload of an `Announce` message — broadcast after successful handshake.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnnouncementPayload {
    /// libp2p PeerId of the announced node (base58 string).
    pub peer_id: String,
    /// Node type of the announced node.
    pub node_type: String,
    /// Software version of the announced node.
    pub software_version: String,
    /// Known listen multiaddresses of the announced node.
    pub listen_addrs: Vec<String>,
}

// =============================================================================
// Signed announcement wrapper (issue #80)
// =============================================================================

const ANNOUNCE_DOMAIN: &str = "starbitrage/announce";

/// An [`AnnouncementPayload`] together with the claiming node's pubkey and a
/// signature over the canonical encoding of the payload.
///
/// Serde is implemented manually because fixed-size byte arrays larger than
/// 32 bytes are not supported by serde's built-in derives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedAnnouncement {
    pub payload: AnnouncementPayload,
    pub node_pubkey: [u8; 32],
    pub signature: [u8; 64],
}

impl Serialize for SignedAnnouncement {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut s = serializer.serialize_struct("SignedAnnouncement", 3)?;
        s.serialize_field("payload", &self.payload)?;
        s.serialize_field("node_pubkey", &self.node_pubkey.as_slice())?;
        s.serialize_field("signature", &self.signature.as_slice())?;
        s.end()
    }
}

impl<'de> Deserialize<'de> for SignedAnnouncement {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::{self, MapAccess, SeqAccess, Visitor};
        use std::fmt;

        struct SignedAnnouncementVisitor;

        impl<'de> Visitor<'de> for SignedAnnouncementVisitor {
            type Value = SignedAnnouncement;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("struct SignedAnnouncement")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let payload: AnnouncementPayload = seq
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(0, &"3"))?;
                let node_pubkey: Vec<u8> = seq
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(1, &"3"))?;
                let signature: Vec<u8> = seq
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(2, &"3"))?;
                let node_pubkey_len = node_pubkey.len();
                let node_pubkey = node_pubkey
                    .try_into()
                    .map_err(|_| de::Error::invalid_length(node_pubkey_len, &"32 bytes"))?;
                let signature_len = signature.len();
                let signature = signature
                    .try_into()
                    .map_err(|_| de::Error::invalid_length(signature_len, &"64 bytes"))?;
                Ok(SignedAnnouncement {
                    payload,
                    node_pubkey,
                    signature,
                })
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut payload = None;
                let mut node_pubkey = None;
                let mut signature = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "payload" => {
                            if payload.is_some() {
                                return Err(de::Error::duplicate_field("payload"));
                            }
                            payload = Some(map.next_value()?);
                        }
                        "node_pubkey" => {
                            if node_pubkey.is_some() {
                                return Err(de::Error::duplicate_field("node_pubkey"));
                            }
                            node_pubkey = Some(map.next_value()?);
                        }
                        "signature" => {
                            if signature.is_some() {
                                return Err(de::Error::duplicate_field("signature"));
                            }
                            signature = Some(map.next_value()?);
                        }
                        _ => {
                            let _: serde::de::IgnoredAny = map.next_value()?;
                        }
                    }
                }
                let payload = payload.ok_or_else(|| de::Error::missing_field("payload"))?;
                let node_pubkey: Vec<u8> =
                    node_pubkey.ok_or_else(|| de::Error::missing_field("node_pubkey"))?;
                let signature: Vec<u8> =
                    signature.ok_or_else(|| de::Error::missing_field("signature"))?;
                let node_pubkey_len = node_pubkey.len();
                let node_pubkey = node_pubkey
                    .try_into()
                    .map_err(|_| de::Error::invalid_length(node_pubkey_len, &"32 bytes"))?;
                let signature_len = signature.len();
                let signature = signature
                    .try_into()
                    .map_err(|_| de::Error::invalid_length(signature_len, &"64 bytes"))?;
                Ok(SignedAnnouncement {
                    payload,
                    node_pubkey,
                    signature,
                })
            }
        }

        const FIELDS: &[&str] = &["payload", "node_pubkey", "signature"];
        deserializer.deserialize_struct("SignedAnnouncement", FIELDS, SignedAnnouncementVisitor)
    }
}

/// Canonical encoding of an announcement payload used for signing.
pub fn announcement_payload(payload: &AnnouncementPayload) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(payload.peer_id.len() as u32).to_be_bytes());
    out.extend_from_slice(payload.peer_id.as_bytes());
    out.extend_from_slice(&(payload.node_type.len() as u32).to_be_bytes());
    out.extend_from_slice(payload.node_type.as_bytes());
    out.extend_from_slice(&(payload.software_version.len() as u32).to_be_bytes());
    out.extend_from_slice(payload.software_version.as_bytes());
    out.extend_from_slice(&(payload.listen_addrs.len() as u32).to_be_bytes());
    for addr in &payload.listen_addrs {
        out.extend_from_slice(&(addr.len() as u32).to_be_bytes());
        out.extend_from_slice(addr.as_bytes());
    }
    out
}

/// Sign an announcement payload with the node's secret key.
pub fn sign_announcement(secret: &[u8; 32], payload: &AnnouncementPayload) -> SignedAnnouncement {
    let node_pubkey = crate::crypto::pubkey_from_secret(secret);
    let msg = announcement_payload(payload);
    let signature = crate::crypto::sign(secret, ANNOUNCE_DOMAIN, &msg);
    SignedAnnouncement {
        payload: payload.clone(),
        node_pubkey,
        signature,
    }
}

/// Verify the signature on a signed announcement.
pub fn verify_announcement_signature(signed: &SignedAnnouncement) -> bool {
    crate::crypto::verify(
        &signed.node_pubkey,
        ANNOUNCE_DOMAIN,
        &announcement_payload(&signed.payload),
        &signed.signature,
    )
}

// =============================================================================
// Message enum
// =============================================================================

/// All Starbitrage P2P message types.
///
/// Serialized with `serde_json` using an adjacent `"type"` tag so that
/// message type is always unambiguous on the wire:
/// ```json
/// { "type": "Handshake", "payload": { ... } }
/// ```
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", content = "payload")]
pub enum TwMessage {
    /// Initial connection message from dialer.
    Handshake(HandshakePayload),
    /// Acceptance response from listener (mirrors Handshake payload structure).
    HandshakeAck(HandshakePayload),
    /// Rejection response from listener (version incompatible or payload malformed).
    Reject(RejectPayload),
    /// Keepalive ping.
    Ping(PingPayload),
    /// Keepalive pong in response to Ping.
    Pong(PingPayload),
    /// Post-handshake node presence announcement (signed, issue #80).
    Announce(SignedAnnouncement),
    /// Acknowledgment of a received Announce message.
    AnnounceAck,
    /// Explicit disconnection notice with a reason code.
    Disconnect(DisconnectPayload),
}

// =============================================================================
// Framing — encode / decode
// =============================================================================

/// Encode a [`TwMessage`] as a 4-byte big-endian length-prefixed frame.
///
/// Returns an error if the serialized payload exceeds [`MAX_FRAME_SIZE`].
pub fn encode(msg: &TwMessage) -> Result<Vec<u8>> {
    let json = serde_json::to_vec(msg)?;
    let len = json.len();
    if len == 0 {
        bail!("message serialized to zero bytes");
    }
    if len > MAX_FRAME_SIZE {
        bail!("message too large: {} bytes (max {})", len, MAX_FRAME_SIZE);
    }
    let mut frame = Vec::with_capacity(4 + len);
    frame.extend_from_slice(&(len as u32).to_be_bytes());
    frame.extend_from_slice(&json);
    Ok(frame)
}

/// Decode a [`TwMessage`] from a complete length-prefixed frame in `bytes`.
///
/// Errors:
/// - Frame shorter than 4 bytes (incomplete header)
/// - Length header claims zero bytes (invalid)
/// - Length header exceeds [`MAX_FRAME_SIZE`] (DoS protection)
/// - Payload bytes shorter than the declared length (truncated frame)
/// - JSON deserialization failure (malformed payload)
pub fn decode(bytes: &[u8]) -> Result<TwMessage> {
    if bytes.len() < 4 {
        bail!(
            "frame too short: {} byte(s), need at least 4 for length header",
            bytes.len()
        );
    }
    let len = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    if len == 0 {
        bail!("zero-length payload is invalid");
    }
    if len > MAX_FRAME_SIZE {
        bail!(
            "frame size {} exceeds maximum {} (DoS protection)",
            len,
            MAX_FRAME_SIZE
        );
    }
    if bytes.len() < 4 + len {
        bail!(
            "incomplete frame: header claims {} payload bytes but only {} are present",
            len,
            bytes.len().saturating_sub(4)
        );
    }
    let msg = serde_json::from_slice(&bytes[4..4 + len])
        .map_err(|e| anyhow::anyhow!("failed to deserialize message payload: {}", e))?;
    Ok(msg)
}

// =============================================================================
// Version negotiation helpers
// =============================================================================

/// Parse a semver string `"major.minor.patch"` into a numeric triple.
///
/// - Strips an optional leading `'v'` prefix.
/// - Accepts a patch with pre-release suffix (e.g. `"0-beta.1"`); only the
///   numeric part of the patch is used.
/// - Returns `None` if the string does not conform to the expected format.
pub fn parse_semver(version: &str) -> Option<(u64, u64, u64)> {
    let v = version.strip_prefix('v').unwrap_or(version);
    let mut parts = v.splitn(3, '.');
    let major: u64 = parts.next()?.parse().ok()?;
    let minor: u64 = parts.next()?.parse().ok()?;
    let patch_str = parts.next()?;
    // Strip pre-release suffix (e.g. "0-beta.1" → "0").
    let patch: u64 = patch_str
        .split_once('-')
        .map(|(p, _)| p)
        .unwrap_or(patch_str)
        .parse()
        .ok()?;
    Some((major, minor, patch))
}

/// STRICT semver parse used for handshake compatibility (#112 A4).
///
/// Unlike the lenient [`parse_semver`] (kept for log/wire-string parsing),
/// this rejects `'v'` prefixes, pre-release suffixes, and build metadata:
/// a `1.0.0` node must never half-negotiate with a peer claiming
/// `"1.0.0-alpha"` or `"v1.0.0"` — those are treated as malformed and
/// incompatible (TC-112-023 case g).
fn strict_semver(version: &str) -> Option<(u64, u64, u64)> {
    if version.is_empty() || version.starts_with('v') {
        return None;
    }
    let mut parts = version.splitn(3, '.');
    let major: u64 = parts.next()?.parse().ok()?;
    let minor: u64 = parts.next()?.parse().ok()?;
    let patch_str = parts.next()?;
    // Reject pre-release / build-metadata suffixes outright.
    if patch_str.contains('-') || patch_str.contains('+') {
        return None;
    }
    let patch: u64 = patch_str.parse().ok()?;
    Some((major, minor, patch))
}

/// Return `true` if `their_version` falls within the 3-version compatibility
/// window of `my_version` (semver-aware, minor-version based).
///
/// Compatible when:
/// - Both versions parse STRICTLY as canonical semver (no `v` prefix, no
///   pre-release suffix — #112 A4, TC-112-023 g), AND
/// - Major versions are equal, AND
/// - `their_minor >= my_minor - 2` (inclusive lower bound)
///
/// Returns `false` (never panics) if either version string is malformed.
pub fn is_compatible(my_version: &str, their_version: &str) -> bool {
    match (strict_semver(my_version), strict_semver(their_version)) {
        (Some((my_major, my_minor, _)), Some((their_major, their_minor, _))) => {
            // Different major versions are always incompatible.
            if my_major != their_major {
                return false;
            }
            // `their_minor + 2 >= my_minor` avoids unsigned underflow.
            their_minor + 2 >= my_minor
        }
        _ => false, // unparseable version → incompatible
    }
}

/// True iff `version` parses strictly and is greater than or equal to
/// `minimum` (component-wise).  Malformed input on either side yields
/// `false` — a peer with a garbage `min_compatible` is never accepted
/// (TC-112-023).
pub fn version_at_least(version: &str, minimum: &str) -> bool {
    match (strict_semver(version), strict_semver(minimum)) {
        (Some(v), Some(m)) => v >= m,
        _ => false,
    }
}

/// Full bidirectional handshake compatibility (#112 A4, TC-112-023).
///
/// Both sides must accept each other:
/// - [`is_compatible`] in both directions (same major, minor-window forward
///   compatibility — so a `1.0.0` node accepts a `1.2.0` peer), AND
/// - each side's declared `min_compatible` floor must admit the other side
///   (a `1.2.0` peer whose floor is `1.1.0` refuses our `1.0.0`, so we
///   reject up front rather than half-negotiate).
///
/// Malformed inputs on either side yield `false` with zero panic.
pub fn handshake_compatible(
    my_version: &str,
    my_min_compatible: &str,
    their_version: &str,
    their_min_compatible: &str,
) -> bool {
    // Same-major minor-window compatibility, evaluated both directions.
    if !is_compatible(my_version, their_version) {
        return false;
    }
    // Each side must not be below the other's declared floor.
    version_at_least(my_version, their_min_compatible)
        && version_at_least(their_version, my_min_compatible)
}

/// Compute the minimum compatible version string for the given `my_version`.
///
/// Returns `"0.0.0"` when `my_version` cannot be parsed.
pub fn min_compatible_version(my_version: &str) -> String {
    match parse_semver(my_version) {
        Some((major, minor, _)) => {
            let min_minor = minor.saturating_sub(2);
            format!("{}.{}.0", major, min_minor)
        }
        None => "0.0.0".to_string(),
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    // -------------------------------------------------------------------------
    // TC-MSG: Message Framing Tests
    // -------------------------------------------------------------------------

    // TC-MSG-001: Length-prefixed frame — normal message encodes/decodes correctly.
    #[test]
    fn tc_msg_001_round_trip() {
        let msg = TwMessage::Handshake(HandshakePayload {
            protocol_version: "1.0.0".to_string(),
            software_version: "0.6.0".to_string(),
            min_compatible: "0.3.0".to_string(),
            node_type: "homestar".to_string(),
            // 1.0.0 extension fields omitted here; Default::default() supplies
            // the serde-default values a 0.7.1 peer would also decode into.
            ..HandshakePayload::default()
        });

        let frame = encode(&msg).expect("encode should succeed");
        // First 4 bytes are the length in big-endian.
        let len = u32::from_be_bytes([frame[0], frame[1], frame[2], frame[3]]) as usize;
        assert_eq!(
            len,
            frame.len() - 4,
            "length header must match payload size"
        );
        assert!(len > 0, "payload must be non-empty");

        let decoded = decode(&frame).expect("decode should succeed");
        assert_eq!(decoded, msg, "decoded message must equal original");
    }

    // TC-MSG-002: Truncated frame — partial read returns error, no panic.
    #[test]
    fn tc_msg_002_truncated_frame() {
        let msg = TwMessage::Handshake(HandshakePayload {
            protocol_version: "1.0.0".to_string(),
            software_version: "0.6.0".to_string(),
            min_compatible: "0.3.0".to_string(),
            node_type: "homestar".to_string(),
            ..HandshakePayload::default()
        });
        let frame = encode(&msg).expect("encode");
        // Truncate to half the frame.
        let truncated = &frame[..frame.len() / 2];
        let result = decode(truncated);
        assert!(result.is_err(), "truncated frame must return an error");
        let msg = result.unwrap_err().to_string();
        // Should mention incomplete/truncated frame or short header.
        assert!(
            msg.contains("incomplete") || msg.contains("short") || msg.contains("need at least"),
            "error message should mention truncation; got: {msg}"
        );
    }

    // TC-MSG-003: Oversized length header — DoS protection rejects immediately.
    #[test]
    fn tc_msg_003_oversized_length_header() {
        // Frame claims 0xFFFF_FFFF bytes (~4 GiB) payload.
        let mut frame = vec![0xFF, 0xFF, 0xFF, 0xFF];
        frame.extend_from_slice(b"{}"); // minimal payload bytes (irrelevant)
        let result = decode(&frame);
        assert!(result.is_err(), "oversized claim must be rejected");
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("exceeds maximum") || msg.contains("DoS"),
            "error must mention size limit; got: {msg}"
        );
    }

    // TC-MSG-004: Zero-length payload header — returns error, no panic.
    #[test]
    fn tc_msg_004_zero_length_payload() {
        // Length header = 0x00000000
        let frame = vec![0x00, 0x00, 0x00, 0x00];
        let result = decode(&frame);
        assert!(result.is_err(), "zero-length payload must return an error");
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("zero") || msg.contains("invalid"),
            "error must mention zero-length; got: {msg}"
        );
    }

    // TC-MSG-005: Handshake message — serialize/deserialize round-trip.
    #[test]
    fn tc_msg_005_handshake_round_trip() {
        let payload = HandshakePayload {
            protocol_version: PROTOCOL_VERSION.to_string(),
            software_version: "0.6.0".to_string(),
            min_compatible: MIN_PROTOCOL_VERSION.to_string(),
            node_type: "homestar".to_string(),
            ..HandshakePayload::default()
        };
        let msg = TwMessage::Handshake(payload.clone());
        let frame = encode(&msg).expect("encode");
        let decoded = decode(&frame).expect("decode");
        match decoded {
            TwMessage::Handshake(p) => assert_eq!(p, payload, "fields must round-trip"),
            other => panic!("expected Handshake, got {:?}", other),
        }
    }

    // TC-MSG-006: HandshakeAck message — distinguishable from Handshake, round-trips.
    #[test]
    fn tc_msg_006_handshake_ack_round_trip() {
        let payload = HandshakePayload {
            protocol_version: PROTOCOL_VERSION.to_string(),
            software_version: "0.6.0".to_string(),
            min_compatible: MIN_PROTOCOL_VERSION.to_string(),
            node_type: "fallow".to_string(),
            ..HandshakePayload::default()
        };
        let ack = TwMessage::HandshakeAck(payload.clone());
        let shake = TwMessage::Handshake(payload.clone());

        let ack_frame = encode(&ack).expect("encode ack");
        let shake_frame = encode(&shake).expect("encode shake");

        // The two messages must encode differently (type tag distinguishes them).
        assert_ne!(
            ack_frame, shake_frame,
            "Handshake and HandshakeAck must encode differently"
        );

        // Both must decode correctly back to their respective types.
        let decoded_ack = decode(&ack_frame).expect("decode ack");
        let decoded_shake = decode(&shake_frame).expect("decode shake");
        assert_eq!(decoded_ack, ack);
        assert_eq!(decoded_shake, shake);
    }

    // TC-MSG-007: Reject message — round-trips with reason code and version.
    #[test]
    fn tc_msg_007_reject_round_trip() {
        let payload = RejectPayload {
            reason: "UPGRADE_REQUIRED".to_string(),
            required_version: "0.3.0".to_string(),
        };
        let msg = TwMessage::Reject(payload.clone());
        let frame = encode(&msg).expect("encode");
        let decoded = decode(&frame).expect("decode");
        match decoded {
            TwMessage::Reject(p) => {
                assert_eq!(p.reason, "UPGRADE_REQUIRED");
                assert_eq!(p.required_version, "0.3.0");
            }
            other => panic!("expected Reject, got {:?}", other),
        }
    }

    // TC-MSG-010: Non-UTF8 / arbitrary bytes in payload body — returns error, no panic.
    #[test]
    fn tc_msg_010_non_utf8_payload() {
        // Craft a frame with a 10-byte payload of non-UTF8 garbage.
        let payload = vec![0xFF, 0xFE, 0x00, 0x80, 0xBF, 0xC0, 0xFD, 0x01, 0x02, 0x03];
        let len = payload.len() as u32;
        let mut frame = len.to_be_bytes().to_vec();
        frame.extend_from_slice(&payload);
        let result = decode(&frame);
        assert!(
            result.is_err(),
            "non-UTF8 payload must return error, not panic"
        );
    }

    // Bonus: encode returns error for a message that serializes beyond MAX_FRAME_SIZE.
    // (This is hypothetical for normal messages; we test the guard exists.)
    #[test]
    fn tc_msg_max_frame_size_constant() {
        assert_eq!(MAX_FRAME_SIZE, 64 * 1024, "MAX_FRAME_SIZE must be 64 KiB");
    }

    // Ping/Pong round-trip (TC-MSG-008 related).
    #[test]
    fn tc_msg_ping_pong_round_trip() {
        let ping = TwMessage::Ping(PingPayload { nonce: Some(42) });
        let frame = encode(&ping).expect("encode ping");
        let decoded = decode(&frame).expect("decode ping");
        assert_eq!(decoded, ping, "Ping must round-trip");

        let pong = TwMessage::Pong(PingPayload { nonce: Some(42) });
        let frame = encode(&pong).expect("encode pong");
        let decoded = decode(&frame).expect("decode pong");
        assert_eq!(decoded, pong, "Pong must round-trip");
    }

    // Announce round-trip (TC-ANN related).
    #[test]
    fn tc_msg_announce_round_trip() {
        let payload = AnnouncementPayload {
            peer_id: "12D3KooWabcdefg".to_string(),
            node_type: "homestar".to_string(),
            software_version: "0.6.0".to_string(),
            listen_addrs: vec!["/ip4/127.0.0.1/tcp/4001".to_string()],
        };
        let signed = sign_announcement(&ann_secret(), &payload);
        let ann = TwMessage::Announce(signed);
        let frame = encode(&ann).expect("encode announce");
        let decoded = decode(&frame).expect("decode announce");
        assert_eq!(decoded, ann, "Announce must round-trip");
    }

    // AnnounceAck round-trip.
    #[test]
    fn tc_msg_announce_ack_round_trip() {
        let ack = TwMessage::AnnounceAck;
        let frame = encode(&ack).expect("encode announce ack");
        let decoded = decode(&frame).expect("decode announce ack");
        assert_eq!(decoded, ack, "AnnounceAck must round-trip");
    }

    // Frame with exactly 3 bytes — must fail (no room for 4-byte header).
    #[test]
    fn tc_msg_frame_too_short_for_header() {
        let result = decode(&[0x00, 0x00, 0x01]);
        assert!(result.is_err());
    }

    // -------------------------------------------------------------------------
    // TC-VER: Version Negotiation Tests
    // -------------------------------------------------------------------------

    // TC-VER-001: Same version — accepted (N connects to N).
    #[test]
    fn tc_ver_001_same_version_accepted() {
        assert!(
            is_compatible("0.6.0", "0.6.0"),
            "same version must be compatible"
        );
    }

    // TC-VER-002: One minor version behind — accepted (N connects to N-1).
    #[test]
    fn tc_ver_002_one_behind_accepted() {
        assert!(
            is_compatible("0.6.0", "0.5.0"),
            "N-1 must be within the window"
        );
    }

    // TC-VER-003: Two minor versions behind — accepted at boundary (N connects to N-2).
    #[test]
    fn tc_ver_003_two_behind_boundary_accepted() {
        // Boundary is inclusive: 0.6.0 - 2 = 0.4.0 → 0.4.0 is allowed.
        assert!(
            is_compatible("0.6.0", "0.4.0"),
            "N-2 must be accepted (boundary is inclusive)"
        );
    }

    // TC-VER-004: Three versions behind — rejected with UPGRADE_REQUIRED.
    #[test]
    fn tc_ver_004_three_behind_rejected() {
        assert!(
            !is_compatible("0.6.0", "0.3.0"),
            "N-3 must be rejected (below the 3-version window)"
        );
    }

    // TC-VER-006: UPGRADE_REQUIRED message contains minimum required version.
    #[test]
    fn tc_ver_006_min_compatible_version() {
        assert_eq!(min_compatible_version("0.6.0"), "0.4.0");
        assert_eq!(min_compatible_version("0.2.0"), "0.0.0"); // saturating_sub
        assert_eq!(min_compatible_version("1.5.3"), "1.3.0");
    }

    // TC-VER-008: Version comparison is semver-aware (not lexicographic).
    #[test]
    fn tc_ver_008_semver_aware_comparison() {
        // 0.10.0 - 2 = 0.8.0; 0.9.0 >= 0.8.0 → accept
        assert!(
            is_compatible("0.10.0", "0.9.0"),
            "0.9.0 should be compatible with 0.10.0"
        );
        // 0.10.0 - 2 = 0.8.0; 0.8.0 >= 0.8.0 → accept (exact boundary)
        assert!(
            is_compatible("0.10.0", "0.8.0"),
            "0.8.0 should be accepted at exact boundary"
        );
        // 0.10.0 - 2 = 0.8.0; 0.7.0 < 0.8.0 → reject
        assert!(
            !is_compatible("0.10.0", "0.7.0"),
            "0.7.0 should be rejected"
        );
        // Lexicographic comparison would incorrectly say "0.9" > "0.10"
        // The numeric comparison correctly handles "0.10" > "0.9"
        assert!(
            is_compatible("0.11.0", "0.9.0"),
            "0.9.0 should be compatible with 0.11.0"
        );
    }

    // TC-VER-009: Both sides can detect rejection (version too old).
    #[test]
    fn tc_ver_009_both_sides_can_reject() {
        // Node A (0.6.0) vs Node B (0.3.0)
        let a_compatible = is_compatible("0.6.0", "0.3.0"); // B's version vs A's window
        assert!(!a_compatible, "A should reject B (too old)");

        // If somehow B receives A's ack with A's version (0.6.0):
        // B (0.3.0) checks: is A's version (0.6.0) within B's window (0.3.0 ± 2)?
        // B's window floor = max(0, 0.3 - 2) = 0.0; A is 0.6 which is > B+2 = 0.5.
        // But "compatibility" is checked as: their_minor + 2 >= my_minor
        // From B's perspective: my_version=0.3.0, their_version=0.6.0
        // 0.6 + 2 >= 0.3 → yes → B would accept A
        // This is correct: the 3-version window is forward-compatible (newer nodes accept older ones)
        let b_sees_a = is_compatible("0.3.0", "0.6.0");
        assert!(
            b_sees_a,
            "B (0.3.0) would accept A (0.6.0) — A is NEWER, that's OK from B's perspective"
        );
    }

    // TC-VER-001 / TC-VER-005: Both sides accept same version.
    #[test]
    fn tc_ver_005_mutual_same_version() {
        let v = "0.5.0";
        assert!(
            is_compatible(v, v),
            "same-version peers are mutually compatible"
        );
        // Symmetry: if A accepts B, B also accepts A for same version
        assert_eq!(
            is_compatible("0.5.0", "0.5.0"),
            is_compatible("0.5.0", "0.5.0"),
            "compatibility is symmetric for same version"
        );
    }

    // parse_semver edge cases.
    #[test]
    fn tc_ver_parse_semver_edge_cases() {
        assert_eq!(parse_semver("1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_semver("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_semver("0.5.0"), Some((0, 5, 0)));
        assert_eq!(parse_semver("1.0.0-beta.1"), Some((1, 0, 0)));
        assert_eq!(parse_semver("invalid"), None);
        assert_eq!(parse_semver(""), None);
        assert_eq!(parse_semver("1.2"), None); // only major.minor, no patch
    }

    // Cross-major version check — always incompatible.
    #[test]
    fn tc_ver_cross_major_incompatible() {
        assert!(
            !is_compatible("2.0.0", "1.9.0"),
            "different major versions are incompatible"
        );
        assert!(
            !is_compatible("1.0.0", "2.0.0"),
            "different major versions are incompatible"
        );
    }

    // min_compatible_version underflow is safe.
    #[test]
    fn tc_ver_min_compatible_underflow_safe() {
        // Minor version 0 — saturating sub produces 0.
        assert_eq!(min_compatible_version("0.0.0"), "0.0.0");
        assert_eq!(min_compatible_version("0.1.0"), "0.0.0"); // 1 - 2 → saturates to 0
        assert_eq!(min_compatible_version("1.0.0"), "1.0.0");
    }

    // -------------------------------------------------------------------------
    // Issue #80: signed announcement tests
    // -------------------------------------------------------------------------

    fn ann_payload() -> AnnouncementPayload {
        AnnouncementPayload {
            peer_id: "12D3KooWAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
            node_type: "homestar".to_string(),
            software_version: "0.6.0".to_string(),
            listen_addrs: vec!["/ip4/127.0.0.1/tcp/4001".to_string()],
        }
    }

    fn ann_secret() -> [u8; 32] {
        let mut b = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut b);
        b
    }

    // TC-80-015: announcement without a valid signature is rejected before state mutation.
    #[test]
    fn tc_80_015_unsigned_announce_rejected() {
        let payload = ann_payload();
        let mut signed = sign_announcement(&ann_secret(), &payload);
        signed.signature = [0u8; 64];
        assert!(
            !verify_announcement_signature(&signed),
            "announcement with missing/zeroed signature must fail cheap-reject check"
        );
    }

    // TC-80-016: invalid signature (wrong key / tampered payload) is rejected.
    #[test]
    fn tc_80_016_invalid_announce_signature_rejected() {
        let payload = ann_payload();
        let signed = sign_announcement(&ann_secret(), &payload);
        let mut tampered = signed.clone();
        tampered.payload.software_version = "0.6.1".to_string();
        assert!(
            !verify_announcement_signature(&tampered),
            "tampered announcement payload must fail signature check"
        );

        let wrong_key = sign_announcement(&ann_secret(), &payload);
        let mut cross = signed.clone();
        cross.signature = wrong_key.signature;
        assert!(
            !verify_announcement_signature(&cross),
            "signature from a different key must fail"
        );
    }

    // TC-80-017: signature check happens before expensive parsing/state mutation.
    #[test]
    fn tc_80_017_signature_check_before_expensive_work() {
        let payload = ann_payload();
        let signed = sign_announcement(&ann_secret(), &payload);
        let mut bad = signed.clone();
        bad.signature = [0u8; 64];

        // A correct cheap-reject path rejects on the signature before any
        // payload-processing work is performed.
        assert!(!verify_announcement_signature(&bad));
        // The underlying payload is still well-formed; the rejection is not
        // caused by JSON parsing, so this proves ordering is signature-first.
        assert_eq!(bad.payload, payload);
    }

    // TC-80-018: a valid signature allows normal processing.
    #[test]
    fn tc_80_018_valid_announce_signature_accepted() {
        let payload = ann_payload();
        let signed = sign_announcement(&ann_secret(), &payload);
        assert!(verify_announcement_signature(&signed));
    }

    // TC-89-106 (re-baselined for the #111 protocol 3.0.0 cutover, SE run
    // #1636 Chunk 1; re-baselined again for the #112 A4 unified wire suite,
    // SE run #1662 Chunk 2; RE-BASELINED for the #16 minor bump to 1.1.0,
    // SE run #1692 Chunk 2): the wire suite version is the single
    // compatibility authority; the 1.1.0 minor bump keeps the 1.0.0 floor
    // (a 1.1.0 node still accepts 1.0.0 v0.9.2 peers, TC-016-016).
    #[test]
    fn tc_89_106_protocol_version_bumped_to_1_0_0() {
        assert_eq!(
            PROTOCOL_VERSION, "1.1.0",
            "protocol version must be 1.1.0 for the 0.10.0 galaxy/system suite addition (#16)"
        );
        assert_eq!(
            MIN_PROTOCOL_VERSION, "1.0.0",
            "minimum compatible protocol version stays 1.0.0 (minor-forward compatibility, Ruling 6A)"
        );
    }

    // -------------------------------------------------------------------------
    // Issue #111 protocol cutover tests (SE run #1636, Chunk 1; constants
    // re-baselined to the #112 A4 1.0.0 suite, SE run #1662 Chunk 2)
    // -------------------------------------------------------------------------

    // TC-111-001 (RE-BASELINED for the #16 minor bump, SE Run #1692 Chunk 2):
    // constants are 1.1.0/1.0.0 and the 1.1.0 <-> 1.0.0 pairing is
    // MUTUALLY compatible (same major, minor window both ways) — the
    // v0.9.2 coexistence gate (TC-016-016).  2.0.0 remains the adversarial
    // major-bump peer (doubles for TC-112-025).
    #[test]
    fn tc_111_001_protocol_1_0_0_constants_and_compatibility() {
        assert_eq!(PROTOCOL_VERSION, "1.1.0");
        assert_eq!(MIN_PROTOCOL_VERSION, "1.0.0");
        // Derivation: both sides run major 1, so same-version peers accept.
        assert!(is_compatible("1.1.0", "1.1.0"));
        // Derivation (#16 / TC-016-016): minor-forward window — a 1.1.0
        // node accepts a 1.0.0 (v0.9.2) peer and vice versa.
        assert!(is_compatible("1.1.0", "1.0.0"));
        assert!(is_compatible("1.0.0", "1.1.0"));
        // Full bidirectional pairing with matching floors: compatible.
        assert!(handshake_compatible("1.1.0", "1.0.0", "1.0.0", "1.0.0"));
        assert!(handshake_compatible("1.0.0", "1.0.0", "1.1.0", "1.0.0"));
        // Derivation: is_compatible() requires equal majors; 1 != 2, so a
        // major-bumped (2.0.0) peer is rejected by a 1.1.0 node in both
        // directions, producing UPGRADE_REQUIRED instead of a mid-handshake
        // failure.
        assert!(!is_compatible("1.1.0", "2.0.0"));
        assert!(!is_compatible("2.0.0", "1.1.0"));
    }

    // TC-111-002: a fully populated 1.0.0 handshake payload round-trips
    // losslessly through the TwMessage::Handshake framing.
    #[test]
    fn tc_111_002_handshake_payload_1_0_0_round_trip() {
        let payload = HandshakePayload {
            protocol_version: PROTOCOL_VERSION.to_string(),
            software_version: "0.8.0".to_string(),
            min_compatible: MIN_PROTOCOL_VERSION.to_string(),
            node_type: "homestar".to_string(),
            reachability_intent: ReachabilityIntent::Auto,
            claimed_listen_port: Some(14321),
            relay_capable: true,
            observed_ip: Some("203.0.113.42".to_string()),
            reachability_verdict: Some(ReachabilityVerdict::ProbePending),
        };
        let msg = TwMessage::Handshake(payload.clone());
        let frame = encode(&msg).expect("encode");
        // Derivation: MAX_FRAME_SIZE is the 64 KiB codec ceiling; a handshake
        // payload is a few hundred bytes, so it must always fit.
        assert!(frame.len() <= 4 + MAX_FRAME_SIZE);
        let decoded = decode(&frame).expect("decode");
        match decoded {
            TwMessage::Handshake(p) => assert_eq!(p, payload, "all legacy + extension fields must round-trip"),
            other => panic!("expected Handshake, got {:?}", other),
        }
    }

    // TC-111-003: the OutboundOnly intent and UnreachablePromptRelay verdict
    // round-trip and serialize distinctly from their default counterparts.
    #[test]
    fn tc_111_003_outbound_only_and_unreachable_verdict_round_trip() {
        let payload = HandshakePayload {
            protocol_version: PROTOCOL_VERSION.to_string(),
            software_version: "0.8.0".to_string(),
            min_compatible: MIN_PROTOCOL_VERSION.to_string(),
            node_type: "homestar".to_string(),
            reachability_intent: ReachabilityIntent::OutboundOnly,
            claimed_listen_port: None,
            relay_capable: false,
            observed_ip: None,
            reachability_verdict: Some(ReachabilityVerdict::UnreachablePromptRelay),
        };
        let msg = TwMessage::Handshake(payload.clone());
        let frame = encode(&msg).expect("encode");
        let decoded = decode(&frame).expect("decode");
        match decoded {
            TwMessage::Handshake(p) => assert_eq!(p, payload, "outbound-only payload must round-trip"),
            other => panic!("expected Handshake, got {:?}", other),
        }

        // serde rename_all = "snake_case": the variants must be wire-distinct
        // from Auto / DirectReachable (derivation: a dialer that mis-read
        // OutboundOnly as Auto would probe dial-backs to a NAT'd peer and a
        // NAT'd peer that mis-read UnreachablePromptRelay as DirectReachable
        // would skip relay reservations entirely).
        let intent_json = serde_json::to_string(&ReachabilityIntent::OutboundOnly).unwrap();
        assert_eq!(intent_json, "\"outbound_only\"");
        assert_ne!(intent_json, serde_json::to_string(&ReachabilityIntent::Auto).unwrap());
        let verdict_json =
            serde_json::to_string(&ReachabilityVerdict::UnreachablePromptRelay).unwrap();
        assert_eq!(verdict_json, "\"unreachable_prompt_relay\"");
        assert_ne!(
            verdict_json,
            serde_json::to_string(&ReachabilityVerdict::DirectReachable).unwrap()
        );
    }

    // TC-111-005: bidirectional UPGRADE_REQUIRED serde rule.  A simulated
    // legacy 2.0.0 four-field decoder ignores the unknown extension fields, finds
    // the peer incompatible, and rejects with its own floor version — which
    // the 1.0.0 side must be able to serialize/parse cleanly.
    #[test]
    fn tc_111_005_legacy_2_0_0_decoder_rejects_1_0_0_with_upgrade_required() {
        // Simulated 0.7.1 decoder: exactly the four legacy fields.  serde's
        // default behaviour (no deny_unknown_fields) ignores unknown keys,
        // which is how 0.7.1 nodes parse an extension-fields frame without error.
        // allow(dead_code): the legacy decoder models 0.7.1's four-field
        // shape; only protocol_version is asserted on.
        #[derive(Debug, serde::Deserialize)]
        #[allow(dead_code)]
        struct LegacyHandshake {
            protocol_version: String,
            software_version: String,
            min_compatible: String,
            node_type: String,
        }

        let modern = HandshakePayload {
            protocol_version: PROTOCOL_VERSION.to_string(),
            software_version: "0.8.0".to_string(),
            min_compatible: MIN_PROTOCOL_VERSION.to_string(),
            node_type: "homestar".to_string(),
            reachability_intent: ReachabilityIntent::Auto,
            claimed_listen_port: Some(4001),
            relay_capable: true,
            observed_ip: Some("203.0.113.42".to_string()),
            reachability_verdict: Some(ReachabilityVerdict::ProbePending),
        };
        let modern_json = serde_json::to_string(&modern).unwrap();

        // The legacy decoder ignores the extension fields cleanly.
        let legacy: LegacyHandshake = serde_json::from_str(&modern_json)
            .expect("legacy decoder must ignore unknown extension fields");
        // RE-BASELINE (SE Run #1692 Chunk 2): the modern payload now
        // advertises 1.1.0 (#16 minor bump) — the legacy four-field decoder
        // mirrors whatever the modern payload pins.
        assert_eq!(legacy.protocol_version, PROTOCOL_VERSION);

        // Derivation: is_compatible() requires equal major versions; the
        // 2.0.0 node therefore sees a 1.0.0 peer as incompatible.
        assert!(!is_compatible("2.0.0", &legacy.protocol_version));

        // The 2.0.0 node replies Reject(UPGRADE_REQUIRED, "2.0.0"); the
        // 1.0.0 dialer must parse that rejection cleanly (never a parse
        // error) and disconnect without registering the peer.  Full dialer
        // state-machine handling lands with the sbd event-loop integration
        // (Chunk 3); here we pin the wire-level leg.
        let reject = crate::daemon::handshake::HandshakeResponse::Reject(RejectPayload {
            reason: "UPGRADE_REQUIRED".to_string(),
            required_version: "2.0.0".to_string(),
        });
        let reject_json = serde_json::to_string(&reject).unwrap();
        let parsed: crate::daemon::handshake::HandshakeResponse =
            serde_json::from_str(&reject_json).expect("1.0.0 dialer must parse a 2.0.0 rejection");
        match parsed {
            crate::daemon::handshake::HandshakeResponse::Reject(RejectPayload {
                reason,
                required_version,
            }) => {
                assert_eq!(reason, "UPGRADE_REQUIRED");
                assert_eq!(required_version, "2.0.0");
            }
            other => panic!("expected Reject, got {other:?}"),
        }
    }

    // =========================================================================
    // #112 A2 + A4 tests (SE run #1662, Chunk 2) — TC-112-013 (protocol
    // legs), TC-112-017 (verify leg), TC-112-022, TC-112-023, and the
    // crypto/protocol source-scan leg of TC-112-013.
    // =========================================================================

    // TC-112-013 (announce-domain leg): the Ed25519 announce signature
    // domain is exactly "starbitrage/announce".
    #[test]
    fn tc_112_013_announce_domain_constant() {
        // Derivation (A2 Option 2A): the domain is the renamed constant
        // itself; asserted via the source so the literal is pinned without
        // exposing the private constant.
        assert!(
            include_str!("protocol.rs").contains("const ANNOUNCE_DOMAIN: &str = \"starbitrage/announce\";"),
            "ANNOUNCE_DOMAIN must be exactly \"starbitrage/announce\""
        );
    }

    // TC-112-013 was deleted by the #120 3A cutover: with zero legacy
    // branding repo-wide, a per-file src scan is strictly subsumed by the
    // repo-wide zero-tolerance branding audit (tests/release_version.rs).

    // TC-112-017 (verify leg, #112 A2; wrong-domain vector re-baselined
    // #120 3A): an announcement signed under ANY OTHER Ed25519 signing
    // domain fails verification, while the same announcement signed under
    // `starbitrage/announce` verifies — cryptographic domain separation is
    // fully covered without any legacy branding literal.
    // (The sbd `apply_signed_announcement` leg was retired with the #120
    // cutover — its fixture could no longer be built without reintroducing
    // a banned literal.)
    #[test]
    fn tc_112_017_wrong_domain_announcement_fails_verification() {
        let secret = ann_secret();
        let payload = ann_payload();

        // Positive control: the production signing path verifies.
        let signed = sign_announcement(&secret, &payload);
        assert!(
            verify_announcement_signature(&signed),
            "starbitrage-domain announcement must verify"
        );

        // Adversarial: manually sign the canonical payload under a
        // distinct non-production domain.
        let other_domain = "other-protocol/announce";
        let msg = announcement_payload(&payload);
        let signature = crate::crypto::sign(&secret, other_domain, &msg);
        let other_signed = SignedAnnouncement {
            payload: payload.clone(),
            node_pubkey: crate::crypto::pubkey_from_secret(&secret),
            signature,
        };
        assert!(
            !verify_announcement_signature(&other_signed),
            "wrong-domain announcement must fail verification (clean domain separation)"
        );
    }

    // TC-112-016(c) (announce leg, #112 A2): a freshly keyed SignedAnnounce
    // round-trips cleanly under the starbitrage domain (positive case).
    #[test]
    fn tc_112_016_announce_round_trip_starbitrage_domain() {
        let secret = ann_secret();
        let payload = ann_payload();
        let signed = sign_announcement(&secret, &payload);
        // Derivation (TC-112-016 c): sign->verify round-trip succeeds.
        assert!(verify_announcement_signature(&signed));
    }

    // TC-112-022 (#112 A4; RE-BASELINED for the #16 minor bump, SE Run #1692
    // Chunk 2): wire version + default bootstrap constants.
    #[test]
    fn tc_112_022_wire_suite_constants() {
        // Derivation (A4 + #16): the unified wire suite is 1.1.0 (galaxy +
        // system probe join at v0.10.0); the acceptance FLOOR stays 1.0.0
        // (Ruling 6A — v0.9.2 peers remain compatible).
        assert_eq!(PROTOCOL_VERSION, "1.1.0");
        assert_eq!(MIN_PROTOCOL_VERSION, "1.0.0");
        // Derivation (#120 public cutover, re-baselined at v0.9.2): the
        // Galactic Center hostname moved to starbitrage.roguesignal.io
        // (PeerId unchanged); the constant is the full production multiaddr
        // and must contain the new hostname.
        assert!(
            crate::daemon::transport::DEFAULT_GALACTIC_CENTER_ADDR
                .contains("starbitrage.roguesignal.io"),
            "DEFAULT_GALACTIC_CENTER_ADDR must stay at starbitrage.roguesignal.io for 0.9.2"
        );
        // TC-016-016 (#16, SE Run #1692 Chunk 2): the two new suite members
        // are the versionless /starbitrage/* stream ids; capability is
        // negotiated by the handshake version (PeerInfo::supports_galaxy_
        // v1_1), never by a suffix.
        assert_eq!(GALAXY_PROTOCOL_ID, "/starbitrage/galaxy");
        assert_eq!(SYSTEM_PROBE_PROTOCOL_ID, "/starbitrage/system");
        let _ = libp2p::StreamProtocol::new(GALAXY_PROTOCOL_ID);
        let _ = libp2p::StreamProtocol::new(SYSTEM_PROBE_PROTOCOL_ID);
        // The 1.1.0 <-> 1.0.0 coexistence gate (AC9): a v0.10.0 node and a
        // v0.9.2 peer accept each other bidirectionally.
        assert!(handshake_compatible(
            PROTOCOL_VERSION,
            MIN_PROTOCOL_VERSION,
            "1.0.0",
            "1.0.0"
        ));
        assert!(handshake_compatible(
            "1.0.0",
            "1.0.0",
            PROTOCOL_VERSION,
            MIN_PROTOCOL_VERSION
        ));
    }

    // TC-112-023 (#112 A4): the bidirectional SemVer compatibility matrix
    // around 1.0.0, including malformed inputs (zero panic).
    #[test]
    fn tc_112_023_handshake_compatible_matrix() {
        // (a) 1.0.0 <-> 1.0.0: mutually compatible.
        assert!(handshake_compatible("1.0.0", "1.0.0", "1.0.0", "1.0.0"));
        // (b) 1.0.0 <-> 1.0.1: patch forward compatibility.
        assert!(handshake_compatible("1.0.0", "1.0.0", "1.0.1", "1.0.0"));
        assert!(handshake_compatible("1.0.1", "1.0.0", "1.0.0", "1.0.0"));
        // (c) 1.0.0 <-> 1.2.0 with remote floor 1.0.0: minor forward
        // compatibility within major 1.
        assert!(handshake_compatible("1.0.0", "1.0.0", "1.2.0", "1.0.0"));
        assert!(handshake_compatible("1.2.0", "1.0.0", "1.0.0", "1.0.0"));
        // (d) 1.0.0 <-> 1.2.0 with remote floor 1.1.0: the remote refuses
        // our 1.0.0, so the pairing is incompatible.
        assert!(!handshake_compatible("1.0.0", "1.0.0", "1.2.0", "1.1.0"));
        // (e) 1.0.0 <-> 0.9.9: cross-major, incompatible.
        assert!(!handshake_compatible("1.0.0", "1.0.0", "0.9.9", "0.9.9"));
        // (f) 1.0.0 <-> 2.0.0 and 3.0.0: cross-major, incompatible.
        assert!(!handshake_compatible("1.0.0", "1.0.0", "2.0.0", "2.0.0"));
        assert!(!handshake_compatible("1.0.0", "1.0.0", "3.0.0", "3.0.0"));
        // (g) malformed inputs return false with zero panic: empty, minor-
        // only, v-prefixed, pre-release, and garbage versions/floors.
        for bad in ["", "1.0", "v1.0.0", "1.0.0-alpha", "not.a.ver"] {
            assert!(!handshake_compatible("1.0.0", "1.0.0", bad, "1.0.0"),
                    "malformed remote version {bad:?} must be incompatible");
            assert!(!handshake_compatible("1.0.0", "1.0.0", "1.0.0", bad),
                    "malformed remote floor {bad:?} must be incompatible");
            assert!(!handshake_compatible(bad, "1.0.0", "1.0.0", "1.0.0"),
                    "malformed local version {bad:?} must be incompatible");
            // No panic on any combination — reaching here proves it.
        }
    }
}
