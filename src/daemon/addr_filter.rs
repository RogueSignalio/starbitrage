//! Multiaddress classification for peer-address filtering (issue #96).
//!
//! Learned addresses are classified into scopes.  Loopback, link-local,
//! unspecified and multicast addresses are not storable or gossipable unless
//! they come from explicit operator config (`favored_peers` / `bootstrap_nodes`).
//! Private, CGNAT, ULA, public and DNS addresses are kept so LAN play works.

use libp2p::{multiaddr::Protocol, Multiaddr};

/// Scope of a multiaddress for filtering decisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AddrScope {
    /// Loopback (`127.0.0.0/8`, `::1`, `/dns*/localhost`).
    Loopback,
    /// Unspecified / broadcast (`0.0.0.0/8`, `::`, `255.255.255.255`).
    Unspecified,
    /// Link-local (`169.254.0.0/16`, `fe80::/10`).
    LinkLocal,
    /// Multicast (`224.0.0.0/4`, `ff00::/8`).
    Multicast,
    /// Private / CGNAT / RFC 2544 benchmark / ULA (`10/8`, `172.16/12`,
    /// `192.168/16`, `100.64/10`, `198.18.0.0/15`, `fc00::/7`).
    Private,
    /// Routable public address.
    Public,
    /// DNS name (other than `localhost`).
    Dns,
    /// Address that cannot be classified.
    Unknown,
}

/// Classify the network scope of `addr`.
///
/// For `/p2p-circuit` addresses the relay prefix (everything before the
/// `/p2p-circuit` component) is classified.
pub fn addr_scope(addr: &Multiaddr) -> AddrScope {
    let maybe_prefix = circuit_relay_prefix(addr);
    let target = maybe_prefix.as_ref().unwrap_or(addr);
    classify_prefix(target)
}

/// True if an address learned from a remote peer may be stored persistently.
///
/// Context-free fallback predicate (issue #96 legacy): `Private` remains
/// storable so LAN-learned addresses survive restarts and `prune_unroutable`
/// keeps them until the connection-aware seams migrate (issue #111, SE run
/// #1636 Chunks 2-3).  Once scoped wiring lands, connection-context calls
/// should use [`is_storable_for_connection`]; this function remains for
/// operator-config addresses and callers without connection context.
pub fn is_storable(addr: &Multiaddr) -> bool {
    matches!(
        addr_scope(addr),
        AddrScope::Private | AddrScope::Public | AddrScope::Dns
    )
}

/// True if an address may be advertised to other peers (Announce / Kademlia).
///
/// Re-baselined for issue #111 A4 (was "same set as storable" under the #96
/// Ruling 2 stopgap): only `Public`/`Dns`-scoped addresses are globally
/// gossipable.  Private/CGNAT/ULA addresses must never leak into public
/// `peers.json` or Kademlia routing tables; they may still be shared with
/// peers the connection to which is itself private via
/// [`is_gossipable_to_peer`].
pub fn is_gossipable(addr: &Multiaddr) -> bool {
    is_globally_routable(addr)
}

/// True if `addr` is globally routable: `Public` or `Dns` scope, including a
/// `/p2p-circuit` address whose relay prefix is `Public`/`Dns` (issue #111).
///
/// Callers feeding Kademlia should combine with [`is_relayed_addr`]:
/// `is_globally_routable(addr) && !is_relayed_addr(addr)` — a public-relay
/// circuit is dialable but must never enter `kad.add_address` (constraint 6).
pub fn is_globally_routable(addr: &Multiaddr) -> bool {
    matches!(addr_scope(addr), AddrScope::Public | AddrScope::Dns)
}

/// True if `addr` contains a `Protocol::P2pCircuit` component, i.e. it is a
/// relayed circuit address (issue #111).
///
/// Used with [`is_globally_routable`] as the Kademlia exclusion guard, and by
/// keep-alive to treat on-demand circuits as non-standing connections.
pub fn is_relayed_addr(addr: &Multiaddr) -> bool {
    addr.iter().any(|p| matches!(p, Protocol::P2pCircuit))
}

/// True if a candidate `addr` learned over a connection whose remote endpoint
/// is `connection_remote_addr` may be stored in `PeerManager` (issue #111 A4
/// scope-matching, TC-111-052..055).
///
/// - `Public`/`Dns` candidates (including public-relay `/p2p-circuit`) are
///   storable on any connection scope.
/// - `Private` candidates are storable only when the connection itself is
///   `Private`-scoped (LAN play); a connection relayed through a *public*
///   relay is `Public`-scoped, so private IPs are rejected over such links.
/// - Unroutable scopes (loopback, unspecified, link-local, multicast) are
///   never storable; operator `config_addrs` bypass this check in
///   `PeerManager`, not here.
/// - `None` connection context is treated as `Public` (conservative:
///   without scope evidence, private addresses are rejected).
pub fn is_storable_for_connection(
    addr: &Multiaddr,
    connection_remote_addr: Option<&Multiaddr>,
) -> bool {
    scoped_addr_allowed(addr, connection_remote_addr)
}

/// True if a candidate `addr` may be gossiped to the peer at the far end of
/// `recipient_remote_addr` (issue #111 A4, TC-111-052..055).
///
/// Mirrors [`is_storable_for_connection`]: private addresses may be announced
/// to private-link peers only — never to public peers — while public/DNS
/// addresses (including public-relay circuits) go to everyone.
pub fn is_gossipable_to_peer(
    addr: &Multiaddr,
    recipient_remote_addr: Option<&Multiaddr>,
) -> bool {
    scoped_addr_allowed(addr, recipient_remote_addr)
}

/// Shared scope-matching core for the two scoped predicates above.
fn scoped_addr_allowed(addr: &Multiaddr, conn: Option<&Multiaddr>) -> bool {
    match addr_scope(addr) {
        AddrScope::Public | AddrScope::Dns => true,
        AddrScope::Private => {
            // A private address is only shareable over a private link.  A
            // /p2p-circuit connection is scoped by its relay prefix, so a
            // private IP is correctly rejected over a public relay (the relay
            // could be anywhere on the internet).
            matches!(conn.map(addr_scope), Some(AddrScope::Private))
        }
        _ => false,
    }
}

/// Return the relay prefix of a `/p2p-circuit` address, if present.
fn circuit_relay_prefix(addr: &Multiaddr) -> Option<Multiaddr> {
    let protos: Vec<Protocol> = addr.iter().collect();
    let pos = protos.iter().position(|p| matches!(p, Protocol::P2pCircuit))?;
    let mut prefix = Multiaddr::empty();
    for p in &protos[..pos] {
        prefix.push(p.clone());
    }
    Some(prefix)
}

fn classify_prefix(addr: &Multiaddr) -> AddrScope {
    for p in addr.iter() {
        match p {
            Protocol::Ip4(ip) => return classify_ipv4(ip),
            Protocol::Ip6(ip) => return classify_ipv6(ip),
            Protocol::Dns4(name) | Protocol::Dns6(name) | Protocol::Dnsaddr(name) => {
                return classify_dns(&name);
            }
            _ => continue,
        }
    }
    AddrScope::Unknown
}

fn classify_ipv4(ip: std::net::Ipv4Addr) -> AddrScope {
    let octets = ip.octets();
    if octets[0] == 127 {
        return AddrScope::Loopback;
    }
    if octets[0] == 0 {
        return AddrScope::Unspecified;
    }
    if ip == std::net::Ipv4Addr::BROADCAST {
        return AddrScope::Unspecified;
    }
    if octets[0] == 169 && octets[1] == 254 {
        return AddrScope::LinkLocal;
    }
    if octets[0] >= 224 && octets[0] <= 239 {
        return AddrScope::Multicast;
    }
    if octets[0] == 10
        || (octets[0] == 172 && octets[1] >= 16 && octets[1] <= 31)
        || (octets[0] == 192 && octets[1] == 168)
        || (octets[0] == 100 && octets[1] >= 64 && octets[1] <= 127)
        // #113: RFC 2544 benchmarking range 198.18.0.0/15
        // (198.18.0.0 ..= 198.19.255.255) is used by cloud NAT gateways and
        // benchmark tools; it is NOT globally routable, so scope it Private
        // (TC-113-001).  The RFC 5737 documentation blocks (192.0.2.0/24,
        // 198.51.100.0/24, 203.0.113.0/24) deliberately remain Public —
        // unit fixtures and Docker-NAT tests dial them (TC-113-002).
        || (octets[0] == 198 && (octets[1] == 18 || octets[1] == 19))
    {
        return AddrScope::Private;
    }
    AddrScope::Public
}

fn classify_ipv6(ip: std::net::Ipv6Addr) -> AddrScope {
    if ip.is_loopback() {
        return AddrScope::Loopback;
    }
    if ip.is_unspecified() {
        return AddrScope::Unspecified;
    }
    if ip.is_multicast() {
        return AddrScope::Multicast;
    }
    // Link-local fe80::/10.
    let octets = ip.octets();
    if (octets[0] & 0b11111110) == 0b11111110 && octets[1] == 0x80 {
        return AddrScope::LinkLocal;
    }
    // ULA fc00::/7.
    if (octets[0] & 0xfe) == 0xfc {
        return AddrScope::Private;
    }
    AddrScope::Public
}

fn classify_dns(name: &str) -> AddrScope {
    // Case-insensitive localhost match, including trailing dot if any.
    let host = name.trim_end_matches('.');
    if host.eq_ignore_ascii_case("localhost") {
        AddrScope::Loopback
    } else {
        AddrScope::Dns
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(addr: &str) -> AddrScope {
        let m: Multiaddr = addr.parse().unwrap();
        addr_scope(&m)
    }

    fn storable(addr: &str) -> bool {
        let m: Multiaddr = addr.parse().unwrap();
        is_storable(&m)
    }

    fn gossipable(addr: &str) -> bool {
        let m: Multiaddr = addr.parse().unwrap();
        is_gossipable(&m)
    }

    // TC-96-060: IPv4 loopback is Loopback, not storable/gossipable.
    #[test]
    fn tc_96_060_ipv4_loopback() {
        let s = scope("/ip4/127.0.0.1/tcp/4001");
        assert_eq!(s, AddrScope::Loopback);
        assert!(!storable("/ip4/127.0.0.1/tcp/4001"));
        assert!(!gossipable("/ip4/127.0.0.1/tcp/4001"));
    }

    // TC-96-061: IPv6 loopback is Loopback.
    #[test]
    fn tc_96_061_ipv6_loopback() {
        let s = scope("/ip6/::1/tcp/4001");
        assert_eq!(s, AddrScope::Loopback);
        assert!(!storable("/ip6/::1/tcp/4001"));
    }

    // TC-96-062: DNS localhost is Loopback.
    #[test]
    fn tc_96_062_dns_localhost() {
        assert_eq!(scope("/dns4/localhost/tcp/4001"), AddrScope::Loopback);
        assert_eq!(scope("/dns6/localhost/tcp/4001"), AddrScope::Loopback);
        assert!(!storable("/dns4/localhost/tcp/4001"));
    }

    // TC-96-063: unspecified addresses are Unspecified.
    #[test]
    fn tc_96_063_unspecified() {
        assert_eq!(scope("/ip4/0.0.0.0/tcp/4001"), AddrScope::Unspecified);
        assert_eq!(scope("/ip6/::/tcp/4001"), AddrScope::Unspecified);
        assert!(!storable("/ip4/0.0.0.0/tcp/4001"));
    }

    // TC-96-064: 0.0.0.0/8 is Unspecified.
    #[test]
    fn tc_96_064_zero_network() {
        assert_eq!(scope("/ip4/0.5.0.1/tcp/4001"), AddrScope::Unspecified);
        assert!(!storable("/ip4/0.5.0.1/tcp/4001"));
    }

    // TC-96-065: link-local addresses are LinkLocal.
    #[test]
    fn tc_96_065_link_local() {
        assert_eq!(scope("/ip4/169.254.1.1/tcp/4001"), AddrScope::LinkLocal);
        assert_eq!(scope("/ip6/fe80::1/tcp/4001"), AddrScope::LinkLocal);
        assert!(!storable("/ip4/169.254.1.1/tcp/4001"));
    }

    // TC-96-066: multicast addresses are Multicast.
    #[test]
    fn tc_96_066_multicast() {
        assert_eq!(scope("/ip4/224.0.0.1/tcp/4001"), AddrScope::Multicast);
        assert!(!storable("/ip4/224.0.0.1/tcp/4001"));
    }

    // TC-96-067: broadcast address is Unspecified (not storable/gossipable).
    #[test]
    fn tc_96_067_broadcast() {
        assert_eq!(scope("/ip4/255.255.255.255/tcp/4001"), AddrScope::Unspecified);
        assert!(!storable("/ip4/255.255.255.255/tcp/4001"));
    }

    // TC-96-068/069: /p2p-circuit uses the relay prefix for classification.
    #[test]
    fn tc_96_068_069_p2p_circuit_relay_scope() {
        let relay = "12D3KooWAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let dst = "12D3KooWBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
        let loopback = format!(
            "/ip4/127.0.0.1/tcp/4001/p2p/{}/p2p-circuit/p2p/{}",
            relay, dst
        );
        assert_eq!(scope(&loopback), AddrScope::Loopback);
        assert!(!storable(&loopback));

        let public = format!(
            "/ip4/203.0.113.5/tcp/4001/p2p/{}/p2p-circuit/p2p/{}",
            relay, dst
        );
        assert_eq!(scope(&public), AddrScope::Public);
        assert!(storable(&public));
        assert!(gossipable(&public));
    }

    // TC-96-070 (re-baselined for issue #111 A4, SE run #1636): private,
    // CGNAT and ULA addresses are still classified AddrScope::Private and
    // remain storable in the context-free fallback (LAN persistence), but
    // they are no longer globally gossipable — only over private links via
    // is_gossipable_to_peer (the 0.7.1 assertion `assert!(gossipable(c))`
    // is superseded).
    #[test]
    fn tc_96_070_private_cgnat_ula() {
        let cases = [
            "/ip4/10.0.0.5/tcp/4001",
            "/ip4/172.16.0.1/tcp/4001",
            "/ip4/192.168.1.1/tcp/4001",
            "/ip4/100.64.0.1/tcp/4001",
            "/ip6/fc00::1/tcp/4001",
        ];
        for c in cases {
            assert_eq!(
                scope(c),
                AddrScope::Private,
                "{c} should be classified Private"
            );
            assert!(storable(c), "{c} should be storable");
            assert!(!gossipable(c), "{c} must not be globally gossipable under #111 A4");
        }
    }

    // TC-96-071: public IPv4 and DNS names are kept.
    #[test]
    fn tc_96_071_public_and_dns() {
        assert_eq!(scope("/ip4/203.0.113.5/tcp/4001"), AddrScope::Public);
        assert!(storable("/ip4/203.0.113.5/tcp/4001"));
        assert!(gossipable("/ip4/203.0.113.5/tcp/4001"));

        assert_eq!(scope("/dns4/example.com/tcp/4001"), AddrScope::Dns);
        assert!(storable("/dns4/example.com/tcp/4001"));
        assert!(gossipable("/dns4/example.com/tcp/4001"));
    }

    // -------------------------------------------------------------------------
    // Issue #111 scope-matched filtering tests (SE run #1636, Chunk 1)
    // -------------------------------------------------------------------------

    fn m(addr: &str) -> Multiaddr {
        addr.parse().expect("valid multiaddr")
    }

    // TC-111-052: unroutable candidate addresses are rejected by both scoped
    // predicates on BOTH Public and Private connection scopes (preserving
    // TC-96-060..068).
    #[test]
    fn tc_111_052_unroutable_rejected_on_all_connection_scopes() {
        let relay = "12D3KooWAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let dst = "12D3KooWBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
        let candidates = [
            "/ip4/127.0.0.1/tcp/4001".to_string(),
            "/ip6/::1/tcp/4001".to_string(),
            "/dns4/localhost/tcp/4001".to_string(),
            "/ip4/0.0.0.0/tcp/4001".to_string(),
            "/ip4/0.5.0.1/tcp/4001".to_string(),
            "/ip6/::/tcp/4001".to_string(),
            "/ip4/255.255.255.255/tcp/4001".to_string(),
            "/ip4/169.254.1.1/tcp/4001".to_string(),
            "/ip6/fe80::1/tcp/4001".to_string(),
            "/ip4/224.0.0.1/tcp/4001".to_string(),
            // Loopback-relay /p2p-circuit: relay prefix classifies it.
            format!("/ip4/127.0.0.1/tcp/4001/p2p/{relay}/p2p-circuit/p2p/{dst}"),
        ];
        let public_conn = m("/ip4/203.0.113.1/tcp/4001");
        let private_conn = m("/ip4/192.168.1.1/tcp/4001");
        for c in &candidates {
            let addr = m(c);
            for conn in [&public_conn, &private_conn] {
                assert!(
                    !is_storable_for_connection(&addr, Some(conn)),
                    "{c} must not be storable over {:?}",
                    conn
                );
                assert!(
                    !is_gossipable_to_peer(&addr, Some(conn)),
                    "{c} must not be gossipable over {:?}",
                    conn
                );
            }
        }
    }

    // TC-111-053 [BVA]: exact CIDR boundary neighbours of every private range
    // flip storability/gossipability precisely at the RFC1918/CGNAT/ULA
    // edges when evaluated over a Public connection.
    #[test]
    fn tc_111_053_private_range_boundaries_over_public_connection() {
        let public_conn = m("/ip4/54.83.69.0/tcp/41200");
        let private_cases = [
            // 10/8 boundaries.
            "/ip4/10.0.0.1/tcp/4001",
            "/ip4/10.255.255.254/tcp/4001",
            // 172.16/12 boundaries: 172.15.255.254 and 172.32.0.1 are public.
            "/ip4/172.16.0.1/tcp/4001",
            "/ip4/172.17.0.1/tcp/4001",
            "/ip4/172.30.0.2/tcp/4001",
            "/ip4/172.31.255.254/tcp/4001",
            // 192.168/16.
            "/ip4/192.168.1.10/tcp/4001",
            // 100.64/10 (CGNAT) boundaries: 100.63.255.254 and 100.128.0.1 public.
            "/ip4/100.64.0.1/tcp/4001",
            "/ip4/100.127.255.254/tcp/4001",
            // ULA fc00::/7 boundaries: fbff::1 and fe00::1 are public.
            "/ip6/fc00::1/tcp/4001",
            "/ip6/fd12:3456::1/tcp/4001",
        ];
        for c in private_cases {
            let addr = m(c);
            assert!(
                !is_storable_for_connection(&addr, Some(&public_conn)),
                "{c} is private and must not be stored over a public connection"
            );
            assert!(!is_gossipable_to_peer(&addr, Some(&public_conn)));
        }
        let public_neighbor_cases = [
            "/ip4/172.15.255.254/tcp/4001",
            "/ip4/172.32.0.1/tcp/4001",
            "/ip4/100.63.255.254/tcp/4001",
            "/ip4/100.128.0.1/tcp/4001",
            "/ip4/203.0.113.5/tcp/4001",
            "/ip6/fbff::1/tcp/4001",
            "/ip6/fe00::1/tcp/4001",
            "/dns4/example.org/tcp/4001",
        ];
        for c in public_neighbor_cases {
            let addr = m(c);
            assert!(
                is_storable_for_connection(&addr, Some(&public_conn)),
                "{c} is public/DNS and must be storable over a public connection"
            );
            assert!(is_gossipable_to_peer(&addr, Some(&public_conn)));
        }
    }

    // TC-111-054: a private LAN address is storable/gossipable only over a
    // private link — a public connection, or one relayed through a PUBLIC
    // relay (whose outer scope is Public), rejects it.
    #[test]
    fn tc_111_054_private_addr_scope_matches_connection_scope() {
        let relay = "12D3KooWAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let dst = "12D3KooWBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
        let addr = m("/ip4/192.168.88.15/tcp/4001");
        let lan_conn = m("/ip4/192.168.88.20/tcp/52000");
        let pub_conn = m("/ip4/198.51.100.10/tcp/4001");
        let relayed_pub_conn = m(&format!(
            "/ip4/203.0.113.10/tcp/4001/p2p/{relay}/p2p-circuit/p2p/{dst}"
        ));

        // Sanity: the public-relayed connection itself is Public-scoped —
        // addr_scope classifies a /p2p-circuit by its relay prefix.
        assert_eq!(addr_scope(&relayed_pub_conn), AddrScope::Public);

        assert!(is_storable_for_connection(&addr, Some(&lan_conn)));
        assert!(!is_storable_for_connection(&addr, Some(&pub_conn)));
        // A connection relayed through a public relay has Public outer scope,
        // so the private candidate is rejected over it too.
        assert!(!is_storable_for_connection(&addr, Some(&relayed_pub_conn)));

        assert!(is_gossipable_to_peer(&addr, Some(&lan_conn)));
        assert!(!is_gossipable_to_peer(&addr, Some(&pub_conn)));
    }

    // TC-111-055: /p2p-circuit candidates follow their relay prefix for
    // storability and per-peer gossip, but both public- and private-relay
    // circuits stay excluded from Kademlia (`is_globally_routable(addr)
    // && !is_relayed_addr(addr)` is false — they are never fed to
    // `kad.add_address`, constraint 6).
    #[test]
    fn tc_111_055_circuit_addresses_scoped_by_relay_prefix() {
        let relay = "12D3KooWAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let dst = "12D3KooWBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
        let pub_conn = m("/ip4/198.51.100.10/tcp/4001");
        let lan_conn = m("/ip4/192.168.88.20/tcp/52000");

        let public_relay_circuit = m(&format!(
            "/ip4/203.0.113.5/tcp/4001/p2p/{relay}/p2p-circuit/p2p/{dst}"
        ));
        let dns_relay_circuit = m(&format!(
            "/dns4/starbitrage.roguesignal.io/tcp/4001/p2p/{relay}/p2p-circuit/p2p/{dst}"
        ));
        let private_relay_circuit = m(&format!(
            "/ip4/10.10.0.2/tcp/4001/p2p/{relay}/p2p-circuit/p2p/{dst}"
        ));

        // (a) Public/DNS-relay circuits: storable and gossipable on BOTH
        // Public and Private links.
        for circuit in [&public_relay_circuit, &dns_relay_circuit] {
            for conn in [&pub_conn, &lan_conn] {
                assert!(
                    is_storable_for_connection(circuit, Some(conn)),
                    "{circuit} must be storable over both link scopes"
                );
                assert!(
                    is_gossipable_to_peer(circuit, Some(conn)),
                    "{circuit} must be gossipable to peers on both link scopes"
                );
            }
            assert!(is_globally_routable(circuit));
            assert!(is_relayed_addr(circuit));
        }

        // (b) Private-relay circuit: storable/gossipable ONLY over Private links.
        assert!(is_storable_for_connection(&private_relay_circuit, Some(&lan_conn)));
        assert!(!is_storable_for_connection(&private_relay_circuit, Some(&pub_conn)));
        assert!(is_gossipable_to_peer(&private_relay_circuit, Some(&lan_conn)));
        assert!(!is_gossipable_to_peer(&private_relay_circuit, Some(&pub_conn)));
        assert!(!is_globally_routable(&private_relay_circuit));
        assert!(is_relayed_addr(&private_relay_circuit));

        // Kademlia exclusion (constraint 6): the composite predicate used at
        // the Kademlia seam is false for every /p2p-circuit address — public-
        // and private-relayed alike.
        for circuit in [
            &public_relay_circuit,
            &dns_relay_circuit,
            &private_relay_circuit,
        ] {
            assert!(
                !(is_globally_routable(circuit) && !is_relayed_addr(circuit)),
                "{circuit} must never be fed to kad.add_address"
            );
        }

        // Control: a plain public direct address satisfies the Kademlia
        // predicate (sanity that the composite is not just always-false).
        let direct = m("/ip4/198.51.100.22/tcp/4001");
        assert!(is_globally_routable(&direct) && !is_relayed_addr(&direct));
        assert!(!is_relayed_addr(&direct));
    }

    // =====================================================================
    // #113 (SE run #1662, Chunk 4): RFC 2544 198.18.0.0/15 non-global
    // filtering — TC-113-001..003.
    // =====================================================================

    // TC-113-001 [BVA]: the exact edges of 198.18.0.0/15 scope Private;
    // the boundaries on either side stay Public.
    #[test]
    fn tc_113_001_rfc2544_block_edges() {
        let scope = |ip: &str| addr_scope(&m(&format!("/ip4/{ip}/tcp/4001")));
        // Derivation (TC-113-001): min - 1 and max + 1 are Public.
        assert_eq!(scope("198.17.255.255"), AddrScope::Public, "min - 1");
        assert_eq!(scope("198.20.0.0"), AddrScope::Public, "max + 1");
        // Derivation (TC-113-001): min, min + 1, and every interior/edge
        // address of the /15 scope Private.
        assert_eq!(scope("198.18.0.0"), AddrScope::Private, "min");
        assert_eq!(scope("198.18.0.1"), AddrScope::Private, "min + 1");
        assert_eq!(scope("198.18.255.255"), AddrScope::Private, "interior edge");
        assert_eq!(scope("198.19.0.0"), AddrScope::Private, "second /16");
        assert_eq!(scope("198.19.255.255"), AddrScope::Private, "max");
    }

    // TC-113-002 [BVA]: RFC 5737 documentation blocks stay Public (unit
    // fixtures + the 203.0.113.0/24 Docker-NAT tests dial them); RFC 1918
    // and CGNAT stay Private.
    #[test]
    fn tc_113_002_rfc5737_public_rfc1918_cgnat_private() {
        let scope = |ip: &str| addr_scope(&m(&format!("/ip4/{ip}/tcp/4001")));
        // Derivation (TC-113-002): the three RFC 5737 blocks are Public and
        // is_globally_routable == true.
        for doc_ip in ["192.0.2.1", "198.51.100.42", "203.0.113.10"] {
            assert_eq!(scope(doc_ip), AddrScope::Public, "RFC 5737 {doc_ip}");
            assert!(
                is_globally_routable(&m(&format!("/ip4/{doc_ip}/tcp/4001"))),
                "RFC 5737 {doc_ip} must be globally routable"
            );
        }
        // Derivation (TC-113-002): RFC 1918 + CGNAT remain Private and NOT
        // globally routable.
        for private_ip in [
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.1.1",
            "100.64.0.1",
            "100.127.255.254",
        ] {
            assert_eq!(scope(private_ip), AddrScope::Private, "private {private_ip}");
            assert!(
                !is_globally_routable(&m(&format!("/ip4/{private_ip}/tcp/4001"))),
                "private {private_ip} must not be globally routable"
            );
        }
    }

    // TC-113-003 [ANTI-REGR]: 198.18.0.0/15 addresses — direct and relayed —
    // are never globally routable or gossipable, are rejected over public
    // connections, and are allowed only over Private connections.
    #[test]
    fn tc_113_003_benchmark_block_scoped_predicates() {
        let direct = m("/ip4/198.18.0.1/tcp/4001");
        // A relayed circuit whose relay PREFIX is the 198.18.0.1 benchmark IP.
        let circuit = m(&format!(
            "/ip4/198.18.0.1/tcp/4001/p2p/{}/p2p-circuit/p2p/{}",
            libp2p::PeerId::random(),
            libp2p::PeerId::random()
        ));
        let public_conn = m("/ip4/54.172.198.142/tcp/4001");
        let private_conn = m("/ip4/198.18.0.50/tcp/4001");

        // Derivation (TC-113-003): is_globally_routable == false and
        // is_gossipable == false for both the direct and circuit forms.
        for addr in [&direct, &circuit] {
            assert!(!is_globally_routable(addr), "{addr} is not globally routable");
            assert!(!is_gossipable(addr), "{addr} is not gossipable");
            // Derivation (TC-113-003): rejected (false) over a PUBLIC
            // connection remote.
            assert!(
                !is_storable_for_connection(addr, Some(&public_conn)),
                "{addr} must be rejected over a public connection"
            );
            assert!(
                !is_gossipable_to_peer(addr, Some(&public_conn)),
                "{addr} must not be gossipable to a public peer"
            );
            // Derivation (TC-113-003): allowed (true) when the connection
            // remote itself is Private.
            assert!(
                is_storable_for_connection(addr, Some(&private_conn)),
                "{addr} is storable over a private connection"
            );
            assert!(
                is_gossipable_to_peer(addr, Some(&private_conn)),
                "{addr} is gossipable to a private-link peer"
            );
        }
    }
}