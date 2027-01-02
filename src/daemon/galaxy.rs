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
    /// `NULL` until a liveness probe has seen the host online; preserved
    /// verbatim by the monotonic upsert.
    pub last_seen_online_at: Option<i64>,
    /// The announcement's signed genesis commit time (Unix seconds),
    /// preserved VERBATIM across storage so `catalog_announcements()` can
    /// rebuild signature-valid `SyncCatalog` announcements — the v7
    /// `first_discovered_at` proxy broke `host_signature` whenever the
    /// store time differed from the sign time (issue #30, TC-030-003).
    pub origin_created_at: i64,
    /// The announcement's signed live-ceremony flag, preserved verbatim
    /// alongside `origin_created_at` (issue #30).
    pub origin_is_live_ceremony: bool,
    /// Unix milliseconds of the most recent liveness probe, or `NULL` when
    /// the system has never been probed (the 3-state `None` epistemic state,
    /// issue #33).  Written only by [`touch_discovered_liveness`];
    /// preserved verbatim by the monotonic upsert.
    pub last_probed_at: Option<i64>,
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
            // #30 (SE Run #1715): the signed commit time and ceremony flag
            // ride the storage row VERBATIM so the reconstructed
            // `SyncCatalog` announcement re-verifies byte-for-byte
            // (TC-030-003) — never proxy them from discovery time again.
            origin_created_at: announcement.created_at,
            origin_is_live_ceremony: announcement.is_live_ceremony,
            // A newly ingested system has never been probed (issue #33:
            // unprobed remote systems must report `online: null`, not
            // `false`).
            last_probed_at: None,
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
                announce_timestamp, announce_signature, first_discovered_at, last_seen_online_at,
                origin_created_at, origin_is_live_ceremony, last_probed_at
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
                origin_created_at: row.get(25)?,
                origin_is_live_ceremony: row.get::<_, i64>(26)? != 0,
                last_probed_at: row.get(27)?,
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
///   NEWER `announce_timestamp` → UPDATE (preserving `first_discovered_at`,
///   `last_seen_online_at` AND `last_probed_at` — liveness history is never
///   clobbered by catalog refreshes, TC-030-003 outcome 2); present row
///   with an equal or older timestamp → zero-write no-op.
/// * Output: `true` when a row was inserted or updated (the caller
///   re-gossips 1 hop), `false` for a stale/duplicate replay (no re-gossip).
/// * Side effects: writes to `discovered_systems`.  The guard is a single
///   atomic `INSERT .. ON CONFLICT .. DO UPDATE .. WHERE` statement, so
///   concurrent ingestions cannot interleave a check-then-write race.
///   The signed origin fields (`origin_created_at`,
///   `origin_is_live_ceremony`) DO update on conflict — a newer verified
///   announcement replaces them wholesale (issue #30).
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
          announce_timestamp, announce_signature, first_discovered_at, last_seen_online_at,
          origin_created_at, origin_is_live_ceremony, last_probed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                 ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28)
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
             announce_signature = excluded.announce_signature,
             origin_created_at = excluded.origin_created_at,
             origin_is_live_ceremony = excluded.origin_is_live_ceremony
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
            record.origin_created_at,
            record.origin_is_live_ceremony,
            record.last_probed_at,
        ],
    )
    .map_err(|e| anyhow::Error::new(e).context("upserting discovered system"))?;
    // 0 changes = the conflict WHERE rejected a stale/equal replay.
    Ok(conn.changes() > 0)
}

// =============================================================================
// Tests — SE Run #1692, Chunk 1 (TC-016-010 .. TC-016-013, TC-016-015)
// =============================================================================

// =============================================================================
// `/starbitrage/galaxy` wire protocol (Step 2 §4.2, AC4/AC5)
// =============================================================================

use std::time::Duration;

use crate::daemon::protocol::{GALAXY_PROTOCOL_ID, MAX_FRAME_SIZE, SYSTEM_PROBE_PROTOCOL_ID};

/// Maximum committed systems per `CatalogPage` response frame.
///
/// WHY 12: a worst-case `GalaxySystemAnnouncement` (10 provider signatures)
/// serializes to ~2.8-3.8 KiB JSON, so 12 systems stay ~45 KiB — strictly
/// under the 64 KiB [`MAX_FRAME_SIZE`] even at worst case (TC-016-017).
pub const MAX_GALAXY_PAGE_SYSTEMS: usize = 12;

/// Request timeout for the galaxy catalog protocol (Step 2 §4.2).
pub const GALAXY_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// Request timeout for `/starbitrage/system` probes (Step 2 §4.3).
///
/// #16 (SE Run #1692 Chunk 4 fix): 4 s, NOT 5 s.  The web layer's
/// `/api/v1/systems/:id/clock` backstop synthesizes an offline answer after
/// 5 s; a dead/offline remote host must settle INSIDE that window so the
/// event loop's OutboundFailure (not the HTTP backstop) stamps liveness —
/// otherwise a stopped host would 504 the HTTP task before the swarm
/// reported the failure (TC-V0100-E2E-05's `curl -fsS` requires 200).
/// 4 s + swarm loop latency settles comfortably under the 5 s backstop.
pub const SYSTEM_PROBE_TIMEOUT: Duration = Duration::from_secs(4);

/// Signature domain for `SignedClockAttestation` (Step 2 §4.3).
pub const SYSTEM_CLOCK_DOMAIN: &str = "starbitrage/system_clock";

/// RTT above which a clock-offset sample is discarded (the liveness answer
/// itself is still trusted) — Step 2 §4.3 / TC-016-019.
pub const CLOCK_SAMPLE_MAX_RTT_MS: i64 = 10_000;

/// Maximum simultaneously in-flight forwarded probes a relay tracks
/// (Step 2 §4.3 Tier C / TC-016-021 case 6).
pub const MAX_CONCURRENT_FORWARDED_PROBES: usize = 8;

/// A catalog sync or live ceremony push request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum GalaxyRequest {
    /// Paginated catalog pull after handshake promotion with a `>= 1.1.0`
    /// peer.  `limit` is clamped server-side to `1..=MAX_GALAXY_PAGE_SYSTEMS`.
    SyncCatalog {
        /// Exclusive pagination cursor (`None` starts from the beginning).
        after_system_id: Option<String>,
        /// Requested page size (clamped to 1..=12).
        limit: u8,
    },
    /// Push announcement (live `genesis.keep` commit or 1-hop gossip of a
    /// newly learned system).
    AnnounceSystem(GalaxySystemAnnouncement),
}

/// A galaxy protocol response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum GalaxyResponse {
    /// One page of the committed-system catalog, ordered `system_id` ASC.
    CatalogPage{
        /// Announcements in this page (verified, committed systems only).
        systems: Vec<GalaxySystemAnnouncement>,
        /// Whether more pages follow.
        has_more: bool,
        /// Cursor for the next page (present iff `has_more`).
        next_after_system_id: Option<String>,
    },
    /// Explicit acknowledgment — used for `AnnounceSystem` pushes and,
    /// with `ok: false` + `rate_limited: true`, for rate-limited inbound
    /// requests.  The `ResponseChannel` is ALWAYS answered, never dropped
    /// (issue #93/#122 pattern, TC-016-022).
    Ack{
        ok: bool,
        rate_limited: bool,
    },
}

/// A peer-routed clock & liveness probe request (Step 2 §4.3).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SystemClockProbeRequest {
    /// Target 32-char hex `system_id`.
    pub system_id: String,
    /// Expected hosting `PeerId` (from `discovered_systems`).
    pub target_peer_id: String,
    /// Random 64-bit correlation nonce.
    pub nonce: u64,
    /// 1 on the initiator's outbound forward; decremented to 0 by the
    /// relay; `0` for a non-self target is never forwarded (TC-016-021).
    pub hop_limit: u8,
}

/// A hosting node's signed clock attestation (Step 2 §4.3).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SignedClockAttestation {
    pub system_id: String,
    pub host_peer_id: String,
    pub host_node_pubkey: [u8; 32],
    pub nonce: u64,
    /// Authoritative UTC Unix milliseconds on the hosting node.
    pub host_unix_ms: i64,
    /// 64-byte Ed25519 signature by `host_node_pubkey` under
    /// [`SYSTEM_CLOCK_DOMAIN`] over [`clock_attestation_payload`].
    pub signature: Vec<u8>,
}

/// A system probe response (Step 2 §4.3).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum SystemProbeResponse {
    Online(SignedClockAttestation),
    Unreachable { reason: String },
    /// Explicit rate-limit answer — the `ResponseChannel` is ALWAYS
    /// answered, never dropped (TC-016-022).
    RateLimited,
}

// ---------------------------------------------------------------------------
// Clock attestation signing / verification
// ---------------------------------------------------------------------------

/// Canonical signed payload of a [`SignedClockAttestation`]:
/// length-prefixed `system_id || host_peer_id`, then the fixed-width
/// `host_node_pubkey || nonce (u64 BE) || host_unix_ms (i64 BE)`.
///
/// * Side effects: none (pure).
pub fn clock_attestation_payload(att: &SignedClockAttestation) -> Vec<u8> {
    let mut buf = Vec::new();
    extend_len_prefixed(&mut buf, att.system_id.as_bytes());
    extend_len_prefixed(&mut buf, att.host_peer_id.as_bytes());
    buf.extend_from_slice(&att.host_node_pubkey);
    buf.extend_from_slice(&att.nonce.to_be_bytes());
    buf.extend_from_slice(&att.host_unix_ms.to_be_bytes());
    buf
}

/// Sign `attestation` in place with the host node's Ed25519 secret key
/// under [`SYSTEM_CLOCK_DOMAIN`].
///
/// * Side effects: overwrites `attestation.signature`.
pub fn sign_clock_attestation(
    host_secret: &[u8; 32],
    attestation: &mut SignedClockAttestation,
) -> AnyhowResult<()> {
    let payload = clock_attestation_payload(attestation);
    attestation.signature = crypto::sign(host_secret, SYSTEM_CLOCK_DOMAIN, &payload).to_vec();
    Ok(())
}

/// Verify a [`SignedClockAttestation`] signature under
/// [`SYSTEM_CLOCK_DOMAIN`].
///
/// * Side effects: none (pure).
pub fn verify_clock_attestation(attestation: &SignedClockAttestation) -> bool {
    let payload = clock_attestation_payload(attestation);
    crypto::verify(
        &attestation.host_node_pubkey,
        SYSTEM_CLOCK_DOMAIN,
        &payload,
        &attestation.signature,
    )
}

// ---------------------------------------------------------------------------
// NTP-style RTT clock offset (Step 2 §4.3.6 / TC-016-019)
// ---------------------------------------------------------------------------

/// One RTT-compensated clock offset sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockSample {
    /// Round-trip time `max(0, t3 - t0)` in milliseconds.
    pub rtt_ms: i64,
    /// `host_unix_ms - (t0 + rtt_ms / 2)` in milliseconds.
    pub clock_offset_ms: i64,
    /// Whether the offset SAMPLE is usable: `false` when `rtt_ms` exceeded
    /// [`CLOCK_SAMPLE_MAX_RTT_MS`] (the liveness answer is still valid —
    /// only the noisy offset reading is discarded).
    pub offset_sample_valid: bool,
}

/// Compute the NTP-style RTT-compensated clock offset sample.
///
/// * Inputs: `t0_ms` — initiator send time; `t3_ms` — verified-response
///   receipt time; `host_unix_ms` — the attestation's authoritative host
///   clock.  All Unix milliseconds.
/// * Output: [`ClockSample`] with
///   `rtt = max(0, t3 - t0)` and
///   `offset = host_unix_ms - (t0 + rtt/2)`.
/// * Side effects: none (pure).
pub fn compute_clock_sample(t0_ms: i64, t3_ms: i64, host_unix_ms: i64) -> ClockSample {
    let rtt_ms = (t3_ms - t0_ms).max(0);
    let midpoint = t0_ms + rtt_ms / 2;
    ClockSample {
        rtt_ms,
        clock_offset_ms: host_unix_ms - midpoint,
        offset_sample_valid: rtt_ms <= CLOCK_SAMPLE_MAX_RTT_MS,
    }
}

// ---------------------------------------------------------------------------
// Bounded 1-hop forwarding decisions (Step 2 §4.3.4-5 / TC-016-021)
// ---------------------------------------------------------------------------

/// What a node does with an inbound [`SystemClockProbeRequest`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ProbeAction {
    /// `target_peer_id` is the local daemon — answer locally in 0 ms.
    AnswerLocally,
    /// Relay case: forward to the target with `hop_limit` decremented to 0.
    ForwardWithZeroHops,
    /// `hop_limit == 0` for a non-self target — refuse, never forward
    /// (strictly prevents multi-hop loops or amplification).
    RefuseZeroHop,
    /// `hop_limit > 1` — reject outright so the relay NEVER emits an
    /// outbound forwarded request with a live hop budget (TC-016-021 case 2).
    RefuseOversizedHopLimit,
}

/// Classify an inbound probe request.
///
/// * Inputs: `is_self` — whether `target_peer_id` is the local `PeerId`;
///   `hop_limit` — the request's hop budget.
/// * Output: the [`ProbeAction`] — note the relay only ever forwards with
///   `hop_limit == 0`, so no forwarded request can itself be forwarded again.
/// * Side effects: none (pure).
pub fn probe_action(is_self: bool, hop_limit: u8) -> ProbeAction {
    if is_self {
        ProbeAction::AnswerLocally
    } else if hop_limit == 0 {
        ProbeAction::RefuseZeroHop
    } else if hop_limit == 1 {
        ProbeAction::ForwardWithZeroHops
    } else {
        ProbeAction::RefuseOversizedHopLimit
    }
}

// ---------------------------------------------------------------------------
// Catalog pagination (Step 2 §4.2 / TC-016-017)
// ---------------------------------------------------------------------------

/// Order announcements by `system_id` ascending (the catalog's canonical
/// page order — pagination cursors rely on it).
fn announcements_by_id(systems: &mut Vec<GalaxySystemAnnouncement>) {
    systems.sort_by(|a, b| a.system_id.cmp(&b.system_id));
}

/// Build one `CatalogPage` from the full in-memory catalog.
///
/// * Inputs: `announcements` — ALL locally-known verified committed
///   announcements (already upserted; `candidate`/`discarded` systems are
///   absent by construction — they are never announced or stored);
///   `after_system_id` — exclusive cursor; `limit` — requested page size.
/// * Output: a [`GalaxyResponse::CatalogPage`] with `limit` clamped to
///   `1..=MAX_GALAXY_PAGE_SYSTEMS`, entries strictly ordered
///   `system_id ASC`, and a correct `has_more`/`next_after_system_id` pair.
/// * Side effects: none (pure; does not touch the caller's vector beyond a
///   borrowed sort).
pub fn paginate_catalog(
    announcements: &mut Vec<GalaxySystemAnnouncement>,
    after_system_id: Option<&str>,
    limit: u8,
) -> GalaxyResponse {
    announcements_by_id(announcements);
    // Clamp: 0 would mean "empty page" and > 12 could exceed MAX_FRAME_SIZE.
    let page_size = (limit.max(1) as usize).min(MAX_GALAXY_PAGE_SYSTEMS);
    let starting = match after_system_id {
        Some(cursor) => announcements
            .iter()
            .position(|a| a.system_id.as_str() > cursor)
            .unwrap_or(announcements.len()),
        None => 0,
    };
    let end = (starting + page_size).min(announcements.len());
    let has_more = end < announcements.len();
    let page: Vec<GalaxySystemAnnouncement> =
        announcements[starting..end].iter().cloned().collect();
    let next_after_system_id = if has_more {
        page.last().map(|a| a.system_id.clone())
    } else {
        None
    };
    GalaxyResponse::CatalogPage {
        systems: page,
        has_more,
        next_after_system_id,
    }
}

// ---------------------------------------------------------------------------
// In-process UI event bus (ready for Chunk 3's WebSocket server)
// ---------------------------------------------------------------------------

/// A live galaxy event streamed to local WebSocket clients (AC5/AC8).
///
/// STRICTLY in-universe: carries system names and 3D coordinates only —
/// zero PeerIds, multiaddrs, relays, or reputation plumbing (TC-016-034).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProviderSystemPosition {
    pub system_id: String,
    pub name: String,
    /// Reconstructed `(x, y, z)` galactic coordinates (light-years).
    pub position: [f64; 3],
}

/// One in-universe galaxy event.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum GalaxyUiEvent {
    /// A genesis ceremony completed: luminous beams animate from each
    /// verified provider star's coordinates to the newborn star.
    GenesisCeremony {
        system_id: String,
        name: String,
        /// Newborn star `(x, y, z)` (light-years).
        newborn_position: [f64; 3],
        /// Resolved provider star systems (`provider_pubkeys` ->
        /// `discovered_systems.host_node_pubkey`).
        provider_systems: Vec<ProviderSystemPosition>,
    },
    /// A watched system's host answered a liveness probe.
    SystemOnline { system_id: String },
    /// A watched system's host went offline (`#7` / AC7).
    SystemOffline { system_id: String },
    /// A watched system's RTT-compensated clock offset updated.
    ClockSync {
        system_id: String,
        clock_offset_ms: i64,
        offset_sample_valid: bool,
    },
}

/// Broadcast channel carrying [`GalaxyUiEvent`]s to local WebSocket clients.
pub type GalaxyEventBus = tokio::sync::broadcast::Sender<GalaxyUiEvent>;

/// Build a fresh event bus.  The capacity bounds the per-client lag before
/// old events are dropped (slow consumers resync on the next event).
pub fn galaxy_event_bus() -> GalaxyEventBus {
    tokio::sync::broadcast::channel(256).0
}

// ---------------------------------------------------------------------------
// Framed JSON codecs (4-byte BE length prefix, MAX_FRAME_SIZE cap)
// ---------------------------------------------------------------------------

/// Shared framed-JSON reader for the galaxy/system codecs.
///
/// Duplicated from `entropy.rs` (whose helpers are module-private) to
/// avoid coupling the two protocols' I/O paths.
async fn read_framed_json<T, D>(io: &mut T) -> std::io::Result<D>
where
    T: futures::AsyncRead + Unpin + Send,
    D: for<'de> serde::Deserialize<'de>,
{
    use futures::AsyncReadExt;
    let mut len_bytes = [0u8; 4];
    io.read_exact(&mut len_bytes).await?;
    let len = u32::from_be_bytes(len_bytes) as usize;
    if len == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "zero-length payload is invalid",
        ));
    }
    if len > MAX_FRAME_SIZE {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("galaxy frame size {len} exceeds maximum {MAX_FRAME_SIZE} (DoS protection)"),
        ));
    }
    let mut buf = vec![0u8; len];
    io.read_exact(&mut buf).await?;
    serde_json::from_slice(&buf)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, format!("JSON parse: {e}")))
}

/// Shared framed-JSON writer for the galaxy/system codecs.
async fn write_framed_json<T, S>(io: &mut T, value: &S) -> std::io::Result<()>
where
    T: futures::AsyncWrite + Unpin + Send,
    S: serde::Serialize,
{
    use futures::AsyncWriteExt;
    let json = serde_json::to_vec(value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, format!("JSON serialize: {e}")))?;
    if json.len() > MAX_FRAME_SIZE {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("galaxy message ({} bytes) exceeds MAX_FRAME_SIZE", json.len()),
        ));
    }
    io.write_all(&(json.len() as u32).to_be_bytes()).await?;
    io.write_all(&json).await?;
    Ok(())
}

/// `request_response::Codec` for `/starbitrage/galaxy`.
#[derive(Debug, Clone, Default)]
pub struct GalaxyCodec;

#[async_trait::async_trait]
impl libp2p::request_response::Codec for GalaxyCodec {
    type Protocol = libp2p::StreamProtocol;
    type Request = GalaxyRequest;
    type Response = GalaxyResponse;

    async fn read_request<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
    ) -> std::io::Result<Self::Request>
    where
        T: futures::AsyncRead + Unpin + Send,
    {
        read_framed_json(io).await
    }

    async fn read_response<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
    ) -> std::io::Result<Self::Response>
    where
        T: futures::AsyncRead + Unpin + Send,
    {
        read_framed_json(io).await
    }

    async fn write_request<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
        req: Self::Request,
    ) -> std::io::Result<()>
    where
        T: futures::AsyncWrite + Unpin + Send,
    {
        write_framed_json(io, &req).await
    }

    async fn write_response<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
        res: Self::Response,
    ) -> std::io::Result<()>
    where
        T: futures::AsyncWrite + Unpin + Send,
    {
        write_framed_json(io, &res).await
    }
}

/// `request_response::Codec` for `/starbitrage/system`.
#[derive(Debug, Clone, Default)]
pub struct SystemProbeCodec;

#[async_trait::async_trait]
impl libp2p::request_response::Codec for SystemProbeCodec {
    type Protocol = libp2p::StreamProtocol;
    type Request = SystemClockProbeRequest;
    type Response = SystemProbeResponse;

    async fn read_request<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
    ) -> std::io::Result<Self::Request>
    where
        T: futures::AsyncRead + Unpin + Send,
    {
        read_framed_json(io).await
    }

    async fn read_response<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
    ) -> std::io::Result<Self::Response>
    where
        T: futures::AsyncRead + Unpin + Send,
    {
        read_framed_json(io).await
    }

    async fn write_request<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
        req: Self::Request,
    ) -> std::io::Result<()>
    where
        T: futures::AsyncWrite + Unpin + Send,
    {
        write_framed_json(io, &req).await
    }

    async fn write_response<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
        res: Self::Response,
    ) -> std::io::Result<()>
    where
        T: futures::AsyncWrite + Unpin + Send,
    {
        write_framed_json(io, &res).await
    }
}

/// Build the `/starbitrage/galaxy` request-response behaviour.
///
/// * Side effects: none (pure constructor).  15-second request timeout per
///   Step 2 §4.2.
pub fn galaxy_behaviour() -> libp2p::request_response::Behaviour<GalaxyCodec> {
    libp2p::request_response::Behaviour::new(
        [(
            libp2p::StreamProtocol::new(GALAXY_PROTOCOL_ID),
            libp2p::request_response::ProtocolSupport::Full,
        )],
        libp2p::request_response::Config::default().with_request_timeout(GALAXY_REQUEST_TIMEOUT),
    )
}

/// Build the `/starbitrage/system` request-response behaviour.
///
/// * Side effects: none (pure constructor).  5-second request timeout for
///   the direct leg; forwarded legs run under the same inner budget
///   (Step 2 §4.3).
pub fn system_probe_behaviour() -> libp2p::request_response::Behaviour<SystemProbeCodec> {
    libp2p::request_response::Behaviour::new(
        [(
            libp2p::StreamProtocol::new(SYSTEM_PROBE_PROTOCOL_ID),
            libp2p::request_response::ProtocolSupport::Full,
        )],
        libp2p::request_response::Config::default().with_request_timeout(SYSTEM_PROBE_TIMEOUT),
    )
}

// ---------------------------------------------------------------------------
// Local committed-system sync + catalog reconstruction
// ---------------------------------------------------------------------------

/// Load all locally-committed `systems` rows (`homestar`, `fallow`,
/// `galactic_seed`) as fully signed self-announcements ready for
/// `discovered_systems` upsert and catalog sync (sbd startup +
/// `genesis.keep`).
///
/// * Inputs: `conn` — the node's SQLite database; `identity` — the node's
///   Ed25519 identity (the announcements' host, and the genesis key);
///   `now_unix` — the caller's Unix-seconds clock (startup sync and
///   same-second keeps pass their own value so the monotonic guard can be
///   exercised deterministically, TC-030-005/006).
/// * Output: one announcement per committed system row.
/// * Errors: malformed rows (genome/pubkey lengths) or a missing
///   certificate for a `homestar`/`fallow` row.
/// * Side effects: none (reads only).
///
/// # Startup self-heal (issue #30, TC-030-005)
///
/// Every announcement carries an `announce_timestamp` of
/// `now_unix.max(prev_ts + 1)` — STRICTLY greater than any pre-existing
/// `discovered_systems` row for the same `system_id`, including same-second
/// and future-skewed stale rows written by older versions.  Because the
/// fresh `host_signature` is signed over the authoritative `created_at`
/// (`genesis_certificates.created_at` for homestar/fallow, the preserved
/// `origin_created_at` / `first_discovered_at` / `now_unix` fallback chain
/// for cert-less `galactic_seed` rows), the subsequent upsert overwrites
/// stale/unverifiable pre-v8 local rows unconditionally on the first
/// `v0.10.1` boot.
pub fn local_committed_announcements(
    conn: &Connection,
    identity: &crate::daemon::identity::NodeIdentity,
    now_unix: i64,
) -> AnyhowResult<Vec<GalaxySystemAnnouncement>> {
    let host_pubkey = crate::daemon::entropy::pubkey_from_identity(identity)?;
    let host_secret = crate::daemon::entropy::secret_from_identity(identity)?;
    let host_peer_id = peer_id_from_ed25519_pubkey(&host_pubkey)
        .ok_or_else(|| anyhow::anyhow!("host identity is not a valid Ed25519 key"))?;

    let mut stmt = conn.prepare(
        "SELECT name, star_genome, entropy_pool, node_pubkey, nonce, status,
                homeworld_name, homeworld_orbital_index, species_name
         FROM systems WHERE status IN ('homestar', 'fallow', 'galactic_seed')",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Vec<u8>>(1)?,
            row.get::<_, Vec<u8>>(2)?,
            row.get::<_, Vec<u8>>(3)?,
            row.get::<_, Vec<u8>>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, Option<i64>>(7)?,
            row.get::<_, Option<String>>(8)?,
        ))
    })?;

    let mut out = Vec::new();
    for row in rows {
        let (name, star_genome, entropy_pool, node_pubkey, nonce, status, homeworld_name, homeworld_orbital_index, species_name) =
            row.map_err(|e| anyhow::Error::new(e).context("reading committed system row"))?;
        if star_genome.len() != star::STAR_GENOME_SIZE || node_pubkey.len() != 32 {
            // Skip malformed rows loudly — never announce a broken system.
            tracing::warn!(system = %name, "committed system row has malformed genome/pubkey — skipping sync");
            continue;
        }
        let genesis_pubkey: [u8; 32] = node_pubkey.as_slice().try_into().expect("len checked");
        let system_id = derive_system_id(&star_genome, &genesis_pubkey);
        // Existing-row lookup (single query): the previous announce
        // timestamp (monotonic replay guard) plus the preserved origin
        // fields (the galactic_seed created_at fallback chain).
        let existing: Option<(i64, i64, i64)> = conn
            .query_row(
                "SELECT origin_created_at, first_discovered_at, announce_timestamp
                 FROM discovered_systems WHERE system_id = ?1",
                [&system_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })
            .map_err(|e| anyhow::Error::new(e).context("reading existing discovered-system row"))?;
        let (existing_origin, existing_first, prev_ts) = match existing {
            Some((origin, first, prev)) => (origin, Some(first), Some(prev)),
            None => (0, None, None),
        };
        let (proof, created_at) = match status.as_str() {
            // A cert-less seed system proves itself by its SHAKE256 preimage
            // (its own entropy pool + key + nonce ARE the preimage).
            // created_at fallback chain (issue #30): the preserved
            // `origin_created_at` (> 0) from a prior sync, else the row's
            // `first_discovered_at`, else `now_unix` on first discovery.
            "galactic_seed" => {
                let created_at = if existing_origin > 0 {
                    existing_origin
                } else if let Some(first) = existing_first {
                    first
                } else {
                    now_unix
                };
                (
                    SystemLegitimacyProof::BootstrapSeed {
                        entropy_pool,
                        seed_pubkey: genesis_pubkey,
                        nonce,
                    },
                    created_at,
                )
            }
            // homestar/fallow carry a genesis certificate; a missing
            // certificate row is NOT allowed (0-provider announcements are
            // rejected by our own verifier) — skip certificate-less rows.
            // WHY the certificate's created_at: `systems` has no created_at
            // column — `genesis_certificates.created_at` IS the
            // authoritative genesis commit time (TC-030-005 outcome 1).
            _ => match load_certificate_for_system(conn, &name)? {
                Some((cert, cert_created_at)) => {
                    (SystemLegitimacyProof::Certificate(cert), cert_created_at)
                }
                None => {
                    tracing::warn!(system = %name, status = %status, "committed system lacks a genesis certificate — skipping galaxy sync");
                    continue;
                }
            },
        };
        // Monotonic replay guard (issue #30 self-heal): the fresh signature
        // must beat ANY pre-existing row — including same-second and
        // future-skewed stale rows (TC-030-005 outcome 3).
        let announce_timestamp = match prev_ts {
            Some(prev) => now_unix.max(prev + 1),
            None => now_unix,
        };
        let mut announcement = GalaxySystemAnnouncement {
            system_id,
            name,
            status,
            host_peer_id: host_peer_id.clone(),
            host_node_pubkey: host_pubkey,
            genesis_pubkey,
            star_genome,
            homeworld_name,
            homeworld_orbital_index: homeworld_orbital_index.map(|v| v as u8),
            species_name,
            // #30: the AUTHORITATIVE commit time (certificate row /
            // preserved origin), never the discovery time — signed so the
            // announcement re-verifies on every peer.
            created_at,
            announce_timestamp,
            // Startup sync is a catalog refresh, not a birth: the ceremony
            // beam gate (sbd's ingest) requires `is_live_ceremony == true`
            // AND a live-gossip source, so this stays false here.
            is_live_ceremony: false,
            proof,
            host_signature: Vec::new(),
        };
        sign_galaxy_announcement(&host_secret, &mut announcement)?;
        out.push(announcement);
    }
    Ok(out)
}

/// Load the genesis certificate of the (first) system row named `name`
/// back into a [`GenesisCertificate`] (reversing
/// `storage::load_genesis_certificate`'s hex projections), together with
/// the certificate row's `created_at` (Unix seconds) — the authoritative
/// genesis commit time for `homestar`/`fallow` systems (issue #30).
///
/// * Output: `Ok(Some((cert, created_at)))` when a certificate row exists.
/// * Errors: storage failures.  `Ok(None)` when no certificate row exists.
fn load_certificate_for_system(
    conn: &Connection,
    system_name: &str,
) -> AnyhowResult<Option<(GenesisCertificate, i64)>> {
    let found: Option<i64> = conn
        .query_row(
            "SELECT c.id FROM genesis_certificates c
             JOIN systems s ON s.id = c.system_id
             WHERE s.name = ?1 LIMIT 1",
            [system_name],
            |row| row.get(0),
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(other),
        })
        .map_err(|e| anyhow::Error::new(e).context("locating genesis certificate"))?;
    let Some(cert_id) = found else {
        return Ok(None);
    };

    let (genome, nonce, node_pubkey, node_signature, cert_strength, created_at): (
        Vec<u8>,
        Vec<u8>,
        Vec<u8>,
        Option<Vec<u8>>,
        String,
        i64,
    ) = conn
        .query_row(
            "SELECT genome, nonce, node_pubkey, node_signature, cert_strength, created_at
             FROM genesis_certificates WHERE id = ?1",
            [cert_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .map_err(|e| anyhow::Error::new(e).context("loading genesis certificate"))?;

    let mut stmt = conn.prepare(
        "SELECT provider_pubkey, provider_index, genome_hash, verification_signature, verified_at
         FROM genesis_providers WHERE certificate_id = ?1 ORDER BY provider_index",
    )?;
    let provider_rows: Vec<(Vec<u8>, i64, Vec<u8>, Option<Vec<u8>>, Option<i64>)> = stmt
        .query_map([cert_id], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?
        .filter_map(|r| r.ok())
        .collect();

    let verification_signatures: Vec<crate::daemon::entropy::VerificationSignatureData> =
        provider_rows
            .iter()
            .filter_map(|(pk, idx, gh, sig, ts)| {
                sig.as_ref().map(|s| crate::daemon::entropy::VerificationSignatureData {
                    genome_hash: gh.clone(),
                    node_pubkey: node_pubkey.clone(),
                    provider_pubkey: pk.clone(),
                    provider_index: *idx as u32,
                    timestamp: (*ts).unwrap_or(0) as u64,
                    signature: s.clone(),
                })
            })
            .collect();
    let provider_pubkeys: Vec<Vec<u8>> =
        provider_rows.iter().map(|(pk, _, _, _, _)| pk.clone()).collect();
    let strength_label = match cert_strength.as_str() {
        "invalid" => entropy::CertStrength::Invalid,
        "weak" => entropy::CertStrength::Weak,
        "provisional" => entropy::CertStrength::Provisional,
        "verified" => entropy::CertStrength::Verified,
        _ => entropy::CertStrength::FullyVerified,
    };
    Ok(Some((
        GenesisCertificate {
            genome,
            nonce,
            node_pubkey,
            provider_pubkeys,
            verification_signatures,
            node_signature: node_signature.unwrap_or_default(),
            strength: strength_label,
        },
        // #30 (SE Run #1715): the certificate row's commit time — the
        // announcement's `created_at` is signed over it verbatim so a
        // `SyncCatalog` round-trip re-verifies (TC-030-003/005).
        created_at,
    )))
}

/// Rebuild catalog announcements from the `discovered_systems` rows.
///
/// * Purpose: server side of `SyncCatalog` — every stored row becomes a
///   re-announcable [`GalaxySystemAnnouncement`].  #30 (SE Run #1715):
///   `created_at` and `is_live_ceremony` are restored VERBATIM from the
///   preserved `origin_created_at` / `origin_is_live_ceremony` columns —
///   both are covered by the announcement's `host_signature`, so any
///   proxy (the old `first_discovered_at` stand-in) produced a row that
///   FAILED `verify_galaxy_announcement()` on every peer whenever
///   `t_store != t_sign` (TC-030-003).
/// * Side effects: none (reads only).
pub fn catalog_announcements(conn: &Connection) -> AnyhowResult<Vec<GalaxySystemAnnouncement>> {
    let mut stmt = conn.prepare(
        "SELECT system_id, name, status, host_peer_id, host_node_pubkey, genesis_pubkey,
                star_genome, homeworld_name, homeworld_orbital_index, species_name,
                cert_strength, certificate_json, announce_timestamp, announce_signature,
                first_discovered_at, origin_created_at, origin_is_live_ceremony
         FROM discovered_systems ORDER BY system_id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Vec<u8>>(4)?,
            row.get::<_, Vec<u8>>(5)?,
            row.get::<_, Vec<u8>>(6)?,
            row.get::<_, Option<String>>(7)?,
            row.get::<_, Option<i64>>(8)?,
            row.get::<_, Option<String>>(9)?,
            row.get::<_, String>(10)?,
            row.get::<_, String>(11)?,
            row.get::<_, i64>(12)?,
            row.get::<_, Vec<u8>>(13)?,
            row.get::<_, i64>(14)?,
            row.get::<_, i64>(15)?,
            row.get::<_, i64>(16)?,
        ))
    })?;

    let mut out = Vec::new();
    for row in rows {
        let (system_id, name, status, host_peer_id, host_node_pubkey, genesis_pubkey, star_genome, homeworld_name, homeworld_orbital_index, species_name, _cert_strength, certificate_json, announce_timestamp, announce_signature, _first_discovered_at, origin_created_at, origin_is_live_ceremony) =
            row.map_err(|e| anyhow::Error::new(e).context("reading discovered_systems row"))?;
        let host_node_pubkey: [u8; 32] = host_node_pubkey.as_slice().try_into().map_err(|_| {
            anyhow::anyhow!("discovered_systems.host_node_pubkey must be 32 bytes")
        })?;
        let genesis_pubkey: [u8; 32] = genesis_pubkey.as_slice().try_into().map_err(|_| {
            anyhow::anyhow!("discovered_systems.genesis_pubkey must be 32 bytes")
        })?;
        let proof: SystemLegitimacyProof = serde_json::from_str(&certificate_json)
            .map_err(|e| anyhow::anyhow!("parsing stored legitimacy proof: {e}"))?;
        out.push(GalaxySystemAnnouncement {
            system_id,
            name,
            status,
            host_peer_id,
            host_node_pubkey,
            genesis_pubkey,
            star_genome,
            homeworld_name,
            homeworld_orbital_index: homeworld_orbital_index.map(|v| v as u8),
            species_name,
            // WHY the origin columns (issue #30): both fields are SIGNED
            // material — restore them verbatim so the reconstructed
            // announcement passes `verify_galaxy_announcement()` on every
            // peer, across any store/sign time skew (TC-030-003/004).
            created_at: origin_created_at,
            announce_timestamp,
            is_live_ceremony: origin_is_live_ceremony != 0,
            proof,
            host_signature: announce_signature,
        });
    }
    Ok(out)
}

/// Newborn star 3D position for the `GenesisCeremony` UI event — the
/// galactic coordinates reconstructed from `(star_genome, genesis_pubkey)`.
///
/// * Side effects: none (pure; reads nothing).
pub fn newborn_position(
    _conn: &Connection,
    star_genome: &[u8],
    genesis_pubkey: &[u8; 32],
) -> [f64; 3] {
    // The DB is not consulted: position is a pure genome function (§10.1).
    let _ = _conn;
    match genesis::reconstruct_system_from_genome("", star_genome, genesis_pubkey) {
        Ok(system) => [system.position.x, system.position.y, system.position.z],
        Err(_) => [0.0; 3],
    }
}

/// Resolve provider star systems (`ProviderSystemPosition`) for the
/// genesis-ceremony beams: map each provider pubkey to the known host's
/// discovered-system coordinates (`provider_pubkeys` ->
/// `discovered_systems.host_node_pubkey`, Step 2 §4.2.6).
///
/// * Side effects: none (reads only).  Unknown pubkeys are skipped — a
///   provider without a locally-known system simply contributes no beam.
pub fn provider_system_positions(
    conn: &Connection,
    provider_pubkeys: &[Vec<u8>],
) -> AnyhowResult<Vec<ProviderSystemPosition>> {
    let mut out = Vec::new();
    for pk in provider_pubkeys {
        let row: Option<(String, String, f64, f64, f64)> = conn
            .query_row(
                "SELECT system_id, name, x, y, z FROM discovered_systems
                 WHERE host_node_pubkey = ?1 ORDER BY system_id ASC LIMIT 1",
                [pk.as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })
            .map_err(|e| anyhow::Error::new(e).context("resolving provider system"))?;
        if let Some((system_id, name, x, y, z)) = row {
            out.push(ProviderSystemPosition {
                system_id,
                name,
                position: [x, y, z],
            });
        }
    }
    Ok(out)
}

/// Update a discovered system's liveness record (TC-016-028 / AC7;
/// 3-state model per issues #32/#33, SE Run #1715).
///
/// * Inputs: `system_id` — the 32-hex discovered-system id; `online` — the
///   probe answer; `now_ms` — Unix milliseconds of the probe.
/// * Returns the PREVIOUS 3-state liveness:
///   `None` — never probed (`last_probed_at` and `last_seen_online_at`
///   both `NULL`), `Some(true)` — probed online (last seen set),
///   `Some(false)` — probed offline (probed but never seen).  Callers emit
///   transition events only on actual state changes.
/// * Side effects: writes BOTH columns in one UPDATE —
///   `last_probed_at = now_ms` (the probe happened) and
///   `last_seen_online_at = now_ms` when online / `NULL` when offline.
///   WHY stamp `last_probed_at` even on offline answers: the 3-state model
///   distinguishes "we probed and it was down" (`Some(false)`) from
///   "we never looked" (`None`) — the #33 fix (TC-032-005/006).
///   A missing row is a no-op that reports `None` (nothing to stamp).
pub fn touch_discovered_liveness(
    conn: &Connection,
    system_id: &str,
    online: bool,
    now_ms: i64,
) -> AnyhowResult<Option<bool>> {
    let prior: Option<(Option<i64>, Option<i64>)> = conn
        .query_row(
            "SELECT last_seen_online_at, last_probed_at FROM discovered_systems
             WHERE system_id = ?1",
            [system_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(other),
        })
        .map_err(|e| anyhow::Error::new(e).context("reading liveness prior state"))?;
    let Some((last_seen, last_probed)) = prior else {
        // Unknown system id: nothing to stamp (and nothing was probed).
        return Ok(None);
    };
    let previous = if last_seen.is_some() {
        Some(true)
    } else if last_probed.is_some() {
        Some(false)
    } else {
        None
    };
    conn.execute(
        "UPDATE discovered_systems
         SET last_probed_at = ?2, last_seen_online_at = ?3
         WHERE system_id = ?1",
        rusqlite::params![system_id, now_ms, if online { Some(now_ms) } else { None }],
    )
    .map_err(|e| anyhow::Error::new(e).context("updating liveness"))?;
    Ok(previous)
}

/// #16 (Step 6 R2 fix, Blocker #3): verify a `SignedClockAttestation`
/// against a specific discovered-system record — binding EVERY field.
///
/// * Checks (all must hold):
///   1. `att.system_id == expected_system_id` (the attestation names THIS
///      system — a relay cannot substitute another system's clock),
///   2. `att.host_peer_id == expected_host_peer_id` (the hosting PeerId
///      matches the discovered row),
///   3. `att.host_node_pubkey == expected_host_pubkey` (the Ed25519 key
///      matches the discovered row's host key),
///   4. `att.nonce == expected_nonce` (correlation with the probe),
///   5. the Ed25519 signature verifies under [`SYSTEM_CLOCK_DOMAIN`].
/// * Side effects: none (pure).
pub fn verify_clock_attestation_for_record(
    att: &SignedClockAttestation,
    expected_system_id: &str,
    expected_host_peer_id: &str,
    expected_host_pubkey: &[u8; 32],
    expected_nonce: u64,
) -> bool {
    att.system_id == expected_system_id
        && att.host_peer_id == expected_host_peer_id
        && att.host_node_pubkey == *expected_host_pubkey
        && att.nonce == expected_nonce
        && verify_clock_attestation(att)
}

/// #16 (Step 6 R2 fix, Minor #1; 3-state rework per issues #32/#33, SE Run
/// #1715): apply a liveness transition with transition-only event emission.
///
/// * Stamps both liveness columns via [`touch_discovered_liveness`], then
///   emits [`GalaxyUiEvent::SystemOnline`] ONLY when the previous state was
///   anything other than `Some(true)` and the new answer is online, or
///   [`GalaxyUiEvent::SystemOffline`] ONLY when the previous state was
///   anything other than `Some(false)` and the new answer is offline.
///   Steady-state repeats emit NOTHING (30 s periodic probes stay quiet
///   on the UI — and an unprobed `None -> Some(true)` first probe DOES
///   announce `SystemOnline`, TC-032-005/006).
/// * Returns `Some(event)` when a transition was emitted (the same event
///   already sent on `galaxy_events`), `None` on a steady-state repeat —
///   TC-032-006 steps 2 and 4 return `None` while still advancing
///   `last_probed_at`.
/// * Side effects: writes `discovered_systems`; sends on `galaxy_events`.
pub fn apply_liveness_transition(
    conn: &Connection,
    galaxy_events: &GalaxyEventBus,
    system_id: &str,
    online: bool,
    now_ms: i64,
) -> AnyhowResult<Option<GalaxyUiEvent>> {
    let previous = touch_discovered_liveness(conn, system_id, online, now_ms)?;
    let event = match (previous, online) {
        // Any prior state other than already-online, answering online:
        // an online transition (includes the unprobed None -> true flip).
        (prev, true) if prev != Some(true) => Some(GalaxyUiEvent::SystemOnline {
            system_id: system_id.to_string(),
        }),
        // Any prior state other than already-offline, answering offline:
        // an offline transition (includes the unprobed None -> false flip,
        // TC-032-005 step 4).
        (prev, false) if prev != Some(false) => Some(GalaxyUiEvent::SystemOffline {
            system_id: system_id.to_string(),
        }),
        // Steady state: zero events (Minor #1 fix).
        _ => None,
    };
    if let Some(ev) = &event {
        let _ = galaxy_events.send(ev.clone());
    }
    Ok(event)
}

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
        init_db(":memory:").expect("fresh in-memory db at schema v8")
    }

    /// Assert that a mutated announcement — RE-SIGNED by the (malicious)
    /// host's own secret key so the outer `host_signature` is valid — is
    /// still rejected by the specific INNER gate named in `needle`.
    ///
    /// WHY re-sign (SE #1692 Chunk 2 hardening): in a real attack the
    /// malicious host controls its own keypair and validly signs the outer
    /// signature around a forged/0-provider/Sybil/duplicate inner
    /// certificate or an uncommitted status.  Without re-signing, the
    /// tampered payload trips the outer host-signature gate first and the
    /// deep gates are never exercised; with re-signing, every case reaches
    /// and kills the gate it was written for.
    fn expect_reject_resigned(
        host_secret: &[u8; 32],
        mutant: &GalaxySystemAnnouncement,
        needle: &str,
        case: &str,
    ) {
        let mut resigned = mutant.clone();
        sign_galaxy_announcement(host_secret, &mut resigned).expect("malicious host re-signs");
        let err = match verify_galaxy_announcement(&resigned, &[], &[]) {
            Err(e) => e,
            Ok(_) => panic!("case {case}: re-signed mutation must be rejected"),
        };
        let msg = err.to_string();
        assert!(
            msg.contains(needle),
            "case {case}: error {msg:?} should contain {needle:?}"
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

        // Case B — an ordinary NON-BOOTSTRAP remote peer self-minting a
        // `galactic_seed` with its OWN keypair and a fully valid SHAKE256
        // preimage (the real attack: `seed_pubkey = outsider_pk`,
        // `genesis_pubkey = outsider_pk`, `host = outsider`, preimage
        // recomputed under the outsider key).  With all earlier checks
        // passing (host == genesis ✓, genome lengths ✓, preimage ✓),
        // rejection MUST come from the `trusted_bootstrap_peer_ids` gate —
        // anything else (e.g. a regressed bootstrap gate, mutation M4b)
        // fails this assertion.
        let outsider_genome =
            entropy::compute_star_genome(&entropy_pool, &outsider_pk, &nonce);
        let case_b = seed_announcement(
            &outsider_sk, &outsider_pk, "galactic_seed",
            &entropy_pool, &outsider_pk, &nonce, &outsider_genome, 1_798_300_300,
        );
        let err = verify_galaxy_announcement(&case_b, &trusted, &[])
            .expect_err("Case B: non-bootstrap remote must be rejected");
        // WHY this needle: the outsider now owns every key in the
        // announcement, so ONLY the bootstrap trust gate can reject it —
        // the error MUST name the non-bootstrap rejection (M4b kill).
        assert!(
            err.to_string().contains("non-bootstrap"),
            "Case B error must name the non-bootstrap trust rejection: {err}"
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

        // Every mutation below is RE-SIGNED by the malicious host's own key
        // (expect_reject_resigned) so the outer host-signature gate passes
        // and the named INNER gate is the one that kills the announcement —
        // modelling the real attack where the host controls its own keypair.

        // Case 1 — tampered star_genome (flip 1 bit in genome[17]): the old
        // system_id no longer matches the one derived from the new genome.
        let mut c1 = base.clone();
        c1.star_genome[17] ^= 0x01;
        expect_reject_resigned(&host_sk, &c1, "does not match the derived id", "1 tampered genome");

        // Case 2 — forged node_signature (flip 1 bit): re-signed, the node
        // self-signature fails inside verify_genesis_certificate.
        let mut c2 = base.clone();
        if let SystemLegitimacyProof::Certificate(cert) = &mut c2.proof {
            cert.node_signature[0] ^= 0x01;
        }
        expect_reject_resigned(&host_sk, &c2, "cryptographically invalid", "2 forged node signature");

        // Case 3 — all-zero sentinel node_signature.
        let mut c3 = base.clone();
        if let SystemLegitimacyProof::Certificate(cert) = &mut c3.proof {
            cert.node_signature = vec![0u8; 64];
        }
        expect_reject_resigned(&host_sk, &c3, "sentinel", "3 sentinel node signature");

        // Case 4 — forged provider signature (flip 1 bit).
        let mut c4 = base.clone();
        if let SystemLegitimacyProof::Certificate(cert) = &mut c4.proof {
            cert.verification_signatures[0].signature[0] ^= 0x01;
        }
        expect_reject_resigned(&host_sk, &c4, "cryptographically invalid", "4 forged provider signature");

        // Case 5 — 0-provider solo cert claiming homestar.
        let mut c5 = base.clone();
        if let SystemLegitimacyProof::Certificate(cert) = &mut c5.proof {
            cert.verification_signatures.clear();
            cert.provider_pubkeys.clear();
            cert.strength = entropy::CertStrength::Invalid;
        }
        expect_reject_resigned(&host_sk, &c5, "zero entropy provider", "5 solo cert");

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
        expect_reject_resigned(&host_sk, &c6, "Sybil", "6 self-signed provider");

        // Case 7 — duplicate provider pubkey (same key under a second index).
        let mut c7 = base.clone();
        if let SystemLegitimacyProof::Certificate(cert) = &mut c7.proof {
            let ((prov0_sk, prov0_pk), _, _) = providers[0];
            let dup =
                provider_sig(&cert.genome, &cert.node_pubkey, &prov0_sk, &prov0_pk, 1, VERIFY_TS);
            cert.verification_signatures[1] = dup;
            cert.provider_pubkeys[1] = prov0_pk.to_vec();
        }
        expect_reject_resigned(&host_sk, &c7, "duplicate provider_pubkey", "7 duplicate provider");

        // Case 7b — duplicate provider_index with distinct pubkeys.
        let mut c7b = base.clone();
        if let SystemLegitimacyProof::Certificate(cert) = &mut c7b.proof {
            let ((prov1_sk, prov1_pk), _, _) = providers[1];
            let dup =
                provider_sig(&cert.genome, &cert.node_pubkey, &prov1_sk, &prov1_pk, 0, VERIFY_TS + 1);
            cert.verification_signatures[1] = dup;
            cert.provider_pubkeys[1] = prov1_pk.to_vec();
        }
        expect_reject_resigned(&host_sk, &c7b, "duplicate provider_index", "7b duplicate index");

        // Case 8 — smuggled uncommitted status (status gate fires before
        // any signature check, so re-signing is a no-op but harmless).
        for bad in ["candidate", "discarded"] {
            let mut c8 = base.clone();
            c8.status = bad.to_string();
            expect_reject_resigned(&host_sk, &c8, "not a committed system status", &format!("8 status {bad}"));
        }

        // Case 9 — host_peer_id / host_node_pubkey mismatch (PeerId of peer
        // Z grafted onto peer X's key).  Re-signed so the binding gate fires.
        let (_other_sk, other_pk) = keypair_from_label("tc-16-013-peer-z");
        let mut c9 = base.clone();
        c9.host_peer_id = peer_id_from_ed25519_pubkey(&other_pk).unwrap();
        expect_reject_resigned(&host_sk, &c9, "does not match the PeerId", "9 peer id mismatch");

        // Case 10 — forged outer host_signature (flip 1 bit).  NOT re-signed:
        // this is the one case whose subject IS the outer signature.
        let mut c10 = base.clone();
        c10.host_signature[0] ^= 0x01;
        let err = match verify_galaxy_announcement(&c10, &[], &[]) {
            Err(e) => e,
            Ok(_) => panic!("case 10: forged host signature must be rejected"),
        };
        assert!(
            err.to_string().contains("host_signature is invalid"),
            "case 10: error should name the host-signature gate: {err}"
        );

        // Case 11 — empty / oversized name (gate fires before signing).
        let mut c11a = base.clone();
        c11a.name = String::new();
        expect_reject_resigned(&host_sk, &c11a, "must not be empty", "11a empty name");
        let mut c11b = base.clone();
        c11b.name = "X".repeat(65);
        expect_reject_resigned(&host_sk, &c11b, "exceeding the", "11b 65-char name");

        // Case 12 — truncated genome (127 bytes).
        let mut c12 = base.clone();
        c12.star_genome.pop();
        expect_reject_resigned(&host_sk, &c12, "exactly 128 bytes", "12 truncated genome");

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

    // -------------------------------------------------------------------------
    // TC-016-017 (SE Run #1692 Chunk 2): paginated catalog sync — server-side
    // clamp to MAX_GALAXY_PAGE_SYSTEMS, strict system_id ordering, cursor
    // correctness, and the <= 64 KiB frame cap.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_016_017_catalog_pagination_clamp_order_and_frame_cap() {
        let (host_sk, host_pk) = keypair_from_label("tc-16-017-host");
        let providers = [provider("tc-16-017-provider", 0)];

        // 27 verified committed systems + 3 candidate + 2 discarded rolls.
        // Derivation: candidates/discarded are NEVER announced nor stored
        // (Ruling 4A), so the catalog fixture only needs the 27 committed —
        // the excluded 5 are asserted absent by construction.
        let mut committed = Vec::new();
        for i in 0..27u32 {
            let genome = crate::crypto::shake256(format!("tc-16-017-genome-{i}").as_bytes(), 128);
            committed.push(build_valid_announcement(
                &host_sk,
                &host_pk,
                &format!("System-{i:03}"),
                "fallow",
                genome,
                vec![(i % 8) as u8; 16],
                &providers,
                1_798_300_400 + i as i64,
                None,
            ));
        }

        // Client asks for limit: 50 — the server clamps to 12 per page.
        let mut pages: Vec<Vec<GalaxySystemAnnouncement>> = Vec::new();
        let mut cursor: Option<String> = None;
        let mut total = 0usize;
        loop {
            let page = paginate_catalog(&mut committed.clone(), cursor.as_deref(), 50);
            // Frame cap: the serialized page must stay <= 64 KiB (TC-016-017)
            // — measured BEFORE the destructive destructure below.
            let frame_len = serde_json::to_vec(&page).expect("serialize page").len();
            assert!(
                frame_len <= crate::daemon::protocol::MAX_FRAME_SIZE,
                "page frame of {frame_len} bytes exceeds MAX_FRAME_SIZE"
            );
            let GalaxyResponse::CatalogPage {
                systems,
                has_more,
                next_after_system_id,
            } = page
            else {
                panic!("expected a CatalogPage");
            };
            // Clamp: at most 12 systems per page.
            assert!(
                systems.len() <= MAX_GALAXY_PAGE_SYSTEMS,
                "server must clamp limit=50 to {} per page",
                MAX_GALAXY_PAGE_SYSTEMS
            );
            total += systems.len();
            pages.push(systems);
            match (has_more, next_after_system_id) {
                (true, Some(next)) => cursor = Some(next),
                (false, None) => break,
                _ => panic!("has_more/next_after_system_id must agree"),
            }
        }
        // Derivation: 27 systems at 12 per page -> pages of 12, 12, 3.
        assert_eq!(
            pages.iter().map(|p| p.len()).collect::<Vec<_>>(),
            vec![12, 12, 3],
            "27 systems paginate to 12/12/3"
        );
        assert_eq!(total, 27);
        // Strict system_id ASC ordering and zero duplicates across pages.
        let mut seen: HashSet<String> = HashSet::new();
        let mut previous: Option<&str> = None;
        for page in &pages {
            for ann in page {
                assert!(
                    previous.map(|p| p < ann.system_id.as_str()).unwrap_or(true),
                    "pages must be strictly ordered by system_id ASC"
                );
                previous = Some(&ann.system_id);
                assert!(seen.insert(ann.system_id.clone()), "no duplicates across pages");
                // Only committed statuses are ever catalogued.
                assert!(
                    COMMITTED_SYSTEM_STATUSES.contains(&ann.status.as_str()),
                    "candidate/discarded systems must never appear (got {})",
                    ann.status
                );
            }
        }
    }

    // -------------------------------------------------------------------------
    // TC-016-019 (Chunk 2): NTP-style RTT-compensated clock offset, the
    // local fast-path values, the sign/verify round-trip, and the high-RTT
    // clamp.  Fixture values are the TEST-CASES-ISSUE-16.md §3 literals
    // (TC-016-019), independently re-derived in Python.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_016_019_clock_sample_attestation_and_high_rtt_clamp() {
        // Non-identity fixture: t0 = 1_798_301_200_000,
        // t3 = 1_798_301_200_148 (rtt = 148 ms != 0),
        // host_unix_ms = 1_798_301_198_224 ->
        // midpoint = t0 + rtt/2 = 1_798_301_200_074 ->
        // offset = 1_798_301_198_224 - 1_798_301_200_074 = -1850 ms
        // (non-zero and NEGATIVE — a sign-flipped implementation fails).
        let sample = compute_clock_sample(1_798_301_200_000, 1_798_301_200_148, 1_798_301_198_224);
        assert_eq!(sample.rtt_ms, 148, "derivation: t3 - t0");
        assert_eq!(sample.clock_offset_ms, -1_850, "derivation: host - (t0 + rtt/2)");
        assert!(sample.offset_sample_valid, "rtt 148 <= 10_000 keeps the sample");
        // Sign-flip kill check: a +1850 implementation is wrong.
        assert_ne!(sample.clock_offset_ms, 1_850);

        // High-RTT clamp: rtt = 10_500 > 10_000 discards the offset SAMPLE
        // while the liveness answer itself stays usable.
        let noisy = compute_clock_sample(1_798_301_200_000, 1_798_301_210_500, 0);
        assert_eq!(noisy.rtt_ms, 10_500);
        assert!(!noisy.offset_sample_valid, "high-RTT sample must be discarded");

        // At the exact boundary 10_000 the sample is still valid.
        let boundary = compute_clock_sample(0, 10_000, 0);
        assert!(boundary.offset_sample_valid, "rtt == 10_000 is inside the window");

        // Signed attestation round-trip under 'starbitrage/system_clock'.
        let (host_sk, host_pk) = keypair_from_label("tc-16-019-host");
        let mut att = SignedClockAttestation {
            system_id: "deadbeef".repeat(4),
            host_peer_id: peer_id_from_ed25519_pubkey(&host_pk).unwrap(),
            host_node_pubkey: host_pk,
            nonce: 0xC0FFEE,
            host_unix_ms: 1_798_301_198_224,
            signature: Vec::new(),
        };
        sign_clock_attestation(&host_sk, &mut att).expect("host signs attestation");
        assert!(
            verify_clock_attestation(&att),
            "attestation must verify under the system_clock domain"
        );
        // Tampering with the host clock invalidates the signature
        // (a malicious relay cannot forge host_unix_ms, TC-016-021 case 5).
        let mut forged = att.clone();
        forged.host_unix_ms += 60_000;
        assert!(
            !verify_clock_attestation(&forged),
            "tampered host_unix_ms must fail verification"
        );
        // Nonce binding: a replayed attestation under a different nonce
        // fails (the initiator checks att.nonce == request nonce).
        let mut replayed = att.clone();
        replayed.nonce ^= 1;
        assert!(!verify_clock_attestation(&replayed), "nonce is signed material");

        // Local fast-path semantics (Step 2 §4.3.1): the local daemon
        // answering for itself yields rtt = 0 / offset = 0 by definition.
        let local = compute_clock_sample(1_798_301_200_000, 1_798_301_200_000, 1_798_301_200_000);
        assert_eq!((local.rtt_ms, local.clock_offset_ms), (0, 0));
    }

    // -------------------------------------------------------------------------
    // TC-016-021 (Chunk 2): the bounded 1-hop forwarding decision matrix.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_016_021_probe_action_matrix() {
        use ProbeAction::*;
        // Case 1 — local target: answered locally regardless of hop budget.
        assert_eq!(probe_action(true, 0), AnswerLocally);
        assert_eq!(probe_action(true, 1), AnswerLocally);
        // Case 1 — zero-hop forwarding refusal: a non-self target with a
        // consumed budget is NEVER forwarded (no multi-hop loops).
        assert_eq!(probe_action(false, 0), RefuseZeroHop);
        // The relay leg: hop_limit == 1 forwards with the budget CONSUMED.
        assert_eq!(probe_action(false, 1), ForwardWithZeroHops);
        // Case 2 — amplification guard: hop_limit > 1 is rejected outright
        // so the relay NEVER emits an outbound request with a live budget.
        assert_eq!(probe_action(false, 2), RefuseOversizedHopLimit);
        assert_eq!(probe_action(false, 5), RefuseOversizedHopLimit);
        assert_eq!(probe_action(false, 255), RefuseOversizedHopLimit);
    }

    // -------------------------------------------------------------------------
    // TC-016-022 (Chunk 2): rate-limited inbound requests ALWAYS answer
    // the ResponseChannel explicitly — the wire shapes + serde contracts.
    // (The handler-side "never drop the channel" invariant is structural:
    // both handlers answer before returning on the rate-limit path.)
    // -------------------------------------------------------------------------
    #[test]
    fn tc_016_022_rate_limited_response_shapes() {
        // The explicit rate-limit NACK on /starbitrage/galaxy.
        let nack = GalaxyResponse::Ack {
            ok: false,
            rate_limited: true,
        };
        let json = serde_json::to_string(&nack).expect("serialize Ack");
        let back: GalaxyResponse = serde_json::from_str(&json).expect("deserialize Ack");
        match back {
            GalaxyResponse::Ack { ok, rate_limited } => {
                assert!(!ok && rate_limited, "rate-limit NACK fields round-trip");
            }
            other => panic!("expected Ack, got {other:?}"),
        }
        // The explicit rate-limit answer on /starbitrage/system.
        let rl = SystemProbeResponse::RateLimited;
        let json = serde_json::to_string(&rl).expect("serialize RateLimited");
        let back: SystemProbeResponse = serde_json::from_str(&json).expect("deserialize RateLimited");
        assert!(matches!(back, SystemProbeResponse::RateLimited));
        // Unreachable carries a descriptive reason (never a dropped channel).
        let un = SystemProbeResponse::Unreachable {
            reason: "forwarded probe timed out".to_string(),
        };
        let json = serde_json::to_string(&un).unwrap();
        assert!(json.contains("timed out"));
        // A probe request round-trips (the wire contract for Chunk 3).
        let req = SystemClockProbeRequest {
            system_id: "ab".repeat(16),
            target_peer_id: "12D3KooWProbeTarget".to_string(),
            nonce: 42,
            hop_limit: 1,
        };
        let json = serde_json::to_string(&req).unwrap();
        let back: SystemClockProbeRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back, req);
    }

    // =========================================================================
    // Step 6 R2 fix tests (Blocker #3): kill M15a (clock attestation record
    // binding) and M15b (transition-only liveness events).
    // =========================================================================

    /// Shared fixture: a valid DOMAIN-SEPARATED signed attestation.
    /// WHY crypto::sign (not raw ed25519): verify_clock_attestation checks
    /// under SYSTEM_CLOCK_DOMAIN via crypto::verify, so the fixture must
    /// sign the same domain to be valid.
    fn r2_attestation_fixture() -> (SignedClockAttestation, [u8; 32], String, String) {
        let secret: [u8; 32] =
            crate::crypto::shake256(b"r2-clock-host", 32).as_slice().try_into().unwrap();
        let pk = crate::crypto::pubkey_from_secret(&secret);
        let peer = peer_id_from_ed25519_pubkey(&pk).expect("peer");
        let system_id = "c10c".repeat(8);
        let mut att = SignedClockAttestation {
            system_id: system_id.clone(),
            host_peer_id: peer.clone(),
            host_node_pubkey: pk,
            nonce: 777,
            host_unix_ms: 1_798_301_198_224,
            signature: Vec::new(),
        };
        let payload = clock_attestation_payload(&att);
        att.signature = crate::crypto::sign(&secret, SYSTEM_CLOCK_DOMAIN, &payload).to_vec();
        (att, secret, system_id, peer)
    }

    /// M15a kill: a VALIDLY-SIGNED attestation bound to the WRONG system id
    /// or the WRONG host peer id must verify FALSE — a relay cannot
    /// substitute another record's clock.
    #[test]
    fn r2_m15a_kill_record_binding() {
        let (att, _sk, system_id, peer) = r2_attestation_fixture();

        // Correct record: verifies TRUE.
        let mut correct_pk = [0u8; 32];
        correct_pk.copy_from_slice(&att.host_node_pubkey);
        assert!(
            verify_clock_attestation_for_record(&att, &system_id, &peer, &correct_pk, 777),
            "a fully-bound valid attestation must verify true"
        );

        // M15a kill case 1: wrong expected system_id -> FALSE.
        let wrong_system = "dead".repeat(8);
        assert!(
            !verify_clock_attestation_for_record(&att, &wrong_system, &peer, &correct_pk, 777),
            "an attestation bound to another system must NOT verify"
        );

        // M15a kill case 2: wrong expected host peer id -> FALSE.
        assert!(
            !verify_clock_attestation_for_record(
                &att,
                &system_id,
                "12D3KooWOTherWrongPeerAAAAAAAAAAAAAAAAAAAAAAAAA",
                &correct_pk,
                777
            ),
            "an attestation bound to another host peer must NOT verify"
        );

        // M15a kill case 3: wrong nonce -> FALSE.
        assert!(
            !verify_clock_attestation_for_record(&att, &system_id, &peer, &correct_pk, 778),
            "a nonce-mismatched attestation must NOT verify"
        );

        // M15a kill case 4: wrong expected pubkey -> FALSE.
        assert!(
            !verify_clock_attestation_for_record(&att, &system_id, &peer, &[0u8; 32], 777),
            "a pubkey-mismatched attestation must NOT verify"
        );
    }

    /// M15b kill: repeated steady-state liveness probes emit ZERO events;
    /// only actual transitions emit (offline -> online exactly once,
    /// online -> offline exactly once).
    #[test]
    fn r2_m15b_kill_transition_only_events() {
        let conn = crate::storage::init_db(":memory:").expect("v7 db");
        let bus = galaxy_event_bus();
        let mut rx = bus.subscribe();
        let system_id = "f00d".repeat(8);

        // Seed a discovered row (start UNPROBED: both liveness columns NULL —
        // the 3-state None epistemic base, SE #1715 TC-032-006).
        let host_pk = crate::crypto::shake256(b"r2-m15b-host", 32);
        let record = DiscoveredSystemRecord {
            system_id: system_id.clone(),
            name: "M15bStar".to_string(),
            status: "fallow".to_string(),
            host_peer_id: "12D3KooWM15bHostPeer".to_string(),
            host_node_pubkey: host_pk.clone(),
            genesis_pubkey: host_pk.clone(),
            star_genome: crate::crypto::shake256(b"r2-m15b-genome", 128),
            spectral_class: "G".to_string(),
            orbital_slots: 5,
            metallicity: 0.0,
            x: 100.0,
            y: 200.0,
            z: 5.0,
            arm_index: 2,
            galactic_radius: 223.0,
            homeworld_name: None,
            homeworld_orbital_index: None,
            species_name: None,
            cert_strength: "weak".to_string(),
            certificate_json: "{}".to_string(),
            provider_pubkeys_json: "[]".to_string(),
            announce_timestamp: 1,
            announce_signature: vec![0u8; 64],
            first_discovered_at: 1,
            last_seen_online_at: None,
            origin_created_at: 1,
            origin_is_live_ceremony: false,
            last_probed_at: None,
        };
        upsert_discovered_system(&conn, &record).expect("seed");

        // 1st online probe (offline -> online): emits exactly ONE SystemOnline.
        apply_liveness_transition(&conn, &bus, &system_id, true, 1000).expect("t1");
        let mut events = 0;
        while let Ok(_ev) = rx.try_recv() {
            events += 1;
        }
        assert_eq!(events, 1, "the offline -> online flip emits exactly ONE event");

        // 2nd + 3rd steady-state online probes (M15b kill): ZERO events.
        apply_liveness_transition(&conn, &bus, &system_id, true, 2000).expect("t2");
        apply_liveness_transition(&conn, &bus, &system_id, true, 3000).expect("t3");
        let mut events = 0;
        while let Ok(_ev) = rx.try_recv() {
            events += 1;
        }
        assert_eq!(events, 0, "steady-state online probes must emit ZERO events");

        // Offline probe (online -> offline): exactly ONE SystemOffline.
        apply_liveness_transition(&conn, &bus, &system_id, false, 4000).expect("t4");
        let mut events = 0;
        while let Ok(_ev) = rx.try_recv() {
            events += 1;
        }
        assert_eq!(events, 1, "the online -> offline flip emits exactly ONE event");

        // 2nd offline probe: ZERO events (M15b kill leg 2).
        apply_liveness_transition(&conn, &bus, &system_id, false, 5000).expect("t5");
        let mut events = 0;
        while let Ok(_ev) = rx.try_recv() {
            events += 1;
        }
        assert_eq!(events, 0, "steady-state offline probes must emit ZERO events");
    }

    // =========================================================================
    // #30 (SE Run #1715, Chunk 1) — SyncCatalog signed-payload preservation
    // and startup self-heal (TC-030-003/004/005).
    // =========================================================================

    /// Minimal `discovered_systems` row seed via raw SQL (keeps tamper/
    /// self-heal fixtures independent of the production upsert).
    fn seed_discovered_row_raw(
        conn: &Connection,
        system_id: &str,
        announce_ts: i64,
        announce_signature: Vec<u8>,
        origin_created_at: i64,
        origin_is_live_ceremony: bool,
    ) {
        conn.execute(
            "INSERT INTO discovered_systems
             (system_id, name, status, host_peer_id, host_node_pubkey, genesis_pubkey, star_genome,
              spectral_class, orbital_slots, metallicity, x, y, z, arm_index, galactic_radius,
              cert_strength, certificate_json, provider_pubkeys_json,
              announce_timestamp, announce_signature, first_discovered_at,
              origin_created_at, origin_is_live_ceremony)
             VALUES (?1, 'RawStar', 'fallow', 'raw-peer', x'00', x'00', x'00',
                     'G', 5, 0.0, 0.0, 0.0, 0.0, 0, 0.0,
                     'weak', '{}', '[]', ?2, ?3, 1,
                     ?4, ?5)",
            rusqlite::params![
                system_id,
                announce_ts,
                announce_signature,
                origin_created_at,
                origin_is_live_ceremony as i64
            ],
        )
        .unwrap();
    }

    /// TC-030-003: `SyncCatalog` round-trips preserve the SIGNED
    /// `created_at`/`is_live_ceremony` verbatim across a strictly distinct
    /// store time (`t_store = t_sign + 150`), and newer re-upserts update
    /// the origin fields while preserving liveness history.
    #[test]
    fn tc_030_003_sync_catalog_signed_payload_round_trip_distinct_timestamps() {
        let (host_sk, host_pk) = keypair_from_label("tc-030-003-host");
        let providers = [provider("tc-030-003-provider", 0)];
        let t_sign = 1_750_000_000i64;
        // WHY strictly distinct from t_sign: a t_store == t_sign fixture
        // would pass even under the old first_discovered_at proxy — the
        // +150 s skew is what kills it.
        let t_store = t_sign + 150;
        let conn = memory_db();

        // ann_false: created_at == t_sign, is_live_ceremony = false.
        let mut ann_false = build_valid_announcement(
            &host_sk,
            &host_pk,
            "Steadfast",
            "fallow",
            crate::crypto::shake256(b"tc-030-003-genome-false", 128),
            vec![0x11u8; 16],
            &providers,
            t_sign,
            None,
        );
        ann_false.created_at = t_sign;
        sign_galaxy_announcement(&host_sk, &mut ann_false).expect("re-sign ann_false");

        // ann_true: created_at = t_sign - 42 (distinct from announce time),
        // is_live_ceremony = true.
        let mut ann_true = build_valid_announcement(
            &host_sk,
            &host_pk,
            "Ceremonia",
            "homestar",
            crate::crypto::shake256(b"tc-030-003-genome-true", 128),
            vec![0x22u8; 16],
            &providers,
            t_sign,
            None,
        );
        ann_true.created_at = t_sign - 42;
        ann_true.is_live_ceremony = true;
        sign_galaxy_announcement(&host_sk, &mut ann_true).expect("re-sign ann_true");

        // Sanity: both verify before storage.
        assert!(verify_galaxy_announcement(&ann_false, &[], &[]).is_ok());
        assert!(verify_galaxy_announcement(&ann_true, &[], &[]).is_ok());

        // Ingest both at the strictly distinct store time.
        for ann in [&ann_false, &ann_true] {
            let verification =
                verify_galaxy_announcement(ann, &[], &[]).expect("verifies pre-store");
            let record = DiscoveredSystemRecord::from_verified_announcement(
                ann,
                &verification.cert_strength,
                t_store,
            )
            .expect("record builds");
            assert!(upsert_discovered_system(&conn, &record).expect("upsert"));
        }

        // Outcome 1: EVERY round-tripped announcement re-verifies, with the
        // exact signed fields preserved (created_at != first_discovered_at).
        let reconstructed = catalog_announcements(&conn).expect("catalog");
        assert_eq!(reconstructed.len(), 2);
        for ann in &reconstructed {
            verify_galaxy_announcement(ann, &[], &[])
                .expect("round-tripped announcement must re-verify 100%");
        }
        let f = reconstructed
            .iter()
            .find(|a| a.system_id == ann_false.system_id)
            .expect("ann_false round-trips");
        assert_eq!(f.created_at, t_sign);
        assert!(!f.is_live_ceremony);
        let t = reconstructed
            .iter()
            .find(|a| a.system_id == ann_true.system_id)
            .expect("ann_true round-trips");
        assert_eq!(t.created_at, t_sign - 42);
        assert!(t.is_live_ceremony);
        assert_ne!(
            t.created_at, t_store,
            "created_at must differ from first_discovered_at (the old proxy would store {t_store})"
        );

        // Outcome 2: a newer verified re-announcement updates the origin
        // fields while PRESERVING first_discovered_at and liveness history.
        let probe_ms = 1_750_000_160_000i64;
        touch_discovered_liveness(&conn, &ann_true.system_id, true, probe_ms)
            .expect("simulate a prior online probe");
        let mut newer = ann_true.clone();
        newer.announce_timestamp = t_sign + 200;
        newer.is_live_ceremony = false;
        newer.created_at = t_sign + 100; // a newer commit time rides the update
        sign_galaxy_announcement(&host_sk, &mut newer).expect("re-sign newer");
        let verification =
            verify_galaxy_announcement(&newer, &[], &[]).expect("newer verifies");
        let newer_record = DiscoveredSystemRecord::from_verified_announcement(
            &newer,
            &verification.cert_strength,
            t_store + 300,
        )
        .expect("record builds");
        assert!(
            upsert_discovered_system(&conn, &newer_record).expect("upsert newer"),
            "the newer announcement must win the monotonic guard"
        );
        let row = load_discovered_system(&conn, &newer.system_id)
            .expect("load")
            .expect("row exists");
        // Origin fields updated to the newer verified announcement...
        assert_eq!(row.origin_created_at, t_sign + 100);
        assert!(!row.origin_is_live_ceremony);
        // ...while discovery time and liveness history stay intact.
        assert_eq!(row.first_discovered_at, t_store);
        assert_eq!(row.last_seen_online_at, Some(probe_ms));
        assert_eq!(row.last_probed_at, Some(probe_ms));
        // And the updated row STILL re-verifies through the catalog.
        for ann in catalog_announcements(&conn).expect("catalog") {
            verify_galaxy_announcement(&ann, &[], &[])
                .expect("post-update round-trip must re-verify");
        }
    }

    /// TC-030-004: adversarial tamper rejection — any post-storage mutation
    /// of the SIGNED fields (or the signature itself) is caught by
    /// `verify_galaxy_announcement()` on the reconstructed catalog.
    #[test]
    fn tc_030_004_adversarial_tamper_rejection_on_reconstructed_catalog() {
        let (host_sk, host_pk) = keypair_from_label("tc-030-004-host");
        let providers = [provider("tc-030-004-provider", 0)];
        let t_sign = 1_750_000_000i64;
        let t_store = t_sign + 150;
        let conn = memory_db();

        let mut ann = build_valid_announcement(
            &host_sk,
            &host_pk,
            "Tamperguard",
            "homestar",
            crate::crypto::shake256(b"tc-030-004-genome", 128),
            vec![0x33u8; 16],
            &providers,
            t_sign,
            None,
        );
        ann.created_at = t_sign - 7;
        ann.is_live_ceremony = true;
        sign_galaxy_announcement(&host_sk, &mut ann).expect("sign");
        let verification = verify_galaxy_announcement(&ann, &[], &[]).expect("verifies");
        let record =
            DiscoveredSystemRecord::from_verified_announcement(&ann, &verification.cert_strength, t_store)
                .expect("record");
        assert!(upsert_discovered_system(&conn, &record).expect("upsert"));
        // Baseline: the untampered row round-trips and re-verifies.
        for a in catalog_announcements(&conn).expect("catalog") {
            verify_galaxy_announcement(&a, &[], &[]).expect("baseline must verify");
        }

        let target_id = ann.system_id.clone();
        let verify_target = |conn: &Connection| -> bool {
            let reconstructed = catalog_announcements(conn).expect("catalog");
            let target = reconstructed
                .iter()
                .find(|a| a.system_id == target_id)
                .expect("row present");
            verify_galaxy_announcement(target, &[], &[]).is_ok()
        };

        // Tamper 1: mutate origin_created_at by +1 second.
        conn.execute(
            "UPDATE discovered_systems SET origin_created_at = origin_created_at + 1
             WHERE system_id = ?1",
            [&target_id],
        )
        .unwrap();
        assert!(!verify_target(&conn), "+1 s origin_created_at tamper must fail verify");
        conn.execute(
            "UPDATE discovered_systems SET origin_created_at = origin_created_at - 1
             WHERE system_id = ?1",
            [&target_id],
        )
        .unwrap();
        assert!(verify_target(&conn), "restore must verify again");

        // Tamper 2: flip origin_is_live_ceremony without re-signing.
        conn.execute(
            "UPDATE discovered_systems SET origin_is_live_ceremony = 1 - origin_is_live_ceremony
             WHERE system_id = ?1",
            [&target_id],
        )
        .unwrap();
        assert!(!verify_target(&conn), "ceremony-flag flip tamper must fail verify");
        conn.execute(
            "UPDATE discovered_systems SET origin_is_live_ceremony = 1 - origin_is_live_ceremony
             WHERE system_id = ?1",
            [&target_id],
        )
        .unwrap();

        // Tamper 3: flip 1 bit in the stored announce_signature.
        let stored = load_discovered_system(&conn, &target_id)
            .expect("load")
            .expect("row");
        let mut flipped = stored.announce_signature.clone();
        flipped[0] ^= 0x01;
        conn.execute(
            "UPDATE discovered_systems SET announce_signature = ?2 WHERE system_id = ?1",
            rusqlite::params![target_id, flipped],
        )
        .unwrap();
        assert!(!verify_target(&conn), "signature bit-flip tamper must fail verify");
        conn.execute(
            "UPDATE discovered_systems SET announce_signature = ?2 WHERE system_id = ?1",
            rusqlite::params![target_id, stored.announce_signature],
        )
        .unwrap();

        // Tamper 4: a forged announcement whose created_at was overwritten
        // with first_discovered_at while keeping the original signature
        // (the exact v7 proxy shape) — verify rejects it directly.
        let mut forged = ann.clone();
        forged.created_at = t_store; // == first_discovered_at
        // host_signature intentionally NOT re-signed.
        let err = verify_galaxy_announcement(&forged, &[], &[])
            .expect_err("the created_at overwrite must invalidate the signature");
        assert!(
            format!("{err}").contains("host_signature is invalid"),
            "error should name the signature gate: {err}"
        );
    }

    /// TC-030-005: startup local self-heal — `local_committed_announcements`
    /// resolves the authoritative created_at (certificate row / preserved
    /// origin) and beats same-second AND future-skewed stale rows with a
    /// monotonic announce_timestamp, so the startup upsert overwrites them
    /// unconditionally and the catalog verifies cleanly.
    #[test]
    fn tc_030_005_startup_local_self_heal_overwrites_stale_v7_rows() {
        use crate::daemon::identity::NodeIdentity;

        let identity = NodeIdentity::generate().expect("identity");
        let host_pk = crate::daemon::entropy::pubkey_from_identity(&identity).expect("host pk");
        let host_sk = crate::daemon::entropy::secret_from_identity(&identity).expect("host sk");
        let host_pk_arr: [u8; 32] = host_pk;
        let host_peer_id = peer_id_from_ed25519_pubkey(&host_pk).expect("host peer id");
        let trusted = vec![host_peer_id.clone()];
        let conn = memory_db();
        let now_unix = 1_750_000_000i64;

        // --- Local homestar system + a valid genesis certificate whose
        //     created_at is the authoritative commit time.
        let homestar_genome = crate::crypto::shake256(b"tc-030-005-homestar-genome", 128);
        let homestar_nonce = vec![0x44u8; 16];
        // The certificate must be owned by the identity's key (host ==
        // genesis) so the startup announcement verifies: the node
        // self-signature is the identity's secret; the entropy provider
        // is a distinct non-self key.
        let (provider_sk, provider_pk) = keypair_from_label("tc-030-005-provider");
        let cert = build_certificate(
            &homestar_genome,
            &homestar_nonce,
            &host_sk,
            &host_pk_arr,
            &[((provider_sk, provider_pk), 0u32, 1_700_000_000u64)],
        );
        let homestar_system_id = derive_system_id(&homestar_genome, &host_pk_arr);
        let homestar_row_id: i64 = {
            conn.execute(
                "INSERT INTO systems
                 (name, star_genome, entropy_pool, node_pubkey, nonce, status)
                 VALUES ('HearthStar', ?1, ?2, ?3, ?4, 'homestar')",
                rusqlite::params![
                    homestar_genome,
                    vec![0u8; 48],
                    host_pk.to_vec(),
                    homestar_nonce
                ],
            )
            .unwrap();
            conn.last_insert_rowid()
        };
        let cert_created_at = 1_700_000_050i64;
        {
            use crate::storage::ProviderEntry;
            let entries: Vec<ProviderEntry> = cert
                .verification_signatures
                .iter()
                .zip(cert.provider_pubkeys.iter())
                .map(|(sig, pk)| ProviderEntry {
                    provider_pubkey: pk.clone(),
                    provider_index: sig.provider_index,
                    genome_hash: sig.genome_hash.clone(),
                    verification_signature: Some(sig.signature.clone()),
                    verified_at: Some(sig.timestamp as i64),
                })
                .collect();
            crate::storage::store_genesis_certificate(
                &conn,
                homestar_row_id,
                &cert.genome,
                &cert.nonce,
                &cert.node_pubkey,
                Some(&cert.node_signature),
                "weak",
                cert_created_at,
                &entries,
            )
            .expect("store certificate");
        }

        // --- Local galactic_seed system (cert-less; preimage-proof shape).
        let seed_pool = crate::crypto::shake256(b"tc-030-005-seed-pool", 48);
        let seed_nonce = vec![0x55u8; 16];
        let seed_genome = entropy::compute_star_genome(&seed_pool, &host_pk_arr, &seed_nonce);
        let seed_system_id = derive_system_id(&seed_genome, &host_pk_arr);
        conn.execute(
            "INSERT INTO systems
             (name, star_genome, entropy_pool, node_pubkey, nonce, status)
             VALUES ('SeedGate', ?1, ?2, ?3, ?4, 'galactic_seed')",
            rusqlite::params![seed_genome, seed_pool, host_pk.to_vec(), seed_nonce],
        )
        .unwrap();

        // --- Stale pre-v8 local rows: same-second (homestar) and
        //     future-skewed (seed), both with corrupt signatures.
        seed_discovered_row_raw(
            &conn,
            &homestar_system_id,
            now_unix, // same-second stale row
            vec![0xA5u8; 64], // corrupt/mismatched signature
            0,
            false,
        );
        seed_discovered_row_raw(
            &conn,
            &seed_system_id,
            now_unix + 60, // future-skewed stale row
            vec![0x5Au8; 64],
            1_700_000_010, // preserved origin — the seed's created_at source
            false,
        );

        // Input: the startup self-heal pass.
        let announcements =
            local_committed_announcements(&conn, &identity, now_unix).expect("local sync");
        assert_eq!(announcements.len(), 2, "both committed systems must sync");

        let homestar_ann = announcements
            .iter()
            .find(|a| a.system_id == homestar_system_id)
            .expect("homestar announcement");
        let seed_ann = announcements
            .iter()
            .find(|a| a.system_id == seed_system_id)
            .expect("seed announcement");

        // Outcome 1: homestar created_at sourced from
        // genesis_certificates.created_at (not now_unix, not
        // first_discovered_at).
        assert_eq!(homestar_ann.created_at, cert_created_at);
        // Outcome 2: seed created_at preserved from the existing
        // origin_created_at.
        assert_eq!(seed_ann.created_at, 1_700_000_010);
        // Outcome 3: strictly monotonic announce_timestamps + non-ceremony.
        assert_eq!(homestar_ann.announce_timestamp, now_unix + 1, "must beat the same-second stale row");
        assert_eq!(seed_ann.announce_timestamp, now_unix + 61, "must beat the future-skewed stale row");
        assert!(!homestar_ann.is_live_ceremony);
        assert!(!seed_ann.is_live_ceremony);
        // Both fresh signatures verify (the seed needs the bootstrap list).
        verify_galaxy_announcement(homestar_ann, &trusted, &[])
            .expect("homestar self-announcement verifies");
        verify_galaxy_announcement(seed_ann, &trusted, &[])
            .expect("seed self-announcement verifies");

        // Outcome 4: the startup ingest unconditionally overwrites both
        // stale rows and the catalog verifies 100%.
        for ann in &announcements {
            let verification =
                verify_galaxy_announcement(ann, &trusted, &[]).expect("verifies");
            let record = DiscoveredSystemRecord::from_verified_announcement(
                ann,
                &verification.cert_strength,
                now_unix + 5,
            )
            .expect("record");
            assert!(
                upsert_discovered_system(&conn, &record).expect("upsert"),
                "the monotonic self-heal row must overwrite the stale row"
            );
        }
        let catalog = catalog_announcements(&conn).expect("catalog");
        assert_eq!(catalog.len(), 2);
        for ann in &catalog {
            verify_galaxy_announcement(ann, &trusted, &[])
                .expect("self-healed catalog must verify 100%");
        }
        // The stale signatures are gone.
        let row = load_discovered_system(&conn, &homestar_system_id)
            .expect("load")
            .expect("row");
        assert_eq!(row.announce_signature, homestar_ann.host_signature);
    }

    /// TC-032-006: `apply_liveness_transition` steady-state idempotency —
    /// transitions emit exactly one event; steady-state repeats return
    /// `None` (zero duplicate WS broadcasts) while still advancing
    /// `last_probed_at`.
    #[test]
    fn tc_032_006_apply_liveness_transition_steady_state_idempotency() {
        let conn = memory_db();
        let bus = galaxy_event_bus();
        let mut rx = bus.subscribe();
        let system_id = "e0e0".repeat(8);

        // Seed an UNPROBED row (both liveness columns NULL).
        let host_pk = crate::crypto::shake256(b"tc-032-006-host", 32);
        let record = DiscoveredSystemRecord {
            system_id: system_id.clone(),
            name: "IdemStar".to_string(),
            status: "fallow".to_string(),
            host_peer_id: "tc-032-006-host-peer".to_string(),
            host_node_pubkey: host_pk.clone(),
            genesis_pubkey: host_pk.clone(),
            star_genome: crate::crypto::shake256(b"tc-032-006-genome", 128),
            spectral_class: "G".to_string(),
            orbital_slots: 5,
            metallicity: 0.0,
            x: 1.0,
            y: 2.0,
            z: 3.0,
            arm_index: 0,
            galactic_radius: 10.0,
            homeworld_name: None,
            homeworld_orbital_index: None,
            species_name: None,
            cert_strength: "weak".to_string(),
            certificate_json: "{}".to_string(),
            provider_pubkeys_json: "[]".to_string(),
            announce_timestamp: 1,
            announce_signature: vec![0u8; 64],
            first_discovered_at: 1,
            last_seen_online_at: None,
            origin_created_at: 1,
            origin_is_live_ceremony: false,
            last_probed_at: None,
        };
        upsert_discovered_system(&conn, &record).expect("seed");

        let drain = |rx: &mut tokio::sync::broadcast::Receiver<GalaxyUiEvent>| -> usize {
            let mut events = 0;
            while let Ok(_ev) = rx.try_recv() {
                events += 1;
            }
            events
        };
        let liveness = |conn: &Connection| -> (Option<i64>, Option<i64>) {
            conn.query_row(
                "SELECT last_seen_online_at, last_probed_at FROM discovered_systems
                 WHERE system_id = ?1",
                [&system_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
        };

        // Step 1: None -> true emits exactly one SystemOnline.
        let ev = apply_liveness_transition(&conn, &bus, &system_id, true, 1_000)
            .expect("t1");
        assert_eq!(
            ev,
            Some(GalaxyUiEvent::SystemOnline { system_id: system_id.clone() })
        );
        assert_eq!(drain(&mut rx), 1, "the None -> true flip emits exactly ONE event");

        // Step 2: steady-state true returns None (zero events) while STILL
        // advancing last_probed_at and last_seen_online_at.
        let ev = apply_liveness_transition(&conn, &bus, &system_id, true, 2_000)
            .expect("t2");
        assert_eq!(ev, None, "steady-state online must return None");
        assert_eq!(drain(&mut rx), 0, "steady-state online must emit ZERO events");
        assert_eq!(liveness(&conn), (Some(2_000), Some(2_000)));

        // Step 3: true -> false emits exactly one SystemOffline.
        let ev = apply_liveness_transition(&conn, &bus, &system_id, false, 3_000)
            .expect("t3");
        assert_eq!(
            ev,
            Some(GalaxyUiEvent::SystemOffline { system_id: system_id.clone() })
        );
        assert_eq!(drain(&mut rx), 1, "the true -> false flip emits exactly ONE event");

        // Step 4: steady-state false returns None; last_probed_at advances
        // to t4 while last_seen_online_at stays NULL.
        let ev = apply_liveness_transition(&conn, &bus, &system_id, false, 4_000)
            .expect("t4");
        assert_eq!(ev, None, "steady-state offline must return None");
        assert_eq!(drain(&mut rx), 0, "steady-state offline must emit ZERO events");
        assert_eq!(liveness(&conn), (None, Some(4_000)));
    }
}
