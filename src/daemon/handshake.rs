//! Custom libp2p request-response codecs for the Starbitrage handshake and node
//! announcement protocols.
//!
//! # Protocols
//! - `/starbitrage/handshake` — unified protocol `1.0.0` version and reachability negotiation
//! - `/starbitrage/announce` — post-handshake signed peer presence gossip
//! - `/starbitrage/reachability` — async dial-back reachability verdict notices
//!
//! # Wire format
//! All three codecs use the same 4-byte big-endian length-prefix framing defined in
//! [`super::protocol`].  Payloads are JSON-serialized.
//!
//! # Usage
//! Wired into [`super::transport::SbBehaviour`].  The event loop in `sbd.rs`
//! drives the handshake state machine.

use async_trait::async_trait;
use futures::prelude::*;
use libp2p::{request_response, Multiaddr, StreamProtocol};
use serde::{Deserialize, Serialize};
use std::io;

use super::config::Config;
use super::protocol::{
    HandshakePayload, ReachabilityAck, ReachabilityIntent, ReachabilityNotice, RejectPayload,
    SignedAnnouncement, MIN_PROTOCOL_VERSION, PROTOCOL_VERSION,
    ANNOUNCE_PROTOCOL_ID, HANDSHAKE_PROTOCOL_ID, MAX_FRAME_SIZE, REACHABILITY_PROTOCOL_ID,
};

// =============================================================================
// Handshake codec types
// =============================================================================

/// The request sent by the dialing node: its own version and node info.
pub type HandshakeRequest = HandshakePayload;

/// The response sent by the listening node: acceptance or rejection.
///
/// `PartialEq`/`Eq` are derived for codec round-trip tests (both payload
/// types already derive them).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum HandshakeResponse {
    /// Handshake accepted — listener's own version info.
    Ack(HandshakePayload),
    /// Handshake rejected — reason and minimum required version.
    Reject(RejectPayload),
}

// =============================================================================
// Announce codec types
// =============================================================================

/// The request sent when announcing a new peer's presence.
pub type AnnounceRequest = SignedAnnouncement;

/// Minimal acknowledgment that the announcement was received and stored.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AnnounceAck {
    pub ok: bool,
}

// =============================================================================
// Low-level framing helpers (shared by both codecs)
// =============================================================================

/// Read one length-prefixed JSON frame from `io` and deserialize it as `D`.
///
/// Frame format: `[u32 big-endian length][JSON payload bytes]`
async fn read_framed_json<T, D>(io: &mut T) -> io::Result<D>
where
    T: AsyncRead + Unpin + Send,
    D: for<'de> Deserialize<'de>,
{
    let mut len_bytes = [0u8; 4];
    io.read_exact(&mut len_bytes).await?;
    let len = u32::from_be_bytes(len_bytes) as usize;

    if len == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "zero-length payload is invalid",
        ));
    }
    if len > MAX_FRAME_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "frame size {} exceeds maximum {} (DoS protection)",
                len, MAX_FRAME_SIZE
            ),
        ));
    }

    let mut buf = vec![0u8; len];
    io.read_exact(&mut buf).await?;

    serde_json::from_slice(&buf)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("JSON parse: {}", e)))
}

/// Serialize `value` and write it as a length-prefixed frame to `io`.
async fn write_framed_json<T, S>(io: &mut T, value: &S) -> io::Result<()>
where
    T: AsyncWrite + Unpin + Send,
    S: Serialize,
{
    let json = serde_json::to_vec(value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("JSON serialize: {}", e)))?;

    if json.len() > MAX_FRAME_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("serialized message ({} bytes) exceeds MAX_FRAME_SIZE", json.len()),
        ));
    }

    let len = (json.len() as u32).to_be_bytes();
    io.write_all(&len).await?;
    io.write_all(&json).await?;
    Ok(())
}

// =============================================================================
// HandshakeCodec — /starbitrage/handshake
// =============================================================================

/// `request_response::Codec` for the Starbitrage handshake protocol.
#[derive(Debug, Clone, Default)]
pub struct HandshakeCodec;

#[async_trait]
impl request_response::Codec for HandshakeCodec {
    type Protocol = StreamProtocol;
    type Request = HandshakeRequest;
    type Response = HandshakeResponse;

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

// =============================================================================
// AnnounceCodec — /starbitrage/announce
// =============================================================================

/// `request_response::Codec` for the Starbitrage node announcement protocol.
#[derive(Debug, Clone, Default)]
pub struct AnnounceCodec;

#[async_trait]
impl request_response::Codec for AnnounceCodec {
    type Protocol = StreamProtocol;
    type Request = AnnounceRequest;
    type Response = AnnounceAck;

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

// =============================================================================
// Handshake payload construction (issue #111)
// =============================================================================

/// Build the local node's handshake payload from config.
///
/// Issue #89 U2: bootstrap mode is removed, so the handshake always reports
/// the configured `node_type` ("homestar" or "fallow").
///
/// Issue #111 (extension fields):
/// - A node with no `listen_addrs` cannot accept inbound dial-backs and
///   self-declares `ReachabilityIntent::OutboundOnly`, letting the listener
///   settle `UnreachablePromptRelay` inline in a single RTT with zero probes.
/// - `claimed_listen_port` reports the first concrete TCP listen port; port 0
///   (kernel-assigned) is not claimable because the remote cannot know it.
/// - `relay_capable` mirrors the relay-server readiness (TC-111-034): the
///   switch must be on, the server limits must be non-zero, and the node
///   must actually listen — otherwise a reservation could never be served
///   and advertising capability would mislead NAT'd peers.
/// - `observed_ip` and `reachability_verdict` are per-connection listener
///   state, never static config: they stay `None` here and are filled by
///   the inbound handshake handler.
pub fn build_handshake_payload(cfg: &Config) -> HandshakePayload {
    let node_type = cfg.node.node_type.clone();
    let version = env!("CARGO_PKG_VERSION");
    let reachability_intent = if cfg.network.listen_addrs.is_empty() {
        ReachabilityIntent::OutboundOnly
    } else {
        ReachabilityIntent::Auto
    };
    let claimed_listen_port = cfg.network.listen_addrs.iter().find_map(|s| {
        s.parse::<Multiaddr>().ok().and_then(|a| {
            a.iter().find_map(|p| match p {
                libp2p::multiaddr::Protocol::Tcp(port) if port != 0 => Some(port),
                _ => None,
            })
        })
    });
    HandshakePayload {
        protocol_version: PROTOCOL_VERSION.to_string(),
        software_version: version.to_string(),
        min_compatible: MIN_PROTOCOL_VERSION.to_string(),
        node_type,
        reachability_intent,
        claimed_listen_port,
        relay_capable: cfg.network.relay_enabled
            && cfg.network.relay_max_reservations > 0
            && cfg.network.relay_max_circuits > 0
            && !cfg.network.listen_addrs.is_empty(),
        observed_ip: None,
        reachability_verdict: None,
    }
}

// =============================================================================
// ReachabilityCodec — /starbitrage/reachability (issue #111)
// =============================================================================

/// `request_response::Codec` for the Starbitrage reachability notice protocol.
///
/// Reuses the same 4-byte big-endian length-prefixed JSON framing as the
/// handshake codec ([`read_framed_json`] / [`write_framed_json`]); frames are
/// capped at [`MAX_FRAME_SIZE`] (64 KiB).
#[derive(Debug, Clone, Default)]
pub struct ReachabilityCodec;

#[async_trait]
impl request_response::Codec for ReachabilityCodec {
    type Protocol = StreamProtocol;
    type Request = ReachabilityNotice;
    type Response = ReachabilityAck;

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

// =============================================================================
// Convenience constructors
// =============================================================================

/// Build a `request_response::Behaviour` for the handshake protocol.
///
/// Uses a 30-second request timeout to guard against slow or unresponsive peers.
pub fn handshake_behaviour() -> request_response::Behaviour<HandshakeCodec> {
    request_response::Behaviour::new(
        [(
            StreamProtocol::new(HANDSHAKE_PROTOCOL_ID),
            request_response::ProtocolSupport::Full,
        )],
        request_response::Config::default()
            .with_request_timeout(std::time::Duration::from_secs(30)),
    )
}

/// Build a `request_response::Behaviour` for the announce protocol.
///
/// Uses a 10-second request timeout (announcements are short fire-and-forget).
pub fn announce_behaviour() -> request_response::Behaviour<AnnounceCodec> {
    request_response::Behaviour::new(
        [(
            StreamProtocol::new(ANNOUNCE_PROTOCOL_ID),
            request_response::ProtocolSupport::Full,
        )],
        request_response::Config::default()
            .with_request_timeout(std::time::Duration::from_secs(10)),
    )
}

/// Build a `request_response::Behaviour` for the reachability notice protocol
/// (`/starbitrage/reachability`, issue #111).
///
/// Uses a 10-second request timeout: the notice is a tiny message delivered
/// over an already-established connection, so anything slower is a dead link
/// and is reaped by the request-response machinery (TC-111-007).
pub fn reachability_behaviour() -> request_response::Behaviour<ReachabilityCodec> {
    request_response::Behaviour::new(
        [(
            StreamProtocol::new(REACHABILITY_PROTOCOL_ID),
            request_response::ProtocolSupport::Full,
        )],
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
    // Test-only: asserting the serde-default values a legacy frame decodes to,
    // plus the verdict type for reachability round-trips.  `protocol` is a
    // sibling module of `handshake`'s parent, hence the crate path.
    use crate::daemon::protocol::{ReachabilityIntent, ReachabilityVerdict};
    // Codec read/write methods are trait methods; bring the trait into scope.
    use libp2p::request_response::Codec as _;

    // TC-HSK: All codec types are Send (required for async use).
    #[test]
    fn tc_hsk_codec_types_are_send() {
        fn assert_send<T: Send>() {}
        assert_send::<HandshakeCodec>();
        assert_send::<HandshakeRequest>();
        assert_send::<HandshakeResponse>();
        assert_send::<AnnounceCodec>();
        assert_send::<AnnounceRequest>();
        assert_send::<AnnounceAck>();
        assert_send::<ReachabilityCodec>();
        assert_send::<ReachabilityNotice>();
        assert_send::<ReachabilityAck>();
    }

    // TC-HSK: Ack and Reject variant payload construction uses the extended
    // the 1.0.0 HandshakePayload; the extension fields default here (the
    // serialization-under-test is the variant tagging, not the new fields).
    #[test]
    fn tc_hsk_response_variants_serializable() {
        let ack = HandshakeResponse::Ack(HandshakePayload {
            protocol_version: "1.0.0".to_string(),
            software_version: "0.6.0".to_string(),
            min_compatible: "0.3.0".to_string(),
            node_type: "homestar".to_string(),
            ..HandshakePayload::default()
        });
        let ack_json = serde_json::to_string(&ack).expect("serialize Ack");
        assert!(ack_json.contains("Ack"), "Ack variant tag must appear in JSON");

        let reject = HandshakeResponse::Reject(RejectPayload {
            reason: "UPGRADE_REQUIRED".to_string(),
            required_version: "0.3.0".to_string(),
        });
        let reject_json = serde_json::to_string(&reject).expect("serialize Reject");
        assert!(reject_json.contains("Reject"), "Reject variant tag must appear");

        // Ack and Reject must not be interchangeable.
        assert_ne!(ack_json, reject_json, "Ack and Reject must encode differently");

        // Both must round-trip correctly.
        let rt_ack: HandshakeResponse = serde_json::from_str(&ack_json).expect("deserialize Ack");
        assert!(matches!(rt_ack, HandshakeResponse::Ack(_)));

        let rt_reject: HandshakeResponse = serde_json::from_str(&reject_json).expect("deserialize Reject");
        assert!(matches!(rt_reject, HandshakeResponse::Reject(_)));
    }

    // TC-HSK: Protocol ID constants are valid StreamProtocol paths.
    #[test]
    fn tc_hsk_protocol_id_constants_valid() {
        // StreamProtocol::new panics on invalid protocol paths.
        let _ = StreamProtocol::new(HANDSHAKE_PROTOCOL_ID);
        let _ = StreamProtocol::new(ANNOUNCE_PROTOCOL_ID);
        assert_eq!(HANDSHAKE_PROTOCOL_ID, "/starbitrage/handshake");
        assert_eq!(ANNOUNCE_PROTOCOL_ID, "/starbitrage/announce");
    }

    // TC-HSK-006: Payload with missing field returns error at JSON decode level.
    #[test]
    fn tc_hsk_006_missing_field_returns_error() {
        // Payload missing the required `node_type` field.
        let bad_json = r#"{"protocol_version":"1.0.0","software_version":"0.6.0","min_compatible":"0.3.0"}"#;
        let result: Result<HandshakePayload, _> = serde_json::from_str(bad_json);
        assert!(result.is_err(), "missing required field must cause deserialization error");
    }

    // -------------------------------------------------------------------------
    // Issue #111 reachability codec tests (SE run #1636, Chunk 1)
    // ------------------------------------------------------------------------

    /// In-memory `AsyncWrite` sink collecting bytes (test-only).
    struct VecWriter(Vec<u8>);

    impl futures::AsyncWrite for VecWriter {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<io::Result<usize>> {
            self.0.extend_from_slice(buf);
            std::task::Poll::Ready(Ok(buf.len()))
        }
        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
        fn poll_close(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    /// Wrap `payload` in a 4-byte big-endian length-prefixed frame.
    fn frame(payload: &[u8]) -> Vec<u8> {
        let mut f = (payload.len() as u32).to_be_bytes().to_vec();
        f.extend_from_slice(payload);
        f
    }

    fn hs_proto() -> StreamProtocol {
        StreamProtocol::new(HANDSHAKE_PROTOCOL_ID)
    }

    fn reach_proto() -> StreamProtocol {
        StreamProtocol::new(REACHABILITY_PROTOCOL_ID)
    }

    /// Read one request frame from `bytes` using the handshake codec.
    async fn hs_read_request(bytes: Vec<u8>) -> io::Result<HandshakeRequest> {
        let mut codec = HandshakeCodec;
        let mut cur = futures::io::Cursor::new(bytes);
        codec.read_request(&hs_proto(), &mut cur).await
    }

    /// Read one response frame from `bytes` using the handshake codec.
    async fn hs_read_response(bytes: Vec<u8>) -> io::Result<HandshakeResponse> {
        let mut codec = HandshakeCodec;
        let mut cur = futures::io::Cursor::new(bytes);
        codec.read_response(&hs_proto(), &mut cur).await
    }

    /// Read one request frame from `bytes` using the reachability codec.
    async fn reach_read_request(bytes: Vec<u8>) -> io::Result<ReachabilityNotice> {
        let mut codec = ReachabilityCodec;
        let mut cur = futures::io::Cursor::new(bytes);
        codec.read_request(&reach_proto(), &mut cur).await
    }

    /// Read one response frame from `bytes` using the reachability codec.
    async fn reach_read_response(bytes: Vec<u8>) -> io::Result<ReachabilityAck> {
        let mut codec = ReachabilityCodec;
        let mut cur = futures::io::Cursor::new(bytes);
        codec.read_response(&reach_proto(), &mut cur).await
    }

    // TC-111-004 (unit portion): a raw 0.7.1 (protocol 2.0.0) four-field
    // handshake JSON decodes cleanly through the 1.0.0 codec via
    // #[serde(default)] — zero JSON parse errors — with the extension fields
    // defaulted, and the listener's UPGRADE_REQUIRED rejection round-trips.
    // The full sbd listener integration (disconnect + 0 PeerManager entries)
    // lands with the Chunk 3 event-loop wiring.
    #[tokio::test]
    async fn tc_111_004_legacy_2_0_0_frame_decodes_and_reject_round_trips() {
        let raw =
            br#"{"protocol_version":"2.0.0","software_version":"0.7.1","min_compatible":"2.0.0","node_type":"homestar"}"#;
        let req = hs_read_request(frame(raw))
            .await
            .expect("0.7.1 4-field JSON must decode cleanly via serde(default)");
        assert_eq!(req.protocol_version, "2.0.0");
        assert_eq!(req.software_version, "0.7.1");
        assert_eq!(req.node_type, "homestar");
        // Derivation: the #[serde(default)] extension values a 2.0.0 frame
        // cannot carry — Auto intent, no claimed port, no relay capability, no
        // observed IP, no verdict.
        assert_eq!(req.reachability_intent, ReachabilityIntent::Auto);
        assert_eq!(req.claimed_listen_port, None);
        assert!(!req.relay_capable);
        assert_eq!(req.observed_ip, None);
        assert_eq!(req.reachability_verdict, None);

        // The listener answers with Reject(UPGRADE_REQUIRED, 1.0.0); that
        // response must serialize and parse back through the same codec.
        let reject = HandshakeResponse::Reject(RejectPayload {
            reason: "UPGRADE_REQUIRED".to_string(),
            required_version: "1.0.0".to_string(),
        });
        let mut w = VecWriter(Vec::new());
        HandshakeCodec
            .write_response(&hs_proto(), &mut w, reject.clone())
            .await
            .expect("write rejection");
        let parsed = hs_read_response(w.0)
            .await
            .expect("rejection must round-trip through the codec");
        assert_eq!(
            parsed,
            reject,
            "Reject(UPGRADE_REQUIRED, 1.0.0) must round-trip losslessly"
        );
    }

    // TC-111-007: the reachability protocol id is a valid StreamProtocol, all
    // codec types and the constructed behaviour are Send, all three verdicts
    // plus the ack round-trip, and the behaviour is built with a 10 s timeout.
    #[test]
    fn tc_111_007_reachability_behaviour_and_codec_round_trip() {
        // StreamProtocol::new panics on invalid protocol paths.
        let _ = StreamProtocol::new(REACHABILITY_PROTOCOL_ID);
        assert_eq!(REACHABILITY_PROTOCOL_ID, "/starbitrage/reachability");

        fn assert_send<T: Send>() {}
        assert_send::<ReachabilityCodec>();
        assert_send::<ReachabilityNotice>();
        assert_send::<ReachabilityAck>();
        assert_send::<request_response::Behaviour<ReachabilityCodec>>();

        // Constructing the behaviour must not panic.
        let _behaviour = reachability_behaviour();

        // The 10 s request timeout is asserted structurally: the behaviour
        // type does not expose its config, so we source-scan the production
        // function body for the with_request_timeout call (same technique as
        // the TC-96 source-scan guards).
        let src = include_str!("handshake.rs");
        let body = production_function_body(src, "reachability_behaviour");
        assert!(
            body.contains("with_request_timeout(std::time::Duration::from_secs(10))"),
            "reachability_behaviour must configure a 10 s request timeout; got:\n{body}"
        );
    }

    // TC-111-007 (codec leg): all three verdict variants and the ack round-trip
    // through the reachability codec's request/response paths.
    #[tokio::test]
    async fn tc_111_007_reachability_codec_round_trips() {
        for (verdict, tested, relay_available) in [
            (ReachabilityVerdict::DirectReachable, "/ip4/203.0.113.55/tcp/4001/p2p/12D3KooWD".to_string(), true),
            (ReachabilityVerdict::ProbePending, "/ip4/203.0.113.55/tcp/4001/p2p/12D3KooWD".to_string(), true),
            (ReachabilityVerdict::UnreachablePromptRelay, "/ip4/198.51.100.25/tcp/19401/p2p/12D3KooWD".to_string(), false),
        ] {
            let notice = ReachabilityNotice {
                verdict,
                tested_addr: Some(tested),
                relay_available,
            };
            let mut w = VecWriter(Vec::new());
            ReachabilityCodec
                .write_request(&reach_proto(), &mut w, notice.clone())
                .await
                .expect("write notice");
            let parsed = reach_read_request(w.0).await.expect("read notice");
            assert_eq!(parsed, notice, "notice must round-trip for {verdict:?}");

            let ack = ReachabilityAck { ok: true };
            let mut w = VecWriter(Vec::new());
            ReachabilityCodec
                .write_response(&reach_proto(), &mut w, ack.clone())
                .await
                .expect("write ack");
            let parsed = reach_read_response(w.0).await.expect("read ack");
            assert_eq!(parsed, ack, "ack must round-trip");
        }
    }

    // TC-111-008 [ADV][BVA]: a zero-byte payload header is rejected with
    // InvalidData by both codecs on both directions; no panic.
    #[tokio::test]
    async fn tc_111_008_zero_length_frame_rejected_everywhere() {
        let zero = vec![0u8, 0, 0, 0];
        // Normalize every call to io::Result<()> so the heterogeneous
        // request/response types can share one assertion loop.
        let results: Vec<(&str, io::Result<()>)> = vec![
            (
                "hs read_request",
                hs_read_request(zero.clone()).await.map(|_| ()),
            ),
            (
                "hs read_response",
                hs_read_response(zero.clone()).await.map(|_| ()),
            ),
            (
                "reach read_request",
                reach_read_request(zero.clone()).await.map(|_| ()),
            ),
            (
                "reach read_response",
                reach_read_response(zero.clone()).await.map(|_| ()),
            ),
        ];
        for (label, result) in results {
            let err = result.expect_err("zero-length frame must fail");
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{label}: {err}");
            assert!(
                err.to_string().contains("zero-length"),
                "{label} error must mention zero-length; got: {err}"
            );
        }
    }

    // TC-111-009 [ADV][BVA]: a valid JSON frame of exactly MAX_FRAME_SIZE
    // decodes; headers of MAX_FRAME_SIZE + 1 and 0xFFFF_FFFF fail immediately
    // with InvalidData, before any large allocation.
    #[tokio::test]
    async fn tc_111_009_frame_size_boundaries() {
        // (a) exactly MAX_FRAME_SIZE (65536) bytes of valid JSON (trailing
        // whitespace is legal JSON) must decode.
        let json = br#"{"verdict":"probe_pending","tested_addr":null,"relay_available":false}"#;
        assert_eq!(MAX_FRAME_SIZE, 65536, "MAX_FRAME_SIZE must be 64 KiB");
        let mut padded = json.to_vec();
        padded.resize(MAX_FRAME_SIZE, b' ');
        let notice = reach_read_request(frame(&padded))
            .await
            .expect("a valid frame of exactly MAX_FRAME_SIZE must decode");
        assert_eq!(notice.verdict, ReachabilityVerdict::ProbePending);

        // (b) headers one past the ceiling and the u32 maximum fail fast.
        let mut oversize = (MAX_FRAME_SIZE as u32 + 1).to_be_bytes().to_vec();
        oversize.extend_from_slice(b"{}");
        let err = reach_read_request(oversize)
            .await
            .expect_err("MAX_FRAME_SIZE + 1 header must fail");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("exceeds maximum"));

        let mut huge = 0xFFFF_FFFFu32.to_be_bytes().to_vec();
        huge.extend_from_slice(b"{}");
        let err = hs_read_request(huge)
            .await
            .expect_err("0xFFFF_FFFF header must fail");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("exceeds maximum"));
    }

    // TC-111-010 [ADV]: truncated payloads and partial headers return
    // UnexpectedEof cleanly; zero panic.
    #[tokio::test]
    async fn tc_111_010_truncated_streams_return_unexpected_eof() {
        // Header claims 180 bytes but only 47 payload bytes arrive.
        let mut truncated = 180u32.to_be_bytes().to_vec();
        truncated.extend_from_slice(&[0u8; 47]);
        // Normalize to io::Result<()> so all four calls share one loop.
        let results: Vec<(&str, io::Result<()>)> = vec![
            (
                "hs read_request",
                hs_read_request(truncated.clone()).await.map(|_| ()),
            ),
            (
                "hs read_response",
                hs_read_response(truncated.clone()).await.map(|_| ()),
            ),
            (
                "reach read_request",
                reach_read_request(truncated.clone()).await.map(|_| ()),
            ),
            (
                "reach read_response",
                reach_read_response(truncated.clone()).await.map(|_| ()),
            ),
        ];
        for (label, result) in results {
            let err = result.expect_err("truncated frame must fail");
            assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof, "{label}: {err}");
        }

        // 3-byte partial header: read_exact cannot complete the u32 header.
        let partial = vec![0x00, 0x00, 0x01];
        let partial_results: Vec<(&str, io::Result<()>)> = vec![
            ("hs read_request", hs_read_request(partial.clone()).await.map(|_| ())),
            (
                "reach read_request",
                reach_read_request(partial.clone()).await.map(|_| ()),
            ),
        ];
        for (label, result) in partial_results {
            let err = result.expect_err("partial header must fail");
            assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof, "{label}: {err}");
        }
    }

    // TC-111-011 [ADV]: length-valid frames containing malformed JSON,
    // non-UTF8 bytes, or an unknown verdict variant all fail with
    // InvalidData; no panic.
    #[tokio::test]
    async fn tc_111_011_malformed_payloads_return_invalid_data() {
        let bad_json: Vec<(&str, Vec<u8>)> = vec![
            (
                "malformed json",
                frame(b"{bad_json"),
            ),
            ("non-utf8", frame(&[0xFF, 0xFE, 0x80])),
            (
                "unknown verdict variant",
                frame(br#"{"verdict":"bogus","tested_addr":null,"relay_available":false}"#),
            ),
        ];
        for (label, bytes) in bad_json {
            let err = reach_read_request(bytes.clone())
                .await
                .expect_err("malformed payload must fail");
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{label}: {err}");
            assert!(
                err.to_string().contains("JSON parse"),
                "{label} error must mention JSON parse; got: {err}"
            );
        }

        // The handshake codec rejects the same classes.
        let err = hs_read_request(frame(b"{bad_json"))
            .await
            .expect_err("malformed handshake payload must fail");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    // TC-111-012 [ADV]: #[serde(default)] applies strictly to the
    // extension fields — a payload missing a core legacy field (node_type or
    // protocol_version) still fails deserialization, preserving tc_hsk_006.
    #[test]
    fn tc_111_012_missing_core_fields_still_fail() {
        for bad in [
            // Missing node_type.
            r#"{"protocol_version":"1.0.0","software_version":"0.8.0","min_compatible":"1.0.0"}"#,
            // Missing protocol_version.
            r#"{"software_version":"0.8.0","min_compatible":"1.0.0","node_type":"homestar"}"#,
        ] {
            let result: Result<HandshakePayload, _> = serde_json::from_str(bad);
            assert!(
                result.is_err(),
                "missing core field must fail: {bad}"
            );
        }

        // Control: all four core fields present (no extension fields)
        // decodes cleanly — the 0.7.1 shape.
        let ok = r#"{"protocol_version":"2.0.0","software_version":"0.7.1","min_compatible":"2.0.0","node_type":"homestar"}"#;
        let payload: HandshakePayload =
            serde_json::from_str(ok).expect("4-field 0.7.1 shape must decode via serde(default)");
        assert_eq!(payload.reachability_intent, ReachabilityIntent::Auto);
    }

    /// Extract the full body of the (single) production function `name` from
    /// `src` by brace matching from its first `{`.  Used by the source-scan
    /// style assertions (same technique as transport.rs's TC-96 guards).
    fn production_function_body(src: &str, name: &str) -> String {
        let sig = format!("fn {name}(");
        let start = src.find(&sig).unwrap_or_else(|| panic!("no fn {name} in src"));
        let after_sig = &src[start..];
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
        after_sig[..end].to_string()
    }
}
