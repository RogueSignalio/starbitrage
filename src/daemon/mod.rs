/// Daemon subsystem for the Starbitrage P2P daemon (`sbd`).
///
/// Provides configuration, node identity, P2P transport, and peer management
/// for the daemon binary.
pub mod addr_filter;
pub mod bandwidth;
pub mod config;
pub mod entropy;
pub mod galaxy;
pub mod handshake;
pub mod identity;
pub mod keepalive;
pub mod keystore;
pub mod migration;
pub mod nat;
pub mod passphrase;
pub mod peers;
pub mod protocol;
pub mod reputation;
pub mod transport;
pub mod web;
