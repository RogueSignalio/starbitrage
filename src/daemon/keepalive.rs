//! Application-level peer keep-alive behaviour.
//!
//! Issues #79 and #111 (A5) replace the old persistent-set-only keep-alive
//! with a per-connection-class policy:
//!
//! - Standing direct and DCUtR hole-punched connections are kept alive at the
//!   libp2p-swarm level (`PersistentKeepAlive` returns `true`), preventing the
//!   swarm's 60-second idle timeout from closing quiet-but-healthy links, while
//!   on-demand `/p2p-circuit` relayed connections return `false` and are reaped
//!   after `relayed_circuit_idle_secs`.
//! - Standing-link liveness is driven by the `sbd` event loop from
//!   `/starbitrage/keepalive` application-level `TwMessage::Ping/Pong` round
//!   trips (default 20 s / 100 s = 5 missed Pongs); libp2p's built-in ping
//!   traffic does NOT count (verified against libp2p 0.56: its ping streams are
//!   marked `ignore_for_keep_alive()`).
//!
//! This file therefore contains two things:
//! - `PersistentKeepAlive`: the swarm-level keep-alive shim.
//! - `AppKeepAliveCodec` + `app_keepalive_behaviour`: the request-response
//!   codec and behaviour used to exchange `TwMessage::Ping/Pong`.

use std::collections::HashSet;
use std::convert::Infallible;
use std::io;
use std::task::{Context, Poll};

use async_trait::async_trait;
use futures::prelude::*;
use libp2p::core::transport::PortUse;
use libp2p::core::upgrade::DeniedUpgrade;
use libp2p::core::Endpoint;
use libp2p::identity::PeerId;
use libp2p::request_response::{self, Codec, ProtocolSupport};
use libp2p::swarm::{
    handler::{
        ConnectionEvent, DialUpgradeError, FullyNegotiatedInbound, FullyNegotiatedOutbound,
        StreamUpgradeError,
    },
    ConnectionDenied, ConnectionHandler, ConnectionHandlerEvent, ConnectionId, FromSwarm,
    NetworkBehaviour, StreamProtocol, SubstreamProtocol, THandler, THandlerInEvent,
    THandlerOutEvent, ToSwarm,
};
use libp2p::Multiaddr;

use super::addr_filter::is_relayed_addr;
use super::protocol::{PingPayload, KEEPALIVE_PROTOCOL_ID, MAX_FRAME_SIZE};

// =============================================================================
// Swarm-level keep-alive shim
// =============================================================================

/// Network behaviour that keeps **standing** connections alive at the swarm
/// level.
///
/// Issue #79: every connection is a keep-alive target at the swarm level; the
/// idle-close decision is driven by application-level `Ping/Pong` misses in
/// the daemon event loop.
///
/// Issue #111 A5 (Chunk 2): the per-connection decision is now relayed-vs-
/// direct.  A connection whose addresses contain `Protocol::P2pCircuit` is an
/// on-demand relayed circuit — it must NOT be pinned open by the swarm
/// (`connection_keep_alive() == false`), because `libp2p-dcutr 0.14.1` leaves
/// a failed hole-punch circuit pinned open forever (`attempts == 1 < 3`)
/// otherwise.  All direct and hole-punched (DCUtR-upgraded direct) connections
/// stay pinned (`true`) so NAT mappings never idle out.
#[derive(Debug, Clone)]
pub struct PersistentKeepAlive {
    /// Retained for backward compatibility with existing callers/tests that
    /// construct with a peer set.  The set is no longer consulted for
    /// keep-alive decisions because every peer is now a keep-alive target.
    #[allow(dead_code)]
    persistent_peers: HashSet<PeerId>,
}

impl PersistentKeepAlive {
    /// Create a new behaviour that keeps connections alive for every peer.
    pub fn new(_persistent_peers: HashSet<PeerId>) -> Self {
        Self {
            persistent_peers: _persistent_peers,
        }
    }

    /// Returns `true` for every peer under the generalized #79 policy.
    pub fn is_persistent(&self, _peer_id: &PeerId) -> bool {
        true
    }

    /// Return the configured persistent-peer set.
    #[cfg(test)]
    pub fn persistent_peers(&self) -> &HashSet<PeerId> {
        &self.persistent_peers
    }
}

impl NetworkBehaviour for PersistentKeepAlive {
    type ConnectionHandler = PersistentKeepAliveHandler;
    type ToSwarm = Infallible;

    fn handle_established_inbound_connection(
        &mut self,
        _connection_id: ConnectionId,
        _peer: PeerId,
        local_addr: &Multiaddr,
        remote_addr: &Multiaddr,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        // #111: check BOTH endpoint addresses for a /p2p-circuit component —
        // for an inbound relayed connection the circuit listener address is
        // the LOCAL address (the reservation listener), while some swarm
        // configurations surface it on the remote side.
        let keep_alive =
            !is_relayed_addr(local_addr) && !is_relayed_addr(remote_addr);
        Ok(PersistentKeepAliveHandler { keep_alive })
    }

    fn handle_established_outbound_connection(
        &mut self,
        _connection_id: ConnectionId,
        _peer: PeerId,
        addr: &Multiaddr,
        _role_override: Endpoint,
        _port_use: PortUse,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        // #111: the dial address of an on-demand relayed circuit contains
        // Protocol::P2pCircuit; such connections are never pinned open.
        let keep_alive = !is_relayed_addr(addr);
        Ok(PersistentKeepAliveHandler { keep_alive })
    }

    // #107: `THandlerOutEvent<Self>` is `Infallible`, so this method's tail
    // after `libp2p::core::util::unreachable` (which never returns) is dead
    // code that rustc >= 1.100 flags as `unreachable_code`.  The allow is
    // scoped to the method (NOT file-wide) per the TC-107-003 ruling.
    #[allow(unreachable_code)]
    fn on_connection_handler_event(
        &mut self,
        _peer_id: PeerId,
        _connection_id: ConnectionId,
        event: THandlerOutEvent<Self>,
    ) {
        libp2p::core::util::unreachable(event)
    }

    fn poll(
        &mut self,
        _cx: &mut Context<'_>,
    ) -> Poll<ToSwarm<Self::ToSwarm, THandlerInEvent<Self>>> {
        Poll::Pending
    }

    fn on_swarm_event(&mut self, _event: FromSwarm) {}
}

/// Per-connection handler reporting the connection's keep-alive decision.
///
/// `keep_alive == true`: standing direct / hole-punched connections — the
/// swarm must never idle-close them (#79).
/// `keep_alive == false`: on-demand `/p2p-circuit` relayed connections —
/// the daemon closes them after `relayed_circuit_idle_secs` (#111 A5), so
/// the swarm must not pin them open.
#[derive(Debug, Clone)]
pub struct PersistentKeepAliveHandler {
    keep_alive: bool,
}

impl PersistentKeepAliveHandler {
    /// This connection's keep-alive decision (exposed for tests).
    pub fn keep_alive(&self) -> bool {
        self.keep_alive
    }
}

impl ConnectionHandler for PersistentKeepAliveHandler {
    type FromBehaviour = Infallible;
    type ToBehaviour = Infallible;
    type InboundProtocol = DeniedUpgrade;
    type OutboundProtocol = DeniedUpgrade;
    type InboundOpenInfo = ();
    type OutboundOpenInfo = ();

    fn listen_protocol(&self) -> SubstreamProtocol<Self::InboundProtocol, Self::InboundOpenInfo> {
        SubstreamProtocol::new(DeniedUpgrade, ())
    }

    fn connection_keep_alive(&self) -> bool {
        // #111 A5: per-connection decision computed at establishment time —
        // direct and hole-punched links stay pinned; on-demand relayed
        // circuits close on `relayed_circuit_idle_secs` instead.
        self.keep_alive
    }

    // #107: `FromBehaviour = Infallible`; same method-scoped allow as
    // `on_connection_handler_event` above (TC-107-001/003).
    #[allow(unreachable_code)]
    fn on_behaviour_event(&mut self, event: Self::FromBehaviour) {
        libp2p::core::util::unreachable(event)
    }

    fn poll(
        &mut self,
        _cx: &mut Context<'_>,
    ) -> Poll<
        ConnectionHandlerEvent<Self::OutboundProtocol, Self::OutboundOpenInfo, Self::ToBehaviour>,
    > {
        Poll::Pending
    }

    // #107: the `DeniedUpgrade` protocols make every negotiated-protocol
    // arm in this handler unreachable (they can never be negotiated);
    // method-scoped allow keeps the lint off the whole file (TC-107-001/003).
    #[allow(unreachable_code)]
    fn on_connection_event(
        &mut self,
        event: ConnectionEvent<Self::InboundProtocol, Self::OutboundProtocol>,
    ) {
        match event {
            ConnectionEvent::FullyNegotiatedInbound(FullyNegotiatedInbound {
                protocol, ..
            }) => libp2p::core::util::unreachable(protocol),
            ConnectionEvent::FullyNegotiatedOutbound(FullyNegotiatedOutbound {
                protocol, ..
            }) => libp2p::core::util::unreachable(protocol),
            ConnectionEvent::DialUpgradeError(DialUpgradeError { info: _, error }) => match error {
                StreamUpgradeError::Timeout => unreachable!(),
                StreamUpgradeError::Apply(e) => libp2p::core::util::unreachable(e),
                StreamUpgradeError::NegotiationFailed | StreamUpgradeError::Io(_) => {
                    unreachable!("Denied upgrade does not support any protocols")
                }
            },
            ConnectionEvent::AddressChange(_)
            | ConnectionEvent::ListenUpgradeError(_)
            | ConnectionEvent::LocalProtocolsChange(_)
            | ConnectionEvent::RemoteProtocolsChange(_) => {}
            _ => {}
        }
    }
}

// =============================================================================
// Application-level Ping/Pong codec
// =============================================================================

/// Request type for the application-level keep-alive protocol.
pub type AppKeepAliveRequest = PingPayload;

/// Response type for the application-level keep-alive protocol.
pub type AppKeepAliveResponse = PingPayload;

/// `request_response::Codec` for `/starbitrage/keepalive`.
///
/// Uses the same 4-byte big-endian length-prefix JSON framing as the handshake
/// and announce protocols so the wire format stays uniform.
#[derive(Debug, Clone, Default)]
pub struct AppKeepAliveCodec;

/// Read one length-prefixed JSON frame and deserialize it.
async fn read_framed_json<T, D>(io: &mut T) -> io::Result<D>
where
    T: AsyncRead + Unpin + Send,
    D: for<'de> serde::Deserialize<'de>,
{
    let mut len_bytes = [0u8; 4];
    io.read_exact(&mut len_bytes).await?;
    let len = u32::from_be_bytes(len_bytes) as usize;

    if len == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "zero-length keepalive payload is invalid",
        ));
    }
    if len > MAX_FRAME_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "keepalive frame size {} exceeds maximum {} (DoS protection)",
                len, MAX_FRAME_SIZE
            ),
        ));
    }

    let mut buf = vec![0u8; len];
    io.read_exact(&mut buf).await?;

    serde_json::from_slice(&buf)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("JSON parse: {}", e)))
}

/// Serialize a value and write it as a length-prefixed frame.
async fn write_framed_json<T, S>(io: &mut T, value: &S) -> io::Result<()>
where
    T: AsyncWrite + Unpin + Send,
    S: serde::Serialize,
{
    let json = serde_json::to_vec(value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("JSON serialize: {}", e)))?;

    if json.len() > MAX_FRAME_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "serialized keepalive message ({} bytes) exceeds MAX_FRAME_SIZE",
                json.len()
            ),
        ));
    }

    let len = (json.len() as u32).to_be_bytes();
    io.write_all(&len).await?;
    io.write_all(&json).await?;
    Ok(())
}

#[async_trait]
impl Codec for AppKeepAliveCodec {
    type Protocol = StreamProtocol;
    type Request = AppKeepAliveRequest;
    type Response = AppKeepAliveResponse;

    async fn read_request<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
    ) -> io::Result<Self::Request>
    where
        T: AsyncRead + Unpin + Send,
    {
        read_framed_json(io).await
    }

    async fn read_response<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
    ) -> io::Result<Self::Response>
    where
        T: AsyncRead + Unpin + Send,
    {
        read_framed_json(io).await
    }

    async fn write_request<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
        req: Self::Request,
    ) -> io::Result<()>
    where
        T: AsyncWrite + Unpin + Send,
    {
        write_framed_json(io, &req).await
    }

    async fn write_response<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
        res: Self::Response,
    ) -> io::Result<()>
    where
        T: AsyncWrite + Unpin + Send,
    {
        write_framed_json(io, &res).await
    }
}

/// Build a `request_response::Behaviour` for the application-level keep-alive
/// protocol.
///
/// Both inbound and outbound requests are supported so either peer may initiate
/// a Ping.  The daemon event loop drives periodic outbound Pings and responds
/// to inbound Pings by sending Pongs.
pub fn app_keepalive_behaviour() -> request_response::Behaviour<AppKeepAliveCodec> {
    request_response::Behaviour::new(
        [(
            StreamProtocol::new(KEEPALIVE_PROTOCOL_ID),
            ProtocolSupport::Full,
        )],
        request_response::Config::default()
            // The idle-close threshold (300 s production) is the binding
            // timeout for a Pong; add a small margin so a slow-but-alive peer
            // is not dropped mid-flight.
            .with_request_timeout(std::time::Duration::from_secs(310)),
    )
}

// =============================================================================
// Issue #89 U1: explicit disconnect notice protocol
// =============================================================================

/// Protocol ID for explicit disconnect notices.
pub const DISCONNECT_PROTOCOL_ID: &str = "/starbitrage/disconnect";

/// Request type for the disconnect protocol: a reason payload.
pub type DisconnectRequest = super::protocol::DisconnectPayload;

/// Response type for the disconnect protocol: empty acknowledgment.
pub type DisconnectResponse = ();

/// `request_response::Codec` for `/starbitrage/disconnect`.
///
/// Uses the same 4-byte big-endian length-prefix JSON framing as the keep-alive
/// protocol so the wire format stays uniform.
#[derive(Debug, Clone, Default)]
pub struct DisconnectCodec;

#[async_trait]
impl Codec for DisconnectCodec {
    type Protocol = StreamProtocol;
    type Request = DisconnectRequest;
    type Response = DisconnectResponse;

    async fn read_request<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
    ) -> io::Result<Self::Request>
    where
        T: AsyncRead + Unpin + Send,
    {
        read_framed_json(io).await
    }

    async fn read_response<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
    ) -> io::Result<Self::Response>
    where
        T: AsyncRead + Unpin + Send,
    {
        // Empty acknowledgment.
        read_framed_json(io).await
    }

    async fn write_request<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
        req: Self::Request,
    ) -> io::Result<()>
    where
        T: AsyncWrite + Unpin + Send,
    {
        write_framed_json(io, &req).await
    }

    async fn write_response<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
        _res: Self::Response,
    ) -> io::Result<()>
    where
        T: AsyncWrite + Unpin + Send,
    {
        write_framed_json(io, &()).await
    }
}

/// Build a `request_response::Behaviour` for the explicit disconnect-notice
/// protocol.
///
/// Both inbound and outbound requests are supported so either peer may send a
/// `CAP_PRUNED` (or other reason) notice before closing the connection.  The
/// daemon event loop sends outbound notices from `apply_bandwidth_cap_policy`
/// and acknowledges inbound notices with an empty response.
pub fn disconnect_behaviour() -> request_response::Behaviour<DisconnectCodec> {
    request_response::Behaviour::new(
        [(
            StreamProtocol::new(DISCONNECT_PROTOCOL_ID),
            ProtocolSupport::Full,
        )],
        // Disconnect notices are best-effort: the sender closes the connection
        // immediately after sending, so the timeout only has to cover one RTT.
        request_response::Config::default()
            .with_request_timeout(std::time::Duration::from_secs(10)),
    )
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

    // TC-KA-011: Under the generalized policy every peer is persistent at the
    // swarm level.
    #[test]
    fn tc_ka_011_empty_persistent_set_no_keep_alive() {
        let behaviour = PersistentKeepAlive::new(HashSet::new());
        let peer = make_peer();
        assert!(behaviour.is_persistent(&peer));
    }

    // TC-KA-009 (behaviour construction): PersistentKeepAlive still stores the
    // provided peer set for introspection, but it no longer gates keep-alive.
    #[test]
    fn tc_ka_009_persistent_set_stored() {
        let peer = make_peer();
        let mut set = HashSet::new();
        set.insert(peer);
        let behaviour = PersistentKeepAlive::new(set);
        assert!(behaviour.is_persistent(&peer));
        assert_eq!(behaviour.persistent_peers().len(), 1);
    }

    // TC-KA-008 (unit variant): Multiple connections to the same peer each get
    // an independent handler that returns true under the generalized policy.
    #[test]
    fn tc_ka_008_multiple_handlers_for_same_persistent_peer() {
        let peer = make_peer();
        let mut set = HashSet::new();
        set.insert(peer);
        let mut behaviour = PersistentKeepAlive::new(set);

        let handler_a = behaviour
            .handle_established_outbound_connection(
                ConnectionId::new_unchecked(0),
                peer,
                &"/ip4/127.0.0.1/tcp/4001".parse().unwrap(),
                Endpoint::Dialer,
                PortUse::Reuse,
            )
            .expect("handler a");
        let handler_b = behaviour
            .handle_established_outbound_connection(
                ConnectionId::new_unchecked(1),
                peer,
                &"/ip4/127.0.0.1/tcp/4001".parse().unwrap(),
                Endpoint::Dialer,
                PortUse::Reuse,
            )
            .expect("handler b");

        assert!(handler_a.connection_keep_alive());
        assert!(handler_b.connection_keep_alive());
    }

    // TC-KA-015 (unit variant): Inbound connection is kept alive under the
    // generalized policy.
    #[test]
    fn tc_ka_015_inbound_persistent_peer_kept_alive() {
        let peer = make_peer();
        let mut set = HashSet::new();
        set.insert(peer);
        let mut behaviour = PersistentKeepAlive::new(set);

        let handler = behaviour
            .handle_established_inbound_connection(
                ConnectionId::new_unchecked(0),
                peer,
                &"/ip4/127.0.0.1/tcp/4001".parse().unwrap(),
                &"/ip4/127.0.0.1/tcp/4002".parse().unwrap(),
            )
            .expect("handler");

        assert!(handler.connection_keep_alive());
    }

    // TC-KA-003 (unit variant): Every peer, including previously "ephemeral"
    // peers, is now kept alive at the swarm level.  The real idle-close
    // decision is based on missed application-level Pongs, enforced in the
    // daemon event loop.
    #[test]
    fn tc_ka_003_ephemeral_peer_not_kept_alive() {
        let persistent = make_peer();
        let ephemeral = make_peer();
        let mut set = HashSet::new();
        set.insert(persistent);
        let mut behaviour = PersistentKeepAlive::new(set);

        let handler = behaviour
            .handle_established_outbound_connection(
                ConnectionId::new_unchecked(0),
                ephemeral,
                &"/ip4/127.0.0.1/tcp/4001".parse().unwrap(),
                Endpoint::Dialer,
                PortUse::Reuse,
            )
            .expect("handler");

        assert!(
            handler.connection_keep_alive(),
            "under #79 every peer is a keep-alive target at the swarm level"
        );
    }

    // -------------------------------------------------------------------------
    // Issue #111 A5: per-ConnectionId relayed discrimination
    // (SE run #1636, Chunk 2)
    // -------------------------------------------------------------------------

    // TC-111-041: standing direct connections — outbound and inbound, public
    // and loopback — all report connection_keep_alive() == true.
    #[test]
    fn tc_111_041_direct_connections_keep_alive() {
        let peer = make_peer();
        let mut behaviour = PersistentKeepAlive::new(HashSet::new());

        for addr in ["/ip4/203.0.113.9/tcp/4001", "/ip4/127.0.0.1/tcp/4001"] {
            let multi: Multiaddr = addr.parse().unwrap();
            let outbound = behaviour
                .handle_established_outbound_connection(
                    ConnectionId::new_unchecked(0),
                    peer,
                    &multi,
                    Endpoint::Dialer,
                    PortUse::Reuse,
                )
                .expect("outbound handler");
            assert!(
                outbound.connection_keep_alive(),
                "standing direct outbound connection {addr} must be kept alive"
            );
            assert!(outbound.keep_alive());
        }

        let local: Multiaddr = "/ip4/0.0.0.0/tcp/4001".parse().unwrap();
        let remote: Multiaddr = "/ip4/203.0.113.9/tcp/52222".parse().unwrap();
        let inbound = behaviour
            .handle_established_inbound_connection(
                ConnectionId::new_unchecked(1),
                peer,
                &local,
                &remote,
            )
            .expect("inbound handler");
        assert!(
            inbound.connection_keep_alive(),
            "standing direct inbound connection must be kept alive"
        );
    }

    // TC-111-042: relayed /p2p-circuit connections — outbound and inbound —
    // report connection_keep_alive() == false (on-demand circuits are never
    // pinned open by PersistentKeepAlive).
    #[test]
    fn tc_111_042_relayed_circuit_connections_not_pinned_open() {
        let peer = make_peer();
        let relay = make_peer();
        let mut behaviour = PersistentKeepAlive::new(HashSet::new());

        let circuit: Multiaddr = format!(
            "/ip4/203.0.113.10/tcp/4001/p2p/{relay}/p2p-circuit/p2p/{peer}"
        )
        .parse()
        .unwrap();

        let outbound = behaviour
            .handle_established_outbound_connection(
                ConnectionId::new_unchecked(0),
                peer,
                &circuit,
                Endpoint::Dialer,
                PortUse::New,
            )
            .expect("outbound handler");
        assert!(
            !outbound.connection_keep_alive(),
            "relayed /p2p-circuit outbound connection must NOT be pinned open"
        );

        // Inbound over a circuit reservation listener: the circuit listener
        // address (with /p2p-circuit) is the LOCAL address of the inbound
        // connection on the destination node.
        let circuit_listener: Multiaddr =
            format!("/ip4/203.0.113.10/tcp/4001/p2p/{relay}/p2p-circuit").parse().unwrap();
        let sender: Multiaddr = "/ip4/198.51.100.25/tcp/51400".parse().unwrap();
        let inbound = behaviour
            .handle_established_inbound_connection(
                ConnectionId::new_unchecked(1),
                peer,
                &circuit_listener,
                &sender,
            )
            .expect("inbound handler");
        assert!(
            !inbound.connection_keep_alive(),
            "relayed /p2p-circuit inbound connection must NOT be pinned open"
        );
    }

    // TC-111-043: keep-alive discrimination is strictly per-ConnectionId, not
    // per-PeerId: one peer holding a direct and a relayed connection gets
    // true on the direct handler and false on the relayed handler.
    #[test]
    fn tc_111_043_per_connection_id_discrimination() {
        let peer = make_peer();
        let relay = make_peer();
        let mut behaviour = PersistentKeepAlive::new(HashSet::new());

        let direct: Multiaddr = "/ip4/198.51.100.8/tcp/4001".parse().unwrap();
        let relayed: Multiaddr = format!(
            "/ip4/203.0.113.10/tcp/4001/p2p/{relay}/p2p-circuit/p2p/{peer}"
        )
        .parse()
        .unwrap();

        let cid_direct = ConnectionId::new_unchecked(10);
        let cid_relayed = ConnectionId::new_unchecked(11);
        let direct_handler = behaviour
            .handle_established_outbound_connection(cid_direct, peer, &direct, Endpoint::Dialer, PortUse::Reuse)
            .expect("direct handler");
        let relayed_handler = behaviour
            .handle_established_outbound_connection(cid_relayed, peer, &relayed, Endpoint::Dialer, PortUse::New)
            .expect("relayed handler");

        assert!(direct_handler.connection_keep_alive(), "cid_direct handler returns true");
        assert!(!relayed_handler.connection_keep_alive(), "cid_relayed handler returns false");
    }
}
