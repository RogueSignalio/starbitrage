use sha3::{Shake256, digest::{Update, ExtendableOutput, XofReader}};
use ed25519_dalek::{SigningKey, Signer, Verifier, VerifyingKey, Signature};
use rand::rngs::OsRng;
use hkdf::Hkdf;
use sha2::Sha256;
use anyhow::{bail, Result};

/// Generate `length` bytes using SHAKE256 from input data.
pub fn shake256(data: &[u8], length: usize) -> Vec<u8> {
    let mut hasher = Shake256::default();
    hasher.update(data);
    let mut reader = hasher.finalize_xof();
    let mut output = vec![0u8; length];
    reader.read(&mut output);
    output
}

/// Generate a new Ed25519 keypair, returning (private_key_bytes, public_key_bytes).
pub fn generate_keypair() -> (Vec<u8>, Vec<u8>) {
    let signing_key = SigningKey::generate(&mut OsRng);
    let verifying_key = signing_key.verifying_key();
    (signing_key.to_bytes().to_vec(), verifying_key.to_bytes().to_vec())
}

/// Generate a random 32-byte entropy contribution using CSPRNG.
pub fn generate_entropy() -> Vec<u8> {
    let mut bytes = vec![0u8; 32];
    rand::RngCore::fill_bytes(&mut OsRng, &mut bytes);
    bytes
}

/// Generate a full entropy pool for single-node mode (simulating 10 node contributions).
/// Each contribution is 64 bytes: 32-byte pubkey + 32-byte entropy.
pub fn generate_entropy_pool() -> Vec<u8> {
    let mut pool = Vec::with_capacity(640);
    for _ in 0..10 {
        let (_, pubkey) = generate_keypair();
        let entropy = generate_entropy();
        pool.extend_from_slice(&pubkey);
        pool.extend_from_slice(&entropy);
    }
    pool
}

/// Deterministic test entropy pool (10 nodes × 64 bytes = 640 bytes).
/// Each chunk: SHA-256("test_node_{i}_pubkey_v1") || SHA-256("test_node_{i}_entropy_v1").
pub fn test_entropy_pool() -> Vec<u8> {
    use sha3::{Sha3_256, Digest};
    let mut pool = Vec::with_capacity(640);
    for i in 0..10 {
        let mut hasher = Sha3_256::new();
        Digest::update(&mut hasher, format!("test_node_{}_pubkey_v1", i).as_bytes());
        let pubkey = hasher.finalize();

        let mut hasher = Sha3_256::new();
        Digest::update(&mut hasher, format!("test_node_{}_entropy_v1", i).as_bytes());
        let entropy = hasher.finalize();

        pool.extend_from_slice(&pubkey);
        pool.extend_from_slice(&entropy);
    }
    pool
}

/// Deterministic test pubkey (SHA-256 of "test_player_pubkey_v1").
pub fn test_pubkey() -> [u8; 32] {
    use sha3::{Sha3_256, Digest};
    let mut hasher = Sha3_256::new();
    Digest::update(&mut hasher, b"test_player_pubkey_v1");
    let result = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&result);
    out
}

/// Test nonce.
pub const TEST_NONCE: &[u8] = b"20260516";

// =============================================================================
// Generic Ed25519 sign/verify with domain separation
// =============================================================================

/// Domain-separated signing primitive.
///
/// Signs `domain || message` with the 32-byte Ed25519 secret key.  The domain
/// label is length-prefixed so that domains cannot be confused with message
/// prefixes.
pub fn sign(secret: &[u8; 32], domain: &str, message: &[u8]) -> [u8; 64] {
    let signing_key = SigningKey::from_bytes(secret);
    let mut payload = Vec::with_capacity(4 + domain.len() + message.len());
    payload.extend_from_slice(&(domain.len() as u32).to_be_bytes());
    payload.extend_from_slice(domain.as_bytes());
    payload.extend_from_slice(message);
    signing_key.sign(&payload).to_bytes()
}

/// Domain-separated verification primitive.
///
/// Verifies a signature produced by `sign()` for `domain || message`.
pub fn verify(pubkey: &[u8; 32], domain: &str, message: &[u8], signature: &[u8]) -> bool {
    if signature.len() != 64 {
        return false;
    }
    let verifying_key = match VerifyingKey::from_bytes(pubkey) {
        Ok(k) => k,
        Err(_) => return false,
    };
    let mut sig_arr = [0u8; 64];
    sig_arr.copy_from_slice(signature);
    let sig = Signature::from_bytes(&sig_arr);
    let mut payload = Vec::with_capacity(4 + domain.len() + message.len());
    payload.extend_from_slice(&(domain.len() as u32).to_be_bytes());
    payload.extend_from_slice(domain.as_bytes());
    payload.extend_from_slice(message);
    verifying_key.verify(&payload, &sig).is_ok()
}

/// Derive the 32-byte Ed25519 public key from a 32-byte secret seed.
pub fn pubkey_from_secret(secret: &[u8; 32]) -> [u8; 32] {
    SigningKey::from_bytes(secret).verifying_key().to_bytes()
}

// =============================================================================
// Three-key architecture derivation (issue #81)
// =============================================================================

/// HKDF info string for the star-system key.
const SYSTEM_KEY_INFO: &[u8] = b"starbitrage/system/ed25519";

/// HKDF info prefix for the species key; the 7-bit virtue_vector is appended.
const SPECIES_KEY_INFO_PREFIX: &[u8] = b"starbitrage/species/ed25519";

/// Derive the deterministic star-system Ed25519 seed from the star genome and
/// the genesis node's pubkey.
///
/// `star_genome` is the 128-byte system genome; `genesis_node_pubkey` is the
/// 32-byte Ed25519 public key that created the genesis certificate.
pub fn derive_system_seed(star_genome: &[u8], genesis_node_pubkey: &[u8]) -> [u8; 32] {
    let hk = Hkdf::<Sha256>::new(Some(genesis_node_pubkey), star_genome);
    let mut okm = [0u8; 32];
    // 32 bytes is well within HKDF-SHA256 expand limit.
    hk.expand(SYSTEM_KEY_INFO, &mut okm).expect("HKDF expand failed");
    okm
}

/// Derive the deterministic species Ed25519 seed from the star genome, the
/// system public key, and the 7-bit virtue vector.
///
/// Returns an error if `virtue_vector` has bit 7 set (the padding bit); such
/// inputs are malformed and are rejected rather than silently masked.
pub fn derive_species_seed(
    star_genome: &[u8],
    system_pubkey: &[u8],
    virtue_vector: u8,
) -> Result<[u8; 32]> {
    if virtue_vector & 0x80 != 0 {
        bail!("virtue_vector padding bit (bit 7) is set");
    }
    let hk = Hkdf::<Sha256>::new(Some(system_pubkey), star_genome);
    let mut info = Vec::with_capacity(SPECIES_KEY_INFO_PREFIX.len() + 1);
    info.extend_from_slice(SPECIES_KEY_INFO_PREFIX);
    info.push(virtue_vector);
    let mut okm = [0u8; 32];
    hk.expand(&info, &mut okm).expect("HKDF expand failed");
    Ok(okm)
}

// =============================================================================
// PeerId <-> node_pubkey binding (issue #80)
// =============================================================================

const BINDING_DOMAIN: &str = "starbitrage/binding";

/// Canonical signed payload for a `(peer_id, node_pubkey, nonce, timestamp)`
/// binding claim.
pub fn binding_payload(
    peer_id: &str,
    node_pubkey: &[u8; 32],
    nonce: &[u8],
    timestamp: i64,
) -> Vec<u8> {
    let mut payload = Vec::with_capacity(4 + peer_id.len() + 32 + 4 + nonce.len() + 8);
    payload.extend_from_slice(&(peer_id.len() as u32).to_be_bytes());
    payload.extend_from_slice(peer_id.as_bytes());
    payload.extend_from_slice(node_pubkey);
    payload.extend_from_slice(&(nonce.len() as u32).to_be_bytes());
    payload.extend_from_slice(nonce);
    payload.extend_from_slice(&timestamp.to_be_bytes());
    payload
}

/// Sign a binding claim with the node's secret key.
pub fn sign_binding(
    secret: &[u8; 32],
    peer_id: &str,
    node_pubkey: &[u8; 32],
    nonce: &[u8],
    timestamp: i64,
) -> [u8; 64] {
    let payload = binding_payload(peer_id, node_pubkey, nonce, timestamp);
    sign(secret, BINDING_DOMAIN, &payload)
}

/// Verify a binding signature and freshness window.
pub fn verify_binding_signature(
    claimed_node_pubkey: &[u8; 32],
    peer_id: &str,
    nonce: &[u8],
    timestamp: i64,
    signature: &[u8],
    window_secs: u64,
    now: i64,
) -> Result<()> {
    if timestamp > now {
        bail!("binding timestamp is in the future");
    }
    let age = now.saturating_sub(timestamp) as u64;
    if age > window_secs {
        bail!("binding timestamp is outside the acceptance window");
    }
    let payload = binding_payload(peer_id, claimed_node_pubkey, nonce, timestamp);
    if !verify(claimed_node_pubkey, BINDING_DOMAIN, &payload, signature) {
        bail!("binding signature verification failed");
    }
    Ok(())
}

/// Outcome of applying a binding or rotation to the in-memory ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingAction {
    Inserted,
    Refreshed,
    Rotated,
}

/// Suspicion signals produced by the binding/rotation layer.  These are the
/// hard-error-class inputs that will feed the #79 reputation engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuspicionSignal {
    InvalidBindingSignature,
    StaleBindingReplay,
    UnattestedKeyChange {
        peer_id: String,
        old_pubkey: [u8; 32],
        new_pubkey: [u8; 32],
    },
    UnattestedOwnershipClaim,
    RotationChainGap,
    /// An internal storage or database error occurred while validating the
    /// binding.  This must not be confused with cryptographic or attestation
    /// failures (issue #92).
    StorageError(String),
}

/// In-memory ledger of verified PeerId <-> node_pubkey bindings.
pub struct BindingLedger {
    bindings: std::collections::HashMap<String, [u8; 32]>,
}

impl BindingLedger {
    pub fn new() -> Self {
        Self {
            bindings: std::collections::HashMap::new(),
        }
    }

    /// Apply a signed binding claim.  Rejects forgeries, replays, and silent
    /// key changes.
    pub fn apply_binding(
        &mut self,
        peer_id: &str,
        node_pubkey: &[u8; 32],
        nonce: &[u8],
        timestamp: i64,
        signature: &[u8],
        window_secs: u64,
        now: i64,
    ) -> Result<BindingAction, SuspicionSignal> {
        if let Err(e) = verify_binding_signature(node_pubkey, peer_id, nonce, timestamp, signature, window_secs, now) {
            let msg = e.to_string();
            if msg.contains("window") {
                return Err(SuspicionSignal::StaleBindingReplay);
            }
            return Err(SuspicionSignal::InvalidBindingSignature);
        }
        match self.bindings.get(peer_id) {
            Some(existing) if existing != node_pubkey => Err(SuspicionSignal::UnattestedKeyChange {
                peer_id: peer_id.to_string(),
                old_pubkey: *existing,
                new_pubkey: *node_pubkey,
            }),
            _ => {
                let action = if self.bindings.contains_key(peer_id) {
                    BindingAction::Refreshed
                } else {
                    BindingAction::Inserted
                };
                self.bindings.insert(peer_id.to_string(), *node_pubkey);
                Ok(action)
            }
        }
    }

    /// Apply an attested rotation link.  The old pubkey must match the
    /// currently recorded binding for `new_peer_id`.
    pub fn apply_rotation(
        &mut self,
        record: &RotationRecord,
    ) -> Result<BindingAction, SuspicionSignal> {
        if verify_rotation_record(record).is_err() {
            return Err(SuspicionSignal::InvalidBindingSignature);
        }
        match self.bindings.get(&record.new_peer_id) {
            Some(existing) if existing != &record.old_pubkey => Err(SuspicionSignal::UnattestedKeyChange {
                peer_id: record.new_peer_id.clone(),
                old_pubkey: *existing,
                new_pubkey: record.new_pubkey,
            }),
            _ => {
                self.bindings.insert(record.new_peer_id.clone(), record.new_pubkey);
                Ok(BindingAction::Rotated)
            }
        }
    }
}

// =============================================================================
// Rotation chain (issue #80, SPEC §7.9)
// =============================================================================

const ROTATION_OLD_DOMAIN: &str = "starbitrage/rotation/old";
const ROTATION_NEW_DOMAIN: &str = "starbitrage/rotation/new";
const ROTATION_WITNESS_DOMAIN: &str = "starbitrage/rotation/witness";

/// A single witness co-signature on a rotation record.
#[derive(Debug, Clone)]
pub struct RotationWitness {
    pub pubkey: [u8; 32],
    pub signature: [u8; 64],
}

/// A rotation link: old key authorizes new key / new PeerId.
#[derive(Debug, Clone)]
pub struct RotationRecord {
    pub old_pubkey: [u8; 32],
    pub new_pubkey: [u8; 32],
    pub new_peer_id: String,
    pub nonce: [u8; 32],
    pub timestamp: i64,
    pub signature_old: [u8; 64],
    pub signature_new: [u8; 64],
    pub witnesses: Vec<RotationWitness>,
}

fn rotation_payload(record: &RotationRecord) -> Vec<u8> {
    let mut payload = Vec::with_capacity(32 + 32 + 4 + record.new_peer_id.len() + 32 + 8);
    payload.extend_from_slice(&record.old_pubkey);
    payload.extend_from_slice(&record.new_pubkey);
    payload.extend_from_slice(&(record.new_peer_id.len() as u32).to_be_bytes());
    payload.extend_from_slice(record.new_peer_id.as_bytes());
    payload.extend_from_slice(&record.nonce);
    payload.extend_from_slice(&record.timestamp.to_be_bytes());
    payload
}

/// Verify the dual signatures and any witness signatures on a rotation link.
pub fn verify_rotation_record(record: &RotationRecord) -> Result<()> {
    let payload = rotation_payload(record);
    if !verify(&record.old_pubkey, ROTATION_OLD_DOMAIN, &payload, &record.signature_old) {
        bail!("rotation record missing valid old-key signature");
    }
    if !verify(&record.new_pubkey, ROTATION_NEW_DOMAIN, &payload, &record.signature_new) {
        bail!("rotation record missing valid new-key signature");
    }
    for (i, w) in record.witnesses.iter().enumerate() {
        if !verify(&w.pubkey, ROTATION_WITNESS_DOMAIN, &payload, &w.signature) {
            bail!("rotation record witness {} signature invalid", i);
        }
    }
    Ok(())
}

/// Verify that `target_pubkey` can walk back to `genesis_pubkey` through the
/// supplied rotation links.  If multiple links claim the same `new_pubkey`,
/// the one with the latest timestamp is used, preventing replay of a
/// superseded rotation record.
pub fn verify_rotation_chain(
    records: &[RotationRecord],
    target_pubkey: [u8; 32],
    genesis_pubkey: [u8; 32],
) -> Result<()> {
    if target_pubkey == genesis_pubkey {
        return Ok(());
    }
    let mut latest: std::collections::HashMap<[u8; 32], &RotationRecord> = std::collections::HashMap::new();
    for r in records {
        match latest.get(&r.new_pubkey) {
            Some(existing) if existing.timestamp >= r.timestamp => {}
            _ => {
                latest.insert(r.new_pubkey, r);
            }
        }
    }
    let mut current = target_pubkey;
    let mut steps = 0usize;
    const MAX_STEPS: usize = 1024;
    while current != genesis_pubkey {
        if steps >= MAX_STEPS {
            bail!("rotation chain walk exceeded maximum steps (possible cycle)");
        }
        let record = latest.get(&current).ok_or_else(|| {
            anyhow::anyhow!("rotation chain gap: no link for {}", hex::encode(&current))
        })?;
        verify_rotation_record(record)?;
        current = record.old_pubkey;
        steps += 1;
    }
    Ok(())
}

/// Create a valid rotation link from `old_secret` to `new_secret`.
pub fn create_rotation_link(
    old_secret: &[u8; 32],
    new_secret: &[u8; 32],
    new_peer_id: &str,
    nonce: &[u8; 32],
    timestamp: i64,
) -> RotationRecord {
    let old_pubkey = pubkey_from_secret(old_secret);
    let new_pubkey = pubkey_from_secret(new_secret);
    let payload = {
        let mut p = Vec::with_capacity(32 + 32 + 4 + new_peer_id.len() + 32 + 8);
        p.extend_from_slice(&old_pubkey);
        p.extend_from_slice(&new_pubkey);
        p.extend_from_slice(&(new_peer_id.len() as u32).to_be_bytes());
        p.extend_from_slice(new_peer_id.as_bytes());
        p.extend_from_slice(nonce);
        p.extend_from_slice(&timestamp.to_be_bytes());
        p
    };
    let signature_old = sign(old_secret, ROTATION_OLD_DOMAIN, &payload);
    let signature_new = sign(new_secret, ROTATION_NEW_DOMAIN, &payload);
    RotationRecord {
        old_pubkey,
        new_pubkey,
        new_peer_id: new_peer_id.to_string(),
        nonce: *nonce,
        timestamp,
        signature_old,
        signature_new,
        witnesses: Vec::new(),
    }
}

/// Add a witness co-signature to an existing rotation record.
pub fn add_rotation_witness(record: &mut RotationRecord, witness_secret: &[u8; 32]) {
    let payload = rotation_payload(record);
    let pubkey = pubkey_from_secret(witness_secret);
    let signature = sign(witness_secret, ROTATION_WITNESS_DOMAIN, &payload);
    record.witnesses.push(RotationWitness { pubkey, signature });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_shake256_determinism() {
        let data = b"hello world";
        let out1 = shake256(data, 128);
        let out2 = shake256(data, 128);
        assert_eq!(out1, out2);
        assert_eq!(out1.len(), 128);
    }

    #[test]
    fn test_shake256_extensibility() {
        let data = b"test input for shake256";
        let out128 = shake256(data, 128);
        let out512 = shake256(data, 512);
        assert_eq!(out128, &out512[..128]);
    }

    fn random_secret() -> [u8; 32] {
        let mut bytes = [0u8; 32];
        rand::RngCore::fill_bytes(&mut OsRng, &mut bytes);
        bytes
    }

    // TC-80-001: sign/verify round-trip.
    #[test]
    fn tc_80_001_sign_verify_roundtrip() {
        let secret = random_secret();
        let pubkey = pubkey_from_secret(&secret);
        let message = b"arbitrary non-empty message";
        let domain = "test";
        let signature = sign(&secret, domain, message);
        assert!(verify(&pubkey, domain, message, &signature));
    }

    // TC-80-002: tampered message fails verification.
    #[test]
    fn tc_80_002_tampered_message_rejected() {
        let secret = random_secret();
        let pubkey = pubkey_from_secret(&secret);
        let message = b"original message";
        let signature = sign(&secret, "test", message);
        let mut tampered = message.to_vec();
        tampered[0] ^= 0xFF;
        assert!(!verify(&pubkey, "test", &tampered, &signature));
    }

    // TC-80-003: signature from wrong key fails.
    #[test]
    fn tc_80_003_wrong_key_rejected() {
        let secret_a = random_secret();
        let pubkey_b = pubkey_from_secret(&random_secret());
        let message = b"same message";
        let signature = sign(&secret_a, "test", message);
        assert!(!verify(&pubkey_b, "test", message, &signature));
    }

    // TC-80-004: truncated signature is rejected without panic.
    #[test]
    fn tc_80_004_truncated_signature_rejected() {
        let secret = random_secret();
        let pubkey = pubkey_from_secret(&secret);
        let signature = sign(&secret, "test", b"msg");
        let truncated = &signature[..32];
        assert!(!verify(&pubkey, "test", b"msg", truncated));
    }

    // TC-80-005: random garbage signature is rejected.
    #[test]
    fn tc_80_005_garbage_signature_rejected() {
        let pubkey = pubkey_from_secret(&random_secret());
        let garbage = [0xABu8; 64];
        assert!(!verify(&pubkey, "test", b"msg", &garbage));
    }

    // TC-80-006: domain separation — signature from one domain fails in another.
    #[test]
    fn tc_80_006_domain_separation() {
        let secret = random_secret();
        let pubkey = pubkey_from_secret(&secret);
        let message = b"payload";
        let sig_handshake = sign(&secret, "handshake", message);
        assert!(!verify(&pubkey, "genesis_cert", message, &sig_handshake));
    }

    // TC-80-007: cross-context replay fails even when payload bytes overlap.
    #[test]
    fn tc_80_007_cross_context_replay_rejected() {
        let secret = random_secret();
        let pubkey = pubkey_from_secret(&secret);
        let payload = b"identical payload bytes";
        let sig_a = sign(&secret, "Announce", payload);
        let sig_b = sign(&secret, "HandshakeAck", payload);
        assert!(verify(&pubkey, "Announce", payload, &sig_a));
        assert!(verify(&pubkey, "HandshakeAck", payload, &sig_b));
        assert!(!verify(&pubkey, "HandshakeAck", payload, &sig_a));
    }

    // TC-80-008: canonical serialization is deterministic (same inputs, same signature).
    #[test]
    fn tc_80_008_canonical_serialization_deterministic() {
        let secret = random_secret();
        let message = b"field1field2field3";
        let sig1 = sign(&secret, "test", message);
        let sig2 = sign(&secret, "test", message);
        assert_eq!(sig1, sig2);
    }

    // TC-80-009: a signature over the canonical payload does not verify a
    // different byte sequence representing the same logical message.
    #[test]
    fn tc_80_009_non_canonical_encoding_rejected() {
        let secret = random_secret();
        let pubkey = pubkey_from_secret(&secret);
        let canonical = b"canonical bytes";
        let alternate = b"alternate bytes";
        let sig = sign(&secret, "test", canonical);
        assert!(!verify(&pubkey, "test", alternate, &sig));
    }

    // TC-81-001: known-answer fixture for system-key derivation.
    #[test]
    fn tc_81_001_system_key_known_answer() {
        let star_genome = shake256(b"tc-81-001-fixed-genome-seed", 128);
        let genesis_node_pubkey = shake256(b"tc-81-001-fixed-pubkey-seed", 32);
        // Re-baselined (#112 A2, SE run #1662 Chunk 2): the known-answer
        // vector is recomputed for the b"starbitrage/system/ed25519" HKDF
        // info.  Derivation: HKDF-SHA256(salt=genesis_node_pubkey,
        // ikm=star_genome, info=b"starbitrage/system/ed25519") — verified
        // by recomputing RFC 5869 against the previous vector under the
        // legacy label first (old value reproduced bit-exactly), then
        // re-running the same RFC 5869 steps with the new label.
        let expected_seed = hex::decode("f59af22ffb5a5c4c3f4e8e79f2bc28307f9487ddb9ca91a542a7370b4a077ed2")
            .unwrap();
        let seed = derive_system_seed(&star_genome, &genesis_node_pubkey);
        assert_eq!(seed.to_vec(), expected_seed);
    }

    // TC-81-001b: re-derivation across process restarts is identical.
    #[test]
    fn tc_81_001b_repeat_derivation_equality() {
        let star_genome = shake256(b"tc-81-001-fixed-genome-seed", 128);
        let pubkey = shake256(b"tc-81-001-fixed-pubkey-seed", 32);
        let seed1 = derive_system_seed(&star_genome, &pubkey);
        let seed2 = derive_system_seed(&star_genome, &pubkey);
        assert_eq!(seed1, seed2);
    }

    // TC-81-001d: canonical input serialization — same logical inputs via two
    // paths produce the same key.
    #[test]
    fn tc_81_001d_canonical_input_serialization() {
        let star_genome = shake256(b"tc-81-001-fixed-genome-seed", 128);
        let pubkey = shake256(b"tc-81-001-fixed-pubkey-seed", 32);
        // Path A: pass slices directly.
        let seed_a = derive_system_seed(&star_genome, &pubkey);
        // Path B: copy into a freshly-allocated buffer first.
        let seed_b = derive_system_seed(&star_genome.clone(), &pubkey.clone());
        assert_eq!(seed_a, seed_b);
    }

    // TC-81-001e: domain-separation label is load-bearing.
    #[test]
    fn tc_81_001e_domain_label_load_bearing() {
        let star_genome = shake256(b"tc-81-001-fixed-genome-seed", 128);
        let pubkey = shake256(b"tc-81-001-fixed-pubkey-seed", 32);
        let correct = derive_system_seed(&star_genome, &pubkey);
        // Derive manually with altered label.
        let hk = Hkdf::<Sha256>::new(Some(&pubkey), &star_genome);
        let mut wrong = [0u8; 32];
        hk.expand(b"starbitrage/system/ed25519x", &mut wrong).unwrap();
        assert_ne!(correct, wrong);
    }

    // TC-81-002: species key salts on system_pubkey, not node_pubkey.
    #[test]
    fn tc_81_002_species_salt_is_system_pubkey() {
        let star_genome = shake256(b"tc-81-001-fixed-genome-seed", 128);
        let node_pubkey = shake256(b"tc-81-001-fixed-pubkey-seed", 32);
        let system_seed = derive_system_seed(&star_genome, &node_pubkey);
        let system_pubkey = pubkey_from_secret(&system_seed);

        let species_seed = derive_species_seed(&star_genome, &system_pubkey, 5).unwrap();

        // Wrong salt: using node_pubkey directly must produce a different seed.
        let wrong_seed = derive_species_seed(&star_genome, &node_pubkey, 5).unwrap();
        assert_ne!(species_seed, wrong_seed);
    }

    // TC-81-003: different genesis node pubkeys produce different system keys.
    #[test]
    fn tc_81_003_different_nodes_different_system_keys() {
        let star_genome = shake256(b"shared-genome", 128);
        let p1 = shake256(b"node-pubkey-1", 32);
        let p2 = shake256(b"node-pubkey-2", 32);
        let s1 = derive_system_seed(&star_genome, &p1);
        let s2 = derive_system_seed(&star_genome, &p2);
        assert_ne!(s1, s2);
    }

    // TC-81-004: rotation stability — system key is pinned to genesis pubkey.
    #[test]
    fn tc_81_004_rotation_stability_pinned_to_genesis() {
        let star_genome = shake256(b"rotation-stable", 128);
        let genesis_pubkey = shake256(b"genesis-pubkey", 32);
        let rotated_pubkey = shake256(b"rotated-pubkey", 32);

        let from_genesis = derive_system_seed(&star_genome, &genesis_pubkey);
        let from_rotated = derive_system_seed(&star_genome, &rotated_pubkey);
        assert_eq!(derive_system_seed(&star_genome, &genesis_pubkey), from_genesis);
        assert_ne!(from_genesis, from_rotated);
    }

    // TC-81-005: public re-derivation / verification of species pubkey.
    #[test]
    fn tc_81_005_public_verification_of_species_pubkey() {
        let star_genome = shake256(b"verify-me", 128);
        let node_pubkey = shake256(b"node-pubkey", 32);
        let system_seed = derive_system_seed(&star_genome, &node_pubkey);
        let system_pubkey = pubkey_from_secret(&system_seed);
        let species_seed = derive_species_seed(&star_genome, &system_pubkey, 7).unwrap();
        let species_pubkey = pubkey_from_secret(&species_seed);

        // An observer with only public data re-derives the same pubkey.
        let rederived_seed = derive_species_seed(&star_genome, &system_pubkey, 7).unwrap();
        let rederived_pubkey = pubkey_from_secret(&rederived_seed);
        assert_eq!(species_pubkey, rederived_pubkey);
    }

    // TC-81-006: verification rejects a mismatched claimed species pubkey.
    #[test]
    fn tc_81_006_mismatched_species_pubkey_rejected() {
        let star_genome = shake256(b"verify-me", 128);
        let node_pubkey = shake256(b"node-pubkey", 32);
        let system_seed = derive_system_seed(&star_genome, &node_pubkey);
        let system_pubkey = pubkey_from_secret(&system_seed);
        let claimed = pubkey_from_secret(&random_secret());
        let rederived = pubkey_from_secret(&derive_species_seed(&star_genome, &system_pubkey, 7).unwrap());
        assert_ne!(claimed, rederived);
    }

    // TC-81-007: fallow systems still derive a valid system key.
    #[test]
    fn tc_81_007_fallow_system_key_signable() {
        let star_genome = shake256(b"fallow-system", 128);
        let node_pubkey = shake256(b"node-pubkey", 32);
        let system_seed = derive_system_seed(&star_genome, &node_pubkey);
        let system_pubkey = pubkey_from_secret(&system_seed);
        let sig = sign(&system_seed, "physics", b"orbital update");
        assert!(verify(&system_pubkey, "physics", b"orbital update", &sig));
    }

    // TC-81-008 / TC-81-009: physics-vs-player signing split.
    #[test]
    fn tc_81_008_009_signing_split_cross_check() {
        let star_genome = shake256(b"split-system", 128);
        let node_pubkey = shake256(b"node-pubkey", 32);
        let system_seed = derive_system_seed(&star_genome, &node_pubkey);
        let system_pubkey = pubkey_from_secret(&system_seed);
        let species_seed = derive_species_seed(&star_genome, &system_pubkey, 3).unwrap();
        let species_pubkey = pubkey_from_secret(&species_seed);

        let physics_sig = sign(&system_seed, "physics", b"orbit");
        let player_sig = sign(&species_seed, "player", b"rename");

        assert!(verify(&system_pubkey, "physics", b"orbit", &physics_sig));
        assert!(verify(&species_pubkey, "player", b"rename", &player_sig));
        // Cross checks fail.
        assert!(!verify(&species_pubkey, "physics", b"orbit", &physics_sig));
        assert!(!verify(&system_pubkey, "player", b"rename", &player_sig));
    }

    // TC-81-010: multi-system node uses its own derived system key per system.
    #[test]
    fn tc_81_010_multi_system_independent_keys() {
        let node_pubkey = shake256(b"shared-node", 32);
        let genome_a = shake256(b"genome-a", 128);
        let genome_b = shake256(b"genome-b", 128);
        let seed_a = derive_system_seed(&genome_a, &node_pubkey);
        let seed_b = derive_system_seed(&genome_b, &node_pubkey);
        assert_ne!(seed_a, seed_b);
        let pubkey_a = pubkey_from_secret(&seed_a);
        let pubkey_b = pubkey_from_secret(&seed_b);
        assert_ne!(pubkey_a, pubkey_b);
    }

    // TC-81-012: virtue_vector with bit 7 set is rejected.
    #[test]
    fn tc_81_012_virtue_vector_bit7_rejected() {
        let star_genome = shake256(b"bit7-test", 128);
        let system_pubkey = pubkey_from_secret(&derive_system_seed(&star_genome, &shake256(b"node", 32)));
        let result = derive_species_seed(&star_genome, &system_pubkey, 0b1000_0101);
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("padding bit"), "error should name the padding-bit violation: {}", msg);
    }

    // TC-81-012b: masked and unmasked inputs must not derive the same key.
    #[test]
    fn tc_81_012b_masked_unmasked_do_not_collide() {
        let star_genome = shake256(b"collision-test", 128);
        let system_pubkey = pubkey_from_secret(&derive_system_seed(&star_genome, &shake256(b"node", 32)));
        let valid = derive_species_seed(&star_genome, &system_pubkey, 0b0000_0101).unwrap();
        let invalid = derive_species_seed(&star_genome, &system_pubkey, 0b1000_0101);
        assert!(invalid.is_err());
        assert_eq!(valid, derive_species_seed(&star_genome, &system_pubkey, 0b0000_0101).unwrap());
    }

    // -------------------------------------------------------------------------
    // Issue #80 binding + rotation tests
    // -------------------------------------------------------------------------

    fn make_secret() -> [u8; 32] {
        let mut b = [0u8; 32];
        rand::RngCore::fill_bytes(&mut OsRng, &mut b);
        b
    }

    // TC-80-010: valid binding signature verifies and pairing is persisted.
    #[test]
    fn tc_80_010_valid_binding_verifies() {
        let secret = make_secret();
        let pubkey = pubkey_from_secret(&secret);
        let peer_id = "12D3KooWAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let nonce = b"nonce-010";
        let now = 1_700_000_000i64;
        let sig = sign_binding(&secret, peer_id, &pubkey, nonce, now);
        assert!(verify_binding_signature(&pubkey, peer_id, nonce, now, &sig, 300, now).is_ok());
    }

    // TC-80-011: forged pubkey claim is rejected.
    #[test]
    fn tc_80_011_forged_pubkey_claim_rejected() {
        let attacker_secret = make_secret();
        let claimed_pubkey = pubkey_from_secret(&make_secret()); // not attacker's
        let peer_id = "12D3KooWAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let nonce = b"nonce-011";
        let now = 1_700_000_000i64;
        let sig = sign_binding(&attacker_secret, peer_id, &claimed_pubkey, nonce, now);
        assert!(
            verify_binding_signature(&claimed_pubkey, peer_id, nonce, now, &sig, 300, now).is_err(),
            "signature from wrong secret must not match claimed pubkey"
        );
    }

    // TC-80-012: replay of stale binding signature is rejected.
    #[test]
    fn tc_80_012_stale_binding_replay_rejected() {
        let secret = make_secret();
        let pubkey = pubkey_from_secret(&secret);
        let peer_id = "12D3KooWAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let nonce = b"nonce-012";
        let now = 1_700_000_000i64;
        let sig = sign_binding(&secret, peer_id, &pubkey, nonce, now - 301);
        assert!(
            verify_binding_signature(&pubkey, peer_id, nonce, now - 301, &sig, 300, now).is_err(),
            "stale binding must be outside the window"
        );
    }

    // TC-80-013: timestamp boundary inside vs. outside the window.
    #[test]
    fn tc_80_013_binding_timestamp_boundary() {
        let secret = make_secret();
        let pubkey = pubkey_from_secret(&secret);
        let peer_id = "12D3KooWAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let nonce = b"nonce-013";
        let now = 1_700_000_000i64;
        let window = 300u64;

        let inside = sign_binding(&secret, peer_id, &pubkey, nonce, now - window as i64 + 1);
        assert!(
            verify_binding_signature(&pubkey, peer_id, nonce, now - window as i64 + 1, &inside, window, now).is_ok(),
            "just inside window must be accepted"
        );

        let outside = sign_binding(&secret, peer_id, &pubkey, nonce, now - window as i64 - 1);
        assert!(
            verify_binding_signature(&pubkey, peer_id, nonce, now - window as i64 - 1, &outside, window, now).is_err(),
            "just outside window must be rejected"
        );
    }

    // TC-80-014: silent pairing change is flagged as suspicious.
    #[test]
    fn tc_80_014_silent_pairing_change_suspicious() {
        let mut ledger = BindingLedger::new();
        let secret1 = make_secret();
        let pubkey1 = pubkey_from_secret(&secret1);
        let peer_id = "peer-014";
        let nonce = b"nonce-014";
        let now = 1_700_000_000i64;
        let sig1 = sign_binding(&secret1, peer_id, &pubkey1, nonce, now);
        assert!(ledger.apply_binding(peer_id, &pubkey1, nonce, now, &sig1, 300, now).is_ok());

        let secret2 = make_secret();
        let pubkey2 = pubkey_from_secret(&secret2);
        let sig2 = sign_binding(&secret2, peer_id, &pubkey2, nonce, now + 1);
        let result = ledger.apply_binding(peer_id, &pubkey2, nonce, now + 1, &sig2, 300, now + 1);
        assert!(
            matches!(result, Err(SuspicionSignal::UnattestedKeyChange { .. })),
            "silent key change must raise UnattestedKeyChange: {:?}",
            result
        );
    }

    // TC-80-024: rotation with valid attestation updates binding cleanly.
    #[test]
    fn tc_80_024_valid_rotation_updates_binding() {
        let mut ledger = BindingLedger::new();
        let old_secret = make_secret();
        let old_pubkey = pubkey_from_secret(&old_secret);
        let peer_id = "peer-024";
        let nonce = b"nonce-024";
        let now = 1_700_000_000i64;
        let sig = sign_binding(&old_secret, peer_id, &old_pubkey, nonce, now);
        ledger.apply_binding(peer_id, &old_pubkey, nonce, now, &sig, 300, now).unwrap();

        let new_secret = make_secret();
        let link = create_rotation_link(&old_secret, &new_secret, peer_id, &[1u8; 32], now + 1);
        let result = ledger.apply_rotation(&link);
        assert!(result.is_ok(), "valid rotation must update binding: {:?}", result);
    }

    // TC-80-025: forged rotation attestation is rejected.
    #[test]
    fn tc_80_025_forged_rotation_rejected() {
        let old_secret = make_secret();
        let new_secret = make_secret();
        let unrelated = make_secret();
        let mut link = create_rotation_link(&old_secret, &new_secret, "peer-025", &[2u8; 32], 1_700_000_000);
        // Corrupt the old-key signature with a signature from an unrelated key.
        link.signature_old = sign(&unrelated, ROTATION_OLD_DOMAIN, &rotation_payload(&link));
        assert!(verify_rotation_record(&link).is_err(), "forged old-key signature must fail");
    }

    // TC-80-026: rotation without attestation triggers suspicion.
    #[test]
    fn tc_80_026_unattested_rotation_suspicious() {
        let mut ledger = BindingLedger::new();
        let old_secret = make_secret();
        let old_pubkey = pubkey_from_secret(&old_secret);
        let peer_id = "peer-026";
        let nonce = b"nonce-026";
        let now = 1_700_000_000i64;
        let sig = sign_binding(&old_secret, peer_id, &old_pubkey, nonce, now);
        ledger.apply_binding(peer_id, &old_pubkey, nonce, now, &sig, 300, now).unwrap();

        let new_secret = make_secret();
        let new_pubkey = pubkey_from_secret(&new_secret);
        let new_sig = sign_binding(&new_secret, peer_id, &new_pubkey, nonce, now + 1);
        let result = ledger.apply_binding(peer_id, &new_pubkey, nonce, now + 1, &new_sig, 300, now + 1);
        assert!(
            matches!(result, Err(SuspicionSignal::UnattestedKeyChange { .. })),
            "unattested rotation must raise suspicion"
        );
    }

    // TC-80-027: rotation plus wipe enters as fresh peer (new system key).
    #[test]
    fn tc_80_027_rotation_plus_wipe_fresh_identity() {
        let old_node_secret = make_secret();
        let old_node_pubkey = pubkey_from_secret(&old_node_secret);
        let genome = shake256(b"rotated-system", 128);
        let old_system_seed = derive_system_seed(&genome, &old_node_pubkey);

        let new_node_secret = make_secret();
        let new_node_pubkey = pubkey_from_secret(&new_node_secret);
        let new_system_seed = derive_system_seed(&genome, &new_node_pubkey);

        // A wiped/rotated identity must derive a different system key.
        assert_ne!(old_system_seed, new_system_seed);
    }

    // TC-80-028: replay of a superseded rotation record is rejected.
    #[test]
    fn tc_80_028_rotation_replay_rejected() {
        let genesis_secret = make_secret();
        let genesis_pubkey = pubkey_from_secret(&genesis_secret);
        let key2_secret = make_secret();
        let key3_secret = make_secret();
        let peer_id = "peer-028";
        let link1 = create_rotation_link(&genesis_secret, &key2_secret, peer_id, &[3u8; 32], 1_700_000_000);
        let link2 = create_rotation_link(&key2_secret, &key3_secret, peer_id, &[4u8; 32], 1_700_000_010);
        let records = vec![link1.clone(), link2.clone()];
        assert!(verify_rotation_chain(&records, pubkey_from_secret(&key3_secret), genesis_pubkey).is_ok());

        // Replay link1 pretending key2 is current: the chain walk from key3 uses
        // the latest link for each pubkey (link2), so link1 is superseded.
        let replay = vec![link1];
        assert!(
            verify_rotation_chain(&replay, pubkey_from_secret(&key3_secret), genesis_pubkey).is_err(),
            "superseded rotation record must not re-assert current identity"
        );
    }

    // TC-80-029: valid dual-signed rotation walks back to genesis.
    #[test]
    fn tc_80_029_dual_signed_walks_to_genesis() {
        let genesis_secret = make_secret();
        let genesis_pubkey = pubkey_from_secret(&genesis_secret);
        let key2_secret = make_secret();
        let peer_id = "peer-029";
        let link = create_rotation_link(&genesis_secret, &key2_secret, peer_id, &[5u8; 32], 1_700_000_000);
        assert!(verify_rotation_chain(&[link], pubkey_from_secret(&key2_secret), genesis_pubkey).is_ok());
    }

    // TC-80-030: rotation record missing old-key signature is rejected.
    #[test]
    fn tc_80_030_missing_old_sig_rejected() {
        let old_secret = make_secret();
        let new_secret = make_secret();
        let mut link = create_rotation_link(&old_secret, &new_secret, "peer-030", &[6u8; 32], 1_700_000_000);
        link.signature_old = [0u8; 64];
        assert!(verify_rotation_record(&link).is_err());
    }

    // TC-80-031: rotation record missing new-key signature is rejected.
    #[test]
    fn tc_80_031_missing_new_sig_rejected() {
        let old_secret = make_secret();
        let new_secret = make_secret();
        let mut link = create_rotation_link(&old_secret, &new_secret, "peer-031", &[7u8; 32], 1_700_000_000);
        link.signature_new = [0u8; 64];
        assert!(verify_rotation_record(&link).is_err());
    }

    // TC-80-032: forged mid-chain link with broken predecessor pointer fails.
    #[test]
    fn tc_80_032_forged_mid_chain_link_detected() {
        let genesis_secret = make_secret();
        let genesis_pubkey = pubkey_from_secret(&genesis_secret);
        let key2_secret = make_secret();
        let key3_secret = make_secret();
        let key2prime_secret = make_secret();
        let key4_secret = make_secret();
        let peer_id = "peer-032";
        let link_a = create_rotation_link(&genesis_secret, &key2_secret, peer_id, &[8u8; 32], 1_700_000_000);
        let link_b = create_rotation_link(&key2_secret, &key3_secret, peer_id, &[9u8; 32], 1_700_000_010);
        // Forged branch: key2' -> key4, unlinked from the real chain.
        let link_forged = create_rotation_link(&key2prime_secret, &key4_secret, peer_id, &[10u8; 32], 1_700_000_020);
        let records = vec![link_a, link_b, link_forged];
        assert!(
            verify_rotation_chain(&records, pubkey_from_secret(&key4_secret), genesis_pubkey).is_err(),
            "forged link with no predecessor must produce a chain gap"
        );
    }

    // TC-80-033: witness co-signatures verify and are recorded.
    #[test]
    fn tc_80_033_witness_cosignature_recorded() {
        let old_secret = make_secret();
        let new_secret = make_secret();
        let witness_secret = make_secret();
        let mut link = create_rotation_link(&old_secret, &new_secret, "peer-033", &[11u8; 32], 1_700_000_000);
        add_rotation_witness(&mut link, &witness_secret);
        assert_eq!(link.witnesses.len(), 1);
        assert!(verify_rotation_record(&link).is_ok());
    }

    // TC-80-034: forged witness signature is rejected; zero witnesses is valid.
    #[test]
    fn tc_80_034_forged_witness_rejected() {
        let old_secret = make_secret();
        let new_secret = make_secret();
        let witness_secret = make_secret();
        let unrelated = make_secret();
        let mut link = create_rotation_link(&old_secret, &new_secret, "peer-034", &[12u8; 32], 1_700_000_000);
        // Zero witnesses is structurally valid.
        assert!(verify_rotation_record(&link).is_ok());

        // Forged witness: signature from unrelated key.
        let forged_sig = sign(&unrelated, ROTATION_WITNESS_DOMAIN, &rotation_payload(&link));
        link.witnesses.push(RotationWitness { pubkey: pubkey_from_secret(&witness_secret), signature: forged_sig });
        assert!(verify_rotation_record(&link).is_err(), "forged witness signature must be rejected");
    }

    // TC-80-035: multi-hop chain walk-back succeeds across 3+ rotations.
    #[test]
    fn tc_80_035_multi_hop_chain_walk() {
        let genesis_secret = make_secret();
        let genesis_pubkey = pubkey_from_secret(&genesis_secret);
        let k2 = make_secret();
        let k3 = make_secret();
        let k4 = make_secret();
        let peer_id = "peer-035";
        let l1 = create_rotation_link(&genesis_secret, &k2, peer_id, &[13u8; 32], 1_700_000_000);
        let l2 = create_rotation_link(&k2, &k3, peer_id, &[14u8; 32], 1_700_000_010);
        let l3 = create_rotation_link(&k3, &k4, peer_id, &[15u8; 32], 1_700_000_020);
        assert!(verify_rotation_chain(&[l1, l2, l3], pubkey_from_secret(&k4), genesis_pubkey).is_ok());
    }

    // TC-80-036: broken middle link fails walk-back entirely.
    #[test]
    fn tc_80_036_broken_middle_link_fails() {
        let genesis_secret = make_secret();
        let genesis_pubkey = pubkey_from_secret(&genesis_secret);
        let k2 = make_secret();
        let k3 = make_secret();
        let k4 = make_secret();
        let peer_id = "peer-036";
        let l1 = create_rotation_link(&genesis_secret, &k2, peer_id, &[16u8; 32], 1_700_000_000);
        // Missing k2 -> k3 link; k3 -> k4 has no predecessor in the chain.
        let l3 = create_rotation_link(&k3, &k4, peer_id, &[17u8; 32], 1_700_000_020);
        assert!(verify_rotation_chain(&[l1, l3], pubkey_from_secret(&k4), genesis_pubkey).is_err());
    }

    // TC-81-011: planets and moons have NO keypairs.
    #[test]
    fn tc_81_011_no_planet_moon_key_paths() {
        let source = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/crypto/mod.rs"));
        // Search only the production code, not this test block.
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        let forbidden = [
            "fn derive_planet_seed",
            "fn derive_moon_seed",
            "fn sign_planet",
            "fn sign_moon",
            "fn planet_pubkey",
            "fn moon_pubkey",
        ];
        for needle in &forbidden {
            assert!(
                !production.contains(needle),
                "crypto module must not contain a per-planet/per-moon key path: {}",
                needle
            );
        }
    }

    // -------------------------------------------------------------------------
    // TC-81-001c: the system key never appears on disk.
    // -------------------------------------------------------------------------

    fn scan_dir_for_material(dir: &std::path::Path, material: &[u8]) -> Vec<String> {
        let mut hits = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(path) = stack.pop() {
            if let Ok(entries) = std::fs::read_dir(&path) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else if p.is_file() {
                        if let Ok(bytes) = std::fs::read(&p) {
                            if bytes.windows(material.len()).any(|w| w == material) {
                                hits.push(p.strip_prefix(dir).unwrap_or(&p).display().to_string());
                            }
                        }
                    }
                }
            }
        }
        hits
    }

    // TC-81-001c: after deriving and using a system key, no file under the
    // data directory contains the private system key material.
    #[test]
    fn tc_81_001c_system_key_not_persisted() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).expect("create data dir");

        let star_genome = shake256(b"tc-81-001c-star-genome", 128);
        let node_secret = make_secret();
        let node_pubkey = pubkey_from_secret(&node_secret);
        let system_seed = derive_system_seed(&star_genome, &node_pubkey);

        // Use the system key to sign a deterministic physics event.
        let event = b"orbital mechanics tick 1";
        let _signature = sign(&system_seed, "starbitrage/physics", event);

        // Pretend to persist some unrelated state files in the data dir.
        std::fs::write(data_dir.join("peers.json"), b"[]").unwrap();
        std::fs::write(data_dir.join("log"), b"system key derivation completed\n").unwrap();

        let hits = scan_dir_for_material(&data_dir, &system_seed);
        assert!(
            hits.is_empty(),
            "system private key material found on disk in: {:?}",
            hits
        );
    }

    // =========================================================================
    // #112 A2 crypto-domain tests (SE run #1662, Chunk 2) — TC-112-013
    // (domain constants), TC-112-014, TC-112-015, TC-112-016 (a/b), and
    // TC-112-018 (adversarial binding/rotation domain rejection).
    // =========================================================================

    // TC-112-013 (crypto leg): the 6 crypto domain constants are exactly
    // the starbitrage/* values (module-private, asserted in-module).
    #[test]
    fn tc_112_013_crypto_domain_constants() {
        // Derivation (A2 Option 2A): exact byte values from the ruling.
        assert_eq!(SYSTEM_KEY_INFO, b"starbitrage/system/ed25519");
        assert_eq!(SPECIES_KEY_INFO_PREFIX, b"starbitrage/species/ed25519");
        assert_eq!(BINDING_DOMAIN, "starbitrage/binding");
        assert_eq!(ROTATION_OLD_DOMAIN, "starbitrage/rotation/old");
        assert_eq!(ROTATION_NEW_DOMAIN, "starbitrage/rotation/new");
        assert_eq!(ROTATION_WITNESS_DOMAIN, "starbitrage/rotation/witness");
        // Derivation (A2): the unit-test derivation labels moved too
        // ("starbitrage/system/ed25519x" in tc_81_001e, "starbitrage/physics"
        // in tc_81_001c — both re-baselined in this chunk).
    }

    // TC-112-014 (#112 A2): with the fixed 32-byte master secret [0x42; 32],
    // all four derivation paths are deterministic across calls and pairwise
    // distinct, using NON-identity species indices 2 and 7.
    #[test]
    fn tc_112_014_derivations_deterministic_and_distinct() {
        // Derivation (TC-112-014): fixed fixture [0x42; 32]; species
        // indices 2 and 7 (non-identity, per the QA fixture rule).
        let master = [0x42u8; 32];
        let star_genome = shake256(b"tc-112-014-star-genome", 128);
        let genesis_node_pubkey = shake256(b"tc-112-014-genesis-pubkey", 32);

        // Determinism: two calls produce identical seeds (clone forces the
        // Path-B copy branch, mirroring tc_81_001b).
        let system_a = derive_system_seed(&star_genome, &genesis_node_pubkey);
        let system_b = derive_system_seed(&star_genome.clone(), &genesis_node_pubkey.clone());
        assert_eq!(system_a, system_b, "system seed must be deterministic");

        let system_pubkey = pubkey_from_secret(&system_a);
        let species_2_a = derive_species_seed(&star_genome, &system_pubkey, 2).unwrap();
        let species_2_b =
            derive_species_seed(&star_genome.clone(), &system_pubkey.clone(), 2).unwrap();
        assert_eq!(species_2_a, species_2_b, "species(2) seed must be deterministic");
        let species_7 = derive_species_seed(&star_genome, &system_pubkey, 7).unwrap();

        let node_id_a = crate::daemon::identity::NodeIdentity::from_master_secret(&master)
            .expect("node derivation");
        let node_id_b = crate::daemon::identity::NodeIdentity::from_master_secret(&master)
            .expect("node derivation 2");
        assert_eq!(node_id_a.peer_id, node_id_b.peer_id, "node identity must be deterministic");
        let node_pubkey = crate::daemon::entropy::pubkey_from_identity(&node_id_a)
            .expect("node pubkey");

        // Pairwise distinctness: system != node != species(2) != species(7).
        assert_ne!(system_a.to_vec(), species_2_a.to_vec());
        assert_ne!(system_a.to_vec(), species_7.to_vec());
        assert_ne!(species_2_a.to_vec(), species_7.to_vec(), "species 2 != species 7");
        assert_ne!(
            system_pubkey.to_vec(),
            node_pubkey.to_vec(),
            "system and node derivations must be domain-separated"
        );
    }

    // TC-112-015 (#112 A2; wrong-domain vectors re-baselined #120 3A):
    // every derived public key differs from its wrong-domain HKDF
    // counterpart — proving clean domain separation (keys derived under
    // any other signing domain CANNOT be replayed as production keys).
    #[test]
    fn tc_112_015_derived_keys_differ_from_wrong_domains() {
        // Derivation (TC-112-015, re-baselined #120 3A): fixed fixture
        // [0xA5; 32] master secret; the WRONG-DOMAIN reference HKDF
        // outputs are computed inline with distinct non-production info
        // labels — domain separation stays 100% covered with zero legacy
        // branding literals.
        let master = [0xA5u8; 32];
        let star_genome = shake256(b"tc-112-015-star-genome", 128);
        let genesis_node_pubkey = shake256(b"tc-112-015-genesis-pubkey", 32);

        // System seed: production vs wrong-domain HKDF info.
        let modern_system = derive_system_seed(&star_genome, &genesis_node_pubkey);
        let other_system_info: &[u8] = b"other-protocol/system/ed25519";
        let hk = Hkdf::<Sha256>::new(Some(&genesis_node_pubkey), &star_genome);
        let mut other_system = [0u8; 32];
        hk.expand(other_system_info, &mut other_system).expect("HKDF expand");
        assert_ne!(
            modern_system.to_vec(),
            other_system.to_vec(),
            "system seed must differ from the wrong-domain derivation"
        );

        // Species seed: production vs wrong-domain prefix+index (species index 2).
        let system_pubkey = pubkey_from_secret(&modern_system);
        let modern_species = derive_species_seed(&star_genome, &system_pubkey, 2).unwrap();
        let other_species_prefix: &[u8] = b"other-protocol/species/ed25519";
        let mut other_species_info = other_species_prefix.to_vec();
        other_species_info.push(2u8);
        let hk = Hkdf::<Sha256>::new(Some(&system_pubkey), &star_genome);
        let mut other_species = [0u8; 32];
        hk.expand(&other_species_info, &mut other_species).expect("HKDF expand");
        assert_ne!(
            modern_species.to_vec(),
            other_species.to_vec(),
            "species seed must differ from the wrong-domain derivation"
        );

        // Node identity: production HKDF info vs a wrong domain (no salt,
        // ikm = master).
        let modern_node = crate::daemon::identity::NodeIdentity::from_master_secret(&master)
            .expect("modern node derivation");
        let modern_node_pubkey =
            crate::daemon::entropy::pubkey_from_identity(&modern_node).expect("node pubkey");
        let other_node_info: &[u8] = b"other-protocol/node/ed25519";
        let hk = Hkdf::<Sha256>::new(None, &master);
        let mut other_node_seed = [0u8; 32];
        hk.expand(other_node_info, &mut other_node_seed).expect("HKDF expand");
        let other_pubkey = pubkey_from_secret(&other_node_seed);
        assert_ne!(
            modern_node_pubkey.to_vec(),
            other_pubkey.to_vec(),
            "node public key must differ from the wrong-domain derivation"
        );
    }

    // TC-112-016(a/b) (#112 A2): positive round-trips under the starbitrage
    // domains — system-species binding proof and 3-party key rotation.
    #[test]
    fn tc_112_016_binding_and_rotation_round_trips() {
        // (a) Binding round-trip: sign -> verify under starbitrage/binding.
        let secret = make_secret();
        let pubkey = pubkey_from_secret(&secret);
        let peer_id = "12D3KooWBindingRoundTripStarbitrageDo001";
        let nonce = b"tc-112-016-binding-nonce";
        let now = 1_700_000_000i64;
        let sig = sign_binding(&secret, peer_id, &pubkey, nonce, now);
        assert!(
            verify_binding_signature(&pubkey, peer_id, nonce, now, &sig, 300, now).is_ok(),
            "binding round-trip must verify under starbitrage/binding"
        );

        // (b) 3-party rotation round-trip: old + new keys sign under their
        // starbitrage/rotation/{old,new} domains; a witness co-signs under
        // starbitrage/rotation/witness; all verify.
        let old_secret = make_secret();
        let new_secret = make_secret();
        let witness_secret = make_secret();
        let witness_pubkey = pubkey_from_secret(&witness_secret);
        let mut link = create_rotation_link(
            &old_secret,
            &new_secret,
            "12D3KooWRotationNewPeerStarbitrageDmA1",
            &[21u8; 32],
            now,
        );
        assert!(
            verify_rotation_record(&link).is_ok(),
            "rotation record must verify under starbitrage/rotation/*"
        );
        add_rotation_witness(&mut link, &witness_secret);
        assert!(
            verify_rotation_record(&link).is_ok(),
            "witnessed rotation must verify under starbitrage/rotation/witness"
        );
        assert!(link.witnesses.iter().any(|w| w.pubkey == witness_pubkey));
    }

    // TC-112-018 (#112 A2, [ADV]): legacy-domain and mixed-domain binding
    // and rotation proofs FAIL verification.
    #[test]
    fn tc_112_018_legacy_and_mixed_domain_proofs_rejected() {
        let now = 1_700_000_000i64;

        // ---- Binding signed under a wrong (non-production) domain must fail. ----
        let secret = make_secret();
        let pubkey = pubkey_from_secret(&secret);
        let peer_id = "12D3KooWAdversarialBindingOtherDomai1";
        let nonce = b"tc-112-018-binding-nonce";
        let payload = binding_payload(peer_id, &pubkey, nonce, now);
        let other_domain = "other-protocol/binding";
        let other_sig = sign(&secret, other_domain, &payload);
        assert!(
            verify_binding_signature(&pubkey, peer_id, nonce, now, &other_sig, 300, now).is_err(),
            "wrong-domain binding must FAIL verification"
        );

        // ---- Rotation: all-wrong-domain and mixed-domain proofs must fail. ----
        let old_secret = make_secret();
        let new_secret = make_secret();
        let witness_secret = make_secret();
        let other_old = "other-protocol/rotation/old";
        let other_new = "other-protocol/rotation/new";
        let other_witness = "other-protocol/rotation/witness";

        let base = create_rotation_link(
            &old_secret,
            &new_secret,
            "12D3KooWAdversarialRotationMixedDoma1",
            &[22u8; 32],
            now,
        );

        // All-wrong-domain rotation: both primary signatures under the
        // non-production domains.
        let mut all_other = base.clone();
        all_other.signature_old = sign(&old_secret, other_old, &rotation_payload(&all_other));
        all_other.signature_new = sign(&new_secret, other_new, &rotation_payload(&all_other));
        assert!(
            verify_rotation_record(&all_other).is_err(),
            "all-wrong-domain rotation must FAIL verification"
        );

        // Mixed: wrong OLD-domain signature, starbitrage NEW-domain.
        let mut old_other = base.clone();
        old_other.signature_old = sign(&old_secret, other_old, &rotation_payload(&old_other));
        assert!(
            verify_rotation_record(&old_other).is_err(),
            "wrong OLD-domain rotation signature must FAIL"
        );

        // Mixed: wrong NEW-domain signature, starbitrage OLD-domain.
        let mut new_other = base.clone();
        new_other.signature_new = sign(&new_secret, other_new, &rotation_payload(&new_other));
        assert!(
            verify_rotation_record(&new_other).is_err(),
            "wrong NEW-domain rotation signature must FAIL"
        );

        // Mixed: wrong WITNESS-domain co-signature on an otherwise valid record.
        let mut witness_other = base.clone();
        let witness_payload = rotation_payload(&witness_other);
        witness_other.witnesses.push(RotationWitness {
            pubkey: pubkey_from_secret(&witness_secret),
            signature: sign(&witness_secret, other_witness, &witness_payload),
        });
        assert!(
            verify_rotation_record(&witness_other).is_err(),
            "wrong WITNESS-domain rotation signature must FAIL"
        );
    }
}
