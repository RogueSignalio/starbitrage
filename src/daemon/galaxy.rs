//! Galaxy catalog for the P2P star-system map (issue #16, AC3).
//!
//! Chunk 1 scope (SE Run #1692): the deterministic global `system_id`
//! derivation, the wire types for a [`GalaxySystemAnnouncement`], the full
//! cryptographic verification checklist (Step 2 §4.2), and the monotonic
//! `discovered_systems` SQLite upsert/query helpers.  The libp2p protocol
//! behaviours (`/starbitrage/galaxy`, `/starbitrage/system`) wire up in a
//! later chunk.
//!
//! # Trust model (Ruling 4A / Step 2 §2.1)
//!
//! Only *committed* systems (`homestar`, `fallow`, `galactic_seed`) are ever
//! gossiped; `candidate`/`discarded` rolls never leave the host.  A committed
//! announcement is accepted only when it proves its legitimacy:
//!
//! * [`SystemLegitimacyProof::Certificate`] — a standard genesis certificate
//!   with **at least one distinct non-self verified entropy provider** and a
//!   valid node self-signature.  Zero-provider forged/solo rolls and
//!   self-signed Sybil certificates are rejected (TC-016-013 cases 5–7),
//!   while real low-peer (2–4 node) ceremonies — `CertStrength::Weak` through
//!   `FullyVerified` — are accepted without false rejection (TC-016-011).
//! * [`SystemLegitimacyProof::BootstrapSeed`] — an operator-seeded
//!   `galactic_seed` system without a ceremony certificate.  Accepted ONLY
//!   when the SHAKE256 preimage matches the star genome AND the hosting
//!   `PeerId` is a trusted bootstrap node (the local daemon or a configured
//!   bootstrap peer).  Any non-bootstrap remote claiming a cert-less
//!   `galactic_seed` is rejected (TC-016-012 case B).

use std::collections::HashSet;

use anyhow::{bail, Result as AnyhowResult};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::crypto::{self, RotationRecord};
use crate::daemon::entropy::{self, verify_genesis_certificate, GenesisCertificate};
use crate::genesis::{self, star};
use crate::storage::attestation::is_sentinel_signature;

/// Signature domain for the outer host signature on a
/// [`GalaxySystemAnnouncement`] (Step 2 §4.2).
pub const GALAXY_ANNOUNCE_DOMAIN: &str = "starbitrage/galaxy_announce";

/// Length of the canonical `system_id` string: 16 bytes of SHA-256 hex.
pub const SYSTEM_ID_HEX_LEN: usize = 32;

/// Maximum user-visible system name length, in `char`s (TC-016-013 case 11).
pub const MAX_SYSTEM_NAME_CHARS: usize = 64;

/// Minimum `entropy_pool` length for a trusted-bootstrap `galactic_seed`
/// preimage proof (Step 2 §2.1 subtlety 4 / TC-016-012 case C).
pub const MIN_BOOTSTRAP_ENTROPY_POOL_BYTES: usize = 32;

/// `cert_strength` label recorded for a cert-less trusted-bootstrap seed.
pub const CERT_STRENGTH_GALACTIC_SEED: &str = "galactic_seed";

/// The only `systems.status` values eligible for the galaxy map (Ruling 4A).
/// `candidate` and `discarded` rolls are NEVER gossiped and additionally
/// rejected by the v7 storage CHECK constraint as defense in depth.
pub const COMMITTED_SYSTEM_STATUSES: [&str; 3] = ["homestar", "fallow", "galactic_seed"];

// =============================================================================
// Deterministic global system identity (Step 2 §2.2)
// =============================================================================

/// Derive the canonical global `system_id` — `hex(SHA-256(star_genome ||
/// genesis_pubkey))[0..32]` (first 16 bytes, 32 lowercase hex chars).
///
/// * Purpose: a collision-resistant, URL-safe, node-independent identifier
///   immune to local SQLite `AUTOINCREMENT` collisions: two nodes that each
///   commit their first system both have local `systems.id == 1` but never
///   the same `system_id` (TC-016-010).
/// * Side effects: none (pure).
pub fn derive_system_id(star_genome: &[u8], genesis_pubkey: &[u8; 32]) -> String {
    let mut input = Vec::with_capacity(star_genome.len() + 32);
    input.extend_from_slice(star_genome);
    input.extend_from_slice(genesis_pubkey);
    let digest = entropy::sha256_bytes(&input);
    hex::encode(&digest[..16])
}

/// Return the base58 libp2p `PeerId` string owned by a 32-byte Ed25519
/// public key, or `None` if the bytes are not a valid Ed25519 key.
///
/// * Purpose: cryptographically bind an announcement's `host_peer_id` to its
///   `host_node_pubkey` — only the holder of the matching Ed25519 secret can
///   produce a `PeerId` that re-derives identically (Step 2 §4.2 check 2 /
///   TC-016-013 case 9).
/// * Side effects: none (pure).
pub fn peer_id_from_ed25519_pubkey(pubkey: &[u8; 32]) -> Option<String> {
    let ed = libp2p::identity::ed25519::PublicKey::try_from_bytes(pubkey).ok()?;
    let identity_pk = libp2p::identity::PublicKey::from(ed);
    Some(identity_pk.to_peer_id().to_string())
}

// =============================================================================
// Wire types (Step 2 §4.2)
// =============================================================================

/// How a gossiped system proves it is a legitimate committed system.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SystemLegitimacyProof {
    /// Standard committed system: a verified genesis certificate with
    /// `>= 1` distinct non-self entropy provider signature.
    Certificate(GenesisCertificate),
    /// Operator-seeded `galactic_seed` without a ceremony certificate
    /// (TC-LEGACY-002): accepted only when
    /// `SHAKE256(entropy_pool || seed_pubkey || nonce, 128) == star_genome`
    /// AND the host is the local daemon or a configured bootstrap peer.
    BootstrapSeed {
        /// Raw entropy pool (`>= 32` bytes).
        entropy_pool: Vec<u8>,
        /// The operator seed node's Ed25519 public key.
        seed_pubkey: [u8; 32],
        /// Genesis nonce (arbitrary bytes).
        nonce: Vec<u8>,
    },
}

/// One committed star system announced over `/starbitrage/galaxy`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GalaxySystemAnnouncement {
    /// Canonical global id: `hex(SHA-256(star_genome || genesis_pubkey))[0..32]`.
    pub system_id: String,
    /// Display name (1..=64 chars).
    pub name: String,
    /// Committed status: `"homestar" | "fallow" | "galactic_seed"`.
    pub status: String,
    /// Base58 `PeerId` of the node hosting the system.
    pub host_peer_id: String,
    /// 32-byte Ed25519 identity pubkey of the hosting node — must re-derive
    /// `host_peer_id` exactly.
    pub host_node_pubkey: [u8; 32],
    /// 32-byte Ed25519 pubkey used at genesis (drives coordinates, §10.1).
    pub genesis_pubkey: [u8; 32],
    /// 128-byte raw star genome.
    pub star_genome: Vec<u8>,
    /// Optional homeworld display name.
    pub homeworld_name: Option<String>,
    /// Optional homeworld orbital index.
    pub homeworld_orbital_index: Option<u8>,
    /// Optional homeworld species name.
    pub species_name: Option<String>,
    /// Genesis commit time (Unix seconds).
    pub created_at: i64,
    /// Announcement signing time (Unix seconds) — monotonic replay guard.
    pub announce_timestamp: i64,
    /// `true` when broadcast immediately upon `genesis.keep` commit.
    pub is_live_ceremony: bool,
    /// Legitimacy proof (certificate or trusted-bootstrap preimage).
    pub proof: SystemLegitimacyProof,
    /// 64-byte Ed25519 signature by `host_node_pubkey` under
    /// [`GALAXY_ANNOUNCE_DOMAIN`] over [`galaxy_announce_payload`].
    pub host_signature: Vec<u8>,
}

/// Append `bytes` to `buf` behind a u32 big-endian length prefix.
///
/// * Purpose: unambiguous canonical concatenation — without the prefix,
///   adjacent variable-length fields could be re-framed to produce the same
///   payload bytes from different field values.
fn extend_len_prefixed(buf: &mut Vec<u8>, bytes: &[u8]) {
    buf.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    buf.extend_from_slice(bytes);
}

/// Canonical proof bytes for the host-signature payload.
///
/// * Side effects: none (pure).  `0x01` prefixes a certificate proof and
///   `0x02` a bootstrap seed so the two variants can never cross-verify.
fn proof_payload(proof: &SystemLegitimacyProof) -> Vec<u8> {
    let mut buf = Vec::new();
    match proof {
        SystemLegitimacyProof::Certificate(cert) => {
            buf.push(0x01);
            extend_len_prefixed(&mut buf, &cert.genome);
            extend_len_prefixed(&mut buf, &cert.nonce);
            extend_len_prefixed(&mut buf, &cert.node_pubkey);
            // WHY provider pubkeys AND full signature records: the outer
            // signature must cover every certificate field (TC-CERT-005) so
            // no announced certificate byte can be altered in transit.
            for pk in &cert.provider_pubkeys {
                extend_len_prefixed(&mut buf, pk);
            }
            for sig in &cert.verification_signatures {
                extend_len_prefixed(&mut buf, &sig.genome_hash);
                extend_len_prefixed(&mut buf, &sig.node_pubkey);
                extend_len_prefixed(&mut buf, &sig.provider_pubkey);
                buf.extend_from_slice(&sig.provider_index.to_be_bytes());
                buf.extend_from_slice(&sig.timestamp.to_be_bytes());
                extend_len_prefixed(&mut buf, &sig.signature);
            }
        }
        SystemLegitimacyProof::BootstrapSeed { entropy_pool, seed_pubkey, nonce } => {
            buf.push(0x02);
            extend_len_prefixed(&mut buf, entropy_pool);
            buf.extend_from_slice(seed_pubkey);
            extend_len_prefixed(&mut buf, nonce);
        }
    }
    buf
}

/// Canonical byte payload covered by the announcement's Ed25519
/// `host_signature`.
///
/// * Purpose: an explicit, length-prefixed layout (mirroring
///   `crypto::binding_payload`) rather than a JSON dump, so the signed bytes
///   are unambiguous and cheap to mirror in any runtime.  The signature field
///   itself is covered by the outer Ed25519 RawAPI (it signs these bytes).
/// * Side effects: none (pure).
pub fn galaxy_announce_payload(a: &GalaxySystemAnnouncement) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(a.system_id.as_bytes());
    extend_len_prefixed(&mut buf, a.name.as_bytes());
    extend_len_prefixed(&mut buf, a.status.as_bytes());
    extend_len_prefixed(&mut buf, a.host_peer_id.as_bytes());
    buf.extend_from_slice(&a.host_node_pubkey);
    buf.extend_from_slice(&a.genesis_pubkey);
    extend_len_prefixed(&mut buf, &a.star_genome);
    // Optional fields: 0x00 flag = absent, 0x01 = present.
    match &a.homeworld_name {
        Some(n) => {
            buf.push(0x01);
            extend_len_prefixed(&mut buf, n.as_bytes());
        }
        None => buf.push(0x00),
    }
    match a.homeworld_orbital_index {
        Some(i) => {
            buf.push(0x01);
            buf.push(i);
        }
        None => buf.push(0x00),
    }
    match &a.species_name {
        Some(n) => {
            buf.push(0x01);
            extend_len_prefixed(&mut buf, n.as_bytes());
        }
        None => buf.push(0x00),
    }
    buf.extend_from_slice(&a.created_at.to_be_bytes());
    buf.extend_from_slice(&a.announce_timestamp.to_be_bytes());
    buf.push(if a.is_live_ceremony { 0x01 } else { 0x00 });
    buf.extend_from_slice(&proof_payload(&a.proof));
    buf
}

/// Sign `announcement` in place with the host node's Ed25519 secret key
/// under [`GALAXY_ANNOUNCE_DOMAIN`].
///
/// * Side effects: overwrites `announcement.host_signature`.
pub fn sign_galaxy_announcement(
    host_secret: &[u8; 32],
    announcement: &mut GalaxySystemAnnouncement,
) -> AnyhowResult<()> {
    let payload = galaxy_announce_payload(announcement);
    announcement.host_signature = crypto::sign(host_secret, GALAXY_ANNOUNCE_DOMAIN, &payload).to_vec();
    Ok(())
}

/// Result of a successful [`verify_galaxy_announcement`] pass.
#[derive(Debug, Clone, PartialEq)]
pub struct GalaxyVerification {
    /// Recorded `cert_strength` label for the `discovered_systems` row
    /// (`"weak"`..`"fully_verified"` for certificates, `"galactic_seed"`
    /// for trusted-bootstrap seeds).
    pub cert_strength: String,
}

/// Verify one inbound [`GalaxySystemAnnouncement`] against the full
/// cryptographic checklist (Step 2 §4.2, TC-016-012/013).
///
/// * Inputs: `announcement` — the decoded announcement; 
///   `trusted_bootstrap_peer_ids` — `PeerId`s allowed to carry cert-less
///   `galactic_seed` proofs (the local daemon's own id plus configured
///   bootstrap peers); `rotation_records` — known attested key rotations
///   linking a rotated host key back to the genesis pubkey (empty in the
///   common case where the host still owns the genesis key).
/// * Output: [`GalaxyVerification`] on success.
/// * Errors: every checklist failure returns a descriptive `Err` — the
///   caller rejects the announcement, inserts zero rows, and (for
///   cryptographic forgeries) records a hard peer error.
/// * Side effects: none (pure verification — persistence is a separate,
///   explicit [`upsert_discovered_system`] call).
pub fn verify_galaxy_announcement(
    announcement: &GalaxySystemAnnouncement,
    trusted_bootstrap_peer_ids: &[String],
    rotation_records: &[RotationRecord],
) -> AnyhowResult<GalaxyVerification> {
    let a = announcement;

    // Check 1: only committed statuses are mappable (Ruling 4A).
    if !COMMITTED_SYSTEM_STATUSES.contains(&a.status.as_str()) {
        bail!(
            "status {:?} is not a committed system status (one of {:?}) — uncommitted rolls are never gossiped",
            a.status,
            COMMITTED_SYSTEM_STATUSES
        );
    }

    // Check 2: name length (TC-016-013 case 11).
    let name_chars = a.name.chars().count();
    if name_chars == 0 {
        bail!("system name must not be empty");
    }
    if name_chars > MAX_SYSTEM_NAME_CHARS {
        bail!(
            "system name is {} chars, exceeding the {}-char maximum",
            name_chars,
            MAX_SYSTEM_NAME_CHARS
        );
    }

    // Check 3: genome length (TC-016-013 case 12).
    if a.star_genome.len() != star::STAR_GENOME_SIZE {
        bail!(
            "star_genome must be exactly {} bytes, got {}",
            star::STAR_GENOME_SIZE,
            a.star_genome.len()
        );
    }

    // Check 4: host_peer_id <-> host_node_pubkey cryptographic binding
    // (TC-016-013 case 9).
    let derived_peer_id = peer_id_from_ed25519_pubkey(&a.host_node_pubkey)
        .ok_or_else(|| anyhow::anyhow!("host_node_pubkey is not a valid Ed25519 public key"))?;
    if derived_peer_id != a.host_peer_id {
        bail!(
            "host_peer_id {:?} does not match the PeerId derived from host_node_pubkey ({:?})",
            a.host_peer_id,
            derived_peer_id
        );
    }

    // Check 5: system_id integrity.
    let expected_id = derive_system_id(&a.star_genome, &a.genesis_pubkey);
    if a.system_id != expected_id {
        bail!(
            "system_id {:?} does not match the derived id {:?} for (star_genome, genesis_pubkey)",
            a.system_id,
            expected_id
        );
    }

    // Check 6: outer host signature under the announce domain
    // (TC-016-013 case 10).
    let payload = galaxy_announce_payload(a);
    if !crypto::verify(&a.host_node_pubkey, GALAXY_ANNOUNCE_DOMAIN, &payload, &a.host_signature) {
        bail!("host_signature is invalid under the galaxy announce domain — announcement may have been tampered with");
    }

    // Check 7: the announcing host must own (or be rotation-linked to) the
    // genesis key that anchors the system's coordinates and certificate.
    if a.host_node_pubkey != a.genesis_pubkey
        && crypto::verify_rotation_chain(rotation_records, a.host_node_pubkey, a.genesis_pubkey).is_err()
    {
        bail!("host_node_pubkey is neither the genesis_pubkey nor linked to it by an attested rotation chain");
    }

    // Check 8: legitimacy proof.
    let cert_strength = match &a.proof {
        SystemLegitimacyProof::Certificate(cert) => {
            verify_certificate_proof(a, cert)?
        }
        SystemLegitimacyProof::BootstrapSeed { entropy_pool, seed_pubkey, nonce } => {
            verify_bootstrap_seed_proof(a, entropy_pool, seed_pubkey, nonce, trusted_bootstrap_peer_ids)?
        }
    };

    Ok(GalaxyVerification { cert_strength })
}

/// Checklist 8a: verify a certificate-backed announcement
/// (Step 2 §4.2 check 5, TC-016-013 cases 1–7).
fn verify_certificate_proof(
    a: &GalaxySystemAnnouncement,
    cert: &GenesisCertificate,
) -> AnyhowResult<String> {
    // The certificate must attest THIS genome for THIS genesis key.
    if cert.genome != a.star_genome {
        bail!("certificate genome does not match the announced star_genome");
    }
    if cert.node_pubkey != a.genesis_pubkey {
        bail!("certificate node_pubkey does not match the announced genesis_pubkey");
    }
    // Sentinel (all-zero/empty) node signatures are placeholders, not proofs.
    if is_sentinel_signature(&cert.node_signature) {
        bail!("certificate node_signature is a sentinel (all-zero) value — rejected");
    }
    // Minimum provider cardinality: 0-provider solo rolls never join the map.
    if cert.verification_signatures.is_empty() {
        bail!("certificate carries zero entropy provider signatures — solo/unverified systems cannot be gossiped onto the galaxy map");
    }
    let mut seen_pubkeys: HashSet<&[u8]> = HashSet::new();
    let mut seen_indices: HashSet<u32> = HashSet::new();
    for sig in &cert.verification_signatures {
        // No self-signed Sybil providers (TC-016-013 case 6).
        if sig.provider_pubkey == cert.node_pubkey {
            bail!("provider signature is self-signed (provider_pubkey == node_pubkey) — Sybil certificate rejected");
        }
        // Distinct pubkeys and indices (TC-016-013 case 7).
        if !seen_pubkeys.insert(&sig.provider_pubkey) {
            bail!("duplicate provider_pubkey in certificate verification signatures");
        }
        if !seen_indices.insert(sig.provider_index) {
            bail!("duplicate provider_index in certificate verification signatures");
        }
    }
    // Full cryptographic verification (provider Ed25519 sigs + genome hash
    // consistency + node self-signature) — TC-CERT-004 path.
    let result = verify_genesis_certificate(cert)
        .map_err(|e| anyhow::anyhow!("genesis certificate verification failed: {e}"))?;
    if !result.valid {
        bail!(
            "genesis certificate is cryptographically invalid: {:?}",
            result.issues
        );
    }
    Ok(result.strength.as_str().to_string())
}

/// Checklist 8b: verify a trusted-bootstrap `galactic_seed` preimage proof
/// (Step 2 §2.1 subtlety 4, TC-016-012).
fn verify_bootstrap_seed_proof(
    a: &GalaxySystemAnnouncement,
    entropy_pool: &[u8],
    seed_pubkey: &[u8; 32],
    nonce: &[u8],
    trusted_bootstrap_peer_ids: &[String],
) -> AnyhowResult<String> {
    if a.status != "galactic_seed" {
        bail!(
            "BootstrapSeed proof is only valid for status 'galactic_seed', got {:?}",
            a.status
        );
    }
    if entropy_pool.len() < MIN_BOOTSTRAP_ENTROPY_POOL_BYTES {
        bail!(
            "bootstrap entropy_pool is {} bytes, below the {}-byte minimum",
            entropy_pool.len(),
            MIN_BOOTSTRAP_ENTROPY_POOL_BYTES
        );
    }
    // SHAKE256 preimage: the pool + seed key + nonce must hash to the genome.
    let derived_genome = entropy::compute_star_genome(entropy_pool, seed_pubkey, nonce);
    if derived_genome != a.star_genome {
        bail!("bootstrap seed SHAKE256 preimage does not match the announced star_genome");
    }
    if &a.genesis_pubkey != seed_pubkey {
        bail!("announced genesis_pubkey does not match the seed_pubkey in the preimage proof");
    }
    // Trust anchor: only the local daemon or configured bootstrap peers may
    // announce a cert-less galactic seed.
    if !trusted_bootstrap_peer_ids.iter().any(|p| p == &a.host_peer_id) {
        bail!(
            "cert-less galactic_seed announced by non-bootstrap peer {:?} — rejected",
            a.host_peer_id
        );
    }
    Ok(CERT_STRENGTH_GALACTIC_SEED.to_string())
}

// =============================================================================
// discovered_systems persistence (schema v7)
// =============================================================================

/// One `discovered_systems` row: a VERIFIED announcement plus the stellar
/// summary reconstructed deterministically from `(star_genome,
/// genesis_pubkey)`.
#[derive(Debug, Clone, PartialEq)]
pub struct DiscoveredSystemRecord {
    pub system_id: String,
    pub name: String,
    pub status: String,
    pub host_peer_id: String,
    pub host_node_pubkey: Vec<u8>,
    pub genesis_pubkey: Vec<u8>,
    pub star_genome: Vec<u8>,
    pub spectral_class: String,
    pub orbital_slots: i64,
    pub metallicity: f64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub arm_index: i64,
    pub galactic_radius: f64,
    pub homeworld_name: Option<String>,
    pub homeworld_orbital_index: Option<i64>,
    pub species_name: Option<String>,
    pub cert_strength: String,
    pub certificate_json: String,
    pub provider_pubkeys_json: String,
    pub announce_timestamp: i64,
    pub announce_signature: Vec<u8>,
    pub first_discovered_at: i64,
    /// `NULL` until a liveness probe has seen the host online (probes are a
    /// later chunk; preserved verbatim by the monotonic upsert).
    pub last_seen_online_at: Option<i64>,
}

impl DiscoveredSystemRecord {
    /// Build a record from a VERIFIED announcement.
    ///
    /// * Purpose: fold the announcement plus its deterministic stellar
    ///   summary (spectral class, slot count, metallicity, galactic position
    ///   — all pure functions of `(star_genome, genesis_pubkey)`, §2.2) into
    ///   the storage row shape.  Callers MUST run
    ///   [`verify_galaxy_announcement`] first and pass its `cert_strength`.
    /// * Inputs: `announcement`, `cert_strength` (from verification),
    ///   `now_unix` — discovery time in Unix seconds.
    /// * Errors: reconstruction failures (malformed genome/pubkey).
    /// * Side effects: none (pure construction).
    pub fn from_verified_announcement(
        announcement: &GalaxySystemAnnouncement,
        cert_strength: &str,
        now_unix: i64,
    ) -> AnyhowResult<Self> {
        let system = genesis::reconstruct_system_from_genome(
            &announcement.name,
            &announcement.star_genome,
            &announcement.genesis_pubkey,
        )?;
        let certificate_json = serde_json::to_string(&announcement.proof)
            .map_err(|e| anyhow::anyhow!("serializing legitimacy proof: {e}"))?;
        let provider_pubkeys: Vec<String> = match &announcement.proof {
            SystemLegitimacyProof::Certificate(cert) => cert
                .verification_signatures
                .iter()
                .map(|s| hex::encode(&s.provider_pubkey))
                .collect(),
            // Cert-less seeds carry no provider set; the ceremony-beam
            // resolver finds no provider stars for them by construction.
            SystemLegitimacyProof::BootstrapSeed { .. } => Vec::new(),
        };
        let provider_pubkeys_json = serde_json::to_string(&provider_pubkeys)
            .map_err(|e| anyhow::anyhow!("serializing provider pubkeys: {e}"))?;
        Ok(Self {
            system_id: announcement.system_id.clone(),
            name: announcement.name.clone(),
            status: announcement.status.clone(),
            host_peer_id: announcement.host_peer_id.clone(),
            host_node_pubkey: announcement.host_node_pubkey.to_vec(),
            genesis_pubkey: announcement.genesis_pubkey.to_vec(),
            star_genome: announcement.star_genome.clone(),
            spectral_class: system.star.spectral_symbol.clone(),
            orbital_slots: system.star.orbital_slots as i64,
            metallicity: system.star.metallicity,
            x: system.position.x,
            y: system.position.y,
            z: system.position.z,
            arm_index: system.position.arm_index as i64,
            galactic_radius: system.position.radius,
            homeworld_name: announcement.homeworld_name.clone(),
            homeworld_orbital_index: announcement.homeworld_orbital_index.map(i64::from),
            species_name: announcement.species_name.clone(),
            cert_strength: cert_strength.to_string(),
            certificate_json,
            provider_pubkeys_json,
            announce_timestamp: announcement.announce_timestamp,
            announce_signature: announcement.host_signature.clone(),
            first_discovered_at: now_unix,
            last_seen_online_at: None,
        })
    }
}

/// Load a `discovered_systems` row by `system_id` (`None` if absent).
pub fn load_discovered_system(
    conn: &Connection,
    system_id: &str,
) -> AnyhowResult<Option<DiscoveredSystemRecord>> {
    let result = conn.query_row(
        "SELECT system_id, name, status, host_peer_id, host_node_pubkey, genesis_pubkey,
                star_genome, spectral_class, orbital_slots, metallicity, x, y, z,
                arm_index, galactic_radius, homeworld_name, homeworld_orbital_index,
                species_name, cert_strength, certificate_json, provider_pubkeys_json,
                announce_timestamp, announce_signature, first_discovered_at, last_seen_online_at
         FROM discovered_systems WHERE system_id = ?1",
        [system_id],
        |row| {
            Ok(DiscoveredSystemRecord {
                system_id: row.get(0)?,
                name: row.get(1)?,
                status: row.get(2)?,
                host_peer_id: row.get(3)?,
                host_node_pubkey: row.get(4)?,
                genesis_pubkey: row.get(5)?,
                star_genome: row.get(6)?,
                spectral_class: row.get(7)?,
                orbital_slots: row.get(8)?,
                metallicity: row.get(9)?,
                x: row.get(10)?,
                y: row.get(11)?,
                z: row.get(12)?,
                arm_index: row.get(13)?,
                galactic_radius: row.get(14)?,
                homeworld_name: row.get(15)?,
                homeworld_orbital_index: row.get(16)?,
                species_name: row.get(17)?,
                cert_strength: row.get(18)?,
                certificate_json: row.get(19)?,
                provider_pubkeys_json: row.get(20)?,
                announce_timestamp: row.get(21)?,
                announce_signature: row.get(22)?,
                first_discovered_at: row.get(23)?,
                last_seen_online_at: row.get(24)?,
            })
        },
    );
    match result {
        Ok(rec) => Ok(Some(rec)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(anyhow::Error::new(e).context("loading discovered system")),
    }
}

/// Count rows in `discovered_systems`.
pub fn count_discovered_systems(conn: &Connection) -> AnyhowResult<i64> {
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM discovered_systems", [], |row| row.get(0))
        .map_err(|e| anyhow::Error::new(e).context("counting discovered systems"))?;
    Ok(count)
}

/// Upsert a VERIFIED announcement's record into `discovered_systems` with a
/// monotonic `announce_timestamp` replay guard (TC-016-015).
///
/// * Semantics: absent `system_id` → INSERT; present row with a STRICTLY
///   NEWER `announce_timestamp` → UPDATE (preserving `first_discovered_at`
///   and `last_seen_online_at`); present row with an equal or older
///   timestamp → zero-write no-op.
/// * Output: `true` when a row was inserted or updated (the caller
///   re-gossips 1 hop), `false` for a stale/duplicate replay (no re-gossip).
/// * Side effects: writes to `discovered_systems`.  The guard is a single
///   atomic `INSERT .. ON CONFLICT .. DO UPDATE .. WHERE` statement, so
///   concurrent ingestions cannot interleave a check-then-write race.
pub fn upsert_discovered_system(
    conn: &Connection,
    record: &DiscoveredSystemRecord,
) -> AnyhowResult<bool> {
    conn.execute(
        "INSERT INTO discovered_systems
         (system_id, name, status, host_peer_id, host_node_pubkey, genesis_pubkey,
          star_genome, spectral_class, orbital_slots, metallicity, x, y, z,
          arm_index, galactic_radius, homeworld_name, homeworld_orbital_index,
          species_name, cert_strength, certificate_json, provider_pubkeys_json,
          announce_timestamp, announce_signature, first_discovered_at, last_seen_online_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                 ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25)
         ON CONFLICT(system_id) DO UPDATE SET
             name = excluded.name,
             status = excluded.status,
             host_peer_id = excluded.host_peer_id,
             host_node_pubkey = excluded.host_node_pubkey,
             genesis_pubkey = excluded.genesis_pubkey,
             star_genome = excluded.star_genome,
             spectral_class = excluded.spectral_class,
             orbital_slots = excluded.orbital_slots,
             metallicity = excluded.metallicity,
             x = excluded.x,
             y = excluded.y,
             z = excluded.z,
             arm_index = excluded.arm_index,
             galactic_radius = excluded.galactic_radius,
             homeworld_name = excluded.homeworld_name,
             homeworld_orbital_index = excluded.homeworld_orbital_index,
             species_name = excluded.species_name,
             cert_strength = excluded.cert_strength,
             certificate_json = excluded.certificate_json,
             provider_pubkeys_json = excluded.provider_pubkeys_json,
             announce_timestamp = excluded.announce_timestamp,
             announce_signature = excluded.announce_signature
         WHERE excluded.announce_timestamp > discovered_systems.announce_timestamp",
        rusqlite::params![
            record.system_id,
            record.name,
            record.status,
            record.host_peer_id,
            record.host_node_pubkey,
            record.genesis_pubkey,
            record.star_genome,
            record.spectral_class,
            record.orbital_slots,
            record.metallicity,
            record.x,
            record.y,
            record.z,
            record.arm_index,
            record.galactic_radius,
            record.homeworld_name,
            record.homeworld_orbital_index,
            record.species_name,
            record.cert_strength,
            record.certificate_json,
            record.provider_pubkeys_json,
            record.announce_timestamp,
            record.announce_signature,
            record.first_discovered_at,
            record.last_seen_online_at,
        ],
    )
    .map_err(|e| anyhow::Error::new(e).context("upserting discovered system"))?;
    // 0 changes = the conflict WHERE rejected a stale/equal replay.
    Ok(conn.changes() > 0)
}

// =============================================================================
// Tests — SE Run #1692, Chunk 1 (TC-016-010 .. TC-016-013, TC-016-015)
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::entropy::{
        build_certificate_signed_payload, build_verification_signed_payload, cert_strength,
        VerificationSignatureData,
    };
    use crate::storage::init_db;
    use ed25519_dalek::{Signer, SigningKey};

    /// Provider tuple shape: ((secret, pubkey), provider_index, timestamp).
    type Provider = (([u8; 32], [u8; 32]), u32, u64);

    /// Shared verification-signature timestamp for all test providers.
    const VERIFY_TS: u64 = 1_700_000_000;

    /// Deterministic Ed25519 keypair from a seed label (test-only).
    fn keypair_from_label(label: &str) -> ([u8; 32], [u8; 32]) {
        let sk: [u8; 32] = crate::crypto::shake256(label.as_bytes(), 32)
            .as_slice()
            .try_into()
            .unwrap();
        (sk, crate::crypto::pubkey_from_secret(&sk))
    }

    /// A provider tuple from a label.
    fn provider(label: &str, index: u32) -> Provider {
        let (sk, pk) = keypair_from_label(label);
        ((sk, pk), index, VERIFY_TS)
    }

    /// A provider verification signature over the canonical 108-byte
    /// payload (entropy.rs layout — raw Ed25519, not domain-separated).
    fn provider_sig(
        genome: &[u8],
        node_pubkey: &[u8],
        provider_secret: &[u8; 32],
        provider_pubkey: &[u8],
        provider_index: u32,
        timestamp: u64,
    ) -> VerificationSignatureData {
        let genome_hash = entropy::sha256_bytes(genome);
        let payload = build_verification_signed_payload(
            &genome_hash,
            node_pubkey,
            provider_pubkey,
            provider_index,
            timestamp,
        );
        let signature = SigningKey::from_bytes(provider_secret)
            .sign(&payload)
            .to_bytes()
            .to_vec();
        VerificationSignatureData {
            genome_hash,
            node_pubkey: node_pubkey.to_vec(),
            provider_pubkey: provider_pubkey.to_vec(),
            provider_index,
            timestamp,
            signature,
        }
    }

    /// A fully valid `GenesisCertificate` for `genome`/`nonce` owned by
    /// `node_secret`, verified by `providers` (in the given order).
    fn build_certificate(
        genome: &[u8],
        nonce: &[u8],
        node_secret: &[u8; 32],
        node_pubkey: &[u8],
        providers: &[Provider],
    ) -> GenesisCertificate {
        let provider_pubkeys: Vec<Vec<u8>> =
            providers.iter().map(|((_, pk), _, _)| pk.to_vec()).collect();
        let verification_signatures: Vec<VerificationSignatureData> = providers
            .iter()
            .map(|((sk, pk), idx, ts)| provider_sig(genome, node_pubkey, sk, pk, *idx, *ts))
            .collect();
        let cert_payload = build_certificate_signed_payload(
            genome,
            nonce,
            &provider_pubkeys,
            &verification_signatures,
        );
        let node_signature = SigningKey::from_bytes(node_secret)
            .sign(&cert_payload)
            .to_bytes()
            .to_vec();
        GenesisCertificate {
            genome: genome.to_vec(),
            nonce: nonce.to_vec(),
            node_pubkey: node_pubkey.to_vec(),
            provider_pubkeys,
            verification_signatures,
            node_signature,
            strength: cert_strength(providers.len()),
        }
    }

    /// A fully valid, host-signed announcement.  The host IS the genesis node
    /// (`host_node_pubkey == genesis_pubkey == cert.node_pubkey`) — the
    /// common rotation-free case exercised by this chunk's tests.
    fn build_valid_announcement(
        host_secret: &[u8; 32],
        host_pubkey: &[u8; 32],
        name: &str,
        status: &str,
        genome: Vec<u8>,
        nonce: Vec<u8>,
        providers: &[Provider],
        announce_timestamp: i64,
        homeworld_name: Option<&str>,
    ) -> GalaxySystemAnnouncement {
        let genesis_pubkey = *host_pubkey;
        let cert = build_certificate(&genome, &nonce, host_secret, host_pubkey, providers);
        let system_id = derive_system_id(&genome, &genesis_pubkey);
        let host_peer_id =
            peer_id_from_ed25519_pubkey(host_pubkey).expect("valid ed25519 host key");
        let mut announcement = GalaxySystemAnnouncement {
            system_id,
            name: name.to_string(),
            status: status.to_string(),
            host_peer_id,
            host_node_pubkey: *host_pubkey,
            genesis_pubkey,
            star_genome: genome,
            homeworld_name: homeworld_name.map(|s| s.to_string()),
            homeworld_orbital_index: None,
            species_name: None,
            created_at: 1_798_300_000,
            announce_timestamp,
            is_live_ceremony: false,
            proof: SystemLegitimacyProof::Certificate(cert),
            host_signature: Vec::new(),
        };
        sign_galaxy_announcement(host_secret, &mut announcement).expect("host signs");
        announcement
    }

    fn memory_db() -> Connection {
        init_db(":memory:").expect("fresh in-memory db at schema v7")
    }

    /// Assert that a mutated announcement is rejected with an error whose
    /// message contains at least one of `needles`.
    ///
    /// WHY any-of: the outer host signature covers the certificate's
    /// provider bytes (`proof_payload`), so mutations inside the cert trip
    /// the host-signature gate before the deeper in-certificate checks.
    /// Every gate rejecting the mutant satisfies TC-016-013; the needles
    /// name both the generic gate and the specific deep check.
    fn expect_reject(mutant: &GalaxySystemAnnouncement, needles: &[&str], case: &str) {
        let err = match verify_galaxy_announcement(mutant, &[], &[]) {
            Err(e) => e,
            Ok(_) => panic!("case {case}: mutation must be rejected"),
        };
        let msg = err.to_string();
        assert!(
            needles.iter().any(|n| msg.contains(n)),
            "case {case}: error {msg:?} should contain one of {needles:?}"
        );
    }

    // -------------------------------------------------------------------------
    // TC-016-010 — deterministic global `system_id` derivation & cross-node
    // collision immunity.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_016_010_system_id_deterministic_and_cross_node_collision_immune() {
        let (node_x_sk, node_x_pk) = keypair_from_label("tc-16-010-node-x");
        let (node_y_sk, node_y_pk) = keypair_from_label("tc-16-010-node-y");
        // Both nodes' FIRST committed systems sit at local SQLite
        // systems.id == 1 (per-node AUTOINCREMENT) — the collision case.
        let genome_x = crate::crypto::shake256(b"tc-16-010-genome-x", 128);
        let genome_y = crate::crypto::shake256(b"tc-16-010-genome-y", 128);

        let id_x = derive_system_id(&genome_x, &node_x_pk);
        let id_y = derive_system_id(&genome_y, &node_y_pk);

        // Format: exactly 32 lowercase hex chars (^[0-9a-f]{32}$).
        assert_eq!(id_x.len(), SYSTEM_ID_HEX_LEN, "system_id must be 32 chars");
        assert!(
            id_x.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "system_id must be lowercase hex: {id_x}"
        );
        // Derivation: hex(SHA-256(genome || pubkey))[0..32] — recomputed
        // independently via the entropy SHA-256 helper.
        let mut expected_input = genome_x.clone();
        expected_input.extend_from_slice(&node_x_pk);
        let expected = hex::encode(&entropy::sha256_bytes(&expected_input)[..16]);
        assert_eq!(id_x, expected, "id must equal hex(SHA-256(genome||pubkey))[0..32]");

        // Cross-node immunity: ids differ despite identical local row ids.
        assert_ne!(id_x, id_y, "distinct (genome, pubkey) pairs must never collide");
        // Determinism: re-derivation is identical.
        assert_eq!(id_x, derive_system_id(&genome_x, &node_x_pk));

        // Both rows coexist in a third node's discovered_systems.
        let conn = memory_db();
        for (sk, pk, genome, id) in [
            (node_x_sk, node_x_pk, genome_x, id_x.clone()),
            (node_y_sk, node_y_pk, genome_y, id_y.clone()),
        ] {
            let ann = build_valid_announcement(
                &sk,
                &pk,
                &format!("system-{id}"),
                "fallow",
                genome,
                vec![0x11u8; 16],
                &[provider("tc-16-010-provider", 0)],
                1_798_300_100,
                None,
            );
            let verification = verify_galaxy_announcement(&ann, &[], &[])
                .expect("valid announcement verifies");
            let record = DiscoveredSystemRecord::from_verified_announcement(
                &ann,
                &verification.cert_strength,
                1_798_300_150,
            )
            .expect("record builds");
            assert_eq!(record.system_id, id);
            assert!(
                upsert_discovered_system(&conn, &record).expect("upsert"),
                "first ingest must insert"
            );
        }
        assert_eq!(count_discovered_systems(&conn).unwrap(), 2, "both rows coexist");
        assert!(load_discovered_system(&conn, &id_x).unwrap().is_some());
        assert!(load_discovered_system(&conn, &id_y).unwrap().is_some());
    }

    // -------------------------------------------------------------------------
    // TC-016-011 — multi-system single node (1 homestar + 2 fallow) & low-peer
    // `Weak` certificate acceptance.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_016_011_multi_system_low_peer_weak_certificates_accepted() {
        let (host_sk, host_pk) = keypair_from_label("tc-16-011-host");
        let conn = memory_db();

        // 1 homestar + 2 fallow systems on the same host, each with 1-2
        // distinct non-self providers (low-peer network → Weak strength).
        let cases = [
            ("Vespera", "homestar", 2usize),
            ("Auberon", "fallow", 1),
            ("Kestrel", "fallow", 2),
        ];
        let provider_pool = [
            provider("tc-16-011-provider-a", 0),
            provider("tc-16-011-provider-b", 1),
            provider("tc-16-011-provider-c", 2),
        ];

        let mut seen_positions: Vec<(f64, f64, f64)> = Vec::new();
        let mut seen_ids: Vec<String> = Vec::new();
        for (i, (name, status, provider_count)) in cases.iter().enumerate() {
            // Derivation of genome/nonce per case: distinct SHAKE256 seed and
            // nonce byte per index → distinct systems under the same host.
            let genome = crate::crypto::shake256(format!("tc-16-011-genome-{i}").as_bytes(), 128);
            let nonce = vec![(i + 1) as u8; 16];
            let providers: Vec<Provider> = provider_pool[..*provider_count].to_vec();
            let ann = build_valid_announcement(
                &host_sk,
                &host_pk,
                name,
                status,
                genome,
                nonce,
                &providers,
                1_798_300_200 + i as i64,
                if *status == "homestar" { Some("Vespera Prime") } else { None },
            );

            let verification = verify_galaxy_announcement(&ann, &[], &[])
                .expect("low-peer Weak certificate must verify without false rejection");
            // Derivation: 1..=3 providers → CertStrength::Weak (entropy.rs
            // tiers, TC-CERT-003).
            assert_eq!(verification.cert_strength, "weak");
            let record = DiscoveredSystemRecord::from_verified_announcement(
                &ann,
                &verification.cert_strength,
                1_798_300_250,
            )
            .unwrap();
            assert_eq!(record.host_peer_id, ann.host_peer_id, "all 3 share one host");
            assert!(upsert_discovered_system(&conn, &record).unwrap());
            seen_ids.push(record.system_id.clone());
            seen_positions.push((record.x, record.y, record.z));
        }

        // All 3 rows coexist under the same host_peer_id with 3 distinct
        // system_ids and 3 distinct galactic positions.
        assert_eq!(count_discovered_systems(&conn).unwrap(), 3);
        for w in seen_ids.windows(2) {
            assert_ne!(w[0], w[1], "system_ids must be pairwise distinct");
        }
        for a in 0..seen_positions.len() {
            for b in (a + 1)..seen_positions.len() {
                assert_ne!(
                    seen_positions[a], seen_positions[b],
                    "distinct systems must land on distinct galactic coordinates"
                );
            }
        }
        // Provider pubkeys JSON is populated for ceremony-beam resolution.
        let row = load_discovered_system(&conn, &seen_ids[0]).unwrap().unwrap();
        let provider_pubkeys: Vec<String> =
            serde_json::from_str(&row.provider_pubkeys_json).unwrap();
        assert_eq!(provider_pubkeys.len(), 2, "first case carries 2 providers");
    }

    // -------------------------------------------------------------------------
    // TC-016-012 — `galactic_seed` verification: trusted bootstrap acceptance
    // vs. untrusted remote spoof rejection (cases A-D).
    // -------------------------------------------------------------------------
    #[test]
    fn tc_016_012_galactic_seed_bootstrap_trust_matrix() {
        let (seed_sk, seed_pk) = keypair_from_label("tc-16-012-seed-node");
        let (outsider_sk, outsider_pk) = keypair_from_label("tc-16-012-outsider");
        let seed_peer_id = peer_id_from_ed25519_pubkey(&seed_pk).unwrap();
        let trusted: Vec<String> = vec![seed_peer_id.clone()];

        // Derivation: the preimage is fixed test material; the genome is
        // derived FROM it via the production SHAKE256 path.
        let entropy_pool = crate::crypto::shake256(b"tc-16-012-entropy", 48);
        let nonce = vec![0x77u8; 16];
        let star_genome = entropy::compute_star_genome(&entropy_pool, &seed_pk, &nonce);

        /// Build a signed seed announcement from raw parts.
        fn seed_announcement(
            host_secret: &[u8; 32],
            host_pubkey: &[u8; 32],
            status: &str,
            entropy_pool: &[u8],
            seed_pubkey: &[u8; 32],
            nonce: &[u8],
            star_genome: &[u8],
            announce_timestamp: i64,
        ) -> GalaxySystemAnnouncement {
            let mut ann = GalaxySystemAnnouncement {
                system_id: derive_system_id(star_genome, seed_pubkey),
                name: "GalacticCore".to_string(),
                status: status.to_string(),
                host_peer_id: peer_id_from_ed25519_pubkey(host_pubkey).unwrap(),
                host_node_pubkey: *host_pubkey,
                genesis_pubkey: *seed_pubkey,
                star_genome: star_genome.to_vec(),
                homeworld_name: None,
                homeworld_orbital_index: None,
                species_name: None,
                created_at: 1_798_000_000,
                announce_timestamp,
                is_live_ceremony: false,
                proof: SystemLegitimacyProof::BootstrapSeed {
                    entropy_pool: entropy_pool.to_vec(),
                    seed_pubkey: *seed_pubkey,
                    nonce: nonce.to_vec(),
                },
                host_signature: Vec::new(),
            };
            sign_galaxy_announcement(host_secret, &mut ann).unwrap();
            ann
        }

        // Case A — trusted bootstrap peer with a valid preimage: ACCEPTED
        // with cert_strength == "galactic_seed".
        let case_a = seed_announcement(
            &seed_sk, &seed_pk, "galactic_seed",
            &entropy_pool, &seed_pk, &nonce, &star_genome, 1_798_300_300,
        );
        let verification = verify_galaxy_announcement(&case_a, &trusted, &[])
            .expect("Case A: trusted bootstrap seed must be accepted");
        assert_eq!(verification.cert_strength, "galactic_seed");

        // Case B — same valid preimage but an ordinary non-bootstrap remote
        // host: REJECTED, zero rows.
        let case_b = seed_announcement(
            &outsider_sk, &outsider_pk, "galactic_seed",
            &entropy_pool, &seed_pk, &nonce, &star_genome, 1_798_300_300,
        );
        let err = verify_galaxy_announcement(&case_b, &trusted, &[])
            .expect_err("Case B: non-bootstrap remote must be rejected");
        // WHY this needle: the outsider host signs an announcement whose
        // genesis key belongs to the seed node, so the host-ownership gate
        // (host == genesis or rotation-linked) fires before the bootstrap
        // trust gate. Both gates reject Case B; either message proves it.
        assert!(
            err.to_string().contains("neither the genesis_pubkey")
                || err.to_string().contains("non-bootstrap"),
            "Case B error should name a trust failure: {err}"
        );

        // Case C — trusted peer, but entropy_pool < 32 bytes: REJECTED.
        let short_pool = &entropy_pool[..16];
        let case_c = seed_announcement(
            &seed_sk, &seed_pk, "galactic_seed",
            short_pool, &seed_pk, &nonce, &star_genome, 1_798_300_300,
        );
        let err = verify_galaxy_announcement(&case_c, &trusted, &[])
            .expect_err("Case C: undersized entropy pool must be rejected");
        assert!(
            err.to_string().contains("entropy_pool"),
            "Case C error should name the pool failure: {err}"
        );
        // Corrupted 1-byte preimage variant (full length, wrong bytes).
        let mut bad_pool = entropy_pool.clone();
        bad_pool[0] ^= 0xFF;
        let case_c2 = seed_announcement(
            &seed_sk, &seed_pk, "galactic_seed",
            &bad_pool, &seed_pk, &nonce, &star_genome, 1_798_300_300,
        );
        assert!(
            verify_galaxy_announcement(&case_c2, &trusted, &[]).is_err(),
            "Case C2: corrupted preimage must be rejected"
        );

        // Case D — trusted peer, but status 'homestar' with a BootstrapSeed
        // proof instead of a certificate: REJECTED.
        let case_d = seed_announcement(
            &seed_sk, &seed_pk, "homestar",
            &entropy_pool, &seed_pk, &nonce, &star_genome, 1_798_300_300,
        );
        let err = verify_galaxy_announcement(&case_d, &trusted, &[])
            .expect_err("Case D: seed proof with non-seed status must be rejected");
        assert!(
            err.to_string().contains("galactic_seed"),
            "Case D error should name the status mismatch: {err}"
        );

        // Zero rows for every rejected case: only Case A persists.
        let conn = memory_db();
        let mut ingested = 0;
        for ann in [&case_a, &case_b, &case_c, &case_d] {
            if let Ok(verification) = verify_galaxy_announcement(ann, &trusted, &[]) {
                let record = DiscoveredSystemRecord::from_verified_announcement(
                    ann,
                    &verification.cert_strength,
                    1_798_300_350,
                )
                .unwrap();
                upsert_discovered_system(&conn, &record).unwrap();
                ingested += 1;
            }
        }
        assert_eq!(ingested, 1, "only Case A passes verification");
        assert_eq!(count_discovered_systems(&conn).unwrap(), 1, "only Case A persists");
    }

    // -------------------------------------------------------------------------
    // TC-016-013 — adversarial announcement rejection matrix (12 cases).
    // -------------------------------------------------------------------------
    #[test]
    fn tc_016_013_adversarial_announcement_rejection_matrix() {
        let (host_sk, host_pk) = keypair_from_label("tc-16-013-host");
        let providers = [
            provider("tc-16-013-provider-0", 0),
            provider("tc-16-013-provider-1", 1),
        ];
        let base = build_valid_announcement(
            &host_sk,
            &host_pk,
            "Legitimate",
            "homestar",
            crate::crypto::shake256(b"tc-16-013-genome", 128),
            vec![0x5Au8; 16],
            &providers,
            1_798_300_400,
            Some("Legitimate Prime"),
        );
        // Baseline sanity: the unmutated announcement verifies.
        assert!(verify_galaxy_announcement(&base, &[], &[]).is_ok());

        // Case 1 — tampered star_genome (flip 1 bit in genome[17]): the old
        // system_id no longer matches the one derived from the new genome.
        let mut c1 = base.clone();
        c1.star_genome[17] ^= 0x01;
        expect_reject(&c1, &["does not match the derived id"], "1 tampered genome");

        // Case 2 — forged node_signature (flip 1 bit).
        let mut c2 = base.clone();
        if let SystemLegitimacyProof::Certificate(cert) = &mut c2.proof {
            cert.node_signature[0] ^= 0x01;
        }
        expect_reject(&c2, &["cryptographically invalid"], "2 forged node signature");

        // Case 3 — all-zero sentinel node_signature.
        let mut c3 = base.clone();
        if let SystemLegitimacyProof::Certificate(cert) = &mut c3.proof {
            cert.node_signature = vec![0u8; 64];
        }
        expect_reject(&c3, &["sentinel"], "3 sentinel node signature");

        // Case 4 — forged provider signature (flip 1 bit).
        let mut c4 = base.clone();
        if let SystemLegitimacyProof::Certificate(cert) = &mut c4.proof {
            cert.verification_signatures[0].signature[0] ^= 0x01;
        }
        // Provider signature bytes are covered by the outer host signature
        // (proof_payload), so this trips the host-sig gate first.
        expect_reject(&c4, &["host_signature is invalid", "cryptographically invalid"], "4 forged provider signature");

        // Case 5 — 0-provider solo cert claiming homestar.
        let mut c5 = base.clone();
        if let SystemLegitimacyProof::Certificate(cert) = &mut c5.proof {
            cert.verification_signatures.clear();
            cert.provider_pubkeys.clear();
            cert.strength = entropy::CertStrength::Invalid;
        }
        expect_reject(&c5, &["host_signature is invalid", "zero entropy provider"], "5 solo cert");

        // Case 6 — self-signed Sybil provider (provider == node pubkey).
        let mut c6 = base.clone();
        if let SystemLegitimacyProof::Certificate(cert) = &mut c6.proof {
            let self_sig = provider_sig(
                &cert.genome,
                &cert.node_pubkey,
                &host_sk,
                &cert.node_pubkey,
                0,
                VERIFY_TS,
            );
            cert.verification_signatures[0] = self_sig;
            cert.provider_pubkeys[0] = cert.node_pubkey.clone();
        }
        expect_reject(&c6, &["host_signature is invalid", "Sybil"], "6 self-signed provider");

        // Case 7 — duplicate provider pubkey (same key under a second index).
        let mut c7 = base.clone();
        if let SystemLegitimacyProof::Certificate(cert) = &mut c7.proof {
            let ((prov0_sk, prov0_pk), _, _) = providers[0];
            let dup =
                provider_sig(&cert.genome, &cert.node_pubkey, &prov0_sk, &prov0_pk, 1, VERIFY_TS);
            cert.verification_signatures[1] = dup;
            cert.provider_pubkeys[1] = prov0_pk.to_vec();
        }
        expect_reject(&c7, &["host_signature is invalid", "duplicate provider_pubkey"], "7 duplicate provider");

        // Case 7b — duplicate provider_index with distinct pubkeys.
        let mut c7b = base.clone();
        if let SystemLegitimacyProof::Certificate(cert) = &mut c7b.proof {
            let ((prov1_sk, prov1_pk), _, _) = providers[1];
            let dup =
                provider_sig(&cert.genome, &cert.node_pubkey, &prov1_sk, &prov1_pk, 0, VERIFY_TS + 1);
            cert.verification_signatures[1] = dup;
            cert.provider_pubkeys[1] = prov1_pk.to_vec();
        }
        expect_reject(&c7b, &["host_signature is invalid", "duplicate provider_index"], "7b duplicate index");

        // Case 8 — smuggled uncommitted status.
        for bad in ["candidate", "discarded"] {
            let mut c8 = base.clone();
            c8.status = bad.to_string();
            expect_reject(&c8, &["not a committed system status"], &format!("8 status {bad}"));
        }

        // Case 9 — host_peer_id / host_node_pubkey mismatch (PeerId of peer
        // Z grafted onto peer X's key).
        let (_other_sk, other_pk) = keypair_from_label("tc-16-013-peer-z");
        let mut c9 = base.clone();
        c9.host_peer_id = peer_id_from_ed25519_pubkey(&other_pk).unwrap();
        expect_reject(&c9, &["does not match the PeerId"], "9 peer id mismatch");

        // Case 10 — forged outer host_signature (flip 1 bit).
        let mut c10 = base.clone();
        c10.host_signature[0] ^= 0x01;
        expect_reject(&c10, &["host_signature is invalid"], "10 forged host signature");

        // Case 11 — empty / oversized name.
        let mut c11a = base.clone();
        c11a.name = String::new();
        expect_reject(&c11a, &["must not be empty"], "11a empty name");
        let mut c11b = base.clone();
        c11b.name = "X".repeat(65);
        expect_reject(&c11b, &["exceeding the"], "11b 65-char name");

        // Case 12 — truncated genome (127 bytes).
        let mut c12 = base.clone();
        c12.star_genome.pop();
        expect_reject(&c12, &["exactly 128 bytes"], "12 truncated genome");

        // Every adversarial case inserts zero rows: verify-then-ingest all
        // mutants into a fresh catalog and confirm it stays empty.
        let conn = memory_db();
        let mutants = [
            &c1, &c2, &c3, &c4, &c5, &c6, &c7, &c7b, &c10, &c11a, &c11b, &c12,
        ];
        let mut ingested = 0;
        for mutant in mutants {
            if let Ok(verification) = verify_galaxy_announcement(mutant, &[], &[]) {
                let record = DiscoveredSystemRecord::from_verified_announcement(
                    mutant,
                    &verification.cert_strength,
                    0,
                )
                .unwrap();
                upsert_discovered_system(&conn, &record).unwrap();
                ingested += 1;
            }
        }
        // The status-gate rejections (case 8) are duplicates of the base
        // announcement modulo one field and are covered above.
        assert_eq!(ingested, 0, "no adversarial case may reach persistence");
        assert_eq!(
            count_discovered_systems(&conn).unwrap(),
            0,
            "adversarial matrix must leave discovered_systems empty"
        );
    }

    // -------------------------------------------------------------------------
    // TC-016-015 — monotonic `announce_timestamp` replay guard on upsert.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_016_015_monotonic_announce_timestamp_replay_guard() {
        let (host_sk, host_pk) = keypair_from_label("tc-16-015-host");
        let providers = [provider("tc-16-015-provider", 0)];
        let genome = crate::crypto::shake256(b"tc-16-015-genome", 128);
        let conn = memory_db();

        // Step 1 — initial ingest at announce_timestamp = 1_798_300_100.
        let initial = build_valid_announcement(
            &host_sk,
            &host_pk,
            "Vespera",
            "homestar",
            genome.clone(),
            vec![0x5Au8; 16],
            &providers,
            1_798_300_100,
            None,
        );
        let system_id = initial.system_id.clone();
        let verification = verify_galaxy_announcement(&initial, &[], &[])
            .expect("initial announcement verifies");
        let record = DiscoveredSystemRecord::from_verified_announcement(
            &initial,
            &verification.cert_strength,
            1_798_300_150,
        )
        .unwrap();
        assert!(upsert_discovered_system(&conn, &record).unwrap(), "first ingest inserts");
        let first_discovered = record.first_discovered_at;
        // Derivation: from_verified_announcement records now_unix verbatim.
        assert_eq!(first_discovered, 1_798_300_150);

        // Step 2 — replay an OLDER signed announcement (1_798_300_050) with
        // a different name: ignored, name unchanged, no re-gossip.
        let older = build_valid_announcement(
            &host_sk,
            &host_pk,
            "OldName",
            "homestar",
            genome.clone(),
            vec![0x5Au8; 16],
            &providers,
            1_798_300_050,
            None,
        );
        assert_eq!(older.system_id, system_id, "same (genome, pubkey) → same id");
        let older_record = DiscoveredSystemRecord::from_verified_announcement(
            &older,
            &verification.cert_strength,
            1_798_300_200,
        )
        .unwrap();
        assert!(
            !upsert_discovered_system(&conn, &older_record).unwrap(),
            "older replay must be a no-op"
        );
        let row = load_discovered_system(&conn, &system_id).unwrap().unwrap();
        assert_eq!(row.name, "Vespera", "stale replay must not rename");
        assert_eq!(row.announce_timestamp, 1_798_300_100, "stale replay must not bump the timestamp");
        assert_eq!(row.first_discovered_at, first_discovered, "stale replay preserves discovery time");

        // Step 3 — EQUAL-timestamp replay: also ignored.
        let equal = build_valid_announcement(
            &host_sk,
            &host_pk,
            "EqualName",
            "homestar",
            genome.clone(),
            vec![0x5Au8; 16],
            &providers,
            1_798_300_100,
            None,
        );
        let equal_record = DiscoveredSystemRecord::from_verified_announcement(
            &equal,
            &verification.cert_strength,
            1_798_300_250,
        )
        .unwrap();
        assert!(
            !upsert_discovered_system(&conn, &equal_record).unwrap(),
            "equal-timestamp replay must be a no-op"
        );
        let row = load_discovered_system(&conn, &system_id).unwrap().unwrap();
        assert_eq!(row.name, "Vespera", "equal replay must not rename");

        // Step 4 — NEWER signed announcement from the same host
        // (1_798_300_200) with homeworld_name = Some("Vespera Prime"):
        // updates timestamp + homeworld while preserving first_discovered_at.
        let newer = build_valid_announcement(
            &host_sk,
            &host_pk,
            "Vespera",
            "homestar",
            genome,
            vec![0x5Au8; 16],
            &providers,
            1_798_300_200,
            Some("Vespera Prime"),
        );
        assert_eq!(newer.system_id, system_id);
        let newer_record = DiscoveredSystemRecord::from_verified_announcement(
            &newer,
            &verification.cert_strength,
            1_798_300_300,
        )
        .unwrap();
        assert!(upsert_discovered_system(&conn, &newer_record).unwrap(), "newer announcement updates");
        let row = load_discovered_system(&conn, &system_id).unwrap().unwrap();
        // Derivation: announced ts is 1_798_300_200 (fixture above).
        assert_eq!(row.announce_timestamp, 1_798_300_200);
        assert_eq!(
            row.homeworld_name.as_deref(),
            Some("Vespera Prime"),
            "newer announcement carries the homeworld name"
        );
        assert_eq!(
            row.first_discovered_at, first_discovered,
            "updates preserve the original discovery time"
        );
        // Still exactly one row for this system_id.
        assert_eq!(count_discovered_systems(&conn).unwrap(), 1);
    }
}
