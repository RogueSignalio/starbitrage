# CHANGELOG

## [0.9.2] — 2026-12-23

Initial Public Release. Starbitrage is a decentralized peer-to-peer space
trading game: every node is a star system, the network between players is
interstellar space, and trade routes emerge from real network topology.

### Core

- `sbd` daemon, `sb` CLI, `sbadmin` admin CLI (Rust workspace, MSRV 1.85).
- libp2p networking: Identify, Kademlia (`/starbitrage/kad`),
  request-response Announce/Handshake/Reachability, Circuit Relay v2 +
  DCUtR outbound-only NAT operation, rate-limited inbound messages with
  score-driven limits.
- Unified wire protocol `1.0.0` over versionless `/starbitrage/*` stream
  protocols; bidirectional 3-minor-version compatibility window.
- Encrypted node keystore (Argon2id + XChaCha20-Poly1305), deterministic
  HKDF-SHA256 derivation from `--master-secret`, systemd credential /
  file / env passphrase provisioning (fail-closed OS CSPRNG generation).
- SQLite storage (`starbitrage.db`), verifiable randomness genesis,
  reputation, capacity-probing connection caps.
- `install.sh`: systemd user service + `sbd.service.d/passphrase.conf`
  provisioning (`STARBITRAGE_*` only), non-systemd instructions,
  `--uninstall`, `--dry-run`.
- Bootstrap: Galactic Center at `starbitrage.roguesignal.io:4001`
  (PeerId `12D3KooWMP9JJjmr3ibHVKVtekpdCqD7xtk7JtsoPJuViTzJ6u5V`),
  injected on first start / address-less restart / bootstrap fallback.

### Licensing

- Outbound: PolyForm-Noncommercial-1.0.0 (Copyright (c) 2026 Rogue Signal).
- Inbound contributions: `MIT OR Apache-2.0` grant (see CONTRIBUTING.md).